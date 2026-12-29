//! **Our three backtest engines on the public SMA 10/50 test of https://www.backtestscore.com/benchmarks**: SMA(10/50)
//! on closes, long-only, buy 100 shares when the fast average crosses above the slow one, sell all when it crosses
//! below, fills at the next bar's open, no costs, 100 000 cash, 250 000 bars. The site publishes neither its dataset
//! (`synthetic-250k-seed42`) nor its generator, so the bars here are our own seeded random walk ([`bars`]) and the
//! trade counts, returns and drawdowns are ours, not the site's. Not an F0 row: nothing here gates a change.
//!
//! **The bars** ([`bars`], made in memory, none written to disk): an LCG
//! `x ← 6364136223846793005·x + 1442695040888963407 (mod 2⁶⁴)` from `x = 42`, its top 53 bits as `u ∈ [−0.5, 0.5)`,
//! and a price that starts at 100 and moves `close = open·(1 + 0.02·u)` a bar; each bar opens at the last close, its
//! high and low are the larger and the smaller of the two, its volume is [`VOLUME`] (no engine here reads it with no
//! cost model), hourly from 2020-01-01T00:00Z on the always-open `sim` venue. The symbol name is a label only.
//!
//! **The engines**, each on the same bars, timed from its construction to its drop (the bars, already in the engine's
//! layout, outside the time; what a run returns read after it):
//! - `sim`: the event simulator, `StrategyEngine::new` + `run`, over the shipped strategy FILE
//!   `strategies/trend/backtestscore_sma_10_50.rs` in a `vike_tactics::RuleRun` sized by the file header's
//!   `[params.size]` (`vike_model::TradeSize::resolve`, as a backtest resolves it). This crate names the simulator with
//!   no features, so its `test-support` equity rebuild stays off, as in a shipped backtest. Its equity: the record's
//!   curve, one point a bar.
//! - `core`: the history stepper (`vike_core::history::CoreStepper` over `ExecutionClientPaper`, no costs, the same
//!   file and size), the bars filed once and folded by `run_sampled`, whose sink takes the decision-path equity after
//!   every step, as `vike-backtest`'s core route samples it.
//! - `vector`: the vectorized kernel, `vike_backtest_vectorized::VectorBacktestEngine::run`, no costs, on the file's
//!   signal built from the same indicators (`vector::sma` of [`sma::FAST`] and [`sma::SLOW`] over the whole close
//!   column, into two columns kept between runs, the two lines then crossed through `Cross`); the time includes
//!   building that signal. ⚠ **The kernel sizes by a TARGET WEIGHT of equity, not by
//!   units**: "100 shares" is the weight `100 × close ÷ 100 000` at the cross up and `0` at the cross down
//!   ([`weights`]), which buys exactly 100 shares while the equity is the starting cash and `100 × equity ÷ 100 000`
//!   otherwise (the account is flat at every cross up, so the gap is the return booked so far). Its trades, return and
//!   drawdown differ from the other two's by that alone; the line `kernel_sizing` prints the shares it bought.
//!
//! **A run** (`all`, the default): every engine [`WARMUPS`] times, then [`TIMED`] times; each line states the first
//! run (`cold_ms`, the process's first of that engine), the median of the timed ones, every run's time, the closed
//! trades, the final equity, the return and the largest drawdown of its equity curve (from the running peak, the start
//! counted as one), and an FNV-1a hash over the bits of every fill, closed trade and curve point. Every run of an
//! engine must print its first run's hash. The simulator and the core must agree BIT FOR BIT: every fill (time, side,
//! size, price, commission, maker, order id), every closed trade (every field) and every curve point; the `parity` line
//! says which part differs, and a difference, or a hash that moved between runs, exits 1 after every line is printed.
//!
//! `alone <engine>`: that engine's runs of `all` (its line, the hash check), in a process of its own, so no engine is
//! timed after another's runs in the same process; `crates/vike-bench/benches/backtestscore.sh` times each engine so
//! and keeps `all` for the parity. The `vector` line also states its two parts, each its own median: `signal_ms` (the
//! weights from the file's averages in their column form, beside a hand-rolled running sum of the closes, as
//! `docs/benchmarks/backtestscore.md` states) and `kernel_ms` (`VectorBacktestEngine::run` and the drop of the weights).
//!
//! `gen`, `sim`, `core`, `vector`: the bars alone, or ONE run of one engine (its line with `runs=1`), the units
//! `crates/vike-bench/benches/backtestscore.sh` counts the instructions of, each in its own process, net of `gen`.
//!
//! # Run
//!
//! ```sh
//! cargo bench -p vike-bench --bench backtestscore            # all, on 250 000 bars
//! cargo bench -p vike-bench --bench backtestscore -- core    # one run of one engine
//! bash crates/vike-bench/benches/backtestscore.sh            # on a Linux lane: the table, the site's rows beside ours
//! ```
//!
//! The dated measurement, with the site's table and the caveats: `docs/benchmarks/backtestscore.md`.

