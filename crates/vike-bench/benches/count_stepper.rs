//! **The simulator over a TRADE-COUNT series** (`"60t"`, decision 0315): one symbol's synthetic trades made in memory
//! (an LCG and a price that returns to 30 000, one trade every 50 ms, every 97th starting a burst of five in one
//! millisecond; nothing is written to disk), folded by the one law (`vike_marketdata::TradeCountFold`) into `60t` bars
//! and their closes, and run by `StrategyEngine::run_counted` with [`Flip`], which reverses a position of 1 every 20th
//! bar. The F0 row `sim-count` (`crates/vike-bench/benches/core_stepper.sh`'s `f0`), a baseline until the core takes
//! count bars.
//!
//! In its own binary, as the tick twin is (`crates/vike-bench/benches/tick_stepper.rs`): the count loop is a second
//! caller of every step helper, and beside `core_stepper`'s `sim` it moved what LLVM inlined into that row's time loop.
//!
//! - `sim-count <trades>`: the run (its line's `trades=`; `bars=` the bars the fold made).
//! - `--idle` anywhere: `Flip` places nothing, so the run measures the engine's own per-bar cost.
//!
//! A mode prints one line: `ns_per_bar` (construction to drop, the fold excluded), the counts, a hash of the fills'
//! bits, the final equity and the peak RSS (`VmHWM`, Linux).
//!
//! ```sh
//! cargo bench -p vike-bench --bench count_stepper -- sim-count 1000000
//! ```

use std::time::Instant;

use vike_marketdata::{Bar, BarSeriesShared, Symbol, TickTrade, TradeCountFold};
use vike_model::SymbolId;
use vike_model::{Fill, OrderBroker, OrderPlacement, Strategy};
use vike_simulator::{OrderBrokerSimulator, StrategyEngine, StrategyEngineConfig};

const SYMBOL: &str = "BTCUSDT";
/// 2020-01-01T00:00Z, the first trade's time.
const START: i64 = 1_577_836_800_000;
const SEED: u64 = 0x2545_f491_4f6c_dd1d;
const DEFAULT_TRADES: usize = 1_000_000;

/// `n` trades folded into `60t` bars and their closes (the module doc).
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
    // `cargo bench` passes `--bench`; every flag is cargo's or `--idle`, the rest is `[mode] [trades]`.
    let args: Vec<String> = std::env::args().skip(1).filter(|a| !a.starts_with("--")).collect();
    let idle = std::env::args().any(|a| a == "--idle");
    let mode = args.first().map_or("sim-count", String::as_str);
    assert_eq!(mode, "sim-count", "mode `{mode}`: this bench has one, sim-count");
    let n: usize = args.get(1).map_or(DEFAULT_TRADES, |s| s.parse().expect("trades: a count"));
    let (bars, closes) = count_bars(n);
    let n_bars = bars.len();
    let config = StrategyEngineConfig { cash: 100_000.0, ..StrategyEngineConfig::default() };
    let t0 = Instant::now();
    let mut engine = StrategyEngine::new_shared(
        vec![(SYMBOL.to_string(), BarSeriesShared::counted(bars, closes))],
        Flip { idle, bars: 0, fills: Vec::new() },
        config,
    );
    let equity = engine.run_counted().final_equity;
    let fills = std::mem::take(&mut engine.strategy.fills);
    drop(engine);
    let wall = t0.elapsed();
    println!(
        "core_stepper mode=sim-count trades={n} bars={n_bars} ns_per_bar={:.1} wall_ms={:.1} fills={} hash={:#018x} \
         equity={equity} equity_bits={:#018x} rss_kb={}",
        wall.as_nanos() as f64 / n_bars.max(1) as f64,
        wall.as_secs_f64() * 1e3,
        fills.len(),
        hash_of(&fills),
        equity.to_bits(),
        peak_rss_kb(),
    );
}
