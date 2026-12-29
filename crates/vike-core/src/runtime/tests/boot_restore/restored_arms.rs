//! Restored arms: a refused engine's, a damaged record's, a core-held stop's, and the bar open across the restart.

use super::*;

/// **An armed conditional of a refused engine is not re-armed**: its fire would place an order on an
/// account it was never armed on. An arm of an engine that WAS restored is re-armed as ever.
#[test]
fn an_armed_conditional_on_a_refused_engine_is_not_rearmed() {
    let arm = |id: &str| vike_journal::JournalSnapshotOrderEmulationArm {
        arm_id: vike_order_sessions::test_support::key(id),
        terms: vike_journal::OrderEmulationRecord {
            venue: vike_model::Venue::Sim,
            symbol: "BTCUSDT".into(),
            side: -1,
            qty: 1.0,
            price: Some(95.0),
            trail: None,
            extreme: None,
            trigger_by: None,
            reduce_only: false,
            kind_terms: None,
            order_client_id: None,
        },
        route_key: None,
        mount_id: None,
    };
    let armed = |core: &Core| {
        core.cold.emulated.order_emulation_arms.values().map(|b| b.len()).sum::<usize>()
    };
    for (snapshot_tier, rearmed) in [(AccountTier::Live, 1), (AccountTier::Demo, 0)] {
        let core = core_of(
            engine_at("sim", AccountTier::Live),
            Vec::new(),
            CoreConfig {
                restored_engines: vec![journaled_at(
                    "sim",
                    1.0,
                    TradingState::Active,
                    Some(snapshot_tier),
                )],
                order_emulation_arms: vec![arm("arm-1")],
                ..CoreConfig::default()
            },
        );
        assert_eq!(armed(&core), rearmed, "a {snapshot_tier:?} snapshot: {:?}", core.hot.recent);
        let arms_dropped =
            [NoteCoreRestoreId::StopsUnplaced.word(), NoteCoreRestoreId::ArmsOtherTier.word()];
        assert_eq!(
            !said_notes(&core, &arms_dropped).is_empty(),
            rearmed == 0,
            "a {snapshot_tier:?} snapshot: {:?}",
            core.cold.recent_notes
        );
    }
}

// ── a core-held reduce-only stop across a restart ────────────────────────────────────────────

/// A journaled arm of an operator's core-held reduce-only stop (`reduce_only` as the `Snapshot` or a crash
/// tail's `OrderEmulationArmed` carries it) on `sim`/`BTCUSDT`, selling 5 below 95.
fn core_held_arm(
    id: &str,
    route_key: Option<&str>,
) -> vike_journal::JournalSnapshotOrderEmulationArm {
    vike_journal::JournalSnapshotOrderEmulationArm {
        arm_id: vike_order_sessions::test_support::key(id),
        terms: vike_journal::OrderEmulationRecord {
            venue: vike_model::Venue::Sim,
            symbol: "BTCUSDT".into(),
            side: -1,
            qty: 5.0,
            price: Some(95.0),
            trail: None,
            extreme: None,
            trigger_by: None,
            reduce_only: true,
            kind_terms: None,
            order_client_id: None,
        },
        route_key: route_key.map(vike_execution::testing::account_key),
        mount_id: None,
    }
}

/// **THE RESTORE TRAP: a single-account box would lose the flag.** Such a `Snapshot` records no route key
/// and an operator's arm has no mount, so the engine lookup finds nothing and a plain arm keeps no
/// side record at all. A core-held stop must get its row back (engine, flag), or its fire is a plain
/// market of the armed size. Restored, it fires CAPPED to the position and `reduce_only`, the tick lane
/// is on for it, and the restore says on the ring that it protects only while the node runs.
#[test]
fn a_restored_core_held_stop_gets_its_row_and_flag_back_on_a_single_account_box() {
    let mut core = core_of(
        engine("sim"),
        Vec::new(),
        CoreConfig {
            order_emulation_arms: vec![core_held_arm("r0", None)],
            ..CoreConfig::default()
        },
    );

    let row = core.arm_route("r0").copied().expect("the restored arm has a side record");
    assert!(row.reduce_only && row.engine == 0 && row.mount.is_none(), "{row:?}");
    assert!(
        core.rare & RARE_TICK_CONDITIONALS != 0,
        "the tick lane is on for it: the profile's knob is off here"
    );
    let rearmed = NoteCoreRestore::StopsRearmed { count: 1 };
    assert_eq!(said_times(&core, rearmed.error_code()), 1, "{:?}", core.cold.recent_notes);
    assert!(rearmed.template().contains("ONLY while this node runs"), "{rearmed}");
    assert!(
        rearmed.template().contains("HELD until its account's first reconcile pass"),
        "{rearmed}"
    );

    core.hot.engine.account.positions.insert(
        (
            vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
            vike_model::events::PositionSide::Both,
        ),
        vike_execution::PositionEntry { size: 2.0, average_price: 100.0, ..Default::default() },
    );
    // Restored, it is HELD: a crossing tick fires nothing until its account's first pass (the
    // behaviour in full is pinned by `core_held_stops.rs`).
    core.fire_conditionals_at_price("sim", "BTCUSDT", 94.0, 1);
    assert!(core.hot.engine.client.submissions.is_empty(), "held: nothing fired");
    core.release_stop_holds(0);
    core.fire_conditionals_at_price("sim", "BTCUSDT", 94.0, 2);
    let sent = &core.hot.engine.client.submissions;
    assert_eq!(sent.len(), 1, "the restored stop fired");
    assert_eq!(
        (sent[0].qty, sent[0].reduce_only, sent[0].side),
        (2.0, true, -1),
        "capped, flagged"
    );
}

