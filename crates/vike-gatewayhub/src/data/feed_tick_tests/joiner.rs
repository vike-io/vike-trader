//! A joiner onto an up pump, and a lost book frame's repair.

use super::*;

/// **A joiner onto a pump that is UP hears `Live{None}`; one onto a pump that has not spoken hears
/// nothing.** The joiner may be a session that replaced one whose last word was this pump's `GapStart`
/// (the datahub restarted while the venue blipped and recovered), and without the `Live` the dead-man's
/// window for it opens at the blip and never closes (review finding 2).
#[test]
fn a_joiner_onto_an_up_pump_hears_live_and_one_onto_a_silent_pump_hears_nothing() {
    let (hub, script) = scripted_hub(4);
    let first = sink();
    let _l1 = hub.join("binance", "BTCUSDT", first.clone()).expect("first");
    // The pump has not spoken yet: there is nothing to restate.
    assert!(first.recorded().is_empty(), "{:?}", first.recorded());
    let silent = sink();
    let _l2 = hub.join("binance", "BTCUSDT", silent.clone()).expect("second");
    assert!(silent.recorded().is_empty(), "a pump that never spoke is not announced as live");

    let ticks = sender(&script, 0);
    ticks.quote(quote_update(1.0)).expect("send");
    wait_for(WAIT_FOR, "the quote", || first.recorded().len() == 2 && silent.recorded().len() == 2);
    let late = sink();
    let _l3 = hub.join("binance", "BTCUSDT", late.clone()).expect("late");
    assert!(
        matches!(
            &late.recorded()[..],
            [SinkCall::StreamStatus {
                status: StreamStatus::Live { gap_started_timestamp_ms: None },
                stream,
                ..
            }] if stream == "ticks"
        ),
        "an up pump with no book is announced live and nothing else: {:?}",
        late.recorded()
    );

    // An outage and its recovery: a joiner DURING it is told the gap, never live; one after the
    // recovery is told live again.
    ticks.stream_status(link_update(FeedStatus::Disconnected)).expect("send");
    wait_for(WAIT_FOR, "the disconnect", || first.recorded().len() == 3);
    let during = sink();
    let _l4 = hub.join("binance", "BTCUSDT", during.clone()).expect("during");
    assert!(
        matches!(
            &during.recorded()[..],
            [SinkCall::StreamStatus { status: StreamStatus::GapStart { .. }, .. }]
        ),
        "{:?}",
        during.recorded()
    );
    ticks.stream_status(link_update(FeedStatus::Live)).expect("send");
    wait_for(WAIT_FOR, "the recovery", || first.recorded().len() == 4);
    let after = sink();
    let _l5 = hub.join("binance", "BTCUSDT", after.clone()).expect("after");
    assert!(
        matches!(
            &after.recorded()[..],
            [SinkCall::StreamStatus {
                status: StreamStatus::Live { gap_started_timestamp_ms: None },
                ..
            }]
        ),
        "the outage's book is not restated after the recovery: {:?}",
        after.recorded()
    );
}

/// **A delta is sent only when it is smaller than the anchor.** A full reshuffle (every level replaced)
/// would be a delta of twice the book's levels: it goes as the anchor it amounts to, bounded to the top
/// levels a side, so no frame the lane sends is bigger than an anchor (review finding 3b).
#[test]
fn a_delta_as_big_as_the_anchor_is_sent_as_the_anchor() {
    let mut feed = FeedTickBookEncoder::new();
    let now = t0();
    let level = |i: i32, base: f64| (base + f64::from(i), 1.0);
    let bids: Vec<_> = (0..1500).map(|i| level(-i, 100_000.0)).collect();
    let asks: Vec<_> = (0..1500).map(|i| level(i, 100_001.0)).collect();
    let first = feed.next(&book(1.0, 1, &bids, &asks), now, 0, "S".into()).expect("anchor");
    assert_eq!(first.kind, L2BookUpdateKind::Snapshot);
    // The market moved far: the whole top of the book is a different set of prices.
    let bids: Vec<_> = (0..1500).map(|i| level(-i, 90_000.0)).collect();
    let asks: Vec<_> = (0..1500).map(|i| level(i, 90_001.0)).collect();
    let update = feed.next(&book(1.0, 2, &bids, &asks), now, 0, "S".into()).expect("an update");
    assert_eq!(
        update.kind,
        L2BookUpdateKind::Snapshot,
        "a reshuffle is an anchor, not 4000 levels"
    );
    assert_eq!(update.bids.len() + update.asks.len(), 2 * PUMP_BOOK_LEVELS);
    // A change that is smaller than the anchor stays a delta.
    let mut small = bids.clone();
    small[0].1 = 7.0;
    let update = feed.next(&book(1.0, 3, &small, &asks), now, 0, "S".into()).expect("an update");
    assert_eq!(update.kind, L2BookUpdateKind::Delta);
    assert_eq!(update.bids.len() + update.asks.len(), 1);
}

