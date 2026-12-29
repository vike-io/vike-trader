//! **What the exec half sends and reads under an order's client id, pinned before plan D's N5″-4 moves the id inside this
//! bridge** (the key rendered to `clientExtensions.id` and `@{order_client_id}` in the request builders, the venue's text
//! parsed back in the decoders). Every request that names the order (the order POST of each kind this bridge builds, the
//! cancel PUT and its read-back, the replace PUT and its lost-reply read, the lookups of an ambiguous submit and of
//! `confirm`) is pinned as the request line and the body BYTES the venue receives, and every reply, lookup answer and
//! stream line that names an order as the WHOLE events made of it, in order (`Debug`, a stamp of the wall clock read as
//! `NOW`). The translation leaves every pin here as it is; a pin that moves is a venue that sees other bytes or an
//! answer that folds as something else.
//!
//! The order client ids are ours in shape (a v1 id: a session's eight hex digits and a sequence), one session's, so a
//! keyed driver finds each one a key of its own; `web-77` and the id-less line are an order placed outside this process.
//! The exec loop is the REAL one on the shared actor with this venue's hooks, driven through the `ExecutionClient`
//! doors, against the loopback venue of `execution_tests.rs`.

use std::net::SocketAddr;
use std::time::Duration;

use vike_execution::ExecutionClient;
use vike_order_sessions::test_support::{key, table};

use super::execution_tests::loopback::{Served, spawn_double};
use super::*;

const ACCOUNT_ID: &str = "acct-1";

/// The account summary every first submit reads its floor from (`ensure_watermark`).
const SUMMARY: &str = r#"{"lastTransactionID":"6400"}"#;

/// An order on the user name `EURUSD` (its wire name is `EUR_USD` on the tests' kept list), stamped 111.
fn order(order_client_id: &str, kind: &str, side: i32, qty: f64) -> OrderRequest {
    crate::test_support::kept_list_for_tests();
    OrderRequest {
        order_client_id: key(order_client_id),
        venue: VENUE,
        symbol: "EURUSD".into(),
        side,
        qty,
        order_type: OrderType::from_stored(kind),
        timestamp: 111,
        ..Default::default()
    }
}

fn config(addr: SocketAddr) -> OandaConfig {
    OandaConfig {
        api_token: vike_model::secret::Secret::new("tok".into()),
        account_id: ACCOUNT_ID.into(),
        rest_base: format!("http://{addr}"),
        stream_base: format!("http://{addr}"),
    }
}

