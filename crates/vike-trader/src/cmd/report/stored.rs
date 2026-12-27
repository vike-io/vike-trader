//! `vike-trader report run:<run>` — **re-render a FINISHED run from what it left on disk**: the producer's
//! own metrics carried through verbatim, the curve's provenance, the statistics that can be
//! recomputed EXACTLY from what was kept, and an optional per-period breakdown.
//!
//! Artifact-only — no engine, no store, no socket, no node. The only inputs are the run directory
//! `vike_runs` owns and the marks store beside it, which is what lets this work on a laptop
//! with neither, on a run minted months ago, or on one somebody else produced.
//!
//! # Why this lives beside the NODE half rather than under `backtest`
//!
//! [`crate::cmd::report`] is the verb whose product is a TEARSHEET, and until now it had exactly one
//! source: a running `vike-tradehub` node's live journal. That made "re-report the backtest I ran
//! yesterday" unanswerable by the verb whose name is `report`, while
//! `crate::cmd::backtest::read::show` — the verb whose name is `show` — was the only thing that could open the
//! artifact. Four of the ten competitor tools with any backtest surface can re-report a finished run
//! (Freqtrade's `backtesting-show`, LEAN's `lean report`, QuantRocket's `zipline tearsheet`); the
//! capability was missing, not the verb. So `report` gained a SECOND SOURCE rather than the backtest
//! plane gaining a second `show`.
//!
//! # ⚠ THE HARD RULE: a statistic recomputed from a THINNED curve is refused, never printed
//!
//! `vike_runs::MAX_EQUITY_SAMPLES` caps what a run record keeps, and
//! `vike_runs::decimate` thins the curve past it — `vike_runs::RunSeries::stride`
//! above `1` means samples were DROPPED. That constant's own declared residual is the whole of the
//! problem: *"a max-drawdown recomputed from a thinned curve can be SHALLOWER than the one in
//! `REPORT_FILE`"*. So a recomputed number can silently disagree with `report.json`'s own, which is
//! the one thing a re-report may never do — the operator is holding two documents about one run and
//! has no way to know which is wrong.
//!
//! ⚠ **This said `crate::cmd::backtest::read::show`'s `refuse_an_unbuilt_renderer` "already draws this line
//! for `--breakdown`", and it does not.** That sentence read as though the two verbs applied one
//! rule to one condition; they do not, and the difference is the operator's whole experience.
//! `show` refuses `--breakdown` for EVERY run, thinned or not, because its guard sits in
//! `crate::cmd::backtest`'s `parse_read`, which sees argv alone — there is no run resolved there
//! and therefore no `stride` to test. So **this module is the only place the condition is actually
//! EVALUATED**, and it draws the line in two places rather than one:
//!
//! * [`breakdown_of`] REFUSES on a thinned curve, naming the stride, what the run produced and the
//!   cap. It is a refusal rather than a `null` because the operator ASKED — a null would read as
//!   "there were no periods".
//! * [`derived_of`] nulls the statistics a thinned curve cannot answer and says so in one sentence
//!   (`unavailable`), because nobody asked for those specifically and the document has a fixed key
//!   set. `crate::cmd::report::schema`'s `NULL_CONVENTION` is the published rule.
//!
//! ⚠ **One statistic survives decimation and it is worth knowing which**: `final_equity`.
//! `vike_runs::decimate` keeps the LAST sample unconditionally, *"so the two can never
//! disagree about where the run ENDED"*. It is therefore exact at every stride, and nulling it
//! would be this side refusing to answer a question the record answers.
//!
//! # What is RECOMPUTED, and why that is safe
//!
//! The recomputed drawdown IS `vike_analytics::metrics::max_drawdown` — CALLED, not transcribed.
//! It was a transcription until this crate gained a normal vike-analytics edge
//! (`crates/vike-trader/Cargo.toml` argues that row), and the copy is gone. What made the copy safe is
//! still the rule that decides the next one: it
//! performs no SUMMATION at all: a running peak and a running maximum, so there is no
//! `vike_math::summation::compensated_sum` ordering question and no accumulated rounding. On a WHOLE curve it is the
//! same arithmetic over the same samples as the number in `report.json`, which is what licenses this
//! module to print it beside that one.
//!
//! Per-period returns are `end / start - 1` per bucket, which is likewise division and nothing else.
//!
//! # The three shared sections are RENDERED BY THE SIBLING, not re-worded here
//!
//! The run header, the metrics block and the trade ledger already have a renderer with three-way
//! honesty about a file that is absent, on disk and unreadable, or on disk and unparseable
//! (`crate::cmd::backtest::read::show`'s `ReportState`). This module calls `show_text`, `report_state` and
//! `trades_json` rather than restating any of those sentences: two verbs printing different words
//! for the same missing file is exactly how an operator comes to believe a run did not finish when
//! its report is merely corrupt.

