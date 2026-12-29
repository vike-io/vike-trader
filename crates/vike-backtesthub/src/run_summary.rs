//! The SUMMARIZED runs (decision `docs/decisions/0078-one-backtest-path-studios-local-backend-is-deleted.md`'s
//! amendments of 2026-11-16 and 2026-11-18).
//!
//! `Request::Summarized` wraps a profile's `RunBacktest` (what `vike-trader backtest run` and a Studio Run send) or
//! `RunWalkforwardProfile` (answered the `WalkforwardSummary` the Studio's walk pane draws); the Studio's own three
//! verbs it wrapped too are retired (the research-cloud plan's row 5.4). The daemon runs the wrapped request
//! exactly as it would alone (a `RunBacktest` or a `RunWalkforwardProfile` through `crate::backtesthub_server::dispatch`'s
//! `answer_whole_here`, which answers the run's whole result where the plain verb answers its report),
//! then [`summarize_answer`] makes its summary (`vike_backtesthub_client::summary`), so the whole answer
//! never crosses the wire, and [`hold_summary`] keeps a single run's trades and its WHOLE equity curve HERE, under
//! its job's id, in front of the run it saves, for `Request::ReadTrades` and `Request::ReadCurve` ([`read`]).
//!
//! A `.rs` file's run is summarized INSIDE its sandboxed child, by the same [`summarize_answer`], and the
//! child streams its trades and its curve in parts
//! (`crate::strategy_sandbox`'s `run_summarized_in_child`): no frame of the child's pipe carries more than
//! one part of its trades or curve, and its last frame is the answer the client gets. ⚠ A single BAR
//! run whose bars the store PINS (decision 0078's amendment of 2026-11-19 on what the hub holds: the child asks
//! before it chooses, `crate::strategy_sandbox`'s `pinned_log`) sends its event log in the curve's place, and this
//! process holds that log ([`HeldLog`]), not the curve, rebuilding the curve for the first page read.
//!
//! ⚠ **Every read goes by the SAVED run's id, and the memory is only a cache in front of it** (decision 0078's
//! amendment of 2026-12-10 on reads). A summarized run is held under its JOB's id and for its user ([`HeldAs`]: the id
//! the job's run directory took at submit, `vike_runs::open_run`), and the run it saves keeps what the reads page
//! beside its whole curve or event log, each fact once (decision 0078's amendment of 2026-12-15): a single run's point
//! documents (`vike_runs::POINTS_SECTION`) and every trade (`vike_runs::TRADES_SECTION`, [`saved_points_of`]; only where
//! its profile keeps its trade list, `[report] closed_trades_list`, decision 0078's amendment of 2026-12-28: a
//! `Request::ReadTrades` of a run that kept none is refused in words, [`trades_page`]), a
//! search's rows made again from its report ([`rows_of_saved`]: it keeps no copy of them). [`read`] answers the four reads
//! from the newest [`HELD_RUNS`] runs held here, else from that saved run, held again for the pages after it, so a
//! read after a restart or past newer runs reads what the first one read. Another user's run, a run nothing saved
//! that this process no longer holds and a saved run with nothing to read are ONE refusal ([`unknown`]): a guessed id
//! learns nothing. A walk-forward holds nothing: its windows are all there is to show of it. A bar run saved since
//! decision 0078's amendment of 2026-11-19 keeps its EVENT LOG (`vike_runs::EQUITY_LOG_SECTION`) in the curve's place,
//! and [`curve_page`] REBUILDS its curve from it over the bars the daemon's store holds ([`CurveRebuild`],
//! `vike_backtest::run::equity_log::rebuild_curve`, whose doc holds the refusals), once per held copy
//! ([`HeldLog::curve`]); every other saved run reads its `vike_runs::EQUITY_CURVE_SECTION`. The client reads the same
//! pages either way.
//!
//! A PROFILE's parameter search (`Request::RunParamscanProfile`, the CLI's and the MCP tool's) is summarized here too
//! (decision 0078's amendment of 2026-11-19, the owner's "do 1-7"): [`summarize_paramscan`] walks its ranked report
//! row by row, each point's overrides and metric table for the client and its whole row's JSON for the saver
//! (`crate::backtesthub_server::saved_run`'s `ParamscanSave`, which writes the saved run's report as the rows arrive),
//! each point's trade LIST left out of it ([`drop_point_trades`], the owner's word of 2026-12-15: opening a point runs
//! it again), and [`hold_paramscan`] holds the rows alone for `Request::ReadParamscanRows` ([`paramscan_rows_page`]).
//! A `.rs` file's child hands each row up in its own frame, so no frame of either link carries more than one point.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use vike_analytics::paramscan::{ParamscanReport, ParamscanRow};
use vike_analytics::results::{TradingResults, periods_per_year_for};
use vike_analytics::{TradingRecord, TradingResultsTable};
use vike_backtest::run::equity_log::{EquityLog, rebuild_curve};
use vike_backtest::run::profile::ProfileBacktest;
use vike_backtesthub_client::document::{ParamscanRowSummaryDocument, RunSummaryDocument};
use vike_backtesthub_client::proto::{Request, Response, request_kind};
use vike_backtesthub_client::refusals::RefusalBacktesthubLegacy;
use vike_backtesthub_client::refusals::{
    RefusalBacktesthub, RefusalBacktesthubCurve, RefusalBacktesthubRequest, RefusalBacktesthubRun,
};
use vike_backtesthub_client::summary::{
    CurvePageWire, PARAMSCAN_ROWS_PAGE_SIZE, ParamscanProfileSummaryWire, ParamscanRowsPageWire,
    TradesPageWire, WalkforwardSummaryWire, summarize, summarize_record,
};
use vike_backtesthub_client::wire_studio::TradingRecordWire;
use vike_data::HistoryStore;
use vike_model::Trade;
use vike_runs::{RunEquityCurve, RunReadError, RunTrades};

