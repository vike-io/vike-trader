//! The periodic anchor of a quiet book, a fresh pump's first word, and the staleness bound on the timer (W12b, W12d).

use super::*;

// ---- W12b: the periodic anchor of a quiet book, and a fresh pump's first word ------------------------

/// **The periodic anchor is due on a clock, whether or not the book moved.** `next` anchors on the timer
/// only when the top levels changed; `anchor_due` is the question a quiet book needs asked.
#[test]
fn the_periodic_anchor_is_due_on_the_clock_even_for_a_book_that_did_not_move() {
    let mut feed = FeedTickBookEncoder::new();
    let start = t0();
    assert!(!feed.anchor_due(start + ANCHOR_EVERY * 2), "nothing sent yet: nothing to repeat");
    let b = book(0.5, 1, &[(100.0, 1.0)], &[(100.5, 1.0)]);
    feed.next(&b, start, 0, "S".into()).expect("anchor");
    assert!(!feed.anchor_due(start + ANCHOR_EVERY - Duration::from_millis(1)));
    assert!(feed.anchor_due(start + ANCHOR_EVERY), "due exactly at the period");
    assert!(
        feed.next(&b, start + ANCHOR_EVERY, 1, "S".into()).is_none(),
        "`next` alone still sends nothing"
    );
    // A reset (a link loss) forgets what was sent: the next book is an anchor anyway, so nothing is due.
    feed.reset();
    assert!(!feed.anchor_due(start + ANCHOR_EVERY * 3));
}

/// **A QUIET book is re-anchored by any pump message once the period is due.** A subscriber that lost a
/// delta at the datahub's hop (the sender sees no loss there) holds a wrong book, and a book that never moves
/// would never correct it: the quote that arrives after the period brings the standing book as an anchor.
#[test]
fn a_quiet_book_is_re_anchored_by_the_next_pump_message_after_the_period() {
    let (hub, script) = scripted_hub(4);
    let heard = sink();
    let _lease = hub.join("binance", "BTCUSDT", heard.clone()).expect("join");
    let ticks = sender(&script, 0);
    let send_book = || {
        ticks
            .book(vike_execution::BookUpdate {
                venue: vike_model::Venue::Binance,
                symbol: "BTCUSDT".into(),
                book: Arc::new(book(0.5, 1, &[(100.0, 1.0)], &[(100.5, 2.0)])),
                lane: vike_execution::TickLaneNo::NONE,
            })
            .expect("send");
    };
    send_book();
    wait_for(WAIT_FOR, "the first anchor", || kinds(&heard).len() == 1);
    // Inside the period nothing is repeated, however much traffic there is.
    ticks.quote(quote_update(1.0)).expect("send");
    send_book();
    wait_for(WAIT_FOR, "the quote", || heard.quotes().len() == 1);
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(kinds(&heard).len(), 1, "no anchor inside the period: {:?}", kinds(&heard));
    // Past the period, the next message of ANY kind brings the standing book, once.
    std::thread::sleep(ANCHOR_EVERY);
    ticks.quote(quote_update(2.0)).expect("send");
    wait_for(WAIT_FOR, "the periodic anchor", || kinds(&heard).len() == 2);
    assert_eq!(kinds(&heard), [L2BookUpdateKind::Snapshot, L2BookUpdateKind::Snapshot]);
    ticks.quote(quote_update(3.0)).expect("send");
    wait_for(WAIT_FOR, "the third quote", || heard.quotes().len() == 3);
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(kinds(&heard).len(), 2, "one anchor per period, not one per message");
}

