//! Pure parse tests for the IBKR `ReconcileClient` report parsers (recon breadth) — NO network: feeds
//! synthetic cpapi JSON bodies straight to `vike_ibkr::reconcile::cpapi`'s pure `parse_*` functions and
//! asserts the tricky bits the module doc calls out: conId filtering + canonical-symbol stamping,
//! the two side spellings (`BUY`/`SELL` on orders vs `B`/`S` on trades), the fill-progress-derived
//! `PARTIALLY_FILLED`, the signed net-position qty, the ledger balance rule (BASE only when it IS
//! the currency), the
//! account scoping of order and fill rows, the session-account check and the positions paging.
//!
//! The whole file is behind `ibkr-cpapi` (the feature that compiles the recon client + its cpapi
//! transport); the CI lane `cargo test -p vike-ibkr --features ibkr` compiles it (ibkr ⊇ ibkr-cpapi).
#![cfg(feature = "ibkr-cpapi")]

use vike_ibkr::reconcile::cpapi::{
    collect_position_pages, normalize_order_status, parse_balance, parse_fill_reports,
    parse_order_reports, parse_position_reports, session_holds_account,
};
use vike_model::Venue;
use vike_model::events::{LiquiditySide, PositionSide};
use vike_order_sessions::test_support::{key, table};

const CONID: i64 = 265598; // AAPL
const SYMBOL: &str = "AAPL.SMART.USD";
const ACCOUNT: &str = "DU1234567";

// --- parse_order_reports ------------------------------------------------------------------------

#[test]
fn parses_resting_limit_order_every_field() {
    let body = r#"{"orders":[{
        "conid": 265598, "orderId": 1794719002, "ticker": "AAPL", "secType": "STK",
        "order_ref": "vt-order-client-id-1", "side": "BUY", "orderType": "Limit",
        "totalSize": 100, "filledQuantity": 0, "avgPrice": "0",
        "status": "Submitted", "lastExecutionTime_r": 1647538610000, "price": 150.0
    }]}"#;
    let r = parse_order_reports(body, ACCOUNT, CONID, SYMBOL, &table()).unwrap();
    assert_eq!(r.len(), 1);
    let o = &r[0];
    assert_eq!(o.venue, Venue::Ibkr);
    assert_eq!(o.symbol, SYMBOL, "stamped canonical symbol, not the raw ticker");
    assert_eq!(o.venue_order_id.as_str(), "1794719002");
    assert_eq!(o.order_client_id, Some(key("vt-order-client-id-1")), "order_ref → order_client_id");
    assert_eq!(o.side, 1, "BUY → +1");
    assert_eq!(o.order_type, vike_model::OrderType::Limit, "lower-cased");
    assert_eq!(o.qty, 100.0);
    assert_eq!(o.filled_qty, 0.0);
    assert_eq!(o.average_price, 0.0, "string \"0\" avgPrice parses to 0.0, no divide-by-zero");
    assert_eq!(o.status, vike_model::OrderStatus::Accepted, "Submitted → ACCEPTED");
    assert_eq!(o.timestamp, 1647538610000);
    assert_eq!(
        (o.price, o.trigger_price, o.trail, o.trail_percent),
        (Some(150.0), None, None, None)
    );
}

/// The key set of the LIVE orders-list row (paper account, 2026-10-17): no `cOID`, no `totalSize`, no `status`;
/// the order client id is `order_ref`, the quantity `sizeAndFills`/`remainingQuantity`/`filledQuantity`, the status
/// `order_ccp_status`. Values besides the ids are illustrative.
fn live_row(size_and_fills: &str, remaining: f64, filled: f64, ccp: &str) -> String {
    format!(
        r##"{{"orders":[{{
        "acct": "DUQ186573", "account": "DUQ186573", "conid": 265598, "conidex": "265598",
        "orderId": 1911375756, "order_ref": "n066ref171246a", "ticker": "AAPL", "secType": "STK",
        "listingExchange": "NASDAQ.NMS", "description1": "AAPL", "companyName": "APPLE INC",
        "orderDesc": "Buy 1 AAPL Limit 274.19, GTC", "sizeAndFills": "{size_and_fills}",
        "remainingQuantity": {remaining}, "filledQuantity": {filled}, "side": "BUY",
        "orderType": "Limit", "origOrderType": "LIMIT", "price": 274.19, "timeInForce": "GTC",
        "outsideRTH": false, "cashCcy": "USD", "isEventTrading": "0", "bgColor": "#FFFFFF",
        "fgColor": "#000000", "lastExecutionTime": "261017171246",
        "lastExecutionTime_r": 1792257166000, "order_ccp_status": "{ccp}"
    }}]}}"##
    )
}

