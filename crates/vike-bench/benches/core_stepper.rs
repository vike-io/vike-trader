//! **The history stepper against the simulator, one ordinary strategy**: the shipped
//! `strategies/trend/backtest_single_ema_cross.rs` (EMA 10/20 cross: long 1 on the cross up, short 1 on the cross
//! down, each reversing the other; no costs; 100 000 cash) through the same `vike_tactics::RuleRun`
//! (`bound_exits = true`, its `[run]` header), on one symbol of deterministic 1h bars made in memory (an LCG and a
//! price that returns to 30 000). No bar is written to disk.
//!
//! - `sim`: the simulator, `StrategyEngine::new` + `run` (the harness's bar arm, `StrategyEngineConfig { cash }`). This
//!   crate names it with no features, so its `test-support` equity rebuild stays off, as in a shipped backtest.
//! - `core`: `vike_core::history::CoreStepper` over `ExecutionClientPaper` (no costs) and the r7 engine
//!   (`Account(Delta)`, `RiskGate`, a mount on `1h`); the bars filed once (`series`, read in place) and folded by the
//!   history run (`run`: per close `at(close)`, the moment, `boundary()`, then any deadline before the next close, all
//!   in one call). `drift` and a many-symbol `core` step bar by bar through `moment(&[series])` instead.
//! - `core-msg`: `core` with each bar moved into an `Ingest::BarClose` and `send`, as a live bar reaches the core:
//!   the message carries the series' typed key (`vike_model::SeriesKey`), typed once before the run as a feed's
//!   sink types it where the names enter, and the series' number on the core's bar lane (`BarUpdate::lane`, asked
//!   once of `CoreStepper::series_no`, as a live sink asks its `BarSender::series_no`).
//! - `cmp`: the simulator, `core-msg`, the bar-by-bar `moment` door and `core`'s run, ASSERTING that the fills (time,
//!   side, size, price, commission, maker, order id) and the closed trades (every
//!   field) are bit-identical. The final equities are printed, not compared: two formulas over the same fills
//!   (the simulator's `cash + Σ size·price`, the account's `seed + balance + realized + unrealized`) round
//!   differently.
//! - `gen`: the bars alone, the baseline an instruction count subtracts.
//! - `core <bars> <symbols>` (and `core-msg`; EXPERIMENT): with `symbols > 1` the engine also holds a long 1 on
//!   `symbols - 1` extra symbols (seeded into the book, never traded), each closing a scaled copy of every bar (by
//!   message) before the mounted symbol does, so every equity read values `symbols` positions. No `sim` twin.
//! - `drift <bars> [symbols]` (EXPERIMENT): `core`, and after every step the decision-path equity
//!   (`Engine::resolved_equity`) against the publish path's full compensated fold (`Engine::resolve_equity`):
//!   the steps that differ, the largest difference (absolute and in ULPs) and the last.
//! - `folio-sim`, `folio-core`, `folio-cmp`, `folio-gen` `<bars> <symbols>` (EXPERIMENT, the PORTFOLIO run on
//!   both engines): `symbols` series of `bars` (the mounted one's as above, each other on its own LCG seed), one
//!   mount a symbol, each the same strategy on its own symbol, over one account of `symbols` × 100 000. `folio-sim`
//!   is the simulator's portfolio run (`StrategyEngine::new_mounted`); `folio-core` the stepper with every mount in
//!   `CoreConfig` (`strategy` + `extra_mounts`) over one `ExecutionClientPaperMulti` (a paper book a symbol), each
//!   series filed in place and the history run (`run`) folding every close as one moment of each symbol's bar, then
//!   one `boundary()`.
//!   `folio-cmp` asserts each mount's fills and closed trades bit-identical; `folio-gen` is their bars alone. The
//!   line's `ns_per_bar` is per STEP (one close of every symbol), its counts and hash over every mount in order.
//! - `folio-sized-sim`, `folio-sized-core`, `folio-sized-cmp` `<bars> <symbols>` (EXPERIMENT): the portfolio run
//!   with an EQUITY-SIZED strategy on every mount (`Sized`: the same EMA 10/20 direction, at `1 / symbols` of
//!   nine tenths of the account's equity at the decision, in whole lots of [`LOT`]), so each decision reads what
//!   every OTHER symbol's fills and close did to the account at that instant: the order a moment folds in.
//!
//! Every line also states `equity_run`, the decision-path equity of the engine at the end (`core`), the same
//! figure as `equity` for `sim`.
//!
//! **Idle** (`--idle` on the command line, anywhere; every mode but `cmp` and `folio-cmp`, which assert real trading):
//! `Probe`'s `on_bar` returns at once, so no order is ever placed and a run measures what the engine itself costs per
//! bar, the strategy and the order path left out. A core-speed change states it beside the full run
//! (`crates/vike-core/CLAUDE.md`'s "Verifying a change here").
//!
//! A mode prints one line: `ns_per_bar` (the engine's wall time, construction to drop, bars excluded), the counts,
//! a hash of the fills' and trades' bits (every run must print `cmp`'s), the final equity and the peak RSS
//! (`VmHWM`, Linux). Each wrapper hook is the strategy's (`Probe`, the same on both engines).
//!
//! # Run
//!
//! ```sh
//! cargo bench -p vike-bench --bench core_stepper                    # cmp on 10 000 bars, the default
//! cargo bench -p vike-bench --bench core_stepper -- core 1000000    # one mode, one size
//! ```
//!
//! **Instructions per bar**: `perf stat -x, -e instructions:u -- <bin> <mode> <bars>`, minus the same count for
//! `gen`, over the bars. `crates/vike-bench/benches/core_stepper.sh` runs that 3 times per engine and size, one
//! process at a time, on one CPU (`stat`), and the step breakdown (`prof`); on a the latency box lane:
//!
//! ```sh
//! LANE=<lane> just the latency box <branch> bash crates/vike-bench/benches/core_stepper.sh stat 100000 1000000
//! LANE=<lane> just the latency box <branch> bash crates/vike-bench/benches/core_stepper.sh prof 1000000
//! LANE=<lane> just the latency box <branch> bash crates/vike-bench/benches/core_stepper.sh folio 1000000:1 100000:10 10000:100
//! LANE=<lane> just the latency box <branch> bash crates/vike-bench/benches/core_stepper.sh folio-prof 10000 100
//! ```
//!
//! `folio` states instructions per step and per symbol-bar, net of `folio-gen`; `folio-prof` samples each engine
//! every `PERIOD` instructions for each step's share of the engine's own, scaled to one `perf stat` run's net
//! instructions per step, the two engines side by side.
//!
//! **The step breakdown** (`prof`): a build with `-C force-frame-pointers=yes` in its own target directory,
//! `perf record -F 4999 -g` of each engine, and `perf script -F ip,sym | c++filt` (the symbols are v0-mangled: perf
//! leaves them, binutils demangles them) classified by
//! `crates/vike-bench/benches/core_stepper_steps.awk`: each sample goes to the step of the frame NEAREST THE LEAF
//! that names one (generic arguments stripped first, so a `CoreThread<ExecutionClientPaper>` is not the paper book),
//! as share and ns/bar of the engine's own samples (bar generation excluded). The steps are those of the
//! measurement the program started from: 1 bar intake, 2 fills in the book, 3 order lifecycle, 4 account and
//! equity, 5 the strategy's own code, 5c the `LiveBroker` built per step, 5d fill and event delivery, 6 boundary
//! and timers, 7 ring and publish, 8 the rest.

