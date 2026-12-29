//! **The order-id goldens** (plan D N5″-4, phase 1): every request this bridge builds that names an order by
//! its `orderLinkId`, and every decoder that reads one back, pinned to the exact bytes and events of today.
//! Turning the bridge to order keys (phase 2: render the key in the same request builder, parse the text in
//! the same decoder) must leave every transcript here byte-identical, unedited: the venue sees the same
//! bytes and every answer parses to the same event.
//!
//! A transcript line is one of:
//! - `-> <METHOD><~?> <path> <query><body>`: one signed request, as the signer's own bytes (the GET query, the
//!   POST body: `BybitV5Signer::prepare`); `~` marks the short-timeout `signed_requery`;
//! - `<- <json>`: one event a door or a decoder yielded, or one reconcile report;
//! - `= <debug>`: a door's own answer (a cancel's ack or error).
//!
//! The decoders read the venue's captured frames and answers (`tests/fixtures/captured/`,
//! `tests/fixtures/classes/`) and hand-written rows for the shapes no capture holds (every status word, an
//! empty or absent `orderLinkId`).

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use vike_bridge_core::confirm::ConfirmByOrderClientId;
use vike_bridge_core::per_symbol::{ClientFactory, OrderClientIdSymbols};
use vike_bridge_core::rest::VenueRest;
use vike_bridge_core::signer::SignerJson;
use vike_bridge_core::transport::json::RestTransportJson;
use vike_bridge_core::transport::{E_TIMEOUT_AMBIGUOUS, VenueApiError};
use vike_bybit::execution::event_mapper::{map_bybit_perp, map_bybit_private};
use vike_bybit::execution::rest::VenueRestBybit;
use vike_bybit::execution::rest::per_symbol::VenueRestPerSymbolBybit;
use vike_bybit::execution::resync::map_bybit_history;
use vike_bybit::execution::user_data::{REPORTED_TERMINALS_KEPT, perp_frame_decoder};
use vike_bybit::history::Category;
use vike_bybit::reconcile::{parse_fills, parse_orders};
use vike_bybit::signer::BybitV5Signer;
use vike_execution::RestoredOrder;
use vike_model::events::Event;
use vike_model::orders::client_id::with_order_table;
use vike_model::{OrderRequest, OrderType, SymbolProperties, Venue};
use vike_order_sessions::test_support::{key, table};
use vike_secrets::credentials::Credentials;

/// Every order's own time, so each event a door builds from the order is fixed.
const TS: i64 = 1_700_000_000_000;
/// The venue's `time` on every scripted answer.
const VENUE_TIME: i64 = 1_700_000_000_500;

/// The requests one scenario signed, the events it yielded and the answers scripted for its requests (FIFO; an
/// unscripted request is answered [`accepted`]).
#[derive(Clone, Default)]
struct Tape {
    lines: Arc<Mutex<Vec<String>>>,
    replies: Arc<Mutex<VecDeque<Result<Value, VenueApiError>>>>,
}

impl Tape {
    fn say(&self, line: String) {
        self.lines.lock().unwrap().push(line);
    }

    fn answer(&self, reply: Result<Value, VenueApiError>) {
        self.replies.lock().unwrap().push_back(reply);
    }

    /// Each event as its JSON, its order key said as its text in the process's test table (the one every client and
    /// decoder here is handed).
    fn events(&self, events: &[Event]) {
        with_order_table(&table(), || {
            for event in events {
                self.say(format!("<- {}", serde_json::to_string(event).unwrap()));
            }
        });
    }

    /// Each report's order key is written as its text, rendered by the process's test table the parsers read into.
    fn reports<T: serde::Serialize>(&self, reports: &[T]) {
        for report in reports {
            let json = vike_model::orders::client_id::with_order_table(
                &vike_order_sessions::test_support::table(),
                || serde_json::to_string(report).unwrap(),
            );
            self.say(format!("<- {json}"));
        }
    }

    fn request(
        &self,
        requery: &str,
        path: &str,
        method: &str,
        params: &[(&str, Value)],
        signer: &dyn SignerJson,
    ) -> Result<Value, VenueApiError> {
        let prepared = signer.prepare(params, method, path);
        let body = String::from_utf8(prepared.body.unwrap_or_default()).unwrap();
        self.say(format!("-> {method}{requery} {path} {}{body}", prepared.query));
        self.replies.lock().unwrap().pop_front().unwrap_or_else(|| Ok(accepted()))
    }

    fn transcript(&self) -> String {
        self.lines.lock().unwrap().join("\n")
    }
}

/// The venue's answer to a create, a cancel, an amend: accepted, its order `v-1`, and an empty `list` for a status read.
fn accepted() -> Value {
    json!({"retCode": 0, "retMsg": "OK", "result": {"orderId": "v-1", "list": []}, "retExtInfo": {}, "time": VENUE_TIME})
}

/// The venue's refusal `code` with `message`.
fn refused(code: i64, message: &str) -> Value {
    json!({"retCode": code, "retMsg": message, "result": {}, "retExtInfo": {}, "time": VENUE_TIME})
}

/// A status read's answer listing `rows`.
fn listing(rows: Value) -> Value {
    json!({"retCode": 0, "retMsg": "OK", "result": {"list": rows}, "retExtInfo": {}, "time": VENUE_TIME})
}

struct Wire(Tape);

impl RestTransportJson for Wire {
    fn signed(
        &self,
        _base: &str,
        path: &str,
        method: &str,
        params: &[(&str, Value)],
        signer: &dyn SignerJson,
    ) -> Result<Value, VenueApiError> {
        self.0.request("", path, method, params, signer)
    }

    fn signed_requery(
        &self,
        _base: &str,
        path: &str,
        method: &str,
        params: &[(&str, Value)],
        signer: &dyn SignerJson,
    ) -> Result<Value, VenueApiError> {
        self.0.request("~", path, method, params, signer)
    }
}

fn client(tape: &Tape, symbol: &str, category: Category) -> VenueRestBybit<Wire> {
    VenueRestBybit {
        sessions: table(),
        signer: BybitV5Signer::new(&Credentials::for_test("k", "s", None), || 0),
        transport: Wire(tape.clone()),
        base_url: "https://unused.invalid".to_string(),
        mainnet: false,
        symbol: symbol.to_string(),
        properties: SymbolProperties { tick_size: 0.1, step_size: 0.001, ..Default::default() },
        leverage: 2.0,
        category,
    }
}

fn order(
    id: &str,
    symbol: &str,
    order_type: OrderType,
    side: i32,
    price: Option<f64>,
    trigger_price: Option<f64>,
) -> OrderRequest {
    OrderRequest {
        order_client_id: key(id),
        venue: Venue::Bybit,
        symbol: symbol.into(),
        side,
        qty: 0.0123,
        order_type,
        price,
        trigger_price,
        timestamp: TS,
        ..Default::default()
    }
}

/// `actual` is the golden `expected` (written between a leading and a trailing newline, which are not the
/// transcript's), or the test fails printing today's transcript whole, between markers.
fn golden(name: &str, actual: &str, expected: &str) {
    let expected = expected.strip_prefix('\n').and_then(|e| e.strip_suffix('\n')).unwrap();
    assert!(
        actual == expected,
        "golden `{name}` moved; today's transcript:\n<<<GOLDEN {name}\n{actual}\nGOLDEN>>>"
    );
}

// ---------------------------------------------------------------------------------------------------------
// Render: every request that names an order.
// ---------------------------------------------------------------------------------------------------------

