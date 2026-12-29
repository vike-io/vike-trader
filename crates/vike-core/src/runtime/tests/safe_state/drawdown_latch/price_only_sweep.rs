//! The PRICE-ONLY sweep: the margin call and the drawdown latch off the clock, for an engine no mount drives.

use super::*;
use vike_order_sessions::OrderSessions;

// ---- the PRICE-ONLY sweep: the margin call and the drawdown latch off the clock ---------------
//
// An engine no mount drives (`CoreConfig::price_only`) never sees a closed bar of its own series, and
// both sweeps run only from `drive_strategy`'s closed bar. The boundary timer calls them instead; the
// fake clock is the `now` handed to `drive_due_timers`.

/// A `(primary sim, extra bybit)` core where `bybit` is price-only, seeds 100 each (capital base 200).
fn price_only_core(
    margin: Option<vike_model::MarginCallConfig>,
    drawdown: Option<f64>,
) -> CoreThread<RecordingClient<OrderSessions>> {
    let mut extra = Engine::new(
        Account::new(1.0, Venue::Bybit, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        RecordingClient::<OrderSessions>::default(),
        Venue::Bybit,
        "ETHUSDT",
    );
    extra.share_sessions(vike_order_sessions::test_support::table());
    core_of(
        sim_engine_with(RecordingClient::<OrderSessions>::default()),
        vec![(100.0, extra)],
        CoreConfig {
            seed_cash: 100.0,
            margin_call: margin,
            max_drawdown: drawdown,
            price_only: Some(PriceOnlyConfig {
                venues: [Venue::Bybit].into_iter().collect(),
                sweep_interval: std::time::Duration::from_secs(1),
                max_price_age: std::time::Duration::from_secs(60),
                price_source: Default::default(),
            }),
            ..CoreConfig::default()
        },
    )
}

/// How many price-only skip notes the core said, of any engine.
fn skip_notes(core: &CoreThread<RecordingClient<OrderSessions>>) -> usize {
    said_notes(core, &PRICE_ONLY_SKIPS.map(NoteCoreRiskId::word)).len()
}

/// ⚠ **THE MARGIN CALL NEVER ACTS ON A STALE NUMBER.** `CoreConfig::price_config` is the permissive default (no
/// age on any rung), so before the bound a position whose pump died was marked, at every sweep, off
/// the last quote it ever got. A breached position whose only quote is older than
/// `max_price_age` is NOT liquidated, and the skip is said ONCE however many sweeps pass; a fresh
/// quote brings the engine back in the same breath. (The drawdown latch does not skip it: it values
/// the engine at its last known price, see the tests at the end of this file.)
#[test]
fn a_price_only_engine_with_a_stale_mark_is_skipped_once_and_resumes_on_a_fresh_one() {
    let margin = vike_model::MarginCallConfig {
        maintenance_margin_requirement: 0.05,
        warn_fraction: 0.05,
        buffer: 0.10,
    };
    // (No latch here: a stale engine no longer blinds it, it is valued at its last known price, see the
    // tests at the end of this file. This one is the MARGIN CALL's skip.)
    let mut core = price_only_core(Some(margin), None);
    // long 10 at 100 on a seed of 100, the market at 40 (breached) - stamped at t=1.
    set_position(&mut core.hot.extra_engines[0].1, "bybit", "ETHUSDT", 10.0, 100.0);
    core.hot.extra_engines[0].1.price_board.set_quote(
        vike_model::InstrumentKey::new(vike_model::Venue::Bybit, "ETHUSDT"),
        40.0,
        40.5,
        1,
    );
    core.arm_boundary_timers(0);

    // 70 s later the quote is 70 s old, past the 60 s bound: three sweeps, nothing acts.
    core.drive_due_timers(70_000);
    core.drive_due_timers(101_000);
    core.drive_due_timers(132_000);
    assert!(
        core.hot.extra_engines[0].1.client.submissions.is_empty(),
        "no liquidation off a stale quote"
    );
    assert_eq!(skip_notes(&core), 1, "said once, not at every sweep: {:?}", core.hot.recent);

    // The pump comes back: a fresh quote, the same breach - the next sweep acts.
    core.hot.extra_engines[0].1.price_board.set_quote(
        vike_model::InstrumentKey::new(vike_model::Venue::Bybit, "ETHUSDT"),
        40.0,
        40.5,
        133_000,
    );
    core.drive_due_timers(134_000);
    assert_eq!(
        core.hot.extra_engines[0].1.client.submissions.len(),
        1,
        "liquidated on the fresh mark"
    );

    // A LATER outage is a new episode and is said again.
    core.hot.extra_engines[0].1.price_board.set_quote(
        vike_model::InstrumentKey::new(vike_model::Venue::Bybit, "ETHUSDT"),
        40.0,
        40.5,
        134_000,
    );
    core.drive_due_timers(260_000);
    assert_eq!(skip_notes(&core), 2, "{:?}", core.hot.recent);
}

/// A rung older than the bound is no price even when the permissive `price_config` would still pick it:
/// an old MARK (rung 1) beside a fresh quote is priced off the QUOTE for a price-only engine.
#[test]
fn a_price_only_engine_prices_off_the_fresh_rung_not_an_old_mark() {
    let margin = vike_model::MarginCallConfig {
        maintenance_margin_requirement: 0.05,
        warn_fraction: 0.05,
        buffer: 0.10,
    };
    let mut core = price_only_core(Some(margin), None);
    set_position(&mut core.hot.extra_engines[0].1, "bybit", "ETHUSDT", 10.0, 100.0);
    // the old mark says healthy (100), the fresh quote says breached (40)
    core.hot.extra_engines[0].1.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Bybit, "ETHUSDT"),
        100.0,
        1,
    );
    core.hot.extra_engines[0].1.price_board.set_quote(
        vike_model::InstrumentKey::new(vike_model::Venue::Bybit, "ETHUSDT"),
        40.0,
        40.5,
        99_000,
    );
    core.arm_boundary_timers(0);
    core.drive_due_timers(100_000);
    assert_eq!(
        core.hot.extra_engines[0].1.client.submissions.len(),
        1,
        "priced off the fresh quote"
    );
}

