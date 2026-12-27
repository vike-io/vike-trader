//! `HistoryStoreMemory`: the DataFusion-free in-memory `HistoryStore` double and its catalog fold.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use vike_marketdata::Bar;
use vike_marketdata::interval::BarInterval;
use vike_model::{EquitySample, Feed, SymbolProperties};

use super::{HistoryStore, persisted_bar};
use crate::chain_log::ChainRow;
use crate::cohort_log::CohortRow;
use crate::exec_log::{ExecFillRow, ExecOrderRow};
use crate::forecast_log::ExecForecastRow;
use crate::funding_log::ExecutionHistoryFundingRow;
use crate::sec_log::{FinancialFactRow, InstitutionalHoldingRow};
use crate::store::hist::{HistoryStoreError, TimestampRange};
use crate::store::series::{SeriesCoverage, SeriesId};
use crate::store::store_kind::refuse_an_unknown_lane;
use crate::text_log::TextRow;
use crate::text_score_log::TextScoreRow;
use vike_marketdata::PerpMetric;
use vike_model::{SeriesOrigin, StoreKindId};

/// OHLCV bars observed for one `(venue, symbol, interval)` series, in append order — already
/// through [`persisted_bar`], so what is held is what the real store would give back.
type BarRows = Vec<Bar>;

/// `(timestamp_ms, properties)` rows observed for one `(venue, symbol)` series, in append order.
type PropertiesRows = Vec<(i64, SymbolProperties)>;

/// Equity-curve samples observed for one `(venue, symbol)` series, in append order.
type EquityRows = Vec<EquitySample>;

/// Account fills observed for one `(venue, symbol)` series, in append order.
type ExecutionFillRows = Vec<ExecFillRow>;

/// Order lifecycle snapshots observed for one `(venue, symbol)` series, in append order.
type ExecutionOrderRows = Vec<ExecOrderRow>;

/// Realized funding payments observed for one `(venue, symbol=<coin>)` series, in append order.
type FundingRows = Vec<ExecutionHistoryFundingRow>;

/// Option-chain snapshot rows observed for one `(venue, symbol=<underlying>)` series, in append
/// order.
type ChainRows = Vec<ChainRow>;

/// Cohort marginals observed for one `(venue, symbol=<asset>)` series, in append order — every
/// axis, label, grading and label basis that was written, exactly as the real series holds them.
type CohortRows = Vec<CohortRow>;

/// Perp market-context rows observed for one `(venue, symbol)` series, in append order.
type PerpMetricRows = Vec<PerpMetric>;

/// Texts received for one `(text kind, collector)` series, in append order.
type TextRows = Vec<TextRow>;

/// Text scores for one `(text kind, model name)` series, in append order.
type TextScoreRows = Vec<TextScoreRow>;

/// In-memory capturing [`HistoryStore`]: records `append_bars`/`append_symbol_properties`/
/// `append_equity` rows so a test can load them back. Thread-safe (`Mutex`), so it drops into an
/// `Arc<dyn HistoryStore>` a recorder can hold.
#[derive(Default)]
pub struct HistoryStoreMemory {
    /// `(venue, symbol, interval)` → observed OHLCV bars (`kind=bar`).
    bars: Mutex<HashMap<(String, String, String), BarRows>>,
    /// `(venue, source, symbol, interval)` → bars of one `source=` lane
    /// ([`HistoryStoreMemory::append_bars_sourced`]), never the sourceless series above.
    lanes: Mutex<HashMap<(String, String, String, String), BarRows>>,
    /// `(venue, symbol)` → observed properties rows.
    properties: Mutex<HashMap<(String, String), PropertiesRows>>,
    /// `(venue, symbol)` → observed equity-curve samples (portfolio-observer PR-3 Task 2).
    equity: Mutex<HashMap<(String, String), EquityRows>>,
    /// `(venue, symbol)` → observed account fills (`kind=exec_fill`).
    execution_fills: Mutex<HashMap<(String, String), ExecutionFillRows>>,
    /// `(venue, symbol)` → observed order lifecycle snapshots (`kind=execution_order`).
    execution_orders: Mutex<HashMap<(String, String), ExecutionOrderRows>>,
    /// `(venue, symbol=<coin>)` -> observed realized funding payments (`kind=exec_funding`).
    funding: Mutex<HashMap<(String, String), FundingRows>>,
    /// `(venue, symbol)` -> observed published forecasts (`kind=exec_forecast`, book W35).
    forecasts: Mutex<HashMap<(String, String), Vec<ExecForecastRow>>>,
    /// `(venue, symbol=<underlying>)` → observed option-chain snapshot rows (`kind=chain`).
    chains: Mutex<HashMap<(String, String), ChainRows>>,
    /// `(venue, symbol=<asset>)` → observed cohort marginals (`kind=cohort`).
    cohorts: Mutex<HashMap<(String, String), CohortRows>>,
    /// `(venue, symbol)` → observed perp market-context rows (`kind=perp_metrics`).
    perp_metrics: Mutex<HashMap<(String, String), PerpMetricRows>>,
    /// `(venue=<text kind>, symbol=<collector>)` → received texts (`kind=text`).
    texts: Mutex<HashMap<(Feed, String), TextRows>>,
    /// `(venue=sec, symbol=<CIK>)` → reported values (`kind=financial_fact`).
    financial_facts: Mutex<HashMap<(String, String), Vec<FinancialFactRow>>>,
    /// `(venue=sec, symbol=<filer CIK>)` → Form 13F lines (`kind=institutional_holding`).
    institutional_holdings: Mutex<HashMap<(String, String), Vec<InstitutionalHoldingRow>>>,
    /// `(venue=<text kind>, symbol=<model name>)` → text scores (`kind=text_score`).
    text_scores: Mutex<HashMap<(Feed, String), TextScoreRows>>,
    /// Commit keys already ingested — the batch-level idempotency guard, shared across every series
    /// kind this double supports (mirrors how a real commit_key is a caller-chosen string with no
    /// collision across kinds in practice).
    seen: Mutex<HashSet<String>>,
    /// The kept instrument rows this double serves ([`HistoryStoreMemory::serve_kept_instruments`]);
    /// `None`, the default, serves none, as every store but the datahub's handle.
    kept_instruments: Mutex<Option<Vec<vike_model::Instrument>>>,
}

