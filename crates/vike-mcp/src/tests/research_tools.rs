//! The research tools: strategy authoring, the indicator roster, and the backtest run tools.
//!
//! The four authoring tools answer FROM THE BACKTESTHUB (`crate::backtest_tools`' module doc), so their tests
//! stand the real one up ([`authoring_server`]) and hold each answer to the Rhai host it runs (`vike_rhai`, a
//! dev edge). Whether a shipped template TRADES is `crates/vike-backtesthub/tests/templates_execute.rs`'s: the
//! server answers its list.

use super::*;
use crate::backtest_tools::{bounded_walkforward, run_args, search_from};
use crate::data_tools::{LIST_SERIES_LIMIT, bounded_series, list_series_filter, series_answer};
use crate::offline_tools::PROFILE_SCHEMA;
use crate::tool_args::{RunSweepArgs, RunWalkForwardArgs};
use vike_data::{SeriesCoverage, SeriesId};
use vike_datahub_client::series_filter::FilterSeries;
use vike_model::StoreKindId;

/// The bound, its note, the description that states it, and the reason for it: the worst row rendered
/// at the limit stays under the 50,000 characters a client shows inline.
#[test]
fn list_series_is_bounded_and_says_so() {
    let token_id = "7".repeat(77);
    let row = json!({
        "kind": "quote", "venue": "polymarket", "symbol": token_id, "interval": "1m",
        "first_ts": 1_792_579_500_000_i64, "last_ts": 1_793_117_700_000_i64, "rows": 1_000_000,
    });
    let at_the_limit = json!(bounded_series(vec![row.clone(); LIST_SERIES_LIMIT]));
    assert_eq!(
        at_the_limit.as_object().map(|o| o.len()),
        Some(1),
        "the plain shape: {at_the_limit}"
    );
    assert!(render(&at_the_limit).len() < 50_000, "{}", render(&at_the_limit).len());

    let past_it = json!(bounded_series(vec![row; LIST_SERIES_LIMIT + 1]));
    assert_eq!(past_it["series"].as_array().map(Vec::len), Some(LIST_SERIES_LIMIT));
    assert_eq!(past_it["truncated"], json!(true));
    assert_eq!(past_it["total"], json!(LIST_SERIES_LIMIT + 1));
    assert!(past_it["note"].as_str().is_some_and(|n| n.contains("vike-trader data history ls")));

    let spec = tools_spec();
    let tool = spec.as_array().and_then(|t| t.iter().find(|t| t["name"] == "list_series"));
    let description = tool.and_then(|t| t["description"].as_str()).unwrap_or_default();
    assert!(description.contains(&format!("At most {LIST_SERIES_LIMIT} rows")), "{description}");
}

/// The filters narrow BEFORE the cut, with the CLI's meaning (`FilterSeries`), and the account series are counted
/// after them: "backtest bybit SOLUSDT 1h" reaches its series in a store past the first 150, `total` is what the
/// filters matched, and a filter that keeps nothing says how many market series it was applied to.
#[test]
fn list_series_filters_before_the_cut_and_counts_what_it_withheld() {
    let id = |kind, venue, symbol: &str, interval| {
        let id = SeriesId::of_words(kind, venue, symbol, interval).expect("a stored id");
        (id, SeriesCoverage::default())
    };
    let mut inventory: Vec<_> = (0..=LIST_SERIES_LIMIT)
        .map(|i| id(StoreKindId::Bar, "binance", &format!("C{i}USDT"), Some("1h")))
        .collect();
    inventory.push(id(StoreKindId::Bar, "bybit", "SOLUSDT", Some("1h")));
    inventory.push(id(StoreKindId::ExecFill, "bybit", "SOLUSDT", None));
    inventory.push(id(StoreKindId::ExecFill, "binance", "BTCUSDT", None));
    let filter = |kind: Option<&str>, venue: Option<&str>, name: Option<&str>| FilterSeries {
        kind: kind.map(str::to_string),
        venue: venue.map(str::to_string),
        name: name.map(str::to_string),
    };

    let all = series_answer(inventory.clone(), &FilterSeries::default());
    assert_eq!(all["truncated"], json!(true), "{all}");
    assert_eq!(all["total"], json!(LIST_SERIES_LIMIT + 2));
    assert_eq!(all["withheld_account_series"]["count"], json!(2));
    assert!(all["note"].as_str().is_some_and(|n| n.contains("`venue`")), "{all}");

    let narrowed =
        series_answer(inventory.clone(), &filter(Some("BAR"), Some("BYBIT"), Some("sol")));
    assert_eq!(narrowed["series"].as_array().map(Vec::len), Some(1), "{narrowed}");
    assert_eq!(narrowed["series"][0]["symbol"], json!("SOLUSDT"));
    assert!(narrowed.get("truncated").is_none(), "{narrowed}");
    assert!(narrowed.get("note").is_none(), "{narrowed}");
    assert!(narrowed.get("withheld_account_series").is_none(), "the kind kept no account series");
    let by_venue = series_answer(inventory.clone(), &filter(None, Some("bybit"), Some("sol")));
    assert_eq!(by_venue["withheld_account_series"]["count"], json!(1), "{by_venue}");

    // Still past the cut once filtered: `total` is the filtered count, not the store's.
    let binance = series_answer(inventory.clone(), &filter(None, Some("binance"), None));
    assert_eq!(binance["truncated"], json!(true), "{binance}");
    assert_eq!(binance["total"], json!(LIST_SERIES_LIMIT + 1));

    let none = series_answer(inventory, &filter(Some("quote"), None, None));
    let note = format!("no market series match the filter ({} reported)", LIST_SERIES_LIMIT + 2);
    assert_eq!(none, json!({ "series": [], "note": note }));
    let empty_store = series_answer(Vec::new(), &filter(None, Some("bybit"), None));
    assert_eq!(empty_store["note"], json!("the datahub reported no market series at all"));
    assert_eq!(series_answer(Vec::new(), &FilterSeries::default()), json!({ "series": [] }));
}

