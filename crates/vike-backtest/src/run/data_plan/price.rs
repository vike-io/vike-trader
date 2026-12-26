//! **A run's EVENT-PASSES, from its data plan** (the research-cloud units spec's 4.1, decision 0330): [`run_events`] is
//! the ONE count the backtesthub's estimate multiplies by a strategy's CPU per event-pass (`PriceRun`'s answer and a
//! metered submit's check), and what every job records beside the CPU it spent (`vike_runs::RunCost::events`), so a
//! strategy's rate is read off its own runs.
//!
//! A pass over an instrument counts its RAW events in the window (a bar, a trade or a quote: a tick counts as a bar);
//! a search passes once per variant, a walk-forward once per WINDOW over the window's share of the events. The
//! deflated Sharpe and the PBO pass over nothing (they read the search's own rows), and a repeat answered from a saved
//! run passes over nothing ([`RunKind::Saved`]).
//!
//! # Nothing here reads a bar, and the per-bar path never sees it
//!
//! An instrument's events are the rows of its price and detail series over the run's window, from the series facts the
//! plan already carries (`vike_data::SeriesCoverage`, a manifest fold the datahub answers): the rows are taken as spread
//! evenly over the recorded span and the window's share of them is counted, in integers. A plan-time count only.

use vike_backtesthub_client::price::RunPriceInstrument;
use vike_marketdata::interval::bar_open;
use vike_model::run_request::replay::ReplayKind;

use crate::HarnessError;
use crate::run::profile::{ProfileBacktest, ProfileWalkforward, WalkforwardWindowForm};
use crate::run::refusals::RefusalBacktestProfile;
use crate::search::paramscan::expand_paramscan_overrides;
use crate::search::select::{SearchMethod, budget_hint_for};
use crate::walkforward::windows::{WalkforwardStep, resolve_windows_on};
use vike_backtesthub_client::data_plan::{DataPlan, DataPlanSeries, DataPlanSeriesRole};

/// How a run passes over its plan's window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunKind {
    /// One pass over the whole window.
    Backtest,
    /// One pass per variant: a search's points, or a permutation test's histories.
    Sweep { variants: u64 },
    /// Passes over parts of the window, cut on an axis of `axis` steps (the price series' bars, or a tick walk's seed
    /// bars): every [`RunWindow`] is a pass over its share of each instrument's events.
    Walkforward { axis: u64, windows: Vec<RunWindow> },
    /// Answered from a saved run: nothing runs.
    Saved,
}

/// One window of a walk: `steps` of the axis, passed over `times` times (its variants, or the splits that run it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunWindow {
    pub steps: u64,
    pub times: u64,
}

/// **The EVENT-PASSES a run of `kind` makes over `plan`, per instrument** (the module doc's rule): each instrument's
/// events in the window and its passes, its events times the passes over them (a backtest its events, a search that
/// times its variants, a walk each window's share times its passes). Their sum is what a job records
/// (`vike_runs::RunCost::events`) and what the backtesthub's estimate multiplies by a rate.
pub fn run_events(plan: &DataPlan, kind: &RunKind) -> Vec<RunPriceInstrument> {
    let mut per_instrument = instruments(plan);
    for instrument in &mut per_instrument {
        instrument.passes = passes_over(instrument.events, kind);
    }
    per_instrument
}

/// What `kind`'s passes over one instrument's `events` add up to, each pass over its share of them.
fn passes_over(events: u64, kind: &RunKind) -> u64 {
    match kind {
        RunKind::Backtest => events,
        RunKind::Sweep { variants } => variants.saturating_mul(events),
        RunKind::Walkforward { axis, windows } => {
            windows.iter().filter(|w| w.steps > 0).fold(0u64, |sum, w| {
                let share = share_of(events, w.steps, *axis);
                sum.saturating_add(w.times.saturating_mul(share))
            })
        }
        RunKind::Saved => 0,
    }
}