impl HistoryStoreMemory {
    pub fn new() -> Self {
        Self::default()
    }

    /// Serve `rows` as the venues' kept instrument rows ([`HistoryStore::kept_instruments`]), as the
    /// datahub's handle serves its kept lists.
    pub fn serve_kept_instruments(&self, rows: Vec<vike_model::Instrument>) {
        *self.kept_instruments.lock().unwrap() = Some(rows);
    }

    /// Bars for `(venue, symbol, interval)` into ONE `source=` lane, never the sourceless series: the
    /// twin of `vike_store`'s `HistoryStoreDataFusion::append_bars_sourced` (a lane the store does not declare
    /// is refused, an empty batch never burns the commit key). Only
    /// [`HistoryStore::load_bars_sourced_capped`] reads them back, and [`HistoryStore::list_series`] names
    /// them with their source; [`HistoryStore::inventory`] answers for the sourceless leaves alone, as
    /// the real store's does (decision 0255).
    pub fn append_bars_sourced(
        &self,
        venue: &str,
        source: &str,
        symbol: &str,
        interval: &str,
        bars: &[Bar],
        commit_key: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        refuse_an_unknown_lane(source).map_err(HistoryStoreError::Query)?;
        if bars.is_empty() {
            return Ok(0);
        }
        if let Some(k) = commit_key {
            let mut seen = self.seen.lock().unwrap();
            if !seen.insert(k.to_string()) {
                return Ok(0); // already ingested — batch-level no-op
            }
        }
        self.lanes
            .lock()
            .unwrap()
            .entry((
                venue.to_string(),
                source.to_string(),
                symbol.to_string(),
                interval.to_string(),
            ))
            .or_default()
            .extend(bars.iter().map(persisted_bar));
        Ok(bars.len())
    }

