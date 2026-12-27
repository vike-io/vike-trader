//! **A strategy with a leg on another venue, the history stepper against the simulator** (decision 0307 as amended
//! 2026-12-13): two venues, one symbol each (binance `BTCUSDT`, bybit `ETHUSDT`, deterministic 1h bars made in memory
//! from an LCG; nothing is written to disk), one [`Spread`] mount on binance with its leg on bybit, acting on its own
//! symbol's bar on the spread of the two closes. The F0 rows `xv-sim` and `xv-core`, full and `--idle`
//! (`crates/vike-core/benches/core_stepper.sh`'s `f0`).
//!
//! In its own binary, as `tick_stepper.rs` is: the core's cross-venue run (every venue's bars of a close as ONE moment,
//! a member keyed by its own venue) is built only here, so `core_stepper`'s codegen does not move.
//!
//! - `xv-sim <steps>`: the simulator's portfolio run (`StrategyEngine::new_mounted`, the mount on both symbols; it also
//!   calls `on_bar` on the leg's slot, which the strategy ignores).
//! - `xv-core <steps>`: `vike_core::history::CoreStepper` over a binance and a bybit paper engine (no costs), both series
//!   filed in place and folded by the history run (`run`), then any deadline left.
//! - `xv-cmp <steps>`: both, ASSERTING the fills and closed trades bit-identical.
//! - `xv-gen <steps>`: the bars alone.
//! - `--idle` anywhere: [`Spread`]'s `on_bar` returns at once, so a run measures the engine's own per-step cost.
//!
//! A mode prints one line: `ns_per_bar` per STEP (one close of both venues), the counts, a hash of the fills' and
//! trades' bits (every run must print `xv-cmp`'s), the final equity and the peak RSS (`VmHWM`, Linux).
//!
//! ```sh
//! cargo bench -p vike-core --bench cross_venue_stepper -- xv-cmp 10000
//! ```

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use vike_core::CoreConfig;
use vike_core::history::CoreStepper;
use vike_core::testkit::mount_of;
use vike_execution::{Account, BalanceMode, Engine};
use vike_marketdata::Bar;
use vike_marketdata::interval::BarInterval;
use vike_model::{
    Fill, OrderBroker, OrderPlacement, RiskLimits, SeriesKey, Strategy, SymbolId, TradeClosedRow,
};
use vike_model::{InstrumentKey, Venue};
use vike_paper::ExecutionClientPaper;
use vike_risk::RiskGate;
use vike_simulator::{StrategyEngine, StrategyEngineConfig, StrategyEngineMount};

const OWN: &str = "BTCUSDT";
const LEG: &str = "ETHUSDT";
const HOUR: i64 = 3_600_000;
/// 2020-01-01T00:00Z, the first bar's open.
const START: i64 = 1_577_836_800_000;
const CASH: f64 = 100_000.0;
const DEFAULT_STEPS: usize = 10_000;

/// What the strategy heard, on either engine.
#[derive(Default)]
struct Heard {
    fills: Vec<Fill>,
    trades: Vec<TradeClosedRow>,
}

/// Long 1 of its own symbol while its close less its leg's last close is above that spread's EMA, short 1 below, from
/// its tenth own bar on, each reversing the other at market; a bar of another symbol is ignored. With `idle`, nothing.
struct Spread {
    ema: f64,
    seen: usize,
    side: i32,
    idle: bool,
    heard: Arc<Mutex<Heard>>,
}

impl Spread {
    fn new(heard: &Arc<Mutex<Heard>>, idle: bool) -> Self {
        Spread { ema: 0.0, seen: 0, side: 0, idle, heard: Arc::clone(heard) }
    }
}

impl<B: OrderBroker> Strategy<B> for Spread {
    fn on_bar(&mut self, broker: &mut B, bar: &Bar) {
        if self.idle || bar.symbol.and_then(|s| broker.symbol_id(s)) != Some(SymbolId::OWN) {
            return;
        }
        let Some(leg) = broker.bars(SymbolId::from_index(1)).last() else { return };
        let spread = bar.close - leg.close;
        self.ema = if self.seen == 0 { spread } else { self.ema + 0.2 * (spread - self.ema) };
        self.seen += 1;
        let side = if spread > self.ema { 1 } else { -1 };
        if self.seen < 10 || side == self.side {
            return;
        }
        let qty = if self.side == 0 { 1.0 } else { 2.0 };
        self.side = side;
        broker.place(SymbolId::OWN, "", side, qty, OrderPlacement::Market, false);
    }
    fn on_fill(&mut self, broker: &mut B, fill: &Fill) {
        let mut heard = self.heard.lock().expect("spread lock");
        heard.fills.push(fill.clone());
        let booked = heard.trades.len();
        if let Some(rows) = broker.closed_trades() {
            heard.trades.extend_from_slice(&rows[booked..]);
        }
    }
}

