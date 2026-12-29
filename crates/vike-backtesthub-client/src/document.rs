//! **A summary's DOCUMENT form** (backtesthub protocol 10,
//! `docs/decisions/0324-the-backtest-plane-carries-ids-on-protocol-ten-and-saved-runs-keep-their-words.md`):
//! the summaries as they read before the wire carried ids, renamed `*Document` once. The wire carries ids and numbers
//! ([`crate::summary::RunSummaryWire`] and its siblings); a document carries the words, and is what three places hold:
//! the backtesthub's saved points (`vike_runs::POINTS_SECTION`) and kept answer (`vike_runs::KEPT_SECTION`), and the JSON
//! `vike-trader` and `vike-mcp` print. So a saved run on disk and the edges' bytes stay what they were. A study run's report is one
//! too ([`StudyReportDocument`], the text `Response::StudyReport` was before protocol 10's typed body).
//!
//! # The two conversions, each here
//!
//! - **document → wire** (the backtesthub's, at every reply, a fresh run's and a saved one's alike): a stored id
//!   (`*_says`) as it is; stored words with no id (a run saved before its ids were) as the legacy carrier
//!   ([`RefusalBacktesthubLegacy::carry`]), which renders back byte for byte, never an id read off the words; a
//!   summary's metric `rows` left out, [`RunSummaryDocument::results`] carrying their numbers; and a search's rows'
//!   `(name, value)` overrides as the names once and each row's values by position ([`rows_by_axes`], structural).
//! - **wire → document** (an edge's, and the backtesthub's for what it keeps): each id in words through the caller's
//!   renderer (`vike_errors_table::words_of`, which this crate does not link), a carrier's own words with no table, else
//!   the id's number; the metric rows rendered from `results`; a search's rows' names zipped back onto their values.
//!   An edge fills no `*_says`, so its JSON is the bytes it always printed.
//!
//! A new run's document keeps its ids beside its words (`*_says`, skipped when empty): an older build reads past
//! them, and the backtesthub sends them as they are.

use serde::{Deserialize, Serialize};
use vike_analytics::TradingResultsTable;
use vike_analytics::results::TradingResults;
use vike_analytics::walkforward::WalkforwardResultsStep;
use vike_analytics::zero_trade::{
    DenialDetail, DenialExample, denial_row_sentence, denial_sentence,
};
use vike_errors::KeptError;
use vike_model::params::ParamValue;
use vike_model::run_request::engine::RunEngine;

use crate::refusals::{RefusalBacktesthub, RefusalBacktesthubLegacy};
use crate::report::{
    NonFiniteWire, ReportKindWire, ReportLabelWire, ReportNodeWire, ReportValueWire, ReportWire,
};
use crate::study::{WireStudyArtifact, WireStudyReport};
use crate::summary::{
    MetricWord, ParamscanProfileSummaryWire, ParamscanRowSummaryWire, RefusedRowWire,
    ReturnsHistogramWire, RunSummaryWire, WalkforwardSummaryWire, point_overrides,
};
use crate::wire_studio::CostModelStampWire;

