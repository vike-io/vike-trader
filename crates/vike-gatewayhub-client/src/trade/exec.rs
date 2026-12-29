//! [`ExecutionClientGateway`]: the `ExecutionClient` the tradehub's core drives when the venue is the
//! gatewayhub's.
//!
//! It is the `ExecutionClientActor` shape (`crates/vike-bridge-core/src/exec_actor.rs`) with a socket where the
//! venue thread was: `submit`, `cancel`, `modify` and `confirm` are **non-blocking channel sends** to
//! the link thread, which numbers the frame, writes it and keeps the ledger (`crate::trade::ledger`).
//!
//! # The fold thread's whole cost
//!
//! `submit` does what `ExecutionClientActor::submit` does and nothing else: ONE `exists()` stat of the HALT
//! sentinel (`vike_execution::halt::sentinel_engaged`), a clone of the request into a frame, and a channel
//! send. No serialization, no socket write, no lock: the cost the core-hop latency gate
//! (`crates/vike-core/tests/runtime_latency.rs`) measures does not move. `tests/trade/trade_text_gate.rs` pins
//! that `submit`/`cancel`/`modify` contain none of `serde_json`, `write` or `lock`.
//!
//! # The cause of a cancel
//!
//! The core's every cancel comes through the numbered doors, with the cause it is sent for (decision 0339). The
//! frame is the one a cancel always was: the cause rides BESIDE it to the link thread
//! (`TradeLeaseMessage::Cancel`), which notes it, and never reaches the wire. The lease then names the venue's
//! plain answer by it (`TradeLeaseShared::stamp_cancel_cause`). Still one channel send here, and nothing else.
//!
//! # No order may silently vanish
//!
//! A send that FAILS (the link thread has ended: a closed lease, a detached client) synthesizes the
//! same events `ExecutionClientActor` does for a dead channel - a terminal `OrderRejected` for a submit, a
//! NON-terminal `OrderCancelRejected` for a cancel - on the core's own lane, from the fold thread. A
//! frame that is accepted by the channel and then cannot be sent is the link thread's: the ledger's
//! NEVER-SENT rules.
//!
//! # The two traps of a `Box<dyn ExecutionClient<Sessions = OrderSessions> + Send>`
//!
//! `wire_id_for` and `adopt_restored` are implemented here, not left to the trait's defaults:
//! `vike_execution`'s boxed impl DELEGATES them (`crates/vike-execution/CLAUDE.md`), so a default here would
//! silently restore nothing for hyperliquid.
//!
//! # Keys
//!
//! Every door names its orders by key in `sessions`, the core's table, which is the lease's own
//! (`TradeLeaseShared::order_sessions`): a frame carries the keys and the link writes them as numbers
//! (`crate::proto::LeaseKeysOut`). A refusal here is published here, its error with it (the HALT file's, the lease that
//! has ended), and the door answers `Ok`: nothing is left for the caller to reject twice.

use std::sync::Arc;

use vike_execution::{ExecutionClient, RestoredOrder};
use vike_model::OrderCancelIntent;
use vike_model::OrderRequest;
use vike_model::events::{
    CancelCause, Event, OrderCancelRejected, OrderModifyRejected, OrderRejected,
};
use vike_model::orders::client_id::OrderIdKey;
use vike_order_sessions::OrderSessions;

use super::ids::Lookup;
use super::link::TradeLease;
use super::shared::{TradeLeaseMessage, TradeLeaseShared};
use crate::proto::{DetachPhase, TradeUp};
use crate::refusals::RefusalGatewayhubTrade;

/// Why a trigger modify was not sent: the daemon of this lease did not advertise
/// [`crate::proto::FEATURE_GATEWAY_TRADE_MODIFY_TRIGGER`].
const MODIFY_TRIGGER_UNADVERTISED: &str = "the gatewayhub of this account predates the trigger \
     modify (`gateway_trade_modify_trigger` not advertised), so nothing was sent and the order keeps its terms";

/// Whether `request` carries a term an older daemon would DROP and still send the order without (decision 0267):
/// an attribute, a percent trail, an adjustment, a hidden display (0), or a release the venue is to hold itself.
/// Every other order never reads the daemon's words, so a plain one takes no lock.
fn carries_attributes_terms(request: &OrderRequest) -> bool {
    request.attributes.is_some()
        || request.trail_percent.is_some()
        || request.adjust.is_some()
        || request.display_quantity == Some(0.0)
        || request.release.is_some()
}

/// The gatewayhub-backed `ExecutionClient`. Built by [`TradeLease::execution_client`]; holds the session
/// (and so the link) alive for as long as the core holds the client.
pub struct ExecutionClientGateway {
    session: TradeLease,
}

