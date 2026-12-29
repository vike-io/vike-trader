//! Unit tests of the operator risk budget: the `[risk]` merge, armed defaults, live refusal.
//!
//! The PRE-CONNECT budget refusal. The probe's roster tests (each venue's credential shapes through
//! its bridge's `resolve`, at the account's tier) run where the registry is:
//! `crates/vike-gatewayhub/tests/trade_roster/mount_roster.rs`'s `preconnect` module.

use vike_model::AccountTier;
use vike_order_sessions::test_support::key;

// ---- merge_operator_budget: the merge site `make_engine` calls, pinned DIRECTLY ----
// The base is shaped like a REAL `RiskLimits::from_properties` fetch. The grid source is the
// started account's TIER (decision 0156 item 7), so mapping a `demo`/`live` tier to
// `NoGridFetched` makes `venue_owned_field_conflict_arms_the_operator_budget_via_the_fallback` see the profile's
// illegal grid WIN instead of being dropped — that test fails first. The REFUSAL of those fields on a
// `demo`/`live` start is `refuse_venue_owned_fields`, pinned below.

fn venue_fetched_limits() -> vike_model::RiskLimits {
    vike_model::RiskLimits {
        tick_size: Some(0.5),
        lot_size: Some(0.01),
        min_qty: Some(0.01),
        min_notional: Some(10.0),
        ..vike_model::RiskLimits::new()
    }
}

#[test]
fn merge_operator_budget_none_leaves_limits_untouched() {
    let base = venue_fetched_limits();
    let got = super::merge_operator_budget("binance", base.clone(), None, AccountTier::Live);
    assert_eq!(got, base, "no profile threaded in must be a byte-identical no-op");
}

/// A clean profile arms the operator budget AND leaves the REAL fetched grid alone: the call
/// site routes through `VenueFetched` (not only `ProfileRisk::apply_to` in isolation).
#[test]
fn merge_operator_budget_arms_operator_fields_and_keeps_the_venue_grid() {
    let base = venue_fetched_limits();
    let profile = vike_model::ProfileRisk {
        order_value_max: Some(100.0),
        position_value_max: Some(500.0),
        ..vike_model::ProfileRisk::default()
    };
    let got =
        super::merge_operator_budget("binance", base.clone(), Some(&profile), AccountTier::Live);
    assert_eq!(got.tick_size, base.tick_size, "venue grid must stay the REAL fetched value");
    assert_eq!(got.lot_size, base.lot_size);
    assert_eq!(got.min_qty, base.min_qty);
    assert_eq!(got.min_notional, base.min_notional);
    assert_eq!(got.max_notional_per_order, Some(100.0));
    assert_eq!(got.max_total_exposure, Some(500.0));
}

/// Regression: a profile that ALSO (illegally) sets a venue-owned field over a REAL fetched grid
/// must not zero the whole operator budget: only that field is dropped (the fetched value stays)
/// and every operator-owned field still arms.
#[test]
fn venue_owned_field_conflict_arms_the_operator_budget_via_the_fallback() {
    let base = venue_fetched_limits();
    let profile = vike_model::ProfileRisk {
        tick_size: Some(999.0), // illegal under a real venue fetch
        order_value_max: Some(100.0),
        position_value_max: Some(500.0),
        orders_per_window_max: Some(5),
        orders_window_ms: 2000,
        ..vike_model::ProfileRisk::default()
    };
    let got =
        super::merge_operator_budget("binance", base.clone(), Some(&profile), AccountTier::Live);
    assert_eq!(
        got.tick_size, base.tick_size,
        "the illegal venue-owned override must be dropped, not honored"
    );
    assert_eq!(
        got.max_notional_per_order,
        Some(100.0),
        "the operator budget must still arm despite the unrelated venue-field conflict"
    );
    assert_eq!(got.max_total_exposure, Some(500.0));
    assert_eq!(got.max_orders_per_window, Some(5));
    assert_eq!(got.window_ms, 2000);
}

