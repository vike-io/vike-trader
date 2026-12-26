//! **THE ORDER-ID GOLDEN OF THE CLIENT PORTAL BACKEND** (plan D's N5″-4, Phase 1): the real exec loop over the real
//! `IbkrTransportCpapi` and a loopback listener playing the CP Gateway, every request that carries an order id written
//! out as the gateway read it (`METHOD path body`: the place body's `cOID`, the confirmation reply, the modify and the
//! cancel by the gateway's OWN id) and every venue event the loop made of the gateway's answers (the place chain's
//! accept, the modify's answer, a cancel's end read back off the order list, whose rows name our order client id as
//! `order_ref`; the list also holds a hand-typed ref and a row with none). The host teaches a restored order first,
//! which the order list binds (`IbkrTransport::locate_restored`). Pinned as ONE transcript (`vike_ibkr::golden`): the
//! keyed rework must leave it as it is. Reads of the list and the secdef search carry no order id and are not written
//! out (how many list reads a read back takes is timing).
#![cfg(all(feature = "ibkr-cpapi", feature = "test-support"))]

use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use vike_bridge_core::execution_drive::limit;
use vike_execution::{ExecutionClient, RestoredOrder, event_channel};
use vike_ibkr::config::MarketDataType;
use vike_ibkr::golden::Transcript;
use vike_ibkr::transport::IbkrTransportCpapi;
use vike_ibkr::{IbkrConfig, client_for_test};
use vike_model::OrderCancelIntent;
use vike_model::test_support::{key, table};
use vike_model::{AccountTier, Venue};
use vike_venues::IbkrBackend;

/// The gateway's own id of golden-1 (its accept names it) and of the restored golden-rest (the order list names it).
const GOLDEN_1_ID: u64 = 1911375756;
const REST_ID: u64 = 1911375757;

/// The confirmation question the place is answered with, in the live shape (`tests/ibkr_cpapi_ambiguous_place.rs`'s
/// `QUESTION`).
const QUESTION: &str = r#"[{"id":"golden-q","message":["Are you sure you want to submit this order?"],"messageIds":["o163"]}]"#;

/// What the fake gateway read and holds.
#[derive(Default)]
struct Gateway {
    /// Every order write it served, as `METHOD path body`, in order.
    writes: Vec<String>,
    /// The gateway ids a cancel named: their rows read `Cancelled` from then on.
    cancelled: BTreeSet<u64>,
    /// Whether golden-1 was accepted: its row is listed from then on.
    placed: bool,
}

