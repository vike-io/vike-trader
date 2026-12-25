//! The spot (cash) law, backtest side: on a symbol listed in [`vike_simulator::StrategyEngineConfig::cash_symbols`]
//! a SELL never sells more than the long holds less the sells already out, refused at the submit in
//! the live engine's own words: the ONE rule `vike_risk::cash_oversell_refusal` that
//! `Engine::cash_oversell_denial` asks. Pinned:
//!
//! 1. a sell past the long is refused, a sell within it rests, and a close whose base a resting sell
//!    already holds is refused too; nothing opens a short;
//! 2. a spot ladder's exits are RELEASED: the stop and the targets each cover the long, and the group
//!    claims its largest set once (`vike_execution::ContingencyBook::linked_exits`), while a plain sell
//!    beside them finds nothing free;
//! 3. a margin run (no symbol listed) sells past the long as before and goes short;
//! 4. under the opt-in latency model a quote counts as the account sees it: a submit or a
//!    modify still in flight holds its new size, so a raise past the long and a second quote beside
//!    it are refused before either reaches the book;
//! 5. a BUY past the free cash is refused at the submit by the live paper engine's law
//!    (`vike_risk::cash_free`, `vike_risk::cash_overbuy_refusal`): its fee in its cost, the buys already out and a
//!    derivative's margin off the cash (a buy in flight and a resting quote among the buys out), a modify that
//!    makes it dearer (a larger size or a higher limit) denied whole, and a rebalance beside a derivative buys
//!    within it.

use vike_fills::latency::LatencyModelKind;
use vike_marketdata::{Bar, TickQuote};
use vike_model::{
    Fill, LadderSpec, LadderTarget, OrderBroker, OrderEvent, OrderEventKind, OrderKind,
    OrderPlacement, OrderStrategyId, RefusalOrderDenial, Strategy,
};
use vike_simulator::{OrderBrokerSimulator, StrategyEngine, StrategyEngineConfig};

use crate::stop_limit_law::{FLAT, SYM, bar, params};
use vike_model::SymbolId;

type Act = Box<dyn Fn(&mut OrderBrokerSimulator)>;
type Step = (usize, Act);

/// One action at one bar index.
fn step(at: usize, act: impl Fn(&mut OrderBrokerSimulator) + 'static) -> Step {
    (at, Box::new(act))
}

/// Runs each step from its bar's `on_bar`, and records every fill and every modify denied.
struct Steps {
    steps: Vec<Step>,
    fills: Vec<Fill>,
    modify_denied: Vec<RefusalOrderDenial>,
}

impl Strategy<OrderBrokerSimulator> for Steps {
    fn on_bar(&mut self, ctx: &mut OrderBrokerSimulator, _bar: &Bar) {
        for (at, act) in &self.steps {
            if *at == ctx.index {
                act(ctx);
            }
        }
    }
    fn on_fill(&mut self, _context: &mut OrderBrokerSimulator, fill: &Fill) {
        self.fills.push(fill.clone());
    }
    fn on_order_event(&mut self, _context: &mut OrderBrokerSimulator, event: &OrderEvent) {
        if let OrderEventKind::ModifyDenied { denial, .. } = event.kind {
            self.modify_denied.push(denial);
        }
    }
}

fn script(steps: Vec<Step>) -> Steps {
    Steps { steps, fills: Vec::new(), modify_denied: Vec::new() }
}

fn run(cash: bool, steps: Vec<Step>) -> StrategyEngine<Steps> {
    run_funded(cash, params().cash, steps)
}

fn run_funded(cash: bool, funds: f64, steps: Vec<Step>) -> StrategyEngine<Steps> {
    run_rows(cash, funds, &[FLAT; 4], steps)
}

/// A bar a second of `rows` (`[open, high, low, close]`).
fn run_rows(cash: bool, funds: f64, rows: &[[f64; 4]], steps: Vec<Step>) -> StrategyEngine<Steps> {
    let cash_symbols = if cash { vec![SYM.to_string()] } else { Vec::new() };
    let p = StrategyEngineConfig { cash_symbols, cash: funds, ..params() };
    let bars = rows.iter().zip(1..).map(|(&row, i)| bar(1_000 * i, row)).collect();
    let mut engine = StrategyEngine::new(vec![(SYM.into(), bars)], script(steps), p);
    engine.run();
    engine
}

