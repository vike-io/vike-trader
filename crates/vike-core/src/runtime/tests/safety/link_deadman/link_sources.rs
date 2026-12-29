//! The trade link and the strategy link as sources: each acts once, a node-wide resume, the diagnostics.

use super::*;

// ───────────────────────── the trade link and the strat link, over the real dispatch arm ─────────

/// (k) ⚠ **A trade-link loss is a dead-man outage in its own right**, over the REAL `StreamStatus`
/// arm and the reserved word the remote execution client stamps: the venue's own sockets never
/// said a word, the link to the gateway that holds the orders died, and the grace expiring pulls
/// that venue's book and (under `CancelAllAndHalt`) engages HALT. The `stream` the arm used to
/// destructure away is what routes it to the trade-link window.
#[test]
fn a_trade_link_loss_trips_the_dead_man_over_the_dispatch_arm() {
    let (mut c, clock) = core_with(link_config(1000, DeadManAction::CancelAllAndHalt));
    submit(&mut c, ARMED.word(), "a1");
    submit(&mut c, SIBLING.word(), "b1");

    feed_stream(&mut c, &clock, ARMED.word(), StreamWord::TRADE_LINK, FeedStatus::Disconnected, 0);
    c.sweep_link_deadman(500);
    assert!(c.hot.engine.client.cancels.is_empty(), "inside the grace");
    c.sweep_link_deadman(2000);
    assert_eq!(c.hot.engine.client.cancels, vec!["a1".to_string()], "the venue's book is pulled");
    assert!(c.hot.extra_engines[0].1.client.cancels.is_empty(), "...and only that venue's");
    assert_eq!(c.hot.engine.trading_state, TradingState::Halted);
}

/// (l) ⚠ **A `Live` from another source closes nothing, over the real arm.** The venue's book socket
/// disclosed `Disconnected`; the strat link and the trade link both report `Live` (they are fine),
/// and the venue outage still trips at its grace. Before the source split, the first of those two
/// `Live`s would have erased it and the venue's orders would have rested behind a dead socket.
#[test]
fn a_live_from_a_hub_link_does_not_erase_a_venue_outage() {
    let (mut c, clock) = core_with(link_config(1000, DeadManAction::CancelAll));
    submit(&mut c, ARMED.word(), "a1");
    feed_stream(&mut c, &clock, ARMED.word(), "ticks", FeedStatus::Disconnected, 0);
    feed_stream(&mut c, &clock, ARMED.word(), StreamWord::STRATEGY_LINK, FeedStatus::Live, 100);
    feed_stream(&mut c, &clock, ARMED.word(), StreamWord::TRADE_LINK, FeedStatus::Live, 200);

    c.sweep_link_deadman(2000);
    assert_eq!(c.hot.engine.client.cancels, vec!["a1".to_string()], "the venue outage still trips");
}

/// (m) ⚠ **Each source acts ONCE for its OWN outage; no source's trip silences another's.** The venue's
/// socket and then the strat link report `Disconnected` for one key; the first window expires and the
/// book is pulled; the second expires in a LATER sweep while the first still holds its trip and acts
/// AGAIN (the cancel is idempotent, and the first act cannot have covered an order placed since).
/// Neither source acts a second time for the SAME outage in the sweeps that follow.
#[test]
fn each_source_of_one_key_acts_once_for_its_own_outage_across_sweeps() {
    let (mut c, clock) = core_with(link_config(1000, DeadManAction::CancelAll));
    submit(&mut c, ARMED.word(), "a1");
    feed_stream(&mut c, &clock, ARMED.word(), "book", FeedStatus::Disconnected, 0);
    feed_stream(
        &mut c,
        &clock,
        ARMED.word(),
        StreamWord::STRATEGY_LINK,
        FeedStatus::Disconnected,
        600,
    );

    c.sweep_link_deadman(1001);
    assert_eq!(cancels_of(&c, "a1"), 1, "the first window expired and acted");
    c.sweep_link_deadman(1700);
    assert_eq!(cancels_of(&c, "a1"), 2, "the second source's own expiry acts too");
    for t in [2000, 5000, 100_000] {
        c.sweep_link_deadman(t);
    }
    assert_eq!(cancels_of(&c, "a1"), 2, "no source acts twice for one outage");
}

