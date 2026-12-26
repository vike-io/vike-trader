//! Per-series GAP DETECTION: the manifest's `date=` file index already lists every UTC day a
//! series has a sealed part for, so the set of MISSING days within its `[first,last]` span is
//! derivable read-only, no Parquet scan — the Data Manager's "where's the hole in this series"
//! view (`HistoryStoreDataFusion::series_gaps`).
//!
//! Split in two: [`find_gaps`] is the pure integer-position gap-finder (no manifest/date knowledge
//! at all), which lives in [`vike_data::store::coverage`] so the cross-kind report shares the one
//! implementation; each part's day is already a number ([`super::manifest::FileEntry::date`], a
//! `vike_model::time::UtcDay`), so nothing here parses a date. [`super::HistoryStoreDataFusion::series_gaps`]
//! wires the two together over one series' manifest.

use vike_model::MS_PER_DAY;
// NOTE the pure integer gap-finder `find_gaps` lives in `vike_data::store::coverage` so the
// engine-free cross-kind coverage report can use the SAME rule — a second copy of the rule is
// exactly the duplication the store's dedup discipline forbids. What stays here is what genuinely
// belongs with the store: the per-series wiring.

/// A `(start_day, end_day)` UTC-day gap (as [`find_gaps`] returns) → the inclusive epoch-ms range
/// spanning those whole days, `[00:00:00.000 of start_day, 23:59:59.999 of end_day]` — the same
/// inclusive-bound convention `TimestampRange`/`FileEntry.ts_min..ts_max` use elsewhere in the store, so
/// callers can plot a gap directly on the same ts timeline as coverage.
pub(super) fn day_gap_to_ms_range(gap: (i64, i64)) -> (i64, i64) {
    let (start_day, end_day) = gap;
    (start_day * MS_PER_DAY, (end_day + 1) * MS_PER_DAY - 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn day_gap_to_ms_range_spans_the_whole_missing_days() {
        // day 3 -> epoch-ms 3*MS_PER_DAY = 1970-01-04T00:00:00.000
        assert_eq!(day_gap_to_ms_range((3, 3)), (3 * MS_PER_DAY, 4 * MS_PER_DAY - 1));
        assert_eq!(day_gap_to_ms_range((3, 4)), (3 * MS_PER_DAY, 5 * MS_PER_DAY - 1));
    }
}
