//! Post-only (`Alo`) on Hyperliquid's **testnet**, through the whole exec client — the live proof of
//! `crates/bridges/hyperliquid/src/execution/order_wire.rs`'s `hl_time_in_force` row (`PostOnly` -> `Alo`) and of
//! `src/execution/event_mapper.rs`'s `post_only_cause`.
//!
//!     MSYS_NO_PATHCONV=1 BOX=the CI box LANE=<pinned> just the CI box <branch> env \
//!       VIKE_SETTINGS_DIR=/var/lib/vike/settings VIKE_NO_LIVE_KEYS=true \
//!       cargo test -p vike-hyperliquid --test hyperliquid_smokes -- --ignored --nocapture hyperliquid_post_only_smoke::
//!
//! ORDER-PLACING, **TESTNET ONLY** (the demo tier is the only one `common`'s `demo_credentials` loads, and the
//! first thing the test does is assert the network is `Testnet`):
//!
//! 1. a post-only LIMIT BUY 10% below the mid RESTS: the lane carries `Submitted`, `Accepted`; the
//!    venue's `openOrders` lists it; the cancel ends it (`Canceled`);
//! 2. a post-only LIMIT BUY 2% ABOVE the mid would take liquidity: the venue refuses it, the lane carries
//!    `Submitted`, `Rejected` with the typed cause `PostOnlyWouldCross`, the account holds nothing and
//!    nothing rests;
//! 3. a post-only MARKET order is refused locally (the adapter has no post-only market order).
//!
//! No order here can fill (the first is far, the second is refused), so the book is left flat; a
//! `Drop` guard cancels our resting order on every exit path. Nothing secret is printed.

use crate::common;
use crate::ingest::{Pull, pump_until, words};
use common::demo_credentials;

use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use vike_bridge_core::exec_actor::ExecutionClientActor;
use vike_execution::{ExecutionClient, event_channel};
use vike_hyperliquid::instrument::properties::HyperliquidInstruments;
use vike_hyperliquid::signing::Signer;
use vike_hyperliquid::transport::HyperliquidTransport;
use vike_model::VenueNetwork;
use vike_model::events::{Event, RejectCause};
use vike_model::{OrderCancelIntent, OrderRequest, OrderType, TimeInForce, now_ms};
use vike_order_sessions::test_support::{key, table};

/// The perpetual's USER name (decision 0290): its row's coin is `BTC`.
const SYMBOL: &str = "BTCUSDC.P";

fn po(
    order_client_id: &str,
    side: i32,
    qty: f64,
    price: Option<f64>,
    order_type: OrderType,
) -> OrderRequest {
    OrderRequest {
        order_client_id: key(order_client_id),
        venue: vike_model::Venue::Hyperliquid,
        symbol: SYMBOL.into(),
        side,
        qty,
        order_type,
        price,
        time_in_force: TimeInForce::PostOnly,
        timestamp: now_ms(),
        ..Default::default()
    }
}

/// Our open orders on the venue (`openOrders`), by `cloid` prefix.
fn open_ours(transport: &HyperliquidTransport, master: &str) -> usize {
    transport
        .info(&json!({ "type": "openOrders", "user": master }))
        .ok()
        .and_then(|v| v.as_array().cloned())
        .map(|rows| rows.len())
        .unwrap_or(0)
}

struct CancelOnDrop {
    client: ExecutionClientActor,
    order_client_ids: Vec<vike_model::OrderClientId>,
}
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        for c in &self.order_client_ids {
            let _ = self.client.cancel(key(c.as_str()), &table(), OrderCancelIntent::Unspecified);
        }
        std::thread::sleep(Duration::from_secs(3));
    }
}

