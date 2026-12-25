//! The `[[trading_status]]` schedule and the top-level `not_active_policy` key (decision 0305's backtest half):
//! the account's trading status over the run, each row the status from its `at` on (`active` before the first
//! row), and what the run's strategy, every mount of a portfolio, has done for it on each change. The
//! simulator runs both (`vike_simulator::StrategyEngineConfig::trading_status`, `not_active_policy`) with the
//! live predicate and the live policy's one decision; this file reads them and refuses what would mean
//! nothing (`ProfileBacktest::trading_status_refusals`, which `validate` calls once).
//!
//! ```toml
//! not_active_policy = "stop"      # pause (the default) | stop | keep_running
//!
//! [[trading_status]]
//! at = "2024-03-01T12"
//! state = "halted"
//! cause = "Operator"
//!
//! [[trading_status]]
//! at = "2024-03-02"
//! state = "active"
//! ```
//!
//! Absent (every profile written before the table) is always `active`, byte-identical.

use serde::Deserialize;
use vike_model::{TradingState, TradingStatus, TradingStatusCause, TradingStatusScope};

use super::{ProfileBacktest, parse_timestamp};
use crate::HarnessError;
use crate::run::refusals::RefusalBacktestProfile;

/// One `[[trading_status]]` row: the account's status from `at` on.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "profile-schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct ProfileTradingStatus {
    /// When this status begins, in `data.from`'s grammar (an epoch-ms integer as a string, `YYYY-MM-DDTHH` or
    /// `YYYY-MM-DD` UTC): it takes effect at the first bar that OPENS at or after it, on a tick run at the
    /// first event at or after it. Each row later than the one before, none after `data.to`.
    pub at: String,
    /// The step from `at` on: `active`, `reducing` (an order passes only when it reduces the position) or
    /// `halted` (only a reduce the position covers), judged by the live predicate before every other check.
    #[cfg_attr(feature = "profile-schema", schemars(with = "String"))]
    pub state: TradingState,
    /// Why it is not active: a `vike_model::TradingStatusCause` variant (`Operator`, `HaltFile`,
    /// `GatewayLinkDown`, `AwaitingReconcile`, …), which names the refusal and tells the policy whether to act
    /// (a link cause cancels nothing). Stated exactly when `state` is not `active`; a mount's own cause
    /// (`MountBudgetLatch`) is refused, a mount's budget being the run's own (`[[mounts]]`' `max_loss`).
    #[cfg_attr(feature = "profile-schema", schemars(with = "Option<String>"))]
    #[serde(default)]
    pub cause: Option<TradingStatusCause>,
}

impl ProfileBacktest {
    /// The schedule as the simulator takes it (`vike_simulator::StrategyEngineConfig::trading_status`): each
    /// row's status from its `at`, in order; empty for a profile with none. A row whose `at` does not parse is
    /// its error.
    pub(crate) fn trading_status_points(&self) -> Result<Vec<TradingStatus>, HarnessError> {
        self.trading_status
            .iter()
            .enumerate()
            .map(|(i, row)| {
                let at = parse_timestamp(&row.at)?;
                status_of(row, at)
                    .ok_or_else(|| RefusalBacktestProfile::TradingStatusCauseMismatch { i }.into())
            })
            .collect()
    }

    /// The load-time rules of `[[trading_status]]` and `not_active_policy`, in row order: a row's `at` parses,
    /// each row is later than the one before and none is after `data.to`, a cause stands at its step (stated
    /// exactly when the state is not active, at the step a cause with one of its own has) and is no mount's
    /// own, and a policy is stated only where it can act: beside a schedule, or in a portfolio whose mount states a
    /// `max_loss` (its budget latch takes the mount out of `Active` too).
    pub(super) fn trading_status_refusals(&self) -> Vec<(&'static str, HarnessError)> {
        let mut out: Vec<(&'static str, HarnessError)> = Vec::new();
        let latches = self.mounts.iter().any(|m| m.max_loss.is_some());
        if self.not_active_policy.is_some() && self.trading_status.is_empty() && !latches {
            out.push((
                "not_active_policy",
                RefusalBacktestProfile::NotActivePolicyWithoutSchedule.into(),
            ));
        }
        let end = self.range().ok().and_then(|r| r.end);
        let mut before: Option<i64> = None;
        for (i, row) in self.trading_status.iter().enumerate() {
            if row.cause.is_some_and(|cause| cause.scope() == TradingStatusScope::Mount) {
                let e = RefusalBacktestProfile::TradingStatusMountCause { i };
                out.push(("trading_status.cause", e.into()));
            } else if status_of(row, 0).is_none() {
                let e = RefusalBacktestProfile::TradingStatusCauseMismatch { i };
                out.push(("trading_status.cause", e.into()));
            }
            let at = match parse_timestamp(&row.at) {
                Ok(at) => at,
                Err(e) => {
                    out.push(("trading_status.at", e));
                    continue;
                }
            };
            if before.is_some_and(|b| at <= b) {
                out.push((
                    "trading_status.at",
                    RefusalBacktestProfile::TradingStatusNotLater { i }.into(),
                ));
            }
            if end.is_some_and(|end| at > end) {
                out.push((
                    "trading_status.at",
                    RefusalBacktestProfile::TradingStatusAfterDataTo { i }.into(),
                ));
            }
            before = Some(at);
        }
        out
    }
}

/// `row`'s status from `at`, or `None` when its cause does not stand at its state: the status's own rule
/// (`TradingStatus::new`: a cause with a step of its own stands at it, an active row names none).
fn status_of(row: &ProfileTradingStatus, at: i64) -> Option<TradingStatus> {
    // the run is one account: no route
    match (row.state, row.cause) {
        (TradingState::Active, None) => Some(TradingStatus::active(None, at)),
        (state, Some(cause)) => TradingStatus::new(None, state, cause, at),
        (_, None) => None,
    }
}
