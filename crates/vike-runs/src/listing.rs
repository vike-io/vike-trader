//! **The runs LIST with each run's numbers** (decision 0331, the web Studio's change 1): what a run's row of the runs
//! database says about it beside its manifest, written ONCE in the transaction that finishes it
//! ([`crate::RunWriter::listing`]), and the ONE list query ([`list_runs`]): a filter (strategy file, kind, tag), a sort
//! (newest, return, drawdown) and a page, with the count after the filter.
//!
//! # Typed, and absent is not zero
//!
//! A run's kind is a [`RunKind`], stored as its number and read ONCE from the manifest's words ([`RunKind::of`]); times
//! and intervals are epoch ms; every number is an `Option`, because a run saved before the listing (and every number a
//! kind does not have: a study's figures, a forward run's window end until it ends) is ABSENT, never 0. Venue words,
//! symbols, file paths and tags stay text: they are identifiers the user or the venue wrote.
//!
//! # Only the kind and the tags of an older run are filled in
//!
//! A database steps to the listing once (`crate::store`'s module doc): every finished run's kind is read from its
//! manifest and every tag sidecar's tags copied to its row, in the step's transaction, so a filter by kind or tag keeps
//! the older runs. No number is: a run saved before answers its figures, its curve, its series, its window and its units
//! absent.
//!
//! The numbers are the producer's: this crate links no analytics (layer 15), so a producer above fills [`RunFigures`]
//! from its results.

use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::store;
use super::{BACKTEST_RUN_KIND, FORWARD_RUN_KIND, RunDataSeries, RunManifest};

/// The key under [`RunManifest::detail`] where a backtest producer records the PROTOCOL that ran (`single`,
/// `walkforward`, …: `crates/vike-backtesthub/src/backtesthub_server/saved_run.rs`'s `detail_of`); absent from a
/// single run of the CLI.
pub(crate) const PROTOCOL_KEY: &str = "protocol";

/// The key under [`RunManifest::detail`] marking a run the server saved as a TEST of a library file (decision 0331): a
/// boolean, absent or `false` for every other run. The run's `library_test` column is set from it, and the retention
/// counts such runs apart ([`crate::RunRetention`]).
pub const LIBRARY_TEST_KEY: &str = "library_test";

/// The study runner's [`RunManifest::kind`], `crates/vike-studio-core/src/study_run.rs`'s `STUDY_RUN_KIND`, spelled
/// here because that crate sits above this one.
const STUDY_KIND_WORD: &str = "study";

/// A local parameter search's [`RunManifest::kind`] (`vike-trader backtest run --local` over a `[paramscan]` profile),
/// `crates/vike-backtest/src/search/trial_ledger.rs`'s `SEARCH_RUN_KIND`, spelled here because that crate sits above
/// this one: a search, as the daemon's `paramscan` protocol is.
const SEARCH_KIND_WORD: &str = "search";

/// A backtest's [`PROTOCOL_KEY`] words and the kind each is ([`RunKind::of`], and the step's backfill reads the same
/// table: `crate::store`'s `kind_case`).
pub(crate) const PROTOCOLS: [(&str, RunKind); 6] = [
    ("single", RunKind::Backtest),
    ("walkforward", RunKind::Walkforward),
    ("combinatorial_walkforward", RunKind::CombinatorialWalkforward),
    ("paramscan", RunKind::Paramscan),
    ("permutation_test", RunKind::Permutation),
    ("permutation_training", RunKind::Permutation),
];

/// The protocol a backtest that names none ran: a single run.
pub(crate) const PROTOCOL_ABSENT: &str = "single";

/// Every [`RunManifest::kind`] word but a backtest's, and its kind.
pub(crate) const KINDS: [(&str, RunKind); 3] = [
    (STUDY_KIND_WORD, RunKind::Study),
    (FORWARD_RUN_KIND, RunKind::Forward),
    (SEARCH_KIND_WORD, RunKind::Paramscan),
];