/// One session of the REAL exec loop (`run_on` on the majors' grid of `EUR_USD`, a netting account) on the shared actor
/// with this venue's hooks, as `spawn_execution_client` mounts it, against a loopback venue answering `script` in order;
/// `calls` drives it through the `ExecutionClient` doors. What the venue was sent, and every event the lane carried.
fn session(
    script: Vec<(u16, &'static str)>,
    calls: impl FnOnce(&mut ExecutionClientActor),
) -> (Served, Vec<Event>) {
    crate::test_support::kept_list_for_tests();
    let (addr, venue) = spawn_double(script);
    let (events, mut lane) = vike_execution::event_channel(256);
    let symbols = submitted_symbols();
    let actor = ExecutionClientActor::spawn("oanda-order-id-pins", events.clone(), {
        let (config, symbols) = (config(addr), symbols.clone());
        move |rx| {
            let fence = Arc::new(SubmitFence::new(events.clone()));
            let grids = super::majors_lent();
            let hedging = AccountHedging::stated(false);
            let last_seen = Arc::new(AtomicU64::new(0));
            run_on(config, events, rx, last_seen, symbols, fence, grids, hedging);
        }
    });
    let mut client = with_symbol_hooks(actor, &symbols);
    calls(&mut client);
    client.detach();
    drop(client);
    let served = venue.join().expect("the loopback venue joins");
    let mut said = Vec::new();
    while let Ok(ingest) = lane.try_recv() {
        said.extend(ingest.venue_event().cloned());
    }
    (served, said)
}

/// What the venue was sent, one request a line, its body (when it has one) on the next.
fn sent(served: &Served) -> String {
    served
        .iter()
        .map(
            |(line, body)| {
                if body.is_empty() { format!("{line}\n") } else { format!("{line}\n  {body}\n") }
            },
        )
        .collect()
}

/// Every event, one a line: its `Debug` with its order's key written as the key's text in the test table (what the
/// pins were taken from, when the id was text), a stamp within a day of now (`modify_answer_time(None)`, a read-back
/// stamped when it is read) written `NOW`.
fn said(events: &[Event]) -> String {
    let table = table();
    events
        .iter()
        .map(|event| {
            let mut line = format!("{event:?}");
            if let Some(&k) = event.order_client_id() {
                line = line.replace(&format!("{k:?}"), &format!("{:?}", table.render(k)));
            }
            format!("{}\n", wall_clock_read_as_now(&line))
        })
        .collect()
}

fn wall_clock_read_as_now(line: &str) -> String {
    const FIELD: &str = "timestamp: ";
    let now = vike_model::now_ms();
    let (mut out, mut rest) = (String::new(), line);
    while let Some(at) = rest.find(FIELD) {
        let (head, tail) = rest.split_at(at + FIELD.len());
        out.push_str(head);
        let digits = tail.bytes().take_while(u8::is_ascii_digit).count();
        let (number, after) = tail.split_at(digits);
        match number.parse::<i64>() {
            Ok(ms) if (ms - now).abs() < 86_400_000 => out.push_str("NOW"),
            _ => out.push_str(number),
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

/// `got` is the pin `want`, or the test fails printing `got` whole between two marker lines.
fn pin(name: &str, got: &str, want: &str) {
    assert!(
        got == want,
        "{name}: the pinned bytes moved\n=== PIN {name} ===\n{got}=== END {name} ==="
    );
}

// --- the order POST of every kind this bridge builds ------------------------------------------------------------------

const SUBMIT_SENT: &str = r#"GET /v3/accounts/acct-1/summary HTTP/1.1
POST /v3/accounts/acct-1/orders HTTP/1.1
  {"order":{"clientExtensions":{"id":"5e55a0d11"},"instrument":"EUR_USD","timeInForce":"FOK","type":"MARKET","units":"-1000"}}
POST /v3/accounts/acct-1/orders HTTP/1.1
  {"order":{"clientExtensions":{"id":"5e55a0d12"},"gtdTime":"1700000000","instrument":"EUR_USD","price":"1.09000","timeInForce":"GTD","type":"LIMIT","units":"500"}}
POST /v3/accounts/acct-1/orders HTTP/1.1
  {"order":{"clientExtensions":{"id":"5e55a0d13"},"instrument":"EUR_USD","price":"1.07500","timeInForce":"GTC","type":"STOP","units":"100"}}
POST /v3/accounts/acct-1/orders HTTP/1.1
  {"order":{"clientExtensions":{"id":"5e55a0d14"},"instrument":"EUR_USD","price":"1.12000","timeInForce":"GTC","type":"MARKET_IF_TOUCHED","units":"-100"}}
POST /v3/accounts/acct-1/orders HTTP/1.1
  {"order":{"clientExtensions":{"id":"5e55a0d15"},"instrument":"EUR_USD","positionFill":"REDUCE_ONLY","price":"1.10000","timeInForce":"GTC","type":"LIMIT","units":"-500"}}
"#;
const SUBMIT_SAID: &str = r#"OrderSubmitted(OrderSubmitted { order_client_id: "5e55a0d11", timestamp: 111 })
OrderAccepted(OrderAccepted { order_client_id: "5e55a0d11", venue_order_id: Some("6401"), timestamp: 111 })
Fill(FillEvent { trade_id: TradeId("6402"), order_client_id: "5e55a0d11", venue: "oanda", symbol: "EURUSD", side: -1, last_qty: 1000.0, last_price: 1.09, commission: 0.04, commission_asset: None, liquidity_side: Unknown, timestamp: 1478012400000, mark_price: None, position_side: Both })
OrderFilled(OrderFilled { order_client_id: "5e55a0d11", fill: FillEvent { trade_id: TradeId("6402"), order_client_id: "5e55a0d11", venue: "oanda", symbol: "EURUSD", side: -1, last_qty: 1000.0, last_price: 1.09, commission: 0.04, commission_asset: None, liquidity_side: Unknown, timestamp: 1478012400000, mark_price: None, position_side: Both }, timestamp: 111 })
OrderSubmitted(OrderSubmitted { order_client_id: "5e55a0d12", timestamp: 111 })
OrderAccepted(OrderAccepted { order_client_id: "5e55a0d12", venue_order_id: Some("6403"), timestamp: 111 })
OrderSubmitted(OrderSubmitted { order_client_id: "5e55a0d13", timestamp: 111 })
OrderAccepted(OrderAccepted { order_client_id: "5e55a0d13", venue_order_id: Some("6404"), timestamp: 111 })
OrderSubmitted(OrderSubmitted { order_client_id: "5e55a0d14", timestamp: 111 })
OrderAccepted(OrderAccepted { order_client_id: "5e55a0d14", venue_order_id: Some("6405"), timestamp: 111 })
OrderSubmitted(OrderSubmitted { order_client_id: "5e55a0d15", timestamp: 111 })
OrderAccepted(OrderAccepted { order_client_id: "5e55a0d15", venue_order_id: Some("6406"), timestamp: 111 })
"#;

/// A market sell that fills in its own reply, a GTD limit, a stop, a market-if-touched take-profit and a reduce-only
/// limit: each POST's body names the order by `clientExtensions.id`, and each reply's events name it by the request's.
#[test]
fn the_order_post_of_every_built_kind() {
    let mut limit = order("5e55a0d12", "limit", 1, 500.0);
    limit.price = Some(1.09);
    limit.time_in_force = TimeInForce::Gtd;
    limit.gtd_expiry = Some(1_700_000_000_000);
    let mut stop = order("5e55a0d13", "stop", 1, 100.0);
    stop.trigger_price = Some(1.075);
    let mut touched = order("5e55a0d14", "take_profit", -1, 100.0);
    touched.trigger_price = Some(1.12);
    let mut reduce = order("5e55a0d15", "limit", -1, 500.0);
    reduce.price = Some(1.1);
    reduce.reduce_only = true;
    let (served, events) = session(
        vec![
            (200, SUMMARY),
            (
                201,
                r#"{"orderCreateTransaction":{"id":"6401","type":"MARKET_ORDER","time":"1478012400.000000000"},
                    "orderFillTransaction":{"id":"6402","type":"ORDER_FILL","orderID":"6401","time":"1478012400.000000000",
                        "instrument":"EUR_USD","units":"-1000","price":"1.09000","commission":"0.0400",
                        "clientOrderID":"5e55a0d11"},
                    "lastTransactionID":"6402"}"#,
            ),
            (
                201,
                r#"{"orderCreateTransaction":{"id":"6403","type":"LIMIT_ORDER"},"lastTransactionID":"6403"}"#,
            ),
            (
                201,
                r#"{"orderCreateTransaction":{"id":"6404","type":"STOP_ORDER"},"lastTransactionID":"6404"}"#,
            ),
            (
                201,
                r#"{"orderCreateTransaction":{"id":"6405","type":"MARKET_IF_TOUCHED_ORDER"},"lastTransactionID":"6405"}"#,
            ),
            (
                201,
                r#"{"orderCreateTransaction":{"id":"6406","type":"LIMIT_ORDER"},"lastTransactionID":"6406"}"#,
            ),
        ],
        |client| {
            client
                .submit(&order("5e55a0d11", "market", -1, 1000.0), &table())
                .expect("a key the table gave");
            for resting in [&limit, &stop, &touched, &reduce] {
                client.submit(resting, &table()).expect("a key the table gave");
            }
        },
    );
    pin("submit sent", &sent(&served), SUBMIT_SENT);
    pin("submit said", &said(&events), SUBMIT_SAID);
}

// --- a submit the venue refuses, and two whose POST's outcome is unknown ----------------------------------------------

const UNSURE_SENT: &str = r#"GET /v3/accounts/acct-1/summary HTTP/1.1
POST /v3/accounts/acct-1/orders HTTP/1.1
  {"order":{"clientExtensions":{"id":"5e55a0d16"},"instrument":"EUR_USD","price":"1.09000","timeInForce":"GTC","type":"LIMIT","units":"500"}}
POST /v3/accounts/acct-1/orders HTTP/1.1
  {"order":{"clientExtensions":{"id":"5e55a0d17"},"instrument":"EUR_USD","timeInForce":"FOK","type":"MARKET","units":"100"}}
GET /v3/accounts/acct-1/orders/@5e55a0d17 HTTP/1.1
GET /v3/accounts/acct-1/transactions/6412 HTTP/1.1
POST /v3/accounts/acct-1/orders HTTP/1.1
  {"order":{"clientExtensions":{"id":"5e55a0d18"},"instrument":"EUR_USD","timeInForce":"FOK","type":"MARKET","units":"100"}}
GET /v3/accounts/acct-1/orders/@5e55a0d18 HTTP/1.1
GET /v3/accounts/acct-1/transactions/sinceid?id=6400 HTTP/1.1
"#;
const UNSURE_SAID: &str = r#"OrderSubmitted(OrderSubmitted { order_client_id: "5e55a0d16", timestamp: 111 })
OrderRejected(OrderRejected { order_client_id: "5e55a0d16", timestamp: 111, cause: None, error: Some(ErrorCode { id: ErrorId(5807794974077487310), params: [Uint(400), Text("Insufficient margin")] }) })
OrderSubmitted(OrderSubmitted { order_client_id: "5e55a0d17", timestamp: 111 })
OrderAccepted(OrderAccepted { order_client_id: "5e55a0d17", venue_order_id: Some("6411"), timestamp: 111 })
Fill(FillEvent { trade_id: TradeId("6412"), order_client_id: "5e55a0d17", venue: "oanda", symbol: "EURUSD", side: 1, last_qty: 100.0, last_price: 1.091, commission: 0.004, commission_asset: None, liquidity_side: Unknown, timestamp: 1478012400000, mark_price: None, position_side: Both })
OrderFilled(OrderFilled { order_client_id: "5e55a0d17", fill: FillEvent { trade_id: TradeId("6412"), order_client_id: "5e55a0d17", venue: "oanda", symbol: "EURUSD", side: 1, last_qty: 100.0, last_price: 1.091, commission: 0.004, commission_asset: None, liquidity_side: Unknown, timestamp: 1478012400000, mark_price: None, position_side: Both }, timestamp: 111 })
OrderSubmitted(OrderSubmitted { order_client_id: "5e55a0d18", timestamp: 111 })
OrderAccepted(OrderAccepted { order_client_id: "5e55a0d18", venue_order_id: Some("6413"), timestamp: 111 })
OrderCanceled(OrderCanceled { order_client_id: "5e55a0d18", timestamp: 111, error: None, cause: Expired, filled_qty: None })
"#;

/// A POST OANDA refuses (400) is the order's reject; a POST answered 504 is read back by its client id: FILLED reads
/// its filling transaction, CANCELLED reads the order's own transactions since the floor, where only the transactions
/// of THIS client id count (`transaction_is_ours`: `web-77`'s fill is another order's).
#[test]
fn a_refused_submit_and_the_read_back_of_two_unknown_ones() {
    let mut refused = order("5e55a0d16", "limit", 1, 500.0);
    refused.price = Some(1.09);
    let (served, events) = session(
        vec![
            (200, SUMMARY),
            (
                400,
                r#"{"orderRejectTransaction":{"id":"6410","type":"LIMIT_ORDER_REJECT","rejectReason":"INSUFFICIENT_MARGIN",
                    "clientExtensions":{"id":"5e55a0d16"}},"errorCode":"INSUFFICIENT_MARGIN",
                    "errorMessage":"Insufficient margin"}"#,
            ),
            (504, "<html>"),
            (200, r#"{"order":{"id":"6411","state":"FILLED","fillingTransactionID":"6412"}}"#),
            (
                200,
                r#"{"transaction":{"id":"6412","type":"ORDER_FILL","orderID":"6411","time":"1478012400.000000000",
                    "instrument":"EUR_USD","units":"100","price":"1.09100","commission":"0.0040",
                    "clientOrderID":"5e55a0d17"}}"#,
            ),
            (504, "<html>"),
            (200, r#"{"order":{"id":"6413","state":"CANCELLED"}}"#),
            (
                200,
                r#"{"transactions":[
                    {"id":"6413","type":"MARKET_ORDER","time":"1478012400.000000000","instrument":"EUR_USD",
                     "units":"100","clientExtensions":{"id":"5e55a0d18"}},
                    {"id":"6414","type":"ORDER_FILL","orderID":"6399","time":"1478012400.000000000",
                     "instrument":"EUR_USD","units":"5","price":"1.09100","clientOrderID":"web-77"},
                    {"id":"6415","type":"ORDER_CANCEL","orderID":"6413","time":"1478012400.000000000",
                     "reason":"INSUFFICIENT_LIQUIDITY","clientOrderID":"5e55a0d18"}],
                   "lastTransactionID":"6415"}"#,
            ),
        ],
        |client| {
            client.submit(&refused, &table()).expect("a key the table gave");
            client
                .submit(&order("5e55a0d17", "market", 1, 100.0), &table())
                .expect("a key the table gave");
            client
                .submit(&order("5e55a0d18", "market", 1, 100.0), &table())
                .expect("a key the table gave");
        },
    );
    pin("unsure sent", &sent(&served), UNSURE_SENT);
    pin("unsure said", &said(&events), UNSURE_SAID);
}

