//! **Every aster decoder that reads an order id back, pinned to the exact event or report it yields** (plan D
//! N5″-4, the goldens taken BEFORE the order id became a key inside the bridge).
//!
//! Aster stamps no broker prefix, so every id is read exactly as the venue echoes it: our id (`0a1b2c3d17`), our
//! id at the 32-character limit, a `x-LINK-…` id (another tool's: foreign with no link id, kept as received) and an
//! id of an order placed by hand (a spot FILL of it carries no id). Each output is compared as the JSON the wire and
//! the journal carry (`serde_json::to_value`), so every field is pinned, not only the id. The doors are aster's own:
//! `map_aster_private`, the perp pump's `map_perp_stream` (with no link id), `map_aster_history`,
//! `map_aster_perp_history`, and the reconcile parsers `parse_spot_open_orders` / `parse_perp_open_orders`.
//!
//! ⚠ These pins are what the id-as-key change must leave byte-identical: a change that needs one edited changed
//! what a decoder emits.

use serde_json::{Value, json};
use vike_aster::execution::event_mapper::spot::map_aster_private;
use vike_aster::execution::resync::{map_aster_history, map_aster_perp_history};
use vike_aster::reconcile::{parse_perp_open_orders, parse_spot_open_orders};
use vike_binance::family::execution::event_mapper::perp::map_perp_stream;
use vike_model::Venue;
use vike_model::orders::client_id::with_order_table;
use vike_order_sessions::test_support::table;

const OURS: &str = "0a1b2c3d17";
const OURS2: &str = "0a1b2c3d18";
/// Our id at the venue's 32-character limit.
const LONG: &str = "wxyzWS00A307k3x9q2m7d1p4CSTP9R99";
/// A binance-style broker id: aster has no link id, so it is foreign and kept as received.
const PREFIXED: &str = "x-LINK-0a1b2c3d17";
/// An order placed in the venue's app.
const HAND: &str = "web_ab12cd34";

/// `f`'s JSON with the process's test table in scope: a reconcile report carries its id as a key of the table it was
/// parsed into (`vike_order_sessions::test_support::table`), which writes it back as its text, so the pins stay the text's.
fn in_table(f: impl FnOnce() -> serde_json::Result<Value>) -> serde_json::Result<Value> {
    with_order_table(&table(), f)
}

/// Every case whose output (`got`, as the wire and the journal serialize it) is not `want`, reported together.
fn pin_all(cases: Vec<(&str, serde_json::Result<Value>, Value)>) {
    let wrong: Vec<String> = cases
        .into_iter()
        .filter_map(|(case, got, want)| {
            let got = got.expect("the output serializes");
            (got != want).then(|| format!("{case}:\n  got  {got}\n  want {want}"))
        })
        .collect();
    assert!(wrong.is_empty(), "{} case(s) differ:\n{}", wrong.len(), wrong.join("\n"));
}

// Each decoder reads its ids into the test table, and the JSON writes each key back as its text in it.

fn spot(frame: Value) -> serde_json::Result<Value> {
    let events = map_aster_private(&frame, Venue::Aster, "BTCUSDT", &table());
    with_order_table(&table(), || serde_json::to_value(events))
}

fn perp(frame: Value) -> serde_json::Result<Value> {
    let events = map_perp_stream(&frame, Venue::Aster, "BTCUSDT.P", None, &table());
    with_order_table(&table(), || serde_json::to_value(events))
}

/// A fill as it rides inside its wrap, stamped 15; [`tagged`] makes it the bare `FillEvent`.
fn fill(
    id: &str,
    symbol: &str,
    side: i32,
    (qty, price, fee): (f64, f64, f64),
    maker: &str,
    t: &str,
) -> Value {
    json!({"trade_id": t, "order_client_id": id, "venue": "aster", "symbol": symbol, "side": side,
           "last_qty": qty, "last_price": price, "commission": fee, "commission_asset": "USDT",
           "liquidity_side": maker, "timestamp": 15, "mark_price": null, "position_side": "BOTH"})
}

