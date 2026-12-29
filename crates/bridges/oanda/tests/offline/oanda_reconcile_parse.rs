//! Pure parse tests for the OANDA `ReconcileClient` report parsers (recon-breadth → OANDA) — NO
//! network: feeds synthetic v20 JSON bodies (built with `serde_json::json!`, the SAME UNIX-format
//! string-scalar shape a live account returns) straight to `vike_oanda::reconcile`'s pure
//! `parse_*` functions. Covers the tricky bits the module doc calls out: signed-`units` → side/qty,
//! the instrument client-side filter + canonical-symbol stamping, net long/short position folding,
//! `ORDER_FILL`-only fill filtering with the `orderID`/`clientExtensions.id`/`clientOrderID` lift,
//! order-state normalization, and every empty/absent/partial edge.

use serde_json::json;
use vike_model::Venue;
use vike_model::events::{LiquiditySide, PositionSide};
use vike_oanda::reconcile::{
    normalize_order_state, parse_balance, parse_fill_reports, parse_order_reports,
    parse_position_reports,
};
use vike_order_sessions::test_support::{key, table};

const INSTR: &str = "EUR_USD";
const SYMBOL: &str = "EURUSD";

// --- parse_order_reports -------------------------------------------------------------------------

#[test]
fn parses_resting_limit_order_every_field() {
    let body = json!({
        "orders": [{
            "id": "6375",
            "createTime": "1478024434.937173861",
            "type": "LIMIT",
            "instrument": "EUR_USD",
            "units": "100",
            "price": "1.07000",
            "timeInForce": "GTC",
            "state": "PENDING",
            "clientExtensions": { "id": "my_order_100" }
        }],
        "lastTransactionID": "6375"
    });
    let r = parse_order_reports(&body, INSTR, SYMBOL, &table());
    assert_eq!(r.len(), 1);
    let o = &r[0];
    assert_eq!(o.venue, Venue::Oanda);
    assert_eq!(o.symbol, SYMBOL, "the CANONICAL vike symbol is stamped, not the OANDA form");
    assert_eq!(o.venue_order_id.as_str(), "6375");
    assert_eq!(o.order_client_id, Some(key("my_order_100")));
    assert_eq!(o.side, 1, "positive units → buy");
    assert_eq!(o.order_type, vike_model::OrderType::Limit, "OANDA `type` lower-cased");
    assert_eq!(o.qty, 100.0);
    assert_eq!(o.filled_qty, 0.0, "a resting order carries no fill progress");
    assert_eq!(o.average_price, 0.0);
    assert_eq!(o.status, vike_model::OrderStatus::Accepted, "PENDING → ACCEPTED");
    assert_eq!(o.timestamp, 1_478_024_434_937);
    assert_eq!((o.price, o.trigger_price), (Some(1.07), None), "a LIMIT's `price` is its limit");
}

#[test]
fn sell_order_reads_negative_units_and_absent_client_id_is_none() {
    let body = json!({
        "orders": [{
            "id": "7", "createTime": "1.0", "type": "STOP", "instrument": "EUR_USD",
            "units": "-2500", "price": "1.04120", "state": "PENDING"
        }]
    });
    let r = parse_order_reports(&body, INSTR, SYMBOL, &table());
    assert_eq!(r[0].side, -1, "negative units → sell");
    assert_eq!(r[0].qty, 2500.0, "qty is the magnitude");
    assert_eq!(r[0].order_type, vike_model::OrderType::Stop);
    assert_eq!(r[0].order_client_id, None, "no clientExtensions → None (externally placed)");
    assert_eq!(
        (r[0].price, r[0].trigger_price),
        (None, Some(1.0412)),
        "a STOP's `price` is its trigger"
    );
    // an order whose row states no `price` reports none, never a zero
    let bare = json!({
        "orders": [{ "id": "9", "type": "LIMIT", "instrument": "EUR_USD", "units": "1", "state": "PENDING" }]
    });
    let r = parse_order_reports(&bare, INSTR, SYMBOL, &table());
    assert_eq!(
        (r[0].price, r[0].trigger_price, r[0].trail, r[0].trail_percent),
        (None, None, None, None)
    );
}

