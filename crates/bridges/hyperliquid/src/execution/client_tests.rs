//! **The bytes the venue sees, end to end** (plan D's N5″-4, phase 1: today's behaviour, pinned before the bridge
//! goes by key). The client the start builds ([`spawn_with_market_slippage`]: the shared actor, this crate's own
//! command loop, the signer, the confirm) runs against a loopback that records every POST and answers it as the venue
//! would. Every request that names an order is pinned as its exact body: a submit, a native batch, both modifies with
//! the `orderStatus` requery between them, the confirm, a cancel, a native cancel batch (the door the dispatcher
//! uses, `cancel_batch`), the cancel of a venue cloid and the cancel of an adopted order; a cancel or a
//! modify of an id it holds no order of sends nothing. The nonce and the signature (the send's clock and the key) are
//! written as placeholders; the action itself is signed as msgpack in field order, which `tests/signing_vectors.rs`
//! pins. Every event the answers become is pinned too, a wall-clock stamp written `NOW`.

use std::assert_matches;
use std::time::{Duration, Instant};

use serde_json::json;
use vike_bridge_core::execution_drive::drain_ready;
use vike_execution::{ExecutionClient, Ingest, event_channel};
use vike_model::events::Event;
use vike_model::orders::client_id::with_order_table;
use vike_model::test_support::{key, table};
use vike_model::{OrderCancelIntent, OrderRequest, OrderType, VenueNetwork};

use super::*;
use crate::execution::user_data::map_frame_to_events;
use crate::instrument::symbology::Symbology;
use crate::test_support::{golden_misses, info_server, ok_reply};
use crate::transport::consts::VENUE;

/// The official SDK's published test key (`tests/signing_vectors.rs`): it signs here and holds no account.
const SDK_TEST_KEY: &str = "e908f86dbb4d55ac876378565aafeabc187f6690f046459397b17d9b9a19688e";

/// Order client ids of one session's shape, and the cloid each puts on the wire. `C1`'s pair is the one measured on
/// the testnet (`crate::reconcile`'s tests, `OURS`).
const C1: &str = "ef7670ad0";
const C1_CLOID: &str = "0xc7761cce9090015a452bc9d6efa28e37";
const C2: &str = "ef7670ad1";
const C2_CLOID: &str = "0x1eeee02cb8bd581de49408bba6ad8dde";
const C3: &str = "ef7670ad2";
const C3_CLOID: &str = "0x558daf6ade7de8c4e68091faf14a5475";
/// An order a previous session placed, adopted at a restart.
const C9: &str = "ef7670ad9";
/// A cloid no order of this process hashes to: the venue's printing of someone else's order.
const FOREIGN_CLOID: &str = "0x0123456789abcdef0123456789abcdef";
/// A cloid the account's open-order list does not show.
const UNLISTED_CLOID: &str = "0x00000000000000000000000000000abc";
/// An order client id no submit of this process carried.
const NEVER_PLACED: &str = "ef7670adf";

/// Every request that names an order, in the order the client sent it.
const REQUESTS: &[&str] = &[
    r#"{"action":{"grouping":"na","orders":[{"a":0,"b":true,"c":"0xc7761cce9090015a452bc9d6efa28e37","p":"50000","r":false,"s":"0.01","t":{"limit":{"tif":"Gtc"}}}],"type":"order"},"nonce":N,"signature":S}"#,
    r#"{"action":{"grouping":"na","orders":[{"a":0,"b":false,"c":"0x1eeee02cb8bd581de49408bba6ad8dde","p":"51000","r":false,"s":"0.02","t":{"limit":{"tif":"Gtc"}}},{"a":1,"b":true,"c":"0x558daf6ade7de8c4e68091faf14a5475","p":"3000","r":false,"s":"0.1","t":{"limit":{"tif":"Gtc"}}}],"type":"order"},"nonce":N,"signature":S}"#,
    r#"{"action":{"oid":11,"order":{"a":0,"b":true,"c":"0xc7761cce9090015a452bc9d6efa28e37","p":"49000","r":false,"s":"0.01","t":{"limit":{"tif":"Gtc"}}},"type":"modify"},"nonce":N,"signature":S}"#,
    r#"{"oid":"0xc7761cce9090015a452bc9d6efa28e37","type":"orderStatus","user":"0xmaster"}"#,
    r#"{"action":{"oid":21,"order":{"a":0,"b":true,"c":"0xc7761cce9090015a452bc9d6efa28e37","p":"48000","r":false,"s":"0.01","t":{"limit":{"tif":"Gtc"}}},"type":"modify"},"nonce":N,"signature":S}"#,
    r#"{"oid":"0xc7761cce9090015a452bc9d6efa28e37","type":"orderStatus","user":"0xmaster"}"#,
    r#"{"action":{"cancels":[{"asset":0,"cloid":"0xc7761cce9090015a452bc9d6efa28e37"}],"type":"cancelByCloid"},"nonce":N,"signature":S}"#,
    r#"{"action":{"cancels":[{"asset":0,"cloid":"0x1eeee02cb8bd581de49408bba6ad8dde"},{"asset":1,"cloid":"0x558daf6ade7de8c4e68091faf14a5475"}],"type":"cancelByCloid"},"nonce":N,"signature":S}"#,
    r#"{"action":{"cancels":[{"asset":1,"cloid":"0x0123456789abcdef0123456789abcdef"}],"type":"cancelByCloid"},"nonce":N,"signature":S}"#,
    r#"{"action":{"cancels":[{"asset":0,"cloid":"0xdeeacd76ccef1592438fbe969412cdb0"}],"type":"cancelByCloid"},"nonce":N,"signature":S}"#,
];