fn tagged(mut fill: Value) -> Value {
    fill["type"] = json!("FillEvent");
    fill
}

#[test]
fn the_streams_read_every_id_shape_to_their_exact_events() {
    let spot_fill = fill(OURS, "BTCUSDT", 1, (0.01, 50_000.0, 0.05), "maker", "777");
    let hand_fill = fill("", "BTCUSDT", -1, (0.02, 50_100.0, 1.002), "taker", "778");
    let perp_fill = fill(OURS, "BTCUSDT.P", -1, (0.01, 50_000.0, 0.02), "taker", "888");
    let otu = |o: Value| json!({"e": "ORDER_TRADE_UPDATE", "T": 15, "o": o});
    pin_all(vec![
        (
            "spot NEW, ours",
            spot(
                json!({"e": "executionReport", "s": "BTCUSDT", "x": "NEW", "X": "NEW", "c": OURS, "T": 11,
                        "i": 5001}),
            ),
            json!([{"type": "OrderAccepted", "order_client_id": OURS, "venue_order_id": "5001", "timestamp": 11}]),
        ),
        (
            "spot NEW, a broker-prefixed id: foreign, kept as received",
            spot(
                json!({"e": "executionReport", "s": "BTCUSDT", "x": "NEW", "X": "NEW", "c": PREFIXED, "T": 11,
                        "i": 5002}),
            ),
            json!([{"type": "OrderAccepted", "order_client_id": PREFIXED, "venue_order_id": "5002",
                    "timestamp": 11}]),
        ),
        (
            "spot CANCELED: the resting id is `C`",
            spot(
                json!({"e": "executionReport", "s": "BTCUSDT", "x": "CANCELED", "X": "CANCELED", "C": LONG,
                        "c": "web_cancel1", "r": "NONE", "T": 12, "i": 5003}),
            ),
            json!([{"type": "OrderCanceled", "order_client_id": LONG, "timestamp": 12,
                    "cause": "venue"}]),
        ),
        (
            "spot CANCELED with the family's `vkrp` replace-cancel id in `c`: no event",
            spot(
                json!({"e": "executionReport", "s": "BTCUSDT", "x": "CANCELED", "X": "CANCELED", "C": OURS,
                        "c": "vkrp1760000000000-1", "r": "NONE", "T": 12, "i": 5001}),
            ),
            json!([]),
        ),
        (
            "spot REJECTED at placement",
            spot(
                json!({"e": "executionReport", "s": "BTCUSDT", "x": "REJECTED", "X": "REJECTED", "c": OURS2,
                        "r": "INSUFFICIENT_BALANCE", "T": 13, "i": 5004}),
            ),
            json!([{"type": "OrderRejected", "order_client_id": OURS2, "timestamp": 13,
                    "error": {"id": 12_023_209_258_547_266_725_u64, "params": [{"text": "INSUFFICIENT_BALANCE"}]}}]),
        ),
        (
            "spot TRADE of ours, FILLED",
            spot(
                json!({"e": "executionReport", "s": "BTCUSDT", "x": "TRADE", "X": "FILLED", "c": OURS,
                        "S": "BUY", "l": "0.01", "L": "50000", "n": "0.05", "N": "USDT", "t": 777, "m": true,
                        "T": 15, "i": 5001}),
            ),
            json!([tagged(spot_fill.clone()),
                   {"type": "OrderFilled", "order_client_id": OURS, "fill": spot_fill, "timestamp": 15}]),
        ),
        (
            "spot TRADE of a hand order: the fill carries no id, its wrap the venue's",
            spot(
                json!({"e": "executionReport", "s": "BTCUSDT", "x": "TRADE", "X": "PARTIALLY_FILLED",
                        "c": HAND, "S": "SELL", "l": "0.02", "L": "50100", "n": "1.002", "N": "USDT", "t": 778,
                        "m": false, "T": 15, "i": 5005}),
            ),
            json!([tagged(hand_fill.clone()),
                   {"type": "OrderPartiallyFilled", "order_client_id": HAND, "fill": hand_fill, "timestamp": 15}]),
        ),
        (
            "perp NEW, a broker-prefixed id: foreign, kept as received",
            perp(otu(json!({"s": "BTCUSDT", "c": PREFIXED, "x": "NEW", "X": "NEW", "i": 6001}))),
            json!([{"type": "OrderAccepted", "order_client_id": PREFIXED, "venue_order_id": "6001",
                    "timestamp": 15}]),
        ),
        (
            "perp CANCELED, ours at the length limit",
            perp(otu(
                json!({"s": "BTCUSDT", "c": LONG, "x": "CANCELED", "X": "CANCELED", "i": 6002}),
            )),
            json!([{"type": "OrderCanceled", "order_client_id": LONG, "timestamp": 15,
                    "cause": "venue"}]),
        ),
        (
            "perp EXPIRED, ours",
            perp(otu(
                json!({"s": "BTCUSDT", "c": OURS2, "x": "EXPIRED", "X": "EXPIRED", "i": 6003}),
            )),
            json!([{"type": "OrderExpired", "order_client_id": OURS2, "timestamp": 15}]),
        ),
        (
            "perp TRADE of ours, FILLED",
            perp(otu(
                json!({"s": "BTCUSDT", "c": OURS, "x": "TRADE", "X": "FILLED", "S": "SELL", "l": "0.01",
                            "L": "50000", "n": "0.02", "N": "USDT", "t": 888, "m": false, "ps": "BOTH",
                            "i": 6004}),
            )),
            json!([tagged(perp_fill.clone()),
                   {"type": "OrderFilled", "order_client_id": OURS, "fill": perp_fill, "timestamp": 15}]),
        ),
        (
            "perp TRADE of the venue's liquidation order: PositionLiquidated only",
            perp(otu(
                json!({"s": "BTCUSDT", "c": "autoclose-1760000000000123", "x": "TRADE", "X": "FILLED",
                            "S": "SELL", "l": "0.01", "L": "45000", "n": "0.5", "N": "USDT", "t": 889,
                            "m": false, "ps": "BOTH", "i": 6005}),
            )),
            json!([{"type": "PositionLiquidated", "venue": "aster", "symbol": "BTCUSDT.P",
                    "position_side": "BOTH", "qty": 0.01, "liquidation_price": 45_000.0, "fee": 0.5,
                    "timestamp": 15, "trade_id": "889"}]),
        ),
        (
            "perp TRADE_LITE: dropped (aster has no early-fill hint)",
            perp(
                json!({"e": "TRADE_LITE", "T": 15, "s": "BTCUSDT", "q": "0.01", "p": "0", "m": false, "c": OURS,
                        "S": "BUY", "L": "50000", "l": "0.01", "t": 890, "i": 6004}),
            ),
            json!([]),
        ),
    ]);
}