/// How many summarized runs this daemon holds the trades, whole curves and search rows of IN MEMORY, in front of
/// the runs they saved; a new one past it drops the oldest, whose reads then read its saved run. A held run costs
/// its thinned summary, its trades and a single run's whole curve, 16 bytes a step (about 22 MB for 32 months of
/// 1-minute bars).
pub(crate) const HELD_RUNS: usize = 8;

/// One point of a held run: its summary DOCUMENT (its words with its ids, what its saved run keeps) and its trades (a
/// single run's one point; `None` for a run whose profile kept no trade list, [`SummaryTerms::trades_kept`]).
pub(crate) type HeldPoint = (RunSummaryDocument, Option<Vec<Trade>>);

/// A held run's points ([`HeldPoint`]), shared ([`held_parts`]).
pub(crate) type HeldPoints = Arc<Vec<HeldPoint>>;

/// **The id and user a summarized run is held under, and where**: its JOB's (`crate::backtesthub_server::jobs`), whose
/// id is the run its job saves into (`vike_runs::open_run`), so a read by that id finds the run in memory or on disk
/// alike; in its daemon's [`HeldRuns`] and under the runs root that id was minted in.
#[derive(Clone, Copy, Debug)]
pub(crate) struct HeldAs<'a> {
    /// The daemon's held runs (`crate::backtesthub_server::StudyDirs`' `held`).
    pub(crate) held: &'a HeldRuns,
    /// The runs root the id names a run under (`crate::backtesthub_server::StudyDirs`' `runs_root`): an id is unique only
    /// there (`vike_runs::create_run_dir`), so two users' runs opened in one second take the same id in their two
    /// homes, and the root is part of what a held run is found by.
    pub(crate) runs_root: &'a Path,
    pub(crate) run: &'a str,
    pub(crate) user: &'a str,
}

/// One held run: a single run's summary and trades (its one point), its whole equity curve or the event log it is
/// rebuilt from, or a profile search's rows (its points keep no summary and no trade here: the whole search is in the
/// run it saved). The points and rows are SHARED, so a run kept to answer again reads them with no copy
/// ([`held_parts`]).
struct HeldRun {
    /// The runs root `run` was minted under ([`HeldAs::runs_root`]).
    root: PathBuf,
    run: String,
    /// Whose run it is: only that user's reads find it ([`find`]).
    user: String,
    points: HeldPoints,
    curve: Option<Arc<RunEquityCurve>>,
    /// A search's rows as their DOCUMENTS (each its overrides by name, what its saved run keeps), named once a page at
    /// the reply ([`ParamscanRowsPageWire::of`]).
    rows: Arc<Vec<ParamscanRowSummaryDocument>>,
    log: Option<Arc<HeldLog>>,
}

/// **A summarized single BAR run's whole curve held as its EVENT LOG** (decision 0078's amendment of 2026-11-19 on
/// what the hub holds): what a `.rs` file's sandboxed child sends up in the curve's place once the store pinned every
/// bar the run marked (`crate::strategy_sandbox`'s `pinned_log`), a few kB where the curve is 16 bytes a step. This
/// process holds it, saves it, and rebuilds the curve from it for the first `Request::ReadCurve` page
/// ([`HeldLog::curve`]).
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub(crate) struct HeldLog {
    /// The run's profile as text (`crate::backtesthub_server::saved_run::StudioRun::profile_toml`): what a rebuild
    /// resolves, as it resolves a saved run's `config.toml`.
    pub(crate) profile_toml: String,
    /// The log and its recipe, its day stamps the store's (`vike_backtest::run::equity_log::stamp`). Its events cross the
    /// child pipe as one `bin` (`crate::strategy_sandbox::wire::log_events`).
    #[serde(with = "crate::strategy_sandbox::wire::log_events")]
    pub(crate) log: EquityLog,
    /// The curve once a read rebuilt it, for the pages after the first.
    #[serde(skip)]
    rebuilt: OnceLock<Arc<RunEquityCurve>>,
}

impl HeldLog {
    /// `log` held for the run whose profile text is `profile_toml`, no curve rebuilt yet.
    pub(crate) fn new(profile_toml: String, log: EquityLog) -> Self {
        Self { profile_toml, log, rebuilt: OnceLock::new() }
    }

    /// The whole curve the log rebuilds over `rebuild`'s store (`vike_backtest::run::equity_log::rebuild_curve`, which
    /// refuses rather than answer a curve from changed data, its hash checked against the recipe's `curve_fnv`), once.
    fn curve(
        &self,
        rebuild: Option<&CurveRebuild<'_>>,
    ) -> Result<Arc<RunEquityCurve>, RefusalBacktesthubCurve> {
        if let Some(curve) = self.rebuilt.get() {
            return Ok(Arc::clone(curve));
        }
        let rebuild = rebuild.ok_or(RefusalBacktesthubCurve::LogOnly)?;
        let (recipe, events) = (&self.log.recipe, &self.log.events);
        let (equity, timestamp) =
            rebuild_curve(&self.profile_toml, recipe, events, rebuild.store, rebuild.build)
                .map_err(|why| RefusalBacktesthubCurve::NotRebuilt { why })?;
        let curve = Arc::new(RunEquityCurve { equity, timestamp });
        Ok(Arc::clone(self.rebuilt.get_or_init(|| curve)))
    }
}

