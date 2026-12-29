//! The SPOT modify (`VenueRestBinanceSpot::modify_order`): an atomic `POST /api/v3/order/cancelReplace`
//! under the SAME order client id, because binance spot has no in-place price modify. Before this
//! the spot lane took `VenueRest`'s default no-op, so a modify was ACCEPTED by the control door and
//! then silently did nothing at the venue (measured on the CI box, v0.1.60, demo account 3).
//!
//! Pinned here, with a scripted transport and no network:
//! * the wire shape (same order client id on both halves, `STOP_ON_FAILURE`, `ONLY_NEW`, a marked throwaway
//!   id for the cancel half) and the success event;
//! * EVERY failure answers with an explicit event, never an empty vec;
//! * the `-2021` case (cancel landed, replacement refused) is settled by asking the venue;
//! * the readers that must not mistake the cancel half for a cancel of the order: the stream
//!   mapper (unit-tested beside it) and `map_binance_history`.

use std::sync::Mutex;

use vike_binance::execution::rest::spot::VenueRestBinanceSpot;
use vike_binance::execution::resync::map_binance_history;
use vike_binance::refusals::RefusalBinanceOrder;
use vike_bridge_core::refusals::RefusalBridgeCoreOrder;
use vike_bridge_core::rest::VenueRest;
use vike_bridge_core::signer::Signer;
use vike_bridge_core::transport::{E_TIMEOUT_AMBIGUOUS, RestTransport, VenueApiError};
use vike_model::events::Event;
use vike_model::{OrderRequest, OrderType, SymbolProperties};
use vike_order_sessions::test_support::{key, table};

/// The `error` of the one `OrderModifyRejected` a modify answered with.
fn modify_error(events: &[Event]) -> Option<vike_errors::ErrorCode> {
    match events {
        [Event::OrderModifyRejected(r)] => r.error.map(vike_errors::NestedError::written),
        other => panic!("expected one OrderModifyRejected, got {other:?}"),
    }
}

/// The venue's own words, as a modify's refusal carries them.
fn said(words: &str) -> Option<vike_errors::ErrorCode> {
    RefusalBridgeCoreOrder::Said { words: words.into() }.checked_error()
}

use crate::time_in_force_gate::NullSigner;

type Touch = (String, String, Vec<(String, String)>);

/// Answers `POST .../cancelReplace` with `replace` and `GET .../order` with `status`, and records
/// every touch.
struct Script {
    replace: Result<serde_json::Value, VenueApiError>,
    status: Result<serde_json::Value, VenueApiError>,
    touched: Mutex<Vec<Touch>>,
}
impl RestTransport for Script {
    fn signed(
        &self,
        _base: &str,
        path: &str,
        method: &str,
        params: &[(&str, String)],
        _signer: &dyn Signer,
    ) -> Result<serde_json::Value, VenueApiError> {
        self.touched.lock().unwrap().push((
            method.to_string(),
            path.to_string(),
            params.iter().map(|(k, v)| (k.to_string(), v.clone())).collect(),
        ));
        match (method, path) {
            ("POST", "/api/v3/order/cancelReplace") => self.replace.clone(),
            ("GET", "/api/v3/order") => self.status.clone(),
            other => panic!("unexpected wire touch {other:?}"),
        }
    }
    vike_bridge_core::no_public_call!();
}

fn script(
    replace: Result<serde_json::Value, VenueApiError>,
    status: Result<serde_json::Value, VenueApiError>,
) -> Script {
    Script { replace, status, touched: Mutex::new(Vec::new()) }
}

fn err(code: i64, msg: &str) -> VenueApiError {
    VenueApiError { code, msg: msg.to_string(), http_status: None }
}

fn spot(transport: Script, link_id: Option<&str>) -> VenueRestBinanceSpot<NullSigner, Script> {
    VenueRestBinanceSpot {
        signer: NullSigner,
        transport,
        base_url: "https://unused.invalid".to_string(),
        symbol: "BTCUSDT".to_string(),
        properties: SymbolProperties { tick_size: 0.01, step_size: 0.0001, ..Default::default() },
        base_asset: "BTC".to_string(),
        link_id: link_id.map(str::to_string),
        sessions: vike_order_sessions::test_support::table(),
    }
}

