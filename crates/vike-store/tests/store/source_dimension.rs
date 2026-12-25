//! The `source=` path segment, identity only.

use std::path::{Path, PathBuf};
use vike_marketdata::interval::BarInterval;
use vike_marketdata::interval::TimeUnit;
use vike_model::SeriesOrigin;
use vike_model::Venue;

use vike_data::store::removal::{SeriesSelector, execute_removal, plan_removal};
use vike_data::{HistoryStore, SeriesId, TimestampRange};
use vike_model::StoreKindId;
use vike_store::HistoryStoreDataFusion;

use crate::common::{DAY, bar, bars_id, qt};

// ============================ the `source=` dimension — IDENTITY ONLY ============================
//
// Stages 0-3 of `docs/superpowers/specs/2026-09-07-store-source-dimension-design.md`, accepted by
// the owner 2026-09-22. They add the fifth identity dimension: `for_source` does not exist and the
// one-leaf-or-REFUSE read rule is not built (decision 0193's "Built" section says why). The tests of
// this first section reach a `source=` leaf by MOVING a written one into place, which is precisely the
// rename `split_series_by_source` will perform when stage 6 is authorised; the verbs that name a lane
// have their section at the end.
//
// What they prove is the identity half end to end: a leaf carrying the segment is WALKED, PARSED
// back into an id that carries the lane, and addressed again through every `SeriesId`-taking verb.
// That is what makes `series_coverage`, `series_gaps`, `delete_series`, `rebuild_series_manifest`,
// compaction and retention correct for a sourced leaf with no signature change anywhere.

/// Rehouse a written per-symbol leaf under a `source=` lane, returning its new directory.
///
/// `kind=k/venue=v/symbol=s[/interval=i]` becomes
/// `kind=k/venue=v/source=<lane>/symbol=s[/interval=i]`. Spelled with path joins rather than
/// through the store, because the store deliberately offers no way to do it (see the section
/// header).
fn rehouse_under_source(root: &Path, id: &SeriesId, lane: &str) -> PathBuf {
    let venue = root.join(format!("kind={}", id.kind)).join(format!("venue={}", id.venue));
    let mut from = venue.join(format!("symbol={}", id.symbol));
    let mut to = venue.join(format!("source={lane}")).join(format!("symbol={}", id.symbol));
    if let Some(iv) = &id.interval {
        from = from.join(format!("interval={iv}"));
        to = to.join(format!("interval={iv}"));
    }
    std::fs::create_dir_all(to.parent().expect("a source= parent")).unwrap();
    std::fs::rename(&from, &to).unwrap();
    to
}

/// **The POSITION pin.** `source=` sits directly under `venue=` and ABOVE `symbol=`, and the
/// placement is forced rather than chosen: `find_manifest_series_dirs` stops descending at the
/// first `_manifest.json`, so a `source=` segment BELOW the leaf would be hidden by the legacy
/// sourceless series above it — never listed, never compacted, never pruned, never shown.
///
/// ⚠ **Read the two halves apart, because the first one cannot fail on its own.** The segment-order
/// assertion reads a path THIS FILE built, so it states the contract and tests nothing — MEASURED:
/// with `series_dir` mutated to append `source=` BELOW the leaf, that assertion still passed. What
/// puts the BUILDER on the hook is the `series_coverage` read at the end: it resolves through
/// `series_dir_of`, so a builder that places the segment anywhere else addresses a directory that
/// does not exist, `read_manifest` answers EMPTY for a missing dir rather than failing, and the
/// coverage comes back as zero rows. The parser cannot be the witness here either — it is
/// ORDER-AGNOSTIC by construction and parses either layout happily.
#[test]
fn the_source_segment_sits_directly_under_venue() {
    let dir = tempfile::tempdir().unwrap();
    let store = HistoryStoreDataFusion::open(dir.path()).unwrap();
    store
        .append_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            &[bar(0, 1.0)],
            Some("k1"),
        )
        .unwrap();
    let id = bars_id();
    let leaf = rehouse_under_source(dir.path(), &id, "venue");

    let rel = leaf.strip_prefix(dir.path()).unwrap();
    let segments: Vec<String> =
        rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    assert_eq!(
        segments,
        vec!["kind=bar", "venue=binance", "source=venue", "symbol=BTCUSDT", "interval=1m"],
        "the order is the CONTRACT — this half states it; the coverage read below tests it"
    );

    // The store finds that leaf and reads its lane back off the path.
    let listed = store.list_series().unwrap();
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(listed[0], id.clone().with_source("venue"));
    // The ANTI-VACUITY control: the same id WITHOUT the lane is a different series, and it is gone.
    assert_ne!(listed[0], id);

    // ...and THIS is the half that bites: `series_coverage` takes a `SeriesId` and resolves it
    // through `series_dir_of`, so it reads the row above only if the builder puts `source=` exactly
    // where this test's own path does.
    assert_eq!(
        store.series_coverage(&listed[0]).unwrap().rows,
        1,
        "the builder addressed a different directory than the one holding the rows"
    );
}

