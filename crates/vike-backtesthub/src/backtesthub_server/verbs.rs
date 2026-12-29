//! The profile-shaped verbs: run, search or walk a wire profile, or answer its data plan instead.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

#[cfg(doc)]
use vike_analytics::results::TradingResults;
use vike_backtesthub_client::data_plan::DataPlan;
use vike_backtesthub_client::job::RunPhasesWire;
use vike_backtesthub_client::proto::Request;
use vike_backtesthub_client::proto::Response;
use vike_backtesthub_client::proto::SearchSelectionWire;
use vike_backtesthub_client::refusals::{
    RefusalBacktesthub, RefusalBacktesthubRequest, RefusalBacktesthubRun,
};
use vike_data::HistoryStore;
use vike_model::Clock;
use vike_utility::errors::CarriedRefusal;

use super::REMOTE_STORE_LABEL;
use super::saved_run::StudioRun;
use crate::run_summary::WholeRecords;
use crate::studio_run::StrategyFiles;
use vike_analytics::TradingRecord;
use vike_analytics::paramscan::ParamscanReport;
use vike_analytics::walkforward::WalkforwardResults;
use vike_backtest::HarnessError;
use vike_backtest::run::data_plan;
use vike_backtest::run::equity_log::EquityLog;
use vike_backtest::run::profile::ProfileBacktest;
use vike_backtest::search::driver::{SweepPlan, sweep};
use vike_backtest::search::select;
use vike_backtesthub_client::report::ReportKindWire;

/// Which run verb a profile was sent to, for [`wrong_kind`]: a single backtest (`RunBacktest`) or a parameter search
/// (`RunParamscanProfile`). `RunWalkforwardProfile` refuses a profile with no `[walkforward]` in its own words.
#[derive(Debug, Clone, Copy)]
enum AskedKind {
    Single,
    Search,
}

/// A harness failure as the refusal it carries: a typed profile refusal or a data rule's refusal of a read
/// (`vike_model::RefusalDataRule`) keeps its own id, other words have none. The text is its `Display`, the words every
/// site here answered with.
fn harness(e: &HarnessError) -> CarriedRefusal {
    let id = match e {
        HarnessError::Validation(refusal) => Some(refusal.shown_id().to_string()),
        HarnessError::DataRefused { refusal, .. } => Some(refusal.shown_id().to_string()),
        HarnessError::Io(_) | HarnessError::Parse(_) | HarnessError::Data(_) => None,
    };
    CarriedRefusal::new(id, e.to_string())
}

/// A request refused before anything runs, answered as its frame (`backtest.request.*`).
fn request_refused(refusal: RefusalBacktesthubRequest) -> Response {
    Response::Refused(refusal.into())
}

/// A run the harness refused or failed, answered as its frame (`backtest.run.failed`, or a typed profile refusal's
/// own id).
fn failed(e: &HarnessError) -> Response {
    Response::Refused(RefusalBacktesthubRun::Failed { refusal: harness(e) }.into())
}

/// **Why `profile` is not the kind of run its verb runs**, naming the verb that runs it, or `None` (the research-cloud
/// plan's u16, with its row 5.4: no client runs the wrong kind silently). The profile's own tables pick its kind, as
/// `vike-trader backtest`'s `route_of` reads them: `[permutation]` the test (a `RunBacktest`), `[walkforward]` the walk,
/// a non-empty grid the search, else one backtest. A verb sent another kind refuses it here, where it used to run
/// what it could and drop the rest: a walk sent to `RunBacktest` came back as ONE full-range backtest with nothing
/// saying the walk was ignored. A permutation test reaches `RunBacktest`'s own branch before this is asked.
fn wrong_kind(profile: &ProfileBacktest, asked: AskedKind) -> Option<RefusalBacktesthubRequest> {
    match asked {
        _ if profile.walkforward.is_some() => Some(RefusalBacktesthubRequest::WalkSentElsewhere),
        AskedKind::Single if profile.is_paramscan() => {
            Some(RefusalBacktesthubRequest::GridSentToSingle)
        }
        AskedKind::Search if profile.permutation.is_some() => {
            Some(RefusalBacktesthubRequest::PermutationSentToSearch)
        }
        AskedKind::Search if !profile.is_paramscan() => Some(RefusalBacktesthubRequest::NoGrid),
        AskedKind::Single | AskedKind::Search => None,
    }
}

