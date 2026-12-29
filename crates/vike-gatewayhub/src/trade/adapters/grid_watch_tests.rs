//! The grid detector (decision 0337): the watch set, the pass every four hours spread over them with one read per
//! symbol or per whole lane, a read that matches the datahub's row sending nothing, a difference superseding the symbol (an order
//! off the announced grid refused, one on it signed) until the datahub records it, one re-read per burst of rejects,
//! and a venue's event handed over with no read.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use vike_gatewayhub_client::proto::{
    GridChangeCause, GridRecorded, GridStatus, SymbolPropertiesRefusal,
    SymbolPropertiesRefusalCode, SymbolPropertiesWire,
};
use vike_model::{
    Asset, Contract, ContractPerp, Instrument, Margining, OrderRequest, SymbolProperties, Venue,
};

use super::{
    GRID_WATCH_EVERY, GridSlot, GridWatchWhy, INSTANT_REREAD_MIN, KeptRowOf, MOVED_CHECK_FOR,
    account_reader, account_reads_whole_list, door_grids, grid_event_sink, off_grid,
};
use crate::trade::adapters::grid_cells::{GridCells, lender};
use crate::trade::adapters::symbol_facts::SymbolPropertiesCache;

const COIN_M: &str = vike_binance::symbol_properties::BINANCE_COIN_M_LIST;

fn grid(tick: f64) -> SymbolProperties {
    SymbolProperties { tick_size: tick, step_size: 0.001, ..Default::default() }
}

fn spot(raw: &str, tick: f64) -> Instrument {
    Instrument::new(Venue::Binance, raw, "BASE", "USDT", Contract::CryptoSpot)
        .with_properties(grid(tick))
}

fn perp(raw: &str, tick: f64) -> Instrument {
    let contract = Contract::Perp(ContractPerp {
        margining: Margining::Linear,
        settle: Asset::USDT,
        value_currency: None,
        funding_interval_ms: None,
        settling_ms: None,
    });
    Instrument::new(Venue::Binance, raw, "BASE", "USDT", contract).with_properties(grid(tick))
}

/// binance as the venue states it now (a test changes it), the datahub's rows (a test changes them), and the
/// venue requests made, by list or symbol read.
struct World {
    venue: Arc<Mutex<HashMap<String, Instrument>>>,
    kept: Arc<Mutex<HashMap<String, Instrument>>>,
    requests: Arc<AtomicUsize>,
    facts: Arc<SymbolPropertiesCache>,
    cells: Arc<GridCells>,
}

fn world() -> World {
    let rows = [
        spot("ETHUSDT", 0.01),
        spot("XRPUSDT", 0.0001),
        perp("BTCUSDT.P", 0.1),
        perp("SOLUSDT.P", 0.01),
        perp("BTCUSD_PERP.P", 0.1),
    ];
    let venue: HashMap<String, Instrument> =
        rows.iter().map(|row| (row.raw_symbol.clone(), row.clone())).collect();
    let (venue, kept) = (Arc::new(Mutex::new(venue.clone())), Arc::new(Mutex::new(venue)));
    let requests = Arc::new(AtomicUsize::new(0));
    let (listed, counted) = (Arc::clone(&venue), Arc::clone(&requests));
    // A whole list: the USDⓈ-M perpetuals under "binance", the COIN-M ones under its own key.
    let list = Arc::new(move |key: &str| {
        counted.fetch_add(1, Ordering::SeqCst);
        let coin_m = key == COIN_M;
        Ok::<_, String>(
            listed
                .lock()
                .expect("rows")
                .values()
                .filter(|row| {
                    row.raw_symbol.ends_with(".P") && row.raw_symbol.contains("USD_") == coin_m
                })
                .cloned()
                .collect(),
        )
    });
    let (one_rows, one_counted) = (Arc::clone(&venue), Arc::clone(&requests));
    let one = Arc::new(move |_venue: &str, symbol: &str| {
        one_counted.fetch_add(1, Ordering::SeqCst);
        Ok::<_, String>(one_rows.lock().expect("rows").get(symbol).cloned().into_iter().collect())
    });
    // The datahub's rows, which the cells and the detector read; the door answers on the cells' grids.
    let rows = Arc::clone(&kept);
    let datahub: KeptRowOf = Arc::new(move |_: Venue, symbol: &str, _: Option<&str>| {
        rows.lock().expect("kept").get(symbol).cloned()
    });
    let cells = Arc::new(GridCells::default());
    cells.kept_from(datahub);
    let facts = Arc::new(
        SymbolPropertiesCache::new(list)
            .with_symbol_lister(one)
            .with_datahub_grids(door_grids(&cells)),
    );
    cells.read_public(&facts);
    World { venue, kept, requests, facts, cells }
}