/// **A fresh pump says it is up with its first data.** A pump that starts after a datahub restart has no
/// `Disconnected`/`Live` of its own, and a subscriber whose old session ended on a `GapStart` of this pump
/// would keep its dead-man window open for a link the new pump has up. The first data message is preceded
/// by `Live{None}` on the ticks word, once; a pump that recovers from an outage says `Live` itself and is
/// not announced twice.
#[test]
fn a_fresh_pump_announces_live_once_with_its_first_data() {
    let (hub, script) = scripted_hub(4);
    let (first, second) = (sink(), sink());
    let _l1 = hub.join("binance", "BTCUSDT", first.clone()).expect("first");
    let _l2 = hub.join("binance", "BTCUSDT", second.clone()).expect("second");
    assert!(first.recorded().is_empty() && second.recorded().is_empty(), "nothing before data");
    let ticks = sender(&script, 0);
    ticks.quote(quote_update(1.0)).expect("send");
    wait_for(WAIT_FOR, "both hear the first quote", || {
        first.recorded().len() == 2 && second.recorded().len() == 2
    });
    for heard in [&first, &second] {
        assert!(
            matches!(
                &heard.recorded()[..],
                [
                    SinkCall::StreamStatus { status: StreamStatus::Live { gap_started_timestamp_ms: None }, stream, .. },
                    SinkCall::Quote { .. },
                ] if stream == "ticks"
            ),
            "{:?}",
            heard.recorded()
        );
    }
    ticks.quote(quote_update(2.0)).expect("send");
    wait_for(WAIT_FOR, "the second quote", || first.quotes().len() == 2);
    assert_eq!(first.recorded().len(), 3, "announced once: {:?}", first.recorded());

    // An outage and its own `Live`: the recovery is the pump's word, not announced a second time.
    ticks.stream_status(link_update(FeedStatus::Disconnected)).expect("send");
    ticks.stream_status(link_update(FeedStatus::Live)).expect("send");
    ticks.quote(quote_update(3.0)).expect("send");
    wait_for(WAIT_FOR, "the quote after the recovery", || first.quotes().len() == 3);
    let lives = first
        .recorded()
        .iter()
        .filter(|c| matches!(c, SinkCall::StreamStatus { status: StreamStatus::Live { .. }, .. }))
        .count();
    assert_eq!(
        lives,
        2,
        "the first announcement and the recovery's own Live: {:?}",
        first.recorded()
    );
}

/// **A quiet book is re-anchored ON THE CLOCK, with no pump message at all** (W12c, review 17 finding 4): the
/// anchor timer sends the standing book again once the period is old, so a subscriber that lost a delta at the
/// datahub's hop, and a pump that went silent without a `Disconnected`, cannot leave it stale for as long as the
/// symbol stays quiet. After the first anchor the pump says NOTHING; a second anchor still arrives, and then a
/// third, one period apart. (The test before it pins that a message past the period also brings one, and that
/// there is not one per message.)
#[test]
fn a_quiet_book_is_re_anchored_by_the_timer_with_no_pump_message() {
    let (hub, script) = scripted_hub(4);
    let heard = sink();
    let _lease = hub.join("binance", "BTCUSDT", heard.clone()).expect("join");
    let ticks = sender(&script, 0);
    ticks
        .book(vike_execution::BookUpdate {
            venue: vike_model::Venue::Binance,
            symbol: "BTCUSDT".into(),
            book: Arc::new(book(0.5, 1, &[(100.0, 1.0)], &[(100.5, 2.0)])),
            lane: vike_execution::TickLaneNo::NONE,
        })
        .expect("send");
    wait_for(WAIT_FOR, "the first anchor", || kinds(&heard).len() == 1);
    // Silence from here: the timer alone brings the next two.
    wait_for(WAIT_FOR, "the timer's anchor", || kinds(&heard).len() == 2);
    wait_for(WAIT_FOR, "the timer's second anchor", || kinds(&heard).len() == 3);
    assert!(
        kinds(&heard).iter().all(|k| *k == L2BookUpdateKind::Snapshot),
        "every one is an ANCHOR (the standing book whole): {:?}",
        kinds(&heard)
    );
    assert_eq!(heard.quotes().len(), 0, "the pump said nothing in between");
}

