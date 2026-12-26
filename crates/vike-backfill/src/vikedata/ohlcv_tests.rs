use std::cell::RefCell;

use tempfile::TempDir;
use vike_data::{HistoryStore, SeriesId, TimestampRange};
use vike_marketdata::interval::BarInterval;
use vike_model::{SeriesOrigin, StoreKindId, Venue};

use super::*;
use crate::vikedata::VIKEDATA_BASE;

/// 2026-12-13T00:00:00Z, a UTC midnight.
const DAY: i64 = 1_797_120_000_000;
const HOUR: i64 = 3_600_000;
const VENUE: SeriesOrigin = SeriesOrigin::venue(Venue::Hyperliquid);

/// One candle as the wire spells it (the two fields this lane does not store included).
fn candle(ts: i64, close: f64) -> String {
    format!(
        r#"{{"ts":{ts},"open":100.0,"high":110.0,"low":90.0,"close":{close},"volume":2.5,"volume_usd":250.0,"n_trades":7}}"#
    )
}

/// A page as the wire spells it, the envelope's fields included.
fn page(candles: &[String]) -> String {
    format!(
        r#"{{"symbol":"BTC","market":"perp","dex":"HL","kind":"perp","interval":"1h","tz":"UTC","source":"1h fills rollup","candles":[{}]}}"#,
        candles.join(",")
    )
}

#[test]
fn the_url_names_the_coin_the_step_and_a_half_open_window_of_epoch_ms() {
    assert_eq!(
        ohlcv_url(VIKEDATA_BASE, "kBONK", "1h", DAY, DAY + 24 * HOUR),
        "https://data.vike.io/v1/hyperliquid/ohlcv?symbol=kBONK&interval=1h\
         &start=1797120000000&end=1797206400000&limit=5000"
    );
    assert_eq!(
        ohlcv_url("https://data.vike.io/v1/", "BTC", "4h", 0, 1),
        ohlcv_url("https://data.vike.io/v1", "BTC", "4h", 0, 1)
    );
}

/// A page decodes to bars stamped at their open, the wire's extra fields ignored.
#[test]
fn a_page_decodes_to_bars_at_their_open() {
    let bars = parse_page(
        &page(&[candle(DAY, 105.0), candle(DAY + HOUR, 106.0)]),
        "u",
        HOUR,
        DAY,
        DAY + 2 * HOUR,
    )
    .unwrap();
    assert_eq!(bars.len(), 2);
    assert_eq!((bars[0].timestamp, bars[0].close, bars[0].volume), (DAY, 105.0, 2.5));
    assert_eq!((bars[1].open, bars[1].high, bars[1].low), (100.0, 110.0, 90.0));
}

/// Each shape change is refused, never filed: a bar off the step's grid, outside the window asked for, out of
/// order, or with a price that is no positive number.
#[test]
fn a_candle_the_wire_should_not_send_is_refused() {
    for (body, why) in [
        (page(&[candle(DAY + 60_000, 1.0)]), "off the interval's grid"),
        (page(&[candle(DAY + 2 * HOUR, 1.0)]), "outside the window"),
        (page(&[candle(DAY - HOUR, 1.0)]), "outside the window"),
        (page(&[candle(DAY + HOUR, 1.0), candle(DAY, 1.0)]), "not after"),
        (page(&[candle(DAY, 0.0)]), "positive number"),
    ] {
        let err = parse_page(&body, "u", HOUR, DAY, DAY + 2 * HOUR).unwrap_err().to_string();
        assert!(err.contains(why), "{why}: {err}");
    }
}

/// The walk moves `start` one step past the last bar a FULL page held, and stops on the first short page; a
/// minute with no fill is just absent, never an error.
#[test]
fn the_walk_pages_on_full_pages_and_stops_on_a_short_one() {
    let step = 60_000;
    // Every minute but every tenth: the vendor sends no row for a minute without a fill.
    let all: Vec<i64> = (0..)
        .map(|i| DAY + i * step)
        .filter(|t| (t / step) % 10 != 3)
        .take(2 * OHLCV_LIMIT + 7)
        .collect();
    let asked = RefCell::new(Vec::new());
    let end = all[all.len() - 1] + step;
    let bars = walk_pages(
        |from, to| {
            asked.borrow_mut().push((from, to));
            let held: Vec<String> = all
                .iter()
                .filter(|t| **t >= from && **t < to)
                .take(OHLCV_LIMIT)
                .map(|t| candle(*t, 1.0))
                .collect();
            Ok(page(&held))
        },
        "u",
        step,
        DAY,
        end,
    )
    .unwrap();
    assert_eq!(bars.len(), all.len(), "every bar, once");
    assert!(bars.windows(2).all(|p| p[0].timestamp < p[1].timestamp));
    let asked = asked.into_inner();
    assert_eq!(asked.len(), 3, "two full pages and a short one: {asked:?}");
    assert_eq!(
        asked[1].0,
        bars[OHLCV_LIMIT - 1].timestamp + step,
        "the next page starts one step on"
    );
    assert!(asked.iter().all(|(_, to)| *to == end), "the end never moves");
}