use std::path::Path;

use serde_json::{Value, json};
use vike_runs::{
    MAX_EQUITY_SAMPLES, RunReadError, RunSeries, SERIES_FILE, ScannedRun, read_series, scan_runs,
};

use crate::cmd::backtest::read::selector::resolve_one;
use crate::cmd::backtest::read::show::{ReportState, report_state, show_text, trades_json};
use crate::cmd::report::schema::{DOCUMENT_ID, PERIODS, REPORT_SCHEMA};
use crate::exit::{CliError, CommandResult};
use vike_analytics::walkforward::{
    RefusalAnalyticsWalkforward, RefusalAnalyticsWalkforwardId, WalkforwardResults,
};

/// Which bucket `--breakdown` groups the curve into. The roster and the argument for what is NOT
/// here are `crate::cmd::report::schema`'s [`PERIODS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Period {
    /// One row per UTC calendar day.
    Day,
    /// One row per UTC calendar month.
    Month,
}

impl Period {
    /// The spelling the operator typed, which is also what the document records.
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Period::Day => "day",
            Period::Month => "month",
        }
    }

    /// Parse `--breakdown`'s value, refusing an unknown one against the PUBLISHED roster — so the
    /// parser's sentence and `crate::cmd::report::schema::json_schema`'s `enum` can never name
    /// different sets.
    ///
    /// ⚠ **This claimed to refuse "against the PUBLISHED roster rather than against a second
    /// list", and the second list is directly below it**: the ACCEPT arms are hand-written literals
    /// with no link to [`PERIODS`] at all. Only the REFUSAL renders the roster, so the direction
    /// the doc promised held and the one it implied did not — a third bucket added to `PERIODS`
    /// would be published in the schema `enum`, advertised in `crate::cmd::report`'s `USAGE` and
    /// named in this very refusal, and then rejected by this `match`: a refusal that lists the
    /// period it is refusing. The ARGUMENT is untouched and is still why the refusal reads the
    /// roster rather than retyping it; what was missing was a test in the other direction, and
    /// `every_published_period_is_one_this_parser_accepts` is it. (The accept arms stay literals
    /// deliberately: a `PERIODS`-driven parse would have to map a string back to a variant, which
    /// is the same table written in a less readable place.)
    pub(crate) fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim() {
            "day" => Ok(Period::Day),
            "month" => Ok(Period::Month),
            other => Err(format!(
                "--breakdown '{other}' is not a period this verb knows — {}. A WEEK is \
                 deliberately absent: `vike_model::time` is this workspace's one home for calendar \
                 math and has no ISO-week labeller, and adding one here would be a second calendar \
                 home in the crate that is meant to have none.",
                PERIODS.join(" | ")
            )),
        }
    }
}

/// What `series.json` turned out to be — the same THREE-outcome shape
/// `crate::cmd::backtest::read::show`'s `ReportState` draws for `report.json`, and for the same reason: an
/// ABSENT curve is the ordinary state of a producer that keeps none, while one that is ON DISK and
/// unusable is a fault with a fix, and folding them together tells an operator their run kept no
/// curve when in fact their file is corrupt.
enum SeriesState {
    /// The producer wrote no `series.json`.
    Absent,
    /// It is there and could not be read or parsed — the reader's own words.
    Unusable(String),
    /// The document (boxed for `clippy::large_enum_variant`).
    Read(Box<RunSeries>),
}