#[test]
fn live_open_order_row_reports_its_ids_quantity_and_status() {
    let body = live_row("0/1", 1.0, 0.0, "PreSubmitted");
    let o = &parse_order_reports(&body, "DUQ186573", CONID, SYMBOL, &table()).unwrap()[0];
    assert_eq!(o.order_client_id, Some(key("n066ref171246a")));
    assert_eq!(o.venue_order_id.as_str(), "1911375756");
    assert_eq!(o.qty, 1.0, "the live row has no totalSize");
    assert_eq!(o.filled_qty, 0.0);
    assert_eq!(o.status, vike_model::OrderStatus::Accepted, "PreSubmitted, from order_ccp_status");
    assert_eq!(o.timestamp, 1792257166000);
    assert_eq!(o.price, Some(274.19), "the live limit row's `price`");
}

/// Only a LIMIT row states a term (its `price`, number or string, above zero): every other kind's price fields are
/// uncaptured, so a stop, a stop-limit, an if-touched, a trailing, a pegged or a market row states none of the four,
/// whatever `price` or `auxPrice` it carries.
#[test]
fn only_a_limit_row_states_its_price() {
    let terms = |order_type: &str, price: &str| {
        let body = format!(
            r#"{{"orders":[{{"conid":265598,"orderId":1,"side":"BUY","orderType":"{order_type}",
            "totalSize":1,"status":"Submitted","price":{price},"auxPrice":180.0}}]}}"#
        );
        let o = parse_order_reports(&body, ACCOUNT, CONID, SYMBOL, &table()).unwrap().remove(0);
        (o.price, o.trigger_price, o.trail, o.trail_percent)
    };
    assert_eq!(terms("Limit", "150.0"), (Some(150.0), None, None, None));
    assert_eq!(terms("LMT", r#""150.5""#), (Some(150.5), None, None, None), "a string price");
    assert_eq!(terms("Limit", "0"), (None, None, None, None), "0 is no price");
    for kind in [
        "Market",
        "Stop",
        "Stop Limit",
        "STOP_LIMIT",
        "MIT",
        "LIT",
        "TRAIL",
        "TRAILLMT",
        "PEG MID",
        "LOC",
    ] {
        assert_eq!(terms(kind, "179.5"), (None, None, None, None), "{kind}");
    }
}

/// The quantity and the status come from the live keys, each with the old key as the fallback.
#[test]
fn live_row_quantity_and_status_sources() {
    let one = |body: &str| {
        parse_order_reports(body, "DUQ186573", CONID, SYMBOL, &table()).unwrap().remove(0)
    };
    // A partial fill: 3 of 10 done, 7 remaining.
    let o = one(&live_row("3/10", 7.0, 3.0, "Submitted"));
    assert_eq!((o.qty, o.filled_qty), (10.0, 3.0));
    assert_eq!(o.status, vike_model::OrderStatus::PartiallyFilled);
    // Thousands commas in the display string; the numeric keys are gone, sizeAndFills alone carries it.
    let body = r#"{"orders":[{"conid":265598,"orderId":1,"side":"BUY","sizeAndFills":"250/1,000","order_ccp_status":"Submitted"}]}"#;
    let o = one(body);
    assert_eq!((o.qty, o.filled_qty), (1000.0, 250.0));
    // Only the old keys: totalSize and status still read.
    let body = r#"{"orders":[{"conid":265598,"orderId":1,"side":"BUY","totalSize":5,"filledQuantity":5,"status":"Filled"}]}"#;
    let o = one(body);
    assert_eq!((o.qty, o.filled_qty, o.status), (5.0, 5.0, vike_model::OrderStatus::Filled));
    // The new status key wins over the old one.
    let body = r#"{"orders":[{"conid":265598,"orderId":1,"side":"BUY","totalSize":1,"order_ccp_status":"Cancelled","status":"Submitted"}]}"#;
    assert_eq!(one(body).status, vike_model::OrderStatus::Canceled);
    // An unparseable display string is no quantity at all, never a made-up one.
    let body = r#"{"orders":[{"conid":265598,"orderId":1,"side":"BUY","sizeAndFills":"n/a"}]}"#;
    assert_eq!(one(body).qty, 0.0);
}

/// Every word of `order_ccp_status` maps; a word the table does not know is `Rejected` (the owner's ruling: an
/// unknown IBKR status is never resting), and a row with NO word and a remainder stays resting.
#[test]
fn live_row_status_words_and_an_unknown_one_is_rejected_not_resting() {
    for (word, want) in [
        ("PreSubmitted", vike_model::OrderStatus::Accepted),
        ("Submitted", vike_model::OrderStatus::Accepted),
        ("Filled", vike_model::OrderStatus::Filled),
        ("Cancelled", vike_model::OrderStatus::Canceled),
        ("Inactive", vike_model::OrderStatus::Rejected),
        ("SomeNewIbWord", vike_model::OrderStatus::Rejected),
        ("", vike_model::OrderStatus::Accepted),
    ] {
        let body = live_row("0/1", 1.0, 0.0, word);
        let r = parse_order_reports(&body, "DUQ186573", CONID, SYMBOL, &table()).unwrap();
        assert_eq!(r.len(), 1, "{word:?}: the order is kept, never dropped");
        assert_eq!(r[0].status, want, "{word:?}");
    }
}

/// B-16 (owner ruling): a row whose word says it is working and whose fills reach its whole size still
/// rests, so it is `PartiallyFilled`, never `Accepted`: the end is the venue's `Filled` word to say.
#[test]
fn a_working_row_filled_to_its_size_is_partially_filled() {
    for word in ["Submitted", "PreSubmitted", "WarnState"] {
        let body = live_row("1/1", 0.0, 1.0, word);
        let r = parse_order_reports(&body, "DUQ186573", CONID, SYMBOL, &table()).unwrap();
        assert_eq!(r[0].status, vike_model::OrderStatus::PartiallyFilled, "{word}");
    }
}

/// **An order a restart must keep**: an open-orders row with `WarnState` reads as live, so `plan_restore` adopts it. Read as
/// `Rejected`, which it was until the owner's "yes" of 2026-11-07, a working order with a warning on it was dropped by a
/// restart while it rested at the venue. A word truly unknown is still not adopted.
#[test]
fn a_warn_state_row_survives_the_restore_as_live() {
    use vike_execution::recon::{RestoreScope, RestoredOrderRef, plan_restore};
    let plan_of = |word: &str| {
        let rows = parse_order_reports(
            &live_row("0/1", 1.0, 0.0, word),
            "DUQ186573",
            CONID,
            SYMBOL,
            &table(),
        )
        .unwrap();
        let scope = RestoreScope {
            venue: "ibkr".to_string(),
            symbols: vec![SYMBOL.to_string()],
            ..Default::default()
        };
        let restored = RestoredOrderRef {
            order_client_id: "n066ref171246a".into(),
            venue: Some("ibkr".to_string()),
            symbol: Some(SYMBOL.to_string()),
            ..Default::default()
        };
        plan_restore(&scope, &[restored], &[key("n066ref171246a")], &rows, &[])
    };
    let plan = plan_of("WarnState");
    assert_eq!(plan.adopt.len(), 1, "{plan:?}");
    assert_eq!(plan.adopt[0].status, vike_model::OrderStatus::Accepted);
    assert!(plan.gone.is_empty() && plan.unproven.is_empty(), "{plan:?}");
    assert!(plan_of("SomeNewIbWord").adopt.is_empty(), "the 10-11 ruling stands");
}

/// A row with NO status word is read off its quantities: a fully filled one is `Filled`, one with nothing remaining
/// is not resting (never `Accepted`), and an unknown word never turns a fully filled row into a live order.
#[test]
fn live_row_without_a_status_word_is_read_off_its_quantities() {
    use vike_model::OrderStatus::{Accepted, Canceled, Filled, PartiallyFilled, Rejected};
    let one = |body: String| {
        parse_order_reports(&body, "DUQ186573", CONID, SYMBOL, &table()).unwrap().remove(0)
    };
    assert_eq!(one(live_row("2/2", 0.0, 2.0, "")).status, Filled, "filled == total > 0, no word");
    assert_eq!(
        one(live_row("2/10", 0.0, 2.0, "")).status,
        Canceled,
        "partly filled, nothing remaining, no word"
    );
    assert_eq!(
        one(live_row("0/10", 0.0, 0.0, "")).status,
        Canceled,
        "unfilled, nothing remaining, no word"
    );
    assert_eq!(
        one(live_row("3/10", 7.0, 3.0, "")).status,
        PartiallyFilled,
        "a remainder keeps it resting"
    );
    assert_eq!(one(live_row("0/10", 10.0, 0.0, "")).status, Accepted);
    // No remainder key at all and no word: nothing says it ended, so it stays listed as resting.
    let body = r#"{"orders":[{"conid":265598,"orderId":1,"side":"BUY","sizeAndFills":"0/1"}]}"#;
    assert_eq!(one(body.to_string()).status, Accepted);
    // An unknown word on a fully filled row is Rejected, never a live order.
    assert_eq!(one(live_row("2/2", 0.0, 2.0, "SomeNewIbWord")).status, Rejected);
}

/// A partly filled order that was then CANCELLED reads `remainingQuantity` 0: its quantity is the row's own size
/// (`sizeAndFills`), not `filled + remaining` (which would understate it as the filled part), and its word is kept.
#[test]
fn partly_filled_then_cancelled_row_keeps_its_own_total() {
    let body = live_row("3/10", 0.0, 3.0, "Cancelled");
    let o = &parse_order_reports(&body, "DUQ186573", CONID, SYMBOL, &table()).unwrap()[0];
    assert_eq!((o.qty, o.filled_qty), (10.0, 3.0));
    assert_eq!(o.status, vike_model::OrderStatus::Canceled);
    // The old `totalSize` is the row's own size too.
    let body = r#"{"orders":[{"conid":265598,"orderId":1,"side":"BUY","totalSize":10,"filledQuantity":3,"remainingQuantity":0,"status":"Cancelled"}]}"#;
    assert_eq!(
        parse_order_reports(body, "DUQ186573", CONID, SYMBOL, &table()).unwrap()[0].qty,
        10.0
    );
}

#[test]
fn order_partial_progress_derives_partially_filled() {
    let body = r#"{"orders":[{
        "conid": 265598, "orderId": 1, "side": "SELL", "orderType": "Market",
        "totalSize": 10, "filledQuantity": 4, "avgPrice": 190.5, "status": "Submitted"
    }]}"#;
    let o = &parse_order_reports(body, ACCOUNT, CONID, SYMBOL, &table()).unwrap()[0];
    assert_eq!(o.status, vike_model::OrderStatus::PartiallyFilled);
    assert_eq!(o.side, -1, "SELL → -1");
    assert_eq!(o.filled_qty, 4.0);
    assert_eq!(o.average_price, 190.5);
}

