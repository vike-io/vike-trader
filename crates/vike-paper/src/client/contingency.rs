//! OTO/OCO/OUO book mechanics: the expire cascade to held children, the OCO cancel on a fill and
//! the OUO resize in place (a sibling reduced to nothing is cancelled, `ouo`).

use vike_model::events::{CancelCause, Event, OrderCanceled, OrderModified};
use vike_model::orders::client_id::OrderIdKey;

use super::ExecutionClientPaper;

impl ExecutionClientPaper {
    /// Cascade-cancel the held OTO children of an order that just EXPIRED (transitively, so a
    /// child-of-a-child goes too).
    ///
    /// A held exit only ever arms on its parent's FILL (`apply_contingency`), so once the parent
    /// has expired its children can never arm and can never fill — left alone they would rest
    /// inactive and invisible-but-live for the rest of the run, inflating the open-order set and
    /// never terminalizing. They are canceled with the distinct cause **`CancelCause::ParentEnded`** (vs
    /// `User` / `Oco`): the child did not itself reach a deadline, its parent did.
    ///
    /// Only reachable from `expire_due`, i.e. only when an expiring-TIF order was resting, so the
    /// `Gtc` path never runs it.
    pub(super) fn expire_children_of(&mut self, parent_order_client_id: OrderIdKey, ts: i64) {
        let mut queue: Vec<OrderIdKey> = vec![parent_order_client_id];
        while let Some(parent) = queue.pop() {
            let children = self.contingency.children_of(parent);
            for child in children {
                // `unrest` takes its deadline with it, by its number
                self.contingency.remove(child);
                if self.unrest(child).is_some() {
                    self.emit(Event::OrderCanceled(OrderCanceled {
                        order_client_id: child,
                        timestamp: ts,
                        error: None,
                        cause: CancelCause::ParentEnded,
                        filled_qty: None,
                    }));
                }
                queue.push(child);
            }
        }
    }

    /// `held` as the resolver has it now: an exit a fill armed, or one no longer resting (filled, cancelled,
    /// expired), leaves it. The resolver is asked by name HERE, after a fill, a cancel or an expiry, so the
    /// match reads keys only. Nothing while no held exit rests.
    pub(super) fn refresh_held(&mut self) {
        if !self.held.is_empty() {
            let (pending, ids, contingency) = (&self.pending, &self.ids, &self.contingency);
            self.held.retain(|k| {
                pending.iter().any(|o| o.qid == *k)
                    && super::id_in(ids, *k).is_some_and(|c| contingency.is_held(c))
            });
        }
    }

    /// OTO arm-on-fill, OCO cancel-sibling and OUO reduce-sibling, applied after `filled_order_client_id` fills
    /// `filled_qty` at `fill_price`. A no-op for plain orders (no contingency entry). The DECISION —
    /// which held children arm, which linked siblings cancel or shrink, and by how much — is the
    /// shared [`vike_execution::ContingencyBook::on_fill`] resolver and [`vike_execution::spend_ouo_reduce`]
    /// (ONE law with the core and the backtest OrderBrokerSimulator); this method keeps the book mechanics:
    /// cancel each returned sibling still resting here and emit its `OrderCanceled`, and resize each
    /// reduced one IN PLACE with an `OrderModified` carrying its new size, or cancel it (`ouo`) when
    /// nothing is left.
    pub(super) fn apply_contingency(
        &mut self,
        filled_order_client_id: OrderIdKey,
        filled_qty: f64,
        fill_price: f64,
        ts: i64,
    ) {
        let resolution = self.contingency.on_fill(filled_order_client_id, filled_qty);
        self.refresh_held();
        if !resolution.reduce.is_empty() {
            let shares = self.contingency.ouo_shares_its_fill(filled_order_client_id);
            self.reduce_ouo_siblings(&resolution.reduce, shares, filled_qty, fill_price, ts);
        }
        for sib in resolution.cancel {
            // `unrest` takes its deadline with it, by its number
            if self.unrest(sib).is_some() {
                self.contingency.remove(sib);
                self.emit(Event::OrderCanceled(OrderCanceled {
                    order_client_id: sib,
                    timestamp: ts,
                    error: None,
                    cause: CancelCause::Oco,
                    filled_qty: None,
                }));
            } else if self.combos.iter().any(|(order_client_id, _)| *order_client_id == sib) {
                // An OCO sibling that is a resting COMBO cancels as ONE order too (all legs at
                // once), same as `cancel`. Only reachable from a PLAIN order's fill during the
                // single-symbol pass — a combo can never carry links itself (`submit` rejects
                // them), so this never runs inside `fill_combos`' mem::take window. Marks are NOT
                // dropped here: `fill_combos` runs right after this pass and owns that hygiene. A combo
                // holds no deadline (GTC only, `combo_refusal`).
                self.combos
                    .edit(&mut self.busy)
                    .retain(|(order_client_id, _)| *order_client_id != sib);
                self.contingency.remove(sib);
                self.emit(Event::OrderCanceled(OrderCanceled {
                    order_client_id: sib,
                    timestamp: ts,
                    error: None,
                    cause: CancelCause::Oco,
                    filled_qty: None,
                }));
            }
        }
    }

    /// The OUO resize of the `reduce` siblings still resting in `pending`. When the filled leg
    /// `shares` its fill (a ladder's stop: `vike_execution::ContingencyBook::ouo_shares_its_fill`),
    /// `filled_qty` comes off them IN TOTAL, the farthest from `fill_price` first
    /// ([`vike_execution::spend_ouo_reduce`]); any other OUO fill takes `filled_qty` off EACH (a ladder's
    /// target off its one sibling, the stop): the ONE choice every lane makes
    /// ([`vike_execution::ouo_sibling_sizes`]; a fill at or under `1e-12`, NaN and a negative
    /// included, touches none: no size moves and no `OrderModified` is said, as in the core). A
    /// sibling not resting here (filled, cancelled, or in this bar's fill pass, which `on_bar`'s
    /// `resolve_in_pass` decides) takes nothing.
    fn reduce_ouo_siblings(
        &mut self,
        reduce: &[(OrderIdKey, f64)],
        shares: bool,
        filled_qty: f64,
        fill_price: f64,
        ts: i64,
    ) {
        let resting: Vec<(OrderIdKey, f64, f64)> = reduce
            .iter()
            .filter_map(|&(sib, _)| {
                let o = self.resting(sib)?;
                Some((sib, o.price.unwrap_or(fill_price), o.size))
            })
            .collect();
        // a tie keeps `reduce`'s order, the group's `linked` order, as on every lane
        for (sib, left) in
            vike_execution::ouo_sibling_sizes(shares, filled_qty, fill_price, resting)
        {
            match left {
                Some(q) => {
                    if let Some(o) = self.resting_mut(sib) {
                        o.size = q;
                    }
                    self.emit(Event::OrderModified(OrderModified {
                        venue_order_id: None,
                        order_client_id: sib,
                        new_qty: Some(q),
                        new_price: None,
                        new_trigger_price: None,
                        timestamp: ts,
                    }));
                }
                None => {
                    // `unrest` takes its deadline with it, by its number
                    self.unrest(sib);
                    self.contingency.remove(sib);
                    self.emit(Event::OrderCanceled(OrderCanceled {
                        order_client_id: sib,
                        timestamp: ts,
                        error: None,
                        cause: CancelCause::Ouo,
                        filled_qty: None,
                    }));
                }
            }
        }
    }
}