// --- the cancel PUT -------------------------------------------------------------------------------------------------------

const CANCEL_SENT: &str = r#"PUT /v3/accounts/acct-1/orders/@5e55a0d12/cancel HTTP/1.1
PUT /v3/accounts/acct-1/orders/@5e55a0d13/cancel HTTP/1.1
GET /v3/accounts/acct-1/orders/@5e55a0d13 HTTP/1.1
PUT /v3/accounts/acct-1/orders/@5e55a0d14/cancel HTTP/1.1
PUT /v3/accounts/acct-1/orders/@5e55a0d15/cancel HTTP/1.1
"#;
const CANCEL_SAID: &str = r#"OrderCanceled(OrderCanceled { order_client_id: "5e55a0d12", timestamp: 0, error: None, cause: Acked, filled_qty: None })
OrderCancelRejected(OrderCancelRejected { order_client_id: "5e55a0d13", timestamp: 0, error: Some(ErrorCode { id: ErrorId(12103077752452995696), params: [Text("OANDA error 1: http 500, outcome unknown: boom")] }) })
OrderCanceled(OrderCanceled { order_client_id: "5e55a0d13", timestamp: NOW, error: None, cause: Venue, filled_qty: None })
OrderCancelRejected(OrderCancelRejected { order_client_id: "5e55a0d14", timestamp: 0, error: Some(ErrorCode { id: ErrorId(12023209258547266725), params: [Text("OANDA error 400: The Order cannot be cancelled")] }) })
OrderCancelRejected(OrderCancelRejected { order_client_id: "5e55a0d15", timestamp: 0, error: Some(ErrorCode { id: ErrorId(8397299337033959317), params: [Text("5e55a0d15")] }) })
"#;