#[path = "../../../strategies/trend/backtest_single_ema_cross.rs"]
mod ema_cross;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use vike_model::Venue;

use vike_bench::mount_of;
use vike_core::CoreConfig;
use vike_core::history::{CoreStepper, SeriesId};
use vike_execution::{
    Account, BalanceMode, BarUpdate, Engine, Ingest, PositionEntry, SeriesLaneNo,
};
use vike_marketdata::Bar;
use vike_marketdata::interval::BarInterval;
use vike_model::events::PositionSide;
use vike_model::params::Params;
use vike_model::{
    CommissionSchedule, Fill, OrderBroker, OrderEvent, OrderPlacement, ProfileEngineSlippage,
    RiskLimits, Strategy, SymbolId, TradeClosedRow,
};
use vike_model::{InstrumentKey, SeriesKey};
use vike_paper::{ExecutionClientPaper, ExecutionClientPaperMulti};
use vike_risk::RiskGate;
use vike_simulator::{StrategyEngine, StrategyEngineConfig, StrategyEngineMount};
use vike_tactics::{Rule, RuleRun};

const VENUE: Venue = Venue::Sim;
const SYMBOL: &str = "BTCUSDT";
const INTERVAL: &str = "1h";
const HOUR: i64 = 3_600_000;
/// 2020-01-01T00:00Z, the first bar's open.
const START: i64 = 1_577_836_800_000;
const CASH: f64 = 100_000.0;
const DEFAULT_BARS: usize = 10_000;
/// The mounted symbol's LCG seed; a portfolio's other symbols mix their index into it.
const SEED: u64 = 0x2545_f491_4f6c_dd1d;

/// What the strategy heard, on either engine.
#[derive(Default)]
struct Heard {
    fills: Vec<Fill>,
    trades: Vec<TradeClosedRow>,
    order_events: usize,
    terminal: usize,
}

/// The strategy file's `RuleRun` with every hook `RuleRun` implements forwarded, and what it heard recorded.
struct Probe {
    run: RuleRun<Box<dyn Rule + Send>>,
    heard: Arc<Mutex<Heard>>,
    /// [`IDLE`] (the module doc's "Idle"): `on_bar` returns at once, so no order is placed and a run measures what the
    /// engine costs per bar alone.
    idle: bool,
}

/// `--idle` on the command line (the module doc's "Idle"), stored by `main` before any engine is built: a flag, not
/// the environment, as no setting lives there (decision 0111).
static IDLE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

impl Probe {
    fn new(heard: &Arc<Mutex<Heard>>, symbol: &str) -> Self {
        let run = RuleRun::new(
            ema_cross::events(&Params::default()),
            vike_marketdata::Symbol::new(symbol),
        )
        .trade_size(vike_model::order_units(1.0))
        .bound_exits(true);
        let idle = IDLE.load(std::sync::atomic::Ordering::Relaxed);
        Probe { run, heard: Arc::clone(heard), idle }
    }
}

