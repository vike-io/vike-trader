//! **A parameter search's ranked report** (`vike_backtest::search::paramscan`'s searches answer it): the metrics a
//! search ranks by ([`RankMetric`], [`RankBy`]), one row ([`ParamscanRow`]), the report ([`ParamscanReport`]) and its
//! human table (its `Display`).
//!
//! Here, below the backtesthub's client crate, since backtesthub protocol 10 carries a whole search typed
//! (`vike_backtesthub_client::report::ReportKindWire::Paramscan`); it was `vike_backtest`'s `search::paramscan::rank`
//! until then. What only a search's engine reads (the trial-matrix opt-in) stayed there.

use std::fmt;

use vike_model::params::ParamValue;
use vike_model::run_request::engine::RunEngine;

use vike_model::run_request::flag_vocab;

use crate::metric_catalog::{MetricBetter, MetricId};
use crate::results::TradingResults;

/// Which [`TradingResults`] metric ranks a sweep's rows, and in which direction "better" sorts: the side
/// [`MetricId::better`] names (Sharpe, `TotalReturn` and `FinalEquity` descending, `MaxDrawdown` ascending).
///
/// Serialized as its catalog id's word (`sharpe`, `total_return`, `max_drawdown`, `final_equity`, `sortino`), the
/// bytes the four had when this was an enum of four: a document reads back into the very value it was written as.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RankMetric {
    #[default]
    Sharpe,
    TotalReturn,
    MaxDrawdown,
    FinalEquity,
    /// Any other metric of the catalog (the owner's «rank_by принимает любую метрику из каталога», 2026-12-29), a
    /// search's `--rank-by` alone ([`Self::from_rank_word`]). Never one of the four above: [`Self::of`] answers
    /// those as their own variants.
    Catalog(MetricId),
}

impl RankMetric {
    /// The ranking by `id`: one of the four named variants for their ids, [`Self::Catalog`] for any other.
    pub fn of(id: MetricId) -> Self {
        match id {
            MetricId::Sharpe => RankMetric::Sharpe,
            MetricId::TotalReturn => RankMetric::TotalReturn,
            MetricId::MaxDrawdown => RankMetric::MaxDrawdown,
            MetricId::FinalEquity => RankMetric::FinalEquity,
            other => RankMetric::Catalog(other),
        }
    }

    /// A search's `--rank-by` parse, case-insensitive: the four short words ([`Self::from_str_ci`]), else any
    /// catalog id's word (`sortino`, `closed_net_profit`). The walk-forward and permutation doors keep the four.
    pub fn from_rank_word(s: &str) -> Option<Self> {
        Self::from_str_ci(s).or_else(|| MetricId::from_word(&s.to_ascii_lowercase()).map(Self::of))
    }

    /// Case-insensitive CLI parse: `"sharpe"|"return"|"max_dd"|"equity"`. Returns `None` for
    /// anything else — the caller (the sweep bin) turns that into a usage error.
    pub fn from_str_ci(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "sharpe" => Some(RankMetric::Sharpe),
            "return" => Some(RankMetric::TotalReturn),
            "max_dd" => Some(RankMetric::MaxDrawdown),
            "equity" => Some(RankMetric::FinalEquity),
            _ => None,
        }
    }

    /// The catalog metric this ranking reads.
    pub fn metric(self) -> MetricId {
        match self {
            RankMetric::Sharpe => MetricId::Sharpe,
            RankMetric::TotalReturn => MetricId::TotalReturn,
            RankMetric::MaxDrawdown => MetricId::MaxDrawdown,
            RankMetric::FinalEquity => MetricId::FinalEquity,
            RankMetric::Catalog(id) => id,
        }
    }

    /// The metric value a [`TradingResults`] contributes for this ranking — the raw number, direction folded in by
    /// [`RankMetric::objective`]. A report that did not record it (a live window that measured nothing) ranks as
    /// `NaN`, last.
    fn value(self, report: &TradingResults) -> f64 {
        report.metric_value(self.metric()).unwrap_or(f64::NAN)
    }

    /// This metric's CLI/report name — the public twin of the internal [`RankMetric::label`], for
    /// callers (the `backtesthub` bin's euler path) that must label an objective-ranked report with
    /// the metric it was built from.
    pub fn name(self) -> &'static str {
        self.label()
    }

    fn label(self) -> &'static str {
        match self {
            RankMetric::Sharpe => "sharpe",
            RankMetric::TotalReturn => "return",
            RankMetric::MaxDrawdown => "max_dd",
            RankMetric::FinalEquity => "equity",
            RankMetric::Catalog(id) => id.word(),
        }
    }

    /// This metric as a higher-is-better objective (`vike_backtest::search::objective::SearchObjective`, the boxed
    /// closure spelled out here, below that crate) — the built-in constructors of the objective seam. Direction is
    /// folded in ([`MetricBetter::Lower`]: `MaxDrawdown` becomes `-max_drawdown`), so ranking by `self.objective()` through
    /// `vike_backtest::search::paramscan::run_paramscan_with` orders rows EXACTLY like the classic comparator, NaN-last
    /// included (`crates/vike-backtest/src/search/paramscan_tests.rs`'s
    /// `metric_objectives_rank_identically_to_cmp_reports`).
    pub fn objective(self) -> Box<dyn Fn(&TradingResults) -> f64 + Send + Sync> {
        match self.metric().better() {
            MetricBetter::Lower => Box::new(move |r: &TradingResults| -self.value(r)),
            MetricBetter::Higher => Box::new(move |r: &TradingResults| self.value(r)),
        }
    }
}