/// A walk that cannot finish within its page ceiling is an error, never a short window written as a whole one.
#[test]
fn a_walk_that_never_ends_is_refused() {
    let step = 60_000;
    let err = walk_pages(
        |from, _| {
            Ok(page(
                &(0..OHLCV_LIMIT as i64).map(|i| candle(from + i * step, 1.0)).collect::<Vec<_>>(),
            ))
        },
        "u",
        step,
        DAY,
        i64::MAX,
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("pages"), "{err}");
}

/// The bars land in the MAIN series every backtest reads, under the kline ingest's window key; a re-run writes
/// nothing; a later window that overlaps writes only the bars that changed, the newest write every read answers.
#[test]
fn the_bars_land_in_the_main_series_once_and_a_corrected_bar_lands_again() {
    let dir = TempDir::new().unwrap();
    let hist = HistoryStoreDataFusion::open(dir.path()).unwrap();
    let bars = |hours: std::ops::Range<i64>, close: f64| {
        page(&hours.map(|h| candle(DAY + h * HOUR, close)).collect::<Vec<_>>())
    };
    let run = |base: &str, from: i64, to: i64| {
        backfill_ohlcv(
            &hist,
            "key",
            base,
            "BTC",
            "BTCUSDC.P",
            "1h",
            DAY + from * HOUR,
            DAY + to * HOUR,
        )
    };

    let base = crate::vikedata::serve_every_request(bars(0..24, 105.0));
    assert_eq!(run(&base, 0, 24).unwrap(), 24);
    assert_eq!(run(&base, 0, 24).unwrap(), 0, "a re-run over held bars writes nothing");

    let interval = BarInterval::from_word("1h").unwrap();
    let main = || hist.load_bars(VENUE, "BTCUSDC.P", interval, TimestampRange::all()).unwrap();
    assert_eq!(main().len(), 24);
    let id = SeriesId::per_symbol(StoreKindId::Bar, VENUE, "BTCUSDC.P", Some(interval));
    assert_eq!(
        hist.series_commits(&id).unwrap(),
        vec![format!("hyperliquid:BTCUSDC.P:1h:{DAY}-{}", DAY + 24 * HOUR - 1)],
        "the kline ingest's window key over the request, its end inclusive"
    );

    // The vendor corrects the last 12 hours; a later window over them writes those 12 and nothing else.
    let corrected = crate::vikedata::serve_every_request(bars(12..24, 107.0));
    assert_eq!(run(&corrected, 12, 24 + 1).unwrap(), 12, "only the bars that changed");
    let read = main();
    assert_eq!(read.len(), 24, "one bar per time");
    assert!(read[12..].iter().all(|b| b.close == 107.0), "a read answers the newest write");
    assert!(read[..12].iter().all(|b| b.close == 105.0));
}

/// A span is cut into chunks of [`CHUNK_PAGES`] full pages, adjacent and covering it exactly, so a long 1m load holds
/// one chunk at a time and a liquid coin's chunk is exactly that many requests.
#[test]
fn a_span_is_cut_into_adjacent_chunks_of_whole_pages() {
    let minute = 60_000;
    let chunk = minute * (OHLCV_LIMIT * CHUNK_PAGES) as i64;
    let start = DAY - 348 * 24 * HOUR;
    let spans = chunks(start, DAY, minute);
    assert_eq!(spans.first().map(|s| s.0), Some(start));
    assert_eq!(spans.last().map(|s| s.1), Some(DAY));
    assert!(spans.windows(2).all(|p| p[0].1 == p[1].0), "adjacent: {spans:?}");
    assert!(spans.iter().all(|(a, b)| b - a <= chunk && b > a));
    assert_eq!(spans.len(), 11, "348 days of 1m are 11 chunks of 50,000 minutes");
    assert_eq!(
        chunks(DAY, DAY + 24 * HOUR, HOUR),
        [(DAY, DAY + 24 * HOUR)],
        "a short span is one chunk"
    );
    assert!(chunks(DAY, DAY, HOUR).is_empty());
}

/// An empty answer is the vendor's answer to a coin it does not know, never "nothing new": refused, and an
/// interval the store cannot measure is refused before anything is asked.
#[test]
fn an_empty_answer_and_an_unmeasurable_step_are_refused() {
    let dir = TempDir::new().unwrap();
    let hist = HistoryStoreDataFusion::open(dir.path()).unwrap();
    let base = crate::vikedata::serve_every_request(page(&[]));
    let err = backfill_ohlcv(&hist, "key", &base, "KBONK", "KBONKUSDC.P", "1h", DAY, DAY + HOUR)
        .unwrap_err()
        .to_string();
    assert!(err.contains("case-sensitive"), "{err}");
    for interval in ["1w", "1M", "01h", "0m"] {
        let err = backfill_ohlcv(
            &hist,
            "key",
            "http://127.0.0.1:1/v1",
            "BTC",
            "BTCUSDC.P",
            interval,
            DAY,
            DAY + HOUR,
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("nothing was fetched"), "{interval}: {err}");
    }
}
