//! **What a BAR search point costs** (`#[ignore]`d: a measurement, never a check). One synthetic series in a
//! temp-dir store (`vike_store::HistoryStoreDataFusion`): 90 days of `1m` bars, and 10 days of 50,000 live-recorded
//! trades each for `"60t"` bars (decision 0315), searched by a `.rhai` SMA cross over `fast` on the bounded pool, on a
//! margin account (the core carries no spot law, so the two engines run one law): each row on the simulator, the
//! `core_` rows on the core (`run.events = "core"`, which carries no count bar). Each test prints one line, `bar_search_cost <name> points=<n> wall_ms=<the search alone> peak_rss_kib=<VmHWM>`; a
//! point's own cost is the 9-point run less the 1-point run, over 8 (instructions from `perf stat -e
//! instructions:u` around the process, which the seed costs the same in both). The `walk` rows search a walk-forward
//! of 4 anchored windows over the same grid instead (`run_walkforward_optimized`): a point's cost in one window is the
//! 9-point walk less the 1-point walk, over 8 x 4. On a Linux lane, release:
//!
//! `cargo test -p vike-backtest --release --test integration -- --ignored --exact bar_search_cost::time_bars_9`

use std::sync::Arc;
use std::time::Instant;
use vike_marketdata::interval::BarInterval;
use vike_marketdata::interval::TimeUnit;
use vike_model::{SeriesOrigin, Venue};

use vike_analytics::paramscan::RankMetric;
use vike_backtest::run::StrategySource;
use vike_backtest::run::profile::ProfileBacktest;
use vike_backtest::search::paramscan::{ParamscanExecution, run_paramscan_execution};
use vike_backtest::walkforward::runner::run_walkforward_optimized;
use vike_data::HistoryStore;
use vike_marketdata::{Bar, TickTrade};
use vike_store::HistoryStoreDataFusion;

const VENUE: SeriesOrigin = SeriesOrigin::venue(Venue::Bybit);
const SYMBOL: &str = "BTCUSDT";
/// 2023-11-15 00:00 UTC.
const DAY0: i64 = 1_700_006_400_000;
const DAY: i64 = 86_400_000;
const BAR_DAYS: i64 = 90;
const TRADE_DAYS: i64 = 10;
const TRADES_A_DAY: i64 = 50_000;

const SCRIPT: &str = r#"
let fast = param("fast", 5.0);
fn on_bar(strategy) {
    let f = sma(fast.to_int()); let s = sma(20);
    if s.is_nan() { return; }
    if f > s {
        strategy.entry(Long).size(1.0);
    } else {
        strategy.entry(Short).size(1.0);
    }
}
"#;

/// The store, seeded: the bars and the live trade tape of [`SYMBOL`], a seeded walk.
fn seeded() -> (tempfile::TempDir, Arc<dyn HistoryStore + Send + Sync>) {
    let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next = move || {
        state =
            state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (state >> 33) as f64 / (1u64 << 31) as f64 - 0.5
    };
    let mut price = 37_000.0;
    let bars: Vec<Bar> = (0..BAR_DAYS * DAY / 60_000)
        .map(|i| {
            let open = price;
            price += next() * 40.0;
            let (high, low) = (open.max(price) + 5.0, open.min(price) - 5.0);
            Bar::ohlcv(DAY0 + i * 60_000, open, high, low, price, 1.0 + next().abs())
        })
        .collect();
    let trades: Vec<TickTrade> = (0..TRADE_DAYS * TRADES_A_DAY)
        .map(|i| {
            price += next() * 10.0;
            TickTrade {
                timestamp: DAY0 + i * (DAY / TRADES_A_DAY),
                local_timestamp: 0,
                price,
                size: 0.01,
                is_buyer_maker: next() > 0.0,
                symbol: SYMBOL.into(),
            }
        })
        .collect();
    let dir = tempfile::tempdir().expect("a temp dir");
    let store = HistoryStoreDataFusion::open(dir.path()).expect("the store opens");
    store
        .append_bars(
            VENUE,
            SYMBOL,
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            &bars,
            None,
        )
        .expect("the bars");
    let (first, last) = (trades[0].timestamp, trades[trades.len() - 1].timestamp);
    let live = format!("live-{VENUE}-{SYMBOL}-trade-{first}-{last}-0");
    store.append_trades(VENUE, SYMBOL, &trades, Some(&live)).expect("the trades");
    (dir, Arc::new(store))
}

