//! `TradingResultsExtendedMetrics`: the long-form metric catalog and the two constants it is computed at.

use serde::{Deserialize, Serialize};

use super::{TradingRecord, metrics};
use crate::metric_catalog::MetricId;

#[cfg(doc)]
use super::{TradingResults, periods_per_year_for_interval};

/// The long-form metric catalog for one run: every [`crate::metric_catalog::METRICS`] id whose
/// `home` is [`crate::metric_catalog::MetricHome::Extended`], each one a single `crate::metrics`
/// call over the same [`TradingRecord`] the compact scalars were composed from.
///
/// # Why this is STORED rather than derived by a reader
///
/// A reader holding a run record could recompute most of these — and would get different numbers.
/// `vike_runs::RunSeries` DECIMATES the equity curve once a run exceeds
/// `vike_runs::MAX_EQUITY_SAMPLES`, so a Sortino or a VaR recomputed from what is on disk is
/// a statistic of a thinned curve, shallower and smoother than the one the run actually produced.
/// That is exactly the argument `crates/vike-trader/src/cmd/backtest/read/show.rs` already makes when it
/// refuses `--breakdown`. Computing here, once, from the whole curve, is the only spelling in which
/// the stored number and the run's own Sharpe come from the same samples.
///
/// # Nothing here is new math
///
/// Every field is one `crate::metrics` call, exactly as [`TradingResults`]'s own fields are — so a
/// divergence in this struct is a wiring bug, not a math bug, and
/// `extended_matches_direct_metrics_calls` asserts it field-for-field.
///
/// # Four fields answer `inf`, and read back as it
///
/// `calmar`, `recovery_factor`, `ulcer_performance_index` and `omega` are `f64::INFINITY` for a
/// curve that gained and never drew down (or lost): their `crate::metrics` functions' house
/// sentinel. JSON writes it `null`, so those four carry [`TradingResults::profit_factor`]'s
/// null-as-infinity pair, and a stored or wired document holding one decodes where a bare `f64`
/// refused the whole document. Every other field is finite or `0.0` by its function's own guards.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct TradingResultsExtendedMetrics {
    // --- the trade ledger's own statistics ---
    pub net_profit: f64,
    pub gross_profit: f64,
    pub gross_loss: f64,
    // `total_fees`: the key a build before the commission rename wrote (a saved report, decision 0324).
    #[serde(alias = "total_fees")]
    pub total_commissions: f64,
    pub average_win: f64,
    pub average_loss: f64,
    pub largest_win: f64,
    pub largest_loss: f64,
    pub payoff_ratio: f64,
    pub expected_payoff: f64,
    pub consecutive_wins: usize,
    pub consecutive_losses: usize,
    pub sqn: f64,
    pub long_ratio: f64,
    // --- the equity curve's own statistics ---
    pub sortino: f64,
    #[serde(
        serialize_with = "vike_trade_ledger::serialize_f64_null_when_nonfinite",
        deserialize_with = "vike_trade_ledger::de_f64_null_as_infinity"
    )]
    #[cfg_attr(feature = "ws-schema", schemars(with = "Option<f64>"))]
    pub calmar: f64,
    pub cagr: f64,
    #[serde(
        serialize_with = "vike_trade_ledger::serialize_f64_null_when_nonfinite",
        deserialize_with = "vike_trade_ledger::de_f64_null_as_infinity"
    )]
    #[cfg_attr(feature = "ws-schema", schemars(with = "Option<f64>"))]
    pub recovery_factor: f64,
    pub ulcer_index: f64,
    #[serde(
        serialize_with = "vike_trade_ledger::serialize_f64_null_when_nonfinite",
        deserialize_with = "vike_trade_ledger::de_f64_null_as_infinity"
    )]
    #[cfg_attr(feature = "ws-schema", schemars(with = "Option<f64>"))]
    pub ulcer_performance_index: f64,
    pub k_ratio: f64,
    pub risk_return_ratio: f64,
    pub returns_volatility: f64,
    pub returns_skewness: f64,
    pub returns_kurtosis: f64,
    pub tail_ratio: f64,
    #[serde(
        serialize_with = "vike_trade_ledger::serialize_f64_null_when_nonfinite",
        deserialize_with = "vike_trade_ledger::de_f64_null_as_infinity"
    )]
    #[cfg_attr(feature = "ws-schema", schemars(with = "Option<f64>"))]
    pub omega: f64,
    pub value_at_risk_95: f64,
    pub expected_shortfall_95: f64,
}