/// The arguments reach the filter's own dimension each, `symbol` the CLI's `--name`, and a wrong type is refused
/// before the dial (the port is dead, so a dial would say `cannot connect`).
#[test]
fn list_series_reads_each_argument_into_its_dimension() {
    let args = json!({ "venue": "BYBIT", "symbol": "sol", "kind": "bar" });
    let expected = FilterSeries {
        kind: Some("bar".to_string()),
        venue: Some("BYBIT".to_string()),
        name: Some("sol".to_string()),
    };
    assert_eq!(list_series_filter(&args), Ok(expected));
    assert_eq!(list_series_filter(&json!({})), Ok(FilterSeries::default()));
    let nowhere = hub_dial("127.0.0.1:1", None);
    let refused = tool_list_series(&nowhere, None, Duration::from_secs(1), &json!({ "venue": 5 }));
    assert_eq!(refused.err().as_deref(), Some("list_series: `venue` must be a string, got 5"));
}

/// THE §15.1 ONE-ROSTER GATE'S AGENT LEG. A model can only ask for a method the SCHEMA names,
/// so a roster that does not reach `tools_spec` leaves every agent a grid user — which is the
/// exact consequence §12 of the backtest-CLI-surface design says this stage exists to end.
#[test]
fn the_run_sweep_schema_advertises_the_whole_method_roster() {
    let spec = tools_spec();
    let tool = spec
        .as_array()
        .expect("tools_spec is an array")
        .iter()
        .find(|t| t["name"] == "run_sweep")
        .expect("run_sweep is served");
    let enumerated =
        tool["inputSchema"]["properties"]["optimizer"]["enum"].as_array().expect("an enum");
    let names: Vec<&str> = enumerated.iter().map(|v| v.as_str().expect("a string")).collect();
    assert_eq!(
        names,
        vike_model::run_request::search_methods::SEARCH_METHODS.to_vec(),
        "the tool schema and the protocol must name one roster"
    );
    for knob in ["trials", "seed", "euler_depth"] {
        assert!(
            tool["inputSchema"]["properties"][knob].is_object(),
            "the agent must be able to pass {knob}"
        );
    }
}

/// `run_sweep`'s search selection, read as the tool reads the call.
fn search_from_args(
    args: Value,
) -> Result<Option<vike_backtesthub_client::proto::SearchSelectionWire>, String> {
    run_args::<RunSweepArgs>("run_sweep", &args).map(|args| search_from(&args))
}

/// A numeric argument arrives from a model as a JSON NUMBER, and the wire carries TOKENS — so
/// the boundary renders it. A string is accepted too (a model that quoted it is not wrong), and
/// anything else is refused BY NAME rather than silently dropped, which is what
/// `Value::as_str` alone would have done.
#[test]
fn a_numeric_tool_argument_is_rendered_and_a_bad_one_is_named() {
    let search = search_from_args(json!({ "trials": 128, "optimizer": "tpe" }))
        .expect("a number is accepted")
        .expect("a selector was built");
    assert_eq!(search.trials.as_deref(), Some("128"));
    assert_eq!(search.optimizer.as_deref(), Some("tpe"));

    let quoted = search_from_args(json!({ "seed": "7" })).expect("a string is accepted too");
    assert_eq!(quoted.expect("a selector").seed.as_deref(), Some("7"));

    let err = search_from_args(json!({ "trials": [1, 2] })).expect_err("a list is refused");
    assert_eq!(err, "run_sweep: `trials` must be an integer (or its decimal string), got [1,2]");
}

/// No search argument at all builds NO selector, so an ordinary agent grid search ships the
/// frame it always shipped — and reaches a daemon that predates the capability unchanged.
#[test]
fn a_sweep_with_no_method_argument_builds_no_selector() {
    assert!(
        search_from_args(json!({ "profile": "[data]\n" })).expect("ok").is_none(),
        "an ordinary grid search must not start negotiating a capability"
    );
}

// ---- the strategy-authoring tools, answered by the backtesthub ----------------------------------

/// A server whose backtesthub is the REAL one, key-less on loopback (`vike_backtesthub::test_support`): what the
/// authoring tools answer is that daemon's.
fn authoring_server() -> Server {
    let addr = vike_backtesthub::test_support::spawn_server(vike_strategy_lab::stand_in);
    Server { backtest_addr: addr.to_string(), ..test_server() }
}

/// One tool call on `s`.
fn call_on(s: &mut Server, name: &str, args: Value) -> Value {
    s.handle(&req(1, "tools/call", json!({ "name": name, "arguments": args }))).unwrap()
}

/// A tool answer's text.
fn text_of(resp: &Value) -> &str {
    resp["result"]["content"][0]["text"].as_str().unwrap_or_default()
}

/// **With no backtesthub, each authoring tool answers the dial's refusal**, by its id, and never an answer of
/// this box's own: the server that runs the strategy is the one that says.
#[test]
fn the_authoring_tools_without_a_backtesthub_refuse_by_the_dials_id() {
    let dial = "error [cli.backtest.addr.cannot_connect]: cannot connect to the backtest daemon at 127.0.0.1:1";
    for (tool, args) in [
        ("validate_strategy", json!({ "script": "fn on_bar() {}" })),
        ("validate_strategy", json!({ "script": "//! x\n", "strategy": "trend/x.rs" })),
        ("discover_params", json!({ "script": "fn on_bar() {}" })),
        ("list_templates", json!({})),
        ("list_indicators", json!({})),
    ] {
        let resp = call(tool, args);
        assert_eq!(resp["result"]["isError"], true, "{tool}: {resp}");
        assert!(text_of(&resp).starts_with(dial), "{tool}: {}", text_of(&resp));
    }
}

