//! A trip: the venue-scoped cancel, the venue halt and its release, the real venue table, every account.

use super::*;

/// (a) FEATURE ABSENT builds nothing. The default config constructs no latch, and the sweep is a
/// complete no-op even called directly — the byte-identical claim, asserted rather than assumed.
#[test]
fn an_absent_config_builds_no_latch_and_the_sweep_does_nothing() {
    let (mut c, clock) = core_with(CoreConfig::default());
    assert!(c.cold.link_deadman.is_none(), "default config builds no link dead-man");
    submit(&mut c, ARMED.word(), "c1");
    feed(&mut c, &clock, ARMED.word(), FeedStatus::Live, 0);
    feed(&mut c, &clock, ARMED.word(), FeedStatus::Disconnected, 0);
    c.sweep_link_deadman(1_000_000_000);
    assert!(c.hot.engine.client.cancels.is_empty(), "a disabled switch must never cancel anything");
    assert_eq!(c.hot.engine.trading_state, TradingState::Active, "...and must never halt");
}

/// (b) ⚠ **The scoping claim.** A link death on venue A cancels A's orders that can open (every order here does; a
/// reduce-only one stays, decision 0343, `keeps_reduce_only.rs`) and leaves B's alone. This is the one behaviour that
/// distinguishes this switch from the silence one, whose trip reaches every venue.
#[test]
fn a_trip_cancels_only_the_venue_whose_link_died() {
    let (mut c, clock) = core_with(link_config(1000, DeadManAction::CancelAll));
    submit(&mut c, ARMED.word(), "a1");
    submit(&mut c, ARMED.word(), "a2");
    submit(&mut c, SIBLING.word(), "b1");

    feed(&mut c, &clock, ARMED.word(), FeedStatus::Live, 0);
    feed(&mut c, &clock, ARMED.word(), FeedStatus::Disconnected, 0);

    c.sweep_link_deadman(500);
    assert!(c.hot.engine.client.cancels.is_empty(), "still inside the grace ⇒ no cancel");

    c.sweep_link_deadman(2000);
    let mut cancelled = c.hot.engine.client.cancels.clone();
    cancelled.sort();
    assert_eq!(
        cancelled,
        vec!["a1".to_string(), "a2".to_string()],
        "every opening order of the dead venue"
    );
    assert!(
        c.hot.extra_engines[0].1.client.cancels.is_empty(),
        "the SIBLING venue's link is up — its book must survive, or this is the silence switch \
         with extra steps"
    );
    assert_eq!(c.hot.engine.trading_state, TradingState::Active, "CancelAll does not engage HALT");

    c.sweep_link_deadman(3000);
    assert_eq!(c.hot.engine.client.cancels.len(), 2, "no re-fire within the same outage");
}

/// (i) ⚠ **THE PRODUCTION SEQUENCE: the mount's very FIRST `StreamStatus` is the `Disconnected`,
/// and it trips.** Every other test here injects a `Live` first, which is convenient and is NOT
/// what a bridge does: `vike_bridge_core::stream_health`'s `StreamHealth::recover` returns `None`
/// when no gap is open, so a first successful connect discloses nothing and `Live` exists only to
/// CLOSE a gap. A latch gated on a prior `Live` was therefore blind to the first socket death of a
/// mount — the outage that never recovers, i.e. the one this switch exists for. Nothing else in
/// this file can fail when that regresses.
#[test]
fn the_first_link_death_of_a_mount_trips_with_no_prior_live() {
    let (mut c, clock) = core_with(link_config(1000, DeadManAction::CancelAll));
    submit(&mut c, ARMED.word(), "a1");
    submit(&mut c, SIBLING.word(), "b1");

    feed(&mut c, &clock, ARMED.word(), FeedStatus::Disconnected, 0); // the FIRST status of the process
    c.sweep_link_deadman(500);
    assert!(c.hot.engine.client.cancels.is_empty(), "still inside the grace");

    c.sweep_link_deadman(2000);
    assert_eq!(
        c.hot.engine.client.cancels,
        vec!["a1".to_string()],
        "a socket that came up, died and never came back must still cancel its opening orders"
    );
    assert!(c.hot.extra_engines[0].1.client.cancels.is_empty(), "...and only that venue's");
}

