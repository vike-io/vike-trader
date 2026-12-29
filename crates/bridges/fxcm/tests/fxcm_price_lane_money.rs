//! **A foreign-quoted pair, end to end through a SCRIPTED FXCM session**: ONE docs-shaped Offers table behind the real
//! registry (`vike_fxcm::account::reads`) feeds the PRICE LANE (`vike_fxcm::feed::process_engine`, the engine the gatewayhub's
//! stream holds its pairs on) and the CONVERSION RATE (`vike_fxcm::account::reads::quoted_facts`, what the gatewayhub's facts lane
//! answers), and an engine that admits USDJPY at that rate books a 10,000-yen move at 150.10 as 66.62 DOLLARS.
//!
//! The session is a fake: nothing here has met a ForexConnect session, and the Offers rows are shaped from the
//! ForexConnect documentation (`vendor/fcsdk/doc`: `ContractCurrency` is the BASE currency, `InstrumentType` 1 is
//! forex), the way `crates/bridges/fxcm/src/account/reads_tests.rs` shapes them. What it proves is the wiring and the
//! orientation: that the quote the price lane delivers and the rate the facts lane states come from the same
//! table, that a yen is a fraction of a dollar (`1/150`, never `150`), and that the engine's money follows.

use std::sync::{Arc, Mutex};
use std::time::Duration;
use vike_model::Venue;
use vike_order_sessions::OrderSessions;

use serde_json::json;
use vike_bridge_core::data_client::bus::client::DataClientBusClient;
use vike_data::{DataClient, DataClientSink, RecordingSink};
use vike_execution::testing::RecordingClient;
use vike_execution::{
    Account, AdmitOutcome, BalanceMode, Engine, EventBusOutbox, EventHandler, SymbolAdmission,
};
use vike_fxcm::account::quote_rate::PropertiesRead;
use vike_fxcm::account::reads::{self, SessionReads};
use vike_fxcm::feed::process_engine;
use vike_log::poll::wait_for;
use vike_marketdata::Symbol;
use vike_model::events::{Event, FillEvent, PositionSide};
use vike_model::{RiskLimits, SymbolGrid};
use vike_risk::RiskGate;

/// One row of `forex_connect_offers`, in the shim's own key set.
fn row(name: &str, bid: f64, ask: f64, digits: i64) -> serde_json::Value {
    json!({
        "instrument": name, "bid": bid, "ask": ask, "digits": digits, "instrument_type": 1,
        "contract_currency": name.split('/').next().unwrap_or_default(), "contract_multiplier": 1.0,
        "subscription": "T", "trading_status": "O", "bid_tradable": "T", "ask_tradable": "T",
        "base_unit": 1000, "quote_age_ms": 300
    })
}

fn table(usdjpy_bid: f64, usdjpy_ask: f64) -> String {
    serde_json::Value::Array(vec![
        row("EUR/USD", 1.0998, 1.1002, 5),
        row("USD/JPY", usdjpy_bid, usdjpy_ask, 3),
        row("GBP/USD", 1.3498, 1.3502, 5),
    ])
    .to_string()
}

/// The account's running session: its currency (`BASE_CRNCY`) and the Offers table as it stands now.
struct Session {
    offers: Mutex<String>,
}

impl SessionReads for Session {
    fn system_properties(&self) -> PropertiesRead {
        PropertiesRead::Json(json!({ "BASE_CRNCY": "USD" }).to_string())
    }

    fn offers(&self) -> Result<String, String> {
        Ok(self.offers.lock().unwrap().clone())
    }
}

/// How long a wait in this file allows before `vike_log::poll::wait_for` fails it.
const WAIT_FOR: Duration = Duration::from_secs(20);

fn fill(trade_id: &'static str, side: i32, qty: f64, px: f64, ts: i64) -> FillEvent {
    FillEvent {
        trade_id: trade_id.into(),
        order_client_id: Default::default(),
        venue: Venue::Fxcm,
        symbol: "USDJPY".into(),
        side,
        last_qty: qty,
        last_price: px,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: "taker".into(),
        timestamp: ts,
        mark_price: None,
        position_side: PositionSide::Both,
    }
}

/// The admission the node builds from the facts the gatewayhub answered for USDJPY.
fn admission(facts: &vike_bridge_core::quote_rate::SymbolPropertiesQuote) -> SymbolAdmission {
    let quote = facts.quote.as_ref().expect("a yen pair on a dollar account carries a rate");
    SymbolAdmission {
        route_key: vike_model::accounts::account_keys::AccountRef::from_word("fxcm")
            .expect("a key"),
        symbol: "USDJPY".into(),
        grid: SymbolGrid {
            tick_size: Some(facts.properties.tick_size),
            lot_size: Some(facts.properties.step_size),
            ..SymbolGrid::default()
        },
        contract_value: None,
        initial_mark: None,
        initial_mark_ms: None,
        quote_currency: Some(quote.quote_currency),
        quote_rate: Some(quote.account_per_quote.get()),
        rate_as_of_ms: Some(quote.as_of_ms),
        initial_margin_requirement: None,
        release: false,
        margin_mode: None,
    }
}

