//! The account-wide figures of closed-trade accounting: drawdowns and run-ups, the monthly ratios, the
//! returns and buy and hold, over the ledger's own equity. Pure arithmetic on what the ledger recorded;
//! [`super::TradeClosedLedger::metrics`] is the one caller.

use serde::{Deserialize, Serialize};

/// The reference's yearly risk-free rate when a run states none, a fraction: 2%.
pub const DEFAULT_RISK_FREE_RATE: f64 = 0.02;

/// A year of calendar days, for the compound annual growth rate.
const YEAR_DAYS: f64 = 365.0;

/// How a yearly risk-free rate becomes a monthly one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TradeClosedAccountMonthlyRate {
    /// `rate / 12`.
    Simple,
    /// `(1 + rate)^(1/12) - 1`.
    Compound,
}

/// What a deviation's sum of squares is divided by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TradeClosedAccountDivisor {
    /// The number of months, `N`.
    Population,
    /// `N - 1`.
    Sample,
}

/// How the monthly Sharpe and Sortino read the reference's formula where its documentation is silent:
/// `(mean monthly return - monthly risk-free rate) / deviation`, the Sortino's deviation over the months
/// below that rate (every month in the count, the others as zero). The documentation states neither
/// a yearly scaling, nor how the yearly rate becomes a monthly one, nor the divisor, so each is a
/// choice here and [`Self::DOCUMENTED`] is the formula as written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TradeClosedAccountRatio {
    /// Times `sqrt(12)`, a yearly figure.
    pub annualised: bool,
    pub monthly_rate: TradeClosedAccountMonthlyRate,
    pub divisor: TradeClosedAccountDivisor,
}

impl TradeClosedAccountRatio {
    /// The formula as the reference documents it: a monthly ratio, the rate divided by twelve, the
    /// sum of squares by the number of months (its formula names `N` and no `N - 1`).
    pub const DOCUMENTED: Self = Self {
        annualised: false,
        monthly_rate: TradeClosedAccountMonthlyRate::Simple,
        divisor: TradeClosedAccountDivisor::Population,
    };
}

impl Default for TradeClosedAccountRatio {
    fn default() -> Self {
        Self::DOCUMENTED
    }
}

/// What the account-wide figures are measured against.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TradeClosedAccountTerms {
    /// The run's starting cash: the base of the percent figures and of the first month's return.
    pub initial_capital: f64,
    /// A yearly fraction, `0.02` for 2%.
    pub risk_free_rate: f64,
    pub reading: TradeClosedAccountRatio,
    /// The margin a long must carry, a fraction of its value (`1.0` all of it); `0.0` uses none.
    pub margin_long: f64,
    /// [`Self::margin_long`] for a short.
    pub margin_short: f64,
}

impl TradeClosedAccountTerms {
    /// `initial_capital` at the default rate and the documented reading.
    pub fn new(initial_capital: f64) -> Self {
        Self {
            initial_capital,
            risk_free_rate: DEFAULT_RISK_FREE_RATE,
            reading: TradeClosedAccountRatio::DOCUMENTED,
            margin_long: 0.0,
            margin_short: 0.0,
        }
    }
}

