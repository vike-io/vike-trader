//! The basket's STEP (`Strategy::on_bar_step`, `ABI_VERSION` 17) on the bar lane.
//!
//! - A plain run steps a strategy that hears steps once per step, past warmup, right after every symbol's
//!   `on_bar`, with every slot's bar at the step in `OrderBroker::symbols`' order; one that hears none is stepped
//!   never.
//! - A portfolio run steps each mount right after ITS last slot of the fan-out, over its own symbols (its own
//!   first), before the next slot's bars: its step's orders meet the account before a later mount's.

use std::cell::RefCell;
use std::rc::Rc;

use vike_marketdata::Bar;
use vike_model::{BarStep, OrderBroker, Strategy};
use vike_simulator::test_support::gen_bars;
use vike_simulator::{
    OrderBrokerSimulator, StrategyEngine, StrategyEngineConfig, StrategyEngineMount,
};

type Log = Rc<RefCell<Vec<String>>>;

/// Two symbols over one walk, `B` a scaled copy, so each bar names its symbol and close.
fn two_symbols(n: usize) -> Vec<(String, Vec<Bar>)> {
    let a = gen_bars(n, None);
    let b = a.iter().map(|x| Bar { close: x.close * 2.0, ..x.clone() }).collect();
    vec![("A".to_string(), a), ("B".to_string(), b)]
}

/// Logs its bars and its steps (the participants' symbols and closes), under `name`.
struct Stepper {
    name: &'static str,
    log: Log,
    hears: bool,
}

impl Strategy<OrderBrokerSimulator> for Stepper {
    fn warmup(&self) -> usize {
        2
    }
    fn hears_bar_steps(&self) -> bool {
        self.hears
    }
    fn on_bar(&mut self, b: &mut OrderBrokerSimulator, bar: &Bar) {
        let symbol = bar.symbol.unwrap_or_default();
        self.log.borrow_mut().push(format!("{} bar {symbol} {}", self.name, b.index));
    }
    fn on_bar_step(&mut self, b: &mut OrderBrokerSimulator, step: &BarStep<'_>) {
        let view: &OrderBrokerSimulator = b;
        let heard: Vec<String> = step
            .participants()
            .map(|id| {
                let close = step.bar(id).map_or(f64::NAN, |x| x.close);
                format!("{}={close}", OrderBroker::symbol_name(view, id))
            })
            .collect();
        self.log.borrow_mut().push(format!("{} step {} {}", self.name, b.index, heard.join(",")));
    }
}

fn stepper(name: &'static str, log: &Log, hears: bool) -> Stepper {
    Stepper { name, log: Rc::clone(log), hears }
}

#[test]
fn a_plain_run_steps_after_every_symbols_bar_with_each_slots_bar() {
    let bars = two_symbols(6);
    let close = |si: usize, i: usize| bars[si].1[i].close;
    let log = Log::default();
    let mut engine = StrategyEngine::new(
        bars.clone(),
        stepper("s", &log, true),
        StrategyEngineConfig::default(),
    );
    engine.run();
    let heard = log.borrow().clone();
    let mut want = Vec::new();
    for i in 2..6 {
        want.push(format!("s bar A {i}"));
        want.push(format!("s bar B {i}"));
        want.push(format!("s step {i} A={},B={}", close(0, i), close(1, i)));
    }
    assert_eq!(heard, want);

    // one that hears no step is stepped never
    let log = Log::default();
    let mut engine =
        StrategyEngine::new(bars, stepper("s", &log, false), StrategyEngineConfig::default());
    engine.run();
    assert!(log.borrow().iter().all(|line| !line.contains("step")), "{:?}", log.borrow());
}

#[test]
fn a_portfolio_mount_steps_right_after_its_last_slot() {
    let bars = two_symbols(4);
    let close = |si: usize, i: usize| bars[si].1[i].close;
    let log = Log::default();
    let mount = |strategy: Stepper, symbols: &[&str]| StrategyEngineMount {
        strategy: Box::new(strategy),
        symbols: symbols.iter().map(|s| s.to_string()).collect(),
        budget: None,
    };
    // `first` trades A alone, `second` B with A as a leg: the fan-out is A then B (first appearance in mount order)
    let mounts = vec![
        mount(stepper("first", &log, true), &["A"]),
        mount(stepper("second", &log, true), &["B", "A"]),
    ];
    let mut engine =
        StrategyEngine::new_mounted(bars.clone(), mounts, StrategyEngineConfig::default());
    engine.run();
    let heard = log.borrow().clone();
    let mut want = Vec::new();
    for i in 2..4 {
        want.push(format!("first bar A {i}"));
        want.push(format!("second bar A {i}"));
        want.push(format!("first step {i} A={}", close(0, i)));
        want.push(format!("second bar B {i}"));
        want.push(format!("second step {i} B={},A={}", close(1, i), close(0, i)));
    }
    assert_eq!(heard, want);

    // the fan-out's last slot with no step after it still ends the step, and the next step steps `first` again
    let log = Log::default();
    let mounts = vec![
        mount(stepper("first", &log, true), &["A"]),
        mount(stepper("second", &log, false), &["B"]),
    ];
    StrategyEngine::new_mounted(bars.clone(), mounts, StrategyEngineConfig::default()).run();
    let heard = log.borrow().clone();
    let mut want = Vec::new();
    for i in 2..4 {
        want.push(format!("first bar A {i}"));
        want.push(format!("first step {i} A={}", close(0, i)));
        want.push(format!("second bar B {i}"));
    }
    assert_eq!(heard, want);
}
