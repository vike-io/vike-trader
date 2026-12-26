//! **A run's ESTIMATE, in CPU units** (decision 0330; the research-cloud units spec's section 4): what
//! `Request::PriceRun` answers, what every job's submit records (its event-passes, for the history below), and what a
//! METERED submit is checked by (`super::jobs`: an estimate past the tariff's cap, or past what the user has left beside
//! its running jobs, is refused, nothing queued). ONE function, [`estimate`], answers all three.
//!
//! - **The passes**: a profile run's event-passes from its data plan (`super::verbs::run_plan_of`, series facts, no bar
//!   read; `vike_backtest::run::data_plan::run_events`): each instrument's events in the window times the passes over
//!   them.
//! - **The rate, from the strategy's own history**: the newest [`HISTORY_RUNS`] saved runs of the same strategy file in
//!   the user's OWN runs root (`StudyDirs::runs_root`, through `vike_runs::scan_runs_indexed`; never the library's
//!   shared runs, so nothing of another user's or of closed data shows) that recorded a cost with event-passes
//!   (`vike_runs::RunCost`): `Σ cpu_ms × 10⁶ / Σ events` ns per event-pass. A study: the mean units of the newest
//!   [`HISTORY_RUNS`] runs of the same study that recorded a cost.
//! - **Else the reference rate** (measured on the research cloud's box, 2026-12-15): a `.rs` strategy over bars
//!   [`RUST_BAR_NS`], a `.rhai` one [`RHAI_BAR_NS`] (a portfolio takes the slowest of its mounts'), any tick replay
//!   [`TICK_NS`]; a study with no run of it [`STUDY_UNITS`] whole.
//! - **The formula**: `max(1, ceil((JOB_START_NS + rate × passes) / 10⁹))`, plus [`BUILD_UNITS`] for each `.rs` text not
//!   built yet (`crate::strategy_sandbox::unbuilt_texts`). A data plan answered in place of the run runs nothing: 0.
//!
//! A repeat answered from a saved run is charged 0 whatever its estimate: only the run's dispatch knows that.

use std::sync::Arc;

use vike_backtesthub_client::price::{PriceBasis, ReferenceCase, RunPrice};
use vike_backtesthub_client::proto::{Request, Response};
use vike_backtesthub_client::refusals::RefusalBacktesthub;
use vike_data::HistoryStore;
use vike_runs::{RunCost, ScannedRun};

use super::StudyDirs;

/// How many of the newest saved runs a rate is read from.
pub(crate) const HISTORY_RUNS: usize = 5;

/// A `.rs` strategy over bars, ns per event-pass (MEDIUM over 1m bars: 127 ms / 43,201 bars).
pub(crate) const RUST_BAR_NS: u64 = 3_000;

/// A `.rhai` strategy over bars, ns per event-pass (`sma_cross` over 1m bars: 390 ms / 43,201 bars).
pub(crate) const RHAI_BAR_NS: u64 = 10_000;

/// Any tick replay, ns per event-pass (the engine's floor: 1.47 s / 4.25 M priced events).
pub(crate) const TICK_NS: u64 = 400;

/// Every job's start (its child's start and load), ns.
pub(crate) const JOB_START_NS: u64 = 50_000_000;

/// The units a build of a `.rs` text not built yet adds (a compile measured 1.6 to 4.2 CPU-s).
pub(crate) const BUILD_UNITS: u64 = 3;

/// A study with no run of it yet (an LSTM study over a year of hourly bars), units.
pub(crate) const STUDY_UNITS: u64 = 10;

/// `cpu_ms` as units: rounded up once, at least 1 (`super::jobs::Job::units_now`'s rule for a job that started a
/// process).
fn units_of(cpu_ms: u64) -> u64 {
    cpu_ms.div_ceil(1000).max(1)
}

/// **`Request::PriceRun`'s answer**: [`estimate`], or the refusal saying why there is none.
pub(super) fn answer(
    run: &Request,
    study: &StudyDirs,
    store: &Arc<dyn HistoryStore + Send + Sync>,
) -> Response {
    match estimate(run, study, store) {
        Ok(price) => Response::RunPrice(price),
        Err(refusal) => Response::Refused(refusal.into()),
    }
}

