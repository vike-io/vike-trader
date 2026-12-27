//! Coinbase's candles: a RECORDED answer parsed, the pages cut at the 300-bucket cap, and the days written into the
//! rate's lane over a real store (the forming day never, a held day never twice). No network.

use std::cell::RefCell;

use vike_data::{HistoryStore, TimestampRange};
use vike_marketdata::interval::{BarInterval, TimeUnit};
use vike_model::SeriesOrigin;

use super::*;

/// 2026-10-01, a UTC midnight.
const OCT_1: i64 = 20_727 * MS_PER_DAY;

/// Coinbase's answer, recorded on 2026-12-16, to
/// `GET https://api.exchange.coinbase.com/products/USDT-USD/candles?granularity=86400&start=2026-10-01T00:00:00Z&end=2026-10-08T00:00:00Z`:
/// eight buckets, newest first, both ends inclusive.
const RECORDED: &str = "[[1791417600,0.99908,0.99956,0.99948,0.99922,667197046.76],\
    [1791331200,0.99925,0.99994,0.99984,0.99948,650487210.72],\
    [1791244800,0.99963,1.00001,0.99987,0.99984,75145694.53],\
    [1791158400,0.99958,1,0.99983,0.99987,76776710.28],\
    [1791072000,0.99975,0.99993,0.99983,0.99984,17311714.58],\
    [1790985600,0.99971,0.99986,0.99976,0.99982,22204071.32],\
    [1790899200,0.99954,0.99996,0.99965,0.99978,83339573.44],\
    [1790812800,0.99914,0.99977,0.99937,0.99965,95333565.49]]";

const BASE: &str = "https://cb.test";

fn one_day() -> BarInterval {
    BarInterval::Time { count: 1, unit: TimeUnit::Day }
}

/// The rate's lane as the backtest reads it, over `[from, to]`.
fn stored(hist: &HistoryStoreDataFusion, from: i64, to: i64) -> Vec<Bar> {
    let lane = rate_lane().unwrap();
    let range = TimestampRange::of(from, to);
    let origin = SeriesOrigin::venue(Venue::Binance);
    hist.load_bars_sourced_capped(origin, lane.lane(), RATE_SYMBOL, one_day(), range, None).unwrap()
}

/// A `get` answering every URL with `body`, recording the URLs asked.
fn answering(
    body: &'static str,
    asked: &RefCell<Vec<String>>,
) -> impl FnMut(&str) -> Result<String, CollectError> {
    move |url: &str| {
        asked.borrow_mut().push(url.to_string());
        Ok(body.to_string())
    }
}

#[test]
fn a_recorded_answer_is_read_oldest_first_with_its_fields_in_coinbases_order() {
    let bars = parse_candles(RECORDED).unwrap();
    assert_eq!(bars.len(), 8);
    assert!(bars.windows(2).all(|w| w[1].timestamp - w[0].timestamp == MS_PER_DAY));
    assert_eq!(bars[0].timestamp, OCT_1, "the bucket's START, seconds to ms, a UTC midnight");
    let newest = &bars[7];
    assert_eq!(newest.timestamp, OCT_1 + 7 * MS_PER_DAY);
    let fields = (newest.low, newest.high, newest.open, newest.close, newest.volume);
    assert_eq!(fields, (0.99908, 0.99956, 0.99948, 0.99922, 667_197_046.76));
    assert!(parse_candles("[]").unwrap().is_empty());
    for body in ["{\"message\":\"x\"}", "[[1790812800,1,1,1]]", "[[\"t\",1,1,1,1,1]]", "nope"] {
        assert!(parse_candles(body).is_err(), "{body}");
    }
}

/// The request names the product, a day's granularity and both days in epoch seconds.
#[test]
fn the_request_is_coinbases_candles_of_the_pair() {
    assert_eq!(
        candles_url(BASE, OCT_1, OCT_1 + 7 * MS_PER_DAY),
        "https://cb.test/products/USDT-USD/candles?granularity=86400&start=1790812800&end=1791417600"
    );
}

/// The one pair at `1d` with no market, and nothing else, refused before any fetch.
#[test]
fn every_other_ask_is_refused_before_any_fetch() {
    assert!(refuse_ask(None, PRODUCT, INTERVAL).is_ok());
    let refused = |market, symbol, interval| match refuse_ask(market, symbol, interval) {
        Err(CollectError::Refused(why)) => why.rendered(),
        other => panic!("{other:?}"),
    };
    assert!(refused(Some("x"), PRODUCT, INTERVAL).contains("backfill.vendor.market.unknown"));
    assert!(refused(None, "BTC-USD", INTERVAL).contains("backfill.vendor.symbol.invalid"));
    assert!(refused(None, PRODUCT, "1h").contains("backfill.vendor.interval.unknown"));
    assert!(refused(None, PRODUCT, "funding").contains("backfill.vendor.interval.unknown"));
}