/// The timer sends nothing while the pump's link is down (a stale book is never handed out) and leaves with the
/// pump: a pump that disconnected is silent until it recovers, and its anchors resume with the recovery.
#[test]
fn the_anchor_timer_is_silent_while_the_link_is_down() {
    let (hub, script) = scripted_hub(4);
    let heard = sink();
    let _lease = hub.join("binance", "BTCUSDT", heard.clone()).expect("join");
    let ticks = sender(&script, 0);
    ticks
        .book(vike_execution::BookUpdate {
            venue: vike_model::Venue::Binance,
            symbol: "BTCUSDT".into(),
            book: Arc::new(book(0.5, 1, &[(100.0, 1.0)], &[(100.5, 2.0)])),
            lane: vike_execution::TickLaneNo::NONE,
        })
        .expect("send");
    wait_for(WAIT_FOR, "the first anchor", || kinds(&heard).len() == 1);
    ticks.stream_status(link_update(FeedStatus::Disconnected)).expect("send");
    std::thread::sleep(ANCHOR_EVERY + ANCHOR_EVERY / 2);
    assert_eq!(kinds(&heard).len(), 1, "no anchor of a book the outage ended: {:?}", kinds(&heard));
}

// ---- the timer does not launder a standing book that the pump itself has stopped vouching for (W12d) -------------

/// The only pump of `hub`, as the timer sees it.
fn the_pump(hub: &FeedTickHub) -> Arc<Shared> {
    lock(&hub.live).values().next().cloned().expect("a running pump")
}

fn send_whole(ticks: &TickSender, seq: u64) {
    ticks
        .book(vike_execution::BookUpdate {
            venue: vike_model::Venue::Binance,
            symbol: "BTCUSDT".into(),
            book: Arc::new(book(0.5, seq, &[(100.0, 1.0)], &[(100.5, 2.0)])),
            lane: vike_execution::TickLaneNo::NONE,
        })
        .expect("send");
}

/// **The anchor timer stops restating a standing book once it is older than [`STANDING_BOOK_MAX_AGE`].** A pump
/// that went silent without a `Disconnected` (a half-open socket) used to look like a quiet, healthy book: every
/// ~2 s the old book went out again as a fresh anchor, which the tradehub's strategy prices off and the opt-in
/// silence dead-man counts as liveness. The timer's step is driven with explicit clock readings, so nothing
/// here waits for a period.
#[test]
fn the_timer_stops_re_anchoring_a_book_older_than_the_staleness_bound() {
    let (hub, script) = scripted_hub(4);
    let heard = sink();
    let _lease = hub.join("binance", "BTCUSDT", heard.clone()).expect("join");
    send_whole(&sender(&script, 0), 1);
    wait_for(WAIT_FOR, "the first anchor", || kinds(&heard).len() == 1);
    let pump = the_pump(&hub);
    let base = Instant::now();

    // Young: the quiet book is re-anchored, as before.
    pump.anchor_quiet(base + ANCHOR_EVERY + Duration::from_millis(10));
    assert_eq!(kinds(&heard).len(), 2, "a quiet book inside the bound is anchored by the timer");

    // Past the bound, with the pump silent: nothing on the clock alone, however many periods pass.
    let late = base + STANDING_BOOK_MAX_AGE + ANCHOR_EVERY * 3;
    pump.anchor_quiet(late);
    pump.anchor_quiet(late + ANCHOR_EVERY * 2);
    assert_eq!(
        kinds(&heard).len(),
        2,
        "a book the pump has not refreshed is not restated as fresh"
    );

    // The pump speaks again (a new book): the standing book is young, and the timer resumes.
    send_whole(&sender(&script, 0), 2);
    wait_for(WAIT_FOR, "the pump's new book", || {
        pump.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .book_at
            .is_some_and(|at| at > base)
    });
    let after = kinds(&heard).len();
    pump.anchor_quiet(Instant::now() + ANCHOR_EVERY * 2 + Duration::from_millis(10));
    assert_eq!(kinds(&heard).len(), after + 1, "the timer is back with a fresh book");
}

