//! **The research verbs' answers**: what a study run on the backtest server reports
//! ([`WireStudyReport`], `Response::StudyReport`'s typed body), the server's studies
//! ([`WireStudyListing`]), a page of its saved runs ([`WireRunList`]) and a page of one run's file
//! ([`WireRunArtifact`]). Studies run ONLY on the server (the owner's ruling of 2026-11-19), so the
//! Studio's Research pane lists, runs and reads through these and never touches the PC's own folders.
//!
//! The server writes these and the desktop and `vike-trader research study` read them, so a key renamed on
//! one side is a compile error on the other rather than a pane gone blank.
//!
//! ⚠ **Sized for the tunnel.** A desktop reaches the server over an ssh tunnel of 13-40 KB/s: a run row
//! is about 150 bytes, about 600 with its numbers and a 60-point curve (protocol 12), so a [`RUNS_PAGE_SIZE`] page is
//! 30-120 KB, and one [`RUN_ARTIFACT_PAGE`] is
//! 64 KiB as a msgpack `bin` (about 87 KB only in a JSON body, base64-encoded). The study list carries names only,
//! never a file's text.

use serde::{Deserialize, Serialize};

use crate::report::ReportWire;

/// The runs a page carries when the caller names no size.
pub const RUNS_PAGE_SIZE: usize = 200;

/// The most runs one page may carry, whatever the caller asks for.
pub const RUNS_PAGE_SIZE_MAX: usize = 1000;

/// The most run-scan diagnostics a page carries ([`WireRunPage::diagnostic_total`] counts them all).
pub const RUN_DIAGNOSTICS_MAX: usize = 50;

/// The most bytes of a run's file one `ReadRunArtifact` answers, and what it answers when asked for 0.
pub const RUN_ARTIFACT_PAGE: u64 = 64 * 1024;

/// Which tier a study is in: the folder under the server's `research/studies/` it was found in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub enum StudyTierWire {
    /// `research/studies/rhai`: interpreted, run inside the backtest server.
    Rhai,
    /// `research/studies/rust`: a study FILE, built and run in a sandboxed child of the server.
    Rust,
}

/// The server's studies, as `Request::ListStudies` answers them.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct WireStudyListing {
    /// The study folder on the SERVER's box (`<project>/users/local/research/studies`), named so a user
    /// knows where to put a study.
    pub root: String,
    /// The studies, the `rhai` tier in name order, then the `rust` one.
    pub studies: Vec<WireListedStudy>,
    /// Everything the scan could not use, one line each, naming the fix.
    #[serde(default)]
    pub diagnostics: Vec<String>,
}

/// One study of the server's folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct WireListedStudy {
    /// The study's folder name, which `StudyRunRequestWire::study` names it by.
    pub name: String,
    /// The tier it was found in.
    pub tier: StudyTierWire,
    /// Its recipe files (`*.toml` in its folder) by file name, in name order, which
    /// `StudyRunRequestWire::recipe` names one by.
    #[serde(default)]
    pub recipes: Vec<String>,
}

/// **One page of the server's saved runs, as `Request::ListRuns` answers it** (backtest protocol 12, decision 0331):
/// the runs the request's filter holds, in its order, each with what the runs list shows of it, read from its row of
/// the runs database (`vike_runs::list_runs`), no manifest parsed.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct WireRunList {
    /// The runs database on the SERVER's box (`users/<id>/runs/runs.db`).
    pub root: String,
    /// How many runs the filter holds in all, every page together.
    pub total: usize,
    /// Which page this is, from 0 (the first of the asked order).
    pub page: usize,
    /// Runs a page, as held ([`held_page_size`]).
    pub page_size: usize,
    /// The page's runs, in the asked order (`vike_runs::RunSort`; newest first by default).
    pub runs: Vec<WireListedRun>,
    /// The first [`RUN_DIAGNOSTICS_MAX`] things the server's scan of the runs could not use, one line each.
    #[serde(default)]
    pub diagnostics: Vec<String>,
    /// How many diagnostics the scan had in all.
    #[serde(default)]
    pub diagnostic_total: usize,
    /// Every mark of the runs, on a page asked `whole` (`Request::ListRuns`): what a run selector's `@<mark>` resolves
    /// through. Empty on a page not asked `whole`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub marks: Vec<WireRunMark>,
}