/// **A `demo` or `live` start REFUSES a run profile that sets the venue's grid** — the refusal that
/// used to be made at LOAD for a `mode = "live"` profile (decision 0156 item 7 deleted `mode`, and
/// with it that load-time check). Each of `tick_size`/`lot_size`/`order_units_min`/`order_value_min` on its
/// own is a `EngineError::VenueOwnedRiskFields` naming that key and the tier, asked before any
/// credential is read; the message names the fix. No profile, or an operator-only one, is no refusal.
#[test]
fn a_demo_or_live_start_refuses_every_venue_owned_profile_field() {
    let fields: [(&str, vike_model::ProfileRisk); 4] = [
        (
            "risk.tick_size",
            vike_model::ProfileRisk { tick_size: Some(999.0), ..Default::default() },
        ),
        ("risk.lot_size", vike_model::ProfileRisk { lot_size: Some(999.0), ..Default::default() }),
        (
            "risk.order_units_min",
            vike_model::ProfileRisk { order_units_min: Some(999.0), ..Default::default() },
        ),
        (
            "risk.order_value_min",
            vike_model::ProfileRisk { order_value_min: Some(999.0), ..Default::default() },
        ),
    ];
    for tier in [AccountTier::Demo, AccountTier::Live] {
        for (field, profile) in &fields {
            let err = super::refuse_venue_owned_fields("binance", Some(profile), tier)
                .expect_err("a demo/live mount owns no profile grid");
            let super::EngineError::VenueOwnedRiskFields { venue, tier: got, fields: named } = &err
            else {
                panic!("expected VenueOwnedRiskFields, got {err:?}")
            };
            assert_eq!((venue.as_str(), *got, named.as_slice()), ("binance", tier, &[*field][..]));
            let msg = err.to_string();
            assert!(msg.contains(field) && msg.contains("refused"), "{msg}");
        }
        let operator_only = vike_model::ProfileRisk {
            order_value_max: Some(100.0),
            ..vike_model::ProfileRisk::default()
        };
        assert!(super::refuse_venue_owned_fields("binance", Some(&operator_only), tier).is_ok());
        assert!(super::refuse_venue_owned_fields("binance", None, tier).is_ok());
    }
}

/// A `paper` account fetches no grid and is never refused for the fields.
#[test]
fn a_paper_start_is_not_refused_for_the_profiles_grid() {
    let profile = vike_model::ProfileRisk {
        tick_size: Some(0.25),
        lot_size: Some(0.5),
        order_units_min: Some(0.75),
        order_value_min: Some(2.5),
        ..vike_model::ProfileRisk::default()
    };
    assert!(
        super::refuse_venue_owned_fields("binance", Some(&profile), AccountTier::Paper).is_ok()
    );
}

/// …and a `paper` account, which fetches no grid, takes the profile's: the same profile that a
/// `demo`/`live` start refuses is the paper simulator's only grid.
#[test]
fn a_paper_start_takes_the_profiles_grid() {
    let profile = vike_model::ProfileRisk {
        tick_size: Some(0.25),
        lot_size: Some(0.5),
        order_units_min: Some(0.75),
        order_value_min: Some(2.5),
        ..vike_model::ProfileRisk::default()
    };
    let got = super::merge_operator_budget(
        "binance",
        vike_model::RiskLimits::new(),
        Some(&profile),
        AccountTier::Paper,
    );
    assert_eq!(
        (got.tick_size, got.lot_size, got.min_qty, got.min_notional),
        (Some(0.25), Some(0.5), Some(0.75), Some(2.5))
    );
}

// ---- `arm_universal_defaults` / `require_live_risk_budget`, pinned DIRECTLY ----
// A network-free test cannot drive a LIVE `make_engine` arm, so the pure functions its live call
// site invokes are the proof. Each test below was confirmed to fail with its fix commented out.

