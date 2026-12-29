//! The core FSM fold (`on_event`) must not drop lifecycle events SILENTLY. Dropping an
//! illegal/unknown transition is correct (idempotent WS replays, not-our-order), but a
//! genuinely-lost terminal (a terminal event on a still-live order) and unknown-order-client-id events are
//! counted, so a stranded order can be detected. Counting does not change WHAT is dropped.

use vike_execution::testing::{EngineBuilder, RecordingClient, canceled, resting_limit};
use vike_execution::{Engine, EventBus, EventBusOutbox};
use vike_model::OrderClientId;
use vike_model::Venue;
use vike_model::events::{Event, FillEvent, OrderFilled, OrderRejected};
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;

fn engine() -> Engine<RecordingClient<OrderSessions>> {
    EngineBuilder { venue: Venue::Binance, ..Default::default() }.build()
}

#[test]
fn terminal_event_on_a_live_order_is_counted_not_silently_dropped() {
    let mut engine_under_test = engine();
    let mut bus = EventBus::new();
    let mut outbox = EventBusOutbox::default();
    // Register the order (status = Initialized, still live).
    engine_under_test.submit_order(&resting_limit(key("c1")), 1, &mut outbox);
    // An OrderCanceled is a terminal event, illegal from Initialized → apply() rejects it. The order
    // is still live, so this is a genuinely-lost terminal, not a benign replay.
    bus.publish(canceled(key("c1"), 0), &mut engine_under_test);

    assert_eq!(
        engine_under_test.closing_events_dropped_order_still_live, 1,
        "lost terminal must be counted"
    );
    assert!(
        engine_under_test.registry.contains_key(&key("c1")),
        "order still tracked (drop unchanged)"
    );
}

#[test]
fn lifecycle_event_for_unknown_order_is_counted() {
    let mut engine_under_test = engine();
    let mut bus = EventBus::new();
    // No such order was ever submitted.
    bus.publish(canceled(key("ghost"), 0), &mut engine_under_test);

    assert_eq!(
        engine_under_test.events_dropped_order_unknown, 1,
        "unknown-order-client-id drop must be counted"
    );
}

fn rejected(order_client_id: &str) -> Event {
    Event::OrderRejected(OrderRejected {
        cause: None,
        order_client_id: key(order_client_id),
        timestamp: 0,
        error: None,
    })
}

fn filled(order_client_id: &str, trade_id: &'static str) -> Event {
    Event::OrderFilled(OrderFilled {
        order_client_id: key(order_client_id),
        fill: FillEvent {
            trade_id: trade_id.into(),
            order_client_id: key(order_client_id),
            venue: Venue::Binance,
            symbol: "BTCUSDT".into(),
            side: 1,
            last_qty: 1.0,
            last_price: 100.0,
            commission: 0.0,
            commission_asset: None,
            liquidity_side: "taker".to_string().into(),
            timestamp: 0,
            mark_price: Some(100.0),
            position_side: vike_model::events::PositionSide::Both,
        },
        timestamp: 0,
    })
}

/// The phantom-reject clobber: the watchdog's stage-2 backstop synthesizes an `OrderRejected` for a
/// wedged-but-actually-LIVE order, then the venue's real `OrderFilled` lands, an illegal
/// `Rejected → Filled` the FSM drops. Its `status_after` (Rejected) IS terminal, so the
/// lost-terminal counter above misses it; it must increment `events_dropped_order_already_closed` and warn,
/// WITHOUT changing the FSM (the order stays Rejected).
#[test]
fn late_fill_on_a_phantom_rejected_order_is_counted_as_a_strand() {
    let mut engine_under_test = engine();
    let mut bus = EventBus::new();
    let mut outbox = EventBusOutbox::default();
    // Register the order, then phantom-reject it (the stage-2 backstop terminalizing a live order).
    engine_under_test.submit_order(&resting_limit(key("c1")), 1, &mut outbox);
    bus.publish(rejected("c1"), &mut engine_under_test);
    assert!(
        engine_under_test.registry[&key("c1")].status.is_terminal(),
        "order phantom-rejected (now terminal)"
    );

    // The venue's REAL fill (fresh trade_id, so not deduped) arrives after the reject.
    bus.publish(filled("c1", "t-late"), &mut engine_under_test);

    assert_eq!(
        engine_under_test.events_dropped_order_already_closed, 1,
        "a late fill dropped onto an already-killed order must be counted as a strand"
    );
    assert_eq!(
        engine_under_test.closing_events_dropped_order_still_live, 0,
        "not a lost-terminal-on-live: the order was already terminal, a different signal"
    );
    assert_eq!(
        engine_under_test.registry[&key("c1")].status,
        vike_model::OrderStatus::Rejected,
        "FSM legality is unchanged — the strand is only made observable, the fill is still dropped"
    );
}

