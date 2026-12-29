//! The protocol surface: initialize, the instructions text, prompts, resources and RPC errors.

use super::*;
use crate::prompts::{prompt_description, skills};
use crate::protocol::tool_ok;
use crate::rmcp_seam::info_of;

/// What `initialize` fills in around the SDK's version negotiation, as JSON.
fn initialize_info(s: &Server) -> Value {
    serde_json::to_value(info_of(s)).expect("the SDK's own type serializes")
}

#[test]
fn initialize_names_the_server() {
    let info = initialize_info(&server());
    assert_eq!(info["serverInfo"]["name"], "vike-mcp");
    assert_eq!(info["serverInfo"]["title"], "Vike Trader", "the name a client shows");
}

/// **A door's session names itself the product**: a client that pre-fills a connector's name from `serverInfo.name`
/// shows "Vike Trader", not the program's name; the local server keeps its own.
#[test]
fn a_doors_session_names_itself_vike_trader() {
    let keys = vike_hub_protocol::auth::HubKeys::new(Vec::new(), Vec::new());
    let door = Server::for_user("127.0.0.1:1".into(), "127.0.0.1:1".into(), keys);
    let info = initialize_info(&door);
    assert_eq!(info["serverInfo"]["name"], "Vike Trader");
    assert_eq!(info["serverInfo"]["title"], "Vike Trader");
}

#[test]
fn initialize_carries_instructions_that_name_the_surface_beyond_this_one() {
    let init = initialize_info(&server());
    let text = init["instructions"].as_str().expect(
        "initialize must carry an `instructions` string — it is the ONE channel that can say \
             what this surface is NOT, and a client shows it to the model",
    );
    // The four capabilities that live outside this server, each measured as MISSING by the
    // 2026-09-06 model run. Named here rather than derived because the LIST is the editorial
    // decision this text exists to make; that each one is REAL is what the next test derives.
    for needle in [
        "vike-backend datahub --recorder-profile",
        "vike-trader data history fetch",
        // ⚠ `backtest run --local`, not `backtest --local`: decision 11 of the
        // backtest-CLI-surface design made the sub-verb mandatory, so the older spelling is
        // now an exit-2. A needle that stopped at `vike-trader backtest` would have kept passing
        // over the broken invocation, which is why this one carries the sub-verb.
        "vike-trader backtest run --local",
        // ⚠ …and the datahub it reads through. The bullet said "backtest with no server" until
        // decision 0084's 2026-09-25 amendment, and a needle on `--local` alone kept passing
        // over that false promise — the half that makes the command WORK on a box with files
        // and no server is this one.
        "vike-backend datahub --store DIR",
    ] {
        assert!(text.contains(needle), "the instructions must name `{needle}`");
    }
    assert!(
        !text.contains("no server"),
        "the instructions promise a run with no server, and since decision 0084's 2026-09-25 \
             amendment every history read goes through a datahub — `--local` moves the engine, \
             not the history"
    );
    for file in ["settings/rows/settings.db", "settings/db/keys.db"] {
        assert!(text.contains(file), "the instructions must name both files of the split store");
    }
    assert!(!text.contains("vike.db"), "a split box's `vike.db` is a frozen copy nothing reads");
}

#[test]
fn the_instructions_are_scoped_by_the_same_access_the_roster_is() {
    // The write clause and the `list_series` clause are ADVERTISEMENTS of tools. A profile that
    // withholds the tool must withhold the sentence, or the prose is advertising what
    // `tools/list` refuses — the exact drift [`ToolAccess`] exists to make impossible.
    let full = instructions(&ToolAccess::full());
    assert!(full.contains("PREVIEW-GATED"), "`full` serves the write tools and must say so");
    assert!(full.contains("list_series"), "`full` serves the datahub reads and may say so");

    let read_only = instructions(&ToolAccess::new(Profile::ReadOnly, Vec::new()));
    assert!(
        !read_only.contains("PREVIEW-GATED"),
        "`read-only` serves no write tool, so the preview gate is a door the agent cannot reach"
    );
    assert!(read_only.contains("list_series"), "`read-only` still serves the datahub reads");

    let offline = instructions(&ToolAccess::new(Profile::Offline, Vec::new()));
    assert!(!offline.contains("PREVIEW-GATED"), "`offline` serves no write tool");
    assert!(
        !offline.contains("list_series"),
        "`offline` withholds every network tool, `list_series` included — telling an agent to \
             confirm a fetch with it is advertising a withheld tool in prose"
    );

    // What NO profile may drop: the operator-side commands. They are things a HUMAN types, and
    // no scoping of THIS server changes what the operator can run on the box.
    for (name, text) in [("full", &full), ("read-only", &read_only), ("offline", &offline)] {
        assert!(
            text.contains("vike-backend datahub --recorder-profile")
                && text.contains("settings/db/keys.db"),
            "the `{name}` profile dropped an OPERATOR-side command; the profile scopes this \
                 server's tools, not the operator's terminal"
        );
    }
}

