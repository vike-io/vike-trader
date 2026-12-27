//! A fresh connection LEARNING the venue (trap 6): the open-order rows rebound, the executions replay owed and held,
//! the learned totals settled.

use super::*;

impl EventMapper {
    /// A fresh connection starts LEARNING the venue: the exec loop is about to ask for the open orders
    /// (and then the executions). Rows of the open-order snapshot arriving from here are rebound as the
    /// orders of a PREVIOUS connection of this client ([`EventMapper::on_venue_order`]).
    pub(crate) fn begin_learning(&mut self) {
        self.stats = LearnStats::default();
        self.learning = Learning::OpenOrders;
        self.orders_unknown = true;
        self.executions_owed = false;
    }

    pub(crate) fn learning(&self) -> Learning {
        self.learning
    }

    /// Whether the executions replay of the learning is to be held back (the host has not handed the client
    /// over yet). The exec loop sets it at the head of every turn.
    pub(crate) fn hold_executions(&mut self, hold: bool) {
        self.hold_executions = hold;
    }

    /// The open orders ended and the executions replay is due: `true` = ask for it now, `false` = it is held
    /// back (the host has not handed the client over) and [`EventMapper::take_owed_executions`] will give it
    /// out when the hold is lifted.
    pub(crate) fn executions_due(&mut self) -> bool {
        if self.hold_executions {
            self.executions_owed = true;
            false
        } else {
            true
        }
    }

    /// Whether a held-back executions replay is still owed (and the learning is still waiting for it).
    pub(crate) fn executions_owed(&self) -> bool {
        self.executions_owed && self.learning == Learning::Executions
    }

    /// Take the owed executions replay: `true` once, when it is owed and the hold is lifted.
    pub(crate) fn take_owed_executions(&mut self) -> bool {
        if self.executions_owed() && !self.hold_executions {
            self.executions_owed = false;
            true
        } else {
            false
        }
    }

    /// What the open-order snapshot contained so far.
    pub(crate) fn learn_stats(&self) -> &LearnStats {
        &self.stats
    }

    /// Count one row of the open-order snapshot while the connection is learning: `ours` = it passed the
    /// ownership check, `has_ref` = it carries an `orderRef`, `undecoded_tagged` = its client id and account
    /// did not decode (0 and empty) and its `orderRef` has the shape of an order client id.
    pub(crate) fn note_row(&mut self, ours: bool, has_ref: bool, undecoded_tagged: bool) {
        if self.learning != Learning::OpenOrders {
            return;
        }
        self.stats.rows += 1;
        if ours {
            self.stats.ours += 1;
        } else {
            if has_ref {
                self.stats.foreign_with_ref += 1;
            }
            if undecoded_tagged {
                self.stats.undecoded_with_ref += 1;
            }
        }
    }

    /// At the end of the learning: an order the venue says was PARTLY filled before today (a GTC) has fills
    /// the day's executions replay cannot contain, so its `total` is reduced by the part of the venue's
    /// filled quantity that the replay did NOT account for. The fill that completes the order is then final
    /// instead of never. Where the replay already holds all of it, nothing changes (adding `venue_filled`
    /// to the sum would count the replayed fills twice and finalise early).
    pub(super) fn settle_learned_totals(&mut self) {
        // An order with a fill still waiting for its commission is settled LATER, when that fill joins
        // (`join_fill`): its `filled` lacks the fill now, so the part the venue says it filled would be
        // taken off the total and the fill counted again at the join.
        let ready: Vec<i32> = self
            .fill_state
            .iter()
            .filter(|(id, st)| st.venue_filled > 0.0 && !self.has_unjoined(**id))
            .map(|(id, _)| *id)
            .collect();
        for order_id in ready {
            self.settle_order(order_id);
        }
    }