/// A resting MARKET_IF_TOUCHED (what the exec half sends for a priceless `take_profit`) reads back as a
/// `TakeProfit`, so a restart adopts the order under the kind it was placed as.
#[test]
fn a_market_if_touched_reads_as_a_take_profit() {
    let body = json!({
        "orders": [{
            "id": "8", "createTime": "1.0", "type": "MARKET_IF_TOUCHED", "instrument": "EUR_USD",
            "units": "-100", "price": "1.12000", "state": "PENDING",
            "clientExtensions": { "id": "mit-1" }
        }]
    });
    let r = parse_order_reports(&body, INSTR, SYMBOL, &table());
    assert_eq!(r[0].order_type, vike_model::OrderType::TakeProfit);
    assert_eq!((r[0].side, r[0].qty), (-1, 100.0));
    assert_eq!(r[0].order_client_id, Some(key("mit-1")));
    assert_eq!((r[0].price, r[0].trigger_price), (None, Some(1.12)), "its `price` is the trigger");
}

#[test]
fn order_filter_drops_other_instruments_and_instrumentless_exit_orders() {
    let body = json!({
        "orders": [
            { "id": "1", "type": "LIMIT", "instrument": "GBP_USD", "units": "1", "state": "PENDING" },
            // an exit order (TAKE_PROFIT) references a tradeID, carries NO instrument → dropped
            { "id": "2", "type": "TAKE_PROFIT", "tradeID": "55", "price": "1.2", "state": "PENDING" },
            { "id": "3", "type": "LIMIT", "instrument": "EUR_USD", "units": "1", "state": "PENDING" }
        ]
    });
    let r = parse_order_reports(&body, INSTR, SYMBOL, &table());
    assert_eq!(r.len(), 1, "only the EUR_USD entry order survives");
    assert_eq!(r[0].venue_order_id.as_str(), "3");
}

#[test]
fn empty_and_absent_order_bodies_yield_no_rows() {
    assert!(parse_order_reports(&json!({ "orders": [] }), INSTR, SYMBOL, &table()).is_empty());
    assert!(
        parse_order_reports(&json!({}), INSTR, SYMBOL, &table()).is_empty(),
        "absent `orders` key"
    );
    assert!(parse_order_reports(&json!({ "orders": "nope" }), INSTR, SYMBOL, &table()).is_empty());
}

#[test]
fn every_order_state_normalizes() {
    for (state, want) in [
        ("PENDING", vike_model::OrderStatus::Accepted),
        ("TRIGGERED", vike_model::OrderStatus::Accepted),
        ("FILLED", vike_model::OrderStatus::Filled),
        ("CANCELLED", vike_model::OrderStatus::Canceled),
    ] {
        assert_eq!(normalize_order_state(state), want, "{state}");
        let body = json!({ "orders": [{ "id": "1", "instrument": "EUR_USD", "units": "1", "type": "LIMIT", "state": state }] });
        assert_eq!(parse_order_reports(&body, INSTR, SYMBOL, &table())[0].status, want);
    }
}

// --- parse_position_reports ----------------------------------------------------------------------

#[test]
fn parses_net_long_position() {
    let body = json!({
        "positions": [{
            "instrument": "EUR_USD",
            "long":  { "units": "150", "averagePrice": "1.10000" },
            "short": { "units": "0",   "averagePrice": "0" }
        }]
    });
    let r = parse_position_reports(&body, INSTR, SYMBOL);
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].venue, Venue::Oanda);
    assert_eq!(r[0].symbol, SYMBOL);
    assert_eq!(r[0].position_side, PositionSide::Both, "OANDA is a net/one-way account");
    assert_eq!(r[0].qty, 150.0);
    assert_eq!(r[0].average_price, 1.10000, "net long → long leg's averagePrice");
    assert_eq!(r[0].timestamp, 0);
}

#[test]
fn parses_net_short_position_as_negative_quantity() {
    let body = json!({
        "positions": [{
            "instrument": "EUR_USD",
            "long":  { "units": "0", "averagePrice": "0" },
            "short": { "units": "-300", "averagePrice": "1.09500" }
        }]
    });
    let r = parse_position_reports(&body, INSTR, SYMBOL);
    assert_eq!(r[0].qty, -300.0, "short.units is already signed negative");
    assert_eq!(r[0].average_price, 1.09500, "net short → short leg's averagePrice");
}