#[test]
fn the_server_serves_prompts_and_each_one_renders() {
    let mut s = server();
    assert!(
        initialize_info(&s)["capabilities"]["prompts"].is_object(),
        "initialize must declare the prompts capability once prompts/list answers"
    );
    let listed = s.handle(&req(1, "prompts/list", json!({}))).unwrap();
    let names: Vec<&str> = listed["result"]["prompts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    let expected: Vec<&str> = skills().map(|skill| skill.name).collect();
    assert_eq!(names, expected, "one prompt per skill, in the skills' order");
    for skill in skills() {
        let name = skill.name;
        let got = s.handle(&req(2, "prompts/get", json!({ "name": name }))).unwrap();
        let text = got["result"]["messages"][0]["content"]["text"].as_str().unwrap();
        // Under the default profile no tool is withheld, so the text IS the skill's procedure, byte for byte.
        assert_eq!(text, skill.body, "{name}: the prompt is its skill's text");
        assert!(
            text.starts_with("# "),
            "{name}: the procedure starts at its title, past the frontmatter"
        );
        assert_eq!(got["result"]["messages"][0]["role"], "user", "{name}");
        assert_eq!(
            got["result"]["description"],
            prompt_description(name),
            "{name}: prompts/get must echo the description prompts/list advertised"
        );
        assert_eq!(prompt_description(name), json!(skill.description), "{name}");
    }
    let bogus = s.handle(&req(3, "prompts/get", json!({ "name": "nope" }))).unwrap();
    assert_eq!(bogus["error"]["code"], -32602, "got {bogus}");
}

/// **Every skill `skills/` ships is a prompt**: the embedded list (`crate::prompts`' `SKILLS`) is held equal to the
/// directory, so a new skill cannot ship to `npx skills add` and be missing from the prompt menu. Read from disk here
/// (the embed is the build's), each page's procedure equal to its embedded copy.
#[test]
fn every_skill_is_served_as_a_prompt() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../skills");
    let mut on_disk: Vec<String> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("skills directory {}: {e}", dir.display()))
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .map(|entry| entry.file_name().to_string_lossy().to_string())
        .collect();
    on_disk.sort();
    assert!(!on_disk.is_empty(), "no skill directory under {}", dir.display());
    let served: Vec<String> = skills().map(|skill| skill.name.to_string()).collect();
    assert_eq!(served, on_disk, "a skill directory and the embedded list disagree");
    for skill in skills() {
        let page = std::fs::read_to_string(dir.join(skill.name).join("SKILL.md")).unwrap();
        assert!(
            page.ends_with(skill.body),
            "{}: the embedded page is not the one on disk",
            skill.name
        );
    }
}

#[test]
fn every_write_touching_prompt_teaches_the_token_not_just_confirm() {
    // ⚠ THE FAILURE THIS PINS. `confirm: true` alone was once the whole gate, and is not: a prompt that teaches it
    // teaches an agent a flow REFUSED on its second call, about a token it never mentioned. So every prompt whose
    // skill calls a write tool names the token (`manifest_and_skills.rs` holds the skill pages to the same).
    let mut s = server();
    let mut writing = 0;
    for skill in skills().filter(|skill| skill.tools.iter().any(|t| WRITE_TOOLS.contains(t))) {
        writing += 1;
        let got = s.handle(&req(1, "prompts/get", json!({ "name": skill.name }))).unwrap();
        let text = got["result"]["messages"][0]["content"]["text"].as_str().unwrap();
        assert!(text.contains("preview_token"), "{}'s prompt never says preview_token", skill.name);
    }
    assert!(writing > 0, "no skill calls a write tool: the test reads nothing");
}

