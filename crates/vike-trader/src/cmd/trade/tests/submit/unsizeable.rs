//! The REPL, the one-shot verb and the MCP tool refuse the same unsizeable orders, and the one order gate.

use super::*;

// -- the REPL, the one-shot verb and the MCP tool refuse the SAME unsizeable orders ----------------

/// One input class, spelled as the OPERATOR TYPES it — a token, so `nan` and `inf` are expressible —
/// and the reason ALL THREE paths must give for it, each behind its own prefix.
struct Unsizeable {
    class: &'static str,
    qty: &'static str,
    /// The text after the `@`, or `None` for a market order.
    price: Option<&'static str>,
    reason: &'static str,
}

/// ⚠ `str::parse::<f64>` ACCEPTS `nan`, `inf` and `-inf` (any case), so a parse that succeeded
/// proves nothing about the number — which is exactly how `+inf` and `@nan` used to reach the
/// preview. The `qty NaN` and `qty zero` rows passed before this table existed (the old check was
/// `is_nan() || <= 0`); `qty +inf`, `qty -inf` and the three price rows are the ones that did not.
const UNSIZEABLE: &[Unsizeable] = &[
    Unsizeable { class: "qty zero", qty: "0", price: None, reason: "qty must be > 0" },
    Unsizeable { class: "qty negative", qty: "-1", price: None, reason: "qty must be > 0" },
    Unsizeable {
        class: "qty NaN",
        qty: "nan",
        price: None,
        reason: "qty must be a finite number, got NaN",
    },
    Unsizeable {
        class: "qty +inf",
        qty: "inf",
        price: None,
        reason: "qty must be a finite number, got inf",
    },
    Unsizeable {
        class: "qty -inf",
        qty: "-inf",
        price: None,
        reason: "qty must be a finite number, got -inf",
    },
    Unsizeable {
        class: "price NaN",
        qty: "1",
        price: Some("nan"),
        reason: "price must be a finite number, got NaN",
    },
    Unsizeable {
        class: "price +inf",
        qty: "1",
        price: Some("inf"),
        reason: "price must be a finite number, got inf",
    },
    Unsizeable {
        class: "price -inf",
        qty: "1",
        price: Some("-inf"),
        reason: "price must be a finite number, got -inf",
    },
];

/// **The agreement, over every class in [`UNSIZEABLE`].** Each path is driven through its OWN real
/// parser — the REPL's `parse_line`, the one-shot verb's `parse_submit_args` — and each must refuse
/// with the SAME reason in its own prefix, and the one-shot verb on the usage rung. Before the shared
/// function they disagreed: the two command lines refused only `qty <= 0` / NaN, and the MCP tool
/// refused none of it. The tool's own leg is `crates/vike-mcp/src/tool_verbs_tests.rs`'s
/// `the_mcp_submit_tool_refuses_a_non_positive_qty_at_parse`: JSON has no spelling for NaN or an
/// infinity, so the rows it can carry are those two. All three paths call
/// `crates/vike-client/src/verbs.rs`'s `unsizeable_submit_refusal`.
#[test]
fn the_repl_and_the_one_shot_verb_refuse_the_same_unsizeable_orders() {
    for c in UNSIZEABLE {
        let price_token = c.price.map(|p| format!("@{p}"));

        // 1. the REPL line.
        let mut line = format!("submit binance BTCUSDT buy {}", c.qty);
        if let Some(token) = &price_token {
            line.push(' ');
            line.push_str(token);
        }
        assert_eq!(
            parse_line(&line).unwrap_err(),
            format!("submit: {}", c.reason),
            "REPL, {}: {line}",
            c.class
        );

        // 2. the one-shot verb's argv (book first), on the USAGE rung.
        let mut argv = vec!["binance", "BTCUSDT", "buy", c.qty];
        if let Some(token) = &price_token {
            argv.push(token.as_str());
        }
        let e = super::order::parse_submit_args(&argv).unwrap_err();
        assert_eq!(e.exit, crate::exit::Exit::Usage, "one-shot, {}: {argv:?}", c.class);
        // `-inf` is a single-dash token that is not a negative NUMBER, so the plane's one argv
        // reader refuses it as an unknown flag before the unsizeable rule can name it (decision
        // 0155's single-dash rule) — still refused, on the usage rung, in `clap`'s words.
        if c.qty != "-inf" {
            assert_eq!(
                e.message,
                format!("submit: {}", c.reason),
                "one-shot, {}: {argv:?}",
                c.class
            );
        }
    }
}