/// **The both-layouts walk.** A legacy sourceless leaf and a sourced sibling under ONE `venue=` are
/// BOTH returned. This is the regression test for the invisibility the placement avoids.
#[test]
fn a_sourced_leaf_and_its_legacy_sibling_are_both_walked() {
    let dir = tempfile::tempdir().unwrap();
    let store = HistoryStoreDataFusion::open(dir.path()).unwrap();
    store
        .append_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            &[bar(0, 1.0)],
            Some("k1"),
        )
        .unwrap();
    rehouse_under_source(dir.path(), &bars_id(), "vikearchive");
    // A second, sourceless copy of the SAME series, written the ordinary way after the move.
    store
        .append_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            &[bar(60_000, 2.0)],
            Some("k2"),
        )
        .unwrap();

    let listed = store.list_series().unwrap();
    assert_eq!(
        listed,
        vec![bars_id(), bars_id().with_source("vikearchive")],
        "both leaves are walked, and they are two DIFFERENT series"
    );
    // Each addresses its OWN rows through the id — the whole point of the dimension, and the thing
    // a `source` COLUMN could not have given: two producers would still share one leaf, one
    // manifest, one commit log and one lock.
    assert_eq!(store.series_coverage(&listed[0]).unwrap().rows, 1);
    assert_eq!(store.series_coverage(&listed[1]).unwrap().rows, 1);
    assert_ne!(
        store.series_coverage(&listed[0]).unwrap().first_timestamp,
        store.series_coverage(&listed[1]).unwrap().first_timestamp,
        "the two coverages must come from different leaves, or this test proves nothing"
    );
}

/// **Every `SeriesId`-taking verb addresses the sourced leaf**, because they all resolve through
/// `series_dir_of`. `delete_series` is the sharp end: it is a `remove_dir_all`, so a wrong path
/// here either deletes the wrong series or silently deletes nothing and returns `Ok`.
#[test]
fn deleting_one_lane_leaves_the_other_intact() {
    let dir = tempfile::tempdir().unwrap();
    let store = HistoryStoreDataFusion::open(dir.path()).unwrap();
    store
        .append_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            &[bar(0, 1.0)],
            Some("k1"),
        )
        .unwrap();
    rehouse_under_source(dir.path(), &bars_id(), "vikearchive");
    store
        .append_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            &[bar(60_000, 2.0)],
            Some("k2"),
        )
        .unwrap();

    let sourced = bars_id().with_source("vikearchive");
    store.delete_series(&sourced).unwrap();
    assert_eq!(store.list_series().unwrap(), vec![bars_id()], "only the lane named was removed");
    assert_eq!(store.series_coverage(&bars_id()).unwrap().rows, 1, "the survivor still reads");

    // ...and the inverse, so this is not "delete_series removes whatever it finds": the lane that
    // no longer exists is a no-op rather than a hit on the sourceless leaf beside it.
    store.delete_series(&sourced).unwrap();
    assert_eq!(store.list_series().unwrap(), vec![bars_id()]);
}

