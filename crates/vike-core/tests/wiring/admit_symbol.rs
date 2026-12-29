//! `Command::AdmitSymbol` through the REAL runtime (decision 0173): spawn_core + the command lane +
//! the event lane + the published snapshot, the surface the node and the GUI actually use.
//!
//! The owner's rule: an ACCOUNT trades any symbol of its exchange at any time. The engine half is a
//! journaled command carrying the new symbol's own facts; this suite pins what the operator gets
//! from it end to end (admitted at first use, snapped on that symbol's grid, filled into that
//! symbol's position, an unknown symbol still refused, published as tradable), and that a refused
//! admission leaves the engine as it was.

use vike_core::spawn_core;
use vike_execution::testing::RecordingClient;
use vike_execution::{Account, BalanceMode, Command, Engine};
use vike_execution::{SymbolAdmission, VenueBlock};
use vike_model::OrderIntent;
use vike_model::Venue;
use vike_model::events::{Event, FillEvent, PositionSide};
use vike_model::{OrderRequest, RiskLimits, SymbolGrid};
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;
use vike_risk::RiskGate;

use crate::kit::handle::wait_for_snapshot;
use vike_core::testkit::test_config;
use vike_execution::testing::said_notes_in;

const VENUE: Venue = Venue::Binance;
const MOUNTED: &str = "BTCUSDT";
const SECOND: &str = "ETHUSDT";

/// A binance/BTCUSDT engine on BTC's coarse grid (tick 0.1, lot 0.001).
fn engine() -> Engine<RecordingClient<OrderSessions>> {
    let limits = RiskLimits { tick_size: Some(0.1), lot_size: Some(0.001), ..RiskLimits::new() };
    let mut engine = Engine::new(
        Account::new(1.0, VENUE, None, BalanceMode::Delta),
        RiskGate::new(limits),
        RecordingClient::<OrderSessions>::default(),
        VENUE,
        MOUNTED,
    );
    engine.share_sessions(vike_order_sessions::test_support::table());
    engine
}

fn eth_admission(route_key: &str) -> Command {
    Command::AdmitSymbol(Box::new(SymbolAdmission {
        route_key: vike_execution::testing::account_key(route_key),
        symbol: SECOND.into(),
        grid: SymbolGrid { tick_size: Some(0.01), lot_size: Some(0.0001), ..SymbolGrid::default() },
        contract_value: None,
        initial_mark: Some(3000.0),
        initial_mark_ms: None,
        quote_currency: None,
        quote_rate: None,
        rate_as_of_ms: None,
        initial_margin_requirement: None,
        release: false,
        margin_mode: None,
    }))
}

fn eth_limit() -> Command {
    Command::Order(OrderIntent::Submit(Box::new(OrderRequest {
        venue: VENUE,
        symbol: SECOND.into(),
        side: 1,
        qty: 0.12346,
        order_type: vike_model::OrderType::Limit,
        price: Some(3000.456),
        ..Default::default()
    })))
}

fn fill(order_client_id: &str, tid: &'static str, symbol: &str, qty: f64, px: f64) -> Event {
    Event::Fill(FillEvent {
        trade_id: tid.into(),
        order_client_id: key(order_client_id),
        venue: VENUE,
        symbol: symbol.into(),
        side: 1,
        last_qty: qty,
        last_price: px,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: "taker".into(),
        timestamp: 1,
        mark_price: None,
        position_side: PositionSide::Both,
    })
}

fn block(snap: &vike_execution::CoreSnapshot) -> &VenueBlock {
    &snap.portfolio.venues[0]
}

#[test]
fn an_order_on_a_second_symbol_is_admitted_snapped_and_folded_on_that_symbol() {
    let handle = spawn_core(engine(), test_config(10_000.0));
    let cell = handle.snapshot_cell();
    handle.send_command(eth_admission(VENUE.word()));
    handle.send_command(eth_limit());
    wait_for_snapshot(&cell, 5, "the ETH order to rest", |s| !s.orders.is_empty());

    let snap = cell.load_full();
    assert!(block(&snap).trades(SECOND), "the published block says the account trades ETH now");
    assert!(!block(&snap).trades("SOLUSDT"), "…and nothing else it was not told");
    let order = &snap.orders[0];
    assert_eq!(order.symbol, SECOND);
    assert!(
        (order.price.unwrap() - 3000.45).abs() < 1e-9,
        "ETH's 0.01 tick, a buy down, got {:?}",
        order.price
    );
    assert!((order.qty - 0.1235).abs() < 1e-9, "ETH's 0.0001 lot, got {}", order.qty);
    let order_client_id = snap.order_sessions.render(order.order_client_id).as_str().to_owned();

    // A symbol nobody admitted is still refused, even beside an admitted one. Sent FIRST: the event
    // lane is FIFO, so once the ETH position below is published the SOL fill has been judged.
    let events = handle.event_sender();
    events.blocking_send(fill("", "t2", "SOLUSDT", 1.0, 150.0)).unwrap();
    // The venue fills the order: the position lands on ETH, never on the mounted BTC.
    events.blocking_send(fill(&order_client_id, "t1", SECOND, 0.1235, 3000.45)).unwrap();
    wait_for_snapshot(&cell, 5, "the ETH position", |s| {
        s.positions.iter().any(|p| p.symbol == SECOND)
    });
    handle.shutdown_and_join();

    let snap = cell.load_full();
    let sizes: Vec<(&str, f64)> =
        snap.positions.iter().map(|p| (p.symbol.as_str(), p.size)).collect();
    assert_eq!(sizes, vec![(SECOND, 0.1235)], "ETH only: no BTC, and no SOL");
}

