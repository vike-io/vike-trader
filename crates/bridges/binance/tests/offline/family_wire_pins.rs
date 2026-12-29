//! **What binance's signed REST clients send, and what they make of each answer, pinned before the R7 move**
//! (the owner's ruling of 2026-11-13: aster's signed REST and exec plane join `vike_binance::family`,
//! "behaviour exactly as now"). The twin of `crates/bridges/aster/tests/offline/family_wire_pins.rs`, on
//! the paths the move shares: every request the client hands the transport (the door, where the requery
//! door is the short-timeout one; the method; the host and path; the params in order), the events made
//! of each answer, the refusals, and each log line's level, target, words and fields.
//!
//! Binance's own parts ride beside the shared ones and are pinned with them: the broker link id on every
//! order client id the venue is asked about, the three bridge floors and `post_only_cause`, the perp's
//! refusal words (`crate::modes`'s `reject_reason`) and the Algo Service's `allAlgoOrders` read in the
//! perp replay (decision 0186). No socket, no credential: the signer prepares nothing.

use std::sync::Mutex;

use serde_json::{Value, json};
use vike_binance::execution::rest::perp::VenueRestBinancePerp;
use vike_binance::execution::rest::spot::VenueRestBinanceSpot;
use vike_bridge_core::rest::{OrderCancelAck, VenueRest};
use vike_bridge_core::signer::{PreparedRequest, Signer};
use vike_bridge_core::transport::{RestTransport, VenueApiError};
use vike_bridge_core::websocket_session::user::RESYNC_HISTORY_LIMIT;
use vike_model::events::{
    Event, OrderAccepted, OrderModified, OrderRejected, OrderSubmitted, RejectCause,
};
use vike_model::{OrderRequest, OrderType, SymbolProperties, TimeInForce, TriggerBy};
use vike_order_sessions::test_support::{key, table};

struct NullSigner;
impl Signer for NullSigner {
    fn prepare(&self, _p: &[(&str, String)], _m: &str, _path: &str) -> PreparedRequest {
        PreparedRequest::default()
    }
}

