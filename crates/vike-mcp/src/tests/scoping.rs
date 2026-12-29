//! Tool scoping: what each `--profile` ring serves, and the roster the router reads.

use super::*;
use crate::config::served_tool_names;
use crate::resources::{RESOURCE_TOOLS, UNSCOPED_RESOURCES, resources_spec};
use crate::scope::profile_names;
use vike_hub_protocol::access::Role;

// ---- tool scoping (`--profile`, `--deny-tool`) -------------------------------------------

/// EXACTLY what `--profile read-only` serves, spelled out.
///
/// ⚠ A positive list rather than a count, and rather than a filter re-derived here: a count
/// passes when one tool is swapped for another, and a re-derived filter is the implementation
/// agreeing with itself. A NEW tool breaks this test, which is correct — it is the
/// "adding a venue reddens every table" property applied to the tool roster: whoever adds a
/// tool decides which rings serve it, in a review, rather than inheriting a ring by accident.
const READ_ONLY_TOOLS: [&str; 21] = [
    "validate_strategy",
    "discover_params",
    "list_templates",
    "list_indicators",
    "profile_template",
    "run_backtest",
    "run_sweep",
    "run_walk_forward",
    // A background run's two: they read and stop a run tool's own job, which changes nothing anywhere.
    "run_status",
    "cancel_run",
    // A summarized run's trades, page by page: a read of the caller's own run.
    "read_trades",
    // The caller's own tariff and its runs left: a read.
    "quota",
    "list_strategies",
    // A strategy file's read. Its save is a write, and its build needs a role above `reader` on the daemon
    // (`Row::needs_control`): both withheld. So are the home file service's reads: it is a Write-scope verb.
    "read_strategy_file",
    "list_series",
    "node_snapshot",
    // The two per-call node reads. They belong here on the SAME argument every row above them
    // does: `read-only` is `!is_write_tool`, and neither of these can change a byte on the node
    // — `strategy_status` and `settings_show` authenticate under the OBSERVE scope, which the
    // node will not accept a command on at all.
    "strategy_status",
    "settings_show",
    "health_node",
    "report",
    // Reads an id; with a node, the frame (and the mount rows for a strategy's id) for the names.
    "decode_order_id",
];

/// …and EXACTLY what `--profile offline` serves: the one that opens no socket, and the decode that
/// reads no node there (`Row::offline_too`). The strategy-authoring four ask the backtesthub since
/// 2026-11-25, so this ring, which opens no socket, does not serve them.
const OFFLINE_TOOLS: [&str; 2] = ["profile_template", "decode_order_id"];

fn server_under(profile: Profile) -> Server {
    Server { access: ToolAccess::new(profile, Vec::new()), ..test_server() }
}

#[test]
fn the_default_profile_serves_the_roster_that_shipped_before_the_flag() {
    // Held equal to `tools_spec` itself rather than to a hand-written list of seventeen names:
    // "identical to today's roster" is the actual claim, and a third copy of that roster (after
    // `server.json`'s) is a third thing to keep in step.
    assert_eq!(
        ToolAccess::full().advertised(),
        tools_spec(),
        "an absent --profile must serve exactly what this server implements"
    );
    for name in served_tool_names() {
        assert!(ToolAccess::full().admits(&name), "{name} must be routed under the default");
    }
}

#[test]
fn the_read_only_profile_serves_exactly_the_reads() {
    let access = ToolAccess::new(Profile::ReadOnly, Vec::new());
    assert_eq!(advertised_names(&access), READ_ONLY_TOOLS);
    for tool in WRITE_TOOLS {
        assert!(!access.admits(tool), "{tool} is a write and must be withheld");
    }
}

#[test]
fn the_offline_profile_serves_exactly_the_tools_that_open_no_socket() {
    let access = ToolAccess::new(Profile::Offline, Vec::new());
    assert_eq!(advertised_names(&access), OFFLINE_TOOLS);
    // The ring is the tool's OWN declaration read back, so this is also a check that every
    // offline tool really does declare it: the hint, or that it answers with no node.
    for row in crate::tool_schemas::roster() {
        let name = row.spec["name"].as_str().unwrap();
        let offline = row.spec["annotations"]["openWorldHint"] == json!(false) || row.offline_too;
        assert_eq!(offline, OFFLINE_TOOLS.contains(&name), "{name}: its declaration disagrees");
    }
    // …and what this ring ADVERTISES opens no socket, the decode included.
    for tool in access.advertised().as_array().unwrap() {
        assert_eq!(tool["annotations"]["openWorldHint"], json!(false), "{tool}");
    }
}

