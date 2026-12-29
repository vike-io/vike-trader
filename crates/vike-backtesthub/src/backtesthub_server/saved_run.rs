//! The run a backtest leaves on this daemon's disk (the owner's word of 2026-11-16, book W35: EVERY backtest is a
//! run). A profile verb's answer is saved under the daemon's runs root, as a study's run is (`RunStudy`), through
//! `vike_runs`' one writer: a SINGLE backtest (`Request::RunBacktest` answered by a [`Response::Report`]), a
//! walk-forward ([`Response::WalkforwardReport`]), a parameter scan ([`Response::ParamscanReport`]: ONE run, its
//! table of every point's overrides and report, best first), a combinatorial walk-forward
//! ([`Response::CombinatorialWalkforwardReport`]) or a permutation test ([`Response::PermutationReport`]). The run
//! is ONE row of the user's runs database and its parts (decision 0078's amendments of 2026-12-15, `vike_runs`' module
//! doc), each fact kept once ([`vike_runs::write_answered_run`]): the profile it ran (`vike_runs::CONFIG_SECTION`), the
//! answer's document as its text ([`answer_of`]: `vike_runs::ANSWER_SECTION`, from which its `report.json` and an
//! identical request's answer are both made), the forecasts its strategy published (`vike_runs::FORECASTS_SECTION`, out
//! of a single backtest's document), its closed trades (`vike_runs::TRADES_SECTION`), a single backtest's equity series
//! (`vike_runs::SERIES_SECTION`: its curve, each slot's and its benchmark's, as the engine's own saved run keeps them,
//! riding its answer as its ledger does, [`take_series`]); what its script wrote as its file
//! `vike_runs::SCRIPT_OUTPUT_FILE` (a Rhai `print`/`debug`, a `.rs` file's stdout and stderr: `vike_rhai::ScriptOutput`,
//! which `super::dispatch::handle_request` runs the request inside, so none of it is a line of this daemon's log); the
//! text of the strategy file it ran (`vike_runs::SOURCE_FILE`, kept once per distinct text, the owner's word of
//! 2026-12-15: [`SavedRunStart::with_strategy_text`]); the manifest with them, in one transaction.
//!
//! ⚠ **The trades ride the answer and NEVER reach a client** (book chapter 22: a forward test reads its backtest's
//! ledger). A single backtest's answer, from either route, carries its `vike_runs::RunTrades`
//! (`vike_backtesthub_client::report::BacktestReportWire::trade_ledger`, [`single_answer`]), because the sandboxed
//! child that ran it can hand this process nothing but the answer (on its pipe the ledger and the report's closed rows
//! cross in columns beside the report, `crate::strategy_sandbox::wire::report_bulk`; a SUMMARIZED run's saved run
//! sends no ledger, and this process makes it from the trades it holds, `crate::strategy_sandbox`'s
//! `hold_from_child`). `super::dispatch::handle_request` takes it off again ([`take_trade_ledger`]) before anything
//! else, saving on or off, so no client is answered it and only the saver reads it. Its equity series rides beside it
//! on the same terms ([`take_series`]), in the report's own frame on a child's pipe, at most
//! [`MAX_ANSWER_SERIES_NUMBERS`] numbers.
//!
//! ⚠ **A SUMMARIZED run is saved as the plain run it wraps** (`Request::Summarized` around `RunBacktest` or
//! `RunWalkforwardProfile`, what a Studio sends): its profile as `config.toml` and the answer the plain verb gives that
//! profile as the documents ([`StudioRun`], [`save_studio`]). Its client is answered the summary; the run leaves the
//! [`StudioRun`] beside it (a `.rs` file's sandboxed child sends it up in its own frame), and only the saver reads it.
//! A Studio's editor buffer runs as a DRAFT file of the strategies folder (`vike_strategy::file::draft`), saved like
//! any file: the run names it, and it runs again from there. A run saved before the Studio's verbs were retired (the
//! research-cloud plan's row 5.4) may name `editor-buffer.rhai`, its buffer's text kept beside it; retention counts
//! it under that name as it always did.
//!
//! ⚠ **A summarized single BAR run keeps its event log, not its whole curve** (decision 0078's amendment of
//! 2026-11-19): the run's [`StudioRun::equity_log`], when its log rebuilds the very curve the run is held with, or the
//! log a `.rs` file's run is held as in its curve's place (its child pinned the bars before it sent no curve:
//! `crate::run_summary::HeldLog`, the amendment of that day on what the hub holds), is
//! written as `vike_runs::EQUITY_LOG_SECTION`, its recipe as the manifest's `detail.equity_log_recipe` and the recipe's
//! day stamps as `vike_runs::DAY_STAMPS_SECTION` beside it ([`day_stamps_apart`]: every scan of the runs root reads
//! every manifest, and only a rebuild reads the stamps), and `crate::run_summary`'s `curve_page` rebuilds the curve on
//! demand ([`saved_recipe`]). A tick run, and a run the log does not cover (a data-file run, a market run, a `60t` run:
//! `vike_backtest::run::equity_log`'s module doc lists them), keeps `vike_runs::EQUITY_CURVE_SECTION`: its curve cannot
//! be rebuilt within a read's bound (the tape alone takes seconds a week).
//!
//! ⚠ **A SUMMARIZED profile search is saved as its rows arrive** (decision 0078's amendment of 2026-11-19): the same
//! `paramscan` run, its report written row by row into `vike_runs::REPORT_SECTION` by [`ParamscanSave`] while the client
//! gets each point's metric table, so the whole report is never one text in this process nor one frame on a child's
//! pipe. ⚠ **A saved search keeps no point's trade LIST** (the owner's word of 2026-12-15,
//! `crate::run_summary::drop_point_trades`): opening a point runs it again; a plain search's saved answer drops them
//! too ([`answer_of`]), so an identical plain search answered from it carries none.
//!
//! ⚠ **A summarized run keeps what its reads page** (decision 0078's amendment of 2026-12-10 on reads): a single run's
//! point documents and every trade (`crate::run_summary::saved_points_of`; only where its profile keeps its trade list,
//! `[report] closed_trades_list`, decision 0078's amendment of 2026-12-28), a search's rows made again from its report
//! (`crate::run_summary::rows_of_saved`), so `Request::ReadTrades`, `ReadPoint` and `ReadParamscanRows` answer from
//! the saved run by its id once the daemon's memory lets the run go. Its id is the job's, the summary's `run`.
//!
//! Every saved run LISTS with its numbers (decision 0331, `vike_runs::RunListing`), set in the transaction that
//! finishes it: its profile's slice, its job's units and the answer's numbers ([`listing_of`], [`figures_of`]; a
//! summarized search's from its first row, the best).
//!
//! Only a data plan (`data.explain`, a [`Response::Report`] too) saves nothing. A study's one backtest is a step of
//! the study's run and asks `super::dispatch::answer_unsaved`; a process whose `StudyDirs::save_backtest_runs` is off
//! (a test server, the sandboxed child) saves nothing.
//!
//! The manifest's `kind` is `backtest` (`vike_runs::BACKTEST_RUN_KIND`, the WHAT axis), and HOW the
//! run was validated is `detail.protocol` plus the saved profile, the rule that constant's doc states.
//! So `vike-trader backtest ls` lists these runs and `vike-trader backtest diff` compares them as it does any
//! other: by their documents.
//!
//! A daemon given `config.saved_runs_per_strategy` then [`prune`]s: per strategy file it keeps that many of the newest
//! saved backtests and removes the rest, never a marked, tagged or named run and never a run of another kind
//! (`vike_runs::RunRetention`). Every saved run names its file under `detail` (a single run, a walk-forward, a scan,
//! a combinatorial walk, a permutation test), so all of them count against that file's number and none grows without
//! bound. Without the row nothing is removed.
//!
//! ⚠ **A run that may answer again keeps its answer and its reads** (decision 0078's amendment of 2026-11-20): a
//! request `super::answer_from_saved` keyed before it ran saves its key under `detail.input_key` and its reads with the
//! answer's form as `vike_runs::KEPT_SECTION`, named under `detail.kept_answer` (`super::answer_from_saved::keep_into`, which also
//! refuses a run whose report names another strategy text than the one keyed). An IDENTICAL request is then answered
//! from it; a run saved without them is never one. Once saved, a kept run of an UNTOUCHED library file is copied into
//! the library's runs for every user (`super::answer_from_saved::share`, decision 0078's amendment of 2026-12-11).
//!
//! Saving never costs the answer (`vike_runs`' rule): a run that cannot be saved is logged and the
//! answer goes back unchanged. ⚠ Nor may it cost a trading node its disk (REVIEW-LIVE-MONEY H1): a serving
//! daemon asks the guard every write a user causes asks first (`super::user_writes`: the free-space floor,
//! `config.optional_writes_min_free_mib`, and the home's budget, `config.user_home_budget_mib`), and refused, the run
//! is answered and NOT saved, logged at `error`. The sandboxed child never saves (it is jailed, and it answers through
//! `super::dispatch::handle_request_here`); this process saves what either route answered.

