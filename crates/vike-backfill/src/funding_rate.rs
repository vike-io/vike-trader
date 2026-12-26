//! Market perpetual-futures **funding-RATE** history backfill — a pluggable multi-venue collector
//! that fetches each venue's public funding-rate schedule and ingests it as `kind=perp_metrics` rows
//! ([`vike_marketdata::PerpMetric`]: `funding_rate`, `mark` when the venue publishes a positive one,
//! `premium` when it publishes one) into the `vike-data` `HistoryStore`. This is the data enabler for a
//! funding-CAPTURE backtest: the run charges each stored settlement on the position held at it.
//!
//! ⚠ **The rate's home moved here from `Bar` on 2026-12-15** (decision 0328): until then this collector
//! wrote the rate as fake `kind=bar` rows under the reserved `interval=funding` label (the rate on
//! `Bar::funding`, the mark on `close`) and the premium as a second, `perp_metrics` series. One row now
//! carries all three, because they arrive in ONE venue response at one timestamp (Hyperliquid's
//! `fundingHistory` row is `{coin, fundingRate, premium, time}`); `vike_data::perp_metrics_log` names
//! the one producer of each field. The old bars are converted once and kept
//! (`vike_data::store::funding_convert`); nothing writes them again.
//!
//! DISTINCT from the ACCOUNT realized-funding series (`kind=exec_funding`/`ExecutionHistoryFundingRow`, a wallet's
//! `userFunding` PAYMENTS — presently produced by nothing in this crate; docs/decisions/0094): THIS
//! is the venue-wide MARKET rate for a symbol — keyless,
//! position-independent, the SIGNAL a funding-capture strategy trades on, available for every perp
//! whether or not you hold it.
//!
//! The extensibility point is the [`FundingRateSource`] trait, implemented by the venue BRIDGE
//! crates rather than here (`docs/decisions/0094-backfill-names-no-venue.md`) — adding a venue is
//! one bridge-side impl: a PURE, fixture-tested parser over the venue's JSON, no network, never
//! panics, plus a paged `fetch`. Six venues ship, all keyless public reads (aster's is binance's wire
//! and parser on aster's public futures host, `crates/bridges/aster/src/history.rs`'s `FundingRateSourceAster`):
//! `crates/bridges/binance/src/history.rs`'s `FundingRateSourceBinance` (USDⓈ-M and COIN-M perps; 8h, or the
//! symbol's own), `crates/bridges/hyperliquid/src/history/funding.rs`'s `FundingRateSourceHyperliquid` (perps; 1h;
//! MAINNET `/info`), `crates/bridges/bybit/src/history.rs`'s `FundingRateSourceBybit` (linear and inverse perps; 8h,
//! 4h or 1h by symbol), `crates/bridges/okx/src/history.rs`'s `FundingRateSourceOkx` (swaps; the venue keeps about
//! three months) and `crates/bridges/deribit/src/history.rs`'s `FundingRateSourceDeribit` (perpetuals; accrued
//! continuously, published per hour). A bridge FETCHES points and writes nothing; this file is the one writer.
//!
//! Every venue caps its rows per response, so each bridge's `fetch` PAGES: binance, aster and
//! hyperliquid forward from `startTime` through the shared `vike_data::source::page_walk_forward`, and bybit,
//! okx and deribit, whose endpoints are END-ANCHORED (a window wider than one page answers its newest
//! page), backward through `vike_data::source::page_walk_backward` — one function per paging shape,
//! only the request differs. Idempotent per `(venue, symbol, [start,end])` window via
//! [`funding_rate_commit_key`].
//!
//! ⚠ **This crate no longer decides WHICH source serves a venue.** The roster is the gatewayhub's
//! `FUNDING_SOURCES` (`crates/vike-gatewayhub/src/rest/kline_sources.rs`), whose order the datahub's
//! `Backfill` verb folds into its funding lane — a request whose interval is the reserved `funding`
//! label, e.g. `vike-trader data history fetch hyperliquid:BTC:funding` (the REQUEST keeps the word; the
//! rows land in `kind=perp_metrics`). It replaced this module's `source_by_name`/`SOURCES` pair and the
//! `funding_rate_backfill` program that read them (docs/decisions/0094); [`backfill_funding_rate`] is
//! handed its source and names no bridge.

use vike_data::source::FundingRateSource;
use vike_data::{HistoryStore, series_origin};
use vike_marketdata::FundingRatePoint;
use vike_marketdata::PerpMetric;
use vike_model::StoreKindId;
use vike_store::HistoryStoreDataFusion;

use crate::error::CollectError;

const HOUR_MS: i64 = 3_600_000;

// --- map + ingest -------------------------------------------------------------------------------

/// Floor a venue funding timestamp onto its nominal hour.
///
/// ⚠ **This is what makes the stored series MATCHABLE, and it was measured missing.** Hyperliquid's
/// `fundingHistory` stamps carry millisecond jitter off the settlement grid (`1775538000006`,
/// `…030` — observed live), while `kind=bar` price rows sit exactly on the hour. A raw jittered stamp
/// breaks an exact-`ts` join silently: every consumer's premium/funding column is quietly all-NaN —
/// which is precisely how the ported cohort study ran with `funding_z_24h` and `premium_z_24h` dead
/// while its store looked fully served. Binance's 8h stamps are exact, so this is a no-op there.
fn floor_to_hour(ts_ms: i64) -> i64 {
    ts_ms - ts_ms.rem_euclid(HOUR_MS)
}

