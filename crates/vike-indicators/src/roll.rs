//! Rolling-window primitives that cost O(1) a bar, for the indicator steppers.
//!
//! A windowed indicator used to re-fold its whole window on every bar (20 dependent adds for a
//! 20-bar mean, 200 for a 200-bar one). These keep the window's running statistics and update them
//! with the one value that enters and the one that leaves, which is what makes a stepper cost a few
//! nanoseconds whatever the period.
//!
//! # Numerics
//!
//! A running sum is a plain sum with a plain subtraction, so its rounding error would grow with the
//! length of the series. Two things keep that bounded, and both are cheap:
//!
//! * **Rebuild.** Every `n` pushes the sums are recomputed from the window itself, oldest to
//!   newest, so no error survives more than one window. That costs `n` adds once per `n` bars, which
//!   is one add a bar.
//! * **Shift.** Variance and the higher moments are accumulated on `x - shift`, where `shift` is
//!   the window's oldest value at the last rebuild, never on `x`. A running `E[x^2] - E[x]^2` of
//!   raw prices loses every digit once the level is large against the spread (a price near a
//!   million with moves of a hundredth has a variance a million times smaller than `x^2`); on shifted
//!   values the two terms are the size of the spread.
//!
//! Measured against the exact value (prices on a 2^-30 grid, so sums are exact in `i128`), the
//! shifted, rebuilt standard deviation is within 3e-14 relative at its worst on a level-100 series, on
//! a level-1,000,000 series with steps of 0.01 and on a nearly flat one, at 5 ns a bar; the plain
//! running sums other libraries use cost 4 ns and are wrong by 100% to 950% on the last two.
//!
//! A NaN in the window makes the result `NaN`, which the cores below notice on the result and answer
//! with a rebuild, so the statistic is exact again the bar after the last one leaves. (The general
//! `Ring` / `Roll*` primitives that used to open this file had no user and are gone; the cores below
//! are what the steppers run.)

/// The batch result of a stepper: a clone reset to its initial state, folded over `bars`. A batch
/// computed this way costs what a stream does (a few ns a bar) and equals the stream bit for bit by
/// construction, because it IS the stream.
pub(crate) fn batch_scalar<S: crate::Indicator + Clone>(
    this: &S,
    bars: &[vike_marketdata::Bar],
    mut step: impl FnMut(&mut S, &vike_marketdata::Bar) -> f64,
) -> Vec<Vec<f64>> {
    let mut s = this.clone();
    s.reset();
    // Filled first, then written by index (see [`batch_array`]).
    let mut out = vec![f64::NAN; bars.len()];
    for (o, b) in out.iter_mut().zip(bars) {
        *o = step(&mut s, b);
    }
    vec![out]
}

/// [`batch_scalar`] for a stepper with `N` output lines.
pub(crate) fn batch_array<S: crate::Indicator + Clone, const N: usize>(
    this: &S,
    bars: &[vike_marketdata::Bar],
    mut step: impl FnMut(&mut S, &vike_marketdata::Bar) -> [f64; N],
) -> Vec<Vec<f64>> {
    let mut s = this.clone();
    s.reset();
    // Filled first, then written by index: the page faults of fresh buffers land in the fill, not
    // inside the recurrence (measured on a 50,000-value EMA: 180 us written by `push`, 77 us this way).
    let mut cols: Vec<Vec<f64>> = (0..N).map(|_| vec![f64::NAN; bars.len()]).collect();
    for (i, b) in bars.iter().enumerate() {
        let v = step(&mut s, b);
        for (col, x) in cols.iter_mut().zip(v) {
            col[i] = x;
        }
    }
    cols
}

// ------------------------------------------------------------------------------------------------
// The two hottest indicators get a core of their own: no NaN counters, no `Option`, no `chain`.
// ------------------------------------------------------------------------------------------------

/// How many updates a running sum is trusted for before it is rebuilt from the window.
const SMA_REBUILD: usize = 512;

/// A running sum keeps the rounding error of every term that went through it (about `eps` times the
/// largest sum it has been), until the next rebuild. So when the sum has fallen to under this fraction
/// of the largest it has been since its last rebuild (a bad tick, gone), it is rebuilt on the spot: the
/// carried error would otherwise be a visible share of the answer. It keeps the error under about 1e-11
/// of the sum. (A bad tick usually makes TWO big terms in a derived series, the bar and the next one,
/// so the test is against the peak of the sum and not against the one term that is leaving.)
pub(crate) const PEAK_SHARE: f64 = 1.0e-5;

/// The same for a value that is the only big term a bad tick makes (a typical price, a median price):
/// the rebuild runs when the value that has just left is more than this many times the answer.
pub(crate) const LEAVE: f64 = 1.0e5;

/// The largest ring a core allocates. The registry caps every window at 1,000, so this is never reached
/// through a checked constructor; it only stops a degenerate raw `with_params` (an infinity reads as
/// `usize::MAX`) from asking the allocator for the address space.
pub(crate) const RING_CAP: usize = 1 << 16;