/// `n` 1h bars of `symbol` from [`START`]: a price pulled to `anchor` with relative LCG noise of its own `seed` (no
/// transcendental, so every platform makes the same bits), a wick each side.
#[inline(never)]
fn walk(n: usize, symbol: &str, anchor: f64, seed: u64) -> Vec<Bar> {
    let mut state = seed;
    let mut noise = move || {
        state =
            state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (state >> 11) as f64 / (1u64 << 53) as f64 - 0.5
    };
    let mut price = anchor;
    let symbol = Some(vike_marketdata::Symbol::new(symbol));
    (0..n)
        .map(|k| {
            let open = price;
            price += 0.05 * (anchor - price) + 0.02 * price * noise();
            let (high, low) = (open.max(price) * 1.001, open.min(price) / 1.001);
            Bar { symbol, ..Bar::ohlcv(START + k as i64 * HOUR, open, high, low, price, 10.0) }
        })
        .collect()
}

/// Both venues' bars of `n` steps.
fn both(n: usize) -> (Vec<Bar>, Vec<Bar>) {
    (walk(n, OWN, 30_000.0, 0x2545_f491_4f6c_dd1d), walk(n, LEG, 2_000.0, 0x9e37_79b9_7f4a_7c15))
}

/// The simulator's portfolio run: (final equity, wall time from construction to drop).
#[inline(never)]
fn run_sim(own: Vec<Bar>, leg: Vec<Bar>, heard: &Arc<Mutex<Heard>>, idle: bool) -> (f64, Duration) {
    let config = StrategyEngineConfig { cash: CASH, ..StrategyEngineConfig::default() };
    let t0 = Instant::now();
    let mount = StrategyEngineMount {
        strategy: Box::new(Spread::new(heard, idle)),
        symbols: vec![OWN.to_string(), LEG.to_string()],
        budget: None,
    };
    let mut engine = StrategyEngine::new_mounted(
        vec![(OWN.to_string(), own), (LEG.to_string(), leg)],
        vec![mount],
        config,
    );
    let equity = engine.run().final_equity;
    drop(engine);
    (equity, t0.elapsed())
}

