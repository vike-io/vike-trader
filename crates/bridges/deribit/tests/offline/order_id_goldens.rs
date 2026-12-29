//! **Today's order-id wire, byte for byte** (plan D's N5″-4, the deribit bridge's first phase): every request this
//! bridge builds that names an order by OUR id, and every decoder that reads our id back, pinned whole over the local
//! venue (`crate::fake_deribit_websocket`). The move to order keys must leave every text here unchanged, and this
//! file with it: the venue sees the same bytes, and every answer reads to the same event.
//!
//! Where our id travels (the venue's `label`, verbatim, at most 64 characters):
//!
//! * written: `private/buy` and `private/sell`, of a single order and of a combo; `private/get_order_state_by_label`,
//!   the re-query of an ambiguous submit and the lookup of a cancel or a modify the id map misses;
//! * matched: the account's `private/get_open_orders`, filtered here by `label` when no currency lists the order;
//! * not written: `private/cancel` and `private/edit` name the VENUE's `order_id`, which the id map keyed by our id
//!   (or that lookup) hands them. Their bytes are pinned too: that map is what moves to keys;
//! * read back: a `user.trades` and a `user.orders` push (`map_deribit_private`), the reconnect replay
//!   (`map_deribit_history`), and the reconcile reads (`parse_open_orders`, `parse_user_trades`, a combo leg's fill).
//!
//! Deribit has no batch, no close-all and no settle form. A request is pinned as the `params` the venue received, an
//! event or a report as its serde JSON. Every expected text is a `const`, so a keyed door can be held to the same
//! bytes without touching one.

use serde_json::Value;

use vike_bridge_core::rest::VenueRest;
use vike_deribit::ReconcileClientDeribit;
use vike_deribit::execution::event_mapper::map_deribit_private;
use vike_deribit::execution::rest::{InstrumentRows, VenueRestDeribit};
use vike_deribit::execution::resync::map_deribit_history;
use vike_deribit::reconcile::{parse_open_orders, parse_user_trades};
use vike_execution::recon::ReconcileClient;
use vike_model::{
    MoneyModel, NotionalKind, OrderCombo, OrderComboLeg, OrderRequest, OrderType, SymbolProperties,
    TriggerBy, Venue, build_combo,
};
use vike_order_sessions::test_support::{key, table};

use crate::fake_deribit_websocket::{FakeDeribit, SYMBOL, Session, transport_against};

/// Our ids, minted-shaped (decision 0270). The answers below also carry `hand-placed-1`, an id no vike minted.
const LIMIT_ID: &str = "S00A307k3x9q2m7d1p4OL";
const STOP_ID: &str = "S00A307k3x9q2m7d1p5OL";
const COMBO_ID: &str = "S00A307k3x9q2m7d1p6OL";
const AMBIGUOUS_ID: &str = "S00A307k3x9q2m7d1p7OL";
const ADOPTED_ID: &str = "S00A307k3x9q2m7d1p8OL";
/// Every request's stamp.
const TS: i64 = 1_700_000_000_000;

/// The edit answer every modify below reads: the order resting under its one id, stamped.
const EDIT_ANSWER: &str = r#"{"order":{"order_id":"146062","order_state":"open","last_update_timestamp":1700000000500},"trades":[]}"#;

// ---- requests ------------------------------------------------------------------------------------------------------