/// A route key no engine carries is refused by name and changes nothing: no symbol joins the set,
/// and the order that follows is judged as an unadmitted one (the mounted grid), not as ETH.
#[test]
fn an_admission_for_an_unknown_account_is_refused_and_changes_nothing() {
    let handle = spawn_core(engine(), test_config(10_000.0));
    let cell = handle.snapshot_cell();
    handle.send_command(eth_admission("binance#NOBODY"));
    handle.send_command(eth_limit());
    wait_for_snapshot(&cell, 5, "the order to rest", |s| !s.orders.is_empty());
    handle.shutdown_and_join();

    let snap = cell.load_full();
    assert!(!block(&snap).trades(SECOND), "nothing was admitted");
    // the admission's notes: the routing ids whose line began `AdmitSymbol`
    let admission: Vec<&str> = vike_core::NoteCoreRoutingId::ALL
        .into_iter()
        .filter(|id| id.template().starts_with("AdmitSymbol"))
        .map(vike_core::NoteCoreRoutingId::word)
        .collect();
    let said = said_notes_in(&snap, &admission);
    let account =
        |code: &vike_errors::ErrorCode| vike_execution::testing::param_text(code, "account");
    assert!(
        said.iter().any(|code| account(code).as_deref() == Some("binance#NOBODY")),
        "the refusal is in recent events: {said:?}"
    );
    let price = snap.orders[0].price.unwrap();
    assert!((price - 3000.4).abs() < 1e-9, "still the mounted 0.1 tick, a buy down: {price}");
}

/// **A position held in an admitted symbol is valued at the venue's live quotes, not at the price the admission
/// seeded** (the CI box, fxcm, 2026-10-28: the published unrealized PnL of a held admitted pair stayed at the spread of
/// the entry for as long as it was watched while the quotes reached the engine). Through the real runtime: the
/// admission seeds 3000, the position opens at 3001, and the published unrealized PnL is the seed's (-1) until the
/// venue's first quote, then follows it (the long is valued at the bid).
#[test]
fn a_held_admitted_symbol_is_published_at_the_live_quote_after_the_seed() {
    use vike_execution::QuoteUpdate;
    use vike_marketdata::TickQuote;
    let handle = spawn_core(engine(), test_config(10_000.0));
    let cell = handle.snapshot_cell();
    handle.send_command(eth_admission(VENUE.word()));
    // The command and the event lanes are two queues: the fill is sent once the admission is published.
    wait_for_snapshot(&cell, 5, "ETH to be admitted", |s| {
        s.portfolio.venues.first().is_some_and(|b| b.trades(SECOND))
    });
    handle.event_sender().blocking_send(fill("", "t1", SECOND, 1.0, 3001.0)).unwrap();
    let unrealized = |s: &vike_execution::CoreSnapshot| {
        s.positions.iter().find(|p| p.symbol == SECOND).map(|p| p.unrealized)
    };
    wait_for_snapshot(&cell, 5, "the position valued at the seed", |s| {
        unrealized(s).is_some_and(|u| (u - (3000.0 - 3001.0)).abs() < 1e-9)
    });

    handle
        .tick_sender()
        .quote(QuoteUpdate {
            venue: VENUE,
            symbol: SECOND.into(),
            quote: TickQuote {
                timestamp: 5,
                local_timestamp: 5,
                bid: 3050.0,
                ask: 3051.0,
                bid_size: 1.0,
                ask_size: 1.0,
                symbol: SECOND.into(),
            },
            lane: vike_execution::TickLaneNo::NONE,
        })
        .unwrap();
    wait_for_snapshot(&cell, 5, "the position valued at the bid", |s| {
        unrealized(s).is_some_and(|u| (u - (3050.0 - 3001.0)).abs() < 1e-9)
    });
    handle.shutdown_and_join();
}
