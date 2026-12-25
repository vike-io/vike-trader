//! The orders the mapper holds: their keys and texts, the ends held for IB's words, the submits and executions watched,
//! the symbol a fill carries (trap 7) and the modifies in flight.

use super::*;

impl EventMapper {
    /// The order client id `key` names, in the table this mapper's keys are of: what an event carries and a log line says.
    pub(super) fn text(&self, key: OrderIdKey) -> OrderClientId {
        self.ids.sessions().render(key)
    }

    /// The key of the `orderRef` of a venue row that BINDS an order (it need not be bound yet): the parse of this
    /// bridge's open-order decoders (`OrderVenueIdAllocator::resolve` is the one of a row that only resolves).
    pub(super) fn key_of_ref(&self, order_ref: &str) -> OrderIdKey {
        self.ids.sessions().parse(order_ref)
    }

    /// The key of `order_id` if it ended on this connection lately ([`EventMapper::ended`]).
    pub(super) fn ended_here(&self, order_id: i32) -> Option<OrderIdKey> {
        self.ended.iter().rev().find(|(id, _)| *id == order_id).map(|(_, key)| *key)
    }

    /// The loop asked the venue to cancel `order_id`: its end is the answer, not IB's own, and goes out at once.
    pub(crate) fn note_cancel_sent(&mut self, order_id: i32) {
        self.fresh_accepts.remove(&order_id);
    }

    /// The loop WROTE the cancel of `order_id`: until IB answers it here ([`EventMapper::cancels_written`]), a stream that
    /// dies leaves it of unknown outcome.
    pub(crate) fn note_cancel_written(&mut self, order_id: i32) {
        self.cancels_written.insert(order_id);
    }

    /// The orders of the written cancels IB has not answered (an order no longer bound names nobody), each its key,
    /// taken once: the stream died, and each is OUTCOME UNKNOWN (decision 0303).
    pub(crate) fn take_unanswered_cancels(&mut self) -> Vec<OrderIdKey> {
        std::mem::take(&mut self.cancels_written)
            .into_iter()
            .filter_map(|order_id| self.ids.order_key_of(order_id))
            .collect()
    }

    /// When to hold `order_id`'s end for IB's words: an order this connection placed, accepted less than
    /// [`FRESH_END_WINDOW_MS`] ago, not asked to cancel, with nothing filled or waiting for its commission. The answer is
    /// the hold's start.
    pub(super) fn hold_fresh_end(&mut self, order_id: i32) -> Option<i64> {
        let now = self.clock_ms?;
        let accepted_at = self.fresh_accepts.remove(&order_id)?;
        let untraded = self.fill_state.get(&order_id).is_none_or(|st| st.filled == 0.0)
            && !self.has_unjoined(order_id);
        (now.saturating_sub(accepted_at) <= FRESH_END_WINDOW_MS && untraded).then_some(now)
    }

    /// `order_id` (`key`) ended on this connection: its refusal words are moot, and a refusal arriving later is logged
    /// naming it ([`EventMapper::ended`]).
    pub(super) fn note_ended(&mut self, order_id: i32, key: OrderIdKey) {
        self.refusals.remove(&order_id);
        self.fresh_accepts.remove(&order_id);
        self.cancels_written.remove(&order_id);
        if self.ended.len() >= MAX_RECENT_FINISHED {
            self.ended.pop_front();
        }
        self.ended.push_back((order_id, key));
    }

    /// Give up on IB's words for an accepted order whose status has said nothing for `wait_ms`: the order is LEFT LIVE
    /// (it may still rest at IB; the reconcile pass judges it) and the notice is logged. Clockless like
    /// [`EventMapper::release_held_cancels`], called on the same cadence with the same bound.
    pub(crate) fn expire_refusals(&mut self, now_ms: i64, wait_ms: i64) {
        let mut due: Vec<i32> = Vec::new();
        for (order_id, r) in self.refusals.iter_mut() {
            if now_ms.saturating_sub(*r.first_seen_ms.get_or_insert(now_ms)) >= wait_ms {
                due.push(*order_id);
            }
        }
        due.sort_unstable();
        for order_id in due {
            let Some(r) = self.refusals.remove(&order_id) else { continue };
            let order_client_id =
                self.ids.order_key_of(order_id).map(|key| self.text(key)).unwrap_or_default();
            tracing::warn!(
                order_client_id = order_client_id.as_str(),
                order_id,
                msg = %r.words,
                waited_ms = wait_ms,
                "ibkr: IB refused this order but no status of IB's says it ended: it is LEFT LIVE (it may still rest \
                 at IB); the reconcile pass judges it"
            );
        }
    }

