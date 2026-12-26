//! Cross-KIND coverage: "for this instrument, which days do I have trades, quotes AND book for?"
//!
//! `HistoryStoreDataFusion::series_gaps` already answers that per SERIES, and the store partitions by
//! `kind` first — so `kind=trade`, `kind=quote` and `kind=book` are separate series with separate
//! manifests, and a day can be present in one and missing in another. That fact is what makes this
//! module possible without any new detection: the per-kind truth is already on disk. What was
//! missing is the JOIN — nobody asked the three manifests the same question and lined the answers up
//! per instrument.
//!
//! **Why the join is the thing that matters, not the per-series gaps.** The backfill sources are not
//! interchangeable, and their differences are per-kind:
//!
//! | source | trade | quote | book |
//! |---|---|---|---|
//! | Polymarket's own API (as this workspace can use it today) | yes | no | **no** |
//! | the pmxt / `data.vike.io` archives | yes | derived | yes |
//!
//! So "I filled that gap from the venue" can leave a window that has a complete trade tape and **no
//! book at all**. Per-series, both facts are visible and neither is alarming. Joined, the hole is
//! obvious — and a market-making strategy backtested over that window is running on no book while
//! reporting fills.
//!
//! Cheap by construction: this is a manifest fold, exactly like the two functions it composes. NO
//! DataFusion scan, no Parquet read. It is a directory-listing-shaped cost, so the Data Manager can
//! call it on open.
//!
//! ROW-LEVEL trust — a day that is PRESENT but was recorded through a feed outage — is a different
//! question, answered by [`crate::store::quality`] over scanned rows. This module only knows what the file
//! index knows: which days exist.
//!
//! # Why these types derive serde
//!
//! [`HistoryStore::coverage_report`](crate::HistoryStore::coverage_report) is a TRAIT verb, and one of its
//! impls is an RPC one (`vike_datahub_client::HistoryStoreDatahub`), so the report crosses the datahub
//! wire whole — exactly like [`crate::SeriesCoverage`], and for the same reason: this is a manifest
//! FOLD, kilobytes of day indices, not a data slice, so shipping it entire does not breach the
//! compute-to-data rule. The derives live on the value types rather than on a parallel wire DTO so
//! the answer a remote caller folds is bit-identical to the one a local caller folds — there is no
//! second shape to keep in step.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::store::series::SeriesId;
use vike_model::{SeriesOrigin, StoreKindId};

/// Pure gap-finder: given a set of "present" integer positions (typically UTC-day indices, but the
/// function has no date knowledge, so ms-at-UTC-midnight or any other evenly-stepped unit works too)
/// and the expected step between consecutive positions, return the inclusive `[start,end]` ranges of
/// MISSING positions strictly between the first and last present entry (contiguous runs of absent
/// slots). `present_days` need not be pre-sorted or de-duplicated. Fewer than two distinct entries
/// (nothing to have a gap *between*) or a non-positive step both return `vec![]` rather than
/// erroring — an absent or single-day series has no gaps to report.
///
/// Example: `find_gaps(&[1, 2, 5, 6], 1) == vec![(3, 4)]` — days 3 and 4 are missing between the
/// runs `[1,2]` and `[5,6]`. A fully contiguous input (`[1,2,3,4]`) returns `vec![]`.
///
/// Lives here rather than beside `HistoryStoreDataFusion::series_gaps` (which uses it) because it is pure
/// and BOTH consumers need it: `series_gaps` is in the engine crate `vike-store`, and this module
/// must stay engine-free like its siblings `quality` and `series`. One rule, one implementation.
pub fn find_gaps(present_days: &[i64], expected_step_days: i64) -> Vec<(i64, i64)> {
    if expected_step_days <= 0 {
        return Vec::new();
    }
    let mut days: Vec<i64> = present_days.to_vec();
    days.sort_unstable();
    days.dedup();
    if days.len() < 2 {
        return Vec::new();
    }
    let mut gaps = Vec::new();
    for w in days.windows(2) {
        let (previous, current) = (w[0], w[1]);
        if current - previous > expected_step_days {
            gaps.push((previous + expected_step_days, current - expected_step_days));
        }
    }
    gaps
}

