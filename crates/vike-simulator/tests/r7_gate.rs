//! THE R7 gate: same strategy + same bars → the R2 backtest engine and the live core in
//! paper mode produce BIT-IDENTICAL fills (ts/side/qty/px/fee/maker), realized PnL,
//! fees, and final position. The strategy logic is defined ONCE (a shared signal fn)
//! and mounted through each runtime's own trait — so the gate proves the RUNTIMES agree,
//! not that two strategy copies happen to.
//!
//! The cross-language chain: the r1/r4 fixtures prove Python backtest == Rust backtest; this
//! gate proves Rust backtest == Rust paper-core; therefore Python backtest == paper.
//!
//! CONDITIONAL-VERB ROWS (trigger-law wave 2): beyond the market-order SMA row, the gate now
//! proves the CONDITIONAL verbs agree too —
//! - `stop verb`: `OrderBrokerSimulator::submit_stop` under `StrategyEngineConfig::emulator_release_stops = true`
//!   == `LiveBrokerState::submit_stop` (always emulator-armed live: the fired conditional releases
//!   as a MARKET and fills the next bar's open). The DEFAULT (`false`) engine semantics —
//!   same-bar fill at the trigger — deliberately diverge from live; that divergence is pinned
//!   in `tests/laws/trigger_law.rs`, not here.
//! - `bracket`: `OrderBrokerSimulator` entry-with-protective-stop + resting TP limit ==
//!   `LiveBrokerState::submit_bracket`'s OTO/OCO triple through the paper book (both stops fill via
//!   the ONE trigger oracle; both sides OCO-cancel the surviving exit).
//! - `stop-limit` and `take-profit` (wave 1 of the new order kinds): `OrderBrokerSimulator::submit_stop_limit`
//!   / `submit_take_profit` == `LiveBrokerState::submit_stop_limit` / `submit_take_profit`, ORDERS the
//!   paper book rests by the same law, each with a taker exit on the trigger event and a maker exit
//!   after the conversion to the plain `Limit`.
//! - `order lists` (wave 4, decision 0264): `OrderBrokerSimulator::submit_oco` / `submit_ladder` ==
//!   `LiveBrokerState::submit_oco` / `submit_ladder` through the paper book: an OCO exit pair (a target
//!   limit and a stop, the first fill cancelling the other) and a bracket ladder (a market entry, a
//!   whole-size stop and two partial targets, OUO), both sides resolving the links by the ONE
//!   contingency book and the ONE OUO spend.
//! - `combos` (wave 6, decision 0266): `OrderBrokerSimulator::submit_combo` == `LiveBrokerState::submit_combo`
//!   through the paper book, over two symbols: a combo priced by its NET and one priced by a limit
//!   on EVERY leg, both filling all legs or none on the event where every leg has a fresh mark, by
//!   the ONE net law (`vike_model::combo_net_cross`) and the ONE per-leg law
//!   (`vike_model::combo_legs_cross`).
//! - `attributes` (the attributes wave, decision 0267): `OrderBrokerSimulator::submit_trailing_take_profit`,
//!   `submit_trailing_percent`, `submit_stop_adjustable` and `submit_limit_attributed` (all-or-none,
//!   and a discretionary amount) == the `LiveBroker` verbs of the same names, ORDERS the paper book
//!   rests by the same law, each as the exit of a long.
//! - `foreign quote` (decision 0243, phase 2): a symbol quoted in USDT on a DOLLAR ledger, converted
//!   by one USDT/USD pair on both sides (`StrategyEngineConfig::conversions` here, the
//!   journaled admission's rate there): the fills bit for bit in the quote currency, each fee the book
//!   states times its fill's rate is the simulator's, and the engine's realized PnL, fees and position
//!   are the simulator's.
//! - `own mark` (decision 0243, phase 3): `USDJPY` on a DOLLAR ledger, the pair its own conversion series
//!   (one over its close), by the same gate; the paper book is told its account's currency
//!   (`ExecutionClientPaper::with_account_currency`) and states each fee in yen itself.
//! - `two mounts` (the portfolio run, `StrategyEngine::new_mounted`): two strategies on one series of
//!   one account, the first under a leverage cap (`vike_model::MountBudget::max_leverage`), here
//!   and as two mounts of the paper core: each mount hears the same fills bit for bit and the same
//!   `over-mount-leverage` denial, and books the same position and realized PnL; the capped mount's
//!   reversal (netted on its own row) and its close of its own short while the account is long (a covered
//!   reduce of its own row) pass on both; and over TWO symbols, a reduce-only order, an order list's OTO
//!   child (one priced above its first leg), an OCO exit, an order on the second symbol, a modify up and two
//!   orders of one callback in two verbs get the same verdict on both (each beside what the mount rests), each denial
//!   and the refused modify heard with the same error, figures and all.
//! - `gate refusal`: one mount under the pre-trade gate's account ceiling (`RiskLimits::max_account_exposure`):
//!   the order the gate refuses is heard `Denied` with the same error, its projection and ceiling, on both.
//! - `path walk` (decision 0327): `InBarRules::path_walk` == `ExecutionClientPaper::with_path_walk`, both walking a
//!   bar by the ONE `vike_fills::bar_walk`, on a bar where the path's order and the adverse-first order part.
//! - `book options` (owner 2026-12-15): on a book and trade tape through `StrategyEngine::run_ticks`, the simulator's
//!   `fill_model = "l2book"`, its risk-averse queue, and both together with the probabilistic queue, against a paper
//!   core whose book has the same option on (`ExecutionClientPaper::with_book_walk`, `with_queue_model`), partial
//!   fills included; and a paper core with neither fills nothing on that tape before a quote, as before.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use vike_model::Venue;
use vike_order_sessions::OrderSessions;

use vike_core::{CoreConfig, LiveBroker, Mount, MountLeg, spawn_core};
use vike_execution::{Account, BalanceMode, BarUpdate, Engine};
use vike_marketdata::Bar;
use vike_model::RiskLimits;
use vike_model::SymbolId;
use vike_model::{
    CommissionSchedule, Fill, LadderSpec, LadderTarget, OrderAttributes, OrderBroker, OrderCombo,
    OrderComboLeg, OrderListLeg, OrderPlacement, OrderStopAdjust, OrderStopAdjustTo, OrderType,
    Strategy, TimeInForce,
};
use vike_paper::{ExecutionClientPaper, replay_bars};
use vike_risk::RiskGate;
use vike_simulator::{
    OrderBrokerSimulator, StrategyEngine, StrategyEngineConfig, StrategyEngineMount,
};

const VENUE: Venue = Venue::Sim;
const SYMBOL: &str = "BTCUSDT";
const INTERVAL: &str = "1m";
const QTY: f64 = 1.0;
const FAST: usize = 5;
const SLOW: usize = 20;
const SLIPPAGE: f64 = 0.0002;
const MAKER: f64 = 0.0002;
const TAKER: f64 = 0.0007;

/// A dropped order's refusal in the screens' words (`vike_errors_table::words_of`), the sentence its row always held.
fn said(reason: &vike_errors::KeptError) -> String {
    vike_errors_table::words_of(vike_errors::HubKey::LOCAL, &reason.code())
}

/// THE shared signal: SMA(FAST) vs SMA(SLOW) over closes → target sign (+1/-1/0=hold).
fn sma_signal(closes: &[f64]) -> i32 {
    if closes.len() < SLOW {
        return 0;
    }
    let mean = |w: &[f64]| w.iter().copied().fold(0.0, |a, b| a + b) / w.len() as f64;
    let fast = mean(&closes[closes.len() - FAST..]);
    let slow = mean(&closes[closes.len() - SLOW..]);
    if fast > slow { 1 } else { -1 }
}

/// Shared decision: given the signal + current signed position, the market delta order.
fn decide(signal: i32, position: f64) -> Option<(i32, f64)> {
    if signal == 0 {
        return None;
    }
    let target = signal as f64 * QTY;
    let delta = target - position;
    if delta.abs() <= 1e-12 {
        return None;
    }
    Some((if delta > 0.0 { 1 } else { -1 }, delta.abs()))
}

// --- THE strategy: written ONCE against the unified OrderBroker seam, runs on BOTH stacks ---
// (backtest: the sim engine core, direct mutation; paper/live: LiveContext, deferred submissions
// through mint → RiskGate → client). This single impl replacing the former GateSmaBacktest +
// GateSmaLive pair IS the write-once property the gate proves. Its order is the taker strategies'
// shape: a market `place` with an empty label, whose returned id it ignores.

#[derive(Default)]
struct GateSma {
    fills: Vec<Fill>,
}

impl<B: OrderBroker> Strategy<B> for GateSma {
    fn on_bar(&mut self, broker: &mut B, bar: &Bar) {
        // backtest bars are symbol-tagged; the live broker is single-scoped and ignores it
        let symbol = bar.symbol.map_or(Some(SymbolId::OWN), |s| broker.symbol_id(s));
        let symbol = symbol.expect("the bar's symbol");
        let closes: Vec<f64> = broker.bars(symbol).iter().map(|b| b.close).collect();
        if let Some((side, qty)) = decide(sma_signal(&closes), broker.position(symbol)) {
            broker.place(symbol, "", side, qty, OrderPlacement::Market, false);
        }
    }

    /// fires in backtest only (the live side journals fills through the engine instead)
    fn on_fill(&mut self, _broker: &mut B, fill: &Fill) {
        self.fills.push(fill.clone());
    }
}

