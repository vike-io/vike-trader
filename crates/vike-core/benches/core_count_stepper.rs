//! **The history stepper over a TRADE-COUNT series** (`"60t"`, decision 0315): `crates/vike-core/benches/count_stepper.rs`'s
//! tape (the same LCG, price and times, made here again; nothing is written to disk), folded by the one law
//! (`vike_marketdata::TradeCountFold`) into `60t` bars and their closes, and run by `vike_core::history::CoreStepper`'s
//! count run with [`Flip`], which reverses a position of 1 every 20th bar: the engine `core_stepper`'s `core` runs (an
//! account over a paper book with no costs), a mount on `60t`, the series filed once with its closes
//! (`CoreStepper::count_series`) and run to its end in one call (`CoreStepper::count_run`: each bar at its close, as
//! `at(close)`, `count_moment`, `boundary()` and any deadline before the next close fold it), then any deadline left.
//! Its line's fills, hash and equity are `count_stepper`'s `sim-count` line's. The F0 row `core-count`
//! (`crates/vike-core/benches/core_stepper.sh`'s `f0`).
//!
//! In its own binary: the count run (the `COUNT` copy of the history run's body, `CoreStepper::count_run`) is built
//! only here, kept away from `core_stepper`'s `core`, and beside `count_stepper`'s simulator the core's code moved
//! `sim-count`.
//!
//! - `core-count <trades>`: the run (its line's `trades=`; `bars=` the bars the fold made).
//! - `--idle` anywhere: `Flip` places nothing, so the run measures the engine's own per-bar cost.
//!
//! ```sh
//! cargo bench -p vike-core --bench core_count_stepper -- core-count 1000000
//! ```

use std::sync::{Arc, Mutex};
use std::time::Instant;

use vike_core::CoreConfig;
use vike_core::history::CoreStepper;
use vike_core::testkit::mount_of;
use vike_execution::{Account, BalanceMode, Engine};
use vike_marketdata::{Bar, Symbol, TickTrade, TradeCountFold};
use vike_model::SymbolId;
use vike_model::{Fill, OrderBroker, OrderPlacement, RiskLimits, Strategy, Venue};
use vike_paper::ExecutionClientPaper;
use vike_risk::RiskGate;

const VENUE: Venue = Venue::Sim;
const SYMBOL: &str = "BTCUSDT";
const INTERVAL: &str = "60t";
const CASH: f64 = 100_000.0;
/// 2020-01-01T00:00Z, the first trade's time.
const START: i64 = 1_577_836_800_000;
const SEED: u64 = 0x2545_f491_4f6c_dd1d;
const DEFAULT_TRADES: usize = 1_000_000;

/// `n` trades folded into `60t` bars and their closes: `count_stepper.rs`'s `count_bars`, the same tape.
#[inline(never)]
fn count_bars(n: usize) -> (Vec<Bar>, Vec<i64>) {
    let mut state: u64 = SEED;
    let mut noise = move || {
        state =
            state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (state >> 11) as f64 / (1u64 << 53) as f64 - 0.5
    };
    let anchor = 30_000.0;
    let (mut price, mut timestamp): (f64, i64) = (anchor, START);
    let trades: Vec<TickTrade> = (0..n)
        .map(|i| {
            price += 0.002 * (anchor - price) + 0.002 * price * noise();
            if i % 97 >= 5 {
                timestamp += 50;
            }
            TickTrade {
                timestamp,
                local_timestamp: 0,
                price,
                size: 0.01 + 0.1 * (noise() + 0.5),
                is_buyer_maker: false,
                symbol: Symbol::default(),
            }
        })
        .collect();
    TradeCountFold::from_trades(&trades, 60, 0)
}

/// Reverses a position of 1 every 20th bar (long first), or places nothing when `idle`; its fills go back to the run
/// when the core drops it (the mount owns its strategy).
struct Flip {
    idle: bool,
    bars: usize,
    fills: Vec<Fill>,
    kept: Arc<Mutex<Vec<Fill>>>,
}