/// One run as a saved document holds it and an edge prints it ([`RunSummaryWire`]'s words form; this module's doc).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct RunSummaryDocument {
    /// [`RunSummaryWire::run`].
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub run: String,
    /// [`RunSummaryWire::saved_run`].
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub saved_run: String,
    /// [`RunSummaryWire::point`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub point: Option<usize>,
    /// The Performance tab: every metric-catalog row as `(id, rendered text)`, in catalog order,
    /// `vike_analytics::results::TradingResults::rendered_rows` over the whole run. Never on the wire: an edge renders
    /// it from [`Self::results`] again ([`RunSummaryWire::rendered_rows`]).
    pub rows: Vec<(MetricWord, String)>,
    /// [`RunSummaryWire::invalid`]'s words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invalid: Option<String>,
    pub sharpe: Option<f64>,
    pub total_return: Option<f64>,
    pub final_equity: f64,
    pub n_trades: usize,
    pub probabilistic_sharpe: Option<f64>,
    pub curve: Vec<(usize, f64)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub curve_timestamp: Vec<i64>,
    pub curve_len: usize,
    pub returns_histogram: ReturnsHistogramWire,
    /// Each reason the run refused an order and how many times, in first-seen order, labelled as
    /// `vike_analytics::zero_trade::group_denials` labels it; [`Self::refused_detail`] beside it, by index. The wire
    /// folds the two into [`RunSummaryWire::refused`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refused: Vec<(String, u64)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refused_detail: Vec<DenialDetail>,
    /// [`RunSummaryWire::data_warnings`]' words.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub data_warnings: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_model: Option<CostModelStampDocument>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub strategy_file: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub strategy_sha256: String,
    /// [`RunSummaryWire::source_label`]'s words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_label: Option<String>,
    /// [`RunSummaryWire::results`]: what [`Self::rows`] were rendered from, so a document that holds none (saved before
    /// 2026-11-19) answers nothing from a kept answer (`vike_backtesthub`'s `answer_from_saved`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub results: Option<TradingResults>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub answered_from_saved_run: String,
    /// The id [`Self::source_label`] said, kept beside its words by a new run.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "vike_errors::code_serde::option"
    )]
    pub source_label_says: Option<KeptError>,
    /// The id [`Self::invalid`] said.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "vike_errors::code_serde::option"
    )]
    pub invalid_says: Option<KeptError>,
    /// The ids [`Self::data_warnings`] said, in their order (read only when there is one a line).
    #[serde(default, skip_serializing_if = "Vec::is_empty", with = "vike_errors::code_serde::vec")]
    pub data_warnings_says: Vec<KeptError>,
}

/// The cost stamp as a document holds it ([`CostModelStampWire`]'s words form): its `not_modelled` as words, and a new
/// run's ids beside them.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct CostModelStampDocument {
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lane: Option<String>,
    pub variant: String,
    pub maker_rate: f64,
    pub taker_rate: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub maker_fills: u64,
    pub taker_fills: u64,
    /// `fees_paid` in a document a build before the commission rename saved (a run's points, a kept answer).
    #[serde(alias = "fees_paid")]
    pub commissions_paid: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rank_metric: Option<String>,
    /// [`CostModelStampWire::not_modelled`]'s words.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_modelled: Vec<String>,
    /// The ids [`Self::not_modelled`] said, in their order.
    #[serde(default, skip_serializing_if = "Vec::is_empty", with = "vike_errors::code_serde::vec")]
    pub not_modelled_says: Vec<KeptError>,
}

/// One point of a summarized search as a document holds it ([`ParamscanRowSummaryWire`] with its overrides' names on
/// every row, the whole report's row's keys): what a kept answer, the backtesthub's held rows (and a saved search's,
/// made again from its report) and the edges' JSON carry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParamscanRowSummaryDocument {
    /// The `(name, value)` overrides that produced this point.
    pub overrides: Vec<(String, ParamValue)>,
    /// [`ParamscanRowSummaryWire::report`].
    pub report: Option<TradingResultsTable>,
    /// [`ParamscanRowSummaryWire::error`].
    pub error: Option<String>,
    /// [`ParamscanRowSummaryWire::score`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score: Option<f64>,
    /// [`ParamscanRowSummaryWire::trade_size`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trade_size: Option<vike_model::TradeSizeChosen>,
}

/// A summarized profile search as a document holds it ([`ParamscanProfileSummaryWire`]'s words form).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParamscanProfileSummaryDocument {
    pub run: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub saved_run: String,
    pub total: usize,
    pub page_size: usize,
    pub rows: Vec<ParamscanRowSummaryDocument>,
    pub rank_by: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_currency: Option<String>,
    /// [`ParamscanProfileSummaryWire::engine`], its word (`"engine": "vector"`); no key for an event search.
    #[serde(default, skip_serializing_if = "RunEngine::is_events")]
    pub engine: RunEngine,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub strategy_file: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub strategy_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strategy_sdk: Option<u32>,
    /// [`ParamscanProfileSummaryWire::data_warnings`]' words.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub data_warnings: Vec<String>,
    #[serde(default, skip_serializing_if = "vike_model::StrategyFailures::is_empty")]
    pub strategy_failures: vike_model::StrategyFailures,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub answered_from_saved_run: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overfit: Option<vike_analytics::overfit::OverfitStats>,
    /// The ids [`Self::data_warnings`] said, in their order.
    #[serde(default, skip_serializing_if = "Vec::is_empty", with = "vike_errors::code_serde::vec")]
    pub data_warnings_says: Vec<KeptError>,
}