/// `PUT /orders/@{order_client_id}/cancel`: taken, of unknown outcome (500, then read back by its client id: CANCELLED),
/// refused (400), and a 2xx that names no cancel transaction.
#[test]
fn the_cancel_put_and_its_read_back() {
    let (served, events) = session(
        vec![
            (
                200,
                r#"{"orderCancelTransaction":{"id":"6420","type":"ORDER_CANCEL","orderID":"6403","clientOrderID":"5e55a0d12",
                    "reason":"CLIENT_REQUEST","time":"1478012400.000000000"},"lastTransactionID":"6420"}"#,
            ),
            (500, r#"{"errorMessage":"boom"}"#),
            (200, r#"{"order":{"id":"6404","state":"CANCELLED"}}"#),
            (
                400,
                r#"{"orderCancelRejectTransaction":{"id":"6421","type":"ORDER_CANCEL_REJECT"},
                    "errorCode":"ORDER_DOESNT_EXIST","errorMessage":"The Order cannot be cancelled"}"#,
            ),
            (200, r#"{"lastTransactionID":"6422"}"#),
        ],
        |client| {
            for order_client_id in ["5e55a0d12", "5e55a0d13", "5e55a0d14", "5e55a0d15"] {
                client
                    .cancel(
                        key(order_client_id),
                        &table(),
                        vike_model::OrderCancelIntent::Unspecified,
                    )
                    .expect("a key the table gave");
            }
        },
    );
    pin("cancel sent", &sent(&served), CANCEL_SENT);
    pin("cancel said", &said(&events), CANCEL_SAID);
}

// --- the replace PUT (the native modify) ----------------------------------------------------------------------------------

const MODIFY_SENT: &str = r#"PUT /v3/accounts/acct-1/orders/@5e55a0d12 HTTP/1.1
  {"order":{"clientExtensions":{"id":"5e55a0d12"},"instrument":"EUR_USD","price":"1.09500","timeInForce":"GTC","type":"LIMIT","units":"500"}}
