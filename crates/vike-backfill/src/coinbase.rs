//! **Coinbase Exchange's public daily candles of `USDT-USD`: the USDT→USD rate** a backtest on the dollar ledger
//! converts a USDT quote at (decision 0243; `crates/vike-backtest/src/run/data_plan/conversion.rs`'s `usdt_usd_found`
//! finds it in the store with no setting). Coinbase is a data PROVIDER here, never a venue: no bridge, no venue row,
//! no capability table. The datahub's `coinbase` vendor row (`crates/vike-datahub/src/backfill.rs`'s
//! `with_vendor_rows`) runs [`backfill_usdt_rate`], driven by `vike-trader data history fetch coinbase:USDT-USD:1d`,
//! and the keep-fresh entry `coinbase:USDT-USD:1d` (`vike_config::datahub_renew`) asks that row once a day. It fetches
//! this ONE pair at `1d` and refuses every other ask.
//!
//! # The wire (Coinbase's reference, and measured on 2026-12-16)
//!
//! `GET {base}/products/USDT-USD/candles?granularity=86400&start=S&end=E`, keyless, `base` the `coinbase` `venue_url`
//! row (`https://api.exchange.coinbase.com`). `S` and `E` are epoch seconds, BOTH inclusive; at most [`MAX_CANDLES`]
//! buckets a request (past it Coinbase answers `400`, "Count of aggregations requested exceeds 300"); its public limit
//! is 10 requests a second per IP, so pages go [`PAGE_PAUSE`] apart. The answer is an array of
//! `[time, low, high, open, close, volume]`, NEWEST first, `time` the bucket's START in epoch seconds (a UTC midnight
//! at this granularity), which is the store's bar `ts`. It includes the day still trading (its candle forming) and
//! holds no bucket for a day without a trade.
//!
//! # Where it lands: the series the backtest already reads
//!
//! Into `user-coinbase:binance:USDTUSD:1d`, the lane `user-coinbase` of binance's `USDTUSD` at `1d`: the series the
//! rate was first imported into by hand (a Coinbase CSV through `csv-bars`) and that a USDT run on the dollar ledger
//! already reads (`usdt_usd_found` takes a `user-` lane first). So no default moves, and a run over days the import
//! holds reads the rows it read before. The rows go down the lane's OWN store half ([`rate_lane`], a
//! `crate::user_bars::ArchiveLaneUserBars` under `crate::archive_import::ArchiveImport`), one owner per UTC day: a day
//! the lane holds is skipped and never written twice, and a day that has not ended (the forming candle) is never
//! written. ⚠ So each day carries the lane's `csv-bars:` day key, the one template the lane's owner table reads: a key
//! of any other template would make every day of the lane `Overlapped` for a later CSV import, and for this fetch
//! too. A lane holding such a key refuses each day it meets (`VendorDaysFailed`, naming the keys) and writes nothing
//! over it.

use std::time::Duration;

use vike_data::csv_bars::{CsvBarsColumns, CsvBarsFormat};
use vike_marketdata::Bar;
use vike_model::time::epoch_ms_to_utc_date;
use vike_model::{MS_PER_DAY, Venue};
use vike_store::HistoryStoreDataFusion;

use crate::archive_import::{ArchiveDayResult, ArchiveImport};
use crate::error::CollectError;
use crate::provider_market::RefusalBackfillProviderMarket;
use crate::user_bars::ArchiveLaneUserBars;

/// The vendor word: the datahub's row, the request's first part and the `venue_url` row's venue.
pub const VENDOR: &str = "coinbase";

/// The one product fetched, Coinbase's name of the pair.
pub const PRODUCT: &str = "USDT-USD";

/// The one interval fetched.
pub const INTERVAL: &str = "1d";

/// The label of the lane the rate lands in, `user-coinbase` (the module doc).
pub const RATE_LANE_LABEL: &str = "coinbase";

/// The store name of the pair in that lane.
pub const RATE_SYMBOL: &str = "USDTUSD";

/// The most buckets one request may ask for.
pub const MAX_CANDLES: i64 = 300;

/// The pause between two pages: well inside Coinbase's 10 requests a second.
pub const PAGE_PAUSE: Duration = Duration::from_millis(250);

/// Coinbase's `granularity` of a day, in seconds.
const GRANULARITY_S: i64 = 86_400;