/// ⚠ **A price-only engine priced off ANOTHER network's book feeds neither sweep.** Deribit's price
/// feed is the public MAINNET host while its exec signs on the testnet: the basis is phantom PnL that,
/// with leverage, trips the ACCOUNT-WIDE drawdown latch (Reducing on every engine, mounted ones too).
/// The engine here trades `demo` while its feed dials `live`: a 50% "loss" liquidates nothing and
/// latches nothing; the SAME book on a matching network does both. A paper engine has no network and is
/// swept as ever.
#[test]
fn a_price_only_engine_on_another_network_than_its_feed_is_out_of_both_sweeps() {
    use vike_model::AccountTier;
    let margin = vike_model::MarginCallConfig {
        maintenance_margin_requirement: 0.05,
        warn_fraction: 0.05,
        buffer: 0.10,
    };
    let run = |tier: AccountTier, feed: AccountTier| {
        let mut core = price_only_core(Some(margin), Some(0.2));
        core.hot.config.price_only.as_mut().expect("price-only").price_source =
            [(Venue::Bybit, feed)].into_iter().collect();
        core.hot.extra_engines[0].1.tier = tier;
        set_position(&mut core.hot.extra_engines[0].1, "bybit", "ETHUSDT", 10.0, 100.0);
        core.hot.extra_engines[0].1.price_board.set_quote(
            vike_model::InstrumentKey::new(vike_model::Venue::Bybit, "ETHUSDT"),
            40.0,
            40.5,
            1,
        );
        core.arm_boundary_timers(0);
        core.drive_due_timers(1_100);
        core.drive_due_timers(2_200);
        core
    };
    let crossed = run(AccountTier::Demo, AccountTier::Live);
    assert!(crossed.hot.extra_engines[0].1.client.submissions.is_empty(), "no margin call");
    assert_eq!(crossed.hot.engine.trading_state, TradingState::Active, "no latch");
    assert_eq!(crossed.hot.extra_engines[0].1.trading_state, TradingState::Active);
    assert_eq!(skip_notes(&crossed), 1, "said once: {:?}", crossed.hot.recent);

    let same = run(AccountTier::Demo, AccountTier::Demo);
    // (the close of the first sweep stays in flight, unfilled, and covers the breach at the second: ONE
    // order, not one per sweep - the margin call nets the closes already out, third review)
    assert_eq!(same.hot.extra_engines[0].1.client.submissions.len(), 1, "same network: swept");
    assert_eq!(same.hot.engine.trading_state, TradingState::Reducing);

    let paper = run(AccountTier::Paper, AccountTier::Live);
    assert_eq!(
        paper.hot.extra_engines[0].1.client.submissions.len(),
        1,
        "a paper book has no network"
    );
}

/// **A feed moved to the engine's own network brings it back into both sweeps** (`AccountChange::PriceSource`,
/// decision 0314: Hyperliquid's price-only feed moved to the main network beside its first `live` account). The engine
/// trades `live` beside a feed on the test network, so it is out of the sweeps; the move to `live` puts it back in, and
/// the breach is swept as on a matching network from the start.
#[test]
fn a_price_source_moved_to_the_engines_network_brings_it_back_into_the_sweeps() {
    use vike_model::AccountTier;
    let margin = vike_model::MarginCallConfig {
        maintenance_margin_requirement: 0.05,
        warn_fraction: 0.05,
        buffer: 0.10,
    };
    let mut core = price_only_core(Some(margin), Some(0.2));
    core.hot.config.price_only.as_mut().expect("price-only").price_source =
        [(Venue::Bybit, AccountTier::Demo)].into_iter().collect();
    core.hot.extra_engines[0].1.tier = AccountTier::Live;
    core.apply_account_change(
        vike_execution::AccountChange::PriceSource {
            venue: vike_model::Venue::Bybit,
            tier: AccountTier::Live,
        },
        0,
    );
    assert_eq!(
        core.hot.config.price_only.as_ref().expect("price-only").price_source.get(&Venue::Bybit),
        Some(&AccountTier::Live)
    );
    set_position(&mut core.hot.extra_engines[0].1, "bybit", "ETHUSDT", 10.0, 100.0);
    let eth = vike_model::InstrumentKey::new(vike_model::Venue::Bybit, "ETHUSDT");
    core.hot.extra_engines[0].1.price_board.set_quote(eth, 40.0, 40.5, 1);
    core.arm_boundary_timers(0);
    core.drive_due_timers(1_100);
    core.drive_due_timers(2_200);
    assert_eq!(core.hot.extra_engines[0].1.client.submissions.len(), 1, "back in the margin call");
    assert_eq!(core.hot.engine.trading_state, TradingState::Reducing, "and in the latch");
}