#[test]
fn the_history_replays_read_every_id_shape_to_their_exact_events() {
    // Spot: an older incarnation of an id (orderId 100, superseded by 101) replays nothing.
    let all_orders = json!([
        {"orderId": 100, "clientOrderId": OURS, "status": "CANCELED", "updateTime": 40},
        {"orderId": 101, "clientOrderId": OURS, "status": "FILLED", "updateTime": 41},
        {"orderId": 102, "clientOrderId": PREFIXED, "status": "CANCELED", "updateTime": 42},
        {"orderId": 103, "clientOrderId": HAND, "status": "PARTIALLY_FILLED", "updateTime": 43},
        {"orderId": 104, "clientOrderId": LONG, "status": "EXPIRED", "updateTime": 44},
    ]);
    // aster's spot `userTrades` rows are futures-shaped (`side`/`maker`).
    let user_trades = json!([
        {"id": 900, "orderId": 101, "price": "50000", "qty": "0.01", "commission": "0.05",
         "commissionAsset": "USDT", "time": 15, "side": "BUY", "maker": false},
        {"id": 901, "orderId": 103, "price": "50100", "qty": "0.02", "commission": "1.002",
         "commissionAsset": "USDT", "time": 15, "side": "SELL", "maker": true},
    ]);
    let spot_fill = fill(OURS, "BTCUSDT", 1, (0.01, 50_000.0, 0.05), "taker", "900");
    let hand_fill = fill("", "BTCUSDT", -1, (0.02, 50_100.0, 1.002), "maker", "901");

    let perp_orders = json!([
        {"orderId": 200, "clientOrderId": OURS, "status": "FILLED", "updateTime": 50},
        {"orderId": 201, "clientOrderId": "autoclose-1760000000000555", "status": "FILLED", "updateTime": 51},
        {"orderId": 202, "clientOrderId": OURS2, "status": "REJECTED", "updateTime": 52},
        {"orderId": 203, "clientOrderId": HAND, "status": "PARTIALLY_FILLED", "updateTime": 53},
    ]);
    let perp_trades = json!([
        {"id": 950, "orderId": 200, "side": "BUY", "maker": true, "qty": "0.01", "price": "50000",
         "commission": "0.01", "commissionAsset": "USDT", "positionSide": "BOTH", "time": 15},
        {"id": 951, "orderId": 201, "side": "SELL", "maker": false, "qty": "0.01", "price": "45000",
         "commission": "0.5", "commissionAsset": "USDT", "positionSide": "BOTH", "time": 15},
        {"id": 952, "orderId": 203, "side": "SELL", "maker": false, "qty": "0.02", "price": "50100",
         "commission": "1.002", "commissionAsset": "USDT", "positionSide": "BOTH", "time": 15},
    ]);
    let perp_fill = fill(OURS, "BTCUSDT.P", 1, (0.01, 50_000.0, 0.01), "maker", "950");
    let perp_hand_fill = fill(HAND, "BTCUSDT.P", -1, (0.02, 50_100.0, 1.002), "taker", "952");

    pin_all(vec![
        (
            "spot allOrders + userTrades",
            with_order_table(&table(), || {
                serde_json::to_value(map_aster_history(
                    &all_orders,
                    &user_trades,
                    Venue::Aster,
                    "BTCUSDT",
                    &table(),
                ))
            }),
            json!([
                tagged(spot_fill.clone()),
                {"type": "OrderFilled", "order_client_id": OURS, "fill": spot_fill, "timestamp": 15},
                {"type": "OrderCanceled", "order_client_id": PREFIXED, "timestamp": 42,
                 "cause": "closed_during_gap"},
                tagged(hand_fill.clone()),
                {"type": "OrderPartiallyFilled", "order_client_id": HAND, "fill": hand_fill, "timestamp": 15},
                {"type": "OrderExpired", "order_client_id": LONG, "timestamp": 44},
            ]),
        ),
        (
            "perp allOrders + userTrades",
            with_order_table(&table(), || {
                serde_json::to_value(map_aster_perp_history(
                    &perp_orders,
                    &perp_trades,
                    Venue::Aster,
                    "BTCUSDT.P",
                    &table(),
                ))
            }),
            json!([
                tagged(perp_fill.clone()),
                {"type": "OrderFilled", "order_client_id": OURS, "fill": perp_fill, "timestamp": 15},
                {"type": "PositionLiquidated", "venue": "aster", "symbol": "BTCUSDT.P", "position_side": "BOTH",
                 "qty": 0.01, "liquidation_price": 45_000.0, "fee": 0.5, "timestamp": 15, "trade_id": "951"},
                {"type": "OrderRejected", "order_client_id": OURS2, "timestamp": 52,
                 "error": {"id": 9_590_291_289_753_418_679_u64}},
                tagged(perp_hand_fill.clone()),
                {"type": "OrderPartiallyFilled", "order_client_id": HAND, "fill": perp_hand_fill,
                 "timestamp": 15},
            ]),
        ),
    ]);
}