/// **Under `offline`, `decode_order_id` reads no node even with one set**, and says so; with no node
/// set it says `none`, and a node that does not answer is `unreachable` with the reason, its names null.
#[test]
fn decode_order_id_says_what_the_node_gave_it() {
    let id = "S00A30Bq7w2e9r4t1y6CSSLR2";
    // Port 1: nothing answers. Never a port bound and dropped, which a sibling test's node can be handed.
    let dead = || Some("127.0.0.1:1".to_string());
    let decode = |s: &mut Server| {
        let resp = s.handle(&req(
            1,
            "tools/call",
            json!({ "name": "decode_order_id", "arguments": { "order_client_id": id } }),
        ));
        let resp = resp.unwrap();
        assert_eq!(resp["result"]["isError"], false, "{resp}");
        resp["result"]["structuredContent"].clone()
    };

    // `user` has no node at all, and reads none even when one is set, as `offline` does.
    for profile in [Profile::Offline, Profile::User] {
        let mut no_node = Server { node_addr: dead(), ..server_under(profile) };
        let got = decode(&mut no_node);
        let (node, why) = (&got["node"], &got["node_error"]);
        assert_eq!((node, why), (&json!("offline"), &Value::Null), "{profile:?}: {got}");
        assert_eq!(got["strategy"], "00A3", "the id alone still decodes: {got}");
    }

    let got = decode(&mut server());
    assert_eq!(got["node"], "none", "{got}");

    let mut unread = Server { node_addr: dead(), ..server() };
    let got = decode(&mut unread);
    assert_eq!(got["node"], "unreachable", "{got}");
    assert!(got["node_error"].as_str().is_some_and(|why| !why.is_empty()), "{got}");
    assert_eq!((&got["account_label"], &got["strategy_name"]), (&Value::Null, &Value::Null));
}

/// …and EXACTLY what `--profile user` serves, the research surface a door's session ([`Server::for_user`]) lists: the
/// tools the role `backtester` may send that send nothing to the tradehub. **This list is the gate on a new tool**: one
/// that would join the ring, trading or not, fails here until a review adds it.
const USER_TOOLS: [&str; 23] = [
    "validate_strategy",
    "discover_params",
    "list_templates",
    "list_indicators",
    "profile_template",
    "run_backtest",
    "run_sweep",
    "run_walk_forward",
    "run_status",
    "cancel_run",
    "read_trades",
    // The caller's own tariff and its runs left (the cloud plan's row 4.6).
    "quota",
    "list_strategies",
    "read_strategy_file",
    "save_strategy_file",
    // The user's own home, the one file service (the cloud plan's row 11.5): the backtesthub alone answers it.
    "list_home_files",
    "read_home_file",
    "save_home_file",
    "delete_home_file",
    "build_strategy_file",
    "migrate_strategy_file",
    "list_series",
    "decode_order_id",
];

/// A door's session as row 10.1 builds it, its two hubs at `addr`.
fn door_session(addr: &str) -> Server {
    let keys = vike_hub_protocol::auth::HubKeys::new(Vec::new(), Vec::new());
    Server::for_user(addr.to_string(), addr.to_string(), keys)
}

#[test]
fn the_user_profile_serves_exactly_the_research_tools_and_a_door_lists_them() {
    assert_eq!(advertised_names(&ToolAccess::new(Profile::User, Vec::new())), USER_TOOLS);
    let door = door_session("127.0.0.1:1");
    let tools = door.tools();
    let listed: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
    assert_eq!(listed, USER_TOOLS);
    assert!(
        door.node_addr.is_none() && door.control.is_none() && door.observe.is_none(),
        "no node"
    );
    assert!(door.trace.is_none(), "a door's session writes no transcript");
}