/// A stated `paper` engine of `venue` on `symbol`'s book, no costs, its fills read from the engine (decision 0310).
fn paper(venue: Venue, symbol: &str) -> Engine<ExecutionClientPaper> {
    let mut engine = Engine::new(
        Account::new(1.0, venue, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        ExecutionClientPaper::new(venue, symbol, 0.0, 0.0, 0.0)
            .without_fill_capture()
            .answering_typed(),
        venue,
        symbol,
    );
    engine.set_tier(vike_model::AccountTier::Paper);
    engine
}

/// The stepper's cross-venue run: (published final equity, wall time from construction to drop).
#[inline(never)]
fn run_core(
    own: Vec<Bar>,
    leg: Vec<Bar>,
    heard: &Arc<Mutex<Heard>>,
    idle: bool,
) -> (f64, Duration) {
    let t0 = Instant::now();
    let mut mount = mount_of(Venue::Binance, OWN, "1h", Box::new(Spread::new(heard, idle)));
    mount.symbols = vec![vike_core::MountLeg::at(LEG, Venue::Bybit)];
    let config = CoreConfig { seed_cash: CASH, strategy: Some(mount), ..CoreConfig::default() };
    let extras = vec![(CASH, paper(Venue::Bybit, LEG))];
    let mut core = CoreStepper::new(paper(Venue::Binance, OWN), extras, config, START);
    let interval = BarInterval::from_word("1h").expect("a bar interval");
    let key = |venue, symbol| SeriesKey { instrument: InstrumentKey::new(venue, symbol), interval };
    let own = core.series(key(Venue::Binance, OWN), Arc::new(own));
    let leg = core.series(key(Venue::Bybit, LEG), Arc::new(leg));
    core.run(&[own, leg]);
    while let Some(due) = core.next_deadline().filter(|&due| due < i64::MAX) {
        core.at(due);
        core.boundary();
    }
    assert_eq!(core.fault(), None, "the stepped core faulted");
    let snapshot = core.finish();
    let equity = snapshot.portfolio.equity;
    drop(snapshot);
    (equity, t0.elapsed())
}

/// A fill by its bits: time, side, size, price, commission, maker.
fn fill_bits(f: &Fill) -> [u64; 6] {
    [
        f.timestamp as u64,
        f.side as u64,
        f.size.to_bits(),
        f.price.to_bits(),
        f.commission.to_bits(),
        u64::from(f.is_maker),
    ]
}

/// A closed trade by every number's bits, beside its symbol.
fn trade_bits(t: &TradeClosedRow) -> (&str, [u64; 11]) {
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
    (t.symbol.as_str(), numbers)
}

/// FNV-1a over the bits of every fill and trade: equal heard streams, equal hash.
fn hash_of(heard: &Heard) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut eat = |bytes: &[u8]| {
        for b in bytes {
            h = (h ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    for f in &heard.fills {
        fill_bits(f).iter().for_each(|w| eat(&w.to_le_bytes()));
    }
    for t in &heard.trades {
        let (symbol, numbers) = trade_bits(t);
        eat(symbol.as_bytes());
        numbers.iter().for_each(|w| eat(&w.to_le_bytes()));
    }
    h
}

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

/// One engine's run (`sim` or `core`) over `n` steps: what it heard, its line printed.
fn measure(engine: &str, n: usize, idle: bool) -> Heard {
    let (own, leg) = both(n);
    let heard = Arc::new(Mutex::new(Heard::default()));
    let (equity, wall) = match engine {
        "sim" => run_sim(own, leg, &heard, idle),
        _ => run_core(own, leg, &heard, idle),
    };
    let heard = Arc::into_inner(heard).expect("the engine is dropped").into_inner().expect("lock");
    println!(
        "core_stepper mode=xv-{engine} bars={n} ns_per_bar={:.1} wall_ms={:.1} fills={} trades={} hash={:#018x} \
         equity={equity} equity_bits={:#018x} rss_kb={}",
        wall.as_nanos() as f64 / n.max(1) as f64,
        wall.as_secs_f64() * 1e3,
        heard.fills.len(),
        heard.trades.len(),
        hash_of(&heard),
        equity.to_bits(),
        peak_rss_kb(),
    );
    heard
}

fn main() {
    // `cargo bench` passes `--bench`; every flag is cargo's or `--idle`, the rest is `[mode] [steps]`.
    let args: Vec<String> = std::env::args().skip(1).filter(|a| !a.starts_with("--")).collect();
    let idle = std::env::args().any(|a| a == "--idle");
    let mode = args.first().map_or("xv-cmp", String::as_str);
    let n: usize = args.get(1).map_or(DEFAULT_STEPS, |s| s.parse().expect("steps: a count"));
    match mode {
        "xv-gen" => {
            let (own, leg) = both(n);
            println!(
                "core_stepper mode=xv-gen bars={n} last_close={} {} rss_kb={}",
                own[n - 1].close,
                leg[n - 1].close,
                peak_rss_kb()
            );
        }
        "xv-sim" => drop(measure("sim", n, idle)),
        "xv-core" => drop(measure("core", n, idle)),
        "xv-cmp" => {
            let (a, b) = (measure("sim", n, false), measure("core", n, false));
            assert!(
                a.fills.len() > 10,
                "the comparison needs real trading: {} fills",
                a.fills.len()
            );
            assert_eq!(a.fills.len(), b.fills.len(), "fill count");
            for (i, (x, y)) in a.fills.iter().zip(&b.fills).enumerate() {
                assert_eq!(fill_bits(x), fill_bits(y), "fill[{i}]");
            }
            assert_eq!(a.trades.len(), b.trades.len(), "closed-trade count");
            for (i, (x, y)) in a.trades.iter().zip(&b.trades).enumerate() {
                assert_eq!(trade_bits(x), trade_bits(y), "trade[{i}]");
            }
            println!(
                "core_stepper parity: {} fills and {} closed trades bit-identical, a leg on another venue",
                a.fills.len(),
                a.trades.len()
            );
        }
        other => panic!("mode `{other}`: one of xv-gen, xv-sim, xv-core, xv-cmp"),
    }
}