const LIMIT_BUY: &str = r#"{"amount":20.0,"instrument_name":"BTC-PERPETUAL","label":"S00A307k3x9q2m7d1p4OL","post_only":false,"price":50000.5,"type":"limit"}"#;
const LIMIT_EVENTS: &str = r#"[{"type":"OrderSubmitted","order_client_id":"S00A307k3x9q2m7d1p4OL","timestamp":1700000000000},{"type":"OrderAccepted","order_client_id":"S00A307k3x9q2m7d1p4OL","venue_order_id":"146062","timestamp":1700000000000}]"#;
const LIMIT_EDIT: &str = r#"{"amount":30.0,"order_id":"146062","post_only":false,"price":50001.0}"#;
const LIMIT_EDIT_EVENTS: &str = r#"[{"type":"OrderModified","order_client_id":"S00A307k3x9q2m7d1p4OL","venue_order_id":"146062","new_qty":30.0,"new_price":50001.0,"timestamp":1700000000500}]"#;
const CANCEL_BY_VENUE_ID: &str = r#"{"order_id":"146062"}"#;
const STOP_SELL: &str = r#"{"amount":10.0,"instrument_name":"BTC-PERPETUAL","label":"S00A307k3x9q2m7d1p5OL","post_only":false,"reduce_only":true,"trigger":"mark_price","trigger_price":49000.0,"type":"stop_market"}"#;
const STOP_EVENTS: &str = r#"[{"type":"OrderSubmitted","order_client_id":"S00A307k3x9q2m7d1p5OL","timestamp":1700000000000},{"type":"OrderAccepted","order_client_id":"S00A307k3x9q2m7d1p5OL","venue_order_id":"146062","timestamp":1700000000000}]"#;
const STOP_EDIT: &str = r#"{"amount":10.0,"order_id":"146062","post_only":false,"reduce_only":true,"trigger_price":48500.5}"#;
const STOP_EDIT_EVENTS: &str = r#"[{"type":"OrderModified","order_client_id":"S00A307k3x9q2m7d1p5OL","venue_order_id":"146062","new_qty":null,"new_price":48500.7,"timestamp":1700000000500}]"#;
const COMBO_BUY: &str = r#"{"amount":2.0,"instrument_name":"FAKE-COMBO","label":"S00A307k3x9q2m7d1p6OL","post_only":false,"price":0.015,"type":"limit"}"#;
const COMBO_EVENTS: &str = r#"[{"type":"OrderSubmitted","order_client_id":"S00A307k3x9q2m7d1p6OL","timestamp":1700000000000},{"type":"OrderAccepted","order_client_id":"S00A307k3x9q2m7d1p6OL","venue_order_id":"146062","timestamp":1700000000000}]"#;
const AMBIGUOUS_LOOKUP: &str = r#"{"currency":"BTC","label":"S00A307k3x9q2m7d1p7OL"}"#;
const AMBIGUOUS_EVENTS: &str = r#"[{"type":"OrderSubmitted","order_client_id":"S00A307k3x9q2m7d1p7OL","timestamp":1700000000000},{"type":"OrderAccepted","order_client_id":"S00A307k3x9q2m7d1p7OL","venue_order_id":"146062","timestamp":1700000000000}]"#;
const ADOPTED_LOOKUP: &str = r#"{"currency":"BTC","label":"S00A307k3x9q2m7d1p8OL"}"#;
const ADOPTED_EDIT_EVENTS: &str = r#"[{"type":"OrderModified","order_client_id":"S00A307k3x9q2m7d1p8OL","venue_order_id":"146062","new_qty":30.0,"new_price":50001.0,"timestamp":1700000000500}]"#;
const OPEN_ORDERS_CANCEL: &str = r#"{"order_id":"USDC-777"}"#;

// ---- answers -------------------------------------------------------------------------------------------------------

