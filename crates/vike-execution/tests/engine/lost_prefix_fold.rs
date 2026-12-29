//! W19-D1: the venue's ANSWER to an order whose `OrderSubmitted`/`OrderAccepted` were lost (the resolution of
//! an UNKNOWN submit across the gateway hop) lands on an order still `Initialized`, instead of being dropped
//! until the stuck-order watchdog's last resort REJECTS an order that rests at the venue.
//!
//! The transition table is the r5 fixture's and does not move (`OrderRecord::apply_over_lost_prefix` is a
//! separate door the fold opens only after `apply` refused an `Initialized` order). What this file holds is
//! the FOLD's side: the verdict, the counters, the account, replay determinism (the refold of one recorded
//! stream, and an ordinary stream's bytes, are unchanged).

use vike_execution::testing::{EngineBuilder, RecordingClient, resting_limit};
use vike_execution::{Engine, EventBus, EventBusFold, EventBusOutbox};
use vike_model::OrderStatus;
use vike_model::Venue;
use vike_model::events::{
    CancelCause, Event, FillEvent, OrderAccepted, OrderCanceled, OrderFilled, OrderPartiallyFilled,
    OrderSubmitted,
};
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;

fn engine() -> Engine<RecordingClient<OrderSessions>> {
    EngineBuilder { venue: Venue::Binance, ..Default::default() }.build()
}

fn accepted(order_client_id: &str) -> Event {
    Event::OrderAccepted(OrderAccepted {
        order_client_id: key(order_client_id),
        venue_order_id: Some("v-1".into()),
        timestamp: 5,
    })
}

fn fill(order_client_id: &str, trade_id: &'static str, qty: f64) -> FillEvent {
    FillEvent {
        trade_id: trade_id.into(),
        order_client_id: key(order_client_id),
        venue: Venue::Binance,
        symbol: "BTCUSDT".into(),
        side: 1,
        last_qty: qty,
        last_price: 100.0,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: "taker".to_string().into(),
        timestamp: 0,
        mark_price: Some(100.0),
        position_side: vike_model::events::PositionSide::Both,
    }
}

fn filled(order_client_id: &str, trade_id: &'static str) -> Event {
    Event::OrderFilled(OrderFilled {
        order_client_id: key(order_client_id),
        fill: fill(order_client_id, trade_id, 1.0),
        timestamp: 6,
    })
}

#[test]
fn a_bare_accepted_for_an_initialized_order_is_applied_not_dropped() {
    let mut engine_under_test = engine();
    let mut bus = EventBus::new();
    let mut outbox = EventBusOutbox::default();
    engine_under_test.submit_order(&resting_limit(key("c1")), 1, &mut outbox);
    assert_eq!(engine_under_test.registry[&key("c1")].status, OrderStatus::Initialized);

    assert_eq!(bus.publish(accepted("c1"), &mut engine_under_test), EventBusFold::Applied);

    assert_eq!(
        engine_under_test.registry[&key("c1")].status,
        OrderStatus::Accepted,
        "the order rests, as the venue says"
    );
    assert_eq!(
        engine_under_test.registry[&key("c1")].venue_order_id.as_ref().map(|v| v.as_str()),
        Some("v-1")
    );
    assert_eq!(engine_under_test.closing_events_dropped_order_still_live, 0);
    assert_eq!(engine_under_test.events_dropped_order_already_closed, 0);
    // …and the venue's later events apply through the ordinary table.
    assert_eq!(bus.publish(filled("c1", "t1"), &mut engine_under_test), EventBusFold::Applied);
    assert_eq!(engine_under_test.registry[&key("c1")].status, OrderStatus::Filled);
}