#[test]
fn the_reconcile_parsers_read_every_id_shape_to_their_exact_reports() {
    let spot_body = json!([
        {"symbol": "BTCUSDT", "orderId": 5001, "clientOrderId": OURS, "price": "50000.00",
         "origQty": "0.01000000", "executedQty": "0.00000000", "cummulativeQuoteQty": "0.00000000",
         "status": "NEW", "type": "LIMIT", "side": "BUY", "stopPrice": "0.00000000", "time": 70, "updateTime": 71},
        {"symbol": "BTCUSDT", "orderId": 5002, "clientOrderId": PREFIXED, "price": "50000.00",
         "origQty": "0.01000000", "executedQty": "0.00500000", "cummulativeQuoteQty": "250.00000000",
         "status": "PARTIALLY_FILLED", "type": "LIMIT", "side": "SELL", "stopPrice": "0.00000000", "time": 70,
         "updateTime": 72},
        {"symbol": "BTCUSDT", "orderId": 5003, "clientOrderId": "", "price": "48000.00",
         "origQty": "0.03000000", "executedQty": "0.00000000", "cummulativeQuoteQty": "0.00000000",
         "status": "NEW", "type": "LIMIT", "side": "BUY", "stopPrice": "0.00000000", "time": 74, "updateTime": 74},
    ])
    .to_string();
    let perp_body = json!([
        {"symbol": "BTCUSDT", "orderId": 6001, "clientOrderId": LONG, "price": "50000", "avgPrice": "0",
         "origQty": "0.010", "executedQty": "0", "status": "NEW", "type": "LIMIT", "side": "BUY",
         "stopPrice": "0", "time": 80, "updateTime": 81},
        {"symbol": "BTCUSDT", "orderId": 6002, "clientOrderId": OURS2, "price": "0", "avgPrice": "0",
         "origQty": "0.020", "executedQty": "0", "status": "NEW", "type": "STOP_MARKET", "side": "SELL",
         "stopPrice": "45000", "time": 82, "updateTime": 83},
    ])
    .to_string();
    pin_all(vec![
        (
            "spot openOrders",
            in_table(|| {
                serde_json::to_value(
                    parse_spot_open_orders(&spot_body, &table()).expect("the body parses"),
                )
            }),
            json!([
                {"venue": "aster", "symbol": "BTCUSDT", "venue_order_id": "5001", "order_client_id": OURS,
                 "side": 1, "order_type": "limit", "qty": 0.01, "filled_qty": 0.0, "average_price": 0.0,
                 "status": "ACCEPTED", "timestamp": 71, "price": 50_000.0},
                {"venue": "aster", "symbol": "BTCUSDT", "venue_order_id": "5002", "order_client_id": PREFIXED,
                 "side": -1, "order_type": "limit", "qty": 0.01, "filled_qty": 0.005, "average_price": 50_000.0,
                 "status": "PARTIALLY_FILLED", "timestamp": 72, "price": 50_000.0},
                {"venue": "aster", "symbol": "BTCUSDT", "venue_order_id": "5003", "order_client_id": null,
                 "side": 1, "order_type": "limit", "qty": 0.03, "filled_qty": 0.0, "average_price": 0.0,
                 "status": "ACCEPTED", "timestamp": 74, "price": 48_000.0},
            ]),
        ),
        (
            "perp openOrders",
            in_table(|| {
                serde_json::to_value(
                    parse_perp_open_orders(&perp_body, &table()).expect("the body parses"),
                )
            }),
            json!([
                {"venue": "aster", "symbol": "BTCUSDT.P", "venue_order_id": "6001", "order_client_id": LONG,
                 "side": 1, "order_type": "limit", "qty": 0.01, "filled_qty": 0.0, "average_price": 0.0,
                 "status": "ACCEPTED", "timestamp": 81, "price": 50_000.0},
                {"venue": "aster", "symbol": "BTCUSDT.P", "venue_order_id": "6002", "order_client_id": OURS2,
                 "side": -1, "order_type": "stop", "qty": 0.02, "filled_qty": 0.0, "average_price": 0.0,
                 "status": "ACCEPTED", "timestamp": 83, "trigger_price": 45_000.0},
            ]),
        ),
    ]);
}
