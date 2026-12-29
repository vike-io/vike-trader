//! The operator's per-venue resume (decision 0180) and its follow-ups.

use super::*;
use vike_order_sessions::OrderSessions;

// ───────────────────────────── the operator's per-venue resume (decision 0180) ────────────────────

/// (v1) ⚠ **A resume REFUSES while the venue's link is still down**, and the refusal changes nothing:
/// the engine stays `Halted`, the latch keeps its overlay, and the verdict is a ring note AND a WARN
/// (the hub's audit line says only that the command reached the queue).
#[traced_test]
#[test]
fn a_resume_refuses_while_the_venues_link_is_down_and_changes_nothing() {
    let (mut c, clock) = core_with(link_config(1000, DeadManAction::CancelAllAndHalt));
    submit(&mut c, ARMED.word(), "a1");
    feed(&mut c, &clock, ARMED.word(), FeedStatus::Disconnected, 0);
    c.sweep_link_deadman(2000);
    assert_eq!(c.hot.engine.trading_state, TradingState::Halted);

    resume(&mut c, &clock, ARMED.word(), false, 2100);

    assert_eq!(c.hot.engine.trading_state, TradingState::Halted, "refused: still halted");
    assert!(
        c.cold.link_deadman.as_ref().expect("armed").is_venue_halted(ARMED),
        "the overlay is kept"
    );
    let down = refused_for(&c, RefusalCoreVenueResumeId::LinkDown);
    assert_eq!(
        down.iter().map(|r| param(r, "venue")).collect::<Vec<_>>(),
        [ARMED.word()],
        "{:?}",
        c.hot.recent
    );
    assert!(logs_contain("OPERATOR RESUME OF THE VENUE REFUSED"));
}

/// (v2) ⚠ **A resume with the link up releases THAT venue alone**, to the state it held before the halt:
/// the other dead venue stays halted (its overlay kept), and the drawdown latch that fired while both
/// were halted is not lifted (the prior rose with it, `raise_priors`). This is what `SetTradingState`
/// cannot do: it clears every venue's halt and the latch with it.
#[traced_test]
#[test]
fn a_resume_releases_only_that_venue_to_its_prior_state_and_keeps_the_latch() {
    let (mut c, clock) = core_with(both_armed_config(DeadManAction::CancelAllAndHalt));
    feed(&mut c, &clock, ARMED.word(), FeedStatus::Disconnected, 0);
    feed(&mut c, &clock, SIBLING.word(), FeedStatus::Disconnected, 0);
    c.sweep_link_deadman(2000);
    assert_eq!(c.hot.engine.trading_state, TradingState::Halted);
    assert_eq!(c.hot.extra_engines[0].1.trading_state, TradingState::Halted);
    c.raise_trading_state(TradingState::Reducing); // the drawdown latch fires under both halts

    feed(&mut c, &clock, ARMED.word(), FeedStatus::Live, 2100); // ARMED's link is back; the operator does not wait
    resume(&mut c, &clock, ARMED.word(), false, 2150);

    assert_eq!(
        c.hot.engine.trading_state,
        TradingState::Reducing,
        "back to the prior state, which the latch raised: never Active"
    );
    assert_eq!(
        c.hot.extra_engines[0].1.trading_state,
        TradingState::Halted,
        "⚠ the OTHER dead venue stays halted"
    );
    let ldm = c.cold.link_deadman.as_ref().expect("armed");
    assert!(!ldm.is_venue_halted(ARMED) && ldm.is_venue_halted(SIBLING));
    assert!(logs_contain("OPERATOR RESUMED THE VENUE"));
    assert_eq!(
        venues_of(&c, NoteCoreLivenessId::VenueResumed),
        [ARMED.word()],
        "{:?}",
        c.hot.recent
    );

    // Nothing re-arms over it, and the sibling's own halt is still the latch's to release.
    c.sweep_link_deadman(2200);
    assert_eq!(c.hot.engine.trading_state, TradingState::Reducing);
    assert_eq!(c.hot.extra_engines[0].1.trading_state, TradingState::Halted);
}

