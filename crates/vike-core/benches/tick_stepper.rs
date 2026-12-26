//! **The history stepper against the simulator on TICKS**: one symbol's synthetic quotes made in memory ([`TickGen`]: an
//! LCG and a price that returns to 30 000, a spread of 1.0, one quote every [`TICK_MS`]; no quote is written to disk)
//! and [`TickProbe`], which places one unlabelled market order of 1, buy and sell in turn, on every `every`-th quote
//! (`every` 0: never, the idle tick; the default 10). The bar twin is `crates/vike-core/benches/core_stepper.rs`; the
//! tick modes live in their own binary so that one's code (and so its counts) stays what it was.
//!
//! - `sim`: the simulator's `StrategyEngine::run_ticks` over the quotes as a tape, configured as the harness's tick
//!   replay configures it (`crates/vike-backtest/src/run/tick_replay/tape.rs`: `FillModelKind::Tick`, one venue), its
//!   equity curve off (the core keeps none).
//! - `sim-streams`: `sim` over `streams` symbols (a fourth word, default 4), the quotes dealt to them in turn, so the
//!   run's k-way merge picks every event between its streams as a multi-symbol tape's does; the orders on the first.
//!   `ticks` counts every stream's quotes together.
//! - `core`: `vike_core::history::CoreStepper` over `ExecutionClientPaper` (no costs, the engine STATED paper, so a
//!   quote is its book's clock) and a mount on `1h`, every quote through the stepper's tick run
//!   (`CoreStepper::run_quotes`: per quote `at`, the tick door's fold, read in place, its names typed once, then
//!   `boundary()` and any deadline before the next quote, all in one call).
//! - `core-msg`: `core` with each quote moved into an `Ingest::Quote` and `send`, as a live quote reaches the core
//!   (the message built from the key the feed's sink holds and stamped with the pair's number on the core's tick lane,
//!   `CoreStepper::pair_no`, asked once: as production builds it).
//! - `core-msg-series`: `core-msg` with the mount's own bar series filed before the first quote (an empty source: no
//!   bar closes), so each quote's hearer step finds its series as a live core that holds any bar series does
//!   (`CoreThread::step_mount_on_tick`); with none filed the step asks nothing.
//! - `--bars-only` anywhere: the probe declares it hears no tick ([`BARS_ONLY`]), a bar-only mount under the flood, which
//!   the core leaves out of the pair's tick table once its first quote started it.
//! - `gen`, `gen-msg`, `gen-sim`: the baselines an instruction count subtracts: the quotes alone, the quotes and each
//!   one's door message built and dropped, the simulator's tape.
//! - `cmp`: all three, `core`, the tick door quote by quote (`CoreStepper::quote`) and `core-msg` asserted to hear the
//!   same (counts and fills), and every fill checked
//!   against its engine's law: the core's paper book meets an order at the STANDING
//!   quote, so it fills on the quote it was placed on (`ExecutionClientPaper`'s `submit`), the simulator's tick lane
//!   on the NEXT quote (`fill_pending_tick`); each at its quote's touch (a buy the ask, a sell the bid), size 1, no
//!   commission. The two laws differ by one quote, so the fills are not compared bit for bit; the counts are printed.
//!
//! A mode prints one line: `ns_per_tick` (construction to drop, quotes excluded where the engine reads a tape), the
//! counts and a hash of the fills' bits (every run of a mode must print the same), and the peak RSS (`VmHWM`, Linux).
//!
//! ```sh
//! cargo bench -p vike-core --bench tick_stepper -- core-msg 1000000 10   # one mode, quotes, an order every N
//! LANE=<lane> just the latency box <branch> bash crates/vike-core/benches/core_stepper.sh tick 10000000 0 10 100
//! ```
//!
//! `core_stepper.sh tick` states instructions per quote net of each engine's baseline; its `f0` runs the tick rows
//! beside the bar rows (`crates/vike-core/CLAUDE.md`'s "Verifying a change here").

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use vike_core::CoreConfig;
use vike_core::history::CoreStepper;
use vike_core::testkit::mount_of;
use vike_execution::{Account, BalanceMode, Engine, Ingest, TickLaneNo};
use vike_marketdata::{Symbol, TickQuote};
use vike_model::SymbolId;
use vike_model::{
    Fill, InstrumentKey, OrderBroker, OrderEvent, OrderPlacement, RiskLimits, Strategy, Venue,
};
use vike_paper::ExecutionClientPaper;
use vike_risk::RiskGate;
use vike_simulator::{StrategyEngine, StrategyEngineConfig, TickEvent};

