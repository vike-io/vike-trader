//! **The history stepper at MODIFY cadence**: `crates/vike-bench/benches/modify_stepper.rs`'s bars (the same LCG, price
//! and times, made here again; nothing is written to disk) as one mount's 1h series, run by `CoreStepper::run` with
//! [`Restate`], which holds a long of 1 and RESTATES its one resting exit leg on every bar it holds it (a modify a bar,
//! the shape a `vike_tactics` rule's exit legs take), on the engine `core_detail_stepper`'s `core-detail` runs (an account
//! over a paper book with no costs), then any deadline left and every mount's `on_stop`, as a backtest's route ends its
//! run. The F0 row `core-modify` (`crates/vike-bench/benches/core_stepper.sh`'s `f0`), the twin of `sim-modify`, whose
//! line it prints bit for bit.
//!
//! In its own binary, as the count twin is (`crates/vike-bench/benches/core_count_stepper.rs`): beside
//! `modify_stepper`'s simulator the core's code would move `sim-modify`.
//!
//! - `core-modify <bars>`: the run (its line's `modifies=` the modifies sent).
//! - `--idle` anywhere: `Restate` places nothing, so the run measures the engine's own per-bar cost.
//!
//! A mode prints one line: `ns_per_bar` (construction to finish, the bars made before), the counts, a hash of the
//! fills' bits, the final equity and the peak RSS (`VmHWM`, Linux).
//!
//! ```sh
//! cargo bench -p vike-bench --bench core_modify_stepper -- core-modify 100000
//! ```

use std::sync::{Arc, Mutex};
use std::time::Instant;

use vike_bench::mount_of;
use vike_core::CoreConfig;
use vike_core::history::CoreStepper;
use vike_execution::{Account, BalanceMode, Engine};
use vike_marketdata::Bar;
use vike_model::{
    Fill, OrderBroker, OrderPlacement, OrderStrategyId, RiskLimits, SeriesKey, Strategy, SymbolId,
    Venue,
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
/// How far from the bar's close the exit leg is restated (`modify_stepper.rs`'s).
const AWAY: f64 = 0.012;

/// `n` 1h bars: `modify_stepper.rs`'s, the same bars.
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

/// `modify_stepper.rs`'s `Restate`; its modify count and fills go back to the run when the core drops it (the mount owns
/// its strategy).
struct Restate {
    idle: bool,
    held: f64,
    entering: bool,
    exit: Option<OrderStrategyId>,
    cycle: usize,
    modifies: usize,
    fills: Vec<Fill>,
    kept: Arc<Mutex<(usize, Vec<Fill>)>>,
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

impl Drop for Restate {
    fn drop(&mut self) {
        if let Ok(mut kept) = self.kept.lock() {
            *kept = (self.modifies, std::mem::take(&mut self.fills));
        }
    }
}

/// The stepper over `bars` (the module doc): the published final equity, the modifies sent and the fills.
#[inline(never)]
fn run_core(bars: Vec<Bar>, idle: bool) -> (f64, usize, Vec<Fill>) {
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
    let restate = Restate {
        idle,
        held: 0.0,
        entering: false,
        exit: None,
        cycle: 0,
        modifies: 0,
        fills: Vec::new(),
        kept: Arc::clone(&kept),
    };
    let config = CoreConfig {
        seed_cash: CASH,
        strategy: Some(mount_of(VENUE, SYMBOL, "1h", Box::new(restate))),
        ..CoreConfig::default()
    };
    let mut core = CoreStepper::new(engine, Vec::new(), config, START);
    let key = SeriesKey::from_words(VENUE.word(), SYMBOL, "1h").expect("roster words");
    let id = core.series(key, Arc::new(bars));
    core.run(&[id]);
    while let Some(due) = core.next_deadline().filter(|&due| due < i64::MAX) {
        core.at(due);
        core.boundary();
    }
    core.stop_mounts();
    assert_eq!(core.fault(), None, "the stepped core faulted");
    let equity = core.finish().portfolio.equity;
    let (modifies, fills) = std::mem::take(&mut *kept.lock().expect("the run's fills"));
    (equity, modifies, fills)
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
    let mode = args.first().map_or("core-modify", String::as_str);
    assert_eq!(mode, "core-modify", "mode `{mode}`: this bench has one, core-modify");
    let n: usize = args.get(1).map_or(DEFAULT_BARS, |s| s.parse().expect("bars: a count"));
    let bars = bars(n);
    let t0 = Instant::now();
    let (equity, modifies, fills) = run_core(bars, idle);
    let wall = t0.elapsed();
    println!(
        "core_stepper mode=core-modify bars={n} ns_per_bar={:.1} wall_ms={:.1} modifies={modifies} fills={} \
         hash={:#018x} equity={equity} equity_bits={:#018x} rss_kb={}",
        wall.as_nanos() as f64 / n.max(1) as f64,
        wall.as_secs_f64() * 1e3,
        fills.len(),
        hash_of(&fills),
        equity.to_bits(),
        peak_rss_kb(),
    );
}