#[test]
fn a_yen_move_at_150_10_books_66_62_dollars_from_one_scripted_session() {
    // The price lane names a row by the name STORED on its kept row (the owner's ruling «Б», 2026-11-16).
    vike_fxcm::instrument::names::kept_list_for_tests();
    let session = Arc::new(Session { offers: Mutex::new(table(149.98, 150.02)) });
    let entry = reads::register("", Arc::clone(&session) as Arc<dyn SessionReads>);

    // 1. THE PRICE LANE: asking the pair starts the poll of the running session's table.
    let ticks = Arc::new(RecordingSink::default());
    let engine = process_engine().expect("fxcm's row is served");
    let mut stream =
        DataClientBusClient::new(engine, Arc::clone(&ticks) as Arc<dyn DataClientSink>, || {});
    stream.subscribe_quotes(Symbol::new("USDJPY")).expect("a session is registered");
    stream.subscribe_quotes(Symbol::new("GBPUSD")).expect("a second pair costs no second request");
    wait_for(WAIT_FOR, "the first quote", || ticks.quotes().iter().any(|q| q.1 == "USDJPY"));
    let first = ticks.quotes().into_iter().find(|q| q.1 == "USDJPY").expect("a quote").2;
    assert_eq!((first.bid, first.ask), (149.98, 150.02));
    let open_price = (first.bid + first.ask) / 2.0;
    assert!((open_price - 150.00).abs() < 1e-9, "{open_price}");

    // 2. THE RATE, off the same table: a yen is a fraction of a dollar.
    let opening = reads::quoted_facts("", "USDJPY").expect("facts");
    let rate = opening.quote.as_ref().expect("a rate").account_per_quote.get();
    assert!((rate - 1.0 / 150.00).abs() < 1e-15, "{rate}");
    assert!(rate < 0.01, "a yen is worth well under a cent, never 150: {rate}");

    // 3. THE ENGINE: a dollar account that admitted the pair at that rate opens 100,000 units.
    let mut engine = Engine::new(
        Account::new(1.0, Venue::Fxcm, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        RecordingClient::<OrderSessions>::default(),
        Venue::Fxcm,
        "EURUSD",
    );
    engine.set_account_currency("USD").expect("a currency code");
    let as_of = opening.quote.as_ref().expect("a rate").as_of_ms;
    engine.now_ms = as_of;
    assert_eq!(engine.admit_symbol(&admission(&opening)), AdmitOutcome::Admitted);
    engine.on_event(
        &Event::Fill(fill("open", 1, 100_000.0, open_price, as_of)),
        &mut EventBusOutbox::default(),
    );
    let notional =
        engine.account.contract_value_of_key("USDJPY".into()).gross_notional(100_000.0, open_price);
    assert!((notional - 100_000.0).abs() < 1e-6, "{notional}: 100,000 dollars, not 15,000,000 yen");

    // 4. THE MARKET MOVES 0.10: the lane prices the new quote, the facts restate the rate, the engine closes.
    *session.offers.lock().unwrap() = table(150.08, 150.12);
    wait_for(WAIT_FOR, "the moved quote", || ticks.quotes().iter().any(|q| q.2.bid == 150.08));
    let moved = ticks.quotes().into_iter().rfind(|q| q.1 == "USDJPY").expect("a quote").2;
    let close_price = (moved.bid + moved.ask) / 2.0;
    assert!((close_price - 150.10).abs() < 1e-9, "{close_price}");
    let closing = reads::quoted_facts("", "USDJPY").expect("facts");
    let new_rate = closing.quote.as_ref().expect("a rate").account_per_quote.get();
    assert!((new_rate - 1.0 / 150.10).abs() < 1e-15, "{new_rate}");
    engine.now_ms = closing.quote.as_ref().expect("a rate").as_of_ms.max(as_of + 1);
    assert_eq!(engine.admit_symbol(&admission(&closing)), AdmitOutcome::Refreshed);
    engine.on_event(
        &Event::Fill(fill("close", -1, 100_000.0, close_price, engine.now_ms)),
        &mut EventBusOutbox::default(),
    );
    let realized = engine.account.realized_pnl;
    assert_eq!((realized * 100.0).round() / 100.0, 66.62, "{realized}");
    assert!(
        (realized - 10_000.0).abs() > 1.0,
        "NOT the 10,000 \"dollars\" an unconverted engine books"
    );

    stream.shutdown();
    reads::unregister("", &entry);
}
