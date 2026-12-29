//! **Every decoder that reads an order id back, pinned to the exact event or report it yields** (plan D N5″-4,
//! the goldens taken BEFORE the order id became a key inside the bridge).
//!
//! One frame or body per id shape the venue echoes, under the account's link id `LINK`: OUR id broker-prefixed
//! (`x-LINK-0a1b2c3d17`, stripped to the bare id), our id too long for the prefix (sent and echoed bare), another
//! broker's prefix and an id of an order placed by hand (both foreign: kept as received), the spot cancel-replace's
//! throwaway cancel id (no event) and the venue's liquidation id. Each output is compared as the JSON the wire and the
//! journal carry (`serde_json::to_value`), so every field of every event is pinned, not only the id.
//!
//! The doors: the spot stream (`map_binance_private`), the perp stream (`map_binance_perp_stream`, `ORDER_TRADE_UPDATE`
//! and `ALGO_UPDATE`; `map_binance_perp_opts` for the opt-in `TRADE_LITE` early fill), the reconnect history replays
//! (`map_binance_history`, `map_binance_perp_history`, `map_algo_history`) and the reconcile open-order parsers
//! (`parse_spot_open_orders`, `parse_perp_open_orders`, `parse_perp_open_algo_orders`). The algo children map
//! (`parse_algo_children`) is pinned exactly by `crates/bridges/binance/src/execution/rest/algo_tests.rs`'s
//! `the_algo_history_maps_a_triggered_stops_child_order_to_its_order_client_id`.
//!
//! ⚠ These pins are what the id-as-key change must leave byte-identical: a change that needs one edited changed
//! what a decoder emits.

use serde_json::{Value, json};
use vike_binance::execution::event_mapper::perp::{map_binance_perp_opts, map_binance_perp_stream};
use vike_binance::execution::event_mapper::spot::map_binance_private;
use vike_binance::execution::rest::algo::{map_algo_history, parse_perp_open_algo_orders};
use vike_binance::execution::resync::{map_binance_history, map_binance_perp_history};
use vike_binance::reconcile::{parse_perp_open_orders, parse_spot_open_orders};
use vike_model::Venue;
use vike_model::orders::client_id::with_order_table;
use vike_order_sessions::test_support::table;

const LINK: Option<&str> = Some("LINK");
/// Our id, as the venue stored it (`x-<link>-<id>`) and as the decoders must hand it back (bare).
const OURS_WIRE: &str = "x-LINK-0a1b2c3d17";
const OURS2_WIRE: &str = "x-LINK-0a1b2c3d18";
const OURS3_WIRE: &str = "x-LINK-0a1b2c3d19";
/// Our id too long for the prefix (`binance_broker_order_client_id` sends it bare): echoed and read back bare.
const LONG: &str = "wxyzWS00A307k3x9q2m7d1p4CSTP9R99";
/// Another broker's id: not ours, kept as received.
const FOREIGN: &str = "x-OTHER-0a1b2c3d18";
/// An order placed in the venue's app: not ours, kept as received (a spot FILL of it carries no id).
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

fn spot(frame: Value) -> serde_json::Result<Value> {
    vike_model::orders::client_id::with_order_table(
        &vike_order_sessions::test_support::table(),
        || {
            serde_json::to_value(map_binance_private(
                &frame,
                Venue::Binance,
                "BTCUSDT",
                LINK,
                &vike_order_sessions::test_support::table(),
            ))
        },
    )
}

fn perp(frame: Value) -> serde_json::Result<Value> {
    vike_model::orders::client_id::with_order_table(
        &vike_order_sessions::test_support::table(),
        || {
            serde_json::to_value(map_binance_perp_stream(
                &frame,
                Venue::Binance,
                "BTCUSDT.P",
                false,
                LINK,
                &vike_order_sessions::test_support::table(),
            ))
        },
    )
}

