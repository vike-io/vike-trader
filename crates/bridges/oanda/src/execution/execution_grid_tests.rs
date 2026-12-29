//! The exec client writes each order on ITS INSTRUMENT'S OWN grid: the body builders on a JPY and a majors
//! grid, and the REAL `run_on` loop on the grids the gatewayhub lends, against a loopback OANDA double that serves
//! the order calls alone (the loop reads no instrument list of its own). The older `execution/execution_tests.rs`
//! keeps its EUR_USD scripts through `run`, lent the majors' grid.
//!
//! ⚠ **Docs-shaped, not captured.** The instrument list below follows OANDA's documentation
//! (<https://developer.oanda.com/rest-live-v20/account-ep/>, `Instrument` at
//! <https://developer.oanda.com/rest-live-v20/primitives-df/>); no practice-account body was recorded, so
//! whether the venue accepts exactly the texts written here is not proven on the wire.

use std::assert_matches;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::mpsc::channel;

use vike_bridge_core::grid_cell::GridCell;
use vike_model::SymbolProperties;
use vike_order_sessions::test_support::{key, table};

use super::*;
use crate::execution::execution_tests::loopback::{Served, spawn_double};
use crate::refusals::RefusalOandaGrid;

/// An order on the USER name `symbol`; the tests' kept list is held first, so the loop finds its wire name.
fn request(symbol: &str, order_type: OrderType, side: i32, price: f64) -> OrderRequest {
    crate::test_support::kept_list_for_tests();
    OrderRequest {
        order_client_id: key("order-client-id-1"),
        venue: VENUE,
        symbol: symbol.into(),
        side,
        qty: 1000.0,
        price: Some(price),
        trigger_price: Some(price),
        order_type,
        ..Default::default()
    }
}

/// The wire text of [`request`]'s key: what a builder writes as `clientExtensions.id`.
fn id() -> OrderClientId {
    table().render(key("order-client-id-1"))
}

fn grid(tick: f64) -> InstrumentGrid {
    InstrumentGrid::from_properties(&SymbolProperties {
        tick_size: tick,
        step_size: 1.0,
        ..Default::default()
    })
    .expect("a power-of-ten grid")
}

#[test]
fn a_jpy_pair_is_written_with_three_decimals_and_a_major_with_five() {
    let jpy = grid(0.001);
    let b = build_order_body_on(
        &request("USDJPY", OrderType::Limit, 1, 150.123),
        &id(),
        "USD_JPY",
        &jpy,
    );
    assert_eq!(b["order"]["instrument"], "USD_JPY");
    assert_eq!(b["order"]["price"], "150.123");
    assert_eq!(b["order"]["units"], "1000");
    let b =
        build_order_body_on(&request("EURJPY", OrderType::Stop, -1, 160.0), &id(), "EUR_JPY", &jpy);
    assert_eq!(b["order"]["type"], "STOP");
    assert_eq!(b["order"]["price"], "160.000", "a stop's trigger is written on the grid too");

    let eur = request("EURUSD", OrderType::Limit, 1, 1.09);
    let b = build_order_body_on(&eur, &id(), "EUR_USD", &grid(0.00001));
    assert_eq!(b["order"]["price"], "1.09000");
}

/// `r` put on a lent grid of `tick` and whole units, as [`run_on`] puts every order before it builds one
/// (`GridBookLent::put_on_grid`, the gate's own law).
fn on_lent(mut r: OrderRequest, tick: f64) -> OrderRequest {
    lent_of(tick).put_on_grid(&mut r).expect("a lent grid");
    r
}

/// The book of ONE lent grid of `tick` and whole units, for every symbol.
fn lent_of(tick: f64) -> GridBookLent {
    let grid = SymbolProperties { tick_size: tick, step_size: 1.0, ..Default::default() };
    GridBookLent::new(Some(vike_bridge_core::grid_cell::lender_of(grid)))
}

/// A limit price off the grid goes out where the gate's law puts it, the tick in the trader's favour, a buy down and a
/// sell up (one grid law, the gate's: this bridge keeps no snap of its own).
#[test]
fn an_off_grid_limit_goes_out_on_the_gates_law() {
    let jpy = grid(0.001);
    let limit = |side| on_lent(request("GBPJPY", OrderType::Limit, side, 190.1234), 0.001);
    let buy = build_order_body_on(&limit(1), &id(), "GBP_JPY", &jpy);
    let sell = build_order_body_on(&limit(-1), &id(), "GBP_JPY", &jpy);
    assert_eq!(buy["order"]["price"], "190.123", "a buy never pays more than it stated");
    assert_eq!(sell["order"]["price"], "190.124", "a sell never takes less than it stated");
    assert_eq!(sell["order"]["units"], "-1000");
}