/// The id the run minted `n`-th (from 1).
fn id(n: u64) -> OrderStrategyId {
    OrderStrategyId::new(n).expect("an id is never zero")
}

fn refused(free: &str, sells: &str) -> String {
    format!(
        "a spot account cannot sell more than it holds: it has {free}, this sells {sells}; nothing was sent"
    )
}

fn overbought(free: &str, costs: &str) -> String {
    format!(
        "a spot account cannot buy more than its free cash pays for, the commission included: it has {free}, this costs {costs}; nothing was sent"
    )
}

fn reasons(engine: &StrategyEngine<Steps>) -> Vec<String> {
    engine.core.dropped.iter().map(|d| crate::said(&d.reason)).collect()
}

/// Long 1 at 100, then a market sell of 2 and a limit sell of 1 at 110, then a close.
fn oversell_script() -> Vec<Step> {
    vec![
        step(0, |b| b.submit(SYM, 1, 1.0, 0.0, true, None)),
        step(1, |b| {
            b.submit(SYM, -1, 2.0, 0.0, true, None);
            b.submit_limit(SYM, -1, 1.0, 110.0, 0.0, true, None);
        }),
        step(2, |b| b.submit_close(SYM)),
    ]
}

#[test]
fn a_spot_sell_past_the_long_is_refused_in_the_live_engines_words() {
    let engine = run(true, oversell_script());
    assert_eq!(
        reasons(&engine),
        vec![refused("1", "2"), refused("0", "1")],
        "the sell of 2, the close"
    );
    let fills: Vec<(i32, f64)> = engine.strategy.fills.iter().map(|f| (f.side, f.size)).collect();
    assert_eq!(fills, vec![(1, 1.0)], "only the buy filled");
    assert_eq!(engine.core.position_of(SYM).size, 1.0, "never short");
    let resting: Vec<(OrderKind, i32, f64)> =
        engine.core.pending_of(SYM).iter().map(|o| (o.kind, o.side, o.size)).collect();
    assert_eq!(resting, vec![(OrderKind::Limit, -1, 1.0)], "the sell within the long rests");
}

/// **Each refusal carries the time of the bar it was refused in** (decision 0078's amendment of 2026-11-19): the sell
/// of 2 at the second bar's open, the close at the third's, aligned with `dropped` by index, in the engine and in the
/// run's result alike.
#[test]
fn each_refusal_carries_the_time_of_its_bar() {
    let cash_symbols = vec![SYM.to_string()];
    let p = StrategyEngineConfig { cash_symbols, ..params() };
    let bars = (0..4).map(|i| bar(1_000 * (i + 1), FLAT)).collect();
    let steps = script(oversell_script());
    let mut engine = StrategyEngine::new(vec![(SYM.into(), bars)], steps, p);
    let result = engine.run();
    assert_eq!(engine.core.dropped_at, vec![2_000, 3_000]);
    let simulator = result.simulator().expect("a backtest's record");
    assert_eq!((simulator.dropped.len(), &simulator.dropped_at), (2, &vec![2_000, 3_000]));
}

/// **A run that states its bar length judges a bar step's orders at the bar's CLOSE**, where the step decided and the
/// live core judges them (`bar_step_close`): the same two refusals, each a bar's length after its open, and the buy
/// still fills at the next bar's open, as above.
#[test]
fn a_bar_steps_refusal_carries_its_bars_close_where_the_run_states_its_length() {
    let cash_symbols = vec![SYM.to_string()];
    let inputs = vike_simulator::Inputs { bar_ms: 1_000, series: Vec::new() };
    let p = StrategyEngineConfig { cash_symbols, inputs, ..params() };
    let bars = (0..4).map(|i| bar(1_000 * (i + 1), FLAT)).collect();
    let mut engine = StrategyEngine::new(vec![(SYM.into(), bars)], script(oversell_script()), p);
    engine.run();
    assert_eq!(engine.core.dropped_at, vec![3_000, 4_000]);
    let fills: Vec<(i64, i32, f64)> =
        engine.strategy.fills.iter().map(|f| (f.timestamp, f.side, f.size)).collect();
    assert_eq!(fills, vec![(2_000, 1, 1.0)], "the buy fills at the next open");
}

