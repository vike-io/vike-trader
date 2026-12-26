use super::*;

/// Every field the wire renders comes back as it went out.
#[test]
fn a_result_round_trips_through_the_wire() {
    let r = TradingRecord {
        equity_curve: vec![100.0, 101.5, 99.0],
        equity_timestamp: vec![1, 2, 3],
        final_equity: 99.0,
        n_trades: 1,
        per_symbol_pnl: vec![("BTCUSDT".to_string(), -1.0)],
        trades: vec![vike_model::Trade {
            entry_price: 100.0,
            exit_price: 99.0,
            size: 1.0,
            pnl: -1.0,
            commissions: 0.1,
            entry_timestamp: 1,
            exit_timestamp: 3,
            symbol: "BTCUSDT".to_string(),
            mae: 0.01,
            mfe: 0.015,
            is_long: true,
        }],
        source: vike_analytics::TradingRecordSource::Backtest(
            vike_analytics::TradingRecordSimulator {
                stale_deferrals: 2,
                session_deferrals: 3,
                ..Default::default()
            },
        ),
        data_warnings: vec![vike_analytics::record::DataWarning::words_only("a hole".to_string())],
        funding_paid: -0.25,
        settle_price: Some(66_000.0),
        ..Default::default()
    };
    let back = from_wire_record(to_wire_record(r.clone()));
    assert_eq!(back.equity_curve, r.equity_curve);
    assert_eq!(back.equity_timestamp, r.equity_timestamp);
    assert_eq!(back.final_equity, r.final_equity);
    assert_eq!(back.n_trades, r.n_trades);
    assert_eq!(back.per_symbol_pnl, r.per_symbol_pnl);
    assert_eq!(back.trades, r.trades);
    assert_eq!(back.simulator().unwrap().stale_deferrals, r.simulator().unwrap().stale_deferrals);
    assert_eq!(
        back.simulator().unwrap().session_deferrals,
        r.simulator().unwrap().session_deferrals
    );
    assert_eq!(back.data_warnings, r.data_warnings);
    assert_eq!(back.funding_paid, r.funding_paid);
    assert_eq!(back.settle_price, r.settle_price, "a coin ledger keeps the price that values it");
}

fn drop_of(reason: KeptError, size: f64) -> vike_model::OrderDrop {
    vike_model::OrderDrop { symbol: "BTCUSDT".to_string(), reason, size, weight: 1.0 }
}

/// `denial`'s refusal, as a drop carries it.
fn denied(denial: vike_model::RefusalOrderDenial) -> KeptError {
    KeptError::from(denial.error_code())
}

/// The spot sell rule's refusal (`execution.risk.cash_oversell`) with 1 held and 2 sold, as a drop carries it.
fn spot() -> KeptError {
    let id = vike_errors::ErrorId(vike_utility::fnv::fnv1a64(b"execution.risk.cash_oversell"));
    let figures = [vike_errors::ParamValue::Float(1.0), vike_errors::ParamValue::Float(2.0)];
    KeptError::from(vike_errors::ErrorCode::of(id, figures))
}

/// A refused order reaches the Studio: the wire groups the drops (one row per distinct drop, its
/// count beside it, first-seen order) and the decode gives back the same drops, so every reader of
/// `dropped` (the report's denials, the Studio's line) counts what the run refused.
#[test]
fn the_refused_orders_cross_grouped_and_come_back_whole() {
    let margin = || denied(vike_model::RefusalOrderDenial::InsufficientMargin);
    let dropped = vec![
        drop_of(spot(), 2.0),
        drop_of(margin(), 1.0),
        drop_of(spot(), 2.0),
        drop_of(spot(), 3.0),
    ];
    let r = TradingRecord {
        source: vike_analytics::TradingRecordSource::Backtest(
            vike_analytics::TradingRecordSimulator {
                dropped: dropped.clone(),
                ..Default::default()
            },
        ),
        ..Default::default()
    };

    let wire = to_wire_record(r);
    assert_eq!(
        wire.refused_orders,
        vec![(drop_of(spot(), 2.0), 2), (drop_of(margin(), 1.0), 1), (drop_of(spot(), 3.0), 1)],
        "one row per distinct drop, in first-seen order"
    );

    let back = from_wire_record(wire);
    assert_eq!(
        back.simulator().unwrap().dropped.len(),
        dropped.len(),
        "every refused order comes back"
    );
    assert_eq!(
        vike_analytics::zero_trade::aggregate_denials(&back.simulator().unwrap().dropped),
        vike_analytics::zero_trade::aggregate_denials(&dropped),
        "the reasons and their counts are the run's"
    );
    assert!(to_wire_record(TradingRecord::default()).refused_orders.is_empty());
}

/// **A whole answer with a refused order of a non-finite size still decodes** (the `--whole` answer and an older
/// desktop's): JSON writes the NaN and the infinity as `null`, `vike_model::OrderDrop` reads them back as NaN, and the
/// finite row crosses in its exact bytes.
#[test]
fn a_non_finite_refused_size_crosses_the_whole_answer_as_json() {
    let wire = TradingRecordWire {
        refused_orders: vec![
            (drop_of(spot(), f64::NAN), 1),
            (drop_of(spot(), f64::INFINITY), 1),
            (drop_of(spot(), 2.5), 2),
        ],
        ..Default::default()
    };
    let text = serde_json::to_string(&wire).expect("a whole answer encodes");
    let back: TradingRecordWire = serde_json::from_str(&text).expect("and decodes");
    let sizes: Vec<(bool, u64)> =
        back.refused_orders.iter().map(|(d, n)| (d.size.is_nan(), *n)).collect();
    assert_eq!(sizes, vec![(true, 1), (true, 1), (false, 2)]);
    assert_eq!(back.refused_orders[2], (drop_of(spot(), 2.5), 2));
}

/// The decode allocates no more drops than [`MAX_EXPANDED_REFUSALS`]: a count summed past it (a faulty
/// or hostile server's word) leaves each row once, its reason still shown, while a total at the cap is
/// expanded whole.
#[test]
fn a_refusal_count_past_the_cap_is_not_expanded() {
    let wire = |rows| TradingRecordWire { refused_orders: rows, ..Default::default() };
    let (a, b) = (
        || denied(vike_model::RefusalOrderDenial::Halted),
        || denied(vike_model::RefusalOrderDenial::ReduceOnly),
    );
    let at_cap = from_wire_record(wire(vec![
        (drop_of(a(), 1.0), MAX_EXPANDED_REFUSALS as u64 - 1),
        (drop_of(b(), 1.0), 1),
    ]));
    assert_eq!(
        at_cap.simulator().unwrap().dropped.len(),
        MAX_EXPANDED_REFUSALS,
        "a total at the cap comes back whole"
    );

    let huge = from_wire_record(wire(vec![(drop_of(a(), 1.0), u64::MAX), (drop_of(b(), 1.0), 2)]));
    assert_eq!(
        huge.simulator().unwrap().dropped,
        vec![drop_of(a(), 1.0), drop_of(b(), 1.0)],
        "past the cap: each row once"
    );
}
