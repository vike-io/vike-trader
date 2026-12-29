//! Each currency group is latched on its own curve: its own base, peak and loss, across a hot add, a restart and a price-only run.

use super::*;
use vike_order_sessions::OrderSessions;

/// ⚠ **A loss in one currency is not diluted by the capital in another.** USD flat, EUR down 300 of
/// its own 1000 (30%) against a 20% rule. Summed across currencies the curve reads 300 of 2000, a 15%
/// drawdown, and the latch would sit quiet while the EUR account lost 30%.
///
/// FAILS on a latch that folds both engines as one curve.
#[test]
fn a_eur_loss_trips_the_latch_though_the_summed_curve_would_not() {
    let mut core = core_in(1_000.0, &[("oanda", "EUR")]);
    core.sweep_drawdown_latch(0.2);
    assert_eq!(core.hot.engine.trading_state, TradingState::Active, "PREMISE: flat at the peak");

    core.hot.extra_engines[0].1.account.realized_pnl = -300.0;
    core.sweep_drawdown_latch(0.2);
    assert!(all_reducing(&core), "EUR is 30% down: the latch is node-wide: {:?}", core.hot.recent);
    let notes = latch_notes(&core);
    assert_eq!(notes.len(), 1, "one group breached, one note: {notes:?}");
    assert!(trips_group(&notes[0], "EUR"), "the note names the group: {notes:?}");
    let drawdown = cents(&notes[0], "drawdown_percent");
    assert_eq!(drawdown, "30.00", "30% of the EUR group's own 1000: {notes:?}");
    assert_eq!(cents(&notes[0], "base"), "1000.00", "the EUR base, not the sum: {notes:?}");
}

/// ⚠ **A gain in one currency does not hide a loss in another.** USD up 500 (the old sum reads +200
/// on 2000: no drawdown at all), EUR down 300 of 1000.
#[test]
fn a_dollar_gain_does_not_hide_a_eur_loss() {
    let mut core = core_in(1_000.0, &[("oanda", "EUR")]);
    core.sweep_drawdown_latch(0.2);
    core.hot.engine.account.realized_pnl = 500.0;
    core.sweep_drawdown_latch(0.2);
    assert_eq!(core.hot.engine.trading_state, TradingState::Active, "PREMISE: USD up, EUR flat");

    core.hot.extra_engines[0].1.account.realized_pnl = -300.0;
    core.sweep_drawdown_latch(0.2);
    assert!(all_reducing(&core), "the EUR group is 30% under its own peak: {:?}", core.hot.recent);
}

/// And the primary's own loss still trips when a EUR gain sits beside it: the dollar group is judged
/// on its own, with the note naming it once there are several groups.
#[test]
fn a_dollar_loss_trips_though_a_eur_gain_sits_beside_it() {
    let mut core = core_in(1_000.0, &[("oanda", "EUR")]);
    core.sweep_drawdown_latch(0.2);
    core.hot.extra_engines[0].1.account.realized_pnl = 900.0;
    core.hot.engine.account.realized_pnl = -300.0;
    core.sweep_drawdown_latch(0.2);
    assert!(all_reducing(&core), "USD is 30% down: {:?}", core.hot.recent);
    assert!(trips_group(&latch_notes(&core)[0], "USD"), "{:?}", core.hot.recent);
}

/// Each group's peak is its own: EUR rises to 1500 then falls to 1100 (26.7% under ITS peak) while the
/// sum of both curves (2500 -> 2100) is 16% under its. Nothing may measure EUR against the sum's peak.
#[test]
fn every_group_keeps_its_own_high_water_mark() {
    let mut core = core_in(1_000.0, &[("oanda", "EUR")]);
    core.hot.extra_engines[0].1.account.realized_pnl = 500.0;
    core.sweep_drawdown_latch(0.2);
    assert_eq!(
        core.latch_groups()[0].peak,
        Some(1_000.0),
        "the dollar group's peak is its own capital"
    );
    assert_eq!(core.latch_groups().len() - 1, 1);
    assert_eq!(core.latch_groups()[1].currency.unwrap_or_default(), "EUR");
    assert_eq!(core.latch_groups()[1].peak, Some(1_500.0));
    assert_eq!(core.hot.engine.trading_state, TradingState::Active);

    core.hot.extra_engines[0].1.account.realized_pnl = 100.0;
    core.sweep_drawdown_latch(0.2);
    assert!(all_reducing(&core), "1100 under a 1500 peak: {:?}", core.hot.recent);
    assert_eq!(core.latch_groups()[1].peak, Some(1_500.0), "a drop does not move the peak");
}