/// **BYTE-IDENTICAL, stated as a test.** A store written through the verbs that name no lane contains
/// NO `source=` directory and every id it lists is sourceless — the claim these stages rest on, which
/// is otherwise only an argument about call sites.
#[test]
fn a_verb_that_names_no_lane_creates_no_source_segment() {
    let dir = tempfile::tempdir().unwrap();
    let store = HistoryStoreDataFusion::open(dir.path()).unwrap();
    store
        .append_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            &[bar(0, 1.0)],
            Some("k1"),
        )
        .unwrap();
    store
        .append_quotes(SeriesOrigin::venue(Venue::Binance), "BTCUSDT", &[qt(1, 0.5)], Some("q1"))
        .unwrap();
    let mut grouped = qt(2, 0.6);
    grouped.symbol = "AAA".into(); // a grouped part tells rows apart by this column and refuses an empty one
    store.append_quotes_grouped("polymarket", "btc-5m", &[grouped], Some("g1")).unwrap();

    let listed = store.list_series().unwrap();
    // Anti-vacuity: an empty store would satisfy every assertion below.
    assert_eq!(listed.len(), 3, "{listed:?}");
    for id in &listed {
        assert_eq!(id.source, None, "{id:?} was written by a verb that names no lane");
    }
    let mut dirs = Vec::new();
    walk_dirs(dir.path(), &mut dirs);
    assert!(dirs.len() >= 6, "the directory walk collapsed to {dirs:?}");
    let sourced: Vec<&PathBuf> = dirs
        .iter()
        .filter(|p| {
            p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("source="))
        })
        .collect();
    assert!(sourced.is_empty(), "a write verb created a `source=` directory: {sourced:?}");
}

/// Every directory under `root`, recursively — the test-side twin of the store's own walk, spelled
/// here so the assertion above reads the REAL tree rather than the store's view of it.
fn walk_dirs(root: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(root) else { return };
    for e in rd.flatten() {
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            out.push(e.path());
            walk_dirs(&e.path(), out);
        }
    }
}

// ================ the verbs that name a lane: `append_quotes_sourced` and its read ===================

const LANE: &str = "recorder";
const VENUE: SeriesOrigin = SeriesOrigin::venue(Venue::Dukascopy);
const SYMBOL: &str = "EURUSD";

fn archive_id() -> SeriesId {
    SeriesId::per_symbol(StoreKindId::Quote, VENUE, SYMBOL, None)
}

fn lane_id() -> SeriesId {
    archive_id().with_source(LANE)
}

fn lane_dir(root: &Path) -> PathBuf {
    root.join("kind=quote")
        .join(format!("venue={VENUE}"))
        .join(format!("source={LANE}"))
        .join(format!("symbol={SYMBOL}"))
}

fn archive_dir(root: &Path) -> PathBuf {
    root.join("kind=quote").join(format!("venue={VENUE}")).join(format!("symbol={SYMBOL}"))
}

/// One flush of the recorder's tape: the key shape `RecorderSink` spends.
fn flush(store: &HistoryStoreDataFusion, ts: i64, seq: u64) -> usize {
    let key = format!("live-{VENUE}-{SYMBOL}-quote-{ts}-{ts}-{seq}");
    store.append_quotes_sourced(VENUE.word(), LANE, SYMBOL, &[qt(ts, 1.1)], Some(&key)).unwrap()
}

