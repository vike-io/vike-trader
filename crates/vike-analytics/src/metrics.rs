//! Performance metrics computed from an equity curve and the trade list.
//! Exact port of `analysis/metrics.py` — pure functions over slices.
//!
//! PARITY: metrics composed of {+,−,×,÷,abs,compare} are bit-gated; anything through
//! sqrt/pow/log (sharpe, sortino, calmar, cagr, ulcer, k_ratio) is gated at ≤1e-12
//! relative (CPython libm vs this crate's `libm` may differ in the last ulp — plan §5).
//! Python `x ** e` is mirrored as a `pow` CALL to minimize divergence. A square is
//! `vike_math::powers::square` since 2026-11-19, the same bits as the `libm::pow(x, 2.0)` it replaced
//! (the `libm` crate's `y == 2` branch is `x * x`).
//!
//! ⚠ That call is `libm::pow`, NOT `f64::powf`, and every `ln`/`exp` here is `libm::log`/
//! `libm::exp` for the same reason: `f64`'s transcendentals are the PLATFORM's libm, which IEEE
//! 754 does not require to be correctly rounded, so the same curve produced different numbers on
//! Windows and Linux. The crate doc's "Cross-platform determinism" section carries the decision,
//! what it costs, and the gate that holds it.

use vike_model::Trade;

use vike_math::powers::{cube, fourth_power, square};
use vike_math::regression::slope_t_value_on_index_of_sums;
use vike_math::statistics::{
    mean, mean_variance, mean_variance_of_power_sums, percentile_position,
    percentiles_by_selection, sample_moments_of_power_sums, squared_shortfall,
};
use vike_math::summation::{CompensatedSumsSixteenLanes, compensated_sum};
use vike_math::time_series::drawdown_fraction;

/// Fractional return from first to last equity point (0.01 == 1%).
pub fn total_return(equity_curve: &[f64]) -> f64 {
    if equity_curve.len() < 2 || equity_curve[0] == 0.0 {
        return 0.0;
    }
    equity_curve[equity_curve.len() - 1] / equity_curve[0] - 1.0
}

/// Per-bar simple returns (`e[i]/e[i-1] - 1`), SKIPPING zero-denominator steps.
/// The canonical primitive behind sharpe / sortino / omega.
pub fn returns(equity_curve: &[f64]) -> Vec<f64> {
    let mut out = Vec::new();
    let Some((_, previous)) = equity_curve.split_last() else { return out };
    let steps = equity_curve[1..].iter().zip(previous);
    if !previous.contains(&0.0) {
        // No step to skip, the usual curve: a return every step, written by a walk that knows its length (one that
        // skips checks the room a step), the same division a step.
        out.extend(steps.map(|(e, p)| e / p - 1.0));
        return out;
    }
    out.reserve(previous.len());
    for (e, p) in steps {
        if *p != 0.0 {
            out.push(e / p - 1.0);
        }
    }
    out
}

/// The steps of a curve: every point after the first, each one with the point before it at its own index.
fn steps(equity_curve: &[f64]) -> &[f64] {
    equity_curve.get(1..).unwrap_or_default()
}

/// One step of a curve, from `previous` to `value`: its simple return, `None` for a step [`returns`] skips (a
/// zero `previous`).
#[inline]
fn step_return(previous: f64, value: f64) -> Option<f64> {
    (previous != 0.0).then_some(value / previous - 1.0)
}

/// How many of a curve's first returns [`moments_shift`] averages, at most: a power of two.
const MOMENTS_SHIFT_RETURNS: usize = 1_024;

/// The value the moments' powers are taken about ([`moment_terms`]): the mean of the curve's first returns, the
/// largest power of two of them up to [`MOMENTS_SHIFT_RETURNS`]; `0.0` for a curve with none. Near the mean
/// whatever the first return is (an outlier there would cost the re-centring its fourth power in bits), and a
/// power of two divides exactly, so a curve of one return repeated sums nothing but zeros (no dispersion,
/// exactly). Read before the walk: at most that many steps.
fn moments_shift(equity_curve: &[f64]) -> f64 {
    let mut first = [0.0; MOMENTS_SHIFT_RETURNS];
    let returns = equity_curve.windows(2).filter_map(|w| step_return(w[0], w[1]));
    let mut n = 0_usize;
    for (slot, r) in first.iter_mut().zip(returns) {
        *slot = r;
        n += 1;
    }
    if n == 0 {
        return 0.0;
    }
    let taken = 1_usize << n.ilog2();
    compensated_sum(first[..taken].iter().copied()) / taken as f64
}

/// Sixteen steps side by side: the row every sum here takes at a time
/// (`vike_math::summation::CompensatedSumsSixteenLanes`, the lanes of decision 0294's amendment of 2026-12-28).
const ROW: usize = 16;

/// Lane `j`'s distance from a row's first step, as the `f64` it converts to ([`KRatioLine::add_row_terms`]).
const LANE_OFFSETS: [f64; ROW] =
    [0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0, 11.0, 12.0, 13.0, 14.0, 15.0];

/// Sixteen steps of a curve from step `start`: `points[j]` is the point step `start + j` reaches and `before[j]`
/// the point before it, for `j < len`. A curve's last row is short, and past `len` both are `0.0`: a step
/// [`returns`] skips, so its every return term is `0.0` too.
struct StepRow<'a> {
    start: usize,
    len: usize,
    points: &'a [f64; ROW],
    before: &'a [f64; ROW],
}

impl StepRow<'_> {
    /// Each step's return ([`step_return`]'s division) and whether [`returns`] keeps it. Out of line, as
    /// `CompensatedSumsSixteenLanes::add_terms` is, so it compiles packed.
    #[inline(never)]
    fn returns(&self) -> StepReturns {
        let mut r = [0.0; ROW];
        let mut kept = [false; ROW];
        for j in 0..ROW {
            r[j] = self.points[j] / self.before[j] - 1.0;
            kept[j] = self.before[j] != 0.0;
        }
        // a fold, not `all`: no early exit, so one packed compare
        let every = self.len == ROW && kept.iter().fold(true, |all, &k| all & k);
        StepReturns { r, kept, every }
    }
}

