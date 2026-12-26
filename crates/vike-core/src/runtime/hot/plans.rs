//! HOT: a mount slot's step plan read by number (`step_plan`): every bar step that reads the tables, every fill and
//! every heard order event of a usual run. The role's contract, its rows and its writers:
//! `crates/vike-core/src/runtime/plans.rs`; the resolve and the generation's move:
//! `crates/vike-core/src/runtime/cold/plans.rs`.

use crate::runtime::plans::StepPlan;

use super::*;

impl<C: ExecutionClient> CoreThread<C> {
    /// Mount slot `slot`'s [`StepPlan`]: the row kept at this generation, else resolved now (cold). A debug build
    /// resolves it afresh and asserts the kept one equals it (`runtime/plans.rs`'s module doc).
    ///
    /// `inline(always)`: every bar step reads it; F0 2026-12-08, unmarked with the 12 other bar-fold phase marks:
    /// core-msg +91/bar, folio 100 full +4279/step.
    ///
    /// How often: once per bar step that reads the slot's tables (`step_mount_on_bar_over`), once per fill and per
    /// heard order event delivered to a mount (`dispatch_applied_fills_rounds`, `deliver_order_event`); the resolve
    /// only at a slot's first read after the plan generation moved.
    #[inline(always)]
    pub(crate) fn step_plan(&mut self, slot: usize) -> StepPlan {
        match self.hot.step_plans.get(slot) {
            Some(&(at, plan)) if at == self.hot.plan_gen => {
                // a hook's panic empties its slot with no plan writer (decision 0302): an emptied slot's row is kept
                debug_assert!(
                    self.hot.mounts[slot].is_none() || plan == self.step_plan_now(slot),
                    "slot {slot}'s step plan moved with no writer moving the plan generation: kept {plan:?}"
                );
                plan
            }
            _ => self.resolve_step_plan(slot),
        }
    }
}
