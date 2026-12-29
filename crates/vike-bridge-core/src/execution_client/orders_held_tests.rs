//! `ExecutionClientOrdersHeld`, door by door: every order and modify refused in its words with the held client
//! never asked, every other door handed to the held client with that client's answer.

use std::sync::{Arc, Mutex};
use vike_order_sessions::OrderSessions;

use super::*;
use crate::execution_drive::drain_ready;
use vike_execution::event_channel;
use vike_model::events::{CancelCause, OrderCanceled};
use vike_order_sessions::test_support::{key, keys, name, table};
use vike_venues::ModifySemantics;

const REASON: &str = "orders held: test";

/// The held client: names every door it is asked through, and answers the pure seams with values of its own.
#[derive(Clone, Default)]
struct Recorder(Arc<Mutex<Vec<String>>>);

impl Recorder {
    fn note(&self, door: impl Into<String>) {
        self.0.lock().unwrap().push(door.into());
    }
    fn doors(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }
}

impl ExecutionClient for Recorder {
    type Sessions = OrderSessions;

    fn submit(
        &mut self,
        request: &OrderRequest,
        _: &Arc<OrderSessions>,
    ) -> Result<(), &'static str> {
        self.note(format!("submit {}", name(request.order_client_id)));
        Ok(())
    }
    fn cancel(
        &mut self,
        key: OrderIdKey,
        _: &Arc<OrderSessions>,
        intent: OrderCancelIntent,
    ) -> Result<(), &'static str> {
        self.note(format!("cancel {} {intent:?}", name(key)));
        Ok(())
    }
    fn cancel_batch(
        &mut self,
        keys: &[OrderIdKey],
        _: &Arc<OrderSessions>,
        intent: OrderCancelIntent,
    ) -> Result<(), &'static str> {
        self.note(format!("cancel_batch {} {intent:?}", joined(keys)));
        Ok(())
    }
    fn modify(
        &mut self,
        order: &OrderRequest,
        _: &Arc<OrderSessions>,
        _: Option<f64>,
        _: Option<f64>,
    ) -> Result<(), &'static str> {
        self.note(format!("modify {}", name(order.order_client_id)));
        Ok(())
    }
    fn modify_trigger(
        &mut self,
        order: &OrderRequest,
        _: &Arc<OrderSessions>,
        _: Option<f64>,
        _: Option<f64>,
        _: f64,
    ) -> Result<(), &'static str> {
        self.note(format!("modify_trigger {}", name(order.order_client_id)));
        Ok(())
    }
    fn confirm(&mut self, key: OrderIdKey, _: &Arc<OrderSessions>) -> Result<(), &'static str> {
        self.note(format!("confirm {}", name(key)));
        Ok(())
    }
    fn begin_detach(&mut self) {
        self.note("begin_detach");
    }
    fn detach(&mut self) {
        self.note("detach");
    }
    fn poll_events(&mut self) -> Option<Event> {
        self.note("poll_events");
        Some(Event::OrderCanceled(OrderCanceled {
            order_client_id: key("polled"),
            timestamp: 0,
            error: None,
            cause: CancelCause::Venue,
            filled_qty: None,
        }))
    }
    fn on_bar(&mut self, bar: &vike_marketdata::Bar) {
        self.note(format!("on_bar {}", bar.timestamp));
    }
    fn on_bar_sides(
        &mut self,
        bar: &vike_marketdata::Bar,
        _sides: Option<&vike_marketdata::BarSides>,
    ) {
        self.note(format!("on_bar_sides {}", bar.timestamp));
    }
    fn book_index(&self, _symbol: vike_marketdata::Symbol) -> Option<usize> {
        Some(3)
    }
    fn on_bar_sides_at(
        &mut self,
        book: usize,
        bar: &vike_marketdata::Bar,
        _sides: Option<&vike_marketdata::BarSides>,
    ) {
        self.note(format!("on_bar_sides_at {book} {}", bar.timestamp));
    }
    fn modify_semantics(&self) -> Option<ModifySemantics> {
        Some(ModifySemantics::InPlaceRemaining)
    }
    fn wire_id_for(&self, key: OrderIdKey, _: &Arc<OrderSessions>) -> Option<OrderIdKey> {
        Some(vike_order_sessions::test_support::key(&format!("wire-{}", name(key))))
    }
    fn adopt_restored(&mut self, orders: &[RestoredOrder], _: &Arc<OrderSessions>) {
        self.note(format!("adopt_restored {}", orders.len()));
    }
    fn on_contract_value(
        &mut self,
        symbol: vike_marketdata::Symbol,
        _value: vike_model::ContractValue,
    ) {
        self.note(format!("on_contract_value {symbol}"));
    }
    fn on_position(&mut self, symbol: vike_marketdata::Symbol, size: f64) {
        self.note(format!("on_position {} {size}", symbol.as_str()));
    }
    fn rest_restored(
        &mut self,
        order: &vike_model::OrderRecord,
        mark: Option<f64>,
        last_fill_n: u64,
    ) -> bool {
        self.note(format!(
            "rest_restored {} {mark:?} {last_fill_n}",
            name(order.request.order_client_id)
        ));
        true
    }
    fn on_tick_quote_key(
        &mut self,
        symbol: vike_marketdata::Symbol,
        _bid: f64,
        _ask: f64,
        timestamp: i64,
    ) {
        self.note(format!("on_tick_quote_key {symbol} {timestamp}"));
    }
    fn fill_at_close(&mut self, keys: &[OrderIdKey], bar_width_ms: i64) {
        self.note(format!("fill_at_close {} {bar_width_ms}", joined(keys)));
    }
    fn fill_at_open(&mut self, keys: &[OrderIdKey]) {
        self.note(format!("fill_at_open {}", joined(keys)));
    }
    fn hold_for_close(&mut self, hold: bool) {
        self.note(format!("hold_for_close {hold}"));
    }
    fn bars_closed(&mut self, close_ms: i64) {
        self.note(format!("bars_closed {close_ms}"));
    }
    fn wants_in_bar_facts(&self) -> bool {
        self.note("wants_in_bar_facts");
        true
    }
    fn in_bar_facts(
        &mut self,
        symbol: vike_marketdata::Symbol,
        order: OrderIdKey,
        _: vike_model::InBarOrderFacts,
    ) {
        self.note(format!("in_bar_facts {symbol} {}", name(order)));
    }
}