/// **Where a listed run is** (backtest protocol 12).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub enum RunStateWire {
    /// Unfinished, its job waiting in the daemon's queue.
    Queued,
    /// Unfinished, its job running in the daemon.
    Running,
    /// Unfinished, and no job of the daemon runs it: a daemon stopped under it.
    Stopped,
    /// Finished: its manifest is written.
    Finished,
    /// A forward run (a live mount) whose test has not ended.
    Trading,
}

/// **One saved run as the runs list shows it** (backtest protocol 12, decision 0331): what its row of the runs
/// database holds beside its manifest. Every number is the backtest family's results field
/// (`vike_analytics::results::TradingResults`'), absent (never 0) for a run saved before the listing and for a kind that
/// has none: a study fills none, so its Sharpe and a backtest's never share a column (R6, decision 0031).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct WireListedRun {
    /// The run's id, its address.
    pub run_id: String,
    /// Its kind, as its number (`vike_runs::RunKind`); the client words it at display.
    pub kind: vike_runs::RunKind,
    /// Which binary produced it; absent for a run still being written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub produced_by: Option<String>,
    /// Where it is.
    pub state: RunStateWire,
    /// When it started, epoch ms (its id's second, `vike_runs::RunListed::started_ms`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_ms: Option<i64>,
    /// How long it ran, ms, from its start to its finish; absent while unfinished.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<i64>,
    /// The strategy file it ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strategy_file: Option<String>,
    /// Every series it loaded.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub series: Vec<vike_runs::RunDataSeries>,
    /// The bar interval, ms.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interval_ms: Option<i64>,
    /// The window's start, epoch ms.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_ms: Option<i64>,
    /// The window's end, epoch ms (a forward run's once it ended).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_ms: Option<i64>,
    /// The CPU units its job was charged (decision 0330).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub units: Option<u64>,
    /// Its numbers and a curve of at most `vike_runs::RunFigures::CURVE_POINTS` points.
    #[serde(default)]
    pub figures: vike_runs::RunFigures,
    /// Its tags.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// Whether a mark named `baseline/…` points at it (`vike-trader backtest tag --as baseline/<name>`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub baseline: bool,
    /// Whether it holds its report.
    pub has_report: bool,
    /// Whether it keeps the text of the strategy file it ran (`vike_runs::SOURCE_FILE`, read by `ReadRunArtifact`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub has_source: bool,
    /// The run's whole manifest (`vike_runs::RunManifest`'s JSON), on a page asked `whole` for a finished run; absent
    /// otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest: Option<serde_json::Value>,
    /// The run's own documents it holds, one bit each: bit `i` is `vike_runs::RUN_DOCUMENTS[i]`
    /// (`vike_runs::run_document_bit`). On a page asked `whole`; 0 otherwise.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub documents: u32,
}

/// The runs a page holds when asked for `page_size`: 0 is [`RUNS_PAGE_SIZE`], more than [`RUNS_PAGE_SIZE_MAX`] is held
/// there.
#[must_use]
pub fn held_page_size(page_size: usize) -> usize {
    match page_size {
        0 => RUNS_PAGE_SIZE,
        n => n.min(RUNS_PAGE_SIZE_MAX),
    }
}

/// **One page of the server's saved runs in protocol 11's shape**, which the desktop's runs list reads
/// (`BacktesthubClient::list_runs` makes it from a [`WireRunList`]: [`WireRunPage::from`]). No message carries it since
/// protocol 12.
///
/// shortcut: kept so the desktop compiles and behaves unchanged (the owner's word of 2026-12-15: no desktop Rust in
/// the redesign); delete it, with [`WireRunRow`], when the desktop reads [`WireRunList`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct WireRunPage {
    /// The runs database on the SERVER's box.
    pub root: String,
    /// How many runs the server lists in all.
    pub total: usize,
    /// Which page this is, from 0 (the newest runs).
    pub page: usize,
    /// Runs a page, as held.
    pub page_size: usize,
    /// The page's finished runs, oldest first (protocol 11's order, which the desktop reverses).
    pub runs: Vec<WireRunRow>,
    /// The first [`RUN_DIAGNOSTICS_MAX`] things the scan could not use, one line each.
    #[serde(default)]
    pub diagnostics: Vec<String>,
    /// How many diagnostics the scan had in all.
    #[serde(default)]
    pub diagnostic_total: usize,
    /// Every mark of the runs, on a page asked `whole`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub marks: Vec<WireRunMark>,
}

