//! `date=` partitioning, compaction, retention, appends during a merge, and the merge row budget.

use std::sync::Arc;
use std::time::Duration;
use vike_marketdata::interval::BarInterval;
use vike_marketdata::interval::TimeUnit;
use vike_model::SeriesOrigin;
use vike_model::Venue;

use vike_data::{HistoryStore, HistoryStoreError, TimestampRange};
use vike_marketdata::{Bar, L2BookLevel, L2BookUpdate, L2BookUpdateKind, TickQuote};
use vike_model::StoreKindId;
use vike_model::SymbolProperties;
use vike_model::test_support::bars::assert_bars_bit_eq;
use vike_store::{CompactionConfig, HistoryStoreDataFusion, MaintenanceConfig, RetentionPolicy};

use crate::common::{DAY, bar, bars_series, bu, count_parquets, qt, tt};

// ---- slice 4: date= partitioning + compaction + retention ----------------------------------

#[test]
fn date_split_places_parts_under_date_dirs() {
    // one append spanning three UTC days → one sealed part per date=, data bit-eq on read-back.
    let dir = tempfile::tempdir().unwrap();
    let df = HistoryStoreDataFusion::open(dir.path()).unwrap();
    let bars: Vec<Bar> = vec![
        bar(0, 100.0),             // 1970-01-01
        bar(DAY / 2, 101.0),       // 1970-01-01
        bar(DAY, 102.0),           // 1970-01-02
        bar(DAY + DAY / 2, 103.0), // 1970-01-02
        bar(2 * DAY, 104.0),       // 1970-01-03
    ];
    assert_eq!(
        df.append_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            &bars,
            Some("k")
        )
        .unwrap(),
        5
    );

    let series = bars_series(dir.path());
    for d in ["date=1970-01-01", "date=1970-01-02", "date=1970-01-03"] {
        assert!(series.join(d).exists(), "missing partition {d}");
    }
    assert_eq!(count_parquets(&series), 3, "one part per date");
    let got = df
        .load_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            TimestampRange::all(),
        )
        .unwrap();
    assert_bars_bit_eq(&bars, &got);
}

#[test]
fn date_boundary_is_bit_identical() {
    // rows straddling 00:00:00.000 UTC — the civil-date split must introduce no value drift.
    let dir = tempfile::tempdir().unwrap();
    let df = HistoryStoreDataFusion::open(dir.path()).unwrap();
    let bars: Vec<Bar> = vec![
        bar(DAY - 1, 200.0), // last ms of 1970-01-01
        bar(DAY, 201.0),     // 1970-01-02 00:00:00.000
        bar(DAY + 1, 202.0), // first ms after
    ];
    df.append_bars(
        SeriesOrigin::venue(Venue::Binance),
        "BTCUSDT",
        BarInterval::Time { count: 1, unit: TimeUnit::Minute },
        &bars,
        None,
    )
    .unwrap();
    let got = df
        .load_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            TimestampRange::all(),
        )
        .unwrap();
    assert_bars_bit_eq(&bars, &got);
    assert!(bars_series(dir.path()).join("date=1970-01-02").exists(), "boundary row → new day");
}

#[test]
fn compaction_merges_and_is_bit_identical() {
    // four same-day fragments → one sealed part; every row bit-preserved, fewer files on disk.
    let dir = tempfile::tempdir().unwrap();
    let df = HistoryStoreDataFusion::open(dir.path()).unwrap();
    for c in 0..4i64 {
        let batch: Vec<Bar> =
            (0..5).map(|i| bar((c * 5 + i) * 1000, 100.0 + (c * 5 + i) as f64)).collect();
        df.append_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            &batch,
            Some(&format!("b{c}")),
        )
        .unwrap();
    }
    let series = bars_series(dir.path());
    let before = df
        .load_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            TimestampRange::all(),
        )
        .unwrap();
    assert_eq!(count_parquets(&series), 4);

    let config = CompactionConfig { target_bytes: 1 << 20, min_parts: 3, ..Default::default() };
    let rep =
        df.compact_series(StoreKindId::Bar, "binance", "BTCUSDT", Some("1m"), &config).unwrap();
    assert_eq!(rep.parts_merged, 4);
    assert_eq!(rep.parts_written, 1);
    assert_eq!(rep.rows, 20);

    assert!(count_parquets(&series) < 4, "compaction reduced part count");
    let after = df
        .load_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            TimestampRange::all(),
        )
        .unwrap();
    assert_bars_bit_eq(&before, &after);
}

/// Schema-evolution tolerance: a series whose parts were written under DIFFERENT schema revisions
/// (an old part lacking a later-added nullable column) must still scan — the decode-time upgrade
/// policy (book-recording plan Task 4). Until Task 5 adds the `local_timestamp` column there is only ONE
/// schema revision, so this canNOT yet exercise genuinely-mixed parts; it PINS the per-file `collect`
/// union that makes Task 5's real `old_quote_parts_readable_after_local_ts` possible — two normal
/// appends land as two parts and both parts' rows must come back.
#[test]
fn scan_tolerates_mixed_part_schemas() {
    let dir = tempfile::tempdir().unwrap();
    let store = HistoryStoreDataFusion::open(dir.path()).unwrap();
    // one normal quote append (current full schema)
    store
        .append_quotes(SeriesOrigin::venue(Venue::Okx), "S", &[qt(1_000, 1.0)], Some("k1"))
        .unwrap();
    // a second normal part; per-file reads must union the two parts (the property Task 5 rides)
    store
        .append_quotes(SeriesOrigin::venue(Venue::Okx), "S", &[qt(2_000, 2.0)], Some("k2"))
        .unwrap();
    let got =
        store.scan_quotes(SeriesOrigin::venue(Venue::Okx), "S", TimestampRange::all()).unwrap();
    assert_eq!(got.len(), 2, "per-file collect must union parts");
    assert_eq!(got[0].timestamp, 1_000);
    assert_eq!(got[1].timestamp, 2_000);
}