fn watch_all(cells: &GridCells, symbols: &[&str]) {
    for symbol in symbols {
        cells.watch(Venue::Binance, symbol, GridWatchWhy::Mounted, "binance", true);
    }
}

/// Every read of one pass.
fn run_pass(cells: &GridCells) {
    for slot in cells.plan(GRID_WATCH_EVERY) {
        cells.read_slot(&slot, GridChangeCause::Periodic);
    }
}

fn order(symbol: &str, price: f64) -> OrderRequest {
    OrderRequest {
        venue: Venue::Binance,
        symbol: symbol.into(),
        side: 1,
        qty: 1.0,
        price: Some(price),
        ..Default::default()
    }
}

fn recorded(symbol: &str) -> GridRecorded {
    GridRecorded { venue: Venue::Binance, symbol: symbol.into(), stamp: 1 }
}

/// **The watch set is what is traded, per account**: a mount, a committed symbol and what reconcile shows held; one
/// account's leaving drops nothing another still holds, and a given-back or no-longer-held symbol leaves.
#[test]
fn the_watch_set_is_every_mounted_told_or_held_symbol() {
    let cells = GridCells::default();
    let names = |cells: &GridCells| -> Vec<String> {
        cells.watched().into_iter().map(|(_, s)| s).collect()
    };
    cells.watch(Venue::Binance, "ETHUSDT", GridWatchWhy::Mounted, "binance", true);
    cells.watch(Venue::Binance, "BTCUSDT.P", GridWatchWhy::Told, "binance", true);
    cells.hold(Venue::Binance, "binance#B", GridWatchWhy::Position, ["SOLUSDT.P".to_string()]);
    cells.hold(Venue::Binance, "binance#B", GridWatchWhy::Order, ["ETHUSDT".to_string()]);
    assert_eq!(names(&cells), ["BTCUSDT.P", "ETHUSDT", "SOLUSDT.P"]);

    cells.watch(Venue::Binance, "ETHUSDT", GridWatchWhy::Mounted, "binance", false);
    assert_eq!(
        names(&cells),
        ["BTCUSDT.P", "ETHUSDT", "SOLUSDT.P"],
        "another account's order still holds it"
    );
    cells.hold(Venue::Binance, "binance#B", GridWatchWhy::Order, Vec::new());
    cells.watch(Venue::Binance, "BTCUSDT.P", GridWatchWhy::Told, "binance", false);
    assert_eq!(names(&cells), ["SOLUSDT.P"]);
    cells.hold(Venue::Binance, "binance#B", GridWatchWhy::Position, Vec::new());
    assert!(cells.watched().is_empty());
}