use std::path::Path;

use serde::Deserialize;
use serde_json::{Value, json};
use vike_analytics::TradingRecord;
use vike_analytics::paramscan::ParamscanRow;
use vike_analytics::results::TradingResults;
use vike_backtest::run::equity_log::{EquityLog, EquityLogRecipe, curve_fnv};
use vike_backtest::run::profile::ProfileBacktest;
use vike_backtesthub_client::proto::{Request, Response};
use vike_backtesthub_client::report::{BacktestReportWire, ReportKindWire, ReportWire};
use vike_data::BarDay;
use vike_model::Clock;
use vike_model::run_request::engine::RunEngine;
use vike_model::time::utc_rfc3339;
use vike_runs::{
    BACKTEST_RUN_KIND, MANIFEST_SCHEMA, RunConfig, RunEquityCurve, RunExtras, RunFigures,
    RunForecasts, RunListing, RunManifest, RunSeries, RunTrades, RunWriter, create_run_dir,
    write_answered_run,
};
use vike_strategy::file::scan::StrategyRoots;

use super::user_writes::RefusalUserWrite;
use crate::backtest_cli::persist::{listed_curve, run_figures, run_listing};
use crate::run_summary::SavedPoints;

/// THE strip: `response` as a client gets it, and the trade ledger a single backtest's answer carried
/// ([`single_answer`]), when it did. Every other answer comes back as it is.
pub(crate) fn take_trade_ledger(mut response: Response) -> (Response, Option<RunTrades>) {
    let ledger = match &mut response {
        Response::Report(report) => match &mut report.kind {
            ReportKindWire::Backtest(single) => single.trade_ledger.take(),
            _ => None,
        },
        _ => None,
    };
    (response, ledger)
}

/// [`take_trade_ledger`]'s twin for the run's equity series ([`single_answer_of`]), taken off at the same two points:
/// `response` as a client gets it, and the series a single backtest's answer carried, when it did.
pub(crate) fn take_series(mut response: Response) -> (Response, Option<RunSeries>) {
    let series = match &mut response {
        Response::Report(report) => match &mut report.kind {
            ReportKindWire::Backtest(single) => single.series.take(),
            _ => None,
        },
        _ => None,
    };
    (response, series)
}

/// **The most numbers a single backtest's answer carries in its series** ([`single_answer_of`]): a million, about 9 MB
/// packed, so the answer stays far under a sandboxed child's frame cap (`vike_hub_protocol::frame::MAX_FRAME_LEN`,
/// 64 MiB) beside its report however many slots the run trades. A run of a few slots keeps
/// `vike_runs::MAX_EQUITY_SAMPLES` points a curve, as the engine's own saved run does; a portfolio of a thousand keeps
/// about a thousand, and its series' `stride` says how thin.
pub(crate) const MAX_ANSWER_SERIES_NUMBERS: usize = 1_000_000;

/// **THE single backtest's answer**: `profile`'s report over the `result` it ran to, stamped as the local door stamps
/// it (`crates/vike-backtesthub/src/backtest_cli.rs`'s single-run arm: a `--local` run and an `--addr` run must not
/// answer differently about what the fills cost), its forecasts, its trade ledger (the engine's own bound; only where the
/// profile keeps its list, `[report] closed_trades_list`) and its
/// equity series (each slot's and the benchmark's curve beside the account's, at most [`MAX_ANSWER_SERIES_NUMBERS`]),
/// those two for the saver alone ([`take_trade_ledger`], [`take_series`]). `RunBacktest` answers it; a summarized one
/// leaves it for the saver ([`StudioRun`]).
pub(crate) fn single_answer(profile: &ProfileBacktest, result: &TradingRecord) -> Box<ReportWire> {
    single_answer_of(profile, result, shared_report(profile, result))
}

/// **The part of [`single_answer`]'s report a summary shares** (decision 0078's amendment of 2026-11-19): `result`'s
/// `TradingResults::from_record` at `profile`'s annualization, unnamed and unstamped, computed ONCE for a summarized
/// single run and handed to both [`single_answer_of`] and the run's summary
/// (`vike_backtesthub_client::summary::summarize_record`), so the summary's numbers are the saved report's own.
/// A run of the vectorized kernel carries its engine LABEL alone (`TradingResults::with_engine_label`), so its
/// summary says what made its numbers (decision 0345, verdict 9); the saved report's whole stamp replaces it.
pub(crate) fn shared_report(profile: &ProfileBacktest, result: &TradingRecord) -> TradingResults {
    // The run ran, so its `run.engine` is a word the key has (absent = events).
    let engine = profile.run.engine.as_deref().and_then(RunEngine::from_word).unwrap_or_default();
    TradingResults::from_record(None, result, vike_backtest::run::report::periods_per_year(profile))
        .with_engine_label(engine)
}

/// [`single_answer`] over `report`, [`shared_report`]'s for `result`: named and stamped here
/// (`vike_backtest::run::report::stamp_run_report`). `from_record` writes its name into the one field and reads it
/// nowhere else, so this is the report `single_answer` always answered.
pub(crate) fn single_answer_of(
    profile: &ProfileBacktest,
    result: &TradingRecord,
    report: TradingResults,
) -> Box<ReportWire> {
    let results = vike_backtest::run::report::stamp_run_report(profile, result, report);
    let forecasts = RunForecasts::bounded(&result.forecasts);
    // The list only where the profile keeps it (`[report] closed_trades_list`, decision 0078's amendment of 2026-12-28).
    let trade_ledger = profile
        .report
        .closed_trades_list
        .then(|| crate::backtest_cli::run_record::run_trades_from(result));
    // One column each: the account's equity, its stamps, every slot's curve and the benchmark's.
    let columns =
        2 + result.per_symbol_curves.len() + usize::from(result.benchmark_curve.is_some());
    let samples = (MAX_ANSWER_SERIES_NUMBERS / columns).clamp(2, vike_runs::MAX_EQUITY_SAMPLES);
    let series = Some(crate::backtest_cli::run_record::run_series_from(result, samples));
    let single = BacktestReportWire { results, forecasts, trade_ledger, series };
    ReportKindWire::Backtest(Box::new(single)).into_report()
}

/// What a summarized run leaves for this daemon's saver beside the summary its client reads (book W35: every backtest
/// is a run): its profile as TEXT and the answer the plain verb gives that profile. A `.rs` file's sandboxed child sends
/// it up in its own frame; no client reads it.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub(crate) struct StudioRun {
    /// The profile the run ran, as its client sent it: the run's `config.toml`.
    pub(crate) profile_toml: String,
    /// What the profile verb answers that profile: `RunBacktest`'s [`Response::Report`] ([`single_answer`], its trade
    /// ledger with it, which a sandboxed child keeps and its parent makes again: this module's doc),
    /// `RunParamscanProfile`'s [`Response::ParamscanReport`], `RunWalkforwardProfile`'s
    /// [`Response::WalkforwardReport`].
    pub(crate) answer: Response,
    /// A single BAR run's event log (`vike_backtest::run::run_backtest_logged`), kept in place of its whole curve
    /// when it is saved with one (this module's doc); `None` for every other run. Its events cross the child pipe as
    /// one `bin` (`crate::strategy_sandbox::wire::log_events`).
    #[serde(default, with = "crate::strategy_sandbox::wire::log_events::option")]
    pub(crate) equity_log: Option<EquityLog>,
}

