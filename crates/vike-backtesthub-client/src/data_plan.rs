//! **A run's data PLAN, typed** (`data.explain`: what a run is about to read, joined to what the store holds for it),
//! its two judgements' verdicts and its sentences: the types `vike_backtest::run::data_plan` builds (its
//! `plan_data`, `coverage_verdict`, `universe_verdict`, `explain_document`) and a client renders, here, below the
//! backtesthub's client crate, since backtesthub protocol 10's step V9 carries the plan typed
//! (`crate::report::ReportKindWire::DataPlan`, the owner's "unified typized report"). They were
//! `vike_backtest::run::data_plan`'s until then.
//!
//! The plan's own lines ([`DataPlan::lines`]) render here, from its numbers. What the coverage gate and the universe
//! rule would report is built by the engine, which holds their notes' catalog
//! (`vike_backtest::run::data_notes::NoteBacktestData`), and rides [`ExplainedDataPlan`] as its lines
//! (`vike_analytics::record::DataWarning`, a note and its words, as every data warning of a run's results does).
//! [`ExplainedDataPlan::document`] is the `data.explain` document the backtesthub answered as JSON text before,
//! byte for byte.
//!
//! # Nothing here formats a float
//!
//! `vike_data::SeriesCoverage` is integers throughout and so is every span; the durations rendered below are integer
//! division. A float rendering is exactly where two platforms disagree.

use serde::{Deserialize, Serialize};
use vike_analytics::record::DataWarning;
use vike_data::{SeriesCoverage, SeriesId, SeriesMissingSpan, SeriesShortfall, missing_ms};

/// The version of the `data.explain` document. Bumped on any shape a consumer could not read.
pub const PLAN_SCHEMA: u32 = 1;

/// One series the run will open, joined to what the store holds for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct DataPlanSeries {
    /// `(kind, venue, symbol | group, interval)`.
    pub id: SeriesId,
    /// Why this run opens it — the coarse price lane, the intrabar detail tape, the market
    /// funding-rate history or the point-in-time instrument grid. Recorded because a plan naming
    /// six series and no reason is a plan nobody can check against their profile.
    pub role: DataPlanSeriesRole,
    /// What the store's manifest says it holds. `None` when the store holds no such series —
    /// decided from the INVENTORY, never from a manifest fold, because an absent manifest folds to
    /// an all-zero [`SeriesCoverage`] and a caller that trusted it would report every
    /// never-recorded lane as a 1970 tape (`crates/vike-store/src/datafusion_hist.rs`'s
    /// `series_dir_of` records the five-bug class that caused).
    pub coverage: Option<SeriesCoverage>,
    /// What the requested window asked for and this series does not hold, in time order.
    pub missing: Vec<SeriesMissingSpan>,
    /// The name the strategy reads this series by, on a [`DataPlanSeriesRole::Input`] row alone (decision
    /// 0271); absent from the document on every other row, so a plan with no input is the bytes it was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<String>,
    /// The quote currency this series converts into the run's ledger, on a
    /// [`DataPlanSeriesRole::Conversion`] row alone (decision 0243, `account.conversion`); absent from the
    /// document on every other row, so a plan that converts nothing is the bytes it was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversion: Option<String>,
}

impl DataPlanSeries {
    /// The recorded span to judge the window against, or `None` when there is nothing to judge.
    ///
    /// ⚠ **An INVENTORIED series holding zero rows answers `None`, not `Some((0, 0))`.** That state
    /// is real — a series directory whose manifest lists no parts — and a `(0, 0)` span would make
    /// every such lane report a 1970 tape plus a trailing shortfall instead of the honest
    /// [`SeriesShortfall::Everything`]. The same distinction [`Self::coverage`] draws one level up.
    pub fn recorded_span(&self) -> Option<(i64, i64)> {
        self.coverage.as_ref().filter(|c| c.rows > 0).map(|c| (c.first_timestamp, c.last_timestamp))
    }

    /// Rows the store holds for this series — `0` for one it does not hold.
    pub fn rows(&self) -> u64 {
        self.coverage.as_ref().map_or(0, |c| c.rows)
    }

    /// `true` when the store holds this series with at least one row.
    pub fn held(&self) -> bool {
        self.recorded_span().is_some()
    }

