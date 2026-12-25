//! Drive the pure Databento parsers into the `vike-store` hist store with idempotent commit keys.
//! `ingest_file` reads a fetched CSV file; `backfill` fetches then ingests. Commit key shape:
//! `databento:{dataset}:{kind}:{symbol}:{start}-{end}` (a re-run of the same window is a store no-op),
//! into the leaf of the dataset's MARKET (`crate::databento::dataset`'s `market_of`, `market=`): two
//! venues' datasets of one symbol (`XNAS.ITCH` and `XNYS.PILLAR` `AAPL`) are two leaves, where a key that
//! named neither kept the second's window out as "already ingested".

use std::path::Path;

use vike_data::{HistoryStore, SeriesId, series_interval};
use vike_model::StoreKindId;
use vike_store::HistoryStoreDataFusion;

use crate::databento::client::{GetRange, fetch_to_file};
use crate::databento::dataset::market_of;
use crate::databento::parse;
use crate::error::CollectError;
use crate::provider_market::{RefusalBackfillProviderMarket, refuse_a_second_word};

/// Which schema/series a Databento CSV file holds.
#[derive(Debug, Clone)]
pub enum DbnKind {
    Trades,
    Ohlcv(String),
    QuotesMbp1,
    BookMbp10,
}

impl DbnKind {
    /// The Databento `schema` string for this kind.
    pub fn schema(&self) -> String {
        match self {
            DbnKind::Trades => "trades".into(),
            DbnKind::Ohlcv(iv) => format!("ohlcv-{iv}"),
            DbnKind::QuotesMbp1 => "mbp-1".into(),
            DbnKind::BookMbp10 => "mbp-10".into(),
        }
    }
    fn tag(&self) -> &'static str {
        match self {
            DbnKind::Trades => "trades",
            DbnKind::Ohlcv(_) => "bars",
            DbnKind::QuotesMbp1 => "quotes",
            DbnKind::BookMbp10 => "book",
        }
    }
    /// The series the kind is stored as, `symbol`'s under `venue`.
    fn series(&self, venue: &str, symbol: &str) -> Result<SeriesId, CollectError> {
        let (kind, interval) = match self {
            DbnKind::Trades => (StoreKindId::Trade, None),
            DbnKind::Ohlcv(iv) => (StoreKindId::Bar, Some(iv.as_str())),
            DbnKind::QuotesMbp1 => (StoreKindId::Quote, None),
            DbnKind::BookMbp10 => (StoreKindId::Book, None),
        };
        CollectError::series_of_words(kind, venue, symbol, interval)
    }
}

/// Ingest an in-memory CSV body of databento's `dataset` into its market's leaf under `venue` (the
/// file-reading `ingest_file` is a thin wrapper). Returns rows written to the store.
///
/// # Errors
/// A dataset the table has no market for or a consolidated one, or a market leaf that already holds
/// another dataset's rows of `symbol` (`crate::provider_market::refuse_a_second_word`), all before
/// anything is written; the store's own error.
pub fn ingest_str(
    store: &HistoryStoreDataFusion,
    venue: &str,
    dataset: &str,
    symbol: &str,
    kind: &DbnKind,
    csv: &str,
    window: &str,
) -> Result<usize, CollectError> {
    let market = market_of(dataset)?;
    // The words typed once, as the series they name: the writes take its origin.
    let series = kind.series(venue, symbol)?;
    let venue = series.venue;
    refuse_a_second_word(store, &series.in_market(market), "databento", dataset)?;
    let store = store.in_market(market);
    let key = format!("databento:{dataset}:{}:{symbol}:{window}", kind.tag());
    let n = match kind {
        DbnKind::Trades => {
            store.append_trades(venue, symbol, &parse::parse_trades(csv), Some(&key))?
        }
        DbnKind::Ohlcv(iv) => {
            let interval = series_interval(iv)?;
            store.append_bars(venue, symbol, interval, &parse::parse_ohlcv(csv), Some(&key))?
        }
        DbnKind::QuotesMbp1 => {
            store.append_quotes(venue, symbol, &parse::parse_quotes_mbp1(csv), Some(&key))?
        }
        DbnKind::BookMbp10 => {
            store.append_book_updates(venue, symbol, &parse::parse_book_mbp10(csv), Some(&key))?
        }
    };
    Ok(n)
}