impl StudioRun {
    /// The saved run of a summarized run whose profile text is `profile_toml` and whose plain-verb answer is `answer`.
    pub(crate) fn of(profile_toml: String, answer: Response) -> Self {
        StudioRun { profile_toml, answer, equity_log: None }
    }
}

/// What a saved run needs from before its answer: the profile text it ran, its start second, and whether a
/// [`Response::Report`] to it is a single backtest's.
pub(super) struct SavedRunStart {
    profile_toml: String,
    started_at: i64,
    /// `RunBacktest` with a profile that asks for a run, not a data plan (`data.explain`).
    single: bool,
    /// What a request that may answer again keeps (`super::answer_from_saved::Kept`), set once it answered.
    pub(super) kept: Option<super::answer_from_saved::Kept>,
    /// What the run's script wrote: `super::dispatch::handle_request` runs the request inside its capture, and the run
    /// keeps it as `vike_runs::SCRIPT_OUTPUT_FILE`, never as lines of this daemon's log.
    pub(super) script_output: vike_rhai::ScriptOutput,
    /// The run directory its JOB opened at submit ([`MintedRun`], `super::jobs`): the run is saved INTO it, under the
    /// job's id, instead of a directory minted at the end. `None`: a run that is no job's mints its own, as before.
    minted: Option<MintedRun>,
    /// A summarized single run's equity curve as its summary thinned it (`super::dispatch::handle_request` sets it): the
    /// curve the runs list shows (decision 0331), which a run held as its event log has too. Empty for every other run.
    pub(super) curve: Vec<f32>,
    /// The text of the strategy file the run reads ([`Self::with_strategy_text`]), kept with the saved run
    /// (`vike_runs::SOURCE_FILE`) when the report names its sha256.
    strategy_text: Option<String>,
}

impl SavedRunStart {
    /// This start saving into `minted`, the directory its job opened at submit: the run's start second is the
    /// directory's, so its id and its manifest's `started_at` name one instant.
    pub(super) fn into_minted(self, minted: MintedRun) -> Self {
        SavedRunStart { started_at: minted.started_at, minted: Some(minted), ..self }
    }

    /// This start holding the text of its profile's `[strategy] file`, read under `roots` where the run finds it (the
    /// user's own folder, then the library) before the run reads it, so the saved run keeps the text that ran (the
    /// owner's word of 2026-12-15 for the web Studio). The writer keeps it only when its sha256 is the one the answer
    /// names (`vike_runs::RunWriter::strategy_text`), so a file saved again under the run keeps none. A portfolio
    /// (`[[mounts]]`: one run, one text), a profile naming no file, a link (no run reads one) and a file that does not
    /// read hold none.
    pub(super) fn with_strategy_text(self, roots: &StrategyRoots) -> Self {
        let strategy_text = read_strategy_text(&self.profile_toml, roots);
        SavedRunStart { strategy_text, ..self }
    }

    /// The directory to save into: the one the job opened, else a fresh one minted now.
    fn run_dir(&mut self, runs_root: &Path) -> Result<vike_runs::RunDir, String> {
        match self.minted.take() {
            Some(minted) => Ok(minted.keep()),
            None => create_run_dir(runs_root, self.started_at, None).map_err(|e| e.to_string()),
        }
    }
}

/// The text of the file `profile_toml`'s `[strategy]` names, read under `roots` ([`SavedRunStart::with_strategy_text`])
fn read_strategy_text(profile_toml: &str, roots: &StrategyRoots) -> Option<String> {
    let profile = toml::from_str::<toml::Table>(profile_toml).ok()?;
    let path = roots.resolve(profile.get("strategy")?.get("file")?.as_str()?).ok()?;
    let link = std::fs::symlink_metadata(&path).ok()?.file_type().is_symlink();
    if link { None } else { std::fs::read_to_string(path).ok() }
}

/// **A run directory a JOB opened at submit** (decision 0078's amendment of 2026-12-10, `vike_runs::open_run`), held
/// until its run is saved into it ([`SavedRunStart::into_minted`]). ⚠ Dropped unsaved (the run answered a refusal, a
/// data plan, an answer from a saved run, a disk below its floor), it REMOVES the directory through the one remover of
/// an unfinished run, so a job that saves nothing leaves nothing behind.
#[derive(Debug)]
pub(crate) struct MintedRun {
    run: vike_runs::RunDir,
    started_at: i64,
    /// The saver took the directory ([`Self::keep`]): dropping this removes nothing.
    kept: bool,
}

impl MintedRun {
    /// `run`, opened at `started_at` (unix seconds) by its job.
    pub(crate) fn new(run: vike_runs::RunDir, started_at: i64) -> Self {
        MintedRun { run, started_at, kept: false }
    }

    /// The job's id: the directory's name.
    pub(crate) fn run_id(&self) -> &str {
        &self.run.run_id
    }

    /// The directory, now the saver's: dropping this no longer removes it.
    fn keep(mut self) -> vike_runs::RunDir {
        self.kept = true;
        self.run.clone()
    }

    /// The directory filled by `write` (handed it and its start second) and kept: its run id. `write`'s error comes
    /// back with the directory removed, as any job that saves nothing leaves nothing (a library answer's copy into the
    /// user's runs, `super::answer_from_saved`'s `own_copy`).
    pub(super) fn fill(
        self,
        write: impl FnOnce(&vike_runs::RunDir, i64) -> Result<(), String>,
    ) -> Result<String, String> {
        write(&self.run, self.started_at)?;
        Ok(self.keep().run_id)
    }
}

impl Drop for MintedRun {
    fn drop(&mut self) {
        if self.kept {
            return;
        }
        let run = &self.run;
        let Some(runs_root) = run.path.parent().map(Path::to_path_buf) else { return };
        match vike_runs::remove_unfinished_run(&runs_root, run) {
            Ok(()) => tracing::debug!(
                "backtesthub: the job {} saved no run; its directory is removed",
                run.run_id
            ),
            Err(why) => tracing::warn!("backtesthub: the job {} saved no run: {why}", run.run_id),
        }
    }
}

/// `Some` for a request whose answer may be saved (a profile on `RunBacktest`, `RunParamscanProfile` or
/// `RunWalkforwardProfile`, summarized or not), read before the run so the manifest says when it STARTED.
pub(super) fn start(request: &Request, clock: &dyn Clock) -> Option<SavedRunStart> {
    let (text, backtest) = saved_profile(request)?;
    let (profile_toml, single) = (text.clone(), backtest && !asks_for_a_plan(text));
    let started_at = clock.now_ms() / 1000;
    let script_output = vike_rhai::ScriptOutput::default();
    Some(SavedRunStart {
        profile_toml,
        started_at,
        single,
        kept: None,
        script_output,
        minted: None,
        curve: Vec::new(),
        strategy_text: None,
    })
}

/// Whether `request`'s answer may be saved ([`start`]'s rule), asked without reading its profile.
pub(super) fn saves(request: &Request) -> bool {
    saved_profile(request).is_some()
}

/// The profile of a request whose answer may be saved, and whether it is a `RunBacktest`'s; `None` for any other.
fn saved_profile(request: &Request) -> Option<(&String, bool)> {
    // A summarized run is saved as the run it wraps (since decision 0078's amendment of 2026-11-18 a `RunBacktest`),
    // from the `StudioRun` it leaves beside its summary.
    let request = match request {
        Request::Summarized(inner) => &**inner,
        request => request,
    };
    match request {
        Request::RunBacktest(text) => Some((text, true)),
        Request::RunParamscanProfile { profile_toml: text, .. }
        | Request::RunWalkforwardProfile { profile_toml: text } => Some((text, false)),
        _ => None,
    }
}

/// Whether a profile asks for its data PLAN (`[data] explain = true`): that answer is a [`Response::Report`] too,
/// and no run.
fn asks_for_a_plan(profile_toml: &str) -> bool {
    toml::from_str::<toml::Value>(profile_toml)
        .ok()
        .and_then(|doc| doc.get("data")?.get("explain")?.as_bool())
        .unwrap_or(false)
}

