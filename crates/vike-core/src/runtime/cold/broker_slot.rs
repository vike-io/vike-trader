//! COLD: the row of a mount's ledger a declared leg's read names (`share_row`), the grid of an engine that holds a grid
//! row (`grid_of_row`), and the slot's hold dropped by an unwind out of the strategy's call (`SlotHold`'s `Drop`,
//! decision 0302). The types and `grid_limits`: `crates/vike-core/src/runtime/broker/slot.rs`; the backtest path:
//! `crates/vike-core/src/runtime/hot/broker_slot.rs`.

use crate::runtime::broker::slot::SlotHold;
use crate::runtime::core_thread::LeverageRowKey;
use vike_execution::MountAttribution;

/// The row of `ledger` (a mount's whole ledger) that `key` names ([`LeverageRowKey`], `CoreThread::leverage_row_key`'s
/// answer): the own row at `None`, else the leg's ([`MountAttribution::leg`]); `None` where the mount never traded the
/// leg, which holds nothing. The one finder of a row for the leverage cap and for a strategy's reads of its legs, so
/// what the cap judges and what the strategy reads are one row.
///
/// How often: once per declared leg's position or price a strategy reads, per row a lent lane's hook writes and per
/// leverage row the cap reads; never on the own-symbol path of a mount that declared no leg.
#[inline]
pub(in crate::runtime) fn share_row<'a>(
    ledger: &'a MountAttribution,
    key: &LeverageRowKey,
) -> Option<&'a MountAttribution> {
    match key {
        None => Some(ledger),
        Some((at, account)) => ledger.leg(*at, account.as_ref()),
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
