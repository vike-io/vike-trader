//! **A Studio run's SUMMARY**: what the Studio shows of a run, made from the whole answer beside the
//! data, so the whole answer never crosses the wire (decision
//! `docs/decisions/0078-one-backtest-path-studios-local-backend-is-deleted.md`'s amendment of 2026-11-16).
//!
//! # Why
//!
//! A whole answer is every bar's equity, its timestamp and every closed trade: 2.8 MB of JSON for the
//! "SMA cross" template over binance BTCUSDT 15m (66,786 bars, 2,194 trades), measured on the CI box on
//! 2026-11-16. It computed in 2.6 s and crossed the owner's link in about 76 s. A param scan answered
//! that much per grid point, so about 24 points passed the frame cap
//! (`vike_hub_protocol::frame::MAX_FRAME_LEN`) and failed at the write.
//!
//! # What a summary carries
//!
//! - the results table every metric the Performance tab shows is rendered from ([`RunSummaryWire::results`],
//!   [`RunSummaryWire::rendered_rows`]), and the results' one label ([`RunSummaryWire::source_label`]);
//! - the three numbers a pane colours or ranks by, the PSR, and the return histogram the
//!   Distribution tab draws, all computed over the WHOLE curve;
//! - the equity curve thinned to about [`CURVE_POINTS`] points by [`downsample`], which keeps every
//!   bucket's lowest and highest point, both ends and the span of the maximum drawdown, so the
//!   drawdown read off the thinned curve is the whole curve's, exactly; each kept point's timestamp rides beside
//!   it ([`RunSummaryWire::curve_timestamp`]), so a chart's date axis is exact.
//!
//! The trades stay on the server. The daemon holds them under [`RunSummaryWire::run`] and
//! `Request::ReadTrades` pages them ([`TRADES_PAGE_SIZE`] a page). A Studio's param scan is a profile search (below)
//! that the Studio reads as its table of [`ParamscanPointWire`]s ([`ParamscanSummaryWire::of_profile`]); a point's own
//! summary, the best one's included, is that point run as a profile (`Request::RunBacktest`, summarized), since the
//! research-cloud plan's row 5.4 retired the Studio's own scan and its `ReadPoint`.
//!
//! A PROFILE's parameter search (`Request::RunParamscanProfile`, the CLI's and the MCP tool's) is summarized point by
//! point too (decision 0078's amendment of 2026-11-19): each point's overrides and metric table
//! ([`ParamscanRowSummaryWire`]), no trade and no curve, in pages ([`ParamscanProfileSummaryWire`],
//! [`ParamscanRowsPageWire`]), and its report, every point's row, in the run the backtesthub saved. A whole search
//! answer was every point's whole report in one frame, and past about 60 to 180 points of a real strategy it passed
//! the frame cap and the search failed. Since 2026-12-29 a point computes only what a search ranks and prints, its
//! Sharpe, return, final equity, trade count and drawdown (`vike_analytics::results::TradingResults::from_record_search_point`,
//! the owner's ruling): its whole report is that point run as a profile, as the best one's always was.
//!
//! So does a single run's WHOLE equity curve (decision 0078's amendment of 2026-11-18): the daemon holds
//! it beside the trades and keeps it in the run it saves ([`RunSummaryWire::saved_run`]), and
//! `Request::ReadCurve` pages it ([`CurvePageWire`], [`CURVE_PAGE_SIZE`] steps a page), so a run of any
//! length reads back whole with no frame carrying it whole.
//!
//! # One summarizer for both sides
//!
//! [`summarize`] runs over a whole answer, over the record `crate::wire_record::from_wire_record` decodes.
//! [`summarize_record`] runs on the backtesthub over a Studio run or a summarized `RunBacktest`, over
//! the FULL record the run answered (decision 0078's amendment of 2026-11-19): the decoded record has
//! no closed-trade block, four simulator counters at zero and its refusals capped, so a summary of it
//! said less than the run's saved report. Both are one fold (`summarize_from`), and both make the summary's
//! DOCUMENT (`crate::document::RunSummaryDocument`, the words with their ids beside them), which the backtesthub saves
//! and answers as the wire's [`RunSummaryWire`] (protocol 10).

use serde::{Deserialize, Serialize};
use vike_analytics::metric_catalog::MetricId;
use vike_analytics::metrics;
use vike_analytics::overfit::psr_of_curve;
use vike_analytics::results::TradingResults;
use vike_analytics::walkforward::WalkforwardResultsStep;
use vike_analytics::zero_trade::{DenialDetail, group_denials};
use vike_analytics::{TradingRecord, TradingResultsTable};
use vike_errors::KeptError;
use vike_math::statistics::equal_width_bin;
use vike_model::Trade;
use vike_model::params::ParamValue;
use vike_model::run_request::engine::RunEngine;

use crate::document::{ParamscanRowSummaryDocument, RunSummaryDocument, rows_by_axes, stored_ids};
use crate::refusals::RefusalBacktesthub;
use crate::wire_record::from_wire_record;
use crate::wire_studio::{CostModelStampWire, TradingRecordWire, WalkforwardResultsWire};

/// About how many points a summary's curve keeps ([`downsample`]): a chart is a couple of thousand
/// pixels wide, so more points draw nothing more.
pub const CURVE_POINTS: usize = 2000;

/// The trades a page carries when the caller names no size: one screen of the Trades tab.
pub const TRADES_PAGE_SIZE: usize = 200;

/// The most trades one page may carry, whatever the caller asks for.
pub const TRADES_PAGE_SIZE_MAX: usize = 1000;

/// The steps a page of a whole equity curve carries when the caller names no size ([`CurvePageWire`]):
/// about 3.5 MB of JSON.
pub const CURVE_PAGE_SIZE: usize = 100_000;

/// The most steps one curve page may carry, whatever the caller asks for: a step's JSON is at most
/// about 46 bytes (a 20-digit timestamp, a 24-character float and two commas), so a page stays near 23 MB,
/// a third of the hub frame cap (`vike_hub_protocol::frame::MAX_FRAME_LEN`).
pub const CURVE_PAGE_SIZE_MAX: usize = 500_000;