fn market_order(symbol: &str, qty: f64) -> vike_model::OrderRequest {
    vike_model::OrderRequest {
        order_client_id: key("t"),
        venue: vike_model::Venue::Binance,
        symbol: symbol.into(),
        side: 1,
        qty,
        order_type: vike_model::OrderType::Market,
        ..Default::default()
    }
}

#[test]
fn arm_universal_defaults_arms_the_throttle_when_absent() {
    let armed = super::arm_universal_defaults(vike_model::RiskLimits::new());
    assert_eq!(armed.max_orders_per_window, Some(super::ARMED_MAX_ORDERS_PER_WINDOW));
    assert_eq!(armed.window_ms, 1000, "untouched -> RiskLimits::new()'s own 1000ms default");
    // `max_leverage` is NOT armed (#822): a `Some(1.0)` enforced nothing and duplicated the
    // `initial_margin_requirement` rescue. It stays whatever reached this fn.
    assert_eq!(armed.max_leverage, None);
    // required_free_buying_power_percent needs no rescue: already 0.0 from RiskLimits::new().
    assert_eq!(armed.required_free_buying_power_percent, 0.0);
}

/// Compose, not fight: an explicit value (as `merge_operator_budget` leaves a profile's) is never
/// clobbered by the default; `.or(..)` only fills a `None`.
#[test]
fn arm_universal_defaults_never_overrides_an_explicit_value() {
    let explicit = vike_model::RiskLimits {
        max_orders_per_window: Some(7),
        window_ms: 500,
        max_leverage: Some(3.0),
        ..vike_model::RiskLimits::new()
    };
    let armed = super::arm_universal_defaults(explicit);
    assert_eq!(armed.max_orders_per_window, Some(7), "an explicit value must win");
    assert_eq!(armed.window_ms, 500);
    assert_eq!(armed.max_leverage, Some(3.0), "carried through untouched, never clobbered");
}

/// "The field is populated" is not "the check runs": a REAL `RiskGate` built from the armed
/// defaults alone DENIES the order after `ARMED_MAX_ORDERS_PER_WINDOW` in the window.
#[test]
fn armed_defaults_gate_actually_denies_a_rate_violation() {
    let armed = super::arm_universal_defaults(vike_model::RiskLimits::new());
    let mut gate = vike_risk::RiskGate::new(armed);
    let req = market_order("BTCUSDT", 0.001);
    let ctx = vike_risk::RiskContext {
        mark_price: 100.0,
        equity: 1_000_000.0,
        ..vike_risk::RiskContext::default()
    };
    for i in 0..super::ARMED_MAX_ORDERS_PER_WINDOW {
        let v = gate.check(&req, &ctx);
        assert!(v.ok, "order {i} within the armed per-window cap must pass: {v:?}");
    }
    let v = gate.check(&req, &ctx);
    assert!(!v.ok, "the order beyond the armed per-window cap must be DENIED");
    assert_eq!(v.to_string(), "rate-limited");
}

/// `RiskGate::check` never evaluates `RiskLimits::max_leverage` (and nothing calls
/// `clamp_leverage`: `Command::SetMargin` writes `initial_margin_by_symbol` directly), so "no leverage unless
/// asked" is enforced by `initial_margin_requirement`: `make_engine`'s rescue arms it at 1.0, and an
/// operator's `[risk] leverage_max` converts into it (#822). This proves THAT denies an
/// over-leveraged order, as `make_engine` builds it; the inert knob stays `None`.
#[test]
fn armed_leverage_is_enforced_via_initial_margin_requirement_not_max_leverage() {
    let mut limits = super::arm_universal_defaults(vike_model::RiskLimits::new());
    assert_eq!(limits.max_leverage, None, "the inert knob is no longer armed");
    limits.initial_margin_requirement = limits.initial_margin_requirement.or(Some(1.0)); // make_engine's own rescue
    let mut gate = vike_risk::RiskGate::new(limits);
    // 20 units at $100 = $2,000 notional against $1,000 equity at 1x buying power -> denied.
    let req = market_order("BTCUSDT", 20.0);
    let ctx = vike_risk::RiskContext {
        mark_price: 100.0,
        equity: 1_000.0,
        ..vike_risk::RiskContext::default()
    };
    let v = gate.check(&req, &ctx);
    assert!(!v.ok, "an order needing more than 1x buying power must be denied: {v:?}");
    assert_eq!(v.to_string(), "insufficient-margin");
}