/// The tick-lane kinds a coverage report lines up. Bars are deliberately excluded: they are derived
/// from trades, so a missing bar day next to a present trade day is a resample that has not been run
/// — not a hole in the tape, and reporting it as one would train an operator to ignore the report.
///
/// `depth` is here because it is where a venue's L2 actually lands for some feeds: the recorder's
/// binance `BTCUSDT.P` records `trade` + `depth` and no `book` at all (`book` is the event lane,
/// `depth` the conflated-snapshot one). Omitting it made the report claim that instrument had no L2
/// while 34 rows of it sat on disk.
pub const TICK_KINDS: [StoreKindId; 4] =
    [StoreKindId::Trade, StoreKindId::Quote, StoreKindId::Book, StoreKindId::Depth];

/// One instrument's identity across kinds: the `(venue, label)` pair, where `label` is the symbol
/// for a per-symbol series and the group for a grouped one.
///
/// Grouped and per-symbol series of the SAME instrument are deliberately different instruments here.
/// They are different directories with different manifests, and a family that was recorded
/// per-symbol before grouping existed genuinely has its history in two places — a report that
/// silently merged them would hide exactly that migration.
///
/// Its `Ord` is by hand, over the venue's WORD (a [`SeriesOrigin`] has none of its own), so a report keeps the order
/// it had while the venue was text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct InstrumentCoverageKey {
    pub venue: SeriesOrigin,
    /// `SeriesId::label()` — the symbol, or the group for a grouped series.
    pub label: String,
    /// `true` when this instrument's series are `group=` directories.
    pub grouped: bool,
}

impl Ord for InstrumentCoverageKey {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        (self.venue.word(), &self.label, self.grouped).cmp(&(
            other.venue.word(),
            &other.label,
            other.grouped,
        ))
    }
}

impl PartialOrd for InstrumentCoverageKey {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// What one kind has for one instrument.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct InstrumentCoverageKindDays {
    /// UTC-day indices present (days since the epoch), ascending.
    pub present: Vec<i64>,
    /// Inclusive `[start,end]` UTC-day-index ranges MISSING strictly inside the recorded span.
    pub gaps: Vec<(i64, i64)>,
}

impl InstrumentCoverageKindDays {
    /// `true` when this kind has no series at all for the instrument — distinct from having a series
    /// with gaps in it. "Never recorded" and "recorded with holes" call for different actions.
    pub fn absent(&self) -> bool {
        self.present.is_empty()
    }

    /// Total missing days across every gap range.
    pub fn missing_days(&self) -> usize {
        self.gaps.iter().map(|(a, b)| (b - a + 1).max(0) as usize).sum()
    }
}

/// One instrument's per-kind coverage, joined.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct InstrumentCoverage {
    pub key: InstrumentCoverageKey,
    /// Keyed by kind; every [`TICK_KINDS`] entry is always present, so an ABSENT kind is a row with
    /// `present: []` rather than a missing map entry. A caller rendering this must not be able to
    /// confuse "no book" with "I forgot to look for book" — and that same distinction is why
    /// [`Self::partial_days`] measures against [`Self::recorded_kinds`] instead of this full set.
    pub kinds: BTreeMap<StoreKindId, InstrumentCoverageKindDays>,
}

impl InstrumentCoverage {
    /// The union of days any kind has — the instrument's overall recorded span.
    pub fn spanned_days(&self) -> Vec<i64> {
        let mut all: BTreeSet<i64> = BTreeSet::new();
        for k in self.kinds.values() {
            all.extend(k.present.iter().copied());
        }
        all.into_iter().collect()
    }

    /// The kinds this instrument actually records — those with at least one day, i.e. the
    /// complement of [`InstrumentCoverageKindDays::absent`]. This, not [`TICK_KINDS`], is what [`Self::partial_days`]
    /// holds each day against; see there for why.
    ///
    /// Returned in [`TICK_KINDS`] order rather than the map's alphabetical one, so a rendered
    /// `missing_kinds` list reads in the same order it always has.
    pub fn recorded_kinds(&self) -> Vec<StoreKindId> {
        TICK_KINDS.into_iter().filter(|k| self.kinds.get(k).is_some_and(|d| !d.absent())).collect()
    }