/// **…and a PLAIN restored arm is exactly what it was**: no side record on a single-account box (the
/// declared residual of `CoreConfig::order_emulation_arms`), the tick lane off, and a fire of its armed size at its
/// bar's close.
#[test]
fn a_restored_plain_arm_keeps_the_residual_it_always_had() {
    let mut plain = core_held_arm("r0", None);
    plain.terms.reduce_only = false;
    let mut core = core_of(
        engine("sim"),
        Vec::new(),
        CoreConfig { order_emulation_arms: vec![plain], ..CoreConfig::default() },
    );

    assert!(
        core.cold.emulated.cond_engine.is_empty(),
        "a plain arm gets no row: the payload route, as ever"
    );
    assert!(core.rare & RARE_TICK_CONDITIONALS == 0, "…and no tick lane");
    let rearmed = NoteCoreRestore::StopsRearmed { count: 1 }.error_code();
    assert_eq!(said_times(&core, rearmed), 0, "{:?}", core.cold.recent_notes);
    core.fire_conditionals_bar(
        "sim",
        "BTCUSDT",
        &vike_marketdata::Bar::ohlcv(1, 96.0, 96.0, 94.0, 94.0, 1.0),
    );
    let sent = &core.hot.engine.client.submissions;
    assert_eq!((sent.len(), sent[0].qty, sent[0].reduce_only), (1, 5.0, false), "plain, uncapped");
}

// ── path B: the bar open across a restart does not judge again what the ticks judged ──────────

/// A long of 2 on `sim`/`BTCUSDT`, for a core-held stop's capped fire.
fn long_two(core: &mut Core) {
    core.hot.engine.account.positions.insert(
        (
            vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
            vike_model::events::PositionSide::Both,
        ),
        vike_execution::PositionEntry { size: 2.0, average_price: 100.0, ..Default::default() },
    );
}

/// **A restored core-held stop is not judged again by the bar open across the restart** (path B of the double-judgement
/// audit). The ticks judged it before the stop; the downtime is a gap; no tick comes before that bar's close. The bar's
/// low 94 printed before the restart (here, before the stop at 95 was even armed, or under terms the ticks moved), so
/// judging the bar whole would sell the position on a price that passed. The next tick judges it where the price is.
#[test]
fn a_restored_core_held_stop_is_not_judged_again_by_the_bar_open_across_the_restart() {
    let mut core = core_of(
        engine("sim"),
        Vec::new(),
        CoreConfig {
            order_emulation_arms: vec![core_held_arm("r0", None)],
            ..CoreConfig::default()
        },
    );
    long_two(&mut core);
    core.release_stop_holds(0);

    core.fire_conditionals_bar(
        "sim",
        "BTCUSDT",
        &vike_marketdata::Bar::ohlcv(1, 100.0, 101.0, 94.0, 100.0, 1.0),
    );
    assert!(
        core.hot.engine.client.submissions.is_empty(),
        "the bar open across the restart judged it again"
    );

    core.fire_conditionals_at_price("sim", "BTCUSDT", 94.0, 2);
    let sent = &core.hot.engine.client.submissions;
    assert_eq!(sent.len(), 1, "the next tick through the stop fires it");
    assert_eq!(
        (sent[0].qty, sent[0].reduce_only, sent[0].side),
        (2.0, true, -1),
        "capped, flagged"
    );
}