impl serde::Serialize for RankMetric {
    /// A unit variant named by the catalog's word: what the derive wrote for the four (JSON and MessagePack write
    /// the word, the index is not read), and a closed set to a reader of the wire (`vike_hub_protocol::wire_text`).
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let id = self.metric();
        s.serialize_unit_variant("RankMetric", id as u32, id.word())
    }
}

impl<'de> serde::Deserialize<'de> for RankMetric {
    /// A catalog id's word, exactly; any other text is an error, so an untagged [`RankBy`] reads it as an
    /// objective's label.
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let word = String::deserialize(d)?;
        MetricId::from_word(&word).map(Self::of).ok_or_else(|| {
            serde::de::Error::invalid_value(
                serde::de::Unexpected::Str(&word),
                &"a catalog metric id",
            )
        })
    }
}

#[cfg(feature = "ws-schema")]
impl schemars::JsonSchema for RankMetric {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "RankMetric".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        let words: Vec<&str> =
            crate::metric_catalog::METRICS.iter().map(|spec| spec.id.word()).collect();
        let description = "A search's ranking metric: a catalog id's word, its better side first (`MetricId::better`).";
        schemars::json_schema!({ "type": "string", "enum": words, "description": description })
    }
}

/// **THE `--rank-by` acceptance, for both routes**: the CANONICAL spelling of `value` (a word of
/// `flag_vocab::RANK_METRICS`, the four short metric words and `multi`, or a catalog id's word), matched
/// ASCII-case-insensitively, or [`rank_by_refusal`]. The client's spelling check
/// (`crates/vike-trader/src/cmd/backtest/run_args.rs`'s `parse_run_args`) calls it, and the engine's
/// `vike_backtest::search::select::resolve_rank` accepts exactly what it accepts (that module's
/// `the_rank_by_roster_is_exactly_what_resolve_rank_accepts`), so the CLI and the MCP, which forwards its `rank_by`
/// to that resolver, take one set.
pub fn rank_by_word(value: &str) -> Result<&'static str, String> {
    flag_vocab::canonical_value(RANK_BY_FLAG, value)
        .or_else(|| RankMetric::from_rank_word(value).map(|m| m.metric().word()))
        .ok_or_else(|| rank_by_refusal(value))
}

/// The ONE refusal sentence for a `--rank-by` value [`rank_by_word`] does not accept.
pub fn rank_by_refusal(value: &str) -> String {
    format!(
        "invalid {RANK_BY_FLAG} {value:?} (expected {} or a metric id of the catalog; `vike-trader backtest show \
         --metrics-list` prints each)",
        flag_vocab::value_roster(RANK_BY_FLAG).join("|")
    )
}

/// The `--rank-by` spelling, the key of its `flag_vocab` row, so the acceptance, the refusal and the vocabulary lookup
/// cannot be typed two ways. It is the flag NAME only: the roster is `flag_vocab::RANK_METRICS` and the catalog.
pub const RANK_BY_FLAG: &str = "--rank-by";

