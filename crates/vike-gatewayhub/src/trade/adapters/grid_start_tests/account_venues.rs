//! **An account-read venue's mount starts on each symbol's OWN facts, kept by the datahub** (the owner's rule of
//! 2026-12-22): oanda, ig, fxcm, dukascopy, alpaca and ibkr read a symbol whose kept row states no grid through the
//! door's facts of the account (`account_reader`), hand the grid to the datahub over that row, and start on the
//! datahub's rows once it records them, never on the mounted symbol's; no answer refuses the start, typed, and the
//! symbol never trades. The facts are the test's (each venue's own reader is its bridge's).

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use vike_gatewayhub_client::proto::{
    GridChangeCause, SymbolPropertiesRefusal, SymbolPropertiesRefusalCode, SymbolPropertiesWire,
};
use vike_model::{ArmingBlock, Contract, Instrument, SymbolProperties, Venue};

use crate::budget::ledger::Budget;
use crate::refusals::{RefusalGatewayhubGridStart, RefusalGatewayhubGridStartId};
use crate::trade::adapters::grid_cells::GridCells;
use crate::trade::adapters::grid_start::{START_RECORD_WAIT, starts_on_datahub_rows};
use crate::trade::adapters::grid_watch::{GRID_WATCH_EVERY, GridWatchWhy, account_reader};
use crate::trade::adapters::testutil::{Kept, datahub};

/// The symbols the facts were asked, in order.
type Asked = Arc<Mutex<Vec<String>>>;

fn grid(tick: f64, lot: f64) -> SymbolProperties {
    SymbolProperties { tick_size: tick, step_size: lot, min_qty: lot, ..Default::default() }
}

/// A grid's tick and lot (an order's grid of a kept row also names the row's asset class).
fn steps(grid: SymbolProperties) -> (f64, f64) {
    (grid.tick_size, grid.step_size)
}

/// A kept row of `venue`'s `symbol` on `grid` (`SymbolProperties::default()`: none stated, as an operator's row or a
/// listing row that carries no grid).
fn row(venue: Venue, symbol: &str, grid: SymbolProperties) -> Instrument {
    Instrument::new(venue, symbol, "BASE", "QUOTE", Contract::CryptoSpot).with_properties(grid)
}

/// The door's facts of an account: a symbol's answer.
type Facts =
    Arc<dyn Fn(&str) -> Result<SymbolPropertiesWire, SymbolPropertiesRefusal> + Send + Sync>;

/// The facts answering every symbol with `grid`.
fn stating(grid: SymbolProperties) -> SymbolPropertiesWire {
    SymbolPropertiesWire { properties: grid, ..SymbolPropertiesWire::default() }
}

/// A table reading `venue` through `facts` (each ask noted), over the datahub's rows `kept`.
fn account_cells(
    venue: Venue,
    kept: Vec<Instrument>,
    facts: Facts,
) -> (Arc<GridCells>, Kept, Asked) {
    let cells = Arc::new(GridCells::default());
    let rows = Arc::new(Mutex::new(kept));
    let held = Arc::clone(&rows);
    cells.kept_from(Arc::new(move |v: Venue, symbol: &str, _: Option<&str>| {
        let rows = held.lock().expect("rows");
        rows.iter().find(|row| row.venue == v && row.raw_symbol == symbol).cloned()
    }));
    let asked = Arc::new(Mutex::new(Vec::new()));
    let noted = Arc::clone(&asked);
    let reader = account_reader(venue, format!("{venue}\u{1f}acct"), move |symbol| {
        noted.lock().expect("asked").push(symbol.to_string());
        facts(symbol)
    });
    cells.read_with(venue, reader);
    (cells, rows, asked)
}