/// A summarized walk-forward as a kept answer holds it ([`WalkforwardSummaryWire`] with its cost stamp in words).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WalkforwardSummaryDocument {
    pub steps: Vec<WalkforwardResultsStep>,
    pub overall: TradingResults,
    pub equity_curve: Vec<(usize, f64)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub equity_curve_timestamp: Vec<i64>,
    pub equity_curve_len: usize,
    pub profitable_step_share: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_model: Option<CostModelStampDocument>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub answered_from_saved_run: String,
    /// [`WalkforwardSummaryWire::engine`], its word (`"engine": "vector"`); no key for an event walk.
    #[serde(default, skip_serializing_if = "RunEngine::is_events")]
    pub engine: RunEngine,
}

/// The ids among `notes` that are no carrier: what a document keeps beside its words (a carrier IS its words).
#[must_use]
pub fn stored_ids(notes: &[KeptError]) -> Vec<KeptError> {
    notes
        .iter()
        .filter(|note| RefusalBacktesthubLegacy::words_of(note).is_none())
        .cloned()
        .collect()
}

/// A stored id as it is, else the stored words carried; never an id read off words.
fn said(says: Option<&KeptError>, words: Option<&str>) -> Option<KeptError> {
    says.cloned().or_else(|| words.map(RefusalBacktesthubLegacy::carry))
}

/// [`said`] over a list: its stored ids when there is one a line, else every line carried.
///
/// shortcut: a list mixing ids and carried words keeps only its words; store positions when a producer mixes them.
fn said_all(says: &[KeptError], words: &[String]) -> Vec<KeptError> {
    if says.len() == words.len() {
        says.to_vec()
    } else {
        words.iter().map(|line| RefusalBacktesthubLegacy::carry(line)).collect()
    }
}

/// `note` in words: `words`' (the caller's renderer, the screens' table), a carrier's own, else the id's number. What
/// every wire → document conversion words a note with, and a screen that shows one note of the wire.
#[must_use]
pub fn worded(note: &KeptError, words: &dyn Fn(&KeptError) -> Option<String>) -> String {
    words(note)
        .or_else(|| RefusalBacktesthubLegacy::words_of(note).map(str::to_string))
        .unwrap_or_else(|| note.id().0.to_string())
}

impl RunSummaryDocument {
    /// **document → wire** (this module's doc): what the backtesthub answers for this document.
    #[must_use]
    pub fn to_wire(&self) -> RunSummaryWire {
        RunSummaryWire {
            run: self.run.clone(),
            saved_run: self.saved_run.clone(),
            point: self.point,
            invalid: said(self.invalid_says.as_ref(), self.invalid.as_deref()),
            sharpe: self.sharpe,
            total_return: self.total_return,
            final_equity: self.final_equity,
            n_trades: self.n_trades,
            probabilistic_sharpe: self.probabilistic_sharpe,
            curve: self.curve.clone(),
            curve_timestamp: self.curve_timestamp.clone(),
            curve_len: self.curve_len,
            returns_histogram: self.returns_histogram.clone(),
            refused: refused_rows(&self.refused, &self.refused_detail),
            data_warnings: said_all(&self.data_warnings_says, &self.data_warnings),
            cost_model: self.cost_model.as_ref().map(CostModelStampDocument::to_wire),
            strategy_file: self.strategy_file.clone(),
            strategy_sha256: self.strategy_sha256.clone(),
            source_label: said(self.source_label_says.as_ref(), self.source_label.as_deref()),
            results: self.results.clone(),
            answered_from_saved_run: self.answered_from_saved_run.clone(),
        }
    }
}

