//! `MountLossAction`: what a mount's loss budget does when it is breached, and `MountBudget`, the budget itself.
//!
//! ONE type for the `policy.mount_loss_action` row (`vike_config::Policy::mount_loss_action`) and for
//! the budget the core enforces ([`MountBudget`]), with ONE default, `flatten`
//! (decision 0249 item 6: "flatten unless the operator writes cancel_only"). It was a vike-config
//! file-spelling enum, a `bool` on the budget with a default of its own (cancel-only) and a mapping
//! between the two in the composition root; it sits here because vike-config is below vike-execution
//! and both name this crate (the `DeadManAction` shape, `crate::risk::dead_man`).

use serde::{Deserialize, Serialize};

/// What a mount's loss budget does when it is breached.
///
/// Serde `snake_case`: the stored spellings are `"flatten"` and `"cancel_only"` (rows already
/// written keep their bytes), and an unknown one fails at deserialization naming the legal two.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MountLossAction {
    /// Cancel the breaching mount's own resting orders AND send a reduce-only market order that
    /// closes its attributed position, offered again at every sweep until the mount is flat.
    /// **The default**: a loss ceiling exists to stop the loss, and the other mode cancels the
    /// mount's protective stops with the rest of its orders and leaves the position standing with
    /// no cover.
    #[default]
    Flatten,
    /// Cancel the mount's own resting orders and discard its new intents, and leave its position
    /// for the operator to close. ⚠ The cancel takes the mount's resting STOPS too: the position it
    /// leaves is naked until a human closes it.
    CancelOnly,
}

vike_utility::word_enum! {
    impl MountLossAction {
        Flatten => "flatten",
        CancelOnly => "cancel_only",
    }
}

/// Optional per-mount risk BUDGET (steal/core-per-mount-budget) — the SCOPED counterpart to the
/// account-wide `vike_core::CoreConfig::max_drawdown` latch. When a mount's attributed loss or
/// gross notional exceeds its cap, the runtime latches THAT mount liquidate-only (cancels only its
/// own resting orders + optionally flattens its own attributed net position) while every OTHER
/// mount keeps trading — so a runaway experimental mount can no longer burn the shared account and
/// take the profitable maker's global drawdown latch down with it.
///
/// Supplied via `vike_core::CoreConfig::mount_budgets`, keyed by the mount's ID. Both LATCH arms
/// `None`/`<= 0.0` is INERT — treated as no budget, so it never latches and never even arms the
/// sweep (the byte-identical path). No `Default`: every budget states its [`Self::loss_action`],
/// whose one default is [`MountLossAction`]'s (decision 0249 item 6).
///
/// Its third arm, [`Self::max_leverage`], is no latch: a PRE-trade refusal of the mount's opening
/// orders, judged where they enter (its doc).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MountBudget {
    /// Max tolerated cumulative LOSS (realized net of commissions + resolver-marked unrealized), as a
    /// POSITIVE account-currency number, before this mount latches liquidate-only. `None` (or
    /// `<= 0.0`) disables the loss arm.
    pub max_loss: Option<f64>,
    /// Max tolerated GROSS notional exposure (resolver-priced) of this mount's attributed net
    /// position before it latches liquidate-only. `None` (or `<= 0.0`) disables the notional arm.
    pub max_notional: Option<f64>,
    /// What the latch does: `Flatten` ALSO submits a reduce-only MARKET to flatten the mount's
    /// attributed net position (journaled write-ahead like a margin-call liquidation), not just
    /// cancel its resting orders; `CancelOnly` leaves the position for the operator.
    pub loss_action: MountLossAction,
    /// **The mount's LEVERAGE cap** (decision 0249's leverage arm, the mount grain under decision
    /// 0181's account figure): the mount's gross notional AFTER an opening order (every row of its
    /// OWN attributed ledger at its price and contract value, the order netted into its own row),
    /// divided by its account engine's SIZING equity (decision 0048's acting equity), may not exceed
    /// it. `None`, or a figure that is not finite and `>= 1.0`, is OFF.
    ///
    /// A SOFT PRE-trade budget and nothing else: `vike_risk::judge_mount_leverage` judges it where
    /// the mount's verbs enter (`vike_core`'s `drain_broker`, and the backtest's
    /// `OrderBrokerSimulator::leverage_refusal`), against the mount's own rows. The live core counts the mount's
    /// resting orders too, its callback's earlier verbs among them, so a callback's verbs are summed in its
    /// drain's order, and judges a modify as its whole order or list at its new terms (decision 0249's amendment
    /// of 2026-12-19), and so does the backtest simulator (decision 0300's amendment of 2026-12-21). The engine's
    /// `RiskGate` is the account's
    /// hard limit. A verb over it is refused by name ([`crate::RefusalOrderDenial::OverMountLeverage`]); a covered
    /// reduce of the mount's own row, a cancel, a size-only decrease and a mass cancel pass. It is
    /// NEVER a latch (no arm of `vike_risk::budget::is_active`), never a venue write, and not part of `RiskLimits`,
    /// so no `state_hash` or journal byte moves.
    pub max_leverage: Option<f64>,
}
