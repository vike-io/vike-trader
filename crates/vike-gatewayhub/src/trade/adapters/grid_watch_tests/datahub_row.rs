//! The cells and the door's grid on the DATAHUB's row (decision 0337, step 6a): a lent cell and the door's facts state
//! the datahub's kept row, whatever the venue's listing read here says; the row moving moves the cells, and the door
//! (what the engine is told) only after them (a door ask moves them first), so a row the datahub wrote of itself is
//! never truncated onto either grid;
//! okx's `ctVal` rides the row into the cell and the door's base view; a demo account reads live's rows (decision 0337's
//! item 1); a symbol with no row is the auto-fetch.

use super::*;

/// **A lent cell is the datahub's row, and the door states the same grid**: the datahub recorded a tick of 0.05 while
/// the venue's listing read here still says 0.01; the cell is lent 0.05 with no venue read and nothing handed over,
/// and the door's facts answer 0.05. The detector's own view stays the venue's read.
#[test]
fn a_lent_cell_and_the_doors_grid_are_the_datahubs_row() {
    let w = world();
    let kept = spot("ETHUSDT", 0.05);
    w.kept.lock().expect("kept").insert("ETHUSDT".into(), kept.clone());
    let before = w.requests.load(Ordering::SeqCst);
    let lend = lender(&w.cells, &w.facts, Venue::Binance).expect("binance is lent");
    let cell = lend.lend("ETHUSDT").expect("a cell");
    assert_eq!(cell.grid(), kept.properties, "the datahub's row, whole");
    assert_eq!(w.requests.load(Ordering::SeqCst), before, "the lend asked the venue nothing");
    assert!(w.cells.unrecorded(0).is_empty(), "nothing handed over");

    let door = w.facts.facts_on("binance", "mainnet", "ETHUSDT").expect("the door's facts");
    assert_eq!(door.properties.tick_size, 0.05, "the door states the cell's grid");
    let venue = w.facts.facts_on_venue("binance", "mainnet", "ETHUSDT").expect("the venue's");
    assert_eq!(venue.properties.tick_size, 0.01, "the detector judges on what the venue states");
}

/// **The datahub's row moving moves every cell lent it**: a row the datahub wrote with no difference of this daemon's
/// to answer (an operator's refresh, the daily update) reaches the cell at the kept list's re-read; a symbol whose
/// difference waits for its record is left to the record.
#[test]
fn the_datahubs_moved_row_regrids_the_cell_and_a_superseded_one_waits_for_its_record() {
    let w = world();
    let lend = lender(&w.cells, &w.facts, Venue::Binance).expect("binance is lent");
    let cell = lend.lend("ETHUSDT").expect("a cell");
    assert_eq!(w.cells.follow_kept(), 0, "the row did not move");
    w.kept.lock().expect("kept").insert("ETHUSDT".into(), spot("ETHUSDT", 0.05));
    assert_eq!(w.cells.follow_kept(), 1);
    assert_eq!((cell.generation(), cell.grid().tick_size), (1, 0.05), "the cell re-read the row");
    assert_eq!(
        w.facts.facts_on("binance", "mainnet", "ETHUSDT").expect("facts").properties.tick_size,
        0.05,
        "and the door with it"
    );

    // The venue states 0.5 now: superseded until the datahub records it, whatever the file says meanwhile.
    watch_all(&w.cells, &["ETHUSDT"]);
    w.venue.lock().expect("rows").insert("ETHUSDT".into(), spot("ETHUSDT", 0.5));
    run_pass(&w.cells);
    assert_eq!(w.cells.unrecorded(0).len(), 1);
    w.kept.lock().expect("kept").insert("ETHUSDT".into(), spot("ETHUSDT", 0.1));
    assert_eq!(w.cells.follow_kept(), 0, "a superseded symbol waits for its record");
    assert_eq!(
        w.facts.facts_on("binance", "mainnet", "ETHUSDT").expect("facts").properties.tick_size,
        0.05,
        "and so does a door ask: the cell still holds what it signs on"
    );
    assert_eq!(cell.generation(), 1);
    w.kept.lock().expect("kept").insert("ETHUSDT".into(), spot("ETHUSDT", 0.5));
    w.cells.recorded(&recorded("ETHUSDT"));
    assert_eq!((cell.generation(), cell.grid().tick_size), (2, 0.5), "the record moved it");
}

