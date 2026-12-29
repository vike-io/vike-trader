//! Property suite for the rebalance law (`vike_execution::rebalance`'s `plan` and `fit`) over random books: spot and
//! margin legs, long and short, every lot and minimum, every budget armed or not.
//!
//! The laws:
//!
//! 1. A reduction never grows a position: it sells a long or buys a short, never past the position.
//! 2. A sign flip is always two children: the close of the whole position, and at most one open of the far side,
//!    no larger than the target.
//! 3. A book already at its targets plans nothing.
//! 4. No armed budget is overspent by what the fit sends (cash with its commission, the mount's leverage, the margin),
//!    past the float dust of that budget's own sum (`vike_model::cap_on_step`, decision 0346).
//! 5. One scale for every increase: none is sent above what the plan wanted, every one is whole when nothing
//!    binds, and reversing the legs' order changes no size (the owner's ruling 1).
//! 6. No opening child is below the venue's minimum quantity or notional, or the call's own minimum.
//!
//! FAILURE POLICY: a counterexample is a REAL finding about the law; commit the seed beside this file as
//! `rebalance_property_tests.proptest-regressions` and never adjust a bound to pass (decision 0021). No wall clock
//! is read.

use proptest::prelude::*;
use vike_execution::rebalance::{
    DEAD_ZONE_UNITS, RebalanceBook, RebalanceBookLeg, RebalanceOrder, RebalancePlan, fit, plan,
};
use vike_marketdata::Symbol;
use vike_math::summation::compensated_sum;
use vike_model::{ContractValue, Grid, MarginMode, cap_on_step, closing_side};

fn leg() -> impl Strategy<Value = RebalanceBookLeg> {
    (
        (1.0f64..100_000.0, 0.0f64..20.0, -0.5f64..0.8, any::<bool>(), any::<bool>()),
        prop_oneof![Just(None), Just(Some(0.0001)), Just(Some(0.01)), Just(Some(1.0))],
        prop::option::of(0.0f64..2.0),
        prop::option::of(0.0f64..100.0),
        0.01f64..1.0,
    )
        .prop_map(
            |((price, size, weight, spot, short), lot_size, min_qty, min_notional, margin_rate)| {
                RebalanceBookLeg {
                    leg: Symbol::default(),
                    account: Symbol::new("acct"),
                    weight: if spot { weight.abs() } else { weight },
                    position: if short && !spot { -size } else { size },
                    price,
                    value: ContractValue::linear(1.0),
                    rate: 1.0,
                    grid: Grid { tick_size: None, lot_size, min_notional, min_qty },
                    margin_mode: if spot { MarginMode::Cash } else { MarginMode::Cross },
                    margin_rate,
                }
            },
        )
}

fn book() -> impl Strategy<Value = RebalanceBook> {
    (
        prop::collection::vec(leg(), 1..6),
        (100.0f64..1_000_000.0, -1_000.0f64..500_000.0, 0.0f64..0.01, 0.0f64..0.01, 0.0f64..0.001),
        prop::option::of(0.0f64..5.0),
        0.0f64..1_000_000.0,
        prop::option::of(-1_000.0f64..500_000.0),
    )
        .prop_map(
            |(
                mut legs,
                (equity, free_cash, commission_rate, buffer, min_order),
                max_leverage,
                mount_gross,
                buying_power,
            )| {
                for (i, leg) in legs.iter_mut().enumerate() {
                    leg.leg = Symbol::new(&format!("L{i}"));
                }
                RebalanceBook {
                    equity,
                    free_cash,
                    commission_rate,
                    max_leverage,
                    mount_gross,
                    buying_power,
                    buffer,
                    min_order,
                    legs,
                }
            },
        )
}

fn row(book: &RebalanceBook, leg: Symbol) -> &RebalanceBookLeg {
    book.legs.iter().find(|row| row.leg == leg).unwrap()
}

/// `orders` sorted by leg, to compare two lists whatever order they were listed in.
fn by_leg(mut orders: Vec<RebalanceOrder>) -> Vec<RebalanceOrder> {
    orders.sort_by(|a, b| a.leg.as_str().cmp(b.leg.as_str()));
    orders
}

