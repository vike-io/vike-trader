//! okx BY KEY (plan D's N5″-5): the router's doors send each order's bytes on its own instrument, exactly as that
//! instrument's own client sends them (the bytes themselves are `crates/bridges/okx/tests/offline/order_id_wire.rs`'s
//! goldens); a key this process's table did not give sends NOTHING, through the exec thread's whole stack (a submit's
//! terminal `OrderRejected`, a modify's and a cancel's not-sent advisory, each naming that key); and a decoder's events
//! name THE parse of the id they read.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use vike_bridge_core::confirm::{ConfirmByOrderClientId, VenueRestDispatch};
use vike_bridge_core::exec_actor::submit_fence::{SubmitFence, VenueRestOrderSubmitFence};
use vike_bridge_core::exec_actor::{ExecutionClientActorCommand, OrderKeyed, run_loop};
use vike_bridge_core::execution_drive::drain_ready;
use vike_bridge_core::per_symbol::{ClientFactory, OrderClientIdSymbols, VenueRestPerSymbol};
use vike_bridge_core::rest::VenueRest;
use vike_bridge_core::signer::{PreparedRequest, SignerJson};
use vike_bridge_core::transport::VenueApiError;
use vike_bridge_core::transport::json::RestTransportJson;
use vike_execution::{ORDER_KEY_NOT_IN_TABLE, RestoredOrder, event_channel, render_order_key};
use vike_model::events::Event;
use vike_model::orders::client_id::{FOREIGN_SESSION, OrderIdKey, OrderIdSuffix, with_order_table};
use vike_model::{OrderCancelIntent, OrderRequest, OrderType, SymbolProperties};
use vike_okx::execution::event_mapper::{map_okx_algo_frame, map_okx_perp_by_instrument};
use vike_okx::execution::rest::VenueRestOkx;
use vike_okx::execution::rest::per_symbol::refused_no_client;
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::{key, table};

use crate::r6_okx_parity::{fixture, okx_perp};

const V1: &str = "deadbeef17";
const V2: &str = "abWS00A3k3x9q2mCLTP1R12";
const ARM: &str = "westWk3x9q2m7d1p4a42";
const SWAP: &str = "BTC-USDT-SWAP";
const ETH: &str = "ETH-USDT-SWAP";
const AT: i64 = 1_700_000_000_000;

type Reply = Result<Value, VenueApiError>;

/// A scripted venue: each call takes the next reply and is kept as the line the live transport would send (the door,
/// the method, the path with its signed query, the signed body). Clones share one script; an unscripted call panics.
#[derive(Clone)]
struct Wire(Arc<Mutex<(VecDeque<Reply>, Vec<String>)>>);

impl Wire {
    fn answering(replies: Vec<Reply>) -> Self {
        Wire(Arc::new(Mutex::new((replies.into(), Vec::new()))))
    }

    fn sent(&self) -> Vec<String> {
        self.0.lock().unwrap().1.clone()
    }

    fn send(&self, door: &str, method: &str, path: &str, prepared: PreparedRequest) -> Reply {
        let body = prepared.body.map(|b| String::from_utf8(b).expect("UTF-8")).unwrap_or_default();
        let mut venue = self.0.lock().unwrap();
        venue.1.push(format!("{door} {method} {path}?{} {body}", prepared.query));
        venue.0.pop_front().unwrap_or_else(|| panic!("no reply scripted for {method} {path}"))
    }
}

impl RestTransportJson for Wire {
    fn signed(
        &self,
        _base: &str,
        path: &str,
        method: &str,
        params: &[(&str, Value)],
        signer: &dyn SignerJson,
    ) -> Reply {
        self.send("signed", method, path, signer.prepare(params, method, path))
    }
    fn signed_requery(
        &self,
        _base: &str,
        path: &str,
        method: &str,
        params: &[(&str, Value)],
        signer: &dyn SignerJson,
    ) -> Reply {
        self.send("requery", method, path, signer.prepare(params, method, path))
    }
    fn signed_json(
        &self,
        _base: &str,
        path: &str,
        method: &str,
        body: &str,
        signer: &dyn SignerJson,
    ) -> Reply {
        self.send("json", method, path, signer.prepare_body(body, method, path))
    }
    vike_bridge_core::no_public_call!();
}