/// (m2) Two sources of one key expiring in the SAME sweep are one exchange fact: ONE cancel pass for the
/// venue (the sweep's per-venue dedupe), one HALT.
#[test]
fn two_sources_expiring_in_one_sweep_pull_the_venues_book_once() {
    let (mut c, clock) = core_with(link_config(1000, DeadManAction::CancelAll));
    submit(&mut c, ARMED.word(), "a1");
    feed_stream(&mut c, &clock, ARMED.word(), "book", FeedStatus::Disconnected, 0);
    feed_stream(
        &mut c,
        &clock,
        ARMED.word(),
        StreamWord::STRATEGY_LINK,
        FeedStatus::Disconnected,
        0,
    );
    feed_stream(&mut c, &clock, ARMED.word(), StreamWord::TRADE_LINK, FeedStatus::Disconnected, 0);

    c.sweep_link_deadman(1001);
    assert_eq!(cancels_of(&c, "a1"), 1, "three windows, one sweep: one cancel pass for the venue");
    c.sweep_link_deadman(9000);
    assert_eq!(cancels_of(&c, "a1"), 1, "...and none later");
}

/// (o) ⚠ **THE REVIEW'S TRACE 1, as it reads now: a node-wide `resume` with the first outage still open
/// leaves that venue HALTED, and the NEXT, independent outage still trips.** The strat link (datahub)
/// dies and trips: cancel plus HALT. The operator's node-wide `resume` with the datahub STILL down no
/// longer reopens the venue (it used to empty the overlay and leave the tripped window unable to trip
/// again): `RESUME LEFT <venue> HALTED` in the ring, the sibling venue resumed. The venue's own book
/// socket then dies and outlasts the grace and its window trips on its own (the strat window's held trip
/// vetoes nothing); when both links are back the venue returns to the OPERATOR's state, `Active`.
#[test]
fn a_node_wide_resume_leaves_a_venue_with_its_strategy_link_down_halted_and_the_next_outage_trips()
{
    let (mut c, clock) = core_with(link_config(1000, DeadManAction::CancelAllAndHalt));
    submit(&mut c, ARMED.word(), "a1");

    feed_stream(
        &mut c,
        &clock,
        ARMED.word(),
        StreamWord::STRATEGY_LINK,
        FeedStatus::Disconnected,
        0,
    );
    c.sweep_link_deadman(1001);
    assert_eq!(cancels_of(&c, "a1"), 1, "the strat-link trip pulls the book");
    assert_eq!(c.hot.engine.trading_state, TradingState::Halted);

    // The operator resumes the node with the datahub STILL down.
    c.dispatch(Ingest::Command(Command::SetTradingState(TradingState::Active)));
    assert_eq!(c.hot.engine.trading_state, TradingState::Halted, "the dead venue stays halted");
    assert_eq!(c.hot.extra_engines[0].1.trading_state, TradingState::Active, "the sibling resumed");
    assert!(c.cold.link_deadman.as_ref().expect("armed").is_venue_halted(ARMED));
    assert_eq!(
        venues_of(&c, NoteCoreLivenessId::ResumeLeftHalted),
        [ARMED.word()],
        "{:?}",
        c.hot.recent
    );

    // The venue's book socket now dies and outlasts the grace; the strat link is down throughout.
    feed_stream(&mut c, &clock, ARMED.word(), "book", FeedStatus::Disconnected, 3000);
    c.sweep_link_deadman(4001);
    assert_eq!(c.hot.engine.trading_state, TradingState::Halted, "still halted");

    // Both links come back: the venue goes to the state the operator set, not to the old prior.
    feed_stream(&mut c, &clock, ARMED.word(), StreamWord::STRATEGY_LINK, FeedStatus::Live, 4100);
    c.sweep_link_deadman(4150);
    assert_eq!(c.hot.engine.trading_state, TradingState::Halted, "the book socket is still down");
    feed_stream(&mut c, &clock, ARMED.word(), "book", FeedStatus::Live, 4200);
    c.sweep_link_deadman(4250);
    assert_eq!(
        c.hot.engine.trading_state,
        TradingState::Active,
        "released into the operator's state"
    );
}

