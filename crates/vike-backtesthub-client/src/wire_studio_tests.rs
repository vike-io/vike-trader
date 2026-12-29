use super::*;
use serde::de::DeserializeOwned;
use std::fmt::Debug;
use vike_analytics::walkforward::WalkforwardWindowTimes;
use vike_model::params::ParamValue;

/// Serialize `v` to JSON and back, asserting the value survives unchanged — the wire contract
/// every DTO must hold (the fast-lane counterpart of the datahub `frame_round_trips_*` tests).
fn round_trip<T: Serialize + DeserializeOwned + PartialEq + Debug>(v: &T) {
    let json = serde_json::to_string(v).expect("serialize");
    let back: T = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(*v, back, "value must survive a serde round-trip");
}

#[test]
fn wire_run_result_round_trips() {
    round_trip(&TradingRecordWire {
        strategy_file: String::new(),
        strategy_sha256: String::new(),
        trade_size: None,
        equity_curve: vec![1000.0, 1010.5, 995.25],
        equity_timestamp: vec![1, 2, 3],
        final_equity: 995.25,
        n_trades: 1,
        per_symbol_pnl: vec![("BTCUSDT".to_string(), -4.75)],
        trades: vec![sample_trade()],
        stale_deferrals: 2,
        session_deferrals: 0,
        cost_model: None,
        data_warnings: vec!["ETHUSDT: did not run".to_string()],
        funding_paid: -0.5,
        settle_price: Some(66_000.0),
        refused_orders: vec![(
            OrderDrop {
                symbol: "BTCUSDT".into(),
                reason: vike_errors::KeptError::from(
                    vike_model::RefusalOrderDenial::InsufficientMargin.error_code(),
                ),
                size: 2.0,
                weight: 1.0,
            },
            3,
        )],
    });
}

/// The four fields are additive both ways: a clean run's frame is the frame an older peer already
/// reads, and an older server's frame decodes to no warnings, no funding, no settle price and no
/// refused order.
#[test]
fn data_warnings_are_absent_from_a_clean_frame_and_an_old_frame_decodes() {
    let clean = serde_json::to_string(&TradingRecordWire::default()).expect("serialize");
    assert!(!clean.contains("data_warnings") && !clean.contains("funding_paid"), "{clean}");
    assert!(!clean.contains("settle_price") && !clean.contains("refused_orders"), "{clean}");

    let decoded: TradingRecordWire = serde_json::from_str(&clean).expect("an old frame decodes");
    assert!(decoded.data_warnings.is_empty());
    assert_eq!(decoded.funding_paid, 0.0);
    assert_eq!(decoded.settle_price, None);
    assert!(decoded.refused_orders.is_empty(), "an old frame refused nothing");
}

fn sample_trade() -> Trade {
    Trade {
        entry_price: 100.0,
        exit_price: 95.25,
        size: 1.0,
        pnl: -4.75,
        commissions: 0.2,
        entry_timestamp: 60_000,
        exit_timestamp: 120_000,
        symbol: "BTCUSDT".to_string(),
        mae: 0.05,
        mfe: 0.02,
        is_long: true,
    }
}

/// GOLDEN: a closed trade crosses as the model's own `Trade`, and its serde writes the eleven keys the
/// wire mirror it replaced wrote, in that mirror's order, every one present.
#[test]
fn a_trade_crosses_as_the_eleven_keys_the_mirror_wrote() {
    let json = serde_json::to_string(&sample_trade()).expect("serialize");
    assert_eq!(
        json,
        r#"{"entry_price":100.0,"exit_price":95.25,"size":1.0,"pnl":-4.75,"commissions":0.2,"entry_timestamp":60000,"exit_timestamp":120000,"symbol":"BTCUSDT","mae":0.05,"mfe":0.02,"is_long":true}"#
    );
    round_trip(&sample_trade());
}

