//! **The bridge by KEY** (plan D's N5″-4): a key this process's table did not give reaches neither the venue nor the
//! lane. The run by keys the table did give is pinned byte for byte by the order-id goldens (`order_id_pin`).

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Value, json};
use vike_bridge_core::execution_drive::drain_ready;
use vike_execution::{ExecutionClient, ORDER_KEY_NOT_IN_TABLE};
use vike_model::orders::client_id::{FOREIGN_SESSION, OrderIdSuffix};
use vike_model::{OrderCancelIntent, OrderType};
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;

use super::*;
use crate::execution::test_support::{FakeServer, Reply, declare_direct_egress};

const KEY: &str = "0x1111111111111111111111111111111111111111111111111111111111111111";
const TOKEN: &str = "32338220190071351435772801779725302244575775216413325951443816017994629993401";
const MAX: &str = "115792089237316195423570985008687907853269984665640564039457584007913129639935";
/// The host a client is handed where no request may go (the `.invalid` TLD never resolves).
const NO_HOST: &str = "http://unused.invalid";

/// A loopback CLOB: a funded, approved wallet; each `POST /order` named `0xaaa1`, `0xaaa2`, … in turn; a cancel lists
/// the id it named as `canceled`.
fn venue() -> FakeServer {
    let posted = AtomicUsize::new(0);
    FakeServer::start(move |req| match (req.method.as_str(), req.path()) {
        ("GET", "/balance-allowance") => {
            Reply::json(200, json!({ "balance": "90000000", "allowance": MAX }))
        }
        ("POST", "/order") => {
            let id = format!("0xaaa{}", posted.fetch_add(1, Ordering::SeqCst) + 1);
            Reply::json(200, json!({ "success": true, "orderID": id, "status": "live" }))
        }
        ("DELETE", "/order") => {
            let sent: Value = serde_json::from_str(&req.body).unwrap_or_default();
            Reply::json(200, json!({ "canceled": [sent["orderID"]], "not_canceled": {} }))
        }
        _ => Reply::json(404, json!({ "error": "not found" })),
    })
}

/// A bare-key (EOA) account the loopback CLOB serves, its L2 creds held (no derive), sharing `registry`.
fn account(registry: &OrderVenueIdTracker) -> PolymarketLiveConfig {
    PolymarketLiveConfig {
        creds: PolymarketConfig {
            private_key: KEY.to_string().into(),
            api_key: "key-1".to_string().into(),
            // non-empty ⇒ `ensure_l2` returns at once: no derive request
            secret: "cG9seW1hcmtldC1sMi1zZWNyZXQta2V5LTEyMzQ1Njc4".to_string().into(),
            passphrase: "pass-1".to_string().into(),
            ..Default::default()
        },
        maker: String::new(),
        signature_type: SignatureType::Eoa,
        neg_risk: NegRiskSource::lookup_with(HashMap::new(), Box::new(|_| Some(false))),
        registry: registry.clone(),
        tracker: None,
        user_channel: None,
        builder_code: [0u8; 32],
        presubmit_register: false,
        rate_gate: false,
        tick_regime: None,
    }
}

/// A limit order to BUY (`side` 1) or SELL (-1) 10 shares of [`TOKEN`] at 0.50.
fn order(order_client_id: &str, side: i32) -> OrderRequest {
    OrderRequest {
        order_client_id: key(order_client_id),
        venue: vike_model::Venue::Polymarket,
        symbol: TOKEN.into(),
        side,
        qty: 10.0,
        order_type: OrderType::Limit,
        price: Some(0.5),
        ..Default::default()
    }
}

/// A key this process's table never gave (it renders empty) is refused at every door, before the queue: nothing
/// reaches the venue or the lane. The caller (the gatewayhub's dispatch) publishes the refusal, a submit's terminal
/// `OrderRejected` and a cancel's NOT SENT advisory, as for every bridge.
#[test]
fn a_key_this_table_did_not_give_reaches_neither_the_venue_nor_the_lane() {
    declare_direct_egress();
    let (clob, registry) = (venue(), OrderVenueIdTracker::new());
    let table = Arc::new(OrderSessions::new());
    let stranger = OrderIdKey::from_numbers(FOREIGN_SESSION, 1_000_000, OrderIdSuffix::NONE)
        .expect("a foreign key carries no suffix");
    let (events, mut rx) = vike_execution::event_channel(16);
    let mut client = spawn_live(account(&registry), events, &clob.base, NO_HOST, NO_HOST);
    let (refused, unspecified) = (Err(ORDER_KEY_NOT_IN_TABLE), OrderCancelIntent::Unspecified);
    let order = OrderRequest { order_client_id: stranger, ..order("g-1", 1) };
    assert_eq!(client.submit(&order, &table), refused);
    assert_eq!(client.cancel(stranger, &table, unspecified), refused);
    assert_eq!(client.cancel_batch(&[stranger], &table, unspecified), refused);
    assert_eq!(client.modify(&order, &table, None, None), refused);
    assert_eq!(client.confirm(stranger, &table), refused);
    client.detach();
    assert!(clob.seen().is_empty(), "nothing was sent: {:?}", clob.seen().len());
    assert!(drain_ready(|| rx.try_recv().ok()).is_empty(), "nothing was said");
}
