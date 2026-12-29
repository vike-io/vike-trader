//! **The account rules' laws** (`vike_risk::account_rules`, the trade-size spec's R1 to R6): what a piece risks to its
//! stop, the ceiling's share and its two refusals, the drawdown cut and a mount's own drawdown. The live core's drain
//! gathers their rows (`crates/vike-core/src/runtime/tests/safe_state/account_rules.rs` drives the verbs).

use vike_model::ContractValue;
use vike_risk::RefusalExecutionRisk;
use vike_risk::account_rules::{
    OpenRiskRow, drawdown_size_factor, mount_drawdown, open_risk, open_risk_cut,
};

fn row(side: i32, quantity: f64, price: f64, stop: Option<f64>, set: usize) -> OpenRiskRow {
    OpenRiskRow { side, quantity, price, value: ContractValue::linear(1.0), stop, set }
}

/// R1's rows: a stop on the losing side risks the move to it, a stop past the price (profit locked) nothing, no stop
/// the whole value (the owner's «agree» of 2026-12-18); a short's stop is above its price.
#[test]
fn a_piece_risks_the_move_to_its_stop_or_its_whole_value() {
    assert_eq!(open_risk(&[row(1, 1.0, 40_000.0, Some(39_000.0), 0)]), 1_000.0);
    assert_eq!(open_risk(&[row(-1, 2.0, 100.0, Some(110.0), 0)]), 20.0);
    assert_eq!(open_risk(&[row(1, 1.0, 40_000.0, None, 0)]), 40_000.0);
    assert_eq!(
        open_risk(&[row(1, 1.0, 42_000.0, Some(42_500.0), 0)]),
        0.0,
        "a stop past the price"
    );
    assert_eq!(open_risk(&[row(-1, 1.0, 100.0, Some(90.0), 0)]), 0.0, "a short's stop below it");
    let two = [row(1, 1.0, 40_000.0, Some(39_000.0), 0), row(1, 0.5, 40_000.0, None, 0)];
    assert_eq!(open_risk(&two), 21_000.0, "pieces add");
}

/// An inverse contract risks by its own money law (`ContractValue::stop_risk`), never `qty · move`.
#[test]
fn an_inverse_piece_risks_by_its_contract() {
    let value = ContractValue::inverse(1.0);
    let piece = OpenRiskRow { value, ..row(1, 10_000.0, 40_000.0, Some(38_000.0), 0) };
    assert_eq!(open_risk(&[piece]), value.stop_risk(10_000.0, 40_000.0, 38_000.0));
    let naked = OpenRiskRow { stop: None, ..piece };
    assert_eq!(open_risk(&[naked]), value.gross_notional(10_000.0, 40_000.0));
}

/// Of a linked set (an OCO pair of entries) only the largest piece counts: one fills (the owner's В9).
#[test]
fn of_a_linked_set_only_the_largest_counts() {
    let pair = [row(1, 1.0, 100.0, Some(95.0), 1), row(-1, 1.0, 90.0, Some(99.0), 1)];
    assert_eq!(open_risk(&pair), 9.0);
    let apart = [row(1, 1.0, 100.0, Some(95.0), 1), row(-1, 1.0, 90.0, Some(99.0), 2)];
    assert_eq!(open_risk(&apart), 14.0);
    assert!(open_risk(&[row(1, 1.0, f64::NAN, None, 1), row(1, 1.0, 1.0, None, 1)]).is_nan());
}

/// R2: all of an order that fits, the room's share of one that does not, refused with no room or an unknown figure.
#[test]
fn the_ceiling_admits_cuts_or_refuses() {
    // 6 % of 100 000 = 6 000; 1 000 held
    assert_eq!(open_risk_cut(6.0, 100_000.0, 1_000.0, 4_000.0), Ok(1.0));
    assert_eq!(open_risk_cut(6.0, 100_000.0, 1_000.0, 10_000.0), Ok(0.5));
    assert_eq!(open_risk_cut(6.0, 100_000.0, 1_000.0, 0.0), Ok(1.0), "an order that risks nothing");
    // one dust guard (decision 0346): a cap of 0.3 with 0.1 held leaves 0.19999999999999998, room for 0.2 whole
    assert_eq!(open_risk_cut(30.0, 1.0, 0.1, 0.2), Ok(1.0), "room a float sum left dust short");
    assert_eq!(open_risk_cut(30.0, 1.0, 0.1, 0.4), Ok((0.3 - 0.1) / 0.4), "a real excess is cut");
    assert_eq!(
        open_risk_cut(6.0, 100_000.0, 6_000.0, 1.0),
        Err(RefusalExecutionRisk::OpenRiskFull { open: 6_000.0, cap: 6_000.0 })
    );
    for (equity, held, order) in [
        (0.0, 0.0, 1.0),
        (-1.0, 0.0, 1.0),
        (f64::NAN, 0.0, 1.0),
        (100.0, f64::INFINITY, 1.0),
        (100.0, 0.0, f64::NAN),
    ] {
        assert_eq!(
            open_risk_cut(6.0, equity, held, order),
            Err(RefusalExecutionRisk::OpenRiskUnpriced),
            "{equity} {held} {order}"
        );
    }
}

/// R3: `max(floor, 1 − cut · drawdown)`, the spec's 10 % at 2 → 0.8, on the scale 100 (the owner's В18).
#[test]
fn the_drawdown_cut_and_its_floor() {
    let close = |a: f64, b: f64| (a - b).abs() < 1e-12;
    assert!(close(drawdown_size_factor(2.0, Some(25.0), 0.10), 0.8));
    assert!(close(drawdown_size_factor(2.0, Some(25.0), 0.50), 0.25), "the floor");
    assert_eq!(drawdown_size_factor(2.0, None, 0.60), 0.0, "no floor: down to nothing");
    assert_eq!(drawdown_size_factor(2.0, Some(25.0), 0.0), 1.0);
    assert_eq!(drawdown_size_factor(2.0, Some(25.0), -0.1), 1.0, "above the peak");
    assert_eq!(drawdown_size_factor(2.0, Some(25.0), f64::NAN), 1.0);
}

/// R5: a mount's own drawdown is its fall from its peak over the equity the account would hold at that peak.
#[test]
fn a_mounts_drawdown_is_its_own() {
    // at its peak (+20 000) the account held 120 000; it fell 12 000: 10 %
    assert!((mount_drawdown(20_000.0, 8_000.0, 108_000.0) - 0.1).abs() < 1e-12);
    assert_eq!(mount_drawdown(5.0, 5.0, 100.0), 0.0);
    assert_eq!(mount_drawdown(5.0, 6.0, 100.0), 0.0);
    assert_eq!(mount_drawdown(f64::NAN, 1.0, 100.0), 0.0);
}
