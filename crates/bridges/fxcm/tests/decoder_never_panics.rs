//! "Arbitrary input never panics" harness for every PUBLIC FXCM wire decoder. This crate has no
//! socket: its wire is the C++ shim's JSON — the async order-event envelopes `forex_connect_poll_event`
//! drains, and the Orders / Trades table snapshots the reconcile client reads — and that JSON is
//! the only thing a hostile or corrupted shim can hand the Rust side.
//!
//! - `vike_fxcm::execution::event_mapper::{map_fxcm_event, map_drained_event}` — one envelope
//!   (`fill` / `canceled` / `rejected`), routed through the in-memory order table;
//! - `vike_fxcm::execution::event_mapper::{lots_for, preflight_request, map_placement, is_market,
//!   closes_routing, ends_cancelability}` — the sizing / preflight / placement pure layer;
//! - `vike_fxcm::reconcile::{parse_orders, parse_positions, parse_fills, normalize_order_type,
//!   normalize_order_status}` — the reconcile table-snapshot parsers;
//! - `vike_model::OrderType::from_stored` (and its serde twin) — the order-type STORED door a
//!   venue's order-type text takes when an order is adopted from it.
//!
//! The module tree is NOT feature-gated (`fxcm = []` only decides whether `build.rs` tries to
//! compile the C++ shim), so this file compiles and runs identically in every build, SDK or not.
//!
//! The property is TOTALITY: a hostile, truncated or wrong-typed envelope may decode to nothing (or
//! an `Err`), but it must never panic the session thread (a dead thread is a venue that silently
//! stops filling), and it must never fabricate an event flood. Each decoder is fed (a) arbitrary
//! text, (b) lossy-decoded byte noise and (c) structured JSON whose object keys are the shim's REAL
//! envelope / table-column names, so the generator reaches the branches instead of bouncing off the
//! first `.get()`. Outputs are asserted only against the cheap bounds that must always hold.
//!
//! The private decoders (`sys::redact_login_text`, the `RouteTable` the drain loop keeps) are
//! covered by the sibling unit-test files `src/transport/sys_property_tests.rs` and `src/execution/execution_property_tests.rs`.
//!
//! A minimized counterexample is a REAL bug: commit the `.proptest-regressions` seed beside this
//! file and report it.

use std::collections::HashMap;

use proptest::prelude::*;
use serde_json::{Map, Value};
use vike_bridge_core::json_arb::{arb_noise, keyed_json, set, shaped};
use vike_fxcm::execution::event_mapper::{
    closes_routing, ends_cancelability, is_market, lots_for, map_drained_event, map_fxcm_event,
    map_placement, preflight_request,
};
use vike_fxcm::reconcile::{
    normalize_order_status, normalize_order_type, parse_fills, parse_orders, parse_positions,
};
use vike_fxcm::refusals::RefusalFxcmOrder;
use vike_model::OrderType;
use vike_model::OrderVenueId;
use vike_model::events::Event;
use vike_model::orders::client_id::OrderIdKey;
use vike_order_sessions::test_support::key;

/// The shim's real envelope keys and Trades / Orders table columns.
const KEYS: &[&str] = &[
    "kind",
    "order_id",
    "trade_id",
    "instrument",
    "side",
    "amount",
    "rate",
    "commission",
    "timestamp",
    "reason",
    "buysell",
    "type",
    "status",
    "open_rate",
];

/// Real dispatch values: envelope kinds, sides / `buysell` codes, order type / status codes, the
/// instruments and venue order ids the tests route on.
const WORDS: &[&str] = &[
    "fill", "canceled", "rejected", "B", "S", "b", "s", "LE", "SE", "STE", "L", "W", "F", "C", "R",
    "EUR/USD", "EURUSD", "XAU/USD", "O1", "O2", "T1", "",
];

/// The (symbol the parsers are started with) values.
const SYMBOLS: &[&str] = &["EURUSD", "XAUUSD", ""];