/// (v3) ⚠ **A forced resume with the link still down** resumes the venue AND starts its windows over,
/// so a link that stays down is acted on again after another grace instead of never (a window acts
/// once per outage, and the old one had acted).
#[test]
fn a_forced_resume_with_the_link_down_restarts_the_windows_and_trips_again() {
    let (mut c, clock) = core_with(link_config(1000, DeadManAction::CancelAllAndHalt));
    submit(&mut c, ARMED.word(), "a1");
    feed(&mut c, &clock, ARMED.word(), FeedStatus::Disconnected, 0);
    c.sweep_link_deadman(2000);
    assert_eq!(cancels_of(&c, "a1"), 1);
    assert_eq!(c.hot.engine.trading_state, TradingState::Halted);

    resume(&mut c, &clock, ARMED.word(), true, 2500);
    assert_eq!(c.hot.engine.trading_state, TradingState::Active, "forced: the venue trades again");
    assert!(!c.cold.link_deadman.as_ref().expect("armed").is_venue_halted(ARMED));

    submit(&mut c, ARMED.word(), "a2");
    c.sweep_link_deadman(3000); // 500 into the restarted window
    assert_eq!(cancels_of(&c, "a2"), 0);
    assert_eq!(c.hot.engine.trading_state, TradingState::Active);
    c.sweep_link_deadman(3600); // 1100 into it, the link never came back
    assert_eq!(cancels_of(&c, "a2"), 1, "the new order is pulled");
    assert_eq!(c.hot.engine.trading_state, TradingState::Halted, "...and the venue halted again");
}

/// (v4) ⚠ **After a restart there is no overlay** (it is not journaled), only a Snapshot that restored the
/// engine `Halted`. The resume then takes the state from the OTHER venues: `Reducing` here, because the
/// drawdown latch holds the sibling there. The sibling is untouched.
#[test]
fn a_resume_after_a_restart_takes_the_state_from_the_other_venues() {
    let (mut c, clock) = core_with(link_config(1000, DeadManAction::CancelAllAndHalt));
    c.hot.engine.trading_state = TradingState::Halted; // as restored from the journal Snapshot
    c.hot.extra_engines[0].1.trading_state = TradingState::Reducing;
    // …and the node's state as `assemble_core` rebuilds it from them (the minimum across the engines).
    c.cold.node_floor = TradingState::Reducing;
    assert!(
        !c.cold.link_deadman.as_ref().expect("armed").is_venue_halted(ARMED),
        "PREMISE: no overlay"
    );

    resume(&mut c, &clock, ARMED.word(), false, 10);

    assert_eq!(c.hot.engine.trading_state, TradingState::Reducing, "never looser than the node");
    assert_eq!(c.hot.extra_engines[0].1.trading_state, TradingState::Reducing);
    let unrecorded = [NoteCoreVenueResumedId::Unrecorded, NoteCoreVenueResumedId::UnrecordedForced]
        .map(|id| word_id(id.word()));
    assert!(
        resumes(&c).iter().any(|r| unrecorded.contains(&r.id)),
        "no recorded prior: {:?}",
        c.hot.recent
    );

    // Active elsewhere: Active here.
    c.hot.engine.trading_state = TradingState::Halted;
    c.hot.extra_engines[0].1.trading_state = TradingState::Active;
    c.cold.node_floor = TradingState::Active;
    resume(&mut c, &clock, ARMED.word(), false, 20);
    assert_eq!(c.hot.engine.trading_state, TradingState::Active);
}

/// (v5) The refusals that need no link: another venue's halt is a NODE-WIDE halt (`resume` lifts it, this
/// verb does not pretend to), and a venue with no `Halted` engine has nothing to resume.
#[test]
fn a_resume_refuses_a_node_wide_halt_and_a_venue_that_is_not_halted() {
    let (mut c, clock) = core_with(link_config(1000, DeadManAction::CancelAllAndHalt));
    c.hot.engine.trading_state = TradingState::Halted;
    c.hot.extra_engines[0].1.trading_state = TradingState::Halted; // the operator's `halt`: every engine
    c.cold.node_floor = TradingState::Halted; // …which `set_trading_state` records as the node's

    resume(&mut c, &clock, ARMED.word(), false, 10);
    assert_eq!(c.hot.engine.trading_state, TradingState::Halted, "left alone");
    assert!(!refused_for(&c, RefusalCoreVenueResumeId::NodeHalt).is_empty(), "{:?}", c.hot.recent);

    c.hot.engine.trading_state = TradingState::Active;
    c.hot.extra_engines[0].1.trading_state = TradingState::Active;
    c.cold.node_floor = TradingState::Active;
    resume(&mut c, &clock, ARMED.word(), false, 20);
    assert!(
        !refused_for(&c, RefusalCoreVenueResumeId::NothingHalted).is_empty(),
        "{:?}",
        c.hot.recent
    );
}