impl<B: OrderBroker> Strategy<B> for Probe {
    fn inputs(&self) -> Vec<String> {
        Strategy::<B>::inputs(&self.run)
    }
    fn symbols(&self) -> Vec<String> {
        Strategy::<B>::symbols(&self.run)
    }
    fn commission_stated(&self) -> Option<CommissionSchedule> {
        Strategy::<B>::commission_stated(&self.run)
    }
    fn stated_slippage(&self) -> Option<ProfileEngineSlippage> {
        Strategy::<B>::stated_slippage(&self.run)
    }
    fn on_bar(&mut self, broker: &mut B, bar: &Bar) {
        if self.idle {
            return;
        }
        self.run.on_bar(broker, bar);
    }
    fn on_fill(&mut self, broker: &mut B, fill: &Fill) {
        self.run.on_fill(broker, fill);
        let mut heard = self.heard.lock().expect("probe lock");
        heard.fills.push(fill.clone());
        let booked = heard.trades.len();
        if let Some(rows) = broker.closed_trades() {
            heard.trades.extend_from_slice(&rows[booked..]);
        }
    }
    fn on_order_event(&mut self, broker: &mut B, event: &OrderEvent) {
        self.run.on_order_event(broker, event);
        let mut heard = self.heard.lock().expect("probe lock");
        heard.order_events += 1;
        heard.terminal += usize::from(event.kind.is_terminal());
    }
}

/// The lot an equity-sized order is a whole number of: a size from equity is a count of these, so an equity that
/// differs between the engines only in its last bits (their formulas round differently) buys the same size.
const LOT: f64 = 0.001;

/// An EQUITY-SIZED strategy (`folio-sized-*`): long or short by the EMA 10/20 cross of its own symbol's closes, and at
/// each cross a target of `weight` × the account's equity at the decision, in whole [`LOT`]s, the difference to the
/// position sent as one market order. Every hook records what it heard, as [`Probe`] does.
struct Sized {
    symbol: String,
    /// `symbol`'s id, asked of the broker's door once, at the first order.
    id: Option<SymbolId>,
    weight: f64,
    fast: f64,
    slow: f64,
    seen: usize,
    side: i32,
    heard: Arc<Mutex<Heard>>,
}

impl Sized {
    fn new(heard: &Arc<Mutex<Heard>>, symbol: &str, symbols: usize) -> Self {
        let weight = 0.9 / symbols as f64;
        let heard = Arc::clone(heard);
        let symbol = symbol.to_string();
        Sized { symbol, id: None, weight, fast: 0.0, slow: 0.0, seen: 0, side: 0, heard }
    }
}

impl<B: OrderBroker> Strategy<B> for Sized {
    fn on_bar(&mut self, broker: &mut B, bar: &Bar) {
        let (a_fast, a_slow) = (2.0 / 11.0, 2.0 / 21.0);
        if self.seen == 0 {
            (self.fast, self.slow) = (bar.close, bar.close);
        } else {
            self.fast += a_fast * (bar.close - self.fast);
            self.slow += a_slow * (bar.close - self.slow);
        }
        self.seen += 1;
        let side = if self.fast > self.slow { 1 } else { -1 };
        if self.seen < 20 || side == self.side {
            return;
        }
        self.side = side;
        let lots = (broker.equity() * self.weight / bar.close / LOT).floor();
        let symbol = match self.id {
            Some(id) => id,
            None => *self.id.insert(broker.symbol(&self.symbol).expect("its own symbol")),
        };
        let held = (broker.position(symbol) / LOT).round();
        let delta = f64::from(side) * lots - held;
        if delta != 0.0 {
            let qty = delta.abs() * LOT;
            broker.place(symbol, "", delta.signum() as i32, qty, OrderPlacement::Market, false);
        }
    }
    fn on_fill(&mut self, broker: &mut B, fill: &Fill) {
        let mut heard = self.heard.lock().expect("sized lock");
        heard.fills.push(fill.clone());
        let booked = heard.trades.len();
        if let Some(rows) = broker.closed_trades() {
            heard.trades.extend_from_slice(&rows[booked..]);
        }
    }
    fn on_order_event(&mut self, _broker: &mut B, event: &OrderEvent) {
        let mut heard = self.heard.lock().expect("sized lock");
        heard.order_events += 1;
        heard.terminal += usize::from(event.kind.is_terminal());
    }
}

/// A portfolio mount's strategy: [`Sized`] when `sized`, else [`Probe`], on `symbol` of `symbols`.
fn folio_strategy<B: OrderBroker + 'static>(
    sized: bool,
    heard: &Arc<Mutex<Heard>>,
    symbol: &str,
    symbols: usize,
) -> Box<dyn Strategy<B> + Send> {
    if sized {
        Box::new(Sized::new(heard, symbol, symbols))
    } else {
        Box::new(Probe::new(heard, symbol))
    }
}