#[test]
fn backtest_equals_paper_core() {
    let bars = vike_simulator::test_support::gen_bars(400, None);

    // ---- backtest (the R2 engine) ----
    let params = StrategyEngineConfig {
        cash: 10_000.0,
        slippage: SLIPPAGE,
        maker_commission: Some(MAKER),
        taker_commission: Some(TAKER),
        ..StrategyEngineConfig::default()
    };
    let mut engine =
        StrategyEngine::new(vec![(SYMBOL.to_string(), bars.clone())], GateSma::default(), params);
    let result = engine.run();
    let engine_fills = engine.strategy.fills.clone();
    let engine_position = engine.core.position_of(SYMBOL).size;
    let engine_realized: f64 = result.trades.iter().map(|t| t.pnl).fold(0.0, |a, b| a + b);
    let engine_fees: f64 = engine_fills.iter().map(|f| f.commission).fold(0.0, |a, b| a + b);
    assert!(engine_fills.len() > 10, "the gate needs real trading: {} fills", engine_fills.len());

    // ---- paper (the live core + ExecutionClientPaper + BacktestDataClient replay) ----
    let client = ExecutionClientPaper::new(VENUE, SYMBOL, SLIPPAGE, MAKER, TAKER);
    let paper_fills: Arc<Mutex<Vec<Fill>>> = Arc::clone(&client.fills);
    let engine = Engine::new(
        Account::new(1.0, VENUE, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        client,
        VENUE,
        SYMBOL,
    );
    let handle = spawn_core(
        engine,
        CoreConfig {
            seed_cash: 10_000.0,
            strategy: Some(Mount {
                order_client_id_code: None,
                account: None,
                symbols: Vec::new(),
                controller_id: None,
                underlying_symbol: None,
                venue: VENUE,
                symbol: SYMBOL.to_string(),
                interval: INTERVAL.to_string(),
                strategy: Box::new(GateSma::default()).into(),
            }),
            ..CoreConfig::default()
        },
    );
    let cell = handle.snapshot_cell();
    replay_bars(
        &handle.bar_sender(),
        VENUE,
        SYMBOL,
        vike_marketdata::interval::BarInterval::from_word(INTERVAL).expect("a bar interval"),
        &bars,
    );
    // the replay is lossless+ordered; wait for the core to drain it
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let done = paper_fills.lock().unwrap().len() >= engine_fills.len();
        if done || Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    handle.shutdown_and_join();
    let snap = cell.load_full();
    let paper: Vec<Fill> = paper_fills.lock().unwrap().clone();

    // ---- THE gate: bit-identical fills ----
    assert_eq!(paper.len(), engine_fills.len(), "fill count");
    for (i, (p, e)) in paper.iter().zip(&engine_fills).enumerate() {
        assert_eq!(p.timestamp, e.timestamp, "fill[{i}] ts");
        assert_eq!(p.side, e.side, "fill[{i}] side");
        assert_eq!(p.size.to_bits(), e.size.to_bits(), "fill[{i}] qty");
        assert_eq!(p.price.to_bits(), e.price.to_bits(), "fill[{i}] px");
        assert_eq!(p.commission.to_bits(), e.commission.to_bits(), "fill[{i}] fee");
        assert_eq!(p.is_maker, e.is_maker, "fill[{i}] maker");
        assert_eq!(p.mode, e.mode, "fill[{i}] mode");
    }

    // realized / fees / position — identical folds over identical fills
    assert_eq!(
        snap.portfolio.realized_pnl.to_bits(),
        engine_realized.to_bits(),
        "realized: paper {} vs engine {}",
        snap.portfolio.realized_pnl,
        engine_realized
    );
    assert_eq!(
        snap.portfolio.commissions_paid.to_bits(),
        engine_fees.to_bits(),
        "fees: paper {} vs engine {}",
        snap.portfolio.commissions_paid,
        engine_fees
    );
    let paper_pos = snap.positions.iter().find(|p| p.symbol == SYMBOL).map_or(0.0, |p| p.size);
    assert_eq!(
        paper_pos.to_bits(),
        engine_position.to_bits(),
        "final position: paper {paper_pos} vs engine {engine_position}"
    );
    assert!(snap.fault.is_none());
    println!(
        "r7 gate green: {} fills bit-identical; realized {}; fees {}; position {}",
        paper.len(),
        snap.portfolio.realized_pnl,
        snap.portfolio.commissions_paid,
        paper_pos
    );
}

// --- conditional-verb rows (trigger-law wave 2) -------------------------------------------
//
// The stop/bracket verbs have no portable `OrderBroker` surface (live arms the emulator / lowers a
// bracket triple), so each row pairs two thin strategy impls sharing the same decision
// constants — the pre-unification gate shape, kept deliberately small.

/// Run the paper stack (core + ExecutionClientPaper) over `bars` with `strategy`, waiting until
/// at least `expect_fills` paper fills landed (or timeout), and return the fill stream.
fn run_paper_stack(
    bars: &[Bar],
    strategy: Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>,
    expect_fills: usize,
) -> Vec<Fill> {
    let client = ExecutionClientPaper::new(VENUE, SYMBOL, SLIPPAGE, MAKER, TAKER);
    run_paper_client(client, bars, strategy, expect_fills)
}

/// [`run_paper_stack`] over a client the row built itself.
fn run_paper_client(
    client: ExecutionClientPaper,
    bars: &[Bar],
    strategy: Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>,
    expect_fills: usize,
) -> Vec<Fill> {
    let paper_fills: Arc<Mutex<Vec<Fill>>> = Arc::clone(&client.fills);
    let engine = Engine::new(
        Account::new(1.0, VENUE, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        client,
        VENUE,
        SYMBOL,
    );
    let handle = spawn_core(
        engine,
        CoreConfig {
            seed_cash: 10_000.0,
            strategy: Some(Mount {
                order_client_id_code: None,
                account: None,
                symbols: Vec::new(),
                controller_id: None,
                underlying_symbol: None,
                venue: VENUE,
                symbol: SYMBOL.to_string(),
                interval: INTERVAL.to_string(),
                strategy: strategy.into(),
            }),
            ..CoreConfig::default()
        },
    );
    replay_bars(
        &handle.bar_sender(),
        VENUE,
        SYMBOL,
        vike_marketdata::interval::BarInterval::from_word(INTERVAL).expect("a bar interval"),
        bars,
    );
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let done = paper_fills.lock().unwrap().len() >= expect_fills;
        if done || Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    handle.shutdown_and_join();

    paper_fills.lock().unwrap().clone()
}

/// Assert the two fill streams are bit-identical (the gate's comparison law), their modes included.
fn assert_fills_identical(paper: &[Fill], engine_fills: &[Fill]) {
    assert_eq!(paper.len(), engine_fills.len(), "fill count");
    for (i, (p, e)) in paper.iter().zip(engine_fills).enumerate() {
        assert_eq!(p.timestamp, e.timestamp, "fill[{i}] ts");
        assert_eq!(p.side, e.side, "fill[{i}] side");
        assert_eq!(p.size.to_bits(), e.size.to_bits(), "fill[{i}] qty");
        assert_eq!(p.price.to_bits(), e.price.to_bits(), "fill[{i}] px");
        assert_eq!(p.commission.to_bits(), e.commission.to_bits(), "fill[{i}] fee");
        assert_eq!(p.is_maker, e.is_maker, "fill[{i}] maker");
        assert_eq!(p.mode, e.mode, "fill[{i}] mode");
    }
}

// ---- row: `fill = "close"` (S8, the owner's ruling of 2026-11-30) ----

/// **A `fill = "close"` strategy's fills, their stamps and modes included**: the simulator under
/// `InBarRules::fill_at_close` with the run's bar length stated, and the paper core whose mount is named in
/// `CoreConfig::mount_fills_at_close` on a stated `paper` engine (`ExecutionClient::fill_at_close`, P7 of the
/// moment): every order fills at the close of the bar that placed it, stamped at that bar's END, of mode
/// `FillMode::Close`, bit for bit on both.
#[test]
fn fill_at_close_row_equals_paper_core() {
    let bars = vike_simulator::test_support::gen_bars(400, None);
    let params = StrategyEngineConfig {
        cash: 10_000.0,
        slippage: SLIPPAGE,
        maker_commission: Some(MAKER),
        taker_commission: Some(TAKER),
        in_bar: vike_model::InBarRules { fill_at_close: true, ..Default::default() },
        // `gen_bars` is one minute a bar, the mount's `INTERVAL`
        inputs: vike_simulator::Inputs { bar_ms: 60_000, series: Vec::new() },
        ..StrategyEngineConfig::default()
    };
    let mut engine =
        StrategyEngine::new(vec![(SYMBOL.to_string(), bars.clone())], GateSma::default(), params);
    engine.run();
    let engine_fills = engine.strategy.fills.clone();
    assert!(engine_fills.len() > 10, "the row needs real trading: {} fills", engine_fills.len());
    for f in &engine_fills {
        assert_eq!(f.mode, vike_model::FillMode::Close, "every fill at a close");
        // at the close of the bar that ends at its stamp
        let bar = bars.iter().find(|b| b.timestamp + 60_000 == f.timestamp).expect("a bar's end");
        let at = vike_fills::broker_sim::adverse_fill_price(bar.close, f.side, SLIPPAGE);
        assert_eq!(
            f.price.to_bits(),
            at.to_bits(),
            "the close of the bar ending at {}",
            f.timestamp
        );
    }

    let client = ExecutionClientPaper::new(VENUE, SYMBOL, SLIPPAGE, MAKER, TAKER);
    let paper_fills: Arc<Mutex<Vec<Fill>>> = Arc::clone(&client.fills);
    let mut paper_engine = Engine::new(
        Account::new(1.0, VENUE, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        client,
        VENUE,
        SYMBOL,
    );
    paper_engine.set_tier(vike_model::AccountTier::Paper);
    let handle = spawn_core(
        paper_engine,
        CoreConfig {
            seed_cash: 10_000.0,
            strategy: Some(Mount {
                order_client_id_code: None,
                account: None,
                symbols: Vec::new(),
                controller_id: Some("closer".to_string()),
                underlying_symbol: None,
                venue: VENUE,
                symbol: SYMBOL.to_string(),
                interval: INTERVAL.to_string(),
                strategy: Box::new(GateSma::default()).into(),
            }),
            mount_fills_at_close: [vike_model::MountId::new("closer")].into_iter().collect(),
            ..CoreConfig::default()
        },
    );
    replay_bars(
        &handle.bar_sender(),
        VENUE,
        SYMBOL,
        vike_marketdata::interval::BarInterval::from_word(INTERVAL).expect("a bar interval"),
        &bars,
    );
    let deadline = Instant::now() + Duration::from_secs(30);
    while paper_fills.lock().unwrap().len() < engine_fills.len() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    handle.shutdown_and_join();
    let paper = paper_fills.lock().unwrap().clone();
    assert_fills_identical(&paper, &engine_fills);
}

// ---- row: a fee SCHEDULE (the paper arm the mount uses, against the simulator's) ----

/// `ExecutionClientPaper::new` is the flat-rate arm, and a mount is built `with_commission_schedule`, so
/// the schedule arm was never held against the simulator. The floor is the exact path on both
/// sides (`OrderBrokerSimulator`'s `fee_curve`); the percent shape is the one the simulator flattens to rates,
/// so bit identity here also holds its "identical arithmetic" claim to the paper number.
#[test]
fn a_fee_schedule_charges_the_same_on_paper_and_in_the_engine() {
    let bars = vike_simulator::test_support::gen_bars(400, None);
    for schedule in [
        CommissionSchedule::PerShareWithFloor { per_share: 0.005, min: 1.0, max_percent: 0.005 },
        CommissionSchedule::PercentMakerTaker { maker_bps: 2.0, taker_bps: 7.0 },
    ] {
        let params = StrategyEngineConfig {
            cash: 10_000.0,
            slippage: SLIPPAGE,
            commission_schedule: Some(schedule),
            ..StrategyEngineConfig::default()
        };
        let mut engine = StrategyEngine::new(
            vec![(SYMBOL.to_string(), bars.clone())],
            GateSma::default(),
            params,
        );
        engine.run();
        let engine_fills = engine.strategy.fills.clone();
        assert!(engine_fills.len() > 10, "the row needs real trading: {}", engine_fills.len());
        assert!(
            engine_fills.iter().all(|f| f.commission > 0.0),
            "{schedule:?} must charge something"
        );

        let client =
            ExecutionClientPaper::with_commission_schedule(VENUE, SYMBOL, SLIPPAGE, schedule);
        let paper =
            run_paper_client(client, &bars, Box::new(GateSma::default()), engine_fills.len());
        assert_fills_identical(&paper, &engine_fills);
        println!("r7 schedule row green: {schedule:?}, {} fills bit-identical", paper.len());
    }
}

// ---- row: a slippage table (the paper book takes the backtest's model) ----

/// A table of `model` with the keys `set` names, every other key absent.
fn slippage_table(
    model: vike_model::SlippageModel,
    set: impl FnOnce(&mut vike_model::ProfileEngineSlippage),
) -> vike_model::ProfileEngineSlippage {
    let mut table = vike_model::ProfileEngineSlippage {
        model,
        value: None,
        ticks: None,
        tick: None,
        base: None,
        exec_time: None,
        window: None,
        gamma: None,
        eta: None,
    };
    set(&mut table);
    table
}

/// **The paper book charges what the engine charges for one slippage table**, the
/// `market_impact` model included: both resolve the table through the ONE
/// `vike_fills::market_impact::slippage_terms`, the engine's bar lane and the paper book price a
/// taker by the ONE `ImpactModelAlmgrenChriss` over the bars that closed before the fill
/// (`window_stats_before`), and the `ticks` amount by the ONE `vike_fills::broker_sim::adverse_fill_amount`.
/// The fills are bit-identical, and the impact row is held to MOVE the price against the flat-only run,
/// so the identity is not two runs that both charged nothing.
#[test]
fn a_slippage_table_charges_the_same_on_paper_and_in_the_engine() {
    let bars = vike_simulator::test_support::gen_bars(400, None);
    let run_engine = |terms: &vike_fills::market_impact::ProfileEngineSlippageTerms| {
        let params = StrategyEngineConfig {
            cash: 10_000.0,
            slippage: terms.fraction,
            slippage_amount: terms.amount,
            impact: terms.impact.as_ref().map(|(model, _)| Arc::clone(model)),
            impact_window: terms
                .impact
                .as_ref()
                .map_or(vike_fills::market_impact::DEFAULT_IMPACT_WINDOW, |(_, w)| *w),
            maker_commission: Some(MAKER),
            taker_commission: Some(TAKER),
            ..StrategyEngineConfig::default()
        };
        let mut engine = StrategyEngine::new(
            vec![(SYMBOL.to_string(), bars.clone())],
            GateSma::default(),
            params,
        );
        engine.run();
        engine.strategy.fills.clone()
    };
    let flat = run_engine(&vike_fills::market_impact::ProfileEngineSlippageTerms {
        fraction: SLIPPAGE,
        amount: 0.0,
        impact: None,
    });
    for table in [
        slippage_table(vike_model::SlippageModel::MarketImpact, |t| {
            t.base = Some(SLIPPAGE);
            t.window = Some(10);
        }),
        slippage_table(vike_model::SlippageModel::MarketImpact, |t| {
            t.base = Some(SLIPPAGE);
            t.gamma = Some(0.9);
            t.eta = Some(0.05);
            t.exec_time = Some(3.0);
        }),
        slippage_table(vike_model::SlippageModel::Ticks, |t| {
            t.ticks = Some(2.0);
            t.tick = Some(0.01);
        }),
        slippage_table(vike_model::SlippageModel::Percent, |t| t.value = Some(0.0005)),
    ] {
        let terms = vike_fills::market_impact::slippage_terms(Some(&table)).expect("valid");
        let engine_fills = run_engine(&terms);
        assert!(engine_fills.len() > 10, "the row needs real trading: {}", engine_fills.len());
        let client = ExecutionClientPaper::new(VENUE, SYMBOL, SLIPPAGE, MAKER, TAKER)
            .with_slippage_terms(terms.clone());
        let paper =
            run_paper_client(client, &bars, Box::new(GateSma::default()), engine_fills.len());
        assert_fills_identical(&paper, &engine_fills);
        if table.model == vike_model::SlippageModel::MarketImpact {
            let moved = engine_fills.iter().zip(&flat).any(|(f, g)| f.price != g.price);
            assert!(
                moved,
                "{table:?}: the impact model charged no fill, so the row proves nothing"
            );
        }
        println!("r7 slippage row green: {table:?}, {} fills bit-identical", paper.len());
    }
}

// ---- row: the volume cap (the paper book takes the backtest's law) ----

/// **The paper book caps a fill by the bar's traded volume as the engine does**: a paper book given
/// the run part's `exchange.volume_limit` share (`ExecutionClientPaper::with_volume_limit`) against the engine's
/// `exchange.volume_limit`, both through the ONE `vike_fills::fill_resolution::volume_cap`. At a share of the
/// generated bars' volume (10 to 15) that cuts a flip of 2 but not an entry of 1, the fills are bit-identical, and
/// the row is held to CUT at least one, so the identity is not two runs the cap never touched.
#[test]
fn a_volume_cap_caps_the_same_on_paper_and_in_the_engine() {
    const LIMIT: f64 = 0.12;
    let bars = vike_simulator::test_support::gen_bars(400, None);
    let params = StrategyEngineConfig {
        cash: 10_000.0,
        slippage: SLIPPAGE,
        maker_commission: Some(MAKER),
        taker_commission: Some(TAKER),
        volume_limit: Some(LIMIT),
        ..StrategyEngineConfig::default()
    };
    let mut engine =
        StrategyEngine::new(vec![(SYMBOL.to_string(), bars.clone())], GateSma::default(), params);
    engine.run();
    let engine_fills = engine.strategy.fills.clone();
    assert!(engine_fills.len() > 10, "the row needs real trading: {}", engine_fills.len());
    assert!(
        engine.core.dropped.iter().any(|d| said(&d.reason) == "volume_cap"),
        "the cap cut no fill, so the row proves nothing"
    );
    let client =
        ExecutionClientPaper::new(VENUE, SYMBOL, SLIPPAGE, MAKER, TAKER).with_volume_limit(LIMIT);
    let paper = run_paper_client(client, &bars, Box::new(GateSma::default()), engine_fills.len());
    assert_fills_identical(&paper, &engine_fills);
    println!("r7 volume-cap row green: {} fills bit-identical", paper.len());
}

// ---- row: the stop VERB (emulator_release_stops mirrors the live OrderEmulationBook) ----

const STOP_CYCLE: usize = 40;

/// shared decision constants: enter long on cycle bars when flat; once long, arm ONE
/// protective sell stop 0.5% under the arming bar's close (tight enough that the LCG tape
/// stops out every cycle — the row needs the RELEASE path to actually run, repeatedly).
fn stop_row_entry_due(index: usize) -> bool {
    index % STOP_CYCLE == 5
}
fn stop_row_stop_price(close: f64) -> f64 {
    close * 0.995
}

#[derive(Default)]
struct StopVerbSim {
    armed: bool,
    fills: Vec<Fill>,
}

impl Strategy<OrderBrokerSimulator> for StopVerbSim {
    fn on_bar(&mut self, ctx: &mut OrderBrokerSimulator, bar: &Bar) {
        let symbol = bar.symbol.unwrap_or_default();
        if ctx.position_of(&symbol).size == 0.0 {
            self.armed = false;
            if stop_row_entry_due(ctx.index) {
                ctx.submit(&symbol, 1, QTY, 0.0, false, None);
            }
        } else if !self.armed {
            self.armed = true;
            ctx.submit_stop(&symbol, -1, QTY, stop_row_stop_price(bar.close), 0.0, false);
        }
    }
    fn on_fill(&mut self, _context: &mut OrderBrokerSimulator, fill: &Fill) {
        self.fills.push(fill.clone());
    }
}

#[derive(Default)]
struct StopVerbLive {
    armed: bool,
}

impl Strategy<LiveBroker<'_>> for StopVerbLive {
    fn on_bar(&mut self, ctx: &mut LiveBroker, bar: &Bar) {
        if OrderBroker::position(ctx, ctx.symbol(SYMBOL).expect("a symbol of the run")) == 0.0 {
            self.armed = false;
            if stop_row_entry_due(ctx.index) {
                ctx.place(
                    ctx.symbol(SYMBOL).expect("a symbol of the run"),
                    "",
                    1,
                    QTY,
                    OrderPlacement::Market,
                    false,
                );
            }
        } else if !self.armed {
            self.armed = true;
            // live: ALWAYS emulator-armed — fires as a market through the one live path
            ctx.submit_stop(-1, QTY, stop_row_stop_price(bar.close));
        }
    }
}

#[test]
fn stop_verb_release_mode_equals_paper_core() {
    let bars = vike_simulator::test_support::gen_bars(400, None);

    // engine, with the opt-in emulator mirror ON (the live-law mode)
    let params = StrategyEngineConfig {
        cash: 10_000.0,
        slippage: SLIPPAGE,
        maker_commission: Some(MAKER),
        taker_commission: Some(TAKER),
        emulator_release_stops: true,
        ..StrategyEngineConfig::default()
    };
    let mut engine = StrategyEngine::new(
        vec![(SYMBOL.to_string(), bars.clone())],
        StopVerbSim::default(),
        params,
    );
    engine.run();
    let engine_fills = engine.strategy.fills.clone();
    assert!(engine_fills.len() >= 4, "the row needs real stop-outs: {}", engine_fills.len());

    let paper = run_paper_stack(&bars, Box::new(StopVerbLive::default()), engine_fills.len());
    assert_fills_identical(&paper, &engine_fills);
    println!("r7 stop-verb row green: {} fills bit-identical", paper.len());
}

// ---- row: the BRACKET (protective stop + TP vs the OTO/OCO triple) ----

const BRACKET_CYCLE: usize = 60;

fn bracket_row_entry_due(index: usize) -> bool {
    index % BRACKET_CYCLE == 5
}
fn bracket_row_stop_price(close: f64) -> f64 {
    close * 0.98
}
fn bracket_row_take_profit_price(close: f64) -> f64 {
    close * 1.02
}

#[derive(Default)]
struct BracketSim {
    fills: Vec<Fill>,
}

impl Strategy<OrderBrokerSimulator> for BracketSim {
    fn on_bar(&mut self, ctx: &mut OrderBrokerSimulator, bar: &Bar) {
        let symbol = bar.symbol.unwrap_or_default();
        if ctx.position_of(&symbol).size == 0.0
            && ctx.pending_of(&symbol).is_empty()
            && bracket_row_entry_due(ctx.index)
        {
            // entry + protective stop (the implicit kind-linked bracket) + resting TP limit
            ctx.submit(&symbol, 1, QTY, 0.0, false, Some(bracket_row_stop_price(bar.close)));
            ctx.submit_limit(
                &symbol,
                -1,
                QTY,
                bracket_row_take_profit_price(bar.close),
                0.0,
                false,
                None,
            );
        }
    }
    fn on_fill(&mut self, _context: &mut OrderBrokerSimulator, fill: &Fill) {
        self.fills.push(fill.clone());
    }
}

#[derive(Default)]
struct BracketLive;

impl Strategy<LiveBroker<'_>> for BracketLive {
    fn on_bar(&mut self, ctx: &mut LiveBroker, bar: &Bar) {
        // the live side cannot see the paper book's resting orders; the cycle spacing
        // guarantees the prior bracket resolved — the guarantee the sim side's `pending_of`
        // check enforces explicitly
        if OrderBroker::position(ctx, ctx.symbol(SYMBOL).expect("a symbol of the run")) == 0.0
            && bracket_row_entry_due(ctx.index)
        {
            ctx.submit_bracket(
                1,
                QTY,
                None,
                bracket_row_stop_price(bar.close),
                bracket_row_take_profit_price(bar.close),
            );
        }
    }
}

#[test]
fn bracket_row_equals_paper_core() {
    let bars = vike_simulator::test_support::gen_bars(400, None);

    let params = StrategyEngineConfig {
        cash: 10_000.0,
        slippage: SLIPPAGE,
        maker_commission: Some(MAKER),
        taker_commission: Some(TAKER),
        ..StrategyEngineConfig::default()
    };
    let mut engine = StrategyEngine::new(
        vec![(SYMBOL.to_string(), bars.clone())],
        BracketSim::default(),
        params,
    );
    engine.run();
    let engine_fills = engine.strategy.fills.clone();
    assert!(engine_fills.len() >= 4, "the row needs entries + exits: {}", engine_fills.len());

    let paper = run_paper_stack(&bars, Box::new(BracketLive), engine_fills.len());
    assert_fills_identical(&paper, &engine_fills);
    println!("r7 bracket row green: {} fills bit-identical", paper.len());
}

// ---- rows: the STOP-LIMIT and TAKE-PROFIT verbs (wave 1 of the new order kinds) ----
//
// Both are ORDERS the paper book rests and fills by the one law (`vike_model::order_fill_price`,
// reached through `OrderResting::from_request`), so the engine runs its default mode: no emulator
// mirror. The limits sit where some trigger bars reach them and some do not, so each row books a
// taker exit on the trigger event AND a maker exit after the conversion to the plain `Limit`.

const KIND_CYCLE: usize = 40;

fn kind_row_entry_due(index: usize) -> bool {
    index % KIND_CYCLE == 5
}

/// A SELL stop-limit 0.5% under the arming close, its limit AT that close: a trigger bar that comes
/// back up to it fills there as a taker, one that does not rests it as the `Limit` there.
fn stop_limit_row_levels(close: f64) -> (f64, f64) {
    (close * 0.995, close)
}

/// A SELL take-profit 0.3% over the arming close: a market-if-touched on even cycles, a
/// limit-if-touched with its limit 0.6% over the close on odd ones.
fn take_profit_row_levels(index: usize, close: f64) -> (f64, Option<f64>) {
    (close * 1.003, ((index / KIND_CYCLE) % 2 == 1).then_some(close * 1.006))
}

#[derive(Debug, Clone, Copy)]
enum KindRow {
    StopLimit,
    TakeProfit,
}

struct KindRowSim {
    row: KindRow,
    armed: bool,
    fills: Vec<Fill>,
}

impl Strategy<OrderBrokerSimulator> for KindRowSim {
    fn on_bar(&mut self, ctx: &mut OrderBrokerSimulator, bar: &Bar) {
        let symbol = bar.symbol.unwrap_or_default();
        if ctx.position_of(&symbol).size == 0.0 {
            self.armed = false;
            if kind_row_entry_due(ctx.index) {
                ctx.submit(&symbol, 1, QTY, 0.0, false, None);
            }
        } else if !self.armed {
            self.armed = true;
            match self.row {
                KindRow::StopLimit => {
                    let (trigger, limit) = stop_limit_row_levels(bar.close);
                    ctx.submit_stop_limit(&symbol, -1, QTY, trigger, limit, 0.0, false);
                }
                KindRow::TakeProfit => {
                    let (trigger, limit) = take_profit_row_levels(ctx.index, bar.close);
                    ctx.submit_take_profit(&symbol, -1, QTY, trigger, limit, 0.0, false);
                }
            }
        }
    }
    fn on_fill(&mut self, _context: &mut OrderBrokerSimulator, fill: &Fill) {
        self.fills.push(fill.clone());
    }
}

struct KindRowLive {
    row: KindRow,
    armed: bool,
}

impl Strategy<LiveBroker<'_>> for KindRowLive {
    fn on_bar(&mut self, ctx: &mut LiveBroker, bar: &Bar) {
        if OrderBroker::position(ctx, ctx.symbol(SYMBOL).expect("a symbol of the run")) == 0.0 {
            self.armed = false;
            if kind_row_entry_due(ctx.index) {
                ctx.place(
                    ctx.symbol(SYMBOL).expect("a symbol of the run"),
                    "",
                    1,
                    QTY,
                    OrderPlacement::Market,
                    false,
                );
            }
        } else if !self.armed {
            self.armed = true;
            match self.row {
                KindRow::StopLimit => {
                    let (trigger, limit) = stop_limit_row_levels(bar.close);
                    ctx.submit_stop_limit(-1, QTY, trigger, limit);
                }
                KindRow::TakeProfit => {
                    let (trigger, limit) = take_profit_row_levels(ctx.index, bar.close);
                    ctx.submit_take_profit(-1, QTY, trigger, limit);
                }
            }
        }
    }
}