const TRADES_PUSH_EVENTS: &str = r#"[{"type":"FillEvent","trade_id":"t-1","order_client_id":"S00A307k3x9q2m7d1p4OL","venue":"deribit","symbol":"BTC-PERPETUAL","side":1,"last_qty":10.0,"last_price":50000.5,"commission":0.0002,"commission_asset":"BTC","liquidity_side":"maker","timestamp":1700000000100,"mark_price":null,"position_side":"BOTH"},{"type":"OrderPartiallyFilled","order_client_id":"S00A307k3x9q2m7d1p4OL","fill":{"trade_id":"t-1","order_client_id":"S00A307k3x9q2m7d1p4OL","venue":"deribit","symbol":"BTC-PERPETUAL","side":1,"last_qty":10.0,"last_price":50000.5,"commission":0.0002,"commission_asset":"BTC","liquidity_side":"maker","timestamp":1700000000100,"mark_price":null,"position_side":"BOTH"},"timestamp":1700000000100},{"type":"FillEvent","trade_id":"t-2","order_client_id":"S00A307k3x9q2m7d1p4OL","venue":"deribit","symbol":"BTC-PERPETUAL","side":1,"last_qty":10.0,"last_price":50000.5,"commission":-0.0001,"commission_asset":"BTC","liquidity_side":"maker","timestamp":1700000000200,"mark_price":null,"position_side":"BOTH"},{"type":"OrderFilled","order_client_id":"S00A307k3x9q2m7d1p4OL","fill":{"trade_id":"t-2","order_client_id":"S00A307k3x9q2m7d1p4OL","venue":"deribit","symbol":"BTC-PERPETUAL","side":1,"last_qty":10.0,"last_price":50000.5,"commission":-0.0001,"commission_asset":"BTC","liquidity_side":"maker","timestamp":1700000000200,"mark_price":null,"position_side":"BOTH"},"timestamp":1700000000200},{"type":"FillEvent","trade_id":"t-3","order_client_id":"hand-placed-1","venue":"deribit","symbol":"BTC-PERPETUAL","side":-1,"last_qty":10.0,"last_price":50001.0,"commission":0.0003,"commission_asset":"BTC","liquidity_side":"taker","timestamp":1700000000300,"mark_price":null,"position_side":"BOTH"},{"type":"OrderFilled","order_client_id":"hand-placed-1","fill":{"trade_id":"t-3","order_client_id":"hand-placed-1","venue":"deribit","symbol":"BTC-PERPETUAL","side":-1,"last_qty":10.0,"last_price":50001.0,"commission":0.0003,"commission_asset":"BTC","liquidity_side":"taker","timestamp":1700000000300,"mark_price":null,"position_side":"BOTH"},"timestamp":1700000000300},{"type":"FillEvent","trade_id":"t-4","order_client_id":"","venue":"deribit","symbol":"BTC-PERPETUAL","side":-1,"last_qty":10.0,"last_price":50001.0,"commission":0.0003,"commission_asset":"BTC","liquidity_side":"taker","timestamp":1700000000400,"mark_price":null,"position_side":"BOTH"},{"type":"OrderFilled","order_client_id":"","fill":{"trade_id":"t-4","order_client_id":"","venue":"deribit","symbol":"BTC-PERPETUAL","side":-1,"last_qty":10.0,"last_price":50001.0,"commission":0.0003,"commission_asset":"BTC","liquidity_side":"taker","timestamp":1700000000400,"mark_price":null,"position_side":"BOTH"},"timestamp":1700000000400},{"type":"FillEvent","trade_id":"t-5","order_client_id":"","venue":"deribit","symbol":"BTC-PERPETUAL","side":1,"last_qty":10.0,"last_price":50001.0,"commission":0.0003,"commission_asset":"BTC","liquidity_side":"taker","timestamp":1700000000500,"mark_price":null,"position_side":"BOTH"},{"type":"OrderPartiallyFilled","order_client_id":"","fill":{"trade_id":"t-5","order_client_id":"","venue":"deribit","symbol":"BTC-PERPETUAL","side":1,"last_qty":10.0,"last_price":50001.0,"commission":0.0003,"commission_asset":"BTC","liquidity_side":"taker","timestamp":1700000000500,"mark_price":null,"position_side":"BOTH"},"timestamp":1700000000500}]"#;
const ORDERS_PUSH_EVENTS: &str = r#"[{"type":"OrderCanceled","order_client_id":"S00A307k3x9q2m7d1p5OL","timestamp":1700000000300,"cause":"user"},{"type":"OrderTriggered","order_client_id":"S00A307k3x9q2m7d1p5OL","timestamp":1700000000400},{"type":"OrderCanceled","order_client_id":"S00A307k3x9q2m7d1p5OL","timestamp":1700000000500,"error":{"id":8437179179547425415,"params":[{"text":"invalid_reduce_only_order"}]},"cause":"refused"},{"type":"OrderCanceled","order_client_id":"hand-placed-1","timestamp":1700000000600,"cause":"user"}]"#;
const REPLAY_EVENTS: &str = r#"[{"type":"FillEvent","trade_id":"t-9","order_client_id":"S00A307k3x9q2m7d1p4OL","venue":"deribit","symbol":"BTC-PERPETUAL","side":1,"last_qty":20.0,"last_price":50000.5,"commission":0.0004,"commission_asset":"BTC","liquidity_side":"taker","timestamp":1700000000550,"mark_price":null,"position_side":"BOTH"},{"type":"OrderFilled","order_client_id":"S00A307k3x9q2m7d1p4OL","fill":{"trade_id":"t-9","order_client_id":"S00A307k3x9q2m7d1p4OL","venue":"deribit","symbol":"BTC-PERPETUAL","side":1,"last_qty":20.0,"last_price":50000.5,"commission":0.0004,"commission_asset":"BTC","liquidity_side":"taker","timestamp":1700000000550,"mark_price":null,"position_side":"BOTH"},"timestamp":1700000000550},{"type":"OrderCanceled","order_client_id":"S00A307k3x9q2m7d1p4OL","timestamp":1700000000600,"cause":"closed_during_gap"},{"type":"OrderRejected","order_client_id":"S00A307k3x9q2m7d1p7OL","timestamp":1700000000700,"error":{"id":9590291289753418679}},{"type":"OrderCanceled","order_client_id":"S00A307k3x9q2m7d1p5OL","timestamp":1700000000800,"error":{"id":9535087373435496918},"cause":"refused"},{"type":"OrderCanceled","order_client_id":"","timestamp":1700000000900,"cause":"closed_during_gap"}]"#;
const OPEN_ORDER_REPORTS: &str = r#"[{"venue":"deribit","symbol":"BTC-PERPETUAL","venue_order_id":"146062","order_client_id":"S00A307k3x9q2m7d1p4OL","side":1,"order_type":"limit","qty":20.0,"filled_qty":10.0,"average_price":50000.5,"status":"PARTIALLY_FILLED","timestamp":1700000000600,"price":50000.5},{"venue":"deribit","symbol":"BTC-PERPETUAL","venue_order_id":"SLTS-1","order_client_id":"S00A307k3x9q2m7d1p5OL","side":-1,"order_type":"stop","qty":10.0,"filled_qty":0.0,"average_price":0.0,"status":"ACCEPTED","timestamp":1700000000700,"trigger_price":49000.0},{"venue":"deribit","symbol":"BTC-PERPETUAL","venue_order_id":"146070","order_client_id":"hand-placed-1","side":-1,"order_type":"limit","qty":10.0,"filled_qty":0.0,"average_price":0.0,"status":"ACCEPTED","timestamp":1700000000800,"price":51000.0},{"venue":"deribit","symbol":"BTC-PERPETUAL","venue_order_id":"146071","order_client_id":null,"side":-1,"order_type":"limit","qty":10.0,"filled_qty":0.0,"average_price":0.0,"status":"ACCEPTED","timestamp":1700000000900,"price":51000.0},{"venue":"deribit","symbol":"BTC-PERPETUAL","venue_order_id":"146072","order_client_id":null,"side":1,"order_type":"limit","qty":10.0,"filled_qty":0.0,"average_price":0.0,"status":"ACCEPTED","timestamp":1700000001000,"price":49000.0}]"#;
const FILL_REPORTS: &str = r#"[{"venue":"deribit","symbol":"BTC-PERPETUAL","trade_id":"t-1","venue_order_id":"146062","order_client_id":"S00A307k3x9q2m7d1p4OL","side":1,"last_qty":10.0,"last_price":50000.5,"commission":0.0002,"commission_asset":"BTC","liquidity_side":"maker","timestamp":1700000000100},{"venue":"deribit","symbol":"BTC-PERPETUAL","trade_id":"t-3","venue_order_id":"146070","order_client_id":"hand-placed-1","side":-1,"last_qty":10.0,"last_price":50001.0,"commission":0.0003,"commission_asset":"BTC","liquidity_side":"taker","timestamp":1700000000300},{"venue":"deribit","symbol":"BTC-PERPETUAL","trade_id":"t-4","venue_order_id":"146071","order_client_id":null,"side":-1,"last_qty":10.0,"last_price":50001.0,"commission":0.0003,"commission_asset":"BTC","liquidity_side":"taker","timestamp":1700000000400},{"venue":"deribit","symbol":"BTC-PERPETUAL","trade_id":"t-5","venue_order_id":"146072","order_client_id":null,"side":1,"last_qty":10.0,"last_price":50001.0,"commission":0.0003,"commission_asset":"BTC","liquidity_side":"taker","timestamp":1700000000500}]"#;
const COMBO_LEG_REPORTS: &str = r#"[{"venue":"deribit","symbol":"BTCUSD_260720","trade_id":"t-leg-1","venue_order_id":"108338717926","order_client_id":"S00A307k3x9q2m7d1p6OL","side":-1,"last_qty":10.0,"last_price":64451.5,"commission":0.0,"commission_asset":"BTC","liquidity_side":"taker","timestamp":1700000000100}]"#;

