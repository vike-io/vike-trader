//! The TRADE SEAM (`crate::trade::lane::TradeLane`) and its scripted lane (`testkit::trade`): the
//! contract W9b's real lane (`TradeLaneBridge`) implements and every later session test stands on.
//!
//! Compiled with feature `trade` (this crate's self dev-dependency turns it on for its own tests; a
//! build without it compiles this file to nothing).
#![cfg(feature = "trade")]

use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;

use vike_execution::Ingest;
use vike_gatewayhub::testkit::trade::{ExecutionCall, ScriptedStart, TradeCall, TradeLaneScript};
use vike_gatewayhub::testkit::trade_rig;
use vike_gatewayhub::trade::lane::TradeLane;
use vike_gatewayhub_client::proto::{
    AdapterStart, NetReadingWire, PreflightLegWire, PreflightStep,
};
use vike_model::AccountTier;
use vike_model::ArmingBlock;
use vike_model::OrderCancelIntent;
use vike_model::OrderRequest;
use vike_model::events::{Event, OrderAccepted};
use vike_order_sessions::test_support::key;

fn start() -> AdapterStart {
    AdapterStart {
        rid: 1,
        takes_trigger: true,
        route_key: vike_execution::testing::account_key("binance"),
        ..trade_rig::start_args()
    }
}

fn order(order_client_id: &str) -> OrderRequest {
    OrderRequest { timestamp: 1, ..trade_rig::order(order_client_id) }
}

/// The lane is object-safe: the server holds it as `Arc<dyn TradeLane>`.
#[test]
fn the_lane_is_a_trait_object_and_its_venues_are_a_build_fact() {
    let lane: Arc<dyn TradeLane> = Arc::new(TradeLaneScript::new(&["binance", "bybit"]));
    assert_eq!(lane.venues(), [vike_model::Venue::Binance, vike_model::Venue::Bybit]);
    // A venue that is down is a refused start, never a missing advertisement.
    let down = TradeLaneScript::new(&["binance"]).with_start(
        "binance",
        None,
        ScriptedStart::refuse(ArmingBlock::AdapterFailed, "the venue login failed"),
    );
    assert_eq!(down.venues(), [vike_model::Venue::Binance]);
    let (events, _rx) = vike_execution::event_channel(4);
    let refused = down
        .start_adapter(
            vike_execution::testing::account_key("binance"),
            AccountTier::Demo,
            &start(),
            events,
            None,
        )
        .expect_err("scripted refusal");
    assert_eq!(refused.block, ArmingBlock::AdapterFailed);
    assert_eq!(refused.refusal_text, "the venue login failed");
    assert_eq!(down.venues(), [vike_model::Venue::Binance]);
}

/// A started adapter hands back its facts, its exec client and its reconcile client; the lane keeps the
/// sender the bridge pumps push into, and a test plays the venue through it.
#[test]
fn a_started_adapter_carries_its_facts_and_its_event_lane() {
    let lane = TradeLaneScript::new(&["binance"]).with_start(
        "binance",
        None,
        ScriptedStart::live().contract_value(vike_model::ContractValue::inverse(1.0)),
    );
    let (events, mut rx) = vike_execution::event_channel(8);
    let (trigger_tx, trigger_rx) = mpsc::channel();
    let started = lane
        .start_adapter(
            vike_execution::testing::account_key("binance"),
            AccountTier::Demo,
            &start(),
            events.routed(vike_execution::testing::account_key("binance")),
            Some(trigger_tx),
        )
        .expect("scripted start");
    assert_eq!(started.bound_tier, AccountTier::Demo);
    assert_eq!(started.contract_value, Some(vike_model::ContractValue::inverse(1.0)));
    assert!(started.reconcile.is_some());

    let adapter = lane.adapter("binance", None).expect("the adapter handle");
    assert!(adapter.emit(Event::OrderAccepted(OrderAccepted {
        order_client_id: key("c1"),
        venue_order_id: None,
        timestamp: 5,
    })));
    match rx.try_recv().expect("the event reached the lane's receiver") {
        Ingest::Event(Event::OrderAccepted(a)) => assert_eq!(a.order_client_id, key("c1")),
        other => panic!("unexpected ingest: {other:?}"),
    }
    assert!(adapter.fire_trigger());
    assert!(trigger_rx.recv_timeout(Duration::from_secs(1)).is_ok());

    // The exec client records every call, in order, each key rendered.
    let mut client = started.client;
    let sessions = vike_order_sessions::test_support::table();
    client.submit(&order("c1"), &sessions).expect("recorded");
    client.cancel(key("c1"), &sessions, OrderCancelIntent::Unspecified).expect("recorded");
    client.cancel(key("c2"), &sessions, OrderCancelIntent::RiskOff).expect("recorded");
    client
        .cancel_batch(&[key("c3"), key("c4")], &sessions, OrderCancelIntent::Routine)
        .expect("recorded");
    client.confirm(key("c1"), &sessions).expect("recorded");
    client.begin_detach();
    client.detach();
    client.detach();
    let calls = adapter.calls();
    assert_eq!(calls[0], ExecutionCall::Submit(order("c1")));
    assert_eq!(
        calls[1],
        ExecutionCall::Cancel {
            order_client_id: "c1".into(),
            intent: OrderCancelIntent::Unspecified
        }
    );
    assert_eq!(
        calls[2],
        ExecutionCall::Cancel { order_client_id: "c2".into(), intent: OrderCancelIntent::RiskOff }
    );
    assert_eq!(
        calls[3],
        ExecutionCall::CancelBatch {
            order_client_ids: vec!["c3".into(), "c4".into()],
            intent: OrderCancelIntent::Routine
        }
    );
    assert_eq!(calls[4], ExecutionCall::Confirm("c1".into()));
    assert!(adapter.is_detached());
    // A detached adapter has dropped its lane: nothing more can be played into it.
    assert!(!adapter.emit(Event::OrderAccepted(OrderAccepted {
        order_client_id: key("late"),
        venue_order_id: None,
        timestamp: 6,
    })));
}