/// **The rows land under `source=` and nowhere else, idempotent by key, and a read that names the lane
/// decodes them.** A sourceless read sees none of them.
#[test]
fn the_lane_verb_writes_only_its_own_leaf_and_the_rows_decode() {
    let dir = tempfile::tempdir().unwrap();
    let store = HistoryStoreDataFusion::open(dir.path()).unwrap();
    let rows = [qt(1, 1.1), qt(2, 1.2)];
    let key = "live-dukascopy-EURUSD-quote-1-2-0";

    assert_eq!(
        store.append_quotes_sourced(VENUE.word(), LANE, SYMBOL, &rows, Some(key)).unwrap(),
        2
    );
    assert_eq!(
        store.append_quotes_sourced(VENUE.word(), LANE, SYMBOL, &rows, Some(key)).unwrap(),
        0
    );

    assert!(lane_dir(dir.path()).join("_manifest.json").exists());
    assert_eq!(store.list_series().unwrap(), vec![lane_id()]);
    assert_eq!(store.series_coverage(&lane_id()).unwrap().rows, 2);
    assert_eq!(store.series_commits(&lane_id()).unwrap(), vec![key.to_string()]);
    assert!(store.scan_quotes(VENUE, SYMBOL, TimestampRange::all()).unwrap().is_empty());

    let read =
        store.scan_quotes_sourced_capped(VENUE, LANE, SYMBOL, TimestampRange::all(), None).unwrap();
    assert_eq!(read.iter().map(|q| (q.timestamp, q.bid)).collect::<Vec<_>>(), [(1, 1.1), (2, 1.2)]);
    assert!(read.iter().all(|q| q.symbol == SYMBOL), "the leaf's symbol is put back on each row");
}

/// **A read of a lane honours the range and the budget, a lane the store does not hold is the missing
/// series' empty answer, and a word that is no lane is refused**: it would become a directory name. A store
/// with no lanes refuses rather than answering an empty tape.
#[test]
fn a_sourced_read_is_bounded_and_refuses_a_word_that_is_no_lane() {
    let dir = tempfile::tempdir().unwrap();
    let store = HistoryStoreDataFusion::open(dir.path()).unwrap();
    for day in 1..=3 {
        flush(&store, day * DAY, day as u64);
    }
    let read = |range, budget| {
        let rows = store.scan_quotes_sourced_capped(VENUE, LANE, SYMBOL, range, budget).unwrap();
        rows.iter().map(|q| q.timestamp).collect::<Vec<_>>()
    };
    assert_eq!(read(TimestampRange { start: Some(2 * DAY), end: Some(2 * DAY) }, None), [2 * DAY]);
    let head = read(TimestampRange::all(), Some(1));
    assert!(head.len() < 3 && head[0] == DAY, "a head of the tape: {head:?}");

    let other =
        store.scan_quotes_sourced_capped(VENUE, "pmxt", SYMBOL, TimestampRange::all(), None);
    assert!(other.unwrap().is_empty(), "declared, and this store holds no such lane");
    for lane in ["../up", "Recorder", "nobody", ""] {
        let why = store
            .scan_quotes_sourced_capped(VENUE, lane, SYMBOL, TimestampRange::all(), None)
            .unwrap_err()
            .to_string();
        assert!(why.contains("not a lane the store declares"), "{lane:?}: {why}");
    }
    let why = store
        .scan_quotes_sourced_capped(VENUE, LANE, "../../up", TimestampRange::all(), None)
        .unwrap_err()
        .to_string();
    assert!(why.contains("cannot be a store key"), "{why}");

    let why = vike_data::HistoryStoreMemory::default()
        .scan_quotes_sourced_capped(VENUE, LANE, SYMBOL, TimestampRange::all(), None)
        .unwrap_err()
        .to_string();
    assert!(why.contains("cannot read a lane"), "{why}");
}

/// A symbol the store cannot name and a lane it does not declare are both refused before anything is
/// created. The slashed name is a real key of this venue (a CFD): the recorder must never reach here
/// with one (the followed-keys resolver skips it), and if it does, nothing lands under a wrong path.
#[test]
fn the_lane_verb_refuses_a_hostile_symbol_and_an_undeclared_lane() {
    let dir = tempfile::tempdir().unwrap();
    let store = HistoryStoreDataFusion::open(dir.path()).unwrap();
    let rows = [qt(1, 1.1)];

    let why = store
        .append_quotes_sourced(VENUE.word(), LANE, "COPPER.CMD/USD", &rows, Some("k"))
        .unwrap_err()
        .to_string();
    assert!(why.contains("cannot be a store key"), "{why}");
    for lane in ["../up", "Recorder", "nobody", ""] {
        let why = store
            .append_quotes_sourced(VENUE.word(), lane, SYMBOL, &rows, Some("k"))
            .unwrap_err()
            .to_string();
        assert!(why.contains("not a lane the store declares"), "{lane:?}: {why}");
    }
    assert!(store.list_series().unwrap().is_empty());
}