PUT /v3/accounts/acct-1/orders/@5e55a0d12 HTTP/1.1
  {"order":{"clientExtensions":{"id":"5e55a0d12"},"instrument":"EUR_USD","price":"1.09000","timeInForce":"GTC","type":"LIMIT","units":"750"}}
GET /v3/accounts/acct-1/orders/@5e55a0d12 HTTP/1.1
PUT /v3/accounts/acct-1/orders/@5e55a0d12 HTTP/1.1
  {"order":{"clientExtensions":{"id":"5e55a0d12"},"instrument":"EUR_USD","price":"1.10000","timeInForce":"GTC","type":"LIMIT","units":"500"}}
GET /v3/accounts/acct-1/orders/@5e55a0d12 HTTP/1.1
PUT /v3/accounts/acct-1/orders/@5e55a0d13 HTTP/1.1
  {"order":{"clientExtensions":{"id":"5e55a0d13"},"instrument":"EUR_USD","price":"1.07000","timeInForce":"GTC","type":"STOP","units":"100"}}
"#;
const MODIFY_SAID: &str = r#"OrderModified(OrderModified { order_client_id: "5e55a0d12", venue_order_id: Some("6431"), new_qty: Some(500.0), new_price: Some(1.095), new_trigger_price: None, timestamp: 1478012400500 })
OrderModified(OrderModified { order_client_id: "5e55a0d12", venue_order_id: Some("6432"), new_qty: Some(750.0), new_price: Some(1.09), new_trigger_price: None, timestamp: NOW })
OrderModifyRejected(OrderModifyRejected { order_client_id: "5e55a0d12", timestamp: NOW, denial: None, error: Some(ErrorCode { id: ErrorId(17988902045946202167), params: [Uint(504), Text("6-byte body not shown")] }) })
OrderModifyRejected(OrderModifyRejected { order_client_id: "5e55a0d13", timestamp: NOW, denial: None, error: Some(ErrorCode { id: ErrorId(12023209258547266725), params: [Text("OANDA error 400: The price specified contains more precision than is allowed")] }) })
"#;

/// `PUT /orders/@{order_client_id}` with the whole replacing order (the SAME `clientExtensions.id`): replaced; a reply
/// lost (504) and the order read back at other terms; a reply lost and read back at the old terms; refused (400).
#[test]
fn the_replace_put_and_its_lost_reply_read() {
    let mut limit = order("5e55a0d12", "limit", 1, 500.0);
    limit.price = Some(1.09);
    let mut stop = order("5e55a0d13", "stop", 1, 100.0);
    stop.trigger_price = Some(1.075);
    let (served, events) = session(
        vec![
            (
                201,
                r#"{"orderCancelTransaction":{"id":"6430","type":"ORDER_CANCEL","orderID":"6403","clientOrderID":"5e55a0d12",
                    "reason":"CLIENT_REQUEST_REPLACED","replacedByOrderID":"6431"},
                    "orderCreateTransaction":{"id":"6431","type":"LIMIT_ORDER","time":"1478012400.500000000",
                    "instrument":"EUR_USD","units":"500","price":"1.09500","replacesOrderID":"6403",
                    "clientExtensions":{"id":"5e55a0d12"}},
                    "lastTransactionID":"6431"}"#,
            ),
            (504, "<html>"),
            (200, r#"{"order":{"id":"6432","state":"PENDING","units":"750","price":"1.09000"}}"#),
            (504, "<html>"),
            (200, r#"{"order":{"id":"6403","state":"PENDING","units":"500","price":"1.09000"}}"#),
            (
                400,
                r#"{"errorCode":"PRICE_PRECISION_EXCEEDED",
                    "errorMessage":"The price specified contains more precision than is allowed"}"#,
            ),
        ],
        |client| {
            client.modify(&limit, &table(), None, Some(1.095)).expect("a key the table gave");
            client.modify(&limit, &table(), Some(750.0), None).expect("a key the table gave");
            client.modify(&limit, &table(), None, Some(1.1)).expect("a key the table gave");
            client.modify(&stop, &table(), None, Some(1.07)).expect("a key the table gave");
        },
    );
    pin("modify sent", &sent(&served), MODIFY_SENT);
    pin("modify said", &said(&events), MODIFY_SAID);
}

// --- the lookups by client id: `confirm`, and an ambiguous submit ruled absent --------------------------------------------

const CONFIRM_SENT: &str = r#"GET /v3/accounts/acct-1/orders/@5e55a0d17 HTTP/1.1
GET /v3/accounts/acct-1/transactions/6412 HTTP/1.1
GET /v3/accounts/acct-1/orders/@5e55a0d12 HTTP/1.1
GET /v3/accounts/acct-1/orders/@5e55a0d19 HTTP/1.1
"#;
const CONFIRM_SAID: &str = r#"OrderAccepted(OrderAccepted { order_client_id: "5e55a0d17", venue_order_id: Some("6411"), timestamp: 5 })
Fill(FillEvent { trade_id: TradeId("6412"), order_client_id: "5e55a0d17", venue: "oanda", symbol: "EURUSD", side: 1, last_qty: 100.0, last_price: 1.091, commission: 0.004, commission_asset: None, liquidity_side: Unknown, timestamp: 1478012400000, mark_price: None, position_side: Both })
OrderFilled(OrderFilled { order_client_id: "5e55a0d17", fill: FillEvent { trade_id: TradeId("6412"), order_client_id: "5e55a0d17", venue: "oanda", symbol: "EURUSD", side: 1, last_qty: 100.0, last_price: 1.091, commission: 0.004, commission_asset: None, liquidity_side: Unknown, timestamp: 1478012400000, mark_price: None, position_side: Both }, timestamp: 5 })
OrderAccepted(OrderAccepted { order_client_id: "5e55a0d12", venue_order_id: Some("6403"), timestamp: 5 })
"#;

