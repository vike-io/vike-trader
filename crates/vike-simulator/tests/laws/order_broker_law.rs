//! `vike_model::OrderBroker` on `OrderBrokerSimulator` (decision 0269's first wave): every kind placed on the mounted
//! symbol (`""`), a group's legs too, and an order on the symbol it names (decision 0277); every order modified and
//! cancelled by the ID its placing verb returned (decision 0313), its label words for people that nothing reads.
//!
//! What each test pins:
//!
//! - a seam order of each kind fills EXACTLY as its inherent twin does, and its fill names its id where the twin's
//!   names none; an order placed with no label is the same order as one placed with a label (ONE lane, decision
//!   0313's В3): the same fills under the same ids, the same events, heard; a kind the old untagged lane refused
//!   now trades; a pegged order and an iceberg take the emulation law whatever their label;
//! - a modify by id moves a stop's trigger, a stop-limit's trigger and limit, and a size, as if the order
//!   had been placed so; a cancel by id pulls it; a modify of an id naming no order (never placed, or ended) is
//!   heard `ModifyDenied` (`NoSuchOrder`), as live's drain answers it, and a cancel of one is nothing;
//! - a group's legs take one id each, in a row: an OCO pair's fill names its leg, and a cancel by id reaches one
//!   leg and leaves the other resting;
//! - reduce-only is refused on a flat book in the core's words and capped to the position;
//! - two places get two ids and neither orphans the other, a list leg's included (spec finding F2);
//! - the average-price read is the position's, `0.0` flat;
//! - a modify and a cancel by id take the inherent order's paths (decision 0269's W3c): under the
//!   opt-in latency gate each waits in flight, a cancel landing too late as its inherent twin's does and
//!   a modify reaching an order still in flight; under the opt-in queue model a modify up goes to the
//!   back of the queue, its id following it, and a modify down keeps its place; a spot sell raised past the
//!   holding is refused and keeps its terms, and one placed past it is refused, each heard with the live
//!   engine's error, figures and all;
//! - a trailing leg of a group fills as the trailing order placed alone, cancels its OCO sibling, and
//!   as an OTO child waits for its entry's fill;
//! - the pre-trade gate judges a modify as live's `gate_modify` does (`RiskGate::check_modify`), by id
//!   at once, in flight under the latency gate, under the queue model, and on a quote: one
//!   raised past a ceiling is refused and keeps its terms (heard with the live engine's error), one
//!   within it and one down pass, the modified order is not counted twice against buying power, and a
//!   run with no ceiling is unchanged.

use vike_execution::execution_engine::RefusalExecutionOrder;
use vike_fills::latency::LatencyModelKind;
use vike_fills::queue_model::QueueModelKind;
use vike_marketdata::{Bar, L2Book, L2BookLevel, TickQuote, TickTrade};
use vike_model::SymbolId;
use vike_model::{
    ContingencyType, Fill, OrderBroker, OrderEvent, OrderEventKind, OrderListLeg, OrderPlacement,
    OrderStrategyId, OrderType, RiskLimits, Strategy, TimeInForce,
};
use vike_simulator::{OrderBrokerSimulator, StrategyEngine, StrategyEngineConfig, TickEvent};

const SYM: &str = "TEST";
/// The live core's words for a reduce-only order that meets no position on its side.
const REFUSED: &str = "reduce-only: there is no position on its side to reduce";

/// The id `n`: the n-th order a run's strategy places (decision 0313).
fn id(n: u64) -> OrderStrategyId {
    OrderStrategyId::new(n).expect("an id is never zero")
}

fn bar(ts: i64, o: f64, h: f64, l: f64, c: f64) -> Bar {
    vike_simulator::test_support::bar(ts, o, h, l, c, 100.0)
}

/// Bar 1 crosses 105 upward, bar 2 falls through 95, bar 3 comes back to 100.
fn bars() -> Vec<Bar> {
    vec![
        bar(1_000, 100.0, 101.0, 99.0, 100.0),
        bar(2_000, 100.0, 106.0, 99.0, 105.0),
        bar(3_000, 105.0, 105.0, 94.0, 95.0),
        bar(4_000, 95.0, 100.0, 95.0, 99.0),
        bar(5_000, 99.0, 100.0, 98.0, 99.0),
    ]
}

/// An order placed by its inherent verb (no id).
type Verb = fn(&mut OrderBrokerSimulator);