/// The orders' texts in the test table, comma-joined.
fn joined(keys: &[OrderIdKey]) -> String {
    keys.iter().map(|&k| name(k).to_string()).collect::<Vec<_>>().join(",")
}

type Lane = tokio::sync::mpsc::Receiver<vike_execution::Ingest>;

fn held() -> (ExecutionClientOrdersHeld, Recorder, Lane) {
    let (events, lane) = event_channel(16);
    let inner = Recorder::default();
    // any typed refusal: the hold carries its error, which renders its words
    let reason = crate::refusals::RefusalBridgeCoreOrder::Said { words: REASON.to_string() };
    let client =
        ExecutionClientOrdersHeld::new(Box::new(inner.clone()), events, "test", "acct-1", reason);
    (client, inner, lane)
}

/// The error of [`held`]'s refusal, which renders [`REASON`].
fn said_reason() -> Option<vike_errors::ErrorCode> {
    crate::refusals::RefusalBridgeCoreOrder::Said { words: REASON.to_string() }.checked_error()
}

fn order(order_client_id: &str) -> OrderRequest {
    OrderRequest {
        timestamp: 7,
        ..crate::execution_drive::limit(
            vike_model::Venue::Sim,
            order_client_id,
            "BTCUSDT",
            0.01,
            50_000.0,
        )
    }
}

#[test]
fn every_submit_is_rejected_in_its_words_and_never_reaches_the_held_client() {
    let (mut client, inner, mut lane) = held();
    assert_eq!(client.submit(&order("c1"), &table()), Ok(()));
    assert_eq!(client.submit_batch(&[order("c2"), order("c3")], &table()), Ok(()));
    let said: Vec<_> = drain_ready(|| lane.try_recv().ok())
        .into_iter()
        .map(|event| match event {
            Event::OrderRejected(r) => {
                assert_eq!(
                    (r.error.map(vike_errors::NestedError::written), r.timestamp),
                    (said_reason(), 7)
                );
                assert!(r.error.is_some(), "the hold's refusal carries its error");
                r.order_client_id
            }
            other => panic!("a held submit says OrderRejected, got {other:?}"),
        })
        .collect();
    assert_eq!(said, keys(&["c1", "c2", "c3"]));
    assert!(inner.doors().is_empty(), "nothing reached the held client: {:?}", inner.doors());
}

#[test]
fn every_modify_is_refused_non_terminally_and_never_reaches_the_held_client() {
    let (mut client, inner, mut lane) = held();
    let before = vike_model::now_ms();
    assert_eq!(client.modify(&order("c1"), &table(), Some(1.0), Some(2.0)), Ok(()));
    assert_eq!(client.modify_trigger(&order("c2"), &table(), None, None, 3.0), Ok(()));
    let said: Vec<_> = drain_ready(|| lane.try_recv().ok())
        .into_iter()
        .map(|event| match event {
            Event::OrderModifyRejected(r) => {
                assert_eq!(r.error.map(vike_errors::NestedError::written), said_reason());
                assert!(r.error.is_some(), "the hold's refusal carries its error");
                // a modify's answer is stamped when made, never at the order's creation (its 7)
                assert!(r.timestamp >= before, "{}", r.timestamp);
                r.order_client_id
            }
            other => panic!("a held modify says OrderModifyRejected, got {other:?}"),
        })
        .collect();
    assert_eq!(said, keys(&["c1", "c2"]));
    assert!(inner.doors().is_empty(), "nothing reached the held client: {:?}", inner.doors());
}