/// (j) ⚠ **THE NEWLY-COVERED VENUES, end to end, over the REAL per-venue table and the REAL stream
/// label a CEX tick pump stamps.** Every other test in this file names two invented venues and
/// hand-builds the armed set, which proves the latch and proves nothing about whether a venue a
/// real daemon mounts can reach it. This one mounts `binance` beside `oanda`, folds the
/// around-the-clock half of the armed set out of `vike_venues::link_deadman_default` (`is_on`; oanda is
/// armed on market hours only, decision 0336, whose clock `link_deadman/market_hours.rs` proves), and
/// drives the disconnect under the `"ticks"` label the pump actually sends.
///
/// The claim, in the direction that can silently go wrong: the CRYPTO venue's book is pulled and
/// the FX venue's book SURVIVES — asserted positively, because a switch that pulled both would look
/// identical to a working one from the tripping venue's side, and pulling an FX book on a crypto
/// link death is precisely the class of over-reach decision 0038 exists to refuse.
#[test]
fn a_disclosed_binance_drop_pulls_its_book_and_leaves_the_fx_venue_alone() {
    // The around-the-clock fold, over the REAL table: `binance` is Armed, `oanda` is
    // SessionBounded (armed while its market is open, which this test leaves out).
    let venues: std::collections::HashSet<Venue> = [Venue::Binance, Venue::Oanda]
        .into_iter()
        .filter(|v| vike_venues::link_deadman_default(*v).is_on())
        .collect();
    assert_eq!(
        venues,
        [Venue::Binance].into_iter().collect::<std::collections::HashSet<_>>(),
        "the table itself must arm binance around the clock and not oanda — if this line moved, \
         the rest of this test is measuring something else"
    );

    let (mut c, clock) = core_with_venues(
        CoreConfig {
            link_deadman: Some(DeadManLinkConfig {
                grace: std::time::Duration::from_millis(1000),
                action: DeadManAction::CancelAll,
                venues,
                clock: None,
            }),
            ..Default::default()
        },
        Venue::Binance,
        Venue::Oanda,
    );
    submit(&mut c, "binance", "btc-bid");
    submit(&mut c, "binance", "btc-ask");
    submit(&mut c, "oanda", "eur-bid");

    // The production sequence for this lane: the pump's FIRST disclosure is the disconnect (it
    // emits `Live` only to close a gap), stamped with the label it really sends.
    feed_stream(&mut c, &clock, "binance", "ticks", FeedStatus::Disconnected, 0);
    c.sweep_link_deadman(500);
    assert!(c.hot.engine.client.cancels.is_empty(), "still inside the grace");

    c.sweep_link_deadman(2000);
    let mut cancelled = c.hot.engine.client.cancels.clone();
    cancelled.sort();
    assert_eq!(
        cancelled,
        vec!["btc-ask".to_string(), "btc-bid".to_string()],
        "every opening order of the dead venue is cancelled"
    );
    assert!(
        c.hot.extra_engines[0].1.client.cancels.is_empty(),
        "⚠ the FX venue's orders SURVIVE — its own link never died, and a crypto socket death may \
         not reach across venues"
    );

    // …and an oanda disconnect on the same core cancels NOTHING at all, because that venue is not
    // in THIS armed set: the FX half of the claim, in the other direction.
    feed_stream(&mut c, &clock, "oanda", "quotes", FeedStatus::Disconnected, 3000);
    c.sweep_link_deadman(1_000_000);
    assert!(
        c.hot.extra_engines[0].1.client.cancels.is_empty(),
        "a venue outside the armed set never has its book pulled"
    );
}