/// Over-arming is the real risk: a normal order inside every armed default still passes.
#[test]
fn armed_defaults_gate_still_passes_a_normal_order() {
    let mut limits = super::arm_universal_defaults(vike_model::RiskLimits::new());
    limits.initial_margin_requirement = limits.initial_margin_requirement.or(Some(1.0));
    let mut gate = vike_risk::RiskGate::new(limits);
    let req = market_order("BTCUSDT", 1.0);
    let ctx = vike_risk::RiskContext {
        mark_price: 100.0,
        equity: 1_000_000.0,
        ..vike_risk::RiskContext::default()
    };
    let v = gate.check(&req, &ctx);
    assert!(v.ok, "a normal order well within every armed default must pass: {v:?}");
}

#[test]
fn require_live_risk_budget_ok_when_both_set() {
    let limits = vike_model::RiskLimits {
        max_notional_per_order: Some(1.0),
        max_total_exposure: Some(1.0),
        ..vike_model::RiskLimits::new()
    };
    assert!(super::require_live_risk_budget("binance", &limits, true).is_ok());
}

/// A live start with NEITHER cap set refuses, naming BOTH keys in one message.
#[test]
fn require_live_risk_budget_names_both_missing_keys() {
    let limits = vike_model::RiskLimits::new(); // neither cap set
    // `false` = no profile reached the start (the whole-file diagnostic), the only way BOTH caps
    // go missing in practice.
    let err = super::require_live_risk_budget("okx", &limits, false)
        .expect_err("neither account-dependent cap set -> must refuse to start");
    let msg = format!("{err}");
    assert!(msg.contains("okx"), "error must name the venue: {msg}");
    assert!(msg.contains("order_value_max"), "must name the 1st missing key: {msg}");
    assert!(msg.contains("position_value_max"), "must name the 2nd missing key: {msg}");
}

/// Only the ACTUALLY missing cap is named; a supplied one is not blamed.
#[test]
fn require_live_risk_budget_names_only_the_actually_missing_key() {
    let limits = vike_model::RiskLimits {
        max_notional_per_order: Some(1.0), // supplied
        ..vike_model::RiskLimits::new()    // max_total_exposure (`position_value_max`) still None
    };
    // `true` = a profile reached the start, so the add-these-lines variant lists exactly the
    // missing keys. (Under `false` it prints a COMPLETE minimal profile, both caps included.)
    let err = super::require_live_risk_budget("bybit", &limits, true)
        .expect_err("one missing cap is still a refusal");
    let msg = format!("{err}");
    assert!(!msg.contains("order_value_max"), "must not blame the supplied key: {msg}");
    assert!(msg.contains("position_value_max"), "must name the actually-missing key: {msg}");
}