/// How many bins the Distribution tab's return histogram has.
pub const HISTOGRAM_BINS: usize = 21;

/// A summary row's id ([`RunSummaryWire::rendered_rows`]): a catalog metric this build holds, or a word it holds none for
/// (the INVALID row, a newer server's metric), KEPT and shown as it came, never dropped. It crosses as its word
/// either way, so its bytes are the `String`'s it replaced, JSON and msgpack alike.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema), schemars(with = "String"))]
pub enum MetricWord {
    Known(MetricId),
    Unknown(String),
}

impl MetricWord {
    /// `word` as a row id: the metric it names, else the word itself.
    pub fn of(word: &str) -> Self {
        MetricId::from_word(word).map_or_else(|| Self::Unknown(word.to_string()), Self::Known)
    }

    /// The word it crosses as, [`MetricId::word`] for a known metric.
    pub fn word(&self) -> &str {
        match self {
            Self::Known(id) => id.word(),
            Self::Unknown(word) => word,
        }
    }

    /// The metric it names, `None` for a word this build holds none for.
    pub fn id(&self) -> Option<MetricId> {
        match self {
            Self::Known(id) => Some(*id),
            Self::Unknown(_) => None,
        }
    }
}

/// A row id against its word, as a reader looks a row up by it.
impl PartialEq<str> for MetricWord {
    fn eq(&self, word: &str) -> bool {
        self.word() == word
    }
}

impl Serialize for MetricWord {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.word())
    }
}

impl<'de> Deserialize<'de> for MetricWord {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Word;
        impl serde::de::Visitor<'_> for Word {
            type Value = MetricWord;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a metric's word")
            }
            fn visit_str<E: serde::de::Error>(self, word: &str) -> Result<MetricWord, E> {
                Ok(MetricWord::of(word))
            }
            fn visit_string<E: serde::de::Error>(self, word: String) -> Result<MetricWord, E> {
                Ok(MetricId::from_word(&word).map_or(MetricWord::Unknown(word), MetricWord::Known))
            }
        }
        deserializer.deserialize_str(Word)
    }
}

/// One run as the Studio shows it, on the wire (protocol 10: ids and numbers, no words a screen did not ask for).
/// [`summarize`] makes its document (`crate::document::RunSummaryDocument`), which the backtesthub answers as this
/// (`RunSummaryDocument::to_wire`); an edge prints it as that document again (`Self::to_document`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct RunSummaryWire {
    /// The run `Request::ReadTrades` and `Request::ReadCurve` read this summary's trades and whole curve by: its
    /// job's id, which is the id of the run the backtesthub saved (decision 0078's amendment of 2026-12-10 on
    /// reads), read from the daemon's memory or from that saved run. Empty when nothing holds them on a server (a
    /// whole answer summarized by its reader, its trades in hand).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub run: String,
    /// The id of the run the backtesthub SAVED under its runs root for this single run (decision 0078's
    /// amendment of 2026-11-18): [`Self::run`] since the job's id is its saved run's. Empty when nothing
    /// was saved, and on a scan's points.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub saved_run: String,
    /// Which point of a param scan this is; `None` for a single run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub point: Option<usize>,
    /// The run is INVALID: its equity reached zero (`vike_analytics::record::NoteAnalyticsInvalid`, naming the day;
    /// an older saved run's words carried). Its rows then open with the INVALID row and keep only money and counts,
    /// and its Sharpe, return, PSR and return histogram are left out. Skipped when `None`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "vike_errors::code_serde::option"
    )]
    #[cfg_attr(feature = "ws-schema", schemars(with = "Option<KeptError>"))]
    pub invalid: Option<KeptError>,
    /// The annualized Sharpe (`vike_analytics::metrics::sharpe` at the slice's factor), `None` when
    /// not finite: the number a param scan ranks and colours by.
    pub sharpe: Option<f64>,
    /// The fractional return from the first equity to the last, `None` when not finite.
    pub total_return: Option<f64>,
    /// The equity at the end of the run.
    pub final_equity: f64,
    /// How many trades closed: the length of the list `Request::ReadTrades` pages.
    pub n_trades: usize,
    /// P(true Sharpe > 0) over the whole curve (`vike_analytics::overfit::psr_of_curve`), `None` when
    /// not finite: the Validation tab's PSR row.
    pub probabilistic_sharpe: Option<f64>,
    /// The equity curve thinned by [`downsample`]: `(step index, equity)` pairs in step order. Plain msgpack, not
    /// columns: about 2,000 points, which `crate::msgpack_body::table`'s two passes cost more than they save
    /// (measured: the JOAT summary took 728 µs to encode and decode with them, against 308 µs as JSON).
    pub curve: Vec<(usize, f64)>,
    /// Each [`Self::curve`] point's timestamp (epoch ms), in its order, so a chart draws the curve, and the
    /// drawdown read off it, on a date axis (2026-11-20). Empty when the run tracked none, and absent from an
    /// older server's frame: the client then draws step numbers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub curve_timestamp: Vec<i64>,
    /// How many steps the whole curve has.
    pub curve_len: usize,
    /// The per-bar return histogram over the whole curve.
    pub returns_histogram: ReturnsHistogramWire,
    /// Each reason the run refused an order, how many times and when, in first-seen order. **The summary's one list
    /// of its denials** (decision 0078's amendments of 2026-11-19 and 2026-12-13): a row is a refusal's catalog id
    /// with its figures masked (`vike_analytics::zero_trade::group_denials`), so a refusal whose sentence names its
    /// own quantity is one row, and [`Self::results`]' honesty block carries none. Protocol 10 folds the label
    /// list and its details into this one typed list: every example says its refusal (`says`), an older saved run's
    /// sentence carried. A screen words each row through `vike_analytics::zero_trade::denial_row_sentence`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refused: Vec<RefusedRowWire>,
    /// What the run found wrong with its data and ran anyway, each line its note (an older saved run's words, and a
    /// line its producer kept no id for, carried).
    #[serde(default, skip_serializing_if = "Vec::is_empty", with = "vike_errors::code_serde::vec")]
    #[cfg_attr(feature = "ws-schema", schemars(with = "Vec<KeptError>"))]
    pub data_warnings: Vec<KeptError>,
    /// What the run was costed under (decision 0063), as the whole answer stated it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_model: Option<CostModelStampWire>,
    /// The strategy file the run ran and the sha256 of its text, as the whole answer stated them.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub strategy_file: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub strategy_sha256: String,
    /// **The one label of these results** (`vike_analytics::record::NoteAnalyticsLabel`, from
    /// `vike_analytics::results::TradingResults::source_label_note` with the strategy file attached):
    /// `backtest <file> <from> – <to> UTC` in words, the words every view heads the same results with (the owner,
    /// 2026-11-17), `vike-trader report run:` included. The Studio's results header shows it. Absent from a frame that
    /// carries none. A chart's date axis reads [`Self::curve_timestamp`], never this.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "vike_errors::code_serde::option"
    )]
    #[cfg_attr(feature = "ws-schema", schemars(with = "Option<KeptError>"))]
    pub source_label: Option<KeptError>,
    /// **The results table every metric row is rendered from** ([`Self::rendered_rows`]), without its trades and
    /// curves (the closed-trade block's rows, open lots and buy-and-hold line are emptied), so the Studio's "Compare
    /// all" holds two runs side by side through the ONE comparison,
    /// `vike_analytics::results_comparison::TradingResultsComparison` (decision 0078's amendment of
    /// 2026-11-18, the owner's word of 2026-11-19). Every summary the backtesthub answers carries it (a kept answer
    /// whose document holds none is answered again, `vike_backtesthub`'s `answer_from_saved`); `None` only in a value
    /// a test builds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub results: Option<TradingResults>,
    /// The id of the saved run this answer was read back from, when the backtesthub answered an IDENTICAL request from
    /// the run it saved instead of running it again (decision 0078's amendment of 2026-11-20): "answered from saved run
    /// <id>". Empty for an answer just computed; absent from an older server's frame, and skipped when empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub answered_from_saved_run: String,
}