#[test]
fn the_spot_stream_reads_every_id_shape_to_its_exact_event() {
    let fill = |id: &str,
                side: i32,
                qty: f64,
                price: f64,
                fee: f64,
                maker: &str,
                t: &str,
                ts: i64| {
        json!({"trade_id": t, "order_client_id": id, "venue": "binance", "symbol": "BTCUSDT", "side": side,
               "last_qty": qty, "last_price": price, "commission": fee, "commission_asset": "USDT",
               "liquidity_side": maker, "timestamp": ts, "mark_price": null, "position_side": "BOTH"})
    };
    let filled = fill("0a1b2c3d17", 1, 0.01, 50_000.0, 0.05, "maker", "777", 15);
    let hand_fill = fill("", -1, 0.02, 50_100.0, 1.002, "taker", "778", 16);
    pin_all(vec![
        (
            "NEW, ours",
            spot(
                json!({"e": "executionReport", "s": "BTCUSDT", "x": "NEW", "X": "NEW", "c": OURS_WIRE,
                        "T": 11, "i": 5001}),
            ),
            json!([{"type": "OrderAccepted", "order_client_id": "0a1b2c3d17", "venue_order_id": "5001",
                    "timestamp": 11}]),
        ),
        (
            "NEW, ours too long for the prefix",
            spot(json!({"e": "executionReport", "s": "BTCUSDT", "x": "NEW", "X": "NEW", "c": LONG,
                        "T": 11, "i": 5002})),
            json!([{"type": "OrderAccepted", "order_client_id": LONG, "venue_order_id": "5002", "timestamp": 11}]),
        ),
        (
            "NEW, another broker's",
            spot(
                json!({"e": "executionReport", "s": "BTCUSDT", "x": "NEW", "X": "NEW", "c": FOREIGN,
                        "T": 11, "i": 5003}),
            ),
            json!([{"type": "OrderAccepted", "order_client_id": FOREIGN, "venue_order_id": "5003",
                    "timestamp": 11}]),
        ),
        (
            "NEW in the subscription envelope",
            spot(
                json!({"subscriptionId": 0, "event": {"e": "executionReport", "s": "BTCUSDT", "x": "NEW",
                        "X": "NEW", "c": OURS2_WIRE, "T": 11, "i": 5004}}),
            ),
            json!([{"type": "OrderAccepted", "order_client_id": "0a1b2c3d18", "venue_order_id": "5004",
                    "timestamp": 11}]),
        ),
        (
            "CANCELED: the resting id is `C`, the cancel request's own `c` is ignored",
            spot(json!({"e": "executionReport", "s": "BTCUSDT", "x": "CANCELED", "X": "CANCELED",
                        "C": OURS_WIRE, "c": "web_cancel1", "r": "NONE", "T": 12, "i": 5001})),
            json!([{"type": "OrderCanceled", "order_client_id": "0a1b2c3d17", "timestamp": 12,
                    "cause": "venue"}]),
        ),
        (
            "CANCELED half of our cancel-replace (the `vkrp` throwaway in `c`): no event",
            spot(json!({"e": "executionReport", "s": "BTCUSDT", "x": "CANCELED", "X": "CANCELED",
                        "C": OURS_WIRE, "c": "vkrp1760000000000-1", "r": "NONE", "T": 12, "i": 5001})),
            json!([]),
        ),
        (
            "REJECTED at placement (`C` empty, `c` is the order's)",
            spot(
                json!({"e": "executionReport", "s": "BTCUSDT", "x": "REJECTED", "X": "REJECTED", "C": "",
                        "c": OURS2_WIRE, "r": "INSUFFICIENT_BALANCE", "T": 13, "i": 5005}),
            ),
            json!([{"type": "OrderRejected", "order_client_id": "0a1b2c3d18", "timestamp": 13,
                    "error": {"id": 12_023_209_258_547_266_725_u64, "params": [{"text": "INSUFFICIENT_BALANCE"}]}}]),
        ),
        (
            "EXPIRED by a cancel (`C` the resting id)",
            spot(json!({"e": "executionReport", "s": "BTCUSDT", "x": "EXPIRED", "X": "EXPIRED",
                        "C": OURS3_WIRE, "c": "web_cancel2", "r": "NONE", "T": 14, "i": 5006})),
            json!([{"type": "OrderExpired", "order_client_id": "0a1b2c3d19", "timestamp": 14}]),
        ),
        (
            "TRADE of ours, FILLED: the fill and its wrap both carry the bare id",
            spot(
                json!({"e": "executionReport", "s": "BTCUSDT", "x": "TRADE", "X": "FILLED", "c": OURS_WIRE,
                        "S": "BUY", "l": "0.01", "L": "50000", "n": "0.05", "N": "USDT", "t": 777, "m": true,
                        "T": 15, "i": 5001}),
            ),
            json!([{"type": "FillEvent", "trade_id": "777", "order_client_id": "0a1b2c3d17", "venue": "binance",
                    "symbol": "BTCUSDT", "side": 1, "last_qty": 0.01, "last_price": 50_000.0, "commission": 0.05,
                    "commission_asset": "USDT", "liquidity_side": "maker", "timestamp": 15, "mark_price": null,
                    "position_side": "BOTH"},
                   {"type": "OrderFilled", "order_client_id": "0a1b2c3d17", "fill": filled, "timestamp": 15}]),
        ),
        (
            "TRADE of a hand order: the fill carries no id, its wrap the venue's",
            spot(
                json!({"e": "executionReport", "s": "BTCUSDT", "x": "TRADE", "X": "PARTIALLY_FILLED",
                        "c": HAND, "S": "SELL", "l": "0.02", "L": "50100", "n": "1.002", "N": "USDT", "t": 778,
                        "m": false, "T": 16, "i": 5007}),
            ),
            json!([{"type": "FillEvent", "trade_id": "778", "order_client_id": "", "venue": "binance",
                    "symbol": "BTCUSDT", "side": -1, "last_qty": 0.02, "last_price": 50_100.0, "commission": 1.002,
                    "commission_asset": "USDT", "liquidity_side": "taker", "timestamp": 16, "mark_price": null,
                    "position_side": "BOTH"},
                   {"type": "OrderPartiallyFilled", "order_client_id": HAND, "fill": hand_fill, "timestamp": 16}]),
        ),
        (
            "NEW of x-LINK-… on an account with NO link id: foreign, kept as received",
            vike_model::orders::client_id::with_order_table(
                &vike_order_sessions::test_support::table(),
                || {
                    serde_json::to_value(map_binance_private(
                        &json!({"e": "executionReport", "s": "BTCUSDT", "x": "NEW", "X": "NEW", "c": OURS_WIRE,
                        "T": 11, "i": 5001}),
                        Venue::Binance,
                        "BTCUSDT",
                        None,
                        &vike_order_sessions::test_support::table(),
                    ))
                },
            ),
            json!([{"type": "OrderAccepted", "order_client_id": OURS_WIRE, "venue_order_id": "5001",
                    "timestamp": 11}]),
        ),
    ]);
}