/// **`quota` says what the caller's own tariff leaves it**: an own install's daemon answers its user and no tariff,
/// and a tariff's every field is said in units, its next credit in UTC, its period by name and the reference table.
#[test]
fn quota_answers_the_callers_tariff_or_none_on_an_own_install() {
    use vike_backtesthub_client::job::{QuotaPeriodWire, QuotaWire, TariffLeftWire};
    let mut s = authoring_server();
    let resp = call_on(&mut s, "quota", json!({}));
    assert_eq!(resp["result"]["isError"], false, "{resp}");
    assert_eq!(resp["result"]["structuredContent"], json!({ "user": "local" }), "{resp}");

    let monthly = TariffLeftWire {
        name: "plus".into(),
        units_left: 2940,
        units_per_credit: 3000,
        next_credit_ms: 1_767_225_600_000,
        period: QuotaPeriodWire::Month,
        at_once: 2,
        cap: 600,
        units_in_use: 12,
    };
    let daily = TariffLeftWire { period: QuotaPeriodWire::Day, ..monthly.clone() };
    let of = |tariff| {
        json!(crate::backtest_tools::QuotaAnswer::of(QuotaWire { user: "u42".into(), tariff }))
    };
    let mut answer = of(Some(monthly));
    let reference =
        answer.as_object_mut().unwrap().remove("reference").expect("the reference table");
    assert_eq!(
        answer,
        json!({ "user": "u42", "tariff": "plus", "units_left": 2940, "units_in_use": 12, "period": "month",
                "units_per_credit": 3000, "next_credit": "2026-01-01T00:00:00Z", "at_once": 2, "cap": 600 })
    );
    assert_eq!(
        reference[0],
        json!({ "example": "a simple strategy, 1h bars, 1 year", "units_min": 1, "units_max": 1 })
    );
    assert_eq!(
        reference.as_array().map(Vec::len),
        Some(vike_backtesthub_client::price::REFERENCE.len())
    );
    assert_eq!(of(Some(daily))["period"], "day");
}

#[test]
fn discover_params_tool_returns_the_declared_knobs() {
    let mut s = authoring_server();
    let script = "let qty = param(\"qty\", 2.5);\nfn on_bar() {}";
    let resp = call_on(&mut s, "discover_params", json!({ "script": script }));
    assert_eq!(resp["result"]["isError"], false, "{resp}");
    let params = resp["result"]["structuredContent"]["params"].as_array().unwrap();
    assert_eq!(params[0]["name"], "qty");
    assert_eq!(params[0]["default"], 2.5);
    let bad = call_on(&mut s, "discover_params", json!({ "script": "fn on_bar( {" }));
    assert_eq!(bad["result"]["isError"], true, "a script the server cannot compile is an error");
    assert!(text_of(&bad).starts_with("rhai compile error: "), "{}", text_of(&bad));
}

#[test]
fn list_indicators_returns_exactly_the_host_bound_set() {
    // The tool must advertise ONLY what the Rhai host binds (vike_rhai::RHAI_INDICATORS),
    // never the whole `vike_indicators::registry()` — an agent acts on this list, and any
    // unbound name it is handed produces a script that silently self-disables. The server's host is this
    // process's, so both sides read the SAME derived list.
    let resp = call_on(&mut authoring_server(), "list_indicators", json!({}));
    assert_eq!(resp["result"]["isError"], false, "{resp}");
    let inds = resp["result"]["structuredContent"]["indicators"].as_array().unwrap();
    let mut names: Vec<&str> = inds.iter().map(|i| i["name"].as_str().unwrap()).collect();
    names.sort_unstable();
    // The union, for the reason spelled out on `is_callable`: an indicator reachable only
    // through `bollinger_mid(20)` is still an indicator this tool must offer.
    let mut expected: Vec<&str> = vike_indicators::registry()
        .iter()
        .map(|m| m.name)
        .filter(|n| vike_rhai::is_callable(n))
        .collect();
    expected.sort_unstable();
    assert_eq!(names, expected, "list_indicators must be the Rhai host-bound set");
    assert_eq!(resp["result"]["structuredContent"]["count"], names.len());
    // ⚠ The DEFAULT response stays compact: name + category, and no per-indicator detail.
    for i in inds {
        assert!(i["category"].as_str().is_some_and(|s| !s.is_empty()), "{i}");
        assert_eq!(i.as_object().map(|row| row.len()), Some(2), "the roster stays compact: {i}");
    }
}

/// Detail is PULLED, per name or per family — the other half of the tiering.
#[test]
fn list_indicators_narrows_by_name_and_by_category() {
    let mut s = authoring_server();
    // Derived: whatever the host binds first, never a hard-coded name.
    let first = vike_rhai::RHAI_INDICATORS.first().expect("the host binds something");
    let one = call_on(&mut s, "list_indicators", json!({ "name": first }));
    assert_eq!(one["result"]["isError"], false, "{one}");
    let rows = one["result"]["structuredContent"]["indicators"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["name"], *first);
    // The two fields a compact roster CANNOT carry, and the reason detail exists at all.
    assert!(rows[0]["params"].is_array(), "a detail row must carry its parameters");
    assert!(rows[0]["outputs"].as_array().is_some_and(|o| !o.is_empty()));
    let category = rows[0]["category"].as_str().unwrap().to_string();

    let family = call_on(&mut s, "list_indicators", json!({ "category": category.to_lowercase() }));
    assert_eq!(family["result"]["isError"], false, "the category match is case-insensitive");
    let fam = family["result"]["structuredContent"]["indicators"].as_array().unwrap();
    assert!(fam.iter().any(|r| r["name"] == *first));
    assert!(fam.iter().all(|r| r["category"] == category.as_str()));

    // A name nobody can call is an ERROR, not an empty list.
    let miss = call_on(&mut s, "list_indicators", json!({ "name": "sma_typo" }));
    assert_eq!(
        text_of(&miss),
        "error [indicators.no_such_indicator]: no indicator named 'sma_typo'"
    );
    let bad = call_on(&mut s, "list_indicators", json!({ "category": "not-a-category" }));
    assert_eq!(bad["result"]["isError"], true);
    let no_category = "error [indicators.no_such_category]: no category 'not-a-category' — \
                       this build has: ";
    assert!(text_of(&bad).starts_with(no_category), "{}", text_of(&bad));
    assert!(text_of(&bad).contains(&category), "{}", text_of(&bad));
}