/// `BTC-PERPETUAL`'s grid.
fn perpetual_grid() -> SymbolProperties {
    SymbolProperties { tick_size: 0.5, step_size: 10.0, min_qty: 10.0, ..Default::default() }
}

/// A client mounted on [`SYMBOL`] over `fake`, signing on its grid.
fn client(fake: &FakeDeribit) -> VenueRestDeribit {
    VenueRestDeribit::new(transport_against(fake), SYMBOL, perpetual_grid(), "BTC")
        .with_order_sessions(vike_order_sessions::test_support::table())
}

/// The one order of every request test, named by its USER name as the engine orders it.
fn order(order_client_id: &str, side: i32, order_type: OrderType) -> OrderRequest {
    OrderRequest {
        order_client_id: key(order_client_id),
        venue: Venue::Deribit,
        symbol: crate::user(SYMBOL).into(),
        side,
        qty: 20.0,
        order_type,
        timestamp: TS,
        ..Default::default()
    }
}

fn limit_buy() -> OrderRequest {
    OrderRequest { price: Some(50_000.5), ..order(LIMIT_ID, 1, OrderType::Limit) }
}

/// A reduce-only sell stop on the mark price, its trigger off the tick (floored on the wire).
fn stop_sell() -> OrderRequest {
    OrderRequest {
        qty: 10.0,
        trigger_price: Some(49_000.3),
        trigger_by: Some(TriggerBy::Mark),
        reduce_only: true,
        ..order(STOP_ID, -1, OrderType::Stop)
    }
}

/// The JSON of what the venue received as `method`'s `index`th call: the `params` bytes of its frame (both ends
/// order a JSON object's keys, and a number round-trips).
fn sent(fake: &FakeDeribit, method: &str, index: usize) -> String {
    fake.params_of(method).get(index).map_or_else(String::new, Value::to_string)
}

/// The serde JSON of events or reports. An order key writes its text through the test table it was made or parsed in
/// (`vike_order_sessions::test_support::table`), so the bytes are the text's.
macro_rules! json {
    ($value:expr) => {{
        let value = $value;
        vike_model::orders::client_id::with_order_table(
            &vike_order_sessions::test_support::table(),
            || serde_json::to_string(&value).expect("serializes"),
        )
    }};
}

