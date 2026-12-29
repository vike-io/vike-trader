//! **The order-id goldens: what the venue sees and what its answers become, byte for byte** (plan D's N5″-4).
//!
//! An order id leaves this bridge as text in three places of a protobuf frame: a new order's `clientOrderId` and
//! `label`, and the envelope `clientMsgId` of every order request (a modify's as `amend:<id>`); cancels, modifies
//! and closes name the order by the venue's `orderId` or `positionId`, which an accept, a connect seed or a reconnect
//! taught. It comes back in the execution events (`clientOrderId`, else `label`), in the refusals (the echoed
//! envelope, or an `orderId` the bridge knows) and in the reconcile answers.
//!
//! Each test drives a [`WireRig`] (the client over a fake venue that keeps every frame it is written and answers
//! only what the test sends) and pins the WHOLE frames of one request type as hex (length prefix, envelope,
//! payload) and every event on the ingest lane as its `Debug` text, a timestamp the bridge took from its own clock
//! shown as `<now>`. Every order id the bridge writes or parses here is in a pin. A change in how the bridge holds
//! an order id must leave every pin as it is; a test that misses prints each moved pin as a paste-ready `const`.
//!
//! The new-order, modify, cancel and close goldens run a second time beside market data held on the order socket
//! ([`WireRig::start_beside_data`]): the pin of ctrader's order flow under every move of its market data.
//!
//! The reconcile CLIENT's parsers (`vike_ctrader::reconcile`) are pinned field by field in
//! `crates/bridges/ctrader/tests/offline/reconcile_client_parse.rs`.

use prost::Message;
use vike_ctrader::test_support::{WireRig, market};
use vike_ctrader::transport::proto::{
    ProtoOaDeal, ProtoOaDealStatus, ProtoOaErrorRes, ProtoOaExecutionEvent, ProtoOaExecutionType,
    ProtoOaOrder, ProtoOaOrderErrorEvent, ProtoOaOrderStatus, ProtoOaOrderType, ProtoOaPosition,
    ProtoOaPositionStatus, ProtoOaReconcileRes, ProtoOaTradeData, ProtoOaTradeSide, pt,
};
use vike_model::events::Event;
use vike_model::{OrderRequest, OrderType};

/// One of our v2 ids: a strategy's (`S`) close-long stop, strategy `00A3`, account `07`.
const V2_A: &str = "S00A307k3x9q2m7d1p4CLSL";
/// Another v2 id, strategy `00C1`.
const V2_B: &str = "S00C10Hp0o9i8u7y6t5CLSL";
/// One of our ids minted before v2 (session hex, then the sequence).
const V1: &str = "deadbeef17";

const CTID: i64 = 99;
/// A timestamp at or past this is the bridge's own clock (`now_ms`); every timestamp a test writes is far below.
const NOW_FLOOR_MS: i64 = 1_600_000_000_000;

// ── The rig, the orders, the venue's words ──────────────────────────────────────────────────────

fn rig(book: ProtoOaReconcileRes) -> WireRig {
    WireRig::start(book, &std::env::temp_dir(), module_path!())
}

/// [`rig`] with EURUSD's quotes and one-minute bars held on the order socket ([`WireRig::start_beside_data`]).
fn rig_beside_data(book: ProtoOaReconcileRes) -> WireRig {
    WireRig::start_beside_data(book, &std::env::temp_dir(), module_path!())
}

/// What the venue's reconciles answer: these open positions and pending orders of account [`CTID`].
fn book(position: Vec<ProtoOaPosition>, order: Vec<ProtoOaOrder>) -> ProtoOaReconcileRes {
    ProtoOaReconcileRes { ctid_trader_account_id: CTID, position, order, ..Default::default() }
}

/// An open EURUSD long of `volume` centi-units, opened at `opened` (the FIFO order of a reduce).
fn long(position_id: i64, volume: i64, opened: i64) -> ProtoOaPosition {
    ProtoOaPosition {
        position_id,
        trade_data: ProtoOaTradeData {
            symbol_id: 1,
            volume,
            trade_side: ProtoOaTradeSide::Buy as i32,
            open_timestamp: Some(opened),
            ..Default::default()
        },
        position_status: ProtoOaPositionStatus::PositionStatusOpen as i32,
        swap: 0,
        ..Default::default()
    }
}

/// The position ref a close leaves behind: CREATED with volume 0, as the venue reports it (measured 2026-10-26).
fn gone(position_id: i64) -> ProtoOaPosition {
    ProtoOaPosition {
        position_status: ProtoOaPositionStatus::PositionStatusCreated as i32,
        ..long(position_id, 0, 1_000)
    }
}

/// A EURUSD order of ours in `qty` units.
fn order(order_client_id: &str, side: i32, qty: f64, order_type: OrderType) -> OrderRequest {
    OrderRequest { order_type, ..market(order_client_id, side, qty) }
}

fn limit(order_client_id: &str) -> OrderRequest {
    OrderRequest { price: Some(1.1), ..order(order_client_id, 1, 1000.0, OrderType::Limit) }
}

/// A reduce-only stop SELL of `qty` units: an exit of a long.
fn exit_stop(order_client_id: &str, qty: f64) -> OrderRequest {
    OrderRequest {
        trigger_price: Some(1.05),
        reduce_only: true,
        ..order(order_client_id, -1, qty, OrderType::Stop)
    }
}

/// The venue's view of a resting EURUSD limit BUY of 1,000 units: `orderId`, then the two id fields, last updated at
/// `at` (a small number, so its `Debug` text stays as written).
fn venue_order(
    order_id: i64,
    client_order_id: Option<&str>,
    label: Option<&str>,
    at: i64,
) -> ProtoOaOrder {
    ProtoOaOrder {
        order_id,
        trade_data: ProtoOaTradeData {
            symbol_id: 1,
            volume: 100_000,
            trade_side: ProtoOaTradeSide::Buy as i32,
            label: label.map(str::to_owned),
            ..Default::default()
        },
        order_type: ProtoOaOrderType::Limit as i32,
        order_status: ProtoOaOrderStatus::OrderStatusAccepted as i32,
        client_order_id: client_order_id.map(str::to_owned),
        limit_price: Some(1.1),
        utc_last_update_timestamp: Some(at),
        ..Default::default()
    }
}