impl RunSummaryWire {
    /// **The Performance tab's rows**: every metric-catalog row of [`Self::results`] as `(id, rendered text)`, in
    /// catalog order (`vike_analytics::results::TradingResults::rendered_rows`, the rows the backtesthub's document
    /// rendered from the same table, byte for byte), an INVALID run's opening with its INVALID row. Empty without
    /// results.
    #[must_use]
    pub fn rendered_rows(&self) -> Vec<(MetricWord, String)> {
        let rows = self.results.as_ref().map(TradingResults::rendered_rows).unwrap_or_default();
        rows.into_iter().map(|(id, text)| (MetricWord::of(id), text)).collect()
    }
}

/// **One row of a summary's refused orders** ([`RunSummaryWire::refused`]): how many orders its refusal refused,
/// and when, with its examples, each saying its refusal.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct RefusedRowWire {
    /// How many orders the row's refusal refused.
    pub count: u64,
    /// When the first and the last were refused, and a few examples (`vike_analytics::zero_trade::group_denials`).
    pub detail: DenialDetail,
}

impl RefusedRowWire {
    /// The row's label as `vike_analytics::zero_trade::group_denials` writes it for a typed refusal, its first
    /// example's id number in decimal: a document's `refused` label, and what a screen shows for a refusal it has no
    /// words for. Empty for a row with no example.
    #[must_use]
    pub fn label(&self) -> String {
        let says = self.detail.examples.first().and_then(|example| example.says.as_ref());
        says.map(|says| says.id().0.to_string()).unwrap_or_default()
    }
}

/// The per-bar returns of a run, binned: [`HISTOGRAM_BINS`] bins of width `width` from `low`.
/// `counts` is empty when the curve has fewer than two points (there is no return to bin).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct ReturnsHistogramWire {
    /// The lowest return, the first bin's left edge.
    pub low: f64,
    /// Each bin's width.
    pub width: f64,
    /// How many returns fall in each bin, left to right.
    pub counts: Vec<u64>,
}

impl ReturnsHistogramWire {
    /// `returns` in [`HISTOGRAM_BINS`] bins over `[min, max]`: the fold the Distribution tab ran in the
    /// desktop, moved here with the curve it needs. A width under `1e-9` is held at `1e-9`, so a flat
    /// curve's returns land in the first bin rather than dividing by zero.
    pub fn of(returns: &[f64]) -> Self {
        if returns.is_empty() {
            return Self::default();
        }
        let (low, high) =
            returns.iter().fold((f64::MAX, f64::MIN), |(a, b), &x| (a.min(x), b.max(x)));
        let width = ((high - low) / HISTOGRAM_BINS as f64).max(1e-9);
        let mut counts = vec![0u64; HISTOGRAM_BINS];
        for &x in returns {
            counts[equal_width_bin(x, low, width, HISTOGRAM_BINS)] += 1;
        }
        Self { low, width, counts }
    }
}

/// One point of a param scan: its overrides and the numbers the scan table prints.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParamscanPointWire {
    /// The values of the overrides that produced this point, by position in [`ParamscanSummaryWire::axes`]
    /// ([`point_overrides`] names them).
    pub values: Vec<ParamValue>,
    /// [`RunSummaryWire::sharpe`] of the point.
    pub sharpe: Option<f64>,
    /// [`RunSummaryWire::total_return`] of the point.
    pub total_return: Option<f64>,
    /// [`RunSummaryWire::final_equity`] of the point.
    pub final_equity: f64,
    /// [`RunSummaryWire::n_trades`] of the point.
    pub n_trades: usize,
    /// The point's maximum drawdown, a positive fraction of the peak (its results' `max_drawdown`, the
    /// number [`RunSummaryWire::results`] of the point carries), `None` when not finite and in an older
    /// server's frame (2026-11-20).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_drawdown: Option<f64>,
    /// Why the point is INVALID, in words (its results table's, the words of [`RunSummaryWire::invalid`]): the scan
    /// table says INVALID for it, and the harness ranked it after every valid point, never by its Sharpe.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invalid: Option<String>,
}