fn ok(row: Value) -> Reply {
    Ok(json!({"code": "0", "msg": "", "data": [row]}))
}

/// `rest`'s cancel of the order keyed `id`, said with its id.
fn cancel(rest: &impl VenueRest, sessions: &OrderSessions, id: &str) -> String {
    format!("{id}: {:?}", rest.cancel_order(key(id), sessions))
}

fn order(id: &str, order_type: OrderType, side: i32, qty: f64) -> OrderRequest {
    OrderRequest {
        order_client_id: key(id),
        venue: vike_model::Venue::Okx,
        symbol: SWAP.into(),
        side,
        qty,
        order_type,
        timestamp: AT,
        ..Default::default()
    }
}

fn client_on(
    instrument: &str,
    properties: SymbolProperties,
    ct_val: f64,
    wire: Wire,
) -> VenueRestOkx<Wire> {
    VenueRestOkx {
        signer: vike_okx::test_support::signer(),
        transport: wire,
        base_url: "https://stub".into(),
        symbol: instrument.to_string(),
        properties,
        ct_val,
        leverage: 2.0,
        broker_code: None,
        sessions: vike_order_sessions::test_support::table(),
    }
}

/// Each event as JSON without its `timestamp` (a reply that states no time is stamped when it is read), its order's
/// key written as its text in the process's test table.
fn untimed(events: &[Event]) -> Vec<String> {
    let line = |e: &Event| {
        let mut v = serde_json::to_value(e).unwrap();
        v.as_object_mut().unwrap().remove("timestamp");
        v.to_string()
    };
    with_order_table(&table(), || events.iter().map(line).collect())
}

/// Through the router's doors: a foreign order is signed, cancelled and confirmed on the instrument its key was
/// taught (by its submit, or as a restored order), with the bytes that instrument's own client sends; an order nobody
/// taught goes to the mounted one.
#[test]
fn a_keyed_order_through_the_router_goes_to_its_own_instrument() {
    let replies = || {
        vec![
            ok(json!({"clOrdId": V1, "ordId": "7301", "sCode": "0", "sMsg": ""})),
            ok(json!({"clOrdId": V1, "ordId": "7301", "sCode": "0", "sMsg": ""})),
            ok(json!({"clOrdId": ARM, "ordId": "7302", "sCode": "0", "sMsg": ""})),
            ok(json!({"clOrdId": V2, "ordId": "7303", "sCode": "0", "sMsg": ""})),
            ok(
                json!({"ordId": "7301", "clOrdId": V1, "instId": ETH, "state": "live", "uTime": "1700000000601"}),
            ),
        ]
    };
    let btc = SymbolProperties { tick_size: 0.1, step_size: 0.01, ..Default::default() };
    let eth = SymbolProperties { tick_size: 0.01, step_size: 0.01, ..Default::default() };
    let foreign = OrderRequest {
        symbol: ETH.into(),
        price: Some(2500.126),
        ..order(V1, OrderType::Limit, 1, 1.239)
    };
    let sessions = table();
    // Each instrument's own client.
    let own_wire = Wire::answering(replies());
    let on_eth = client_on(ETH, eth, 0.1, own_wire.clone());
    let on_swap = client_on(SWAP, btc, 0.01, own_wire.clone());
    let mut own = untimed(&on_eth.submit_order(&foreign, &sessions));
    own.extend([
        cancel(&on_eth, &sessions, V1),
        cancel(&on_eth, &sessions, ARM),
        cancel(&on_swap, &sessions, V2),
    ]);
    own.extend(untimed(&on_eth.confirm_when(key(V1), &sessions, AT + 600, true)));
    // The router.
    let key_wire = Wire::answering(replies());
    let ids = Arc::new(OrderClientIdSymbols::default());
    let factory_wire = key_wire.clone();
    let make: ClientFactory<VenueRestOkx<Wire>> = Box::new(move |instrument: &str| {
        Ok(client_on(&instrument.to_uppercase(), eth, 0.1, factory_wire.clone()))
    });
    let mounted = client_on(SWAP, btc, 0.01, key_wire.clone());
    let router = VenueRestPerSymbol::new(SWAP, mounted, make, Arc::clone(&ids), refused_no_client);
    ids.adopt(&[RestoredOrder::new(key(ARM), ETH)]);
    let mut routed = untimed(&router.submit_order(&foreign, &sessions));
    routed.extend([V1, ARM, V2].iter().map(|id| cancel(&router, &sessions, id)));
    // the active confirm's path: `confirm_closure` asks the router's `confirm_when`
    routed.extend(untimed(&router.confirm_when(key(V1), &sessions, AT + 600, true)));

    assert!(!own_wire.sent().is_empty(), "the scenario sends something");
    assert_eq!(key_wire.sent(), own_wire.sent(), "the router sends each instrument's own bytes");
    assert_eq!(routed, own, "and answers alike");
}