impl HeldRun {
    /// Whether this is the run `at` names: its id under its runs root, whoever's.
    fn is(&self, at: HeldAs<'_>) -> bool {
        self.run == at.run && self.root == at.runs_root
    }
}

/// **The summarized runs ONE daemon holds**, oldest first: its `crate::backtesthub_server::StudyDirs`' `held`, which
/// every connection's directories share (`StudyDirs::for_user` clones the `Arc`), so the newest [`HELD_RUNS`] are the
/// daemon's, as before; two daemons in one process (a test binary's servers, its tests' own) hold, drop and read only
/// their own.
#[derive(Default)]
pub struct HeldRuns(Mutex<VecDeque<Arc<HeldRun>>>);

impl std::fmt::Debug for HeldRuns {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HeldRuns").field("runs", &self.lock().len()).finish()
    }
}

impl HeldRuns {
    /// The held runs; a poisoned lock is a reader that panicked holding it, the runs still whole.
    fn lock(&self) -> MutexGuard<'_, VecDeque<Arc<HeldRun>>> {
        self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// Hold `run` in `held`, in place of a copy of the same id under the same runs root, dropping the oldest held run past
/// [`HELD_RUNS`]; answers it.
fn hold(held: &HeldRuns, run: HeldRun) -> Arc<HeldRun> {
    let run = Arc::new(run);
    let mut runs = held.lock();
    runs.retain(|kept| kept.run != run.run || kept.root != run.root);
    runs.push_back(Arc::clone(&run));
    while runs.len() > HELD_RUNS {
        runs.pop_front();
    }
    run
}

/// Hold the parts of the run `job` names for its user; a summary no job asked for (a test's in-process answer) is held
/// nowhere and names no run.
fn hold_for(
    job: Option<HeldAs<'_>>,
    points: HeldPoints,
    curve: Option<Arc<RunEquityCurve>>,
    rows: Arc<Vec<ParamscanRowSummaryDocument>>,
    log: Option<Arc<HeldLog>>,
) {
    if let Some(job) = job {
        let (root, run, user) = (job.runs_root.into(), job.run.into(), job.user.into());
        hold(job.held, HeldRun { root, run, user, points, curve, rows, log });
    }
}

/// Drop the held copy of the run `at` names, as a restart drops every one: its reads then read the run it saved. A
/// test's.
#[cfg(test)]
pub(crate) fn forget(at: HeldAs<'_>) {
    at.held.lock().retain(|held| !held.is(at));
}

/// The run `at` names that its daemon holds, whoever's: what the saver writes and keeps, never a client's read
/// ([`find`]).
fn held(at: HeldAs<'_>) -> Option<Arc<HeldRun>> {
    at.held.lock().iter().rev().find(|held| held.is(at)).cloned()
}

/// A summarized answer before any process holds it: what the client is answered, with a single run's trades and
/// whole curve to hold. [`summarize_answer`] makes it, in this process or
/// in a `.rs` file's sandboxed child, which streams it to this one (`crate::strategy_sandbox`'s
/// `run_summarized_in_child`), and [`hold_summary`] holds it and answers the client.
#[derive(Debug)]
pub(crate) enum Summary {
    /// A single run: its summary's document (answered as the wire's summary, [`hold_summary`]), its trades (`None`: its
    /// profile keeps no list, [`SummaryTerms::trades_kept`]) and its whole equity curve, and the event log held in the
    /// curve's place when a `.rs` file's child pinned it ([`HeldLog`]; the curve is then not held, nor sent up when it
    /// fits a frame).
    Run(Box<RunSummaryDocument>, Option<Vec<Trade>>, RunEquityCurve, Option<Box<HeldLog>>),
    /// An answer with nothing to hold: a walk-forward's summary, or the run's own refusal.
    Answer(Box<Response>),
}

/// **What a summarized request's summary is made on** ([`summary_terms`]), read off its profile once, in whichever
/// process summarizes it and in the one that holds it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct SummaryTerms {
    /// The annualization its report uses (`vike_backtest::run::report::periods_per_year`).
    pub(crate) periods_per_year: f64,
    /// Whether its run keeps its trade LIST (`[report] closed_trades_list`, decision 0078's amendment of 2026-12-28):
    /// only then are its trades held, saved and paged (`Request::ReadTrades`).
    pub(crate) trades_kept: bool,
}

/// The [`SummaryTerms`] of `inner`'s summary (its slice's, or for a `RunBacktest` its profile's), or why a request
/// that is none of the two has none. `strategies` are where the profile reads its strategy file, as the run reads it.
pub(crate) fn summary_terms(
    inner: &Request,
    strategies: &vike_strategy::file::scan::StrategyRoots,
) -> Result<SummaryTerms, RefusalBacktesthubRequest> {
    match inner {
        // A profile that does not parse runs to its own refusal, which passes through unsummarized, so
        // the terms it gets here are never used.
        Request::RunBacktest(profile_toml) => {
            Ok(ProfileBacktest::from_toml_str_in(profile_toml, strategies).map_or(
                SummaryTerms { periods_per_year: periods_per_year_for(None), trades_kept: false },
                |profile| SummaryTerms {
                    periods_per_year: vike_backtest::run::report::periods_per_year(&profile),
                    trades_kept: profile.report.closed_trades_list,
                },
            ))
        }
        // A walk's summary is its run's own results ([`summarize_answer`] takes no factor for it) and holds no trade,
        // so no profile is parsed for one.
        Request::RunWalkforwardProfile { .. } => {
            Ok(SummaryTerms { periods_per_year: periods_per_year_for(None), trades_kept: false })
        }
        other => Err(RefusalBacktesthubRequest::NoSummary { verb: request_kind(other) }),
    }
}