/// **The days land in the rate's lane, the forming day never, a held day never twice**: the recorded answer holds
/// Oct 1 to Oct 8, asked on Oct 8 at noon, so Oct 8 (still trading) is dropped; Oct 1, already imported, keeps its
/// row; a second run writes nothing.
#[test]
fn the_ended_days_the_lane_lacks_land_in_it_once() {
    let dir = tempfile::tempdir().unwrap();
    let hist = HistoryStoreDataFusion::open(dir.path().join("hist")).unwrap();
    let now = OCT_1 + 7 * MS_PER_DAY + 12 * 3_600_000;
    let held = Bar::ohlcv(OCT_1, 1.0, 1.0, 1.0, 1.0, 0.0);
    let mut import = ArchiveImport::open(&hist, rate_lane().unwrap(), &[], now).unwrap();
    let first = held.clone();
    import.import_day(OCT_1, move || Ok(vec![first])).unwrap();
    drop(import);

    let asked = RefCell::new(Vec::new());
    let run = |window| {
        let mut get = answering(RECORDED, &asked);
        let ask = (None, PRODUCT, INTERVAL);
        backfill_with(&hist, BASE, ask, window, (now, Duration::ZERO), &|| false, &mut get)
    };
    assert_eq!(run((OCT_1, now)).unwrap(), 6, "Oct 2 to Oct 7");
    assert_eq!(*asked.borrow(), [candles_url(BASE, OCT_1, OCT_1 + 6 * MS_PER_DAY)]);
    let rows = stored(&hist, OCT_1, OCT_1 + 8 * MS_PER_DAY);
    let recorded = parse_candles(RECORDED).unwrap();
    assert_eq!(rows.len(), 7);
    assert_eq!(rows[0], held, "a held day keeps its row");
    assert_eq!(rows[1..], recorded[1..7], "the bars as Coinbase stated them");
    assert_eq!(run((OCT_1, now)).unwrap(), 0, "a repeat writes nothing");
    assert_eq!(stored(&hist, OCT_1, OCT_1 + 8 * MS_PER_DAY).len(), 7);
    let today = now - 12 * 3_600_000;
    assert_eq!(run((today, now)).unwrap(), 0, "the day still trading is not asked");
    assert_eq!(asked.borrow().len(), 2, "nothing to ask: no request");
}

/// **A window past 300 days is cut into pages of at most 300 buckets**, each page's days kept, and a stop asked
/// between two pages keeps what the first wrote.
#[test]
fn the_pages_stop_at_coinbases_cap() {
    let dir = tempfile::tempdir().unwrap();
    let hist = HistoryStoreDataFusion::open(dir.path().join("hist")).unwrap();
    let last = OCT_1 + 300 * MS_PER_DAY;
    let now = last + 2 * MS_PER_DAY;
    let asked = RefCell::new(Vec::new());
    // Each page answers its first day, and a bucket before it that the page drops.
    let mut get = |url: &str| -> Result<String, CollectError> {
        asked.borrow_mut().push(url.to_string());
        let start: i64 =
            url.split("start=").nth(1).and_then(|s| s.split('&').next()).unwrap().parse().unwrap();
        Ok(format!("[[{start},1,1,1,1,1],[{},2,2,2,2,2]]", start - 86_400))
    };
    let ask = (None, PRODUCT, INTERVAL);
    let window = (OCT_1, last);
    let written =
        backfill_with(&hist, BASE, ask, window, (now, Duration::ZERO), &|| false, &mut get);
    assert_eq!(written.unwrap(), 2);
    let second = OCT_1 + 300 * MS_PER_DAY;
    let pages =
        [candles_url(BASE, OCT_1, OCT_1 + 299 * MS_PER_DAY), candles_url(BASE, second, last)];
    assert_eq!(*asked.borrow(), pages);
    let rows = stored(&hist, OCT_1 - MS_PER_DAY, last);
    assert_eq!(rows.iter().map(|b| b.timestamp).collect::<Vec<_>>(), [OCT_1, second]);

    let dir = tempfile::tempdir().unwrap();
    let hist = HistoryStoreDataFusion::open(dir.path().join("hist")).unwrap();
    asked.borrow_mut().clear();
    let stopped =
        backfill_with(&hist, BASE, ask, window, (now, Duration::ZERO), &|| true, &mut get);
    match stopped {
        Err(CollectError::Stopped(why)) => {
            assert!(why.contains("backfill.vendor.stopped"), "{why}")
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(asked.borrow().len(), 1, "stopped between the two pages");
    assert_eq!(stored(&hist, OCT_1, last).len(), 1, "the first page stays stored");
}