/// Compaction bit-identity for a NON-bar kind: enough same-day quote fragments to trip compaction,
/// then the domain-roundtrip rewrite (decode → sort → re-encode with the CURRENT schema, book-
/// recording plan Task 4) must preserve every f64 field bit-for-bit (`to_bits`) AND row count/order.
/// This is the proof the decode-time schema-upgrade path is lossless for f64 (`Float64Array::value`
/// → `Float64Array::from` round-trips bits).
#[test]
fn compaction_quotes_domain_roundtrip_is_bit_identical() {
    let dir = tempfile::tempdir().unwrap();
    let df = HistoryStoreDataFusion::open(dir.path()).unwrap();

    // four disjoint ascending windows, all inside UTC day 0 → four fragments in one date=
    let mut want: Vec<TickQuote> = Vec::new();
    for c in 0..4i64 {
        let batch: Vec<TickQuote> = (0..5)
            .map(|i| {
                let n = c * 5 + i;
                TickQuote {
                    timestamp: 1_000 + n * 1_000,
                    local_timestamp: 0,
                    bid: 100.0 + n as f64 * 0.25,
                    ask: 100.1 + n as f64 * 0.25,
                    bid_size: 1.0 + n as f64 * 0.01,
                    ask_size: 2.0 + n as f64 * 0.02,
                    symbol: Default::default(),
                }
            })
            .collect();
        df.append_quotes(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            &batch,
            Some(&format!("q{c}")),
        )
        .unwrap();
        want.extend(batch);
    }
    let quote_series = dir.path().join("kind=quote").join("venue=binance").join("symbol=BTCUSDT");
    assert_eq!(count_parquets(&quote_series), 4, "four quote fragments before compaction");

    let config = CompactionConfig { target_bytes: 1 << 20, min_parts: 3, ..Default::default() };
    let rep = df.compact_series(StoreKindId::Quote, "binance", "BTCUSDT", None, &config).unwrap();
    assert_eq!(rep.parts_merged, 4);
    assert_eq!(rep.parts_written, 1);
    assert_eq!(rep.rows, 20);
    assert!(count_parquets(&quote_series) < 4, "compaction reduced the part count");

    let got = df
        .scan_quotes(SeriesOrigin::venue(Venue::Binance), "BTCUSDT", TimestampRange::all())
        .unwrap();
    assert_eq!(got.len(), want.len(), "row count preserved through compaction");
    for (i, (x, y)) in want.iter().zip(&got).enumerate() {
        assert_eq!(x.timestamp, y.timestamp, "ts[{i}]");
        assert_eq!(x.bid.to_bits(), y.bid.to_bits(), "bid[{i}]");
        assert_eq!(x.ask.to_bits(), y.ask.to_bits(), "ask[{i}]");
        assert_eq!(x.bid_size.to_bits(), y.bid_size.to_bits(), "bid_size[{i}]");
        assert_eq!(x.ask_size.to_bits(), y.ask_size.to_bits(), "ask_size[{i}]");
    }
    assert!(
        got.windows(2).all(|w| w[0].timestamp < w[1].timestamp),
        "ts ascending after compaction"
    );
    assert_eq!(got[0].symbol, "BTCUSDT", "symbol re-injected on scan");
}