/// Save `response` under `runs_root` when it is a single backtest's report, a walk-forward's, a scan's or one of the
/// two validation reports, and hand it back unchanged either way. `trade_ledger` is what [`take_trade_ledger`] took off a single
/// backtest's answer: its trades; `series` what [`take_series`] took: its equity series. `no_room` is the user-write guard's refusal over `runs_root`
/// (`super::user_writes`: the free-space floor, REVIEW-LIVE-MONEY H1, or the home's budget): with one, nothing is
/// written and the skip is logged at `error`, because a full disk would stop every trading core on the node.
pub(super) fn save(
    response: Response,
    trade_ledger: Option<RunTrades>,
    series: Option<RunSeries>,
    start: Option<SavedRunStart>,
    runs_root: &Path,
    clock: &dyn Clock,
    no_room: Option<String>,
) -> Response {
    saved_as(&response, trade_ledger, series, None, None, None, start, runs_root, clock, no_room);
    response
}

/// [`save`]'s write, answering the id of the run it saved (`None`: nothing was saved). `equity_curve` is a
/// summarized single run's whole curve, written into the run as `vike_runs::EQUITY_CURVE_SECTION`, and `equity_log` the
/// log [`save_studio`] keeps in its place (this module's doc): at most one of the two is handed. `points` is what a
/// summarized run's reads page (`crate::run_summary::saved_points_of`): its every trade stands for the run's ledger.
fn saved_as(
    response: &Response,
    trade_ledger: Option<RunTrades>,
    series: Option<RunSeries>,
    equity_curve: Option<&RunEquityCurve>,
    equity_log: Option<&EquityLog>,
    points: Option<&SavedPoints>,
    start: Option<SavedRunStart>,
    runs_root: &Path,
    clock: &dyn Clock,
    no_room: Option<String>,
) -> Option<String> {
    let mut start = start?;
    let (protocol, report) = match response {
        Response::CombinatorialWalkforwardReport(report) => ("combinatorial_walkforward", report),
        Response::PermutationReport(report) => ("permutation", report),
        Response::WalkforwardReport(report) => ("walkforward", report),
        Response::ParamscanReport(report) => ("paramscan", report),
        Response::Report(report) if start.single => ("single", report),
        _ => return None,
    };
    if let Some(why) = no_room {
        tracing::error!("backtesthub: the {protocol} run was answered and NOT saved: {why}");
        return None;
    }
    // The answer as its document's text, what `report.json` is made from, a single backtest's forecasts apart.
    let (answer, forecasts) = match answer_of(report) {
        Ok(answer) => answer,
        Err(why) => {
            tracing::warn!("backtesthub: the {protocol} run was answered and NOT saved: {why}");
            return None;
        }
    };
    let single = protocol == "single";
    // A summarized run's point keeps every trade its reads page, and its bounded prefix is the run's ledger; a whole
    // run keeps the ledger its answer carried. Either only where the profile keeps its trade list.
    let points = points.filter(|_| single);
    let trades =
        points.map_or(trade_ledger.as_ref(), |points| points.trades.as_ref()).filter(|_| single);
    let (curve, log) = (equity_curve.filter(|_| single), equity_log.filter(|_| single));
    let finished_at = clock.now_ms() / 1000;
    let documents = SavedDocuments {
        forecasts: forecasts.as_ref(),
        trades,
        series: series.as_ref().filter(|_| single),
        equity_curve: curve,
        equity_log: log,
        points: points.map(|points| points.points.as_slice()),
        figures: figures_of(report, std::mem::take(&mut start.curve)),
    };
    match save_run(protocol, &answer, documents, &mut start, runs_root, finished_at) {
        Ok(run_id) => {
            tracing::info!("backtesthub: saved the {protocol} run {run_id}");
            Some(run_id)
        }
        Err(why) => {
            tracing::warn!("backtesthub: the {protocol} run was answered and NOT saved: {why}");
            None
        }
    }
}

/// [`save`] for a summarized run: `run` is saved as the profile run it is, its profile as its config and the profile
/// verb's answer for that profile as the documents (a single run's answer, forecasts and trades, and the whole
/// `equity_curve` a summarized single run is held with, or its event log in the curve's place, this module's doc; a
/// walk's answer), on [`save`]'s own terms (`start`, the floor's `no_room`). `held_log` is the log a summarized single
/// run is held as INSTEAD of its curve (`crate::run_summary::held_log`: a `.rs` file's child pinned it and sent no
/// curve), and `points` what a summarized run's reads page (`crate::run_summary::saved_points_of`), so they answer from
/// this run once the held copy is gone.
/// Answers the saved run's id, which `super::dispatch::handle_request` writes into the summary
/// ([`with_saved_run`]). The client's answer is otherwise not this function's: it goes back as the run gave it.
pub(super) fn save_studio(
    run: StudioRun,
    equity_curve: Option<&RunEquityCurve>,
    held_log: Option<&EquityLog>,
    points: Option<&SavedPoints>,
    start: Option<SavedRunStart>,
    runs_root: &Path,
    clock: &dyn Clock,
    no_room: Option<String>,
) -> Option<String> {
    let start = start?;
    let (document, trade_ledger) = take_trade_ledger(run.answer);
    let (document, series) = take_series(document);
    // The profile this process read off the request where it holds one (a `RunBacktest`'s, `start`'s), not the copy a
    // sandboxed child sent up: a rebuild reads the run's config.
    let profile_toml =
        if start.profile_toml.is_empty() { run.profile_toml } else { start.profile_toml };
    let start = SavedRunStart { profile_toml, ..start };
    // The log in the curve's place: the one the run is held as (pinned in its child, no curve came up beside it), or
    // the run's own when it rebuilds the very curve this run is held with. Hashed HERE although the run hashed it too:
    // this check alone decides which of the two files a run held with its curve keeps. A log with no curve held keeps
    // nothing (a run that was not summarized).
    let log = held_log.or_else(|| {
        run.equity_log.as_ref().filter(|log| {
            equity_curve.is_some_and(|c| curve_fnv(&c.equity, &c.timestamp) == log.recipe.curve_fnv)
        })
    });
    let curve = equity_curve.filter(|_| log.is_none());
    let start = Some(start);
    saved_as(&document, trade_ledger, series, curve, log, points, start, runs_root, clock, no_room)
}

/// `response` with the id of the run it was saved as (`saved_run`, [`save_studio`]'s answer) written into a single
/// run's summary (`vike_backtesthub_client::summary::RunSummaryWire::saved_run`): its job's id, the summary's `run`,
/// which every read goes by. Any other answer goes back as it came.
pub(super) fn with_saved_run(response: Response, saved_run: Option<String>) -> Response {
    match (response, saved_run) {
        (Response::RunSummary(mut summary), Some(id)) => {
            summary.saved_run = id;
            Response::RunSummary(summary)
        }
        (response, _) => response,
    }
}

/// Apply the saved-run retention (`config.saved_runs_per_strategy`) under `runs_root` after a save, logging each run
/// it removes. A refusal or a failure is logged and removes nothing more: like saving, pruning never costs an answer.
pub(super) fn prune(retention: &vike_runs::RunRetention, runs_root: &Path) {
    match retention.prune(runs_root) {
        Ok(removed) => {
            for run_id in removed {
                tracing::info!(
                    "backtesthub: removed the saved run {run_id} (config.saved_runs_per_strategy = {})",
                    retention.keep_per_strategy
                );
            }
        }
        Err(why) => tracing::warn!("backtesthub: the saved-run retention removed nothing: {why}"),
    }
}

/// The key under a saved run's `detail` its event log's recipe is kept under WITHOUT its day stamps, which
/// `vike_runs::DAY_STAMPS_SECTION` holds ([`day_stamps_apart`]). A key of its own, not [`INLINE_RECIPE_KEY`]'s: a build
/// from before the file reads the recipe there, and would rebuild a curve with no day to check; it finds no recipe at
/// all here and refuses the read in words instead.
pub(crate) const EQUITY_LOG_RECIPE_KEY: &str = "equity_log_recipe";

/// The key a run saved before its day stamps went apart keeps its recipe under, each series' day stamps INLINE. Read
/// as it always was; nothing writes it any more.
pub(crate) const INLINE_RECIPE_KEY: &str = "equity_log";

/// The key under [`EQUITY_LOG_RECIPE_KEY`]'s object that names the day stamps file: its [`DayStampsKept`].
const DAY_STAMPS_KEY: &str = "day_stamps";

