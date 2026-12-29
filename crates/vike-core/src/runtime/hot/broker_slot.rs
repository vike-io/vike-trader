//! HOT: a step's position read off the mount's own share (`StepReads::position`). The types and `grid_limits`:
//! `crates/vike-core/src/runtime/broker/slot.rs`; a leg's row find, a grid row's search and the unwind's drop:
//! `crates/vike-core/src/runtime/cold/broker_slot.rs`.

use crate::runtime::broker::slot::{StepLane, StepReads};

impl StepReads<'_> {
    /// The position and its average: [`Self::share_on`] of the step's lane, its symbol and the ledger of `slot`, the
    /// step broker's (`LiveBrokerState::slot`), its one bound checked here, at the read.
    ///
    /// How often: once per position read a step or a delivery answers (every position read and sizing verb of a usual
    /// run), in a backtest and live.
    #[inline]
    pub(super) fn position(&self, slot: usize) -> (f64, f64) {
        Self::share_on(self.lane, self.symbol, &self.ledgers[slot])
    }

    /// What a step on `lane` reads as the position of `symbol` (its own) and its average: the mount's own row of its
    /// ledger `share` (two loads), or on a declared lane the row of its instrument (the lane's venue and `symbol`),
    /// answered by its legs' quotes ([`super::slot::StepQuotes::share`]), the own row where no row names it. Never the
    /// account's: a strategy sees only its own share. The one law of the read and of a debug build's write before the
    /// call (`bar_step_call!`, `tick_step_call!`, `deliver_to_slot_as`), so the two compare like with like.
    ///
    /// How often: once per [`Self::position`]; a debug build, once per step and per delivery too.
    #[inline]
    pub(in crate::runtime) fn share_on(
        lane: StepLane<'_>,
        symbol: vike_marketdata::Symbol,
        share: &vike_execution::MountAttribution,
    ) -> (f64, f64) {
        if let StepLane::DeclaredBar(legs, venue) | StepLane::DeclaredTick(legs, venue) = lane
            && let Some(row) = legs.share(vike_model::InstrumentKey { venue, symbol })
        {
            return row;
        }
        (share.size, share.average_price)
    }
}