/// **What the process that ran a summarized run still holds behind its whole answer** (decision 0078's amendment of
/// 2026-11-19): a single run's FULL record and its report over it (`crate::backtesthub_server::saved_run::shared_report`), computed once for its saved
/// report and its summary. The whole answer's wire record decodes without the closed-trade block, four simulator
/// counters and the refusals past the decode cap (`vike_backtesthub_client::wire_record::from_wire_record`), so
/// [`summarize_answer`] summarizes these instead. Empty for an answer that holds no run (a walk-forward, a refusal):
/// that answer is summarized as it is.
#[derive(Debug, Default)]
pub(crate) struct WholeRecords {
    pub(crate) records: Vec<TradingRecord>,
    pub(crate) report: Option<TradingResults>,
}

/// The words a saved run's document keeps beside an id it carries (a cost stamp's notes, which cross as ids): the
/// screens' table's (`vike_errors_table::words_of`, this process's own catalog), which renders an id back to its
/// producer's words. `None` for an id that table does not know, so a stored document keeps its fallback for one, as
/// it always did (a store's bytes, never the raw form).
pub(crate) fn table_words(note: &vike_errors::KeptError) -> Option<String> {
    let local = vike_errors::HubKey::LOCAL;
    vike_errors_table::entry_of(local, note.id())?;
    Some(vike_errors_table::words_of(local, note))
}

/// **The ONE place a whole answer becomes a summary**: `whole`, the wrapped run's own answer, summarized
/// on `terms` ([`summary_terms`]), a single run over its full record in `held` ([`WholeRecords`]) when the run left one
/// and over its decoded wire record otherwise, its trades kept only where `terms` keep them. A failure passes
/// through as the run's own answer.
pub(crate) fn summarize_answer(
    whole: Response,
    held: WholeRecords,
    terms: SummaryTerms,
) -> Summary {
    let SummaryTerms { periods_per_year, trades_kept } = terms;
    let WholeRecords { records, mut report } = held;
    let mut records = records.into_iter();
    let mut summarize_point = |whole: TradingRecordWire| match records.next() {
        Some(record) => {
            summarize_record(whole, record, report.take(), periods_per_year, &table_words)
        }
        None => summarize(whole, periods_per_year, &table_words),
    };
    match whole {
        Response::RunResult(whole) => {
            let curve = RunEquityCurve {
                equity: whole.equity_curve.clone(),
                timestamp: whole.equity_timestamp.clone(),
            };
            let (summary, trades) = summarize_point(*whole);
            Summary::Run(Box::new(summary), trades_kept.then_some(trades), curve, None)
        }
        Response::WalkforwardResult(whole) => Summary::Answer(Box::new(
            Response::WalkforwardSummary(Box::new(WalkforwardSummaryWire::of(*whole))),
        )),
        other => Summary::Answer(Box::new(other)),
    }
}

/// Hold `summary`'s trades and curve in THIS process under `job`'s id ([`HeldAs`]), and answer the client with the
/// summary on the wire (`RunSummaryDocument::to_wire`), that id written into it (none written, nothing held, without a
/// job).
pub(crate) fn hold_summary(summary: Summary, job: Option<HeldAs<'_>>) -> Response {
    let run = job.map_or("", |job| job.run);
    match summary {
        Summary::Run(mut summary, trades, curve, log) => {
            summary.run = run.to_string();
            let answer = summary.to_wire();
            let points = Arc::new(vec![(*summary, trades)]);
            let curve = log.is_none().then_some(curve).map(Arc::new);
            hold_for(job, points, curve, Arc::default(), log.map(Arc::from));
            Response::RunSummary(Box::new(answer))
        }
        Summary::Answer(answer) => *answer,
    }
}

/// **Answer `Request::Summarized(inner)` in this process**: `run` answers `inner` as the daemon would
/// alone, with the records behind its answer ([`WholeRecords`]), then [`summarize_answer`] and
/// [`hold_summary`] under `job`. An inner request that is none of the two is refused (its frame); `strategies` as
/// [`summary_terms`]'.
pub(crate) fn summarized(
    inner: Request,
    strategies: &vike_strategy::file::scan::StrategyRoots,
    job: Option<HeldAs<'_>>,
    run: impl FnOnce(Request) -> (Response, WholeRecords),
) -> Response {
    match summary_terms(&inner, strategies) {
        Ok(terms) => {
            let (whole, held) = run(inner);
            hold_summary(summarize_answer(whole, held, terms), job)
        }
        Err(refusal) => Response::Refused(refusal.into()),
    }
}