#[test]
fn order_conid_filter_drops_other_symbols() {
    let body = r#"{"orders":[
        {"conid": 8314, "orderId": 1, "side": "BUY", "orderType": "Limit", "totalSize": 5, "status": "Submitted"},
        {"conid": 265598, "orderId": 2, "side": "BUY", "orderType": "Limit", "totalSize": 7, "status": "Submitted"}
    ]}"#;
    let r = parse_order_reports(body, ACCOUNT, CONID, SYMBOL, &table()).unwrap();
    assert_eq!(r.len(), 1, "only the AAPL conId row survives");
    assert_eq!(r[0].venue_order_id.as_str(), "2");
}

#[test]
fn order_absent_client_id_normalizes_to_none() {
    let body = r#"{"orders":[{"conid": 265598, "orderId": 9, "side": "BUY", "orderType": "Limit", "totalSize": 1, "status": "Submitted"}]}"#;
    assert_eq!(
        parse_order_reports(body, ACCOUNT, CONID, SYMBOL, &table()).unwrap()[0].order_client_id,
        None
    );
}

/// **The order client id is the row's text, verbatim, in each spelling** (plan D's N5″-4 golden): `order_ref` (the live
/// list's), `cOID`, `local_order_id`, and a ref the operator typed by hand, reported as it is (the key of that text), of
/// an order and of a fill.
#[test]
fn order_client_id_is_the_rows_text_in_each_spelling() {
    for (field, text) in [
        ("order_ref", "golden-1"),
        ("cOID", "golden-2"),
        ("local_order_id", "golden-3"),
        ("order_ref", "my hedge"),
    ] {
        let orders = format!(
            r#"{{"orders":[{{"conid": 265598, "orderId": 9, "{field}": "{text}", "side": "BUY", "orderType": "Limit", "totalSize": 1, "status": "Submitted"}}]}}"#
        );
        let o = &parse_order_reports(&orders, ACCOUNT, CONID, SYMBOL, &table()).unwrap()[0];
        assert_eq!(
            (o.venue_order_id.as_str(), &o.order_client_id),
            ("9", &Some(key(text))),
            "{field}"
        );
        let trades = format!(
            r#"[{{"execution_id": "e9", "conid": 265598, "ticker": "AAPL", "side": "B", "size": 1, "price": "1", "trade_time_r": 1, "{field}": "{text}"}}]"#
        );
        let f = &parse_fill_reports(&trades, ACCOUNT, CONID, SYMBOL, &table()).unwrap()[0];
        assert_eq!(f.order_client_id, Some(key(text)), "{field}");
    }
}

