//! A CANCEL or a MODIFY the engine sent is remembered until the venue answers it
//! (`Engine::unanswered_commands`), with the engine clock of its first send: what the core's watchdog rung for
//! unanswered commands reads. A side table: no snapshot or `state_hash` input moves.

use vike_execution::testing::{EngineBuilder, RecordingClient};
use vike_execution::{Engine, EventBus, EventBusOutbox, UnansweredCommand};
use vike_model::OrderRequest;
use vike_model::events::{
    CancelCause, Event, OrderAccepted, OrderCancelRejected, OrderCanceled, OrderModified,
    OrderModifyRejected, OrderSubmitted,
};
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;

/// An engine holding `c1` and `c2`, both resting ACCEPTED limits.
fn resting() -> Engine<RecordingClient<OrderSessions>> {
    let mut e = EngineBuilder::default().build();
    for order_client_id in ["c1", "c2"] {
        let req = OrderRequest {
            order_client_id: key(order_client_id),
            venue: vike_model::Venue::Sim,
            symbol: "BTCUSDT".into(),
            side: 1,
            qty: 1.0,
            price: Some(66_000.0),
            timestamp: 1,
            ..Default::default()
        };
        e.submit_order(&req, 0, &mut EventBusOutbox::default());
        let mut bus = EventBus::new();
        bus.publish(
            Event::OrderSubmitted(OrderSubmitted {
                order_client_id: key(order_client_id),
                timestamp: 0,
            }),
            &mut e,
        );
        bus.publish(
            Event::OrderAccepted(OrderAccepted {
                order_client_id: key(order_client_id),
                venue_order_id: Some(format!("v-{order_client_id}").into()),
                timestamp: 1,
            }),
            &mut e,
        );
    }
    e
}

fn unanswered(e: &Engine<RecordingClient<OrderSessions>>) -> Vec<(String, UnansweredCommand, i64)> {
    let mut all: Vec<_> = e
        .unanswered_commands()
        .map(|(c, command, at)| {
            (vike_order_sessions::test_support::name(c).to_string(), command, at)
        })
        .collect();
    all.sort_by(|a, b| a.0.cmp(&b.0));
    all
}

#[test]
fn a_cancel_is_unanswered_until_the_venue_cancels_or_refuses_it_and_a_repeat_keeps_its_first_clock()
{
    let mut e = resting();
    assert!(unanswered(&e).is_empty(), "nothing sent yet");
    e.now_ms = 10;
    assert!(e.cancel_order(key("c1")));
    e.now_ms = 20;
    assert!(e.cancel_order(key("c1")), "the dead-man repeats its sweep");
    assert_eq!(unanswered(&e), [("c1".to_string(), UnansweredCommand::Cancel, 10)]);

    EventBus::new().publish(
        Event::OrderCancelRejected(OrderCancelRejected {
            order_client_id: key("c1"),
            timestamp: 21,
            error: None,
        }),
        &mut e,
    );
    assert!(unanswered(&e).is_empty(), "a refusal answers the cancel");

    e.now_ms = 30;
    e.cancel_order_batch_with_intent(
        &[key("c1"), key("c2")],
        vike_model::OrderCancelIntent::RiskOff,
        CancelCause::User,
    );
    EventBus::new().publish(
        Event::OrderCanceled(OrderCanceled {
            order_client_id: key("c2"),
            timestamp: 31,
            error: None,
            cause: CancelCause::Venue,
            filled_qty: None,
        }),
        &mut e,
    );
    assert_eq!(
        unanswered(&e),
        [("c1".to_string(), UnansweredCommand::Cancel, 30)],
        "the cancel of c2 was answered, the cancel of c1 was not"
    );
    e.forget_unanswered(&key("c1"), UnansweredCommand::Cancel);
    assert!(unanswered(&e).is_empty());
}

#[test]
fn a_modify_is_unanswered_until_the_venue_modifies_or_refuses_it() {
    let mut e = resting();
    e.modify_order(key("c1"), None, Some(67_000.0), 5, &mut EventBusOutbox::default());
    e.modify_order(key("c2"), Some(0.5), None, 6, &mut EventBusOutbox::default());
    assert_eq!(
        unanswered(&e),
        [
            ("c1".to_string(), UnansweredCommand::Modify, 5),
            ("c2".to_string(), UnansweredCommand::Modify, 6)
        ]
    );
    let mut bus = EventBus::new();
    bus.publish(
        Event::OrderModified(OrderModified {
            order_client_id: key("c1"),
            venue_order_id: None,
            new_qty: None,
            new_price: Some(67_000.0),
            new_trigger_price: None,
            timestamp: 7,
        }),
        &mut e,
    );
    bus.publish(
        Event::OrderModifyRejected(OrderModifyRejected {
            order_client_id: key("c2"),
            timestamp: 8,
            denial: None,
            error: None,
        }),
        &mut e,
    );
    assert!(unanswered(&e).is_empty(), "both answered: {:?}", unanswered(&e));
}