/// Every f64 class, NaN and the infinities included (`any::<f64>()` alone yields only finite ones).
fn arb_f64() -> impl Strategy<Value = f64> {
    prop_oneof![
        8 => any::<f64>(),
        1 => Just(f64::NAN),
        1 => Just(f64::INFINITY),
        1 => Just(f64::NEG_INFINITY),
        1 => Just(f64::MIN_POSITIVE),
        1 => Just(f64::MAX),
    ]
}

fn arb_leaf() -> impl Strategy<Value = Value> {
    prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::Bool),
        prop_oneof![Just(0i64), Just(-1), Just(i64::MAX), Just(i64::MIN), any::<i64>()]
            .prop_map(Value::from),
        Just(Value::from(u64::MAX)),
        any::<f64>()
            .prop_map(|f| serde_json::Number::from_f64(f).map_or(Value::Null, Value::Number)),
        prop_oneof![Just(1.0e300), Just(-1.0e300), Just(1.0e-300), Just(0.0), Just(-0.0)]
            .prop_map(Value::from),
        prop::sample::select(vec![
            "NaN",
            "inf",
            "-0",
            "1e999",
            "",
            " ",
            ".",
            "9999999999999999999999999999999999999999",
        ])
        .prop_map(|s| Value::String(s.to_string())),
        "-?[0-9]{1,30}(\\.[0-9]{1,6})?".prop_map(Value::String),
        prop::sample::select(WORDS).prop_map(|s| Value::String(s.to_string())),
        any::<String>().prop_map(Value::String),
        Just(Value::Array(Vec::new())),
        Just(Value::Object(Map::new())),
    ]
}

/// A value drawn from the shim's real dispatch words five times in six, a hostile leaf otherwise.
fn mostly(words: &'static [&'static str]) -> impl Strategy<Value = Value> {
    prop_oneof![
        5 => prop::sample::select(words).prop_map(|s| Value::String(s.to_string())),
        1 => arb_leaf(),
    ]
}

/// An async order-event envelope: `kind` and `order_id` mostly real (the ids the tests route on),
/// the rest hostile — `amount` positive most of the time so the fill arm survives its guard.
fn arb_envelope() -> impl Strategy<Value = Value> {
    let amount = prop_oneof![
        5 => (1u32..10_000_000).prop_map(Value::from),
        1 => arb_leaf(),
    ];
    (
        shaped(arb_leaf(), &["trade_id", "rate", "commission", "timestamp", "reason"]),
        mostly(&["fill", "canceled", "rejected"]),
        mostly(&["O1", "O2"]),
        mostly(&["EUR/USD", "XAU/USD", "EURUSD"]),
        mostly(&["B", "S"]),
        amount,
    )
        .prop_map(|(base, kind, order_id, instrument, side, amount)| {
            let v = set(base, "kind", kind);
            let v = set(v, "order_id", order_id);
            let v = set(v, "instrument", instrument);
            let v = set(v, "side", side);
            set(v, "amount", amount)
        })
}

/// One Orders / Trades table row.
fn arb_row() -> impl Strategy<Value = Value> {
    (
        shaped(arb_leaf(), &["order_id", "trade_id", "amount", "open_rate", "commission"]),
        mostly(&["EUR/USD", "XAU/USD", "EURUSD"]),
        mostly(&["B", "S"]),
        mostly(&["LE", "SE", "STE", "L", "S"]),
        mostly(&["W", "F", "C", "R"]),
    )
        .prop_map(|(base, instrument, buysell, ty, status)| {
            let v = set(base, "instrument", instrument);
            let v = set(v, "buysell", buysell);
            let v = set(v, "type", ty);
            set(v, "status", status)
        })
}