    /// Days where some of this instrument's RECORDED kinds have data and others do not — the
    /// report's whole point.
    ///
    /// This is what a half-failed recording looks like: the trade tape keeps flowing while the book
    /// pump is dead. Per-kind neither series looks wrong — each is contiguous on its own — so this
    /// is the only place it shows.
    ///
    /// ## Measured against the instrument's own kinds, NOT against [`TICK_KINDS`]
    ///
    /// A kind that was NEVER recorded is a different fact, and one this type already names:
    /// [`InstrumentCoverageKindDays::absent`], whose doc says as much — *"'never recorded' and 'recorded with holes'
    /// call for different actions"*. Holding every day against the global list conflated the two,
    /// so an instrument that simply has no book series was reported partial on **every day it will
    /// ever have**. That is a permanent ⚠ carrying no day-to-day information, which is precisely
    /// how an operator learns to ignore a warning column.
    ///
    /// Nothing is lost by narrowing it. "This instrument has no book at all" is already visible in
    /// the Data Manager without a warning glyph: there is no `book` row. And the venue-backfill
    /// case that motivated the report — a trade tape restored where no book history exists to
    /// fetch — still reports, so long as the book series exists for any day at all: those days have
    /// trade and no book, and are partial. The only case dropped is the one that was never a *day*
    /// problem to begin with.
    pub fn partial_days(&self) -> Vec<InstrumentCoveragePartialDay> {
        let recorded = self.recorded_kinds();
        // One recorded kind can never disagree with itself, and zero has nothing to compare.
        if recorded.len() < 2 {
            return Vec::new();
        }
        let mut out = Vec::new();
        for day in self.spanned_days() {
            let missing: Vec<StoreKindId> = recorded
                .iter()
                .copied()
                .filter(|k| {
                    self.kinds.get(k).is_none_or(|d| d.present.binary_search(&day).is_err())
                })
                .collect();
            if !missing.is_empty() {
                out.push(InstrumentCoveragePartialDay { day, missing_kinds: missing });
            }
        }
        out
    }

    /// `true` when every kind this instrument records covers every spanned day — nothing to explain.
    pub fn is_complete(&self) -> bool {
        self.partial_days().is_empty()
    }
}

/// A day some kinds have and others do not.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstrumentCoveragePartialDay {
    /// UTC-day index (days since the epoch).
    pub day: i64,
    /// Which of this instrument's RECORDED kinds ([`InstrumentCoverage::recorded_kinds`]) have no
    /// data for this day. Never a kind the instrument does not record at all — that is
    /// [`InstrumentCoverageKindDays::absent`], a different fact.
    pub missing_kinds: Vec<StoreKindId>,
}

impl InstrumentCoveragePartialDay {
    /// Start of this day, epoch-ms — for a caller that renders timestamps rather than day indices.
    pub fn start_ms(&self) -> i64 {
        self.day * vike_model::MS_PER_DAY
    }
}

/// Join per-series day sets into per-instrument coverage.
///
/// Takes `(SeriesId, present_days)` pairs rather than a store handle so the join is a pure function
/// — the whole reason this file has no `HistoryStoreDataFusion` in it. `HistoryStoreDataFusion::coverage_report`
/// supplies the pairs from each series' manifest.
///
/// Series whose `kind` is not in [`TICK_KINDS`] are ignored (bars, properties, equity …).
pub fn join_coverage(series: &[(SeriesId, Vec<i64>)]) -> Vec<InstrumentCoverage> {
    let mut by_instrument: BTreeMap<
        InstrumentCoverageKey,
        BTreeMap<StoreKindId, InstrumentCoverageKindDays>,
    > = BTreeMap::new();

    for (id, days) in series {
        if !TICK_KINDS.contains(&id.kind) {
            continue;
        }
        let key = InstrumentCoverageKey {
            venue: id.venue,
            label: id.label().to_string(),
            grouped: id.group.is_some(),
        };
        let mut present: Vec<i64> = days.clone();
        present.sort_unstable();
        present.dedup();
        let gaps = find_gaps(&present, 1);
        by_instrument
            .entry(key)
            .or_default()
            .insert(id.kind, InstrumentCoverageKindDays { present, gaps });
    }

    by_instrument
        .into_iter()
        .map(|(key, mut kinds)| {
            // Every TICK_KINDS entry always exists, so "no book" is a row and not an omission.
            for k in TICK_KINDS {
                kinds.entry(k).or_default();
            }
            InstrumentCoverage { key, kinds }
        })
        .collect()
}