impl ParamscanPointWire {
    /// The point a profile search's `row` is: its metric table's numbers, and a point that FAILED (no table) read
    /// as INVALID with the search's own words for it, so the scan table shows it rather than dropping it.
    pub fn of_row(row: &ParamscanRowSummaryWire) -> Self {
        let metric = |id| row.report.as_ref().and_then(|table| table.metric(id)).and_then(finite);
        let invalid = match &row.report {
            Some(table) => table.invalid.clone(),
            None => Some(format!(
                "the point failed: {}",
                row.error.as_deref().unwrap_or("it left no result")
            )),
        };
        // An invalid point is never ranked by its Sharpe or return, as `RunSummaryWire::invalid` says.
        let valid = |v: Option<f64>| v.filter(|_| invalid.is_none());
        Self {
            values: row.values.clone(),
            sharpe: valid(metric(MetricId::Sharpe)),
            total_return: valid(metric(MetricId::TotalReturn)),
            final_equity: metric(MetricId::FinalEquity).unwrap_or(0.0),
            // A count the table holds as a number, whole by construction.
            n_trades: metric(MetricId::NTrades).map_or(0, |n| n as usize),
            max_drawdown: metric(MetricId::MaxDrawdown),
            invalid,
        }
    }

    /// The point `summary` is, under the overrides of `values` (by position in its scan's axes).
    pub fn of(values: Vec<ParamValue>, summary: &RunSummaryWire) -> Self {
        Self {
            values,
            sharpe: summary.sharpe,
            total_return: summary.total_return,
            final_equity: summary.final_equity,
            n_trades: summary.n_trades,
            max_drawdown: summary.results.as_ref().and_then(|results| finite(results.max_drawdown)),
            invalid: summary.results.as_ref().and_then(|results| results.invalid.clone()),
        }
    }
}

/// A param scan as the Studio shows it: every point's numbers, ranked best-first as the search ranked them, and the
/// best point's whole summary. Built by the Studio from a profile search's summary ([`Self::of_profile`]); no verb
/// answers it since the research-cloud plan's row 5.4 retired the Studio's own scan (its serde stays, a value the
/// Studio may keep). `dsr`/`pbo` are `None` when not assessed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParamscanSummaryWire {
    /// The run the backtesthub SAVED for the search ([`ParamscanProfileSummaryWire::saved_run`]): every point whole
    /// in its `report.json`. Empty when nothing was saved.
    pub run: String,
    /// The profile TEXT the search ran, its grid included: a point is opened by running this profile at the point's
    /// overrides (`vike_studio_core::studio_profile::point_profile`). Empty in a value from before the field.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub profile: String,
    /// The scan's knob names, once: a point's [`ParamscanPointWire::values`] by position
    /// ([`ParamscanProfileSummaryWire::axes`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub axes: Vec<String>,
    /// Every point, best first. Columns in a msgpack body ([`crate::msgpack_body`]).
    #[serde(with = "crate::msgpack_body::table")]
    pub points: Vec<ParamscanPointWire>,
    /// The best point's summary; `None` when the scan has no point.
    pub best: Option<RunSummaryWire>,
    /// Deflated Sharpe across the points, `None` when not finite.
    pub dsr: Option<f64>,
    /// Probability of backtest overfitting, `None` when not assessable.
    pub pbo: Option<f64>,
    /// The best point's index in [`Self::points`] (always 0: the points are ranked).
    pub best_index: usize,
    /// What the scan's points were costed under.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_model: Option<CostModelStampWire>,
    /// The id of the saved run this answer was read back from, when the backtesthub answered an IDENTICAL request from
    /// the run it saved instead of running it again (decision 0078's amendment of 2026-11-20): "answered from saved run
    /// <id>". Empty for an answer just computed; absent from an older server's frame, and skipped when empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub answered_from_saved_run: String,
    /// The kind of backtest every point was ([`ParamscanProfileSummaryWire::engine`]): the scan's label when it is
    /// the vectorized kernel. Absent for an event scan, and from a value kept before the label.
    #[serde(default, skip_serializing_if = "RunEngine::is_events")]
    pub engine: RunEngine,
}

impl ParamscanSummaryWire {
    /// The scan a profile `search` (every page of its rows read) is, run as `profile`, with `best`, the summary of its
    /// first row run alone (`None` when it has no row, or that run was refused): the scan's cost stamp is the best
    /// point's, every point having been costed under the one profile.
    pub fn of_profile(
        search: ParamscanProfileSummaryWire,
        best: Option<RunSummaryWire>,
        profile: String,
    ) -> Self {
        let overfit = search.overfit.as_ref();
        Self {
            points: search.rows.iter().map(ParamscanPointWire::of_row).collect(),
            dsr: overfit.and_then(|o| o.deflated_sharpe).and_then(finite),
            pbo: overfit.and_then(|o| o.pbo).and_then(finite),
            best_index: 0,
            cost_model: best.as_ref().and_then(|b| b.cost_model.clone()),
            best,
            run: search.saved_run,
            profile,
            axes: search.axes,
            answered_from_saved_run: search.answered_from_saved_run,
            engine: search.engine,
        }
    }
}

/// A walk-forward as the Studio shows it: the whole answer with its stitched out-of-sample curve
/// thinned by [`downsample`]. A step carries everything known of it (its range, its own results and
/// the parameters it chose), and `overall` the walk's results (its data warnings among them), so
/// there is no step detail to ask for.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct WalkforwardSummaryWire {
    /// Every step, in split order.
    pub steps: Vec<WalkforwardResultsStep>,
    /// The whole walk's results over the stitched curve, computed from the WHOLE curve.
    pub overall: TradingResults,
    /// The stitched out-of-sample equity curve, thinned: `(step index, equity)` pairs (plain msgpack, as
    /// [`RunSummaryWire::curve`]).
    pub equity_curve: Vec<(usize, f64)>,
    /// Each [`Self::equity_curve`] point's timestamp (epoch ms), as [`RunSummaryWire::curve_timestamp`]; empty when
    /// the walk kept none, and absent from an older server's frame.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub equity_curve_timestamp: Vec<i64>,
    /// How many samples the stitched curve has.
    pub equity_curve_len: usize,
    /// The share of steps profitable out of sample.
    pub profitable_step_share: f64,
    /// What the windows were costed under.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_model: Option<CostModelStampWire>,
    /// The id of the saved run this answer was read back from, when the backtesthub answered an IDENTICAL request from
    /// the run it saved instead of running it again (decision 0078's amendment of 2026-11-20): "answered from saved run
    /// <id>". Empty for an answer just computed; absent from an older server's frame, and skipped when empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub answered_from_saved_run: String,
    /// Which engine made every step when it is not an event run ([`WalkforwardResultsWire::engine`]): a walk of the
    /// vectorized kernel is LABELLED on every view of it. Absent for an event walk and from an older server's frame.
    #[serde(default, skip_serializing_if = "RunEngine::is_events")]
    pub engine: RunEngine,
}