/// **A row the datahub wrote of itself reaches the cell AT the follower's re-read and is never truncated** (the window
/// of an operator's refresh or the daily update, which no `GridRecorded` answers; the tradehub's follower re-reads the
/// door at once on the datahub's `GridMoved`): the door's ask moves the CELL onto the file first and states the cell's
/// grid, so the engine is told the new grid the moment the wire signs on it, with no wait for the kept list's re-read;
/// and once the cell leads, an order the engine still rounds on the old grid of a COARSER row is refused in words,
/// never truncated, until the engine has long taken it.
#[test]
fn a_datahub_written_row_moves_the_cell_at_the_doors_ask_and_is_never_truncated() {
    let w = world();
    let lend = lender(&w.cells, &w.facts, Venue::Binance).expect("binance is lent");
    let cell = lend.lend("ETHUSDT").expect("a cell");
    let door_tick = || {
        w.facts.facts_on("binance", "mainnet", "ETHUSDT").expect("the door").properties.tick_size
    };

    // FINER: the file says 0.005 and no timer has run. The follower's re-read moves the cell and states its new grid.
    w.kept.lock().expect("kept").insert("ETHUSDT".into(), spot("ETHUSDT", 0.005));
    assert_eq!(cell.grid().tick_size, 0.01, "nothing asked: the cell is as it was");
    assert_eq!(door_tick(), 0.005, "the re-read states the new grid at once");
    assert_eq!((cell.generation(), cell.grid().tick_size), (1, 0.005), "and the cell holds it");
    assert_eq!(w.cells.follow_kept(), 0, "the kept list's re-read finds nothing left to move");
    assert!(
        w.cells.order_refusal(&order("ETHUSDT", 100.01)).is_none(),
        "an order of the old grid lies on the finer one"
    );

    // COARSER: the re-read moves the cell, and the engine may still round on 0.005 until the follower's command lands:
    // such an order is refused in words, never truncated onto 0.05; one on 0.05 is signed.
    w.kept.lock().expect("kept").insert("ETHUSDT".into(), spot("ETHUSDT", 0.05));
    assert_eq!(door_tick(), 0.05);
    assert_eq!((cell.generation(), cell.grid().tick_size), (2, 0.05));
    let words =
        w.cells.order_refusal(&order("ETHUSDT", 100.005)).expect("off the new grid").to_string();
    assert!(
        words.contains("off the new tick 0.05") && words.contains("nothing was sent"),
        "{words}"
    );
    assert!(w.cells.order_refusal(&order("ETHUSDT", 100.05)).is_none(), "on the new grid: signed");
    w.cells.expire_moved(Instant::now() + MOVED_CHECK_FOR);
    assert!(
        w.cells.order_refusal(&order("ETHUSDT", 100.005)).is_none(),
        "the engine has long taken the new grid: nothing is judged any more"
    );
}

/// An okx linear SWAP row as the venue lists it (`ctVal`, contracts grid).
fn okx_swap(ct_val: &str) -> Instrument {
    let payload = serde_json::json!({ "code": "0", "msg": "", "data": [{
        "instType": "SWAP", "instId": "BTC-USDT-SWAP", "uly": "BTC-USDT", "instFamily": "BTC-USDT",
        "baseCcy": "", "quoteCcy": "", "settleCcy": "USDT", "ctVal": ct_val, "ctMult": "1",
        "ctValCcy": "BTC", "ctType": "linear", "expTime": "", "alias": "", "lever": "50",
        "tickSz": "0.1", "lotSz": "0.01", "minSz": "0.01", "maxMktSz": "35000", "state": "live",
    }]});
    let mut rows = vike_okx::catalog::parse_instruments(&payload);
    assert_eq!(rows.len(), 1, "the row parses");
    rows.remove(0)
}

