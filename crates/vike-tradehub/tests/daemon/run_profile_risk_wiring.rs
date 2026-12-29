//! ProfileRun operator-risk-budget wiring over the PAPER mount (Settings STEP 2 PR 1, Task 2).
//!
//! Proves the two properties the plan's merge-safety rule demands, over the REAL mounted core
//! `main.rs` builds (not just the pure resolver — see `config.rs`'s `resolve_paper_risk_limits`
//! unit tests for that half):
//!
//! 1. **No profile ⇒ byte-identical.** `resolve_paper_risk_limits(None)` is `RiskLimits::new()`
//!    verbatim, and a mount built from it admits an order that would be denied under ANY notional
//!    cap — proving nothing is silently enforced today.
//! 2. **A profile's `[risk]` budget ARMS the gate.** An order that violates
//!    `order_value_max` is DENIED (`Event::OrderDenied`, surfaced in `recent_events`) and
//!    never enters the order registry — over `vike_tradehub_core::build_paper_strategy_core_with` with
//!    `StrategyCorePaperConfig::risk_limits` (audit F12 collapsed the former `_with_risk_limits` twin into
//!    the one options variant), the exact entry point `main.rs` now calls.
//!
//! No network, no creds — same shape as `tests/headless_lifecycle.rs`.

use std::time::Duration;
use vike_config::ProfileRun;
use vike_execution::Command;
use vike_log::poll::wait_until;
use vike_model::OrderIntent;
use vike_model::OrderRequest;
use vike_model::Venue;
use vike_strategy_lab::makers::spread_maker::SpreadMaker;
use vike_tradehub::config::resolve_paper_risk_limits;
use vike_tradehub_core::test_support::paper_maker::{paper_maker_core, paper_maker_core_with};
use vike_tradehub_core::{MountPlacement, StrategyCorePaperConfig};

/// The exact shape `main.rs` mounts with: only the operator risk budget armed, every other opt-in
/// knob at its byte-identical default.
fn paper_core_with_risk(
    config: &MountPlacement,
    limits: vike_model::RiskLimits,
) -> vike_tradehub_core::StrategyCorePaper {
    let opts = StrategyCorePaperConfig { risk_limits: limits, ..Default::default() };
    paper_maker_core_with(
        SpreadMaker::from_params,
        config.venue,
        &config.symbol,
        Some(RESOLUTION_TIMESTAMP),
        opts,
    )
}

const TOKEN: &str = "RUN_PROFILE_RISK_WIRING_TOKEN";
/// Far-future resolution so the A-S horizon is positive (mirrors the other mount tests).
const RESOLUTION_TIMESTAMP: i64 = 3_000_000_000;

fn submit(
    handle: &vike_core::CoreHandle,
    config: &MountPlacement,
    order_client_id: &str,
    qty: f64,
    price: f64,
) {
    let req = OrderRequest {
        order_client_id: vike_order_sessions::OrderSessions::of_face(handle.order_sessions())
            .parse(order_client_id),
        venue: config.venue,
        symbol: config.symbol.as_str().into(),
        side: 1,
        qty,
        order_type: vike_model::OrderType::Limit,
        price: Some(price),
        ..Default::default()
    };
    handle.send_command(Command::Order(OrderIntent::Submit(Box::new(req))));
}

#[test]
fn no_profile_admits_a_large_order_exactly_like_the_plain_paper_builder() {
    vike_log::test_init();
    let config = MountPlacement::new(Venue::Polymarket, TOKEN, 1_000.0, 0.01);

    // The exact value the daemon computes with no active `run` row.
    let limits = resolve_paper_risk_limits(None).expect("no profile is never an error");
    assert_eq!(limits, vike_model::RiskLimits::new(), "no profile must be byte-identical to today");

    let mount = paper_core_with_risk(&config, limits);
    let order_client_id = "big-order";
    // qty(10_000) * price(0.99) is a huge notional that WOULD be denied under any sane cap — proves
    // the absent-profile path truly enforces nothing beyond the venue lot grid.
    submit(&mount.handle, &config, order_client_id, 10_000.0, 0.99);

    assert!(
        wait_until(Duration::from_secs(5), || mount
            .handle
            .snapshot()
            .order(order_client_id)
            .is_some()),
        "an order must be ADMITTED with no profile configured (no notional cap armed)"
    );
    let snap = mount.handle.snapshot();
    assert!(
        !snap.recent_events.iter().any(|e| e.contains("OrderDenied")),
        "no profile ⇒ no denial: {:?}",
        snap.recent_events
    );
    assert!(snap.fault.is_none());

    mount.handle.shutdown_and_join();
}