/// The STAMP round-trips, including the two shapes a reader must be able to tell apart: a
/// derived schedule naming its lane, and an overridden flat rate naming none.
#[test]
fn wire_cost_model_round_trips_both_sources() {
    round_trip(&CostModelStampWire {
        source: "derived".to_string(),
        lane: Some("binance-perp".to_string()),
        variant: "PercentMakerTaker".to_string(),
        maker_rate: 0.0002,
        taker_rate: 0.0005,
        reason: None,
        maker_fills: 0,
        taker_fills: 42,
        commissions_paid: 12.5,
        rank_metric: Some("sharpe".to_string()),
        not_modelled: vec![crate::refusals::RefusalBacktesthubLegacy::carry("impact — …")],
    });
    round_trip(&CostModelStampWire {
        source: "override".to_string(),
        variant: "none".to_string(),
        maker_rate: 0.001,
        taker_rate: 0.001,
        ..CostModelStampWire::default()
    });
}

/// One step's results as a walk reports them: a two-sample curve from 10,000 to `final_equity`,
/// with no source or period (neither crosses the wire, so a decoded value carries none).
fn step_results(final_equity: f64) -> TradingResults {
    let record = vike_analytics::TradingRecord {
        equity_curve: vec![10_000.0, final_equity],
        final_equity,
        ..Default::default()
    };
    TradingResults {
        source: None,
        period: None,
        ..TradingResults::from_record(None, &record, 252.0)
    }
}

/// The stamp is ADDITIVE (decision 0112, verdict 3): an answer without one does not carry the
/// key, and a frame that omits it still decodes.
#[test]
fn an_absent_stamp_is_omitted_from_the_frame_and_an_unstamped_frame_decodes() {
    let unstamped = WalkforwardResultsWire {
        steps: vec![],
        overall: step_results(10_000.0),
        equity_curve: vec![],
        equity_timestamp: vec![],
        profitable_step_share: 0.0,
        account_currency: None,
        engine: Default::default(),
        cost_model: None,
    };
    let json = serde_json::to_string(&unstamped).expect("serialize");
    assert!(!json.contains("cost_model"), "an absent stamp must not reach the frame: {json}");
    assert!(!json.contains("account_currency"), "a dollar walk's frame keeps its bytes: {json}");
    let decoded: WalkforwardResultsWire =
        serde_json::from_str(&json).expect("an unstamped frame decodes");
    assert_eq!(decoded, unstamped);
    // The stitched curve's times are IN MEMORY ONLY: a timed walk's frame is the untimed one's, byte for byte.
    let timed = WalkforwardResultsWire { equity_timestamp: vec![1, 2], ..unstamped };
    assert_eq!(serde_json::to_string(&timed).unwrap(), json);
}

/// A frame of protocol 8's shape does NOT decode as this one: it is the change an old peer cannot
/// decode, which is why the two refuse each other at the handshake (`PROTO_VERSION` 9).
#[test]
fn a_protocol_eight_walkforward_frame_does_not_decode() {
    let old_frame = r#"{"windows":[],"out_of_sample_equity_curve":[],"out_of_sample_return":0.0,"out_of_sample_sharpe":0.0,"walkforward_consistency":0.0}"#;
    assert!(serde_json::from_str::<WalkforwardResultsWire>(old_frame).is_err());
}