/// (o2) ⚠ **THE REVIEW'S FINDING 1: a node-wide `resume` must not reopen a venue whose trade link is
/// STILL DEAD** (it emptied the overlay and left the window `tripped`, so the venue could not trip
/// again until its own `Live` arrived and the link dropped again). One `resume` meant for venue B also
/// reopened A. Now: the dead venue stays halted and says so, the other venue resumes, a drawdown
/// latch that fired under the halt does not come back as the venue's prior (the operator's `Active`
/// is), and `resume-venue --force` stays the override.
#[traced_test]
#[test]
fn a_node_wide_resume_leaves_a_venue_with_a_dead_trade_link_halted() {
    let (mut c, clock) = core_with(both_armed_config(DeadManAction::CancelAllAndHalt));
    feed_stream(&mut c, &clock, ARMED.word(), StreamWord::TRADE_LINK, FeedStatus::Disconnected, 0);
    feed(&mut c, &clock, SIBLING.word(), FeedStatus::Disconnected, 0);
    c.sweep_link_deadman(2000);
    c.raise_trading_state(TradingState::Reducing); // the drawdown latch fires under both halts
    assert_eq!(c.hot.engine.trading_state, TradingState::Halted);
    assert_eq!(c.hot.extra_engines[0].1.trading_state, TradingState::Halted);

    // The sibling's link is back (not yet swept); ARMED's trade link is still dead.
    feed(&mut c, &clock, SIBLING.word(), FeedStatus::Live, 2100);
    clock.store(2150, std::sync::atomic::Ordering::Relaxed);
    c.dispatch(Ingest::Command(Command::SetTradingState(TradingState::Active)));

    assert_eq!(
        c.hot.engine.trading_state,
        TradingState::Halted,
        "⚠ the dead trade link stays halted"
    );
    assert_eq!(
        c.hot.extra_engines[0].1.trading_state,
        TradingState::Active,
        "the other venue resumed"
    );
    let ldm = c.cold.link_deadman.as_ref().expect("armed");
    assert!(ldm.is_venue_halted(ARMED) && !ldm.is_venue_halted(SIBLING));
    assert!(logs_contain("RESUME LEFT sim HALTED: its link is still down"));
    assert_eq!(venues_of(&c, NoteCoreLivenessId::ResumeLeftHalted), ["sim"], "{:?}", c.hot.recent);

    // Nothing re-arms it while the link is down...
    c.sweep_link_deadman(2200);
    assert_eq!(c.hot.engine.trading_state, TradingState::Halted);
    // ...a node-wide resume again changes nothing for it...
    c.dispatch(Ingest::Command(Command::SetTradingState(TradingState::Active)));
    assert_eq!(c.hot.engine.trading_state, TradingState::Halted);

    // ...and the per-venue force is the override: it goes to the operator's state (`Active`), not to
    // the latch's `Reducing` the halt was recorded under.
    resume(&mut c, &clock, ARMED.word(), true, 2300);
    assert_eq!(c.hot.engine.trading_state, TradingState::Active);
}

/// (o3) A node-wide `resume` with the trade link UP (or never down) releases the venue exactly as it
/// always did (the overlay forgotten, every engine at the operator's state, nothing noted).
#[test]
fn a_node_wide_resume_reopens_a_venue_whose_link_is_up() {
    let (mut c, clock) = core_with(link_config(1000, DeadManAction::CancelAllAndHalt));
    feed_stream(&mut c, &clock, ARMED.word(), StreamWord::TRADE_LINK, FeedStatus::Disconnected, 0);
    c.sweep_link_deadman(2000);
    assert_eq!(c.hot.engine.trading_state, TradingState::Halted);
    feed_stream(&mut c, &clock, ARMED.word(), StreamWord::TRADE_LINK, FeedStatus::Live, 2100);

    c.dispatch(Ingest::Command(Command::SetTradingState(TradingState::Active)));
    assert_eq!(c.hot.engine.trading_state, TradingState::Active, "the link is up: resumed");
    assert!(!c.cold.link_deadman.as_ref().expect("armed").is_venue_halted(ARMED));
    assert!(venues_of(&c, NoteCoreLivenessId::ResumeLeftHalted).is_empty(), "{:?}", c.hot.recent);
}

