//! **The key doors (plan D's N5″-5)**: an order goes out under its key's rendering in the table handed with it, the
//! very bytes `order_id_pins_tests` pins, and its events name it by that key; a key that table did not give is never
//! sent. (The SSE decode's ids are `order_id_pins_tests`' trade-event pins.)

use std::io::{ErrorKind, Read, Write};
use std::net::TcpListener;
use std::sync::Mutex;

use vike_bridge_core::rest::cancel_rejected;
use vike_execution::execution_engine::RefusalExecutionOrder;
use vike_execution::{Ingest, ORDER_KEY_NOT_IN_TABLE, event_channel};
use vike_model::events::{OrderAccepted, OrderCancelRejected};
use vike_model::{OrderType, TimeInForce, Venue};
use vike_order_sessions::test_support::{key, table};

use super::*;

type Seen = Arc<Mutex<Vec<(String, String)>>>;

/// A loopback Alpaca answering `replies` in turn, one per connection, recording each request's line and body.
fn venue(replies: Vec<(u16, &'static str)>) -> (String, Seen) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let base = format!("http://{}", listener.local_addr().expect("addr"));
    let seen = Seen::default();
    let log = Arc::clone(&seen);
    std::thread::spawn(move || {
        for (status, body) in replies {
            let Ok((mut stream, _)) = listener.accept() else { return };
            let (mut buffer, mut chunk) = (Vec::new(), [0u8; 4096]);
            let head_end = loop {
                let n = stream.read(&mut chunk).unwrap_or(0);
                if n == 0 {
                    return;
                }
                buffer.extend_from_slice(&chunk[..n]);
                if let Some(p) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
                    break p + 4;
                }
            };
            let head = String::from_utf8_lossy(&buffer[..head_end]).into_owned();
            let want = head
                .to_ascii_lowercase()
                .lines()
                .find_map(|l| l.strip_prefix("content-length:")?.trim().parse::<usize>().ok())
                .unwrap_or(0);
            while buffer.len() < head_end + want {
                let n = stream.read(&mut chunk).unwrap_or(0);
                if n == 0 {
                    break;
                }
                buffer.extend_from_slice(&chunk[..n]);
            }
            let line = head.lines().next().unwrap_or_default().to_string();
            let sent = String::from_utf8_lossy(&buffer[head_end..]).into_owned();
            log.lock().unwrap().push((line, sent));
            let _ = write!(
                stream,
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
                 Connection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    (base, seen)
}

/// The exec thread's `VenueRest` over the loopback at `base`, its lane's receiver.
fn keyed_at(base: String) -> (VenueRestAlpaca, tokio::sync::mpsc::Receiver<Ingest>) {
    let token = TokenSource::with_clock_and_exchanger(
        Box::new(|| 0),
        Box::new(|_| Ok(("token".to_string(), 900))),
    );
    let (events, ingest) = event_channel(8);
    let rest = VenueRestAlpaca {
        rest: AlpacaTransport::new(Arc::new(token)),
        base,
        account: "acct".into(),
        events,
        symbols: submitted_symbols(),
        late: RefCell::default(),
        grids: unstepped_grids(),
    };
    (rest, ingest)
}

fn order(order_client_id: &str, symbol: &str, side: i32, qty: f64) -> OrderRequest {
    OrderRequest {
        order_client_id: key(order_client_id),
        venue: Venue::Alpaca,
        symbol: symbol.into(),
        side,
        qty,
        order_type: OrderType::Limit,
        price: Some(150.25),
        time_in_force: TimeInForce::Day,
        timestamp: 111,
        ..Default::default()
    }
}

/// **A key this process's table did not give is never sent** (another process's, or a foreign one it never parsed):
/// the submit is the terminal `OrderRejected` `order.not_sent`, the cancel the not-sent advisory, and no connection
/// reaches the venue. The symbol the key door recorded leaves with the order.
#[test]
fn a_key_from_another_table_is_never_sent() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    listener.set_nonblocking(true).expect("non-blocking");
    let base = format!("http://{}", listener.local_addr().expect("addr"));
    let sessions = Arc::new(OrderSessions::new());
    let other = OrderSessions::new();
    for text in ["E000000k3x9q2m7d1p4OL", "manual-1"] {
        let key = other.parse(text);
        let (rest, mut ingest) = keyed_at(base.clone());
        rest.symbols.record(key, "AAPL");
        let request = OrderRequest { order_client_id: key, ..order(text, "AAPL", -1, 5.0) };
        assert_eq!(
            rest.submit_order(&request, &sessions),
            refused(&request, RefusalExecutionOrder::OrderKeyNotInTable),
            "{text}"
        );
        assert_eq!(rest.symbols.symbol_of(key), None, "{text}");
        let err = rest.cancel_order(key, &sessions).expect_err("never sent");
        assert_eq!((err.code, err.msg.as_str()), (0, ORDER_KEY_NOT_IN_TABLE), "{text}");
        assert_eq!(
            cancel_rejected(vike_order_sessions::test_support::key(text), &err),
            Event::OrderCancelRejected(OrderCancelRejected {
                order_client_id: vike_order_sessions::test_support::key(text),
                timestamp: 0,
                // our own words, never the venue's: the key's refusal, not `Said`
                error: RefusalExecutionOrder::OrderKeyNotInTable
                    .checked_error()
                    .map(vike_errors::NestedError::new),
            }),
            "{text}"
        );
        assert!(ingest.try_recv().is_err(), "nothing on the lane: {text}");
    }
    assert_eq!(listener.accept().map(|_| ()).map_err(|e| e.kind()), Err(ErrorKind::WouldBlock));
}

/// **The key door sends the pinned bytes** (`order_id_pins_tests`' first two submit pins and its first cancel pin): the
/// POST body names the key's rendering in `client_order_id`, the cancel looks it up as it is; `OrderSubmitted` goes on
/// the lane under the key, the reply's events name the order by it, and the symbol the key door recorded stays on an
/// accept and leaves on a refusal.
#[test]
fn the_key_door_sends_the_pinned_bytes() {
    crate::names::hold_test_rows();
    let sessions = table();
    let refused_venue = |id: &str| {
        Event::OrderRejected(OrderRejected {
            cause: None,
            order_client_id: vike_order_sessions::test_support::key(id),
            timestamp: 111,
            error: RefusalAlpacaOrder::Http {
                status: 422,
                words: "insufficient buying power (code 40310000)".into(),
            }
            .checked_error()
            .map(vike_errors::NestedError::new),
        })
    };
    let pins = [
        (
            order("E000000k3x9q2m7d1p4OL", "AAPL", -1, 5.0),
            (200, r#"{"id":"v-1","client_order_id":"E000000k3x9q2m7d1p4OL","status":"accepted"}"#),
            r#"{"client_order_id":"E000000k3x9q2m7d1p4OL","limit_price":"150.25","qty":"5","side":"sell","symbol":"AAPL","time_in_force":"day","type":"limit"}"#,
            vec![Event::OrderAccepted(OrderAccepted {
                order_client_id: vike_order_sessions::test_support::key("E000000k3x9q2m7d1p4OL"),
                venue_order_id: Some("v-1".into()),
                timestamp: 111,
            })],
            Some("AAPL"),
        ),
        (
            OrderRequest {
                order_type: OrderType::Market,
                price: None,
                time_in_force: TimeInForce::Gtc,
                ..order("deadbeef17", "BTCUSD", 1, 0.01)
            },
            (422, r#"{"code":40310000,"message":"insufficient buying power"}"#),
            r#"{"client_order_id":"deadbeef17","qty":"0.01","side":"buy","symbol":"BTC/USD","time_in_force":"gtc","type":"market"}"#,
            vec![refused_venue("deadbeef17")],
            None,
        ),
    ];
    for (request, reply, body, answered, kept) in pins {
        let (key, id) = (request.order_client_id, sessions.render(request.order_client_id));
        let (base, seen) = venue(vec![reply]);
        let (rest, mut ingest) = keyed_at(base);
        rest.symbols.record(key, &request.symbol);
        assert_eq!(rest.submit_order(&request, &sessions), answered, "{id}");
        assert_eq!(
            *seen.lock().unwrap(),
            [("POST /v1/trading/accounts/acct/orders HTTP/1.1".to_string(), body.to_string())],
            "{id}"
        );
        match ingest.try_recv() {
            Ok(Ingest::Event(event)) => assert_eq!(
                event,
                Event::OrderSubmitted(OrderSubmitted { order_client_id: key, timestamp: 111 }),
                "{id}"
            ),
            other => panic!("OrderSubmitted under its key first, got {other:?}"),
        }
        assert!(ingest.try_recv().is_err(), "{id}");
        assert_eq!(rest.symbols.symbol_of(key).as_deref(), kept, "{id}");
    }

    let key = key("E000000k3x9q2m7d1p4OL");
    let (base, seen) =
        venue(vec![(200, r#"{"id":"v-1","client_order_id":"E000000k3x9q2m7d1p4OL"}"#), (204, "")]);
    let (rest, _ingest) = keyed_at(base);
    assert_eq!(rest.cancel_order(key, &sessions).map_err(|e| e.msg), Ok(OrderCancelAck::Requested));
    assert_eq!(
        *seen.lock().unwrap(),
        [
            (
                "GET /v1/trading/accounts/acct/orders:by_client_order_id?client_order_id=E000000k3x9q2m7d1p4OL HTTP/1.1"
                    .to_string(),
                String::new()
            ),
            ("DELETE /v1/trading/accounts/acct/orders/v-1 HTTP/1.1".to_string(), String::new()),
        ]
    );
}

/// **An order the loop refused as too old drops the symbol its door recorded**: `run_loop` refuses it through
/// `submit_refused`, so nothing else would ever end the entry.
#[test]
fn a_too_old_order_drops_the_symbol_its_key_recorded() {
    let (rest, _ingest) = keyed_at("http://127.0.0.1:9".into());
    let request = order("E000000k3x9q2m7d1p4OL", "AAPL", 1, 1.0);
    let key = request.order_client_id;
    rest.symbols.record(key, "AAPL");
    let too_old = RefusalBridgeCoreOrder::TooOldToSend { waited_s: 21.0, max_s: 20 };
    assert_eq!(rest.submit_refused(&request, too_old.clone()), refused(&request, too_old));
    assert_eq!(rest.symbols.symbol_of(key), None);
}