type Answer = Result<Value, VenueApiError>;
/// The scripted answers, `(method, path, answer)`, each used once.
type Script = Vec<(&'static str, &'static str, Answer)>;
/// One log line: level, target, message, fields.
type Line = (String, String, String, String);
/// One request as the client handed it over: the door, the method, `host + path`, the params in order.
type Sent = (&'static str, String, String, Vec<(String, String)>);

/// Answers each request with the FIRST scripted answer for its `(method, path)` (each used once) and
/// records every request; an unscripted request panics.
struct Wire {
    script: Mutex<Script>,
    sent: Mutex<Vec<Sent>>,
}

impl Wire {
    fn new(script: Script) -> Self {
        Wire { script: Mutex::new(script), sent: Mutex::new(Vec::new()) }
    }
    fn take(
        &self,
        door: &'static str,
        base: &str,
        method: &str,
        path: &str,
        params: &[(&str, String)],
    ) -> Answer {
        let pairs = params.iter().map(|(k, v)| ((*k).to_string(), v.clone())).collect();
        self.sent.lock().unwrap().push((door, method.to_string(), format!("{base}{path}"), pairs));
        let mut script = self.script.lock().unwrap();
        let at = script
            .iter()
            .position(|(m, p, _)| *m == method && *p == path)
            .unwrap_or_else(|| panic!("unscripted {door} {method} {base}{path}"));
        script.remove(at).2
    }
    fn sent(&self) -> Vec<Sent> {
        self.sent.lock().unwrap().clone()
    }
}

impl RestTransport for Wire {
    fn signed(
        &self,
        base: &str,
        path: &str,
        method: &str,
        params: &[(&str, String)],
        _signer: &dyn Signer,
    ) -> Answer {
        self.take("signed", base, method, path, params)
    }
    fn signed_requery(
        &self,
        base: &str,
        path: &str,
        method: &str,
        params: &[(&str, String)],
        _signer: &dyn Signer,
    ) -> Answer {
        self.take("requery", base, method, path, params)
    }
    fn public(&self, base: &str, path: &str, params: &[(&str, String)]) -> Answer {
        self.take("public", base, "GET", path, params)
    }
}

fn refusal(code: i64, msg: &str) -> Answer {
    Err(VenueApiError { code, msg: msg.to_string(), http_status: None })
}

fn sent(door: &'static str, method: &str, url: &str, params: &[(&str, &str)]) -> Sent {
    let pairs = params.iter().map(|(k, v)| ((*k).to_string(), (*v).to_string())).collect();
    (door, method.to_string(), url.to_string(), pairs)
}

fn owned(params: Vec<(&'static str, String)>) -> Vec<(String, String)> {
    params.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
}

const SPOT_HOST: &str = "https://api.pin";
const PERP_HOST: &str = "https://fapi.pin";

fn grid() -> SymbolProperties {
    SymbolProperties { tick_size: 0.1, step_size: 0.001, ..Default::default() }
}

fn spot(script: Script) -> VenueRestBinanceSpot<NullSigner, Wire> {
    VenueRestBinanceSpot {
        signer: NullSigner,
        transport: Wire::new(script),
        base_url: SPOT_HOST.into(),
        symbol: "BTCUSDT".into(),
        properties: grid(),
        base_asset: "BTC".into(),
        link_id: Some("LINK".into()),
        sessions: vike_order_sessions::test_support::table(),
    }
}

fn perp(script: Script) -> VenueRestBinancePerp<NullSigner, Wire> {
    VenueRestBinancePerp {
        signer: NullSigner,
        transport: Wire::new(script),
        base_url: PERP_HOST.into(),
        ty: vike_venues::venue_urls::UrlType::Live,
        margining: vike_model::Margining::Linear,
        symbol: "BTCUSDT".into(),
        properties: grid(),
        leverage: 3.0,
        link_id: Some("LINK".into()),
        algo_order_client_ids: Default::default(),
        sessions: vike_order_sessions::test_support::table(),
    }
}

/// A limit BUY `order_client_id` of 0.01 at 50000, stamped `ts` 7.
fn limit(order_client_id: &str) -> OrderRequest {
    OrderRequest {
        order_client_id: key(order_client_id),
        venue: vike_model::Venue::Binance,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 0.01,
        order_type: OrderType::Limit,
        price: Some(50_000.0),
        timestamp: 7,
        ..Default::default()
    }
}

fn submitted(order_client_id: &str) -> Event {
    Event::OrderSubmitted(OrderSubmitted { order_client_id: key(order_client_id), timestamp: 7 })
}

fn accepted(order_client_id: &str, id: &str) -> Event {
    Event::OrderAccepted(OrderAccepted {
        order_client_id: key(order_client_id),
        venue_order_id: Some(id.into()),
        timestamp: 7,
    })
}

/// The venue's refusal of `order_client_id` (every rejection these pins expect is the venue's own: its
/// words, `Said`).
fn rejected(order_client_id: &str, words: &str, cause: Option<RejectCause>) -> Event {
    let said = vike_bridge_core::refusals::RefusalBridgeCoreOrder::Said { words: words.into() };
    Event::OrderRejected(OrderRejected {
        cause,
        order_client_id: key(order_client_id),
        timestamp: 7,
        error: said.checked_error().map(vike_errors::NestedError::new),
    })
}

/// `(level, target, message, fields)` of every line a `vike_binance` target wrote.
fn binance_lines(logs: &[vike_log::capture::CapturedEvent]) -> Vec<Line> {
    logs.iter()
        .filter(|e| e.target.starts_with("vike_binance"))
        .map(|e| {
            (e.level.to_string(), e.target.clone(), e.message.clone(), format!("{:?}", e.fields))
        })
        .collect()
}

fn line(level: &str, target: &str, message: &str, fields: &[(&str, &str)]) -> Line {
    let map: std::collections::BTreeMap<String, String> =
        fields.iter().map(|(k, v)| ((*k).to_string(), (*v).to_string())).collect();
    (level.to_string(), target.to_string(), message.to_string(), format!("{map:?}"))
}

// ---- spot ---------------------------------------------------------------------------------------------

/// A spot limit is ONE `POST /api/v3/order` of the builder's params, its order client id stamped with
/// the broker link id.
#[test]
fn spot_limit_is_one_post_with_the_broker_stamped_order_client_id() {
    let client = spot(vec![("POST", "/api/v3/order", Ok(json!({"orderId": 11})))]);
    let order = limit("c1");
    let params = client.build_order_params(&order);
    assert!(params.contains(&("newClientOrderId", "x-LINK-c1".to_string())), "{params:?}");
    assert_eq!(client.submit_order(&order, &table()), vec![submitted("c1"), accepted("c1", "11")]);
    assert_eq!(
        client.transport.sent(),
        vec![("signed", "POST".to_string(), format!("{SPOT_HOST}/api/v3/order"), owned(params))]
    );
}

/// **Binance's three spot floors refuse before the wire**, each in its own words: a GTD limit (the TIF
/// floor), a stop triggered by the mark price (the trigger floor) and a market-to-limit (the kind floor).
#[test]
fn spot_floors_refuse_before_the_wire() {
    let gtd = OrderRequest { time_in_force: TimeInForce::Gtd, gtd_expiry: Some(1), ..limit("c2") };
    let mark = OrderRequest {
        order_type: OrderType::Stop,
        price: None,
        trigger_price: Some(48_000.0),
        trigger_by: Some(TriggerBy::Mark),
        ..limit("c3")
    };
    let mtl = OrderRequest { order_type: OrderType::MarketToLimit, price: None, ..limit("c4") };
    let floors = [
        vike_venues::venue_time_in_force::deny_unsupported_time_in_force(
            vike_model::Venue::Binance,
            &gtd,
        ),
        vike_bridge_core::trigger::deny_unsupported_trigger_by(vike_model::Venue::Binance, &mark),
        vike_binance::execution::rest::perp::deny_unbuilt_kind(&mtl, true),
    ];
    for (order, floor) in [gtd, mark, mtl].iter().zip(floors) {
        let client = spot(Vec::new());
        let floor = floor.expect("the floor refuses it");
        assert_eq!(
            client.submit_order(order, &table()),
            vec![
                Event::OrderSubmitted(OrderSubmitted {
                    order_client_id: order.order_client_id,
                    timestamp: 7
                }),
                floor
            ]
        );
        assert!(client.transport.sent().is_empty());
    }
}

/// A definite spot refusal keeps the venue's words, names the post-only cross when it is one, and is one
/// WARN under `vike_binance::execution::rest::spot`.
#[test]
fn spot_refusal_carries_the_post_only_cause_and_one_warn() {
    let words = "Order would immediately match and take.";
    let client = spot(vec![("POST", "/api/v3/order", refusal(-2010, words))]);
    let order = OrderRequest { time_in_force: TimeInForce::PostOnly, ..limit("c5") };
    let (events, logs) = vike_log::capture::captured(|| client.submit_order(&order, &table()));
    assert_eq!(
        events,
        vec![submitted("c5"), rejected("c5", words, Some(RejectCause::PostOnlyWouldCross))]
    );
    assert_eq!(
        binance_lines(&logs),
        vec![line(
            "WARN",
            "vike_binance::execution::rest::spot",
            "submit rejected",
            &[("code", "-2010"), ("msg", words), ("order_client_id", "c5")]
        )]
    );
}

/// A cancel, an ambiguous submit's re-query and the active confirm each name the BROKER-STAMPED id.
#[test]
fn spot_cancel_requery_and_confirm_name_the_broker_stamped_order_client_id() {
    let client = spot(vec![
        ("DELETE", "/api/v3/order", refusal(-2011, "Unknown order sent.")),
        ("POST", "/api/v3/order", Ok(json!({}))),
        ("GET", "/api/v3/order", Ok(json!({"orderId": 31, "status": "NEW"}))),
        ("GET", "/api/v3/order", refusal(-2013, "Order does not exist.")),
    ]);
    assert_eq!(
        client.cancel_order(key("c6"), &table()).map_err(|e| e.code),
        Ok(OrderCancelAck::AlreadyGone)
    );
    let order = limit("c7");
    let params = client.build_order_params(&order);
    assert_eq!(client.submit_order(&order, &table()), vec![submitted("c7"), accepted("c7", "31")]);
    assert_eq!(
        vike_bridge_core::execution_drive::event_tags(&client.confirm_order(
            key("c8"),
            &table(),
            7
        )),
        vec!["OrderRejected:c8"]
    );
    let order_url = format!("{SPOT_HOST}/api/v3/order");
    assert_eq!(
        client.transport.sent(),
        vec![
            sent(
                "signed",
                "DELETE",
                &order_url,
                &[("symbol", "BTCUSDT"), ("origClientOrderId", "x-LINK-c6")]
            ),
            ("signed", "POST".to_string(), order_url.clone(), owned(params)),
            sent(
                "requery",
                "GET",
                &order_url,
                &[("symbol", "BTCUSDT"), ("origClientOrderId", "x-LINK-c7")]
            ),
            sent(
                "requery",
                "GET",
                &order_url,
                &[("symbol", "BTCUSDT"), ("origClientOrderId", "x-LINK-c8")]
            ),
        ]
    );
}

/// The resync's spot replay: `allOrders` then `myTrades` (binance's spot path) on the requery door, the
/// mounted symbol first, then a foreign spot symbol; the ids the venue echoes are read with the link id.
#[test]
fn spot_history_reads_the_mounted_symbol_then_each_foreign_one() {
    let limit_word = RESYNC_HISTORY_LIMIT.to_string();
    let order = |order_client_id: &str| json!([{"orderId": 9, "clientOrderId": format!("x-LINK-{order_client_id}"), "status": "FILLED", "origQty": "1.0", "updateTime": 7}]);
    let trade = json!([{"id": 100, "orderId": 9, "price": "50000", "qty": "1.0", "commission": "0.1", "commissionAsset": "USDT", "time": 5, "isBuyer": true, "isMaker": false}]);
    let client = spot(vec![
        ("GET", "/api/v3/allOrders", Ok(order("cm"))),
        ("GET", "/api/v3/myTrades", Ok(trade.clone())),
        ("GET", "/api/v3/allOrders", Ok(order("cf"))),
        ("GET", "/api/v3/myTrades", Ok(trade)),
    ]);
    let events = vike_binance::execution::spot_history_events_of(
        &client,
        "BTCUSDT",
        &["ETHUSDT".to_string(), "SOLUSDT.P".to_string()],
    );
    let read = |path: &str, symbol: &str| {
        sent(
            "requery",
            "GET",
            &format!("{SPOT_HOST}{path}"),
            &[("symbol", symbol), ("limit", &limit_word)],
        )
    };
    assert_eq!(
        client.transport.sent(),
        vec![
            read("/api/v3/allOrders", "BTCUSDT"),
            read("/api/v3/myTrades", "BTCUSDT"),
            read("/api/v3/allOrders", "ETHUSDT"),
            read("/api/v3/myTrades", "ETHUSDT"),
        ]
    );
    assert_eq!(
        vike_bridge_core::execution_drive::event_tags(&events),
        vec!["Fill:cm:100", "OrderFilled:cm", "Fill:cf:ETHUSDT:100", "OrderFilled:cf"]
    );
}

// ---- perp ---------------------------------------------------------------------------------------------

/// A perp limit is ONE `POST /fapi/v1/order`; a definite refusal names the post-only cross, keeps the
/// venue's words through `reject_reason` (a mainnet client re-probes nothing) and is one WARN under
/// `vike_binance::execution::rest::perp`.
#[test]
fn perp_limit_and_its_refusal() {
    let client = perp(vec![("POST", "/fapi/v1/order", Ok(json!({"orderId": 51})))]);
    let order = limit("p1");
    let params = client.build_order_params(&order);
    assert_eq!(client.submit_order(&order, &table()), vec![submitted("p1"), accepted("p1", "51")]);
    assert_eq!(
        client.transport.sent(),
        vec![("signed", "POST".to_string(), format!("{PERP_HOST}/fapi/v1/order"), owned(params))]
    );
    let words = "Post Only order will be rejected.";
    let client = perp(vec![("POST", "/fapi/v1/order", refusal(-5022, words))]);
    let order = OrderRequest { time_in_force: TimeInForce::PostOnly, ..limit("p2") };
    let (events, logs) = vike_log::capture::captured(|| client.submit_order(&order, &table()));
    assert_eq!(
        events,
        vec![submitted("p2"), rejected("p2", words, Some(RejectCause::PostOnlyWouldCross))]
    );
    assert_eq!(
        binance_lines(&logs),
        vec![line(
            "WARN",
            "vike_binance::execution::rest::perp",
            "submit rejected",
            &[("code", "-5022"), ("msg", words), ("order_client_id", "p2")]
        )]
    );
}

/// The native batch: ONE `POST /fapi/v1/batchOrders` (a GTD with no date leaves the chunk on the perp
/// floor), each element read by its index, a whole-batch refusal refusing the chunk in its words.
#[test]
fn perp_batch_is_one_post_and_each_element_is_read_by_its_index() {
    let gtd = OrderRequest { time_in_force: TimeInForce::Gtd, ..limit("b0") };
    let orders = [gtd, limit("b1"), limit("b2"), limit("b3")];
    let client = perp(vec![
        (
            "POST",
            "/fapi/v1/batchOrders",
            Ok(json!([{"orderId": 71}, {"code": -2010, "msg": "no money"}, {}])),
        ),
        ("GET", "/fapi/v1/order", Ok(json!({"orderId": 73, "status": "NEW"}))),
        ("GET", "/fapi/v1/algoOrder", refusal(-2013, "Order does not exist.")),
    ]);
    let array: Vec<Value> = orders[1..]
        .iter()
        .map(|r| {
            Value::Object(
                client
                    .build_order_params(r)
                    .into_iter()
                    .map(|(k, v)| (k.to_string(), Value::String(v)))
                    .collect(),
            )
        })
        .collect();
    let events = client.submit_batch(&orders);
    assert_eq!(events.len(), 8, "{events:?}");
    assert_eq!(events[..4], [submitted("b0"), submitted("b1"), submitted("b2"), submitted("b3")]);
    assert!(matches!(&events[4], Event::OrderRejected(r) if r.order_client_id == key("b0")));
    assert_eq!(
        events[5..],
        [accepted("b1", "71"), rejected("b2", "no money", None), accepted("b3", "73")]
    );
    let batch = serde_json::to_string(&array).unwrap();
    assert_eq!(
        client.transport.sent(),
        vec![
            sent(
                "signed",
                "POST",
                &format!("{PERP_HOST}/fapi/v1/batchOrders"),
                &[("batchOrders", &batch)]
            ),
            sent(
                "requery",
                "GET",
                &format!("{PERP_HOST}/fapi/v1/order"),
                &[("symbol", "BTCUSDT"), ("origClientOrderId", "x-LINK-b3")]
            ),
        ]
    );
    let client = perp(vec![("POST", "/fapi/v1/batchOrders", refusal(-1003, "Too many requests."))]);
    assert_eq!(
        client.submit_batch(&orders[1..3]),
        vec![
            submitted("b1"),
            submitted("b2"),
            rejected("b1", "Too many requests.", None),
            rejected("b2", "Too many requests.", None)
        ]
    );
}

/// The perp's modify and leverage: ONE signed request each on `/fapi/v1`, the modify naming the
/// broker-stamped id.
#[test]
fn perp_modify_and_leverage_are_one_request_each() {
    let client = perp(vec![
        ("PUT", "/fapi/v1/order", Ok(json!({"orderId": 81, "updateTime": 1234}))),
        ("POST", "/fapi/v1/leverage", Ok(json!({"leverage": 3}))),
    ]);
    assert_eq!(
        client.modify_order(&limit("p3"), Some(0.02), Some(50_100.0)),
        vec![Event::OrderModified(OrderModified {
            order_client_id: key("p3"),
            venue_order_id: Some("81".into()),
            new_qty: Some(0.02),
            new_price: Some(50_100.0),
            new_trigger_price: None,
            timestamp: 1234,
        })]
    );
    assert_eq!(client.set_leverage().map_err(|e| e.code), Ok(()));
    let quantity = vike_bridge_core::format::format_to_step_f(0.02, 0.001);
    let price = vike_bridge_core::format::format_to_step_f(50_100.0, 0.1);
    assert_eq!(
        client.transport.sent(),
        vec![
            sent(
                "signed",
                "PUT",
                &format!("{PERP_HOST}/fapi/v1/order"),
                &[
                    ("symbol", "BTCUSDT"),
                    ("side", "BUY"),
                    ("origClientOrderId", "x-LINK-p3"),
                    ("quantity", &quantity),
                    ("price", &price)
                ]
            ),
            sent(
                "signed",
                "POST",
                &format!("{PERP_HOST}/fapi/v1/leverage"),
                &[("symbol", "BTCUSDT"), ("leverage", "3")]
            ),
        ]
    );
}

/// The resync's perp replay: `allOrders`, `userTrades` and the Algo Service's `allAlgoOrders` on the
/// requery door, the mounted exchange symbol first, then each foreign perp label's.
#[test]
fn perp_history_reads_orders_trades_and_algo_orders_of_each_symbol() {
    let limit_word = RESYNC_HISTORY_LIMIT.to_string();
    let order = |order_client_id: &str| json!([{"orderId": 9, "clientOrderId": format!("x-LINK-{order_client_id}"), "status": "FILLED", "origQty": "1.0", "updateTime": 7}]);
    let trade = json!([{"id": 100, "orderId": 9, "price": "50000", "qty": "1.0", "commission": "0.1", "commissionAsset": "USDT", "time": 5, "side": "BUY", "maker": false, "realizedPnl": "0"}]);
    let client = perp(vec![
        ("GET", "/fapi/v1/allOrders", Ok(order("pm"))),
        ("GET", "/fapi/v1/userTrades", Ok(trade.clone())),
        ("GET", "/fapi/v1/allAlgoOrders", Ok(json!([]))),
        ("GET", "/fapi/v1/allOrders", Ok(order("pf"))),
        ("GET", "/fapi/v1/userTrades", Ok(trade)),
        ("GET", "/fapi/v1/allAlgoOrders", Ok(json!([]))),
    ]);
    let events = vike_binance::execution::perp_history_events_of(
        &client,
        "BTCUSDT.P",
        &["ETHUSDT.P".to_string(), "SOLUSDT".to_string()],
    );
    let read = |path: &str, symbol: &str| {
        sent(
            "requery",
            "GET",
            &format!("{PERP_HOST}{path}"),
            &[("symbol", symbol), ("limit", &limit_word)],
        )
    };
    assert_eq!(
        client.transport.sent(),
        vec![
            read("/fapi/v1/allOrders", "BTCUSDT"),
            read("/fapi/v1/userTrades", "BTCUSDT"),
            read("/fapi/v1/allAlgoOrders", "BTCUSDT"),
            read("/fapi/v1/allOrders", "ETHUSDT"),
            read("/fapi/v1/userTrades", "ETHUSDT"),
            read("/fapi/v1/allAlgoOrders", "ETHUSDT"),
        ]
    );
    assert_eq!(
        vike_bridge_core::execution_drive::event_tags(&events),
        vec!["Fill:pm:100", "OrderFilled:pm", "Fill:pf:ETHUSDT.P:100", "OrderFilled:pf"]
    );
}

// ---- the funding-rate history -------------------------------------------------------------------------

/// A spot symbol is refused before anything is asked, in binance's words.
#[test]
fn funding_refuses_a_spot_symbol_in_binances_words() {
    use vike_data::source::{FundingRateSource, SourceError};
    // a USER name, read off its kept row (decision 0290)
    vike_binance::instrument::names::kept_list_for_tests();
    let source = vike_binance::history::FundingRateSourceBinance::from_urls(
        &vike_venues::venue_urls::VenueUrls::seed("binance"),
    )
    .expect("the seed");
    match source.fetch("BTCUSDT", 0, 1) {
        Err(SourceError::Refused(why)) => assert_eq!(
            why.text(),
            "binance: \"BTCUSDT\" names SPOT, and funding is a perpetual's series — ask for \
             `BTCUSDT.P`, the store's spelling of the perpetual (USDⓈ-M or COIN-M)"
        ),
        Err(SourceError::Fetch(why)) => panic!("asked the venue: {why}"),
        Ok(points) => panic!("asked the venue: {} points", points.len()),
    }
}

/// **The venue's "this order client id is taken" is no refusal of the order: it is asked about by the id**
/// (decision 0303). Spot's `-2010` "Duplicate order sent." and USDⓈ-M's `-4116` "clientOrderId is
/// duplicated", the venues' documented words, on the single submit and on a batch element: the lookup by
/// the broker-stamped id finds the order resting under it and accepts it, no "submit rejected" line is
/// written, and a batch neighbour's real refusal stays one.
#[test]
fn a_duplicate_order_client_id_answer_is_asked_about_by_the_id_and_never_refused() {
    let client = spot(vec![
        ("POST", "/api/v3/order", refusal(-2010, "Duplicate order sent.")),
        ("GET", "/api/v3/order", Ok(json!({"orderId": 91, "status": "NEW"}))),
    ]);
    let (events, logs) =
        vike_log::capture::captured(|| client.submit_order(&limit("d1"), &table()));
    assert_eq!(events, vec![submitted("d1"), accepted("d1", "91")]);
    assert_eq!(binance_lines(&logs), Vec::<Line>::new());
    assert_eq!(
        client.transport.sent().last(),
        Some(&sent(
            "requery",
            "GET",
            &format!("{SPOT_HOST}/api/v3/order"),
            &[("symbol", "BTCUSDT"), ("origClientOrderId", "x-LINK-d1")]
        ))
    );

    let client = perp(vec![
        ("POST", "/fapi/v1/order", refusal(-4116, "clientOrderId is duplicated")),
        ("GET", "/fapi/v1/order", Ok(json!({"orderId": 92, "status": "NEW"}))),
    ]);
    assert_eq!(
        client.submit_order(&limit("d2"), &table()),
        vec![submitted("d2"), accepted("d2", "92")]
    );

    let batch_answer = json!([
        {"code": -4116, "msg": "clientOrderId is duplicated"},
        {"code": -2010, "msg": "no money"}
    ]);
    let client = perp(vec![
        ("POST", "/fapi/v1/batchOrders", Ok(batch_answer)),
        ("GET", "/fapi/v1/order", Ok(json!({"orderId": 93, "status": "NEW"}))),
    ]);
    assert_eq!(
        client.submit_batch(&[limit("d3"), limit("d4")]),
        vec![
            submitted("d3"),
            submitted("d4"),
            accepted("d3", "93"),
            rejected("d4", "no money", None)
        ]
    );
}

// ---- the order id in every request, byte for byte (plan D's N5″-4) ----------------------------------------
//
// Every request either lane builds that names an order, with the account's link id `LINK`: an id of ours that the
// prefix fits (`x-LINK-<id>`, at most 35 characters) and one it would push past 35 (sent bare, never cut). The
// expectations are literals, not the builder's own output, so a change to where the id text is made shows here.

/// An id of ours (v1: an 8-hex session and a decimal sequence) and the bytes the venue stores it under.
const OURS: &str = "0a1b2c3d17";
const OURS_WIRE: &str = "x-LINK-0a1b2c3d17";
/// A second and a third id of ours, and their stored bytes.
const OURS2: &str = "0a1b2c3d18";
const OURS2_WIRE: &str = "x-LINK-0a1b2c3d18";
const OURS3: &str = "0a1b2c3d19";
const OURS3_WIRE: &str = "x-LINK-0a1b2c3d19";
/// An id `x-LINK-` would push past the 35-character budget (7 + 32): the venue is sent it bare.
const LONG: &str = "wxyzWS00A307k3x9q2m7d1p4CSTP9R99";

/// [`limit`] as a stop-limit: triggers at 49000, limit 48900.
fn stop_limit(order_client_id: &str) -> OrderRequest {
    OrderRequest {
        order_type: OrderType::StopLimit,
        price: Some(48_900.0),
        trigger_price: Some(49_000.0),
        ..limit(order_client_id)
    }
}

/// `(key, value)` pairs as the transport is handed them.
fn pairs(params: &[(&str, &str)]) -> Vec<(String, String)> {
    params.iter().map(|(k, v)| ((*k).to_string(), (*v).to_string())).collect()
}

/// The spot limit [`limit`] builds, as sent under `new_client_order_id`.
fn spot_limit_params(new_client_order_id: &str, price: &str) -> Vec<(String, String)> {
    let quantity = vike_bridge_core::format::format_to_step_f(0.01, 0.001);
    pairs(&[
        ("symbol", "BTCUSDT"),
        ("side", "BUY"),
        ("type", "LIMIT"),
        ("quantity", &quantity),
        ("newClientOrderId", new_client_order_id),
        ("newOrderRespType", "ACK"),
        ("timeInForce", "GTC"),
        ("price", price),
    ])
}

/// The perp limit [`limit`] builds, as sent under `new_client_order_id`.
fn perp_limit_params(new_client_order_id: &str) -> Vec<(String, String)> {
    let quantity = vike_bridge_core::format::format_to_step_f(0.01, 0.001);
    let price = vike_bridge_core::format::format_to_step_f(50_000.0, 0.1);
    pairs(&[
        ("symbol", "BTCUSDT"),
        ("side", "BUY"),
        ("type", "LIMIT"),
        ("quantity", &quantity),
        ("newClientOrderId", new_client_order_id),
        ("newOrderRespType", "ACK"),
        ("positionSide", "BOTH"),
        ("reduceOnly", "false"),
        ("timeInForce", "GTC"),
        ("price", &price),
    ])
}

/// The Algo Service stop-limit [`stop_limit`] builds, as sent under `client_algo_id`.
fn algo_stop_limit_params(client_algo_id: &str) -> Vec<(String, String)> {
    let quantity = vike_bridge_core::format::format_to_step_f(0.01, 0.001);
    let trigger = vike_bridge_core::format::format_to_step_f(49_000.0, 0.1);
    let price = vike_bridge_core::format::format_to_step_f(48_900.0, 0.1);
    pairs(&[
        ("algoType", "CONDITIONAL"),
        ("symbol", "BTCUSDT"),
        ("side", "BUY"),
        ("type", "STOP"),
        ("quantity", &quantity),
        ("clientAlgoId", client_algo_id),
        ("newOrderRespType", "ACK"),
        ("positionSide", "BOTH"),
        ("reduceOnly", "false"),
        ("triggerPrice", &trigger),
        ("price", &price),
        ("timeInForce", "GTC"),
    ])
}

/// **Spot: the submit, the cancel-replace modify and its settling read name the order by its stored id.** The
/// replacement keeps the order's id; the cancel half's own id is the throwaway `vkrp<ms>-<n>`, which no key
/// renders: its digits are the clock's, so it is pinned by its shape.
#[test]
fn every_spot_request_names_the_order_by_its_stored_id() {
    let client = spot(vec![
        ("POST", "/api/v3/order", Ok(json!({"orderId": 11}))),
        ("POST", "/api/v3/order", Ok(json!({"orderId": 12}))),
        ("POST", "/api/v3/order/cancelReplace", refusal(-2021, "partially failed")),
        (
            "GET",
            "/api/v3/order",
            Ok(json!({"orderId": 11, "status": "CANCELED", "updateTime": 1234})),
        ),
    ]);
    assert_eq!(
        client.submit_order(&limit(OURS), &table()),
        vec![submitted(OURS), accepted(OURS, "11")]
    );
    assert_eq!(
        client.submit_order(&limit(LONG), &table()),
        vec![submitted(LONG), accepted(LONG, "12")]
    );
    assert_eq!(
        VenueRest::modify_order(&client, &limit(OURS), &table(), None, Some(50_100.0)),
        vec![Event::OrderCanceled(vike_model::events::OrderCanceled {
            order_client_id: key(OURS),
            timestamp: 1234,
            error: vike_binance::refusals::RefusalBinanceOrder::ReplaceCancelLanded {
                cause: "partially failed".into(),
            }
            .checked_error()
            .map(vike_errors::NestedError::new),
            cause: vike_model::events::CancelCause::Refused,
            filled_qty: None,
        })]
    );
    let sent_now = client.transport.sent();
    let throwaway = sent_now[2].3.iter().find(|(k, _)| k == "cancelNewClientOrderId").unwrap();
    let digits = throwaway.1.strip_prefix("vkrp").expect("the throwaway's mark");
    let (ms, n) = digits.split_once('-').expect("<ms>-<n>");
    assert!(
        !ms.is_empty() && ms.bytes().chain(n.bytes()).all(|b| b.is_ascii_digit()),
        "{throwaway:?}"
    );
    let price = vike_bridge_core::format::format_to_step_f(50_000.0, 0.1);
    let new_price = vike_bridge_core::format::format_to_step_f(50_100.0, 0.1);
    let mut replace = spot_limit_params(OURS_WIRE, &new_price);
    replace.extend(pairs(&[
        ("cancelReplaceMode", "STOP_ON_FAILURE"),
        ("cancelRestrictions", "ONLY_NEW"),
        ("cancelOrigClientOrderId", OURS_WIRE),
        ("cancelNewClientOrderId", &throwaway.1),
    ]));
    let order_url = format!("{SPOT_HOST}/api/v3/order");
    assert_eq!(
        sent_now,
        vec![
            ("signed", "POST".to_string(), order_url.clone(), spot_limit_params(OURS_WIRE, &price)),
            ("signed", "POST".to_string(), order_url.clone(), spot_limit_params(LONG, &price)),
            (
                "signed",
                "POST".to_string(),
                format!("{SPOT_HOST}/api/v3/order/cancelReplace"),
                replace
            ),
            sent(
                "requery",
                "GET",
                &order_url,
                &[("symbol", "BTCUSDT"), ("origClientOrderId", OURS_WIRE)]
            ),
        ]
    );
}

/// **Perp: every request that names an order, regular and Algo Service, by its stored id**: the single and the
/// batch submit, a stop-limit's `clientAlgoId`, the batch cancel (a stop singly, the rest in
/// `origClientOrderIdList`, an element the batch does not know retried on the algo endpoint), the single cancel of a
/// regular order and of a stop whose algo answer says unknown (then the regular endpoint by the same id), and the
/// confirm of an order neither endpoint knows and of a triggered stop-limit (the algo endpoint, then its child).
#[test]
fn every_perp_request_names_the_order_by_its_stored_id() {
    let client = perp(vec![
        ("POST", "/fapi/v1/algoOrder", Ok(json!({"algoId": 61}))),
        ("POST", "/fapi/v1/order", Ok(json!({"orderId": 51}))),
        ("POST", "/fapi/v1/batchOrders", Ok(json!([{"orderId": 81}, {"orderId": 82}]))),
        (
            "DELETE",
            "/fapi/v1/algoOrder",
            Ok(json!({"algoId": 61, "code": "200", "msg": "success"})),
        ),
        (
            "DELETE",
            "/fapi/v1/batchOrders",
            Ok(
                json!([{"orderId": 81, "status": "CANCELED"}, {"code": -2011, "msg": "Unknown order sent."}]),
            ),
        ),
        ("DELETE", "/fapi/v1/algoOrder", refusal(-2013, "Order does not exist.")),
        ("DELETE", "/fapi/v1/order", Ok(json!({"orderId": 81, "status": "CANCELED"}))),
        ("POST", "/fapi/v1/algoOrder", Ok(json!({"algoId": 63}))),
        ("DELETE", "/fapi/v1/algoOrder", refusal(-2011, "Unknown order sent.")),
        ("DELETE", "/fapi/v1/order", Ok(json!({"orderId": 93, "status": "CANCELED"}))),
        ("GET", "/fapi/v1/order", refusal(-2013, "Order does not exist.")),
        ("GET", "/fapi/v1/algoOrder", refusal(-2013, "Order does not exist.")),
        ("POST", "/fapi/v1/algoOrder", Ok(json!({"algoId": 64}))),
        (
            "GET",
            "/fapi/v1/algoOrder",
            Ok(json!({"algoId": 64, "algoStatus": "TRIGGERED", "orderType": "STOP"})),
        ),
        ("GET", "/fapi/v1/order", Ok(json!({"orderId": 99, "status": "FILLED"}))),
    ]);
    assert_eq!(
        client.submit_order(&stop_limit(OURS), &table()),
        vec![submitted(OURS), accepted(OURS, "61")]
    );
    assert_eq!(
        client.submit_order(&limit(LONG), &table()),
        vec![submitted(LONG), accepted(LONG, "51")]
    );
    assert_eq!(
        client.submit_batch(&[limit(OURS2), limit(LONG)]),
        vec![submitted(OURS2), submitted(LONG), accepted(OURS2, "81"), accepted(LONG, "82")]
    );
    assert_eq!(
        client.cancel_batch(&[OURS.into(), OURS2.into(), LONG.into()]).map_err(|e| e.code),
        Ok(())
    );
    assert_eq!(
        client.cancel_order(key(OURS2), &table()).map_err(|e| e.code),
        Ok(OrderCancelAck::Canceled)
    );
    assert_eq!(
        client.submit_order(&stop_limit(OURS3), &table()),
        vec![submitted(OURS3), accepted(OURS3, "63")]
    );
    assert_eq!(
        client.cancel_order(key(OURS3), &table()).map_err(|e| e.code),
        Ok(OrderCancelAck::Canceled)
    );
    assert_eq!(
        vike_bridge_core::execution_drive::event_tags(&client.confirm_order(
            key(LONG),
            &table(),
            7
        )),
        vec![format!("OrderRejected:{LONG}")]
    );
    let ours4 = "0a1b2c3d20";
    assert_eq!(
        client.submit_order(&stop_limit(ours4), &table()),
        vec![submitted(ours4), accepted(ours4, "64")]
    );
    assert_eq!(client.confirm_order(key(ours4), &table(), 7), vec![accepted(ours4, "64")]);

    let batch = serde_json::to_string(&json!([
        {
            "symbol": "BTCUSDT", "side": "BUY", "type": "LIMIT",
            "quantity": vike_bridge_core::format::format_to_step_f(0.01, 0.001),
            "newClientOrderId": OURS2_WIRE, "newOrderRespType": "ACK", "positionSide": "BOTH",
            "reduceOnly": "false", "timeInForce": "GTC",
            "price": vike_bridge_core::format::format_to_step_f(50_000.0, 0.1)
        },
        {
            "symbol": "BTCUSDT", "side": "BUY", "type": "LIMIT",
            "quantity": vike_bridge_core::format::format_to_step_f(0.01, 0.001),
            "newClientOrderId": LONG, "newOrderRespType": "ACK", "positionSide": "BOTH",
            "reduceOnly": "false", "timeInForce": "GTC",
            "price": vike_bridge_core::format::format_to_step_f(50_000.0, 0.1)
        }
    ]))
    .unwrap();
    let list = format!("[\"{OURS2_WIRE}\",\"{LONG}\"]");
    let url = |path: &str| format!("{PERP_HOST}{path}");
    let ours4_wire = format!("x-LINK-{ours4}");
    assert_eq!(
        client.transport.sent(),
        vec![
            (
                "signed",
                "POST".to_string(),
                url("/fapi/v1/algoOrder"),
                algo_stop_limit_params(OURS_WIRE)
            ),
            ("signed", "POST".to_string(), url("/fapi/v1/order"), perp_limit_params(LONG)),
            sent("signed", "POST", &url("/fapi/v1/batchOrders"), &[("batchOrders", &batch)]),
            sent("signed", "DELETE", &url("/fapi/v1/algoOrder"), &[("clientAlgoId", OURS_WIRE)]),
            sent(
                "signed",
                "DELETE",
                &url("/fapi/v1/batchOrders"),
                &[("symbol", "BTCUSDT"), ("origClientOrderIdList", &list)]
            ),
            sent("signed", "DELETE", &url("/fapi/v1/algoOrder"), &[("clientAlgoId", LONG)]),
            sent(
                "signed",
                "DELETE",
                &url("/fapi/v1/order"),
                &[("symbol", "BTCUSDT"), ("origClientOrderId", OURS2_WIRE)]
            ),
            (
                "signed",
                "POST".to_string(),
                url("/fapi/v1/algoOrder"),
                algo_stop_limit_params(OURS3_WIRE)
            ),
            sent("signed", "DELETE", &url("/fapi/v1/algoOrder"), &[("clientAlgoId", OURS3_WIRE)]),
            sent(
                "signed",
                "DELETE",
                &url("/fapi/v1/order"),
                &[("symbol", "BTCUSDT"), ("origClientOrderId", OURS3_WIRE)]
            ),
            sent(
                "requery",
                "GET",
                &url("/fapi/v1/order"),
                &[("symbol", "BTCUSDT"), ("origClientOrderId", LONG)]
            ),
            sent("requery", "GET", &url("/fapi/v1/algoOrder"), &[("clientAlgoId", LONG)]),
            (
                "signed",
                "POST".to_string(),
                url("/fapi/v1/algoOrder"),
                algo_stop_limit_params(&ours4_wire)
            ),
            sent("requery", "GET", &url("/fapi/v1/algoOrder"), &[("clientAlgoId", &ours4_wire)]),
            sent(
                "requery",
                "GET",
                &url("/fapi/v1/order"),
                &[("symbol", "BTCUSDT"), ("origClientOrderId", &ours4_wire)]
            ),
        ]
    );
}