/// Parse and validate a profile that arrived OVER THE WIRE: `ProfileBacktest::from_toml_str`, the
/// same guard the file path applies, then the one refusal only this door owes.
///
/// ⚠ **A wire profile may not make this daemon open a file.** It has no profile directory
/// (`ProfileBacktest::base_dir` is `None`), so `[exchange.resolution] path` would name anything on this
/// box, from an MCP session scoped `read-only` too (its roster serves the `run_*` tools):
/// `/dev/zero` reads until the daemon is out of memory, and the `{path}: {error}` answer says whether
/// a file exists. So the key is refused here, before the first read and in one sentence whatever
/// the file. Inline `[exchange.resolution.winners]` crosses as it
/// always did, and a local run keeps its sidecar file: the engine's own one-shot run
/// (`ProfileBacktest::from_path`, which does not come through here), and `vike-trader backtest run
/// --local`, which does (`crate::backtest_cli`'s `--request-stdin`) with `files.local_profile_dir`
/// set, a relative path resolved beside the profile. Nothing a served daemon builds sets it.
///
/// `data.file` (a CSV a run reads without importing it, decision 0268) is refused on the same terms:
/// the file read is for a profile run where the file lives, and a client's data reaches this daemon
/// through an import into a lane (`data.source`), which crosses as a word.
///
/// Those are the ONLY keys of the released `profile.json` a run opens as a file. Of the other string
/// keys, `data.venue`/`symbols`/`series` are store names
/// (history reads go through the datahub, decision 0084), and the rest are words and times.
/// `strategy.params` is read by strategies that open nothing, and `strategy.file` names a file of this
/// daemon's own `strategies/` folder only, read as the strategy's text (a Rhai script runs with
/// `import` refused: `crates/vike-rhai/src/engine/host.rs`'s `set_module_resolver` note). A param its
/// header declares `type = "model"` names a RUN of this daemon's own runs root, never a path: one run-id
/// directory and its fixed `model.txt` (`crate::strategy_sandbox::model_texts_of`).
/// A new key that names a file is refused here too.
fn wire_profile(
    profile_toml: &str,
    files: &StrategyFiles,
    store: &Arc<dyn HistoryStore + Send + Sync>,
) -> Result<ProfileBacktest, RefusalBacktesthubRequest> {
    let refused =
        |e: HarnessError| RefusalBacktesthubRequest::ProfileRefused { refusal: harness(&e) };
    let mut profile = ProfileBacktest::from_toml_str_in(profile_toml, &files.roots)
        .map_err(|e| RefusalBacktesthubRequest::ProfileUnreadable { refusal: harness(&e) })?;
    // Its strategy FILES (`[strategy]`'s, or every mount's), read under this daemon's own `strategies/`
    // folder and nowhere else: the path is refused absolute or climbing out, and a link is not followed
    // (`ProfileStrategy::read_file`).
    files.prepare_profile(&mut profile).map_err(refused)?;
    // The operator's own run on their own machine (`StrategyFiles::local_profile_dir`, set by
    // `--request-stdin` alone) opens the files its profile names, a relative one beside the profile.
    let served = files.local_profile_dir.is_none();
    if served && profile.exchange.resolution.as_ref().is_some_and(|r| r.path.is_some()) {
        return Err(RefusalBacktesthubRequest::ResolutionFile);
    }
    if served && profile.data.file.is_some() {
        return Err(RefusalBacktesthubRequest::DataFile);
    }
    if let Some(dir) = &files.local_profile_dir {
        profile.base_dir = Some(dir.clone());
    }
    // The KEPT instrument rows the run reads its per-symbol facts from, asked of the datahub once here (a
    // sandboxed child's piped store answers the lists its parent was given: `crate::strategy_sandbox`); the
    // profile's symbols are read against them (decision 0290), and one no list names is refused.
    profile.read_kept_rows(store.as_ref()).map_err(refused)?;
    Ok(profile)
}

/// **The `data.explain` door on the REMOTE route**: `Some(response)` when the profile asked for a
/// PLAN instead of a run, `None` when it did not.
///
/// # Why it needs no wire verb of its own, and what that buys
///
/// `data.explain` is a PROFILE key, and only the profile text crosses the wire — so the plan is
/// reachable on this route with no [`Request`] variant, no protocol version bump and no client
/// change. [`Response::Report`] carries the plan as its own kind (`ReportKindWire::DataPlan`), whose document is the
/// plan's JSON, and `crates/vike-trader/src/cmd/backtest/execute.rs`'s `Route::Single` arm already pretty-prints whatever
/// JSON came back, so an operator typing `vike-trader backtest run --explain-data` against a remote daemon
/// gets the plan on stdout and exit 0. The alternative — a dedicated verb — would have put the
/// answer behind a protocol bump and a client that has to know the shape, for a document the client
/// never interprets.
///
/// That is also why the document carries its own rendered SENTENCES (see
/// `vike_backtesthub_client::data_plan::DataPlan::to_json`): this side has the plan and the far side has no renderer
/// for it.
///
/// # ⚠ It is the FIRST thing all three profile arms do, and nothing computes
///
/// Called immediately after `from_toml_str` in each of them, so a planning request never builds an
/// evaluator and never touches the engine. It BUILDS the strategy once, only to ask which series it
/// reads by name (`vike_backtest::run::data_plan::declared_inputs`, decision 0271), and runs nothing of it.
/// The profile has still been VALIDATED by then, deliberately: a plan for a profile that could not
/// run is a plan for nothing, and a strategy that cannot be built is answered as the run would answer
/// it.
fn explain_instead_of_running(
    profile: &ProfileBacktest,
    store: &Arc<dyn HistoryStore + Send + Sync>,
) -> Option<Response> {
    if !profile.data.explain {
        return None;
    }
    // The series the strategy reads by name (decision 0271): the strategy is BUILT to say which.
    let inputs = match data_plan::declared_inputs(profile) {
        Ok(i) => i,
        Err(e) => return Some(failed(&e)),
    };
    let plan =
        match data_plan::plan_data(profile, &inputs, store.as_ref(), REMOTE_STORE_LABEL, None) {
            Ok(p) => p,
            Err(e) => return Some(failed(&e)),
        };
    match data_plan::explain_document(profile, &plan) {
        Ok(doc) => Some(Response::Report(ReportKindWire::DataPlan(Box::new(doc)).into_report())),
        Err(e) => Some(failed(&e)),
    }
}

