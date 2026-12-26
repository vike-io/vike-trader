use super::HistoryStoreMemory;
use crate::store::hist::{BarEdges, HistoryStore, TimestampRange};
use crate::store::series::SeriesId;
use vike_marketdata::Bar;
use vike_marketdata::interval::BarInterval;
use vike_marketdata::interval::TimeUnit;
use vike_model::SeriesOrigin;
use vike_model::StoreKindId;
use vike_model::Venue;

/// A bar with every field spelled (`Bar` has no `Default`), already in the persisted shape —
/// bid/ask/symbol `None` — so round-trip assertions compare against the helper's own output.
/// The erasure test builds its `Some`-bearing bar explicitly, on top of this one.
fn bar(ts: i64, close: f64) -> Bar {
    Bar::ohlcv(ts, close - 1.0, close + 1.0, close - 2.0, close, 10.0)
}

#[test]
fn bars_roundtrip_timestamp_ascending_after_an_unordered_append() {
    let store = HistoryStoreMemory::new();
    let unordered = vec![bar(2_000, 101.0), bar(1_000, 100.0), bar(3_000, 102.0)];
    assert_eq!(
        store
            .append_bars(
                SeriesOrigin::venue(Venue::Binance),
                "BTCUSDT",
                BarInterval::Time { count: 1, unit: TimeUnit::Minute },
                &unordered,
                None
            )
            .unwrap(),
        3
    );
    assert_eq!(
        store
            .load_bars(
                SeriesOrigin::venue(Venue::Binance),
                "BTCUSDT",
                BarInterval::Time { count: 1, unit: TimeUnit::Minute },
                TimestampRange::all()
            )
            .unwrap(),
        vec![bar(1_000, 100.0), bar(2_000, 101.0), bar(3_000, 102.0)],
        "load re-sorts ts-ascending, as the real store's scan does"
    );
}

/// Pins the `load_bars` doc's rule for a bar time written twice, as the real store keeps it: both
/// writes are held and ONE is answered, the NEWEST — across batches and inside one batch.
#[test]
fn a_bar_time_written_twice_reads_once_as_the_newest_write() {
    let store = HistoryStoreMemory::new();
    store
        .append_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            &[bar(1_000, 1.0)],
            None,
        )
        .unwrap();
    store
        .append_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            &[bar(1_000, 2.0), bar(500, 3.0)],
            None,
        )
        .unwrap();
    store
        .append_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            &[bar(500, 4.0), bar(500, 5.0)],
            None,
        )
        .unwrap();
    let got = store
        .load_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            TimestampRange::all(),
        )
        .unwrap();
    assert_eq!(
        got.iter().map(|b| (b.timestamp, b.close)).collect::<Vec<_>>(),
        vec![(500, 5.0), (1_000, 2.0)],
        "one bar per time, the newest write's"
    );
    assert_eq!(
        store
            .bar_edges(
                SeriesOrigin::venue(Venue::Binance),
                "BTCUSDT",
                BarInterval::Time { count: 1, unit: TimeUnit::Minute },
                TimestampRange::all()
            )
            .unwrap()
            .rows,
        2
    );
}

#[test]
fn load_bars_respects_the_inclusive_range_bounds() {
    let store = HistoryStoreMemory::new();
    let bars = vec![bar(1_000, 1.0), bar(2_000, 2.0), bar(3_000, 3.0)];
    store
        .append_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            &bars,
            None,
        )
        .unwrap();
    let timestamp_in = |r: TimestampRange| -> Vec<i64> {
        store
            .load_bars(
                SeriesOrigin::venue(Venue::Binance),
                "BTCUSDT",
                BarInterval::Time { count: 1, unit: TimeUnit::Minute },
                r,
            )
            .unwrap()
            .iter()
            .map(|b| b.timestamp)
            .collect()
    };
    assert_eq!(
        timestamp_in(TimestampRange::of(1_000, 2_000)),
        vec![1_000, 2_000],
        "both ends inclusive"
    );
    assert_eq!(timestamp_in(TimestampRange { start: Some(2_000), end: None }), vec![2_000, 3_000]);
    assert_eq!(timestamp_in(TimestampRange { start: None, end: Some(1_999) }), vec![1_000]);
    assert!(
        timestamp_in(TimestampRange::of(10_000, 20_000)).is_empty(),
        "a disjoint range is empty"
    );
}