/// `n` 1h bars: a price pulled back to 30 000 with relative LCG noise (no transcendental, so every platform makes the
/// same bits), a wick each side and a volume.
#[inline(never)]
fn bars(n: usize, seed: u64) -> Vec<Bar> {
    let mut state: u64 = seed;
    let mut noise = move || {
        state =
            state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (state >> 11) as f64 / (1u64 << 53) as f64 - 0.5
    };
    let anchor = 30_000.0;
    let mut price: f64 = anchor;
    (0..n)
        .map(|i| {
            let open = price;
            price += 0.02 * (anchor - price) + 0.02 * price * noise();
            let close = price;
            let wick = 1.0 + 0.004 * (noise() + 0.5);
            Bar {
                timestamp: START + i as i64 * HOUR,
                open,
                high: open.max(close) * wick,
                low: open.min(close) / wick,
                close,
                volume: 10.0 + 10.0 * (noise() + 0.5),
                symbol: None,
            }
        })
        .collect()
}

/// The simulator over `bars`: (final equity, wall time from construction to drop).
#[inline(never)]
fn run_sim(bars: Vec<Bar>, heard: &Arc<Mutex<Heard>>) -> (f64, Duration) {
    let config = StrategyEngineConfig { cash: CASH, ..StrategyEngineConfig::default() };
    let t0 = Instant::now();
    let mut engine =
        StrategyEngine::new(vec![(SYMBOL.to_string(), bars)], Probe::new(heard, SYMBOL), config);
    let equity = engine.run().final_equity;
    drop(engine);
    (equity, t0.elapsed())
}

/// A portfolio's `symbols` series of `n` bars: [`SYMBOL`]'s on [`SEED`], then [`extra_symbols`]' names, each on
/// its own seed, so every symbol crosses at its own bars. Untagged: each engine stamps its series' symbol.
fn folio_bars(n: usize, symbols: usize) -> Vec<(String, Vec<Bar>)> {
    std::iter::once(SYMBOL.to_string())
        .chain(extra_symbols(symbols).into_iter().map(|(name, _)| name))
        .enumerate()
        .map(|(k, name)| (name, bars(n, SEED ^ (k as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15))))
        .collect()
}

/// The simulator's portfolio run over `series` (one mount a symbol, `heard` in the same order, [`Sized`] when
/// `sized`): (final equity, wall time from construction to drop).
#[inline(never)]
fn run_sim_folio(
    series: Vec<(String, Vec<Bar>)>,
    heard: &[Arc<Mutex<Heard>>],
    sized: bool,
) -> (f64, Duration) {
    let config = StrategyEngineConfig {
        cash: CASH * series.len() as f64,
        ..StrategyEngineConfig::default()
    };
    let t0 = Instant::now();
    let n = series.len();
    let mounts = series
        .iter()
        .zip(heard)
        .map(|((symbol, _), heard)| StrategyEngineMount {
            strategy: folio_strategy(sized, heard, symbol, n),
            symbols: vec![symbol.clone()],
            budget: None,
        })
        .collect();
    let mut engine = StrategyEngine::new_mounted(series, mounts, config);
    let equity = engine.run().final_equity;
    drop(engine);
    (equity, t0.elapsed())
}