/// [`venue_order`] as a stop SELL bound to `position_id`: an exit resting on a long.
fn venue_exit(order_id: i64, id: &str, position_id: i64, at: i64) -> ProtoOaOrder {
    let mut order = venue_order(order_id, Some(id), Some(id), at);
    order.order_type = ProtoOaOrderType::Stop as i32;
    order.trade_data.trade_side = ProtoOaTradeSide::Sell as i32;
    order.limit_price = None;
    order.stop_price = Some(1.05);
    order.position_id = Some(position_id);
    order
}

/// The market SELL that closed `position_id` (a hand close, a close by position): no id of ours on it.
fn closing_order(order_id: i64, position_id: i64, volume: i64) -> ProtoOaOrder {
    ProtoOaOrder {
        order_id,
        trade_data: ProtoOaTradeData {
            symbol_id: 1,
            volume,
            trade_side: ProtoOaTradeSide::Sell as i32,
            ..Default::default()
        },
        order_type: ProtoOaOrderType::Market as i32,
        order_status: ProtoOaOrderStatus::OrderStatusFilled as i32,
        position_id: Some(position_id),
        closing_order: Some(true),
        ..Default::default()
    }
}

/// A deal of `order_id` filling `volume` centi-units at 1.1 at `at`, the commission 0.03 the venue writes as `-3`.
fn deal(deal_id: i64, order_id: i64, volume: i64, side: ProtoOaTradeSide, at: i64) -> ProtoOaDeal {
    ProtoOaDeal {
        deal_id,
        order_id,
        volume,
        filled_volume: volume,
        symbol_id: 1,
        create_timestamp: at,
        execution_timestamp: at,
        execution_price: Some(1.1),
        trade_side: side as i32,
        deal_status: ProtoOaDealStatus::Filled as i32,
        commission: Some(-3),
        money_digits: Some(2),
        ..Default::default()
    }
}

fn execution(
    kind: ProtoOaExecutionType,
    order: ProtoOaOrder,
    deal: Option<ProtoOaDeal>,
    position: Option<ProtoOaPosition>,
) -> Vec<u8> {
    ProtoOaExecutionEvent {
        ctid_trader_account_id: CTID,
        execution_type: kind as i32,
        order: Some(order),
        deal,
        position,
        ..Default::default()
    }
    .encode_to_vec()
}

/// [`execution`] of `kind` with `error_code`, no deal, no position.
fn execution_coded(kind: ProtoOaExecutionType, order: ProtoOaOrder, error_code: &str) -> Vec<u8> {
    ProtoOaExecutionEvent {
        ctid_trader_account_id: CTID,
        execution_type: kind as i32,
        order: Some(order),
        error_code: Some(error_code.to_owned()),
        ..Default::default()
    }
    .encode_to_vec()
}

fn error_res(error_code: &str, description: &str) -> Vec<u8> {
    ProtoOaErrorRes {
        ctid_trader_account_id: Some(CTID),
        error_code: error_code.to_owned(),
        description: Some(description.to_owned()),
        ..Default::default()
    }
    .encode_to_vec()
}

fn order_error(error_code: &str, order_id: Option<i64>, description: &str) -> Vec<u8> {
    ProtoOaOrderErrorEvent {
        ctid_trader_account_id: CTID,
        error_code: error_code.to_owned(),
        order_id,
        description: Some(description.to_owned()),
        ..Default::default()
    }
    .encode_to_vec()
}

// ── The pins ───────────────────────────────────────────────────────────────────────────────────

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// An event's `Debug` text, each timestamp the bridge read off its own clock shown as `<now>`.
fn shown(event: &Event) -> String {
    const FIELD: &str = "timestamp: ";
    let mut text = format!("{event:?}");
    // The order's key prints as the text it stands for (the rig keys in the process's test table).
    if let Some(key) = event.order_client_id() {
        let order_client_id = vike_order_sessions::test_support::table().render(*key);
        text = text.replace(&format!("{key:?}"), &format!("{order_client_id:?}"));
    }
    let mut out = String::new();
    let mut rest = text.as_str();
    while let Some(at) = rest.find(FIELD) {
        let (head, tail) = rest.split_at(at + FIELD.len());
        out.push_str(head);
        let digits = tail.bytes().take_while(u8::is_ascii_digit).count();
        let clock = tail[..digits].parse::<i64>().is_ok_and(|ms| ms >= NOW_FLOOR_MS);
        out.push_str(if clock { "<now>" } else { &tail[..digits] });
        rest = &tail[digits..];
    }
    out.push_str(rest);
    out
}

/// Every pin of one test; [`Pins::done`] fails it with each pin that moved, printed as the `const` it now is.
#[derive(Default)]
struct Pins(Vec<String>);

impl Pins {
    fn frames(&mut self, name: &str, frames: &[Vec<u8>], golden: &[&str]) {
        self.check(name, frames.iter().map(|f| hex(f)).collect(), golden);
    }

    fn events(&mut self, name: &str, events: &[Event], golden: &[&str]) {
        self.check(name, events.iter().map(shown).collect(), golden);
    }

    fn check(&mut self, name: &str, actual: Vec<String>, golden: &[&str]) {
        if actual != golden {
            let lines: String = actual.iter().map(|l| format!("    r#\"{l}\"#,\n")).collect();
            self.0.push(format!("const {name}: &[&str] = &[\n{lines}];"));
        }
    }

    fn done(self) {
        assert!(self.0.is_empty(), "order-id goldens moved:\n{}", self.0.join("\n"));
    }
}

// ── Render: a new order ────────────────────────────────────────────────────────────────────────