/// A benign duplicate terminal replay (a re-sent `OrderRejected` on an already-`Rejected` order) is
/// NOT a strand (not a liveness/fill event), so it stays uncounted and silent: no false positives
/// on ordinary WS reconnect replays.
#[test]
fn duplicate_terminal_replay_is_not_counted_as_a_strand() {
    let mut engine_under_test = engine();
    let mut bus = EventBus::new();
    let mut outbox = EventBusOutbox::default();
    engine_under_test.submit_order(&resting_limit(key("c1")), 1, &mut outbox);
    bus.publish(rejected("c1"), &mut engine_under_test);
    bus.publish(rejected("c1"), &mut engine_under_test); // reconnect replay of the same terminal

    assert_eq!(
        engine_under_test.events_dropped_order_already_closed, 0,
        "a duplicate terminal replay is not a strand"
    );
    assert_eq!(
        engine_under_test.closing_events_dropped_order_still_live, 0,
        "and not a lost-terminal-on-live either"
    );
}

/// The refusal `n` of a test: an error no catalog declares, told apart by its number alone.
fn refusal(n: u64) -> vike_errors::ErrorCode {
    vike_errors::ErrorCode::of(vike_errors::ErrorId(n), [])
}

/// WHY an order was refused is remembered beside the registry (`Engine::rejection`, published as
/// `OrderView::error`): the `OrderRejected` error, per order client id, and no words beside it (SPEC_NO_TEXT §5.2). An
/// order that was not refused, and a refusal that carried no error, have none; the FSM itself is unchanged.
#[test]
fn a_rejection_is_remembered_per_order() {
    let mut engine_under_test = engine();
    let mut bus = EventBus::new();
    let mut outbox = EventBusOutbox::default();
    for order_client_id in ["c1", "c2", "c3"] {
        engine_under_test.submit_order(&resting_limit(key(order_client_id)), 1, &mut outbox);
    }
    let typed = Event::OrderRejected(OrderRejected {
        cause: None,
        order_client_id: key("c1"),
        timestamp: 0,
        error: Some(vike_errors::NestedError::new(refusal(1))),
    });
    bus.publish(typed, &mut engine_under_test);
    bus.publish(rejected("c3"), &mut engine_under_test);

    assert_eq!(
        engine_under_test.rejection(&key("c1")),
        Some(&vike_errors::KeptError::from(refusal(1))),
        "the error the rejection carried, no words beside it"
    );
    assert_eq!(
        engine_under_test.rejection(&key("c2")),
        None,
        "an order that was not refused has none"
    );
    assert_eq!(
        engine_under_test.rejection(&key("c3")),
        None,
        "a refusal with no error says nothing"
    );
    assert_eq!(engine_under_test.registry[&key("c1")].status, vike_model::OrderStatus::Rejected);
    assert_eq!(engine_under_test.registry[&key("c3")].status, vike_model::OrderStatus::Rejected);
}

/// **`testing::rejection` reads a refusal's words as a screen does** (the bridges' and the paper book's tests read their
/// refusals through it): a typed producer's `error` rendered from the catalog, in the words the event always said; an
/// untyped refusal says none.
#[test]
fn the_shared_rejection_reader_renders_the_error_in_its_old_words() {
    use vike_execution::execution_engine::{JOURNAL_CANNOT_WRITE_REASON, RefusalExecutionOrder};
    let typed = Event::OrderRejected(OrderRejected {
        cause: None,
        order_client_id: key("c1"),
        timestamp: 0,
        error: Some(vike_errors::NestedError::new(
            RefusalExecutionOrder::JournalCannotWrite.error_code(),
        )),
    });
    assert_eq!(
        vike_execution::testing::rejection(&[canceled(key("c0"), 0), typed]).as_deref(),
        Some(JOURNAL_CANNOT_WRITE_REASON)
    );
    assert_eq!(vike_execution::testing::rejection(&[rejected("c2")]).as_deref(), Some(""));
    assert_eq!(vike_execution::testing::rejection(&[canceled(key("c0"), 0)]), None);
}

/// The side table is bounded: the newest refusals keep their error, the oldest are evicted, and
/// a long-running node cannot grow it without limit.
#[test]
fn the_rejection_table_keeps_only_the_newest() {
    let mut engine_under_test = engine();
    let mut bus = EventBus::new();
    let total = 1_100;
    for i in 0..total {
        let order_client_id = OrderClientId::from(format!("o{i}"));
        engine_under_test.registry.insert(
            key(order_client_id.as_str()),
            vike_model::OrderRecord::new(resting_limit(key(order_client_id.as_str()))),
        );
        bus.publish(
            Event::OrderRejected(OrderRejected {
                cause: None,
                order_client_id: key(order_client_id.as_str()),
                timestamp: 0,
                error: Some(vike_errors::NestedError::new(refusal(i))),
            }),
            &mut engine_under_test,
        );
    }
    assert_eq!(engine_under_test.rejection(&key("o0")), None, "the oldest refusal was evicted");
    let last = key(&format!("o{}", total - 1));
    assert_eq!(
        engine_under_test.rejection(&last),
        Some(&vike_errors::KeptError::from(refusal(total - 1)))
    );
}