    /// The REAL catalog fold both `HistoryStore::list_series` and `HistoryStore::inventory` answer from:
    /// one `(SeriesId, SeriesCoverage)` row per series this double actually holds, one kind per
    /// storage map, sorted by id (matching `HistoryStoreDataFusion::list_series`'s sorted contract). Bar
    /// rows carry their interval — `kind=bar` sub-partitions by bar step, so the id mirrors what
    /// the real store parses back out of its `interval=` path segment; every tick-shaped kind
    /// carries `None`. An unseeded store folds to an EMPTY catalog — an honest empty, from a
    /// store that looked — where inheriting the trait's refusing default would claim the double
    /// cannot enumerate at all, and inheriting the OLD empty default (as this double used to) had a
    /// SEEDED store answering "no series" while holding rows.
    ///
    /// Coverage is the fold's truth, not `HistoryStoreDataFusion`'s: `first_timestamp`/`last_timestamp`/`rows` are
    /// computed from the held rows, while `bytes`/`parts`/`dates` stay 0 because they are ON-DISK
    /// facts (summed part-file size, part count, `date=` partition count) and an in-memory store
    /// genuinely has none of any of them.
    fn catalog(&self) -> Vec<(SeriesId, SeriesCoverage)> {
        fn cov(ts: impl Iterator<Item = i64>) -> SeriesCoverage {
            let mut out = SeriesCoverage {
                first_timestamp: i64::MAX,
                last_timestamp: i64::MIN,
                ..Default::default()
            };
            for t in ts {
                out.first_timestamp = out.first_timestamp.min(t);
                out.last_timestamp = out.last_timestamp.max(t);
                out.rows += 1;
            }
            // Unreachable through the appends (an empty batch never inserts a map entry), but a
            // zero-row entry must fold to the all-zero coverage, never to sentinel timestamps.
            if out.rows == 0 {
                return SeriesCoverage::default();
            }
            out
        }
        let mut out: Vec<(SeriesId, SeriesCoverage)> = Vec::new();
        // A venue word no origin of the kind spells, or an interval word no `BarInterval` reads, is no
        // series the real store lists: its walk skips that leaf (`parse_series_id`), and so does this fold.
        let mut push_id =
            |kind: StoreKindId, venue: &str, symbol: &str, interval: Option<&str>, c| {
                let Some(origin) = SeriesOrigin::of_kind(kind, venue) else { return };
                let interval = match interval.map(BarInterval::from_word) {
                    Some(None) => return,
                    Some(Some(bar)) => Some(bar),
                    None => None,
                };
                out.push((SeriesId::per_symbol(kind, origin, symbol, interval), c));
            };
        // Bars carry their interval, the one id shape that does.
        for ((v, s, i), rows) in self.bars.lock().unwrap().iter() {
            push_id(StoreKindId::Bar, v, s, Some(i), cov(rows.iter().map(|b| b.timestamp)));
        }
        let mut push = |kind: StoreKindId, venue: &str, symbol: &str, c: SeriesCoverage| {
            push_id(kind, venue, symbol, None, c);
        };
        for ((v, s), rows) in self.properties.lock().unwrap().iter() {
            push(StoreKindId::Properties, v, s, cov(rows.iter().map(|(ts, _)| *ts)));
        }
        for ((v, s), rows) in self.equity.lock().unwrap().iter() {
            push(StoreKindId::Equity, v, s, cov(rows.iter().map(|r| r.timestamp)));
        }
        for ((v, s), rows) in self.execution_fills.lock().unwrap().iter() {
            push(StoreKindId::ExecFill, v, s, cov(rows.iter().map(|r| r.ts)));
        }
        for ((v, s), rows) in self.execution_orders.lock().unwrap().iter() {
            push(StoreKindId::ExecOrder, v, s, cov(rows.iter().map(|r| r.ts)));
        }
        for ((v, s), rows) in self.forecasts.lock().unwrap().iter() {
            push(StoreKindId::ExecForecast, v, s, cov(rows.iter().map(|r| r.ts)));
        }
        for ((v, s), rows) in self.funding.lock().unwrap().iter() {
            push(StoreKindId::ExecFunding, v, s, cov(rows.iter().map(|r| r.ts)));
        }
        for ((v, s), rows) in self.chains.lock().unwrap().iter() {
            push(StoreKindId::Chain, v, s, cov(rows.iter().map(|r| r.ts)));
        }
        for ((v, s), rows) in self.cohorts.lock().unwrap().iter() {
            push(StoreKindId::Cohort, v, s, cov(rows.iter().map(|r| r.ts)));
        }
        for ((v, s), rows) in self.perp_metrics.lock().unwrap().iter() {
            push(StoreKindId::PerpMetrics, v, s, cov(rows.iter().map(|r| r.ts)));
        }
        for ((v, s), rows) in self.texts.lock().unwrap().iter() {
            push(StoreKindId::Text, v.word(), s, cov(rows.iter().map(|r| r.received_ms)));
        }
        for ((v, s), rows) in self.financial_facts.lock().unwrap().iter() {
            push(StoreKindId::FinancialFact, v, s, cov(rows.iter().map(|r| r.filed_ms)));
        }
        for ((v, s), rows) in self.institutional_holdings.lock().unwrap().iter() {
            push(StoreKindId::InstitutionalHolding, v, s, cov(rows.iter().map(|r| r.filed_ms)));
        }
        for ((v, s), rows) in self.text_scores.lock().unwrap().iter() {
            push(StoreKindId::TextScore, v.word(), s, cov(rows.iter().map(|r| r.received_ms)));
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }
}

fn in_range(ts: i64, range: TimestampRange) -> bool {
    range.start.map(|s| ts >= s).unwrap_or(true) && range.end.map(|e| ts <= e).unwrap_or(true)
}

impl HistoryStore for HistoryStoreMemory {
    /// Held bars for the `(venue, symbol, interval)` triple in `range` (inclusive both ends,
    /// `None` = unbounded), ts-ascending, ONE per timestamp: the stable sort keeps equal-ts bars in
    /// append order and the last of them, the newest write, is the one answered — the real store's
    /// rule (`HistoryStore::load_bars`' doc). An unknown triple answers an honest empty, exactly as
    /// the real store's missing series directory reads as an empty manifest.
    ///
    /// `HistoryStore::bar_edges` is NOT overridden: this double is memory-resident, so the trait
    /// default (the edges of THIS read) is exact and there is nothing for an override to bound. It
    /// is also what keeps a second implementation of the contract out of a test double —
    /// `test_support_tests.rs` pins the default through it.
    fn load_bars(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        interval: BarInterval,
        range: TimestampRange,
    ) -> Result<Vec<Bar>, HistoryStoreError> {
        let map = self.bars.lock().unwrap();
        let mut out: Vec<Bar> = map
            .get(&(venue.to_string(), symbol.to_string(), interval.to_string()))
            .map(|rows| rows.iter().filter(|b| in_range(b.timestamp, range)).cloned().collect())
            .unwrap_or_default();
        out.sort_by_key(|b| b.timestamp);
        vike_utility::runs::keep_last_of_each_run(&mut out, |b| b.timestamp);
        Ok(out)
    }
    /// The bars of ONE lane ([`HistoryStoreMemory::append_bars_sourced`]) in `range`, ts-ascending: a lane
    /// it holds nothing of answers an honest empty, a lane the store does not declare is refused. The
    /// budget is not honoured, for the reason `HistoryStore::scan_quotes_capped`'s default gives: this
    /// double is small by construction.
    fn load_bars_sourced_capped(
        &self,
        venue: SeriesOrigin,
        source: &str,
        symbol: &str,
        interval: BarInterval,
        range: TimestampRange,
        budget: Option<usize>,
    ) -> Result<Vec<Bar>, HistoryStoreError> {
        let _ = budget;
        refuse_an_unknown_lane(source).map_err(HistoryStoreError::Query)?;
        let key = (venue.to_string(), source.to_string(), symbol.to_string(), interval.to_string());
        let map = self.lanes.lock().unwrap();
        let mut out: Vec<Bar> = map
            .get(&key)
            .map(|rows| rows.iter().filter(|b| in_range(b.timestamp, range)).cloned().collect())
            .unwrap_or_default();
        out.sort_by_key(|b| b.timestamp);
        vike_utility::runs::keep_last_of_each_run(&mut out, |b| b.timestamp);
        Ok(out)
    }
    /// Real bar storage, keyed on the RAW `(venue, symbol, interval)` strings — parity, not a
    /// shortcut: the real store's `bars_dir` embeds the interval string as a path segment with no
    /// validation (`interval_ms` is consulted only by resample/gaps), so `"1m"` and `"60s"` are
    /// distinct series THERE too. Rows land through [`persisted_bar`], which erases what the bar
    /// schema never persists.
    fn append_bars(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        interval: BarInterval,
        bars: &[Bar],
        commit_key: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        // An EMPTY batch never burns the commit key — `HistoryStoreDataFusion::commit_rows` returns
        // `Ok(0)` on `ts.is_empty()` BEFORE it registers the key, so a later real append under the
        // same key still lands there. Without this guard the double would silently swallow that
        // second append and diverge from the store it stands in for.
        if bars.is_empty() {
            return Ok(0);
        }
        if let Some(k) = commit_key {
            let mut seen = self.seen.lock().unwrap();
            if !seen.insert(k.to_string()) {
                return Ok(0); // already ingested — batch-level no-op
            }
        }
        self.bars
            .lock()
            .unwrap()
            .entry((venue.to_string(), symbol.to_string(), interval.to_string()))
            .or_default()
            .extend(bars.iter().map(persisted_bar));
        Ok(bars.len())
    }
    // Ticks and the book are not held (the module doc's "still-inert remainder"): reads answer empty,
    // appends and both resamples `Ok(0)`.
    crate::hist_store_stubs!(inert: scan_quotes, scan_trades, append_quotes, append_trades,
        append_book_updates, scan_book_updates, resample_quotes_to_bars, resample_trades_to_bars);
    // `append_depth`/`scan_depth` are NOT overridden: this double holds neither book nor depth, so
    // the trait's defaults — which now REFUSE on both halves — are the honest answer for it, and
    // inheriting them means this file does not grow a stub every time the seam gains a kind. ⚠ The
    // read half is the one that changed: it used to inherit an empty `Ok`, which made this double
    // indistinguishable from a real store that holds no depth rows in the range asked for.

