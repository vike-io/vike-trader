//! A live outcome folded into the engine (grid, legs, multiplier, margin mode) and the tier the
//! engine carries — or, for an account that does not arm at its row's tier, no engine at all.
use super::*;

static LIVE_ROW: Planted = Planted::new(
    vike_model::Venue::Bybit,
    ArmingResolution::Armed { tier: AccountTier::Demo, held_below_live: None },
    true,
);
static LIVE_REG: [VenueAdapterRow; 1] = [VenueAdapterRow::Adapter(&LIVE_ROW)];

/// The fold of a live outcome: grid, legs, contract size (multiplier) and margin mode — the last
/// is the start's half of hyperliquid's isolated-only wiring, proved here over a planted venue.
#[test]
fn a_live_outcome_folds_its_grid_legs_multiplier_and_margin_mode_into_the_engine() {
    let (tx, _rx) = vike_execution::event_channel(8);
    let mut live = HashSet::new();
    let legs = vec!["ETHUSDT".to_string()];
    let armed = policy("bybit", AccountTier::Demo);
    // bybit's linear perpetual (decision 0290's user name; the bare `BTCUSDT` is the spot pair, which books `Cash`).
    let (engine, _reconcile) = budgeted_start_with_legs(
        &LIVE_REG,
        "bybit",
        "BTCUSDT.P",
        &legs,
        &tx,
        &mut live,
        Some(&armed),
    )
    .unwrap_or_else(|e| panic!("a budgeted live mount starts: {e}"));
    assert!(
        live.contains(&vike_execution::testing::account_key("bybit")),
        "a live outcome is recorded live"
    );
    assert!(engine.gate.limits.grid_row("ETHUSDT".into()).is_some(), "the leg grid is folded");
    assert_eq!(engine.gate.limits.tick_size, Some(0.5), "the mounted grid is the venue's");
    assert_eq!(
        engine.account.contract_value_of_key("BTCUSDT.P".into()),
        vike_model::ContractValue::linear(2.0)
    );
    assert_eq!(
        engine.account.default_margin_mode_of("BTCUSDT.P"),
        vike_model::MarginMode::Isolated
    );
    assert!(LIVE_ROW.mounts.load(Ordering::SeqCst) >= 1);
}

/// A live outcome on the LIVE (real-money) tier, which the demo-wired `LIVE_ROW` never produces.
static LIVE_TIER_ROW: Planted = Planted::new(
    vike_model::Venue::Bybit,
    ArmingResolution::Armed { tier: AccountTier::Live, held_below_live: None },
    true,
);
static LIVE_TIER_REG: [VenueAdapterRow; 1] = [VenueAdapterRow::Adapter(&LIVE_TIER_ROW)];

/// A bridge whose `resolve` builds no venue client (no credentials): `ArmingResolution::NotRunning`.
static PAPER_OUTCOME_ROW: Planted = Planted::new(
    vike_model::Venue::Bybit,
    ArmingResolution::NotRunning(ArmingNotRunningCause::NoCredentials),
    false,
);
static PAPER_OUTCOME_REG: [VenueAdapterRow; 1] = [VenueAdapterRow::Adapter(&PAPER_OUTCOME_ROW)];

/// A bridge that ARMS at `demo` but whose start then builds no client (a connect that failed, a
/// key the venue declined): `VenueAdapterExecutionOutcome::NotRunning` after an armed resolve.
static DECLINED_ROW: Planted = Planted::new(
    vike_model::Venue::Bybit,
    ArmingResolution::Armed { tier: AccountTier::Demo, held_below_live: None },
    false,
);
static DECLINED_REG: [VenueAdapterRow; 1] = [VenueAdapterRow::Adapter(&DECLINED_ROW)];

/// The tier of the engine `vike_tradehub_core::make_engine_with_legs` builds for `bybit` on `registry`.
fn tier_of_engine(
    registry: &'static [VenueAdapterRow],
    adapter_policy: vike_tradehub_core::AdapterPolicy,
) -> AccountTier {
    let (tx, _rx) = vike_execution::event_channel(8);
    let mut live = HashSet::new();
    let (engine, _reconcile) = budgeted_start_with_legs(
        registry,
        "bybit",
        "BTCUSDT",
        &[],
        &tx,
        &mut live,
        Some(&adapter_policy),
    )
    .unwrap_or_else(|e| panic!("a budgeted mount starts: {e}"));
    engine.tier
}

/// Every engine the start builds carries its account's tier, which by decision 0156 is what its
/// orders go to (the Trade window design, §4.3): a `demo` row armed at demo is `Demo`, a `paper`
/// row runs the simulator and is `Paper`.
#[test]
fn an_engine_carries_its_accounts_tier() {
    assert_eq!(tier_of_engine(&LIVE_REG, policy("bybit", AccountTier::Demo)), AccountTier::Demo);
    assert_eq!(tier_of_engine(&LIVE_REG, policy("bybit", AccountTier::Paper)), AccountTier::Paper);
}

