//! The fake-sidecar kit the dukascopy integration suites share: the fake's path, the configuration
//! a client is started with, the EURUSD orders they send (built on `vike_dukascopy::test_support`'s
//! `order`), the engine that holds one, and the quoting spawn. The `sidecar` binary (`tests/sidecar.rs`) declares it ONCE, `mod support;`, and each
//! suite reads it as `crate::support`.

// A part no suite of the group calls stays compiled for the next one.
#![allow(dead_code)]

use std::sync::Arc;
use std::time::Duration;
use vike_model::Venue;
use vike_order_sessions::OrderSessions;

use vike_dukascopy::feed::QuoteBus;
use vike_dukascopy::test_support::order;
use vike_dukascopy::{DukascopyConfig, ExecutionClientDukascopy};
use vike_execution::testing::RecordingClient;
use vike_execution::{Account, BalanceMode, Engine, Ingest, event_channel};
use vike_model::events::Event;
use vike_model::{OrderRecord, OrderRequest, RiskLimits};
use vike_risk::RiskGate;

pub const BRIDGE: &str = env!("CARGO_BIN_EXE_fake_jforex_bridge");

/// The configuration a client is started with. It also holds the kept list a running gatewayhub reads beside it
/// (`vike_dukascopy::test_support::hold_kept_list_for_tests`), so an order names its instrument by its user name and the
/// client sends the kept row's wire name, as in production (decision 0290). Its order table is the test's
/// (`vike_order_sessions::test_support::table`), as the gatewayhub hands a client the account's: `key` names an order as it does.
pub fn config() -> DukascopyConfig {
    vike_dukascopy::test_support::hold_kept_list_for_tests();
    DukascopyConfig {
        login: "test-login".into(),
        password: vike_model::secret::Secret::new("test-password".into()),
        server: String::new(),
        ledger_mount: None,
        fx_clock: None,
        order_sessions: Some(vike_order_sessions::test_support::table()),
        grids: Some(
            vike_bridge_core::grid_cell::lender_of(vike_model::SymbolProperties::default()),
        ),
    }
}

/// A market order the netting fake fills at `px` (it reads `price` as the fill price).
pub fn priced_order(order_client_id: &str, side: i32, qty: f64, px: f64, ts: i64) -> OrderRequest {
    OrderRequest { side, qty, price: Some(px), timestamp: ts, ..order(order_client_id) }
}

/// A native stop-loss on a long EURUSD position: a reduce-only SELL stop.
pub fn resting_stop(order_client_id: &str) -> OrderRequest {
    OrderRequest {
        order_type: vike_model::OrderType::Stop,
        side: -1,
        trigger_price: Some(1.09),
        reduce_only: true,
        ..order(order_client_id)
    }
}

/// The node's real order FSM holding `req` as a registered order, as the engine of a dukascopy account would.
pub fn engine_holding(req: &OrderRequest) -> Engine<RecordingClient<OrderSessions>> {
    let mut engine = Engine::new(
        Account::new(1.0, Venue::Dukascopy, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        RecordingClient::<OrderSessions>::default(),
        Venue::Dukascopy,
        "EURUSD",
    );
    engine.share_sessions(vike_order_sessions::test_support::table());
    engine.registry.insert(req.order_client_id, OrderRecord::new(req.clone()));
    engine
}

/// A client on the fake started in `mode` (none when empty), publishing onto `bus`. Nothing reads its
/// ingest lane: a tick is not an `Event`, and the fake sends no other.
pub fn spawn(mode: &str, bus: &Arc<QuoteBus>) -> ExecutionClientDukascopy {
    let (events, _rx) = event_channel(64);
    let args: Vec<String> = if mode.is_empty() { vec![] } else { vec![mode.to_string()] };
    ExecutionClientDukascopy::spawn_with_program_quoting(
        BRIDGE,
        &args,
        &config(),
        events,
        Arc::clone(bus),
    )
    .expect("the fake sidecar says ready")
}

/// The pids the fake wrote into its launch log, one per launch.
pub fn launches(log: &std::path::Path) -> Vec<u32> {
    std::fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .map(|l| l.parse().expect("pid line"))
        .collect()
}

/// Every event that is on the lane right now (an exec client's lane carries nothing but events).
pub fn drain(rx: &mut tokio::sync::mpsc::Receiver<Ingest>) -> Vec<Event> {
    vike_bridge_core::execution_drive::drain_ready(|| rx.try_recv().ok())
}

/// Wait up to 20 s for `ready` (the restart and adopt suites' bound); the failure names `what`.
pub fn wait_until(what: &str, ready: impl FnMut() -> bool) {
    vike_log::poll::wait_for(Duration::from_secs(20), what, ready);
}
