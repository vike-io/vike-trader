//! **`compare/`'s `vike_direct` engine: vike in ONE process, no service, no socket.** The data set's CSV is read
//! before any timer by the product's CSV bar decoder, into memory as the user's venue's one series
//! (`vike_bench::HistoryStoreOneSeries`); then each pass is the product's own run
//! (`vike_backtest::run::run_backtest_logged`, the function the backtest service runs for one backtest, its load and
//! engine stages timed as the service times them) and the product's own metrics (`TradingResults::from_record`, what
//! the service's report is built from), on the core (`--variant core`, `[run] events = "core"`) or the vectorized kernel (`--variant
//! vector`, `[run] engine = "vector"`). The strategy is `compare/strategies/trend/sma_10_50_long_short.rs`, compiled
//! in and its header read as a door reads it; the profile is `compare/profiles/sma.toml`, the one every vike engine of
//! the test fills in.
//!
//! The contract is `compare/README.md`'s: the FIRST pass, all four parts over every bar, timed apart as the line's
//! `first` (every first-call setup and the first touch of the bars' memory); then each pass of `--parts` (`engine`
//! the run, `metrics` its report, `block` the closed-trade statistics, `list` the trade list; by default two passes,
//! `engine,metrics` and all four) `--repeats` times (default 5), the passes in turn, a pass's numbers the median of
//! its repeats, its first repeat counted where `--count-ctl`/`--count-ack` name the fifos of a `perf stat --control`
//! it runs under; ONE JSON line out. Every pass trades the same and ends at the same equity, to the bit, or the run
//! fails.
//!
//! ```sh
//! cargo bench -p vike-bench --bench vike_direct -- --csv FILE --variant core|vector [--parts engine,metrics]
//! ```
//! (`compare/engines/vike_direct/run.sh` builds and runs it so; `compare/run.sh` runs that.)

use std::sync::Arc;
use std::time::Instant;

use vike_analytics::TradingRecord;
use vike_analytics::results::TradingResults;
use vike_backtest::run::profile::ProfileBacktest;
use vike_backtest::run::report::periods_per_year;
use vike_backtest::run::run_backtest_logged;
use vike_bench::{Counter, Fill, HistoryStoreOneSeries, csv_bars, fills_hash, merge_reversals};
use vike_core::LiveBroker;
use vike_data::HistoryStore;
use vike_marketdata::interval::{BarInterval, TimeUnit};
use vike_marketdata::{Bar, Symbol};
use vike_model::params::Params;
use vike_model::{OrderBroker, Strategy, TradeSize, Venue};
use vike_tactics::signal::Signal;
use vike_tactics::{Rule, RuleRun};

#[path = "../../strategies/trend/sma_10_50_long_short.rs"]
mod sma;

/// The strategy file's text, its header read as a door reads a file's ([`profile`]).
const FILE_TEXT: &str = include_str!("../../strategies/trend/sma_10_50_long_short.rs");
/// The one profile every vike engine of the test fills in.
const TEMPLATE: &str = include_str!("../../profiles/sma.toml");
/// The in-memory store's series, at the profile's interval (`profiles/sma.toml`'s `1m`).
const SYMBOL: &str = "BTCUSDT";
const MINUTE: BarInterval = BarInterval::Time { count: 1, unit: TimeUnit::Minute };
/// Every part a pass may hold, in the order a pass names them.
const PARTS: [&str; 4] = ["engine", "metrics", "block", "list"];

/// The file's `events` as a mount of it runs: its rule at the run's size.
fn rule_run(params: &Params) -> Result<RuleRun<Box<dyn Rule + Send>>, String> {
    let size = TradeSize::resolve(params.get("size"), None).map_err(|e| e.to_string())?.size;
    Ok(RuleRun::new(sma::events(params), Symbol::new(SYMBOL)).trade_size(size))
}

/// [`rule_run`] on the core's broker: what `--variant core` steps.
fn core(
    _file: &str,
    params: &Params,
) -> Result<Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>, String> {
    Ok(Box::new(rule_run(params)?))
}

/// [`rule_run`] on the simulator's broker: a vector run builds it before it forks to the kernel (its inputs and
/// refusals are the simulator run's, `run_backtest_logged`'s), as the service's sandboxed child hands it one.
fn sim<B: OrderBroker>(
    _file: &str,
    params: &Params,
) -> Result<Box<dyn Strategy<B> + Send>, String> {
    Ok(Box::new(rule_run(params)?))
}

/// The file's `vector`, as the vectorized kernel reads it.
fn vector(_file: &str, bars: &[Bar], params: &Params) -> Result<Vec<Signal>, String> {
    Ok(sma::vector(bars, params))
}