/// **No trading tool is in the `user` ring**: every tool that sends anything to the tradehub (its own declaration,
/// `Row::reaches`) or opens the node's write link (`is_node_write`) is ABSENT from its list, and the set is real.
#[test]
fn no_tool_that_reaches_the_node_is_listed_to_a_user() {
    let listed = advertised_names(&ToolAccess::new(Profile::User, Vec::new()));
    let mut trading = Vec::new();
    for row in crate::tool_schemas::roster() {
        let name = row.spec["name"].as_str().unwrap_or_default().to_string();
        if row.reaches(vike_hub_protocol::access::Hub::Tradehub) || is_node_write(&name) {
            assert!(!listed.contains(&name), "{name} reaches the node and is listed to a user");
            trading.push(name);
        }
    }
    for tool in
        ["submit_order", "cancel_order", "mass_cancel", "flatten", "node_snapshot", "set_setting"]
    {
        assert!(trading.iter().any(|t| t == tool), "{tool} reaches the node: {trading:?}");
    }
}

/// A trading tool called by name anyway is refused before any socket opens: a listener standing in for both of the
/// door's hubs accepts nothing, and the refusal names the ring, not a flag the person cannot pass.
#[test]
fn a_trading_tool_called_by_a_user_is_refused_with_no_socket_opened() {
    let spy = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    spy.set_nonblocking(true).expect("a non-blocking listener");
    let mut door = door_session(&spy.local_addr().expect("local addr").to_string());
    for tool in served_tool_names().iter().filter(|t| !USER_TOOLS.contains(&t.as_str())) {
        let refused = door.call(tool, &json!({})).expect_err("a tool outside the ring is refused");
        assert!(
            refused.contains("is not served: this is the research surface"),
            "{tool}: {refused}"
        );
    }
    let accepted = spy.accept();
    assert!(
        accepted.as_ref().is_err_and(|e| e.kind() == std::io::ErrorKind::WouldBlock),
        "a refused call dialled a hub: {accepted:?}"
    );
}

/// A user is offered no prompt that walks a node (a venue's arming, a stuck order) or the operator's command line (the
/// credential store), and asked for one by name gets the unknown prompt's answer; its `instructions` teach no operator
/// command and say it trades nothing.
#[test]
fn a_user_is_offered_only_the_research_prompts_and_research_instructions() {
    let mut s = server_under(Profile::User);
    let listed = s.handle(&req(1, "prompts/list", json!({}))).unwrap();
    let names: Vec<&str> = listed["result"]["prompts"]
        .as_array()
        .map(|prompts| prompts.iter().filter_map(|p| p["name"].as_str()).collect())
        .unwrap_or_default();
    assert_eq!(
        names,
        [
            "get-market-data",
            "read-a-backtest-report",
            "record-and-replay-a-session",
            "run-a-backtest",
            "sweep-and-walk-forward",
            "write-a-rhai-strategy",
            "write-a-rust-strategy",
        ],
        "{listed}"
    );
    for name in ["arm-a-venue", "triage-a-stuck-order", "manage-the-credential-store"] {
        let got = s.handle(&req(2, "prompts/get", json!({ "name": name }))).unwrap();
        assert_eq!(got["error"]["code"], -32602, "{name}: {got}");
    }
    let text = s.instructions();
    assert!(text.contains("It trades nothing"), "{text}");
    assert!(backticked_commands(&text).iter().all(|c| !c.starts_with("vike-")), "{text}");
}

#[test]
fn the_rings_nest() {
    let (full, read_only, offline) = (
        ToolAccess::full(),
        ToolAccess::new(Profile::ReadOnly, Vec::new()),
        ToolAccess::new(Profile::Offline, Vec::new()),
    );
    for name in served_tool_names() {
        if offline.admits(&name) {
            assert!(read_only.admits(&name), "{name}: offline ⊄ read-only");
        }
        if read_only.admits(&name) {
            assert!(full.admits(&name), "{name}: read-only ⊄ full");
        }
    }
    assert!(advertised_names(&offline).len() < advertised_names(&read_only).len());
    assert!(advertised_names(&read_only).len() < advertised_names(&full).len());
}

#[test]
fn the_roster_and_the_router_are_one_derivation() {
    // ⚠ THE PROPERTY THE WHOLE FEATURE RESTS ON. An advertised roster and a routing gate
    // computed separately are two lists that can disagree — a tool advertised and then refused
    // wastes an agent's turn, and one WITHHELD but still routed is an ungated write. Checked
    // for every ring AND with a `--deny-tool` layered on, because the subtraction is the case
    // where a second mechanism would most plausibly have been introduced.
    for profile in [Profile::Full, Profile::ReadOnly, Profile::Offline, Profile::User] {
        let access = ToolAccess::new(profile, vec!["list_series".to_string()]);
        let advertised = advertised_names(&access);
        for name in served_tool_names() {
            assert_eq!(
                advertised.contains(&name),
                access.admits(&name),
                "{name} under {profile:?}: tools/list and tools/call disagree"
            );
        }
        assert!(!access.admits("list_series"), "a denied tool is withheld under every ring");
    }
}

