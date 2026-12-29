//! `fixture_bars` — the committed fixture study the pipeline test drives.
//!
//! This file is NOT an example for humans — it exists so CI proves the
//! scan→generate→compile→run pipeline on every run, in checkouts that have no real `user_data/`.
//! It follows the entry-file contract exactly: a folder-named file exporting `run`.
//!
//! What it deliberately EXERCISES, one dependency per step, so the manifest's claim to be the
//! user-study API surface is checked by a compiler rather than asserted in prose:
//!   * `vike_user_research::StudyContext` — a store read, through the window it was handed;
//!   * `vike_data::TimestampRange` — the range type those reads take;
//!   * `vike_math::summation::compensated_sum` — the compensated fold this workspace requires wherever a sum order
//!     could matter;
//!   * `vike_indicators::feature::ColumnFeature` — a USER-AUTHORED feature, the study↔strategy
//!     seam, checked by the platform's own parity harness from `tests/pipeline.rs`;
//!   * `vike_analytics::signal_backtest` — the number a study exists to produce.

use vike_analytics::results::DEFAULT_PERIODS_PER_YEAR;
use vike_analytics::signal_backtest::sharpe_from_bar_pnl;
use vike_data::{series_interval, series_origin};
use vike_indicators::feature::{ColumnFeature, WindowFeature, WindowStat};
use vike_model::StoreKindId;
use vike_user_research::{StudyContext, StudyError, StudyOutcome};

/// A feature a user WROTE — how far each close sits above its own trailing mean.
///
/// Composed over `WindowFeature::point_in_time`, the preset whose window EXCLUDES the current row,
/// so the number a model trains on cannot contain the row it is predicting. `reach` delegates to
/// the inner feature: this arithmetic reads the current row and nothing further back than the
/// window does, and an UNDER-declared reach is exactly the study→strategy divergence the harness in
/// `crates/vike-indicators/src/test_support.rs`'s `assert_feature_parity` exists to catch.
pub struct MeanGap {
    inner: WindowFeature,
}

impl MeanGap {
    pub fn new(period: usize) -> Self {
        Self { inner: WindowFeature::point_in_time(WindowStat::Mean, period) }
    }
}

impl ColumnFeature for MeanGap {
    fn vector(&self, x: &[f64]) -> Vec<f64> {
        let mean = self.inner.vector(x);
        x.iter().zip(mean).map(|(v, mu)| v - mu).collect()
    }
    fn reach(&self) -> usize {
        self.inner.reach()
    }
}

/// Lenient param reading, the same idiom as the strategy tier's `events` and the built-in
/// `from_params` arms: `params.get(..)` plus a default, never a required key.
fn str_param<'a>(params: &'a toml::Value, key: &str, default: &'a str) -> &'a str {
    params.get(key).and_then(|v| v.as_str()).unwrap_or(default)
}

pub fn run(ctx: &StudyContext, params: &toml::Value) -> Result<StudyOutcome, StudyError> {
    let venue = str_param(params, "venue", "binance");
    let symbol = str_param(params, "symbol", "BTCUSDT");
    let interval = str_param(params, "interval", "1m");
    let period = params.get("period").and_then(|v| v.as_integer()).unwrap_or(2).max(1) as usize;

    // `?` straight through: `From<HistoryStoreError> for StudyError` exists for exactly this.
    let bars = ctx.bars(
        series_origin(StoreKindId::Bar, venue)?,
        symbol,
        series_interval(interval)?,
        ctx.window(),
    )?;
    if bars.is_empty() {
        return Err(StudyError::Study(format!(
            "no bars for {venue}/{symbol}/{interval} in the requested window — the study window \
             is not covered by the store"
        )));
    }

    let closes: Vec<f64> = bars.iter().map(|b| b.close).collect();
    // The compensated mean: a mean over a column is exactly the fold whose order this workspace pins.
    let mean = vike_math::statistics::mean(closes.iter().copied());
    let gap = MeanGap::new(period).vector(&closes);

    // A one-bar-lag return series, the crudest possible signal, so the Sharpe below is a real
    // call into vike-analytics rather than a constant.
    let rets: Vec<f64> = closes.windows(2).map(|w| (w[1] - w[0]) / w[0]).collect();
    let sharpe = sharpe_from_bar_pnl(&rets, DEFAULT_PERIODS_PER_YEAR);

    let mut out = StudyOutcome::new();
    out.metric("bars", bars.len() as f64)?;
    out.metric("mean_close", mean)?;
    out.metric("sharpe", sharpe)?;

    let mut tsv = String::from("ts\tclose\tmean_gap\n");
    for (bar, g) in bars.iter().zip(gap.iter()) {
        tsv.push_str(&format!("{}\t{}\t{}\n", bar.timestamp, bar.close, g));
    }
    out.artifact("closes.tsv", tsv)?;
    Ok(out)
}
