//! Euler (successive-halving) parameter search — the pure, store-free core.
//!
//! The parameter sweep (`search::paramscan`) is a plain CARTESIAN GRID: every point of every axis is
//! evaluated, so resolution costs exponentially. Euler search (ported in spirit from LEAN's
//! `EulerSearchOptimizationStrategy`) buys the same FINAL resolution far cheaper: evaluate the
//! coarse grid once, then repeatedly halve the per-axis step and re-search only the immediate
//! neighbourhood of the current best point.
//!
//! ```text
//! depth 0        the caller's coarse grid                     N points
//! depth 1..=D    step_i /= 2; evaluate {best_i - step_i, best_i, best_i + step_i}^d
//!                (clamped to each axis's [min, max], deduped against everything
//!                already evaluated)                           <= 3^d - 1 new points per depth
//! ```
//!
//! **The evaluation-count tradeoff.** After `D` halvings the effective step is `step/2^D`, i.e.
//! the resolution of a grid with `2^D * (n_i - 1) + 1` values on each axis — `prod_i (2^D*(n_i-1)+1)`
//! points. Euler pays `N + D*(3^d - 1)` at most (usually far less: every candidate already seen is
//! skipped). For a 2-axis 5x5 grid at depth 3 that is at most 25 + 24 = 49 evaluations against
//! 33x33 = 1089 for the equivalent-resolution grid.
//!
//! A halving that fails to improve the incumbent is NOT a stop condition — it is the signal to
//! shrink again, since only a smaller step can reach the points between the incumbent and the ones
//! just rejected. The search runs the full depth budget and stops early ONLY when a depth produces
//! no unseen candidate at all (the neighbourhood is exhausted: every finer step canonicalizes onto
//! points already evaluated). [`SearchEulerTrace::depth_reached`] therefore reports the resolution
//! ACTUALLY attained, which is what the `search::euler` budget line compares against.
//!
//! The price is that it is a LOCAL refinement: it can only descend into the basin its coarse grid
//! already found, so a coarse grid too sparse to see a narrow optimum will refine the wrong peak
//! (pinned by `refinement_stays_in_the_basin_the_coarse_grid_chose`). Keep the coarse grid wide,
//! the depth bounded (`max_depth`, default
//! [`SearchEulerConfig::DEFAULT_MAX_DEPTH`]), and treat this as a refinement of a grid, not a replacement
//! for one.
//!
//! Scoring convention matches [`objective`]: HIGHER is better and `NaN` means "unrankable" —
//! a `NaN` point can never become the incumbent best (so refinement never chases a degenerate
//! point), and only becomes `best` at all if literally nothing finite was evaluated.
//!
//! **The search family.** This file is the pure core; its children are the methods and what they
//! share: [`euler`] is this core's store-backed wrapper over a `ProfileBacktest`, [`tpe`] and
//! [`genetic`] are the other two searchers, [`select`] is the ONE selector (which method, knob,
//! ranking and evaluator a run gets), [`trials`] is the trial-ledger recorder and `--resume`'s warm
//! cache, and [`objective`] holds the ranking objectives every method scores with. The `Optimizer`
//! seam ([`optimize`]) and the grid with its ranking ([`paramscan`]) are not search methods, and
//! [`trial_ledger`] holds the documents a search leaves.

/// One numeric axis of an Euler search: the coarse grid values the caller would have swept.
/// `values` needs at least one entry; the axis's `[min, max]` refinement box is its own
/// min/max, and the initial step is the smallest gap between consecutive sorted values (so a
/// non-uniform coarse axis refines at its own finest existing spacing).
#[derive(Debug, Clone, PartialEq)]
pub struct SearchAxis {
    pub key: String,
    pub values: Vec<f64>,
    /// Integer-valued axis: every candidate coordinate is rounded to a whole number, and the axis
    /// stops refining once its step falls below `1` (there is nothing between two integers).
    pub integral: bool,
}

