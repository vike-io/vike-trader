//! `tools/call` for everything that is not the preview gate: the strategy-authoring tools, every error
//! shape, the refusal of a withheld tool, the tools that dial something that is not there.

use serde_json::json;

use super::harness::{FakeDaemon, Golden, Seen, Session, World};

/// The strategy-authoring calls, each answered by the backtesthub (`crates/vike-mcp/src/backtest_tools.rs`'s
/// module doc): a bad script is an `ok: false` answer from one and a tool error from another, and neither is
/// the wire's business to unify.
fn authoring_calls(session: &mut Session) {
    let good =
        "let fast = param(\"fast\", 10);\nlet slow = param(\"slow\", 20.5);\nfn on_bar() { }\n";
    let broken = "fn on_bar( {";
    session.tool("validate_strategy", json!({ "script": good }));
    session.tool("validate_strategy", json!({ "script": broken }));
    session.tool("validate_strategy", json!({ "script": "let x = no_such_function();" }));
    session.tool("validate_strategy", json!({}));
    session.tool("validate_strategy", json!({ "script": 7 }));
    session.tool("validate_strategy", json!({ "script": "//! x\n", "strategy": "trend/x.rs" }));
    session.tool("discover_params", json!({ "script": good }));
    session.tool("discover_params", json!({ "script": "fn on_bar() { }" }));
    session.tool("discover_params", json!({ "script": broken }));
    session.tool("discover_params", json!({}));
    session.tool("list_templates", json!({}));
    session.tool("list_indicators", json!({}));
    session.tool("list_indicators", json!({ "name": "sma" }));
    session.tool("list_indicators", json!({ "name": "no_such_indicator" }));
    session.tool("list_indicators", json!({ "name": "   " }));
    session.tool("list_indicators", json!({ "category": "no_such_category" }));
    // A `.rhai` path is checked as the file a run reads: this one has no header, which the run refuses.
    session.tool("validate_strategy", json!({ "script": good, "strategy": "trend/x.rhai" }));
}

/// The authoring tools against the REAL backtesthub, key-less on loopback in this process: its answers, and a
/// `.rs` check, which this daemon refuses to build (it holds no keys), answered `ok: false` in its words. It has no
/// strategy library, so `list_templates` answers none: a starter is a library FILE, and pinning its text here would
/// redden this golden on every edit of one (`crates/vike-mcp/src/tests/research_tools.rs` reads them).
pub(super) fn authoring_tools() -> Vec<Golden> {
    let addr =
        vike_backtesthub::test_support::spawn_server(vike_strategy_lab::stand_in).to_string();
    let world = World::empty().scrub(&addr, "<daemon-addr>");
    let mut session = Session::start("tools.authoring", world, &["--backtest-addr", &addr]);
    authoring_calls(&mut session);
    vec![
        session
            .finish()
            .what("the authoring tools: the backtesthub's answers and error shapes")
            .golden(),
    ]
}

/// The same calls with no backtesthub: an argument error before any dial, every other the dial's refusal.
pub(super) fn authoring_without_a_server() -> Vec<Golden> {
    let mut session = Session::start("tools.authoring_no_server", World::empty(), &[]);
    authoring_calls(&mut session);
    vec![
        session
            .finish()
            .what("the authoring tools with no backtesthub: a refusal, never an answer")
            .golden(),
    ]
}

