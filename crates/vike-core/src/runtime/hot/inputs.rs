//! HOT: a mount's inputs as of one event: one bit of the rare word on every order event, fill and tick hook
//! delivered to a mount of a usual run (`inputs_at`). The role's contract, its types and everything a mount that
//! reads inputs pays: `crates/vike-core/src/runtime/cold/inputs.rs`.

use super::*;

impl<C: ExecutionClient> CoreThread<C> {
    /// Mount `index`'s inputs as of `at` (an event's time), `None` for a mount that reads none: one bit
    /// (`RARE_INPUTS`) on a core whose mounts read none, the cold book read out of line.
    ///
    /// How often: once per order event or fill delivered to a mount (`deliver_to_slot_as`), once per general
    /// hook (`step_mount_hook_any`) and once per tick step of a mount whose step lends extras
    /// (`lend_step_extras`), in a backtest and live: one test of the rare word.
    #[inline]
    pub(crate) fn inputs_at(&self, index: usize, at: i64) -> Option<InputsAt> {
        if self.rare & RARE_INPUTS == 0 {
            return None;
        }
        self.inputs_of_at(index, at)
    }
}
