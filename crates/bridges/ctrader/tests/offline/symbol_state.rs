//! A symbol the broker CHANGES while the session runs (`ProtoOASymbolChangedEvent`) moves the trading state the exec
//! client judges an opening order by, end to end against the scripted venue.
//!
//! Before this suite the state was the one the broker reported when the session first connected, and an event naming a
//! changed symbol was dropped as an unhandled frame, so a symbol the broker restricted (or freed) later stayed as it
//! was until the session was rebuilt (`docs/ops/known-limitations-2026-10.md`, the cTrader symbol-state row). The
//! scripted venue pushes the event the way the proto documents it; whether and when a real broker does is NOT
//! measured (a demo account cannot be made to change a symbol).

use std::sync::Arc;
use std::time::Duration;

use vike_bridge_core::execution_drive::error_texts;
use vike_ctrader::instrument::trading_state::Restriction;
use vike_ctrader::refusals::RefusalCtraderOrder;
use vike_ctrader::transport::connection::{ConnectionConfig, connect_and_auth_execution};
use vike_ctrader::transport::proto::ProtoOaTradingMode;
use vike_execution::{ExecutionClient, event_channel};
use vike_log::poll::wait_for;
use vike_model::events::Event;
use vike_order_sessions::test_support::{key, table};

use vike_ctrader::test_support::{
    self, FakeCtrader, NoopSink, collect, market_buy, wait_open_filled,
};

/// How long a wait in this file allows before `vike_log::poll::wait_for` fails it (the actor reads a
/// frame, then re-reads the symbols, on its own thread).
const WAIT_FOR: Duration = Duration::from_secs(5);

/// The grids the broker's changes told the grid detector (`vike_bridge_core::grid_events`), by symbol: this binary's one
/// sink, installed by the test that reads it.
static TOLD: std::sync::Mutex<Vec<(String, f64)>> = std::sync::Mutex::new(Vec::new());

#[test]
fn a_symbol_changed_event_moves_the_state_an_opening_order_is_judged_by() {
    vike_bridge_core::grid_events::install(Box::new(|venue, symbol, grid| {
        if venue == vike_model::Venue::Ctrader {
            TOLD.lock().expect("told").push((symbol.to_string(), grid.tick_size));
        }
    }));
    let (server, control) = FakeCtrader::start_symbol_state();
    let config = ConnectionConfig::for_test(server.addr(), "cid", "secret", "token");
    let (events, mut ingest) = event_channel(64);
    let handle =
        connect_and_auth_execution(config, Arc::new(NoopSink), events.clone()).expect("auth ok");
    let symbols = handle.symbols.clone(); // the map the exec client holds: never swapped
    let mut exec =
        test_support::execution_with_no_halt(handle, events, &std::env::temp_dir(), module_path!());
    assert_eq!(symbols.restriction(1), None, "an ordinary symbol at connect");

    // The broker switches EURUSD to close-only: the event is read, the state re-asked, the refusal follows.
    control.change(ProtoOaTradingMode::CloseOnlyMode as i32, true);
    wait_for(WAIT_FOR, "EURUSD close-only", || {
        symbols.restriction(1) == Some(Restriction::CloseOnly)
    });
    // The same re-read's full record states the symbol's grid, and the grid detector is told it with no read of its own
    // (decision 0337's instant path): the broker's five digits, a tick of 0.00001.
    wait_for(WAIT_FOR, "the changed symbol's grid told to the grid detector", || {
        TOLD.lock().expect("told").iter().any(|(symbol, tick)| symbol == "EURUSD" && *tick == 1e-5)
    });
    exec.submit(&market_buy("c-closed"), &table()).unwrap();
    match collect(&mut ingest, 2).as_slice() {
        [Event::OrderSubmitted(_), Event::OrderRejected(r)] => {
            assert_eq!(r.order_client_id, key("c-closed"));
            let error = r
                .error
                .map(vike_errors::NestedError::written)
                .expect("a refusal by name states its error");
            let any = RefusalCtraderOrder::SymbolRestricted {
                name: String::new(),
                mode: "",
                meaning: "",
            };
            assert_eq!(error.id, any.error_code().id, "refused by name (order.not_sent): {r:?}");
            let texts = error_texts(&error);
            assert!(texts.get(1).is_some_and(|mode| mode.contains("CLOSE_ONLY_MODE")), "{texts:?}");
        }
        other => {
            panic!("an opening order in a close-only symbol must be refused by name: {other:?}")
        }
    }
    assert!(!server.saw_all(&["NEW_ORDER_REQ"]), "a refused order must not reach the wire");

    // Hidden from traders (`enabled=false`, light list) is read from the list, not the full record.
    control.change(ProtoOaTradingMode::Enabled as i32, false);
    wait_for(WAIT_FOR, "EURUSD hidden", || symbols.restriction(1) == Some(Restriction::NotVisible));

    // The broker frees it: the next opening order goes out and fills.
    control.change(ProtoOaTradingMode::Enabled as i32, true);
    wait_for(WAIT_FOR, "EURUSD tradable again", || symbols.restriction(1).is_none());
    exec.submit(&market_buy("c-open"), &table()).unwrap();
    wait_open_filled(&mut ingest, "c-open");
    server.assert_saw(&["SYMBOLS_LIST_REQ", "SYMBOL_BY_ID_REQ", "NEW_ORDER_REQ"]);
}

/// A reconnect writes the state its own handshake read into the map the exec client holds, so a change whose event
/// never came (or was never sent) is followed all the same at the next reconnect.
#[test]
fn a_reconnect_reads_the_state_afresh_even_when_no_event_came() {
    let (server, control) = FakeCtrader::start_symbol_state();
    let config = ConnectionConfig::for_test(server.addr(), "cid", "secret", "token");
    let (events, mut ingest) = event_channel(64);
    let handle =
        connect_and_auth_execution(config, Arc::new(NoopSink), events.clone()).expect("auth ok");
    let symbols = handle.symbols.clone();
    let mut exec =
        test_support::execution_with_no_halt(handle, events, &std::env::temp_dir(), module_path!());

    // The broker restricts EURUSD and the session dies before any event: only the reconnect's handshake can tell.
    control.set_quietly(ProtoOaTradingMode::CloseOnlyMode as i32, true);
    control.drop_connection();
    wait_for(WAIT_FOR, "EURUSD close-only, learned by the reconnect's handshake", || {
        symbols.restriction(1) == Some(Restriction::CloseOnly)
    });

    // And frees it again the same way.
    control.set_quietly(ProtoOaTradingMode::Enabled as i32, true);
    control.drop_connection();
    wait_for(WAIT_FOR, "EURUSD freed by the next reconnect's handshake", || {
        symbols.restriction(1).is_none()
    });
    server.wait_until_count_at_least("ACCOUNT_AUTH_REQ", 3, Duration::from_secs(10));

    exec.submit(&market_buy("c-after"), &table()).unwrap();
    wait_open_filled(&mut ingest, "c-after");
}
