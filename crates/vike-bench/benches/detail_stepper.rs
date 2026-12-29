//! **The simulator over a DETAIL TAPE** (`StrategyEngineConfig::granular_by_symbol`, its bar length stated in
//! `granular_interval_ms`): one symbol's 1h bars made in memory (an LCG and a price that returns to 30 000; nothing is
//! written to disk), each walked in four 15m bars along its path, every 50th hour's quarters left out. Such an hour's
//! step asks the owner's main-series rule (`vike_fills::main_series::run_bar_judges`, at construction): four quarters
//! missed, the tape is awake, and the hour's bar is data only. Run by `StrategyEngine::run` with [`Flip`], which
//! reverses a position of 1 every 20th bar. The F0 row `sim-detail` (`crates/vike-bench/benches/core_stepper.sh`'s
//! `f0`): what a backtest whose strategy reads a shorter input of its own symbol pays.
//!
//! In its own binary, as the count twin is (`crates/vike-bench/benches/count_stepper.rs`): a second caller of the run
//! beside `core_stepper`'s `sim` would move what LLVM inlines into that row's loop.
//!
//! - `sim-detail <bars>`: the run (its line's `bars=` the hours, `tape=` the quarters).
//! - `--idle` anywhere: `Flip` places nothing, so the run measures the engine's own per-bar cost.
//!
//! A mode prints one line: `ns_per_bar` (construction to drop, the bars and the tape made before), the counts, a hash
//! of the fills' bits, the final equity and the peak RSS (`VmHWM`, Linux).
//!
//! ```sh
//! cargo bench -p vike-bench --bench detail_stepper -- sim-detail 100000
//! ```

use std::time::Instant;

use vike_marketdata::Bar;
use vike_model::{Fill, OrderBroker, OrderPlacement, Strategy, SymbolId};
use vike_simulator::{Inputs, OrderBrokerSimulator, StrategyEngine, StrategyEngineConfig};

const SYMBOL: &str = "BTCUSDT";
const HOUR: i64 = 3_600_000;
/// 2020-01-01T00:00Z, the first bar's open.
const START: i64 = 1_577_836_800_000;
const SEED: u64 = 0x2545_f491_4f6c_dd1d;
const DEFAULT_BARS: usize = 100_000;

/// `n` 1h bars and their 15m detail tape (the module doc).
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

/// Reverses a position of 1 every 20th bar (long first), or places nothing when `idle`; keeps every fill.
struct Flip {
    idle: bool,
    bars: usize,
    fills: Vec<Fill>,
}

impl Strategy<OrderBrokerSimulator> for Flip {
    fn on_bar(&mut self, b: &mut OrderBrokerSimulator, _bar: &Bar) {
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
    fn on_fill(&mut self, _b: &mut OrderBrokerSimulator, fill: &Fill) {
        self.fills.push(fill.clone());
    }
}

/// FNV-1a over each fill's time, side, size and price bits.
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
    let mode = args.first().map_or("sim-detail", String::as_str);
    assert_eq!(mode, "sim-detail", "mode `{mode}`: this bench has one, sim-detail");
    let n: usize = args.get(1).map_or(DEFAULT_BARS, |s| s.parse().expect("bars: a count"));
    let (bars, tape) = bars_and_tape(n);
    let n_tape = tape.len();
    let config = StrategyEngineConfig {
        cash: 100_000.0,
        granular_by_symbol: vec![(SYMBOL.to_string(), tape)],
        granular_interval_ms: HOUR / 4,
        inputs: Inputs { bar_ms: HOUR, series: Vec::new() },
        ..StrategyEngineConfig::default()
    };
    let t0 = Instant::now();
    let mut engine = StrategyEngine::new(
        vec![(SYMBOL.to_string(), bars)],
        Flip { idle, bars: 0, fills: Vec::new() },
        config,
    );
    let equity = engine.run().final_equity;
    let fills = std::mem::take(&mut engine.strategy.fills);
    drop(engine);
    let wall = t0.elapsed();
    println!(
        "core_stepper mode=sim-detail bars={n} tape={n_tape} ns_per_bar={:.1} wall_ms={:.1} fills={} hash={:#018x} \
         equity={equity} equity_bits={:#018x} rss_kb={}",
        wall.as_nanos() as f64 / n.max(1) as f64,
        wall.as_secs_f64() * 1e3,
        fills.len(),
        hash_of(&fills),
        equity.to_bits(),
        peak_rss_kb(),
    );
}