/// Read the curve once and classify the outcome.
fn series_state(run: &ScannedRun) -> SeriesState {
    match read_series(&run.dir) {
        Ok(series) => SeriesState::Read(Box::new(series)),
        Err(RunReadError::Missing { .. }) => SeriesState::Absent,
        Err(other) => SeriesState::Unusable(other.to_string()),
    }
}

/// A number, or `null` when it is not finite — `crate::cmd::report::schema`'s `NULL_CONVENTION`
/// applied at the leaf.
///
/// ⚠ Spelled out rather than left to `serde_json`, which would do the same thing: `impl From<f64>
/// for Value` routes a non-finite value through `Number::from_f64` and lands on `Value::Null`
/// anyway (`crate::cmd::backtest::read::jsondoc`'s `a_non_finite_number_cannot_reach_this_at_all` measures
/// that mechanism from the other side). Relying on it silently would make a reader think this
/// document had never considered the case.
fn finite_or_null(x: f64) -> Value {
    if x.is_finite() { json!(x) } else { Value::Null }
}

/// The curve's PROVENANCE — never its samples.
///
/// `--export equity` (`crate::cmd::backtest::read::show`'s `export_document`) is where the samples themselves
/// come from, and duplicating 20,000 floats into a tearsheet would make the one document an
/// operator reads unreadable. What travels instead is the four numbers that say whether anything
/// computed from those samples can be trusted.
fn curve_of(series: &RunSeries) -> Value {
    json!({
        "samples": series.equity.len(),
        "source_len": series.source_len,
        "stride": series.stride,
        "whole": series.stride == 1,
        "cap": MAX_EQUITY_SAMPLES,
    })
}

/// The one-sentence reason every thinned-curve statistic is `null`. Shared by the document and the
/// human rendering so the two cannot word it differently.
fn thinned_sentence(series: &RunSeries) -> String {
    // ⚠ The CAP is an inline capture (`{MAX_EQUITY_SAMPLES}`) rather than a positional argument:
    // clippy's `uninlined_format_args` fires on a plain identifier passed positionally, and this
    // crate's clippy lane runs `-D warnings`. Field accesses and calls cannot be captured, so they
    // stay positional — the mix is the lint's own rule, not a style choice.
    format!(
        "the stored equity curve is DECIMATED (stride {}, {} samples kept of {}, cap \
         {MAX_EQUITY_SAMPLES}), so a statistic recomputed from it can disagree with report.json's \
         own — report.json is the authority for every scalar",
        series.stride,
        series.equity.len(),
        series.source_len
    )
}

/// The step a tick run kept its curve by (its `report.json`'s `returns_interval_ms`), or `None` for a curve of
/// every step: a bar run, a tick run that kept every tick, and every run saved before 2026-11-20.
fn kept_by_time(run: &ScannedRun) -> Option<i64> {
    match report_state(run) {
        ReportState::Read(report) => report.get("returns_interval_ms").and_then(Value::as_i64),
        _ => None,
    }
}

/// The one-sentence reason a curve kept by time leaves its peak and drawdown `null`, shared like
/// [`thinned_sentence`].
fn by_time_sentence(step_ms: i64) -> String {
    format!(
        "the stored equity curve is KEPT BY TIME (one close every {step_ms} ms), so a peak or a drawdown \
         recomputed from it can miss one between two closes — report.json's max_drawdown is the whole \
         path's"
    )
}

/// ⚠ **This was a TRANSCRIPTION of `vike_analytics::metrics::max_drawdown`, and its own argument for
/// being one has expired.** It read "it is a transcription rather than a call because this crate
/// links no engine crate" — and vike-analytics is a normal dependency now, declared with its
/// rationale in this crate's manifest. So the copy is deleted and the authority is called.
///
/// The transcription was safe while it existed, and the reason is worth keeping because it is the
/// rule that decides the NEXT one: there is no summation in this fold. An accumulating fold would
/// owe the `vike_math::summation::compensated_sum` ordering question this workspace's bit-parity rests on, and two
/// copies of THAT could diverge in the last bit. A running max owes nothing. A future fold that
/// sums may not be transcribed at all.
use vike_analytics::metrics::max_drawdown;