/// (v6) A resume on a core with no link dead-man, for a venue the core does not run, or on a FAULTED core
/// (only an operator `resume` loosens the panic safe state) changes nothing and says why.
#[test]
fn a_resume_is_refused_without_the_switch_for_an_unknown_venue_and_on_a_faulted_core() {
    let (mut c, clock) = core_with(CoreConfig::default());
    c.hot.engine.trading_state = TradingState::Halted;
    resume(&mut c, &clock, ARMED.word(), false, 10);
    assert_eq!(c.hot.engine.trading_state, TradingState::Halted);
    assert!(!refused_for(&c, RefusalCoreVenueResumeId::NotArmed).is_empty(), "{:?}", c.hot.recent);

    let (mut c, clock) = core_with(link_config(1000, DeadManAction::CancelAllAndHalt));
    // A word naming no venue is refused at the control door (`lower_venue`); a roster venue this core
    // mounts no engine of is the one that reaches the core.
    resume(&mut c, &clock, Venue::Okx.word(), false, 10);
    let none = refused_for(&c, RefusalCoreVenueResumeId::NoEngine);
    assert_eq!(
        none.iter().map(|r| param(r, "venue")).collect::<Vec<_>>(),
        [Venue::Okx.word()],
        "{:?}",
        c.hot.recent
    );

    feed(&mut c, &clock, ARMED.word(), FeedStatus::Disconnected, 0);
    c.sweep_link_deadman(2000);
    c.enter_safe_state("test fault".to_string());
    feed(&mut c, &clock, ARMED.word(), FeedStatus::Live, 2100);
    resume(&mut c, &clock, ARMED.word(), false, 2200);
    assert_eq!(c.hot.engine.trading_state, TradingState::Halted, "a faulted core is not resumed");
    assert!(!refused_for(&c, RefusalCoreVenueResumeId::Faulted).is_empty(), "{:?}", c.hot.recent);
}

/// (v7) The verb is NOT journaled: the halt it releases is an overlay the journal never held, so a
/// replay core could not re-apply it (`dispatch`'s `journaled` match).
#[test]
fn a_resume_is_not_journaled() {
    let dir = crate::scratch::Scratch::reserved("resume-venue-not-journaled");
    let mut config = link_config(1000, DeadManAction::CancelAllAndHalt);
    config.journal = Some(crate::runtime::JournalConfig::at(dir.to_path_buf()));
    let (mut c, clock) = core_with(config);
    let before = c.cold.journaled_since_snap;
    resume(&mut c, &clock, ARMED.word(), false, 10);
    assert_eq!(c.cold.journaled_since_snap, before, "ResumeVenue appends nothing to the journal");
    c.dispatch(Ingest::Command(Command::SetTradingState(TradingState::Active)));
    assert_eq!(c.cold.journaled_since_snap, before + 1, "PREMISE: an ordinary command does");
}

// ───────────────────────── the third review of the follow-ups (decision 0180) ─────────────────────────

/// (w1) ⚠ **FINDING 1: `resume-venue B` must not lift a node-wide halt that landed while A was link-halted.**
/// A is link-tripped (prior `Active`); the operator's `halt` keeps A halted (its link is down), makes A's
/// prior `Halted` and halts B. B has no overlay entry, so the verb reads the OTHER venues for the state to
/// return to: A's engine is `Halted` by the latch, and its RECORDED prior is the fact that counts. The
/// old fallback skipped every engine the latch held and read `Active`, so B went `Active` mid-halt.
#[test]
fn a_resume_venue_does_not_lift_a_node_wide_halt_that_landed_on_a_link_halted_venue() {
    let (mut c, clock) = core_with(both_armed_config(DeadManAction::CancelAllAndHalt));
    feed(&mut c, &clock, ARMED.word(), FeedStatus::Disconnected, 0);
    c.sweep_link_deadman(2000);
    assert_eq!(c.hot.engine.trading_state, TradingState::Halted, "PREMISE: A is link-halted");
    assert_eq!(c.hot.extra_engines[0].1.trading_state, TradingState::Active, "PREMISE: B trades");

    clock.store(2100, std::sync::atomic::Ordering::Relaxed);
    c.dispatch(Ingest::Command(Command::SetTradingState(TradingState::Halted))); // the operator's `halt`
    assert_eq!(c.hot.extra_engines[0].1.trading_state, TradingState::Halted, "PREMISE: B halted");
    assert_eq!(
        c.cold.link_deadman.as_ref().expect("armed").prior_of(0),
        Some(TradingState::Halted)
    );

    resume(&mut c, &clock, SIBLING.word(), false, 2200);

    assert_eq!(
        c.hot.extra_engines[0].1.trading_state,
        TradingState::Halted,
        "⚠ the node-wide halt holds"
    );
    assert!(!refused_for(&c, RefusalCoreVenueResumeId::NodeHalt).is_empty(), "{:?}", c.hot.recent);
}