/// A document's refused rows and their details as the wire's one list: every example saying its refusal, an older
/// build's (its numbers lifted out of the row's label) as the sentence a screen showed for it, carried, its numbers
/// kept (a screen says "the first" of a row whose examples hold figures), and a row with no example one example of the
/// label's sentence (`vike_analytics::zero_trade::denial_row_sentence`'s).
fn refused_rows(refused: &[(String, u64)], details: &[DenialDetail]) -> Vec<RefusedRowWire> {
    let rows = refused.iter().enumerate().map(|(i, (label, count))| {
        let mut detail = details.get(i).cloned().unwrap_or_default();
        if detail.examples.is_empty() {
            let sentence = denial_row_sentence(label, None, |_| None);
            let says = Some(RefusalBacktesthubLegacy::carry(&sentence));
            detail.examples.push(DenialExample { says, ..DenialExample::default() });
        }
        for example in &mut detail.examples {
            if example.says.is_none() {
                let sentence = denial_sentence(label, &example.numbers);
                example.says = Some(RefusalBacktesthubLegacy::carry(&sentence));
            }
        }
        RefusedRowWire { count: *count, detail }
    });
    rows.collect()
}

impl RunSummaryWire {
    /// **wire → document** (this module's doc), `words` the screens' renderer: what an edge prints.
    #[must_use]
    pub fn to_document(&self, words: &dyn Fn(&KeptError) -> Option<String>) -> RunSummaryDocument {
        RunSummaryDocument {
            run: self.run.clone(),
            saved_run: self.saved_run.clone(),
            point: self.point,
            rows: self.rendered_rows(),
            invalid: self.invalid.as_ref().map(|note| worded(note, words)),
            sharpe: self.sharpe,
            total_return: self.total_return,
            final_equity: self.final_equity,
            n_trades: self.n_trades,
            probabilistic_sharpe: self.probabilistic_sharpe,
            curve: self.curve.clone(),
            curve_timestamp: self.curve_timestamp.clone(),
            curve_len: self.curve_len,
            returns_histogram: self.returns_histogram.clone(),
            refused: self.refused.iter().map(|row| (row.label(), row.count)).collect(),
            refused_detail: self.refused.iter().map(|row| row.detail.clone()).collect(),
            data_warnings: self.data_warnings.iter().map(|note| worded(note, words)).collect(),
            cost_model: self.cost_model.as_ref().map(|stamp| stamp.to_document(words)),
            strategy_file: self.strategy_file.clone(),
            strategy_sha256: self.strategy_sha256.clone(),
            source_label: self.source_label.as_ref().map(|note| worded(note, words)),
            results: self.results.clone(),
            answered_from_saved_run: self.answered_from_saved_run.clone(),
            source_label_says: None,
            invalid_says: None,
            data_warnings_says: Vec::new(),
        }
    }
}

impl CostModelStampDocument {
    /// **document → wire**.
    #[must_use]
    pub fn to_wire(&self) -> CostModelStampWire {
        CostModelStampWire {
            source: self.source.clone(),
            lane: self.lane.clone(),
            variant: self.variant.clone(),
            maker_rate: self.maker_rate,
            taker_rate: self.taker_rate,
            reason: self.reason.clone(),
            maker_fills: self.maker_fills,
            taker_fills: self.taker_fills,
            commissions_paid: self.commissions_paid,
            rank_metric: self.rank_metric.clone(),
            not_modelled: said_all(&self.not_modelled_says, &self.not_modelled),
        }
    }
}

impl CostModelStampWire {
    /// **wire → document**, `words` the caller's renderer; its ids kept beside the words only by a caller that keeps
    /// them ([`stored_ids`]).
    #[must_use]
    pub fn to_document(
        &self,
        words: &dyn Fn(&KeptError) -> Option<String>,
    ) -> CostModelStampDocument {
        CostModelStampDocument {
            source: self.source.clone(),
            lane: self.lane.clone(),
            variant: self.variant.clone(),
            maker_rate: self.maker_rate,
            taker_rate: self.taker_rate,
            reason: self.reason.clone(),
            maker_fills: self.maker_fills,
            taker_fills: self.taker_fills,
            commissions_paid: self.commissions_paid,
            rank_metric: self.rank_metric.clone(),
            not_modelled: self.not_modelled.iter().map(|note| worded(note, words)).collect(),
            not_modelled_says: Vec::new(),
        }
    }
}

