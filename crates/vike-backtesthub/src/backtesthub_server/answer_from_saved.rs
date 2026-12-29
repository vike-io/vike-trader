//! **An IDENTICAL backtest answered from the run it saved** (decision 0078's amendment of 2026-11-20, the owner's "do"):
//! before a run request is run, this daemon computes its INPUT KEY ([`reusable`]); a FINISHED saved run with that key
//! whose recorded reads still hold answers it at once ([`answer`]), in the shape the request asks (a summary or the
//! whole report), saying so: a summary's `answered_from_saved_run`, a whole report's own
//! (`vike_backtesthub_client::report::ReportWire::answered_from_saved_run`, its document's last key).
//! Otherwise the request runs as it always did, and the run it saves keeps its key, the witness of every read it made
//! and its answer's FORM ([`Reusable::kept`], [`keep_into`]; `vike_runs::KEPT_SECTION`): the answer's parts are the
//! run's own sections, kept once (decision 0078's amendment of 2026-12-15), and a hit makes the answer from them
//! ([`kept_answer`]), byte for byte the answer kept before.
//!
//! **The key** is the sha256 of, and only of:
//! - the PROGRAM a sandboxed child runs, by the sha256 of its bytes ([`AnswersFromSaved`], `StudyDirs::answers_from_saved`:
//!   hashed once when the daemon starts, the program this executable is, so the engine, the simulator, the commission tables
//!   and every setting compiled in; a build line is no proof of the code, an incremental rebuild keeps it). The file is
//!   looked at again at every request, and once it changed on disk (a deploy, a rebuild) nothing more is keyed until the
//!   daemon restarts on it. Beside it, the daemon's commit (`StudyDirs::build`, a plain input) and the datahub its reads
//!   go to, as a FRESH dial's `Welcome` states it ([`datahub_identity`]: its `build=` entry, the sha256 of the program
//!   it runs; a datahub older than that entry, or still hashing at its start, by its advertised features);
//! - the strategy file's sha256 and the sha256 of its BUILT ARTIFACT (`sdk-N/<folder>/<sha256>.so`): the artifact is
//!   named by the text, so a new toolchain or SDK revision builds other bytes under the same name;
//! - the model texts its `type = "model"` keys read (`crate::strategy_sandbox::model_texts_of`);
//! - the REQUEST itself: the PARSED profile (its window, its run sections, `[strategy]` and its `sdk`, `[data]`,
//!   `[paramscan]` grid), the rank and search method, whether it is summarized. The profile is keyed as its TOML table,
//!   every key in order and its top-level `name` taken out ([`parsed_profile`], u20 of the research-cloud plan), never
//!   as the text a client wrote: two texts that parse to one profile (another spacing, key order, comments or name)
//!   are one key, whoever wrote them (the CLI, an MCP agent, the Studio). A text that does not parse is keyed as sent.
//!
//! So a report's SHAPE moves the key with it: a tick run's curve sampling and its `returns_interval_ms` (decision
//! 0078's amendment of 2026-11-20 on the curve kept by time) are the build's rule and the profile's
//! `report.equity_sample_every` / `run.seed_bar_interval_ms`, and a tick report from before that amendment never
//! answers one after it.
//!
//! **The data is checked, not keyed**: a `.rs` file's reads are known only once it ran, so the saved run keeps every
//! read its relay answered with that read's witness (`crate::strategy_sandbox::witness`: the store's day stamps of a bar
//! or tick read, the hash of any other answer, the kept instrument lists among them), and a hit asks the store again
//! (`witness::still_holds`). A run that read a window reaching today, a provisional day, an unstamped series or a read
//! the store refused keeps no key at all.
//!
//! **Left out of the key, and why:** the settings rows (decision 0111: none has an environment layer;
//! `preferences.sweep_threads` changes no byte of an answer, the paramscan determinism pin; `policy.*` guards the edge
//! surfaces only; the cache sizes and floors change no answer); the strategies folder's path and the runs root (the
//! file is keyed by its text, a model by its text); the client and its connection; the time of the request, beyond the
//! window rule (a closed window over pinned days answers the same tomorrow).
//!
//! **Never answered from a saved run** (each runs as before, and is saved as before):
//! - a request asked FRESH (`Request::Fresh`: `vike-trader backtest run --fresh`, the MCP tools' `fresh`, the Studio's
//!   Recompute): it does none of this module's work (no artifact hash, no datahub dial, no day stamps), and its run is
//!   saved with no key;
//! - a request whose WINDOW reaches today's UTC day ([`reaches_today`], read off the request before anything is hashed;
//!   a read that reaches it is refused its witness too);
//! - a strategy that is not a `.rs` FILE run in a sandboxed child (a `.rhai` file, a Studio's draft among them). A
//!   `.rhai` file's identity is not whole yet: its run binds the user's OWN indicators (`StudyDirs::indicators`),
//!   which no key holds, so one text answers two users differently; its reads are witnessed only where it runs in
//!   the child (`crate::strategy_sandbox`'s `rhai_in_child`: Linux and a build handed in), else this process reads
//!   the store with no relay; and [`nondeterministic`]'s words are Rust's. Keying one needs all three;
//! - a `[[mounts]]` PORTFOLIO (`runs_mounts`): the key hashes one strategy text and one artifact, so keying a portfolio
//!   on one of its files would answer a changed other mount with a stale run;
//! - a strategy whose CODE names a source of nondeterminism ([`nondeterministic`]: the wall clock, a random number,
//!   a hash map's per-process order, a thread): run twice it may answer twice differently, and a saved answer would
//!   hide that;
//! - a request that is no profile run (`vike_backtesthub_client::proto::may_answer_from_saved`; a profile's WHOLE report
//!   is answered from a saved run, up to [`KEPT_ANSWER_MAX_BYTES`]), a daemon that saves no run or answers nothing so (a test server, a
//!   child: `StudyDirs::answers_from_saved` is `None`), a daemon whose program changed on disk or whose datahub does not
//!   answer;
//! - a run whose reads with no day stamps pass `crate::strategy_sandbox::witness::HASHED_MAX_BYTES` (a big depth or
//!   chain run: its hashing stops there), whose answer is over [`KEPT_ANSWER_MAX_BYTES`] (a search's whole report can be
//!   gigabytes), whose saved
//!   report names another strategy text than the one keyed (the file changed under the request), or whose held
//!   points did not survive to be kept;
//! - a sweep is one request: it is answered from a saved run only when the WHOLE request is identical, and no saved
//!   point is ever mixed into a running sweep.
//!
//! **The lookup parses one manifest, not the runs root**: the keyed runs are found in the runs root's in-memory index
//! (`vike_runs::keyed_runs_indexed`, one hash lookup in the index `ListRuns` and the retention read too; [`warm`] builds
//! it when the daemon starts), which parses a manifest once and sees every run saved or removed since, by any program;
//! the one candidate's manifest is read again and must still carry the key. A hit HOLDS the saved run's
//! whole curve (or the event log it is rebuilt from) as a fresh run's is held, so its pages outlive the saved run; a
//! single run whose curve is gone under its lookup (the retention ran on another connection) is a miss.
//!
//! A saved run written before this module keeps no key and is never a hit; it reads as it always did. A run the
//! retention removed is gone, and so is its answer. Nothing here keeps market data: a witness is a stamp or a hash.
//!
//! **An UNTOUCHED library file's answer is SHARED by every named user** (decision 0078's amendment of 2026-12-11, (э)
//! of the research-cloud plan): the key names no folder, so a run of the library's own `vendor/vike-strategies/<file>`
//! (`crate::strategy_sandbox::RustRun::library`: the user's folder holds no file by that name, and the library file
//! is the text read; its params name no model) is one key for everyone. Its root is `StudyDirs::library_runs`
//! (`<project>/users/.library/runs/runs.db`, set for a NAMED user alone: `local`, an own install's one user, shares nothing).
//! - **Kept:** the run is saved in the user's own runs as any run is, then COPIED into the library's runs
//!   ([`share`]), under the same free-space floor and the same retention as a user's runs. A keyed run is saved only
//!   after a miss, so the library holds ONE answer per key, whoever ran it first, until that answer no longer holds
//!   (its data moved): the next run of the key is then shared again, and the newest answers.
//! - **Answered for anyone:** a lookup reads the user's own runs first, then the library's. A library answer is
//!   copied into the run the asking user's job opened ([`answer`]), so it is the user's own saved run from then
//!   on: their listing shows it, their reads and their next identical run go by their own id, and it costs no run.
//! - **Nothing of who ran it first** ([`copy_answer`]): a copy is a fresh run id, its points re-encoded with no run id
//!   in them, its profile written as parsed (no comment, no name), no job record, no cost, no script output; a
//!   summary's copy names no profile and carries no report either. A whole report names its profile, so it answers
//!   only the same name, as any hit does. A user's own copy of a library file, edited or not, is never shared.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use vike_backtest::run::profile::ProfileBacktest;
use vike_backtesthub_client::document::{
    ParamscanProfileSummaryDocument, ParamscanRowSummaryDocument, RunSummaryDocument,
    WalkforwardSummaryDocument, stored_ids,
};
use vike_backtesthub_client::proto::{Request, Response, may_answer_from_saved};
use vike_backtesthub_client::report::{BacktestReportWire, ReportKindWire, ReportWire};
use vike_data::HistoryStore;
use vike_hub_protocol::hash::sha256_hex;
use vike_model::Clock;
use vike_model::time::clock::WALL_CLOCK_READERS;
use vike_runs::{InputKey, RunReadError, Sha256};

