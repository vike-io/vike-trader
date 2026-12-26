//! `push_drop`'s rows: each holds its refusal itself (`DropReason::kept`), which a screen puts into the words the site
//! wrote before it was typed, byte for byte (the bar lane's four gates say their gate after the kind). The backtest
//! catalogs' own render-back suite is `crates/vike-model/src/orders/drop_tests.rs`.

use vike_model::{
    OrderDrop, OrderKind, RefusalBacktestFill, RefusalBacktestOrder, RefusalOrderDenial,
};

use super::{DropReason, push_drop, push_drop_judged};

/// A bar-lane gate's refusal of an order of a kind.
type Gate = fn(OrderKind) -> RefusalBacktestOrder;

/// Each of the bar lane's four gates drops an order of a kind under an id of its own, in the kind's word and the gate's;
/// a fill refused in a denial's words and a fixed sentence follow: each row's `reason` is its refusal's error, which
/// renders those words, and its symbol, size and weight are the ones handed in.
#[test]
fn a_drop_row_holds_its_refusals_words() {
    let mut dropped: Vec<OrderDrop> = Vec::new();
    let kinds = [
        ("market", OrderKind::Market),
        ("stop_limit", OrderKind::StopLimit),
        ("auction_open_to_limit", OrderKind::AuctionOpenToLimit),
    ];
    let gates: [(&str, Gate); 4] = [
        ("open-position cap", |kind| RefusalBacktestOrder::GateOpenCap { kind }),
        ("long cap", |kind| RefusalBacktestOrder::GateLongCap { kind }),
        ("short cap", |kind| RefusalBacktestOrder::GateShortCap { kind }),
        ("not enough cash", |kind| RefusalBacktestOrder::GateCash { kind }),
    ];
    let mut want = Vec::new();
    for (gate_words, gate) in gates {
        for (word, kind) in kinds {
            let why = gate(kind);
            assert_eq!(why.kept(), vike_errors::KeptError::from(why.error_code()));
            push_drop(&mut dropped, "ЖЁЛТЫЙ", &why, 1.5, f64::NAN);
            want.push(format!("{word}: {gate_words}"));
        }
    }
    let gate_rows = dropped.len();
    let fill = RefusalBacktestFill::Denied { denial: RefusalOrderDenial::CashOverbuy };
    push_drop(&mut dropped, "BTCUSDT", &fill, 2.0, 0.0);
    push_drop(&mut dropped, "", &RefusalBacktestOrder::MountLatched, 0.0, -0.0);
    let reasons: Vec<String> = dropped
        .iter()
        .map(|d| vike_errors_table::words(&d.reason.code()).expect("the table renders it"))
        .collect();
    want.extend([
        RefusalOrderDenial::CashOverbuy.template().to_string(),
        "the mount's loss budget latched it".to_string(),
    ]);
    assert_eq!(reasons, want);
    assert_eq!((dropped[0].symbol.as_str(), dropped[0].size), ("ЖЁЛТЫЙ", 1.5));
    assert!(dropped[0].weight.is_nan());
    assert_eq!(dropped[gate_rows + 1].symbol, "");
    // the four gates are four ids: the same kind's drops differ by the gate that fired
    let ids: Vec<_> =
        (0..gates.len()).map(|gate| dropped[gate * kinds.len()].reason.id()).collect();
    assert!(ids.iter().enumerate().all(|(at, id)| !ids[..at].contains(id)), "{ids:?}");
}

/// A drop judged at the clock waits for the clock's next stamp; one judged at another time (a bar step's close) is
/// stamped as it is pushed, every drop before it with the clock first.
#[test]
fn a_drop_judged_off_the_clock_is_stamped_as_it_is_pushed() {
    let (mut dropped, mut at): (Vec<OrderDrop>, Vec<i64>) = (Vec::new(), Vec::new());
    let why = RefusalBacktestOrder::MountLatched;
    push_drop(&mut dropped, "A", &why, 1.0, 0.0);
    push_drop_judged((10, 10), &mut at, &mut dropped, "A", &why, 1.0, 0.0);
    assert!(at.is_empty(), "judged at the clock: stamped when the clock moves");
    push_drop_judged((10, 20), &mut at, &mut dropped, "A", &why, 1.0, 0.0);
    assert_eq!(at, [10, 10, 20]);
}
