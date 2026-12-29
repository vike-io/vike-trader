//! **A report, typed** (backtesthub protocol 10: the owner's "unified typized report" of 2026-12-14 and his ruling on
//! its shape the same day, `docs/decisions/0324-the-backtest-plane-carries-ids-on-protocol-ten-and-saved-runs-keep-their-words.md`'s
//! verdict 5). One shape for every report kind, in two parts:
//!
//! - **The known parts** every kind has: its kind ([`ReportKindWire`]), the best point and the top points with their
//!   params (a search's names once in [`ReportWire::axes`], each point its values by position and its metric table:
//!   [`ParamscanRowSummaryWire`], the summarized search's own point), its metrics keyed by catalog id
//!   (`vike_analytics::TradingResultsTable`, a scan point's table), and its notes (`KeptError`: an id and its params).
//! - **The tree** of whatever its producer emitted beyond them, a user's study included ([`ReportNodeWire`]): each node a
//!   label (a catalog metric, a catalog id, or a user study's own label, its author's text) and a typed value (a
//!   number, a percent, money, a ratio, a count, an id, a param, a time), with children.
//!
//! These are the blocks a run's summary is built of (`crate::summary::RunSummaryWire`): the metric catalog's ids
//! ([`MetricWord`]), the notes' ids (`vike_errors_table::words_of` their words), a search's points by axis.
//!
//! **No value crosses as words.** ONE renderer words a report, for the Studio, the CLI and the MCP alike
//! ([`ReportNodeWire::value_text`], [`ReportValueWire::text`], [`ReportLabelWire::text`]): a catalog metric's value in
//! its catalog unit (`vike_analytics::metric_catalog::MetricUnit::render`, which a run result's rows are rendered
//! with, so a metric reads the same in both), an id through the caller's table (`crate::document::worded`), a plain
//! number with six decimals or its non-finite token ([`number_text`]).
//!
//! A study is one kind ([`ReportWire::study`]): the study contract (`vike_user_research::StudyOutcome`) emits named
//! numbers, its report's tree, and since protocol 10's step V8 may fill the known part too (a best point and top points
//! with their params, metrics by catalog id, notes), which the backtesthub sets beside the tree
//! (`vike_backtesthub::study_files`).
//!
//! # The whole reports
//!
//! The five whole reports a profile verb answers (`crate::proto::Response::Report` and its siblings: a single
//! backtest, a parameter search, a walk-forward, a combinatorial walk-forward, a permutation test) are each a kind
//! whose typed body is the report itself ([`ReportKindWire`]'s rows), since backtesthub protocol 10's step V7: their
//! types live below this crate (`vike_analytics::results::TradingResults`, `vike_analytics::paramscan`,
//! `vike_analytics::walkforward`, `vike_analytics::permutation`). A data plan (`data.explain`) answers through
//! `Response::Report` as its own kind, typed since step V9 (`crate::data_plan::ExplainedDataPlan`). Their known parts stay empty: each body already holds its best point, its
//! metrics and its notes in full, which a copy beside it would only repeat.
//!
//! Each has a DOCUMENT, the JSON text it crossed as before protocol 10 ([`ReportWire::whole_text`]), which the CLI's
//! and the MCP's `--whole` JSON, a saved run's `report.json` and a kept answer hold, byte for byte; a kept answer's
//! text is read back typed ([`crate::json_nan::read`], [`BacktestReportWire::read_document`]).

use serde::{Deserialize, Serialize};
use vike_analytics::TradingResultsTable;
use vike_analytics::metric_catalog::{MetricUnit, spec_for};
use vike_analytics::paramscan::ParamscanReport;
use vike_analytics::permutation::PermutationTestReport;
use vike_analytics::results::TradingResults;
use vike_analytics::walkforward::{CombinatorialWalkforwardReport, WalkforwardResults};
use vike_errors::KeptError;
use vike_model::params::ParamValue;
use vike_model::time::epoch_ms_to_utc_timestamp_ms;
use vike_runs::{RunForecasts, RunSeries, RunTrades};

use crate::data_plan::ExplainedDataPlan;
use crate::document::worded;
use crate::summary::{MetricWord, ParamscanRowSummaryWire};