/// Map one funding-rate point → the `vike_marketdata::PerpMetric` the collector stores: the rate, the
/// venue's published price when positive ([`FundingRatePoint::mark`]) and its premium when it publishes
/// one, at the stamp floored onto its hour ([`floor_to_hour`] says why that is the contract). Open interest
/// is the panel's field and stays `None`.
///
/// An absent premium stays `None` rather than a zero: zero is a REAL premium (a perp trading exactly
/// at its oracle), so a filled-in zero would be indistinguishable from an observation and would drag
/// any z-score computed over the series toward it.
pub fn point_to_perp_metric(p: &FundingRatePoint) -> PerpMetric {
    PerpMetric {
        ts: floor_to_hour(p.timestamp_ms),
        funding_rate: Some(p.rate),
        mark: p.mark.filter(|m| *m > 0.0),
        premium: p.premium,
        open_interest: None,
    }
}

/// The idempotency guard for a `(venue, symbol, [start_ms, end_ms])` funding-rate backfill window: a
/// re-run with the same window is a no-op in the store (batch-level dedup — never per-row value
/// dedup, per the store contract). Spent in the `kind=perp_metrics` series; the funding BARS of before
/// decision 0328 carry the same text in their own series, which commit keys never cross.
pub fn funding_rate_commit_key(venue: &str, symbol: &str, start_ms: i64, end_ms: i64) -> String {
    format!("funding_rate:{venue}:{symbol}:{start_ms}-{end_ms}")
}

/// Fetch `source`'s market funding-rate history for `symbol` over `[start_ms, end_ms]` ONCE and append
/// each point as a [`PerpMetric`] ([`point_to_perp_metric`]) under `(venue = source.venue(), symbol)`
/// (`kind=perp_metrics`), idempotent per window via [`funding_rate_commit_key`], and ONE RATE PER
/// SETTLEMENT HOUR across windows: an hour the series already holds a `funding_rate` for (an overlapping
/// window, a settlement the datahub recorded live, a converted old bar) is not appended again. A row of
/// another producer at that hour (the panel's open interest, a premium-only row of before) holds no rate
/// and does not count.
///
/// Returns the rows written — `0` where the window was already ingested, every hour was held, OR the
/// fetch returned nothing (an empty fetch is NOT committed, so a later re-run still retries it).
///
/// `symbol` is the STORE key the rows land under, and it is handed to `source` verbatim — any
/// mapping onto the venue's wire spelling is the source's job, never this function's. Hyperliquid
/// sends it unchanged (`BTC`). Binance does not: the store spells a Binance perpetual with the
/// perpetual marker (`BTCUSDT.P` — the key its kline lane files perp bars under, a bare `BTCUSDT`
/// being SPOT), so `vike_binance::history::FundingRateSourceBinance` strips the suffix for the request and
/// REFUSES a bare spot symbol before asking anything, because spot has no funding. The datahub's
/// `Backfill` verb carries ONE symbol, so a store key its source cannot map onto the venue's spelling
/// is not expressible through this collector.
pub fn backfill_funding_rate(
    hist: &HistoryStoreDataFusion,
    source: &dyn FundingRateSource,
    symbol: &str,
    start_ms: i64,
    end_ms: i64,
) -> Result<usize, CollectError> {
    // The source's word, typed once before anything is fetched: a word no origin spells is refused.
    let venue = series_origin(StoreKindId::PerpMetrics, source.venue())?;
    let mut rows: Vec<PerpMetric> =
        source.fetch(symbol, start_ms, end_ms)?.iter().map(point_to_perp_metric).collect();
    // Two jittered stamps inside one nominal hour would floor onto one row. Every wired venue
    // serves one point per interval, so this is a guard rather than an expectation — but the
    // upstream dedup keys on the RAW stamp and cannot see a post-floor collision.
    rows.dedup_by_key(|r| r.ts);
    let (Some(first), Some(last)) = (rows.first(), rows.last()) else {
        // Never poison the commit key on an empty/failed fetch — let a re-run retry.
        return Ok(0);
    };
    // ONE RATE PER SETTLEMENT HOUR: an hour the series already holds a rate for is not written again.
    // The store dedups by commit key and never by row, so without this the two would double up.
    let span =
        vike_data::TimestampRange { start: Some(first.ts), end: Some(last.ts + HOUR_MS - 1) };
    let held: std::collections::HashSet<i64> =
        vike_data::perp_metrics_log::funding_rows(&hist.scan_perp_metrics(venue, symbol, span)?)
            .iter()
            .map(|r| floor_to_hour(r.ts))
            .collect();
    rows.retain(|r| !held.contains(&r.ts));
    if rows.is_empty() {
        return Ok(0);
    }
    let key = funding_rate_commit_key(venue.word(), symbol, start_ms, end_ms);
    Ok(hist.append_perp_metrics(venue, symbol, &rows, Some(&key))?)
}

#[path = "funding_rate_tests.rs"]
#[cfg(test)]
mod funding_rate_tests;