#[test]
fn wire_walkforward_step_round_trips() {
    // the fixed-parameter walk's shape — every step a walk that did NOT search serves
    let fixed = WalkforwardResultsStep {
        test_range: (100, 200),
        window_times: None,
        chosen_params: None,
        results: step_results(10_500.0),
    };
    round_trip(&fixed);
    // ...with its window's times (2026-11-20), and with no train half.
    let times = WalkforwardWindowTimes {
        train_start: Some(1_000),
        train_end: Some(99_000),
        test_start: 100_000,
        test_end: 199_000,
    };
    round_trip(&WalkforwardResultsStep { window_times: Some(times), ..fixed.clone() });
    let untrained = WalkforwardWindowTimes { train_start: None, train_end: None, ..times };
    round_trip(&WalkforwardResultsStep { window_times: Some(untrained), ..fixed.clone() });
    assert_eq!(
        serde_json::to_string(&untrained).unwrap(),
        r#"{"test_start":100000,"test_end":199000}"#,
        "no train half, no train keys"
    );
    // ...and the optimizing walk's: each chosen value as the `ParamValue` the step chose, one
    // pair per swept axis, every kind keeping its kind.
    let chosen = vec![
        ("fast".to_string(), ParamValue::Int(5)),
        ("rate".to_string(), ParamValue::Float(5.0)),
        ("symbol".to_string(), ParamValue::Str("BTCUSDT".to_string())),
    ];
    round_trip(&WalkforwardResultsStep { chosen_params: Some(chosen), ..fixed });
}

/// GOLDEN: a step's chosen values are written as the JSON of their kind — `5` for an `Int`, `5.0`
/// for a `Float`, a quoted string for a `Str` — and read back as that kind.
#[test]
fn a_chosen_value_crosses_as_its_kind() {
    let w = WalkforwardResultsStep {
        test_range: (0, 10),
        window_times: None,
        chosen_params: Some(vec![
            ("fast".to_string(), ParamValue::Int(5)),
            ("rate".to_string(), ParamValue::Float(5.0)),
            ("symbol".to_string(), ParamValue::Str("BTCUSDT".to_string())),
        ]),
        results: step_results(15_000.0),
    };
    let json = serde_json::to_string(&w).expect("serialize");
    assert!(
        json.starts_with(
            r#"{"test_range":[0,10],"chosen_params":[["fast",5],["rate",5.0],["symbol","BTCUSDT"]],"results":{"#
        ),
        "{json}"
    );
    let back: WalkforwardResultsStep = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(back, w);
}

/// choice does not appear in the frame AT ALL (a fixed walk's frame is byte-identical to the
/// pre-field one), and a frame that omits the key — an OLD server answering a NEW client — still
/// decodes, as `None`.
#[test]
fn a_none_choice_is_omitted_from_the_frame_and_an_absent_key_decodes_as_none() {
    let w = WalkforwardResultsStep {
        test_range: (0, 10),
        window_times: None,
        chosen_params: None,
        results: step_results(10_100.0),
    };
    let json = serde_json::to_string(&w).expect("serialize");
    assert!(!json.contains("window_times"), "an older step's bytes: {json}");
    assert!(
        !json.contains("chosen_params"),
        "a None choice must not reach the frame — a fixed walk's step carries no key: {json}"
    );
    let decoded: WalkforwardResultsStep = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(decoded, w, "an absent key must default to None, not fail the frame");
}

#[test]
fn wire_walkforward_result_round_trips() {
    let mut overall = step_results(10_290.0);
    overall.data_warnings = vec![vike_analytics::record::DataWarning::words_only(
        "BTCUSDT.P: no funding history".to_string(),
    )];
    overall.funding_paid = -0.25;
    round_trip(&WalkforwardResultsWire {
        steps: vec![
            WalkforwardResultsStep {
                test_range: (0, 100),
                window_times: None,
                chosen_params: None,
                results: step_results(10_500.0),
            },
            WalkforwardResultsStep {
                test_range: (100, 200),
                window_times: Some(WalkforwardWindowTimes {
                    train_start: Some(0),
                    train_end: Some(99_000),
                    test_start: 100_000,
                    test_end: 199_000,
                }),
                chosen_params: Some(vec![("fast".to_string(), ParamValue::Int(8))]),
                results: step_results(9_800.0),
            },
        ],
        overall,
        equity_curve: vec![10_000.0, 10_500.0, 10_290.0],
        equity_timestamp: Vec::new(),
        profitable_step_share: 0.5,
        account_currency: Some("JPY".to_string()),
        engine: vike_model::run_request::engine::RunEngine::Vector,
        cost_model: None,
    });
}