    /// The REAL catalog: what this double actually holds, kind by kind (see
    /// [`HistoryStoreMemory::catalog`]). It used to inherit the trait's old empty default, which had a
    /// SEEDED store answering "no series" while holding rows — the same fabrication the default
    /// itself carried, worn by the one impl whose truthful answer costs a fold over its maps.
    fn list_series(&self) -> Result<Vec<SeriesId>, HistoryStoreError> {
        let mut out: Vec<SeriesId> = self.catalog().into_iter().map(|(id, _)| id).collect();
        // The lanes too, with their source, as the real store's listing names a sourced leaf.
        // A word no origin or interval reads is skipped, as the catalog skips one.
        out.extend(self.lanes.lock().unwrap().keys().filter_map(|(v, src, s, i)| {
            let origin = SeriesOrigin::of_kind(StoreKindId::Bar, v)?;
            let bar = BarInterval::from_word(i)?;
            Some(
                SeriesId::per_symbol(StoreKindId::Bar, origin, s.as_str(), Some(bar))
                    .with_source(src.as_str()),
            )
        }));
        out.sort();
        Ok(out)
    }

    /// The coverage twin of [`HistoryStore::list_series`], from the same fold — `first_timestamp`/`last_timestamp`/
    /// `rows` are the held rows' truth; the on-disk members stay 0 (see [`HistoryStoreMemory::catalog`]).
    fn inventory(&self) -> Result<Vec<(SeriesId, SeriesCoverage)>, HistoryStoreError> {
        Ok(self.catalog())
    }