impl ExecutionClientGateway {
    pub(crate) fn new(session: TradeLease) -> Self {
        Self { session }
    }

    fn shared(&self) -> &TradeLeaseShared {
        self.session.shared()
    }

    /// Whether the HALT sentinel exists right now: one `exists()`, evaluated once per call.
    fn halt_engaged(&self) -> bool {
        vike_execution::halt::sentinel_engaged(self.shared().halt_path.as_deref())
    }

    /// Hand a command frame to the link thread. `false` = the link thread has ended.
    fn enqueue(&self, frame: TradeUp) -> bool {
        self.shared().tx.send(TradeLeaseMessage::Frame(Box::new(frame))).is_ok()
    }

    /// [`Self::enqueue`] of a cancel frame, with the cause the cancel is sent for beside it.
    fn enqueue_cancel(&self, frame: TradeUp, cause: CancelCause) -> bool {
        self.shared().tx.send(TradeLeaseMessage::Cancel(Box::new(frame), cause)).is_ok()
    }

    /// Deliver one synthesized event on the core's lane. A closed lane is `CoreGone`: the process is
    /// shutting down and there is nothing to deliver to.
    fn emit(&self, event: Event) {
        let _ = self.shared().events.blocking_send(event);
    }

    /// Why a command could not be enqueued, in the words the tradehub log and the GUI show.
    fn unavailable(&self) -> RefusalGatewayhubTrade {
        self.shared().unavailable()
    }

    /// The terminal reject of a submit refused here (the HALT file's refusal is
    /// `vike_execution::halt::halt_submit_rejected`).
    fn reject(&self, request: &OrderRequest, why: &RefusalGatewayhubTrade) {
        self.emit(Event::OrderRejected(OrderRejected {
            cause: None,
            order_client_id: request.order_client_id,
            timestamp: request.timestamp,
            error: why.checked_error().map(vike_errors::NestedError::new),
        }));
    }

    /// The advisory of a cancel that never left (the link thread has ended).
    fn cancel_rejected(&self, key: OrderIdKey, why: &RefusalGatewayhubTrade) {
        self.emit(Event::OrderCancelRejected(OrderCancelRejected {
            order_client_id: key,
            timestamp: 0,
            error: why.checked_error().map(vike_errors::NestedError::new),
        }));
    }

    /// The advisory of a modify refused here, as [`Self::reject`]'s.
    fn modify_rejected(&self, order: &OrderRequest, why: &RefusalGatewayhubTrade) {
        self.emit(Event::OrderModifyRejected(OrderModifyRejected {
            order_client_id: order.order_client_id,
            // stamped when made, `vike_bridge_core::rest::modify_answer_time`'s rule (a layer this crate may not link)
            timestamp: vike_model::now_ms(),
            denial: None,
            error: why.checked_error().map(vike_errors::NestedError::new),
        }));
    }

    /// The HALT gate of one submit: `true` = refused (the terminal reject is already emitted). The trading
    /// status's predicate at the HALT file's status, with no position: this boundary holds no book.
    fn halt_refuses(&self, request: &OrderRequest) -> bool {
        if !self.halt_engaged() {
            return false;
        }
        let status = vike_execution::halt::halt_file_status();
        let order = vike_risk::OrderShape::of_submit(request);
        if vike_risk::trading_status_admits(&status, order, None).is_err() {
            self.emit(vike_execution::halt::halt_submit_rejected(
                request.order_client_id,
                request.timestamp,
            ));
            return true;
        }
        // NEVER SILENT: this boundary can only check the caller-asserted flag, so an order leaving
        // while the operator believes the switch is engaged must be findable in the log. The target
        // and words are the bridge's own (`ExecutionClientActor::submit`): an operator greps one line.
        tracing::warn!(
            target: "vike_bridge_core::halt",
            order_client_id = %self.shared().order_sessions.display(request.order_client_id),
            symbol = %request.symbol,
            qty = request.qty,
            "HALT engaged: admitting a reduce_only submit so the operator can still get out. \
             This boundary trusts the flag - it cannot verify the order against a position."
        );
        false
    }

    /// The gatewayhub-word gate of one submit: `true` = refused (the terminal reject is already emitted). An order
    /// carrying an attributes-wave term goes only to a daemon that advertised it reads them; a plain order never
    /// asks (no lock on the fold thread for it).
    fn attributes_refused(&self, request: &OrderRequest) -> bool {
        if !carries_attributes_terms(request)
            || self.shared().has_feature(crate::proto::FEATURE_GATEWAY_TRADE_ORDER_ATTRIBUTES)
        {
            return false;
        }
        self.reject(request, &RefusalGatewayhubTrade::OrderAttributesUnadvertised);
        true
    }
}