impl WalkforwardSummaryWire {
    /// The whole walk-forward answer, its curve thinned.
    pub fn of(whole: WalkforwardResultsWire) -> Self {
        let equity_curve = downsample(&whole.equity_curve, CURVE_POINTS);
        Self {
            equity_curve_timestamp: kept_timestamps(
                &equity_curve,
                &whole.equity_timestamp,
                whole.equity_curve.len(),
            ),
            equity_curve,
            equity_curve_len: whole.equity_curve.len(),
            steps: whole.steps,
            overall: whole.overall,
            profitable_step_share: whole.profitable_step_share,
            cost_model: whole.cost_model,
            answered_from_saved_run: String::new(),
            engine: whole.engine,
        }
    }
}

/// One page of a held run's trades, in close order.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct TradesPageWire {
    /// How many trades the run holds in all.
    pub total: usize,
    /// Which page this is, from 0.
    pub page: usize,
    /// The page size it was cut at.
    pub page_size: usize,
    /// The page's trades. Columns in a msgpack body ([`crate::msgpack_body`]).
    #[serde(with = "crate::msgpack_body::table")]
    #[cfg_attr(feature = "ws-schema", schemars(with = "Vec<Trade>"))]
    pub trades: Vec<Trade>,
}

impl TradesPageWire {
    /// Page `page` of `trades`, `page_size` a page (0 means [`TRADES_PAGE_SIZE`], and more than
    /// [`TRADES_PAGE_SIZE_MAX`] is held there). A page past the end is empty.
    pub fn of(trades: &[Trade], page: usize, page_size: usize) -> Self {
        let page_size = match page_size {
            0 => TRADES_PAGE_SIZE,
            n => n.min(TRADES_PAGE_SIZE_MAX),
        };
        let start = page.saturating_mul(page_size).min(trades.len());
        let end = start.saturating_add(page_size).min(trades.len());
        Self { total: trades.len(), page, page_size, trades: trades[start..end].to_vec() }
    }
}

/// One page of a run's WHOLE equity curve, in step order (`Request::ReadCurve`'s answer, decision 0078's
/// amendment of 2026-11-18): the pages of a curve, put end to end, are the curve the run computed, bit
/// for bit, and no frame carries more than one page of it.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct CurvePageWire {
    /// How many steps the whole curve has.
    pub total: usize,
    /// Which page this is, from 0.
    pub page: usize,
    /// The page size it was cut at.
    pub page_size: usize,
    /// The page's equities. One column in a msgpack body ([`crate::msgpack_body`]).
    #[serde(with = "crate::msgpack_body::f64_column")]
    #[cfg_attr(feature = "ws-schema", schemars(with = "Vec<f64>"))]
    pub equity: Vec<f64>,
    /// The page's timestamps, aligned to [`Self::equity`]; empty when the run tracked none. One column in a
    /// msgpack body.
    #[serde(with = "crate::msgpack_body::i64_column")]
    #[cfg_attr(feature = "ws-schema", schemars(with = "Vec<i64>"))]
    pub timestamp: Vec<i64>,
}

impl CurvePageWire {
    /// Page `page` of the curve `equity` (with its `timestamp`s, or none), `page_size` steps a page (0
    /// means [`CURVE_PAGE_SIZE`], and more than [`CURVE_PAGE_SIZE_MAX`] is held there). A page past the
    /// end is empty.
    pub fn of(equity: &[f64], timestamp: &[i64], page: usize, page_size: usize) -> Self {
        let page_size = match page_size {
            0 => CURVE_PAGE_SIZE,
            n => n.min(CURVE_PAGE_SIZE_MAX),
        };
        let cut = |len: usize| {
            let start = page.saturating_mul(page_size).min(len);
            start..start.saturating_add(page_size).min(len)
        };
        Self {
            total: equity.len(),
            page,
            page_size,
            equity: equity[cut(equity.len())].to_vec(),
            timestamp: timestamp[cut(timestamp.len())].to_vec(),
        }
    }
}

/// The rows a page of a summarized parameter search carries when the caller names no size
/// ([`ParamscanRowsPageWire`]): a row's metric table is at most about 3 kB of JSON (99 catalog numbers with the
/// closed-trade block), so a page is at most about 3 MB.
pub const PARAMSCAN_ROWS_PAGE_SIZE: usize = 1000;

/// The most rows one page of a summarized parameter search may carry, whatever the caller asks for: about 15 MB
/// of JSON, a quarter of the hub frame cap (`vike_hub_protocol::frame::MAX_FRAME_LEN`).
pub const PARAMSCAN_ROWS_PAGE_SIZE_MAX: usize = 5_000;

/// The most points one exhaustive parameter grid may expand to, each a backtest: ten pages of
/// [`PARAMSCAN_ROWS_PAGE_SIZE_MAX`] rows. The harness refuses a larger grid in words before it allocates one
/// (`vike_backtest::search::paramscan::expand_paramscan_overrides`), and the Studio refuses to send one. Two
/// rows of `1..5000` were 25 million points and gigabytes on the backtest server.
pub const PARAMSCAN_POINTS_MAX: usize = 50_000;