const SUBMIT: &str = r#"
-> POST /v5/order/create {"category":"linear","symbol":"BTCUSDT","side":"Buy","orderType":"Limit","qty":"0.012","orderLinkId":"c-lim","positionIdx":0,"reduceOnly":false,"timeInForce":"GTC","price":"50000.1"}
<- {"type":"OrderSubmitted","order_client_id":"c-lim","timestamp":1700000000000}
<- {"type":"OrderAccepted","order_client_id":"c-lim","venue_order_id":"v-1","timestamp":1700000000000}
-> POST /v5/order/create {"category":"linear","symbol":"BTCUSDT","side":"Sell","orderType":"Limit","qty":"0.012","orderLinkId":"c-stl","positionIdx":0,"reduceOnly":true,"timeInForce":"GTC","price":"47990.2","triggerPrice":"48000.0","triggerDirection":2,"triggerBy":"LastPrice"}
<- {"type":"OrderSubmitted","order_client_id":"c-stl","timestamp":1700000000000}
<- {"type":"OrderAccepted","order_client_id":"c-stl","venue_order_id":"v-1","timestamp":1700000000000}
-> POST /v5/order/create {"category":"spot","symbol":"BTCUSDT","side":"Buy","orderType":"Market","qty":"0.012","orderLinkId":"c-spt","marketUnit":"baseCoin"}
<- {"type":"OrderSubmitted","order_client_id":"c-spt","timestamp":1700000000000}
<- {"type":"OrderAccepted","order_client_id":"c-spt","venue_order_id":"v-1","timestamp":1700000000000}
"#;

/// `/v5/order/create`: a linear limit, a reduce-only stop-limit and a spot market order, each with its echo.
#[test]
fn submit_names_the_order_by_its_order_link_id() {
    let tape = Tape::default();
    let linear = client(&tape, "BTCUSDT", Category::Linear);
    tape.events(&linear.submit_order(
        &order("c-lim", "BTCUSDT", OrderType::Limit, 1, Some(50000.17), None),
        &table(),
    ));
    let mut stop_limit =
        order("c-stl", "BTCUSDT", OrderType::StopLimit, -1, Some(47990.2), Some(48000.05));
    stop_limit.reduce_only = true;
    tape.events(&linear.submit_order(&stop_limit, &table()));
    let spot = client(&tape, "BTCUSDT", Category::Spot);
    tape.events(
        &spot.submit_order(&order("c-spt", "BTCUSDT", OrderType::Market, 1, None, None), &table()),
    );
    golden("SUBMIT", &tape.transcript(), SUBMIT);
}

const SUBMIT_REFUSED_AND_UNKNOWN: &str = r#"
-> POST /v5/order/create {"category":"linear","symbol":"BTCUSDT","side":"Buy","orderType":"Limit","qty":"0.012","orderLinkId":"c-ref","positionIdx":0,"reduceOnly":false,"timeInForce":"GTC","price":"50000.0"}
<- {"type":"OrderSubmitted","order_client_id":"c-ref","timestamp":1700000000000}
<- {"type":"OrderRejected","order_client_id":"c-ref","timestamp":1700000000000,"error":{"id":9227198893677385782,"params":[{"text":"bybit POST /v5/order/create (category linear, symbol BTCUSDT, orderLinkId c-ref)"},{"int":10001},{"text":"params error"}]}}
-> POST /v5/order/create {"category":"linear","symbol":"BTCUSDT","side":"Buy","orderType":"Limit","qty":"0.012","orderLinkId":"c-amb","positionIdx":0,"reduceOnly":false,"timeInForce":"GTC","price":"50000.0"}
-> GET~ /v5/order/realtime category=linear&symbol=BTCUSDT&orderLinkId=c-amb
-> GET~ /v5/order/history category=linear&symbol=BTCUSDT&orderLinkId=c-amb
<- {"type":"OrderSubmitted","order_client_id":"c-amb","timestamp":1700000000000}
<- {"type":"OrderAccepted","order_client_id":"c-amb","venue_order_id":"v-amb","timestamp":1700000000000}
"#;

/// A create the venue refused (the reject's words name the order), and one whose outcome is unknown, read back by
/// its `orderLinkId` on `/v5/order/realtime`, then `/v5/order/history`.
#[test]
fn a_refused_and_an_unknown_submit_name_the_order() {
    let tape = Tape::default();
    let c = client(&tape, "BTCUSDT", Category::Linear);
    tape.answer(Ok(refused(10001, "params error")));
    tape.events(&c.submit_order(
        &order("c-ref", "BTCUSDT", OrderType::Limit, 1, Some(50000.0), None),
        &table(),
    ));
    tape.answer(Err(VenueApiError {
        code: E_TIMEOUT_AMBIGUOUS,
        msg: "timed out".into(),
        http_status: None,
    }));
    tape.answer(Ok(listing(json!([]))));
    tape.answer(Ok(listing(
        json!([{"orderId": "v-amb", "orderLinkId": "c-amb", "orderStatus": "Filled"}]),
    )));
    tape.events(&c.submit_order(
        &order("c-amb", "BTCUSDT", OrderType::Limit, 1, Some(50000.0), None),
        &table(),
    ));
    golden("SUBMIT_REFUSED_AND_UNKNOWN", &tape.transcript(), SUBMIT_REFUSED_AND_UNKNOWN);
}

const SUBMIT_BATCH: &str = r#"
-> POST /v5/order/create-batch {"category":"linear","request":[{"orderLinkId":"b0","orderType":"Limit","positionIdx":0,"price":"50000.0","qty":"0.012","reduceOnly":false,"side":"Buy","symbol":"BTCUSDT","timeInForce":"GTC"},{"orderLinkId":"b1","orderType":"Limit","positionIdx":0,"price":"51000.0","qty":"0.012","reduceOnly":false,"side":"Sell","symbol":"BTCUSDT","timeInForce":"GTC"},{"orderLinkId":"b2","orderType":"Market","positionIdx":0,"qty":"0.012","reduceOnly":false,"side":"Buy","symbol":"BTCUSDT"}]}
-> GET~ /v5/order/realtime category=linear&symbol=BTCUSDT&orderLinkId=b2
<- {"type":"OrderSubmitted","order_client_id":"b0","timestamp":1700000000000}
<- {"type":"OrderSubmitted","order_client_id":"b1","timestamp":1700000000000}
<- {"type":"OrderSubmitted","order_client_id":"b2","timestamp":1700000000000}
<- {"type":"OrderAccepted","order_client_id":"b0","venue_order_id":"v-b0","timestamp":1700000000000}
<- {"type":"OrderRejected","order_client_id":"b1","timestamp":1700000000000,"error":{"id":9227198893677385782,"params":[{"text":"bybit POST /v5/order/create-batch (category linear, symbol BTCUSDT, orderLinkId b1)"},{"int":10001},{"text":"qty invalid"}]}}
<- {"type":"OrderAccepted","order_client_id":"b2","venue_order_id":"v-b2","timestamp":1700000000000}
"#;

/// `/v5/order/create-batch`: the body's `request` rows, and the answer read row by row in request order (an
/// accept, a refusal, and a code that leaves the order unknown, read back by its `orderLinkId`).
#[test]
fn a_batch_names_each_order_by_its_order_link_id() {
    let tape = Tape::default();
    let c = client(&tape, "BTCUSDT", Category::Linear);
    tape.answer(Ok(json!({
        "retCode": 0, "retMsg": "OK",
        "result": {"list": [
            {"orderId": "v-b0", "orderLinkId": "b0"},
            {"orderId": "", "orderLinkId": "b1"},
            {"orderId": "", "orderLinkId": "b2"}
        ]},
        "retExtInfo": {"list": [
            {"code": 0, "msg": "OK"}, {"code": 10001, "msg": "qty invalid"}, {"code": 10016, "msg": "server error"}
        ]},
        "time": VENUE_TIME
    })));
    tape.answer(Ok(listing(
        json!([{"orderId": "v-b2", "orderLinkId": "b2", "orderStatus": "New"}]),
    )));
    let batch = [
        order("b0", "BTCUSDT", OrderType::Limit, 1, Some(50000.0), None),
        order("b1", "BTCUSDT", OrderType::Limit, -1, Some(51000.0), None),
        order("b2", "BTCUSDT", OrderType::Market, 1, None, None),
    ];
    tape.events(&VenueRest::submit_batch(&c, &batch, &table()));
    golden("SUBMIT_BATCH", &tape.transcript(), SUBMIT_BATCH);
}