/// The measured the CI box order: LIMIT BUY BTCUSDT 0.0001 @ 65700.
fn resting() -> OrderRequest {
    OrderRequest {
        order_client_id: key("vt0abc"),
        venue: vike_model::Venue::Binance,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 0.0001,
        order_type: OrderType::Limit,
        price: Some(65_700.0),
        ..Default::default()
    }
}

fn param<'a>(params: &'a [(String, String)], key: &str) -> Option<&'a str> {
    params.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

fn ok_replace(order_id: i64) -> serde_json::Value {
    serde_json::json!({
        "cancelResult": "SUCCESS",
        "newOrderResult": "SUCCESS",
        "cancelResponse": {"symbol": "BTCUSDT", "orderId": 1, "status": "CANCELED"},
        "newOrderResponse": {"symbol": "BTCUSDT", "orderId": order_id, "clientOrderId": "vt0abc"}
    })
}

#[test]
fn a_price_modify_is_one_cancel_replace_under_the_same_order_client_id() {
    let s = spot(script(Ok(ok_replace(77)), Ok(serde_json::json!({}))), None);
    let events = VenueRest::modify_order(&s, &resting(), &table(), None, Some(65_600.0));

    let touched = s.transport.touched.lock().unwrap().clone();
    assert_eq!(touched.len(), 1, "a clean success is ONE request: {touched:?}");
    let (method, path, p) = &touched[0];
    assert_eq!((method.as_str(), path.as_str()), ("POST", "/api/v3/order/cancelReplace"));
    assert_eq!(param(p, "symbol"), Some("BTCUSDT"));
    assert_eq!(param(p, "side"), Some("BUY"));
    assert_eq!(param(p, "type"), Some("LIMIT"));
    assert_eq!(param(p, "timeInForce"), Some("GTC"));
    assert_eq!(param(p, "price").and_then(|v| v.parse::<f64>().ok()), Some(65_600.0));
    assert_eq!(param(p, "quantity").and_then(|v| v.parse::<f64>().ok()), Some(0.0001));
    assert_eq!(param(p, "cancelReplaceMode"), Some("STOP_ON_FAILURE"));
    assert_eq!(param(p, "cancelRestrictions"), Some("ONLY_NEW"));
    assert_eq!(param(p, "cancelOrigClientOrderId"), Some("vt0abc"));
    assert_eq!(
        param(p, "newClientOrderId"),
        Some("vt0abc"),
        "the replacement keeps the order client id the registry, cancel path and reconcile key on"
    );
    let throwaway = param(p, "cancelNewClientOrderId").unwrap();
    assert_ne!(throwaway, "vt0abc");
    assert!(
        vike_binance::family::execution::order_map::is_replace_cancel_id(throwaway),
        "the cancel half is marked so its CANCELED report can be told from a real cancel"
    );

    assert_eq!(events.len(), 1, "{events:?}");
    match &events[0] {
        Event::OrderModified(m) => {
            assert_eq!(m.order_client_id, key("vt0abc"));
            assert_eq!(
                m.venue_order_id.as_ref().map(|v| v.as_str()),
                Some("77"),
                "the venue id is the NEW order's"
            );
            assert_eq!(m.new_price, Some(65_600.0));
            assert_eq!(m.new_qty, None);
        }
        other => panic!("expected OrderModified, got {other:?}"),
    }
}