    fn append_symbol_properties(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        rows: &[(i64, SymbolProperties)],
        commit_key: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        // An EMPTY batch never burns the commit key — `HistoryStoreDataFusion::commit_rows` returns
        // `Ok(0)` on `ts.is_empty()` BEFORE it registers the key, so a later real append under the
        // same key still lands there. Without this guard the double would silently swallow that
        // second append and diverge from the store it stands in for.
        if rows.is_empty() {
            return Ok(0);
        }
        if let Some(k) = commit_key {
            let mut seen = self.seen.lock().unwrap();
            if !seen.insert(k.to_string()) {
                return Ok(0); // already ingested — batch-level no-op
            }
        }
        self.properties
            .lock()
            .unwrap()
            .entry((venue.to_string(), symbol.to_string()))
            .or_default()
            .extend_from_slice(rows);
        Ok(rows.len())
    }

    fn scan_symbol_properties(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        range: TimestampRange,
    ) -> Result<Vec<(i64, SymbolProperties)>, HistoryStoreError> {
        let map = self.properties.lock().unwrap();
        let mut out: Vec<(i64, SymbolProperties)> = map
            .get(&(venue.to_string(), symbol.to_string()))
            .map(|rows| rows.iter().copied().filter(|(ts, _)| in_range(*ts, range)).collect())
            .unwrap_or_default();
        out.sort_by_key(|r| r.0);
        Ok(out)
    }

    fn append_equity(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        rows: &[EquitySample],
        commit_key: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        // An EMPTY batch never burns the commit key — `HistoryStoreDataFusion::commit_rows` returns
        // `Ok(0)` on `ts.is_empty()` BEFORE it registers the key, so a later real append under the
        // same key still lands there. Without this guard the double would silently swallow that
        // second append and diverge from the store it stands in for.
        if rows.is_empty() {
            return Ok(0);
        }
        if let Some(k) = commit_key {
            let mut seen = self.seen.lock().unwrap();
            if !seen.insert(k.to_string()) {
                return Ok(0); // already ingested — batch-level no-op
            }
        }
        self.equity
            .lock()
            .unwrap()
            .entry((venue.to_string(), symbol.to_string()))
            .or_default()
            .extend_from_slice(rows);
        Ok(rows.len())
    }

    fn scan_equity(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        range: TimestampRange,
    ) -> Result<Vec<EquitySample>, HistoryStoreError> {
        let map = self.equity.lock().unwrap();
        let mut out: Vec<EquitySample> = map
            .get(&(venue.to_string(), symbol.to_string()))
            .map(|rows| rows.iter().filter(|r| in_range(r.timestamp, range)).cloned().collect())
            .unwrap_or_default();
        out.sort_by_key(|r| r.timestamp);
        Ok(out)
    }