/// A simple moving average in a few instructions a value: a ring, a running sum, one multiply.
///
/// The ring starts as `n` zeros, so the carried sum (`sum += x - old`) is right from the first
/// value and the hot path has no fill branch. The first `n - 1` outputs are `NaN` because the
/// multiplier `inverse` is `NaN` until the first lap of the ring ends (`sum * NaN`), which costs no
/// branch per value: the switch to `1 / n` sits in the lap-end branch that runs once per `n`
/// values anyway.
///
/// The sum is rebuilt from the ring every `ceil(SMA_REBUILD / n)` laps, so rounding error cannot
/// grow past that many steps. A `NaN` result (a `NaN` entered, or an infinity LEFT: `inf - inf`) is
/// rebuilt on the spot, which makes the mean `NaN` while a `NaN` is in the window and exact again
/// the update after it left; an infinity IN the window is a legitimate infinite mean.
///
/// This is the stream's body (`Sma::next`, `next_value`, `next` and every core that holds a mean).
/// The batch (`Sma::vector`, `vector::sma`, `series::dpo`) is [`sma_run`], a loop of its own that
/// runs these operations in this order: one shared body was measured 2 to 5 instructions a bar
/// dearer in the core's backtest, whichever of five shapes it took.
///
/// `PEAK` adds the peak test of [`PEAK_SHARE`]: for the mean of a series that is small beside its own
/// spikes (a difference such as `close - open`, an ease-of-movement term), whose running sum a bad tick
/// has left a visible rounding error in. It is one more compare a value; the plain price averages
/// (`PEAK = false`, the default) compile it away and do not pay it.
#[derive(Clone)]
pub(crate) struct SmaCore<const PEAK: bool = false> {
    inverse: f64,
    inverse_n: f64,
    buffer: Vec<f64>,
    head: usize,
    laps: usize,
    laps_per: usize,
    sum: f64,
    /// The largest `|sum|` since the last rebuild; read and written only under `PEAK`.
    peak: f64,
}

impl SmaCore {
    /// Laps of the ring between two rebuilds of the sum.
    #[inline]
    fn laps_per(n: usize) -> usize {
        SMA_REBUILD.div_ceil(n.max(1)).max(1)
    }
}

impl<const PEAK: bool> SmaCore<PEAK> {
    #[inline]
    pub(crate) fn new(n: usize) -> Self {
        SmaCore {
            inverse: f64::NAN,
            // A window of 0 never leaves warm-up: every output is NaN.
            inverse_n: if n == 0 { f64::NAN } else { 1.0 / n as f64 },
            buffer: vec![0.0; n.clamp(1, RING_CAP)],
            head: 0,
            laps: 0,
            laps_per: SmaCore::laps_per(n),
            sum: 0.0,
            peak: 0.0,
        }
    }

    pub(crate) fn clear(&mut self) {
        self.buffer.fill(0.0);
        self.head = 0;
        self.laps = 0;
        self.sum = 0.0;
        self.peak = 0.0;
        self.inverse = f64::NAN;
    }

    /// Push `x`; the mean of the last `n` values, `NaN` until `n` have been pushed.
    #[inline(always)]
    pub(crate) fn push(&mut self, x: f64) -> f64 {
        let old = std::mem::replace(&mut self.buffer[self.head], x);
        self.head += 1;
        self.sum += x - old;
        if PEAK {
            let a = self.sum.abs();
            self.peak = if a > self.peak { a } else { self.peak };
        }
        if self.head == self.buffer.len() {
            self.head = 0;
            self.laps += 1;
            if self.laps >= self.laps_per {
                // The head is 0, so the ring is already oldest-to-newest.
                self.sum = self.buffer.iter().fold(0.0, |a, &v| a + v);
                if PEAK {
                    self.peak = self.sum.abs();
                }
                self.laps = 0;
            }
            self.inverse = self.inverse_n;
        }
        let mut out = self.sum * self.inverse;
        // Joined with `|`, so that the two tests are one branch; without `PEAK` the second is `false`.
        if out.is_nan() | (PEAK && self.sum.abs() < self.peak * PEAK_SHARE) {
            // Warming up (or a window of 0), a NaN in the window, a stale carried sum, or (under
            // `PEAK`) a term that has just left and dwarfs the sum (a bad tick). The rebuild is a free
            // function over a shared slice, NOT a `&mut self` method: a call that could write the
            // struct keeps `sum`, `head` and `inverse` in memory across every iteration of a caller's
            // loop (measured: 1.25 ns a value became 2.8 ns).
            if self.inverse.is_nan() {
                return f64::NAN;
            }
            self.sum = vike_math::summation::ring_sum_oldest_first(&self.buffer, self.head);
            if PEAK {
                self.peak = self.sum.abs();
            }
            out = self.sum * self.inverse;
            if out.is_nan() {
                out = f64::NAN;
            }
        }
        out
    }