#[test]
fn every_other_door_is_the_held_clients_own() {
    let (mut client, inner, mut lane) = held();
    let sessions = table();
    assert_eq!(client.cancel(key("c2"), &sessions, OrderCancelIntent::RiskOff), Ok(()));
    let both = keys(&["a", "b"]);
    assert_eq!(client.cancel_batch(&both, &sessions, OrderCancelIntent::Routine), Ok(()));
    assert_eq!(client.confirm(key("c3"), &sessions), Ok(()));
    client.begin_detach();
    client.detach();
    assert!(client.poll_events().is_some(), "the held client's polled event comes back");
    let bar = vike_marketdata::Bar {
        timestamp: 5,
        open: 1.0,
        high: 1.0,
        low: 1.0,
        close: 1.0,
        volume: 0.0,
        symbol: None,
    };
    client.on_bar(&bar);
    client.on_bar_sides(&bar, None);
    assert_eq!(client.book_index(vike_marketdata::Symbol::new("BTCUSDT")), Some(3));
    client.on_bar_sides_at(3, &bar, None);
    client.adopt_restored(&[RestoredOrder::new(key("c4"), "BTCUSDT")], &sessions);
    client.on_contract_value(
        vike_marketdata::Symbol::new("c6"),
        vike_model::ContractValue::default(),
    );
    client.on_position(vike_marketdata::Symbol::new("BTCUSDT"), 2.0);
    let restored = vike_model::OrderRecord::new(vike_model::OrderRequest {
        order_client_id: key("c9"),
        ..Default::default()
    });
    assert!(
        client.rest_restored(&restored, Some(1.5), 4),
        "the held client's answer, not the default"
    );
    client.on_tick_quote_key("BTCUSDT".into(), 1.0, 2.0, 6);
    client.fill_at_close(&keys(&["c7"]), 8);
    client.fill_at_open(&keys(&["c8"]));
    client.hold_for_close(true);
    client.bars_closed(9);
    assert!(client.wants_in_bar_facts(), "the held client's answer, not the default `false`");
    client.in_bar_facts("BTCUSDT".into(), key("c10"), Default::default());
    assert_eq!(client.modify_semantics(), Some(ModifySemantics::InPlaceRemaining));
    assert_eq!(client.wire_id_for(key("c5"), &sessions), Some(key("wire-c5")));
    assert_eq!(
        inner.doors(),
        [
            "cancel c2 RiskOff",
            "cancel_batch a,b Routine",
            "confirm c3",
            "begin_detach",
            "detach",
            "poll_events",
            "on_bar 5",
            "on_bar_sides 5",
            "on_bar_sides_at 3 5",
            "adopt_restored 1",
            "on_contract_value c6",
            "on_position BTCUSDT 2",
            "rest_restored c9 Some(1.5) 4",
            "on_tick_quote_key BTCUSDT 6",
            "fill_at_close c7 8",
            "fill_at_open c8",
            "hold_for_close true",
            "bars_closed 9",
            "wants_in_bar_facts",
            "in_bar_facts BTCUSDT c10",
        ]
    );
    assert!(drain_ready(|| lane.try_recv().ok()).is_empty(), "the hold says nothing for them");
}

/// **A key the table did not give is the trait's answer** (N5″-5): a refused door says nothing for it, the caller
/// does, and the held client is never asked.
#[test]
fn a_key_the_table_did_not_give_is_the_traits_answer_and_nothing_is_said() {
    let (mut client, inner, mut lane) = held();
    // A foreign number no parse of this table gave.
    let stranger = OrderIdKey::from_numbers(
        vike_model::orders::client_id::FOREIGN_SESSION,
        1_000_000,
        vike_model::orders::client_id::OrderIdSuffix::NONE,
    )
    .expect("a foreign key carries no suffix");
    let elsewhere = OrderRequest { order_client_id: stranger, ..order("elsewhere") };
    let sessions = table();
    let not_in_table = Err(vike_execution::ORDER_KEY_NOT_IN_TABLE);
    assert_eq!(client.submit(&elsewhere, &sessions), not_in_table);
    assert_eq!(client.submit_batch(&[order("c1"), elsewhere.clone()], &sessions), not_in_table);
    assert_eq!(client.modify(&elsewhere, &sessions, Some(1.0), None), not_in_table);
    assert!(
        drain_ready(|| lane.try_recv().ok()).is_empty(),
        "a stranger's key: the caller says it, and a batch holding one refuses none here"
    );
    assert!(inner.doors().is_empty(), "nothing reached the held client: {:?}", inner.doors());
}
