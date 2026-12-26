//! COLD: the `Rebalance` arm's refusal (`refuse_commanded_rebalance`): a commanded rebalance is refused in
//! words. The dispatcher: `crates/vike-core/src/runtime/hot/routed.rs`.

use super::*;

impl<C: ExecutionClient> CoreThread<C> {
    /// The `Rebalance` arm's refusal, in words on the ring; a replay core says nothing. Out of line, so the dispatcher
    /// every order crosses does not grow by its formatting (F0).
    ///
    /// How often: once per `Rebalance` intent the dispatcher lowers (a commanded one: always refused); never for
    /// another intent.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn refuse_commanded_rebalance(
        &mut self,
        spec: &vike_model::RebalanceRequest,
    ) {
        if self.hot.config.replay_core {
            return;
        }
        self.say_note(&NoteCoreOrder::RebalanceCommanded {
            rebalance: vike_execution::rebalance::rebalance_name(spec),
            denial: vike_model::RefusalOrderDenial::BrokenRebalance,
        });
    }
}