/// Every event on the lane, in order.
const EVENTS: &[&str] = &[
    r#"{"type":"OrderSubmitted","order_client_id":"ef7670ad0","timestamp":1700000000001}"#,
    r#"{"type":"OrderAccepted","order_client_id":"ef7670ad0","venue_order_id":"11","timestamp":1700000000001}"#,
    r#"{"type":"OrderSubmitted","order_client_id":"ef7670ad1","timestamp":1700000000002}"#,
    r#"{"type":"OrderSubmitted","order_client_id":"ef7670ad2","timestamp":1700000000003}"#,
    r#"{"type":"OrderAccepted","order_client_id":"ef7670ad1","venue_order_id":"12","timestamp":1700000000002}"#,
    r#"{"type":"OrderAccepted","order_client_id":"ef7670ad2","venue_order_id":"13","timestamp":1700000000003}"#,
    r#"{"type":"FillEvent","trade_id":"14","order_client_id":"ef7670ad2","venue":"hyperliquid","symbol":"ETHUSDC.P","side":1,"last_qty":0.1,"last_price":3000.0,"commission":0.3,"commission_asset":"USDC","liquidity_side":"taker","timestamp":1700000000004,"mark_price":null,"position_side":"BOTH"}"#,
    r#"{"type":"OrderFilled","order_client_id":"ef7670ad2","fill":{"trade_id":"14","order_client_id":"ef7670ad2","venue":"hyperliquid","symbol":"ETHUSDC.P","side":1,"last_qty":0.1,"last_price":3000.0,"commission":0.0,"liquidity_side":"","timestamp":1700000000003,"mark_price":null,"position_side":"BOTH"},"timestamp":1700000000003}"#,
    r#"{"type":"OrderModified","order_client_id":"ef7670ad0","venue_order_id":null,"new_qty":null,"new_price":49000.0,"timestamp":NOW}"#,
    r#"{"type":"OrderModified","order_client_id":"ef7670ad0","venue_order_id":"22","new_qty":null,"new_price":48000.0,"timestamp":NOW}"#,
    r#"{"type":"OrderAccepted","order_client_id":"ef7670ad0","venue_order_id":"21","timestamp":NOW}"#,
    r#"{"type":"OrderCanceled","order_client_id":"ef7670ad0","timestamp":0,"cause":"acked"}"#,
    r#"{"type":"OrderCanceled","order_client_id":"ef7670ad1","timestamp":0,"cause":"acked"}"#,
    r#"{"type":"OrderCancelRejected","order_client_id":"ef7670ad2","timestamp":0,"error":{"id":12023209258547266725,"params":[{"text":"Order was never placed, already canceled, or filled. asset=1"}]}}"#,
    r#"{"type":"OrderCanceled","order_client_id":"0x0123456789abcdef0123456789abcdef","timestamp":0,"cause":"acked"}"#,
    r#"{"type":"OrderCanceled","order_client_id":"ef7670ad9","timestamp":0,"cause":"acked"}"#,
    r#"{"type":"OrderCancelRejected","order_client_id":"ef7670adf","timestamp":0,"error":{"id":13704650924300689106}}"#,
    r#"{"type":"OrderCancelRejected","order_client_id":"0x00000000000000000000000000000abc","timestamp":0,"error":{"id":14483483449222242101}}"#,
    r#"{"type":"OrderModifyRejected","order_client_id":"ef7670adf","timestamp":NOW,"error":{"id":2056284473836523018}}"#,
];