/// Read a fetched CSV file of `dataset` and ingest it.
pub fn ingest_file(
    store: &HistoryStoreDataFusion,
    venue: &str,
    dataset: &str,
    symbol: &str,
    kind: &DbnKind,
    path: &Path,
    window: &str,
) -> Result<usize, CollectError> {
    let csv = std::fs::read_to_string(path)
        .map_err(|e| CollectError::Fetch(format!("read {}: {e}", path.display()).into()))?;
    ingest_str(store, venue, dataset, symbol, kind, &csv, window)
}

/// Fetch one range from Databento at `base` (the vendor's `venue_url` row,
/// `crate::cli::history_base`) then ingest it. `venue` is the store namespace (vendor default or a
/// `--venue` override). Returns rows written.
pub fn backfill(
    store: &HistoryStoreDataFusion,
    base: &str,
    api_key: &str,
    dataset: &str,
    venue: &str,
    symbol: &str,
    kind: &DbnKind,
    start: &str,
    end: &str,
    tmp: &Path,
) -> Result<usize, CollectError> {
    market_of(dataset)?; // an unknown or consolidated dataset is refused before the fetch
    let schema = kind.schema();
    let req = GetRange { dataset, symbols: symbol, schema: &schema, start, end };
    let path = fetch_to_file(base, api_key, &req, tmp)?;
    ingest_file(store, venue, dataset, symbol, kind, &path, &format!("{start}-{end}"))
}

/// The intervals [`databento_kind`] reads, as a refusal names them.
pub const DATABENTO_INTERVALS: &str =
    "`trades`, `quotes` (mbp-1), `book` (mbp-10), or the bar steps `1m`, `1h`, `1d` (ohlcv)";

/// The schema a request's interval names: a tick label (`trades`, `quotes`, `book`) or an ohlcv step.
///
/// # Errors
/// [`RefusalBackfillProviderMarket::VendorIntervalUnknown`] for any other word.
pub fn databento_kind(interval: &str) -> Result<DbnKind, CollectError> {
    match interval {
        "trades" => Ok(DbnKind::Trades),
        "quotes" => Ok(DbnKind::QuotesMbp1),
        "book" => Ok(DbnKind::BookMbp10),
        "1m" | "1h" | "1d" => Ok(DbnKind::Ohlcv(interval.to_string())),
        other => {
            let refusal = RefusalBackfillProviderMarket::VendorIntervalUnknown {
                vendor: "databento".to_string(),
                interval: other.to_string(),
                known: DATABENTO_INTERVALS.to_string(),
            };
            Err(CollectError::Refused(refusal.carried()))
        }
    }
}