/// On 100 of cash at a price of 100 and the taker's 0.2%: a buy of 1 costs 100.2 with its fee, a buy of
/// 0.99 costs 99.198.
fn overbuy_script() -> Vec<Step> {
    vec![
        step(0, |b| b.submit(SYM, 1, 1.0, 0.0, true, None)),
        step(1, |b| b.submit(SYM, 1, 0.99, 0.0, true, None)),
    ]
}

#[test]
fn a_spot_buy_past_the_free_cash_is_refused_with_its_fee_in_it() {
    let engine = run_funded(true, 100.0, overbuy_script());
    assert_eq!(reasons(&engine), vec![overbought("100.00", "100.20")], "the buy of 1");
    let fills: Vec<(i32, f64)> = engine.strategy.fills.iter().map(|f| (f.side, f.size)).collect();
    assert_eq!(fills, vec![(1, 0.99)], "the buy the cash pays for filled");
    assert!(engine.core.cash >= 0.0, "spot cash never goes below zero: {}", engine.core.cash);
}

/// Runs each step once per bar INDEX, however many symbols the step fans `on_bar` out to, and records every fill.
struct OncePerIndex {
    steps: Vec<Step>,
    done: Vec<usize>,
    fills: Vec<Fill>,
}

impl Strategy<OrderBrokerSimulator> for OncePerIndex {
    fn on_bar(&mut self, ctx: &mut OrderBrokerSimulator, _bar: &Bar) {
        if self.done.contains(&ctx.index) {
            return;
        }
        self.done.push(ctx.index);
        for (at, act) in &self.steps {
            if *at == ctx.index {
                act(ctx);
            }
        }
    }
    fn on_fill(&mut self, _context: &mut OrderBrokerSimulator, fill: &Fill) {
        self.fills.push(fill.clone());
    }
}

/// **A run that also trades a derivative judges a spot buy against its FREE cash**, not its whole cash: on 1000, a
/// perpetual short of 5 at 100 (fee 1.0) leaves 1499 of cash, of which the short's proceeds (500) and its margin at the
/// full rate (500) are not free, so 499 is. A spot buy of 5 (501.00 with its fee) is refused, one of 4 (400.80) fills.
#[test]
fn a_spot_buy_beside_a_derivative_is_judged_against_the_cash_its_margin_leaves() {
    const PERP: &str = "PERP";
    let p = StrategyEngineConfig { cash_symbols: vec![SYM.to_string()], cash: 1_000.0, ..params() };
    let bars: Vec<Bar> = (0..4).map(|i| bar(1_000 * (i + 1), FLAT)).collect();
    let steps = vec![
        step(0, |b| b.submit(PERP, -1, 5.0, 0.0, true, None)),
        step(1, |b| b.submit(SYM, 1, 5.0, 0.0, true, None)),
        step(2, |b| b.submit(SYM, 1, 4.0, 0.0, true, None)),
    ];
    let strategy = OncePerIndex { steps, done: Vec::new(), fills: Vec::new() };
    let mut engine =
        StrategyEngine::new(vec![(SYM.into(), bars.clone()), (PERP.into(), bars)], strategy, p);
    engine.run();
    let reasons: Vec<String> = engine.core.dropped.iter().map(|d| crate::said(&d.reason)).collect();
    assert_eq!(reasons, vec![overbought("499.00", "501.00")], "the spot buy of 5");
    let fills: Vec<(&str, i32, f64)> =
        engine.strategy.fills.iter().map(|f| (f.symbol.as_str(), f.side, f.size)).collect();
    assert_eq!(fills, vec![(PERP, -1, 5.0), (SYM, 1, 4.0)]);
}