/// **document → wire** of a page of a search's `rows`: the first row's override names once, each row's values by
/// position. A row whose names differ from the first's (never made by today's searches, which run one grid) is
/// refused, `backtest.read.scan_axes_mixed`, rather than sent under the wrong names.
pub fn rows_by_axes(
    rows: &[ParamscanRowSummaryDocument],
) -> Result<(Vec<String>, Vec<ParamscanRowSummaryWire>), RefusalBacktesthub> {
    let names = |row: &ParamscanRowSummaryDocument| -> Vec<String> {
        row.overrides.iter().map(|(name, _)| name.clone()).collect()
    };
    let axes = rows.first().map(names).unwrap_or_default();
    let wire = rows.iter().enumerate().map(|(row_at, row)| {
        if names(row) != axes {
            return Err(RefusalBacktesthub::ScanAxesMixed { row: row_at });
        }
        Ok(ParamscanRowSummaryWire {
            values: row.overrides.iter().map(|(_, value)| value.clone()).collect(),
            report: row.report.clone(),
            error: row.error.clone(),
            score: row.score,
            trade_size: row.trade_size,
        })
    });
    let wire = wire.collect::<Result<_, _>>()?;
    Ok((axes, wire))
}

impl ParamscanRowSummaryWire {
    /// **wire → document** of a row whose page names its overrides `axes`.
    #[must_use]
    pub fn to_document(&self, axes: &[String]) -> ParamscanRowSummaryDocument {
        ParamscanRowSummaryDocument {
            overrides: point_overrides(axes, &self.values),
            report: self.report.clone(),
            error: self.error.clone(),
            score: self.score,
            trade_size: self.trade_size,
        }
    }
}

impl ParamscanProfileSummaryDocument {
    /// **document → wire**, its rows by axes ([`rows_by_axes`], whose refusal it answers).
    pub fn to_wire(&self) -> Result<ParamscanProfileSummaryWire, RefusalBacktesthub> {
        let (axes, rows) = rows_by_axes(&self.rows)?;
        Ok(ParamscanProfileSummaryWire {
            run: self.run.clone(),
            saved_run: self.saved_run.clone(),
            total: self.total,
            page_size: self.page_size,
            axes,
            rows,
            rank_by: self.rank_by.clone(),
            summary: self.summary.clone(),
            account_currency: self.account_currency.clone(),
            engine: self.engine,
            strategy_file: self.strategy_file.clone(),
            strategy_sha256: self.strategy_sha256.clone(),
            strategy_sdk: self.strategy_sdk,
            data_warnings: said_all(&self.data_warnings_says, &self.data_warnings),
            strategy_failures: self.strategy_failures.clone(),
            answered_from_saved_run: self.answered_from_saved_run.clone(),
            overfit: self.overfit.clone(),
        })
    }
}

impl ParamscanProfileSummaryWire {
    /// **wire → document**, `words` the caller's renderer: what an edge prints.
    #[must_use]
    pub fn to_document(
        &self,
        words: &dyn Fn(&KeptError) -> Option<String>,
    ) -> ParamscanProfileSummaryDocument {
        ParamscanProfileSummaryDocument {
            run: self.run.clone(),
            saved_run: self.saved_run.clone(),
            total: self.total,
            page_size: self.page_size,
            rows: self.rows.iter().map(|row| row.to_document(&self.axes)).collect(),
            rank_by: self.rank_by.clone(),
            summary: self.summary.clone(),
            account_currency: self.account_currency.clone(),
            engine: self.engine,
            strategy_file: self.strategy_file.clone(),
            strategy_sha256: self.strategy_sha256.clone(),
            strategy_sdk: self.strategy_sdk,
            data_warnings: self.data_warnings.iter().map(|note| worded(note, words)).collect(),
            strategy_failures: self.strategy_failures.clone(),
            answered_from_saved_run: self.answered_from_saved_run.clone(),
            overfit: self.overfit.clone(),
            data_warnings_says: Vec::new(),
        }
    }
}