/// **Fetch the USDT→USD rate's daily candles over `[start_ms, end_ms]` and store the days the lane lacks** (the module
/// doc), as of `now_ms`: only days that have ended, page by page, `should_stop` asked between two pages. `ask` is the
/// request's `(market, symbol, interval)`, which must be `(None, PRODUCT, INTERVAL)`. Returns the bars written.
///
/// # Errors
/// [`refuse_ask`]'s refusals before any fetch; the GET's; a body that is no candle list ([`parse_candles`]); the store's;
/// `VendorStopped` when stopped between pages, and `VendorDaysFailed` when the lane refused days (each written page
/// stays stored).
pub fn backfill_usdt_rate(
    store: &HistoryStoreDataFusion,
    base: &str,
    ask: (Option<&str>, &str, &str),
    window: (i64, i64),
    now_ms: i64,
    should_stop: &dyn Fn() -> bool,
) -> Result<usize, CollectError> {
    let mut get =
        |url: &str| crate::http::get_to_string(url, &crate::http::GetOptions::default(), VENDOR);
    backfill_with(store, base, ask, window, (now_ms, PAGE_PAUSE), should_stop, &mut get)
}

/// [`backfill_usdt_rate`] over `get` (the URL → its body), the run's clock and the pause between pages.
fn backfill_with(
    store: &HistoryStoreDataFusion,
    base: &str,
    (market, symbol, interval): (Option<&str>, &str, &str),
    (start_ms, end_ms): (i64, i64),
    (now_ms, pause): (i64, Duration),
    should_stop: &dyn Fn() -> bool,
    get: &mut dyn FnMut(&str) -> Result<String, CollectError>,
) -> Result<usize, CollectError> {
    refuse_ask(market, symbol, interval)?;
    let day_of = |ms: i64| ms.div_euclid(MS_PER_DAY) * MS_PER_DAY;
    // The last day that has ended: the day still trading is Coinbase's forming candle.
    let (first, last) = (day_of(start_ms), day_of(end_ms).min(day_of(now_ms) - MS_PER_DAY));
    let mut tally = Tally::default();
    let mut from = first;
    while from <= last {
        let to = (from + (MAX_CANDLES - 1) * MS_PER_DAY).min(last);
        let page = parse_candles(&get(&candles_url(base, from, to))?)?;
        // Coinbase may answer buckets before `start`: a page keeps its own days.
        let page: Vec<Bar> =
            page.into_iter().filter(|b| (from..=to).contains(&b.timestamp)).collect();
        write_days(store, page, now_ms, &mut tally)?;
        from = to + MS_PER_DAY;
        if from <= last {
            if should_stop() {
                let refusal = RefusalBackfillProviderMarket::VendorStopped {
                    vendor: VENDOR.to_string(),
                    word: PRODUCT.to_string(),
                    symbol: RATE_SYMBOL.to_string(),
                    day: epoch_ms_to_utc_date(from),
                    written: tally.written,
                };
                return Err(CollectError::Stopped(refusal.rendered()));
            }
            std::thread::sleep(pause);
        }
    }
    tally.into_result()
}

/// Refuse an ask other than `(None, PRODUCT, INTERVAL)`, before any fetch.
///
/// # Errors
/// `VendorMarketUnknown` for a market, `VendorSymbolInvalid` for another symbol, `VendorIntervalUnknown` for another
/// interval.
pub fn refuse_ask(market: Option<&str>, symbol: &str, interval: &str) -> Result<(), CollectError> {
    let vendor = VENDOR.to_string();
    let refusal = if let Some(market) = market {
        let known =
            format!("`{PRODUCT}` alone, named with no market (`{VENDOR}:{PRODUCT}:{INTERVAL}`)");
        RefusalBackfillProviderMarket::VendorMarketUnknown {
            vendor,
            market: market.to_string(),
            known,
        }
    } else if symbol != PRODUCT {
        let want = format!("`{PRODUCT}`, the one pair it fetches (the USDT→USD rate)");
        RefusalBackfillProviderMarket::VendorSymbolInvalid {
            vendor,
            symbol: symbol.to_string(),
            want,
        }
    } else if interval != INTERVAL {
        let known = format!("`{INTERVAL}`");
        RefusalBackfillProviderMarket::VendorIntervalUnknown {
            vendor,
            interval: interval.to_string(),
            known,
        }
    } else {
        return Ok(());
    };
    Err(CollectError::Refused(refusal.carried()))
}

/// The candles request of the UTC days `first..=last` (both day starts, in ms) at `base`.
pub fn candles_url(base: &str, first: i64, last: i64) -> String {
    let (start, end) = (first.div_euclid(1000), last.div_euclid(1000));
    format!("{base}/products/{PRODUCT}/candles?granularity={GRANULARITY_S}&start={start}&end={end}")
}