/// A table snapshot: a JSON array of rows.
fn arb_table() -> impl Strategy<Value = Value> {
    prop::collection::vec(arb_row(), 0..6).prop_map(Value::Array)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    // ---- async order-event envelope ---------------------------------------------------------

    /// `map_fxcm_event` is total over arbitrary JSON; one envelope emits at most the dual-publish
    /// pair, and a bare `Fill` is always followed by its `OrderFilled` wrap.
    #[test]
    fn envelope_decoder_survives_structured_json(v in keyed_json(arb_leaf(), KEYS), order_client_id in any::<String>()) {
        let out = map_fxcm_event(&v, key(&order_client_id));
        prop_assert!(out.len() <= 2, "event flood: {} events", out.len());
        prop_assert_eq!(
            out.iter().filter(|e| matches!(e, Event::Fill(_))).count(),
            out.iter().filter(|e| matches!(e, Event::OrderFilled(_))).count()
        );
    }

    #[test]
    fn envelope_decoder_survives_shaped_envelopes(v in arb_envelope(), order_client_id in any::<String>()) {
        let out = map_fxcm_event(&v, key(&order_client_id));
        prop_assert!(out.len() <= 2, "event flood: {} events", out.len());
    }

    /// ...and over whatever text parses as JSON, the way `drain_events` feeds it.
    #[test]
    fn envelope_decoder_survives_arbitrary_text(text in prop_oneof![any::<String>(), arb_noise()]) {
        if let Ok(v) = serde_json::from_str::<Value>(&text) {
            let out = map_fxcm_event(&v, key("c"));
            prop_assert!(out.len() <= 2, "event flood: {} events", out.len());
        }
    }

    /// (c) The drain loop's shape: a run of envelopes through ONE routing table, a route dropped
    /// when an envelope closes it (`closes_routing`), exactly as `drain_events` does.
    #[test]
    fn drained_envelopes_survive_a_sequence_through_one_routing_table(
        envelopes in prop::collection::vec(prop_oneof![arb_envelope(), keyed_json(arb_leaf(), KEYS)], 1..10),
        routed in prop::collection::vec(prop::sample::select(vec!["O1", "O2", "O3", ""]), 0..4),
    ) {
        let mut routes: HashMap<OrderVenueId, OrderIdKey> = routed
            .iter()
            .map(|id| ((*id).into(), key(&format!("order-client-id-{id}"))))
            .collect();
        for v in &envelopes {
            let evs = map_drained_event(v, &routes);
            prop_assert!(evs.len() <= 2, "event flood: {} events", evs.len());
            let _ = ends_cancelability(&evs);
            if closes_routing(&evs) {
                let oid = v.get("order_id").and_then(|x| x.as_str()).unwrap_or_default();
                routes.remove(&OrderVenueId::new(oid));
            }
        }
    }

    // ---- pure layer -------------------------------------------------------------------------

    /// `lots_for` is total over every f64 pair (NaN, infinities, subnormals included); an accepted
    /// size is at least one lot.
    #[test]
    fn lots_for_survives_any_floats(qty in arb_f64(), base in arb_f64()) {
        if let Ok(lots) = lots_for(qty, base) {
            prop_assert!(lots >= 1, "{lots} lots from qty {qty} / base {base}");
        }
    }

    /// ...and over the realistic grid: whole multiples, near-multiples, huge lot counts.
    #[test]
    fn lots_for_survives_grid_shaped_floats(
        base in prop_oneof![Just(1.0), Just(1000.0), Just(0.1), 1.0e-9f64..1.0e9],
        lots in prop_oneof![0u64..100, Just(u64::from(u32::MAX)), Just(1u64 << 40), any::<u64>()],
        jitter in prop_oneof![Just(0.0), Just(0.5), -1.0e-9f64..1.0e-9],
    ) {
        let qty = lots as f64 * base + jitter;
        let _ = lots_for(qty, base);
    }

    /// Any kind other than market, limit or stop (a stop is placeable since 2026-10-26, as a trade-bound
    /// exit: its trigger and its account are the router's and the binder's to judge) is ALWAYS refused,
    /// and so is a limit whose price cannot be a rate; everything else defers to `lots_for`. The kind
    /// arrives through the STORED door, so any text is fair game.
    #[test]
    fn preflight_refuses_every_kind_it_cannot_place_and_every_non_rate_price(
        order_type in prop_oneof![prop::sample::select(vec!["market", "MARKET", "limit", "stop", ""]).prop_map(String::from), any::<String>()],
        qty in arb_f64(),
        price in prop::option::of(arb_f64()),
        base in arb_f64(),
    ) {
        let order_type = OrderType::from_stored(&order_type);
        let out = preflight_request(&order_type, qty, price, base);
        if !is_market(&order_type) && order_type != OrderType::Limit && order_type != OrderType::Stop {
            prop_assert!(out.is_err());
        }
        if order_type == OrderType::Limit && price.is_some_and(|p| !p.is_finite() || p <= 0.0) {
            prop_assert!(out.is_err());
        }
    }

    /// A placement outcome is always exactly one event, and a failure always carries the error that says which.
    #[test]
    fn placement_mapper_is_one_event_with_an_error(
        order_client_id in any::<String>(),
        ts in any::<i64>(),
        ok in any::<bool>(),
        text in any::<String>(),
    ) {
        let why = RefusalFxcmOrder::Native { code: -6, message: text.clone() };
        let refused = (&why, vike_model::RefusalOrderId::VenueRefused);
        let outcome = if ok { Ok(text.as_str()) } else { Err(refused) };
        let out = map_placement(key(&order_client_id), ts, outcome);
        prop_assert_eq!(out.len(), 1);
        if !ok {
            prop_assert!(matches!(&out[0], Event::OrderRejected(r) if r.error == why.checked_error().map(vike_errors::NestedError::new)));
        }
    }

    #[test]
    fn symbol_and_code_helpers_survive_arbitrary_text(text in prop_oneof![any::<String>(), arb_noise()]) {
        let _ = is_market(&OrderType::from_stored(&text));
        let _ = normalize_order_type(&text);
        let _ = normalize_order_status(&text);
    }

    /// Arbitrary text through the order-type STORED door (`OrderType::from_stored` and serde, the
    /// doors a venue report and a journal record take) never panics, keeps the text verbatim and
    /// re-serializes to the very bytes it was read from.
    #[test]
    fn order_type_stored_door_survives_arbitrary_text(text in prop_oneof![any::<String>(), arb_noise()]) {
        let stored = OrderType::from_stored(&text);
        prop_assert_eq!(stored.as_str(), text.as_str());
        let json = serde_json::to_string(&text).unwrap();
        let read: OrderType = serde_json::from_str(&json).unwrap();
        prop_assert_eq!(&read, &stored);
        prop_assert_eq!(serde_json::to_string(&read).unwrap(), json);
    }

    // ---- reconcile table snapshots ----------------------------------------------------------

    /// The three snapshot parsers are total over arbitrary text and byte noise.
    #[test]
    fn reconcile_parsers_survive_arbitrary_text(
        text in prop_oneof![any::<String>(), arb_noise()],
        symbol in prop::sample::select(SYMBOLS),
    ) {
        let _ = parse_orders(&text, symbol, &vike_order_sessions::test_support::table());
        let _ = parse_positions(&text, symbol);
        let _ = parse_fills(&text, symbol, &vike_order_sessions::test_support::table());
    }

    /// ...and over arbitrary JSON.
    #[test]
    fn reconcile_parsers_survive_structured_json(v in keyed_json(arb_leaf(), KEYS), symbol in prop::sample::select(SYMBOLS)) {
        let body = v.to_string();
        let _ = parse_orders(&body, symbol, &vike_order_sessions::test_support::table());
        let _ = parse_positions(&body, symbol);
        let _ = parse_fills(&body, symbol, &vike_order_sessions::test_support::table());
    }

    /// ...and over table snapshots with hostile cells: a position query always answers one row, or a
    /// long and a short row for a locked pair, the others never invent rows.
    #[test]
    fn reconcile_parsers_survive_shaped_tables(table in arb_table(), symbol in prop::sample::select(SYMBOLS)) {
        let n = table.as_array().map_or(0, Vec::len);
        let body = table.to_string();
        let positions = parse_positions(&body, symbol).expect("a JSON array");
        prop_assert!(matches!(positions.len(), 1 | 2), "{positions:?}");
        let sessions = vike_order_sessions::test_support::table();
        prop_assert!(parse_orders(&body, symbol, &sessions).expect("a JSON array").len() <= n);
        prop_assert!(parse_fills(&body, symbol, &sessions).expect("a JSON array").len() <= n);
    }
}