/// (c) ⚠ **`CancelAllAndHalt` halts ONLY the venue whose link died** (owner ruling 2026-10-18,
/// decision 0180): the dead venue's engine is `Halted`, the sibling keeps trading — an order is
/// ADMITTED on it, and refused on the dead venue — and no sentinel file is anywhere (the config no
/// longer even names one). The venue is released when its link is Live again.
#[test]
fn a_trip_halts_only_the_venue_whose_link_died() {
    let (mut c, clock) = core_with(link_config(1000, DeadManAction::CancelAllAndHalt));
    submit(&mut c, ARMED.word(), "a1");
    submit(&mut c, SIBLING.word(), "b1");
    feed(&mut c, &clock, ARMED.word(), FeedStatus::Live, 0);
    feed(&mut c, &clock, ARMED.word(), FeedStatus::Disconnected, 0);

    c.sweep_link_deadman(2000);
    assert_eq!(
        c.hot.engine.client.cancels,
        vec!["a1".to_string()],
        "the halt trip still cancels first"
    );
    assert!(
        c.hot.extra_engines[0].1.client.cancels.is_empty(),
        "the sibling's orders are not cancelled"
    );
    assert_eq!(c.hot.engine.trading_state, TradingState::Halted, "the dead venue is halted");
    assert_eq!(
        c.hot.extra_engines[0].1.trading_state,
        TradingState::Active,
        "⚠ the sibling venue is NOT halted: a link loss on one venue never stops another"
    );
    assert!(c.cold.link_deadman.as_ref().expect("armed").is_venue_halted(ARMED));

    // Fail closed for THAT venue, open for the other: the gate refuses an opening order on the
    // dead venue and admits one on the sibling.
    let before = c.hot.engine.client.submissions.len();
    submit(&mut c, ARMED.word(), "a2");
    assert_eq!(
        c.hot.engine.client.submissions.len(),
        before,
        "the halted venue's opening order is refused"
    );
    let before = c.hot.extra_engines[0].1.client.submissions.len();
    submit(&mut c, SIBLING.word(), "b2");
    assert_eq!(
        c.hot.extra_engines[0].1.client.submissions.len(),
        before + 1,
        "the sibling still trades"
    );

    // Still down at later sweeps: still halted, and the cancel is not re-fired for this outage.
    c.sweep_link_deadman(5000);
    assert_eq!(c.hot.engine.trading_state, TradingState::Halted);
    assert_eq!(cancels_of(&c, "a1"), 1);
}

/// (c2) ⚠ **A `Live` re-arms the venue**: once every link of the halted venue is up, the next sweep
/// puts its engines back to the state each held BEFORE the halt, and the venue trades again. While a
/// second source of the venue is still down the venue stays halted.
#[test]
fn a_halted_venue_is_released_when_its_links_are_live_again() {
    let (mut c, clock) = core_with(link_config(1000, DeadManAction::CancelAllAndHalt));
    submit(&mut c, ARMED.word(), "a1");
    feed_stream(&mut c, &clock, ARMED.word(), "ticks", FeedStatus::Disconnected, 0);
    feed_stream(
        &mut c,
        &clock,
        ARMED.word(),
        StreamWord::STRATEGY_LINK,
        FeedStatus::Disconnected,
        0,
    );
    c.sweep_link_deadman(2000);
    assert_eq!(c.hot.engine.trading_state, TradingState::Halted);

    // One source back, the other still down: the venue stays halted.
    feed_stream(&mut c, &clock, ARMED.word(), "ticks", FeedStatus::Live, 2100);
    c.sweep_link_deadman(2200);
    assert_eq!(
        c.hot.engine.trading_state,
        TradingState::Halted,
        "a link of the venue is still down"
    );

    // The last link back: released at the next sweep, and the venue is no longer marked halted.
    feed_stream(&mut c, &clock, ARMED.word(), StreamWord::STRATEGY_LINK, FeedStatus::Live, 2300);
    c.sweep_link_deadman(2400);
    assert_eq!(c.hot.engine.trading_state, TradingState::Active, "re-armed");
    assert!(!c.cold.link_deadman.as_ref().expect("armed").is_venue_halted(ARMED));
    let before = c.hot.engine.client.submissions.len();
    submit(&mut c, ARMED.word(), "a2");
    assert_eq!(
        c.hot.engine.client.submissions.len(),
        before + 1,
        "the re-armed venue trades again"
    );

    // A NEW outage trips and halts again: the re-arm left the switch armed.
    feed_stream(&mut c, &clock, ARMED.word(), "ticks", FeedStatus::Disconnected, 3000);
    c.sweep_link_deadman(4500);
    assert_eq!(c.hot.engine.trading_state, TradingState::Halted);
}