    /// The mean of the window as of the last [`SmaCore::push`] from a FRESH left fold, oldest to
    /// newest, divided by `n`, instead of the running sum times `1 / n`: the last bits are then the
    /// window's own, whatever came before it. `NaN` until `n` values are in and while a `NaN` is
    /// inside. O(n).
    #[inline]
    pub(crate) fn fresh_mean(&self) -> f64 {
        if self.inverse.is_nan() {
            return f64::NAN;
        }
        vike_math::summation::ring_sum_oldest_first(&self.buffer, self.head)
            / self.buffer.len() as f64
    }
}

// The ring summed oldest to newest is `vike_math::summation::ring_sum_oldest_first` (decision 0294).

/// Wilder's RSI in a few instructions a value (see [`SmaCore`] for the shape). Both means step by
/// [`EmaCore`]'s two-step recurrence.
///
/// `repr(C)`, and no two of `ag_b`, `g1`, `al_b`, `l1` side by side: a step multiplies all four, and
/// adjacent the compiler reads two as one 16-byte load right after two 8-byte stores, which no store
/// can forward (the trap [`EmaCore`]'s layout avoids).
#[derive(Clone)]
#[repr(C)]
pub(crate) struct RsiCore {
    n: usize,
    inverse: f64,
    /// `keep * keep` and `inverse * keep` for the form's `keep`: `(n - 1) / n`, or `1 - inverse` in
    /// the RS form.
    k2: f64,
    gk: f64,
    /// The gain mean one move before `ag`, the mean, and the last gain.
    ag_b: f64,
    ag: f64,
    g1: f64,
    previous: f64,
    /// The same three for the losses.
    al_b: f64,
    al: f64,
    l1: f64,
    seen: usize,
    /// `crate::indicators::Rsi::with_rs_form`'s law.
    rs_form: bool,
    /// `crate::indicators::Rsi::with_saturation`'s law.
    saturate: bool,
    /// `crate::indicators::Rsi::with_zero_saturation`'s law.
    saturate_zero: bool,
    /// `crate::indicators::Rsi::with_zero_seed`'s law.
    pub(crate) zero_seed: bool,
}

impl RsiCore {
    pub(crate) fn new(n: usize) -> Self {
        let (inverse, keep) = (1.0 / n as f64, (n as f64 - 1.0) / n as f64);
        RsiCore {
            n,
            inverse,
            k2: keep * keep,
            gk: inverse * keep,
            previous: f64::NAN,
            seen: 0,
            ag: 0.0,
            al: 0.0,
            ag_b: 0.0,
            al_b: 0.0,
            g1: 0.0,
            l1: 0.0,
            rs_form: false,
            saturate: false,
            saturate_zero: false,
            zero_seed: false,
        }
    }

    pub(crate) fn set_rs_form(&mut self, rs_form: bool) {
        self.rs_form = rs_form;
        let n = self.n as f64;
        let keep = if rs_form { 1.0 - self.inverse } else { (n - 1.0) / n };
        (self.k2, self.gk) = (keep * keep, self.inverse * keep);
    }

    pub(crate) fn set_saturation(&mut self, saturate: bool) {
        self.saturate = saturate;
    }

    pub(crate) fn set_zero_saturation(&mut self, saturate_zero: bool) {
        self.saturate_zero = saturate_zero;
    }

    /// No option is set: the registry row's law, which the whole-series loop `rsi_run` repeats.
    pub(crate) fn is_plain(&self) -> bool {
        !self.rs_form && !self.saturate && !self.saturate_zero && !self.zero_seed
    }

    /// Under `zero_seed`, past the seed at once: the means stay at 0 and every move steps from them.
    #[inline]
    fn skip_seed(&mut self) {
        if self.zero_seed {
            self.seen = self.n + 1;
        }
    }

    pub(crate) fn clear(&mut self) {
        self.previous = f64::NAN;
        self.seen = 0;
        self.ag = 0.0;
        self.al = 0.0;
        self.settle();
    }

    /// The state a seed leaves: the means one move back, and the last moves, read as the means
    /// themselves, so the first two-step is the plain step.
    #[inline]
    fn settle(&mut self) {
        (self.ag_b, self.g1, self.al_b, self.l1) = (self.ag, self.ag, self.al, self.al);
    }

    /// One steady step of both means, [`EmaCore::step`]'s two-step recurrence.
    #[inline]
    fn step(&mut self, g: f64, l: f64) {
        let ag = (self.inverse * g + self.gk * self.g1) + self.k2 * self.ag_b;
        let al = (self.inverse * l + self.gk * self.l1) + self.k2 * self.al_b;
        (self.ag_b, self.ag, self.g1) = (self.ag, ag, g);
        (self.al_b, self.al, self.l1) = (self.al, al, l);
    }

    /// `100 * ag / (ag + al)`, or 100 when there were no losses.
    #[inline]
    pub(crate) fn rsi(ag: f64, al: f64) -> f64 {
        if al == 0.0 { 100.0 } else { 100.0 * ag / (ag + al) }
    }