/// Every pin of one test, compared at the end: a test prints each text it produced, so a mismatch shows them all.
#[derive(Default)]
struct Pins(Vec<(String, String, &'static str)>);

impl Pins {
    fn pin(&mut self, what: &str, got: String, want: &'static str) {
        self.0.push((what.to_string(), got, want));
    }
}

impl Drop for Pins {
    fn drop(&mut self) {
        let moved: Vec<_> = self.0.iter().filter(|(_, got, want)| got != want).collect();
        for (what, got, _) in &moved {
            eprintln!("GOLDEN {what} = {got}");
        }
        if !std::thread::panicking() {
            assert!(moved.is_empty(), "{} golden(s) moved", moved.len());
        }
    }
}

/// **A limit order** goes out under its label; its modify and its cancel name the venue's id the submit's answer
/// mapped to our id, and ask the venue nothing by label.
#[test]
fn a_limit_order_its_edit_and_its_cancel() {
    let fake = FakeDeribit::spawn(vec![Session::Scripted(&[("private/edit", EDIT_ANSWER)])]);
    let rest = client(&fake);
    let mut pins = Pins::default();
    pins.pin("limit events", json!(rest.submit_order(&limit_buy(), &table())), LIMIT_EVENTS);
    pins.pin(
        "limit edit events",
        json!(rest.modify_order(&limit_buy(), &table(), Some(30.0), Some(50_001.0))),
        LIMIT_EDIT_EVENTS,
    );
    let ack = rest.cancel_order(key(LIMIT_ID), &table());
    assert!(ack.is_ok(), "{ack:?}");
    assert_eq!(fake.methods(), ["private/buy", "private/edit", "private/cancel"]);
    pins.pin("limit buy", sent(&fake, "private/buy", 0), LIMIT_BUY);
    pins.pin("limit edit", sent(&fake, "private/edit", 0), LIMIT_EDIT);
    pins.pin("cancel by venue id", sent(&fake, "private/cancel", 0), CANCEL_BY_VENUE_ID);
}

/// **A stop** goes out under its label, and its trigger's edit names the venue's id.
#[test]
fn a_stop_and_its_trigger_edit() {
    let fake = FakeDeribit::spawn(vec![Session::Scripted(&[("private/edit", EDIT_ANSWER)])]);
    let rest = client(&fake);
    let mut pins = Pins::default();
    pins.pin("stop events", json!(rest.submit_order(&stop_sell(), &table())), STOP_EVENTS);
    pins.pin(
        "stop edit events",
        json!(rest.modify_order(&stop_sell(), &table(), None, Some(48_500.7))),
        STOP_EDIT_EVENTS,
    );
    assert_eq!(fake.methods(), ["private/sell", "private/edit"]);
    pins.pin("stop sell", sent(&fake, "private/sell", 0), STOP_SELL);
    pins.pin("stop edit", sent(&fake, "private/edit", 0), STOP_EDIT);
}

/// **A combo** goes out on the book `private/create_combo` answered, under the combo order's label.
#[test]
fn a_combo_order() {
    let fake = FakeDeribit::spawn(vec![Session::OkForever]);
    let grid =
        SymbolProperties { tick_size: 0.0005, step_size: 0.1, min_qty: 0.1, ..Default::default() };
    let rest = VenueRestDeribit::new(transport_against(&fake), "BTC-27MAR26-100000-C", grid, "BTC")
        .with_order_sessions(vike_order_sessions::test_support::table());
    let spec = OrderCombo {
        venue: vike_model::Venue::Deribit,
        side: 1,
        qty: 2.0,
        legs: vec![
            OrderComboLeg { symbol: "BTCUSD_260626".into(), ratio: 1, limit: None },
            OrderComboLeg { symbol: "BTCUSD_270327".into(), ratio: -1, limit: None },
        ],
        net_limit: Some(0.015),
        time_in_force: Default::default(),
        account: None,
        order_client_id: None,
    };
    let request = OrderRequest {
        timestamp: TS,
        ..build_combo(&spec, key(COMBO_ID)).expect("the spec is valid")
    };
    let mut pins = Pins::default();
    pins.pin("combo events", json!(rest.submit_order(&request, &table())), COMBO_EVENTS);
    assert_eq!(fake.methods(), ["private/create_combo", "public/get_instrument", "private/buy"]);
    pins.pin("combo buy", sent(&fake, "private/buy", 0), COMBO_BUY);
}

/// **An ambiguous submit** (the venue's reply names no order) is asked for by its label, and the venue's id the
/// lookup found serves its cancel with no second lookup.
#[test]
fn an_ambiguous_submit_is_asked_for_by_its_label() {
    let fake =
        FakeDeribit::spawn(vec![Session::NoAnswerOn { method: "private/buy", absent: false }]);
    let rest = client(&fake);
    let mut pins = Pins::default();
    let request = OrderRequest { order_client_id: key(AMBIGUOUS_ID), ..limit_buy() };
    pins.pin("ambiguous events", json!(rest.submit_order(&request, &table())), AMBIGUOUS_EVENTS);
    assert!(rest.cancel_order(key(AMBIGUOUS_ID), &table()).is_ok());
    assert_eq!(
        fake.methods(),
        ["private/buy", "private/get_order_state_by_label", "private/cancel"]
    );
    pins.pin(
        "ambiguous lookup",
        sent(&fake, "private/get_order_state_by_label", 0),
        AMBIGUOUS_LOOKUP,
    );
    pins.pin("ambiguous cancel", sent(&fake, "private/cancel", 0), CANCEL_BY_VENUE_ID);
}

/// **An order this client did not submit** (a restart's adopted one): its cancel and its modify each ask the venue
/// for it by label, then name the venue's id.
#[test]
fn an_adopted_orders_cancel_and_edit_ask_by_label() {
    let fake = FakeDeribit::spawn(vec![Session::Scripted(&[("private/edit", EDIT_ANSWER)])]);
    let rest = client(&fake);
    let mut pins = Pins::default();
    assert!(rest.cancel_order(key(ADOPTED_ID), &table()).is_ok());
    let adopted = OrderRequest { order_client_id: key(ADOPTED_ID), ..limit_buy() };
    pins.pin(
        "adopted edit events",
        json!(rest.modify_order(&adopted, &table(), Some(30.0), Some(50_001.0))),
        ADOPTED_EDIT_EVENTS,
    );
    assert_eq!(
        fake.methods(),
        [
            "private/get_order_state_by_label",
            "private/cancel",
            "private/get_order_state_by_label",
            "private/edit"
        ]
    );
    for at in 0..2 {
        pins.pin(
            "adopted lookup",
            sent(&fake, "private/get_order_state_by_label", at),
            ADOPTED_LOOKUP,
        );
    }
    pins.pin("adopted cancel", sent(&fake, "private/cancel", 0), CANCEL_BY_VENUE_ID);
    pins.pin("adopted edit", sent(&fake, "private/edit", 0), LIMIT_EDIT);
}

/// **A cancel no currency answers by label** reads the account's open orders and cancels the row under OUR label,
/// never a row under another.
#[test]
fn a_cancel_matches_the_open_orders_by_label() {
    const OPEN: &str = r#"[
        {"instrument_name":"BTC-PERPETUAL","order_id":"888","label":"hand-placed-1","creation_timestamp":1700000000900},
        {"instrument_name":"ETH_USDC-PERPETUAL","order_id":"USDC-777","label":"S00A307k3x9q2m7d1p8OL","creation_timestamp":1700000000000},
        {"instrument_name":"BTC-PERPETUAL","order_id":"999","label":"","creation_timestamp":1700000000900}
    ]"#;
    let fake = FakeDeribit::spawn(vec![Session::OpenOrdersAnswer(OPEN)]);
    let rows: InstrumentRows = Box::new(|name| {
        Err(vike_deribit::refusals::RefusalDeribitForeign::RowUnread { name: name.to_string() })
    });
    let rest = client(&fake).with_foreign_instruments(
        MoneyModel {
            kind: NotionalKind::Inverse,
            settle: vike_model::currency_asset("BTC").expect("a coin"),
        },
        rows,
    );
    let mut pins = Pins::default();
    assert!(rest.cancel_order(key(ADOPTED_ID), &table()).is_ok());
    assert_eq!(
        fake.methods(),
        ["private/get_order_state_by_label", "private/get_open_orders", "private/cancel"]
    );
    pins.pin(
        "open-orders lookup",
        sent(&fake, "private/get_order_state_by_label", 0),
        ADOPTED_LOOKUP,
    );
    pins.pin("open-orders cancel", sent(&fake, "private/cancel", 0), OPEN_ORDERS_CANCEL);
}

// ---- answers -------------------------------------------------------------------------------------------------------

/// **A `user.trades` push**: our partial and our final fill, a hand-placed order's, an empty label's and a row with
/// no label at all.
#[test]
fn a_user_trades_push() {
    let frame: Value = serde_json::from_str(r#"{"jsonrpc":"2.0","method":"subscription","params":{
        "channel":"user.trades.any.any.raw","data":[
        {"trade_id":"t-1","label":"S00A307k3x9q2m7d1p4OL","order_id":"146062","instrument_name":"BTC-PERPETUAL","direction":"buy","amount":10.0,"price":50000.5,"fee":0.0002,"fee_currency":"BTC","liquidity":"M","timestamp":1700000000100,"state":"open"},
        {"trade_id":"t-2","label":"S00A307k3x9q2m7d1p4OL","order_id":"146062","instrument_name":"BTC-PERPETUAL","direction":"buy","amount":10.0,"price":50000.5,"fee":-0.0001,"fee_currency":"BTC","liquidity":"M","timestamp":1700000000200,"state":"filled"},
        {"trade_id":"t-3","label":"hand-placed-1","order_id":"146070","instrument_name":"BTC-PERPETUAL","direction":"sell","amount":10.0,"price":50001.0,"fee":0.0003,"fee_currency":"BTC","liquidity":"T","timestamp":1700000000300,"state":"filled"},
        {"trade_id":"t-4","label":"","order_id":"146071","instrument_name":"BTC-PERPETUAL","direction":"sell","amount":10.0,"price":50001.0,"fee":0.0003,"fee_currency":"BTC","liquidity":"T","timestamp":1700000000400,"state":"filled"},
        {"trade_id":"t-5","order_id":"146072","instrument_name":"BTC-PERPETUAL","direction":"buy","amount":10.0,"price":50001.0,"fee":0.0003,"fee_currency":"BTC","liquidity":"T","timestamp":1700000000500,"state":"open"}
    ]}}"#).expect("JSON");
    let mut pins = Pins::default();
    pins.pin(
        "trades push",
        json!(map_deribit_private(
            &frame,
            Venue::Deribit,
            SYMBOL,
            &vike_order_sessions::test_support::table()
        )),
        TRADES_PUSH_EVENTS,
    );
}