/// **One point of a SUMMARIZED parameter search** (decision 0078's amendment of 2026-11-19, the owner's "do 1-7"):
/// `vike_analytics::paramscan::ParamscanRow` without its trades, curves and lists, its overrides' names said
/// once by its page ([`ParamscanProfileSummaryWire::axes`], [`ParamscanRowsPageWire::axes`]; protocol 10). Its
/// document (`crate::document::ParamscanRowSummaryDocument`) keeps the whole row's keys, so a reader of the whole
/// report's `rows[].overrides`, `rows[].report.<metric>`, `rows[].error` and `rows[].score` reads it too; only the
/// report's nested blocks are gone. The whole point is the saved run's ([`ParamscanProfileSummaryWire::saved_run`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct ParamscanRowSummaryWire {
    /// The values of the overrides that produced this point, by position in its page's `axes` ([`point_overrides`]
    /// names them).
    pub values: Vec<ParamValue>,
    /// The point's metric table: every metric-catalog number its report carries, keyed by catalog id
    /// (`vike_analytics::TradingResultsTable::from_report`), so a search ranks and prints its Sharpe, return,
    /// drawdown, trade count, profit factor and the rest without its trades. A searched point's report carries its
    /// scalars alone (since 2026-12-29), so a long-form or closed-trade metric is `null` here: its whole report is
    /// that point run as a profile. `None` for a point that failed.
    pub report: Option<TradingResultsTable>,
    /// Why the point failed; `None` when it ran.
    pub error: Option<String>,
    /// The objective's score of the point, when an objective ranked the search (the whole row's `score`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score: Option<f64>,
    /// The size an entry stating none took at this point and where it came from (the whole row's
    /// `report.trade_size`; a `size.*` axis moves it). `None`, skipped, for a failed point and an older server's row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trade_size: Option<vike_model::TradeSizeChosen>,
}

/// **A SUMMARIZED parameter search of a profile** (`Request::Summarized` around `Request::RunParamscanProfile`): the
/// whole `ParamscanReport`'s keys but its rows, the first page of its rows summarized ([`ParamscanRowSummaryWire`],
/// best first) and where the rest is. The backtesthub holds every row under [`Self::run`] for
/// `Request::ReadParamscanRows`, and saves the whole report, every point's row, as [`Self::saved_run`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct ParamscanProfileSummaryWire {
    /// The run the rows are read by (`Request::ReadParamscanRows`): its job's id, [`Self::saved_run`] when it was saved.
    pub run: String,
    /// The id of the run the backtesthub SAVED: its `report.json` is the whole report, its `rows` in this order, so
    /// point `i` of the search is that document's `rows[i]` (`vike-trader backtest show <saved_run>`). Empty when nothing
    /// was saved.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub saved_run: String,
    /// How many points the search has.
    pub total: usize,
    /// The page size [`Self::rows`] was cut at: page `n` of `Request::ReadParamscanRows` at this size holds rows
    /// `n * page_size ..`.
    pub page_size: usize,
    /// The knob names every row's [`ParamscanRowSummaryWire::values`] are by position, in the first row's order: the
    /// strategy's own names, sent once (protocol 10). Skipped when there is no row.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub axes: Vec<String>,
    /// The first page of the points, best first. Columns in a msgpack body ([`crate::msgpack_body`]).
    #[serde(with = "crate::msgpack_body::table")]
    #[cfg_attr(feature = "ws-schema", schemars(with = "Vec<ParamscanRowSummaryWire>"))]
    pub rows: Vec<ParamscanRowSummaryWire>,
    /// What ranked the rows, as the whole report spells it.
    pub rank_by: String,
    /// The search method's own cost line, as the whole report carries it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// The currency of every money cell when it is not the dollar, as the whole report carries it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_currency: Option<String>,
    /// Which engine made every point when it is not an event run, as the whole report carries it
    /// (`vike_analytics::paramscan::ParamscanReport::engine`): a search of the vectorized kernel is LABELLED on
    /// every view of it. Its number in a binary body; absent for an event search and from an older server's frame,
    /// which reads as one.
    #[serde(default, skip_serializing_if = "RunEngine::is_events")]
    pub engine: RunEngine,
    /// The strategy file every point ran and the sha256 of its text, as the whole report carries them.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub strategy_file: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub strategy_sha256: String,
    /// The SDK the file's artifact was built against, as the whole report carries it; `None` (not written) for a
    /// `.rhai` file, a development tree's build and an older backtesthub's summary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strategy_sdk: Option<u32>,
    /// What the search found wrong with its data and ran anyway: every point reads one slice, so the first row's
    /// that carries any speaks for all of them. Each line its note (its report's `vike_analytics::record::DataWarning`),
    /// a line with no id carried: an older saved search's, read back as words (protocol 10;
    /// `crate::document::ParamscanProfileSummaryDocument` holds the words).
    #[serde(default, skip_serializing_if = "Vec::is_empty", with = "vike_errors::code_serde::vec")]
    #[cfg_attr(feature = "ws-schema", schemars(with = "Vec<KeptError>"))]
    pub data_warnings: Vec<KeptError>,
    /// What the strategy's hooks failed with over EVERY point together (each row's report's `strategy_failures`,
    /// merged), since a summarized row carries its metric table alone; each point's own is in the saved run's
    /// rows. Skipped when nothing failed, and absent from an older backtesthub's summary.
    #[serde(default, skip_serializing_if = "vike_model::StrategyFailures::is_empty")]
    pub strategy_failures: vike_model::StrategyFailures,
    /// [`RunSummaryWire::answered_from_saved_run`]: the saved run this search's answer was read back from, its
    /// [`Self::saved_run`] then too. Empty for a search just run.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub answered_from_saved_run: String,
    /// The search's deflated Sharpe, PBO and effective trial count, as the whole report carries them under the
    /// same key (`overfit`). Skipped where the whole report has none (a matrix too short or too wide to judge),
    /// and absent from an older backtesthub's summary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overfit: Option<vike_analytics::overfit::OverfitStats>,
}