/// What the loopback venue answers each request with.
fn venue(request: &str) -> &'static str {
    let order = |oid: u64| {
        format!(
            r#"{{"status":"ok","response":{{"type":"order","data":{{"statuses":[{{"resting":{{"oid":{oid}}}}}]}}}}}}"#
        )
    };
    let answer = if request.contains(r#""type":"order""#) && request.contains(C2_CLOID) {
        // the batch: the first leg rests, the second fills in the answer
        r#"{"status":"ok","response":{"type":"order","data":{"statuses":[{"resting":{"oid":12}},{"filled":{"totalSz":"0.1","avgPx":"3000.0","oid":13}}]}}}"#.to_string()
    } else if request.contains(r#""type":"order""#) {
        order(11)
    } else if request.contains(r#""type":"modify""#) && request.contains(r#""oid":11,"#) {
        // applied, naming no new oid: the next modify asks `orderStatus` first
        r#"{"status":"ok","response":{"type":"default"}}"#.to_string()
    } else if request.contains(r#""type":"modify""#) {
        order(22)
    } else if request.contains(r#""type":"cancelByCloid""#) && request.contains(C2_CLOID) {
        r#"{"status":"ok","response":{"type":"cancel","data":{"statuses":["success",{"error":"Order was never placed, already canceled, or filled. asset=1"}]}}}"#.to_string()
    } else if request.contains(r#""type":"cancelByCloid""#) {
        r#"{"status":"ok","response":{"type":"cancel","data":{"statuses":["success"]}}}"#
            .to_string()
    } else if request.contains(r#""type":"orderStatus""#) {
        json!({"status": "order", "order": {
            "order": {"coin": "BTC", "side": "B", "limitPx": "49000.0", "sz": "0.01", "origSz": "0.01",
                      "oid": 21, "timestamp": 1_700_000_000_004_i64, "cloid": C1_CLOID},
            "status": "open", "statusTimestamp": 1_700_000_000_005_i64}})
        .to_string()
    } else if request.contains(r#""type":"frontendOpenOrders""#) {
        json!([{"coin": "ETH", "limitPx": "3100.0", "oid": 7, "orderType": "Limit", "origSz": "0.1",
                "reduceOnly": false, "side": "A", "sz": "0.1", "timestamp": 1, "tif": "Gtc",
                "cloid": FOREIGN_CLOID}])
        .to_string()
    } else if request.contains(r#""type":"activeAssetData""#) {
        // the margin guard's read (the testnet): the coin is held cross, so nothing is switched
        r#"{"leverage":{"type":"cross","value":5}}"#.to_string()
    } else {
        // the funding poll's `userFunding`
        "[]".to_string()
    };
    ok_reply(&answer)
}