/// **A crash between the WAL and the publish is replayed into the LANE on the next open**, and never
/// into the sourceless leaf: the WAL lives in the leaf it belongs to.
#[test]
fn a_crash_before_the_publish_is_replayed_into_the_lane() {
    let dir = tempfile::tempdir().unwrap();
    {
        let store = HistoryStoreDataFusion::open(dir.path()).unwrap();
        store.set_skip_publish_for_test(true);
        flush(&store, 5, 0);
        assert_eq!(store.series_coverage(&lane_id()).unwrap().rows, 0, "nothing was published");
    }
    let store = HistoryStoreDataFusion::open(dir.path()).unwrap();
    assert_eq!(store.series_coverage(&lane_id()).unwrap().rows, 1);
    assert_eq!(store.series_coverage(&archive_id()).unwrap().rows, 0);
}

/// **`inventory` and `coverage_report` answer for what a read can read; `list_series` is the whole
/// tree.** Every planner, verdict and picker reads the first two, so a lane changes none of their
/// answers: the archive holds days 1 and 3, the lane days 1 to 3, and day 2 is still a hole of the
/// quote series. On the fold this replaced, `join_coverage` kept whichever series came last, so the
/// lane's days replaced the archive's and the hole was gone.
#[test]
fn a_lane_changes_neither_the_inventory_nor_the_coverage_report() {
    let dir = tempfile::tempdir().unwrap();
    let store = HistoryStoreDataFusion::open(dir.path()).unwrap();
    for (day, key) in [(1, "a1"), (3, "a3")] {
        store.append_quotes(VENUE, SYMBOL, &[qt(day * DAY, 1.1)], Some(key)).unwrap();
    }
    for day in 1..=3 {
        flush(&store, day * DAY, day as u64);
    }

    assert_eq!(store.list_series().unwrap(), vec![archive_id(), lane_id()]);
    let inventory = store.inventory().unwrap();
    assert_eq!(inventory.len(), 1, "{inventory:?}");
    assert_eq!((inventory[0].0.clone(), inventory[0].1.rows), (archive_id(), 2));

    let report = store.coverage_report().unwrap();
    assert_eq!(report.len(), 1, "{report:?}");
    let quotes = &report[0].kinds[&StoreKindId::Quote];
    assert_eq!(quotes.present, [1, 3], "the archive's days, not the lane's");
    assert_eq!(quotes.gaps, [(2, 2)], "a day only the lane holds is a hole of the quote series");
}

/// **A removal aimed at the quote series selects the sourceless leaf and leaves the lane.** It is the
/// remedy `crates/vike-backfill/src/venues/dukascopy/report.rs`'s `refusal_remedy` prints for a refused
/// supersede: `--produced-by dukascopy` must not be refused over the recorder's `live-` keys.
#[test]
fn the_documented_removal_of_the_archive_series_passes_and_keeps_the_lane() {
    let dir = tempfile::tempdir().unwrap();
    let store = HistoryStoreDataFusion::open(dir.path()).unwrap();
    store.append_quotes(VENUE, SYMBOL, &[qt(DAY, 1.1)], Some("dukascopy:EURUSD:1-2")).unwrap();
    flush(&store, DAY, 0);

    let mut selector = SeriesSelector::new(StoreKindId::Quote, VENUE);
    selector.symbol = Some(SYMBOL.to_string());
    let plan = plan_removal(&store, &selector, Some("dukascopy")).unwrap();
    assert_eq!(plan.series.iter().map(|s| s.id.clone()).collect::<Vec<_>>(), [archive_id()]);
    assert!(plan.verdict().is_ok(), "{:?}", plan.verdict());

    execute_removal(&store, &plan).unwrap();
    assert_eq!(store.list_series().unwrap(), vec![lane_id()], "only the archive's leaf went");
    assert_eq!(store.series_coverage(&lane_id()).unwrap().rows, 1);
}

