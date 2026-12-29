//! The exec half through the actor's KEY doors (plan D's N5″-5): a key the host's table gave goes out under its rendering
//! there and its events name it by that key; a key it did not give is refused at the door and, should one reach the exec
//! loop, answered there and never sent (a submit's terminal `OrderRejected`, a cancel's and a modify's not-sent
//! advisory), each naming that key.

use std::net::SocketAddr;
use std::sync::mpsc::channel;
use std::time::Instant;

use vike_bridge_core::execution_drive::{drain_ready, error_of};
use vike_execution::{ExecutionClient, ORDER_KEY_NOT_IN_TABLE};
use vike_model::OrderCancelIntent;
use vike_model::orders::client_id::{FOREIGN_SESSION, OrderIdSuffix};
use vike_order_sessions::test_support::{key, table};

use super::execution_tests::loopback::{Served, spawn_double};
use super::*;

/// A key no table here gave: a foreign id's number far past any one numbered, so it renders empty.
fn stranger() -> OrderIdKey {
    OrderIdKey::from_numbers(FOREIGN_SESSION, 1_000_000, OrderIdSuffix::NONE)
        .expect("a foreign key carries no suffix")
}

/// An order on the user name `EURUSD` (its wire name is `EUR_USD` on the tests' kept list), stamped 111.
fn order(order_client_id: &str, kind: &str, side: i32, qty: f64) -> OrderRequest {
    crate::test_support::kept_list_for_tests();
    OrderRequest {
        order_client_id: key(order_client_id),
        venue: VENUE,
        symbol: "EURUSD".into(),
        side,
        qty,
        order_type: OrderType::from_stored(kind),
        timestamp: 111,
        ..Default::default()
    }
}

fn config(addr: SocketAddr) -> OandaConfig {
    OandaConfig {
        api_token: vike_model::secret::Secret::new("tok".into()),
        account_id: "acct-1".into(),
        rest_base: format!("http://{addr}"),
        stream_base: format!("http://{addr}"),
    }
}

/// The REAL exec loop on the shared actor with this venue's hooks and the production fence, under the process's test
/// table, against a loopback venue answering `script` in order; `calls` drives it through the doors. What the venue
/// was sent, and every event the lane carried.
fn session(
    script: Vec<(u16, &'static str)>,
    calls: impl FnOnce(&mut ExecutionClientActor),
) -> (Served, Vec<Event>) {
    crate::test_support::kept_list_for_tests();
    let (addr, venue) = spawn_double(script);
    let (events, mut lane) = vike_execution::event_channel(256);
    let symbols = submitted_symbols();
    let actor = ExecutionClientActor::spawn("oanda-keyed", events.clone(), {
        let (config, symbols) = (config(addr), symbols.clone());
        move |rx| {
            let fence = Arc::new(SubmitFence::new(events.clone()));
            let grids = super::majors_lent();
            let hedging = AccountHedging::stated(false);
            let last_seen = Arc::new(AtomicU64::new(0));
            run_on(config, events, rx, last_seen, symbols, fence, grids, hedging);
        }
    });
    let mut client = with_symbol_hooks(actor, &symbols);
    calls(&mut client);
    client.detach();
    drop(client);
    let served = venue.join().expect("the loopback venue joins");
    (served, drain_ready(|| lane.try_recv().ok()))
}

/// A market sell that fills in its reply, a limit, its replace, its cancel of unknown outcome read back CANCELLED,
/// and a market buy whose POST is lost and read back FILLED with its filling transaction.
const SCRIPT: [(u16, &str); 9] = [
    (200, r#"{"lastTransactionID":"6400"}"#),
    (
        201,
        r#"{"orderCreateTransaction":{"id":"6401","type":"MARKET_ORDER"},
            "orderFillTransaction":{"id":"6402","type":"ORDER_FILL","orderID":"6401","time":"1478012400.000000000",
                "instrument":"EUR_USD","units":"-1000","price":"1.09000","commission":"0.0400","clientOrderID":"5e55a0d11"},
            "lastTransactionID":"6402"}"#,
    ),
    (
        201,
        r#"{"orderCreateTransaction":{"id":"6403","type":"LIMIT_ORDER"},"lastTransactionID":"6403"}"#,
    ),
    (
        201,
        r#"{"orderCancelTransaction":{"id":"6430","type":"ORDER_CANCEL","orderID":"6403","clientOrderID":"5e55a0d12",
                "reason":"CLIENT_REQUEST_REPLACED","replacedByOrderID":"6431"},
            "orderCreateTransaction":{"id":"6431","type":"LIMIT_ORDER","time":"1478012400.500000000",
                "instrument":"EUR_USD","units":"500","price":"1.09500","replacesOrderID":"6403",
                "clientExtensions":{"id":"5e55a0d12"}},
            "lastTransactionID":"6431"}"#,
    ),
    (500, r#"{"errorMessage":"boom"}"#),
    (200, r#"{"order":{"id":"6431","state":"CANCELLED"}}"#),
    (504, "<html>"),
    (200, r#"{"order":{"id":"6411","state":"FILLED","fillingTransactionID":"6412"}}"#),
    (
        200,
        r#"{"transaction":{"id":"6412","type":"ORDER_FILL","orderID":"6411","time":"1478012400.000000000",
            "instrument":"EUR_USD","units":"100","price":"1.09100","commission":"0.0040","clientOrderID":"5e55a0d17"}}"#,
    ),
];