/// The statistics this verb RECOMPUTES, each either a number or `null` with a published reason.
///
/// Three rows and three different dispositions, which is the whole content of this function:
///
/// * `final_equity` — the last kept sample, and EXACT at every stride, because
///   `vike_runs::decimate` keeps the final sample unconditionally.
/// * `peak_equity` — `null` on a thinned curve: the peak may be one of the dropped samples.
/// * `max_drawdown` — `null` on a thinned curve, where it could only ever be SHALLOWER than
///   `report.json`'s (that constant's own declared residual).
///
/// A tick run's curve KEPT BY TIME (`by_time`, its report's `returns_interval_ms`, decision 0078's amendment of
/// 2026-11-20) is not decimated and still not the path: it holds one close a step, so its peak and drawdown are
/// `null` too, and `report.json` holds the whole path's drawdown ([`by_time_sentence`]).
fn derived_of(series: &RunSeries, by_time: Option<i64>) -> Value {
    let whole = series.stride == 1;
    let exact = whole && by_time.is_none();
    let exact_and_present = exact && !series.equity.is_empty();
    // Present at every stride — see this function's doc. `null` only when there is no sample at all,
    // which is a curve document with an empty vector rather than a thinned one.
    let final_equity = series.equity.last().copied().map_or(Value::Null, finite_or_null);
    let peak_equity = if exact_and_present {
        finite_or_null(series.equity.iter().copied().fold(f64::NEG_INFINITY, f64::max))
    } else {
        Value::Null
    };
    let max_dd =
        if exact_and_present { finite_or_null(max_drawdown(&series.equity)) } else { Value::Null };
    let unavailable = match (whole, by_time) {
        (false, _) => Value::String(thinned_sentence(series)),
        (true, Some(step_ms)) => Value::String(by_time_sentence(step_ms)),
        (true, None) => Value::Null,
    };
    json!({
        "exact": exact,
        "final_equity": final_equity,
        "peak_equity": peak_equity,
        "max_drawdown": max_dd,
        "unavailable": unavailable,
    })
}

/// The UTC bucket label a sample's timestamp falls in.
///
/// Built on `vike_model::time::utc_parts`, the one millisecond-to-calendar split. ⚠ It formats the
/// parts itself rather than slicing `vike_model::time::epoch_ms_to_utc_date`'s output: that string
/// is `{y:04}-{m:02}-{d:02}`, so a year outside four digits (or a negative one) changes its LENGTH
/// and a byte slice would silently mislabel the row.
fn period_label(period: Period, ts_ms: i64) -> String {
    let (y, mo, d, ..) = vike_model::time::utc_parts(ts_ms);
    match period {
        Period::Day => format!("{y:04}-{mo:02}-{d:02}"),
        Period::Month => format!("{y:04}-{mo:02}"),
    }
}