/// **The pass runs every four hours, spread evenly over them, one read per symbol the venue answers alone and ONE per
/// whole lane** (the owner's ruling of 2026-12-20): binance's two spot pairs are read alone, its two USDⓈ-M perpetuals
/// share one `/fapi/v1/exchangeInfo`, its COIN-M one its `/dapi` list: four reads, an hour apart. A third perpetual adds
/// no read.
#[test]
fn the_pass_spreads_one_read_per_symbol_or_lane_evenly_over_four_hours() {
    assert_eq!(GRID_WATCH_EVERY, Duration::from_secs(4 * 3600), "the owner's four hours");
    let w = world();
    watch_all(&w.cells, &["ETHUSDT", "XRPUSDT", "BTCUSDT.P", "SOLUSDT.P", "BTCUSD_PERP.P"]);
    let plan = w.cells.plan(GRID_WATCH_EVERY);
    let at: Vec<u64> = plan.iter().map(|slot| slot.at.as_secs()).collect();
    assert_eq!(at, [0, 3600, 7200, 10800], "{plan:?}");
    let lane = |name: &str| {
        plan.iter().find(|s| s.lane.as_deref() == Some(name)).map(|s| s.symbols.clone())
    };
    assert_eq!(lane("binance"), Some(vec!["BTCUSDT.P".to_string(), "SOLUSDT.P".to_string()]));
    assert_eq!(lane(COIN_M), Some(vec!["BTCUSD_PERP.P".to_string()]));
    assert_eq!(plan.iter().filter(|s| s.lane.is_none()).count(), 2, "each spot pair alone");

    w.venue.lock().expect("rows").insert("ADAUSDT.P".into(), perp("ADAUSDT.P", 0.0001));
    watch_all(&w.cells, &["ADAUSDT.P"]);
    assert_eq!(
        w.cells.plan(GRID_WATCH_EVERY).len(),
        4,
        "a lane read covers every watched symbol on it"
    );
    assert!(
        GridCells::default().plan(GRID_WATCH_EVERY).is_empty(),
        "nothing watched, nothing read"
    );
}

/// **The request count per venue is the spec's budget** (decision 0337's §4.1.4): one pass costs binance one request
/// per watched spot pair plus one per perpetual book, whatever the door kept, so a day (six passes) is
/// `6 N + 6 + 6`; and a
/// read that matches the datahub's row hands nothing over.
#[test]
fn a_pass_costs_the_budgeted_requests_and_a_matching_read_sends_nothing() {
    let w = world();
    watch_all(&w.cells, &["ETHUSDT", "XRPUSDT", "BTCUSDT.P", "SOLUSDT.P", "BTCUSD_PERP.P"]);
    // The door read them all a moment ago: the pass still asks the venue, it never answers from a listing kept for it.
    for symbol in ["ETHUSDT", "BTCUSDT.P"] {
        let _ = w.facts.row_on("binance", "mainnet", symbol);
    }
    let before = w.requests.load(Ordering::SeqCst);
    run_pass(&w.cells);
    let per_pass = w.requests.load(Ordering::SeqCst) - before;
    assert_eq!(per_pass, 4, "2 spot pairs + the USDⓈ-M list + the COIN-M list");
    let passes_a_day = usize::try_from(86_400 / GRID_WATCH_EVERY.as_secs()).expect("small");
    assert_eq!(per_pass * passes_a_day, 6 * 2 + 6 + 6, "a day: 6 N + 6 + 6");
    assert!(w.cells.unrecorded(0).is_empty(), "every read matched the datahub's row");
    assert!(w.cells.order_refusal(&order("ETHUSDT", 100.003)).is_none(), "nothing is superseded");
}