    /// The EXISTENCE shortfalls alone — the leading and trailing ends, plus the wholly-absent case.
    ///
    /// This, not [`Self::missing`], is what the universe rule reads: an interior hole is a recorder
    /// outage in the middle of an instrument's life and says nothing about whether it was listed.
    pub fn existence_shortfalls(&self) -> Vec<&SeriesMissingSpan> {
        self.missing
            .iter()
            .filter(|m| {
                matches!(
                    m.kind,
                    SeriesShortfall::Leading
                        | SeriesShortfall::Trailing
                        | SeriesShortfall::Everything
                )
            })
            .collect()
    }
}

/// Why a run opens a series.
///
/// ⚠ **Two of these are NOT addressed by the run fingerprint** (and an [`DataPlanSeriesRole::Input`] is a
/// third), and the plan is where that shows.
/// `vike_backtest::run::data_plan::planned_series_ids` names the price lanes only, so a run whose
/// `data.detail_interval` tape or whose `run.attach_funding` history changed underneath it
/// addresses IDENTICALLY — a real hole in the address, found by writing this and deliberately not
/// closed here: widening the fingerprint would move every stored address and orphan every baseline,
/// which is the one thing `vike_backtesthub::run_fingerprint`'s module doc exists to prevent. The plan names
/// them because a plan's job is completeness, not stability. A search's `--resume` witness names
/// them as well, when the profile set the key: reusing a score across a funding backfill is a wrong
/// answer rather than a lost baseline, and that witness orphans nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum DataPlanSeriesRole {
    /// The lane the strategy decides on — `kind=bar` at `data.interval`, or a tick lane.
    Price,
    /// `data.detail_interval`: the finer tape every order is resolved against.
    Detail,
    /// `run.attach_funding`: the MARKET funding-RATE history, the perp's `kind=perp_metrics` series
    /// (decision 0328) — ⚠ NOT the `kind=exec_funding` series, which is an ACCOUNT's realized payments.
    Funding,
    /// `exchange.snap_to_properties`: the point-in-time instrument grid fills are snapped to.
    Properties,
    /// A series the strategy reads by name beside its own bars (decision 0271,
    /// `vike_backtest::run::data_plan::DataPlanInput`): one row per input, carrying the name ([`DataPlanSeries::input`]),
    /// judged as covering its window when its bars do, each up to its own close. Like the detail tape
    /// and the funding history it is not addressed by the run fingerprint.
    Input,
    /// The history of the pair a quote currency is converted into the run's ledger by (decision 0243,
    /// `account.conversion`, `vike_backtest::run::data_plan::DataPlanConversion`): one row per pair, carrying the quote currency
    /// ([`DataPlanSeries::conversion`]), judged as covering its window from one of its bars before it
    /// (that bar's close is the first rate) when its bars do, each up to its own close. Not addressed by
    /// the run fingerprint either.
    Conversion,
}

impl DataPlanSeriesRole {
    /// The word a plan line uses.
    pub fn as_str(self) -> &'static str {
        match self {
            DataPlanSeriesRole::Price => "price",
            DataPlanSeriesRole::Detail => "detail",
            DataPlanSeriesRole::Funding => "funding",
            DataPlanSeriesRole::Properties => "properties",
            DataPlanSeriesRole::Input => "input",
            DataPlanSeriesRole::Conversion => "conversion",
        }
    }
}

