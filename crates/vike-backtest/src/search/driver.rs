//! THE parameter sweep driver: one profile's search, every trial recorded and the winner judged for overfitting.
//!
//! Every route that searches a profile runs [`sweep`]: the backtesthub's `RunParamscanProfile` (the route MCP, the
//! Studio, `vike-trader` and the web page reach), the Studio's grid over a slice, and `vike-backend backtesthub`'s own
//! search (`--local`). So the evaluator a `(method, rank)` pair implies, its observers, the trial recorder and the
//! deflated Sharpe and PBO are one composition, and two routes cannot record or judge one grid differently.
//!
//! What a plan sets and what the driver always does:
//!
//! - **Every trial passes the recorder** (`crate::search::trials::TrialRecorder`): with a ledger directory it
//!   appends one `crate::search::trial_ledger::TrialRecord` per evaluation to `trial_ledger::TRIALS_FILE`, and with
//!   a warm cache (`--resume`) it answers a trial it has seen instead of running it. Without either it hands the
//!   evaluator each batch verbatim, so its answer is byte-identical to an unrecorded search's, and its tally still
//!   counts what the search spent.
//! - **The overfitting statistics are stamped here and only here** (`ParamscanReport::overfit`, through
//!   `crate::search::optimize::overfit_stats` over the RANKED rows), whenever the plan armed the bucketed returns.
//!   [`SweepPlan::new`] arms them, so a server sweep answers its deflated Sharpe and PBO; the local search arms them
//!   under `--keep-trials returns` only, as that flag has always meant.
//!
//! ⚠ **The backtesthub hands no ledger directory yet.** Its saved run is minted AFTER the search
//! (`vike_backtesthub`'s `ParamscanSave`), and a `.rs` file's search runs in a jailed child that writes no file,
//! so no route of the daemon has a directory before the search starts. A run that becomes a job with an id owns its
//! run directory from submission, and that directory is what it hands [`SweepPlan::ledger`]: progress, a partial
//! result after a restart and the trial count a quota charges then read the same file a local search writes today.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use vike_analytics::TradingRecord;
use vike_analytics::metric_catalog::{MetricHome, spec_for};
use vike_data::HistoryStore;
use vike_model::run_request::progress::ProgressMode;

use crate::HarnessError;
use crate::run::profile::ProfileBacktest;
use crate::run::refusals::RefusalBacktestProfile;
use crate::search::optimize::{
    DEFAULT_CSCV_SPLITS, SearchCandidate, SearchReport, SearchTradeFloor, optimize, overfit_stats,
};
use crate::search::paramscan::{OverfitReturnBuckets, ParamscanExecution};
use crate::search::select::{self, RankChoice, SearchMethod};
use crate::search::trials::{TrialRecorder, TrialRecorderTally, TrialWarm};
use vike_analytics::paramscan::ParamscanReport;

/// What one sweep is asked to do beyond its profile: the method, the ranking, how points run, the observers, the
/// return capture behind the overfitting statistics, the stop flag, and the trial ledger.
pub struct SweepPlan<'a> {
    /// The search method (`select::resolve`'s answer).
    pub method: SearchMethod,
    /// The ranking (`select::resolve_rank`'s answer).
    pub rank: RankChoice,
    /// How points run: the caller resolves it (`crate::search::paramscan::paramscan_execution`), this crate reads
    /// no variable.
    pub exec: ParamscanExecution,
    /// The trade-count floor (`--min-trades`); [`SearchTradeFloor::DISARMED`] ranks every point.
    pub floor: SearchTradeFloor,
    /// The progress stream on this process's stderr (`--progress`); [`ProgressMode::Off`] builds none.
    pub progress: ProgressMode,
    /// The bucketed returns each trial retains for the overfitting statistics;
    /// [`OverfitReturnBuckets::DISARMED`] retains nothing and leaves `ParamscanReport::overfit` `None`.
    pub buckets: OverfitReturnBuckets,
    /// The stop flag (a closed client's), read once before each point.
    pub cancel: Option<&'a AtomicBool>,
    /// The directory the trial ledger is appended into; `None` writes no ledger.
    pub ledger: Option<PathBuf>,
    /// Earlier trials' scores by candidate (`--resume`'s warm cache); empty runs every trial.
    pub warm: HashMap<SearchCandidate, TrialWarm>,
    /// Keep every point's whole result ([`Swept::results`]): the Studio answers with each one's curve and trades.
    pub keep_results: bool,
}