const VENUE: Venue = Venue::Sim;
const SYMBOL: &str = "BTCUSDT";
const INTERVAL: &str = "1h";
/// 2020-01-01T00:00Z, the first quote's time.
const START: i64 = 1_577_836_800_000;
const CASH: f64 = 100_000.0;
const DEFAULT_TICKS: usize = 100_000;
/// The quotes' LCG seed (the bar bench's).
const SEED: u64 = 0x2545_f491_4f6c_dd1d;
/// The spacing between two quotes.
const TICK_MS: i64 = 100;

/// Synthetic quotes of [`SYMBOL`] (the module doc).
struct TickGen {
    state: u64,
    price: f64,
    i: i64,
    symbol: Symbol,
}

impl TickGen {
    fn new() -> Self {
        TickGen { state: SEED, price: 30_000.0, i: 0, symbol: Symbol::from(SYMBOL) }
    }

    #[inline]
    fn next_quote(&mut self) -> TickQuote {
        self.state = self
            .state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        let noise = (self.state >> 11) as f64 / (1u64 << 53) as f64 - 0.5;
        self.price += 0.001 * (30_000.0 - self.price) + 0.0005 * self.price * noise;
        let quote = TickQuote {
            timestamp: START + self.i * TICK_MS,
            local_timestamp: 0,
            bid: self.price - 0.5,
            ask: self.price + 0.5,
            bid_size: 1.0,
            ask_size: 1.0,
            symbol: self.symbol,
        };
        self.i += 1;
        quote
    }
}

/// The core's live door message for `quote`, as a feed's sink builds it: from the instrument's key, typed once when
/// the stream receiver bound it, so no name is read per quote, and the pair's number on the core's tick lane, asked
/// once (`vike_tradehub_core`'s `CoreLaneSink::quote`, production's path since the typed quote receiver).
#[inline]
fn quote_msg(key: InstrumentKey, lane: TickLaneNo, quote: TickQuote) -> Ingest {
    Ingest::Quote(vike_execution::QuoteUpdate { venue: key.venue, symbol: key.symbol, quote, lane })
}

/// One fill as `cmp` checks it: time, side, then the bits of size, price and commission.
type TickFill = (i64, i32, u64, u64, u64);

/// What [`TickProbe`] heard, handed out when the engine drops it.
#[derive(Default)]
struct TickHeard {
    ticks: u64,
    placed: u64,
    fills: u64,
    order_events: u64,
    terminal: u64,
    hash: u64,
    /// `cmp` only: every fill.
    log: Vec<TickFill>,
}

/// The strategy (the module doc): on every `every`-th quote one unlabelled market order of 1, buy and sell in turn;
/// `every` 0 places none.
struct TickProbe {
    every: u64,
    side: i32,
    record: bool,
    heard: TickHeard,
    out: Arc<Mutex<TickHeard>>,
}

impl TickProbe {
    fn new(out: &Arc<Mutex<TickHeard>>, every: u64, record: bool) -> Self {
        let heard = TickHeard { hash: 0xcbf2_9ce4_8422_2325, ..TickHeard::default() };
        TickProbe { every, side: -1, record, heard, out: Arc::clone(out) }
    }
}

impl Drop for TickProbe {
    fn drop(&mut self) {
        *self.out.lock().expect("tick lock") = std::mem::take(&mut self.heard);
    }
}

/// `--bars-only` on the command line: [`TickProbe`] declares it hears no quote, trade or book (`Strategy::hears`), the
/// bar-only mount under a tick flood. A base binary from before the declaration ignores the flag (every `--` word is
/// cargo's there) and steps its probe on every quote: the row's two sides are then the flood's cost before and after.
static BARS_ONLY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