/// **A PROFILE's parameter search, summarized** (`Request::Summarized` around `Request::RunParamscanProfile`, decision
/// 0078's amendment of 2026-11-19, the owner's "do 1-7"): `report`'s rows, best first, each handed to `each` as its
/// summary (its overrides and metric table, `vike_analytics::TradingResultsTable::from_report`) and its own JSON (the
/// whole report's row, the bytes the plain verb answers it in, which the saver writes), one row at a time, so no text
/// of the whole report is ever made; then the search's header (no run named, no row) and the report's JSON with no
/// rows, the tail the saver closes the document with. `each`'s failure (a sandboxed child's pipe) stops the walk.
pub(crate) fn summarize_paramscan(
    mut report: ParamscanReport,
    mut each: impl FnMut(ParamscanRowSummaryDocument, String) -> std::io::Result<()>,
) -> Result<(ParamscanProfileSummaryWire, String), RefusalBacktesthubRun> {
    let encode = |e: serde_json::Error| {
        let why = e.to_string();
        RefusalBacktesthubRun::Unserialized { report: "paramscan report", why }
    };
    let rows = std::mem::take(&mut report.rows);
    let tail = serde_json::to_string(&report).map_err(encode)?;
    // Every point reads one slice: the first row that says anything about it speaks for all of them. Each line its note,
    // a line with no id carried.
    let said = |line: &vike_analytics::record::DataWarning| {
        line.note.clone().unwrap_or_else(|| RefusalBacktesthubLegacy::carry(&line.words))
    };
    let data_warnings = rows
        .iter()
        .filter_map(|row| row.report.as_ref())
        .map(|report| &report.data_warnings)
        .find(|lines| !lines.is_empty())
        .map(|lines| lines.iter().map(said).collect())
        .unwrap_or_default();
    // A summarized row carries its metric table alone: the strategy's failures of every point, together.
    let mut strategy_failures = vike_model::StrategyFailures::default();
    for report in rows.iter().filter_map(|row| row.report.as_ref()) {
        strategy_failures.merge(&report.strategy_failures);
    }
    let total = rows.len();
    for mut row in rows {
        drop_point_trades(&mut row);
        let json = serde_json::to_string(&row).map_err(encode)?;
        each(row_summary(row), json)
            .map_err(|e| RefusalBacktesthubRun::RowNotHandedOn { why: e.to_string() })?;
    }
    // The ranking's name as the whole report spells it (`RankBy` serializes as one string).
    let rank_by = match serde_json::to_value(&report.rank_by) {
        Ok(serde_json::Value::String(name)) => name,
        _ => report.rank_by.label().to_string(),
    };
    let summary = ParamscanProfileSummaryWire {
        run: String::new(),
        saved_run: String::new(),
        total,
        page_size: 0,
        axes: Vec::new(),
        rows: Vec::new(),
        rank_by,
        summary: report.summary,
        account_currency: report.account_currency,
        engine: report.engine,
        strategy_file: report.strategy_file,
        strategy_sha256: report.strategy_sha256,
        strategy_sdk: report.strategy_sdk,
        data_warnings,
        strategy_failures,
        answered_from_saved_run: String::new(),
        overfit: report.overfit,
    };
    Ok((summary, tail))
}

/// **What a saved search keeps of a point** (the owner's word of 2026-12-15): `row` without its closed-trade LIST
/// (`closed_trades.trades`), its statistics and every other key kept. Opening a point runs it again, and the list was
/// nine tenths of a saved search's bytes. A row's metric table reads no trade ([`row_summary`]).
pub(crate) fn drop_point_trades(row: &mut ParamscanRow) {
    if let Some(closed) = row.report.as_mut().and_then(|report| report.closed_trades.as_mut()) {
        closed.trades.clear();
    }
}

/// **A search row as its summary**: its overrides and metric table (`TradingResultsTable::from_report`, which reads the
/// report's statistics, never its trade list). The one spelling of a row's summary, so the rows a saved search's
/// report makes again ([`rows_of_saved`]) are the rows its run answered.
fn row_summary(row: ParamscanRow) -> ParamscanRowSummaryDocument {
    ParamscanRowSummaryDocument {
        report: row.report.as_ref().map(TradingResultsTable::from_report),
        trade_size: row.report.as_ref().and_then(|report| report.trade_size),
        overrides: row.overrides,
        error: row.error,
        score: row.score,
    }
}

/// Hold a summarized profile search's `rows` in THIS process under `job`'s id, for `Request::ReadParamscanRows`, and
/// answer the client with its header and its first page (its rows' names once, [`ParamscanRowsPageWire::of`]). Held
/// even when that page is refused, so its saved run keeps every row.
pub(crate) fn hold_paramscan(
    mut summary: ParamscanProfileSummaryWire,
    rows: Vec<ParamscanRowSummaryDocument>,
    job: Option<HeldAs<'_>>,
) -> Response {
    let first = ParamscanRowsPageWire::of(&rows, 0, PARAMSCAN_ROWS_PAGE_SIZE);
    hold_for(job, Arc::default(), None, Arc::new(rows), None);
    let first = match first {
        Ok(first) => first,
        Err(refusal) => return Response::Refused(refusal.into()),
    };
    summary.run = job.map_or("", |job| job.run).to_string();
    summary.total = first.total;
    summary.page_size = first.page_size;
    summary.axes = first.axes;
    summary.rows = first.rows;
    Response::ParamscanProfileSummary(Box::new(summary))
}

/// **Answer `Request::ReadParamscanRows`** for `at`'s user: page `page` of the rows of the search `at` names
/// ([`find`]), or the refusal.
pub(crate) fn paramscan_rows_page(at: HeldAs<'_>, page: usize, page_size: usize) -> Response {
    match find(at) {
        Some(found) => match ParamscanRowsPageWire::of(&found.rows, page, page_size) {
            Ok(page) => Response::ParamscanRows(page),
            Err(refusal) => Response::Refused(refusal.into()),
        },
        None => unknown(at.run),
    }
}

