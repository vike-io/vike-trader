//! **Every order id this bridge sends or reads, pinned as it is today** (plan D's N5″-4, phase 1): the proof that the
//! bridge's move from our order's TEXT to its KEY changes nothing the venue sees and nothing the bridge says.
//!
//! Polymarket never sees our id. The CLOB names an order by the hash of the signed order
//! (`crate::execution::order::derive_order_id`), and every request after the submit carries that CLOB id: a cancel, a
//! batch cancel, the order read of a POST whose answer was lost. So a row here pins the requests that carry a CLOB id
//! (and the signed order around them), and every event the bridge builds when it maps a CLOB id back to our order:
//! the exec loop, the user channel, its history replay and reconcile. Every registry a row reads was filled by the
//! exec loop itself, from the ids the loopback venue answered, never by hand.
//!
//! ⚠ **The rows are the proof and stay byte-identical.** Only the doors (the first section: how a row reaches the
//! bridge) may move with the key.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Value, json};
use vike_execution::ExecutionClient;
use vike_execution::recon::ReconcileClient;
use vike_model::events::{
    CancelCause, FillEvent, LiquiditySide, OrderCancelRejected, OrderFilled, OrderModifyRejected,
    OrderPartiallyFilled, PositionSide, TradeId,
};
use vike_model::{FillReport, OrderCancelIntent, OrderStatus, OrderStatusReport, OrderType};
use vike_order_sessions::test_support::{key, keys, table};

use super::*;
use crate::execution::test_support::{FakeServer, Reply, declare_direct_egress};
use crate::execution::user_data::decode::decode_user_with_tracker;
use crate::reconcile::ReconcileClientPolymarket;

const KEY: &str = "0x1111111111111111111111111111111111111111111111111111111111111111";
const TOKEN: &str = "32338220190071351435772801779725302244575775216413325951443816017994629993401";
const MAKER: &str = "0x00000000000000000000000000000000000000aa";
const RELAYER_ADDRESS: &str = "0x00000000000000000000000000000000000000bb";
const MAX: &str = "115792089237316195423570985008687907853269984665640564039457584007913129639935";
/// The host a client is handed where no request may go (the `.invalid` TLD never resolves).
const NO_HOST: &str = "http://unused.invalid";
/// The CLOB ids [`venue`] answers the orders it is sent with, in turn.
const CLOB: [&str; 3] = ["0xaaa1", "0xaaa2", "0xaaa3"];

// --- the doors ----------------------------------------------------------------------------------------------------

/// An account the loopback CLOB serves: its L2 creds held (no derive), every token standard, the relayer pair set
/// (read only by a deposit wallet), sharing `registry` and `tracker` with the rows that read them.
fn account(
    signature_type: SignatureType,
    registry: &OrderVenueIdTracker,
    tracker: Option<&FillTracker>,
) -> PolymarketLiveConfig {
    PolymarketLiveConfig {
        creds: PolymarketConfig {
            private_key: KEY.to_string().into(),
            api_key: "key-1".to_string().into(),
            // non-empty ⇒ `ensure_l2` returns at once: no derive request
            secret: "cG9seW1hcmtldC1sMi1zZWNyZXQta2V5LTEyMzQ1Njc4".to_string().into(),
            passphrase: "pass-1".to_string().into(),
            relayer_key: "relayer-key-1".to_string().into(),
            relayer_address: RELAYER_ADDRESS.to_string(),
            ..Default::default()
        },
        maker: MAKER.to_string(),
        signature_type,
        neg_risk: NegRiskSource::lookup_with(HashMap::new(), Box::new(|_| Some(false))),
        registry: registry.clone(),
        tracker: tracker.cloned(),
        user_channel: None,
        builder_code: [0u8; 32],
        presubmit_register: false,
        rate_gate: false,
        tick_regime: None,
    }
}

/// What the exec loop said while `drive` worked its client against `clob`, every clock's stamp zeroed
/// ([`unclocked`]).
fn traded(
    clob: &FakeServer,
    config: PolymarketLiveConfig,
    drive: impl FnOnce(&mut ExecutionClientActor),
) -> Vec<Event> {
    declare_direct_egress();
    let (events, mut rx) = vike_execution::event_channel(256);
    let mut client = spawn_live(config, events, &clob.base, NO_HOST, NO_HOST);
    drive(&mut client);
    client.detach();
    let mut said = Vec::new();
    while let Ok(ingest) = rx.try_recv() {
        said.extend(ingest.venue_event().cloned());
    }
    unclocked(said)
}