    /// [`EventMapper::settle_learned_totals`] for one order. The total never goes below what has been
    /// filled so far.
    pub(super) fn settle_order(&mut self, order_id: i32) {
        let Some(st) = self.fill_state.get_mut(&order_id) else { return };
        if st.venue_filled > 0.0 {
            let missing = (st.venue_filled - st.filled).max(0.0);
            if missing > 0.0 {
                st.total = (st.total - missing).max(st.filled);
            }
            st.venue_filled = 0.0;
        }
    }

    /// Give learning up as FAILED (the exec loop's backstop for a request nothing ever ended).
    pub(crate) fn abandon_learning(&mut self) {
        if matches!(self.learning, Learning::OpenOrders | Learning::Executions) {
            self.learning = Learning::Failed;
        }
    }

    /// A snapshot request ended, `complete` or not (failed, or timed out). Only the request the mapper is
    /// waiting for moves it; anything else (the sweep's own executions request) is ignored.
    pub(crate) fn snapshot_ended(
        &mut self,
        snapshot: crate::transport::SnapshotRequest,
        complete: bool,
    ) -> LearnStep {
        use crate::transport::SnapshotRequest;
        match (self.learning, snapshot) {
            (Learning::OpenOrders, SnapshotRequest::OpenOrders) if complete => {
                if self.stats.suspicious() {
                    self.learning = Learning::Failed;
                    return LearnStep::Suspicious;
                }
                self.learning = Learning::Executions;
                self.orders_unknown = false;
                LearnStep::RequestExecutions
            }
            (Learning::Executions, SnapshotRequest::Executions) if complete => {
                self.settle_learned_totals();
                self.learning = Learning::Done;
                LearnStep::Done
            }
            (Learning::OpenOrders, SnapshotRequest::OpenOrders)
            | (Learning::Executions, SnapshotRequest::Executions) => {
                self.learning = Learning::Failed;
                LearnStep::Failed
            }
            _ => LearnStep::Ignore,
        }
    }

    /// Remember that `exec_id` matched no local order. Bounded like `emitted`, oldest first.
    pub(super) fn note_unroutable(&mut self, exec_id: String) {
        if self.unroutable.len() >= MAX_EMITTED_EXECUTION_IDS
            && !self.unroutable.contains_key(&exec_id)
        {
            let oldest =
                self.unroutable.iter().min_by_key(|(_, seq)| **seq).map(|(id, _)| id.clone());
            if let Some(oldest) = oldest {
                self.unroutable.remove(&oldest);
            }
        }
        let seq = self.unroutable_sequence;
        self.unroutable_sequence += 1;
        self.unroutable.insert(exec_id, seq);
    }

