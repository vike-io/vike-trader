//! The `[report]` section: `ProfileReport`, what the run's report carries (the closed-trade block and its
//! rates, the tick lane's equity-curve density, the benchmark it is compared against).

use serde::Deserialize;

use vike_simulator::EquitySampling;

#[cfg(doc)]
use super::{ProfileBacktest, ProfileBacktestRun};

/// `[report]`: what the report of the run holds. Nothing here changes a fill.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "profile-schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct ProfileReport {
    /// Equity-curve density for the tick lane (see [`vike_simulator::EquitySampling`]): absent, one close
    /// a step of the seed bars' interval or a minute; `1`, every tick, two `Vec`s grown 16 bytes per priced
    /// tick, so a 100M-tick replay carries 1.6 GB of samples per run whether or not anything reads them.
    ///
    /// - absent ⇒ [`vike_simulator::EquitySampling::ByTime`] (the default since 2026-11-20, decision 0078's
    ///   amendment of that day): one close a step of `seed_bar_interval_ms`, else a minute
    ///   (`ProfileBacktestRun::equity_interval_ms`); the return statistics read the closes at that step as a bar run's
    ///   read its bars, and the maximum drawdown is still every tick's;
    /// - `1` ⇒ [`vike_simulator::EquitySampling::EveryTick`], one sample a tick and per-tick return statistics,
    ///   what an absent key meant before 2026-11-20;
    /// - `N > 1` ⇒ [`vike_simulator::EquitySampling::EveryN`], keep one sample per `N` ticks (plus a closing
    ///   sample at the last tick, so `equity_curve.last()` still agrees with `final_equity`);
    /// - `0` ⇒ [`vike_simulator::EquitySampling::Off`], record nothing.
    ///
    /// ⚠ `N > 1` makes every curve-DERIVED report figure (max drawdown, sharpe,
    /// the return series) an approximation — `Off` degenerates them entirely. `final_equity`,
    /// `n_trades`, the trade log and `per_symbol_pnl` are never derived from the curve and do not
    /// move. TICK MODE ONLY: the bar lane records one sample per BAR (bounded by the bar count and
    /// needing no thinning), so a bar-mode profile setting this is REJECTED by
    /// [`ProfileBacktest::validate`] rather than silently ignored — the mirror of the
    /// `feed_latency` / `queue_model` rule.
    #[serde(default)]
    pub equity_sample_every: Option<usize>,
    /// Add the closed-trade block to the report: one lot per entry fill, exits closing the oldest
    /// first, every row net of both commissions, with its trades-analysis statistics in all, long
    /// and short columns and the account-wide figures (the list of trades only with
    /// [`Self::closed_trades_list`]). Default `true`; `false` leaves the block out, as a report written before
    /// 2026-11-10 lacks it. It was `closed_trades` until 2026-12-28 (the owner's word of that day: the old name
    /// read as the trades themselves, which a run books either way): that spelling is refused by name, and a
    /// saved run's profile is moved (`vike_model::PROFILE_KEY_RENAMES`).
    ///
    /// It changes no fill and no existing number (`vike_trade_ledger` has the rule;
    /// the block is the report's `closed_trades`, its rows the catalog's `closed_*` ids). A row's
    /// bars are counted on the run's bar series (a fill's bar is the one its time falls in).
    #[cfg_attr(
        feature = "profile-schema",
        schemars(extend("x-default-function" = "default_closed_trades_statistics"))
    )]
    #[serde(default = "default_closed_trades_statistics")]
    pub closed_trades_statistics: bool,
    /// Keep the run's trade LIST: the closed-trade block's rows and the saved run's trades, which `ReadTrades` pages.
    /// Default `false` (the owner's word of 2026-12-28, decision 0078's amendment of that day): every statistic is
    /// still over every trade, and only the list is neither answered nor saved
    /// (`crate::run::report::stamp_run_report`). It changes no fill and no number.
    #[serde(default)]
    pub closed_trades_list: bool,
    /// The yearly risk-free rate the closed-trade block's monthly Sharpe and Sortino subtract, a
    /// fraction (`0.03` is 3%). Absent: the reference's 2%. Read only where `closed_trades_statistics`
    /// is on; it prices nothing.
    #[serde(default)]
    pub risk_free_rate: Option<f64>,
    /// How the closed-trade block books a lot's entry commission when the lot is closed in parts:
    /// `false` (the default) shares it by quantity among the rows that close it, `true` books the
    /// whole of it on the first row that closes any of it
    /// (`vike_trade_ledger::TradeClosedLedgerOptions::whole_entry_commission`). The two agree once a lot is
    /// closed whole. Read only where `closed_trades_statistics` is on, and refused without it; it prices nothing.
    #[serde(default)]
    pub whole_entry_commission: bool,
    /// What the report compares the run against (the portfolio-backtest plan's decision 6г), built from the
    /// run's OWN bars: `"basket"`, every slot at equal weight, each step's return the mean of the slots'
    /// close-to-close returns; or one slot as `data.series` names it (`SYMBOL`, or `SYMBOL@account`), bought and
    /// held. The report's `benchmark` block then states `vike_analytics::benchmark::benchmark_stats` against it, and
    /// a saved run keeps the curve (`vike_runs::RunSeries::benchmark_equity`). Absent: no benchmark, and the report
    /// is the one it always was. BAR MODE ONLY, refused on the tick lane and for a slot the run does not have
    /// ([`ProfileBacktest::validate`]). It prices nothing.
    #[serde(default)]
    pub benchmark: Option<String>,
}

impl Default for ProfileReport {
    /// A profile with no `[report]` table: every key at the default it has when the table is written.
    fn default() -> Self {
        ProfileReport {
            closed_trades_statistics: default_closed_trades_statistics(),
            closed_trades_list: false,
            risk_free_rate: None,
            whole_entry_commission: false,
            equity_sample_every: None,
            benchmark: None,
        }
    }
}

impl ProfileReport {
    /// Resolve the optional [`Self::equity_sample_every`] stride to an [`EquitySampling`].
    /// Absent ⇒ [`EquitySampling::ByTime`] at `interval_ms`, the run's seed-bar step
    /// ([`ProfileBacktestRun::equity_interval_ms`]); `1` ⇒ every tick,
    /// [`EquitySampling::EveryTick`]; `0` ⇒ [`EquitySampling::Off`]; `N > 1` ⇒
    /// [`EquitySampling::EveryN`]. Total (no error case): every `usize` names a valid
    /// density, unlike the string-keyed `queue_model`/`fill_model` resolvers where a typo could
    /// silently select a different model.
    pub(crate) fn equity_sampling(&self, interval_ms: i64) -> EquitySampling {
        match self.equity_sample_every {
            None => EquitySampling::ByTime(interval_ms),
            Some(1) => EquitySampling::EveryTick,
            Some(0) => EquitySampling::Off,
            Some(n) => EquitySampling::EveryN(n),
        }
    }
}

/// [`ProfileReport::benchmark`]'s word for every slot of the run at equal weight; any other value names one slot.
pub(crate) const BENCHMARK_BASKET: &str = "basket";

/// [`ProfileReport::closed_trades_statistics`] when a profile states none: on.
fn default_closed_trades_statistics() -> bool {
    true
}