/// (w1b) The same fallback reads A's RECORDED prior when it is not `Halted`: a link-halted A that held
/// `Reducing` (the drawdown latch) before the trip makes B return to `Reducing`, not `Active`; a link-halted
/// A that held `Active` still does not count its own `Halted` (a venue halt is not a fact about the node).
#[test]
fn a_resume_venue_without_an_overlay_reads_the_other_halted_venues_recorded_prior() {
    let (mut c, clock) = core_with(both_armed_config(DeadManAction::CancelAllAndHalt));
    c.raise_trading_state(TradingState::Reducing); // the drawdown latch held the node (A and B)
    feed(&mut c, &clock, ARMED.word(), FeedStatus::Disconnected, 0);
    c.sweep_link_deadman(2000);
    assert_eq!(c.hot.engine.trading_state, TradingState::Halted);
    c.hot.extra_engines[0].1.trading_state = TradingState::Halted; // B as restored from a Snapshot, no overlay

    resume(&mut c, &clock, SIBLING.word(), false, 2100);
    assert_eq!(
        c.hot.extra_engines[0].1.trading_state,
        TradingState::Reducing,
        "never looser than A's prior"
    );

    let (mut c, clock) = core_with(both_armed_config(DeadManAction::CancelAllAndHalt));
    feed(&mut c, &clock, ARMED.word(), FeedStatus::Disconnected, 0);
    c.sweep_link_deadman(2000);
    c.hot.extra_engines[0].1.trading_state = TradingState::Halted;
    resume(&mut c, &clock, SIBLING.word(), false, 2100);
    assert_eq!(
        c.hot.extra_engines[0].1.trading_state,
        TradingState::Active,
        "A's own halt is not the node's"
    );
}

/// (w2) ⚠ **FINDING 2: a node-wide resume that KEEPS a venue halted leaves a `Snapshot` holding it halted.** The
/// journaled `SetTradingState(Active)` replays as "every engine" (a replay core has no link dead-man), so a
/// restore of the Snapshot plus that tail would reopen the venue the live core kept halted. A `Snapshot` written
/// after the fold is the latest base with nothing after it. A resume that keeps nothing writes none.
#[test]
fn a_node_wide_resume_that_keeps_a_venue_halted_leaves_a_snap_holding_it_halted() {
    let dir = crate::scratch::Scratch::reserved("resume-keeps-halt-snap");
    let mut config = both_armed_config(DeadManAction::CancelAllAndHalt);
    config.journal = Some(crate::runtime::JournalConfig::at(dir.to_path_buf()));
    let (mut c, clock) = core_with(config);
    feed(&mut c, &clock, ARMED.word(), FeedStatus::Disconnected, 0);
    c.sweep_link_deadman(2000);

    clock.store(2100, std::sync::atomic::Ordering::Relaxed);
    c.dispatch(Ingest::Command(Command::SetTradingState(TradingState::Active)));
    assert_eq!(
        c.hot.engine.trading_state,
        TradingState::Halted,
        "A stays halted: its link is down"
    );
    assert_eq!(c.hot.extra_engines[0].1.trading_state, TradingState::Active);
    assert_eq!(c.cold.journaled_since_snap, 0, "a Snapshot was written after the partial resume");

    crate::testkit::waiting_out_stalls(|| c.cold.journal.get_mut().expect("journal").flush())
        .expect("flush");
    drop(c); // release the journal's handle before reading it back
    let records =
        vike_journal::Journal::read_all(&dir, &vike_order_sessions::test_support::table())
            .expect("readable journal");
    let cmd = records
        .iter()
        .rposition(|r| {
            matches!(
                r,
                vike_journal::JournalRecord::Command {
                    message: Ingest::Command(Command::SetTradingState(_)),
                    ..
                }
            )
        })
        .expect("the resume is journaled");
    let snap = records
        .iter()
        .rposition(|r| matches!(r, vike_journal::JournalRecord::Snapshot { .. }))
        .expect("a Snapshot");
    assert!(
        snap > cmd,
        "the Snapshot is the LATEST base, after the command: the restore re-folds nothing"
    );
    let vike_journal::JournalRecord::Snapshot { engines, .. } = &records[snap] else {
        unreachable!()
    };
    assert_eq!(engines.len(), 2);
    assert_eq!(engines[0].trading_state, TradingState::Halted, "A is journaled halted");
    assert_eq!(engines[1].trading_state, TradingState::Active, "B resumed");
}

