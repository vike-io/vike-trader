//! Summation: the compensated sum and its single step, the exact sum, and the fixed-order folds the
//! streaming indicators keep.
//!
//! Two summation rules exist in this workspace ON PURPOSE (this crate's module doc, rule 3): the
//! compensated sum [`compensated_sum`] and the plain left fold (`iter().sum()` or `acc += x`). They
//! answer in different last bits, and every pinned number was recorded under one of them, so a site
//! never switches between them in passing.
//!
//! [`compensated_sums_sixteen_lanes`] is the compensated rule in ANOTHER ORDER, for a sum long enough to be
//! bound by the one addition a value its running total waits on: sixteen running totals side by side, each
//! compensated, closed by one compensated sum. A site takes it knowingly too (its doc says what it promises
//! against [`compensated_sum`] and what it only measured).
//!
//! [`compensated_sum`] is Neumaier's compensated summation as CPython ≥ 3.12 computes `sum()` over
//! floats (gh-100425, `bltinmodule.c`'s float fast path): the parity fixtures (`fixtures/r*/`) were
//! recorded against it, and the ported call sites that Python wrote as builtin `sum(...)` over floats
//! use it. [`neumaier_add`] is its one step, shared with the order language's running sum
//! (`vike_tactics::rolling::RollingSum`), which keeps its own sum and carry.
//!
//! [`exact_sum`] is neither rule and folds no figure a run reports: it is Shewchuk's exact expansion,
//! rounded once, so its answer does not depend on the order of its terms. It is what a COMPARISON of two
//! sums of the same terms, listed in two orders, reads.

/// One compensated step: add `x` to the running `sum`, carrying the rounding error in `carry`
/// (Neumaier: the compensation is taken against the larger magnitude). The caller folds `carry` back
/// when it reads the total. [`compensated_sum`] and `vike_tactics::rolling::RollingSum` run exactly
/// this expression.
#[inline]
pub fn neumaier_add(sum: &mut f64, carry: &mut f64, x: f64) {
    let t = *sum + x;
    if sum.abs() >= x.abs() {
        *carry += (*sum - t) + x;
    } else {
        *carry += (x - t) + *sum;
    }
    *sum = t;
}

/// Neumaier-compensated sum matching CPython's `builtin_sum` float fast path
/// (start = 0, then per item: [`neumaier_add`]; final
/// `if c != 0.0 && c.is_finite() { r += c }` — the sign/NaN guard is CPython's).
pub fn compensated_sum<I: IntoIterator<Item = f64>>(items: I) -> f64 {
    let mut sum = CompensatedSum::default();
    for x in items {
        sum.add(x);
    }
    sum.total()
}

/// [`compensated_sum`] fed one item at a time, so one walk can keep several sums: after the same items
/// in the same order, [`CompensatedSum::total`] is [`compensated_sum`]'s answer bit for bit (it is that
/// function's own fold).
#[derive(Debug, Clone, Copy, Default)]
pub struct CompensatedSum {
    sum: f64,
    carry: f64,
}

impl CompensatedSum {
    /// Adds `x` ([`neumaier_add`]).
    #[inline]
    pub fn add(&mut self, x: f64) {
        neumaier_add(&mut self.sum, &mut self.carry, x);
    }

    /// The sum of every item added, `0.0` for none.
    #[inline]
    pub fn total(&self) -> f64 {
        // "Avoid losing the sign on a negative result, and don't let adding the
        //  compensation convert an infinite or overflowed sum to a NaN." — CPython
        if self.carry != 0.0 && self.carry.is_finite() { self.sum + self.carry } else { self.sum }
    }
}

/// How many lanes [`compensated_sums_sixteen_lanes`] folds on.
const LANES: usize = 16;