/// **…and a trailing one is not judged on the low that printed before its ratchet.** Restored at extreme 110 (stop
/// 105, the ticks' rise to 110 moved it before the stop), the bar O100 H110 L96 C106 holds the 96 that came BEFORE the
/// rise: judged whole it fires (a gap fill at the open), on prices the tick run never met at 105. The next tick, 104,
/// fires it.
#[test]
fn a_restored_trailing_arm_is_not_judged_on_the_low_before_its_ratchet() {
    let mut arm = core_held_arm("r0", None);
    (arm.terms.price, arm.terms.trail, arm.terms.extreme) = (None, Some(5.0), Some(110.0));
    let mut core = core_of(
        engine("sim"),
        Vec::new(),
        CoreConfig { order_emulation_arms: vec![arm], ..CoreConfig::default() },
    );
    long_two(&mut core);
    core.release_stop_holds(0);

    core.fire_conditionals_bar(
        "sim",
        "BTCUSDT",
        &vike_marketdata::Bar::ohlcv(1, 100.0, 110.0, 96.0, 106.0, 1.0),
    );
    assert!(
        core.hot.engine.client.submissions.is_empty(),
        "the bar judged the 96 from before the ratchet"
    );

    core.fire_conditionals_at_price("sim", "BTCUSDT", 104.0, 2);
    assert_eq!(core.hot.engine.client.submissions.len(), 1, "the next tick through 105 fires it");
}

/// **Under the profile's knob every arm meets the ticks, so a restored strategy arm skips that bar too**, and only that
/// one: the bar after it judges the arm again, as any bar no tick covered.
#[test]
fn under_the_knob_a_restored_strategy_arm_is_not_judged_again_by_that_bar() {
    let mut plain = core_held_arm("r0", None);
    plain.terms.reduce_only = false;
    let mut core = core_of(
        engine("sim"),
        Vec::new(),
        CoreConfig {
            order_emulation_arms: vec![plain],
            conditionals_on_ticks: true,
            ..CoreConfig::default()
        },
    );
    let crossing = |ts| vike_marketdata::Bar::ohlcv(ts, 100.0, 101.0, 94.0, 100.0, 1.0);

    core.fire_conditionals_bar("sim", "BTCUSDT", &crossing(1));
    assert!(
        core.hot.engine.client.submissions.is_empty(),
        "the bar open across the restart judged it again"
    );

    core.fire_conditionals_bar("sim", "BTCUSDT", &crossing(2));
    let sent = &core.hot.engine.client.submissions;
    assert_eq!((sent.len(), sent[0].qty), (1, 5.0), "the next bar no tick covered judges it");
}

/// **A PAPER engine's arm meets every quote, so restored it skips that bar too**, the knob off: the paper book's quote
/// lane (`CoreThread::fire_paper_conditionals`) judged it before the stop, as the tick lane judges a core-held one. A
/// plain arm with no route key and no mount is judged on the venue's sole account, the lane's own fallback. The next
/// paper quote through the stop fires it.
#[test]
fn a_restored_paper_arm_is_not_judged_again_by_the_bar_open_across_the_restart() {
    let mut plain = core_held_arm("r0", None);
    plain.terms.reduce_only = false;
    let mut core = core_of(
        engine_at("sim", AccountTier::Paper),
        Vec::new(),
        CoreConfig { order_emulation_arms: vec![plain], ..CoreConfig::default() },
    );

    core.fire_conditionals_bar(
        "sim",
        "BTCUSDT",
        &vike_marketdata::Bar::ohlcv(1, 100.0, 101.0, 94.0, 100.0, 1.0),
    );
    assert!(
        core.hot.engine.client.submissions.is_empty(),
        "the bar open across the restart judged the paper arm again"
    );

    core.fire_paper_conditionals(
        vike_model::InstrumentKey::new(Venue::Sim, "BTCUSDT"),
        94.0,
        94.0,
        2,
    );
    let sent = &core.hot.engine.client.submissions;
    assert_eq!((sent.len(), sent[0].qty), (1, 5.0), "the next paper quote through 95 fires it");
}

/// **A paper engine's armed stop fires on the quote that reaches it, through the real `Ingest::Quote` arm**
/// (`fold_quote`'s one test of the word, `RARE_TICK_KINDS`, whose arm is `tick_kinds_fire_at_quote`): the knob is off
/// and no stop is judged on ticks, so the word's arm bit alone opens the arm, and only its paper half can fire. A
/// quote whose bid is above the stop sends nothing; the quote whose bid reaches 95 fires it.
#[test]
fn a_paper_arm_fires_on_the_quote_that_reaches_it_through_the_quote_door() {
    let mut plain = core_held_arm("r0", None);
    plain.terms.reduce_only = false;
    let mut core = core_of(
        engine_at("sim", AccountTier::Paper),
        Vec::new(),
        CoreConfig { order_emulation_arms: vec![plain], ..CoreConfig::default() },
    );
    assert_eq!(
        core.rare & RARE_TICK_KINDS,
        RARE_EMULATED_ARMS,
        "PREMISE: an arm filed, no stop judged on ticks"
    );
    let quote = |bid: f64, timestamp: i64| {
        vike_execution::Ingest::Quote(vike_execution::QuoteUpdate {
            venue: Venue::Sim,
            symbol: "BTCUSDT".into(),
            quote: vike_marketdata::TickQuote {
                timestamp,
                local_timestamp: 0,
                bid,
                ask: bid + 1.0,
                bid_size: 1.0,
                ask_size: 1.0,
                symbol: Default::default(),
            },
            lane: vike_execution::TickLaneNo::NONE,
        })
    };
    core.dispatch(quote(96.0, 1));
    assert!(core.hot.engine.client.submissions.is_empty(), "the bid is above the stop");
    core.dispatch(quote(94.0, 2));
    let sent = &core.hot.engine.client.submissions;
    assert_eq!((sent.len(), sent[0].qty), (1, 5.0), "the bid reached 95");
}