const NEW_ORDERS: &[&str] = &[
    r#"0000005e08ba101240106318012001280130a08d06820117533030413330376b33783971326d3764317034434c534c920117533030413330376b33783971326d3764317034434c534c1a17533030413330376b33783971326d3764317034434c534c"#,
    r#"0000003d08ba10122d106318012002280230c09a0c39333333333333f33f8201094d794c696d69742d319201094d794c696d69742d311a094d794c696d69742d31"#,
    r#"0000004008ba10122f106318012003280130d0860341cdccccccccccf43f82010a6465616462656566313792010a646561646265656631371a0a64656164626565663137"#,
    r#"0000006908ba10124b106318012006280130a08d06419a9999999999f13f78148201175330304331304870306f396938753779367435434c534c9201175330304331304870306f396938753779367435434c534c1a175330304331304870306f396938753779367435434c534c"#,
];
const NEW_ORDERS_SUBMITTED: &[&str] = &[
    r#"OrderSubmitted(OrderSubmitted { order_client_id: "S00A307k3x9q2m7d1p4CLSL", timestamp: <now> })"#,
    r#"OrderSubmitted(OrderSubmitted { order_client_id: "MyLimit-1", timestamp: <now> })"#,
    r#"OrderSubmitted(OrderSubmitted { order_client_id: "deadbeef17", timestamp: <now> })"#,
    r#"OrderSubmitted(OrderSubmitted { order_client_id: "S00C10Hp0o9i8u7y6t5CLSL", timestamp: <now> })"#,
];

/// Market, limit, stop and stop-limit: the id is the `clientOrderId`, the `label` and the envelope, whatever its
/// shape (a v2 id, an id minted before v2, a name).
#[test]
fn a_new_order_carries_its_id_as_client_order_id_label_and_envelope() {
    new_orders_carry_their_ids(&mut rig(book(vec![], vec![])));
}

fn new_orders_carry_their_ids(rig: &mut WireRig) {
    rig.submit(&market(V2_A, 1, 1000.0));
    rig.submit(&OrderRequest {
        price: Some(1.2),
        ..order("MyLimit-1", -1, 2000.0, OrderType::Limit)
    });
    rig.submit(&OrderRequest { trigger_price: Some(1.3), ..order(V1, 1, 500.0, OrderType::Stop) });
    rig.submit(&OrderRequest {
        trigger_price: Some(1.1),
        price: Some(1.1002),
        ..order(V2_B, 1, 1000.0, OrderType::StopLimit)
    });

    let mut pins = Pins::default();
    pins.frames("NEW_ORDERS", &rig.venue.frames_of(pt::NEW_ORDER_REQ, 4), NEW_ORDERS);
    pins.events("NEW_ORDERS_SUBMITTED", &rig.events(4), NEW_ORDERS_SUBMITTED);
    pins.done();
}

// ── Render: cancel and modify of an accepted order ─────────────────────────────────────────────