    fn append_exec_fills(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        rows: &[ExecFillRow],
        commit_key: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        // An EMPTY batch never burns the commit key — `HistoryStoreDataFusion::commit_rows` returns
        // `Ok(0)` on `ts.is_empty()` BEFORE it registers the key, so a later real append under the
        // same key still lands there. Without this guard the double would silently swallow that
        // second append and diverge from the store it stands in for.
        if rows.is_empty() {
            return Ok(0);
        }
        if let Some(k) = commit_key {
            let mut seen = self.seen.lock().unwrap();
            if !seen.insert(k.to_string()) {
                return Ok(0); // already ingested — batch-level no-op
            }
        }
        self.execution_fills
            .lock()
            .unwrap()
            .entry((venue.to_string(), symbol.to_string()))
            .or_default()
            .extend_from_slice(rows);
        Ok(rows.len())
    }

    fn scan_exec_fills(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
    ) -> Result<Vec<ExecFillRow>, HistoryStoreError> {
        let map = self.execution_fills.lock().unwrap();
        let mut out: Vec<ExecFillRow> =
            map.get(&(venue.to_string(), symbol.to_string())).cloned().unwrap_or_default();
        out.sort_by_key(|r| r.ts);
        Ok(out)
    }

    fn append_exec_orders(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        rows: &[ExecOrderRow],
        commit_key: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        // An EMPTY batch never burns the commit key — `HistoryStoreDataFusion::commit_rows` returns
        // `Ok(0)` on `ts.is_empty()` BEFORE it registers the key, so a later real append under the
        // same key still lands there. Without this guard the double would silently swallow that
        // second append and diverge from the store it stands in for.
        if rows.is_empty() {
            return Ok(0);
        }
        if let Some(k) = commit_key {
            let mut seen = self.seen.lock().unwrap();
            if !seen.insert(k.to_string()) {
                return Ok(0); // already ingested — batch-level no-op
            }
        }
        self.execution_orders
            .lock()
            .unwrap()
            .entry((venue.to_string(), symbol.to_string()))
            .or_default()
            .extend_from_slice(rows);
        Ok(rows.len())
    }

    fn scan_exec_orders(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
    ) -> Result<Vec<ExecOrderRow>, HistoryStoreError> {
        let map = self.execution_orders.lock().unwrap();
        let mut out: Vec<ExecOrderRow> =
            map.get(&(venue.to_string(), symbol.to_string())).cloned().unwrap_or_default();
        out.sort_by_key(|r| r.ts);
        Ok(out)
    }

    fn append_funding(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        rows: &[ExecutionHistoryFundingRow],
        commit_key: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        // An EMPTY batch never burns the commit key — `HistoryStoreDataFusion::commit_rows` returns
        // `Ok(0)` on `ts.is_empty()` BEFORE it registers the key, so a later real append under the
        // same key still lands there. Without this guard the double would silently swallow that
        // second append and diverge from the store it stands in for.
        if rows.is_empty() {
            return Ok(0);
        }
        if let Some(k) = commit_key {
            let mut seen = self.seen.lock().unwrap();
            if !seen.insert(k.to_string()) {
                return Ok(0); // already ingested — batch-level no-op
            }
        }
        self.funding
            .lock()
            .unwrap()
            .entry((venue.to_string(), symbol.to_string()))
            .or_default()
            .extend_from_slice(rows);
        Ok(rows.len())
    }

    fn scan_funding(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        range: TimestampRange,
    ) -> Result<Vec<ExecutionHistoryFundingRow>, HistoryStoreError> {
        let map = self.funding.lock().unwrap();
        let mut out: Vec<ExecutionHistoryFundingRow> = map
            .get(&(venue.to_string(), symbol.to_string()))
            .map(|rows| rows.iter().filter(|r| in_range(r.ts, range)).cloned().collect())
            .unwrap_or_default();
        out.sort_by_key(|r| r.ts);
        Ok(out)
    }

    /// The `append_funding` contract: an empty batch burns no key, a seen key is a batch-level no-op.
    fn append_forecasts(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        rows: &[ExecForecastRow],
        commit_key: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        if rows.is_empty() {
            return Ok(0);
        }
        if let Some(k) = commit_key
            && !self.seen.lock().unwrap().insert(k.to_string())
        {
            return Ok(0);
        }
        self.forecasts
            .lock()
            .unwrap()
            .entry((venue.to_string(), symbol.to_string()))
            .or_default()
            .extend_from_slice(rows);
        Ok(rows.len())
    }

    fn scan_forecasts(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        range: TimestampRange,
    ) -> Result<Vec<ExecForecastRow>, HistoryStoreError> {
        let map = self.forecasts.lock().unwrap();
        let mut out: Vec<ExecForecastRow> = map
            .get(&(venue.to_string(), symbol.to_string()))
            .map(|rows| rows.iter().filter(|r| in_range(r.ts, range)).cloned().collect())
            .unwrap_or_default();
        out.sort_by_key(|r| r.ts);
        Ok(out)
    }