/// Compaction bit-identity for the `kind=properties` series (PIT `SymbolProperties` snapshots) — the
/// `"properties"` arm of `compact_roundtrip`. Three same-day fragments (distinct `commit_key`s so
/// they don't dedup) trip compaction; afterward `scan_symbol_properties` must reproduce every
/// original `(ts, SymbolProperties)` row bit-for-bit and in ts-ascending order.
#[test]
fn compaction_properties_domain_roundtrip_is_bit_identical() {
    let dir = tempfile::tempdir().unwrap();
    let df = HistoryStoreDataFusion::open(dir.path()).unwrap();

    // three fragments, all inside UTC day 0 → three parts in one date= dir, each its own commit
    let mut want: Vec<(i64, SymbolProperties)> = Vec::new();
    for c in 0..3i64 {
        let ts = 1_000 + c * 1_000;
        let f = SymbolProperties {
            tick_size: 0.01 + c as f64 * 0.001,
            step_size: 0.001 + c as f64 * 0.0001,
            min_qty: 0.001 + c as f64 * 0.0001,
            max_qty: 100.0 + c as f64,
            min_notional: 5.0 + c as f64 * 0.5,
            contract_size: 0.0,
            tick_scheme: None,
            taker_hold_ms: 0,
            asset_class: None,
        };
        df.append_symbol_properties(
            SeriesOrigin::venue(Venue::Bybit),
            "BTCUSDT",
            &[(ts, f)],
            Some(&format!("f{c}")),
        )
        .unwrap();
        want.push((ts, f));
    }
    let properties_series =
        dir.path().join("kind=properties").join("venue=bybit").join("symbol=BTCUSDT");
    assert_eq!(count_parquets(&properties_series), 3, "three filter fragments before compaction");

    let config = CompactionConfig { target_bytes: 1 << 20, min_parts: 3, ..Default::default() };
    let rep =
        df.compact_series(StoreKindId::Properties, "bybit", "BTCUSDT", None, &config).unwrap();
    assert_eq!(rep.parts_merged, 3);
    assert_eq!(rep.parts_written, 1);
    assert_eq!(rep.rows, 3);
    assert!(count_parquets(&properties_series) < 3, "compaction reduced the part count");

    let got = df
        .scan_symbol_properties(SeriesOrigin::venue(Venue::Bybit), "BTCUSDT", TimestampRange::all())
        .unwrap();
    assert_eq!(got.len(), want.len(), "row count preserved through compaction");
    for (i, ((wts, wanted_filter), (gts, gf))) in want.iter().zip(&got).enumerate() {
        assert_eq!(wts, gts, "ts[{i}]");
        assert_eq!(wanted_filter.tick_size.to_bits(), gf.tick_size.to_bits(), "tick_size[{i}]");
        assert_eq!(wanted_filter.step_size.to_bits(), gf.step_size.to_bits(), "step_size[{i}]");
        assert_eq!(wanted_filter.min_qty.to_bits(), gf.min_qty.to_bits(), "min_qty[{i}]");
        assert_eq!(wanted_filter.max_qty.to_bits(), gf.max_qty.to_bits(), "max_qty[{i}]");
        assert_eq!(
            wanted_filter.min_notional.to_bits(),
            gf.min_notional.to_bits(),
            "min_notional[{i}]"
        );
    }
    assert!(got.windows(2).all(|w| w[0].0 < w[1].0), "ts ascending after compaction");
}

/// Compaction bit-identity for the `kind=book` series — the per-level row-rewrite path of
/// `compact_roundtrip`'s `"book"` arm (book-recording plan Task 5). Enough same-day fragments to
/// trip compaction, spanning a multi-level Snapshot, a Delta with a REMOVAL level `(price>0, 0.0)`,
/// and a zero-level status event (`GapStart`, which persists as a placeholder row) — so every row
/// shape goes through the decode → sort → re-encode rewrite. Afterward `scan_book_updates` must
/// reproduce every original event bit-for-bit (`to_bits` on all f64), proving the row-level book
/// compaction is lossless (incl. placeholder rows surviving the round-trip).
#[test]
fn compaction_book_domain_roundtrip_is_bit_identical() {
    let dir = tempfile::tempdir().unwrap();
    let df = HistoryStoreDataFusion::open(dir.path()).unwrap();

    // Four fragments, all inside UTC day 0 (ts in the low thousands of epoch-ms) → one date= dir.
    // Delta/Snapshot sequences are monotonic-distinct; status events (GapStart) carry seq 0.
    let parts: Vec<Vec<L2BookUpdate>> = vec![
        vec![
            bu(
                1_000,
                1,
                L2BookUpdateKind::Snapshot,
                vec![L2BookLevel::new(0.45, 100.0), L2BookLevel::new(0.44, 20.0)],
                vec![L2BookLevel::new(0.46, 50.0), L2BookLevel::new(0.47, 10.0)],
            ),
            bu(
                1_005,
                2,
                L2BookUpdateKind::Delta,
                vec![L2BookLevel::new(0.44, 0.0)],
                vec![L2BookLevel::new(0.46, 55.0)],
            ), // removal level
        ],
        vec![
            bu(1_010, 0, L2BookUpdateKind::GapStart, vec![], vec![]), // status → placeholder row
            bu(
                1_020,
                3,
                L2BookUpdateKind::Snapshot,
                vec![L2BookLevel::new(0.43, 5.0)],
                vec![L2BookLevel::new(0.48, 8.0)],
            ),
        ],
        vec![
            bu(1_030, 4, L2BookUpdateKind::Delta, vec![L2BookLevel::new(0.43, 6.0)], vec![]),
            bu(1_040, 5, L2BookUpdateKind::Delta, vec![], vec![L2BookLevel::new(0.48, 0.0)]), // ask removal
        ],
        vec![
            bu(
                1_050,
                6,
                L2BookUpdateKind::Snapshot,
                vec![L2BookLevel::new(0.42, 3.0), L2BookLevel::new(0.41, 2.0)],
                vec![L2BookLevel::new(0.49, 4.0)],
            ),
            bu(1_060, 0, L2BookUpdateKind::LiveResume, vec![], vec![]), // status → placeholder row
        ],
    ];
    let mut want: Vec<L2BookUpdate> = Vec::new();
    for (c, part) in parts.iter().enumerate() {
        df.append_book_updates(
            SeriesOrigin::venue(Venue::Polymarket),
            "TOK",
            part,
            Some(&format!("b{c}")),
        )
        .unwrap();
        want.extend(part.iter().cloned());
    }
    let book_series = dir.path().join("kind=book").join("venue=polymarket").join("symbol=TOK");
    assert_eq!(count_parquets(&book_series), 4, "four book fragments before compaction");

    let config = CompactionConfig { target_bytes: 1 << 20, min_parts: 3, ..Default::default() };
    let rep = df.compact_series(StoreKindId::Book, "polymarket", "TOK", None, &config).unwrap();
    assert_eq!(rep.parts_merged, 4);
    assert_eq!(rep.parts_written, 1);
    assert!(count_parquets(&book_series) < 4, "compaction reduced the part count");

    let got = df
        .scan_book_updates(SeriesOrigin::venue(Venue::Polymarket), "TOK", TimestampRange::all())
        .unwrap();
    assert_eq!(got.len(), want.len(), "event count preserved through compaction");
    for (i, (x, y)) in want.iter().zip(&got).enumerate() {
        assert_eq!(x.timestamp, y.timestamp, "ts[{i}]");
        assert_eq!(x.local_timestamp, y.local_timestamp, "local_timestamp[{i}]");
        assert_eq!(x.sequence, y.sequence, "seq[{i}]");
        assert_eq!(x.kind, y.kind, "kind[{i}]");
        assert_eq!(x.tick_size.to_bits(), y.tick_size.to_bits(), "tick_size[{i}]");
        assert_eq!(x.bids.len(), y.bids.len(), "bids.len[{i}]");
        assert_eq!(x.asks.len(), y.asks.len(), "asks.len[{i}]");
        for (j, (a, b)) in x.bids.iter().zip(&y.bids).enumerate() {
            assert_eq!(a.price.to_bits(), b.price.to_bits(), "bid price[{i}][{j}]");
            assert_eq!(a.qty.to_bits(), b.qty.to_bits(), "bid qty[{i}][{j}]");
        }
        for (j, (a, b)) in x.asks.iter().zip(&y.asks).enumerate() {
            assert_eq!(a.price.to_bits(), b.price.to_bits(), "ask price[{i}][{j}]");
            assert_eq!(a.qty.to_bits(), b.qty.to_bits(), "ask qty[{i}][{j}]");
        }
    }
}