#[test]
fn the_perp_stream_reads_every_id_shape_to_its_exact_event() {
    let otu = |o: Value| json!({"e": "ORDER_TRADE_UPDATE", "T": 21, "o": o});
    let algo = |o: Value| json!({"e": "ALGO_UPDATE", "T": 31, "o": o});
    let filled = json!({"trade_id": "888", "order_client_id": "0a1b2c3d17", "venue": "binance",
                        "symbol": "BTCUSDT.P", "side": -1, "last_qty": 0.01, "last_price": 50_000.0,
                        "commission": 0.02, "commission_asset": "USDT", "liquidity_side": "taker", "timestamp": 21,
                        "mark_price": null, "position_side": "BOTH"});
    let mut filled_event = filled.clone();
    filled_event["type"] = json!("FillEvent");
    pin_all(vec![
        (
            "ORDER_TRADE_UPDATE NEW, ours",
            perp(otu(json!({"s": "BTCUSDT", "c": OURS_WIRE, "x": "NEW", "X": "NEW", "i": 6001}))),
            json!([{"type": "OrderAccepted", "order_client_id": "0a1b2c3d17", "venue_order_id": "6001",
                    "timestamp": 21}]),
        ),
        (
            "ORDER_TRADE_UPDATE NEW, another broker's",
            perp(otu(json!({"s": "BTCUSDT", "c": FOREIGN, "x": "NEW", "X": "NEW", "i": 6002}))),
            json!([{"type": "OrderAccepted", "order_client_id": FOREIGN, "venue_order_id": "6002",
                    "timestamp": 21}]),
        ),
        (
            "ORDER_TRADE_UPDATE CANCELED, ours",
            perp(otu(
                json!({"s": "BTCUSDT", "c": OURS2_WIRE, "x": "CANCELED", "X": "CANCELED", "i": 6003}),
            )),
            json!([{"type": "OrderCanceled", "order_client_id": "0a1b2c3d18", "timestamp": 21,
                    "cause": "venue"}]),
        ),
        (
            "ORDER_TRADE_UPDATE EXPIRED, ours too long for the prefix",
            perp(otu(
                json!({"s": "BTCUSDT", "c": LONG, "x": "EXPIRED", "X": "EXPIRED", "i": 6004}),
            )),
            json!([{"type": "OrderExpired", "order_client_id": LONG, "timestamp": 21}]),
        ),
        (
            "ORDER_TRADE_UPDATE TRADE of ours, FILLED: the fill and its wrap carry the bare id",
            perp(otu(
                json!({"s": "BTCUSDT", "c": OURS_WIRE, "x": "TRADE", "X": "FILLED", "S": "SELL",
                            "l": "0.01", "L": "50000", "n": "0.02", "N": "USDT", "t": 888, "m": false,
                            "ps": "BOTH", "i": 6001}),
            )),
            json!([filled_event, {"type": "OrderFilled", "order_client_id": "0a1b2c3d17", "fill": filled,
                                  "timestamp": 21}]),
        ),
        (
            "ORDER_TRADE_UPDATE TRADE of the venue's liquidation order: PositionLiquidated only",
            perp(otu(
                json!({"s": "BTCUSDT", "c": "autoclose-1760000000000123", "x": "TRADE", "X": "FILLED",
                            "S": "SELL", "l": "0.01", "L": "45000", "n": "0.5", "N": "USDT", "t": 889,
                            "m": false, "ps": "BOTH", "i": 6005}),
            )),
            json!([{"type": "PositionLiquidated", "venue": "binance", "symbol": "BTCUSDT.P",
                    "position_side": "BOTH", "qty": 0.01, "liquidation_price": 45_000.0, "fee": 0.5,
                    "timestamp": 21, "trade_id": "889"}]),
        ),
        (
            "ALGO_UPDATE NEW, ours",
            perp(algo(json!({"caid": OURS3_WIRE, "aid": 7001, "X": "NEW"}))),
            json!([{"type": "OrderAccepted", "order_client_id": "0a1b2c3d19", "venue_order_id": "7001",
                    "timestamp": 31}]),
        ),
        (
            "ALGO_UPDATE TRIGGERED, ours",
            perp(algo(json!({"caid": OURS3_WIRE, "aid": 7001, "X": "TRIGGERED"}))),
            json!([{"type": "OrderTriggered", "order_client_id": "0a1b2c3d19", "timestamp": 31}]),
        ),
        (
            "ALGO_UPDATE CANCELED, ours too long for the prefix",
            perp(algo(json!({"caid": LONG, "aid": 7002, "X": "CANCELED"}))),
            json!([{"type": "OrderCanceled", "order_client_id": LONG, "timestamp": 31,
                    "cause": "venue"}]),
        ),
        (
            "ALGO_UPDATE REJECTED with the venue's words",
            perp(algo(
                json!({"caid": OURS3_WIRE, "aid": 7001, "X": "REJECTED", "rm": "Margin is insufficient."}),
            )),
            json!([{"type": "OrderCanceled", "order_client_id": "0a1b2c3d19",
                    "timestamp": 31, "cause": "refused",
                    "error": {"id": 12_023_209_258_547_266_725_u64, "params": [{"text": "Margin is insufficient."}]}}]),
        ),
        (
            "ALGO_UPDATE REJECTED without words",
            perp(algo(json!({"caid": OURS3_WIRE, "aid": 7001, "X": "REJECTED"}))),
            json!([{"type": "OrderCanceled", "order_client_id": "0a1b2c3d19",
                    "timestamp": 31, "cause": "refused",
                    "error": {"id": 17_325_109_470_444_323_811_u64}}]),
        ),
        (
            "ALGO_UPDATE EXPIRED, another broker's",
            perp(algo(json!({"caid": FOREIGN, "aid": 7003, "X": "EXPIRED"}))),
            json!([{"type": "OrderExpired", "order_client_id": FOREIGN, "timestamp": 31}]),
        ),
        (
            "ALGO_UPDATE FINISHED: no event (the child's own frames end the order)",
            perp(algo(json!({"caid": OURS3_WIRE, "aid": 7001, "X": "FINISHED"}))),
            json!([]),
        ),
        (
            "TRADE_LITE of ours with the early-fill hint ON: one bare fill, the bare id",
            vike_model::orders::client_id::with_order_table(
                &vike_order_sessions::test_support::table(),
                || {
                    serde_json::to_value(map_binance_perp_opts(
                        &json!({"e": "TRADE_LITE", "T": 41, "s": "BTCUSDT", "q": "0.01", "p": "0", "m": false,
                        "c": OURS_WIRE, "S": "BUY", "L": "50000", "l": "0.01", "t": 890, "i": 6001}),
                        Venue::Binance,
                        "BTCUSDT.P",
                        true,
                        LINK,
                        &vike_order_sessions::test_support::table(),
                    ))
                },
            ),
            json!([{"type": "FillEvent", "trade_id": "890", "order_client_id": "0a1b2c3d17", "venue": "binance",
                    "symbol": "BTCUSDT.P", "side": 1, "last_qty": 0.01, "last_price": 50_000.0,
                    "commission": 0.0, "liquidity_side": "taker", "timestamp": 41, "mark_price": null,
                    "position_side": "BOTH"}]),
        ),
    ]);
}