#[test]
fn a_fill_for_an_initialized_order_is_still_dropped_and_the_later_answer_then_lands_it_with_the_fill()
 {
    // The `out_of_order` scenario of `fixtures/r5/hub.json`, restated through the new door: only a bare
    // `OrderAccepted` opens it. A fill that finds the order `Initialized` is dropped as it always was (the
    // table is the fixture's); the order keeps it, and the answer that follows lands the order WITH the fill
    // (W19g: it used to rest `Accepted` with `filled_qty 0` while the venue held it part-filled).
    let mut engine_under_test = engine();
    let mut bus = EventBus::new();
    let mut outbox = EventBusOutbox::default();
    engine_under_test.submit_order(&resting_limit(key("c1")), 1, &mut outbox);
    let part = Event::OrderPartiallyFilled(OrderPartiallyFilled {
        order_client_id: key("c1"),
        fill: fill("c1", "t1", 0.4),
        timestamp: 6,
    });
    assert_eq!(bus.publish(part, &mut engine_under_test), EventBusFold::Dropped);
    assert_eq!(engine_under_test.registry[&key("c1")].status, OrderStatus::Initialized);
    assert_eq!(engine_under_test.registry[&key("c1")].filled_qty, 0.0);

    assert_eq!(bus.publish(accepted("c1"), &mut engine_under_test), EventBusFold::Applied);
    assert_eq!(engine_under_test.registry[&key("c1")].status, OrderStatus::PartiallyFilled);
    assert_eq!(engine_under_test.registry[&key("c1")].filled_qty, 0.4);
    // a second answer (a replay) is the ordinary refusal: Accepted does not accept Accepted
    assert_eq!(bus.publish(accepted("c1"), &mut engine_under_test), EventBusFold::Dropped);
    assert_eq!(
        engine_under_test.events_dropped_order_already_closed, 0,
        "a live order is not a strand"
    );
}

#[test]
fn a_cancel_for_an_initialized_order_is_still_a_counted_drop() {
    // The pinned behaviour of `dropped_events_observability`: the door is for a bare `OrderAccepted`, not
    // "any event".
    let mut engine_under_test = engine();
    let mut bus = EventBus::new();
    let mut outbox = EventBusOutbox::default();
    engine_under_test.submit_order(&resting_limit(key("c1")), 1, &mut outbox);
    let canceled = Event::OrderCanceled(OrderCanceled {
        order_client_id: key("c1"),
        timestamp: 0,
        error: None,
        cause: CancelCause::Venue,
        filled_qty: None,
    });
    assert_eq!(bus.publish(canceled, &mut engine_under_test), EventBusFold::Dropped);
    assert_eq!(engine_under_test.closing_events_dropped_order_still_live, 1);
    assert_eq!(engine_under_test.registry[&key("c1")].status, OrderStatus::Initialized);
}

/// Replay determinism. The journal records the RAW event stream, so a refold goes through this same fold:
/// the same stream refolds to the same bytes (the hash the journal's snapshots carry), and a stream that
/// never needed the door is untouched by it (the door is behind an `Err` on an `Initialized` order).
#[test]
fn a_recorded_stream_refolds_to_the_same_state_and_an_ordinary_stream_is_unchanged() {
    vike_order_sessions::test_support::in_table(|| {
        fn run(stream: &[Event]) -> (u64, OrderStatus) {
            let mut engine_under_test = engine();
            let mut bus = EventBus::new();
            let mut outbox = EventBusOutbox::default();
            engine_under_test.submit_order(&resting_limit(key("c1")), 1, &mut outbox);
            for e in stream {
                bus.publish(e.clone(), &mut engine_under_test);
            }
            let status = engine_under_test.registry[&key("c1")].status;
            (
                vike_order_sessions::test_support::in_table(|| {
                    vike_execution::state_hash(&[engine_under_test.snapshot_state()])
                }),
                status,
            )
        }

        // The stream of an UNKNOWN resolve: the submit's events are gone, the answer and then a fill remain.
        let resolved = [accepted("c1"), filled("c1", "t1")];
        let first = run(&resolved);
        assert_eq!(first.1, OrderStatus::Filled);
        assert_eq!(run(&resolved), first, "a refold of the same records is the same state");

        // The same order's ORDINARY stream reaches the same end through the table alone, hop by hop, and the
        // two differ in nothing the hash covers but the venue id the implied hops do not carry... which the
        // ordinary stream carries on its Accepted, as the resolved one does here.
        let ordinary = [
            Event::OrderSubmitted(OrderSubmitted { order_client_id: key("c1"), timestamp: 5 }),
            accepted("c1"),
            filled("c1", "t1"),
        ];
        let normal = run(&ordinary);
        assert_eq!(normal.1, OrderStatus::Filled);
        assert_eq!(run(&ordinary), normal);
        assert_eq!(first, normal, "the resolved order ends where the ordinary one does");
    })
}