#[test]
fn compaction_preserves_commit_log_idempotency() {
    // after a merge, an already-committed key stays a no-op (GC never resurrects/double-counts).
    let dir = tempfile::tempdir().unwrap();
    let df = HistoryStoreDataFusion::open(dir.path()).unwrap();
    let mk = |c: i64| -> Vec<Bar> { (0..5).map(|i| bar((c * 5 + i) * 1000, 100.0)).collect() };
    for c in 0..4i64 {
        df.append_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            &mk(c),
            Some(&format!("b{c}")),
        )
        .unwrap();
    }
    let config = CompactionConfig { target_bytes: 1 << 20, min_parts: 2, ..Default::default() };
    df.compact_series(StoreKindId::Bar, "binance", "BTCUSDT", Some("1m"), &config).unwrap();

    assert_eq!(
        df.append_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            &mk(0),
            Some("b0")
        )
        .unwrap(),
        0
    );
    assert_eq!(
        df.load_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            TimestampRange::all()
        )
        .unwrap()
        .len(),
        20
    );
}

#[test]
fn retention_drops_old_date_dirs_and_commit_log() {
    let dir = tempfile::tempdir().unwrap();
    let df = HistoryStoreDataFusion::open(dir.path()).unwrap();
    let old: Vec<Bar> = (0..5).map(|i| bar(i * 1000, 100.0)).collect(); // day 0
    let new: Vec<Bar> = (0..5).map(|i| bar(10 * DAY + i * 1000, 200.0)).collect(); // day 10
    df.append_bars(
        SeriesOrigin::venue(Venue::Binance),
        "BTCUSDT",
        BarInterval::Time { count: 1, unit: TimeUnit::Minute },
        &old,
        Some("old"),
    )
    .unwrap();
    df.append_bars(
        SeriesOrigin::venue(Venue::Binance),
        "BTCUSDT",
        BarInterval::Time { count: 1, unit: TimeUnit::Minute },
        &new,
        Some("new"),
    )
    .unwrap();

    let policy = RetentionPolicy { before_timestamp: Some(5 * DAY), max_age_ms: None };
    let rep =
        df.apply_retention(StoreKindId::Bar, "binance", "BTCUSDT", Some("1m"), &policy).unwrap();
    assert_eq!(rep.files_dropped, 1);
    assert_eq!(rep.dates_dropped, 1);
    assert_eq!(rep.rows_dropped, 5);

    assert!(!bars_series(dir.path()).join("date=1970-01-01").exists(), "old date dir unlinked");
    let got = df
        .load_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            TimestampRange::all(),
        )
        .unwrap();
    assert_bars_bit_eq(&new, &got);

    // the pruned commit key was GC'd → re-backfill of that window APPENDS (not a false no-op)
    assert_eq!(
        df.append_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            &old,
            Some("old")
        )
        .unwrap(),
        5
    );
    assert_eq!(
        df.load_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            TimestampRange::all()
        )
        .unwrap()
        .len(),
        10
    );
}