/// A registry indicator the host HOLDS BACK answers with the host's own REASON, as the server reports it.
/// A build binding the entire registry has nothing to explain and skips — stated rather than silent.
#[test]
fn list_indicators_says_why_a_registry_name_is_not_callable() {
    let held = vike_indicators::registry().iter().find(|m| !vike_rhai::is_callable(m.name));
    let Some(held) = held else {
        return; // nothing is held back in this build
    };
    let resp = call_on(&mut authoring_server(), "list_indicators", json!({ "name": held.name }));
    assert_eq!(resp["result"]["isError"], true, "a name a script cannot call is not an answer");
    let why = vike_rhai::unbound_reason(held.name)
        .expect("a held-back registry indicator must carry a reason");
    let said = format!(
        "error [indicators.not_callable]: '{}' is a vike-indicators indicator a Rhai script \
         cannot call: {why}",
        held.name
    );
    assert_eq!(text_of(&resp), said, "the tool must quote the host's own reason");
}

/// A good script is an `ok: true` ANSWER; a bad one an `ok: false` ANSWER carrying the server's compile error, or the
/// run's refusal of a `.rhai` file, NOT an isError tool failure (the agent reads the error and fixes the script).
#[test]
fn validate_strategy_answers_ok_and_compile_errors_from_the_server() {
    let mut s = authoring_server();
    let good = json!({ "script": "let fast = param(\"fast\", 5.0);\nfn on_bar() {}" });
    let good = call_on(&mut s, "validate_strategy", good);
    assert_eq!(good["result"]["isError"], false, "{good}");
    assert_eq!(good["result"]["structuredContent"], json!({ "ok": true }));
    // A `.rhai` path is also checked as the file a run reads: with no header it is refused under the run's id, and
    // with one it passes.
    let named = json!({ "script": "fn on_bar() {}", "strategy": "trend/x.rhai" });
    let named = call_on(&mut s, "validate_strategy", named);
    let sc = &named["result"]["structuredContent"];
    assert_eq!(sc["ok"], false, "{named}");
    let error = sc["error"].as_str().unwrap_or_default();
    assert!(error.starts_with("error [profile.strategy.file.header_refused]: "), "{error}");
    let headed = "// ```toml\n// [strategy]\n// ```\nfn on_bar() {}";
    let headed = json!({ "script": headed, "strategy": "trend/x.rhai" });
    let headed = call_on(&mut s, "validate_strategy", headed);
    assert_eq!(headed["result"]["structuredContent"], json!({ "ok": true }), "{headed}");

    let bad = call_on(&mut s, "validate_strategy", json!({ "script": "fn on_bar( {" }));
    assert_eq!(bad["result"]["isError"], false, "a compile error is an ANSWER, not a failure");
    let sc = &bad["result"]["structuredContent"];
    assert_eq!(sc["ok"], false);
    assert!(sc["error"].as_str().is_some_and(|e| !e.is_empty()), "{sc}");
}

/// **A `.rs` path is the server's Build**, and its answer is the Build's: this key-less test daemon builds
/// nothing, so the answer is its refusal in its own words, `ok: false`, a refusal the daemon gave.
#[test]
fn validate_strategy_hands_a_rust_file_to_the_servers_build() {
    let args = json!({ "script": "//! x\n", "strategy": "trend/momentum.rs" });
    let resp = call_on(&mut authoring_server(), "validate_strategy", args);
    assert_eq!(resp["result"]["isError"], false, "{resp}");
    let sc = &resp["result"]["structuredContent"];
    assert_eq!(sc["ok"], false, "{sc}");
    let error = sc["error"].as_str().unwrap_or_default();
    assert!(
        error.starts_with(
            "error [backtest.request.build_needs_keys]: BuildStrategyFile refused: this backtesthub has no hub keys"
        ),
        "{error}"
    );
}

/// **A link that dies during the Build is the tool error, never the Build's verdict** (T57): nothing judged the file,
/// so an `ok: false` answer would send the agent to fix a script no server read. The daemon here serves the Build,
/// reads it and hangs up unanswered.
#[test]
fn validate_strategy_reads_a_dropped_link_as_a_tool_error_not_a_verdict() {
    use vike_backtesthub_client::proto::{FEATURE_BUILD_STRATEGY_FILE, PROTO_VERSION, Request};
    use vike_hub_protocol::frame::{read_frame, write_frame};
    use vike_hub_protocol::handshake::{HandshakeFrame, HandshakeReply};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    let daemon = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("the tool dials");
        assert!(matches!(
            read_frame::<_, HandshakeFrame>(&mut stream),
            Ok(HandshakeFrame::Hello { .. })
        ));
        let features = vec!["backtest".to_string(), FEATURE_BUILD_STRATEGY_FILE.to_string()];
        let welcome = HandshakeReply::Welcome {
            proto_version: PROTO_VERSION,
            features,
            nonce: None,
            catalog: None,
        };
        write_frame(&mut stream, &welcome).expect("write Welcome");
        let request = read_frame::<_, Request>(&mut stream);
        assert!(matches!(request, Ok(Request::BuildStrategyFile { .. })), "{request:?}");
    });
    let mut s = Server { backtest_addr: addr.to_string(), ..test_server() };
    let args = json!({ "script": "//! x\n", "strategy": "trend/momentum.rs" });
    let resp = call_on(&mut s, "validate_strategy", args);
    daemon.join().expect("the daemon read the Build and hung up");
    assert_eq!(resp["result"]["isError"], true, "a dead link is no verdict: {resp}");
    assert!(resp["result"]["structuredContent"].get("ok").is_none(), "{resp}");
}

