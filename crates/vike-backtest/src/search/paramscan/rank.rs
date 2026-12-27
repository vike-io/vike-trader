//! The trial-matrix opt-in a search's rows retain their returns by. The rows, the report and their ranking are
//! `vike_analytics::paramscan`'s (backtesthub protocol 10 carries a whole search typed below this crate).

#[cfg(doc)]
use vike_analytics::results::TradingResults;

/// **How many BUCKETS a trial's retained return vector holds — the opt-in that makes a trial
/// MATRIX possible at all, and `0` ([`OverfitReturnBuckets::DISARMED`]) is the default.**
///
/// ⚠ **What this exists to dissolve.** A trial's equity curve is destroyed inside
/// `row_from_outcome`: it consumes the [`vike_analytics::TradingRecord`] to derive [`TradingResults`]'s
/// scalars and drops `equity_curve`, `equity_timestamp`, `trades` and `per_symbol_curves`. So
/// `vike_analytics::overfit::pbo_cscv` and `deflated_sharpe_with_effective_n`, which need an
/// N-trial matrix of per-observation performance, had nothing to read — and
/// `crates/vike-backtesthub/src/backtest_cli/search_flags.rs`'s `parse_keep_trials` refused
/// `--keep-trials series` by name, arguing that retaining curves raises peak RSS on a box whose
/// concurrency cap is already `DEFAULT_PARAMSCAN_THREADS` because each point materialises its own
/// data slice.
///
/// ⚠ **The measurement that dissolves it: the statistic does not want the CURVE.** `pbo_cscv`
/// splits `T` observations into `n_splits` contiguous blocks and compares IN-sample against
/// OUT-of-sample block means, so it needs `T >= n_splits` — sixteen in practice
/// ([`super::optimize::DEFAULT_CSCV_SPLITS`]) — and nothing more. A FIXED-SIZE bucketed return
/// vector is therefore the same instrument at a fortieth of the cost, and the arithmetic is pinned
/// by `bucketed_returns_cost_a_fortieth_of_a_curve` rather than asserted here.
///
/// ⚠ **Why 512 and not 16, 64 or 20 000.** Three constraints meet at a power of two:
/// * `T` must clear `n_splits` with room for the blocks to be a SAMPLE rather than a point each —
///   at `T = 16` every CSCV block is ONE observation and a block mean is that observation, so the
///   in-sample/out-of-sample comparison measures single-bucket noise;
/// * `512 = 2^9` is divisible by every power-of-two split count up to itself, so
///   `pbo_cscv`'s `g * t / n_splits` bounds land on exact boundaries and no group is short —
///   a ragged final block weights one CSCV group differently from the rest;
/// * it is far below a real run's bar count, so bucketing is a genuine DOWNSAMPLE (each bucket
///   compounds many bars) rather than an upsample that would have to fabricate observations.
///
/// ⚠ **Bucketing does not deflate the significance test, and that is why `n_obs` may be `T`.**
/// A bucket return compounds `b` bar returns, so its Sharpe scales as `sr_bar * sqrt(b)` while the
/// PSR's own `sqrt(n - 1)` factor shrinks as `sqrt(n_bars / b)` — the product
/// `sr_per_obs * sqrt(n - 1)` is invariant under bucketing for iid returns. What DOES move is the
/// third and fourth moments (compounding pulls them toward Gaussian by the CLT), which is a
/// property of the aggregation FREQUENCY the deflated-Sharpe literature already treats as a
/// modelling choice — daily versus monthly — rather than an error.
///
/// A `Copy` newtype with a DISARMED constant rather than a bare `usize`, for exactly the reason
/// [`super::optimize::SearchTradeFloor`] is one: it is a consuming-builder argument on
/// [`super::optimize::SearchEvaluatorStore`], so "unchanged" is the value nobody has to write and an
/// unarmed search stays byte-identical BY CONSTRUCTION.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OverfitReturnBuckets(usize);

