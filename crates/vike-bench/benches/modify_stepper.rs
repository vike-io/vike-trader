//! **The simulator at MODIFY cadence**: one symbol's 1h bars made in memory (`detail_stepper.rs`'s LCG and price, which
//! returns to 30 000; nothing is written to disk), run by `StrategyEngine::run` with [`Restate`], which holds a long of 1
//! and RESTATES its one resting exit leg on every bar it holds it (a modify a bar, the shape a `vike_tactics` rule's exit
//! legs take: `Tactics::place` modifies a resting leg whenever it is stated again). The leg is a sell limit 1.2% over
//! the bar's close in one cycle and a sell stop 1.2% under it in the next, so it rests about 40 bars a cycle and then
//! fills at the price its last modify gave it. The F0 row `sim-modify` (`crates/vike-bench/benches/core_stepper.sh`'s
//! `f0`), the twin of `core-modify` (`crates/vike-bench/benches/core_modify_stepper.rs`), whose line it prints bit for
//! bit.
//!
//! In its own binary, as the count twin is (`crates/vike-bench/benches/count_stepper.rs`): a second caller of the run
//! beside `core_stepper`'s `sim` would move what LLVM inlines into that row's loop.
//!
//! - `sim-modify <bars>`: the run (its line's `modifies=` the modifies sent).
//! - `--idle` anywhere: `Restate` places nothing, so the run measures the engine's own per-bar cost.
//!
//! A mode prints one line: `ns_per_bar` (construction to drop, the bars made before), the counts, a hash of the fills'
//! bits, the final equity and the peak RSS (`VmHWM`, Linux).
//!
//! ```sh
//! cargo bench -p vike-bench --bench modify_stepper -- sim-modify 100000
//! ```

use std::time::Instant;

use vike_marketdata::Bar;
use vike_model::{Fill, OrderBroker, OrderPlacement, OrderStrategyId, Strategy, SymbolId};
use vike_simulator::{StrategyEngine, StrategyEngineConfig};

const SYMBOL: &str = "BTCUSDT";
const HOUR: i64 = 3_600_000;
/// 2020-01-01T00:00Z, the first bar's open.
const START: i64 = 1_577_836_800_000;
const SEED: u64 = 0x2545_f491_4f6c_dd1d;
const DEFAULT_BARS: usize = 100_000;
/// How far from the bar's close the exit leg is restated: about one fill in 40 held bars.
const AWAY: f64 = 0.012;

/// `n` 1h bars: `detail_stepper.rs`'s, without the tape.
#[inline(never)]
fn bars(n: usize) -> Vec<Bar> {
    let mut state: u64 = SEED;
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

/// Buys 1 at market when flat, then rests a reduce-only exit of 1 and restates it at every bar it holds the long (the
/// module doc), or places nothing when `idle`.
struct Restate {
    idle: bool,
    held: f64,
    entering: bool,
    exit: Option<OrderStrategyId>,
    cycle: usize,
    modifies: usize,
    fills: Vec<Fill>,
}

impl Restate {
    /// The exit leg of this cycle at `close`: a limit over it, or a stop under it, with the modify's two prices.
    fn leg(&self, close: f64) -> (OrderPlacement, Option<f64>, Option<f64>) {
        if self.cycle.is_multiple_of(2) {
            let price = close * (1.0 + AWAY);
            (OrderPlacement::Limit { price }, Some(price), None)
        } else {
            let trigger = close * (1.0 - AWAY);
            (OrderPlacement::Stop { trigger }, None, Some(trigger))
        }
    }
}

impl<B: OrderBroker> Strategy<B> for Restate {
    /// What a tactics file hears (`vike_tactics::RuleRun`'s `hears`): fills and order ends, no tick and no order
    /// update, so each engine builds the modify's acknowledgement for nobody, as on a real run.
    fn hears(&self) -> vike_model::StrategyHears {
        use vike_model::StrategyHears as H;
        H::ALL.without(
            H::TICKS.with(H::MARKS).with(H::REFERENCE_QUOTES).with(H::FLOW).with(H::ORDER_UPDATES),
        )
    }
    fn on_bar(&mut self, b: &mut B, bar: &Bar) {
        if self.idle {
            return;
        }
        if self.held == 0.0 {
            if !self.entering {
                b.place(SymbolId::OWN, "entry", 1, 1.0, OrderPlacement::Market, false);
                self.entering = true;
            }
            return;
        }
        let (placement, price, trigger) = self.leg(bar.close);
        match self.exit {
            None => self.exit = Some(b.place(SymbolId::OWN, "exit", -1, 1.0, placement, true)),
            Some(id) => {
                b.modify(id, Some(1.0), price, trigger);
                self.modifies += 1;
            }
        }
    }
    fn on_fill(&mut self, _b: &mut B, fill: &Fill) {
        self.held += f64::from(fill.side) * fill.size;
        if fill.side > 0 {
            self.entering = false;
        } else if self.held == 0.0 {
            self.exit = None;
            self.cycle += 1;
        }
        self.fills.push(fill.clone());
    }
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
    let mode = args.first().map_or("sim-modify", String::as_str);
    assert_eq!(mode, "sim-modify", "mode `{mode}`: this bench has one, sim-modify");
    let n: usize = args.get(1).map_or(DEFAULT_BARS, |s| s.parse().expect("bars: a count"));
    let bars = bars(n);
    let config = StrategyEngineConfig { cash: 100_000.0, ..StrategyEngineConfig::default() };
    let restate = Restate {
        idle,
        held: 0.0,
        entering: false,
        exit: None,
        cycle: 0,
        modifies: 0,
        fills: Vec::new(),
    };
    let t0 = Instant::now();
    let mut engine = StrategyEngine::new(vec![(SYMBOL.to_string(), bars)], restate, config);
    let equity = engine.run().final_equity;
    let modifies = engine.strategy.modifies;
    let fills = std::mem::take(&mut engine.strategy.fills);
    drop(engine);
    let wall = t0.elapsed();
    println!(
        "core_stepper mode=sim-modify bars={n} ns_per_bar={:.1} wall_ms={:.1} modifies={modifies} fills={} \
         hash={:#018x} equity={equity} equity_bits={:#018x} rss_kb={}",
        wall.as_nanos() as f64 / n.max(1) as f64,
        wall.as_secs_f64() * 1e3,
        fills.len(),
        hash_of(&fills),
        equity.to_bits(),
        peak_rss_kb(),
    );
}