/// `Some(answer)` when the run's stop flag is set (its job was cancelled, `super::jobs`): the refusal a verb answers
/// instead of its report, `backtest.job.cancelled` (`vike_backtesthub_client::refusals::RefusalBacktesthub::Cancelled`).
/// Read AFTER the work and BEFORE its result, whichever way the work went: an `Err` from a run whose points or windows
/// were cancelled is the cancellation's doing, not the profile's — and a report over half-skipped work would rank, or
/// stitch, whatever happened to finish.
///
/// `None` (no flag, or not set) leaves the verb's answer exactly what it was.
fn cancelled_answer(client_gone: Option<&AtomicBool>, stopped: &str) -> Option<Response> {
    vike_backtest::run::is_cancelled(client_gone).then(|| {
        let refusal = RefusalBacktesthub::Cancelled { stopped: stopped.to_string() };
        Response::Refused(refusal.into())
    })
}

/// Parse the wire profile TOML, run it over `store`, and return its [`TradingResults`], typed
/// (`ReportKindWire::Backtest`).
///
/// `ProfileBacktest::from_toml_str` parses AND validates (bad range, empty slice, cross-venue snap,
/// …) in one step — the exact guard the file path applies — so a malformed profile becomes a clean
/// refusal frame ([`Response::Refused`]) before the engine is touched. A run failure (missing strategy, data
/// error, resolution build error) or a report-serialize failure likewise becomes its frame, so the
/// caller always learns the outcome.
///
/// `client_gone` (the run's stop flag: its job's cancel, `super::jobs`) reaches
/// `run::run_backtest_cancellable`, which reads it at the run's stage boundaries — per
/// series load and before the engine — and a set flag answers [`cancelled_answer`]'s sentence. A run
/// already inside the engine finishes first; its doc says why.
///
/// # A profile that declares `[permutation]` is a PERMUTATION TEST
///
/// The table is the run's program (`vike_backtest::permutation::run_permutation_profile`),
/// answered by [`Response::PermutationReport`] rather than a [`Response::Report`]; its permutation
/// TRAINING searches the profile's grid, so that branch comes before the grid refusal below.
///
/// # ⚠ A profile that declares a `[paramscan]` grid is REFUSED here
///
/// The symmetric twin of [`run_paramscan_profile`]'s "profile has no [paramscan] table" refusal.
/// This verb runs ONE point, so a grid profile sent to it used to come back as a single backtest
/// over `[strategy.params]` with nothing in the answer saying the grid was ignored. The local
/// engine (`crates/vike-backtesthub/src/backtest_cli.rs`'s `run`) branches on the same
/// `ProfileBacktest::is_paramscan` and searches; `vike-trader backtest` routes such a profile to
/// [`Request::RunParamscanProfile`] before it gets here. The refusal is what keeps every OTHER
/// client of this verb (the MCP `run_backtest` tool) from receiving one point as if it were the
/// answer. Like its twin it comes AFTER the `data.explain` door: a plan is still a plan. A `[walkforward]` table is
/// refused on the same terms ([`wrong_kind`], the research-cloud plan's u16).
pub(super) fn run_backtest(
    profile_toml: &str,
    files: &StrategyFiles,
    store: &Arc<dyn HistoryStore + Send + Sync>,
    client_gone: Option<&AtomicBool>,
) -> Response {
    let (profile, result, _, phases) =
        match run_backtest_result(profile_toml, files, store, client_gone) {
            Ok(ran) => ran,
            Err(answer) => return *answer,
        };
    // The forecasts the strategy published (book W35) ride the answer beside the report, so this daemon's
    // saved run keeps them (`super::saved_run`); a run that published none answers the bytes it always did.
    // Its closed trades ride LAST, for the saved run's `trades.json` only: the dispatch takes them off before any
    // client reads the answer (`super::saved_run::take_trade_ledger`).
    let answer = report_timed(phases, || super::saved_run::single_answer(&profile, &result));
    Response::Report(answer)
}

/// `report`'s work, its time the run's `report_ms`, and the run's `phases` with it recorded for its job, never into the
/// answer (`super::jobs::record_phases`): what both single-run verbs, [`run_backtest`] and [`run_backtest_whole`], do
/// with a run's phases.
fn report_timed<R>(phases: RunPhasesWire, report: impl FnOnce() -> R) -> R {
    let report_from = vike_model::ClockLive.now_ms();
    let answer = report();
    let report_ms = u64::try_from(vike_model::ClockLive.now_ms() - report_from).unwrap_or(0);
    super::jobs::record_phases(RunPhasesWire { report_ms, ..phases });
    answer
}