/// One page of a summarized parameter search's rows (`Request::ReadParamscanRows`'s answer), best first.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct ParamscanRowsPageWire {
    /// How many points the search has.
    pub total: usize,
    /// Which page this is, from 0.
    pub page: usize,
    /// The page size it was cut at.
    pub page_size: usize,
    /// [`ParamscanProfileSummaryWire::axes`], of this page's rows.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub axes: Vec<String>,
    /// The page's rows. Columns in a msgpack body ([`crate::msgpack_body`]).
    #[serde(with = "crate::msgpack_body::table")]
    #[cfg_attr(feature = "ws-schema", schemars(with = "Vec<ParamscanRowSummaryWire>"))]
    pub rows: Vec<ParamscanRowSummaryWire>,
}

impl ParamscanRowsPageWire {
    /// Page `page` of the held `rows`, `page_size` a page (0 means [`PARAMSCAN_ROWS_PAGE_SIZE`], and more than
    /// [`PARAMSCAN_ROWS_PAGE_SIZE_MAX`] is held there), its overrides named once (`crate::document::rows_by_axes`,
    /// which refuses a page whose rows do not share one name list). A page past the end is empty.
    pub fn of(
        rows: &[ParamscanRowSummaryDocument],
        page: usize,
        page_size: usize,
    ) -> Result<Self, RefusalBacktesthub> {
        let page_size = match page_size {
            0 => PARAMSCAN_ROWS_PAGE_SIZE,
            n => n.min(PARAMSCAN_ROWS_PAGE_SIZE_MAX),
        };
        let start = page.saturating_mul(page_size).min(rows.len());
        let end = start.saturating_add(page_size).min(rows.len());
        let (axes, page_rows) = rows_by_axes(&rows[start..end])?;
        Ok(Self { total: rows.len(), page, page_size, axes, rows: page_rows })
    }
}

/// A point's `(name, value)` overrides: `axes` (its page's or its scan's) zipped with its `values`, by position. What a
/// reader that runs or names a point by its overrides reads (`vike_studio_core::studio_profile::point_profile`).
#[must_use]
pub fn point_overrides(axes: &[String], values: &[ParamValue]) -> Vec<(String, ParamValue)> {
    axes.iter().cloned().zip(values.iter().cloned()).collect()
}

/// A whole run's answer → its summary's document and its trades, the metrics annualized at `periods_per_year`
/// (the slice's: `vike_analytics::results::periods_per_year_for`), over the record
/// [`from_wire_record`] decodes. The caller keeps the trades (the backtesthub holds them for
/// `Request::ReadTrades`). A server that still holds the
/// run's full record summarizes it with [`summarize_record`].
///
/// `note_words` words the cost stamp's notes, which cross as ids, for the document, which keeps each id beside its
/// words: the screens' table (`vike_errors_table::words_of`, which this crate does not link) on the backtesthub.
pub fn summarize(
    whole: TradingRecordWire,
    periods_per_year: f64,
    note_words: &dyn Fn(&KeptError) -> Option<String>,
) -> (RunSummaryDocument, Vec<Trade>) {
    summarize_from(whole, None, None, periods_per_year, note_words)
}

/// **[`summarize`] over the FULL record** `whole` was rendered from (`crate::wire_record::to_wire_record`),
/// so the summary shows what the run's saved report shows (decision 0078's amendment of 2026-11-19): its
/// closed-trade block, every simulator counter of its honesty block and zero-trade diagnosis, and every
/// refusal, which the decoded record leaves out or caps. `report` is `record`'s
/// `TradingResults::from_record(None, ..)`, unstamped, when the caller already computed it for the saved
/// report: it is then not computed again and `periods_per_year` is not read. `whole` gives the stamps and
/// the grouped refusals alone; `note_words` as [`summarize`]'s.
pub fn summarize_record(
    whole: TradingRecordWire,
    record: TradingRecord,
    report: Option<TradingResults>,
    periods_per_year: f64,
    note_words: &dyn Fn(&KeptError) -> Option<String>,
) -> (RunSummaryDocument, Vec<Trade>) {
    summarize_from(whole, Some(record), report, periods_per_year, note_words)
}

