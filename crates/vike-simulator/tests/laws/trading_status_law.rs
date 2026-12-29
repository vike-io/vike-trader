//! The account's TRADING STATUS as a schedule (decision 0305's backtest half,
//! `StrategyEngineConfig::trading_status`, `crates/vike-simulator/src/engine/sim_broker/trading_status.rs`'s
//! module doc).
//!
//! What each test pins:
//!
//! - a `Halted` point refuses an opening order in the live predicate's words with NO `[risk]` armed, and the
//!   strategy hears `Denied` under its id; a covered reduce passes it; `Reducing` refuses only what opens;
//! - a point takes effect at the first bar that OPENS at or after it, and on the tick lane at the first event at
//!   or after it;
//! - a modify under `Halted` is judged at its new terms and keeps its old ones when refused;
//! - a change into `LinkDeadman` is the link dead-man's trip under every policy: the opening orders cancelled
//!   (heard `Canceled`), the reduce-only stop kept (decision 0343);
//! - `pause` cancels the resting opening orders (heard `Canceled`) and keeps the reduce-only ones; `keep_running`
//!   and a link cause cancel nothing; `stop` cancels, hands `on_stop` once and no hook after it, and does not
//!   resume when the status is `Active` again; what `on_stop` sends opens nothing (refused in the live drain's words)
//!   and a covered exit passes;
//! - a list whose opening entry the policy cancels ends whole and heard, its held OTO child `Canceled` as live
//!   tells a dropped held leg;
//! - a list refused for its shape hears its own `BrokenList` under its ids, never the denial an earlier order
//!   (placed with no label) was heard with under its own;
//! - the strategy hears the start and each change, and a repeated point keeps the `since_ms` it was told;
//! - the status the run starts at is no change the policy answers;
//! - a schedule that never leaves `Active` changes nothing (the empty one is every other suite of this binary).

use vike_marketdata::{Bar, TickQuote};
use vike_model::{
    Fill, NotActivePolicy, OrderBroker, OrderEvent, OrderEventKind, OrderListLeg, OrderPlacement,
    OrderStrategyId, OrderType, Strategy, TimeInForce, TradingState, TradingStatus,
    TradingStatusCause,
};
use vike_simulator::{OrderBrokerSimulator, StrategyEngine, StrategyEngineConfig};

use NotActivePolicy::{KeepRunning, Pause, Stop};
use TradingState::{Active, Halted, Reducing};
use TradingStatusCause::{DrawdownLatch, GatewayLinkDown, LinkDeadman, Operator};
use vike_model::SymbolId;

const SYM: &str = "TEST";

fn bar(ts: i64, o: f64, h: f64, l: f64, c: f64) -> Bar {
    vike_simulator::test_support::bar(ts, o, h, l, c, 100.0)
}

/// Five bars at 1_000 .. 5_000, never below 94: a buy limit or a sell stop at 50 never fills.
fn bars() -> Vec<Bar> {
    vec![
        bar(1_000, 100.0, 101.0, 99.0, 100.0),
        bar(2_000, 100.0, 106.0, 99.0, 105.0),
        bar(3_000, 105.0, 105.0, 94.0, 95.0),
        bar(4_000, 95.0, 100.0, 95.0, 99.0),
        bar(5_000, 99.0, 100.0, 98.0, 99.0),
    ]
}

fn point(at: i64, state: TradingState, cause: TradingStatusCause) -> TradingStatus {
    match state {
        Active => TradingStatus::active(None, at),
        _ => TradingStatus::new(None, state, cause, at).expect("a cause at its step"),
    }
}

