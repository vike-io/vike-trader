//! The REBALANCE in a backtest (`OrderBrokerSimulator::rebalance`, `crates/vike-simulator/src/engine/sim_broker/rebalance.rs`'s
//! module doc): the one law (`vike_execution::rebalance`) worked over the simulator, its release after the step's
//! hooks at the step's fill point, where the live core's boundary releases. Pinned, on the per-symbol lane and the
//! shared-cash one (`cash_gate`):
//!
//! 1. the owner's example (the specification's §2.3): 0.0333 BTC sold and 9.84 SOL bought at ONE open, 26.03 of
//!    cash left, `Accepted` then the end `Canceled` in the cut's words;
//! 2. the release waits through a step whose reduced symbol prints nothing, and its buys fill where the sale did;
//!    they fill after every fill of that open, and the hook of the release bar reads the book before them; children
//!    cancelled outside any fill pass end the rebalance at that same step;
//! 3. a flip on a margin account: the close and the open, two children of the leg, at one open;
//! 4. wave 0 cancels a working opening order on a leg before the plan (whatever its label: every order an id names
//!    is the mount's, one placed with `""` too), a reduce-only exit stays until its leg is flat and then goes;
//! 5. a new rebalance replaces the one in flight;
//! 6. the strategy's cancel of the rebalance's id, of a child's, or `cancel_all` on a leg, ends it: no increase is sent;
//! 7. a request the law refuses is one `Denied` in `BrokenRebalance`'s word and nothing placed;
//! 8. every scenario of `rebalance_scenarios` (§6.2): the children's orders and fills are what the pure `plan` then
//!    `fit` give on the books the engine read, the plan's at the decision close and the fit's after the reductions'
//!    fills, the sells and the buys at one point;
//! 9. a modify of a child is refused (`ModifyDenied` in `RebalanceChild`'s words), the child keeps its terms.
//!
//! The rebalance's own events are heard under the id its send returned; a child's fills and events under its own id,
//! with the rebalance's beside it (`Fill::rebalance_strategy_id`, `OrderEvent::rebalance_strategy_id`), so a child
//! is found by that and by its fills' symbol, never by its label.
//!
//! Every run here is also the test build's `EQUITY-REBUILD` (`StrategyEngine::run`'s end): the release's fills are
//! logged as every fill is.

use vike_execution::rebalance::{RebalanceBook, RebalanceHolding, fit, plan, rebalance_free_cash};
use vike_marketdata::Symbol;
use vike_model::{
    ContractValue, Fill, OrderBroker, OrderEvent, OrderEventKind, OrderPlacement, OrderStrategyId,
    RefusalOrderDenial, Strategy,
};
use vike_simulator::{OrderBrokerSimulator, StrategyEngine};

use crate::rebalance_scenarios::{
    BTC, ETH, RebalanceScenario, RebalanceScenarioFill, RebalanceScenarioHeard,
    RebalanceScenarioOrder, RebalanceScenarioStrategy, RebalanceScenarioSymbol, SOL, flat,
    owners_book, request, scenarios, seed, ts, universe,
};

const LANES: [bool; 2] = [false, true];

/// The fills the children of the rebalance `rb` made, in the order they were heard.
fn child_fills(heard: &RebalanceScenarioHeard, rb: OrderStrategyId) -> Vec<&RebalanceScenarioFill> {
    heard.fills.iter().filter(|f| f.fill.rebalance_strategy_id == Some(rb)).collect()
}

/// The child of the rebalance `rb` that filled on `leg` (the first such).
fn child_on(heard: &RebalanceScenarioHeard, rb: OrderStrategyId, leg: &str) -> OrderStrategyId {
    let on_leg = child_fills(heard, rb).into_iter().find(|f| f.fill.symbol == leg);
    on_leg.and_then(|f| f.fill.order_strategy_id).expect("a child filled on the leg")
}