/// ⚠ **A breached price-only engine is liquidated by the TIMER, with no bar**, and so is the venue a mount
/// drives (owner ruling 2026-10-25, the tests at the end of this file): the primary (`sim`) is breached
/// just as hard and the clock sweeps it too, each in its own book. This test used to pin the opposite
/// ("an engine a mount drives is swept by its closed bar only, never by this timer").
#[test]
fn the_price_only_timer_liquidates_a_breached_engine_without_a_bar() {
    let margin = vike_model::MarginCallConfig {
        maintenance_margin_requirement: 0.05,
        warn_fraction: 0.05,
        buffer: 0.10,
    };
    let mut core = price_only_core(Some(margin), None);
    for (engine, venue, symbol) in [
        (&mut core.hot.extra_engines[0].1, "bybit", "ETHUSDT"),
        (&mut core.hot.engine, "sim", "BTCUSDT"),
    ] {
        // long 10 at 100 on a seed of 100, the market at 40: equity −500 against a requirement of 20
        set_position(engine, venue, symbol, 10.0, 100.0);
        let key = engine.instrument(symbol.into());
        engine.price_board.set_quote(key, 40.0, 40.5, 1);
    }
    core.arm_boundary_timers(0);
    assert!(!core.cold.timers.is_empty(), "a price-only core arms its sweep");

    core.drive_due_timers(500);
    assert!(
        core.hot.extra_engines[0].1.client.submissions.is_empty(),
        "not due before the interval"
    );
    core.drive_due_timers(1_100);
    let sent = &core.hot.extra_engines[0].1.client.submissions;
    assert_eq!(sent.len(), 1, "the breached price-only engine is liquidated at the first sweep");
    assert!(sent[0].reduce_only, "…as a reduce-only close");
    assert_eq!(
        core.hot.engine.client.submissions.len(),
        1,
        "the mounted primary is liquidated by the same sweep, in its own book"
    );

    core.drive_due_timers(1_500);
    assert_eq!(
        core.hot.extra_engines[0].1.client.submissions.len(),
        1,
        "no sweep between intervals"
    );
    assert!(!core.cold.timers.is_empty(), "the sweep re-arms");
}

/// The drawdown latch rides the same timer: a 50% loss of the daemon's own capital on the price-only
/// engine flips EVERY engine to liquidate-only at the sweep, with no bar anywhere.
#[test]
fn the_price_only_timer_runs_the_drawdown_latch() {
    let mut core = price_only_core(None, Some(0.2));
    set_position(&mut core.hot.extra_engines[0].1, "bybit", "ETHUSDT", 10.0, 100.0);
    core.hot.extra_engines[0].1.price_board.set_quote(
        vike_model::InstrumentKey::new(vike_model::Venue::Bybit, "ETHUSDT"),
        90.0,
        90.5,
        1,
    );
    core.arm_boundary_timers(0);

    core.drive_due_timers(500);
    assert_eq!(core.hot.engine.trading_state, TradingState::Active, "not due yet");
    core.drive_due_timers(1_100);
    assert_eq!(core.hot.extra_engines[0].1.trading_state, TradingState::Reducing);
    assert_eq!(core.hot.engine.trading_state, TradingState::Reducing, "the latch is account-wide");
    assert!(
        !said_note(&core, NoteCoreRiskId::LatchTripped.word()).is_empty(),
        "{:?}",
        core.hot.recent
    );
}

/// Without `price_only` nothing is armed: the wheel stays empty and a huge `now` fires nothing, so
/// the default core is byte-identical (the feature costs a config `None` and nothing else).
#[test]
fn no_price_only_config_arms_no_sweep() {
    let mut core = test_core();
    core.hot.config.margin_call = Some(vike_model::MarginCallConfig::default());
    core.hot.config.max_drawdown = Some(0.2);
    let before = core.hot.recent.len();
    core.arm_boundary_timers(0);
    assert!(core.cold.timers.is_empty());
    core.drive_due_timers(999_999);
    assert_eq!(core.hot.recent.len(), before, "{:?}", core.hot.recent);
}
