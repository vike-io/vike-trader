//! A restart moves no drawdown verdict: the book a restart HOLDS for an account that ran and has not started since counts
//! as that account's capital (decision 0305's amendment of 2026-12-12; `late_join.rs`'s `HeldCurve`).
//!
//! The production shape of 2026-12-11: twelve USD demo accounts at 1000 each, one venue's market maker down 2446.56 (realized
//! -147, commissions 2299.56), a 25% latch. A deploy restarted the node with the FX market closed, so the three FX venues did
//! not start: their mounts sat on placeholders and their journaled books waited for the join. The latch read
//! `peak=9000.00 curve=6553.44 ... drawdown=27.18%` and put the node in liquidate-only with no new loss.

use super::*;
use vike_order_sessions::OrderSessions;

const SEED: f64 = 1_000.0;

/// The three FX accounts the closed market kept from starting.
const FX: [Venue; 3] = [Venue::Ctrader, Venue::Ig, Venue::Oanda];

/// A flat USD demo account's engine on `venue`, on the seed the spawn gives it (`prepare_engines`).
fn demo_on(venue: Venue) -> Engine<RecordingClient<OrderSessions>> {
    let mut e = engine_on(venue, "EURUSD", RecordingClient::<OrderSessions>::default());
    e.share_sessions(vike_order_sessions::test_support::table());
    e.set_tier(vike_model::AccountTier::Demo);
    e.equity_seed = SEED;
    e
}

/// The account on `venue` did not start: the FX market is closed.
fn closed(venue: Venue) -> vike_execution::ArmingNotRunningView {
    vike_execution::ArmingNotRunningView {
        account: vike_model::accounts::account_keys::AccountNamed::of(
            venue.word(),
            vike_model::accounts::account_keys::AccountLabel::Default,
        ),
        tier: None,
        reason: "FX market closed".to_string(),
        block: Some(vike_model::ArmingBlock::FxMarketClosed),
        refusal_id: None,
    }
}

/// The journaled book of `venue`'s demo account, `realized` its realized PnL.
fn journaled(venue: Venue, realized: f64) -> vike_execution::EngineSnapshot {
    let mut e = demo_on(venue);
    e.account.realized_pnl = realized;
    e.snapshot_state()
}

/// The node after the restart: bybit (engine 0, own PnL -2446.56) and eight more running USD demo accounts, then a
/// placeholder for each FX account, every one waiting; `held` are the books the journal holds for them.
fn restarted(
    held: Vec<vike_execution::EngineSnapshot>,
) -> CoreThread<RecordingClient<OrderSessions>> {
    let mut bybit = demo_on(Venue::Bybit);
    bybit.account.realized_pnl = -147.0;
    bybit.account.commissions_paid = 2_299.56;
    let running = [
        Venue::Binance,
        Venue::Okx,
        Venue::Deribit,
        Venue::Fxcm,
        Venue::Dukascopy,
        Venue::Polymarket,
        Venue::Ibkr,
        Venue::Alpaca,
    ]
    .map(|v| (SEED, demo_on(v)));
    let placeholders = FX.map(|v| {
        let key = vike_execution::testing::account_key(v.word());
        (
            0.0,
            crate::runtime::not_running_placeholder(
                RecordingClient::<OrderSessions>::default(),
                key,
                "EURUSD",
            ),
        )
    });
    core_of(
        bybit,
        running.into_iter().chain(placeholders).collect(),
        CoreConfig {
            seed_cash: SEED,
            not_running: FX.map(closed).into(),
            restored_engines: held,
            ..CoreConfig::default()
        },
    )
}