/// What a manifest records of its run's `vike_runs::DAY_STAMPS_SECTION`: the FNV-1a 64 of its bytes, and how many day
/// stamps it holds, every series together. A section that does not match both is not this run's.
#[derive(serde::Serialize, serde::Deserialize)]
struct DayStampsKept {
    fnv: String,
    count: usize,
}

/// `recipe` as a saved run's manifest keeps it under [`EQUITY_LOG_RECIPE_KEY`] (every series' `days` empty, and
/// [`DayStampsKept`] under [`DAY_STAMPS_KEY`]), and the bytes of `vike_runs::DAY_STAMPS_SECTION`: each series' day stamps
/// in the recipe's order, as msgpack WITH field names (`rmp_serde::to_vec_named`). Msgpack, not columns of our own: the
/// one columns codec is the bars' (`BAR_COLUMNS_MAGIC`), whose rows a day stamp is not, and only a curve rebuild reads
/// this file; the names let a later build read a file an earlier one wrote. Every `u64` stamp reads back exact.
fn day_stamps_apart(recipe: &EquityLogRecipe) -> Result<(Value, Vec<u8>), String> {
    let days: Vec<&Option<Vec<BarDay>>> = recipe.series.iter().map(|s| &s.days).collect();
    let bytes = rmp_serde::to_vec_named(&days)
        .map_err(|e| format!("the event log's day stamps do not serialize: {e}"))?;
    let count = recipe.series.iter().filter_map(|s| s.days.as_ref()).map(Vec::len).sum();
    let mut kept = recipe.clone();
    kept.series.iter_mut().for_each(|s| s.days = None);
    let mut value = serde_json::to_value(&kept)
        .map_err(|e| format!("the event log's recipe does not serialize: {e}"))?;
    let named = DayStampsKept { fnv: vike_utility::fnv::fnv1a64_hex(&bytes), count };
    value[DAY_STAMPS_KEY] = serde_json::to_value(named)
        .map_err(|e| format!("the event log's recipe does not serialize: {e}"))?;
    Ok((value, bytes))
}

/// The event-log recipe of the saved run in `dir`, whose manifest's `detail` is `detail`, its day stamps in place:
/// read from `vike_runs::DAY_STAMPS_SECTION` ([`day_stamps_apart`], refused unless the section's hash and count are
/// the manifest's), or inline under [`INLINE_RECIPE_KEY`] for a recipe written that way, as it always read.
pub(crate) fn saved_recipe(dir: &Path, detail: &Value) -> Result<EquityLogRecipe, String> {
    let unread = |e: serde_json::Error| format!("its recipe does not read: {e}");
    let Some(apart) = detail.get(EQUITY_LOG_RECIPE_KEY) else {
        let inline = detail.get(INLINE_RECIPE_KEY).ok_or("its manifest records no recipe")?;
        return EquityLogRecipe::deserialize(inline).map_err(unread);
    };
    let named = apart.get(DAY_STAMPS_KEY).ok_or("its recipe names no day stamps file")?;
    let named = DayStampsKept::deserialize(named).map_err(unread)?;
    let mut recipe = EquityLogRecipe::deserialize(apart).map_err(unread)?;
    let bytes = vike_runs::read_day_stamps(dir).map_err(|e| e.to_string())?;
    let file = vike_runs::DAY_STAMPS_SECTION;
    let fnv = vike_utility::fnv::fnv1a64_hex(&bytes);
    if fnv != named.fnv {
        return Err(format!("its {file} hashes {fnv}, and its manifest names {}", named.fnv));
    }
    let days: Vec<Option<Vec<BarDay>>> =
        rmp_serde::from_slice(&bytes).map_err(|e| format!("its {file} does not read: {e}"))?;
    let count: usize = days.iter().flatten().map(Vec::len).sum();
    if days.len() != recipe.series.len() || count != named.count {
        return Err(format!(
            "its {file} holds {count} day stamps of {} series, and its manifest names {} of {}",
            days.len(),
            named.count,
            recipe.series.len()
        ));
    }
    recipe.series.iter_mut().zip(days).for_each(|(s, days)| s.days = days);
    Ok(recipe)
}

/// **The answer a saved run keeps** (`vike_runs::ANSWER_SECTION`, decision 0078's amendment of 2026-12-15): the plain
/// verb's document as its text (`vike_backtesthub_client::report::ReportWire::write_whole_text`'s), and the forecasts a
/// single backtest's document carries LAST, apart (book W35: their own document, [`whole_single_text`] puts them back
/// byte for byte). A parameter scan's document leaves out each point's trade list
/// (`crate::run_summary::drop_point_trades`, the owner's word of 2026-12-15).
pub(crate) fn answer_of(report: &ReportWire) -> Result<(String, Option<RunForecasts>), String> {
    let text = match &report.kind {
        // `BacktestReportWire::write_document` with no forecasts: the results' own text.
        ReportKindWire::Backtest(single) => {
            let text = serde_json::to_string(&single.results).map_err(|e| e.to_string())?;
            return Ok((text, single.forecasts.clone()));
        }
        ReportKindWire::Paramscan(scan) => {
            let mut scan = (**scan).clone();
            scan.rows.iter_mut().for_each(crate::run_summary::drop_point_trades);
            serde_json::to_string(&scan)
        }
        _ => report.whole_text(),
    };
    text.map(|text| (text, None)).map_err(|e| e.to_string())
}

/// **A single backtest's whole document text from what its saved run keeps** ([`answer_of`]'s two halves): its
/// `results` text, then `forecasts` as its LAST key when the strategy published any, byte for byte what
/// `vike_backtesthub_client::report::BacktestReportWire::write_document` writes (its results flattened, then the
/// forecasts).
pub(crate) fn whole_single_text(
    results: &str,
    forecasts: Option<&RunForecasts>,
) -> Result<String, String> {
    let Some(forecasts) = forecasts else { return Ok(results.to_string()) };
    let forecasts = serde_json::to_string(forecasts).map_err(|e| e.to_string())?;
    // not-a-refusal: a saved answer this daemon wrote that is no JSON object is a bug, for the log (a miss)
    let body = results.strip_suffix('}').ok_or("the kept answer is no JSON object")?;
    let comma = if body == "{" { "" } else { "," };
    Ok(format!("{body}{comma}\"forecasts\":{forecasts}}}"))
}

/// What a saved run keeps beside its answer ([`save_run`]), every part optional.
struct SavedDocuments<'a> {
    forecasts: Option<&'a RunForecasts>,
    trades: Option<&'a RunTrades>,
    /// A single backtest's equity series ([`take_series`]).
    series: Option<&'a RunSeries>,
    equity_curve: Option<&'a RunEquityCurve>,
    equity_log: Option<&'a EquityLog>,
    /// `vike_runs::POINTS_SECTION`'s bytes.
    points: Option<&'a [u8]>,
    /// The answer's numbers as the runs list shows them ([`figures_of`]).
    figures: RunFigures,
}

/// **A saved answer's numbers in the runs list** (decision 0331): a single run's results and `curve` (a summarized
/// run's, [`SavedRunStart::curve`]; a plain run's answer holds none), a walk's overall results with its share of
/// profitable steps and its stitched curve, a search's best row ([`best_row_figures`]), a permutation test's p-value. A
/// combinatorial walk has no one path that is its result, and a data plan is no run: no number.
fn figures_of(report: &ReportWire, curve: Vec<f32>) -> RunFigures {
    match &report.kind {
        ReportKindWire::Backtest(single) => RunFigures { curve, ..run_figures(&single.results) },
        ReportKindWire::Walkforward(walk) => RunFigures {
            profitable_step_share: Some(walk.profitable_step_share),
            curve: listed_curve(&walk.equity_curve),
            ..run_figures(&walk.overall)
        },
        ReportKindWire::Paramscan(scan) => best_row_figures(scan.rows.first()),
        ReportKindWire::Permutation(test) => {
            RunFigures { p_value: Some(test.p_value), ..RunFigures::default() }
        }
        ReportKindWire::CombinatorialWalkforward(_)
        | ReportKindWire::DataPlan(_)
        | ReportKindWire::Study => RunFigures::default(),
    }
}

