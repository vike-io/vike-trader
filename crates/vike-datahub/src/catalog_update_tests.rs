use super::*;

use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use vike_catalog::{KeptListChanges, kept_changes_file, kept_file, kept_msgpack_file};
use vike_model::{Contract, Instrument, MS_PER_DAY, Venue};

use crate::catalog::{CatalogFn, CatalogTable};
use crate::instrument_lists::write_list;

/// A UTC midnight (day 20,765 of the epoch, in November 2026).
const T: i64 = 20_765 * MS_PER_DAY;

/// 03:10 UTC, the default minute.
const AT: u32 = 3 * 60 + 10;

fn row(venue: &str, symbol: &str, tick: f64) -> Instrument {
    let mut row = Instrument::new(
        Venue::from_word(venue).expect("a venue word"),
        symbol,
        "BTC",
        "USDT",
        Contract::CryptoSpot,
    );
    row.properties.tick_size = tick;
    row
}

/// What one venue's provider answers on each call, the calls counted.
struct Script {
    answer: Mutex<Result<Vec<Instrument>, String>>,
    calls: AtomicUsize,
}

impl Script {
    fn new(answer: Result<Vec<Instrument>, String>) -> Arc<Self> {
        Arc::new(Self { answer: Mutex::new(answer), calls: AtomicUsize::new(0) })
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

/// A lane with NO memo (a zero TTL) over one scripted provider per venue: every update asks it.
fn lane(venues: &[(&str, &Arc<Script>)]) -> Arc<CatalogLane> {
    let entries = venues
        .iter()
        .map(|(venue, script)| {
            let script = Arc::clone(script);
            let provider: CatalogFn = Box::new(move || {
                script.calls.fetch_add(1, Ordering::SeqCst);
                script.answer.lock().expect("lock").clone().map_err(Into::into)
            });
            ((*venue).to_string(), provider)
        })
        .collect();
    Arc::new(CatalogLane::new(CatalogTable::new(entries), Duration::ZERO))
}

/// `rows` written as `venue`'s whole kept list, at `T`, `added_by_operator` naming the operator's rows among them.
fn keep(dir: &Path, venue: &str, rows: Vec<Instrument>, added_by_operator: &[&str]) {
    let list = VenueInstrumentList {
        venue: venue.into(),
        refreshed_ms: Some(T),
        truncated: false,
        last_error: None,
        last_try_ms: Some(T),
        instruments: vike_catalog::spelled(rows),
        added_by_operator: added_by_operator.iter().map(|s| (*s).to_string()).collect(),
    };
    write_list(dir, &list).expect("written");
}

fn job(dir: &Path, lane: Arc<CatalogLane>) -> CatalogUpdate {
    CatalogUpdate {
        dir: dir.to_path_buf(),
        settings_dir: None,
        lane,
        at_minute: AT,
        push: Box::new(|_: Venue, _: &[String], _: i64| {}),
    }
}

/// The bytes of `venue`'s two list files: what a write would move.
fn list_bytes(dir: &Path, venue: &str) -> (Vec<u8>, Vec<u8>) {
    let read = |p: PathBuf| std::fs::read(p).expect("the file");
    (read(kept_msgpack_file(dir, venue)), read(kept_file(dir, venue)))
}

fn changes(dir: &Path, venue: &str) -> Option<KeptListChanges> {
    vike_catalog::read_kept_changes(dir, venue)
}

/// **A day with no difference writes NOTHING**: no file of differences, the list's files byte for byte as they were,
/// their modification times unmoved (no reader re-reads anything).
#[test]
fn a_day_with_no_difference_writes_nothing() {
    let dir = tempfile::tempdir().expect("temp");
    let rows = vec![row("bybit", "BTC", 0.1), row("bybit", "ETH", 0.01)];
    keep(dir.path(), "bybit", rows.clone(), &[]);
    let before = list_bytes(dir.path(), "bybit");
    let stamp = vike_catalog::kept_file_stamp(dir.path(), "bybit");
    let script = Script::new(Ok(rows));
    let update = job(dir.path(), lane(&[("bybit", &script)]));

    assert_eq!(update.update_venue("bybit"), VenueUpdate::Unchanged);
    assert_eq!(script.calls(), 1, "the venue was read");
    assert!(!kept_changes_file(dir.path(), "bybit").exists(), "no file of differences");
    assert_eq!(list_bytes(dir.path(), "bybit"), before, "the list untouched");
    assert_eq!(vike_catalog::kept_file_stamp(dir.path(), "bybit"), stamp, "no stamp moved");
}

/// **A changed tick writes ONE difference beside the list**: the list's files untouched, every reader reads the new
/// tick, and the same listing the next day writes nothing more.
#[test]
fn a_changed_tick_writes_one_difference() {
    let dir = tempfile::tempdir().expect("temp");
    keep(dir.path(), "bybit", vec![row("bybit", "BTC", 0.1), row("bybit", "ETH", 0.01)], &[]);
    let before = list_bytes(dir.path(), "bybit");
    let script = Script::new(Ok(vec![row("bybit", "BTC", 0.5), row("bybit", "ETH", 0.01)]));
    let update = job(dir.path(), lane(&[("bybit", &script)]));

    assert_eq!(update.update_venue("bybit"), VenueUpdate::Written(RowsUpdate::Written(1)));
    let written = changes(dir.path(), "bybit").expect("the differences");
    assert_eq!(written.rows.len(), 1, "{written:?}");
    assert_eq!(written.rows[0].raw_symbol, "BTC");
    assert!(written.delisted.is_empty());
    assert_eq!(list_bytes(dir.path(), "bybit"), before, "the whole list untouched");
    let read = read_kept_list(dir.path(), "bybit").expect("the list");
    assert_eq!(read.instruments[0].properties.tick_size, 0.5, "every reader reads the change");

    assert_eq!(update.update_venue("bybit"), VenueUpdate::Unchanged, "the next day: nothing more");
}

/// A row of `venue`'s `symbol` on the grid of `tick` and `lot`.
fn gridded(venue: &str, symbol: &str, tick: f64, lot: f64) -> Instrument {
    let mut row = row(venue, symbol, tick);
    row.properties.step_size = lot;
    row
}

/// **IG's gridless daily row leaves the recorded grid in place** (decision 0337: a listing row that states no tick or
/// lot is no fact), so nothing is written and a mount's start finds the grid it recorded, with no re-read; a listing
/// that states a DIFFERENT grid still writes it.
#[test]
fn a_gridless_listing_row_keeps_the_recorded_grid_and_a_new_grid_still_writes() {
    let dir = tempfile::tempdir().expect("temp");
    let epic = "CS.D.EURUSD.CFD.IP";
    keep(dir.path(), "ig", vec![gridded("ig", epic, 0.000_01, 1.0)], &[]);
    let script = Script::new(Ok(vec![row("ig", epic, 0.0)]));
    let update = job(dir.path(), lane(&[("ig", &script)]));

    assert_eq!(update.update_venue("ig"), VenueUpdate::Unchanged, "no grid stated, none wiped");
    assert!(!kept_changes_file(dir.path(), "ig").exists(), "nothing written");
    let read = read_kept_list(dir.path(), "ig").expect("the list");
    let grid = read.instruments[0].properties;
    assert_eq!((grid.tick_size, grid.step_size), (0.000_01, 1.0), "the recorded grid stands");

    *script.answer.lock().expect("lock") = Ok(vec![gridded("ig", epic, 0.000_1, 1.0)]);
    assert_eq!(update.update_venue("ig"), VenueUpdate::Written(RowsUpdate::Written(1)));
    let read = read_kept_list(dir.path(), "ig").expect("the list");
    assert_eq!(read.instruments[0].properties.tick_size, 0.000_1, "a stated grid is a fact");
}

/// **The venue's facts win over a listing that states another step** (the owner's rule of 2026-12-22: the real step
/// comes from the venue's facts). The listing says the tick is 0.001 and states no lot, as dukascopy's does, while the
/// venue's facts, recorded by the grid watch, say 0.0001 and a lot of 1. The daily update keeps the facts' tick and lot
/// and notes the listing's grid ONCE; the next day writes nothing, and the watch's next read of the same facts writes
/// nothing either. The tick never moves.
#[test]
fn the_facts_step_stays_put_across_a_daily_update_and_a_watch_pass() {
    use vike_gatewayhub_client::proto::{GridChange, GridChangeCause, GridStatus};
    let dir = tempfile::tempdir().expect("temp");
    let listed = row("bybit", "BTC", 0.001);
    keep(dir.path(), "bybit", vec![listed.clone()], &[]);
    let now = || read_kept_list(dir.path(), "bybit").expect("the list").instruments.remove(0);
    let name = vike_catalog::user_name_of_row(&now()).expect("a spelled row");
    let facts =
        vike_model::SymbolProperties { tick_size: 0.000_1, step_size: 1.0, ..Default::default() };
    let watch = GridChange {
        venue: Venue::Bybit,
        symbol: name,
        properties: facts,
        status: GridStatus::Listed,
        seen_ms: T,
        cause: GridChangeCause::Periodic,
        row: None,
    };
    let record =
        |change: &GridChange| crate::server::record_grid_change(dir.path(), change, &|_, _, _| {});
    assert_eq!(record(&watch), Ok(true), "the watch's read is recorded");
    assert!(now().grid_from_facts, "as the venue's facts");

    let script = Script::new(Ok(vec![listed]));
    let update = job(dir.path(), lane(&[("bybit", &script)]));
    assert_eq!(
        update.update_venue("bybit"),
        VenueUpdate::Written(RowsUpdate::Written(1)),
        "the disagreement is noted"
    );
    let noted = now();
    assert_eq!(
        (noted.properties.tick_size, noted.properties.step_size),
        (0.000_1, 1.0),
        "the facts' step"
    );
    assert_eq!(noted.listing_grid.map(|g| g.tick_size), Some(0.001), "the listing's tick, noted");
    assert_eq!(
        update.update_venue("bybit"),
        VenueUpdate::Unchanged,
        "noted once: the next day writes nothing"
    );
    assert_eq!(record(&watch), Ok(false), "the watch's next read of the same facts writes nothing");
    assert_eq!(now().properties.tick_size, 0.000_1, "the step never moved");
}

/// **A written difference is pushed AT ONCE**, as a detected change is (one `GridMoved` of the venue naming the moved
/// row's user name), and a day whose rows are unchanged pushes nothing.
#[test]
fn a_written_difference_is_pushed_at_once_and_an_unchanged_day_pushes_nothing() {
    let dir = tempfile::tempdir().expect("temp");
    let rows = vec![row("bybit", "BTC", 0.1), row("bybit", "ETH", 0.01)];
    keep(dir.path(), "bybit", rows.clone(), &[]);
    let script = Script::new(Ok(rows));
    let pushed = Arc::new(Mutex::new(Vec::new()));
    let heard = Arc::clone(&pushed);
    let update = CatalogUpdate {
        push: Box::new(move |venue: Venue, symbols: &[String], _: i64| {
            heard.lock().expect("lock").push((venue, symbols.to_vec()));
        }),
        ..job(dir.path(), lane(&[("bybit", &script)]))
    };

    assert_eq!(update.update_venue("bybit"), VenueUpdate::Unchanged);
    assert!(pushed.lock().expect("lock").is_empty(), "an unchanged day pushes nothing");

    let moved = row("bybit", "BTC", 0.5);
    *script.answer.lock().expect("lock") = Ok(vec![moved.clone(), row("bybit", "ETH", 0.01)]);
    assert_eq!(update.update_venue("bybit"), VenueUpdate::Written(RowsUpdate::Written(1)));
    let name = vike_catalog::user_name_of_row(&vike_catalog::spelled(vec![moved]).remove(0))
        .expect("a spelled row");
    assert_eq!(
        *pushed.lock().expect("lock"),
        vec![(Venue::Bybit, vec![name])],
        "one push, the write"
    );
}

/// **A new instrument and a delisted one**: the new row joins, the name the venue no longer lists is written as
/// DELISTED (never dropped silently), and the operator's own row, which no listing carries, stays as it was. Polymarket
/// is diffed like any other venue, in the same run.
#[test]
fn a_new_instrument_and_a_delisted_one_and_polymarket_like_any_other() {
    let dir = tempfile::tempdir().expect("temp");
    keep(
        dir.path(),
        "bybit",
        vec![row("bybit", "BTC", 0.1), row("bybit", "ETH", 0.01), row("bybit", "HAND", 0.1)],
        &["HAND"],
    );
    keep(dir.path(), "polymarket", vec![row("polymarket", "1001", 0.01)], &[]);
    let bybit = Script::new(Ok(vec![row("bybit", "BTC", 0.1), row("bybit", "SOL", 0.001)]));
    let polymarket =
        Script::new(Ok(vec![row("polymarket", "1001", 0.001), row("polymarket", "1002", 0.01)]));
    let update = job(dir.path(), lane(&[("bybit", &bybit), ("polymarket", &polymarket)]));

    let tally = update.run_once();
    assert_eq!(tally, UpdateTally { read: 2, written: 2, refused: 0 });
    let bybit_changes = changes(dir.path(), "bybit").expect("bybit's differences");
    let new: Vec<&str> = bybit_changes.rows.iter().map(|r| r.raw_symbol.as_str()).collect();
    assert_eq!(new, ["SOL"], "the new instrument");
    assert_eq!(
        bybit_changes.delisted,
        ["ETH"],
        "the delisted one, by name; the hand row is no difference"
    );
    let read = read_kept_list(dir.path(), "bybit").expect("the list");
    let names: Vec<&str> = read.instruments.iter().map(|r| r.raw_symbol.as_str()).collect();
    assert_eq!(names, ["BTC", "HAND", "SOL"]);
    assert_eq!(read.added_by_operator, ["HAND"]);

    let poly = changes(dir.path(), "polymarket").expect("polymarket's differences");
    let changed: Vec<&str> = poly.rows.iter().map(|r| r.raw_symbol.as_str()).collect();
    assert_eq!(changed, ["1001", "1002"], "a changed tick and a new token");
}

/// **A listing shorter than half the kept one is REFUSED**: nothing is written (no delisting of what a short page left
/// out), and the run counts it refused.
#[test]
fn a_short_listing_is_refused() {
    let dir = tempfile::tempdir().expect("temp");
    let rows: Vec<Instrument> = (0..10).map(|i| row("bybit", &format!("S{i}"), 0.1)).collect();
    keep(dir.path(), "bybit", rows.clone(), &[]);
    let before = list_bytes(dir.path(), "bybit");
    let script = Script::new(Ok(rows[..4].to_vec()));
    let update = job(dir.path(), lane(&[("bybit", &script)]));

    assert_eq!(update.update_venue("bybit"), VenueUpdate::Short { listed: 4, kept: 10 });
    assert!(!kept_changes_file(dir.path(), "bybit").exists(), "nothing written");
    assert_eq!(list_bytes(dir.path(), "bybit"), before);
    assert_eq!(update.run_once(), UpdateTally { read: 0, written: 0, refused: 1 });

    // Half of it is no refusal: five of ten delists five.
    *script.answer.lock().expect("lock") = Ok(rows[..5].to_vec());
    let update = job(dir.path(), lane(&[("bybit", &script)]));
    assert_eq!(update.update_venue("bybit"), VenueUpdate::Written(RowsUpdate::Written(5)));
}

/// **A fetch that fails partway writes NOTHING of that venue's list**, and the other venues of the run go on.
#[test]
fn a_partial_failure_writes_nothing_of_that_list() {
    let dir = tempfile::tempdir().expect("temp");
    keep(dir.path(), "bybit", vec![row("bybit", "BTC", 0.1)], &[]);
    keep(dir.path(), "okx", vec![row("okx", "BTC", 0.1)], &[]);
    let before = list_bytes(dir.path(), "bybit");
    let bybit = Script::new(Err("page 3 of 6 was refused (HTTP 502)".into()));
    let okx = Script::new(Ok(vec![row("okx", "BTC", 0.2)]));
    let update = job(dir.path(), lane(&[("bybit", &bybit), ("okx", &okx)]));

    assert!(
        matches!(update.update_venue("bybit"), VenueUpdate::Failed(why) if why.contains("page 3"))
    );
    assert!(!kept_changes_file(dir.path(), "bybit").exists(), "nothing of bybit written");
    assert_eq!(list_bytes(dir.path(), "bybit"), before);

    assert_eq!(update.run_once(), UpdateTally { read: 1, written: 1, refused: 1 });
    assert!(!kept_changes_file(dir.path(), "bybit").exists(), "still nothing of bybit");
    assert!(changes(dir.path(), "okx").is_some(), "okx's difference written");
}

/// **A venue that keeps no list is not asked**, and a truncated listing delists nothing it did not reach.
#[test]
fn no_list_is_not_asked_and_a_truncated_listing_delists_nothing() {
    let dir = tempfile::tempdir().expect("temp");
    let script = Script::new(Ok(vec![row("bybit", "BTC", 0.1)]));
    let update = job(dir.path(), lane(&[("bybit", &script)]));
    assert_eq!(update.update_venue("bybit"), VenueUpdate::NoList);
    assert_eq!(script.calls(), 0, "a list's first write is the operator's refresh");

    let cap = vike_datahub_client::catalog::CATALOG_MAX_INSTRUMENTS;
    let listed: Vec<Instrument> = (0..cap).map(|i| row("bybit", &format!("S{i}"), 0.1)).collect();
    let mut kept = listed.clone();
    kept.push(row("bybit", "PAST_THE_CAP", 0.1));
    keep(dir.path(), "bybit", kept, &[]);
    let mut moved = listed;
    moved[0].properties.tick_size = 0.5;
    *script.answer.lock().expect("lock") = Ok(moved);
    let update = job(dir.path(), lane(&[("bybit", &script)]));
    assert_eq!(update.update_venue("bybit"), VenueUpdate::Written(RowsUpdate::Written(1)));
    let written = changes(dir.path(), "bybit").expect("the differences");
    assert!(
        written.delisted.is_empty(),
        "the row past the cap was not seen, so it is not delisted"
    );
}

/// **The schedule fires at the configured UTC minute**: before it nothing runs, at it the run, and the next is the
/// same minute of the next day. The rows: unset is 03:10, a row moves it, an impossible one arms nothing.
#[test]
fn the_schedule_fires_at_the_configured_utc_time() {
    assert_eq!(schedule_of_rows(None, None), Ok(Some(AT)), "unset: 03:10 UTC");
    assert_eq!(schedule_of_rows(Some("04:45"), Some(false)), Ok(Some(4 * 60 + 45)));
    assert_eq!(schedule_of_rows(Some("4:45"), None), Err(NOT_A_TIME));

    let dir = tempfile::tempdir().expect("temp");
    keep(dir.path(), "bybit", vec![row("bybit", "BTC", 0.1)], &[]);
    let script = Script::new(Ok(vec![row("bybit", "BTC", 0.1)]));
    let update = job(dir.path(), lane(&[("bybit", &script)]));
    let minute = 60_000;
    let at = T + i64::from(AT) * minute;
    assert_eq!(crate::renew::next_run_after(T, AT), at, "the first run after a midnight start");
    assert_eq!(update.step(at - 1, at), at, "a millisecond early: nothing");
    assert_eq!(script.calls(), 0);
    assert_eq!(update.step(at, at), at + MS_PER_DAY, "at the minute: the run, then the next day's");
    assert_eq!(script.calls(), 1, "the run read the venue");
}

/// **The kill switch**: a `true` row arms nothing, whatever time is set; `false` and unset arm the job.
#[test]
fn the_kill_switch_arms_nothing() {
    assert_eq!(schedule_of_rows(Some("04:45"), Some(true)), Ok(None));
    assert_eq!(schedule_of_rows(None, Some(true)), Ok(None));
    assert_eq!(schedule_of_rows(None, Some(false)), Ok(Some(AT)));
}

/// **A name a hand row lends survives the night** (the CI box, 2026-12-25: the update of a day EURUSD moved took back
/// `VIX.CFD`, `SPX500.CFD` and `NAS100.CFD`, and the next import refused the three indices by name): the update folds the
/// operator's rows from the settings database, as the refresh does, so the venue's unnamed index row keeps the name its
/// hand row lends while another row's difference is written.
///
/// MUTATION PROOF: fold the rows the list carries alone (`settings_dir` unread) and the index row is written unnamed.
#[test]
fn a_name_a_hand_row_lends_survives_the_daily_update() {
    let cfd = |base: &str| {
        Instrument::new(
            Venue::Dukascopy,
            "VOL.IDX/USD",
            base,
            "USD",
            Contract::Cfd(vike_model::ContractCfd {
                underlying_kind: vike_model::ContractCfdUnderlying::Index,
                underlying: None,
                product: vike_model::ContractCfdProduct::Cfd,
                expiry: vike_model::ContractCfdExpiry::Rolling,
                margin_rate: None,
                swap_long: None,
                swap_short: None,
            }),
        )
        .with_properties(vike_model::SymbolProperties { tick_size: 0.01, ..Default::default() })
    };
    let dir = tempfile::tempdir().expect("temp");
    let settings = tempfile::tempdir().expect("temp");
    vike_secrets::create_store(Some(settings.path().to_str().expect("utf-8"))).expect("a store");
    let hand = vike_secrets::operator_instrument::OperatorInstrument {
        asked: "VOL.IDX/USD".into(),
        added: "2026-11-20".into(),
        instrument: cfd("VIX"),
    };
    vike_secrets::operator_instrument::write_operator_instrument(settings.path(), &hand)
        .expect("row");
    let mut lent = cfd("VOL.IDX");
    lent.naming = Some(vike_model::InstrumentNaming::User("VIX.CFD".into()));
    keep(dir.path(), "dukascopy", vec![lent, row("dukascopy", "EURUSD", 0.0001)], &[]);
    let script = Script::new(Ok(vec![cfd("VOL.IDX"), row("dukascopy", "EURUSD", 0.00001)]));
    let update = CatalogUpdate {
        settings_dir: Some(settings.path().to_path_buf()),
        ..job(dir.path(), lane(&[("dukascopy", &script)]))
    };

    assert_eq!(update.update_venue("dukascopy"), VenueUpdate::Written(RowsUpdate::Written(1)));
    let written = changes(dir.path(), "dukascopy").expect("the differences");
    assert_eq!(written.rows.iter().map(|r| r.raw_symbol.as_str()).collect::<Vec<_>>(), ["EURUSD"]);
    let read = read_kept_list(dir.path(), "dukascopy").expect("the list");
    let index = read.instruments.iter().find(|r| r.raw_symbol == "VOL.IDX/USD").expect("the index");
    assert_eq!(
        vike_catalog::user_name_of_row(index),
        Ok("VIX.CFD".to_string()),
        "the lent name stays"
    );
    assert_eq!(index.base, "VOL.IDX", "the venue's own base");
}