/// The key a whole report's document carries the saved run it was answered from under, LAST
/// ([`ReportWire::answered_from_saved_run`]).
pub const ANSWERED_FROM_KEY: &str = "answered_from_saved_run";

/// **A report of any kind** (this module's doc): its known parts, then the tree of what its producer emitted. Every
/// part a kind does not fill is skipped.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct ReportWire {
    /// What kind of report it is, a whole report's typed body with it. A JSON body reads a `null` in its numbers as
    /// NaN (`crate::json_nan`): JSON writes a non-finite number so.
    #[serde(deserialize_with = "crate::json_nan::deserialize")]
    pub kind: ReportKindWire,
    /// The names of [`Self::best`]'s and [`Self::top`]'s params, once, in their values' order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub axes: Vec<String>,
    /// The best point: its param values by [`Self::axes`] position and its metric table.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub best: Option<ParamscanRowSummaryWire>,
    /// The top points, best first, as [`Self::best`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub top: Vec<ParamscanRowSummaryWire>,
    /// The report's own metrics, keyed by catalog id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metrics: Option<TradingResultsTable>,
    /// What the report notes: each an id and its params.
    #[serde(default, skip_serializing_if = "Vec::is_empty", with = "vike_errors::code_serde::vec")]
    #[cfg_attr(feature = "ws-schema", schemars(with = "Vec<KeptError>"))]
    pub notes: Vec<KeptError>,
    /// Whatever its producer emitted beyond the known parts, in its order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tree: Vec<ReportNodeWire>,
    /// A whole report answered from a saved run (`Request::Fresh` not asked): that run's id, its document's LAST key
    /// ([`ANSWERED_FROM_KEY`]). Empty for a report the run just made.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub answered_from_saved_run: String,
}

/// The kinds of [`ReportWire`], each whole report's with its typed body (this module's doc, "The whole reports").
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub enum ReportKindWire {
    /// A study run's (`crate::study::WireStudyReport::report`).
    #[default]
    Study,
    /// A single backtest's (`crate::proto::Response::Report`): its results and the forecasts its strategy published.
    Backtest(Box<BacktestReportWire>),
    /// A profile's data plan instead of a run (`data.explain`, `crate::proto::Response::Report`): the plan, what the
    /// coverage gate and the universe rule would say about it, and their lines
    /// (`vike_backtest::run::data_plan::explain_document` builds it; its document is
    /// `crate::data_plan::ExplainedDataPlan::document`).
    DataPlan(Box<ExplainedDataPlan>),
    /// A parameter search's, ranked (`crate::proto::Response::ParamscanReport`).
    Paramscan(Box<ParamscanReport>),
    /// A walk-forward's, stitched (`crate::proto::Response::WalkforwardReport`).
    Walkforward(Box<WalkforwardResults>),
    /// A combinatorial walk-forward's paths (`crate::proto::Response::CombinatorialWalkforwardReport`).
    CombinatorialWalkforward(Box<CombinatorialWalkforwardReport>),
    /// A permutation test's (`crate::proto::Response::PermutationReport`).
    Permutation(Box<PermutationTestReport>),
}

/// **A single backtest's whole report** ([`ReportKindWire::Backtest`]): its results, then the forecasts its strategy
/// published (book W35), the two its document holds as ONE object (the results' keys, then `forecasts`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct BacktestReportWire {
    /// The run's results.
    pub results: TradingResults,
    /// The forecasts its strategy published, bounded; `None` when it published none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forecasts: Option<RunForecasts>,
    /// The run's closed trades, between the backtesthub's two halves ONLY (its sandboxed child, its saver): the hub
    /// takes them off at one point before any client reads the answer (`vike_backtesthub`'s `take_trade_ledger`).
    /// `None` on every client's connection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    // taken off before any client reads the answer (above)
    pub trade_ledger: Option<RunTrades>,
    /// The run's equity series (its curve, each slot's and the benchmark's, bounded), on the same terms as
    /// [`Self::trade_ledger`]: for the hub's saver alone, which keeps it as the saved run's `vike_runs::SERIES_SECTION`.
    /// `None` on every client's connection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    // taken off before any client reads the answer (above)
    pub series: Option<RunSeries>,
}