#[test]
fn a_write_tool_is_refused_under_read_only_and_the_refusal_names_the_profile() {
    let mut s = server_under(Profile::ReadOnly);
    let err = s
        .call_tool(
            "submit_order",
            &json!({ "venue": "sim", "symbol": "BTCUSDT", "side": 1, "qty": 1.0 }),
        )
        .unwrap_err();
    assert!(err.refused, "a scope refusal is a GATE saying no, and the transcript reads that");
    assert!(err.message.contains("read-only"), "the profile must be named: {err:?}");
    assert!(err.message.contains("--profile full"), "…and how to change it: {err:?}");
    assert!(err.message.contains("node_snapshot"), "…and what IS served: {err:?}");
    // Nothing was previewed either: the gate runs BEFORE the command is built, so a refused
    // write leaves no token behind to be confirmed later.
    assert!(s.pending.lock().by_token.is_empty(), "a refused write must mint nothing");
}

#[test]
fn a_denied_tool_is_subtracted_from_whatever_the_profile_allows() {
    // ONE mechanism, not a second one: the deny list feeds the same pass the profile does.
    let access = ToolAccess::new(Profile::Full, vec!["close_all".to_string()]);
    assert!(!access.admits("close_all"));
    assert!(access.admits("submit_order"), "the rest of the ring is untouched");
    assert!(!advertised_names(&access).contains(&"close_all".to_string()));
    let mut s = Server { access, ..test_server() };
    let err = s.call_tool("close_all", &json!({})).unwrap_err();
    assert!(err.refused);
    assert!(err.message.contains("--deny-tool close_all"), "got: {err:?}");
}

/// **A tool name this server served once is refused, naming the new one** — on a call and on
/// `--deny-tool` alike, by its id — and is never advertised: no alias serves it.
#[test]
fn every_renamed_tool_is_refused_naming_its_new_name() {
    let advertised = advertised_names(&ToolAccess::full());
    for &(was, now) in crate::refusals::RENAMED_TOOLS {
        let refusal = crate::refusals::renamed(was).expect("a retired name");
        assert_eq!(refusal.id().word(), "mcp.tool.renamed");
        let rendered = refusal.rendered();
        assert!(rendered.contains(&format!("`{was}` is now `{now}`")), "{rendered}");
        assert!(!advertised.iter().any(|t| t == was), "{was} is advertised");
        assert!(advertised.iter().any(|t| t == now), "{now} is not advertised");

        let err = server().call_tool(was, &json!({})).unwrap_err();
        assert!(err.refused, "{was}: {err:?}");
        assert_eq!(err.message, rendered, "{was}");

        let stop =
            parse_config(["--deny-tool", was].map(String::from).into_iter(), None, None, None)
                .expect_err("a retired name denies nothing");
        assert!(stop.text.contains(&rendered), "{was}: {}", stop.text);
    }
}

#[test]
fn an_unknown_profile_is_refused_and_never_widens_to_full() {
    // ⚠ THE FAILURE THIS PINS is the one the rival surface gets right and a `_ => Full` arm
    // gets catastrophically wrong: a typo in a launch config that silently serves the write
    // tools to an agent the operator believed was scoped down.
    let err = Profile::parse("readonly").unwrap_err();
    for name in profile_names() {
        assert!(err.contains(name), "the error must name every valid profile: {err}");
    }
    let refused =
        parse_config(["--profile", "readonly"].map(String::from).into_iter(), None, None, None)
            .expect_err("an unknown profile must not parse");
    assert!(refused.text.contains("read-only"), "got: {}", refused.text);
    // …and the whole invocation is refused rather than started, so there is no server to widen.
    let ok =
        parse_config(["--profile", "read-only"].map(String::from).into_iter(), None, None, None)
            .expect("a real profile parses");
    assert_eq!(ok.access.profile_name(), "read-only");
}