/// **A summarized `RunBacktest`'s run** (decision 0078's amendment of 2026-11-18, `Request::Summarized` around it):
/// [`run_backtest`]'s run, answered as its WHOLE rendered result (`crate::studio_run::whole_answer`), which `crate::run_summary` summarizes and holds, and the run it leaves for the
/// saver: the profile as text and the very [`Response::Report`] [`run_backtest`] would have answered, so the saved
/// run is the one the plain verb saves, with a bar run's event log, which it keeps in place of its whole curve
/// (decision 0078's amendment of 2026-11-19). Beside them, the run's full record and its report, computed once for
/// that saved report and the summary (`crate::run_summary::WholeRecords`, the amendment of 2026-11-19 on what a summary
/// reads). A data plan, a permutation test and every refusal answer as [`run_backtest`] does and leave nothing.
pub(super) fn run_backtest_whole(
    profile_toml: &str,
    files: &StrategyFiles,
    store: &Arc<dyn HistoryStore + Send + Sync>,
    client_gone: Option<&AtomicBool>,
) -> (Response, Option<StudioRun>, WholeRecords) {
    let (profile, result, equity_log, phases) =
        match run_backtest_result(profile_toml, files, store, client_gone) {
            Ok(ran) => ran,
            Err(answer) => return (*answer, None, WholeRecords::default()),
        };
    // The report once, for the saved run's answer and the summary (`crate::run_summary::WholeRecords`), timed as the
    // plain verb's is.
    let (report, answer, whole) = report_timed(phases, || {
        let report = super::saved_run::shared_report(&profile, &result);
        let answer = super::saved_run::single_answer_of(&profile, &result, report.clone());
        (report, answer, crate::studio_run::whole_answer(&profile, &result))
    });
    let studio_run = StudioRun {
        equity_log,
        ..StudioRun::of(profile_toml.to_string(), Response::Report(answer))
    };
    let whole = Response::RunResult(Box::new(whole));
    (whole, Some(studio_run), WholeRecords { records: vec![result], report: Some(report) })
}

/// [`run_backtest`]'s profile, the result it ran to, a bar run's event log and how long its load and its engine took
/// by this daemon's clock (`vike_backtest::run::run_backtest_logged`), or the answer it gives instead of running one: a
/// refusal, a data plan, a permutation test's report, a cancellation or the run's own error.
fn run_backtest_result(
    profile_toml: &str,
    files: &StrategyFiles,
    store: &Arc<dyn HistoryStore + Send + Sync>,
    client_gone: Option<&AtomicBool>,
) -> Result<(ProfileBacktest, TradingRecord, Option<EquityLog>, RunPhasesWire), Box<Response>> {
    let profile = wire_profile(profile_toml, files, store)
        .map_err(|refusal| Box::new(request_refused(refusal)))?;
    if let Some(plan) = explain_instead_of_running(&profile, store) {
        return Err(Box::new(plan));
    }
    // A `[permutation]` table makes the run a PERMUTATION TEST, and the profile is what picks it, as
    // `[walkforward]`'s `search` picks the searched walk. Before the grid refusal: permutation
    // TRAINING searches the grid (load refused a grid nothing would search).
    if profile.permutation.is_some() {
        let outcome = vike_backtest::permutation::run_permutation_profile(
            &profile,
            Arc::clone(store),
            client_gone,
        );
        if let Some(cancelled) = cancelled_answer(client_gone, "the test stopped at its next run") {
            return Err(Box::new(cancelled));
        }
        return Err(Box::new(match outcome {
            Ok(report) => Response::PermutationReport(
                ReportKindWire::Permutation(Box::new(report)).into_report(),
            ),
            Err(e) => failed(&e),
        }));
    }
    // A grid or a walk: not one backtest (`wrong_kind`).
    if let Some(refusal) = wrong_kind(&profile, AskedKind::Single) {
        return Err(Box::new(request_refused(refusal)));
    }
    let outcome = vike_backtest::run::run_backtest_logged(
        &profile,
        Arc::clone(store),
        client_gone,
        &vike_model::ClockLive,
    );
    if let Some(cancelled) = cancelled_answer(client_gone, "the run stopped at its next stage") {
        return Err(Box::new(cancelled));
    }
    let (result, equity_log, phases) = outcome.map_err(|e| Box::new(failed(&e)))?;
    Ok((profile, result, equity_log, phases))
}

