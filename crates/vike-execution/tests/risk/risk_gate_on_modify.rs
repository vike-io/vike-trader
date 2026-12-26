//! The MODIFY path is risk-gated: every per-order ceiling (`max_notional_per_order`, the `policy`
//! ceiling; `max_total_exposure`; the halt/reduce-only trading state) judges
//! `Engine::modify_order` too. Otherwise the attack from either remote write surface is
//! two commands: rest a SMALL, in-cap order, then modify it up.
//!
//! The tests drive the REAL `Engine` through the REAL `RiskGate` and assert on what
//! reached the venue (`RecordingClient::modifies`), so a gate that is called but ignored fails as
//! loudly as one that is never called.

use vike_execution::testing::RecordingClient;
use vike_execution::{Engine, EventBus, EventBusOutbox};
use vike_model::OrderClientId;
use vike_model::OrderRequest;
use vike_model::RiskLimits;
use vike_model::events::{Event, OrderAccepted, OrderSubmitted};
use vike_model::test_support::key;

use vike_execution::testing::EngineBuilder;

use crate::partial_fill_modify_accounting::modify_rejection;

fn oid(text: &str) -> OrderClientId {
    OrderClientId::new(text)
}

/// Cap the per-order notional at 250 — the same shape `RiskLimits::from_max_notional` builds from
/// the `policy.order_value_max` row.
fn engine_capped_at(max_notional: f64) -> Engine<RecordingClient> {
    EngineBuilder {
        limits: RiskLimits { max_notional_per_order: Some(max_notional), ..RiskLimits::new() },
        ..Default::default()
    }
    .build()
}

fn limit_buy(order_client_id: &str, qty: f64, price: f64) -> OrderRequest {
    OrderRequest {
        order_client_id: key(order_client_id),
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty,
        order_type: vike_model::OrderType::Limit,
        price: Some(price),
        timestamp: 1,
        ..Default::default()
    }
}

/// Submit `req` and drive it to ACCEPTED, so it is `is_modifiable()` and the modify path is
/// actually reachable (a SUBMITTED or terminal order is a documented no-op).
fn rest_an_accepted_order(e: &mut Engine<RecordingClient>, req: &OrderRequest) {
    let mut outbox = EventBusOutbox::default();
    e.submit_order(req, 0, &mut outbox);
    assert_eq!(
        e.client.submissions.len(),
        1,
        "precondition: the in-cap order must itself be admitted, or the test proves nothing"
    );
    // The emitter split: OrderSubmitted at submit, then the venue ack, so the order rests ACCEPTED.
    let order_client_id = req.order_client_id;
    let mut bus = EventBus::new();
    bus.publish(Event::OrderSubmitted(OrderSubmitted { order_client_id, timestamp: 0 }), e);
    bus.publish(
        Event::OrderAccepted(OrderAccepted {
            order_client_id,
            venue_order_id: Some("v1".into()),
            timestamp: 1,
        }),
        e,
    );
}

/// THE HOLE: a small in-cap order, modified UP past the per-order notional ceiling, must not reach
/// the venue, and the rejection must name the lane.
#[test]
fn a_quantity_raise_past_the_notional_ceiling_is_denied() {
    let mut e = engine_capped_at(250.0);
    // 1 @ 100 = notional 100, comfortably inside the 250 cap.
    let req = limit_buy("c1", 1.0, 100.0);
    rest_an_accepted_order(&mut e, &req);

    // now raise it to 10 @ 100 = 1000, four times the ceiling
    let mut outbox = EventBusOutbox::default();
    e.modify_order(&oid("c1"), Some(10.0), None, 2, &mut outbox);

    assert!(
        e.client.modifies.is_empty(),
        "an over-cap modify must NOT reach the venue, got {:?}",
        e.client.modifies
    );
    let reason = modify_rejection(&outbox)
        .expect("a denied modify must publish OrderModifyRejected, never vanish silently");
    assert!(
        reason.contains("over-max-notional"),
        "the rejection must name the lane that vetoed it, got {reason:?}"
    );
}

/// The PRICE half of the same hole: qty untouched, price raised past the ceiling.
#[test]
fn a_price_raise_past_the_notional_ceiling_is_denied() {
    let mut e = engine_capped_at(250.0);
    let req = limit_buy("c1", 2.0, 100.0); // notional 200, in cap
    rest_an_accepted_order(&mut e, &req);

    let mut outbox = EventBusOutbox::default();
    e.modify_order(&oid("c1"), None, Some(500.0), 2, &mut outbox); // 2 @ 500 = 1000
    assert!(e.client.modifies.is_empty(), "an over-cap price raise must not reach the venue");
    assert!(modify_rejection(&outbox).is_some(), "and it must say so");
}

