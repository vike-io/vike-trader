//! **The shared-cash admission law** (`vike_risk::cash_gate`): which of a step's opens the shared cash funds, and in what
//! order. The simulator's cash-gated suites drive it through `StrategyEngine::fill_step_gated`; these rows pin the law
//! alone.

use vike_risk::cash_gate::{
    cash_refuses, cross_section_rank, is_open, order_opens, order_releases,
};

/// An open as the law reads it: `(weight, symbol, seq, cost)`, its cost the cash its fill moves out (leg plus commission).
type Open = (f64, usize, usize, f64);

/// The walk a caller makes over a step: the opens in the law's order, each judged against the cash the admitted ones
/// before it left. Answers the admitted opens' `seq`.
fn admitted(mut cash: f64, mut opens: Vec<Open>, rank: &[usize]) -> Vec<usize> {
    order_opens(&mut opens, rank, |o| (o.0, o.1, o.2));
    let mut out = Vec::new();
    for (_, _, seq, cost) in opens {
        if !cash_refuses(cash, 1.0, cost, 0.0, cash, 0.0) {
            cash -= cost;
            out.push(seq);
        }
    }
    out
}

/// Opens of weight `0.0`, one per symbol, listed in symbol order.
fn plain(costs: &[f64]) -> Vec<Open> {
    costs.iter().enumerate().map(|(i, &c)| (0.0, i, i, c)).collect()
}

#[test]
fn the_shared_cash_admits_the_opens_it_funds_in_the_laws_order() {
    // (case, free cash, the step's opens, rank, admitted)
    let rows = [
        ("every open funded", 300.0, plain(&[100.0, 100.0, 100.0]), vec![], vec![0, 1, 2]),
        ("the last listed goes short", 250.0, plain(&[100.0, 100.0, 100.0]), vec![], vec![0, 1]),
        (
            "a refused open leaves its cash to a later one",
            250.0,
            plain(&[100.0, 200.0, 50.0]),
            vec![],
            vec![0, 2],
        ),
        ("down to exactly zero is funded", 200.0, plain(&[200.0]), vec![], vec![0]),
        ("no cash, nothing", 0.0, plain(&[1.0]), vec![], vec![]),
        ("weight first", 150.0, vec![(0.0, 0, 0, 100.0), (1.0, 1, 1, 100.0)], vec![], vec![1]),
        (
            "the rank breaks the tie",
            150.0,
            plain(&[100.0, 100.0]),
            cross_section_rank(&[1, 0]),
            vec![1],
        ),
        (
            "weight beats the rank",
            150.0,
            vec![(1.0, 0, 0, 100.0), (0.0, 1, 1, 100.0)],
            cross_section_rank(&[1, 0]),
            vec![0],
        ),
    ];
    for (case, cash, opens, rank, want) in rows {
        assert_eq!(admitted(cash, opens, &rank), want, "{case}");
    }
}

/// The commission counts, and a fill the grid refused (no size) moves no cash, so the cash never refuses it.
#[test]
fn the_cash_counts_the_commission_and_never_refuses_an_empty_fill() {
    assert!(!cash_refuses(100.0, 1.0, 100.0, 0.0, 100.0, 0.0));
    assert!(cash_refuses(100.0, 1.0, 100.0, 0.01, 100.0, 0.0));
    assert!(!cash_refuses(0.0, 0.0, 100.0, 1.0, 100.0, 0.0));
    // a short's leg is negative: its proceeds come in
    assert!(!cash_refuses(0.0, 1.0, -100.0, 1.0, 100.0, 0.0));
}

/// A release is what asserts `reduce_only` or opposes the position; anything else opens or adds.
#[test]
fn an_open_neither_asserts_reduce_only_nor_opposes_the_position() {
    // (reduce_only, side, position, open)
    let rows = [
        (false, 1, 0.0, true),
        (false, -1, 0.0, true),
        (false, 1, 2.0, true),
        (false, -1, 2.0, false),
        (false, 1, -2.0, false),
        (true, 1, 0.0, false),
        (true, -1, 2.0, false),
    ];
    for (reduce_only, side, position, want) in rows {
        assert_eq!(is_open(reduce_only, side, position), want, "{reduce_only} {side} {position}");
    }
}

/// With no rank the releases stay as they came; with one they go by their symbol's rank, then `seq`.
#[test]
fn the_releases_keep_their_order_unless_ranked() {
    let came = vec![(2usize, 0usize), (0, 1), (2, 2), (1, 3)];
    let mut sequential = came.clone();
    order_releases(&mut sequential, &[], |r| *r);
    assert_eq!(sequential, came);
    let mut ranked = came;
    order_releases(&mut ranked, &cross_section_rank(&[2, 1, 0]), |r| *r);
    assert_eq!(ranked, [(2, 0), (2, 2), (1, 3), (0, 1)]);
}

#[test]
fn the_rank_is_each_symbols_place_in_the_cross_section() {
    assert_eq!(cross_section_rank(&[2, 0, 1]), [1, 2, 0]);
    assert!(cross_section_rank(&[]).is_empty());
}

/// One dust guard (decision 0346): cash of 0.3 funds three lots of 0.1 (`0.30000000000000004`), and not a fourth.
#[test]
fn the_cash_funds_an_open_a_float_product_passes_by_dust() {
    for lot_cost in [0.1, 0.0] {
        assert!(!cash_refuses(0.3, 3.0, 3.0 * 0.1, 0.0, 0.3, lot_cost));
        assert!(cash_refuses(0.3, 4.0, 4.0 * 0.1, 0.0, 0.3, lot_cost));
    }
    // a cent short on a seed of a million is a real shortfall, not dust
    assert!(cash_refuses(99.99, 1.0, 100.0, 0.0, 1_000_000.0, 100.0));
}
