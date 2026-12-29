//! **The reconcile client's order-id read, pinned whole** (plan D's N5″-4, phase 1): a working order IG lists under a
//! `dealId` the exec half knows is reported under that order's own key, any other under none, through the
//! start's ONE shared map ([`reconcile_client_sharing`] over the map `crate::execution::spawn_sharing` fills). The map
//! is filled the way a start fills it (the exec client's `adopt_restored` of an order the core re-teaches), and the
//! gateway is a loopback double answering in IG's documented shapes, never IG.

use std::io::{BufRead, BufReader, Read, Write};

use vike_execution::{ExecutionClient, RestoredOrder};
use vike_model::secret::Secret;
use vike_order_sessions::test_support::{key, table};

use super::*;

/// Two working orders on the EUR/USD Mini in IG's documented `GET /workingorders` v2 shape (hand-written): one whose
/// `dealId` the exec half knows, one it does not.
const WORKING: &str = r#"{"workingOrders":[
    {"workingOrderData":{"dealId":"DIWOMINE","epic":"CS.D.EURUSD.MINI.IP","direction":"BUY","orderType":"LIMIT",
                         "orderSize":1.0,"orderLevel":1.08,"timeInForce":"GOOD_TILL_CANCELLED",
                         "createdDateUTC":"2026-10-30T19:46:48"},
     "marketData":{"epic":"CS.D.EURUSD.MINI.IP"}},
    {"workingOrderData":{"dealId":"DIWOTHEIRS","epic":"CS.D.EURUSD.MINI.IP","direction":"SELL","orderType":"STOP",
                         "orderSize":0.5,"orderLevel":1.12,"timeInForce":"GOOD_TILL_CANCELLED",
                         "createdDateUTC":"2026-10-30T19:46:48"},
     "marketData":{"epic":"CS.D.EURUSD.MINI.IP"}}
]}"#;

/// 2026-10-30T19:46:48Z, both rows' `createdDateUTC`.
const CREATED_AT: i64 = 1_793_389_608_000;

/// A loopback IG answering by request line for the life of the test process: `POST /session` with its token pair in
/// the headers (no Lightstreamer endpoint, so the exec half's trade stream gives up at once), `GET /workingorders` with
/// [`WORKING`], anything else 404.
fn gateway() -> IgConfig {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a local port");
    let base = format!("http://{}", listener.local_addr().expect("its address"));
    std::thread::Builder::new()
        .name("ig-reconcile-golden".into())
        .spawn(move || {
            for sock in listener.incoming() {
                let Ok(sock) = sock else { return };
                let mut reader = BufReader::new(sock);
                let (mut line, mut length) = (String::new(), 0);
                let _ = reader.read_line(&mut line);
                loop {
                    let mut header = String::new();
                    if reader.read_line(&mut header).unwrap_or(0) == 0 || header.trim().is_empty() {
                        break;
                    }
                    if let Some(v) = header.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = v.trim().parse().unwrap_or(0);
                    }
                }
                let _ = reader.read_exact(&mut vec![0_u8; length]);
                let (status, headers, body) = if line.starts_with("POST /session") {
                    (
                        200,
                        "CST: c\r\nX-SECURITY-TOKEN: x\r\n",
                        r#"{"currentAccountId":"ACC1","lightstreamerEndpoint":""}"#,
                    )
                } else if line.starts_with("GET /workingorders") {
                    (200, "", WORKING)
                } else {
                    (404, "", "{}")
                };
                let reply = format!(
                    "HTTP/1.1 {status} X\r\n{headers}content-type: application/json\r\ncontent-length: {}\r\n\
                     connection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = reader.get_mut().write_all(reply.as_bytes());
            }
        })
        .expect("spawn the loopback IG");
    IgConfig {
        api_key: Secret::new("k".to_string()),
        identifier: Secret::new("i".to_string()),
        password: Secret::new("p".to_string()),
        rest_base: base,
        account_pin: None,
        fx_clock: None,
    }
}

/// The working order whose `dealId` the exec half was re-taught is reported under `deadbeef18`'s key; the one it never
/// heard of under no order client id (the externally-placed convention): the report copies the key the exec half bound.
#[test]
fn a_working_order_the_exec_half_knows_is_reported_under_its_own_order_client_id() {
    crate::epic::hold_kept_list_for_tests();
    let config = gateway();
    let restored = [RestoredOrder {
        venue_order_id: Some("DIWOMINE".into()),
        ..RestoredOrder::new(key("deadbeef18"), "CS.D.EURUSD.MINI.IP")
    }];
    let deal_ids: Arc<Mutex<OrderVenueIdRegistry<OrderVenueId>>> = Arc::default();
    let (events, _lane) = vike_execution::event_channel(8);
    let mut exec = crate::execution::spawn_sharing(
        config.clone(),
        events,
        Arc::clone(&deal_ids),
        crate::account::venue_link::SessionLink::default(),
        None,
        None,
        table(),
        None,
    );
    exec.adopt_restored(&restored, &table());
    let client = reconcile_client_sharing(&config, "EURUSD", deal_ids).expect("the double logs in");
    let reports = client.fetch_order_status_reports(0);
    exec.detach();

    let mine = OrderStatusReport {
        venue: VENUE,
        symbol: "EURUSD".into(),
        venue_order_id: "DIWOMINE".into(),
        order_client_id: Some(key("deadbeef18")),
        side: 1,
        order_type: OrderType::Limit,
        qty: 1.0,
        filled_qty: 0.0,
        average_price: 0.0,
        status: OrderStatus::Accepted,
        timestamp: CREATED_AT,
        price: Some(1.08),
        trigger_price: None,
        trail: None,
        trail_percent: None,
    };
    let theirs = OrderStatusReport {
        venue_order_id: "DIWOTHEIRS".into(),
        order_client_id: None,
        side: -1,
        order_type: OrderType::Stop,
        qty: 0.5,
        price: None,
        trigger_price: Some(1.12),
        ..mine.clone()
    };
    assert_eq!(reports, Ok(vec![mine, theirs]));
}