/// One mark of the server's runs folder, as a page asked `whole` carries it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct WireRunMark {
    /// Its name, `/`-separated (`baseline/momentum`): what `@<mark>` names.
    pub name: String,
    /// The mark's document as the server keeps it (`vike_runs::Mark`'s JSON).
    pub document: serde_json::Value,
}

/// What `Request::TagRun` wrote ([`crate::proto::Response::RunTagged`]).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct WireRunTagged {
    /// The run's tags after the write; empty when no tag or note was asked.
    #[serde(default)]
    pub tags: Vec<String>,
    /// The run the mark asked pointed at before it was set; absent for a new mark, and when no mark was asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous: Option<String>,
    /// When the mark was set, epoch ms (protocol 10: the mark's RFC-3339 text parsed once by the server); absent when
    /// no mark was asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub marked_ms: Option<i64>,
}

/// What `Request::ListPrunableRuns` answers ([`crate::proto::Response::PrunableRuns`]): the saved runs this server's
/// retention (`config.saved_runs_per_strategy`) would remove after its next save. It removes none.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct WirePrunableRuns {
    /// The backtests of one strategy file kept, the newest; `None`: the retention is off and removes nothing.
    pub keep_per_strategy: Option<usize>,
    /// The runs it would remove, oldest first within each strategy file.
    pub runs: Vec<WirePrunableRun>,
}

/// One run [`WirePrunableRuns`] lists.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct WirePrunableRun {
    /// The run's id.
    pub run_id: String,
    /// The strategy file it is counted under.
    pub strategy_file: String,
    /// When it finished, epoch ms (protocol 10: its manifest's RFC-3339 text parsed once by the server); `None` for a
    /// manifest whose text is no RFC-3339 time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_ms: Option<i64>,
}

impl From<WireRunList> for WireRunPage {
    /// A protocol-12 page in protocol 11's shape: its FINISHED runs only (protocol 11 listed no other), oldest first,
    /// each its kind as its manifest's word (`vike_runs::RunKind::manifest_kind`, `other` for a kind whose word the row
    /// does not keep) and none of its numbers (R6: [`WireRunRow`] has no column for one).
    fn from(list: WireRunList) -> Self {
        let runs = list
            .runs
            .into_iter()
            .rev()
            .filter(|run| matches!(run.state, RunStateWire::Finished | RunStateWire::Trading))
            .map(|run| WireRunRow {
                run_id: run.run_id,
                kind: run.kind.manifest_kind().unwrap_or("other").to_string(),
                produced_by: run.produced_by.unwrap_or_default(),
                started_ms: run.started_ms,
                has_report: run.has_report,
                manifest: run.manifest,
                documents: run.documents,
            })
            .collect();
        Self {
            root: list.root,
            total: list.total,
            page: list.page,
            page_size: list.page_size,
            runs,
            diagnostics: list.diagnostics,
            diagnostic_total: list.diagnostic_total,
            marks: list.marks,
        }
    }
}

/// One saved run in protocol 11's shape ([`WireRunPage`]'s): the COMMON manifest fields and not one number from any
/// producer's kind-specific subtree, so a study's Sharpe and a backtest's never share a column (R6,
/// `vike_studio_core::study_run`'s module doc).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireRunRow {
    /// The run's directory name, its address.
    pub run_id: String,
    /// The manifest's `kind` word.
    pub kind: String,
    /// Which binary produced it.
    pub produced_by: String,
    /// When it started, epoch ms ([`WireListedRun::started_ms`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_ms: Option<i64>,
    /// Whether the run's report file is there.
    pub has_report: bool,
    /// The run's whole manifest, on a page asked `whole` ([`WireListedRun::manifest`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest: Option<serde_json::Value>,
    /// The run's own documents it holds ([`WireListedRun::documents`]).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub documents: u32,
}