/// A [`StepRow`]'s returns: `r[j]` is step `j`'s, and `kept[j]` says [`returns`] keeps it (a non-zero point
/// before it, so never past the row's `len`); `every` that all sixteen are kept, a whole row of the usual curve.
struct StepReturns {
    r: [f64; ROW],
    kept: [bool; ROW],
    every: bool,
}

impl StepReturns {
    /// How many of the row's returns [`returns`] keeps.
    #[inline]
    fn count(&self) -> usize {
        if self.every { ROW } else { self.kept.iter().filter(|&&k| k).count() }
    }

    /// Adds `term` of each return kept to sums `first..first + M`, `0.0` in every other lane: a whole row of
    /// kept returns straight off them (`CompensatedSumsSixteenLanes::add_terms`, the loop the processor runs
    /// packed), and only a row with a step [`returns`] skips, or a curve's short last row, through [`Self::rows`].
    /// Two sums a call at most, as five in one loop ran a lane at a time ([`add_moment_rows`]; measured,
    /// 2026-12-29).
    #[inline]
    fn add_terms<const K: usize, const M: usize>(
        &self,
        sums: &mut CompensatedSumsSixteenLanes<K>,
        first: usize,
        term: impl Fn(f64) -> [f64; M],
    ) {
        if self.every {
            sums.add_terms(first, &self.r, |_, r| term(r));
        } else {
            add_rows(sums, first, &self.rows(term));
        }
    }

    /// The rows of `term` over the returns kept, `0.0` in every other lane: `term` of all sixteen, then the
    /// lanes of a step [`returns`] skips cleared.
    fn rows<const M: usize>(&self, term: impl Fn(f64) -> [f64; M]) -> [[f64; ROW]; M] {
        let mut rows = [[0.0; ROW]; M];
        for j in 0..ROW {
            let t = term(self.r[j]);
            for m in 0..M {
                rows[m][j] = t[m];
            }
        }
        for j in 0..ROW {
            if !self.kept[j] {
                for row in &mut rows {
                    row[j] = 0.0;
                }
            }
        }
        rows
    }

    /// Appends the returns kept to `rets`.
    #[inline]
    fn write(&self, rets: &mut Vec<f64>) {
        if self.every {
            rets.extend_from_slice(&self.r);
        } else {
            rets.extend(self.r.iter().zip(&self.kept).filter(|(_, k)| **k).map(|(r, _)| *r));
        }
    }
}

/// **The walk of a curve's steps that every sum here is taken in**, a [`StepRow`] at a time, [`CurveWalk`]'s and
/// each door's alike: step `j`'s terms go to lane `j % 16` of each sum that reads them, and each sum reads its
/// own rows only (`vike_math::summation::CompensatedSumsSixteenLanes`), so a door that keeps fewer sums than
/// [`CurveWalk`] answers the walk's bits for the ones it keeps. A row is handed over whole so each kind of term
/// is written for sixteen steps in one loop, the loop the processor runs packed.
fn walk_step_rows(equity_curve: &[f64], mut row: impl FnMut(&StepRow)) {
    let values = steps(equity_curve);
    let (chunks, rest) = values.as_chunks::<ROW>();
    let (befores, _) = equity_curve.as_chunks::<ROW>();
    for (c, (points, before)) in chunks.iter().zip(befores).enumerate() {
        row(&StepRow { start: c * ROW, len: ROW, points, before });
    }
    if !rest.is_empty() {
        let start = chunks.len() * ROW;
        let (mut points, mut before) = ([0.0; ROW], [0.0; ROW]);
        points[..rest.len()].copy_from_slice(rest);
        before[..rest.len()].copy_from_slice(&equity_curve[start..start + rest.len()]);
        row(&StepRow { start, len: rest.len(), points: &points, before: &before });
    }
}

/// Adds `rows` to `sums` from sum `first` on.
#[inline]
fn add_rows<const K: usize, const M: usize>(
    sums: &mut CompensatedSumsSixteenLanes<K>,
    first: usize,
    rows: &[[f64; ROW]; M],
) {
    for (m, row) in rows.iter().enumerate() {
        sums.add_row(first + m, row);
    }
}

/// One return's part of the four sums [`ReturnsMoments`] is read off: `r` itself, then `r - shift` squared,
/// cubed and to the fourth power (`vike_math::statistics::sample_moments_of_power_sums`); the first two are
/// [`ReturnsMeanVariance`]'s.
#[inline]
fn moment_terms(r: f64, shift: f64) -> [f64; 4] {
    let d = r - shift;
    [r, square(d), cube(d), fourth_power(d)]
}

/// Adds a row's [`moment_terms`] to sums `0..4`, two of them a call ([`StepReturns::add_terms`] says why): the
/// first two as [`ReturnsMeanVariance::of_curve`] adds them, then the other two.
#[inline]
fn add_moment_rows<const K: usize>(
    sums: &mut CompensatedSumsSixteenLanes<K>,
    returns: &StepReturns,
    shift: f64,
) {
    let terms = |r| moment_terms(r, shift);
    returns.add_terms(sums, 0, |r| [terms(r)[0], terms(r)[1]]);
    returns.add_terms(sums, 2, |r| [terms(r)[2], terms(r)[3]]);
}

/// The mean and the sample variance (ddof 1) of a curve's [`returns`], read off the first two of
/// [`ReturnsMoments`]' sums (`vike_math::statistics::mean_variance_of_power_sums`): what [`sharpe`],
/// [`risk_return_ratio`] and [`returns_volatility`] read, so each of those doors walks two sums and answers the
/// report's bits. Each metric keeps its own guard, so each answers what its door answers.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ReturnsMeanVariance {
    n: usize,
    pub(crate) mean: f64,
    variance: f64,
}

