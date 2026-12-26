//! Perp market FACTS — the `kind=perp_metrics` series: the venue's own per-interval numbers about a
//! perpetual (its funding rate, the price that rate is valued at, its funding premium and its open
//! interest), in ONE home (`docs/decisions/0328-perp-metrics-is-the-home-of-a-perps-market-facts-and-bar-carries-prices-only.md`).
//!
//! One durable series persists them: `kind=perp_metrics`, its row `vike_marketdata::PerpMetric` (the row a
//! strategy reads as a `perp_metrics:VENUE:SYMBOL` input, so it lives in the market-data vocabulary beside
//! `vike_marketdata::Bar`), keyed `venue=<perp venue>`/`symbol=<the perp's store symbol>` in the store tree, one
//! row per producer per timestamp. This module keeps the READERS' rules over those rows.
//!
//! Identity `(venue, symbol)` is the PARTITION path and is NOT repeated as a column — unlike
//! [`crate::CohortRow`] and [`crate::ChainRow`], which store their asset again because they carry further
//! dimensions that must be stored anyway; [`crate::ExecutionHistoryFundingRow`] drops the coin for the same
//! reason. The store's idempotency is batch-level by `commit_key`, never per-row value dedup (the store
//! contract); `crates/vike-backfill/src/funding_rate.rs`'s `funding_rate_commit_key` is the funding producer's
//! shape.
//!
//! # Why the funding RATE lives here now
//!
//! Funding, premium and open interest exist only for perpetuals. Until decision 0328 the rate rode
//! `vike_marketdata::Bar::funding` in fake bars (`kind=bar`, the reserved `interval=funding` label, OHLC and
//! volume `0.0`, the mark on `close` with `0.0` for "no price"), and this module argued the rate must NOT be
//! here because that was its home. The owner reversed it on 2026-12-15: `Bar` keeps prices only (it has no
//! `funding` field since sdk-15), so the rate's one home is this row, beside the premium the same venue
//! response carries. The old funding bars were converted into these rows and deleted; nothing writes or
//! reads a bar under `crates/vike-marketdata/src/interval.rs`'s `BarInterval::Funding` any more.
//!
//! # One producer per FIELD
//!
//! | field | history | live |
//! |---|---|---|
//! | `funding_rate`, `mark`, `premium` | the funding collector, `crates/vike-backfill/src/funding_rate.rs`'s `backfill_funding_rate` (the venue bridges' `FundingRateSource`s feed it) | the datahub's funding recorder, through the same ingest (every venue but Hyperliquid) |
//! | `open_interest` | the `data.vike.io` panel, `crates/vike-backfill/src/vikedata/panel.rs` | none |
//!
//! Two producers therefore write two ROWS at one timestamp (a funding row and a panel row), and rows
//! written before the rule may repeat a field (the panel wrote `premium` too). A reader takes each field
//! from the row where it is set: [`merged_by_ts`] folds the rows of one timestamp into one, and
//! [`funding_rows`] is the funding settlements of a scan.
//!
//! # `ts`
//!
//! The END of the interval the rate pays for (`vike_marketdata::FundingRatePoint`'s doc), floored onto its
//! hour by the collector; for open interest, the hour of the snapshot.
//!
//! Pure data — no I/O. The DataFusion+Parquet codec lives in `vike-store`'s `datafusion_hist::codec`
//! (it impls that crate's private `SeriesCodec` trait).

use vike_marketdata::PerpMetric;

/// `rows` (ts-ascending, every scan's order) folded to ONE row per `ts`: each field taken from the first
/// row at that `ts` that sets it. The reader's rule for a series two producers write (the module doc).
#[must_use]
pub fn merged_by_ts(rows: &[PerpMetric]) -> Vec<PerpMetric> {
    let mut out: Vec<PerpMetric> = Vec::with_capacity(rows.len());
    for row in rows {
        match out.last_mut() {
            Some(held) if held.ts == row.ts => {
                held.funding_rate = held.funding_rate.or(row.funding_rate);
                held.mark = held.mark.or(row.mark);
                held.premium = held.premium.or(row.premium);
                held.open_interest = held.open_interest.or(row.open_interest);
            }
            _ => out.push(*row),
        }
    }
    out
}

/// The funding SETTLEMENTS among `rows` (ts-ascending): the [`merged_by_ts`] rows that carry a
/// `funding_rate`, one per `ts`. What the backtest's funding charge, the paper catch-up and a funding
/// backfill's hour check read.
#[must_use]
pub fn funding_rows(rows: &[PerpMetric]) -> Vec<PerpMetric> {
    let mut merged = merged_by_ts(rows);
    merged.retain(|r| r.funding_rate.is_some());
    merged
}

#[path = "perp_metrics_log_tests.rs"]
#[cfg(test)]
mod perp_metrics_log_tests;
