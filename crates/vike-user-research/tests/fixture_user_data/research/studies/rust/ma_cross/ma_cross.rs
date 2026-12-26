//! `ma_cross` — the fixture study whose one backtest is a moving-average cross on one symbol: the two
//! cases `crates/vike-strategy-sandbox/tests/study_child.rs` builds and runs in the real jail (the owner's
//! ruling of 2026-12-09), and `tests/pipeline.rs` runs directly and across the study file's boundary.
//!
//! It asks for ONE event-driven backtest (`StudyContext::sim`): the recipe's strategy `file` (a fixture,
//! `tests/fixture_user_data/strategies/trend/sma_cross.rs` or `ema_cross.rs`) with its `fast` and `slow`
//! lengths, over the recipe's one market (`venue`, `symbol`, `interval`) in the study's window, its bars
//! read back through the study's own store. Metrics: the run's `total_return`, `trades` and `win_rate`.

use std::sync::Arc;
use vike_marketdata::interval::BarInterval;
use vike_model::SeriesOrigin;

use vike_analytics::metric_catalog::MetricId;
use vike_data::{HistoryStore, HistoryStoreError, TimestampRange};
use vike_marketdata::Bar;
use vike_user_research::{StudyContext, StudyError, StudyOutcome, StudyPoint};

fn text<'a>(params: &'a toml::Value, key: &str, default: &'a str) -> &'a str {
    params.get(key).and_then(toml::Value::as_str).unwrap_or(default)
}

fn length(params: &toml::Value, key: &str, default: i64) -> i64 {
    params.get(key).and_then(toml::Value::as_integer).unwrap_or(default)
}

pub fn run(ctx: &StudyContext, params: &toml::Value) -> Result<StudyOutcome, StudyError> {
    let venue = text(params, "venue", "binance");
    let symbol = text(params, "symbol", "BTCUSDT");
    let interval = text(params, "interval", "1m");
    let file = text(params, "file", "trend/sma_cross.rs");
    let (fast, slow) = (length(params, "fast", 2), length(params, "slow", 5));
    let window = ctx.window();
    let (Some(from), Some(to)) = (window.start, window.end) else {
        return Err(StudyError::Study("the study needs a bounded window (--from, --to)".into()));
    };
    let Some(sim) = ctx.sim() else {
        return Err(StudyError::NoSim(format!("the {file} backtest on {venue}'s {symbol}")));
    };

    // `margin_mode = "Cross"`: a spot pair's absent mode is the spot law, which refuses the cross's
    // reversal (a sale past the long), so the run would hold its first long and close no trade.
    let profile = format!(
        "[data]\nvenue = {venue:?}\nsymbols = [{symbol:?}]\nkind = \"bar\"\ninterval = {interval:?}\n\
         from = \"{from}\"\nto = \"{to}\"\n\n[account]\ninitial_capital = 10000.0\nmargin_mode = \"Cross\"\n\n\
         [strategy]\nfile = {file:?}\n[strategy.params]\nfast = {fast}\nslow = {slow}\n"
    );
    let profile: toml::Value = toml::from_str(&profile)
        .map_err(|e| StudyError::Study(format!("the profile does not read: {e}")))?;
    let run = sim.run_one(&profile, Arc::new(Bars(ctx.clone()))).map_err(|why| {
        StudyError::Study(format!("the {file} backtest: {}", why.replace('\n', " ")))
    })?;

    let mut out = StudyOutcome::new();
    out.metric("total_return", run.total_return)?;
    out.metric("trades", run.n_trades as f64)?;
    out.metric("win_rate", run.win_rate)?;
    // The report's known part: the one point run is the best, by its params and its metrics by catalog id.
    let best = StudyPoint::new()
        .param("fast", fast)
        .param("slow", slow)
        .metric(MetricId::TotalReturn, run.total_return)
        .metric(MetricId::NTrades, run.n_trades as f64)
        .metric(MetricId::WinRate, run.win_rate)
        .score(run.total_return);
    out.best(best)?;
    out.catalog_metric(MetricId::TotalReturn, run.total_return);
    out.note(&format!("one {file} backtest on {venue}'s {symbol} {interval}"));
    Ok(out)
}

/// The store the study hands its backtest: the context's bars; every other read is refused, never
/// answered empty.
struct Bars(StudyContext);

/// `Unsupported`, the capability answer, not `Query`: the backtest's dated-tick lookup reads the
/// instrument properties first and takes `Unsupported` as "no record", any other error as a refused run.
fn refused(verb: &'static str) -> HistoryStoreError {
    HistoryStoreError::Unsupported(format!(
        "{verb}: the moving-average cross's store serves bars only"
    ))
}

impl HistoryStore for Bars {
    fn load_bars(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        interval: BarInterval,
        range: TimestampRange,
    ) -> Result<Vec<Bar>, HistoryStoreError> {
        self.0.bars(venue, symbol, interval, range)
    }

    vike_data::hist_store_stubs!(refuse(refused): writes, scan_quotes, scan_trades, scan_book_updates,
        scan_symbol_properties, scan_equity, scan_exec_fills, scan_exec_orders);
}