    /// Record that `order_id` was submitted (called by the exec loop right after `bind`, before
    /// `place_order`). It stays "unacked" until the order goes active or terminal — this is the
    /// population an id-less async order-rejection is attributed to (see `on_error`). Also seeds
    /// `fill_state` with the requested `total_qty` so `on_commission_report` can tell a partial
    /// fill from the one that completes the order.
    pub(crate) fn on_submit(&mut self, order_id: i32, total_qty: f64) {
        self.unacked.insert(order_id);
        self.fill_state.insert(
            order_id,
            FillState { total: total_qty, qty: total_qty, filled: 0.0, venue_filled: 0.0 },
        );
    }

    /// Whether an order this connection wrote has had no answer from IB for `wait_ms` since the loop's first turn after its
    /// write: then the exec loop reads the venue's open orders ONCE, and a row listing it working accepts it
    /// (`on_venue_order`, the rebind of an order it holds). Each order is due once; one answered (its accept or its end
    /// took it out of `unacked`) is forgotten here.
    pub(crate) fn silent_submit_due(&mut self, now_ms: i64, wait_ms: i64) -> bool {
        for id in &self.unacked {
            self.silent_since.entry(*id).or_insert(now_ms);
        }
        let (unacked, mut due) = (&self.unacked, false);
        self.silent_since.retain(|id, since| {
            if *since != ASKED && now_ms - *since >= wait_ms {
                *since = ASKED;
                due = true;
            }
            unacked.contains(id)
        });
        due
    }

    /// Count the executions of `order_id` from now on ([`EventMapper::executed`]).
    pub(crate) fn watch_executions(&mut self, order_id: i32) {
        self.executions.insert(order_id, 0.0);
    }

    pub(crate) fn unwatch_executions(&mut self, order_id: i32) {
        self.executions.remove(&order_id);
    }

    /// What of the watched `order_id` has executed. Counted when the execution arrives, NOT when its commission joins, and
    /// it outlives the order's end on this connection.
    pub(crate) fn executed(&self, order_id: i32) -> f64 {
        self.executions.get(&order_id).copied().unwrap_or(0.0)
    }

    /// What of the watched `order_id` has not executed as far as this connection knows, `None` once the order has ended here.
    pub(crate) fn unexecuted(&self, order_id: i32) -> Option<f64> {
        // The id, because a rejected order keeps its `fill_state`.
        self.ids.order_key_of(order_id)?;
        self.fill_state.get(&order_id).map(|st| (st.total - self.executed(order_id)).max(0.0))
    }

    /// The venue holds `new_qty` as the total quantity of `order_id` (a modify it confirmed):
    /// the fill tracking follows. Without this a quantity modify 10 -> 12 makes the fill of 10 look final (the
    /// order retired, its id forgotten, the last 2 lots unroutable) and 10 -> 6 never reaches `filled >= total`.
    /// The total moves by the CHANGE in quantity, so what a learned reduction took off it (`settle_order`) stays
    /// off, and it never drops below what is already filled (the venue does not shrink an order below its
    /// fills; if it ever does, the order is complete at the venue and the next fill, if any, is final).
    pub(super) fn follow_venue_qty(&mut self, order_id: i32, new_qty: f64) {
        if !(new_qty.is_finite() && new_qty > 0.0) {
            return;
        }
        let Some(st) = self.fill_state.get_mut(&order_id) else { return };
        if (new_qty - st.qty).abs() <= 1e-9 * new_qty.max(st.qty).max(1.0) {
            return;
        }
        let wanted = st.total + (new_qty - st.qty);
        if wanted + LOCAL_VIEW_QUANTITY_TOLERANCE < st.filled {
            tracing::warn!(
                order_id,
                new_qty,
                filled = st.filled,
                "ibkr: the venue holds a quantity below what this order has already filled; the order is \
                 complete at the venue (the total is kept at the filled quantity)"
            );
        }
        st.total = wanted.max(st.filled);
        st.qty = new_qty;
    }

    /// A backend vouched for a modify of `key`'s order without an echo (`ModifyOutcome::Acknowledged`): the quantity
    /// and price it asked for are what the venue holds now.
    pub(crate) fn modify_acknowledged_key(
        &mut self,
        key: OrderIdKey,
        order_id: i32,
        qty: f64,
        price: Option<f64>,
    ) {
        self.modifies.record_confirmed(key, qty, price);
        self.follow_venue_qty(order_id, qty);
    }

    pub(super) fn resolve(&self, order_id: i32, order_ref: &str) -> Option<OrderIdKey> {
        self.ids.resolve(order_id, order_ref)
    }

    /// Remember the canonical symbol `key`'s order was submitted under (the exec loop at the submit, the host when it
    /// teaches a restored order). The fills of the order carry THIS symbol: the engine drops a bare `Fill`
    /// whose symbol it neither mounts nor registered the order under, and IB's own spelling of the instrument
    /// (the exec contract's symbol/exchange/currency) is not the canonical for a forex pair or a stock executed
    /// on a named exchange. See [`EventMapper::fill_symbol`].
    pub(crate) fn register_symbol_key(&mut self, key: OrderIdKey, symbol: &str) {
        self.symbols.record(key, symbol);
    }

