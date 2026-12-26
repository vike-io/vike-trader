//! COLD: a step's position looked up where the slot's kept index does not name it (`StepReads::position_found`), the
//! grid of an engine that holds a grid row (`grid_of_row`), and the slot's hold dropped by an unwind out of the
//! strategy's call (`SlotHold`'s `Drop`, decision 0302). The types and `grid_limits`:
//! `crates/vike-core/src/runtime/broker/slot.rs`; the backtest path: `crates/vike-core/src/runtime/hot/broker_slot.rs`.

use crate::runtime::broker::slot::{PositionAt, SlotHold, StepReads};

impl StepReads<'_> {
    /// How often: once per slot whose kept index no longer names its key (its first read, an account's new key, a
    /// restore); never per bar once found.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn position_found(&self) -> (f64, f64) {
        let account = self.account;
        let at = account.positions.get_index_of(&self.position_key);
        self.seen.set(Some((
            self.position_key.0.symbol,
            match at {
                Some(at) => PositionAt::At(at),
                None => PositionAt::Absent {
                    epoch: account.values_epoch(),
                    keys: account.positions.len(),
                },
            },
        )));
        at.and_then(|at| account.positions.get_index(at))
            .map_or((0.0, 0.0), |(_, p)| (p.size, p.average_price))
    }
}

/// [`grid_limits`] of an engine holding a grid row: `grid_for`'s row search, out of the scalars' line.
///
/// How often: once per grid taken again (`CoreThread::refresh_mount_trading`) on an engine that holds a grid row; never
/// per step or delivery.
#[cold]
#[inline(never)]
pub(in crate::runtime) fn grid_of_row(
    limits: &vike_model::RiskLimits,
    symbol: vike_marketdata::Symbol,
) -> [f64; 4] {
    let g = limits.grid_for(symbol);
    [g.lot_size, g.tick_size, g.min_qty, g.min_notional].map(|l| l.unwrap_or(0.0))
}

impl Drop for SlotHold<'_> {
    /// Reached only by an unwind out of the strategy's call: the broker, then the mount, dropped in their slots (the
    /// order the step's two taken locals dropped in).
    ///
    /// `inline(never)` (rule R5, a rare path): unmarked, the code of the two delivery loops moved with this body's
    /// size, which a regroup of the crate's codegen units took from 1931 bytes to 187 (`dispatch_order_events` +2
    /// instructions a fill, `dispatch_applied_fills_rounds` +3); marked, both loops keep their size and their count
    /// under either grouping (F0 2026-12-25).
    ///
    /// How often: never on the normal path (the step forgets the hold); once per unwind out of a strategy's call.
    #[inline(never)]
    fn drop(&mut self) {
        *self.broker = None;
        *self.mount = None;
    }
}
