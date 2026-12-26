//! Drive the pure Tardis parsers into the hist store, one day at a time, with idempotent commit
//! keys `tardis:{exchange}:{kind}:{symbol}:{YYYY-MM-DD}`, into the leaf of the exchange's MARKET
//! (`crate::tardis::exchange`'s `market_of`; `market=` below `venue=`). `backfill_range` iterates a
//! list of days, skipping absent ones (client `Ok(None)`). Bars are NOT a Tardis data type — they are
//! produced by resampling ingested TRADES downstream (the bin's `--data-type bars` path), so this module
//! only ingests the three native series.
//!
//! ⚠ A key that named neither the exchange nor the market LOST data: two exchanges listing one symbol
//! (`binance` spot and `bybit-spot` `BTCUSDT`) fetched for one day under one `venue=` wrote one leaf and
//! one key, and the second run wrote nothing and answered "already ingested" (this module's
//! `two_exchanges_of_one_symbol_and_day_are_both_stored`).

use std::collections::HashSet;

use vike_data::store::store_kind::TARDIS_LANE;
use vike_data::{HistoryStore, TimestampRange};
use vike_model::StoreKindId;
use vike_store::HistoryStoreDataFusion;

use crate::error::CollectError;
use crate::provider_market::{RefusalBackfillProviderMarket, refuse_a_second_word};
use crate::tardis::client::fetch_day;
use crate::tardis::exchange::market_of;
use crate::tardis::parse;

/// Which Tardis dataType a file holds.
#[derive(Debug, Clone)]
pub enum TardisKind {
    Trades,
    Quotes,
    BookL2,
}

impl TardisKind {
    pub fn data_type(&self) -> &'static str {
        match self {
            TardisKind::Trades => "trades",
            TardisKind::Quotes => "quotes",
            TardisKind::BookL2 => "incremental_book_L2",
        }
    }
    fn tag(&self) -> &'static str {
        match self {
            TardisKind::Trades => "trades",
            TardisKind::Quotes => "quotes",
            TardisKind::BookL2 => "book",
        }
    }
    fn store_kind(&self) -> StoreKindId {
        match self {
            TardisKind::Trades => StoreKindId::Trade,
            TardisKind::Quotes => StoreKindId::Quote,
            TardisKind::BookL2 => StoreKindId::Book,
        }
    }
}

/// Ingest one day's decompressed CSV body of tardis' `exchange` into its market's leaf under `venue`.
/// Returns rows written.
///
/// # Errors
/// An `exchange` the table has no market for, or a market leaf that already holds another exchange's
/// rows of `symbol` (`crate::provider_market::refuse_a_second_word`), both before anything is written;
/// the store's own error.
pub fn ingest_day_str(
    store: &HistoryStoreDataFusion,
    venue: &str,
    exchange: &str,
    symbol: &str,
    kind: &TardisKind,
    csv: &str,
    day: &str,
) -> Result<usize, CollectError> {
    let market = market_of(exchange)?;
    if let Some(other) = parse::foreign_exchange(csv, exchange) {
        let refusal = RefusalBackfillProviderMarket::TardisFileOfAnotherExchange {
            exchange: exchange.to_string(),
            other,
            day: day.to_string(),
        };
        return Err(CollectError::Refused(refusal.carried()));
    }
    let id =
        CollectError::series_of_words(kind.store_kind(), venue, symbol, None)?.in_market(market);
    refuse_a_second_word(store, &id, "tardis", exchange)?;
    // The venue word, typed once by the series it names: the writes take that origin.
    let venue = id.venue;
    let store = store.in_market(market);
    let key = format!("tardis:{exchange}:{}:{symbol}:{day}", kind.tag());
    let n = match kind {
        TardisKind::Trades => {
            store.append_trades(venue, symbol, &parse::parse_trades(csv), Some(&key))?
        }
        TardisKind::Quotes => {
            store.append_quotes(venue, symbol, &parse::parse_quotes(csv), Some(&key))?
        }
        TardisKind::BookL2 => {
            store.append_book_updates(venue, symbol, &parse::parse_book_l2(csv), Some(&key))?
        }
    };
    Ok(n)
}