    /// The symbol a fill of `order_client_id` carries: the one the order was submitted/registered under, else (an order PLACED on
    /// this connection whose symbol was empty or past the table's cap; an order rebound from the venue and never
    /// taught, or an execution replayed for an order the venue no longer lists, never gets here: it emits no fill,
    /// see [`EventMapper::is_untaught`] and [`EventMapper::on_execution_details`]) the instrument IB echoed, with a `warn!`, because
    /// `vike_execution::Engine` drops a fill whose symbol it does not mount in silence (no log, no counter).
    pub(super) fn fill_symbol(&self, key: OrderIdKey, echoed: &str) -> String {
        match self.symbols.symbol_of(key) {
            Some(registered) => {
                if registered != echoed && !echo_names(&registered, echoed) {
                    tracing::warn!(
                        order_client_id = self.text(key).as_str(),
                        registered = %registered,
                        echoed,
                        "ibkr: the execution names a different instrument than the order was submitted \
                         under; the fill carries the SUBMITTED symbol (the engine drops a fill whose \
                         symbol it neither mounts nor registered the order under)"
                    );
                }
                registered
            }
            None => {
                tracing::warn!(
                    order_client_id = self.text(key).as_str(),
                    echoed,
                    "ibkr: no submitted symbol is known for this order (placed here with no symbol, or past \
                     the symbol table's cap): the fill carries the instrument IB echoed, and an engine that \
                     does not mount that exact symbol DROPS it silently"
                );
                echoed.to_string()
            }
        }
    }

    /// Whether `order_client_id` is an order this connection REBOUND from the venue's open orders and the host never taught the
    /// symbol of. Such an order is TRACKED like any other (its binding, its fill tracking, its status and cancel
    /// all work, and a later `register_symbol` makes it taught), but a fill of it carries only the instrument IB
    /// echoed - and whether the engine books or drops that is decided by the spelling alone, so NO fill event is
    /// emitted: the fact reaches the books through the reconcile pass (`MissingFill` / `PositionDrift`) and the
    /// operator's `recon confirm`, exactly like the replay of a finished order nobody taught
    /// ([`EventMapper::on_execution_details`]). An order placed on THIS connection is never untaught.
    pub(super) fn is_untaught(&self, key: OrderIdKey) -> bool {
        self.rebound.contains_key(key) && self.symbols.symbol_of(key).is_none()
    }

    /// The one `info!` line per execution whose fill is withheld because its order is untaught.
    pub(super) fn log_untaught_fill(
        order_client_id: &OrderClientId,
        exec_id: &str,
        side: i32,
        qty: f64,
        price: f64,
        echoed: &str,
    ) {
        tracing::info!(
            order_client_id = %order_client_id,
            exec_id = %exec_id,
            side = if side > 0 { "buy" } else { "sell" },
            qty,
            price,
            echoed = %echoed,
            "ibkr: execution of an order nobody taught this connection (rebound from the venue's open orders) - \
             its fill is NOT emitted (its symbol is unknown, so it could only carry the instrument IB echoed); \
             if the engine had not already booked it, the reconcile pass reports it as a MissingFill or \
             PositionDrift for the operator to confirm"
        );
    }

    /// Remember that `key`'s order reached a terminal on this connection and drop what is kept per order.
    pub(super) fn retire_key(&mut self, key: OrderIdKey) {
        self.symbols.forget(key);
        self.rebound.remove(key);
        self.modifies.forget(key);
        if self.finished.len() >= MAX_RECENT_FINISHED {
            self.finished.pop_front();
        }
        self.finished.push_back(key);
    }

    /// Whether `key`'s order reached a terminal on THIS connection moments ago (the last
    /// [`MAX_RECENT_FINISHED`] terminals): the cancel of it is a race lost, not an unknown order.
    pub(crate) fn recently_finished_key(&self, key: OrderIdKey) -> bool {
        self.finished.contains(&key)
    }

    /// The open-order snapshot of this connection is not known (see the field): a new order must be refused.
    pub(crate) fn orders_unknown(&self) -> bool {
        self.orders_unknown
    }

    /// Keep a modify that is about to be written; an older unanswered modify of the same order is closed with
    /// the advisory this returns (`execution::modify`).
    pub(crate) fn note_modify_key(
        &mut self,
        key: OrderIdKey,
        pending: PendingModify,
    ) -> Option<Event> {
        self.modifies.note(key, pending)
    }

    /// Take the modify of `key`'s order back out: the write failed, or the backend vouched for it synchronously.
    pub(crate) fn take_modify_key(&mut self, key: OrderIdKey) -> Option<PendingModify> {
        self.modifies.take(key)
    }

    /// Close the modifies that waited `wait_ms` for an echo that did not come (the loop's upkeep).
    pub(crate) fn sweep_modifies(&mut self, now_ms: i64, wait_ms: i64) -> Vec<Event> {
        self.modifies.sweep(now_ms, wait_ms)
    }
}