    /// One row of the VENUE's open-order snapshot, already established to be an order of THIS client
    /// (`OwnOrders`). Three cases:
    ///
    /// * the row is unusable (no `orderRef`, no positive id or quantity, or the order already
    ///   finished): nothing is bound, nothing is emitted;
    /// * the connection is LEARNING (a fresh connection's snapshot): the row is an order a previous
    ///   connection of this client placed, and it is REBOUND here: the order client id⇄id map learns it (so a cancel
    ///   reaches IB under the right id and its status and executions resolve), its fill tracking is
    ///   seeded (`total` from the row, `filled` 0: the executions replay that follows adds the fills, so
    ///   the first replayed partial is not mistaken for the last), and an `OrderAccepted` is emitted for it
    ///   when it is live at the venue. The accept is idempotent in the engine's FSM (a duplicate on an
    ///   order that is already accepted is dropped) and it is what lifts an order whose accept the outage
    ///   swallowed out of `Submitted` (review of W14b, finding 5);
    /// * otherwise (an `openOrder` update during normal operation): the long-standing
    ///   [`EventMapper::rebind_open_order_key`].
    pub(crate) fn on_venue_order(&mut self, row: &IbkrOpenOrder) -> Vec<Event> {
        if row.order_id <= 0 || row.order_ref.is_empty() {
            tracing::debug!(
                order_id = row.order_id,
                "ibkr: open-order row without an id or an orderRef — not ours to bind"
            );
            return vec![];
        }
        let key = self.key_of_ref(&row.order_ref);
        let kind = OrderStatusKind::from_ibkr(&row.status);
        if kind.is_terminal() {
            tracing::debug!(
                order_id = row.order_id,
                order_client_id = %row.order_ref,
                status = %row.status,
                "ibkr: open-order row of a finished order — not rebound"
            );
            return vec![];
        }
        if self.learning != Learning::OpenOrders {
            // Outside the learning window an `openOrder` update is only meaningful for an order this
            // connection ALREADY holds (it placed it, or learned it): the long-standing silent rebind.
            // An unbound row of ours (the learning failed or was abandoned, and TWS still pushes
            // updates) is NOT bound here: it would carry no fill tracking, its first execution would be
            // classified final and every later one dropped (review 18, R2). Nothing is bound without the
            // total that fill tracking needs and the conflict check; the order stays unknown, and a cancel
            // of it is refused loudly.
            if self.ids.order_id_of(key) == Some(row.order_id) {
                let mut out = self.rebind_open_order_key(row.order_id, key, None);
                // ...and an `openOrder` row of an order whose modify is in flight is the venue's answer to it.
                let confirmed = self.modifies.on_row(key, row);
                // A CONFIRMED modify moves the quantity the order completes at; any other update leaves the fill
                // tracking alone (it is not the venue's word on OUR request).
                if let Some(Event::OrderModified(m)) = &confirmed
                    && let Some(qty) = m.new_qty
                {
                    self.follow_venue_qty(row.order_id, qty);
                }
                out.extend(confirmed);
                return out;
            }
            // IB's late row of an order that ENDED on this connection (paper 2026-11-09: the iceberg IB refused re-sent its
            // row a millisecond after its end went out): nothing to bind, nothing to warn about.
            if self.ended_here(row.order_id) == Some(key) {
                tracing::debug!(
                    order_id = row.order_id,
                    order_client_id = %row.order_ref,
                    "ibkr: open-order row of an order that ended on this connection - not rebound"
                );
                return vec![];
            }
            tracing::warn!(
                order_id = row.order_id,
                order_client_id = %row.order_ref,
                "ibkr: open-order row of our own for an order this connection does not hold, outside the
                 learning window — not bound (cancel it in TWS if it is meant to be managed)"
            );
            return vec![];
        }
        if !(row.total_qty.is_finite() && row.total_qty > 0.0) {
            tracing::warn!(
                order_id = row.order_id,
                order_client_id = %row.order_ref,
                total_qty = row.total_qty,
                "ibkr: open-order row without a usable quantity — not rebound (its fills could not be classified)"
            );
            return vec![];
        }
        match self.ids.bind_rebound(row.order_id, key) {
            Rebound::Conflict => {
                tracing::warn!(
                    order_id = row.order_id,
                    order_client_id = %row.order_ref,
                    "ibkr: open-order row contradicts a binding this connection holds — not rebound"
                );
                return vec![];
            }
            // A binding this connection did not hold: an order a PREVIOUS connection placed. Whether the host
            // teaches its symbol decides whether its fills are emitted (`is_untaught`).
            Rebound::Bound => {
                self.rebound.insert(key, ());
            }
            // The id was already this order client id's here: an order this connection placed itself.
            Rebound::Known => {}
        }
        self.fill_state.entry(row.order_id).or_insert(FillState {
            total: row.total_qty,
            qty: row.total_qty,
            filled: 0.0,
            venue_filled: row.filled_qty.max(0.0),
        });
        self.stats.bound.push(row.order_ref.clone());
        self.unacked.remove(&row.order_id);
        if kind.is_active() {
            self.ensure_accepted(key, row.order_id, None).into_iter().collect()
        } else {
            // Rests at the venue in a state that is not "working" (a pending cancel, ...): bound so its
            // status resolves, announced as accepted only when it is working.
            self.accepted.insert(key, ());
            vec![]
        }
    }
}