    /// Push a close; the RSI once `n + 1` closes are in (`n` moves), else `NaN`.
    #[inline(always)]
    pub(crate) fn push(&mut self, c: f64) -> f64 {
        if self.n == 0 {
            return f64::NAN;
        }
        if self.rs_form {
            return self.push_rs(c);
        }
        let i = self.seen;
        self.seen = i + 1;
        let d = c - self.previous;
        self.previous = c;
        if i == 0 {
            self.skip_seed();
            return f64::NAN;
        }
        // `max` returns the other operand for a NaN, so a NaN move counts as no move.
        let g = d.max(0.0);
        let l = (-d).max(0.0);
        if i < self.n {
            self.ag += g;
            self.al += l;
            f64::NAN
        } else if i == self.n {
            self.ag = (self.ag + g) * self.inverse;
            self.al = (self.al + l) * self.inverse;
            self.settle();
            self.value()
        } else {
            self.step(g, l);
            self.value()
        }
    }

    /// `push` in the RS form: a `NaN` skipped (it moves nothing, the next move is from the last
    /// number), the seed's sum divided by `n`, each step `inverse * move + (1 - inverse) * mean`.
    #[inline]
    fn push_rs(&mut self, c: f64) -> f64 {
        if c.is_nan() {
            return f64::NAN;
        }
        let (g, l) = ((c - self.previous).max(0.0), (self.previous - c).max(0.0));
        let i = self.seen;
        self.seen = i + 1;
        self.previous = c;
        if i == 0 {
            self.skip_seed();
            return f64::NAN;
        }
        if i < self.n {
            self.ag += g;
            self.al += l;
            return f64::NAN;
        }
        if i == self.n {
            self.ag = (self.ag + g) / self.n as f64;
            self.al = (self.al + l) / self.n as f64;
            self.settle();
        } else {
            self.step(g, l);
        }
        self.value()
    }

    /// The RSI of the means as the options read it: saturated first, the losses' side first, then
    /// the form's quotient (`100 - 100 / (1 + ag / al)` in the RS form, `NaN` where both are 0).
    #[inline(always)]
    fn value(&self) -> f64 {
        if self.saturate {
            if self.al <= 1e-10 {
                return 100.0;
            }
            if self.ag <= 1e-10 {
                return 0.0;
            }
        }
        if self.saturate_zero {
            if self.al == 0.0 {
                return 100.0;
            }
            if self.ag == 0.0 {
                return 0.0;
            }
        }
        if self.rs_form {
            100.0 - 100.0 / (1.0 + self.ag / self.al)
        } else {
            Self::rsi(self.ag, self.al)
        }
    }
}

// ------------------------------------------------------------------------------------------------
// Whole-series loops. The input IS the window, so there is no ring, and the running state lives in
// locals (registers) instead of struct fields. They run the exact operations `SmaCore::push` and
// `RsiCore::push` run, in the same order, so a stream and a batch agree bit for bit.
// ------------------------------------------------------------------------------------------------

/// `out` = `core`'s average of `get` over `source` (an exponential one from `EmaCore::new(n)`,
/// Wilder's from `EmaCore::wilder(n)`), `NaN` for the first `n - 1`.
///
/// The operations and their order are `EmaCore::push`'s, so the two agree bit for bit: the seed is a
/// left fold from `-0.0` divided by `n`, then [`EmaCore::step`]'s two-step recurrence, its state in
/// registers (a stream's lives in the struct: measured on SMMA's column, 33 instructions a value
/// through `push`, 11 here; see `Smma`'s `vector`). `out` is filled first and
/// then written through the slice, so the page faults of a fresh buffer land in the fill and not inside
/// the recurrence (measured: 180 us for 50,000 values pushed onto a new `Vec`, 71 us into a filled one).
#[inline]
pub(crate) fn ema_run<T>(core: EmaCore, source: &[T], get: impl Fn(&T) -> f64, out: &mut Vec<f64>) {
    let len = source.len();
    out.clear();
    out.resize(len, f64::NAN);
    let EmaCore { n, gain, k2, gk, .. } = core;
    if n == 0 || len < n {
        return;
    }
    let seed = source[..n].iter().fold(-0.0, |a, v| a + get(v)) / n as f64;
    out[n - 1] = seed;
    let (mut before, mut previous, mut x1) = (seed, seed, seed);
    for (slot, x) in out[n..].iter_mut().zip(&source[n..]) {
        let x = get(x);
        let e = (gain * x + gk * x1) + k2 * before;
        (before, previous, x1) = (previous, e, x);
        *slot = e;
    }
}