/// [`summarize`] and [`summarize_record`]: over `record`, or the one `whole` decodes to. The label and the INVALID
/// note keep their ids beside their words (`*_says`), and so do the data warnings, each the record's
/// `vike_analytics::record::DataWarning` (a decoded record's are words alone, and cross carried).
fn summarize_from(
    whole: TradingRecordWire,
    record: Option<TradingRecord>,
    report: Option<TradingResults>,
    periods_per_year: f64,
    note_words: &dyn Fn(&KeptError) -> Option<String>,
) -> (RunSummaryDocument, Vec<Trade>) {
    // A decoded record's refusals are the wire's grouped rows, whose counts stay exact past the decode's
    // expansion cap; a full record's are its report's own groups, with their times (below).
    let wire_groups = record
        .is_none()
        .then(|| group_denials(whole.refused_orders.iter().map(|(drop, n)| (drop, *n, None))));
    let cost_model = whole.cost_model.as_ref().map(|stamp| {
        let mut document = stamp.to_document(note_words);
        document.not_modelled_says = stored_ids(&stamp.not_modelled);
        document
    });
    let strategy_file = whole.strategy_file.clone();
    let strategy_sha256 = whole.strategy_sha256.clone();
    let trade_size = whole.trade_size;
    let mut result = record.unwrap_or_else(|| from_wire_record(whole));
    let curve = &result.equity_curve;
    // With the strategy file attached BEFORE the label is read, so the label names the file.
    // The Studio wire record carries no SDK (decision 0296 approved the field on the report only).
    let results = report
        .unwrap_or_else(|| TradingResults::from_record(None, &result, periods_per_year))
        .with_strategy(&strategy_file, &strategy_sha256, None)
        .with_trade_size(trade_size);
    // The report's own Sharpe, return and PSR moments: the same functions over this very curve, so the same bits.
    let returns = metrics::returns(curve);
    let (sharpe, total_return) = (results.sharpe, results.total_return);
    let probabilistic_sharpe = match &results.extended {
        Some(extended) => extended.sharpe_moments(returns.len()).psr(),
        None => psr_of_curve(curve),
    };
    let source_label = results.source_label_note();
    let rows =
        results.rendered_rows().into_iter().map(|(id, text)| (MetricWord::of(id), text)).collect();
    // The table alone for a comparison (`RunSummaryWire::results`): no trades and no curve. Its source and
    // period cross as `source_label` (the fields are `serde(skip)`), so the table equals its decoded copy, and its
    // rows render as `rows` did (`RunSummaryWire::rendered_rows`: neither cut field moves a backtest's metric).
    let mut table = results;
    table.source = None;
    table.period = None;
    if let Some(closed) = table.closed_trades.as_mut() {
        closed.trades.clear();
        closed.open_trades.clear();
        closed.buy_hold_curve.clear();
    }
    // The denials ONCE (decision 0078's amendment of 2026-11-19): in `refused`, which every reader of a summary
    // reads, and `refused_detail` beside it, taken out of the table's honesty block.
    let held = table.honesty.as_mut().map(|honesty| {
        (std::mem::take(&mut honesty.denials), std::mem::take(&mut honesty.denial_details))
    });
    let (refused, refused_detail) = wire_groups.or(held).unwrap_or_default();
    // A run whose equity reached zero carries no Sharpe, return, probability or return histogram.
    let invalid = result.equity_reached_zero_note();
    let valid = |v: Option<f64>| v.filter(|_| invalid.is_none());
    let thinned = downsample(curve, CURVE_POINTS);
    let summary = RunSummaryDocument {
        run: String::new(),
        saved_run: String::new(),
        point: None,
        rows,
        sharpe: valid(finite(sharpe)),
        total_return: valid(finite(total_return)),
        final_equity: result.final_equity,
        n_trades: result.n_trades,
        probabilistic_sharpe: valid(finite(probabilistic_sharpe)),
        curve_timestamp: kept_timestamps(&thinned, &result.equity_timestamp, curve.len()),
        curve: thinned,
        curve_len: curve.len(),
        returns_histogram: match invalid {
            None => ReturnsHistogramWire::of(&returns),
            Some(_) => ReturnsHistogramWire::default(),
        },
        // Each id beside its words only where it renders back to them (decision 0319's gate).
        invalid_says: invalid.as_ref().and_then(|note| note.checked_error()).map(KeptError::from),
        invalid: invalid.as_ref().map(ToString::to_string),
        refused,
        refused_detail,
        // Every line's id, or none kept (`crate::document`'s `said_all` then carries every line's words).
        data_warnings_says: result
            .data_warnings
            .iter()
            .map(|line| line.note.clone())
            .collect::<Option<Vec<_>>>()
            .unwrap_or_default(),
        data_warnings: std::mem::take(&mut result.data_warnings)
            .into_iter()
            .map(|line| line.words)
            .collect(),
        cost_model,
        strategy_file,
        strategy_sha256,
        source_label_says: source_label
            .as_ref()
            .and_then(|note| note.checked_error())
            .map(KeptError::from),
        source_label: source_label.as_ref().map(ToString::to_string),
        results: Some(table),
        answered_from_saved_run: String::new(),
    };
    (summary, result.trades)
}

/// `v` when finite, else `None`: JSON writes a non-finite number as `null` and cannot read it back
/// into an `f64`.
pub fn finite(v: f64) -> Option<f64> {
    v.is_finite().then_some(v)
}

/// **`curve` thinned to about `target` points**, as `(step index, value)` pairs in step order.
///
/// A curve of at most `target` points is returned whole. A longer one keeps:
/// - its first and last point;
/// - the lowest and the highest point of each of `target / 2` equal buckets, so every peak and dip
///   a chart could show stays where it was;
/// - the peak and the trough of its maximum drawdown, as `vike_analytics::metrics::max_drawdown`
///   finds them.
///
/// The last rule makes the thinned curve's maximum drawdown EQUAL the whole curve's: the running
/// peak over the kept points can only be lower than the whole curve's, so no kept point draws down
/// further than the whole curve did, and the kept peak and trough draw down exactly as far.
pub fn downsample(curve: &[f64], target: usize) -> Vec<(usize, f64)> {
    let n = curve.len();
    if n <= target.max(2) {
        return curve.iter().copied().enumerate().collect();
    }
    let buckets = (target / 2).max(1);
    let mut keep: Vec<usize> = Vec::with_capacity(buckets * 2 + 4);
    keep.push(0);
    keep.push(n - 1);
    for bucket in 0..buckets {
        let (start, end) = (bucket * n / buckets, (bucket + 1) * n / buckets);
        if start >= end {
            continue;
        }
        let (mut low, mut high) = (start, start);
        for i in start..end {
            if curve[i] < curve[low] {
                low = i;
            }
            if curve[i] > curve[high] {
                high = i;
            }
        }
        keep.push(low);
        keep.push(high);
    }
    if let Some((peak, trough)) = max_drawdown_span(curve) {
        keep.push(peak);
        keep.push(trough);
    }
    keep.sort_unstable();
    keep.dedup();
    keep.into_iter().map(|i| (i, curve[i])).collect()
}

/// The timestamp of each point [`downsample`] `kept` of a curve of `len` steps, from `timestamp`, the whole curve's
/// (aligned to it). Empty when `timestamp` is not one a step: a run that tracked none.
fn kept_timestamps(kept: &[(usize, f64)], timestamp: &[i64], len: usize) -> Vec<i64> {
    if timestamp.len() != len {
        return Vec::new();
    }
    kept.iter().map(|&(step, _)| timestamp[step]).collect()
}

/// The `(peak, trough)` step indices of `curve`'s maximum drawdown, found by
/// `vike_analytics::metrics::max_drawdown`'s own walk (the peak runs from the first point; a drawdown
/// counts only under a positive peak), or `None` when the curve never draws down.
fn max_drawdown_span(curve: &[f64]) -> Option<(usize, usize)> {
    let mut peak = 0;
    let mut worst = 0.0;
    let mut span = None;
    for (i, &v) in curve.iter().enumerate() {
        if v > curve[peak] {
            peak = i;
        }
        if let Some(drawdown) = vike_math::time_series::drawdown_fraction(curve[peak], v)
            && drawdown > worst
        {
            worst = drawdown;
            span = Some((peak, i));
        }
    }
    span
}

#[path = "summary_tests.rs"]
#[cfg(test)]
mod summary_tests;
