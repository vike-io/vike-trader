//! COLD: the plans' rare code: a step plan resolved from the facts as they stand (`step_plan_now`,
//! `resolve_step_plan`, `order_and_fill_hearing`), a hearer's row (`step_hearer_now`), the leverage row
//! (`leverage_row_now`) and the generation's move (`move_plans`, the one call every writer of a planned fact ends in).
//! The role's contract, its rows and its writers: `crates/vike-core/src/runtime/plans.rs`; the read every step and
//! fill pays: `crates/vike-core/src/runtime/hot/plans.rs`.

use crate::runtime::plans::{StepHearer, StepPlan};

use super::*;

/// What a strategy's declarations say of its orders' events and its fills, asked when a plan resolves: whether it hears
/// their updates, their ends and its fills (`hears_order_events` decides order events whole, `hears` each kind).
///
/// How often: once per step plan resolved, and once per mount at a mount change (`rebuild_mount_numbers`).
pub(crate) fn order_and_fill_hearing(
    strategy: &(dyn for<'a> Strategy<LiveBroker<'a>> + Send),
) -> (bool, bool, bool) {
    use vike_model::StrategyHears as H;
    let (events, hears) = (strategy.hears_order_events(), strategy.hears());
    (events && hears.any(H::ORDER_UPDATES), events && hears.any(H::ORDER_ENDS), hears.any(H::FILLS))
}

impl<C: ExecutionClient> CoreThread<C> {
    /// Mount slot `slot`'s [`StepHearer`] from the facts as they stand: what a history run keeps per hearer
    /// (`CoreThread::run_plan`) and what a debug build compares a kept one with.
    ///
    /// How often: once per hearer when a history run's plan or a live bar's hearer row is taken (`run_plan`,
    /// `bar_hearer_row`), and per released step of a held set; a debug build asks it at every step.
    pub(crate) fn step_hearer_now(&self, slot: usize) -> StepHearer {
        let plan = self.step_plan_now(slot);
        StepHearer {
            slot,
            stopped: self.mount_steps_held(slot),
            plan,
            extras: self.step_has_extras(slot, plan.declared),
        }
    }

    /// Mount slot `slot`'s [`StepPlan`] from the facts as they stand.
    ///
    /// How often: once per step plan resolved and per [`Self::step_hearer_now`]; a debug build asks it at every read of
    /// a kept plan.
    pub(in crate::runtime) fn step_plan_now(&self, slot: usize) -> StepPlan {
        let closes_on_paper = self.closes_on_paper(slot);
        let bar_step = self.hot.mounts[slot].as_ref().is_some_and(|m| m.strategy.hears_bar_steps());
        let (order_updates, order_ends, fills) = match self.hot.mounts[slot].as_ref() {
            Some(m) => order_and_fill_hearing(&*m.strategy),
            None => (false, false, false),
        };
        let engine = self.mount_engine(slot);
        StepPlan {
            engine,
            engine_venue: self.engine(engine).venue,
            declared: self.rare & RARE_MOUNT_MULTI != 0 && !self.hot.mount_symbols[slot].is_empty(),
            closes_on_paper,
            bar_step,
            tail: closes_on_paper || bar_step,
            order_updates,
            order_ends,
            fills,
        }
    }

    /// [`Self::step_plan`] at a slot whose row is missing or older than the generation: resolved and kept.
    ///
    /// How often: once per slot at its first read after the plan generation moved.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn resolve_step_plan(&mut self, slot: usize) -> StepPlan {
        let plan = self.step_plan_now(slot);
        if self.hot.step_plans.len() <= slot {
            // generation 0 is no generation (the core starts at 1), so a row filled in here is resolved at its read
            self.hot.step_plans.resize(slot + 1, (0, plan));
        }
        self.hot.step_plans[slot] = (self.hot.plan_gen, plan);
        plan
    }

    /// Mount slot `slot`'s LEVERAGE ROW from the facts as they stand: its budget's `max_leverage` as stated and its
    /// engine's initial margin requirement, what `LiveBroker`'s `leverage_ceiling` judges when the strategy asks.
    ///
    /// How often: once per hook broker made (a slot's first hook after the generation moved); a debug build asks it at
    /// every lend.
    pub(crate) fn leverage_row_now(&self, slot: usize) -> (Option<f64>, Option<f64>) {
        let margin = self.engine(self.mount_engine(slot)).gate.limits.initial_margin_requirement;
        (self.mount_max_leverage(slot), margin)
    }

    /// **Move the plan generation**: every plan row is resolved again at its next read. The ONE call each writer of a
    /// planned fact ends in (the root page, `runtime/plans.rs`, lists them). The leverage rows are kept in the slots'
    /// hook brokers, so they go with them, and the drain's status gate drops the routes it judged clear
    /// (`CoreCold::status_clear`, which `CoreThread::refresh_status` drops too).
    ///
    /// How often: once per writer of a planned fact (the root page's list: a mount change, an account's start or stop,
    /// a symbol's admission or release, a combo's lowering, a stop or a resume, a held step, a history core's start);
    /// never per bar of a run no writer touches.
    #[cold]
    pub(crate) fn move_plans(&mut self) {
        self.hot.plan_gen = self.hot.plan_gen.wrapping_add(1);
        // a hook broker is parked with its buffers cleared (`CoreThread::park_broker`): dropping one loses nothing
        debug_assert!(
            self.cold.hook_brokers.iter().flatten().all(|b| !b.buffers_anything()),
            "a parked hook broker holds a buffered verb"
        );
        self.cold.hook_brokers.clear();
        // the route an order of a mount takes is planned facts: the drain's status gate judges it again
        // (`CoreCold::status_clear`)
        self.cold.status_clear.clear();
        // the tick rows' book readers are planned facts too (`CoreThread::books_heard`)
        self.hear_every_book();
    }
}