/// The engine's fills for `row`, then the paper stack's, bit for bit.
fn kind_row_equals_paper_core(row: KindRow) {
    let bars = vike_simulator::test_support::gen_bars(400, None);
    let params = StrategyEngineConfig {
        cash: 10_000.0,
        slippage: SLIPPAGE,
        maker_commission: Some(MAKER),
        taker_commission: Some(TAKER),
        ..StrategyEngineConfig::default()
    };
    let sim = KindRowSim { row, armed: false, fills: Vec::new() };
    let mut engine = StrategyEngine::new(vec![(SYMBOL.to_string(), bars.clone())], sim, params);
    engine.run();
    let engine_fills = engine.strategy.fills.clone();
    let exits =
        |maker: bool| engine_fills.iter().filter(|f| f.side < 0 && f.is_maker == maker).count();
    let (taker, maker) = (exits(false), exits(true));
    assert!(taker > 0 && maker > 0, "{row:?}: the row needs both fee classes: {engine_fills:?}");

    let live = KindRowLive { row, armed: false };
    let paper = run_paper_stack(&bars, Box::new(live), engine_fills.len());
    assert_fills_identical(&paper, &engine_fills);
    println!(
        "r7 {row:?} row green: {} fills bit-identical ({taker} taker, {maker} maker exits)",
        paper.len()
    );
}

#[test]
fn stop_limit_verb_equals_paper_core() {
    kind_row_equals_paper_core(KindRow::StopLimit);
}

#[test]
fn take_profit_verb_equals_paper_core() {
    kind_row_equals_paper_core(KindRow::TakeProfit);
}

// ---- rows: the ORDER LISTS (wave 4 of the new order kinds) ----
//
// Each pairs two thin impls over the same decision helpers, as the bracket row does. The OCO pair is
// armed over a long the way the kind rows arm their exit; the ladder is placed flat, as the bracket.

const LIST_CYCLE: usize = 60;

fn list_row_entry_due(index: usize) -> bool {
    index % LIST_CYCLE == 5
}

/// A reduce-only GTC SELL exit of `qty`: a limit at `price`, or a stop at `trigger_price`.
fn exit_leg(
    qty: f64,
    order_type: OrderType,
    price: Option<f64>,
    trigger_price: Option<f64>,
) -> OrderListLeg {
    OrderListLeg {
        side: -1,
        qty,
        order_type,
        price,
        trigger_price,
        trail: None,
        reduce_only: true,
        time_in_force: TimeInForce::Gtc,
        parent: None,
        contingency: None,
        linked: Vec::new(),
        order_client_id: None,
    }
}

/// The OCO row's exit pair over a long: a target limit 0.4% over the arming close and a stop 0.5%
/// under it (the verb links them).
fn oco_row_legs(close: f64) -> (OrderListLeg, OrderListLeg) {
    (
        exit_leg(QTY, OrderType::Limit, Some(close * 1.004), None),
        exit_leg(QTY, OrderType::Stop, None, Some(close * 0.995)),
    )
}

/// The ladder row's stop (1% under the placing close) and its two half-size targets (0.4% and 0.8% over).
fn ladder_row_levels(close: f64) -> (f64, Vec<LadderTarget>) {
    let half = QTY / 2.0;
    let targets = vec![
        LadderTarget { price: close * 1.004, qty: half },
        LadderTarget { price: close * 1.008, qty: half },
    ];
    (close * 0.99, targets)
}

#[derive(Debug, Clone, Copy)]
enum ListRow {
    Oco,
    Ladder,
}

struct ListRowSim {
    row: ListRow,
    armed: bool,
    fills: Vec<Fill>,
}

impl Strategy<OrderBrokerSimulator> for ListRowSim {
    fn on_bar(&mut self, ctx: &mut OrderBrokerSimulator, bar: &Bar) {
        let symbol_name = bar.symbol.map(String::from).unwrap_or_default();
        let flat = ctx.position_of(&symbol_name).size == 0.0;
        match self.row {
            ListRow::Oco if flat => {
                self.armed = false;
                if list_row_entry_due(ctx.index) {
                    ctx.submit(&symbol_name, 1, QTY, 0.0, false, None);
                }
            }
            ListRow::Oco if !self.armed => {
                self.armed = true;
                let (target, stop) = oco_row_legs(bar.close);
                ctx.submit_oco(&symbol_name, target, stop);
            }
            ListRow::Oco => {}
            ListRow::Ladder => {
                if flat && ctx.pending_of(&symbol_name).is_empty() && list_row_entry_due(ctx.index)
                {
                    let (stop_loss, targets) = ladder_row_levels(bar.close);
                    ctx.submit_ladder(&LadderSpec {
                        venue: VENUE,
                        symbol: symbol_name.as_str().into(),
                        side: 1,
                        qty: QTY,
                        entry_price: None,
                        stop_loss,
                        targets,
                        account: None,
                    });
                }
            }
        }
    }
    fn on_fill(&mut self, _context: &mut OrderBrokerSimulator, fill: &Fill) {
        self.fills.push(fill.clone());
    }
}

struct ListRowLive {
    row: ListRow,
    armed: bool,
}

impl Strategy<LiveBroker<'_>> for ListRowLive {
    fn on_bar(&mut self, ctx: &mut LiveBroker, bar: &Bar) {
        let flat =
            OrderBroker::position(ctx, ctx.symbol(SYMBOL).expect("a symbol of the run")) == 0.0;
        match self.row {
            ListRow::Oco if flat => {
                self.armed = false;
                if list_row_entry_due(ctx.index) {
                    ctx.place(
                        ctx.symbol(SYMBOL).expect("a symbol of the run"),
                        "",
                        1,
                        QTY,
                        OrderPlacement::Market,
                        false,
                    );
                }
            }
            ListRow::Oco if !self.armed => {
                self.armed = true;
                let (target, stop) = oco_row_legs(bar.close);
                ctx.submit_oco(target, stop);
            }
            ListRow::Oco => {}
            // the cycle spacing guarantees the prior ladder resolved, as the bracket row's live side
            ListRow::Ladder => {
                if flat && list_row_entry_due(ctx.index) {
                    let (stop_loss, targets) = ladder_row_levels(bar.close);
                    ctx.submit_ladder(1, QTY, None, stop_loss, targets);
                }
            }
        }
    }
}

/// The engine's fills for `row`, then the paper stack's, bit for bit. Non-vacuous: the row books
/// exits of both fee classes (a target as a maker, a stop as a taker), and the ladder a half-size
/// target.
fn list_row_equals_paper_core(row: ListRow) {
    let bars = vike_simulator::test_support::gen_bars(400, None);
    let params = StrategyEngineConfig {
        cash: 10_000.0,
        slippage: SLIPPAGE,
        maker_commission: Some(MAKER),
        taker_commission: Some(TAKER),
        ..StrategyEngineConfig::default()
    };
    let sim = ListRowSim { row, armed: false, fills: Vec::new() };
    let mut engine = StrategyEngine::new(vec![(SYMBOL.to_string(), bars.clone())], sim, params);
    engine.run();
    let engine_fills = engine.strategy.fills.clone();
    let exits =
        |maker: bool| engine_fills.iter().filter(|f| f.side < 0 && f.is_maker == maker).count();
    let (taker, maker) = (exits(false), exits(true));
    assert!(taker > 0 && maker > 0, "{row:?}: the row needs both fee classes: {engine_fills:?}");
    if matches!(row, ListRow::Ladder) {
        assert!(
            engine_fills.iter().any(|f| f.side < 0 && f.size < QTY),
            "the ladder row needs a partial target: {engine_fills:?}"
        );
    }

    let live = ListRowLive { row, armed: false };
    let paper = run_paper_stack(&bars, Box::new(live), engine_fills.len());
    assert_fills_identical(&paper, &engine_fills);
    println!(
        "r7 {row:?} row green: {} fills bit-identical ({taker} taker, {maker} maker exits)",
        paper.len()
    );
}

#[test]
fn oco_exit_pair_equals_paper_core() {
    list_row_equals_paper_core(ListRow::Oco);
}

#[test]
fn bracket_ladder_equals_paper_core() {
    list_row_equals_paper_core(ListRow::Ladder);
}

// ---- row: the in-bar PATH WALK (decision 0327: the paper book walks a bar as the simulator does) ----

/// Twenty flat bars at 100 but the eighth (index 7), which reaches the OCO row's target (100.4) on the way to its
/// NEARER extreme, the high, before its low crosses the stop (99.5): the one bar where the path's order and the bar's
/// adverse-first order part.
fn walked_bars() -> Vec<Bar> {
    (0..20)
        .map(|i| {
            let (open, high, low, close) =
                if i == 7 { (100.1, 100.6, 99.3, 99.4) } else { (100.0, 100.0, 100.0, 100.0) };
            Bar { timestamp: 60_000 * (i + 1), open, high, low, close, volume: 10.0, symbol: None }
        })
        .collect()
}