impl SearchAxis {
    /// A continuous (float) axis.
    pub fn new(key: impl Into<String>, values: Vec<f64>) -> Self {
        SearchAxis { key: key.into(), values, integral: false }
    }

    /// An integer-valued axis (refinement floors its step at `1`).
    pub fn integral(key: impl Into<String>, values: Vec<f64>) -> Self {
        SearchAxis { key: key.into(), values, integral: true }
    }

    fn min(&self) -> f64 {
        self.values.iter().copied().fold(f64::INFINITY, f64::min)
    }

    fn max(&self) -> f64 {
        self.values.iter().copied().fold(f64::NEG_INFINITY, f64::max)
    }

    /// Initial step: the smallest gap between consecutive sorted coarse values, or `0` for a
    /// single-valued (pinned) axis — a `0`-step axis never generates neighbours, so it simply
    /// stays pinned through every refinement depth.
    fn initial_step(&self) -> f64 {
        let mut vs = self.values.clone();
        vs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let mut step = f64::INFINITY;
        for w in vs.windows(2) {
            let gap = w[1] - w[0];
            if gap > 0.0 && gap < step {
                step = gap;
            }
        }
        if step.is_finite() { step } else { 0.0 }
    }

    /// Snapshot a raw coordinate into this axis's box (and onto whole numbers if `integral`).
    fn canonicalize(&self, x: f64) -> f64 {
        let clamped = x.clamp(self.min(), self.max());
        if self.integral { clamped.round() } else { clamped }
    }
}

/// Bounds of an Euler search. `max_depth` is the number of successive halvings after the coarse
/// grid — the whole point of the knob is that the evaluation budget stays BOUNDED (see the module
/// doc's cost formula), so it is capped at [`SearchEulerConfig::MAX_DEPTH_CAP`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SearchEulerConfig {
    pub max_depth: u32,
}

impl SearchEulerConfig {
    /// Three halvings: 8x the coarse resolution on every axis, at most `3*(3^d - 1)` extra runs.
    pub const DEFAULT_MAX_DEPTH: u32 = 3;
    /// Hard ceiling on `max_depth` — 16 halvings is already 65536x the coarse resolution, well past
    /// any meaningful f64 parameter granularity, and the guard keeps a typo'd CLI value from
    /// spending an unbounded number of backtests.
    pub const MAX_DEPTH_CAP: u32 = 16;

    /// Clamp `max_depth` into `0..=MAX_DEPTH_CAP`. `0` is legal and means "coarse grid only",
    /// which makes an Euler search evaluate exactly the grid's points.
    pub fn with_depth(max_depth: u32) -> Self {
        SearchEulerConfig { max_depth: max_depth.min(Self::MAX_DEPTH_CAP) }
    }
}

impl Default for SearchEulerConfig {
    fn default() -> Self {
        SearchEulerConfig { max_depth: Self::DEFAULT_MAX_DEPTH }
    }
}

/// What an Euler search did: every point it evaluated, in evaluation order, plus the winner and
/// how many halvings it actually performed (`<= max_depth` — it stops early only once a halving
/// produces no unseen candidate).
#[derive(Debug, Clone)]
pub struct SearchEulerTrace {
    /// `(coordinates, score)` per evaluation, in the order they were evaluated. Length is the
    /// evaluation count the tradeoff is measured in.
    pub evaluated: Vec<(Vec<f64>, f64)>,
    /// Index into [`SearchEulerTrace::evaluated`] of the best (highest-scoring, non-`NaN`) point.
    /// `None` only for an empty search (no axes, or no values).
    pub best: Option<usize>,
    /// Halvings actually performed — counting only depths that produced at least one unseen
    /// candidate, so this IS the refinement resolution the run attained (`step / 2^depth_reached`).
    pub depth_reached: u32,
}

impl SearchEulerTrace {
    /// The winning `(coordinates, score)`, if anything was evaluated.
    pub fn best_point(&self) -> Option<&(Vec<f64>, f64)> {
        self.best.and_then(|i| self.evaluated.get(i))
    }