/// Per-period returns off the stored curve, or a REFUSAL naming what is wrong with the artifact.
///
/// Five refusals, each a different fact about the run and each answered on its own rung:
///
/// * no `series.json` — [`crate::exit::Exit::Empty`]. That rung exists so *"the gate passed"* and
///   *"the gate checked nothing"* stop sharing a number, and a breakdown over a run with no curve is
///   precisely nothing evaluated.
/// * an empty curve — the same rung, for the same reason.
/// * `series.json` on disk and unusable — [`crate::exit::Exit::Failed`], naming the reader's words.
/// * **a THINNED curve — `Exit::Failed`, and this is the refusal this module exists around.** See
///   the module doc: a period breakdown computed off dropped samples disagrees with `report.json`
///   and nothing says so.
/// * no timestamps, or a curve whose timestamps do not line up with it — `Exit::Failed`. A bucket
///   is a function of TIME, so an untimestamped curve cannot be bucketed at all;
///   `vike_runs::RunSeries::is_aligned` is the document's own invariant and a reader asserts
///   it rather than trusting it.
///
/// ⚠ **Not `Exit::Usage`, for any of them.** The command line is correct — it is the ARTIFACT that
/// cannot answer — and a wrapper that read a `2` here would go looking for a flag to fix.
///
/// # The FIRST row's base
///
/// Every row's `start_equity` is the PREVIOUS period's close, which is what makes consecutive
/// returns chain. The first row has no previous period, so its base is the curve's own first sample
/// — its return is therefore measured from the run's opening equity rather than from a prior close.
/// Stated because it is the one row whose meaning differs, and because the alternative (dropping
/// the first row) throws away the only period a short run has.
///
/// ⚠ A declared residual: rows are groups of CONSECUTIVE equal labels, so a `series.json` whose
/// timestamps are not ascending renders a label more than once, in curve order. Sorting or merging
/// would hide a corrupt artifact behind a tidy table, which is the trade this family refuses
/// everywhere else.
fn breakdown_of(run: &ScannedRun, series: &SeriesState, period: Period) -> CommandResult<Value> {
    let series = match series {
        SeriesState::Absent => {
            return Err(CliError::empty(format!(
                "{} wrote no {SERIES_FILE} — there is no equity curve to break down. This producer \
                 keeps no curve, or the run was minted before the run record held one; `report {}` \
                 without --breakdown still renders everything the artifact does hold.",
                run.run_id, run.run_id
            )));
        }
        SeriesState::Unusable(why) => {
            return Err(CliError::failed(format!(
                "{SERIES_FILE} IS on disk for {} and cannot be used ({why}) — the run itself \
                 finished; open the file or fix its permissions",
                run.run_id
            )));
        }
        SeriesState::Read(s) => s,
    };

    if series.equity.is_empty() {
        return Err(CliError::empty(format!(
            "{}'s {SERIES_FILE} holds no equity samples at all ({} produced) — nothing to break \
             down",
            run.run_id, series.source_len
        )));
    }
    // ⚠ THE RULE, and the one place it is ever tested against a run. This comment read "the same
    // refusal with the run's own numbers in it", which overstated the pairing:
    // `crate::cmd::backtest::read::show`'s `refuse_an_unbuilt_renderer` cites this same ground for
    // `--breakdown` and then applies it to every run, having no `stride` to read — so this is not
    // that refusal with numbers added, it is the refusal that can be WRONG, and therefore the one
    // that fires only when the curve really was thinned.
    if series.stride != 1 {
        return Err(CliError::failed(format!(
            "--breakdown is refused for {}: {}. `--export equity` (`vike-trader backtest show {} \
             --export equity`) hands you the curve that IS stored, stride and all, so nothing is \
             hidden — what is refused is a NUMBER that would look exact and is not.",
            run.run_id,
            thinned_sentence(series),
            run.run_id
        )));
    }
    if series.equity_timestamp.is_empty() {
        return Err(CliError::failed(format!(
            "--breakdown is refused for {}: its {SERIES_FILE} carries no timestamps. \
             `vike_runs::RunSeries::equity_timestamp` is documented as EMPTY when the producer does \
             not track them, which every vector kernel does not — and a period is a function of \
             TIME, so an untimestamped curve cannot be bucketed at all. Numbering the samples \
             instead would invent periods the run never had.",
            run.run_id
        )));
    }
    if !series.is_aligned() {
        return Err(CliError::failed(format!(
            "--breakdown is refused for {}: its {SERIES_FILE} breaks its own invariant — {} \
             timestamps for {} equity samples, where \
             `vike_runs::RunSeries::is_aligned` requires the same length or none. The \
             document is misaligned, so every bucket boundary in it is a guess.",
            run.run_id,
            series.equity_timestamp.len(),
            series.equity.len()
        )));
    }

    let mut rows: Vec<Value> = Vec::new();
    let mut label = String::new();
    let mut open = false;
    let mut start = series.equity[0];
    let mut end = series.equity[0];
    for (&eq, &ts) in series.equity.iter().zip(series.equity_timestamp.iter()) {
        let this = period_label(period, ts);
        if !open {
            label = this;
            open = true;
            end = eq;
        } else if this == label {
            end = eq;
        } else {
            rows.push(period_row(&label, start, end));
            // The closed period's last sample is the next period's base — which is what makes
            // consecutive rows chain into the run's whole return.
            start = end;
            end = eq;
            label = this;
        }
    }
    if open {
        rows.push(period_row(&label, start, end));
    }
    Ok(json!({ "period": period.as_str(), "rows": rows }))
}