#[test]
fn concurrent_append_and_compact_no_lost_update() {
    // the per-series lock serializes the manifest read-modify-write: an append racing a compaction
    // loses no rows.
    let dir = tempfile::tempdir().unwrap();
    let df = Arc::new(HistoryStoreDataFusion::open(dir.path()).unwrap());
    let mk = |c: i64| -> Vec<Bar> {
        (0..5).map(|i| bar((c * 5 + i) * 1000, 100.0 + (c * 5 + i) as f64)).collect()
    };
    for c in 0..4i64 {
        df.append_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            &mk(c),
            Some(&format!("s{c}")),
        )
        .unwrap();
    }
    let d1 = df.clone();
    let d2 = df.clone();
    let appender = std::thread::spawn(move || {
        for c in 4..8i64 {
            let b: Vec<Bar> =
                (0..5).map(|i| bar((c * 5 + i) * 1000, 100.0 + (c * 5 + i) as f64)).collect();
            // The SAME keyed batch each try: the key makes a second try idempotent, as the store's own
            // writer relies on (`crates/vike-store/src/live_rec/writer.rs`'s `append_with_retry`).
            while_series_lock_held(&format!("batch {c}"), || {
                d1.append_bars(
                    SeriesOrigin::venue(Venue::Binance),
                    "BTCUSDT",
                    BarInterval::Time { count: 1, unit: TimeUnit::Minute },
                    &b,
                    Some(&format!("s{c}")),
                )
            });
        }
    });
    let compactor = std::thread::spawn(move || {
        let config = CompactionConfig { target_bytes: 1 << 20, min_parts: 2, ..Default::default() };
        // A pass refused at its plan or its publish lock has published nothing, so the next pass is a
        // fresh one, as `MaintenanceScheduler`'s next tick would run it.
        while_series_lock_held("the compaction", || {
            d2.compact_series(StoreKindId::Bar, "binance", "BTCUSDT", Some("1m"), &config)
        });
    });
    appender.join().unwrap();
    compactor.join().unwrap();

    let got = df
        .load_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            TimestampRange::all(),
        )
        .unwrap();
    assert_eq!(got.len(), 40, "all 8 batches * 5 rows present");
    assert!(got.windows(2).all(|w| w[0].timestamp < w[1].timestamp), "ts unique + ascending");
}

/// `attempt` again while it is refused for the series lock alone, for at most two minutes of WALL
/// CLOCK; any other error fails the test at once.
///
/// The race above pins that no row is lost, not how long a holder keeps the lock. That is the box's:
/// an append holds it across at least three fsyncs (WAL, part, delta), and the waiter's spin
/// (`SeriesLock::acquire`, 2000 tries 2 ms apart) loses every release to a writer that re-takes the
/// lock at once for its next batch. On a CI box at load ~70 each side in turn spun its ~4 s out
/// (2026-12-28: the appender, then the compactor).
fn while_series_lock_held<T>(
    what: &str,
    mut attempt: impl FnMut() -> Result<T, HistoryStoreError>,
) -> T {
    let began = std::time::Instant::now();
    loop {
        match attempt() {
            Ok(done) => return done,
            Err(HistoryStoreError::Io(held))
                if held.contains("timeout acquiring series lock")
                    && began.elapsed() < Duration::from_secs(120) => {}
            Err(error) => panic!("{what} was refused: {error}"),
        }
    }
}

#[test]
fn retention_after_compaction_gcs_commit_log() {
    // compact a day, THEN prune it: the merged part must carry the union of its inputs' keys, so a
    // re-backfill of the pruned window APPENDS (guards the compact→prune→re-ingest false-no-op).
    let dir = tempfile::tempdir().unwrap();
    let df = HistoryStoreDataFusion::open(dir.path()).unwrap();
    for c in 0..4i64 {
        let b: Vec<Bar> = (0..5).map(|i| bar((c * 5 + i) * 1000, 100.0)).collect();
        df.append_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            &b,
            Some(&format!("k{c}")),
        )
        .unwrap();
    }
    let config = CompactionConfig { target_bytes: 1 << 20, min_parts: 2, ..Default::default() };
    df.compact_series(StoreKindId::Bar, "binance", "BTCUSDT", Some("1m"), &config).unwrap();

    let policy = RetentionPolicy { before_timestamp: Some(5 * DAY), max_age_ms: None };
    df.apply_retention(StoreKindId::Bar, "binance", "BTCUSDT", Some("1m"), &policy).unwrap();
    assert_eq!(
        df.load_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            TimestampRange::all()
        )
        .unwrap()
        .len(),
        0
    );

    // keys k0..k3 (folded into the merged part, then pruned) were GC'd → re-backfill re-appends
    let b0: Vec<Bar> = (0..5).map(|i| bar(i * 1000, 100.0)).collect();
    assert_eq!(
        df.append_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            &b0,
            Some("k0")
        )
        .unwrap(),
        5
    );
}