#[path = "../../../strategies/trend/backtestscore_sma_10_50.rs"]
mod sma;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use vike_backtest_vectorized::{Matrix, VectorBacktestEngine};
use vike_bench::mount_of;
use vike_core::CoreConfig;
use vike_core::history::{CoreRead, CoreStepper, StepSink};
use vike_execution::{Account, BalanceMode, Engine, ExecutionClient};
use vike_indicators::vector;
use vike_marketdata::Bar;
use vike_marketdata::interval::BarInterval;
use vike_model::params::Params;
use vike_model::{
    Commission, CommissionSchedule, Costs, Fill, InstrumentKey, OrderBroker, OrderEvent,
    ProfileEngineSlippage, RiskLimits, SeriesKey, Strategy, StrategyHears, TradeClosedRow,
    TradeSize, Venue,
};
use vike_paper::ExecutionClientPaper;
use vike_risk::RiskGate;
use vike_simulator::{StrategyEngine, StrategyEngineConfig};
use vike_strategy::file::StrategyFileHeader;
use vike_tactics::signal::{Cross, Signal};
use vike_tactics::{Rule, RuleRun};

const VENUE: Venue = Venue::Sim;
const SYMBOL: &str = "BTCUSDT";
const INTERVAL: &str = "1h";
const HOUR: i64 = 3_600_000;
/// 2020-01-01T00:00Z, the first bar's open.
const START: i64 = 1_577_836_800_000;
const BARS: usize = 250_000;
const SEED: u64 = 42;
const CASH: f64 = 100_000.0;
/// Every bar's volume: large, so no default fill rule could ever cap a 100-share order by it.
const VOLUME: f64 = 1_000_000.0;
/// The shares "100 shares" names: the file header's `[params.size]` default, held equal to it by [`trade_size`].
const SHARES: f64 = 100.0;
const WARMUPS: usize = 2;
const TIMED: usize = 7;
const FILE: &str = include_str!("../../../strategies/trend/backtestscore_sma_10_50.rs");

/// [`BARS`] hourly bars of the seeded random walk (the module doc's "The bars").
fn bars(n: usize) -> Vec<Bar> {
    let mut x = SEED;
    let mut price = 100.0_f64;
    (0..n)
        .map(|i| {
            x = x.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            let u = (x >> 11) as f64 / (1_u64 << 53) as f64 - 0.5;
            let open = price;
            price *= 1.0 + 0.02 * u;
            Bar {
                timestamp: START + i as i64 * HOUR,
                open,
                high: open.max(price),
                low: open.min(price),
                close: price,
                volume: VOLUME,
                symbol: None,
            }
        })
        .collect()
}

/// The size the file's entries take: its header's `[params.size]` default, resolved as a backtest resolves a run that
/// states none, and asserted to be [`SHARES`] units.
fn trade_size() -> TradeSize {
    let header = StrategyFileHeader::parse(FILE).expect("the file's header parses");
    let default =
        header.params.iter().find(|(key, _)| key == "size").and_then(|(_, p)| p.default.as_ref());
    let size = TradeSize::resolve(None, default).expect("the header's size is a size").size;
    assert_eq!(size.stated_units(), Some(SHARES), "the header's size is {SHARES} units");
    size
}