/// **A COARSER tick read by the pass supersedes the symbol**: the difference is handed over, an order off the new grid
/// is refused in words and one on it is signed; the datahub's record moves the lent cell and ends the window.
#[test]
fn a_coarser_read_refuses_an_off_grid_order_until_the_datahub_records_it() {
    let w = world();
    watch_all(&w.cells, &["ETHUSDT"]);
    let lend = lender(&w.cells, &w.facts, Venue::Binance).expect("binance is lent");
    let cell = lend.lend("ETHUSDT").expect("a cell");
    assert_eq!(cell.grid().tick_size, 0.01);

    w.venue.lock().expect("rows").insert("ETHUSDT".into(), spot("ETHUSDT", 0.05));
    run_pass(&w.cells);
    let sent = w.cells.unrecorded(0);
    assert_eq!(sent.len(), 1, "{sent:?}");
    let change = &sent[0].1;
    assert_eq!(
        (change.symbol.as_str(), change.status, change.cause),
        ("ETHUSDT", GridStatus::Listed, GridChangeCause::Periodic)
    );
    assert_eq!(change.properties.tick_size, 0.05);
    assert_eq!(
        change.row.as_ref().map(|r| r.raw_symbol.as_str()),
        Some("ETHUSDT"),
        "the venue's row rides along"
    );
    assert_eq!(cell.generation(), 0, "the cell waits for the datahub's record");

    let refused = w.cells.order_refusal(&order("ETHUSDT", 100.01)).expect("off the new tick");
    assert!(refused.to_string().contains("off the new tick 0.05"), "{refused}");
    assert!(w.cells.order_refusal(&order("ETHUSDT", 100.05)).is_none(), "on the new grid: signed");
    assert!(
        w.cells.order_refusal(&order("XRPUSDT", 1.00001)).is_none(),
        "another symbol is not superseded"
    );
    run_pass(&w.cells);
    assert_eq!(
        w.cells.unrecorded(sent[0].0),
        Vec::new(),
        "the same difference is not handed over again"
    );

    w.kept.lock().expect("kept").insert("ETHUSDT".into(), spot("ETHUSDT", 0.05));
    w.cells.recorded(&recorded("ETHUSDT"));
    assert!(w.cells.unrecorded(0).is_empty());
    assert_eq!(
        (cell.generation(), cell.grid().tick_size),
        (1, 0.05),
        "the cell takes the datahub's row"
    );
    // The cell leads the engine now: an order it still rounds on the old grid is refused in words, never truncated onto
    // the cell's, until the engine has long taken the new grid.
    assert!(
        w.cells.order_refusal(&order("ETHUSDT", 100.01)).is_some(),
        "the engine may lag the cell"
    );
    assert!(w.cells.order_refusal(&order("ETHUSDT", 100.05)).is_none(), "on the new grid: signed");
    w.cells.expire_moved(Instant::now() + MOVED_CHECK_FOR);
    assert!(w.cells.order_refusal(&order("ETHUSDT", 100.01)).is_none(), "the window is over");
}

/// **A FINER grid signs every order of the old one** (a multiple of the coarse step is a multiple of the fine one).
#[test]
fn a_finer_change_signs_every_old_grid_order() {
    let w = world();
    watch_all(&w.cells, &["ETHUSDT"]);
    w.kept.lock().expect("kept").insert("ETHUSDT".into(), spot("ETHUSDT", 0.05));
    run_pass(&w.cells);
    assert_eq!(w.cells.unrecorded(0).len(), 1, "the venue's 0.01 differs from the datahub's 0.05");
    for price in [100.05, 100.1, 99.95] {
        assert!(w.cells.order_refusal(&order("ETHUSDT", price)).is_none(), "{price}");
    }
}

/// **A size off the new lot or under the new minimum is refused too, and a symbol the venue no longer lists takes no
/// order.**
#[test]
fn a_size_off_the_new_lot_or_a_delisted_symbol_is_refused() {
    let w = world();
    watch_all(&w.cells, &["ETHUSDT", "XRPUSDT"]);
    let coarse =
        SymbolProperties { tick_size: 0.01, step_size: 0.1, min_qty: 0.5, ..Default::default() };
    w.venue
        .lock()
        .expect("rows")
        .insert("ETHUSDT".into(), spot("ETHUSDT", 0.01).with_properties(coarse));
    w.venue.lock().expect("rows").remove("XRPUSDT");
    run_pass(&w.cells);
    let sized = |qty: f64| w.cells.order_refusal(&OrderRequest { qty, ..order("ETHUSDT", 100.01) });
    assert!(sized(0.25).expect("off the lot").to_string().contains("off the new lot 0.1"));
    assert!(
        sized(0.3)
            .expect("under the minimum")
            .to_string()
            .contains("under the new minimum size 0.5")
    );
    assert!(sized(0.6).is_none());
    let delisted = w
        .cells
        .unrecorded(0)
        .into_iter()
        .find(|(_, c)| c.symbol == "XRPUSDT")
        .expect("handed over");
    assert_eq!(delisted.1.status, GridStatus::Delisted);
    let refused = w.cells.order_refusal(&order("XRPUSDT", 1.0)).expect("no grid, no order");
    assert!(refused.to_string().contains("no longer lists"), "{refused}");
}