/// **A lost book frame is repaired with an anchor at once** (review finding 3a): the session's loss figure
/// moves, and the next pump message of ANY kind makes the standing book go out as an anchor, so a book
/// that is quiet does not stay diverged until it next changes. A loss seen when the next message is a
/// changed book makes THAT book the anchor. A feed whose figure never moves stays on deltas.
#[test]
fn a_lost_book_frame_is_repaired_with_an_anchor_at_once() {
    let (hub, script) = scripted_hub(4);
    let losses = Arc::new(AtomicU64::new(0));
    let (heard, _lease) = tracked(&hub, &losses);
    let ticks = sender(&script, 0);
    let send_book = |seq: u64, qty: f64| {
        ticks
            .book(vike_execution::BookUpdate {
                venue: vike_model::Venue::Binance,
                symbol: "BTCUSDT".into(),
                book: Arc::new(book(0.5, seq, &[(100.0, qty), (99.5, 2.0)], &[(100.5, 2.0)])),
                lane: vike_execution::TickLaneNo::NONE,
            })
            .expect("send");
    };
    send_book(1, 1.0);
    send_book(2, 3.0);
    wait_for(WAIT_FOR, "an anchor and a delta", || kinds(&heard).len() == 2);
    assert_eq!(kinds(&heard), [L2BookUpdateKind::Snapshot, L2BookUpdateKind::Delta]);

    // The session loses a frame; the book is QUIET, and a quote arrives.
    losses.fetch_add(1, Ordering::SeqCst);
    ticks.quote(quote_update(1.0)).expect("send");
    wait_for(WAIT_FOR, "the repair", || kinds(&heard).len() == 3);
    let calls = heard.recorded();
    let Some(SinkCall::BookUpdate { update, .. }) =
        calls.iter().rev().find(|c| matches!(c, SinkCall::BookUpdate { .. }))
    else {
        panic!("{calls:?}")
    };
    assert_eq!(update.kind, L2BookUpdateKind::Snapshot, "the standing book, as an anchor");
    assert_eq!(
        update.bids[0],
        make_level(100.0, 3.0),
        "the CURRENT book, not the one before the loss"
    );

    // The anchor re-based the feed: the next change is a delta again, and it does not loop.
    send_book(3, 4.0);
    wait_for(WAIT_FOR, "a delta", || kinds(&heard).len() == 4);
    assert_eq!(kinds(&heard)[3], L2BookUpdateKind::Delta);

    // A loss seen when the next message is a changed book: that book is the anchor, once.
    losses.fetch_add(1, Ordering::SeqCst);
    send_book(4, 5.0);
    wait_for(WAIT_FOR, "the repair by the book itself", || kinds(&heard).len() == 5);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(kinds(&heard).len(), 5, "one anchor, not two: {:?}", kinds(&heard));
    assert_eq!(kinds(&heard)[4], L2BookUpdateKind::Snapshot);

    // Another session on the same pump whose figure never moved is untouched by the first one's loss.
    let steady = Arc::new(AtomicU64::new(0));
    let (other, _lease2) = tracked(&hub, &steady);
    send_book(5, 6.0);
    wait_for(WAIT_FOR, "both hear the change", || kinds(&other).len() == 2);
    assert_eq!(kinds(&other), [L2BookUpdateKind::Snapshot, L2BookUpdateKind::Delta]);
}