#[test]
fn validate_strategy_missing_script_arg_is_a_tool_error() {
    let resp = call("validate_strategy", json!({}));
    assert_eq!(resp["result"]["isError"], true);
    assert_eq!(text_of(&resp), "validate_strategy requires a `script` string argument");
    let resp = call("validate_strategy", json!({ "script": "x", "strategy": 5 }));
    assert_eq!(text_of(&resp), "validate_strategy: `strategy` must be a path string, got 5");
}

/// The server's starters, its library's files marked `starter = true` (here the checkout's `strategies/`), each named
/// by its path, in path order, and carrying its code; every one compiles on the host and declares its knobs (so it
/// drops straight into run_sweep). That they are exactly the marked files is `vike-trader`'s
/// `templates_asks_the_daemon_for_its_library_starters` (this crate links no header reader).
#[test]
fn list_templates_returns_the_servers_named_parameterized_sources() {
    let library = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../strategies");
    let addr = vike_backtesthub::test_support::spawn_server_reading(
        vike_strategy_lab::stand_in,
        library.clone(),
    );
    let mut server = Server { backtest_addr: addr.to_string(), ..test_server() };
    let resp = call_on(&mut server, "list_templates", json!({}));
    assert_eq!(resp["result"]["isError"], false, "{resp}");
    let ts = resp["result"]["structuredContent"]["templates"].as_array().unwrap();
    let names: Vec<&str> = ts.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert!(!names.is_empty(), "{} serves no starter", library.display());
    assert!(names.windows(2).all(|w| w[0] < w[1]), "in path order: {names:?}");
    for name in &names {
        assert!(
            name.ends_with(".rhai") && library.join(name).is_file(),
            "{name} is no library file"
        );
    }
    for t in ts {
        let (name, code) = (t["name"].as_str().unwrap(), t["code"].as_str().unwrap());
        let params = vike_rhai::discover_params(code)
            .unwrap_or_else(|e| panic!("template {name} must compile: {e}"));
        assert!(!params.is_empty(), "template {name} must expose param()s");
    }
}

/// `profile_template` is the published `profile.json` projected, offline: every table with its key names, each table's
/// keys in full in the schema's order (a key a roster bounds carries its words), and an unknown table refused by id,
/// naming every table. Held to the committed file itself, so a schema change moves the answer with no edit here.
#[test]
fn profile_template_answers_the_published_profile_schema() {
    let schema: Value = serde_json::from_str(PROFILE_SCHEMA).expect("profile.json is JSON");
    let answer =
        |args: Value| call("profile_template", args)["result"]["structuredContent"].clone();
    let published = schema["tables"].as_array().expect("the schema's tables");
    let listed = answer(json!({}));
    let names: Vec<&Value> =
        listed["tables"].as_array().expect("the table list").iter().map(|t| &t["table"]).collect();
    assert_eq!(names, published.iter().map(|t| &t["table"]).collect::<Vec<_>>());
    for table in published {
        let name = table["table"].as_str().expect("a table is named");
        let keys: Vec<&Value> = schema["keys"]
            .as_array()
            .expect("the schema's keys")
            .iter()
            .filter(|key| key["table"] == name)
            .collect();
        let rows = answer(json!({ "table": name }));
        let rows = rows["keys"].as_array().expect("the table's keys");
        let row_keys: Vec<&Value> = rows.iter().map(|row| &row["key"]).collect();
        assert_eq!(row_keys, keys.iter().map(|key| &key["key"]).collect::<Vec<_>>(), "{name:?}");
        for (row, key) in rows.iter().zip(&keys) {
            assert_eq!((&row["type"], &row["required"]), (&key["type"], &key["required"]), "{row}");
            let roster = schema["rosters"]
                .as_array()
                .expect("the schema's rosters")
                .iter()
                .find(|roster| roster["id"] == key["roster_id"]);
            assert_eq!(roster.map(|roster| &roster["members"]), row.get("values"), "{row}");
        }
    }
    let refused = call("profile_template", json!({ "table": "no_such_table" }));
    assert_eq!(refused["result"]["isError"], true, "{refused}");
    let text = refused["result"]["content"][0]["text"].as_str().expect("a text");
    assert!(
        text.starts_with(
            "error [mcp.profile_template.unknown_table]: the backtest profile has no table \
             `no_such_table`; its tables are: \"\", \"data\", "
        ),
        "{text}"
    );
}

/// ⚠ The `tools/list` description ships in EVERY session, whether the tool is called or not, so
/// it must NOT enumerate the roster. It used to — `RHAI_INDICATORS.join(", ")` was spliced in,
/// which cost 13 characters while the host bound three names and would cost kilobytes of every
/// agent's context now that it binds the catalog.
#[test]
fn list_indicators_description_does_not_enumerate_the_set() {
    let resp = server().handle(&req(2, "tools/list", json!({}))).unwrap();
    let tools = resp["result"]["tools"].as_array().unwrap();
    let tool = tools.iter().find(|t| t["name"] == "list_indicators").unwrap();
    let desc = tool["description"].as_str().unwrap();
    assert!(desc.contains("HOST-BOUND"), "{desc}");
    assert!(
        !desc.contains(&vike_rhai::RHAI_INDICATORS.join(", ")),
        "the description must not carry the roster: {desc}"
    );
    // A FIXED ceiling, deliberately independent of the set: the point is that this text cannot
    // grow when an indicator is added.
    const MAX_DESCRIPTION: usize = 700;
    assert!(
        desc.len() <= MAX_DESCRIPTION,
        "the tools/list description is {} bytes — it ships in every session and must stay \
             bounded; describe the tool, do not list its answer",
        desc.len()
    );
    // ...and it must tell the agent how to GET the set, or bounding it just hid the answer.
    assert!(desc.contains("category") && desc.contains("name"), "{desc}");
}

#[test]
fn list_strategies_is_advertised_read_only() {
    let resp = server().handle(&req(3, "tools/list", json!({}))).unwrap();
    let tools = resp["result"]["tools"].as_array().unwrap();
    let tool = tools
        .iter()
        .find(|t| t["name"] == "list_strategies")
        .expect("list_strategies must be advertised in tools/list");
    assert_eq!(tool["annotations"]["readOnlyHint"], true);
}

