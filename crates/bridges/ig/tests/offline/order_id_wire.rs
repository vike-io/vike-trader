//! **IG's order-id wire, pinned whole** (plan D's N5″-4, phase 1): every request this bridge builds that carries an
//! order id, as the bytes IG is sent, and every lane that reads an order id back, as the exact events it gives. The
//! client is the real one (`vike_ig::spawn_execution_client`) over `fake_ig` (a hand-written loopback gateway in IG's
//! documented shapes, never IG; its Lightstreamer twin speaks the TLCP lines the demo gateway sent on 2026-10-30), so
//! a change inside the bridge that keeps the wire leaves every golden here as it is.
//!
//! What carries an id of ours: an OPEN's `dealReference` (`vk` and 16 hex digits of the order client id's text), the
//! `GET /confirms/{dealReference}` that asks about it, and the trade id of a confirm's fill that names no `dealId`
//! (`IG-CONFIRM-` and the order client id's text). A cancel and a modify go out by the `dealId` IG gave the
//! order; a close carries no reference at all. What reads one back: a confirm's answer (the order it was asked for),
//! the trade stream's `OPU` of a position opened (routed by the `dealReference` it echoes, a restored order's too) and
//! its `CONFIRMS` of a deletion a cancel taught it. The ids cover every shape an order client id takes: session-numbered
//! (`deadbeef17`), session-tagged (`westVdeadbeef123`), the v2 spellings (`E000000k3x9q2m7d1p4OL`,
//! `abWS00A3k3x9q2mCLTP1R12`) and foreign ones (`manual-1`, `EXT-1`).

use std::time::{Duration, Instant};

use serde_json::json;
use vike_execution::{
    ExecutionClient, Ingest, ORDER_KEY_NOT_IN_TABLE, RestoredOrder, event_channel,
};
use vike_ig::spawn_execution_client;
use vike_model::OrderCancelIntent;
use vike_model::events::{
    CancelCause, Event, FillEvent, LiquiditySide, OrderAccepted, OrderCancelRejected,
    OrderCanceled, OrderFilled, OrderModified, OrderSubmitted, PositionSide, TradeId,
};
use vike_model::orders::client_id::{FOREIGN_SESSION, OrderIdKey, OrderIdSuffix};
use vike_model::{OrderRequest, OrderType, Venue};
use vike_order_sessions::test_support::{key, table};

use crate::fake_ig::{self, FakeIg, Route};

const EURUSD: &str = "CS.D.EURUSD.MINI.IP";
const GBPUSD: &str = "CS.D.GBPUSD.MINI.IP";

/// The MARKET open of `deadbeef17` (BUY 1 EUR/USD Mini), as sent: `POST /positions/otc` v2.
const OPEN_BODY: &str = r#"{"currencyCode":"USD","dealReference":"vkc4db3389ed3051e1","direction":"BUY","epic":"CS.D.EURUSD.MINI.IP","expiry":"-","forceOpen":true,"guaranteedStop":false,"orderType":"MARKET","size":1.0}"#;
/// The close of `manual-1` (SELL 1, `reduce_only`), as sent: `POST /positions/otc` v1 + `_method: DELETE`, no reference.
const CLOSE_BODY: &str = r#"{"direction":"SELL","epic":"CS.D.EURUSD.MINI.IP","expiry":"-","orderType":"MARKET","size":1.0}"#;
/// The STOP of `E000000k3x9q2m7d1p4OL` (SELL 0.5 GBP/USD Mini at 1.265), as sent: `POST /workingorders/otc` v2.
const STOP_BODY: &str = r#"{"currencyCode":"USD","dealReference":"vk945a68f165d61f56","direction":"SELL","epic":"CS.D.GBPUSD.MINI.IP","expiry":"-","guaranteedStop":false,"level":"1.26500","size":0.5,"timeInForce":"GOOD_TILL_CANCELLED","type":"STOP"}"#;
/// Its move to 1.26, as sent: `PUT /workingorders/otc/{dealId}` v2, no id of ours.
const MODIFY_BODY: &str =
    r#"{"goodTillDate":null,"level":"1.26000","timeInForce":"GOOD_TILL_CANCELLED","type":"STOP"}"#;