/// The children of the rebalance `rb`, each once, in the order their first event was heard (every child's end is).
fn children(heard: &RebalanceScenarioHeard, rb: OrderStrategyId) -> Vec<OrderStrategyId> {
    let mut ids = Vec::new();
    let of_rb = heard.events.iter().filter(|e| e.rebalance_strategy_id == Some(rb));
    for id in of_rb.filter_map(|e| e.order_strategy_id) {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    ids
}

/// The events heard under the id `order`.
fn events(heard: &RebalanceScenarioHeard, order: OrderStrategyId) -> Vec<&OrderEventKind> {
    let under = |e: &&OrderEvent| e.order_strategy_id == Some(order);
    heard.events.iter().filter(under).map(|e| &e.kind).collect()
}

/// The one end the rebalance `rb` was heard to end in.
/// The rebalance was heard `Accepted` first, then ONE end.
fn the_end(heard: &RebalanceScenarioHeard, rb: OrderStrategyId) -> &OrderEventKind {
    let heard_it = events(heard, rb);
    match heard_it[..] {
        [OrderEventKind::Accepted, end] => end,
        ref other => panic!("rebalance {rb} accepted, then one end: {other:?}"),
    }
}

/// The cause a rebalance ended `Canceled` by, as its word (`user` or `node`; the node's end carries its error, whose
/// words the law's own tests read); `None` for any other end.
fn ended_by(end: &OrderEventKind) -> Option<&str> {
    match end {
        OrderEventKind::Canceled { cause: vike_model::events::CancelCause::Node, error: None } => {
            None
        }
        OrderEventKind::Canceled { cause, .. } => Some(cause.word()),
        _ => None,
    }
}

/// `(leg, side, size, ts, price)` of each fill.
fn terms(fills: &[&RebalanceScenarioFill]) -> Vec<(String, i32, f64, i64, f64)> {
    let row = |f: &&RebalanceScenarioFill| {
        let fill = &f.fill;
        (fill.symbol.to_string(), fill.side, fill.size, fill.timestamp, fill.price)
    };
    fills.iter().map(row).collect()
}

/// The leg a child's fill is of.
fn leg_of(f: &RebalanceScenarioFill) -> String {
    f.fill.symbol.to_string()
}

/// `leg`'s slot among `symbols`.
fn slot(symbols: &[&str], leg: &str) -> usize {
    symbols.iter().position(|x| *x == leg).expect("a leg of the run")
}

/// Whether the fill `f` took its leg nearer flat.
fn reduces(symbols: &[&str], f: &RebalanceScenarioFill) -> bool {
    let after = f.positions[slot(symbols, &leg_of(f))];
    let before = after - f64::from(f.fill.side) * f.fill.size;
    after.abs() < before.abs()
}

fn final_cash(engine: &StrategyEngine<RebalanceScenarioStrategy>) -> f64 {
    engine.core.cash
}

fn position(engine: &StrategyEngine<RebalanceScenarioStrategy>, symbol: &str) -> f64 {
    let id = OrderBroker::symbol(&engine.core, symbol).expect("a symbol of the scenario");
    OrderBroker::position(&engine.core, id)
}

fn the_example(label: &'static str) -> RebalanceScenario {
    let legs = [(BTC, 0.4), (ETH, 0.4), (SOL, 0.2)];
    RebalanceScenario { rebalances: vec![(1, request(label, &legs))], ..owners_book(label) }
}

#[test]
fn the_owners_example_sells_and_buys_at_one_open() {
    for cash_gate in LANES {
        let engine = the_example("rb").run(cash_gate);
        let heard = &engine.strategy.heard;
        let rb = heard.rebalances[0];
        assert_eq!(
            terms(&child_fills(heard, rb)),
            vec![
                (BTC.to_string(), -1, 0.0333, ts(2), 60_000.0),
                (SOL.to_string(), 1, 9.84, ts(2), 200.0),
            ],
            "cash_gate {cash_gate}"
        );
        // 10 010 - 6 006 - 4 004 = 0; + 1 998 - 1.998; - 1 968 - 1.968
        assert!((final_cash(&engine) - 26.034).abs() < 1e-6, "cash {}", final_cash(&engine));
        assert!((position(&engine, SOL) - 9.84).abs() < 1e-12);
        // the node's end, its error saying why (its words are its error's, the law's own tests read them)
        match ended_by(the_end(heard, rb)) {
            Some(cause) => assert_eq!(cause, "node", "the cut is the node's end"),
            None => panic!("the cut ends it Canceled, not {:?}", the_end(heard, rb)),
        }
        // each child ended filled, before the rebalance's end
        let (btc, sol) = (child_on(heard, rb, BTC), child_on(heard, rb, SOL));
        for child in [btc, sol] {
            assert_eq!(events(heard, child), vec![&OrderEventKind::Filled], "{child}");
        }
        // the last event under each id: each child's end, then the rebalance's (after its `Accepted`)
        let at = |id: OrderStrategyId| {
            heard.events.iter().rposition(|e| e.order_strategy_id == Some(id))
        };
        assert!(at(sol) < at(rb), "the children's ends before the rebalance's");
    }
}

/// The release follows the live core's boundary: after the step's hooks, so the buy fills after EVERY fill of its
/// open (a later non-leg symbol's too), on both lanes, and the hook of the release bar reads the book before it.
#[test]
fn wave_two_fills_after_every_fill_of_its_open_and_the_hook_reads_the_book_before_it() {
    for cash_gate in LANES {
        let mut symbols = universe(4, &[]);
        let xrp =
            RebalanceScenarioSymbol { name: "XRP", lot: 1.0, bars: flat(4, 1.0, 1_000.0, &[]) };
        symbols.push(xrp);
        let buy_xrp = RebalanceScenarioOrder {
            bar: 1,
            symbol: "XRP",
            label: "",
            side: 1,
            qty: 1.0,
            placement: OrderPlacement::Market,
            reduce_only: false,
        };
        let s = RebalanceScenario {
            symbols,
            cash: 10_011.01,
            orders: [seed(), vec![buy_xrp]].concat(),
            ..the_example("rb")
        };
        let engine = s.run(cash_gate);
        let rb = engine.strategy.heard.rebalances[0];
        // each fill of the open: its symbol, and the rebalance it is a child of
        let at_open: Vec<(String, Option<OrderStrategyId>)> = engine
            .strategy
            .heard
            .fills
            .iter()
            .filter(|f| f.fill.timestamp == ts(2))
            .map(|f| (f.fill.symbol.to_string(), f.fill.rebalance_strategy_id))
            .collect();
        let want = [(BTC, Some(rb)), ("XRP", None), (SOL, Some(rb))];
        let want = want.map(|(symbol, of)| (symbol.to_string(), of));
        assert_eq!(at_open, want, "cash_gate {cash_gate}");
        // bar 2's hook reads the sale done and the buy still to come; bar 3's the buy
        let sol = |bar: usize| {
            let at = engine.strategy.heard.bar_positions.iter().find(|(index, _)| *index == bar);
            at.map(|(_, positions)| positions[2])
        };
        assert_eq!((sol(2), sol(3)), (Some(0.0), Some(9.84)), "cash_gate {cash_gate}");
        let btc = engine.strategy.heard.bar_positions.iter().find(|(index, _)| *index == 2);
        assert!(btc.is_some_and(|(_, p)| (p[0] - 0.0667).abs() < 1e-12), "{btc:?}");
    }
}

/// A rebalance whose children end OUTSIDE any fill pass (here the not-active policy cancels its buys when the account
/// stops) ends at that step's release point, after its hooks, as the core's boundary ends it: it does not wait for a
/// pass that fills something.
#[test]
fn children_cancelled_outside_a_fill_pass_end_the_rebalance_at_that_step() {
    for cash_gate in LANES {
        // from cash alone: the plan has no reduction, so its buys are placed at bar 1's boundary, after its hook; the
        // account stops at bar 2
        let s = RebalanceScenario {
            cash: 10_000.0,
            orders: Vec::new(),
            stopped_from: Some(ts(2)),
            ..the_example("rb")
        };
        let engine = s.run(cash_gate);
        let heard = &engine.strategy.heard;
        let rb = heard.rebalances[0];
        assert!(child_fills(heard, rb).is_empty(), "cash_gate {cash_gate}");
        // its buys, one a leg, take the ids after its own, and each is heard cancelled
        let mut kids = children(heard, rb);
        kids.sort_unstable();
        assert_eq!(kids, [rb.nth(1), rb.nth(2), rb.nth(3)], "cash_gate {cash_gate}");
        for child in kids {
            assert!(
                matches!(events(heard, child)[..], [OrderEventKind::Canceled { .. }]),
                "{child}: {:?}",
                events(heard, child)
            );
        }
        assert!(matches!(the_end(heard, rb), OrderEventKind::Canceled { .. }));
        // its end is heard before bar 3's hook, the first after the step the policy cancelled in
        let end = heard.events.iter().rposition(|e| e.order_strategy_id == Some(rb));
        assert!(end.is_some_and(|at| heard.event_bars[at] == 3), "{:?}", heard.event_bars);
    }
}

#[test]
fn the_release_waits_through_a_step_with_no_print_and_buys_where_the_sale_filled() {
    for cash_gate in LANES {
        // BTC prints nothing at bar 2, so its sale waits for bar 3, and the buy with it
        let s = RebalanceScenario {
            symbols: universe(5, &[(2, 0.0)]),
            max_price_staleness_ms: Some(0),
            ..the_example("rb")
        };
        let engine = s.run(cash_gate);
        let heard = &engine.strategy.heard;
        let rb = heard.rebalances[0];
        assert_eq!(
            terms(&child_fills(heard, rb)),
            vec![
                (BTC.to_string(), -1, 0.0333, ts(3), 60_000.0),
                (SOL.to_string(), 1, 9.84, ts(3), 200.0),
            ],
            "cash_gate {cash_gate}"
        );
        let sol = child_on(heard, rb, SOL);
        assert!(events(heard, sol).iter().all(|e| **e == OrderEventKind::Filled));
    }
}

/// The flip is TWO children of the leg, each its own id: the reduce-only close, then the open.
#[test]
fn a_flip_on_margin_closes_then_opens_as_two_children_at_one_open() {
    for cash_gate in LANES {
        let legs = [(BTC, -0.4), (ETH, 0.4), (SOL, 0.2)];
        let s = RebalanceScenario {
            spot: false,
            rebalances: vec![(1, request("rb", &legs))],
            ..owners_book("flip")
        };
        let engine = s.run(cash_gate);
        let heard = &engine.strategy.heard;
        let rb = heard.rebalances[0];
        assert_eq!(
            terms(&child_fills(heard, rb)),
            vec![
                (BTC.to_string(), -1, 0.1, ts(2), 60_000.0),
                (BTC.to_string(), -1, 0.0666, ts(2), 60_000.0),
                (SOL.to_string(), 1, 10.0, ts(2), 200.0),
            ],
            "cash_gate {cash_gate}"
        );
        assert!((position(&engine, BTC) + 0.0666).abs() < 1e-12);
        // the close's end, then the open's, each under its own id
        let on_btc = child_fills(heard, rb).into_iter().filter(|f| f.fill.symbol == BTC);
        let btc: Vec<OrderStrategyId> = on_btc.filter_map(|f| f.fill.order_strategy_id).collect();
        assert!(btc.len() == 2 && btc[0] < btc[1], "{btc:?}");
        for child in btc {
            assert_eq!(events(heard, child), vec![&OrderEventKind::Filled], "{child}");
        }
        assert_eq!(the_end(heard, rb), &OrderEventKind::Filled);
    }
}

#[test]
fn wave_zero_cancels_a_working_opening_order_and_a_flat_leg_sheds_its_exit() {
    for cash_gate in LANES {
        let s = scenarios().into_iter().find(|s| s.name == "S6").expect("S6");
        let engine = s.run(cash_gate);
        let heard = &engine.strategy.heard;
        let rb = heard.rebalances[0];
        // the scenario's buy limit and its reduce-only stop, after the seed's two buys
        let (sol_dip, eth_stop) = (heard.order_id(2), heard.order_id(3));
        let cancelled = |id: OrderStrategyId| {
            events(heard, id).iter().any(|e| matches!(e, OrderEventKind::Canceled { .. }))
        };
        assert!(cancelled(sol_dip) && cancelled(eth_stop), "{:?}", heard.events);
        // wave 0 cancelled the buy limit at the accept, before the sale; the reduce-only stop stayed, and left with ETH
        // flat, at the release, after the sale
        let at =
            |id: OrderStrategyId| heard.events.iter().position(|e| e.order_strategy_id == Some(id));
        let sale = child_on(heard, rb, ETH);
        assert!(at(sol_dip) < at(sale) && at(sale) < at(eth_stop), "{:?}", heard.events);
        assert_eq!(position(&engine, ETH), 0.0, "cash_gate {cash_gate}");
        assert!(engine.core.pending_of(SOL).is_empty() && engine.core.pending_of(ETH).is_empty());
        assert!(!heard.fills.iter().any(|f| f.fill.order_strategy_id == Some(sol_dip)));
    }
}

#[test]
fn a_new_rebalance_replaces_the_one_in_flight() {
    for cash_gate in LANES {
        let s = scenarios().into_iter().find(|s| s.name == "S7").expect("S7");
        let engine = s.run(cash_gate);
        let heard = &engine.strategy.heard;
        let (s7a, s7) = (heard.rebalances[0], heard.rebalances[1]);
        match ended_by(the_end(heard, s7a)) {
            Some(cause) => assert_eq!(cause, "user", "replaced: its user's end"),
            None => panic!("replaced ends Canceled, not {:?}", the_end(heard, s7a)),
        }
        // both asked in one hook and accepted at its boundary in that order: its one child (the BTC reduction) takes
        // the id after S7's and is heard cancelled
        let replaced = children(heard, s7a);
        assert_eq!(replaced, [s7.nth(1)], "cash_gate {cash_gate}");
        assert!(matches!(events(heard, replaced[0])[..], [OrderEventKind::Canceled { .. }]));
        assert!(child_fills(heard, s7a).is_empty(), "the replaced one fills nothing");
        let fills = terms(&child_fills(heard, s7));
        assert_eq!(
            fills,
            vec![
                (BTC.to_string(), -1, 0.0333, ts(2), 60_000.0),
                (SOL.to_string(), 1, 9.84, ts(2), 200.0),
            ],
            "cash_gate {cash_gate}"
        );
    }
}

/// What [`CancelOnFill`] cancels.
#[derive(Debug, Clone, Copy)]
enum CancelWhat {
    /// The rebalance, by its own id.
    Rebalance,
    /// The child that filled, by its id.
    Child,
    /// `cancel_all` of this symbol.
    All(&'static str),
}

/// The scenario strategy, and on a fill of a rebalance's child on `on` a cancel.
struct CancelOnFill {
    inner: RebalanceScenarioStrategy,
    on: &'static str,
    cancel: CancelWhat,
}

impl Strategy<OrderBrokerSimulator> for CancelOnFill {
    fn on_bar(&mut self, ctx: &mut OrderBrokerSimulator, bar: &vike_marketdata::Bar) {
        self.inner.on_bar(ctx, bar);
    }
    fn on_fill(&mut self, ctx: &mut OrderBrokerSimulator, fill: &Fill) {
        self.inner.on_fill(ctx, fill);
        let (Some(rb), Some(child)) = (fill.rebalance_strategy_id, fill.order_strategy_id) else {
            return;
        };
        if fill.symbol == self.on {
            match self.cancel {
                CancelWhat::Rebalance => OrderBroker::cancel(ctx, rb),
                CancelWhat::Child => OrderBroker::cancel(ctx, child),
                CancelWhat::All(symbol) => ctx.cancel_all(symbol),
            }
        }
    }
    fn on_order_event(&mut self, ctx: &mut OrderBrokerSimulator, event: &OrderEvent) {
        self.inner.on_order_event(ctx, event);
    }
}

#[test]
fn the_strategys_cancel_ends_the_rebalance_and_no_increase_is_sent() {
    let cancels = [CancelWhat::Rebalance, CancelWhat::Child, CancelWhat::All(BTC)];
    for cash_gate in LANES {
        for cancel in cancels {
            let s = the_example("rb");
            let strategy = CancelOnFill { inner: s.strategy(), on: BTC, cancel };
            let mut engine = StrategyEngine::new(s.series(), strategy, s.config(cash_gate));
            engine.run();
            let heard = &engine.strategy.inner.heard;
            let rb = heard.rebalances[0];
            let fills = terms(&child_fills(heard, rb));
            assert_eq!(
                fills,
                vec![(BTC.to_string(), -1, 0.0333, ts(2), 60_000.0)],
                "{cancel:?} cash_gate {cash_gate}"
            );
            assert_eq!(
                OrderBroker::position(
                    &engine.core,
                    engine.core.symbol(SOL).expect("a symbol of the run")
                ),
                0.0
            );
            match ended_by(the_end(heard, rb)) {
                Some(cause) => assert_eq!(cause, "user", "{cancel:?}"),
                None => panic!("{cancel:?}: {:?}", the_end(heard, rb)),
            }
        }
    }
}

#[test]
fn a_broken_request_is_one_denial_and_nothing_is_placed() {
    use vike_execution::rebalance::RebalanceBroken;
    let broken = [
        (
            request("rb", &[(BTC, 0.5), ("XRP", 0.5)]),
            RebalanceBroken::Undeclared { leg: Symbol::new("XRP") },
        ),
        (
            request("rb", &[(BTC, 0.5), (BTC, 0.5)]),
            RebalanceBroken::DuplicateLeg { leg: Symbol::new(BTC) },
        ),
    ];
    for cash_gate in LANES {
        for (r, refusal) in &broken {
            let words = &refusal.to_string();
            let s = RebalanceScenario { rebalances: vec![(1, r.clone())], ..owners_book("broken") };
            let engine = s.run(cash_gate);
            let heard = &engine.strategy.heard;
            let denial = RefusalOrderDenial::BrokenRebalance;
            let error = refusal.checked_error().unwrap_or_else(|| denial.error_code());
            let denied =
                OrderEventKind::Denied { error: vike_errors::NestedError::new(error), denial };
            let rb = heard.rebalances[0];
            assert_eq!(events(heard, rb), vec![&denied], "cash_gate {cash_gate}");
            assert!(child_fills(heard, rb).is_empty());
            assert!(heard.resting_after[0].is_empty());
            assert_eq!(
                engine.core.dropped.iter().filter(|d| crate::said(&d.reason) == *words).count(),
                1
            );
        }
    }
}

/// The stamp of a release decided at bar `decision`: the next bar's open, or this bar's close under
/// `InBarRules::fill_at_close`, stamped at the bar's end (the scenarios state their bar length): one instant.
fn release_ts(decision: usize) -> i64 {
    ts(decision + 1)
}

/// The children of the rebalance `rb` heard `Denied` (refused at their intake, or a leg its law sends nothing on):
/// `(id, denial)`.
fn denials(
    heard: &RebalanceScenarioHeard,
    rb: OrderStrategyId,
) -> Vec<(OrderStrategyId, RefusalOrderDenial)> {
    let of_rb = heard.events.iter().filter(|e| e.rebalance_strategy_id == Some(rb));
    of_rb
        .filter_map(|e| match (&e.kind, e.order_strategy_id) {
            (OrderEventKind::Denied { denial, .. }, Some(id)) => Some((id, *denial)),
            _ => None,
        })
        .collect()
}

/// The scenario's last rebalance against the pure law: its wave 1 is `plan`'s reductions on the book read at the
/// decision, its wave 2 `fit`'s orders on the book after the reductions' fills, both waves filled at one point.
///
/// Each act of the law that sends or denies a leg takes the mount's next id when the engine carries it, so the ids
/// after the rebalance's are its acts in the law's order (the scenario sends nothing after its last rebalance): the
/// plan's held legs (each `Denied`), its reductions, then the fit's denied legs, then its orders. That is how a
/// child is matched to the leg the law sent it on here, a refused one included (a refusal names no symbol).
fn assert_the_pure_law(s: &RebalanceScenario, cash_gate: bool) {
    let what = format!("{} cash_gate {cash_gate}", s.name);
    let engine = s.run(cash_gate);
    let heard = &engine.strategy.heard;
    let (decision, _) = s.rebalances.last().expect("a rebalance");
    let rb = *heard.rebalances.last().expect("its id");
    let plan_book = heard.plan_books.last().expect("its book");
    let planned = plan(plan_book).expect("planned");
    let symbols: Vec<&str> = s.symbols.iter().map(|x| x.name).collect();
    let at = release_ts(*decision);
    let fills = child_fills(heard, rb);
    let (wave1, wave2): (Vec<&RebalanceScenarioFill>, Vec<&RebalanceScenarioFill>) =
        fills.iter().copied().partition(|f| reduces(&symbols, f));
    let denied = denials(heard, rb);
    let refused = |id: OrderStrategyId| denied.iter().any(|(d, _)| *d == id);
    // the rebalance's own children in id order are its acts in the law's order: read off its events, not counted from
    // its id, since another rebalance's child can take an id between them (S7's replaced one takes the next)
    let mut acts = children(heard, rb);
    acts.sort_by_key(|id| id.get());
    let act = |k: usize| acts[k - 1];
    let reductions_from = 1 + planned.held.len();
    // wave 1 as sent (at the boundary after the hook, so read off its own fills and end, by its id): each reduction
    // fills on its leg and side, for EXACTLY its quantity, whole (`Filled`) or up to the volume cap, whose `dropped` row
    // holds exactly the rest (`Canceled` in the cap's words); or its intake refused it
    let cap = RefusalOrderDenial::VolumeCap.to_string();
    for (order, k) in planned.reductions.iter().zip(reductions_from..) {
        let child = act(k);
        if refused(child) {
            continue;
        }
        let of_child: Vec<&&RebalanceScenarioFill> =
            wave1.iter().filter(|f| f.fill.order_strategy_id == Some(child)).collect();
        let on_terms =
            of_child.iter().all(|f| leg_of(f) == order.leg.as_str() && f.fill.side == order.side);
        assert!(!of_child.is_empty() && on_terms, "{what}: {order:?} as {child}: {of_child:?}");
        let filled: f64 = of_child.iter().map(|f| f.fill.size).sum();
        match events(heard, child).last() {
            Some(OrderEventKind::Filled) => {
                assert_eq!(filled, order.quantity, "{what}: {order:?} as {child}");
            }
            Some(OrderEventKind::Canceled {
                cause: vike_model::events::CancelCause::VolumeCap,
                ..
            }) => {
                let rest = order.quantity - filled;
                let cut = engine.core.dropped.iter().any(|d| {
                    (crate::said(&d.reason).as_str(), d.symbol.as_str(), d.size)
                        == (cap.as_str(), order.leg.as_str(), rest)
                });
                assert!(
                    cut,
                    "{what}: {order:?} as {child}: {rest} cut in {:?}",
                    engine.core.dropped
                );
            }
            other => panic!("{what}: {order:?} as {child} ended {other:?}"),
        }
    }
    for f in &wave1 {
        let leg = leg_of(f);
        let order = planned.reductions.iter().find(|o| o.leg.as_str() == leg).expect("planned");
        assert_eq!((f.fill.side, f.fill.timestamp), (order.side, at), "{what}");
        assert!(f.fill.size > 0.0 && f.fill.size <= order.quantity, "{what}: {f:?}");
    }
    // the fit's book: the plan's, after the reductions' last fill, every leg at the release point's price, and the
    // free cash the engine reads (the equity less the holdings, by the law's one function)
    let price_at = |name: &str| {
        let bars = &s.symbols[slot(&symbols, name)].bars;
        if s.fill_at_close { bars[*decision].close } else { bars[*decision + 1].open }
    };
    let mut fit_book: RebalanceBook = plan_book.clone();
    if let Some(last) = wave1.last() {
        fit_book.equity = last.equity;
        let mut holdings: Vec<RebalanceHolding> = symbols
            .iter()
            .zip(&last.positions)
            .map(|(&name, &position)| RebalanceHolding {
                symbol: Symbol::new(name),
                value: ContractValue::linear(1.0),
                price: price_at(name),
                position,
                committed: 0.0,
                rate: 1.0,
            })
            .collect();
        fit_book.free_cash = rebalance_free_cash(last.equity, &mut holdings);
        for leg in &mut fit_book.legs {
            leg.position = last.positions[slot(&symbols, leg.leg.as_str())];
        }
    }
    for leg in &mut fit_book.legs {
        leg.price = price_at(leg.leg.as_str());
    }
    // a flip whose close did not reach flat sends no open (the law's release)
    let leg_row = |leg: Symbol| fit_book.legs.iter().find(|l| l.leg == leg).expect("a leg");
    let wanted: Vec<_> = planned
        .increases
        .iter()
        .filter(|o| {
            leg_row(o.leg).position.abs() <= 1e-12
                || !planned.reductions.iter().any(|r| r.leg == o.leg)
        })
        .copied()
        .collect();
    let fitted = fit(&fit_book, &wanted).expect("fitted");
    let sent: Vec<(String, i32, f64)> =
        wave2.iter().map(|f| (leg_of(f), f.fill.side, f.fill.size)).collect();
    let denied_from = reductions_from + planned.reductions.len();
    let orders_from = denied_from + fitted.denied.len();
    // a fitted child a rule refused at its intake is sent and fills nothing
    let want: Vec<(String, i32, f64)> = fitted
        .orders
        .iter()
        .zip(orders_from..)
        .filter(|&(_, k)| !refused(act(k)))
        .map(|(o, _)| (o.leg.as_str().to_string(), o.side, o.quantity))
        .collect();
    assert_eq!(sent, want, "{what}: wave 2 against the fit {fitted:?}");
    for f in &wave2 {
        let price = leg_row(Symbol::new(&leg_of(f))).price;
        assert_eq!((f.fill.timestamp, f.fill.price), (at, price), "{what}: {f:?}");
        let fee = f.fill.size * f.fill.price * s.taker_commission;
        assert!((f.fill.commission - fee).abs() <= fee * 1e-12, "{what}: fee {f:?}");
    }
    let held = planned.held.iter().zip(1..).chain(fitted.denied.iter().zip(denied_from..));
    for (leg, k) in held {
        let heard_it = denied.contains(&(act(k), leg.denial));
        assert!(heard_it, "{what}: {leg:?} as {} in {denied:?}", act(k));
    }
    assert!(
        matches!(the_end(heard, rb), OrderEventKind::Filled | OrderEventKind::Canceled { .. }),
        "{what}"
    );
}

#[test]
fn every_scenario_sends_what_the_pure_plan_and_fit_give() {
    for s in scenarios() {
        for cash_gate in LANES {
            assert_the_pure_law(&s, cash_gate);
        }
    }
}

#[test]
fn the_scenarios_exercise_what_they_name() {
    let by_name = |name: &str| scenarios().into_iter().find(|s| s.name == name).expect("named");
    // S2: every increase cut by the cash
    let engine = by_name("S2").run(false);
    let heard = &engine.strategy.heard;
    let cut = |e: &OrderEventKind| ended_by(e) == Some("node");
    assert!(cut(the_end(heard, heard.rebalances[0])));
    // S3: the sale filled in part, the buy cut on what it raised
    let engine = by_name("S3").run(false);
    let heard = &engine.strategy.heard;
    let sale = child_fills(heard, heard.rebalances[0])[0].fill.size;
    assert!((sale - 0.01).abs() < 1e-12, "{sale}");
    // S4: the stopped account refuses the sale, and nothing is bought with no proceeds. The plan holds no leg, so
    // its one reduction (BTC's) takes the id after the rebalance's, and the fit's one denied leg (SOL's) the next
    // (`assert_the_pure_law`'s order)
    let engine = by_name("S4").run(false);
    let heard = &engine.strategy.heard;
    let rb = heard.rebalances[0];
    assert!(child_fills(heard, rb).is_empty());
    let refused = denials(heard, rb);
    let btc = rb.nth(1);
    let sale_refused =
        refused.iter().any(|&(id, d)| id == btc && d != RefusalOrderDenial::CashOverbuy);
    assert!(sale_refused, "{refused:?}");
    assert!(refused.contains(&(rb.nth(2), RefusalOrderDenial::CashOverbuy)), "{refused:?}");
    // S8: at the decision bar's close, stamped at its end and made at a close, on both lanes
    for cash_gate in LANES {
        let engine = by_name("S8").run(cash_gate);
        let heard = &engine.strategy.heard;
        let fills = child_fills(heard, heard.rebalances[0]);
        let at_close = |f: &&RebalanceScenarioFill| {
            f.fill.timestamp == ts(2) && f.fill.mode == vike_model::FillMode::Close
        };
        assert!(fills.len() == 2 && fills.iter().all(at_close), "{fills:?}");
    }
}

/// **A modify of a rebalance's child is refused, and the child keeps its terms** (the owner's ruling of 2026-11-30,
/// (а)): S9's strategy resizes the ETH reduction in the BTC reduction's fill. It hears ONE `ModifyDenied` under the
/// child's id in `RefusalOrderDenial::RebalanceChild`'s words, the refusal keeps a `dropped` row as every modify refusal
/// does, and the child fills its planned size: the run is the run without the modify.
#[test]
fn a_modify_of_a_child_is_refused_and_the_child_keeps_its_terms() {
    let s9 = || scenarios().into_iter().find(|s| s.name == "S9").expect("S9");
    for cash_gate in LANES {
        let engine = s9().run(cash_gate);
        let heard = &engine.strategy.heard;
        let rb = heard.rebalances[0];
        let denial = RefusalOrderDenial::RebalanceChild;
        let refused = OrderEventKind::ModifyDenied {
            error: vike_errors::NestedError::new(denial.error_code()),
            denial,
        };
        let eth_child = child_on(heard, rb, ETH);
        assert_eq!(events(heard, eth_child).iter().filter(|e| ***e == refused).count(), 1);
        let rows = engine
            .core
            .dropped
            .iter()
            .filter(|d| crate::said(&d.reason) == denial.to_string())
            .count();
        assert_eq!(rows, 1, "cash_gate {cash_gate}");
        let unmodified = RebalanceScenario { modifies: Vec::new(), ..s9() }.run(cash_gate);
        let plain = &unmodified.strategy.heard;
        assert_eq!(
            terms(&child_fills(heard, rb)),
            terms(&child_fills(plain, plain.rebalances[0])),
            "cash_gate {cash_gate}"
        );
        let eth = child_fills(heard, rb).into_iter().find(|f| f.fill.symbol == ETH);
        assert_eq!(eth.map(|f| f.fill.size), Some(0.5), "the child filled its planned size");
    }
}