/// The `OrderModified` carries the venue's `transactTime` of the replacement, read off the documented
/// `POST /api/v3/order/cancelReplace` answer (both halves succeeded); before this it went out as `0`
/// (seen on the demo host 2026-11-08, `take_profit_smoke`'s iceberg cancelReplace).
#[test]
fn the_modified_event_carries_the_replacements_transact_time() {
    let documented = serde_json::json!({
        "cancelResult": "SUCCESS",
        "newOrderResult": "SUCCESS",
        "cancelResponse": {
            "symbol": "BTCUSDT", "origClientOrderId": "vt0abc", "orderId": 9, "orderListId": -1,
            "clientOrderId": "vtrc-1", "transactTime": 1_684_804_350_068_i64, "price": "65700.00000000",
            "origQty": "0.00010000", "executedQty": "0.00000000", "cummulativeQuoteQty": "0.00000000",
            "status": "CANCELED", "timeInForce": "GTC", "type": "LIMIT", "side": "BUY",
            "selfTradePreventionMode": "NONE"
        },
        "newOrderResponse": {
            "symbol": "BTCUSDT", "orderId": 10, "orderListId": -1, "clientOrderId": "vt0abc",
            "transactTime": 1_652_928_801_803_i64, "price": "65600.00000000", "origQty": "0.00010000",
            "executedQty": "0.00000000", "cummulativeQuoteQty": "0.00000000", "status": "NEW",
            "timeInForce": "GTC", "type": "LIMIT", "side": "BUY", "workingTime": 1_652_928_801_803_i64,
            "fills": [], "selfTradePreventionMode": "NONE"
        }
    });
    let s = spot(script(Ok(documented), Ok(serde_json::json!({}))), None);
    let events = VenueRest::modify_order(&s, &resting(), &table(), None, Some(65_600.0));
    match &events[..] {
        [Event::OrderModified(m)] => {
            assert_eq!(m.venue_order_id.as_ref().map(|v| v.as_str()), Some("10"));
            assert_eq!(
                m.timestamp, 1_652_928_801_803,
                "the REPLACEMENT's stamp, not the cancel half's"
            );
        }
        other => panic!("expected one OrderModified, got {other:?}"),
    }
    // an answer without the field is stamped when it was received (owner 2026-11-12), never 0
    let before = vike_model::now_ms();
    let s = spot(script(Ok(ok_replace(77)), Ok(serde_json::json!({}))), None);
    let events = VenueRest::modify_order(&s, &resting(), &table(), None, Some(65_600.0));
    assert!(
        matches!(&events[..], [Event::OrderModified(m)] if m.timestamp >= before),
        "{events:?}"
    );
}

#[test]
fn a_quantity_modify_sends_the_new_total_and_keeps_the_price() {
    let s = spot(script(Ok(ok_replace(78)), Ok(serde_json::json!({}))), None);
    let events = VenueRest::modify_order(&s, &resting(), &table(), Some(0.0002), None);
    let touched = s.transport.touched.lock().unwrap().clone();
    let p = &touched[0].2;
    assert_eq!(param(p, "quantity").and_then(|v| v.parse::<f64>().ok()), Some(0.0002));
    assert_eq!(param(p, "price").and_then(|v| v.parse::<f64>().ok()), Some(65_700.0));
    assert!(matches!(&events[0], Event::OrderModified(m) if m.new_qty == Some(0.0002)));
}

#[test]
fn the_broker_prefix_is_applied_to_both_halves_ids() {
    let s = spot(script(Ok(ok_replace(79)), Ok(serde_json::json!({}))), Some("LNK"));
    let _ = VenueRest::modify_order(&s, &resting(), &table(), None, Some(65_600.0));
    let touched = s.transport.touched.lock().unwrap().clone();
    let p = &touched[0].2;
    assert_eq!(param(p, "cancelOrigClientOrderId"), Some("x-LNK-vt0abc"));
    assert_eq!(param(p, "newClientOrderId"), Some("x-LNK-vt0abc"));

    // an id the prefix would push past 35 went out bare, and both halves name it bare (never cut)
    let long = "wxyzWS00A307k3x9q2m7d1p4CSTP9R99";
    let s = spot(script(Ok(ok_replace(80)), Ok(serde_json::json!({}))), Some("LNK"));
    let order = OrderRequest { order_client_id: key(long), ..resting() };
    let _ = VenueRest::modify_order(&s, &order, &table(), None, Some(65_600.0));
    let touched = s.transport.touched.lock().unwrap().clone();
    let p = &touched[0].2;
    assert_eq!(param(p, "cancelOrigClientOrderId"), Some(long));
    assert_eq!(param(p, "newClientOrderId"), Some(long));
}