const CANCEL: &str = r#"
-> POST /v5/order/cancel {"category":"linear","symbol":"BTCUSDT","orderLinkId":"c-can"}
= Ok(Requested)
-> POST /v5/order/cancel {"category":"linear","symbol":"BTCUSDT","orderLinkId":"c-gone"}
= Ok(AlreadyGone)
-> POST /v5/order/cancel {"category":"linear","symbol":"BTCUSDT","orderLinkId":"c-bad"}
= Err(VenueApiError { code: 10001, msg: "bybit POST /v5/order/cancel (category linear, symbol BTCUSDT, orderLinkId c-bad): venue error 10001, message \"params error\"", http_status: None })
"#;

/// `/v5/order/cancel` by `orderLinkId`: taken (a request, not a cancel), already gone, and refused in words that
/// name the order.
#[test]
fn a_cancel_names_the_order_by_its_order_link_id() {
    let tape = Tape::default();
    let c = client(&tape, "BTCUSDT", Category::Linear);
    let cancel = |id: &str| {
        let answer = VenueRest::cancel_order(&c, key(id), &table());
        tape.say(format!("= {answer:?}"));
    };
    cancel("c-can");
    tape.answer(Ok(refused(110001, "order not exists or too late")));
    cancel("c-gone");
    tape.answer(Ok(refused(10001, "params error")));
    cancel("c-bad");
    golden("CANCEL", &tape.transcript(), CANCEL);
}

const MODIFY: &str = r#"
-> POST /v5/order/amend {"category":"linear","symbol":"BTCUSDT","orderLinkId":"c-mod","qty":"0.003","price":"50100.2"}
<- {"type":"OrderModified","order_client_id":"c-mod","venue_order_id":"v-1","new_qty":0.0031,"new_price":50100.26,"timestamp":1700000000500}
-> POST /v5/order/amend {"category":"linear","symbol":"BTCUSDT","orderLinkId":"c-stp","triggerPrice":"48100.3"}
<- {"type":"OrderModified","order_client_id":"c-stp","venue_order_id":"v-1","new_qty":null,"new_price":null,"new_trigger_price":48100.37,"timestamp":1700000000500}
-> POST /v5/order/amend {"category":"linear","symbol":"BTCUSDT","orderLinkId":"c-stl","price":"47980.2","triggerPrice":"48100.3"}
<- {"type":"OrderModified","order_client_id":"c-stl","venue_order_id":"v-1","new_qty":null,"new_price":47980.26,"new_trigger_price":48100.37,"timestamp":1700000000500}
-> POST /v5/order/amend {"category":"linear","symbol":"BTCUSDT","orderLinkId":"c-mod","qty":"0.003"}
<- {"type":"OrderModifyRejected","order_client_id":"c-mod","timestamp":1700000000500,"error":{"id":9227198893677385782,"params":[{"text":"bybit POST /v5/order/amend (category linear, symbol BTCUSDT, orderLinkId c-mod, qty 0.003)"},{"int":110001},{"text":"order not exists or too late"}]}}
"#;

/// `/v5/order/amend` by `orderLinkId`: a price and size modify, a stop's (its trigger), a stop-limit's trigger
/// modify, and a refused modify, whose advisory's words name the order.
#[test]
fn a_modify_names_the_order_by_its_order_link_id() {
    let tape = Tape::default();
    let c = client(&tape, "BTCUSDT", Category::Linear);
    let limit = order("c-mod", "BTCUSDT", OrderType::Limit, 1, Some(50000.0), None);
    tape.events(&VenueRest::modify_order(&c, &limit, &table(), Some(0.0031), Some(50100.26)));
    let stop = order("c-stp", "BTCUSDT", OrderType::Stop, -1, None, Some(48000.0));
    tape.events(&VenueRest::modify_order(&c, &stop, &table(), None, Some(48100.37)));
    let stop_limit =
        order("c-stl", "BTCUSDT", OrderType::StopLimit, -1, Some(47990.2), Some(48000.0));
    tape.events(&VenueRest::modify_trigger(
        &c,
        &stop_limit,
        &table(),
        None,
        Some(47980.26),
        48100.37,
    ));
    tape.answer(Ok(refused(110001, "order not exists or too late")));
    tape.events(&VenueRest::modify_order(&c, &limit, &table(), Some(0.0031), None));
    golden("MODIFY", &tape.transcript(), MODIFY);
}

const CONFIRM: &str = r#"
-> GET~ /v5/order/realtime category=linear&symbol=BTCUSDT&orderLinkId=c-new
<- {"type":"OrderAccepted","order_client_id":"c-new","venue_order_id":"v-new","timestamp":1700000000000}
-> GET~ /v5/order/realtime category=linear&symbol=BTCUSDT&orderLinkId=c-gone
-> GET~ /v5/order/history category=linear&symbol=BTCUSDT&orderLinkId=c-gone
<- {"type":"OrderAccepted","order_client_id":"c-gone","venue_order_id":"v-gone","timestamp":1700000000000}
<- {"type":"OrderCanceled","order_client_id":"c-gone","timestamp":1700000000200,"cause":"user"}
-> GET~ /v5/order/realtime category=linear&symbol=BTCUSDT&orderLinkId=c-abs
-> GET~ /v5/order/history category=linear&symbol=BTCUSDT&orderLinkId=c-abs
<- {"type":"OrderRejected","order_client_id":"c-abs","timestamp":1700000000000,"error":{"id":14921216123153743212}}
-> GET~ /v5/order/realtime category=linear&symbol=BTCUSDT&orderLinkId=c-abs2
-> GET~ /v5/order/history category=linear&symbol=BTCUSDT&orderLinkId=c-abs2
-> GET~ /v5/order/realtime category=linear&symbol=BTCUSDT&orderLinkId=c-err
-> GET~ /v5/order/realtime category=linear&symbol=BTCUSDT&orderLinkId=c-rej
<- {"type":"OrderRejected","order_client_id":"c-rej","timestamp":1700000000300,"error":{"id":12023209258547266725,"params":[{"text":"EC_NoImmediateQtyToFill"}]}}
"#;

/// The active confirm by `orderLinkId` (`/v5/order/realtime`, then `/v5/order/history`): found resting (a row that
/// names no `orderLinkId`: the answer is about the order asked for), found cancelled in the history, absent for a
/// dispatched order and for one that is not, a failed read, and the trait's door.
#[test]
fn the_confirm_reads_the_order_back_by_its_order_link_id() {
    let tape = Tape::default();
    let c = client(&tape, "BTCUSDT", Category::Linear);
    tape.answer(Ok(listing(
        json!([{"orderId": "v-new", "orderStatus": "New", "updatedTime": "1700000000100"}]),
    )));
    tape.events(&c.confirm_when(key("c-new"), &table(), TS, true));
    tape.answer(Ok(listing(json!([]))));
    tape.answer(Ok(listing(json!([{
        "orderId": "v-gone", "orderLinkId": "c-gone", "orderStatus": "Cancelled",
        "cancelType": "CancelByUser", "updatedTime": "1700000000200"
    }]))));
    tape.events(&c.confirm_when(key("c-gone"), &table(), TS, true));
    tape.events(&c.confirm_when(key("c-abs"), &table(), TS, true));
    tape.events(&c.confirm_when(key("c-abs2"), &table(), TS, false));
    tape.answer(Err(VenueApiError { code: 10002, msg: "recv window".into(), http_status: None }));
    tape.events(&c.confirm_when(key("c-err"), &table(), TS, true));
    tape.answer(Ok(listing(json!([{
        "orderId": "v-rej", "orderLinkId": "c-rej", "orderStatus": "Rejected",
        "rejectReason": "EC_NoImmediateQtyToFill", "updatedTime": "1700000000300"
    }]))));
    tape.events(&VenueRest::confirm_order(&c, key("c-rej"), &table(), TS));
    golden("CONFIRM", &tape.transcript(), CONFIRM);
}