/// (c3) ⚠ **Re-arming never loosens**: an engine that was already `Reducing` (the drawdown latch) or
/// `Halted` (the operator) when the link died returns to THAT state, not to `Active`; and a
/// node-wide raise (the drawdown latch) while the venue is link-halted raises the state it returns to.
#[test]
fn a_released_venue_returns_to_the_state_it_held_before_the_halt() {
    let (mut c, clock) = core_with(link_config(1000, DeadManAction::CancelAllAndHalt));
    c.hot.engine.trading_state = TradingState::Reducing;
    c.cold.node_floor = TradingState::Reducing; // the drawdown latch held the node (`raise_trading_state`)
    feed(&mut c, &clock, ARMED.word(), FeedStatus::Disconnected, 0);
    c.sweep_link_deadman(2000);
    assert_eq!(c.hot.engine.trading_state, TradingState::Halted);
    assert_eq!(c.cold.node_floor, TradingState::Reducing, "the node's state is the prior one");
    feed(&mut c, &clock, ARMED.word(), FeedStatus::Live, 2100);
    c.sweep_link_deadman(2200);
    assert_eq!(
        c.hot.engine.trading_state,
        TradingState::Reducing,
        "back to Reducing, never Active"
    );

    // An operator halt that predates the trip survives the re-arm.
    c.hot.engine.trading_state = TradingState::Halted;
    feed(&mut c, &clock, ARMED.word(), FeedStatus::Disconnected, 3000);
    c.sweep_link_deadman(5000);
    feed(&mut c, &clock, ARMED.word(), FeedStatus::Live, 5100);
    c.sweep_link_deadman(5200);
    assert_eq!(c.hot.engine.trading_state, TradingState::Halted, "an earlier halt is not loosened");

    // A node-wide raise while the venue is link-halted: the engine stays Halted, the prior rises.
    c.hot.engine.trading_state = TradingState::Active;
    feed(&mut c, &clock, ARMED.word(), FeedStatus::Disconnected, 6000);
    c.sweep_link_deadman(8000);
    assert_eq!(c.hot.engine.trading_state, TradingState::Halted);
    c.raise_trading_state(TradingState::Reducing);
    assert_eq!(c.hot.engine.trading_state, TradingState::Halted);
    assert_eq!(
        c.hot.extra_engines[0].1.trading_state,
        TradingState::Reducing,
        "the sibling is raised"
    );
    feed(&mut c, &clock, ARMED.word(), FeedStatus::Live, 8100);
    c.sweep_link_deadman(8200);
    assert_eq!(
        c.hot.engine.trading_state,
        TradingState::Reducing,
        "released into the raised state"
    );
}

/// (c4) ⚠ **The operator's `SetTradingState` is the operator's**: an explicit state is applied to every
/// engine and nothing re-arms over it, not even on a later `Live` (while the link is down the venue's
/// overlay keeps the operator's state as its prior, so the re-arm is a no-op). The resume verb
/// (`Active`), with the link up, clears it, and a fresh outage after it halts the venue again.
#[test]
fn an_explicit_trading_state_replaces_the_venue_halt() {
    let (mut c, clock) = core_with(link_config(1000, DeadManAction::CancelAllAndHalt));
    feed(&mut c, &clock, ARMED.word(), FeedStatus::Disconnected, 0);
    c.sweep_link_deadman(2000);
    assert_eq!(c.hot.engine.trading_state, TradingState::Halted);

    c.dispatch(Ingest::Command(Command::SetTradingState(TradingState::Halted)));
    assert_eq!(
        c.cold.link_deadman.as_ref().expect("armed").prior_of(0),
        Some(TradingState::Halted),
        "overlay replaced: the operator's state is what the venue returns to"
    );
    feed(&mut c, &clock, ARMED.word(), FeedStatus::Live, 2100);
    c.sweep_link_deadman(2200);
    assert_eq!(
        c.hot.engine.trading_state,
        TradingState::Halted,
        "the operator's halt is the operator's"
    );
    assert_eq!(c.hot.extra_engines[0].1.trading_state, TradingState::Halted);

    c.dispatch(Ingest::Command(Command::SetTradingState(TradingState::Active)));
    assert_eq!(c.hot.engine.trading_state, TradingState::Active, "the resume verb clears it");
    feed(&mut c, &clock, ARMED.word(), FeedStatus::Disconnected, 3000);
    c.sweep_link_deadman(5000);
    assert_eq!(c.hot.engine.trading_state, TradingState::Halted, "a later outage halts again");
    assert_eq!(c.hot.extra_engines[0].1.trading_state, TradingState::Active);
}