/// A search's numbers in the runs list: its ROW 0's report (a search's rows are ranked best first, a failed row
/// last), none when that row failed. No row keeps a curve, and since decision 0078's amendment of 2026-12-29 no
/// closed-trade block, so no win rate.
fn best_row_figures(best: Option<&ParamscanRow>) -> RunFigures {
    best.and_then(|row| row.report.as_ref()).map(run_figures).unwrap_or_default()
}

/// **What the runs list shows of a saved run** (decision 0331): its profile's slice ([`run_listing`], the profile
/// parsed here once; one that does not parse lists none), the units its JOB spent so far (`super::jobs::Job::units_now`,
/// read on the job's thread, where its sandboxed child is already reaped, as [`manifest_of`]'s cost; no job, none) and
/// `figures`.
fn listing_of(profile_toml: &str, figures: RunFigures) -> RunListing {
    let profile = ProfileBacktest::from_toml_str(profile_toml);
    let slice = profile.map(|profile| run_listing(&profile)).unwrap_or_default();
    let units = super::jobs::running().map(|job| job.units_now());
    RunListing { units, figures, ..slice }
}

/// One run directory for `answer` ([`answer_of`]'s text) and `documents`, the manifest written last. `Ok` is the minted
/// run id. The event log's recipe is the manifest's `detail.equity_log_recipe` and its day stamps
/// `vike_runs::DAY_STAMPS_SECTION` ([`day_stamps_apart`]).
fn save_run(
    protocol: &str,
    answer: &str,
    documents: SavedDocuments<'_>,
    start: &mut SavedRunStart,
    runs_root: &Path,
    finished_at: i64,
) -> Result<String, String> {
    // The directory a job opened, taken first: a refusal below drops it, and it removes itself.
    let minted = start.minted.take();
    let start = &*start;
    let SavedDocuments { forecasts, trades, series, equity_curve, equity_log, points, figures } =
        documents;
    let report: Value =
        serde_json::from_str(answer).map_err(|e| format!("the answer is not JSON: {e}"))?;
    // A permutation answer says which of its two protocols ran.
    let protocol = match (protocol, report.get("trained").and_then(Value::as_bool)) {
        ("permutation", Some(true)) => "permutation_training",
        ("permutation", _) => "permutation_test",
        (other, _) => other,
    };
    let mut detail = detail_of(protocol, &report);
    let kept = super::answer_from_saved::keep_into(start.kept.as_ref(), &mut detail);
    let day_stamps = match equity_log {
        Some(log) => {
            let (recipe, days) = day_stamps_apart(&log.recipe)?;
            detail[EQUITY_LOG_RECIPE_KEY] = recipe;
            Some(days)
        }
        None => None,
    };
    // No input address, as a study's run has none: this producer computes no fingerprint. A job's run goes into the
    // directory its job opened at submit.
    let run = match minted {
        Some(minted) => minted.keep(),
        None => create_run_dir(runs_root, start.started_at, None).map_err(|e| e.to_string())?,
    };
    let manifest = manifest_of(&run.run_id, detail, start, finished_at, &report);
    let script_output = start.script_output.file_bytes();
    let listing = listing_of(&start.profile_toml, figures);
    let extras = RunExtras {
        config_toml: Some(&start.profile_toml),
        series,
        forecasts,
        trades,
        equity_curve,
        equity_log: equity_log.map(|log| log.events.as_slice()),
        day_stamps: day_stamps.as_deref(),
        kept: kept.map(super::answer_from_saved::Kept::bytes),
        points,
        script_output: script_output.as_deref(),
        listing: Some(&listing),
        strategy_text: start.strategy_text.as_deref(),
        ..RunExtras::default()
    };
    write_answered_run(&run.path, &manifest, answer, &extras).map_err(|e| e.to_string())?;
    // An untouched library file's run is shared with every user (`super::answer_from_saved`'s module doc).
    super::answer_from_saved::share(kept, &run.path, finished_at);
    Ok(run.run_id)
}

/// The manifest of saved run `run_id`: kind `backtest`, its `detail`, `start`'s profile name and start second, and the
/// strategy SDK `report` names.
fn manifest_of(
    run_id: &str,
    detail: Value,
    start: &SavedRunStart,
    finished_at: i64,
    report: &Value,
) -> RunManifest {
    let name = toml::from_str::<toml::Value>(&start.profile_toml)
        .ok()
        .and_then(|doc| doc.get("name")?.as_str().map(str::to_string));
    RunManifest {
        schema: MANIFEST_SCHEMA,
        run_id: run_id.to_string(),
        kind: BACKTEST_RUN_KIND.to_string(),
        produced_by: "vike-backend backtesthub".to_string(),
        started_at: utc_rfc3339(start.started_at),
        finished_at: utc_rfc3339(finished_at),
        git_sha: None,
        // The report's own `strategy_sdk` (`vike_analytics::TradingResults::strategy_sdk`), read where
        // `detail_of` reads the file.
        strategy_sdk: named_by(report, "strategy_sdk")
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok()),
        fingerprint: None,
        // The profile arrived as TEXT, so it has no path; its own `name` is what a run on the far
        // side of a wire can record about it (the study door's rule).
        config: RunConfig { path: None, name },
        detail,
        // shortcut: no kept instrument row is recorded (the run read them in this daemon); record them
        // here if one of these runs is ever compared across a list refresh.
        kept_rows: Vec::new(),
        // What its sandboxed child cost (u26): a saved run's child is reaped before its answer comes back
        // (`crate::strategy_sandbox::relay`'s module doc), so before this is written, on its job's thread.
        cost: super::jobs::running_cost(),
    }
}

/// The opening of a parameter scan's whole report as `serde_json` writes it, before its first row
/// (`vike_analytics::paramscan::ParamscanReport`'s first field is `rows`): what [`ParamscanSave`] writes first
/// and what its tail (the report with no rows) opens with, `[]` after it.
const SCAN_REPORT_OPENING: &str = "{\"rows\":[";

/// How many bytes of a summarized search's `report.json` [`ParamscanSave`] writes between two looks at the free-space
/// floor: one `statvfs` per 64 MiB costs nothing beside the rows' own write. The report is held in memory until the
/// run's one transaction, so what lands past the floor is at most one report, [`MAX_SAVED_REPORT_BYTES`], beside the
/// floor's at least `vike_config::config::DEFAULT_OPTIONAL_WRITES_MIN_FREE_MIB` (or a share of a large disk).
const ROOM_CHECK_BYTES: u64 = 64 << 20;

/// **The most bytes ONE row of a saved search may write** (its whole JSON; a row that could not cross a child's pipe,
/// over its 64 MiB frame cap, counts as past it): 16 MiB. A row measured on the CI box (2026-12-16, the four saved searches
/// there) is 22.4 to 23.5 kB, 17 kB of it the buy-and-hold line, which holds at most
/// `vike_trade_ledger::BUY_HOLD_POINTS` points whatever the run's length; what grows is a portfolio's per-symbol PnL
/// and open lots, about 0.3 MB at a thousand symbols each holding one. So the cap is some fifty times the widest honest
/// row, and still 128 of its rows reach [`MAX_SAVED_REPORT_BYTES`]. Past it the search stops ([`ParamscanSave::row`]).
pub(crate) const MAX_SAVED_ROW_BYTES: u64 = 16 << 20;

/// **The most bytes ONE saved search's report may write** (`vike_runs::REPORT_SECTION`, its rows and its tail, counted
/// before compression, so the disk and the memory holding it until its transaction take at most this): 2 GiB. The
/// largest honest search is the largest grid one may run, `vike_backtesthub_client::summary::PARAMSCAN_POINTS_MAX`
/// (50,000) points, times the widest row measured (23.5 kB, [`MAX_SAVED_ROW_BYTES`]'s doc): 1.2 GB, so the cap leaves
/// it room for rows near twice as wide, while a stranger's child streaming rows forever lands at most this on the
/// disk the journal and the hist store share (a few runs at once stay inside the free-space floor's 10 GiB). Past it the
/// search stops ([`ParamscanSave::row`]).
pub(crate) const MAX_SAVED_REPORT_BYTES: u64 = 2 << 30;

/// The guard a [`ParamscanSave`] asks: why a write under the given directory must not happen now, in words, or `None`
/// when there is room (`super::user_writes`: the free-space floor and the home's budget, or a test's stand-in).
pub(crate) type RoomCheck<'a> = Box<dyn Fn(&Path) -> Option<String> + 'a>;