/// Parse the wire profile TOML, run its `[paramscan]` grid over `store` with the SELECTED search
/// method, and return the RANKED [`vike_analytics::paramscan::ParamscanReport`], typed (`ReportKindWire::Paramscan`).
///
/// One authority for the profile, exactly like [`run_backtest`]: `ProfileBacktest::from_toml_str`
/// parses AND validates — the same guard the file path applies — so a remote search and a local
/// `backtest --profile … --rank-by …` are the same computation over the same run sections (commission
/// schedule included).
///
/// The run is `vike_backtest::search::driver::sweep` (the one sweep driver) over the evaluator
/// `select::evaluator_for` chose, with the deflated Sharpe and PBO armed. ⚠ For grid + a classic metric
/// that resolves to `SearchEvaluatorStore::classic` + `SearchGrid` — **the rows
/// `search::paramscan::run_paramscan_execution` ranks**, plus the `overfit` block, which is what
/// `crates/vike-backtesthub/tests/backtesthub_profile_roundtrip.rs`'s
/// `profile_sweep_is_byte_identical_local_and_remote` compares. Routing everything through the uniform
/// objective path instead would add a `score` key to every row and change `rank_by`'s STRING for
/// three of the four metrics; `select::uses_classic_evaluator` carries that argument.
///
/// THE SELECTOR IS SHARED with the engine binary's argv parser (`search::select`), so the
/// ownership rule, the three value parsers and every refusal sentence exist ONCE: a remote
/// `--optimizer grid --trials 8` is refused with the sentence a `--local` one is refused with.
/// RANKING HAPPENS HERE, over the real `TradingResults`s — so no client re-implements
/// sharpe/return/max_dd — and an unrecognized `rank_by` is a clean refusal frame naming the
/// valid set, never a silent fallback.
///
/// # The contrast with [`run_walkforward_profile`] one function down
///
/// A search's METHOD has no profile home and can never get one: `ProfileBacktest` is
/// `deny_unknown_fields`, so a top-level `optimizer = "tpe"` is a hard parse error, and the
/// parameter-grid table's every key is an AXIS — `[paramscan].method = "tpe"` declares an axis
/// named `method`. There is exactly one place it can live, and that is
/// [`Request::RunParamscanProfile`]'s `search` field.
///
/// Walk-forward's shape is different, and its own doc argues it where it lives: that verb carries
/// only `profile_toml` so there cannot be a second place to say "optimize". What a walked-forward
/// SEARCH should name, and where, is ruling R7's question (walk-forward is a MODIFIER over a run,
/// not a third run kind) for the stage that owns that routing. **Stage 7 widens ONE verb and states
/// that boundary rather than pretending the other verb's shape is settled.**
///
/// # `client_gone`: the search stops when its job is cancelled
///
/// `Some(flag)` arms `SearchEvaluatorStore::with_cancel` with the run's stop flag (its job's cancel, `super::jobs`;
/// `Request::CancelJob` sets it, a closed connection does not). Once set, the
/// remaining points are skipped and the answer is the refusal naming the cancellation —
/// never a report, because a report over half-skipped rows would rank the points that happened to
/// finish. A search the flag never touched answers exactly as it did before the flag existed.
pub(super) fn run_paramscan_profile(
    profile_toml: &str,
    files: &StrategyFiles,
    rank_by: Option<&str>,
    search: Option<&SearchSelectionWire>,
    store: &Arc<dyn HistoryStore + Send + Sync>,
    client_gone: Option<&AtomicBool>,
) -> Response {
    let report = match paramscan_report(profile_toml, files, rank_by, search, store, client_gone) {
        Ok(report) => report,
        Err(answer) => return *answer,
    };
    Response::ParamscanReport(ReportKindWire::Paramscan(Box::new(report)).into_report())
}

/// [`run_paramscan_profile`]'s RANKED report, typed, or the answer it gives instead of searching: a refusal, a data
/// plan, a cancellation or the search's own error. A summarized search (`crate::run_summary`'s
/// `summarize_paramscan`) reads it here, so no whole report of it is ever answered.
pub(crate) fn paramscan_report(
    profile_toml: &str,
    files: &StrategyFiles,
    rank_by: Option<&str>,
    search: Option<&SearchSelectionWire>,
    store: &Arc<dyn HistoryStore + Send + Sync>,
    client_gone: Option<&AtomicBool>,
) -> Result<ParamscanReport, Box<Response>> {
    let refused = |answer: Response| Err(Box::new(answer));
    // ⚠ ONE selector, shared with the engine binary's argv parser — `search::select`. The
    // ownership rule (`--trials` is tpe-or-genetic, `--euler-depth` euler, `--seed` both stochastic
    // methods), the value parsers and their refusal texts are that module's, so a remote
    // `--optimizer grid --trials 8` reads exactly like a `--local` one. Duplicating the table here
    // is the two-rosters defect stage 7 exists to kill.
    let rank = match select::resolve_rank(rank_by) {
        Ok(r) => r,
        Err(why) => return refused(request_refused(RefusalBacktesthubRequest::Search { why })),
    };
    let empty = SearchSelectionWire::default();
    let w = search.unwrap_or(&empty);
    let method = match select::resolve(&select::SearchSelection {
        optimizer: w.optimizer.as_deref(),
        euler_depth: w.euler_depth.as_deref(),
        trials: w.trials.as_deref(),
        seed: w.seed.as_deref(),
    }) {
        Ok(m) => m,
        Err(why) => return refused(request_refused(RefusalBacktesthubRequest::Search { why })),
    };
    let profile = match wire_profile(profile_toml, files, store) {
        Ok(p) => p,
        Err(refusal) => return refused(request_refused(refusal)),
    };
    // ⚠ BEFORE the grid check, deliberately: a search's data SLICE is the same for every trial, so
    // a coverage problem here is a problem with the whole search — and the plan is exactly what an
    // operator wants before spending a grid on it. The plan's own notes say the `[paramscan]` table
    // is present.
    if let Some(plan) = explain_instead_of_running(&profile, store) {
        return refused(plan);
    }
    // No grid, or a walk or a permutation test: not a search (`wrong_kind`).
    if let Some(refusal) = wrong_kind(&profile, AskedKind::Search) {
        return refused(request_refused(refusal));
    }
    // THE sweep driver every route runs: its plan arms the deflated Sharpe and PBO (`ParamscanReport::overfit`), and
    // no ledger, which no route of this daemon has a directory for before the search (`driver`'s module doc).
    let exec = vike_backtest::search::paramscan::paramscan_execution();
    let plan = SweepPlan { cancel: client_gone, ..SweepPlan::new(method, rank, exec) };
    let outcome = sweep(&profile, Arc::clone(store), plan);
    // ⚠ Read AFTER the search and BEFORE its result — `cancelled_answer`'s doc says why.
    if let Some(cancelled) = cancelled_answer(client_gone, "the search stopped scheduling points") {
        return refused(cancelled);
    }
    outcome.map(|swept| swept.report).map_err(|e| Box::new(failed(&e)))
}