/// **A candles body as bars**, ascending by `ts` (the bucket's start, seconds to ms), one per bucket.
///
/// # Errors
/// [`CollectError::Fetch`] for a body that is not an array of `[time, low, high, open, close, volume]` numbers.
pub fn parse_candles(body: &str) -> Result<Vec<Bar>, CollectError> {
    // not-a-refusal: Coinbase answered something other than its candle list, a wire change for the
    // log, not a user's input
    let bad = |why: String| CollectError::Fetch(format!("{VENDOR} candles: {why}").into());
    let rows: Vec<Vec<serde_json::Value>> =
        serde_json::from_str(body).map_err(|e| bad(format!("not a list of candles ({e})")))?;
    let mut bars = Vec::with_capacity(rows.len());
    for row in rows {
        let field = |i: usize| row.get(i).and_then(serde_json::Value::as_f64);
        let (Some(time), Some(low), Some(high), Some(open), Some(close), Some(volume)) = (
            row.first().and_then(serde_json::Value::as_i64),
            field(1),
            field(2),
            field(3),
            field(4),
            field(5),
        ) else {
            return Err(bad(format!("{row:?} is not [time, low, high, open, close, volume]")));
        };
        bars.push(Bar::ohlcv(time * 1000, open, high, low, close, volume));
    }
    bars.sort_by_key(|b| b.timestamp);
    bars.dedup_by_key(|b| b.timestamp);
    Ok(bars)
}

/// **The lane the rate lands in**: `user-coinbase` of binance's `USDTUSD` at `1d`, on the UTC grid (the module doc).
/// Its file format and columns are never read: the rows come from Coinbase's answer, not from a file.
///
/// # Errors
/// The lane's own refusal, which these constants never meet.
pub fn rate_lane() -> Result<ArchiveLaneUserBars, CollectError> {
    let (format, columns) = (CsvBarsFormat::default(), CsvBarsColumns::Header);
    let (venue, sparse, coarse) = (Venue::Binance.word(), false, false);
    ArchiveLaneUserBars::new(
        venue,
        RATE_SYMBOL,
        INTERVAL,
        RATE_LANE_LABEL,
        format,
        columns,
        sparse,
        coarse,
        None,
    )
    .map_err(|why| CollectError::Refused(why.into()))
}

/// What a run wrote and what the lane refused.
#[derive(Default)]
struct Tally {
    written: usize,
    refused: usize,
    first_refused: String,
}

impl Tally {
    /// The bars written, or `VendorDaysFailed` naming the first refused day.
    fn into_result(self) -> Result<usize, CollectError> {
        if self.refused == 0 {
            return Ok(self.written);
        }
        let refusal = RefusalBackfillProviderMarket::VendorDaysFailed {
            vendor: VENDOR.to_string(),
            word: PRODUCT.to_string(),
            symbol: RATE_SYMBOL.to_string(),
            failed: self.refused,
            first: self.first_refused,
            written: self.written,
        };
        Err(CollectError::Fetch(refusal.carried()))
    }
}

/// Store `page`'s days through the lane, one bar a day, under one hold of the lane's day-owner lock (never across a
/// download).
fn write_days(
    store: &HistoryStoreDataFusion,
    page: Vec<Bar>,
    now_ms: i64,
    tally: &mut Tally,
) -> Result<(), CollectError> {
    if page.is_empty() {
        return Ok(());
    }
    let mut import = ArchiveImport::open(store, rate_lane()?, &[], now_ms)?;
    for bar in page {
        let day = bar.timestamp;
        match import.import_day(day, move || Ok(vec![bar]))? {
            ArchiveDayResult::Imported { ticks, .. } => tally.written += ticks,
            ArchiveDayResult::Refused(why) => {
                if tally.refused == 0 {
                    let date = epoch_ms_to_utc_date(day);
                    tally.first_refused = format!("{date} ({}: {})", why.class, why.detail);
                }
                tally.refused += 1;
            }
            // A day the lane holds already (`ToppedUp`); one bar is never `Empty`, and this lane replaces nothing.
            ArchiveDayResult::ToppedUp { .. }
            | ArchiveDayResult::Empty
            | ArchiveDayResult::Replaced { .. } => {}
        }
    }
    Ok(())
}

#[path = "coinbase_tests.rs"]
#[cfg(test)]
mod coinbase_tests;