/// The orders [`SCRIPT`] answers, in the order they are sent.
fn orders() -> (OrderRequest, OrderRequest, OrderRequest) {
    let mut limit = order("5e55a0d12", "limit", 1, 500.0);
    limit.price = Some(1.09);
    (order("5e55a0d11", "market", -1, 1000.0), limit, order("5e55a0d17", "market", 1, 100.0))
}

/// A key the host's table gave goes out under its rendering there, the client id the venue reads every request by
/// (`clientExtensions.id` in a body, `@{order_client_id}` in a path), and every event names the order by its key: the
/// order POST and its inline fill, the replace PUT, the cancel PUT and its read-back, a lost POST's read-back and its
/// filling transaction (the bytes and events `order_id_pins_tests` pins).
#[test]
fn a_keyed_order_goes_out_under_its_keys_rendering_and_its_events_name_the_key() {
    let (market, limit, lost) = orders();
    let sessions = table();
    let (sent, said) = session(SCRIPT.to_vec(), |client| {
        let ok = "a key the table gave";
        client.submit(&market, &sessions).expect(ok);
        client.submit(&limit, &sessions).expect(ok);
        client.modify(&limit, &sessions, None, Some(1.095)).expect(ok);
        client.cancel(limit.order_client_id, &sessions, OrderCancelIntent::Unspecified).expect(ok);
        client.submit(&lost, &sessions).expect(ok);
    });

    let lines: Vec<_> = sent.iter().map(|(line, _)| line.as_str()).collect();
    assert_eq!(
        lines,
        [
            "GET /v3/accounts/acct-1/summary HTTP/1.1",
            "POST /v3/accounts/acct-1/orders HTTP/1.1",
            "POST /v3/accounts/acct-1/orders HTTP/1.1",
            "PUT /v3/accounts/acct-1/orders/@5e55a0d12 HTTP/1.1",
            "PUT /v3/accounts/acct-1/orders/@5e55a0d12/cancel HTTP/1.1",
            "GET /v3/accounts/acct-1/orders/@5e55a0d12 HTTP/1.1",
            "POST /v3/accounts/acct-1/orders HTTP/1.1",
            "GET /v3/accounts/acct-1/orders/@5e55a0d17 HTTP/1.1",
            "GET /v3/accounts/acct-1/transactions/6412 HTTP/1.1",
        ],
        "every scripted answer was asked for, each order under its key's rendering"
    );
    let named: Vec<_> = sent
        .iter()
        .filter(|(_, body)| !body.is_empty())
        .map(|(_, body)| {
            let body: serde_json::Value = serde_json::from_str(body).expect("a JSON body");
            body["order"]["clientExtensions"]["id"].as_str().unwrap_or_default().to_string()
        })
        .collect();
    assert_eq!(named, ["5e55a0d11", "5e55a0d12", "5e55a0d12", "5e55a0d17"], "{sent:?}");
    let keys = [market.order_client_id, limit.order_client_id, lost.order_client_id];
    assert!(said.iter().all(|e| e.order_client_id().is_none_or(|k| keys.contains(k))), "{said:?}");
    assert!(
        said.iter().any(|e| matches!(e, Event::Fill(f) if f.symbol == "EURUSD")),
        "the inline and the read-back fills are there: {said:?}"
    );
}

