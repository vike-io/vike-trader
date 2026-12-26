//! `kind=equity` HistoryStore series — the durable store for the equity sampler's output
//! (portfolio-observer PR-3 Task 2). Mirrors the `kind=properties` PIT-series precedent
//! (`symbol_properties_round_trip_and_as_of` et al. in `round_trip.rs`) with `kind="equity"`.
//!
//! Split into two halves so each stays testable in isolation: `datafusion_tests` proves the real
//! Parquet-backed round-trip plus the `compact_roundtrip` "equity" arm (the regression guard for the
//! hardcoded-kind-match gotcha); `memory_tests` proves [`vike_data::HistoryStoreMemory`]'s real (non-stub)
//! append/scan behavior.

use vike_model::EquitySample;

/// One equity-sample literal: `ts`/`equity`/`missing_prices` vary per call; venue/realized/
/// unrealized stay fixed so the round-trip assertions read tersely (mirrors the properties tests' `f1`/
/// `f2` literals).
fn sample(ts: i64, equity: f64, missing_prices: u32) -> EquitySample {
    EquitySample {
        timestamp: ts,
        venue: vike_model::EquitySeries::from_word("binance").unwrap(),
        equity,
        realized: 1.0,
        unrealized: 2.0,
        missing_prices,
    }
}

mod datafusion_tests {
    use super::sample;
    use vike_data::{HistoryStore, TimestampRange};
    use vike_model::{SeriesOrigin, Venue};
    use vike_store::{CompactionConfig, HistoryStoreDataFusion, MaintenanceConfig};

    #[test]
    fn equity_series_roundtrips_datafusion() {
        let dir = tempfile::tempdir().unwrap();
        let store = HistoryStoreDataFusion::open(dir.path()).unwrap();
        let rows = vec![sample(1, 100.0, 0), sample(2, 101.0, 1), sample(3, 102.0, 0)];
        assert_eq!(
            store
                .append_equity(SeriesOrigin::venue(Venue::User), "binance", &rows, Some("k1"))
                .unwrap(),
            3
        );

        let got = store
            .scan_equity(SeriesOrigin::venue(Venue::User), "binance", TimestampRange::all())
            .unwrap();
        assert_eq!(got, rows, "ts-ascending, values preserved");

        // a range that doesn't overlap any appended ts -> empty, not an error
        let empty = store
            .scan_equity(
                SeriesOrigin::venue(Venue::User),
                "binance",
                TimestampRange::of(1_000, 2_000),
            )
            .unwrap();
        assert!(empty.is_empty(), "non-overlapping range -> empty");
    }

    /// A LABELLED account's series is its own (the owner's per-account split, 2026-12-11): its word holds a `#`,
    /// which the `symbol=` directory takes and the read's URL percent-encodes, and it reads back as that account.
    /// A word that names no series refuses the read: the store cannot type it.
    #[test]
    fn a_labelled_accounts_series_round_trips_and_a_word_naming_none_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let store = HistoryStoreDataFusion::open(dir.path()).unwrap();
        let user = SeriesOrigin::venue(Venue::User);
        let rows = vec![sample(1, 100.0, 0), sample(2, 101.0, 1)];
        assert_eq!(store.append_equity(user, "binance#PERP", &rows, Some("alt")).unwrap(), 2);
        assert!(dir.path().join("kind=equity/venue=user/symbol=binance#PERP").is_dir());

        let got = store.scan_equity(user, "binance#PERP", TimestampRange::all()).unwrap();
        let alt = vike_model::EquitySeries::from_word("binance#PERP").unwrap();
        assert_eq!(got.iter().map(|r| r.venue).collect::<Vec<_>>(), [alt, alt]);
        assert_eq!(got.iter().map(|r| r.equity).collect::<Vec<_>>(), [100.0, 101.0]);
        // The default account's series is another one, and holds none of them.
        assert!(store.scan_equity(user, "binance", TimestampRange::all()).unwrap().is_empty());

