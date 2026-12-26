//! IB's error lane (trap 3): an advisory emits nothing, a refusal ends or answers the order it names, in IB's words.

use super::*;
use vike_bridge_core::refusals::RefusalBridgeCoreOrder;
use vike_bridge_core::rest::cancel_refused;
use vike_errors::ErrorEnum;

impl EventMapper {
    pub(crate) fn on_error(&mut self, code: i32, order_id: i32, msg: &str) -> Vec<Event> {
        match classify_code(code) {
            // Data-vs-Notice: advisory / connectivity / suppress → no order event (the transport
            // layer handles connectivity flag toggling; here we only avoid faking a terminal).
            CodeClass::ConnectivityLost | CodeClass::ConnectivityRestored => vec![],
            CodeClass::Warning | CodeClass::Suppress | CodeClass::Other => {
                self.log_notice(code, order_id, msg);
                vec![]
            }
            // IB refused a CANCEL: the caller hears it in IB's words, and the order is ended by nothing here (its end is
            // IB's status or its fill). An id this connection does not hold, or none, names nobody to answer.
            CodeClass::CancelRefusal => {
                let Some(key) = (order_id != 0).then(|| self.resolve(order_id, "")).flatten()
                else {
                    self.log_notice(code, order_id, msg);
                    return vec![];
                };
                let order_client_id = self.text(key);
                tracing::warn!(%order_client_id, order_id, code, msg, "ibkr: IB refused the cancel");
                self.cancels_written.remove(&order_id);
                vec![cancel_refused(key, RefusalOrderId::VenueRefused, ib_said(msg))]
            }
            // IB refused a MODIFY: the modify in flight is refused and the order keeps its terms. An id-less one is the
            // modify's only while exactly one is open; with none to refuse the code ends nothing.
            CodeClass::ModifyRefusal => {
                let refused = if order_id != 0 {
                    self.modifies.refuse_for_order(order_id, msg)
                } else {
                    self.modifies
                        .sole_open()
                        .and_then(|key| self.modifies.refuse_unattributed(key, msg))
                };
                if refused.is_none() {
                    self.log_notice(code, order_id, msg);
                }
                refused.into_iter().collect()
            }
            CodeClass::OrderRejection => {
                // An order-rejection-class error naming an order whose MODIFY is in flight refuses the modify; the
                // order itself keeps working at its old terms and must not be terminalized (`execution::modify`).
                if order_id != 0
                    && let Some(event) = self.modifies.refuse_for_order(order_id, msg)
                {
                    return vec![event];
                }
                // Direct resolution: IB's own notice names the order (ibapi 5's `Notice::request_id`, which the
                // socket pump passes on). A backend's own refusal of a place comes as `IbkrInbound::Refused` instead
                // ([`Self::on_refused`]).
                if let Some(key) = self.resolve(order_id, "") {
                    return self.refused(order_id, key, code, &ib_said(msg));
                }
                // Id-less path (no-order-vanishes fix): a notice with no order id (ibapi 4.2.0 dropped it; 5.2.0
                // copies only order-bound notices onto the stream, so this is now the backstop) arrives here as
                // `on_error(code, 0, msg)`, and is attributed to a still-unacked order. When EXACTLY ONE order is
                // unacked the rejection is unambiguously that order's → route it so the intent never silently
                // vanishes.
                //
                // ...but NOT while a modify is in flight: TWS answers a refused modify (error 201) the same
                // id-less way, so the notice may be the modify's and the unacked order innocent, and a
                // terminal `OrderRejected` on a live order is the one wrong answer that cannot be taken
                // back. With a modify open the notice is the modify's only when nothing else could own it
                // (no unacked order, exactly one modify open: a non-terminal `OrderModifyRejected`);
                // otherwise it is left unattributed - the modify ends unconfirmed at its bound, and an
                // unacked order is the submit-ack watchdog's.
                if order_id == 0 && self.modifies.any_open() {
                    if self.unacked.is_empty()
                        && let Some(key) = self.modifies.sole_open()
                        && let Some(event) = self.modifies.refuse_unattributed(key, msg)
                    {
                        return vec![event];
                    }
                } else if order_id == 0 && self.unacked.len() == 1 {
                    let oid = *self.unacked.iter().next().expect("len checked == 1");
                    if let Some(key) = self.resolve(oid, "") {
                        return self.refused(oid, key, code, &ib_said(msg));
                    }
                }
                // An id of an order that already ended here: IB's words came behind its end.
                if let Some(key) = self.ended_here(order_id).filter(|_| order_id != 0) {
                    Self::log_refusal_after_end(order_id, &self.text(key), code, msg);
                    return vec![];
                }
                // Zero or many unacked ⇒ we cannot attribute an id-less rejection without risking a
                // sibling order's state; an id that resolves to nothing names an order this connection does
                // not hold (never ours, or ended too long ago). Surface loudly, with IB's words; the core
                // submit-ack watchdog is the no-vanish backstop for an unacked order.
                tracing::warn!(
                    code,
                    order_id,
                    unacked = self.unacked.len(),
                    msg,
                    "unroutable IBKR order-rejection notice; relying on submit-ack watchdog"
                );
                vec![]
            }
        }
    }