/// The account-wide figures. Money is the account's; a `_pct` field is a fraction; a `_days` field is
/// calendar days.
///
/// Two equities, as the reference keeps them. The EQUITY at a bar is the initial capital, the closed
/// rows' net, and the open lots' P&L less the entry commission they carry, at the bar's close or at
/// its extreme. The CLOSED-TRADE EQUITY is the initial capital and the closed rows' net after each
/// closed row, from the first one: the reference's close-to-close series (a closing price is a
/// trade's close, not a bar's), measured on its own reports (`lib.rs`'s "What the reference
/// was measured to do").
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct TradeClosedAccountStatistics {
    /// The closed rows' net plus the open lots' P&L at the last price, each less its entry commission.
    pub total_pnl: f64,
    /// `total_pnl` over the initial capital.
    pub total_return: f64,
    /// The closed rows' net over the initial capital.
    pub net_profit_percent: f64,
    /// Max drawdown (intrabar): the deepest fall from the highest closed-trade equity before a bar
    /// (the initial capital at first) to the equity at that bar's adverse extreme.
    pub drawdown: f64,
    /// [`Self::drawdown`] over the peak it fell from.
    pub drawdown_percent: f64,
    /// [`Self::drawdown`] over the initial capital.
    pub drawdown_init_percent: f64,
    /// Max run-up (intrabar), the mirror: the highest rise from the lowest closed-trade equity before
    /// a bar to the equity at that bar's favourable extreme.
    pub runup: f64,
    /// [`Self::runup`] over the trough it rose from.
    pub runup_percent: f64,
    /// [`Self::runup`] over the initial capital.
    pub runup_init_percent: f64,
    /// Max drawdown (close-to-close): the deepest fall of the closed-trade equity below its running peak.
    pub drawdown_close: f64,
    /// [`Self::drawdown_close`] over that peak.
    pub drawdown_close_percent: f64,
    /// Max run-up (close-to-close): the highest of its run-ups ([`phases`]), from a drawdown's lowest
    /// point (or the first row) to the next peak, or to the last row.
    pub runup_close: f64,
    /// [`Self::runup_close`] over that trough.
    pub runup_close_percent: f64,
    /// The mean depth of the closed-trade equity's drawdowns, each over its peak (see [`phases`]).
    pub average_drawdown_percent: f64,
    /// Their mean length, from the peak to the lowest point.
    pub average_drawdown_days: f64,
    /// The mean height of its run-ups, each over its trough.
    pub average_runup_percent: f64,
    /// Their mean length, from the trough to the peak.
    pub average_runup_days: f64,
    /// The run-up in progress at the last closed row, over its trough.
    pub runup_now_percent: f64,
    /// Monthly Sharpe ratio of the equity at bar closes, under the ledger's [`TradeClosedAccountRatio`].
    pub sharpe: f64,
    /// Monthly Sortino ratio, likewise.
    pub sortino: f64,
    /// Compound annual growth of [`Self::net_profit_percent`] over the calendar days from the first bar
    /// to the last, in years of 365 days.
    pub cagr: f64,
    /// The initial capital put into the first entry's symbol at that entry's price and held to the
    /// last price, no commission.
    pub buy_hold: f64,
    /// [`Self::buy_hold`] over the initial capital.
    pub buy_hold_percent: f64,
    /// Buy and hold where the equity's line ends: at the last closed row's exit price when nothing is
    /// open at the end (the closed-trade equity's last point), else [`Self::buy_hold`].
    pub buy_hold_chart: f64,
    /// `total_return - buy_hold_percent`, a fraction (percentage points).
    pub outperformance: f64,
    /// The engine's margin calls: the cuts a short margin forced (`vike_simulator::ShortfallCover`).
    pub margin_calls: usize,
    /// The margin the open lots used at each bar's close (their value at the close times
    /// [`TradeClosedAccountTerms::margin_long`] or `margin_short`), averaged over the bars from the first
    /// entry's to the last.
    pub average_margin: f64,
    /// The closed rows' net over [`Self::average_margin`]: the reference's margin efficiency.
    pub margin_eff: f64,
}

/// `part / base`, zero when the base is not positive.
pub(super) fn share(part: f64, base: f64) -> f64 {
    if base > 0.0 { part / base } else { 0.0 }
}

/// `vike_math::statistics::mean`, with this report's `0.0` for no values.
fn mean(xs: impl Iterator<Item = f64>) -> f64 {
    let xs: Vec<f64> = xs.collect();
    if xs.is_empty() { 0.0 } else { vike_math::statistics::mean(xs.iter().copied()) }
}

/// The deepest fall of `values` below their running peak, and that peak; the first value starts it.
pub(super) fn deepest_fall(values: impl Iterator<Item = f64>) -> (f64, f64) {
    let (mut peak, mut fall, mut from) = (f64::NEG_INFINITY, 0.0, 0.0);
    for v in values {
        peak = peak.max(v);
        if peak - v > fall {
            (fall, from) = (peak - v, peak);
        }
    }
    (fall, from)
}

/// One closing fill on the closed-trade equity: its time, the lowest value its rows passed through,
/// and its last.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Close {
    pub timestamp: i64,
    pub low: f64,
    pub end: f64,
}

/// One drawdown or run-up: its size over its peak (a drawdown) or its trough (a run-up), its days,
/// its size in money.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Phase {
    pub percent: f64,
    pub days: f64,
    pub money: f64,
}