        store.append_equity(user, "BTCUSDT", &rows, Some("not-a-series")).unwrap();
        let refused = store.scan_equity(user, "BTCUSDT", TimestampRange::all()).unwrap_err();
        assert!(refused.to_string().contains("names no equity series"), "{refused}");
    }

    /// Regression guard for the hardcoded `compact_roundtrip` kind match. `min_parts: 1` forces the
    /// single appended fragment through `compact_roundtrip` (the default `min_parts: 4` would never
    /// trigger compaction for one fragment, which would make this guard toothless — it would pass
    /// even without the arm).
    ///
    /// ⚠ HISTORY: the compaction dispatch now matches a `StoreKindId` exhaustively, so a missing arm
    /// is a COMPILE error; this paragraph records what one cost while it could still happen.
    ///
    /// ⚠ **The symptom of a missing arm is NOT an error.** This doc said the first
    /// `run_maintenance()` over any equity data "errors the WHOLE store" — true before
    /// `HistoryStoreDataFusion::run_maintenance` grew per-series isolation, and stale for every kind since.
    /// What actually happens, measured through the `"cohort"` arm on the CI box and pinned generally by
    /// `crates/vike-store/tests/store/compaction.rs`'s
    /// `one_broken_series_does_not_abort_maintenance_for_the_others`:
    /// `compact_roundtrip` returns `compaction: unknown series kind "equity"`, `run_maintenance`
    /// catches it PER SERIES, pushes a `MaintenanceReport::failed` row, logs one `warn!` and returns
    /// **`Ok`**.
    ///
    /// That is WORSE than the old claim, not milder. A store-wide `Err` stops the pass loudly and
    /// at once; this reports success while the equity series is never compacted again — the "parts
    /// piling up forever" failure the isolation's own comment describes, visible only to somebody
    /// who reads `report.failed` or greps a log. So both halves are asserted below: the part count
    /// says the work did not happen, the `failed` row says why.
    #[test]
    fn run_maintenance_handles_equity_series() {
        let dir = tempfile::tempdir().unwrap();
        let store = HistoryStoreDataFusion::open(dir.path()).unwrap();
        // Under the user venue: `portfolio` is no `SeriesOrigin` (no production writer; the typed data seam's
        // T13a), so the walk skips a leaf under it and maintenance never meets one.
        store
            .append_equity(
                SeriesOrigin::venue(Venue::User),
                "binance",
                &[sample(1, 100.0, 0)],
                Some("k"),
            )
            .unwrap();

        let config = MaintenanceConfig {
            compaction: CompactionConfig {
                target_bytes: 1 << 20,
                min_parts: 1,
                ..Default::default()
            },
            retention: None,
            retention_by_kind: Default::default(),
        };
        let report = store.run_maintenance(&config).unwrap();
        assert!(
            report.failed.is_empty(),
            "the equity series was SKIPPED by maintenance, and the pass still returned Ok: {:?}",
            report.failed
        );
        assert_eq!(report.compaction.parts_written, 1, "the equity series was actually compacted");

        // data survives the compaction round-trip
        let got = store
            .scan_equity(SeriesOrigin::venue(Venue::User), "binance", TimestampRange::all())
            .unwrap();
        assert_eq!(got, vec![sample(1, 100.0, 0)]);
    }
}

mod memory_tests {
    use super::sample;
    use vike_data::{HistoryStore, HistoryStoreMemory, TimestampRange};
    use vike_model::{SeriesOrigin, Venue};

    #[test]
    fn equity_series_roundtrips_memory() {
        let store = HistoryStoreMemory::default();
        let rows = vec![sample(1, 100.0, 0), sample(2, 101.0, 2)];
        store.append_equity(SeriesOrigin::venue(Venue::User), "TOTAL", &rows, None).unwrap();
        assert_eq!(
            store
                .scan_equity(SeriesOrigin::venue(Venue::User), "TOTAL", TimestampRange::all())
                .unwrap(),
            rows
        );

        // non-overlapping range -> empty
        let empty = store
            .scan_equity(
                SeriesOrigin::venue(Venue::User),
                "TOTAL",
                TimestampRange::of(1_000, 2_000),
            )
            .unwrap();
        assert!(empty.is_empty());
    }

    #[test]
    fn equity_series_commit_key_is_idempotent() {
        let store = HistoryStoreMemory::default();
        let rows = vec![sample(1, 100.0, 0)];
        assert_eq!(
            store
                .append_equity(SeriesOrigin::venue(Venue::User), "binance", &rows, Some("k"))
                .unwrap(),
            1
        );
        assert_eq!(
            store
                .append_equity(SeriesOrigin::venue(Venue::User), "binance", &rows, Some("k"))
                .unwrap(),
            0
        );
        assert_eq!(
            store
                .scan_equity(SeriesOrigin::venue(Venue::User), "binance", TimestampRange::all())
                .unwrap()
                .len(),
            1
        );
    }
}
