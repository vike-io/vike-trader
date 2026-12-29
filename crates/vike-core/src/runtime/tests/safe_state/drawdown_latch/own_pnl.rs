//! What the drawdown latch measures: the daemon's OWN PnL, a stopped engine kept in the curve, a paper engine kept out of a real group's.

use super::*;
use vike_order_sessions::OrderSessions;

// ---- the drawdown latch measures the daemon's OWN PnL, never a wallet -----------------------
//
// The the CI box shape, measured 2026-08-17: nine paper `Delta` blocks at 1000 seed each plus one
// `Authoritative` bybit block carrying 53647.10600813 — the whole UNIFIED wallet of a SHARED demo
// account — with the HWM latched at ~62647. `sweep_drawdown_latch` used to fold
// `Σ Engine::resolved_equity`, which includes that wallet, so (1) a third party
// withdrawing from it trips this daemon into liquidate-only and (2) a 25% loss on the daemon's own
// ~9000 of book is 3.6% of 62647 and never trips it. The tests below pin BOTH directions.

/// A `(primary sim Delta, extra bybit)` two-engine core with `seed_cash` on both, so the latch's
/// capital base is `2 · seed`. The bybit engine's account is flipped to `Authoritative` with
/// `wallet` USDT through the REAL adoption path (`Account::apply_account_state`, the same fold a
/// live venue `AccountState` frame and `CoreThread::reconcile_reports` both take) rather than by
/// assigning the field — so the test exercises the mode the defect lives in.
fn drawdown_core_with_venue_wallet(
    seed: f64,
    wallet: f64,
) -> CoreThread<RecordingClient<OrderSessions>> {
    let primary = sim_engine_with(RecordingClient::<OrderSessions>::default());
    let mut extra = Engine::new(
        Account::new(1.0, Venue::Bybit, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        RecordingClient::<OrderSessions>::default(),
        Venue::Bybit,
        "ETHUSDT",
    );
    extra.share_sessions(vike_order_sessions::test_support::table());
    drawdown_set_wallet(&mut extra, wallet);
    let mut core = core_of(
        primary,
        vec![(seed, extra)],
        CoreConfig { seed_cash: seed, ..CoreConfig::default() },
    );
    core.hot.config.seed_cash = seed;
    core
}

/// Adopt `wallet` USDT authoritatively onto `engine` — the venue's attested balance for the WHOLE
/// account the credentials open. Absolute, not additive (see `Account::apply_account_state`), so
/// calling it twice is exactly what a third-party deposit/withdrawal looks like from here.
fn drawdown_set_wallet(engine: &mut Engine<RecordingClient<OrderSessions>>, wallet: f64) {
    engine.account.apply_account_state(
        &vike_model::events::AccountState {
            venue: Venue::Bybit,
            balances: vec![(vike_model::Asset::USDT, wallet)],
            timestamp: 0,
            route_key: None,
        },
        vike_model::Asset::USDT,
    );
    assert_eq!(
        engine.account.balance_mode,
        BalanceMode::Authoritative,
        "the frame must flip the mode"
    );
}

/// ⚠ **A THIRD PARTY moving money in a shared venue wallet must not trip this daemon.** The
/// daemon's own book is FLAT throughout: no position, no fill, no commission, no funding. Only the
/// venue-attested balance changes, by −23647.
///
/// FAILS on the pre-fix latch: `Σ resolved_equity` seeds an HWM of `1000 + 53647.10600813` and
/// then reads `1000 + 30000`, a 43.3% drawdown, so the whole core latches liquidate-only because
/// somebody else took their money out.
#[test]
fn a_third_party_wallet_movement_does_not_move_the_drawdown_latch() {
    let mut core = drawdown_core_with_venue_wallet(1_000.0, 53_647.10600813);
    core.sweep_drawdown_latch(0.2);
    assert_eq!(
        core.latch_groups()[0].peak,
        Some(2_000.0),
        "the HWM is the CONFIGURED capital base (2 × 1000), not the 54647 the account holds"
    );
    // ...and now somebody else withdraws 23647 from the shared account.
    drawdown_set_wallet(&mut core.hot.extra_engines[0].1, 30_000.0);
    core.sweep_drawdown_latch(0.2);
    assert_eq!(
        core.hot.engine.trading_state,
        TradingState::Active,
        "a wallet this daemon does not own moved; its own PnL did not, so nothing may latch"
    );
    assert_eq!(
        core.hot.extra_engines[0].1.trading_state,
        TradingState::Active,
        "and the venue engine stays Active too — the latch flips every engine or none"
    );
    assert!(
        said_notes(&core, &DRAWDOWN_LATCH_NOTES.map(NoteCoreRiskId::word)).is_empty(),
        "no latch warning, and no DISARMED warning either: {:?}",
        core.hot.recent
    );
    assert_eq!(core.latch_groups()[0].peak, Some(2_000.0), "the HWM did not move either");
}

/// The other half, and the one that must NOT be lost in the process: a real loss on the daemon's
/// OWN book latches at the configured fraction of its own capital, even while a large adopted
/// wallet sits beside it. 25% of 2000 of capital, with 53647 of somebody else's money in the same
/// account.
///
/// FAILS on the pre-fix latch: `Σ resolved_equity` moves from 54647.1 to 54147.1, a 0.91%
/// drawdown, so a 20% rule never fires — the exact invisibility the the CI box measurement showed.
#[test]
fn a_real_loss_on_the_daemons_own_book_latches_at_the_threshold() {
    let mut core = drawdown_core_with_venue_wallet(1_000.0, 53_647.10600813);
    // The daemon's own position, on the VENUE engine (the live mount — where the loss really is).
    set_position(&mut core.hot.extra_engines[0].1, "bybit", "ETHUSDT", 10.0, 100.0);
    core.hot.extra_engines[0].1.price_board.set_quote(
        vike_model::InstrumentKey::new(vike_model::Venue::Bybit, "ETHUSDT"),
        100.0,
        100.5,
        1,
    );
    core.sweep_drawdown_latch(0.2);
    assert_eq!(core.hot.engine.trading_state, TradingState::Active, "flat at the HWM seed");
    assert_eq!(
        core.latch_groups()[0].peak,
        Some(2_000.0),
        "HWM = the capital base, own PnL still 0"
    );

    // The long is valued at the BID, which drops to 50: own PnL = 10·(50−100) = −500, i.e. 25% of
    // the 2000 capital base. Nothing about the venue WALLET changed.
    core.hot.extra_engines[0].1.price_board.set_quote(
        vike_model::InstrumentKey::new(vike_model::Venue::Bybit, "ETHUSDT"),
        50.0,
        50.5,
        2,
    );
    core.sweep_drawdown_latch(0.2);
    assert_eq!(
        core.hot.engine.trading_state,
        TradingState::Reducing,
        "a 25% loss of the daemon's own capital must latch a 20% rule"
    );
    assert_eq!(
        core.hot.extra_engines[0].1.trading_state,
        TradingState::Reducing,
        "every engine latches, so the venue mount is liquidate-only too"
    );
    let warn = *said_note(&core, NoteCoreRiskId::LatchTripped.word())
        .first()
        .expect("the latch warning lands in the ring");
    assert_eq!(cents(&warn, "base"), "2000.00", "warning names the base: {warn:?}");
    assert_eq!(cents(&warn, "pnl"), "-500.00", "…and the daemon's own PnL: {warn:?}");
    assert_eq!(cents(&warn, "drawdown_percent"), "25.00", "…and the fraction: {warn:?}");
}

/// STARTUP + RESTART. Before any PnL exists the curve IS the capital base, so the latch is armed
/// against configured capital from the FIRST sweep (the old code seeded from the first OBSERVED
/// equity, i.e. from whatever the wallet held at that instant). Across a restart the four
/// `Account` PnL terms come back through `EngineSnapshotAccount`, so the curve RESUMES underwater — and
/// because the peak seeds at `max(capital_base, curve)` rather than at the curve, a restart
/// forgives no loss booked below configured capital.
#[test]
fn the_drawdown_peak_seeds_at_configured_capital_not_at_an_underwater_restart_curve() {
    // A core whose book is ALREADY down 500 at the first sweep — the post-restart shape.
    let mut core = drawdown_core_with_venue_wallet(1_000.0, 53_647.10600813);
    set_position(&mut core.hot.extra_engines[0].1, "bybit", "ETHUSDT", 10.0, 100.0);
    core.hot.extra_engines[0].1.price_board.set_quote(
        vike_model::InstrumentKey::new(vike_model::Venue::Bybit, "ETHUSDT"),
        50.0,
        50.5,
        1,
    );
    core.sweep_drawdown_latch(0.2);
    assert_eq!(
        core.latch_groups()[0].peak,
        Some(2_000.0),
        "the peak seeds at the capital base, NOT at the 1500 curve it restarted underwater on"
    );
    assert_eq!(
        core.hot.engine.trading_state,
        TradingState::Reducing,
        "so the pre-restart 25% loss is still a 25% drawdown and still latches"
    );
}

/// ⚠ The one failure direction worse than measuring against the wrong number: measuring against
/// NOTHING. A non-positive capital base leaves no denominator for the fraction, so the latch cannot
/// arm — and it says so ONCE rather than sitting silent. (`ProfileRun::validate` refuses this
/// combination at load; this is the belt for a `CoreConfig` assembled directly.)
#[test]
fn a_non_positive_capital_base_disarms_loudly_and_only_once() {
    let mut core = drawdown_core_with_venue_wallet(0.0, 53_647.10600813);
    set_position(&mut core.hot.extra_engines[0].1, "bybit", "ETHUSDT", 10.0, 100.0);
    core.hot.extra_engines[0].1.price_board.set_quote(
        vike_model::InstrumentKey::new(vike_model::Venue::Bybit, "ETHUSDT"),
        50.0,
        50.5,
        1,
    );
    core.sweep_drawdown_latch(0.2);
    core.sweep_drawdown_latch(0.2);
    core.sweep_drawdown_latch(0.2);
    assert_eq!(
        core.hot.engine.trading_state,
        TradingState::Active,
        "no fraction exists, so nothing can be judged breached"
    );
    let disarmed = [NoteCoreRiskId::LatchDisarmed, NoteCoreRiskId::LatchDisarmedGroup];
    let notes = said_notes(&core, &disarmed.map(NoteCoreRiskId::word));
    assert_eq!(notes.len(), 1, "said once, not once per closed bar: {:?}", core.hot.recent);
    // the knob is the id's words (`seed_cash`), so the id says it
    let template = vike_execution::testing::said(Some(&notes[0]), "");
    assert!(template.contains("seed_cash"), "and it names the knob to set: {template}");
}

/// **CHARACTERIZATION of v0.1.80 (pinned as it IS, not as a goal): a STOPPED account stays in the
/// drawdown curve, and a restart that ADOPTS its position counts it twice.** A stop is a zero step (the
/// tombstone keeps its booked PnL and its open position's unrealized PnL in the sums, so a loss is never
/// forgiven by stopping the account), the account starting again flat changes no number, and the one
/// place a position is counted by two engines is the adoption (`hybrid`/`synthesize`/an operator
/// confirm; the default `quarantine` adopts nothing). That over-count is FAIL-SAFE: the latch fires
/// earlier than the true loss warrants, never later. Removing it is a design with three requirements
/// (`crates/vike-execution/src/execution_engine/valuation.rs`'s `resolved_own_pnl`); until one is built this
/// test is the contract, and it must be changed on purpose, not by accident.
#[test]
fn a_stopped_engine_stays_in_the_curve_and_an_adoption_counts_twice() {
    let mut core = drawdown_core_with_venue_wallet(1_000.0, 1_000.0);
    // The latch's own own-PnL fold: `compensated_sum` over the primary, then the extras (`sweep_drawdown_latch`).
    let own_pnl = |core: &CoreThread<RecordingClient<OrderSessions>>| {
        let config = core.hot.config.price_config;
        vike_math::summation::compensated_sum(
            std::iter::once(core.hot.engine.resolved_own_pnl(&config))
                .chain(core.hot.extra_engines.iter().map(|(_, e)| e.resolved_own_pnl(&config))),
        )
    };
    set_position(&mut core.hot.extra_engines[0].1, "bybit", "ETHUSDT", 10.0, 100.0);
    core.hot.extra_engines[0].1.price_board.set_quote(
        vike_model::InstrumentKey::new(vike_model::Venue::Bybit, "ETHUSDT"),
        95.0,
        95.5,
        1,
    );
    core.sweep_drawdown_latch(0.04);
    assert_eq!(own_pnl(&core), -50.0, "PREMISE: 10 x (95 - 100), 2.5% of the 2000 base");
    assert_eq!(core.latch_groups()[0].peak, Some(2_000.0));

    // A STOP is a zero step: the tombstone's -50 stays, the peak and the state do not move.
    core.apply_account_change(
        vike_execution::AccountChange::StopEngine {
            not_running: vike_execution::ArmingNotRunningView {
                account: vike_model::accounts::account_keys::AccountNamed::of(
                    "bybit",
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
    assert!(core.is_retired(1), "PREMISE: the stop tombstoned the bybit engine");
    core.sweep_drawdown_latch(0.04);
    assert_eq!(own_pnl(&core), -50.0, "the stop forgave nothing and moved nothing");
    assert_eq!(core.latch_groups()[0].peak, Some(2_000.0));
    assert_eq!(core.hot.engine.trading_state, TradingState::Active);

    // The account STARTS AGAIN, flat: the seed moves out of the base and the peak, no number changes.
    core.cold.engine_door = Some(
        crate::runtime::cold::account_change::engine_of_parcel::<RecordingClient<OrderSessions>>,
    );
    core.apply_account_change(
        vike_execution::AccountChange::add_engine(
            1_000.0,
            Engine::new(
                Account::new(1.0, Venue::Bybit, None, BalanceMode::Delta),
                RiskGate::new(RiskLimits::new()),
                RecordingClient::<OrderSessions>::default(),
                Venue::Bybit,
                "ETHUSDT",
            ),
        ),
        20,
    );
    assert_eq!(
        core.hot.extra_engines.len(),
        2,
        "PREMISE: the new engine joined beside the tombstone"
    );
    core.sweep_drawdown_latch(0.04);
    assert_eq!(own_pnl(&core), -50.0, "the new engine holds nothing: still the tombstone's -50");
    assert_eq!(core.latch_groups()[0].peak, Some(2_000.0));
    assert_eq!(core.hot.engine.trading_state, TradingState::Active);

    // The reconcile ADOPTS the venue's position into the new engine: the SAME 10 ETH, now held by two
    // engines, and both are summed.
    set_position(&mut core.hot.extra_engines[1].1, "bybit", "ETHUSDT", 10.0, 100.0);
    core.hot.extra_engines[1].1.price_board.set_quote(
        vike_model::InstrumentKey::new(vike_model::Venue::Bybit, "ETHUSDT"),
        95.0,
        95.5,
        2,
    );
    assert_eq!(own_pnl(&core), -100.0, "KNOWN OVER-COUNT: one real -50, counted by both engines");
    core.sweep_drawdown_latch(0.04);
    assert_eq!(
        core.hot.engine.trading_state,
        TradingState::Reducing,
        "fail-safe: a real 2.5% loss trips the 4% rule because it reads 5%"
    );
    let warn = *said_note(&core, NoteCoreRiskId::LatchTripped.word()).first().expect("said");
    assert_eq!(cents(&warn, "pnl"), "-100.00", "{warn:?}");
}

// ---- a paper engine is out of a real group's curve (decision 0285's amendment of 2026-11-16) -------------------

/// A flat bybit engine that STATES `tier`, as the node's mount does.
fn engine_at(tier: vike_model::AccountTier) -> Engine<RecordingClient<OrderSessions>> {
    let mut e = Engine::new(
        Account::new(1.0, Venue::Bybit, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        RecordingClient::<OrderSessions>::default(),
        Venue::Bybit,
        "ETHUSDT",
    );
    e.share_sessions(vike_order_sessions::test_support::table());
    e.set_tier(tier);
    e
}

/// The the CI box shape after the one paper balance: a 1,000 demo engine (engine 0) beside four paper accounts at
/// 100,000 each.
fn demo_beside_four_paper_accounts() -> CoreThread<RecordingClient<OrderSessions>> {
    let paper = (0..4).map(|_| (100_000.0, engine_at(vike_model::AccountTier::Paper))).collect();
    let mut core = core_of(
        engine_at(vike_model::AccountTier::Demo),
        paper,
        CoreConfig { seed_cash: 1_000.0, ..CoreConfig::default() },
    );
    core.hot.config.seed_cash = 1_000.0;
    core
}

/// ⚠ **Four paper accounts at 100,000 do not dilute the latch that guards a 1,000 demo account** (REVIEW-1D
/// finding 1): a 260 loss on the demo (26% of its 1,000) trips the 25% latch. Summed with the paper seeds the base
/// read 401,000 and the trip waited for a 100,250 loss. FAILS on a latch that folds the paper engines in.
#[test]
fn a_demo_loss_trips_the_latch_beside_four_paper_accounts_at_100000() {
    let mut core = demo_beside_four_paper_accounts();
    core.sweep_drawdown_latch(0.25);
    assert_eq!(core.hot.engine.trading_state, TradingState::Active, "PREMISE: flat at the peak");
    let terms = core.drawdown_terms();
    assert_eq!((terms.base, terms.pnl), (1_000.0, 0.0), "the demo's seed alone");

    core.hot.engine.account.realized_pnl = -240.0;
    core.sweep_drawdown_latch(0.25);
    assert_eq!(core.hot.engine.trading_state, TradingState::Active, "24% is under the rule");
    core.hot.engine.account.realized_pnl = -260.0;
    core.sweep_drawdown_latch(0.25);
    assert_eq!(core.hot.engine.trading_state, TradingState::Reducing, "26%: {:?}", core.hot.recent);
    assert!(
        said_note(&core, NoteCoreRiskId::LatchTripped.word())
            .iter()
            .any(|t| cents(t, "base") == "1000.00"),
        "{:?}",
        core.hot.recent
    );
}

/// **A paper loss does not move the real curve**, and a group of paper engines alone is still judged on them, as
/// before: a 30,000 loss on one paper account beside the demo leaves the latch quiet; on a node of two paper accounts
/// only, the curve is their 200,000, and a 60,000 loss (30%) trips the 25% rule.
#[test]
fn a_paper_loss_leaves_a_real_groups_latch_and_a_paper_node_keeps_its_own() {
    let mut core = demo_beside_four_paper_accounts();
    core.sweep_drawdown_latch(0.25);
    core.hot.extra_engines[0].1.account.realized_pnl = -30_000.0;
    core.sweep_drawdown_latch(0.25);
    assert_eq!(core.hot.engine.trading_state, TradingState::Active, "{:?}", core.hot.recent);
    assert_eq!(core.drawdown_terms().pnl, 0.0, "the paper loss is out of the real curve");

    let paper = vec![(100_000.0, engine_at(vike_model::AccountTier::Paper))];
    let mut paper_node = core_of(
        engine_at(vike_model::AccountTier::Paper),
        paper,
        CoreConfig { seed_cash: 100_000.0, ..CoreConfig::default() },
    );
    paper_node.hot.config.seed_cash = 100_000.0;
    paper_node.sweep_drawdown_latch(0.25);
    assert_eq!(paper_node.drawdown_terms().base, 200_000.0, "a paper node is judged on its paper");
    paper_node.hot.extra_engines[0].1.account.realized_pnl = -60_000.0;
    paper_node.sweep_drawdown_latch(0.25);
    assert_eq!(paper_node.hot.engine.trading_state, TradingState::Reducing, "30% of 200,000");
}

/// **A paper account started while the node runs moves no real peak, and the first demo account joining a node of
/// paper accounts takes the peak again** (`account_change.rs`): the paper seed is not in the real base, so shifting
/// the peak by it would forgive a 100,000 loss; a paper peak is no peak of the demo's curve.
#[test]
fn a_hot_started_paper_account_moves_no_real_peak() {
    let mut core = demo_beside_four_paper_accounts();
    core.sweep_drawdown_latch(0.25);
    assert_eq!(core.latch_groups()[0].peak, Some(1_000.0));
    core.cold.engine_door = Some(
        crate::runtime::cold::account_change::engine_of_parcel::<RecordingClient<OrderSessions>>,
    );
    let mut paper = engine_at(vike_model::AccountTier::Paper);
    paper.route_key = vike_execution::testing::account_key("bybit#PAPER5");
    core.apply_account_change(vike_execution::AccountChange::add_engine(100_000.0, paper), 1);
    assert_eq!(
        core.latch_groups()[0].peak,
        Some(1_000.0),
        "the paper seed is out of the real base"
    );
    core.hot.engine.account.realized_pnl = -260.0;
    core.sweep_drawdown_latch(0.25);
    assert_eq!(core.hot.engine.trading_state, TradingState::Reducing, "{:?}", core.hot.recent);

    let mut paper_node = core_of(
        engine_at(vike_model::AccountTier::Paper),
        Vec::new(),
        CoreConfig { seed_cash: 100_000.0, ..CoreConfig::default() },
    );
    paper_node.hot.config.seed_cash = 100_000.0;
    paper_node.sweep_drawdown_latch(0.25);
    assert_eq!(paper_node.latch_groups()[0].peak, Some(100_000.0));
    paper_node.cold.engine_door = Some(
        crate::runtime::cold::account_change::engine_of_parcel::<RecordingClient<OrderSessions>>,
    );
    let mut demo = engine_at(vike_model::AccountTier::Demo);
    demo.route_key = vike_execution::testing::account_key("bybit#DEMO");
    paper_node.apply_account_change(vike_execution::AccountChange::add_engine(1_000.0, demo), 1);
    assert_eq!(paper_node.latch_groups()[0].peak, None, "taken again at the next sweep");
    paper_node.sweep_drawdown_latch(0.25);
    assert_eq!(paper_node.latch_groups()[0].peak, Some(1_000.0), "the demo's curve");
}