/// **Each account-read venue's leg starts on its OWN step, from its facts**: the datahub's row of the EUR.USD leg
/// states no grid, so the leg is read through the account's facts (0.00005, never the mounted share's 0.01), handed
/// over and kept; the start's grids are the datahub's rows, the mount's own and the leg's from its facts. The mounted
/// share, kept already, is asked nothing.
#[test]
fn each_account_venue_starts_a_leg_on_its_own_step_from_its_facts() {
    let (share, pair) = (grid(0.01, 1.0), grid(0.000_05, 1.0));
    // The venues the door answers from the asking account's own list or session.
    for venue in
        [Venue::Oanda, Venue::Ig, Venue::Fxcm, Venue::Dukascopy, Venue::Alpaca, Venue::Ibkr]
    {
        assert!(starts_on_datahub_rows(venue), "{venue}");
        let facts: Facts = Arc::new(move |symbol: &str| {
            assert_eq!(
                symbol, "EUR.USD",
                "{venue}: only the leg the datahub holds no grid of is read"
            );
            Ok(stating(pair))
        });
        let kept =
            vec![row(venue, "AAPL", share), row(venue, "EUR.USD", SymbolProperties::default())];
        let (cells, rows, asked) = account_cells(venue, kept, facts);
        let datahub = datahub(&cells, &rows, 1);
        assert_eq!(
            cells.grids_at_start(venue, "AAPL", &["EUR.USD"], START_RECORD_WAIT),
            Ok(()),
            "{venue}"
        );
        assert_eq!(
            datahub.join().expect("the datahub"),
            1,
            "{venue}: the leg's grid, handed over once"
        );
        assert_eq!(*asked.lock().expect("asked"), ["EUR.USD"], "{venue}");
        let (mounted, legs) = cells.kept_grids(venue, "AAPL", &["EUR.USD"]).expect("kept");
        assert_eq!(steps(mounted), steps(share), "{venue}: the mount on its own row");
        let legs: Vec<(&str, (f64, f64))> =
            legs.iter().map(|(leg, grid)| (leg.as_str(), steps(*grid))).collect();
        assert_eq!(legs, [("EUR.USD", steps(pair))], "{venue}: the leg on its own step");
    }
}

/// **The mounted symbol of a venue whose bridge states no grid (oanda, ig, fxcm, dukascopy) starts on its OWN facts**
/// once the datahub keeps them: its row stated none, the start reads it, and the start's grid is the datahub's row.
#[test]
fn a_mount_whose_row_states_no_grid_starts_on_its_own_facts() {
    let pair = grid(0.000_01, 1.0);
    for venue in [Venue::Oanda, Venue::Ig, Venue::Fxcm, Venue::Dukascopy] {
        let facts: Facts = Arc::new(move |_: &str| Ok(stating(pair)));
        let kept = vec![row(venue, "EURUSD", SymbolProperties::default())];
        let (cells, rows, _) = account_cells(venue, kept, facts);
        assert_eq!(cells.kept_grid(venue, "EURUSD"), None, "{venue}: no grid before the start");
        let datahub = datahub(&cells, &rows, 1);
        assert_eq!(
            cells.grids_at_start(venue, "EURUSD", &[], START_RECORD_WAIT),
            Ok(()),
            "{venue}"
        );
        assert_eq!(datahub.join().expect("the datahub"), 1, "{venue}");
        let mounted = cells.kept_grids(venue, "EURUSD", &[]).expect("kept").0;
        assert_eq!(steps(mounted), steps(pair), "{venue}");
    }
}

/// **No answer refuses the start, typed, and the leg never trades**: the account's facts refuse the leg (the bridge's
/// id carried, so it is the one id shown), cannot read it now, or state no tick an order can stand on. The refusal is
/// the leg's, nothing is handed over, and the start's grids refuse the leg too: it is never rounded on the share's.
#[test]
fn an_account_leg_with_no_answer_is_refused_typed_and_never_trades() {
    use RefusalGatewayhubGridStartId as Id;
    let refused = |code, id: Option<&str>| SymbolPropertiesRefusal {
        code,
        reason: "ibkr: EUR.USD: the gateway did not answer the contract search".to_string(),
        refusal_id: id.map(str::to_string),
    };
    let cases = [
        (
            Err(refused(SymbolPropertiesRefusalCode::Verdict, Some("ibkr.symbol.no_kept_row"))),
            Id::VenueRefused,
            "ibkr.symbol.no_kept_row",
        ),
        (
            Err(refused(SymbolPropertiesRefusalCode::ListUnavailable, None)),
            Id::VenueNotNow,
            Id::VenueNotNow.word(),
        ),
        (Ok(stating(grid(0.0, 1.0))), Id::NoUsableGrid, Id::NoUsableGrid.word()),
    ];
    for (answer, id, shown) in cases {
        let facts: Facts = Arc::new(move |_: &str| answer.clone());
        let kept = vec![
            row(Venue::Ibkr, "AAPL", grid(0.01, 1.0)),
            row(Venue::Ibkr, "EUR.USD", SymbolProperties::default()),
        ];
        let (cells, _, _) = account_cells(Venue::Ibkr, kept, facts);
        let refusal = cells
            .grids_at_start(Venue::Ibkr, "AAPL", &["EUR.USD"], START_RECORD_WAIT)
            .expect_err("a leg with no answer does not start");
        let RefusalGatewayhubGridStart::LegNoGrid { leg, refusal: inner } = &refusal else {
            panic!("the leg's refusal: {refusal:?}");
        };
        assert_eq!((leg.as_str(), inner.id()), ("EUR.USD", id), "{refusal:?}");
        assert_eq!(refusal.shown_id(), shown, "one id shown: {refusal:?}");
        let rendered = refusal.rendered();
        assert!(rendered.contains("the declared leg EUR.USD: "), "{rendered}");
        assert!(
            rendered.contains("vike-trader data instruments add --venue ibkr"),
            "the operator's row: {rendered}"
        );
        let block =
            if id == Id::VenueNotNow { ArmingBlock::VenueUnreachable } else { ArmingBlock::NoGrid };
        assert_eq!(refusal.start_block(), block, "{refusal:?}");
        assert!(cells.unrecorded(0).is_empty(), "nothing handed over");
        assert!(
            cells.kept_grids(Venue::Ibkr, "AAPL", &["EUR.USD"]).is_err(),
            "the leg has no grid, and none is borrowed"
        );
    }
    assert_eq!(Id::VenueNotNow.failure_outcome(), vike_utility::errors::FailureOutcome::NotNow);
}