/// A STOP's trigger off the grid goes AWAY from the market, a buy up and a sell down (the gate's law, the model's
/// `snap_stop`, the owner's G1), so it never fires before its level. A market-if-touched take-profit's trigger goes
/// to the passive side (`snap_limit`), and a replaced stop's new trigger goes as a stop's
/// (`GridBookLent::modified_on_grid`).
#[test]
fn an_off_grid_stop_trigger_goes_away_from_the_market_on_the_wire() {
    let jpy = grid(0.001);
    let stop = |side| {
        build_order_body_on(
            &on_lent(request("GBPJPY", OrderType::Stop, side, 190.1234), 0.001),
            &id(),
            "GBP_JPY",
            &jpy,
        )
    };
    assert_eq!(stop(1)["order"]["price"], "190.124", "a buy stop goes up");
    assert_eq!(stop(-1)["order"]["price"], "190.123", "a sell stop goes down");
    let take_profit = |side| {
        on_lent(
            OrderRequest {
                price: None,
                ..request("GBPJPY", OrderType::TakeProfit, side, 190.1234)
            },
            0.001,
        )
    };
    assert_eq!(
        build_order_body_on(&take_profit(1), &id(), "GBP_JPY", &jpy)["order"]["price"],
        "190.123"
    );
    assert_eq!(
        build_order_body_on(&take_profit(-1), &id(), "GBP_JPY", &jpy)["order"]["price"],
        "190.124"
    );
    let resting = request("GBPJPY", OrderType::Stop, 1, 190.0);
    let (qty, price, _) =
        lent_of(0.001).modified_on_grid(&resting, None, Some(190.1234), None).expect("a lent grid");
    let body = build_replace_body_on(&resting, &id(), "GBP_JPY", qty, price, &jpy)
        .expect("a resting stop replaces");
    assert_eq!(body["order"]["price"], "190.124", "a replaced buy stop goes up too");
}

/// A grid state is not a default: the older builders stay the majors' (the offline fixtures), and a replace on
/// a JPY grid is written on that grid.
#[test]
fn the_fixture_builders_are_the_majors_and_a_replace_follows_its_instruments_grid() {
    let r = request("EURUSD", OrderType::Limit, 1, 1.09);
    assert_eq!(
        build_order_body(&r, &table()),
        build_order_body_on(&r, &id(), "EUR_USD", &InstrumentGrid::MAJORS)
    );
    assert_eq!(build_order_body(&r, &table())["order"]["price"], "1.09000");

    let order = request("USDJPY", OrderType::Limit, 1, 150.123);
    let body = build_replace_body_on(&order, &id(), "USD_JPY", None, Some(150.5), &grid(0.001))
        .expect("a resting limit replaces");
    assert_eq!(body["order"]["price"], "150.500");
    let market = request("USDJPY", OrderType::Market, 1, 150.0);
    let why = build_replace_body_on(&market, &id(), "USD_JPY", None, Some(150.5), &grid(0.001))
        .expect_err("a market cannot be replaced");
    assert_eq!(why, RefusalOandaOrder::ReplaceNotResting { kind: OrderType::Market });
}

// --- the REAL run loop against a loopback OANDA double ---------------------------------------

/// A docs-shaped list, the datahub's rows [`lent`] lends: two real-looking instruments and two garbage ones.
const INSTRUMENTS: &str = r#"{"instruments":[
  {"name":"EUR_USD","type":"CURRENCY","displayName":"EUR/USD","pipLocation":-4,
   "displayPrecision":5,"tradeUnitsPrecision":0,"minimumTradeSize":"1","maximumOrderUnits":"100000000"},
  {"name":"USD_JPY","type":"CURRENCY","displayName":"USD/JPY","pipLocation":-2,
   "displayPrecision":3,"tradeUnitsPrecision":0,"minimumTradeSize":"1","maximumOrderUnits":"100000000"},
  {"name":"NEGPR_USD","type":"CURRENCY","displayName":"NEG/USD","pipLocation":-4,
   "displayPrecision":-1,"tradeUnitsPrecision":0,"minimumTradeSize":"1"},
  {"name":"NOPR_USD","type":"CURRENCY","displayName":"NO/USD","pipLocation":-4,
   "tradeUnitsPrecision":0,"minimumTradeSize":"1"}
],"lastTransactionID":"6399"}"#;

