//! The Studio's CONVERSION at the backtesthub's wire, beside its other half: a walk-forward's results onto the wire and
//! back (`to_wire_walkforward_result`, the server's, and `from_wire_walkforward_result`).
//!
//! ⚠ **A failure's line is no conversion any more** (protocol 10, the strings audit's D1): every refusal crosses as the
//! hubs' refusal frame, its id in the client's call error (`vike_hub_protocol::call::HubCallError`), and the Studio
//! shows it in the words the CLI and MCP show (`vike-studio`'s `backend::backtesthub`); the class reader that sat here
//! (`run_error_from_wire`, and the prefix `RunError::wire_line` wrote) is deleted.
//!
//! ⚠ **The Studio's REQUEST conversions are gone** (the spec's `to_strategy_spec`, the slice and the scan's grid and result, with the
//! verbs `RunSlice`, `RunParamscan` and `RunWalkforward` that carried them: the research-cloud plan's row 5.4). A
//! Studio writes its run as a profile now (`crate::studio_profile`), and a `StrategySpecWire::Native` registry name,
//! the retired door decision 0064 recorded, has no frame left to arrive in.
//!
//! ⚠ **The RUNNERS left this module on 2026-11-10** for `vike_backtesthub::studio_run`, beside the daemon: this crate
//! is what the DESKTOP links, and the desktop links no engine
//! (`docs/decisions/0078-one-backtest-path-studios-local-backend-is-deleted.md`'s amendment of that day).
//!
//! History: this module MOVED here from `vike-datahub` (ruling 7 of
//! `docs/superpowers/specs/2026-09-09-datahub-market-data-wire-design.md`). Not feature-gated, and DataFusion-free by
//! construction, as `scripts/ci_feature_suite.sh`'s `studio-standalone` lane requires.

use vike_analytics::walkforward::WalkforwardResults;

use vike_backtesthub_client::wire_studio::WalkforwardResultsWire;

/// [`WalkforwardResultsWire`] → `WalkforwardResults`, the CLIENT's half of
/// [`to_wire_walkforward_result`]: every field crossed, a step's chosen values and the walk's
/// currency included. The results' source and period do not cross (they are not serialized), so
/// they read back as `None`.
pub fn from_wire_walkforward_result(wire: WalkforwardResultsWire) -> WalkforwardResults {
    let WalkforwardResultsWire {
        steps,
        overall,
        equity_curve,
        equity_timestamp,
        profitable_step_share,
        account_currency,
        engine,
        cost_model: _,
    } = wire;
    WalkforwardResults {
        steps,
        overall,
        equity_curve,
        equity_timestamp,
        profitable_step_share,
        account_currency,
        engine,
    }
}

/// `WalkforwardResults` → [`WalkforwardResultsWire`]: a FULL mirror — every step (including what
/// each one CHOSE, when the walk searched), the walk's overall results, the stitched equity curve
/// and the profitable step share. Each step crosses as itself, the parameters its own search CHOSE
/// included, each the `ParamValue` it was, parsed OUT of the profile's grid (`search::paramscan::expand_paramscan`);
/// a fixed walk records none.
pub fn to_wire_walkforward_result(r: &WalkforwardResults) -> WalkforwardResultsWire {
    WalkforwardResultsWire {
        steps: r.steps.clone(),
        overall: r.overall.clone(),
        equity_curve: r.equity_curve.clone(),
        equity_timestamp: r.equity_timestamp.clone(),
        profitable_step_share: r.profitable_step_share,
        account_currency: r.account_currency.clone(),
        engine: r.engine,
        // Stamped by `vike_backtesthub::studio_run`'s `walkforward_answer` — the results carry no record of what
        // priced them.
        cost_model: None,
    }
}

#[path = "wire_run_tests.rs"]
#[cfg(test)]
mod wire_run_tests;
