//! **The order hold**: a bound execution client that sends no order. It stands in front of the client a
//! start bound, so an arm whose order path is not proven at its tier serves its data and reconcile while
//! every order is refused here, before it can reach the venue.
//!
//! ONE type for the two holds that were twins (the owner's ruling: one `ExecutionClientOrdersHeld`): the
//! gatewayhub's fold of an arm answered `ArmingHeldBelowLive::OrdersHeld` (its former `OrdersHeldClient`) and vike-ibkr's
//! cpapi LIVE hold (its `HeldExec`, decision 0140 stage A). What told them apart is a parameter: the venue,
//! the account label and the reason every refusal carries, the sentence a strategy, the GUI and the journal
//! read. The log line is one wording for both, with the reason as a field.
//!
//! What it does, door by door:
//!
//! * **`submit`, `submit_batch`**: refused. One `error!` and a synthesized terminal `OrderRejected` per order,
//!   and the held client never sees it: no order may silently vanish, and none may leave.
//! * **`modify`, `modify_trigger`**: refused with a NON-terminal `OrderModifyRejected` in the same words, the
//!   HALT switch's shape (`crate::exec_actor::ExecutionClientActor`): a modify can add size, and the resting order, if
//!   any, keeps its terms. `modify_trigger` answers `Ok` after that refusal, not the trait's `Err`, whose words
//!   would say the venue cannot move a trigger (it can; the hold is why nothing moves).
//! * **every cancel door, and `confirm`**: delegated. A hold must never trap an operator in an order, and a
//!   confirm is a status read.
//! * **the lifecycle and the pure seams** (`share_order_sessions`, `begin_detach`, `detach`, `poll_events`, `on_bar`, `on_bar_sides`,
//!   `book_index`, `on_bar_sides_at`, `on_tick_quote_key`, `fill_at_close`, `on_contract_value`, `on_position`, `modify_semantics`,
//!   `wire_id_for`, `adopt_restored`, `wants_in_bar_facts`, `in_bar_facts`): delegated, each
//!   explicitly, because a trait default
//!   here would shadow the held client's override.
//!
//! A key the table did not give is the trait's `ORDER_KEY_NOT_IN_TABLE` at a refused door, said by the caller, as on
//! every client; a delegated door leaves that check to the held client.

use std::sync::Arc;

use vike_errors::ErrorEnum;
use vike_execution::{EventSender, ExecutionClient, RestoredOrder, render_order_key};
use vike_model::events::{Event, OrderModifyRejected, OrderRejected};
use vike_model::orders::client_id::OrderIdKey;
use vike_model::{OrderCancelIntent, OrderRequest};
use vike_order_sessions::OrderSessions;

/// A bound execution client that sends no order: see the module doc for each door.
pub struct ExecutionClientOrdersHeld {
    inner: Box<dyn ExecutionClient<Sessions = OrderSessions> + Send>,
    events: EventSender,
    venue: String,
    /// The account the client was bound for, for the log line (a label, never a credential).
    account: String,
    /// What every refused order and modify says: what happened, why, and that nothing was sent. Typed (decision
    /// 0319): its `checked_error()` is each refusal's `error`, written alone (the 4c step: an event carries no words).
    reason: Box<dyn ErrorEnum + Send>,
}

impl ExecutionClientOrdersHeld {
    /// Hold every order of `inner`, the client a start bound for `account` on `venue`; `events` is the lane
    /// the refusals are said on, and `reason` the refusal each one carries.
    pub fn new(
        inner: Box<dyn ExecutionClient<Sessions = OrderSessions> + Send>,
        events: EventSender,
        venue: impl Into<String>,
        account: impl Into<String>,
        reason: impl ErrorEnum + Send + 'static,
    ) -> Self {
        Self {
            inner,
            events,
            venue: venue.into(),
            account: account.into(),
            reason: Box::new(reason),
        }
    }