/// **What KIND of run a row is**, as its column's number (fixed per variant, only APPENDED: a number a newer build
/// writes reads as [`RunKind::Other`] here). Serde writes that NUMBER too (backtest protocol 12's `ListRuns` row and
/// filter): a reader words it at display.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(into = "u8", from = "u8")]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
#[repr(u8)]
pub enum RunKind {
    /// A kind this build does not know.
    #[default]
    Other = 0,
    /// A single backtest run.
    Backtest = 1,
    /// A walk-forward.
    Walkforward = 2,
    /// A combinatorial walk-forward.
    CombinatorialWalkforward = 3,
    /// A parameter search.
    Paramscan = 4,
    /// A permutation test, of the test or the training half.
    Permutation = 5,
    /// A study (research).
    Study = 6,
    /// A forward test (a live mount, `crate::FORWARD_RUN_KIND`).
    Forward = 7,
}

impl RunKind {
    /// **The ONE reading of a manifest's words as a kind**: a backtest by its `detail.protocol` (absent or `null` is a
    /// single run, a word this build does not know or a value that is no word is [`RunKind::Other`]), a study, a
    /// forward run, and every other kind [`RunKind::Other`].
    #[must_use]
    pub fn of(manifest: &RunManifest) -> RunKind {
        if manifest.kind != BACKTEST_RUN_KIND {
            return word_of(&KINDS, &manifest.kind);
        }
        match manifest.detail.get(PROTOCOL_KEY) {
            None | Some(Value::Null) => word_of(&PROTOCOLS, PROTOCOL_ABSENT),
            Some(Value::String(word)) => word_of(&PROTOCOLS, word),
            Some(_) => RunKind::Other,
        }
    }

    /// The kind its column's number `n` names; a number this build does not know is [`RunKind::Other`].
    pub(crate) fn of_column(n: i64) -> RunKind {
        [
            RunKind::Backtest,
            RunKind::Walkforward,
            RunKind::CombinatorialWalkforward,
            RunKind::Paramscan,
            RunKind::Permutation,
            RunKind::Study,
            RunKind::Forward,
        ]
        .into_iter()
        .find(|kind| i64::from(*kind as u8) == n)
        .unwrap_or(RunKind::Other)
    }

    /// The manifest's `kind` word of this kind (`crate::BACKTEST_RUN_KIND` for every backtest protocol, a local search
    /// included): what a reader from before [`RunKind`] shows, the desktop's runs list among them. `None` for
    /// [`RunKind::Other`], whose word the row does not keep.
    #[must_use]
    pub fn manifest_kind(self) -> Option<&'static str> {
        match self {
            RunKind::Other => None,
            RunKind::Backtest
            | RunKind::Walkforward
            | RunKind::CombinatorialWalkforward
            | RunKind::Paramscan
            | RunKind::Permutation => Some(BACKTEST_RUN_KIND),
            RunKind::Study => Some(STUDY_KIND_WORD),
            RunKind::Forward => Some(FORWARD_RUN_KIND),
        }
    }
}

impl From<u8> for RunKind {
    fn from(n: u8) -> RunKind {
        RunKind::of_column(i64::from(n))
    }
}

impl From<RunKind> for u8 {
    fn from(kind: RunKind) -> u8 {
        kind as u8
    }
}

/// `word`'s kind in `table`, [`RunKind::Other`] when it is not there.
fn word_of(table: &[(&str, RunKind)], word: &str) -> RunKind {
    table.iter().find(|(named, _)| *named == word).map_or(RunKind::Other, |(_, kind)| *kind)
}