/// **The other direction, and the one a parse refusal is judged by.** A sizeable order — over EVERY
/// cap included — still parses on the REPL: the preview line says OVER LIMIT and the order is still
/// built (the write then refuses the notional breach: `vike_client::order_gate::judge`). The parse
/// refusal is for an order with no size, never for a big one.
#[test]
fn a_sizeable_order_over_every_cap_still_parses_and_is_flagged() {
    let capabilities =
        verbs::GuardrailCapabilities { max_qty: Some(1.0), max_notional: Some(10.0) };
    for line in [
        "submit binance BTCUSDT buy 5 @100", // over the qty cap AND the notional cap
        "buy binance BTCUSDT 5",             // a market order: over the qty cap, no price to size
        "sell binance BTCUSDT 5 @market --reduce-only",
        "submit binance BTCUSDT buy 1e3 @1e6", // an enormous but FINITE order
    ] {
        let verb = parse_line(line).unwrap_or_else(|e| panic!("{line:?} must still parse: {e}"));
        let cmd = verb.to_wire_command().expect("a submit is a write");
        let advisory =
            verbs::guardrail_check(&cmd, capabilities, Ok(Default::default()), false).line();
        assert!(advisory.contains("OVER LIMIT"), "{line:?} parses and is flagged: {advisory}");
    }
}

/// A frame with one engine, `binance`, trading BTCUSDT: what the one order gate judges a command-line order against.
fn binance_frame() -> CoreSnapshotWire {
    let mut frame = CoreSnapshotWire::empty();
    frame.sequence = 1;
    frame.venues.push(
        serde_json::from_value(serde_json::json!({
            "venue": "binance", "balance": 0.0, "realized_pnl": 0.0, "commissions_paid": 0.0,
            "funding_paid": 0.0, "equity": 0.0, "unrealized": 0.0, "missing_prices": 0,
            "margin_used": 0.0, "free_buying_power": 0.0, "positions": [],
            "trading_state": "Active", "route_key": "binance", "symbols": ["BTCUSDT"],
        }))
        .expect("a venue block"),
    );
    frame
}