/// **A remembered refusal keeps its error's words**: the side table holds a refusal for the node's life and every new
/// observer's snapshot reads it (`OrderView::error`), so after `TEXT_SLOTS` × 2 newer texts dropped the refusal's own
/// text from this process's table, the error the table gives still writes the venue's words, never `<evicted>`.
#[test]
fn a_remembered_refusal_keeps_its_errors_words_after_the_text_table_dropped_them() {
    use vike_errors::{ErrorCode, ErrorId, ParamValue, TEXT_SLOTS, TextId};
    const WORDS: &str = "the venue said: -2010 account has insufficient balance";
    let mut engine_under_test = engine();
    let mut bus = EventBus::new();
    let mut outbox = EventBusOutbox::default();
    engine_under_test.submit_order(&resting_limit(key("c1")), 1, &mut outbox);
    let error = ErrorCode::of(ErrorId(1), [ParamValue::text(WORDS), ParamValue::Uint(7)]);
    bus.publish(
        Event::OrderRejected(OrderRejected {
            cause: None,
            order_client_id: key("c1"),
            timestamp: 2,
            error: Some(vike_errors::NestedError::new(error)),
        }),
        &mut engine_under_test,
    );
    for n in 0..TEXT_SLOTS * 2 + 1 {
        let _ = TextId::new(&format!("a newer text {n}"));
    }
    assert!(
        serde_json::to_string(&vike_errors::code_serde::Bare(&error))
            .expect("writes")
            .contains("<evicted>"),
        "the code's own text is gone"
    );
    let kept = engine_under_test.rejection(&key("c1")).expect("remembered");
    let written = serde_json::to_string(&vike_errors::code_serde::Bare(kept)).expect("writes");
    assert_eq!(written, format!(r#"{{"id":1,"params":[{{"text":"{WORDS}"}},{{"uint":7}}]}}"#));
}

/// A refused MODIFY leaves the order live with its terms, and WHY it was refused (its error) is shown beside it
/// (`OrderView::error`, the REASON column of `order ls`) until a modify lands. Side table only: no snapshot or
/// `state_hash` input moves.
#[test]
fn a_modify_refusal_is_remembered_until_a_modify_lands() {
    use vike_model::events::{OrderAccepted, OrderModified, OrderModifyRejected, OrderSubmitted};

    let mut engine_under_test = engine();
    let mut bus = EventBus::new();
    let mut outbox = EventBusOutbox::default();
    engine_under_test.submit_order(&resting_limit(key("c1")), 1, &mut outbox);
    bus.publish(
        Event::OrderSubmitted(OrderSubmitted { order_client_id: key("c1"), timestamp: 1 }),
        &mut engine_under_test,
    );
    bus.publish(
        Event::OrderAccepted(OrderAccepted {
            order_client_id: key("c1"),
            venue_order_id: Some("v1".into()),
            timestamp: 2,
        }),
        &mut engine_under_test,
    );
    let refused = |timestamp: i64, error: Option<vike_errors::ErrorCode>| {
        Event::OrderModifyRejected(OrderModifyRejected {
            order_client_id: key("c1"),
            timestamp,
            denial: error.is_some().then_some(vike_model::RefusalOrderDenial::InsufficientMargin),
            error: error.map(vike_errors::NestedError::new),
        })
    };
    let margin = vike_model::RefusalOrderDenial::InsufficientMargin.error_code();
    bus.publish(refused(3, Some(margin)), &mut engine_under_test);
    assert_eq!(
        engine_under_test.rejection(&key("c1")).map(vike_errors::KeptError::code),
        Some(vike_model::RefusalOrderDenial::InsufficientMargin.error_code()),
        "the refusal's error, which a screen renders"
    );
    assert_eq!(
        vike_execution::testing::said(
            engine_under_test.rejection(&key("c1")).map(vike_errors::KeptError::code).as_ref(),
            ""
        ),
        "insufficient-margin",
        "in the words the refusal always carried"
    );
    assert_eq!(
        engine_under_test.registry[&key("c1")].status,
        vike_model::OrderStatus::Accepted,
        "non-terminal"
    );

    bus.publish(
        Event::OrderModified(OrderModified {
            order_client_id: key("c1"),
            venue_order_id: None,
            new_qty: Some(2.0),
            new_price: None,
            new_trigger_price: None,
            timestamp: 4,
        }),
        &mut engine_under_test,
    );
    assert_eq!(
        engine_under_test.rejection(&key("c1")),
        None,
        "a landed modify clears the stale refusal"
    );

    // a newer refusal that carries no error drops the older one: the row never shows a stale error
    bus.publish(refused(5, Some(margin)), &mut engine_under_test);
    assert!(engine_under_test.rejection(&key("c1")).is_some());
    bus.publish(refused(6, None), &mut engine_under_test);
    assert_eq!(engine_under_test.rejection(&key("c1")), None, "the untyped refusal replaced it");
}
