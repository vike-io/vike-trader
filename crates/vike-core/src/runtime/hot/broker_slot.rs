//! HOT: a step's position read off its engine at the slot's kept index (`StepReads::position`). The types and
//! `grid_limits`: `crates/vike-core/src/runtime/broker/slot.rs`; the first find, a grid row's search and the unwind's
//! drop: `crates/vike-core/src/runtime/cold/broker_slot.rs`.

use crate::runtime::broker::slot::{PositionAt, StepReads};

impl StepReads<'_> {
    /// The position and its average: at the index the slot last found it, checked by its key, else looked up and
    /// the index kept.
    ///
    /// How often: once per position read a step or a delivery answers off its engine (every position read and sizing
    /// verb of a usual run), in a backtest and live.
    #[inline]
    pub(super) fn position(&self) -> (f64, f64) {
        let account = self.account;
        let symbol = self.position_key.0.symbol;
        let kept = match self.seen.get() {
            Some((seen, PositionAt::At(at))) if seen == symbol => account
                .positions
                .get_index(at)
                .filter(|(k, _)| **k == self.position_key)
                .map(|(_, p)| (p.size, p.average_price)),
            Some((seen, PositionAt::Absent { epoch, keys }))
                if seen == symbol
                    && epoch == account.values_epoch()
                    && keys == account.positions.len() =>
            {
                Some((0.0, 0.0))
            }
            _ => None,
        };
        kept.unwrap_or_else(|| self.position_found())
    }
}