#[test]
fn bars_are_keyed_by_the_raw_interval_string() {
    let store = HistoryStoreMemory::new();
    store
        .append_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            &[bar(1_000, 1.0)],
            None,
        )
        .unwrap();
    store
        .append_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Hour },
            &[bar(1_000, 2.0)],
            None,
        )
        .unwrap();
    let m = store
        .load_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            TimestampRange::all(),
        )
        .unwrap();
    let h = store
        .load_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Hour },
            TimestampRange::all(),
        )
        .unwrap();
    assert_eq!((m.len(), h.len()), (1, 1), "each interval loads only its own series");
    assert_eq!(m[0].close, 1.0);
    assert_eq!(h[0].close, 2.0);
    // "60s" IS one minute semantically, but the raw string is the key — exactly as the real
    // store's `bars_dir` path segment behaves (no interval validation on append or load).
    assert!(
        store
            .load_bars(
                SeriesOrigin::venue(Venue::Binance),
                "BTCUSDT",
                BarInterval::Time { count: 60, unit: TimeUnit::Second },
                TimestampRange::all()
            )
            .unwrap()
            .is_empty()
    );
}

#[test]
fn bar_series_are_isolated_per_venue_and_symbol() {
    let store = HistoryStoreMemory::new();
    store
        .append_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            &[bar(1_000, 1.0)],
            None,
        )
        .unwrap();
    store
        .append_bars(
            SeriesOrigin::venue(Venue::Bybit),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            &[bar(1_000, 2.0)],
            None,
        )
        .unwrap();
    store
        .append_bars(
            SeriesOrigin::venue(Venue::Binance),
            "ETHUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            &[bar(1_000, 3.0)],
            None,
        )
        .unwrap();
    let got = store
        .load_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            TimestampRange::all(),
        )
        .unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].close, 1.0, "no cross-talk from the other venue or the other symbol");
}

/// The one contract every pre-existing consumer already leans on (the CLI/datahub suites
/// assert their unseeded stores load no bars) — the control that stays green through the
/// stub-to-real change, proving real storage widened nothing for a store nobody seeded.
#[test]
fn an_empty_store_answers_load_bars_with_an_honest_empty() {
    let store = HistoryStoreMemory::new();
    assert!(
        store
            .load_bars(
                SeriesOrigin::venue(Venue::Binance),
                "BTCUSDT",
                BarInterval::Time { count: 1, unit: TimeUnit::Minute },
                TimestampRange::all()
            )
            .unwrap()
            .is_empty()
    );
}

