//! `risk_limits_for`: absent `[risk]` maps to `None`, present maps to the profile conversion.

use super::*;

const BASE_TOML: &str = r#"
[data]
venue = "binance"
symbols = ["BTCUSDT"]
kind = "bar"
interval = "1d"
from = "0"
to = "100000"

[account]
initial_capital = 1000.0

[strategy]
file = "trend/buy_hold.rs"
"#;

#[test]
fn none_when_risk_section_absent() {
    let profile = ProfileBacktest::from_toml_str(BASE_TOML)
        .unwrap()
        .with_stand_in(vike_strategy_lab::stand_in);
    assert!(profile.risk.limits().is_none());
    assert!(
        risk_limits_for(&profile).is_none(),
        "absent `[risk]` must map to `None`, not an armed-but-empty gate"
    );
}

#[test]
fn some_matching_to_risk_limits_when_risk_section_present() {
    let toml = format!("{BASE_TOML}\n[risk]\norder_value_max = 5000.0\nleverage_max = 3.0\n");
    let profile =
        ProfileBacktest::from_toml_str(&toml).unwrap().with_stand_in(vike_strategy_lab::stand_in);
    let risk = profile.risk.limits().expect("`[risk]` configured");
    let got = risk_limits_for(&profile).expect("Some when `[risk]` is present");
    assert_eq!(got, risk.to_risk_limits(), "must use the SAME converter, not a re-derived one");
    assert_eq!(got.max_notional_per_order, Some(5000.0));
    assert_eq!(got.max_leverage, Some(3.0));
    assert_eq!(
        got.initial_margin_requirement,
        Some(1.0 / 3.0),
        "3x arms the buying-power check at 1/3"
    );
}

/// Under `run.clamp_to_leverage` the gate takes no limits (the clamp builds no gate) and the clamp's figure is
/// `[risk] leverage_max`, what a clamped run handed the engine when the figure was `engine.leverage`
/// (decision 0325); a `[risk]` stating only a backtest's own keys arms no gate either.
#[test]
fn none_under_the_clamp_and_for_the_backtests_own_risk_keys() {
    let clamped =
        format!("{BASE_TOML}\n[run]\nclamp_to_leverage = true\n\n[risk]\nleverage_max = 3.0\n");
    let profile = ProfileBacktest::from_toml_str(&clamped).unwrap();
    assert!(risk_limits_for(&profile).is_none());
    assert_eq!(profile.risk.leverage_max.filter(|_| profile.run.clamp_to_leverage), Some(3.0));
    let own = format!("{BASE_TOML}\n[risk]\nmaint_margin = 0.05\nopen_positions_max = 2\n");
    assert!(risk_limits_for(&ProfileBacktest::from_toml_str(&own).unwrap()).is_none());
}

/// **RISK-10's pin on the simulator's gate** (the owner's answer 2 of 2026-12-28): a `[risk]` stating a gate key
/// beside the three open-position limits arms the gate WITHOUT them. On the simulator the limits are its fill lane's
/// (`StrategyEngineConfig::max_open_positions` and its twins), never the gate's, so they are not judged twice.
#[test]
fn the_open_position_limits_never_reach_the_simulators_gate() {
    let toml = format!(
        "{BASE_TOML}\n[risk]\norder_value_max = 5000.0\nopen_positions_max = 2\nopen_long_max = 1\n\
         open_short_max = 1\n"
    );
    let profile = ProfileBacktest::from_toml_str(&toml).unwrap();
    let got = risk_limits_for(&profile).expect("a gate key arms the gate");
    assert_eq!(got.max_notional_per_order, Some(5000.0));
    assert_eq!((got.open_positions_max, got.open_long_max, got.open_short_max), (None, None, None));
    assert_eq!(profile.risk.open_positions_max, 2, "the simulator's own limit is read");
}