/// The [`Summary`] a sandboxed child streamed: its last answer, and the trades and curve (or the event log in the
/// curve's place) it sent before it (a single run's; `trades` is `None` for a run whose profile keeps no trade list,
/// which this process reads off the request it sent, [`summary_terms`]). The child's answer names the shape: a run's
/// summary, or an answer with nothing to hold.
///
/// A single run's child sends its summary's DOCUMENT as its answer (`crate::strategy_sandbox::wire::ChildFrame::Summary`),
/// since this process holds and saves the document and answers the client its wire form: `summary`.
pub(crate) fn summary_from_child(
    summary: Option<Box<RunSummaryDocument>>,
    answer: Response,
    trades: Option<Vec<Trade>>,
    curve: RunEquityCurve,
    log: Option<Box<HeldLog>>,
) -> Summary {
    match summary {
        Some(summary) => Summary::Run(summary, trades, curve, log),
        None => Summary::Answer(Box::new(answer)),
    }
}

/// **Answer `Request::ReadTrades`** for `at`'s user: page `page` of the trades of the run `at` names (`point` named a
/// retired Studio scan's point; a single run is point 0), [`find`]'s; refused in words, naming the key, for a run
/// whose profile kept no trade list (decision 0078's amendment of 2026-12-28).
pub(crate) fn trades_page(
    at: HeldAs<'_>,
    point: Option<usize>,
    page: usize,
    page_size: usize,
) -> Response {
    let run = at.run;
    with_point(at, point, |_, trades| match trades {
        Some(trades) => Response::TradesPage(TradesPageWire::of(trades, page, page_size)),
        None => Response::Refused(RefusalBacktesthub::NoTradeList { run: run.to_string() }.into()),
    })
}

/// The whole equity curve of the held single run `at` names ([`held`]), or `None` when no such run is held (or it is a
/// scan, or it is held as its event log: [`held_log`]). What the saver writes into the run it saves
/// (`crate::backtesthub_server::saved_run`).
pub(crate) fn held_curve(at: HeldAs<'_>) -> Option<Arc<RunEquityCurve>> {
    held(at).and_then(|held| held.curve.clone())
}

/// The event log the held single run `at` names is held as in its curve's place ([`HeldLog`]), or `None`. What the
/// saver writes into the run it saves in the curve's place.
pub(crate) fn held_log(at: HeldAs<'_>) -> Option<Arc<HeldLog>> {
    held(at).and_then(|held| held.log.clone())
}

/// The points and rows the held run `at` names holds (a single run's one point with its trades, a profile search's
/// rows), SHARED, not copied: what a run that may be answered from its saved run encodes for the reads after its answer
/// (`crate::backtesthub_server::answer_from_saved`), outside the lock. Empty when no such run is held.
pub(crate) fn held_parts(at: HeldAs<'_>) -> (HeldPoints, Arc<Vec<ParamscanRowSummaryDocument>>) {
    held(at).map(|held| (Arc::clone(&held.points), Arc::clone(&held.rows))).unwrap_or_default()
}

/// **What a summarized single run's saved run keeps for the reads after it** (decision 0078's amendment of
/// 2026-12-15, each fact once): its points' summary DOCUMENTS (`vike_runs::POINTS_SECTION`, msgpack with field names,
/// so a later build reads an earlier one's; protocol 10's decision 3: a document keeps its words, a new run its ids
/// beside them) and point 0's EVERY trade (`vike_runs::TRADES_SECTION`, whose bounded prefix is the run's
/// `trades.json`), where its profile keeps the list: a run that keeps none saves no trade section, which is how a
/// saved run says so (decision 0078's amendment of 2026-12-28, [`points_of_saved`]). A summarized run holds one point.
pub(crate) struct SavedPoints {
    pub(crate) points: Vec<u8>,
    pub(crate) trades: Option<RunTrades>,
}

/// **The [`SavedPoints`] of the held run `at` names** ([`points_saved`]): what its saved run keeps so the reads answer
/// after this process lets the held copy go (`crate::backtesthub_server::saved_run`, which writes them before the
/// manifest). `None` when no such run is held, it holds no point (a search: its rows are made again from its report),
/// or they do not encode (logged: saving never costs the answer).
pub(crate) fn saved_points_of(at: HeldAs<'_>) -> Option<SavedPoints> {
    let (held, run) = (held(at)?, at.run);
    points_saved(&held.points)
        .map_err(|e| tracing::warn!("backtesthub: run {run}'s reads were not saved: {e}"))
        .ok()
        .flatten()
}

/// **[`SavedPoints`] over `points`**: [`saved_points_of`]'s, and a library answer's copy's
/// (`crate::backtesthub_server::answer_from_saved`). `Ok(None)` when there is no point.
pub(crate) fn points_saved(points: &[HeldPoint]) -> Result<Option<SavedPoints>, String> {
    let Some((_, trades)) = points.first() else { return Ok(None) };
    let documents: Vec<&RunSummaryDocument> = points.iter().map(|(document, _)| document).collect();
    let points = rmp_serde::to_vec_named(&documents).map_err(|e| e.to_string())?;
    let schema = vike_runs::TRADES_SCHEMA;
    let trades = trades.as_ref().map(|trades| RunTrades {
        schema,
        trades: trades.clone(),
        source_len: trades.len(),
    });
    Ok(Some(SavedPoints { points, trades }))
}