/// (w2b) A node-wide resume that keeps NOTHING (every link up) writes no extra `Snapshot`: the cadence is
/// untouched for the ordinary verb.
#[test]
fn a_node_wide_resume_that_keeps_nothing_writes_no_snap() {
    let dir = crate::scratch::Scratch::reserved("resume-keeps-nothing-no-snap");
    let mut config = both_armed_config(DeadManAction::CancelAllAndHalt);
    config.journal = Some(crate::runtime::JournalConfig::at(dir.to_path_buf()));
    let (mut c, clock) = core_with(config);
    feed(&mut c, &clock, ARMED.word(), FeedStatus::Disconnected, 0);
    c.sweep_link_deadman(2000);
    feed(&mut c, &clock, ARMED.word(), FeedStatus::Live, 2050); // the link is back (not yet swept)
    let before = c.cold.journaled_since_snap;
    c.dispatch(Ingest::Command(Command::SetTradingState(TradingState::Active)));
    assert_eq!(c.hot.engine.trading_state, TradingState::Active);
    assert_eq!(c.cold.journaled_since_snap, before + 1, "just the journaled command, no Snapshot");
}

/// A third-venue engine, for the hot start below.
fn third_engine() -> Engine<RecordingClient<OrderSessions>> {
    engine_on(Venue::Okx, "SOLUSDT", RecordingClient::<OrderSessions>::default())
}

/// (w3) ⚠ **FINDING 3: a link-halted PRIMARY restored from a Snapshot is not a node-wide halt.** After a restart
/// the overlay is gone, so engine 0 reads `Halted` with nothing recording why. A node-wide halt halts EVERY
/// engine, so a `Halted` primary beside an `Active` engine of another venue is that venue's halt: the node
/// state is the loosest the others show. Without it the drawdown latch returned early for the whole node and
/// a hot-started account of ANOTHER venue inherited `Halted`.
#[test]
fn a_restored_halted_primary_beside_an_active_venue_is_not_a_node_wide_halt() {
    let mut config = link_config(1000, DeadManAction::CancelAllAndHalt);
    config.seed_cash = 1000.0;
    config.max_drawdown = Some(0.01);
    let (mut c, _clock) = core_with(config);
    c.cold.engine_door = Some(
        crate::runtime::cold::account_change::engine_of_parcel::<RecordingClient<OrderSessions>>,
    );
    c.hot.engine.trading_state = TradingState::Halted; // as restored from the journal Snapshot
    assert!(
        !c.cold.link_deadman.as_ref().expect("armed").is_venue_halted(ARMED),
        "PREMISE: no overlay"
    );
    assert_eq!(c.cold.node_floor, TradingState::Active, "the other venue shows the node's state");

    // The drawdown latch is armed for the node: a loss on B's book trips it, A stays Halted.
    c.hot.extra_engines[0].1.account.positions.insert(
        (vike_model::InstrumentKey::new(SIBLING, SYMBOL), vike_model::events::PositionSide::Both),
        vike_execution::PositionEntry { size: 100.0, average_price: 100.0, ..Default::default() },
    );
    c.hot.extra_engines[0].1.price_board.set_quote(
        vike_model::InstrumentKey::new(SIBLING, SYMBOL),
        100.0,
        100.5,
        1,
    );
    c.sweep_drawdown_latch(0.01);
    c.hot.extra_engines[0].1.price_board.set_quote(
        vike_model::InstrumentKey::new(SIBLING, SYMBOL),
        50.0,
        50.5,
        2,
    );
    c.sweep_drawdown_latch(0.01);
    assert_eq!(c.hot.extra_engines[0].1.trading_state, TradingState::Reducing, "the latch tripped");
    assert_eq!(c.hot.engine.trading_state, TradingState::Halted, "...and A is still halted");

    // An account of a THIRD venue hot-started now does not inherit A's halt, only the latch.
    c.apply_account_change(AccountChange::add_engine(100.0, third_engine()), 20);
    let added = c.hot.extra_engines.len();
    assert_eq!(c.engine(added).trading_state, TradingState::Reducing);
}

