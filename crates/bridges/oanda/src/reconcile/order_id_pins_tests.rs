//! **The order client id each reconcile parser reads, pinned before plan D's N5″-4 moves the id inside this bridge** (the
//! venue's text parsed in the decoder): the WHOLE report each row makes (`Debug`, one a line), for every way a row names
//! its order: `clientExtensions.id`, the top-level `clientOrderID` alone (an order row reads only the first, a fill row
//! both, that one first), an empty id, and none (a platform or hand-placed order). The translation leaves every pin here
//! as it is. The order client ids are ours in shape (a v1 id), `web-77` someone else's. A report carries its id's KEY in
//! the test table (`vike_order_sessions::test_support::table`), so each line prints the text that key renders back to: the pin
//! still reads the venue's text, byte for byte.

use vike_model::orders::client_id::OrderIdKey;

use super::*;

/// `got` is the pin `want`, or the test fails printing `got` whole between two marker lines.
fn pin(name: &str, got: &str, want: &str) {
    assert!(
        got == want,
        "{name}: the pinned bytes moved\n=== PIN {name} ===\n{got}=== END {name} ==="
    );
}

/// Each row's `Debug`, one a line, its order client id key (`take_id` takes it out) rendered back to its text.
fn lines<T: std::fmt::Debug + Clone>(
    rows: &[T],
    take_id: impl Fn(&mut T) -> Option<OrderIdKey>,
) -> String {
    let sessions = vike_order_sessions::test_support::table();
    rows.iter()
        .map(|row| {
            let mut row = row.clone();
            let id = take_id(&mut row).map(|key| sessions.render(key));
            let said = format!("order_client_id: {id:?}");
            format!("{row:?}\n").replacen("order_client_id: None", &said, 1)
        })
        .collect()
}

const ORDERS_SAID: &str = r#"OrderStatusReport { venue: "oanda", symbol: "EURUSD", venue_order_id: "6403", order_client_id: Some("5e55a0d12"), side: 1, order_type: Limit, qty: 500.0, filled_qty: 0.0, average_price: 0.0, status: Accepted, timestamp: 1478012400000, price: Some(1.09), trigger_price: None, trail: None, trail_percent: None }
OrderStatusReport { venue: "oanda", symbol: "EURUSD", venue_order_id: "6404", order_client_id: None, side: -1, order_type: Stop, qty: 100.0, filled_qty: 0.0, average_price: 0.0, status: Accepted, timestamp: 1478012401000, price: None, trigger_price: Some(1.075), trail: None, trail_percent: None }
OrderStatusReport { venue: "oanda", symbol: "EURUSD", venue_order_id: "6405", order_client_id: None, side: 1, order_type: TakeProfit, qty: 100.0, filled_qty: 0.0, average_price: 0.0, status: Accepted, timestamp: 1478012402000, price: None, trigger_price: Some(1.12), trail: None, trail_percent: None }
OrderStatusReport { venue: "oanda", symbol: "EURUSD", venue_order_id: "6406", order_client_id: None, side: -1, order_type: Limit, qty: 5.0, filled_qty: 0.0, average_price: 0.0, status: Accepted, timestamp: 1478012403000, price: Some(1.1), trigger_price: None, trail: None, trail_percent: None }
"#;

/// `GET /orders` rows → `OrderStatusReport`s (`parse_order_reports`): our id in `clientExtensions.id`, an empty one, a
/// row with none, and a row whose only id is a top-level `clientOrderID` (an order row does not read it).
#[test]
fn the_order_reports_name_their_order() {
    let body: Value = serde_json::from_str(
        r#"{"orders":[
            {"id":"6403","createTime":"1478012400.000000000","type":"LIMIT","instrument":"EUR_USD","units":"500",
             "price":"1.09000","state":"PENDING","clientExtensions":{"id":"5e55a0d12"}},
            {"id":"6404","createTime":"1478012401.000000000","type":"STOP","instrument":"EUR_USD","units":"-100",
             "price":"1.07500","state":"PENDING","clientExtensions":{"id":""}},
            {"id":"6405","createTime":"1478012402.000000000","type":"MARKET_IF_TOUCHED","instrument":"EUR_USD",
             "units":"100","price":"1.12000","state":"TRIGGERED"},
            {"id":"6406","createTime":"1478012403.000000000","type":"LIMIT","instrument":"EUR_USD","units":"-5",
             "price":"1.10000","state":"PENDING","clientOrderID":"5e55a0d15"},
            {"id":"6407","createTime":"1478012404.000000000","type":"LIMIT","instrument":"GBP_USD","units":"5",
             "price":"1.24120","state":"PENDING","clientExtensions":{"id":"web-77"}}
        ]}"#,
    )
    .expect("the body is JSON");
    let reports = parse_order_reports(
        &body,
        "EUR_USD",
        "EURUSD",
        &vike_order_sessions::test_support::table(),
    );
    pin("orders said", &lines(&reports, |r| r.order_client_id.take()), ORDERS_SAID);
}

