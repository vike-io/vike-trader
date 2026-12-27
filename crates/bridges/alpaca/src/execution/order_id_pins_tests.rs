//! **What Alpaca sees of an order client id, and what each of its answers says, pinned before the id goes by KEY**
//! (plan D's N5″-4, the alpaca bridge). Every request that carries the id (the order POST's `client_order_id`, the
//! cancel's `orders:by_client_order_id` lookup and its DELETE) as the exact request line and body on a loopback
//! venue, and every answer that names an order (the POST's reply, each trade event of the SSE lane) as the exact
//! events it yields. The ids are ours in both shapes (v1 `deadbeef17`, v2 `E000000k3x9q2m7d1p4OL`) and foreign
//! (`manual-1`, the empty text of an order placed elsewhere), so a keyed door meets both rows of the session table.
//! These bytes must survive the move unedited. Alpaca sends the id as it is: no prefix, no cap.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Mutex;

use serde_json::json;
use vike_execution::{Ingest, event_channel};
use vike_model::events::{
    CancelCause, FillEvent, OrderAccepted, OrderCancelRejected, OrderCanceled, OrderExpired,
    OrderFilled, OrderPartiallyFilled, PositionSide, TradeId,
};
use vike_model::orders::client_id::OrderSessions;
use vike_model::test_support::{key, table};
use vike_model::{OrderType, TimeInForce, Venue};

use super::*;
use crate::execution::event_mapper::decode_trade_event;

/// One request as the venue read it: its line and its body.
type Seen = Arc<Mutex<Vec<(String, String)>>>;

/// A loopback Alpaca answering `replies` (`(status, body)`) in turn, one per connection, and recording each request's
/// line and its WHOLE body (the head, then the bytes its `Content-Length` declares).
fn venue(replies: Vec<(u16, &'static str)>) -> (String, Seen) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let base = format!("http://{}", listener.local_addr().expect("addr"));
    let seen = Seen::default();
    let log = Arc::clone(&seen);
    std::thread::Builder::new()
        .name("alpaca-pins".into())
        .spawn(move || {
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
        })
        .expect("spawn the loopback venue");
    (base, seen)
}

/// The exec thread's `VenueRest` over the loopback at `base`, its token minted without a call, its lane's receiver.
fn rest_at(base: String) -> (VenueRestAlpaca, tokio::sync::mpsc::Receiver<Ingest>) {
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
        // The stocks' cent grid, lent: the body writes each price on it (`build_order_body`'s tick).
        grids: RefCell::new(GridBookLent::new(Some(vike_bridge_core::grid_cell::lender_of(
            vike_model::SymbolProperties {
                tick_size: 0.01,
                ..vike_model::SymbolProperties::default()
            },
        )))),
    };
    (rest, ingest)
}

fn order(
    order_client_id: &str,
    symbol: &str,
    side: i32,
    qty: f64,
    order_type: OrderType,
    (price, trigger_price): (Option<f64>, Option<f64>),
    time_in_force: TimeInForce,
) -> OrderRequest {
    OrderRequest {
        order_client_id: key(order_client_id),
        venue: Venue::Alpaca,
        symbol: symbol.into(),
        side,
        qty,
        order_type,
        price,
        trigger_price,
        time_in_force,
        timestamp: 111,
        ..Default::default()
    }
}

/// The pinned ids meet both rows of a session table: ours (v1 and v2) and foreign (an operator's, the empty text).
#[test]
fn the_pinned_ids_are_ours_and_foreign() {
    let sessions = OrderSessions::new();
    for (id, ours) in [
        ("deadbeef17", true),
        ("deadbeef18", true),
        ("E000000k3x9q2m7d1p4OL", true),
        ("manual-1", false),
        ("manual-2", false),
        ("", false),
    ] {
        assert_eq!(sessions.parse(id).is_ours(), ours, "{id:?}");
    }
}