/// What a bad call answers, for every tool that can be called badly and for no tool at all.
pub(super) fn tool_errors() -> Vec<Golden> {
    let mut session = Session::start("tools.errors", World::empty(), &[]);
    session.tool("no_such_tool", json!({}));
    session.rpc("tools/call", json!({}));
    session.rpc("tools/call", json!({ "name": "validate_strategy", "arguments": 5 }));
    for tool in [
        "submit_order",
        "cancel_order",
        "modify_order",
        "flatten",
        "close_all",
        "set_trading_state",
        "mass_cancel",
        "mount_strategy",
        "unmount_strategy",
        "set_setting",
        "delete_series",
    ] {
        session.tool(tool, json!({}));
    }
    let order = |extra: serde_json::Value| {
        let mut args = json!({ "venue": "sim", "symbol": "BTCUSDT", "side": 1, "qty": 1.0 });
        for (k, v) in extra.as_object().expect("extra arguments are an object") {
            args[k] = v.clone();
        }
        args
    };
    session.tool("submit_order", order(json!({ "side": "buy" })));
    session.tool("submit_order", order(json!({ "qty": 0.0 })));
    session.tool("submit_order", order(json!({ "order_type": "no_such_type" })));
    session.tool("submit_order", order(json!({ "order_type": "limit" })));
    session.tool("submit_order", order(json!({ "account": "not a label!" })));
    // The rules both doors judge a submit and a modify by (`vike_client::verbs`), in one order and one case.
    session.tool("submit_order", order(json!({ "trail": 5.0, "time_in_force": "ioc" })));
    session.tool("submit_order", order(json!({ "order_type": "pegged", "peg": "near" })));
    session.tool("modify_order", json!({ "order_client_id": "c-1" }));
    session.tool("set_trading_state", json!({ "state": "no_such_state" }));
    let mount = json!({ "venue": "sim", "symbol": "BTCUSDT", "interval": "1m" });
    session.tool("mount_strategy", mount.clone());
    // The retired sources are no arguments: a call naming only them names no file.
    let mut retired = mount.clone();
    retired["name"] = json!("spread_maker");
    retired["rhai"] = json!("a.rhai");
    session.tool("mount_strategy", retired);
    let mut bad_params = mount;
    bad_params["strategy"] = json!("spread_maker.rs");
    bad_params["params"] = json!(5);
    session.tool("mount_strategy", bad_params);
    let delete = json!({ "kind": "bar", "venue": "binance", "produced_by": "klines:" });
    for extra in [
        json!({ "produced_by": "crates/vike-data/src/klines.rs" }),
        json!({ "symbol": "BTCUSDT", "group": "G" }),
        json!({ "group": "G", "interval": "1h" }),
        json!({ "symbol": "BTC*" }),
        json!({ "symbol": "" }),
        json!({ "kind": "no_such_kind" }),
    ] {
        let mut args = delete.clone();
        for (k, v) in extra.as_object().expect("extra arguments are an object") {
            args[k] = v.clone();
        }
        session.tool("delete_series", args);
    }
    // An argument under its name from before the renames is refused naming the new one.
    let renamed = json!({ "venue": "sim", "symbol": "BTCUSDT", "interval": "1m", "file": "s.rs" });
    session.tool("mount_strategy", renamed);
    session.tool("unmount_strategy", json!({ "controller_id": "sim__BTCUSDT__1m" }));
    // A background run's: no run named, a run id that is no `<tool>:<job id>`.
    for tool in ["run_status", "cancel_run"] {
        session.tool(tool, json!({}));
        session.tool(tool, json!({ "run_id": "run-0-1" }));
    }
    // A `background` that is no boolean is the foreground call's, refused before it dials.
    session.tool("run_backtest", json!({ "profile": "x", "background": "yes" }));
    vec![session.finish().what("every bad call: `isError` bodies, no preview, no token").golden()]
}

/// The refusal of a tool the operator's launch withheld, by profile and by name, and a resource
/// reached around it.
pub(super) fn withheld_tools() -> Vec<Golden> {
    let order = json!({ "venue": "sim", "symbol": "BTCUSDT", "side": 1, "qty": 1.0 });
    let mut read_only =
        Session::start("withheld.read-only", World::empty(), &["--profile", "read-only"]);
    read_only.tool("submit_order", order.clone());
    read_only.tool("delete_series", json!({ "kind": "bar", "venue": "binance" }));
    read_only.tool("no_such_tool", json!({}));

    let mut offline = Session::start("withheld.offline", World::empty(), &["--profile", "offline"]);
    offline.tool("submit_order", order.clone());
    // A strategy check asks the backtesthub, and this ring opens no socket.
    offline.tool("validate_strategy", json!({ "script": "fn on_bar() { }" }));
    offline.tool("run_backtest", json!({ "profile": "x" }));
    offline.tool("list_series", json!({}));
    offline.tool("node_snapshot", json!({}));
    offline.tool("health_node", json!({}));
    offline.tool("report", json!({}));

    let mut denied = Session::start(
        "withheld.deny",
        World::empty(),
        &["--deny-tool", "submit_order", "--deny-tool", "run_backtest"],
    );
    denied.tool("submit_order", order);
    // A deferred tool that is withheld stays inline: refused and answered at once.
    denied.tool("run_backtest", json!({ "profile": "x" }));
    denied.tool("cancel_order", json!({ "order_client_id": "c-1" }));

    let mut profile_and_deny = Session::start(
        "withheld.read-only-and-deny",
        World::empty(),
        &["--profile", "read-only", "--deny-tool", "validate_strategy"],
    );
    profile_and_deny.tool("validate_strategy", json!({ "script": "fn on_bar() { }" }));
    profile_and_deny.tool("submit_order", json!({}));

    [read_only, offline, denied, profile_and_deny]
        .into_iter()
        .map(|s| {
            s.finish().what("a withheld tool is refused by name; no preview, no token").golden()
        })
        .collect()
}

/// The node reads with no `--node`.
pub(super) fn node_reads_without_a_node() -> Vec<Golden> {
    let mut session = Session::start("tools.node_reads_no_node", World::empty(), &[]);
    session.tool("node_snapshot", json!({}));
    session.tool("strategy_status", json!({}));
    session.tool("settings_show", json!({}));
    session.tool("health_node", json!({}));
    session.tool("report", json!({}));
    vec![
        session
            .finish()
            .what("the node reads, no `--node`: an error, never an empty answer")
            .golden(),
    ]
}