const ROUTER: &str = r#"
-> POST /v5/order/create {"category":"linear","symbol":"ETHUSDT","side":"Buy","orderType":"Limit","qty":"0.012","orderLinkId":"e-1","positionIdx":0,"reduceOnly":false,"timeInForce":"GTC","price":"2500.0"}
<- {"type":"OrderSubmitted","order_client_id":"e-1","timestamp":1700000000000}
<- {"type":"OrderAccepted","order_client_id":"e-1","venue_order_id":"v-1","timestamp":1700000000000}
-> POST /v5/order/cancel {"category":"linear","symbol":"ETHUSDT","orderLinkId":"e-1"}
= Ok(Requested)
-> POST /v5/order/amend {"category":"linear","symbol":"ETHUSDT","orderLinkId":"e-1","price":"2510.0"}
<- {"type":"OrderModified","order_client_id":"e-1","venue_order_id":"v-1","new_qty":null,"new_price":2510.0,"timestamp":1700000000500}
-> GET~ /v5/order/realtime category=linear&symbol=ETHUSDT&orderLinkId=e-1
-> GET~ /v5/order/history category=linear&symbol=ETHUSDT&orderLinkId=e-1
<- {"type":"OrderRejected","order_client_id":"e-1","timestamp":1700000000000,"error":{"id":14921216123153743212}}
-> POST /v5/order/cancel {"category":"linear","symbol":"BTCUSDT","orderLinkId":"u-1"}
= Ok(Requested)
-> POST /v5/order/cancel {"category":"linear","symbol":"SOLUSDT","orderLinkId":"r-1"}
= Ok(Requested)
-> POST /v5/order/cancel {"category":"linear","symbol":"BTCUSDT","orderLinkId":"m-1"}
-> POST /v5/order/cancel {"category":"linear","symbol":"BTCUSDT","orderLinkId":"m-2"}
= Ok(())
-> POST /v5/order/cancel {"category":"linear","symbol":"BTCUSDT","orderLinkId":"m-3"}
-> POST /v5/order/cancel {"category":"linear","symbol":"ETHUSDT","orderLinkId":"e-1"}
= Ok(())
"#;

// ---------------------------------------------------------------------------------------------------------
// Parse: every decoder that reads an `orderLinkId`.
// ---------------------------------------------------------------------------------------------------------

/// The pump's mount, by its USER name (decision 0290).
const MOUNT: &str = "BTCUSDT.P";

fn captured_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/captured")
}

fn class_answer(name: &str) -> Value {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/classes")
        .join(format!("{name}.json"));
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap()
}

fn frame(topic: &str, rows: Value) -> Value {
    json!({"topic": topic, "creationTime": 1_700_000_000_000_i64, "data": rows})
}

/// An `order`-topic row of the linear `BTCUSDT`, its `orderLinkId` `link` (`None`: no such key).
fn order_row(link: Option<&str>, status: &str, extra: Value) -> Value {
    let mut row = json!({
        "category": "linear", "symbol": "BTCUSDT", "orderId": "v-o", "orderStatus": status,
        "updatedTime": "1700000000100"
    });
    if let Some(link) = link {
        row["orderLinkId"] = json!(link);
    }
    for (key, value) in extra.as_object().into_iter().flatten() {
        row[key] = value.clone();
    }
    row
}

/// An `execution`-topic `Trade` row of the linear `BTCUSDT`.
fn execution_row(link: &str, exec_id: &str, leaves: &str) -> Value {
    json!({
        "category": "linear", "symbol": "BTCUSDT", "orderId": "v-o", "orderLinkId": link,
        "execType": "Trade", "execId": exec_id, "side": "Buy", "execPrice": "50000.5", "execQty": "0.001",
        "execFee": "0.0275", "feeCurrency": "USDT", "isMaker": false, "cumExecQty": "0.001",
        "orderQty": "0.002", "leavesQty": leaves, "markPrice": "50001", "positionIdx": 0,
        "execTime": "1700000000200"
    })
}

const STREAM_CAPTURED: &str = r#"
<- {"type":"OrderAccepted","order_client_id":"vtrcapR10504735","venue_order_id":"c9196014-f221-4f7a-9375-7c83aee527f4","timestamp":1784710504824}
<- {"type":"FillEvent","trade_id":"fdd4f195-2c98-414e-aff8-a155d394f60e","order_client_id":"vtrcapB10505393","venue":"bybit","symbol":"BTCUSDT.P","side":1,"last_qty":0.001,"last_price":65946.4,"commission":0.03627052,"commission_asset":"USDT","liquidity_side":"taker","timestamp":1784710505481,"mark_price":65946.4,"position_side":"BOTH"}
<- {"type":"OrderFilled","order_client_id":"vtrcapB10505393","fill":{"trade_id":"fdd4f195-2c98-414e-aff8-a155d394f60e","order_client_id":"vtrcapB10505393","venue":"bybit","symbol":"BTCUSDT.P","side":1,"last_qty":0.001,"last_price":65946.4,"commission":0.03627052,"commission_asset":"USDT","liquidity_side":"taker","timestamp":1784710505481,"mark_price":65946.4,"position_side":"BOTH"},"timestamp":1784710505481}
<- {"type":"FillEvent","trade_id":"1e78d379-ac54-4299-8dc4-9afadc272d01","order_client_id":"vtrcapS10505714","venue":"bybit","symbol":"BTCUSDT.P","side":-1,"last_qty":0.001,"last_price":65946.4,"commission":0.03627052,"commission_asset":"USDT","liquidity_side":"taker","timestamp":1784710505801,"mark_price":65946.4,"position_side":"BOTH"}
<- {"type":"OrderFilled","order_client_id":"vtrcapS10505714","fill":{"trade_id":"1e78d379-ac54-4299-8dc4-9afadc272d01","order_client_id":"vtrcapS10505714","venue":"bybit","symbol":"BTCUSDT.P","side":-1,"last_qty":0.001,"last_price":65946.4,"commission":0.03627052,"commission_asset":"USDT","liquidity_side":"taker","timestamp":1784710505801,"mark_price":65946.4,"position_side":"BOTH"},"timestamp":1784710505801}
<- {"type":"OrderCanceled","order_client_id":"vtrcapR10504735","timestamp":1784710505146,"cause":"user"}
"#;

/// The private socket's captured frames (`ws_accepted`, `ws_fill`, `ws_canceled`) through the pump's mapper.
#[test]
fn the_stream_reads_the_captured_frames_order_link_id() {
    vike_bybit::history::kept_list_for_tests();
    let tape = Tape::default();
    for kind in ["ws_accepted", "ws_fill", "ws_canceled"] {
        for frame in vike_bridge_core::capture_replay::fixture(&captured_dir(), kind).frames {
            tape.events(&map_bybit_perp(&frame, Venue::Bybit, MOUNT, &table()));
        }
    }
    golden("STREAM_CAPTURED", &tape.transcript(), STREAM_CAPTURED);
}