/// `serde`'s skip of a document set that holds none.
fn is_zero(documents: &u32) -> bool {
    *documents == 0
}

/// Bytes of one file of a saved run, as `Request::ReadRunArtifact` answers them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct WireRunArtifact {
    /// The run, as asked.
    pub run_id: String,
    /// The file, as asked.
    pub file: String,
    /// The first byte these are.
    pub offset: u64,
    /// The file's whole size.
    pub total: u64,
    /// The bytes (a file may be binary: a network's `model.onnx`): a msgpack `bin`, STANDARD base64 in a JSON body
    /// (`crate::msgpack_body::bytes`).
    #[serde(with = "crate::msgpack_body::bytes")]
    #[cfg_attr(
        feature = "ws-schema",
        schemars(with = "String", extend("contentEncoding" = "base64"))
    )]
    pub data: Vec<u8>,
}

impl WireRunArtifact {
    /// Read `bytes` of `file` from `offset` of a file `total` bytes long, as the server answers them.
    pub fn of(run_id: &str, file: &str, offset: u64, total: u64, bytes: &[u8]) -> Self {
        Self {
            run_id: run_id.to_string(),
            file: file.to_string(),
            offset,
            total,
            data: bytes.to_vec(),
        }
    }
}

/// What `RunStudy` answers, `Response::StudyReport`'s typed body (backtesthub protocol 10, the owner's "unified
/// typized report" of 2026-12-14): the run it saved, why not when it did not, and what the study found as a
/// [`ReportWire`], the report every kind shares (its known parts and the tree of what the study itself emitted). No
/// value crosses as words: its words are its DOCUMENT's (`crate::document::StudyReportDocument`, what
/// `vike-trader research study` prints and an older server sent as text), rendered by [`Self::to_document`].
///
/// ⚠ **A run that was NOT saved still answers its numbers, but only to a client that asked**
/// (`crate::proto::StudyRunRequestWire::report_unsaved_result`): the study ran, and the run directory,
/// an artifact or the manifest could not be written. Then `run_id`, `dir` and `manifest` are absent and
/// [`Self::not_saved`] says why. A client that did not ask (every `vike-trader` before this field) is
/// refused with the runner's own sentence, so it can never read an unsaved result as a saved run.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct WireStudyReport {
    /// The minted run's id, also its directory's name. Absent when the run was not saved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    /// The run directory, a path on the SERVER's box. Absent when the run was not saved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<String>,
    /// The manifest as written (`vike_runs::RunManifest`'s JSON, its `detail` the study's
    /// `vike_studio_core::study_run::StudyDetail`). Absent when the run was not saved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest: Option<serde_json::Value>,
    /// Why the result was not saved: the backtesthub's `NoteBacktesthubStudyNotSaved` (`vike_errors_table::words_of` its
    /// words), or an older saved answer's sentence carried (`crate::refusals::RefusalBacktesthubLegacy`). Absent for
    /// a saved run.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "vike_errors::code_serde::option"
    )]
    #[cfg_attr(feature = "ws-schema", schemars(with = "Option<vike_errors::KeptError>"))]
    pub not_saved: Option<vike_errors::KeptError>,
    /// The study's name, as the request named it.
    #[serde(default)]
    pub study: String,
    /// What the study found ([`ReportWire::study`]: every metric it emitted, in its emission order, a node of the
    /// tree under its author's label).
    pub report: ReportWire,
    /// The artifacts the study returned, by name, with their size.
    #[serde(default)]
    pub artifacts: Vec<WireStudyArtifact>,
}

/// One artifact a study returned: its file name and its size in bytes (on disk for a saved run, the
/// returned text's for an unsaved one).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct WireStudyArtifact {
    /// The artifact's file name in the run directory.
    pub name: String,
    /// Its size in bytes.
    pub bytes: u64,
}

#[path = "study_tests.rs"]
#[cfg(test)]
mod study_tests;
