//! The open-trades parse and the planner: which trades a close takes, oldest first, never more than they hold.

use super::*;

// ---- the open-trades parse -------------------------------------------------------------------------------------------

const ROWS: &str = r#"[
  {"trade_id":"101","instrument":"EUR/USD","buysell":"B","amount":2000,"open_time":46321.500000000},
  {"trade_id":"102","instrument":"EUR/USD","buysell":"S","amount":1000,"open_time":46321.600000000}
]"#;

#[test]
fn the_shims_rows_parse_into_trades() {
    let trades = parse_open_trades(ROWS).expect("the shim's own shape");
    assert_eq!(
        trades,
        vec![trade("101", EURUSD, true, 2000, 46321.5), trade("102", EURUSD, false, 1000, 46321.6)]
    );
    assert_eq!(parse_open_trades("[]"), Ok(vec![]), "an empty table is the venue saying so");
}

#[test]
fn a_row_the_planner_cannot_read_refuses_the_whole_read() {
    // Every key is read: dropping any one of the five fails the parse, and so does a wrong type or side.
    let row: Value = serde_json::from_str(ROWS).map(|v: Vec<Value>| v[0].clone()).unwrap();
    for key in ["trade_id", "instrument", "buysell", "amount", "open_time"] {
        let mut ablated = row.clone();
        ablated.as_object_mut().unwrap().remove(key);
        let err = parse_open_trades(&format!("[{ablated}]")).expect_err(key);
        assert!(err.contains(key), "the refusal names the key: {err}");
    }
    for bad in [
        r#"[{"trade_id":"1","instrument":"EUR/USD","buysell":"X","amount":1,"open_time":1.0}]"#,
        r#"[{"trade_id":"1","instrument":"EUR/USD","buysell":"B","amount":0,"open_time":1.0}]"#,
        r#"[{"trade_id":"1","instrument":"EUR/USD","buysell":"B","amount":1.5,"open_time":1.0}]"#,
        r#"[{"trade_id":1,"instrument":"EUR/USD","buysell":"B","amount":1,"open_time":1.0}]"#,
        r#"{"not":"an array"}"#,
    ] {
        assert!(parse_open_trades(bad).is_err(), "{bad}");
    }
    // A good row beside a bad one does not rescue the read: skipping it could close the wrong trade.
    let mixed = format!(
        r#"[{ok},{{"trade_id":"2","instrument":"EUR/USD","buysell":"B","amount":0,"open_time":1.0}}]"#,
        ok = row
    );
    assert!(parse_open_trades(&mixed).is_err());
}

// ---- the planner -----------------------------------------------------------------------------------------------------

fn legs(trades: &[OpenTrade], instrument: &str, buy: bool, units: i64) -> Vec<(String, i64)> {
    plan_close(trades, instrument, buy, units).expect("a plan")
}

#[test]
fn a_sell_closes_the_long_trade_for_its_whole_amount() {
    let book = [trade("101", EURUSD, true, 1000, 1.0)];
    assert_eq!(legs(&book, EURUSD, false, 1000), vec![("101".to_string(), 1000)]);
}

#[test]
fn a_partial_amount_closes_part_of_one_trade() {
    let book = [trade("101", EURUSD, true, 2000, 1.0)];
    assert_eq!(legs(&book, EURUSD, false, 1000), vec![("101".to_string(), 1000)]);
}

#[test]
fn the_oldest_trade_is_closed_first_and_the_amount_runs_across_trades() {
    // Listed newest first on purpose: the order of the table is not the order of the opens.
    let book = [
        trade("103", EURUSD, true, 1000, 3.0),
        trade("101", EURUSD, true, 1000, 1.0),
        trade("102", EURUSD, true, 3000, 2.0),
    ];
    assert_eq!(
        legs(&book, EURUSD, false, 2500),
        vec![("101".to_string(), 1000), ("102".to_string(), 1500)]
    );
}

#[test]
fn equal_open_times_fall_back_to_the_trade_id_numerically() {
    let book = [trade("1000", EURUSD, true, 1000, 1.0), trade("999", EURUSD, true, 1000, 1.0)];
    assert_eq!(legs(&book, EURUSD, false, 1000), vec![("999".to_string(), 1000)]);
}

#[test]
fn a_reduce_only_order_never_closes_more_than_the_trades_hold() {
    let book = [trade("101", EURUSD, true, 1000, 1.0), trade("102", EURUSD, true, 1000, 2.0)];
    // 5000 asked, 2000 held: the excess is dropped, never turned into an opposite trade.
    assert_eq!(
        legs(&book, EURUSD, false, 5000),
        vec![("101".to_string(), 1000), ("102".to_string(), 1000)]
    );
}

#[test]
fn only_trades_facing_the_order_on_that_instrument_are_closed() {
    let book = [
        trade("101", EURUSD, false, 1000, 1.0), // a SHORT: a SELL does not face it
        trade("102", "GBP/USD", true, 1000, 1.0), // another instrument
        trade("103", EURUSD, true, 1000, 5.0),  // the one
    ];
    assert_eq!(legs(&book, EURUSD, false, 1000), vec![("103".to_string(), 1000)]);
    // ...and a BUY faces the short.
    assert_eq!(legs(&book, EURUSD, true, 1000), vec![("101".to_string(), 1000)]);
}

#[test]
fn a_locked_pair_closes_the_trade_facing_the_order_and_not_its_twin() {
    let book = [trade("101", EURUSD, true, 1000, 1.0), trade("102", EURUSD, false, 1000, 2.0)];
    assert_eq!(legs(&book, EURUSD, false, 1000), vec![("101".to_string(), 1000)]);
    assert_eq!(legs(&book, EURUSD, true, 1000), vec![("102".to_string(), 1000)]);
}

#[test]
fn no_trade_to_close_is_a_named_refusal_not_an_opening_order() {
    for book in [
        vec![],
        vec![trade("101", EURUSD, false, 1000, 1.0)],
        vec![trade("102", "GBP/USD", true, 1000, 1.0)],
    ] {
        let why = plan_close(&book, EURUSD, false, 1000).expect_err("nothing faces the order");
        assert_eq!(
            why,
            RefusalFxcmOrder::NoTradeToClose {
                held: "long",
                instrument: EURUSD.into(),
                order: "sell",
                units: 1000
            },
            "no open long trade on EUR/USD, and a reduce-only order never opens one"
        );
    }
}