impl BacktestReportWire {
    /// **wire → document**, written into `w`: the results' JSON, its keys in the results' order, then `forecasts` when
    /// the strategy published any, so a run that published none is the results' own text (the trade ledger is never
    /// in it).
    pub fn write_document<W: std::io::Write>(&self, w: W) -> serde_json::Result<()> {
        #[derive(Serialize)]
        struct WithForecasts<'a> {
            #[serde(flatten)]
            results: &'a TradingResults,
            forecasts: &'a RunForecasts,
        }
        match &self.forecasts {
            None => serde_json::to_writer(w, &self.results),
            Some(forecasts) => {
                serde_json::to_writer(w, &WithForecasts { results: &self.results, forecasts })
            }
        }
    }

    /// **document → wire**: [`Self::write_document`]'s text read back, its `forecasts` key apart from the results'
    /// (`crate::json_nan`: a `null` the results wrote for a non-finite number reads as NaN). No trade ledger, no
    /// series.
    pub fn read_document(text: &str) -> serde_json::Result<Self> {
        let mut object = serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(text)?;
        let forecasts = object.remove("forecasts").map(serde_json::from_value).transpose()?;
        let results = crate::json_nan::read_value(serde_json::Value::Object(object))?;
        Ok(Self { results, forecasts, trade_ledger: None, series: None })
    }
}

/// One node of [`ReportWire::tree`]: its label, its value (none for a heading over its children), its children.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct ReportNodeWire {
    /// What the node is.
    pub label: ReportLabelWire,
    /// Its value; `None` for a heading.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<ReportValueWire>,
    /// The nodes under it, in their order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<ReportNodeWire>,
}

/// A node's label: a catalog id, or a user study's own words.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub enum ReportLabelWire {
    /// A metric of the catalog (`vike_analytics::metric_catalog::MetricId`), or a word a newer server's catalog holds.
    Metric(MetricWord),
    /// A catalog id and its params.
    Id(
        #[serde(with = "vike_errors::code_serde")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "KeptError"))]
        KeptError,
    ),
    /// A user study's own label (its metric's name): its author's text, the one label that is words.
    Author(String),
}

/// A node's value, typed: what it means, never how it reads.
///
/// ⚠ A non-finite number is [`Self::NonFinite`], never a `Number` (a JSON body cannot carry NaN or ±inf, and reads
/// it back as no number): build one through [`Self::number`] or [`Self::in_unit`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub enum ReportValueWire {
    /// A plain number.
    Number(f64),
    /// NaN or an infinity.
    NonFinite(NonFiniteWire),
    /// A fraction, read as a percent (`MetricUnit::Percent`).
    Percent(f64),
    /// Account currency (`MetricUnit::Money`).
    Money(f64),
    /// A dimensionless ratio (`MetricUnit::Ratio`).
    Ratio(f64),
    /// A whole count (`MetricUnit::Count`).
    Count(f64),
    /// A catalog id and its params.
    Id(
        #[serde(with = "vike_errors::code_serde")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "KeptError"))]
        KeptError,
    ),
    /// A param value.
    Param(ParamValue),
    /// A time, epoch milliseconds UTC.
    Timestamp(i64),
}

/// Which non-finite value a number is: IEEE-754's three.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub enum NonFiniteWire {
    /// Not a number.
    NaN,
    /// Positive infinity.
    Inf,
    /// Negative infinity.
    NegInf,
}

impl ReportKindWire {
    /// A whole report of this kind, its known parts empty (this module's doc, "The whole reports"), boxed as the five
    /// whole replies carry it.
    #[must_use]
    pub fn into_report(self) -> Box<ReportWire> {
        Box::new(ReportWire { kind: self, ..ReportWire::default() })
    }
}