impl ReturnsMeanVariance {
    /// The mean and variance of the curve's returns alone, a door's walk: [`CurveWalk`]'s first two sums, so
    /// its bits.
    pub(crate) fn of_curve(equity_curve: &[f64]) -> Self {
        let shift = moments_shift(equity_curve);
        let mut sums = CompensatedSumsSixteenLanes::<2>::default();
        let mut n = 0;
        walk_step_rows(equity_curve, |row| {
            let returns = row.returns();
            n += returns.count();
            returns.add_terms(&mut sums, 0, |r| {
                let [r, d2, ..] = moment_terms(r, shift);
                [r, d2]
            });
        });
        let (mean, variance) = mean_variance_of_power_sums(n, shift, sums.totals());
        Self { n, mean, variance }
    }

    /// How many returns these were summed over.
    pub(crate) fn n(&self) -> usize {
        self.n
    }

    /// `mean / std`, `None` for fewer than two returns or no dispersion.
    fn mean_over_deviation(&self) -> Option<f64> {
        if self.n < 2 {
            return None;
        }
        let std = self.variance.sqrt();
        (std != 0.0).then_some(self.mean / std)
    }

    /// [`sharpe`].
    pub(crate) fn sharpe(&self, periods_per_year: f64) -> f64 {
        self.mean_over_deviation().map_or(0.0, |ratio| ratio * periods_per_year.sqrt())
    }

    /// [`risk_return_ratio`].
    pub(crate) fn risk_return_ratio(&self) -> f64 {
        self.mean_over_deviation().unwrap_or(0.0)
    }

    /// [`returns_volatility`].
    pub(crate) fn volatility(&self, periods_per_year: f64) -> f64 {
        if self.n < 2 { 0.0 } else { self.variance.sqrt() * periods_per_year.sqrt() }
    }
}

/// The mean, the sample variance (ddof 1), the skewness and the excess kurtosis of a curve's [`returns`], read
/// off ONE walk's sums (the owner's ruling of 2026-12-29: a report's metrics in one walk; decision 0294's
/// amendment of that day) for every metric that reads them: [`ReturnsMeanVariance`]'s, [`returns_skewness`],
/// [`returns_kurtosis`] and [`sortino`]'s mean.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ReturnsMoments {
    pub(crate) mean_variance: ReturnsMeanVariance,
    pub(crate) skewness: f64,
    pub(crate) kurtosis: f64,
}

impl ReturnsMoments {
    /// The moments of `n` returns from their [`moment_terms`] sums about `shift`. Fewer than two returns answer
    /// NaN here and are read by no metric: every guard is on `n` first.
    fn of_sums(n: usize, shift: f64, sums: [f64; 4]) -> Self {
        let (mean, variance, skewness, kurtosis) = sample_moments_of_power_sums(n, shift, sums);
        Self { mean_variance: ReturnsMeanVariance { n, mean, variance }, skewness, kurtosis }
    }

    /// The moments of the curve's returns alone, a door's walk: [`CurveWalk`]'s four sums of them, so its bits.
    pub(crate) fn of_curve(equity_curve: &[f64]) -> Self {
        let shift = moments_shift(equity_curve);
        let mut sums = CompensatedSumsSixteenLanes::<4>::default();
        let mut n = 0;
        walk_step_rows(equity_curve, |row| {
            let returns = row.returns();
            n += returns.count();
            add_moment_rows(&mut sums, &returns, shift);
        });
        Self::of_sums(n, shift, sums.totals())
    }
}

/// **The ONE walk of an equity curve that a report reads** (the owner's ruling of 2026-12-29: «Метрики считать за
/// 1 обход плюс 1 выбор квантилей»; decision 0294's amendment of that day): each point once, for the drawdown and
/// the Ulcer Index ([`UlcerWalk`]) and the K-ratio's log equity ([`KRatioLine`]), and each step's return once, for
/// its moments ([`ReturnsMoments`]), [`sortino`]'s downside and [`omega`]'s gains and losses at `omega_threshold`,
/// written into the buffer the tail statistics then select their quantiles in. Every sum is a door's own term in
/// the door's lane ([`walk_step_rows`]), so each statistic is its door's bits. Before it, [`moments_shift`] reads
/// the first steps, [`MOMENTS_SHIFT_RETURNS`] at most.
///
/// How often: once per report (`TradingResults::from_record`).
#[derive(Debug, Clone, Copy)]
pub(crate) struct CurveWalk {
    pub(crate) moments: ReturnsMoments,
    /// [`sortino_of_sums`]'s downside sum.
    pub(crate) downside: f64,
    /// [`omega_of_sums`]'s two sums.
    pub(crate) omega_gains: f64,
    pub(crate) omega_losses: f64,
    /// The curve's own [`max_drawdown`] (a record kept by time reads its path's instead).
    pub(crate) max_drawdown: f64,
    pub(crate) ulcer_index: f64,
    pub(crate) k_ratio: f64,
}