/// (p) ⚠ **THE REVIEW'S TRACE 2: `cancel_all` has no HALT at all**, so nothing stops a new order after the
/// first trip; the second source's outage must still cancel it.
#[test]
fn under_cancel_all_a_second_sources_outage_cancels_the_order_placed_after_the_first_trip() {
    let (mut c, clock) = core_with(link_config(1000, DeadManAction::CancelAll));
    submit(&mut c, ARMED.word(), "a1");
    feed_stream(&mut c, &clock, ARMED.word(), StreamWord::TRADE_LINK, FeedStatus::Disconnected, 0);
    c.sweep_link_deadman(1001);
    assert_eq!(c.hot.engine.client.cancels, vec!["a1".to_string()]);
    assert_eq!(c.hot.engine.trading_state, TradingState::Active, "CancelAll engages no HALT");

    submit(&mut c, ARMED.word(), "a2"); // nothing stops it
    feed_stream(&mut c, &clock, ARMED.word(), "book", FeedStatus::Disconnected, 2000);
    c.sweep_link_deadman(3001);
    assert_eq!(cancels_of(&c, "a2"), 1, "the dead-man's whole purpose: the new order is pulled");
}

/// (q) ⚠ **THE REVIEW'S TRACE 3: a source that never reports `Live` shadows nobody.** The strat link trips
/// and never recovers (a producer bug, a process that exited mid-gap). A venue outage, its recovery, and a
/// SECOND venue outage each still trip, for the life of the process.
#[test]
fn a_source_that_never_reports_live_does_not_shadow_another_source() {
    let (mut c, clock) = core_with(link_config(1000, DeadManAction::CancelAll));
    submit(&mut c, ARMED.word(), "a1");
    feed_stream(
        &mut c,
        &clock,
        ARMED.word(),
        StreamWord::STRATEGY_LINK,
        FeedStatus::Disconnected,
        0,
    );
    c.sweep_link_deadman(1001);
    assert_eq!(cancels_of(&c, "a1"), 1);

    submit(&mut c, ARMED.word(), "a2");
    feed_stream(&mut c, &clock, ARMED.word(), "book", FeedStatus::Disconnected, 2000);
    c.sweep_link_deadman(3001);
    assert_eq!(cancels_of(&c, "a2"), 1, "first venue outage trips");

    feed_stream(&mut c, &clock, ARMED.word(), "book", FeedStatus::Live, 4000);
    submit(&mut c, ARMED.word(), "a3");
    feed_stream(&mut c, &clock, ARMED.word(), "book", FeedStatus::Disconnected, 5000);
    c.sweep_link_deadman(6001);
    assert_eq!(
        cancels_of(&c, "a3"),
        1,
        "...and so does the SECOND, with the strat link down throughout"
    );
}

/// (r) The reverse order of the review's trace 4: A trips, A comes back, THEN B (down since before A
/// recovered) expires. A and B act the same way whichever order the `Live` and the expiry arrive in.
#[test]
fn a_source_acts_the_same_whether_or_not_another_source_already_recovered() {
    let (mut c, clock) = core_with(link_config(1000, DeadManAction::CancelAll));
    submit(&mut c, ARMED.word(), "a1");
    feed_stream(&mut c, &clock, ARMED.word(), "book", FeedStatus::Disconnected, 0);
    feed_stream(
        &mut c,
        &clock,
        ARMED.word(),
        StreamWord::STRATEGY_LINK,
        FeedStatus::Disconnected,
        500,
    );
    c.sweep_link_deadman(1001);
    assert_eq!(cancels_of(&c, "a1"), 1);
    feed_stream(&mut c, &clock, ARMED.word(), "book", FeedStatus::Live, 1200); // A back
    c.sweep_link_deadman(1600); // B's own expiry
    assert_eq!(cancels_of(&c, "a1"), 2, "B acts for its own outage, as it does with A still down");
}