// ── coverage of a REQUESTED WINDOW ───────────────────────────────────────────────────────────────
//
// Everything above answers "what does this store hold". This half answers the question a RUN asks,
// which is a different one: "does it hold what I am about to read". Nothing in the tree could
// answer it, and the reason it looks as though something already could is [`find_gaps`] — whose
// holes are strictly INSIDE the recorded span. A window opening a month before a series' first row
// has no gap by that definition, and that silence is the failure this half exists to end: a
// backtest over a window the tape does not reach loads fewer rows, runs to completion and reports
// fills.

/// WHERE a requested window went unanswered — and the distinction is the whole value of the type.
///
/// [`SeriesShortfall::Leading`]/[`SeriesShortfall::Trailing`] are EXISTENCE facts: the series does not reach
/// back to (or forward to) what was asked for, which for an instrument series is a listing or a
/// delisting. [`SeriesShortfall::Interior`] is a COMPLETENESS fact: the tape reaches both ends and has
/// holes in it, which is a recorder outage or a backfill nobody finished. They call for different
/// actions — move the window versus fetch the missing days — and an operator handed one number for
/// both cannot tell which they are looking at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum SeriesShortfall {
    /// The window opens before the series' first recorded row.
    Leading,
    /// A hole strictly inside the recorded span, clipped to the window.
    Interior,
    /// The window closes after the series' last recorded row.
    Trailing,
    /// The store holds no such series at all, so the whole window is missing. A DIFFERENT answer
    /// from a leading plus a trailing shortfall meeting in the middle: "never recorded" and
    /// "recorded outside your window" are the two states [`InstrumentCoverageKindDays::absent`] already separates,
    /// and the cure for the first is a collector rather than a backfill.
    Everything,
}

impl SeriesShortfall {
    /// The word a plan line or a refusal sentence uses.
    pub fn as_str(self) -> &'static str {
        match self {
            SeriesShortfall::Leading => "leading",
            SeriesShortfall::Interior => "interior",
            SeriesShortfall::Trailing => "trailing",
            SeriesShortfall::Everything => "everything",
        }
    }
}

/// One inclusive epoch-ms span a caller asked for and the store does not hold.
///
/// Inclusive on both ends — the convention [`crate::SeriesCoverage`]'s `first_timestamp`/`last_timestamp` and
/// [`crate::TimestampRange`] both carry, so a reader never has to ask which of the three this one is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct SeriesMissingSpan {
    pub start_ms: i64,
    pub end_ms: i64,
    pub kind: SeriesShortfall,
}

impl SeriesMissingSpan {
    /// Span length in ms, inclusive of both ends.
    ///
    /// Saturating, because an [`SeriesShortfall::Everything`] span over an unbounded window is
    /// `i64::MIN..=i64::MAX` and a plain subtraction there panics in debug and wraps in release.
    /// That is the one arithmetic in this file which can reach the type's limits, and it reaches
    /// them on the most ordinary input there is: a profile naming a lane that was never recorded,
    /// with no `from`/`to`.
    pub fn len_ms(&self) -> i64 {
        self.end_ms.saturating_sub(self.start_ms).saturating_add(1)
    }
}