/// **A spot limit buy is judged at its submit against the buys already out** (live's `cash_overbuy_denial`): on 1000,
/// resting buys of 3 at 95, 90 and 85 (810) leave 190 free, so 3 at 80 (240.48 with the taker's fee) is refused at once;
/// the buys at 90 and 85 are cancelled before the price reaches 80, and only the buy at 95 fills.
#[test]
fn a_spot_limit_buy_past_the_buys_out_is_refused_at_its_submit() {
    let limit = |price: f64| {
        move |b: &mut OrderBrokerSimulator| {
            b.place(SymbolId::OWN, "", 1, 3.0, OrderPlacement::Limit { price }, false);
        }
    };
    let steps = vec![
        step(0, limit(95.0)),
        step(0, limit(90.0)),
        step(0, limit(85.0)),
        step(0, limit(80.0)),
        step(2, |b| {
            OrderBroker::cancel(b, id(2));
            OrderBroker::cancel(b, id(3));
        }),
    ];
    let rows = [FLAT, [100.0, 100.0, 94.0, 96.0], [96.0; 4], [96.0, 96.0, 79.0, 82.0], [82.0; 4]];
    let engine = run_rows(true, 1_000.0, &rows, steps);
    assert_eq!(reasons(&engine), vec![overbought("190.00", "240.48")], "the buy at 80");
    let fills: Vec<(i32, f64, f64)> =
        engine.strategy.fills.iter().map(|f| (f.side, f.size, f.price)).collect();
    assert_eq!(fills, vec![(1, 3.0, 95.0)], "only the buy at 95");
}

/// **A modify that makes a spot buy dearer is judged as a new buy** (live's `gate_modify`): on 1000, a resting buy of
/// 3 at 90 raised to 12 costs 1082.16 with the taker's fee against 1000 free (its own 270 left out), so the modify is
/// denied and the order keeps its 3, which fill at 90.
#[test]
fn a_modify_that_makes_a_spot_buy_dearer_is_denied_whole() {
    let steps = vec![
        step(0, |b| {
            b.place(SymbolId::OWN, "", 1, 3.0, OrderPlacement::Limit { price: 90.0 }, false);
        }),
        step(1, |b| OrderBroker::modify(b, id(1), Some(12.0), None, None)),
    ];
    let rows = [FLAT, FLAT, [100.0, 100.0, 89.0, 90.0], [90.0; 4]];
    let engine = run_rows(true, 1_000.0, &rows, steps);
    assert_eq!(engine.strategy.modify_denied, vec![RefusalOrderDenial::CashOverbuy]);
    assert_eq!(reasons(&engine), vec![overbought("1000.00", "1082.16")], "the raise to 12");
    let fills: Vec<(i32, f64, f64)> =
        engine.strategy.fills.iter().map(|f| (f.side, f.size, f.price)).collect();
    assert_eq!(fills, vec![(1, 3.0, 90.0)], "the buy at its own size");
}

/// **A modify that RAISES a spot buy's limit is judged as a new buy too**: on 1000, a resting buy of 10 at 90 raised to
/// 101 costs 1012.02 with the taker's fee against 1000 free (its own 900 left out), so the modify is denied and the
/// order keeps its limit, filling at 90.
#[test]
fn a_modify_that_raises_a_spot_buys_limit_is_denied_whole() {
    let steps = vec![
        step(0, |b| {
            b.place(SymbolId::OWN, "", 1, 10.0, OrderPlacement::Limit { price: 90.0 }, false);
        }),
        step(1, |b| OrderBroker::modify(b, id(1), None, Some(101.0), None)),
    ];
    let rows = [FLAT, FLAT, [100.0, 100.0, 89.0, 90.0], [90.0; 4]];
    let engine = run_rows(true, 1_000.0, &rows, steps);
    assert_eq!(engine.strategy.modify_denied, vec![RefusalOrderDenial::CashOverbuy]);
    assert_eq!(reasons(&engine), vec![overbought("1000.00", "1012.02")], "the raise to 101");
    let fills: Vec<(i32, f64, f64)> =
        engine.strategy.fills.iter().map(|f| (f.side, f.size, f.price)).collect();
    assert_eq!(fills, vec![(1, 10.0, 90.0)], "the buy at its own limit");
}

