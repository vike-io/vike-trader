//! The lent grid (G4): one cell per symbol, one read of the venue's list however many borrow, a grid the datahub
//! recorded reaching every borrower of it, whatever the account's network, and the 10-minute refresher gone (decision
//! 0337: the cells move only when the datahub records a change).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use vike_model::{Asset, Contract, ContractPerp, Instrument, Margining, SymbolProperties, Venue};

use super::{GridCells, lender, lent_venue};
use crate::trade::adapters::symbol_facts::{
    InstrumentList, LISTING_TTL, ManualFactsClock, SymbolPropertiesCache,
};

fn perp(symbol: &str, tick: f64) -> Instrument {
    let contract = Contract::Perp(ContractPerp {
        margining: Margining::Linear,
        settle: Asset::USDT,
        value_currency: None,
        funding_interval_ms: None,
        settling_ms: None,
    });
    Instrument::new(Venue::Aster, format!("{symbol}.P"), "BASE", "USDT", contract).with_properties(
        SymbolProperties { tick_size: tick, step_size: 0.001, ..Default::default() },
    )
}

/// aster's perpetual list as the venue states it now (a test changes it), and how often it was read.
fn venue() -> (Arc<Mutex<Vec<Instrument>>>, Arc<AtomicUsize>, InstrumentList) {
    let rows = Arc::new(Mutex::new(vec![perp("SOLUSDT", 0.01), perp("ETHUSDT", 0.1)]));
    let reads = Arc::new(AtomicUsize::new(0));
    let (listed, counted) = (Arc::clone(&rows), Arc::clone(&reads));
    let list: InstrumentList = Arc::new(move |_venue| {
        counted.fetch_add(1, Ordering::SeqCst);
        Ok(listed.lock().expect("rows").clone())
    });
    (rows, reads, list)
}

/// A table whose datahub holds no row (a lender with no detector then lends the facts' read).
fn no_rows() -> Arc<GridCells> {
    let cells = Arc::new(GridCells::default());
    cells.kept_from(Arc::new(|_: Venue, _: &str, _: Option<&str>| None));
    cells
}

/// **Every borrower borrows one cell, and a recorded grid reaches each of them with no read of its own**: three exec
/// clients borrowing two symbols cost ONE read of the list; the datahub's record of a finer grid moves the changed cell,
/// which every borrower of it holds, and leaves the other.
#[test]
fn a_recorded_grid_reaches_every_borrower_on_one_read_of_the_list() {
    let (_rows, reads, list) = venue();
    let facts = Arc::new(SymbolPropertiesCache::new(list));
    let cells = no_rows();
    let lend = lender(&cells, &facts, Venue::Aster).expect("aster is lent");
    assert!(lender(&cells, &facts, Venue::Oanda).is_none(), "not a public list");

    let (mounted, foreign, other) = (
        lend.lend("SOLUSDT.P").unwrap(),
        lend.lend("SOLUSDT.P").unwrap(),
        lend.lend("ETHUSDT.P").unwrap(),
    );
    assert_eq!(reads.load(Ordering::SeqCst), 1, "every borrower borrows; the list is read once");
    assert_eq!(mounted.grid().tick_size, 0.01);

    let finer = SymbolProperties { tick_size: 0.001, step_size: 0.001, ..Default::default() };
    assert_eq!(cells.store(Venue::Aster, "SOLUSDT.P", finer), 1, "one cell, every borrower");
    for cell in [&mounted, &foreign] {
        assert_eq!((cell.generation(), cell.grid().tick_size), (1, 0.001));
        assert_eq!(cell.tick_at(150.0), 0.001);
    }
    assert_eq!((other.generation(), other.grid().tick_size), (0, 0.1), "an unchanged grid stays");
    assert_eq!(
        cells.store(Venue::Aster, "SOLUSDT.P", finer),
        0,
        "a cell already on it does not move"
    );
    assert_eq!(reads.load(Ordering::SeqCst), 1, "the record read nothing of the venue");

    assert!(lend.lend("NOPEUSDT.P").is_err(), "no row, no cell");
}

/// **The 10-minute listing refresher is gone** (the owner, 2026-12-20): no cell is re-read on a timer, so past the
/// facts' keep time a cell still stands on what it was lent and nothing read the venue; and this module holds no thread.
#[test]
fn the_ten_minute_refresher_is_gone() {
    let (rows, reads, list) = venue();
    let clock = ManualFactsClock::new();
    let facts = Arc::new(SymbolPropertiesCache::new(list).with_clock(clock.clock()));
    let cells = no_rows();
    let lend = lender(&cells, &facts, Venue::Aster).expect("aster is lent");
    let cell = lend.lend("SOLUSDT.P").unwrap();
    rows.lock().expect("rows")[0] = perp("SOLUSDT", 0.001);
    clock.advance(LISTING_TTL * 3);
    std::thread::sleep(std::time::Duration::from_millis(50));
    assert_eq!((cell.generation(), reads.load(Ordering::SeqCst)), (0, 1));
    let source = include_str!("grid_cells.rs");
    for gone in ["CELL_REFRESH:", "fn refresh(", "fn spawn_refresher", "thread::", "sleep("] {
        assert!(!source.contains(gone), "`{gone}` is back in grid_cells.rs");
    }
}

/// **Every pump venue's grids are lent**, so a pump's book always has a cell to borrow (`book_grids`' unlent arm is a
/// table bug, not a refusal).
#[test]
fn every_pump_venue_is_lent() {
    for venue in crate::registry::roster(crate::registry::RosterLane::Pump) {
        assert!(lent_venue(Venue::from_word(venue).expect("a venue word")), "{venue}");
    }
}

/// **oanda's lender stands on the datahub's row, as the public lists' does** (`lender_over`): the account's own read
/// is asked only for a symbol the datahub holds no usable row of, so the wire signs on the row the engine is told.
#[test]
fn an_account_lender_lends_the_datahubs_row_before_its_own_read() {
    let grid =
        |tick: f64| SymbolProperties { tick_size: tick, step_size: 1.0, ..Default::default() };
    let cells = Arc::new(GridCells::default());
    let kept = Instrument::new(Venue::Oanda, "EUR_USD", "EUR", "USD", Contract::CryptoSpot)
        .with_properties(grid(0.000_05));
    cells.kept_from(Arc::new(move |venue: Venue, symbol: &str, _: Option<&str>| {
        (venue == Venue::Oanda && symbol == "EUR_USD").then(|| kept.clone())
    }));
    let asked = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&asked);
    let lend = super::lender_over(&cells, Venue::Oanda, "oanda\u{1f}acct".into(), move |_| {
        counted.fetch_add(1, Ordering::SeqCst);
        Ok(grid(0.000_01))
    });
    assert_eq!(
        lend.lend("EUR_USD").expect("a cell").grid().tick_size,
        0.000_05,
        "the datahub's row"
    );
    assert_eq!(asked.load(Ordering::SeqCst), 0, "the account's read is not asked");
    assert_eq!(
        lend.lend("GBP_USD").expect("a cell").grid().tick_size,
        0.000_01,
        "no row: its read"
    );
    assert_eq!(asked.load(Ordering::SeqCst), 1);
}
