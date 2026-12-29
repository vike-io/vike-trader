//! The paper spot buy's terms, as a table: [`cash_free`]'s four terms to its figure (their ORDER is part of the
//! rule: both engines pass them in it), [`cash_buy_cost`]'s value, size, price and commission to its cost, and the verdict
//! [`cash_overbuy_refusal`] reads off the two.

use super::*;
use vike_model::ContractValue;

/// `(equity, cash_held, margin_in_use, buys_out)` to the free cash, bit for bit.
#[test]
fn cash_free_takes_each_term_off_the_equity_in_order() {
    let rows: [((f64, f64, f64, f64), f64); 6] = [
        ((10_000.0, 0.0, 0.0, 0.0), 10_000.0),   // a fresh spot account
        ((999.0, 0.0, 500.0, 0.0), 499.0), // a perpetual short of 5 at 100 beside it, at the full rate
        ((7_000.0, 0.0, 0.0, 5_000.0), 2_000.0), // two buys already out
        ((10_000.0, 2_993.0, 0.0, 0.0), 7_007.0), // holdings bought from a delta balance
        ((1_000.0, 0.0, 250.0, 0.0), 750.0), // a margin account: its free margin
        ((0.3, 0.1, 0.1, 0.1), -2.7755575615628914e-17), // left to right, never `0.3 - (0.1 + 0.1 + 0.1)`
    ];
    for ((equity, held, margin, out), free) in rows {
        let got = cash_free(equity, held, margin, out);
        assert_eq!(got.to_bits(), free.to_bits(), "{equity} {held} {margin} {out}: {got}");
    }
    assert_ne!(cash_free(0.3, 0.1, 0.1, 0.1).to_bits(), (0.3 - (0.1 + 0.1 + 0.1_f64)).to_bits());
}

/// `(value, qty, price, fee)` to the cost: the gross notional, then the commission; an inverse contract's price never
/// enters.
#[test]
fn cash_buy_cost_is_the_gross_notional_and_the_commission() {
    let rows: [((ContractValue, f64, f64, f64), f64); 4] = [
        ((ContractValue::linear(1.0), 1.0, 100.0, 0.2), 100.2),
        ((ContractValue::linear(1.0), 0.99, 100.0, 0.198), 99.198),
        ((ContractValue::linear(0.01), 2.0, 60_000.0, 1.2), 1_201.2),
        ((ContractValue::inverse(100.0), 3.0, 50_000.0, 0.5), 300.5),
    ];
    for ((value, qty, price, commission), cost) in rows {
        let got = cash_buy_cost(value, qty, price, commission);
        assert_eq!(got.to_bits(), cost.to_bits(), "{value:?} {qty} {price} {commission}: {got}");
    }
}

/// `(limits, symbol, buy_symbol)` to the margin rate: the symbol's row, else the engine-wide rate, else the buy's
/// symbol's row, else 1.
#[test]
fn cash_margin_rate_is_the_symbols_then_the_buys_then_the_full_price() {
    let (perp, other, btc) = (Symbol::new("PERP"), Symbol::new("OTHER"), Symbol::new("BTC"));
    let mut rows = RiskLimits::new();
    rows.symbol_rows.set_initial_margin(perp, 0.1);
    rows.symbol_rows.set_initial_margin(btc, 0.5);
    let global = RiskLimits { initial_margin_requirement: Some(0.2), ..RiskLimits::new() };
    let mut both = global.clone();
    both.symbol_rows.set_initial_margin(perp, 0.1);
    let cases: [(Option<&RiskLimits>, Symbol, Symbol, f64); 8] = [
        (None, perp, btc, 1.0), // no gate armed
        (Some(&RiskLimits::new()), perp, btc, 1.0),
        (Some(&global), perp, btc, 0.2),
        (Some(&rows), perp, btc, 0.1),
        (Some(&rows), other, btc, 0.5), // no row of its own: the buy's
        (Some(&rows), other, other, 1.0),
        (Some(&both), perp, btc, 0.1),
        (Some(&both), other, btc, 0.2), // the engine-wide rate is the symbol's own
    ];
    for (limits, symbol, buy, rate) in cases {
        let got = cash_margin_rate(limits, symbol, buy);
        assert_eq!(got.to_bits(), rate.to_bits(), "{symbol:?} for {buy:?}: {got}");
    }
}