/// The growth and decline of the closed-trade equity, as the reference measures it.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Phases {
    /// Each drawdown, its days from the peak to the lowest point.
    pub declines: Vec<Phase>,
    /// Each run-up, its days from the trough to the peak.
    pub rises: Vec<Phase>,
    /// The run-up in progress at the end, over its trough.
    pub now_rise: f64,
}

fn decline(peak: (i64, f64), low: (i64, f64)) -> Phase {
    Phase {
        percent: share(peak.1 - low.1, peak.1),
        days: days(peak.0, low.0),
        money: peak.1 - low.1,
    }
}

fn rise(trough: (i64, f64), top: (i64, f64)) -> Phase {
    Phase {
        percent: share(top.1 - trough.1, trough.1),
        days: days(trough.0, top.0),
        money: top.1 - trough.1,
    }
}

/// The phases of the closed-trade equity, from `start` (the first closed row) through each closing
/// fill. A drawdown opens on a fill that ends below the running peak and closes on the first fill
/// that ends back at it; its lowest point counts every row on the way, so a fill's rows that dip and
/// recover inside it open none. A run-up runs from a drawdown's lowest point (or the start) to the
/// peak the next drawdown falls from; at the end, the one in progress runs to the last value.
pub(super) fn phases(start: (i64, f64), closes: &[Close]) -> Phases {
    let mut out = Phases::default();
    let (mut peak, mut low, mut rise_from) = (start, start, start);
    let mut in_drawdown = false;
    for c in closes {
        if in_drawdown {
            if c.low < low.1 {
                low = (c.timestamp, c.low);
            }
            if c.end >= peak.1 {
                out.declines.push(decline(peak, low));
                (in_drawdown, rise_from, peak) = (false, low, (c.timestamp, c.end));
            }
        } else if c.end >= peak.1 {
            peak = (c.timestamp, c.end);
        } else {
            if peak.1 > rise_from.1 {
                out.rises.push(rise(rise_from, peak));
            }
            (in_drawdown, low) = (true, (c.timestamp, c.low.min(c.end)));
        }
    }
    let end = closes.last().map_or(start, |c| (c.timestamp, c.end));
    let from = if in_drawdown {
        out.declines.push(decline(peak, low));
        low
    } else {
        rise_from
    };
    let top = if in_drawdown { end } else { peak };
    if top.1 > from.1 {
        let now = rise(from, top);
        out.now_rise = now.percent;
        out.rises.push(now);
    }
    out
}

/// The span from `from_ms` to `to_ms` in days, as a fraction.
pub(super) fn days(from_ms: i64, to_ms: i64) -> f64 {
    (to_ms - from_ms) as f64 / vike_model::MS_PER_DAY_F64
}

/// The phases' means: depth and days of the drawdowns, height and days of the run-ups.
pub(super) fn phase_means(p: &Phases) -> [f64; 4] {
    [
        mean(p.declines.iter().map(|d| d.percent)),
        mean(p.declines.iter().map(|d| d.days)),
        mean(p.rises.iter().map(|r| r.percent)),
        mean(p.rises.iter().map(|r| r.days)),
    ]
}

/// The run-up of the largest percent, none when there is no run-up.
pub(super) fn highest_rise(p: &Phases) -> Option<Phase> {
    p.rises.iter().copied().reduce(|a, b| if b.percent > a.percent { b } else { a })
}

/// **Each calendar month's last close so far** (UTC), kept as the closes come: all the monthly returns read of a
/// run's closes, so a ledger keeps a value a month where it kept one a bar (4 MB of them over 250,000 bars, read
/// once at the end).
#[derive(Debug, Clone, PartialEq)]
pub(super) struct MonthEnds {
    /// The first and the last millisecond of the month the last close opened; before a close, a span no
    /// millisecond is in.
    month: (i64, i64),
    /// Each month's last close, in the order the months opened.
    ends: Vec<f64>,
}

impl Default for MonthEnds {
    fn default() -> Self {
        Self { month: (1, 0), ends: Vec::new() }
    }
}