impl WalkforwardSummaryDocument {
    /// **document → wire**.
    #[must_use]
    pub fn to_wire(&self) -> WalkforwardSummaryWire {
        WalkforwardSummaryWire {
            steps: self.steps.clone(),
            overall: self.overall.clone(),
            equity_curve: self.equity_curve.clone(),
            equity_curve_timestamp: self.equity_curve_timestamp.clone(),
            equity_curve_len: self.equity_curve_len,
            profitable_step_share: self.profitable_step_share,
            cost_model: self.cost_model.as_ref().map(CostModelStampDocument::to_wire),
            answered_from_saved_run: self.answered_from_saved_run.clone(),
            engine: self.engine,
        }
    }
}

impl WalkforwardSummaryWire {
    /// **wire → document**, `words` the caller's renderer.
    #[must_use]
    pub fn to_document(
        &self,
        words: &dyn Fn(&KeptError) -> Option<String>,
    ) -> WalkforwardSummaryDocument {
        WalkforwardSummaryDocument {
            steps: self.steps.clone(),
            overall: self.overall.clone(),
            equity_curve: self.equity_curve.clone(),
            equity_curve_timestamp: self.equity_curve_timestamp.clone(),
            equity_curve_len: self.equity_curve_len,
            profitable_step_share: self.profitable_step_share,
            cost_model: self.cost_model.as_ref().map(|stamp| stamp.to_document(words)),
            answered_from_saved_run: self.answered_from_saved_run.clone(),
            engine: self.engine,
        }
    }
}

/// A study run's report as `vike-trader research study` prints it and an older server sent it as text
/// ([`WireStudyReport`]'s words form): its reason for not saving in words, its report's tree as metric rows, each with
/// its printed `text`, and the KNOWN PART its study filled (protocol 10's step V8: its best and top points, its own
/// catalog metrics, its notes in words), each skipped when it filled none, so a study that fills none writes the text
/// it always did.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct StudyReportDocument {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest: Option<serde_json::Value>,
    /// [`WireStudyReport::not_saved`]'s words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_saved: Option<String>,
    #[serde(default)]
    pub study: String,
    pub metrics: Vec<StudyMetricDocument>,
    #[serde(default)]
    pub artifacts: Vec<WireStudyArtifact>,
    /// The report's best point ([`crate::report::ReportWire::best`]), its params by name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub best: Option<ParamscanRowSummaryDocument>,
    /// The report's top points, best first ([`crate::report::ReportWire::top`]), each its params by name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub top: Vec<ParamscanRowSummaryDocument>,
    /// The report's own metrics by catalog id ([`crate::report::ReportWire::metrics`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog_metrics: Option<TradingResultsTable>,
    /// The report's notes ([`crate::report::ReportWire::notes`]) in words.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

/// One metric as a study report document holds it: a row of [`WireStudyReport::report`]'s tree in words, its number,
/// its non-finite token (`crate::report::NonFiniteWire::tag`) and its printed `text` (the report's one renderer,
/// `crate::report::ReportNodeWire::value_text`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StudyMetricDocument {
    pub name: String,
    pub value: Option<f64>,
    pub nonfinite: Option<String>,
    pub text: String,
}

impl StudyReportDocument {
    /// **document → wire**: a reason in words carried (no stored report kept an id), each metric a node of the
    /// report's tree under its author's label, its number typed again from the document's own fields (its token read
    /// back into which non-finite value it is: the JSON's form of NaN, not words), its `text` left out; the known
    /// part's points by axis ([`rows_by_axes`]), its notes carried in their words.
    ///
    /// shortcut: points naming different params (which the study API refuses to record, so no producer writes them)
    /// cross as no point; refuse the kept answer instead if a producer ever can.
    #[must_use]
    pub fn to_wire(&self) -> WireStudyReport {
        let node = |m: &StudyMetricDocument| ReportNodeWire {
            label: ReportLabelWire::Author(m.name.clone()),
            value: match (m.value, m.nonfinite.as_deref().and_then(NonFiniteWire::of_tag)) {
                (_, Some(nonfinite)) => Some(ReportValueWire::NonFinite(nonfinite)),
                (Some(v), None) => Some(ReportValueWire::number(v)),
                (None, None) => None,
            },
            children: Vec::new(),
        };
        let points: Vec<ParamscanRowSummaryDocument> =
            self.best.iter().chain(&self.top).cloned().collect();
        let (axes, mut points) = rows_by_axes(&points).unwrap_or_default();
        let best = match self.best {
            Some(_) if !points.is_empty() => Some(points.remove(0)),
            _ => None,
        };
        let top = points;
        WireStudyReport {
            run_id: self.run_id.clone(),
            dir: self.dir.clone(),
            manifest: self.manifest.clone(),
            not_saved: self.not_saved.as_deref().map(RefusalBacktesthubLegacy::carry),
            study: self.study.clone(),
            report: ReportWire {
                kind: ReportKindWire::Study,
                axes,
                best,
                top,
                metrics: self.catalog_metrics.clone(),
                notes: self
                    .notes
                    .iter()
                    .map(|note| RefusalBacktesthubLegacy::carry(note))
                    .collect(),
                tree: self.metrics.iter().map(node).collect(),
                ..ReportWire::default()
            },
            artifacts: self.artifacts.clone(),
        }
    }