/// One breakdown row. `return` is `null` when the base is zero or non-finite — the null convention,
/// applied where the division would otherwise produce an infinity somebody reads as a result.
fn period_row(label: &str, start: f64, end: f64) -> Value {
    let ret = if start.is_finite() && start != 0.0 && end.is_finite() {
        finite_or_null(end / start - 1.0)
    } else {
        Value::Null
    };
    json!({
        "period": label,
        "start_equity": finite_or_null(start),
        "end_equity": finite_or_null(end),
        "return": ret,
    })
}

/// The document, with the FIXED top-level key set `crate::cmd::report::schema`'s `TOP_LEVEL_KEYS`
/// publishes: every key always present, an absent section `null`.
fn document(run: &ScannedRun, series: &SeriesState, breakdown: Option<&Value>) -> Value {
    let (curve, derived) = match series {
        SeriesState::Read(s) => (curve_of(s), derived_of(s, kept_by_time(run))),
        SeriesState::Absent => (Value::Null, Value::Null),
        // The fault names ITSELF rather than reading as absent — the same shape
        // `crate::cmd::backtest::read::show`'s `ReportState::to_json` uses, and for the same reason: `null`
        // is what "the producer kept no curve" means, and a `jq` consumer has to tell them apart.
        SeriesState::Unusable(why) => (json!({ "error": "unusable", "detail": why }), Value::Null),
    };
    let m = &run.manifest;
    json!({
        "document": DOCUMENT_ID,
        "schema": REPORT_SCHEMA,
        "run": {
            "run_id": run.run_id,
            "kind": m.kind,
            "produced_by": m.produced_by,
            "started_at": m.started_at,
            "finished_at": m.finished_at,
            "git_sha": m.git_sha,
        },
        "metrics": report_state(run).to_json(),
        "trades": trades_json(run),
        "curve": curve,
        "derived": derived,
        "breakdown": breakdown.cloned().unwrap_or(Value::Null),
    })
}

/// The human rendering: the sibling's header, metrics and ledger, then the three sections this verb
/// adds.
///
/// ⚠ The first three come from `crate::cmd::backtest::read::show`'s `show_text` rather than being re-worded —
/// see this module's doc. The `config` section is deliberately NOT asked for: a resolved profile is
/// a page of TOML and a tearsheet is a page somebody reads, and `backtest show <id> --config`
/// already prints it.
fn render_text(run: &ScannedRun, series: &SeriesState, breakdown: Option<&Value>) -> String {
    let mut out = show_text(run, true, true, false);

    out.push_str("\ncurve\n");
    match series {
        SeriesState::Absent => out.push_str(&format!(
            "  no {SERIES_FILE} — this producer kept no equity curve, so nothing below is derived\n"
        )),
        SeriesState::Unusable(why) => out.push_str(&format!(
            "  {SERIES_FILE} IS on disk and cannot be used ({why}) — the run itself finished\n"
        )),
        SeriesState::Read(s) => {
            out.push_str(&format!(
                "  {} samples kept of {} (stride {}, cap {MAX_EQUITY_SAMPLES})\n",
                s.equity.len(),
                s.source_len,
                s.stride
            ));
            let by_time = kept_by_time(run);
            match (s.stride == 1, by_time) {
                (true, None) => out.push_str("  WHOLE — a statistic recomputed from it is exact\n"),
                (true, Some(step_ms)) => {
                    out.push_str(&format!("  kept by time — {}\n", by_time_sentence(step_ms)));
                }
                (false, _) => out.push_str(&format!("  THINNED — {}\n", thinned_sentence(s))),
            }
            out.push_str("\nderived\n");
            let d = derived_of(s, by_time);
            for key in ["final_equity", "peak_equity", "max_drawdown"] {
                // ⚠ A `null` prints as the WORD rather than as a blank: the whole point of the null
                // convention is that "undefined" is visibly not `0`, and a blank column reads as a
                // rendering bug.
                out.push_str(&format!("  {key} = {}\n", d[key]));
            }
            if let Some(why) = d["unavailable"].as_str() {
                out.push_str(&format!("  (the nulls above: {why})\n"));
            }
        }
    }

    if let Some(b) = breakdown {
        out.push_str(&format!("\nbreakdown ({})\n", b["period"].as_str().unwrap_or("-")));
        out.push_str(&format!("  {:<12}{:>16}{:>16}{:>14}\n", "period", "start", "end", "return"));
        for row in b["rows"].as_array().map(Vec::as_slice).unwrap_or_default() {
            // ⚠ Rendered to STRINGS first. `serde_json::Value`'s own `Display` writes straight to
            // the writer and honours none of the formatter's width or alignment flags, so
            // `{:>16}` on a `Value` compiles and silently pads nothing — a column that looks
            // aligned in the source and is ragged on screen.
            out.push_str(&format!(
                "  {:<12}{:>16}{:>16}{:>14}\n",
                row["period"].as_str().unwrap_or("-"),
                row["start_equity"].to_string(),
                row["end_equity"].to_string(),
                row["return"].to_string()
            ));
        }
    }
    out
}