#[test]
fn an_unknown_deny_tool_is_a_usage_error_naming_the_roster() {
    // A silently-ignored `--deny-tool` is an operator believing a tool is gone when it is not.
    let err = parse_config(
        ["--deny-tool", "submit-order"].map(String::from).into_iter(),
        None,
        None,
        None,
    )
    .expect_err("a name this server does not serve must not parse");
    assert!(err.text.contains("submit_order"), "the roster must be quoted back: {}", err.text);
    let ok = parse_config(
        ["--deny-tool", "submit_order"].map(String::from).into_iter(),
        None,
        None,
        None,
    )
    .expect("a served name parses");
    assert!(!ok.access.admits("submit_order"));
}

#[test]
fn every_resource_is_a_way_in_to_a_named_tool() {
    // The mapping the resource scope gate reads, held equal to the advertised resources in BOTH
    // directions — a third resource with no row here would silently escape the profile.
    let spec = resources_spec();
    let uris: Vec<&str> =
        spec.as_array().unwrap().iter().map(|r| r["uri"].as_str().unwrap()).collect();
    for (uri, tool) in RESOURCE_TOOLS {
        assert!(uris.contains(&uri), "RESOURCE_TOOLS names {uri}, which is not advertised");
        assert!(
            served_tool_names().iter().any(|t| t == tool),
            "{uri} claims to be a way in to {tool}, which this server does not serve"
        );
    }
    for uri in &uris {
        let scoped = RESOURCE_TOOLS.iter().any(|(u, _)| u == uri);
        assert!(
            scoped != UNSCOPED_RESOURCES.contains(uri),
            "{uri} must be on exactly one of RESOURCE_TOOLS (a way in to a tool, scoped with it) and              UNSCOPED_RESOURCES (compiled in, served under every profile)"
        );
    }
    for uri in UNSCOPED_RESOURCES {
        assert!(uris.contains(&uri), "UNSCOPED_RESOURCES names {uri}, which is not advertised");
    }
}