/// What the strategy heard, on either event engine.
#[derive(Default)]
struct Heard {
    fills: Vec<Fill>,
    trades: Vec<TradeClosedRow>,
}

/// The file's `RuleRun`, every hook it implements forwarded, what it heard recorded.
struct Probe {
    run: RuleRun<Box<dyn Rule + Send>>,
    heard: Arc<Mutex<Heard>>,
}

impl Probe {
    fn new(heard: &Arc<Mutex<Heard>>, size: TradeSize) -> Self {
        let run =
            RuleRun::new(sma::events(&Params::default()), vike_marketdata::Symbol::new(SYMBOL))
                .trade_size(size);
        Probe { run, heard: Arc::clone(heard) }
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
    fn hears(&self) -> StrategyHears {
        Strategy::<B>::hears(&self.run)
    }
    fn on_bar(&mut self, broker: &mut B, bar: &Bar) {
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
    }
}

fn heard_of(heard: Arc<Mutex<Heard>>) -> Heard {
    Arc::into_inner(heard).expect("the engine is dropped").into_inner().expect("probe lock")
}

/// The simulator over `bars`: what the file heard, the record's equity curve, the wall time from construction to drop.
fn run_sim(bars: Vec<Bar>, size: TradeSize) -> (Heard, Vec<f64>, Duration) {
    let heard = Arc::new(Mutex::new(Heard::default()));
    let config = StrategyEngineConfig { cash: CASH, ..StrategyEngineConfig::default() };
    let t0 = Instant::now();
    let mut engine =
        StrategyEngine::new(vec![(SYMBOL.to_string(), bars)], Probe::new(&heard, size), config);
    let record = engine.run();
    drop(engine);
    let wall = t0.elapsed();
    (heard_of(heard), record.equity_curve, wall)
}

/// [`run_core`]'s sink: the decision-path equity after every step, the step told again at one close replacing its
/// first telling (as `vike-backtest`'s core route samples).
struct Curve {
    last: Option<i64>,
    equity: Vec<f64>,
}

impl<C: ExecutionClient> StepSink<C> for Curve {
    fn step(&mut self, ts: i64, read: CoreRead<'_, C>) {
        if self.last == Some(ts) {
            self.equity.pop();
        }
        self.last = Some(ts);
        let engine = read.engine(0);
        self.equity.push(engine.resolved_equity(engine.equity_seed, &engine.price_config));
    }
}

/// The history stepper over `bars`: what the file heard, its equity after every step, the wall time from construction
/// to drop.
fn run_core(bars: Arc<Vec<Bar>>, size: TradeSize) -> (Heard, Vec<f64>, Duration) {
    let heard = Arc::new(Mutex::new(Heard::default()));
    let t0 = Instant::now();
    let mut curve = Curve { last: None, equity: Vec::with_capacity(bars.len()) };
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
        strategy: Some(mount_of(VENUE, SYMBOL, INTERVAL, Box::new(Probe::new(&heard, size)))),
        ..CoreConfig::default()
    };
    let mut core = CoreStepper::new(engine, Vec::new(), config, START);
    let interval = BarInterval::from_word(INTERVAL).expect("a bar interval");
    let key = SeriesKey { instrument: InstrumentKey::new(VENUE, SYMBOL), interval };
    let series = core.series(key, bars);
    core.run_sampled(&[series], &mut curve);
    while let Some(due) = core.next_deadline().filter(|&due| due < i64::MAX) {
        core.at(due);
        core.boundary();
    }
    assert_eq!(core.fault(), None, "the stepped core faulted");
    drop(core.finish());
    let wall = t0.elapsed();
    (heard_of(heard), curve.equity, wall)
}

/// The bars in the kernel's layout: one column each of opens, closes, volumes and funding, and the times.
struct Columns {
    opens: Matrix,
    closes: Matrix,
    volumes: Matrix,
    funding: Matrix,
    ts: Vec<i64>,
}

fn columns(bars: &[Bar]) -> Columns {
    let n = bars.len();
    let column = |f: fn(&Bar) -> f64| Matrix::new(bars.iter().map(f).collect(), n, 1);
    Columns {
        opens: column(|b| b.open),
        closes: column(|b| b.close),
        volumes: column(|b| b.volume),
        funding: Matrix::new(vec![0.0; n], n, 1),
        ts: bars.iter().map(|b| b.timestamp).collect(),
    }
}