/// `out` = the simple moving average of `get` over `source`, `n` values wide, `NaN` for the first
/// `n - 1`.
///
/// The operations and their order are `SmaCore::push`'s, so the two agree bit for bit. The entering
/// values, the leaving ones and `out` are walked as three slices side by side, so the loop has no
/// bounds test a value.
#[inline]
pub(crate) fn sma_run<T>(source: &[T], n: usize, get: impl Fn(&T) -> f64, out: &mut Vec<f64>) {
    let len = source.len();
    out.clear();
    // Filled first, then written through the slice (see `series`).
    out.resize(len, f64::NAN);
    if n == 0 || len < n {
        return;
    }
    let inverse = 1.0 / n as f64;
    let laps_per = SmaCore::laps_per(n);
    let rebuilt = |end: usize| source[end + 1 - n..=end].iter().fold(0.0, |a, v| a + get(v));
    let mut sum = source[..n].iter().fold(0.0, |a, v| a + get(v));
    // The first lap ends at the first mean. A rebuild there equals the fold just made.
    let mut laps = 1usize;
    if laps >= laps_per {
        laps = 0;
    }
    let mut o = sum * inverse;
    if o.is_nan() {
        sum = rebuilt(n - 1);
        o = sum * inverse;
        if o.is_nan() {
            o = f64::NAN;
        }
    }
    out[n - 1] = o;
    let mut i = n;
    while i < len {
        let end = (i + n).min(len);
        // A full lap ends with the ring's head wrapping: the stream counts the lap and may rebuild
        // BEFORE it multiplies and emits that element, so the last element of a lap is done apart.
        let body_end = if end - i == n { end - 1 } else { end };
        let entering = &source[i..body_end];
        let leaving = &source[i - n..body_end - n];
        for (k, ((slot, x), old)) in
            out[i..body_end].iter_mut().zip(entering).zip(leaving).enumerate()
        {
            sum += get(x) - get(old);
            let mut o = sum * inverse;
            if o.is_nan() {
                sum = rebuilt(i + k);
                o = sum * inverse;
                if o.is_nan() {
                    o = f64::NAN;
                }
            }
            *slot = o;
        }
        if body_end < end {
            let j = body_end;
            sum += get(&source[j]) - get(&source[j - n]);
            laps += 1;
            if laps >= laps_per {
                sum = rebuilt(j);
                laps = 0;
            }
            let mut o = sum * inverse;
            if o.is_nan() {
                sum = rebuilt(j);
                o = sum * inverse;
                if o.is_nan() {
                    o = f64::NAN;
                }
            }
            out[j] = o;
        }
        i = end;
    }
}

/// `out` = Wilder's RSI of `get(0..len)` over `n` moves, `NaN` for the first `n` values.
#[inline]
pub(crate) fn rsi_run(len: usize, n: usize, get: impl Fn(usize) -> f64, out: &mut Vec<f64>) {
    out.clear();
    out.resize(len, f64::NAN);
    if n == 0 || len <= n {
        return;
    }
    let inverse = 1.0 / n as f64;
    let keep = (n as f64 - 1.0) / n as f64;
    let (k2, gk) = (keep * keep, inverse * keep);
    let mut previous = get(0);
    let (mut ag, mut al) = (0.0_f64, 0.0_f64);
    for i in 1..n {
        let c = get(i);
        let d = c - previous;
        previous = c;
        ag += d.max(0.0);
        al += (-d).max(0.0);
    }
    let c = get(n);
    let d = c - previous;
    previous = c;
    ag = (ag + d.max(0.0)) * inverse;
    al = (al + (-d).max(0.0)) * inverse;
    out[n] = RsiCore::rsi(ag, al);
    let (mut ag_b, mut g1, mut al_b, mut l1) = (ag, ag, al, al);
    #[expect(clippy::needless_range_loop, reason = "i also indexes the input through `get`")]
    for i in n + 1..len {
        let c = get(i);
        let d = c - previous;
        previous = c;
        let (g, l) = (d.max(0.0), (-d).max(0.0));
        let (a, b) = ((inverse * g + gk * g1) + k2 * ag_b, (inverse * l + gk * l1) + k2 * al_b);
        (ag_b, ag, g1) = (ag, a, g);
        (al_b, al, l1) = (al, b, l);
        out[i] = RsiCore::rsi(ag, al);
    }
}

/// `out[i] = of(&source[i], &source[i - n])`, `NaN` for the first `n` values: the column twin of
/// `crate::fast_f::LagCore` (roc, mom, rocp, rocr, rocr100, `rolling::lagged_diff`), the input itself
/// as the window. Written once, front to back (`extend` of an exact-size zip, no fill and no second
/// pass), so a loop of divisions packs. A lag of 0 pairs each value with itself.
#[inline(always)]
pub(crate) fn lagged<T>(source: &[T], n: usize, of: impl Fn(&T, &T) -> f64) -> Vec<f64> {
    let len = source.len();
    let mut out = Vec::with_capacity(len);
    out.resize(len.min(n), f64::NAN);
    if len > n {
        out.extend(source[n..].iter().zip(source).map(|(now, then)| of(now, then)));
    }
    out
}

// ------------------------------------------------------------------------------------------------
// Cores for EMA, MACD, Bollinger and ATR: small `#[inline]` structs of plain numbers whose `push`
// calls nothing that takes `&mut self`, so a caller's loop (a stream, a batch fold, a slice call)
// keeps the state in registers.
// ------------------------------------------------------------------------------------------------

/// [`EmaCore`]'s ladder count once its seed is complete: the steady state tests one field against a
/// constant (one instruction), not the count against the field `end`.
pub(crate) const SEEDED: usize = usize::MAX;