/// **A databento backfill of one series over `[start_ms, end_ms]`, ONE SETTLED UTC DAY at a time**, the vendor
/// half the datahub's vendor row runs: each day is one request and one commit key (its window, `YYYY-MM-DD-YYYY-MM-DD`
/// of the next day), so the grid is fixed and a repeat is a store no-op; a day that has not ended at `now_ms` is
/// skipped, never spent half full; `should_stop` is asked before each day, and a stop answers
/// [`RefusalBackfillProviderMarket::VendorStopped`] with every earlier day stored. Returns rows written.
///
/// # Errors
/// [`ingest_str`]'s and the fetch's, both before that day is written; the stop.
pub fn backfill_days(
    store: &HistoryStoreDataFusion,
    (base, api_key): (&str, &str),
    (dataset, symbol): (&str, &str),
    kind: &DbnKind,
    (start_ms, end_ms): (i64, i64),
    now_ms: i64,
    tmp: &Path,
    should_stop: &dyn Fn() -> bool,
) -> Result<usize, CollectError> {
    use vike_model::MS_PER_DAY;
    market_of(dataset)?; // an unknown or consolidated dataset is refused before the first fetch
    let venue = vike_model::DataProvider::Databento.word();
    let mut written = 0usize;
    let mut day = start_ms.div_euclid(MS_PER_DAY);
    while day * MS_PER_DAY <= end_ms {
        let (from, to) = (day * MS_PER_DAY, (day + 1) * MS_PER_DAY);
        let date = |ms: i64| vike_model::time::epoch_ms_to_utc_date(ms);
        if to > now_ms {
            tracing::info!(%dataset, %symbol, day = %date(from), "databento day not ended yet — not fetched");
            break;
        }
        if should_stop() {
            let refusal = RefusalBackfillProviderMarket::VendorStopped {
                vendor: venue.to_string(),
                word: dataset.to_string(),
                symbol: symbol.to_string(),
                day: date(from),
                written,
            };
            return Err(CollectError::Stopped(refusal.rendered()));
        }
        written += backfill(
            store,
            base,
            api_key,
            dataset,
            venue,
            symbol,
            kind,
            &date(from),
            &date(to),
            tmp,
        )?;
        day += 1;
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;
    use vike_model::SeriesOrigin;

    #[test]
    fn kind_schema_and_tag_strings() {
        assert_eq!(DbnKind::Trades.schema(), "trades");
        assert_eq!(DbnKind::Ohlcv("1m".into()).schema(), "ohlcv-1m");
        assert_eq!(DbnKind::QuotesMbp1.schema(), "mbp-1");
        assert_eq!(DbnKind::BookMbp10.schema(), "mbp-10");
        assert_eq!(DbnKind::Ohlcv("1d".into()).tag(), "bars");
    }

    /// One AAPL print at `price` (in 1e-9 units).
    fn trades_csv(price: i64) -> String {
        format!(
            "ts_recv,ts_event,rtype,publisher_id,instrument_id,action,side,depth,price,size,flags,ts_in_delta,sequence,symbol\n\
             1700000000123000000,1700000000000000000,1,1,42,T,A,0,{price},7,0,0,1,AAPL\n"
        )
    }

    /// Two venues' datasets of one symbol and window are two markets' leaves, both stored (before the market
    /// dimension the second answered 0 rows as "already ingested"); a second dataset of ONE venue (`XNAS.BASIC`
    /// after `XNAS.ITCH`) is refused rather than mixed into the first's rows, and a consolidated one is refused.
    #[test]
    fn each_venues_dataset_is_its_own_leaf_and_never_mixes() {
        let dir = tempfile::tempdir().unwrap();
        let store = HistoryStoreDataFusion::open(dir.path()).unwrap();
        let (kind, window) = (DbnKind::Trades, "2023-11-14T22:13:20-2023-11-14T22:13:21");
        let nasdaq = trades_csv(190_000_000_000);
        let nyse = trades_csv(191_000_000_000);
        assert_eq!(
            ingest_str(&store, "databento", "XNAS.ITCH", "AAPL", &kind, &nasdaq, window).unwrap(),
            1
        );
        assert_eq!(
            ingest_str(&store, "databento", "XNYS.PILLAR", "AAPL", &kind, &nyse, window).unwrap(),
            1
        );
        let prices = |mic: &str| -> Vec<f64> {
            let market = store.in_market(vike_model::Market::from_word(mic).unwrap());
            let databento = SeriesOrigin::Data(vike_model::DataProvider::Databento);
            let rows =
                market.scan_trades(databento, "AAPL", vike_data::TimestampRange::all()).unwrap();
            rows.iter().map(|t| t.price).collect()
        };
        assert_eq!(prices("XNAS"), [190.0]);
        assert_eq!(prices("XNYS"), [191.0]);
        let basic = ingest_str(&store, "databento", "XNAS.BASIC", "AAPL", &kind, &nasdaq, window);
        assert!(matches!(basic, Err(CollectError::Refused(_))), "{basic:?}");
        let consolidated =
            ingest_str(&store, "databento", "DBEQ.BASIC", "AAPL", &kind, &nasdaq, window);
        assert!(matches!(consolidated, Err(CollectError::Refused(_))), "{consolidated:?}");
        assert_eq!(prices("XNAS"), [190.0], "the refused writes wrote nothing");
    }
}