use super::StudyDirs;
use crate::run_summary::table_words;
use crate::strategy_sandbox::RustRun;
use crate::strategy_sandbox::witness::{ReadWitnesses, WitnessedRead, still_holds};

/// The key under a saved run's `detail` that names its `vike_runs::KEPT_SECTION`: the section's FNV-1a 64 and length.
pub(crate) const KEPT_ANSWER_KEY: &str = "kept_answer";

/// The input key's own format: a change to what the key hashes moves it, so no older key is ever equal to a newer one.
/// 3: the profile is keyed as parsed ([`parsed_profile`]), no longer as its text.
const KEY_FORMAT: u32 = 3;

/// The most bytes a whole report kept to answer again may take as its text (a search's whole report can be gigabytes); a
/// run whose answer passes it is saved as before and answers no request again.
pub(crate) const KEPT_ANSWER_MAX_BYTES: usize = 64 << 20;

/// What a strategy's code may name that makes two runs of it answer differently, as whole identifiers ([`nondeterministic`]).
///
/// ⚠ A residual no word marks: a pointer cast to an integer with `as` (`&x as *const _ as usize`) reads an address,
/// which differs per process, and a text scan cannot tell that cast from arithmetic. `addr` and `expose_provenance` are
/// caught; the bare cast is not.
///
/// The SDK's own clock (`vike_model::time::clock`, re-exported to every strategy) is not listed here: its names are
/// `vike_model::time::clock::WALL_CLOCK_READERS`, which [`nondeterministic`] reads beside this list, so a clock
/// function added to the SDK is caught without an edit here.
const NONDETERMINISTIC: &[&str] = &[
    // The standard library's wall clock.
    "SystemTime",
    "Instant",
    "UNIX_EPOCH",
    // A hash map's iteration order is random per process.
    "HashMap",
    "HashSet",
    "RandomState",
    // Random numbers.
    "rand",
    "random",
    "thread_rng",
    "OsRng",
    "getrandom",
    "fastrand",
    // The SDK's order-id generator draws its session from the OS (`vike_model::OrderClientIdGenerator::new`, `new_v2`).
    "OrderClientIdGenerator",
    // Threads, whose interleaving is not fixed, and the machine they run on.
    "spawn",
    "spawn_scoped",
    "spawn_unchecked",
    "available_parallelism",
    "rayon",
    // The process itself (`std::process::id()`) and an address read as a number.
    "process",
    "addr",
    "expose_provenance",
];

/// What a strategy's code may name as the START of an identifier with the same effect: the CPU's cycle counter and
/// random-number instructions (`_rdtsc`, `_rdrand64_step`, `_rdseed32_step`).
const NONDETERMINISTIC_PREFIXES: &[&str] = &["_rdtsc", "_rdrand", "_rdseed"];

/// **What this daemon answers identical requests from its saved runs WITH** (`StudyDirs::answers_from_saved`; `None`:
/// it answers nothing so and keys nothing, every test server's and the sandboxed child's): the program a sandboxed child
/// runs, hashed once, and the datahub its reads go to. `crate::backtest_cli`'s `--addr` arm builds it when the daemon
/// starts ([`Self::of_running_program`]).
#[derive(Clone)]
pub struct AnswersFromSaved {
    executable: Arc<Executable>,
    /// The datahub's description of itself, asked at every request (`None`: it did not answer, so nothing is keyed);
    /// absent for a daemon over a store that is no datahub (a test's).
    datahub: Option<Arc<dyn Fn() -> Option<String> + Send + Sync>>,
}

impl std::fmt::Debug for AnswersFromSaved {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnswersFromSaved")
            .field("executable", &self.executable.path)
            .field("sha256", &self.executable.sha256)
            .finish_non_exhaustive()
    }
}

/// A program file: its path, the sha256 of its bytes and the length and modification time they were read at.
#[derive(Debug)]
struct Executable {
    path: PathBuf,
    sha256: String,
    stamp: (u64, Option<std::time::SystemTime>),
    /// Whether the change of the file on disk was said already.
    changed_said: AtomicBool,
}

/// The programs hashed in this process, by path: a second daemon (a test's) over the same program hashes nothing again
/// while the file is as it was.
static HASHED: Mutex<BTreeMap<PathBuf, Arc<Executable>>> = Mutex::new(BTreeMap::new());

impl AnswersFromSaved {
    /// For the program this process's sandboxed children run (`crate::strategy_sandbox`'s `program`: this executable),
    /// its reads going to the datahub `datahub` describes. `None` (logged) when the program cannot be read.
    pub fn of_running_program(
        datahub: Option<Arc<dyn Fn() -> Option<String> + Send + Sync>>,
    ) -> Option<Self> {
        let program = crate::strategy_sandbox::program().ok()?;
        Self::of_program(&program, datahub)
    }