const STREAM_ROWS: &str = r#"
<- {"type":"OrderAccepted","order_client_id":"c-1","venue_order_id":"v-o","timestamp":1700000000100}
<- {"type":"OrderCanceled","order_client_id":"c-2","timestamp":1700000000100,"cause":"user"}
<- {"type":"OrderCanceled","order_client_id":"c-3","timestamp":1700000000100,"cause":"user"}
<- {"type":"OrderCanceled","order_client_id":"c-4","timestamp":1700000000100,"cause":"user"}
<- {"type":"OrderRejected","order_client_id":"c-5","timestamp":1700000000100,"error":{"id":12023209258547266725,"params":[{"text":"EC_NoImmediateQtyToFill"}]}}
<- {"type":"OrderCanceled","order_client_id":"c-6","timestamp":1700000000100,"cause":"post_only"}
<- {"type":"OrderCanceled","order_client_id":"","timestamp":1700000000100,"cause":"user"}
<- {"type":"OrderAccepted","order_client_id":"","venue_order_id":"v-o","timestamp":1700000000100}
<- {"type":"FillEvent","trade_id":"x-1","order_client_id":"c-1","venue":"bybit","symbol":"BTCUSDT.P","side":1,"last_qty":0.001,"last_price":50000.5,"commission":0.0275,"commission_asset":"USDT","liquidity_side":"taker","timestamp":1700000000200,"mark_price":50001.0,"position_side":"BOTH"}
<- {"type":"OrderPartiallyFilled","order_client_id":"c-1","fill":{"trade_id":"x-1","order_client_id":"c-1","venue":"bybit","symbol":"BTCUSDT.P","side":1,"last_qty":0.001,"last_price":50000.5,"commission":0.0275,"commission_asset":"USDT","liquidity_side":"taker","timestamp":1700000000200,"mark_price":50001.0,"position_side":"BOTH"},"timestamp":1700000000200}
<- {"type":"FillEvent","trade_id":"x-2","order_client_id":"c-1","venue":"bybit","symbol":"BTCUSDT.P","side":1,"last_qty":0.001,"last_price":50000.5,"commission":0.0275,"commission_asset":"USDT","liquidity_side":"taker","timestamp":1700000000200,"mark_price":50001.0,"position_side":"BOTH"}
<- {"type":"OrderFilled","order_client_id":"c-1","fill":{"trade_id":"x-2","order_client_id":"c-1","venue":"bybit","symbol":"BTCUSDT.P","side":1,"last_qty":0.001,"last_price":50000.5,"commission":0.0275,"commission_asset":"USDT","liquidity_side":"taker","timestamp":1700000000200,"mark_price":50001.0,"position_side":"BOTH"},"timestamp":1700000000200}
<- {"type":"FillEvent","trade_id":"x-3","order_client_id":"","venue":"bybit","symbol":"BTCUSDT.P","side":1,"last_qty":0.001,"last_price":50000.5,"commission":0.0275,"commission_asset":"USDT","liquidity_side":"taker","timestamp":1700000000200,"mark_price":50001.0,"position_side":"BOTH"}
<- {"type":"OrderFilled","order_client_id":"","fill":{"trade_id":"x-3","order_client_id":"","venue":"bybit","symbol":"BTCUSDT.P","side":1,"last_qty":0.001,"last_price":50000.5,"commission":0.0275,"commission_asset":"USDT","liquidity_side":"taker","timestamp":1700000000200,"mark_price":50001.0,"position_side":"BOTH"},"timestamp":1700000000200}
<- {"type":"PositionLiquidated","venue":"bybit","symbol":"BTCUSDT.P","position_side":"BOTH","qty":0.001,"liquidation_price":50000.5,"fee":0.0275,"timestamp":1700000000200,"trade_id":"x-liq"}
<- {"type":"FillEvent","trade_id":"x-4","order_client_id":"c-1","venue":"bybit","symbol":"BTCUSDT.P","side":-1,"last_qty":0.001,"last_price":50000.5,"commission":0.0,"liquidity_side":"maker","timestamp":1700000000300,"mark_price":null,"position_side":"BOTH"}
<- {"type":"FillEvent","trade_id":"x-5","order_client_id":"","venue":"bybit","symbol":"BTCUSDT.P","side":-1,"last_qty":0.001,"last_price":50000.5,"commission":0.0,"liquidity_side":"maker","timestamp":1700000000300,"mark_price":null,"position_side":"BOTH"}
"#;

/// Every `order`-topic status word, a post-only cross, an empty and an absent `orderLinkId`; `execution` rows (a
/// partial and a whole fill, an empty `orderLinkId`, a liquidation); `execution.fast` rows.
#[test]
fn the_stream_reads_the_order_link_id_of_every_row_shape() {
    vike_bybit::history::kept_list_for_tests();
    let tape = Tape::default();
    let orders = frame(
        "order",
        json!([
            order_row(Some("c-1"), "New", json!({})),
            order_row(Some("c-1"), "PartiallyFilled", json!({})),
            order_row(Some("c-1"), "Filled", json!({})),
            order_row(Some("c-2"), "Cancelled", json!({"cancelType": "CancelByUser"})),
            order_row(
                Some("c-3"),
                "PartiallyFilledCanceled",
                json!({"cancelType": "CancelByUser"})
            ),
            order_row(Some("c-4"), "Deactivated", json!({"cancelType": "CancelByUser"})),
            order_row(Some("c-5"), "Rejected", json!({"rejectReason": "EC_NoImmediateQtyToFill"})),
            order_row(
                Some("c-6"),
                "Cancelled",
                json!({"rejectReason": "EC_PostOnlyWillTakeLiquidity"})
            ),
            order_row(Some(""), "Cancelled", json!({"cancelType": "CancelByUser"})),
            order_row(None, "New", json!({})),
        ]),
    );
    tape.events(&map_bybit_perp(&orders, Venue::Bybit, MOUNT, &table()));
    let mut liquidation = execution_row("", "x-liq", "0");
    liquidation["execType"] = json!("BustTrade");
    let executions = frame(
        "execution",
        json!([
            execution_row("c-1", "x-1", "0.001"),
            execution_row("c-1", "x-2", "0"),
            execution_row("", "x-3", "0"),
            liquidation,
        ]),
    );
    tape.events(&map_bybit_perp(&executions, Venue::Bybit, MOUNT, &table()));
    let fast = frame(
        "execution.fast",
        json!([
            {"category": "linear", "symbol": "BTCUSDT", "orderId": "v-o", "orderLinkId": "c-1", "execId": "x-4",
             "side": "Sell", "execPrice": "50000.5", "execQty": "0.001", "isMaker": true, "execTime": "1700000000300"},
            {"category": "linear", "symbol": "BTCUSDT", "orderId": "v-o", "orderLinkId": "", "execId": "x-5",
             "side": "Sell", "execPrice": "50000.5", "execQty": "0.001", "isMaker": true, "execTime": "1700000000300"}
        ]),
    );
    tape.events(&map_bybit_perp(&fast, Venue::Bybit, MOUNT, &table()));
    golden("STREAM_ROWS", &tape.transcript(), STREAM_ROWS);
}

const SPOT_MAPPER: &str = r#"
<- {"type":"OrderExpired","order_client_id":"s-1","timestamp":7}
<- {"type":"OrderCanceled","order_client_id":"s-2","timestamp":8,"cause":"user"}
<- {"type":"FillEvent","trade_id":"x-s","order_client_id":"s-3","venue":"bybit","symbol":"BTCUSDT","side":-1,"last_qty":1.0,"last_price":100.0,"commission":0.1,"commission_asset":"USDT","liquidity_side":"taker","timestamp":9,"mark_price":null,"position_side":"BOTH"}
<- {"type":"OrderFilled","order_client_id":"s-3","fill":{"trade_id":"x-s","order_client_id":"s-3","venue":"bybit","symbol":"BTCUSDT","side":-1,"last_qty":1.0,"last_price":100.0,"commission":0.1,"commission_asset":"USDT","liquidity_side":"taker","timestamp":9,"mark_price":null,"position_side":"BOTH"},"timestamp":9}
"#;

/// The spot mapper (`map_bybit_private`, no production caller, frozen in `fixtures/r6/bybit.json`): its
/// `Deactivated` word, a cancel and a fill.
#[test]
fn the_spot_mapper_reads_the_order_link_id() {
    let tape = Tape::default();
    let orders = frame(
        "order",
        json!([
            {"orderLinkId": "s-1", "orderId": "v-s", "orderStatus": "Deactivated", "updatedTime": "7"},
            {"orderLinkId": "s-2", "orderId": "v-s", "orderStatus": "Cancelled", "cancelType": "CancelByUser", "updatedTime": "8"}
        ]),
    );
    tape.events(&map_bybit_private(&orders, Venue::Bybit, "BTCUSDT", &table()));
    let fills = frame(
        "execution",
        json!([{"orderLinkId": "s-3", "orderId": "v-s", "execType": "Trade", "execId": "x-s", "side": "Sell",
                "execPrice": "100", "execQty": "1", "execFee": "0.1", "feeCurrency": "USDT", "isMaker": false,
                "cumExecQty": "1", "orderQty": "1", "leavesQty": "0", "execTime": "9"}]),
    );
    tape.events(&map_bybit_private(&fills, Venue::Bybit, "BTCUSDT", &table()));
    golden("SPOT_MAPPER", &tape.transcript(), SPOT_MAPPER);
}

const DECODER_RING: &str = r#"
OrderCanceled:c-1
(nothing)
OrderCanceled:
OrderCanceled:
256 cancels handed over
OrderCanceled:c-1
(nothing)
"#;

