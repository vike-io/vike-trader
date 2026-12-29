//! The `RiskGate` unit suites, plus the request, book and leg builders several of them share.

use super::*;
use crate::budget::{breached, is_active};
use vike_marketdata::{L2Book, L2BookLevel, Symbol};
use vike_model::MountBudget;
use vike_order_sessions::test_support::key;

#[cfg(test)]
mod cash_free;
#[cfg(test)]
mod closing_only;
#[cfg(test)]
mod coin_seed_cap;
#[cfg(test)]
mod combo;
#[cfg(test)]
mod grid;
#[cfg(test)]
mod halt_and_notional;
#[cfg(test)]
mod impact;
#[cfg(test)]
mod modify_executes;
#[cfg(test)]
mod mount_leverage;
#[cfg(test)]
mod not_active_policy;
#[cfg(test)]
mod open_positions;
#[cfg(test)]
mod price_collar;
#[cfg(test)]
mod trading_status;

/// The one rule both sides count a working order by: its remainder, gross, unless it commits
/// nothing. An uncovered reversal and a same-side add commit their whole remainder.
#[test]
fn committed_quantity_counts_all_but_a_covered_reduce_and_a_dead_remainder() {
    assert_eq!(committed_quantity(3.0, 1, 0.0, unread), Some(3.0), "flat");
    assert_eq!(committed_quantity(3.0, 1, 10.0, unread), Some(3.0), "an add");
    assert_eq!(
        committed_quantity(3.0, -1, 2.0, unread),
        Some(3.0),
        "a reversal the position does not cover"
    );
    assert_eq!(committed_quantity(3.0, -1, 3.0, unread), None, "exactly covered");
    assert_eq!(committed_quantity(3.0, 1, -10.0, unread), None, "covered, on the short side");
    for dead in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        assert_eq!(committed_quantity(dead, 1, 0.0, unread), None, "{dead} commits nothing");
    }
}

/// The lot an order that is no dust miss of its position must never ask for.
fn unread() -> Option<f64> {
    panic!("the lot is read only for an opposing order within float dust of its position")
}

/// **A remainder a fill's float dust past the position is a covered reduce on the lot** (decision 0346, site #47): long
/// 1.0, a sell of 1.0 filled 0.7, holds 0.3 on a 0.1 lot while the order's remainder is `1.0 - 0.7`, which is
/// `0.30000000000000004`; read as the gate reads a reduce (`vike_model::reduce_on_lot`), it covers and commits nothing.
/// With no lot, or a lot it does not lie on, the raw answer stands; a real lot past the position never reads one.
#[test]
fn committed_quantity_reads_a_dust_miss_of_the_position_on_its_lot() {
    let remainder = 1.0 - 0.7;
    assert!(remainder > 0.3, "the remainder carries the fill's dust: {remainder}");
    assert_eq!(committed_quantity(remainder, -1, 0.3, || Some(0.1)), None, "a long's close");
    assert_eq!(committed_quantity(remainder, 1, -0.3, || Some(0.1)), None, "a short's close");
    assert_eq!(committed_quantity(remainder, -1, 0.3, || None), Some(remainder), "no lot");
    assert_eq!(committed_quantity(remainder, -1, 0.3, || Some(0.07)), Some(remainder), "off it");
    assert_eq!(committed_quantity(0.4, -1, 0.3, unread), Some(0.4), "a whole lot past");
    assert_eq!(committed_quantity(remainder, 1, 0.3, unread), Some(remainder), "an add");
}

