//! `kind=perp_metrics` HistoryStore series — a perp's market facts (its funding rate, the price that
//! rate is valued at, its funding premium, its open interest; decision 0328), one row per producer per
//! timestamp. Mirrors the `kind=cohort` / `kind=exec_funding` precedents (`cohort_series.rs`,
//! `funding_series.rs`), split into `datafusion_tests` / `memory_tests` the same way.
//!
//! Three tests here carry weight nothing else in the tree does.
//!
//! * [`datafusion_tests::run_maintenance_handles_perp_metrics_series`] proves at RUNTIME that the
//!   `compact_roundtrip` dispatch has a working `"perp_metrics"` arm. `store_kind_gate.rs` is
//!   text-only, so it can see the arm's spelling and never its behaviour — and the measured symptom
//!   of a missing arm is NOT an error: `run_maintenance` catches it per series, returns **`Ok`**
//!   with a `MaintenanceReport::failed` row, and never compacts that series again.
//!   `cohort_series.rs`'s module doc carries the measurement and the fortnight behind it.
//! * [`datafusion_tests::two_producers_rows_at_one_ts_are_both_kept`] proves through the REAL store
//!   the property the reader's merge rule rests on: a funding row and an open-interest row at the SAME
//!   `ts` are two stored rows, kept through a compaction, never one replacing the other.
//! * [`datafusion_tests::a_zero_premium_survives_as_an_observation`] pins the one value most likely
//!   to be optimised into an absence. Zero is a REAL premium (the perp trading exactly at its
//!   oracle), so it must round-trip as a stored row rather than becoming a gap.

use vike_marketdata::PerpMetric;

/// A Hyperliquid funding hour. The venue's cadence is 1h, so the siblings below step by that.
const HOUR: i64 = 1_756_000_800_000;
const HOUR_MS: i64 = 3_600_000;

/// One perp observation of the funding collector: the rate and the premium.
fn metric(ts: i64, premium: f64) -> PerpMetric {
    PerpMetric {
        ts,
        funding_rate: Some(premium / 10.0),
        premium: Some(premium),
        ..PerpMetric::default()
    }
}

mod datafusion_tests {
    use super::{HOUR, HOUR_MS, metric};
    use vike_data::{HistoryStore, TimestampRange};
    use vike_marketdata::Bar;
    use vike_marketdata::PerpMetric;
    use vike_marketdata::interval::BarInterval;
    use vike_model::{SeriesOrigin, Venue};
    use vike_store::{CompactionConfig, HistoryStoreDataFusion, MaintenanceConfig};

    #[test]
    fn perp_metrics_series_roundtrips_datafusion() {
        let dir = tempfile::tempdir().unwrap();
        let store = HistoryStoreDataFusion::open(dir.path()).unwrap();
        // A real HL premium magnitude (~3e-4), its negative twin, and the boundary value.
        let rows = vec![
            metric(HOUR, 0.000_335_403_7),
            metric(HOUR + HOUR_MS, -0.000_623_610_9),
            metric(HOUR + 2 * HOUR_MS, 0.0),
        ];
        assert_eq!(
            store
                .append_perp_metrics(
                    SeriesOrigin::venue(Venue::Hyperliquid),
                    "BTC",
                    &rows,
                    Some("k1")
                )
                .unwrap(),
            3
        );

        let got = store
            .scan_perp_metrics(
                SeriesOrigin::venue(Venue::Hyperliquid),
                "BTC",
                TimestampRange::all(),
            )
            .unwrap();
        assert_eq!(got, rows, "ts-ascending; the sign and the full precision preserved");

        // a range that doesn't overlap any appended ts -> empty, not an error
        let empty = store
            .scan_perp_metrics(
                SeriesOrigin::venue(Venue::Hyperliquid),
                "BTC",
                TimestampRange::of(1_000, 2_000),
            )
            .unwrap();
        assert!(empty.is_empty(), "non-overlapping range -> empty");
    }

    /// ⚠ Zero is an OBSERVATION — the perp trading exactly at its oracle — not a missing value.
    /// The producer refuses to invent one for an absent premium precisely so a stored zero can be
    /// trusted, which only holds if a stored zero survives the round trip as a row.
    #[test]
    fn a_zero_premium_survives_as_an_observation() {
        let dir = tempfile::tempdir().unwrap();
        let store = HistoryStoreDataFusion::open(dir.path()).unwrap();
        let flat = metric(HOUR, 0.0);
        store
            .append_perp_metrics(
                SeriesOrigin::venue(Venue::Hyperliquid),
                "BTC",
                std::slice::from_ref(&flat),
                Some("k"),
            )
            .unwrap();

        let got = store
            .scan_perp_metrics(
                SeriesOrigin::venue(Venue::Hyperliquid),
                "BTC",
                TimestampRange::all(),
            )
            .unwrap();
        assert_eq!(got, vec![flat], "one row, not zero rows");
        assert_eq!(
            got[0].premium.map(f64::to_bits),
            Some(0.0_f64.to_bits()),
            "a stored zero, bit for bit"
        );
    }