/// One tardis series a backfill fetches: tardis' `exchange` id, the symbol TARDIS spells it by (the venue's own
/// spelling, a kept row's `raw_symbol`), and the STORE name it is kept under (decision 0290: `BTCUSDT.P`), under
/// `venue` (the vendor's word).
pub struct TardisSeries<'a> {
    pub exchange: &'a str,
    pub venue: &'a str,
    pub store_symbol: &'a str,
    pub tardis_symbol: &'a str,
    pub kind: TardisKind,
}

/// Fetch + ingest each day in `days` (`(year, month, day)`) from `base` (the vendor's `venue_url` row),
/// skipping absent days and asking `should_stop` before each day: a stop answers
/// [`RefusalBackfillProviderMarket::VendorStopped`] with every earlier day stored. Returns total rows written. A day
/// passed twice is fetched once.
///
/// # Errors
/// [`ingest_day_str`]'s, the fetch's, and the stop.
pub fn backfill_range(
    store: &HistoryStoreDataFusion,
    base: &str,
    api_key: Option<&str>,
    series: &TardisSeries<'_>,
    days: &[(i32, u32, u32)],
    should_stop: &dyn Fn() -> bool,
) -> Result<usize, CollectError> {
    let TardisSeries { exchange, venue, store_symbol, tardis_symbol, ref kind } = *series;
    market_of(exchange)?; // an unknown exchange is refused before the first fetch
    let mut total = 0usize;
    let mut seen = HashSet::new();
    for &(y, m, d) in days {
        if !seen.insert((y, m, d)) {
            continue;
        }
        let day = format!("{y:04}-{m:02}-{d:02}");
        if should_stop() {
            let refusal = RefusalBackfillProviderMarket::VendorStopped {
                vendor: "tardis".to_string(),
                word: exchange.to_string(),
                symbol: store_symbol.to_string(),
                day,
                written: total,
            };
            return Err(CollectError::Stopped(refusal.rendered()));
        }
        match fetch_day(base, api_key, exchange, kind.data_type(), y, m, d, tardis_symbol)? {
            Some(csv) => {
                total += ingest_day_str(store, venue, exchange, store_symbol, kind, &csv, &day)?;
            }
            None => tracing::info!(%day, %tardis_symbol, "tardis day absent (404) — skipped"),
        }
    }
    Ok(total)
}

/// What a tardis backfill of an interval fetches: a tick kind by its label, or a bar step (the trades of the
/// range, then resampled into the `source=tardis` lane by [`resample_into_lane`]).
pub enum TardisAsk {
    Ticks(TardisKind),
    Bars(String),
}

/// The intervals [`tardis_ask`] reads, as a refusal names them.
pub const TARDIS_INTERVALS: &str = "`trades`, `quotes`, `book`, or a bar step such as `1m` (its trades, resampled into the `source=tardis` lane)";

/// The interval of a request as [`TardisAsk`]: `trades`, `quotes`, `book`, or a canonical bar step.
///
/// # Errors
/// [`RefusalBackfillProviderMarket::VendorIntervalUnknown`] for any other word.
pub fn tardis_ask(interval: &str) -> Result<TardisAsk, CollectError> {
    match interval {
        "trades" => Ok(TardisAsk::Ticks(TardisKind::Trades)),
        "quotes" => Ok(TardisAsk::Ticks(TardisKind::Quotes)),
        "book" => Ok(TardisAsk::Ticks(TardisKind::BookL2)),
        step if vike_marketdata::interval::canonical_bar_step_ms(step).is_some() => {
            Ok(TardisAsk::Bars(step.to_string()))
        }
        other => {
            let refusal = RefusalBackfillProviderMarket::VendorIntervalUnknown {
                vendor: "tardis".to_string(),
                interval: other.to_string(),
                known: TARDIS_INTERVALS.to_string(),
            };
            Err(CollectError::Refused(refusal.carried()))
        }
    }
}