/// The file's signal as target weights (the module doc's `vector`): `100 × close ÷ 100 000` on a bar the fast
/// average crosses above the slow one, `0` on one it crosses below, NaN (no decision) on every other bar.
fn weights(closes: &[f64]) -> Vec<f64> {
    thread_local! {
        /// The two averages' columns, kept between runs: fresh memory for them cost three times the averages
        /// themselves (measured: 2.13 ms fresh against 0.49 ms kept, 250,000 bars).
        static AVERAGES: std::cell::RefCell<(Vec<f64>, Vec<f64>)> = const { std::cell::RefCell::new((Vec::new(), Vec::new())) };
    }
    AVERAGES.with_borrow_mut(|(fast, slow)| {
        vector::sma(closes, sma::FAST, fast).expect("a valid length");
        vector::sma(closes, sma::SLOW, slow).expect("a valid length");
        let mut cross = Cross::new();
        closes
            .iter()
            .zip(fast.iter().zip(slow.iter()))
            .map(|(&close, (&f, &s))| match cross.step(f, s) {
                Signal::Long => SHARES * close / CASH,
                Signal::Short => 0.0,
                _ => f64::NAN,
            })
            .collect()
    })
}

/// The kernel over `cols`, the signal built inside the time; its trades and curve hashed after it.
fn run_vector(cols: &Columns) -> Run {
    let no_costs = Costs {
        commission: Commission::None,
        commission_set: false,
        slippage: None,
        slippage_set: false,
    };
    let t0 = Instant::now();
    let w = Matrix::new(weights(&cols.closes.data), cols.closes.t, 1);
    let signal = t0.elapsed();
    let record = VectorBacktestEngine::run(
        &cols.opens,
        &cols.closes,
        &cols.volumes,
        &cols.funding,
        &cols.ts,
        &w,
        &no_costs,
        CASH,
        1.0,
        None,
        true,
    )
    .expect("no slippage table to refuse");
    drop(w);
    let wall = t0.elapsed();
    let mut h = Fnv::new();
    for t in &record.trades {
        h.words(&[t.entry_price, t.exit_price, t.size, t.pnl, t.commissions].map(f64::to_bits));
        h.words(&[t.entry_timestamp as u64, t.exit_timestamp as u64]);
    }
    h.words(&curve_bits(&record.equity_curve));
    Run {
        wall,
        signal: Some(signal),
        trades: record.n_trades,
        shares: record.trades.iter().map(|t| t.size).collect(),
        curve: record.equity_curve,
        hash: h.0,
        heard: None,
    }
}

/// One engine's run, as its line reads it.
struct Run {
    wall: Duration,
    /// The kernel's: the part of `wall` that built the signal, the rest being the kernel's own run.
    signal: Option<Duration>,
    trades: usize,
    curve: Vec<f64>,
    hash: u64,
    /// The event engines' fills and trades, for the parity check.
    heard: Option<Heard>,
    /// The kernel's closed trades' sizes.
    shares: Vec<f64>,
}

/// FNV-1a over 64-bit words.
struct Fnv(u64);