    /// How many evaluations the search spent.
    pub fn n_evaluated(&self) -> usize {
        self.evaluated.len()
    }
}

/// `true` when `cand` is a strictly better incumbent than `best`: higher score wins, and a `NaN`
/// candidate NEVER displaces a finite incumbent (the objective seam's "NaN = unrankable" rule —
/// refinement must not chase a degenerate point).
fn better(cand: f64, best: f64) -> bool {
    if cand.is_nan() {
        false
    } else if best.is_nan() {
        true
    } else {
        cand > best
    }
}

/// The cartesian product of every axis's coarse `values`, in odometer order (last axis varies
/// fastest) — the same deterministic order `search::paramscan::expand_paramscan` produces.
fn coarse_grid(axes: &[SearchAxis]) -> Vec<Vec<f64>> {
    if axes.is_empty() || axes.iter().any(|a| a.values.is_empty()) {
        return Vec::new();
    }
    let total: usize = axes.iter().map(|a| a.values.len()).product();
    let mut out = Vec::with_capacity(total);
    let mut index = vec![0usize; axes.len()];
    for _ in 0..total {
        out.push(axes.iter().zip(&index).map(|(a, &i)| a.canonicalize(a.values[i])).collect());
        for i in (0..axes.len()).rev() {
            index[i] += 1;
            if index[i] < axes[i].values.len() {
                break;
            }
            index[i] = 0;
        }
    }
    out
}

/// A dedup key for a coordinate vector: raw f64 bit patterns. Exact equality is the RIGHT
/// predicate here — every candidate is produced by the same `canonicalize` arithmetic from the same
/// incumbent, so a repeat is bit-identical; an epsilon match would instead silently drop genuinely
/// distinct neighbours at deep refinement levels.
fn key_of(point: &[f64]) -> Vec<u64> {
    point.iter().map(|x| x.to_bits()).collect()
}

/// Keep only the points not already in `seen`, in INPUT order, registering each survivor.
/// Deduping a whole depth's candidate list up front is equivalent to deduping one-at-a-time as the
/// old point-wise loop did: `seen` membership depends only on the candidate coordinates, never on a
/// score, so evaluation order cannot change which candidates survive.
fn dedup_new(
    points: Vec<Vec<f64>>,
    seen: &mut std::collections::HashSet<Vec<u64>>,
) -> Vec<Vec<f64>> {
    points.into_iter().filter(|p| seen.insert(key_of(p))).collect()
}

/// Run a bounded Euler (successive-halving) search over `axes`, scoring each point with `evaluation`
/// (HIGHER is better, `NaN` = unrankable). Deterministic: the coarse grid is evaluated in odometer
/// order and each refinement's neighbourhood in odometer order over `{-step, 0, +step}` per axis.
///
/// Returns the full [`SearchEulerTrace`] — the caller keeps every evaluated point (a sweep report row
/// each), not just the winner.
///
/// A thin point-wise wrapper over [`euler_search_batched`] (one `evaluation` call per point, in the same
/// order) — the two produce identical traces, which is what lets the harness parallelize the batch
/// form without changing any result.
pub fn euler_search<F>(
    axes: &[SearchAxis],
    config: &SearchEulerConfig,
    mut evaluation: F,
) -> SearchEulerTrace
where
    F: FnMut(&[f64]) -> f64,
{
    euler_search_batched(axes, config, |batch| {
        batch.iter().map(|p| evaluation(p.as_slice())).collect()
    })
}