/// `TEMPLATE` over `bars` on `variant`, its `[report]` the block and the list as `parts` holds them.
fn profile(bars: &[Bar], variant: &str, parts: &[&str]) -> Result<ProfileBacktest, String> {
    let run = match variant {
        "core" => r#"events = "core""#,
        "vector" => r#"engine = "vector""#,
        _ => return Err(format!("--variant {variant}: core or vector")),
    };
    let report = format!(
        "closed_trades_statistics = {}\nclosed_trades_list = {}",
        parts.contains(&"block"),
        parts.contains(&"list")
    );
    let text = TEMPLATE
        .replace("{name}", &format!("vike_direct {variant}"))
        .replace("{venue}", Venue::User.word())
        .replace("{symbol}", SYMBOL)
        .replace("{from}", &bars[0].timestamp.to_string())
        .replace("{to}", &bars[bars.len() - 1].timestamp.to_string())
        .replace("{run}", run)
        .replace("{report}", &report);
    let mut profile = ProfileBacktest::from_toml_str(&text)
        .map_err(|e| format!("{e}\n{text}"))?
        .with_stand_in(sim)
        .with_stand_in_core(core)
        .with_stand_in_vector(vector);
    for strategy in profile.strategies_mut() {
        strategy.accept_text(FILE_TEXT.to_string()).map_err(|e| e.to_string())?;
    }
    Ok(profile)
}

/// `parts` checked: known words, `engine` among them, `list` only beside `block`.
fn parts_of(text: &str) -> Result<Vec<&str>, String> {
    let parts: Vec<&str> = text.split(',').map(str::trim).collect();
    if let Some(bad) = parts.iter().find(|p| !PARTS.contains(p)) {
        return Err(format!("--parts {text}: {bad} is not one of {}", PARTS.join(", ")));
    }
    if !parts.contains(&"engine") || (parts.contains(&"list") && !parts.contains(&"block")) {
        return Err(format!("--parts {text}: a pass holds `engine`, and `list` only with `block`"));
    }
    Ok(PARTS.into_iter().filter(|p| parts.contains(p)).collect())
}

/// One pass: the run, then its report where `parts` asks for one, timed in ms. `load_ms` and `engine_ms` are the
/// run's own stages as the service reads them (`run_backtest_logged`'s phases: the first store read to the engine's
/// start, and on to its end); `run_ms` is the whole call, the setup around the two stages included.
struct Pass {
    record: TradingRecord,
    run_ms: f64,
    load_ms: f64,
    engine_ms: f64,
    metrics_ms: Option<f64>,
}

fn pass(
    profile: &ProfileBacktest,
    store: &Arc<dyn HistoryStore + Send + Sync>,
    metrics: bool,
    counter: &mut Counter,
) -> Result<Pass, String> {
    let perf = |e: std::io::Error| format!("perf --control: {e}");
    // µs, not the ms of the service's `ClockLive`: the run reads its clock at the stage boundaries alone, never per bar,
    // so a finer clock moves nothing but the phases' unit (their `_ms` fields hold µs here, read back below)
    let origin = Instant::now();
    let clock = move || i64::try_from(origin.elapsed().as_micros()).unwrap_or(i64::MAX);
    counter.on().map_err(perf)?;
    let t0 = Instant::now();
    // the function the service runs (`vike-backtesthub`'s single run), its event log built and dropped after the timer
    let (record, _log, phases) =
        run_backtest_logged(profile, Arc::clone(store), None, &clock).map_err(|e| e.to_string())?;
    let t1 = Instant::now();
    if metrics {
        std::hint::black_box(TradingResults::from_record(None, &record, periods_per_year(profile)));
    }
    let t2 = Instant::now();
    counter.off().map_err(perf)?;
    let ms = |d: std::time::Duration| d.as_secs_f64() * 1e3;
    Ok(Pass {
        record,
        run_ms: ms(t1 - t0),
        load_ms: phases.load_ms as f64 / 1e3,
        engine_ms: phases.engine_ms as f64 / 1e3,
        metrics_ms: metrics.then(|| ms(t2 - t1)),
    })
}

/// The run's fills from its trade list (`list`), each at its bar of `bars`, a reversal as one; `None` without a list.
fn fills(record: &TradingRecord, bars: &[Bar]) -> Result<Option<Vec<Fill>>, String> {
    let Some(block) = record.closed_trades.as_ref().filter(|b| !b.trades.is_empty()) else {
        return Ok(None);
    };
    let bar_of = |ts: i64| {
        bars.binary_search_by_key(&ts, |b| b.timestamp).map_err(|_| format!("no bar opens at {ts}"))
    };
    let side = |s: i32| if s > 0 { 1 } else { -1 };
    let mut fills = Vec::with_capacity(2 * block.trades.len() + block.open_trades.len());
    for t in &block.trades {
        fills.push(Fill {
            bar: bar_of(t.entry_timestamp)?,
            side: side(t.side),
            size: t.qty,
            price: t.entry_price,
        });
        fills.push(Fill {
            bar: bar_of(t.exit_timestamp)?,
            side: -side(t.side),
            size: t.qty,
            price: t.exit_price,
        });
    }
    for t in &block.open_trades {
        fills.push(Fill {
            bar: bar_of(t.entry_timestamp)?,
            side: side(t.side),
            size: t.qty,
            price: t.entry_price,
        });
    }
    Ok(Some(merge_reversals(fills)))
}