    /// [`Self::of_running_program`] for the program at `program`.
    pub fn of_program(
        program: &Path,
        datahub: Option<Arc<dyn Fn() -> Option<String> + Send + Sync>>,
    ) -> Option<Self> {
        let stamp = stamp_of(program)?;
        let mut hashed = HASHED.lock().unwrap_or_else(PoisonError::into_inner);
        let executable = match hashed.get(program).filter(|known| known.stamp == stamp) {
            Some(known) => Arc::clone(known),
            None => {
                let sha256 = match vike_hub_protocol::hash::sha256_hex_of_file(program) {
                    Ok(sha256) => sha256,
                    Err(e) => {
                        tracing::warn!(
                            "backtesthub: {} could not be read ({e}), so no run is answered from a saved run",
                            program.display()
                        );
                        return None;
                    }
                };
                tracing::info!(
                    "backtesthub: identical runs are answered from saved runs of program {} (sha256 {sha256})",
                    program.display()
                );
                let path = program.to_path_buf();
                let known = Arc::new(Executable {
                    path: path.clone(),
                    sha256,
                    stamp,
                    changed_said: AtomicBool::new(false),
                });
                hashed.insert(path, Arc::clone(&known));
                known
            }
        };
        Some(Self { executable, datahub })
    }

    /// The daemon's part of an input key now: the program's sha256 while its file is as it was hashed, the daemon's
    /// commit `build`, the datahub's description. `None` once the program changed on disk (said once, at `warn`), or
    /// when the datahub does not answer.
    fn identity(&self, build: Option<&str>) -> Option<String> {
        let executable = &self.executable;
        if stamp_of(&executable.path) != Some(executable.stamp) {
            if !executable.changed_said.swap(true, Ordering::Relaxed) {
                tracing::warn!(
                    "backtesthub: {} changed on disk since this daemon started, so no run is answered from a saved \
                     run until it restarts on it",
                    executable.path.display()
                );
            }
            return None;
        }
        let datahub = match &self.datahub {
            Some(describe) => describe()?,
            None => "none".to_string(),
        };
        Some(format!(
            "program {}\nbuild {}\ndatahub {datahub}",
            executable.sha256,
            build.unwrap_or("none")
        ))
    }
}

/// A file's length and modification time: what tells a file rewritten under its name.
fn stamp_of(path: &Path) -> Option<(u64, Option<std::time::SystemTime>)> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.len(), meta.modified().ok()))
}

/// A request this daemon may answer from a saved run, keyed BEFORE it runs, and the reads its relay records as it runs.
pub(crate) struct Reusable {
    key: InputKey,
    /// A profile request's `name` (its `None`: unnamed), which the key leaves out; `None` for a request with no profile.
    name: Option<Option<String>>,
    /// The strategy text the key names: a run whose report names another one keeps nothing.
    strategy_sha256: Sha256,
    /// The library's runs the answer is shared under and looked up in: an untouched library file's run alone.
    shared: Option<Shared>,
    pub(crate) reads: ReadWitnesses,
}

/// The library's runs root (`StudyDirs::library_runs`) and the retention applied to it, a user's own made for it.
#[derive(Debug, Clone)]
pub(crate) struct Shared {
    root: PathBuf,
    retention: Option<vike_runs::RunRetention>,
}

/// What a run keeps to answer again, handed to the saver (`super::saved_run`'s `SavedRunStart`).
#[derive(Debug)]
pub(crate) struct Kept {
    key: InputKey,
    strategy_sha256: Sha256,
    bytes: Vec<u8>,
    /// Where the saved run is shared ([`share`]), when it is; its free-space floor asked once it answered.
    shared: Option<Shared>,
}