/// `K` compensated sums over ONE walk of `values`, each on SIXTEEN lanes: sum `k` adds
/// `terms(i, values[i])[k]`, the lane `i % 16` taking it into its own sum and carry; each total is then one
/// [`compensated_sum`] of the sixteen lanes' sums followed by their sixteen carries.
///
/// Why: [`compensated_sum`] adds every value to ONE running total, so a long sum costs an addition's latency
/// a value whatever else the processor could do meanwhile (measured: 4.8 cycles a value, 2.0 here). The
/// lanes are sixteen running totals that wait on nothing of each other's.
///
/// What it answers against [`compensated_sum`] over the same terms:
/// - **Up to sixteen values, the same bits, always**: each value is alone in its lane, so the closing sum IS
///   [`compensated_sum`] over them in order (the zeros of the empty lanes and of the carries add nothing).
/// - **Longer, the same bits wherever both are the terms' sum rounded once** ([`exact_sum`]). Each rule
///   keeps the rounding error of every addition it makes, so each misses that only when the true sum lies
///   closer to a rounding boundary than the errors of adding the carries themselves. No bit differed on any
///   series it was measured on (decision 0294's amendment of 2026-12-28 lists them). It is NOT a promise: a
///   pin recorded under one order is checked, not assumed, when its site moves to the other.
/// - A term that is not finite answers as [`compensated_sum`] does: the plain sum of what is not finite.
///
/// The lane step takes the rounding error by Knuth's TwoSum (six additions, no comparison) where
/// [`neumaier_add`] compares magnitudes first. Both are the exact error of one finite addition, so a lane's
/// carry is the bits [`neumaier_add`] would keep; without a comparison the sixteen steps are plain packed
/// additions.
///
/// A walk that writes its terms a row of sixteen at a time keeps the same sums in
/// [`CompensatedSumsSixteenLanes`], this function's own fold.
///
/// No production caller since 2026-12-29 (`vike-analytics`' report and doors keep their sums in
/// [`CompensatedSumsSixteenLanes`]): kept as the slice form of the lane order, the reference the tests of
/// [`CompensatedSumsSixteenLanes`] and of `vike-analytics`' K-ratio read their bits against.
pub fn compensated_sums_sixteen_lanes<const K: usize>(
    values: &[f64],
    terms: impl Fn(usize, f64) -> [f64; K],
) -> [f64; K] {
    let mut sums = CompensatedSumsSixteenLanes::<K>::default();
    let (chunks, rest) = values.as_chunks::<LANES>();
    for (c, chunk) in chunks.iter().enumerate() {
        // A chunk's terms first, then each step as one operation over all the lanes.
        let mut x = [[0.0_f64; LANES]; K];
        for j in 0..LANES {
            let term = terms(c * LANES + j, chunk[j]);
            for k in 0..K {
                x[k][j] = term[k];
            }
        }
        for (k, row) in x.iter().enumerate() {
            sums.add_row(k, row);
        }
    }
    let walked = chunks.len() * LANES;
    for (j, &value) in rest.iter().enumerate() {
        let term = terms(walked + j, value);
        for k in 0..K {
            two_sum_add(&mut sums.sum[k][j], &mut sums.carry[k][j], term[k]);
        }
    }
    sums.totals()
}

/// [`compensated_sums_sixteen_lanes`]' `K` sums kept by the caller and fed a ROW of sixteen terms at a time, term
/// `j` into lane `j`, so a walk that writes each kind of term for sixteen values in one loop (a loop the
/// processor runs packed) keeps the sums beside whatever else it reads off those values. After the same terms
/// in the same lanes, [`Self::totals`] are that function's bits (it is that function's own fold, and its lane
/// step is [`two_sum_add`]'s arithmetic a lane). Each sum `k` reads only its own rows, so two walks that feed
/// sum `k` the same rows answer the same bits for it, whatever else either one sums.
///
/// A row past the values' end carries `0.0` in its empty lanes, and that moves no bit: a lane's sum and carry
/// start at `+0.0` and neither can become `-0.0` (an addition answers `-0.0` only from two of them), and
/// `+0.0` added to either leaves it as it was.
#[derive(Debug, Clone, Copy)]
pub struct CompensatedSumsSixteenLanes<const K: usize> {
    sum: [[f64; LANES]; K],
    carry: [[f64; LANES]; K],
}

