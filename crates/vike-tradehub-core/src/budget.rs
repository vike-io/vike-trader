//! The operator risk budget a mount folds: the `[risk]` merge, the armed defaults, the live refusal.

use crate::EngineError;
#[cfg(doc)]
use crate::venue_would_go_live;

/// Example value + one-line meaning per account-dependent cap, so the diagnostic's `[risk]` table
/// is copy-pasteable. Keyed by the names [`require_live_risk_budget`] pushes into `missing`;
/// `every_missing_key_has_an_example` fails until a new cap gains a row.
/// ⚠ `position_value_max` is PER SYMBOL, as its name says (one position): `vike_risk::RiskGate::check_inner`'s
/// `over-max-exposure` lane prices
/// `ctx.contract_value.gross_notional(ctx.position_size + side*qty, ctx.mark_price)` for ONE symbol in
/// ONE engine. Text saying "across venues" makes an operator size it for the whole book and get a cap
/// N times looser than written.
/// ⚠ The cross-symbol cap is `policy.account_positions_value_max`
/// (`vike_model::RiskLimits::max_account_exposure`, a pre-folded scalar on the `Copy`
/// `vike_risk::RiskContext`, computed on the cold path so nothing joined the measured
/// `p99 < 10µs` hop). It is deliberately NOT part of the live refusal, so this table stays the two
/// caps a live mount demands.
pub(crate) const BUDGET_EXAMPLES: &[(&str, &str, &str)] = &[
    ("order_value_max", "5000.0", "cap on ONE order's notional"),
    ("position_value_max", "25000.0", "cap on ONE symbol's projected open notional"),
];

/// **The mount-time STOP for venue-owned `[risk]` fields** (decision 0156 item 7): an account at
/// `demo` or `live` mounts the venue's own instrument grid, so a profile that sets `tick_size`,
/// `lot_size`, `order_units_min` or `order_value_min` REFUSES that mount — `EngineError::VenueOwnedRiskFields`,
/// naming every offending key, which `crate::RuntimeError::RiskBudget` carries to the daemon's exit.
/// A `paper` account fetches no grid and may use them; no profile is no refusal. Asked in
/// [`make_engine`] before any credential is read.
pub(crate) fn refuse_venue_owned_fields(
    venue: &str,
    profile: Option<&vike_model::ProfileRisk>,
    tier: vike_model::AccountTier,
) -> Result<(), EngineError> {
    let Some(profile) = profile else { return Ok(()) };
    if vike_model::GridFetch::for_tier(tier) != vike_model::GridFetch::VenueFetched {
        return Ok(());
    }
    let fields: Vec<&'static str> = profile.venue_owned_fields_set();
    if fields.is_empty() {
        return Ok(());
    }
    Err(EngineError::VenueOwnedRiskFields { venue: venue.to_string(), tier, fields })
}

/// The merge [`make_engine`] applies to fold an operator's `[risk]` budget onto a venue's resolved
/// `limits`, a function of its own so it is unit-testable without the REAL venue fetch a
/// `make_engine` call needs (network-free CI cannot reach that path).
///
/// The grid source is the mounted ACCOUNT's `tier` ([`vike_model::GridFetch::for_tier`], decision
/// 0156 item 7): a `paper` account is assembled without a venue fetch, so the profile may supply the
/// instrument grid; a `demo`/`live` account's `limits` came from a venue fetch (or its venue-owned
/// fallback), so the instrument-grid fields never come from the profile
/// (`ProfileRisk::apply_to`'s doc). `profile: None` leaves `limits` untouched (byte-identical).
/// `profile: Some` merges via [`vike_model::ProfileRisk::apply_to`]. A venue-owned field on a
/// `demo`/`live` account never reaches here — [`refuse_venue_owned_fields`] refused the mount first —
/// so this fallback is defense-in-depth: if `apply_to` still errors it falls back to
/// [`vike_model::ProfileRisk::apply_operator_budget_only`], which still arms every operator-owned
/// field and drops ONLY the offending ones, naming them at `error!` — never the whole budget behind
/// one log line (a silent-degrade class a review caught).
pub(crate) fn merge_operator_budget(
    venue: &str,
    limits: vike_model::RiskLimits,
    profile: Option<&vike_model::ProfileRisk>,
    tier: vike_model::AccountTier,
) -> vike_model::RiskLimits {
    let Some(profile) = profile else { return limits };
    match profile.apply_to(limits.clone(), vike_model::GridFetch::for_tier(tier)) {
        Ok(merged) => merged,
        Err(e) => {
            tracing::error!(
                venue,
                error = %e,
                "risk profile rejected at merge (a venue-owned instrument field, or an \
                 out-of-range value — see `error`) — dropping ONLY the offending field(s); the \
                 operator's risk budget (order_value_max/position_value_max/\
                 orders_per_window_max/orders_window_ms/leverage_max + its derived \
                 initial_margin_requirement/equity_reserve_percent) still arms on this venue"
            );
            profile.apply_operator_budget_only(limits)
        }
    }
}

