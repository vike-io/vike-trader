//! The account's right to trade reaches a script as it reaches a Rust strategy
//! (`vike_model::Strategy::on_trading_status`, decision 0305): `fn on_trading_status(status)` hears every
//! status on the global reads, `status` a TYPED `TradingStatus` (its `state` and `cause` compared with `==`,
//! never parsed); `fn on_trading_status(strategy, status)` beside `fn on_bar(strategy)` places orders through
//! the broker from the first bar on; `trading_status()` reads the broker's current status; any other shape of
//! the hook is refused at compile.

use crate::strategy_reads::printed;
use vike_model::{
    Strategy, StrategyFailures, TradingState, TradingStatus, TradingStatusCause as Cause,
};
use vike_rhai::RhaiStrategy;
use vike_rhai::test_support::{OrderBrokerMock, bar, drive};

fn compile(src: &str) -> RhaiStrategy {
    RhaiStrategy::compile(src).unwrap_or_else(|e| panic!("{e}"))
}

fn status(state: TradingState, cause: Cause) -> TradingStatus {
    TradingStatus::new(
        Some(vike_model::accounts::account_keys::AccountRef::sole_account_of(
            vike_model::Venue::Bybit,
        )),
        state,
        cause,
        7,
    )
    .expect("a cause at its step")
}

#[test]
fn the_status_hook_hears_the_typed_status_and_the_read_answers_the_broker() {
    let src = r#"fn on_bar() { print(`bar ${trading_status().state}`); }
fn on_trading_status(status) {
    if status.state == TradingState::Active { print(`active ${status.route} ${status.since}`); return; }
    print(`${status.state} ${status.cause} ${status.state == TradingState::Halted} ${status.cause == TradingStatusCause::Operator} ${status.route} ${status.since} ${status.account_not_running}`);
}"#;
    let mut strat = compile(src);
    let halted = status(TradingState::Halted, Cause::Operator);
    let mut b = OrderBrokerMock { status: halted, ..OrderBrokerMock::default() };
    let ((), lines) = printed(|| {
        strat.on_trading_status(&mut b, &halted);
        drive(&mut strat, &mut b, &[100.0]);
        let not_running = Cause::of_arming(vike_model::ArmingBlock::NoCredentials)
            .expect("a block it does not run under");
        strat.on_trading_status(&mut b, &status(TradingState::Halted, not_running));
        strat.on_trading_status(&mut b, &TradingStatus::default());
    });
    assert_eq!(
        lines,
        [
            "Halted Operator true true bybit 7 false",
            "bar Halted",
            "Halted AccountNotRunning(Arming(NotRunningBlock(NoCredentials))) true false bybit 7 true",
            "active  0",
        ],
        "every status, typed, before the first bar too; the read is the broker's"
    );
    assert!(b.seam.is_empty(), "the one-form hook places no order");
    assert_eq!(Strategy::<OrderBrokerMock>::failures(&strat), StrategyFailures::default());
}

/// The order form runs from the first bar on: a status before it runs nothing, one after it places through
/// the broker.
#[test]
fn the_order_form_places_from_the_first_bar_on() {
    let src = r#"fn on_bar(strategy) {}
fn on_trading_status(strategy, status) {
    if status.state != TradingState::Active { strategy.cancel_all(); } else { strategy.order(Long).label("q").size(2.0); }
}"#;
    let mut strat = compile(src);
    let mut b = OrderBrokerMock::default();
    strat.on_trading_status(&mut b, &TradingStatus::default());
    assert!(b.seam.is_empty(), "before the first bar the order form runs nothing");
    b.bars.push(bar(100.0));
    strat.on_bar(&mut b, &bar(100.0));
    strat.on_trading_status(&mut b, &TradingStatus::default());
    assert_eq!(b.orders(), [(1, 2.0)]);
    assert_eq!(Strategy::<OrderBrokerMock>::failures(&strat), StrategyFailures::default());
}

#[test]
fn a_status_hook_of_another_shape_is_refused_at_compile() {
    for (src, words) in [
        ("fn on_bar() {}\nfn on_trading_status() {}", "on_trading_status hears"),
        ("fn on_bar() {}\nfn on_trading_status(a, b, c) {}", "on_trading_status hears"),
        (
            "fn on_bar() {}\nfn on_trading_status(strategy, status) {}",
            "needs `fn on_bar(strategy)`",
        ),
        (
            "fn on_bar(strategy) {}\nfn on_trading_status(s) {}\nfn on_trading_status(strategy, s) {}",
            "defines on_trading_status once",
        ),
    ] {
        let Err(e) = RhaiStrategy::compile(src) else { panic!("compiled: {src}") };
        assert!(e.to_string().contains(words), "{src}: {e}");
    }
}

/// `strategy.trading_status()` reads the broker's status for the CURRENT symbol as the hook started, the same
/// value the global read answers, typed.
#[test]
fn the_strategy_object_reads_the_status_too() {
    let src = r#"fn on_bar(strategy) {
    let s = strategy.trading_status();
    print(`${s.state} ${s.cause} ${s.state == trading_status().state} ${s.route} ${s.since}`);
}"#;
    let mut strat = compile(src);
    let mut b = OrderBrokerMock {
        status: status(TradingState::Halted, Cause::Operator),
        ..OrderBrokerMock::default()
    };
    let ((), lines) = printed(|| drive(&mut strat, &mut b, &[100.0]));
    assert_eq!(lines, ["Halted Operator true bybit 7"]);
    assert_eq!(Strategy::<OrderBrokerMock>::failures(&strat), StrategyFailures::default());
}