/// **The path walk fills an exit in the order the bar's path reaches it, on paper as in the engine**: the OCO row's
/// exit pair over a long on [`walked_bars`], the simulator under `InBarRules::path_walk` and the paper book
/// `with_path_walk` (`vike_fills::bar_walk`, the one walk), bit for bit: the target fills (a maker, at its limit) on
/// the stretch to the high and the stop is cancelled. Non-vacuous: without the walk the engine resolves the same bar
/// adverse-first and fills the STOP instead, so the identity is not two runs the walk never touched.
#[test]
fn a_walked_bar_fills_its_exits_in_path_order_on_paper_and_in_the_engine() {
    let bars = walked_bars();
    let run_engine = |path_walk: bool| {
        let params = StrategyEngineConfig {
            cash: 10_000.0,
            slippage: SLIPPAGE,
            maker_commission: Some(MAKER),
            taker_commission: Some(TAKER),
            in_bar: vike_model::InBarRules { path_walk, ..Default::default() },
            ..StrategyEngineConfig::default()
        };
        let sim = ListRowSim { row: ListRow::Oco, armed: false, fills: Vec::new() };
        let mut engine = StrategyEngine::new(vec![(SYMBOL.to_string(), bars.clone())], sim, params);
        engine.run();
        engine.strategy.fills.clone()
    };
    let walked = run_engine(true);
    let coarse = run_engine(false);
    assert_eq!(walked.len(), 2, "an entry and one exit: {walked:?}");
    assert!(walked[1].is_maker && walked[1].price > 100.0, "the walk fills the target: {walked:?}");
    assert_eq!(coarse.len(), 2, "an entry and one exit: {coarse:?}");
    assert!(
        !coarse[1].is_maker && coarse[1].price < 100.0,
        "without the walk the bar fills the stop: {coarse:?}"
    );

    let client = ExecutionClientPaper::new(VENUE, SYMBOL, SLIPPAGE, MAKER, TAKER).with_path_walk();
    let live = ListRowLive { row: ListRow::Oco, armed: false };
    let paper = run_paper_client(client, &bars, Box::new(live), walked.len());
    assert_fills_identical(&paper, &walked);
    println!("r7 path-walk row green: {} fills bit-identical", paper.len());
}

// ---- rows: COMBOS (wave 6, decision 0266) ----
//
// Two symbols, NEAR then FAR in every step (the backtest's cross-section order, the replay's
// order). The desk decides on FAR's bar, the step's last, so both sides read the same positions:
// a combo the step filled is folded before either side's FAR dispatch. `deribit` is the one venue
// row that takes a combo; a combo priced by its legs goes out only on an engine whose STATED tier
// is paper (`lower_combo`).

const COMBO_VENUE: Venue = Venue::Deribit;
const NEAR: &str = "NEAR";
const FAR: &str = "FAR";
const COMBO_CYCLE: i64 = 20;

/// NEAR is `gen_bars`' walk; FAR its continuation (bars 400..800 restamped onto NEAR's clock), so
/// the spread between them moves.
fn combo_bars() -> (Vec<Bar>, Vec<Bar>) {
    let near = vike_simulator::test_support::gen_bars(400, Some(NEAR));
    let far = vike_simulator::test_support::gen_bars(800, Some(FAR))[400..]
        .iter()
        .zip(&near)
        .map(|(b, n)| Bar { timestamp: n.timestamp, ..b.clone() })
        .collect();
    (near, far)
}

#[derive(Debug, Clone, Copy)]
enum ComboRow {
    /// `+1 NEAR -1 FAR` at a NET limit, this step's net
    Net,
    /// the same legs, each at a limit of its own, this step's close
    Legs,
}

/// THE shared decision. On FAR's bar of a cycle step, with no combo of its own still resting (the
/// NEAR position it was placed at has not moved), buy the spread when flat and sell it when long, at
/// this step's closes.
struct ComboDesk {
    row: ComboRow,
    resting_at: Option<f64>,
}

impl ComboDesk {
    fn decide<B: OrderBroker>(
        &mut self,
        b: &B,
        bar: &Bar,
    ) -> Option<(i32, Vec<OrderComboLeg>, Option<f64>)> {
        if bar.symbol.as_deref() != Some(FAR) {
            return None;
        }
        let pos = b.position(b.symbol(NEAR).expect("a symbol of the run"));
        if self.resting_at == Some(pos) {
            return None;
        }
        self.resting_at = None;
        if (bar.timestamp / 60_000) % COMBO_CYCLE != 5 {
            return None;
        }
        let near = b.bars(b.symbol(NEAR).expect("a symbol of the run")).last().map(|n| n.close)?;
        let side = vike_model::closing_side(pos);
        let leg = |symbol: &str, ratio, px: f64| OrderComboLeg {
            symbol: symbol.into(),
            ratio,
            limit: matches!(self.row, ComboRow::Legs).then_some(px),
        };
        let legs = vec![leg(NEAR, 1, near), leg(FAR, -1, bar.close)];
        let net = matches!(self.row, ComboRow::Net).then_some(near - bar.close);
        self.resting_at = Some(pos);
        Some((side, legs, net))
    }
}

struct ComboSim {
    desk: ComboDesk,
    fills: Vec<Fill>,
}

impl Strategy<OrderBrokerSimulator> for ComboSim {
    fn on_bar(&mut self, ctx: &mut OrderBrokerSimulator, bar: &Bar) {
        if let Some((side, legs, net_limit)) = self.desk.decide(&*ctx, bar) {
            let spec = OrderCombo {
                venue: COMBO_VENUE,
                side,
                qty: QTY,
                legs,
                net_limit,
                time_in_force: TimeInForce::Gtc,
                account: None,
                order_client_id: None,
            };
            assert!(ctx.submit_combo(&spec), "the combo rests: {:?}", ctx.dropped);
        }
    }
    fn on_fill(&mut self, _context: &mut OrderBrokerSimulator, fill: &Fill) {
        self.fills.push(fill.clone());
    }
}

struct ComboLive {
    desk: ComboDesk,
}

impl Strategy<LiveBroker<'_>> for ComboLive {
    fn on_bar(&mut self, ctx: &mut LiveBroker, bar: &Bar) {
        if let Some((side, legs, net_limit)) = self.desk.decide(&*ctx, bar) {
            ctx.submit_combo(side, QTY, legs, net_limit);
        }
    }
}

/// The paper stack over both symbols: a `deribit` paper engine stated `paper`, the mount on NEAR
/// declaring FAR, the bars replayed NEAR then FAR per step.
fn run_combo_paper(row: ComboRow, near: &[Bar], far: &[Bar], expect_fills: usize) -> Vec<Fill> {
    let client = ExecutionClientPaper::new(COMBO_VENUE, NEAR, SLIPPAGE, MAKER, TAKER);
    let paper_fills: Arc<Mutex<Vec<Fill>>> = Arc::clone(&client.fills);
    let mut engine = Engine::new(
        Account::new(1.0, COMBO_VENUE, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        client,
        COMBO_VENUE,
        NEAR,
    );
    engine.set_extra_symbols(vec![FAR.into()]);
    engine.set_tier(vike_model::AccountTier::Paper);
    let live = ComboLive { desk: ComboDesk { row, resting_at: None } };
    let handle = spawn_core(
        engine,
        CoreConfig {
            seed_cash: 10_000.0,
            strategy: Some(Mount {
                order_client_id_code: None,
                account: None,
                symbols: vec![MountLeg::same_venue(FAR)],
                controller_id: None,
                underlying_symbol: None,
                venue: COMBO_VENUE,
                symbol: NEAR.to_string(),
                interval: INTERVAL.to_string(),
                strategy: Box::new(live).into(),
            }),
            ..CoreConfig::default()
        },
    );
    for (n, f) in near.iter().zip(far) {
        for (symbol, bar) in [(NEAR, n), (FAR, f)] {
            let update = BarUpdate {
                venue: COMBO_VENUE,
                symbol: symbol.into(),
                interval: vike_marketdata::interval::BarInterval::from_word(INTERVAL)
                    .expect("a bar interval"),
                // live bars arrive symbol-less; the runtime stamps the series symbol
                bar: Bar { symbol: None, ..bar.clone() },
                sides: None,
                lane: vike_execution::SeriesLaneNo::NONE,
            };
            handle.bar_sender().close(update).expect("core alive during replay");
        }
    }
    let deadline = Instant::now() + Duration::from_secs(30);
    while paper_fills.lock().unwrap().len() < expect_fills && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    handle.shutdown_and_join();
    paper_fills.lock().unwrap().clone()
}

/// The engine's combo fills for `row`, then the paper stack's, bit for bit. Non-vacuous: several
/// combos fill, both ways (a bought spread and a sold one), every one with its two legs at one ts,
/// and at least one rested past the step after it was placed.
fn combo_row_equals_paper_core(row: ComboRow) {
    let (near, far) = combo_bars();
    let params = StrategyEngineConfig {
        cash: 10_000.0,
        slippage: SLIPPAGE,
        maker_commission: Some(MAKER),
        taker_commission: Some(TAKER),
        ..StrategyEngineConfig::default()
    };
    let sim = ComboSim { desk: ComboDesk { row, resting_at: None }, fills: Vec::new() };
    let symbols = vec![(NEAR.to_string(), near.clone()), (FAR.to_string(), far.clone())];
    let mut engine = StrategyEngine::new(symbols, sim, params);
    engine.run();
    let engine_fills = engine.strategy.fills.clone();
    assert!(engine_fills.len() >= 6, "{row:?}: the row needs several combos: {engine_fills:?}");
    assert!(
        engine_fills.chunks(2).all(|p| p.len() == 2 && p[0].timestamp == p[1].timestamp),
        "{row:?}: legs pair"
    );
    assert!(engine_fills.iter().all(|f| f.is_maker), "{row:?}: a priced combo books maker");
    let sold = engine_fills.iter().step_by(2).filter(|f| f.side < 0).count();
    assert!(
        sold > 0 && sold < engine_fills.len() / 2,
        "{row:?}: bought and sold: {engine_fills:?}"
    );
    let late = engine_fills.iter().step_by(2).any(|f| (f.timestamp / 60_000) % COMBO_CYCLE != 6);
    assert!(late, "{row:?}: one combo must rest past the next step: {engine_fills:?}");

    let paper = run_combo_paper(row, &near, &far, engine_fills.len());
    assert_fills_identical(&paper, &engine_fills);
    println!("r7 combo {row:?} row green: {} leg fills bit-identical", paper.len());
}

#[test]
fn net_limit_combo_equals_paper_core() {
    combo_row_equals_paper_core(ComboRow::Net);
}

#[test]
fn leg_limit_combo_equals_paper_core() {
    combo_row_equals_paper_core(ComboRow::Legs);
}

// ---- rows: the ATTRIBUTES wave (decision 0267) ----
//
// Each is the SELL exit of a long, armed the way the kind rows arm theirs, and an ORDER the paper book
// rests by the one law (`vike_model::order_fill_price`), so the engine runs its default mode. The venue
// `paper` names no capability row, so the live core's preflight hands each to the paper book untouched.

#[derive(Debug, Clone, Copy)]
enum AttributeRow {
    TrailingTakeProfit,
    TrailPercent,
    AdjustableStop,
    AllOrNone,
    Discretionary,
}

/// A row's exit, in the terms both verbs take.
enum AttributeExit {
    TrailingTakeProfit { trail: f64, limit_offset: Option<f64> },
    TrailPercent { percent: f64 },
    AdjustableStop { stop: f64, adjust: OrderStopAdjust },
    Limit { price: f64, attributes: OrderAttributes },
}

/// The exit `row` arms over a long at the arming bar `index` closing at `close`:
/// - a trailing take-profit 0.3% of the close off the lowest price since it rests: a market-if-touched
///   on even cycles, a limit 0.1% of the close under its trigger on odd ones;
/// - a trailing stop 0.5% of its extreme;
/// - a stop 0.5% under the close that adjusts once the price is 0.3% over it: to a stop 0.1% over the
///   close on even cycles, to a stop-limit there with its limit at the close on odd ones;
/// - an all-or-none limit 0.3% over the close;
/// - a limit 0.4% over the close with a discretion of 0.2% of it, so it may sell down to 0.2% over.
fn attribute_row_exit(row: AttributeRow, index: usize, close: f64) -> AttributeExit {
    let odd = (index / KIND_CYCLE) % 2 == 1;
    match row {
        AttributeRow::TrailingTakeProfit => AttributeExit::TrailingTakeProfit {
            trail: close * 0.003,
            limit_offset: odd.then_some(close * 0.001),
        },
        AttributeRow::TrailPercent => AttributeExit::TrailPercent { percent: 0.5 },
        AttributeRow::AdjustableStop => {
            let stop = close * 1.001;
            let to = if odd {
                OrderStopAdjustTo::StopLimit { stop, limit: close }
            } else {
                OrderStopAdjustTo::Stop { stop }
            };
            AttributeExit::AdjustableStop {
                stop: close * 0.995,
                adjust: OrderStopAdjust { at: close * 1.003, to },
            }
        }
        AttributeRow::AllOrNone => AttributeExit::Limit {
            price: close * 1.003,
            attributes: OrderAttributes { all_or_none: true, ..OrderAttributes::default() },
        },
        AttributeRow::Discretionary => AttributeExit::Limit {
            price: close * 1.004,
            attributes: OrderAttributes {
                discretionary_amount: Some(close * 0.002),
                ..OrderAttributes::default()
            },
        },
    }
}

struct AttributeRowSim {
    row: AttributeRow,
    armed: bool,
    fills: Vec<Fill>,
}

impl Strategy<OrderBrokerSimulator> for AttributeRowSim {
    fn on_bar(&mut self, ctx: &mut OrderBrokerSimulator, bar: &Bar) {
        let symbol = bar.symbol.unwrap_or_default();
        if ctx.position_of(&symbol).size == 0.0 {
            self.armed = false;
            if kind_row_entry_due(ctx.index) {
                ctx.submit(&symbol, 1, QTY, 0.0, false, None);
            }
        } else if !self.armed {
            self.armed = true;
            match attribute_row_exit(self.row, ctx.index, bar.close) {
                AttributeExit::TrailingTakeProfit { trail, limit_offset } => {
                    ctx.submit_trailing_take_profit(
                        &symbol,
                        -1,
                        QTY,
                        trail,
                        limit_offset,
                        0.0,
                        false,
                    );
                }
                AttributeExit::TrailPercent { percent } => {
                    let kind = OrderType::Trailing;
                    ctx.submit_trailing_percent(
                        &symbol, kind, -1, QTY, percent, None, None, 0.0, false,
                    );
                }
                AttributeExit::AdjustableStop { stop, adjust } => {
                    ctx.submit_stop_adjustable(&symbol, -1, QTY, stop, None, adjust, 0.0, false);
                }
                AttributeExit::Limit { price, attributes } => {
                    ctx.submit_limit_attributed(&symbol, -1, QTY, price, attributes, 0.0, false);
                }
            }
        }
    }
    fn on_fill(&mut self, _context: &mut OrderBrokerSimulator, fill: &Fill) {
        self.fills.push(fill.clone());
    }
}

struct AttributeRowLive {
    row: AttributeRow,
    armed: bool,
}

impl Strategy<LiveBroker<'_>> for AttributeRowLive {
    fn on_bar(&mut self, ctx: &mut LiveBroker, bar: &Bar) {
        if OrderBroker::position(ctx, ctx.symbol(SYMBOL).expect("a symbol of the run")) == 0.0 {
            self.armed = false;
            if kind_row_entry_due(ctx.index) {
                ctx.place(
                    ctx.symbol(SYMBOL).expect("a symbol of the run"),
                    "",
                    1,
                    QTY,
                    OrderPlacement::Market,
                    false,
                );
            }
        } else if !self.armed {
            self.armed = true;
            match attribute_row_exit(self.row, ctx.index, bar.close) {
                AttributeExit::TrailingTakeProfit { trail, limit_offset } => {
                    ctx.submit_trailing_take_profit(-1, QTY, trail, limit_offset, false);
                }
                AttributeExit::TrailPercent { percent } => {
                    ctx.submit_trailing_percent(
                        OrderType::Trailing,
                        -1,
                        QTY,
                        percent,
                        None,
                        None,
                        false,
                    );
                }
                AttributeExit::AdjustableStop { stop, adjust } => {
                    ctx.submit_stop_adjustable(-1, QTY, stop, None, adjust, false);
                }
                AttributeExit::Limit { price, attributes } => {
                    ctx.submit_limit_attributed(-1, QTY, price, attributes);
                }
            }
        }
    }
}