/// **A `user.orders` push**: our stop cancelled, fired, and its child refused; a hand-placed stop's end; and the
/// rows that say nothing (an empty label, an ordinary order's end).
#[test]
fn a_user_orders_push() {
    let frame: Value = serde_json::from_str(r#"{"jsonrpc":"2.0","method":"subscription","params":{
        "channel":"user.orders.any.any.raw","data":[
        {"label":"S00A307k3x9q2m7d1p5OL","order_id":"SLTS-1","order_type":"stop_market","order_state":"cancelled","cancel_reason":"user_request","triggered":false,"last_update_timestamp":1700000000300},
        {"label":"S00A307k3x9q2m7d1p5OL","order_id":"SLTS-2","order_type":"stop_market","order_state":"triggered","triggered":true,"last_update_timestamp":1700000000400},
        {"label":"S00A307k3x9q2m7d1p5OL","order_id":"146080","order_type":"market","order_state":"rejected","reject_reason":"invalid_reduce_only_order","trigger_order_id":"SLTS-2","triggered":true,"last_update_timestamp":1700000000500},
        {"label":"hand-placed-1","order_id":"SLTS-3","order_type":"stop_market","order_state":"cancelled","cancel_reason":"user_request","triggered":false,"last_update_timestamp":1700000000600},
        {"label":"","order_id":"SLTS-4","order_type":"stop_market","order_state":"cancelled","triggered":false,"last_update_timestamp":1700000000700},
        {"label":"S00A307k3x9q2m7d1p4OL","order_id":"146062","order_type":"limit","order_state":"cancelled","cancel_reason":"user_request","last_update_timestamp":1700000000800}
    ]}}"#).expect("JSON");
    let mut pins = Pins::default();
    pins.pin(
        "orders push",
        json!(map_deribit_private(
            &frame,
            Venue::Deribit,
            SYMBOL,
            &vike_order_sessions::test_support::table()
        )),
        ORDERS_PUSH_EVENTS,
    );
}

