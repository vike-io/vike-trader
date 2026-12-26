//! `store compact` over a REAL scratch store, through the shipped binary: the repair of a bar series an
//! overlapping backfill stored twice (the CI box, 2026-12-15).

use vike_data::{HistoryStore, SeriesId, TimestampRange};
use vike_marketdata::Bar;
use vike_marketdata::interval::BarInterval;
use vike_model::{SeriesOrigin, StoreKindId, Venue};

use super::*;

const HOUR: i64 = 3_600_000;

/// The rehearsal writes nothing (and so does `--yes --dry-run`), `--yes` keeps one row per bar time, and
/// no read changes: a day of hours stored under two window keys goes from 48 rows to 24.
#[test]
fn compact_rehearses_then_keeps_one_row_per_bar_time_and_changes_no_read() {
    let dir = tempfile::tempdir().expect("a scratch directory");
    let root = dir.path().join("hist");
    let arg = root.to_str().expect("a UTF-8 path").to_string();
    let (origin, bar) =
        (SeriesOrigin::venue(Venue::Binance), BarInterval::from_word("1h").expect("1h"));
    let id = SeriesId::per_symbol(StoreKindId::Bar, origin, "BTCUSDT.P", Some(bar));
    let day: Vec<Bar> =
        (0..24).map(|h| Bar::ohlcv(h * HOUR, 100.0 + h as f64, 101.0, 99.0, 100.5, 1.0)).collect();
    let rows = || {
        let store = HistoryStoreDataFusion::open(&root).expect("open the scratch store");
        let read = store.load_bars(origin, "BTCUSDT.P", bar, TimestampRange::all()).unwrap();
        (store.series_facts(&id).unwrap().0.rows, read)
    };
    {
        let store = HistoryStoreDataFusion::open(&root).expect("open the scratch store");
        for key in ["window-a", "window-b"] {
            store.append_bars(origin, "BTCUSDT.P", bar, &day, Some(key)).unwrap();
        }
    }
    let (stored, read) = rows();
    assert_eq!((stored, read.len()), (48, 24), "the fixture is a day stored twice");

    for rest in [&[][..], &["--yes", "--dry-run"][..]] {
        let mut args = vec!["store", "compact", "binance:BTCUSDT.P:1h", "--store", &arg];
        args.extend_from_slice(rest);
        let out = run(&args);
        let stdout = stdout_of(&out);
        assert!(out.status.success(), "{args:?}: {}", stderr_of(&out));
        assert!(stdout.contains("24 older copies"), "the plan names what goes: {stdout}");
        assert!(stdout.contains("NOTHING WAS WRITTEN"), "{args:?}: {stdout}");
        assert_eq!(rows().0, 48, "{args:?} wrote");
    }

    let out = run(&["store", "compact", "binance:BTCUSDT.P:1h", "--store", &arg, "--yes"]);
    assert!(out.status.success(), "{}", stderr_of(&out));
    assert!(stdout_of(&out).contains("24 older copies dropped"), "{}", stdout_of(&out));
    assert_eq!(rows(), (24, read), "one row per bar time, and the read unchanged");
}

/// A series the store does not hold is refused, exit 2, and the root is not created.
#[test]
fn compact_refuses_a_series_not_stored_and_creates_nothing() {
    let dir = tempfile::tempdir().expect("a scratch directory");
    let never = dir.path().join("never");
    let never = never.to_str().expect("a UTF-8 path");
    let out = run(&["store", "compact", "binance:BTCUSDT.P:1h", "--store", never, "--yes"]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr_of(&out));
    assert!(!Path::new(never).exists(), "a refused compaction created its root");

    let (_guard, _root, arg) = seeded();
    let out = run(&["store", "compact", "binance:NOPE:1h", "--store", &arg, "--yes"]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr_of(&out));
    assert!(stderr_of(&out).contains("no bar series"), "{}", stderr_of(&out));
}