/// **A new minimum admits the float dust of its judgement and no real lot** (decision 0346, `vike_model::cap_on_step`):
/// a size one 1e-7 lot under a minimum of 1,000, or worth one lot under a minimum notional of 99,000, is off the grid
/// (the billionth of the minimum it was judged by let both through), and 0.29 at 100, `28.999999999999996` in an f64,
/// meets a minimum notional of 29.
#[test]
fn a_new_minimum_admits_the_dust_of_its_judgement_and_no_real_lot() {
    let on = |step_size, min_qty, min_notional| SymbolProperties {
        tick_size: 0.01,
        step_size,
        min_qty,
        min_notional,
        ..Default::default()
    };
    let off = |qty, price, grid: SymbolProperties| {
        off_grid(&OrderRequest { qty, ..order("ETHUSDT", price) }, Some(&grid))
    };
    let size = off(999.999_999_9, 1.0, on(1e-7, 1_000.0, 0.0));
    assert!(
        size.as_deref().is_some_and(|w| w.contains("under the new minimum size 1000")),
        "{size:?}"
    );
    let worth = off(999.999_999_9, 99.0, on(1e-7, 0.0, 99_000.0));
    assert!(
        worth.as_deref().is_some_and(|w| w.contains("under the new minimum notional")),
        "{worth:?}"
    );
    assert_eq!(off(0.29, 100.0, on(0.01, 0.0, 29.0)), None);
    assert!(off(0.28, 100.0, on(0.01, 0.0, 29.0)).is_some());
}