impl<B: OrderBroker> Strategy<B> for TickProbe {
    fn hears(&self) -> vike_model::StrategyHears {
        if BARS_ONLY.load(std::sync::atomic::Ordering::Relaxed) {
            vike_model::StrategyHears::ALL.without(vike_model::StrategyHears::TICKS)
        } else {
            vike_model::StrategyHears::ALL
        }
    }
    fn on_tick_quote(&mut self, broker: &mut B, _quote: &TickQuote) {
        self.heard.ticks += 1;
        if self.every == 0 || !self.heard.ticks.is_multiple_of(self.every) {
            return;
        }
        self.side = -self.side;
        broker.place(SymbolId::OWN, "", self.side, 1.0, OrderPlacement::Market, false);
        self.heard.placed += 1;
    }
    fn on_fill(&mut self, _broker: &mut B, fill: &Fill) {
        self.heard.fills += 1;
        let words =
            [fill.timestamp as u64, fill.side as u64, fill.size.to_bits(), fill.price.to_bits()];
        for w in words {
            for b in w.to_le_bytes() {
                self.heard.hash =
                    (self.heard.hash ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
            }
        }
        if self.record {
            let commission = fill.commission.to_bits();
            let row =
                (fill.timestamp, fill.side, fill.size.to_bits(), fill.price.to_bits(), commission);
            self.heard.log.push(row);
        }
    }
    fn on_order_event(&mut self, _broker: &mut B, event: &OrderEvent) {
        self.heard.order_events += 1;
        self.heard.terminal += u64::from(event.kind.is_terminal());
    }
}

fn heard_line(h: &TickHeard) -> String {
    format!(
        "heard_ticks={} placed={} fills={} order_events={} terminal={} hash={:#018x}",
        h.ticks, h.placed, h.fills, h.order_events, h.terminal, h.hash
    )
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

/// The stepper over `ticks` quotes: each through the tick door (`core`), or through `send` as an `Ingest::Quote` when
/// `msg` (`core-msg`), then the boundary, the mount's own bar series filed first when `series` (`core-msg-series`):
/// what [`TickProbe`] heard and the wall time from construction to drop.
#[inline(never)]
fn run_core(
    ticks: usize,
    every: u64,
    record: bool,
    msg: bool,
    series: bool,
) -> (TickHeard, Duration) {
    let out = Arc::new(Mutex::new(TickHeard::default()));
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
    // a quote is a paper book's clock only on an engine STATED paper (`CoreThread::quote_paper_books`)
    engine.set_tier(vike_model::AccountTier::Paper);
    let strategy = Box::new(TickProbe::new(&out, every, record));
    let config = CoreConfig {
        seed_cash: CASH,
        strategy: Some(mount_of(VENUE, SYMBOL, INTERVAL, strategy)),
        ..CoreConfig::default()
    };
    let mut core = CoreStepper::new(engine, Vec::new(), config, START);
    // the door's names, typed once, as a tape's are
    let symbol = Symbol::new(SYMBOL);
    let key = InstrumentKey { venue: VENUE, symbol };
    // the pair's number on the core's tick lane, asked once, as a feed's sink asks its `TickSender::pair_no`
    let lane = if msg { core.pair_no(key) } else { TickLaneNo::NONE };
    if series {
        let series = vike_model::SeriesKey::from_words(VENUE.word(), SYMBOL, INTERVAL)
            .expect("the mount's series");
        core.series(series, Arc::new(Vec::new()));
    }
    let mut g = TickGen::new();
    for i in 0..ticks {
        let quote = g.next_quote();
        let at = quote.timestamp;
        core.at(at);
        if msg {
            core.send(quote_msg(key, lane, quote));
        } else {
            core.quote(VENUE, symbol, &quote);
        }
        core.boundary();
        let next = if i + 1 < ticks { at + TICK_MS } else { i64::MAX };
        while let Some(due) = core.next_deadline().filter(|&due| due < next) {
            core.at(due);
            core.boundary();
        }
    }
    assert_eq!(core.fault(), None, "the stepped core faulted");
    drop(core.finish());
    let wall = t0.elapsed();
    let heard = std::mem::take(&mut *out.lock().expect("tick lock"));
    (heard, wall)
}

/// [`run_core`] through the stepper's TICK RUN (`CoreStepper::run_quotes`: every quote in one call, each made as the run
/// reads it), then the deadlines after the last quote: what [`TickProbe`] heard and the wall time from construction to
/// drop.
#[inline(never)]
fn run_core_run(ticks: usize, every: u64, record: bool) -> (TickHeard, Duration) {
    let out = Arc::new(Mutex::new(TickHeard::default()));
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
    // a quote is a paper book's clock only on an engine STATED paper (`CoreThread::quote_paper_books`)
    engine.set_tier(vike_model::AccountTier::Paper);
    let strategy = Box::new(TickProbe::new(&out, every, record));
    let config = CoreConfig {
        seed_cash: CASH,
        strategy: Some(mount_of(VENUE, SYMBOL, INTERVAL, strategy)),
        ..CoreConfig::default()
    };
    let mut core = CoreStepper::new(engine, Vec::new(), config, START);
    // the door's names, typed once, as a tape's are
    let symbol = Symbol::new(SYMBOL);
    let mut g = TickGen::new();
    core.run_quotes(VENUE, symbol, (0..ticks).map(|_| g.next_quote()));
    while let Some(due) = core.next_deadline().filter(|&due| due < i64::MAX) {
        core.at(due);
        core.boundary();
    }
    assert_eq!(core.fault(), None, "the stepped core faulted");
    drop(core.finish());
    let wall = t0.elapsed();
    let heard = std::mem::take(&mut *out.lock().expect("tick lock"));
    (heard, wall)
}

/// The simulator's tape of `ticks` quotes: what it is handed, read in place.
fn tape(ticks: usize) -> Vec<TickEvent> {
    let mut g = TickGen::new();
    (0..ticks).map(|_| TickEvent::Quote(g.next_quote())).collect()
}

/// Leaves a [`tape`] to the process's exit, which comes next: its per-quote drop loop is harness, not engine, and
/// took whatever block layout vike-core's size left it, inlined or not (+1 instruction a quote on `tick-sim`, F0
/// 2026-12-14).
fn leak_tape(tape: Vec<TickEvent>) {
    std::mem::forget(tape);
}

/// The simulator over `tape` (`sim`): what [`TickProbe`] heard, the closed trades and the wall time from construction
/// to drop.
#[inline(never)]
fn run_sim(tape: &[TickEvent], every: u64, record: bool) -> (TickHeard, usize, Duration) {
    let out = Arc::new(Mutex::new(TickHeard::default()));
    let config = StrategyEngineConfig {
        cash: CASH,
        equity_sampling: vike_simulator::EquitySampling::Off,
        fill_model: vike_simulator::FillModelKind::Tick,
        default_venue: Some(VENUE.word().to_string()),
        ..StrategyEngineConfig::default()
    };
    let t0 = Instant::now();
    let mut engine = StrategyEngine::new(
        vec![(SYMBOL.to_string(), Vec::new())],
        TickProbe::new(&out, every, record),
        config,
    );
    let record_out = engine.run_ticks(&[(SYMBOL.to_string(), tape)]);
    let trades = record_out.trades.len();
    drop(record_out);
    drop(engine);
    let wall = t0.elapsed();
    let heard = std::mem::take(&mut *out.lock().expect("tick lock"));
    (heard, trades, wall)
}

/// `ticks` quotes dealt in turn to `streams` symbols (`sim-streams`), [`SYMBOL`] the first, each stream in time order.
fn tapes(ticks: usize, streams: usize) -> Vec<(String, Vec<TickEvent>)> {
    let names: Vec<String> =
        (0..streams).map(|j| if j == 0 { SYMBOL.to_string() } else { format!("SYM{j}") }).collect();
    let mut out: Vec<(String, Vec<TickEvent>)> =
        names.iter().map(|name| (name.clone(), Vec::with_capacity(ticks / streams + 1))).collect();
    let symbols: Vec<Symbol> = names.iter().map(|name| Symbol::from(name.as_str())).collect();
    let mut g = TickGen::new();
    for k in 0..ticks {
        let mut quote = g.next_quote();
        quote.symbol = symbols[k % streams];
        out[k % streams].1.push(TickEvent::Quote(quote));
    }
    out
}

/// [`run_sim`] over several streams (`sim-streams`): one slot a stream, the orders on the first.
#[inline(never)]
fn run_sim_streams(tapes: &[(String, Vec<TickEvent>)], every: u64) -> (TickHeard, usize, Duration) {
    let out = Arc::new(Mutex::new(TickHeard::default()));
    let config = StrategyEngineConfig {
        cash: CASH,
        equity_sampling: vike_simulator::EquitySampling::Off,
        fill_model: vike_simulator::FillModelKind::Tick,
        default_venue: Some(VENUE.word().to_string()),
        ..StrategyEngineConfig::default()
    };
    let t0 = Instant::now();
    let slots = tapes.iter().map(|(name, _)| (name.clone(), Vec::new())).collect();
    let mut engine = StrategyEngine::new(slots, TickProbe::new(&out, every, false), config);
    // borrowed, as `run_sim` hands its tape: the one `run_ticks` instance both modes measure
    let views: Vec<(String, &[TickEvent])> =
        tapes.iter().map(|(name, t)| (name.clone(), t.as_slice())).collect();
    let record_out = engine.run_ticks(&views);
    let trades = record_out.trades.len();
    drop(record_out);
    drop(engine);
    let wall = t0.elapsed();
    let heard = std::mem::take(&mut *out.lock().expect("tick lock"));
    (heard, trades, wall)
}

/// How many of `log`'s fills keep their engine's law (`cmp`): the k-th order is placed on quote `(k + 1) · every` and
/// fills `lag` quotes later at that quote's touch, size 1, no commission.
fn law_kept(log: &[TickFill], quotes: &[(f64, f64)], every: u64, lag: u64) -> usize {
    let kept = |k: usize, &(t, side, size, price, commission): &TickFill| {
        let i = ((k as u64 + 1) * every - 1 + lag) as usize;
        let want_side = if k.is_multiple_of(2) { 1 } else { -1 };
        let want_price = quotes.get(i).map(|&(bid, ask)| if side > 0 { ask } else { bid });
        t == START + i as i64 * TICK_MS
            && side == want_side
            && f64::from_bits(size) == 1.0
            && Some(f64::from_bits(price)) == want_price
            && commission == 0
    };
    log.iter().enumerate().filter(|&(k, f)| kept(k, f)).count()
}

fn main() {
    // `cargo bench` passes `--bench`; every flag is cargo's but `--bars-only` ([`BARS_ONLY`]), the rest is
    // `[mode] [ticks] [every]`.
    if std::env::args().any(|a| a == "--bars-only") {
        BARS_ONLY.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    let args: Vec<String> = std::env::args().skip(1).filter(|a| !a.starts_with("--")).collect();
    let mode = args.first().map_or("cmp", String::as_str);
    let ticks: usize = args.get(1).map_or(DEFAULT_TICKS, |s| s.parse().expect("ticks: a count"));
    let every: u64 = args.get(2).map_or(10, |s| s.parse().expect("every: a count"));
    let wall_line = |wall: Duration| {
        let ns = wall.as_nanos() as f64 / ticks as f64;
        format!("ns_per_tick={ns:.1} wall_ms={:.1}", wall.as_secs_f64() * 1e3)
    };
    match mode {
        "gen" => {
            let mut g = TickGen::new();
            let mut sum = 0.0;
            for _ in 0..ticks {
                sum += std::hint::black_box(g.next_quote()).bid;
            }
            println!("tick_stepper mode=gen ticks={ticks} sum={sum} rss_kb={}", peak_rss_kb());
        }
        "gen-msg" => {
            let mut g = TickGen::new();
            let key = InstrumentKey { venue: VENUE, symbol: Symbol::new(SYMBOL) };
            for _ in 0..ticks {
                drop(std::hint::black_box(quote_msg(key, TickLaneNo::NONE, g.next_quote())));
            }
            println!("tick_stepper mode=gen-msg ticks={ticks} rss_kb={}", peak_rss_kb());
        }
        "gen-sim" => {
            let t = std::hint::black_box(tape(ticks));
            let rss = peak_rss_kb();
            leak_tape(t);
            println!("tick_stepper mode=gen-sim ticks={ticks} rss_kb={rss}");
        }
        "core" | "core-msg" | "core-msg-series" => {
            let (heard, wall) = if mode == "core" {
                run_core_run(ticks, every, false)
            } else {
                run_core(ticks, every, false, true, mode == "core-msg-series")
            };
            println!(
                "tick_stepper mode={mode} ticks={ticks} every={every} {} {} rss_kb={}",
                wall_line(wall),
                heard_line(&heard),
                peak_rss_kb()
            );
        }
        "sim" => {
            let t = tape(ticks);
            let (heard, trades, wall) = run_sim(&t, every, false);
            let rss = peak_rss_kb();
            leak_tape(t);
            println!(
                "tick_stepper mode=sim ticks={ticks} every={every} {} {} trades={trades} rss_kb={rss}",
                wall_line(wall),
                heard_line(&heard),
            );
        }
        "sim-streams" => {
            let streams: usize = args.get(3).map_or(4, |s| s.parse().expect("streams: a count"));
            assert!(streams > 0, "sim-streams needs a stream");
            let t = tapes(ticks, streams);
            let (heard, trades, wall) = run_sim_streams(&t, every);
            let rss = peak_rss_kb();
            drop(t);
            println!(
                "tick_stepper mode=sim-streams ticks={ticks} every={every} streams={streams} {} {} trades={trades} \
                 rss_kb={rss}",
                wall_line(wall),
                heard_line(&heard),
            );
        }
        "cmp" => {
            assert!(every > 0, "cmp needs orders: every > 0");
            let t = tape(ticks);
            let (sim, trades, _) = run_sim(&t, every, true);
            drop(t);
            let (core, _) = run_core(ticks, every, true, true, false);
            let (door, _) = run_core(ticks, every, true, false, false);
            let (run, _) = run_core_run(ticks, every, true);
            println!("tick_stepper mode=cmp-core ticks={ticks} every={every} {}", heard_line(&run));
            for (heard, door) in [(&door, "the tick door"), (&run, "the tick run")] {
                assert_eq!(
                    (
                        heard.placed,
                        heard.fills,
                        heard.order_events,
                        heard.terminal,
                        heard.hash,
                        &heard.log
                    ),
                    (
                        core.placed,
                        core.fills,
                        core.order_events,
                        core.terminal,
                        core.hash,
                        &core.log
                    ),
                    "{door} and the message door hear one run"
                );
            }
            println!(
                "tick_stepper mode=cmp-sim ticks={ticks} every={every} {} trades={trades}",
                heard_line(&sim)
            );
            println!(
                "tick_stepper mode=cmp-core-msg ticks={ticks} every={every} {}",
                heard_line(&core)
            );
            let quotes: Vec<(f64, f64)> = {
                let mut g = TickGen::new();
                (0..ticks).map(|_| g.next_quote()).map(|q| (q.bid, q.ask)).collect()
            };
            let core_kept = law_kept(&core.log, &quotes, every, 0);
            let sim_kept = law_kept(&sim.log, &quotes, every, 1);
            println!(
                "tick_stepper law: core {core_kept}/{} fills at the standing quote's touch, sim {sim_kept}/{} at the \
                 next quote's touch",
                core.log.len(),
                sim.log.len()
            );
            assert_eq!(core_kept, core.log.len(), "a core fill off its law");
            assert_eq!(sim_kept, sim.log.len(), "a simulator fill off its law");
            // every order fills on the core; the simulator's last one only when a quote follows it
            assert_eq!(core.placed, core.fills, "every core order fills");
            let last_unfilled = u64::from((ticks as u64).is_multiple_of(every));
            assert_eq!(sim.placed, sim.fills + last_unfilled, "every simulator order fills");
        }
        other => panic!(
            "mode `{other}`: one of gen, gen-msg, gen-sim, core, core-msg, core-msg-series, sim, sim-streams, cmp"
        ),
    }
}