/// The crate's ONE exponential smoothing: `previous = previous * keep + x * gain`, seeded with the
/// mean of its first `n` values (their sum divided by `n`, one rounding); `NaN` until the seed is
/// complete. [`EmaCore::new`] is the EMA (`gain = 2 / (n + 1)`, `keep = 1 - gain`),
/// [`EmaCore::wilder`] Wilder's smoothing (`gain = 1 / n`, `keep = (n - 1) / n`); the two variants
/// [`EmaCore::push_from_first`] and [`EmaCore::push_from_zero`] replace the seed.
///
/// `SKIP` ignores the very first value (a true range needs a previous close, so ATRs that start at
/// bar 1 seed on values `1..=n`); the seed is then complete at value `n`, otherwise at value `n - 1`.
/// A seed starts at `-0.0`, as a left fold of `Iterator::sum` does. A period of 0 never emits.
///
/// The steady state is the first test of [`EmaCore::push`] and the only one it takes. With
/// `TWO_STEP` (the default) it is the recurrence two values at a time,
/// `e[i] = (x[i] * gain + x[i-1] * gain * keep) + e[i-2] * keep^2`: the same number as two plain steps
/// up to rounding (measured on 250,000 values: a relative 1.1e-15 at most), so each value waits on the
/// one two back and two chains overlap. Where a seed completes, `e[i-2]` and `x[i-1]` are the seed
/// itself, which makes the first step the plain one. Without it, the plain `gain * x + keep * previous`.
///
/// One law per indicator, by measurement (decided 2026-12-24): a SINGLE average (the EMA, Wilder's
/// SMMA and ATR, alone in their indicator) steps two at a time (the EMA column 7.5 cycles a value
/// became 5.3, SMMA's 8.0 became 5.4); an indicator holding SEVERAL averages (MACD, Keltner, the
/// volume oscillators, KVO, T3) steps them plain: the processor already overlaps their chains, so two
/// at a time only adds work (measured: never faster, often slower; Keltner through a strategy's
/// `on_bar`, its state in memory, 72 instructions a bar against 58, 15% slower). A single average
/// called that way still wins (the EMA 14%, RSI 25%): its own chain is what it waits on.
///
/// `repr(C)` keeps `previous` BETWEEN `before` and `x1`: adjacent, the step's two products read them
/// as one 16-byte load right after two 8-byte stores, which no store can forward, a stall on every
/// value of a stream (measured on SMMA's column: the largest share of its time, on that load).
#[derive(Clone)]
#[repr(C)]
pub(crate) struct EmaCore<const SKIP: bool = false, const TWO_STEP: bool = true> {
    pub(crate) gain: f64,
    pub(crate) keep: f64,
    /// `keep * keep` and `gain * keep`, the two-step constants.
    pub(crate) k2: f64,
    pub(crate) gk: f64,
    /// The period, as built.
    pub(crate) n: usize,
    /// Values seen on the ladder, then [`SEEDED`]. The value at index `end - 1` completes the seed
    /// (`end` is `usize::MAX` for a period of 0, which never does).
    pub(crate) i: usize,
    pub(crate) end: usize,
    pub(crate) seed: f64,
    /// The average one value before `previous`.
    before: f64,
    pub(crate) previous: f64,
    /// The last value in.
    x1: f64,
}

impl<const SKIP: bool, const TWO_STEP: bool> EmaCore<SKIP, TWO_STEP> {
    #[inline]
    fn build(n: usize, gain: f64, keep: f64) -> Self {
        let skip = usize::from(SKIP);
        EmaCore {
            gain,
            keep,
            k2: keep * keep,
            gk: gain * keep,
            n,
            i: 0,
            end: if n == 0 { usize::MAX } else { n + skip },
            seed: -0.0,
            previous: f64::NAN,
            before: f64::NAN,
            x1: f64::NAN,
        }
    }

    /// The exponential moving average over `n` values.
    #[inline]
    pub(crate) fn new(n: usize) -> Self {
        let alpha = vike_math::smoothing::exponential_moving_average_alpha(n);
        Self::build(n, alpha, 1.0 - alpha)
    }

    /// Wilder's smoothing over `n` values.
    #[inline]
    pub(crate) fn wilder(n: usize) -> Self {
        Self::build(n, 1.0 / n as f64, (n as f64 - 1.0) / n as f64)
    }

    pub(crate) fn clear(&mut self) {
        self.i = 0;
        self.seed = -0.0;
        self.previous = f64::NAN;
        self.before = f64::NAN;
        self.x1 = f64::NAN;
    }

    /// New constants, for a core whose period moves value by value.
    #[inline]
    pub(crate) fn set_gains(&mut self, gain: f64, keep: f64) {
        (self.gain, self.keep, self.k2, self.gk) = (gain, keep, keep * keep, gain * keep);
    }

    /// The average is `v` now and was `v` the value before, fed `v`: the state a seed leaves.
    #[inline]
    pub(crate) fn settle(&mut self, v: f64) {
        (self.previous, self.before, self.x1) = (v, v, v);
    }

    /// The steady step alone: for a core that counts the seed of several averages with one counter of
    /// its own and steps them all once that counter is done.
    #[inline]
    pub(crate) fn step(&mut self, x: f64) -> f64 {
        let e = self.peek(x);
        self.commit(x, e);
        e
    }