/// The pump's decoder hands over ONE cancel per `orderLinkId` (its ring of `REPORTED_TERMINALS_KEPT`), never holds
/// back an empty one, and forgets the oldest once the ring is full.
#[test]
fn the_pumps_decoder_keeps_one_cancel_per_order_link_id() {
    vike_bybit::history::kept_list_for_tests();
    let tape = Tape::default();
    let decode = perp_frame_decoder(MOUNT, table());
    let cancel = |link: &str, status: &str| {
        frame(
            "order",
            json!([order_row(Some(link), status, json!({"cancelType": "CancelByUser"}))]),
        )
    };
    let tags = |events: Vec<Event>| match events.as_slice() {
        [] => "(nothing)".to_string(),
        events => vike_bridge_core::execution_drive::event_tags(events).join(" "),
    };
    tape.say(tags(decode(&cancel("c-1", "Cancelled"))));
    tape.say(tags(decode(&cancel("c-1", "Deactivated"))));
    tape.say(tags(decode(&cancel("", "Cancelled"))));
    tape.say(tags(decode(&cancel("", "Cancelled"))));
    let others: Vec<Value> = (0..REPORTED_TERMINALS_KEPT)
        .map(|i| {
            order_row(
                Some(format!("k-{i}").as_str()),
                "Cancelled",
                json!({"cancelType": "CancelByUser"}),
            )
        })
        .collect();
    tape.say(format!(
        "{} cancels handed over",
        decode(&frame("order", Value::Array(others))).len()
    ));
    tape.say(tags(decode(&cancel("c-1", "Cancelled"))));
    tape.say(tags(decode(&cancel("k-255", "Cancelled"))));
    golden("DECODER_RING", &tape.transcript(), DECODER_RING);
}

const HISTORY_REPLAY: &str = r#"
<- {"type":"FillEvent","trade_id":"y-1","order_client_id":"h-f","venue":"bybit","symbol":"BTCUSDT.P","side":1,"last_qty":0.001,"last_price":50000.5,"commission":0.0275,"commission_asset":"USDT","liquidity_side":"maker","timestamp":1700000000301,"mark_price":50001.0,"position_side":"BOTH"}
<- {"type":"OrderPartiallyFilled","order_client_id":"h-f","fill":{"trade_id":"y-1","order_client_id":"h-f","venue":"bybit","symbol":"BTCUSDT.P","side":1,"last_qty":0.001,"last_price":50000.5,"commission":0.0275,"commission_asset":"USDT","liquidity_side":"maker","timestamp":1700000000301,"mark_price":50001.0,"position_side":"BOTH"},"timestamp":1700000000301}
<- {"type":"FillEvent","trade_id":"y-2","order_client_id":"h-f","venue":"bybit","symbol":"BTCUSDT.P","side":1,"last_qty":0.001,"last_price":50000.5,"commission":0.0275,"commission_asset":"USDT","liquidity_side":"maker","timestamp":1700000000302,"mark_price":50001.0,"position_side":"BOTH"}
<- {"type":"OrderFilled","order_client_id":"h-f","fill":{"trade_id":"y-2","order_client_id":"h-f","venue":"bybit","symbol":"BTCUSDT.P","side":1,"last_qty":0.001,"last_price":50000.5,"commission":0.0275,"commission_asset":"USDT","liquidity_side":"maker","timestamp":1700000000302,"mark_price":50001.0,"position_side":"BOTH"},"timestamp":1700000000302}
<- {"type":"OrderCanceled","order_client_id":"h-c","timestamp":1700000000400,"cause":"user"}
<- {"type":"OrderCanceled","order_client_id":"h-d","timestamp":1700000000400,"cause":"user"}
<- {"type":"OrderRejected","order_client_id":"h-r","timestamp":1700000000400,"error":{"id":12023209258547266725,"params":[{"text":"EC_NoImmediateQtyToFill"}]}}
<- {"type":"OrderCanceled","order_client_id":"h-p","timestamp":1700000000400,"cause":"post_only"}
<- {"type":"OrderCanceled","order_client_id":"","timestamp":1700000000400,"cause":"venue_admin"}
<- {"type":"FillEvent","trade_id":"y-3","order_client_id":"h-o","venue":"bybit","symbol":"BTCUSDT.P","side":1,"last_qty":0.001,"last_price":50000.5,"commission":0.0275,"commission_asset":"USDT","liquidity_side":"maker","timestamp":1700000000303,"mark_price":50001.0,"position_side":"BOTH"}
<- {"type":"OrderPartiallyFilled","order_client_id":"h-o","fill":{"trade_id":"y-3","order_client_id":"h-o","venue":"bybit","symbol":"BTCUSDT.P","side":1,"last_qty":0.001,"last_price":50000.5,"commission":0.0275,"commission_asset":"USDT","liquidity_side":"maker","timestamp":1700000000303,"mark_price":50001.0,"position_side":"BOTH"},"timestamp":1700000000303}
<- {"type":"FillEvent","trade_id":"y-4","order_client_id":"","venue":"bybit","symbol":"BTCUSDT.P","side":1,"last_qty":0.001,"last_price":50000.5,"commission":0.0275,"commission_asset":"USDT","liquidity_side":"maker","timestamp":1700000000304,"mark_price":50001.0,"position_side":"BOTH"}
<- {"type":"OrderPartiallyFilled","order_client_id":"","fill":{"trade_id":"y-4","order_client_id":"","venue":"bybit","symbol":"BTCUSDT.P","side":1,"last_qty":0.001,"last_price":50000.5,"commission":0.0275,"commission_asset":"USDT","liquidity_side":"maker","timestamp":1700000000304,"mark_price":50001.0,"position_side":"BOTH"},"timestamp":1700000000304}
"#;

/// The reconnect replay (`map_bybit_history`): closed orders with their fills and every terminal word, a row with
/// an empty `orderLinkId`, and the fills of a still-open order.
#[test]
fn the_replay_reads_the_order_link_id_of_both_lists() {
    vike_bybit::history::kept_list_for_tests();
    let tape = Tape::default();
    let closed = |id: &str, link: &str, status: &str, extra: Value| {
        let mut row = json!({"orderId": id, "orderLinkId": link, "orderStatus": status, "updatedTime": "1700000000400"});
        for (key, value) in extra.as_object().into_iter().flatten() {
            row[key] = value.clone();
        }
        row
    };
    let orders = json!([
        closed("v-f", "h-f", "Filled", json!({})),
        closed("v-c", "h-c", "Cancelled", json!({"cancelType": "CancelByUser"})),
        closed("v-d", "h-d", "Deactivated", json!({"cancelType": "CancelByUser"})),
        closed("v-r", "h-r", "Rejected", json!({"rejectReason": "EC_NoImmediateQtyToFill"})),
        closed("v-p", "h-p", "Cancelled", json!({"rejectReason": "EC_PostOnlyWillTakeLiquidity"})),
        closed("v-e", "", "Cancelled", json!({"cancelType": "CancelByAdmin"})),
    ]);
    let execution = |order_id: &str, link: &str, exec_id: &str, time: &str| {
        json!({
            "orderId": order_id, "orderLinkId": link, "execType": "Trade", "execId": exec_id, "side": "Buy",
            "execPrice": "50000.5", "execQty": "0.001", "execFee": "0.0275", "feeCurrency": "USDT",
            "isMaker": true, "markPrice": "50001", "positionIdx": 0, "execTime": time
        })
    };
    let executions = json!([
        execution("v-f", "h-f", "y-2", "1700000000302"),
        execution("v-f", "h-f", "y-1", "1700000000301"),
        execution("v-o", "h-o", "y-3", "1700000000303"),
        execution("v-x", "", "y-4", "1700000000304"),
    ]);
    tape.events(&map_bybit_history(&orders, &executions, Venue::Bybit, MOUNT, &table()));
    golden("HISTORY_REPLAY", &tape.transcript(), HISTORY_REPLAY);
}