/// (c5) ⚠ **A faulted core is never re-armed**: a primary halted for its venue's dead link is not a
/// halted node (`node_floor` stays `Active`), but once the panic safe state has halted
/// the core, a later `Live` must not release anything.
#[test]
fn a_faulted_core_is_not_rearmed_by_a_live() {
    let (mut c, clock) = core_with(link_config(1000, DeadManAction::CancelAllAndHalt));
    feed(&mut c, &clock, ARMED.word(), FeedStatus::Disconnected, 0);
    c.sweep_link_deadman(2000);
    assert_eq!(c.cold.node_floor, TradingState::Active, "one dead venue is not a halted node");

    c.enter_safe_state("test fault".to_string());
    feed(&mut c, &clock, ARMED.word(), FeedStatus::Live, 2100);
    c.sweep_link_deadman(2200);
    assert_eq!(c.hot.engine.trading_state, TradingState::Halted, "a faulted core is not re-armed");
    assert_eq!(c.hot.extra_engines[0].1.trading_state, TradingState::Halted);
}

/// (c6) ⚠ **A restart with the link down**: a fresh core (no latch history, as after a process
/// restart) whose very first status is `Disconnected` trips after the grace and halts that venue
/// alone — and an engine the journal restored `Halted` is still `Halted` after the link comes
/// back (the restart never loosens, `boot_restore`'s rule).
#[test]
fn a_boot_with_a_down_link_halts_that_venue_after_the_grace_and_a_restored_halt_stays() {
    let (mut c, clock) = core_with(link_config(1000, DeadManAction::CancelAllAndHalt));
    c.hot.engine.trading_state = TradingState::Halted; // as restored from the journal Snapshot
    submit(&mut c, SIBLING.word(), "b1");
    feed(&mut c, &clock, ARMED.word(), FeedStatus::Disconnected, 0); // the first status of the process
    c.sweep_link_deadman(500);
    assert!(
        !c.cold.link_deadman.as_ref().expect("armed").is_venue_halted(ARMED),
        "inside the grace"
    );
    c.sweep_link_deadman(2000);
    assert!(c.cold.link_deadman.as_ref().expect("armed").is_venue_halted(ARMED));
    assert_eq!(
        c.hot.extra_engines[0].1.trading_state,
        TradingState::Active,
        "the sibling trades on"
    );
    feed(&mut c, &clock, ARMED.word(), FeedStatus::Live, 2100);
    c.sweep_link_deadman(2200);
    assert_eq!(
        c.hot.engine.trading_state,
        TradingState::Halted,
        "the restored halt is not loosened"
    );
}

/// (d) An ordinary reconnect — `Disconnected` then `Live` inside the grace — is silent all the way
/// through the real dispatch arm, and a LATER sweep cannot resurrect the closed window.
#[test]
fn an_ordinary_reconnect_through_the_dispatch_arm_cancels_nothing() {
    let (mut c, clock) = core_with(link_config(1000, DeadManAction::CancelAllAndHalt));
    submit(&mut c, ARMED.word(), "a1");
    feed(&mut c, &clock, ARMED.word(), FeedStatus::Live, 0);
    feed(&mut c, &clock, ARMED.word(), FeedStatus::Disconnected, 100);
    c.sweep_link_deadman(600);
    feed(&mut c, &clock, ARMED.word(), FeedStatus::Live, 700);

    c.sweep_link_deadman(10_000);
    assert!(
        c.hot.engine.client.cancels.is_empty(),
        "a reconnect inside the grace must cancel nothing"
    );
    assert_eq!(c.hot.engine.trading_state, TradingState::Active);
}

