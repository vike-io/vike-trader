//! The catalog's DATA: the `METRICS` roster in render order, the `MetricId` each row is, and the `ABSENT`
//! refusals.

use super::{MetricHome, MetricSpec, MetricUnit};

// ONE list declares both `MetricId` (a variant per row, numbered in row order) and `METRICS` (the rows in that
// order), so `METRICS[id as usize].id == id` by construction and no row is in one and missing from the other.
// A row is one line, `Variant: "id", Home, Unit, "what";`, where `Home` names a `MetricHome` variant and `Unit` a
// `MetricUnit` one. rustfmt leaves the body of a brace-delimited macro call alone, so the rows stay one line each.
macro_rules! catalog {
    ($($variant:ident: $id:literal, $home:ident, $unit:ident, $what:literal;)+) => {
        /// One [`METRICS`] row as a NUMBER: its index in that array, in declaration order. Inside a process a
        /// metric is this value, never its word: [`MetricId::word`] is the text an operator types and the key
        /// a report serializes the value under, and [`MetricId::from_word`] is the one door back from text.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        #[repr(u8)]
        pub enum MetricId {
            $($variant,)+
        }

        impl MetricId {
            /// The id an operator types (`--metrics sortino`) and the KEY the value is serialized under
            /// (`jq .extended.sortino`): deliberately one string.
            #[must_use]
            pub const fn word(self) -> &'static str {
                match self {
                    $(MetricId::$variant => $id,)+
                }
            }

            /// The metric whose [`Self::word`] is EXACTLY `word`, or `None`: the text door, for an id an
            /// operator typed, a report key read back, or a newer peer's id this build does not hold.
            #[must_use]
            pub fn from_word(word: &str) -> Option<MetricId> {
                match word {
                    $($id => Some(MetricId::$variant),)+
                    _ => None,
                }
            }
        }

        /// The roster. **Declaration order is render order**, so this array is also the answer to "in what
        /// order does a report print", and no consumer keeps a second ordering.
        ///
        /// Grouped by what the number is computed FROM — the trade ledger, then the equity curve — because
        /// that is the grouping that predicts which half of a run record can still answer a question when
        /// the other half is missing.
        pub const METRICS: &[MetricSpec] = &[
            $(MetricSpec {
                id: MetricId::$variant,
                home: MetricHome::$home,
                unit: MetricUnit::$unit,
                what: $what,
            },)+
        ];
    };
}

