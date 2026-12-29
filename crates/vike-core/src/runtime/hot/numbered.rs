//! **A history core's cancel and modify by the order's NUMBER** (decision 0317, plan D's N2): a strategy's
//! `cancel(id)` and `modify(id, ..)` of one of its plain orders on a history engine (one whose registry frees its
//! finished orders, `vike_execution::execution_engine::OrderRegistry::free_finished`, which only
//! `crate::history::CoreStepper` turns on) reach the engine and its book by the order's `OrderCoreId`
//! (`vike_execution::Engine::cancel_order_numbered`, `vike_execution::Engine::modify_order_numbered`), the number the
//! strategy's id already names (`order_facts.rs`'s id index): no name is looked up, compared or hashed on the way.
//!
//! **The same verb, by its other key.** Each takes exactly the steps the text verb takes for such an order (the
//! `Cancel` and `Modify` arms of `hot/routed.rs`'s `apply_intent_routed`, `hot/modify.rs`'s `modify_resting`) and no
//! other, so it is taken only where every other step of those arms is a no-op for the order: no rebalance, emulated
//! order, operator's core-held stop, fired core-held stop or cancel-then-new modify is worked (each of those stores is
//! read by name), the order's account is not stopped, and the order is LIVE in its engine's registry under its
//! number (so no held exit, held release or arm, which sit in no registry, and no finished link of a replacement
//! chain). A modify goes by number only when its venue modifies the kind in place (a paper book always does). Any
//! other verb, and these two anywhere else, lower by text: a live core journals the text intent, and its
//! registry is filed by key (plan D's N3′).

use super::*;
use vike_venues::venue_modify_mode::{ModifyKind, ModifyMode};

impl<C: ExecutionClient> CoreThread<C> {
    /// The engine of the plain order numbered `order` when a verb may reach it by that number (the module doc's
    /// rule), `None` otherwise (the verb lowers by text).
    ///
    /// How often: once per strategy cancel and modify whose id names an order (the drain's try by number), in a
    /// backtest and live; a live core's registry frees nothing, so there it answers `None` at its registry's test.
    fn numbered_plain_order(&self, order: OrderCoreId) -> Option<usize> {
        let nothing_worked = self.rare & (RARE_EMULATED_WORKING | RARE_FIRED_STOPS | RARE_MODIFIES)
            == 0
            && (self.rare & RARE_WORKS_ORDERS == 0 || self.cold.rebalances.is_empty())
            && (self.rare & RARE_EMULATED_ARMS == 0 || self.cold.emulated.cond_engine.is_empty());
        if !nothing_worked {
            return None;
        }
        let engine_index = self.hot.orders.get(order)?.engine?;
        if self.is_retired(engine_index) {
            return None;
        }
        let registry = &self.engine(engine_index).registry;
        if !registry.frees_finished() {
            return None;
        }
        let mo = registry.figures_at(registry.position_of(order)?)?;
        mo.status.is_live().then_some(engine_index)
    }

    /// **A strategy's cancel of its order numbered `order`, by the number** (the module doc): whether it went so;
    /// `false` leaves the cancel to the text verb. Sent for the cause that verb's arm reads (decision 0339,
    /// `hot/routed.rs`): the rebalance law's own while it carries a `Cancel` act, else its user's. Read here, past the
    /// rule, never by the caller: held across the drain's cancel loop it cost that drain's frame on every call.
    ///
    /// How often: once per strategy cancel whose id names an order (the general drain's cancel loop), in a backtest and
    /// live; it goes by the number on a history core only.
    pub(crate) fn cancel_by_number(
        &mut self,
        order: OrderCoreId,
        intent: OrderCancelIntent,
    ) -> bool {
        let Some(engine_index) = self.numbered_plain_order(order) else { return false };
        let cause = if self.rare & RARE_WORKS_ORDERS != 0 {
            self.rebalance_cancel_cause()
        } else {
            vike_model::events::CancelCause::User
        };
        self.engine_mut(engine_index).cancel_order_numbered(order, intent, cause);
        self.pump_client();
        true
    }

    /// **A strategy's modify of its order numbered `order` to `terms` (quantity, price, trigger), by the number** (the
    /// module doc): the engine's native modify judged as `modify_resting` judges it, its refusals folded by the number.
    /// Whether it went so; `false` leaves the modify to the text verb (a venue that replaces the order, or refuses its
    /// trigger's move, among others).
    ///
    /// **THE PLAIN MODIFY** (the plain order path's twin, the owner's order of 2026-12-25) is its first try: on a core
    /// whose engine answers its book's steps by return ([`Self::answers_by_return`]: a history core, nothing journaled
    /// or reported, no answer waiting) and where no mount hears an order's updates ([`HEARS_ORDER_UPDATES`]), the engine
    /// makes the modify in place (`vike_execution::Engine::modify_order_numbered_plain`): the same terms on the same
    /// grid into the book and the record, with no `OrderModified` pumped and folded back, no live reconcile note and no
    /// copy of the order. Where the engine declines (an armed gate, a kind or a term it does not take, a spot cash rule
    /// that reads the order), nothing has moved and the modify goes as below. A live or paper daemon's core never takes
    /// it: its registry frees nothing ([`Self::numbered_plain_order`]).
    ///
    /// How often: once per strategy modify whose id names an order and that no latch, cap or account rule takes (the
    /// general drain's modify loop), in a backtest and live; it goes by the number on a history core only.
    pub(crate) fn modify_by_number(
        &mut self,
        order: OrderCoreId,
        (new_qty, new_price, new_trigger_price): (Option<f64>, Option<f64>, Option<f64>),
        now: i64,
    ) -> bool {
        let Some(engine_index) = self.numbered_plain_order(order) else { return false };
        let terms = (new_qty, new_price, new_trigger_price);
        if self.rare & HEARS_ORDER_UPDATES == 0
            && self.answers_by_return(engine_index)
            && self.engine_mut(engine_index).modify_order_numbered_plain(order, terms, now)
        {
            return true;
        }
        let engine = self.engine(engine_index);
        let registry = &engine.registry;
        let Some(at) = registry.position_of(order) else { return false };
        let (Some(key), Some(mo)) = (registry.key_at(at), registry.figures_at(at)) else {
            return false;
        };
        // `modify_resting`'s mode, read as it reads it
        let (mode, moves_trigger_of_kind) = if new_trigger_price.is_some() {
            let kind = ModifyKind::of(&mo.request.order_type);
            (
                engine.trigger_modify_mode_of(mo.request),
                kind.is_some_and(|k| k != ModifyKind::Limit),
            )
        } else {
            (engine.modify_mode_of(mo.request), false)
        };
        if mode == Some(ModifyMode::CancelThenNew)
            || (moves_trigger_of_kind && mode == Some(ModifyMode::Refused))
        {
            return false;
        }
        self.engine_mut(engine_index).now_ms = now;
        let mut outbox = EventBusOutbox::default();
        self.judged_modify(engine_index, key, now, |engine| {
            engine.modify_order_numbered(
                order,
                new_qty,
                new_price,
                new_trigger_price,
                now,
                &mut outbox,
            );
        });
        self.publish_and_drive_outbox_numbered(engine_index, outbox, now, &[], Some(order));
        self.pump_client();
        true
    }
}