/// Three groups: only the one that breaches is named, and the other two stay quiet.
#[test]
fn three_groups_are_judged_one_by_one() {
    let mut core = core_in(1_000.0, &[("oanda", "EUR"), ("ig", "GBP")]);
    core.sweep_drawdown_latch(0.2);
    core.hot.engine.account.realized_pnl = -50.0;
    core.hot.extra_engines[0].1.account.realized_pnl = -100.0;
    core.sweep_drawdown_latch(0.2);
    assert_eq!(core.hot.engine.trading_state, TradingState::Active, "5% and 10% under a 20% rule");
    assert_eq!(core.latch_groups().len() - 1, 2, "EUR and GBP each have their state");

    core.hot.extra_engines[1].1.account.realized_pnl = -250.0;
    core.sweep_drawdown_latch(0.2);
    assert!(all_reducing(&core), "GBP is 25% down: {:?}", core.hot.recent);
    let notes = latch_notes(&core);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(trips_group(&notes[0], "GBP"), "{notes:?}");
}

/// A STOPPED EUR engine keeps its booked loss in the EUR group: the latch still sees it.
#[test]
fn a_retired_eur_engine_still_counts_in_its_group() {
    let mut core = core_in(1_000.0, &[("oanda", "EUR")]);
    core.sweep_drawdown_latch(0.2);
    core.apply_account_change(
        vike_execution::AccountChange::StopEngine {
            not_running: vike_execution::ArmingNotRunningView {
                account: vike_model::accounts::account_keys::AccountNamed::of(
                    "oanda",
                    vike_model::accounts::account_keys::AccountLabel::Default,
                ),
                tier: None,
                reason: "account inactive".to_string(),
                block: Some(vike_model::ArmingBlock::AccountInactive),
                refusal_id: None,
            },
        },
        10,
    );
    assert!(core.is_retired(1), "PREMISE: the EUR engine is a tombstone");
    core.hot.extra_engines[0].1.account.realized_pnl = -300.0;
    core.sweep_drawdown_latch(0.2);
    assert_eq!(
        core.hot.engine.trading_state,
        TradingState::Reducing,
        "the stopped engine's loss is still a EUR fact: {:?}",
        core.hot.recent
    );
}

/// A seed that joins or leaves the base moves the peak of ITS group alone.
#[test]
fn a_seed_shifts_only_its_own_groups_peak() {
    let mut core = core_in(1_000.0, &[("oanda", "EUR")]);
    core.sweep_drawdown_latch(0.2);
    assert_eq!(
        (core.latch_groups()[0].peak, core.latch_groups()[1].peak),
        (Some(1_000.0), Some(1_000.0))
    );

    let eur = core.hot.extra_engines[0].1.ledger_currency_key();
    core.shift_curve_peak(eur, 250.0);
    assert_eq!(core.latch_groups()[1].peak, Some(1_250.0));
    assert_eq!(core.latch_groups()[0].peak, Some(1_000.0), "the dollar peak did not move");

    core.shift_curve_peak(core.hot.engine.ledger_currency_key(), -100.0);
    assert_eq!(core.latch_groups()[0].peak, Some(900.0));
    assert_eq!(core.latch_groups()[1].peak, Some(1_250.0));

    core.shift_curve_peak("JPY".into(), 5.0); // a group the latch has not seen: nothing to move
    assert_eq!(
        (core.latch_groups()[0].peak, core.latch_groups()[1].peak),
        (Some(900.0), Some(1_250.0))
    );
}

/// A foreign account ADDED HOT joins its own group: no other group's peak moves with its seed (the
/// dollar group's peak is not raised by a EUR engine's capital), and the new group is judged on the
/// very next sweep against its own base.
#[test]
fn a_foreign_account_added_hot_moves_no_other_groups_peak() {
    let mut core = core_in(1_000.0, &[]);
    core.sweep_drawdown_latch(0.2);
    assert_eq!(core.latch_groups()[0].peak, Some(1_000.0), "PREMISE: the dollar group's peak");

    core.cold.engine_door = Some(
        crate::runtime::cold::account_change::engine_of_parcel::<RecordingClient<OrderSessions>>,
    );
    let mut eur = engine_in(Venue::Oanda, "EUR");
    eur.account.realized_pnl = -300.0; // 30% of the 1000 it joins with
    core.apply_account_change(vike_execution::AccountChange::add_engine(1_000.0, eur), 10);

    assert_eq!(
        core.latch_groups()[0].peak,
        Some(1_000.0),
        "the EUR seed did not raise the dollar peak"
    );
    assert!(core.latch_groups().len() == 1, "a group the latch has not swept has no state yet");
    core.sweep_drawdown_latch(0.2);
    assert_eq!(core.latch_groups().len() - 1, 1);
    assert_eq!(core.latch_groups()[1].peak, Some(1_000.0), "seeded at its own base");
    assert!(all_reducing(&core), "30% under its own base: {:?}", core.hot.recent);
    assert!(trips_group(&latch_notes(&core)[0], "EUR"));
}