#[test]
fn risk_limits_new_via_opts_equals_the_plain_paper_builder() {
    // Extra belt-and-suspenders on the merge-safety property at the vike-tradehub-core seam itself: feeding
    // the paper mount the SAME `RiskLimits::new()` that `StrategyCorePaperConfig::default()`
    // (hence the plain `paper_maker_core`) carries must behave identically — both must build
    // and tear down cleanly with no fault.
    vike_log::test_init();
    let config = MountPlacement::new(Venue::Polymarket, TOKEN, 1_000.0, 0.01);

    let plain = paper_maker_core(
        SpreadMaker::from_params,
        config.venue,
        &config.symbol,
        Some(RESOLUTION_TIMESTAMP),
    );
    assert!(plain.handle.snapshot().fault.is_none());
    plain.handle.shutdown_and_join();

    let via_risk_seam = paper_core_with_risk(&config, vike_model::RiskLimits::new());
    assert!(via_risk_seam.handle.snapshot().fault.is_none());
    via_risk_seam.handle.shutdown_and_join();
}

#[test]
fn profile_risk_budget_denies_an_order_that_violates_order_value_max() {
    vike_log::test_init();
    let toml = r#"
[risk]
order_value_max = 5.0
"#;
    let profile = ProfileRun::from_toml_str(toml).expect("profile parses and validates");
    let limits =
        resolve_paper_risk_limits(Some(&profile)).expect("NoGridFetched apply_to never errors");
    assert_eq!(limits.max_notional_per_order, Some(5.0), "the operator budget field is armed");

    let config = MountPlacement::new(Venue::Polymarket, TOKEN, 1_000.0, 0.01);
    let mount = paper_core_with_risk(&config, limits);

    let order_client_id = "over-cap";
    // qty(20) * price(0.99) = 19.8 notional, far over the 5.0 cap.
    submit(&mount.handle, &config, order_client_id, 20.0, 0.99);

    assert!(
        wait_until(Duration::from_secs(5), || {
            let snap = mount.handle.snapshot();
            snap.recent_events
                .iter()
                .any(|e| e.contains("OrderDenied") && e.contains(order_client_id))
        }),
        "the order must be DENIED by the armed order_value_max budget"
    );
    let snap = mount.handle.snapshot();
    assert!(snap.order(order_client_id).is_none(), "a denied order must never enter the registry");
    assert!(snap.fault.is_none(), "a RiskGate veto must not fault the core: {:?}", snap.fault);

    mount.handle.shutdown_and_join();
}

#[test]
fn profile_risk_budget_still_admits_an_order_that_respects_the_cap() {
    // The mirror of the denial test: the SAME budget does not block a compliant order — proves the
    // gate is discriminating, not just universally rejecting once a profile is present.
    vike_log::test_init();
    let toml = r#"
[risk]
order_value_max = 5.0
"#;
    let profile = ProfileRun::from_toml_str(toml).unwrap();
    let limits = resolve_paper_risk_limits(Some(&profile)).unwrap();

    let config = MountPlacement::new(Venue::Polymarket, TOKEN, 1_000.0, 0.01);
    let mount = paper_core_with_risk(&config, limits);

    let order_client_id = "under-cap";
    // qty(2) * price(0.40) = 0.80 notional, comfortably under the 5.0 cap.
    submit(&mount.handle, &config, order_client_id, 2.0, 0.40);

    assert!(
        wait_until(Duration::from_secs(5), || mount
            .handle
            .snapshot()
            .order(order_client_id)
            .is_some()),
        "a compliant order must still be admitted under an armed (but unviolated) cap"
    );

    mount.handle.shutdown_and_join();
}