/// **A symbol the datahub keeps no row of is refused for good, though its facts state a grid**: the facts name no base,
/// quote or contract, so a start never builds a row from them, hands nothing over, and names the operator's row.
#[test]
fn a_symbol_with_no_kept_row_is_refused_though_its_facts_state_a_grid() {
    let facts: Facts = Arc::new(|_: &str| Ok(stating(grid(0.01, 1.0))));
    let (cells, _, asked) = account_cells(Venue::Ibkr, Vec::new(), facts);
    let refusal = cells
        .grids_at_start(Venue::Ibkr, "AAPL", &[], START_RECORD_WAIT)
        .expect_err("no row to start on");
    assert_eq!(refusal.id(), RefusalGatewayhubGridStartId::NoKeptRow, "{refusal:?}");
    assert_eq!(refusal.start_block(), ArmingBlock::NoGrid, "{refusal:?}");
    let words = refusal.to_string();
    assert!(words.contains("vike-trader data instruments add --venue ibkr"), "{words}");
    assert_eq!(*asked.lock().expect("asked"), ["AAPL"], "the facts were asked once");
    assert!(cells.unrecorded(0).is_empty(), "nothing handed over");
}

/// **A read the door's facts lookup budget turned away (`Busy`: the venue was not asked) is asked again**, under the
/// start's one deadline, so a mount of more legs than a burst holds still starts; the re-ask spends no second token of
/// the read budget (the first bought a read the venue never got).
#[test]
fn a_busy_facts_read_is_asked_again_within_the_deadline() {
    let tries = Arc::new(Mutex::new(0_u32));
    let counted = Arc::clone(&tries);
    let pair = grid(0.000_05, 1.0);
    let facts: Facts = Arc::new(move |_: &str| {
        let mut n = counted.lock().expect("tries");
        *n += 1;
        if *n == 1 {
            Err(SymbolPropertiesRefusal {
                code: SymbolPropertiesRefusalCode::Busy,
                reason: "alpaca: the lookup slots are full".to_string(),
                refusal_id: None,
            })
        } else {
            Ok(stating(pair))
        }
    });
    let kept = vec![
        row(Venue::Alpaca, "AAPL", grid(0.01, 1.0)),
        row(Venue::Alpaca, "MSFT", SymbolProperties::default()),
    ];
    let (cells, rows, _) = account_cells(Venue::Alpaca, kept, facts);
    let budget = Arc::new(Budget::new());
    cells.spend_on(Arc::clone(&budget));
    let datahub = datahub(&cells, &rows, 1);
    assert_eq!(cells.grids_at_start(Venue::Alpaca, "AAPL", &["MSFT"], START_RECORD_WAIT), Ok(()));
    assert_eq!(datahub.join().expect("the datahub"), 1);
    assert_eq!(*tries.lock().expect("tries"), 2, "turned away once, then answered");
    let snapshot = budget.snapshot(Instant::now());
    let tokens = snapshot.lines.iter().map(|line| line.counted).sum::<u64>() + snapshot.unmetered;
    assert_eq!(tokens, 1, "one token for the one read the venue got: {snapshot:?}");
    let legs = cells.kept_grids(Venue::Alpaca, "AAPL", &["MSFT"]).expect("kept").1;
    assert_eq!(steps(legs[0].1), steps(pair));
}