/// What the user channel says of `frame`.
fn heard(
    frame: &Value,
    registry: &OrderVenueIdTracker,
    tracker: Option<&FillTracker>,
) -> Vec<Event> {
    decode_user_with_tracker(frame, registry, tracker)
}

/// What the history replay after a reconnect says of the `/data/trades` and `/data/orders` rows.
fn replayed(trades: &Value, orders: &Value, registry: &OrderVenueIdTracker) -> Vec<Event> {
    crate::execution::resync::map_polymarket_history(trades, orders, registry)
}

/// What reconcile reports of the order and trade rows `clob` answers.
fn reconciled(
    clob: &FakeServer,
    registry: &OrderVenueIdTracker,
) -> (Vec<OrderStatusReport>, Vec<FillReport>) {
    declare_direct_egress();
    let client = ReconcileClientPolymarket::new(
        account(SignatureType::Eoa, registry, None).creds,
        MAKER.to_string(),
        SignatureType::Eoa,
        registry.clone(),
        clob.base.clone(),
        NO_HOST.to_string(),
    );
    let orders = client.fetch_order_status_reports(0).expect("the order rows");
    (orders, client.fetch_fill_reports(0).expect("the trade rows"))
}

// --- what the rows are made of ------------------------------------------------------------------------------------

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

/// The loopback CLOB of the rows: a funded, approved wallet; each `POST /order` answered with the next [`CLOB`] id;
/// a cancel lists the id it named as `canceled`, and `cancel-all` lists all three.
fn venue() -> FakeServer {
    let posted = AtomicUsize::new(0);
    FakeServer::start(move |req| match (req.method.as_str(), req.path()) {
        ("GET", "/balance-allowance") => {
            Reply::json(200, json!({ "balance": "90000000", "allowance": MAX }))
        }
        ("POST", "/order") => {
            let id = CLOB[posted.fetch_add(1, Ordering::SeqCst) % CLOB.len()];
            Reply::json(200, json!({ "success": true, "orderID": id, "status": "live" }))
        }
        ("DELETE", "/order") => {
            let sent: Value = serde_json::from_str(&req.body).unwrap_or_default();
            Reply::json(200, json!({ "canceled": [sent["orderID"]], "not_canceled": {} }))
        }
        ("DELETE", "/cancel-all") => {
            Reply::json(200, json!({ "canceled": CLOB, "not_canceled": {} }))
        }
        _ => Reply::json(404, json!({ "error": "not found" })),
    })
}

/// A loopback CLOB whose `POST /order` answers a 504 (the order's fate unknown) and whose order read finds the
/// order LIVE from its `found_from`-th read on (`usize::MAX`: never).
fn lost_post(found_from: usize) -> FakeServer {
    let reads = AtomicUsize::new(0);
    FakeServer::start(move |req| match (req.method.as_str(), req.path()) {
        ("GET", "/balance-allowance") => {
            Reply::json(200, json!({ "balance": "90000000", "allowance": MAX }))
        }
        ("POST", "/order") => Reply::json(504, json!({ "error": "gateway timeout" })),
        ("GET", path) => match path.strip_prefix("/data/order/") {
            Some(id) if reads.fetch_add(1, Ordering::SeqCst) + 1 >= found_from => {
                Reply::json(200, json!({ "id": id, "status": "LIVE" }))
            }
            _ => Reply::json(404, json!({ "error": "order not found" })),
        },
        _ => Reply::json(404, json!({ "error": "not found" })),
    })
}

/// The book the later rows read: three orders placed, the venue naming each by its [`CLOB`] id, the third cancelled
/// by its id, then a second cancel of it, a cancel of an order this start never placed and a modify.
fn book(clob: &FakeServer, registry: &OrderVenueIdTracker, tracker: &FillTracker) -> Vec<Event> {
    traded(clob, account(SignatureType::Eoa, registry, Some(tracker)), |client| {
        client.submit(&order("g-1", 1), &table()).unwrap();
        client.submit(&order("g-2", -1), &table()).unwrap();
        client.submit(&order("g-3", 1), &table()).unwrap();
        client.cancel(key("g-3"), &table(), OrderCancelIntent::Unspecified).unwrap();
        client.cancel(key("g-3"), &table(), OrderCancelIntent::Unspecified).unwrap();
        client.cancel(key("g-x"), &table(), OrderCancelIntent::Unspecified).unwrap();
        client.modify(&order("g-1", 1), &table(), Some(5.0), None).unwrap();
    })
}