    /// ⚠ THE property the reader's merge rule rests on (decision 0328's one producer per field): the
    /// funding collector's row and the panel's open-interest row at ONE `ts` are two stored rows, both
    /// read back and both kept through a compaction — a series of bars keeps one row per time, this kind
    /// keeps them all — and `vike_data::perp_metrics_log::merged_by_ts` reads them as one.
    #[test]
    fn two_producers_rows_at_one_ts_are_both_kept() {
        let dir = tempfile::tempdir().unwrap();
        let store = HistoryStoreDataFusion::open(dir.path()).unwrap();
        let origin = SeriesOrigin::venue(Venue::Hyperliquid);
        let funding = metric(HOUR, 0.000_335_403_7);
        let oi = PerpMetric { ts: HOUR, open_interest: Some(27_788.4), ..PerpMetric::default() };
        store
            .append_perp_metrics(origin, "BTC", std::slice::from_ref(&funding), Some("f"))
            .unwrap();
        store.append_perp_metrics(origin, "BTC", std::slice::from_ref(&oi), Some("p")).unwrap();
        let read = || store.scan_perp_metrics(origin, "BTC", TimestampRange::all()).unwrap();
        assert_eq!(read().len(), 2, "{:?}", read());

        let config = MaintenanceConfig {
            compaction: CompactionConfig {
                target_bytes: 1 << 20,
                min_parts: 1,
                ..Default::default()
            },
            retention: None,
            retention_by_kind: Default::default(),
        };
        store.run_maintenance(&config).unwrap();
        let after = read();
        assert_eq!(after.len(), 2, "a compaction keeps both rows: {after:?}");
        assert_eq!(
            vike_data::perp_metrics_log::merged_by_ts(&after),
            vec![PerpMetric { open_interest: Some(27_788.4), ..funding }]
        );
    }

    /// Batch-level idempotency: a re-run of the same window under the same key is a no-op, and a
    /// DIFFERENT key over the same rows appends again (the store never does per-row value dedup).
    #[test]
    fn perp_metrics_commit_key_is_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let store = HistoryStoreDataFusion::open(dir.path()).unwrap();
        let rows = vec![metric(HOUR, 0.0003), metric(HOUR + HOUR_MS, 0.0004)];

        assert_eq!(
            store
                .append_perp_metrics(
                    SeriesOrigin::venue(Venue::Hyperliquid),
                    "BTC",
                    &rows,
                    Some("w1")
                )
                .unwrap(),
            2
        );
        assert_eq!(
            store
                .append_perp_metrics(
                    SeriesOrigin::venue(Venue::Hyperliquid),
                    "BTC",
                    &rows,
                    Some("w1")
                )
                .unwrap(),
            0,
            "the same window twice is a no-op"
        );
        assert_eq!(
            store
                .scan_perp_metrics(
                    SeriesOrigin::venue(Venue::Hyperliquid),
                    "BTC",
                    TimestampRange::all()
                )
                .unwrap()
                .len(),
            2
        );
    }

    /// ⚠ A commit key is the SERIES' own: the funding collector writes `perp_metrics` rows under the same
    /// `funding_rate:…` text its funding BARS were written under before decision 0328
    /// (`crates/vike-data/src/store/store_kind.rs`'s `perp_metrics` row), so a window ingested as bars
    /// must not refuse the same window's rows. This proves the two key-spaces are independent in the real
    /// store.
    #[test]
    fn a_funding_bar_key_does_not_burn_the_same_key_in_perp_metrics() {
        let dir = tempfile::tempdir().unwrap();
        let store = HistoryStoreDataFusion::open(dir.path()).unwrap();
        let key = "funding_rate:hyperliquid:BTC:1-2";

        let bar = Bar {
            timestamp: HOUR,
            open: 0.0,
            high: 0.0,
            low: 0.0,
            close: 0.0,
            volume: 0.0,
            symbol: None,
        };
        store
            .append_bars(
                SeriesOrigin::venue(Venue::Hyperliquid),
                "BTC",
                BarInterval::Funding,
                std::slice::from_ref(&bar),
                Some(key),
            )
            .unwrap();

        // The SAME key text, in the perp_metrics series — as the producer builds it now — still writes.
        let row = metric(HOUR, 0.0003);
        assert_eq!(
            store
                .append_perp_metrics(
                    SeriesOrigin::venue(Venue::Hyperliquid),
                    "BTC",
                    std::slice::from_ref(&row),
                    Some(key),
                )
                .unwrap(),
            1,
            "the bar series' key must not have consumed the perp_metrics series' window"
        );
    }

    /// Regression guard for the hardcoded `compact_roundtrip` kind match. `min_parts: 1` forces the
    /// single appended fragment through it (the default `min_parts: 4` would never compact one
    /// fragment, making this guard toothless).
    ///
    /// ⚠ This is the arm's only RUNTIME guard — `store_kind_gate.rs` reads the dispatch as text.
    /// A missing arm makes `run_maintenance` return **`Ok`** with the series in
    /// `MaintenanceReport::failed` and never compacted, not an `Err`, so BOTH halves are asserted:
    /// the count alone says the work did not happen, the `failed` row says why.
    #[test]
    fn run_maintenance_handles_perp_metrics_series() {
        let dir = tempfile::tempdir().unwrap();
        let store = HistoryStoreDataFusion::open(dir.path()).unwrap();
        let rows: Vec<PerpMetric> = vec![metric(HOUR, 0.0003), metric(HOUR + HOUR_MS, -0.000_2)];
        store
            .append_perp_metrics(SeriesOrigin::venue(Venue::Hyperliquid), "BTC", &rows, Some("kp"))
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
            "the perp_metrics series was SKIPPED by maintenance, and the pass still returned Ok: \
             {:?}",
            report.failed
        );
        assert_eq!(
            report.compaction.parts_written, 1,
            "the perp_metrics series was actually compacted"
        );

        // Data survives the compaction round-trip: every column preserved through the `ctx=""`
        // re-encode, with the stable `(ts, 0)` sort keeping order across the merge.
        assert_eq!(
            store
                .scan_perp_metrics(
                    SeriesOrigin::venue(Venue::Hyperliquid),
                    "BTC",
                    TimestampRange::all()
                )
                .unwrap(),
            rows
        );
    }
}

