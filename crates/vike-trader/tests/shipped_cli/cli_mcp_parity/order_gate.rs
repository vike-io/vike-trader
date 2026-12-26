//! The one order gate, both doors: each row of the golden `order_gate.json` asked of the CLI.

use super::*;

// ---- the one order gate, both doors (the owner's D1-D5 of 2026-11-24) ------------------------------

/// What the MCP server answered each row of [`GATE_ROWS`]: the golden `order_gate.json`, recorded by
/// `crates/vike-mcp/tests/shipped_mcp/mcp_wire_snapshot/gate.rs`'s `order_gate` against a paper node.
const ORDER_GATE: &str =
    include_str!("../../../../vike-mcp/tests/fixtures/mcp_wire/order_gate.json");

/// The paper node both doors are asked against: the golden's venue and token, so a row's argv and its MCP
/// arguments name one book.
const GATE_VENUE: &str = "polymarket";
const GATE_TOKEN: &str = "MCP_WIRE_TOKEN";
const GATE_OBSERVE_KEY: &str = "DUMMY-observe-key-for-the-order-gate-rows";
const GATE_CONTROL_KEY: &str = "DUMMY-control-key-for-the-order-gate-rows";

/// **One input, both doors** (`vike_client::order_gate::judge` is the one rule; its own tests pin it verb by verb). A
/// row is the MCP tool and its arguments as the golden records them (`gate.rs`'s `ORDER_GATE_CALLS`, but the golden
/// scrubs the resting order's pinned id `Rest1` as the second id it saw, `<minted-order-client-id-2>`), the same ask of
/// the shipped CLI one-shot (after `trade`, before `--node`), and the id BOTH must refuse with, `None` where both pass.
/// Both run against a paper node at this box's `policy.order_value_max` of 1, after the same two orders: a
/// market warm-up (so the node publishes the book and its value) and the resting limit `Rest1`, 1 at 0.5.
///
/// Pinned by the unit tests only, because a paper node cannot show them: a combo over the cap by a leg limit (the
/// paper book trades one token, a combo needs two), an exit list under a covered position (no paper fill makes one),
/// a bracket and the account, venue, symbol and reconcile verbs (one door: `NOT_ON_THE_MCP`), and a refused delete
/// provenance (no datahub here; `vike-data`'s `a_refused_provenance_plan_is_one_typed_refusal` and the MCP's
/// `a_refused_provenance_plan_issues_no_token_and_the_confirm_asks_again`).
struct GateRow {
    tool: &'static str,
    arguments: &'static str,
    argv: &'static [&'static str],
    id: Option<&'static str>,
}

const OVER: Option<&str> = Some("order.edge.over_max_notional");
const CHARSET: Option<&str> = Some("order.edge.order_client_id_charset");