/// **A removal that names the lane plans the lane, asserts over its keys, and takes it alone**, with the
/// archive's leaf left byte for byte; the plan says which series it is, and a sweep of a venue's lanes takes
/// them with no sourceless series among them.
#[test]
fn a_removal_that_names_the_lane_takes_the_lane_and_leaves_the_archive() {
    let dir = tempfile::tempdir().unwrap();
    let store = HistoryStoreDataFusion::open(dir.path()).unwrap();
    store.append_quotes(VENUE, SYMBOL, &[qt(DAY, 1.1)], Some("dukascopy:EURUSD:1-2")).unwrap();
    flush(&store, DAY, 0);
    let manifest = archive_dir(dir.path()).join("_manifest.json");
    let archive_before = std::fs::read(&manifest).unwrap();

    let mut selector = SeriesSelector::new(StoreKindId::Quote, VENUE);
    selector.symbol = Some(SYMBOL.to_string());
    selector.source = Some(LANE.to_string());
    assert!(!selector.is_sweep(), "a fully named lane needs no assertion");

    let plan = plan_removal(&store, &selector, None).unwrap();
    assert_eq!(plan.series.iter().map(|s| s.id.clone()).collect::<Vec<_>>(), [lane_id()]);
    assert_eq!((plan.rows(), plan.series[0].commits.len()), (1, 1), "the lane's own facts");
    assert!(plan.lines().iter().any(|l| l.contains("source=recorder/symbol=EURUSD")));

    // The verdict reads the lane's keys: the archive's prefix is refused, the recorder's satisfied.
    let refused = plan_removal(&store, &selector, Some("dukascopy")).unwrap();
    assert!(refused.verdict().is_err(), "the lane's keys are `live-`, not the archive's");
    assert!(execute_removal(&store, &refused).is_err());
    assert_eq!(store.series_coverage(&lane_id()).unwrap().rows, 1, "a refusal deleted nothing");

    selector.symbol = None;
    assert!(selector.is_sweep());
    let sweep = plan_removal(&store, &selector, Some("live-")).unwrap();
    assert!(sweep.verdict().is_ok(), "{:?}", sweep.verdict());
    assert_eq!(sweep.series.iter().map(|s| s.id.clone()).collect::<Vec<_>>(), [lane_id()]);
    execute_removal(&store, &sweep).unwrap();

    assert_eq!(store.list_series().unwrap(), vec![archive_id()], "only the lane's leaf went");
    assert_eq!(std::fs::read(&manifest).unwrap(), archive_before);
    assert_eq!(store.scan_quotes(VENUE, SYMBOL, TimestampRange::all()).unwrap().len(), 1);
}

// ==================== the bar lane: `append_bars_sourced` and its read ==========================