/// (n) The gap-closure invariant through the real arm: a strat-link `Disconnected` closed by the
/// strat link's own `Live` (what a producer owes when a key is unsubscribed mid-outage) never trips.
#[test]
fn a_strategy_link_gap_closed_by_its_own_live_never_trips() {
    let (mut c, clock) = core_with(link_config(1000, DeadManAction::CancelAll));
    submit(&mut c, ARMED.word(), "a1");
    feed_stream(
        &mut c,
        &clock,
        ARMED.word(),
        StreamWord::STRATEGY_LINK,
        FeedStatus::Disconnected,
        0,
    );
    feed_stream(&mut c, &clock, ARMED.word(), StreamWord::STRATEGY_LINK, FeedStatus::Live, 400);
    c.sweep_link_deadman(1_000_000);
    assert!(c.hot.engine.client.cancels.is_empty());
}

// ───────────────────────────── diagnostics: WHICH source tripped, and when the key is really clear ──────

/// (s) The trip's `warn!` names the SOURCE that tripped (the 3 a.m. question), and a further source
/// tripping while another is still down is said out loud rather than acted on in silence.
#[traced_test]
#[test]
fn a_trip_names_its_source_and_a_further_source_is_said_out_loud() {
    let (mut c, clock) = core_with(link_config(1000, DeadManAction::CancelAll));
    submit(&mut c, ARMED.word(), "a1");
    feed_stream(
        &mut c,
        &clock,
        ARMED.word(),
        StreamWord::STRATEGY_LINK,
        FeedStatus::Disconnected,
        0,
    );
    c.sweep_link_deadman(1001);
    assert!(logs_contain("LINK DEAD-MAN TRIPPED"));
    assert!(logs_contain("source=StrategyLink"), "the trip names the datahub link as the source");
    assert!(!logs_contain("a further source"), "a first trip is not a further source");

    feed_stream(&mut c, &clock, ARMED.word(), "book", FeedStatus::Disconnected, 2000);
    c.sweep_link_deadman(3001);
    assert!(logs_contain("source=Venue"), "...and the venue socket as the next");
    assert!(
        logs_contain("a further source of this venue/symbol tripped"),
        "the second source's act is logged, not silent"
    );
}

/// (t) ⚠ "LINK RECOVERED ... the switch re-arms" is printed only when the KEY is clear. One source
/// coming back while another still holds its trip says so instead.
#[traced_test]
#[test]
fn the_recovered_line_is_not_printed_while_another_source_is_still_tripped() {
    let (mut c, clock) = core_with(link_config(1000, DeadManAction::CancelAll));
    submit(&mut c, ARMED.word(), "a1");
    feed_stream(&mut c, &clock, ARMED.word(), "book", FeedStatus::Disconnected, 0);
    feed_stream(
        &mut c,
        &clock,
        ARMED.word(),
        StreamWord::STRATEGY_LINK,
        FeedStatus::Disconnected,
        0,
    );
    c.sweep_link_deadman(1001);

    feed_stream(&mut c, &clock, ARMED.word(), "book", FeedStatus::Live, 2000);
    assert!(logs_contain("LINK SOURCE RECOVERED"), "the venue socket's own recovery is reported");
    assert!(
        !logs_contain("LINK RECOVERED after"),
        "...but the key is NOT clear: the strat link is still tripped"
    );

    feed_stream(&mut c, &clock, ARMED.word(), StreamWord::STRATEGY_LINK, FeedStatus::Live, 2100);
    assert!(logs_contain("LINK RECOVERED after"), "the last source back clears the key");
}