#[test]
fn the_history_replays_read_every_id_shape_to_their_exact_events() {
    // Spot: a cancel-replace's old incarnation (orderId 100, superseded by 101 under the SAME id) replays nothing.
    let all_orders = json!([
        {"orderId": 100, "clientOrderId": OURS_WIRE, "status": "CANCELED", "updateTime": 40},
        {"orderId": 101, "clientOrderId": OURS_WIRE, "status": "FILLED", "updateTime": 41},
        {"orderId": 102, "clientOrderId": FOREIGN, "status": "CANCELED", "updateTime": 42},
        {"orderId": 103, "clientOrderId": HAND, "status": "PARTIALLY_FILLED", "updateTime": 43},
        {"orderId": 104, "clientOrderId": LONG, "status": "EXPIRED", "updateTime": 44},
        {"orderId": 105, "clientOrderId": OURS3_WIRE, "status": "REJECTED", "updateTime": 45},
    ]);
    let my_trades = json!([
        {"id": 900, "orderId": 101, "price": "50000", "qty": "0.01", "commission": "0.05",
         "commissionAsset": "USDT", "time": 41, "isBuyer": true, "isMaker": false},
        {"id": 901, "orderId": 103, "price": "50100", "qty": "0.02", "commission": "1.002",
         "commissionAsset": "USDT", "time": 43, "isBuyer": false, "isMaker": true},
    ]);
    let spot_fill = json!({"trade_id": "900", "order_client_id": "0a1b2c3d17", "venue": "binance",
                           "symbol": "BTCUSDT", "side": 1, "last_qty": 0.01, "last_price": 50_000.0,
                           "commission": 0.05, "commission_asset": "USDT", "liquidity_side": "taker",
                           "timestamp": 41, "mark_price": null, "position_side": "BOTH"});
    let hand_fill = json!({"trade_id": "901", "order_client_id": "", "venue": "binance", "symbol": "BTCUSDT",
                           "side": -1, "last_qty": 0.02, "last_price": 50_100.0, "commission": 1.002,
                           "commission_asset": "USDT", "liquidity_side": "maker", "timestamp": 43,
                           "mark_price": null, "position_side": "BOTH"});
    let tagged = |mut v: Value| {
        v["type"] = json!("FillEvent");
        v
    };

    // Perp: the venue's liquidation replays as PositionLiquidated; a hand order's fill keeps the venue's id.
    let perp_orders = json!([
        {"orderId": 200, "clientOrderId": OURS_WIRE, "status": "FILLED", "updateTime": 50},
        {"orderId": 201, "clientOrderId": "autoclose-1760000000000555", "status": "FILLED", "updateTime": 51},
        {"orderId": 202, "clientOrderId": OURS2_WIRE, "status": "CANCELED", "updateTime": 52},
        {"orderId": 203, "clientOrderId": HAND, "status": "PARTIALLY_FILLED", "updateTime": 53},
    ]);
    let user_trades = json!([
        {"id": 950, "orderId": 200, "side": "BUY", "maker": true, "qty": "0.01", "price": "50000",
         "commission": "0.01", "commissionAsset": "USDT", "positionSide": "BOTH", "time": 50},
        {"id": 951, "orderId": 201, "side": "SELL", "maker": false, "qty": "0.01", "price": "45000",
         "commission": "0.5", "commissionAsset": "USDT", "positionSide": "BOTH", "time": 51},
        {"id": 952, "orderId": 203, "side": "SELL", "maker": false, "qty": "0.02", "price": "50100",
         "commission": "1.002", "commissionAsset": "USDT", "positionSide": "BOTH", "time": 53},
    ]);
    let perp_fill = json!({"trade_id": "950", "order_client_id": "0a1b2c3d17", "venue": "binance",
                           "symbol": "BTCUSDT.P", "side": 1, "last_qty": 0.01, "last_price": 50_000.0,
                           "commission": 0.01, "commission_asset": "USDT", "liquidity_side": "maker",
                           "timestamp": 50, "mark_price": null, "position_side": "BOTH"});
    let perp_hand_fill = json!({"trade_id": "952", "order_client_id": HAND, "venue": "binance",
                                "symbol": "BTCUSDT.P", "side": -1, "last_qty": 0.02, "last_price": 50_100.0,
                                "commission": 1.002, "commission_asset": "USDT", "liquidity_side": "taker",
                                "timestamp": 53, "mark_price": null, "position_side": "BOTH"});

    let algo_rows = json!([
        {"clientAlgoId": OURS_WIRE, "algoStatus": "CANCELED", "updateTime": 60},
        {"clientAlgoId": OURS2_WIRE, "algoStatus": "REJECTED", "updateTime": 61},
        {"clientAlgoId": LONG, "algoStatus": "EXPIRED", "updateTime": 62},
        {"clientAlgoId": OURS3_WIRE, "algoStatus": "NEW", "updateTime": 63},
        {"clientAlgoId": FOREIGN, "algoStatus": "CANCELED", "updateTime": 64},
    ]);

    pin_all(vec![
        (
            "spot allOrders + myTrades",
            vike_model::orders::client_id::with_order_table(
                &vike_order_sessions::test_support::table(),
                || {
                    serde_json::to_value(map_binance_history(
                        &all_orders,
                        &my_trades,
                        Venue::Binance,
                        "BTCUSDT",
                        LINK,
                        &vike_order_sessions::test_support::table(),
                    ))
                },
            ),
            json!([
                tagged(spot_fill.clone()),
                {"type": "OrderFilled", "order_client_id": "0a1b2c3d17", "fill": spot_fill, "timestamp": 41},
                {"type": "OrderCanceled", "order_client_id": FOREIGN, "timestamp": 42,
                 "cause": "closed_during_gap"},
                tagged(hand_fill.clone()),
                {"type": "OrderPartiallyFilled", "order_client_id": HAND, "fill": hand_fill, "timestamp": 43},
                {"type": "OrderExpired", "order_client_id": LONG, "timestamp": 44},
                {"type": "OrderRejected", "order_client_id": "0a1b2c3d19", "timestamp": 45,
                 "error": {"id": 9_590_291_289_753_418_679_u64}},
            ]),
        ),
        (
            "perp allOrders + userTrades",
            vike_model::orders::client_id::with_order_table(
                &vike_order_sessions::test_support::table(),
                || {
                    serde_json::to_value(map_binance_perp_history(
                        &perp_orders,
                        &user_trades,
                        Venue::Binance,
                        "BTCUSDT.P",
                        LINK,
                        &vike_order_sessions::test_support::table(),
                    ))
                },
            ),
            json!([
                tagged(perp_fill.clone()),
                {"type": "OrderFilled", "order_client_id": "0a1b2c3d17", "fill": perp_fill, "timestamp": 50},
                {"type": "PositionLiquidated", "venue": "binance", "symbol": "BTCUSDT.P", "position_side": "BOTH",
                 "qty": 0.01, "liquidation_price": 45_000.0, "fee": 0.5, "timestamp": 51, "trade_id": "951"},
                {"type": "OrderCanceled", "order_client_id": "0a1b2c3d18", "timestamp": 52,
                 "cause": "closed_during_gap"},
                tagged(perp_hand_fill.clone()),
                {"type": "OrderPartiallyFilled", "order_client_id": HAND, "fill": perp_hand_fill,
                 "timestamp": 53},
            ]),
        ),
        (
            "allAlgoOrders",
            vike_model::orders::client_id::with_order_table(
                &vike_order_sessions::test_support::table(),
                || {
                    serde_json::to_value(map_algo_history(
                        &algo_rows,
                        LINK,
                        &vike_order_sessions::test_support::table(),
                    ))
                },
            ),
            json!([
                {"type": "OrderCanceled", "order_client_id": "0a1b2c3d17", "timestamp": 60,
                 "cause": "closed_during_gap"},
                {"type": "OrderCanceled", "order_client_id": "0a1b2c3d18", "timestamp": 61,
                 "cause": "refused", "error": {"id": 1_188_755_331_287_120_240_u64}},
                {"type": "OrderExpired", "order_client_id": LONG, "timestamp": 62},
                {"type": "OrderCanceled", "order_client_id": FOREIGN, "timestamp": 64,
                 "cause": "closed_during_gap"},
            ]),
        ),
    ]);
}