impl CurveWalk {
    /// Walk `equity_curve`, writing its [`returns`] into `rets`, emptied first.
    pub(crate) fn of(equity_curve: &[f64], omega_threshold: f64, rets: &mut Vec<f64>) -> Self {
        rets.clear();
        rets.reserve(equity_curve.len().saturating_sub(1));
        let shift = moments_shift(equity_curve);
        let line = KRatioLine::of(equity_curve);
        let mut ulcer = UlcerWalk::default();
        let mut positive = false;
        if let Some(&first) = equity_curve.first() {
            ulcer.push(first);
            positive = first > 0.0;
        }
        let mut sums = CompensatedSumsSixteenLanes::<10>::default();
        walk_step_rows(equity_curve, |row| {
            let returns = row.returns();
            returns.write(rets);
            add_moment_rows(&mut sums, &returns, shift);
            returns.add_terms(&mut sums, 4, |r| [squared_shortfall(r, 0.0)]);
            returns.add_terms(&mut sums, 5, |r| omega_terms(r, omega_threshold));
            line.add_row_terms(&mut sums, 7, row);
            for &value in &row.points[..row.len] {
                ulcer.push(value);
                positive &= value > 0.0;
            }
        });
        let [sum, s2, s3, s4, downside, omega_gains, omega_losses, y, yy, xy] = sums.totals();
        let k_ratio = match (equity_curve.len() < 2, positive) {
            (true, _) => 0.0,
            (false, true) => line.k_ratio([y, yy, xy]),
            (false, false) => k_ratio_of_positive_points(equity_curve),
        };
        let (max_drawdown, ulcer_index) = ulcer.max_drawdown_and_ulcer_index();
        CurveWalk {
            moments: ReturnsMoments::of_sums(rets.len(), shift, [sum, s2, s3, s4]),
            downside,
            omega_gains,
            omega_losses,
            max_drawdown,
            ulcer_index,
            k_ratio,
        }
    }
}

/// Fraction of trades with positive PnL (0..1).
pub fn win_rate(trades: &[Trade]) -> f64 {
    if trades.is_empty() {
        return 0.0;
    }
    let wins = trades.iter().filter(|t| t.pnl > 0.0).count();
    wins as f64 / trades.len() as f64
}

/// One closed trade's price move from its entry to its exit, in the trade's own direction, as a fraction of the
/// entry price (0.02 == 2%): what the position earned on the price before commissions, whatever money the contract
/// settles in. Not finite for an entry price of zero.
pub fn trade_return(trade: &Trade) -> f64 {
    let moved = trade.exit_price / trade.entry_price - 1.0;
    if trade.is_long { moved } else { -moved }
}

/// Largest peak-to-trough drop as a positive fraction of the peak (0.2 == 20%).
pub fn max_drawdown(equity_curve: &[f64]) -> f64 {
    let mut walk = DrawdownWalk::default();
    for &v in equity_curve {
        walk.push(v);
    }
    walk.worst()
}

/// [`max_drawdown`]'s walk one value at a time, for a producer that sees a curve it does not keep: the tick lane folds
/// every event's equity through it and keeps one close a step (`vike_simulator::EquitySampling::ByTime`), so the
/// drawdown it reports is the whole path's, to the bit. The peak runs from the first value; a drop counts only under a
/// positive peak.
#[derive(Debug, Clone, Copy)]
pub struct DrawdownWalk {
    peak: f64,
    worst: f64,
}

impl Default for DrawdownWalk {
    fn default() -> Self {
        // `NEG_INFINITY.max(v)` is `v`, so the first push starts the peak where the slice walk started it.
        Self { peak: f64::NEG_INFINITY, worst: 0.0 }
    }
}

impl DrawdownWalk {
    /// The next value of the curve, and how far it stands below the peak so far, as a positive fraction of that
    /// peak (`0.0` at a new peak, and while the peak is not positive): the curve's drawdown at this value, the
    /// underwater line a chart draws.
    pub fn push(&mut self, v: f64) -> f64 {
        // Two compares where two `f64::max` stood, the same answers at a fraction of the cost (a `max` has a NaN
        // rule to honour on every value). The peak is never NaN (it starts at -inf and a NaN `v` loses the compare,
        // as it lost the max); `worst` neither (a NaN drop loses too). A tie can only differ in the sign of a zero
        // peak, which measures no drop either way.
        if v > self.peak {
            self.peak = v;
        }
        // `worst` starts at 0 and only grows, so folding the `0.0` of a non-positive peak in moves nothing.
        let drop = drawdown_fraction(self.peak, v).unwrap_or(0.0);
        if drop > self.worst {
            self.worst = drop;
        }
        drop
    }

    /// The largest drop so far, as [`max_drawdown`] answers it over the values pushed.
    pub fn worst(&self) -> f64 {
        self.worst
    }
}

/// Gross profit / gross loss. `inf` when there are no losing trades.
pub fn profit_factor(trades: &[Trade]) -> f64 {
    let gross_profit: f64 = compensated_sum(trades.iter().filter(|t| t.pnl > 0.0).map(|t| t.pnl));
    let gross_loss: f64 = -compensated_sum(trades.iter().filter(|t| t.pnl < 0.0).map(|t| t.pnl));
    if gross_loss == 0.0 {
        return if gross_profit > 0.0 { f64::INFINITY } else { 0.0 };
    }
    gross_profit / gross_loss
}

/// Annualized Sortino ratio (target = 0, risk-free = 0).
pub fn sortino(equity_curve: &[f64], periods_per_year: f64) -> f64 {
    if equity_curve.len() < 2 {
        return 0.0;
    }
    // the mean's sum and the downside's: [`CurveWalk`]'s rows of them, in its lanes
    let mut sums = CompensatedSumsSixteenLanes::<2>::default();
    let mut n = 0;
    walk_step_rows(equity_curve, |row| {
        let returns = row.returns();
        n += returns.count();
        returns.add_terms(&mut sums, 0, |r| [r, squared_shortfall(r, 0.0)]);
    });
    let [sum, downside] = sums.totals();
    sortino_of_sums(n, sum / n as f64, downside, periods_per_year)
}

/// [`sortino`] of `n` returns from their mean `average` and the sum of their squared shortfalls below zero
/// (`vike_math::statistics::downside_variance`'s sum, ddof 1).
pub(crate) fn sortino_of_sums(n: usize, average: f64, downside: f64, periods_per_year: f64) -> f64 {
    if n < 2 {
        return 0.0;
    }
    let downside_dev = (downside / (n as f64 - 1.0)).sqrt();
    if downside_dev == 0.0 {
        return 0.0;
    }
    (average / downside_dev) * periods_per_year.sqrt()
}