/// One scripted action at one bar index. Each placed order goes by a NAME of the script's own, which the
/// script maps to the id its place returned (the test's bookkeeping; the broker reads no label).
#[derive(Clone)]
enum Act {
    /// `(name, label, side, qty, order, reduce_only)`
    Place(&'static str, &'static str, i32, f64, OrderPlacement, bool),
    Group(Vec<(&'static str, OrderListLeg)>),
    Modify(&'static str, Option<f64>, Option<f64>, Option<f64>),
    Cancel(&'static str),
    /// an order by its inherent verb
    Twin(Verb),
}

/// Plays `script` (bar index, action) in order; collects fills, order events and the average-price
/// read per bar, and each named order's id.
struct Scripted {
    script: Vec<(usize, Act)>,
    fills: Vec<Fill>,
    avg: Vec<f64>,
    ends: Vec<OrderEvent>,
    ids: Vec<(&'static str, OrderStrategyId)>,
}

/// The id a name of the script never placed answers to: one no run here mints.
const NEVER_PLACED: u64 = 999;

impl Scripted {
    /// The id the script's order `name` was placed under, or [`NEVER_PLACED`]'s.
    fn id_of(&self, name: &str) -> OrderStrategyId {
        self.ids.iter().find(|(n, _)| *n == name).map_or(id(NEVER_PLACED), |&(_, id)| id)
    }

    /// The script's name of the order `id` names, `None` for a fill or an event naming none of its orders.
    fn name_of(&self, id: Option<OrderStrategyId>) -> Option<&'static str> {
        self.ids.iter().find(|(_, i)| Some(*i) == id).map(|&(n, _)| n)
    }

    /// Each fill's order, by the script's name.
    fn names(&self) -> Vec<Option<&'static str>> {
        self.fills.iter().map(|f| self.name_of(f.order_strategy_id)).collect()
    }
}

impl Strategy<OrderBrokerSimulator> for Scripted {
    fn on_bar(&mut self, b: &mut OrderBrokerSimulator, _bar: &Bar) {
        self.avg.push(OrderBroker::average_price(b, SymbolId::OWN));
        for (at, act) in self.script.clone() {
            if at != b.index {
                continue;
            }
            match act {
                Act::Place(name, label, side, qty, order, reduce) => {
                    let placed =
                        OrderBroker::place(b, SymbolId::OWN, label, side, qty, order, reduce);
                    self.ids.push((name, placed));
                }
                Act::Group(legs) => {
                    let names: Vec<&'static str> = legs.iter().map(|(n, _)| *n).collect();
                    let legs = legs.into_iter().map(|(n, l)| (n.to_string(), l)).collect();
                    let placed = OrderBroker::place_group(b, SymbolId::OWN, legs);
                    self.ids.extend(names.into_iter().zip(placed));
                }
                Act::Modify(name, qty, price, trigger) => {
                    OrderBroker::modify(b, self.id_of(name), qty, price, trigger)
                }
                Act::Cancel(name) => OrderBroker::cancel(b, self.id_of(name)),
                Act::Twin(verb) => verb(b),
            }
        }
    }
    fn on_fill(&mut self, _b: &mut OrderBrokerSimulator, fill: &Fill) {
        self.fills.push(fill.clone());
    }
    fn on_order_event(&mut self, _b: &mut OrderBrokerSimulator, event: &OrderEvent) {
        self.ends.push(*event);
    }
}

fn run(script: Vec<(usize, Act)>) -> StrategyEngine<Scripted> {
    run_with(script, StrategyEngineConfig { cash: 100_000.0, ..StrategyEngineConfig::default() })
}

fn run_with(script: Vec<(usize, Act)>, params: StrategyEngineConfig) -> StrategyEngine<Scripted> {
    let mut engine = StrategyEngine::new(
        vec![(SYM.into(), bars())],
        Scripted { script, fills: Vec::new(), avg: Vec::new(), ends: Vec::new(), ids: Vec::new() },
        params,
    );
    engine.run();
    engine
}

/// The fills with their ids taken off, to compare a seam run with its inherent twin's.
fn unnamed(fills: &[Fill]) -> Vec<Fill> {
    fills
        .iter()
        .map(|f| Fill { order_strategy_id: None, rebalance_strategy_id: None, ..f.clone() })
        .collect()
}

fn ids(fills: &[Fill]) -> Vec<Option<OrderStrategyId>> {
    fills.iter().map(|f| f.order_strategy_id).collect()
}

#[test]
fn a_seam_order_fills_as_its_inherent_twin_and_its_fill_names_its_id() {
    let cases: [(OrderPlacement, Verb); 6] = [
        (OrderPlacement::Market, |b| b.submit(SYM, 1, 1.0, 0.0, true, None)),
        (OrderPlacement::Limit { price: 95.0 }, |b| {
            OrderBrokerSimulator::submit_limit(b, SYM, 1, 1.0, 95.0, 0.0, true, None)
        }),
        (OrderPlacement::Stop { trigger: 105.0 }, |b| b.submit_stop(SYM, 1, 1.0, 105.0, 0.0, true)),
        (OrderPlacement::StopLimit { trigger: 105.0, limit: 106.0 }, |b| {
            b.submit_stop_limit(SYM, 1, 1.0, 105.0, 106.0, 0.0, true)
        }),
        (OrderPlacement::TakeProfit { trigger: 95.0, limit: None }, |b| {
            b.submit_take_profit(SYM, 1, 1.0, 95.0, None, 0.0, true)
        }),
        (OrderPlacement::Trailing { trail: 2.0, activation: Some(98.0) }, |b| {
            b.submit_trailing_activated(SYM, 1, 1.0, 2.0, 98.0, 0.0, true)
        }),
    ];
    for (order, twin) in cases {
        let seam = run(vec![(0, Act::Place("e", "e", 1, 1.0, order, false))]);
        let plain = run(vec![(0, Act::Twin(twin))]);
        assert!(!plain.strategy.fills.is_empty(), "{order:?}: the twin fills on this tape");
        assert_eq!(
            unnamed(&seam.strategy.fills),
            plain.strategy.fills,
            "{order:?}: the same fills as the twin"
        );
        assert!(ids(&seam.strategy.fills).iter().all(|i| *i == Some(id(1))), "{order:?}");
        assert!(ids(&plain.strategy.fills).iter().all(Option::is_none), "{order:?}");
    }
}

/// **ONE lane** (decision 0313's В3): an order placed with no label (`""`) is the same order as one placed with a
/// label: the same fills under the same id, the same refusals, and it is HEARD, its end under its id as any seam
/// order's (the strategy hears order events by its declaration, never by the order). A kind the old untagged lane
/// had no lane for (a trailing stop) trades.
#[test]
fn an_order_with_no_label_fills_as_its_labelled_twin_and_is_heard() {
    let buy: Verb = |b| b.submit(SYM, 1, 1.0, 0.0, true, None);
    let cases: [(OrderPlacement, bool); 6] = [
        (OrderPlacement::Market, false),
        (OrderPlacement::Limit { price: 101.0 }, false),
        (OrderPlacement::Stop { trigger: 95.0 }, true),
        (OrderPlacement::StopLimit { trigger: 95.0, limit: 94.5 }, false),
        (OrderPlacement::TakeProfit { trigger: 105.0, limit: None }, false),
        (OrderPlacement::Trailing { trail: 2.0, activation: None }, true),
    ];
    for (order, reduce) in cases {
        // long 1 from bar 1's open (an inherent order: no id), then the exit at bar 1
        let unlabelled =
            run(vec![(0, Act::Twin(buy)), (1, Act::Place("x", "", -1, 1.0, order, reduce))]);
        let labelled =
            run(vec![(0, Act::Twin(buy)), (1, Act::Place("x", "exit", -1, 1.0, order, reduce))]);
        let (u, l) = (&unlabelled.strategy, &labelled.strategy);
        assert_eq!(u.fills.len(), 2, "{order:?}: the exit fills on this tape: {:?}", u.fills);
        assert_eq!(u.fills, l.fills, "{order:?}: the same fills, under the same id");
        assert_eq!(ids(&u.fills), vec![None, Some(id(1))], "{order:?}: the exit names its id");
        assert_eq!(u.ends, l.ends, "{order:?}: the same events");
        let ended: Vec<_> =
            u.ends.iter().map(|e| (e.order_strategy_id, e.kind.is_terminal())).collect();
        assert_eq!(ended, vec![(Some(id(1)), true)], "{order:?}: heard, its end under its id");
        assert_eq!(unlabelled.core.dropped, labelled.core.dropped, "{order:?}");
        assert!(
            unlabelled.core.dropped.is_empty(),
            "{order:?}: no kind is refused, for its label or anything else: {:?}",
            unlabelled.core.dropped
        );
    }
}

/// A pegged order and an iceberg take the ONE emulation law (decision 0275) on a venue that holds neither
/// (bybit), whatever their label: the same fills, under the parent's id, and the same refusals. A seam cancel
/// ends the parent by its owner: the chase a bar run would end in the law's words ends with none.
#[test]
fn a_peg_and_an_iceberg_take_the_emulation_law_whatever_their_label() {
    let on_bybit = |script| {
        let p = StrategyEngineConfig {
            cash: 100_000.0,
            default_venue: Some("bybit".to_string()),
            ..StrategyEngineConfig::default()
        };
        run_with(script, p)
    };
    let peg = vike_model::OrderPeg { anchor: vike_model::OrderPegAnchor::Best, offset: 0.0 };
    let cases =
        [OrderPlacement::Iceberg { price: 95.0, display: 0.5 }, OrderPlacement::Pegged { peg }];
    for order in cases {
        let labelled = on_bybit(vec![(0, Act::Place("e", "e", 1, 1.0, order, false))]);
        let unlabelled = on_bybit(vec![(0, Act::Place("e", "", 1, 1.0, order, false))]);
        assert_eq!(labelled.strategy.fills, unlabelled.strategy.fills, "{order:?}: the same fills");
        assert_eq!(labelled.core.dropped, unlabelled.core.dropped, "{order:?}: the same refusals");
        assert_eq!(labelled.strategy.ends, unlabelled.strategy.ends, "{order:?}: the same events");
    }
    let iceberg = OrderPlacement::Iceberg { price: 95.0, display: 0.5 };
    let sliced = on_bybit(vec![(0, Act::Place("e", "e", 1, 1.0, iceberg, false))]);
    assert!(!sliced.strategy.fills.is_empty(), "the iceberg's slices fill on this tape");
    assert!(
        sliced.strategy.fills.iter().all(|f| f.size <= 0.5 && f.order_strategy_id == Some(id(1))),
        "every slice names the parent's id: {:?}",
        sliced.strategy.fills
    );
    let chase = OrderPlacement::Pegged { peg };
    let kept = on_bybit(vec![(0, Act::Place("e", "e", 1, 1.0, chase, false))]);
    let pulled =
        on_bybit(vec![(0, Act::Place("e", "e", 1, 1.0, chase, false)), (0, Act::Cancel("e"))]);
    assert!(!kept.core.dropped.is_empty(), "a bar run ends the chase in the law's words");
    assert!(pulled.core.dropped.is_empty(), "cancelled by its owner: {:?}", pulled.core.dropped);
}

/// **A modify of an id naming no order is heard `ModifyDenied`, `NoSuchOrder`, under that id**, in the words live's
/// drain answers it (`crates/vike-core/src/runtime/tests/apply/modify.rs`'s
/// `a_strategy_modify_naming_no_order_is_heard_modify_denied_no_such_order`; decisions 0303 and 0305 verdict 7):
/// an id never placed, and the id of an order that ended (cancelled here). No order was dropped, so `dropped` keeps
/// no row; an order beside it is untouched.
#[test]
fn a_modify_of_an_id_naming_no_order_is_heard_denied() {
    let stop = |trigger| OrderPlacement::Stop { trigger };
    let e = run(vec![
        (0, Act::Place("s", "s", 1, 1.0, stop(110.0), false)),
        (0, Act::Place("t", "t", 1, 1.0, stop(111.0), false)),
        (0, Act::Modify("ghost", Some(2.0), None, None)),
        (0, Act::Cancel("t")),
        (1, Act::Modify("t", Some(2.0), None, None)),
    ]);
    let denial = vike_model::RefusalOrderDenial::NoSuchOrder;
    let kind = OrderEventKind::ModifyDenied {
        error: vike_errors::NestedError::new(denial.error_code()),
        denial,
    };
    let denied: Vec<Option<OrderStrategyId>> = e
        .strategy
        .ends
        .iter()
        .filter(|ev| ev.kind == kind)
        .map(|ev| ev.order_strategy_id)
        .collect();
    assert_eq!(denied, vec![Some(id(NEVER_PLACED)), Some(id(2))], "{:?}", e.strategy.ends);
    assert!(e.core.dropped.is_empty(), "{:?}", e.core.dropped);
    let resting: Vec<f64> = e.core.symbol[0].pending.iter().map(|o| o.size).collect();
    assert_eq!(resting, vec![1.0], "the stop beside it rests as placed");
}

#[test]
fn a_modify_by_id_is_the_order_placed_so_and_a_cancel_pulls_it() {
    let stop = |trigger| OrderPlacement::Stop { trigger };
    // a stop at 110 never fires on this tape; modified to 105 and to a size of 2 it fills as one placed so
    let modified = run(vec![
        (0, Act::Place("s", "s", 1, 1.0, stop(110.0), false)),
        (0, Act::Modify("s", Some(2.0), None, Some(105.0))),
    ]);
    let placed = run(vec![(0, Act::Place("s", "s", 1, 2.0, stop(105.0), false))]);
    assert!(!placed.strategy.fills.is_empty());
    assert_eq!(modified.strategy.fills, placed.strategy.fills);

    // a stop's one price is its trigger: a modify naming only a price moves it too
    let by_price = run(vec![
        (0, Act::Place("s", "s", 1, 2.0, stop(110.0), false)),
        (0, Act::Modify("s", None, Some(105.0), None)),
    ]);
    assert_eq!(by_price.strategy.fills, placed.strategy.fills);

    // a stop-limit takes a new trigger and a new limit
    let sl = |trigger, limit| OrderPlacement::StopLimit { trigger, limit };
    let modified = run(vec![
        (0, Act::Place("x", "x", 1, 1.0, sl(110.0, 111.0), false)),
        (0, Act::Modify("x", None, Some(106.0), Some(105.0))),
    ]);
    let placed = run(vec![(0, Act::Place("x", "x", 1, 1.0, sl(105.0, 106.0), false))]);
    assert!(!placed.strategy.fills.is_empty());
    assert_eq!(modified.strategy.fills, placed.strategy.fills);

    let cancelled =
        run(vec![(0, Act::Place("s", "s", 1, 1.0, stop(105.0), false)), (0, Act::Cancel("s"))]);
    assert!(cancelled.strategy.fills.is_empty(), "{:?}", cancelled.strategy.fills);
    assert!(cancelled.core.symbol[0].pending.is_empty());
    // an unknown id reaches no order: a cancel is nothing, a modify is heard refused
    let unknown = run(vec![
        (0, Act::Place("s", "s", 1, 1.0, stop(105.0), false)),
        (0, Act::Cancel("other")),
        (0, Act::Modify("other", Some(9.0), None, Some(200.0))),
    ]);
    assert_eq!(unknown.strategy.fills, placed_stop_105().strategy.fills);
}

/// **A modify meets the engine's own refusals, live's ONE law** (`vike_execution::execution_engine`'s
/// `modify_prices_admitted`): a new price on a market-if-touched, a price or a trigger on a trailing stop, a trigger
/// on a limit (alone or beside a new price) and on a stop-limit that fired are each heard `ModifyRejected` under the
/// order's id with live's error, and the order keeps its terms: the take-profit sells at its trigger's gap, the limit
/// never reaches 96, the fired stop-limit fills at its own 98. `dropped` keeps no row. A size-only modify of the
/// trailing stop passes.
#[test]
fn a_modify_the_engine_refuses_is_heard_rejected_and_keeps_its_terms() {
    let venue = vike_model::Venue::Sim;
    let rejected = |refusal: RefusalExecutionOrder| OrderEventKind::ModifyRejected {
        error: vike_errors::NestedError::new(refusal.error_code()),
    };
    let long: Verb = |b| b.submit(SYM, 1, 1.0, 0.0, true, None);
    let exit_after_long = |order, modify: Act| {
        run(vec![
            (0, Act::Twin(long)),
            (1, Act::Place("x", "x", -1, 1.0, order, true)),
            (1, modify),
        ])
    };
    let mit = OrderPlacement::TakeProfit { trigger: 104.0, limit: None };
    let trail = OrderPlacement::Trailing { trail: 2.0, activation: None };
    let cases = [
        (mit, (None, Some(110.0), None), RefusalExecutionOrder::MitPriceModify { venue }),
        (trail, (None, Some(90.0), None), RefusalExecutionOrder::TrailingModify { venue }),
        (trail, (None, None, Some(97.0)), RefusalExecutionOrder::TrailingModify { venue }),
    ];
    for (order, (qty, price, trigger), refusal) in cases {
        let e = exit_after_long(order, Act::Modify("x", qty, price, trigger));
        let kept = exit_after_long(order, Act::Cancel("nothing"));
        let heard: Vec<_> =
            e.strategy.ends.iter().map(|ev| (ev.order_strategy_id, ev.kind)).collect();
        assert!(heard.contains(&(Some(id(1)), rejected(refusal))), "{order:?}: {heard:?}");
        assert_eq!(e.strategy.fills, kept.strategy.fills, "{order:?}: it keeps its terms");
        assert!(e.core.dropped.is_empty(), "{order:?}: {:?}", e.core.dropped);
    }
    let mit_run = exit_after_long(mit, Act::Modify("x", None, Some(110.0), None));
    assert_eq!(
        mit_run.strategy.fills.last().map(|f| f.price),
        Some(105.0),
        "the MIT still closes the long"
    );

    let resized = exit_after_long(trail, Act::Modify("x", Some(0.5), None, None));
    assert!(
        resized
            .strategy
            .ends
            .iter()
            .all(|ev| !matches!(ev.kind, OrderEventKind::ModifyRejected { .. }))
    );
    assert_eq!(
        resized.strategy.fills.last().map(|f| f.size),
        Some(0.5),
        "a size-only modify passes"
    );

    let limit = OrderPlacement::Limit { price: 90.0 };
    let sl = OrderPlacement::StopLimit { trigger: 105.0, limit: 98.0 };
    let no_trigger = || RefusalExecutionOrder::TriggerModifyNoTrigger { venue };
    // a buy limit at 90 never fills on this tape (its low is 94); at 96 it would
    for (at, order, price, trigger, fills) in [
        (0, limit, None, Some(95.0), vec![]),
        (0, limit, Some(96.0), Some(95.0), vec![]),
        // bar 1 fires the stop-limit (high 106) and it rests as its limit, 98: no trigger to move
        (1, sl, Some(99.0), Some(103.0), vec![98.0]),
    ] {
        let e = run(vec![
            (0, Act::Place("b", "b", 1, 1.0, order, false)),
            (at, Act::Modify("b", None, price, trigger)),
        ]);
        let heard: Vec<_> =
            e.strategy.ends.iter().map(|ev| (ev.order_strategy_id, ev.kind)).collect();
        assert!(heard.contains(&(Some(id(1)), rejected(no_trigger()))), "{order:?}: {heard:?}");
        let prices: Vec<f64> = e.strategy.fills.iter().map(|f| f.price).collect();
        assert_eq!(prices, fills, "{order:?}: it keeps its terms");
        assert!(e.core.dropped.is_empty(), "{order:?}: {:?}", e.core.dropped);
    }
}

fn placed_stop_105() -> StrategyEngine<Scripted> {
    run(vec![(0, Act::Place("s", "s", 1, 1.0, OrderPlacement::Stop { trigger: 105.0 }, false))])
}

/// A reduce-only sell leg of 1, linked OCO to `other`.
fn exit(
    order_type: OrderType,
    price: Option<f64>,
    trigger: Option<f64>,
    other: usize,
) -> OrderListLeg {
    OrderListLeg {
        side: -1,
        qty: 1.0,
        order_type,
        price,
        trigger_price: trigger,
        trail: None,
        reduce_only: true,
        time_in_force: TimeInForce::Gtc,
        parent: None,
        contingency: Some(ContingencyType::Oco),
        linked: vec![other],
        order_client_id: None,
    }
}

/// Long 1 at bar 1's open, then at bar 1 a stop at 95 (`sl`) and a target at 110 (`tp`), one cancelling
/// the other; then `more`.
fn guarded(more: Vec<(usize, Act)>) -> StrategyEngine<Scripted> {
    let guard = Act::Group(vec![
        ("sl", exit(OrderType::Stop, None, Some(95.0), 1)),
        ("tp", exit(OrderType::Limit, Some(110.0), None, 0)),
    ]);
    let entry = Act::Place("e", "e", 1, 1.0, OrderPlacement::Market, false);
    let mut script = vec![(0, entry), (1, guard)];
    script.extend(more);
    run(script)
}

#[test]
fn a_groups_legs_take_one_id_each_and_are_reached_by_it() {
    let engine = guarded(Vec::new());
    assert_eq!(
        engine.strategy.ids,
        vec![("e", id(1)), ("sl", id(2)), ("tp", id(3))],
        "one id a leg, in a row, in leg order"
    );
    assert_eq!(engine.strategy.names(), vec![Some("e"), Some("sl")], "{:?}", engine.strategy.fills);
    assert_eq!(engine.core.position_of(SYM).size, 0.0, "the stop closed the long");
    assert!(engine.core.symbol[0].pending.is_empty(), "and its OCO target went with it");

    // the stop pulled by its id: the long stays, guarded by the target alone
    let engine = guarded(vec![(1, Act::Cancel("sl"))]);
    assert_eq!(engine.strategy.names(), vec![Some("e")]);
    assert_eq!(engine.core.position_of(SYM).size, 1.0);
    assert_eq!(engine.core.symbol[0].pending.len(), 1, "the target still rests");
    let engine = guarded(vec![(1, Act::Cancel("sl")), (2, Act::Cancel("tp"))]);
    assert!(engine.core.symbol[0].pending.is_empty(), "and goes by its own id");
}

#[test]
fn reduce_only_is_refused_flat_and_capped_to_the_position() {
    let stop = OrderPlacement::Stop { trigger: 95.0 };
    let flat = run(vec![(0, Act::Place("x", "x", -1, 1.0, stop, true))]);
    assert!(flat.strategy.fills.is_empty());
    assert!(
        flat.core.dropped.iter().any(|d| crate::said(&d.reason) == REFUSED),
        "{:?}",
        flat.core.dropped
    );

    let capped = run(vec![
        (0, Act::Place("e", "e", 1, 1.0, OrderPlacement::Market, false)),
        (1, Act::Place("x", "x", -1, 5.0, OrderPlacement::Market, true)),
    ]);
    let last = capped.strategy.fills.last().expect("the close filled");
    assert_eq!((last.side, last.size, last.order_strategy_id), (-1, 1.0, Some(id(2))));
    assert_eq!(capped.core.position_of(SYM).size, 0.0, "flat, not short");
}

/// **Two places get two ids, and neither orphans the other** (decision 0313: the busy rule is gone with the tag as
/// an address). Two stops placed in one hook under one label both rest and both fill, each fill and each end under
/// its own id, and nothing is refused. A list leg placed beside a working order takes its own id too (spec finding
/// F2: a leg could re-point a tag and orphan the older order): a cancel of either id reaches that order alone.
#[test]
fn two_places_get_two_ids_and_neither_orphans_the_other() {
    let stop = |trigger| OrderPlacement::Stop { trigger };
    let engine = run(vec![
        (0, Act::Place("a", "s", 1, 1.0, stop(105.0), false)),
        (0, Act::Place("b", "s", 1, 1.0, stop(104.0), false)),
    ]);
    assert!(engine.core.dropped.is_empty(), "nothing is refused: {:?}", engine.core.dropped);
    let mut filled = ids(&engine.strategy.fills);
    filled.sort();
    assert_eq!(filled, vec![Some(id(1)), Some(id(2))], "both fill, each under its own id");
    let ended: Vec<_> =
        engine.strategy.ends.iter().map(|e| (e.order_strategy_id, e.kind)).collect();
    assert_eq!(ended.len(), 2, "{ended:?}");
    assert!(ended.iter().all(|(_, k)| *k == OrderEventKind::Filled), "{ended:?}");

    // a working stop under the long, then an OCO pair beside it: each order its own id, a cancel reaching its own
    let script = |cancel| {
        let pair = Act::Group(vec![
            ("sl", exit(OrderType::Stop, None, Some(95.0), 1)),
            ("tp", exit(OrderType::Limit, Some(110.0), None, 0)),
        ]);
        vec![
            (0, Act::Place("e", "e", 1, 1.0, OrderPlacement::Market, false)),
            (1, Act::Place("alone", "s", -1, 1.0, stop(90.0), true)),
            (1, pair),
            (1, Act::Cancel(cancel)),
        ]
    };
    let first = run(script("alone"));
    let placed = vec![("e", id(1)), ("alone", id(2)), ("sl", id(3)), ("tp", id(4))];
    assert_eq!(first.strategy.ids, placed);
    assert_eq!(
        first.strategy.names(),
        vec![Some("e"), Some("sl")],
        "the pair still guards the long"
    );
    let cancelled = |e: &StrategyEngine<Scripted>| -> Vec<Option<OrderStrategyId>> {
        let canceled = |ev: &&OrderEvent| matches!(ev.kind, OrderEventKind::Canceled { .. });
        e.strategy.ends.iter().filter(canceled).map(|ev| ev.order_strategy_id).collect()
    };
    assert_eq!(
        cancelled(&first),
        vec![Some(id(2)), Some(id(4))],
        "the first, then the OCO's target"
    );
    let leg = run(script("sl"));
    let resting: Vec<Option<f64>> = leg.core.symbol[0].pending.iter().map(|o| o.price).collect();
    assert_eq!(resting, vec![Some(90.0), Some(110.0)], "the cancel reached the leg alone");
    assert_eq!(cancelled(&leg), vec![Some(id(3))]);
}

#[test]
fn the_average_price_read_is_the_positions() {
    let engine = guarded(Vec::new());
    // bar 0: flat; bar 1: long 1 from bar 1's open; bar 2: the stop closed it
    let entry = engine.strategy.fills[0].price;
    assert_eq!(engine.strategy.avg[..3], [0.0, entry, 0.0]);
}

/// Trades the second symbol of a two-symbol run by name (decision 0277), once per step.
#[derive(Default)]
struct OnSecond {
    acted: Vec<usize>,
    fills: Vec<Fill>,
    ends: Vec<OrderEvent>,
    avg: Vec<(f64, f64)>,
    /// The ids its three places returned: `b`, `c`, and the refused `x`.
    ids: Vec<OrderStrategyId>,
    /// What the door answered for `NOPE`, a name the run does not hold.
    nope: Option<Option<SymbolId>>,
}

impl Strategy<OrderBrokerSimulator> for OnSecond {
    fn on_bar(&mut self, b: &mut OrderBrokerSimulator, _bar: &Bar) {
        if self.acted.contains(&b.index) {
            return;
        }
        self.acted.push(b.index);
        let second = OrderBroker::symbol(b, "B").expect("B is a symbol of the run");
        self.avg.push((
            OrderBroker::average_price(b, second),
            OrderBroker::average_price(b, SymbolId::OWN),
        ));
        let rest = OrderPlacement::Limit { price: 900.0 };
        match b.index {
            0 => {
                self.ids.push(OrderBroker::place(b, second, "b", 1, 1.0, rest, false));
                self.ids.push(OrderBroker::place(b, second, "c", 1, 1.0, rest, false));
                let nope = OrderBroker::symbol(b, "NOPE");
                self.nope = Some(nope);
                let nope = nope.expect("the simulator's door names every symbol");
                self.ids.push(OrderBroker::place(b, nope, "x", 1, 1.0, rest, false));
            }
            1 => {
                OrderBroker::modify(b, self.ids[0], None, Some(950.0), None);
                OrderBroker::cancel(b, self.ids[1]);
            }
            _ => {}
        }
    }
    fn on_fill(&mut self, _b: &mut OrderBrokerSimulator, fill: &Fill) {
        self.fills.push(fill.clone());
    }
    fn on_order_event(&mut self, _b: &mut OrderBrokerSimulator, event: &OrderEvent) {
        self.ends.push(*event);
    }
}

/// A seam order trades the symbol it names: on a two-symbol run it rests in that symbol's book, fills
/// on its bars under its id and is modified and cancelled there by id, while the mounted symbol
/// ([`SymbolId::OWN`]) stays flat; a name the run does not hold answers its own id outside the universe, refused in
/// words naming it, never traded as another, its order id spent.
#[test]
fn a_seam_order_trades_the_symbol_it_names() {
    // B is the first tape at ten times the price: 900 is never reached, 950 is at bar 2
    let b_bars: Vec<Bar> = bars()
        .iter()
        .map(|x| bar(x.timestamp, x.open * 10.0, x.high * 10.0, x.low * 10.0, x.close * 10.0))
        .collect();
    let mut engine = StrategyEngine::new(
        vec![(SYM.into(), bars()), ("B".into(), b_bars)],
        OnSecond::default(),
        StrategyEngineConfig { cash: 100_000.0, ..StrategyEngineConfig::default() },
    );
    engine.run();
    assert_eq!(engine.strategy.ids, vec![id(1), id(2), id(3)], "a refused place spends its id too");
    let fills = &engine.strategy.fills;
    assert_eq!(fills.len(), 1, "{fills:?}");
    assert_eq!((fills[0].symbol.as_str(), fills[0].order_strategy_id), ("B", Some(id(1))));
    assert_eq!((fills[0].price, fills[0].size), (950.0, 1.0), "the modified limit filled");
    assert_eq!(
        engine.strategy.avg.last(),
        Some(&(950.0, 0.0)),
        "B is held, the mounted symbol flat"
    );
    let end =
        |n: u64| engine.strategy.ends.iter().find(|e| e.order_strategy_id == Some(id(n))).cloned();
    assert!(matches!(end(2).map(|e| e.kind), Some(OrderEventKind::Canceled { .. })));
    let nope = engine.strategy.nope.flatten().expect("an id for a name the run does not hold");
    assert!(nope.index() >= 2, "outside the run's universe: {nope:?}");
    let words = "NOPE is not a symbol of this run";
    let denial = vike_model::RefusalOrderDenial::UndeclaredSymbol;
    assert_eq!(
        end(3).map(|e| e.kind),
        Some(OrderEventKind::Denied {
            error: vike_errors::NestedError::new(denial.error_code()),
            denial
        }),
    );
    assert!(
        engine.core.dropped.iter().any(|d| d.symbol == "NOPE" && crate::said(&d.reason) == words)
    );
}

/// What each `OrderBroker` read answers for `SymbolId::OWN` and for the id the mounted symbol's name answers, per step.
#[derive(Default)]
struct Reads {
    rows: Vec<[(f64, f64, usize); 2]>,
}

impl Strategy<OrderBrokerSimulator> for Reads {
    fn on_bar(&mut self, b: &mut OrderBrokerSimulator, _bar: &Bar) {
        let read = |s| {
            (OrderBroker::position(b, s), OrderBroker::price(b, s), OrderBroker::bars(b, s).len())
        };
        let by_name = OrderBroker::symbol(b, SYM).expect("the mounted symbol");
        self.rows.push([read(SymbolId::OWN), read(by_name)]);
        if b.index == 0 {
            OrderBroker::place(b, SymbolId::OWN, "e", 1, 1.0, OrderPlacement::Market, false);
        }
    }
}

/// `""` is the mounted symbol (the run's first) on every `OrderBroker` read too, as the live broker reads
/// it (decision 0277's rule 1): the position, the price and the bars of `SYM`, never the second
/// symbol's. It panicked as an unknown symbol before.
#[test]
fn the_empty_symbol_reads_the_mounted_symbol() {
    let b_bars: Vec<Bar> = bars()
        .iter()
        .map(|x| bar(x.timestamp, x.open * 10.0, x.high * 10.0, x.low * 10.0, x.close * 10.0))
        .collect();
    let mut engine = StrategyEngine::new(
        vec![(SYM.into(), bars()), ("B".into(), b_bars)],
        Reads::default(),
        StrategyEngineConfig { cash: 100_000.0, ..StrategyEngineConfig::default() },
    );
    engine.run();
    let rows = &engine.strategy.rows;
    assert!(rows.iter().any(|[own, _]| own.0 != 0.0), "the market order filled: {rows:?}");
    assert!(rows.iter().all(|[empty, named]| empty == named), "{rows:?}");
}

// ---- a modify and a cancel by id on the inherent order's paths (decision 0269's W3c) ----

/// One action at the tick stamped `ts` (a book, a quote or a trade), on the tick lane. Each act's first place is
/// the run's id 1.
type TickAct = (i64, fn(&mut OrderBrokerSimulator));

/// Plays each [`TickAct`] on its tick and records every fill.
struct TickScript {
    acts: Vec<TickAct>,
    fills: Vec<Fill>,
}

impl TickScript {
    fn at(&mut self, b: &mut OrderBrokerSimulator) {
        for (ts, act) in self.acts.clone() {
            if ts == b.now {
                act(b);
            }
        }
    }
}

impl Strategy<OrderBrokerSimulator> for TickScript {
    fn on_l2_book(&mut self, b: &mut OrderBrokerSimulator, _book: &L2Book) {
        self.at(b);
    }
    fn on_tick_quote(&mut self, b: &mut OrderBrokerSimulator, _q: &TickQuote) {
        self.at(b);
    }
    fn on_tick_trade(&mut self, b: &mut OrderBrokerSimulator, _t: &TickTrade) {
        self.at(b);
    }
    fn on_fill(&mut self, _b: &mut OrderBrokerSimulator, fill: &Fill) {
        self.fills.push(fill.clone());
    }
}

fn run_ticks(
    acts: Vec<TickAct>,
    ticks: Vec<TickEvent>,
    params: StrategyEngineConfig,
) -> StrategyEngine<TickScript> {
    let script = TickScript { acts, fills: Vec::new() };
    let mut engine = StrategyEngine::new(vec![(SYM.into(), Vec::new())], script, params);
    engine.run_ticks(&[(SYM.to_string(), ticks)]);
    engine
}

/// Quotes well above 99, and one trade at 1_040 that touches a buy resting at 99.
fn touch_tape() -> Vec<TickEvent> {
    let q = |ts| vike_simulator::test_support::quote(SYM, ts, 100.0, 100.02, 100.0, 100.0);
    let touch = vike_simulator::test_support::trade(SYM, 1_040, 99.0, 5.0);
    vec![q(1_000), q(1_020), q(1_030), touch, q(1_050), q(1_100)]
}

/// A run under the latency gate with a 15 ms entry leg, or with none.
fn latency(on: bool) -> StrategyEngineConfig {
    let latency_model = on.then(|| LatencyModelKind::constant(15_000_000, 0));
    StrategyEngineConfig { cash: 100_000.0, latency_model, ..StrategyEngineConfig::default() }
}

#[test]
fn under_the_latency_gate_a_cancel_by_id_lands_too_late_as_its_inherent_twins_does() {
    let seam: Vec<TickAct> = vec![
        (1_000, |b| {
            OrderBroker::place(
                b,
                SymbolId::OWN,
                "b",
                1,
                1.0,
                OrderPlacement::Limit { price: 99.0 },
                false,
            );
        }),
        (1_030, |b| OrderBroker::cancel(b, id(1))),
    ];
    let twin: Vec<TickAct> = vec![
        (1_000, |b| OrderBrokerSimulator::submit_limit(b, SYM, 1, 1.0, 99.0, 0.0, true, None)),
        (1_030, |b| b.cancel_all(SYM)),
    ];
    // the order lands at 1_015, the cancel sent at 1_030 at 1_045: after the touch at 1_040
    let t = run_ticks(seam.clone(), touch_tape(), latency(true));
    let p = run_ticks(twin.clone(), touch_tape(), latency(true));
    assert_eq!(p.strategy.fills.len(), 1, "the twin's cancel lands too late");
    assert_eq!(unnamed(&t.strategy.fills), p.strategy.fills, "the same fill as the twin");
    assert_eq!(ids(&t.strategy.fills), vec![Some(id(1))], "and it names its order");
    // with no latency each cancel lands at once and nothing fills
    assert!(run_ticks(seam, touch_tape(), latency(false)).strategy.fills.is_empty());
    assert!(run_ticks(twin, touch_tape(), latency(false)).strategy.fills.is_empty());
}

#[test]
fn under_the_latency_gate_a_modify_by_id_reaches_an_order_still_in_flight_and_waits_its_turn() {
    // placed at 95 and modified to 99 on one tick: both in flight, the modify lands after the order
    let same_tick: Vec<TickAct> = vec![(1_000, |b| {
        let placed = OrderBroker::place(
            b,
            SymbolId::OWN,
            "b",
            1,
            1.0,
            OrderPlacement::Limit { price: 95.0 },
            false,
        );
        OrderBroker::modify(b, placed, None, Some(99.0), None);
    })];
    let engine = run_ticks(same_tick, touch_tape(), latency(true));
    let got: Vec<_> =
        engine.strategy.fills.iter().map(|f| (f.price, f.order_strategy_id)).collect();
    assert_eq!(got, vec![(99.0, Some(id(1)))], "filled at the modified price");

    // modified at 1_030, the new price lands at 1_045: the touch at 1_040 still meets 95
    let late: Vec<TickAct> = vec![
        (1_000, |b| {
            OrderBroker::place(
                b,
                SymbolId::OWN,
                "b",
                1,
                1.0,
                OrderPlacement::Limit { price: 95.0 },
                false,
            );
        }),
        (1_030, |b| OrderBroker::modify(b, id(1), None, Some(99.0), None)),
    ];
    assert!(run_ticks(late.clone(), touch_tape(), latency(true)).strategy.fills.is_empty());
    let at_once = run_ticks(late, touch_tape(), latency(false));
    assert_eq!(at_once.strategy.fills.len(), 1, "with no latency it lands at once");
}

/// A bid level 10 deep at 99 ahead of the order, then trades of 4 and 5 at 99 that grind that front
/// to 1, so the trade of 3 at ts 4 has an excess of 2: an order that kept its place fills there, one
/// at the back of the level does not.
fn ground_down_front() -> Vec<TickEvent> {
    let snap = TickEvent::Book(Box::new(vike_marketdata::L2BookUpdate {
        timestamp: 1,
        local_timestamp: 0,
        sequence: 1,
        kind: vike_marketdata::L2BookUpdateKind::Snapshot,
        tick_size: 0.01,
        bids: vec![L2BookLevel::new(99.0, 10.0)],
        asks: vec![L2BookLevel::new(101.0, 5.0)],
        symbol: SYM.into(),
    }));
    let tr = |ts, size| vike_simulator::test_support::trade(SYM, ts, 99.0, size);
    vec![snap, tr(2, 4.0), tr(3, 5.0), tr(4, 3.0)]
}

#[test]
fn under_the_queue_model_a_modify_up_by_id_goes_to_the_back_and_a_modify_down_keeps_its_place() {
    let queued = || StrategyEngineConfig {
        queue_model: Some(QueueModelKind::RiskAverse),
        ..Default::default()
    };
    let rest: TickAct = (1, |b| {
        OrderBroker::place(
            b,
            SymbolId::OWN,
            "b",
            1,
            2.0,
            OrderPlacement::Limit { price: 99.0 },
            false,
        );
    });
    let filled = |e: &StrategyEngine<TickScript>| -> Vec<(f64, f64, Option<OrderStrategyId>)> {
        e.strategy.fills.iter().map(|f| (f.size, f.price, f.order_strategy_id)).collect()
    };
    let hold = run_ticks(vec![rest], ground_down_front(), queued());
    assert_eq!(filled(&hold), vec![(2.0, 99.0, Some(id(1)))], "control: the aged order fills");

    let up: TickAct = (3, |b| OrderBroker::modify(b, id(1), Some(3.0), None, None));
    let engine = run_ticks(vec![rest, up], ground_down_front(), queued());
    assert!(engine.strategy.fills.is_empty(), "a modify up forfeits the place it had");
    assert_eq!(engine.core.symbol[0].pending[0].size, 3.0, "and rests at its new size");
    let pull: TickAct = (4, |b| OrderBroker::cancel(b, id(1)));
    let engine = run_ticks(vec![rest, up, pull], ground_down_front(), queued());
    assert!(engine.core.symbol[0].pending.is_empty(), "its id followed it to its new identity");

    let down: TickAct = (3, |b| OrderBroker::modify(b, id(1), Some(1.0), None, None));
    let engine = run_ticks(vec![rest, down], ground_down_front(), queued());
    assert_eq!(filled(&engine), vec![(1.0, 99.0, Some(id(1)))], "a modify down keeps its place");
}

#[test]
fn a_spot_sell_raised_by_id_past_the_holding_is_refused_and_keeps_its_terms() {
    let spot = |raise| {
        let script = vec![
            (0, Act::Place("e", "e", 1, 2.0, OrderPlacement::Market, false)),
            (1, Act::Place("x", "x", -1, 1.0, OrderPlacement::Limit { price: 200.0 }, false)),
            (2, Act::Modify("x", Some(raise), None, None)),
        ];
        let p = StrategyEngineConfig {
            cash: 100_000.0,
            cash_symbols: vec![SYM.into()],
            ..Default::default()
        };
        run_with(script, p)
    };
    let past = spot(3.0);
    let refusal =
        vike_risk::cash_oversell_refusal(2.0, 0.0, None, 3.0, None).expect("past the long of 2");
    let why = refusal.to_string();
    let reasons: Vec<String> = past.core.dropped.iter().map(|d| crate::said(&d.reason)).collect();
    assert_eq!(reasons, vec![why.as_str()], "in the live engine's words, its own size left out");
    assert_eq!(past.core.symbol[0].pending[0].size, 1.0, "it keeps its terms");
    // heard `ModifyDenied` with live's error: the engine's `ModifyRisk` around the refusal, figures and all, as
    // `Engine`'s `publish_modify_risk` sends it
    let denial = refusal.denial();
    let error = RefusalExecutionOrder::ModifyRisk { refusal }.error_code();
    assert_eq!(
        modify_denials(&past),
        [(
            Some(id(2)),
            OrderEventKind::ModifyDenied { error: vike_errors::NestedError::new(error), denial }
        )]
    );

    let within = spot(2.0);
    assert!(within.core.dropped.is_empty(), "{:?}", within.core.dropped);
    assert_eq!(within.core.symbol[0].pending[0].size, 2.0, "raised within the long");
}

/// Each refused modify the strategy heard, under its order's id, in the order heard.
fn modify_denials(
    engine: &StrategyEngine<Scripted>,
) -> Vec<(Option<OrderStrategyId>, OrderEventKind)> {
    let ends = engine.strategy.ends.iter();
    let refused = ends.filter(|e| matches!(e.kind, OrderEventKind::ModifyDenied { .. }));
    refused.map(|e| (e.order_strategy_id, e.kind)).collect()
}

/// **A spot sell placed past the holding is heard `Denied` with live's error**: the refusal's own code, figures and
/// all, as `Engine`'s `publish_denial` sends the `OrderDenied` of `Engine::cash_oversell_denial`'s refusal (the
/// ONE rule, `vike_risk::cash_oversell_refusal`), not its denial's.
#[test]
fn a_spot_sell_placed_past_the_holding_is_heard_denied_with_live_engines_error() {
    let script = vec![
        (0, Act::Place("e", "e", 1, 2.0, OrderPlacement::Market, false)),
        (1, Act::Place("x", "x", -1, 3.0, OrderPlacement::Limit { price: 200.0 }, false)),
    ];
    let p = StrategyEngineConfig {
        cash: 100_000.0,
        cash_symbols: vec![SYM.into()],
        ..Default::default()
    };
    let engine = run_with(script, p);
    let refusal =
        vike_risk::cash_oversell_refusal(2.0, 0.0, None, 3.0, None).expect("past the long of 2");
    let heard = engine.strategy.ends.iter().find(|e| e.order_strategy_id == Some(id(2)));
    let error = vike_errors::NestedError::new(refusal.code());
    let denied = OrderEventKind::Denied { error, denial: refusal.denial() };
    assert_eq!(heard.map(|e| e.kind), Some(denied));
    assert_ne!(refusal.code(), refusal.denial().error_code(), "its figures, not its denial's");
    let reasons: Vec<String> = engine.core.dropped.iter().map(|d| crate::said(&d.reason)).collect();
    assert_eq!(reasons, vec![refusal.to_string().as_str()], "in the live engine's words");
}

// ---- a trailing leg of a group (decision 0269's W3c) ----

/// A reduce-only trailing sell of 1 by 2, no activation, its links as stated.
fn trailing_exit(parent: Option<usize>, linked: Vec<usize>) -> OrderListLeg {
    OrderListLeg {
        order_type: OrderType::Trailing,
        trail: Some(2.0),
        parent,
        contingency: (!linked.is_empty()).then_some(ContingencyType::Oco),
        linked,
        ..exit(OrderType::Trailing, None, None, 0)
    }
}

#[test]
fn a_trailing_leg_in_an_oco_fills_as_placed_alone_and_cancels_its_sibling() {
    let trail = OrderPlacement::Trailing { trail: 2.0, activation: None };
    let entry = || (0, Act::Place("e", "e", 1, 1.0, OrderPlacement::Market, false));
    let alone = run(vec![entry(), (1, Act::Place("tr", "tr", -1, 1.0, trail, true))]);
    let group = Act::Group(vec![
        ("tr", trailing_exit(None, vec![1])),
        ("tp", exit(OrderType::Limit, Some(110.0), None, 0)),
    ]);
    let grouped = run(vec![entry(), (1, group)]);
    assert_eq!(alone.strategy.names(), vec![Some("e"), Some("tr")], "it trails out on bar 2");
    assert_eq!(grouped.strategy.fills, alone.strategy.fills, "the leg fills as placed alone");
    assert!(grouped.core.symbol[0].pending.is_empty(), "and its target went with it");
}

#[test]
fn a_trailing_leg_in_an_oto_waits_for_its_entry_and_then_trails() {
    let list = |price| {
        let entry = OrderListLeg {
            side: 1,
            reduce_only: false,
            contingency: None,
            linked: Vec::new(),
            ..exit(OrderType::Limit, Some(price), None, 0)
        };
        Act::Group(vec![("e", entry), ("tr", trailing_exit(Some(0), Vec::new()))])
    };
    // the entry at 100 fills at bar 1's open; the exit it arms trails the long out as bar 2 falls
    let engine = run(vec![(0, list(100.0))]);
    let names = engine.strategy.names();
    let got: Vec<_> =
        engine.strategy.fills.iter().zip(names).map(|(f, n)| (f.side, f.size, n)).collect();
    assert_eq!(got, vec![(1, 1.0, Some("e")), (-1, 1.0, Some("tr"))]);
    assert_eq!(engine.core.position_of(SYM).size, 0.0);

    // an entry that never fills never arms it: nothing fills, and only the entry rests
    let engine = run(vec![(0, list(50.0))]);
    assert!(engine.strategy.fills.is_empty(), "{:?}", engine.strategy.fills);
    assert_eq!(engine.core.symbol[0].pending.len(), 1, "the trailing child is held off the book");
}

// ---- the pre-trade gate judges a modify, as live's `gate_modify` does ----

/// A cap of `cap` on every order's notional, or no ceiling at all.
fn capped(cap: Option<f64>) -> StrategyEngineConfig {
    let risk_limits =
        cap.map(|c| RiskLimits { max_notional_per_order: Some(c), ..RiskLimits::new() });
    StrategyEngineConfig { cash: 100_000.0, risk_limits, ..StrategyEngineConfig::default() }
}

fn reasons<S: Strategy<OrderBrokerSimulator>>(engine: &StrategyEngine<S>) -> Vec<String> {
    engine.core.dropped.iter().map(|d| crate::said(&d.reason)).collect()
}

/// A buy limit of 1 at 90 (this tape never trades that low) placed on bar 0 and modified on bar 1.
fn modified(modify: Act, cap: Option<f64>) -> StrategyEngine<Scripted> {
    let place = Act::Place("b", "b", 1, 1.0, OrderPlacement::Limit { price: 90.0 }, false);
    run_with(vec![(0, place), (1, modify)], capped(cap))
}

fn terms(engine: &StrategyEngine<Scripted>) -> (f64, Option<f64>) {
    let o = &engine.core.symbol[0].pending[0];
    (o.size, o.price)
}

#[test]
fn a_modify_by_id_past_the_ceiling_is_refused_and_keeps_its_terms() {
    // 1 x 90 rests under a cap of 150; raised to 2 (180) or re-priced to 160 it is over it
    for modify in
        [Act::Modify("b", Some(2.0), None, None), Act::Modify("b", None, Some(160.0), None)]
    {
        let engine = modified(modify, Some(150.0));
        assert_eq!(reasons(&engine), ["over-max-notional"], "the live gate's own words");
        assert_eq!(terms(&engine), (1.0, Some(90.0)), "it keeps its terms");
        // heard `ModifyDenied` with live's error: the engine's `ModifyRisk` around the gate's refusal
        // (`Engine`'s `publish_modify_risk`), not the denial's own
        let denial = vike_model::RefusalOrderDenial::OverMaxNotional;
        let refusal = vike_risk::RefusalExecutionRisk::Plain { denial };
        let error = vike_errors::NestedError::new(
            RefusalExecutionOrder::ModifyRisk { refusal }.error_code(),
        );
        let denied = OrderEventKind::ModifyDenied { error, denial };
        assert_eq!(modify_denials(&engine), [(Some(id(1)), denied)]);
        assert!(engine.strategy.fills.is_empty(), "{:?}", engine.strategy.fills);
    }
    // within the cap, and down, it passes
    let within = modified(Act::Modify("b", Some(1.5), None, None), Some(150.0));
    assert!(within.core.dropped.is_empty(), "{:?}", within.core.dropped);
    assert_eq!(terms(&within), (1.5, Some(90.0)));
    let down = modified(Act::Modify("b", Some(0.5), None, None), Some(150.0));
    assert!(down.core.dropped.is_empty(), "{:?}", down.core.dropped);
    assert_eq!(terms(&down), (0.5, Some(90.0)));
    // no ceiling: the modify is taken as before
    let free = modified(Act::Modify("b", Some(2.0), None, None), None);
    assert!(free.core.dropped.is_empty(), "{:?}", free.core.dropped);
    assert_eq!(terms(&free), (2.0, Some(90.0)));
}

#[test]
fn a_modified_order_is_judged_at_its_new_terms_and_not_counted_twice() {
    // Equity 100 at an initial margin of 1: the buy of 0.9 at 90 rests (81), and on bar 1 it is
    // worth 94.5 at the mark. Counted as well as its new size, every modify here would be refused.
    let margin = |modify: f64| {
        let limits = RiskLimits { initial_margin_requirement: Some(1.0), ..RiskLimits::new() };
        let p = StrategyEngineConfig {
            cash: 100.0,
            risk_limits: Some(limits),
            ..StrategyEngineConfig::default()
        };
        let place = Act::Place("b", "b", 1, 0.9, OrderPlacement::Limit { price: 90.0 }, false);
        run_with(vec![(0, place), (1, Act::Modify("b", Some(modify), None, None))], p)
    };
    let down = margin(0.8);
    assert!(down.core.dropped.is_empty(), "a modify down passes: {:?}", down.core.dropped);
    assert_eq!(terms(&down), (0.8, Some(90.0)));
    let within = margin(1.1);
    assert!(within.core.dropped.is_empty(), "99 of 100: {:?}", within.core.dropped);
    let up = margin(1.2);
    assert_eq!(reasons(&up), ["insufficient-margin"], "108 of 100");
    assert_eq!(terms(&up), (0.9, Some(90.0)), "it keeps its terms");
}

#[test]
fn a_quote_modified_past_the_ceiling_is_refused_and_keeps_its_terms() {
    let quoted = |modify: Verb, cap| {
        // the maker law's quote (`StrategyEngineConfig::quotes_maker`), whatever its label
        let place: Verb = |b| {
            b.place(SymbolId::OWN, "", 1, 1.0, OrderPlacement::Limit { price: 90.0 }, false);
        };
        let p = StrategyEngineConfig { quotes_maker: true, ..capped(cap) };
        run_with(vec![(0, Act::Twin(place)), (1, Act::Twin(modify))], p)
    };
    let quote = |engine: &StrategyEngine<Scripted>| {
        let on_book = engine.core.seam_orders_of(SYM);
        let (_, o) = on_book.iter().find(|(i, _)| *i == id(1)).expect("the quote rests");
        (o.size, o.price)
    };
    let past = quoted(|b| b.modify(id(1), Some(2.0), None, None), Some(150.0));
    assert_eq!(reasons(&past), ["over-max-notional"]);
    assert_eq!(quote(&past), (1.0, Some(90.0)), "it keeps its terms");
    let repriced = quoted(|b| b.modify(id(1), None, Some(160.0), None), Some(150.0));
    assert_eq!(reasons(&repriced), ["over-max-notional"]);
    assert_eq!(quote(&repriced), (1.0, Some(90.0)));
    let within = quoted(|b| b.modify(id(1), Some(1.5), None, None), Some(150.0));
    assert!(within.core.dropped.is_empty(), "{:?}", within.core.dropped);
    assert_eq!(quote(&within), (1.5, Some(90.0)));
    let down = quoted(|b| b.modify(id(1), Some(0.5), None, None), Some(150.0));
    assert_eq!(quote(&down), (0.5, Some(90.0)));
    let free = quoted(|b| b.modify(id(1), Some(2.0), None, None), None);
    assert!(free.core.dropped.is_empty(), "{:?}", free.core.dropped);
    assert_eq!(quote(&free), (2.0, Some(90.0)));
}

#[test]
fn under_the_latency_gate_a_modify_is_judged_when_it_is_sent() {
    // Placed at 99 and raised to 2 on one tick, both in flight: the touch at 1_040 fills the order as
    // the account last sent it, 1 when the raise past the cap was refused at its send, 2 within it.
    let acts: Vec<TickAct> = vec![(1_000, |b| {
        let placed = OrderBroker::place(
            b,
            SymbolId::OWN,
            "b",
            1,
            1.0,
            OrderPlacement::Limit { price: 99.0 },
            false,
        );
        OrderBroker::modify(b, placed, Some(2.0), None, None);
    })];
    let gated =
        |cap| StrategyEngineConfig { latency_model: latency(true).latency_model, ..capped(cap) };
    let sizes = |e: &StrategyEngine<TickScript>| -> Vec<f64> {
        e.strategy.fills.iter().map(|f| f.size).collect()
    };
    let past = run_ticks(acts.clone(), touch_tape(), gated(Some(150.0)));
    assert_eq!(reasons(&past), ["over-max-notional"]);
    assert_eq!(sizes(&past), [1.0], "the order as it was");
    let within = run_ticks(acts.clone(), touch_tape(), gated(Some(250.0)));
    assert!(within.core.dropped.is_empty(), "{:?}", within.core.dropped);
    assert_eq!(sizes(&within), [2.0]);
    assert_eq!(sizes(&run_ticks(acts, touch_tape(), gated(None))), [2.0], "no ceiling");
}

#[test]
fn under_the_queue_model_a_modify_up_refused_by_the_gate_keeps_its_place() {
    let queued =
        |cap| StrategyEngineConfig { queue_model: Some(QueueModelKind::RiskAverse), ..capped(cap) };
    let rest: TickAct = (1, |b| {
        OrderBroker::place(
            b,
            SymbolId::OWN,
            "b",
            1,
            2.0,
            OrderPlacement::Limit { price: 99.0 },
            false,
        );
    });
    let up: TickAct = (3, |b| OrderBroker::modify(b, id(1), Some(3.0), None, None));
    let sizes = |e: &StrategyEngine<TickScript>| -> Vec<f64> {
        e.strategy.fills.iter().map(|f| f.size).collect()
    };
    // 3 x 99 is over a cap of 250: refused, the order keeps its size and its place, and fills
    let refused = run_ticks(vec![rest, up], ground_down_front(), queued(Some(250.0)));
    assert_eq!(reasons(&refused), ["over-max-notional"]);
    assert_eq!(sizes(&refused), [2.0], "it kept the place it had");
    // admitted (within 300, or with no ceiling) it goes to the back, as before
    for cap in [Some(300.0), None] {
        let engine = run_ticks(vec![rest, up], ground_down_front(), queued(cap));
        assert!(engine.strategy.fills.is_empty(), "{cap:?}: {:?}", engine.strategy.fills);
        assert_eq!(engine.core.symbol[0].pending[0].size, 3.0);
    }
}