/// What the confirm worker asks (`confirm_by_order_client_id`, the closure `spawn_execution_client` builds): a FILLED
/// order and its filling transaction, an order a replace cancelled (accepted alone), and OANDA's 404 (nothing).
#[test]
fn the_confirm_lookup() {
    let (addr, venue) = spawn_double(vec![
        (200, r#"{"order":{"id":"6411","state":"FILLED","fillingTransactionID":"6412"}}"#),
        (
            200,
            r#"{"transaction":{"id":"6412","type":"ORDER_FILL","orderID":"6411","time":"1478012400.000000000",
                "instrument":"EUR_USD","units":"100","price":"1.09100","commission":"0.0040",
                "clientExtensions":{"id":"5e55a0d17"}}}"#,
        ),
        (200, r#"{"order":{"id":"6403","state":"CANCELLED","replacedByOrderID":"6431"}}"#),
        (
            404,
            r#"{"errorCode":"NO_SUCH_ORDER","errorMessage":"The order ID specified does not exist"}"#,
        ),
    ]);
    crate::test_support::kept_list_for_tests();
    let (rest, config, symbols) =
        (OandaTransport::new("tok".into()), config(addr), submitted_symbols());
    symbols.record(key("5e55a0d17"), "EURUSD");
    let mut events = Vec::new();
    for order_client_id in ["5e55a0d17", "5e55a0d12", "5e55a0d19"] {
        events.extend(confirm_by_order_client_id(
            &rest,
            &config,
            &order_client_id.into(),
            key(order_client_id),
            5,
            &symbols,
        ));
    }
    pin("confirm sent", &sent(&venue.join().expect("the loopback venue joins")), CONFIRM_SENT);
    pin("confirm said", &said(&events), CONFIRM_SAID);
}

const ABSENT_SENT: &str = r#"GET /v3/accounts/acct-1/orders/@5e55a0d10 HTTP/1.1
GET /v3/accounts/acct-1/orders/@5e55a0d10 HTTP/1.1
GET /v3/accounts/acct-1/transactions/sinceid?id=6400 HTTP/1.1
"#;
const ABSENT_SAID: &str = r#"OrderRejected(OrderRejected { order_client_id: "5e55a0d10", timestamp: 5, cause: None, error: Some(ErrorCode { id: ErrorId(14921216123153743212), params: [] }) })
"#;

/// An ambiguous submit OANDA says does not exist on each attempt, with no transaction of its client id since the floor
/// (`web-77`'s and `5e55a0d1`'s are other orders'): the terminal "venue confirms absent".
#[test]
fn an_ambiguous_submit_ruled_absent() {
    const MISSING: &str =
        r#"{"errorCode":"NO_SUCH_ORDER","errorMessage":"The order ID specified does not exist"}"#;
    let (addr, venue) = spawn_double(vec![
        (404, MISSING),
        (404, MISSING),
        (
            200,
            r#"{"transactions":[
                {"id":"6441","type":"ORDER_FILL","orderID":"6399","time":"1478012400.000000000",
                 "instrument":"EUR_USD","units":"5","price":"1.09100","clientOrderID":"web-77"},
                {"id":"6442","type":"LIMIT_ORDER","time":"1478012400.000000000","instrument":"EUR_USD",
                 "units":"5","price":"1.09100","clientExtensions":{"id":"5e55a0d1"}}],
               "lastTransactionID":"6442"}"#,
        ),
    ]);
    let (rest, config) = (OandaTransport::new("tok".into()), config(addr));
    let events = resolve_submit(
        &rest,
        &config,
        6400,
        &[Duration::ZERO],
        RESOLVE_BUDGET,
        &"5e55a0d10".into(),
        key("5e55a0d10"),
        5,
        &submitted_symbols(),
    );
    pin("absent sent", &sent(&venue.join().expect("the loopback venue joins")), ABSENT_SENT);
    pin("absent said", &said(&events), ABSENT_SAID);
}

// --- the replies mapped under the request's client id -------------------------------------------------------------------

const REPLIES_SAID: &str = r#"OrderRejected(OrderRejected { order_client_id: "5e55a0d12", timestamp: 111, cause: None, error: Some(ErrorCode { id: ErrorId(12023209258547266725), params: [Text("MARKET_HALTED")] }) })
OrderAccepted(OrderAccepted { order_client_id: "5e55a0d12", venue_order_id: Some("6451"), timestamp: 111 })
OrderCanceled(OrderCanceled { order_client_id: "5e55a0d12", timestamp: 111, error: None, cause: MarketHalted, filled_qty: None })
OrderModified(OrderModified { order_client_id: "5e55a0d12", venue_order_id: Some("6453"), new_qty: Some(500.0), new_price: Some(1.095), new_trigger_price: None, timestamp: 1478012400500 })
Fill(FillEvent { trade_id: TradeId("6454"), order_client_id: "5e55a0d12", venue: "oanda", symbol: "EURUSD", side: 1, last_qty: 500.0, last_price: 1.095, commission: 0.02, commission_asset: None, liquidity_side: Unknown, timestamp: 1478012400000, mark_price: None, position_side: Both })
OrderFilled(OrderFilled { order_client_id: "5e55a0d12", fill: FillEvent { trade_id: TradeId("6454"), order_client_id: "5e55a0d12", venue: "oanda", symbol: "EURUSD", side: 1, last_qty: 500.0, last_price: 1.095, commission: 0.02, commission_asset: None, liquidity_side: Unknown, timestamp: 1478012400000, mark_price: None, position_side: Both }, timestamp: 111 })
OrderModified(OrderModified { order_client_id: "5e55a0d12", venue_order_id: Some("6455"), new_qty: Some(500.0), new_price: Some(1.095), new_trigger_price: None, timestamp: 1478012400500 })
OrderCanceled(OrderCanceled { order_client_id: "5e55a0d12", timestamp: 111, error: None, cause: Expired, filled_qty: None })
OrderModifyRejected(OrderModifyRejected { order_client_id: "5e55a0d12", timestamp: NOW, denial: None, error: Some(ErrorCode { id: ErrorId(14520696613612540105), params: [Text("5e55a0d12")] }) })
"#;