/// Annualized return (CAGR) divided by max drawdown. It is also the MAR ratio: a `mar_ratio` of the
/// same formula stood beside it until 2026-11-09 and was removed, so this is the one spelling.
pub fn calmar(equity_curve: &[f64], periods_per_year: f64) -> f64 {
    calmar_of_drawdown(equity_curve, periods_per_year, max_drawdown(equity_curve))
}

/// [`calmar`] at the maximum drawdown `mdd` the caller holds: a curve kept by time is not where its drawdown was
/// measured (`crate::record::TradingRecord::max_drawdown`).
pub(crate) fn calmar_of_drawdown(equity_curve: &[f64], periods_per_year: f64, mdd: f64) -> f64 {
    if equity_curve.len() < 3 {
        return 0.0;
    }
    // Python catches OverflowError; `cagr` answers 0.0 where the law cannot annualise, and -1.0 for a total loss
    // (so a blown-up account's Calmar is its -100% over its drawdown, no longer 0.0).
    let c = cagr(equity_curve, periods_per_year);
    if mdd == 0.0 {
        return if c > 0.0 { f64::INFINITY } else { 0.0 };
    }
    c / mdd
}

/// Omega ratio of per-bar returns: gains above `threshold` / losses below it.
pub fn omega(equity_curve: &[f64], threshold: f64) -> f64 {
    if equity_curve.len() < 2 {
        return 0.0;
    }
    // Its terms straight off the row's points, each step's return taken inside its term: the walk's terms in the
    // walk's lanes, a step `returns` skips adding `0.0`, at 25 instructions a point where the returns written out
    // first ran 26 (measured, 2026-12-29).
    let mut sums = CompensatedSumsSixteenLanes::<2>::default();
    walk_step_rows(equity_curve, |row| {
        sums.add_terms(0, row.points, |j, point| {
            step_return(row.before[j], point).map_or([0.0; 2], |r| omega_terms(r, threshold))
        });
    });
    let [gains, losses] = sums.totals();
    omega_of_sums(gains, losses)
}

/// One return's part of [`omega`]'s two sums, its gain above `threshold` and its loss below it: ONE walk keeps
/// both sums, and a return on the other side of the threshold adds `+0.0` to a sum where two filtered walks
/// skipped it. That `+0.0` moves no bit: a compensated sum starts at `+0.0` and neither its sum nor its carry can
/// become `-0.0`, so `+0.0` leaves a finite sum and its carry as they were, and a sum already infinite or NaN
/// keeps the total it had. What goes is the coin-toss branch a return cost each filter.
#[inline]
fn omega_terms(r: f64, threshold: f64) -> [f64; 2] {
    [
        if r > threshold { r - threshold } else { 0.0 },
        if r < threshold { threshold - r } else { 0.0 },
    ]
}

/// [`omega`] from the sums of its gains and losses ([`omega_terms`]).
pub(crate) fn omega_of_sums(gains: f64, losses: f64) -> f64 {
    if losses == 0.0 {
        return if gains > 0.0 { f64::INFINITY } else { 0.0 };
    }
    gains / losses
}

/// Annualized Sharpe of per-bar returns (risk-free = 0). 0.0 if variance is 0.
pub fn sharpe(equity_curve: &[f64], periods_per_year: f64) -> f64 {
    if equity_curve.len() < 2 {
        return 0.0;
    }
    ReturnsMeanVariance::of_curve(equity_curve).sharpe(periods_per_year)
}

pub fn net_profit(trades: &[Trade]) -> f64 {
    compensated_sum(trades.iter().map(|t| t.pnl))
}

pub fn gross_profit(trades: &[Trade]) -> f64 {
    compensated_sum(trades.iter().filter(|t| t.pnl > 0.0).map(|t| t.pnl))
}

pub fn gross_loss(trades: &[Trade]) -> f64 {
    -compensated_sum(trades.iter().filter(|t| t.pnl < 0.0).map(|t| t.pnl))
}

pub fn total_commissions(trades: &[Trade]) -> f64 {
    compensated_sum(trades.iter().map(|t| t.commissions))
}

/// Average gross PnL per trade (0.0 if there are no trades).
pub fn expected_payoff(trades: &[Trade]) -> f64 {
    if trades.is_empty() { 0.0 } else { net_profit(trades) / trades.len() as f64 }
}

/// Total return / max drawdown. `inf` when there's no drawdown.
pub fn recovery_factor(equity_curve: &[f64]) -> f64 {
    recovery_factor_of_drawdown(equity_curve, max_drawdown(equity_curve))
}

/// [`recovery_factor`] at the maximum drawdown the caller holds ([`calmar_of_drawdown`]'s reason).
pub(crate) fn recovery_factor_of_drawdown(equity_curve: &[f64], drawdown: f64) -> f64 {
    if drawdown == 0.0 {
        return if total_return(equity_curve) > 0.0 { f64::INFINITY } else { 0.0 };
    }
    total_return(equity_curve) / drawdown
}

fn max_run(trades: &[Trade], win: bool) -> usize {
    let mut best = 0usize;
    let mut run = 0usize;
    for t in trades {
        let hit = if win { t.pnl > 0.0 } else { t.pnl < 0.0 };
        run = if hit { run + 1 } else { 0 };
        best = best.max(run);
    }
    best
}

pub fn consecutive_wins(trades: &[Trade]) -> usize {
    max_run(trades, true)
}

pub fn consecutive_losses(trades: &[Trade]) -> usize {
    max_run(trades, false)
}

pub fn largest_win(trades: &[Trade]) -> f64 {
    let wins: Vec<f64> = trades.iter().filter(|t| t.pnl > 0.0).map(|t| t.pnl).collect();
    if wins.is_empty() { 0.0 } else { wins.iter().copied().fold(f64::NEG_INFINITY, f64::max) }
}