impl MonthEnds {
    /// A close worth `v` at `t`: its month's last so far. A close inside the month of the last close that opened
    /// one splits no date (`utc_month`).
    ///
    /// How often: once per bar close a ledger samples (`super::TradeClosedLedger::mark_close`).
    #[inline]
    pub(super) fn note(&mut self, t: i64, v: f64) {
        if (self.month.0..=self.month.1).contains(&t)
            && let Some(end) = self.ends.last_mut()
        {
            *end = v;
        } else {
            self.open(t, v);
        }
    }

    /// `t` opens a month, whose first close is worth `v`.
    ///
    /// How often: once per calendar month of a run's closes, and per close stamped outside the last month opened.
    #[cold]
    fn open(&mut self, t: i64, v: f64) {
        self.month = utc_month(t);
        self.ends.push(v);
    }

    /// Each month's return: its last close, as `equity` reads it (the ledger's are less the initial capital), over
    /// the month before's, the first month's over `start`. A month with no close is no month.
    pub(super) fn returns(&self, start: f64, equity: impl Fn(f64) -> f64) -> Vec<f64> {
        let mut before = start;
        (self.ends.iter())
            .map(|&end| {
                let v = equity(end);
                let r = if before > 0.0 && v.is_finite() { v / before - 1.0 } else { 0.0 };
                before = v;
                r
            })
            .collect()
    }
}

/// The first and the last millisecond of the UTC calendar month `t` falls in: the year and month
/// `vike_model::time::utc_parts(t)` splits it into (`vike_analytics::periods::period_key(t, "monthly")`'s
/// month), each end held to what an `i64` holds.
fn utc_month(t: i64) -> (i64, i64) {
    let day = t.div_euclid(vike_model::MS_PER_DAY);
    let (year, month, day_of_month) = vike_utility::calendar::civil_from_days(day);
    let first = day - i64::from(day_of_month - 1);
    let (next_year, next_month) = if month == 12 { (year + 1, 1) } else { (year, month + 1) };
    let next = vike_utility::calendar::days_from_civil(next_year, next_month, 1);
    (
        first.checked_mul(vike_model::MS_PER_DAY).unwrap_or(i64::MIN),
        next.checked_mul(vike_model::MS_PER_DAY).map_or(i64::MAX, |ms| ms - 1),
    )
}

/// The monthly Sharpe and Sortino ratios of `returns` at a yearly risk-free `rate`, read by `reading`;
/// `0.0` for fewer months than the divisor needs or no deviation.
pub(super) fn sharpe_sortino(
    returns: &[f64],
    rate: f64,
    reading: TradeClosedAccountRatio,
) -> (f64, f64) {
    let n = returns.len();
    let ddof = match reading.divisor {
        TradeClosedAccountDivisor::Population => 0.0,
        TradeClosedAccountDivisor::Sample => 1.0,
    };
    let divisor = n as f64 - ddof;
    if n == 0 || divisor <= 0.0 {
        return (0.0, 0.0);
    }
    let rf = match reading.monthly_rate {
        TradeClosedAccountMonthlyRate::Simple => rate / 12.0,
        TradeClosedAccountMonthlyRate::Compound => libm::pow(1.0 + rate, 1.0 / 12.0) - 1.0,
    };
    let (m, variance) = vike_math::statistics::mean_variance(returns.iter().copied(), ddof);
    let sd = variance.sqrt();
    let down = vike_math::statistics::downside_variance(returns, rf, ddof).sqrt();
    let scale = if reading.annualised { 12f64.sqrt() } else { 1.0 };
    let ratio = |dev: f64| if dev > 0.0 { (m - rf) / dev * scale } else { 0.0 };
    (ratio(sd), ratio(down))
}

/// Compound annual growth of a `total_return` over `span_days` calendar days, by
/// `vike_math::time_series::compound_annual_growth_rate` (`-1` when the account is gone); `0` over no time
/// and where the law cannot annualise (a span of under nine hours, or a power that overflows), never infinity.
pub(super) fn cagr(total_return: f64, span_days: f64) -> f64 {
    if span_days <= 0.0 {
        return 0.0;
    }
    vike_math::time_series::compound_annual_growth_rate(1.0 + total_return, YEAR_DAYS / span_days)
        .unwrap_or(0.0)
}

#[path = "account_tests.rs"]
#[cfg(test)]
mod account_tests;