/// The order-POST reply's other shapes (a 2xx that refuses, a market order taken and cancelled at once) and the replace
/// reply's (an immediate fill, a replacement cancelled at once, a 2xx that created nothing).
#[test]
fn the_replies_mapped_under_the_requests_client_id() {
    crate::test_support::kept_list_for_tests();
    let symbols = submitted_symbols();
    symbols.record(key("5e55a0d12"), "EURUSD");
    let id = key("5e55a0d12");
    let json =
        |text: &str| serde_json::from_str::<serde_json::Value>(text).expect("a reply is JSON");
    let mut events = map_order_response(
        id,
        111,
        &json(
            r#"{"orderRejectTransaction":{"id":"6450","type":"MARKET_ORDER_REJECT","rejectReason":"MARKET_HALTED"}}"#,
        ),
        &symbols,
    );
    events.extend(map_order_response(
        id,
        111,
        &json(
            r#"{"orderCreateTransaction":{"id":"6451","type":"MARKET_ORDER"},
                "orderCancelTransaction":{"id":"6452","type":"ORDER_CANCEL","orderID":"6451","reason":"MARKET_HALTED"}}"#,
        ),
        &symbols,
    ));
    events.extend(map_replace_response(
        id,
        &table(),
        111,
        &json(
            r#"{"orderCreateTransaction":{"id":"6453","type":"LIMIT_ORDER","time":"1478012400.500000000",
                "units":"500","price":"1.09500"},
                "orderFillTransaction":{"id":"6454","type":"ORDER_FILL","orderID":"6453","time":"1478012400.000000000",
                "instrument":"EUR_USD","units":"500","price":"1.09500","commission":"0.0200"}}"#,
        ),
        &symbols,
    ));
    events.extend(map_replace_response(
        id,
        &table(),
        111,
        &json(
            r#"{"orderCreateTransaction":{"id":"6455","type":"LIMIT_ORDER","time":"1478012400.500000000",
                "units":"500","price":"1.09500"},
                "replacingOrderCancelTransaction":{"id":"6456","reason":"TIME_IN_FORCE_EXPIRED"}}"#,
        ),
        &symbols,
    ));
    events.extend(map_replace_response(
        id,
        &table(),
        111,
        &json(r#"{"lastTransactionID":"6457"}"#),
        &symbols,
    ));
    pin("replies said", &said(&events), REPLIES_SAID);
}

// --- the transactions stream and its `sinceid` backfill ------------------------------------------------------------------

/// Transaction lines naming an order every way the venue does: `clientExtensions.id`, the top-level `clientOrderID`
/// alone, an order of someone else's (`web-77`), and none (a trade placed by hand); a replace's cancel half; an echo.
const LINES: &str = r#"[
    {"id":"6460","type":"ORDER_FILL","orderID":"6403","time":"1478012400.000000000","instrument":"EUR_USD",
     "units":"500","price":"1.09000","commission":"0.0200","clientExtensions":{"id":"5e55a0d12"}},
    {"id":"6461","type":"ORDER_FILL","orderID":"6404","time":"1478012401.000000000","instrument":"EUR_USD",
     "units":"100","price":"1.07600","clientOrderID":"5e55a0d13"},
    {"id":"6462","type":"ORDER_FILL","orderID":"6399","time":"1478012402.000000000","instrument":"GBP_USD",
     "units":"-5","price":"1.24120","clientOrderID":"web-77"},
    {"id":"6463","type":"ORDER_FILL","orderID":"6398","time":"1478012403.000000000","instrument":"EUR_USD",
     "units":"7","price":"1.09010"},
    {"id":"6464","type":"ORDER_CANCEL","orderID":"6405","time":"1478012404.000000000","reason":"CLIENT_REQUEST",
     "clientExtensions":{"id":"5e55a0d14"}},
    {"id":"6465","type":"ORDER_CANCEL","orderID":"6406","time":"1478012405.000000000","reason":"TIME_IN_FORCE_EXPIRED",
     "clientOrderID":"5e55a0d15"},
    {"id":"6466","type":"ORDER_CANCEL","orderID":"6397","time":"1478012406.000000000","reason":"CLIENT_REQUEST"},
    {"id":"6467","type":"ORDER_CANCEL","orderID":"6403","time":"1478012407.000000000","reason":"CLIENT_REQUEST_REPLACED",
     "replacedByOrderID":"6468","clientOrderID":"5e55a0d12"},
    {"id":"6468","type":"LIMIT_ORDER","time":"1478012407.000000000","instrument":"EUR_USD","units":"500",
     "price":"1.09500","replacesOrderID":"6403","clientExtensions":{"id":"5e55a0d12"}}
]"#;