const GATE_ROWS: &[GateRow] = &[
    GateRow {
        tool: "submit_order",
        arguments: r#"{"order_type": "limit", "price": 0.5, "qty": 10.0, "side": 1, "symbol": "MCP_WIRE_TOKEN", "venue": "polymarket"}"#,
        argv: &["order", "submit", GATE_VENUE, GATE_TOKEN, "buy", "10", "@0.5"],
        id: OVER,
    },
    GateRow {
        tool: "submit_order",
        arguments: r#"{"order_client_id": "BAD-ID-1", "qty": 1.0, "side": 1, "symbol": "MCP_WIRE_TOKEN", "venue": "polymarket"}"#,
        argv: &[
            "order",
            "submit",
            GATE_VENUE,
            GATE_TOKEN,
            "buy",
            "1",
            "@market",
            "--order-client-id",
            "BAD-ID-1",
        ],
        id: CHARSET,
    },
    GateRow {
        tool: "submit_order",
        arguments: r#"{"order_type": "limit", "price": 0.5, "qty": 1.0, "side": 1, "symbol": "MCP_WIRE_TOKEN", "venue": "nosuchvenue"}"#,
        argv: &["order", "submit", "nosuchvenue", GATE_TOKEN, "buy", "1", "@0.5"],
        id: Some("order.edge.venue_not_mounted"),
    },
    GateRow {
        tool: "submit_order_list",
        arguments: r#"{"limit_price": 0.5, "qty": 10.0, "shape": "oco", "side": 1, "stop_price": 0.6, "symbol": "MCP_WIRE_TOKEN", "venue": "polymarket"}"#,
        argv: &[
            "order", "oco", GATE_VENUE, GATE_TOKEN, "buy", "10", "--limit", "0.5", "--stop", "0.6",
        ],
        id: OVER,
    },
    GateRow {
        tool: "submit_order_list",
        arguments: r#"{"limit_price": 0.5, "order_client_ids": "BAD-1,Good2", "qty": 1.0, "shape": "oco", "side": 1, "stop_price": 0.6, "symbol": "MCP_WIRE_TOKEN", "venue": "polymarket"}"#,
        argv: &[
            "order",
            "oco",
            GATE_VENUE,
            GATE_TOKEN,
            "buy",
            "1",
            "--limit",
            "0.5",
            "--stop",
            "0.6",
            "--order-client-id",
            "BAD-1",
            "--order-client-id",
            "Good2",
        ],
        id: CHARSET,
    },
    GateRow {
        tool: "submit_combo",
        arguments: r#"{"legs": [{"limit": 0.5, "ratio": 1, "symbol": "MCP_WIRE_TOKEN"}, {"limit": 0.4, "ratio": -1, "symbol": "OTHER"}], "order_client_id": "BAD-ID-2", "qty": 1.0, "side": 1, "venue": "polymarket"}"#,
        argv: &[
            "order",
            "combo",
            GATE_VENUE,
            "buy",
            "1",
            "--leg",
            "MCP_WIRE_TOKEN:1@0.5",
            "--leg",
            "OTHER:-1@0.4",
            "--order-client-id",
            "BAD-ID-2",
        ],
        id: CHARSET,
    },
    // D3: a modify measured from the resting order, its qty raised with no price, and its price alone.
    GateRow {
        tool: "modify_order",
        arguments: r#"{"new_qty": 10.0, "order_client_id": "<minted-order-client-id-2>"}"#,
        argv: &["order", "modify", "Rest1", "--qty", "10"],
        id: OVER,
    },
    GateRow {
        tool: "modify_order",
        arguments: r#"{"new_price": 2.0, "order_client_id": "<minted-order-client-id-2>"}"#,
        argv: &["order", "modify", "Rest1", "--price", "2"],
        id: OVER,
    },
    // An id that already exists is warned of on both doors, never refused.
    GateRow {
        tool: "cancel_order",
        arguments: r#"{"order_client_id": "BAD-ID-3"}"#,
        argv: &["order", "cancel", "BAD-ID-3"],
        id: None,
    },
    // No ceiling blocks an exit, at a cap of 1 with a position open or not.
    GateRow {
        tool: "flatten",
        arguments: r#"{"symbol": "MCP_WIRE_TOKEN", "venue": "polymarket"}"#,
        argv: &["position", "flatten", GATE_VENUE, GATE_TOKEN],
        id: None,
    },
    GateRow {
        tool: "close_all",
        arguments: r#"{"venue": "polymarket"}"#,
        argv: &["position", "close-all", GATE_VENUE],
        id: None,
    },
    GateRow { tool: "close_all", arguments: "{}", argv: &["position", "close-all"], id: None },
    GateRow {
        tool: "mass_cancel",
        arguments: r#"{"venue": "polymarket"}"#,
        argv: &["order", "mass-cancel", GATE_VENUE],
        id: None,
    },
];