/// Parse the wire profile TOML and walk it forward over its `[walkforward]` out-of-sample windows,
/// returning the stitched `WalkforwardResults`, typed (`ReportKindWire::Walkforward`). Same one-parser contract as
/// [`run_backtest`]; every failure (missing `[walkforward]`, tick/multi-symbol profile, empty
/// slice) is a clean refusal frame ([`Response::Refused`]).
///
/// # The verb now serves TWO walk-forward protocols, and the PROFILE picks — not the wire
///
/// `walkforward::runner::run_walkforward` walks FIXED parameters (were these settings stable out of sample?);
/// `walkforward::runner::run_walkforward_optimized` lets each window search its own TRAINING half
/// and carry only that window's winner onto its validation half (does the procedure of fit-then-
/// trade survive out of sample?). Those are different questions with the same report type, so
/// which one ran is a fact an operator must be able to establish — and the only thing that says it
/// is `[walkforward].search`, resolved here through the profile's own
/// `run::profile::ProfileWalkforward::window_search`.
///
/// **There is deliberately no wire field for it**, and [`Request::RunWalkforwardProfile`] carries
/// only `profile_toml` precisely so there cannot be one: a second place to say "optimize" is a
/// second place for the two to disagree, and the disagreement would be invisible in the answer
/// (both protocols return a `WalkforwardResults`, and the fixed walk's steps simply carry no
/// `chosen_params`). The `[walkforward]` table is the authority for `mode` and `rank_by` for the
/// same reason; this arm reads neither, because the driver it hands off to reads both.
///
/// A THIRD protocol is the combinatorial walk (`groups`/`test_groups`, the table's form (d)): its
/// answer is its paths, so it is [`Response::CombinatorialWalkforwardReport`], picked by the same
/// table and by nothing on the wire.
///
/// ⚠ The control is routed to `run_walkforward`'s OWN body (`run_walkforward_cancellable`, which
/// `run_walkforward` is with no flag) rather than to the optimizing driver's `WalkforwardWindowSearch::None`
/// arm. That is a choice of ROUTE, not of answer:
/// `crates/vike-backtest/src/walkforward/runner_tests.rs`'s
/// `the_control_reproduces_the_fixed_parameter_walk_exactly` pins the two bit-identical. It is
/// routed this way so the byte-identity gate over THIS verb —
/// `crates/vike-backtesthub/tests/backtesthub_profile_roundtrip.rs`'s
/// `profile_walkforward_is_byte_identical_local_and_remote`, which compares this answer against an
/// in-process `walkforward::runner::run_walkforward` — keeps comparing the same call, rather than resting on a
/// bit-identity that another crate proves.
///
/// ⚠ Declared gap: that gate covers the CONTROL only. Nothing in this crate's tests yet ships a
/// `search = "sweep"` profile over the wire, so the SEARCHED route is proven at the harness level
/// and by inspection here, not end-to-end through a socket. It is named rather than implied because
/// a green run of the existing suite says nothing about it.
///
/// # `client_gone`, on both routes
///
/// The stop flag reaches whichever driver the profile picked —
/// `walkforward::runner::run_walkforward_cancellable` reads it once per window,
/// `walkforward::runner::run_walkforward_optimized_cancellable` once per training-half point and
/// once per window — and a set flag answers [`cancelled_answer`]'s sentence instead of a stitched
/// report. With the flag clear, or `None`, both are the uncancellable drivers exactly, which is what
/// keeps the byte-identity gate above comparing the same computation.
pub(super) fn run_walkforward_profile(
    profile_toml: &str,
    files: &StrategyFiles,
    store: &Arc<dyn HistoryStore + Send + Sync>,
    client_gone: Option<&AtomicBool>,
) -> Response {
    let report = match walkforward_results(profile_toml, files, store, client_gone) {
        Ok((_, report)) => report,
        Err(answer) => return *answer,
    };
    Response::WalkforwardReport(ReportKindWire::Walkforward(Box::new(report)).into_report())
}

/// **A summarized `RunWalkforwardProfile`'s walk** (`Request::Summarized` around it): the walk
/// [`run_walkforward_profile`] runs, answered as its WHOLE typed result (`crate::studio_run::walkforward_answer`: its
/// cost stamp, and every sample's time, which the JSON report drops), which `crate::run_summary` summarizes into the
/// `WalkforwardSummary` the Studio's walk pane draws, and the run it leaves for the
/// saver: the profile as text and the very [`Response::WalkforwardReport`] the plain verb answers, so the saved run is
/// the plain verb's. A combinatorial walk, a data plan and every refusal answer as [`run_walkforward_profile`] does,
/// and leave nothing.
pub(super) fn run_walkforward_profile_whole(
    profile_toml: &str,
    files: &StrategyFiles,
    store: &Arc<dyn HistoryStore + Send + Sync>,
    client_gone: Option<&AtomicBool>,
) -> (Response, Option<StudioRun>, WholeRecords) {
    let (profile, report) = match walkforward_results(profile_toml, files, store, client_gone) {
        Ok(ran) => ran,
        Err(answer) => return (*answer, None, WholeRecords::default()),
    };
    let whole = crate::studio_run::walkforward_answer(&profile, &report);
    let answer =
        Response::WalkforwardReport(ReportKindWire::Walkforward(Box::new(report)).into_report());
    let studio_run = StudioRun::of(profile_toml.to_string(), answer);
    (Response::WalkforwardResult(Box::new(whole)), Some(studio_run), WholeRecords::default())
}