/// **What `run` is estimated to spend, in CPU units, before it runs** (the module doc's rule), over `study`, its
/// user's directories, and `store` behind its connection's rule (a closed read is refused as its run would be).
/// `run` may be summarized or asked fresh.
///
/// # Errors
/// `backtest.price.not_a_run` for a request that is no profile run or study, `backtest.price.unknown` for one whose
/// plan cannot be made (its run is refused the same way).
pub(crate) fn estimate(
    run: &Request,
    study: &StudyDirs,
    store: &Arc<dyn HistoryStore + Send + Sync>,
) -> Result<RunPrice, RefusalBacktesthub> {
    match run {
        Request::Summarized(inner) | Request::Fresh(inner) => return estimate(inner, study, store),
        Request::RunStudy(wire) => return Ok(study_history(&wire.study, &newest_runs(study))),
        _ => {}
    }
    let Some((plan, kind, ticks)) = super::verbs::run_plan_of(run, &study.strategies, store)?
    else {
        let basis = PriceBasis::NothingRuns;
        return Ok(RunPrice {
            units: 0,
            basis,
            passes: 0,
            build_units: 0,
            per_instrument: Vec::new(),
        });
    };
    let per_instrument = vike_backtest::run::data_plan::run_events(&plan, &kind);
    let passes = per_instrument.iter().fold(0u64, |sum, i| sum.saturating_add(i.passes));
    let mounts = crate::strategy_sandbox::mount_files(run, &study.strategies);
    let history = match &mounts[..] {
        // A portfolio's mounts share one cost, so only a run of ONE file has a rate of its own.
        [(file, _)] => strategy_history(file, &newest_runs(study)),
        _ => None,
    };
    let (rate_ns, basis) = history.unwrap_or_else(|| {
        let case = if ticks {
            ReferenceCase::Ticks
        } else if mounts.iter().any(|(_, rhai)| *rhai) {
            ReferenceCase::RhaiBars
        } else {
            ReferenceCase::RustBars
        };
        (reference_ns(case), PriceBasis::Reference { case })
    });
    let build_units =
        crate::strategy_sandbox::unbuilt_texts(run, &study.strategies).saturating_mul(BUILD_UNITS);
    let units = units_at(rate_ns, passes).saturating_add(build_units);
    Ok(RunPrice { units, basis, passes, build_units, per_instrument })
}

/// The reference rate of `case`, ns per event-pass (a study's is whole: none).
fn reference_ns(case: ReferenceCase) -> u64 {
    match case {
        ReferenceCase::RustBars => RUST_BAR_NS,
        ReferenceCase::RhaiBars => RHAI_BAR_NS,
        ReferenceCase::Ticks => TICK_NS,
        ReferenceCase::Study => 0,
    }
}

/// `passes` at `rate_ns` with the job's start: `max(1, ceil((JOB_START_NS + rate × passes) / 10⁹))`.
fn units_at(rate_ns: u64, passes: u64) -> u64 {
    let ns = u128::from(JOB_START_NS) + u128::from(rate_ns) * u128::from(passes);
    u64::try_from(ns.div_ceil(1_000_000_000)).unwrap_or(u64::MAX).max(1)
}

/// The user's saved runs, NEWEST first (the index's directory order, a minted id's prefix being its second).
fn newest_runs(study: &StudyDirs) -> Vec<Arc<ScannedRun>> {
    let scan = vike_runs::scan_runs_indexed(&study.runs_root);
    scan.runs.iter().rev().cloned().collect()
}

/// The rate of `file` from the newest [`HISTORY_RUNS`] of `runs` that ran it and recorded a cost with event-passes:
/// `Σ cpu_ms × 10⁶ / Σ events` ns, and its basis; `None` when none did.
fn strategy_history(file: &str, runs: &[Arc<ScannedRun>]) -> Option<(u64, PriceBasis)> {
    let costs: Vec<RunCost> = runs
        .iter()
        .filter(|run| run.manifest.strategy_file() == Some(file))
        .filter_map(|run| run.manifest.cost.filter(|cost| cost.events > 0))
        .take(HISTORY_RUNS)
        .collect();
    let (cpu_ms, events) = costs.iter().fold((0u128, 0u128), |(cpu, events), cost| {
        (cpu + u128::from(cost.cpu_ms), events + u128::from(cost.events))
    });
    if events == 0 {
        return None;
    }
    let rate_ns = u64::try_from(cpu_ms * 1_000_000 / events).unwrap_or(u64::MAX);
    let runs = u32::try_from(costs.len()).unwrap_or(u32::MAX);
    Some((rate_ns, PriceBasis::History { runs }))
}

/// A study's estimate: the mean units of the newest [`HISTORY_RUNS`] of `runs` (newest first) of the study `name` that
/// recorded a cost, rounded up; [`STUDY_UNITS`] when none did.
fn study_history(name: &str, runs: &[Arc<ScannedRun>]) -> RunPrice {
    let units: Vec<u64> = runs
        .iter()
        .filter(|run| {
            run.manifest.kind == vike_studio_core::STUDY_RUN_KIND
                && run.manifest.detail.get("study").and_then(|s| s.as_str()) == Some(name)
        })
        .filter_map(|run| run.manifest.cost.map(|cost| units_of(cost.cpu_ms)))
        .take(HISTORY_RUNS)
        .collect();
    let (units, basis) = match u64::try_from(units.len()).unwrap_or(u64::MAX) {
        0 => (STUDY_UNITS, PriceBasis::Reference { case: ReferenceCase::Study }),
        n => {
            let runs = u32::try_from(n).unwrap_or(u32::MAX);
            (units.iter().sum::<u64>().div_ceil(n), PriceBasis::History { runs })
        }
    };
    RunPrice { units, basis, passes: 0, build_units: 0, per_instrument: Vec::new() }
}

#[cfg(test)]
#[path = "estimate_tests.rs"]
mod estimate_tests;
