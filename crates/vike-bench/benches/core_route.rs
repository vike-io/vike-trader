//! **A bar backtest on the core as the product runs it, in one process**: one profile through
//! `vike_backtest::run::run_backtest` under `[run] events = "core"`, so a run pays what a sandboxed child pays around
//! the engine: `crates/vike-backtest/src/run/core_route.rs`'s `CoreSampler` after every step, then
//! `crates/vike-backtest/src/run/core_route/record.rs`'s `record_of` with the closed-trade block
//! (`vike_trade_ledger::TradeClosedLedger`'s `mark_bar` and `mark_close` a bar). The bare engine's twin is
//! `crates/vike-bench/benches/backtestscore.rs`.
//!
//! The strategy is the SMA 10/50 crossover, long AND short, one unit a trade, no costs, on 1,000,000 of cash: a lot is
//! open on almost every bar, the case the closed-trade block works hardest on. The bars are a seeded mean-reverting
//! walk of 1m bars in an in-memory store; a CSV of a `data history export --format csv` (venue, symbol, interval,
//! timestamp, timestamp_utc, open, high, low, close, volume) replaces them when the third argument names one.
//!
//! ```sh
//! cargo bench -p vike-bench --bench core_route -- run 250000
//! ```
//!
//! Modes, each one process and one line: `gen` (the bars, the store and the profile: what every mode pays before its
//! run), `run` (the run), `noblock` (the run with `report.closed_trades_statistics = false`, so `run` less `noblock` is the
//! closed-trade block), `hash` (the run, then a digest of the whole record's `Debug` text: equal digests are equal
//! records, to the last bit of every float). Count instructions as `crates/vike-bench/benches/core_stepper.sh`'s
//! `stat_run` does (`perf stat -e instructions:u` on one `taskset` CPU), `run` less `gen`.

use std::sync::Arc;
use std::time::Instant;

use vike_backtest::run::profile::ProfileBacktest;
use vike_backtest::run::run_backtest;
use vike_bench::HistoryStoreOneSeries;
use vike_core::LiveBroker;
use vike_data::HistoryStore;
use vike_indicators::indicators::Sma;
use vike_marketdata::interval::{BarInterval, TimeUnit};
use vike_marketdata::{Bar, Symbol};
use vike_model::OrderSide::{Long, Short};
use vike_model::Strategy;
use vike_model::params::Params;
use vike_tactics::signal::{Cross, Signal};
use vike_tactics::{Rule, RuleDefaults, RuleRun, Tactics};

const SYMBOL: &str = "TESTUSDT";
const MINUTE: i64 = 60_000;
/// 2020-01-01T00:00Z, the first seeded bar's open.
const START: i64 = 1_577_836_800_000;
const SEED: u64 = 0x2545_f491_4f6c_dd1d;