    /// Deliver one synthesized event. A closed lane means the core has exited (the process is shutting down), and
    /// there is nothing to deliver to.
    fn emit(&self, event: Event) {
        let _ = self.events.blocking_send(event);
    }

    /// The refusal of a submit (module doc).
    fn refuse_submit(&self, request: &OrderRequest) {
        tracing::error!(
            venue = %self.venue,
            account = %self.account,
            order_client_id = ?request.order_client_id,
            symbol = %request.symbol,
            reason = %self.reason,
            "{}: REFUSING submit — this account is mounted with every ORDER HELD, so the order is \
             rejected here and nothing reaches the venue",
            self.venue
        );
        let rejected = Event::OrderRejected(OrderRejected {
            cause: None,
            order_client_id: request.order_client_id,
            timestamp: request.timestamp,
            error: self.reason.checked_error().map(vike_errors::NestedError::new),
        });
        self.emit(rejected);
    }

    /// The refusal of a modify (module doc).
    fn refuse_modify(&self, order: &OrderRequest) {
        tracing::error!(
            venue = %self.venue,
            account = %self.account,
            order_client_id = ?order.order_client_id,
            reason = %self.reason,
            "{}: REFUSING modify — this account is mounted with every ORDER HELD; the resting \
             order, if any, is UNCHANGED",
            self.venue
        );
        let rejected = Event::OrderModifyRejected(OrderModifyRejected {
            order_client_id: order.order_client_id,
            timestamp: crate::rest::modify_answer_time(None),
            denial: None,
            error: self.reason.checked_error().map(vike_errors::NestedError::new),
        });
        self.emit(rejected);
    }
}

impl ExecutionClient for ExecutionClientOrdersHeld {
    type Sessions = OrderSessions;