// ---- W19g: what a venue event that found the order `Initialized` must not lose, and what a bare accept
// with no venue id must not claim ----

fn answer_without_id(order_client_id: &str) -> Event {
    Event::OrderAccepted(OrderAccepted {
        order_client_id: key(order_client_id),
        venue_order_id: None,
        timestamp: 5,
    })
}

fn partially_filled(order_client_id: &str, trade_id: &'static str, qty: f64) -> Event {
    Event::OrderPartiallyFilled(OrderPartiallyFilled {
        order_client_id: key(order_client_id),
        fill: fill(order_client_id, trade_id, qty),
        timestamp: 6,
    })
}

#[test]
fn a_partial_fill_that_arrived_before_the_answer_is_not_lost() {
    // The venue filled part of an order whose `OrderSubmitted` was lost; the fill reached the core BEFORE
    // the resolution of the UNKNOWN submit. The fill is refused from `Initialized` (the r5 table), then the
    // answer lands: the order must not rest `Accepted` with `filled_qty 0` while the venue holds it filled.
    let mut engine_under_test = engine();
    let mut bus = EventBus::new();
    let mut outbox = EventBusOutbox::default();
    engine_under_test.submit_order(&resting_limit(key("c1")), 1, &mut outbox);
    assert_eq!(
        bus.publish(partially_filled("c1", "t1", 0.4), &mut engine_under_test),
        EventBusFold::Dropped
    );
    assert_eq!(engine_under_test.registry[&key("c1")].status, OrderStatus::Initialized);

    assert_eq!(bus.publish(accepted("c1"), &mut engine_under_test), EventBusFold::Applied);

    let order = &engine_under_test.registry[&key("c1")];
    assert_eq!(
        order.status,
        OrderStatus::PartiallyFilled,
        "the fill the venue sent is in the order"
    );
    assert_eq!(order.filled_qty, 0.4);
    assert_eq!(order.average_fill_price, 100.0);
    assert_eq!(order.venue_order_id.as_ref().map(|v| v.as_str()), Some("v-1"));
    // the venue redelivers the same fill (a reconnect replay): deduplicated, not counted twice
    assert_eq!(
        bus.publish(partially_filled("c1", "t1", 0.4), &mut engine_under_test),
        EventBusFold::Dropped
    );
    assert_eq!(engine_under_test.registry[&key("c1")].filled_qty, 0.4);
    // and the order goes on to complete through the unchanged table
    assert_eq!(bus.publish(filled("c1", "t2"), &mut engine_under_test), EventBusFold::Applied);
    assert_eq!(engine_under_test.registry[&key("c1")].status, OrderStatus::Filled);
}

#[test]
fn a_full_fill_that_arrived_before_the_answer_ends_the_order_filled() {
    let mut engine_under_test = engine();
    let mut bus = EventBus::new();
    let mut outbox = EventBusOutbox::default();
    engine_under_test.submit_order(&resting_limit(key("c1")), 1, &mut outbox);
    assert_eq!(bus.publish(filled("c1", "t1"), &mut engine_under_test), EventBusFold::Dropped);

    assert_eq!(bus.publish(accepted("c1"), &mut engine_under_test), EventBusFold::Applied);

    assert_eq!(
        engine_under_test.registry[&key("c1")].status,
        OrderStatus::Filled,
        "no ghost resting order"
    );
    assert_eq!(engine_under_test.registry[&key("c1")].filled_qty, 1.0);
}