    /// The value [`EmaCore::step`] would give, committed to nothing.
    #[inline]
    pub(crate) fn peek(&self, x: f64) -> f64 {
        self.peek_scaled(self.gain * x)
    }

    /// [`EmaCore::peek`] with `x * gain` made by the caller (see `crate::fast_k::EfiCore::push`).
    #[inline]
    pub(crate) fn peek_scaled(&self, scaled: f64) -> f64 {
        if TWO_STEP {
            (scaled + self.gk * self.x1) + self.k2 * self.before
        } else {
            scaled + self.keep * self.previous
        }
    }

    /// Takes `e`, the value [`EmaCore::peek`] gave for `x`, as the new average.
    #[inline]
    pub(crate) fn commit(&mut self, x: f64, e: f64) {
        if TWO_STEP {
            (self.before, self.previous, self.x1) = (self.previous, e, x);
        } else {
            self.previous = e;
        }
    }

    /// Whether the seed is complete: from here on [`EmaCore::push`] is [`EmaCore::step`].
    #[inline]
    pub(crate) fn seeded(&self) -> bool {
        self.i == SEEDED
    }

    #[inline(always)]
    pub(crate) fn push(&mut self, x: f64) -> f64 {
        if self.i == SEEDED {
            return self.step(x);
        }
        let i = self.i;
        self.i = i + 1;
        if SKIP && i == 0 {
            return f64::NAN;
        }
        self.seed += x;
        if i + 1 < self.end {
            return f64::NAN;
        }
        self.i = SEEDED;
        self.settle(self.seed / self.n as f64);
        self.previous
    }

    /// [`EmaCore::push`] seeded with the FIRST value instead of the mean of the first `n`: that value
    /// is the first output, and the same recurrence runs from the second value on.
    #[inline(always)]
    pub(crate) fn push_from_first(&mut self, x: f64) -> f64 {
        if self.i == 0 {
            self.i = SEEDED;
            self.settle(x);
            return x;
        }
        self.push(x)
    }

    /// [`EmaCore::push`] started from 0: the average before the first value is 0, so the first
    /// output is `0 * keep + x * gain`, and the same recurrence runs on.
    #[inline(always)]
    pub(crate) fn push_from_zero(&mut self, x: f64) -> f64 {
        if self.i == 0 {
            self.i = SEEDED;
            self.settle(0.0);
        }
        self.push(x)
    }
}

/// MACD: a fast and a slow EMA of the close, their difference, and an EMA of that difference
/// (started with the first `signal` live differences). `[macd, signal, histogram]`, `NaN` while a
/// line is not defined yet.
#[derive(Clone)]
pub(crate) struct MacdCore {
    /// Three averages in one indicator step plain (see [`EmaCore`]).
    fast: EmaCore<false, false>,
    slow: EmaCore<false, false>,
    sig: EmaCore<false, false>,
    /// Pushes still to go before all three averages are seeded; 0 is the branch-free steady state.
    warm: usize,
}

impl MacdCore {
    #[inline]
    pub(crate) fn new(fast: usize, slow: usize, signal: usize) -> Self {
        MacdCore {
            fast: EmaCore::new(fast),
            slow: EmaCore::new(slow),
            sig: EmaCore::new(signal),
            // The line is defined once both averages are seeded (push `max(fast, slow)`), and the
            // signal seeds with the `signal`-th live value.
            warm: fast.max(slow).saturating_add(signal).saturating_sub(1),
        }
    }

    pub(crate) fn clear(&mut self) {
        self.fast.clear();
        self.slow.clear();
        self.sig.clear();
        self.warm = self.fast.n.max(self.slow.n).saturating_add(self.sig.n).saturating_sub(1);
    }

    #[inline(always)]
    pub(crate) fn push(&mut self, c: f64) -> [f64; 3] {
        if self.warm == 0 {
            // Steady state: three recurrences and nothing else, [`EmaCore::step`] (what
            // [`EmaCore::push`] runs past its seed), so the stream and the batch agree bit for bit.
            let m = self.fast.step(c) - self.slow.step(c);
            let g = self.sig.step(m);
            return [m, g, m - g];
        }
        self.warm -= 1;
        let m = self.fast.push(c) - self.slow.push(c);
        if m.is_nan() {
            return [f64::NAN; 3];
        }
        let s = self.sig.push(m);
        [m, s, m - s]
    }
}

/// Bollinger Bands: a `n`-value mean and `mult` population standard deviations either side, from
/// running sums of the window shifted by its oldest value at the last rebuild (so a price near a
/// million with moves of a hundredth keeps its digits), rebuilt every `ceil(512 / n)` laps.
///
/// Warm-up is the `NaN` multiplier of [`SmaCore`]; a `NaN` mean, or a variance that came out
/// negative, takes the cold rebuild path. So does a variance under a hundred thousandth of the mean
/// square of the value that has just LEFT the window: the sums keep the rounding error of every term that
/// went through them (about `eps` times its square), so a bad tick of a thousand times the price level
/// would otherwise keep its error in the deviation until the scheduled rebuild (measured: 1e-2 relative
/// at worst); one compare against a term the update already formed catches it.
#[derive(Clone)]
pub(crate) struct BollingerCore {
    inverse: f64,
    inverse_n: f64,
    mult: f64,
    buffer: Vec<f64>,
    head: usize,
    laps: usize,
    laps_per: usize,
    shift: f64,
    s1: f64,
    s2: f64,
    /// `inverse * 1e-5` once the first lap of the ring has ended, `NaN` before: the share of the leaving
    /// term's square under which the variance is not trusted.
    kp: f64,
}