    /// **The known part in lines**, after the metric rows (`vike-trader research study`): the best and each top point as
    /// its params and the metrics it recorded (each in its catalog unit, `MetricUnit::render`, a run result's own
    /// rendering), then each of the report's own metrics, then each note. Empty for a study that filled none.
    #[must_use]
    pub fn known_lines(&self) -> Vec<String> {
        let recorded = |table: &TradingResultsTable| -> Vec<String> {
            let row =
                |(spec, value): (&vike_analytics::metric_catalog::MetricSpec, Option<f64>)| {
                    value.map(|v| format!("{} = {}", spec.id.word(), spec.unit.render(v)))
                };
            table.rows().filter_map(row).collect()
        };
        let point = |head: String, point: &ParamscanRowSummaryDocument| {
            let mut parts = vec![head];
            parts.extend(point.overrides.iter().map(|(name, value)| format!("{name}={value}")));
            if let Some(score) = point.score {
                parts.push(format!("score = {}", crate::report::number_text(score)));
            }
            parts.extend(point.report.as_ref().map(recorded).unwrap_or_default());
            parts.join("  ")
        };
        let mut out = Vec::new();
        out.extend(self.best.as_ref().map(|best| point("best:".to_string(), best)));
        out.extend(
            self.top.iter().enumerate().map(|(i, top)| point(format!("top {}:", i + 1), top)),
        );
        let catalog = self.catalog_metrics.as_ref().map(recorded).unwrap_or_default();
        out.extend(catalog.into_iter().map(|row| format!("metric {row}")));
        out.extend(self.notes.iter().map(|note| format!("note: {note}")));
        out
    }
}

impl WireStudyReport {
    /// **wire → document**, `words` the caller's renderer: what `vike-trader research study` prints, byte for byte the
    /// text an older server sent. Each valued node of the report's tree is a metric row
    /// (`crate::report::ReportWire::tree_rows`), worded by the report's one renderer.
    #[must_use]
    pub fn to_document(&self, words: &dyn Fn(&KeptError) -> Option<String>) -> StudyReportDocument {
        let metric = |(name, node): (String, &ReportNodeWire)| {
            let value = node.value.as_ref();
            StudyMetricDocument {
                name,
                value: value.and_then(ReportValueWire::number_value),
                nonfinite: match value {
                    Some(ReportValueWire::NonFinite(nonfinite)) => {
                        Some(nonfinite.tag().to_string())
                    }
                    _ => None,
                },
                text: node.value_text(words).unwrap_or_default(),
            }
        };
        let report = &self.report;
        StudyReportDocument {
            run_id: self.run_id.clone(),
            dir: self.dir.clone(),
            manifest: self.manifest.clone(),
            not_saved: self.not_saved.as_ref().map(|note| worded(note, words)),
            study: self.study.clone(),
            metrics: report.tree_rows(words).into_iter().map(metric).collect(),
            artifacts: self.artifacts.clone(),
            best: report.best.as_ref().map(|best| best.to_document(&report.axes)),
            top: report.top.iter().map(|top| top.to_document(&report.axes)).collect(),
            catalog_metrics: report.metrics.clone(),
            notes: report.notes.iter().map(|note| worded(note, words)).collect(),
        }
    }
}

#[path = "document_tests.rs"]
#[cfg(test)]
mod document_tests;