/// The verdict on the two: refused past the free cash, with both figures (`scale` the equity, no lot).
#[test]
fn a_buy_past_its_free_cash_is_refused_with_both_figures() {
    let unit = ContractValue::linear(1.0);
    let free = cash_free(100.0, 0.0, 0.0, 0.0);
    let refused = cash_overbuy_refusal(free, cash_buy_cost(unit, 1.0, 100.0, 0.2), 100.0, 0.0);
    assert_eq!(refused, Some(RefusalExecutionRisk::CashOverbuy { free: 100.0, cost: 100.2 }));
    assert_eq!(
        cash_overbuy_refusal(free, cash_buy_cost(unit, 0.99, 100.0, 0.198), 100.0, 0.0),
        None
    );
    let beside = cash_free(999.0, 0.0, 500.0, 0.0);
    assert!(
        cash_overbuy_refusal(beside, cash_buy_cost(unit, 5.0, 100.0, 1.0), 999.0, 0.0).is_some()
    );
    assert_eq!(
        cash_overbuy_refusal(beside, cash_buy_cost(unit, 4.0, 100.0, 0.8), 999.0, 0.0),
        None
    );
}

/// One dust guard (decision 0346): free cash, or a free holding, that its own float sum left dust short of the order
/// still covers it; one lot more is refused.
#[test]
fn a_free_figure_a_float_sum_left_dust_short_still_covers_the_order() {
    // 100 000 000.3 − 100 000 000 reads 0.29999999701976776; three lots of 0.1 cost 0.30000000000000004
    let free = cash_free(100_000_000.3, 100_000_000.0, 0.0, 0.0);
    assert_eq!(cash_overbuy_refusal(free, 3.0 * 0.1, 100_000_000.3, 0.1), None);
    assert!(cash_overbuy_refusal(free, 4.0 * 0.1, 100_000_000.3, 0.1).is_some());
    // with no lot the ulps of the scale alone cover it
    assert_eq!(cash_overbuy_refusal(free, 3.0 * 0.1, 100_000_000.3, 0.0), None);
    // 300 000.3 − 300 000 reads 0.29999999998835847: a sell of 0.3 is all of it, with the lot or without
    for lot in [Some(0.1), None] {
        assert_eq!(cash_oversell_refusal(300_000.3, 300_000.0, None, 0.3, lot), None);
        assert!(cash_oversell_refusal(300_000.3, 300_000.0, None, 0.4, lot).is_some());
    }
    // the dust is the judgement's own, never a lot: on a small book a sell one lot past the holding is refused
    assert!(cash_oversell_refusal(0.3, 0.0, None, 0.4, Some(0.1)).is_some());
    assert_eq!(cash_oversell_refusal(0.3, 0.0, None, 0.1 + 0.2, Some(0.1)), None);
}

/// The lot's own share of the dust (decision 0346): a long a thousand buys of one 0.1 lot built reads
/// `99.9999999999986`, 1.4e-12 short of the 100 it holds on paper. Its lot covers that (a billionth of a lot), the ulps
/// of 100 alone do not, and main's `1e-12` refused the sale of all of it.
#[test]
fn a_holding_many_fills_built_sells_whole_on_its_lot() {
    let built = (0..1000).fold(0.0, |held, _| held + 0.1);
    assert_eq!(built, 99.9999999999986, "the holding under test");
    assert_eq!(cash_oversell_refusal(built, 0.0, None, 100.0, Some(0.1)), None);
    assert!(cash_oversell_refusal(built, 0.0, None, 100.0, None).is_some(), "the ulps alone");
    assert!(cash_oversell_refusal(built, 0.0, None, 100.1, Some(0.1)).is_some(), "a lot more");
}