/// **A tardis backfill of one series over `[start_ms, end_ms]`**, the vendor half the datahub's vendor row
/// runs: every UTC day of the range ([`backfill_range`], the stop asked before each), and for a bar step the
/// day span's trades resampled into the lane ([`resample_into_lane`]). `store_symbol` is what the rows are kept
/// under and `tardis_symbol` what tardis is asked by (the caller reads the second off the market's kept row).
/// Returns rows written: the ticks, or the bars.
///
/// # Errors
/// [`tardis_ask`]'s, [`backfill_range`]'s, [`resample_into_lane`]'s.
pub fn backfill_tardis(
    store: &HistoryStoreDataFusion,
    base: &str,
    api_key: Option<&str>,
    (exchange, store_symbol, tardis_symbol): (&str, &str, &str),
    interval: &str,
    (start_ms, end_ms): (i64, i64),
    should_stop: &dyn Fn() -> bool,
) -> Result<usize, CollectError> {
    let ask = tardis_ask(interval)?;
    let kind = match &ask {
        TardisAsk::Ticks(kind) => kind.clone(),
        TardisAsk::Bars(_) => TardisKind::Trades,
    };
    let civil = |ms: i64| {
        let (y, m, d) =
            vike_utility::calendar::civil_from_days(ms.div_euclid(vike_model::MS_PER_DAY));
        (y as i32, m, d)
    };
    let days = crate::tardis::days_in_range(civil(start_ms), civil(end_ms));
    let venue = vike_model::DataProvider::Tardis.word();
    let series = TardisSeries { exchange, venue, store_symbol, tardis_symbol, kind };
    let ticks = backfill_range(store, base, api_key, &series, &days, should_stop)?;
    match ask {
        TardisAsk::Ticks(_) => Ok(ticks),
        TardisAsk::Bars(step) => {
            let range = TimestampRange::of(start_ms, end_ms);
            resample_into_lane(store, exchange, venue, store_symbol, &step, range)
        }
    }
}