/// **Both sides open (a locked pair on a `hedgingEnabled` account) are a `Long` and a `Short` row**, each at its
/// own side's `averagePrice` (owner, 2026-11-11: the locked-pair rule, through `PositionStatusReport::from_legs`).
/// One net row read long 10 @ 1.1000 + short 4 @ 1.1100 as 6 @ 1.1000, the larger side's price: a cost basis
/// the net does not have, which `hybrid` would have booked. The two rows still sum to the net.
#[test]
fn both_sides_open_are_a_long_and_a_short_row_each_at_its_own_price() {
    let body = json!({
        "positions": [{
            "instrument": "EUR_USD",
            "long":  { "units": "10", "averagePrice": "1.10000" },
            "short": { "units": "-4", "averagePrice": "1.11000" }
        }]
    });
    let r = parse_position_reports(&body, INSTR, SYMBOL);
    let rows: Vec<_> = r.iter().map(|p| (p.position_side, p.qty)).collect();
    assert_eq!(rows, [(PositionSide::Long, 10.0), (PositionSide::Short, -4.0)], "{r:?}");
    assert!(
        (r[0].average_price - 1.1).abs() < 1e-12 && (r[1].average_price - 1.11).abs() < 1e-12,
        "{r:?}"
    );
    assert_eq!(r[0].qty + r[1].qty, 6.0, "the rows still sum to the net");
    assert!(r.iter().all(|p| p.venue == Venue::Oanda && p.symbol == SYMBOL && p.timestamp == 0));
}

#[test]
fn a_flat_listed_position_folds_to_net_zero() {
    // OANDA `/positions` lists a closed instrument with both legs at 0 — it must fold to a flat row
    // (present, qty 0), which the driver treats identically to the synthesized-flat case.
    let body = json!({
        "positions": [{
            "instrument": "EUR_USD",
            "long":  { "units": "0", "averagePrice": "0" },
            "short": { "units": "0", "averagePrice": "0" }
        }]
    });
    let r = parse_position_reports(&body, INSTR, SYMBOL);
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].qty, 0.0);
    assert_eq!(r[0].average_price, 0.0);
}

#[test]
fn position_filter_drops_other_instruments_and_empty_bodies_yield_nothing() {
    let body = json!({
        "positions": [{ "instrument": "USD_JPY", "long": { "units": "1" }, "short": { "units": "0" } }]
    });
    assert!(
        parse_position_reports(&body, INSTR, SYMBOL).is_empty(),
        "a different instrument is filtered out (the client then synthesizes the flat row)"
    );
    assert!(parse_position_reports(&json!({ "positions": [] }), INSTR, SYMBOL).is_empty());
    assert!(parse_position_reports(&json!({}), INSTR, SYMBOL).is_empty());
}

// --- parse_fill_reports --------------------------------------------------------------------------

#[test]
fn parses_order_fill_transaction_every_field() {
    let body = json!({
        "transactions": [{
            "type": "ORDER_FILL",
            "id": "6373",
            "time": "1478012400.000000000",
            "orderID": "6372",
            "instrument": "EUR_USD",
            "units": "1000",
            "price": "1.09000",
            "commission": "0.04",
            "clientExtensions": { "id": "order-client-id-9" }
        }],
        "lastTransactionID": "6373"
    });
    let r = parse_fill_reports(&body, INSTR, SYMBOL, "USD", &table());
    assert_eq!(r.len(), 1);
    let f = &r[0];
    assert_eq!(f.venue, Venue::Oanda);
    assert_eq!(f.symbol, SYMBOL);
    assert_eq!(f.trade_id, "6373", "the fill transaction id is the trade id");
    assert_eq!(f.venue_order_id.as_str(), "6372", "orderID → venue_order_id");
    assert_eq!(f.order_client_id, Some(key("order-client-id-9")));
    assert_eq!(f.side, 1);
    assert_eq!(f.last_qty, 1000.0);
    assert_eq!(f.last_price, 1.09);
    assert_eq!(f.commission, 0.04);
    assert_eq!(
        f.commission_asset,
        vike_model::Asset::from_word("USD"),
        "stamped with the account home currency"
    );
    assert_eq!(f.liquidity_side, LiquiditySide::Unknown);
    assert_eq!(f.timestamp, 1_478_012_400_000);
}