impl Gateway {
    /// The order list: golden-rest, an order of the operator's with a hand-typed ref, one with no ref, and golden-1 once
    /// accepted, in the live row's fields (`order_ref`, a numeric `orderId`, `order_ccp_status`).
    fn orders(&self) -> String {
        let row = |order_ref: Option<&str>, id: u64, price: f64, qty: f64| {
            let status = if self.cancelled.contains(&id) { "Cancelled" } else { "Submitted" };
            let order_ref = order_ref.map(|r| format!(r#""order_ref":"{r}","#)).unwrap_or_default();
            format!(
                r#"{{"acct":"DU0000000","conid":265598,{order_ref}"orderId":{id},"orderType":"Limit","price":{price},"sizeAndFills":"0/{qty}","remainingQuantity":{qty},"filledQuantity":0.0,"order_ccp_status":"{status}"}}"#
            )
        };
        let mut rows = vec![
            row(Some("golden-rest"), REST_ID, 149.0, 3.0),
            row(Some("my hedge"), 1911375758, 100.0, 1.0),
            row(None, 1911375759, 100.0, 1.0),
        ];
        if self.placed {
            rows.push(row(Some("golden-1"), GOLDEN_1_ID, 150.0, 10.0));
        }
        format!(r#"{{"orders":[{}]}}"#, rows.join(","))
    }

    /// The answer to one request; an order write is noted in [`Gateway::writes`].
    fn answer(&mut self, method: &str, path: &str, body: &str) -> String {
        let order = "/v1/api/iserver/account/DU0000000/order/";
        let write = format!("{method} {path} {body}");
        match method {
            "GET" if path.starts_with("/v1/api/iserver/secdef/search") => {
                r#"[{"conid":"265598"}]"#.to_string()
            }
            "GET" if path.starts_with("/v1/api/iserver/account/orders") => self.orders(),
            "GET" if path.starts_with("/v1/api/iserver/account/trades") => "[]".to_string(),
            "POST" if path == "/v1/api/iserver/account/DU0000000/orders" => {
                self.writes.push(write);
                QUESTION.to_string()
            }
            "POST" if path.starts_with("/v1/api/iserver/reply/") => {
                self.writes.push(write);
                self.placed = true;
                format!(r#"[{{"order_id":"{GOLDEN_1_ID}","order_status":"PreSubmitted"}}]"#)
            }
            "POST" if path.starts_with(order) => {
                self.writes.push(write);
                format!(r#"[{{"order_id":"{GOLDEN_1_ID}","order_status":"PreSubmitted"}}]"#)
            }
            "DELETE" if path.starts_with(order) => {
                self.writes.push(write);
                let id: u64 = path[order.len()..].parse().expect("a gateway id");
                self.cancelled.insert(id);
                format!(r#"{{"msg":"Request was submitted","order_id":{id}}}"#)
            }
            _ => "{}".to_string(),
        }
    }
}

/// A fake gateway on a loopback port, served until the process ends, and a transport connected to it.
fn gateway() -> (IbkrTransportCpapi, Arc<Mutex<Gateway>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let gateway: Arc<Mutex<Gateway>> = Arc::default();
    let served = Arc::clone(&gateway);
    thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(mut s) = conn else { continue };
            let mut buffer = Vec::new();
            let mut chunk = [0u8; 1024];
            let head_end = loop {
                let n = s.read(&mut chunk).unwrap_or(0);
                if n == 0 {
                    break None;
                }
                buffer.extend_from_slice(&chunk[..n]);
                if let Some(p) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
                    break Some(p + 4);
                }
            };
            let Some(head_end) = head_end else { continue };
            let head = String::from_utf8_lossy(&buffer[..head_end]).to_string();
            let want = head
                .to_ascii_lowercase()
                .lines()
                .find_map(|l| l.strip_prefix("content-length:").map(|v| v.trim().to_string()))
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(0);
            while buffer.len() < head_end + want {
                let n = s.read(&mut chunk).unwrap_or(0);
                if n == 0 {
                    break;
                }
                buffer.extend_from_slice(&chunk[..n]);
            }
            let mut line = head.lines().next().unwrap_or_default().split(' ');
            let (method, path) = (line.next().unwrap_or_default(), line.next().unwrap_or_default());
            let body = String::from_utf8_lossy(&buffer[head_end..]).to_string();
            let answer = served.lock().unwrap().answer(method, path, &body);
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
                answer.len()
            );
            let _ = s.write_all(reply.as_bytes());
        }
    });
    let config = IbkrConfig {
        tier: AccountTier::Demo,
        backend: IbkrBackend::Cpapi,
        host: "127.0.0.1".into(),
        port: 7497,
        client_id: 1,
        account: "DU0000000".into(),
        cpapi_url: format!("http://127.0.0.1:{port}"),
        market_data_type: MarketDataType::Delayed,
        data_client_id: 2,
        reconcile_client_id: 3,
        extended_hours: false,
    };
    (IbkrTransportCpapi::connect(&config, None).expect("fake gateway answers the tickle"), gateway)
}

/// The golden. `> METHOD path body`: an order write as the gateway read it; `< …`: a venue event.
const CPAPI_ORDER_ID_GOLDEN: &str = r#"
# adopt golden-rest: the host teaches it, the order list names it
# submit golden-1: a limit buy of 10 AAPL at 150; a confirmation question, the reply, the accept
> POST /v1/api/iserver/account/DU0000000/orders {"orders":[{"cOID":"golden-1","conid":265598,"orderType":"LMT","price":150.0,"quantity":10.0,"side":"BUY","tif":"GTC"}]}
> POST /v1/api/iserver/reply/golden-q {"confirmed":true}
< OrderSubmitted(OrderSubmitted { order_client_id: "golden-1", timestamp: 0 })
< OrderAccepted(OrderAccepted { order_client_id: "golden-1", venue_order_id: Some("101"), timestamp: 0 })
# modify golden-1: the price to 151, by the gateway's id
> POST /v1/api/iserver/account/DU0000000/order/1911375756 {"cOID":"golden-1","conid":265598,"orderType":"LMT","price":151.0,"quantity":10.0,"side":"BUY","tif":"GTC"}
< OrderModifyRejected(OrderModifyRejected { order_client_id: "golden-1", timestamp: <ms>, denial: None, error: Some(ErrorCode { id: ErrorId(<ms>), params: [] }) })
# cancel golden-1 by the gateway's id; the list read back says Cancelled
> DELETE /v1/api/iserver/account/DU0000000/order/1911375756
< OrderCanceled(OrderCanceled { order_client_id: "golden-1", timestamp: 0, error: None, cause: Venue, filled_qty: None })
# cancel golden-rest by the id the list named; the list read back says Cancelled
> DELETE /v1/api/iserver/account/DU0000000/order/1911375757
< OrderCanceled(OrderCanceled { order_client_id: "golden-rest", timestamp: 0, error: None, cause: Venue, filled_qty: None })
"#;

#[test]
fn the_client_portal_order_id_golden() {
    vike_log::test_init();
    let (transport, gateway) = gateway();
    let (events, mut rx) = event_channel(256);
    let mut client = client_for_test(events, Box::new(transport));
    let mut t = Transcript::new(CPAPI_ORDER_ID_GOLDEN);
    let mut seen = 0;
    // The order writes the gateway served since the last look, once there are `n` of them.
    let mut wrote = |t: &mut Transcript, n: usize| {
        let deadline = Instant::now() + Duration::from_secs(10);
        while gateway.lock().unwrap().writes.len() < seen + n {
            assert!(Instant::now() < deadline, "{n} order write(s) after {seen}");
            thread::sleep(Duration::from_millis(5));
        }
        for write in &gateway.lock().unwrap().writes[seen..] {
            t.wrote(write);
        }
        seen += n;
    };

    t.step("adopt golden-rest: the host teaches it, the order list names it");
    client.adopt_restored(&[RestoredOrder::new(key("golden-rest"), "AAPL")], &table());
    wrote(&mut t, 0);
    t.heard(|| rx.try_recv().ok());

    t.step("submit golden-1: a limit buy of 10 AAPL at 150; a confirmation question, the reply, the accept");
    let golden_1 = limit(Venue::Ibkr, "golden-1", "AAPL", 10.0, 150.0);
    client.submit(&golden_1, &table()).unwrap();
    wrote(&mut t, 2);
    t.heard(|| rx.try_recv().ok());

    t.step("modify golden-1: the price to 151, by the gateway's id");
    client.modify(&golden_1, &table(), None, Some(151.0)).unwrap();
    wrote(&mut t, 1);
    t.heard(|| rx.try_recv().ok());

    t.step("cancel golden-1 by the gateway's id; the list read back says Cancelled");
    client.cancel(key("golden-1"), &table(), OrderCancelIntent::Unspecified).unwrap();
    wrote(&mut t, 1);
    t.heard(|| rx.try_recv().ok());

    t.step("cancel golden-rest by the id the list named; the list read back says Cancelled");
    client.cancel(key("golden-rest"), &table(), OrderCancelIntent::Unspecified).unwrap();
    wrote(&mut t, 1);
    t.heard(|| rx.try_recv().ok());

    client.detach();
    t.check();
}