const RECONCILE_CAPTURED: &str = r#"
<- {"venue":"bybit","symbol":"ETHUSDT-06NOV26","venue_order_id":"7e858862-9618-47ca-930b-d71b00fee604","order_client_id":"bbcls-6-390091825","side":-1,"order_type":"stop","qty":0.01,"filled_qty":0.0,"average_price":0.0,"status":"ACCEPTED","timestamp":1793390091915,"trigger_price":1345.95}
<- {"venue":"bybit","symbol":"BTCUSD","venue_order_id":"c68633e8-21ab-4e8f-b823-a782739b8d9a","order_client_id":"vtinv41668269","side":1,"order_type":"limit","qty":8.0,"filled_qty":0.0,"average_price":0.0,"status":"ACCEPTED","timestamp":1794141668364,"price":45471.5}
<- {"venue":"bybit","symbol":"BTCUSD","venue_order_id":"e597a3ad-bae8-41d6-8b6b-1ce6319c5c29","order_client_id":"bbcls-3-390322958","side":-1,"order_type":"market","qty":8.0,"filled_qty":8.0,"average_price":76789.6,"status":"FILLED","timestamp":1793390323048}
<- {"venue":"bybit","symbol":"BTC-31OCT26-75500-C-USDT","venue_order_id":"d2049e5d-50f7-40fe-8819-3cb96087eeca","order_client_id":"bbcls-15-390103881","side":1,"order_type":"limit","qty":0.01,"filled_qty":0.0,"average_price":0.0,"status":"ACCEPTED","timestamp":1793390103971,"price":5.0}
<- {"venue":"bybit","symbol":"DOGEUSDT","venue_order_id":"2337519863863708928","order_client_id":"bbcls-3-390082193","side":1,"order_type":"market","qty":165.7,"filled_qty":165.7,"average_price":0.07545,"status":"FILLED","timestamp":1793390082282}
<- {"venue":"bybit","symbol":"DOGEUSDT","venue_order_id":"2337519892024265984","order_client_id":"bbcls-4-390085550","side":-1,"order_type":"market","qty":337.6,"filled_qty":337.6,"average_price":0.07548,"status":"FILLED","timestamp":1793390085639}
<- {"venue":"bybit","symbol":"ETHUSDT-06NOV26","trade_id":"44cfdbee-e7b0-4779-b166-e562fa4b3752","venue_order_id":"2b687b23-c8b4-4fc1-b00e-e2b10d3f0a56","order_client_id":"bbcls-7-390093324","side":1,"last_qty":0.01,"last_price":2231.63,"commission":0.01227397,"commission_asset":"USDT","liquidity_side":"taker","timestamp":1793390093415}
<- {"venue":"bybit","symbol":"DOGEUSDT","trade_id":"1792497166865068995","venue_order_id":"2337519863863708928","order_client_id":"bbcls-3-390082193","side":1,"last_qty":165.7,"last_price":0.07545,"commission":0.1657,"commission_asset":"DOGE","liquidity_side":"taker","timestamp":1793390082282}
<- {"venue":"bybit","symbol":"DOGEUSDT","trade_id":"1792497166865068994","venue_order_id":"2337519835661208832","order_client_id":"bbcls-2-390078831","side":1,"last_qty":172.29953611663353,"last_price":0.07545,"commission":0.17229953611663354,"commission_asset":"DOGE","liquidity_side":"taker","timestamp":1793390078919}
"#;

/// The reconcile parsers over the venue's captured answers: every `order/realtime` and `execution/list` capture.
#[test]
fn the_reconcile_parsers_read_the_captured_order_link_id() {
    let tape = Tape::default();
    for name in [
        "order_realtime_dated_far_stop",
        "order_realtime_inverse_far_limit",
        "order_realtime_inverse_filled_sell",
        "order_realtime_option_far",
        "order_realtime_spot_filled_buy",
        "order_realtime_spot_filled_sell",
    ] {
        tape.reports(
            &parse_orders(
                &class_answer(name)["result"].to_string(),
                &vike_order_sessions::test_support::table(),
            )
            .unwrap(),
        );
    }
    for name in ["execution_list_dated_buy", "execution_list_spot_buys"] {
        tape.reports(
            &parse_fills(
                &class_answer(name)["result"].to_string(),
                &vike_order_sessions::test_support::table(),
            )
            .unwrap(),
        );
    }
    golden("RECONCILE_CAPTURED", &tape.transcript(), RECONCILE_CAPTURED);
}

const RECONCILE_ROWS: &str = r#"
<- {"venue":"bybit","symbol":"BTCUSDT","venue_order_id":"v-1","order_client_id":"r-1","side":1,"order_type":"limit","qty":0.002,"filled_qty":0.0,"average_price":0.0,"status":"ACCEPTED","timestamp":1700000000500,"price":50000.0}
<- {"venue":"bybit","symbol":"BTCUSDT","venue_order_id":"v-2","order_client_id":null,"side":-1,"order_type":"market","qty":0.002,"filled_qty":0.002,"average_price":50000.0,"status":"FILLED","timestamp":1700000000501}
<- {"venue":"bybit","symbol":"BTCUSDT","venue_order_id":"v-3","order_client_id":null,"side":-1,"order_type":"limit","qty":0.002,"filled_qty":0.0,"average_price":0.0,"status":"ACCEPTED","timestamp":1700000000502,"price":51000.0}
<- {"venue":"bybit","symbol":"BTCUSDT","trade_id":"z-1","venue_order_id":"v-1","order_client_id":"r-1","side":1,"last_qty":0.001,"last_price":50000.0,"commission":0.0275,"commission_asset":"USDT","liquidity_side":"taker","timestamp":1700000000600}
<- {"venue":"bybit","symbol":"BTCUSDT","trade_id":"z-2","venue_order_id":"v-1","order_client_id":null,"side":1,"last_qty":0.001,"last_price":50000.0,"commission":0.0275,"commission_asset":"USDT","liquidity_side":"taker","timestamp":1700000000600}
<- {"venue":"bybit","symbol":"BTCUSDT","trade_id":"z-3","venue_order_id":"v-1","order_client_id":null,"side":1,"last_qty":0.001,"last_price":50000.0,"commission":0.0275,"commission_asset":"USDT","liquidity_side":"taker","timestamp":1700000000600}
"#;

/// The reconcile parsers over an `orderLinkId` that is ours, empty and absent (both read as none).
#[test]
fn the_reconcile_parsers_read_an_empty_order_link_id_as_none() {
    let tape = Tape::default();
    let orders = json!({"list": [
        {"symbol": "BTCUSDT", "orderId": "v-1", "orderLinkId": "r-1", "side": "Buy", "orderType": "Limit",
         "price": "50000", "qty": "0.002", "cumExecQty": "0", "avgPrice": "", "orderStatus": "New",
         "stopOrderType": "", "updatedTime": "1700000000500"},
        {"symbol": "BTCUSDT", "orderId": "v-2", "orderLinkId": "", "side": "Sell", "orderType": "Market",
         "qty": "0.002", "cumExecQty": "0.002", "avgPrice": "50000", "orderStatus": "Filled",
         "stopOrderType": "", "updatedTime": "1700000000501"},
        {"symbol": "BTCUSDT", "orderId": "v-3", "side": "Sell", "orderType": "Limit", "price": "51000",
         "qty": "0.002", "cumExecQty": "0", "avgPrice": "", "orderStatus": "New", "stopOrderType": "",
         "updatedTime": "1700000000502"}
    ]});
    tape.reports(
        &parse_orders(&orders.to_string(), &vike_order_sessions::test_support::table()).unwrap(),
    );
    let fill = |link: Option<&str>, exec_id: &str| {
        let mut row = json!({
            "symbol": "BTCUSDT", "orderId": "v-1", "execType": "Trade", "execId": exec_id, "side": "Buy",
            "execPrice": "50000", "execQty": "0.001", "execFee": "0.0275", "feeCurrency": "USDT",
            "isMaker": false, "execTime": "1700000000600"
        });
        if let Some(link) = link {
            row["orderLinkId"] = json!(link);
        }
        row
    };
    let fills =
        json!({"list": [fill(Some("r-1"), "z-1"), fill(Some(""), "z-2"), fill(None, "z-3")]});
    tape.reports(
        &parse_fills(&fills.to_string(), &vike_order_sessions::test_support::table()).unwrap(),
    );
    golden("RECONCILE_ROWS", &tape.transcript(), RECONCILE_ROWS);
}