/// The threshold [`crate::metrics::omega`] is computed against: a return of zero, i.e. "gains over
/// losses". A non-zero threshold is a different question (excess over a target), and picking one
/// here would bake a target nobody chose into every stored report.
pub const OMEGA_THRESHOLD: f64 = 0.0;

/// The confidence the stored VaR and expected shortfall are computed at. 95% is the tearsheet
/// convention [`crate::TradingResultsTable`] already prints at, and the two must match or the live
/// and backtest doors answer the same question with different tails.
pub const TAIL_CONFIDENCE: f64 = 0.95;

impl TradingResultsExtendedMetrics {
    /// Compose the long-form catalog from a raw [`TradingRecord`]. `periods_per_year` is the same
    /// annualization factor [`TradingResults::from_record`] was given, so Sharpe and Sortino are on
    /// one scale — passing a different one here is the `sqrt(24)` class of bug
    /// [`periods_per_year_for_interval`]'s doc records.
    ///
    /// The curve is walked ONCE here (`metrics::CurveWalk`, the owner's ruling of 2026-12-29): its drawdown,
    /// Ulcer Index and K-ratio, and its returns' moments, downside and Omega sums, the returns written as it
    /// goes; then ONE selection of the tail metrics' percentiles, and the expected shortfall read off the tail
    /// that selection put first. Each field is the bits its own equity-curve door answers, which sums the same
    /// terms in the same lanes (`extended_on_a_long_curve_is_every_door_bit_for_bit` and
    /// `the_report_keeps_its_bytes` hold that).
    ///
    /// A curve kept by time (`TradingRecord::sampling`) is annualized at its own step and its Calmar and recovery
    /// factor divide by the whole path's drawdown, as [`TradingResults::from_record`]'s are.
    pub fn from_result(r: &TradingRecord, periods_per_year: f64) -> Self {
        Self::with_sharpe_and_max_drawdown(r, r.periods_per_year(periods_per_year)).2
    }

