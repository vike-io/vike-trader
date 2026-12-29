//! Regressions: the slope and the Ornstein–Uhlenbeck half-life read off window moments, the
//! least-squares slope of a set of points, the slope t-value of an ordinary-least-squares fit, and the
//! two-state Kalman-filter regression step.
//!
//! The moment functions take the sums (or the sums over a divisor shared by both) a streaming
//! indicator core already holds; the core keeps its window and its state, and the closing formula
//! is this one `#[inline]` call (decision 0294, verdict 4).

use crate::summation::compensated_sum;

/// The least-squares slope `covariance / variance` of a response on its regressor, from the window's
/// moments; `NaN` where the regressor is constant (`variance == 0`). One regression, many inputs: the
/// `beta` row's returns on returns and `kyle_lambda`'s price change on signed volume.
#[inline(always)]
pub fn slope_of_moments(covariance: f64, variance: f64) -> f64 {
    if variance != 0.0 { covariance / variance } else { f64::NAN }
}

/// The Ornstein–Uhlenbeck half-life `-ln 2 / lambda` of a spread, `lambda = covariance / variance`
/// the slope of its change on its lagged level; `NaN` unless the window reverts (`lambda < 0`) and the
/// lagged level varies (`variance != 0`).
#[inline(always)]
pub fn half_life_of_slope(covariance: f64, variance: f64) -> f64 {
    if variance != 0.0 {
        let lambda = covariance / variance;
        if lambda < 0.0 {
            return -std::f64::consts::LN_2 / lambda;
        }
    }
    f64::NAN
}

/// The least-squares slope of `y` on `x` over `(x, y)` points, two passes of plain folds in index
/// order; `NaN` for fewer than two points or points sharing one `x`.
pub fn least_squares_slope(points: &[(f64, f64)]) -> f64 {
    if points.len() < 2 {
        return f64::NAN;
    }
    let n = points.len() as f64;
    let mx = points.iter().map(|p| p.0).sum::<f64>() / n;
    let my = points.iter().map(|p| p.1).sum::<f64>() / n;
    let (mut sxy, mut sxx) = (0.0, 0.0);
    for &(x, y) in points {
        let dx = x - mx;
        sxy += dx * (y - my);
        sxx += dx * dx;
    }
    if sxx > 0.0 { sxy / sxx } else { f64::NAN }
}

/// The slope t-value of the ordinary-least-squares fit of `ys` on `xs` (one length) with an intercept,
/// `slope / sqrt(SSE / (n - 2) / Σ(x - x̄)²)`, every sum compensated; `0.0` where it is undefined (fewer
/// than three points, no spread in `xs`, or a zero residual variance: an exact line). A different
/// function from [`least_squares_slope`] (plain folds, the slope alone, `NaN` when undefined).
///
/// ⚠ Its `0.0` for "no answer" is this function's documented contract, carried verbatim from
/// `vike-analytics`' `metrics` module: `metrics::k_ratio` fits with it the log equity of a curve with a point
/// at or below zero, and `labels`' trend scanning fits each window. `slope_t_value_keeps_its_bits` pins its
/// bits.
pub fn slope_t_value(xs: &[f64], ys: &[f64]) -> f64 {
    let n = xs.len();
    if n < 2 {
        return 0.0;
    }
    let mean_x = crate::statistics::mean(xs.iter().copied());
    let ss_xx = crate::statistics::centred_sum_of_squares(xs.iter().copied(), mean_x);
    slope_t_value_of_x_moments(|i| xs[i], n, mean_x, ss_xx, ys)
}