/// The STARTUP DIAGNOSTIC contract for the no-profile case, the first wall of every new live
/// user: the message must name the problem, where the budget lives, the keys and a runnable fix.
#[test]
fn no_profile_diagnostic_names_the_row_the_keys_and_a_working_command() {
    let err = super::require_live_risk_budget("binance", &vike_model::RiskLimits::new(), false)
        .expect_err("no budget from any source -> refusal");
    let msg = format!("{err}");

    // 1. WHAT is wrong, in words, not a Debug dump.
    assert!(msg.contains("no risk budget"), "states the problem plainly: {msg}");
    assert!(!msg.contains("MissingRiskBudget"), "must not leak the Debug shape: {msg}");
    // 2. WHERE the budget lives: the run part of the ACTIVE daemon row, written by one command
    //    (decision 0111 — no variable and no file names a run profile any more; decision 0297).
    assert!(msg.contains("ACTIVE daemon profile row"), "names the row: {msg}");
    assert!(msg.contains("vike-trader config profile create run"), "names the writer: {msg}");
    assert!(!msg.contains("--profile <"), "no profile FILE is read any more: {msg}");
    // 3. WHICH keys.
    assert!(msg.contains("order_value_max"), "names the 1st key: {msg}");
    assert!(msg.contains("position_value_max"), "names the 2nd key: {msg}");
    // 4. The message IS the fix: every `[risk]` cap, the WHOLE minimal live profile
    //    (`crates/vike-tradehub-core/tests/scripted/risk_budget_diagnostic.rs` parses it). It carries no `--mode`:
    //    a run profile states no tier (decision 0156 item 7), and `profile create run` refuses one.
    assert!(!msg.contains("--mode"), "a run profile has no mode: {msg}");
    assert!(msg.contains("--risk.order_value_max 5000.0"), "a usable value: {msg}");
    assert!(msg.contains("--risk.position_value_max 25000.0"), "a usable value: {msg}");
    // 5. WHERE every key is listed, so the message is not the only copy.
    assert!(msg.contains("profile create run --help"), "names where every key is listed: {msg}");
}

/// The OTHER half: a profile is in force but omits a cap. The fix is the missing keys added to
/// the active row's body, so the message names those keys and says the body is re-written whole.
#[test]
fn supplied_profile_diagnostic_names_only_the_missing_keys() {
    let limits = vike_model::RiskLimits {
        max_notional_per_order: Some(1.0),
        ..vike_model::RiskLimits::new()
    };
    let msg = format!(
        "{}",
        super::require_live_risk_budget("okx", &limits, true).expect_err("still a refusal")
    );
    assert!(msg.contains("--risk.position_value_max 25000.0"), "shows a usable value: {msg}");
    assert!(
        !msg.contains("--risk.order_value_max"),
        "must not ask for a key the profile already carries: {msg}"
    );
    assert!(msg.contains("active run profile"), "says which profile to change: {msg}");
    assert!(msg.contains("config show"), "says where to read what it carries now: {msg}");
}

/// [`super::BUDGET_EXAMPLES`] covers every key [`super::require_live_risk_budget`] can report: a
/// third cap without a row would be named in `missing:` and absent from the `[risk]` example.
#[test]
fn every_missing_key_has_an_example() {
    let err = super::require_live_risk_budget("binance", &vike_model::RiskLimits::new(), false)
        .expect_err("no budget -> refusal naming every reportable key");
    let missing = match err {
        super::EngineError::MissingRiskBudget { missing, .. } => missing,
        other => panic!("require_live_risk_budget raises only MissingRiskBudget: {other:?}"),
    };
    for key in &missing {
        assert!(
            super::BUDGET_EXAMPLES.iter().any(|(k, _, _)| k == key),
            "`{key}` is reportable but has no BUDGET_EXAMPLES row, so the diagnostic cannot \
                 show how to set it"
        );
    }
}

/// The pre-connect PREVIEW (`to_risk_limits`, built at the `make_engine` site) equals the final
/// verdict for the two budget caps, operator-owned on every merge path: both present passes
/// `require_live_risk_budget`; one missing is refused naming it.
#[test]
fn preview_budget_matches_the_gate_verdict() {
    let full = vike_model::ProfileRisk {
        order_value_max: Some(100.0),
        position_value_max: Some(500.0),
        ..Default::default()
    };
    assert!(super::require_live_risk_budget("binance", &full.to_risk_limits(), true).is_ok());
    let half = vike_model::ProfileRisk { order_value_max: Some(100.0), ..Default::default() };
    let err = super::require_live_risk_budget("binance", &half.to_risk_limits(), true)
        .expect_err("one missing cap must refuse");
    assert!(format!("{err}").contains("position_value_max"));
}
