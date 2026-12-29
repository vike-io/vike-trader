//! The cancel and modify doors' bodies: the order found by the core's number or its name, HALT's refusal, the
//! price the FSM moves, and the answer named as the core named the order.

use vike_execution::execution_engine::ADJUSTABLE_MODIFY_REASON;
use vike_model::events::{Event, OrderCanceled, OrderModified};
use vike_model::orders::client_id::OrderIdKey;
use vike_model::{OrderKind, OrderRequest};

use super::ExecutionClientPaper;
use crate::refusals::RefusalPaperOrder;

/// Why a trigger modify of a resting order of `kind` is refused, in the engine's words, or `None`: an adjustable
/// stop's (`adjusting`) never moves, a trailing kind has no trigger to move in place, and a kind with no trigger (a
/// stop-limit or take-profit released as its `Limit` among them) has none to move.
fn trigger_modify_refusal(kind: OrderKind, adjusting: bool) -> Option<&'static str> {
    if adjusting {
        return Some(ADJUSTABLE_MODIFY_REASON);
    }
    match kind {
        OrderKind::StopLimit | OrderKind::TakeProfit | OrderKind::Stop => None,
        OrderKind::Trailing | OrderKind::TrailingLimit | OrderKind::TrailingTakeProfit => {
            Some(vike_execution::execution_engine::TRAILING_MODIFY_REASON)
        }
        _ => Some(vike_execution::execution_engine::TRIGGER_MODIFY_NO_TRIGGER_REASON),
    }
}

/// Whether a resting order of `kind` is a trailing one, which a modify moves no price of.
fn trailing(kind: OrderKind) -> bool {
    matches!(kind, OrderKind::Trailing | OrderKind::TrailingLimit | OrderKind::TrailingTakeProfit)
}

impl ExecutionClientPaper {
    /// The end of a cancel of `order_client_id`, out of the book already (`ended`: it rested, or a combo of that name
    /// did): its marks, its links and the held exits it leaves, then its `OrderCanceled`, named by the core's number of
    /// it (`order`) when it rested under one and stating `cause`, the cause its cancel was sent for.
    pub(super) fn end_canceled(
        &mut self,
        order_client_id: OrderIdKey,
        ended: bool,
        order: Option<vike_execution::OrderCoreId>,
        cause: vike_model::events::CancelCause,
    ) {
        self.drop_marks_if_idle(); // last combo gone => its marks go with it
        // its deadline left with it, by its number (`unrest`); a combo holds none (GTC only, `combo_refusal`)
        self.contingency.remove(order_client_id);
        self.refresh_held();
        if ended {
            let canceled = Event::OrderCanceled(OrderCanceled {
                order_client_id,
                timestamp: 0,
                error: None,
                cause,
                filled_qty: None,
            });
            self.emit_numbered(canceled, order);
        }
    }

    /// The place in `pending` of the order a modify names: by the core's number of it when the caller has one and the
    /// book holds the order under it, else the first resting order of its name (an order its submit gave no number).
    fn resting_at(
        &self,
        order_client_id: OrderIdKey,
        number: Option<vike_execution::OrderCoreId>,
    ) -> Option<usize> {
        if let Some(e) = number.and_then(|n| self.ids.iter().find(|e| e.2 == Some(n))) {
            return self.pending.iter().position(|o| o.qid == e.0);
        }
        let ids = &self.ids;
        self.pending.iter().position(|o| super::id_in(ids, o.qid) == Some(order_client_id))
    }

    /// [`ExecutionClient::modify`]'s body, the order found and answered by `number` when the core numbered it
    /// ([`ExecutionClient::modify_numbered`]); one sent on the quote clock under the opt-in latency gate waits in
    /// flight and lands by [`Self::modify_now`] (`client/latency.rs`).
    pub(super) fn modify_resting(
        &mut self,
        order: &OrderRequest,
        number: Option<vike_execution::OrderCoreId>,
        new_qty: Option<f64>,
        new_price: Option<f64>,
    ) {
        if self.terms.is_some() && self.hold_modify(order, number, (new_qty, new_price, None)) {
            return;
        }
        self.modify_now(order, number, new_qty, new_price);
    }

    /// [`Self::modify_resting`] as it reaches the book.
    pub(super) fn modify_now(
        &mut self,
        order: &OrderRequest,
        number: Option<vike_execution::OrderCoreId>,
        new_qty: Option<f64>,
        new_price: Option<f64>,
    ) {
        if self.halt_engaged() {
            let refused =
                vike_execution::halt::halt_modify_rejected(order.order_client_id, order.timestamp);
            self.emit_as(refused, number);
            return;
        }
        let order_client_id = order.order_client_id;
        let Some(at) = self.resting_at(order_client_id, number) else { return };
        // marked as every edit marks the book, a refused one too
        let kind = self.pending.edit(&mut self.busy)[at].kind;
        // a trailing order has no price to move, and what a modify of its trail or its limit
        // offset moves is not named; an adjustable stop's price may already be its target's:
        // refused whole, non-terminal, so it keeps its terms
        let refused = if order.adjust.is_some() {
            Some(RefusalPaperOrder::AdjustableModify)
        } else {
            trailing(kind).then_some(RefusalPaperOrder::TrailingModify)
        };
        if new_price.is_some()
            && let Some(why) = refused
        {
            let refused = Event::OrderModifyRejected(vike_model::events::OrderModifyRejected {
                order_client_id,
                timestamp: order.timestamp,
                denial: None,
                error: crate::refusals::refusal_error(&why),
            });
            self.emit_as(refused, number);
            return;
        }
        self.modify_terms_at(at, new_qty, new_price);
        let modified = Event::OrderModified(OrderModified {
            order_client_id,
            venue_order_id: None,
            new_qty,
            new_price,
            new_trigger_price: None,
            timestamp: 0,
        });
        self.emit_as(modified, number);
    }