proptest! {
    #[test]
    fn a_reduction_never_grows_a_position(book in book()) {
        for reduction in plan(&book).unwrap().reductions {
            let position = row(&book, reduction.leg).position;
            prop_assert!(position != 0.0);
            prop_assert_eq!(reduction.side, closing_side(position));
            prop_assert!(reduction.quantity > 0.0 && reduction.quantity <= position.abs());
        }
    }

    #[test]
    fn a_sign_flip_is_split_in_two(book in book()) {
        let planned = plan(&book).unwrap();
        for leg in &book.legs {
            // a linear contract at par: the target is the weight's money over the price
            let target = leg.weight * book.equity / leg.price;
            let flips = leg.position != 0.0 && target != 0.0 && (leg.position > 0.0) != (target > 0.0);
            if !flips || (target - leg.position).abs() <= DEAD_ZONE_UNITS {
                continue;
            }
            let closes: Vec<_> = planned.reductions.iter().filter(|r| r.leg == leg.leg).collect();
            prop_assert_eq!(closes.len(), 1);
            prop_assert_eq!(closes[0].quantity, leg.position.abs());
            let opens: Vec<_> = planned.increases.iter().filter(|o| o.leg == leg.leg).collect();
            prop_assert!(opens.len() <= 1);
            for open in opens {
                prop_assert_eq!(open.side, if target > 0.0 { 1 } else { -1 });
                prop_assert!(open.quantity <= target.abs());
            }
        }
    }

    #[test]
    fn a_book_at_its_targets_plans_nothing(mut book in book()) {
        let equity = book.equity;
        for leg in &mut book.legs {
            leg.position = leg.value.units_worth(leg.weight * equity, leg.price, leg.rate).unwrap();
        }
        prop_assert_eq!(plan(&book).unwrap(), RebalancePlan::default());
    }

    #[test]
    fn the_fit_never_overspends_an_armed_budget(book in book()) {
        let wanted = by_leg(plan(&book).unwrap().increases);
        let sent = by_leg(fit(&book, &wanted).unwrap().orders);
        let buffer = book.buffer * book.equity;
        let notional = |order: &RebalanceOrder, quantity: f64| {
            let leg = row(&book, order.leg);
            leg.value.gross_notional(quantity, leg.price)
        };
        let cash_of = |order: &RebalanceOrder, quantity: f64| {
            let n = notional(order, quantity);
            if row(&book, order.leg).margin_mode == MarginMode::Cash { n + n * book.commission_rate } else { 0.0 }
        };
        let margin_of = |order: &RebalanceOrder, quantity: f64| notional(order, quantity) * row(&book, order.leg).margin_rate;
        // Each bound was the bare `left`. By the owner's ruling «Б» (decision 0346) a budget admits the float dust of
        // its own sum, a step what one lot of every wanted leg draws on it; the seed beside this file is the case
        // (a cash budget of 137269.02 spent one ulp past).
        let lot = |order: &RebalanceOrder| row(&book, order.leg).grid.lot_size.unwrap_or(0.0);
        let left = book.free_cash - buffer;
        let cash = compensated_sum(sent.iter().map(|o| cash_of(o, o.quantity)));
        let lot_cash = compensated_sum(wanted.iter().map(|o| cash_of(o, lot(o))));
        let cash_cap = cap_on_step(left, book.equity.max(book.free_cash.abs()), lot_cash);
        prop_assert!(cash == 0.0 || cash <= cash_cap, "cash {} of {}", cash, left);
        if let Some(cap) = book.max_leverage {
            let gross = compensated_sum(sent.iter().map(|o| notional(o, o.quantity)));
            let room = cap * book.equity - book.mount_gross;
            // the leverage cap's judge reads no lot (`vike_risk::mount_leverage_refusal`)
            let gross_cap = cap_on_step(room, (cap * book.equity).max(book.mount_gross), 0.0);
            prop_assert!(gross == 0.0 || gross <= gross_cap, "gross {} of {}", gross, room);
        }
        if let Some(power) = book.buying_power {
            let margin = compensated_sum(sent.iter().map(|o| margin_of(o, o.quantity)));
            let lot_margin = compensated_sum(wanted.iter().map(|o| margin_of(o, lot(o))));
            let margin_cap = cap_on_step(power - buffer, book.equity.max(power.abs()), lot_margin);
            prop_assert!(margin == 0.0 || margin <= margin_cap, "margin {} of {}", margin, power - buffer);
        }
    }

    #[test]
    fn every_increase_is_cut_by_one_scale_in_any_leg_order(book in book()) {
        let planned = plan(&book).unwrap();
        let fitted = fit(&book, &planned.increases).unwrap();
        for order in &fitted.orders {
            let wanted = planned.increases.iter().find(|w| w.leg == order.leg).unwrap();
            prop_assert_eq!(order.side, wanted.side);
            prop_assert!(order.quantity <= wanted.quantity);
            if fitted.binding.is_none() {
                prop_assert_eq!(order.quantity, wanted.quantity);
            }
        }
        let mut reversed = book.clone();
        reversed.legs.reverse();
        let replanned = plan(&reversed).unwrap();
        let refitted = fit(&reversed, &replanned.increases).unwrap();
        prop_assert_eq!(refitted.scale, fitted.scale);
        prop_assert_eq!(by_leg(replanned.reductions), by_leg(planned.reductions));
        prop_assert_eq!(by_leg(refitted.orders), by_leg(fitted.orders));
    }

    #[test]
    fn no_opening_child_is_below_a_minimum(book in book()) {
        let planned = plan(&book).unwrap();
        let fitted = fit(&book, &planned.increases).unwrap();
        for order in planned.increases.iter().chain(&fitted.orders) {
            let leg = row(&book, order.leg);
            let notional = leg.value.order_notional(order.quantity, leg.price);
            prop_assert!(leg.grid.min_qty.is_none_or(|min| order.quantity >= min));
            prop_assert!(leg.grid.min_notional.is_none_or(|min| notional >= min * leg.rate));
            prop_assert!(notional >= book.min_order * book.equity);
        }
    }
}
