//! data.vike.io's Hyperliquid BARS (`GET {base}/hyperliquid/ohlcv`) into the store's MAIN series,
//! `kind=bar/venue=hyperliquid/symbol=BTCUSDC.P/interval=1h`, the one every backtest and chart reads.
//!
//! # ⚠ ONE source per series: data.vike.io is THE source of Hyperliquid's bars (owner, 2026-12-15)
//!
//! The vendor builds these bars from its node's FILLS, and they are not Hyperliquid's API candles (measured
//! 2026-12-15 over BTC and ETH, 1h and 4h, 2026-09-01 → 2026-12-14: the bar times agree, every one, but about 4% of
//! BTC's 1h lows are lower here and 3% of its highs higher, opens and closes differ in about 7% of bars, and the
//! volume agrees only up to its summation order). The store dedups by commit key and never by row and a read
//! answers the NEWEST write, so a series fed by both would flip between them with whichever ran last. The owner's
//! answer: the Hyperliquid API series are deleted before the first load, and this is the series' one writer from
//! then on. A `data history fetch hyperliquid:…` of a window this lane wrote finds its key spent and writes nothing.
//!
//! # The wire
//!
//! `symbol` is Hyperliquid's own coin, CASE-SENSITIVE: `kBONK` answers and `KBONK` answers `200` with no candle at
//! all, which is why a caller names the coin a kept row carries and [`backfill_ohlcv`] refuses a window that comes
//! back empty. `start` is inclusive and `end` EXCLUSIVE, both epoch ms; a page holds at most [`OHLCV_LIMIT`]
//! candles, ascending, each stamped at its OPEN (the store's convention), and carries no cursor: the next page
//! starts one step after the last bar held, and a page shorter than the limit is the last. A minute with no fill
//! has NO row (MEME's 1m: 389 of 1440 minutes on 2026-12-13), so a gap is no error. The bar still forming is served
//! at the right edge; the windows asked for are whole complete UTC days, and [`crate::klines`]' `drop_forming_tail`
//! guards the rest. Two GETs of one window 20 minutes apart answered bit-identical bars, so an exact compare is
//! sound. The vendor's history starts 2026-01-01.
//!
//! # What is written, and how much is asked
//!
//! Through the kline ingest's own path (`crate::klines`' `ingest_klines`): only the bars the series lacks or that
//! changed (`drop_stored_bars`), under that ingest's window key, so a re-run over held bars writes nothing and two
//! windows that overlap write each bar once. A span is walked in CHUNKS of [`CHUNK_PAGES`] full pages
//! (50,000 bars: about 35 days of 1m, years of 1h), each fetched, judged and written before the next, so a run's
//! memory is one chunk's and a long first load keeps what it wrote if it stops half way. A chunk of a liquid coin's
//! 1m is exactly [`CHUNK_PAGES`] requests (the last page ends on the chunk's edge and asks for no other); a thin
//! coin's rows cover more minutes a page, so it asks fewer. A year of 1m is about 105 requests a coin.

use serde::Deserialize;
use vike_marketdata::Bar;
use vike_store::HistoryStoreDataFusion;

use crate::error::CollectError;
use crate::refusals::RefusalBackfillVikedata;
use crate::vikedata::client::{encode_query_value, get_json};

/// The venue word data.vike.io's bars are Hyperliquid's under (`/v1/hyperliquid/ohlcv`).
pub const OHLCV_VENUE: &str = "hyperliquid";

/// The most candles one request answers (the vendor clamps `limit` here).
pub const OHLCV_LIMIT: usize = 5_000;

/// The full pages one chunk of a span holds: the unit [`backfill_ohlcv`] fetches, judges and writes at once.
pub const CHUNK_PAGES: usize = 10;

/// The most pages one chunk's walk may take, twice what a chunk can hold. BOUNDED against a metered endpoint, and an
/// error when reached, never a short chunk written as a whole one.
pub const MAX_OHLCV_PAGES: usize = 2 * CHUNK_PAGES;

/// One page of `/ohlcv`, the fields read.
#[derive(Debug, Deserialize)]
struct OhlcvPage {
    candles: Vec<Candle>,
}

/// One candle, verbatim wire shape (`volume_usd` and `n_trades` are not stored).
#[derive(Debug, Deserialize)]
struct Candle {
    ts: i64,
    open: f64,
    high: f64,
    low: f64,
    close: f64,
    volume: f64,
}

/// The page URL: `{base}/hyperliquid/ohlcv?symbol=..&interval=..&start=..&end=..&limit=5000`, the window half-open.
pub fn ohlcv_url(base: &str, coin: &str, interval: &str, start_ms: i64, end_ms: i64) -> String {
    format!(
        "{}/hyperliquid/ohlcv?symbol={}&interval={}&start={start_ms}&end={end_ms}&limit={OHLCV_LIMIT}",
        base.trim_end_matches('/'),
        encode_query_value(coin),
        encode_query_value(interval),
    )
}

