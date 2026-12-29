//! Trigger-source submit-gate pins (offline, the binance `trigger_gate.rs` twin): a `trigger_by`
//! aster's fapi fork cannot express — Index, same gap as binance-perp's — yields the
//! emitter-split pair `[OrderSubmitted, OrderRejected]` and the wire is NEVER touched; this holds
//! on the perp submit AND per-order inside the native batch (denied orders are partitioned out of
//! the wire chunk; supported ones still batch — a Mark stop rides the wire with
//! `workingType=MARK_PRICE`). The mapped wire strings themselves are pinned crate-side in
//! `vike_binance::family::execution::order_map::trigger_table_tests`.

use std::assert_matches;
use std::sync::Mutex;

use vike_aster::execution::rest::perp::VenueRestAsterPerp;
use vike_bridge_core::execution_drive::assert_denied_pair;
use vike_bridge_core::refusals::RefusalBridgeCoreOrder;
use vike_bridge_core::rest::VenueRest;
use vike_bridge_core::signer::{PreparedRequest, Signer};
use vike_bridge_core::transport::{RestTransport, VenueApiError};
use vike_model::events::Event;
use vike_model::{OrderRequest, SymbolProperties, TriggerBy};
use vike_order_sessions::test_support::{key, table};

struct NullSigner;
impl Signer for NullSigner {
    fn prepare(&self, _p: &[(&str, String)], _m: &str, _path: &str) -> PreparedRequest {
        PreparedRequest::default()
    }
}

/// A transport that PANICS on any wire touch — proves the deny gate returns before the POST.
struct NoWire;
impl RestTransport for NoWire {
    fn signed(
        &self,
        _base: &str,
        path: &str,
        _method: &str,
        _params: &[(&str, String)],
        _signer: &dyn Signer,
    ) -> Result<serde_json::Value, VenueApiError> {
        panic!("denied trigger_by must never reach the wire (signed {path})");
    }
    vike_bridge_core::no_public_call!("denied trigger_by must never reach the wire");
}

/// Captures the signed params and acks every order — for the mixed-batch partition pin.
struct Capture {
    calls: Mutex<Vec<Vec<(String, String)>>>,
}
impl RestTransport for Capture {
    fn signed(
        &self,
        _base: &str,
        _path: &str,
        _method: &str,
        params: &[(&str, String)],
        _signer: &dyn Signer,
    ) -> Result<serde_json::Value, VenueApiError> {
        self.calls
            .lock()
            .unwrap()
            .push(params.iter().map(|(k, v)| (k.to_string(), v.clone())).collect());
        // a single order is acked by an object naming it, as the venue does: the array is a batch's
        let Some(n) = params
            .iter()
            .find(|(k, _)| *k == "batchOrders")
            .and_then(|(_, v)| serde_json::from_str::<serde_json::Value>(v).ok())
            .and_then(|v| v.as_array().map(Vec::len))
        else {
            return Ok(serde_json::json!({ "orderId": 1 }));
        };
        let acks: Vec<serde_json::Value> =
            (0..n).map(|i| serde_json::json!({ "orderId": i + 1 })).collect();
        Ok(serde_json::Value::Array(acks))
    }
    vike_bridge_core::no_public_call!(unreachable: "no public call in submit_batch");
}

fn client<T: RestTransport>(transport: T) -> VenueRestAsterPerp<NullSigner, T> {
    VenueRestAsterPerp {
        signer: NullSigner,
        transport,
        base_url: "https://unused.invalid".to_string(),
        symbol: "BTCUSDT".to_string(),
        properties: SymbolProperties::default(),
        leverage: 1.0,
        builder: None,
        sessions: vike_order_sessions::test_support::table(),
    }
}

// Per venue: `crates/bridges/binance/tests/offline/trigger_gate.rs`'s `stop_request` is this literal
// with `venue: "binance"`.
fn stop_request(order_client_id: &str, tb: Option<TriggerBy>) -> OrderRequest {
    OrderRequest {
        order_client_id: key(order_client_id),
        venue: vike_model::Venue::Aster,
        symbol: "BTCUSDT".into(),
        side: -1,
        qty: 0.01,
        order_type: vike_model::OrderType::Stop,
        trigger_price: Some(58000.0),
        reduce_only: true,
        trigger_by: tb,
        ..Default::default()
    }
}

#[test]
fn perp_submit_denies_index_without_touching_the_wire() {
    let client = client(NoWire);
    let events = VenueRest::submit_order(
        &client,
        &stop_request("c-index", Some(TriggerBy::Index)),
        &table(),
    );
    assert_denied_pair(&events, "c-index", &index_unsupported());
}

/// Aster's refusal of an `Index` trigger ("not supported on aster").
fn index_unsupported() -> RefusalBridgeCoreOrder {
    let (source, venue) = (format!("{:?}", TriggerBy::Index), "aster".into());
    RefusalBridgeCoreOrder::TriggerByUnsupported { source, venue }
}

/// A Mark stop passes the gate and rides the wire with `workingType=MARK_PRICE`; a None stop
/// rides with NO workingType at all (the byte-identical default).
#[test]
fn perp_submit_wires_mark_stop_and_default_stays_bare() {
    for (tb, want) in [(Some(TriggerBy::Mark), Some("MARK_PRICE")), (None, None)] {
        let c = client(Capture { calls: Mutex::new(Vec::new()) });
        let events = VenueRest::submit_order(&c, &stop_request("c-ok", tb), &table());
        assert_matches!(
            events.last(),
            Some(Event::OrderAccepted(_)),
            "stop must reach the wire and ack: {events:?}"
        );
        let calls = c.transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let got = calls[0].iter().find(|(k, _)| k == "workingType").map(|(_, v)| v.as_str());
        assert_eq!(got, want, "{tb:?}");
    }
}

/// The native batch partitions per order: the Index stop is denied and never enters the wire
/// chunk; the Mark stop still batches with its `workingType=MARK_PRICE`.
#[test]
fn perp_batch_partitions_denied_trigger_sources_out_of_the_chunk() {
    let c = client(Capture { calls: Mutex::new(Vec::new()) });
    let reqs = vec![
        stop_request("c-mark", Some(TriggerBy::Mark)),
        stop_request("c-index", Some(TriggerBy::Index)),
    ];
    let events = c.submit_batch(&reqs);
    // both Submitted; c-index Rejected; c-mark Accepted off the one-order chunk
    let index = index_unsupported().checked_error();
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::OrderRejected(r) if r.order_client_id == key("c-index")
        && r.error.map(vike_errors::NestedError::written) == index)),
        "{events:?}"
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::OrderAccepted(a) if a.order_client_id == key("c-mark"))),
        "{events:?}"
    );
    let calls = c.transport.calls.lock().unwrap();
    assert_eq!(calls.len(), 1, "ONE chunk, holding only the sendable order");
    let batch = calls[0].iter().find(|(k, _)| k == "batchOrders").map(|(_, v)| v.clone()).unwrap();
    assert!(batch.contains("MARK_PRICE"), "{batch}");
    assert!(!batch.contains("c-index"), "the denied order never entered the chunk: {batch}");
}