/// **A rebalance sizes a spot buy on the free cash the spot buy rule then judges it by**: `leverage` 5 under
/// `clamp_to_leverage` arms no gate, so both hold a perpetual's margin at the full price
/// (`vike_risk::cash_margin_rate`), never at `1 / leverage`. On 1000, a short of 5 at 100 (fee 1.0) leaves 499 free;
/// the rebalance to the spot symbol at weight 1 buys within it, and nothing is refused.
#[test]
fn a_rebalance_beside_a_derivative_buys_what_the_spot_rule_admits() {
    const PERP: &str = "PERP";
    let p = StrategyEngineConfig {
        cash_symbols: vec![SYM.to_string()],
        cash: 1_000.0,
        leverage: Some(5.0),
        clamp_to_leverage: true,
        ..params()
    };
    let bars: Vec<Bar> = (0..4).map(|i| bar(1_000 * (i + 1), FLAT)).collect();
    let steps = vec![
        step(0, |b| b.submit(PERP, -1, 5.0, 0.0, true, None)),
        step(1, |b| {
            b.rebalance(crate::rebalance_scenarios::request("to spot", &[(SYM, 1.0)]));
        }),
    ];
    let strategy = OncePerIndex { steps, done: Vec::new(), fills: Vec::new() };
    let mut engine =
        StrategyEngine::new(vec![(SYM.into(), bars.clone()), (PERP.into(), bars)], strategy, p);
    engine.run();
    let reasons: Vec<String> = engine.core.dropped.iter().map(|d| crate::said(&d.reason)).collect();
    assert!(reasons.is_empty(), "nothing refused: {reasons:?}");
    let spot = engine.strategy.fills.iter().filter(|f| f.symbol.as_str() == SYM);
    let bought: f64 = spot.map(|f| f.size).sum();
    assert!(bought > 4.9 && bought * 100.0 * 1.002 <= 499.0, "bought {bought} within the 499 free");
}

#[test]
fn a_margin_run_buys_past_its_cash_as_before() {
    let engine = run_funded(false, 100.0, overbuy_script());
    assert!(engine.core.dropped.is_empty(), "nothing refused: {:?}", engine.core.dropped);
    let fills: Vec<(i32, f64)> = engine.strategy.fills.iter().map(|f| (f.side, f.size)).collect();
    assert_eq!(fills, vec![(1, 1.0), (1, 0.99)]);
}

#[test]
fn a_margin_run_sells_past_the_long_as_before() {
    let engine = run(false, oversell_script());
    assert!(engine.core.dropped.is_empty(), "nothing refused: {:?}", engine.core.dropped);
    let fills: Vec<(i32, f64)> = engine.strategy.fills.iter().map(|f| (f.side, f.size)).collect();
    // the buy, the sell of 2 (short 1), then the close of that short
    assert_eq!(fills, vec![(1, 1.0), (-1, 2.0), (1, 1.0)]);
}

#[test]
fn a_spot_ladders_exits_are_released_as_one_claim() {
    let ladder = LadderSpec {
        venue: vike_model::Venue::Sim,
        symbol: SYM.into(),
        side: 1,
        qty: 3.0,
        entry_price: None,
        stop_loss: 95.0,
        targets: vec![
            LadderTarget { price: 110.0, qty: 1.0 },
            LadderTarget { price: 120.0, qty: 2.0 },
        ],
        account: None,
    };
    let steps = vec![
        step(0, move |b| assert_eq!(b.submit_ladder(&ladder).len(), 4)),
        // the exits rest from the entry's fill: a plain sell beside them finds nothing free
        step(1, |b| b.submit_limit(SYM, -1, 1.0, 130.0, 0.0, true, None)),
    ];
    let engine = run(true, steps);
    let resting: Vec<(OrderKind, Option<f64>, f64)> =
        engine.core.pending_of(SYM).iter().map(|o| (o.kind, o.price, o.size)).collect();
    assert_eq!(
        resting,
        vec![
            (OrderKind::Stop, Some(95.0), 3.0),
            (OrderKind::Limit, Some(110.0), 1.0),
            (OrderKind::Limit, Some(120.0), 2.0),
        ],
        "the stop and both targets, each covering the long of 3"
    );
    assert_eq!(reasons(&engine), vec![refused("0", "1")], "only the plain sell beside them");
}

/// Runs each `(tick ts, action)` from that quote's `on_tick_quote`.
struct TickSteps(Vec<(i64, Act)>);

impl Strategy<OrderBrokerSimulator> for TickSteps {
    fn on_tick_quote(&mut self, ctx: &mut OrderBrokerSimulator, q: &TickQuote) {
        for (at, act) in &self.0 {
            if *at == q.timestamp {
                act(ctx);
            }
        }
    }
}

