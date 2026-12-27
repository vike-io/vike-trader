//! data.vike.io's SETTLED Hyperliquid funding rates (`GET {base}/marketdata/perp/funding?exchange=hyperliquid`),
//! written through the one funding writer, `crate::funding_rate::backfill_funding_rate`: ONE rate per settlement
//! hour across windows, so an hour the series already holds (Hyperliquid's own `fundingHistory` fetch) is never
//! written again, and only the hours the series lacks land.
//!
//! # Why it may sit beside Hyperliquid's own rates (measured 2026-12-15)
//!
//! Over 2026-10-01 → 2026-12-14, BTC, ETH and MEME: 1,800 hours each on both sides, none missing on either,
//! every rate bit-identical to the one the CI box stored from `fundingHistory`. The vendor stores what the venue
//! settled, so a rate from here and one from the venue are the same row; what this source does NOT carry is the
//! premium and the mark (`mark_price` is null for Hyperliquid), and an hour it fills holds the rate alone.
//!
//! # The wire, and the two traps in it
//!
//! Rows come NEWEST first, `ts` in unix SECONDS, `rate` a fraction; a page holds at most [`FUNDING_LIMIT`] rows
//! (more, by the rest of its oldest second), and the next page is asked with `end` = the oldest `ts` held (`end` is
//! exclusive), until a page comes back short. Coverage starts 2026-04-09/10 08:00 UTC (GRAM 2026-07-02 10:00).
//!
//! * ⚠ **A symbol gathers Hyperliquid's HIP-3 markets on its base** (`xyz:NVDA`, `exchange` `hyperliquid` too), and
//!   those rows are an hourly MEAN of readings, not a settled rate. A row is kept only when its `venue_symbol` IS
//!   the coin asked for, so a HIP-3 market never lands in a perp's series. (`/v1/hyperliquid/funding-rates`, the
//!   HIP-3 means, is never read.)
//! * `kPEPE` is answered as `1000PEPE` (the same contract); the kept rows still say `venue_symbol: "kPEPE"`.

use serde::Deserialize;
use vike_data::source::{FundingRateSource, SourceError};
use vike_marketdata::FundingRatePoint;
use vike_store::HistoryStoreDataFusion;

use crate::error::CollectError;
use crate::refusals::RefusalBackfillVikedata;
use crate::vikedata::client::{encode_query_value, get_json};

/// The venue whose settled rates this reads, and the series venue they land under.
pub const FUNDING_VENUE: &str = "hyperliquid";

/// The rows one request asks for (the vendor's maximum).
pub const FUNDING_LIMIT: usize = 5_000;

/// The most pages one window may take (a page is about 200 days of one perp's hourly rates). An error when reached.
pub const MAX_FUNDING_PAGES: usize = 50;

/// One page of `/marketdata/perp/funding`, the fields read.
#[derive(Debug, Deserialize)]
struct FundingPage {
    funding: Vec<FundingRow>,
}

/// One settled print, verbatim wire shape (`rate_8h`, `apr`, `interval_h`, `recorded_at` are not stored).
#[derive(Debug, Deserialize)]
struct FundingRow {
    ts: i64,
    exchange: String,
    rate: f64,
    venue_symbol: String,
}

/// The page URL over `[start_secs, end_secs)`, newest first.
pub fn funding_url(base: &str, coin: &str, start_secs: i64, end_secs: i64) -> String {
    format!(
        "{}/marketdata/perp/funding?symbol={}&exchange={FUNDING_VENUE}&start={start_secs}&end={end_secs}\
         &limit={FUNDING_LIMIT}",
        base.trim_end_matches('/'),
        encode_query_value(coin),
    )
}

/// Decode one page: `(the rows the page held, the points of `coin`'s own perpetual among them)`. A kept row with a
/// rate that is not a finite number is refused: the response changed shape.
pub fn parse_page(
    body: &str,
    url: &str,
    coin: &str,
) -> Result<(usize, Vec<FundingRatePoint>), CollectError> {
    let page: FundingPage = serde_json::from_str(body).map_err(|e| {
        CollectError::Fetch(
            RefusalBackfillVikedata::DecodeFailed { url: url.to_string(), why: e.to_string() }
                .carried(),
        )
    })?;
    let held = page.funding.len();
    let mut points = Vec::new();
    for row in page.funding {
        if row.exchange != FUNDING_VENUE || row.venue_symbol != coin {
            continue;
        }
        if !row.rate.is_finite() {
            let refusal =
                RefusalBackfillVikedata::RateNotANumber { url: url.to_string(), ts: row.ts };
            return Err(CollectError::Fetch(refusal.carried()));
        }
        points.push(FundingRatePoint {
            timestamp_ms: row.ts * 1_000,
            rate: row.rate,
            premium: None,
            mark: None,
        });
    }
    Ok((held, points))
}