/// **A plain read answers the candle and a named read answers the lane**, for two versions of one
/// minute with different values. The lane's write touches no byte of the series beside it, a chart's
/// listing shows no lane, and a lane the store's table does not declare is refused both ways.
#[test]
fn two_versions_of_one_minute_read_apart() {
    const LANE: &str = vike_data::store::store_kind::AGGTRADES_LANE;
    let dir = tempfile::tempdir().unwrap();
    let store = HistoryStoreDataFusion::open(dir.path()).unwrap();
    let (venue, symbol, interval) = (
        SeriesOrigin::venue(Venue::Binance),
        "SOLUSDT.P",
        BarInterval::Time { count: 1, unit: TimeUnit::Minute },
    );
    let candle = bar(DAY, 100.0);
    let built = bar(DAY, 101.0);

    store.append_bars(venue, symbol, interval, std::slice::from_ref(&candle), Some("k")).unwrap();
    let candles = dir
        .path()
        .join("kind=bar/venue=binance/symbol=SOLUSDT.P/interval=1m")
        .join("_manifest.json");
    let before = std::fs::read(&candles).unwrap();

    let lane_key = Some("lane-k");
    let bars = std::slice::from_ref(&built);
    assert_eq!(
        store
            .append_bars_sourced(
                venue.word(),
                LANE,
                symbol,
                interval.word().as_str(),
                bars,
                lane_key
            )
            .unwrap(),
        1
    );
    assert_eq!(
        store
            .append_bars_sourced(
                venue.word(),
                LANE,
                symbol,
                interval.word().as_str(),
                bars,
                lane_key
            )
            .unwrap(),
        0,
        "idempotent by commit key, like every append"
    );

    let lane_leaf = dir.path().join("kind=bar/venue=binance/source=aggtrades/symbol=SOLUSDT.P");
    assert!(lane_leaf.join("interval=1m").join("_manifest.json").is_file(), "the lane's own leaf");
    assert_eq!(std::fs::read(&candles).unwrap(), before, "not a byte of the candles moved");

    assert_eq!(
        store.load_bars(venue, symbol, interval, TimestampRange::all()).unwrap(),
        vec![candle]
    );
    let named = store
        .load_bars_sourced_capped(venue, LANE, symbol, interval, TimestampRange::all(), None)
        .unwrap();
    assert_eq!(named, vec![built]);

    let id = SeriesId::per_symbol(StoreKindId::Bar, venue, symbol, Some(interval));
    assert!(store.list_series().unwrap().contains(&id.clone().with_source(LANE)));
    let inventory = store.inventory().unwrap();
    assert_eq!(inventory.iter().map(|(i, _)| i.clone()).collect::<Vec<_>>(), vec![id.clone()]);
    assert_eq!(store.series_coverage(&id.with_source(LANE)).unwrap().rows, 1);

    for refused in [
        store
            .append_bars_sourced(
                venue.word(),
                "nobody",
                symbol,
                interval.word().as_str(),
                &[],
                None,
            )
            .map(|_| ()),
        store
            .load_bars_sourced_capped(
                venue,
                "nobody",
                symbol,
                interval,
                TimestampRange::all(),
                None,
            )
            .map(|_| ()),
    ] {
        assert!(refused.unwrap_err().to_string().contains("not a lane the store declares"));
    }
}

/// **A user's lane is a lane** (decision 0268): `user-<label>` is written into its own leaf and read back by
/// naming it, the candles beside it untouched, and a label outside the grammar, or a lane spelled with a
/// `:` (a directory name Windows refuses), is refused both ways.
#[test]
fn a_user_lane_is_written_and_read_like_a_declared_one() {
    let dir = tempfile::tempdir().unwrap();
    let store = HistoryStoreDataFusion::open(dir.path()).unwrap();
    let (venue, symbol, interval) = (
        SeriesOrigin::venue(Venue::Binance),
        "SOLUSDT.P",
        BarInterval::Time { count: 1, unit: TimeUnit::Minute },
    );
    let lane = vike_data::store::store_kind::user_lane("my_file").unwrap();
    let theirs = bar(DAY, 99.0);
    store.append_bars(venue, symbol, interval, &[bar(DAY, 100.0)], Some("k")).unwrap();
    let bars = std::slice::from_ref(&theirs);
    assert_eq!(
        store
            .append_bars_sourced(
                venue.word(),
                &lane,
                symbol,
                interval.word().as_str(),
                bars,
                Some("u")
            )
            .unwrap(),
        1
    );

    let named = store
        .load_bars_sourced_capped(venue, &lane, symbol, interval, TimestampRange::all(), None)
        .unwrap();
    assert_eq!(named, vec![theirs]);
    assert_eq!(
        store.load_bars(venue, symbol, interval, TimestampRange::all()).unwrap()[0].close,
        100.0
    );
    let id = SeriesId::per_symbol(StoreKindId::Bar, venue, symbol, Some(interval));
    assert!(store.list_series().unwrap().contains(&id.with_source(lane.as_str())));

    let leaf = dir.path().join("kind=bar/venue=binance/source=user-my_file/symbol=SOLUSDT.P");
    assert!(leaf.join("interval=1m").join("_manifest.json").is_file(), "the lane's own leaf");

    for bad in ["user-My File", "user-", "user-a/b", "user:my_file", "user-my:file"] {
        for refused in [
            store
                .append_bars_sourced(venue.word(), bad, symbol, interval.word().as_str(), &[], None)
                .map(|_| ()),
            store
                .load_bars_sourced_capped(venue, bad, symbol, interval, TimestampRange::all(), None)
                .map(|_| ()),
        ] {
            let why = refused.unwrap_err().to_string();
            assert!(why.contains("not a lane the store declares"), "{bad:?}: {why}");
        }
    }
}