/// The kept wrap's replay writes the status it left onto its bare fill, still waiting for delivery
/// (`AppliedFill::status_after`), so the core ends the order at that fill.
#[test]
fn a_kept_wrap_replayed_writes_its_status_onto_its_waiting_fill() {
    let mut engine_under_test = engine();
    engine_under_test.collect_applied_fills = true;
    let mut bus = EventBus::new();
    let mut outbox = EventBusOutbox::default();
    engine_under_test.submit_order(&resting_limit(key("c1")), 1, &mut outbox);
    let bare = bus.publish(Event::Fill(fill("c1", "t1", 1.0)), &mut engine_under_test);
    assert_eq!(bare, EventBusFold::Applied, "the account folds the money");
    assert_eq!(bus.publish(filled("c1", "t1"), &mut engine_under_test), EventBusFold::Dropped);
    let status = |e: &Engine<RecordingClient<OrderSessions>>| -> Vec<_> {
        e.applied_fills.iter().map(|af| af.status_after).collect()
    };
    assert_eq!(status(&engine_under_test), [Some(OrderStatus::Initialized)], "its wrap kept");
    assert_eq!(bus.publish(accepted("c1"), &mut engine_under_test), EventBusFold::Applied);
    assert_eq!(status(&engine_under_test), [Some(OrderStatus::Filled)], "its wrap replayed");
}

#[test]
fn a_venue_cancel_that_arrived_before_the_answer_ends_the_order_canceled() {
    let mut engine_under_test = engine();
    engine_under_test.collect_applied_fills = true;
    let mut bus = EventBus::new();
    let mut outbox = EventBusOutbox::default();
    engine_under_test.submit_order(&resting_limit(key("c1")), 1, &mut outbox);
    // the VENUE's cancel, stated as its cause
    let by_the_venue = Event::OrderCanceled(OrderCanceled {
        order_client_id: key("c1"),
        timestamp: 6,
        error: None,
        cause: CancelCause::Venue,
        filled_qty: None,
    });
    assert_eq!(bus.publish(by_the_venue, &mut engine_under_test), EventBusFold::Dropped);
    assert_eq!(
        engine_under_test.closing_events_dropped_order_still_live, 1,
        "the refusal is still counted, as it always was"
    );

    assert_eq!(bus.publish(accepted("c1"), &mut engine_under_test), EventBusFold::Applied);

    assert_eq!(engine_under_test.registry[&key("c1")].status, OrderStatus::Canceled);
    // the strategy hears both outcomes, in order
    let kinds: Vec<_> = engine_under_test.order_events.iter().map(|o| o.event.kind).collect();
    assert_eq!(
        kinds,
        vec![
            vike_model::OrderEventKind::Accepted,
            vike_model::OrderEventKind::Canceled { cause: CancelCause::Venue, error: None },
        ]
    );
}

#[test]
fn a_deferred_fill_survives_a_snapshot_restore_but_not_the_state_hash() {
    vike_order_sessions::test_support::in_table(|| {
        // Replay determinism: the buffer is part of the order, so a refold that starts from a `Snapshot` taken
        // between the fill and the answer lands the same state as the live run; and the hash fence (the bytes
        // an older build recorded) does not move for it.
        let mut engine_under_test = engine();
        let mut bus = EventBus::new();
        let mut outbox = EventBusOutbox::default();
        engine_under_test.submit_order(&resting_limit(key("c1")), 1, &mut outbox);
        let before = vike_order_sessions::test_support::in_table(|| {
            vike_execution::state_hash(&[engine_under_test.snapshot_state()])
        });
        assert_eq!(
            bus.publish(partially_filled("c1", "t1", 0.4), &mut engine_under_test),
            EventBusFold::Dropped
        );
        let snap = engine_under_test.snapshot_state();
        assert_eq!(
            vike_order_sessions::test_support::in_table(|| vike_execution::state_hash(
                std::slice::from_ref(&snap)
            )),
            before,
            "the buffer is not hashed"
        );

        let mut restored = Engine::from_snapshot(
            &snap,
            RecordingClient::<OrderSessions>::default(),
            &vike_order_sessions::test_support::table(),
        )
        .expect("the snapshot restores");
        assert_eq!(bus.publish(accepted("c1"), &mut restored), EventBusFold::Applied);
        assert_eq!(restored.registry[&key("c1")].status, OrderStatus::PartiallyFilled);
        assert_eq!(restored.registry[&key("c1")].filled_qty, 0.4);
        // …and the live engine, fed the same answer, lands the same hash
        assert_eq!(bus.publish(accepted("c1"), &mut engine_under_test), EventBusFold::Applied);
        assert_eq!(
            vike_order_sessions::test_support::in_table(|| vike_execution::state_hash(&[
                restored.snapshot_state()
            ])),
            vike_order_sessions::test_support::in_table(|| vike_execution::state_hash(&[
                engine_under_test.snapshot_state()
            ]))
        );
    })
}

