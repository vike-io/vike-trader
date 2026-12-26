//! **The mount-budget rules** (decision 0322): whether a mount's budget arms a latch, and whether its figures
//! breach it. The budget itself is configuration, `vike_model::MountBudget` (decision 0114); the live core's
//! `sweep_mount_budgets_in` and the backtest's mount sweep gather the figures and latch by these two rules, so a
//! mount latches alike in both.

use vike_model::MountBudget;

/// Whether either LATCH arm (`max_loss`, `max_notional`) is a positive cap. A budget with both
/// `None`/`<= 0.0` never latches — treated as absent (keeps `any_mount_budget` false, i.e. the
/// byte-identical path).
///
/// ⚠ [`MountBudget::max_leverage`] is deliberately NOT an arm of it: the leverage cap refuses an order
/// before it is sent and never latches, so a budget that states it alone arms no sweep
/// (`sweep_mount_budgets_in` skips it), latches nothing and restores no latch at a start.
pub fn is_active(budget: &MountBudget) -> bool {
    budget.max_loss.is_some_and(|v| v > 0.0) || budget.max_notional.is_some_and(|v| v > 0.0)
}

/// Whether a mount at `loss` (a POSITIVE figure is a loss) and gross `notional` breaches a LATCH arm:
/// past a positive [`MountBudget::max_loss`] or [`MountBudget::max_notional`]; an arm `None` or `<= 0.0` is
/// off, and a NaN figure breaches nothing. The ONE breach rule a mount latches by (`vike_core`'s
/// `sweep_mount_budgets_in`), here so the backtest latches by it too. [`MountBudget::max_leverage`] is no
/// part of it.
pub fn breached(budget: &MountBudget, loss: f64, notional: f64) -> bool {
    budget.max_loss.is_some_and(|ml| ml > 0.0 && loss > ml)
        || budget.max_notional.is_some_and(|mn| mn > 0.0 && notional > mn)
}