/// A lane the store holds nothing of is the missing series' answer: empty, from a store that has lanes.
/// A store with no lanes at all REFUSES rather than answering empty.
#[test]
fn a_store_that_cannot_read_a_lane_refuses_rather_than_answering_empty() {
    const LANE: &str = vike_data::store::store_kind::AGGTRADES_LANE;
    let dir = tempfile::tempdir().unwrap();
    let store = HistoryStoreDataFusion::open(dir.path()).unwrap();
    let answer = store.load_bars_sourced_capped(
        SeriesOrigin::venue(Venue::Binance),
        LANE,
        "X",
        BarInterval::Time { count: 1, unit: TimeUnit::Minute },
        TimestampRange::all(),
        None,
    );
    assert!(answer.unwrap().is_empty());

    // A store that implements no lane read: the trait's default. (`HistoryStoreMemory` holds bar lanes
    // since decision 0271, so it is not that store any more.)
    struct NoLanes;
    impl HistoryStore for NoLanes {
        vike_data::hist_store_stubs!(inert: all);
    }
    let answer = NoLanes.load_bars_sourced_capped(
        SeriesOrigin::venue(Venue::Binance),
        LANE,
        "X",
        BarInterval::Time { count: 1, unit: TimeUnit::Minute },
        TimestampRange::all(),
        None,
    );
    assert!(answer.unwrap_err().to_string().contains("cannot read a lane"));
}

/// The trades of a range folded into the lane: the sourceless series of bars gains nothing.
#[test]
fn trades_resample_into_the_lane_and_not_the_series_beside_it() {
    const LANE: &str = vike_data::store::store_kind::AGGTRADES_LANE;
    let dir = tempfile::tempdir().unwrap();
    let store = HistoryStoreDataFusion::open(dir.path()).unwrap();
    let tick = |ts, price| vike_marketdata::TickTrade {
        timestamp: ts,
        local_timestamp: 0,
        price,
        size: 2.0,
        is_buyer_maker: false,
        symbol: Default::default(),
    };
    let ticks = [tick(DAY, 10.0), tick(DAY + 1, 12.0), tick(DAY + 60_000, 11.0)];
    store.append_trades(SeriesOrigin::venue(Venue::Binance), "S", &ticks, Some("t")).unwrap();

    let range = TimestampRange::of(DAY, DAY + 86_399_999);
    let written = store
        .resample_trades_to_bars_sourced("binance", LANE, "S", "1m", range, Some("b"))
        .unwrap();
    assert_eq!(written, 2);
    let bars = store
        .load_bars_sourced_capped(
            SeriesOrigin::venue(Venue::Binance),
            LANE,
            "S",
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            TimestampRange::all(),
            None,
        )
        .unwrap();
    assert_eq!(
        (bars[0].open, bars[0].high, bars[0].close, bars[0].volume),
        (10.0, 12.0, 12.0, 4.0)
    );
    assert!(
        store
            .load_bars(
                SeriesOrigin::venue(Venue::Binance),
                "S",
                BarInterval::Time { count: 1, unit: TimeUnit::Minute },
                TimestampRange::all()
            )
            .unwrap()
            .is_empty()
    );
}