/// **The lot-free test before the lot changes no answer** (spec #47's proof): over remainders and positions on and
/// within dust of `k` lots, every raw miss the lot-free test lets through or stops is answered as reading the lot
/// always would (`vike_model::reduce_on_lot`, then `is_covered_reduce`), and a miss it stops reads no lot.
#[test]
fn committed_quantity_answers_every_raw_miss_as_reading_the_lot_would() {
    let eps = f64::EPSILON;
    let mut misses = 0;
    for lot in [0.1, 0.01, 0.001, 1e-8, 0.25, 0.3, 1.0, 5.0] {
        for k in [1.0, 2.0, 3.0, 7.0, 10.0, 33.0, 100.0, 1000.0, 123_456.0] {
            let on = k * lot;
            let near = |x: f64| {
                let ulps = (-4..=4).map(move |n| x * (1.0 + f64::from(n) * eps));
                let dust = [-2.0, -1.01, -0.99, -0.5, 0.5, 0.99, 1.01, 2.0];
                ulps.chain(dust.into_iter().map(move |f| x + f * 1e-9 * lot)).chain([x + lot])
            };
            for p in near(on) {
                for q in near(on).chain(near(on + lot)) {
                    if q <= p {
                        continue; // a raw cover is final: never re-read
                    }
                    for (side, position) in [(-1, p), (1, -p)] {
                        let (held, sent) = vike_model::reduce_on_lot(side, position, q, Some(lot));
                        let always =
                            (!vike_model::is_covered_reduce(side, held, sent)).then_some(q);
                        let read = std::cell::Cell::new(false);
                        let got = committed_quantity(q, side, position, || {
                            read.set(true);
                            Some(lot)
                        });
                        assert_eq!(got, always, "lot {lot}, position {position}, remainder {q}");
                        if !read.get() {
                            assert_eq!(got, Some(q), "a miss read with no lot is counted whole");
                        }
                        misses += 1;
                    }
                }
            }
        }
    }
    assert!(misses > 10_000, "{misses}");
}

/// [`still_executable`] nets only a finite, strictly positive executed part: its one compare on the bits answers as
/// `is_finite() && > 0.0` does at every edge (the zeros, the smallest and largest figures, the infinities, NaNs).
#[test]
fn still_executable_nets_only_a_finite_positive_executed_part() {
    let tiny = f64::from_bits(1);
    let edges = [0.0, -0.0, tiny, -tiny, f64::MIN_POSITIVE, 0.5, 2.0, -1.0, f64::MAX, f64::MIN];
    let edges = edges.into_iter().chain([f64::INFINITY, f64::NEG_INFINITY, f64::NAN, -f64::NAN]);
    for done in edges {
        let want = if done.is_finite() && done > 0.0 { (3.0 - done).max(0.0) } else { 3.0 };
        assert_eq!(still_executable(3.0, done).to_bits(), want.to_bits(), "{done:e}");
    }
}

/// The mount leverage judge: off unless the cap is a finite figure `>= 1.0`; at the cap passes,
/// past it refuses in the one reason word; a NaN figure and a non-positive equity refuse.
#[test]
fn the_mount_leverage_judge_refuses_past_the_cap_and_is_off_without_one() {
    for off in [None, Some(0.5), Some(f64::NAN), Some(f64::INFINITY)] {
        assert_eq!(mount_leverage_refusal(off, 1e12, 1.0), None, "{off:?} is off");
    }
    assert_eq!(mount_leverage_refusal(Some(2.0), 20_000.0, 10_000.0), None, "exactly at the cap");
    // one dust guard (decision 0346): three lots of 0.1 are `0.30000000000000004`, the whole of a 0.3 equity
    assert_eq!(
        mount_leverage_refusal(Some(1.0), 3.0 * 0.1, 0.3),
        None,
        "at the cap but for float dust"
    );
    assert!(mount_leverage_refusal(Some(1.0), 4.0 * 0.1, 0.3).is_some(), "a fourth lot is past it");
    let why = mount_leverage_refusal(Some(2.0), 20_100.0, 10_000.0).expect("past the cap");
    assert_eq!(why.denial(), RefusalOrderDenial::OverMountLeverage, "{why}");
    let why = why.to_string();
    assert!(why.contains("20100") && why.contains("10000"), "both figures are said: {why}");
    assert!(mount_leverage_refusal(Some(1.0), f64::NAN, 10_000.0).is_some(), "NaN notional");
    assert!(mount_leverage_refusal(Some(1.0), 100.0, f64::NAN).is_some(), "NaN equity");
    assert!(mount_leverage_refusal(Some(5.0), 100.0, 0.0).is_some(), "no equity to hold on");
    assert!(mount_leverage_refusal(Some(5.0), 100.0, -1.0).is_some(), "a negative equity");
}

/// The leverage arm is no latch arm: a budget stating it alone is not active, so it arms no sweep.
#[test]
fn a_budget_with_only_a_leverage_cap_is_not_an_active_latch() {
    let budget = MountBudget {
        max_loss: None,
        max_notional: None,
        loss_action: vike_model::MountLossAction::Flatten,
        max_leverage: Some(3.0),
    };
    assert!(!is_active(&budget), "the leverage cap never latches");
    assert!(is_active(&MountBudget { max_loss: Some(1.0), ..budget }));
}

