//! HOT: a moment's fold with the strategies' sets asked around it (`fold_moment_held`): the history stepper's moment
//! door folds every moment of several series through it (`crate::history::CoreStepper::moment`), as a live moment
//! does. The role's contract and types: `crates/vike-core/src/runtime/moment.rs`; the live assembly, the releases,
//! the waits and the held steps: `crates/vike-core/src/runtime/cold/moment.rs`.

use super::*;

impl<C: ExecutionClient> CoreThread<C> {
    /// **A moment's fold with the strategies' sets asked around it** (the role's contract, "A strategy's set"), `hold`
    /// its close and the clock a step it holds waits from: every slot whose set holds a member is held first when its
    /// set misses a bar at that close (when the moment does not step, a LATE bar's, every one: the release below steps
    /// the ones it completes), the moment folds ([`Self::fold_moment`]), then every held step whose set is complete
    /// steps and the rest are armed for their line. One `is_empty` read on a core no such slot is on.
    ///
    /// How often: once per moment the history stepper's moment door steps (`crate::history::CoreStepper::moment`),
    /// except a one-series moment with no sibling interval on a core with no set (its fold is `fold_moment_one`), and
    /// once per live moment or late bar folded ([`Self::fold_held`]).
    #[inline(never)]
    pub(crate) fn fold_moment_held(
        &mut self,
        bars: &mut [MomentBar<'_>],
        steps: bool,
        hold: Option<(i64, i64)>,
    ) {
        if let Some((close, since)) = hold
            && !self.cold.set_slots.is_empty()
        {
            let ids: Vec<usize> = bars.iter().map(|b| b.id).collect();
            self.hold_steps(&ids, close, since, !steps);
        }
        self.fold_moment(bars, steps);
        if !self.cold.held_steps.is_empty() {
            self.release_held_steps();
            self.arm_held_waits();
        }
    }
}