/// Resample the stored trades of `range` into `interval` bars in the `source=tardis` lane
/// (`vike_data::store::store_kind::TARDIS_LANE`) of the exchange's MARKET, never the plain series: bars built
/// from trades differ from a venue's candles, in volume above all (a deribit inverse candle counts the coin,
/// its trades count dollars), and the store dedups by commit key, never by row (decision 0255's rule for
/// binance's aggregated trades). Only a read that names the lane meets these bars. The key names the exchange,
/// as the ingest's does, and a market lane that already holds another exchange's bars is refused.
///
/// # Errors
/// An unknown exchange, a lane of another exchange's bars, the store's error.
pub fn resample_into_lane(
    store: &HistoryStoreDataFusion,
    exchange: &str,
    venue: &str,
    symbol: &str,
    interval: &str,
    range: TimestampRange,
) -> Result<usize, CollectError> {
    let market = market_of(exchange)?;
    let lane = CollectError::series_of_words(StoreKindId::Bar, venue, symbol, Some(interval))?
        .in_market(market)
        .with_source(TARDIS_LANE);
    refuse_a_second_word(store, &lane, "tardis-resample", exchange)?;
    let key = format!(
        "tardis-resample:{exchange}:{symbol}:{interval}:{}-{}",
        range.start.unwrap_or(0),
        range.end.unwrap_or(0)
    );
    let store = store.in_market(market);
    Ok(store.resample_trades_to_bars_sourced(
        venue,
        TARDIS_LANE,
        symbol,
        interval,
        range,
        Some(&key),
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use vike_marketdata::interval::BarInterval;
    use vike_marketdata::interval::TimeUnit;
    use vike_model::SeriesOrigin;
    use vike_model::{Market, Venue};

    #[test]
    fn kind_data_type_and_tag() {
        assert_eq!(TardisKind::Trades.data_type(), "trades");
        assert_eq!(TardisKind::Quotes.data_type(), "quotes");
        assert_eq!(TardisKind::BookL2.data_type(), "incremental_book_L2");
        assert_eq!(TardisKind::BookL2.tag(), "book");
    }

    /// One day of tardis trades of `exchange`, one print at `price`.
    fn trades_csv(exchange: &str, symbol: &str, price: f64) -> String {
        format!(
            "exchange,symbol,timestamp,local_timestamp,id,side,price,amount\n\
             {exchange},{symbol},1704067200000000,1704067200001000,1,buy,{price},0.5\n"
        )
    }

    /// The prices a market's leaf holds for `symbol` on 2024-01-01.
    fn prices_in(store: &HistoryStoreDataFusion, market: Market, symbol: &str) -> Vec<f64> {
        let day = vike_data::TimestampRange::of(1_704_067_200_000, 1_704_153_599_999);
        let rows = store
            .in_market(market)
            .scan_trades(SeriesOrigin::Data(vike_model::DataProvider::Tardis), symbol, day)
            .unwrap();
        rows.iter().map(|t| t.price).collect()
    }

    /// **THE DATA-LOSS REPRODUCTION.** Two tardis exchanges listing one symbol, fetched for one day under the
    /// default `venue=tardis`: before the market dimension the two shared ONE leaf and ONE key
    /// (`tardis:trades:BTCUSDT:2024-01-01`), so the second ingest wrote 0 rows and answered as if the day were
    /// already ingested, and bybit's prints were never stored. Now each exchange's market is its own leaf and its
    /// key names the exchange: both days are written and each read answers its own.
    #[test]
    fn two_exchanges_of_one_symbol_and_day_are_both_stored() {
        let dir = tempfile::tempdir().unwrap();
        let store = HistoryStoreDataFusion::open(dir.path()).unwrap();
        let day = "2024-01-01";
        let (binance, bybit) =
            (trades_csv("binance", "BTCUSDT", 1.0), trades_csv("bybit-spot", "BTCUSDT", 2.0));
        let kind = TardisKind::Trades;
        assert_eq!(
            ingest_day_str(&store, "tardis", "binance", "BTCUSDT", &kind, &binance, day).unwrap(),
            1
        );
        assert_eq!(
            ingest_day_str(&store, "tardis", "bybit-spot", "BTCUSDT", &kind, &bybit, day).unwrap(),
            1
        );
        assert_eq!(prices_in(&store, Market::Venue(Venue::Binance), "BTCUSDT"), [1.0]);
        assert_eq!(prices_in(&store, Market::Venue(Venue::Bybit), "BTCUSDT"), [2.0]);
        let again = ingest_day_str(&store, "tardis", "bybit-spot", "BTCUSDT", &kind, &bybit, day);
        assert_eq!(again.unwrap(), 0, "a repeat of one exchange's day is still a no-op");
    }

    /// Two ids of ONE market listing one symbol under one spelling (`binance` spot and `binance-futures`
    /// `BTCUSDT`) would share that market's leaf: the second is REFUSED, typed, before anything is written —
    /// never mixed into the first's rows and never skipped as already ingested.
    #[test]
    fn two_ids_of_one_market_never_mix_in_one_leaf() {
        let dir = tempfile::tempdir().unwrap();
        let store = HistoryStoreDataFusion::open(dir.path()).unwrap();
        let (spot, perp) =
            (trades_csv("binance", "BTCUSDT", 1.0), trades_csv("binance-futures", "BTCUSDT", 2.0));
        let kind = TardisKind::Trades;
        ingest_day_str(&store, "tardis", "binance", "BTCUSDT", &kind, &spot, "2024-01-01").unwrap();
        let refused = ingest_day_str(
            &store,
            "tardis",
            "binance-futures",
            "BTCUSDT",
            &kind,
            &perp,
            "2024-01-01",
        );
        let Err(CollectError::Refused(why)) = refused else { panic!("refused: {refused:?}") };
        assert!(
            why.rendered().contains("backfill.market.leaf_holds_another_word"),
            "{}",
            why.rendered()
        );
        assert_eq!(
            prices_in(&store, Market::Venue(Venue::Binance), "BTCUSDT"),
            [1.0],
            "the leaf is untouched"
        );
    }

    /// Bars built from trades land in the `source=tardis` lane of the exchange's market: a plain read of
    /// that market's bars meets none of them, the venue's own candles stay where they are (a deribit inverse
    /// candle counts the coin, these bars the dollars of its prints), and only a read naming the lane meets
    /// the derived bars.
    #[test]
    fn the_resampled_bars_land_in_their_own_lane_and_never_the_candles() {
        use vike_marketdata::test_support::{flat_bar_unit_volume, trade};
        let dir = tempfile::tempdir().unwrap();
        let store = HistoryStoreDataFusion::open(dir.path()).unwrap();
        let symbol = "BTC-PERPETUAL";
        let candle = flat_bar_unit_volume(0, 60_000.0); // the venue's own candle: 1 coin
        store
            .append_bars(
                SeriesOrigin::venue(Venue::Deribit),
                symbol,
                BarInterval::Time { count: 1, unit: TimeUnit::Minute },
                std::slice::from_ref(&candle),
                None,
            )
            .unwrap();
        let deribit = store.in_market(market_of("deribit").unwrap());
        let prints =
            [trade(1_000, 60_000.0, 6_000.0, false), trade(2_000, 60_100.0, 4_000.0, true)];
        deribit
            .append_trades(
                SeriesOrigin::Data(vike_model::DataProvider::Tardis),
                symbol,
                &prints,
                None,
            )
            .unwrap();

        let span = TimestampRange::of(0, 59_999);
        let n = resample_into_lane(&store, "deribit", "tardis", symbol, "1m", span).unwrap();
        assert_eq!(n, 1);
        let all = TimestampRange::all();
        let plain = deribit
            .load_bars(
                SeriesOrigin::Data(vike_model::DataProvider::Tardis),
                symbol,
                BarInterval::Time { count: 1, unit: TimeUnit::Minute },
                all,
            )
            .unwrap();
        assert!(plain.is_empty(), "the market's plain series holds no derived bar");
        let candles = store
            .load_bars(
                SeriesOrigin::venue(Venue::Deribit),
                symbol,
                BarInterval::Time { count: 1, unit: TimeUnit::Minute },
                all,
            )
            .unwrap();
        assert_eq!(candles.len(), 1, "the venue's own candles are untouched");
        assert_eq!(candles[0].volume, 1.0, "the candle's coin");
        let lane = deribit
            .load_bars_sourced_capped(
                SeriesOrigin::Data(vike_model::DataProvider::Tardis),
                TARDIS_LANE,
                symbol,
                BarInterval::Time { count: 1, unit: TimeUnit::Minute },
                all,
                None,
            )
            .unwrap();
        assert_eq!(lane.len(), 1);
        assert_eq!(lane[0].volume, 10_000.0, "the prints' dollars");
    }

    /// A request's interval is a tick label or a canonical bar step, and anything else is refused, typed.
    #[test]
    fn an_interval_is_a_tick_label_or_a_bar_step() {
        assert!(matches!(tardis_ask("trades"), Ok(TardisAsk::Ticks(TardisKind::Trades))));
        assert!(matches!(tardis_ask("book"), Ok(TardisAsk::Ticks(TardisKind::BookL2))));
        assert!(matches!(tardis_ask("5m"), Ok(TardisAsk::Bars(step)) if step == "5m"));
        for refused in ["01m", "incremental_book_L2", "bars", "1w"] {
            let Err(CollectError::Refused(why)) = tardis_ask(refused) else { panic!("{refused}") };
            assert!(why.rendered().contains("backfill.vendor.interval.unknown"), "{refused}");
        }
    }

    /// A day's file whose rows name another exchange is refused before anything is written.
    #[test]
    fn a_file_of_another_exchange_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let store = HistoryStoreDataFusion::open(dir.path()).unwrap();
        let csv = trades_csv("binance-futures", "BTCUSDT", 1.0);
        let kind = TardisKind::Trades;
        let refused =
            ingest_day_str(&store, "tardis", "binance", "BTCUSDT", &kind, &csv, "2024-01-01");
        let Err(CollectError::Refused(why)) = refused else { panic!("{refused:?}") };
        assert!(
            why.rendered().contains("backfill.tardis.file.another_exchange"),
            "{}",
            why.rendered()
        );
        assert!(store.list_series().unwrap().is_empty(), "nothing was written");
    }

    /// A venue word under `--venue` writes no market leaf (the store's door), and an unknown exchange is
    /// refused before any write.
    #[test]
    fn a_venue_label_and_an_unknown_exchange_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let store = HistoryStoreDataFusion::open(dir.path()).unwrap();
        let csv = trades_csv("coinbase", "BTC-USD", 1.0);
        let kind = TardisKind::Trades;
        let refused =
            ingest_day_str(&store, "binance", "coinbase", "BTC-USD", &kind, &csv, "2024-01-01");
        let shown = refused.unwrap_err().to_string();
        assert!(shown.contains("data.market.no_provider"), "{shown}");
        let unknown =
            ingest_day_str(&store, "tardis", "binance-us", "BTCUSD", &kind, &csv, "2024-01-01");
        assert!(matches!(unknown, Err(CollectError::Refused(_))), "{unknown:?}");
        assert!(store.list_series().unwrap().is_empty(), "nothing was written");
    }
}