#[test]
fn fill_reads_negative_units_as_sell_and_missing_commission_as_zero() {
    let body = json!({
        "transactions": [{
            "type": "ORDER_FILL", "id": "9", "time": "2.0", "orderID": "8",
            "instrument": "EUR_USD", "units": "-500", "price": "1.10"
        }]
    });
    let r = parse_fill_reports(&body, INSTR, SYMBOL, "EUR", &table());
    assert_eq!(r[0].side, -1);
    assert_eq!(r[0].last_qty, 500.0);
    assert_eq!(r[0].commission, 0.0, "absent commission → 0.0");
    assert_eq!(r[0].order_client_id, None);
    assert_eq!(r[0].commission_asset, vike_model::Asset::from_word("EUR"));
}

/// A fill row with no usable `units` or price is skipped, never reported at 0; `price` is deprecated in v20's
/// `OrderFillTransaction`, so `fullVWAP` answers when it is missing, as the live stream reads it. The good rows survive.
#[test]
fn a_fill_without_a_price_or_units_is_skipped_and_full_vwap_stands_in_for_price() {
    let body = json!({
        "transactions": [
            { "type": "ORDER_FILL", "id": "1", "instrument": "EUR_USD", "units": "1000" },
            { "type": "ORDER_FILL", "id": "2", "instrument": "EUR_USD", "units": "1000", "price": "0" },
            { "type": "ORDER_FILL", "id": "3", "instrument": "EUR_USD", "units": "1000", "price": "NaN" },
            { "type": "ORDER_FILL", "id": "4", "instrument": "EUR_USD", "units": "1000", "price": null, "fullVWAP": "x" },
            { "type": "ORDER_FILL", "id": "5", "instrument": "EUR_USD", "price": "1.1" },
            { "type": "ORDER_FILL", "id": "6", "instrument": "EUR_USD", "units": "0", "price": "1.1" },
            { "type": "ORDER_FILL", "id": "7", "instrument": "EUR_USD", "units": "-1000", "fullVWAP": "1.0931" },
            { "type": "ORDER_FILL", "id": "8", "instrument": "EUR_USD", "units": "1000", "price": "1.093", "fullVWAP": "1.0931" }
        ]
    });
    let r = parse_fill_reports(&body, INSTR, SYMBOL, "USD", &table());
    let rows: Vec<_> =
        r.iter().map(|f| (f.trade_id.to_string(), f.side, f.last_qty, f.last_price)).collect();
    assert_eq!(
        rows,
        [("7".to_string(), -1, 1000.0, 1.0931), ("8".to_string(), 1, 1000.0, 1.093)],
        "`price` first, else `fullVWAP`"
    );
}

// The fill of a stop of ours that fired while the node was UP, as the practice account sent it
// (2026-10-26, order `b7oandabs`): the order's client id sits at the TOP level of the transaction,
// with no `clientExtensions`. Read from `/clientExtensions/id` alone it came back `None`, and the
// reconcile pass held the fill as a `MissingFill` with `order_client_id=None`.
#[test]
fn a_fill_with_a_top_level_order_client_id_names_the_order() {
    let body = json!({
        "transactions": [{
            "id": "85", "type": "ORDER_FILL", "orderID": "82", "clientOrderID": "b7oandabs",
            "instrument": "EUR_USD", "units": "1", "price": "1.12192"
        }]
    });
    let r = parse_fill_reports(&body, INSTR, SYMBOL, "USD", &table());
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].order_client_id, Some(key("b7oandabs")));
    assert_eq!(r[0].trade_id, "85");
    assert_eq!(r[0].venue_order_id.as_str(), "82", "the venue id stays its own field");
    assert_eq!(r[0].last_price, 1.12192);
}

#[test]
fn a_fills_client_extensions_id_still_names_the_order_and_wins_over_the_top_level_one() {
    let body = json!({
        "transactions": [{
            "id": "6", "type": "ORDER_FILL", "orderID": "5", "instrument": "EUR_USD",
            "units": "1", "price": "1.1",
            "clientExtensions": { "id": "from-extensions" }, "clientOrderID": "from-top-level"
        }]
    });
    let r = parse_fill_reports(&body, INSTR, SYMBOL, "USD", &table());
    assert_eq!(r[0].order_client_id, Some(key("from-extensions")));
}