/// The engine's fills for `row`, then the paper stack's, bit for bit. Non-vacuous: the row books
/// entries and at least two exits.
fn attribute_row_equals_paper_core(row: AttributeRow) {
    let bars = vike_simulator::test_support::gen_bars(400, None);
    let params = StrategyEngineConfig {
        cash: 10_000.0,
        slippage: SLIPPAGE,
        maker_commission: Some(MAKER),
        taker_commission: Some(TAKER),
        ..StrategyEngineConfig::default()
    };
    let sim = AttributeRowSim { row, armed: false, fills: Vec::new() };
    let mut engine = StrategyEngine::new(vec![(SYMBOL.to_string(), bars.clone())], sim, params);
    engine.run();
    let engine_fills = engine.strategy.fills.clone();
    let exits =
        |maker: bool| engine_fills.iter().filter(|f| f.side < 0 && f.is_maker == maker).count();
    let (taker, maker) = (exits(false), exits(true));
    assert!(taker + maker >= 2, "{row:?}: the row needs real exits: {engine_fills:?}");

    let live = AttributeRowLive { row, armed: false };
    let paper = run_paper_stack(&bars, Box::new(live), engine_fills.len());
    assert_fills_identical(&paper, &engine_fills);
    println!(
        "r7 {row:?} row green: {} fills bit-identical ({taker} taker, {maker} maker exits)",
        paper.len()
    );
}

#[test]
fn trailing_take_profit_verb_equals_paper_core() {
    attribute_row_equals_paper_core(AttributeRow::TrailingTakeProfit);
}

#[test]
fn percent_trailing_verb_equals_paper_core() {
    attribute_row_equals_paper_core(AttributeRow::TrailPercent);
}

#[test]
fn adjustable_stop_verb_equals_paper_core() {
    attribute_row_equals_paper_core(AttributeRow::AdjustableStop);
}

#[test]
fn all_or_none_limit_equals_paper_core() {
    attribute_row_equals_paper_core(AttributeRow::AllOrNone);
}

#[test]
fn discretionary_limit_equals_paper_core() {
    attribute_row_equals_paper_core(AttributeRow::Discretionary);
}

// ---- row: a symbol QUOTED in another currency than the ledger (decision 0243, phase 2) ----
//
// The ledger is the dollar and the symbol is quoted in USDT, converted by a USDT/USD rate path (the
// owner's amendment of decision 0243: a stablecoin quote converts like a fiat one when the run names its
// pair). The paper book fills in the symbol's own money by the one fill law, and its ENGINE books at the
// rate on the journaled admission (decision 0183: `ContractValue::in_account`, a fee stated in the quote
// currency times the rate); the simulator books at the same pair through `StrategyEngineConfig::conversions`.
// A USDT name is the gate's instrument because the paper BOOK refuses a name it can prove foreign (EURJPY):
// that fence is decision 0243's phase 3. `quote_conversion_law` works a EURJPY example on the simulator alone.

/// The ledger's currency and the symbol's quote currency.
const LEDGER: &str = "USD";
const QUOTE: &str = "USDT";
/// The pair's bar: 37 of the symbol's minutes, closing 30 s into one of them (a conversion bar's close
/// need not meet the series' own).
const PAIR_INTERVAL_MS: i64 = 37 * 60_000;

/// The USDT/USD pair, its close swinging far wider than the stablecoin moves, so a fill booked at a wrong
/// rate (the entry's, the next one's, par) cannot hide in a rounding. Each step is inside the engine's
/// jump cap (`vike_execution::MAX_QUOTE_RATE_STEP`). `QUOTE/LEDGER`: the rate is the close itself.
fn usdt_pair() -> vike_execution::ConversionSeries {
    let closes = [1.0, 1.2, 0.9, 1.1, 0.8, 1.05, 0.95, 1.15, 0.85, 1.0, 1.25];
    let bars = closes.iter().enumerate().map(|(k, &close)| {
        let opened = k as i64 * PAIR_INTERVAL_MS + 30_000 - PAIR_INTERVAL_MS;
        vike_simulator::test_support::bar(opened, close, close, close, close, 1.0)
    });
    vike_execution::ConversionSeries {
        quote_currency: vike_model::currency_asset(QUOTE).expect("a currency code"),
        pair: "test:USDT-USD:37m".into(),
        leg: vike_model::AccountPerQuoteLeg::QuoteIsBase,
        interval_ms: PAIR_INTERVAL_MS,
        bars: std::sync::Arc::new(bars.collect()),
        symbols: vec![SYMBOL.into()],
        par_where_missing: false,
    }
}

/// The rate in force at `ts` (`ConversionSeries::rate_at`, the rule the simulator books by).
fn rate_at(pair: &vike_execution::ConversionSeries, ts: i64) -> vike_model::AccountPerQuote {
    pair.rate_at(ts).expect("a rate in force").account_per_quote
}

/// The paper book with its fills' fee stated in the symbol's QUOTE currency, as a venue that names its fee
/// currency states it (decision 0183, item 9). The book states none for a linear contract, which its
/// engine reads as the ledger's own; everything else is the book's, untouched.
struct PaperStatingFees(ExecutionClientPaper);

impl vike_execution::ExecutionClient for PaperStatingFees {
    type Sessions = OrderSessions;

    fn submit(
        &mut self,
        request: &vike_model::OrderRequest,
        sessions: &std::sync::Arc<OrderSessions>,
    ) -> Result<(), &'static str> {
        self.0.submit(request, sessions)
    }
    fn cancel(
        &mut self,
        key: vike_model::orders::client_id::OrderIdKey,
        sessions: &std::sync::Arc<OrderSessions>,
        intent: vike_model::OrderCancelIntent,
    ) -> Result<(), &'static str> {
        self.0.cancel(key, sessions, intent)
    }
    fn on_bar(&mut self, bar: &Bar) {
        self.0.on_bar(bar);
    }
    fn poll_events(&mut self) -> Option<vike_model::events::Event> {
        use vike_model::events::Event;
        let mut event = self.0.poll_events()?;
        match &mut event {
            Event::Fill(f) => f.commission_asset = vike_model::Asset::from_word(QUOTE),
            Event::OrderFilled(o) => o.fill.commission_asset = vike_model::Asset::from_word(QUOTE),
            Event::OrderPartiallyFilled(o) => {
                o.fill.commission_asset = vike_model::Asset::from_word(QUOTE)
            }
            _ => {}
        }
        Some(event)
    }
}

/// The admission of the mount `symbol`, quoted in `quote`, at `rate`, observed at `as_of_ms`, on the engine
/// `route_key` names: what the node sends to refresh a held rate (the engine judges a rate older than its
/// two-minute window stale).
fn quote_admission(
    route_key: vike_model::accounts::account_keys::AccountRef,
    (symbol, quote): (&str, &str),
    rate: vike_model::AccountPerQuote,
    as_of_ms: i64,
) -> vike_execution::Command {
    vike_execution::Command::AdmitSymbol(Box::new(vike_execution::SymbolAdmission {
        route_key,
        symbol: symbol.into(),
        grid: vike_model::SymbolGrid::default(),
        contract_value: None,
        initial_mark: None,
        initial_mark_ms: None,
        quote_currency: vike_model::Asset::from_word(quote),
        quote_rate: Some(rate.get()),
        rate_as_of_ms: Some(as_of_ms),
        initial_margin_requirement: None,
        release: false,
        margin_mode: None,
    }))
}

#[test]
fn a_symbol_quoted_in_another_currency_books_the_same_on_paper_and_in_the_engine() {
    let bars = vike_simulator::test_support::gen_bars(400, None);
    foreign_quote_row("foreign-quote", (SYMBOL, QUOTE), bars, usdt_pair(), PaperStatingFees);
}

// ---- row: a pair whose BASE is the ledger's currency, rated by its own price (decision 0243, phase 3) ----
//
// `USDJPY` on a dollar ledger: the conversion series IS the traded series (own mark, one over its close), so every
// fill meets the rate of the bar before it. The paper book is the one the node builds for such a mount: told its
// account's currency (`ExecutionClientPaper::with_account_currency`), it takes the pair its name proves foreign and
// states each fill's commission in yen itself, with no wrapper.

/// The dollar's own-mark pair.
const OWN_MARK: &str = "USDJPY";

#[test]
fn an_own_mark_pair_books_the_same_on_paper_and_in_the_engine() {
    let bars = vike_simulator::test_support::gen_bars(400, None);
    let own = vike_execution::ConversionSeries {
        quote_currency: vike_model::currency_asset("JPY").expect("a currency code"),
        pair: "test:USDJPY:1m".into(),
        leg: vike_model::AccountPerQuoteLeg::AccountIsBase,
        interval_ms: bars[1].timestamp - bars[0].timestamp,
        bars: std::sync::Arc::new(bars.clone()),
        symbols: vec![OWN_MARK.into()],
        par_where_missing: false,
    };
    foreign_quote_row("own-mark", (OWN_MARK, "JPY"), bars, own, |book| {
        book.with_account_currency(vike_model::Asset::USD)
    });
}