/// **okx's `ctVal` follows the datahub's row** (#4571 reads it off the cell): the cell holds the row's contracts grid
/// and its `ctVal x ctMult` as `contract_size`, the value okx's exec clients size by; the door's BASE view is scaled by
/// the same row's value, equal to the one view of a kept row (`vike_catalog::trading_grid`); the datahub's row moving
/// its `ctVal` moves the cell's.
#[test]
fn okx_ctval_follows_the_datahubs_row_into_the_cell_and_the_doors_base_grid() {
    let venue_row = okx_swap("0.01");
    let kept: Arc<Mutex<HashMap<String, Instrument>>> =
        Arc::new(Mutex::new(HashMap::from([("BTC-USDT-SWAP".to_string(), okx_swap("0.1"))])));
    let rows = Arc::clone(&kept);
    let datahub: KeptRowOf = Arc::new(move |_: Venue, symbol: &str, _: Option<&str>| {
        rows.lock().expect("kept").get(symbol).cloned()
    });
    let list: crate::trade::adapters::symbol_facts::InstrumentList =
        Arc::new(move |_: &str| Ok(vec![venue_row.clone()]));
    let cells = Arc::new(GridCells::default());
    cells.kept_from(datahub);
    let facts = Arc::new(SymbolPropertiesCache::new(list).with_datahub_grids(door_grids(&cells)));
    cells.read_public(&facts);

    let lend = lender(&cells, &facts, Venue::Okx).expect("okx is lent");
    let cell = lend.lend("BTC-USDT-SWAP").expect("a cell");
    let grid = cell.grid();
    assert_eq!((grid.step_size, grid.contract_size), (0.01, 0.1), "contracts, the row's ctVal");

    let door = facts.facts_on("okx", "mainnet", "BTC-USDT-SWAP").expect("the door's facts");
    let one_view = vike_catalog::trading_grid(&okx_swap("0.1")).expect("a linear swap's view");
    let fields = |p: &SymbolProperties| (p.tick_size, p.step_size, p.min_qty, p.max_qty);
    assert_eq!(fields(&door.properties), fields(&one_view), "the door's base view is the row's");
    assert_eq!(door.properties.contract_size, 0.0, "scaled once: no second multiplier rides");
    assert_eq!(door.contract_value, None, "a linear swap's money model is the venue row's");

    kept.lock().expect("kept").insert("BTC-USDT-SWAP".into(), okx_swap("1"));
    assert_eq!(cells.follow_kept(), 1);
    assert_eq!((cell.generation(), cell.grid().contract_size), (1, 1.0), "the new ctVal");
}

/// **A demo account reads live's rows** (decision 0337's item 1: one list serves every network): a demo account of
/// binance (its own demo list) is lent the datahub's row, the same cell a `live` one borrows, and its door answers the
/// same grid; the datahub's row moving moves it. Whether the venue lists a symbol stays the venue's: a symbol it no
/// longer lists is refused at the door though the datahub still holds its row.
#[test]
fn a_demo_account_reads_lives_rows_and_the_venues_listing_stays_the_facts_read() {
    let w = world();
    w.kept.lock().expect("kept").insert("ETHUSDT".into(), spot("ETHUSDT", 0.05));
    let lend = lender(&w.cells, &w.facts, Venue::Binance).expect("binance is lent");
    let cell = lend.lend("ETHUSDT").expect("a cell");
    assert_eq!(cell.grid().tick_size, 0.05, "the datahub's row, not the demo list's 0.01");
    let door = w.facts.facts_on("binance", "testnet", "ETHUSDT").expect("the demo door");
    assert_eq!(door.properties.tick_size, 0.05, "the demo door states the same grid");
    w.kept.lock().expect("kept").insert("ETHUSDT".into(), spot("ETHUSDT", 0.5));
    assert_eq!(w.cells.follow_kept(), 1, "the one cell follows the datahub's row");
    assert_eq!((cell.generation(), cell.grid().tick_size), (1, 0.5));
    let door = w.facts.facts_on("binance", "testnet", "ETHUSDT").expect("the demo door");
    assert_eq!(door.properties.tick_size, 0.5, "and the demo door with it");

    w.venue.lock().expect("rows").remove("SOLUSDT.P");
    let refused = w.facts.facts_on("binance", "mainnet", "SOLUSDT.P").expect_err("not listed");
    assert_eq!(refused.code, SymbolPropertiesRefusalCode::NoInstrument, "{}", refused.reason);
}