#[test]
fn bars_commit_key_is_idempotent() {
    let store = HistoryStoreMemory::new();
    let rows = vec![bar(1_000, 1.0)];
    assert_eq!(
        store
            .append_bars(
                SeriesOrigin::venue(Venue::Binance),
                "BTCUSDT",
                BarInterval::Time { count: 1, unit: TimeUnit::Minute },
                &rows,
                Some("k")
            )
            .unwrap(),
        1
    );
    assert_eq!(
        store
            .append_bars(
                SeriesOrigin::venue(Venue::Binance),
                "BTCUSDT",
                BarInterval::Time { count: 1, unit: TimeUnit::Minute },
                &rows,
                Some("k")
            )
            .unwrap(),
        0
    );
    assert_eq!(
        store
            .load_bars(
                SeriesOrigin::venue(Venue::Binance),
                "BTCUSDT",
                BarInterval::Time { count: 1, unit: TimeUnit::Minute },
                TimestampRange::all()
            )
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn an_empty_bar_batch_never_burns_the_commit_key() {
    let store = HistoryStoreMemory::new();
    assert_eq!(
        store
            .append_bars(
                SeriesOrigin::venue(Venue::Binance),
                "BTCUSDT",
                BarInterval::Time { count: 1, unit: TimeUnit::Minute },
                &[],
                Some("k")
            )
            .unwrap(),
        0
    );
    // The later REAL append under the same key still lands — `HistoryStoreDataFusion::commit_rows`
    // checks emptiness before registering the key, and so must the double.
    let rows = vec![bar(1_000, 1.0)];
    assert_eq!(
        store
            .append_bars(
                SeriesOrigin::venue(Venue::Binance),
                "BTCUSDT",
                BarInterval::Time { count: 1, unit: TimeUnit::Minute },
                &rows,
                Some("k")
            )
            .unwrap(),
        1
    );
    assert_eq!(
        store
            .load_bars(
                SeriesOrigin::venue(Venue::Binance),
                "BTCUSDT",
                BarInterval::Time { count: 1, unit: TimeUnit::Minute },
                TimestampRange::all()
            )
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn load_bars_erases_the_symbol_like_the_real_codec() {
    let store = HistoryStoreMemory::new();
    let appended = Bar { symbol: Some("BTCUSDT.BINANCE".into()), ..bar(1_000, 100.0) };
    store
        .append_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            &[appended],
            None,
        )
        .unwrap();
    let got = store
        .load_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            TimestampRange::all(),
        )
        .unwrap();
    assert_eq!(got.len(), 1);
    let b = &got[0];
    assert_eq!(b.symbol, None, "the bar schema never persists the symbol");
    assert_eq!(
        (b.timestamp, b.open, b.high, b.low, b.close, b.volume),
        (1_000, 99.0, 101.0, 98.0, 100.0, 10.0),
        "OHLCV rides through untouched"
    );
}

#[test]
fn seeded_bars_join_the_catalog_with_their_interval() {
    let store = HistoryStoreMemory::new();
    store
        .append_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            &[bar(1_000, 1.0), bar(2_000, 2.0)],
            None,
        )
        .unwrap();
    assert_eq!(
        store.list_series().unwrap(),
        vec![SeriesId::per_symbol(
            StoreKindId::Bar,
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::from_word("1m")
        )],
        "bar series carry their interval, like the real store's `interval=` path segment"
    );
    let inventory = store.inventory().unwrap();
    assert_eq!(inventory.len(), 1, "one held series, one coverage row");
    assert_eq!(inventory[0].1.rows, 2, "rows is the held row count");
    assert_eq!(inventory[0].1.first_timestamp, 1_000, "first_timestamp is the earliest held ts");
    assert_eq!(inventory[0].1.last_timestamp, 2_000, "last_timestamp is the latest held ts");
    assert_eq!(inventory[0].1.bytes, 0, "an in-memory store truly occupies zero bytes on disk");
}

/// `HistoryStoreMemory` overrides nothing here, so this pins the TRAIT DEFAULT of `HistoryStore::bar_edges` —
/// the answer every store that does not override it gets (the flat archive store, the RPC seam, the
/// doubles across the tree): the ends and the size of the very rows `load_bars` returns for the same
/// arguments. Every expectation below is also derived from a real `load_bars` by hand, so the
/// default cannot drift from the read it stands in for without one of the two lines going red.
#[test]
fn the_default_bar_edges_is_what_load_bars_says_about_itself() {
    let store = HistoryStoreMemory::new();
    let derived = |r: TimestampRange| -> BarEdges {
        let bars = store
            .load_bars(
                SeriesOrigin::venue(Venue::Binance),
                "BTCUSDT",
                BarInterval::Time { count: 1, unit: TimeUnit::Minute },
                r,
            )
            .unwrap();
        BarEdges {
            first_timestamp: bars.first().map(|b| b.timestamp),
            last_timestamp: bars.last().map(|b| b.timestamp),
            rows: bars.len() as u64,
        }
    };
    let edges = |r: TimestampRange| {
        store
            .bar_edges(
                SeriesOrigin::venue(Venue::Binance),
                "BTCUSDT",
                BarInterval::Time { count: 1, unit: TimeUnit::Minute },
                r,
            )
            .unwrap()
    };

    // An unknown series: an honest empty answer, both ends `None` and no rows.
    assert_eq!(edges(TimestampRange::all()), BarEdges::default());

    // Unordered on the way in, and 2_000 stored twice.
    store
        .append_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            &[bar(3_000, 3.0), bar(1_000, 1.0), bar(2_000, 2.0), bar(2_000, 2.5)],
            None,
        )
        .unwrap();
    let held = BarEdges { first_timestamp: Some(1_000), last_timestamp: Some(3_000), rows: 3 };
    assert_eq!(
        edges(TimestampRange::all()),
        held,
        "the smallest and largest ts, the duplicate counted once as load_bars answers it"
    );
    assert_eq!(
        edges(TimestampRange::of(0, 10_000)),
        held,
        "a range WIDER than the data reports the data's ends, not the range's"
    );
    assert_eq!(
        edges(TimestampRange::of(1_500, 2_000)),
        BarEdges { first_timestamp: Some(2_000), last_timestamp: Some(2_000), rows: 1 },
        "inclusive at the top, and the duplicated ts is one bar"
    );
    assert_eq!(
        edges(TimestampRange { start: Some(2_000), end: None }),
        BarEdges { first_timestamp: Some(2_000), last_timestamp: Some(3_000), rows: 2 },
        "an open end is open"
    );
    assert_eq!(edges(TimestampRange::of(4_000, 5_000)), BarEdges::default(), "no row in range");

    for r in [
        TimestampRange::all(),
        TimestampRange::of(0, 10_000),
        TimestampRange::of(1_500, 2_000),
        TimestampRange { start: Some(2_000), end: None },
        TimestampRange { start: None, end: Some(1_999) },
        TimestampRange::of(4_000, 5_000),
    ] {
        assert_eq!(edges(r), derived(r), "the default IS the load-derived edges for {r:?}");
    }
}

