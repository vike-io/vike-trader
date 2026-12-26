//! vike-backfill — the venue-free ingest glue for historical market data, plus the vendor
//! collectors that have no bridge crate to live in (hist-store migration, slice 6).
//!
//! THE CONTRACT: venue history *fetchers* live in the per-venue bridge crates, and the ONE dispatch
//! registries that name them, `KLINE_SOURCES` and `FUNDING_SOURCES`, live in
//! `crates/vike-gatewayhub/src/rest/kline_sources.rs`, the process that dispatches a venue string to a collector
//! (docs/decisions/0094 put them in the datahub; decision 0164 moved the venue call to the gatewayhub). This crate names no bridge crate at all, not even optionally, and depends
//! on vike-data, vike-store (the DataFusion backend) and vike-model. What it adds:
//!
//! - the *ingest* half the bridges share: commit-window bookkeeping and the forming-bar refusal
//!   (`klines::ingest_klines`, `kline_source::backfill_kline_source`);
//! - Dukascopy's own store-side ingest and quote→bar resample ([`venues::dukascopy`]): the one venue
//!   here with real store code of its own, because its fetch is a tick feed, not a one-symbol
//!   kline seam;
//! - the market funding-rate ingest (`funding_rate::backfill_funding_rate`), dispatched the same
//!   way by the gatewayhub's `FUNDING_SOURCES`;
//! - the VENDOR collectors, which fetch *and* ingest in one place because no bridge exists for a
//!   vendor: EOD (Yahoo), pmxt, Databento, Tardis, Coinbase's USDT→USD daily rate, NSE (India)'s daily archive
//!   (its parser so far, `nse`), and data.vike.io's cohort-metrics and Polymarket archive/events lanes.
//!
//! One crate depends back on this one, through an optional feature: vike-datahub (`backfill-serve`,
//! backfill-on-demand). Every collector shares the one [`CollectError`].

#![warn(unreachable_pub)]