/// **The reconnect replay**: our fill, our cancelled and refused orders, a stop refused as it waited, an empty
/// label's end (which the replay reports under the empty id, unlike the live push) and an order still open.
#[test]
fn the_reconnect_replay() {
    let orders: Value = serde_json::from_str(r#"[
        {"label":"S00A307k3x9q2m7d1p4OL","order_id":"146062","order_type":"limit","order_state":"cancelled","cancel_reason":"user_request","last_update_timestamp":1700000000600},
        {"label":"S00A307k3x9q2m7d1p7OL","order_id":"146063","order_type":"limit","order_state":"rejected","reject_reason":"not_enough_funds","last_update_timestamp":1700000000700},
        {"label":"S00A307k3x9q2m7d1p5OL","order_id":"SLTS-1","order_type":"stop_market","order_state":"rejected:invalid_reduce_only_order","triggered":false,"last_update_timestamp":1700000000800},
        {"label":"","order_id":"146064","order_type":"limit","order_state":"cancelled","last_update_timestamp":1700000000900},
        {"label":"S00A307k3x9q2m7d1p8OL","order_id":"146065","order_type":"limit","order_state":"open","last_update_timestamp":1700000001000}
    ]"#).expect("JSON");
    let trades: Value = serde_json::from_str(r#"[
        {"trade_id":"t-9","label":"S00A307k3x9q2m7d1p4OL","order_id":"146062","instrument_name":"BTC-PERPETUAL","direction":"buy","amount":20.0,"price":50000.5,"fee":0.0004,"fee_currency":"BTC","liquidity":"T","timestamp":1700000000550,"state":"filled"}
    ]"#).expect("JSON");
    let mut pins = Pins::default();
    pins.pin(
        "replay",
        json!(map_deribit_history(
            &orders,
            &trades,
            Venue::Deribit,
            SYMBOL,
            &vike_order_sessions::test_support::table()
        )),
        REPLAY_EVENTS,
    );
}

