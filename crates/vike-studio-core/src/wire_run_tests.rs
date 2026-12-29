use super::*;
// One PRODUCTION source of `chosen_params` values: a `[sweep]` grid expanded into points, which
// is where the PROFILE door gets its own. The harness path is kept here because these four axes
// carry four scalar KINDS a hand-built `Float` could not exercise — a DEV edge onto the harness,
// which this crate no longer links normally (2026-11-10).
use vike_analytics::results::TradingResults;
use vike_analytics::walkforward::{WalkforwardResultsStep, WalkforwardWindowTimes};
use vike_backtest::run::profile::ProfileBacktest;
use vike_backtest::search::paramscan::expand_paramscan;
use vike_model::params::ParamValue;

/// The fixture the `chosen_params` window test expands: a ONE-point `[sweep]` grid whose four axes
/// carry the four TOML scalar kinds a real grid produces. Built through the PRODUCTION path
/// (`search::paramscan::expand_paramscan`, the PROFILE door's source of `chosen_params`) rather than
/// by hand, because a hand-built `Float` would exercise ONE of the four kinds the wire has to keep.
const CHOSEN_PARAMS_PROFILE: &str = r#"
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
[strategy.params]
size = { order_units = 1.0 }

[paramscan]
flag = [true]
label = ["fast-lane"]
size.order_units = [1.5]
slow = [30]
"#;

/// The results of a two-sample curve from 1,000 to `final_equity`, as a step or a walk reports them.
fn results_ending_at(final_equity: f64) -> TradingResults {
    let record = vike_analytics::TradingRecord {
        equity_curve: vec![1000.0, final_equity],
        final_equity,
        ..Default::default()
    };
    TradingResults::from_record(None, &record, 252.0)
}

/// A walk's steps cross AS THEMSELVES: a FIXED step with no choice recorded and its results
/// bit-for-bit, and an OPTIMIZED step's choice as the `ParamValue`s it chose, one pair per swept
/// axis, in `expand_paramscan`'s key-sorted order, each keeping its kind: `Bool`, `Str`, `Float`, `Int`.
#[test]
fn a_walks_steps_cross_whole_each_chosen_value_as_its_kind() {
    let profile =
        ProfileBacktest::from_toml_str(CHOSEN_PARAMS_PROFILE).expect("fixture profile parses");
    let points = expand_paramscan(&profile).expect("the one-point grid expands");
    assert_eq!(points.len(), 1, "every axis holds one value, so the grid is one point");

    let report = WalkforwardResults {
        steps: vec![
            WalkforwardResultsStep {
                test_range: (10, 20),
                window_times: None,
                chosen_params: None,
                results: results_ending_at(1250.0),
            },
            WalkforwardResultsStep {
                test_range: (0, 50),
                window_times: None,
                chosen_params: Some(points[0].overrides.clone()),
                results: results_ending_at(990.0),
            },
        ],
        overall: results_ending_at(1237.5),
        equity_curve: Vec::new(),
        equity_timestamp: Vec::new(),
        profitable_step_share: 0.5,
        account_currency: None,
        engine: Default::default(),
    };
    let wire = to_wire_walkforward_result(&report);
    assert_eq!(wire.steps, report.steps, "the steps cross unchanged");
    assert_eq!(wire.steps[0].results.total_return.to_bits(), 0.25f64.to_bits());
    assert_eq!(wire.steps[0].chosen_params, None, "a fixed-parameter walk records no choice");
    assert_eq!(
        wire.steps[1].chosen_params,
        Some(vec![
            ("flag".to_string(), ParamValue::Bool(true)),
            ("label".to_string(), ParamValue::Str("fast-lane".to_string())),
            ("size.order_units".to_string(), ParamValue::Float(1.5)),
            ("slow".to_string(), ParamValue::Int(30)),
        ])
    );
}

// --- the CLIENT halves, each proved against the server half beside it ---------------------------

/// A walk-forward crosses whole — through the JSON frame, so every kind a chosen value can be keeps
/// its kind (`2.0` stays a `Float`, `30` an `Int`).
#[test]
fn a_walk_forward_round_trips_through_the_wire() {
    let chosen: Vec<(String, ParamValue)> = vec![
        ("slow".to_string(), ParamValue::Int(30)),
        ("whole".to_string(), ParamValue::Float(2.0)),
        ("symbol".to_string(), ParamValue::Str("BTCUSDT".to_string())),
        ("flag".to_string(), ParamValue::Bool(true)),
        ("levels".to_string(), ParamValue::List(vec![ParamValue::Int(1), ParamValue::Int(2)])),
    ];
    let mut overall = results_ending_at(1029.0);
    overall.funding_paid = -0.25;
    overall.data_warnings = vec![vike_analytics::record::DataWarning::words_only(
        "BTCUSDT.P: no funding history".to_string(),
    )];
    let report = WalkforwardResults {
        steps: vec![
            WalkforwardResultsStep {
                test_range: (0, 100),
                window_times: None,
                chosen_params: None,
                results: results_ending_at(1050.0),
            },
            WalkforwardResultsStep {
                test_range: (100, 200),
                window_times: Some(WalkforwardWindowTimes {
                    train_start: Some(0),
                    train_end: Some(99 * 60_000),
                    test_start: 100 * 60_000,
                    test_end: 199 * 60_000,
                }),
                chosen_params: Some(chosen),
                results: results_ending_at(980.0),
            },
        ],
        overall,
        equity_curve: vec![10_000.0, 10_500.0],
        equity_timestamp: vec![100 * 60_000, 199 * 60_000],
        profitable_step_share: 0.5,
        account_currency: Some("JPY".to_string()),
        engine: vike_model::run_request::engine::RunEngine::Vector,
    };
    let frame = serde_json::to_string(&to_wire_walkforward_result(&report)).expect("serialize");
    let back = from_wire_walkforward_result(serde_json::from_str(&frame).expect("deserialize"));
    assert_eq!(back.steps.len(), 2);
    for (b, r) in back.steps.iter().zip(&report.steps) {
        assert_eq!(b.test_range, r.test_range);
        assert_eq!(b.results.total_return.to_bits(), r.results.total_return.to_bits());
        assert_eq!(b.chosen_params, r.chosen_params, "every kind survives the wire: {frame}");
        assert_eq!(b.window_times, r.window_times, "a window's times survive the wire: {frame}");
    }
    assert_eq!(back.equity_curve, report.equity_curve);
    // The stitched times convert in memory and never cross: the whole answer is one frame.
    assert_eq!(to_wire_walkforward_result(&report).equity_timestamp, report.equity_timestamp);
    assert!(back.equity_timestamp.is_empty() && !frame.contains("equity_timestamp"), "{frame}");
    assert_eq!(back.profitable_step_share, 0.5);
    assert_eq!(back.overall.funding_paid, -0.25);
    assert_eq!(back.overall.sharpe.to_bits(), report.overall.sharpe.to_bits());
    assert_eq!(back.overall.data_warnings, report.overall.data_warnings);
    assert_eq!(back.account_currency.as_deref(), Some("JPY"), "a yen walk is not read as dollars");
    assert_eq!(back.engine, report.engine, "a vector walk is not read as an event walk: {frame}");
    assert!(frame.contains(r#""engine":"vector""#), "its word in the readable frame: {frame}");
}