/// The data slice a run is about to read, joined to what the store holds for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct DataPlan {
    /// [`PLAN_SCHEMA`] at render time.
    pub schema: u32,
    /// The store root, as the side that opened it spells it.
    pub store: String,
    /// WHICH RUNG chose that root (`vike_paths::store_path::StoreRootRung::as_str`), when the
    /// caller knows. `None` on a route that was handed an already-open store and cannot say — the
    /// backtesthub's, where the honest answer is that this process did not resolve it. A
    /// fabricated rung would be the most confidently wrong field in the document.
    pub store_rung: Option<String>,
    /// The one operator-facing sentence for that rung, when known.
    pub store_rung_why: Option<String>,
    /// The resolved window, inclusive. `None` is unbounded, which is a different answer from zero —
    /// and the difference is load-bearing for `vike_data::window_shortfall`, which cannot report
    /// an unbounded side as short.
    pub from_ms: Option<i64>,
    pub to_ms: Option<i64>,
    /// `"bar"` or `"tick"`.
    pub kind: String,
    /// `data.interval`, meaningful in bar mode.
    pub interval: String,
    /// `true` when the store answered an inventory. `false` means every `coverage` below is `None`
    /// because nobody could ask — NOT because the store holds nothing. `vike_backtest::run::data_plan::enforce` refuses on this;
    /// `vike_backtest::run::data_plan::plan_data` reports it.
    pub enumerable: bool,
    /// `true` when the store holds a planned series and would not report the holes inside it, so a
    /// hole there cannot be told from none (`vike_trader`'s `data history gate` calls the same failure
    /// unevaluated). `vike_backtest::run::data_plan::enforce` refuses on this and `vike_backtest::run::data_plan::plan_data` reports it, as for
    /// [`Self::enumerable`]. Absent from the document when `false`, so a plan nothing went wrong on
    /// is the bytes it always was.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub gaps_unknown: bool,
    /// One entry per series, sorted by id, then one per input the strategy reads, in its order
    /// ([`DataPlanSeriesRole::Input`]; an input reading the run's own series is a row of its own), then
    /// one per conversion pair the profile names, by quote currency ([`DataPlanSeriesRole::Conversion`]).
    pub series: Vec<DataPlanSeries>,
    /// Facts about the plan that are not per-series: an un-enumerable store, a `[walkforward]`
    /// table that will slice this window, a gap query the store refused. Each its note with its words, which the
    /// document writes ([`vike_analytics::record::DataWarning`]).
    pub notes: Vec<DataWarning>,
}

impl DataPlan {
    /// Rows the store holds across every planned series.
    pub fn rows(&self) -> u64 {
        self.series.iter().fold(0u64, |a, s| a.saturating_add(s.rows()))
    }

    /// How many planned series the store actually holds.
    pub fn held(&self) -> usize {
        self.series.iter().filter(|s| s.held()).count()
    }

    /// Total missing milliseconds across every series, saturating.
    ///
    /// ⚠ A SUM ACROSS SERIES, so a two-series run each missing a day reports two days. That is the
    /// right shape for "how much work is there to do" and the wrong shape for "how much of my
    /// window is uncovered"; the per-series spans are what answer the second, and they are all
    /// rendered.
    pub fn missing_ms(&self) -> i64 {
        self.series.iter().fold(0i64, |a, s| a.saturating_add(missing_ms(&s.missing)))
    }

    /// The plan as operator-facing lines: the store, the window, then one line per series with its
    /// shortfalls indented under it.
    ///
    /// The store LEADS, exactly as `vike-datahub store rm`'s plan does and for the
    /// same reason: "which store" is the question to answer before "which series", and a resolution
    /// that moved is invisible until it has produced the wrong answer.
    pub fn lines(&self) -> Vec<String> {
        let mut out = Vec::with_capacity(self.series.len() * 2 + 4);
        out.push(match (&self.store_rung_why, &self.store_rung) {
            (Some(why), _) => format!("store: {} ({why})", self.store),
            (None, Some(rung)) => format!("store: {} ({rung})", self.store),
            (None, None) => format!("store: {}", self.store),
        });
        out.push(format!("window: {}", render_window(self.from_ms, self.to_ms)));
        out.push(format!(
            "slice: kind={} interval={} · {} series, {} held · {} rows",
            self.kind,
            self.interval,
            self.series.len(),
            self.held(),
            self.rows()
        ));
        for note in &self.notes {
            out.push(format!("note: {note}"));
        }
        for s in &self.series {
            out.push(render_series_line(s));
            for m in &s.missing {
                out.push(format!(
                    "    MISSING {} {} ({})",
                    m.kind.as_str(),
                    render_window(Some(m.start_ms), Some(m.end_ms)),
                    human_ms(m.len_ms())
                ));
            }
        }
        let missing = self.missing_ms();
        if missing > 0 {
            out.push(format!(
                "total: {} missing across {} series (summed, so one day short on two series reads \
                 as two days)",
                human_ms(missing),
                self.series.iter().filter(|s| !s.missing.is_empty()).count()
            ));
        } else if self.enumerable && !self.gaps_unknown {
            out.push("total: the store covers every planned series over this window".to_string());
        }
        out
    }