/// Decode one page into bars. A candle off the `step_ms` grid, out of order, outside `[start_ms, end_ms)` or with a
/// price that is not a positive finite number is REFUSED: each means the response changed shape, and a bar filed
/// at the wrong time is a bar every later read trusts.
pub fn parse_page(
    body: &str,
    url: &str,
    step_ms: i64,
    start_ms: i64,
    end_ms: i64,
) -> Result<Vec<Bar>, CollectError> {
    let page: OhlcvPage = serde_json::from_str(body).map_err(|e| {
        CollectError::Fetch(
            RefusalBackfillVikedata::DecodeFailed { url: url.to_string(), why: e.to_string() }
                .carried(),
        )
    })?;
    let mut out: Vec<Bar> = Vec::with_capacity(page.candles.len());
    for c in page.candles {
        let refuse = |why: &'static str| {
            CollectError::Fetch(
                RefusalBackfillVikedata::CandleRefused { url: url.to_string(), ts: c.ts, why }
                    .carried(),
            )
        };
        if c.ts.rem_euclid(step_ms) != 0 {
            return Err(refuse("is off the interval's grid"));
        }
        if c.ts < start_ms || c.ts >= end_ms {
            return Err(refuse("is outside the window asked for"));
        }
        if out.last().is_some_and(|b| b.timestamp >= c.ts) {
            return Err(refuse("is not after the one before it"));
        }
        let prices = [c.open, c.high, c.low, c.close];
        if prices.iter().any(|p| !p.is_finite() || *p <= 0.0) || !c.volume.is_finite() {
            return Err(refuse("carries a price that is not a positive number"));
        }
        out.push(Bar::ohlcv(c.ts, c.open, c.high, c.low, c.close, c.volume));
    }
    Ok(out)
}

/// The page walk over `[start_ms, end_ms)`, over an injected page fetcher (`fetch(start, end)` answers one page's
/// body), so the paging is tested without a socket. Stops on a page shorter than [`OHLCV_LIMIT`] or once the next
/// start reaches `end_ms`; [`MAX_OHLCV_PAGES`] reached is an error.
pub fn walk_pages<F>(
    mut fetch: F,
    url_for_messages: &str,
    step_ms: i64,
    start_ms: i64,
    end_ms: i64,
) -> Result<Vec<Bar>, CollectError>
where
    F: FnMut(i64, i64) -> Result<String, CollectError>,
{
    let mut bars: Vec<Bar> = Vec::new();
    let mut from = start_ms;
    for _ in 0..MAX_OHLCV_PAGES {
        let page = parse_page(&fetch(from, end_ms)?, url_for_messages, step_ms, from, end_ms)?;
        let full = page.len() >= OHLCV_LIMIT;
        bars.extend(page);
        match bars.last() {
            Some(last) if full && last.timestamp + step_ms < end_ms => {
                from = last.timestamp + step_ms
            }
            _ => return Ok(bars),
        }
    }
    let refusal = RefusalBackfillVikedata::PagesExceeded {
        url: url_for_messages.to_string(),
        pages: MAX_OHLCV_PAGES,
    };
    Err(CollectError::Fetch(refusal.carried()))
}

/// `[start_ms, end_ms)` cut into adjacent half-open chunks of [`CHUNK_PAGES`] full pages of `step_ms` bars each, the
/// last one shorter.
fn chunks(start_ms: i64, end_ms: i64, step_ms: i64) -> Vec<(i64, i64)> {
    let width = step_ms * (OHLCV_LIMIT * CHUNK_PAGES) as i64;
    let mut out = Vec::new();
    let mut c0 = start_ms;
    while c0 < end_ms {
        let c1 = (c0 + width).min(end_ms);
        out.push((c0, c1));
        c0 = c1;
    }
    out
}

/// Fetch `coin`'s `interval` bars over `[start_ms, end_ms)` and write the ones `symbol`'s series lacks or that changed
/// (the module doc), one CHUNK of at most [`CHUNK_PAGES`] full pages at a time. Returns the bars written.
///
/// `coin` is Hyperliquid's own name, the one the request carries (`kBONK`); `symbol` the instrument's STORE name the
/// series is kept under (`KBONKUSDC.P`). An interval `vike_marketdata::interval::measures_bar_step` answers false
/// for, or one no canonical step names, is refused before anything is fetched, as the kline ingest refuses it. A
/// SPAN that answers no candle at all is an ERROR, never a quiet zero (a coin the vendor does not cover, or its
/// outage); a chunk of it that answers none is a coin not listed yet, and only a chunk.
pub fn backfill_ohlcv(
    hist: &HistoryStoreDataFusion,
    api_key: &str,
    base: &str,
    coin: &str,
    symbol: &str,
    interval: &str,
    start_ms: i64,
    end_ms: i64,
) -> Result<usize, CollectError> {
    let step_ms = match vike_marketdata::interval::canonical_bar_step_ms(interval) {
        Some(step) if vike_marketdata::interval::measures_bar_step(interval) => step,
        _ => {
            let refusal =
                RefusalBackfillVikedata::IntervalUnmeasured { interval: interval.to_string() };
            return Err(CollectError::Refused(refusal.carried()));
        }
    };
    let url = ohlcv_url(base, coin, interval, start_ms, end_ms);
    let (mut fetched, mut written) = (0usize, 0usize);
    for (c0, c1) in chunks(start_ms, end_ms, step_ms) {
        // The kline ingest's own path: its interval refusals, the still-forming tail, the bars the series already
        // holds dropped (`crate::klines`' `drop_stored_bars`), and its window key over the chunk, INCLUSIVE ends.
        written += crate::klines::ingest_klines(
            hist,
            OHLCV_VENUE,
            symbol,
            interval,
            c0,
            c1 - 1,
            |_, _, from, to| {
                let bars = walk_pages(
                    |a, b| get_json(api_key, &ohlcv_url(base, coin, interval, a, b)),
                    &url,
                    step_ms,
                    from,
                    to + 1,
                )?;
                fetched += bars.len();
                Ok(bars)
            },
        )?;
    }
    if fetched == 0 {
        return Err(CollectError::Fetch(RefusalBackfillVikedata::NoCandle { url }.carried()));
    }
    Ok(written)
}

#[path = "ohlcv_tests.rs"]
#[cfg(test)]
mod ohlcv_tests;
