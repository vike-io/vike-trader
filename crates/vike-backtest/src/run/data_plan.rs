//! **What a run is about to READ, answered before it reads it** — the plan, the coverage gate and
//! the point-in-time universe rule, over one resolution of the slice.
//!
//! This module BUILDS them; the plan's types (`DataPlan`, the two verdicts, the explained answer) and the plan's own
//! renderer live in `vike_backtesthub_client::data_plan`, below both sides, since backtesthub protocol 10's step V9
//! carries the plan typed.
//!
//! # Why one module for three flags
//!
//! `data.explain`, `data.require_coverage` and `data.universe` ask three different questions of the
//! SAME two facts: which series will this run open, and what does the store hold for each of them
//! over the requested window. Splitting them would have meant resolving the slice three times and
//! then keeping three answers in step — and the slice resolution is not trivial (the tick lanes a
//! `SeriesKind` filter admits, the GROUPED directories the tick readers union in). So the slice is
//! resolved ONCE, by [`planned_series_ids`], which already had to answer
//! exactly this for the run ADDRESS; this module joins the store's own answers onto it and the
//! three rules read the join.
//!
//! # ⚠ Almost none of this is new machinery, and the part that is, is small
//!
//! The pieces were already here and nothing had put them together:
//!
//! * [`planned_series_ids`] resolves the slice (moved here-ward from
//!   `backtest_cli` so the trait route can reach it — its own doc carries the move).
//! * `vike_data::HistoryStore::inventory` gives every held series with its cheap coverage (rows,
//!   bytes, parts, dates, first/last ts) as a manifest FOLD — no Parquet scan.
//! * `vike_data::HistoryStore::series_gaps` gives the holes inside a recorded span.
//! * `vike_data::store::coverage`'s cross-KIND report already argues the failure this gate exists to
//!   stop, and has since it was written.
//!
//! What genuinely did not exist is `vike_data::window_shortfall`: coverage of a REQUESTED WINDOW.
//! `find_gaps` reports holes STRICTLY INSIDE the recorded span, so a window opening a month before
//! a series' first row has no gap at all by that definition — which is the commonest shape of the
//! failure and the one every existing tool was blind to.
//!
//! # What the gate can and cannot see
//!
//! It knows what the file index knows: which days exist and how many rows they hold. A day that is
//! PRESENT and was recorded through a feed outage passes — `vike_data::store::quality` is the question
//! over scanned rows, and a coverage gate that implied otherwise would be worse than none.
//!
//! ⚠ And it inherits the GROUPED-SERIES residual from the slice resolver, wearing the opposite
//! sign. A grouped series' coverage is the whole group's, so a window the group covers reads as
//! covered for a symbol whose own rows may be absent from it. For an ADDRESS that direction is
//! conservative (two identical runs can fail to match); for a GATE it is PERMISSIVE — it can pass a
//! run it should have stopped. Neither can be narrowed until the store exposes per-symbol
//! statistics inside a grouped part. Stated here rather than left to be discovered, because a gate
//! whose blind spot is undocumented is worse than no gate.
//!
//! # The posture split: the PLAN is total, the GATE refuses
//!
//! [`plan_data`] never fails on a store that cannot answer — an un-enumerable store yields a plan
//! with no row counts and a NOTE saying so, because `data.explain`'s whole job is to report
//! honestly and "I could not ask" is a report. [`enforce`] takes the opposite posture on the same
//! input: a store that cannot enumerate its inventory, or will not report the holes in a series it
//! holds, cannot PROVE coverage, so an armed gate
//! refuses rather than passing. One resolution, two dispositions, and the disposition belongs to
//! the caller's question rather than to the data.
//!
//! # ⚠ Where the refusals live, and why not in the profile surface
//!
//! The refusals raised here are STORE facts (`HarnessError::Data`), not profile-schema refusals.
//! The `[data]` key SPELLINGS are refused in `crates/vike-backtest/src/run/profile.rs` as
//! `HarnessError::Validation` (a `crate::run::refusals::RefusalBacktestProfile`), which the published profile
//! surface lists — which is right, because a reader of that surface is asking what their profile may
//! say. A store's coverage is not something a profile can say, so it is not published there.
//!
//! # Nothing here formats a float
//!
//! `vike_data::SeriesCoverage` is integers throughout and so is every span; the durations rendered
//! (`vike_backtesthub_client::data_plan::human_ms`) are integer division. Same rule `vike_backtesthub::run_fingerprint` states and for the same reason —
//! a float rendering is exactly where two platforms disagree.

#[cfg(test)]
use vike_data::window_shortfall;
use vike_model::run_request::gap::OnGap;

mod conversion;
mod inputs;
mod price;
mod verdict;

pub use self::conversion::{
    DataPlanConversion, converts_one_to_one_where_missing, picked_conversions,
    refuse_unplanned_conversions,
};
pub(crate) use self::conversion::{
    book_conversions, books, conversion_quotes, load_conversions, one_to_one_lines, picked_lines,
    quoted_in,
};
pub use self::inputs::{
    DataPlanInput, declared_inputs, input_shortfall, kept_venues, kept_venues_and_names,
    refuse_unplanned_inputs, resolve_inputs,
};
pub(crate) use self::inputs::{judge_on_own_input, load_inputs, own_series, parse_series_name};
pub use self::price::{RunKind, RunWindow, run_events};
#[cfg(test)]
use self::verdict::fetch_hint;
pub use self::verdict::{
    auxiliary_series, coverage_verdict, coverage_verdict_lines, enforce, explain_document,
    explain_lines, plan_data, planned_series_ids, universe_verdict, universe_verdict_lines,
};

/// **The reads of a run of `profile` before its price lane that wait on nothing read before them** (its kept rows are
/// read already), named in the order the run makes them: its inputs' ([`load_inputs`]), then `ListSeries` and each
/// pair a row names ([`load_conversions`]), each over the window that read asks. The run names them to its store
/// ahead, with its price bars (`vike_data::HistoryStore::prefetch`: a sandboxed child asks its hub for all of them at
/// once), and still makes and judges each through its own verb in its own order, so its refusals keep their order. A
/// read named here that a refusal stops is never made; one this cannot name is left to its verb.
pub(crate) fn planned_reads(
    profile: &crate::run::profile::ProfileBacktest,
    declared: &[String],
) -> Vec<vike_data::PlannedRead> {
    let mut reads = inputs::input_reads(profile, declared);
    reads.extend(conversion::conversion_reads(profile));
    reads
}

/// The three `[data]` coverage keys folded into the one value the gate consults.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoverageGate {
    /// `data.require_coverage`. `false` (the default) makes the whole gate a no-op that reads
    /// nothing from the store — see [`enforce`].
    pub armed: bool,
    /// `data.max_gap` resolved to ms, or `None` for ZERO tolerance (any missing span is a finding).
    pub max_gap_ms: Option<i64>,
    pub on_gap: OnGap,
}

#[path = "data_plan_tests.rs"]
#[cfg(test)]
mod data_plan_tests;