    /// The plan as the `--json` / wire document.
    ///
    /// ⚠ **It carries the rendered LINES as well as the fields**, which is not duplication for its
    /// own sake. On the remote route this document IS the run's report: `vike_backtesthub::backtesthub_server`
    /// returns it and the client pretty-prints whatever JSON came back, having no renderer for a
    /// shape it has never seen. Without the sentences inside it, a remote `--explain-data` would
    /// hand an operator a field dump and the one thing they asked for — what is missing — would be
    /// the thing they had to reconstruct.
    pub fn to_json(&self) -> serde_json::Value {
        // A tree of plain data and integers, so serialization is total; the verdicts beside it are written the same way
        // (`ExplainedDataPlan::document`).
        let mut doc = serde_json::to_value(self).unwrap_or_default();
        if let Some(map) = doc.as_object_mut() {
            map.insert("rows".into(), serde_json::json!(self.rows()));
            map.insert("held".into(), serde_json::json!(self.held()));
            map.insert("planned".into(), serde_json::json!(self.series.len()));
            map.insert("missing_ms".into(), serde_json::json!(self.missing_ms()));
            map.insert("explain".into(), serde_json::json!(self.lines()));
        }
        doc
    }
}

/// One series' rendered plan line.
fn render_series_line(s: &DataPlanSeries) -> String {
    let id = &s.id;
    let scope = match &id.group {
        Some(g) => format!("group={g}"),
        None => format!("symbol={}", id.symbol),
    };
    let interval = id.interval.map_or_else(|| "-".to_string(), |i| i.to_string());
    let head = format!(
        "series kind={} venue={} {scope} interval={interval} [{}]",
        id.kind,
        id.venue,
        s.role.as_str()
    );
    // An input names its lane and the name the strategy reads it by (decision 0271), a conversion pair
    // its lane and the quote currency it converts (decision 0243); no other row does.
    let lane = id.source.as_deref().map(|l| format!(" source={l}")).unwrap_or_default();
    let head = match (&s.input, &s.conversion) {
        (Some(name), _) => format!("{head}{lane} name={name:?}"),
        (None, Some(quote)) => format!("{head}{lane} converts={quote}"),
        (None, None) => head,
    };
    match s.coverage.as_ref().filter(|c| c.rows > 0) {
        Some(c) => format!(
            "{head}  {} rows · {} days · {} parts · {} B · {}",
            c.rows,
            c.dates,
            c.parts,
            c.bytes,
            render_window(Some(c.first_timestamp), Some(c.last_timestamp))
        ),
        None if s.coverage.is_some() => {
            format!("{head}  PRESENT AND EMPTY — the series exists and its manifest lists no rows")
        }
        None => format!("{head}  NOT HELD — the store holds no such series"),
    }
}

/// `start .. end` as UTC timestamps, with an unbounded side spelled outright.
///
/// ⚠ An unbounded bound is NOT formatted as an instant. `i64::MIN`/`i64::MAX` are the sentinels a
/// `SeriesShortfall::Everything` span over an unbounded window carries, and handing either to a civil
/// calendar conversion asks it to render a year no operator can use. `-inf`/`+inf` says the true
/// thing in three characters.
pub fn render_window(from_ms: Option<i64>, to_ms: Option<i64>) -> String {
    let side = |v: Option<i64>, unbounded: &str| match v {
        None | Some(i64::MIN) | Some(i64::MAX) => unbounded.to_string(),
        Some(ms) => vike_model::time::epoch_ms_to_utc_timestamp(ms),
    };
    format!("{} .. {}", side(from_ms, "-inf"), side(to_ms, "+inf"))
}

/// A duration as the largest whole unit that fits, integer arithmetic only.
///
/// Deliberately coarse and deliberately not a float: `"3d"` is what an operator needs in order to
/// decide whether to backfill, and `"3.27d"` would invite a comparison the value cannot support
/// (the underlying spans are day-aligned wherever the store's own gap index produced them).
pub fn human_ms(ms: i64) -> String {
    const S: i64 = 1_000;
    const M: i64 = 60 * S;
    const H: i64 = 60 * M;
    const D: i64 = 24 * H;
    match ms {
        _ if ms >= D => format!("{}d", ms / D),
        _ if ms >= H => format!("{}h", ms / H),
        _ if ms >= M => format!("{}m", ms / M),
        _ if ms >= S => format!("{}s", ms / S),
        _ => format!("{ms}ms"),
    }
}

/// One coverage finding: a series, and the spans of the window it cannot answer for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct CoverageFinding {
    pub id: SeriesId,
    /// The spans that exceeded the tolerance, or every span when there is none.
    pub spans: Vec<SeriesMissingSpan>,
    /// `true` when the store holds no such series at all — the case `data.max_gap` can never
    /// tolerate.
    pub absent: bool,
}