/// `events` with every stamp a CLOCK made set to 0: the arrival stamp a submit's own events carry, the receipt stamp
/// of a modify's refusal and of a confirm's find. A stamp a venue's frame stated stays.
fn unclocked(events: Vec<Event>) -> Vec<Event> {
    events
        .into_iter()
        .map(|mut event| {
            match &mut event {
                Event::OrderSubmitted(e) => e.timestamp = 0,
                Event::OrderAccepted(e) => e.timestamp = 0,
                Event::OrderRejected(e) => e.timestamp = 0,
                Event::OrderModifyRejected(e) => e.timestamp = 0,
                _ => {}
            }
            event
        })
        .collect()
}

/// What `clob` received, in order, as `{method, target, body, relayer}`: the body parsed (`""` when empty), a signed
/// order's clock and signature masked, the relayer's two headers when they were sent. The wallet reads in front of an
/// order name no order and are left out: their cache may lapse between two orders on a slow lane.
fn wire(clob: &FakeServer) -> Vec<Value> {
    clob.seen()
        .iter()
        .filter(|r| r.path() != "/balance-allowance")
        .map(|r| {
            let mut body: Value =
                serde_json::from_str(&r.body).unwrap_or_else(|_| Value::from(r.body.as_str()));
            if let Some(order) = body.get_mut("order") {
                for (field, mask) in [("timestamp", "<clock>"), ("signature", "<signature>")] {
                    if let Some(value) = order.get_mut(field) {
                        *value = Value::from(mask);
                    }
                }
            }
            let relayer = r
                .header("relayer_api_key")
                .map(|key| json!([key, r.header("relayer_api_key_address")]));
            json!({ "method": r.method, "target": r.target, "body": body, "relayer": relayer })
        })
        .collect()
}

/// The `POST /order` of 10 shares at 0.50 on [`TOKEN`]: `salt` is the exec thread's counter (2 for its first order),
/// `signer` and `signature_type` the wallet's.
fn post(salt: u64, side: &str, signer: &str, signature_type: u64, relayer: &Value) -> Value {
    let (maker_amount, taker_amount) =
        if side == "BUY" { ("5000000", "10000000") } else { ("10000000", "5000000") };
    let zeros = format!("0x{}", "0".repeat(64));
    json!({
        "method": "POST",
        "target": "/order",
        "body": {
            "deferExec": false,
            "order": {
                "salt": salt,
                "maker": MAKER,
                "signer": signer,
                "tokenId": TOKEN,
                "makerAmount": maker_amount,
                "takerAmount": taker_amount,
                "side": side,
                "expiration": "0",
                "signatureType": signature_type,
                "timestamp": "<clock>",
                "metadata": zeros,
                "builder": zeros,
                "signature": "<signature>"
            },
            "owner": "key-1",
            "orderType": "GTC"
        },
        "relayer": relayer
    })
}

/// The `DELETE /order` of the order the CLOB calls `clob_id`.
fn delete(clob_id: &str, relayer: &Value) -> Value {
    json!({ "method": "DELETE", "target": "/order", "body": { "orderID": clob_id }, "relayer": relayer })
}

/// The `GET /data/order/<id>` of the order the CLOB calls `clob_id`.
fn read(clob_id: &str) -> Value {
    json!({ "method": "GET", "target": format!("/data/order/{clob_id}"), "body": "", "relayer": null })
}

/// The signer of an EOA account's orders: the key's own address, lower-cased as the order carries it.
fn eoa() -> String {
    eth_address_from_private_key(KEY).expect("the key's address").to_lowercase()
}

/// The CLOB id the bridge derived for a POST whose answer was lost (the hash of the signed order, whose clock makes
/// it new each run), as the first order read named it.
fn derived_id(clob: &FakeServer) -> String {
    let id = clob
        .seen()
        .iter()
        .find_map(|r| r.path().strip_prefix("/data/order/").map(str::to_string))
        .expect("the lost order was read");
    assert!(id.len() == 66 && id.starts_with("0x"), "{id}");
    id
}