#[test]
fn a_quote_in_flight_counts_at_its_new_size() {
    // a long of 2 bought at 1000 lands at 1015 and fills at 1020 (an inherent order: no id); at 1030 a quote "a"
    // (id 1) sells 1 at 110, raised to 2 at 1035, both still in flight (15 ms) when the 1040 actions are judged
    fn a() -> vike_model::OrderStrategyId {
        vike_model::OrderStrategyId::new(1).expect("the run's first id")
    }
    let act = |at: i64, f: fn(&mut OrderBrokerSimulator)| (at, Box::new(f) as Act);
    let steps = TickSteps(vec![
        act(1_000, |b| b.submit(SYM, 1, 2.0, 0.0, true, None)),
        act(1_030, |b| {
            b.place(SymbolId::OWN, "a", -1, 1.0, OrderPlacement::Limit { price: 110.0 }, false);
        }),
        act(1_035, |b| b.modify(a(), Some(2.0), None, None)),
        act(1_040, |b| {
            b.modify(a(), Some(3.0), None, None); // past the long of 2
            // beside "a" at 2: nothing is free
            b.place(SymbolId::OWN, "b", -1, 1.0, OrderPlacement::Limit { price: 111.0 }, false);
        }),
    ]);
    let p = StrategyEngineConfig {
        cash_symbols: vec![SYM.to_string()],
        latency_model: Some(LatencyModelKind::constant(15_000_000, 0)),
        quotes_maker: true,
        ..params()
    };
    let tape: Vec<_> = [1_000, 1_020, 1_030, 1_035, 1_040, 1_100]
        .into_iter()
        .map(|ts| vike_simulator::test_support::quote(SYM, ts, 99.0, 100.0, 1_000.0, 1_000.0))
        .collect();
    let mut engine = StrategyEngine::new(vec![(SYM.into(), Vec::new())], steps, p);
    engine.run_ticks(&[(SYM.to_string(), tape)]);
    assert_eq!(engine.core.position_of(SYM).size, 2.0, "the long of 2 filled");
    let why: Vec<String> = engine.core.dropped.iter().map(|d| crate::said(&d.reason)).collect();
    assert_eq!(
        why,
        vec![refused("2", "3"), refused("0", "1")],
        "the raise past 2, the second quote"
    );
}

/// **A spot buy's buys out count a buy in flight and a resting quote** (live's `cash_overbuy_denial` counts every live
/// buy): on 1000, a quote "a" buys 6 at 98 (588) at 1000 and is in flight (15 ms) when a buy of 5 at 97 (485.97 with the
/// taker's fee) is judged at 1005, so 412 is free and it is refused; at 1030 "a" rests as a quote and a buy of 5 at 96
/// (480.96) finds the same 412.
#[test]
fn a_spot_buy_counts_a_buy_in_flight_and_a_resting_quote_as_out() {
    fn buy(b: &mut OrderBrokerSimulator, tag: &str, qty: f64, price: f64) {
        b.place(SymbolId::OWN, tag, 1, qty, OrderPlacement::Limit { price }, false);
    }
    let act = |at: i64, f: fn(&mut OrderBrokerSimulator)| (at, Box::new(f) as Act);
    let steps = TickSteps(vec![
        act(1_000, |b| buy(b, "a", 6.0, 98.0)),
        act(1_005, |b| buy(b, "", 5.0, 97.0)),
        act(1_030, |b| buy(b, "", 5.0, 96.0)),
    ]);
    let p = StrategyEngineConfig {
        cash_symbols: vec![SYM.to_string()],
        cash: 1_000.0,
        latency_model: Some(LatencyModelKind::constant(15_000_000, 0)),
        quotes_maker: true,
        ..params()
    };
    let tape: Vec<_> = [1_000, 1_005, 1_020, 1_030, 1_100]
        .into_iter()
        .map(|ts| vike_simulator::test_support::quote(SYM, ts, 99.0, 100.0, 1_000.0, 1_000.0))
        .collect();
    let mut engine = StrategyEngine::new(vec![(SYM.into(), Vec::new())], steps, p);
    engine.run_ticks(&[(SYM.to_string(), tape)]);
    let why: Vec<String> = engine.core.dropped.iter().map(|d| crate::said(&d.reason)).collect();
    assert_eq!(
        why,
        vec![overbought("412.00", "485.97"), overbought("412.00", "480.96")],
        "the buy beside the quote in flight, the buy beside it resting"
    );
    assert_eq!(engine.core.position_of(SYM).size, 0.0, "nothing filled");
}