#[test]
fn the_server_advertises_resources_and_lists_them() {
    let mut s = server();
    assert!(
        initialize_info(&s)["capabilities"]["resources"].is_object(),
        "initialize must declare the resources capability once resources/list answers — a \
             client that does not see it never calls the method"
    );
    let listed = s.handle(&req(2, "resources/list", json!({}))).unwrap();
    let uris: Vec<&str> = listed["result"]["resources"]
        .as_array()
        .expect("resources/list returns an array")
        .iter()
        .map(|r| r["uri"].as_str().unwrap())
        .collect();
    assert!(uris.contains(&"vike://node/snapshot"), "got {uris:?}");
    assert!(uris.contains(&"vike://backtest/last"), "got {uris:?}");
    // Every advertised resource must carry the two fields a client renders it by. A URI with
    // no name is a row a human picks blind.
    for r in listed["result"]["resources"].as_array().unwrap() {
        assert!(r["name"].as_str().is_some_and(|n| !n.is_empty()), "{r} has no name");
        assert_eq!(r["mimeType"], "application/json", "{r}");
    }
}

#[test]
fn an_unread_resource_is_an_error_rather_than_an_empty_document() {
    // ⚠ The distinction this pins. An agent handed `{}` for `vike://backtest/last` would
    // summarise it as a backtest that produced nothing — a different claim from "no backtest
    // has run". Same for an unknown URI: a silent empty read is a lie an agent cannot detect.
    let mut s = server();
    let miss =
        s.handle(&req(1, "resources/read", json!({ "uri": "vike://backtest/last" }))).unwrap();
    assert_eq!(miss["error"]["code"], -32002, "got {miss}");
    assert!(
        miss["error"]["message"].as_str().unwrap().contains("no backtest has run"),
        "the error must say WHICH absence it is: {miss}"
    );

    let bogus = s.handle(&req(2, "resources/read", json!({ "uri": "vike://nope" }))).unwrap();
    assert_eq!(bogus["error"]["code"], -32002, "got {bogus}");

    // The node snapshot with no `--node` is the same shape — an error naming the missing
    // configuration, never an empty snapshot an agent would read as a flat account.
    let no_node =
        s.handle(&req(3, "resources/read", json!({ "uri": "vike://node/snapshot" }))).unwrap();
    assert_eq!(no_node["error"]["code"], -32002, "got {no_node}");
    assert!(no_node["error"]["message"].as_str().unwrap().contains("--node"), "got {no_node}");
}

#[test]
fn the_last_backtest_resource_serves_what_the_tool_returned() {
    // The resource is a second WAY IN to the tool's answer, not a second source of it — so
    // what it serves must be BYTE-IDENTICAL to the tool's own rendering. There is no datahub
    // here, so drive the recording seam directly rather than pretending a run happened.
    let mut s = server();
    let report = json!({ "report": { "sharpe": 1.25, "trades": 42 } });
    s.last_backtest = Some(render(&report));
    let got =
        s.handle(&req(1, "resources/read", json!({ "uri": "vike://backtest/last" }))).unwrap();
    let contents = &got["result"]["contents"][0];
    assert_eq!(contents["uri"], "vike://backtest/last");
    assert_eq!(contents["mimeType"], "application/json");
    assert_eq!(
        contents["text"].as_str().unwrap(),
        tool_ok(report.clone())["content"][0]["text"].as_str().unwrap(),
        "the resource and the tool must render the same report identically"
    );
}

#[test]
fn a_panicking_resource_read_is_an_rpc_error_not_a_dead_session() {
    // The twin of the tool pin below, for the second way in. A resource has no tool-result
    // envelope, so the caught panic surfaces as a JSON-RPC error — and the session goes on:
    // the SAME server answers the next request.
    a_caught_panic_is_an_rpc_error_and_the_session_survives(
        "resources/read",
        json!({ "uri": "vike://__test_panic" }),
    );
}

#[test]
fn a_panicking_prompt_render_is_an_rpc_error_not_a_dead_session() {
    a_caught_panic_is_an_rpc_error_and_the_session_survives(
        "prompts/get",
        json!({ "name": "__test_panic" }),
    );
}