/// [`breached`] is the rule `vike_core`'s `sweep_mount_budgets_in` spelled inline before it
/// moved, on every arm and figure: an arm off at `None` or `<= 0.0`, at the cap no breach, past it one.
#[test]
fn the_budget_breach_is_the_sweeps_inline_rule_it_came_from() {
    let as_it_was = |b: &MountBudget, loss: f64, notional: f64| {
        let loss_breach = b.max_loss.is_some_and(|ml| ml > 0.0 && loss > ml);
        let notional_breach = b.max_notional.is_some_and(|mn| mn > 0.0 && notional > mn);
        loss_breach || notional_breach
    };
    let arms = [None, Some(-1.0), Some(0.0), Some(100.0), Some(f64::NAN)];
    let figures = [-50.0, 0.0, 100.0, 100.000_001, 1e9, f64::NAN];
    for (max_loss, max_notional) in arms.iter().flat_map(|l| arms.iter().map(move |n| (*l, *n))) {
        let budget = MountBudget {
            max_loss,
            max_notional,
            loss_action: vike_model::MountLossAction::CancelOnly,
            max_leverage: Some(2.0),
        };
        for (loss, notional) in figures.iter().flat_map(|l| figures.iter().map(move |n| (*l, *n))) {
            assert_eq!(
                breached(&budget, loss, notional),
                as_it_was(&budget, loss, notional),
                "{budget:?} at loss {loss} notional {notional}"
            );
        }
    }
    let loss_cap = MountBudget {
        max_loss: Some(100.0),
        max_notional: None,
        loss_action: vike_model::MountLossAction::Flatten,
        max_leverage: None,
    };
    assert!(!breached(&loss_cap, 100.0, 1e12), "at the loss cap, and no notional arm");
    assert!(breached(&loss_cap, 100.5, 0.0), "past the loss cap");
}

/// A limit order whose `price` is a SIGNED combo net (`OrderCombo::net_limit`) — the shape a
/// `Combo` takes through the gate once PR-2 lowers it.
fn combo_limit(side: i32, qty: f64, net: f64) -> OrderRequest {
    use vike_model::OrderComboLeg;
    OrderRequest {
        order_client_id: key("c1"),
        venue: vike_model::Venue::Deribit,
        symbol: Default::default(),
        order_type: vike_model::OrderType::Limit,
        side,
        qty,
        price: Some(net),
        combo_legs: vec![
            OrderComboLeg { symbol: "BTC-27MAR26-100000-C".into(), ratio: 1, limit: None },
            OrderComboLeg { symbol: "BTC-27MAR26-120000-C".into(), ratio: -1, limit: None },
        ],
        ..Default::default()
    }
}

/// asks 100@1, 101@2, 102@3 ; bids 99@1, 98@2, 97@3 ⇒ mid = 99.5, tick 1.0
/// (`impact_tests.rs` walks it too).
pub(super) fn book() -> L2Book {
    let mut b = L2Book::new(1.0);
    b.apply_snapshot(
        1,
        &[L2BookLevel::new(99.0, 1.0), L2BookLevel::new(98.0, 2.0), L2BookLevel::new(97.0, 3.0)],
        &[L2BookLevel::new(100.0, 1.0), L2BookLevel::new(101.0, 2.0), L2BookLevel::new(102.0, 3.0)],
    );
    b
}

/// A binance `BTCUSDT` MARKET order of `qty` on `side`, order client id `"t1"`, every other field default: the
/// request the gate suites judge (vike-execution's `testing::market_order`, which this crate sits below).
fn market_order(side: i32, qty: f64) -> OrderRequest {
    OrderRequest {
        order_client_id: key("t1"),
        venue: vike_model::Venue::Binance,
        symbol: "BTCUSDT".into(),
        order_type: vike_model::OrderType::Market,
        side,
        qty,
        ..Default::default()
    }
}

fn limit(side: i32, qty: f64, px: f64) -> OrderRequest {
    OrderRequest {
        order_type: vike_model::OrderType::Limit,
        price: Some(px),
        ..market_order(side, qty)
    }
}

const LEG_A: &str = "BTC-27MAR26-100000-C";
const LEG_B: &str = "BTC-27MAR26-120000-C";

/// per-leg marks: LEG_A 50, LEG_B 30 ⇒ a 1×/−1× call spread nets +20 (debit)
fn leg_marks(symbol: Symbol) -> RiskContext {
    let mark = match symbol.as_str() {
        LEG_A => 50.0,
        LEG_B => 30.0,
        _ => 0.0,
    };
    RiskContext { mark_price: mark, ..RiskContext::default() }
}