#[test]
fn list_strategies_without_a_reachable_datahub_is_a_clean_error() {
    // Point at a port nothing is listening on: the connect must fail into a clean tool error,
    // never a panic. (`127.0.0.1:1` refuses immediately.)
    let mut s = Server { datahub_addr: "127.0.0.1:1".to_string(), ..test_server() };
    let resp = s
        .handle(&req(1, "tools/call", json!({ "name": "list_strategies", "arguments": {} })))
        .unwrap();
    assert_eq!(resp["result"]["isError"], true, "an unreachable datahub must error, not panic");
}

/// A minimal, VALID sweep profile (shape errors must never be what a connect test trips on).
const PARAMSCAN_PROFILE: &str = "[data]\nvenue = \"binance\"\nsymbols = [\"BTCUSDT\"]\nkind = \"bar\"\nfrom = \"0\"\nto = \"100000\"\n[strategy]\nname = \"buy_hold\"\n[paramscan]\nfast = [5, 10]\n";

/// The tool's OWN argument checks still fire before any connect. Profile-SHAPE errors (no
/// `[sweep]`/`[walkforward]` table, bad range, unknown strategy) deliberately moved SERVER-side
/// when these tools started shipping the TOML verbatim — one profile parser in the workspace,
/// one error source; the server's `run_paramscan_profile` arm answers them (pinned by
/// `vike-datahub`'s `run_sweep_walkforward_profile_roundtrip` test).
#[test]
fn run_tools_reject_a_missing_profile_arg_before_any_connect() {
    for tool in ["run_sweep", "run_walk_forward"] {
        let resp = call(tool, json!({}));
        assert_eq!(resp["result"]["isError"], true, "{tool}");
        let text = resp["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("profile"), "{tool}: {text}");
    }
}

/// **A `script` is refused before any run starts**, by each run tool, in one text: no inline source
/// rides a profile any more (`vike_client::refusals::RefusalClientBacktestCall`; it used to be injected as
/// `[strategy.params].src`, which the run dropped unread). The test server dials a dead port, so any
/// answer but the refusal would have been the dial's; a `null` script is no script, and dials.
#[test]
fn a_script_is_refused_before_any_run_starts() {
    let refusal = "error [backtest.script_unsupported]: the `script` argument is no longer supported: \
                   put the strategy in a file under strategies/ and name it with `[strategy] file`";
    let text = |resp: &Value| resp["result"]["content"][0]["text"].as_str().unwrap().to_string();
    let profile = "[strategy]\nfile = \"a.rhai\"\n";
    for tool in ["run_backtest", "run_sweep", "run_walk_forward"] {
        let resp = call(tool, json!({ "profile": profile, "script": "fn on_bar() {}" }));
        assert_eq!(resp["result"]["isError"], true, "{tool}");
        assert_eq!(text(&resp), refusal, "{tool}");
        let resp = call(tool, json!({ "profile": profile, "script": null }));
        let dial = "error [cli.backtest.addr.cannot_connect]: cannot connect";
        assert!(text(&resp).starts_with(dial), "{tool}: {}", text(&resp));
    }
}

/// `run_backtest` on a GRID profile is a clean tool error naming `run_sweep`, against the REAL
/// backtesthub — never a single backtest that silently ignored the grid (the daemon's
/// `run_backtest` refusal, `crates/vike-backtesthub/src/backtesthub_server/verbs.rs`'s `run_backtest`). A
/// refused run leaves `vike://backtest/last` empty: only a completed report is remembered.
#[test]
fn run_backtest_on_a_grid_profile_is_refused_and_names_run_sweep() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind ephemeral loopback");
    let addr = listener.local_addr().expect("resolve assigned port");
    let store: std::sync::Arc<dyn vike_data::HistoryStore + Send + Sync> =
        std::sync::Arc::new(vike_data::HistoryStoreMemory::new());
    std::thread::spawn(move || {
        let _ = vike_backtesthub::test_support::serve_with_stand_ins(
            listener,
            store,
            vike_strategy_lab::stand_in,
        );
    });
    // A profile the daemon VALIDATES (so the refusal, not a shape error, is what answers): the
    // axis `size.order_units` is one of the trade size `buy_hold` declares.
    let grid = "[data]\nvenue = \"binance\"\nsymbols = [\"BTCUSDT\"]\nkind = \"bar\"\n\
                interval = \"1d\"\nfrom = \"0\"\nto = \"100000\"\n[account]\ninitial_capital = 1000.0\n\
                [strategy]\nfile = \"trend/buy_hold.rs\"\n[strategy.params]\n\
                size = { order_units = 1.0 }\nsymbol = \"BTCUSDT\"\n[paramscan]\n\
                size.order_units = [1.0, 2.0]\n";
    let mut s = Server { backtest_addr: addr.to_string(), ..test_server() };
    let resp = s
        .handle(&req(
            1,
            "tools/call",
            json!({ "name": "run_backtest", "arguments": { "profile": grid } }),
        ))
        .unwrap();
    assert_eq!(resp["result"]["isError"], true, "a grid profile must not run as one point");
    let text = resp["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("[paramscan]") && text.contains("run_sweep"), "{text}");
    assert!(s.last_backtest.is_none(), "a refused run is not remembered as the last report");
}

/// `run_sweep` answers the SUMMARIZED search from a backtesthub that has it (decision 0078's amendment of 2026-11-19),
/// against the REAL daemon: one row a grid point under the whole report's own keys (`overrides`, `report.<metric id>`,
/// `rank_by`), each row's report a flat metric table with no trade and no block, and `saved_run`, the run whose
/// `report.json` keeps every point, its trade list left out (the owner's word of 2026-12-15). The fallback to the whole report against an older daemon is
/// `crate::tests::cancellation`'s fake, which advertises no summary and is answered the whole `ParamscanReport`.
#[test]
fn run_sweep_answers_each_points_metric_table_and_the_run_that_keeps_it_whole() {
    let folder = tempfile::Builder::new().prefix("vike-mcp-sweep").tempdir().expect("a folder");
    let runs = folder.path().join("runs").join("runs.db");
    // The demo tape's bars: a run over a series holding no bar in its window is refused.
    let store = vike_data::HistoryStoreMemory::new();
    vike_data::demo::seed(&store).expect("the demo tape");
    let addr = vike_backtesthub::test_support::spawn_server_over_saving_to(
        std::sync::Arc::new(store),
        vike_strategy_lab::stand_in,
        runs.clone(),
    );
    let grid = "[data]\nvenue = \"synthetic\"\nsymbols = [\"BTCUSDT\"]\nkind = \"bar\"\n\
                interval = \"1h\"\nfrom = \"2025-01-01\"\nto = \"2025-01-08\"\n\
                [account]\ninitial_capital = 1000.0\n\
                [strategy]\nfile = \"trend/buy_hold.rs\"\n[strategy.params]\n\
                size = { order_units = 1.0 }\nsymbol = \"BTCUSDT\"\n[paramscan]\n\
                size.order_units = [1.0, 2.0, 3.0]\n";
    let mut s = Server { backtest_addr: addr.to_string(), ..test_server() };
    let resp = s
        .handle(&req(
            1,
            "tools/call",
            json!({ "name": "run_sweep", "arguments": { "profile": grid } }),
        ))
        .unwrap();
    assert_eq!(resp["result"]["isError"], false, "{resp}");
    let sweep = &resp["result"]["structuredContent"]["sweep"];
    assert_eq!((&sweep["total"], &sweep["rank_by"]), (&json!(3), &json!("sharpe")), "{sweep}");
    let rows = sweep["rows"].as_array().expect("the rows");
    assert_eq!(rows.len(), 3, "every point, paged in by the client: {sweep}");
    for row in rows {
        assert_eq!(row["overrides"][0][0], "size.order_units", "{row}");
        let table = row["report"].as_object().expect("a metric table");
        assert!(table.contains_key("sharpe") && table.contains_key("n_trades"), "{row}");
        assert!(table.values().all(|v| !v.is_array() && !v.is_object()), "flat: {row}");
    }
    let saved_run = sweep["saved_run"].as_str().expect("the run the daemon saved");
    let report = vike_runs::read_document(&runs.join(saved_run), vike_runs::REPORT_FILE);
    let whole: Value = serde_json::from_slice(&report.expect("its report.json"))
        .expect("its report.json is the whole report");
    assert_eq!(whole["rows"].as_array().map(Vec::len), Some(3));
    assert!(whole["rows"][0]["report"]["per_symbol_pnl"].is_array(), "each point whole: {whole}");
}

/// **`run_backtest` answers the run's SUMMARY unless `whole: true`, and `read_trades` pages its trades only where its
/// profile kept the list** (decision 0078's amendments of 2026-12-28), against the REAL daemon over a month of the demo
/// tape's hours, hundreds of trades. By default the run keeps no list: the summary names the run and its trade count,
/// `whole: true` lists no trade and names how many it closed, and `read_trades` is refused in words naming the key.
/// With `[report] closed_trades_list = true` the summary still lists no trade, `whole: true` answers the daemon's
/// report text byte for byte as `BacktesthubClient::run_backtest` reads it, with no `structuredContent`, and the pages
/// of `read_trades` put together are the whole report's closed trades, in order. Each run `fresh`, so none is answered
/// from another. Prints each answer's bytes, and what the whole one cost the way it was built before.
#[test]
fn run_backtest_answers_its_summary_unless_whole_and_read_trades_pages_only_a_kept_list() {
    let folder = tempfile::Builder::new().prefix("vike-mcp-summary").tempdir().expect("a folder");
    let store = vike_data::HistoryStoreMemory::new();
    vike_data::demo::seed(&store).expect("the demo tape");
    let addr = vike_backtesthub::test_support::spawn_server_over_saving_to(
        std::sync::Arc::new(store),
        vike_strategy_lab::stand_in,
        folder.path().join("runs").join("runs.db"),
    );
    // Flat at every bar it is invited, out an hour later: a trade every other bar.
    let profile = "[data]\nvenue = \"synthetic\"\nsymbols = [\"BTCUSDT\"]\nkind = \"bar\"\n\
                   interval = \"1h\"\nfrom = \"2025-01-01\"\nto = \"2025-02-01\"\n\
                   [account]\ninitial_capital = 100000.0\n\
                   [strategy]\nfile = \"trend/momentum.rs\"\n[strategy.params]\n\
                   qty = 0.01\ntime_limit_ms = 3600000\nvenue = \"synthetic\"\n";
    let keeping = format!("{profile}[report]\nclosed_trades_list = true\n");
    let mut s = Server { backtest_addr: addr.to_string(), ..test_server() };
    // Each call answered, or refused when `refused` says so.
    let mut call = |name: &str, args: Value, refused: bool| {
        let resp = s
            .handle(&req(1, "tools/call", json!({ "name": name, "arguments": args })))
            .expect("a response");
        assert_eq!(resp["result"]["isError"], refused, "{name}: {resp}");
        resp
    };

    // By default: every statistic counts every trade, and no answer lists one.
    let unlisted = call("run_backtest", json!({ "profile": profile, "fresh": true }), false);
    // A fresh run's summary answer states how long its phases took, as a whole one does (`backtest_body`).
    let phases = &unlisted["result"]["structuredContent"]["phases"];
    assert!(phases["engine_ms"].is_u64(), "a fresh run's phases: {unlisted}");
    let unlisted = &unlisted["result"]["structuredContent"]["summary"];
    let unlisted_run = unlisted["run"].as_str().filter(|run| !run.is_empty()).expect("its run");
    let counted = unlisted["n_trades"].as_u64().expect("its trade count") as usize;
    assert!(counted > 100, "{counted} trades");
    let whole =
        call("run_backtest", json!({ "profile": profile, "fresh": true, "whole": true }), false);
    let text = whole["result"]["content"][0]["text"].as_str().expect("the whole answer's text");
    let answer: Value = serde_json::from_str(text).expect("the whole answer is one JSON value");
    let closed = &answer["report"]["closed_trades"];
    assert_eq!(closed["trades"].as_array().map(Vec::len), Some(0), "no trade listed: {closed}");
    assert_eq!(closed["trades_of"], json!(counted), "the count it closed: {closed}");
    let unlisted_bytes = whole["result"].to_string().len();
    let read = json!({ "run": unlisted_run, "page": 0, "page_size": 50 });
    let refused = call("read_trades", read, true);
    let said = refused["result"]["content"][0]["text"].as_str().expect("its words");
    assert!(said.contains("[report] closed_trades_list = true"), "names the key: {said}");

    // With the key: the list, saved and answered.
    let profile = keeping.as_str();
    let summarized = call("run_backtest", json!({ "profile": profile, "fresh": true }), false);
    let summary = &summarized["result"]["structuredContent"]["summary"];
    assert!(summarized["result"]["structuredContent"].get("report").is_none(), "{summarized}");
    let run = summary["run"].as_str().filter(|run| !run.is_empty()).expect("the run it names");
    let n_trades = summary["n_trades"].as_u64().expect("its trade count") as usize;
    let listed = &summary["results"]["closed_trades"]["trades"];
    assert!(listed.as_array().is_none_or(Vec::is_empty), "no trade listed: {listed}");

    let whole =
        call("run_backtest", json!({ "profile": profile, "fresh": true, "whole": true }), false);
    assert!(whole["result"].get("structuredContent").is_none(), "one copy only: {whole}");
    let text = whole["result"]["content"][0]["text"].as_str().expect("the whole answer's text");
    let mut client = vike_backtesthub_client::BacktesthubClient::connect(addr).expect("the daemon");
    client.set_fresh(true);
    let report = client.run_backtest(profile).expect("the plain verb's report");
    let at = "{\"report\":".len();
    assert_eq!(text.get(at..at + report.len()), Some(report.as_str()), "byte for byte");
    let answer: Value = serde_json::from_str(text).expect("the whole answer is one JSON value");
    let rows = answer["report"]["closed_trades"]["trades"].as_array().expect("the closed trades");
    assert!(n_trades > 100 && rows.len() == n_trades, "{n_trades} trades, {} rows", rows.len());

    let mut paged = Vec::new();
    for page in 0.. {
        let read = call("read_trades", json!({ "run": run, "page": page, "page_size": 50 }), false);
        let read = &read["result"]["structuredContent"];
        assert_eq!(read["total"], json!(n_trades), "{read}");
        let trades = read["trades"].as_array().expect("a page");
        if trades.is_empty() {
            break;
        }
        paged.extend(trades.iter().cloned());
    }
    assert_eq!(paged.len(), n_trades);
    for (trade, row) in paged.iter().zip(rows) {
        for key in ["entry_timestamp", "exit_timestamp", "entry_price", "exit_price"] {
            assert_eq!(trade[key], row[key], "{key}: {trade} against {row}");
        }
    }

    // What the whole answer cost the way it was built before: a tree of the report, rendered pretty, and a second copy.
    let tree = json!({ "report": serde_json::from_str::<Value>(&report).expect("the report") });
    let before = json!({ "content": [{ "type": "text", "text": render(&tree) }], "structuredContent": tree });
    let bytes = |v: &Value| v.to_string().len();
    eprintln!(
        "run_backtest answer bytes ({n_trades} trades): summary {}, whole {}, whole before {}, whole keeping no \
         list {unlisted_bytes}",
        bytes(&summarized["result"]),
        bytes(&whole["result"]),
        bytes(&before)
    );
}

/// `run_walk_forward` answers its report without the stitched curve unless `include_curve` asks for it (decision 0078's
/// amendment of 2026-11-24): every other key stays, and a value that is no boolean is refused by name.
#[test]
fn run_walk_forward_leaves_the_stitched_curve_out_unless_asked() {
    let report = json!({
        "steps": [],
        "overall": { "sharpe": 1.0 },
        "equity_curve": [1000.0, 1050.0],
        "profitable_step_share": 1.0,
    });
    let mut without = report.clone();
    without.as_object_mut().expect("an object").remove("equity_curve");
    assert_eq!(bounded_walkforward(report.clone(), false), json!({ "walkforward": without }));
    assert_eq!(bounded_walkforward(report.clone(), true), json!({ "walkforward": report }));
    let args = json!({ "profile": "x", "include_curve": "yes" });
    let refused = run_args::<RunWalkForwardArgs>("run_walk_forward", &args).err();
    assert_eq!(refused.as_deref(), Some("`include_curve` must be true or false, got \"yes\""));
}

#[test]
fn remote_run_tools_without_a_reachable_datahub_are_clean_errors() {
    // Point at a port nothing is listening on (`127.0.0.1:1` refuses immediately): each remote
    // tool's connect failure must be a clean tool error, never a panic — same pin as
    // `list_strategies_without_a_reachable_datahub_is_a_clean_error`.
    let mut s = Server { datahub_addr: "127.0.0.1:1".to_string(), ..test_server() };
    let wf_profile = format!("{PARAMSCAN_PROFILE}[walkforward]\nn_splits = 4\n");
    for (tool, args) in [
        ("run_sweep", json!({ "profile": PARAMSCAN_PROFILE })),
        ("run_walk_forward", json!({ "profile": wf_profile })),
        ("list_series", json!({})),
    ] {
        let resp =
            s.handle(&req(1, "tools/call", json!({ "name": tool, "arguments": args }))).unwrap();
        assert_eq!(resp["result"]["isError"], true, "{tool} must error, not panic");
        let text = resp["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("cannot connect"), "{tool}: {text}");
    }
}
