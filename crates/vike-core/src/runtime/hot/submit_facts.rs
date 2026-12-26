//! HOT: a mount slot's strategy code read as kept (`mount_strategy_code`): once per mint on a mount's route, every
//! strategy order of a usual run. The role's contract and the two facts' derivations:
//! `crates/vike-core/src/runtime/cold/submit_facts.rs`.

use crate::runtime::cold::submit_facts::strategy_code_of;
use vike_model::orders::client_id::OrderClientIdStrategyCode;

use super::*;

impl<C: ExecutionClient> CoreThread<C> {
    /// Mount slot `slot`'s strategy code while a mount holds it, `NONE` otherwise: the code kept since the slot was
    /// made, no read of the mount itself. A debug build reads the mount's and asserts they are equal
    /// (`cold/submit_facts.rs`'s module doc).
    ///
    /// How often: once per mint on a mount's route (`order_client_id_who`): every strategy order of a usual run.
    #[inline]
    pub(crate) fn mount_strategy_code(&self, slot: usize) -> OrderClientIdStrategyCode {
        let code = match self.hot.mounts.get(slot) {
            Some(Some(_)) => self.hot.mount_order_client_id_codes[slot],
            _ => OrderClientIdStrategyCode::NONE,
        };
        debug_assert_eq!(
            code,
            self.hot
                .mounts
                .get(slot)
                .and_then(Option::as_ref)
                .map_or(OrderClientIdStrategyCode::NONE, |m| strategy_code_of(m)),
            "slot {slot}'s strategy code moved after the slot was made"
        );
        code
    }
}