fn approx(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

/// **(a) Restart neutrality.** The three held books are capital: the base is the twelve accounts' 12,000, the curve
/// 9553.44, a 20.39% drawdown under the 25% rule. FAILS on a latch that leaves the placeholders' accounts out: 9000
/// and 6553.44, the 27.18% the CI box read.
#[test]
fn a_restart_while_three_accounts_wait_on_a_closed_market_moves_no_verdict() {
    let mut core = restarted(FX.map(|v| journaled(v, 0.0)).into());
    core.sweep_drawdown_latch(0.25);
    assert_eq!(
        core.hot.engine.trading_state,
        TradingState::Active,
        "a restart is no loss: {:?}",
        core.hot.recent
    );
    assert!(
        said_notes(&core, &DRAWDOWN_LATCH_NOTES.map(NoteCoreRiskId::word)).is_empty(),
        "{:?}",
        core.hot.recent
    );
    let terms = core.drawdown_terms();
    assert_eq!(terms.base, 12_000.0, "nine running accounts and three held books, 1000 each");
    assert!(approx(terms.pnl, -2_446.56), "bybit's own PnL: {}", terms.pnl);
    assert_eq!(core.latch_groups()[0].peak, Some(12_000.0));
    assert!(terms.foreign.is_empty(), "one dollar group");
}

/// **(b) The join counts nothing twice.** Each FX account starts and gets its book back: the base, the curve and the
/// peak are what they were before it (its held seed and PnL leave as its engine's come in), and nothing trips.
#[test]
fn the_held_accounts_join_and_the_base_the_curve_and_the_peak_stay() {
    let mut core = restarted(vec![
        journaled(Venue::Ctrader, -100.0),
        journaled(Venue::Ig, 0.0),
        journaled(Venue::Oanda, 50.0),
    ]);
    core.sweep_drawdown_latch(0.25);
    let before = core.drawdown_terms();
    assert_eq!(before.base, 12_000.0, "PREMISE: the held books are in the base");
    assert!(approx(before.pnl, -2_496.56), "PREMISE: and their PnL in the curve: {}", before.pnl);
    assert_eq!(core.latch_groups()[0].peak, Some(12_000.0));
    core.cold.engine_door = Some(
        crate::runtime::cold::account_change::engine_of_parcel::<RecordingClient<OrderSessions>>,
    );
    for (n, venue) in FX.into_iter().enumerate() {
        core.apply_account_change(
            vike_execution::AccountChange::add_engine(SEED, demo_on(venue)),
            10 + n as i64,
        );
        let after = core.drawdown_terms();
        assert_eq!(after.base, 12_000.0, "{venue} joined: the base is unchanged");
        assert!(approx(after.pnl, before.pnl), "{venue} joined: the curve too: {}", after.pnl);
        assert_eq!(core.latch_groups()[0].peak, Some(12_000.0), "{venue} joined: the peak too");
        core.sweep_drawdown_latch(0.25);
        assert_eq!(core.hot.engine.trading_state, TradingState::Active, "{:?}", core.hot.recent);
        assert_eq!(core.latch_groups()[0].peak, Some(12_000.0));
    }
    let joined =
        crate::runtime::test_support::said_note(&core, NoteCoreRestoreId::RestoredOnJoin.word());
    assert_eq!(joined.len(), 3, "PREMISE: every book is back on its engine: {joined:?}");
}

/// **(c) No book, no capital.** ig never ran (an inactive row, an adapter that failed): its placeholder holds no book and
/// stays out of the base, as before. oanda's held book states the PAPER tier: out of a group of demo accounts, as a
/// paper engine is. Only ctrader's 1000 joins the nine running accounts.
#[test]
fn a_placeholder_with_no_held_book_and_a_held_paper_book_stay_out() {
    let mut paper = demo_on(Venue::Oanda);
    paper.set_tier(vike_model::AccountTier::Paper);
    paper.equity_seed = 100_000.0;
    paper.account.realized_pnl = -30_000.0;
    let mut core = restarted(vec![journaled(Venue::Ctrader, 0.0), paper.snapshot_state()]);
    let terms = core.drawdown_terms();
    assert_eq!(terms.base, 10_000.0, "nine running accounts and ctrader's held book");
    assert!(approx(terms.pnl, -2_446.56), "the paper loss is out of the real curve: {}", terms.pnl);
    core.sweep_drawdown_latch(0.25);
    assert_eq!(
        core.hot.engine.trading_state,
        TradingState::Active,
        "24.47%: {:?}",
        core.hot.recent
    );
}

/// **(d) A real loss still trips.** On the restart-neutral node, ctrader's held book down 300 and bybit's another 373.44
/// make 3120 of 12,000: 26%, and the 25% latch trips, naming the whole base.
#[test]
fn a_real_loss_on_the_restart_neutral_node_still_trips() {
    let mut core = restarted(vec![
        journaled(Venue::Ctrader, -300.0),
        journaled(Venue::Ig, 0.0),
        journaled(Venue::Oanda, 0.0),
    ]);
    core.sweep_drawdown_latch(0.25);
    assert_eq!(
        core.hot.engine.trading_state,
        TradingState::Active,
        "22.89%: {:?}",
        core.hot.recent
    );
    core.hot.engine.account.realized_pnl -= 373.44;
    core.sweep_drawdown_latch(0.25);
    assert_eq!(core.hot.engine.trading_state, TradingState::Reducing, "26%: {:?}", core.hot.recent);
    let note = latch_trip(&core);
    assert_eq!(cents(&note, "base"), "12000.00", "{note:?}");
    assert_eq!(cents(&note, "pnl"), "-3120.00", "{note:?}");
    assert_eq!(cents(&note, "drawdown_percent"), "26.00", "{note:?}");
}