/// The median of `v` (not empty): the middle sample, or the mean of the two middle ones, as Python's
/// `statistics.median` takes it for the other engines.
fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    let m = v.len() / 2;
    if v.len().is_multiple_of(2) { (v[m - 1] + v[m]) / 2.0 } else { v[m] }
}

fn main() {
    if let Err(why) = run() {
        eprintln!("vike_direct: {why}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    // `cargo bench` hands a `harness = false` target its own `--bench`: dropped, every other flag is ours
    let args: Vec<String> = std::env::args().skip(1).filter(|a| a != "--bench").collect();
    let flag = |name: &str| {
        args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).map(String::as_str)
    };
    let csv = flag("--csv").ok_or("--csv FILE: the data set's bars")?;
    let variant = flag("--variant").ok_or("--variant core|vector")?;
    let repeats: usize =
        flag("--repeats").map_or(Ok(5), str::parse).map_err(|e| format!("--repeats: {e}"))?;
    if repeats == 0 {
        return Err("--repeats 0: at least 1".into());
    }
    let passes: Vec<Vec<&str>> = match flag("--parts") {
        Some(text) => vec![parts_of(text)?],
        None => vec![parts_of("engine,metrics")?, parts_of("engine,metrics,block,list")?],
    };
    let fifos = match (flag("--count-ctl"), flag("--count-ack")) {
        (Some(ctl), Some(ack)) => Some((ctl, ack)),
        (None, None) => None,
        _ => return Err("--count-ctl and --count-ack come together".into()),
    };
    let mut counter = Counter::open(fifos).map_err(|e| format!("the perf fifos: {e}"))?;

    let bars = csv_bars(csv).map_err(|e| format!("{csv}: {e}"))?;
    let n = bars.len();
    let store: Arc<dyn HistoryStore + Send + Sync> =
        Arc::new(HistoryStoreOneSeries::new(SYMBOL, MINUTE, bars.clone()));
    let profiles =
        passes.iter().map(|parts| profile(&bars, variant, parts)).collect::<Result<Vec<_>, _>>()?;

    // the FIRST pass, the biggest, timed apart and uncounted: every first-call setup and the first touch of the bars,
    // as each Python engine's (`common/bench.py`'s `main`)
    let mut quiet = Counter::open(None).map_err(|e| e.to_string())?;
    let biggest = (0..passes.len()).max_by_key(|&k| passes[k].len()).ok_or("no pass")?;
    let first = pass(&profiles[biggest], &store, passes[biggest].contains(&"metrics"), &mut quiet)?;
    let mut runs: Vec<Vec<Pass>> = passes.iter().map(|_| Vec::with_capacity(repeats)).collect();
    for i in 0..repeats {
        for (k, parts) in passes.iter().enumerate() {
            let c = if i == 0 { &mut counter } else { &mut quiet };
            runs[k].push(pass(&profiles[k], &store, parts.contains(&"metrics"), c)?);
        }
    }
    let base = &first.record;
    let samples =
        passes.iter().zip(&runs).flat_map(|(parts, ps)| ps.iter().map(move |p| (parts, p)));
    for (parts, p) in std::iter::once((&passes[biggest], &first)).chain(samples) {
        let a = &p.record;
        if (a.n_trades, a.final_equity.to_bits()) != (base.n_trades, base.final_equity.to_bits()) {
            return Err(format!(
                "pass {} traded otherwise: {} trades to {}",
                parts.join(","),
                a.n_trades,
                base.n_trades
            ));
        }
        if parts.contains(&"block") != a.closed_trades.is_some() {
            return Err(format!(
                "pass {}: the closed-trade block is not there exactly when asked",
                parts.join(",")
            ));
        }
    }
    let fills = fills(base, &bars)?;
    let total = |p: &Pass| p.run_ms + p.metrics_ms.unwrap_or(0.0);
    let line = serde_json::json!({
        "bars": n,
        "repeats": repeats,
        "first": {"parts": passes[biggest].join(","), "ms": total(&first)},
        "passes": passes.iter().zip(&runs).map(|(parts, ps)| {
            let med = |f: fn(&Pass) -> f64| median(ps.iter().map(f).collect());
            let ms: Vec<f64> = ps.iter().map(total).collect();
            serde_json::json!({
                "parts": parts.join(","),
                "ms": median(ms.clone()),
                "ms_runs": ms,
                "run_ms": med(|p| p.run_ms),
                "load_ms": med(|p| p.load_ms),
                "engine_ms": med(|p| p.engine_ms),
                "metrics_ms": ps[0].metrics_ms.map(|_| med(|p| p.metrics_ms.unwrap_or(0.0))),
            })
        }).collect::<Vec<_>>(),
        "trades": base.n_trades,
        "fills": fills.as_ref().map(Vec::len),
        "fills_hash": fills.as_deref().map(fills_hash),
        "final_equity": base.final_equity,
    });
    println!("{line}");
    Ok(())
}
