//! `HistoryStore::load_bars_head` on the real DataFusion backend: the override must answer a COMPLETE
//! PREFIX of `load_bars` holding AT LEAST `n` rows unless it is the whole range — and must answer it
//! without reading the rest of the range.
//!
//! # Why this file exists
//!
//! The data daemon's `LoadBars` verb answered a capped request by loading the client's whole range
//! and cutting the reply afterwards, so a 10,000-row page of a series holding tens of millions of
//! bars cost the series (`docs/superpowers/specs/2026-10-01-loadbars-bounded-read-design.md`).
//! `HistoryStore::load_bars_head` is the read that lets it stop early, and this file holds the
//! backend's answer to the two things that make it safe to answer from:
//!
//! 1. **It meets the contract.** [`assert_head_contract`] judges the override against the store's
//!    own `load_bars` for the same arguments, over a grid of `n` and of ranges on a series built to
//!    be awkward: several UTC days, a re-fetched part overlapping one of them, a timestamp stored
//!    twice inside one part and several across two, and ranges that start in the MIDDLE of a part.
//!    That last shape is the one the weaker `_capped` contract fails — a block selected by its
//!    parts' total rows can hold a handful of rows of the range while the range goes on — so a
//!    head that stopped after one block passes every tidy range and fails there. A timestamp stored
//!    more than once is READ once, the newest write's, so a block that took one copy and left the
//!    other would answer the older bar: the grid catches that too. It runs again after compaction,
//!    which keeps the one row per timestamp the reads answered.
//! 2. **It is NOT a read of the whole range.** [`a_head_never_opens_a_part_past_the_one_that_completed_it`]
//!    replaces the LAST day's part with garbage: `load_bars` over the range now fails, and a head
//!    that the earlier days can fill still answers. Rows alone cannot tell a bounded read from a
//!    load that truncates afterwards — they return the same rows — but a store that cannot be
//!    loaded whole can. [`a_head_of_nothing_reads_nothing`] is the same proof for `n == 0`.

use std::path::{Path, PathBuf};

use vike_data::{HistoryStore, TimestampRange};
use vike_marketdata::Bar;
use vike_marketdata::interval::{BarInterval, TimeUnit};
use vike_model::{SeriesOrigin, StoreKindId, Venue};
use vike_store::{CompactionConfig, HistoryStoreDataFusion};

use crate::common::{DAY_MS, HOUR_MS, open, ranges};

const VENUE: SeriesOrigin = SeriesOrigin::venue(Venue::Oanda);
const SYMBOL: &str = "HEAD_USD";
const INTERVAL: BarInterval = BarInterval::Time { count: 1, unit: TimeUnit::Minute };

fn bar(ts: i64, close: f64) -> Bar {
    Bar::ohlcv(ts, close - 1.0, close + 1.0, close - 2.0, close, 7.0)
}

/// Rows of each day's own part: one bar every two hours.
const PER_DAY: i64 = 12;

/// The awkward series, as parts:
///
/// * days 0..=3, one part each, `PER_DAY` bars every two hours (`close` = hour + 100 · day);
/// * day 1 RE-FETCHED over 06:00..=16:00 under a second key — a second part of the same date whose
///   span sits INSIDE the first one's, every one of its six timestamps stored a second time with a
///   different `close`, so the ORDER of a timestamp's rows is observable;
/// * day 2's own batch carrying 04:00 twice, so one part holds a timestamp twice from the start.
///
/// 55 rows STORED in all (48 + 6 + 1), and 48 READ: one per timestamp, the newest write's.
fn plant(store: &HistoryStoreDataFusion) -> usize {
    for day in 0..4i64 {
        let mut bars: Vec<Bar> = (0..PER_DAY)
            .map(|k| bar(day * DAY_MS + 2 * k * HOUR_MS, (2 * k + 100 * day) as f64))
            .collect();
        if day == 2 {
            bars.push(bar(2 * DAY_MS + 4 * HOUR_MS, 999.0));
        }
        store.append_bars(VENUE, SYMBOL, INTERVAL, &bars, Some(&format!("day{day}"))).unwrap();
    }
    let refetch: Vec<Bar> =
        (3..=8i64).map(|k| bar(DAY_MS + 2 * k * HOUR_MS, (2 * k + 100) as f64 + 0.5)).collect();
    store.append_bars(VENUE, SYMBOL, INTERVAL, &refetch, Some("day1-refetch")).unwrap();
    let all = store.load_bars(VENUE, SYMBOL, INTERVAL, TimestampRange::all()).unwrap();
    assert_eq!(all.len(), 48, "the fixture must hold what its doc says, or the grid proves less");
    all.len()
}