impl<B: OrderBroker> Strategy<B> for Flip {
    fn on_bar(&mut self, b: &mut B, _bar: &Bar) {
        if self.idle {
            return;
        }
        self.bars += 1;
        if self.bars.is_multiple_of(20) {
            let side = if (self.bars / 20) % 2 == 1 { 1 } else { -1 };
            let size = if self.bars == 20 { 1.0 } else { 2.0 };
            b.place(SymbolId::OWN, "flip", side, size, OrderPlacement::Market, false);
        }
    }
    fn on_fill(&mut self, _b: &mut B, fill: &Fill) {
        self.fills.push(fill.clone());
    }
}

impl Drop for Flip {
    fn drop(&mut self) {
        if let Ok(mut kept) = self.kept.lock() {
            *kept = std::mem::take(&mut self.fills);
        }
    }
}

/// The stepper over `bars` and `closes` (the module doc): the published final equity and the fills.
#[inline(never)]
fn run_core(bars: Vec<Bar>, closes: Vec<i64>, idle: bool) -> (f64, Vec<Fill>) {
    let kept = Arc::default();
    let engine = Engine::new(
        Account::new(1.0, VENUE, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        ExecutionClientPaper::new(VENUE, SYMBOL, 0.0, 0.0, 0.0)
            .without_fill_capture()
            .answering_typed(),
        VENUE,
        SYMBOL,
    );
    let flip = Flip { idle, bars: 0, fills: Vec::new(), kept: Arc::clone(&kept) };
    let config = CoreConfig {
        seed_cash: CASH,
        strategy: Some(mount_of(VENUE, SYMBOL, INTERVAL, Box::new(flip))),
        ..CoreConfig::default()
    };
    let mut core = CoreStepper::new(engine, Vec::new(), config, START);
    let closes = Arc::new(closes);
    let key =
        vike_model::SeriesKey::from_words(VENUE.word(), SYMBOL, INTERVAL).expect("roster words");
    let id = core.count_series(key, Arc::new(bars), closes);
    core.count_run(&id);
    while let Some(due) = core.next_deadline() {
        core.at(due);
        core.boundary();
    }
    assert_eq!(core.fault(), None, "the stepped core faulted");
    let equity = core.finish().portfolio.equity;
    let fills = std::mem::take(&mut *kept.lock().expect("the run's fills"));
    (equity, fills)
}

/// FNV-1a over each fill's time, side, size and price bits (`count_stepper.rs`'s).
fn hash_of(fills: &[Fill]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for f in fills {
        for w in [f.timestamp as u64, f.side as u64, f.size.to_bits(), f.price.to_bits()] {
            for b in w.to_le_bytes() {
                h = (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
            }
        }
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

fn main() {
    // `cargo bench` passes `--bench`; every flag is cargo's or `--idle`, the rest is `[mode] [trades]`.
    let args: Vec<String> = std::env::args().skip(1).filter(|a| !a.starts_with("--")).collect();
    let idle = std::env::args().any(|a| a == "--idle");
    let mode = args.first().map_or("core-count", String::as_str);
    assert_eq!(mode, "core-count", "mode `{mode}`: this bench has one, core-count");
    let n: usize = args.get(1).map_or(DEFAULT_TRADES, |s| s.parse().expect("trades: a count"));
    let (bars, closes) = count_bars(n);
    let n_bars = bars.len();
    let t0 = Instant::now();
    let (equity, fills) = run_core(bars, closes, idle);
    let wall = t0.elapsed();
    println!(
        "core_stepper mode=core-count trades={n} bars={n_bars} ns_per_bar={:.1} wall_ms={:.1} fills={} hash={:#018x} \
         equity={equity} equity_bits={:#018x} rss_kb={}",
        wall.as_nanos() as f64 / n_bars.max(1) as f64,
        wall.as_secs_f64() * 1e3,
        fills.len(),
        hash_of(&fills),
        equity.to_bits(),
        peak_rss_kb(),
    );
}
