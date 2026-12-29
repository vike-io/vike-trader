//! Cancel INTENT plumbing at the engine level — [`vike_model::OrderCancelIntent`] travelling from an
//! `Engine` cancel verb down to the venue client, unchanged and never guessed at.
//!
//! The engine does nothing with the intent, on purpose; the property is that the classification
//! ARRIVES. A venue that meters its cancels (Polymarket's per-signer cancel bucket, the reason this
//! seam exists) can hold routine churn back only if it is still distinguishable at the adapter; a
//! verb dropping the intent would hand every venue `Unspecified`: safe, but with the protection
//! disarmed and nothing failing.
//!
//! The other half: the one plain cancel verb (`cancel_order`) means
//! [`vike_model::OrderCancelIntent::Unspecified`], the flatten-safe value no venue may shed.
//!
//! Beside the intent travels the CAUSE the cancel is sent for ([`vike_model::events::CancelCause`]) and the core's
//! number of the order: both reach the client's numbered door, the only one a client that answers its own cancels
//! (the paper book, the gateway lease) reads them from.

use vike_execution::testing::{EngineBuilder, RecordingClient, resting_limit};
use vike_execution::{Engine, EventBus, EventBusOutbox, OrderCoreId, OrderSlab};
use vike_model::OrderCancelIntent;
use vike_model::Venue;
use vike_model::events::{CancelCause, Event, OrderAccepted, OrderCanceled, OrderSubmitted};
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;

fn engine() -> Engine<RecordingClient<OrderSessions>> {
    EngineBuilder { venue: Venue::Binance, ..Default::default() }.build()
}

/// Rest `order_client_ids` ACCEPTED through the real emitter split (`OrderSubmitted` at submit, then the venue
/// ack): a cancel verb only reaches the client for a LIVE order.
fn engine_with_resting(order_client_ids: &[&str]) -> Engine<RecordingClient<OrderSessions>> {
    let mut engine_under_test = engine();
    let mut bus = EventBus::new();
    let mut outbox = EventBusOutbox::default();
    for order_client_id in order_client_ids {
        engine_under_test.submit_order(&resting_limit(key(order_client_id)), 1, &mut outbox);
        bus.publish(
            Event::OrderSubmitted(OrderSubmitted {
                order_client_id: vike_order_sessions::test_support::key(order_client_id),
                timestamp: 1,
            }),
            &mut engine_under_test,
        );
        bus.publish(
            Event::OrderAccepted(OrderAccepted {
                order_client_id: vike_order_sessions::test_support::key(order_client_id),
                venue_order_id: None,
                timestamp: 1,
            }),
            &mut engine_under_test,
        );
        assert!(
            engine_under_test
                .registry
                .contains_key(&vike_order_sessions::test_support::key(order_client_id)),
            "fixture: {order_client_id} must be resting, or every assertion below passes vacuously"
        );
    }
    // The submits are done; only cancels are recorded from here on.
    engine_under_test.client.cancel_intents.clear();
    engine_under_test
}

/// The one-cancel expectation, spelled once.
fn recorded(order_client_id: &str, intent: OrderCancelIntent) -> Vec<(String, OrderCancelIntent)> {
    vec![(order_client_id.to_string(), intent)]
}

/// The one-cancel expectation of the numbered door, spelled once.
fn caused(
    order_client_id: &str,
    intent: OrderCancelIntent,
    cause: CancelCause,
) -> Vec<(String, OrderCancelIntent, CancelCause)> {
    vec![(order_client_id.to_string(), intent, cause)]
}