// A fill that OPENED a trade carries `tradeOpened`, and its `clientExtensions.id` is the TRADE's client
// id, set on the trade and not on the order. Only the transaction's own `clientExtensions` and
// `clientOrderID` name the order; a nested trade id must never stand in for it.
#[test]
fn a_trade_opened_client_extensions_id_is_not_the_orders_client_id() {
    let trade_only = json!({
        "transactions": [{
            "id": "9", "type": "ORDER_FILL", "orderID": "8", "instrument": "EUR_USD",
            "units": "1", "price": "1.1",
            "tradeOpened": { "tradeID": "9", "units": "1", "clientExtensions": { "id": "trade-order-client-id" } }
        }]
    });
    let r = parse_fill_reports(&trade_only, INSTR, SYMBOL, "USD", &table());
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].order_client_id, None, "a trade's client id names no local order");

    let with_order_id = json!({
        "transactions": [{
            "id": "9", "type": "ORDER_FILL", "orderID": "8", "instrument": "EUR_USD",
            "units": "1", "price": "1.1", "clientOrderID": "the-orders",
            "tradeOpened": { "tradeID": "9", "units": "1", "clientExtensions": { "id": "trade-order-client-id" } }
        }]
    });
    let r = parse_fill_reports(&with_order_id, INSTR, SYMBOL, "USD", &table());
    assert_eq!(r[0].order_client_id, Some(key("the-orders")));
}

#[test]
fn a_fill_with_no_client_id_is_none_and_the_venue_order_id_is_not_one() {
    // No id at all; an EMPTY one in either spelling; a non-string one. `orderID` is present in every
    // case and must never stand in (`execution/user_data.rs` does that as a last resort; a reconcile row must
    // stay `None` so an external fill reads as external).
    for extra in [
        json!({}),
        json!({ "clientOrderID": "" }),
        json!({ "clientExtensions": { "id": "" }, "clientOrderID": "" }),
        json!({ "clientOrderID": 7 }),
    ] {
        let mut fill = json!({
            "id": "8", "type": "ORDER_FILL", "orderID": "7", "instrument": "EUR_USD",
            "units": "1", "price": "1.1"
        });
        fill.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        let r =
            parse_fill_reports(&json!({ "transactions": [fill] }), INSTR, SYMBOL, "USD", &table());
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].order_client_id, None, "{extra}");
    }
}

#[test]
fn an_order_report_still_reads_client_extensions_only() {
    // The fallback is the FILL path's: an order object has no top-level `clientOrderID` in v20, and
    // the order path's behaviour is not part of this change.
    let body = json!({
        "orders": [{
            "id": "3", "type": "STOP", "instrument": "EUR_USD", "units": "1", "state": "PENDING",
            "clientOrderID": "top-level-is-not-read-here"
        }]
    });
    assert_eq!(parse_order_reports(&body, INSTR, SYMBOL, &table())[0].order_client_id, None);
}

#[test]
fn fill_filter_keeps_only_order_fills_for_this_instrument() {
    let body = json!({
        "transactions": [
            { "type": "ORDER_FILL", "id": "1", "orderID": "a", "instrument": "GBP_USD", "units": "1", "price": "1" },
            { "type": "MARKET_ORDER", "id": "2", "instrument": "EUR_USD" },       // not a fill
            { "type": "ORDER_CANCEL", "id": "3", "instrument": "EUR_USD" },       // not a fill
            { "type": "ORDER_FILL", "id": "4", "orderID": "b", "instrument": "EUR_USD", "units": "2", "price": "1.1" }
        ],
        "lastTransactionID": "4"
    });
    let r = parse_fill_reports(&body, INSTR, SYMBOL, "USD", &table());
    assert_eq!(r.len(), 1, "only the EUR_USD ORDER_FILL survives");
    assert_eq!(r[0].trade_id, "4");
    assert_eq!(r[0].venue_order_id.as_str(), "b");
}

#[test]
fn empty_and_absent_transaction_bodies_yield_no_fills() {
    assert!(
        parse_fill_reports(&json!({ "transactions": [] }), INSTR, SYMBOL, "USD", &table())
            .is_empty()
    );
    assert!(parse_fill_reports(&json!({}), INSTR, SYMBOL, "USD", &table()).is_empty());
}

// --- parse_balance -------------------------------------------------------------------------------

#[test]
fn parses_summary_balance_and_handles_absence() {
    let body = json!({
        "account": { "id": "101-004-1-001", "balance": "99873.4200", "currency": "USD", "lastTransactionID": "6373" },
        "lastTransactionID": "6373"
    });
    assert_eq!(parse_balance(&body), Some(99873.42));
    assert_eq!(parse_balance(&json!({ "account": {} })), None, "no balance field → None");
    assert_eq!(parse_balance(&json!({})), None, "no account object → None");
}