/// What an armed gate found, and what it means to do about it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct CoverageVerdict {
    pub findings: Vec<CoverageFinding>,
    /// `true` when the store could not be enumerated, or would not report the holes in a series it
    /// holds, so coverage could not be PROVEN either way.
    /// A distinct field rather than a synthetic finding: "I found holes" and "I could not look" are
    /// different sentences and an operator must not have to tell them apart from a span list.
    pub unprovable: bool,
}

impl CoverageVerdict {
    /// `true` when nothing was found and coverage was provable.
    pub fn is_clean(&self) -> bool {
        self.findings.is_empty() && !self.unprovable
    }
}

/// What the universe rule found: which declared members the tape spans, and which it does not.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct CoverageUniverseVerdict {
    /// Declared members whose every PRICE series spans the window.
    pub present: Vec<String>,
    /// `(symbol, why)` for each member that does not — the survivorship signature.
    pub absent: Vec<(String, String)>,
}

impl CoverageUniverseVerdict {
    /// `true` when every declared member was there for the whole window.
    pub fn is_clean(&self) -> bool {
        self.absent.is_empty()
    }
}

/// **The `data.explain` answer, typed**: the plan, what an armed coverage gate and the universe rule would say about
/// it, and the lines each would report. Built by `vike_backtest::run::data_plan::explain_document` (both explain
/// doors, a plan printed on the box and one answered over the wire, so the two cannot differ); a client words it
/// ([`Self::document`], [`Self::lines`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct ExplainedDataPlan {
    /// The plan.
    pub plan: DataPlan,
    /// What the coverage gate judged, when the profile armed it (`data.require_coverage`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coverage: Option<CoverageVerdict>,
    /// What the universe rule judged, when the profile has it consult the store (`data.universe`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub universe: Option<CoverageUniverseVerdict>,
    /// The lines the armed gate would report, when it would report any (its verdict not clean).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coverage_lines: Option<Vec<DataWarning>>,
    /// The lines the universe rule would report, when it would report any (its verdict not clean).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub universe_lines: Option<Vec<DataWarning>>,
}

impl ExplainedDataPlan {
    /// **The answer as operator-facing lines**: the plan's own ([`DataPlan::lines`]), then each rule's that has
    /// something to report, under its heading.
    #[must_use]
    pub fn lines(&self) -> Vec<String> {
        let mut lines = self.plan.lines();
        if let Some(coverage) = &self.coverage_lines {
            lines.push("-- data.require_coverage would report --".to_string());
            lines.extend(coverage.iter().map(|line| line.words.clone()));
        }
        if let Some(universe) = &self.universe_lines {
            lines.push("-- data.universe would report --".to_string());
            lines.extend(universe.iter().map(|line| line.words.clone()));
        }
        lines
    }

    /// **The `data.explain` document**: the plan's ([`DataPlan::to_json`]), marked `explained`, with each rule's
    /// verdict the profile armed and [`Self::lines`] as its sentences. The JSON text it writes is what the
    /// backtesthub answered before the plan was typed, byte for byte.
    #[must_use]
    pub fn document(&self) -> serde_json::Value {
        let mut doc = self.plan.to_json();
        if let Some(map) = doc.as_object_mut() {
            map.insert("explained".into(), serde_json::json!(true));
            if let Some(coverage) = &self.coverage {
                map.insert("coverage".into(), serde_json::to_value(coverage).unwrap_or_default());
            }
            if let Some(universe) = &self.universe {
                map.insert("universe".into(), serde_json::to_value(universe).unwrap_or_default());
            }
            map.insert("explain".into(), serde_json::json!(self.lines()));
        }
        doc
    }
}

/// Whether the profile asks for its data PLAN instead of a run (`[data] explain = true`, the key
/// `--explain-data` writes). The plan is the whole answer, so a profile of ANY route asking for one
/// goes over the plain `RunBacktest`, never the summarized one, which would have no run to summarize
/// (decision 0078's amendment of 2026-11-18; `crate::client::BacktesthubClient::run_backtest_answer`). Text that
/// does not parse asks for none, and the run refuses it.
#[must_use]
pub fn asks_for_a_plan(profile_toml: &str) -> bool {
    toml::from_str::<toml::Value>(profile_toml)
        .ok()
        .and_then(|doc| doc.get("data")?.get("explain")?.as_bool())
        .unwrap_or(false)
}

#[path = "data_plan_tests.rs"]
#[cfg(test)]
mod data_plan_tests;