impl RunKind {
    /// The kind of run `profile` is, by its own tables as the backtesthub's verbs read them: `[walkforward]` the walk,
    /// `[permutation]` the test (its histories, each a search of the grid when it trains), a grid the search under
    /// `method`, else one backtest. `plan` is the profile's own: a bar walk cuts its windows on the price series' bars.
    pub fn of_profile(
        profile: &ProfileBacktest,
        plan: &DataPlan,
        method: SearchMethod,
    ) -> Result<RunKind, HarnessError> {
        let grid = || expand_paramscan_overrides(profile).map(|points| points.len() as u64);
        if let Some(walk) = &profile.walkforward {
            return walk_kind(profile, walk, plan, grid);
        }
        if let Some(test) = &profile.permutation {
            let per_history = if test.train { grid()? } else { 1 };
            let histories = (test.permutations as u64).saturating_add(1);
            return Ok(RunKind::Sweep { variants: histories.saturating_mul(per_history) });
        }
        if profile.is_paramscan() {
            // shortcut: euler and genetic choose their budget as they search, so they are priced as the whole grid;
            // price them by their own budget once one is known before the search.
            let variants = match budget_hint_for(method, profile) {
                Some(n) => n,
                None => grid()?,
            };
            return Ok(RunKind::Sweep { variants });
        }
        Ok(RunKind::Backtest)
    }
}

/// A walk's windows, cut as the walk cuts them (`crate::walkforward::windows`): each test half once, and a searched
/// walk's train half once per grid point; a combinatorial walk's `C(N, k)` splits, each running its `k` test groups and
/// (searched) its training groups per point. A walk over an empty axis is counted as one pass: it refuses its slice.
fn walk_kind(
    profile: &ProfileBacktest,
    walk: &ProfileWalkforward,
    plan: &DataPlan,
    grid: impl Fn() -> Result<u64, HarnessError>,
) -> Result<RunKind, HarnessError> {
    let trains = if walk.window_search()?.searches() { grid()? } else { 0 };
    let (len, anchor, step) = if profile.data.kind == ReplayKind::Tick {
        // A tick walk's axis is its seed-bar grid over its bounded range (`crate::walkforward::ticks`'s `preflight`).
        let Some(ms) = profile.run.seed_bar_interval_ms.filter(|ms| *ms > 0) else {
            return Err(RefusalBacktestProfile::WalkforwardTickSeedBarIntervalMissing.into());
        };
        let (Some(start), Some(end)) = (plan.from_ms, plan.to_ms) else {
            return Err(RefusalBacktestProfile::WalkforwardTickRangeOpenEnded.into());
        };
        let anchor = bar_open(start, ms);
        let len = u64::try_from((bar_open(end, ms) - anchor) / ms + 1).unwrap_or(0);
        (len, anchor, WalkforwardStep::SeedMs(ms))
    } else {
        // A bar walk's axis is its one price series' bars in the window, from the first of them.
        let price = plan.series.iter().find(|s| s.role == DataPlanSeriesRole::Price);
        let len = price.map_or(0, |s| window_events(s, plan.from_ms, plan.to_ms));
        let first = price.and_then(DataPlanSeries::recorded_span).map_or(0, |(first, _)| first);
        let anchor = plan.from_ms.map_or(first, |from| from.max(first));
        (len, anchor, WalkforwardStep::Interval(&profile.data.interval))
    };
    if len == 0 {
        return Ok(RunKind::Backtest);
    }
    let windows = if walk.window_form()? == WalkforwardWindowForm::Combinatorial {
        let (groups, tested) =
            (walk.groups.unwrap_or(1) as u64, walk.test_groups.unwrap_or(0) as u64);
        let splits = choose(groups, tested);
        let group = len / groups.max(1);
        // shortcut: a split's training groups are counted as ONE window, where the walk runs each contiguous segment of
        // them on its own; count per segment if an estimate ever misses a combinatorial walk by it.
        vec![
            RunWindow { steps: group, times: splits.saturating_mul(tested) },
            RunWindow {
                steps: len.saturating_sub(group.saturating_mul(tested)),
                times: splits.saturating_mul(trains),
            },
        ]
    } else {
        let cut = usize::try_from(len).unwrap_or(usize::MAX);
        let splits = resolve_windows_on(walk, cut, anchor, step, walk.walk_mode()?)?;
        let steps = |from: usize, to: usize| to.saturating_sub(from) as u64;
        splits
            .iter()
            .flat_map(|w| {
                [
                    RunWindow { steps: steps(w.test_start, w.test_end), times: 1 },
                    RunWindow { steps: steps(w.train_start, w.train_end), times: trains },
                ]
            })
            .collect()
    };
    Ok(RunKind::Walkforward { axis: len, windows })
}