/// **An append lands DURING a compaction merge, and neither loses.**
///
/// This is the property the plan/merge/publish split exists to create. Compaction used to hold the
/// series lock across the whole decode→re-encode, so on a large series a concurrent `RecorderSink`
/// flush timed out and DISCARDED its buffer — 110,354 rows lost on the CI box in about an hour before
/// this was found. Now the lock is held only to plan and to publish.
///
/// Two things are asserted, and the ROW COUNTS are only the second of them.
///
/// The counts guard the LOST-UPDATE hazard the unlocked window introduces: the merge and the append
/// each rewrite the manifest, so an appended row could be dropped by a publish that overwrote it.
/// What the counts cannot guard is the hazard this split exists for, because they are satisfied by
/// the pre-fix code too. With the merge inside the lock the appender does not LOSE its rows — it
/// blocks on `SeriesLock::acquire` and then lands, and this series' merge — eight one-row parquet
/// parts — finishes three orders of magnitude inside the 2000 × 2 ms spin that
/// `crates/vike-store/src/datafusion_hist/manifest.rs`'s `SPIN_ATTEMPTS` budgets, so the timeout
/// that IS the production failure can never be reached here. The proof is in this file: the
/// pre-split `concurrent_append_and_compact_no_lost_update` asserts the same shape and passed
/// against the OLD code. (An earlier version of this doc claimed the opposite — that row counts
/// "cannot pass on a fast machine for the wrong reason". The weakness was never that the overlap
/// is UNLIKELY — the merge is the whole cost of compaction. It is that the overlap was not
/// ENFORCED.)
///
/// So the append is driven through the window BY CONSTRUCTION:
/// `HistoryStoreDataFusion::set_pause_in_merge_for_test` parks the compactor with its merge output written,
/// the lock released and the publish not yet begun, and the appends run to completion there. Move
/// the merge back inside the lock and the compactor parks while HOLDING it, so the first append
/// spins its ~4 s budget out and fails — the exact error `crates/vike-store/src/live_rec.rs`'s
/// `append_with_retry` deliberately does not retry ("it has already burned the lock spin"), which
/// is how the 110,354 rows became a hole in the tape rather than a delay.
#[test]
fn an_append_during_compaction_is_not_lost() {
    use std::sync::Arc;
    use std::sync::mpsc;

    let dir = tempfile::tempdir().unwrap();
    let df = Arc::new(HistoryStoreDataFusion::open(dir.path()).unwrap());

    // Enough fragments on one date that compaction has real work to do.
    for i in 0..8i64 {
        df.append_trades(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            &[tt(1_000 + i, 1.0, 1.0)],
            Some(&format!("a{i}")),
        )
        .unwrap();
    }
    assert_eq!(
        df.scan_trades(SeriesOrigin::venue(Venue::Binance), "BTCUSDT", TimestampRange::all())
            .unwrap()
            .len(),
        8
    );

    // Hold the post-merge/pre-publish window open, then compact on its own thread.
    let (parked_tx, parked_rx) = mpsc::channel::<()>();
    let (resume_tx, resume_rx) = mpsc::channel::<()>();
    df.set_pause_in_merge_for_test(parked_tx, resume_rx);
    let config = CompactionConfig { target_bytes: 1 << 20, min_parts: 2, ..Default::default() };
    let c = Arc::clone(&df);
    let compactor = std::thread::spawn(move || {
        c.compact_series(StoreKindId::Trade, "binance", "BTCUSDT", None, &config)
    });

    // Generous, because it bounds a real merge on a loaded CI box — but it is a FAILURE bound, not
    // a timing assumption: the assertions below start only once the compactor has said it is here.
    let arrived = parked_rx.recv_timeout(Duration::from_secs(60));
    assert!(
        arrived.is_ok(),
        "the compactor never reached the post-merge window — it merged nothing, failed, or the \
         pause seam is gone (in which case this test is back to racing for the overlap)"
    );

    // The appends run HERE, with a compaction demonstrably in flight and its merge output already
    // on disk. Under the pre-fix design this is where the loss happened: the compactor would park
    // holding the series lock, and this call would spin ~4 s and return `timeout acquiring series
    // lock` — on which a real RecorderSink flush discards its buffer, up to `max_rows` rows.
    for i in 0..8i64 {
        df.append_trades(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            &[tt(9_000 + i, 2.0, 2.0)],
            Some(&format!("b{i}")),
        )
        .expect("an append blocked on a merge that had already released the lock");
    }
    // Sampled BEFORE the release, so the message can name what the compaction went on to do.
    let finished_while_appending = compactor.is_finished();
    let _ = resume_tx.send(());
    let report = compactor.join().expect("compactor panicked").expect("compaction failed");
    assert!(
        !finished_while_appending,
        "the compaction had already completed before the last append returned, so these rows did \
         not overlap it at all and the counts below prove nothing about concurrency: {report:?}"
    );
    // ...and the publish crossed those appends rather than abandoning the date over them: an
    // abandoned merge leaves all 8 inputs in place, which the 16 rows below would also satisfy.
    assert_eq!(
        report.parts_merged, 8,
        "the merge published across the concurrent appends: {report:?}"
    );

    // Every row survives: the 8 originals (compacted or not) plus the 8 appended concurrently.
    let got = df
        .scan_trades(SeriesOrigin::venue(Venue::Binance), "BTCUSDT", TimestampRange::all())
        .unwrap();
    assert_eq!(got.len(), 16, "no row lost on either side: {report:?}");
    assert_eq!(
        got.iter().filter(|t| t.timestamp >= 9_000).count(),
        8,
        "the concurrent appends are all here"
    );

    // ...and the store still reads correctly after a reopen (the manifest agrees with the disk).
    let reopened = HistoryStoreDataFusion::open(dir.path()).unwrap();
    assert_eq!(
        reopened
            .scan_trades(SeriesOrigin::venue(Venue::Binance), "BTCUSDT", TimestampRange::all())
            .unwrap()
            .len(),
        16
    );
}