impl Fnv {
    fn new() -> Self {
        Fnv(0xcbf2_9ce4_8422_2325)
    }
    fn bytes(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.0 = (self.0 ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    fn words(&mut self, words: &[u64]) {
        words.iter().for_each(|w| self.bytes(&w.to_le_bytes()));
    }
}

/// A fill by the fields both event engines state, every number as its bits: the id (`None` for none), then time,
/// side, size, price, commission, maker.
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

/// A closed trade by every field, every number as its bits.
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

fn curve_bits(curve: &[f64]) -> Vec<u64> {
    curve.iter().map(|e| e.to_bits()).collect()
}

/// An event engine's run: its trades and curve hashed.
fn event_run(heard: Heard, curve: Vec<f64>, wall: Duration) -> Run {
    let mut h = Fnv::new();
    for f in &heard.fills {
        let (id, numbers) = fill_bits(f);
        h.words(&[id.unwrap_or(u64::MAX)]);
        h.words(&numbers);
    }
    for t in &heard.trades {
        let (symbol, tag, numbers) = trade_bits(t);
        h.bytes(symbol.as_bytes());
        h.bytes(tag.as_bytes());
        h.words(&numbers);
    }
    h.words(&curve_bits(&curve));
    let trades = heard.trades.len();
    Run { wall, signal: None, trades, curve, hash: h.0, heard: Some(heard), shares: Vec::new() }
}

/// One run of `engine` over `bars` (`cols`, the kernel's layout of them; built here when `None`).
fn one(engine: &str, bars: &[Bar], cols: Option<&Columns>, size: TradeSize) -> Run {
    match engine {
        "sim" => {
            let (heard, curve, wall) = run_sim(bars.to_vec(), size);
            event_run(heard, curve, wall)
        }
        "core" => {
            let (heard, curve, wall) = run_core(Arc::new(bars.to_vec()), size);
            event_run(heard, curve, wall)
        }
        "vector" => match cols {
            Some(cols) => run_vector(cols),
            None => run_vector(&columns(bars)),
        },
        other => {
            panic!("engine `{other}`: one of sim, core, vector (modes: all, alone <engine>, gen)")
        }
    }
}

/// The largest fall of `curve` from its running peak (the starting cash its first), in percent, negative.
fn max_drawdown_pct(curve: &[f64]) -> f64 {
    let (mut peak, mut worst) = (CASH, 0.0_f64);
    for &e in curve {
        peak = peak.max(e);
        worst = worst.min(e / peak - 1.0);
    }
    worst * 100.0
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1e3
}

/// `engine`'s line over its runs: the first is the cold one, the timed ones are those after the warm-ups.
fn report(engine: &str, runs: &[Run]) {
    let first = &runs[0];
    let median_of = |part: fn(&Run) -> Duration| {
        let mut timed: Vec<f64> =
            runs.iter().skip(WARMUPS.min(runs.len() - 1)).map(|r| ms(part(r))).collect();
        timed.sort_by(f64::total_cmp);
        timed[timed.len() / 2]
    };
    let median = median_of(|r| r.wall);
    let times: Vec<String> = runs.iter().map(|r| format!("{:.3}", ms(r.wall))).collect();
    // the kernel's two parts, each its own median: the signal, then the kernel's run
    let parts = match first.signal {
        Some(_) => format!(
            " signal_ms={:.3} kernel_ms={:.3}",
            median_of(|r| r.signal.unwrap_or_default()),
            median_of(|r| r.wall - r.signal.unwrap_or_default())
        ),
        None => String::new(),
    };
    let equity = first.curve.last().copied().unwrap_or(CASH);
    println!(
        "backtestscore engine={engine} bars={} runs={} cold_ms={:.3} median_ms={median:.3}{parts} runs_ms={} \
         trades={} final_equity={equity:.2} return_pct={:.4} max_dd_pct={:.4} hash={:#018x}",
        first.curve.len(),
        runs.len(),
        ms(first.wall),
        times.join(","),
        first.trades,
        (equity / CASH - 1.0) * 100.0,
        max_drawdown_pct(&first.curve),
        first.hash,
    );
}

/// Where the simulator's and the core's first runs differ, one phrase a part; empty when they agree bit for bit.
fn parity(sim: &Run, core: &Run) -> Vec<String> {
    let (a, b) = (sim.heard.as_ref().expect("heard"), core.heard.as_ref().expect("heard"));
    let mut out = Vec::new();
    let first = |n: usize, same: &dyn Fn(usize) -> bool| (0..n).find(|&i| !same(i));
    if a.fills.len() != b.fills.len() {
        out.push(format!("fills: {} against {}", a.fills.len(), b.fills.len()));
    } else if let Some(i) =
        first(a.fills.len(), &|i| fill_bits(&a.fills[i]) == fill_bits(&b.fills[i]))
    {
        out.push(format!("fills: first differs at {i}: {:?} against {:?}", a.fills[i], b.fills[i]));
    }
    if a.trades.len() != b.trades.len() {
        out.push(format!("trades: {} against {}", a.trades.len(), b.trades.len()));
    } else if let Some(i) =
        first(a.trades.len(), &|i| trade_bits(&a.trades[i]) == trade_bits(&b.trades[i]))
    {
        out.push(format!(
            "trades: first differs at {i}: {:?} against {:?}",
            a.trades[i], b.trades[i]
        ));
    }
    if sim.curve.len() != core.curve.len() {
        out.push(format!("curve: {} points against {}", sim.curve.len(), core.curve.len()));
    } else {
        let differing: Vec<usize> = (0..sim.curve.len())
            .filter(|&i| sim.curve[i].to_bits() != core.curve[i].to_bits())
            .collect();
        if let Some(&i) = differing.first() {
            let largest =
                differing.iter().map(|&i| (sim.curve[i] - core.curve[i]).abs()).fold(0.0, f64::max);
            out.push(format!(
                "curve: {} of {} points differ, the first at {i} ({} against {}), the largest by {largest:e}",
                differing.len(),
                sim.curve.len(),
                sim.curve[i],
                core.curve[i]
            ));
        }
    }
    out
}

fn main() {
    // `cargo bench` passes `--bench`; every flag is cargo's, the rest is `[mode] [engine]`.
    let args: Vec<String> = std::env::args().skip(1).filter(|a| !a.starts_with("--")).collect();
    let mode = args.first().map_or("all", String::as_str);
    let bars = bars(BARS);
    match mode {
        "gen" => {
            println!("backtestscore engine=gen bars={BARS} last_close={}", bars[BARS - 1].close)
        }
        "all" => all(&bars),
        "alone" => {
            let engine = args.get(1).map_or("", String::as_str);
            if let Some(drift) = timed(engine, &bars, &columns(&bars), trade_size()).1 {
                eprintln!("backtestscore: PARITY BROKEN\n  {drift}");
                std::process::exit(1);
            }
        }
        engine => report(engine, &[one(engine, &bars, None, trade_size())]),
    }
}

/// `engine`'s [`WARMUPS`] + [`TIMED`] runs, its line printed, and the run whose hash is not the first's, if one is not.
fn timed(
    engine: &str,
    bars: &[Bar],
    cols: &Columns,
    size: TradeSize,
) -> (Vec<Run>, Option<String>) {
    let runs: Vec<Run> =
        (0..WARMUPS + TIMED).map(|_| one(engine, bars, Some(cols), size)).collect();
    report(engine, &runs);
    let drift = runs.iter().position(|r| r.hash != runs[0].hash);
    (runs, drift.map(|r| format!("{engine}: run {r}'s hash is not run 0's")))
}

/// The default mode (the module doc's "A run").
fn all(bars: &[Bar]) {
    let size = trade_size();
    let cols = columns(bars);
    let mut broken = Vec::new();
    let mut first = Vec::new();
    for engine in ["sim", "core", "vector"] {
        let (runs, drift) = timed(engine, bars, &cols, size);
        broken.extend(drift);
        first.push(runs.into_iter().next().expect("a run"));
    }
    let shares = &first[2].shares;
    let mean = shares.iter().sum::<f64>() / shares.len().max(1) as f64;
    let (lo, hi) =
        shares.iter().fold((f64::INFINITY, 0.0_f64), |(lo, hi), &s| (lo.min(s), hi.max(s)));
    println!(
        "backtestscore kernel_sizing weight={SHARES}*close/{CASH} trades={} shares_min={lo:.3} \
         shares_mean={mean:.3} shares_max={hi:.3}",
        shares.len()
    );
    let differs = parity(&first[0], &first[1]);
    if differs.is_empty() {
        println!("backtestscore parity sim=core fills, trades and equity curve bit-identical");
    } else {
        println!("backtestscore parity sim!=core {}", differs.join("; "));
    }
    broken.extend(differs.into_iter().map(|d| format!("sim against core: {d}")));
    if !broken.is_empty() {
        eprintln!("backtestscore: PARITY BROKEN\n  {}", broken.join("\n  "));
        std::process::exit(1);
    }
}