impl<const K: usize> Default for CompensatedSumsSixteenLanes<K> {
    fn default() -> Self {
        Self { sum: [[0.0; LANES]; K], carry: [[0.0; LANES]; K] }
    }
}

impl<const K: usize> CompensatedSumsSixteenLanes<K> {
    /// Adds `row` to sum `k`, `row[j]` into lane `j`.
    #[inline]
    pub fn add_row(&mut self, k: usize, row: &[f64; 16]) {
        lanes_add(&mut self.sum[k], &mut self.carry[k], row);
    }

    /// Adds `term(j, row[j])` to sums `first..first + M`, into lane `j` of each: [`Self::add_row`] of the rows
    /// of `term`, to the bit, with no row written out between. Out of line ON PURPOSE, as [`lanes_add`] is: on
    /// its own the loop compiles to packed operations, two lanes an instruction (measured, 2026-12-29, at two
    /// sums a call; a loop writing five rows ran a lane at a time, and a loop a sum, `term` taken again for
    /// each, cost the moments a tenth more).
    #[inline(never)]
    pub fn add_terms<const M: usize>(
        &mut self,
        first: usize,
        row: &[f64; LANES],
        term: impl Fn(usize, f64) -> [f64; M],
    ) {
        let (sums, carries) = (&mut self.sum[first..][..M], &mut self.carry[first..][..M]);
        for (j, &value) in row.iter().enumerate() {
            for ((sum, carry), x) in sums.iter_mut().zip(carries.iter_mut()).zip(term(j, value)) {
                two_sum_add(&mut sum[j], &mut carry[j], x);
            }
        }
    }

    /// Each sum's total: one [`compensated_sum`] of its sixteen lanes' sums, then of their carries.
    pub fn totals(&self) -> [f64; K] {
        std::array::from_fn(|k| {
            let mut total = CompensatedSum::default();
            for lane in self.sum[k] {
                total.add(lane);
            }
            // A lane's carry is not finite only where its sum is not either, and that sum already says so.
            for lane in self.carry[k] {
                if lane.is_finite() {
                    total.add(lane);
                }
            }
            total.total()
        })
    }
}

/// One compensated step of ONE lane: `x` into `sum`, the addition's rounding error into `carry` (TwoSum).
#[inline]
fn two_sum_add(sum: &mut f64, carry: &mut f64, x: f64) {
    let t = *sum + x;
    let virtual_x = t - *sum;
    *carry += (*sum - (t - virtual_x)) + (x - virtual_x);
    *sum = t;
}

/// [`two_sum_add`] of every lane at once, `x[j]` into lane `j`: the same arithmetic a lane, in ONE loop over the
/// lanes, so a sum kept in memory beside others ([`CompensatedSumsSixteenLanes`]) loads and stores each lane once.
/// Out of line ON PURPOSE: on its own it compiles to packed operations, two lanes an instruction, where inlined
/// into a walk it ran a lane at a time (measured, 2026-12-29: a report's eleven sums cost twice the instructions).
#[inline(never)]
fn lanes_add(sum: &mut [f64; LANES], carry: &mut [f64; LANES], x: &[f64; LANES]) {
    for j in 0..LANES {
        let t = sum[j] + x[j];
        let virtual_x = t - sum[j];
        carry[j] += (sum[j] - (t - virtual_x)) + (x[j] - virtual_x);
        sum[j] = t;
    }
}