/// **A run's numbers in the list**: the backtest family's results fields (`vike_analytics::results::TradingResults`'),
/// a walk-forward's share of profitable steps and a permutation test's p-value, and an equity curve of at most
/// [`RunFigures::CURVE_POINTS`] points. Every one absent by default; a study fills none (decision 0031's R6).
///
/// ⚠ A NaN is kept as ABSENT (SQLite stores a NaN `REAL` as `NULL`): a Sharpe with no trades has no number. `±inf` stays
/// itself. An absent number is left out of its serde form (backtest protocol 12's `ListRuns` row), never written 0.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct RunFigures {
    /// The run's total return, a fraction.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_return: Option<f64>,
    /// The deepest drawdown, a POSITIVE fraction (`TradingResults::max_drawdown`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_drawdown: Option<f64>,
    /// The share of winning trades AFTER COSTS, as the report: its closed-trade block's `all.percent_profitable`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub win_rate: Option<f64>,
    /// The Sharpe ratio.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sharpe: Option<f64>,
    /// A walk-forward's share of steps that made money.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profitable_step_share: Option<f64>,
    /// A permutation test's p-value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub p_value: Option<f64>,
    /// How many trades the run closed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub n_trades: Option<u64>,
    /// The equity curve, at most [`RunFigures::CURVE_POINTS`] points (the writer thins a longer one with
    /// [`crate::decimate`]); empty when absent.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub curve: Vec<f32>,
}

impl RunFigures {
    /// The most points a listed curve keeps: one query renders a page of them with no inflate (240 bytes a row).
    pub const CURVE_POINTS: usize = 60;
}

/// **What a producer hands the writer beside the manifest** ([`crate::RunWriter::listing`]): the data the run read,
/// its window, the units it cost and its numbers. Every field absent by default.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RunListing {
    /// Every series the run loaded; empty when absent.
    pub series: Vec<RunDataSeries>,
    /// The bar interval, ms.
    pub interval_ms: Option<i64>,
    /// The window's start, epoch ms.
    pub from_ms: Option<i64>,
    /// The window's end, epoch ms.
    pub to_ms: Option<i64>,
    /// The CPU units the run's job was charged (decision 0330).
    pub units: Option<u64>,
    /// The run's numbers.
    pub figures: RunFigures,
}

/// **What the runs list shows of a JOB's run before it ends** ([`crate::open_run`]): what its REQUEST says, written with
/// its row at submit, so the list shows a run still working with its kind, its file, its series, interval and window,
/// and a filter by kind or file holds it. No number is known before it ends; its finish rewrites every column.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RunOpening {
    /// Its kind, as its manifest will say it ([`RunKind::of`]).
    pub kind: RunKind,
    /// The strategy file it runs, in its manifest's spelling (`RunManifest::strategy_file`).
    pub strategy_file: Option<String>,
    /// Every series it loads; empty when absent.
    pub series: Vec<RunDataSeries>,
    /// The bar interval, ms.
    pub interval_ms: Option<i64>,
    /// The window's start, epoch ms.
    pub from_ms: Option<i64>,
    /// The window's end, epoch ms.
    pub to_ms: Option<i64>,
}

/// **Which runs a list holds**: every one by default; each field set narrows it. A job's run still working is held by
/// the kind and the file its submit wrote ([`RunOpening`]), and by no tag.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct RunFilter {
    /// The runs of this strategy file (`RunManifest::strategy_file`'s spelling).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strategy_file: Option<String>,
    /// The runs of this kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<RunKind>,
    /// The runs carrying this tag.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
}

/// **The order of a list.** Absent values sort LAST, and ties go newest first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub enum RunSort {
    /// Newest first: by id, which begins with the run's start second (`RunManifest::run_id`).
    #[default]
    Newest,
    /// The highest total return first.
    Return,
    /// The shallowest drawdown first (a drawdown is a positive fraction).
    Drawdown,
}