/// (e) ⚠ **`Stale` through the real arm.** A weekend of `Stale` on an armed venue cancels nothing
/// — the property the whole re-ruling turns on, asserted at the RUNTIME level and not only on the
/// latch, because the dispatch arm is where a future "handle Stale too" edit would land.
#[test]
fn a_weekend_of_stale_cancels_nothing() {
    let (mut c, clock) = core_with(link_config(1000, DeadManAction::CancelAllAndHalt));
    submit(&mut c, ARMED.word(), "a1");
    feed(&mut c, &clock, ARMED.word(), FeedStatus::Live, 0);
    for t in [1_000, 60_000, 3_600_000, 172_800_000] {
        feed(&mut c, &clock, ARMED.word(), FeedStatus::Stale, t);
        c.sweep_link_deadman(t);
    }
    assert!(
        c.hot.engine.client.cancels.is_empty(),
        "48 h of Stale is a closed market, not a dead link"
    );
    assert_eq!(c.hot.engine.trading_state, TradingState::Active);
}

/// (g) ⚠ **The trip ROUTES by venue, and this is the direction that can silently go wrong.** Every
/// other test here arms the venue that happens to be engine 0, so a cancel mis-routed to engine 0
/// would still look right. Arm the SIBLING instead — the venue on an EXTRA engine — and the claim
/// becomes falsifiable: the trip names each engine of the venue to `CoreThread::cancel_engine_opening`,
/// and an engine index that fell back to 0 is exactly what would cancel the wrong venue's book while
/// reporting success.
#[test]
fn a_trip_on_a_venue_that_is_not_engine_zero_cancels_that_engines_book() {
    let (mut c, clock) = core_with(CoreConfig {
        link_deadman: Some(DeadManLinkConfig {
            grace: std::time::Duration::from_millis(1000),
            action: DeadManAction::CancelAll,
            venues: [SIBLING].into_iter().collect(),
            clock: None,
        }),
        ..Default::default()
    });
    submit(&mut c, ARMED.word(), "a1");
    submit(&mut c, SIBLING.word(), "b1");
    feed(&mut c, &clock, SIBLING.word(), FeedStatus::Live, 0);
    feed(&mut c, &clock, SIBLING.word(), FeedStatus::Disconnected, 0);

    c.sweep_link_deadman(2000);
    assert_eq!(
        c.hot.extra_engines[0].1.client.cancels,
        vec!["b1".to_string()],
        "the cancel must land on the engine whose venue's link died, not on engine 0"
    );
    assert!(
        c.hot.engine.client.cancels.is_empty(),
        "engine 0's venue is still up — its book must survive"
    );
}