/// `method` with `params` panics inside `handle`: the answer is JSON-RPC error `-32603` naming the
/// panic, and the SAME server answers the next request.
fn a_caught_panic_is_an_rpc_error_and_the_session_survives(method: &str, params: Value) {
    let mut s = server();
    let resp = s.handle(&req(1, method, params)).unwrap();
    assert_eq!(resp["error"]["code"], -32603, "{resp}");
    assert!(resp["error"]["message"].as_str().unwrap().contains("panicked"), "{resp}");
    let next = s.handle(&req(2, "tools/list", json!({}))).unwrap();
    assert!(next.get("result").is_some(), "the session must survive a caught panic: {next}");
}

#[test]
fn a_panicking_tool_becomes_iserror_not_a_dead_session() {
    // Mirrors vike-mcp's rpc.rs `tools_call_panic_becomes_iserror` pin: the catch_unwind in
    // `handle` turns a panicking tool into an `isError` tool RESULT — never a JSON-RPC
    // protocol error, never a crashed stdio loop.
    let resp = call("__test_panic", json!({}));
    assert_eq!(resp["result"]["isError"], true);
    assert!(resp["result"]["content"][0]["text"].as_str().unwrap().contains("panicked"));
    assert!(resp.get("error").is_none(), "a caught tool panic is NOT a protocol error");
}

#[test]
fn unknown_method_is_a_jsonrpc_error() {
    let resp = server().handle(&req(9, "no/such", json!({}))).unwrap();
    assert_eq!(resp["error"]["code"], -32601);
}

#[test]
fn a_notification_gets_no_response() {
    assert!(
        server()
            .handle(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))
            .is_none()
    );
}

/// **A backtest's refused orders are said in words beside its report** (decision 0078's amendment of 2026-12-13): a
/// typed row (labelled by its id's number) says its first refusal in the screens' words, an older server's row its
/// template with the numbers put back, and a report that refused nothing gains no key.
#[test]
fn a_backtests_refused_rows_are_said_beside_its_report() {
    let spot =
        "a spot account cannot sell more than it holds: it has 1, this sells 2; nothing was sent";
    let mut typed = json!({ "report": { "honesty": {
        "denials": [["2088331630822753342", 3]],
        "denial_details": [{ "examples": [{ "symbol": "BTCUSDT", "numbers": [],
            "says": { "id": 2088331630822753342_u64, "params": [{ "float": 1.0 }, { "float": 2.0 }] } }] }]
    } } });
    crate::backtest_tools::say_refused(vike_errors::HubKey::LOCAL, &mut typed);
    assert_eq!(typed["refused_said"], json!([[spot, 3]]), "{typed}");
    let mut older = json!({ "report": { "honesty": {
        "denials": [["a spot account cannot sell more than it holds: it has #, this sells #; nothing was sent", 2]],
        "denial_details": [{ "examples": [{ "symbol": "BTCUSDT", "numbers": ["1", "2"] }] }]
    } } });
    crate::backtest_tools::say_refused(vike_errors::HubKey::LOCAL, &mut older);
    assert_eq!(older["refused_said"], json!([[spot, 2]]), "{older}");
    let mut clean = json!({ "report": { "sharpe": 1.25 } });
    crate::backtest_tools::say_refused(vike_errors::HubKey::LOCAL, &mut clean);
    assert_eq!(clean, json!({ "report": { "sharpe": 1.25 } }));
}

/// A VECTOR run's whole answer names its engine beside the report, read off the report's stamp; an event run's and an
/// unstamped one's names none. (A summary's is `TradingResults::engine_label` of the same stamp.)
#[test]
fn a_vector_runs_answer_names_its_engine_beside_the_report() {
    let stamped = |engine: &str| {
        json!({ "realism": { "schema": 1, "values": { "run.engine": engine } } }).to_string()
    };
    let answer = |report: &str| {
        let text = crate::backtest_tools::whole_answer(vike_errors::HubKey::LOCAL, report, None);
        serde_json::from_str::<serde_json::Value>(text.unwrap().as_str().unwrap()).unwrap()
    };
    assert_eq!(answer(&stamped("vector"))["engine"], "vector");
    for report in [stamped("events"), json!({ "sharpe": 1.25 }).to_string()] {
        assert!(answer(&report).get("engine").is_none(), "{report}");
    }
}
