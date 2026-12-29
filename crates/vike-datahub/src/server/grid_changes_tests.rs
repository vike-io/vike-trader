use super::*;

use std::cell::RefCell;
use std::collections::VecDeque;

use vike_catalog::VenueInstrumentList;
use vike_gatewayhub_client::proto::GridChangeCause;
use vike_model::{Contract, Instrument, SymbolProperties};

const T: i64 = 1_794_124_800_000;

/// A bybit row, its names spelled as the datahub's write spells them, on a tick of 0.1 and a lot of 0.001.
fn row(raw: &str) -> Instrument {
    let base = raw.trim_end_matches("USDT");
    let row =
        Instrument::new(Venue::Bybit, raw, base, "USDT", Contract::CryptoSpot).with_properties(
            SymbolProperties { tick_size: 0.1, step_size: 0.001, ..Default::default() },
        );
    vike_catalog::spelled(vec![row]).remove(0)
}

fn user(row: &Instrument) -> String {
    vike_catalog::user_name_of_row(row).expect("a spelled row")
}

/// A kept bybit list of `rows` under a fresh folder.
fn kept(rows: Vec<Instrument>) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temp");
    let list = VenueInstrumentList {
        venue: "bybit".into(),
        refreshed_ms: Some(T),
        truncated: false,
        last_error: None,
        last_try_ms: Some(T),
        instruments: rows,
        added_by_operator: Vec::new(),
    };
    crate::instrument_lists::write_list(dir.path(), &list).expect("written");
    dir
}

fn change(symbol: &str, grid: SymbolProperties, row: Option<Instrument>) -> GridChange {
    GridChange {
        venue: Venue::Bybit,
        symbol: symbol.to_string(),
        properties: grid,
        status: GridStatus::Listed,
        seen_ms: T,
        cause: GridChangeCause::Periodic,
        row,
    }
}

fn grid(tick: f64, lot: f64) -> SymbolProperties {
    SymbolProperties { tick_size: tick, step_size: lot, ..Default::default() }
}

fn kept_row(dir: &Path, symbol: &str) -> Option<Instrument> {
    let list = vike_catalog::read_kept_list(dir, "bybit")?;
    vike_catalog::kept_row_of_user_name(&list.instruments, "bybit", symbol).ok().cloned()
}

/// [`record_grid_change`] with its push heard by nothing (the follow's test hears it).
fn record(dir: &Path, change: &GridChange) -> Result<bool, String> {
    record_grid_change(dir, change, &|_, _, _| {})
}

/// **A detected change of a kept row is written beside the list and every reader reads it**; the same change again
/// (the daily update or an earlier stream wrote it) is acked with nothing written, and the list's own file is never
/// rewritten.
#[test]
fn a_detected_change_is_written_beside_the_list_and_the_same_again_writes_nothing() {
    let btc = row("BTCUSDT");
    let name = user(&btc);
    let dir = kept(vec![btc.clone(), row("ETHUSDT")]);
    let whole =
        std::fs::read(vike_catalog::kept_msgpack_file(dir.path(), "bybit")).expect("the list");

    let coarser = change(&name, grid(0.5, 0.001), None);
    assert_eq!(record(dir.path(), &coarser), Ok(true));
    assert_eq!(kept_row(dir.path(), &name).expect("the row").properties.tick_size, 0.5);
    assert!(vike_catalog::kept_changes_file(dir.path(), "bybit").exists(), "beside the list");
    assert_eq!(
        std::fs::read(vike_catalog::kept_msgpack_file(dir.path(), "bybit")).expect("the list"),
        whole,
        "the whole list untouched"
    );
    assert_eq!(record(dir.path(), &coarser), Ok(false), "already the kept row's");
}

/// **A mount's auto-fetch of a symbol the list holds no row of** is written from the row the change carries; without
/// a row (or with another venue's) nothing is written and it is refused in words. A delisted symbol's name leaves the
/// list.
#[test]
fn a_new_symbol_is_written_from_its_row_and_a_delisted_one_leaves_the_list() {
    let dir = kept(vec![row("BTCUSDT")]);
    let sol = row("SOLUSDT");
    let name = user(&sol);
    let mut start = change(&name, grid(0.01, 0.1), None);
    start.cause = GridChangeCause::Start;
    let refused = record(dir.path(), &start).expect_err("no row to write");
    assert!(refused.contains("no row"), "{refused}");
    let mut elsewhere = sol.clone();
    elsewhere.venue = Venue::Okx;
    start.row = Some(elsewhere);
    assert!(record(dir.path(), &start).is_err(), "another venue's row is not this list's");

    start.row = Some(sol);
    assert_eq!(record(dir.path(), &start), Ok(true));
    let written = kept_row(dir.path(), &name).expect("the new row");
    assert_eq!(written.properties, grid(0.01, 0.1), "on the grid the venue stated");

    let mut gone = change(&name, written.properties, None);
    gone.status = GridStatus::Delisted;
    assert_eq!(record(dir.path(), &gone), Ok(true));
    assert!(kept_row(dir.path(), &name).is_none(), "the venue lists it no more");
    assert_eq!(record(dir.path(), &gone), Ok(false), "nothing left to delist");
}

/// **A venue value no order can stand on is refused** (a zero lot, a NaN tick): nothing is written.
#[test]
fn a_grid_no_order_can_stand_on_is_refused_and_nothing_is_written() {
    let btc = row("BTCUSDT");
    let name = user(&btc);
    let dir = kept(vec![btc]);
    for bad in [grid(0.1, 0.0), grid(f64::NAN, 0.001), grid(-0.1, 0.001)] {
        assert!(record(dir.path(), &change(&name, bad, None)).is_err(), "{bad:?}");
    }
    assert!(!vike_catalog::kept_changes_file(dir.path(), "bybit").exists(), "nothing written");
}

/// **The stream's follow**: each recorded difference is acked with its symbol (a written one and one already kept
/// alike), a written one alone is pushed to the strategy lane, a refused one is neither, and the follow ends with the
/// stream.
#[test]
fn a_recorded_change_is_acked_and_pushed_and_a_refused_one_is_neither() {
    let btc = row("BTCUSDT");
    let name = user(&btc);
    let dir = kept(vec![btc]);
    let frames = RefCell::new(VecDeque::from([
        Ok(GridChangesDown::Change(Box::new(change(&name, grid(0.5, 0.001), None)))),
        Ok(GridChangesDown::Heartbeat),
        Ok(GridChangesDown::Change(Box::new(change(&name, grid(0.5, 0.001), None)))),
        Ok(GridChangesDown::Change(Box::new(change("NOSUCH", grid(0.5, 0.001), None)))),
        Err(std::io::Error::other("the stream ended")),
    ]));
    let acks = RefCell::new(Vec::new());
    let pushed = RefCell::new(Vec::new());
    follow_grid_changes(
        dir.path(),
        || frames.borrow_mut().pop_front().expect("a frame"),
        |recorded| {
            acks.borrow_mut().push(recorded);
            Ok(())
        },
        &|venue, symbols, _| pushed.borrow_mut().push((venue, symbols.to_vec())),
    );
    let acks = acks.into_inner();
    assert_eq!(acks.len(), 2, "the written change and the one already kept: {acks:?}");
    assert!(acks.iter().all(|a| a.venue == Venue::Bybit && a.symbol == name));
    assert_eq!(
        pushed.into_inner(),
        vec![(Venue::Bybit, vec![name.clone()])],
        "one push, the write"
    );
    assert_eq!(kept_row(dir.path(), &name).expect("the row").properties.tick_size, 0.5);
}