#[test]
fn a_non_limit_order_is_refused_loudly_without_touching_the_wire() {
    let s = spot(script(Ok(ok_replace(1)), Ok(serde_json::json!({}))), None);
    let mut o = resting();
    o.order_type = OrderType::Market;
    let events = VenueRest::modify_order(&s, &o, &table(), None, Some(65_600.0));
    assert!(s.transport.touched.lock().unwrap().is_empty());
    assert!(
        matches!(&events[..], [Event::OrderModifyRejected(r)] if r.order_client_id == key("vt0abc"))
    );
    assert_eq!(
        modify_error(&events),
        RefusalBinanceOrder::SpotModifyLimitOnly.checked_error(),
        "a capability binance spot lacks"
    );
}

#[test]
fn a_nonsense_price_or_quantity_is_refused_before_the_wire() {
    for (q, p) in [(Some(0.0), None), (Some(f64::NAN), None), (None, Some(0.0)), (None, Some(-1.0))]
    {
        let s = spot(script(Ok(ok_replace(1)), Ok(serde_json::json!({}))), None);
        let events = VenueRest::modify_order(&s, &resting(), &table(), q, p);
        assert!(s.transport.touched.lock().unwrap().is_empty(), "{q:?} {p:?}");
        assert_eq!(
            modify_error(&events),
            RefusalBinanceOrder::SpotModifyNotPositive.checked_error(),
            "not sent: {q:?} {p:?}"
        );
    }
}

#[test]
fn a_refusal_before_the_cancel_is_an_explicit_modify_rejected_and_asks_nothing_more() {
    // e.g. -1013 filter failure on the request itself: the order is untouched.
    let s = spot(
        script(Err(err(-1013, "Filter failure: PRICE_FILTER")), Ok(serde_json::json!({}))),
        None,
    );
    let events = VenueRest::modify_order(&s, &resting(), &table(), None, Some(65_600.0));
    assert_eq!(s.transport.touched.lock().unwrap().len(), 1, "no status query for a refusal");
    match &events[..] {
        [Event::OrderModifyRejected(r)] => assert_eq!(r.order_client_id, key("vt0abc")),
        other => panic!("expected one OrderModifyRejected, got {other:?}"),
    }
    // the venue's refusal, its words travelling
    assert_eq!(modify_error(&events), said("Filter failure: PRICE_FILTER"));
}

#[test]
fn a_failed_cancel_half_leaves_the_order_and_says_so() {
    // -2022: the cancel failed (here: the order has an execution, ONLY_NEW), nothing was placed.
    let live = serde_json::json!({
        "status": "PARTIALLY_FILLED", "orderId": 5, "price": "65700.00000000", "origQty": "0.00010000"
    });
    let s = spot(script(Err(err(-2022, "Order cancel-replace failed.")), Ok(live)), None);
    let events = VenueRest::modify_order(&s, &resting(), &table(), None, Some(65_600.0));
    assert_eq!(modify_error(&events), said("Order cancel-replace failed."), "the venue's no");
}

#[test]
fn a_refused_replacement_after_a_landed_cancel_reports_the_order_gone() {
    // -2021: the cancel landed, the replacement was refused. The stream's CANCELED for this id is
    // dropped on purpose, so THIS event is the only thing that terminates the order locally.
    let gone = serde_json::json!({"status": "CANCELED", "orderId": 5, "price": "65700.00000000",
                                  "updateTime": 1_794_161_615_502_i64});
    let s = spot(script(Err(err(-2021, "Order cancel-replace partially failed.")), Ok(gone)), None);
    let events = VenueRest::modify_order(&s, &resting(), &table(), None, Some(65_600.0));
    // The order is over and the venue refused its replacement: `Refused`, the error our own words and the venue's.
    let landed = RefusalBinanceOrder::ReplaceCancelLanded {
        cause: "Order cancel-replace partially failed.".into(),
    };
    match &events[..] {
        [Event::OrderCanceled(c)] => {
            assert_eq!(c.order_client_id, key("vt0abc"));
            assert_eq!(
                c.timestamp, 1_794_161_615_502,
                "the order read back's updateTime (owner 2026-11-12)"
            );
            assert_eq!(c.cause, vike_model::events::CancelCause::Refused);
            assert_eq!(c.error.map(vike_errors::NestedError::written), landed.checked_error());
            assert_eq!(
                landed.to_string(),
                "cancel-replace: the cancel landed, the replacement did not (Order cancel-replace partially \
                 failed.)",
                "the words its error renders"
            );
        }
        other => panic!("expected one OrderCanceled, got {other:?}"),
    }
}