/// `n` 1m bars: the CSV at `csv` when one is named, else the seeded walk (a price pulled back to 30 000 with relative
/// LCG noise, a wick each side: `crates/vike-backtest/tests/events_core/kit.rs`'s `lcg_bars` at a minute).
fn bars(n: usize, csv: Option<&str>) -> Vec<Bar> {
    if let Some(path) = csv {
        let text = std::fs::read_to_string(path).expect("the CSV reads");
        let bars: Vec<Bar> = text
            .lines()
            .skip(1)
            .map(|line| {
                // no vector a line: `gen` allocates the bars alone, so a run's allocations are its own
                let mut fields = line.split(',').skip(3);
                let timestamp = fields.next().expect("a timestamp").parse().expect("a timestamp");
                // the field after it is `timestamp_utc`
                let mut prices = fields.skip(1);
                let mut num = || prices.next().expect("a field").parse::<f64>().expect("a number");
                let [open, high, low, close, volume] = [(); 5].map(|()| num());
                Bar { timestamp, open, high, low, close, volume, symbol: None }
            })
            .collect();
        assert_eq!(bars.len(), n, "the CSV holds {n} bars");
        return bars;
    }
    let mut state = SEED;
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
            price += 0.02 * (anchor - price) + 0.002 * price * noise();
            let close = price;
            let wick = 1.0 + 0.0004 * (noise() + 0.5);
            Bar {
                timestamp: START + i as i64 * MINUTE,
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

/// The SMA 10/50 crossover, long and short: each cross enters its side, reversing the other.
struct Sma1050 {
    fast: Sma,
    slow: Sma,
    cross: Cross,
}

impl Rule for Sma1050 {
    fn defaults(&self) -> RuleDefaults {
        RuleDefaults::PLAIN
    }

    fn on_bar(&mut self, strategy: &mut Tactics<'_>, bar: &Bar) {
        let (fast, slow) = (self.fast.next(bar), self.slow.next(bar));
        match self.cross.step(fast, slow) {
            Signal::Long => {
                strategy.entry(Long);
            }
            Signal::Short => {
                strategy.entry(Short);
            }
            _ => {}
        }
    }
}

/// The profile's strategy built for the core (`ProfileBacktest::with_stand_in_core`), one unit a trade.
fn stand_in(
    _file: &str,
    _params: &Params,
) -> Result<Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>, String> {
    let rule = Sma1050 {
        fast: Sma::new(10.0).expect("a valid length"),
        slow: Sma::new(50.0).expect("a valid length"),
        cross: Cross::new(),
    };
    Ok(Box::new(RuleRun::new(rule, Symbol::new(SYMBOL)).trade_size(vike_model::order_units(1.0))))
}

/// The run's profile over `bars`, the closed-trade block on (`block`) or off.
fn profile(bars: &[Bar], block: bool) -> ProfileBacktest {
    let (from, to) = (bars[0].timestamp, bars[bars.len() - 1].timestamp + MINUTE);
    let text = format!(
        r#"
name = "core-route-bench"

[data]
venue = "user"
symbols = ["{SYMBOL}"]
kind = "bar"
interval = "1m"
from = "{from}"
to = "{to}"

[account]
initial_capital = 1000000.0
margin_mode = "Cross"

[run]
events = "core"

[report]
closed_trades_statistics = {block}

[strategy]
file = "trend/sma_10_50_long_short.rs"
[strategy.params]
size = {{ order_units = 1.0 }}
"#
    );
    ProfileBacktest::from_toml_str(&text).expect("the profile loads").with_stand_in_core(stand_in)
}

fn main() {
    // `cargo bench` hands a `harness = false` target its own flags (`--bench`): the words are ours, the flags not
    let args: Vec<String> = std::env::args().skip(1).filter(|a| !a.starts_with('-')).collect();
    let mode = args.first().map_or("run", String::as_str);
    let n: usize = args.get(1).map_or(250_000, |a| a.parse().expect("a bar count"));
    let bars = bars(n, args.get(2).map(String::as_str));
    let profile = profile(&bars, mode != "noblock");
    let minute = BarInterval::Time { count: 1, unit: TimeUnit::Minute };
    let store: Arc<dyn HistoryStore + Send + Sync> =
        Arc::new(HistoryStoreOneSeries::new(SYMBOL, minute, bars));
    if mode == "gen" {
        println!("core_route mode=gen bars={n}");
        return;
    }
    assert!(matches!(mode, "run" | "noblock" | "hash"), "modes: gen, run, noblock, hash");
    let t0 = Instant::now();
    let record = run_backtest(&profile, store).expect("the run");
    let wall = t0.elapsed();
    let rows = record.closed_trades.as_ref().map_or(0, |b| b.all.trades);
    let hash = match mode {
        "hash" => vike_utility::fnv::fnv1a64_hex(format!("{record:?}").as_bytes()),
        _ => "-".to_string(),
    };
    println!(
        "core_route mode={mode} bars={n} wall_ms={:.1} ns_per_bar={:.0} trades={} rows={rows} final_equity={:016x} hash={hash}",
        wall.as_secs_f64() * 1e3,
        wall.as_nanos() as f64 / n as f64,
        record.n_trades,
        record.final_equity.to_bits(),
    );
    assert!(record.n_trades > n / 500, "the crossover traded: {} round trips", record.n_trades);
    assert_eq!(rows > 0, mode != "noblock", "the closed-trade block is there exactly when asked");
}