/// **The points the saved run in `dir` keeps** ([`SavedPoints`]): each summary document, point 0 with every trade of
/// `vike_runs::TRADES_SECTION`, or `None` when the run keeps no such section (its profile kept no trade list; a run
/// saved before 2026-12-28 always kept one). Empty for a run that keeps no point.
pub(crate) fn points_of_saved(dir: &Path) -> Result<Vec<HeldPoint>, String> {
    let documents: Vec<RunSummaryDocument> =
        match vike_runs::read_section(dir, vike_runs::POINTS_SECTION) {
            Ok(bytes) => rmp_serde::from_slice(&bytes).map_err(|e| e.to_string())?,
            Err(RunReadError::Missing { .. }) => return Ok(Vec::new()),
            Err(e) => return Err(e.to_string()),
        };
    let trades = match vike_runs::read_section(dir, vike_runs::TRADES_SECTION) {
        Ok(bytes) => {
            Some(serde_json::from_slice::<RunTrades>(&bytes).map_err(|e| e.to_string())?.trades)
        }
        Err(RunReadError::Missing { .. }) => None,
        Err(e) => return Err(e.to_string()),
    };
    // Point 0's are the section's; any point after it lists none, as it always read.
    let mut first = Some(trades);
    Ok(documents
        .into_iter()
        .map(|document| (document, first.take().unwrap_or(Some(Vec::new()))))
        .collect())
}

/// **The rows of the saved profile SEARCH in `dir`**, made again from its report (`vike_runs::REPORT_SECTION`, the rows
/// written as they arrived) as [`summarize_paramscan`] made them ([`row_summary`]): a saved search keeps no copy of
/// its rows (decision 0078's amendment of 2026-12-15). Empty for a run that is no summarized search.
pub(crate) fn rows_of_saved(dir: &Path) -> Result<Vec<ParamscanRowSummaryDocument>, String> {
    let manifest = vike_runs::read_manifest(dir).map_err(|e| e.to_string())?;
    if manifest.detail.get("protocol").and_then(serde_json::Value::as_str) != Some("paramscan") {
        return Ok(Vec::new());
    }
    let report = match vike_runs::read_section(dir, vike_runs::REPORT_SECTION) {
        Ok(report) => report,
        // A plain search keeps its answer, not a report written row by row: no rows were held for its reads.
        Err(RunReadError::Missing { .. }) => return Ok(Vec::new()),
        Err(e) => return Err(e.to_string()),
    };
    let text = std::str::from_utf8(&report).map_err(|e| e.to_string())?;
    let report: ParamscanReport =
        vike_backtesthub_client::json_nan::read(text).map_err(|e| e.to_string())?;
    Ok(report.rows.into_iter().map(row_summary).collect())
}

/// **Answer a result read for `user`** (`Request::ReadTrades`, `ReadPoint`, `ReadParamscanRows`, `ReadCurve`), by the
/// run's id, from `held`, its daemon's memory, or the run saved under `runs_root` ([`find`]); a curve rebuilt through
/// `rebuild` where the run keeps its event log. `None` for any other request, which is answered elsewhere.
pub(crate) fn read<'a>(
    request: &'a Request,
    held: &'a HeldRuns,
    user: &'a str,
    runs_root: &'a Path,
    rebuild: &CurveRebuild<'_>,
) -> Option<Response> {
    let at = |run: &'a String| HeldAs { held, runs_root, run, user };
    Some(match request {
        Request::ReadTrades { run, point, page, page_size } => {
            trades_page(at(run), *point, *page, *page_size)
        }
        Request::ReadParamscanRows { run, page, page_size } => {
            paramscan_rows_page(at(run), *page, *page_size)
        }
        Request::ReadCurve { run, page, page_size } => {
            curve_page(at(run), *page, *page_size, Some(rebuild))
        }
        _ => return None,
    })
}

/// **The run `at` names, as its user's reads read it**: the copy its daemon holds, else the FINISHED run saved under its
/// runs root by that id ([`saved`]), held for the pages after it. `None`: no such run of this user's.
fn find(at: HeldAs<'_>) -> Option<Arc<HeldRun>> {
    let cached =
        at.held.lock().iter().rev().find(|held| held.is(at) && held.user == at.user).cloned();
    cached.or_else(|| saved(at).map(|run| hold(at.held, run)))
}

/// The saved run `at` names as a held one for its user ([`find`] when memory holds no copy): its points
/// ([`points_of_saved`]) or a search's rows ([`rows_of_saved`]) and its whole curve or event log ([`held_of_saved`]).
/// `None`, said in the log, for an id that is no finished run there, another user's run
/// (`crate::backtesthub_server::jobs::run_is_users`), or a run that keeps nothing a read pages (saved unsummarized).
fn saved(at: HeldAs<'_>) -> Option<HeldRun> {
    let HeldAs { runs_root, run, user, .. } = at;
    let dir = vike_runs::finished_run_dir(runs_root, run)
        .map_err(|e| tracing::debug!("backtesthub: no saved run {run} to read: {e}"))
        .ok()?;
    if !crate::backtesthub_server::jobs::run_is_users(&dir, user) {
        tracing::info!("backtesthub: a read of run {run} by another user than its own was refused");
        return None;
    }
    let read = points_of_saved(&dir).and_then(|points| {
        let rows = if points.is_empty() { rows_of_saved(&dir)? } else { Vec::new() };
        Ok((points, rows))
    });
    let (points, rows) = match read {
        Ok(read) => read,
        Err(e) => {
            tracing::warn!("backtesthub: saved run {run}'s reads do not read: {e}");
            return None;
        }
    };
    let (curve, log) = held_of_saved(&dir);
    if points.is_empty() && rows.is_empty() && curve.is_none() && log.is_none() {
        return None;
    }
    let (root, run, user) = (runs_root.into(), run.into(), user.into());
    let (points, rows) = (Arc::new(points), Arc::new(rows));
    Some(HeldRun { root, run, user, points, curve, rows, log })
}