/// The lane records what it was asked, a start included, before it answers.
#[test]
fn every_lane_call_is_recorded_in_arrival_order() {
    let lane = TradeLaneScript::new(&["binance"])
        .with_tier("binance", Some("ALT"), Ok(AccountTier::Live))
        .with_legs(vec![PreflightLegWire::Network {
            reading: NetReadingWire::Alive,
            rounds: Some(3),
            since_ms: None,
        }]);
    assert_eq!(
        lane.account_tier(vike_execution::testing::account_key("binance")),
        Ok(AccountTier::Demo)
    );
    assert_eq!(
        lane.account_tier(vike_execution::testing::account_key("binance#ALT")),
        Ok(AccountTier::Live)
    );
    let _ = lane.arming_table();
    let answer = lane.preflight(&[vike_model::Venue::Binance], PreflightStep::Batch);
    assert_eq!(answer.legs.len(), 1);
    let (events, _rx) = vike_execution::event_channel(4);
    let started = lane
        .start_adapter(
            vike_execution::testing::account_key("binance"),
            AccountTier::Demo,
            &start(),
            events,
            None,
        )
        .expect("a default start is live");
    let binance = vike_execution::testing::account_key("binance");
    assert!(lane.record_identity(binance, AccountTier::Demo, started.bound_tier, None).is_ok());
    let calls = lane.calls();
    assert!(matches!(calls[0], TradeCall::AccountTier { .. }));
    assert!(matches!(calls[2], TradeCall::ArmingTable));
    assert_eq!(
        calls[3],
        TradeCall::Preflight {
            venues: vec![vike_model::Venue::Binance],
            step: PreflightStep::Batch
        }
    );
    assert!(matches!(calls[4], TradeCall::Start { trigger: false, .. }));
    assert!(matches!(calls[5], TradeCall::RecordIdentity { had_reconcile: false, .. }));
    assert_eq!(lane.starts(), 1);
}

/// An account that does not run is NOT RUNNING with the cause as a word, never a paper stand-in; and the
/// by-order-client-id lookup is a per-venue fact the lane states.
#[test]
fn a_tier_that_cannot_be_stated_is_a_block_and_a_resolver_is_a_per_venue_fact() {
    let lane = TradeLaneScript::new(&["binance", "okx"])
        .with_tier("okx", None, Err(ArmingBlock::AccountInactive))
        .with_resolver("binance");
    assert_eq!(
        lane.account_tier(vike_execution::testing::account_key("okx")),
        Err(ArmingBlock::AccountInactive)
    );
    assert!(lane.resolves_by_order_client_id(vike_model::Venue::Binance));
    assert!(!lane.resolves_by_order_client_id(vike_model::Venue::Okx));
}