/// What a requested window asked for and one series does not hold — the leading shortfall, the
/// interior holes clipped to the window, and the trailing shortfall, in time order.
///
/// # The rule that makes this honest: an UNBOUNDED window side can never be short
///
/// `window_start: None` means "whatever the store holds", so there is nothing that side asked for
/// and did not get. Reporting the whole of time as leading shortfall for a profile with no
/// `data.from` would make the answer useless on exactly the profiles that are easiest to write,
/// and it would also be false — nobody asked for 1970. The same holds for `window_end`. That is why
/// both bounds are `Option` here rather than the `i64::MIN`/`MAX` fallbacks a [`crate::TimestampRange`] is
/// usually flattened into at a comparison site: the flattening cannot express the distinction at
/// all.
///
/// # `recorded: None` is not `recorded: Some((0, 0))`
///
/// A store that holds no such series yields one [`SeriesShortfall::Everything`] span; a series that
/// exists holding rows at the epoch yields leading/trailing spans against them. Those two look
/// alike once folded into a millisecond total, and they are different findings — the same lesson
/// `crates/vike-store/src/datafusion_hist.rs`'s `series_dir_of` records, wearing a second shape: an
/// absent manifest folds to an all-zero [`crate::SeriesCoverage`], so a caller that passes
/// `Some(coverage)` unconditionally reports every never-recorded lane as a 1970 tape. Decide
/// presence from the store's INVENTORY and pass `None`.
///
/// # Total, never fallible
///
/// An inverted window (`start > end`) asked for nothing, so nothing is missing: `vec![]`. The
/// refusal for an inverted window belongs to whoever built it — the backtest profile's own
/// `data.from <= data.to` rule already owns that sentence — and a second refusal here would report
/// a window mistake as a data mistake.
///
/// `interior_gaps` is [`crate::HistoryStore::series_gaps`]'s answer verbatim. Order and overlap are
/// not assumed: each is clipped to the window independently, and one falling entirely outside it is
/// dropped.
pub fn window_shortfall(
    window_start: Option<i64>,
    window_end: Option<i64>,
    recorded: Option<(i64, i64)>,
    interior_gaps: &[(i64, i64)],
) -> Vec<SeriesMissingSpan> {
    // An inverted window asked for nothing. Checked before `recorded` is consulted, so a profile
    // with `from > to` gets ONE refusal (its own) rather than that one plus a data finding.
    if let (Some(a), Some(b)) = (window_start, window_end)
        && a > b
    {
        return Vec::new();
    }
    let whole_window = || {
        vec![SeriesMissingSpan {
            start_ms: window_start.unwrap_or(i64::MIN),
            end_ms: window_end.unwrap_or(i64::MAX),
            kind: SeriesShortfall::Everything,
        }]
    };
    let Some((first, last)) = recorded else {
        return whole_window();
    };
    // A series whose own span is inverted cannot be reasoned about — `first > last` is what a
    // partially-written manifest looks like — so it is reported as wholly missing rather than as a
    // shortfall of negative length.
    if first > last {
        return whole_window();
    }
    let mut out = Vec::new();
    if let Some(start) = window_start
        && first > start
    {
        out.push(SeriesMissingSpan {
            start_ms: start,
            // `first - 1`: the span is INCLUSIVE and `first` itself is present. Saturating for the
            // reason [`SeriesMissingSpan::len_ms`] is.
            end_ms: first.saturating_sub(1),
            kind: SeriesShortfall::Leading,
        });
    }
    for (a, b) in interior_gaps {
        let (mut a, mut b) = (*a, *b);
        if let Some(start) = window_start {
            a = a.max(start);
        }
        if let Some(end) = window_end {
            b = b.min(end);
        }
        if a <= b {
            out.push(SeriesMissingSpan { start_ms: a, end_ms: b, kind: SeriesShortfall::Interior });
        }
    }
    if let Some(end) = window_end
        && last < end
    {
        // ⚠ CLAMPED to the window, exactly as the interior arm above is — and unlike the leading
        // arm, which is clamped by construction because it STARTS at `window_start`. The recorded
        // span may begin before the window (a series holding one row at the epoch against a
        // window opening later is the worked case), and `last + 1` alone then reports time
        // OUTSIDE the window as missing — a finding about data nobody asked for, which reads to a
        // caller as a much larger hole than the window actually has.
        let start_ms = match window_start {
            Some(start) => last.saturating_add(1).max(start),
            None => last.saturating_add(1),
        };
        out.push(SeriesMissingSpan { start_ms, end_ms: end, kind: SeriesShortfall::Trailing });
    }
    out
}

/// Total missing milliseconds across `spans`, saturating.
///
/// A SUM rather than a `max` because the question a coverage gate asks is how much of the window is
/// absent, not how big the worst hole is — and a tape with fifty one-hour holes is worse than one
/// with a single two-hour hole, which a `max` would rank the other way round. A gate on the LARGEST
/// hole is a different and equally legitimate rule, reachable as
/// `spans.iter().map(SeriesMissingSpan::len_ms).max()`; this function deliberately does not pick between
/// them, and a caller that wants the other one says so at its own site.
pub fn missing_ms(spans: &[SeriesMissingSpan]) -> i64 {
    spans.iter().fold(0i64, |accumulator, s| accumulator.saturating_add(s.len_ms()))
}

#[path = "coverage_tests.rs"]
#[cfg(test)]
mod coverage_tests;