// Shared Arrow/Parquet-decode helpers (typed column accessors + row-group reader skeleton) — see
// `arrowutil.rs`; the Arrow twin of `csvutil`, consumed by the pmxt + archive ingest paths.
mod arrowutil;
// The archive import's per-day store half, for every venue: the one-owner table, the day-owner lock and
// the day-by-day flow, over a venue's `ArchiveLane`. See `archive_import.rs`.
pub mod archive_import;
// A venue's coarser bars built from its stored finer bars (Dukascopy's `1m`, OANDA's `5s`): the store tool's
// `bars-from-finer`, the import lane's and the keep-fresh run's build. See `bars_from_finer.rs`.
pub mod bars_from_finer;
// Shared backfill-CLI harness (store_root/arg/--symbols) — see `cli.rs`; consumed by the bins.
pub mod cli;
// Every refusal the bins and `cli` print to a person, each with its id — see `refusals.rs`.
pub mod refusals;
// Which SOURCE can serve which gap, per venue and per kind — the backfill planner's vocabulary.
// See `capabilities.rs`.
//
// ⚠ No module under this crate reaches ClickHouse: data is fetched by API or from the venue
// directly. `crates/vike-store/src/backtest_store.rs`'s module doc records what that cost.
pub mod capabilities;
// Coinbase Exchange's public daily candles of USDT-USD, the USDT→USD rate, a data PROVIDER into the rate's
// existing user lane (`user-coinbase`). See `coinbase.rs`.
pub mod coinbase;
// Header-name-driven CSV helpers: Databento's, Tardis' and NSE's parsers read through them.
mod csvutil;
#[cfg(feature = "databento")]
pub mod databento;
pub mod eod;
mod error;
// Gap-targeted fill PLANNING: turn a coverage report into "which days, which kinds, from a source
// that can actually serve them", so duplicates are not CREATED. See `gapfill.rs`.
pub mod gapfill;
// data.vike.io LIVE events API ingest (Polymarket L2 book/trade/status rows, JSON, paged, one
// token at a time) — the low-latency counterpart to `vike_archive`'s bulk Parquet path. Behind the
// `vike-archive` feature; see `events_api.rs`'s module doc.
#[cfg(feature = "vike-archive")]
pub mod events_api;
pub mod execution_import;
// Market perpetual-futures funding-RATE history INGEST (`kind=perp_metrics` rows: the rate, the
// venue's published price and its premium, decision 0328): the data enabler for a funding-capture
// backtest. It names no venue — the fetch is a `vike_data::source::FundingRateSource` from a bridge
// crate. See `funding_rate.rs`.
pub mod funding_rate;
// Shared blocking HTTP GET helpers (string/bytes/stream-to-file) — see `http.rs`. `pub` so helpers
// unused in a given feature set (e.g. `get_to_bytes` without `tardis`) are public API rather than
// dead code under -D warnings.
pub mod http;
// A user's CSV of bars as an archive lane: the `csv-bars` import's store half, into the lane
// `user-<label>` and never the venue's series (decision 0268). See `user_bars.rs`.
pub mod user_bars;
// A text model's scores as an archive lane: the `text-scores` import's store half, the files
// `vike-nlp score` writes (the book's W8b). See `text_scores.rs`.
pub mod text_scores;
// One historical collector local to this crate (dukascopy).
pub mod venues;
// The store-writing kline ingest (`backfill_kline_source`, over `vike_data::source::KlineSource`
// impls); the registry that dispatches them is the datahub's.
pub mod kline_source;
mod klines;
// An options venue's public trade log (`kind=option_trade`) a settled UTC day at a time, with the hourly
// chain rows derived from it (`kind=chain`), over a `vike_data::source::OptionTradeSource`. See `option_trades.rs`.
pub mod option_trades;
// A prediction-market venue's archived RULES texts (`kind=text`), a settled UTC day of market ends at a
// time; the fetch is a `vike_data::source::MarketRulesSource`. See `market_rules.rs`.
pub mod market_rules;
// NSE (India)'s daily cash-market archive, a data PROVIDER (`nse`), never a venue: its refusals and the pure
// parser of its two file shapes. See `nse.rs`.
pub mod nse;
pub mod pmxt;
// A premium vendor's market words: the refusals of its closed tables and the guard that keeps one market's leaf to
// one word's rows (`market=`, beside the vendor's `venue=`). See `provider_market.rs`.
pub mod provider_market;
// SEC EDGAR: the decoders and the store half of the three SEC archive formats the datahub imports
// (filing texts, XBRL values, Form 13F lines). See `sec_edgar.rs`.
pub mod sec_edgar;
#[cfg(feature = "tardis")]
pub mod tardis;
// The test doubles the unit tests and the integration binaries share (`FiresAfter`); test-support only.
#[cfg(any(test, feature = "test-support"))]
pub mod testing;
// data.vike.io's Hyperliquid lanes (cohorts, bars, settled funding). Its own directory behind its own `vikedata`
// feature; `vikedata/mod.rs` carries the argument for the shape. Distinct from `vike_archive`, which is the same
// VENDOR's Polymarket L2 lane.
#[cfg(feature = "vikedata")]
pub mod vikedata;
// The collector's body, `run`: called by the `vikedata_backfill` shim and by `vike-backend vikedata` (the multicall
// convention, a `<name>_cli.rs` the dispatcher reaches without a second copy of its closure).
#[cfg(feature = "vikedata")]
pub mod vikedata_backfill_cli;
// data.vike.io archive backfill (Polymarket L2 book_events/trades/l1_quotes) — a ranged-HTTP
// `ChunkReader` that row-group-prunes by token_id instead of downloading whole date-partitioned
// files. See `vike_archive.rs`'s module doc. Behind its own `vike-archive` feature (needs
// `dep:bytes` + `dep:rayon`), so a default build never compiles it.
#[cfg(feature = "vike-archive")]
pub mod vike_archive;
// The unit-test helpers more than one module's tests share (one compiled unit, one spelling).
#[cfg(test)]
mod test_support;

pub use error::CollectError;