    fn append_chain_snapshot(
        &self,
        venue: SeriesOrigin,
        underlying: &str,
        rows: &[ChainRow],
        commit_key: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        // An EMPTY batch never burns the commit key — `HistoryStoreDataFusion::commit_rows` returns
        // `Ok(0)` on `ts.is_empty()` BEFORE it registers the key, so a later real append under the
        // same key still lands there. Without this guard the double would silently swallow that
        // second append and diverge from the store it stands in for.
        if rows.is_empty() {
            return Ok(0);
        }
        if let Some(k) = commit_key {
            let mut seen = self.seen.lock().unwrap();
            if !seen.insert(k.to_string()) {
                return Ok(0); // already ingested — batch-level no-op
            }
        }
        self.chains
            .lock()
            .unwrap()
            .entry((venue.to_string(), underlying.to_string()))
            .or_default()
            .extend_from_slice(rows);
        Ok(rows.len())
    }

    fn scan_chain(
        &self,
        venue: SeriesOrigin,
        underlying: &str,
        range: TimestampRange,
    ) -> Result<Vec<ChainRow>, HistoryStoreError> {
        let map = self.chains.lock().unwrap();
        let mut out: Vec<ChainRow> = map
            .get(&(venue.to_string(), underlying.to_string()))
            .map(|rows| rows.iter().filter(|r| in_range(r.ts, range)).cloned().collect())
            .unwrap_or_default();
        out.sort_by_key(|r| r.ts); // stable: within-snapshot append order preserved
        Ok(out)
    }

    fn append_cohort(
        &self,
        venue: SeriesOrigin,
        asset: &str,
        rows: &[CohortRow],
        commit_key: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        // Empty-batch guard, for the reason `append_chain_snapshot` states above: an empty append
        // must not burn the key, or a later real append under it silently vanishes here while the
        // real store accepts it.
        if rows.is_empty() {
            return Ok(0);
        }
        if let Some(k) = commit_key {
            let mut seen = self.seen.lock().unwrap();
            if !seen.insert(k.to_string()) {
                return Ok(0); // already ingested — batch-level no-op
            }
        }
        self.cohorts
            .lock()
            .unwrap()
            .entry((venue.to_string(), asset.to_string()))
            .or_default()
            .extend_from_slice(rows);
        Ok(rows.len())
    }

    fn scan_cohort(
        &self,
        venue: SeriesOrigin,
        asset: &str,
        range: TimestampRange,
    ) -> Result<Vec<CohortRow>, HistoryStoreError> {
        let map = self.cohorts.lock().unwrap();
        let mut out: Vec<CohortRow> = map
            .get(&(venue.to_string(), asset.to_string()))
            .map(|rows| rows.iter().filter(|r| in_range(r.ts, range)).cloned().collect())
            .unwrap_or_default();
        // Stable, so the labels of one hour come back in write order — the same guarantee
        // `HistoryStoreDataFusion::scan_cohort` gives, and the reason a test can assert on order at all.
        out.sort_by_key(|r| r.ts);
        Ok(out)
    }

    fn append_perp_metrics(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        rows: &[PerpMetric],
        commit_key: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        // Empty-batch guard, for the reason `append_chain_snapshot` states above: an empty append
        // must not burn the key, or a later real append under it silently vanishes here while the
        // real store accepts it.
        if rows.is_empty() {
            return Ok(0);
        }
        if let Some(k) = commit_key {
            let mut seen = self.seen.lock().unwrap();
            if !seen.insert(k.to_string()) {
                return Ok(0); // already ingested — batch-level no-op
            }
        }
        self.perp_metrics
            .lock()
            .unwrap()
            .entry((venue.to_string(), symbol.to_string()))
            .or_default()
            .extend_from_slice(rows);
        Ok(rows.len())
    }

    fn scan_perp_metrics(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        range: TimestampRange,
    ) -> Result<Vec<PerpMetric>, HistoryStoreError> {
        let map = self.perp_metrics.lock().unwrap();
        let mut out: Vec<PerpMetric> = map
            .get(&(venue.to_string(), symbol.to_string()))
            .map(|rows| rows.iter().filter(|r| in_range(r.ts, range)).copied().collect())
            .unwrap_or_default();
        out.sort_by_key(|r| r.ts);
        Ok(out)
    }

    fn append_texts(
        &self,
        feed: Feed,
        collector: &str,
        rows: &[TextRow],
        commit_key: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        // Empty-batch guard, for the reason `append_chain_snapshot` states above.
        if rows.is_empty() {
            return Ok(0);
        }
        if let Some(k) = commit_key {
            let mut seen = self.seen.lock().unwrap();
            if !seen.insert(k.to_string()) {
                return Ok(0); // already ingested — batch-level no-op
            }
        }
        self.texts
            .lock()
            .unwrap()
            .entry((feed, collector.to_string()))
            .or_default()
            .extend_from_slice(rows);
        Ok(rows.len())
    }