    /// The curve's `metrics::sharpe`, the record's `TradingRecord::max_drawdown`, then [`Self::from_result`]'s
    /// block: [`TradingResults::from_record`]'s door, whose two figures read walks this block makes anyway (the
    /// returns and their moments; the drawdown the Ulcer Index squares). `periods_per_year` is the record's own,
    /// already resolved (`TradingRecord::periods_per_year`).
    pub(crate) fn with_sharpe_and_max_drawdown(
        r: &TradingRecord,
        periods_per_year: f64,
    ) -> (f64, f64, Self) {
        let eq = &r.equity_curve;
        let tr = &r.trades;
        // THE one walk of the curve, and the returns it wrote for the one selection of their quantiles.
        let mut rets = Vec::new();
        let walk = metrics::CurveWalk::of(eq, OMEGA_THRESHOLD, &mut rets);
        let mdd = r.max_drawdown_walked(walk.max_drawdown);
        let ulcer_index = walk.ulcer_index;
        let moments = walk.moments;
        let mean_variance = moments.mean_variance;
        let sortino = metrics::sortino_of_sums(
            mean_variance.n(),
            mean_variance.mean,
            walk.downside,
            periods_per_year,
        );
        let [upper_quantile, lower_quantile] = metrics::TAIL_RATIO_QUANTILES;
        let tail_quantile = 1.0 - TAIL_CONFIDENCE;
        let [upper, lower, value_at_risk_95] = vike_math::statistics::percentiles_by_selection(
            &mut rets,
            [upper_quantile, lower_quantile, tail_quantile],
        );
        let cagr = metrics::cagr(eq, periods_per_year);
        let extended = TradingResultsExtendedMetrics {
            net_profit: metrics::net_profit(tr),
            gross_profit: metrics::gross_profit(tr),
            gross_loss: metrics::gross_loss(tr),
            total_commissions: metrics::total_commissions(tr),
            average_win: metrics::average_win(tr),
            average_loss: metrics::average_loss(tr),
            largest_win: metrics::largest_win(tr),
            largest_loss: metrics::largest_loss(tr),
            payoff_ratio: metrics::payoff_ratio(tr),
            expected_payoff: metrics::expected_payoff(tr),
            consecutive_wins: metrics::consecutive_wins(tr),
            consecutive_losses: metrics::consecutive_losses(tr),
            sqn: metrics::sqn(tr),
            long_ratio: metrics::long_ratio(tr),
            sortino,
            calmar: metrics::calmar_of_drawdown(eq, periods_per_year, mdd),
            cagr,
            recovery_factor: metrics::recovery_factor_of_drawdown(eq, mdd),
            ulcer_index,
            ulcer_performance_index: metrics::ulcer_performance_index_of_ulcer_index(
                cagr,
                ulcer_index,
            ),
            k_ratio: walk.k_ratio,
            risk_return_ratio: mean_variance.risk_return_ratio(),
            returns_volatility: mean_variance.volatility(periods_per_year),
            returns_skewness: moments.skewness,
            returns_kurtosis: moments.kurtosis,
            tail_ratio: metrics::tail_ratio_of_percentiles(rets.len(), upper, lower),
            omega: metrics::omega_of_sums(walk.omega_gains, walk.omega_losses),
            value_at_risk_95,
            expected_shortfall_95: metrics::expected_shortfall_of_selected(
                &rets,
                tail_quantile,
                value_at_risk_95,
            ),
        };
        (mean_variance.sharpe(periods_per_year), mdd, extended)
    }

    /// The `crate::overfit::sharpe_moments` of the curve this block was composed from, read off it instead of derived
    /// again: `n_obs` is the length of the curve's `metrics::returns`, and the per-period Sharpe, skewness and excess
    /// kurtosis are this block's, the same functions over the same returns, so the same bits
    /// (`extended_on_a_long_curve_is_every_door_bit_for_bit` holds it).
    pub fn sharpe_moments(&self, n_obs: usize) -> crate::overfit::OverfitSharpeMoments {
        crate::overfit::OverfitSharpeMoments::of(
            self.risk_return_ratio,
            n_obs,
            self.returns_skewness,
            self.returns_kurtosis,
        )
    }

    /// The value of one catalog id, or `None` when this struct does not hold it. The `match` is the
    /// seam between the roster in [`crate::metric_catalog`] and the fields here, and
    /// `every_extended_id_resolves_to_a_value` is what holds the two equal — a catalog row with no
    /// arm reddens rather than rendering nothing.
    pub fn value_of(&self, id: MetricId) -> Option<f64> {
        Some(match id {
            MetricId::NetProfit => self.net_profit,
            MetricId::GrossProfit => self.gross_profit,
            MetricId::GrossLoss => self.gross_loss,
            MetricId::TotalCommissions => self.total_commissions,
            MetricId::AverageWin => self.average_win,
            MetricId::AverageLoss => self.average_loss,
            MetricId::LargestWin => self.largest_win,
            MetricId::LargestLoss => self.largest_loss,
            MetricId::PayoffRatio => self.payoff_ratio,
            MetricId::ExpectedPayoff => self.expected_payoff,
            MetricId::ConsecutiveWins => self.consecutive_wins as f64,
            MetricId::ConsecutiveLosses => self.consecutive_losses as f64,
            MetricId::Sqn => self.sqn,
            MetricId::LongRatio => self.long_ratio,
            MetricId::Sortino => self.sortino,
            MetricId::Calmar => self.calmar,
            MetricId::Cagr => self.cagr,
            MetricId::RecoveryFactor => self.recovery_factor,
            MetricId::UlcerIndex => self.ulcer_index,
            MetricId::UlcerPerformanceIndex => self.ulcer_performance_index,
            MetricId::KRatio => self.k_ratio,
            MetricId::RiskReturnRatio => self.risk_return_ratio,
            MetricId::ReturnsVolatility => self.returns_volatility,
            MetricId::ReturnsSkewness => self.returns_skewness,
            MetricId::ReturnsKurtosis => self.returns_kurtosis,
            MetricId::TailRatio => self.tail_ratio,
            MetricId::Omega => self.omega,
            MetricId::ValueAtRisk95 => self.value_at_risk_95,
            MetricId::ExpectedShortfall95 => self.expected_shortfall_95,
            _ => return None,
        })
    }