/// One row of a `symbol` quoted in `quote` on the [`LEDGER`]: the simulator converting by `pair`, against the paper
/// core whose mount is declared quoted in `quote` and is admitted, before each bar, at the rate `pair` has in force
/// at it. `book` makes the core's client of the paper book.
fn foreign_quote_row<C: vike_execution::ExecutionClient + Send + 'static>(
    row: &str,
    (symbol, quote): (&'static str, &'static str),
    bars: Vec<Bar>,
    pair: vike_execution::ConversionSeries,
    book: impl FnOnce(ExecutionClientPaper) -> C,
) where
    C::Sessions: vike_model::orders::client_id::OrderSessionsRead,
{
    // ---- backtest: the simulator converting by the pair ----
    let params = StrategyEngineConfig {
        cash: 10_000.0,
        account_currency: Some(LEDGER.into()),
        conversions: vec![pair.clone()],
        slippage: SLIPPAGE,
        maker_commission: Some(MAKER),
        taker_commission: Some(TAKER),
        ..StrategyEngineConfig::default()
    };
    let mut engine =
        StrategyEngine::new(vec![(symbol.to_string(), bars.clone())], GateSma::default(), params);
    let result = engine.run();
    let engine_fills = engine.strategy.fills.clone();
    let engine_realized: f64 = result.trades.iter().map(|t| t.pnl).fold(0.0, |a, b| a + b);
    let engine_fees: f64 = engine_fills.iter().map(|f| f.commission).fold(0.0, |a, b| a + b);
    let engine_position = engine.core.position_of(symbol).size;
    let rates_used: std::collections::BTreeSet<u64> =
        engine_fills.iter().map(|f| rate_at(&pair, f.timestamp).get().to_bits()).collect();
    assert!(engine_fills.len() > 10, "the gate needs real trading: {}", engine_fills.len());
    assert!(rates_used.len() >= 5, "the fills must meet many rates: {}", rates_used.len());

    // ---- paper: the live core told its ledger, the mount declared quoted in the symbol's money ----
    let client = ExecutionClientPaper::new(VENUE, symbol, SLIPPAGE, MAKER, TAKER);
    let paper_fills: Arc<Mutex<Vec<Fill>>> = Arc::clone(&client.fills);
    let mut live = Engine::new(
        Account::new(1.0, VENUE, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        book(client),
        VENUE,
        symbol,
    );
    live.set_account_currency(LEDGER).expect("a currency code");
    live.declare_mount_quote_currency(quote).expect("the mount is declared");
    let route_key = live.route_key;
    // The core's clock is the time of the message it is about to fold (`on_dequeued` runs just before the
    // dispatch, on the core's own thread): a bar's open, an admission's stamp. A strategy's order is
    // judged at its bar's time too, so every rate is as fresh to the engine as the simulator's is to it.
    let clock = Arc::new(std::sync::atomic::AtomicI64::new(0));
    let (read, stamp) = (Arc::clone(&clock), Arc::clone(&clock));
    let handle = spawn_core(
        live,
        CoreConfig {
            seed_cash: 10_000.0,
            clock: Box::new(move || read.load(std::sync::atomic::Ordering::SeqCst)),
            on_dequeued: Some(Box::new(move |msg: &vike_execution::Ingest| {
                let at = match msg {
                    vike_execution::Ingest::BarClose(u) => u.bar.timestamp,
                    vike_execution::Ingest::Command(vike_execution::Command::AdmitSymbol(a)) => {
                        a.rate_as_of_ms.unwrap_or_default()
                    }
                    _ => return,
                };
                stamp.store(at, std::sync::atomic::Ordering::SeqCst);
            })),
            recent_events_cap: 4_096,
            strategy: Some(Mount {
                order_client_id_code: None,
                account: None,
                symbols: Vec::new(),
                controller_id: None,
                underlying_symbol: None,
                venue: VENUE,
                symbol: symbol.to_string(),
                interval: INTERVAL.to_string(),
                strategy: Box::new(GateSma::default()).into(),
            }),
            ..CoreConfig::default()
        },
    );
    let cell = handle.snapshot_cell();
    // One ingest lane carries both, in order: before each bar, the rate in force at its time, stamped
    // with it (a new rate when a pair bar has closed, else the refresh of the standing one). Before the
    // pair's first close there is none to send (an own-mark pair's first bar): the mount stays unrated.
    let sender = handle.bar_sender();
    for bar in &bars {
        if let Some(rate) = pair.rate_at(bar.timestamp) {
            handle.send_command(quote_admission(
                route_key,
                (symbol, quote),
                rate.account_per_quote,
                bar.timestamp,
            ));
        }
        sender
            .close(BarUpdate {
                venue: VENUE,
                symbol: symbol.into(),
                interval: vike_marketdata::interval::BarInterval::from_word(INTERVAL)
                    .expect("a bar interval"),
                bar: bar.clone(),
                sides: None,
                lane: vike_execution::SeriesLaneNo::NONE,
            })
            .expect("core alive during replay");
    }
    let deadline = Instant::now() + Duration::from_secs(30);
    while paper_fills.lock().unwrap().len() < engine_fills.len() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    handle.shutdown_and_join();
    let snap = cell.load_full();
    let paper: Vec<Fill> = paper_fills.lock().unwrap().clone();

    // ---- THE gate: the fill law's fills, bit for bit; the money at the rate of each fill ----
    assert_eq!(
        paper.len(),
        engine_fills.len(),
        "fill count; the core said {:#?}; its rates {:?}",
        snap.recent_events.iter().filter(|l| !l.starts_with("OrderDenied")).collect::<Vec<_>>(),
        snap.portfolio
            .venues
            .iter()
            .map(|v| (v.quote_rates_in.to_string(), format!("{:?}", v.quote_rates)))
            .collect::<Vec<_>>()
    );
    for (i, (p, e)) in paper.iter().zip(&engine_fills).enumerate() {
        assert_eq!(
            (p.timestamp, p.side, p.is_maker),
            (e.timestamp, e.side, e.is_maker),
            "fill[{i}]"
        );
        assert_eq!(p.size.to_bits(), e.size.to_bits(), "fill[{i}] qty");
        assert_eq!(p.price.to_bits(), e.price.to_bits(), "fill[{i}] px (the quote currency's)");
        // The book states its fee in the quote currency; the simulator books it in dollars at the fill's rate.
        let booked = rate_at(&pair, p.timestamp).to_account(p.commission);
        assert_eq!(
            booked.to_bits(),
            e.commission.to_bits(),
            "fill[{i}] fee: {} {quote}",
            p.commission
        );
    }
    assert_eq!(
        snap.portfolio.realized_pnl.to_bits(),
        engine_realized.to_bits(),
        "realized: paper {} vs engine {}",
        snap.portfolio.realized_pnl,
        engine_realized
    );
    assert_eq!(
        snap.portfolio.commissions_paid.to_bits(),
        engine_fees.to_bits(),
        "fees: paper {} vs engine {}",
        snap.portfolio.commissions_paid,
        engine_fees
    );
    let paper_pos = snap.positions.iter().find(|p| p.symbol == symbol).map_or(0.0, |p| p.size);
    assert_eq!(paper_pos.to_bits(), engine_position.to_bits(), "final position");
    assert!(snap.fault.is_none());
    println!(
        "r7 {row} row green: {} fills over {} rates; realized {} {LEDGER}; fees {} {LEDGER}",
        paper.len(),
        rates_used.len(),
        engine_realized,
        engine_fees
    );
}

// ---- row: two mounts over one account (the portfolio run) ----

/// What one mount heard, shared out of the runtime that owns the strategy.
type Heard = Arc<Mutex<Vec<String>>>;

/// Market orders on its own symbol at the bars `orders` name (`(bar, label, side, qty)`), written
/// once for both stacks; it records each fill it hears bit for bit with its order's id and each denial's
/// id (the n-th order a mount places is id n on both), and the denial's words apart (the simulator's seam
/// refusal says the gate refused it, live's names the cap: the drop the simulator records names it).
struct Scheduled {
    orders: Vec<(i64, &'static str, i32, f64)>,
    heard: Heard,
    denials: Heard,
}

impl<B: OrderBroker> Strategy<B> for Scheduled {
    fn on_bar(&mut self, broker: &mut B, bar: &Bar) {
        for &(at, label, side, qty) in &self.orders {
            if bar.timestamp == 60_000 * (at + 1) {
                broker.place(SymbolId::OWN, label, side, qty, OrderPlacement::Market, false);
            }
        }
    }

    fn on_fill(&mut self, _broker: &mut B, f: &Fill) {
        self.heard.lock().unwrap().push(fill_line(f));
    }

    fn on_order_event(&mut self, _broker: &mut B, event: &vike_model::OrderEvent) {
        hear_denial(event, &self.heard, &self.denials);
    }
}

/// A fill as a mount of the two-mount rows records it: its order's id and its terms bit for bit.
fn fill_line(f: &Fill) -> String {
    let bits = (f.size.to_bits(), f.price.to_bits(), f.commission.to_bits());
    let id = f.order_strategy_id.map(vike_model::OrderStrategyId::get);
    format!("fill {id:?} {} {} {bits:?} {}", f.timestamp, f.side, f.is_maker)
}

/// A denial as a mount of the two-mount rows records it: `denied Some(<id>)` (a refused modify `modify denied
/// Some(<id>)`) in what it heard, its denial's word and its error, figures and all, apart.
fn hear_denial(event: &vike_model::OrderEvent, heard: &Heard, denials: &Heard) {
    let (word, denial, error) = match &event.kind {
        vike_model::OrderEventKind::Denied { denial, error } => ("denied", denial, error),
        vike_model::OrderEventKind::ModifyDenied { denial, error } => {
            ("modify denied", denial, error)
        }
        _ => return,
    };
    let id = event.order_strategy_id.map(vike_model::OrderStrategyId::get);
    heard.lock().unwrap().push(format!("{word} {id:?}"));
    denials.lock().unwrap().push(format!("{denial} {error:?}"));
}

/// The first mount (cap 1.5x the account's 10 000) buys 100 after its sibling (no cap) bought 100,
/// which passes on its own book; its next 80 would take its own book past 15 000 and is refused while
/// its sibling's 80 is not; its sell of 50 is a covered reduce, never judged. Once its sibling sold out,
/// its sell of 150 REVERSES its long 50 to short 100, netted on its row (10 000, passes; the old sum
/// 5 000 + 15 000 refused it); once its sibling bought 250 (the account long 150), its buy of 100 CLOSES
/// its own short, a covered reduce of its own row (the account's position read it as an add, refused).
fn two_mount_orders() -> [Vec<(i64, &'static str, i32, f64)>; 2] {
    let first = vec![
        (35, "a", 1, 100.0),
        (40, "b", 1, 80.0),
        (45, "c", -1, 50.0),
        (50, "e", -1, 150.0),
        (55, "g", 1, 100.0),
    ];
    let second =
        vec![(30, "a", 1, 100.0), (40, "b", 1, 80.0), (48, "d", -1, 180.0), (52, "f", 1, 250.0)];
    [first, second]
}

fn capped() -> vike_model::MountBudget {
    vike_model::MountBudget {
        max_loss: None,
        max_notional: None,
        loss_action: vike_model::MountLossAction::default(),
        max_leverage: Some(1.5),
    }
}

fn scheduled(orders: Vec<(i64, &'static str, i32, f64)>) -> (Scheduled, Heard, Heard) {
    let (heard, denials) = (Heard::default(), Heard::default());
    let strategy = Scheduled { orders, heard: Arc::clone(&heard), denials: Arc::clone(&denials) };
    (strategy, heard, denials)
}

#[test]
fn two_mounts_hear_the_same_fills_and_denial_as_two_mounts_of_the_paper_core() {
    let bars = vike_simulator::test_support::gen_bars(60, None);
    let [first_orders, second_orders] = two_mount_orders();

    // ---- backtest: one portfolio run ----
    let (first, sim_first, sim_denials) = scheduled(first_orders.clone());
    let (second, sim_second, _) = scheduled(second_orders.clone());
    let params = StrategyEngineConfig {
        cash: 10_000.0,
        slippage: SLIPPAGE,
        maker_commission: Some(MAKER),
        taker_commission: Some(TAKER),
        ..StrategyEngineConfig::default()
    };
    let mounts = vec![
        StrategyEngineMount {
            strategy: Box::new(first),
            symbols: vec![SYMBOL.to_string()],
            budget: Some(capped()),
        },
        StrategyEngineMount {
            strategy: Box::new(second),
            symbols: vec![SYMBOL.to_string()],
            budget: None,
        },
    ];
    let mut engine =
        StrategyEngine::new_mounted(vec![(SYMBOL.to_string(), bars.clone())], mounts, params);
    engine.run();
    let reports = engine.mount_reports();
    let dropped: Vec<String> = engine.core.dropped.iter().map(|d| said(&d.reason)).collect();
    let fills_of = |h: &Heard| h.lock().unwrap().iter().filter(|l| l.starts_with("fill")).count();
    let engine_fills = fills_of(&sim_first) + fills_of(&sim_second);
    assert_eq!(engine_fills, 8, "the row needs its eight fills (a reversal and a close)");

    // ---- paper: two mounts of the live core over one account ----
    let client = ExecutionClientPaper::new(VENUE, SYMBOL, SLIPPAGE, MAKER, TAKER);
    let paper_fills: Arc<Mutex<Vec<Fill>>> = Arc::clone(&client.fills);
    let engine = Engine::new(
        Account::new(1.0, VENUE, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        client,
        VENUE,
        SYMBOL,
    );
    let (first, paper_first, paper_denials) = scheduled(first_orders);
    let (second, paper_second, _) = scheduled(second_orders);
    let mount = |id: &str, strategy: Scheduled| Mount {
        order_client_id_code: None,
        account: None,
        symbols: Vec::new(),
        controller_id: Some(id.to_string()),
        underlying_symbol: None,
        venue: VENUE,
        symbol: SYMBOL.to_string(),
        interval: INTERVAL.to_string(),
        strategy: Box::new(strategy).into(),
    };
    let handle = spawn_core(
        engine,
        CoreConfig {
            seed_cash: 10_000.0,
            strategy: Some(mount("first", first)),
            extra_mounts: vec![mount("second", second)],
            mount_budgets: [(vike_model::MountId::new("first"), capped())].into_iter().collect(),
            ..CoreConfig::default()
        },
    );
    let cell = handle.snapshot_cell();
    replay_bars(
        &handle.bar_sender(),
        VENUE,
        SYMBOL,
        vike_marketdata::interval::BarInterval::from_word(INTERVAL).expect("a bar interval"),
        &bars,
    );
    let deadline = Instant::now() + Duration::from_secs(30);
    while paper_fills.lock().unwrap().len() < engine_fills && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    handle.shutdown_and_join();
    let snap = cell.load_full();

    // ---- THE row: each mount heard the same, and books the same ----
    let (sim, paper) = ([sim_first, sim_second], [paper_first, paper_second]);
    for (k, (s, p)) in sim.iter().zip(&paper).enumerate() {
        let (s, p) = (s.lock().unwrap().clone(), p.lock().unwrap().clone());
        assert_eq!(s, p, "mount {k}: what it heard, here and on the paper core");
    }
    // `b`, the first mount's second order: id 2
    assert!(sim[0].lock().unwrap().iter().any(|l| l == "denied Some(2)"), "the cap refused");
    let refusal = vike_model::RefusalOrderDenialId::OverMountLeverage.template();
    assert!(dropped.len() == 1 && dropped[0].starts_with(refusal), "{dropped:?}");
    let live_denials = paper_denials.lock().unwrap().clone();
    assert!(live_denials.len() == 1 && live_denials[0].starts_with(refusal), "{live_denials:?}");
    // the cap's refusal is heard with live's error (its `RefusalExecutionRisk`'s code, figures and all), not its denial's
    let sim_denials = sim_denials.lock().unwrap().clone();
    assert_eq!(sim_denials, live_denials, "the error heard, here and on the paper core");
    for (report, id) in reports.iter().zip(["first", "second"]) {
        let view = snap
            .mounts
            .iter()
            .find(|m| m.mount_id == vike_model::MountId::new(id))
            .expect("the mount's row");
        let row = &report.rows[0].1;
        assert_eq!(row.size.to_bits(), view.position.to_bits(), "{id}: position");
        assert_eq!(row.realized_net().to_bits(), view.realized_pnl.to_bits(), "{id}: realized");
    }
    assert!(snap.fault.is_none());
}

// ---- row: two mounts over TWO symbols, every kind of order the leverage cap judges ----

const SECOND: &str = "ETHUSDT";

/// One order a [`Kinds`] mount sends on its acting symbol's bar of a step.
#[derive(Clone, Copy)]
enum Kind {
    /// a market order: `(symbol, label, side, qty)`
    Market(&'static str, &'static str, i32, f64),
    /// a REDUCE-ONLY market sell of `qty` on [`SYMBOL`]: `(label, qty)`
    ReduceOnly(&'static str, f64),
    /// an order list on [`SYMBOL`]: a market buy of 1 (the first label) arming a breakout buy of `qty` at
    /// `trigger` (the second): `(labels, qty, trigger)`
    Oto((&'static str, &'static str), f64, f64),
    /// an OCO pair on [`SYMBOL`], two orders of `side` · `qty` each as `orders` state them, reduce-only or
    /// not: `(labels, side, qty, orders, reduce_only)`
    Oco((&'static str, &'static str), i32, f64, (OrderPlacement, OrderPlacement), bool),
    /// a resting limit buy on [`SYMBOL`]: `(label, qty, price)`
    Rest(&'static str, f64, f64),
    /// a modify of the last [`Kind::Rest`] order's quantity, by the id its place returned
    Modify(f64),
}

/// Sends `orders` (`(step, kind)`) on `acts_on`'s bar of each step, written once for both stacks, and hears
/// as [`Scheduled`] does: each fill bit for bit, each denial's id, the denial's words apart.
struct Kinds {
    acts_on: &'static str,
    orders: Vec<(i64, Kind)>,
    /// the id the last [`Kind::Rest`] place returned
    rested: Option<vike_model::OrderStrategyId>,
    heard: Heard,
    denials: Heard,
}

impl<B: OrderBroker> Strategy<B> for Kinds {
    fn on_bar(&mut self, broker: &mut B, bar: &Bar) {
        if bar.symbol.as_deref() != Some(self.acts_on) {
            return;
        }
        let leg = |side: i32, qty: f64, order: OrderPlacement, parent, reduce_only| {
            let (order_type, price, trigger_price, trail) = order.request_terms();
            OrderListLeg {
                side,
                qty,
                order_type,
                price,
                trigger_price,
                trail,
                reduce_only,
                time_in_force: TimeInForce::Gtc,
                parent,
                contingency: None,
                linked: Vec::new(),
                order_client_id: None,
            }
        };
        let oco = |leg: OrderListLeg, other: usize| OrderListLeg {
            contingency: Some(vike_model::ContingencyType::Oco),
            linked: vec![other],
            ..leg
        };
        for &(at, kind) in &self.orders {
            if bar.timestamp != 60_000 * (at + 1) {
                continue;
            }
            match kind {
                Kind::Market(symbol, label, side, qty) => {
                    let symbol = broker.symbol(symbol).expect("a symbol of the run");
                    broker.place(symbol, label, side, qty, OrderPlacement::Market, false);
                }
                Kind::ReduceOnly(label, qty) => {
                    broker.place(
                        broker.symbol(SYMBOL).expect("a symbol of the run"),
                        label,
                        -1,
                        qty,
                        OrderPlacement::Market,
                        true,
                    );
                }
                Kind::Oto((e, c), qty, trigger) => {
                    let entry = leg(1, 1.0, OrderPlacement::Market, None, false);
                    let child = leg(1, qty, OrderPlacement::Stop { trigger }, Some(0), false);
                    broker.place_group(
                        broker.symbol(SYMBOL).expect("a symbol of the run"),
                        vec![(e.into(), entry), (c.into(), child)],
                    );
                }
                Kind::Oco((a, b), side, qty, (first, other), reduce_only) => {
                    let first = oco(leg(side, qty, first, None, reduce_only), 1);
                    let other = oco(leg(side, qty, other, None, reduce_only), 0);
                    broker.place_group(
                        broker.symbol(SYMBOL).expect("a symbol of the run"),
                        vec![(a.into(), first), (b.into(), other)],
                    );
                }
                Kind::Rest(label, qty, price) => {
                    let limit = OrderPlacement::Limit { price };
                    self.rested = Some(broker.place(
                        broker.symbol(SYMBOL).expect("a symbol of the run"),
                        label,
                        1,
                        qty,
                        limit,
                        false,
                    ));
                }
                Kind::Modify(qty) => {
                    let rested = self.rested.expect("a Kind::Rest before its modify");
                    broker.modify(rested, Some(qty), None, None);
                }
            }
        }
    }

    fn on_fill(&mut self, _broker: &mut B, f: &Fill) {
        self.heard.lock().unwrap().push(fill_line(f));
    }

    fn on_order_event(&mut self, _broker: &mut B, event: &vike_model::OrderEvent) {
        hear_denial(event, &self.heard, &self.denials);
    }
}

/// `first` (cap 1.5 of the account's 10 000: 15 000; every price near 100) acts on the step's LAST bar,
/// `SECOND`'s, so an order on either symbol fills at the next step's open on both stacks; `second` (no cap)
/// acts on [`SYMBOL`]'s bar. Once `second` holds 200: `first`'s REDUCE-ONLY sell of 200 would book 200 short
/// on its own flat row (refused); its OTO list reaches 1 001 with its child (refused whole, each leg hearing
/// it); a second OTO list whose child of 100 is priced ABOVE its first leg, at 160, reaches 101 at 160 (16 160,
/// refused: valued at the first leg's price it was 10 100); it buys 70; an OCO EXIT pair of 70 over that long
/// is a covered reduce, its legs alternatives (it rests); a buy of 120 on the SECOND symbol takes its book past
/// the cap with the first symbol's 70 (refused), one of 30 does not; it rests a limit buy of 10 at 50 and
/// MODIFIES it up to 200 (refused on both, heard `ModifyDenied` with the cap's own error, figures and all: both
/// judge the whole order at 200 beside the resting exits, decision 0300's amendment of 2026-12-21). ONE callback's
/// OCO entry pair beside a market buy is no row here: both judge the market buy first, then the pair, refused, each
/// engine's suite pinning it (`crates/vike-core/src/runtime/tests/safe_state/mount_leverage/resting.rs`'s
/// `an_oco_entry_pair_after_a_market_order_of_one_callback_is_refused`, `mount_leverage_law`'s twin).
fn two_symbol_orders() -> [Vec<(i64, Kind)>; 2] {
    let exits = (OrderPlacement::Limit { price: 200.0 }, OrderPlacement::Stop { trigger: 50.0 });
    let first = vec![
        (12, Kind::ReduceOnly("r", 200.0)),
        (15, Kind::Oto(("e", "c"), 1_000.0, 150.0)),
        (16, Kind::Oto(("p", "k"), 100.0, 160.0)),
        (20, Kind::Market(SYMBOL, "a", 1, 70.0)),
        (22, Kind::Oco(("x", "y"), -1, 70.0, exits, true)),
        (25, Kind::Market(SECOND, "b", 1, 120.0)),
        (26, Kind::Market(SECOND, "d", 1, 30.0)),
        (30, Kind::Rest("q", 10.0, 50.0)),
        (35, Kind::Modify(200.0)),
    ];
    let second = vec![(10, Kind::Market(SYMBOL, "s", 1, 200.0))];
    [first, second]
}

fn kinds(acts_on: &'static str, orders: Vec<(i64, Kind)>) -> (Kinds, Heard, Heard) {
    let (heard, denials) = (Heard::default(), Heard::default());
    let strategy = Kinds {
        acts_on,
        orders,
        rested: None,
        heard: Arc::clone(&heard),
        denials: Arc::clone(&denials),
    };
    (strategy, heard, denials)
}

/// **Two mounts over two symbols agree on every kind of order the leverage cap judges** (rule v3): a
/// reduce-only order on its stated size, an order list's OTO child (one priced above its first leg), an OCO
/// exit over the mount's long, an order on a second symbol and a modify up, here and on two mounts of the paper
/// core (two paper books behind one account). Each mount hears the same fills bit for bit and the same denials,
/// a refused modify's included, each order's with the same error, the simulator's refusals are the live ones and
/// live's modify refusal is its ring line. The refused modify's FIGURES agree too: both judge the whole order at
/// its new size beside the mount's resting exits (decision 0300's amendment of 2026-12-21). Four cases are not in
/// the row, each engine's own suite pinning them: a TIMED order (the paper core's drain stamps `now` from
/// the wall clock, so a release at a bar's time, 1970, is "not in the future" there), a modify topping up a
/// PARTLY filled order (the paper book fills an order whole), a market order on a NEVER-QUOTED leg (every
/// simulator slot has its bars, so its price) and several opening orders of ONE callback, which both sum in the
/// live drain's order (`mount_leverage_law`).
#[test]
fn two_mounts_over_two_symbols_agree_on_every_kind_the_cap_judges() {
    let bars = |symbol| vike_simulator::test_support::gen_bars(60, Some(symbol));
    let (first_bars, second_bars) = (bars(SYMBOL), bars(SECOND));
    let [first_orders, second_orders] = two_symbol_orders();

    // ---- backtest: one portfolio run over both symbols ----
    let (first, sim_first, sim_denials) = kinds(SECOND, first_orders.clone());
    let (second, sim_second, _) = kinds(SYMBOL, second_orders.clone());
    let params = StrategyEngineConfig {
        cash: 10_000.0,
        slippage: SLIPPAGE,
        maker_commission: Some(MAKER),
        taker_commission: Some(TAKER),
        ..StrategyEngineConfig::default()
    };
    let mounts = vec![
        StrategyEngineMount {
            strategy: Box::new(first),
            symbols: vec![SYMBOL.to_string(), SECOND.to_string()],
            budget: Some(capped()),
        },
        StrategyEngineMount {
            strategy: Box::new(second),
            symbols: vec![SYMBOL.to_string()],
            budget: None,
        },
    ];
    let series =
        vec![(SYMBOL.to_string(), first_bars.clone()), (SECOND.to_string(), second_bars.clone())];
    let mut engine = StrategyEngine::new_mounted(series, mounts, params);
    engine.run();
    let reports = engine.mount_reports();
    let refusal = vike_model::RefusalOrderDenialId::OverMountLeverage.template();
    let dropped: Vec<String> = engine.core.dropped.iter().map(|d| said(&d.reason)).collect();
    assert_eq!(dropped.iter().filter(|d| d.starts_with(refusal)).count(), 5, "{dropped:?}");
    let fills_of = |h: &Heard| h.lock().unwrap().iter().filter(|l| l.starts_with("fill")).count();
    let engine_fills = fills_of(&sim_first) + fills_of(&sim_second);
    assert_eq!(engine_fills, 3, "the row needs its three fills");
    let resting = engine.core.pending_of(SYMBOL).len();
    assert_eq!(resting, 3, "the OCO exit pair and the limit `q` rest");

    // ---- paper: two mounts of the live core over one account, one paper book a symbol ----
    let books =
        [SYMBOL, SECOND].map(|s| ExecutionClientPaper::new(VENUE, s, SLIPPAGE, MAKER, TAKER));
    let paper_fills: Vec<Arc<Mutex<Vec<Fill>>>> =
        books.iter().map(|b| Arc::clone(&b.fills)).collect();
    let mut client = vike_paper::ExecutionClientPaperMulti::new();
    for book in books {
        client.add_book(book);
    }
    let mut engine = Engine::new(
        Account::new(1.0, VENUE, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        client,
        VENUE,
        SYMBOL,
    );
    engine.set_extra_symbols(vec![SECOND.into()]);
    let (first, paper_first, paper_denials) = kinds(SECOND, first_orders);
    let (second, paper_second, _) = kinds(SYMBOL, second_orders);
    let mount = |id: &str, symbols: Vec<MountLeg>, strategy: Kinds| Mount {
        order_client_id_code: None,
        account: None,
        symbols,
        controller_id: Some(id.to_string()),
        underlying_symbol: None,
        venue: VENUE,
        symbol: SYMBOL.to_string(),
        interval: INTERVAL.to_string(),
        strategy: Box::new(strategy).into(),
    };
    let handle = spawn_core(
        engine,
        CoreConfig {
            seed_cash: 10_000.0,
            strategy: Some(mount("first", vec![MountLeg::same_venue(SECOND)], first)),
            extra_mounts: vec![mount("second", Vec::new(), second)],
            mount_budgets: [(vike_model::MountId::new("first"), capped())].into_iter().collect(),
            ..CoreConfig::default()
        },
    );
    let cell = handle.snapshot_cell();
    for (a, b) in first_bars.iter().zip(&second_bars) {
        for (symbol, bar) in [(SYMBOL, a), (SECOND, b)] {
            let update = BarUpdate {
                venue: VENUE,
                symbol: symbol.into(),
                interval: vike_marketdata::interval::BarInterval::from_word(INTERVAL)
                    .expect("a bar interval"),
                // live bars arrive symbol-less; the runtime stamps the series symbol
                bar: Bar { symbol: None, ..bar.clone() },
                sides: None,
                lane: vike_execution::SeriesLaneNo::NONE,
            };
            handle.bar_sender().close(update).expect("core alive during replay");
        }
    }
    let filled = || paper_fills.iter().map(|f| f.lock().unwrap().len()).sum::<usize>();
    let deadline = Instant::now() + Duration::from_secs(30);
    while filled() < engine_fills && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    handle.shutdown_and_join();
    let snap = cell.load_full();

    // ---- THE row: each mount heard the same, refused the same, and books the same ----
    let (sim, paper) = ([sim_first, sim_second], [paper_first, paper_second]);
    for (k, (s, p)) in sim.iter().zip(&paper).enumerate() {
        let (s, p) = (s.lock().unwrap().clone(), p.lock().unwrap().clone());
        let refused = paper_denials.lock().unwrap().clone();
        assert_eq!(s, p, "mount {k}: what it heard, here and on the paper core: {refused:?}");
    }
    // the first mount's ids in place order: r 1, e 2, c 3, p 4, k 5, a 6, x 7, y 8, b 9, d 10, q 11 (a refused
    // order and each list leg take one)
    let denied: Vec<String> =
        [1, 2, 3, 4, 5, 9].iter().map(|n| format!("denied Some({n})")).collect();
    let heard_denials: Vec<String> =
        sim[0].lock().unwrap().iter().filter(|l| l.starts_with("denied")).cloned().collect();
    assert_eq!(heard_denials, denied, "the cap's six refusals the strategy hears");
    // ...and the modify up of `q`, heard `ModifyDenied` on both
    assert!(
        sim[0].lock().unwrap().iter().any(|l| l == "modify denied Some(11)"),
        "the cap refused the modify"
    );
    let live_denials = paper_denials.lock().unwrap().clone();
    assert!(live_denials.len() == 7 && live_denials.iter().all(|d| d.starts_with(refusal)));
    // a list's legs too (`judge_group`), each heard with live's error, figures and all, as live's drain tells it
    let sim_denials = sim_denials.lock().unwrap().clone();
    assert_eq!(sim_denials[..6], live_denials[..6], "the errors heard, here and on the paper core");
    // ...and the modify with the cap's own error on both, figures and all: the whole order at 200 beside the
    // resting exits (decision 0300's amendment of 2026-12-21)
    assert!(sim_denials.len() == 7 && sim_denials[6].starts_with(refusal), "{sim_denials:?}");
    assert_eq!(
        sim_denials[6], live_denials[6],
        "both judge the whole order beside its resting exits"
    );
    let denials_own =
        format!("{:?}", vike_model::RefusalOrderDenial::OverMountLeverage.error_code());
    assert!(
        !live_denials[6].ends_with(&denials_own),
        "the modify carries the cap's code, not its denial's: {live_denials:?}"
    );
    // the paper core's note of the refused modify (`vike_core::runtime::NoteCoreStrategyDrive::ModifyRefused`),
    // carrying the cap's refusal
    let modify = vike_core::runtime::NoteCoreStrategyDriveId::ModifyRefused.word();
    let modify = vike_errors::ErrorId(vike_utility::fnv::fnv1a64(modify.as_bytes()));
    let by_the_cap = |code: &vike_errors::ErrorCode| match code.params().last() {
        Some(vike_errors::ParamValue::Error(nested)) => {
            vike_execution::testing::said(nested.get().as_ref(), "").starts_with(refusal)
        }
        _ => false,
    };
    let said = snap.recent_notes.iter().flat_map(|twins| twins.notes.iter()).any(|n| {
        matches!(&n.line, vike_execution::RecentLine::Runtime { says }
            if says.code().id == modify && by_the_cap(&says.code()))
    });
    assert!(said, "{:?}", snap.recent_events);
    for (report, id) in reports.iter().zip(["first", "second"]) {
        let view = snap
            .mounts
            .iter()
            .find(|m| m.mount_id == vike_model::MountId::new(id))
            .expect("the mount's row");
        let row = &report.rows[0].1;
        assert_eq!(row.size.to_bits(), view.position.to_bits(), "{id}: position");
    }
    assert!(snap.fault.is_none());
}

// ---- row: the pre-trade gate's refusal, figures and all ----

/// **The pre-trade gate's refusal is heard with the paper core's error, figures and all** (`Engine`'s
/// `publish_denial`): one mount under an account ceiling of 14 000 (every price near 100) buys 100, which fits;
/// its buy of 80 more would take the account to about 18 000 and is refused by the gate's `over-account-exposure`
/// lane, whose error carries the projection and the ceiling; its sell of 50 is a covered reduce, never judged.
/// Here and on the paper core the mount hears the same fills bit for bit and the same denial with the same error.
#[test]
fn the_gates_refusal_is_heard_with_the_paper_cores_error() {
    let bars = vike_simulator::test_support::gen_bars(40, None);
    let orders = vec![(10, "a", 1, 100.0), (20, "b", 1, 80.0), (30, "c", -1, 50.0)];
    let limits = RiskLimits { max_account_exposure: Some(14_000.0), ..RiskLimits::new() };

    // ---- backtest ----
    let (strategy, sim_heard, sim_denials) = scheduled(orders.clone());
    let params = StrategyEngineConfig {
        cash: 10_000.0,
        slippage: SLIPPAGE,
        maker_commission: Some(MAKER),
        taker_commission: Some(TAKER),
        risk_limits: Some(limits.clone()),
        ..StrategyEngineConfig::default()
    };
    let mut engine =
        StrategyEngine::new(vec![(SYMBOL.to_string(), bars.clone())], strategy, params);
    engine.run();
    let engine_fills = sim_heard.lock().unwrap().iter().filter(|l| l.starts_with("fill")).count();
    assert_eq!(engine_fills, 2, "the buy of 100 and the sell of 50 fill");

    // ---- paper: the live core over the same limits ----
    let client = ExecutionClientPaper::new(VENUE, SYMBOL, SLIPPAGE, MAKER, TAKER);
    let paper_fills: Arc<Mutex<Vec<Fill>>> = Arc::clone(&client.fills);
    let engine = Engine::new(
        Account::new(1.0, VENUE, None, BalanceMode::Delta),
        RiskGate::new(limits),
        client,
        VENUE,
        SYMBOL,
    );
    let (strategy, paper_heard, paper_denials) = scheduled(orders);
    let handle = spawn_core(
        engine,
        CoreConfig {
            seed_cash: 10_000.0,
            strategy: Some(Mount {
                order_client_id_code: None,
                account: None,
                symbols: Vec::new(),
                controller_id: None,
                underlying_symbol: None,
                venue: VENUE,
                symbol: SYMBOL.to_string(),
                interval: INTERVAL.to_string(),
                strategy: Box::new(strategy).into(),
            }),
            ..CoreConfig::default()
        },
    );
    let cell = handle.snapshot_cell();
    replay_bars(
        &handle.bar_sender(),
        VENUE,
        SYMBOL,
        vike_marketdata::interval::BarInterval::from_word(INTERVAL).expect("a bar interval"),
        &bars,
    );
    let deadline = Instant::now() + Duration::from_secs(30);
    while paper_fills.lock().unwrap().len() < engine_fills && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    handle.shutdown_and_join();
    let snap = cell.load_full();

    // ---- THE row: the mount heard the same, its denial with the same error ----
    let sim_heard = sim_heard.lock().unwrap().clone();
    let paper_heard = paper_heard.lock().unwrap().clone();
    assert_eq!(sim_heard, paper_heard, "what the mount heard, here and on the paper core");
    assert!(sim_heard.iter().any(|l| l == "denied Some(2)"), "the gate refused `b`: {sim_heard:?}");
    let lane = vike_model::RefusalOrderDenialId::OverAccountExposure.template();
    let live_denials = paper_denials.lock().unwrap().clone();
    assert!(live_denials.len() == 1 && live_denials[0].starts_with(lane), "{live_denials:?}");
    let sim_denials = sim_denials.lock().unwrap().clone();
    assert_eq!(sim_denials, live_denials, "the error, figures and all, here and on the paper core");
    let denials_own =
        format!("{:?}", vike_model::RefusalOrderDenial::OverAccountExposure.error_code());
    assert!(
        !live_denials[0].ends_with(&denials_own),
        "the denial carries the gate's code, not its denial's: {live_denials:?}"
    );
    assert!(snap.fault.is_none());
}

// ---- rows: the BOOK OPTIONS on a book and trade tape (owner 2026-12-15, item 7) ----
//
// The simulator's tick replay (`StrategyEngine::run_ticks`, `fill_model = "l2book"` and a `queue_model`) against the
// live core whose paper book has the matching option on (`ExecutionClientPaper::with_book_walk`,
// `ExecutionClientPaper::with_queue_model`): the core hands each L2 book to the book before the strategy hears it
// (`ExecutionClient::on_l2_book`) and each print judges the book's resting orders, as the replay's do. One strategy on
// both, placing on the n-th book; each tick fires at most one order, so no row arbitrates two (that resolution is
// the bar rows').

/// One L2 event of the tape on a 0.01 grid: `bids` and `asks` as `(price, size)`, a size 0 removing a level of a delta.
fn l2(
    kind: vike_marketdata::L2BookUpdateKind,
    ts: i64,
    seq: u64,
    bids: &[(f64, f64)],
    asks: &[(f64, f64)],
) -> vike_simulator::TickEvent {
    let levels = |side: &[(f64, f64)]| {
        side.iter().map(|&(p, q)| vike_marketdata::L2BookLevel::new(p, q)).collect::<Vec<_>>()
    };
    vike_simulator::TickEvent::Book(Box::new(vike_marketdata::L2BookUpdate {
        timestamp: ts,
        local_timestamp: 0,
        sequence: seq,
        kind,
        tick_size: 0.01,
        bids: levels(bids),
        asks: levels(asks),
        symbol: SYMBOL.into(),
    }))
}

fn snapshot(ts: i64, bids: &[(f64, f64)], asks: &[(f64, f64)]) -> vike_simulator::TickEvent {
    l2(vike_marketdata::L2BookUpdateKind::Snapshot, ts, 1, bids, asks)
}

fn delta(ts: i64, seq: u64, bids: &[(f64, f64)], asks: &[(f64, f64)]) -> vike_simulator::TickEvent {
    l2(vike_marketdata::L2BookUpdateKind::Delta, ts, seq, bids, asks)
}

fn print(ts: i64, price: f64, size: f64) -> vike_simulator::TickEvent {
    vike_simulator::test_support::trade(SYMBOL, ts, price, size)
}

/// The tick rows' strategy, written ONCE against the order seam: on the n-th book (`at`) it places that row's order
/// (`limit` its price, `None` a market order). Its fills are the backtest's (the paper core's are its book's capture).
#[derive(Clone)]
struct OnBook {
    orders: Vec<(usize, i32, f64, Option<f64>)>,
    books: usize,
    fills: Vec<Fill>,
}

impl OnBook {
    fn new(orders: Vec<(usize, i32, f64, Option<f64>)>) -> Self {
        OnBook { orders, books: 0, fills: Vec::new() }
    }
}

impl<B: OrderBroker> Strategy<B> for OnBook {
    fn on_l2_book(&mut self, broker: &mut B, _book: &vike_marketdata::L2Book) {
        let n = self.books;
        self.books += 1;
        for &(at, side, qty, limit) in &self.orders {
            if at == n {
                let placement = match limit {
                    Some(price) => OrderPlacement::Limit { price },
                    None => OrderPlacement::Market,
                };
                broker.place(SymbolId::OWN, "", side, qty, placement, false);
            }
        }
    }

    fn on_fill(&mut self, _broker: &mut B, fill: &Fill) {
        self.fills.push(fill.clone());
    }
}

/// The simulator's fills on `tape` under `fill_model` and `queue` (`(model, seed depth)`).
fn engine_tick_fills(
    tape: &[vike_simulator::TickEvent],
    strategy: OnBook,
    fill_model: vike_simulator::FillModelKind,
    queue: Option<(vike_fills::queue_model::QueueModelKind, f64)>,
) -> Vec<Fill> {
    let params = StrategyEngineConfig {
        cash: 10_000.0,
        slippage: SLIPPAGE,
        maker_commission: Some(MAKER),
        taker_commission: Some(TAKER),
        fill_model,
        queue_model: queue.map(|(kind, _)| kind),
        queue_seed_depth: queue.map_or(0.0, |(_, seed)| seed),
        ..StrategyEngineConfig::default()
    };
    let mut engine = StrategyEngine::new(vec![(SYMBOL.to_string(), Vec::new())], strategy, params);
    engine.run_ticks(&[(SYMBOL.to_string(), tape.to_vec())]);
    engine.strategy.fills.clone()
}

/// The paper core's fills on `tape`, sent through the core's tick lane as a venue's feed sends it: each book whole,
/// as the fold made it (the replay's own integrity rule, `vike_marketdata::apply_book_event`), each print and quote
/// as it came. Waits for `expect_fills` (or the deadline).
fn paper_tick_fills(
    client: ExecutionClientPaper,
    tape: &[vike_simulator::TickEvent],
    strategy: OnBook,
    expect_fills: usize,
) -> Vec<Fill> {
    let paper_fills: Arc<Mutex<Vec<Fill>>> = Arc::clone(&client.fills);
    let mut engine = Engine::new(
        Account::new(1.0, VENUE, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        client,
        VENUE,
        SYMBOL,
    );
    engine.set_tier(vike_model::AccountTier::Paper);
    let handle = spawn_core(
        engine,
        CoreConfig {
            seed_cash: 10_000.0,
            strategy: Some(Mount {
                order_client_id_code: None,
                account: None,
                symbols: Vec::new(),
                controller_id: None,
                underlying_symbol: None,
                venue: VENUE,
                symbol: SYMBOL.to_string(),
                interval: INTERVAL.to_string(),
                strategy: Box::new(strategy).into(),
            }),
            ..CoreConfig::default()
        },
    );
    let ticks = handle.tick_sender();
    let symbol = vike_marketdata::Symbol::new(SYMBOL);
    let lane = vike_execution::TickLaneNo::NONE;
    let mut book: Option<Arc<vike_marketdata::L2Book>> = None;
    for event in tape {
        match event {
            vike_simulator::TickEvent::Book(update) => {
                vike_marketdata::apply_book_event(
                    &mut book,
                    update,
                    update.tick_size,
                    Arc::make_mut,
                );
                let whole = Arc::clone(book.as_ref().expect("the tape's chain is whole"));
                let update = vike_execution::BookUpdate { venue: VENUE, symbol, book: whole, lane };
                ticks.book(update).expect("the core runs");
            }
            vike_simulator::TickEvent::Trade(trade) => {
                let update = vike_execution::TradeUpdate {
                    venue: VENUE,
                    symbol,
                    trade: trade.clone(),
                    lane,
                };
                ticks.trade(update).expect("the core runs");
            }
            vike_simulator::TickEvent::Quote(quote) => {
                let update = vike_execution::QuoteUpdate {
                    venue: VENUE,
                    symbol,
                    quote: quote.clone(),
                    lane,
                };
                ticks.quote(update).expect("the core runs");
            }
            other => panic!("a book, trade and quote tape: {other:?}"),
        }
    }
    let deadline = Instant::now() + Duration::from_secs(30);
    while paper_fills.lock().unwrap().len() < expect_fills && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    handle.shutdown_and_join();
    paper_fills.lock().unwrap().clone()
}

/// The walk row's tape: a market buy that takes two levels, a resting limit sell the shown depth cannot cover until a
/// book shows enough, and a market sell that takes two levels again.
fn walk_tape() -> Vec<vike_simulator::TickEvent> {
    vec![
        snapshot(1_000, &[(99.0, 5.0), (98.5, 5.0)], &[(100.0, 1.0), (100.5, 2.0), (101.0, 5.0)]),
        print(1_001, 100.0, 0.5),
        delta(1_002, 2, &[(99.0, 6.0)], &[]), // book 1: the market buy of 2
        print(1_003, 100.0, 1.0),             // 1 at 100.00 and 1 at 100.50
        delta(1_004, 3, &[(98.5, 4.0)], &[]), // book 2: the limit sell of 2 at 100.50
        print(1_005, 99.5, 1.0),              // no bid at 100.50: it rests
        delta(1_006, 4, &[(100.5, 1.0)], &[(100.0, 0.0), (100.5, 0.0)]),
        print(1_007, 100.5, 1.0), // one bid at 100.50 cannot cover 2: it rests
        delta(1_008, 5, &[(100.5, 3.0)], &[]),
        print(1_009, 100.5, 1.0), // three can: 2 at 100.50, a maker
        delta(1_010, 6, &[(100.5, 0.5)], &[]), // book 5: the market sell of 1
        print(1_011, 100.5, 0.5), // 0.5 at 100.50 and 0.5 at 99.00
    ]
}

/// **`fill_model = "l2book"` fills the same on the paper core and in the engine**: each order priced by consuming the
/// book the core handed for its own size, a limit capped at its price and resting while the shown depth cannot cover
/// it, bit for bit.
#[test]
fn the_book_walk_fills_the_same_on_paper_and_in_the_engine() {
    let tape = walk_tape();
    let strategy =
        OnBook::new(vec![(1, 1, 2.0, None), (2, -1, 2.0, Some(100.5)), (5, -1, 1.0, None)]);
    let walk = vike_simulator::FillModelKind::L2Book;
    let engine_fills = engine_tick_fills(&tape, strategy.clone(), walk, None);
    assert_eq!(engine_fills.len(), 3, "the row needs its three fills: {engine_fills:?}");
    let walked = vike_fills::broker_sim::adverse_fill_price(100.25, 1, SLIPPAGE);
    assert_eq!(engine_fills[0].price.to_bits(), walked.to_bits(), "two levels walked");
    let client = ExecutionClientPaper::new(VENUE, SYMBOL, SLIPPAGE, MAKER, TAKER).with_book_walk();
    let paper = paper_tick_fills(client, &tape, strategy, engine_fills.len());
    assert_fills_identical(&paper, &engine_fills);
}

/// **A queue model fills the same on the paper core and in the engine** (`queue_model = "risk_averse"`, the tick
/// tier's price law): a resting limit seeded behind the book's size at its level, the front cut by a cancellation the
/// next book shows, only a print's excess past the front filled (a PARTIAL fill, the rest resting on), a print through
/// the level filling the rest whole, then the same on the ask, bit for bit.
#[test]
fn the_risk_averse_queue_fills_the_same_on_paper_and_in_the_engine() {
    let tape = vec![
        snapshot(1_000, &[(99.0, 5.0), (98.0, 5.0)], &[(101.0, 5.0)]),
        print(1_001, 100.0, 0.1),
        delta(1_002, 2, &[(99.0, 6.0)], &[]), // book 1: the limit buy of 4 at 99, six ahead
        print(1_003, 99.0, 2.0),              // four ahead, nothing fills
        delta(1_004, 3, &[(99.0, 3.0)], &[]), // a cancellation: three ahead
        print(1_005, 99.0, 5.0),              // 2 fill, 2 rest
        print(1_006, 98.9, 0.5),              // through the level: the rest fills
        delta(1_007, 4, &[(98.0, 4.0)], &[]), // book 3: the limit sell of 4 at 101, five ahead
        print(1_008, 101.0, 7.0),             // 2 fill, 2 rest
        print(1_009, 101.0, 3.0),             // the rest fills
    ];
    let strategy = OnBook::new(vec![(1, 1, 4.0, Some(99.0)), (3, -1, 4.0, Some(101.0))]);
    let queue = (vike_fills::queue_model::QueueModelKind::RiskAverse, 0.0);
    let tick = vike_simulator::FillModelKind::Tick;
    let engine_fills = engine_tick_fills(&tape, strategy.clone(), tick, Some(queue));
    let sizes: Vec<f64> = engine_fills.iter().map(|f| f.size).collect();
    assert_eq!(sizes, [2.0, 2.0, 2.0, 2.0], "two partial fills and two rests: {engine_fills:?}");
    let client = ExecutionClientPaper::new(VENUE, SYMBOL, SLIPPAGE, MAKER, TAKER)
        .with_queue_model(queue.0, queue.1);
    let paper = paper_tick_fills(client, &tape, strategy, engine_fills.len());
    assert_fills_identical(&paper, &engine_fills);
}

/// **Both options together fill the same on the paper core and in the engine** (`fill_model = "l2book"` with
/// `queue_model = "prob_power:2"`): a limit the book's depth cannot cover rests, then fills only a print's excess past
/// its (empty) front; then a limit sell joins the back of a level, size joins behind it, and a decrease the next book
/// shows is split front and back by the probabilistic weight, which decides the partial fill after it, bit for bit.
#[test]
fn the_probabilistic_queue_on_the_book_walk_fills_the_same_on_paper_and_in_the_engine() {
    let tape = vec![
        snapshot(1_000, &[(99.0, 4.0)], &[(100.0, 2.0), (100.5, 8.0)]),
        print(1_001, 99.5, 0.1),
        delta(1_002, 2, &[(98.5, 1.0)], &[]), // book 1: the limit buy of 3 at 100, no bid there
        print(1_003, 100.0, 1.0),             // 2 asks at 100 cannot cover 3: it rests
        delta(1_004, 3, &[], &[(100.0, 5.0)]),
        print(1_005, 100.0, 1.0), // the walk covers it; the print's 1 fills
        print(1_006, 100.0, 5.0), // the rest fills
        // book 3: the limit sell of 3 at 100.50; the bids shown there are its walk
        delta(1_007, 4, &[(100.5, 10.0)], &[(100.0, 0.0)]),
        print(1_008, 100.5, 2.0), // seeded eight ahead, six after the print
        delta(1_009, 5, &[], &[(100.5, 14.0)]), // six join behind it
        delta(1_010, 6, &[], &[(100.5, 10.0)]), // four gone, split front and back by the weight
        print(1_011, 100.5, 6.0), // its excess past the front fills
        print(1_012, 100.5, 3.0), // the rest fills
    ];
    let strategy = OnBook::new(vec![(1, 1, 3.0, Some(100.0)), (3, -1, 3.0, Some(100.5))]);
    let queue = (vike_fills::queue_model::QueueModelKind::ProbPower(2.0), 1.0);
    let walk = vike_simulator::FillModelKind::L2Book;
    let engine_fills = engine_tick_fills(&tape, strategy.clone(), walk, Some(queue));
    assert_eq!(engine_fills.len(), 4, "two partial fills and two rests: {engine_fills:?}");
    let split = engine_fills[2].size;
    assert!(split > 1.0 && split < 2.0, "the weighted front leaves a fractional excess: {split}");
    let client = ExecutionClientPaper::new(VENUE, SYMBOL, SLIPPAGE, MAKER, TAKER)
        .with_book_walk()
        .with_queue_model(queue.0, queue.1);
    let paper = paper_tick_fills(client, &tape, strategy, engine_fills.len());
    assert_fills_identical(&paper, &engine_fills);
}

/// **With no book option the paper core is as it was on the same tape**: it hands no book to the book and a print
/// judges no order, so nothing fills on the walk row's tape; the market buy fills only at the first QUOTE after it, at
/// its ask, the quote clock's law.
#[test]
fn with_no_book_option_the_paper_core_fills_nothing_on_a_book_and_trade_tape() {
    let mut tape = walk_tape();
    tape.truncate(4); // the market buy is placed on book 1 and meets one print
    tape.push(vike_simulator::test_support::quote(SYMBOL, 1_100, 99.0, 100.75, 1.0, 1.0));
    let strategy = OnBook::new(vec![(1, 1, 2.0, None)]);
    let client = ExecutionClientPaper::new(VENUE, SYMBOL, SLIPPAGE, MAKER, TAKER);
    let paper = paper_tick_fills(client, &tape, strategy, 1);
    assert_eq!(paper.len(), 1, "{paper:?}");
    assert_eq!(paper[0].timestamp, 1_100, "at the quote, not at the print before it");
    let at_ask = vike_fills::broker_sim::adverse_fill_price(100.75, 1, SLIPPAGE);
    assert_eq!(paper[0].price.to_bits(), at_ask.to_bits(), "the quote's ask, not the book's walk");
}

// ---- rows: the opt-in exchange models on paper (order latency, stale price, maker law) ----
#[path = "r7_gate/exchange_models.rs"]
mod exchange_models;