/// `HistoryStore::load_bars_head`'s contract, judged against the same store's own `load_bars` for the
/// same arguments — the answer is a COMPLETE PREFIX of it holding AT LEAST `n` rows unless it is the
/// whole range. Written out here rather than shared with the twin in
/// `crates/vike-store/tests/reads/bars_head.rs`, because that one is an integration test of another
/// crate and this file builds without it; the two must judge the same three things.
fn assert_head_contract(store: &dyn HistoryStore, range: TimestampRange, n: usize) {
    let full = store
        .load_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            range,
        )
        .unwrap();
    let head = store
        .load_bars_head(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            range,
            n,
        )
        .unwrap();
    let at = format!("range {range:?}, n {n}");
    assert!(head.len() <= full.len(), "{at}: a head cannot hold rows the range does not");
    assert_eq!(head[..], full[..head.len()], "{at}: a PREFIX of load_bars, rows and order alike");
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

/// `HistoryStoreMemory` overrides nothing here, so this pins the TRAIT DEFAULT of
/// `HistoryStore::load_bars_head` — `load_bars` whole, the answer every store that does not override it
/// gets — against the contract, over a grid of `n` and of ranges. The held series stores one
/// timestamp three times across two appends and reads it once, the newest, so a head that kept an
/// older copy would fail the PREFIX half.
#[test]
fn the_default_bars_head_meets_the_contract() {
    let store = HistoryStoreMemory::new();
    assert_head_contract(&store, TimestampRange::all(), 5); // an unknown series: an honest empty
    store
        .append_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            &[bar(3_000, 3.0), bar(1_000, 1.0), bar(2_000, 2.0), bar(2_000, 2.5)],
            None,
        )
        .unwrap();
    store
        .append_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            &[bar(2_000, 2.75), bar(4_000, 4.0)],
            None,
        )
        .unwrap();
    for range in [
        TimestampRange::all(),
        TimestampRange::of(1_500, 3_500),
        TimestampRange::of(2_000, 2_000),
        TimestampRange { start: Some(2_500), end: None },
        TimestampRange { start: None, end: Some(1_999) },
        TimestampRange::of(5_000, 6_000),
    ] {
        for n in [0, 1, 2, 3, 4, 5, 6, 7, usize::MAX] {
            assert_head_contract(&store, range, n);
        }
    }
}