#[test]
fn the_reconcile_parsers_read_every_id_shape_to_their_exact_reports() {
    let spot_body = json!([
        {"symbol": "BTCUSDT", "orderId": 5001, "clientOrderId": OURS_WIRE, "price": "50000.00",
         "origQty": "0.01000000", "executedQty": "0.00000000", "cummulativeQuoteQty": "0.00000000",
         "status": "NEW", "type": "LIMIT", "side": "BUY", "stopPrice": "0.00000000", "time": 70, "updateTime": 71},
        {"symbol": "BTCUSDT", "orderId": 5002, "clientOrderId": FOREIGN, "price": "50000.00",
         "origQty": "0.01000000", "executedQty": "0.00500000", "cummulativeQuoteQty": "250.00000000",
         "status": "PARTIALLY_FILLED", "type": "LIMIT", "side": "SELL", "stopPrice": "0.00000000", "time": 70,
         "updateTime": 72},
        {"symbol": "BTCUSDT", "orderId": 5003, "clientOrderId": LONG, "price": "49000.00",
         "origQty": "0.02000000", "executedQty": "0.00000000", "cummulativeQuoteQty": "0.00000000",
         "status": "NEW", "type": "LIMIT", "side": "BUY", "stopPrice": "0.00000000", "time": 73},
        {"symbol": "BTCUSDT", "orderId": 5004, "clientOrderId": "", "price": "48000.00",
         "origQty": "0.03000000", "executedQty": "0.00000000", "cummulativeQuoteQty": "0.00000000",
         "status": "NEW", "type": "LIMIT", "side": "BUY", "stopPrice": "0.00000000", "time": 74, "updateTime": 74},
    ])
    .to_string();
    let perp_body = json!([
        {"symbol": "BTCUSDT", "orderId": 6001, "clientOrderId": OURS2_WIRE, "price": "50000", "avgPrice": "0",
         "origQty": "0.010", "executedQty": "0", "status": "NEW", "type": "LIMIT", "side": "BUY",
         "stopPrice": "0", "time": 80, "updateTime": 81},
        {"symbol": "BTCUSDT", "orderId": 6002, "clientOrderId": HAND, "price": "51000", "avgPrice": "51000",
         "origQty": "0.020", "executedQty": "0.010", "status": "PARTIALLY_FILLED", "type": "LIMIT",
         "side": "SELL", "stopPrice": "0", "time": 82, "updateTime": 83},
    ])
    .to_string();
    let algo_body = json!([
        {"algoId": 7001, "clientAlgoId": OURS3_WIRE, "symbol": "BTCUSDT", "side": "BUY", "orderType": "STOP",
         "quantity": "0.010", "price": "48900", "triggerPrice": "49000", "algoStatus": "NEW", "updateTime": 90},
        {"algoId": 7002, "clientAlgoId": FOREIGN, "symbol": "BTCUSDT", "side": "SELL",
         "orderType": "STOP_MARKET", "quantity": "0.010", "price": "0", "triggerPrice": "45000",
         "algoStatus": "NEW", "updateTime": 91},
        {"algoId": 7003, "clientAlgoId": "", "symbol": "BTCUSDT", "side": "SELL",
         "orderType": "TAKE_PROFIT_MARKET", "quantity": "0.010", "price": "0", "triggerPrice": "60000",
         "algoStatus": "NEW", "updateTime": 92},
    ])
    .to_string();
    pin_all(vec![
        (
            "spot openOrders",
            in_table(|| {
                serde_json::to_value(
                    parse_spot_open_orders(&spot_body, LINK, &table()).expect("the body parses"),
                )
            }),
            json!([
                {"venue": "binance", "symbol": "BTCUSDT", "venue_order_id": "5001", "order_client_id": "0a1b2c3d17",
                 "side": 1, "order_type": "limit", "qty": 0.01, "filled_qty": 0.0, "average_price": 0.0,
                 "status": "ACCEPTED", "timestamp": 71, "price": 50_000.0},
                {"venue": "binance", "symbol": "BTCUSDT", "venue_order_id": "5002", "order_client_id": FOREIGN,
                 "side": -1, "order_type": "limit", "qty": 0.01, "filled_qty": 0.005, "average_price": 50_000.0,
                 "status": "PARTIALLY_FILLED", "timestamp": 72, "price": 50_000.0},
                {"venue": "binance", "symbol": "BTCUSDT", "venue_order_id": "5003", "order_client_id": LONG,
                 "side": 1, "order_type": "limit", "qty": 0.02, "filled_qty": 0.0, "average_price": 0.0,
                 "status": "ACCEPTED", "timestamp": 73, "price": 49_000.0},
                {"venue": "binance", "symbol": "BTCUSDT", "venue_order_id": "5004", "order_client_id": null,
                 "side": 1, "order_type": "limit", "qty": 0.03, "filled_qty": 0.0, "average_price": 0.0,
                 "status": "ACCEPTED", "timestamp": 74, "price": 48_000.0},
            ]),
        ),
        (
            "perp openOrders",
            in_table(|| {
                serde_json::to_value(
                    parse_perp_open_orders(&perp_body, LINK, &table()).expect("the body parses"),
                )
            }),
            json!([
                {"venue": "binance", "symbol": "BTCUSDT.P", "venue_order_id": "6001",
                 "order_client_id": "0a1b2c3d18", "side": 1, "order_type": "limit", "qty": 0.01, "filled_qty": 0.0,
                 "average_price": 0.0, "status": "ACCEPTED", "timestamp": 81, "price": 50_000.0},
                {"venue": "binance", "symbol": "BTCUSDT.P", "venue_order_id": "6002", "order_client_id": HAND,
                 "side": -1, "order_type": "limit", "qty": 0.02, "filled_qty": 0.01, "average_price": 51_000.0,
                 "status": "PARTIALLY_FILLED", "timestamp": 83, "price": 51_000.0},
            ]),
        ),
        (
            "perp openAlgoOrders",
            in_table(|| {
                serde_json::to_value(
                    parse_perp_open_algo_orders(&algo_body, Venue::Binance, LINK, &table())
                        .expect("the body parses"),
                )
            }),
            json!([
                {"venue": "binance", "symbol": "BTCUSDT.P", "venue_order_id": "7001",
                 "order_client_id": "0a1b2c3d19", "side": 1, "order_type": "stop_limit", "qty": 0.01,
                 "filled_qty": 0.0, "average_price": 0.0, "status": "ACCEPTED", "timestamp": 90,
                 "price": 48_900.0, "trigger_price": 49_000.0},
                {"venue": "binance", "symbol": "BTCUSDT.P", "venue_order_id": "7002", "order_client_id": FOREIGN,
                 "side": -1, "order_type": "stop", "qty": 0.01, "filled_qty": 0.0, "average_price": 0.0,
                 "status": "ACCEPTED", "timestamp": 91, "trigger_price": 45_000.0},
                {"venue": "binance", "symbol": "BTCUSDT.P", "venue_order_id": "7003", "order_client_id": null,
                 "side": -1, "order_type": "take_profit", "qty": 0.01, "filled_qty": 0.0, "average_price": 0.0,
                 "status": "ACCEPTED", "timestamp": 92, "trigger_price": 60_000.0},
            ]),
        ),
    ]);
}