/// Rest `order_client_id` ACCEPTED in `engine` as [`engine_with_resting`] does, under a number a core gave it: the
/// number.
fn rest_numbered(
    engine: &mut Engine<RecordingClient<OrderSessions>>,
    order_client_id: &str,
) -> OrderCoreId {
    let number = OrderSlab::default().insert(());
    let order = key(order_client_id);
    engine.submit_order_as(
        &resting_limit(key(order_client_id)),
        Some(number),
        1,
        &mut EventBusOutbox::default(),
    );
    let mut bus = EventBus::new();
    bus.publish(
        Event::OrderSubmitted(OrderSubmitted { order_client_id: order, timestamp: 1 }),
        &mut *engine,
    );
    bus.publish(
        Event::OrderAccepted(OrderAccepted {
            order_client_id: order,
            venue_order_id: None,
            timestamp: 1,
        }),
        &mut *engine,
    );
    assert_eq!(engine.registry.number_of(&order), Some(number), "fixture: the number is held");
    number
}

/// The cause a cancel is sent for reaches the client's NUMBERED door on every verb, unchanged, beside the intent;
/// the plain verb sends `User`, as it sends `Unspecified`. One engine per verb
/// (`a_classified_cancel_reaches_the_client_unchanged`'s reason).
#[test]
fn a_cancels_cause_reaches_the_numbered_client_door_on_every_verb() {
    let (unspecified, routine) = (OrderCancelIntent::Unspecified, OrderCancelIntent::Routine);
    let mut plain = engine_with_resting(&["u1"]);
    plain.cancel_order(key("u1"));
    assert_eq!(plain.client.cancel_causes, caused("u1", unspecified, CancelCause::User));

    let mut one = engine_with_resting(&["o1"]);
    one.cancel_order_with_intent(key("o1"), unspecified, CancelCause::Oco);
    assert_eq!(one.client.cancel_causes, caused("o1", unspecified, CancelCause::Oco));

    let mut batch = engine_with_resting(&["b1"]);
    batch.cancel_order_batch_with_intent(&[key("b1")], routine, CancelCause::Rebalance);
    assert_eq!(batch.client.cancel_causes, caused("b1", routine, CancelCause::Rebalance));

    let mut mass = engine_with_resting(&["m1"]);
    mass.mass_cancel_with_intent(OrderCancelIntent::RiskOff, CancelCause::Ouo);
    assert_eq!(
        mass.client.cancel_causes,
        caused("m1", OrderCancelIntent::RiskOff, CancelCause::Ouo)
    );

    let mut numbered = engine_with_resting(&[]);
    let number = rest_numbered(&mut numbered, "n1");
    assert!(numbered.cancel_order_numbered(number, routine, CancelCause::Rebalance));
    assert_eq!(numbered.client.cancel_causes, caused("n1", routine, CancelCause::Rebalance));
    assert_eq!(numbered.client.cancel_numbers, [Some(number)]);
}

/// A cancel by the order's KEY hands the client the number its registry holds for the order (`None` for one no core
/// numbered), one order or a batch, so an in-process book takes the order out by it; a terminal order is sent
/// nothing, by its key or by its number.
#[test]
fn a_cancel_by_key_hands_the_client_the_registrys_number() {
    let unspecified = OrderCancelIntent::Unspecified;
    let mut engine = engine_with_resting(&["plain"]);
    let number = rest_numbered(&mut engine, "numbered");
    assert!(engine.cancel_order_with_intent(key("numbered"), unspecified, CancelCause::Oco));
    assert!(engine.cancel_order_with_intent(key("plain"), unspecified, CancelCause::Oco));
    engine.cancel_order_batch_with_intent(
        &[key("plain"), key("numbered")],
        OrderCancelIntent::RiskOff,
        CancelCause::User,
    );
    assert_eq!(engine.client.cancel_numbers, [Some(number), None, None, Some(number)]);

    EventBus::new().publish(
        Event::OrderCanceled(OrderCanceled {
            order_client_id: key("numbered"),
            timestamp: 2,
            error: None,
            cause: CancelCause::Venue,
            filled_qty: None,
        }),
        &mut engine,
    );
    assert!(!engine.cancel_order_with_intent(key("numbered"), unspecified, CancelCause::Oco));
    assert!(!engine.cancel_order_numbered(number, unspecified, CancelCause::Oco));
    assert_eq!(engine.client.cancel_causes.len(), 4, "an ended order is sent no cancel");
}

