//! An account rule's cut of an order reaches a script as it reaches a Rust strategy
//! (`vike_model::Strategy::on_order_resized`, sdk-17): `fn on_order_resized(order, asked, sent)` hears the order's id
//! as an integer and both sizes, whatever the script names them, on the global reads, placing no order; a script
//! that defines none hears nothing.

use crate::strategy_reads::printed;
use vike_model::{OrderStrategyId, Strategy, StrategyFailures};
use vike_rhai::RhaiStrategy;
use vike_rhai::test_support::OrderBrokerMock;

fn compile(src: &str) -> RhaiStrategy {
    RhaiStrategy::compile(src).unwrap_or_else(|e| panic!("{e}"))
}

#[test]
fn the_resize_hook_hears_the_order_and_both_sizes() {
    let src = r#"fn on_bar() {}
fn on_order_resized(id, wanted, went) { print(`cut ${id} ${wanted} ${went}`); }"#;
    let mut strat = compile(src);
    let mut b = OrderBrokerMock::default();
    let order = OrderStrategyId::new(5).expect("an id");
    let ((), lines) = printed(|| strat.on_order_resized(&mut b, order, 10.0, 6.0));
    assert_eq!(lines, ["cut 5 10.0 6.0"], "its id and both sizes, under the script's own names");
    assert!(b.seam.is_empty(), "the hook places no order");
    assert_eq!(Strategy::<OrderBrokerMock>::failures(&strat), StrategyFailures::default());
}

#[test]
fn a_script_with_no_resize_hook_hears_nothing() {
    let mut strat = compile("fn on_bar() {}");
    let mut b = OrderBrokerMock::default();
    let order = OrderStrategyId::new(5).expect("an id");
    let ((), lines) = printed(|| strat.on_order_resized(&mut b, order, 10.0, 6.0));
    assert!(lines.is_empty(), "nothing to call");
    assert!(b.seam.is_empty());
}