/// The projected notional is judged on the ORDER AS MODIFIED, not on the delta and not on the
/// resting terms. `new_qty` alone must be priced with the RESTING price — a gate that read only
/// the modify's own (absent) price would see notional 0 and admit anything.
#[test]
fn the_projected_order_is_judged_not_the_delta() {
    let mut e = engine_capped_at(250.0);
    let req = limit_buy("c1", 1.0, 100.0);
    rest_an_accepted_order(&mut e, &req);

    // In-cap control: the delta (+1, notional 100) and the projected order (2 @ 100 = 200) both
    // admit, so this case cannot discriminate.
    let mut ok = EventBusOutbox::default();
    e.modify_order(&oid("c1"), Some(2.0), None, 2, &mut ok);
    assert_eq!(e.client.modifies.len(), 1, "an in-cap modify must still reach the venue");
    assert!(modify_rejection(&ok).is_none(), "and must not be rejected");

    // Now the discriminating case: delta +1 again (2 -> 3), which a delta-reading gate would admit
    // at notional 100, but the PROJECTED order is 3 @ 100 = 300 > 250 and must be denied.
    let mut denied = EventBusOutbox::default();
    e.modify_order(&oid("c1"), Some(3.0), None, 3, &mut denied);
    assert_eq!(
        e.client.modifies.len(),
        1,
        "the projected-order reading must deny 3 @ 100; a delta reading would have admitted it"
    );
    assert!(modify_rejection(&denied).is_some());
}

/// A modify that stays inside every limit is untouched — the gate must not become a blanket
/// refusal, and an ACCEPTED modify still goes to the venue with the CALLER's values (the verdict is
/// a veto, not a rewrite).
#[test]
fn an_in_cap_modify_still_reaches_the_venue_verbatim() {
    let mut e = engine_capped_at(250.0);
    let req = limit_buy("c1", 1.0, 100.0);
    rest_an_accepted_order(&mut e, &req);

    let mut outbox = EventBusOutbox::default();
    e.modify_order(&oid("c1"), Some(2.0), Some(110.0), 2, &mut outbox);
    assert_eq!(
        e.client.modifies,
        vec![("c1".to_string(), Some(2.0), Some(110.0))],
        "an admitted modify reaches the venue with the caller's own values"
    );
    assert!(modify_rejection(&outbox).is_none());
}

/// A denied modify leaves the order EXACTLY as it was: still live, still modifiable, still carrying
/// its original terms. `OrderModifyRejected` is non-terminal by contract, and the veto must not
/// strand the order the way a spurious terminal would.
#[test]
fn a_denied_modify_leaves_the_resting_order_live_and_unchanged() {
    let mut e = engine_capped_at(250.0);
    let req = limit_buy("c1", 1.0, 100.0);
    rest_an_accepted_order(&mut e, &req);

    let mut outbox = EventBusOutbox::default();
    e.modify_order(&oid("c1"), Some(99.0), None, 2, &mut outbox);
    assert!(modify_rejection(&outbox).is_some(), "precondition: this modify is denied");

    // the order is still there, still live, still on its ORIGINAL terms
    let mo = e.registry.get(&key("c1")).expect("a denied modify must not evict the order");
    assert_eq!(mo.request.qty, 1.0, "the resting qty must be untouched by a denied modify");
    assert!(mo.status.is_modifiable(), "and the order must still be modifiable");

    // ...and a later IN-cap modify still works, so the veto did not wedge the order
    let mut ok = EventBusOutbox::default();
    e.modify_order(&oid("c1"), Some(2.0), None, 3, &mut ok);
    assert_eq!(e.client.modifies.len(), 1, "a subsequent in-cap modify is admitted");
}

/// A modify must NOT consume a rate-limit slot: the resting order already paid one at submit, and
/// a modify-heavy maker (`vike_market_making`'s `SpreadMaker` requotes continuously) would otherwise throttle
/// itself out of quoting for doing exactly what it exists to do. This pins the one deliberate
/// difference between `check_modify` and `check`.
#[test]
fn a_modify_does_not_consume_an_order_rate_slot() {
    let mut e = EngineBuilder {
        limits: RiskLimits {
            // exactly ONE order per window: the submit below consumes it
            max_orders_per_window: Some(1),
            window_ms: 60_000,
            ..RiskLimits::new()
        },
        ..Default::default()
    }
    .build();
    let req = limit_buy("c1", 1.0, 100.0);
    rest_an_accepted_order(&mut e, &req);

    // the single slot is now spent; a modify must still be admitted
    for (i, qty) in [2.0, 3.0, 4.0].into_iter().enumerate() {
        let mut outbox = EventBusOutbox::default();
        e.modify_order(&oid("c1"), Some(qty), None, 2 + i as i64, &mut outbox);
        assert!(
            modify_rejection(&outbox).is_none(),
            "modify {qty} must not be throttled — the resting order already paid its slot"
        );
    }
    assert_eq!(e.client.modifies.len(), 3, "all three modifies reached the venue");
}