/// [`run_walkforward_profile`]'s profile and the stitched results its walk ran to, typed, or the answer it gives
/// instead of one walk: a refusal, a data plan, a combinatorial walk's report, a cancellation or the walk's own error.
fn walkforward_results(
    profile_toml: &str,
    files: &StrategyFiles,
    store: &Arc<dyn HistoryStore + Send + Sync>,
    client_gone: Option<&AtomicBool>,
) -> Result<(ProfileBacktest, WalkforwardResults), Box<Response>> {
    let refused = |answer: Response| Err(Box::new(answer));
    let profile = match wire_profile(profile_toml, files, store) {
        Ok(p) => p,
        Err(refusal) => return refused(request_refused(refusal)),
    };
    // ⚠ The plan here describes the WHOLE range every window is cut from, not one window — a
    // shortfall at either end lands in the first or last window rather than spreading across all of
    // them, and the plan's notes say so. Nothing slices the plan per window, because the answer an
    // operator needs before a walk is whether the tape reaches both ends of it.
    if let Some(plan) = explain_instead_of_running(&profile, store) {
        return refused(plan);
    }
    // The COMBINATORIAL form (`groups`/`test_groups`) answers paths, not one stitched walk, so it
    // has an answer of its own; the profile picks it, as it picks the search below.
    if combinatorial(&profile) {
        let outcome =
            vike_backtest::walkforward::combinatorial::run_walkforward_combinatorial_profile(
                &profile,
                Arc::clone(store),
                client_gone,
            );
        if let Some(cancelled) = cancelled_answer(client_gone, "the walk stopped at its next split")
        {
            return refused(cancelled);
        }
        return refused(match outcome {
            Ok(mut report) => {
                report.paths.iter_mut().for_each(|path| walk_trade_lists_as_kept(&profile, path));
                Response::CombinatorialWalkforwardReport(
                    ReportKindWire::CombinatorialWalkforward(Box::new(report)).into_report(),
                )
            }
            Err(e) => failed(&e),
        });
    }
    // Which protocol this profile asked for. An ABSENT `[walkforward]` table is NOT answered here:
    // it falls through as the control and `run_walkforward`'s own pre-flight raises it, so the
    // "profile has no [walkforward] table" message keeps one spelling in the workspace.
    let search = match profile.walkforward.as_ref() {
        Some(config) => match config.window_search() {
            Ok(s) => s,
            // Unreachable through `from_toml_str` — `ProfileBacktest::validate` resolved this same
            // string at load — but spelled as a clean error rather than an `expect`, because this
            // runs on a connection thread where a panic costs the peer its answer.
            Err(e) => return refused(failed(&e)),
        },
        None => vike_backtest::walkforward::runner::WalkforwardWindowSearch::None,
    };
    // Exhaustive, no `_` arm, for the reason [`required_scope`] gives about verbs: a new search
    // mode must be routed by whoever adds it, not inherited from whichever side a wildcard picked.
    let walk = match search {
        vike_backtest::walkforward::runner::WalkforwardWindowSearch::None => {
            vike_backtest::walkforward::runner::run_walkforward_cancellable(
                &profile,
                Arc::clone(store),
                client_gone,
            )
        }
        vike_backtest::walkforward::runner::WalkforwardWindowSearch::Sweep => {
            vike_backtest::walkforward::runner::run_walkforward_optimized_cancellable(
                &profile,
                Arc::clone(store),
                client_gone,
            )
        }
    };
    if let Some(cancelled) = cancelled_answer(client_gone, "the walk stopped at its next window") {
        return refused(cancelled);
    }
    walk.map(|mut report| {
        walk_trade_lists_as_kept(&profile, &mut report);
        (profile, report)
    })
    .map_err(|e| Box::new(failed(&e)))
}

/// `walk`'s every closed-trade LIST, each step's and the stitched whole's, as `profile` keeps it
/// (`vike_backtest::run::report::trade_list_as_kept`, decision 0078's amendment of 2026-12-28): none unless the profile
/// writes `[report] closed_trades_list = true`, every statistic over every trade.
fn walk_trade_lists_as_kept(profile: &ProfileBacktest, walk: &mut WalkforwardResults) {
    use vike_backtest::run::report::trade_list_as_kept;
    walk.steps.iter_mut().for_each(|step| trade_list_as_kept(profile, &mut step.results));
    trade_list_as_kept(profile, &mut walk.overall);
}

/// Whether `profile`'s walk is the COMBINATORIAL form (`groups`/`test_groups`), which `RunWalkforwardProfile` answers
/// with its paths ([`walkforward_results`]) and a saved run records as its own protocol. A form that does not resolve
/// is not: it falls through to the walk, whose own pre-flight names the mistake.
pub(super) fn combinatorial(profile: &ProfileBacktest) -> bool {
    profile.walkforward.as_ref().is_some_and(|config| {
        config.window_form().ok()
            == Some(vike_backtest::run::profile::WalkforwardWindowForm::Combinatorial)
    })
}

