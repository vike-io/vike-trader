//! **One slot's dated ticks, read once a run under `run.attach_dated_ticks`** (`super::dated_ticks`; a run without the
//! key reads none, the owner's ruling of 2026-12-28): the slot's `kind=properties` records over the run's window by ONE
//! scan (`HistoryStore::scan_symbol_properties`) and the record in force when the window starts
//! (`HistoryStore::properties_as_of`), so every UTC day the engine asks after that is answered here, from memory,
//! instead of by one store read a day (~352 a year-long run).
//!
//! The answer is the per-day read's, bit for bit: the record in force at `ts` is the LAST record at or before it
//! (`properties_as_of` is the last row of the scan from the origin to `ts`, the store's own contract), and any record
//! in `[from, ts]` is in the window's scan, in the store's own order, so the last of those is it; with none there, the
//! record in force at `from` is. A `ts` outside the window is not answered here (the caller asks the store).
//!
//! A store that does not serve the scan (`HistoryStoreError::Unsupported`: a datahub older than
//! `vike_datahub_client::proto::FEATURE_SCAN_PROPERTIES`, a CSV or synthetic store) builds no window, and the run asks
//! day by day as before. The rows live in the run's memory only, for the run.

use vike_data::{HistoryStore, HistoryStoreError, TimestampRange};
use vike_model::SeriesOrigin;

/// One slot's ticks over `[from, to]` (epoch ms, inclusive; `to: None` unbounded): the tick of the record in force at
/// `from` and each record's timestamp and tick inside the window, ts-ascending as the store answered them.
#[derive(Debug)]
pub(super) struct DatedTicksWindow {
    from: i64,
    to: Option<i64>,
    /// The tick of the record in force at `from`, `None` with no record.
    first: Option<f64>,
    rows: Vec<(i64, f64)>,
}

impl DatedTicksWindow {
    /// `(venue, symbol)`'s window from `from` to `to`: the scan first, then the record in force at `from`. `Ok(None)`
    /// when the store does not serve the scan (`Unsupported`) or `from` is past `to` (no window), so the caller asks
    /// day by day; any other failure is the caller's to refuse the run on.
    pub(super) fn read(
        store: &dyn HistoryStore,
        venue: SeriesOrigin,
        symbol: &str,
        from: i64,
        to: Option<i64>,
    ) -> Result<Option<Self>, HistoryStoreError> {
        if to.is_some_and(|to| from > to) {
            return Ok(None);
        }
        let range = TimestampRange { start: Some(from), end: to };
        let rows = match store.scan_symbol_properties(venue, symbol, range) {
            Ok(rows) => rows.into_iter().map(|(ts, p)| (ts, p.tick_size)).collect(),
            Err(HistoryStoreError::Unsupported(_)) => return Ok(None),
            Err(e) => return Err(e),
        };
        let first = match store.properties_as_of(venue, symbol, from) {
            Ok(record) => record.map(|p| p.tick_size),
            // The per-day read's own answer to a store that holds no properties: no record.
            Err(HistoryStoreError::Unsupported(_)) => None,
            Err(e) => return Err(e),
        };
        Ok(Some(Self { from, to, first, rows }))
    }

    /// The tick of the record in force at `ts` (`None` with no record), or `None` (ask the store) when `ts` is outside
    /// the window.
    pub(super) fn tick_at(&self, ts: i64) -> Option<Option<f64>> {
        if ts < self.from || self.to.is_some_and(|to| ts > to) {
            return None;
        }
        let at = self.rows.partition_point(|(row_ts, _)| *row_ts <= ts);
        Some(at.checked_sub(1).map_or(self.first, |last| Some(self.rows[last].1)))
    }
}

#[path = "dated_ticks_window_tests.rs"]
#[cfg(test)]
mod dated_ticks_window_tests;