impl SweepPlan<'_> {
    /// A server's sweep: `method` ranked by `rank`, points run as `exec`, no floor, no progress on this process's
    /// stderr (nobody watches a daemon's), the overfitting statistics armed at
    /// [`OverfitReturnBuckets::DEFAULT`], no stop flag, no ledger, nothing kept.
    pub fn new(method: SearchMethod, rank: RankChoice, exec: ParamscanExecution) -> Self {
        SweepPlan {
            method,
            rank,
            exec,
            floor: SearchTradeFloor::DISARMED,
            progress: ProgressMode::Off,
            buckets: OverfitReturnBuckets::DEFAULT,
            cancel: None,
            ledger: None,
            warm: HashMap::new(),
            keep_results: false,
        }
    }
}

/// A finished sweep.
pub struct Swept {
    /// The ranked report, its `overfit` stamped when the plan armed the capture and the matrix was measurable.
    pub report: ParamscanReport,
    /// The method's own one-line cost summary (`crate::search::optimize::SearchReport::summary`).
    pub summary: Option<String>,
    /// What the search spent, as the recorder counted it: evaluated, reused, failed, ledger writes that failed.
    pub tally: TrialRecorderTally,
    /// The first ledger write that failed, in words; one, however many did.
    pub ledger_error: Option<String>,
    /// Every point's whole result by candidate, when [`SweepPlan::keep_results`] asked; empty otherwise.
    pub results: HashMap<SearchCandidate, TradingRecord>,
}

/// Run `profile`'s `[paramscan]` search over `store` as `plan` says: see this module's doc.
///
/// ⚠ A search a set [`SweepPlan::cancel`] flag stopped still answers `Ok` with failed rows for the points it
/// skipped: the caller that set the flag discards it (`crate::search::optimize::SearchEvaluatorStore::with_cancel`).
pub fn sweep(
    profile: &ProfileBacktest,
    store: Arc<dyn HistoryStore + Send + Sync>,
    plan: SweepPlan<'_>,
) -> Result<Swept, HarnessError> {
    // A point ranked by its closed-trade block needs that block: refused here, before any point runs.
    if let RankChoice::Metric(rank) = plan.rank
        && spec_for(rank.metric()).home == MetricHome::ClosedTrades
        && !profile.report.closed_trades_statistics
    {
        return Err(RefusalBacktestProfile::ReportClosedTradesNeededByRankBy.into());
    }
    // ⚠ Declared before the evaluator, which borrows it for its whole life.
    let (objective, label) = select::objective_for(plan.rank);
    let evaluation =
        select::evaluator_for(plan.method, plan.rank, profile, store, &objective, label, plan.exec)
            .with_return_buckets(plan.buckets);
    let evaluation =
        select::arm_observers(evaluation, plan.method, profile, plan.floor, plan.progress);
    let evaluation = match plan.cancel {
        Some(flag) => evaluation.with_cancel(flag),
        None => evaluation,
    };
    let evaluation = if plan.keep_results { evaluation.with_results() } else { evaluation };
    let recorder = TrialRecorder::new(&evaluation, plan.ledger, plan.warm);
    let method = select::optimizer_for(plan.method);
    // the `[run] events` refusal of this door is `optimize`'s first line (`EventsDoor::Sweep`), before any point runs
    let SearchReport { mut report, summary } = optimize(method.as_ref(), profile, &recorder)?;
    // shortcut: the capture holds every trial's columns until here, 4 KB each, even past `OVERFIT_TRIALS_MAX`,
    // where the statistic then declines; arm it from the method's budget if a fifty-thousand-point grid is common.
    report.overfit =
        overfit_stats(&report.rows, &evaluation.captured_returns(), DEFAULT_CSCV_SPLITS);
    // A point carries no closed-trade block to keep a list of: its whole report is that point run again
    // (`vike_analytics::results::TradingResults::from_record_search_point`, decision 0078's amendment of 2026-12-29).
    Ok(Swept {
        report,
        summary,
        tally: recorder.tally(),
        ledger_error: recorder.first_write_error(),
        results: evaluation.take_results(),
    })
}

#[path = "driver_tests.rs"]
#[cfg(test)]
mod driver_tests;
