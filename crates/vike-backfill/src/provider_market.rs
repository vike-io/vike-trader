//! A premium vendor's history is kept under the vendor's word (`venue=tardis`, `venue=databento`) and, below it,
//! under the MARKET the rows trade on (`market=…`, `vike_store::HistoryStoreDataFusion::in_market`): each vendor
//! reads its own word for a market (a tardis exchange id, a databento dataset) through its closed table, beside
//! its source (`crate::tardis::exchange`, `crate::databento::dataset`), and names that word in its commit keys.
//!
//! Two of a vendor's words can name ONE market (tardis' `binance` spot and `binance-futures` are both binance's),
//! and where they list one symbol under one spelling their rows would share a leaf. [`refuse_a_second_word`] is the
//! guard: a market's leaf holds one word's rows, and a write of another is refused, never mixed in and never
//! skipped as "already ingested" (the loss every key that named no market made: two exchanges of one symbol and
//! day were one leaf and one key, and the second ingest wrote nothing).

use vike_data::SeriesId;
use vike_store::HistoryStoreDataFusion;

use crate::CollectError;

vike_errors::error_enum! {
    /// A vendor's market word this build cannot keep apart from another, refused before any fetch or write: this
    /// module's doc.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalBackfillProviderMarket with ids RefusalBackfillProviderMarketId {
        /// A tardis exchange id the closed table has no market for; `known` is every id it has.
        TardisExchangeUnknown { exchange: String, known: String }
            => "backfill.tardis.exchange.unknown":
               "`{exchange}` is no tardis exchange this build stores (one of {known}): each id is read into the market \
                its history is kept under, so an unknown one is refused before any fetch",
        /// A databento dataset whose prefix the closed table reads into no MIC; `known` is every prefix it reads.
        DatabentoDatasetUnknown { dataset: String, known: String }
            => "backfill.databento.dataset.unknown":
               "`{dataset}` is no databento dataset this build stores (its prefix is one of {known}): a dataset is \
                read into the exchange its rows trade on, so an unknown one is refused before any fetch",
        /// A consolidated databento dataset (`DBEQ.*`, `EQUS.*`): many venues in one, each row naming its venue by a
        /// publisher id this build has no table for.
        DatabentoDatasetConsolidated { dataset: String }
            => "backfill.databento.dataset.consolidated":
               "`{dataset}` consolidates many venues in one dataset, and its rows name their venue only by a \
                publisher id this build has no table for, so it is refused until a publisher-to-MIC table exists. \
                Fetch one venue's own dataset instead (XNAS.ITCH, XNYS.PILLAR, …)",
        /// A market's leaf already holds another word's rows of the same vendor: two of its words name one market
        /// and list the symbol under one spelling.
        LeafHoldsAnotherWord { vendor: String, word: String, other: String, market: String, symbol: String }
            => "backfill.market.leaf_holds_another_word":
               "{vendor} `{word}` would write {symbol} into market {market}'s leaf, which already holds {vendor} \
                `{other}`'s rows: the two name one market and list {symbol} under one spelling, so their rows would \
                mix. Nothing was written",
        /// A tardis day's file whose rows name another exchange than the one asked: kept as the proof the file
        /// is the market's it is written into.
        TardisFileOfAnotherExchange { exchange: String, other: String, day: String }
            => "backfill.tardis.file.another_exchange":
               "tardis answered `{exchange}`'s {day} with rows of `{other}`: the file is not the exchange whose \
                market it would be stored under, so it is refused. Nothing of that day was written",
        /// A venue's instrument (named by its store name) that tardis' `exchange` id does not list: its kept row is
        /// another product of the venue's.
        TardisIdListsNoSuchProduct { exchange: String, symbol: String, venue: String }
            => "backfill.tardis.exchange.lists_no_such_product":
               "`{symbol}` is a {venue} instrument that tardis' `{exchange}` does not list (its kept row is another \
                product): name the tardis id that lists it (binance spot is `binance`, its USDⓈ-M contracts \
                `binance-futures`, its COIN-M ones `binance-delivery`). Nothing was fetched or written",
        /// A vendor backfill that names no market, for a vendor that serves several.
        VendorMarketMissing { vendor: String, example: String }
            => "backfill.vendor.market.missing":
               "a {vendor} backfill names the market it fetches, `{example}`. Nothing was fetched or written",
        /// An interval the vendor's backfill does not fetch; `known` is every one it does.
        VendorIntervalUnknown { vendor: String, interval: String, known: String }
            => "backfill.vendor.interval.unknown":
               "a {vendor} backfill fetches {known}, not `{interval}`. Nothing was fetched or written",
        /// The vendor's key is not in this box's credential store.
        VendorKeyMissing { key: String }
            => "backfill.vendor.key.missing":
               "{key} is not in this box's credential store (`vike-trader secrets set {key}`, value on stdin, then \
                restart the datahub). Nothing was fetched or written",
        /// This box's credential store exists and would not read the vendor's key (the reader logged why).
        VendorKeyUnreadable { key: String }
            => "backfill.vendor.key.unreadable":
               "this box's credential store would not read {key} (its log says why). Nothing was fetched or written",
        /// The vendor's `venue_url` history address could not be read.
        VendorAddressUnread { vendor: String, why: String }
            => "backfill.vendor.address.unread":
               "{vendor}'s history address (its `venue_url` row) could not be read: {why}. Nothing was fetched or \
                written",
        /// The scratch directory a vendor's download goes through could not be made.
        VendorScratchFailed { vendor: String, why: String }
            => "backfill.vendor.scratch.failed":
               "{vendor}: the scratch directory its download goes through could not be made: {why}. Nothing was \
                fetched or written",
        /// A vendor backfill stopped at a chunk boundary (the client went away, or an operator cancelled it):
        /// every earlier chunk stays stored.
        VendorStopped { vendor: String, word: String, symbol: String, day: String, written: usize }
            => "backfill.vendor.stopped":
               "{vendor} `{word}` {symbol}: stopped before {day}; {written} rows were written and stay stored, \
                and repeating the request resumes there",
        /// A market word the vendor's backfill does not read; `known` says which it does.
        VendorMarketUnknown { vendor: String, market: String, known: String }
            => "backfill.vendor.market.unknown":
               "`{market}` is no {vendor} market: it fetches {known}. Nothing was fetched or written",
        /// A symbol the vendor's backfill cannot name a series by; `want` says what it takes.
        VendorSymbolInvalid { vendor: String, symbol: String, want: String }
            => "backfill.vendor.symbol.invalid":
               "`{symbol}` is no {vendor} symbol: it takes {want}. Nothing was fetched or written",
        /// Some days of a vendor backfill failed (each logged); the others ran, and what they wrote stays stored.
        VendorDaysFailed { vendor: String, word: String, symbol: String, failed: usize, first: String, written: usize }
            => "backfill.vendor.days.failed":
               "{vendor} `{word}` {symbol}: {failed} fetch(es) of the request failed, the first {first}; {written} rows \
                of the others were written and stay stored, and repeating the request writes only what is missing",
        /// A yahoo chart whose `exchangeName` the closed table reads into no MIC; `known` is every name it reads.
        YahooExchangeUnknown { exchange_name: String, ticker: String, known: String }
            => "backfill.yahoo.exchange.unknown":
               "yahoo lists `{ticker}` on `{exchange_name}`, which this build reads into no market (it reads \
                {known}): name the market yourself (`yahoo:<MIC>:{ticker}:1d`). Nothing was written",
        /// A yahoo market override that is no MIC of the closed table.
        YahooMarketUnknown { market: String, known: String }
            => "backfill.yahoo.market.unknown":
               "`{market}` is no market a yahoo series is kept under (one of {known}). Nothing was fetched or \
                written",
    }
}