/// What ranked a [`ParamscanReport`]: a built-in [`RankMetric`] (the classic `--rank-by` names —
/// serializes as the same bare string as before, so default JSON is unchanged) or a named
/// objective (`vike_backtest::search::objective::SearchObjective`, serialized as its label, e.g. `"multi"`).
///
/// Read back untagged: a word a [`RankMetric`] serializes as reads as that metric, any other as its objective's
/// label, so a document reads back into the very text it was written as.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
#[serde(untagged)]
pub enum RankBy {
    Metric(RankMetric),
    Objective(String),
}

impl RankBy {
    /// The human label the report header prints: the metric's own label, or the objective's name.
    pub fn label(&self) -> &str {
        match self {
            RankBy::Metric(m) => m.label(),
            RankBy::Objective(name) => name,
        }
    }
}

/// One row of a [`ParamscanReport`]: the overrides that produced this point, plus either its
/// [`TradingResults`] (success) or the stringified `vike_backtest::HarnessError` (failure) — never both.
/// `score` is stamped only by the objective path (`vike_backtest::search::paramscan::run_paramscan_with`); the classic
/// `run_paramscan` leaves it `None`, which is skipped on serialization — so default `--json` output is unchanged.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct ParamscanRow {
    pub overrides: Vec<(String, ParamValue)>,
    pub report: Option<TradingResults>,
    pub error: Option<String>,
    /// The objective score (`vike_backtest::search::objective::SearchObjective`) of this row's report (higher is
    /// better), objective path only. A non-finite ("unrankable") score serializes as `null` — see
    /// [`serialize_opt_score`] — and a present `null` reads back as `NaN` ([`de_opt_score`]), so the key survives.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        serialize_with = "serialize_opt_score",
        deserialize_with = "de_opt_score"
    )]
    pub score: Option<f64>,
}

/// A PRESENT score: its number, or `NaN` for the `null` [`serialize_opt_score`] writes an unrankable one as (an absent
/// key is `None`, the field's default), so a row reads back into the very text it was written as.
fn de_opt_score<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<f64>, D::Error> {
    <Option<f64> as serde::Deserialize>::deserialize(d).map(|score| Some(score.unwrap_or(f64::NAN)))
}

/// Serialize a stamped score, mapping a non-finite value (a NaN "unrankable" score) to JSON
/// `null` — `None` never reaches here (it is skipped at the field level).
///
/// NB serde_json already nulls non-finite floats on its own (only float MAP KEYS are an error
/// there), so this is not a rescue from a serialization failure: it PINS that shape as the
/// documented contract — `"score": null` means unrankable — independent of the serializer backend
/// (a format that hard-errors on non-finite floats would otherwise break `--json`).
fn serialize_opt_score<S: serde::Serializer>(v: &Option<f64>, s: S) -> Result<S::Ok, S::Error> {
    match v {
        Some(x) if x.is_finite() => s.serialize_f64(*x),
        _ => s.serialize_none(),
    }
}