/// **The reconcile reads**: an open order and a fill each under our label, a hand-placed one's, an empty label and
/// none at all.
#[test]
fn the_reconcile_reads() {
    const OPEN: &str = r#"[
        {"instrument_name":"BTC-PERPETUAL","order_id":"146062","label":"S00A307k3x9q2m7d1p4OL","direction":"buy","order_type":"limit","amount":20.0,"filled_amount":10.0,"average_price":50000.5,"price":50000.5,"last_update_timestamp":1700000000600},
        {"instrument_name":"BTC-PERPETUAL","order_id":"SLTS-1","label":"S00A307k3x9q2m7d1p5OL","direction":"sell","order_type":"stop_market","amount":10.0,"filled_amount":0.0,"price":"market_price","trigger_price":49000.0,"order_state":"untriggered","last_update_timestamp":1700000000700},
        {"instrument_name":"BTC-PERPETUAL","order_id":"146070","label":"hand-placed-1","direction":"sell","order_type":"limit","amount":10.0,"filled_amount":0.0,"price":51000.0,"last_update_timestamp":1700000000800},
        {"instrument_name":"BTC-PERPETUAL","order_id":"146071","label":"","direction":"sell","order_type":"limit","amount":10.0,"filled_amount":0.0,"price":51000.0,"last_update_timestamp":1700000000900},
        {"instrument_name":"BTC-PERPETUAL","order_id":"146072","direction":"buy","order_type":"limit","amount":10.0,"filled_amount":0.0,"price":49000.0,"creation_timestamp":1700000001000}
    ]"#;
    const FILLS: &str = r#"[
        {"trade_id":"t-1","label":"S00A307k3x9q2m7d1p4OL","order_id":"146062","instrument_name":"BTC-PERPETUAL","direction":"buy","amount":10.0,"price":50000.5,"fee":0.0002,"fee_currency":"BTC","liquidity":"M","timestamp":1700000000100},
        {"trade_id":"t-3","label":"hand-placed-1","order_id":"146070","instrument_name":"BTC-PERPETUAL","direction":"sell","amount":10.0,"price":50001.0,"fee":0.0003,"fee_currency":"BTC","liquidity":"T","timestamp":1700000000300},
        {"trade_id":"t-4","label":"","order_id":"146071","instrument_name":"BTC-PERPETUAL","direction":"sell","amount":10.0,"price":50001.0,"fee":0.0003,"fee_currency":"BTC","liquidity":"T","timestamp":1700000000400},
        {"trade_id":"t-5","order_id":"146072","instrument_name":"BTC-PERPETUAL","direction":"buy","amount":10.0,"price":50001.0,"fee":0.0003,"fee_currency":"BTC","liquidity":"T","timestamp":1700000000500}
    ]"#;
    let mut pins = Pins::default();
    let table = vike_order_sessions::test_support::table();
    pins.pin(
        "open orders",
        json!(parse_open_orders(OPEN, &table).expect("rows")),
        OPEN_ORDER_REPORTS,
    );
    pins.pin("fills", json!(parse_user_trades(FILLS, &table).expect("rows")), FILL_REPORTS);
}

/// **A combo leg's fill** is read out of the settle currency's fills by its `combo_id` and OUR label: a leg row
/// under an empty label is not ours, and the combo book's net print (no `combo_id`) is never a leg.
#[test]
fn a_combo_legs_fill_by_label() {
    const LEGS: &str = r#"{"trades":[
        {"label":"S00A307k3x9q2m7d1p6OL","timestamp":1700000000100,"state":"filled","price":64451.5,"trade_id":"t-leg-1","direction":"sell","instrument_name":"BTC-20JUL26","amount":10.0,"order_id":"108338717926","combo_id":"BTC-FS-25DEC26_20JUL26","combo_trade_id":"t-net","fee":0.0,"fee_currency":"BTC","liquidity":"T"},
        {"label":"","timestamp":1700000000100,"state":"filled","price":65650.5,"trade_id":"t-leg-2","direction":"buy","instrument_name":"BTC-25DEC26","amount":10.0,"order_id":"108338717928","combo_id":"BTC-FS-25DEC26_20JUL26","combo_trade_id":"t-net","fee":0.0,"fee_currency":"BTC","liquidity":"T"},
        {"label":"S00A307k3x9q2m7d1p6OL","timestamp":1700000000100,"state":"filled","price":1199.0,"trade_id":"t-net","direction":"buy","instrument_name":"BTC-FS-25DEC26_20JUL26","amount":10.0,"order_id":"108338717925","fee":0.0,"fee_currency":"BTC","liquidity":"T"}
    ],"has_more":false}"#;
    const NO_TRADES: &str = r#"{"trades":[],"has_more":false}"#;
    let fake = FakeDeribit::spawn(vec![Session::Scripted(&[
        ("private/get_user_trades_by_currency", LEGS),
        ("private/get_user_trades_by_instrument", NO_TRADES),
    ])]);
    let recon = ReconcileClientDeribit::new(
        std::sync::Arc::new(client(&fake)),
        vike_order_sessions::test_support::table(),
    );
    let mut pins = Pins::default();
    pins.pin(
        "combo leg fills",
        json!(recon.fetch_fill_reports(0).expect("fills")),
        COMBO_LEG_REPORTS,
    );
}