/// The submitted-symbol table of the stream pins: `5e55a0d13` was submitted under a name its instrument does not spell,
/// so its fill's symbol shows the table answered for its client id.
fn stream_symbols() -> Arc<OrderClientIdSymbols> {
    crate::test_support::kept_list_for_tests();
    let symbols = submitted_symbols();
    symbols.record(key("5e55a0d12"), "EURUSD");
    symbols.record(key("5e55a0d13"), "XAUUSD");
    symbols
}

const STREAM_SAID: &str = r#"Fill(FillEvent { trade_id: TradeId("6460"), order_client_id: "5e55a0d12", venue: "oanda", symbol: "EURUSD", side: 1, last_qty: 500.0, last_price: 1.09, commission: 0.02, commission_asset: None, liquidity_side: Unknown, timestamp: 1478012400000, mark_price: None, position_side: Both })
OrderFilled(OrderFilled { order_client_id: "5e55a0d12", fill: FillEvent { trade_id: TradeId("6460"), order_client_id: "5e55a0d12", venue: "oanda", symbol: "EURUSD", side: 1, last_qty: 500.0, last_price: 1.09, commission: 0.02, commission_asset: None, liquidity_side: Unknown, timestamp: 1478012400000, mark_price: None, position_side: Both }, timestamp: 1478012400000 })
Fill(FillEvent { trade_id: TradeId("6461"), order_client_id: "5e55a0d13", venue: "oanda", symbol: "XAUUSD", side: 1, last_qty: 100.0, last_price: 1.076, commission: 0.0, commission_asset: None, liquidity_side: Unknown, timestamp: 1478012401000, mark_price: None, position_side: Both })
OrderFilled(OrderFilled { order_client_id: "5e55a0d13", fill: FillEvent { trade_id: TradeId("6461"), order_client_id: "5e55a0d13", venue: "oanda", symbol: "XAUUSD", side: 1, last_qty: 100.0, last_price: 1.076, commission: 0.0, commission_asset: None, liquidity_side: Unknown, timestamp: 1478012401000, mark_price: None, position_side: Both }, timestamp: 1478012401000 })
Fill(FillEvent { trade_id: TradeId("6462"), order_client_id: "web-77", venue: "oanda", symbol: "GBPUSD", side: -1, last_qty: 5.0, last_price: 1.2412, commission: 0.0, commission_asset: None, liquidity_side: Unknown, timestamp: 1478012402000, mark_price: None, position_side: Both })
OrderFilled(OrderFilled { order_client_id: "web-77", fill: FillEvent { trade_id: TradeId("6462"), order_client_id: "web-77", venue: "oanda", symbol: "GBPUSD", side: -1, last_qty: 5.0, last_price: 1.2412, commission: 0.0, commission_asset: None, liquidity_side: Unknown, timestamp: 1478012402000, mark_price: None, position_side: Both }, timestamp: 1478012402000 })
Fill(FillEvent { trade_id: TradeId("6463"), order_client_id: "", venue: "oanda", symbol: "EURUSD", side: 1, last_qty: 7.0, last_price: 1.0901, commission: 0.0, commission_asset: None, liquidity_side: Unknown, timestamp: 1478012403000, mark_price: None, position_side: Both })
OrderFilled(OrderFilled { order_client_id: "", fill: FillEvent { trade_id: TradeId("6463"), order_client_id: "", venue: "oanda", symbol: "EURUSD", side: 1, last_qty: 7.0, last_price: 1.0901, commission: 0.0, commission_asset: None, liquidity_side: Unknown, timestamp: 1478012403000, mark_price: None, position_side: Both }, timestamp: 1478012403000 })
OrderCanceled(OrderCanceled { order_client_id: "5e55a0d14", timestamp: 1478012404000, error: None, cause: User, filled_qty: None })
OrderCanceled(OrderCanceled { order_client_id: "5e55a0d15", timestamp: 1478012405000, error: None, cause: Expired, filled_qty: None })
OrderCanceled(OrderCanceled { order_client_id: "", timestamp: 1478012406000, error: None, cause: User, filled_qty: None })
"#;

/// Each line through the live decode, `decode_transaction_events`.
#[test]
fn the_transactions_stream_lines() {
    let symbols = stream_symbols();
    let lines: Vec<serde_json::Value> = serde_json::from_str(LINES).expect("the lines are JSON");
    let sessions = table();
    let events: Vec<Event> = lines
        .iter()
        .flat_map(|line| user_data::decode_transaction_events(line, &symbols, &sessions))
        .collect();
    pin("stream said", &said(&events), STREAM_SAID);
}

/// The same lines as a reopen's `sinceid` backfill (`map_transactions_since`): the same events.
#[test]
fn the_sinceid_backfill_decodes_as_the_stream_does() {
    let symbols = stream_symbols();
    let body: serde_json::Value =
        serde_json::from_str(&format!(r#"{{"transactions":{LINES},"lastTransactionID":"6468"}}"#))
            .expect("the backfill is JSON");
    let events = resync::map_transactions_since(&body, &symbols, &table());
    pin("backfill said", &said(&events), STREAM_SAID);
}
