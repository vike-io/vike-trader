//! The active order-status confirm (`VenueRest::confirm_order`, the body behind
//! `ExecutionClientActor::with_confirm`), offline: a stub transport answers the by-order-client-id `GET .../order`.
//! found -> `OrderAccepted` with the venue id (read by STATUS: a CANCELED order is not a live one);
//! -2013 -> the "venue confirms absent" `OrderRejected`, only once the exec thread finished
//! dispatching the order client id; a failed query -> NOTHING (never an id-less accept, never a terminal). Aster stamps no
//! order client id prefix (even with a builder pair configured), so the bare id is the `origClientOrderId`.
//! NO socket: the transport is a stub, and the only order-capable aster keys are LIVE (mainnet) ones.

use std::sync::{Arc, Mutex};

use vike_aster::execution::rest::perp::VenueRestAsterPerp;
use vike_aster::execution::rest::spot::VenueRestAsterSpot;
use vike_bridge_core::confirm::{ConfirmByOrderClientId, DispatchLedger, confirm_closure};
use vike_bridge_core::rest::VenueRest;
use vike_bridge_core::signer::Signer;
use vike_bridge_core::transport::{E_TIMEOUT_AMBIGUOUS, RestTransport, VenueApiError};
use vike_model::SymbolProperties;
use vike_model::events::Event;
use vike_order_sessions::test_support::{key, table};

use vike_bridge_core::signer::PreparedRequest;

struct NullSigner;
impl Signer for NullSigner {
    fn prepare(&self, _p: &[(&str, String)], _m: &str, _path: &str) -> PreparedRequest {
        PreparedRequest::default()
    }
}

/// Answers only `GET .../order`, recording `(path, origClientOrderId)`; anything else panics.
struct LookupStub {
    answer: Result<serde_json::Value, i64>,
    seen: Mutex<Vec<(String, String)>>,
}
impl LookupStub {
    fn new(answer: Result<serde_json::Value, i64>) -> Self {
        Self { answer, seen: Mutex::new(Vec::new()) }
    }
}
impl RestTransport for LookupStub {
    fn signed(
        &self,
        _base: &str,
        path: &str,
        method: &str,
        params: &[(&str, String)],
        _signer: &dyn Signer,
    ) -> Result<serde_json::Value, VenueApiError> {
        assert!(method.eq_ignore_ascii_case("GET") && path.ends_with("/order"), "{method} {path}");
        let orig = params.iter().find(|(k, _)| *k == "origClientOrderId").unwrap().1.clone();
        self.seen.lock().unwrap().push((path.to_string(), orig));
        self.answer.clone().map_err(|code| VenueApiError {
            code,
            msg: "stub".into(),
            http_status: None,
        })
    }
    vike_bridge_core::no_public_call!();
}

fn perp(
    stub: LookupStub,
    builder: Option<(String, String)>,
) -> VenueRestAsterPerp<NullSigner, LookupStub> {
    VenueRestAsterPerp {
        builder,
        signer: NullSigner,
        transport: stub,
        base_url: "https://stub".into(),
        symbol: "BTCUSDT".into(),
        properties: SymbolProperties::default(),
        leverage: 2.0,
        sessions: vike_order_sessions::test_support::table(),
    }
}

fn spot(stub: LookupStub) -> VenueRestAsterSpot<NullSigner, LookupStub> {
    VenueRestAsterSpot {
        builder: None,
        signer: NullSigner,
        transport: stub,
        base_url: "https://stub".into(),
        symbol: "BTCUSDT".into(),
        properties: SymbolProperties::default(),
        base_asset: "BTC".into(),
        sessions: vike_order_sessions::test_support::table(),
    }
}

fn found() -> LookupStub {
    LookupStub::new(Ok(serde_json::json!({"orderId": 777, "status": "NEW"})))
}

fn only(events: Vec<Event>) -> Event {
    assert_eq!(events.len(), 1, "{events:?}");
    events.into_iter().next().unwrap()
}