/// The stepper's portfolio run over `series` (the module doc's `folio-core`, `heard` in series order, [`Sized`]
/// when `sized`): (published final equity, decision-path final equity, wall time from construction to drop).
#[inline(never)]
fn run_core_folio(
    series: Vec<(String, Vec<Bar>)>,
    heard: &[Arc<Mutex<Heard>>],
    sized: bool,
) -> (f64, f64, Duration) {
    let symbols = series.len();
    let t0 = Instant::now();
    let mut client = ExecutionClientPaperMulti::new();
    for (symbol, _) in &series {
        // the history driver reads its fills from the engine, never the book's capture, and its core folds the book's
        // typed answers (decision 0310)
        client.add_book(
            ExecutionClientPaper::new(VENUE, symbol, 0.0, 0.0, 0.0)
                .without_fill_capture()
                .answering_typed(),
        );
    }
    let mut engine = Engine::new(
        Account::new(1.0, VENUE, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        client,
        VENUE,
        SYMBOL,
    );
    engine.set_extra_symbols(
        series[1..].iter().map(|(symbol, _)| vike_marketdata::Symbol::new(symbol)).collect(),
    );
    let mut mounts = series.iter().zip(heard).map(|((symbol, _), heard)| {
        // the live mount's object is one for every broker lifetime, which `folio_strategy`'s one `B` cannot name
        let strategy: Box<dyn for<'a> Strategy<vike_core::LiveBroker<'a>> + Send> = if sized {
            Box::new(Sized::new(heard, symbol, symbols))
        } else {
            Box::new(Probe::new(heard, symbol))
        };
        mount_of(VENUE, symbol, INTERVAL, strategy)
    });
    let config = CoreConfig {
        seed_cash: CASH * series.len() as f64,
        strategy: mounts.next(),
        extra_mounts: mounts.collect(),
        ..CoreConfig::default()
    };
    let mut core = CoreStepper::new(engine, Vec::new(), config, START);
    let ids: Vec<SeriesId> = series
        .into_iter()
        .map(|(symbol, bars)| {
            let instrument = InstrumentKey::new(VENUE, &symbol);
            let interval = BarInterval::from_word(INTERVAL).expect("a bar interval");
            core.series(SeriesKey { instrument, interval }, Arc::new(bars))
        })
        .collect();
    // every close one moment of each symbol's bar, in one call; then the deadlines after the last close
    core.run(&ids);
    while let Some(due) = core.next_deadline().filter(|&due| due < i64::MAX) {
        core.at(due);
        core.boundary();
    }
    assert_eq!(core.fault(), None, "the stepped core faulted");
    let equity_run = {
        let e = core.engine(0);
        e.resolved_equity(e.equity_seed, &e.price_config)
    };
    let snapshot = core.finish();
    let equity = snapshot.portfolio.equity;
    drop(snapshot);
    (equity, equity_run, t0.elapsed())
}

/// Where `run_core` takes each bar from.
enum Feed {
    /// The series filed once (`series`) and read in place (`moment`): the stepper's door.
    InPlace(SeriesId),
    /// One `Ingest::BarClose` message per bar (`send`), the bar moved in: how a live bar reaches the core. The
    /// series' key is typed once, as a feed's sink types it where the names enter, and its lane number asked once, as
    /// the sink asks it: every message carries both.
    Messages(std::vec::IntoIter<Bar>, SeriesKey, SeriesLaneNo),
}

/// The `symbols - 1` extra symbols of a many-symbol `core` run, each with its price factor.
fn extra_symbols(symbols: usize) -> Vec<(String, f64)> {
    (1..symbols).map(|k| (format!("S{k}USDT"), 1.0 + k as f64 * 1e-3)).collect()
}

/// The history stepper over `bars` (hourly from [`START`], as [`bars`] makes them), fed in place or by messages,
/// `symbols` as `core`'s doc says (the extra symbols' bars always by message), `probe` called after every step:
/// (published final equity, decision-path final equity, wall time from construction to drop).
#[inline(never)]
fn run_core(
    bars: Vec<Bar>,
    heard: &Arc<Mutex<Heard>>,
    in_place: bool,
    symbols: usize,
    mut probe: impl FnMut(&CoreStepper<ExecutionClientPaper>),
) -> (f64, f64, Duration) {
    let n = bars.len() as i64;
    let extras = extra_symbols(symbols);
    // The extra symbols' bars are scaled copies of the mounted one's, so a many-symbol run keeps its own copy.
    let scaled_from = if extras.is_empty() { Vec::new() } else { bars.clone() };
    let t0 = Instant::now();
    let mut engine = Engine::new(
        Account::new(1.0, VENUE, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        // the history driver reads its fills from the engine, never the book's capture, and its core folds the book's
        // typed answers (decision 0310)
        ExecutionClientPaper::new(VENUE, SYMBOL, 0.0, 0.0, 0.0)
            .without_fill_capture()
            .answering_typed(),
        VENUE,
        SYMBOL,
    );
    for (name, factor) in &extras {
        engine.push_extra_symbol(vike_marketdata::Symbol::new(name));
        engine.account.positions.insert(
            (vike_model::InstrumentKey::new(VENUE, name), PositionSide::Both),
            PositionEntry {
                size: 1.0,
                average_price: 30_000.0 * factor,
                ..PositionEntry::default()
            },
        );
    }
    let config = CoreConfig {
        seed_cash: CASH,
        strategy: Some(mount_of(VENUE, SYMBOL, INTERVAL, Box::new(Probe::new(heard, SYMBOL)))),
        ..CoreConfig::default()
    };
    let mut core = CoreStepper::new(engine, Vec::new(), config, START);
    // Each extra symbol's series key, typed once as the mounted one's is, and its lane number (`Feed::Messages`).
    let interval = BarInterval::from_word(INTERVAL).expect("a bar interval");
    let extras: Vec<(SeriesKey, f64, SeriesLaneNo)> = extras
        .iter()
        .map(|(name, f)| {
            let key = SeriesKey { instrument: InstrumentKey::new(VENUE, name), interval };
            (key, *f, core.series_no(key))
        })
        .collect();
    // In place: filed once and read where it lies, as the simulator holds the series it is handed.
    let key = SeriesKey { instrument: InstrumentKey::new(VENUE, SYMBOL), interval };
    let mut feed = if in_place {
        Feed::InPlace(core.series(key, Arc::new(bars)))
    } else {
        Feed::Messages(bars.into_iter(), key, core.series_no(key))
    };
    for i in 1..=n {
        let close = START + i * HOUR;
        core.at(close);
        if let Some(bar) = scaled_from.get(i as usize - 1) {
            for &(SeriesKey { instrument, interval }, f, lane) in &extras {
                let bar = Bar {
                    open: bar.open * f,
                    high: bar.high * f,
                    low: bar.low * f,
                    close: bar.close * f,
                    ..bar.clone()
                };
                core.send(Ingest::BarClose(BarUpdate {
                    venue: instrument.venue,
                    symbol: instrument.symbol,
                    interval,
                    bar,
                    sides: None,
                    lane,
                }));
            }
        }
        match &mut feed {
            Feed::InPlace(series) => core.moment(&[*series]),
            Feed::Messages(bars, key, lane) => core.send(Ingest::BarClose(BarUpdate {
                venue: key.instrument.venue,
                symbol: key.instrument.symbol,
                interval: key.interval,
                bar: bars.next().expect("one bar per close"),
                sides: None,
                lane: *lane,
            })),
        }
        core.boundary();
        let next = if i < n { close + HOUR } else { i64::MAX };
        while let Some(due) = core.next_deadline().filter(|&due| due < next) {
            core.at(due);
            core.boundary();
        }
        probe(&core);
    }
    assert_eq!(core.fault(), None, "the stepped core faulted");
    let equity_run = {
        let e = core.engine(0);
        e.resolved_equity(e.equity_seed, &e.price_config)
    };
    let snapshot = core.finish();
    let equity = snapshot.portfolio.equity;
    drop(snapshot);
    (equity, equity_run, t0.elapsed())
}

/// The history stepper over `bars` (hourly from [`START`], as [`bars`] makes them) through its RUN door
/// (`CoreStepper::run`: the series filed once and read in place, every bar folded in one call), one symbol: (published
/// final equity, decision-path final equity, wall time from construction to drop).
#[inline(never)]
fn run_core_run(bars: Vec<Bar>, heard: &Arc<Mutex<Heard>>) -> (f64, f64, Duration) {
    let t0 = Instant::now();
    let engine = Engine::new(
        Account::new(1.0, VENUE, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        // the history driver reads its fills from the engine, never the book's capture, and its core folds the book's
        // typed answers (decision 0310)
        ExecutionClientPaper::new(VENUE, SYMBOL, 0.0, 0.0, 0.0)
            .without_fill_capture()
            .answering_typed(),
        VENUE,
        SYMBOL,
    );
    let config = CoreConfig {
        seed_cash: CASH,
        strategy: Some(mount_of(VENUE, SYMBOL, INTERVAL, Box::new(Probe::new(heard, SYMBOL)))),
        ..CoreConfig::default()
    };
    let mut core = CoreStepper::new(engine, Vec::new(), config, START);
    let interval = BarInterval::from_word(INTERVAL).expect("a bar interval");
    let key = SeriesKey { instrument: InstrumentKey::new(VENUE, SYMBOL), interval };
    let series = core.series(key, Arc::new(bars));
    core.run(&[series]);
    while let Some(due) = core.next_deadline().filter(|&due| due < i64::MAX) {
        core.at(due);
        core.boundary();
    }
    assert_eq!(core.fault(), None, "the stepped core faulted");
    let equity_run = {
        let e = core.engine(0);
        e.resolved_equity(e.equity_seed, &e.price_config)
    };
    let snapshot = core.finish();
    let equity = snapshot.portfolio.equity;
    drop(snapshot);
    (equity, equity_run, t0.elapsed())
}

/// `x`'s place on the line of doubles, so two of them are `a.abs_diff(b)` ULPs apart across zero too.
fn ordered(x: f64) -> i64 {
    let bits = x.to_bits();
    if bits >> 63 == 1 { -((bits & !(1 << 63)) as i64) } else { bits as i64 }
}

/// The decision-path equity against the full fold, step by step (`drift`'s doc).
#[derive(Default)]
struct Drift {
    steps: usize,
    differing: usize,
    max_abs: f64,
    max_ulps: u64,
    last_ulps: u64,
    last_abs: f64,
}

impl Drift {
    fn step(&mut self, core: &CoreStepper<ExecutionClientPaper>) {
        let e = core.engine(0);
        let run = e.resolved_equity(e.equity_seed, &e.price_config);
        let full = e.resolve_equity(e.equity_seed, &e.price_config).equity;
        let ulps = ordered(run).abs_diff(ordered(full));
        let abs = (run - full).abs();
        self.steps += 1;
        self.differing += usize::from(ulps != 0);
        self.max_abs = self.max_abs.max(abs);
        self.max_ulps = self.max_ulps.max(ulps);
        (self.last_ulps, self.last_abs) = (ulps, abs);
    }
}

/// A fill by the fields both engines state (the r7 gate's comparison, plus the order's id, decision 0313), every number
/// as its bits: the id (`None` for none), then time, side, size, price, commission, maker. Nothing is formatted or allocated
/// here: [`report`] runs inside the counted process, whose rows with orders moved by up to +170 instr/fill from one
/// commit to the next with the bench's compiled sources unchanged, and callgrind put the move in the formatter an id's
/// `to_string` reached (thin LTO inlined it one way or the other; 2026-12-02, batch #3804).
fn fill_bits(f: &Fill) -> (Option<u64>, [u64; 6]) {
    let numbers = [
        f.timestamp as u64,
        f.side as u64,
        f.size.to_bits(),
        f.price.to_bits(),
        f.commission.to_bits(),
        u64::from(f.is_maker),
    ];
    (f.order_strategy_id.map(|id| id.get()), numbers)
}

/// `n`'s decimal digits in `buf`, the bytes `n.to_string()` writes (the hash eats an id's text, as it always did).
fn decimal(mut n: u64, buf: &mut [u8; 20]) -> &[u8] {
    let mut at = buf.len();
    loop {
        at -= 1;
        buf[at] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            return &buf[at..];
        }
    }
}

/// A closed trade by every field, every number as its bits: symbol, tag, then side, entry time, bar and price,
/// exit time, bar and price, quantity, pnl, commission, net. Borrowed text, for [`fill_bits`]' reason.
fn trade_bits(t: &TradeClosedRow) -> (&str, &str, [u64; 11]) {
    let numbers = [
        t.side as u64,
        t.entry_timestamp as u64,
        t.entry_bar as u64,
        t.entry_price.to_bits(),
        t.exit_timestamp as u64,
        t.exit_bar as u64,
        t.exit_price.to_bits(),
        t.qty.to_bits(),
        t.pnl.to_bits(),
        t.commission.to_bits(),
        t.net.to_bits(),
    ];
    (t.symbol.as_str(), t.tag.as_str(), numbers)
}

/// FNV-1a over the bits of every fill and trade: equal heard streams, equal hash.
fn hash_of(heard: &Heard) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut eat = |bytes: &[u8]| {
        for b in bytes {
            h = (h ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    let mut digits = [0u8; 20];
    for f in &heard.fills {
        let (id, numbers) = fill_bits(f);
        if let Some(id) = id {
            let text = decimal(id, &mut digits);
            debug_assert_eq!(text, id.to_string().as_bytes());
            eat(text);
        }
        numbers.iter().for_each(|w| eat(&w.to_le_bytes()));
    }
    for t in &heard.trades {
        let (symbol, tag, numbers) = trade_bits(t);
        eat(symbol.as_bytes());
        eat(tag.as_bytes());
        numbers.iter().for_each(|w| eat(&w.to_le_bytes()));
    }
    h
}

/// The peak resident set in kB (`VmHWM`), where the OS states one.
fn peak_rss_kb() -> String {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines().find_map(|l| {
                l.strip_prefix("VmHWM:").map(|v| v.trim().trim_end_matches(" kB").to_string())
            })
        })
        .unwrap_or_else(|| "n/a".to_string())
}

fn report(mode: &str, n: usize, heard: &Heard, (equity, equity_run): (f64, f64), wall: Duration) {
    println!(
        "core_stepper mode={mode} bars={n} ns_per_bar={:.1} wall_ms={:.1} fills={} trades={} order_events={} \
         terminal={} hash={:#018x} equity={equity} equity_bits={:#018x} equity_run={equity_run} \
         equity_run_bits={:#018x} rss_kb={}",
        wall.as_nanos() as f64 / n as f64,
        wall.as_secs_f64() * 1e3,
        heard.fills.len(),
        heard.trades.len(),
        heard.order_events,
        heard.terminal,
        hash_of(heard),
        equity.to_bits(),
        equity_run.to_bits(),
        peak_rss_kb(),
    );
}

/// `b` heard what `a` heard, bit for bit: every fill ([`fill_bits`]) and every closed trade ([`trade_bits`]).
fn assert_heard_eq(a: &Heard, b: &Heard, door: &str) {
    assert_eq!(a.fills.len(), b.fills.len(), "fill count ({door})");
    for (i, (x, y)) in a.fills.iter().zip(&b.fills).enumerate() {
        assert_eq!(fill_bits(x), fill_bits(y), "fill[{i}] ({door})");
    }
    assert_eq!(a.trades.len(), b.trades.len(), "closed-trade count ({door})");
    for (i, (x, y)) in a.trades.iter().zip(&b.trades).enumerate() {
        assert_eq!(trade_bits(x), trade_bits(y), "trade[{i}] ({door})");
    }
}

/// The portfolio modes (`folio-<engine>`, and `folio-sized-<engine>` when `sized`: the module doc), over `symbols`
/// series of `n` bars.
fn folio(engine: &str, n: usize, symbols: usize, sized: bool) {
    let series = folio_bars(n, symbols);
    type Run = fn(Vec<(String, Vec<Bar>)>, &[Arc<Mutex<Heard>>], bool) -> (f64, f64, Duration);
    let family = if sized { "folio-sized" } else { "folio" };
    // Each engine takes the series by value; what each mount heard comes back in series order.
    let measure = |name: &str, series: Vec<(String, Vec<Bar>)>, run: Run| {
        let heard: Vec<_> = (0..symbols).map(|_| Arc::new(Mutex::new(Heard::default()))).collect();
        let (equity, equity_run, wall) = run(series, &heard, sized);
        let heard: Vec<Heard> = heard
            .into_iter()
            .map(|h| Arc::into_inner(h).expect("the engine is dropped").into_inner().expect("lock"))
            .collect();
        let all = Heard {
            fills: heard.iter().flat_map(|h| h.fills.iter().cloned()).collect(),
            trades: heard.iter().flat_map(|h| h.trades.iter().cloned()).collect(),
            order_events: heard.iter().map(|h| h.order_events).sum(),
            terminal: heard.iter().map(|h| h.terminal).sum(),
        };
        report(&format!("{family}-{name} symbols={symbols}"), n, &all, (equity, equity_run), wall);
        heard
    };
    let sim: Run = |series, heard, sized| {
        let (equity, wall) = run_sim_folio(series, heard, sized);
        (equity, equity, wall)
    };
    match engine {
        "gen" => println!(
            "core_stepper mode={family}-gen symbols={symbols} bars={n} last_close={} rss_kb={}",
            series[symbols - 1].1[n - 1].close,
            peak_rss_kb()
        ),
        "sim" => drop(measure("sim", series, sim)),
        "core" => drop(measure("core", series, run_core_folio)),
        "cmp" => {
            let a = measure("sim", series.clone(), sim);
            let b = measure("core", series, run_core_folio);
            for (k, (x, y)) in a.iter().zip(&b).enumerate() {
                assert!(
                    x.fills.len() > 10,
                    "mount {k} needs real trading: {} fills",
                    x.fills.len()
                );
                assert_heard_eq(x, y, &format!("mount {k}"));
            }
            println!(
                "core_stepper parity: {symbols} mounts, {} fills and {} closed trades bit-identical, sim and core",
                a.iter().map(|h| h.fills.len()).sum::<usize>(),
                a.iter().map(|h| h.trades.len()).sum::<usize>()
            );
        }
        other => panic!("mode `{family}-{other}`: one of gen, sim, core, cmp after `{family}-`"),
    }
}

fn main() {
    // `cargo bench` passes `--bench`; every flag is cargo's, the rest is `[mode] [bars] [symbols]`.
    let args: Vec<String> = std::env::args().skip(1).filter(|a| !a.starts_with("--")).collect();
    IDLE.store(std::env::args().any(|a| a == "--idle"), std::sync::atomic::Ordering::Relaxed);
    let mode = args.first().map_or("cmp", String::as_str);
    let n: usize = args.get(1).map_or(DEFAULT_BARS, |s| s.parse().expect("bars: a count"));
    let symbols: usize = args.get(2).map_or(1, |s| s.parse().expect("symbols: a count"));
    assert!(symbols >= 1, "symbols: at least the mounted one");
    if let Some(engine) = mode.strip_prefix("folio-sized-") {
        return folio(engine, n, symbols, true);
    }
    if let Some(engine) = mode.strip_prefix("folio-") {
        return folio(engine, n, symbols, false);
    }
    let bars = bars(n, SEED);
    // Each engine takes its bars by value, as the harness hands it a loaded series, so each RSS holds one copy.
    let sim = |bars: Vec<Bar>| {
        let heard = Arc::new(Mutex::new(Heard::default()));
        let (equity, wall) = run_sim(bars, &heard);
        let heard =
            Arc::into_inner(heard).expect("the engine is dropped").into_inner().expect("lock");
        report("sim", n, &heard, (equity, equity), wall);
        heard
    };
    // A fn, not a closure, so `core`'s no-op probe is a generic argument the optimizer removes.
    fn core(
        bars: Vec<Bar>,
        in_place: bool,
        symbols: usize,
        probe: impl FnMut(&CoreStepper<ExecutionClientPaper>),
    ) -> Heard {
        let n = bars.len();
        let heard = Arc::new(Mutex::new(Heard::default()));
        let (equity, equity_run, wall) = run_core(bars, &heard, in_place, symbols, probe);
        let heard =
            Arc::into_inner(heard).expect("the core is dropped").into_inner().expect("lock");
        let mode = if in_place { "core" } else { "core-msg" };
        report(mode, n, &heard, (equity, equity_run), wall);
        heard
    }
    // One symbol through the run door (`run_core_run`), its line `core`'s.
    fn core_run(bars: Vec<Bar>) -> Heard {
        let n = bars.len();
        let heard = Arc::new(Mutex::new(Heard::default()));
        let (equity, equity_run, wall) = run_core_run(bars, &heard);
        let heard =
            Arc::into_inner(heard).expect("the core is dropped").into_inner().expect("lock");
        report("core", n, &heard, (equity, equity_run), wall);
        heard
    }
    match mode {
        "gen" => println!(
            "core_stepper mode=gen bars={n} last_close={} rss_kb={}",
            bars[n - 1].close,
            peak_rss_kb()
        ),
        "sim" => drop(sim(bars)),
        "core" if symbols == 1 => drop(core_run(bars)),
        "core" => drop(core(bars, true, symbols, |_| {})),
        "core-msg" => drop(core(bars, false, symbols, |_| {})),
        "drift" => {
            let mut drift = Drift::default();
            drop(core(bars, true, symbols, |c| drift.step(c)));
            let Drift { steps, differing, max_abs, max_ulps, last_ulps, last_abs } = drift;
            println!(
                "core_stepper drift symbols={symbols} steps={steps} differing={differing} max_abs={max_abs:e} \
                 max_ulps={max_ulps} last_abs={last_abs:e} last_ulps={last_ulps}"
            );
        }
        "cmp" => {
            let a = sim(bars.clone());
            assert!(
                a.fills.len() > 10,
                "the comparison needs real trading: {} fills",
                a.fills.len()
            );
            for (b, door) in [
                (core(bars.clone(), false, 1, |_| {}), "messages"),
                (core(bars.clone(), true, 1, |_| {}), "in place"),
                (core_run(bars), "run"),
            ] {
                assert_heard_eq(&a, &b, door);
            }
            println!(
                "core_stepper parity: {} fills and {} closed trades bit-identical, the core fed by messages, in place \
                 and by its run",
                a.fills.len(),
                a.trades.len()
            );
        }
        other => panic!(
            "mode `{other}`: one of gen, sim, core, core-msg, drift, cmp, folio-{{gen,sim,core,cmp}}, \
             folio-sized-{{gen,sim,core,cmp}}"
        ),
    }
}