// ---- the operator budget splits in two
// (`docs/superpowers/plans/2026-07-28-runprofile-wiring.md`, Task 6): universally defaultable ->
// `arm_universal_defaults` (armed at mount, always); account-dependent ->
// `require_live_risk_budget` (a live mount refuses to start). `RiskGate::check` guards each cap
// with `if let Some(cap)`, so `None` means the check NEVER RUNS: without this split a live run
// with no profile enforced the venue's lot grid and nothing else. ----

/// The always-armed order throttle: the reference risk-engine default
/// (100 orders per second), reconciled against every per-venue
/// [`vike_bridge_core::ratelimit::RateGate`] so the two throttles never fight. `window_ms` stays
/// `RiskLimits::new()`'s 1000, so this is 100 orders/s — ABOVE every real venue budget: tightest is
/// Deribit Tier4 at **5/s** ([`vike_venues::venue_rate_limits::DERIBIT`]`.orders`, wired by
/// `crates/bridges/deribit/src/transport/ratelimit.rs`); OKX 50/2s ≈ 25/s, Bybit 9/s, Binance spot 90/10s ≈
/// 9/s and perp 270/10s = 27/s, Aster spot 90/min = 1.5/s and perp 1080/min = 18/s.
///
/// That direction is load-bearing: `RiskGate`'s throttle DENIES outright (drops the order) while a
/// venue `RateGate` only BLOCKS until a slot frees. A cap below or near a venue budget would drop
/// sustained flow the transport would have queued; above all of them it is inert in normal
/// operation and trips only a runaway loop.
pub(crate) const ARMED_MAX_ORDERS_PER_WINDOW: usize = 100;

/// Arm the operator-budget fields with a UNIVERSALLY-safe default (today: the order throttle).
/// Called from [`crate::make_engine`] immediately before the `initial_margin_requirement` rescue and AFTER
/// [`merge_operator_budget`], never before: the merge takes `orders_per_window_max`/`orders_window_ms`
/// UNCONDITIONALLY from any profile, so rescuing first would let a profile's serde-default `None`
/// silently win the moment ANY profile is merged.
///
/// Not rescued here: `leverage_max` (it converts to `initial_margin_requirement` at the config edge, so that
/// rescue is the single place "no leverage unless asked", i.e. 1×, is armed — issue #822 removed
/// an inert duplicate), and `equity_reserve_percent` (`RiskLimits::required_free_buying_power_percent`, a plain `f64` already `0.0` on every path, the
/// inert no-haircut value; [`merge_operator_budget`] threads a profile's own value through).
pub(crate) fn arm_universal_defaults(mut limits: vike_model::RiskLimits) -> vike_model::RiskLimits {
    limits.max_orders_per_window =
        limits.max_orders_per_window.or(Some(ARMED_MAX_ORDERS_PER_WINDOW));
    limits
}

/// The live refusal: an ACCOUNT-DEPENDENT cap has no universal safe value (too large never trips,
/// too small rejects every real order), so a LIVE mount REFUSES TO START unless BOTH
/// `order_value_max` and `position_value_max` reached `limits` (`RiskLimits::max_notional_per_order` /
/// `max_total_exposure`, the journal's names). `Err` names EVERY missing `[risk]` key, so one fix cycle
/// closes the gate.
///
/// Checked ONLY for a venue the operator intends live, from two sites in [`crate::make_engine`]'s
/// mount: PRE-CONNECT (the contract fold, when the bridge's `resolve` — the probe behind
/// [`venue_would_go_live`] — answers armed at the account's tier; the primary, before any venue
/// session exists) and post-merge (gated on `live_venues` holding the mount's route key; the
/// backstop for a live arm without a probe row). Paper and backtest mounts reach neither and may
/// run unbounded.
///
/// `profile_supplied` (`AdapterEnv::risk_profile.is_some()`) changes only the DIAGNOSTIC of
/// [`EngineError::MissingRiskBudget`], never the verdict: `limits` cannot tell "no profile" from "a
/// profile omitting these caps". Public for the roster tests in
/// `crates/vike-gatewayhub/tests/trade_roster/mount_roster.rs` (docs/decisions/0096).
pub fn require_live_risk_budget(
    venue: &str,
    limits: &vike_model::RiskLimits,
    profile_supplied: bool,
) -> Result<(), EngineError> {
    let mut missing = Vec::new();
    if limits.max_notional_per_order.is_none() {
        missing.push("order_value_max");
    }
    if limits.max_total_exposure.is_none() {
        missing.push("position_value_max");
    }
    if missing.is_empty() {
        Ok(())
    } else {
        Err(EngineError::MissingRiskBudget { venue: venue.to_string(), missing, profile_supplied })
    }
}

#[path = "budget_tests.rs"]
#[cfg(test)]
mod budget_tests;