#[test]
fn an_optimistic_accept_with_no_venue_id_does_not_move_an_initialized_order() {
    // IG's `unresolved_confirm` (the re-query itself failed) answers an optimistic accept with NO venue
    // id, "never a false terminal". For an order that never left `Initialized` that is no evidence
    // the venue holds it: it must stay where the stuck-order watchdog still sweeps it (as before W19f).
    let mut engine_under_test = engine();
    let mut bus = EventBus::new();
    let mut outbox = EventBusOutbox::default();
    engine_under_test.submit_order(&resting_limit(key("c1")), 1, &mut outbox);

    assert_eq!(bus.publish(answer_without_id("c1"), &mut engine_under_test), EventBusFold::Dropped);

    assert_eq!(engine_under_test.registry[&key("c1")].status, OrderStatus::Initialized);
    assert_eq!(engine_under_test.registry[&key("c1")].venue_order_id, None);
    assert_eq!(engine_under_test.events_dropped_order_already_closed, 0);
}

#[test]
fn a_fill_redelivered_under_its_trade_id_before_the_answer_is_counted_once() {
    vike_order_sessions::test_support::in_table(|| {
        // W13c finding 4: the bridge's reconnect-resync (or a reconcile-synthesized fill) redelivers a trade the
        // user stream also delivered: the SAME trade id, another timestamp. Both reach the core before the
        // answer, both were held, and the replay applied both: `filled_qty` doubled. The ordinary fold keeps the
        // first arrival of a trade id; so does the replay.
        let mut engine_under_test = engine();
        let mut bus = EventBus::new();
        let mut outbox = EventBusOutbox::default();
        engine_under_test.submit_order(&resting_limit(key("c1")), 1, &mut outbox);
        assert_eq!(
            bus.publish(partially_filled("c1", "t1", 0.4), &mut engine_under_test),
            EventBusFold::Dropped
        );
        let mut again = partially_filled("c1", "t1", 0.4);
        if let Event::OrderPartiallyFilled(w) = &mut again {
            w.timestamp = 99;
            w.fill.timestamp = 99;
        }
        assert_eq!(bus.publish(again, &mut engine_under_test), EventBusFold::Dropped);
        // a refold that starts from a `Snapshot` taken between the two fills and the answer
        let snap = engine_under_test.snapshot_state();

        assert_eq!(bus.publish(accepted("c1"), &mut engine_under_test), EventBusFold::Applied);

        let order = &engine_under_test.registry[&key("c1")];
        assert_eq!(order.filled_qty, 0.4, "one fill, not two");
        assert_eq!(order.status, OrderStatus::PartiallyFilled);
        let mut restored = Engine::from_snapshot(
            &snap,
            RecordingClient::<OrderSessions>::default(),
            &vike_order_sessions::test_support::table(),
        )
        .expect("the snapshot restores");
        assert_eq!(bus.publish(accepted("c1"), &mut restored), EventBusFold::Applied);
        assert_eq!(restored.registry[&key("c1")].filled_qty, 0.4);
        assert_eq!(
            vike_order_sessions::test_support::in_table(|| vike_execution::state_hash(&[
                restored.snapshot_state()
            ])),
            vike_order_sessions::test_support::in_table(|| vike_execution::state_hash(&[
                engine_under_test.snapshot_state()
            ])),
            "the refold lands the live run's state"
        );
        // and the venue's later redelivery is still dropped by the engine's own set
        assert_eq!(
            bus.publish(partially_filled("c1", "t1", 0.4), &mut engine_under_test),
            EventBusFold::Dropped
        );
        assert_eq!(engine_under_test.registry[&key("c1")].filled_qty, 0.4);
    })
}