/// One row per instrument the run passes over, in the plan's order, with its events over the window: the rows of its
/// price and detail series. A funding, properties, input or conversion series is read beside the run, not passed over.
fn instruments(plan: &DataPlan) -> Vec<RunPriceInstrument> {
    let mut out: Vec<RunPriceInstrument> = Vec::new();
    for s in &plan.series {
        // shortcut: a GROUPED series' rows are its whole group's, so it adds no events to the one symbol read from it
        // (the estimate's per-job floor covers it); count it once the store answers per-symbol rows inside a group.
        if !matches!(s.role, DataPlanSeriesRole::Price | DataPlanSeriesRole::Detail)
            || s.id.group.is_some()
        {
            continue;
        }
        let events = window_events(s, plan.from_ms, plan.to_ms);
        match out.iter_mut().find(|i| i.venue == s.id.venue && i.symbol == s.id.symbol) {
            Some(i) => i.events = i.events.saturating_add(events),
            None => out.push(RunPriceInstrument {
                venue: s.id.venue,
                symbol: s.id.symbol.clone(),
                events,
                passes: 0,
            }),
        }
    }
    out
}

/// The rows of `s` inside `[from, to]` (inclusive, `None` unbounded), its rows taken as spread evenly over its recorded
/// span: all of them when the window covers the span, none when it misses it.
fn window_events(s: &DataPlanSeries, from: Option<i64>, to: Option<i64>) -> u64 {
    let Some((first, last)) = s.recorded_span() else {
        return 0;
    };
    let lo = from.map_or(first, |from| from.max(first));
    let hi = to.map_or(last, |to| to.min(last));
    if hi < lo {
        return 0;
    }
    if last == first {
        return s.rows();
    }
    let gaps = u128::from(s.rows() - 1);
    let inside = (i128::from(hi) - i128::from(lo)) as u128;
    let span = (i128::from(last) - i128::from(first)) as u128;
    u64::try_from(gaps * inside / span + 1).unwrap_or(u64::MAX)
}

/// `events`' share of `steps` of an `axis`, rounded up (all of them on an empty axis).
fn share_of(events: u64, steps: u64, axis: u64) -> u64 {
    if axis == 0 {
        return events;
    }
    let share = (u128::from(events) * u128::from(steps)).div_ceil(u128::from(axis));
    u64::try_from(share).unwrap_or(u64::MAX)
}

/// `C(n, k)`, saturating: the splits of a combinatorial walk (0 when `k > n`).
fn choose(n: u64, k: u64) -> u64 {
    if k > n {
        return 0;
    }
    let k = k.min(n - k);
    let mut c: u128 = 1;
    for i in 0..k {
        // C(n, i + 1) from C(n, i): exact in integers.
        c = c.saturating_mul(u128::from(n - i)) / u128::from(i + 1);
    }
    u64::try_from(c).unwrap_or(u64::MAX)
}

#[cfg(test)]
#[path = "price_tests.rs"]
mod price_tests;