/// The read-back that states no time, and the one the venue refuses as an unknown order (`-2013`), stamp
/// the end when it was read: never `0` (the owner's ruling of 2026-11-12). Each end carries its own refusal.
#[test]
fn an_order_gone_with_no_stated_time_is_stamped_when_it_was_read() {
    let before = vike_model::now_ms();
    let no_time = serde_json::json!({"status": "CANCELED", "orderId": 5});
    let cause = || "partially failed".to_string();
    for (status, why, words) in [
        (
            Ok(no_time),
            RefusalBinanceOrder::ReplaceCancelLanded { cause: cause() },
            "cancel-replace: the cancel landed, the replacement did not (partially failed)",
        ),
        (
            Err(err(-2013, "Order does not exist.")),
            RefusalBinanceOrder::ReplaceGone { cause: cause() },
            "cancel-replace: the order is gone at the venue (partially failed)",
        ),
    ] {
        let s = spot(script(Err(err(-2021, "partially failed")), status), None);
        let events = VenueRest::modify_order(&s, &resting(), &table(), None, Some(65_600.0));
        assert_eq!(why.to_string(), words);
        assert!(
            matches!(&events[..], [Event::OrderCanceled(c)] if c.timestamp >= before
                && c.cause == vike_model::events::CancelCause::Refused
                && c.error.map(vike_errors::NestedError::written) == why.checked_error()
                && why.checked_error().is_some()),
            "{events:?}"
        );
    }
}

#[test]
fn an_ambiguous_timeout_that_did_go_through_is_reported_as_modified() {
    let applied = serde_json::json!({
        "status": "NEW", "orderId": 91, "price": "65600.00000000", "origQty": "0.00010000",
        "updateTime": 1_794_161_615_434_i64
    });
    let s = spot(script(Err(err(E_TIMEOUT_AMBIGUOUS, "timeout")), Ok(applied)), None);
    let events = VenueRest::modify_order(&s, &resting(), &table(), None, Some(65_600.0));
    match &events[..] {
        [Event::OrderModified(m)] => {
            assert_eq!(m.venue_order_id.as_ref().map(|v| v.as_str()), Some("91"));
            assert_eq!(m.new_price, Some(65_600.0));
            assert_eq!(m.timestamp, 1_794_161_615_434, "the venue's updateTime of the replacement");
        }
        other => panic!("expected one OrderModified, got {other:?}"),
    }
}

#[test]
fn an_ambiguous_timeout_that_did_not_apply_is_a_modify_rejected() {
    let untouched = serde_json::json!({
        "status": "NEW", "orderId": 5, "price": "65700.00000000", "origQty": "0.00010000"
    });
    let s = spot(script(Err(err(E_TIMEOUT_AMBIGUOUS, "timeout")), Ok(untouched)), None);
    let events = VenueRest::modify_order(&s, &resting(), &table(), None, Some(65_600.0));
    // One read of the old terms cannot prove a replace in flight will not land: the venue's words, OUTCOME UNKNOWN.
    let unknown = RefusalBridgeCoreOrder::SaidOutcomeUnknown { words: "timeout".into() };
    assert_eq!(modify_error(&events), unknown.checked_error(), "outcome unknown: {events:?}");
}

/// `-1006`/`-1007` are "execution status UNKNOWN" (the transport hands them over as the body's own
/// code, e.g. on an HTTP 503), so they are the timeout sentinel's twin: the replace may have
/// happened, and the answer comes from asking the venue, never from the error alone.
#[test]
fn a_status_unknown_code_that_did_go_through_is_reported_as_modified() {
    for code in [-1006, -1007] {
        let applied = serde_json::json!({
            "status": "NEW", "orderId": 91, "price": "65600.00000000", "origQty": "0.00010000"
        });
        let s = spot(script(Err(err(code, "status unknown")), Ok(applied)), None);
        let events = VenueRest::modify_order(&s, &resting(), &table(), None, Some(65_600.0));
        assert_eq!(
            s.transport.touched.lock().unwrap().len(),
            2,
            "{code}: the order client id is re-queried"
        );
        match &events[..] {
            [Event::OrderModified(m)] => {
                assert_eq!(m.venue_order_id.as_ref().map(|v| v.as_str()), Some("91"))
            }
            other => panic!("{code}: expected one OrderModified, got {other:?}"),
        }
    }
}

