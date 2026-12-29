//! A failed cancel through the shared `ExecutionClientRest` (Binance/Bybit/OKX/Deribit) must surface as
//! an `OrderCancelRejected` event, not vanish into the write-only `last_cancel_error` field.

use vike_bridge_core::rest::{ExecutionClientRest, VenueRest};
use vike_bridge_core::transport::VenueApiError;
use vike_execution::ExecutionClient;
use vike_model::events::Event;
use vike_model::orders::client_id::OrderIdKey;
use vike_model::{OrderCancelIntent, OrderRequest};
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::{key, keys, table};

/// A `VenueRest` whose cancel always fails with a venue error (e.g. venue down, not the benign
/// "unknown order" case which venues already swallow as idempotent success).
struct FailingCancelRest;

impl VenueRest for FailingCancelRest {
    fn submit_order(&self, _request: &OrderRequest, _: &OrderSessions) -> Vec<Event> {
        Vec::new()
    }
    fn cancel_order_typed(
        &self,
        _: OrderIdKey,
        _: &OrderSessions,
    ) -> Result<vike_bridge_core::rest::OrderCancelAck, vike_bridge_core::refusals::VenueFailure>
    {
        Err(VenueApiError { code: -1001, msg: "venue unavailable".into(), http_status: None }
            .into())
    }
}

#[test]
fn failed_cancel_emits_order_cancel_rejected() {
    let mut client = ExecutionClientRest::new(FailingCancelRest);

    client.cancel(key("c1"), &table(), OrderCancelIntent::Unspecified).unwrap();

    match client.poll_events() {
        Some(Event::OrderCancelRejected(r)) => {
            assert_eq!(r.order_client_id, key("c1"));
            // the venue's words, carried by the error alone
            let said = vike_bridge_core::refusals::RefusalBridgeCoreOrder::Said {
                words: "venue unavailable".into(),
            };
            assert_eq!(
                r.error.map(vike_errors::NestedError::written),
                said.checked_error(),
                "carries the venue reason"
            );
            assert!(r.error.is_some());
        }
        other => panic!("expected OrderCancelRejected, got {other:?}"),
    }
}

#[test]
fn failed_cancel_batch_emits_reject_per_order() {
    let mut client = ExecutionClientRest::new(FailingCancelRest);

    client.cancel_batch(&keys(&["c1", "c2"]), &table(), OrderCancelIntent::Unspecified).unwrap();

    let mut rejected: Vec<OrderIdKey> = Vec::new();
    while let Some(event) = client.poll_events() {
        match event {
            Event::OrderCancelRejected(r) => rejected.push(r.order_client_id),
            other => panic!("expected only OrderCancelRejected, got {other:?}"),
        }
    }
    assert_eq!(rejected, keys(&["c1", "c2"]));
}