/// The ranked result of a whole sweep: every point (`vike_backtest::search::paramscan::ParamscanPoint`) run through
/// `vike_backtest::run::run_backtest`, sorted best-first by `rank_by` (failed rows always sort last).
///
/// Read back too (backtesthub protocol 10 carries it typed, `vike_backtesthub_client::report::ReportKindWire`): every
/// key a writer skips defaults, so a document reads back into the very text it was written as.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct ParamscanReport {
    pub rows: Vec<ParamscanRow>,
    pub rank_by: RankBy,
    /// The METHOD's own cost line — euler's budget, tpe's trial line — or `None` for the grid,
    /// which says nothing about itself and never has.
    ///
    /// ⚠ **`skip_serializing_if` is load-bearing.** The grid path leaves this `None`, so a grid
    /// document is byte-identical to the one this crate emitted before the field existed — which is
    /// what lets `crates/vike-backtesthub/tests/backtesthub_profile_roundtrip.rs`'s
    /// `profile_sweep_is_byte_identical_local_and_remote` keep comparing bytes.
    ///
    /// ⚠ It exists because a REMOTE search had nowhere to report its cost. The engine binary prints
    /// `vike_backtest::search::paramscan::Optimized::summary` to stderr and always has; a client reading
    /// `vike_backtesthub_client::proto::Response::ParamscanReport` sees only this document, so before stage
    /// 7 a remote euler or tpe run reported its budget nowhere at all. `Display` deliberately does
    /// NOT render it — the engine prints it separately, and rendering it here too would double the
    /// line on the one surface that already had it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// The currency every money cell of the sweep (`final_equity`) is in WHEN IT IS NOT THE DOLLAR,
    /// from the base profile's `account.account_currency`: a sweep varies `strategy.params` only
    /// (`profile_with_overrides`), so the ledger is one for all rows. `None` for the dollar, and then
    /// it is not serialized: a dollar sweep document is byte-identical to one written before this
    /// field existed. Set by `optimize::optimize`, the one door a profile-driven search goes through.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_currency: Option<String>,
    /// Which engine made every row, WHEN IT IS NOT AN EVENT RUN (`vector` for a base profile that stated
    /// `run.engine = "vector"`): a sweep varies `strategy.params` only, so the engine is one for all rows. An event
    /// sweep is not labelled, and then it is not serialized: its document is byte-identical to one written before
    /// this field existed, and a document without the key reads as an event sweep. Set by `optimize::optimize`.
    #[serde(default, skip_serializing_if = "RunEngine::is_events")]
    pub engine: RunEngine,
    /// The strategy file every row ran (a point varies `strategy.params` only), and the sha256 of
    /// its text as read: `crate::results::TradingResults`'s two fields of the same names,
    /// for the search. Set by `optimize::optimize`; empty, and then not serialized, where no file
    /// was recorded.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub strategy_file: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub strategy_sha256: String,
    /// The SDK the file's artifact was built against: `TradingResults::strategy_sdk`, for the search.
    /// Set by `optimize::optimize`; `None`, and then not serialized, for a `.rhai` file, a development
    /// tree's build and a document written before the field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strategy_sdk: Option<u32>,
    /// The search's anti-overfitting statistics (the deflated Sharpe of the winner, PBO, the effective trial
    /// count) over every trial's bucketed returns: stamped by `vike_backtest::search::driver::sweep`, the one driver that
    /// arms the capture, and the same block a CLI search's `report.json` carries under the same key. `None`, and
    /// then not serialized, where nothing was captured or the matrix was not measurable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overfit: Option<crate::overfit::OverfitStats>,
}

/// Render one row's `k=v` overrides joined by spaces, e.g. `size=2.0 threshold=0.1`. Empty for a
/// no-sweep single point.
fn format_overrides(overrides: &[(String, ParamValue)]) -> String {
    overrides.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(" ")
}

impl fmt::Display for ParamscanReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "paramscan ranked by {} ({} points)", self.rank_by.label(), self.rows.len())?;
        // A sweep of the vectorized kernel says so; an event sweep adds no line, so its table is byte-identical.
        if !self.engine.is_events() {
            writeln!(f, "{}: {}", crate::ENGINE_LABEL, self.engine)?;
        }
        // Every point reads one slice, so the first row that carries any speaks for them. A clean search
        // adds no line, so its table is byte-identical.
        let warned = self.rows.iter().filter_map(|row| row.report.as_ref());
        if let Some(lines) = warned.map(|r| &r.data_warnings).find(|l| !l.is_empty()) {
            writeln!(f, "data_warnings:")?;
            for line in lines {
                writeln!(f, "  {line}")?;
            }
        }
        for (i, row) in self.rows.iter().enumerate() {
            let rank = if i == 0 { "*#1".to_string() } else { format!("#{}", i + 1) };
            let overrides = format_overrides(&row.overrides);
            match &row.report {
                Some(r) => {
                    write!(
                        f,
                        "{rank:<4} {overrides:<30} ret={:.4} sharpe={:.4} max_dd={:.4} trades={}",
                        r.total_return, r.sharpe, r.max_drawdown, r.n_trades
                    )?;
                    // Objective path only — the classic run_paramscan never stamps a score, so the
                    // default table stays byte-identical.
                    if let Some(score) = row.score {
                        write!(f, " score={score:.4}")?;
                    }
                    // A zero-trade / flat row (see `zero_trade::ZeroTradeReport::analyze`) surfaces
                    // its top probable cause inline. `zero_trade` is `None` for any row that traded
                    // or moved equity, so a normal sweep table is byte-identical.
                    if let Some(top) = r.zero_trade.as_ref().and_then(|zt| zt.causes.first()) {
                        write!(f, " -- {}", top.headline)?;
                    }
                    writeln!(f)?;
                }
                None => writeln!(
                    f,
                    "{rank:<4} {overrides:<30} FAILED: {}",
                    row.error.as_deref().unwrap_or("(unknown error)")
                )?,
            }
        }
        Ok(())
    }
}