#[test]
fn order_string_conid_and_string_orderid_round_trip() {
    // Some gateway builds string-encode ids — both must still filter/round-trip (decode_conid needed
    // exactly this tolerance live).
    let body = r#"{"orders":[{"conid": "265598", "orderId": "42", "side": "BUY", "orderType": "Limit", "totalSize": 1, "status": "Submitted"}]}"#;
    let r = parse_order_reports(body, ACCOUNT, CONID, SYMBOL, &table()).unwrap();
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].venue_order_id.as_str(), "42");
}

#[test]
fn empty_orders_array_is_ok_empty() {
    let r = parse_order_reports(r#"{"orders":[]}"#, ACCOUNT, CONID, SYMBOL, &table()).unwrap();
    assert!(r.is_empty());
}

#[test]
fn order_missing_orders_key_is_err_not_panic() {
    assert!(parse_order_reports(r#"{"snapshot":true}"#, ACCOUNT, CONID, SYMBOL, &table()).is_err());
    assert!(parse_order_reports("not json", ACCOUNT, CONID, SYMBOL, &table()).is_err());
}

// --- parse_fill_reports -------------------------------------------------------------------------

#[test]
fn parses_trade_row_single_letter_side_and_commission_fallback() {
    let body = r#"[{
        "execution_id": "0000e1a7.deadbeef", "conid": 265598, "ticker": "AAPL",
        "side": "S", "size": 50, "price": "191.25", "trade_time_r": 1647538610000,
        "order_ref": "vt-order-client-id-2"
    }]"#;
    let r = parse_fill_reports(body, ACCOUNT, CONID, SYMBOL, &table()).unwrap();
    assert_eq!(r.len(), 1);
    let f = &r[0];
    assert_eq!(f.venue, Venue::Ibkr);
    assert_eq!(f.symbol, SYMBOL);
    assert_eq!(f.trade_id, "0000e1a7.deadbeef");
    assert_eq!(f.side, -1, "\"S\" → -1");
    assert_eq!(f.last_qty, 50.0);
    assert_eq!(f.last_price, 191.25, "string price parses");
    assert_eq!(f.commission, 0.0, "absent commission → 0.0, never a panic");
    assert_eq!(
        f.commission_asset,
        vike_model::Asset::from_word("USD"),
        "absent commission_currency → USD fallback"
    );
    assert_eq!(f.liquidity_side, LiquiditySide::Unknown, "cpapi /trades has no maker/taker flag");
    assert_eq!(f.order_client_id, Some(key("vt-order-client-id-2")));
    assert_eq!(f.timestamp, 1647538610000);
}

#[test]
fn trade_buy_spelling_and_explicit_commission() {
    let body = r#"[{
        "execution_id": "e2", "conid": 265598, "side": "BOT", "size": "10", "price": 150.0,
        "commission": "1.05", "commission_currency": "USD", "trade_time_r": 1
    }]"#;
    let f = &parse_fill_reports(body, ACCOUNT, CONID, SYMBOL, &table()).unwrap()[0];
    assert_eq!(f.side, 1, "\"BOT\" → +1");
    assert_eq!(f.last_qty, 10.0, "string size parses");
    assert_eq!(f.commission, 1.05);
    assert_eq!(f.commission_asset, vike_model::Asset::from_word("USD"));
}