/// **The saved run of a SUMMARIZED profile search, written as its rows arrive** (decision 0078's amendment of
/// 2026-11-19, the owner's "do 1-7"): a `paramscan` run (`detail.protocol`), its profile as its config, its report the
/// whole report as the plain verb's own compact JSON (every point, its trade LIST left out:
/// `crate::run_summary::drop_point_trades`), each row streamed into `vike_runs::REPORT_SECTION` of the run's parts,
/// compressed as the search hands it over (in this process, or up a sandboxed child's pipe one row a frame), so no
/// whole text of the report is made or framed; the compressed section is held until the one transaction that saves
/// the run with its manifest (`vike_runs::RunWriter::finish_run`). The rows its reads page are made again from it
/// (`crate::run_summary::rows_of_saved`).
///
/// ⚠ **A save that cannot finish REMOVES the run it minted** ([`Self::stop`], and its `Drop` for every other
/// way out): a write that fails, the free-space floor refusing part-way ([`ROOM_CHECK_BYTES`]), a search past its
/// caps, or a search that ends without its summary (a cancellation, a child that died mid-answer).
/// An unfinished run is no run, the retention never counts a run with no manifest, so left in place it would
/// stay a diagnostic forever. Only the run this save minted is removed, never another. Saving never costs
/// the answer: the summary goes back without `saved_run`, and the daemon's log says why.
///
/// ⚠ **Except past its caps** ([`MAX_SAVED_ROW_BYTES`], [`MAX_SAVED_REPORT_BYTES`]): a search that would write more is
/// no honest search, so [`Self::row`] refuses it, its caller stops it (a sandboxed child killed by its relay, a search
/// in this process at its next row) and its answer is the cap's refusal ([`Self::over_cap`]).
pub(crate) struct ParamscanSave<'a> {
    /// `None`: nothing is saved (saving is off, the disk is below its floor, or the save stopped).
    start: Option<SavedRunStart>,
    runs_root: &'a Path,
    /// The free-space floor, asked before the first byte and every [`Self::room_every`] bytes after.
    room: Option<RoomCheck<'a>>,
    /// [`ROOM_CHECK_BYTES`]; a field so a test can look more often.
    room_every: u64,
    /// Bytes written since the floor was last asked.
    unchecked: u64,
    /// The run THIS save minted and its parts, its report section open from the first row on.
    report: Option<(vike_runs::RunDir, RunWriter)>,
    /// The report with no rows, its JSON ([`Self::tail`]).
    tail: Option<String>,
    /// The search's numbers in the runs list: its first row's, the best ([`best_row_figures`]).
    figures: RunFigures,
    /// The report's bytes so far, its opening, rows and commas ([`MAX_SAVED_REPORT_BYTES`]).
    written: u64,
    /// [`MAX_SAVED_ROW_BYTES`] and [`MAX_SAVED_REPORT_BYTES`]; fields so a test can scale them.
    row_cap: u64,
    report_cap: u64,
    /// The cap the search passed, once it did ([`Self::over_cap`]).
    over_cap: Option<RefusalUserWrite>,
}

impl<'a> ParamscanSave<'a> {
    /// A save of the search `start` names under `runs_root` (`start` is `None` when this process saves nothing), the
    /// free-space floor `room` asked as it writes (`None`: no floor, a test's daemon).
    pub(super) fn new(
        start: Option<SavedRunStart>,
        runs_root: &'a Path,
        room: Option<RoomCheck<'a>>,
    ) -> Self {
        let room_every = ROOM_CHECK_BYTES;
        let (report, tail, figures) = (None, None, RunFigures::default());
        let (row_cap, report_cap) = (MAX_SAVED_ROW_BYTES, MAX_SAVED_REPORT_BYTES);
        let (unchecked, written, over_cap) = (0, 0, None);
        Self {
            start,
            runs_root,
            room,
            room_every,
            unchecked,
            report,
            tail,
            figures,
            written,
            row_cap,
            report_cap,
            over_cap,
        }
    }

    /// This save under caps of `row_cap` and `report_cap` bytes in place of the real ones: a test's.
    #[cfg(test)]
    fn capped(mut self, row_cap: u64, report_cap: u64) -> Self {
        (self.row_cap, self.report_cap) = (row_cap, report_cap);
        self
    }

    /// A save of a summarized search into `runs_root` under caps of `row_cap` and `report_cap` bytes: the relay's tests'.
    #[cfg(test)]
    pub(crate) fn capped_search(runs_root: &'a Path, row_cap: u64, report_cap: u64) -> Self {
        let search = Request::RunParamscanProfile {
            profile_toml: "name = \"scan\"\n[paramscan]\nfast = [1, 2]\n".to_string(),
            rank_by: None,
            search: None,
        };
        let start = start(&Request::Summarized(Box::new(search)), &|| 1_800_000_000_000_i64);
        Self::new(start, runs_root, None).capped(row_cap, report_cap)
    }

    /// Write the next row's JSON; `None` is a row whose whole report could not reach this process (over a child's
    /// frame cap). `Err`, the search must stop: the row is past [`MAX_SAVED_ROW_BYTES`] or the report past
    /// [`MAX_SAVED_REPORT_BYTES`], so the run is removed and the refusal is the search's answer ([`Self::over_cap`]).
    /// A process that saves nothing, or a save already stopped, writes nothing and refuses nothing.
    pub(crate) fn row(&mut self, json: Option<&str>) -> Result<(), RefusalUserWrite> {
        if self.start.is_none() {
            return Ok(());
        }
        let Some(json) = json.filter(|json| json.len() as u64 <= self.row_cap) else {
            let cap_mib = self.row_cap >> 20;
            return Err(self.refuse(RefusalUserWrite::SearchRowOverCap { cap_mib }));
        };
        // The opening is written with the first row, a comma before every other.
        let opening = if self.report.is_none() { SCAN_REPORT_OPENING.len() } else { 1 };
        let adding = (opening + json.len()) as u64;
        if self.written.saturating_add(adding) > self.report_cap {
            let cap_mib = self.report_cap >> 20;
            return Err(self.refuse(RefusalUserWrite::SearchOverCap { cap_mib }));
        }
        self.written += adding;
        if let Err(why) = self.write_row(json) {
            self.stop(&why);
        }
        Ok(())
    }

    /// The whole report with no rows, as JSON: what closes the document ([`Self::finish`]). Counted against
    /// [`MAX_SAVED_REPORT_BYTES`] too (what closes the report is shorter than it), its refusal the search's answer.
    pub(crate) fn tail(&mut self, tail: String) {
        if self.start.is_some() && self.written.saturating_add(tail.len() as u64) > self.report_cap
        {
            let cap_mib = self.report_cap >> 20;
            self.refuse(RefusalUserWrite::SearchOverCap { cap_mib });
            return;
        }
        self.tail = Some(tail);
    }

    /// The cap the search passed ([`Self::row`], [`Self::tail`]), its answer in place of any other.
    pub(crate) fn over_cap(&self) -> Option<&RefusalUserWrite> {
        self.over_cap.as_ref()
    }

    /// Save nothing more because the search passed a cap: its run removed ([`Self::stop`]), the refusal kept and
    /// handed back.
    fn refuse(&mut self, refusal: RefusalUserWrite) -> RefusalUserWrite {
        self.stop(&refusal.rendered());
        self.over_cap = Some(refusal.clone());
        refusal
    }

    /// What the search keeps to answer again (`super::answer_from_saved::Kept`), written beside its report when it
    /// closes.
    pub(super) fn keep(&mut self, kept: Option<super::answer_from_saved::Kept>) {
        if let Some(start) = &mut self.start {
            start.kept = kept;
        }
    }

    /// Close the run (the report's tail, then its config, the manifest LAST) and name it in `response`, the search's
    /// summary. Any other answer (a refusal, a data plan, the search's error) saves nothing and goes back as it came; a
    /// directory already begun for it is removed (`Drop`).
    pub(super) fn finish(mut self, response: Response, clock: &dyn Clock) -> Response {
        let Response::ParamscanProfileSummary(mut summary) = response else { return response };
        if self.start.is_some() {
            match self.close(clock.now_ms() / 1000) {
                Ok(run_id) => {
                    tracing::info!("backtesthub: saved the paramscan run {run_id}");
                    summary.saved_run = run_id;
                }
                Err(why) => self.stop(&why),
            }
        }
        Response::ParamscanProfileSummary(summary)
    }