/// The LIMIT every working-order golden rests (BUY 1 EUR/USD Mini at 1.08), as sent under `reference`.
fn limit_body(reference: &str) -> String {
    format!(
        r#"{{"currencyCode":"USD","dealReference":"{reference}","direction":"BUY","epic":"CS.D.EURUSD.MINI.IP","expiry":"-","guaranteedStop":false,"level":"1.08000","size":1.0,"timeInForce":"GOOD_TILL_CANCELLED","type":"LIMIT"}}"#
    )
}

/// The `OPU` of the position a working order's fill opened (`abWS00A3k3x9q2mCLTP1R12`'s, by the reference it went out
/// under), in the shape of the 2026-10-30 capture.
const OPU_FILLED: &str = r##"U,1,1,#|{"dealReference":"vkb18f1872fbdd12f2","dealId":"DIAAAFILL1","direction":"BUY","epic":"CS.D.EURUSD.MINI.IP","status":"OPEN","dealStatus":"ACCEPTED","level":1.08,"size":1.0,"timestamp":"2026-10-30T19:47:04.546"}|"##;
/// 2026-10-30T19:47:04.546Z, [`OPU_FILLED`]'s timestamp.
const FILLED_AT: i64 = 1_793_389_624_546;
/// The `OPU` of a fill of `deadbeef19`, an order a previous process placed: the reference that process sent.
const OPU_RESTORED: &str = r##"U,1,1,#|{"dealReference":"vkc4db2d89ed3047af","dealId":"DIAAAOLD1","direction":"SELL","epic":"CS.D.EURUSD.MINI.IP","status":"OPEN","dealStatus":"ACCEPTED","level":1.0901,"size":2.0,"timestamp":"2026-10-30T19:47:16.785"}|"##;
/// 2026-10-30T19:47:16.785Z, [`OPU_RESTORED`]'s timestamp.
const RESTORED_FILLED_AT: i64 = 1_793_389_636_785;
/// The `CONFIRMS` of the deletion a cancel asked for under `CANCELSTREAM`.
const CONFIRMS_DELETED: &str = r##"U,1,1,{"dealReference":"CANCELSTREAM","dealId":"DIWOCX","dealStatus":"ACCEPTED","status":"DELETED","reason":"SUCCESS","epic":"CS.D.EURUSD.MINI.IP","direction":"BUY","size":1.0,"level":1.08}|#|#"##;

/// The gateway every golden dials, its ig kept list held: a login naming `stream` as its Lightstreamer endpoint (`""`:
/// the trade stream gives up at once), an epic table that lists USD, then `routes`.
fn gateway(stream: &str, routes: Vec<Route>) -> FakeIg {
    crate::kept_rows::hold();
    let login = Route {
        body: json!({ "currentAccountId": "ACC1", "lightstreamerEndpoint": stream }).to_string(),
        ..fake_ig::login_route()
    };
    let table = Route::ok(
        "GET /markets/",
        json!({ "instrument": { "type": "CURRENCIES", "currencies": [{ "code": "USD" }] } }),
    );
    fake_ig::serve([login, table].into_iter().chain(routes).collect())
}

/// A route answering `body` as it is: the Lightstreamer double speaks text lines, not JSON.
fn text(key: &'static str, status: u16, body: &str) -> Route {
    Route { key, status, body: body.to_string(), headers: &[], delay: Duration::ZERO, after: 0 }
}

/// The trade stream's double: its first `create_session` answers `CONOK` and `lines`, HELD until
/// [`FakeIg::release`] (the test lets the stream speak once what it names is in place); a reconnect is refused, so
/// nothing is heard twice.
fn trade_stream(lines: &[&str]) -> FakeIg {
    let body: String = std::iter::once("CONOK,S1,50000,5000,*")
        .chain(lines.iter().copied())
        .map(|line| format!("{line}\r\n"))
        .collect();
    fake_ig::serve_holding(
        vec![
            text("create_session", 404, "").after(1),
            text("create_session", 200, &body),
            text("control.txt", 200, ""),
        ],
        "create_session",
    )
}