/// (h) ⚠ **TWO ACCOUNTS OF ONE EXCHANGE, and the reason the trip does not reuse the account-scoped
/// `MassCancel` routing.** A link death is a fact about the EXCHANGE: both engines' orders rest
/// behind the one dead socket, so both books must be pulled. `cold/exit.rs`'s `MassCancel { venue:
/// Some(v) }` arm resolves ONE engine through `route_of_venue`, whose fallback is
/// `AccountRef::sole_account_of` — the venue's DEFAULT account — so the labelled account's book
/// survived. The shape is not hypothetical: `vike_tradehub_core::make_engine_accounts` builds it from an
/// `[accounts]` table, and the default account is frequently the paper one while the labelled one
/// carries the credentials, i.e. the old spelling cancelled a paper book and left the live orders
/// resting. `sweep_link_deadman` fans over `engines_of_venue` instead, and this test is what makes
/// the difference falsifiable.
///
/// ⚠ That description of the arm is HISTORY: it fans over `CoreThread::exit_scope_engines` now,
/// because the panic button carried the identical defect
/// (`crates/vike-core/src/runtime/tests/mount_account/core_minted_orders.rs`'s `a_venue_scoped_market_exit_reaches_each_account_of_the_exchange`).
/// This test is still load-bearing — the sweep names each engine explicitly, so what it asserts is
/// that the SWEEP reaches both accounts, not that the arm would have. The trip sends no `MassCancel`
/// at all now: it cancels each engine's opening orders by key (`CoreThread::cancel_engine_opening`,
/// decision 0343).
#[test]
fn a_trip_cancels_every_account_of_the_dead_venue() {
    let clock: StepClock = Arc::new(std::sync::atomic::AtomicI64::new(0));
    let read = Arc::clone(&clock);
    let mut config = link_config(1000, DeadManAction::CancelAll);
    config.clock = Box::new(move || read.load(std::sync::atomic::Ordering::Relaxed));
    let market = Arc::new(MarketConflation {
        state: Mutex::new(MarketConflationState::default()),
        drops: AtomicU64::new(0),
    });
    // Both engines carry the SAME `venue` (the canonical exchange id the payload routes on) and
    // DIFFERENT `route_key`s — exactly what `make_engine_accounts` stamps, and what makes
    // `RARE_MULTI_ACCOUNT` true.
    let engine = engine_for(ARMED);
    let mut labelled = engine_for(ARMED);
    labelled.route_key = vike_execution::testing::account_key(&format!("{ARMED}#ALT"));
    let snapshot = Arc::new(ArcSwap::from_pointee(CoreSnapshot::empty(
        engine.venue.word(),
        &engine.symbol,
        vike_order_sessions::test_support::table(),
    )));
    let mut c = assemble_core(
        engine,
        vec![(1.0, labelled)],
        config,
        market,
        snapshot,
        Arc::new(AtomicU64::new(0)),
    );

    // One resting order on each account. ⚠ BOTH are addressed by ENGINE INDEX, and the default
    // account's used to go through the payload route: since Stage 1 of the account-routing spec an
    // account-less submit naming a venue this process runs two accounts of is REFUSED rather than
    // sent to the default book, so `submit(&mut c, ARMED, ..)` would place no order here and this
    // test would prove nothing. Nothing about the DEAD-MAN changed — it cancels per engine, each
    // engine's own orders by key, which is the whole point of the assertions below.
    c.apply_intent_routed(
        OrderIntent::Submit(Box::new(OrderRequest {
            order_client_id: key("default-acct"),
            venue: ARMED,
            symbol: SYMBOL.into(),
            side: 1,
            qty: 1.0,
            order_type: vike_model::OrderType::Market,
            ..Default::default()
        })),
        0,
        OrderCancelIntent::Unspecified,
        EngineRoute::Engine(0),
    );
    c.apply_intent_routed(
        OrderIntent::Submit(Box::new(OrderRequest {
            order_client_id: key("labelled-acct"),
            venue: ARMED,
            symbol: SYMBOL.into(),
            side: 1,
            qty: 1.0,
            order_type: vike_model::OrderType::Market,
            ..Default::default()
        })),
        0,
        OrderCancelIntent::Unspecified,
        EngineRoute::Engine(1),
    );
    assert_eq!(
        c.hot.extra_engines[0].1.client.submissions.len(),
        1,
        "the labelled account really is holding an order — otherwise this test proves nothing"
    );

    feed(&mut c, &clock, ARMED.word(), FeedStatus::Live, 0);
    feed(&mut c, &clock, ARMED.word(), FeedStatus::Disconnected, 0);
    c.sweep_link_deadman(2000);

    assert_eq!(
        c.hot.engine.client.cancels,
        vec!["default-acct".to_string()],
        "the default account's opening order is cancelled"
    );
    assert_eq!(
        c.hot.extra_engines[0].1.client.cancels,
        vec!["labelled-acct".to_string()],
        "...and so is the LABELLED account's — its orders rest behind the same dead socket"
    );
}

