//! HOT: the journaling role's backtest path. Every strategy lowering wraps the core in a `DenialMarks`
//! (`strategy_drive/broker_drain.rs`), so its two derefs and its drop (one test of the rare word, one write of
//! `CoreHot::submit_names`) run on every strategy order of a usual run. The type and its contract:
//! `crates/vike-core/src/runtime/journaling/denial_streaks.rs`; the role's root page:
//! `crates/vike-core/src/runtime/journaling.rs`; the counting behind `RARE_JOURNAL`:
//! `crates/vike-core/src/runtime/cold/denial_streaks.rs`.

use crate::runtime::journaling::denial_streaks::DenialMarks;

use super::*;

impl<C: ExecutionClient> std::ops::Deref for DenialMarks<'_, C> {
    type Target = CoreThread<C>;
    /// How often: at every read of the core through a lowering's marks: several per strategy intent lowered, in a
    /// backtest and live.
    fn deref(&self) -> &CoreThread<C> {
        self.0
    }
}

impl<C: ExecutionClient> std::ops::DerefMut for DenialMarks<'_, C> {
    /// How often: at every call on the core through a lowering's marks: several per strategy intent lowered, in a
    /// backtest and live.
    fn deref_mut(&mut self) -> &mut CoreThread<C> {
        self.0
    }
}

impl<C: ExecutionClient> Drop for DenialMarks<'_, C> {
    /// How often: once per strategy intent lowered, where its lowering ends (a panic's unwind included), in a
    /// backtest and live. `#[inline]`: one test and one store, which the drain's copies left out of line once they grew.
    #[inline]
    fn drop(&mut self) {
        // only a journaled intent sets the markers (`begin_denial_candidate`): one test of the word on any other core
        if self.0.rare & RARE_JOURNAL != 0 {
            self.0.clear_denial_marks();
        }
        self.0.hot.submit_names = None;
    }
}