/// **A burst of rejects costs ONE re-read**: the first asks the venue at once, the rest within
/// [`INSTANT_REREAD_MIN`] ask nothing; a symbol not watched, or superseded already, is not re-read.
#[test]
fn a_burst_of_rejects_rereads_the_symbol_once() {
    let w = world();
    watch_all(&w.cells, &["ETHUSDT"]);
    let before = w.requests.load(Ordering::SeqCst);
    for _ in 0..10 {
        w.cells.rejected(Venue::Binance, "ETHUSDT");
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    while w.requests.load(Ordering::SeqCst) == before && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(w.requests.load(Ordering::SeqCst) - before, 1, "one read for the burst");

    let now = Instant::now();
    assert!(!w.cells.reread_due(Venue::Binance, "ETHUSDT", now), "inside the minute");
    assert!(
        w.cells.reread_due(Venue::Binance, "ETHUSDT", now + INSTANT_REREAD_MIN),
        "a minute later"
    );
    assert!(!w.cells.reread_due(Venue::Binance, "XRPUSDT", now), "not watched");
}

/// **A venue's grid event is handed over with no read**, on the datahub's row with the event's values.
#[test]
fn an_event_hands_its_values_over_with_no_read() {
    let w = world();
    let before = w.requests.load(Ordering::SeqCst);
    w.cells.announced(Venue::Binance, "ETHUSDT", |grid| grid.tick_size = 0.001);
    assert_eq!(w.requests.load(Ordering::SeqCst), before, "no venue read");
    let sent = w.cells.unrecorded(0);
    assert_eq!(sent.len(), 1);
    assert_eq!((sent[0].1.cause, sent[0].1.properties.tick_size), (GridChangeCause::Event, 0.001));
    assert!(sent[0].1.row.is_none(), "an event carries the grid alone");
    w.cells.announced(Venue::Binance, "ETHUSDT", |grid| grid.tick_size = 0.01);
    assert!(w.cells.unrecorded(0).is_empty(), "an event back on the datahub's row settles it");
}

/// **One slot of the instant path is the symbol's own read, or its lane's**: a perpetual's re-read reads its whole
/// lane once.
#[test]
fn an_instant_read_of_a_lane_symbol_reads_its_lane_once() {
    let w = world();
    let before = w.requests.load(Ordering::SeqCst);
    let slot = GridSlot {
        at: Duration::ZERO,
        venue: Venue::Binance,
        lane: None,
        symbols: vec!["BTCUSDT.P".into()],
    };
    w.cells.read_slot(&slot, GridChangeCause::Reject);
    assert_eq!(w.requests.load(Ordering::SeqCst) - before, 1);
}

// ---- the account-read venues and the bridges' events (step 6) ----------------------------------------

/// A table whose datahub holds every symbol of every venue on a tick of `0.01` (`symbol` `NEW` none).
fn kept_everywhere() -> GridCells {
    let cells = GridCells::default();
    cells.kept_from(Arc::new(|venue: Venue, symbol: &str, _: Option<&str>| {
        (symbol != "NEW").then(|| {
            Instrument::new(venue, symbol, "BASE", "QUOTE", Contract::CryptoSpot)
                .with_properties(grid(0.01))
        })
    }));
    cells
}

/// The door's facts of an account-read venue as the venue states them now (a test moves them), and each ask of it.
type Door = (Arc<Mutex<HashMap<String, f64>>>, Arc<Mutex<Vec<String>>>);

fn door_of(cells: &GridCells, venue: Venue, symbols: &[&str]) -> Door {
    let ticks: HashMap<String, f64> = symbols.iter().map(|s| ((*s).to_string(), 0.01)).collect();
    let (ticks, asked) = (Arc::new(Mutex::new(ticks)), Arc::new(Mutex::new(Vec::new())));
    let (stated, counted) = (Arc::clone(&ticks), Arc::clone(&asked));
    let reader = account_reader(venue, format!("{venue}\u{1f}acct"), move |symbol| {
        counted.lock().expect("asked").push(symbol.to_string());
        match stated.lock().expect("ticks").get(symbol) {
            Some(tick) => Ok(SymbolPropertiesWire {
                properties: grid(*tick),
                ..SymbolPropertiesWire::default()
            }),
            None => Err(SymbolPropertiesRefusal {
                code: SymbolPropertiesRefusalCode::NoInstrument,
                reason: format!("{venue}: no {symbol}"),
                refusal_id: None,
            }),
        }
    });
    cells.read_with(venue, reader);
    for symbol in symbols {
        cells.watch(venue, symbol, GridWatchWhy::Mounted, "acct", true);
    }
    (ticks, asked)
}

/// **Each account-read venue takes its cheapest read** (the spec's §4.1.3): oanda reads the account's whole list once a
/// pass for every watched symbol, fxcm its session's Offers table and dukascopy its sidecar's list (no venue request),
/// alpaca, ig and ibkr one instrument at a time, and ctrader too (one `ProtoOASymbolByIdReq` on its running session). Three watched symbols cost a whole-list venue ONE read
/// a pass (6 a day) and a one-at-a-time venue three (6 N a day); a read equal to the datahub's row hands nothing over.
#[test]
fn each_account_venue_takes_its_cheapest_read_and_an_equal_read_sends_nothing() {
    let cells = kept_everywhere();
    let symbols = ["AAA", "BBB", "CCC"];
    let venues = [
        (Venue::Ctrader, 3),
        (Venue::Oanda, 1),
        (Venue::Fxcm, 1),
        (Venue::Dukascopy, 1),
        (Venue::Alpaca, 3),
        (Venue::Ig, 3),
        (Venue::Ibkr, 3),
    ];
    let doors: Vec<Door> =
        venues.iter().map(|(venue, _)| door_of(&cells, *venue, &symbols)).collect();
    let plan = cells.plan(GRID_WATCH_EVERY);
    let passes_a_day = usize::try_from(86_400 / GRID_WATCH_EVERY.as_secs()).expect("small");
    for (venue, reads) in venues {
        let slots: Vec<&GridSlot> = plan.iter().filter(|slot| slot.venue == venue).collect();
        assert_eq!(slots.len(), reads, "{venue}: {slots:?}");
        assert_eq!(account_reads_whole_list(venue), reads == 1, "{venue}");
        assert_eq!(
            slots.len() * passes_a_day,
            if reads == 1 { 6 } else { 6 * 3 },
            "{venue}: a day"
        );
        let gap = GRID_WATCH_EVERY / u32::try_from(reads).expect("small");
        for (i, slot) in (0u32..).zip(&slots) {
            assert_eq!(slot.at, gap * i, "{venue}: spread evenly over the four hours");
        }
    }
    for slot in &plan {
        cells.read_slot(slot, GridChangeCause::Periodic);
    }
    for (door, (venue, _)) in doors.iter().zip(venues) {
        assert_eq!(
            door.1.lock().expect("asked").len(),
            3,
            "{venue}: each watched symbol answered once"
        );
    }
    assert!(cells.unrecorded(0).is_empty(), "every read matched the datahub's row");

    // ctrader's broker moves BBB: the next pass hands the grid over; a symbol the datahub holds no row of is not.
    doors[0].0.lock().expect("ticks").insert("BBB".into(), 0.05);
    cells.watch(Venue::Ctrader, "NEW", GridWatchWhy::Told, "acct", true);
    doors[0].0.lock().expect("ticks").insert("NEW".into(), 0.5);
    for slot in cells.plan(GRID_WATCH_EVERY).iter().filter(|slot| slot.venue == Venue::Ctrader) {
        cells.read_slot(slot, GridChangeCause::Periodic);
    }
    let sent: Vec<(String, f64)> =
        cells.unrecorded(0).into_iter().map(|(_, c)| (c.symbol, c.properties.tick_size)).collect();
    assert_eq!(sent, [("BBB".to_string(), 0.05)], "no row to write for NEW, so nothing for it");
    assert!(
        cells
            .order_refusal(&OrderRequest { venue: Venue::Ctrader, ..order("BBB", 1.01) })
            .is_some()
    );
}

/// **ctrader's symbol-changed event and an fxcm offer reach the detector** through the sink the daemon installs
/// (`vike_bridge_core::grid_events`): the event's tick, lot and sizes over the datahub's row, handed over with no read;
/// the same grid again settles it, and a symbol the datahub holds no row of is not handed over.
#[test]
fn a_bridges_grid_event_reaches_the_detector_on_the_datahubs_row() {
    let cells = Arc::new(kept_everywhere());
    let sink = grid_event_sink(&cells);
    for venue in [Venue::Ctrader, Venue::Fxcm] {
        sink(
            venue,
            "EURUSD",
            SymbolProperties { tick_size: 0.0001, step_size: 1000.0, ..grid(0.0) },
        );
        let sent = cells.unrecorded(0);
        assert_eq!(sent.len(), 1, "{venue}: {sent:?}");
        let change = &sent[0].1;
        assert_eq!((change.venue, change.cause), (venue, GridChangeCause::Event));
        assert_eq!((change.properties.tick_size, change.properties.step_size), (0.0001, 1000.0));
        sink(venue, "EURUSD", grid(0.01));
        assert!(cells.unrecorded(0).is_empty(), "{venue}: back on the datahub's row");
    }
    sink(Venue::Fxcm, "NEW", grid(0.5));
    assert!(cells.unrecorded(0).is_empty(), "no row to apply the event to");
}

// ---- the cells and the door's grid on the datahub's row (step 6a) -----------------------------------------

#[path = "grid_watch_tests/datahub_row.rs"]
mod datahub_row;