/// [`slope_t_value`]'s t-value on the index `0, 1, …, n - 1`, its `0.0`s included, read off sums that ONE walk of the `n` values keeps
/// (the owner's ruling of 2026-12-29, decision 0294's amendment of that day), each value first taken off a line
/// `a + slope_removed · x` the caller fixed before the walk: with `y' = y - a - slope_removed · x` at the index
/// `x = 0, 1, …, n - 1`, `sum_y = Σy'`, `sum_xy = Σ(x - x̄)·y'` and `sum_yy = Σy'²`.
///
/// A line taken off leaves the residuals and `Σ(x - x̄)²` as they were and moves the slope by itself, so the
/// fit is `slope = slope_removed + Σ(x - x̄)y' / Σ(x - x̄)²` with `SSE = (Σy'² - Σy'·Σy'/n) - slope'·Σ(x - x̄)y'`
/// (`slope'` the second term), and `Σ(x - x̄)² = (n - 1)·n·(n + 1) / 12` in closed form. What that closing
/// cancels costs the last bits where the line taken off is far from the fit; the line through the first and
/// the last value keeps it near. `0.0` for fewer than three values, a residual variance at or below zero (an
/// exact line) or a zero standard error; a `NaN` sum answers `NaN`.
pub fn slope_t_value_on_index_of_sums(
    n: usize,
    slope_removed: f64,
    sum_y: f64,
    sum_xy: f64,
    sum_yy: f64,
) -> f64 {
    if n < 3 {
        return 0.0;
    }
    let nf = n as f64;
    let ss_xx = (nf - 1.0) * nf * (nf + 1.0) / 12.0;
    let slope_left = sum_xy / ss_xx;
    let sse = (sum_yy - sum_y * (sum_y / nf)) - slope_left * sum_xy;
    let s2 = sse / (nf - 2.0);
    if s2 <= 0.0 {
        return 0.0;
    }
    let se_slope = (s2 / ss_xx).sqrt();
    if se_slope == 0.0 {
        return 0.0;
    }
    (slope_removed + slope_left) / se_slope
}

/// One compensated sum of `term(i, ys[i])` over `ys`, in index order: [`slope_t_value_of_x_moments`]'s.
#[inline]
fn fit_sum(ys: &[f64], term: impl Fn(usize, f64) -> f64) -> f64 {
    compensated_sum(ys.iter().enumerate().map(|(i, &y)| term(i, y)))
}

/// [`slope_t_value`] of `ys` on the `n` points `x_at(0), …, x_at(n - 1)`, from their mean `mean_x` and their
/// `Σ(x - x̄)²` `ss_xx`: the three sums that read `ys`, in index order, and the closing formula. The mean of
/// `ys` is over all of it; the two sums over the points read its first `n`.
fn slope_t_value_of_x_moments(
    x_at: impl Fn(usize) -> f64,
    n: usize,
    mean_x: f64,
    ss_xx: f64,
    ys: &[f64],
) -> f64 {
    let nf = n as f64;
    let mean_y = fit_sum(ys, |_, y| y) / ys.len() as f64;
    if ss_xx == 0.0 {
        return 0.0;
    }
    let fitted = &ys[..n];
    let ss_xy = fit_sum(fitted, |i, y| (x_at(i) - mean_x) * (y - mean_y));
    let slope = ss_xy / ss_xx;
    let sse = fit_sum(fitted, |i, y| {
        let y_hat = mean_y + slope * (x_at(i) - mean_x);
        crate::powers::square(y - y_hat)
    });
    if n < 3 {
        return 0.0;
    }
    let s2 = sse / (nf - 2.0);
    if s2 <= 0.0 {
        return 0.0;
    }
    let se_slope = (s2 / ss_xx).sqrt();
    if se_slope == 0.0 {
        return 0.0;
    }
    slope / se_slope
}

/// A time-varying regression `observation = beta · regressor + alpha + noise` by a two-state Kalman
/// filter on `x = [beta, alpha]`, a random-walk state. One step is the few operations below, in this
/// order; a step whose innovation variance is not finite or is zero holds the state and answers
/// `NaN`.
#[derive(Clone, Debug, PartialEq)]
pub struct KalmanRegression {
    /// The state's random-walk variance per step, `delta / (1 - delta)` (0 when `delta == 1`).
    process_noise: f64,
    /// The observation noise variance.
    observation_noise: f64,
    beta: f64,
    alpha: f64,
    covariance_beta_beta: f64,
    covariance_beta_alpha: f64,
    covariance_alpha_beta: f64,
    covariance_alpha_alpha: f64,
}

impl KalmanRegression {
    /// A filter at `beta = alpha = 0` with no state covariance, from the forgetting `delta` and the
    /// observation noise variance.
    #[inline]
    pub fn new(delta: f64, observation_noise: f64) -> Self {
        let denominator = 1.0 - delta;
        let process_noise = if denominator != 0.0 { delta / denominator } else { 0.0 };
        KalmanRegression {
            process_noise,
            observation_noise,
            beta: 0.0,
            alpha: 0.0,
            covariance_beta_beta: 0.0,
            covariance_beta_alpha: 0.0,
            covariance_alpha_beta: 0.0,
            covariance_alpha_alpha: 0.0,
        }
    }