impl ReportWire {
    /// **wire → document** of a whole report: the JSON text it crossed as before protocol 10, byte for byte, with
    /// [`Self::answered_from_saved_run`] as its LAST key when set. A study's report has a document of its own
    /// (`crate::document::StudyReportDocument`) and is refused here.
    pub fn whole_text(&self) -> serde_json::Result<String> {
        let mut text = Vec::new();
        self.write_whole_text(&mut text)?;
        // serde_json writes UTF-8 alone.
        let mut text = String::from_utf8(text).map_err(serde::ser::Error::custom)?;
        if !self.answered_from_saved_run.is_empty() && text.len() > 2 && text.ends_with('}') {
            text.pop();
            text.push_str(&format!(
                ",\"{ANSWERED_FROM_KEY}\":{}}}",
                serde_json::to_string(&self.answered_from_saved_run)?
            ));
        }
        Ok(text)
    }

    /// [`Self::whole_text`] written into `w` as it is made, without [`Self::answered_from_saved_run`]: so a writer that
    /// refuses to grow (a kept answer's cap) stops a report of gigabytes before it is all made.
    pub fn write_whole_text<W: std::io::Write>(&self, w: W) -> serde_json::Result<()> {
        match &self.kind {
            ReportKindWire::Study => {
                // not-a-refusal: a caller's bug (a study's report asked for a whole report's text), never a person's
                Err(serde::ser::Error::custom("a study's report is no whole report"))
            }
            ReportKindWire::Backtest(report) => report.write_document(w),
            ReportKindWire::DataPlan(plan) => serde_json::to_writer(w, &plan.document()),
            ReportKindWire::Paramscan(report) => serde_json::to_writer(w, report),
            ReportKindWire::Walkforward(report) => serde_json::to_writer(w, report),
            ReportKindWire::CombinatorialWalkforward(report) => serde_json::to_writer(w, report),
            ReportKindWire::Permutation(report) => serde_json::to_writer(w, report),
        }
    }

    /// **A study's report**: every metric it emitted (`vike_user_research::StudyOutcome::metrics`), in its order, a node
    /// of the tree under its author's label.
    #[must_use]
    pub fn study(metrics: &[(String, f64)]) -> Self {
        let node = |(name, value): &(String, f64)| ReportNodeWire {
            label: ReportLabelWire::Author(name.clone()),
            value: Some(ReportValueWire::number(*value)),
            children: Vec::new(),
        };
        Self {
            kind: ReportKindWire::Study,
            tree: metrics.iter().map(node).collect(),
            ..Self::default()
        }
    }

    /// The tree's valued nodes, depth first, each with its label's words, a child's after its parents' and ` / `.
    ///
    /// shortcut: the known parts are not among them (a study, the one kind built, fills none); a screen that shows a
    /// kind which fills them renders them beside these.
    #[must_use]
    pub fn tree_rows(
        &self,
        words: &dyn Fn(&KeptError) -> Option<String>,
    ) -> Vec<(String, &ReportNodeWire)> {
        fn walk<'a>(
            nodes: &'a [ReportNodeWire],
            prefix: &str,
            words: &dyn Fn(&KeptError) -> Option<String>,
            out: &mut Vec<(String, &'a ReportNodeWire)>,
        ) {
            for node in nodes {
                let label = node.label.text(words);
                let label = if prefix.is_empty() { label } else { format!("{prefix} / {label}") };
                if node.value.is_some() {
                    out.push((label.clone(), node));
                }
                walk(&node.children, &label, words, out);
            }
        }
        let mut out = Vec::new();
        walk(&self.tree, "", words, &mut out);
        out
    }
}

impl ReportNodeWire {
    /// **Its value in words**, `None` for a heading: a catalog metric's plain number in the catalog's unit (the very
    /// rendering of a run result's row, `vike_analytics::TradingResultsTable::rendered_rows`), any other value as
    /// [`ReportValueWire::text`] words it.
    #[must_use]
    pub fn value_text(&self, words: &dyn Fn(&KeptError) -> Option<String>) -> Option<String> {
        let value = self.value.as_ref()?;
        Some(match (&self.label, value) {
            (ReportLabelWire::Metric(MetricWord::Known(id)), ReportValueWire::Number(v)) => {
                spec_for(*id).unit.render(*v)
            }
            _ => value.text(words),
        })
    }
}