    /// **The resting order at `at` moved to `new_qty` and `new_price`**, the book's one move of a modify
    /// ([`Self::modify_now`], [`Self::modify_in_place`]; the core's record of it is
    /// `vike_execution::execution_engine::OrderRegistry::modify_terms_at`): its size, and the price its FSM moves too. A
    /// size raised joins the back of its level again (`book_fill.rs`'s queue), as on every venue.
    ///
    /// How often: once per modify that reaches the book and is not refused.
    fn modify_terms_at(&mut self, at: usize, new_qty: Option<f64>, new_price: Option<f64>) {
        let Some(resting) = self.pending.edit(&mut self.busy).get_mut(at) else { return };
        let raised = new_qty.is_some_and(|q| q > resting.size).then_some(resting.qid);
        if let Some(q) = new_qty {
            resting.size = q;
        }
        if let Some(p) = new_price {
            // The price the order's FSM moves too (`vike_model::modified_price_is_trigger`): a
            // stop's trigger, every other kind's limit. An untriggered stop-limit or take-profit
            // keeps its trigger in `price` and its limit in `limit` (so a modified
            // market-if-touched gains a limit, as the FSM's request does); one released as a
            // `Limit` keeps its limit in `price`.
            match resting.kind {
                OrderKind::StopLimit | OrderKind::TakeProfit => resting.limit = Some(p),
                _ => resting.price = Some(p),
            }
        }
        if let Some(qid) = raised.filter(|_| self.book_options()) {
            self.requeue(qid);
        }
    }

    /// [`ExecutionClient::modify_numbered_in_place`]'s body: [`Self::modify_now`]'s move of the order the core numbered
    /// `number`, made with no `OrderModified` queued (the core writes the terms into its record itself), where that
    /// modify would move it and queue nothing else: no opt-in terms (so no latency hold and no queue to rejoin), no
    /// halt file to read, an order that is no adjustable stop, resting here, of a kind that is no trailing one. `false`,
    /// nothing done, anywhere else: the core then sends the modify, which this book answers as ever.
    ///
    /// How often: once per modify a history core makes in place.
    pub(super) fn modify_in_place(
        &mut self,
        order: &OrderRequest,
        number: vike_execution::OrderCoreId,
        new_qty: Option<f64>,
        new_price: Option<f64>,
    ) -> bool {
        if self.terms.is_some() || self.halt_path.is_some() || order.adjust.is_some() {
            return false;
        }
        let Some(at) = self.resting_at(order.order_client_id, Some(number)) else { return false };
        if self.pending.get(at).is_none_or(|resting| trailing(resting.kind)) {
            return false;
        }
        self.modify_terms_at(at, new_qty, new_price);
        true
    }

    /// [`ExecutionClient::modify_trigger`]'s body, the order found and answered by `number` when the core numbered it
    /// ([`ExecutionClient::modify_trigger_numbered`]); one sent on the quote clock under the opt-in latency gate is
    /// judged now ([`trigger_modify_refusal`]) and lands by [`Self::modify_trigger_now`] (`client/latency.rs`).
    pub(super) fn modify_trigger_resting(
        &mut self,
        order: &OrderRequest,
        number: Option<vike_execution::OrderCoreId>,
        new_qty: Option<f64>,
        new_price: Option<f64>,
        new_trigger_price: f64,
    ) -> Result<(), &'static str> {
        if self.terms.is_some() {
            let refusal = self.trigger_refusal_now(order, number);
            if refusal.is_none()
                && self.hold_modify(order, number, (new_qty, new_price, Some(new_trigger_price)))
            {
                return Ok(());
            }
        }
        self.modify_trigger_now(order, number, new_qty, new_price, new_trigger_price)
    }

    /// Why the order a trigger modify names, as it rests now, refuses it ([`trigger_modify_refusal`]), or `None`
    /// (nothing rests under it: the door's no-op).
    fn trigger_refusal_now(
        &self,
        order: &OrderRequest,
        number: Option<vike_execution::OrderCoreId>,
    ) -> Option<&'static str> {
        let at = self.resting_at(order.order_client_id, number)?;
        trigger_modify_refusal(self.pending[at].kind, order.adjust.is_some())
    }

    /// [`Self::modify_trigger_resting`] as it reaches the book.
    pub(super) fn modify_trigger_now(
        &mut self,
        order: &OrderRequest,
        number: Option<vike_execution::OrderCoreId>,
        new_qty: Option<f64>,
        new_price: Option<f64>,
        new_trigger_price: f64,
    ) -> Result<(), &'static str> {
        if self.halt_engaged() {
            let refused =
                vike_execution::halt::halt_modify_rejected(order.order_client_id, order.timestamp);
            self.emit_as(refused, number);
            return Ok(());
        }
        let order_client_id = order.order_client_id;
        let Some(at) = self.resting_at(order_client_id, number) else {
            return Ok(());
        };
        let resting = &mut self.pending.edit(&mut self.busy)[at];
        if let Some(why) = trigger_modify_refusal(resting.kind, order.adjust.is_some()) {
            return Err(why);
        }
        if matches!(resting.kind, OrderKind::StopLimit | OrderKind::TakeProfit)
            && let Some(p) = new_price
        {
            resting.limit = Some(p);
        }
        resting.price = Some(new_trigger_price);
        if let Some(q) = new_qty {
            resting.size = q;
        }
        let modified = Event::OrderModified(OrderModified {
            order_client_id,
            venue_order_id: None,
            new_qty,
            new_price,
            new_trigger_price: Some(new_trigger_price),
            timestamp: 0,
        });
        self.emit_as(modified, number);
        Ok(())
    }
}