/// A `/confirms` reply ACCEPTING the deal `reference` names (hand-written in IG's documented shape).
fn deal(
    reference: &str,
    deal_id: &str,
    status: &str,
    epic: &str,
    direction: &str,
    size: f64,
    level: f64,
) -> serde_json::Value {
    json!({ "dealStatus": "ACCEPTED", "dealReference": reference, "dealId": deal_id, "status": status,
            "epic": epic, "direction": direction, "size": size, "level": level })
}

/// A `/confirms` reply saying the working order `deal_id` was deleted, under `reference`.
fn deleted(reference: &str, deal_id: &str) -> serde_json::Value {
    json!({ "dealStatus": "ACCEPTED", "status": "DELETED", "dealReference": reference, "dealId": deal_id })
}

/// An order on `epic`'s kept row (its USER name, decision 0290), stamped 42.
fn order(
    order_client_id: &str,
    epic: &str,
    side: i32,
    qty: f64,
    order_type: OrderType,
) -> OrderRequest {
    OrderRequest {
        order_client_id: key(order_client_id),
        venue: Venue::Ig,
        symbol: crate::kept_rows::user_name(epic).into(),
        side,
        qty,
        order_type,
        timestamp: 42,
        ..Default::default()
    }
}

/// The LIMIT of [`limit_body`] for `order_client_id`.
fn limit(order_client_id: &str) -> OrderRequest {
    OrderRequest { price: Some(1.08), ..order(order_client_id, EURUSD, 1, 1.0, OrderType::Limit) }
}

/// A working order the core re-teaches after a restart, resting at IG under `deal_id`.
fn restored(order_client_id: &str, deal_id: &str) -> RestoredOrder {
    RestoredOrder {
        venue_order_id: Some(deal_id.into()),
        ..RestoredOrder::new(key(order_client_id), EURUSD)
    }
}

/// The next `n` venue events the lane carries (fewer when 15 s pass first: the comparison then fails, never a hang).
fn events_until(mut next: impl FnMut() -> Option<Ingest>, n: usize) -> Vec<Event> {
    let (mut seen, deadline) = (Vec::new(), Instant::now() + Duration::from_secs(15));
    while seen.len() < n && Instant::now() < deadline {
        match next() {
            Some(ingest) => seen.extend(ingest.venue_event().cloned()),
            None => std::thread::sleep(Duration::from_millis(5)),
        }
    }
    seen
}