/// The backward page walk over `[start_secs, end_secs)`, over an injected fetcher (`fetch(end)` answers the page
/// ending before `end`), oldest first and each hour once on the way out. Stops on a short page or one that holds
/// nothing of `coin`'s; [`MAX_FUNDING_PAGES`] reached is an error.
pub fn walk_pages<F>(
    mut fetch: F,
    url_for_messages: &str,
    coin: &str,
    end_secs: i64,
) -> Result<Vec<FundingRatePoint>, CollectError>
where
    F: FnMut(i64) -> Result<String, CollectError>,
{
    let mut points: Vec<FundingRatePoint> = Vec::new();
    let mut end = end_secs;
    for _ in 0..MAX_FUNDING_PAGES {
        let (held, page) = parse_page(&fetch(end)?, url_for_messages, coin)?;
        let oldest = page.iter().map(|p| p.timestamp_ms / 1_000).min();
        points.extend(page);
        match oldest {
            Some(oldest) if held >= FUNDING_LIMIT && oldest < end => end = oldest,
            _ => {
                points.sort_by_key(|p| p.timestamp_ms);
                points.dedup_by_key(|p| p.timestamp_ms);
                return Ok(points);
            }
        }
    }
    let refusal = RefusalBackfillVikedata::PagesExceeded {
        url: url_for_messages.to_string(),
        pages: MAX_FUNDING_PAGES,
    };
    Err(CollectError::Fetch(refusal.carried()))
}

/// One coin's settled rates as a [`FundingRateSource`]: what `crate::funding_rate::backfill_funding_rate` is handed.
/// `coin` is Hyperliquid's own name (`kPEPE`); the store symbol the writer passes to [`FundingRateSource::fetch`] is
/// the caller's, already resolved, and not re-read here.
pub struct FundingRateSourceVikedata<'a> {
    pub api_key: &'a str,
    pub base: &'a str,
    pub coin: &'a str,
}

impl FundingRateSource for FundingRateSourceVikedata<'_> {
    fn venue(&self) -> &str {
        FUNDING_VENUE
    }

    /// `[start_ms, end_ms]` INCLUSIVE, as the trait reads it: the wire's exclusive `end` is the second after
    /// `end_ms`. A window with no settled rate of the coin at all is an ERROR, never a quiet zero: a perp settles
    /// every hour, so an empty answer is a coin the vendor does not cover, or its outage.
    fn fetch(
        &self,
        _symbol: &str,
        start_ms: i64,
        end_ms: i64,
    ) -> Result<Vec<FundingRatePoint>, SourceError> {
        let (start, end) = (start_ms.div_euclid(1_000), end_ms.div_euclid(1_000) + 1);
        let url = funding_url(self.base, self.coin, start, end);
        let points = walk_pages(
            |before| get_json(self.api_key, &funding_url(self.base, self.coin, start, before)),
            &url,
            self.coin,
            end,
        )
        .map_err(|e| match e {
            CollectError::Fetch(r) | CollectError::Refused(r) => SourceError::Fetch(r),
            other => SourceError::Fetch(other.to_string().into()),
        })?;
        if points.is_empty() {
            let refusal =
                RefusalBackfillVikedata::NoSettledRate { url, coin: self.coin.to_string() };
            return Err(SourceError::Fetch(refusal.carried()));
        }
        Ok(points)
    }
}

/// Write `coin`'s settled rates over `[start_ms, end_ms]` into `symbol`'s funding series, the hours it lacks only
/// (the module doc). Returns the rows written.
pub fn backfill_funding(
    hist: &HistoryStoreDataFusion,
    api_key: &str,
    base: &str,
    coin: &str,
    symbol: &str,
    start_ms: i64,
    end_ms: i64,
) -> Result<usize, CollectError> {
    let source = FundingRateSourceVikedata { api_key, base, coin };
    crate::funding_rate::backfill_funding_rate(hist, &source, symbol, start_ms, end_ms)
}

#[path = "funding_tests.rs"]
#[cfg(test)]
mod funding_tests;