/// The exec thread's whole stack (`crates/bridges/okx/src/execution/mod.rs`'s `run`: the fence, the dispatch ledger,
/// the router, the okx client) under the shared loop: a key this process's table did not give is answered with nothing
/// sent, every answer naming that key.
#[test]
fn a_key_the_table_did_not_give_sends_nothing() {
    let sessions = Arc::new(OrderSessions::new());
    let stranger = OrderIdKey::from_numbers(FOREIGN_SESSION, 1_000_000, OrderIdSuffix::NONE)
        .expect("a foreign key carries no suffix");
    assert_eq!(render_order_key(&sessions, stranger), Err(ORDER_KEY_NOT_IN_TABLE));
    let wire = Wire::answering(Vec::new());
    let (events, mut lane) = event_channel(16);
    let fence = SubmitFence::new(events.clone());
    let no_client: ClientFactory<VenueRestOkx<Wire>> = Box::new(|instrument: &str| {
        Err(vike_bridge_core::refusals::VenueFailure::from(VenueApiError {
            code: 0,
            msg: format!("no client for {instrument} here"),
            http_status: None,
        }))
    });
    let router = VenueRestPerSymbol::new(
        SWAP,
        okx_perp(&fixture(), wire.clone()),
        no_client,
        Arc::default(),
        refused_no_client,
    );
    let dispatch = VenueRestDispatch { rest: router, ledger: Arc::default() };
    let keyed_by = || OrderKeyed { key: stranger, sessions: Arc::clone(&sessions) };
    let limit = OrderRequest {
        order_client_id: stranger,
        price: Some(60000.0),
        ..order(V1, OrderType::Limit, 1, 0.01)
    };
    let (tx, rx) = mpsc::channel();
    tx.send(ExecutionClientActorCommand::Submit(
        Box::new(limit.clone()),
        Instant::now(),
        Arc::clone(&sessions),
    ))
    .unwrap();
    tx.send(ExecutionClientActorCommand::Modify {
        order: Box::new(limit),
        new_qty: Some(0.02),
        new_price: None,
        new_trigger_price: None,
        queued_at: Instant::now(),
        sessions: Arc::clone(&sessions),
    })
    .unwrap();
    tx.send(ExecutionClientActorCommand::Cancel {
        intent: OrderCancelIntent::Unspecified,
        key: keyed_by(),
    })
    .unwrap();
    tx.send(ExecutionClientActorCommand::Shutdown).unwrap();
    let rest = VenueRestOrderSubmitFence::new(&dispatch, &fence);
    run_loop(&rest, &events, &rx, Vec::new, Duration::from_secs(60));

    assert_eq!(wire.sent(), Vec::<String>::new(), "nothing reached the venue");
    let said: Vec<(String, Option<OrderIdKey>)> = drain_ready(|| lane.try_recv().ok())
        .into_iter()
        .map(|event| {
            (untimed(std::slice::from_ref(&event)).remove(0), event.order_client_id().copied())
        })
        .collect();
    // a key no table gave is written as no text; each answer carries the key's refusal (`execution.order.key_not_in_table`)
    // ALONE, the shared doors writing no words beside it: ORDER_KEY_NOT_IN_TABLE is what it renders
    let why = vike_execution::execution_engine::RefusalExecutionOrder::OrderKeyNotInTable;
    assert_eq!(why.to_string(), ORDER_KEY_NOT_IN_TABLE);
    let refused = |kind: &str| {
        format!(r#"{{"error":{{"id":17039539164207505977}},"order_client_id":"","type":"{kind}"}}"#)
    };
    assert_eq!(
        said,
        [
            (r#"{"order_client_id":"","type":"OrderSubmitted"}"#.to_string(), Some(stranger)),
            (refused("OrderRejected"), Some(stranger)),
            (refused("OrderModifyRejected"), Some(stranger)),
            (refused("OrderCancelRejected"), Some(stranger)),
        ]
    );
}

fn ct_val(instrument: &str) -> Option<f64> {
    (instrument == SWAP).then_some(0.01)
}

/// The pumps' and replays' rows name THE parse of the id the decoder read: ours, a fired stop's child under its
/// stop's id, and a hand order's empty id, which is no order of ours and renders nothing a door would send.
#[test]
fn a_decoded_event_goes_with_the_parse_of_the_id_it_read() {
    let orders = json!({"arg": {"channel": "orders", "instType": "ANY"}, "data": [
        {"instType": "SWAP", "instId": SWAP, "ordId": "7001", "clOrdId": V1, "algoClOrdId": "",
            "state": "live", "side": "sell", "px": "60000", "sz": "1.5", "fillSz": "0", "tradeId": "",
            "uTime": "1700000000101", "code": "0", "msg": "", "amendResult": ""},
        {"instType": "SWAP", "instId": SWAP, "ordId": "7005", "clOrdId": "O4038740198576748544",
            "algoClOrdId": "deadbeef20", "state": "filled", "side": "sell", "sz": "1", "accFillSz": "1",
            "fillSz": "1", "fillPx": "59000", "fillFee": "-0.3", "fillFeeCcy": "USDT", "tradeId": "880002",
            "execType": "T", "fillTime": "1700000000106"},
        {"instType": "SWAP", "instId": SWAP, "ordId": "7006", "clOrdId": "", "algoClOrdId": "",
            "state": "live", "uTime": "1700000000107"}
    ]});
    let algo = json!({"arg": {"channel": "orders-algo", "instType": "ANY"}, "data": [
        {"instId": SWAP, "algoId": "A2", "algoClOrdId": ARM, "ordType": "conditional", "state": "canceled",
            "uTime": "1700000000202"}
    ]});
    let sessions = OrderSessions::new();
    let mut said =
        map_okx_perp_by_instrument(&orders, vike_model::Venue::Okx, SWAP, ct_val, &sessions);
    said.extend(map_okx_algo_frame(&algo, &sessions));
    let keys: Vec<OrderIdKey> = said
        .iter()
        .map(|event| *event.order_client_id().expect("every event here names an order"))
        .collect();
    let read: Vec<String> = keys.iter().map(|&k| sessions.render(k).to_string()).collect();
    assert_eq!(read, [V1, "deadbeef20", "deadbeef20", "", ARM]);
    assert_eq!(keys[1], keys[2], "a fill and its wrap: one order, one key");
    assert_eq!(render_order_key(&sessions, keys[3]), Err(ORDER_KEY_NOT_IN_TABLE));
}