/// Wait (at most 10 s) until `ready` holds.
fn wait_for(ready: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !ready() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Zero the timestamp of `events[at]`, an answer the client stamps when it is HAD (a re-asked confirm, a modify, a
/// streamed cancel), once it is checked to lie between `from` and now: the clock's one field in a golden of the wire.
fn heard_since(events: &mut [Event], at: usize, from: i64) {
    let to = vike_model::now_ms();
    let Some(event) = events.get_mut(at) else { return };
    let ts = match event {
        Event::OrderAccepted(e) => &mut e.timestamp,
        Event::OrderModified(e) => &mut e.timestamp,
        Event::OrderCanceled(e) => &mut e.timestamp,
        other => panic!("{other:?} is no answer stamped when heard"),
    };
    assert!((from..=to).contains(&*ts), "{ts} is outside [{from}, {to}]");
    *ts = 0;
}

/// The requests that carry an order id or a venue id of one, in order, each as its method and path: the deal
/// endpoints and their confirms, never the logins, the account or the market reads.
fn order_requests(ig: &FakeIg) -> Vec<String> {
    ig.served()
        .into_iter()
        .filter(|line| {
            ["/positions/otc", "/workingorders/otc", "/confirms/"].iter().any(|p| line.contains(p))
        })
        .map(|line| line.split(" HTTP/").next().unwrap_or_default().to_string())
        .collect()
}

fn submitted(order_client_id: &str) -> Event {
    Event::OrderSubmitted(OrderSubmitted { order_client_id: key(order_client_id), timestamp: 42 })
}

fn accepted(order_client_id: &str, deal_id: &str, timestamp: i64) -> Event {
    Event::OrderAccepted(OrderAccepted {
        order_client_id: key(order_client_id),
        venue_order_id: Some(deal_id.into()),
        timestamp,
    })
}

/// The dual-publish pair of one execution: the bare fill, then its `OrderFilled` wrap.
fn fill_pair(
    order_client_id: &str,
    trade_id: &str,
    side: i32,
    qty: f64,
    price: f64,
    timestamp: i64,
) -> [Event; 2] {
    let fill = FillEvent {
        trade_id: TradeId::new(trade_id).expect("a trade id"),
        order_client_id: key(order_client_id),
        venue: Venue::Ig,
        symbol: "EURUSD".into(),
        side,
        last_qty: qty,
        last_price: price,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: LiquiditySide::Unknown,
        timestamp,
        mark_price: None,
        position_side: PositionSide::Both,
    };
    [
        Event::Fill(fill.clone()),
        Event::OrderFilled(OrderFilled { order_client_id: key(order_client_id), fill, timestamp }),
    ]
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

/// The refusal of a cancel for an order this process holds no `dealId` for: nothing is sent. The shared door writes
/// its error alone, which renders "no working order for <order>".
fn not_sent(order_client_id: &str) -> Event {
    let why =
        vike_ig::refusals::RefusalIgOrder::NoWorkingOrder { order: order_client_id.to_string() };
    assert_eq!(why.to_string(), format!("no working order for {order_client_id}"));
    Event::OrderCancelRejected(OrderCancelRejected {
        order_client_id: key(order_client_id),
        timestamp: 0,
        error: why.checked_error().map(vike_errors::NestedError::new),
    })
}

/// A MARKET open goes out under its own `dealReference` and is confirmed by it; the close behind it carries none and is
/// confirmed by the reference IG answered, which is also the close fill's trade id.
#[test]
fn a_market_open_carries_its_own_reference_and_its_close_carries_none() {
    let ig = gateway(
        "",
        vec![
            Route::ok("POST /positions/otc", json!({ "dealReference": "CLOSEREF" })).after(1),
            Route::ok("POST /positions/otc", json!({ "dealReference": "vkc4db3389ed3051e1" })),
            Route::ok(
                "GET /confirms/vkc4db3389ed3051e1",
                deal("vkc4db3389ed3051e1", "DIAAAOPEN1", "OPEN", EURUSD, "BUY", 1.0, 1.0855),
            ),
            Route::ok(
                "GET /confirms/CLOSEREF",
                deal("CLOSEREF", "DIAAAOPEN1", "CLOSED", EURUSD, "SELL", 1.0, 1.0862),
            ),
        ],
    );
    let (events, mut rx) = event_channel(64);
    let mut client =
        spawn_execution_client(ig.config(), events, None, table(), crate::fake_ig::unstepped());

    client.submit(&order("deadbeef17", EURUSD, 1, 1.0, OrderType::Market), &table()).unwrap();
    client
        .submit(
            &OrderRequest {
                reduce_only: true,
                ..order("manual-1", EURUSD, -1, 1.0, OrderType::Market)
            },
            &table(),
        )
        .unwrap();
    let got = events_until(|| rx.try_recv().ok(), 8);
    client.detach();

    let mut want = vec![submitted("deadbeef17"), accepted("deadbeef17", "DIAAAOPEN1", 42)];
    want.extend(fill_pair("deadbeef17", "DIAAAOPEN1", 1, 1.0, 1.0855, 42));
    want.extend([submitted("manual-1"), accepted("manual-1", "DIAAAOPEN1", 42)]);
    want.extend(fill_pair("manual-1", "CLOSEREF", -1, 1.0, 1.0862, 42));
    assert_eq!(got, want);
    assert_eq!(
        order_requests(&ig),
        [
            "POST /positions/otc",
            "GET /confirms/vkc4db3389ed3051e1",
            "POST /positions/otc",
            "GET /confirms/CLOSEREF"
        ]
    );
    assert_eq!(ig.raw_bodies_of("POST /positions/otc"), [OPEN_BODY, CLOSE_BODY]);
}

/// A MARKET open whose confirm names no `dealId` is filled under the trade id the client derives from the order client
/// id's text, the one id of ours a fill carries into the journal.
#[test]
fn a_market_fill_without_a_deal_id_is_booked_under_its_order_client_ids_own_trade_id() {
    const REF: &str = "vkb18f1872fbdd12f2";
    let ig = gateway(
        "",
        vec![
            Route::ok("POST /positions/otc", json!({ "dealReference": REF })),
            Route::ok(
                "GET /confirms/vkb18f1872fbdd12f2",
                json!({ "dealStatus": "ACCEPTED", "dealReference": REF, "status": "OPEN",
                        "epic": EURUSD, "direction": "BUY", "size": 1.0, "level": 1.0855 }),
            ),
        ],
    );
    let (events, mut rx) = event_channel(64);
    let mut client =
        spawn_execution_client(ig.config(), events, None, table(), crate::fake_ig::unstepped());

    client
        .submit(&order("abWS00A3k3x9q2mCLTP1R12", EURUSD, 1, 1.0, OrderType::Market), &table())
        .unwrap();
    let got = events_until(|| rx.try_recv().ok(), 4);
    client.detach();

    let mut want = vec![
        submitted("abWS00A3k3x9q2mCLTP1R12"),
        Event::OrderAccepted(OrderAccepted {
            order_client_id: key("abWS00A3k3x9q2mCLTP1R12"),
            venue_order_id: None,
            timestamp: 42,
        }),
    ];
    want.extend(fill_pair(
        "abWS00A3k3x9q2mCLTP1R12",
        "IG-CONFIRM-abWS00A3k3x9q2mCLTP1R12",
        1,
        1.0,
        1.0855,
        42,
    ));
    assert_eq!(got, want);
    assert_eq!(order_requests(&ig), ["POST /positions/otc", "GET /confirms/vkb18f1872fbdd12f2"]);
}

/// A LIMIT whose POST reply was lost is asked about under the reference it was SENT with; the confirm the core asks
/// for later goes by that same reference, and the cancel by the `dealId` the confirm taught.
#[test]
fn a_lost_working_order_is_asked_about_by_its_own_reference_and_cancelled_by_its_deal_id() {
    const REF: &str = "vkc4db2c89ed3045fc";
    let ig = gateway(
        "",
        vec![
            Route::hang_up("POST /workingorders/otc"),
            Route::ok(
                "GET /confirms/vkc4db2c89ed3045fc",
                deal(REF, "DIWOLIMIT", "OPEN", EURUSD, "BUY", 1.0, 1.08),
            ),
            Route::ok(
                "DELETE /workingorders/otc/DIWOLIMIT",
                json!({ "dealReference": "CANCELREF" }),
            ),
            Route::ok("GET /confirms/CANCELREF", deleted("CANCELREF", "DIWOLIMIT")),
        ],
    );
    let (events, mut rx) = event_channel(64);
    let mut client =
        spawn_execution_client(ig.config(), events, None, table(), crate::fake_ig::unstepped());

    client.submit(&limit("deadbeef18"), &table()).unwrap();
    let mut got = events_until(|| rx.try_recv().ok(), 2);
    let asked = vike_model::now_ms();
    client.confirm(key("deadbeef18"), &table()).unwrap();
    got.extend(events_until(|| rx.try_recv().ok(), 1));
    heard_since(&mut got, 2, asked);
    client.cancel(key("deadbeef18"), &table(), OrderCancelIntent::Unspecified).unwrap();
    got.extend(events_until(|| rx.try_recv().ok(), 1));
    client.detach();

    assert_eq!(
        got,
        [
            submitted("deadbeef18"),
            accepted("deadbeef18", "DIWOLIMIT", 42),
            accepted("deadbeef18", "DIWOLIMIT", 0),
            canceled("deadbeef18", CancelCause::Acked),
        ]
    );
    assert_eq!(
        order_requests(&ig),
        [
            "POST /workingorders/otc",
            "GET /confirms/vkc4db2c89ed3045fc",
            "GET /confirms/vkc4db2c89ed3045fc",
            "DELETE /workingorders/otc/DIWOLIMIT",
            "GET /confirms/CANCELREF"
        ]
    );
    assert_eq!(ig.raw_bodies_of("POST /workingorders/otc"), [limit_body(REF)]);
}

/// A STOP whose POST is answered with no reference is confirmed by the one it was sent with; its modify goes out by
/// the `dealId`, and the modify's own reference confirms it.
#[test]
fn a_stop_answered_without_a_reference_is_confirmed_by_its_own_and_modified_by_its_deal_id() {
    let ig = gateway(
        "",
        vec![
            Route::ok("POST /workingorders/otc", json!({})),
            Route::ok(
                "GET /confirms/vk945a68f165d61f56",
                deal("vk945a68f165d61f56", "DIWOSTOP", "OPEN", GBPUSD, "SELL", 0.5, 1.265),
            ),
            Route::ok("PUT /workingorders/otc/DIWOSTOP", json!({ "dealReference": "MODREF" })),
            Route::ok(
                "GET /confirms/MODREF",
                json!({ "dealStatus": "ACCEPTED", "status": "AMENDED", "dealReference": "MODREF",
                        "dealId": "DIWOSTOP" }),
            ),
        ],
    );
    let (events, mut rx) = event_channel(64);
    let mut client =
        spawn_execution_client(ig.config(), events, None, table(), crate::fake_ig::unstepped());
    let stop = OrderRequest {
        trigger_price: Some(1.265),
        ..order("E000000k3x9q2m7d1p4OL", GBPUSD, -1, 0.5, OrderType::Stop)
    };

    client.submit(&stop, &table()).unwrap();
    let mut got = events_until(|| rx.try_recv().ok(), 2);
    let asked = vike_model::now_ms();
    client.modify(&stop, &table(), None, Some(1.26)).unwrap();
    got.extend(events_until(|| rx.try_recv().ok(), 1));
    heard_since(&mut got, 2, asked);
    client.detach();

    let modified = Event::OrderModified(OrderModified {
        order_client_id: key("E000000k3x9q2m7d1p4OL"),
        venue_order_id: Some("DIWOSTOP".into()),
        new_qty: None,
        new_price: Some(1.26),
        new_trigger_price: None,
        timestamp: 0,
    });
    assert_eq!(
        got,
        [
            submitted("E000000k3x9q2m7d1p4OL"),
            accepted("E000000k3x9q2m7d1p4OL", "DIWOSTOP", 42),
            modified
        ]
    );
    assert_eq!(
        order_requests(&ig),
        [
            "POST /workingorders/otc",
            "GET /confirms/vk945a68f165d61f56",
            "PUT /workingorders/otc/DIWOSTOP",
            "GET /confirms/MODREF"
        ]
    );
    assert_eq!(ig.raw_bodies_of("POST /workingorders/otc"), [STOP_BODY]);
    assert_eq!(ig.raw_bodies_of("PUT /workingorders/otc/"), [MODIFY_BODY]);
}

/// An order a previous process placed is cancelled by the `dealId` the core re-teaches; an id no order of this process
/// holds a `dealId` for is refused unsent.
#[test]
fn a_restored_order_is_cancelled_by_its_deal_id_and_a_foreign_id_is_refused_unsent() {
    let ig = gateway(
        "",
        vec![
            Route::ok("DELETE /workingorders/otc/DIWOOLD", json!({ "dealReference": "CANCELOLD" })),
            Route::ok("GET /confirms/CANCELOLD", deleted("CANCELOLD", "DIWOOLD")),
        ],
    );
    let (events, mut rx) = event_channel(64);
    let mut client =
        spawn_execution_client(ig.config(), events, None, table(), crate::fake_ig::unstepped());

    client.adopt_restored(&[restored("deadbeef19", "DIWOOLD")], &table());
    client.cancel(key("deadbeef19"), &table(), OrderCancelIntent::Unspecified).unwrap();
    client.cancel(key("EXT-1"), &table(), OrderCancelIntent::Unspecified).unwrap();
    let got = events_until(|| rx.try_recv().ok(), 2);
    client.detach();

    assert_eq!(got, [canceled("deadbeef19", CancelCause::Acked), not_sent("EXT-1")]);
    assert_eq!(
        order_requests(&ig),
        ["DELETE /workingorders/otc/DIWOOLD", "GET /confirms/CANCELOLD"]
    );
}

/// The trade stream routes a position's `OPU` to the order whose reference it echoes: a working order of this process,
/// and one a previous process placed, by the reference the re-teaching derives from its order client id.
#[test]
fn the_streams_fills_reach_the_orders_their_references_name() {
    const REF: &str = "vkb18f1872fbdd12f2";
    let ls = trade_stream(&[OPU_FILLED, OPU_RESTORED]);
    let ig = gateway(
        &ls.config().rest_base,
        vec![
            Route::ok("POST /workingorders/otc", json!({ "dealReference": REF })),
            Route::ok(
                "GET /confirms/vkb18f1872fbdd12f2",
                deal(REF, "DIWOSTREAM", "OPEN", EURUSD, "BUY", 1.0, 1.08),
            ),
        ],
    );
    let (events, mut rx) = event_channel(64);
    let mut client =
        spawn_execution_client(ig.config(), events, None, table(), crate::fake_ig::unstepped());

    client.adopt_restored(&[restored("deadbeef19", "DIWOOLD")], &table());
    client.submit(&limit("abWS00A3k3x9q2mCLTP1R12"), &table()).unwrap();
    let mut got = events_until(|| rx.try_recv().ok(), 2);
    ls.release();
    got.extend(events_until(|| rx.try_recv().ok(), 4));
    client.detach();

    let mut want = vec![
        submitted("abWS00A3k3x9q2mCLTP1R12"),
        accepted("abWS00A3k3x9q2mCLTP1R12", "DIWOSTREAM", 42),
    ];
    want.extend(fill_pair("abWS00A3k3x9q2mCLTP1R12", "DIAAAFILL1", 1, 1.0, 1.08, FILLED_AT));
    want.extend(fill_pair("deadbeef19", "DIAAAOLD1", -1, 2.0, 1.0901, RESTORED_FILLED_AT));
    assert_eq!(got, want);
    assert_eq!(
        order_requests(&ig),
        ["POST /workingorders/otc", "GET /confirms/vkb18f1872fbdd12f2"]
    );
    assert_eq!(ig.raw_bodies_of("POST /workingorders/otc"), [limit_body(REF)]);
}

/// A cancel's deletion the trade stream confirms before the cancel's own `/confirms` does ends the order once, in IG's
/// words, under the order the cancel's reference was taught for; the ladder that never answers adds nothing.
#[test]
fn a_cancel_the_stream_confirms_first_ends_its_order_once() {
    const REF: &str = "vk8fc1331c6c1ec44c";
    let ls = trade_stream(&[CONFIRMS_DELETED]);
    let ig = gateway(
        &ls.config().rest_base,
        vec![
            Route::ok("POST /workingorders/otc", json!({ "dealReference": REF })),
            Route::ok(
                "GET /confirms/vk8fc1331c6c1ec44c",
                deal(REF, "DIWOCX", "OPEN", EURUSD, "BUY", 1.0, 1.08),
            ),
            Route::ok(
                "DELETE /workingorders/otc/DIWOCX",
                json!({ "dealReference": "CANCELSTREAM" }),
            ),
        ],
    );
    let (events, mut rx) = event_channel(64);
    let mut client =
        spawn_execution_client(ig.config(), events, None, table(), crate::fake_ig::unstepped());

    client.submit(&limit("westVdeadbeef123"), &table()).unwrap();
    let mut got = events_until(|| rx.try_recv().ok(), 2);
    let asked = vike_model::now_ms();
    client.cancel(key("westVdeadbeef123"), &table(), OrderCancelIntent::Unspecified).unwrap();
    // the cancel's reference is taught to the stream before its ladder asks: the stream speaks once the ladder has
    wait_for(|| ig.count("GET /confirms/CANCELSTREAM") > 0);
    ls.release();
    // queued behind the ladder: its refusal says the cancel ended, with nothing more to say
    client.cancel(key("manual-1"), &table(), OrderCancelIntent::Unspecified).unwrap();
    got.extend(events_until(|| rx.try_recv().ok(), 2));
    heard_since(&mut got, 2, asked);
    client.detach();

    assert_eq!(
        got,
        [
            submitted("westVdeadbeef123"),
            accepted("westVdeadbeef123", "DIWOCX", 42),
            canceled("westVdeadbeef123", CancelCause::VenueUnknown),
            not_sent("manual-1"),
        ]
    );
    let mut asked_after = vec![
        "POST /workingorders/otc".to_string(),
        "GET /confirms/vk8fc1331c6c1ec44c".to_string(),
        "DELETE /workingorders/otc/DIWOCX".to_string(),
    ];
    asked_after.extend(std::iter::repeat_n("GET /confirms/CANCELSTREAM".to_string(), 7));
    assert_eq!(order_requests(&ig), asked_after);
    assert_eq!(ig.raw_bodies_of("POST /workingorders/otc"), [limit_body(REF)]);
}

/// **A key this process's table did not give is refused at every door and IG is asked nothing**: the submit, the cancel,
/// the modify and the confirm each answer [`ORDER_KEY_NOT_IN_TABLE`] and queue nothing, so the first thing the lane
/// carries is the answer to a cancel sent behind them. Its terminal `OrderRejected` (a submit) or non-terminal advisory
/// (a cancel, a modify) is the gatewayhub's to publish (`crates/vike-gatewayhub/src/trade/dispatch.rs`'s `key_refused`).
#[test]
fn a_foreign_key_is_refused_at_the_door_and_ig_is_asked_nothing() {
    let ig = gateway("", Vec::new());
    let (events, mut rx) = event_channel(64);
    let mut client =
        spawn_execution_client(ig.config(), events, None, table(), crate::fake_ig::unstepped());
    // A foreign id's number far past any one numbered: it renders empty in the table.
    let stranger = OrderIdKey::from_numbers(FOREIGN_SESSION, 1_000_000, OrderIdSuffix::NONE)
        .expect("a foreign key carries no suffix");
    let order = OrderRequest { order_client_id: stranger, ..limit("deadbeef18") };

    let refused = [
        client.submit(&order, &table()),
        client.cancel(stranger, &table(), OrderCancelIntent::Unspecified),
        client.modify(&order, &table(), None, Some(1.07)),
        client.confirm(stranger, &table()),
    ];
    client.cancel(key("EXT-1"), &table(), OrderCancelIntent::Unspecified).unwrap();
    let mut got = events_until(|| rx.try_recv().ok(), 1);
    client.detach();
    got.extend(std::iter::from_fn(|| rx.try_recv().ok()).filter_map(|i| i.venue_event().cloned()));

    assert_eq!(refused, [Err(ORDER_KEY_NOT_IN_TABLE); 4]);
    assert_eq!(got, [not_sent("EXT-1")]);
    assert!(order_requests(&ig).is_empty(), "{:?}", ig.served());
}