/// ⚠ **A restart that changes the account's currency group must not zero the old group's capital**: the
/// stopped EUR engine's seed and peak stay while its loss still counts in that group, or the group
/// disarms ("capital base 0.00 is not positive") and a loss that is still a fact is no longer judged.
#[test]
fn a_restart_into_another_group_keeps_the_stopped_groups_base_and_judges_its_loss() {
    let mut core = core_in(1_000.0, &[("oanda", "EUR")]);
    core.sweep_drawdown_latch(0.2);
    core.hot.extra_engines[0].1.account.realized_pnl = -150.0; // 15%: under the 20% rule
    core.sweep_drawdown_latch(0.2);
    assert_eq!(
        core.hot.engine.trading_state,
        TradingState::Active,
        "PREMISE: 15% under a 20% rule"
    );
    core.apply_account_change(
        vike_execution::AccountChange::StopEngine {
            not_running: vike_execution::ArmingNotRunningView {
                account: vike_model::accounts::account_keys::AccountNamed::of(
                    "oanda",
                    vike_model::accounts::account_keys::AccountLabel::Default,
                ),
                tier: None,
                reason: "account inactive".to_string(),
                block: Some(vike_model::ArmingBlock::AccountInactive),
                refusal_id: None,
            },
        },
        10,
    );
    // The account starts again, now told it is a DOLLAR account: another group than its tombstone's.
    core.cold.engine_door = Some(
        crate::runtime::cold::account_change::engine_of_parcel::<RecordingClient<OrderSessions>>,
    );
    core.apply_account_change(
        vike_execution::AccountChange::add_engine(1_000.0, engine_in(Venue::Oanda, "USD")),
        20,
    );

    let terms = core.drawdown_terms();
    let eur =
        terms.foreign.iter().find(|(c, _, _)| *c == "EUR").expect("the EUR group is still there");
    assert_eq!(eur.1, 1_000.0, "the tombstone's seed stays in the base of its group");
    assert_eq!(eur.2, -150.0, "and so does its loss");
    assert_eq!(
        terms.base, 2_000.0,
        "the dollar group: the primary and the new account, one seed each"
    );
    assert_eq!(core.latch_groups()[1].peak, Some(1_000.0), "the EUR peak was not shifted down");
    core.sweep_drawdown_latch(0.2);
    assert!(!disarmed(&core), "no group disarms: {:?}", core.hot.recent);

    // The tombstone's loss is still judged: another 100 EUR is 25% of its group.
    core.hot.extra_engines[0].1.account.realized_pnl = -250.0;
    core.sweep_drawdown_latch(0.2);
    assert_eq!(core.hot.engine.trading_state, TradingState::Reducing, "{:?}", core.hot.recent);
    assert!(latch_notes(&core).iter().any(|n| trips_group(n, "EUR")));
}

/// The same restart INTO THE SAME group is what it always was: the tombstone's seed leaves the base and the
/// peak with it, the new seed joins, and nothing disarms.
#[test]
fn a_restart_into_the_same_group_still_re_states_the_capital() {
    let mut core = core_in(1_000.0, &[("oanda", "EUR")]);
    core.sweep_drawdown_latch(0.2);
    core.hot.extra_engines[0].1.account.realized_pnl = -150.0;
    core.apply_account_change(
        vike_execution::AccountChange::StopEngine {
            not_running: vike_execution::ArmingNotRunningView {
                account: vike_model::accounts::account_keys::AccountNamed::of(
                    "oanda",
                    vike_model::accounts::account_keys::AccountLabel::Default,
                ),
                tier: None,
                reason: "account inactive".to_string(),
                block: Some(vike_model::ArmingBlock::AccountInactive),
                refusal_id: None,
            },
        },
        10,
    );
    core.cold.engine_door = Some(
        crate::runtime::cold::account_change::engine_of_parcel::<RecordingClient<OrderSessions>>,
    );
    core.apply_account_change(
        vike_execution::AccountChange::add_engine(1_000.0, engine_in(Venue::Oanda, "EUR")),
        20,
    );
    let terms = core.drawdown_terms();
    let eur = terms.foreign.iter().find(|(c, _, _)| *c == "EUR").expect("the EUR group");
    assert_eq!(eur.1, 1_000.0, "one seed in the base: the tombstone's left, the new one joined");
    assert_eq!(eur.2, -150.0);
    assert_eq!(
        core.latch_groups()[1].peak,
        Some(1_000.0),
        "-1000 for the old seed, +1000 for the new"
    );
}