    /// One row written, after a comma unless it is the first; the floor asked first when it is due. The first row is
    /// the best (rows arrive ranked), so its numbers are the search's in the runs list.
    fn write_row(&mut self, json: &str) -> Result<(), String> {
        let first = self.report.is_none();
        if first || self.unchecked >= self.room_every {
            if let Some(why) = self.room.as_ref().and_then(|room| room(self.runs_root)) {
                tracing::error!("backtesthub: the paramscan run's save was refused: {why}");
                return Err(format!("the rest of the report was refused: {why}"));
            }
            self.unchecked = 0;
        }
        if first {
            self.figures =
                best_row_figures(serde_json::from_str::<ParamscanRow>(json).ok().as_ref());
        }
        let results = self.open()?;
        let separator: &[u8] = if first { b"" } else { b"," };
        results
            .write(separator)
            .and_then(|()| results.write(json.as_bytes()))
            .map_err(|e| format!("the report could not be written: {e}"))?;
        self.unchecked += (separator.len() + json.len()) as u64;
        Ok(())
    }

    /// The open parts, the report section begun with [`SCAN_REPORT_OPENING`] on the first call, which mints the run.
    fn open(&mut self) -> Result<&mut RunWriter, String> {
        if self.report.is_none() {
            let run = match self.start.as_mut() {
                Some(start) => start.run_dir(self.runs_root)?,
                None => create_run_dir(self.runs_root, 0, None).map_err(|e| e.to_string())?,
            };
            let opened = RunWriter::create_in(&run.path).and_then(|mut results| {
                results.begin(vike_runs::REPORT_SECTION)?;
                results.write(SCAN_REPORT_OPENING.as_bytes())?;
                Ok(results)
            });
            match opened {
                Ok(results) => self.report = Some((run, results)),
                Err(e) => {
                    let removed = remove_unfinished(self.runs_root, &run);
                    return Err(format!("the report could not be written ({removed}): {e}"));
                }
            }
        }
        Ok(&mut self.report.as_mut().expect("opened above").1)
    }

    /// Close the report with its tail, write its config and the manifest: the saved run's id.
    fn close(&mut self, finished_at: i64) -> Result<String, String> {
        let tail = self.tail.take().ok_or("the search handed over no report tail")?;
        let rest = tail
            .strip_prefix(SCAN_REPORT_OPENING)
            .and_then(|rest| rest.strip_prefix(']'))
            .ok_or("the report's tail does not open with its empty rows")?;
        // The header (the report's every key but its rows) names the strategy file, which the retention counts the run
        // by, as the whole report does for the plain verb's save.
        let header: Value = serde_json::from_str(&tail)
            .map_err(|e| format!("the report's tail is not JSON: {e}"))?;
        let results = self.open()?;
        results
            .write(b"]")
            .and_then(|()| results.write(rest.as_bytes()))
            .and_then(|()| results.write(b"\n"))
            .and_then(|()| results.end())
            .map_err(|e| format!("the report could not be written: {e}"))?;
        // From here on a failure removes the directory itself (`unwritten`): the save holds it no more.
        let (Some((run, mut results)), Some(start)) = (self.report.take(), self.start.take())
        else {
            return Err("the run is not open".to_string());
        };
        let mut detail = detail_of("paramscan", &header);
        let kept = super::answer_from_saved::keep_into(start.kept.as_ref(), &mut detail);
        // The sections beside the report, and what the script wrote, before the manifest names the run finished.
        let mut written = results.section(vike_runs::CONFIG_SECTION, start.profile_toml.as_bytes());
        if written.is_ok()
            && let Some(kept) = kept
        {
            written = results.section(vike_runs::KEPT_SECTION, kept.bytes());
        }
        if written.is_ok()
            && let Some(output) = start.script_output.file_bytes()
        {
            written = results.file(vike_runs::SCRIPT_OUTPUT_FILE, &output);
        }
        if written.is_ok()
            && let Some(text) = &start.strategy_text
        {
            written = results.strategy_text(text);
        }
        let written = written.map_err(|e| e.to_string());
        let unwritten = |why: String| {
            let removed = remove_unfinished(self.runs_root, &run);
            format!("the run could not be written ({removed}): {why}")
        };
        if let Err(why) = written {
            // The parts dropped before the run goes.
            drop(results);
            return Err(unwritten(why));
        }
        let manifest = manifest_of(&run.run_id, detail, &start, finished_at, &header);
        results.listing(listing_of(&start.profile_toml, std::mem::take(&mut self.figures)));
        results.finish_run(&manifest).map_err(|e| unwritten(e.to_string()))?;
        super::answer_from_saved::share(kept, &run.path, finished_at);
        Ok(run.run_id)
    }

    /// Save nothing more and say why: the run this save minted is removed (its parts were never written)
    /// first, so no unfinished run is left behind.
    fn stop(&mut self, why: &str) {
        self.start = None;
        let removed = match self.report.take() {
            Some((run, results)) => {
                drop(results);
                format!(" ({})", remove_unfinished(self.runs_root, &run))
            }
            None => String::new(),
        };
        tracing::warn!("backtesthub: the paramscan run was answered and NOT saved{removed}: {why}");
    }
}

impl Drop for ParamscanSave<'_> {
    /// A save dropped with its report still open (the search ended without its summary) removes what it began.
    fn drop(&mut self) {
        if self.report.is_some() {
            self.stop("the search ended without its summary: cancelled, or its sandboxed child stopped mid-answer");
        }
    }
}

/// Remove `run`, the run a [`ParamscanSave`] minted in `runs_root` and could not finish, through the one remover of an
/// unfinished run (`vike_runs::remove_unfinished_run`), and say what became of it.
fn remove_unfinished(runs_root: &Path, run: &vike_runs::RunDir) -> String {
    match vike_runs::remove_unfinished_run(runs_root, run) {
        Ok(()) => format!("its unfinished run {} was removed", run.path.display()),
        Err(why) => format!("its unfinished run was NOT removed: {why}"),
    }
}

/// The manifest's `detail`: HOW the run was validated (`protocol`), and the strategy file and the sha256 of its text
/// as the report names them (two records with one hash ran the same code, the engine's `persist_run` keys). Every
/// protocol names them, so the retention counts every saved run by its file: a walk-forward on its `overall` results,
/// a combinatorial walk on each of its paths' (one file for all: a walk varies no strategy), every other report at
/// its top. And a VECTOR run's label, `engine` ([`vector_engine_of`]): a listing marks the run by it.
fn detail_of(protocol: &str, report: &Value) -> Value {
    let mut detail = json!({ "protocol": protocol });
    for key in ["strategy_file", "strategy_sha256"] {
        if let Some(value) = named_by(report, key) {
            detail[key] = value.clone();
        }
    }
    if let Some(engine) = vector_engine_of(report) {
        detail[vike_analytics::ENGINE_LABEL] = json!(engine.word());
    }
    detail
}

/// The engine `report` says made it WHEN IT IS THE VECTORIZED KERNEL: a search's and a walk's own `engine` (a
/// combinatorial walk's first path's), a single run's realism stamp (`RealismStamp::engine`). `None` for an event
/// run, whose manifest carries no label: what `backtest ls` and a saved search's page mark a vector run by.
fn vector_engine_of(report: &Value) -> Option<RunEngine> {
    let label = vike_analytics::ENGINE_LABEL;
    let named = report.get(label).or_else(|| report.get("paths")?.get(0)?.get(label));
    match named {
        Some(word) => RunEngine::from_word(word.as_str()?).filter(|engine| !engine.is_events()),
        None => vike_analytics::RealismStamp::engine_label_in(report.get("realism")?),
    }
}

/// `key` as the report names it: at its top, on a walk-forward's `overall`, or on a combinatorial walk's first path.
fn named_by<'a>(report: &'a Value, key: &str) -> Option<&'a Value> {
    report
        .get(key)
        .or_else(|| report.get("overall")?.get(key))
        .or_else(|| report.get("paths")?.get(0)?.get("overall")?.get(key))
}

#[path = "saved_run_tests.rs"]
#[cfg(test)]
mod saved_run_tests;