/// **A pump that says `Stale` is never anchored from**, however young its standing book: the link is not down,
/// but the pump itself calls its data old. The first message of any kind after it ends the state.
#[test]
fn the_timer_is_silent_while_the_pump_says_stale() {
    let (hub, script) = scripted_hub(4);
    let heard = sink();
    let _lease = hub.join("binance", "BTCUSDT", heard.clone()).expect("join");
    let ticks = sender(&script, 0);
    send_whole(&ticks, 1);
    wait_for(WAIT_FOR, "the first anchor", || kinds(&heard).len() == 1);
    let pump = the_pump(&hub);

    // The real timer thread is not what is under test (and would anchor the backdated member itself): stop it, and
    // wait for an iteration already in flight to end. Its `Weak` is the pump's only one, so a weak count of zero says
    // the thread is gone; two ticks of sleep left a stalled iteration to anchor the backdated member.
    pump.stopping.store(true, Ordering::SeqCst);
    wait_for(WAIT_FOR, "the anchor timer to end", || Arc::weak_count(&pump) == 0);
    // The member's periodic anchor is DUE when the `Stale` arrives (its last anchor is backdated past the period):
    // the message path must not restate the old book as a fresh anchor either.
    for member in &mut lock(&pump.inner).members {
        member.translator.book.anchored = Instant::now().checked_sub(ANCHOR_EVERY * 2);
    }
    ticks.stream_status(link_update(FeedStatus::Stale)).expect("send");
    wait_for(WAIT_FOR, "the pump's Stale", || {
        pump.inner.lock().unwrap_or_else(PoisonError::into_inner).stale
    });
    assert_eq!(kinds(&heard).len(), 1, "the Stale message itself restates nothing");
    let due = Instant::now() + ANCHOR_EVERY + Duration::from_millis(10);
    pump.anchor_quiet(due);
    assert_eq!(
        kinds(&heard).len(),
        1,
        "no anchor of a book the pump calls stale: {:?}",
        kinds(&heard)
    );

    ticks.stream_status(link_update(FeedStatus::Live)).expect("send");
    wait_for(WAIT_FOR, "the pump's Live", || {
        !pump.inner.lock().unwrap_or_else(PoisonError::into_inner).stale
    });
    // The Live message itself may repair a member whose period is due; the timer then resumes on its own clock.
    let after_live = kinds(&heard).len();
    pump.anchor_quiet(Instant::now() + ANCHOR_EVERY * 2 + Duration::from_millis(10));
    assert_eq!(kinds(&heard).len(), after_live + 1, "the timer resumes once the pump speaks again");
}

/// **A member whose session lost a book frame is repaired even from an old book**: that is the timer's purpose
/// (a quiet healthy symbol with a hole at the next hop), and without it the tradehub's fold would wait out its
/// deadline for an anchor that the staleness bound refused to send. A member that lost nothing gets none.
#[test]
fn a_lost_frame_is_still_repaired_from_a_book_past_the_bound() {
    let (hub, script) = scripted_hub(4);
    let losses = Arc::new(AtomicU64::new(0));
    let (heard, _lease) = tracked(&hub, &losses);
    send_whole(&sender(&script, 0), 1);
    wait_for(WAIT_FOR, "the first anchor", || kinds(&heard).len() == 1);
    let pump = the_pump(&hub);
    let late = Instant::now() + STANDING_BOOK_MAX_AGE + ANCHOR_EVERY * 3;

    pump.anchor_quiet(late);
    assert_eq!(kinds(&heard).len(), 1, "an old book and no loss: nothing");
    losses.fetch_add(1, Ordering::SeqCst);
    pump.anchor_quiet(late + Duration::from_millis(250));
    assert_eq!(kinds(&heard).len(), 2, "a lost frame is repaired with the standing book");
    assert_eq!(kinds(&heard)[1], L2BookUpdateKind::Snapshot);
    pump.anchor_quiet(late + Duration::from_millis(500));
    assert_eq!(kinds(&heard).len(), 2, "one repair per loss, not one per tick");
}