/// **The four-hourly watch re-reads a traded symbol's kept facts-grid and replaces a changed one** (the owner's grid
/// rule: every `GRID_WATCH_EVERY` per traded symbol, the daily update, and at once on an event or a reject): IG's
/// listing states no grid, so the kept grid is the facts' a start recorded; the venue moves its step, the pass reads the
/// watched epic through the account's facts, hands the difference over, and the datahub's row moves to it.
#[test]
fn the_watch_rereads_a_traded_symbols_kept_facts_grid_and_replaces_a_changed_one() {
    let (recorded, moved) = (grid(0.000_01, 1.0), grid(0.000_05, 1.0));
    let facts: Facts = Arc::new(move |_: &str| Ok(stating(moved)));
    let kept = vec![row(Venue::Ig, "CS.D.EURUSD.CFD.IP", recorded)];
    let (cells, rows, asked) = account_cells(Venue::Ig, kept, facts);
    cells.watch(Venue::Ig, "CS.D.EURUSD.CFD.IP", GridWatchWhy::Mounted, "ig\u{1f}acct", true);
    let datahub = datahub(&cells, &rows, 1);
    for slot in cells.plan(GRID_WATCH_EVERY) {
        cells.read_slot(&slot, GridChangeCause::Periodic);
    }
    assert_eq!(datahub.join().expect("the datahub"), 1, "the moved step, handed over once");
    assert_eq!(*asked.lock().expect("asked"), ["CS.D.EURUSD.CFD.IP"], "the pass read the epic");
    let grid = cells.kept_grid(Venue::Ig, "CS.D.EURUSD.CFD.IP").expect("a kept grid");
    assert_eq!(steps(grid), steps(moved), "the kept grid is the venue's new one");
}

/// **A kept ibkr row gets its price BANDS at the symbol's first start** (`GridCells::read_at_first_start`): the row was
/// recorded flat, the facts now state the market rule's bands, so the start's instant read hands the difference over
/// and the datahub's row carries them; a second start reads nothing, and a symbol with no grid is the start's own read.
/// No other venue reads its kept rows at a start.
#[test]
fn a_kept_ibkr_row_gets_its_bands_at_the_symbols_first_start() {
    use vike_model::{GridTickBands, GridTickScheme, GridTickTier};
    let flat = grid(0.01, 1.0);
    let tiers = [
        GridTickTier { above_price: 0.0, tick_size: 0.0001 },
        GridTickTier { above_price: 1.0, tick_size: 0.01 },
    ];
    let bands = GridTickBands::new(&tiers).expect("bands");
    let banded = flat.with_tick_scheme(GridTickScheme::banded(0.01, bands).expect("scheme"));
    let facts: Facts = Arc::new(move |_: &str| Ok(stating(banded)));
    let kept =
        vec![row(Venue::Ibkr, "AAPL", flat), row(Venue::Ibkr, "MSFT", SymbolProperties::default())];
    let (cells, rows, asked) = account_cells(Venue::Ibkr, kept, facts);
    let datahub = datahub(&cells, &rows, 1);
    cells.read_at_first_start(None, Venue::Ibkr, &["AAPL", "MSFT"]);
    assert_eq!(datahub.join().expect("the datahub"), 1, "the bands, handed over once");
    let grid = cells.kept_grid(Venue::Ibkr, "AAPL").expect("a kept grid");
    assert_eq!(grid.tick_scheme.and_then(|s| s.bands()), Some(bands), "the row carries the bands");
    cells.read_at_first_start(None, Venue::Ibkr, &["AAPL", "MSFT"]);
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(
        *asked.lock().expect("asked"),
        ["AAPL"],
        "once a process; MSFT is the start's own read"
    );
    for venue in [Venue::Oanda, Venue::Ig, Venue::Fxcm, Venue::Dukascopy, Venue::Alpaca] {
        assert!(!crate::trade::adapters::grid_start::reads_kept_at_first_start(venue), "{venue}");
    }
    assert!(crate::trade::adapters::grid_start::reads_kept_at_first_start(Venue::Ibkr));
}