/// The one plain cancel verb, `cancel_order`, means "unclassified", which every venue must treat
/// as a flatten. (The batch and mass verbs take the intent as an argument; there is no plain twin.)
#[test]
fn the_unclassified_verb_still_sends_the_flatten_safe_default() {
    let mut one = engine_with_resting(&["c1"]);
    one.cancel_order(key("c1"));
    assert_eq!(
        one.client.cancel_intents,
        recorded("c1", OrderCancelIntent::Unspecified),
        "an unnamed intent must be Unspecified — never Routine, which a venue may shed"
    );
}

/// A caller that CAN classify reaches the client with the classification intact, on all three
/// verbs. `mass_cancel_with_intent` matters most: it is how "get me out" is spelled.
///
/// ⚠ One engine PER VERB, not one engine driven three times: a cancel is fire-and-forget and never
/// mutates status (the venue owns the terminal), so an already-cancelled order is still LIVE to a
/// later `mass_cancel_with_intent` and would be swept again. A shared engine would make these
/// assertions about that re-sweep rather than about the verb under test.
#[test]
fn a_classified_cancel_reaches_the_client_unchanged() {
    let mut one = engine_with_resting(&["r1"]);
    one.cancel_order_with_intent(key("r1"), OrderCancelIntent::Routine, CancelCause::User);
    assert_eq!(
        one.client.cancel_intents,
        recorded("r1", OrderCancelIntent::Routine),
        "the intent must survive every hop from verb to venue client"
    );

    let mut batch = engine_with_resting(&["r2"]);
    batch.cancel_order_batch_with_intent(
        &[key("r2")],
        OrderCancelIntent::Routine,
        CancelCause::User,
    );
    assert_eq!(batch.client.cancel_intents, recorded("r2", OrderCancelIntent::Routine));

    let mut mass = engine_with_resting(&["r3"]);
    mass.mass_cancel_with_intent(OrderCancelIntent::RiskOff, CancelCause::User);
    assert_eq!(mass.client.cancel_intents, recorded("r3", OrderCancelIntent::RiskOff));
}

/// Both single-order verbs answer whether the cancel was ISSUED: `true` for a live order (and the client
/// heard it), `false` for the no-op of an order client id this registry does not hold, so a caller that must not
/// lose track of a resting order can tell the two apart.
#[test]
fn a_cancel_says_whether_it_was_issued() {
    let mut engine = engine_with_resting(&["live"]);
    let risk_off = OrderCancelIntent::RiskOff;
    assert!(engine.cancel_order(key("live")));
    assert!(engine.cancel_order_with_intent(key("live"), risk_off, CancelCause::User));
    assert_eq!(engine.client.cancel_intents.len(), 2, "both issued cancels reached the client");

    assert!(!engine.cancel_order(key("never-existed")));
    assert!(!engine.cancel_order_with_intent(key("never-existed"), risk_off, CancelCause::User));
    assert_eq!(engine.client.cancel_intents.len(), 2, "the no-ops reached no client");
}

/// The terminal guard is unchanged by the intent: an unknown order client id still reaches no client at all,
/// so a classification can never resurrect a cancel the engine would have suppressed.
#[test]
fn an_unknown_order_client_id_still_reaches_no_client_however_it_is_classified() {
    let mut engine = engine_with_resting(&["known"]);
    let (risk_off, routine) = (OrderCancelIntent::RiskOff, OrderCancelIntent::Routine);
    engine.cancel_order_with_intent(key("never-existed"), risk_off, CancelCause::Oco);
    engine.cancel_order_batch_with_intent(&[key("also-not-real")], routine, CancelCause::Oco);
    assert!(
        engine.client.cancel_intents.is_empty() && engine.client.cancel_causes.is_empty(),
        "is_live still gates the cancel path: {:?}",
        engine.client.cancel_intents
    );
}