/// Wait, at most 20 s, until `done`.
fn until(what: &str, done: impl Fn() -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !done() {
        assert!(std::time::Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

fn submitted(order_client_id: &str) -> Event {
    Event::OrderSubmitted(OrderSubmitted { order_client_id: key(order_client_id), timestamp: 0 })
}

fn accepted(order_client_id: &str, clob_id: &str, timestamp: i64) -> Event {
    Event::OrderAccepted(OrderAccepted {
        order_client_id: key(order_client_id),
        venue_order_id: Some(clob_id.into()),
        timestamp,
    })
}

fn canceled(order_client_id: &str, cause: CancelCause) -> Event {
    Event::OrderCanceled(OrderCanceled {
        order_client_id: key(order_client_id),
        timestamp: 0,
        error: None,
        cause,
        filled_qty: None,
    })
}

/// A cancel the shared door refused: its `error` alone.
fn cancel_refused(order_client_id: &str, error: Option<vike_errors::ErrorCode>) -> Event {
    assert!(error.is_some(), "a typed refusal");
    Event::OrderCancelRejected(OrderCancelRejected {
        order_client_id: key(order_client_id),
        timestamp: 0,
        error: error.map(vike_errors::NestedError::new),
    })
}

/// A cancel of an order this start cannot name: NOT SENT, the refusal its words render from.
fn no_venue_order_id(order_client_id: &str) -> Event {
    let why =
        crate::refusals::RefusalPolymarketOrder::NoVenueOrderId { order: order_client_id.into() };
    let reason = format!("no venue order id for {order_client_id}");
    assert_eq!(why.to_string(), reason, "the words are unchanged");
    cancel_refused(order_client_id, why.checked_error())
}

/// A fill of [`TOKEN`]: the bare fill, then its wrap.
fn filled(
    order_client_id: &str,
    trade_id: &str,
    side: i32,
    qty: f64,
    price: f64,
    liquidity_side: LiquiditySide,
    timestamp: i64,
) -> Vec<Event> {
    let fill = FillEvent {
        trade_id: TradeId::new(trade_id).expect("a trade id"),
        order_client_id: key(order_client_id),
        venue: vike_model::Venue::Polymarket,
        symbol: TOKEN.to_string().into(),
        side,
        last_qty: qty,
        last_price: price,
        commission: 0.0,
        commission_asset: None,
        liquidity_side,
        timestamp,
        mark_price: None,
        position_side: PositionSide::Both,
    };
    vec![
        Event::Fill(fill.clone()),
        Event::OrderPartiallyFilled(OrderPartiallyFilled {
            order_client_id: key(order_client_id),
            fill,
            timestamp,
        }),
    ]
}

/// The zero-quantity terminal of an order the venue calls done, `"<clob id>:filled"`.
fn done(order_client_id: &str, clob_id: &str) -> Event {
    Event::OrderFilled(OrderFilled {
        order_client_id: key(order_client_id),
        fill: FillEvent {
            trade_id: TradeId::new(format!("{clob_id}:filled")).expect("a trade id"),
            order_client_id: key(order_client_id),
            venue: vike_model::Venue::Polymarket,
            symbol: TOKEN.to_string().into(),
            side: 0,
            last_qty: 0.0,
            last_price: 0.0,
            commission: 0.0,
            commission_asset: None,
            liquidity_side: LiquiditySide::Unknown,
            timestamp: 0,
            mark_price: None,
            position_side: PositionSide::Both,
        },
        timestamp: 0,
    })
}

// --- the exec loop: what a request names, and what the loop says -------------------------------------------------

/// Each order is placed, then cancelled, by the CLOB id the venue named it with; an order this start cannot name is
/// answered NOT SENT, and a modify is refused in words; nothing else reaches the venue.
#[test]
fn the_book_is_placed_and_cancelled_by_the_clob_ids_the_venue_named() {
    let (clob, registry, tracker) = (venue(), OrderVenueIdTracker::new(), FillTracker::new());
    let said = book(&clob, &registry, &tracker);
    assert_eq!(
        said,
        vec![
            submitted("g-1"),
            accepted("g-1", "0xaaa1", 0),
            submitted("g-2"),
            accepted("g-2", "0xaaa2", 0),
            submitted("g-3"),
            accepted("g-3", "0xaaa3", 0),
            canceled("g-3", CancelCause::Acked),
            no_venue_order_id("g-3"),
            no_venue_order_id("g-x"),
            // "polymarket has no order modify; cancel and re-place", its error alone
            Event::OrderModifyRejected(OrderModifyRejected {
                order_client_id: key("g-1"),
                timestamp: 0,
                denial: None,
                error: crate::refusals::RefusalPolymarketOrder::NoModify
                    .checked_error()
                    .map(vike_errors::NestedError::new),
            }),
        ]
    );
    let none = Value::Null;
    assert_eq!(
        wire(&clob),
        vec![
            post(2, "BUY", &eoa(), 0, &none),
            post(3, "SELL", &eoa(), 0, &none),
            post(4, "BUY", &eoa(), 0, &none),
            delete("0xaaa3", &none),
        ]
    );
}

/// A batch names each order by its CLOB id: an id this start never placed is NOT SENT first, a subset is cancelled
/// one by one, and the whole book by `cancel-all` (or by its ids, when the process-wide cancel budget is short).
#[test]
fn a_batch_cancel_names_each_order_by_its_clob_id() {
    let (clob, registry, tracker) = (venue(), OrderVenueIdTracker::new(), FillTracker::new());
    book(&clob, &registry, &tracker);
    let placed = wire(&clob).len();
    let said = traded(&clob, account(SignatureType::Eoa, &registry, Some(&tracker)), |client| {
        client
            .cancel_batch(&keys(&["g-1", "g-x"]), &table(), OrderCancelIntent::Unspecified)
            .unwrap();
        client.cancel_batch(&keys(&["g-2"]), &table(), OrderCancelIntent::Unspecified).unwrap();
    });
    assert_eq!(
        said,
        vec![
            no_venue_order_id("g-x"),
            canceled("g-1", CancelCause::Acked),
            canceled("g-2", CancelCause::Acked),
        ]
    );
    let none = Value::Null;
    let sent = wire(&clob).split_off(placed);
    let subset = delete("0xaaa1", &none);
    let cancel_all =
        json!({ "method": "DELETE", "target": "/cancel-all", "body": "", "relayer": null });
    assert!(
        sent == [subset.clone(), cancel_all] || sent == [subset, delete("0xaaa2", &none)],
        "{sent:#?}"
    );
}

/// A deposit wallet places and cancels through the relayer: the same CLOB id, with the relayer's two headers.
#[test]
fn a_deposit_wallet_places_and_cancels_through_the_relayer_by_the_clob_id() {
    let (clob, registry) = (venue(), OrderVenueIdTracker::new());
    let said = traded(&clob, account(SignatureType::Polymarket1271, &registry, None), |client| {
        client.submit(&order("g-1", 1), &table()).unwrap();
        client.cancel(key("g-1"), &table(), OrderCancelIntent::Unspecified).unwrap();
    });
    assert_eq!(
        said,
        vec![submitted("g-1"), accepted("g-1", "0xaaa1", 0), canceled("g-1", CancelCause::Acked)]
    );
    let relayer = json!(["relayer-key-1", RELAYER_ADDRESS]);
    assert_eq!(wire(&clob), vec![post(2, "BUY", MAKER, 3, &relayer), delete("0xaaa1", &relayer)]);
}

/// A cancel whose reply names the order in neither list is OUTCOME UNKNOWN: the advisory, then the order read back
/// by its CLOB id, which holds it CANCELED.
#[test]
fn a_cancel_of_unknown_outcome_reads_the_order_back_by_its_clob_id() {
    let clob = FakeServer::start(|req| match (req.method.as_str(), req.path()) {
        ("GET", "/balance-allowance") => {
            Reply::json(200, json!({ "balance": "90000000", "allowance": MAX }))
        }
        ("POST", "/order") => {
            Reply::json(200, json!({ "success": true, "orderID": "0xaaa1", "status": "live" }))
        }
        ("DELETE", "/order") => Reply::json(200, json!({ "canceled": [], "not_canceled": {} })),
        ("GET", "/data/order/0xaaa1") => {
            Reply::json(200, json!({ "id": "0xaaa1", "status": "CANCELED" }))
        }
        _ => Reply::json(404, json!({ "error": "not found" })),
    });
    let registry = OrderVenueIdTracker::new();
    let said = traded(&clob, account(SignatureType::Eoa, &registry, None), |client| {
        client.submit(&order("g-1", 1), &table()).unwrap();
        client.cancel(key("g-1"), &table(), OrderCancelIntent::Unspecified).unwrap();
    });
    let unknown = vike_bridge_core::refusals::RefusalBridgeCoreOrder::CancelOutcomeUnknown {
        words: "the venue's cancel reply named this order neither canceled nor not canceled".into(),
    };
    let words = "cancel outcome unknown (the venue may have cancelled it; the order stays live until the \
                 venue's word or a read by its order client id ends it): the venue's cancel reply named this \
                 order neither canceled nor not canceled";
    // the words are unchanged, and the refusal they render from rides as the error, alone
    assert_eq!(unknown.to_string(), words, "the words are unchanged");
    let advisory = cancel_refused("g-1", unknown.checked_error());
    assert_eq!(
        said,
        vec![
            submitted("g-1"),
            accepted("g-1", "0xaaa1", 0),
            advisory,
            canceled("g-1", CancelCause::Venue),
        ]
    );
    let none = Value::Null;
    assert_eq!(
        wire(&clob),
        vec![post(2, "BUY", &eoa(), 0, &none), delete("0xaaa1", &none), read("0xaaa1")]
    );
}

/// A POST whose answer was lost leaves the order in doubt: the exec thread reads it by the CLOB id it derived and
/// finds nothing, then the core's confirm reads it by that id again, finds it, and accepts it.
#[test]
fn an_order_whose_post_was_lost_is_confirmed_by_its_derived_clob_id() {
    let (clob, registry) = (lost_post(2), OrderVenueIdTracker::new());
    let said = traded(&clob, account(SignatureType::Eoa, &registry, None), |client| {
        client.submit(&order("g-1", 1), &table()).unwrap();
        until("the exec thread's own read", || {
            clob.seen().iter().any(|r| r.path().starts_with("/data/order/"))
        });
        client.confirm(key("g-1"), &table()).unwrap();
    });
    let derived = derived_id(&clob);
    assert_eq!(said, vec![submitted("g-1"), accepted("g-1", &derived, 0)]);
    assert_eq!(
        wire(&clob),
        vec![post(2, "BUY", &eoa(), 0, &Value::Null), read(&derived), read(&derived)]
    );
}

/// The venue took a lost POST after all: its first fill, by the derived CLOB id, accepts the order first.
#[test]
fn a_fill_of_an_order_whose_post_was_lost_accepts_it_by_its_derived_clob_id() {
    let (clob, registry) = (lost_post(usize::MAX), OrderVenueIdTracker::new());
    let said = traded(&clob, account(SignatureType::Eoa, &registry, None), |client| {
        client.submit(&order("g-1", 1), &table()).unwrap();
    });
    assert_eq!(said, vec![submitted("g-1")]);
    let derived = derived_id(&clob);
    let frame = json!({
        "event_type": "trade", "type": "TRADE", "id": "t1", "status": "MATCHED", "asset_id": TOKEN,
        "side": "BUY", "size": "4", "price": "0.5", "taker_order_id": derived, "maker_orders": [],
        "timestamp": "1700000001123"
    });
    let [fill, wrap]: [Event; 2] = filled(
        "g-1",
        &format!("t1:{derived}"),
        1,
        4.0,
        0.5,
        LiquiditySide::Taker,
        1_700_000_001_123,
    )
    .try_into()
    .expect("a fill and its wrap");
    assert_eq!(
        heard(&frame, &registry, None),
        vec![fill, accepted("g-1", &derived, 1_700_000_001_123), wrap]
    );
}

/// A fill that reaches the user channel before its order's accept is held, and said right after the accept.
#[test]
fn a_fill_that_beats_its_orders_accept_is_said_right_after_it() {
    let (clob, registry) = (venue(), OrderVenueIdTracker::new());
    let early = json!({
        "event_type": "trade", "type": "TRADE", "id": "t0", "status": "MATCHED", "asset_id": TOKEN,
        "side": "BUY", "size": "1", "price": "0.5", "taker_order_id": "0xaaa1", "maker_orders": [],
        "timestamp": "1700000000500"
    });
    assert_eq!(heard(&early, &registry, None), Vec::<Event>::new(), "not ours YET: held");
    let said = traded(&clob, account(SignatureType::Eoa, &registry, None), |client| {
        client.submit(&order("g-1", 1), &table()).unwrap();
    });
    let mut expected = vec![submitted("g-1"), accepted("g-1", "0xaaa1", 0)];
    expected.extend(filled(
        "g-1",
        "t0:0xaaa1",
        1,
        1.0,
        0.5,
        LiquiditySide::Taker,
        1_700_000_000_500,
    ));
    assert_eq!(said, expected);
}

// --- what the venue's answers name: the user channel, its replay, reconcile ---------------------------------------

/// Each user-channel frame maps its CLOB ids to the book's orders: a taker and a maker fill (OUR side, not the
/// trade's), a status repeat, a fill of the order cancelled moments ago, the dust the venue's terminal leaves, a
/// cancellation; a stranger's frame and a placement say nothing.
#[test]
fn the_user_channel_maps_each_clob_id_to_its_order() {
    let (clob, registry, tracker) = (venue(), OrderVenueIdTracker::new(), FillTracker::new());
    book(&clob, &registry, &tracker);
    let trade = |id: &str, status: &str, taker: &str, size: &str, makers: Value, ts: &str| {
        json!({
            "event_type": "trade", "type": "TRADE", "id": id, "status": status, "asset_id": TOKEN,
            "side": "BUY", "size": size, "price": "0.5", "taker_order_id": taker, "maker_orders": makers,
            "timestamp": ts
        })
    };
    let maker = json!([{ "order_id": "0xaaa2", "matched_amount": "3", "price": "0.52" }]);
    // 4 + 5.96875 leaves 0.03125 of the 10 unfilled: dust (under 0.05), every figure exact in binary.
    let mut dust = filled("g-1", "0xaaa1:dust", 1, 0.03125, 0.5, LiquiditySide::Unknown, 0);
    dust.push(done("g-1", "0xaaa1"));
    let rows = [
        (
            trade("t1", "MATCHED", "0xaaa1", "4", json!([]), "1700000001123"),
            filled("g-1", "t1:0xaaa1", 1, 4.0, 0.5, LiquiditySide::Taker, 1_700_000_001_123),
        ),
        (
            trade("t1", "MINED", "0xaaa1", "4", json!([]), "1700000001123"),
            filled("g-1", "t1:0xaaa1", 1, 4.0, 0.5, LiquiditySide::Taker, 1_700_000_001_123),
        ),
        (
            trade("t2", "MATCHED", "0xffff", "3", maker, "1700000002123"),
            filled("g-2", "t2:0xaaa2", -1, 3.0, 0.52, LiquiditySide::Maker, 1_700_000_002_123),
        ),
        (
            trade("t3", "MATCHED", "0xaaa3", "2", json!([]), "1700000003123"),
            filled("g-3", "t3:0xaaa3", 1, 2.0, 0.5, LiquiditySide::Taker, 1_700_000_003_123),
        ),
        (
            trade("t4", "MATCHED", "0xaaa1", "5.96875", json!([]), "1700000004123"),
            filled("g-1", "t4:0xaaa1", 1, 5.96875, 0.5, LiquiditySide::Taker, 1_700_000_004_123),
        ),
        (
            json!({
                "event_type": "order", "type": "UPDATE", "id": "0xaaa1", "asset_id": TOKEN,
                "original_size": "10", "size_matched": "10"
            }),
            dust,
        ),
        (
            json!({ "event_type": "order", "type": "CANCELLATION", "id": "0xaaa2" }),
            vec![canceled("g-2", CancelCause::Venue)],
        ),
        (json!({ "event_type": "order", "type": "CANCELLATION", "id": "0xdead" }), vec![]),
        (trade("t9", "MATCHED", "0xdead", "1", json!([]), "1700000009123"), vec![]),
        (json!({ "event_type": "order", "type": "PLACEMENT", "id": "0xaaa1" }), vec![]),
    ];
    for (frame, expected) in rows {
        assert_eq!(heard(&frame, &registry, Some(&tracker)), expected, "{frame}");
    }
}

/// The history replay after a reconnect maps the same CLOB ids the same way, untracked and unstamped (a REST row
/// states its match in seconds, which no event carries).
#[test]
fn the_history_replay_maps_each_clob_id_to_its_order() {
    let (clob, registry, tracker) = (venue(), OrderVenueIdTracker::new(), FillTracker::new());
    book(&clob, &registry, &tracker);
    let trades = json!([
        {
            "id": "t1", "status": "CONFIRMED", "asset_id": TOKEN, "side": "BUY", "size": "4", "price": "0.5",
            "taker_order_id": "0xaaa1", "maker_orders": [], "match_time": "1700000001"
        },
        {
            "id": "t2", "status": "MATCHED", "asset_id": TOKEN, "side": "BUY", "size": "3", "price": "0.52",
            "taker_order_id": "0xffff", "match_time": "1700000002",
            "maker_orders": [{ "order_id": "0xaaa2", "matched_amount": "3", "price": "0.52" }]
        },
        {
            "id": "t9", "status": "CONFIRMED", "asset_id": TOKEN, "side": "BUY", "size": "1", "price": "0.5",
            "taker_order_id": "0xdead", "maker_orders": [], "match_time": "1700000009"
        }
    ]);
    let orders = json!([
        { "id": "0xaaa2", "type": "CANCELLATION" },
        { "id": "0xaaa1", "type": "UPDATE", "asset_id": TOKEN, "original_size": "10", "size_matched": "10" },
        { "id": "0xdead", "type": "CANCELLATION" }
    ]);
    let mut expected = filled("g-1", "t1:0xaaa1", 1, 4.0, 0.5, LiquiditySide::Taker, 0);
    expected.extend(filled("g-2", "t2:0xaaa2", -1, 3.0, 0.52, LiquiditySide::Maker, 0));
    expected.extend([canceled("g-2", CancelCause::Venue), done("g-1", "0xaaa1")]);
    assert_eq!(replayed(&trades, &orders, &registry), expected);
}

/// Reconcile names the order behind each LIVE CLOB id, and none for a stranger's or for one cancelled by this start.
#[test]
fn reconcile_reports_name_the_order_behind_each_live_clob_id() {
    let (clob, registry, tracker) = (venue(), OrderVenueIdTracker::new(), FillTracker::new());
    book(&clob, &registry, &tracker);
    let rows = FakeServer::start(|req| match req.path() {
        "/data/orders" => Reply::json(
            200,
            json!([
                {
                    "id": "0xaaa1", "asset_id": TOKEN, "side": "BUY", "original_size": "10",
                    "size_matched": "4", "price": "0.5", "status": "LIVE", "created_at": "1700000000"
                },
                {
                    "id": "0xaaa3", "asset_id": TOKEN, "side": "BUY", "original_size": "10",
                    "size_matched": "0", "price": "0.5", "status": "LIVE", "created_at": "1700000000"
                },
                {
                    "id": "0xbeef", "asset_id": TOKEN, "side": "SELL", "original_size": "10",
                    "size_matched": "0", "price": "0.5", "status": "LIVE", "created_at": "1700000000"
                }
            ]),
        ),
        "/data/trades" => Reply::json(
            200,
            json!([
                {
                    "id": "t1", "status": "CONFIRMED", "asset_id": TOKEN, "side": "BUY", "size": "4",
                    "price": "0.5", "taker_order_id": "0xaaa1", "maker_orders": [], "match_time": "1700000001"
                },
                {
                    "id": "t2", "status": "MATCHED", "asset_id": TOKEN, "side": "BUY", "size": "3",
                    "price": "0.52", "taker_order_id": "0xffff", "match_time": "1700000002",
                    "maker_orders": [{ "order_id": "0xaaa2", "matched_amount": "3", "price": "0.52" }]
                },
                {
                    "id": "t3", "status": "CONFIRMED", "asset_id": TOKEN, "side": "BUY", "size": "2",
                    "price": "0.5", "taker_order_id": "0xaaa3", "maker_orders": [], "match_time": "1700000003"
                },
                {
                    "id": "t9", "status": "CONFIRMED", "asset_id": TOKEN, "side": "BUY", "size": "1",
                    "price": "0.5", "taker_order_id": "0xdead", "maker_orders": [], "match_time": "1700000009"
                }
            ]),
        ),
        _ => Reply::json(404, json!({ "error": "not found" })),
    });
    let (orders, fills) = reconciled(&rows, &registry);
    let report =
        |clob_id: &str, ours: Option<&str>, side: i32, matched: f64, status| OrderStatusReport {
            venue: vike_model::Venue::Polymarket,
            symbol: TOKEN.into(),
            venue_order_id: clob_id.into(),
            order_client_id: ours.map(key),
            side,
            order_type: OrderType::Limit,
            qty: 10.0,
            filled_qty: matched,
            average_price: 0.0,
            status,
            timestamp: 1_700_000_000_000,
            price: Some(0.5),
            trigger_price: None,
            trail: None,
            trail_percent: None,
        };
    assert_eq!(
        orders,
        vec![
            report("0xaaa1", Some("g-1"), 1, 4.0, OrderStatus::PartiallyFilled),
            report("0xaaa3", None, 1, 0.0, OrderStatus::Accepted),
            report("0xbeef", None, -1, 0.0, OrderStatus::Accepted),
        ]
    );
    let fill =
        |trade_id: &str, clob_id: &str, ours: &str, side: i32, qty: f64, price: f64, ts: i64| {
            FillReport {
                venue: vike_model::Venue::Polymarket,
                symbol: TOKEN.into(),
                trade_id: TradeId::new(trade_id).expect("a trade id"),
                venue_order_id: clob_id.into(),
                order_client_id: Some(key(ours)),
                side,
                last_qty: qty,
                last_price: price,
                commission: 0.0,
                commission_asset: None,
                liquidity_side: if side > 0 { LiquiditySide::Taker } else { LiquiditySide::Maker },
                timestamp: ts,
            }
        };
    assert_eq!(
        fills,
        vec![
            fill("t1:0xaaa1", "0xaaa1", "g-1", 1, 4.0, 0.5, 1_700_000_001_000),
            fill("t2:0xaaa2", "0xaaa2", "g-2", -1, 3.0, 0.52, 1_700_000_002_000),
        ]
    );
    let read_rows =
        |target: &str| json!({ "method": "GET", "target": target, "body": "", "relayer": null });
    assert_eq!(
        wire(&rows),
        vec![read_rows("/data/orders?limit=500"), read_rows("/data/trades?limit=500")]
    );
}