catalog! {
    // --- the compact eight: on `TradingResults` itself since the document's first version -------
    FinalEquity: "final_equity", Compact, Money, "account value at the last equity sample";
    TotalReturn: "total_return", Compact, Percent, "first-to-last equity change as a fraction of the start";
    NTrades: "n_trades", Compact, Count, "round trips CLOSED (an open position at the end counts for none)";
    WinRate: "win_rate", Compact, Percent, "share of closed trades with positive PnL before commissions";
    Sharpe: "sharpe", Compact, Ratio, "annualized mean/stdev of per-sample returns";
    MaxDrawdown: "max_drawdown", Compact, Percent, "deepest peak-to-trough fall, as a fraction of that peak";
    ProfitFactor: "profit_factor", Compact, Ratio, "gross profit / gross loss, both before commissions; inf when nothing lost";
    FundingPaid: "funding_paid", Compact, Money, "net perp funding cashflow, received-positive";
    // --- the trade ledger's own statistics ------------------------------------------------------
    NetProfit: "net_profit", Extended, Money, "sum of closed-trade PnL before commissions (total_commissions is apart)";
    GrossProfit: "gross_profit", Extended, Money, "sum of the winning trades alone, before commissions";
    GrossLoss: "gross_loss", Extended, Money, "sum of the losing trades alone, before commissions";
    TotalCommissions: "total_commissions", Extended, Money, "round-trip commissions charged across every closed trade";
    AverageWin: "average_win", Extended, Money, "mean PnL of the winning trades, before commissions";
    AverageLoss: "average_loss", Extended, Money, "mean PnL of the losing trades, before commissions";
    LargestWin: "largest_win", Extended, Money, "best single closed trade, before commissions";
    LargestLoss: "largest_loss", Extended, Money, "worst single closed trade, before commissions";
    PayoffRatio: "payoff_ratio", Extended, Ratio, "average_win over the absolute average_loss, both before commissions";
    ExpectedPayoff: "expected_payoff", Extended, Money, "net_profit per closed trade, before commissions";
    ConsecutiveWins: "consecutive_wins", Extended, Count, "longest unbroken run of winning trades (PnL before commissions)";
    ConsecutiveLosses: "consecutive_losses", Extended, Count, "longest unbroken run of losing trades (PnL before commissions)";
    Sqn: "sqn", Extended, Ratio, "System Quality Number — trade expectancy before commissions over its own noise, scaled by sqrt(n)";
    LongRatio: "long_ratio", Extended, Percent, "share of closed trades entered long";
    // --- the equity curve's own statistics ------------------------------------------------------
    Sortino: "sortino", Extended, Ratio, "Sharpe with only DOWNSIDE deviation in the denominator";
    Calmar: "calmar", Extended, Ratio, "annualized return (CAGR) over max drawdown; the MAR ratio is the same number";
    Cagr: "cagr", Extended, Percent, "compound annual growth rate of the curve";
    RecoveryFactor: "recovery_factor", Extended, Ratio, "total gain over max drawdown — how many drawdowns the run earned back";
    UlcerIndex: "ulcer_index", Extended, Ratio, "root-mean-square drawdown depth: how much TIME was spent underwater, not just how deep it went";
    UlcerPerformanceIndex: "ulcer_performance_index", Extended, Ratio, "annualized return over the ulcer index";
    KRatio: "k_ratio", Extended, Ratio, "slope over standard error of the log-equity regression — how STRAIGHT the curve is";
    RiskReturnRatio: "risk_return_ratio", Extended, Ratio, "mean return over return stdev, unannualized";
    ReturnsVolatility: "returns_volatility", Extended, Ratio, "annualized standard deviation of per-sample returns";
    ReturnsSkewness: "returns_skewness", Extended, Ratio, "third moment of the return distribution — negative means rare large losses";
    ReturnsKurtosis: "returns_kurtosis", Extended, Ratio, "excess fourth moment — how fat the return tails are";
    TailRatio: "tail_ratio", Extended, Ratio, "95th percentile return over the absolute 5th percentile return";
    Omega: "omega", Extended, Ratio, "gains above a zero threshold over losses below it, whole-distribution";
    ValueAtRisk95: "value_at_risk_95", Extended, Ratio, "historical 95% Value-at-Risk of per-sample returns";
    ExpectedShortfall95: "expected_shortfall_95", Extended, Ratio, "historical 95% expected shortfall (CVaR) — the mean of the tail VaR cuts off";
    // --- closed-trade accounting: one lot per entry, first in first out, every row net of both commissions -----
    // Only on a run that armed `report.closed_trades_statistics` (`MetricHome::ClosedTrades`); the ALL column of its block.
    ClosedTrades: "closed_trades", ClosedTrades, Count, "closed rows: one per closing fill and entry lot it reaches";
    ClosedWinners: "closed_winners", ClosedTrades, Count, "closed rows with a positive net";
    ClosedLosers: "closed_losers", ClosedTrades, Count, "closed rows with a negative net";
    ClosedEven: "closed_even", ClosedTrades, Count, "closed rows with a net of exactly zero";
    ClosedPercentProfitable: "closed_percent_profitable", ClosedTrades, Percent, "winning rows over all closed rows, even ones included";
    ClosedNetProfit: "closed_net_profit", ClosedTrades, Money, "sum of the closed rows' net, after commission";
    ClosedGrossProfit: "closed_gross_profit", ClosedTrades, Money, "sum of the winning rows' net";
    ClosedGrossLoss: "closed_gross_loss", ClosedTrades, Money, "sum of the losing rows' net, as a positive amount";
    ClosedProfitFactor: "closed_profit_factor", ClosedTrades, Ratio, "the winning rows' net over the losing rows' net, both after commission; inf when nothing lost";
    ClosedExpectedPayoff: "closed_expected_payoff", ClosedTrades, Money, "closed net profit per closed row";
    ClosedAverageWin: "closed_average_win", ClosedTrades, Money, "mean net of the winning rows";
    ClosedAverageLoss: "closed_average_loss", ClosedTrades, Money, "mean net of the losing rows";
    ClosedWinLossRatio: "closed_win_loss_ratio", ClosedTrades, Ratio, "closed_average_win over the absolute closed_average_loss";
    ClosedLargestWin: "closed_largest_win", ClosedTrades, Money, "best closed row's net";
    ClosedLargestLoss: "closed_largest_loss", ClosedTrades, Money, "worst closed row's net";
    ClosedLargestWinPercent: "closed_largest_win_percent", ClosedTrades, Percent, "the best row as a share of the closed gross profit";
    ClosedLargestLossPercent: "closed_largest_loss_percent", ClosedTrades, Percent, "the worst row as a share of the closed gross loss";
    ClosedAverageBars: "closed_average_bars", ClosedTrades, Ratio, "mean bars from entry to exit over the closed rows";
    ClosedAverageBarsWin: "closed_average_bars_win", ClosedTrades, Ratio, "mean bars of the winning rows";
    ClosedAverageBarsLoss: "closed_average_bars_loss", ClosedTrades, Ratio, "mean bars of the losing rows";
    ClosedMaxHeld: "closed_max_held", ClosedTrades, Ratio, "the most quantity held at once";
    ClosedCommission: "closed_commission", ClosedTrades, Money, "commission charged to the closed rows, entry and exit shares";
    ClosedOpenTrades: "closed_open_trades", ClosedTrades, Count, "entry lots still open at the end, in no other closed_ row";
    ClosedOpenPnl: "closed_open_pnl", ClosedTrades, Money, "price P&L of the open lots at the last price, before commission";
    ClosedExpectancyPercent: "closed_expectancy_percent", ClosedTrades, Percent, "mean of the closed rows' net percents, each its net over its entry's value";
    ClosedOutliers: "closed_outliers", ClosedTrades, Count, "closed rows whose net percent lies over two deviations from the mean percent";
    ClosedOutliersPnl: "closed_outliers_pnl", ClosedTrades, Money, "the outlier rows' net";
    ClosedOutliersPnlPercent: "closed_outliers_pnl_percent", ClosedTrades, Percent, "closed_outliers_pnl over the initial capital";
    ClosedAverageWinPercent: "closed_average_win_percent", ClosedTrades, Percent, "mean net percent of the winning rows, outliers left out";
    ClosedAverageLossPercent: "closed_average_loss_percent", ClosedTrades, Percent, "mean net percent of the losing rows, outliers left out";
    ClosedWinStreak: "closed_win_streak", ClosedTrades, Count, "the most winning closed rows in a row";
    ClosedLossStreak: "closed_loss_streak", ClosedTrades, Count, "the most losing closed rows in a row";
    ClosedAverageWinStreak: "closed_average_win_streak", ClosedTrades, Ratio, "mean length of the runs of winning rows";
    ClosedAverageLossStreak: "closed_average_loss_streak", ClosedTrades, Ratio, "mean length of the runs of losing rows";
    // The block's account-wide figures (`closed_trades.account`). The equity at a bar: the initial capital, the closed
    // rows' net, the open lots' P&L less the entry commission they carry. The closed-trade equity: after each closed row.
    ClosedTotalPnl: "closed_total_pnl", ClosedTrades, Money, "closed net profit plus the open lots' P&L at the last price, less their entry commission";
    ClosedTotalReturn: "closed_total_return", ClosedTrades, Percent, "closed_total_pnl over the initial capital";
    ClosedNetProfitPercent: "closed_net_profit_percent", ClosedTrades, Percent, "closed net profit over the initial capital";
    ClosedDrawdown: "closed_drawdown", ClosedTrades, Money, "max drawdown, intrabar: from the highest closed-trade equity to a later bar's adverse extreme";
    ClosedDrawdownPercent: "closed_drawdown_percent", ClosedTrades, Percent, "closed_drawdown over the equity peak it fell from";
    ClosedDrawdownInitPercent: "closed_drawdown_init_percent", ClosedTrades, Percent, "closed_drawdown over the initial capital";
    ClosedRunup: "closed_runup", ClosedTrades, Money, "max run-up, intrabar: from the lowest closed-trade equity to a later bar's favourable extreme";
    ClosedRunupPercent: "closed_runup_percent", ClosedTrades, Percent, "closed_runup over the equity trough it rose from";
    ClosedRunupInitPercent: "closed_runup_init_percent", ClosedTrades, Percent, "closed_runup over the initial capital";
    ClosedDrawdownClose: "closed_drawdown_close", ClosedTrades, Money, "max drawdown, close-to-close: the deepest fall of the closed-trade equity below its peak";
    ClosedDrawdownClosePercent: "closed_drawdown_close_percent", ClosedTrades, Percent, "closed_drawdown_close over that peak";
    ClosedRunupClose: "closed_runup_close", ClosedTrades, Money, "max run-up, close-to-close: the highest rise of the closed-trade equity above its trough";
    ClosedRunupClosePercent: "closed_runup_close_percent", ClosedTrades, Percent, "closed_runup_close over that trough";
    ClosedAverageDrawdownPercent: "closed_average_drawdown_percent", ClosedTrades, Percent, "mean depth of the closed-trade equity's drawdowns, each over its peak";
    ClosedAverageDrawdownDays: "closed_average_drawdown_days", ClosedTrades, Ratio, "mean calendar days of those drawdowns, peak to lowest point";
    ClosedAverageRunupPercent: "closed_average_runup_percent", ClosedTrades, Percent, "mean height of the closed-trade equity's run-ups (trough to the next peak), each over its trough";
    ClosedAverageRunupDays: "closed_average_runup_days", ClosedTrades, Ratio, "mean calendar days of those run-ups, trough to peak";
    ClosedRunupNowPercent: "closed_runup_now_percent", ClosedTrades, Percent, "the run-up of the closed-trade equity still in progress, over its trough";
    ClosedSharpe: "closed_sharpe", ClosedTrades, Ratio, "monthly Sharpe of the equity at bar closes: mean monthly return less the risk-free rate's month, over the returns' deviation";
    ClosedSortino: "closed_sortino", ClosedTrades, Ratio, "monthly Sortino: as closed_sharpe, over the deviation below the risk-free rate's month";
    ClosedCagr: "closed_cagr", ClosedTrades, Percent, "closed_net_profit_percent compounded to a year of 365 calendar days, first bar to last";
    ClosedBuyHold: "closed_buy_hold", ClosedTrades, Money, "the initial capital held in the first entry's symbol from that entry's price to the last";
    ClosedBuyHoldPercent: "closed_buy_hold_percent", ClosedTrades, Percent, "closed_buy_hold over the initial capital";
    ClosedBuyHoldChart: "closed_buy_hold_chart", ClosedTrades, Money, "buy and hold at the last closed row's exit when nothing is open, else closed_buy_hold";
    ClosedOutperformance: "closed_outperformance", ClosedTrades, Percent, "closed_total_return less closed_buy_hold_percent";
    ClosedMarginCalls: "closed_margin_calls", ClosedTrades, Count, "the engine's margin calls: cuts a position short of margin was forced into";
    ClosedAverageMargin: "closed_average_margin", ClosedTrades, Money, "margin the open lots used at each bar's close, averaged from the first entry's bar";
    ClosedMarginEff: "closed_margin_eff", ClosedTrades, Ratio, "closed net profit over closed_average_margin: the margin efficiency";
}

/// Metrics this tree COMPUTES and a run record cannot feed, each with the reason.
///
/// ⚠ **A row here is a refusal that explains itself, not a TODO.** An operator who types a name
/// from `crate::metrics` and gets "unknown metric" concludes they typed it wrong; the truth is that
/// the input does not exist on disk, which is a different problem with a different fix. Adding a
/// row is therefore cheap, and removing one means an input genuinely arrived.
pub const ABSENT: &[(&str, &str)] = &[(
    "exposure",
    "it needs the PER-STEP POSITION SIZES, and TradingRecord carries only the equity curve and \
     the closed-trade ledger — no run record can answer it, so it is declared absent rather than \
     computed against a substitute",
)];
