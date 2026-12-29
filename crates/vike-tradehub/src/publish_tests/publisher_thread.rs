//! The publisher thread: a link that moves reframes, a frame is made only for a listener, the event log, the mailbox.

use super::*;

/// The frame the publisher woke `subscription` for, as it framed it: `None` when the wait ran out, the wake was for no
/// frame, or the subscription closed.
fn next_frame(
    publisher: &PublisherHandle,
    subscription: &PublisherSubscription,
    timeout: Duration,
) -> Option<CoreSnapshotWire> {
    match subscription.wait_shaped(timeout) {
        ShapedWake::Woke { framed: true, .. } => publisher.latest_frame().map(|f| f.wire.clone()),
        _ => None,
    }
}

/// **A link that moves reaches a subscriber with no fold behind it**: a dead datahub stops the very ticks that keep
/// frames coming, so a transition frames the current snapshot again, down and back, with the `seq` where it was.
#[test]
fn a_hub_link_that_moves_reframes_without_a_sequence_change() {
    let mut snap =
        CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
    snap.sequence = 9;
    snap.portfolio.venues = vec![vike_execution::VenueBlock {
        venue: vike_model::Venue::Binance,
        route_key: vike_execution::testing::account_key("binance"),
        ..Default::default()
    }];
    let cell = Arc::new(ArcSwap::from_pointee(snap));
    let source = Arc::new(Links::default());
    let publisher = spawn(Arc::clone(&cell), None).with_symbol_sources(
        crate::server::symbol_admission::SymbolSources {
            readiness: Some(source.clone()),
            link_health: Some(source.clone()),
            ..Default::default()
        },
    );
    let subscription = publisher.subscribe_shaped();

    // Until a frame carries what `seen` asks of it; a frame that does not is the one before the transition.
    let frame_with = |seen: &dyn Fn(&CoreSnapshotWire) -> bool| -> CoreSnapshotWire {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if let Some(w) = next_frame(&publisher, &subscription, Duration::from_millis(100))
                && seen(&w)
            {
                return w;
            }
        }
        panic!("no frame showed the transition");
    };
    assert_eq!(frame_with(&|w| w.trade_link_down.is_empty()).sequence, 9);

    *source.trade.lock().unwrap() = vec![lost_link("binance")];
    assert_eq!(frame_with(&|w| !w.trade_link_down.is_empty()).sequence, 9, "lost");
    source.trade.lock().unwrap().clear();
    assert_eq!(frame_with(&|w| w.trade_link_down.is_empty()).sequence, 9, "back");

    *source.price.lock().unwrap() = vec![lost_feed("binance")];
    assert_eq!(frame_with(&|w| !w.price_link_down.is_empty()).sequence, 9, "a price lane too");

    // A venue path too: the lease worker writes it off its own ask, so no fold moves when it goes down or comes back.
    *source.path.lock().unwrap() = vec![vike_tradehub_client::wire::VenueLinkDownWire {
        route_key: "binance".into(),
        failed_restarts: 0,
        retry_in_ms: 0,
        no_adapter: false,
        why_says: None,
        effect_says: None,
    }];
    assert_eq!(frame_with(&|w| !w.venue_link_down.is_empty()).sequence, 9, "a venue path lost");
    source.path.lock().unwrap().clear();
    assert_eq!(frame_with(&|w| w.venue_link_down.is_empty()).sequence, 9, "a venue path back");
    publisher.shutdown();
}

/// **A link that comes back right after a frame that said it was down still reaches a subscriber.** The mark is of what
/// the last frame SAID: compared with the last LOOK instead, a frame framed for another reason (a fold, a NOT RUNNING
/// change) between two looks carried the loss, the link came back before the next look, the look saw no move, and the
/// subscriber held "down" until the core's next publish, which a dead datahub stops.
#[test]
fn a_link_that_comes_back_right_after_a_frame_for_another_reason_still_reframes() {
    let mut snap =
        CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
    snap.sequence = 9;
    snap.portfolio.venues = vec![vike_execution::VenueBlock {
        venue: vike_model::Venue::Binance,
        route_key: vike_execution::testing::account_key("binance"),
        ..Default::default()
    }];
    let cell = Arc::new(ArcSwap::from_pointee(snap));
    let source = Arc::new(Links::default());
    let publisher = spawn(Arc::clone(&cell), None).with_symbol_sources(
        crate::server::symbol_admission::SymbolSources {
            readiness: Some(source.clone()),
            link_health: Some(source.clone()),
            ..Default::default()
        },
    );
    let subscription = publisher.subscribe_shaped();
    let frame_with = |seen: &dyn Fn(&CoreSnapshotWire) -> bool| -> bool {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if let Some(w) = next_frame(&publisher, &subscription, Duration::from_millis(100))
                && seen(&w)
            {
                return true;
            }
        }
        false
    };
    assert!(frame_with(&|w| w.trade_link_down.is_empty()), "the first frame");
    // Several rounds, because a look of the mark can fall between the loss and the frame, which is the case that
    // always worked: a look comes every quarter of a second, the frame within a poll.
    for round in 0..5 {
        *source.trade.lock().unwrap() = vec![lost_link("binance")];
        publisher.set_key_changed(Vec::new());
        assert!(frame_with(&|w| !w.trade_link_down.is_empty()), "round {round}: the loss");
        source.trade.lock().unwrap().clear();
        assert!(frame_with(&|w| w.trade_link_down.is_empty()), "round {round}: it came back");
    }
    publisher.shutdown();
}