/// An `/exchange` body with its nonce and its signature as `N` and `S`; an `/info` body as it was sent.
fn masked(body: &str) -> String {
    let Some((action, signed)) = body.split_once(r#","nonce":"#) else { return body.to_string() };
    let (nonce, signature) = signed.split_once(r#","signature":{"#).expect("a signed body");
    assert!(nonce.bytes().all(|b| b.is_ascii_digit()), "{body}");
    let (_, rest) = signature.split_once('}').expect("the signature object ends");
    format!(r#"{action},"nonce":N,"signature":S{rest}"#)
}

/// `event` as JSON (its order named in the process's test [`table`]), each stamp at or after `since_ms` (a wall-clock
/// answer time) written `NOW`.
fn stamped(event: &Event, since_ms: i64) -> String {
    let json =
        with_order_table(&table(), || serde_json::to_string(event)).expect("an event serializes");
    let mut out = String::new();
    let mut rest = json.as_str();
    while let Some(at) = rest.find(r#""timestamp":"#) {
        let (head, tail) = rest.split_at(at + r#""timestamp":"#.len());
        let digits = tail.bytes().take_while(u8::is_ascii_digit).count();
        let wall = tail[..digits].parse::<i64>().is_ok_and(|ms| ms >= since_ms);
        out.push_str(head);
        out.push_str(if wall { "NOW" } else { &tail[..digits] });
        rest = &tail[digits..];
    }
    out + rest
}

/// The next `n` venue events off the lane, waiting up to 10 s for them.
fn next(mut try_next: impl FnMut() -> Option<Ingest>, n: usize) -> Vec<Event> {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut out = Vec::new();
    while out.len() < n {
        match try_next() {
            Some(ingest) => out.extend(ingest.venue_event().cloned()),
            None if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
            None => panic!("{} of {n} events came: {out:?}", out.len()),
        }
    }
    out
}

fn limit(
    order_client_id: &str,
    symbol: &str,
    side: i32,
    qty: f64,
    price: f64,
    ts: i64,
) -> OrderRequest {
    OrderRequest {
        order_client_id: key(order_client_id),
        venue: VENUE,
        symbol: symbol.into(),
        side,
        qty,
        order_type: OrderType::Limit,
        price: Some(price),
        timestamp: ts,
        ..Default::default()
    }
}

/// A websocket address nothing listens on: the user-data pump fails its dial and retries, emitting nothing.
fn dead_websocket() -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a free port");
    let port = listener.local_addr().expect("its address").port();
    drop(listener);
    format!("ws://127.0.0.1:{port}")
}

#[test]
fn golden_every_request_that_names_an_order_and_every_event_its_answer_becomes() {
    let since_ms = vike_model::now_ms();
    let (rest, bodies) = info_server(venue);
    let meta = json!({"universe": [
        {"name": "BTC", "szDecimals": 5, "maxLeverage": 40},
        {"name": "ETH", "szDecimals": 4, "maxLeverage": 25}
    ]});
    let universe =
        HyperliquidInstruments::build(&meta, &json!({"tokens": [], "universe": []}), None);
    let symbology = Symbology::from_meta(&meta, &json!({"tokens": [], "universe": []}));
    let registry = OrderClientIdVenueRegistry::new();
    let (events, mut rx) = event_channel(256);
    let mut client = spawn_with_market_slippage(
        Signer::from_private_key(SDK_TEST_KEY, VenueNetwork::Testnet).expect("the SDK test key"),
        "0xmaster".to_string(),
        SharedInstruments::new(Arc::new(universe)),
        events,
        None,
        None,
        DEFAULT_MARKET_SLIPPAGE,
        crate::transport::ratelimit::ip_weight_gate(),
        HyperliquidUrls { rest, user_websocket: dead_websocket() },
        registry.clone(),
        table(),
    );
    let c1 = limit(C1, "BTCUSDC.P", 1, 0.01, 50_000.0, 1_700_000_000_001);
    let mut lane = Vec::new();

    client.submit(&c1, &table()).unwrap();
    lane.extend(next(|| rx.try_recv().ok(), 2));
    client
        .submit_batch(
            &[
                limit(C2, "BTCUSDC.P", -1, 0.02, 51_000.0, 1_700_000_000_002),
                limit(C3, "ETHUSDC.P", 1, 0.1, 3_000.0, 1_700_000_000_003),
            ],
            &table(),
        )
        .unwrap();
    // C3's `filled` answer ends nothing yet: its end waits for its `userFills` row, which this lane's dead pump never
    // reads, so the row is decoded here on the client's registry, as the pump would: the fill, then the end under it.
    lane.extend(next(|| rx.try_recv().ok(), 4));
    let row = json!({"channel": "userFills", "data": {"isSnapshot": false, "fills": [{
        "coin": "ETH", "px": "3000.0", "sz": "0.1", "side": "B", "time": 1_700_000_000_004_i64, "oid": 13,
        "cloid": C3_CLOID, "tid": 14, "fee": "0.3", "feeToken": "USDC", "crossed": true}]}});
    let seen = std::sync::atomic::AtomicBool::new(true);
    lane.extend(map_frame_to_events(&row, &symbology, &registry, &table(), &seen, 0));
    client.modify(&c1, &table(), None, Some(49_000.0)).unwrap();
    lane.extend(next(|| rx.try_recv().ok(), 1));
    client.modify(&c1, &table(), None, Some(48_000.0)).unwrap();
    lane.extend(next(|| rx.try_recv().ok(), 1));
    // No trigger modify is declared: refused here in words, nothing sent.
    assert!(client.modify_trigger(&c1, &table(), None, None, 47_000.0).is_err());
    client.confirm(key(C1), &table()).unwrap();
    lane.extend(next(|| rx.try_recv().ok(), 1));
    client.cancel(key(C1), &table(), OrderCancelIntent::Unspecified).unwrap();
    lane.extend(next(|| rx.try_recv().ok(), 1));
    client.cancel_batch(&[key(C2), key(C3)], &table(), OrderCancelIntent::Routine).unwrap();
    lane.extend(next(|| rx.try_recv().ok(), 2));
    client.cancel(key(FOREIGN_CLOID), &table(), OrderCancelIntent::Unspecified).unwrap();
    lane.extend(next(|| rx.try_recv().ok(), 1));
    client.adopt_restored(
        &[vike_execution::RestoredOrder {
            venue_order_id: Some("77".into()),
            ..vike_execution::RestoredOrder::new(key(C9), "BTCUSDC.P")
        }],
        &table(),
    );
    client.cancel(key(C9), &table(), OrderCancelIntent::Unspecified).unwrap();
    lane.extend(next(|| rx.try_recv().ok(), 1));
    // Ids this process holds no order of: each is refused in words with nothing sent, never silently dropped.
    client.cancel(key(NEVER_PLACED), &table(), OrderCancelIntent::Unspecified).unwrap();
    lane.extend(next(|| rx.try_recv().ok(), 1));
    client.cancel(key(UNLISTED_CLOID), &table(), OrderCancelIntent::Unspecified).unwrap();
    lane.extend(next(|| rx.try_recv().ok(), 1));
    client
        .modify(
            &limit(NEVER_PLACED, "BTCUSDC.P", 1, 0.01, 50_000.0, 1_700_000_000_006),
            &table(),
            None,
            Some(1.0),
        )
        .unwrap();
    lane.extend(next(|| rx.try_recv().ok(), 1));
    assert_eq!(client.wire_id_for(key(C1), &table()).as_deref(), Some(C1_CLOID));
    assert_eq!(client.wire_id_for(key(C3), &table()).as_deref(), Some(C3_CLOID));
    client.detach();
    lane.extend(std::iter::from_fn(|| rx.try_recv().ok()).filter_map(|i| i.venue_event().cloned()));

    let requests: Vec<String> = bodies
        .lock()
        .unwrap()
        .iter()
        .filter(|b| b.contains(r#""action":"#) || b.contains(r#""type":"orderStatus""#))
        .map(|b| masked(b))
        .collect();
    let lane: Vec<String> = lane.iter().map(|e| stamped(e, since_ms)).collect();
    let misses: Vec<String> =
        [golden_misses("REQUESTS", &requests, REQUESTS), golden_misses("EVENTS", &lane, EVENTS)]
            .into_iter()
            .flatten()
            .collect();
    assert!(misses.is_empty(), "{}", misses.join("\n"));
}

/// The client the golden drives, over the loopback `rest`, naming its orders in `sessions`.
fn client_on(
    rest: String,
    events: vike_execution::EventSender,
    sessions: Arc<OrderSessions>,
) -> ExecutionClientActor {
    let meta = json!({"universe": [
        {"name": "BTC", "szDecimals": 5, "maxLeverage": 40},
        {"name": "ETH", "szDecimals": 4, "maxLeverage": 25}
    ]});
    let universe =
        HyperliquidInstruments::build(&meta, &json!({"tokens": [], "universe": []}), None);
    spawn_with_market_slippage(
        Signer::from_private_key(SDK_TEST_KEY, VenueNetwork::Testnet).expect("the SDK test key"),
        "0xmaster".to_string(),
        SharedInstruments::new(Arc::new(universe)),
        events,
        None,
        None,
        DEFAULT_MARKET_SLIPPAGE,
        crate::transport::ratelimit::ip_weight_gate(),
        HyperliquidUrls { rest, user_websocket: dead_websocket() },
        OrderClientIdVenueRegistry::new(),
        sessions,
    )
}

/// **A key this process's table did not give is refused at every door, and the venue is asked nothing** (plan D's
/// N5″-4). Each door answers `ORDER_KEY_NOT_IN_TABLE` before the queue: the dispatcher's cue to publish the
/// submit's terminal `OrderRejected` and the cancel's not-sent advisory (`crates/vike-gatewayhub/src/trade/dispatch.rs`'s
/// `key_refused`). The exec thread's own answer, should one reach it all the same, is
/// `execution_tests`' `a_key_from_another_table_reaching_the_exec_thread_is_answered_and_never_sent`.
#[test]
fn a_key_from_another_table_is_refused_at_the_door_and_nothing_reaches_the_venue() {
    use vike_model::orders::client_id::{FOREIGN_SESSION, OrderIdKey, OrderIdSuffix};
    let (rest, bodies) = info_server(venue);
    let (events, mut rx) = event_channel(64);
    let sessions = table();
    let mut client = client_on(rest, events, Arc::clone(&sessions));
    // a foreign id's number far past any this table numbered: it renders nothing here
    let stranger = OrderIdKey::from_numbers(FOREIGN_SESSION, 1_000_000, OrderIdSuffix::NONE)
        .expect("a foreign key carries no suffix");
    let c1 = limit(C1, "BTCUSDC.P", 1, 0.01, 50_000.0, 1_700_000_000_001);
    let refused = Err(vike_execution::ORDER_KEY_NOT_IN_TABLE);
    let unspecified = OrderCancelIntent::Unspecified;
    let c1 = vike_model::OrderRequest { order_client_id: stranger, ..c1 };
    assert_eq!(client.submit(&c1, &sessions), refused);
    assert_eq!(client.submit_batch(std::slice::from_ref(&c1), &sessions), refused);
    assert_eq!(client.cancel(stranger, &sessions, unspecified), refused);
    assert_eq!(client.cancel_batch(&[stranger], &sessions, unspecified), refused);
    assert_eq!(client.modify(&c1, &sessions, None, Some(1.0)), refused);
    assert_eq!(client.confirm(stranger, &sessions), refused);
    client.detach();
    let asked = bodies.lock().unwrap().iter().filter(|b| b.contains(r#""action":"#)).count();
    assert_eq!(asked, 0, "nothing was signed");
    assert!(
        drain_ready(|| rx.try_recv().ok()).is_empty(),
        "the caller answers; the bridge says nothing"
    );
}

/// **The confirm's read hands its accept on and holds its end** (`holding_ends`): the end waits in the registry for
/// the `userFills` row that covers it, as the answer's and the `orderUpdates` row's do, and goes out right after it.
#[test]
fn the_confirms_accept_goes_out_and_its_end_waits_for_its_rows() {
    let registry = OrderClientIdVenueRegistry::new();
    assert_eq!(registry.register(C1), C1_CLOID);
    let filled = json!({"channel": "orderUpdates", "data": [{
        "order": {"coin": "BTC", "side": "B", "limitPx": "50000.0", "sz": "0.0", "origSz": "0.01", "oid": 77,
                  "cloid": C1_CLOID, "timestamp": 1},
        "status": "filled", "statusTimestamp": 2}]});
    let wrap = crate::execution::event_mapper::map_order_updates(&filled, VENUE, &table());
    let accepted = Event::OrderAccepted(vike_model::events::OrderAccepted {
        order_client_id: key(C1),
        venue_order_id: Some("77".to_string().into()),
        timestamp: 5,
    });
    let found: Vec<Event> = std::iter::once(accepted).chain(wrap).collect();
    let confirm: ConfirmFn = Arc::new(move |_: OrderIdKey, _: &OrderSessions| found.clone());
    let events = holding_ends(confirm, registry.clone())(key(C1), &table());
    assert_matches!(events.as_slice(), [Event::OrderAccepted(_)], "the end is held");
    let meta = json!({"universe": [{"name": "BTC", "szDecimals": 5, "maxLeverage": 40}]});
    let symbology = Symbology::from_meta(&meta, &json!({"tokens": [], "universe": []}));
    let row = json!({"channel": "userFills", "data": {"isSnapshot": false, "fills": [{
        "coin": "BTC", "px": "50000.0", "sz": "0.01", "side": "B", "time": 3, "oid": 77, "cloid": C1_CLOID,
        "tid": 901, "fee": "0.1", "feeToken": "USDC", "crossed": true}]}});
    let seen = std::sync::atomic::AtomicBool::new(true);
    let pumped = map_frame_to_events(&row, &symbology, &registry, &table(), &seen, 0);
    assert_matches!(pumped.as_slice(), [Event::Fill(_), Event::OrderFilled(w)]
        if w.fill.trade_id.text().as_str() == "901");
}