/// **The REPL and the one-shot verb hand the one order gate the same command, and it refuses alike** (the owner's
/// ruling of 2026-11-17, and D1-D5 of 2026-11-24 for both doors): an order over this box's notional cap, a venue the
/// frame shows the node does not run, and a node that cannot route one it cannot see are NOT SENT. At the cap it
/// passes, and an order this box cannot price, a breach of the quantity cap alone and a box with no cap are not
/// refused. The rule is `vike_client::order_gate`'s and its tests are there; this holds the two grammars to one input.
#[test]
fn an_order_over_the_notional_cap_is_refused_by_the_one_gate_on_both_grammars() {
    use vike_client::order_gate::{NodeLink, judge};
    use vike_client::refusals::RefusalClientOrderGateId as Id;
    let routes = NodeLink { routes_by_venue: Some(true), one_account_door: Some(true) };
    let capped = |max_qty| verbs::GuardrailCapabilities { max_qty, max_notional: Some(100.0) };
    let frame = binance_frame();
    let rows: [(&str, &[&str], verbs::GuardrailCapabilities, Option<Id>); 7] = [
        (
            "submit binance BTCUSDT buy 2 @100",
            &["binance", "BTCUSDT", "buy", "2", "@100"],
            capped(None),
            Some(Id::OverMaxNotional),
        ),
        (
            "submit binance BTCUSDT buy 1 @100",
            &["binance", "BTCUSDT", "buy", "1", "@100"],
            capped(None),
            None,
        ),
        ("buy binance BTCUSDT 5", &["binance", "BTCUSDT", "buy", "5"], capped(None), None),
        (
            "submit binance BTCUSDT buy 2 @10",
            &["binance", "BTCUSDT", "buy", "2", "@10"],
            capped(Some(1.0)),
            None,
        ),
        (
            "submit binance BTCUSDT buy 2 @100",
            &["binance", "BTCUSDT", "buy", "2", "@100"],
            verbs::GuardrailCapabilities::default(),
            None,
        ),
        (
            "submit okx BTC-USDT buy 1 @1",
            &["okx", "BTC-USDT", "buy", "1", "@1"],
            capped(None),
            Some(Id::VenueNotMounted),
        ),
        (
            "submit binance ETHUSDT buy 2 @100",
            &["binance", "ETHUSDT", "buy", "2", "@100"],
            capped(None),
            None,
        ),
    ];
    for (line, argv, capabilities, want) in rows {
        let repl = parse_line(line).unwrap().to_wire_command().unwrap();
        let one_shot = super::order::parse_submit_args(argv).unwrap().to_wire_command().unwrap();
        assert_eq!(repl, one_shot, "the two grammars build one command: {line}");
        let got = judge(&repl, capabilities, Ok(&frame), routes).err();
        assert_eq!(got.as_ref().map(|r| r.id()), want, "{line}");
        if let Some(refusal) = got {
            let printed = crate::cmd::trade::write::gate_refusal_line(&refusal);
            assert!(
                printed.starts_with(&format!("error [{}]: not sent: ", refusal.id().word())),
                "{printed}"
            );
        }
    }
    let over = judge(
        &parse_line(rows[0].0).unwrap().to_wire_command().unwrap(),
        capped(None),
        Ok(&frame),
        routes,
    );
    assert!(over.unwrap_err().to_string().contains("policy.order_value_max 100"));
    // No frame: a node that cannot route refuses a venue it cannot show; one that routes answers for itself.
    let okx = parse_line("submit okx BTC-USDT buy 1 @100").unwrap().to_wire_command().unwrap();
    let old = NodeLink { routes_by_venue: Some(false), one_account_door: Some(true) };
    let held =
        judge(&okx, capped(None), Err("no frame"), old).expect_err("no frame is no evidence");
    assert_eq!(held.id(), Id::NodeDoesNotRoute);
    assert!(held.to_string().contains("published none yet"), "{held}");
    assert!(judge(&okx, capped(None), Err("no frame"), routes).is_ok());
    let cancel = parse_line("cancel c-9").unwrap().to_wire_command().unwrap();
    assert!(judge(&cancel, capped(None), Err("no frame"), old).is_ok(), "no venue named");
}

/// **A ZERO or NEGATIVE price is NOT refused here, and that is a decision rather than an omission.**
/// The core's risk gate checks only the SIZE for positivity, and a negative price is meaningful on
/// a venue's combo net, so refusing it at the keyboard could refuse an order the node accepts. This
/// pins today's behaviour so a change to it is a deliberate one.
#[test]
fn a_zero_or_negative_price_is_left_to_the_node() {
    for (line, price) in
        [("submit binance BTCUSDT buy 1 @0", 0.0), ("submit binance BTCUSDT buy 1 @-5", -5.0)]
    {
        let o = submit(parse_line(line).unwrap_or_else(|e| panic!("{line:?}: {e}")));
        assert_eq!(o.order_type, "limit", "{line}");
        assert_eq!(o.price, Some(price), "{line}");
    }
}