const SUMMARY: &str = r#"{"account":{"currency":"USD"},"lastTransactionID":"6400"}"#;

const ACCEPTED: &str =
    r#"{"orderCreateTransaction":{"id":"6401","type":"LIMIT_ORDER"},"lastTransactionID":"6401"}"#;

const REPLACED: &str = r#"{"orderCancelTransaction":{"id":"6402"},
    "orderCreateTransaction":{"id":"6403","units":"500","price":"150.500"},"lastTransactionID":"6403"}"#;

/// The gatewayhub's lend of [`INSTRUMENTS`]: each row's grid under its user name (`USD_JPY` is `USDJPY`), after
/// `slow` (a first lend may read the venue's list on the asking thread), and the lender's words for a symbol it has no
/// row of.
fn lent_after(slow: std::time::Duration) -> GridBookLent {
    let rows = crate::catalog::parse_instruments(
        &serde_json::from_str(INSTRUMENTS).expect("the list is JSON"),
    );
    let cells: HashMap<String, GridCell> = rows
        .into_iter()
        .map(|row| (row.raw_symbol.replace('_', ""), GridCell::new(row.properties)))
        .collect();
    GridBookLent::new(Some(GridLender::new(move |symbol| {
        thread::sleep(slow);
        cells.get(symbol).cloned().ok_or_else(|| format!("no datahub row of {symbol}"))
    })))
}

fn lent() -> GridBookLent {
    lent_after(std::time::Duration::ZERO)
}

/// Drive the REAL `run_on` loop on `grids` and `commands`; return every event it emitted.
fn drive(
    addr: SocketAddr,
    grids: GridBookLent,
    commands: Vec<ExecutionClientActorCommand>,
) -> Vec<Event> {
    let config = OandaConfig {
        api_token: vike_model::secret::Secret::new("tok".to_string()),
        account_id: "acct-1".to_string(),
        rest_base: format!("http://{addr}"),
        stream_base: format!("http://{addr}"),
    };
    let (events, mut ingest) = vike_execution::event_channel(64);
    let (tx, rx) = channel();
    let last_seen = Arc::new(AtomicU64::new(0));
    let symbols = submitted_symbols();
    let lane = thread::spawn(move || {
        let hedging = crate::account::modes::AccountHedging::stated(false);
        let fence = Arc::new(SubmitFence::new(events.clone()));
        run_on(config, events, &rx, last_seen, symbols, fence, grids, hedging)
    });
    for c in commands {
        tx.send(c).expect("the loop is alive");
    }
    tx.send(ExecutionClientActorCommand::Shutdown).expect("the loop is alive");
    lane.join().expect("the loop returns on Shutdown");
    let mut out = Vec::new();
    while let Some(i) = ingest.blocking_recv() {
        match i {
            vike_execution::Ingest::Event(e) => out.push(e),
            other => panic!("expected Ingest::Event, got {other:?}"),
        }
    }
    out
}

fn submit(
    symbol: &str,
    order_client_id: &str,
    side: i32,
    price: f64,
) -> ExecutionClientActorCommand {
    let mut r = request(symbol, OrderType::Limit, side, price);
    r.order_client_id = key(order_client_id);
    ExecutionClientActorCommand::Submit(Box::new(r), std::time::Instant::now(), table())
}

fn posted(served: &Served, at: usize) -> serde_json::Value {
    serde_json::from_str(&served[at].1).expect("an order body is JSON")
}

/// Each order goes out on its LENT grid, put there by the gate's law, the JPY one with three decimals, and the loop
/// reads no instrument list.
#[test]
fn the_loop_writes_each_order_on_its_lent_grid_and_reads_no_list() {
    let (addr, server) = spawn_double(vec![(200, SUMMARY), (201, ACCEPTED), (201, ACCEPTED)]);
    let evs = drive(
        addr,
        lent(),
        vec![
            submit("USDJPY", "order-client-id-1", 1, 150.1234),
            submit("EURUSD", "order-client-id-2", -1, 1.090004),
        ],
    );
    let served = server.join().expect("double joins");
    let lines: Vec<&str> = served.iter().map(|(l, _)| l.as_str()).collect();
    assert_eq!(
        lines,
        [
            "GET /v3/accounts/acct-1/summary HTTP/1.1",
            "POST /v3/accounts/acct-1/orders HTTP/1.1",
            "POST /v3/accounts/acct-1/orders HTTP/1.1",
        ]
    );
    let (jpy, eur) = (posted(&served, 1), posted(&served, 2));
    assert_eq!(jpy["order"]["instrument"], "USD_JPY");
    assert_eq!(jpy["order"]["price"], "150.123", "a buy's limit down a tick");
    assert_eq!(jpy["order"]["units"], "1000");
    assert_eq!(eur["order"]["instrument"], "EUR_USD");
    assert_eq!(eur["order"]["price"], "1.09001", "a sell's limit up a tick, never down");
    assert_eq!(eur["order"]["units"], "-1000");
    assert_eq!(
        evs.iter().filter(|e| matches!(e, Event::OrderAccepted(_))).count(),
        2,
        "both orders were accepted: {evs:?}"
    );
}