const FILLS_SAID: &str = r#"FillReport { venue: "oanda", symbol: "EURUSD", trade_id: TradeId("6460"), venue_order_id: "6403", order_client_id: Some("5e55a0d12"), side: 1, last_qty: 500.0, last_price: 1.09, commission: 0.02, commission_asset: Some("USD"), liquidity_side: Unknown, timestamp: 1478012400000 }
FillReport { venue: "oanda", symbol: "EURUSD", trade_id: TradeId("6461"), venue_order_id: "6404", order_client_id: Some("5e55a0d13"), side: -1, last_qty: 100.0, last_price: 1.076, commission: 0.0, commission_asset: Some("USD"), liquidity_side: Unknown, timestamp: 1478012401000 }
FillReport { venue: "oanda", symbol: "EURUSD", trade_id: TradeId("6462"), venue_order_id: "6405", order_client_id: Some("5e55a0d14"), side: 1, last_qty: 100.0, last_price: 1.12, commission: 0.0, commission_asset: Some("USD"), liquidity_side: Unknown, timestamp: 1478012402000 }
FillReport { venue: "oanda", symbol: "EURUSD", trade_id: TradeId("6463"), venue_order_id: "6406", order_client_id: None, side: 1, last_qty: 7.0, last_price: 1.0901, commission: 0.0, commission_asset: Some("USD"), liquidity_side: Unknown, timestamp: 1478012403000 }
FillReport { venue: "oanda", symbol: "EURUSD", trade_id: TradeId("6464"), venue_order_id: "6398", order_client_id: None, side: -1, last_qty: 7.0, last_price: 1.0902, commission: 0.0, commission_asset: Some("USD"), liquidity_side: Unknown, timestamp: 1478012404000 }
"#;

/// A `sinceid` body's `ORDER_FILL` rows → `FillReport`s (`parse_fill_reports`): `clientExtensions.id`, `clientOrderID`
/// alone, both (the extension wins), empty ids, none; another instrument's row is not this pass's.
#[test]
fn the_fill_reports_name_their_order() {
    let body: Value = serde_json::from_str(
        r#"{"transactions":[
            {"id":"6460","type":"ORDER_FILL","orderID":"6403","time":"1478012400.000000000","instrument":"EUR_USD",
             "units":"500","price":"1.09000","commission":"0.0200","clientExtensions":{"id":"5e55a0d12"}},
            {"id":"6461","type":"ORDER_FILL","orderID":"6404","time":"1478012401.000000000","instrument":"EUR_USD",
             "units":"-100","price":"1.07600","clientOrderID":"5e55a0d13"},
            {"id":"6462","type":"ORDER_FILL","orderID":"6405","time":"1478012402.000000000","instrument":"EUR_USD",
             "units":"100","price":"1.12000","clientExtensions":{"id":"5e55a0d14"},"clientOrderID":"web-77"},
            {"id":"6463","type":"ORDER_FILL","orderID":"6406","time":"1478012403.000000000","instrument":"EUR_USD",
             "units":"7","price":"1.09010","clientExtensions":{"id":""},"clientOrderID":""},
            {"id":"6464","type":"ORDER_FILL","orderID":"6398","time":"1478012404.000000000","instrument":"EUR_USD",
             "units":"-7","price":"1.09020"},
            {"id":"6465","type":"ORDER_FILL","orderID":"6399","time":"1478012405.000000000","instrument":"GBP_USD",
             "units":"-5","price":"1.24120","clientOrderID":"5e55a0d16"},
            {"id":"6466","type":"ORDER_CANCEL","orderID":"6407","time":"1478012406.000000000","instrument":"EUR_USD",
             "reason":"CLIENT_REQUEST","clientOrderID":"5e55a0d17"}
        ],"lastTransactionID":"6466"}"#,
    )
    .expect("the body is JSON");
    let reports = parse_fill_reports(
        &body,
        "EUR_USD",
        "EURUSD",
        "USD",
        &vike_order_sessions::test_support::table(),
    );
    pin("fills said", &lines(&reports, |r| r.order_client_id.take()), FILLS_SAID);
}