/// (w3b) The other side: a primary `Halted` beside engines that are `Halted` too (the operator's `halt`, the
/// silence dead-man, the panic safe state), or alone on its venue, IS the node's halt: nothing latches and a
/// hot-started account of another venue inherits `Halted`.
#[test]
fn a_halted_primary_beside_halted_engines_or_alone_is_still_a_node_wide_halt() {
    // Both engines come up `Halted` (as restored from a Snapshot): `assemble_core` rebuilds the node's state
    // from them, and a uniform halt is the node's.
    let halted = |venue| {
        let mut e = engine_for(venue);
        e.trading_state = TradingState::Halted;
        e
    };
    let mut c = core_of(
        halted(ARMED),
        vec![(1.0, halted(SIBLING))],
        link_config(1000, DeadManAction::CancelAllAndHalt),
    );
    c.cold.engine_door = Some(
        crate::runtime::cold::account_change::engine_of_parcel::<RecordingClient<OrderSessions>>,
    );
    assert_eq!(c.cold.node_floor, TradingState::Halted);
    c.apply_account_change(AccountChange::add_engine(100.0, third_engine()), 20);
    assert_eq!(c.engine(c.hot.extra_engines.len()).trading_state, TradingState::Halted);

    // A node with one venue has no other to read.
    let solo =
        core_of(halted(ARMED), Vec::new(), link_config(1000, DeadManAction::CancelAllAndHalt));
    assert_eq!(solo.cold.node_floor, TradingState::Halted);
}

/// (w4) ⚠ **FINDING 4: the node-wide resume and the sweep agree about a link remembered down across
/// idleness.** A price-only venue trips, goes idle, and a `Disconnected` disclosed while it holds nothing is
/// only REMEMBERED (a dormant entry, no window). `take_recovered` releases such a venue at the next sweep
/// (decision 0180's "discarded as idle is a release"), so a node-wide `resume` must not log
/// `RESUME LEFT <venue> HALTED` for a halt that ends within a sweep: it simply resumes the venue.
#[test]
fn a_node_wide_resume_does_not_claim_to_keep_a_venue_whose_link_is_only_remembered_down() {
    let (mut c, clock) = core_with(price_only_config(
        DeadManAction::CancelAllAndHalt,
        &[ARMED.word()],
        &[ARMED.word()],
    ));
    submit(&mut c, ARMED.word(), "a1");
    feed_stream(&mut c, &clock, ARMED.word(), "ticks", FeedStatus::Disconnected, 0);
    c.sweep_link_deadman(2000);
    assert_eq!(c.hot.engine.trading_state, TradingState::Halted, "PREMISE: the venue tripped");
    c.hot.engine.registry.clear(); // nothing is held any more: the venue is idle
    feed_stream(&mut c, &clock, ARMED.word(), "ticks", FeedStatus::Live, 2100); // the window closes...
    feed_stream(&mut c, &clock, ARMED.word(), "ticks", FeedStatus::Disconnected, 2200); // ...and the link drops idle
    let ldm = c.cold.link_deadman.as_ref().expect("armed");
    assert!(
        ldm.is_dormant(ARMED, SYMBOL, VENUE_SOURCE) && !ldm.is_down(ARMED, SYMBOL, VENUE_SOURCE)
    );
    assert!(ldm.is_venue_halted(ARMED), "PREMISE: no sweep has released the venue yet");

    clock.store(2300, std::sync::atomic::Ordering::Relaxed);
    c.dispatch(Ingest::Command(Command::SetTradingState(TradingState::Active)));

    assert_eq!(
        c.hot.engine.trading_state,
        TradingState::Active,
        "the resume reopens the idle venue"
    );
    assert!(venues_of(&c, NoteCoreLivenessId::ResumeLeftHalted).is_empty(), "{:?}", c.hot.recent);
    assert!(!c.cold.link_deadman.as_ref().expect("armed").is_venue_halted(ARMED));
    c.sweep_link_deadman(2400);
    assert_eq!(c.hot.engine.trading_state, TradingState::Active, "the sweep agrees");
}
