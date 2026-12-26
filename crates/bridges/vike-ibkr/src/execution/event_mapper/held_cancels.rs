//! A venue cancel held for the commissions of its order's unjoined fills (trap 8): asked once, then released.

use super::*;

impl EventMapper {
    /// The venue's cancel of `key`'s order, all its fills out: `OrderCanceled`, and everything kept per order dropped.
    pub(super) fn finish_cancel(&mut self, order_id: i32, key: OrderIdKey) -> Vec<Event> {
        // IB's own `Cancelled`, which says nothing more, when no end was held
        let end = self
            .held_cancels
            .remove(&order_id)
            .map(|h| h.end)
            .unwrap_or(CancelEnd { cause: CancelCause::Venue, error: None });
        self.end_as_cancelled(order_id, key, end)
    }

    /// The `OrderCanceled` of `key`'s order as `end` says it, and everything kept for it dropped.
    pub(super) fn end_as_cancelled(
        &mut self,
        order_id: i32,
        key: OrderIdKey,
        end: CancelEnd,
    ) -> Vec<Event> {
        self.held_cancels.remove(&order_id);
        self.note_ended(order_id, key);
        self.ids.forget(order_id);
        self.unacked.remove(&order_id);
        self.accepted.remove(key);
        self.fill_state.remove(&order_id);
        self.retire_key(key);
        let canceled = Event::OrderCanceled(OrderCanceled {
            order_client_id: key,
            timestamp: 0,
            error: end.error,
            cause: end.cause,
            filled_qty: None,
        });
        vec![canceled]
    }

    /// Whether the venue should be asked, NOW, for the commission a held cancel is still waiting for: a cancel whose
    /// `wait_ms` has run out with a fill of its order unjoined, not asked yet. Call it just before
    /// [`EventMapper::release_held_cancels`] with the same clock and bound; on `true` the caller sends `reqExecutions`
    /// (the answer carries the commission reports, and the ordinary join emits the fill with the REAL commission), and the
    /// release then waits [`COMMISSION_REREQUEST_WAIT_MS`] more before it books the commission unknown.
    ///
    /// `false` while the connection LEARNS the venue (the request would end into the learning's `SnapshotEnd`, as for
    /// the stranded-fill sweep) or the stream is dead (nothing can answer): those cancels are released at the old
    /// bound, as before. One ask per held cancel.
    pub(crate) fn ask_for_held_commissions(&mut self, now_ms: i64, wait_ms: i64) -> bool {
        if self.ids.stream_dead()
            || matches!(self.learning, Learning::OpenOrders | Learning::Executions)
        {
            return false;
        }
        let mut ask = false;
        for (order_id, held) in self.held_cancels.iter_mut() {
            let Some(first) = held.first_seen_ms else { continue };
            if held.asked_ms.is_some() || now_ms.saturating_sub(first) < wait_ms {
                continue;
            }
            if self.pending.values().any(|pf| !pf.recovered && pf.order_id == *order_id) {
                held.asked_ms = Some(now_ms);
                ask = true;
            }
        }
        ask
    }

    /// Let the cancels that have waited long enough for a commission go out ANYWAY: the commission is not
    /// coming (IB sends it right behind its execution). Called by the exec loop on its sweep cadence with a
    /// monotonic `now_ms` (the mapper has no clock; a held cancel is stamped by the first pass that sees it,
    /// so the wait is `(wait_ms - sweep period, wait_ms]`; a cancel the venue was asked about
    /// ([`EventMapper::ask_for_held_commissions`]) goes out [`COMMISSION_REREQUEST_WAIT_MS`] after the ask instead).
    ///
    /// ⚠ The fills still unjoined are booked WITH AN UNKNOWN COMMISSION: `FillEvent.commission` is a bare `f64`
    /// with no way to say "unknown", so it is `0.0` with no commission currency, and an `error!` names every
    /// execution so the operator can put the commission right (the same convention bybit's fast wire follows).
    /// The position and the order's fills are right; only the commission is short. A commission that arrives
    /// afterwards is reported (`on_commission_report`), not dropped in silence.
    pub(crate) fn release_held_cancels(&mut self, now_ms: i64, wait_ms: i64) -> Vec<Event> {
        let mut due: Vec<i32> = Vec::new();
        for (order_id, held) in self.held_cancels.iter_mut() {
            let first = *held.first_seen_ms.get_or_insert(now_ms);
            // Once the venue was asked for the commission, the bound is the answer's (`COMMISSION_REREQUEST_WAIT_MS`).
            let waited = match held.asked_ms {
                Some(asked) => now_ms.saturating_sub(asked) >= COMMISSION_REREQUEST_WAIT_MS,
                None => now_ms.saturating_sub(first) >= wait_ms,
            };
            if waited {
                due.push(*order_id);
            }
        }
        due.sort_unstable();
        let mut out = Vec::new();
        for order_id in due {
            let Some(key) = self.held_cancels.get(&order_id).map(|h| h.key) else {
                continue;
            };
            let mut stale: Vec<String> = self
                .pending
                .iter()
                .filter(|(_, pf)| !pf.recovered && pf.order_id == order_id)
                .map(|(id, _)| id.clone())
                .collect();
            stale.sort();
            for exec_id in stale {
                let Some(pf) = self.pending.remove(&exec_id) else { continue };
                let order_client_id = self.text(pf.key);
                if pf.untaught {
                    // An order nobody taught (`is_untaught`): the fill is not emitted at all, so there is no commission to
                    // put right either; the execution is remembered as seen, like an emitted one.
                    Self::log_untaught_fill(
                        &order_client_id,
                        &exec_id,
                        pf.side,
                        pf.shares,
                        pf.price,
                        &pf.symbol,
                    );
                    self.note_emitted(exec_id);
                    continue;
                }
                tracing::error!(
                    exec_id = %exec_id,
                    order_client_id = %order_client_id,
                    qty = pf.shares,
                    price = pf.price,
                    waited_ms = wait_ms,
                    "ibkr: the order was CANCELED and the commission of this execution did not arrive in \
                     time: the fill is booked with an UNKNOWN fee (0.0) - the position is right, the fee is \
                     short until a late commissionReport arrives and corrects it (a fee adjustment)"
                );
                let fill = FillEvent {
                    trade_id: pf.trade_id.clone(),
                    order_client_id: pf.key,
                    venue: vike_model::Venue::Ibkr,
                    symbol: Symbol::new(&pf.symbol),
                    side: pf.side,
                    last_qty: pf.shares,
                    last_price: pf.price,
                    commission: 0.0,
                    commission_asset: None,
                    liquidity_side: Default::default(),
                    timestamp: pf.ts,
                    mark_price: None,
                    position_side: Default::default(),
                };
                // The commission the engine is told is UNKNOWN (0.0, no currency): the real commission, when it
                // arrives, goes out as a commission adjustment carrying all of it.
                self.note_commission_book(
                    &exec_id,
                    CommissionBook {
                        trade_id: pf.trade_id.clone(),
                        key: pf.key,
                        symbol: pf.symbol.clone(),
                        px: pf.price,
                        ts: pf.ts,
                        fill_commission: 0.0,
                        fill_asset: String::new(),
                        told_extra: 0.0,
                        told_asset: String::new(),
                        seq: 0,
                    },
                );
                out.extend(terminal_events(pf.key, fill, pf.ts, false));
                self.note_emitted(exec_id);
            }
            out.extend(self.finish_cancel(order_id, key));
        }
        out
    }
}