/// Refuse a write of `word`'s rows into `id`'s market leaf when it already holds another word's of the same vendor,
/// read off the leaf's commit keys (`<prefix>:<word>:…`, the vendor's key templates in
/// `crates/vike-data/src/store/store_kind.rs`'s `STORE_KINDS`). One lock-free manifest read; a leaf with none yet
/// answers `Ok`.
///
/// # Errors
/// [`RefusalBackfillProviderMarket::LeafHoldsAnotherWord`], or the store's error reading the manifest.
pub fn refuse_a_second_word(
    store: &HistoryStoreDataFusion,
    id: &SeriesId,
    prefix: &str,
    word: &str,
) -> Result<(), CollectError> {
    let other = store.series_commits(id)?.into_iter().find_map(|key| {
        let held = key.strip_prefix(prefix)?.strip_prefix(':')?.split(':').next()?;
        (held != word).then(|| held.to_string())
    });
    let Some(other) = other else { return Ok(()) };
    let refusal = RefusalBackfillProviderMarket::LeafHoldsAnotherWord {
        vendor: id.venue.to_string(),
        word: word.to_string(),
        other,
        market: id.market.map(|m| m.to_string()).unwrap_or_default(),
        symbol: id.label().to_string(),
    };
    Err(CollectError::Refused(refusal.carried()))
}