/// The contract, judged against the same store's own `load_bars` for the same arguments. Written out
/// here rather than taken from any production helper, so a defect in the override cannot be
/// repeated in the thing that judges it; `src/test_support_tests.rs` carries the default-build twin,
/// and the two judge the same three things.
fn assert_head_contract(
    store: &HistoryStoreDataFusion,
    range: TimestampRange,
    n: usize,
) -> Vec<Bar> {
    let full = store.load_bars(VENUE, SYMBOL, INTERVAL, range).unwrap();
    let head = store.load_bars_head(VENUE, SYMBOL, INTERVAL, range, n).unwrap();
    judge(&head, &full, range, n);
    head
}

/// [`assert_head_contract`]'s three judgements, against an already-loaded `full`.
fn judge(head: &[Bar], full: &[Bar], range: TimestampRange, n: usize) {
    let at = format!("range {range:?}, n {n}");
    assert!(head.len() <= full.len(), "{at}: a head cannot hold rows the range does not");
    assert_eq!(head, &full[..head.len()], "{at}: a PREFIX of load_bars, rows and order alike");
    if let (Some(last), Some(next)) = (head.last(), full.get(head.len())) {
        assert!(
            next.timestamp > last.timestamp,
            "{at}: COMPLETE — the cut split ts {}, so a caller continuing past it loses rows",
            last.timestamp
        );
    }
    assert!(
        head.len() >= n || head.len() == full.len(),
        "{at}: AT LEAST n — {} rows of {} while the range goes on",
        head.len(),
        full.len()
    );
}

const NS: [usize; 19] =
    [0, 1, 2, 3, 5, 7, 11, 12, 13, 17, 20, 24, 30, 43, 54, 55, 56, 100, usize::MAX];

/// Every `n` over every range, each head judged by [`judge`] against ONE `load_bars` of its range.
///
/// The oracle is read once per RANGE, not once per `(range, n)`: it depends on the range alone, the
/// store is not written between the reads, and [`assert_head_contract`] re-reading it for each of
/// the [`NS`] was half of this grid's DataFusion queries for no extra judgement — every head is
/// still compared with a whole read of its own range, by the same three assertions.
/// `crates/vike-store/tests/reads/research_head.rs`'s `grid` has always been shaped this way.
fn grid(store: &HistoryStoreDataFusion) {
    for range in ranges() {
        let full = store.load_bars(VENUE, SYMBOL, INTERVAL, range).unwrap();
        for n in NS {
            let head = store.load_bars_head(VENUE, SYMBOL, INTERVAL, range, n).unwrap();
            judge(&head, &full, range, n);
        }
    }
}

#[test]
fn an_unknown_series_has_an_empty_head() {
    let (_dir, store) = open();
    for n in [0, 1, 100] {
        assert!(
            store
                .load_bars_head(VENUE, SYMBOL, INTERVAL, TimestampRange::all(), n)
                .unwrap()
                .is_empty()
        );
    }
}

#[test]
fn the_head_meets_the_contract_over_every_range_and_n() {
    let (_dir, store) = open();
    plant(&store);
    grid(&store);
}