    /// The value of ONE long-form id off `r` by its own door, without the block: what a searched point ranked by it
    /// computes (`super::TradingResults::from_record_search_point`), `None` for an id of another home. Each arm is the
    /// call [`Self::with_sharpe_and_max_drawdown`] makes for that field, or the curve door that answers its bits
    /// (`every_long_form_id_off_its_own_door_is_the_blocks_bits` holds the two equal for every id). `periods_per_year`
    /// is the record's own, already resolved (`TradingRecord::periods_per_year`).
    ///
    /// How often: once per searched point, when the search ranks by a long-form id.
    pub(crate) fn value_of_record(
        id: MetricId,
        r: &TradingRecord,
        periods_per_year: f64,
    ) -> Option<f64> {
        let eq = &r.equity_curve;
        let tr = &r.trades;
        let mdd = || r.max_drawdown_walked(metrics::max_drawdown(eq));
        Some(match id {
            MetricId::NetProfit => metrics::net_profit(tr),
            MetricId::GrossProfit => metrics::gross_profit(tr),
            MetricId::GrossLoss => metrics::gross_loss(tr),
            MetricId::TotalCommissions => metrics::total_commissions(tr),
            MetricId::AverageWin => metrics::average_win(tr),
            MetricId::AverageLoss => metrics::average_loss(tr),
            MetricId::LargestWin => metrics::largest_win(tr),
            MetricId::LargestLoss => metrics::largest_loss(tr),
            MetricId::PayoffRatio => metrics::payoff_ratio(tr),
            MetricId::ExpectedPayoff => metrics::expected_payoff(tr),
            MetricId::ConsecutiveWins => metrics::consecutive_wins(tr) as f64,
            MetricId::ConsecutiveLosses => metrics::consecutive_losses(tr) as f64,
            MetricId::Sqn => metrics::sqn(tr),
            MetricId::LongRatio => metrics::long_ratio(tr),
            MetricId::Sortino => metrics::sortino(eq, periods_per_year),
            MetricId::Calmar => metrics::calmar_of_drawdown(eq, periods_per_year, mdd()),
            MetricId::Cagr => metrics::cagr(eq, periods_per_year),
            MetricId::RecoveryFactor => metrics::recovery_factor_of_drawdown(eq, mdd()),
            MetricId::UlcerIndex => metrics::ulcer_index(eq),
            MetricId::UlcerPerformanceIndex => metrics::ulcer_performance_index_of_ulcer_index(
                metrics::cagr(eq, periods_per_year),
                metrics::ulcer_index(eq),
            ),
            MetricId::KRatio => metrics::k_ratio(eq),
            MetricId::RiskReturnRatio => metrics::risk_return_ratio(eq),
            MetricId::ReturnsVolatility => metrics::returns_volatility(eq, periods_per_year),
            MetricId::ReturnsSkewness => metrics::returns_skewness(eq),
            MetricId::ReturnsKurtosis => metrics::returns_kurtosis(eq),
            MetricId::TailRatio => metrics::tail_ratio(eq),
            MetricId::Omega => metrics::omega(eq, OMEGA_THRESHOLD),
            MetricId::ValueAtRisk95 => metrics::value_at_risk(eq, TAIL_CONFIDENCE),
            MetricId::ExpectedShortfall95 => metrics::expected_shortfall(eq, TAIL_CONFIDENCE),
            _ => return None,
        })
    }
}