/// A key the host's table did not give is refused at every door before anything is queued: nothing reaches the
/// venue, nothing reaches the lane (the gateway answers the refusal).
#[test]
fn a_foreign_key_is_refused_at_the_doors_and_nothing_is_sent() {
    let sessions = table();
    let (mut market, mut limit, _) = orders();
    (market.order_client_id, limit.order_client_id) = (stranger(), stranger());
    let (sent, said) = session(Vec::new(), |client| {
        assert_eq!(client.submit(&market, &sessions), Err(ORDER_KEY_NOT_IN_TABLE));
        assert_eq!(
            client.cancel(stranger(), &sessions, OrderCancelIntent::Unspecified),
            Err(ORDER_KEY_NOT_IN_TABLE)
        );
        assert_eq!(
            client.modify(&limit, &sessions, None, Some(1.095)),
            Err(ORDER_KEY_NOT_IN_TABLE)
        );
    });
    assert!(sent.is_empty(), "nothing reached the venue: {sent:?}");
    assert!(said.is_empty(), "nothing reached the lane: {said:?}");
}

/// A foreign key that reaches the exec loop all the same is never sent: the submit's terminal `OrderRejected` (behind
/// its `OrderSubmitted`), the cancel's and the modify's non-terminal not-sent advisory, each naming that key.
#[test]
fn a_foreign_key_in_the_loop_is_answered_and_never_sent() {
    crate::test_support::kept_list_for_tests();
    let (addr, venue) = spawn_double(Vec::new());
    let (events, mut lane) = vike_execution::event_channel(64);
    let (commands, rx) = channel();
    let (mut market, mut limit, _) = orders();
    (market.order_client_id, limit.order_client_id) = (stranger(), stranger());
    for command in [
        ExecutionClientActorCommand::Submit(Box::new(market), Instant::now(), table()),
        ExecutionClientActorCommand::Cancel {
            intent: OrderCancelIntent::Unspecified,
            key: OrderKeyed { key: stranger(), sessions: table() },
        },
        ExecutionClientActorCommand::Modify {
            order: Box::new(limit),
            new_qty: None,
            new_price: Some(1.095),
            new_trigger_price: None,
            queued_at: Instant::now(),
            sessions: table(),
        },
        ExecutionClientActorCommand::Shutdown,
    ] {
        commands.send(command).expect("the channel is open");
    }
    let fence = Arc::new(SubmitFence::new(events.clone()));
    let grids = super::majors_lent();
    let symbols = submitted_symbols();
    run_on(
        config(addr),
        events,
        &rx,
        Arc::default(),
        symbols,
        fence,
        grids,
        AccountHedging::stated(false),
    );
    let sent = venue.join().expect("the loopback venue joins");
    assert!(sent.is_empty(), "nothing reached the venue: {sent:?}");

    let said = drain_ready(|| lane.try_recv().ok());
    let tags: Vec<_> = said
        .iter()
        .map(|event| {
            let kind = match event {
                Event::OrderSubmitted(_) => "Submitted",
                Event::OrderRejected(_) => "Rejected",
                Event::OrderCancelRejected(_) => "CancelRejected",
                Event::OrderModifyRejected(_) => "ModifyRejected",
                other => panic!("no other answer: {other:?}"),
            };
            (kind, event.order_client_id().copied(), error_of(event))
        })
        .collect();
    // not sent: the key is in no table
    let (not_sent, named) =
        (RefusalExecutionOrder::OrderKeyNotInTable.checked_error(), Some(stranger()));
    assert_eq!(
        tags,
        [
            ("Submitted", named, None),
            ("Rejected", named, not_sent),
            ("CancelRejected", named, not_sent),
            ("ModifyRejected", named, not_sent),
        ]
    );
}

/// A fill carries the symbol recorded under its order's KEY; an order nothing was recorded for falls back to the
/// instrument's user name.
#[test]
fn a_fill_carries_the_symbol_recorded_under_its_key() {
    crate::test_support::kept_list_for_tests();
    let symbols = submitted_symbols();
    symbols.record(key("5e55a0d11"), "EURUSD-as-submitted");
    let reply = serde_json::json!({
        "orderCreateTransaction": {"id": "6401", "type": "MARKET_ORDER"},
        "orderFillTransaction": {"id": "6402", "type": "ORDER_FILL", "orderID": "6401",
            "time": "1478012400.000000000", "instrument": "EUR_USD", "units": "-1000", "price": "1.09000"}
    });
    let symbol_of = |events: Vec<Event>| match events.as_slice() {
        [_, Event::Fill(fill), ..] => fill.symbol.to_string(),
        other => panic!("an accept, then the fill: {other:?}"),
    };
    assert_eq!(
        symbol_of(map_order_response(key("5e55a0d11"), 1, &reply, &symbols)),
        "EURUSD-as-submitted"
    );
    assert_eq!(symbol_of(map_order_response(key("5e55a0d19"), 1, &reply, &symbols)), "EURUSD");
}