/// **A walk-forward run saved before backtesthub protocol 9 is REFUSED**, with
/// [`RefusalAnalyticsWalkforward::SavedBeforeSteps`] (its `report.json` holds `windows` and four numbers where the
/// results now hold `steps` and `overall`): `vike_analytics::walkforward::WalkforwardResults`'s
/// `read_stored`, the one typed read, decides it, for a walk and for each path of a combinatorial
/// one, and this reads its id ([`saved_before_steps`]). Never converted (no migrations); `vike-trader backtest show`
/// still prints the file verbatim. Every other run, and a report that is absent, unreadable or not JSON (which the
/// rendering itself names), passes untouched.
fn refuse_a_walk_saved_before_its_steps(run: &ScannedRun) -> CommandResult<()> {
    let ReportState::Read(report) = report_state(run) else { return Ok(()) };
    let walks = match run.manifest.detail.get("protocol").and_then(Value::as_str) {
        Some("walkforward") => vec![report],
        Some("combinatorial_walkforward") => {
            report.get("paths").and_then(Value::as_array).cloned().unwrap_or_default()
        }
        _ => return Ok(()),
    };
    for walk in walks {
        if let Err(why) = WalkforwardResults::read_stored(&walk.to_string())
            && saved_before_steps(&why)
        {
            return Err(CliError::failed(format!("{}: {why}", run.run_id)));
        }
    }
    Ok(())
}

/// Whether `why` is the refusal of a walk saved before its steps: by its id, whatever its words say.
fn saved_before_steps(why: &RefusalAnalyticsWalkforward) -> bool {
    why.id() == RefusalAnalyticsWalkforwardId::SavedBeforeSteps
}

/// The run a `run:<selector>` names, out of this project's run directory: the first half of the
/// stored source, and what tells [`crate::cmd::report`] whether the run is a stored backtest or a
/// FORWARD run (whose report is its account's). A walk-forward saved before protocol 9 is refused
/// here (`refuse_a_walk_saved_before_its_steps`), so `report` and `--compare` refuse it alike.
///
/// `runs_root` and `marks_root` are PARAMETERS for the reason every path in this family is one: a
/// `src/cmd/` file may not resolve a project for itself — the rule
/// `crates/vike-ops/tests/settings_secrets/settings_registry.rs`'s `LIBRARY_PIN` ratchets down. `None` is a process
/// with no project above the working directory, which is an ordinary state and is refused with a
/// sentence rather than assumed away.
pub(crate) fn resolve_run(
    runs_root: Option<&Path>,
    marks_root: Option<&Path>,
    selector: &str,
) -> CommandResult<ScannedRun> {
    let root = runs_root.ok_or_else(|| {
        CliError::failed(
            "no project directory above the working directory, so there is no runs directory to \
             read. `vike-trader init` creates one, or name it with VIKE_USER_DATA_DIR.",
        )
    })?;
    let scan = scan_runs(root);
    // ⚠ STDERR, in both modes: one unreadable run directory must not make a machine-readable
    // document unparseable. `crate::cmd::backtest::read`'s module doc states the rule for the whole family.
    for problem in &scan.diagnostics {
        eprintln!("vike-trader report: {problem}");
    }
    let run = resolve_one(&scan, marks_root, selector)?;
    refuse_a_walk_saved_before_its_steps(run)?;
    Ok(run.clone())
}