/// A BROKEN series must not stop maintenance for the rest of the store.
///
/// Regression for the the CI box outage of 2026-08-02: `run_maintenance` walked series with `?`, so the
/// FIRST series that errored aborted the whole pass — and `MaintenanceScheduler` discarded that
/// error without logging it. Compaction and retention silently stopped store-wide (~270 uncompacted
/// parts in one date, 15+ minutes, zero log lines). The per-kind precedents
/// (`run_maintenance_handles_chain_series`, `..._equity_series`) each patched ONE kind into the
/// dispatch; this pins the general property instead: an unroutable series is isolated, reported,
/// and the healthy series next to it still compacts.
#[test]
fn one_broken_series_does_not_abort_maintenance_for_the_others() {
    let dir = tempfile::tempdir().unwrap();
    let store = HistoryStoreDataFusion::open(dir.path()).unwrap();

    // A HEALTHY series with enough parts to compact.
    let bars: Vec<Bar> =
        (0..4).map(|i| bar(1_700_000_000_000 + i * 60_000, 100.0 + i as f64)).collect();
    for (c, b) in bars.iter().enumerate() {
        store
            .append_bars(
                SeriesOrigin::venue(Venue::Binance),
                "BTCUSDT",
                BarInterval::Time { count: 1, unit: TimeUnit::Minute },
                std::slice::from_ref(b),
                Some(&format!("k{c}")),
            )
            .unwrap();
    }

    // A BROKEN one: the healthy series' on-disk layout copied under another symbol, with every
    // part's bytes replaced by garbage — a well-formed series in every respect EXCEPT that nothing
    // can decode it, so compacting it errors. (This used to be a `kind=bogus` copy that the
    // compaction dispatch could not route; the kind set is closed now, so such a leaf is skipped
    // by `list_series` instead — pinned below — and a corrupt part is the breakage left to test.)
    let good = dir.path().join("kind=bar/venue=binance/symbol=BTCUSDT/interval=1m");
    let bad = dir.path().join("kind=bar/venue=binance/symbol=ETHUSDT/interval=1m");
    std::fs::create_dir_all(bad.parent().unwrap()).unwrap();
    copy_tree(&good, &bad);
    corrupt_parts(&bad);
    // ...and a leaf under a kind this build does not declare: skipped by the walk, left on disk.
    let unknown = dir.path().join("kind=bogus/venue=binance/symbol=BTCUSDT/interval=1m");
    std::fs::create_dir_all(unknown.parent().unwrap()).unwrap();
    copy_tree(&good, &unknown);
    assert_eq!(
        store.list_series().unwrap().len(),
        2,
        "the healthy and the corrupt `bar` series are listed; the `kind=bogus` leaf is not"
    );

    let report = store
        .run_maintenance(&MaintenanceConfig {
            compaction: CompactionConfig { min_parts: 2, ..Default::default() },
            retention: None,
            retention_by_kind: Default::default(),
        })
        .expect("a broken series must not make the PASS fail");

    assert_eq!(report.failed.len(), 1, "the broken series is reported, not hidden: {report:?}");
    assert_eq!(report.failed[0].0.kind, StoreKindId::Bar);
    assert_eq!(report.failed[0].0.symbol, "ETHUSDT", "the failure names the broken series");
    assert!(unknown.exists(), "a leaf this build cannot read is left untouched");
    assert!(
        report.compaction.parts_merged > 0,
        "the HEALTHY series must still compact despite the broken neighbour: {report:?}"
    );
    // And the healthy series' data is intact through that pass.
    let got = HistoryStoreDataFusion::open(dir.path())
        .unwrap()
        .load_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            TimestampRange::all(),
        )
        .unwrap();
    assert_eq!(got.len(), 4, "no rows lost while a sibling series was failing");
}

/// Recursive directory copy for the fault-injection above (no external dep).
fn copy_tree(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let dst = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_tree(&e.path(), &dst);
        } else {
            std::fs::copy(e.path(), dst).unwrap();
        }
    }
}

/// `target_bytes` must BOUND a compaction pass, not merely describe its ambitions.
///
/// the CI box, 2026-08-04: the planner took every part of a `date=` as one merge and decoded them all
/// into Arrow before writing — 3,634 parts, 658 MB of zstd Parquet, in a 4 GB cgroup. The OOM
/// killer took the recorder down twice, and the second kill left a lock behind that wedged every
/// restart for 11 h. `target_bytes` was plumbed from the profile's `target_mb` all the way into
/// `CompactionConfig` and then never read.
#[test]
fn compaction_splits_a_date_into_merges_bounded_by_max_merge_rows() {
    let dir = tempfile::tempdir().unwrap();
    let df = HistoryStoreDataFusion::open(dir.path()).unwrap();
    for c in 0..8i64 {
        let batch: Vec<Bar> =
            (0..5).map(|i| bar((c * 5 + i) * 1000, 100.0 + (c * 5 + i) as f64)).collect();
        df.append_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            &batch,
            Some(&format!("b{c}")),
        )
        .unwrap();
    }
    let series = bars_series(dir.path());
    assert_eq!(count_parquets(&series), 8, "eight same-day fragments");
    let before = df
        .load_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            TimestampRange::all(),
        )
        .unwrap();

    // 40 rows across 8 equal parts, with room for 10 rows per merge: several merges, not one.
    let config = CompactionConfig { target_bytes: 1 << 20, min_parts: 3, max_merge_rows: 10 };
    let rep =
        df.compact_series(StoreKindId::Bar, "binance", "BTCUSDT", Some("1m"), &config).unwrap();

    assert_eq!(rep.parts_merged, 8, "every fragment was still compacted");
    assert!(
        rep.parts_written > 1,
        "the whole date merged as ONE part despite a row budget a quarter its size — the merge is \
         unbounded, and its peak memory is whatever the biggest date happens to be"
    );
    assert_eq!(rep.rows, 40);
    assert!(count_parquets(&series) < 8, "compaction still reduced the part count");
    assert_bars_bit_eq(
        &before,
        &df.load_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            TimestampRange::all(),
        )
        .unwrap(),
    );
}