/// A LIVE-tier outcome carries `Live`. Non-vacuous: `LIVE_ROW` only ever sees `Demo`, so a
/// mutation writing `AccountTier::Demo` into `assemble_engine` passed the test above.
#[test]
fn a_live_outcome_on_the_live_tier_says_live() {
    assert_eq!(
        tier_of_engine(&LIVE_TIER_REG, policy("bybit", AccountTier::Live)),
        AccountTier::Live
    );
}

/// **A `demo` account whose bridge builds no client does NOT RUN** (decision 0156 item 1): the
/// bridge's own cause is the reason, the account states its tier, the bridge is never asked to
/// start, and nothing goes live. Before the decision this started a PAPER engine under the demo
/// account's name.
#[test]
fn an_account_whose_bridge_builds_no_client_does_not_run() {
    let (tx, _rx) = vike_execution::event_channel(8);
    let mut live = HashSet::new();
    let demo = policy("bybit", AccountTier::Demo);
    let stopped = not_running(budgeted_start_with_legs(
        &PAPER_OUTCOME_REG,
        "bybit",
        "BTCUSDT",
        &[],
        &tx,
        &mut live,
        Some(&demo),
    ));
    assert_eq!(
        (stopped.venue.as_str(), &stopped.account, stopped.tier, stopped.block),
        ("bybit", &AccountLabel::Default, Some(AccountTier::Demo), ArmingBlock::NoCredentials)
    );
    assert!(live.is_empty(), "nothing goes live");
    assert_eq!(PAPER_OUTCOME_ROW.mounts.load(Ordering::SeqCst), 0, "the mount is never asked");
}

/// **An account that ARMED and whose start then built no client does NOT RUN either**, with
/// `AdapterFailed` — the connect that failed and the key the venue declined (decision 0156 item 1).
/// The bridge WAS asked to start; its paper outcome is not handed an engine.
#[test]
fn an_armed_account_whose_start_builds_no_client_does_not_run() {
    let (tx, _rx) = vike_execution::event_channel(8);
    let mut live = HashSet::new();
    let demo = policy("bybit", AccountTier::Demo);
    let before = DECLINED_ROW.mounts.load(Ordering::SeqCst);
    let stopped = not_running(budgeted_start_with_legs(
        &DECLINED_REG,
        "bybit",
        "BTCUSDT",
        &[],
        &tx,
        &mut live,
        Some(&demo),
    ));
    assert_eq!(
        (stopped.tier, stopped.block),
        (Some(AccountTier::Demo), ArmingBlock::AdapterFailed)
    );
    assert!(DECLINED_ROW.mounts.load(Ordering::SeqCst) > before, "the mount was asked");
    assert!(live.is_empty(), "nothing goes live");
}

/// **A `live` account whose bridge arms only DEMO does NOT RUN** — never demo in its place (the
/// no-downgrade rule) and never paper: `LiveCredentialsAbsent`, and the bridge is never started.
#[test]
fn a_live_account_whose_bridge_arms_only_demo_does_not_run() {
    let (tx, _rx) = vike_execution::event_channel(8);
    let mut live = HashSet::new();
    let live_row = policy("bybit", AccountTier::Live);
    let stopped = not_running(budgeted_start_with_legs(
        &LIVE_REG,
        "bybit",
        "BTCUSDT",
        &[],
        &tx,
        &mut live,
        Some(&live_row),
    ));
    assert_eq!(
        (stopped.tier, stopped.block),
        (Some(AccountTier::Live), ArmingBlock::LiveCredentialsAbsent)
    );
    assert!(live.is_empty(), "nothing goes live");
}

/// **No account row: the account does NOT RUN** — the DEFAULT account of a roster venue included,
/// which used to start a paper engine by itself (decision 0156 item 1). `None` policy is the same
/// answer: widening has to be typed.
#[test]
fn an_account_no_row_names_does_not_run() {
    let (tx, _rx) = vike_execution::event_channel(8);
    let mut live = HashSet::new();
    let empty = vike_tradehub_core::AdapterPolicy::default();
    for policy in [Some(&empty), None] {
        let stopped = not_running(budgeted_start_with_legs(
            &LIVE_REG,
            "bybit",
            "BTCUSDT",
            &[],
            &tx,
            &mut live,
            policy,
        ));
        assert_eq!((stopped.tier, stopped.block), (None, ArmingBlock::NoAccountRow));
    }
    assert!(live.is_empty(), "nothing goes live");
}