/// **A repeated disconnect restates the gap it opened and does not move it** (review finding 8): a pump
/// that crashes after the bridge's own `Disconnected` is disclosed as a second disconnect, and the `Live`
/// after the outage must echo when the outage BEGAN.
#[test]
fn a_repeated_disconnect_keeps_the_stamp_the_outage_opened_at() {
    let mut gap = None;
    assert_eq!(
        stream_status_of(FeedStatus::Disconnected, &mut gap, 100),
        StreamStatus::GapStart { at_timestamp_ms: 100 }
    );
    assert_eq!(
        stream_status_of(FeedStatus::Disconnected, &mut gap, 250),
        StreamStatus::GapStart { at_timestamp_ms: 100 },
        "the second disconnect restates the first one's stamp"
    );
    assert_eq!(
        stream_status_of(FeedStatus::Live, &mut gap, 300),
        StreamStatus::Live { gap_started_timestamp_ms: Some(100) }
    );
    // A new outage opens a new gap.
    assert_eq!(
        stream_status_of(FeedStatus::Disconnected, &mut gap, 400),
        StreamStatus::GapStart { at_timestamp_ms: 400 }
    );
}

/// **Pumps being reaped count against the cap** (review finding 6): a pump whose last holder left is a
/// socket and two threads until its reaper has joined it, so `Unsubscribe`/`Sub` churn of distinct symbols
/// cannot run past `MAX_PUMPS` by the pumps it is stopping.
#[test]
fn a_pump_being_reaped_still_holds_its_slot_until_it_is_joined() {
    let (hub, script) = scripted_hub(1);
    *script.drop_takes.lock().unwrap() = Duration::from_millis(500);
    let lease = hub.join("binance", "BTCUSDT", sink()).expect("within the cap");
    drop(lease);
    assert_eq!(hub.running(), 0, "the entry is gone at once");
    assert_eq!(hub.reaping(), 1, "...but the pump is still being stopped");
    let err = hub.join("binance", "ETHUSDT", sink()).expect_err("the slot is not free yet");
    // Full only of pumps being stopped: they leave within seconds, a retry may succeed (NOT NOW, by its variant).
    let DataClientError::NotNow(text) = err else { panic!("not now: {err:?}") };
    assert!(
        text.text().contains("already hosting 1 tick pumps")
            && text.text().contains("being stopped"),
        "{text}"
    );
    assert_eq!(spawned(&script), 1, "nothing was spawned past the cap");
    // The scripted pump's channel closes when the test lets go of its sender (a real pump thread ends it).
    script.pumps.lock().unwrap().clear();
    wait_for(WAIT_FOR, "the reaper to finish", || hub.reaping() == 0);
    let _again = hub.join("binance", "ETHUSDT", sink()).expect("the slot is free again");
    assert_eq!(spawned(&script), 1, "a new pump after the clear");
}

/// **R31: the reconcile health gate's evidence.** A venue is degraded while one of its pumps last
/// disclosed a disconnect and has not recovered; another venue's pump, and a venue with no pump, read
/// healthy (the fail-soft direction), and the venue clears the moment its pump says `Live`.
#[test]
fn a_venue_with_a_pump_mid_gap_is_degraded_and_clears_on_live() {
    use crate::health::VenueHealth;

    let (hub, script) = scripted_hub(4);
    let first = sink();
    let _l1 = hub.join("binance", "BTCUSDT", first.clone()).expect("join");
    let ticks = sender(&script, 0);
    let status = |s| StreamStatusUpdate {
        venue: Venue::Binance,
        symbol: "BTCUSDT".into(),
        stream: StreamWord::TickLink,
        status: s,
    };
    assert_eq!(hub.degraded("binance"), None, "a pump that has said nothing is healthy");
    ticks.stream_status(status(FeedStatus::Disconnected)).expect("send");
    wait_for(WAIT_FOR, "the disconnect to reach the session", || !first.recorded().is_empty());
    let reason = hub.degraded("binance").expect("mid-gap is degraded");
    assert!(
        reason.starts_with(crate::health::DEGRADED_PREFIX) && reason.contains("binance"),
        "{reason}"
    );
    assert_eq!(hub.degraded("bybit"), None, "per venue");
    ticks.stream_status(status(FeedStatus::Live)).expect("send");
    wait_for(WAIT_FOR, "the recovery", || hub.degraded("binance").is_none());
}