/// **What the runs list shows of a profile verb's run while it works** (`vike_runs::RunOpening`, written at its job's
/// submit by `super::jobs`' `open_run`): its kind as its saved run records it (`super::saved_run`'s protocol: a
/// `[permutation]` table makes a `RunBacktest` a permutation test, a combinatorial `[walkforward]` the combinatorial
/// walk), its strategy file as its report names it (`ProfileBacktest::strategy_identity`) and its profile's slice
/// (`crate::backtest_cli::persist::run_listing`), never a number. A profile that does not parse names its verb's kind
/// alone; a request that is no profile verb, nothing.
pub(super) fn opening(request: &Request) -> Option<vike_runs::RunOpening> {
    use vike_runs::RunKind;
    let (text, kind) = match request {
        Request::Summarized(inner) | Request::Fresh(inner) => return opening(inner),
        Request::RunBacktest(text) => (text, RunKind::Backtest),
        Request::RunParamscanProfile { profile_toml, .. } => (profile_toml, RunKind::Paramscan),
        Request::RunWalkforwardProfile { profile_toml } => (profile_toml, RunKind::Walkforward),
        _ => return None,
    };
    let Ok(profile) = ProfileBacktest::from_toml_str(text) else {
        return Some(vike_runs::RunOpening { kind, ..vike_runs::RunOpening::default() });
    };
    let kind = match kind {
        RunKind::Backtest if profile.permutation.is_some() => RunKind::Permutation,
        RunKind::Walkforward if combinatorial(&profile) => RunKind::CombinatorialWalkforward,
        kind => kind,
    };
    let file = profile.strategy_identity().0;
    let vike_runs::RunListing { series, interval_ms, from_ms, to_ms, .. } =
        crate::backtest_cli::persist::run_listing(&profile);
    let strategy_file = (!file.is_empty()).then_some(file);
    Some(vike_runs::RunOpening { kind, strategy_file, series, interval_ms, from_ms, to_ms })
}

/// **The data plan `run` reads, how it passes over it, and whether it replays ticks**, before it runs: its profile
/// read as its verb reads it ([`wire_profile`]: no strategy is built), refused as its verb refuses another kind of run
/// ([`wrong_kind`]), its data plan asked of the datahub (series facts, no bar read). What a run's estimate counts its
/// event-passes from (`super::estimate`, `vike_backtest::run::data_plan::run_events`): `PriceRun`'s answer and a
/// job's at its submit. `None` for a data plan answered in place of the run, which runs nothing. `run` may be
/// summarized or asked fresh.
pub(crate) fn run_plan_of(
    run: &Request,
    files: &StrategyFiles,
    store: &Arc<dyn HistoryStore + Send + Sync>,
) -> Result<Option<(DataPlan, data_plan::RunKind, bool)>, RefusalBacktesthub> {
    let unknown = |why: String| RefusalBacktesthub::PriceUnknown { why };
    let (profile_toml, search) = match run {
        Request::Summarized(inner) | Request::Fresh(inner) => {
            return run_plan_of(inner, files, store);
        }
        Request::RunBacktest(text) | Request::RunWalkforwardProfile { profile_toml: text } => {
            (text, None)
        }
        Request::RunParamscanProfile { profile_toml, search, .. } => {
            (profile_toml, search.as_ref())
        }
        other => {
            let verb = vike_backtesthub_client::proto::request_kind(other);
            return Err(RefusalBacktesthub::PriceNotARun { verb });
        }
    };
    let empty = SearchSelectionWire::default();
    let w = search.unwrap_or(&empty);
    let method = select::resolve(&select::SearchSelection {
        optimizer: w.optimizer.as_deref(),
        euler_depth: w.euler_depth.as_deref(),
        trials: w.trials.as_deref(),
        seed: w.seed.as_deref(),
    })
    .map_err(unknown)?;
    let profile =
        wire_profile(profile_toml, files, store).map_err(|refusal| unknown(refusal.to_string()))?;
    // A data plan answered in place of the run runs nothing.
    if profile.data.explain {
        return Ok(None);
    }
    let wrong = match run {
        // A permutation test is `RunBacktest`'s own program, asked before its kind (`run_backtest_result`).
        Request::RunBacktest(_) if profile.permutation.is_none() => {
            wrong_kind(&profile, AskedKind::Single).map(|refusal| refusal.to_string())
        }
        Request::RunParamscanProfile { .. } => {
            wrong_kind(&profile, AskedKind::Search).map(|refusal| refusal.to_string())
        }
        Request::RunWalkforwardProfile { .. } if profile.walkforward.is_none() => {
            let missing =
                vike_backtest::run::refusals::RefusalBacktestProfile::WalkforwardTableMissing;
            Some(HarnessError::from(missing).to_string())
        }
        _ => None,
    };
    if let Some(why) = wrong {
        return Err(unknown(why));
    }
    // Its inputs are read beside the run, never passed over, so the strategy is not built to name them.
    let plan = data_plan::plan_data(&profile, &[], store.as_ref(), REMOTE_STORE_LABEL, None)
        .map_err(|e| unknown(e.to_string()))?;
    let kind = data_plan::RunKind::of_profile(&profile, &plan, method)
        .map_err(|e| unknown(e.to_string()))?;
    let ticks = profile.data.kind == vike_model::run_request::replay::ReplayKind::Tick;
    Ok(Some((plan, kind, ticks)))
}

#[cfg(test)]
#[path = "verbs_tests.rs"]
mod verbs_tests;