/// The sum of `terms` rounded ONCE: Shewchuk's exact expansion (the running sum kept as non-overlapping
/// partials, no rounding error dropped), then that exact sum rounded to the nearest double, ties to even,
/// as CPython's `math.fsum` rounds it (`mathmodule.c`, the half-even fix across partials included). So
/// the answer is the true sum's nearest double whatever the order of the terms, which neither
/// [`compensated_sum`] nor the plain fold promises (`[1e-16, 1.0, 1e16]`: `1e16 + 2` here, `1e16` there).
///
/// `0.0` for no terms. A non-finite term makes the answer the plain sum of the non-finite terms (an
/// infinity, or NaN for a NaN or for both infinities), and a running sum of finite terms past
/// `f64::MAX` answers that infinity, where `math.fsum` raises.
pub fn exact_sum(terms: &[f64]) -> f64 {
    let mut partials: Vec<f64> = Vec::new();
    // the non-finite terms' plain sum, the answer when it is not 0
    let mut special = 0.0_f64;
    for &term in terms {
        if !term.is_finite() {
            special += term;
            continue;
        }
        let mut x = term;
        let mut kept = 0;
        for j in 0..partials.len() {
            let mut y = partials[j];
            if x.abs() < y.abs() {
                std::mem::swap(&mut x, &mut y);
            }
            let hi = x + y;
            let lo = y - (hi - x);
            if lo != 0.0 {
                partials[kept] = lo;
                kept += 1;
            }
            x = hi;
        }
        partials.truncate(kept);
        if !x.is_finite() {
            special += x;
            partials.clear();
        } else if x != 0.0 {
            partials.push(x);
        }
    }
    if special != 0.0 {
        return special;
    }
    let Some(mut hi) = partials.pop() else { return 0.0 };
    // the partials summed from the top until the sum is inexact: `lo` is what that one rounding dropped
    let mut lo = 0.0;
    while let Some(y) = partials.pop() {
        let x = hi;
        hi = x + y;
        lo = y - (hi - x);
        if lo != 0.0 {
            break;
        }
    }
    // a tie the partials below `lo` break: round toward them instead
    if let Some(&below) = partials.last()
        && ((lo < 0.0 && below < 0.0) || (lo > 0.0 && below > 0.0))
    {
        let y = lo * 2.0;
        let x = hi + y;
        if x - hi == y {
            hi = x;
        }
    }
    hi
}

/// The sum of a ring buffer in its storage (slot) order, a plain fold from `0.0`: a streaming core's
/// rebuild of a running sum, where the order does not matter to the core but must stay fixed to the bit.
#[inline(always)]
pub fn ring_sum_in_slot_order(buffer: &[f64]) -> f64 {
    buffer.iter().fold(0.0, |a, &v| a + v)
}

/// The sum of a ring buffer read oldest to newest (the oldest value at `head`), a plain fold from
/// `0.0`: a streaming core's cold-path rebuild of a running sum. Cold and never inlined, as the
/// cores that call it on a rare branch want.
#[cold]
#[inline(never)]
pub fn ring_sum_oldest_first(buffer: &[f64], head: usize) -> f64 {
    buffer[head..].iter().chain(&buffer[..head]).fold(0.0, |a, &v| a + v)
}

/// `Σ |v - m|` over `w` in a fixed order on EIGHT lanes: four accumulators of two lanes each (each
/// lane a stride of eight values), then the remainder one by one. Not
/// [`absolute_deviation_sum_four_lanes`]: the two association orders give different last bits, and
/// each is pinned by the indicator that runs it (`cci`'s and `mad`'s cores).
#[inline(always)]
pub fn absolute_deviation_sum_eight_lanes(w: &[f64], m: f64) -> f64 {
    let mut accumulator = [[0.0_f64; 2]; 4];
    let (chunks, remainder) = w.as_chunks::<8>();
    for c in chunks {
        for (a, p) in accumulator.iter_mut().zip(c.as_chunks::<2>().0) {
            a[0] += (p[0] - m).abs();
            a[1] += (p[1] - m).abs();
        }
    }
    let mut tail = 0.0_f64;
    for &v in remainder {
        tail += (v - m).abs();
    }
    (((accumulator[0][0] + accumulator[0][1]) + (accumulator[1][0] + accumulator[1][1]))
        + ((accumulator[2][0] + accumulator[2][1]) + (accumulator[3][0] + accumulator[3][1])))
        + tail
}