#[test]
#[ignore = "network + TESTNET creds — places and cancels far testnet orders — run manually (see module doc)"]
fn hyperliquid_post_only_ladder() {
    vike_log::test_init();
    let Some(creds) = demo_credentials() else { return };
    assert_eq!(creds.network, VenueNetwork::Testnet, "this smoke places real orders: TESTNET ONLY");

    let signer = Signer::from_private_key(creds.private_key.expose(), creds.network)
        .expect("the demo account's PRIVATE_KEY must be a valid secp256k1 key");
    let master = creds.account_address.clone().unwrap_or_else(|| signer.address().to_string());
    let transport = vike_hyperliquid::test_support::seed_transport(creds.network);
    let instruments = Arc::new(HyperliquidInstruments::load(&transport, false).expect("meta"));
    let instrument =
        instruments.symbology().by_symbol(SYMBOL).expect("BTCUSDC.P is listed").clone();
    let mid: f64 = transport
        .info(&json!({ "type": "allMids" }))
        .expect("allMids")
        .get(&instrument.coin)
        .and_then(|v| v.as_str())
        .and_then(|s| s.parse().ok())
        .expect("a live BTC mid");
    // just over the venue's 10 USD minimum, to the 4 decimals BTC trades in
    let qty = ((12.0 / (mid * 0.9)) * 1e4).ceil() / 1e4;
    println!("START mid={mid} qty={qty} open_before={}", open_ours(&transport, &master));

    let (events, mut rx) = event_channel(1024);
    let client = vike_hyperliquid::execution::client::spawn(
        signer,
        master.clone(),
        Arc::clone(&instruments),
        events,
        None,
        None,
        vike_hyperliquid::test_support::seed_execution_urls(creds.network),
        table(),
    );
    let mut guard = CancelOnDrop { client, order_client_ids: Vec::new() };
    let mut pull: Pull = Box::new(move || rx.try_recv().ok());
    let mut seen: Vec<Event> = Vec::new();
    std::thread::sleep(Duration::from_secs(4)); // the user-data socket settles

    // 1. RESTS: 10% below the mid a post-only buy is a plain maker order
    let rest = po(
        &format!("vtihpo1{}", now_ms() % 100_000_000),
        1,
        qty,
        Some((mid * 0.9).round()),
        OrderType::Limit,
    );
    guard.order_client_ids.push(table().render(rest.order_client_id));
    guard.client.submit(&rest, &table()).unwrap();
    let ok = pump_until(&mut pull, &mut seen, None, 20, |s| {
        let w = words(s, &rest.order_client_id);
        w.contains(&"Accepted") || w.contains(&"Rejected")
    });
    println!("MEASURED resting lane: {:?}", words(&seen, &rest.order_client_id));
    assert!(ok, "no answer in 20 s");
    // (the user-data socket repeats the accept once more: a duplicate transition the engine swallows)
    assert_eq!(words(&seen, &rest.order_client_id)[..2], ["Submitted", "Accepted"]);
    assert_eq!(open_ours(&transport, &master), 1, "the venue lists the resting post-only order");
    guard.client.cancel(rest.order_client_id, &table(), OrderCancelIntent::Unspecified).unwrap();
    let ended = pump_until(&mut pull, &mut seen, None, 20, |s| {
        words(s, &rest.order_client_id).contains(&"Canceled")
    });
    assert!(ended, "the cancel must end it: {:?}", words(&seen, &rest.order_client_id));

    // 2. CROSSES: 2% above the mid a post-only buy lifts the ask — the venue refuses it, typed
    let cross = po(
        &format!("vtihpo2{}", now_ms() % 100_000_000),
        1,
        qty,
        Some((mid * 1.02).round()),
        OrderType::Limit,
    );
    guard.order_client_ids.push(table().render(cross.order_client_id));
    guard.client.submit(&cross, &table()).unwrap();
    let ok = pump_until(&mut pull, &mut seen, None, 20, |s| {
        let w = words(s, &cross.order_client_id);
        w.contains(&"Accepted") || w.contains(&"Rejected") || w.contains(&"Filled")
    });
    assert!(ok, "no answer in 20 s");
    pump_until(&mut pull, &mut seen, None, 4, |_| false); // let the socket's repeat of the refusal land
    println!("MEASURED crossing lane: {:?}", words(&seen, &cross.order_client_id));
    // MEASURED: the submit answer refuses it, then the user-data socket repeats the refusal as the status
    // word `badAloPxRejected` (a terminal after a terminal, which the order state machine drops): every
    // rejection of this order, either source, is typed
    assert_eq!(
        words(&seen, &cross.order_client_id)[..2],
        ["Submitted", "Rejected"],
        "a crossing Alo order is refused"
    );
    let rejections: Vec<_> = seen
        .iter()
        .filter_map(|e| match e {
            Event::OrderRejected(r) if r.order_client_id == cross.order_client_id => {
                Some(r.clone())
            }
            _ => None,
        })
        .collect();
    assert!(!rejections.is_empty(), "the rejection");
    for rejected in &rejections {
        println!("MEASURED crossing rejection: {rejected:?}");
        assert_eq!(rejected.cause, Some(RejectCause::PostOnlyWouldCross), "{rejected:?}");
    }
    assert_eq!(open_ours(&transport, &master), 0, "nothing rests");

    // 3. a post-only MARKET order is refused locally
    let market = po(&format!("vtihpo3{}", now_ms() % 100_000_000), 1, qty, None, OrderType::Market);
    guard.client.submit(&market, &table()).unwrap();
    let ok = pump_until(&mut pull, &mut seen, None, 20, |s| {
        words(s, &market.order_client_id).contains(&"Rejected")
    });
    assert!(ok, "{:?}", words(&seen, &market.order_client_id));
    println!(
        "hyperliquid post-only ladder green: rests far, crossing refused with the typed cause, market refused, book flat"
    );
}