pub fn largest_loss(trades: &[Trade]) -> f64 {
    let losses: Vec<f64> = trades.iter().filter(|t| t.pnl < 0.0).map(|t| t.pnl).collect();
    if losses.is_empty() { 0.0 } else { losses.iter().copied().fold(f64::INFINITY, f64::min) }
}

pub fn average_win(trades: &[Trade]) -> f64 {
    let wins: Vec<f64> = trades.iter().filter(|t| t.pnl > 0.0).map(|t| t.pnl).collect();
    if wins.is_empty() { 0.0 } else { mean(wins.iter().copied()) }
}

pub fn average_loss(trades: &[Trade]) -> f64 {
    let losses: Vec<f64> = trades.iter().filter(|t| t.pnl < 0.0).map(|t| t.pnl).collect();
    if losses.is_empty() { 0.0 } else { mean(losses.iter().copied()) }
}

/// CAGR: (final/first)^(periods_per_year/n) - 1, the formula and its bounds being
/// `vike_math::time_series::compound_annual_growth_rate` (a total loss, `final <= 0`, is -1.0, as in
/// `vike_trade_ledger`'s CAGR); 0.0 for a curve shorter than two points, one that starts at or below zero, or
/// a rate the law cannot annualise (`None` there: a span too short for its factor, or a power that overflows).
pub fn cagr(equity_curve: &[f64], periods_per_year: f64) -> f64 {
    if equity_curve.len() < 2 || equity_curve[0] <= 0.0 {
        return 0.0;
    }
    let n = (equity_curve.len() - 1) as f64;
    let growth = equity_curve[equity_curve.len() - 1] / equity_curve[0];
    vike_math::time_series::compound_annual_growth_rate(growth, periods_per_year / n).unwrap_or(0.0)
}

/// Ulcer Index: sqrt(mean(drawdown_pct_i^2)).
pub fn ulcer_index(equity_curve: &[f64]) -> f64 {
    max_drawdown_and_ulcer_index(equity_curve).1
}

/// [`max_drawdown`] and [`ulcer_index`] off ONE walk of the curve ([`UlcerWalk`]).
fn max_drawdown_and_ulcer_index(equity_curve: &[f64]) -> (f64, f64) {
    let mut walk = UlcerWalk::default();
    for &v in equity_curve {
        walk.push(v);
    }
    walk.max_drawdown_and_ulcer_index()
}

/// [`max_drawdown`] and [`ulcer_index`] one value at a time: the Ulcer Index squares the very drop below the peak
/// that the drawdown keeps the worst of ([`DrawdownWalk`]: the same peak, a NaN first point has no drop under
/// either start, and `0.0` where there is no fraction), summed by a plain fold in the curve's order.
#[derive(Debug, Clone, Copy, Default)]
struct UlcerWalk {
    walk: DrawdownWalk,
    squares: f64,
    n: usize,
}

impl UlcerWalk {
    #[inline]
    fn push(&mut self, v: f64) {
        self.squares += square(self.walk.push(v) * 100.0);
        self.n += 1;
    }

    fn max_drawdown_and_ulcer_index(&self) -> (f64, f64) {
        let ulcer = if self.n < 2 { 0.0 } else { (self.squares / self.n as f64).sqrt() };
        (self.walk.worst(), ulcer)
    }
}

/// K-Ratio (Lars Kestner): slope / stderr of OLS log-equity vs bar-index.
pub fn k_ratio(equity_curve: &[f64]) -> f64 {
    if equity_curve.len() < 2 {
        return 0.0;
    }
    if !equity_curve.iter().all(|&v| v > 0.0) {
        return k_ratio_of_positive_points(equity_curve);
    }
    let line = KRatioLine::of(equity_curve);
    let mut sums = CompensatedSumsSixteenLanes::<3>::default();
    walk_step_rows(equity_curve, |row| line.add_row_terms(&mut sums, 0, row));
    line.k_ratio(sums.totals())
}

/// [`k_ratio`] of a curve with a point at or below zero (or not a number), an invalid run's: the fit of the
/// positive points' logs on their own indices (`vike_math::regression::slope_t_value`), a walk of its own.
fn k_ratio_of_positive_points(equity_curve: &[f64]) -> f64 {
    let logs: Vec<f64> = equity_curve.iter().filter(|&&v| v > 0.0).map(|&v| libm::log(v)).collect();
    let positive = equity_curve.iter().enumerate().filter(|&(_, &v)| v > 0.0);
    let xs: Vec<f64> = positive.map(|(i, _)| i as f64).collect();
    vike_math::regression::slope_t_value(&xs, &logs)
}

/// The line a curve of positive points' log equity is taken off before its one walk sums it
/// (`vike_math::regression::slope_t_value_on_index_of_sums`): through the first point's log and the last's, so
/// what the walk sums is how far the curve strays from its own chord, and the closing cancels little.
#[derive(Debug, Clone, Copy)]
struct KRatioLine {
    n: usize,
    log_first: f64,
    slope: f64,
    mean_x: f64,
}

impl KRatioLine {
    /// The chord of `equity_curve`, two points or more, every one positive.
    fn of(equity_curve: &[f64]) -> Self {
        let n = equity_curve.len();
        let log_first = equity_curve.first().map_or(0.0, |&v| libm::log(v));
        let log_last = equity_curve.last().map_or(0.0, |&v| libm::log(v));
        let span = n.saturating_sub(1) as f64;
        Self { n, log_first, slope: (log_last - log_first) / span, mean_x: span / 2.0 }
    }

    /// The part of the three sums of the point at the curve's index `x` whose log is `log`: its log's distance
    /// `y` from the chord, `y²` and `(x - x̄)y`. The first point's part is zero, the chord's own start, so a walk
    /// of the steps sums the whole curve.
    #[inline]
    fn terms(&self, x: f64, log: f64) -> [f64; 3] {
        let y = (log - self.log_first) - self.slope * x;
        [y, square(y), (x - self.mean_x) * y]
    }

