//! `cancel_event`'s mapping of a cancel outcome to its canonical event: never a swallowed failure.

use super::{ExecutionClientActorCancelOutcome, cancel_event};
use vike_model::events::Event;
use vike_order_sessions::test_support::key;

#[test]
fn confirmed_cancel_maps_to_terminal_order_canceled() {
    match cancel_event(key("c1"), ExecutionClientActorCancelOutcome::Canceled) {
        Event::OrderCanceled(e) => assert_eq!(e.order_client_id, key("c1")),
        other => panic!("expected OrderCanceled, got {other:?}"),
    }
}

#[test]
fn failed_cancel_maps_to_nonterminal_reject_with_reason() {
    let not_sent = vike_model::RefusalOrderId::NotSent;
    let why = crate::refusals::RefusalBridgeCoreOrder::Said { words: "venue down".to_string() };
    match cancel_event(
        key("c1"),
        ExecutionClientActorCancelOutcome::Rejected(Box::new(why), not_sent),
    ) {
        Event::OrderCancelRejected(e) => {
            assert_eq!(e.order_client_id, key("c1"));
            let said = crate::refusals::RefusalBridgeCoreOrder::Said { words: "venue down".into() };
            assert!(e.error.is_some(), "a typed refusal carries its error");
            assert_eq!(e.error.map(vike_errors::NestedError::written), said.checked_error());
        }
        other => panic!("expected OrderCancelRejected, got {other:?}"),
    }
    // a refusal with no error (a venue's words) travels with no error (and, since the 4c step, no words)
    let words =
        crate::transport::VenueApiError { code: 0, msg: "venue down".into(), http_status: None };
    let untyped = crate::refusals::VenueFailure::from(words);
    match cancel_event(
        key("c1"),
        ExecutionClientActorCancelOutcome::Rejected(Box::new(untyped), not_sent),
    ) {
        Event::OrderCancelRejected(e) => {
            assert_eq!((e.order_client_id, e.error), (key("c1"), None));
        }
        other => panic!("expected OrderCancelRejected, got {other:?}"),
    }
}