/// **A symbol the datahub holds no row of is the auto-fetch** (the start's rule, for a lend too): the venue is read
/// once and the read handed over as a `Start` difference, the cell lent the venue's grid and the symbol superseded (an
/// order on that grid signs, one off it is refused) until the datahub records it; a symbol the venue does not list
/// either is refused in words, nothing handed over.
#[test]
fn a_symbol_with_no_row_is_auto_fetched_and_superseded_until_recorded() {
    let w = world();
    w.kept.lock().expect("kept").remove("XRPUSDT");
    let lend = lender(&w.cells, &w.facts, Venue::Binance).expect("binance is lent");
    let before = w.requests.load(Ordering::SeqCst);
    let cell = lend.lend("XRPUSDT").expect("the venue's read");
    assert_eq!(cell.grid().tick_size, 0.0001, "the venue's grid");
    assert_eq!(w.requests.load(Ordering::SeqCst) - before, 1, "one one-instrument read");
    let sent = w.cells.unrecorded(0);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!((sent[0].1.symbol.as_str(), sent[0].1.cause), ("XRPUSDT", GridChangeCause::Start));
    assert!(sent[0].1.row.is_some(), "the venue's row, for the datahub to write");
    assert!(w.cells.order_refusal(&order("XRPUSDT", 1.0001)).is_none(), "on the venue's grid");
    assert!(w.cells.order_refusal(&order("XRPUSDT", 1.00005)).is_some(), "off it: refused");

    w.kept.lock().expect("kept").insert("XRPUSDT".into(), spot("XRPUSDT", 0.0001));
    w.cells.recorded(&recorded("XRPUSDT"));
    assert!(w.cells.unrecorded(0).is_empty(), "recorded: the window is over");
    assert_eq!((cell.generation(), cell.grid().tick_size), (0, 0.0001), "already on the row");

    assert!(lend.lend("NOPEUSDT").is_err(), "neither the datahub nor the venue lists it");
    assert!(w.cells.unrecorded(0).is_empty(), "nothing handed over");
}

/// **A start through the public reader of a symbol live's list does not list is `venue_not_listed`, final**: the
/// reader answers its live list's "no such symbol" as `Ok(None)`, so a demo account's refusal says which list it is.
#[test]
fn a_start_of_a_symbol_lives_list_does_not_list_is_venue_not_listed() {
    use crate::refusals::RefusalGatewayhubGridStartId;
    let w = world();
    let refusal = w
        .cells
        .grids_at_start(Venue::Binance, "NOPEUSDT", &[], Duration::from_secs(5))
        .expect_err("live's list has no such symbol");
    assert_eq!(refusal.id(), RefusalGatewayhubGridStartId::VenueNotListed, "{refusal:?}");
    assert_eq!(refusal.start_block(), vike_model::ArmingBlock::NoGrid, "final");
    assert!(refusal.to_string().contains("which a demo account trades on too"), "{refusal}");
    assert!(w.cells.unrecorded(0).is_empty(), "nothing handed over");
}

/// **A grid a start trusted unread is read at the NEXT pass's start** (the owner's every four hours per traded symbol):
/// XRPUSDT's kept row stands, so its start reads nothing, and the next pass reads it first instead of at the last place
/// of its spread, so the kept grid waits at most one pass. Once read, it goes back to its place.
#[test]
fn a_grid_a_start_trusted_unread_is_read_at_the_next_passs_start() {
    let w = world();
    watch_all(&w.cells, &["ETHUSDT", "XRPUSDT", "BTCUSDT.P", "SOLUSDT.P", "BTCUSD_PERP.P"]);
    let at_of = |plan: &[GridSlot]| plan.iter().find(|s| s.symbols == ["XRPUSDT"]).map(|s| s.at);
    let spread = Some(GRID_WATCH_EVERY * 3 / 4);
    assert_eq!(at_of(&w.cells.plan(GRID_WATCH_EVERY)), spread, "its place in the spread");
    let before = w.requests.load(Ordering::SeqCst);
    w.cells
        .grids_at_start(Venue::Binance, "XRPUSDT", &[], Duration::from_secs(5))
        .expect("it starts on the kept row");
    assert_eq!(w.requests.load(Ordering::SeqCst), before, "the start read nothing");
    let plan = w.cells.plan(GRID_WATCH_EVERY);
    assert_eq!(at_of(&plan), Some(Duration::ZERO), "read first: {plan:?}");
    run_pass(&w.cells);
    assert_eq!(at_of(&w.cells.plan(GRID_WATCH_EVERY)), spread, "read, so back in its place");
}