/// The same date under a budget that comfortably fits it merges as ONE part — a memory bound must
/// not fragment a series it was never meant to constrain.
#[test]
fn compaction_within_the_row_budget_still_merges_a_date_whole() {
    let dir = tempfile::tempdir().unwrap();
    let df = HistoryStoreDataFusion::open(dir.path()).unwrap();
    for c in 0..8i64 {
        let batch: Vec<Bar> =
            (0..5).map(|i| bar((c * 5 + i) * 1000, 100.0 + (c * 5 + i) as f64)).collect();
        df.append_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            &batch,
            Some(&format!("b{c}")),
        )
        .unwrap();
    }
    let config = CompactionConfig { min_parts: 3, ..Default::default() };
    let rep =
        df.compact_series(StoreKindId::Bar, "binance", "BTCUSDT", Some("1m"), &config).unwrap();
    assert_eq!(rep.parts_merged, 8);
    assert_eq!(rep.parts_written, 1, "40 rows against the 1,000,000-row default is one merge");
}

/// Overwrite every `.parquet` part under `dir` with bytes no reader can decode.
fn corrupt_parts(dir: &std::path::Path) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            corrupt_parts(&p);
        } else if p.extension().is_some_and(|x| x == "parquet") {
            std::fs::write(&p, b"not a parquet file").unwrap();
        }
    }
}

/// A compaction REFUSED at its publish lock removes its unpublished merge output.
///
/// The merge runs unlocked and writes a `_tmp-merge-part-c…` file; the publish then takes the series
/// lock again. When that lock times out (a busy appender: the store race flake of #5103), the pass
/// returns the error, and it used to leave the merge output on disk. Nothing else deletes one:
/// `crates/vike-store/src/datafusion_hist/manifest/from_parts.rs`'s `MERGE_TMP_PREFIX` says why no
/// sweep may, and under contention the next pass names its output after a newer manifest version, so
/// every refusal leaked one file.
///
/// The refusal is forced, not raced for: the compactor parks after its merge
/// (`set_pause_in_merge_for_test`) while this thread takes the OS lock on the series'
/// `_manifest.lock` itself, so the publish spins its whole ~4 s budget out.
#[test]
fn a_compaction_refused_at_its_publish_lock_leaves_no_merge_output() {
    let dir = tempfile::tempdir().unwrap();
    let df = std::sync::Arc::new(HistoryStoreDataFusion::open(dir.path()).unwrap());
    let interval = BarInterval::Time { count: 1, unit: TimeUnit::Minute };
    for c in 0..4i64 {
        let batch: Vec<Bar> = (0..5).map(|i| bar((c * 5 + i) * 1000, 100.0)).collect();
        df.append_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            interval,
            &batch,
            Some(&format!("b{c}")),
        )
        .unwrap();
    }
    let series = bars_series(dir.path());
    assert_eq!(count_parquets(&series), 4);

    let (parked_tx, parked_rx) = std::sync::mpsc::channel::<()>();
    let (resume_tx, resume_rx) = std::sync::mpsc::channel::<()>();
    df.set_pause_in_merge_for_test(parked_tx, resume_rx);
    let config = CompactionConfig { target_bytes: 1 << 20, min_parts: 3, ..Default::default() };
    let c = std::sync::Arc::clone(&df);
    let compactor = std::thread::spawn(move || {
        c.compact_series(StoreKindId::Bar, "binance", "BTCUSDT", Some("1m"), &config)
    });
    parked_rx
        .recv_timeout(std::time::Duration::from_secs(60))
        .expect("the compactor never reached the post-merge window");
    assert_eq!(count_parquets(&series), 5, "four inputs plus the unpublished merge output");

    let held = std::fs::OpenOptions::new().write(true).open(series.join("_manifest.lock")).unwrap();
    held.lock().unwrap();
    resume_tx.send(()).unwrap();
    let refused = compactor.join().expect("compactor panicked");
    held.unlock().unwrap();

    let err = refused.expect_err("the publish lock was held for its whole spin");
    assert!(err.to_string().contains("timeout acquiring series lock"), "{err}");
    assert_eq!(
        count_parquets(&series),
        4,
        "a compaction refused at its publish lock left its unpublished merge output on disk"
    );
    let rows = df.load_bars(
        SeriesOrigin::venue(Venue::Binance),
        "BTCUSDT",
        interval,
        TimestampRange::all(),
    );
    assert_eq!(rows.unwrap().len(), 20, "the four inputs are still the series");
}