const ACCEPTED: &[&str] = &[
    r#"OrderSubmitted(OrderSubmitted { order_client_id: "S00A307k3x9q2m7d1p4CLSL", timestamp: <now> })"#,
    r#"OrderAccepted(OrderAccepted { order_client_id: "S00A307k3x9q2m7d1p4CLSL", venue_order_id: Some("5001"), timestamp: 1001 })"#,
];
const AMEND: &[&str] = &[
    r#"0000003608bd101212106318892720c09a0c29ef38454772f9f13f1a1d616d656e643a533030413330376b33783971326d3764317034434c534c"#,
];
const CANCEL: &[&str] =
    &[r#"0000002308bc10120510631889271a17533030413330376b33783971326d3764317034434c534c"#];

/// The accept teaches the venue's `orderId`; the cancel's body names it, its envelope the id; the modify's envelope
/// is `amend:<id>`.
#[test]
fn a_cancel_and_a_modify_name_the_order_by_the_venue_id_its_accept_taught() {
    a_cancel_and_a_modify_name_the_venue_id(&mut rig(book(vec![], vec![])));
}

fn a_cancel_and_a_modify_name_the_venue_id(rig: &mut WireRig) {
    let resting = limit(V2_A);
    rig.submit(&resting);
    rig.venue.frames_of(pt::NEW_ORDER_REQ, 1);
    let accepted = venue_order(5001, Some(V2_A), Some(V2_A), 1_001);
    rig.venue.send(
        pt::EXECUTION_EVENT,
        &execution(ProtoOaExecutionType::OrderAccepted, accepted, None, None),
        V2_A,
    );

    let mut pins = Pins::default();
    pins.events("ACCEPTED", &rig.events(2), ACCEPTED);
    rig.modify(&resting, Some(2000.0), Some(1.1234));
    pins.frames("AMEND", &rig.venue.frames_of(pt::AMEND_ORDER_REQ, 1), AMEND);
    rig.cancel(V2_A);
    pins.frames("CANCEL", &rig.venue.frames_of(pt::CANCEL_ORDER_REQ, 1), CANCEL);
    pins.done();
}

// ── Parse: the execution events ────────────────────────────────────────────────────────────────

const LIFECYCLE: &[&str] = &[
    r#"OrderSubmitted(OrderSubmitted { order_client_id: "S00A307k3x9q2m7d1p4CLSL", timestamp: <now> })"#,
    r#"OrderSubmitted(OrderSubmitted { order_client_id: "MyLimit-3", timestamp: <now> })"#,
    r#"OrderSubmitted(OrderSubmitted { order_client_id: "deadbeef17", timestamp: <now> })"#,
    r#"OrderSubmitted(OrderSubmitted { order_client_id: "S00C10Hp0o9i8u7y6t5CLSL", timestamp: <now> })"#,
    r#"OrderAccepted(OrderAccepted { order_client_id: "S00A307k3x9q2m7d1p4CLSL", venue_order_id: Some("5001"), timestamp: 2001 })"#,
    r#"Fill(FillEvent { trade_id: TradeId("9001"), order_client_id: "S00A307k3x9q2m7d1p4CLSL", venue: "ctrader", symbol: "EURUSD", side: 1, last_qty: 400.0, last_price: 1.1, commission: 0.03, commission_asset: None, liquidity_side: Unknown, timestamp: 2002, mark_price: None, position_side: Both })"#,
    r#"OrderPartiallyFilled(OrderPartiallyFilled { order_client_id: "S00A307k3x9q2m7d1p4CLSL", fill: FillEvent { trade_id: TradeId("9001"), order_client_id: "S00A307k3x9q2m7d1p4CLSL", venue: "ctrader", symbol: "EURUSD", side: 1, last_qty: 400.0, last_price: 1.1, commission: 0.03, commission_asset: None, liquidity_side: Unknown, timestamp: 2002, mark_price: None, position_side: Both }, timestamp: 2002 })"#,
    r#"Fill(FillEvent { trade_id: TradeId("9002"), order_client_id: "S00A307k3x9q2m7d1p4CLSL", venue: "ctrader", symbol: "EURUSD", side: 1, last_qty: 600.0, last_price: 1.1, commission: 0.03, commission_asset: None, liquidity_side: Unknown, timestamp: 2003, mark_price: None, position_side: Both })"#,
    r#"OrderFilled(OrderFilled { order_client_id: "S00A307k3x9q2m7d1p4CLSL", fill: FillEvent { trade_id: TradeId("9002"), order_client_id: "S00A307k3x9q2m7d1p4CLSL", venue: "ctrader", symbol: "EURUSD", side: 1, last_qty: 600.0, last_price: 1.1, commission: 0.03, commission_asset: None, liquidity_side: Unknown, timestamp: 2003, mark_price: None, position_side: Both }, timestamp: 2003 })"#,
    r#"OrderAccepted(OrderAccepted { order_client_id: "MyLimit-3", venue_order_id: Some("5002"), timestamp: 2004 })"#,
    r#"OrderModified(OrderModified { order_client_id: "MyLimit-3", venue_order_id: Some("5002"), new_qty: Some(800.0), new_price: Some(1.21), new_trigger_price: None, timestamp: 2005 })"#,
    r#"OrderCancelRejected(OrderCancelRejected { order_client_id: "MyLimit-3", timestamp: 2006, error: Some(ErrorCode { id: ErrorId(12023209258547266725), params: [Text("TRADING_NOT_ALLOWED")] }) })"#,
    r#"OrderCanceled(OrderCanceled { order_client_id: "MyLimit-3", timestamp: 2007, error: None, cause: Venue, filled_qty: None })"#,
    r#"OrderAccepted(OrderAccepted { order_client_id: "deadbeef17", venue_order_id: Some("5003"), timestamp: 2008 })"#,
    r#"OrderExpired(OrderExpired { order_client_id: "deadbeef17", timestamp: 2009 })"#,
    r#"OrderRejected(OrderRejected { order_client_id: "S00C10Hp0o9i8u7y6t5CLSL", timestamp: 2010, cause: None, error: Some(ErrorCode { id: ErrorId(12023209258547266725), params: [Text("NOT_ENOUGH_MONEY")] }) })"#,
    r#"OrderAccepted(OrderAccepted { order_client_id: "", venue_order_id: Some("5005"), timestamp: 2011 })"#,
];

/// Every execution type that names an order, the id read off `clientOrderId`, else off `label`, else none: accepted,
/// partly and wholly filled (the bare fill first), replaced, cancel refused, cancelled, expired, rejected.
#[test]
fn every_execution_event_names_its_order_by_client_order_id_else_label() {
    let mut rig = rig(book(vec![], vec![]));
    rig.submit(&limit(V2_A));
    rig.submit(&OrderRequest {
        price: Some(1.2),
        ..order("MyLimit-3", -1, 500.0, OrderType::Limit)
    });
    rig.submit(&OrderRequest { trigger_price: Some(1.3), ..order(V1, 1, 1000.0, OrderType::Stop) });
    rig.submit(&limit(V2_B));
    rig.venue.frames_of(pt::NEW_ORDER_REQ, 4);

    use ProtoOaExecutionType as X;
    let both = |order_id, at| venue_order(order_id, Some(V2_A), Some(V2_A), at);
    let label_only = |at| {
        let mut order = venue_order(5002, None, Some("MyLimit-3"), at);
        order.trade_data.trade_side = ProtoOaTradeSide::Sell as i32;
        order.trade_data.volume = 50_000;
        order.limit_price = Some(1.2);
        order
    };
    let id_only = |at| {
        let mut order = venue_order(5003, Some(V1), None, at);
        order.order_type = ProtoOaOrderType::Stop as i32;
        order.limit_price = None;
        order.stop_price = Some(1.3);
        order
    };
    let send = |rig: &WireRig, body: Vec<u8>, envelope: &str| {
        rig.venue.send(pt::EXECUTION_EVENT, &body, envelope);
    };

    send(&rig, execution(X::OrderAccepted, both(5001, 2_001), None, None), V2_A);
    let partial = deal(9001, 5001, 40_000, ProtoOaTradeSide::Buy, 2_002);
    send(&rig, execution(X::OrderPartialFill, both(5001, 2_002), Some(partial), None), V2_A);
    let mut filled = both(5001, 2_003);
    filled.order_status = ProtoOaOrderStatus::OrderStatusFilled as i32;
    let rest = deal(9002, 5001, 60_000, ProtoOaTradeSide::Buy, 2_003);
    send(&rig, execution(X::OrderFilled, filled, Some(rest), None), V2_A);

    send(&rig, execution(X::OrderAccepted, label_only(2_004), None, None), "MyLimit-3");
    let mut replaced = label_only(2_005);
    replaced.trade_data.volume = 80_000;
    replaced.limit_price = Some(1.21);
    send(&rig, execution(X::OrderReplaced, replaced, None, None), "amend:MyLimit-3");
    let refused = execution_coded(X::OrderCancelRejected, label_only(2_006), "TRADING_NOT_ALLOWED");
    rig.venue.send(pt::EXECUTION_EVENT, &refused, "MyLimit-3");
    let mut cancelled = label_only(2_007);
    cancelled.order_status = ProtoOaOrderStatus::OrderStatusCancelled as i32;
    send(&rig, execution(X::OrderCancelled, cancelled, None, None), "MyLimit-3");

    send(&rig, execution(X::OrderAccepted, id_only(2_008), None, None), V1);
    let mut expired = id_only(2_009);
    expired.order_status = ProtoOaOrderStatus::OrderStatusExpired as i32;
    send(&rig, execution(X::OrderExpired, expired, None, None), V1);

    let mut rejected = venue_order(5004, Some(V2_B), Some(V2_B), 2_010);
    rejected.order_status = ProtoOaOrderStatus::OrderStatusRejected as i32;
    let rejected = execution_coded(X::OrderRejected, rejected, "NOT_ENOUGH_MONEY");
    rig.venue.send(pt::EXECUTION_EVENT, &rejected, V2_B);

    // An order that names no id at all (placed by hand, no label).
    send(&rig, execution(X::OrderAccepted, venue_order(5005, None, None, 2_011), None, None), "");

    let mut pins = Pins::default();
    pins.events("LIFECYCLE", &rig.events(17), LIFECYCLE);
    pins.done();
}

// ── Parse: the refusals ────────────────────────────────────────────────────────────────────────

const REFUSED_SUBMITS: &[&str] = &[
    r#"OrderSubmitted(OrderSubmitted { order_client_id: "S00C10Hp0o9i8u7y6t5CLSL", timestamp: <now> })"#,
    r#"OrderSubmitted(OrderSubmitted { order_client_id: "MyLimit-4", timestamp: <now> })"#,
    r#"OrderSubmitted(OrderSubmitted { order_client_id: "deadbeef17", timestamp: <now> })"#,
    r#"OrderRejected(OrderRejected { order_client_id: "S00C10Hp0o9i8u7y6t5CLSL", timestamp: <now>, cause: None, error: Some(ErrorCode { id: ErrorId(12023209258547266725), params: [Text("NOT_ENOUGH_MONEY: need more")] }) })"#,
    r#"OrderRejected(OrderRejected { order_client_id: "MyLimit-4", timestamp: <now>, cause: None, error: Some(ErrorCode { id: ErrorId(12023209258547266725), params: [Text("TRADING_NOT_ALLOWED: market closed")] }) })"#,
    r#"OrderAccepted(OrderAccepted { order_client_id: "deadbeef17", venue_order_id: Some("5401"), timestamp: 3001 })"#,
];
const REFUSED_REQUESTS: &[&str] = &[
    r#"OrderCancelRejected(OrderCancelRejected { order_client_id: "deadbeef17", timestamp: <now>, error: Some(ErrorCode { id: ErrorId(12023209258547266725), params: [Text("TRADING_NOT_ALLOWED: no cancel now")] }) })"#,
    r#"OrderCancelRejected(OrderCancelRejected { order_client_id: "deadbeef17", timestamp: <now>, error: Some(ErrorCode { id: ErrorId(7423161580438617911), params: [Text("UNKNOWN_ERROR: lost")] }) })"#,
    r#"OrderModifyRejected(OrderModifyRejected { order_client_id: "deadbeef17", timestamp: <now>, denial: None, error: Some(ErrorCode { id: ErrorId(12023209258547266725), params: [Text("TRADING_BAD_VOLUME: bad price")] }) })"#,
    r#"OrderModifyRejected(OrderModifyRejected { order_client_id: "deadbeef17", timestamp: <now>, denial: None, error: Some(ErrorCode { id: ErrorId(12023209258547266725), params: [Text("TRADING_BAD_VOLUME: bad volume")] }) })"#,
    r#"OrderExpired(OrderExpired { order_client_id: "deadbeef17", timestamp: 3002 })"#,
];

/// An `ERROR_RES` names its order by the echoed envelope; an `ORDER_ERROR_EVENT` by an `orderId` the bridge knows,
/// else by the envelope. A submit's refusal is terminal, a cancel's and a modify's are not (`amend:` says modify),
/// and a refusal naming no order of ours ends nothing.
#[test]
fn a_refusal_names_its_order_by_the_envelope_or_by_the_venue_id() {
    let mut rig = rig(book(vec![], vec![]));
    rig.submit(&limit(V2_B));
    rig.submit(&limit("MyLimit-4"));
    rig.submit(&limit(V1));
    rig.venue.frames_of(pt::NEW_ORDER_REQ, 3);

    rig.venue.send(pt::ERROR_RES, &error_res("NOT_ENOUGH_MONEY", "need more"), V2_B);
    let closed = order_error("TRADING_NOT_ALLOWED", None, "market closed");
    rig.venue.send(pt::ORDER_ERROR_EVENT, &closed, "MyLimit-4");
    let accepted = venue_order(5401, Some(V1), Some(V1), 3_001);
    rig.venue.send(
        pt::EXECUTION_EVENT,
        &execution(ProtoOaExecutionType::OrderAccepted, accepted, None, None),
        V1,
    );
    let mut pins = Pins::default();
    pins.events("REFUSED_SUBMITS", &rig.events(6), REFUSED_SUBMITS);

    rig.cancel(V1);
    rig.modify(&limit(V1), None, Some(1.2));
    rig.venue.frames_of(pt::AMEND_ORDER_REQ, 1);
    let amend = format!("amend:{V1}");
    let no_cancel = order_error("TRADING_NOT_ALLOWED", Some(5401), "no cancel now");
    rig.venue.send(pt::ORDER_ERROR_EVENT, &no_cancel, V1);
    rig.venue.send(pt::ERROR_RES, &error_res("UNKNOWN_ERROR", "lost"), V1);
    let bad_price = order_error("TRADING_BAD_VOLUME", Some(5401), "bad price");
    rig.venue.send(pt::ORDER_ERROR_EVENT, &bad_price, &amend);
    rig.venue.send(pt::ERROR_RES, &error_res("TRADING_BAD_VOLUME", "bad volume"), &amend);
    // No order of ours named: an unknown `orderId` and no envelope, an empty envelope, the probe's.
    let unknown = order_error("TRADING_NOT_ALLOWED", Some(999_999), "not yours");
    rig.venue.send(pt::ORDER_ERROR_EVENT, &unknown, "");
    rig.venue.send(pt::ERROR_RES, &error_res("TRADING_NOT_ALLOWED", "no id"), "");
    rig.venue.send(pt::ERROR_RES, &error_res("TRADING_NOT_ALLOWED", "the probe's"), "tr-probe");
    // The last word: the venue expires the order.
    let mut expired = venue_order(5401, Some(V1), Some(V1), 3_002);
    expired.order_status = ProtoOaOrderStatus::OrderStatusExpired as i32;
    rig.venue.send(
        pt::EXECUTION_EVENT,
        &execution(ProtoOaExecutionType::OrderExpired, expired, None, None),
        V1,
    );
    pins.events("REFUSED_REQUESTS", &rig.events(5), REFUSED_REQUESTS);
    pins.done();
}

// ── Render and parse: a close by position ──────────────────────────────────────────────────────

const CLOSES: &[&str] = &[
    r#"0000002808bf10120a106318e1dc2a20a08d061a17533030413330376b33783971326d3764317034434c534c"#,
    r#"0000001808bf10120a106318e2dc2a20a08d061a074d79436c6f7365"#,
];
const CLOSED: &[&str] = &[
    r#"OrderSubmitted(OrderSubmitted { order_client_id: "S00A307k3x9q2m7d1p4CLSL", timestamp: <now> })"#,
    r#"OrderAccepted(OrderAccepted { order_client_id: "S00A307k3x9q2m7d1p4CLSL", venue_order_id: Some("6100"), timestamp: <now> })"#,
    r#"Fill(FillEvent { trade_id: TradeId("9100"), order_client_id: "S00A307k3x9q2m7d1p4CLSL", venue: "ctrader", symbol: "EURUSD", side: -1, last_qty: 1000.0, last_price: 1.1, commission: 0.03, commission_asset: None, liquidity_side: Unknown, timestamp: 4001, mark_price: None, position_side: Both })"#,
    r#"OrderFilled(OrderFilled { order_client_id: "S00A307k3x9q2m7d1p4CLSL", fill: FillEvent { trade_id: TradeId("9100"), order_client_id: "S00A307k3x9q2m7d1p4CLSL", venue: "ctrader", symbol: "EURUSD", side: -1, last_qty: 1000.0, last_price: 1.1, commission: 0.03, commission_asset: None, liquidity_side: Unknown, timestamp: 4001, mark_price: None, position_side: Both }, timestamp: 4001 })"#,
];
const CLOSE_REFUSED: &[&str] = &[
    r#"OrderSubmitted(OrderSubmitted { order_client_id: "MyClose", timestamp: <now> })"#,
    r#"OrderRejected(OrderRejected { order_client_id: "MyClose", timestamp: <now>, cause: None, error: Some(ErrorCode { id: ErrorId(12023209258547266725), params: [Text("POSITION_NOT_FOUND: no such position")] }) })"#,
];

/// A reduce-only market order facing a long closes it by `positionId`, the id in the envelope only; the close's
/// fill (its order names no id of ours) folds into the reduce's lifecycle, and its refusal (the envelope) ends it.
#[test]
fn a_reduce_closes_its_position_by_id_under_its_own_envelope() {
    a_reduce_closes_its_position_by_id(&mut rig(two_longs()));
}

/// The book of [`a_reduce_closes_its_position_by_id`]: two open EURUSD longs.
fn two_longs() -> ProtoOaReconcileRes {
    book(vec![long(700_001, 100_000, 1_000), long(700_002, 100_000, 2_000)], vec![])
}

fn a_reduce_closes_its_position_by_id(rig: &mut WireRig) {
    let reduce = |id: &str| OrderRequest { reduce_only: true, ..market(id, -1, 1000.0) };

    rig.submit(&reduce(V2_A));
    rig.venue.frames_of(pt::CLOSE_POSITION_REQ, 1);
    let mut closed = long(700_001, 0, 1_000);
    closed.position_status = ProtoOaPositionStatus::PositionStatusClosed as i32;
    let fill = deal(9100, 6100, 100_000, ProtoOaTradeSide::Sell, 4_001);
    let fill = ProtoOaDeal { position_id: 700_001, ..fill };
    rig.venue.send(
        pt::EXECUTION_EVENT,
        &execution(
            ProtoOaExecutionType::OrderFilled,
            closing_order(6100, 700_001, 100_000),
            Some(fill),
            Some(closed),
        ),
        V2_A,
    );
    let mut pins = Pins::default();
    pins.events("CLOSED", &rig.events(3), CLOSED);

    rig.submit(&reduce("MyClose"));
    pins.frames("CLOSES", &rig.venue.frames_of(pt::CLOSE_POSITION_REQ, 2), CLOSES);
    let gone_already = error_res("POSITION_NOT_FOUND", "no such position");
    rig.venue.send(pt::ERROR_RES, &gone_already, "MyClose");
    pins.events("CLOSE_REFUSED", &rig.events(2), CLOSE_REFUSED);
    pins.done();
}

// ── The same bytes while market data rides the order socket ────────────────────────────────────
//
// The guard of every move of ctrader's market data onto the one engine (decision 0333): production's one socket per
// account carries the orders AND the market data (`crates/bridges/ctrader/src/transport/mod.rs`'s `CtraderClient`), so
// the new-order, modify, cancel and close goldens above run again with EURUSD's quotes and one-minute bars held on it,
// and every order request must be the same bytes, its events the same words, and no order may move a data stream.

/// The data view's streams stood through every order: each subscribed once, none unsubscribed.
fn the_market_data_stood(rig: &WireRig) {
    for (what, payload_type, written) in [
        ("SUBSCRIBE_SPOTS_REQ", pt::SUBSCRIBE_SPOTS_REQ, 1),
        ("GET_TRENDBARS_REQ", pt::GET_TRENDBARS_REQ, 1),
        ("SUBSCRIBE_LIVE_TRENDBAR_REQ", pt::SUBSCRIBE_LIVE_TRENDBAR_REQ, 1),
        ("UNSUBSCRIBE_LIVE_TRENDBAR_REQ", pt::UNSUBSCRIBE_LIVE_TRENDBAR_REQ, 0),
        ("UNSUBSCRIBE_SPOTS_REQ", pt::UNSUBSCRIBE_SPOTS_REQ, 0),
    ] {
        assert_eq!(rig.venue.frames_of(payload_type, written).len(), written, "{what}");
    }
}

#[test]
fn a_new_order_is_the_same_bytes_beside_market_data() {
    let mut rig = rig_beside_data(book(vec![], vec![]));
    new_orders_carry_their_ids(&mut rig);
    the_market_data_stood(&rig);
}

#[test]
fn a_cancel_and_a_modify_are_the_same_bytes_beside_market_data() {
    let mut rig = rig_beside_data(book(vec![], vec![]));
    a_cancel_and_a_modify_name_the_venue_id(&mut rig);
    the_market_data_stood(&rig);
}

#[test]
fn a_close_by_position_is_the_same_bytes_beside_market_data() {
    let mut rig = rig_beside_data(two_longs());
    a_reduce_closes_its_position_by_id(&mut rig);
    the_market_data_stood(&rig);
}

// ── Render and parse: an exit bound to its position, cancelled when the position goes ──────────

const BOUND_EXIT: &[&str] = &[
    r#"0000006c08ba10124e106318012003280230a08d0641cdccccccccccf03f8201175330304331304870306f396938753779367435434c534c8801e1dc2a9201175330304331304870306f396938753779367435434c534c1a175330304331304870306f396938753779367435434c534c"#,
];
const ORPHAN_CANCEL: &[&str] =
    &[r#"0000002308bc101205106318d1281a175330304331304870306f396938753779367435434c534c"#];
const BOUND_EXIT_EVENTS: &[&str] = &[
    r#"OrderSubmitted(OrderSubmitted { order_client_id: "S00C10Hp0o9i8u7y6t5CLSL", timestamp: <now> })"#,
    r#"OrderAccepted(OrderAccepted { order_client_id: "S00C10Hp0o9i8u7y6t5CLSL", venue_order_id: Some("5201"), timestamp: 5001 })"#,
    r#"OrderCanceled(OrderCanceled { order_client_id: "S00C10Hp0o9i8u7y6t5CLSL", timestamp: 5002, error: None, cause: Venue, filled_qty: None })"#,
];

/// A reduce-only stop facing a long is a new order bound to its `positionId`; when the position closes another way
/// the bridge cancels it of its own accord, under its id.
#[test]
fn an_exit_bound_to_a_position_is_cancelled_under_its_id_when_the_position_goes() {
    let mut rig = rig(book(vec![long(700_001, 100_000, 1_000)], vec![]));
    rig.submit(&exit_stop(V2_B, 1000.0));

    let mut pins = Pins::default();
    pins.frames("BOUND_EXIT", &rig.venue.frames_of(pt::NEW_ORDER_REQ, 1), BOUND_EXIT);
    let accepted = venue_exit(5201, V2_B, 700_001, 5_001);
    rig.venue.send(
        pt::EXECUTION_EVENT,
        &execution(ProtoOaExecutionType::OrderAccepted, accepted, None, None),
        V2_B,
    );
    let mut seen = rig.events(2);
    rig.venue.send(
        pt::EXECUTION_EVENT,
        &execution(
            ProtoOaExecutionType::OrderFilled,
            closing_order(6200, 700_001, 100_000),
            None,
            Some(gone(700_001)),
        ),
        "",
    );
    pins.frames("ORPHAN_CANCEL", &rig.venue.frames_of(pt::CANCEL_ORDER_REQ, 1), ORPHAN_CANCEL);
    let mut cancelled = venue_exit(5201, V2_B, 700_001, 5_002);
    cancelled.order_status = ProtoOaOrderStatus::OrderStatusCancelled as i32;
    rig.venue.send(
        pt::EXECUTION_EVENT,
        &execution(ProtoOaExecutionType::OrderCancelled, cancelled, None, None),
        V2_B,
    );
    seen.extend(rig.events(1));
    pins.events("BOUND_EXIT_EVENTS", &seen, BOUND_EXIT_EVENTS);
    pins.done();
}

// ── Render and parse: an exit spanning positions, as legs named after it ───────────────────────

const LEGS: &[&str] = &[
    r#"0000003f08ba101230106318012003280230e0d40341cdccccccccccf03f8201084d7953746f704c318801e1dc2a9201084d7953746f704c311a084d7953746f704c31"#,
    r#"0000003f08ba101230106318012003280230c0b80241cdccccccccccf03f8201084d7953746f704c328801e2dc2a9201084d7953746f704c321a084d7953746f704c32"#,
];
const LEGS_ACCEPTED: &[&str] = &[
    r#"OrderSubmitted(OrderSubmitted { order_client_id: "MyStop", timestamp: <now> })"#,
    r#"OrderAccepted(OrderAccepted { order_client_id: "MyStop", venue_order_id: Some("5301"), timestamp: 6001 })"#,
];
const LEG_CANCELS: &[&str] = &[
    r#"0000001408bc101205106318b5291a084d7953746f704c31"#,
    r#"0000001408bc101205106318b6291a084d7953746f704c32"#,
];
const LEGS_CANCELLED: &[&str] = &[
    r#"OrderModified(OrderModified { order_client_id: "MyStop", venue_order_id: None, new_qty: Some(400.0), new_price: None, new_trigger_price: None, timestamp: 6002 })"#,
    r#"OrderCanceled(OrderCanceled { order_client_id: "MyStop", timestamp: 6002, error: None, cause: Venue, filled_qty: None })"#,
];

/// An exit no one position has room for rests as one bound order per position, each under `<id>L<n>`; their accepts
/// and cancels fold into the one lifecycle of the exit, and its cancel is each leg's.
#[test]
fn an_exit_spanning_positions_rests_as_legs_named_after_it() {
    let mut rig =
        rig(book(vec![long(700_001, 60_000, 1_000), long(700_002, 40_000, 2_000)], vec![]));
    rig.submit(&exit_stop("MyStop", 1000.0));

    let mut pins = Pins::default();
    pins.frames("LEGS", &rig.venue.frames_of(pt::NEW_ORDER_REQ, 2), LEGS);
    let legs = [("MyStopL1", 5301, 700_001, 60_000), ("MyStopL2", 5302, 700_002, 40_000)];
    for (leg, order_id, position_id, volume) in legs {
        let mut accepted = venue_exit(order_id, leg, position_id, 6_001);
        accepted.trade_data.volume = volume;
        rig.venue.send(
            pt::EXECUTION_EVENT,
            &execution(ProtoOaExecutionType::OrderAccepted, accepted, None, None),
            leg,
        );
    }
    pins.events("LEGS_ACCEPTED", &rig.events(2), LEGS_ACCEPTED);
    rig.cancel("MyStop");
    pins.frames("LEG_CANCELS", &rig.venue.frames_of(pt::CANCEL_ORDER_REQ, 2), LEG_CANCELS);
    for (leg, order_id, position_id, volume) in legs {
        let mut cancelled = venue_exit(order_id, leg, position_id, 6_002);
        cancelled.trade_data.volume = volume;
        cancelled.order_status = ProtoOaOrderStatus::OrderStatusCancelled as i32;
        rig.venue.send(
            pt::EXECUTION_EVENT,
            &execution(ProtoOaExecutionType::OrderCancelled, cancelled, None, None),
            leg,
        );
    }
    pins.events("LEGS_CANCELLED", &rig.events(1), LEGS_CANCELLED);
    pins.done();
}

// ── Render: close_all ──────────────────────────────────────────────────────────────────────────

const CLOSE_ALL: &[&str] =
    &[r#"0000002e08bf10120a106318e1dc2a20a08d061a1d636c6f7365616c6c2d3730303030312d<ts>"#];
const CLOSE_ALL_SUBMITTED: &[&str] = &[
    r#"OrderSubmitted(OrderSubmitted { order_client_id: "closeall-700001-<ts>", timestamp: <now> })"#,
];

/// `close_all` mints each close's id itself, `closeall-<positionId>-<ms>` (the ms shown as `<ts>`), and writes it
/// as the envelope of a close by position.
#[test]
fn close_all_names_each_close_after_its_position_and_the_time() {
    let mut rig = rig(book(vec![long(700_001, 100_000, 1_000)], vec![]));
    let ids = rig.close_all(&[(700_001, 100_000)]);
    let ts = ids.first().and_then(|id| id.rsplit('-').next()).unwrap_or_default().to_owned();
    assert_eq!(ts.len(), 13, "a millisecond clock of today: {ids:?}");

    let frames: Vec<String> = rig
        .venue
        .frames_of(pt::CLOSE_POSITION_REQ, 1)
        .iter()
        .map(|f| hex(f).replace(&hex(ts.as_bytes()), "<ts>"))
        .collect();
    let events: Vec<String> = rig.events(1).iter().map(|e| shown(e).replace(&ts, "<ts>")).collect();
    let mut pins = Pins::default();
    pins.check("CLOSE_ALL", frames, CLOSE_ALL);
    pins.check("CLOSE_ALL_SUBMITTED", events, CLOSE_ALL_SUBMITTED);
    pins.done();
}

// ── Parse, then render: the venue's pending orders at connect and at a reconnect ───────────────

const REANNOUNCED: &[&str] = &[
    r#"OrderAccepted(OrderAccepted { order_client_id: "S00C10Hp0o9i8u7y6t5CLSL", venue_order_id: Some("880001"), timestamp: 7001 })"#,
    r#"OrderAccepted(OrderAccepted { order_client_id: "hand-label", venue_order_id: Some("880002"), timestamp: 7002 })"#,
    r#"OrderAccepted(OrderAccepted { order_client_id: "S00A307k3x9q2m7d1p4CLSL", venue_order_id: Some("880003"), timestamp: 7003 })"#,
];
const SEEDED_CANCELS: &[&str] = &[
    r#"0000002408bc10120610631881db351a175330304331304870306f396938753779367435434c534c"#,
    r#"0000001708bc10120610631882db351a0a68616e642d6c6162656c"#,
    r#"0000002408bc10120610631883db351a17533030413330376b33783971326d3764317034434c534c"#,
];

/// The connect seed teaches every pending order's `orderId` under its `clientOrderId`, else its `label` (a label
/// typed by hand too), and adopts the node's own exit resting on an open position; a reconnect re-announces every
/// pending order. The cancels then name what was taught, and the adopted exit is cancelled under its id when its
/// position goes.
#[test]
fn the_venues_pending_orders_are_read_by_id_at_connect_and_at_a_reconnect() {
    let pending = venue_order(880_001, Some(V2_B), Some(V2_B), 7_001);
    let by_hand = venue_order(880_002, None, Some("hand-label"), 7_002);
    let exit = venue_exit(880_003, V2_A, 700_003, 7_003);
    let mut rig = rig(book(vec![long(700_003, 100_000, 1_000)], vec![pending, by_hand, exit]));

    rig.venue.hang_up();
    let mut pins = Pins::default();
    pins.events("REANNOUNCED", &rig.events(3), REANNOUNCED);
    rig.cancel(V2_B);
    rig.cancel("hand-label");
    rig.venue.frames_of(pt::CANCEL_ORDER_REQ, 2);
    rig.venue.send(
        pt::EXECUTION_EVENT,
        &execution(
            ProtoOaExecutionType::OrderFilled,
            closing_order(6300, 700_003, 100_000),
            None,
            Some(gone(700_003)),
        ),
        "",
    );
    pins.frames("SEEDED_CANCELS", &rig.venue.frames_of(pt::CANCEL_ORDER_REQ, 3), SEEDED_CANCELS);
    pins.done();
}