#[test]
fn a_resource_is_withheld_exactly_when_the_tool_it_reaches_is() {
    // ⚠ A resource is a second WAY IN to a tool's implementation. Under `offline`, serving
    // `vike://node/snapshot` would hand back the answer of a tool the profile refused.
    let mut offline = server_under(Profile::Offline);
    let listed = offline.handle(&req(1, "resources/list", json!({}))).unwrap();
    let uris: Vec<&str> = listed["result"]["resources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["uri"].as_str().unwrap())
        .collect();
    assert_eq!(uris, UNSCOPED_RESOURCES, "offline serves only what reaches no tool: {listed}");
    let read = offline
        .handle(&req(2, "resources/read", json!({ "uri": "vike://node/snapshot" })))
        .unwrap();
    assert_eq!(read["error"]["code"], -32002, "got {read}");
    assert!(read["error"]["message"].as_str().unwrap().contains("offline"), "got {read}");

    // …and `read-only` withholds NEITHER, because neither resource is a write. That is the
    // non-vacuity half: without it the assertions above would pass on a gate that refused
    // every resource under every profile.
    let mut read_only = server_under(Profile::ReadOnly);
    let listed = read_only.handle(&req(3, "resources/list", json!({}))).unwrap();
    assert_eq!(
        listed["result"]["resources"].as_array().unwrap().len(),
        RESOURCE_TOOLS.len() + UNSCOPED_RESOURCES.len()
    );
}

/// **The refusal catalog is served under every profile, as the build carries it**: it reaches no tool and opens no
/// socket, so even `offline` serves it, byte for byte [`crate::REFUSAL_CATALOG`], a catalog with rows.
#[test]
fn the_refusal_catalog_is_served_under_every_profile() {
    let mut offline = server_under(Profile::Offline);
    let read =
        offline.handle(&req(1, "resources/read", json!({ "uri": "vike://refusals" }))).unwrap();
    let contents = &read["result"]["contents"][0];
    assert_eq!(contents["mimeType"], "application/json", "got {read}");
    let text = contents["text"].as_str().unwrap();
    assert_eq!(text, crate::REFUSAL_CATALOG);
    let catalog: Value = serde_json::from_str(text).expect("the catalog is JSON");
    assert!(
        catalog["refusals"].as_array().is_some_and(|rows| !rows.is_empty()),
        "the catalog carries its refusals: {catalog}"
    );
}

#[test]
fn a_scoped_prompt_names_the_tools_it_lacks_before_teaching_them() {
    let mut s = server_under(Profile::ReadOnly);
    let got = s.handle(&req(1, "prompts/get", json!({ "name": "triage-a-stuck-order" }))).unwrap();
    let text = got["result"]["messages"][0]["content"]["text"].as_str().unwrap();
    // The skill calls `node_snapshot` and `cancel_order`; `read-only` serves the first only.
    assert!(text.starts_with("⚠ THIS SESSION DOES NOT SERVE `cancel_order`:"), "got: {text}");
    // The procedure follows the banner whole: the prompt is still the right one, minus the acting.
    let body =
        crate::prompts::skills().find(|skill| skill.name == "triage-a-stuck-order").unwrap().body;
    assert!(text.ends_with(body), "got: {text}");
    // …and under the default profile the banner is absent entirely (byte-identical teaching).
    let mut full = server();
    let got =
        full.handle(&req(2, "prompts/get", json!({ "name": "triage-a-stuck-order" }))).unwrap();
    assert_eq!(got["result"]["messages"][0]["content"]["text"], json!(body));
}

#[test]
fn the_write_arm_and_the_write_roster_are_the_same_set() {
    // The `call_tool` match arm decides what is GATED; `WRITE_TOOLS` decides what is
    // ADVERTISED as destructive and what the transcript harness exercises. A tool in one and
    // not the other is either an ungated write or an unexercised gate — and until this test
    // existed the arm was held equal to NOTHING: the annotations and the roster were pinned to
    // each other, the routing was a seven-alternative pattern nobody compared to either.
    for name in WRITE_TOOLS {
        assert!(is_write_tool(name), "{name} is in WRITE_TOOLS but not routed as a write");
    }
    let spec = tools_spec();
    for tool in spec.as_array().unwrap() {
        let name = tool["name"].as_str().unwrap();
        let destructive = tool["annotations"]["destructiveHint"].as_bool() == Some(true);
        assert_eq!(
            destructive,
            is_write_tool(name),
            "{name}: destructiveHint and the write routing disagree"
        );
    }
}

#[test]
fn tools_list_has_read_and_write_tools_with_correct_hints() {
    let resp = server().handle(&req(2, "tools/list", json!({}))).unwrap();
    let tools = resp["result"]["tools"].as_array().unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert!(names.contains(&"run_backtest") && names.contains(&"submit_order"));
    // The absorbed vike-mcp read surface + the closed write-verb drift are all advertised.
    for n in [
        "validate_strategy",
        "discover_params",
        "list_templates",
        "list_series",
        "run_sweep",
        "run_walk_forward",
        "modify_order",
        "mass_cancel",
    ] {
        assert!(names.contains(&n), "{n} must be advertised in tools/list");
    }
    for t in tools {
        let n = t["name"].as_str().unwrap();
        assert!(t["title"].is_string(), "{n} carries a display title");
        assert_eq!(t["annotations"]["title"], t["title"], "{n}: one title, in both places");
        if WRITE_TOOLS.contains(&n) {
            assert_eq!(t["annotations"]["destructiveHint"], true, "{n} must be destructive");
            // The mandatory-preview gate is part of each write tool's advertised contract.
            let desc = t["description"].as_str().unwrap();
            assert!(desc.contains("confirm"), "{n} must document the preview gate: {desc}");
        } else {
            assert_eq!(t["annotations"]["readOnlyHint"], true, "{n} must be read-only");
        }
    }
}

// ---- the caller's role (decision 0288's amendment of 2026-12-10) --------------------------------

/// Every tool of the roster declares the hub commands it sends, so a role is judged on each by THE command table
/// rather than on a default.
#[test]
fn every_tool_declares_the_hub_commands_it_sends() {
    for row in crate::tool_schemas::roster() {
        assert!(row.commands.is_some(), "{} declares no hub commands", row.spec["name"]);
    }
}

/// **The tools each role is shown**, the owner's verb table's MCP column spelled out: `backtester` the authoring, run
/// and strategy-file tools, the data catalog and the two offline tools, and nothing of the node; `reader` the reads
/// the reader role may send; `trader` all but the settings write; `admin` all.
#[test]
fn each_role_is_shown_exactly_the_tools_its_commands_admit() {
    const BACKTESTER: [&str; 23] = [
        "validate_strategy",
        "discover_params",
        "list_templates",
        "list_indicators",
        "profile_template",
        "run_backtest",
        "run_sweep",
        "run_walk_forward",
        "run_status",
        "cancel_run",
        "read_trades",
        "quota",
        "list_strategies",
        "read_strategy_file",
        "save_strategy_file",
        "list_home_files",
        "read_home_file",
        "save_home_file",
        "delete_home_file",
        "build_strategy_file",
        "migrate_strategy_file",
        "list_series",
        "decode_order_id",
    ];
    // No `run_status`, `cancel_run` or `read_trades`: a job and a run's trades are read under the run's own Write scope.
    // `quota` is a Read-scope verb: the caller's own tariff.
    const READER: [&str; 13] = [
        "list_templates",
        "list_indicators",
        "profile_template",
        "quota",
        "list_strategies",
        "read_strategy_file",
        "list_series",
        "node_snapshot",
        "strategy_status",
        "settings_show",
        "health_node",
        "report",
        "decode_order_id",
    ];
    let every: Vec<String> = served_tool_names();
    let shown = |role| {
        let access = ToolAccess::of_role(Profile::Full, Vec::new(), &[role], true);
        every.iter().filter(|t| access.admits(t)).cloned().collect::<Vec<_>>()
    };
    assert_eq!(shown(Role::Backtester), BACKTESTER);
    assert_eq!(shown(Role::Reader), READER);
    let trader: Vec<String> = every.iter().filter(|t| *t != "set_setting").cloned().collect();
    assert_eq!(shown(Role::Trader), trader);
    assert_eq!(shown(Role::Admin), every);
    let refused = ToolAccess::of_role(Profile::Full, Vec::new(), &[Role::Backtester], true)
        .refusal("submit_order");
    assert!(refused.contains("the role `backtester`"), "{refused}");

    // The in-process table (the desktop chat) holds exactly the caller's role (the owner's ruling of 2026-12-10): an
    // `admin`'s chat lists the trading tools, a `backtester`'s does not, and with no role read nothing is withheld by
    // role (each hub judges the call). A withheld tool called anyway is refused by the same router.
    let in_process = |role| {
        let tools =
            Server::in_process("127.0.0.1:1".into(), "127.0.0.1:1".into(), None, None, role)
                .tools();
        tools.iter().map(|t| t["name"].as_str().unwrap_or_default().to_string()).collect::<Vec<_>>()
    };
    for role in [Role::Reader, Role::Backtester, Role::Trader, Role::Admin] {
        assert_eq!(in_process(Some(role)), shown(role), "{role:?}");
    }
    assert_eq!(in_process(None), every);
    let (admin, backtester) = (in_process(Some(Role::Admin)), in_process(Some(Role::Backtester)));
    for tool in ["submit_order", "cancel_order", "node_snapshot", "delete_series"] {
        assert!(admin.iter().any(|t| t == tool), "an admin's chat lists {tool}: {admin:?}");
        assert!(!backtester.iter().any(|t| t == tool), "a backtester's chat withholds {tool}");
    }
    let mut chat = Server::in_process(
        "127.0.0.1:1".into(),
        "127.0.0.1:1".into(),
        None,
        None,
        Some(Role::Backtester),
    );
    let refused = chat.call("submit_order", &json!({})).expect_err("no order from this chat");
    assert!(refused.contains("the role `backtester`"), "{refused}");

    // The desktop's trading switch OFF (the owner's ruling of 2026-12-10): an admin's chat keeps the node's reads and
    // the two writes that are no node command, and is shown no tool that would open the node's write link.
    let node = |trading| Some(crate::InProcessNode { address: "127.0.0.1:1".into(), trading });
    let session = |trading| {
        Server::in_process("127.0.0.1:1".into(), "127.0.0.1:1".into(), node(trading), None, None)
    };
    let off = session(false).tools();
    let shown_off = |tool: &str| off.iter().any(|t| t["name"] == tool);
    for tool in WRITE_TOOLS {
        let node_write = !matches!(
            tool,
            "save_strategy_file" | "save_home_file" | "delete_home_file" | "delete_series"
        );
        assert_eq!(shown_off(tool), !node_write, "{tool} with trading off");
    }
    assert!(shown_off("node_snapshot"), "the node's reads stay");
    let on = session(true).tools();
    assert!(on.iter().any(|t| t["name"] == "submit_order"), "trading on: the orders are shown");
    let refused = session(false).call("submit_order", &json!({})).expect_err("trading is off");
    assert!(refused.contains("trading is switched off in the desktop"), "{refused}");
}