impl OverfitReturnBuckets {
    /// Retain nothing. Byte-identical to this type never having existed — see the type doc.
    pub const DISARMED: OverfitReturnBuckets = OverfitReturnBuckets(0);

    /// The bucket count `--keep-trials returns` arms. The type doc argues the number.
    pub const DEFAULT_BUCKETS: usize = 512;

    /// [`OverfitReturnBuckets::DEFAULT_BUCKETS`] buckets — what the CLI's opt-in installs.
    pub const DEFAULT: OverfitReturnBuckets = OverfitReturnBuckets(Self::DEFAULT_BUCKETS);

    /// `buckets` buckets. `0` builds [`OverfitReturnBuckets::DISARMED`], so there is one meaning for "off".
    pub fn new(buckets: usize) -> Self {
        OverfitReturnBuckets(buckets)
    }

    /// The requested count — what a document reports as its `T`.
    pub fn buckets(self) -> usize {
        self.0
    }

    /// Whether anything is retained at all.
    pub fn is_armed(self) -> bool {
        self.0 > 0
    }

    /// One trial's equity curve as AT MOST [`OverfitReturnBuckets::buckets`] contiguous block returns, or
    /// `None` when this curve cannot produce an admissible column.
    ///
    /// ⚠ **Block boundaries, not a resample, and the difference is that this reads B+1 points
    /// instead of walking the curve.** The return of block `[a, b]` is `E[b] / E[a] - 1`, which is
    /// exactly the product of the per-bar returns inside it — so a one-million-bar curve is
    /// bucketed by 513 index reads and one divide each, and nothing proportional to the curve's
    /// length is allocated or scanned. `vike_runs::decimate` — what
    /// `crates/vike-backtesthub/src/backtest_cli/run_record.rs`'s `run_series_from` uses for a SINGLE
    /// run's record — SAMPLES instead, which is right for a picture of a curve and wrong here: a
    /// sampled point pair would drop the compounding between them.
    ///
    /// ⚠ **The effective count is `min(buckets, n_returns)`, so no bucket is ever EMPTY.** A
    /// shorter range yields a smaller `T` rather than a vector padded with fabricated zeros — a
    /// zero return is a real observation to every statistic downstream, and inventing 300 of them
    /// would move the PBO of a 200-bar run toward "no overfit" on evidence that does not exist.
    /// Every trial of one search runs the SAME `[data]` range (a `[paramscan]` axis overrides
    /// `strategy.params`, never the data window), so one search's columns share one `T` and the
    /// matrix is rectangular by construction; `super::optimize::overfit_stats` still refuses a
    /// column of a different length rather than trusting that.
    ///
    /// ⚠ **A non-finite block return is `None` for the WHOLE trial, not a `NaN` in the column.**
    /// `pbo_cscv` answers `NaN` if any cell anywhere is non-finite, so one trial whose equity
    /// touched exactly `0.0` at a boundary would otherwise take the statistic down for all 500.
    /// Refusing the column is the honest version of the same fact, and the excluded count is
    /// reported.
    pub(crate) fn capture(self, curve: &[f64]) -> Option<Vec<f64>> {
        if !self.is_armed() {
            return None;
        }
        // `n - 1` per-bar returns are available; a bucket needs at least one.
        let n = curve.len();
        if n < 2 {
            return None;
        }
        let span = n - 1;
        let t = self.0.min(span);
        let mut out = Vec::with_capacity(t);
        // `floor(k * span / t)` is STRICTLY increasing because `span / t >= 1`, so the boundaries
        // never repeat and no bucket spans zero bars.
        let mut previous = curve[0];
        for k in 1..=t {
            let index = k * span / t;
            let current = curve[index];
            if previous == 0.0 {
                return None;
            }
            let r = current / previous - 1.0;
            if !r.is_finite() {
                return None;
            }
            out.push(r);
            previous = current;
        }
        Some(out)
    }
}