    /// One step on `(observation, regressor)`: the updated `beta`, or `NaN` (state held) when the
    /// innovation variance is not finite or is zero.
    #[inline(always)]
    pub fn push(&mut self, observation: f64, regressor: f64) -> f64 {
        let b = regressor;
        // R = P + Vw·I
        let (r00, r01, r10, r11) = (
            self.covariance_beta_beta + self.process_noise,
            self.covariance_beta_alpha,
            self.covariance_alpha_beta,
            self.covariance_alpha_alpha + self.process_noise,
        );
        // F = [regressor, 1]
        let yhat = b * self.beta + self.alpha;
        // R·Fᵀ, then the scalar innovation variance Q.
        let rf0 = r00 * b + r01;
        let rf1 = r10 * b + r11;
        let q = b * rf0 + rf1 + self.observation_noise;
        if !q.is_finite() || q == 0.0 {
            return f64::NAN; // no usable gain: hold state, this step is NaN
        }
        let e = observation - yhat;
        let (k0, k1) = (rf0 / q, rf1 / q);
        self.beta += k0 * e;
        self.alpha += k1 * e;
        // P = R − K·(F·R); R is symmetric so F·R == (R·Fᵀ)ᵀ == [rf0, rf1].
        self.covariance_beta_beta = r00 - k0 * rf0;
        self.covariance_beta_alpha = r01 - k0 * rf1;
        self.covariance_alpha_beta = r10 - k1 * rf0;
        self.covariance_alpha_alpha = r11 - k1 * rf1;
        self.beta
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_moment_closings_and_their_guards() {
        assert_eq!(slope_of_moments(3.0, 2.0), 1.5);
        assert!(slope_of_moments(3.0, 0.0).is_nan());
        assert_eq!(half_life_of_slope(-1.0, 2.0), -std::f64::consts::LN_2 / -0.5);
        assert!(half_life_of_slope(1.0, 2.0).is_nan(), "a trending window has no half-life");
        assert!(half_life_of_slope(-1.0, 0.0).is_nan());
    }

    #[test]
    fn least_squares_slope_by_hand() {
        assert_eq!(least_squares_slope(&[(0.0, 1.0), (1.0, 3.0), (2.0, 5.0)]), 2.0);
        assert!(least_squares_slope(&[(1.0, 1.0)]).is_nan());
        assert!(least_squares_slope(&[(1.0, 1.0), (1.0, 2.0)]).is_nan());
    }

    /// A noiseless exact line is learnt, and a zero innovation variance holds the state.
    #[test]
    fn the_kalman_regression_learns_a_line_and_holds_on_no_gain() {
        let mut filter = KalmanRegression::new(0.5, 1e-9);
        let mut beta = 0.0;
        for i in 0..200 {
            let x = 1.0 + (i % 7) as f64;
            beta = filter.push(2.0 * x + 0.5, x);
        }
        assert!((beta - 2.0).abs() < 1e-3, "{beta}");
        let mut frozen = KalmanRegression::new(0.0, 0.0);
        assert!(frozen.push(1.0, 0.0).is_nan());
    }

    /// **The bits `slope_t_value` answers** over a grid that is no index (irregular, repeated, non-finite), the
    /// lengths its guards read and a `ys` longer than its `xs` (its mean is then over all of `ys`): recorded on
    /// `origin/main` at `00b73ad58b` (2026-12-27), before its sums that read `ys` moved into
    /// `slope_t_value_of_x_moments`, so that move changes none of them.
    #[test]
    fn slope_t_value_keeps_its_bits() {
        let mut state = 0x9E37_79B9_7F4A_7C15_u64;
        let mut draw = move || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (state >> 11) as f64 / (1_u64 << 53) as f64 - 0.5
        };
        let xs: Vec<f64> = (0..2_000).map(|i| f64::from(i) * 0.5 + draw()).collect();
        let ys: Vec<f64> = xs.iter().map(|x| 3.0 - 0.25 * x + draw() * 40.0).collect();
        let mut answers: Vec<f64> =
            [0, 1, 2, 3, 4, 17, 2_000].map(|n| slope_t_value(&xs[..n], &ys[..n])).to_vec();
        answers.extend([
            slope_t_value(&[1.0, 1.0, 1.0, 1.0], &ys[..4]),
            slope_t_value(&[0.0, 1.0, 2.0, 3.0], &[1.0, 3.0, 5.0, 7.0]),
            slope_t_value(&[0.0, 1.0, f64::NAN, 3.0], &ys[..4]),
            slope_t_value(&xs[..4], &[1.0, f64::INFINITY, 2.0, 0.5]),
            slope_t_value(&xs[..5], &ys[..9]),
        ]);
        let mut digest = vike_utility::fnv::Fnv1a64::new();
        for v in answers {
            let v = if v.is_nan() { f64::NAN } else { v };
            digest.write(&v.to_bits().to_le_bytes());
        }
        assert_eq!(format!("{:016x}", digest.finish()), "3373a3f9c76cffc6");
    }