impl ExecutionClient for ExecutionClientGateway {
    type Sessions = OrderSessions;

    fn submit(
        &mut self,
        request: &OrderRequest,
        _sessions: &Arc<OrderSessions>,
    ) -> Result<(), &'static str> {
        if self.halt_refuses(request) || self.attributes_refused(request) {
            return Ok(());
        }
        if !self.enqueue(TradeUp::Submit { command_sequence: 0, order: request.clone() }) {
            // The link thread has ended: the order never left, so the terminal reject the contract
            // requires is made here. (If even this send fails the core is gone.)
            let reason = self.unavailable();
            self.reject(request, &reason);
        }
        Ok(())
    }

    fn cancel(
        &mut self,
        key: OrderIdKey,
        sessions: &Arc<OrderSessions>,
        intent: OrderCancelIntent,
    ) -> Result<(), &'static str> {
        self.cancel_numbered(key, sessions, None, intent, CancelCause::User)
    }

    fn cancel_batch(
        &mut self,
        keys: &[OrderIdKey],
        sessions: &Arc<OrderSessions>,
        intent: OrderCancelIntent,
    ) -> Result<(), &'static str> {
        self.cancel_batch_numbered(keys, sessions, &[], intent, CancelCause::User)
    }

    /// The door the core's every cancel comes through (the engine sends by the numbered doors alone). The core's
    /// number of the order never leaves the core: the frame names the order by its key. Nor does `cause` leave this
    /// process: it goes to the link thread beside the frame (the module doc's "The cause of a cancel").
    fn cancel_numbered(
        &mut self,
        key: OrderIdKey,
        _sessions: &Arc<OrderSessions>,
        _order: Option<vike_execution::OrderCoreId>,
        intent: OrderCancelIntent,
        cause: CancelCause,
    ) -> Result<(), &'static str> {
        // Deliberately NOT halt-gated: a kill switch must let an operator reduce/exit.
        let frame = TradeUp::Cancel { command_sequence: 0, order_client_id: key, intent };
        if !self.enqueue_cancel(frame, cause) {
            let reason = self.unavailable();
            self.cancel_rejected(key, &reason);
        }
        Ok(())
    }

    /// [`Self::cancel_numbered`] of a batch, as ONE frame and for ONE cause.
    fn cancel_batch_numbered(
        &mut self,
        keys: &[OrderIdKey],
        _sessions: &Arc<OrderSessions>,
        _orders: &[Option<vike_execution::OrderCoreId>],
        intent: OrderCancelIntent,
        cause: CancelCause,
    ) -> Result<(), &'static str> {
        if keys.is_empty() {
            return Ok(());
        }
        // Deliberately NOT halt-gated, like the single door. ONE frame: the daemon fans it out per id
        // exactly as `ExecutionClientActor` does for a venue with no bulk lane.
        let frame =
            TradeUp::CancelBatch { command_sequence: 0, order_client_ids: keys.to_vec(), intent };
        if !self.enqueue_cancel(frame, cause) {
            let reason = self.unavailable();
            for &key in keys {
                self.cancel_rejected(key, &reason);
            }
        }
        Ok(())
    }

    fn modify(
        &mut self,
        order: &OrderRequest,
        _sessions: &Arc<OrderSessions>,
        new_qty: Option<f64>,
        new_price: Option<f64>,
    ) -> Result<(), &'static str> {
        // HALT (conservative, as `ExecutionClientActor::modify`): a modify can add size or chase price, so a halt
        // blocks it, and the block is ANNOUNCED with the non-terminal advisory, stamped when made.
        if self.halt_engaged() {
            let at = vike_model::now_ms();
            self.emit(vike_execution::halt::halt_modify_rejected(order.order_client_id, at));
            return Ok(());
        }
        let frame = TradeUp::Modify {
            command_sequence: 0,
            order: order.clone(),
            new_qty,
            new_price,
            new_trigger_price: None,
        };
        if !self.enqueue(frame) {
            let reason = self.unavailable();
            self.modify_rejected(order, &reason);
        }
        Ok(())
    }

    /// The trigger rides the same frame, to a daemon that ADVERTISED it reads the key
    /// ([`crate::proto::FEATURE_GATEWAY_TRADE_MODIFY_TRIGGER`]): an older one would drop it and move the limit
    /// alone, so the modify is refused here in words instead. HALT-gated as `modify`; the gatewayhub's
    /// bridge answers (or refuses) the rest.
    fn modify_trigger(
        &mut self,
        order: &OrderRequest,
        _sessions: &Arc<OrderSessions>,
        new_qty: Option<f64>,
        new_price: Option<f64>,
        new_trigger_price: f64,
    ) -> Result<(), &'static str> {
        if self.halt_engaged() {
            let at = vike_model::now_ms();
            self.emit(vike_execution::halt::halt_modify_rejected(order.order_client_id, at));
            return Ok(());
        }
        if !self.shared().has_feature(crate::proto::FEATURE_GATEWAY_TRADE_MODIFY_TRIGGER) {
            return Err(MODIFY_TRIGGER_UNADVERTISED);
        }
        let frame = TradeUp::Modify {
            command_sequence: 0,
            order: order.clone(),
            new_qty,
            new_price,
            new_trigger_price: Some(new_trigger_price),
        };
        if !self.enqueue(frame) {
            let reason = self.unavailable();
            self.modify_rejected(order, &reason);
        }
        Ok(())
    }

    fn submit_batch(
        &mut self,
        requests: &[OrderRequest],
        _sessions: &Arc<OrderSessions>,
    ) -> Result<(), &'static str> {
        // The HALT gate is per ORDER, exactly as the default fan-out through `submit` would have it;
        // what survives travels as ONE frame (split by the link thread if it is over the ceiling).
        let admitted: Vec<OrderRequest> = requests
            .iter()
            .filter(|r| !self.halt_refuses(r) && !self.attributes_refused(r))
            .cloned()
            .collect();
        if admitted.is_empty() {
            return Ok(());
        }
        if !self.enqueue(TradeUp::SubmitBatch { command_sequence: 0, orders: admitted.clone() }) {
            let reason = self.unavailable();
            for request in &admitted {
                self.reject(request, &reason);
            }
        }
        Ok(())
    }

    fn confirm(
        &mut self,
        key: OrderIdKey,
        _sessions: &Arc<OrderSessions>,
    ) -> Result<(), &'static str> {
        // NOT gated on HALT: a status confirm places no order. The re-query runs at the gatewayhub, off
        // this thread; the venue's authoritative terminal returns as an ordinary event.
        if !self.enqueue(TradeUp::Confirm { command_sequence: 0, order_client_id: key }) {
            tracing::debug!(
                order_client_id = %self.shared().order_sessions.display(key),
                "gatewayhub trade: confirm not sent (the lease has ended)"
            );
        }
        Ok(())
    }

    /// Phase one: raise the stop and return at once, join nothing. Idempotent with `detach`.
    fn begin_detach(&mut self) {
        self.shared().mark_stopping();
        let _ = self.shared().tx.send(TradeLeaseMessage::Detach(DetachPhase::Begin));
    }

    /// Phase two: flush what is queued (the shutdown policy's cancel sweep ran BEFORE phase one and
    /// is already ahead of this in the channel), say goodbye and end the link thread.
    fn detach(&mut self) {
        self.session.detach();
    }

    fn wire_id_for(&self, key: OrderIdKey, _sessions: &Arc<OrderSessions>) -> Option<OrderIdKey> {
        let ids = self.shared().wire_ids.read().unwrap_or_else(std::sync::PoisonError::into_inner);
        match ids.answer(key) {
            Lookup::Wire(wire) => Some(wire),
            Lookup::Echo => None,
            Lookup::Miss => {
                // An invariant violation: the composition root must prefetch every restored order client id
                // before the core is spawned. Loud, and not once per call: the restore asks per
                // restored entry. Once per ACCOUNT's lease (a process-wide flag hid every account's
                // miss after the first).
                if ids.first_miss() {
                    let account = &self.shared().account;
                    tracing::error!(
                        order_client_id = %self.shared().order_sessions.display(key),
                        account = %account.route_key,
                        "gatewayhub trade: wire_id_for asked about an order client id nobody prefetched - the \
                         restore would plan with an incomplete translation map (logged once per \
                         account)"
                    );
                }
                None
            }
        }
    }

    fn adopt_restored(&mut self, orders: &[RestoredOrder], _sessions: &Arc<OrderSessions>) {
        if orders.is_empty() {
            return;
        }
        // Fire and forget, queued like `submit` and FIFO with every later command, so a `cancel` sent
        // after this one sees the state. Idempotent: a re-send after a reconnect is harmless.
        let frame = super::mirror::adopt_restored_frame(orders);
        if !self.enqueue(frame) {
            tracing::warn!(
                count = orders.len(),
                "gatewayhub trade: restored orders could not be announced (the lease has ended)"
            );
        }
    }
}