    /// Adds a [`StepRow`]'s [`Self::terms`] to sums `first..first + 3`: its points' logs one at a time, then the
    /// terms of a whole row straight off them (`CompensatedSumsSixteenLanes::add_terms`, two sums and one), and a
    /// curve's short last row through rows `0.0` past its `len`. Step `start + j` is the curve's index
    /// `start + j + 1`, which `first_x + j` is exactly (integers far below 2^53).
    fn add_row_terms<const K: usize>(
        &self,
        sums: &mut CompensatedSumsSixteenLanes<K>,
        first: usize,
        row: &StepRow,
    ) {
        let mut logs = [0.0; ROW];
        for (log, &value) in logs.iter_mut().zip(&row.points[..row.len]) {
            *log = libm::log(value);
        }
        let first_x = (row.start + 1) as f64;
        let terms = |j: usize, log| self.terms(first_x + LANE_OFFSETS[j], log);
        if row.len == ROW {
            sums.add_terms(first, &logs, |j, log| [terms(j, log)[0], terms(j, log)[1]]);
            sums.add_terms(first + 2, &logs, |j, log| [terms(j, log)[2]]);
        } else {
            let mut rows = [[0.0; ROW]; 3];
            for (j, &log) in logs[..row.len].iter().enumerate() {
                for (sum_row, term) in rows.iter_mut().zip(terms(j, log)) {
                    sum_row[j] = term;
                }
            }
            add_rows(sums, first, &rows);
        }
    }

    /// The K-ratio from the walk's three sums of [`Self::terms`].
    fn k_ratio(&self, [y, yy, xy]: [f64; 3]) -> f64 {
        slope_t_value_on_index_of_sums(self.n, self.slope, y, xy, yy)
    }
}

/// Average win PnL / |average loss PnL|; 0.0 when there are no wins or no losses.
pub fn payoff_ratio(trades: &[Trade]) -> f64 {
    let wins: Vec<f64> = trades.iter().filter(|t| t.pnl > 0.0).map(|t| t.pnl).collect();
    let losses: Vec<f64> = trades.iter().filter(|t| t.pnl < 0.0).map(|t| t.pnl).collect();
    if wins.is_empty() || losses.is_empty() {
        return 0.0;
    }
    let average_w = mean(wins.iter().copied());
    let average_l = mean(losses.iter().copied()); // negative
    if average_l == 0.0 {
        return 0.0;
    }
    average_w / average_l.abs()
}

/// Fraction of trades whose opening side was long (0..1). 0.0 for an empty trade list.
///
/// NB: `Trade::is_long` is only populated by the event-driven engine (`engine.rs`) and the
/// vectorized kernel (`crates/vike-backtest-vectorized/src/lib.rs`) — both compute it from the position's prior sign
/// before it's overwritten by the closing fill, so it is always meaningful for Rust-produced
/// trades. That was NOT true of the Python app this was ported from, whose legacy vectorized
/// kernels returned no per-trade side array and defaulted `is_long` to `false` — recorded
/// because it explains why old numbers read 0.0, not because anything still compares the two.
pub fn long_ratio(trades: &[Trade]) -> f64 {
    if trades.is_empty() {
        return 0.0;
    }
    let longs = trades.iter().filter(|t| t.is_long).count();
    longs as f64 / trades.len() as f64
}

/// Fraction of bars with a non-zero position; 0.0 if lists are empty/mismatched.
pub fn exposure(equity_curve: &[f64], position_sizes: &[f64]) -> f64 {
    let n = equity_curve.len();
    if n == 0 || position_sizes.len() != n {
        return 0.0;
    }
    let active = position_sizes.iter().filter(|&&s| s != 0.0).count();
    active as f64 / n as f64
}

/// Non-annualized mean(returns) / std(returns) (ddof=1) — Sharpe without the
/// sqrt(periods_per_year) annualization factor. 0.0 if variance is 0 or fewer than 2 returns.
pub fn risk_return_ratio(equity_curve: &[f64]) -> f64 {
    ReturnsMeanVariance::of_curve(equity_curve).risk_return_ratio()
}

/// Annualized standard deviation of per-bar returns (ddof=1). 0.0 for fewer than 2 returns.
pub fn returns_volatility(equity_curve: &[f64], periods_per_year: f64) -> f64 {
    ReturnsMeanVariance::of_curve(equity_curve).volatility(periods_per_year)
}

/// Bias-corrected sample skewness of per-bar returns (adjusted Fisher-Pearson, matching
/// `pandas.Series.skew`). 0.0 for fewer than 3 returns or zero dispersion.
pub fn returns_skewness(equity_curve: &[f64]) -> f64 {
    ReturnsMoments::of_curve(equity_curve).skewness
}

/// Bias-corrected sample excess kurtosis of per-bar returns (adjusted Fisher-Pearson,
/// matching `pandas.Series.kurt`; 0.0 for a normal distribution). 0.0 for fewer than 4
/// returns or zero dispersion.
pub fn returns_kurtosis(equity_curve: &[f64]) -> f64 {
    ReturnsMoments::of_curve(equity_curve).kurtosis
}

/// Ratio of the right (gain) tail to the left (loss) tail of per-bar returns:
/// `|percentile(r, 0.95) / percentile(r, 0.05)|`. A value above 1 means a heavier upside
/// tail. 0.0 for fewer than 2 returns or a zero/non-finite 5th percentile.
pub fn tail_ratio(equity_curve: &[f64]) -> f64 {
    let mut rets = returns(equity_curve);
    let [upper, lower] = percentiles_by_selection(&mut rets, TAIL_RATIO_QUANTILES);
    tail_ratio_of_percentiles(rets.len(), upper, lower)
}

/// The two quantiles of the returns [`tail_ratio`] divides: the gain tail's, then the loss tail's.
pub(crate) const TAIL_RATIO_QUANTILES: [f64; 2] = [0.95, 0.05];

