//! Databento historical HTTP API backfill — intraday bars/trades/quotes/L2-book from
//! `hist.databento.com/v0/timeseries.get_range` (raw CSV encoding) into the `vike-store` hist store.
//! A sibling of `pmxt`/`eod`; a DATA source (not an execution venue), so it lives here, not under
//! `crates/bridges/`. Design: `docs/superpowers/specs/2026-07-15-databento-tardis-adapters-design.md`.

pub mod client;
pub mod dataset;
pub mod ingest;
pub mod parse;

pub use client::{GetRange, build_url, fetch_to_file};
pub use ingest::{DbnKind, backfill, backfill_days, databento_kind, ingest_file, ingest_str};
