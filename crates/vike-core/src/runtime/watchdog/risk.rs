//! The RISK role's page: the margin call, the equity-drawdown latch, the per-mount budget latch and the risk clock
//! that runs them between bars. It keeps what files outside the role name by this path: the clock's stages
//! (`RiskClockStage`, a key of the core's state) and a price-only feed's tier (`feed_tier`). The sweeps, the latch's
//! gathers and a mount's valuation: `crates/vike-core/src/runtime/cold/risk.rs`. The one function a fill pays:
//! `crates/vike-core/src/runtime/hot/risk.rs`'s `mount_row_account_key`.

use super::*;

/// A stage of the risk clock ([`CoreThread::sweep_risk_clock`]), each under its own guard
/// ([`CoreThread::clock_stage`]); its word is read only by the log line its panic writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum RiskClockStage {
    MarginCall,
    DrawdownLatch,
    MountBudgets,
    DeliveryWindow,
    AccountRulePeaks,
}

impl RiskClockStage {
    /// The stage's word, for its log line.
    pub(crate) fn word(self) -> &'static str {
        match self {
            RiskClockStage::MarginCall => "margin call",
            RiskClockStage::DrawdownLatch => "drawdown latch",
            RiskClockStage::MountBudgets => "mount budgets",
            RiskClockStage::DeliveryWindow => "delivery window",
            RiskClockStage::AccountRulePeaks => "account rule peaks",
        }
    }
}

/// The tier `venue`'s price-only feed dials ([`PriceOnlyConfig::price_source`]), `None` without one: what
/// `vike_risk::basis::network_differs` compares a book's tier with, for an engine ([`CoreThread::off_network`]) and a
/// held book (`late_join.rs`'s `judge_held_networks`) alike.
pub(crate) fn feed_tier(
    price_only: Option<&PriceOnlyConfig>,
    venue: vike_model::Venue,
) -> Option<vike_model::AccountTier> {
    price_only.and_then(|po| po.price_source.get(&venue).copied())
}