    fn scan_texts(
        &self,
        feed: Feed,
        collector: &str,
        range: TimestampRange,
    ) -> Result<Vec<TextRow>, HistoryStoreError> {
        let map = self.texts.lock().unwrap();
        let mut out: Vec<TextRow> = map
            .get(&(feed, collector.to_string()))
            .map(|rows| rows.iter().filter(|r| in_range(r.received_ms, range)).cloned().collect())
            .unwrap_or_default();
        out.sort_by_key(|r| r.received_ms); // stable: one append's rows keep their order
        Ok(out)
    }

    fn append_text_scores(
        &self,
        feed: Feed,
        model_name: &str,
        rows: &[TextScoreRow],
        commit_key: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        // Empty-batch guard, for the reason `append_chain_snapshot` states above.
        if rows.is_empty() {
            return Ok(0);
        }
        if let Some(k) = commit_key {
            let mut seen = self.seen.lock().unwrap();
            if !seen.insert(k.to_string()) {
                return Ok(0); // already ingested — batch-level no-op
            }
        }
        self.text_scores
            .lock()
            .unwrap()
            .entry((feed, model_name.to_string()))
            .or_default()
            .extend_from_slice(rows);
        Ok(rows.len())
    }

    fn scan_text_scores(
        &self,
        feed: Feed,
        model_name: &str,
        range: TimestampRange,
    ) -> Result<Vec<TextScoreRow>, HistoryStoreError> {
        let map = self.text_scores.lock().unwrap();
        let mut out: Vec<TextScoreRow> = map
            .get(&(feed, model_name.to_string()))
            .map(|rows| rows.iter().filter(|r| in_range(r.received_ms, range)).cloned().collect())
            .unwrap_or_default();
        out.sort_by_key(|r| r.received_ms); // stable: one append's rows keep their order
        Ok(out)
    }

    fn append_financial_facts(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        rows: &[FinancialFactRow],
        commit_key: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        Ok(append_once(&self.seen, &self.financial_facts, venue.word(), symbol, rows, commit_key))
    }

    fn scan_financial_facts(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        range: TimestampRange,
    ) -> Result<Vec<FinancialFactRow>, HistoryStoreError> {
        Ok(scan_held(&self.financial_facts, venue.word(), symbol, range, |r| r.filed_ms))
    }

    fn append_institutional_holdings(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        rows: &[InstitutionalHoldingRow],
        commit_key: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        Ok(append_once(
            &self.seen,
            &self.institutional_holdings,
            venue.word(),
            symbol,
            rows,
            commit_key,
        ))
    }

    fn scan_institutional_holdings(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        range: TimestampRange,
    ) -> Result<Vec<InstitutionalHoldingRow>, HistoryStoreError> {
        Ok(scan_held(&self.institutional_holdings, venue.word(), symbol, range, |r| r.filed_ms))
    }

    fn kept_instruments(&self) -> Result<Option<Vec<vike_model::Instrument>>, HistoryStoreError> {
        Ok(self.kept_instruments.lock().unwrap().clone())
    }
}

/// Hold `rows` under `(venue, symbol)` unless `commit_key` was already ingested or the batch is empty
/// (the `append_texts` guards above); the rows written.
fn append_once<R: Clone>(
    seen: &Mutex<HashSet<String>>,
    map: &Mutex<HashMap<(String, String), Vec<R>>>,
    venue: &str,
    symbol: &str,
    rows: &[R],
    commit_key: Option<&str>,
) -> usize {
    if rows.is_empty() || commit_key.is_some_and(|k| !seen.lock().unwrap().insert(k.to_string())) {
        return 0;
    }
    map.lock()
        .unwrap()
        .entry((venue.to_string(), symbol.to_string()))
        .or_default()
        .extend_from_slice(rows);
    rows.len()
}

/// The rows held under `(venue, symbol)` whose `ts` is in `range`, ascending and stable.
fn scan_held<R: Clone>(
    map: &Mutex<HashMap<(String, String), Vec<R>>>,
    venue: &str,
    symbol: &str,
    range: TimestampRange,
    ts: impl Fn(&R) -> i64,
) -> Vec<R> {
    let map = map.lock().unwrap();
    let mut out: Vec<R> = map
        .get(&(venue.to_string(), symbol.to_string()))
        .map(|rows| rows.iter().filter(|r| in_range(ts(r), range)).cloned().collect())
        .unwrap_or_default();
    out.sort_by_key(|r| ts(r));
    out
}