/// **The order POST**: one request, the id in `client_order_id` as it is, and the reply's events naming the order by
/// the id it was sent under (`OrderSubmitted` on the lane before the POST). An accept keeps the order's submitted
/// symbol, a refusal drops it. The body is `serde_json::Value::to_string` over sorted keys: no crate in the build
/// turns on `serde_json/preserve_order`.
#[test]
fn the_order_post_sends_the_id_as_it_is_and_its_reply_names_the_order() {
    crate::names::hold_test_rows();
    // The refusal's error: the transport's status and Alpaca's words.
    let rejected = |id: &str, (status, words): (u16, &str)| {
        Event::OrderRejected(OrderRejected {
            cause: None,
            order_client_id: key(id),
            timestamp: 111,
            error: RefusalAlpacaOrder::Http { status, words: words.into() }
                .checked_error()
                .map(vike_errors::NestedError::new),
        })
    };
    let pins = [
        (
            order(
                "E000000k3x9q2m7d1p4OL",
                "AAPL",
                -1,
                5.0,
                OrderType::Limit,
                (Some(150.25), None),
                TimeInForce::Day,
            ),
            (200, r#"{"id":"v-1","client_order_id":"E000000k3x9q2m7d1p4OL","status":"accepted"}"#),
            r#"{"client_order_id":"E000000k3x9q2m7d1p4OL","limit_price":"150.25","qty":"5","side":"sell","symbol":"AAPL","time_in_force":"day","type":"limit"}"#,
            vec![Event::OrderAccepted(OrderAccepted {
                order_client_id: key("E000000k3x9q2m7d1p4OL"),
                venue_order_id: Some("v-1".into()),
                timestamp: 111,
            })],
            Some("AAPL"),
        ),
        (
            order(
                "deadbeef17",
                "BTCUSD",
                1,
                0.01,
                OrderType::Market,
                (None, None),
                TimeInForce::Gtc,
            ),
            (422, r#"{"code":40310000,"message":"insufficient buying power"}"#),
            r#"{"client_order_id":"deadbeef17","qty":"0.01","side":"buy","symbol":"BTC/USD","time_in_force":"gtc","type":"market"}"#,
            vec![rejected("deadbeef17", (422, "insufficient buying power (code 40310000)"))],
            None,
        ),
        (
            order(
                "manual-1",
                "MSFT",
                1,
                3.0,
                OrderType::StopLimit,
                (Some(410.5), Some(410.0)),
                TimeInForce::Gtd,
            ),
            (200, "{}"),
            r#"{"client_order_id":"manual-1","limit_price":"410.50","qty":"3","side":"buy","stop_price":"410.00","symbol":"MSFT","time_in_force":"gtc","type":"stop_limit"}"#,
            vec![],
            Some("MSFT"),
        ),
        (
            order(
                "deadbeef18",
                "AAPL",
                -1,
                2.0,
                OrderType::Stop,
                (None, Some(148.0)),
                TimeInForce::Ioc,
            ),
            (504, "<html>"),
            r#"{"client_order_id":"deadbeef18","qty":"2","side":"sell","stop_price":"148.00","symbol":"AAPL","time_in_force":"ioc","type":"stop"}"#,
            vec![],
            Some("AAPL"),
        ),
    ];
    for (request, reply, body, answered, kept) in pins {
        let (key, id) = (request.order_client_id, table().render(request.order_client_id));
        let (base, seen) = venue(vec![reply]);
        let (rest, mut ingest) = rest_at(base);
        rest.symbols.record(key, &request.symbol);
        assert_eq!(rest.submit_order(&request, &table()), answered, "{id}");
        assert_eq!(
            *seen.lock().unwrap(),
            [("POST /v1/trading/accounts/acct/orders HTTP/1.1".to_string(), body.to_string())],
            "{id}"
        );
        let mut lane = Vec::new();
        while let Ok(Ingest::Event(e)) = ingest.try_recv() {
            lane.push(e);
        }
        assert_eq!(
            lane,
            [Event::OrderSubmitted(OrderSubmitted { order_client_id: key, timestamp: 111 })]
        );
        assert_eq!(rest.symbols.symbol_of(key).as_deref(), kept, "{id}");
    }
}

/// **The cancel**: the lookup names the id as it is in `client_order_id=`, then the DELETE names the venue's id. Each
/// failure's code and words, the id in them as it is.
#[test]
fn the_cancel_looks_the_id_up_as_it_is_then_deletes_the_venues_id() {
    let pins = [
        (
            "E000000k3x9q2m7d1p4OL",
            vec![(200, r#"{"id":"v-1","client_order_id":"E000000k3x9q2m7d1p4OL"}"#), (204, "")],
            vec![
                "GET /v1/trading/accounts/acct/orders:by_client_order_id?client_order_id=E000000k3x9q2m7d1p4OL HTTP/1.1",
                "DELETE /v1/trading/accounts/acct/orders/v-1 HTTP/1.1",
            ],
            Ok(OrderCancelAck::Requested),
        ),
        (
            "manual-1",
            vec![(404, r#"{"message":"order not found"}"#)],
            vec![
                "GET /v1/trading/accounts/acct/orders:by_client_order_id?client_order_id=manual-1 HTTP/1.1",
            ],
            Err((404, "unknown order manual-1: alpaca HTTP 404: order not found")),
        ),
        (
            "deadbeef17",
            vec![(200, "{}")],
            vec![
                "GET /v1/trading/accounts/acct/orders:by_client_order_id?client_order_id=deadbeef17 HTTP/1.1",
            ],
            Err((0, "cancel not sent: the order lookup named no order for deadbeef17")),
        ),
        (
            "deadbeef18",
            vec![
                (200, r#"{"id":"v-2","client_order_id":"deadbeef18"}"#),
                (422, r#"{"code":42210000,"message":"order is not cancelable"}"#),
            ],
            vec![
                "GET /v1/trading/accounts/acct/orders:by_client_order_id?client_order_id=deadbeef18 HTTP/1.1",
                "DELETE /v1/trading/accounts/acct/orders/v-2 HTTP/1.1",
            ],
            Err((422, "alpaca HTTP 422: order is not cancelable (code 42210000)")),
        ),
    ];
    for (id, replies, lines, answer) in pins {
        let (base, seen) = venue(replies);
        let (rest, _ingest) = rest_at(base);
        // each failure is this bridge's own refusal, typed (the shared hook), never the venue's words
        let typed = rest.cancel_order_typed(key(id), &table());
        assert!(typed.as_ref().err().is_none_or(|f| f.own.is_some()), "{id}: {typed:?}");
        assert_eq!(
            typed.map_err(|f| (f.err.code, f.err.msg)),
            answer.map_err(|(code, msg)| (code, msg.to_string())),
            "{id}"
        );
        let sent: Vec<(String, String)> =
            lines.iter().map(|line| (line.to_string(), String::new())).collect();
        assert_eq!(*seen.lock().unwrap(), sent, "{id}");
    }
}

/// **A modify sends nothing and says nothing**: Broker orders have no in-place modify (`VenueRest::modify_order`'s
/// no-op), so no request carries the id. Port 9 would refuse any call.
#[test]
fn a_modify_carries_no_id_to_the_venue() {
    let (rest, mut ingest) = rest_at("http://127.0.0.1:9".into());
    let resting = order(
        "deadbeef17",
        "AAPL",
        1,
        1.0,
        OrderType::Limit,
        (Some(150.0), None),
        TimeInForce::Day,
    );
    assert_eq!(rest.modify_order(&resting, &table(), Some(2.0), Some(151.0)), Vec::<Event>::new());
    assert!(ingest.try_recv().is_err(), "nothing on the lane");
}

const AT: i64 = 1_784_007_571_400;

fn accepted(id: &str, venue_order_id: &str) -> Event {
    Event::OrderAccepted(OrderAccepted {
        order_client_id: key(id),
        venue_order_id: Some(venue_order_id.into()),
        timestamp: AT,
    })
}

/// An order's cancel; `venue_refused`, Alpaca's refusal of an order it had taken (its one such end).
fn canceled(id: &str, venue_refused: bool) -> Event {
    Event::OrderCanceled(OrderCanceled {
        order_client_id: key(id),
        timestamp: AT,
        error: venue_refused
            .then(|| RefusalAlpacaOrder::RefusedAfterTaking.checked_error())
            .flatten()
            .map(vike_errors::NestedError::new),
        // Alpaca's `canceled` is the user's cancel
        cause: if venue_refused { CancelCause::Refused } else { CancelCause::User },
        filled_qty: None,
    })
}

/// The bare fill and its wrap, as the lane says a fill (`end`: `OrderFilled`) and a partial fill
/// (`OrderPartiallyFilled`).
fn filled(
    id: &str,
    trade: &str,
    symbol: &str,
    (side, qty, price): (i32, f64, f64),
    end: bool,
) -> Vec<Event> {
    let fill = FillEvent {
        trade_id: TradeId::new(trade).expect("a trade id"),
        order_client_id: key(id),
        venue: Venue::Alpaca,
        symbol: symbol.into(),
        side,
        last_qty: qty,
        last_price: price,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: String::new().into(),
        timestamp: AT,
        mark_price: None,
        position_side: PositionSide::Both,
    };
    let wrap = if end {
        Event::OrderFilled(OrderFilled {
            order_client_id: key(id),
            fill: fill.clone(),
            timestamp: AT,
        })
    } else {
        Event::OrderPartiallyFilled(OrderPartiallyFilled {
            order_client_id: key(id),
            fill: fill.clone(),
            timestamp: AT,
        })
    };
    vec![Event::Fill(fill), wrap]
}

/// **Every trade event of the SSE lane, read as the events it yields**: the id the frame's `order.client_order_id`
/// names, as it is (an empty or absent one is the empty id), on every arm; and whether the order's submitted symbol
/// stays (`kept`) after it. `recorded` is what the exec thread recorded at the submit.
#[test]
fn every_trade_event_names_the_order_by_its_client_order_id_as_it_is() {
    crate::names::hold_test_rows();
    let order = |id: &str, venue_order_id: &str, symbol: &str, side: &str| json!({"id": venue_order_id, "client_order_id": id, "symbol": symbol, "side": side});
    let frame = |event: &str, order: serde_json::Value| json!({"event": event, "timestamp": "2026-07-14T05:39:31.4Z", "order": order});
    let fill_frame =
        |event: &str, execution: &str, price: &str, qty: &str, order: serde_json::Value| {
            let mut v = frame(event, order);
            v["execution_id"] = execution.into();
            v["price"] = price.into();
            v["qty"] = qty.into();
            v
        };
    let v2 = "E000000k3x9q2m7d1p4OL";
    let pins = vec![
        (
            Some((v2, "AAPL")),
            frame("new", order(v2, "v-1", "AAPL", "buy")),
            vec![accepted(v2, "v-1")],
            (v2, Some("AAPL")),
        ),
        (
            None,
            frame("accepted", order("manual-1", "v-2", "AAPL", "buy")),
            vec![accepted("manual-1", "v-2")],
            ("manual-1", None),
        ),
        (
            Some(("deadbeef17", "BTCUSD")),
            fill_frame(
                "fill",
                "e-9",
                "62000.5",
                "0.5",
                order("deadbeef17", "v-3", "BTC/USD", "sell"),
            ),
            filled("deadbeef17", "e-9", "BTCUSD", (-1, 0.5, 62000.5), true),
            ("deadbeef17", None),
        ),
        (
            Some(("deadbeef18", "AAPL")),
            fill_frame(
                "partial_fill",
                "e-10",
                "150.25",
                "1",
                order("deadbeef18", "v-4", "AAPL", "buy"),
            ),
            // a partial fill does not end its order
            filled("deadbeef18", "e-10", "AAPL", (1, 1.0, 150.25), false),
            ("deadbeef18", Some("AAPL")),
        ),
        (
            None,
            fill_frame("fill", "e-11", "3000", "2", order("manual-2", "v-5", "ETH/USD", "buy")),
            filled("manual-2", "e-11", "ETHUSD", (1, 2.0, 3000.0), true),
            ("manual-2", None),
        ),
        (
            Some((v2, "AAPL")),
            frame("canceled", order(v2, "v-1", "AAPL", "buy")),
            vec![canceled(v2, false)],
            (v2, None),
        ),
        (
            Some((v2, "AAPL")),
            frame("expired", order(v2, "v-1", "AAPL", "buy")),
            vec![Event::OrderExpired(OrderExpired { order_client_id: key(v2), timestamp: AT })],
            (v2, None),
        ),
        (
            Some((v2, "AAPL")),
            frame("rejected", order(v2, "v-1", "AAPL", "buy")),
            vec![accepted(v2, "v-1"), canceled(v2, true)],
            (v2, None),
        ),
        (
            Some((v2, "AAPL")),
            frame("order_cancel_rejected", order(v2, "v-1", "AAPL", "buy")),
            vec![Event::OrderCancelRejected(OrderCancelRejected {
                order_client_id: key(v2),
                timestamp: AT,
                error: RefusalAlpacaOrder::CancelRefused
                    .checked_error()
                    .map(vike_errors::NestedError::new),
            })],
            (v2, Some("AAPL")),
        ),
        (
            Some((v2, "AAPL")),
            frame("pending_new", order(v2, "v-1", "AAPL", "buy")),
            vec![],
            (v2, Some("AAPL")),
        ),
        (
            None,
            frame("new", order("", "v-9", "AAPL", "buy")),
            vec![accepted("", "v-9")],
            ("", None),
        ),
        (
            None,
            json!({"event": "canceled", "timestamp": "2026-07-14T05:39:31.4Z"}),
            vec![canceled("", false)],
            ("", None),
        ),
    ];
    for (recorded, frame, said, (id, kept)) in pins {
        let symbols = submitted_symbols();
        if let Some((id, symbol)) = recorded {
            symbols.record(key(id), symbol);
        }
        assert_eq!(decode_trade_event(&frame, &symbols, &table()), said, "{frame}");
        assert_eq!(symbols.symbol_of(key(id)).as_deref(), kept, "{frame}");
    }
}