/// The id a refusal is rendered under (`error [<id>]: ...`), wherever the door's prefix put it.
fn refusal_id(text: &str) -> Option<String> {
    let (_, rest) = text.split_once("error [")?;
    Some(rest.split_once(']')?.0.to_string())
}

/// The paper node the CLI rows run against, at this box's ceiling 1, after the two orders the golden stands on. One
/// per test process: no row sends anything (a refused one is not sent, a passing one stops at its confirm).
fn gate_node() -> &'static (String, String) {
    static NODE: std::sync::OnceLock<(String, String)> = std::sync::OnceLock::new();
    NODE.get_or_init(|| {
        let (mount, addr, _publisher) = vike_tradehub::test_support::spawn_paper_node(
            vike_strategy_lab::makers::spread_maker::SpreadMaker::from_params,
            vike_model::Venue::from_word(GATE_VENUE).expect("a venue word"),
            GATE_TOKEN,
            common::fixture_keys(GATE_OBSERVE_KEY, GATE_CONTROL_KEY),
            None,
            None,
            Vec::new(),
        );
        // The node and its settings live as long as this test process.
        std::mem::forget(mount);
        let dir = common::device_settings_dir(GATE_CONTROL_KEY);
        let settings = dir.path().to_str().expect("a UTF-8 tempdir").to_string();
        std::mem::forget(dir);
        let env = [("VIKE_SETTINGS_DIR", settings.as_str())];
        let cap = common::run(&["config", "set", "policy.order_value_max", "1"], &env);
        assert!(cap.status.success(), "the cap row: {}", String::from_utf8_lossy(&cap.stderr));
        let node = addr.to_string();
        for order in [
            &["order", "submit", GATE_VENUE, GATE_TOKEN, "buy", "1", "@market"][..],
            &[
                "order",
                "submit",
                GATE_VENUE,
                GATE_TOKEN,
                "buy",
                "1",
                "@0.5",
                "--order-client-id",
                "Rest1",
            ],
        ] {
            let argv: Vec<&str> = ["trade"]
                .into_iter()
                .chain(order.iter().copied())
                .chain(["--node", &node, "--yes"])
                .collect();
            let out = common::run(&argv, &env);
            assert!(out.status.success(), "{order:?}: {}", String::from_utf8_lossy(&out.stderr));
        }
        assert!(
            vike_log::poll::wait_until(std::time::Duration::from_secs(30), || {
                node_order_ids(addr).iter().any(|id| id == "Rest1")
            }),
            "the resting order never reached the node's frame"
        );
        (node, settings)
    })
}

/// The orders the node's frame holds, by id, on a fresh observe connection.
fn node_order_ids(addr: impl std::net::ToSocketAddrs) -> Vec<String> {
    let observer =
        vike_tradehub_client::TradehubCoreHandle::connect(addr, GATE_OBSERVE_KEY.as_bytes())
            .expect("observe connect");
    let folded = || observer.snapshot().sequence > 0;
    vike_log::poll::wait_until(std::time::Duration::from_secs(10), folded);
    // each key said through the reader's table the frame was read into
    let sessions = vike_tradehub_client::observe_decode::reader_sessions();
    observer
        .snapshot()
        .orders
        .iter()
        .map(|o| sessions.render(o.order_client_id).as_str().to_owned())
        .collect()
}

/// The MCP's answer to `row`, off the golden: its refusal's text, or its preview's `structuredContent`.
fn mcp_answer(row: &GateRow) -> Result<Value, String> {
    let golden: Value = serde_json::from_str(ORDER_GATE).expect("the golden is JSON");
    let wanted: Value = serde_json::from_str(row.arguments).expect("a row's arguments are JSON");
    let steps = golden["transcript"].as_array().expect("the golden is a transcript");
    let id = steps
        .iter()
        .map(|step| &step["send"])
        .find(|send| {
            send["method"] == "tools/call"
                && send["params"]["name"] == row.tool
                && send["params"]["arguments"] == wanted
        })
        .unwrap_or_else(|| panic!("order_gate.json never calls `{}` {}", row.tool, row.arguments))
        ["id"]
        .clone();
    let result = &steps.iter().find(|step| step["recv"]["id"] == id).unwrap_or_else(|| {
        panic!("order_gate.json never answers `{}` {}", row.tool, row.arguments)
    })["recv"]["result"];
    if result["isError"] == true {
        return Err(result["content"][0]["text"].as_str().unwrap_or_default().to_string());
    }
    Ok(result["structuredContent"].clone())
}