/// **Fail closed**: an instrument whose lent row has no usable precision, or that the gatewayhub lends no grid for,
/// is REFUSED with a sentence (the terminal `OrderRejected`) and nothing is posted; a name the KEPT list carries no row
/// of is refused by the translator before a grid is asked (decision 0290: nothing is guessed from a name).
#[test]
fn an_instrument_without_a_grid_is_rejected_with_a_sentence_and_nothing_is_posted() {
    let (addr, server) = spawn_double(vec![]);
    let evs = drive(
        addr,
        lent(),
        vec![
            submit("NEGPRUSD", "order-client-id-1", 1, 1.0),
            submit("NOPRUSD", "order-client-id-2", 1, 1.0),
            // kept (another account's list carries silver), and no grid lent for it
            submit("XAGUSD", "order-client-id-3", 1, 1.0),
            submit("NOPEUSD", "order-client-id-4", 1, 1.0),
        ],
    );
    assert_eq!(server.join().expect("double joins").len(), 0, "no list read, no POST, no summary");
    let errors: Vec<Option<vike_errors::ErrorCode>> = evs
        .iter()
        .filter_map(|e| match e {
            Event::OrderRejected(r) => Some(r.error.map(vike_errors::NestedError::written)),
            _ => None,
        })
        .collect();
    assert_eq!(errors.len(), 4, "every refused order ends in a terminal event: {evs:?}");
    // displayPrecision -1 is a tick of 10, an absent one a tick of 0: neither a whole number of decimals
    let no_grid = |instrument: &str, tick| {
        RefusalOandaOrder::GridRow {
            instrument: instrument.into(),
            why: RefusalOandaGrid::PriceOff { tick },
        }
        .checked_error()
    };
    assert_eq!(errors[0], no_grid("NEGPR_USD", 10.0), "{evs:?}");
    assert_eq!(errors[1], no_grid("NOPR_USD", 0.0), "{evs:?}");
    let not_lent = RefusalBridgeCoreOrder::GridNotLent {
        symbol: "XAGUSD".into(),
        why: "no datahub row of XAGUSD".into(),
    };
    assert_eq!(errors[2], RefusalOandaOrder::Grid { why: not_lent }.checked_error(), "{evs:?}");
    // the kept list's own words name the user name; the variant says nothing was sent
    let unkept = errors[3].expect("the name's refusal states its error");
    assert_eq!(unkept.id, RefusalOandaOrder::NameNotSent { why: String::new() }.error_code().id);
    assert!(
        vike_bridge_core::execution_drive::error_texts(&unkept)
            .iter()
            .any(|why| why.contains("NOPEUSD") && why.contains("kept list")),
        "{evs:?}"
    );
    assert!(
        evs.iter().filter(|e| matches!(e, Event::OrderSubmitted(_))).count() == 4,
        "each order was announced first: {evs:?}"
    );
}

/// A bridge lent no grid refuses the order with the shared refusal, even for EUR_USD, and reads nothing: no
/// five-decimal default and no list of its own.
#[test]
fn a_bridge_lent_no_grid_refuses_even_a_major_and_reads_nothing() {
    let (addr, server) = spawn_double(vec![]);
    let evs =
        drive(addr, GridBookLent::new(None), vec![submit("EURUSD", "order-client-id-1", 1, 1.09)]);
    assert_eq!(server.join().expect("double joins").len(), 0);
    let error = evs
        .iter()
        .find_map(|e| match e {
            Event::OrderRejected(r) => Some(r.error.map(vike_errors::NestedError::written)),
            _ => None,
        })
        .expect("a terminal rejection");
    let no_lender = RefusalBridgeCoreOrder::GridNoLender { symbol: "EURUSD".into() };
    assert_eq!(error, RefusalOandaOrder::Grid { why: no_lender }.checked_error(), "{evs:?}");
}