/// [`euler_search`], but handing the caller one whole DEPTH's already-deduped candidate batch at a
/// time instead of one point at a time — the seam a caller uses to evaluate the batch in parallel
/// (the harness's rayon sweep) without changing the search itself.
///
/// CONTRACT: `evaluation_batch` must return exactly one score per input point, in INPUT order (panics
/// otherwise). Because the batch is folded back in that order — dedup already done, incumbent
/// tracking unchanged — the resulting [`SearchEulerTrace`] is identical whether the batch was scored
/// sequentially or concurrently. That is the whole point: determinism does not depend on completion
/// order.
///
/// Batches are: the coarse grid (one batch), then one batch per refinement depth (the incumbent's
/// `3^d` neighbourhood, minus everything already evaluated). Depths remain strictly sequential —
/// each refinement centres on the previous depth's winner, so only WITHIN a batch is there any
/// independence to exploit.
pub fn euler_search_batched<F>(
    axes: &[SearchAxis],
    config: &SearchEulerConfig,
    mut evaluation_batch: F,
) -> SearchEulerTrace
where
    F: FnMut(&[Vec<f64>]) -> Vec<f64>,
{
    let mut evaluated: Vec<(Vec<f64>, f64)> = Vec::new();
    let mut seen: std::collections::HashSet<Vec<u64>> = std::collections::HashSet::new();
    let mut best: Option<usize> = None;

    // Score one already-deduped batch and append its points in INPUT order, tracking the incumbent
    // exactly as the old point-at-a-time loop did.
    let mut run_batch =
        |batch: Vec<Vec<f64>>, evaluated: &mut Vec<(Vec<f64>, f64)>, best: &mut Option<usize>| {
            if batch.is_empty() {
                return;
            }
            let scores = evaluation_batch(batch.as_slice());
            assert_eq!(
                scores.len(),
                batch.len(),
                "euler_search_batched: eval_batch must return one score per point, in input order"
            );
            for (point, score) in batch.into_iter().zip(scores) {
                evaluated.push((point, score));
                let i = evaluated.len() - 1;
                let is_better = match *best {
                    // The first point evaluated is the incumbent whatever it scored — an all-NaN search
                    // still reports a best (see `all_nan_search_still_returns_a_best_and_terminates`).
                    None => true,
                    Some(b) => better(score, evaluated[b].1),
                };
                if is_better {
                    *best = Some(i);
                }
            }
        };

    let coarse = dedup_new(coarse_grid(axes), &mut seen);
    run_batch(coarse, &mut evaluated, &mut best);

    let Some(mut best_index) = best else {
        return SearchEulerTrace { evaluated, best: None, depth_reached: 0 };
    };

    let mut steps: Vec<f64> = axes.iter().map(|a| a.initial_step()).collect();
    let mut depth_reached = 0u32;

    for _ in 0..config.max_depth {
        // Halve every axis's step. An integral axis floors at 1 (nothing lives between two
        // integers), and once it is AT 1 a further halving would round back to the same
        // candidates — which the dedup then drops, so the axis simply stops contributing.
        for (step, axis) in steps.iter_mut().zip(axes) {
            *step /= 2.0;
            if axis.integral && *step < 1.0 {
                *step = if axis.initial_step() >= 1.0 { 1.0 } else { 0.0 };
            }
        }
        if steps.iter().all(|s| *s <= 0.0) {
            break;
        }

        let center = evaluated[best_index].0.clone();

        // Odometer over {-1, 0, +1} per axis — the 3^d neighbourhood of the incumbent.
        let total: usize = 3usize.saturating_pow(axes.len() as u32);
        let mut index = vec![0usize; axes.len()];
        let mut candidates: Vec<Vec<f64>> = Vec::with_capacity(total);
        for _ in 0..total {
            let point: Vec<f64> = axes
                .iter()
                .enumerate()
                .map(|(i, axis)| {
                    let delta = (index[i] as f64 - 1.0) * steps[i];
                    axis.canonicalize(center[i] + delta)
                })
                .collect();
            candidates.push(point);
            for i in (0..axes.len()).rev() {
                index[i] += 1;
                if index[i] < 3 {
                    break;
                }
                index[i] = 0;
            }
        }
        let fresh = dedup_new(candidates, &mut seen);
        let any_new = !fresh.is_empty();
        run_batch(fresh, &mut evaluated, &mut best);

        // SHRINK AND RE-SEARCH ARE DECOUPLED. A halving that fails to beat the incumbent is the
        // SIGNAL TO SHRINK AGAIN, not a reason to stop: shrinking is the only way to reach points
        // NEARER the incumbent than the current step, and those are exactly the points a
        // non-improving neighbourhood has not yet ruled out. (Concretely: on a peak at 0.30 with
        // coarse best 0.25, step 0.125 probes 0.125/0.375 — both worse — while step 0.0625 finds
        // 0.3125, which is better. Stopping at the first non-improving halving would return the
        // coarse grid's own answer, refining nothing.)
        //
        // The ONE genuine stop condition is a depth that produced ZERO unseen candidates: the
        // whole neighbourhood is already evaluated, and since candidates are `canonicalize`d
        // (clamped to the box, rounded on an integral axis) every finer step collapses onto the
        // same points, so no later depth can produce anything new either.
        if !any_new {
            break;
        }
        depth_reached += 1;
        best_index = best.expect("best stays Some once set");
    }

    SearchEulerTrace { evaluated, best, depth_reached }
}