impl BollingerCore {
    #[inline]
    pub(crate) fn new(n: usize, mult: f64) -> Self {
        BollingerCore {
            inverse: f64::NAN,
            inverse_n: if n == 0 { f64::NAN } else { 1.0 / n as f64 },
            mult,
            buffer: vec![0.0; n.clamp(1, RING_CAP)],
            head: 0,
            laps: 0,
            laps_per: SmaCore::laps_per(n),
            shift: 0.0,
            s1: 0.0,
            s2: 0.0,
            kp: f64::NAN,
        }
    }

    pub(crate) fn clear(&mut self) {
        self.buffer.fill(0.0);
        self.head = 0;
        self.laps = 0;
        self.shift = 0.0;
        self.s1 = 0.0;
        self.s2 = 0.0;
        self.inverse = f64::NAN;
        self.kp = f64::NAN;
    }

    #[inline(always)]
    pub(crate) fn push(&mut self, x: f64) -> [f64; 3] {
        let old = std::mem::replace(&mut self.buffer[self.head], x);
        self.head += 1;
        let (d, o) = (x - self.shift, old - self.shift);
        let (d2, o2) = (d * d, o * o);
        self.s1 += d - o;
        self.s2 += d2 - o2;
        if self.head == self.buffer.len() {
            self.head = 0;
            self.laps += 1;
            // The first lap always rebuilds: until then the sums ran with a shift of 0 on raw prices.
            if self.laps >= self.laps_per || self.inverse.is_nan() {
                let (shift, s1, s2) = shifted_sums_inline(&self.buffer, 0);
                self.shift = shift;
                self.s1 = s1;
                self.s2 = s2;
                self.laps = 0;
            }
            self.inverse = self.inverse_n;
            self.kp = self.inverse_n * 1.0e-5;
        }
        let m = self.s1 * self.inverse;
        let var = self.s2 * self.inverse - m * m;
        // A comparison with a `NaN` is false, so a `NaN` variance (warming up, or a `NaN` in the window)
        // falls through to the cold path with the negative ones (cancellation) and the ones under a
        // hundred thousandth of the mean square of the term that has just left (a bad tick).
        if var >= o2 * self.kp {
            let mean = self.shift + m;
            let sd = var.sqrt();
            return [mean + self.mult * sd, mean, mean - self.mult * sd];
        }
        // Cold, and written inline over a shared slice: a `&mut self` method call here would keep the
        // sums in memory across every iteration of a caller's loop.
        if self.inverse.is_nan() {
            return [f64::NAN; 3];
        }
        let (shift, s1, s2) = shifted_sums_inline(&self.buffer, self.head);
        self.shift = shift;
        self.s1 = s1;
        self.s2 = s2;
        let m = s1 * self.inverse;
        let var = (s2 * self.inverse - m * m).max(0.0);
        if var.is_nan() {
            return [f64::NAN; 3];
        }
        let mean = shift + m;
        let sd = var.sqrt();
        [mean + self.mult * sd, mean, mean - self.mult * sd]
    }
}

/// [`shifted_sums_inline`] out of line, so the rebuild stays off its caller's hot loop
/// (`crate::fast_j`'s `SampleVar`: inline, the close-to-close stream measured a value slower).
#[cold]
#[inline(never)]
pub(crate) fn shifted_sums(buffer: &[f64], head: usize) -> (f64, f64, f64) {
    shifted_sums_inline(buffer, head)
}

/// The window (oldest value at `head`) as `(shift, sum(x - shift), sum((x - shift)^2))`, `shift`
/// being the oldest value when it is finite: the one rebuild of every shifted-variance ring of one
/// stream (`BollingerCore`, `crate::fast_d2::StddevCore`, `crate::fast_r`'s `ZscoreCore` inline;
/// `crate::fast_j`'s `SampleVar` through [`shifted_sums`]).
/// `inline(always)`: measured on the column loops, out of line it cost stddev 3 and the spread
/// z-score 9 instructions a value more (spills around the call); inline, %B, width, Bollinger -5..-8.
#[inline(always)]
pub(crate) fn shifted_sums_inline(buffer: &[f64], head: usize) -> (f64, f64, f64) {
    let shift = if buffer[head].is_finite() { buffer[head] } else { 0.0 };
    let (mut s1, mut s2) = (0.0_f64, 0.0_f64);
    for &v in buffer[head..].iter().chain(&buffer[..head]) {
        let d = v - shift;
        s1 += d;
        s2 += d * d;
    }
    (shift, s1, s2)
}
