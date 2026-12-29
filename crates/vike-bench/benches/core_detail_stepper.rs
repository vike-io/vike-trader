//! **The history stepper over a DETAIL TAPE** (a backtest's `data.detail_interval` on the core):
//! `crates/vike-bench/benches/detail_stepper.rs`'s bars and tape (the same LCG, price and times, made here again; nothing
//! is written to disk), filed as `vike_core::history::CoreStepper` files them for a backtest
//! (`crates/vike-backtest/src/run/core_route.rs`'s `drive`): the 1h bars the mount's series, the 15m tape a second series
//! of its symbol beside it, whose bars then judge the paper book (`vike_fills::main_series`, the smallest-tf rule; an
//! hour the tape left out is judged by its 1h bar once four quarters are missed). Run by `CoreStepper::run` (the route's
//! `run_sampled` with no sink: one loop, `run_book_moments` for a run beside another interval of its symbol) with
//! [`Flip`], which reverses a position of 1 every 20th bar, on the engine `core_count_stepper`'s `core-count` runs (an
//! account over a paper book with no costs), then any deadline left and every mount's `on_stop`, as the route ends its
//! run. The F0 row `core-detail` (`crates/vike-bench/benches/core_stepper.sh`'s `f0`), the twin of `sim-detail`.
//!
//! In its own binary, as the count twin is (`crates/vike-bench/benches/core_count_stepper.rs`): beside
//! `detail_stepper`'s simulator the core's code would move `sim-detail`.
//!
//! - `core-detail <bars>`: the run (its line's `bars=` the hours, `tape=` the quarters).
//! - `--idle` anywhere: `Flip` places nothing, so the run measures the engine's own per-bar cost.
//!
//! A mode prints one line: `ns_per_bar` (construction to finish, the bars and the tape made before), the counts, a hash
//! of the fills' bits, the final equity and the peak RSS (`VmHWM`, Linux).
//!
//! ```sh
//! cargo bench -p vike-bench --bench core_detail_stepper -- core-detail 100000
//! ```

use std::sync::{Arc, Mutex};
use std::time::Instant;

use vike_bench::mount_of;
use vike_core::CoreConfig;
use vike_core::history::CoreStepper;
use vike_execution::{Account, BalanceMode, Engine};
use vike_marketdata::Bar;
use vike_model::{
    Fill, OrderBroker, OrderPlacement, RiskLimits, SeriesKey, Strategy, SymbolId, Venue,
};
use vike_paper::ExecutionClientPaper;
use vike_risk::RiskGate;

const VENUE: Venue = Venue::Sim;
const SYMBOL: &str = "BTCUSDT";
const CASH: f64 = 100_000.0;
const HOUR: i64 = 3_600_000;
/// 2020-01-01T00:00Z, the first bar's open.
const START: i64 = 1_577_836_800_000;
const SEED: u64 = 0x2545_f491_4f6c_dd1d;
const DEFAULT_BARS: usize = 100_000;

/// `n` 1h bars and their 15m detail tape: `detail_stepper.rs`'s `bars_and_tape`, the same bars.
#[inline(never)]
fn bars_and_tape(n: usize) -> (Vec<Bar>, Vec<Bar>) {
    let mut state: u64 = SEED;
    let mut noise = move || {
        state =
            state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (state >> 11) as f64 / (1u64 << 53) as f64 - 0.5
    };
    let anchor = 30_000.0;
    let mut price: f64 = anchor;
    let bar = |timestamp, open: f64, close: f64, high: f64, low: f64, volume| Bar {
        timestamp,
        open,
        high,
        low,
        close,
        volume,
        symbol: None,
    };
    let (mut bars, mut tape) = (Vec::with_capacity(n), Vec::with_capacity(4 * n));
    for i in 0..n {
        let open = price;
        price += 0.02 * (anchor - price) + 0.02 * price * noise();
        let close = price;
        let wick = 1.0 + 0.004 * (noise() + 0.5);
        let (high, low) = (open.max(close) * wick, open.min(close) / wick);
        let volume = 10.0 + 10.0 * (noise() + 0.5);
        let timestamp = START + i as i64 * HOUR;
        bars.push(bar(timestamp, open, close, high, low, volume));
        if i % 50 == 49 {
            continue;
        }
        // the path: the open, the nearer extreme, halfway, the farther extreme, the close
        let (near, far) = if close >= open { (low, high) } else { (high, low) };
        let path = [open, near, (near + far) / 2.0, far, close];
        for (k, leg) in path.windows(2).enumerate() {
            let (a, b) = (leg[0], leg[1]);
            let ts = timestamp + k as i64 * HOUR / 4;
            tape.push(bar(ts, a, b, a.max(b), a.min(b), volume / 4.0));
        }
    }
    (bars, tape)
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

/// The stepper over `bars` and `tape` (the module doc): the published final equity and the fills.
#[inline(never)]
fn run_core(bars: Vec<Bar>, tape: Vec<Bar>, idle: bool) -> (f64, Vec<Fill>) {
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
        strategy: Some(mount_of(VENUE, SYMBOL, "1h", Box::new(flip))),
        ..CoreConfig::default()
    };
    let mut core = CoreStepper::new(engine, Vec::new(), config, START);
    let key =
        |interval| SeriesKey::from_words(VENUE.word(), SYMBOL, interval).expect("roster words");
    let ids = [core.series(key("1h"), Arc::new(bars)), core.series(key("15m"), Arc::new(tape))];
    core.run(&ids);
    while let Some(due) = core.next_deadline().filter(|&due| due < i64::MAX) {
        core.at(due);
        core.boundary();
    }
    core.stop_mounts();
    assert_eq!(core.fault(), None, "the stepped core faulted");
    let equity = core.finish().portfolio.equity;
    let fills = std::mem::take(&mut *kept.lock().expect("the run's fills"));
    (equity, fills)
}

/// FNV-1a over each fill's time, side, size and price bits (`detail_stepper.rs`'s).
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
    // `cargo bench` passes `--bench`; every flag is cargo's or `--idle`, the rest is `[mode] [bars]`.
    let args: Vec<String> = std::env::args().skip(1).filter(|a| !a.starts_with("--")).collect();
    let idle = std::env::args().any(|a| a == "--idle");
    let mode = args.first().map_or("core-detail", String::as_str);
    assert_eq!(mode, "core-detail", "mode `{mode}`: this bench has one, core-detail");
    let n: usize = args.get(1).map_or(DEFAULT_BARS, |s| s.parse().expect("bars: a count"));
    let (bars, tape) = bars_and_tape(n);
    let n_tape = tape.len();
    let t0 = Instant::now();
    let (equity, fills) = run_core(bars, tape, idle);
    let wall = t0.elapsed();
    println!(
        "core_stepper mode=core-detail bars={n} tape={n_tape} ns_per_bar={:.1} wall_ms={:.1} fills={} hash={:#018x} \
         equity={equity} equity_bits={:#018x} rss_kb={}",
        wall.as_nanos() as f64 / n.max(1) as f64,
        wall.as_secs_f64() * 1e3,
        fills.len(),
        hash_of(&fills),
        equity.to_bits(),
        peak_rss_kb(),
    );
}