/// A PRICE-ONLY run judges each group too: the engine no mount drives is priced by its own bounded cfg and
/// the EUR group trips alone; a stale mark no longer makes the curve unmeasurable, the engine is valued at its
/// last known price and the group trips just the same (the margin call is the one that skips it).
#[test]
fn a_price_only_run_judges_each_group_and_a_stale_engine_at_its_last_known_price() {
    let build = || {
        let mut eur = engine_in(Venue::Bybit, "EUR");
        eur.symbol = "ETHUSDT".into();
        core_of(
            sim_engine_with(RecordingClient::<OrderSessions>::default()),
            vec![(100.0, eur)],
            CoreConfig {
                seed_cash: 100.0,
                max_drawdown: Some(0.2),
                price_only: Some(PriceOnlyConfig {
                    venues: [Venue::Bybit].into_iter().collect(),
                    sweep_interval: std::time::Duration::from_secs(1),
                    max_price_age: std::time::Duration::from_secs(60),
                    price_source: Default::default(),
                }),
                ..CoreConfig::default()
            },
        )
    };
    // Fresh: long 1 at 100 on a seed of 100, the market at 60 (a 40% loss of the EUR group's capital).
    let mut core = build();
    set_position(&mut core.hot.extra_engines[0].1, "bybit", "ETHUSDT", 1.0, 100.0);
    core.hot.extra_engines[0].1.price_board.set_quote(
        vike_model::InstrumentKey::new(vike_model::Venue::Bybit, "ETHUSDT"),
        60.0,
        60.5,
        1,
    );
    core.arm_boundary_timers(0);
    core.drive_due_timers(2_000);
    assert_eq!(core.hot.engine.trading_state, TradingState::Reducing, "{:?}", core.hot.recent);
    assert!(trips_group(&latch_notes(&core)[0], "EUR"), "{:?}", core.hot.recent);

    // Stale: the same loss on a quote older than the bound: valued at its last known price, the EUR group
    // trips as it does fresh.
    let mut core = build();
    set_position(&mut core.hot.extra_engines[0].1, "bybit", "ETHUSDT", 1.0, 100.0);
    core.hot.extra_engines[0].1.price_board.set_quote(
        vike_model::InstrumentKey::new(vike_model::Venue::Bybit, "ETHUSDT"),
        60.0,
        60.5,
        1,
    );
    core.arm_boundary_timers(0);
    core.drive_due_timers(70_000);
    assert_eq!(core.hot.engine.trading_state, TradingState::Reducing, "{:?}", core.hot.recent);
    assert!(trips_group(&latch_notes(&core)[0], "EUR"), "{:?}", core.hot.recent);
}

/// A node of ONE currency: the state the latch leaves, and its notes, are what they always were.
#[test]
fn one_currency_leaves_no_foreign_state_and_the_notes_read_as_before() {
    let mut core = core_in(1_000.0, &[("bybit", "USD"), ("okx", "USDT")]);
    core.sweep_drawdown_latch(0.2);
    core.hot.engine.account.realized_pnl = -900.0;
    core.sweep_drawdown_latch(0.2);
    assert!(all_reducing(&core));
    assert!(core.latch_groups().len() == 1, "USD, USDT and the unsaid are one group");
    assert!(!core.cold.ledger_mixed, "one group: nothing below runs");
    let snap = publish_now(&mut core);
    let rows: Vec<(&str, f64, f64, f64)> = snap
        .portfolio
        .group_curves
        .iter()
        .map(|g| (vike_model::ledger_label(g.currency.as_str()), g.base, g.curve, g.peak))
        .collect();
    assert_eq!(rows, [("USD", 3_000.0, 2_100.0, 3_000.0)], "the one group's row, for the alert");
    assert_eq!(
        snap.portfolio.primary_currency_stated, None,
        "the totals are the first block's, as before"
    );
    let notes = latch_notes(&core);
    assert_eq!(notes.len(), 1);
    // the node's own id, no group named: the note reads as it always did
    assert!(
        notes[0].id == word_id(NoteCoreRiskId::LatchTripped.word())
            && cents(&notes[0], "peak") == "3000.00"
            && cents(&notes[0], "curve") == "2100.00",
        "{notes:?}"
    );
}