/// The shapes the grid covers, pinned in ABSOLUTE numbers too, so an override and an oracle that
/// were wrong the same way would still fail.
#[test]
fn the_head_is_the_shape_the_contract_names() {
    let (_dir, store) = open();
    plant(&store);
    let h = HOUR_MS;

    // A range starting in the middle of day 0's part: the first block holds two rows of it, and the
    // head must go on to day 1 rather than answer two of the five asked for. Day 1's own part and
    // its re-fetch overlap, so they are read together and every one of day 1's 12 times comes along.
    let head = assert_head_contract(&store, TimestampRange { start: Some(20 * h), end: None }, 5);
    assert_eq!(head.len(), 2 + 12, "two of day 0, then all of day 1 (one block, two parts)");
    assert_eq!(head.first().map(|b| b.timestamp), Some(20 * h));
    assert_eq!(head.last().map(|b| b.timestamp), Some(DAY_MS + 22 * h));

    // A timestamp stored twice across the two day-1 parts comes back ONCE, the re-fetch's: it was
    // written after the day's own part, though that part starts earlier.
    let at_8h: Vec<f64> =
        head.iter().filter(|b| b.timestamp == DAY_MS + 8 * h).map(|b| b.close).collect();
    assert_eq!(at_8h, vec![108.5], "one row of a re-fetched ts, the newer write's");

    // A head of one starting ON the twice-stored ts of day 2 answers it once, with the LATER row of
    // the batch that carried it twice.
    let head = assert_head_contract(
        &store,
        TimestampRange { start: Some(2 * DAY_MS + 4 * h), end: None },
        1,
    );
    assert_eq!(head[0].timestamp, 2 * DAY_MS + 4 * h);
    assert_eq!(head[0].close, 999.0, "the later row of one batch is the newer write");
    assert!(head.windows(2).all(|w| w[0].timestamp < w[1].timestamp), "one row per ts: {head:?}");

    // An n wider than the range answers the whole range, and says so by being short of n.
    let head = assert_head_contract(&store, TimestampRange::all(), 100);
    assert_eq!(head.len(), 48);

    // n == 0 asks for nothing and gets nothing.
    assert!(assert_head_contract(&store, TimestampRange::all(), 0).is_empty());
}

/// Maintenance merges day 1's two parts into one, keeping the one row per timestamp every read
/// answered and dropping the six older copies.
#[test]
fn the_contract_survives_compaction() {
    let (_dir, store) = open();
    plant(&store);
    let whole = store.load_bars(VENUE, SYMBOL, INTERVAL, TimestampRange::all()).unwrap();

    let config = CompactionConfig { target_bytes: 1 << 20, min_parts: 2, ..Default::default() };
    let report = store
        .compact_series(
            StoreKindId::Bar,
            VENUE.word(),
            SYMBOL,
            Some(INTERVAL.word().as_str()),
            &config,
        )
        .unwrap();
    assert_eq!(report.parts_merged, 2, "day 1's two parts must merge, or this proves nothing");
    assert_eq!(report.rows_superseded, 6, "the six older copies of the re-fetched times");
    assert_eq!(
        store.load_bars(VENUE, SYMBOL, INTERVAL, TimestampRange::all()).unwrap(),
        whole,
        "control: compaction changes no answer"
    );

    grid(&store);
}