mod memory_tests {
    use super::{HOUR, HOUR_MS, metric};
    use vike_data::{HistoryStore, HistoryStoreMemory, TimestampRange};
    use vike_model::{SeriesOrigin, Venue};

    #[test]
    fn perp_metrics_series_roundtrips_memory() {
        let store = HistoryStoreMemory::new();
        let rows = vec![metric(HOUR, 0.0003), metric(HOUR + HOUR_MS, -0.000_2)];
        assert_eq!(
            store
                .append_perp_metrics(
                    SeriesOrigin::venue(Venue::Hyperliquid),
                    "BTC",
                    &rows,
                    Some("k")
                )
                .unwrap(),
            2
        );
        assert_eq!(
            store
                .scan_perp_metrics(
                    SeriesOrigin::venue(Venue::Hyperliquid),
                    "BTC",
                    TimestampRange::all()
                )
                .unwrap(),
            rows
        );
        assert!(
            store
                .scan_perp_metrics(
                    SeriesOrigin::venue(Venue::Hyperliquid),
                    "ETH",
                    TimestampRange::all()
                )
                .unwrap()
                .is_empty()
        );
    }

    /// The double honours the same batch-level guard the real store does — including the
    /// empty-batch case, which must NOT burn the key or a later real append vanishes here while
    /// the durable store accepts it.
    #[test]
    fn perp_metrics_commit_key_is_idempotent_memory() {
        let store = HistoryStoreMemory::new();
        let rows = vec![metric(HOUR, 0.0003)];
        assert_eq!(
            store
                .append_perp_metrics(SeriesOrigin::venue(Venue::Hyperliquid), "BTC", &[], Some("k"))
                .unwrap(),
            0
        );
        assert_eq!(
            store
                .append_perp_metrics(
                    SeriesOrigin::venue(Venue::Hyperliquid),
                    "BTC",
                    &rows,
                    Some("k")
                )
                .unwrap(),
            1
        );
        assert_eq!(
            store
                .append_perp_metrics(
                    SeriesOrigin::venue(Venue::Hyperliquid),
                    "BTC",
                    &rows,
                    Some("k")
                )
                .unwrap(),
            0
        );
        assert_eq!(
            store
                .scan_perp_metrics(
                    SeriesOrigin::venue(Venue::Hyperliquid),
                    "BTC",
                    TimestampRange::all()
                )
                .unwrap(),
            rows
        );
    }

    /// A seeded series shows up in the double's inventory under its own kind — the fold every
    /// other kind is listed in, so an inventory view does not silently omit this one.
    #[test]
    fn a_seeded_perp_metrics_series_joins_the_memory_catalog() {
        let store = HistoryStoreMemory::new();
        store
            .append_perp_metrics(
                SeriesOrigin::venue(Venue::Hyperliquid),
                "BTC",
                &[metric(HOUR, 0.0003)],
                Some("k"),
            )
            .unwrap();
        let ids = store.list_series().unwrap();
        let found = ids
            .iter()
            .find(|s| s.kind == vike_model::StoreKindId::PerpMetrics)
            .expect("the perp_metrics series is listed");
        assert_eq!(found.venue.word(), "hyperliquid");
        assert_eq!(found.symbol, "BTC", "per-symbol: this kind has no grouped form");
        assert!(found.group.is_none());
    }
}