/// (h2) **A venue whose DEFAULT account does not run: its one labelled account's book is pulled and halted**
/// (the CI box, 2026-12-23: `bybit` inactive, the maker on `bybit#DEMO`). The sweep fans over `engines_of_venue`, which
/// used to answer the default account first and the others only on a multi-account core, so a venue's ONE labelled
/// account was no engine of it: the trip said "no engine of the venue" and its orders rested behind the dead link.
#[test]
fn a_trip_pulls_the_labelled_account_of_a_venue_whose_default_account_does_not_run() {
    let clock: StepClock = Arc::new(std::sync::atomic::AtomicI64::new(0));
    let read = Arc::clone(&clock);
    let mut config = link_config(1000, DeadManAction::CancelAllAndHalt);
    config.clock = Box::new(move || read.load(std::sync::atomic::Ordering::Relaxed));
    let mut labelled = engine_for(ARMED);
    labelled.route_key = vike_execution::testing::account_key(&format!("{ARMED}#ALT"));
    // the composition root's order: another venue's account started first, the labelled one after it
    let mut c = core_of(engine_for(SIBLING), vec![(1.0, labelled)], config);
    c.apply_intent_routed(
        OrderIntent::Submit(Box::new(OrderRequest {
            order_client_id: key("labelled-acct"),
            venue: ARMED,
            symbol: SYMBOL.into(),
            side: 1,
            qty: 1.0,
            order_type: vike_model::OrderType::Market,
            ..Default::default()
        })),
        0,
        OrderCancelIntent::Unspecified,
        EngineRoute::Engine(1),
    );
    assert_eq!(c.hot.extra_engines[0].1.client.submissions.len(), 1, "PREMISE: ALT holds an order");

    feed(&mut c, &clock, ARMED.word(), FeedStatus::Live, 0);
    feed(&mut c, &clock, ARMED.word(), FeedStatus::Disconnected, 0);
    c.sweep_link_deadman(2000);

    let alt = &c.hot.extra_engines[0].1;
    let mut wrong = Vec::new();
    if alt.client.cancels != vec!["labelled-acct".to_string()] {
        wrong.push(format!("ALT's book was not pulled: cancels {:?}", alt.client.cancels));
    }
    if alt.trading_state != TradingState::Halted {
        wrong.push(format!("ALT was not halted: {:?}", alt.trading_state));
    }
    assert!(c.hot.engine.client.cancels.is_empty(), "the sibling venue's book survives");
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// (f) A status change on an UNARMED venue reaches the latch and is dropped: the sibling's link
/// can die for as long as it likes without ever cancelling anything.
#[test]
fn an_unarmed_venues_link_death_is_ignored() {
    let (mut c, clock) = core_with(link_config(1000, DeadManAction::CancelAllAndHalt));
    submit(&mut c, ARMED.word(), "a1");
    submit(&mut c, SIBLING.word(), "b1");
    feed(&mut c, &clock, SIBLING.word(), FeedStatus::Live, 0);
    feed(&mut c, &clock, SIBLING.word(), FeedStatus::Disconnected, 0);

    c.sweep_link_deadman(1_000_000);
    assert!(c.hot.engine.client.cancels.is_empty());
    assert!(c.hot.extra_engines[0].1.client.cancels.is_empty(), "an unarmed venue can never trip");
    assert_eq!(c.hot.engine.trading_state, TradingState::Active);
}

/// (o2) ⚠ **Two venues tripping in ONE sweep act in the words' order**, the order the latch had when its keys
/// were the words: `sim` before `user`, although `user` is declared (and coded) first. The ring note names the
/// windows in that order, each venue's book is pulled once, and the release says `sim` first too.
#[test]
fn two_venues_tripping_in_one_sweep_act_in_the_words_order() {
    let (mut c, clock) = core_with(both_armed_config(DeadManAction::CancelAllAndHalt));
    submit(&mut c, ARMED.word(), "a1");
    submit(&mut c, SIBLING.word(), "b1");
    feed(&mut c, &clock, SIBLING.word(), FeedStatus::Disconnected, 0);
    feed(&mut c, &clock, ARMED.word(), FeedStatus::Disconnected, 0);
    c.sweep_link_deadman(2000);

    let trips =
        [NoteCoreLivenessId::LinkDeadmanTripped, NoteCoreLivenessId::LinkDeadmanTrippedHalted]
            .iter()
            .flat_map(|id| said_note(&c, id.word()))
            .map(|n| listed(&n, "links"))
            .collect::<Vec<_>>();
    assert!(
        trips
            .contains(&vec!["sim/BTCUSDT [Venue]".to_string(), "user/BTCUSDT [Venue]".to_string()]),
        "{:?}",
        c.hot.recent
    );
    assert_eq!(c.hot.engine.client.cancels, vec!["a1".to_string()]);
    assert_eq!(c.hot.extra_engines[0].1.client.cancels, vec!["b1".to_string()]);

    feed(&mut c, &clock, SIBLING.word(), FeedStatus::Live, 2100);
    feed(&mut c, &clock, ARMED.word(), FeedStatus::Live, 2100);
    c.sweep_link_deadman(2200);
    let rearmed = venues_of(&c, NoteCoreLivenessId::LinkDeadmanRearmed);
    let at = |venue: &str| rearmed.iter().position(|v| v == venue).expect(venue);
    assert!(at("sim") < at("user"), "{:?}", c.hot.recent);
}
