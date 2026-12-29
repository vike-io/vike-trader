//! **The trade HUB without a socket**: `AccountSessions`, `AccountSession` and `TradeLeaseHold` driven through their public
//! surface (`open`, `TradeLeaseHold::handle`, `TradeLeaseHold::next`, `TradeLeaseHold::finish`) over a `TradeLaneScript` lane. What a
//! session is for, and what ends it: the adapter outlives a lease, a final detach tears it down and frees
//! the live lock, an orphan is reaped, a slow lease is told to reconcile, a tier the lane bound wrongly
//! never serves an order, and no frame, however extreme, panics the daemon.
#![cfg(feature = "trade")]

use std::sync::Arc;
use std::time::Duration;

use vike_gatewayhub::budget::ledger::Budget;
use vike_gatewayhub::testkit::trade::{
    ExecutionCall, ScriptedAdapter, ScriptedStart, SocketlessHub, TradeCall, TradeLaneScript,
};
use vike_gatewayhub::trade::TradeConfig;
use vike_gatewayhub::trade::lease::{TradeLeaseHold, TradeLeaseHoldFlow, TradeLeaseHoldNext};
use vike_gatewayhub::trade::session::{
    AccountSessions, TradeLeaseOpenAcceptance, TradeLeaseOpenRefusal,
};
use vike_gatewayhub_client::proto::{
    AdapterReply, ArmingRowWire, ArmingTableWire, DetachPhase, ReconcileKind,
    SymbolPropertiesRefusal, SymbolPropertiesRefusalCode, SymbolPropertiesWire, TradeBye,
    TradeDown, TradeUp,
};
use vike_model::ArmingBlock;
use vike_model::EventRingCursor;
use vike_model::OrderCancelIntent;
use vike_model::orders::client_id::OrderIdKey;
use vike_model::{AccountTier, SymbolProperties, VenueRead, VenueReadBalance, VenueReadKind};
use vike_order_sessions::test_support::{key, keys};

use vike_gatewayhub::testkit::fixtures::open_request;
use vike_gatewayhub::testkit::trade_rig;

use trade_rig::{accepted, hub_config, order, start_args};
use vike_log::poll::wait_until;

const WAIT: Duration = Duration::from_secs(5);

fn hub_with(lane: &TradeLaneScript, config: TradeConfig) -> SocketlessHub {
    SocketlessHub(AccountSessions::new(Arc::new(lane.clone()), config, Arc::new(Budget::new())))
}

fn open(hub: &AccountSessions, client_id: &str) -> TradeLeaseOpenAcceptance {
    hub.open(open_request(client_id, AccountTier::Demo)).expect("the open is accepted")
}

/// The next frame the writer would write, within a short bound.
fn next(lease: &TradeLeaseHold) -> TradeLeaseHoldNext {
    lease.next(Duration::from_millis(500))
}

fn expect_frame(lease: &TradeLeaseHold) -> TradeDown {
    match next(lease) {
        TradeLeaseHoldNext::Frame(frame) => frame,
        other => panic!("expected a frame, got {other:?}"),
    }
}

fn start(lease: &Arc<TradeLeaseHold>) -> AdapterReply {
    let (rid, reply) = crate::adapter_start(lease, "binance", 7, false, Duration::from_millis(500));
    assert_eq!(rid, 7);
    reply
}

fn adapter(lane: &TradeLaneScript) -> ScriptedAdapter {
    lane.adapter("binance", None).expect("the adapter was started")
}

#[path = "trade_hub/adapter_lifecycle.rs"]
mod adapter_lifecycle;
#[path = "trade_hub/frames_and_epochs.rs"]
mod frames_and_epochs;
#[path = "trade_hub/reads_and_facts.rs"]
mod reads_and_facts;
#[path = "trade_hub/ring_and_locks.rs"]
mod ring_and_locks;
#[path = "trade_hub/start_currency.rs"]
mod start_currency;