#[test]
fn trade_conid_filter_drops_other_symbols() {
    let body = r#"[
        {"execution_id": "e1", "conid": 8314, "side": "B", "size": 1, "price": 1.0},
        {"execution_id": "e2", "conid": 265598, "side": "B", "size": 2, "price": 2.0}
    ]"#;
    let r = parse_fill_reports(body, ACCOUNT, CONID, SYMBOL, &table()).unwrap();
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].trade_id, "e2");
}

/// A trade row with no `execution_id` (absent or `""`) is SKIPPED, not reported with an empty id.
/// This gates the `TradeId::new` handling in `parse_fill_reports`: reverting it to a permissive
/// `.into()` turns the asserted 1 back into 3.
///
/// The hazard is reconcile-specific. `execution_id` is the key `recon::diff` looks up in
/// `seen_trade_ids`; an id-less report can never match, so it FABRICATES a `MissingFill` divergence,
/// and `MissingFill` is one of the two kinds `hybrid` AUTO-APPLIES — the invented divergence books
/// the fill a second time with no operator in front of it.
#[test]
fn trade_rows_without_an_execution_id_are_skipped() {
    let body = r#"[
        {"conid": 265598, "side": "B", "size": 1, "price": 1.0},
        {"execution_id": "", "conid": 265598, "side": "B", "size": 2, "price": 2.0},
        {"execution_id": "e3", "conid": 265598, "side": "B", "size": 3, "price": 3.0}
    ]"#;
    let r = parse_fill_reports(body, ACCOUNT, CONID, SYMBOL, &table()).unwrap();
    assert_eq!(r.len(), 1, "the absent-id and empty-id rows are both skipped");
    assert_eq!(r[0].trade_id, "e3", "only the identifiable fill is reported");
}