#[test]
fn a_status_unknown_code_that_cancelled_the_order_reports_it_gone() {
    for code in [-1006, -1007] {
        let gone = serde_json::json!({"status": "CANCELED", "orderId": 5});
        let s = spot(script(Err(err(code, "status unknown")), Ok(gone)), None);
        let events = VenueRest::modify_order(&s, &resting(), &table(), None, Some(65_600.0));
        assert!(matches!(&events[..], [Event::OrderCanceled(_)]), "{code}: {events:?}");
    }
}

#[test]
fn a_status_unknown_code_that_did_not_apply_is_a_modify_rejected_after_the_requery() {
    for code in [-1006, -1007] {
        let untouched = serde_json::json!({
            "status": "NEW", "orderId": 5, "price": "65700.00000000", "origQty": "0.00010000"
        });
        let s = spot(script(Err(err(code, "status unknown")), Ok(untouched)), None);
        let events = VenueRest::modify_order(&s, &resting(), &table(), None, Some(65_600.0));
        assert_eq!(s.transport.touched.lock().unwrap().len(), 2, "{code}");
        let unknown = RefusalBridgeCoreOrder::SaidOutcomeUnknown { words: "status unknown".into() };
        assert_eq!(modify_error(&events), unknown.checked_error(), "{code}: outcome unknown");
    }
}

#[test]
fn an_unreadable_outcome_is_still_an_explicit_event() {
    let s = spot(
        script(Err(err(-2021, "partially failed")), Err(err(-1003, "too many requests"))),
        None,
    );
    let events = VenueRest::modify_order(&s, &resting(), &table(), None, Some(65_600.0));
    match &events[..] {
        [Event::OrderModifyRejected(r)] => {
            // names the doubt: "resync pending"
            let unread = RefusalBinanceOrder::ReplaceUnread {
                cause: "partially failed".into(),
                why: "too many requests".into(),
            };
            assert_eq!(
                r.error.map(vike_errors::NestedError::written),
                unread.checked_error(),
                "{r:?}"
            );
        }
        other => panic!("expected one OrderModifyRejected, got {other:?}"),
    }
}

/// The history replay lists the replaced order's CANCELED row beside its live successor under the
/// SAME order client id. Replaying that row would terminate a live, modified order.
#[test]
fn history_ignores_the_canceled_row_of_a_replaced_order_but_not_a_real_cancel() {
    let orders = serde_json::json!([
        {"orderId": 5, "clientOrderId": "vt0abc", "status": "CANCELED", "updateTime": 100},
        {"orderId": 9, "clientOrderId": "vt0abc", "status": "NEW", "updateTime": 100},
        {"orderId": 6, "clientOrderId": "vt0def", "status": "CANCELED", "updateTime": 101},
    ]);
    let events = map_binance_history(
        &orders,
        &serde_json::json!([]),
        vike_model::Venue::Binance,
        "BTCUSDT",
        None,
        &vike_order_sessions::test_support::table(),
    );
    let canceled: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            Event::OrderCanceled(c) => Some(c.order_client_id),
            _ => None,
        })
        .collect();
    assert_eq!(
        canceled,
        vike_order_sessions::test_support::keys(&["vt0def"]),
        "only the genuinely cancelled order replays as cancelled"
    );

    // ...and when the SUCCESSOR was itself cancelled, that newest incarnation does replay.
    let orders = serde_json::json!([
        {"orderId": 5, "clientOrderId": "vt0abc", "status": "CANCELED", "updateTime": 100},
        {"orderId": 9, "clientOrderId": "vt0abc", "status": "CANCELED", "updateTime": 200},
    ]);
    let events = map_binance_history(
        &orders,
        &serde_json::json!([]),
        vike_model::Venue::Binance,
        "BTCUSDT",
        None,
        &vike_order_sessions::test_support::table(),
    );
    assert_eq!(events.iter().filter(|e| matches!(e, Event::OrderCanceled(_))).count(), 1);
}