/// **A quiet node's pushed frame does not stand still at what the first frame of an outage said**: while a link stays
/// down the age moves the mark every step, so a subscriber's `down_ms` stays about as old as one step.
#[test]
fn a_link_that_stays_down_moves_the_mark_in_steps_of_its_age() {
    let source = Arc::new(Links::default());
    let facts = NodeReadings::default();
    assert!(facts.readiness.set(source.clone()).is_ok());
    assert!(facts.link_health.set(source.clone()).is_ok());
    let at = |down_ms: u64| {
        *source.trade.lock().unwrap() =
            vec![vike_tradehub_client::wire::TradeLinkDownWire { down_ms, ..lost_link("binance") }];
        facts.link_mark()
    };
    assert_eq!(at(10), at(LINK_AGE_STEP_MS - 1), "within a step: no new frame");
    assert_ne!(at(10), at(LINK_AGE_STEP_MS), "the next step: a new frame");
}

/// The event log keeps each recent-event twin once, by the number the core gave it, though several frames carry it, and
/// `twins_between` answers what it still holds.
#[test]
fn the_event_log_keeps_each_twin_once() {
    let twin = |sequence| RecentNoteWire {
        sequence,
        kind: Some(vike_model::events::EventKind::OrderAccepted.into()),
        ..RecentNoteWire::default()
    };
    let mut log = EventLog::default();
    log.note(&[twin(1)]);
    log.note(&[twin(1)]);
    log.note(&[twin(1), twin(2)]);
    log.note(&[twin(3)]);
    let numbers = |log: &EventLog, from, to| -> Vec<u64> {
        log.twins_between(from, to).iter().map(|twin| twin.sequence).collect()
    };
    assert_eq!(numbers(&log, 1, 4), [1, 2, 3], "each twin once, though two frames held the first");
    assert_eq!(numbers(&log, 2, 3), [2]);
    assert_eq!(numbers(&log, 0, 9), [1, 2, 3], "past the end answers what there is");
    log.note(&[]);
    assert_eq!(numbers(&log, 1, 4), [1, 2, 3], "a frame with no twin keeps the twins");
}

/// The mailbox holds WAKES, never frames: the pushes its writer slept through are one wake (the writer builds from the
/// publisher's newest frame), a push never blocks, a quiet wait runs out with nothing framed, and a closed mailbox
/// wakes its writer to `Closed` and takes no more pushes.
#[test]
fn mailbox_coalesces_wakes_and_never_blocks() {
    let mb = PublisherMailbox::new(2);
    mb.push();
    mb.push();
    mb.push();
    assert_matches!(mb.wait_shaped(Duration::ZERO), ShapedWake::Woke { framed: true, .. });
    assert_matches!(mb.wait_shaped(Duration::ZERO), ShapedWake::Woke { framed: false, .. });
    mb.close();
    mb.push();
    assert_matches!(mb.wait_shaped(Duration::ZERO), ShapedWake::Closed);
}

/// **With no subscriber the publisher frames nothing, and the first to come is sent the CURRENT state.** A node
/// publishing to nobody leaves no frame (a frame is the whole snapshot's JSON, made at every publish); a subscriber that
/// comes later is sent the snapshot as it stands then, never an older one, and an order resting since before it came is
/// as old as its first publish, not as the first frame. A subscriber that leaves takes the publisher back to framing
/// nothing, and the next one is sent the state of its own moment.
#[test]
fn with_no_subscriber_nothing_is_framed_and_a_late_one_is_sent_the_current_state() {
    let mut snap =
        CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
    snap.orders = vec![std::sync::Arc::new(vike_execution::OrderView {
        data_delay: None,
        order_client_id: key("c-1"),
        venue: Venue::Binance.into(),
        account: None,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(1.0),
        trigger_price: None,
        status: vike_model::OrderStatus::Accepted,
        venue_order_id: None,
        filled_qty: 0.0,
        average_fill_price: 0.0,
        pending_price: None,
        trail: None,
        limit_offset: None,
        attributes: None,
        trail_percent: None,
        adjust: None,
        release: None,
        display_quantity: None,
        error: None,
        reduce_only: false,
        mount: None,
    })];
    let cell = Arc::new(ArcSwap::from_pointee(snap.clone()));
    let publisher = spawn(Arc::clone(&cell), None);
    let first = |subscription: &PublisherSubscription| -> CoreSnapshotWire {
        next_frame(&publisher, subscription, Duration::from_secs(10)).expect("a frame")
    };
    let publish = |snap: &mut CoreSnapshot, sequence: u64| {
        snap.sequence = sequence;
        cell.store(Arc::new(snap.clone()));
        std::thread::sleep(POLL_INTERVAL * 3);
    };
    for sequence in 1..=5 {
        publish(&mut snap, sequence);
    }
    // The age counts from the publisher's first look at the order: the 300 ms run from that look, waited for, so a
    // publisher thread starved through the publishes above cannot make the order younger than 300 ms.
    let noted = || publisher.shared.facts.first_seen.lock().unwrap().contains_key(&key("c-1"));
    assert!(vike_log::poll::wait_until(Duration::from_secs(10), noted), "the order was never seen");
    std::thread::sleep(Duration::from_millis(300));
    assert!(publisher.latest_frame().is_none(), "a publish nobody hears is not framed");

    let late = publisher.subscribe_shaped();
    let wire = first(&late);
    assert_eq!(wire.sequence, 5, "the state as it stands");
    let age = wire.orders[0].age_ms.expect("a resting order is aged");
    assert!(age >= 300, "the age counts from the order's first publish, not this frame: {age} ms");

    drop(late);
    publish(&mut snap, 6);
    let deadline = Instant::now() + Duration::from_secs(10);
    while publisher.latest_frame().is_some() {
        assert!(Instant::now() < deadline, "the publish after the last subscriber left was framed");
        std::thread::sleep(Duration::from_millis(5));
    }
    let next = publisher.subscribe_shaped();
    assert_eq!(first(&next).sequence, 6, "the state of its own moment");
    publisher.shutdown();
}