#[test]
fn trades_non_array_is_err() {
    assert!(parse_fill_reports(r#"{"error":"x"}"#, ACCOUNT, CONID, SYMBOL, &table()).is_err());
}

// --- parse_position_reports ---------------------------------------------------------------------

#[test]
fn parses_long_position_signed_qty() {
    let body = r#"[{"conid": 265598, "ticker": "AAPL", "position": 100, "avgPrice": 148.5, "avgCost": 148.5}]"#;
    let r = parse_position_reports(body, CONID, SYMBOL).unwrap();
    assert_eq!(r.len(), 1);
    let p = &r[0];
    assert_eq!(p.venue, Venue::Ibkr);
    assert_eq!(p.symbol, SYMBOL);
    assert_eq!(p.position_side, PositionSide::Both, "IBKR is net/one-way → BOTH");
    assert_eq!(p.qty, 100.0);
    assert_eq!(p.average_price, 148.5);
}

#[test]
fn parses_short_position_as_negative_qty() {
    let body = r#"[{"conid": 265598, "position": -30, "avgCost": 200.0}]"#;
    let p = &parse_position_reports(body, CONID, SYMBOL).unwrap()[0];
    assert_eq!(p.qty, -30.0, "the wire `position` is ALREADY signed");
    assert_eq!(p.average_price, 200.0, "avgPrice absent → avgCost fallback");
}

/// `avgCost` is per CONTRACT: an option held at a premium of 5.20 costs 520 a contract at multiplier
/// 100, and the fallback divides it back, as the socket path divides `average_cost`. A row stating
/// multiplier 0 (a stock) keeps its cost.
#[test]
fn the_avg_cost_fallback_divides_by_the_multiplier() {
    let body = r#"[{"conid": 265598, "position": 2, "avgCost": 520.0, "multiplier": 100}]"#;
    assert_eq!(parse_position_reports(body, CONID, SYMBOL).unwrap()[0].average_price, 5.2);
    let stock = r#"[{"conid": 265598, "position": 2, "avgCost": 148.5, "multiplier": 0}]"#;
    assert_eq!(parse_position_reports(stock, CONID, SYMBOL).unwrap()[0].average_price, 148.5);
}

#[test]
fn position_conid_filter_yields_empty_for_absent_symbol() {
    // A different symbol's position present → our conId matches nothing → empty (the client then
    // synthesizes the flat row; that synthesis is covered in the client, not this pure parser).
    let body = r#"[{"conid": 8314, "position": 5, "avgCost": 100.0}]"#;
    assert!(parse_position_reports(body, CONID, SYMBOL).unwrap().is_empty());
}

// --- parse_balance ------------------------------------------------------------------------------

#[test]
fn balance_reads_currency_cashbalance() {
    let body = r#"{"BASE":{"cashbalance": 1000000.0},"USD":{"cashbalance": 987654.32}}"#;
    assert_eq!(parse_balance(body, "USD").unwrap(), Some(987654.32));
}

/// The BASE block (a converted total) is read ONLY when it declares the contract's currency as the
/// base; a BASE block for another currency, or one that names no code, is NO seed.
#[test]
fn balance_falls_back_to_base_only_when_base_is_that_currency() {
    let declared_usd = r#"{"BASE":{"cashbalance": 5000.0, "currency": "USD"}}"#;
    assert_eq!(parse_balance(declared_usd, "USD").unwrap(), Some(5000.0), "base IS USD");
    assert_eq!(parse_balance(declared_usd, "EUR").unwrap(), None, "base is not EUR → no seed");
    let undeclared = r#"{"BASE":{"cashbalance": 5000.0, "currency": "BASE"}}"#;
    assert_eq!(parse_balance(undeclared, "USD").unwrap(), None, "a base that names no code");
    let bare = r#"{"BASE":{"cashbalance": 5000.0}}"#;
    assert_eq!(parse_balance(bare, "EUR").unwrap(), None, "the old blind fallback is gone");
}

#[test]
fn balance_absent_is_none_and_malformed_is_err() {
    assert_eq!(parse_balance(r#"{"GBP":{"cashbalance": 1.0}}"#, "USD").unwrap(), None);
    assert!(parse_balance("not json", "USD").is_err());
}

// --- normalize_order_status (the full status table) ---------------------------------------------

#[test]
fn status_table_normalizes_every_ibkr_spelling() {
    for (raw, want) in [
        ("Filled", vike_model::OrderStatus::Filled),
        ("Cancelled", vike_model::OrderStatus::Canceled),
        ("ApiCancelled", vike_model::OrderStatus::Canceled),
        ("PendingCancel", vike_model::OrderStatus::PendingCancel),
        ("PreSubmitted", vike_model::OrderStatus::Accepted),
        ("Submitted", vike_model::OrderStatus::Accepted),
        ("PendingSubmit", vike_model::OrderStatus::Accepted),
        ("Inactive", vike_model::OrderStatus::Rejected),
        ("Rejected", vike_model::OrderStatus::Rejected),
        // IBKR documents both for an order that still works (`OrderStatusKind::from_ibkr` names the page)
        ("WarnState", vike_model::OrderStatus::Accepted),
        ("PreCancelled", vike_model::OrderStatus::PendingCancel),
        // a word IB does not document is Rejected (warned), as the exec path reads it
        ("SomeNewIbWord", vike_model::OrderStatus::Rejected),
    ] {
        assert_eq!(normalize_order_status(raw, 0.0), want, "{raw}");
    }
}

// --- account scoping, the session account, and positions paging ---------------------------------

/// The account-FREE `/orders` and `/trades` paths answer for every account the session holds; a
/// row naming ANOTHER account is not this account's, a row naming none is kept.
#[test]
fn order_and_fill_rows_naming_another_account_are_dropped() {
    let orders = r#"{"orders":[
        {"conid":265598,"orderId":1,"acct":"DU1234567","side":"BUY","totalSize":1,"status":"Submitted"},
        {"conid":265598,"orderId":2,"acct":"DU7654321","side":"BUY","totalSize":1,"status":"Submitted"},
        {"conid":265598,"orderId":3,"side":"BUY","totalSize":1,"status":"Submitted"}
    ]}"#;
    let ids: Vec<String> = parse_order_reports(orders, ACCOUNT, CONID, SYMBOL, &table())
        .unwrap()
        .iter()
        .map(|o| o.venue_order_id.to_string())
        .collect();
    assert_eq!(ids, ["1", "3"]);
    let trades = r#"[
        {"conid":265598,"execution_id":"e1","account":"DU1234567","side":"B","size":1,"price":1},
        {"conid":265598,"execution_id":"e2","account":"DU7654321","side":"B","size":1,"price":1},
        {"conid":265598,"execution_id":"e3","accountCode":"DU7654321","side":"B","size":1,"price":1}
    ]"#;
    let fills = parse_fill_reports(trades, ACCOUNT, CONID, SYMBOL, &table()).unwrap();
    assert_eq!(fills.len(), 1);
    assert_eq!(fills[0].trade_id, "e1");
}

/// A session that does not hold the configured account is refused; one that does passes; an
/// answer with no `accounts` array is refused too.
#[test]
fn the_session_must_hold_the_configured_account() {
    let v = serde_json::json!({"accounts": ["DU1234567", "DU7654321"], "isPaper": true});
    assert!(session_holds_account(&v, ACCOUNT).is_ok());
    let err = session_holds_account(&v, "DU0000000").unwrap_err();
    assert_eq!(
        err,
        "the CP Gateway session does not hold the configured IBKR account (2 account(s) listed); \
         reconcile stays unwired rather than report another account's book",
        "the refusal names no account number"
    );
    assert!(session_holds_account(&serde_json::json!({}), ACCOUNT).is_err());
}

/// 30 rows of OTHER contracts on page 0 (a full page), the symbol on page 1: it is FOUND, never
/// reported flat because page 0 was full.
#[test]
fn a_position_on_page_one_is_found() {
    let other: Vec<String> =
        (0..30).map(|i| format!(r#"{{"conid": {}, "position": 1}}"#, 1000 + i)).collect();
    let page0 = format!("[{}]", other.join(","));
    let page1 = r#"[{"conid": 265598, "position": -7, "avgPrice": 150.0}]"#.to_string();
    let mut asked = Vec::new();
    let r = collect_position_pages(
        |page| {
            asked.push(page);
            Ok(match page {
                0 => page0.clone(),
                1 => page1.clone(),
                _ => panic!("paged past the page that held the symbol"),
            })
        },
        CONID,
        SYMBOL,
    )
    .unwrap();
    assert_eq!(asked, [0, 1]);
    assert_eq!((r.len(), r[0].qty), (1, -7.0));
}

/// A short page ends the read: an absent symbol is then the flat row. A page that fails, after a
/// full one, fails the read (never flat).
#[test]
fn a_short_page_ends_the_read_and_a_failed_page_is_an_error() {
    let flat = collect_position_pages(|_| Ok("[]".to_string()), CONID, SYMBOL).unwrap();
    assert_eq!(flat, vec![vike_model::PositionStatusReport::flat(Venue::Ibkr, SYMBOL)]);
    let full: Vec<String> =
        (0..30).map(|i| format!(r#"{{"conid": {}, "position": 1}}"#, 1000 + i)).collect();
    let full = format!("[{}]", full.join(","));
    let failed = collect_position_pages(
        |page| if page == 0 { Ok(full.clone()) } else { Err("HTTP 500".to_string()) },
        CONID,
        SYMBOL,
    );
    assert!(failed.unwrap_err().contains("page 1"));
    let endless = collect_position_pages(|_| Ok(full.clone()), CONID, SYMBOL);
    assert!(endless.is_err(), "a gateway that never serves a short page has no answer");
}