#[test]
fn perp_confirm_found_is_accepted_with_the_venue_id_and_hits_fapi_order() {
    let c = perp(found(), None);
    match only(c.confirm_order(key("c1"), &table(), 5)) {
        Event::OrderAccepted(a) => {
            assert_eq!(a.order_client_id, key("c1"));
            assert_eq!(a.venue_order_id.as_ref().map(|v| v.as_str()), Some("777"));
            assert_eq!(a.timestamp, 5);
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(
        *c.transport.seen.lock().unwrap(),
        vec![("/fapi/v3/order".to_string(), "c1".to_string())]
    );
}

#[test]
fn perp_confirm_absent_is_the_venue_confirms_absent_reject() {
    let c = perp(LookupStub::new(Err(-2013)), None);
    match only(c.confirm_order(key("c2"), &table(), 5)) {
        Event::OrderRejected(r) => {
            assert_eq!(r.order_client_id, key("c2"));
            assert_eq!(
                r.error.map(vike_errors::NestedError::written),
                vike_bridge_core::refusals::RefusalBridgeCoreOrder::SubmitAbsent.checked_error()
            );
        }
        other => panic!("{other:?}"),
    }
}

/// A FAILED query says nothing about the order: no id-less accept, no terminal.
#[test]
fn perp_confirm_failed_query_emits_nothing() {
    for code in [E_TIMEOUT_AMBIGUOUS, -2015, -1022, 418, 429, 503] {
        let c = perp(LookupStub::new(Err(code)), None);
        assert!(c.confirm_order(key("c3"), &table(), 5).is_empty(), "code {code}");
    }
}

/// Aster sends the bare order client id even when a builder pair is configured.
#[test]
fn perp_confirm_sends_the_bare_order_client_id() {
    let c = perp(found(), Some(("0xbuilder".into(), "0.001".into())));
    only(c.confirm_order(key("c4"), &table(), 5));
    assert_eq!(c.transport.seen.lock().unwrap()[0].1, "c4");
}

#[test]
fn spot_confirm_hits_api_order_found_and_absent() {
    let c = spot(found());
    assert!(matches!(only(c.confirm_order(key("s1"), &table(), 5)), Event::OrderAccepted(_)));
    assert_eq!(c.transport.seen.lock().unwrap()[0].0, "/api/v3/order");
    let c = spot(LookupStub::new(Err(-2013)));
    assert!(matches!(only(c.confirm_order(key("s2"), &table(), 5)), Event::OrderRejected(_)));
}

/// The read-back of a cancel whose answer was lost (decision 0303) states the found `CANCELED`'s `executedQty`, as the
/// `DELETE` answer would have, spot and perp; a zero states none.
#[test]
fn a_found_canceled_states_its_executed_qty() {
    let stated = |executed: &str| -> Vec<Option<f64>> {
        let answer = || {
            LookupStub::new(Ok(serde_json::json!(
                {"orderId": 9, "status": "CANCELED", "executedQty": executed}
            )))
        };
        let perp = perp(answer(), None).confirm_order(key("s"), &table(), 5);
        let spot = spot(answer()).confirm_order(key("s"), &table(), 5);
        perp.iter()
            .chain(&spot)
            .filter_map(|e| match e {
                Event::OrderCanceled(c) => Some(c.filled_qty),
                _ => None,
            })
            .collect()
    };
    assert_eq!(stated("5"), [Some(5.0), Some(5.0)]);
    assert_eq!(stated("0"), [None, None]);
}

/// A found order is read by STATUS (a CANCELED order is `Accepted` then `Canceled`, a REJECTED one
/// only `Rejected`), and `-2013` is only trusted once the order client id's submit was dispatched.
#[test]
fn spot_confirm_reads_status_and_trusts_absent_only_after_dispatch() {
    let status = |w: &str| LookupStub::new(Ok(serde_json::json!({"orderId": 9, "status": w})));
    let kinds = |w: &str| -> Vec<bool> {
        spot(status(w))
            .confirm_order(key("s3"), &table(), 5)
            .iter()
            .map(|e| matches!(e, Event::OrderAccepted(_)))
            .collect()
    };
    assert_eq!(kinds("NEW"), [true]);
    assert_eq!(kinds("PENDING_CANCEL"), [true], "live, as recon reads it");
    assert_eq!(kinds("CANCELED"), [true, false]);
    assert_eq!(kinds("EXPIRED_IN_MATCH"), [true, false]);
    assert_eq!(kinds("REJECTED"), [false]);

    let ledger = Arc::new(DispatchLedger::default());
    let confirm = confirm_closure(spot(LookupStub::new(Err(-2013))), ledger.clone(), |_| true);
    assert!(confirm(key("q1"), &table()).is_empty(), "still queued: absent proves nothing");
    ledger.mark(key("q2"));
    assert!(matches!(confirm(key("q2"), &table())[..], [Event::OrderRejected(_)]));
    assert!(
        spot(LookupStub::new(Err(-2013))).confirm_when(key("q3"), &table(), 5, false).is_empty()
    );
}
