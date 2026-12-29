//! A commission field the venue sent and this decoder cannot read is COUNTED, not silently zero.
//!
//! `execFee` rode `vike_bridge_core::json::get_f64`, which turns anything unreadable into `0.0`: a
//! venue that changed the field's shape booked every fill fee-free with no line anywhere
//! (FEES-AUDIT 2026-10-26 §4.8 e). `get_commission_f64` keeps the booking (`0.0`) and adds the count and
//! the line, on the live row, the replayed row and the reconcile row alike.
//!
//! The counter is process-wide and these tests share a process under plain `cargo test`, so each one
//! asserts "at least one more than before", and they run one at a time ([`serial`]): the control's
//! exact "no more than before" read 3 while its three siblings counted beside it.

use std::sync::{Mutex, MutexGuard};

use serde_json::{Value, json};
use vike_bridge_core::execution_drive::first_commission;
use vike_bridge_core::json::malformed_commission_count;
use vike_bybit::execution::event_mapper::map_execution;
use vike_bybit::execution::resync::map_bybit_history;
use vike_bybit::reconcile::parse_fills;

/// Holds the other tests of this file off the counter (a failed one leaves the lock usable).
fn serial() -> MutexGuard<'static, ()> {
    static ONE: Mutex<()> = Mutex::new(());
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

/// A fully filled `execution` row whose `execFee` is `fee`.
fn row(fee: Value) -> Value {
    json!({
        "execType": "Trade", "symbol": "BTCUSDT", "orderLinkId": "c1", "side": "Buy",
        "execPrice": "50000", "execQty": "1.0", "execFee": fee, "feeCurrency": "USDT",
        "isMaker": false, "execTime": "5", "cumExecQty": "1.0", "orderQty": "1.0", "execId": "e1",
        "orderId": "o9"
    })
}

/// The control: a readable `execFee` (and a rebate) is booked as stated and moves no count.
#[test]
fn a_readable_commission_is_booked_and_counts_nothing() {
    let _one = serial();
    let before = malformed_commission_count();
    assert_eq!(
        first_commission(&map_execution(
            &row(json!("0.1")),
            vike_model::Venue::Bybit,
            "BTCUSDT",
            &vike_order_sessions::test_support::table()
        )),
        0.1
    );
    assert_eq!(
        first_commission(&map_execution(
            &row(json!("-0.02")),
            vike_model::Venue::Bybit,
            "BTCUSDT",
            &vike_order_sessions::test_support::table()
        )),
        -0.02
    );
    assert_eq!(malformed_commission_count(), before, "nothing malformed was read");
}

/// The live row: still folded, commission `0.0`, the unreadable field counted.
#[test]
fn a_live_commission_that_is_not_a_number_is_counted() {
    let _one = serial();
    let before = malformed_commission_count();
    let fill = first_commission(&map_execution(
        &row(json!("oops")),
        vike_model::Venue::Bybit,
        "BTCUSDT",
        &vike_order_sessions::test_support::table(),
    ));
    assert_eq!(fill, 0.0, "the fill still books, fee-free");
    assert!(malformed_commission_count() > before);
}

/// The resync replay of the same execution.
#[test]
fn a_replayed_commission_that_is_not_a_number_is_counted() {
    let _one = serial();
    let before = malformed_commission_count();
    let events = map_bybit_history(
        &json!([]),
        &json!([row(json!(true))]),
        vike_model::Venue::Bybit,
        "BTCUSDT",
        &vike_order_sessions::test_support::table(),
    );
    assert_eq!(first_commission(&events), 0.0);
    assert!(malformed_commission_count() > before);
}

/// The reconcile fill report of the same execution.
#[test]
fn a_reconciled_commission_that_is_not_a_number_is_counted() {
    let _one = serial();
    let before = malformed_commission_count();
    let body = json!({ "list": [row(json!({"x": 1}))] });
    let fills = parse_fills(&body.to_string(), &vike_order_sessions::test_support::table())
        .expect("the body parses");
    assert_eq!(fills.len(), 1);
    assert_eq!(fills[0].commission, 0.0);
    assert!(malformed_commission_count() > before);
}