impl ReportLabelWire {
    /// Its words: a metric's catalog word, an id through `words` (`crate::document::worded`), an author's own text.
    #[must_use]
    pub fn text(&self, words: &dyn Fn(&KeptError) -> Option<String>) -> String {
        match self {
            Self::Metric(word) => word.word().to_string(),
            Self::Id(note) => worded(note, words),
            Self::Author(text) => text.clone(),
        }
    }
}

impl ReportValueWire {
    /// `v` as a plain number: [`Self::Number`], or [`Self::NonFinite`] for NaN and ±inf.
    #[must_use]
    pub fn number(v: f64) -> Self {
        NonFiniteWire::of(v).map_or(Self::Number(v), Self::NonFinite)
    }

    /// `v` in the catalog's `unit`, or [`Self::NonFinite`] for NaN and ±inf.
    #[must_use]
    pub fn in_unit(unit: MetricUnit, v: f64) -> Self {
        if let Some(nonfinite) = NonFiniteWire::of(v) {
            return Self::NonFinite(nonfinite);
        }
        match unit {
            MetricUnit::Money => Self::Money(v),
            MetricUnit::Percent => Self::Percent(v),
            MetricUnit::Ratio => Self::Ratio(v),
            MetricUnit::Count => Self::Count(v),
        }
    }

    /// The number it holds (a plain number or one in a unit), else `None`.
    #[must_use]
    pub fn number_value(&self) -> Option<f64> {
        match self {
            Self::Number(v)
            | Self::Percent(v)
            | Self::Money(v)
            | Self::Ratio(v)
            | Self::Count(v) => Some(*v),
            Self::NonFinite(_) | Self::Id(_) | Self::Param(_) | Self::Timestamp(_) => None,
        }
    }

    /// **Its words, the ONE renderer of a report value**: a plain number by [`number_text`], a unit's number by
    /// `MetricUnit::render` (the metric catalog's), an id through `words`, a param as its TOML text, a time as
    /// RFC-3339 UTC with its milliseconds.
    #[must_use]
    pub fn text(&self, words: &dyn Fn(&KeptError) -> Option<String>) -> String {
        match self {
            Self::Number(v) => number_text(*v),
            Self::NonFinite(nonfinite) => nonfinite.tag().to_string(),
            Self::Percent(v) => MetricUnit::Percent.render(*v),
            Self::Money(v) => MetricUnit::Money.render(*v),
            Self::Ratio(v) => MetricUnit::Ratio.render(*v),
            Self::Count(v) => MetricUnit::Count.render(*v),
            Self::Id(note) => worded(note, words),
            Self::Param(value) => value.to_string(),
            Self::Timestamp(ms) => epoch_ms_to_utc_timestamp_ms(*ms),
        }
    }
}

impl NonFiniteWire {
    /// Which non-finite value `v` is, or `None` for an ordinary number.
    #[must_use]
    pub fn of(v: f64) -> Option<Self> {
        if v.is_nan() {
            Some(Self::NaN)
        } else if v == f64::INFINITY {
            Some(Self::Inf)
        } else if v == f64::NEG_INFINITY {
            Some(Self::NegInf)
        } else {
            None
        }
    }

    /// Its token, IEEE-754's own name: what every surface prints for it and a study's saved documents hold
    /// (`vike_studio_core::study_run::nonfinite_tag`).
    #[must_use]
    pub fn tag(self) -> &'static str {
        match self {
            Self::NaN => "NaN",
            Self::Inf => "inf",
            Self::NegInf => "-inf",
        }
    }

    /// The one of [`Self::tag`]'s tokens `tag` is (a saved document's JSON), else `None`.
    #[must_use]
    pub fn of_tag(tag: &str) -> Option<Self> {
        [Self::NaN, Self::Inf, Self::NegInf].into_iter().find(|n| n.tag() == tag)
    }
}

/// **A plain number as every surface prints it** (a study's metric in the Studio's Research pane,
/// `vike-trader research study` and the `vike-study` runner): six decimals, or its non-finite token, never a number a
/// non-finite value was rounded into.
#[must_use]
pub fn number_text(v: f64) -> String {
    NonFiniteWire::of(v).map_or_else(|| format!("{v:.6}"), |nonfinite| nonfinite.tag().to_string())
}

#[path = "report_tests.rs"]
#[cfg(test)]
mod report_tests;