/// `Σ |d - m|` over `w` in storage order on FOUR lanes: four named accumulators over chunks of four,
/// the remainder one by one, then `((a0 + a1) + (a2 + a3)) + tail`. A fixed slot to lane map keeps
/// every caller bit-identical; the lanes are four named locals because an array of them indexed in a
/// loop was kept in memory (measured: 9.8 ns against 6.3 ns for a ring of 20). Not
/// [`absolute_deviation_sum_eight_lanes`] (different last bits, each pinned).
#[inline]
pub fn absolute_deviation_sum_four_lanes(w: &[f64], m: f64) -> f64 {
    let (mut a0, mut a1, mut a2, mut a3) = (0.0_f64, 0.0_f64, 0.0_f64, 0.0_f64);
    let (chunks, remainder) = w.as_chunks::<4>();
    for c in chunks {
        a0 += (c[0] - m).abs();
        a1 += (c[1] - m).abs();
        a2 += (c[2] - m).abs();
        a3 += (c[3] - m).abs();
    }
    let mut tail = 0.0_f64;
    for &d in remainder {
        tail += (d - m).abs();
    }
    ((a0 + a1) + (a2 + a3)) + tail
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every golden below is preceded by an `assert_ne!` against the naive fold it must beat, so a
    /// case that has stopped discriminating fails LOUDLY instead of passing for the wrong reason —
    /// the shape `crates/vike-core/tests/integration/drawdown_measures_own_pnl.rs` already uses. Assertions are
    /// on `to_bits()` rather than on `==`, because this function's whole subject is the last bit
    /// and because `-0.0 == 0.0` compares equal while the bits do not.
    ///
    /// ⚠ The inputs are exact powers of two and small integers ON PURPOSE. A vector built from a
    /// transcendental would pin whatever `libm` answered on the box that recorded it, which is the
    /// failure `docs/decisions/0032-transcendentals-come-from-the-libm-crate-not-the-platform.md`
    /// exists to prevent; every literal here is derivable by hand from IEEE 754 alone.
    ///
    /// ⚠ **`c != 0.0` is an EQUIVALENT MUTANT in this port and has deliberately no test.** CPython
    /// reaches a `-0.0` compensation through a caller-supplied `start`; this signature has none, so
    /// `f_result` is seeded `+0.0` and round-to-nearest yields `-0.0` only from `(-0.0) + (-0.0)`.
    /// Deleting that half of the guard changes no output reachable from here. Do not go looking for
    /// the case that covers it — there isn't one, and that is the finding rather than a gap.
    const NAIVE_LOSES_THE_SMALL_TERM: [f64; 3] = [1e100, 1.0, -1e100];
    const NAIVE_LOSES_IT_ON_THE_OTHER_BRANCH: [f64; 3] = [1.0, 1e100, -1e100];

    fn naive(xs: &[f64]) -> f64 {
        xs.iter().copied().sum()
    }

    #[test]
    fn the_compensation_recovers_a_term_a_naive_fold_drops() {
        // 1e100 swallows 1.0 whole — the ulp up there is ~1e84 — and the closing -1e100 then
        // cancels the big term, so a naive fold returns 0.0 as if the 1.0 had never been added.
        // Neumaier carries the lost 1.0 in `c` and folds it back at the end.
        let xs = NAIVE_LOSES_THE_SMALL_TERM;
        assert_ne!(
            naive(&xs).to_bits(),
            1.0_f64.to_bits(),
            "the naive fold must LOSE the term here, or this case is not testing compensation"
        );
        assert_eq!(naive(&xs).to_bits(), 0.0_f64.to_bits());
        assert_eq!(compensated_sum(xs).to_bits(), 1.0_f64.to_bits());
    }

    #[test]
    fn both_magnitude_branches_carry_the_compensation() {
        // The `if f_result.abs() >= x.abs()` split is not cosmetic: the two arms subtract in
        // opposite orders, and only the one matching the magnitudes keeps the small term. The
        // vector above enters the big value FIRST (so the surviving compensation is taken on the
        // `>=` arm); this one enters it SECOND, which routes the same recovery through `else`.
        // Inverting the comparison makes BOTH return 0.0, which is what these two cases pin.
        let xs = NAIVE_LOSES_IT_ON_THE_OTHER_BRANCH;
        assert_ne!(naive(&xs).to_bits(), 1.0_f64.to_bits());
        assert_eq!(compensated_sum(xs).to_bits(), 1.0_f64.to_bits());
    }

    #[test]
    fn an_infinite_sum_is_not_turned_into_a_nan_by_its_own_compensation() {
        // `c` becomes NaN the moment a term is infinite — `(inf - inf)` — and adding that back
        // would report NaN for a sum that is honestly infinite. `c.is_finite()` is what stops it,
        // and this is the case that fails if that half of the guard is deleted.
        let got = compensated_sum([f64::INFINITY, 1.0]);
        assert!(got.is_infinite() && got.is_sign_positive(), "got {got}");
        assert_eq!(compensated_sum([f64::NEG_INFINITY, 1.0]), f64::NEG_INFINITY);
    }

    #[test]
    fn a_nan_term_still_produces_a_nan() {
        // The guard must not launder a NaN INPUT into a finite answer — it only refuses to let a
        // NaN COMPENSATION spoil a good running total.
        assert!(compensated_sum([f64::NAN, 1.0]).is_nan());
        assert!(compensated_sum([1.0, f64::NAN]).is_nan());
    }

    #[test]
    fn an_empty_sum_is_positive_zero_and_a_single_term_is_itself() {
        // CPython's `sum(())` is `0`, positive. The bit check is the point: `-0.0` would compare
        // equal under `==` and is a different value to every consumer that divides by it.
        assert_eq!(compensated_sum([]).to_bits(), 0.0_f64.to_bits());
        // ⚠ `-0.0` is NOT in this list — see the test below. Everything else passes through.
        for x in [1.0, -1.0, 0.5, f64::MIN_POSITIVE, f64::MAX] {
            assert_eq!(
                compensated_sum([x]).to_bits(),
                x.to_bits(),
                "a single term must pass through: {x}"
            );
        }
    }

    #[test]
    fn a_lone_negative_zero_comes_back_positive_which_is_cpythons_answer_too() {
        // ⚠ MEASURED, and it contradicted the obvious guess — this case was written asserting
        // pass-through and went red on its first run, which is why it is its own test now.
        //
        // The accumulator is seeded `+0.0`, and IEEE round-to-nearest makes `(+0.0) + (-0.0)`
        // POSITIVE zero (only `(-0.0) + (-0.0)` is negative). The compensation is then exactly
        // zero, so the closing `c != 0.0` guard does not fire and nothing restores the sign.
        //
        // This is FAITHFUL rather than a defect: CPython's `sum()` seeds its float fast path the
        // same way, so `sum([-0.0])` is `0.0` there too. A caller that needs the sign of a lone
        // `-0.0` must not route it through a summation — in either language.
        assert_eq!(compensated_sum([-0.0]).to_bits(), 0.0_f64.to_bits());
        assert_ne!(compensated_sum([-0.0]).to_bits(), (-0.0_f64).to_bits());
        // ⚠ And NO number of them changes that, which is the stronger statement: `(-0.0) + (-0.0)`
        // is the one case IEEE keeps negative, but the accumulator is `+0.0` before the first term
        // and `+0.0` after it, so that pairing is never reached from this signature. This is the
        // PROOF of the equivalent mutant named at the top of this module — `f_result` cannot be
        // `-0.0`, so the `c != 0.0` half of the closing guard has no reachable effect.
        assert_eq!(compensated_sum([-0.0, -0.0]).to_bits(), 0.0_f64.to_bits());
        assert_eq!(compensated_sum([-0.0, -0.0, -0.0]).to_bits(), 0.0_f64.to_bits());
    }

    /// Values chosen to round at every step: mixed magnitudes and signs, a seeded stream.
    fn rounding_values(n: usize) -> Vec<f64> {
        let mut state = 0x9E37_79B9_7F4A_7C15_u64;
        (0..n)
            .map(|i| {
                state = state
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                let unit = (state >> 11) as f64 / (1_u64 << 53) as f64 - 0.5;
                // every seventh value a thousand times the rest, every eleventh a thousandth
                unit * if i % 7 == 0 {
                    1e3
                } else if i % 11 == 0 {
                    1e-3
                } else {
                    1.0
                }
            })
            .collect()
    }

    #[test]
    fn sixteen_lanes_are_the_compensated_sum_bit_for_bit_up_to_sixteen_values() {
        // PROVABLE, so asserted on values built to defeat a naive fold: each value is alone in its lane.
        let awkward = [
            1e100, 1.0, -1e100, 1e-16, 1e16, -1e16, 0.1, 0.2, -0.3, -0.0, 3.0, 1e-300, -1e-300,
            0.7, 1e8, -1e8,
        ];
        for n in 0..=awkward.len() {
            let xs = &awkward[..n];
            let [lanes] = compensated_sums_sixteen_lanes(xs, |_, x| [x]);
            assert_eq!(
                lanes.to_bits(),
                compensated_sum(xs.iter().copied()).to_bits(),
                "{n} values"
            );
        }
    }

    #[test]
    fn sixteen_lanes_are_the_sum_rounded_once_on_long_series() {
        // MEASURED, not provable: on these series both orders are the exact sum's bits. A red here is a series
        // where the two compensated orders part, which the function's doc says can happen: read it first.
        for n in [17, 31, 32, 33, 100, 1_000, 4_099, 50_000] {
            let xs = rounding_values(n);
            let [lanes] = compensated_sums_sixteen_lanes(&xs, |_, x| [x]);
            assert_eq!(
                lanes.to_bits(),
                exact_sum(&xs).to_bits(),
                "{n} values against the exact sum"
            );
            assert_eq!(
                lanes.to_bits(),
                compensated_sum(xs.iter().copied()).to_bits(),
                "{n} values"
            );
        }
        let xs = rounding_values(50_000);
        assert_ne!(
            naive(&xs).to_bits(),
            exact_sum(&xs).to_bits(),
            "the naive fold must lose bits here, or this case is not testing compensation"
        );
    }

    #[test]
    fn sixteen_lanes_keep_several_sums_and_the_index_of_each_value() {
        let xs = rounding_values(1_003);
        let [plain, squares, weighted] =
            compensated_sums_sixteen_lanes(&xs, |i, x| [x, x * x, x * i as f64]);
        let [alone] = compensated_sums_sixteen_lanes(&xs, |_, x| [x]);
        assert_eq!(plain.to_bits(), alone.to_bits());
        let products: Vec<f64> = xs.iter().map(|x| x * x).collect();
        assert_eq!(squares.to_bits(), exact_sum(&products).to_bits());
        let by_index: Vec<f64> = xs.iter().enumerate().map(|(i, x)| x * i as f64).collect();
        assert_eq!(weighted.to_bits(), exact_sum(&by_index).to_bits());
    }

    /// Rows fed by the caller, written out or as the terms of a row of values, are
    /// [`compensated_sums_sixteen_lanes`]' bits over the same terms, the last row short and padded with `0.0`
    /// (and with a `-0.0` term inside, which pads nothing away), at every length up to several rows and on a long
    /// series; a sum no row was added to stays `0.0`.
    #[test]
    fn rows_of_sixteen_are_the_sixteen_lanes_bit_for_bit() {
        let mut xs = rounding_values(4_099);
        xs[37] = -0.0;
        for n in (0..70).chain([1_000, 4_099]) {
            let xs = &xs[..n];
            let mut rows = CompensatedSumsSixteenLanes::<2>::default();
            let mut terms = CompensatedSumsSixteenLanes::<3>::default();
            for chunk in xs.chunks(16) {
                let mut row = [[0.0; 16]; 2];
                for (j, &x) in chunk.iter().enumerate() {
                    row[0][j] = x;
                    row[1][j] = x * x;
                }
                rows.add_row(0, &row[0]);
                rows.add_row(1, &row[1]);
                terms.add_terms(1, &row[0], |_, x| [x, x * x]);
            }
            let fed = rows.totals().map(f64::to_bits);
            let walked = compensated_sums_sixteen_lanes(xs, |_, x| [x, x * x]).map(f64::to_bits);
            assert_eq!(fed, walked, "{n} values");
            let [untouched, termed @ ..] = terms.totals().map(f64::to_bits);
            assert_eq!((untouched, termed), (0, walked), "{n} values, as terms");
        }
    }

    #[test]
    fn sixteen_lanes_answer_what_is_not_finite_as_the_compensated_sum_does() {
        let mut xs = rounding_values(40);
        assert_eq!(
            compensated_sums_sixteen_lanes(&[], |_, x: f64| [x])[0].to_bits(),
            0.0_f64.to_bits()
        );
        xs[5] = f64::INFINITY;
        assert_eq!(compensated_sums_sixteen_lanes(&xs, |_, x| [x])[0], f64::INFINITY);
        xs[23] = f64::NEG_INFINITY;
        assert!(compensated_sums_sixteen_lanes(&xs, |_, x| [x])[0].is_nan(), "both infinities");
        xs[23] = 1.0;
        xs[38] = f64::NAN;
        assert!(compensated_sums_sixteen_lanes(&xs, |_, x| [x])[0].is_nan());
        // a finite sum past the largest double is that infinity, in the lane it overflows in
        let huge = [f64::MAX; 40];
        assert_eq!(compensated_sums_sixteen_lanes(&huge, |_, x| [x])[0], f64::INFINITY);
        assert_eq!(compensated_sum(huge), f64::INFINITY);
    }

    #[test]
    fn exact_sum_is_exact() {
        // 1e16's ulp is 2, so a naive fold drops the 1.0 at the tie and the closing term cancels the rest
        assert_ne!(naive(&[1e16, 1.0, -1e16]).to_bits(), 1.0_f64.to_bits());
        assert_eq!(exact_sum(&[1e16, 1.0, -1e16]).to_bits(), 1.0_f64.to_bits());
        // the doubles nearest 0.1, 0.2 and -0.3 sum to 2^-55 exactly; a naive fold lands one rounding off it
        assert_ne!(naive(&[0.1, 0.2, -0.3]).to_bits(), 2.7755575615628914e-17_f64.to_bits());
        assert_eq!(exact_sum(&[0.1, 0.2, -0.3]).to_bits(), 2.7755575615628914e-17_f64.to_bits());
        assert_eq!(exact_sum(&[]).to_bits(), 0.0_f64.to_bits());
    }

    #[test]
    fn exact_sum_rounds_once_where_the_compensated_sum_rounds_twice() {
        // 1e16 + 1 is a tie that the 1e-16 breaks upward: the true sum's one rounding is 1e16 + 2, while the
        // compensated sum rounds the tie to even first and then adds a carry too small to move it
        let xs = [1e-16, 1.0, 1e16];
        assert_eq!(compensated_sum(xs).to_bits(), 1e16_f64.to_bits());
        assert_eq!(exact_sum(&xs).to_bits(), 10_000_000_000_000_002.0_f64.to_bits());
    }

    #[test]
    fn exact_sum_of_a_non_finite_term_is_the_non_finite_terms_sum() {
        assert_eq!(exact_sum(&[1.0, f64::INFINITY, 2.0]), f64::INFINITY);
        assert!(exact_sum(&[f64::INFINITY, f64::NEG_INFINITY]).is_nan());
        assert!(exact_sum(&[1.0, f64::NAN]).is_nan());
        // a finite sum past the largest double is that infinity
        assert_eq!(exact_sum(&[f64::MAX, f64::MAX]), f64::INFINITY);
    }

    #[test]
    fn ordinary_sums_are_unchanged_by_the_compensation() {
        // Compensation must be INVISIBLE where a naive fold is already exact, or every ported site
        // would shift the moment it started using this function. Powers of two below 2^53 add
        // exactly, so both folds must agree bit for bit.
        for xs in [vec![1.0, 2.0, 4.0], vec![0.25, 0.5, 0.25], vec![-3.0, 1.0, 2.0]] {
            assert_eq!(
                compensated_sum(xs.iter().copied()).to_bits(),
                naive(&xs).to_bits(),
                "exact inputs must fold identically: {xs:?}"
            );
        }
    }
}