/// The stored source's rendering of a resolved `run` ([`resolve_run`]): the document, or the human
/// rendering.
pub(crate) fn render_stored(
    run: &ScannedRun,
    breakdown: Option<Period>,
    json_out: bool,
) -> CommandResult<String> {
    let series = series_state(run);
    // ⚠ Computed BEFORE anything is printed, so a refusal exits with nothing on stdout. A document
    // that had already been emitted beside a non-zero rung would hand a `set -e` caller half an
    // answer.
    let breakdown = match breakdown {
        Some(p) => Some(breakdown_of(run, &series, p)?),
        None => None,
    };
    // ⚠ BOTH renderings end with exactly one newline, so the caller can `print!` the answer the way
    // `crate::cmd::backtest::read::show`'s `run_show` does. The text form already ends with one; the JSON form
    // gets it added, because `to_string_pretty` does not and a document glued to the shell prompt is
    // a papercut on the surface whose whole audience is a script.
    if json_out {
        let doc = document(run, &series, breakdown.as_ref());
        let text = serde_json::to_string_pretty(&doc)
            .unwrap_or_else(|e| format!("{{\"error\":\"cannot render the document: {e}\"}}"));
        Ok(format!("{text}\n"))
    } else {
        Ok(render_text(run, &series, breakdown.as_ref()))
    }
}

/// **A stored backtest's period: its curve's first sample to its LAST BAR's close**, inclusive, the span the
/// run covered. A bar run stamps each sample with its bar's OPEN, so the last bar closes one `[data]
/// interval` (the run's stored profile) after its stamp; a tick run's last sample is its last event. `None`
/// with no curve. When the close cannot be read the period ends at the last OPEN and the note says so.
pub(crate) fn stored_period(
    run: &ScannedRun,
    equity_timestamp: &[i64],
) -> (Option<vike_analytics::TradingPeriod>, Option<String>) {
    let (Some(&from_ms), Some(&last)) = (equity_timestamp.first(), equity_timestamp.last()) else {
        return (None, None);
    };
    let config = vike_runs::read_config_toml(&run.dir).ok();
    match last_bar_width_ms(config.as_deref()) {
        Ok(width) => {
            let to_ms = last.saturating_add(width.max(1) - 1);
            (Some(vike_analytics::TradingPeriod { from_ms, to_ms }), None)
        }
        Err(why) => (
            Some(vike_analytics::TradingPeriod { from_ms, to_ms: last }),
            Some(format!(
                "its period ends at its last bar's OPEN ({}), not its close: {why}",
                vike_model::time::utc_rfc3339(last.div_euclid(1000))
            )),
        ),
    }
}

/// The width of a stored run's last bar, out of its stored profile's `[data]`: its `interval` for `kind =
/// "bar"`, one millisecond for `kind = "tick"` (a sample is an event). Why it cannot be read, otherwise.
fn last_bar_width_ms(config_toml: Option<&str>) -> Result<i64, String> {
    use vike_model::run_request::replay::ReplayKind;
    let text = config_toml.ok_or("the run stored no config.toml, so its bar width is unknown")?;
    let profile: toml::Value = toml::from_str(text)
        .map_err(|e| format!("its stored config.toml is not valid TOML ({e})"))?;
    let data = profile.get("data");
    let kind: ReplayKind = data
        .and_then(|d| d.get("kind"))
        .cloned()
        .ok_or("its stored config.toml names no [data] kind")?
        .try_into()
        .map_err(|e| format!("its stored [data] kind is not bar or tick ({e})"))?;
    match (kind, data.and_then(|d| d.get("interval")).and_then(toml::Value::as_str)) {
        (ReplayKind::Tick, _) => Ok(1),
        // shortcut: an absent interval is the profile's default (`1d` today), not copied here; it says unknown.
        (ReplayKind::Bar, None) => {
            Err("its stored config.toml names no [data] interval, so its bar width is unknown"
                .into())
        }
        (ReplayKind::Bar, Some(i)) => vike_marketdata::interval::interval_ms(i)
            .filter(|w| *w > 0)
            .ok_or(format!("its stored [data] interval {i:?} is not one this verb reads")),
    }
}

#[path = "stored_tests.rs"]
#[cfg(test)]
mod stored_tests;
