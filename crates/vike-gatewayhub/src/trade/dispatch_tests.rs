//! **A key the daemon's table did not give is refused at the dispatcher, never sent, never dropped** (plan D's N5″-3,
//! `super::key_refused`): a lease frame carrying such a key goes through the real session, the real dispatch thread and
//! the bridge's door (the scripted client renders the key, as a bridge does, and finds nothing), and the ring then
//! carries what the contract owes: a submit's terminal `OrderRejected`, a cancel's and a modify's non-terminal advisory,
//! each saying nothing was sent, and the bridge was handed none of them. And every other call into the bridge (a
//! confirm, a teaching, a wire-id ask, a resolve's re-query) hands it the order's key too (plan D's N5″-5).

use std::sync::Arc;
use std::time::{Duration, Instant};

use vike_execution::execution_engine::RefusalExecutionOrder;
use vike_gatewayhub_client::proto::{AdapterStart, TradeDown, TradeUp};
use vike_model::events::Event;
use vike_model::orders::client_id::{FOREIGN_SESSION, OrderIdKey, OrderIdSuffix};
use vike_model::{AccountTier, HaltAdmit, OrderCancelIntent, OrderRequest};
use vike_order_sessions::test_support::key;

use crate::budget::ledger::Budget;
use crate::testkit::trade::{ExecutionCall, TradeLaneScript};
use crate::testkit::trade_rig::hub_config;
use crate::trade::lease::{TradeLeaseHold, TradeLeaseHoldFlow, TradeLeaseHoldNext};
use crate::trade::session::{AccountSessions, TradeLeaseOpenRequest};

const WAIT: Duration = Duration::from_secs(5);

/// A key this daemon's table never gave: a foreign id's number far past any it numbered, so it renders empty.
fn stranger(n: u64) -> OrderIdKey {
    OrderIdKey::from_numbers(FOREIGN_SESSION, 1_000_000 + n, OrderIdSuffix::NONE)
        .expect("a foreign key carries no suffix")
}

fn order(order_client_id: &str) -> OrderRequest {
    OrderRequest {
        order_client_id: key(order_client_id),
        venue: vike_model::Venue::Binance,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        price: Some(100.0),
        timestamp: 1_700_000_000_000,
        ..Default::default()
    }
}

#[test]
fn a_key_the_table_did_not_give_is_answered_and_never_reaches_the_bridge() {
    let lane = TradeLaneScript::new(&["binance"]);
    let (hub, lease) = started(&lane);

    // A submit and a modify carry the key in their order; a cancel names it.
    let keyed = |key| OrderRequest { order_client_id: key, ..order("keyed") };
    let frames = [
        TradeUp::Submit { command_sequence: 1, order: keyed(stranger(1)) },
        TradeUp::Cancel {
            command_sequence: 2,
            order_client_id: stranger(2),
            intent: OrderCancelIntent::Unspecified,
        },
        TradeUp::Modify {
            command_sequence: 3,
            order: keyed(stranger(3)),
            new_qty: Some(2.0),
            new_price: None,
            new_trigger_price: None,
        },
    ];
    for frame in frames {
        assert_eq!(lease.handle(frame), TradeLeaseHoldFlow::Continue);
    }

    // The refusal is its `error` alone (SPEC_NO_TEXT §5), which renders back to the old words.
    let key_not_in_table = RefusalExecutionOrder::OrderKeyNotInTable;
    assert_eq!(key_not_in_table.to_string(), vike_execution::ORDER_KEY_NOT_IN_TABLE);
    let mut answers = Vec::new();
    let deadline = Instant::now() + WAIT;
    while answers.len() < 3 {
        assert!(Instant::now() < deadline, "the dispatcher never answered all three: {answers:?}");
        match lease.next(Duration::from_millis(100)) {
            TradeLeaseHoldNext::Frame(TradeDown::Event { event, .. }) => {
                let answer = match &event {
                    Event::OrderRejected(r) => ("OrderRejected", &r.error),
                    Event::OrderCancelRejected(r) => ("OrderCancelRejected", &r.error),
                    Event::OrderModifyRejected(r) => ("OrderModifyRejected", &r.error),
                    _ => continue,
                };
                let named = *event.order_client_id().expect("an order event");
                assert_eq!(
                    answer.1.map(vike_errors::NestedError::written),
                    key_not_in_table.checked_error(),
                    "{named:?}"
                );
                answers.push((answer.0, named));
            }
            TradeLeaseHoldNext::Frame(_) | TradeLeaseHoldNext::Idle => {}
            other => panic!("the lease ended: {other:?}"),
        }
    }
    assert_eq!(
        answers,
        [
            ("OrderRejected", stranger(1)),
            ("OrderCancelRejected", stranger(2)),
            ("OrderModifyRejected", stranger(3)),
        ],
        "a submit's terminal, then a cancel's and a modify's advisory, each naming its order"
    );

    let adapter = lane.adapter("binance", None).expect("the adapter was started");
    let sent: Vec<ExecutionCall> = adapter
        .calls()
        .into_iter()
        .filter(|c| {
            matches!(
                c,
                ExecutionCall::Submit(_)
                    | ExecutionCall::SubmitBatch(_)
                    | ExecutionCall::Cancel { .. }
                    | ExecutionCall::CancelBatch { .. }
                    | ExecutionCall::Modify { .. }
            )
        })
        .collect();
    assert_eq!(sent, Vec::<ExecutionCall>::new(), "the bridge was handed nothing");
    hub.end_attached_leases();
    hub.shutdown();
}