impl Kept {
    /// The bytes of `vike_runs::KEPT_SECTION`.
    pub(super) fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

/// `vike_runs::KEPT_SECTION`'s document (msgpack with field names, so a later build reads an earlier one's): every read
/// the run made, with its witness, and the answer's FORM, its parts named in the run's other sections and never copied
/// (decision 0078's amendment of 2026-12-15). [`kept_answer`] makes the [`KeptAnswer`] a hit answers from.
#[derive(Serialize, Deserialize)]
struct KeptStored {
    /// Every read the run made, with its witness.
    reads: Vec<WitnessedRead>,
    answer: KeptForm,
}

/// **How a kept answer is made from its run** ([`KeptStored::answer`], [`kept_answer`]).
#[derive(Serialize, Deserialize)]
enum KeptForm {
    /// A whole report: the run's answer (`vike_runs::ANSWER_SECTION`), a single backtest's forecasts put back
    /// (`super::saved_run::whole_single_text`).
    Report,
    ParamscanReport,
    WalkforwardReport,
    CombinatorialWalkforwardReport,
    PermutationReport,
    /// A summarized single run's summary: its point 0 (`vike_runs::POINTS_SECTION`), its held run's name and its saved
    /// run's id blank.
    RunSummary,
    /// A summarized walk's own document, kept whole: its thinned curve's times are in no other section.
    WalkforwardSummary(Box<WalkforwardSummaryDocument>),
    /// A summarized search's header and first page, kept whole; its rows are made again from its report
    /// (`crate::run_summary::rows_of_saved`).
    ParamscanProfileSummary(Box<ParamscanProfileSummaryDocument>),
}

/// **A kept answer, made from its run** ([`kept_answer`]): what an identical request is answered and its reads paged
/// from, the parts in the order the kept answer held them before it was made from sections.
#[derive(Serialize)]
struct KeptAnswer {
    reads: Vec<WitnessedRead>,
    /// The answer as its client got it, its held run's name and its saved run's id blank, a summary as its document.
    answer: KeptReply<'static>,
    /// A summarized single run's one point with its trades (`None`: its profile kept no trade list): what
    /// `Request::ReadTrades` pages after it.
    points: Vec<crate::run_summary::HeldPoint>,
    /// A summarized profile search's rows: what `Request::ReadParamscanRows` pages.
    rows: Vec<ParamscanRowSummaryDocument>,
}

/// **A reusable answer as a hit answers it** (backtesthub protocol 10's decision 3): a whole report as its document's
/// text (`vike_backtesthub_client::report::ReportWire::whole_text`), a summary as its DOCUMENT (its words, a new run's
/// ids beside them, `vike_backtesthub_client::document`). Answered as its wire reply ([`Self::reply`]).
#[derive(Serialize)]
enum KeptReply<'a> {
    Report(Cow<'a, str>),
    ParamscanReport(Cow<'a, str>),
    WalkforwardReport(Cow<'a, str>),
    CombinatorialWalkforwardReport(Cow<'a, str>),
    PermutationReport(Cow<'a, str>),
    RunSummary(Box<RunSummaryDocument>),
    WalkforwardSummary(Box<WalkforwardSummaryDocument>),
    ParamscanProfileSummary(Box<ParamscanProfileSummaryDocument>),
}

impl KeptForm {
    /// `response` as it is kept, `points` the run's held ones (a single run's summary is kept only while its held point
    /// survives: its saved run keeps it), or why it is not kept. A whole report is kept up to
    /// [`KEPT_ANSWER_MAX_BYTES`] of text, its text being the run's answer.
    fn of(
        response: &Response,
        points: &[crate::run_summary::HeldPoint],
    ) -> Result<Self, &'static str> {
        // A whole report's text measured as it is made, refused once it passes the cap: a search's whole report can be
        // gigabytes, and it stops being made there.
        let whole = |report: &ReportWire, form: KeptForm| {
            // not-a-refusal: a reason for the daemon's log (`Reusable::kept`), never a person's
            report
                .write_whole_text(Capped(0))
                .map_err(|_| "its answer is over the kept answer's cap")?;
            Ok(form)
        };
        match response {
            Response::Report(report) => whole(report, KeptForm::Report),
            Response::ParamscanReport(report) => whole(report, KeptForm::ParamscanReport),
            Response::WalkforwardReport(report) => whole(report, KeptForm::WalkforwardReport),
            Response::CombinatorialWalkforwardReport(report) => {
                whole(report, KeptForm::CombinatorialWalkforwardReport)
            }
            Response::PermutationReport(report) => whole(report, KeptForm::PermutationReport),
            Response::RunSummary(_) => match points {
                [_] => Ok(KeptForm::RunSummary),
                // not-a-refusal: a reason for the daemon's log (`Reusable::kept`), never a person's
                _ => Err("its held run is gone"),
            },
            // A note in the screens' table's words, which render it back to its producer's (decision 0319's gate); a
            // carried line in its own.
            Response::WalkforwardSummary(walk) => {
                let mut document = walk.to_document(&table_words);
                if let (Some(kept), Some(sent)) = (document.cost_model.as_mut(), &walk.cost_model) {
                    kept.not_modelled_says = stored_ids(&sent.not_modelled);
                }
                Ok(KeptForm::WalkforwardSummary(Box::new(document)))
            }
            Response::ParamscanProfileSummary(search) => {
                let mut document = search.to_document(&table_words);
                document.data_warnings_says = stored_ids(&search.data_warnings);
                document.run.clear();
                document.saved_run.clear();
                Ok(KeptForm::ParamscanProfileSummary(Box::new(document)))
            }
            // not-a-refusal: a reason for the daemon's log (`Reusable::kept`), never a person's
            _ => Err("its answer is no reusable reply"),
        }
    }
}

/// **The kept answer of the saved run in `dir`, made from its sections** (decision 0078's amendment of 2026-12-15):
/// `stored`'s reads, the answer its form names (the run's answer text, a single backtest's forecasts put back, or its
/// point 0's summary with its held names blank, or the summary document kept whole), the run's points
/// (`crate::run_summary::points_of_saved`) and a search's rows (`crate::run_summary::rows_of_saved`): byte for byte the
/// kept answer a run kept before.
fn kept_answer(dir: &Path, stored: KeptStored) -> Result<KeptAnswer, String> {
    let KeptStored { reads, answer } = stored;
    let text = || -> Result<Cow<'static, str>, String> {
        let bytes =
            vike_runs::read_section(dir, vike_runs::ANSWER_SECTION).map_err(|e| e.to_string())?;
        String::from_utf8(bytes).map(Cow::Owned).map_err(|e| e.to_string())
    };
    let points = match answer {
        KeptForm::RunSummary => crate::run_summary::points_of_saved(dir)?,
        _ => Vec::new(),
    };
    let rows = match answer {
        KeptForm::ParamscanProfileSummary(_) => crate::run_summary::rows_of_saved(dir)?,
        _ => Vec::new(),
    };
    let answer = match answer {
        KeptForm::Report => {
            let forecasts = match vike_runs::read_section(dir, vike_runs::FORECASTS_SECTION) {
                Ok(bytes) => Some(serde_json::from_slice(&bytes).map_err(|e| e.to_string())?),
                Err(RunReadError::Missing { .. }) => None,
                Err(e) => return Err(e.to_string()),
            };
            let whole = super::saved_run::whole_single_text(&text()?, forecasts.as_ref())?;
            KeptReply::Report(Cow::Owned(whole))
        }
        KeptForm::ParamscanReport => KeptReply::ParamscanReport(text()?),
        KeptForm::WalkforwardReport => KeptReply::WalkforwardReport(text()?),
        KeptForm::CombinatorialWalkforwardReport => {
            KeptReply::CombinatorialWalkforwardReport(text()?)
        }
        KeptForm::PermutationReport => KeptReply::PermutationReport(text()?),
        KeptForm::RunSummary => {
            let [(point, _)] = points.as_slice() else {
                // not-a-refusal: a reason for the daemon's log (a miss), never a person's
                return Err(format!("it keeps {} points, and its summary is one", points.len()));
            };
            let mut summary = point.clone();
            summary.run.clear();
            summary.saved_run.clear();
            KeptReply::RunSummary(Box::new(summary))
        }
        KeptForm::WalkforwardSummary(walk) => KeptReply::WalkforwardSummary(walk),
        KeptForm::ParamscanProfileSummary(search) => KeptReply::ParamscanProfileSummary(search),
    };
    Ok(KeptAnswer { reads, answer, points, rows })
}

impl KeptReply<'_> {
    /// The wire reply this kept answer is (`vike_backtesthub_client::document`'s document → wire); `None` for a
    /// summary whose document holds no results table (saved before 2026-11-19), whose metric rows no client could
    /// render: the request runs again.
    fn reply(self) -> Option<Response> {
        // A whole report's text read back typed (a JSON parse, a `null` written for a non-finite number read as NaN:
        // `vike_backtesthub_client::json_nan`); a text that does not read is no answer: the request runs again.
        use vike_backtesthub_client::json_nan::read;
        Some(match self {
            KeptReply::Report(text) => {
                let single = BacktestReportWire::read_document(&text).ok()?;
                Response::Report(ReportKindWire::Backtest(Box::new(single)).into_report())
            }
            KeptReply::ParamscanReport(text) => Response::ParamscanReport(
                ReportKindWire::Paramscan(Box::new(read(&text).ok()?)).into_report(),
            ),
            KeptReply::WalkforwardReport(text) => Response::WalkforwardReport(
                ReportKindWire::Walkforward(Box::new(read(&text).ok()?)).into_report(),
            ),
            KeptReply::CombinatorialWalkforwardReport(text) => {
                Response::CombinatorialWalkforwardReport(
                    ReportKindWire::CombinatorialWalkforward(Box::new(read(&text).ok()?))
                        .into_report(),
                )
            }
            KeptReply::PermutationReport(text) => Response::PermutationReport(
                ReportKindWire::Permutation(Box::new(read(&text).ok()?)).into_report(),
            ),
            KeptReply::RunSummary(summary) => {
                summary.results.as_ref()?;
                Response::RunSummary(Box::new(summary.to_wire()))
            }
            KeptReply::WalkforwardSummary(walk) => {
                Response::WalkforwardSummary(Box::new(walk.to_wire()))
            }
            // A kept page whose rows name mixed parameters (never made) is no answer: the request runs again.
            KeptReply::ParamscanProfileSummary(search) => {
                Response::ParamscanProfileSummary(Box::new(search.to_wire().ok()?))
            }
        })
    }
}

/// A count of bytes that refuses to pass [`KEPT_ANSWER_MAX_BYTES`]: an answer over the cap stops being made there.
struct Capped(usize);

impl Write for Capped {
    fn write(&mut self, part: &[u8]) -> io::Result<usize> {
        if self.0 + part.len() > KEPT_ANSWER_MAX_BYTES {
            return Err(io::Error::other(format!("over {KEPT_ANSWER_MAX_BYTES} bytes")));
        }
        self.0 += part.len();
        Ok(part.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// **`request`'s input key**, or `None` when it may not be answered from a saved run nor kept for one (this module's
/// doc). `run` is its `.rs` file as `crate::strategy_sandbox::resolve` read and built it (once, for the run too);
/// `now_ms` is when it arrived (the window rule). A request asked `fresh`, or one that may not be kept, does none of the
/// costly work: the cheap refusals come first, and only then the datahub's dial and the artifact's hash.
pub(crate) fn reusable(
    request: &Request,
    study: &StudyDirs,
    run: &RustRun,
    now_ms: i64,
    fresh: bool,
) -> Option<Reusable> {
    if fresh || !study.save_backtest_runs || !may_answer_from_saved(request) {
        return None;
    }
    // The profile parsed ONCE for the two questions below.
    let profile = profile_of(request);
    // shortcut: a `[[mounts]]` portfolio is never keyed, because the key hashes ONE strategy text and ONE
    // artifact, so a changed second mount would be answered by a stale run; key it once the key hashes every
    // mount's text and artifact.
    if runs_mounts(profile.as_ref()) {
        return None;
    }
    // Only a `.rs` file's run is keyed: a `.rhai` file's has no artifact to hash.
    let artifact = run.artifact.as_deref()?;
    let answers = study.answers_from_saved.as_ref()?;
    if let Some(named) = nondeterministic(&run.source.text) {
        tracing::info!(
            "backtesthub: {artifact} names `{named}`, so a run of it is never answered from a saved run"
        );
        return None;
    }
    let reads = ReadWitnesses::new(now_ms);
    if reaches_today(profile.as_ref(), reads.today()) {
        return None;
    }
    let hub = answers.identity(study.build.as_deref())?;
    let built = std::fs::read(crate::studio_run::strategy_files_dir().join(artifact)).ok()?;
    let (key, name) = input_key(&hub, &run.source.sha256, &built, &run.models, request)?;
    let (key, strategy_sha256) = (InputKey::parse(&key), Sha256::parse(&run.source.sha256));
    // An UNTOUCHED library file's run whose params name no model of the user's is every named user's (the module doc).
    let library = study.library_runs.as_ref().filter(|_| run.library && run.models.is_empty());
    let shared = library.map(|root| Shared {
        root: root.clone(),
        retention: study.run_retention.as_ref().map(|own| vike_runs::RunRetention {
            keep_per_strategy: own.keep_per_strategy,
            marks_root: crate::study_files::marks_root(root),
        }),
    });
    Some(Reusable { key, name, strategy_sha256, shared, reads })
}

/// The profile `request` runs (a profile verb's, or the one a `Summarized` wraps), parsed: `None` for a request that
/// carries none and for a text that does not parse (its run refuses it).
fn profile_of(request: &Request) -> Option<ProfileBacktest> {
    match request {
        Request::Summarized(inner) => profile_of(inner),
        Request::RunBacktest(text)
        | Request::RunParamscanProfile { profile_toml: text, .. }
        | Request::RunWalkforwardProfile { profile_toml: text } => {
            ProfileBacktest::from_toml_str(text).ok()
        }
        _ => None,
    }
}

/// Whether the request's parsed `profile` ([`profile_of`]) is of `[[mounts]]` (a portfolio), which [`reusable`] never
/// keys.
fn runs_mounts(profile: Option<&ProfileBacktest>) -> bool {
    profile.is_some_and(ProfileBacktest::is_portfolio)
}

/// Whether the request's window reaches `today` (the first millisecond of today's UTC day): an open end, or an end in it
/// or after it, read off its parsed `profile`'s `[data]` ([`profile_of`]). Such a run is never kept, so nothing is
/// hashed for it. A profile that does not parse reaches nothing here (its run refuses it, or its reads are refused
/// their witness).
fn reaches_today(profile: Option<&ProfileBacktest>, today: i64) -> bool {
    let range = profile.and_then(|profile| profile.range().ok());
    range.is_some_and(|range| range.end.is_none_or(|end| end >= today))
}

/// **The datahub as the key names it**, from the features a FRESH dial's `Welcome` advertised: its build
/// (`vike_datahub_client::proto::advertised_build`, the sha256 of the program it runs) when it states one, else every
/// feature it advertised (a datahub older than the `build=` entry, or one still hashing itself at its start).
pub(crate) fn datahub_identity(features: &[String]) -> String {
    match vike_datahub_client::proto::advertised_build(features) {
        Some(build) => format!("build {build}"),
        None => format!("features {}", features.join(" ")),
    }
}

/// **The input key itself** (this module's doc): the sha256 over the daemon's identity `hub` ([`AnswersFromSaved`]'s:
/// its program, its commit, its datahub), the strategy text's sha256, the built artifact's bytes' sha256, the model texts
/// and `request` with its profile PARSED and its top-level `name` taken out ([`parsed_profile`]), and that name.
pub(crate) fn input_key(
    hub: &str,
    strategy_sha256: &str,
    artifact: &[u8],
    models: &BTreeMap<String, String>,
    request: &Request,
) -> Option<(String, Option<Option<String>>)> {
    let (asked, name) = keyed_request(request)?;
    let material = format!(
        "vike input key {KEY_FORMAT}\n{hub}\nstrategy {strategy_sha256}\nartifact {}\nmodels {}\nrequest {asked}\n",
        sha256_hex(artifact),
        serde_json::to_string(models).ok()?,
    );
    Some((sha256_hex(material.as_bytes()), name))
}

/// **`request` as a key holds it**: its JSON with its profile PARSED and its top-level `name` taken out
/// ([`parsed_profile`]), and that name. The one request basis of [`input_key`] and of the job queue's key while a run
/// waits or runs (`super::jobs`' u19), so a request two texts spell is one job and one saved answer alike.
pub(crate) fn keyed_request(request: &Request) -> Option<(String, Option<Option<String>>)> {
    let mut asked = request.clone();
    let name = parsed_profile(&mut asked);
    Some((serde_json::to_string(&asked).ok()?, name))
}

/// Whether `request`'s answer names its profile, so its `name` is part of the answer: every one but a summarized single
/// run's (`Response::RunSummary` names none, [`answer`]'s `nameless`).
pub(crate) fn names_profile(request: &Request) -> bool {
    !matches!(request, Request::Summarized(inner) if matches!(**inner, Request::RunBacktest(_)))
}

/// The first identifier of [`NONDETERMINISTIC`] `text`'s code names, its comment lines left out (a strategy file's
/// header and docs are comments).
pub(crate) fn nondeterministic(text: &str) -> Option<&'static str> {
    text.lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .flat_map(|line| line.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')))
        .find_map(|word| {
            let whole =
                WALL_CLOCK_READERS.iter().chain(NONDETERMINISTIC).find(|named| **named == word);
            whole.or_else(|| {
                NONDETERMINISTIC_PREFIXES.iter().find(|named| word.starts_with(**named))
            })
        })
        .copied()
}

/// **Put the PARSED profile in the place of the profile text `request` carries** (a profile verb's, or one a
/// `Summarized` wraps; u20 of the research-cloud plan): its TOML table, its top-level `name` (a string) taken out and
/// every table's keys in order ([`Sorted`]), written again by the one TOML writer (TOML, not JSON: JSON writes a NaN
/// and an infinity alike), so two texts that parse to one profile are one request. Answers that name (inside, `None`:
/// unnamed); `None` for a request that carries no profile. A text that does not parse, or whose table does not write,
/// is kept as sent: its key then holds the text, and only misses.
fn parsed_profile(request: &mut Request) -> Option<Option<String>> {
    let text = match request {
        Request::RunBacktest(text)
        | Request::RunParamscanProfile { profile_toml: text, .. }
        | Request::RunWalkforwardProfile { profile_toml: text } => text,
        Request::Summarized(inner) => return parsed_profile(inner),
        _ => return None,
    };
    let Ok(mut table) = toml::from_str::<toml::Table>(text) else { return Some(None) };
    let name = match table.remove("name") {
        Some(toml::Value::String(name)) => Some(name),
        Some(other) => {
            table.insert("name".to_string(), other);
            None
        }
        None => None,
    };
    if let Ok(parsed) = toml::to_string(&sorted_table(&table)) {
        *text = parsed;
    }
    Some(name)
}

/// A TOML value with every table's keys in order, whatever order the text or the parser keeps them in (the `toml`
/// crate's tables keep the text's order once any crate in the build asks it to).
#[derive(Serialize)]
#[serde(untagged)]
enum Sorted<'a> {
    Table(BTreeMap<&'a str, Sorted<'a>>),
    Array(Vec<Sorted<'a>>),
    Leaf(&'a toml::Value),
}

/// `table` as [`Sorted`].
fn sorted_table(table: &toml::Table) -> Sorted<'_> {
    Sorted::Table(table.iter().map(|(key, value)| (key.as_str(), sorted(value))).collect())
}

/// `value` as [`Sorted`].
fn sorted(value: &toml::Value) -> Sorted<'_> {
    match value {
        toml::Value::Table(table) => sorted_table(table),
        toml::Value::Array(items) => Sorted::Array(items.iter().map(sorted).collect()),
        leaf => Sorted::Leaf(leaf),
    }
}

impl Reusable {
    /// **What the run that just answered `response` keeps to answer again**, or `None` (said in the daemon's log when
    /// it is a choice, not a refusal): its reads with their witnesses and the answer's form ([`KeptForm`], its parts
    /// the saved run's own sections); and the library's runs it is shared under, when the free-space floor `study`
    /// asks of every write a user causes lets it (a user's own save asks it too). `job` is where a single run's summary
    /// was held (`crate::run_summary::HeldAs`; `None`, no job: nothing was).
    pub(crate) fn kept(
        &self,
        response: &Response,
        study: &StudyDirs,
        job: Option<crate::run_summary::HeldAs<'_>>,
    ) -> Option<Kept> {
        let unkept = |why: &str| {
            tracing::info!("backtesthub: this run will answer no request again: {why}");
            None
        };
        // A whole report over the cap is refused as its text is made (`KeptForm::of`).
        if matches!(response, Response::Refused(_) | Response::Error(_)) {
            return None;
        }
        let reads = match self.reads.finish() {
            Ok(reads) if reads.is_empty() => {
                return unkept("it read nothing a witness could stand for");
            }
            Ok(reads) => reads,
            Err(why) => return unkept(&why),
        };
        // A single run's summary is kept only while its held point survives (the SHARED held parts,
        // `crate::run_summary::held_parts`): its saved run writes that point, which a hit answers.
        let points = match (response, job) {
            (Response::RunSummary(summary), Some(job)) => {
                let held = crate::run_summary::HeldAs { run: &summary.run, ..job };
                crate::run_summary::held_parts(held).0
            }
            _ => crate::run_summary::HeldPoints::default(),
        };
        let answer = match KeptForm::of(response, &points) {
            Ok(answer) => answer,
            Err(why) => return unkept(why),
        };
        let bytes = match rmp_serde::to_vec_named(&KeptStored { reads, answer }) {
            Ok(bytes) => bytes,
            Err(e) => return unkept(&format!("its answer was not kept: {e}")),
        };
        let (key, strategy_sha256) = (self.key.clone(), self.strategy_sha256.clone());
        let shared = self.shared.clone().filter(|shared| {
            let refusal = study.user_write_refusal(&shared.root, 0);
            if let Some(refusal) = &refusal {
                tracing::error!(
                    "backtesthub: this run will not be shared with the library's runs: {}",
                    refusal.rendered()
                );
            }
            refusal.is_none()
        });
        Some(Kept { key, strategy_sha256, bytes, shared })
    }
}

/// **The saver's half** (`super::saved_run`): when `kept` is given and the saved report names the strategy text the key
/// names (`detail.strategy_sha256`), `detail` gains the input key and the kept section's hash and length, and `kept`
/// comes back to be written into the run's container ([`Kept::bytes`]); otherwise nothing is kept.
pub(super) fn keep_into<'k>(kept: Option<&'k Kept>, detail: &mut Value) -> Option<&'k Kept> {
    let kept = kept?;
    let named = detail.get("strategy_sha256").and_then(Value::as_str);
    if named.map(Sha256::parse).as_ref() != Some(&kept.strategy_sha256) {
        tracing::info!(
            "backtesthub: this run will answer no request again: its report names the strategy text {named:?}, \
             and its key {} (the file changed while it ran, or the report names none)",
            kept.strategy_sha256
        );
        return None;
    }
    detail[vike_runs::INPUT_KEY] = json!(kept.key);
    detail[KEPT_ANSWER_KEY] = json!({
        "fnv": vike_utility::fnv::fnv1a64_hex(&kept.bytes),
        "bytes": kept.bytes.len(),
    });
    Some(kept)
}

/// The fields a lookup reads of the manifest in `dir`.
fn read_keyed(dir: &Path) -> Option<Keyed> {
    let manifest = vike_runs::read_document(dir, vike_runs::MANIFEST_FILE).ok()?;
    serde_json::from_slice(&manifest).ok()
}

/// Open `runs_root` now (the daemon's start, so no request pays its integrity check), answering how many of its runs
/// keep an input key (in a manifest naming its own run: [`newest_keyed`]'s rule).
pub(crate) fn warm(runs_root: &Path) -> usize {
    let scan = vike_runs::scan_runs_indexed(runs_root);
    let keyed = scan.runs.iter().filter(|run| run.manifest.run_id == run.run_id);
    keyed.filter(|run| run.manifest.input_key().is_some()).count()
}

/// The fields of a manifest a lookup reads; the rest is skipped.
#[derive(Deserialize)]
struct Keyed {
    run_id: String,
    #[serde(default)]
    config: KeyedConfig,
    #[serde(default)]
    detail: KeyedDetail,
}

#[derive(Default, Deserialize)]
struct KeyedConfig {
    #[serde(default)]
    name: Option<String>,
}

#[derive(Default, Deserialize)]
struct KeyedDetail {
    #[serde(default)]
    input_key: Option<InputKey>,
    #[serde(default)]
    kept_answer: Option<KeptNamed>,
}

/// What a manifest names of its kept answer.
#[derive(Deserialize)]
struct KeptNamed {
    fnv: String,
    bytes: usize,
}

/// **The answer of the newest FINISHED saved run keyed as `reusable` is, when every read it recorded still holds over
/// `store`**: the user's own (`study.runs_root`), else, for an untouched library file's run, the library's
/// (`Reusable::shared`, this module's doc). Held again for `user`'s reads after it under the saved run's own id
/// (`crate::run_summary::hold_again`: the reads go by it, from memory or from that run), its saved run named and the
/// words "answered from saved run <id>" in it. A library answer is first copied into `minted`, the directory the
/// user's job opened ([`own_copy`]), so that id is the user's own. A hit charges the job this thread runs for
/// nothing (`super::quota`, decision 0330): it ran nothing. `None` is a miss: no such run, or one whose answer does not read
/// back, whose name differs where its answer names it, or whose data moved (logged).
pub(crate) fn answer(
    reusable: &Reusable,
    study: &StudyDirs,
    store: &Arc<dyn HistoryStore + Send + Sync>,
    user: &str,
    minted: &mut Option<super::saved_run::MintedRun>,
    clock: &dyn Clock,
) -> Option<Response> {
    let (found, dir, shared) = match newest_keyed(&study.runs_root, &reusable.key) {
        Some((found, dir)) => (found, dir, false),
        None => {
            let (found, dir) = newest_keyed(&reusable.shared.as_ref()?.root, &reusable.key)?;
            (found, dir, true)
        }
    };
    let refused = |why: String| {
        tracing::info!("backtesthub: not answered from saved run {}: {why}", found.run_id);
        None
    };
    let bytes = match vike_runs::read_section(&dir, vike_runs::KEPT_SECTION) {
        Ok(bytes) => bytes,
        Err(e) => return refused(e.to_string()),
    };
    let named = found.detail.kept_answer.as_ref();
    let fnv = vike_utility::fnv::fnv1a64_hex(&bytes);
    if named.is_none_or(|named| named.fnv != fnv || named.bytes != bytes.len()) {
        return refused("its kept answer is not the one its manifest names".to_string());
    }
    let stored: KeptStored = match rmp_serde::from_slice(&bytes) {
        Ok(stored) => stored,
        Err(e) => return refused(format!("its kept answer does not read: {e}")),
    };
    // A summary of a single run names no profile; every other answer may, and then the name is part of it.
    let nameless = matches!(stored.answer, KeptForm::RunSummary);
    if let Some(name) = &reusable.name
        && !nameless
        && *name != found.config.name
    {
        return refused("its answer carries another profile name".to_string());
    }
    if let Err(why) = still_holds(&stored.reads, store.as_ref()) {
        return refused(why);
    }
    // A single run's whole curve is held as a fresh run's is (its curve, or the event log it is rebuilt from), so its
    // pages do not need the saved run to outlive the retention. A run that holds neither was pruned under this
    // lookup (the retention runs on another connection's thread): a miss, never an answer whose curve is gone.
    let (curve, log) = match stored.answer {
        KeptForm::RunSummary => match crate::run_summary::held_of_saved(&dir) {
            (None, None) => {
                return refused("its whole curve is gone (the retention removed it)".into());
            }
            held => held,
        },
        _ => (None, None),
    };
    let kept = match kept_answer(&dir, stored) {
        Ok(kept) => kept,
        Err(why) => return refused(format!("its kept answer does not read: {why}")),
    };
    let Some(reply) = kept.answer.reply() else {
        return refused("its kept summary holds no results table (saved before 2026-11-19)".into());
    };
    // A library answer is the user's own saved run from now on, named by its own id; without a copy, the library's.
    let copied = shared.then(|| own_copy(&dir, study, minted, clock)).flatten();
    let run = copied.as_deref().unwrap_or(&found.run_id);
    let held =
        crate::run_summary::HeldAs { held: &study.held, runs_root: &study.runs_root, run, user };
    let answer = crate::run_summary::hold_again(reply, kept.points, kept.rows, (curve, log), held);
    let from = if shared { "the library's saved run" } else { "saved run" };
    tracing::info!("backtesthub: answered from {from} {}, as run {run}", found.run_id);
    // A hit runs nothing, the user's own run's or the library's: its job is charged nothing (`super::quota`), a build
    // its key waited for included.
    if let Some(job) = super::jobs::running() {
        job.charge_nothing();
    }
    Some(marked(answer, run))
}

/// **A library answer copied into the asking user's own runs** (the research-cloud plan's (э): a run in
/// `users/<id>/runs/runs.db`): the library's saved run in `dir` copied ([`copy_answer`]) into `minted`, the run the
/// user's job opened at submit, which then names the job and the run alike, finished at `clock`'s now. `None`, the
/// answer then held under the library run's id (its reads from memory alone): no job's run, the user's disk guard
/// refusing, or a copy that failed (logged, the run removed).
fn own_copy(
    dir: &Path,
    study: &StudyDirs,
    minted: &mut Option<super::saved_run::MintedRun>,
    clock: &dyn Clock,
) -> Option<String> {
    let minted = minted.take()?;
    if let Some(refusal) = study.user_write_refusal(&study.runs_root, 0) {
        tracing::error!(
            "backtesthub: a library answer was not copied into the user's runs: {}",
            refusal.rendered()
        );
        return None;
    }
    let finished_at = clock.now_ms() / 1000;
    let copied = minted.fill(|run, started_at| copy_answer(dir, run, started_at, finished_at));
    copied.map_err(|why| tracing::warn!("backtesthub: a library answer was not copied: {why}")).ok()
}

/// **Share what a run of an untouched library file keeps** (this module's doc): the run just saved in `saved` copied
/// ([`copy_answer`]) into a run of the library's own under `kept`'s shared root, a fresh id with nothing of the user who
/// ran it (a keyed run is saved after a miss alone, so a copy is the key's first or replaces a library answer that no
/// longer holds; a user's own refused hit, which skips the library, may double one: the retention bounds it); then that
/// root's retention.
/// `finished_at` is the saved run's finish second. Logged; sharing never costs the answer nor the user's own run.
pub(super) fn share(kept: Option<&Kept>, saved: &Path, finished_at: i64) {
    let Some(kept) = kept else { return };
    let Some(shared) = &kept.shared else { return };
    let unshared = |why: String| tracing::warn!("backtesthub: the run was not shared: {why}");
    match vike_runs::create_run_dir(&shared.root, finished_at, None) {
        Ok(run) => match copy_answer(saved, &run, finished_at, finished_at) {
            Ok(()) => tracing::info!("backtesthub: shared as the library's run {}", run.run_id),
            Err(why) => match vike_runs::remove_unfinished_run(&shared.root, &run) {
                Ok(()) => unshared(why),
                Err(left) => {
                    unshared(format!("{why} (and its unfinished run was not removed: {left})"))
                }
            },
        },
        Err(e) => unshared(e.to_string()),
    }
    if let Some(retention) = &shared.retention {
        super::saved_run::prune(retention, &shared.root);
    }
}

/// **Copy the keyed run in `from` into `to`**, a run minted for the copy (holding its job's record or
/// nothing): what answers and pages it, and nothing of whoever ran it (this module's doc). Its kept answer as it is
/// (reads and the answer's form: no run id in them); its points re-encoded with no run id in them, and their trades;
/// a whole report's answer and forecasts, a search's report (its rows are made from it), its whole curve, event log and
/// day stamps as they are; its profile as parsed ([`plain_profile`]); its strategy text (`vike_runs::SOURCE_FILE`);
/// then the manifest LAST, naming `to`'s run, started `started_at` and finished `finished_at`, with no cost (the copy
/// ran nothing) and, for a summary (which names no profile), no profile name and no report. Not its job record or
/// script output.
fn copy_answer(
    from: &Path,
    to: &vike_runs::RunDir,
    started_at: i64,
    finished_at: i64,
) -> Result<(), String> {
    let mut manifest = vike_runs::read_manifest(from).map_err(|e| e.to_string())?;
    let kept = vike_runs::read_section(from, vike_runs::KEPT_SECTION).map_err(|e| e.to_string())?;
    let stored = rmp_serde::from_slice::<KeptStored>(&kept);
    // not-a-refusal: a failed copy is logged and skipped (`share`, `own_copy`), never a person's answer
    let stored = stored.map_err(|e| format!("its kept answer does not read: {e}"))?;
    let mut points = crate::run_summary::points_of_saved(from)?;
    for (point, _) in &mut points {
        point.run.clear();
        point.saved_run.clear();
        point.answered_from_saved_run.clear();
    }
    let points = crate::run_summary::points_saved(&points)?;
    let summary = matches!(
        stored.answer,
        KeptForm::RunSummary
            | KeptForm::WalkforwardSummary(_)
            | KeptForm::ParamscanProfileSummary(_)
    );
    let mut results = vike_runs::RunWriter::create_in(&to.path).map_err(|e| e.to_string())?;
    put(&mut results, vike_runs::KEPT_SECTION, &kept)?;
    if let Some(points) = &points {
        put(&mut results, vike_runs::POINTS_SECTION, &points.points)?;
        // A run that kept no trade list keeps no trade section, and its copy none (`crate::run_summary::points_of_saved`).
        if let Some(trades) = &points.trades {
            let trades = serde_json::to_vec(trades).map_err(|e| e.to_string())?;
            put(&mut results, vike_runs::TRADES_SECTION, &trades)?;
        }
    }
    // A whole report is answered from its answer (and a single backtest's forecasts); a summary names no profile, so
    // its copy carries no report; a search's rows are made from its report.
    let whole: &[&str] =
        if summary { &[] } else { &[vike_runs::ANSWER_SECTION, vike_runs::FORECASTS_SECTION] };
    let kept_as_they_are = [
        vike_runs::REPORT_SECTION,
        vike_runs::EQUITY_CURVE_SECTION,
        vike_runs::EQUITY_LOG_SECTION,
        vike_runs::DAY_STAMPS_SECTION,
    ];
    for name in whole.iter().chain(&kept_as_they_are) {
        match vike_runs::read_section(from, name) {
            Ok(bytes) => put(&mut results, name, &bytes)?,
            Err(RunReadError::Missing { .. }) => {}
            // not-a-refusal: a failed copy is logged and skipped, never a person's answer
            Err(e) => return Err(format!("its {name} does not read: {e}")),
        }
    }
    // What a curve's rebuild reads (`crate::run_summary::held_of_saved`).
    if let Some(profile) =
        vike_runs::read_config_toml(from).ok().and_then(|text| plain_profile(&text))
    {
        put(&mut results, vike_runs::CONFIG_SECTION, profile.as_bytes())?;
    }
    // The strategy text it ran: an untouched library file's own (`RustRun::library`), which names nobody.
    match vike_runs::read_document(from, vike_runs::SOURCE_FILE) {
        Ok(text) => {
            let text = String::from_utf8_lossy(&text);
            results.strategy_text(&text).map_err(|e| e.to_string())?;
        }
        Err(RunReadError::Missing { .. }) => {}
        // not-a-refusal: a failed copy is logged and skipped, never a person's answer
        Err(e) => return Err(format!("its {} does not read: {e}", vike_runs::SOURCE_FILE)),
    }
    manifest.run_id.clone_from(&to.run_id);
    manifest.started_at = vike_model::time::utc_rfc3339(started_at);
    manifest.finished_at = vike_model::time::utc_rfc3339(finished_at);
    manifest.cost = None;
    if matches!(stored.answer, KeptForm::RunSummary) {
        manifest.config.name = None;
    }
    manifest.detail[KEPT_ANSWER_KEY] = json!({
        "fnv": vike_utility::fnv::fnv1a64_hex(&kept),
        "bytes": kept.len(),
    });
    // What the runs list shows of it (decision 0331): the run's own, at no unit (a saved answer is free, decision 0330).
    if let Some(listing) = vike_runs::read_listing(from)? {
        results.listing(vike_runs::RunListing { units: Some(0), ..listing });
    }
    results.finish_run(&manifest).map_err(|e| e.to_string())
}

/// The section `name` of `bytes` written into a copy's container, its failure in words.
fn put(results: &mut vike_runs::RunWriter, name: &str, bytes: &[u8]) -> Result<(), String> {
    // not-a-refusal: a failed copy is logged and skipped, never a person's answer
    results.section(name, bytes).map_err(|e| e.to_string())
}

/// `profile_toml` written again as parsed, its top-level `name` taken out: no comment, no layout and no name of the
/// user who wrote it, the same profile to a curve's rebuild. `None` for a text that does not parse or write.
fn plain_profile(profile_toml: &str) -> Option<String> {
    let mut table = toml::from_str::<toml::Table>(profile_toml).ok()?;
    table.remove("name");
    toml::to_string(&table).ok()
}

/// The newest finished run of `runs_root` whose manifest keeps `key`, and its address: the newest candidate of the
/// database's input-key index (`vike_runs::keyed_runs_indexed`, one indexed lookup; run ids open with the second they
/// started, so the greatest is the newest) whose manifest, read again, still names that run (a manifest naming another
/// run is no answer) and that key. A candidate removed in between, or whose manifest says otherwise, is passed over
/// for the next one.
fn newest_keyed(runs_root: &Path, key: &InputKey) -> Option<(Keyed, PathBuf)> {
    let candidates = vike_runs::keyed_runs_indexed(runs_root, key);
    candidates.iter().find_map(|run| {
        let dir = vike_runs::finished_run_dir(runs_root, &run.run_id).ok()?;
        let keyed = read_keyed(&dir)?;
        (keyed.run_id == run.run_id && keyed.detail.input_key.as_ref() == Some(key))
            .then_some((keyed, dir))
    })
}

/// `answer` saying it came from saved run `run_id`: a summary's `answered_from_saved_run`, a whole report's own (its
/// document's last key).
fn marked(answer: Response, run_id: &str) -> Response {
    let whole = |mut report: Box<ReportWire>| {
        report.answered_from_saved_run = run_id.to_string();
        report
    };
    match answer {
        Response::RunSummary(mut summary) => {
            summary.answered_from_saved_run = run_id.to_string();
            Response::RunSummary(summary)
        }
        Response::WalkforwardSummary(mut walk) => {
            walk.answered_from_saved_run = run_id.to_string();
            Response::WalkforwardSummary(walk)
        }
        Response::ParamscanProfileSummary(mut search) => {
            search.answered_from_saved_run = run_id.to_string();
            Response::ParamscanProfileSummary(search)
        }
        Response::Report(report) => Response::Report(whole(report)),
        Response::ParamscanReport(report) => Response::ParamscanReport(whole(report)),
        Response::WalkforwardReport(report) => Response::WalkforwardReport(whole(report)),
        Response::CombinatorialWalkforwardReport(report) => {
            Response::CombinatorialWalkforwardReport(whole(report))
        }
        Response::PermutationReport(report) => Response::PermutationReport(whole(report)),
        other => other,
    }
}

#[cfg(test)]
#[path = "answer_from_saved_tests.rs"]
mod answer_from_saved_tests;