/// **The one refusal of a read whose run is not the reader's to read**: never a run, another user's, one nothing saved
/// that this process no longer holds, one saved with nothing to read. One text for all, so an id learns nothing.
fn unknown(run: &str) -> Response {
    Response::Refused(
        RefusalBacktesthub::UnknownRun { run: run.to_string(), held: HELD_RUNS }.into(),
    )
}

/// The whole curve the FINISHED saved run in `dir` keeps, to hold: its `vike_runs::EQUITY_CURVE_SECTION`, or its
/// `vike_runs::EQUITY_LOG_SECTION` with its recipe and config as the [`HeldLog`] the curve is rebuilt from at its
/// first page, as a fresh `.rs` run's is held. `(None, None)` for a run that keeps neither readably (a scan, a
/// search).
pub(crate) fn held_of_saved(dir: &Path) -> (Option<Arc<RunEquityCurve>>, Option<Arc<HeldLog>>) {
    if let Ok(curve) = vike_runs::read_equity_curve(dir) {
        return (Some(Arc::new(curve)), None);
    }
    let log = || -> Option<HeldLog> {
        let events = vike_runs::read_equity_log(dir).ok()?;
        let manifest = vike_runs::read_manifest(dir).ok()?;
        let recipe =
            crate::backtesthub_server::saved_run::saved_recipe(dir, &manifest.detail).ok()?;
        let profile = vike_runs::read_config_toml(dir).ok()?;
        Some(HeldLog::new(profile, EquityLog { recipe, events }))
    };
    (None, log().map(Arc::new))
}

/// **A summarized answer from a saved run, held again** (decision 0078's amendment of 2026-11-20): `answer` (its held
/// names blank) held under `held`, the saved run's own id and the asking user, with the `points` and `rows` it held
/// when it ran, as [`hold_summary`] and [`hold_paramscan`] hold them, so the reads after it page what they paged then,
/// by the id the saved run keeps them under. A single run holds `whole`, the saved run's curve or event log
/// ([`held_of_saved`]), as a fresh run holds its own. Any other answer goes back as it is.
pub(crate) fn hold_again(
    answer: Response,
    mut points: Vec<HeldPoint>,
    rows: Vec<ParamscanRowSummaryDocument>,
    whole: (Option<Arc<RunEquityCurve>>, Option<Arc<HeldLog>>),
    held: HeldAs<'_>,
) -> Response {
    for (summary, _) in &mut points {
        summary.run = held.run.to_string();
    }
    match answer {
        Response::RunSummary(mut summary) => {
            summary.run = held.run.to_string();
            summary.saved_run = held.run.to_string();
            let (curve, log) = whole;
            hold_for(Some(held), Arc::new(points), curve, Arc::default(), log);
            Response::RunSummary(summary)
        }
        Response::ParamscanProfileSummary(mut search) => {
            search.saved_run = held.run.to_string();
            hold_paramscan(*search, rows, Some(held))
        }
        other => other,
    }
}

/// What [`curve_page`] rebuilds a saved bar run's curve with when the run keeps its event log in the curve's place:
/// the daemon's store, whose bars the rebuild reads, and the daemon's own build (`super::backtesthub_server::StudyDirs`).
pub(crate) struct CurveRebuild<'a> {
    pub(crate) store: &'a Arc<dyn HistoryStore + Send + Sync>,
    pub(crate) build: Option<&'a str>,
}

/// **Answer `Request::ReadCurve`** for `at`'s user: page `page` of the whole equity curve of the single run `at` names,
/// [`find`]'s: its curve, or rebuilt once through `rebuild` from the event log it keeps in the curve's place
/// ([`HeldLog::curve`], `vike_backtest::run::equity_log::rebuild_curve`, which refuses rather than answer a curve from
/// changed data), else the refusal in words.
pub(crate) fn curve_page(
    at: HeldAs<'_>,
    page: usize,
    page_size: usize,
    rebuild: Option<&CurveRebuild<'_>>,
) -> Response {
    let run = at.run;
    let Some(found) = find(at) else { return unknown(run) };
    let curve = match (&found.curve, &found.log) {
        (Some(curve), _) => Ok(Arc::clone(curve)),
        (None, Some(log)) => log.curve(rebuild),
        (None, None) => Err(RefusalBacktesthubCurve::ScanOrSearch),
    };
    match curve {
        Ok(curve) => {
            Response::CurvePage(CurvePageWire::of(&curve.equity, &curve.timestamp, page, page_size))
        }
        Err(why) => {
            Response::Refused(RefusalBacktesthub::NoCurve { run: run.to_string(), why }.into())
        }
    }
}

/// `answer` over point `point` of the run `at` names, of its user's ([`find`]; `None`: the run's first and, for a single
/// run, only point), or the refusal when there is no such run of this user's or no such point.
fn with_point(
    at: HeldAs<'_>,
    point: Option<usize>,
    answer: impl FnOnce(&RunSummaryDocument, Option<&[Trade]>) -> Response,
) -> Response {
    let run = at.run;
    let Some(found) = find(at) else { return unknown(run) };
    let index = point.unwrap_or(0);
    match found.points.get(index) {
        Some((summary, trades)) => answer(summary, trades.as_deref()),
        None => {
            let (run, points) = (run.to_string(), found.points.len());
            Response::Refused(RefusalBacktesthub::NoPoint { run, points, index }.into())
        }
    }
}

#[path = "run_summary_tests.rs"]
#[cfg(test)]
mod run_summary_tests;