    fn submit(
        &mut self,
        request: &OrderRequest,
        sessions: &Arc<OrderSessions>,
    ) -> Result<(), &'static str> {
        render_order_key(sessions, request.order_client_id)?;
        self.refuse_submit(request);
        Ok(())
    }
    /// ALL OR NOTHING on the key, as the trait's: one key the table did not give refuses none here (the caller does).
    fn submit_batch(
        &mut self,
        requests: &[OrderRequest],
        sessions: &Arc<OrderSessions>,
    ) -> Result<(), &'static str> {
        for request in requests {
            render_order_key(sessions, request.order_client_id)?;
        }
        for request in requests {
            self.refuse_submit(request);
        }
        Ok(())
    }
    fn modify(
        &mut self,
        order: &OrderRequest,
        sessions: &Arc<OrderSessions>,
        _new_qty: Option<f64>,
        _new_price: Option<f64>,
    ) -> Result<(), &'static str> {
        render_order_key(sessions, order.order_client_id)?;
        self.refuse_modify(order);
        Ok(())
    }
    /// Held exactly as [`Self::modify`]: the same `error!` and the same non-terminal refusal, never
    /// forwarded.
    fn modify_trigger(
        &mut self,
        order: &OrderRequest,
        sessions: &Arc<OrderSessions>,
        _new_qty: Option<f64>,
        _new_price: Option<f64>,
        _new_trigger_price: f64,
    ) -> Result<(), &'static str> {
        render_order_key(sessions, order.order_client_id)?;
        self.refuse_modify(order);
        Ok(())
    }
    fn cancel(
        &mut self,
        key: OrderIdKey,
        sessions: &Arc<OrderSessions>,
        intent: OrderCancelIntent,
    ) -> Result<(), &'static str> {
        self.inner.cancel(key, sessions, intent)
    }
    fn cancel_batch(
        &mut self,
        keys: &[OrderIdKey],
        sessions: &Arc<OrderSessions>,
        intent: OrderCancelIntent,
    ) -> Result<(), &'static str> {
        self.inner.cancel_batch(keys, sessions, intent)
    }
    fn confirm(
        &mut self,
        key: OrderIdKey,
        sessions: &Arc<OrderSessions>,
    ) -> Result<(), &'static str> {
        self.inner.confirm(key, sessions)
    }
    fn share_order_sessions(&mut self, sessions: &Arc<OrderSessions>) {
        self.inner.share_order_sessions(sessions);
    }
    fn begin_detach(&mut self) {
        self.inner.begin_detach();
    }
    fn detach(&mut self) {
        self.inner.detach();
    }
    fn poll_events(&mut self) -> Option<Event> {
        self.inner.poll_events()
    }
    fn has_events(&self) -> bool {
        self.inner.has_events()
    }
    fn mints_unique_trade_ids(&self) -> bool {
        self.inner.mints_unique_trade_ids()
    }
    fn on_bar(&mut self, bar: &vike_marketdata::Bar) {
        self.inner.on_bar(bar);
    }
    fn on_bar_sides(
        &mut self,
        bar: &vike_marketdata::Bar,
        sides: Option<&vike_marketdata::BarSides>,
    ) {
        self.inner.on_bar_sides(bar, sides);
    }
    fn book_index(&self, symbol: vike_marketdata::Symbol) -> Option<usize> {
        self.inner.book_index(symbol)
    }
    fn on_bar_sides_at(
        &mut self,
        book: usize,
        bar: &vike_marketdata::Bar,
        sides: Option<&vike_marketdata::BarSides>,
    ) {
        self.inner.on_bar_sides_at(book, bar, sides);
    }
    fn modify_semantics(&self) -> Option<vike_venues::ModifySemantics> {
        self.inner.modify_semantics()
    }
    fn wire_id_for(&self, key: OrderIdKey, sessions: &Arc<OrderSessions>) -> Option<OrderIdKey> {
        self.inner.wire_id_for(key, sessions)
    }
    fn adopt_restored(&mut self, orders: &[RestoredOrder], sessions: &Arc<OrderSessions>) {
        self.inner.adopt_restored(orders, sessions);
    }
    fn on_contract_value(
        &mut self,
        symbol: vike_marketdata::Symbol,
        value: vike_model::ContractValue,
    ) {
        self.inner.on_contract_value(symbol, value);
    }
    fn on_position(&mut self, symbol: vike_marketdata::Symbol, size: f64) {
        self.inner.on_position(symbol, size);
    }
    fn on_lot(&mut self, symbol: vike_marketdata::Symbol, lot: f64) {
        self.inner.on_lot(symbol, lot);
    }
    fn on_quote_rate(&mut self, symbol: vike_marketdata::Symbol, rate: f64) {
        self.inner.on_quote_rate(symbol, rate);
    }
    fn rest_restored(
        &mut self,
        order: &vike_model::OrderRecord,
        mark: Option<f64>,
        last_fill_n: u64,
    ) -> bool {
        self.inner.rest_restored(order, mark, last_fill_n)
    }
    fn on_tick_quote_key(
        &mut self,
        symbol: vike_marketdata::Symbol,
        bid: f64,
        ask: f64,
        timestamp: i64,
    ) {
        self.inner.on_tick_quote_key(symbol, bid, ask, timestamp);
    }
    fn fill_at_close(&mut self, keys: &[OrderIdKey], bar_width_ms: i64) {
        self.inner.fill_at_close(keys, bar_width_ms);
    }
    fn fill_at_open(&mut self, keys: &[OrderIdKey]) {
        self.inner.fill_at_open(keys);
    }
    fn hold_for_close(&mut self, hold: bool) {
        self.inner.hold_for_close(hold);
    }
    fn bars_closed(&mut self, close_ms: i64) {
        self.inner.bars_closed(close_ms);
    }
    fn wants_in_bar_facts(&self) -> bool {
        self.inner.wants_in_bar_facts()
    }
    fn in_bar_facts(
        &mut self,
        symbol: vike_marketdata::Symbol,
        order: OrderIdKey,
        facts: vike_model::InBarOrderFacts,
    ) {
        self.inner.in_bar_facts(symbol, order, facts);
    }
}

#[cfg(test)]
#[path = "orders_held_tests.rs"]
mod orders_held_tests;