/// The search of `points` values of `fast` over `interval` bars of `days` days, on the engine `events` names, with the
/// profile's `tables` after its grid.
fn swept(interval: &str, days: i64, points: usize, events: &str, tables: &str) -> ProfileBacktest {
    let fast: Vec<String> = (3..3 + points).map(|n| format!("{n}.0")).collect();
    let text = format!(
        "[data]\nvenue = \"{VENUE}\"\nsymbols = [\"{SYMBOL}\"]\nkind = \"bar\"\ninterval = \"{interval}\"\n\
         from = \"{DAY0}\"\nto = \"{}\"\n\n[account]\ninitial_capital = 1000000.0\nmargin_mode = \"Cross\"\n\n\
         [run]\nevents = \"{events}\"\n\n[strategy]\nfile = \"sweep.rhai\"\n\n[paramscan]\nfast = [{}]\n{tables}",
        DAY0 + days * DAY - 1,
        fast.join(", ")
    );
    let mut profile = ProfileBacktest::from_toml_str(&text).expect("the profile loads");
    profile.strategy.as_mut().unwrap().source = Some(StrategySource::of(SCRIPT.to_string()));
    profile
}

/// This process's peak resident set (`VmHWM`), KiB; 0 where `/proc` says nothing.
fn peak_rss_kib() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let line = status.lines().find(|l| l.starts_with("VmHWM:")).unwrap_or_default();
    line.split_whitespace().nth(1).and_then(|kib| kib.parse().ok()).unwrap_or(0)
}

fn measure(name: &str, interval: &str, days: i64, points: usize, events: &str) {
    let (_dir, store) = seeded();
    let base = swept(interval, days, points, events, "");
    let started = Instant::now();
    let report =
        run_paramscan_execution(&base, store, RankMetric::Sharpe, ParamscanExecution::Parallel)
            .expect("the search runs");
    let wall_ms = started.elapsed().as_millis();
    assert_eq!(report.rows.len(), points);
    assert!(report.rows.iter().all(|row| row.error.is_none()), "every point ran");
    println!(
        "bar_search_cost {name} points={points} wall_ms={wall_ms} peak_rss_kib={}",
        peak_rss_kib()
    );
}

#[test]
#[ignore = "a measurement: run by hand on a lane, in release"]
fn time_bars_1() {
    measure("time_bars", "1m", BAR_DAYS, 1, "simulator");
}

#[test]
#[ignore = "a measurement: run by hand on a lane, in release"]
fn time_bars_9() {
    measure("time_bars", "1m", BAR_DAYS, 9, "simulator");
}

#[test]
#[ignore = "a measurement: run by hand on a lane, in release"]
fn core_time_bars_1() {
    measure("core_time_bars", "1m", BAR_DAYS, 1, "core");
}

#[test]
#[ignore = "a measurement: run by hand on a lane, in release"]
fn core_time_bars_9() {
    measure("core_time_bars", "1m", BAR_DAYS, 9, "core");
}

/// [`measure`] of a searched walk over the `1m` bars: 4 anchored windows, each scoring the grid on its training half
/// and trading the winner on its test half.
fn measure_walk(name: &str, points: usize, events: &str) {
    let (_dir, store) = seeded();
    let walk = "\n[walkforward]\nn_splits = 4\nsearch = \"paramscan\"\n";
    let base = swept("1m", BAR_DAYS, points, events, walk);
    let started = Instant::now();
    let report = run_walkforward_optimized(&base, store).expect("the walk runs");
    let wall_ms = started.elapsed().as_millis();
    assert_eq!(report.steps.len(), 4);
    assert!(report.steps.iter().all(|step| step.chosen_params.is_some()), "every window chose");
    println!(
        "bar_search_cost {name} points={points} wall_ms={wall_ms} peak_rss_kib={}",
        peak_rss_kib()
    );
}

#[test]
#[ignore = "a measurement: run by hand on a lane, in release"]
fn walk_1() {
    measure_walk("walk", 1, "simulator");
}

#[test]
#[ignore = "a measurement: run by hand on a lane, in release"]
fn walk_9() {
    measure_walk("walk", 9, "simulator");
}

#[test]
#[ignore = "a measurement: run by hand on a lane, in release"]
fn core_walk_1() {
    measure_walk("core_walk", 1, "core");
}

#[test]
#[ignore = "a measurement: run by hand on a lane, in release"]
fn core_walk_9() {
    measure_walk("core_walk", 9, "core");
}

#[test]
#[ignore = "a measurement: run by hand on a lane, in release"]
fn count_bars_1() {
    measure("count_bars", "60t", TRADE_DAYS, 1, "simulator");
}

#[test]
#[ignore = "a measurement: run by hand on a lane, in release"]
fn count_bars_9() {
    measure("count_bars", "60t", TRADE_DAYS, 9, "simulator");
}