/// A replace takes the same lent grid: the JPY replacement is written with three decimals, and a replace lent no
/// grid is the NON-terminal `OrderModifyRejected` (the resting order keeps its terms); a market is refused as one that
/// rests on nothing before any grid is asked.
#[test]
fn a_replace_follows_the_instruments_grid_and_a_missing_grid_is_a_modify_rejection() {
    let order = request("USDJPY", OrderType::Limit, 1, 150.123);
    let modify = |order: OrderRequest, price: f64| ExecutionClientActorCommand::Modify {
        order: Box::new(OrderRequest { qty: 500.0, ..order }),
        new_qty: None,
        new_price: Some(price),
        new_trigger_price: None,
        queued_at: std::time::Instant::now(),
        sessions: table(),
    };

    let (addr, server) = spawn_double(vec![(201, REPLACED)]);
    let evs = drive(addr, lent(), vec![modify(order.clone(), 150.5)]);
    let served = server.join().expect("double joins");
    assert_eq!(served[0].0, "PUT /v3/accounts/acct-1/orders/@order-client-id-1 HTTP/1.1");
    assert_eq!(posted(&served, 0)["order"]["price"], "150.500");
    assert_matches!(&evs[..], [Event::OrderModified(m)] if m.order_client_id == vike_order_sessions::test_support::key("order-client-id-1"));

    let (addr, server) = spawn_double(vec![]);
    let evs = drive(addr, GridBookLent::new(None), vec![modify(order, 150.5)]);
    assert_eq!(server.join().expect("double joins").len(), 0, "nothing was PUT");
    // not sent: no grid was lent, so the order is refused rather than written on a guessed grid
    let unlent = RefusalOandaOrder::Grid {
        why: RefusalBridgeCoreOrder::GridNoLender { symbol: "USDJPY".into() },
    };
    assert_matches!(
        &evs[..], [Event::OrderModifyRejected(r)] if r.error.map(vike_errors::NestedError::written) == unlent.checked_error()
    );

    // a market rests on nothing: refused as such BEFORE any lend, so a symbol lent no grid still hears why
    let (addr, server) = spawn_double(vec![]);
    let market = request("USDJPY", OrderType::Market, 1, 150.0);
    let evs = drive(addr, GridBookLent::new(None), vec![modify(market, 150.5)]);
    assert_eq!(server.join().expect("double joins").len(), 0, "nothing was PUT");
    let not_resting = RefusalOandaOrder::ReplaceNotResting { kind: OrderType::Market };
    assert_matches!(
        &evs[..], [Event::OrderModifyRejected(r)] if r.error.map(vike_errors::NestedError::written) == not_resting.checked_error()
    );
}

/// **A first lend in front of the PUT can spend what a modify had left** (the lender's single-flight read runs on the
/// asking thread): this one is young at dequeue and past `MAX_MODIFY_WAIT` when its grid is lent, so it is refused
/// unsent and the venue hears no PUT.
#[test]
fn a_modify_that_outlives_its_wait_in_the_first_lend_is_not_sent() {
    use vike_bridge_core::exec_actor::MAX_MODIFY_WAIT;
    let nearly = std::time::Instant::now() - MAX_MODIFY_WAIT + std::time::Duration::from_secs(1);
    let order = request("USDJPY", OrderType::Limit, 1, 150.123);
    let (addr, server) = spawn_double(vec![]);
    let evs = drive(
        addr,
        lent_after(std::time::Duration::from_millis(1500)),
        vec![ExecutionClientActorCommand::Modify {
            order: Box::new(OrderRequest { qty: 500.0, ..order }),
            new_qty: None,
            new_price: Some(150.5),
            new_trigger_price: None,
            queued_at: nearly,
            sessions: table(),
        }],
    );
    assert_eq!(server.join().expect("double joins").len(), 0, "no PUT");
    // its wait is measured, so only the refusal's id is pinned: the modify was NOT sent
    let too_old =
        RefusalBridgeCoreOrder::TooOldToModify { waited_s: 0.0, max_s: 0 }.error_code().id;
    assert_matches!(
        &evs[..], [Event::OrderModifyRejected(r)] if r.error.map(vike_errors::NestedError::written).as_ref().map(|e| e.id) == Some(too_old)
    );
}
