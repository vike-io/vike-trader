use std::cell::RefCell;

use tempfile::TempDir;
use vike_data::{HistoryStore, TimestampRange};
use vike_marketdata::PerpMetric;
use vike_model::{SeriesOrigin, Venue};

use super::*;
use crate::vikedata::VIKEDATA_BASE;

/// 2026-09-08T00:00:00Z in unix SECONDS, the wire's unit.
const DAY_SECS: i64 = 1_788_825_600;
const HOUR_SECS: i64 = 3_600;
const VENUE: SeriesOrigin = SeriesOrigin::venue(Venue::Hyperliquid);

/// One settled print as the wire spells it (the fields this lane does not store included).
fn row(ts: i64, venue_symbol: &str, rate: f64) -> String {
    format!(
        r#"{{"ts":{ts},"exchange":"hyperliquid","rate":{rate},"rate_8h":0.0,"apr":0.0,"mark_price":null,"interval_h":1,"venue_symbol":"{venue_symbol}","recorded_at":null}}"#
    )
}

/// A page, newest first as the wire sends it.
fn page(rows: &[String]) -> String {
    format!(r#"{{"symbol":"MEME","exchange":"hyperliquid","funding":[{}]}}"#, rows.join(","))
}

#[test]
fn the_url_names_the_coin_the_venue_and_a_half_open_window_of_seconds() {
    assert_eq!(
        funding_url(VIKEDATA_BASE, "kPEPE", DAY_SECS, DAY_SECS + 86_400),
        "https://data.vike.io/v1/marketdata/perp/funding?symbol=kPEPE&exchange=hyperliquid\
         &start=1788825600&end=1788912000&limit=5000"
    );
}

/// ⚠ A HIP-3 market on the same base (`xyz:MEME`, also `exchange: hyperliquid`, an hourly MEAN) and another venue's
/// row never land: only the coin's own perpetual. Seconds become milliseconds.
#[test]
fn only_the_coins_own_perpetual_is_kept() {
    let body = format!(
        r#"{{"funding":[{},{},{},{}]}}"#,
        row(DAY_SECS + HOUR_SECS, "MEME", 0.0000125),
        row(DAY_SECS + HOUR_SECS, "xyz:MEME", 0.5),
        row(DAY_SECS, "MEME", -0.00002),
        r#"{"ts":1788825600,"exchange":"binance","rate":0.0001,"venue_symbol":"MEMEUSDT"}"#,
    );
    let (held, points) = parse_page(&body, "u", "MEME").unwrap();
    assert_eq!(held, 4);
    assert_eq!(points.len(), 2);
    assert_eq!(
        (points[0].timestamp_ms, points[0].rate),
        ((DAY_SECS + HOUR_SECS) * 1_000, 0.0000125)
    );
    assert_eq!(
        (points[1].premium, points[1].mark),
        (None, None),
        "this source carries the rate alone"
    );
}

/// The walk goes BACK: each next page ends at the oldest second held, until a page comes back short; the points
/// come out oldest first, each hour once.
#[test]
fn the_walk_pages_backwards_and_answers_each_hour_once_oldest_first() {
    let hours = FUNDING_LIMIT as i64 + 10;
    let end = DAY_SECS + hours * HOUR_SECS;
    let asked = RefCell::new(Vec::new());
    let points = walk_pages(
        |before| {
            asked.borrow_mut().push(before);
            let rows: Vec<String> = (0..hours)
                .rev()
                .map(|h| DAY_SECS + h * HOUR_SECS)
                .filter(|ts| *ts < before)
                .take(FUNDING_LIMIT)
                .map(|ts| row(ts, "MEME", 0.0001))
                .collect();
            Ok(page(&rows))
        },
        "u",
        "MEME",
        end,
    )
    .unwrap();
    assert_eq!(points.len(), hours as usize);
    assert_eq!(points[0].timestamp_ms, DAY_SECS * 1_000, "oldest first");
    assert!(points.windows(2).all(|p| p[0].timestamp_ms < p[1].timestamp_ms), "each hour once");
    let asked = asked.into_inner();
    assert_eq!(
        asked,
        vec![end, DAY_SECS + 10 * HOUR_SECS],
        "the second page ends at the oldest held"
    );
}

/// The hole fill: only the hours the series lacks are written, through the one funding writer, and a re-run
/// writes nothing.
#[test]
fn only_the_hours_the_series_lacks_are_written_and_a_rerun_writes_nothing() {
    let dir = TempDir::new().unwrap();
    let hist = HistoryStoreDataFusion::open(dir.path()).unwrap();
    // The series already holds the first hour, as Hyperliquid's own fetch stored it (with its premium).
    let held = PerpMetric {
        ts: DAY_SECS * 1_000,
        funding_rate: Some(-0.00002),
        mark: None,
        premium: Some(0.0001),
        open_interest: None,
    };
    hist.append_perp_metrics(VENUE, "MEMEUSDC.P", &[held], Some("held")).unwrap();
    let rows: Vec<String> =
        (0..24).rev().map(|h| row(DAY_SECS + h * HOUR_SECS, "MEME", 0.0000125)).collect();
    let base = crate::vikedata::serve_every_request(page(&rows));
    let (start, end) = (DAY_SECS * 1_000, (DAY_SECS + 86_400) * 1_000 - 1);
    assert_eq!(
        backfill_funding(&hist, "key", &base, "MEME", "MEMEUSDC.P", start, end).unwrap(),
        23
    );
    assert_eq!(backfill_funding(&hist, "key", &base, "MEME", "MEMEUSDC.P", start, end).unwrap(), 0);
    let stored = hist.scan_perp_metrics(VENUE, "MEMEUSDC.P", TimestampRange::all()).unwrap();
    let first = stored.iter().find(|r| r.ts == DAY_SECS * 1_000).unwrap();
    assert_eq!(first.premium, Some(0.0001), "the held hour keeps its own row");
    assert_eq!(stored.iter().filter(|r| r.funding_rate.is_some()).count(), 24);
}

/// A window with no settled rate of the coin is an error, never a quiet zero.
#[test]
fn a_window_with_no_rate_is_refused() {
    let dir = TempDir::new().unwrap();
    let hist = HistoryStoreDataFusion::open(dir.path()).unwrap();
    let base = crate::vikedata::serve_every_request(page(&[row(DAY_SECS, "xyz:MEME", 0.5)]));
    let err = backfill_funding(
        &hist,
        "key",
        &base,
        "MEME",
        "MEMEUSDC.P",
        DAY_SECS * 1_000,
        DAY_SECS * 1_000,
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("no settled rate"), "{err}");
}