/// Both doors, one row: the same id refused, or both past the gate; the node's order list unchanged.
fn check_gate_row(row: &GateRow) {
    let (node, settings) = gate_node();
    let mcp = mcp_answer(row);
    let mcp_id = mcp.as_ref().err().and_then(|text| refusal_id(text));
    assert_eq!(mcp_id.as_deref(), row.id, "MCP `{}` {}: {mcp:?}", row.tool, row.arguments);
    let before = node_order_ids(node.as_str());
    let argv: Vec<&str> = ["trade"]
        .into_iter()
        .chain(row.argv.iter().copied())
        .chain(["--node", node.as_str()])
        .collect();
    let out = common::run(&argv, &[("VIKE_SETTINGS_DIR", settings.as_str())]);
    let text =
        format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert_eq!(refusal_id(&text).as_deref(), row.id, "`vike-trader {}`: {text}", argv.join(" "));
    if row.id.is_none() {
        // Past the gate on the CLI is its confirm, which a closed stdin declines.
        assert!(
            text.contains("aborted — nothing was sent"),
            "`vike-trader {}`: {text}",
            argv.join(" ")
        );
        assert!(mcp.as_ref().is_ok_and(|preview| preview["preview_token"].is_string()), "{mcp:?}");
    }
    assert_eq!(
        node_order_ids(node.as_str()),
        before,
        "`vike-trader {}` changed the book",
        argv.join(" ")
    );
    if row.tool == "cancel_order" {
        let note =
            mcp.as_ref().ok().and_then(|p| p["order_client_id_note"].as_str()).unwrap_or_default();
        assert!(
            note.contains("could have minted") && text.contains(note),
            "MCP {note:?}, CLI {text}"
        );
    }
}

/// One `#[test]` per row, so a red names the verb.
macro_rules! gate_row_tests {
    ($($test:ident => $index:expr),* $(,)?) => {
        $(#[test] fn $test() { check_gate_row(&GATE_ROWS[$index]); })*
        const GATE_ROW_TESTS: usize = [$($index),*].len();
    };
}

gate_row_tests! {
    a_submit_over_the_ceiling_is_refused_on_both_doors => 0,
    a_submits_pinned_id_outside_the_charset_is_refused_on_both_doors => 1,
    a_submit_to_a_venue_the_node_does_not_mount_is_refused_on_both_doors => 2,
    an_order_list_over_the_ceiling_is_refused_on_both_doors => 3,
    an_order_lists_leg_id_outside_the_charset_is_refused_on_both_doors => 4,
    a_combos_pinned_id_outside_the_charset_is_refused_on_both_doors => 5,
    a_modify_raising_the_qty_with_no_price_is_refused_on_both_doors => 6,
    a_modify_of_the_price_alone_is_refused_on_both_doors => 7,
    a_cancel_of_an_id_outside_the_charset_is_warned_and_passes_on_both_doors => 8,
    a_flatten_passes_the_ceiling_on_both_doors => 9,
    a_close_all_of_a_venue_passes_the_ceiling_on_both_doors => 10,
    a_close_all_of_every_venue_passes_on_both_doors => 11,
    a_mass_cancel_passes_the_ceiling_on_both_doors => 12,
}

#[test]
fn every_gate_row_has_its_test() {
    assert_eq!(GATE_ROW_TESTS, GATE_ROWS.len());
}