/// The evaluation count a plain cartesian grid would need to reach the resolution an Euler search
/// of `max_depth` halvings reaches on `axes`: each axis's coarse spacing is halved `max_depth`
/// times, so `n_i` values become `2^D * (n_i - 1) + 1`. Saturating (an absurd depth reports
/// `usize::MAX` rather than wrapping) — this is a documentation/reporting helper for the tradeoff,
/// not part of the search.
///
/// PRECONDITION: this counts a UNIFORMLY spaced axis. [`SearchAxis::initial_step`] refines at the
/// axis's SMALLEST existing gap, so on a non-uniform axis (e.g. `[1, 2, 100]`, whose initial step is
/// `1`) the refinement never traverses the wide gaps and the comparison overstates what the search
/// covered. Callers pass `config` with the depth ACTUALLY reached (`SearchEulerTrace::depth_reached`), not
/// `max_depth`, so the count at least describes a resolution the run really attained.
pub fn equivalent_grid_evaluations(axes: &[SearchAxis], config: &SearchEulerConfig) -> usize {
    axes.iter().fold(1usize, |accumulator, a| {
        let n = a.values.len();
        let refined = if n <= 1 {
            n
        } else {
            2usize.saturating_pow(config.max_depth).saturating_mul(n - 1).saturating_add(1)
        };
        accumulator.saturating_mul(refined)
    })
}

pub mod euler;
// The FOURTH `Optimizer`, and the first written AGAINST the seam rather than read out of it. A
// method's knowledge stays at the method's module path (`genetic::SearchGenetic`, its
// `SearchGeneticConfig` included), exactly as `paramscan::SearchGrid`, `euler::SearchEuler` and
// `tpe::SearchTpe` do.
// ⚠ This line read "deliberately wired to no CLI dispatch yet" until that follow-up landed — it is
// `backtest --optimizer genetic --seed N` now, and `genetic`'s own module doc carries what the
// wiring cost and the one rule it had to widen.
pub mod genetic;
// THE sweep driver every route that searches a profile runs: the evaluator, the trial recorder and the
// overfitting statistics, composed once.
pub mod driver;
pub mod objective;
// The SEAM the searchers share: one `Search` trait over the loop and one `SearchEvaluator` over
// evaluating a point, ranking it and bounding the concurrency, with its two evaluators.
pub mod optimize;
// `[paramscan]`: grid expansion, ranking and the bounded pool.
pub mod paramscan;
// WHICH search a run performs — the method, the knob each method owns, the ranking and the
// evaluator the two imply. ONE implementation, called by `backtest_cli`'s argv parser AND by
// `vike_backtesthub::backtesthub_server`'s wire arm, so a `--local` run and an `--addr` run cannot answer
// differently. Stage 7 of
// `docs/superpowers/specs/2026-09-12-backtest-cli-surface-design.md`.
pub mod select;
pub mod tpe;
// What a parameter SEARCH leaves behind — DOCUMENTS; the RECORDER that writes them is `trials`.
pub mod trial_ledger;
pub mod trials;

#[path = "search_tests.rs"]
#[cfg(test)]
mod search_tests;