/// [`tail_ratio`] of `n` returns from their two [`TAIL_RATIO_QUANTILES`] percentiles, `upper` over `lower`.
pub(crate) fn tail_ratio_of_percentiles(n: usize, upper: f64, lower: f64) -> f64 {
    if n < 2 || lower == 0.0 || !lower.is_finite() {
        return 0.0;
    }
    (upper / lower).abs()
}

/// Historical (non-parametric) Value at Risk: the `1 - confidence` empirical quantile of
/// per-bar returns. Expressed as a return (more negative = greater risk). 0.0 for an
/// empty return series.
pub fn value_at_risk(equity_curve: &[f64], confidence: f64) -> f64 {
    let [var] = percentiles_by_selection(&mut returns(equity_curve), [1.0 - confidence]);
    var
}

/// Historical Expected Shortfall (CVaR): mean of the returns at or below the
/// `value_at_risk` threshold — the average of the worst `1 - confidence` tail. Always
/// <= the corresponding VaR. 0.0 for an empty return series.
pub fn expected_shortfall(equity_curve: &[f64], confidence: f64) -> f64 {
    let mut rets = returns(equity_curve);
    let quantile = 1.0 - confidence;
    let [var] = percentiles_by_selection(&mut rets, [quantile]);
    expected_shortfall_of_selected(&rets, quantile, var)
}

/// [`expected_shortfall`] over the curve's [`returns`] as `vike_math::statistics::percentiles_by_selection` left
/// them, `quantile` among the quantiles it selected, and their [`value_at_risk`] `var` at it. The tail is read
/// where the selection put it, the places up to the upper of the two `var` interpolates between
/// (`vike_math::statistics::percentile_position`): the smallest returns, so no walk of the rest. Only when the
/// last of those places holds a return at or below `var` (a tie at the quantile, say the zero returns of a flat
/// book) can a return past them be in the tail, and only then are they read too.
///
/// Only the tail is sorted, by [`f64::total_cmp`] (two values are equal under it only when their bits are, so the
/// tail has one such order): its mean sums the same values in the same order as when every return was sorted
/// first.
pub(crate) fn expected_shortfall_of_selected(rets: &[f64], quantile: f64, var: f64) -> f64 {
    if rets.is_empty() {
        return 0.0;
    }
    let (lower, _) = percentile_position(rets.len(), quantile);
    let (selected, rest) = rets.split_at(lower.saturating_add(2).min(rets.len()));
    let mut tail: Vec<f64> = selected.iter().copied().filter(|&r| r <= var).collect();
    // A return past the selected places sorts at or above the last of them, so it can reach `var` only when that
    // last one does (were either a NaN, no return past it would be at or below `var` either).
    if selected.last().is_some_and(|&last| last <= var) {
        tail.extend(rest.iter().copied().filter(|&r| r <= var));
    }
    tail.sort_unstable_by(f64::total_cmp);
    mean(tail.iter().copied())
}

/// System Quality Number (Van Tharp): sqrt(n) * mean(pnl) / std(pnl) (ddof=1). 0.0 for
/// fewer than 2 trades or zero dispersion.
pub fn sqn(trades: &[Trade]) -> f64 {
    if trades.len() < 2 {
        return 0.0;
    }
    let n = trades.len();
    let nf = n as f64;
    let (mean, var) = mean_variance(trades.iter().map(|t| t.pnl), 1.0);
    let std = var.sqrt();
    if std == 0.0 {
        return 0.0;
    }
    nf.sqrt() * mean / std
}

/// Ulcer Performance Index (Martin Ratio): CAGR / Ulcer Index — like [`calmar`] but
/// penalized by drawdown depth AND duration rather than max drawdown alone. `inf` when
/// there is positive CAGR and zero Ulcer Index; 0.0 otherwise.
pub fn ulcer_performance_index(equity_curve: &[f64], periods_per_year: f64) -> f64 {
    ulcer_performance_index_of_ulcer_index(
        cagr(equity_curve, periods_per_year),
        ulcer_index(equity_curve),
    )
}

/// [`ulcer_performance_index`] from the [`cagr`] `c` and the [`ulcer_index`] `ui` the caller holds.
pub(crate) fn ulcer_performance_index_of_ulcer_index(c: f64, ui: f64) -> f64 {
    if ui == 0.0 {
        return if c > 0.0 { f64::INFINITY } else { 0.0 };
    }
    c / ui
}

/// **The ONE best-first ranking comparator over raw f64 scores** — every score-ranked sort
/// (`vike_backtest`'s objective sweeps, TPE, euler and walk-forward search, the backtesthub's trial
/// listing, the Studio's Saved-pane Sharpe rank) goes through it rather than hand-rolling
/// `partial_cmp(..).unwrap_or(Equal)`, the shape that lets a NaN compare Equal to everything and keep
/// whatever position it started in. Higher is better; a NaN ("unrankable") score sorts LAST among
/// successes — the objective-path twin of `crates/vike-backtest/src/search/paramscan_tests.rs`'s `cmp_reports`' NaN
/// rule, so a degenerate point can never rank first here either.
///
/// Here since 2026-11-10 (it was `vike_backtest::search::paramscan`'s): the desktop ranks by it and links
/// no harness (`docs/decisions/0078-one-backtest-path-studios-local-backend-is-deleted.md`'s amendment).
pub fn cmp_scores_desc(a: f64, b: f64) -> std::cmp::Ordering {
    match (a.is_nan(), b.is_nan()) {
        (true, true) => std::cmp::Ordering::Equal,
        (true, false) => std::cmp::Ordering::Greater, // a unrankable → a is worse → sorts last
        (false, true) => std::cmp::Ordering::Less,
        (false, false) => b.partial_cmp(&a).expect("non-NaN f64s compare totally"),
    }
}

#[path = "metrics_tests.rs"]
#[cfg(test)]
mod metrics_tests;
