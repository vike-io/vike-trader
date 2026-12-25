//! **A restored `vike_tactics::RuleRun` book hears that its order ended after the last save, before the old process
//! stopped, from the modify the core refuses** (`vike_model::StrategyHears::ORDER_ENDS` carries a modify our gate
//! refused, `crates/vike-core/src/runtime/strategy_drive/order_events.rs`'s `keep_order_ends`): a run hears no order
//! update, so its core keeps only the events heard with the ends, and the drain's `NoSuchOrder` is one of them. The
//! history stepper takes no state directory, so the test saves and loads the book as the core's state path does: the
//! save after a bar (`vike_model::Strategy::save_state`), the load before the mount
//! (`vike_model::Strategy::load_state`).

use super::*;
use vike_model::{OrderBroker, OrderEventKind, RefusalOrderDenial, StrategyState};

/// Rests a buy limit at `95 + k` on the `k`-th bar: placed on its first bar, moved (a modify) on every later one.
struct RestBelow;

impl vike_tactics::Rule for RestBelow {
    fn defaults(&self) -> vike_tactics::RuleDefaults {
        vike_tactics::RuleDefaults::PLAIN
    }

    fn on_bar(&mut self, s: &mut vike_tactics::Tactics<'_>, bar: &Bar) {
        let k = (bar.timestamp - START) / HOUR;
        s.entry(vike_model::OrderSide::Long).limit(95.0 + k as f64);
    }
}

/// The run, its book saved after every bar into `saved`, and every order event it hears recorded in `heard`.
struct Saving {
    run: vike_tactics::RuleRun<RestBelow>,
    saved: Arc<std::sync::Mutex<Option<StrategyState>>>,
    heard: Arc<std::sync::Mutex<Vec<OrderEventKind>>>,
}

impl<B: OrderBroker> Strategy<B> for Saving {
    fn hears(&self) -> vike_model::StrategyHears {
        Strategy::<B>::hears(&self.run)
    }
    fn on_bar(&mut self, broker: &mut B, bar: &Bar) {
        Strategy::<B>::on_bar(&mut self.run, broker, bar);
        *self.saved.lock().expect("saved") = Strategy::<B>::save_state(&self.run);
    }
    fn on_fill(&mut self, broker: &mut B, fill: &vike_model::Fill) {
        Strategy::<B>::on_fill(&mut self.run, broker, fill);
    }
    fn on_order_event(&mut self, broker: &mut B, event: &vike_model::OrderEvent) {
        self.heard.lock().expect("heard").push(event.kind);
        Strategy::<B>::on_order_event(&mut self.run, broker, event);
    }
}

/// What one node's life left: the order events its run heard, the book it saved last, and each order of the engine's
/// registry (its limit, its status).
struct Node {
    heard: Vec<OrderEventKind>,
    saved: StrategyState,
    orders: Vec<(Option<f64>, vike_model::OrderStatus)>,
}

/// One node's life on a fresh paper engine: a run loaded from `restored` (none: a first start) steps bars `bars`.
fn node(restored: Option<&StrategyState>, bars: std::ops::Range<i64>) -> Node {
    let mut run = vike_tactics::RuleRun::new(RestBelow, vike_marketdata::Symbol::new("BTCUSDT"))
        .trade_size(vike_model::order_units(1.0));
    if let Some(state) = restored {
        Strategy::<LiveBroker<'_>>::load_state(&mut run, state).expect("the book loads");
    }
    let saved: Arc<std::sync::Mutex<Option<StrategyState>>> = Arc::default();
    let heard: Arc<std::sync::Mutex<Vec<OrderEventKind>>> = Arc::default();
    let saving = Saving { run, saved: Arc::clone(&saved), heard: Arc::clone(&heard) };
    let config = CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(mount_of(Venue::Sim, "BTCUSDT", "1h", Box::new(saving))),
        ..CoreConfig::default()
    };
    let mut stepper =
        CoreStepper::new(paper_engine(), Vec::new(), config, START + bars.start * HOUR);
    for k in bars {
        stepper.at(START + (k + 1) * HOUR);
        stepper.send(bar_close(k));
        stepper.boundary();
    }
    // what is still due (the paper's answers among it) is folded, so every event of the run had its chance to be heard
    while let Some(due) = stepper.next_deadline().filter(|&due| due < i64::MAX) {
        stepper.at(due);
        stepper.boundary();
    }
    assert_eq!(stepper.fault(), None, "the stepped core faulted");
    let orders =
        stepper.engine(0).registry.iter().map(|(_, o)| (o.request.price, o.status)).collect();
    drop(stepper);
    let heard = Arc::into_inner(heard).expect("the core is dropped").into_inner().expect("heard");
    let saved = Arc::into_inner(saved).expect("the core is dropped").into_inner().expect("saved");
    Node { heard, saved: saved.expect("a run always saves its book"), orders }
}

/// Saved with its limit resting, the order then gone (the restarted node's engine holds none of it, as a boot restores
/// only the orders still working), restarted from that save: the run's modify of the restored order is refused
/// `NoSuchOrder` by the drain, reaches the run as its one event (the paper's `Accepted` of the new limit is not heard),
/// ends the order on its book, and the next bar places the limit again. Unheard, the book would modify the gone order
/// on every bar and never place it.
#[test]
fn a_restored_order_that_ended_is_placed_again_after_its_modify_is_refused() {
    use vike_model::OrderStatus::Accepted;
    let first = node(None, 0..1);
    assert_eq!(first.orders, [(Some(95.0), Accepted)], "the first node's limit, accepted");
    assert!(first.heard.is_empty(), "an ends-only run hears no Accepted: {:?}", first.heard);

    let Node { heard, orders, .. } = node(Some(&first.saved), 1..3);
    assert!(
        matches!(
            heard.as_slice(),
            [OrderEventKind::ModifyDenied { denial: RefusalOrderDenial::NoSuchOrder, .. }]
        ),
        "the refused modify, heard with the ends, and nothing else: {heard:?}"
    );
    // one order: the modify reached no venue, and the limit placed again was accepted, unheard
    assert_eq!(orders, [(Some(97.0), Accepted)], "the limit is placed again on the next bar");
}