/// **The router and the exec thread by key** (plan D N5″-4): each order is signed on its own symbol in the goldens'
/// bytes, and a key this process's table did not give is never sent: a terminal reject on submit, the not-sent
/// advisory on cancel and on modify.
mod keyed {
    use super::*;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};
    use vike_bridge_core::confirm::{VenueRestDispatch, confirm_closure};
    use vike_bridge_core::exec_actor::submit_fence::{SubmitFence, VenueRestOrderSubmitFence};
    use vike_bridge_core::exec_actor::{ExecutionClientActorCommand, OrderKeyed, run_loop};
    use vike_bridge_core::execution_drive::{drain_ready, error_of};
    use vike_errors::ErrorCode;
    use vike_execution::event_channel;
    use vike_execution::execution_engine::RefusalExecutionOrder;
    use vike_model::OrderCancelIntent;
    use vike_model::orders::client_id::{FOREIGN_SESSION, OrderIdKey, OrderIdSuffix};
    use vike_order_sessions::OrderSessions;

    /// bybit's router over `tape`, mounted on `BTCUSDT`, keeping each order's symbol in `table`.
    fn router(
        tape: &Tape,
        table: &Arc<OrderClientIdSymbols>,
    ) -> VenueRestPerSymbolBybit<VenueRestBybit<Wire>> {
        let factory_tape = tape.clone();
        let make: ClientFactory<VenueRestBybit<Wire>> =
            Box::new(move |symbol: &str| Ok(client(&factory_tape, symbol, Category::Linear)));
        VenueRestPerSymbolBybit::new(
            "BTCUSDT",
            client(tape, "BTCUSDT", Category::Linear),
            make,
            Arc::clone(table),
        )
    }

    /// A key no table here gave (a foreign id's number far past any one numbered): it renders empty in `ours`.
    fn stranger(ours: &OrderSessions) -> OrderIdKey {
        let key = OrderIdKey::from_numbers(FOREIGN_SESSION, 1_000_000, OrderIdSuffix::NONE)
            .expect("a foreign key carries no suffix");
        assert!(ours.render(key).is_empty(), "the stranger renders empty in this table");
        key
    }

    /// bybit's router (`VenueRestPerSymbolBybit`): an order on another symbol is created, cancelled, modified and
    /// confirmed on ITS symbol (the router keeps the order's symbol by its key), an order it never saw goes to the
    /// mounted symbol, a restored one to the symbol it was taught, and a cancel batch goes native while no key is a
    /// foreign order's, else per key.
    #[test]
    fn the_router_signs_each_keyed_order_on_its_own_symbol() {
        let sessions = table();
        let tape = Tape::default();
        let table = Arc::new(OrderClientIdSymbols::default());
        let router = router(&tape, &table);
        let foreign = order("e-1", "ETHUSDT", OrderType::Limit, 1, Some(2500.0), None);
        tape.events(&router.submit_order(&foreign, &sessions));
        tape.say(format!("= {:?}", router.cancel_order(key("e-1"), &sessions)));
        tape.events(&router.modify_order(&foreign, &sessions, None, Some(2510.0)));
        tape.events(&ConfirmByOrderClientId::confirm_when(
            &router,
            key("e-1"),
            &sessions,
            TS,
            true,
        ));
        tape.say(format!("= {:?}", router.cancel_order(key("u-1"), &sessions)));
        table.adopt(&[RestoredOrder::new(key("r-1"), "SOLUSDT")]);
        tape.say(format!("= {:?}", router.cancel_order(key("r-1"), &sessions)));
        tape.say(format!("= {:?}", router.cancel_batch(&[key("m-1"), key("m-2")], &sessions)));
        tape.say(format!("= {:?}", router.cancel_batch(&[key("m-3"), key("e-1")], &sessions)));
        golden("ROUTER", &tape.transcript(), ROUTER);
    }

    /// The confirm closure the actor runs (`confirm_closure` over the router) asks by the rendered
    /// `orderLinkId` (the golden's own request), and asks nothing for a key no table here gave.
    #[test]
    fn the_keyed_confirm_closure_reads_by_the_rendered_order_link_id() {
        let sessions = table();
        let tape = Tape::default();
        let confirm = confirm_closure(router(&tape, &Arc::default()), Arc::default(), |_| true);
        tape.answer(Ok(listing(
            json!([{"orderId": "v-new", "orderStatus": "New", "updatedTime": "1700000000100"}]),
        )));
        let found = confirm(key("c-new"), &sessions);
        let found: Vec<_> = found.into_iter().map(|event| said(event).0).collect();
        assert_eq!(found, ["OrderAccepted:c-new"]);
        assert!(confirm(stranger(&sessions), &sessions).is_empty(), "a stranger reads nothing");
        assert_eq!(tape.transcript(), CONFIRM.lines().nth(1).unwrap(), "one read, the golden's");
    }

    /// `Type:order_client_id` of a sent event (its key said in the process's test table, where a stranger is empty),
    /// beside its refusal's error and the key it names.
    fn said(event: Event) -> (String, Option<ErrorCode>, OrderIdKey) {
        let json = with_order_table(&table(), || serde_json::to_value(&event).unwrap());
        let field = |name: &str| json[name].as_str().unwrap_or_default().to_string();
        let key = event.order_client_id().copied().unwrap_or_default();
        (format!("{}:{}", field("type"), field("order_client_id")), error_of(&event), key)
    }

    /// The exec thread as `run` builds it (the router, the dispatch ledger, the fence, `run_loop`): our own keyed
    /// order goes out as the golden's bytes, and a key no table here gave reaches no venue: its submit is a terminal
    /// reject, its cancel and its modify the not-sent advisory, each naming that key.
    #[test]
    fn a_key_no_table_here_gave_is_refused_and_nothing_is_sent() {
        let tape = Tape::default();
        let ours = table();
        let own = key("c-lim");
        let far = stranger(&ours);
        let carried = |key| OrderKeyed { key, sessions: Arc::clone(&ours) };
        let limit = |key: OrderIdKey| {
            let mut request = order("c-lim", "BTCUSDT", OrderType::Limit, 1, Some(50000.17), None);
            request.order_client_id = key;
            Box::new(request)
        };
        let (sender, mut ingest) = event_channel(64);
        let fence = SubmitFence::new(sender.clone());
        let dispatch =
            VenueRestDispatch { rest: router(&tape, &Arc::default()), ledger: Arc::default() };
        let (tx, rx) = mpsc::channel();
        for command in [
            ExecutionClientActorCommand::Submit(limit(own), Instant::now(), Arc::clone(&ours)),
            ExecutionClientActorCommand::Submit(limit(far), Instant::now(), Arc::clone(&ours)),
            ExecutionClientActorCommand::Cancel {
                intent: OrderCancelIntent::Unspecified,
                key: carried(far),
            },
            ExecutionClientActorCommand::Modify {
                order: limit(far),
                new_qty: None,
                new_price: Some(50100.0),
                new_trigger_price: None,
                queued_at: Instant::now(),
                sessions: Arc::clone(&ours),
            },
            ExecutionClientActorCommand::Shutdown,
        ] {
            tx.send(command).unwrap();
        }
        run_loop(
            &VenueRestOrderSubmitFence::new(&dispatch, &fence),
            &sender,
            &rx,
            Vec::new,
            Duration::from_secs(60),
        );
        let sent: Vec<_> = drain_ready(|| ingest.try_recv().ok()).into_iter().map(said).collect();
        let not_sent = |kind: &str| {
            (format!("{kind}:"), RefusalExecutionOrder::OrderKeyNotInTable.checked_error(), far)
        };
        assert_eq!(
            sent,
            [
                ("OrderSubmitted:c-lim".to_string(), None, own),
                ("OrderAccepted:c-lim".to_string(), None, own),
                ("OrderSubmitted:".to_string(), None, far),
                not_sent("OrderRejected"),
                not_sent("OrderCancelRejected"),
                not_sent("OrderModifyRejected"),
            ],
            "a key no table here gave is NOT sent: the key-not-in-table refusal"
        );
        assert_eq!(
            tape.transcript(),
            SUBMIT.lines().nth(1).unwrap(),
            "only our own order was signed"
        );
    }
}