/// The one observable difference between a head read and a load that truncates afterwards: the
/// head never opens a part past the block that completed its count.
///
/// The LAST day's part is replaced, in place and under the same name, by bytes that are not Parquet
/// at all. A whole-range `load_bars` cannot survive it — the control below proves that — so a head
/// that the first three days can fill must answer without having opened it, and a head that needs
/// the fourth day must fail, which proves the part IS read when the count reaches it.
#[test]
fn a_head_never_opens_a_part_past_the_one_that_completed_it() {
    let (dir, store) = open();
    plant(&store);
    // Snapshot every judged range BEFORE the part is spoiled: the oracle has to stay readable.
    let fulls: Vec<(TimestampRange, Vec<Bar>)> = ranges()
        .into_iter()
        .map(|r| (r, store.load_bars(VENUE, SYMBOL, INTERVAL, r).unwrap()))
        .collect();

    spoil(&last_day_part(dir.path()));

    assert!(
        store.load_bars(VENUE, SYMBOL, INTERVAL, TimestampRange::all()).is_err(),
        "control: the spoiled part must defeat a whole-range read, or nothing below proves a bound"
    );
    // Days 0..=2 hold 12 + 18 + 13 = 43 rows and READ as 12 + 12 + 12 = 36 bars: any n up to that is
    // answered from them alone.
    let full = &fulls[0].1;
    for n in [1, 5, 12, 13, 24, 25, 36] {
        let head = store
            .load_bars_head(VENUE, SYMBOL, INTERVAL, TimestampRange::all(), n)
            .unwrap_or_else(|e| panic!("n {n}: a head the first three days fill must answer: {e}"));
        judge(&head, full, TimestampRange::all(), n);
        assert!(head.iter().all(|b| b.timestamp < 3 * DAY_MS), "n {n}: no row of the spoiled day");
    }
    // ...and starting in the middle of day 0, which takes more than one block to fill.
    let mid = TimestampRange { start: Some(20 * HOUR_MS), end: None };
    let mid_full = &fulls[1].1;
    assert_eq!(fulls[1].0, mid);
    let head = store.load_bars_head(VENUE, SYMBOL, INTERVAL, mid, 25).unwrap();
    judge(&head, mid_full, mid, 25);

    assert!(
        store.load_bars_head(VENUE, SYMBOL, INTERVAL, TimestampRange::all(), 37).is_err(),
        "control: a head that NEEDS the fourth day must read it — the bound is the count, not a \
         fixed set of parts"
    );
}

/// `n == 0` answers empty WITHOUT reading: the FIRST part is spoiled, and a head of nothing still
/// answers, while a head of one fails on it.
#[test]
fn a_head_of_nothing_reads_nothing() {
    let (dir, store) = open();
    plant(&store);
    spoil(&day_parts(dir.path(), "date=1970-01-01").pop().unwrap());
    assert!(
        store.load_bars_head(VENUE, SYMBOL, INTERVAL, TimestampRange::all(), 1).is_err(),
        "control: a head of one must read the spoiled first part"
    );
    assert!(
        store.load_bars_head(VENUE, SYMBOL, INTERVAL, TimestampRange::all(), 0).unwrap().is_empty(),
        "a zero budget is NO budget to the block selector, so n == 0 must stop before it"
    );
}

fn series_dir(root: &Path) -> PathBuf {
    root.join("kind=bar")
        .join(format!("venue={VENUE}"))
        .join(format!("symbol={SYMBOL}"))
        .join(format!("interval={INTERVAL}"))
}

/// The sealed `*.parquet` parts under one `date=` directory of the series.
fn day_parts(root: &Path, date_dir: &str) -> Vec<PathBuf> {
    let day = series_dir(root).join(date_dir);
    let mut found: Vec<PathBuf> = std::fs::read_dir(&day)
        .unwrap_or_else(|e| panic!("{}: {e}", day.display()))
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("parquet"))
        .collect();
    found.sort();
    found
}

/// The one part of the LAST day the fixture writes — day 3 is appended once, so it is one part.
fn last_day_part(root: &Path) -> PathBuf {
    let mut parts = day_parts(root, "date=1970-01-04");
    assert_eq!(parts.len(), 1, "one append on day 3 seals one part: {parts:?}");
    parts.pop().unwrap()
}

/// Overwrite a part with bytes no Parquet reader accepts.
fn spoil(path: &Path) {
    std::fs::write(path, b"this is not a parquet file").unwrap();
}