/// A `--node` nothing listens on, with a key to present: `health_node` answers it as a RESULT, a
/// `verdict` of FAIL and the rows that say why, and `report` as an error, with its own argument errors
/// answered before any dial and an account it is not given asked for.
pub(super) fn node_reads_against_a_dead_node() -> Vec<Golden> {
    let world = World::with_device("DUMMY-observe-key-for-mcp-wire");
    let mut session =
        Session::start("tools.node_reads_dead_node", world, &["--node", "127.0.0.1:1"]);
    session.tool("health_node", json!({}));
    session
        .tool("report", json!({ "venue": "binance", "cash": 1000.0, "periods_per_year": 252.0 }));
    session.tool("report", json!({ "cash": 1000.0 }));
    session.tool("report", json!({ "cash": "a lot" }));
    session.tool("report", json!({ "periods_per_year": [] }));
    vec![
        session
            .finish()
            .what("a dead node: `health_node` is a normal FAIL, `report` an error")
            .golden(),
    ]
}

/// The tools that dial a hub, against a port nothing listens on, and their argument errors, which
/// cost no socket.
pub(super) fn dead_daemons() -> Vec<Golden> {
    let mut session = Session::start("tools.dead_daemons", World::empty(), &[]);
    session.tool("run_backtest", json!({ "profile": "[strategy]\nname = \"buy_hold\"\n" }));
    session.tool("run_backtest", json!({}));
    session.tool("run_sweep", json!({ "profile": "x", "rank_by": "sharpe", "trials": 8 }));
    session.tool("run_sweep", json!({}));
    session.tool("run_sweep", json!({ "profile": "x", "optimizer": 5 }));
    session.tool("run_sweep", json!({ "profile": "x", "trials": [] }));
    session.tool("run_walk_forward", json!({ "profile": "x" }));
    session.tool("run_walk_forward", json!({}));
    session.tool("read_trades", json!({ "run": "0-1", "page": 1 }));
    session.tool("read_trades", json!({}));
    session.tool("read_trades", json!({ "run": "0-1", "page_size": -1 }));
    session.tool("list_strategies", json!({}));
    session.tool("list_series", json!({}));
    session.tool("list_series", json!({ "venue": 5 }));
    vec![
        session
            .finish()
            .what("the hub tools against a dead port, and their argument errors")
            .golden(),
    ]
}

/// **Every tool that dials a hub dials it keyed**: the box's store holds a device key the fake lists at
/// the role `control`, the fake verifies each signature under it, and each scope is the one `vike-trader`'s
/// verb asks for.
pub(super) fn keyed_dials() -> Vec<Golden> {
    const OBSERVE: &str = "DUMMY-observe-key-for-mcp-wire";
    const CONTROL: &str = "DUMMY-control-key-for-mcp-wire";
    let daemon = FakeDaemon::keyed(OBSERVE, CONTROL);
    let world = World::with_device(CONTROL).scrub(&daemon.addr, "<daemon-addr>");
    let mut session = Session::start(
        "tools.keyed_dials",
        world,
        &["--addr", &daemon.addr, "--backtest-addr", &daemon.addr],
    );
    session.tool("run_backtest", json!({ "profile": "answer-backtest" }));
    session.tool("run_sweep", json!({ "profile": "answer-sweep" }));
    session.tool("run_walk_forward", json!({ "profile": "answer-walk" }));
    session.tool("list_strategies", json!({}));
    session.tool("list_series", json!({}));
    let golden = session.finish().what("a keyed hub, and a store holding its keys").golden();
    let dials = [
        ("Write", "answer-backtest"),
        ("Write", "answer-sweep"),
        ("Write", "answer-walk"),
        ("Read", "ListStrategies"),
        ("Read", "Inventory"),
    ];
    for (scope, request) in dials {
        assert_eq!(daemon.next_open(), Seen::Authed(scope.to_string()), "{request}");
        assert_eq!(daemon.next_open(), Seen::Request(request.to_string()));
    }
    vec![golden]
}

/// The same hub with no keys on this box: refused at the handshake, naming what to file.
pub(super) fn keyed_hub_and_no_keys() -> Vec<Golden> {
    let daemon = FakeDaemon::keyed("a", "b");
    let world = World::empty().scrub(&daemon.addr, "<daemon-addr>");
    let mut session = Session::start(
        "tools.keyed_hub_no_keys",
        world,
        &["--addr", &daemon.addr, "--backtest-addr", &daemon.addr],
    );
    session.tool("run_backtest", json!({ "profile": "x" }));
    session.tool("run_sweep", json!({ "profile": "x" }));
    session.tool("run_walk_forward", json!({ "profile": "x" }));
    session.tool("list_strategies", json!({}));
    session.tool("list_series", json!({}));
    vec![session.finish().what("a keyed hub, and a store holding no keys").golden()]
}