/// **A crossed arm that comes back marked still fires at the first live price, a closed bar included** (R28–R30 meeting
/// path B). The restore walk found the stored bars crossed the stop at 95 while the node was down, and the restore marks
/// the core-held stop as a tick judged it. The mark holds back only the arm's own judging, never its crossing
/// (`ConditionalArms::take_crossed`), so the first bar after the restart fires it, a bar that never reaches 95. A
/// bar-law crossed arm (a plain arm, the knob off, unmarked) fires at that bar the same. The arm leaves its book with the
/// fire, so the next bar through 95 sends nothing more.
#[test]
fn a_crossed_arm_that_comes_back_marked_still_fires_at_the_first_bar() {
    let crossing = || {
        let mut walk = crate::emulator::ConditionalArms::new();
        assert!(walk.add_stop(crate::emulator::arm_key("walk"), -1, 5.0, 95.0, None));
        let bar = vike_marketdata::Bar::ohlcv(0, 97.0, 98.0, 94.0, 96.0, 1.0);
        walk.check_bar(&bar, None).pop().expect("the walk's crossing")
    };
    for (reduce_only, qty) in [(true, 2.0), (false, 5.0)] {
        let mut arm = core_held_arm("r0", None);
        arm.terms.reduce_only = reduce_only;
        let mut core = core_of(
            engine("sim"),
            Vec::new(),
            CoreConfig {
                order_emulation_arms: vec![arm],
                restored_crossed_arms: vec![(
                    vike_order_sessions::test_support::key("r0"),
                    crossing(),
                )],
                ..CoreConfig::default()
            },
        );
        if reduce_only {
            long_two(&mut core);
            core.release_stop_holds(0);
        }

        let above = vike_marketdata::Bar::ohlcv(1, 100.0, 101.0, 99.0, 100.0, 1.0);
        core.fire_conditionals_bar("sim", "BTCUSDT", &above);
        let sent = &core.hot.engine.client.submissions;
        assert_eq!(
            (sent.len(), sent[0].qty, sent[0].reduce_only, sent[0].side),
            (1, qty, reduce_only, -1),
            "reduce_only {reduce_only}: the first bar fires the crossing"
        );

        let through = vike_marketdata::Bar::ohlcv(2, 100.0, 100.0, 90.0, 92.0, 1.0);
        core.fire_conditionals_bar("sim", "BTCUSDT", &through);
        assert_eq!(
            core.hot.engine.client.submissions.len(),
            1,
            "reduce_only {reduce_only}: gone with its fire"
        );
    }
}

/// **A core-held stop that cannot be placed on ONE account's book is DISARMED, said by name**: the
/// fire is capped against a position, and the wrong account's is the one wrong answer. On a venue
/// with two accounts a crash-tail arm records no route key, so it is dropped; one that names its key
/// is put back on THAT account's engine.
#[test]
fn a_restored_core_held_stop_is_placed_on_its_own_account_or_dropped() {
    let two = |arms: Vec<vike_journal::JournalSnapshotOrderEmulationArm>| {
        core_of(
            engine("sim"),
            vec![(1_000.0, engine("sim#ALT"))],
            CoreConfig { seed_cash: 1_000.0, order_emulation_arms: arms, ..CoreConfig::default() },
        )
    };

    let keyless = two(vec![core_held_arm("r0", None)]);
    assert!(keyless.cold.emulated.cond_engine.is_empty(), "no account to judge a position against");
    assert_eq!(
        keyless.cold.emulated.order_emulation_arms.values().map(|b| b.len()).sum::<usize>(),
        0,
        "…so the arm is not left resting to fire onto the default account"
    );
    let unplaced = said_note(&keyless, NoteCoreRestoreId::StopsUnplaced.word());
    assert!(unplaced.iter().any(|code| param(code, "count") == "1"), "{unplaced:?}");

    let keyed = two(vec![core_held_arm("r1", Some("sim#ALT"))]);
    let row = keyed.arm_route("r1").copied().expect("placed on its account");
    assert_eq!((row.engine, row.reduce_only), (1, true), "ALT's engine, not the default's");
}