/// One scripted verb at one bar index; a label is words for a reader, compared nowhere.
#[derive(Clone)]
enum Act {
    Place(&'static str, i32, f64, OrderPlacement, bool),
    /// Modify the `k`-th order the script placed (`Scripted::placed[k]`) to a new size.
    Modify(usize, f64),
    /// Modify the `k`-th order to `(qty, price, trigger)`.
    ModifyTerms(usize, Option<f64>, Option<f64>, Option<f64>),
    Group(Vec<(&'static str, OrderListLeg)>),
}

fn market(label: &'static str, side: i32, qty: f64) -> Act {
    Act::Place(label, side, qty, OrderPlacement::Market, false)
}

/// Plays its script (and `on_stop`'s acts when it stops); counts the bars and the `on_stop`s it hears and keeps its
/// fills, its order ends and every id its placing verbs returned, in place order (a list's legs in a row).
#[derive(Default)]
struct Scripted {
    script: Vec<(usize, Act)>,
    on_stop: Vec<Act>,
    fills: Vec<Fill>,
    ends: Vec<OrderEvent>,
    placed: Vec<OrderStrategyId>,
    bars: usize,
    stops: usize,
}

fn play(b: &mut OrderBrokerSimulator, placed: &mut Vec<OrderStrategyId>, act: Act) {
    match act {
        Act::Place(label, side, qty, order, reduce_only) => {
            placed.push(OrderBroker::place(b, SymbolId::OWN, label, side, qty, order, reduce_only));
        }
        Act::Modify(k, qty) => OrderBroker::modify(b, placed[k], Some(qty), None, None),
        Act::ModifyTerms(k, qty, price, trigger) => {
            OrderBroker::modify(b, placed[k], qty, price, trigger)
        }
        Act::Group(legs) => placed.extend(OrderBroker::place_group(
            b,
            SymbolId::OWN,
            legs.into_iter().map(|(label, l)| (label.to_string(), l)).collect(),
        )),
    }
}

impl Strategy<OrderBrokerSimulator> for Scripted {
    fn on_bar(&mut self, b: &mut OrderBrokerSimulator, _bar: &Bar) {
        self.bars += 1;
        for (at, act) in self.script.clone() {
            if at == b.index {
                play(b, &mut self.placed, act);
            }
        }
    }
    fn on_fill(&mut self, _b: &mut OrderBrokerSimulator, fill: &Fill) {
        self.fills.push(fill.clone());
    }
    fn on_order_event(&mut self, _b: &mut OrderBrokerSimulator, event: &OrderEvent) {
        self.ends.push(*event);
    }
    fn on_stop(&mut self, b: &mut OrderBrokerSimulator) {
        self.stops += 1;
        for act in self.on_stop.clone() {
            play(b, &mut self.placed, act);
        }
    }
}

fn run(
    script: Vec<(usize, Act)>,
    trading_status: Vec<TradingStatus>,
    not_active_policy: NotActivePolicy,
) -> StrategyEngine<Scripted> {
    let params = StrategyEngineConfig {
        cash: 100_000.0,
        trading_status,
        not_active_policy,
        ..StrategyEngineConfig::default()
    };
    let mut engine = StrategyEngine::new(
        vec![(SYM.into(), bars())],
        Scripted { script, ..Scripted::default() },
        params,
    );
    engine.run();
    engine
}

/// The order id each fill names.
fn ids(fills: &[Fill]) -> Vec<Option<OrderStrategyId>> {
    fills.iter().map(|f| f.order_strategy_id).collect()
}

/// The `k`-th id the script's placing verbs returned.
fn placed(engine: &StrategyEngine<Scripted>, k: usize) -> OrderStrategyId {
    engine.strategy.placed[k]
}

fn reasons(engine: &StrategyEngine<Scripted>) -> Vec<String> {
    engine.core.dropped.iter().map(|d| crate::said(&d.reason)).collect()
}

/// The kind of the first event heard under the order `id`, if any.
fn end_of(engine: &StrategyEngine<Scripted>, id: OrderStrategyId) -> Option<&OrderEventKind> {
    engine.strategy.ends.iter().find(|e| e.order_strategy_id == Some(id)).map(|e| &e.kind)
}

/// With no `[risk]` table (no `RiskGate` armed), a `Halted` point refuses an opening order in the live
/// predicate's words, and the strategy hears `Denied` under its id; the order sent before the point fills.
#[test]
fn a_halted_point_refuses_an_opening_order_with_no_gate_armed() {
    let e = run(
        vec![(0, market("before", 1, 1.0)), (2, market("after", 1, 1.0))],
        vec![point(3_000, Halted, Operator)],
        KeepRunning,
    );
    assert_eq!(ids(&e.strategy.fills), vec![Some(placed(&e, 0))]);
    assert_eq!(reasons(&e), vec!["halted"]);
    assert!(
        matches!(
            end_of(&e, placed(&e, 1)),
            Some(OrderEventKind::Denied { denial: vike_model::RefusalOrderDenial::Halted, .. })
        ),
        "{:?}",
        e.strategy.ends
    );
}

/// `Halted` admits a covered reduce and refuses an add; `Reducing` the same, in its own words.
#[test]
fn a_covered_reduce_passes_and_only_what_opens_is_refused() {
    let script =
        vec![(0, market("long", 1, 2.0)), (2, market("cut", -1, 1.0)), (2, market("add", 1, 1.0))];
    for (state, cause, word) in
        [(Halted, Operator, "halted"), (Reducing, DrawdownLatch, "reduce-only")]
    {
        let e = run(script.clone(), vec![point(3_000, state, cause)], KeepRunning);
        assert_eq!(
            ids(&e.strategy.fills),
            vec![Some(placed(&e, 0)), Some(placed(&e, 1))],
            "{state:?}"
        );
        assert_eq!(reasons(&e), vec![word], "{state:?}");
    }
}

/// A point between two bars takes effect at the first bar that OPENS at or after it: the order of the bar
/// before passes (and, admitted, fills under `keep_running`), the next bar's is refused.
#[test]
fn a_point_takes_effect_at_the_first_bar_that_opens_at_or_after_it() {
    let script = vec![(1, market("a", 1, 1.0)), (2, market("b", 1, 1.0))];
    let e = run(script.clone(), vec![point(2_500, Halted, Operator)], KeepRunning);
    assert_eq!(ids(&e.strategy.fills), vec![Some(placed(&e, 0))]);
    assert_eq!(reasons(&e), vec!["halted"]);
    // under `pause` the admitted market order still working at the point is cancelled before it fills
    let paused = run(script, vec![point(2_500, Halted, Operator)], Pause);
    assert!(paused.strategy.fills.is_empty(), "{:?}", paused.strategy.fills);
    assert!(matches!(end_of(&paused, placed(&paused, 0)), Some(OrderEventKind::Canceled { .. })));
}

/// A modify under `Halted` is judged at its new terms: an opening order raised is refused and keeps its
/// size.
#[test]
fn a_modify_under_halted_is_refused_and_keeps_its_terms() {
    let quote = Act::Place("q", 1, 1.0, OrderPlacement::Limit { price: 50.0 }, false);
    let e = run(
        vec![(0, quote), (2, Act::Modify(0, 3.0))],
        vec![point(3_000, Halted, Operator)],
        KeepRunning,
    );
    let pending = &e.core.symbol[0].pending;
    assert_eq!(pending.iter().map(|o| o.size).collect::<Vec<_>>(), vec![1.0]);
    assert_eq!(reasons(&e), vec!["halted"]);
    // the strategy hears the refused modify, typed, and the order works on (decision 0305)
    assert!(
        matches!(
            end_of(&e, placed(&e, 0)),
            Some(OrderEventKind::ModifyDenied {
                denial: vike_model::RefusalOrderDenial::Halted,
                ..
            })
        ),
        "{:?}",
        e.strategy.ends
    );
}

/// Under `Halted` a modify both the engine and the status refuse (an opening limit raised AND given a trigger it has
/// none of) is answered as live answers it: the engine's refusal first (`modify_at` before `gate_modify`), heard
/// `ModifyRejected`, `dropped` keeping no row, the order its terms.
#[test]
fn under_halted_the_engines_modify_refusal_answers_first() {
    let quote = Act::Place("q", 1, 1.0, OrderPlacement::Limit { price: 50.0 }, false);
    let e = run(
        vec![(0, quote), (2, Act::ModifyTerms(0, Some(3.0), None, Some(45.0)))],
        vec![point(3_000, Halted, Operator)],
        KeepRunning,
    );
    let refusal = vike_execution::execution_engine::RefusalExecutionOrder::TriggerModifyNoTrigger {
        venue: vike_model::Venue::Sim,
    };
    let error = vike_errors::NestedError::new(refusal.error_code());
    assert_eq!(
        end_of(&e, placed(&e, 0)),
        Some(&OrderEventKind::ModifyRejected { error }),
        "{:?}",
        e.strategy.ends
    );
    assert!(reasons(&e).is_empty(), "the engine's refusal writes no row: {:?}", reasons(&e));
    let pending = &e.core.symbol[0].pending;
    assert_eq!(pending.iter().map(|o| o.size).collect::<Vec<_>>(), vec![1.0]);
}

/// Under `Halted` a spot sell RAISED past the long is refused by both the cash law and the status; it is answered as
/// live's `gate_modify` answers it, the cash first: the cash denial, heard and written, the order its terms.
#[test]
fn under_halted_a_spot_sell_raised_past_the_long_hears_the_cash_denial() {
    let exit = Act::Place("exit", -1, 1.0, OrderPlacement::Limit { price: 200.0 }, false);
    let script = vec![(0, market("long", 1, 1.0)), (1, exit), (2, Act::Modify(1, 3.0))];
    let params = StrategyEngineConfig {
        cash: 100_000.0,
        cash_symbols: vec![SYM.to_string()],
        trading_status: vec![point(3_000, Halted, Operator)],
        not_active_policy: KeepRunning,
        ..StrategyEngineConfig::default()
    };
    let mut e = StrategyEngine::new(
        vec![(SYM.into(), bars())],
        Scripted { script, ..Scripted::default() },
        params,
    );
    e.run();
    let cash =
        "a spot account cannot sell more than it holds: it has 1, this sells 3; nothing was sent";
    assert_eq!(reasons(&e), vec![cash], "the cash denial, never `halted`");
    assert!(
        matches!(
            end_of(&e, placed(&e, 1)),
            Some(OrderEventKind::ModifyDenied { denial, .. })
                if *denial != vike_model::RefusalOrderDenial::Halted
        ),
        "{:?}",
        e.strategy.ends
    );
    let pending = &e.core.symbol[0].pending;
    assert_eq!(pending.iter().map(|o| (o.side, o.size)).collect::<Vec<_>>(), vec![(-1, 1.0)]);
}

/// A long, a resting buy limit and a reduce-only stop under it (placed 0, 1 and 2), then a `Halted` point at
/// bar 2.
fn quoting_with_a_stop() -> Vec<(usize, Act)> {
    vec![
        (0, market("long", 1, 1.0)),
        (1, Act::Place("quote", 1, 1.0, OrderPlacement::Limit { price: 50.0 }, false)),
        (1, Act::Place("stop", -1, 1.0, OrderPlacement::Stop { trigger: 50.0 }, true)),
    ]
}

/// `pause` cancels the resting opening order, heard `Canceled` as a paper venue answers the node's cancel (by the user),
/// keeps the reduce-only
/// stop, and the strategy hears every bar; `keep_running` and a link cause cancel nothing.
#[test]
fn pause_cancels_the_opening_orders_and_keeps_the_reduce_only_ones() {
    let e = run(quoting_with_a_stop(), vec![point(3_000, Halted, Operator)], Pause);
    match end_of(&e, placed(&e, 1)) {
        Some(OrderEventKind::Canceled { cause: vike_model::events::CancelCause::User, .. }) => {}
        other => panic!("the quote is cancelled: {other:?}"),
    }
    assert_eq!(end_of(&e, placed(&e, 2)), None, "the reduce-only stop still rests");
    let pending = &e.core.symbol[0].pending;
    assert!(pending.len() == 1 && pending[0].reduce_only, "{pending:?}");
    assert_eq!((e.strategy.bars, e.strategy.stops), (5, 1));
    for (timeline, policy) in [
        (vec![point(3_000, Halted, Operator)], KeepRunning),
        (vec![point(3_000, Halted, GatewayLinkDown)], Pause),
    ] {
        let e = run(quoting_with_a_stop(), timeline, policy);
        assert_eq!(e.core.symbol[0].pending.len(), 2, "{policy:?}: nothing cancelled");
        assert_eq!(end_of(&e, placed(&e, 1)), None, "{policy:?}");
    }
}

/// **A scheduled `LinkDeadman` point is the link dead-man's trip the run has no link for** (decision 0343): at the
/// change into it the opening quote is cancelled, heard `Canceled` by the user as live's trip is heard, and the
/// reduce-only stop keeps resting, by the core's own `vike_risk::PolicyActions::DEAD_MAN_LINK_TRIP`, whatever the
/// policy (which adds no cancel of its own for this cause) and also when the trip follows a link cause, as live's does.
#[test]
fn a_scheduled_link_deadman_point_cancels_the_opening_orders_and_keeps_the_stop() {
    for (timeline, policy) in [
        (vec![point(3_000, Halted, LinkDeadman)], KeepRunning),
        (vec![point(2_500, Halted, GatewayLinkDown), point(3_500, Halted, LinkDeadman)], Pause),
        (vec![point(3_000, Halted, LinkDeadman)], Stop),
    ] {
        let e = run(quoting_with_a_stop(), timeline, policy);
        let pending = &e.core.symbol[0].pending;
        assert!(
            pending.len() == 1 && pending[0].reduce_only,
            "{policy:?}: the stop alone rests: {pending:?}"
        );
        // a strategy the policy stopped hears no order's end
        if matches!(policy, Stop) {
            continue;
        }
        match end_of(&e, placed(&e, 1)) {
            Some(OrderEventKind::Canceled {
                cause: vike_model::events::CancelCause::User, ..
            }) => {}
            other => panic!("{policy:?}: the quote is cancelled: {other:?}"),
        }
        assert_eq!(end_of(&e, placed(&e, 2)), None, "{policy:?}: the reduce-only stop still rests");
    }
}

/// `stop` cancels as `pause` does, then hands the strategy its `on_stop` ONCE and no hook after it, and the
/// status coming back to `Active` does not start it again.
#[test]
fn stop_cancels_hands_on_stop_once_and_no_hook_after() {
    for timeline in [
        vec![point(3_000, Halted, Operator)],
        vec![point(3_000, Halted, Operator), point(4_000, Active, Operator)],
    ] {
        let e = run(quoting_with_a_stop(), timeline, Stop);
        assert_eq!(e.strategy.bars, 2, "bars 0 and 1, stopped at bar 2's open");
        assert_eq!(e.strategy.stops, 1, "once, at the stop, never again at the run's end");
        let pending = &e.core.symbol[0].pending;
        assert!(pending.len() == 1 && pending[0].reduce_only, "{pending:?}");
    }
}

/// The status the run starts at (a point at or before its first bar) is no change: `stop` does not stop the
/// strategy, which hears every bar while its orders are refused.
#[test]
fn the_status_the_run_starts_at_is_no_change_the_policy_answers() {
    let e = run(vec![(0, market("b", 1, 1.0))], vec![point(0, Halted, Operator)], Stop);
    assert_eq!((e.strategy.bars, e.strategy.stops), (5, 1));
    assert!(e.strategy.fills.is_empty());
    assert_eq!(reasons(&e), vec!["halted"]);
}

/// A schedule that never leaves `Active` changes nothing: the same fills, ends, drops and curve as none.
#[test]
fn a_schedule_that_never_leaves_active_changes_nothing() {
    let none = run(quoting_with_a_stop(), Vec::new(), Pause);
    let active = run(quoting_with_a_stop(), vec![point(3_000, Active, Operator)], Stop);
    assert_eq!(none.strategy.fills, active.strategy.fills);
    assert_eq!(none.strategy.ends, active.strategy.ends);
    assert_eq!(none.core.dropped, active.core.dropped);
    assert_eq!(
        (none.strategy.bars, none.strategy.stops),
        (active.strategy.bars, active.strategy.stops)
    );
    assert_eq!(none.core.equity_now().to_bits(), active.core.equity_now().to_bits());
}

/// Places a buy limit at 50, labelled `label`, on the quote at each listed time.
struct OnQuotes(Vec<(i64, &'static str)>);

impl Strategy<OrderBrokerSimulator> for OnQuotes {
    fn on_tick_quote(&mut self, b: &mut OrderBrokerSimulator, _q: &TickQuote) {
        for &(ts, label) in &self.0 {
            if ts == b.now {
                OrderBroker::place(
                    b,
                    SymbolId::OWN,
                    label,
                    1,
                    1.0,
                    OrderPlacement::Limit { price: 50.0 },
                    false,
                );
            }
        }
    }
}

/// On the tick lane a point takes effect at the first event at or after it: the buy before it rests, the
/// one after it is refused.
#[test]
fn on_the_tick_lane_a_point_takes_effect_at_the_first_event_at_or_after_it() {
    let q = |ts| vike_simulator::test_support::quote(SYM, ts, 100.0, 100.02, 100.0, 100.0);
    let params = StrategyEngineConfig {
        cash: 100_000.0,
        trading_status: vec![point(1_025, Halted, Operator)],
        not_active_policy: KeepRunning,
        ..StrategyEngineConfig::default()
    };
    let strategy = OnQuotes(vec![(1_020, "before"), (1_030, "after")]);
    let mut e = StrategyEngine::new(vec![(SYM.into(), Vec::new())], strategy, params);
    e.run_ticks(&[(SYM.to_string(), vec![q(1_000), q(1_020), q(1_030), q(1_040)])]);
    assert_eq!(e.core.symbol[0].pending.len(), 1, "the buy before the point rests");
    let dropped: Vec<String> = e.core.dropped.iter().map(|d| crate::said(&d.reason)).collect();
    assert_eq!(dropped, vec!["halted"]);
}

/// One leg of an order list: `side` · 1 of `order_type` at `price` / `trigger`, armed by `parent`'s fill.
fn leg(
    side: i32,
    order_type: OrderType,
    (price, trigger): (Option<f64>, Option<f64>),
    parent: Option<usize>,
    reduce_only: bool,
) -> OrderListLeg {
    OrderListLeg {
        side,
        qty: 1.0,
        order_type,
        price,
        trigger_price: trigger,
        trail: None,
        reduce_only,
        time_in_force: TimeInForce::Gtc,
        parent,
        contingency: None,
        linked: Vec::new(),
        order_client_id: None,
    }
}

/// An order list whose opening entry `pause` cancels ends WHOLE and heard: the entry `Canceled` by the user (as a
/// paper venue answers the node's cancel), and its held OTO exit, which never rested, `Canceled` too, as the live core tells a dropped
/// held leg (decision 0303: nothing vanishes silently). Nothing of the list is left on the book.
#[test]
fn a_held_child_of_an_entry_the_policy_cancels_is_told_canceled() {
    let entry = leg(1, OrderType::Limit, (Some(50.0), None), None, false);
    let exit = leg(-1, OrderType::Stop, (None, Some(40.0)), Some(0), true);
    let list = Act::Group(vec![("entry", entry), ("exit", exit)]);
    let e = run(vec![(0, list)], vec![point(3_000, Halted, Operator)], Pause);
    match end_of(&e, placed(&e, 0)) {
        Some(OrderEventKind::Canceled { cause: vike_model::events::CancelCause::User, .. }) => {}
        other => panic!("the entry is cancelled: {other:?}"),
    }
    assert!(
        matches!(end_of(&e, placed(&e, 1)), Some(OrderEventKind::Canceled { .. })),
        "the held exit is told it ended: {:?}",
        e.strategy.ends
    );
    assert!(e.core.symbol[0].pending.is_empty(), "{:?}", e.core.symbol[0].pending);
}

/// **A list refused for its shape is heard `Denied { BrokenList }`, never another order's denial**: the buy
/// (placed with no label) a `Halted` point refuses is heard `Denied { Halted }` under its own id, and the one-leg
/// list placed once the status is `Active` again names its own refusal under its leg's id, as live's does.
#[test]
fn a_list_refused_for_its_shape_never_reports_an_earlier_orders_denial() {
    let solo = leg(1, OrderType::Limit, (Some(50.0), None), None, false);
    let script = vec![(2, market("", 1, 1.0)), (3, Act::Group(vec![("solo", solo)]))];
    let schedule = vec![point(2_500, Halted, Operator), point(3_500, Active, Operator)];
    let e = run(script, schedule, KeepRunning);
    assert_eq!(reasons(&e), vec!["halted", "an order list needs two legs or more, it has 1"]);
    assert!(
        matches!(
            end_of(&e, placed(&e, 0)),
            Some(OrderEventKind::Denied { denial: vike_model::RefusalOrderDenial::Halted, .. })
        ),
        "{:?}",
        e.strategy.ends
    );
    assert!(
        matches!(
            end_of(&e, placed(&e, 1)),
            Some(OrderEventKind::Denied { denial: vike_model::RefusalOrderDenial::BrokenList, .. })
        ),
        "{:?}",
        e.strategy.ends
    );
}

/// **What `on_stop` sends opens nothing, and a covered exit passes** (decision 0305): the rule live's drain keeps for
/// a stopped mount (`vike-core`'s `on_stops_orders_open_nothing_and_a_covered_exit_passes`). A long of 1, then a
/// `Halted` point under `stop`: the opening buy `on_stop` places is refused in the live drain's words, and its
/// covered reduce-only exit closes the long.
#[test]
fn on_stops_orders_open_nothing_and_a_covered_exit_passes() {
    let params = StrategyEngineConfig {
        cash: 100_000.0,
        trading_status: vec![point(3_000, Halted, Operator)],
        not_active_policy: Stop,
        ..StrategyEngineConfig::default()
    };
    let strategy = Scripted {
        script: vec![(0, market("long", 1, 1.0))],
        on_stop: vec![
            Act::Place("more", 1, 1.0, OrderPlacement::Limit { price: 50.0 }, false),
            Act::Place("exit", -1, 1.0, OrderPlacement::Market, true),
        ],
        ..Scripted::default()
    };
    let mut engine = StrategyEngine::new(vec![(SYM.into(), bars())], strategy, params);
    let record = engine.run();
    assert_eq!(engine.strategy.stops, 1, "on_stop once");
    let refused = reasons(&engine);
    assert!(
        refused.contains(&vike_risk::RefusalExecutionRisk::MountStopped.to_string()),
        "the opening buy is refused in the stopped mount's words: {refused:?}"
    );
    assert_eq!(record.trades.len(), 1, "the covered exit closed the long: {:?}", record.trades);
}

/// Hears every status it is told, with whether the read inside the hook agreed, and reads the status's
/// `since_ms` on every bar.
#[derive(Default)]
struct Listener {
    heard: Vec<(TradingState, bool)>,
    since_read: Vec<i64>,
}

impl Strategy<OrderBrokerSimulator> for Listener {
    fn on_bar(&mut self, b: &mut OrderBrokerSimulator, _bar: &Bar) {
        self.since_read.push(OrderBroker::trading_status(b, None).since_ms());
    }
    fn on_trading_status(&mut self, b: &mut OrderBrokerSimulator, status: &TradingStatus) {
        self.heard.push((status.state(), OrderBroker::trading_status(b, None) == *status));
    }
}

/// The strategy HEARS the schedule the run applies (decision 0305): the start once after `on_start`, then
/// each change in order, the read inside the hook answering what it heard; a point that changes nothing is
/// told nothing, and the status keeps the `since_ms` it was told (live's refresh keeps it), so a bar after
/// the repeated point reads `Halted` since 2 500, never since 3 500.
#[test]
fn the_strategy_hears_the_start_and_each_change_and_reads_it() {
    let params = StrategyEngineConfig {
        cash: 100_000.0,
        trading_status: vec![
            point(2_500, Halted, Operator),
            point(3_500, Halted, Operator),
            point(4_500, Active, Operator),
        ],
        not_active_policy: KeepRunning,
        ..StrategyEngineConfig::default()
    };
    let mut e = StrategyEngine::new(vec![(SYM.into(), bars())], Listener::default(), params);
    e.run();
    assert_eq!(e.strategy.heard, vec![(Active, true), (Halted, true), (Active, true)]);
    assert_eq!(e.strategy.since_read, vec![0, 0, 2_500, 2_500, 4_500]);
}