    /// IB refused `order_client_id`'s order (`msg` is its words): logged once, here. Never acknowledged, it is the order's
    /// `OrderRejected`. ACKNOWLEDGED (a resting order IB refused after taking it, an iceberg's 201 0.3 s after its accept
    /// on paper 2026-11-09) the code alone ends NOTHING: the order may still rest at IB, and a local end of a live venue
    /// order is an orphan. Its end is IB's status (`on_order_status`), as an `OrderCanceled` (the engine's FSM drops a
    /// reject after `Accepted`) carrying these words, kept until that status comes ([`EventMapper::refusals`]). IB's end
    /// already in and held for these words (it came right after the accept, [`EventMapper::fresh_ends`]): it goes out now,
    /// carrying them. Held only for a fill's commission: the words are logged, never attached to it.
    pub(super) fn refused(
        &mut self,
        order_id: i32,
        key: OrderIdKey,
        code: i32,
        why: &dyn ErrorEnum,
    ) -> Vec<Event> {
        let order_client_id = self.text(key);
        let msg = why.to_string();
        // IB ended the order right after taking it and its words are the reason (`fresh_ends`): the end carries them.
        if self.fresh_ends.remove(&order_id).is_some() {
            tracing::warn!(
                order_client_id = %order_client_id,
                order_id,
                code,
                msg = msg.as_str(),
                "ibkr: IB refused the order it had just ended on its own: the end carries IB's words"
            );
            return self.end_over(order_id, key, CancelEnd::refused(why));
        }
        if self.held_cancels.contains_key(&order_id) {
            Self::log_refusal_after_end(order_id, &order_client_id, code, &msg);
            return vec![];
        }
        let resting = self.accepted.contains_key(key);
        tracing::warn!(order_client_id = %order_client_id, order_id, code, msg = msg.as_str(), resting, "ibkr: IB refused the order");
        if !resting {
            return self.reject(order_id, key, why);
        }
        let error = why.checked_error().map(vike_errors::NestedError::new);
        self.refusals.insert(order_id, OrderRefusal { words: msg, error, first_seen_ms: None });
        vec![]
    }

    /// A refusal the BACKEND says of an order it was handed (`IbkrInbound::Refused`: ours, or the gateway's answer to
    /// a POST, in [`crate::refusals::RefusalIbkrOrder`]'s words), stamped by its own outcome
    /// ([`crate::refusals::RefusalIbkrOrder::refusal`]). An id this connection no longer holds names nobody: logged.
    pub(crate) fn on_refused(
        &mut self,
        order_id: i32,
        why: &crate::refusals::RefusalIbkrOrder,
    ) -> Vec<Event> {
        let Some(key) = self.resolve(order_id, "") else {
            tracing::warn!(order_id, %why, "ibkr: the backend refused an order this connection does not hold");
            return vec![];
        };
        // No IB code: the words are the backend's.
        self.refused(order_id, key, 0, why)
    }

    /// IB's words on an order that end nothing: said once, so an order IB answers with nothing else shows what IB said
    /// (paper 2026-11-09: a `PEG MKT`, a `REL`, a `PEG BEST` and an activated `TRAIL` each drew one such notice and no
    /// status, and nothing logged it). An id-less notice names no order and is not said.
    fn log_notice(&self, code: i32, order_id: i32, msg: &str) {
        if order_id != 0 {
            let order_client_id = self
                .ids
                .order_key_of(order_id)
                .or_else(|| self.ended_here(order_id))
                .map(|key| self.text(key))
                .unwrap_or_default();
            tracing::info!(
                code,
                order_id,
                order_client_id = order_client_id.as_str(),
                msg,
                "ibkr: IB's notice on an order (not a refusal: it ends nothing)"
            );
        }
    }

    /// IB's refusal of an order whose end it had already sent: logged once naming the order, never attached to that end.
    fn log_refusal_after_end(order_id: i32, order_client_id: &OrderClientId, code: i32, msg: &str) {
        tracing::warn!(
            order_client_id = order_client_id.as_str(),
            order_id,
            code,
            msg,
            "ibkr: IB refused this order AFTER it said the order ended: logged only, the end stands as sent"
        );
    }

    /// Emit `OrderRejected` for `key`'s order and drop all per-order state (id map, unacked, accepted).
    pub(super) fn reject(
        &mut self,
        order_id: i32,
        key: OrderIdKey,
        why: &dyn ErrorEnum,
    ) -> Vec<Event> {
        self.note_ended(order_id, key);
        self.ids.forget(order_id);
        self.unacked.remove(&order_id);
        self.accepted.remove(key);
        self.retire_key(key);
        let rejected = Event::OrderRejected(OrderRejected {
            cause: None,
            order_client_id: key,
            timestamp: 0,
            error: why.checked_error().map(vike_errors::NestedError::new),
        });
        vec![rejected]
    }
}

/// IB's own words, carried as they are.
fn ib_said(msg: &str) -> RefusalBridgeCoreOrder {
    RefusalBridgeCoreOrder::Said { words: msg.to_string() }
}