    /// The sums of `ys` taken off the line `a + slope · x`, in index order: the three
    /// [`slope_t_value_on_index_of_sums`] reads.
    fn sums_off_a_line(ys: &[f64], a: f64, slope: f64) -> [f64; 3] {
        let mean_x = (ys.len() as f64 - 1.0) / 2.0;
        let off = |i: usize| ys[i] - a - slope * i as f64;
        [
            compensated_sum((0..ys.len()).map(off)),
            compensated_sum((0..ys.len()).map(|i| (i as f64 - mean_x) * off(i))),
            compensated_sum((0..ys.len()).map(|i| crate::powers::square(off(i)))),
        ]
    }

    /// The fit off one walk's sums is the two-pass fit: by hand on an exact line (taken off itself or not,
    /// `0.0`), the guards' lengths, a NaN, and on a noisy trend within a few ulp of [`slope_t_value`] on the
    /// index written out when the chord is taken off. Taken off no line, the same trend's closing cancels most of its sums, and
    /// the fit is the two-pass one to a millionth only: why the walk takes the chord off.
    #[test]
    fn the_fit_of_one_walks_sums_is_the_two_pass_fit() {
        let line = [1.0, 3.0, 5.0, 7.0];
        let [y, xy, yy] = sums_off_a_line(&line, 0.0, 0.0);
        assert_eq!([y, xy, yy], [16.0, 10.0, 84.0], "by hand");
        assert_eq!(slope_t_value_on_index_of_sums(4, 0.0, y, xy, yy), 0.0, "an exact line");
        let [y, xy, yy] = sums_off_a_line(&line, 1.0, 2.0);
        assert_eq!([y, xy, yy], [0.0, 0.0, 0.0], "the line itself taken off");
        assert_eq!(slope_t_value_on_index_of_sums(4, 2.0, y, xy, yy), 0.0);
        for n in [0, 1, 2] {
            assert_eq!(slope_t_value_on_index_of_sums(n, 1.0, 1.0, 1.0, 1.0), 0.0, "{n} points");
        }
        assert!(slope_t_value_on_index_of_sums(9, 0.0, f64::NAN, 1.0, 1.0).is_nan());

        let ys: Vec<f64> = (0..10_000_usize)
            .map(|i| 9.0 + 1e-4 * i as f64 + ((i * 7_919) % 104_729) as f64 * 1e-7)
            .collect();
        let n = ys.len();
        let grid: Vec<f64> = (0..n).map(|i| i as f64).collect();
        let two_pass = slope_t_value(&grid, &ys);
        let chord = (ys[n - 1] - ys[0]) / (n - 1) as f64;
        let [y, xy, yy] = sums_off_a_line(&ys, ys[0], chord);
        let off_the_chord = slope_t_value_on_index_of_sums(n, chord, y, xy, yy);
        let apart = off_the_chord.to_bits().abs_diff(two_pass.to_bits());
        assert!(apart <= 16, "{off_the_chord} against {two_pass}: {apart} ulp");
        let [y, xy, yy] = sums_off_a_line(&ys, 0.0, 0.0);
        let off_nothing = slope_t_value_on_index_of_sums(n, 0.0, y, xy, yy);
        assert!(
            ((off_nothing - two_pass) / two_pass).abs() < 1e-6,
            "{off_nothing} against {two_pass}"
        );
    }
}