/// **One run of a list.**
#[derive(Clone, Debug, PartialEq)]
pub struct RunListed {
    /// The run's id.
    pub run_id: String,
    /// The strategy file it is counted under (`RunManifest::strategy_file`).
    pub strategy_file: Option<String>,
    /// Its kind; `None` for a run still being written that its writer opened with no [`RunOpening`], or a database a
    /// read-only reader found before its step.
    pub run_kind: Option<RunKind>,
    /// Whether it holds its manifest (a run still being written does not).
    pub finished: bool,
    /// Whether it holds a forward run's end (`crate::FORWARD_END_FILE`).
    pub forward_ended: bool,
    /// When it finished, epoch ms (its manifest's `finished_at`).
    pub finished_ms: Option<i64>,
    /// What its producer handed beside its manifest.
    pub listing: RunListing,
    /// Its tags, in the sidecar's order.
    pub tags: Vec<String>,
    /// Whether it holds a report or an answer section.
    pub has_report: bool,
    /// Whether it keeps the text of the strategy file it ran (`crate::SOURCE_FILE`).
    pub has_source: bool,
    /// Which binary produced it (its manifest's `produced_by`, read by the query); `None` for a run still being written.
    pub produced_by: Option<String>,
}

impl RunListed {
    /// When it started, epoch ms: its id begins with its start second (`crate::run_id_at`), the instant its manifest's
    /// `started_at` names, so an unfinished run has it too. `None` for an id that begins with no second.
    #[must_use]
    pub fn started_ms(&self) -> Option<i64> {
        let second: i64 = self.run_id.split('-').next()?.parse().ok()?;
        second.checked_mul(1000)
    }
}

/// **One page of a list**, and how many runs the filter holds in all.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RunList {
    /// The runs the filter holds, every page together.
    pub total: u64,
    /// This page's runs, in the asked order.
    pub runs: Vec<RunListed>,
}

/// **The page `page` (0 first, `page_size` runs each) of the runs database `runs_root`'s runs that `filter` holds, in
/// `sort`'s order**, unfinished runs included, with the count after the filter: two queries, no manifest parsed. No
/// database is an empty list. A database a READ-ONLY reader found before its listing step lists every run with its
/// numbers absent, and a filter by kind or tag holds none of them.
pub fn list_runs(
    runs_root: &Path,
    filter: &RunFilter,
    sort: RunSort,
    page: usize,
    page_size: usize,
) -> Result<RunList, String> {
    store::list(runs_root, filter, sort, page, page_size)
}

/// **What the runs list shows of the run in `dir`** (its [`RunListing`], as [`list_runs`] reads it): what a copy of the
/// run carries over (the backtesthub's `answer_from_saved`'s `copy_answer`). `Ok(None)` when no database holds such a
/// run; a database a read-only reader found before its listing step answers every field absent.
pub fn read_listing(dir: &Path) -> Result<Option<RunListing>, String> {
    let Some((root, id)) = store::address(dir) else { return Ok(None) };
    Ok(store::listed(root, id)?.map(|run| run.listing))
}

/// `curve` as its column holds it: little-endian `f32`s, `None` when empty.
pub(crate) fn curve_bytes(curve: &[f32]) -> Option<Vec<u8>> {
    (!curve.is_empty()).then(|| curve.iter().flat_map(|point| point.to_le_bytes()).collect())
}

/// [`curve_bytes`]' curve back; a trailing part of a point is dropped.
pub(crate) fn curve_of(bytes: &[u8]) -> Vec<f32> {
    bytes.as_chunks::<4>().0.iter().map(|point| f32::from_le_bytes(*point)).collect()
}

/// `figures`' curve thinned to at most [`RunFigures::CURVE_POINTS`] ([`crate::decimate`], whose cap is soft by one).
pub(crate) fn bounded_curve(curve: &[f32]) -> Vec<f32> {
    if curve.len() <= RunFigures::CURVE_POINTS {
        return curve.to_vec();
    }
    crate::decimate(curve, RunFigures::CURVE_POINTS - 1).0
}

impl RunManifest {
    /// Whether the server saved this run as a test of a library file ([`LIBRARY_TEST_KEY`]).
    #[must_use]
    pub fn library_test(&self) -> bool {
        self.detail.get(LIBRARY_TEST_KEY).and_then(Value::as_bool).unwrap_or(false)
    }
}