/// **The dispatcher hands the bridge each order's key for a confirm, a teaching, a wire-id ask and a resolve's
/// re-query** (plan D's N5″-5): the key the lease read, which the bridge renders to the order's own text.
#[test]
fn the_confirm_the_adopt_the_wire_ids_and_the_resolve_reach_the_bridge_by_key() {
    let lane = TradeLaneScript::new(&["binance"]).with_resolver("binance");
    let (hub, lease) = started(&lane);
    let adapter = lane.adapter("binance", None).expect("the adapter was started");
    adapter.set_wire_id("c-wire", "0xc-wire");
    let key = |id: &str| hub.order_sessions().parse(id);

    let frames = [
        TradeUp::Confirm { command_sequence: 1, order_client_id: key("c-conf") },
        TradeUp::AdoptRestored {
            command_sequence: 2,
            pairs: vec![(key("c-old"), "BTCUSDT".to_string())],
            venue_ids: Vec::new(),
        },
        TradeUp::WireIds { rid: 3, order_client_ids: vec![key("c-wire")] },
        TradeUp::ResolveOrders { rid: 4, order_client_ids: vec![key("c-lost")] },
    ];
    for frame in frames {
        assert_eq!(lease.handle(frame), TradeLeaseHoldFlow::Continue);
    }

    // The dispatch thread is FIFO: once the resolve's answer is out, every command before it ran.
    let (mut wire_pairs, mut resolved) = (None, false);
    let deadline = Instant::now() + WAIT;
    while !resolved {
        assert!(Instant::now() < deadline, "the dispatcher never answered the resolve");
        match lease.next(Duration::from_millis(100)) {
            TradeLeaseHoldNext::Frame(TradeDown::WireIdsReply { pairs, .. }) => {
                wire_pairs = Some(pairs);
            }
            TradeLeaseHoldNext::Frame(TradeDown::OrdersResolved { .. }) => resolved = true,
            TradeLeaseHoldNext::Frame(_) | TradeLeaseHoldNext::Idle => {}
            other => panic!("the lease ended: {other:?}"),
        }
    }
    assert_eq!(
        wire_pairs,
        Some(vec![(key("c-wire"), "0xc-wire".to_string())]),
        "the wire id the bridge answered for the order's key"
    );
    let asked: Vec<ExecutionCall> = adapter
        .calls()
        .into_iter()
        .filter(|c| matches!(c, ExecutionCall::Confirm(_) | ExecutionCall::AdoptRestored(_)))
        .collect();
    assert_eq!(
        asked,
        [
            ExecutionCall::Confirm("c-conf".into()),
            ExecutionCall::AdoptRestored(vec![vike_execution::RestoredOrder::new(
                key("c-old"),
                "BTCUSDT"
            )]),
            ExecutionCall::Confirm("c-lost".into()),
        ],
        "every door by its order's key, rendered to the order's own text, in order"
    );
    hub.end_attached_leases();
    hub.shutdown();
}

/// A hub over `lane` with one lease on its binance account at demo, its adapter started on `BTCUSDT`.
fn started(lane: &TradeLaneScript) -> (Arc<AccountSessions>, Arc<TradeLeaseHold>) {
    let hub = AccountSessions::new(Arc::new(lane.clone()), hub_config(), Arc::new(Budget::new()));
    let lease = hub
        .open(TradeLeaseOpenRequest {
            client_id: "tradehub-1".to_string(),
            account: vike_execution::testing::account_key("binance"),
            tier: AccountTier::Demo,
            resume: None,
            takeover: false,
            key_id: Some("nk-test".to_string()),
            closer: Arc::new(|| {}),
        })
        .unwrap_or_else(|e| panic!("the open is accepted: {e:?}"))
        .lease;
    let start = AdapterStart {
        rid: 7,
        symbol: "BTCUSDT".to_string(),
        declared_legs: Vec::new(),
        reconcile_enabled: false,
        takes_trigger: false,
        risk: None,
        market_slippage: None,
        halt_admit: HaltAdmit::Admit,
        withhold: None,
        account_leverage: None,
        read_account_currency: false,
        route_key: vike_execution::testing::account_key("binance"),
    };
    assert_eq!(lease.handle(TradeUp::AdapterStart(start)), TradeLeaseHoldFlow::Continue);
    (hub, lease)
}
