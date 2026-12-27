//! A PORTFOLIO run (`StrategyEngine::new_mounted`): several strategy files over ONE `OrderBrokerSimulator`,
//! each hearing its own bars, fills and order ends, in the live drain's order (`crates/vike-simulator/src/mounted.rs`'s
//! module doc).
//!
//! What each test pins:
//!
//! - ONE mount over every slot IS the plain run, bit for bit (the record, `dropped`, the closed rows, the
//!   ledger log and every hook the strategy heard with what it read), for a moving-average strategy that
//!   labels nothing and for one that modifies, cancels, places groups, exit legs and at-close orders
//!   through the order seam by the ids its places returned, under a fee schedule, a volume cap and in-bar
//!   rules; and that mount's book is the account's: its rows the positions bit for bit, its closed trades
//!   the record's, its PnL the account's;
//! - each mount books its own fills (its rows, the closed trades it reads and reports, its PnL curve),
//!   the account nets them, and with every fill a mount's the residual is nothing;
//! - each mount mints its own ids from 1, so two mounts hold the same id number for two orders: each hears
//!   its own order's fill and end under the id it holds, and a cancel by id reaches its own order alone;
//! - an order placed with no label fills under its id, and reaches the mount that placed it alone, on a
//!   slot both trade;
//! - a mount's leverage cap (rule v3) is judged on its own book (a sibling's holding does not count, a
//!   sibling with no cap is unaffected), the covered reduce passes, each refusal counted for its report; a
//!   reversal is netted on the order's row; a mount closes its own position whatever the account holds
//!   and cannot "reduce" a sibling's; the orders of one hook are summed in the order judged; a reduce-only
//!   order is judged on its STATED size unless it covers the mount's own row (a stop sent beside its entry
//!   counts it); a modify as its whole order, a newly named price on all it rests, a parked child's with its
//!   parent; a timed order at its release, ending as live's (unheard: an inherent verb's order has no id),
//!   its refusal leaving the mount's list leg filed under its id; an order list as one order: an OTO child
//!   with its parent when the list is placed (on both bar lanes), each leg at its own price, OCO legs as
//!   alternatives, a far take-profit no exposure; a combo as one unit; an order priced through the market
//!   at the market;
//! - an order-list leg placed with no label is filed under its mount's id like any other: its fill reaches
//!   and books into its own mount, and the mount's cancel of that id reaches it, never a sibling's leg of the
//!   same id number;
//! - a mount's loss budget latches it alone, before it steps: its orders cancelled (each end heard under
//!   its id), with `Flatten` its own book closed by a fill it hears (naming no order), with `CancelOnly` its
//!   position left; its later intents refused, each hearing a typed `Denied` (a modify `ModifyDenied`) as
//!   live's drain answers it, while its sibling trades on;
//! - under an armed `RiskGate` the mount listed first faces the budget first, and the later one hears
//!   the gate's denial, whichever strategy it is;
//! - `""` names the mount's own symbol, and a symbol of the run the mount does not trade is refused by
//!   name, while a read by name stays an account read;
//! - the index reads are the mount's own, its own symbol first;
//! - no broker key (a keyed order id) reaches a strategy, `dropped` or the record.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use vike_analytics::TradingRecord;
use vike_marketdata::Bar;
use vike_model::InBarRules;
use vike_model::SymbolId;
use vike_model::{
    CommissionSchedule, ContingencyType, Fill, OrderBroker, OrderEvent, OrderEventKind,
    OrderListLeg, OrderPlacement, OrderStrategyId, OrderType, Strategy, TimeInForce,
};
use vike_simulator::test_support::gen_bars;
use vike_simulator::{
    OrderBrokerSimulator, StrategyEngine, StrategyEngineConfig, StrategyEngineMount,
    StrategyEngineMountReport,
};

/// What a strategy heard and read, one line a hook, shared with the test after the run.
type Log = Rc<RefCell<Vec<String>>>;

fn log() -> Log {
    Rc::new(RefCell::new(Vec::new()))
}

/// No broker key: no order id the broker keyed with its mount (past a mount's 2^40 ids:
/// `crates/vike-simulator/src/engine/sim_broker/mounts.rs`'s `MOUNT_KEY`).
fn assert_no_key(what: &str, text: &str) {
    for id in text.split("OrderStrategyId(").skip(1) {
        let n: u64 = id.split(')').next().and_then(|n| n.parse().ok()).unwrap_or(u64::MAX);
        assert!(n < 1 << 40, "a keyed order id in {what}: {text}");
    }
}

/// The id a fill or an event names, as a number.
fn number(id: Option<OrderStrategyId>) -> Option<u64> {
    id.map(OrderStrategyId::get)
}

/// Two symbols over one 40-bar walk, `B` its mirror, so the two move apart.
fn two_symbols() -> Vec<(String, Vec<Bar>)> {
    let a = gen_bars(40, None);
    let mirror = |b: &Bar| Bar {
        open: 300.0 - b.open,
        high: 300.0 - b.low,
        low: 300.0 - b.high,
        close: 300.0 - b.close,
        ..b.clone()
    };
    let b = a.iter().map(mirror).collect();
    vec![("A".to_string(), a), ("B".to_string(), b)]
}

/// `n` flat bars at 100 on `A`, volume 1 000.
fn flat_a(n: usize) -> Vec<(String, Vec<Bar>)> {
    vec![("A".to_string(), vike_simulator::test_support::flat_minute_bars(n, 100.0, 1_000.0))]
}

fn mount(
    strategy: impl Strategy<OrderBrokerSimulator> + 'static,
    symbols: &[&str],
) -> StrategyEngineMount {
    StrategyEngineMount {
        strategy: Box::new(strategy),
        symbols: symbols.iter().map(|s| s.to_string()).collect(),
        budget: None,
    }
}

/// Every hook and read a one-mount == plain comparison holds equal.
fn heard(log: &Log, b: &OrderBrokerSimulator, line: String) {
    let reads = format!(
        "{:?} {:?} {:?} {:?}",
        OrderBroker::symbols(b).map(|s| OrderBroker::symbol_name(b, s)).collect::<Vec<_>>(),
        OrderBroker::position(b, SymbolId::OWN),
        OrderBroker::equity(b),
        OrderBroker::closed_trades(b).map(<[_]>::len)
    );
    log.borrow_mut().push(format!("{line} | {reads}"));
}

/// Long 2 while the 3-bar mean of a bar's symbol is above its 8-bar mean, flat otherwise, by market
/// orders it labels nothing and never addresses.
struct MeanCross {
    log: Log,
}

impl Strategy<OrderBrokerSimulator> for MeanCross {
    fn warmup(&self) -> usize {
        8
    }
    fn on_bar(&mut self, b: &mut OrderBrokerSimulator, bar: &Bar) {
        let symbol = bar.symbol.unwrap_or_default();
        let id = bar.symbol.map_or(Some(SymbolId::OWN), |x| OrderBroker::symbol_id(b, x));
        let id = id.expect("the bar's symbol");
        let closes: Vec<f64> = OrderBroker::bars(b, id).iter().map(|x| x.close).collect();
        let mean = |k: usize| closes[closes.len() - k..].iter().sum::<f64>() / k as f64;
        let held = OrderBroker::position(b, id);
        let want = if mean(3) > mean(8) { 2.0 } else { 0.0 };
        if want != held {
            let side = if want > held { 1 } else { -1 };
            let qty = (want - held).abs();
            OrderBroker::place(b, id, "", side, qty, OrderPlacement::Market, false);
        }
        heard(&self.log, b, format!("bar {symbol} {} {held:?}", b.index));
    }
    fn on_fill(&mut self, b: &mut OrderBrokerSimulator, fill: &Fill) {
        heard(&self.log, b, format!("fill {fill:?}"));
    }
    fn on_order_event(&mut self, b: &mut OrderBrokerSimulator, event: &OrderEvent) {
        heard(&self.log, b, format!("end {event:?}"));
    }
}

/// A reduce-only sell leg of 1 linked OCO to `other`.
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

/// Every seam verb on each symbol's bars, each order addressed by the id its place returned: a limit
/// modified up and through the market, a far limit cancelled, an OCO pair of exits one leg of which is
/// cancelled, an exit leg, an order at the close and a reduce-only market on `""`. Each label names the
/// order's role and symbol, for a reader.
#[derive(Default)]
struct SeamWork {
    log: Log,
    /// The id of the order it placed for each `(symbol, role)`.
    ids: HashMap<(String, &'static str), OrderStrategyId>,
}

impl Strategy<OrderBrokerSimulator> for SeamWork {
    fn on_bar(&mut self, b: &mut OrderBrokerSimulator, bar: &Bar) {
        let s = bar.symbol.unwrap_or_default();
        let id = bar.symbol.map_or(Some(SymbolId::OWN), |x| OrderBroker::symbol_id(b, x));
        let id = id.expect("the bar's symbol");
        let close = bar.close;
        let t = |name: &str| format!("{name}-{s}");
        let key = |role: &'static str| (s.to_string(), role);
        match b.index {
            8 => {
                let order = OrderPlacement::Limit { price: close * 0.995 };
                let placed = OrderBroker::place(b, id, &t("entry"), 1, 2.0, order, false);
                self.ids.insert(key("entry"), placed);
            }
            9 => {
                let entry = self.ids[&key("entry")];
                OrderBroker::modify(b, entry, Some(3.0), Some(close * 1.01), None);
            }
            10 => {
                let order = OrderPlacement::Limit { price: close * 0.5 };
                let placed = OrderBroker::place(b, id, &t("wait"), 1, 1.0, order, false);
                self.ids.insert(key("wait"), placed);
            }
            11 => {
                let legs = vec![
                    (t("sl"), exit(OrderType::Stop, None, Some(close * 0.97), 1)),
                    (t("tp"), exit(OrderType::Limit, Some(close * 1.03), None, 0)),
                ];
                let ids = OrderBroker::place_group(b, id, legs);
                self.ids.insert(key("tp"), ids[1]);
                OrderBroker::cancel(b, self.ids[&key("wait")]);
            }
            14 => OrderBroker::cancel(b, self.ids[&key("tp")]),
            16 => {
                let order = OrderPlacement::TakeProfit { trigger: close * 1.02, limit: None };
                OrderBroker::place_exit_leg(b, id, None, &t("xt"), -1, 1.0, order);
            }
            18 => {
                OrderBroker::place_at_close(b, id, &t("late"), 1, 1.0, false);
            }
            20 => {
                OrderBroker::place(
                    b,
                    SymbolId::OWN,
                    &t("own"),
                    -1,
                    1.0,
                    OrderPlacement::Market,
                    true,
                );
            }
            _ => {}
        }
        heard(&self.log, b, format!("bar {s} {}", b.index));
    }
    fn on_fill(&mut self, b: &mut OrderBrokerSimulator, fill: &Fill) {
        heard(&self.log, b, format!("fill {fill:?}"));
    }
    fn on_order_event(&mut self, b: &mut OrderBrokerSimulator, event: &OrderEvent) {
        heard(&self.log, b, format!("end {event:?}"));
    }
}

/// A fee schedule, a volume cap that clips the 2- and 3-unit orders, three in-bar rules and the
/// closed-trade report.
fn costed() -> StrategyEngineConfig {
    StrategyEngineConfig {
        cash: 100_000.0,
        commission_schedule: Some(CommissionSchedule::PercentMakerTaker {
            maker_bps: 2.0,
            taker_bps: 5.0,
        }),
        volume_limit: Some(0.1),
        in_bar: InBarRules {
            path_walk: true,
            queue_order: true,
            price_order: true,
            ..InBarRules::default()
        },
        closed_trades: Some(vike_trade_ledger::TradeClosedTerms::default()),
        ..StrategyEngineConfig::default()
    }
}

/// What a run leaves that one mount must leave as the plain run does, and its record.
fn outcome<S: Strategy<OrderBrokerSimulator>>(
    engine: &mut StrategyEngine<S>,
    log: &Log,
) -> (Vec<String>, TradingRecord) {
    let record = engine.run();
    let seen = vec![
        format!("{record:?}"),
        format!("{:?}", engine.core.dropped),
        format!("{:?}", OrderBroker::closed_trades(&engine.core)),
        format!("{:?}", engine.core.ledger_events),
        format!("{:?}", log.borrow()),
    ];
    (seen, record)
}

/// The run's PnL against the mounts' sum at the end: what no mount owns.
fn residual(record: &TradingRecord, cash: f64, reports: &[StrategyEngineMountReport]) -> f64 {
    let mounts: f64 = reports.iter().map(|r| r.pnl_curve.last().copied().unwrap_or(0.0)).sum();
    record.final_equity - cash - mounts
}

fn assert_one_mount_is_the_plain_run<S: Strategy<OrderBrokerSimulator> + 'static>(
    strategy: impl Fn(Log) -> S,
) {
    let plain_log = log();
    let mut plain = StrategyEngine::new(two_symbols(), strategy(plain_log.clone()), costed());
    let (plain, _) = outcome(&mut plain, &plain_log);
    let mounted_log = log();
    let mounts = vec![mount(strategy(mounted_log.clone()), &["A", "B"])];
    let mut engine = StrategyEngine::new_mounted(two_symbols(), mounts, costed());
    let (mounted, record) = outcome(&mut engine, &mounted_log);
    let names = ["the record", "dropped", "the closed rows", "the ledger log", "what it heard"];
    for ((name, want), got) in names.iter().zip(&plain).zip(&mounted) {
        assert_eq!(want, got, "{name}: one mount moved from the plain run");
        assert_no_key(name, got);
    }
    assert!(plain_log.borrow().iter().any(|l| l.starts_with("fill")), "the fixture never fills");
    // ...and the one mount's book IS the account's: its rows the positions, bit for bit, its closed
    // trades the record's, its PnL the account's
    let reports = engine.mount_reports();
    let [report] = reports.as_slice() else { panic!("one mount, one report: {reports:?}") };
    for (name, row) in &report.rows {
        let held = engine.core.position_of(name).size;
        assert_eq!(row.size.to_bits(), held.to_bits(), "{name}: {} against {held}", row.size);
    }
    let closed = (format!("{:?}", report.closed_trades), format!("{:?}", record.closed_trades));
    assert_eq!(closed.0, closed.1, "the mount's closed trades are the account's");
    assert_eq!(report.pnl_curve.len(), record.equity_timestamp.len());
    let off = residual(&record, costed().cash, &reports);
    assert!(off.abs() <= 1e-9 * record.final_equity.abs(), "the residual of one mount: {off}");
}

#[test]
fn one_mount_of_a_strategy_that_labels_nothing_is_the_plain_run_bit_for_bit() {
    assert_one_mount_is_the_plain_run(|log| MeanCross { log });
}

#[test]
fn one_mount_of_a_strategy_on_the_order_seam_is_the_plain_run_bit_for_bit() {
    assert_one_mount_is_the_plain_run(|log| SeamWork { log, ..Default::default() });
    // the fixture reaches what it claims: seam fills, a cancel, a group leg's fill or end. Its ids, in place
    // order, A's before B's on each bar: entry-A 1, entry-B 2, wait 3 and 4, the OCO pairs 5 and 6 (tp-A),
    // 7 and 8, the exit legs 9 and 10, late-A 11, late-B 12
    let log = log();
    let mounts = vec![mount(SeamWork { log: log.clone(), ..Default::default() }, &["A", "B"])];
    StrategyEngine::new_mounted(two_symbols(), mounts, costed()).run();
    let lines = log.borrow().join("\n");
    let named = |n: u64| format!("order_strategy_id: {:?}", OrderStrategyId::new(n));
    for needle in [named(1), "Canceled".to_string(), named(6), named(12)] {
        assert!(lines.contains(&needle), "the fixture never hears {needle}");
    }
}

/// Places at one bar: each `(index, label, qty, order)`, a buy, keeping the id each place returned in
/// `placed`; then cancels each `(index, k)`, the `k`-th order it placed, and re-sizes each `(index, k)` of
/// `modifies` to 2. Logs each fill and order end under the id number it names.
#[derive(Default)]
struct Labelled {
    log: Log,
    places: Vec<(usize, &'static str, f64, OrderPlacement)>,
    cancels: Vec<(usize, usize)>,
    modifies: Vec<(usize, usize)>,
    placed: Vec<OrderStrategyId>,
}

impl Strategy<OrderBrokerSimulator> for Labelled {
    fn on_bar(&mut self, b: &mut OrderBrokerSimulator, _bar: &Bar) {
        for &(at, label, qty, order) in &self.places {
            if at == b.index {
                self.placed.push(OrderBroker::place(b, SymbolId::OWN, label, 1, qty, order, false));
            }
        }
        for &(at, k) in &self.cancels {
            if at == b.index {
                OrderBroker::cancel(b, self.placed[k]);
            }
        }
        for &(at, k) in &self.modifies {
            if at == b.index {
                OrderBroker::modify(b, self.placed[k], Some(2.0), None, None);
            }
        }
    }
    fn on_fill(&mut self, _b: &mut OrderBrokerSimulator, fill: &Fill) {
        let id = number(fill.order_strategy_id);
        let line = format!("fill {id:?} {} {}", fill.symbol, fill.size);
        self.log.borrow_mut().push(line);
    }
    fn on_order_event(&mut self, _b: &mut OrderBrokerSimulator, event: &OrderEvent) {
        let kind = match &event.kind {
            OrderEventKind::Filled => "Filled".to_string(),
            OrderEventKind::Canceled { .. } => "Canceled".to_string(),
            OrderEventKind::Denied { denial, .. } => format!("Denied {denial}"),
            other => format!("{other:?}"),
        };
        self.log.borrow_mut().push(format!("end {:?} {kind}", number(event.order_strategy_id)));
    }
}

/// Each mount mints its own ids from 1, so both mounts' `entry` is id 1 and their `wait` id 2: each hears
/// its own order's fill and end under the id it holds, and the first mount's cancel of its id 2 reaches its
/// own far limit alone.
#[test]
fn two_mounts_hold_one_id_number_and_each_reaches_its_own_order() {
    let market = OrderPlacement::Market;
    let far = OrderPlacement::Limit { price: 50.0 };
    let (first, second) = (log(), log());
    let labelled = |log: &Log, qty: f64, cancels: Vec<(usize, usize)>| Labelled {
        log: log.clone(),
        places: vec![(1, "entry", qty, market), (1, "wait", 1.0, far)],
        cancels,
        ..Default::default()
    };
    let mounts = vec![
        mount(labelled(&first, 1.0, vec![(2, 1)]), &["A"]),
        mount(labelled(&second, 2.0, Vec::new()), &["A"]),
    ];
    let mut engine = StrategyEngine::new_mounted(flat_a(5), mounts, Default::default());
    let record = engine.run();
    let (fill, end) = ("fill Some(1) A", "end Some(1) Filled");
    let wait = "end Some(2) Canceled";
    assert_eq!(*first.borrow(), [format!("{fill} 1"), end.to_string(), wait.to_string()]);
    assert_eq!(*second.borrow(), [format!("{fill} 2"), end.to_string()]);
    // the second mount's far limit is the one resting order: the first's cancel reached its own alone
    let resting = engine.core.pending_of("A");
    assert_eq!(resting.len(), 1, "{resting:?}");
    assert_eq!((resting[0].size, resting[0].price), (1.0, Some(50.0)));
    assert!(engine.core.dropped.is_empty(), "{:?}", engine.core.dropped);
    assert_no_key("the record", &format!("{record:?}"));
}

/// A market order of `qty`, labelled nothing, at bar 1 on its own symbol.
struct Unlabelled {
    log: Log,
    qty: f64,
}

impl Strategy<OrderBrokerSimulator> for Unlabelled {
    fn on_bar(&mut self, b: &mut OrderBrokerSimulator, _bar: &Bar) {
        if b.index == 1 {
            OrderBroker::place(b, SymbolId::OWN, "", 1, self.qty, OrderPlacement::Market, false);
        }
    }
    fn on_fill(&mut self, _b: &mut OrderBrokerSimulator, fill: &Fill) {
        let id = number(fill.order_strategy_id);
        self.log.borrow_mut().push(format!("{id:?} {} {}", fill.symbol, fill.size));
    }
}

/// An order placed with no label is filed like any other: its fill names the id its mount holds (each
/// mount's first, 1) and reaches that mount alone, on a slot both trade.
#[test]
fn an_unlabelled_orders_fill_reaches_the_mount_that_placed_it_alone() {
    let (first, second) = (log(), log());
    let mounts = vec![
        mount(Unlabelled { log: first.clone(), qty: 1.0 }, &["A"]),
        mount(Unlabelled { log: second.clone(), qty: 2.0 }, &["A"]),
    ];
    let mut engine = StrategyEngine::new_mounted(flat_a(4), mounts, Default::default());
    engine.run();
    assert_eq!(*first.borrow(), ["Some(1) A 1"]);
    assert_eq!(*second.borrow(), ["Some(1) A 2"]);
    assert_eq!(engine.core.position_of("A").size, 3.0, "the account nets both mounts");
}

/// Buys `qty` (no label) at bar `buy`, sells it back at bar `sell` when given; at bar 9 reads how many
/// closed trades it has.
struct RoundTrip {
    log: Log,
    qty: f64,
    buy: usize,
    sell: Option<usize>,
}

impl Strategy<OrderBrokerSimulator> for RoundTrip {
    fn on_bar(&mut self, b: &mut OrderBrokerSimulator, _bar: &Bar) {
        if b.index == self.buy {
            OrderBroker::place(b, SymbolId::OWN, "", 1, self.qty, OrderPlacement::Market, false);
        }
        if Some(b.index) == self.sell {
            OrderBroker::place(b, SymbolId::OWN, "", -1, self.qty, OrderPlacement::Market, false);
        }
        if b.index == 9 {
            let closed = OrderBroker::closed_trades(b).map(<[_]>::len);
            self.log.borrow_mut().push(format!("{closed:?}"));
        }
    }
}

#[test]
fn each_mount_books_its_own_fills_and_the_account_nets_them() {
    let (first, second) = (log(), log());
    let mounts = vec![
        mount(RoundTrip { log: first.clone(), qty: 1.0, buy: 1, sell: Some(4) }, &["A"]),
        mount(RoundTrip { log: second.clone(), qty: 2.0, buy: 2, sell: None }, &["A"]),
    ];
    let p = StrategyEngineConfig {
        cash: 10_000.0,
        closed_trades: Some(vike_trade_ledger::TradeClosedTerms::default()),
        ..Default::default()
    };
    let bars = vec![("A".to_string(), gen_bars(10, None))];
    let mut engine = StrategyEngine::new_mounted(bars, mounts, p);
    let record = engine.run();
    // each reads its own closed trades, as a live mount does
    assert_eq!(first.take(), ["Some(1)"]);
    assert_eq!(second.take(), ["Some(0)"]);
    let reports = engine.mount_reports();
    let sizes: Vec<f64> = reports.iter().map(|r| r.rows[0].1.size).collect();
    assert_eq!(sizes, [0.0, 2.0]);
    assert_eq!(engine.core.position_of("A").size, 2.0, "the account nets the mounts");
    let trades = |r: &StrategyEngineMountReport| r.closed_trades.as_ref().map(|m| m.all.trades);
    assert_eq!(reports.iter().map(trades).collect::<Vec<_>>(), [Some(1), Some(0)]);
    assert_eq!(record.closed_trades.as_ref().map(|m| m.all.trades), Some(1));
    for r in &reports {
        assert_eq!(r.pnl_curve.len(), record.equity_timestamp.len());
        assert_eq!((r.latched_at, r.leverage_refusals), (None, 0));
    }
    assert!(reports[0].pnl_curve.last() != reports[1].pnl_curve.last(), "{reports:?}");
    let off = residual(&record, 10_000.0, &reports);
    assert!(off.abs() <= 1e-9, "every fill is a mount's: the residual is {off}");
}

/// Market orders, labelled nothing, on its own symbol: `(bar, side, qty)` each.
struct Orders(Vec<(usize, i32, f64)>);

impl Strategy<OrderBrokerSimulator> for Orders {
    fn on_bar(&mut self, b: &mut OrderBrokerSimulator, _bar: &Bar) {
        for &(at, side, qty) in &self.0 {
            if at == b.index {
                OrderBroker::place(b, SymbolId::OWN, "", side, qty, OrderPlacement::Market, false);
            }
        }
    }
}

fn budget(max_leverage: Option<f64>, max_loss: Option<f64>) -> vike_model::MountBudget {
    vike_model::MountBudget {
        max_loss,
        max_notional: None,
        loss_action: vike_model::MountLossAction::default(),
        max_leverage,
    }
}

#[test]
fn a_mounts_leverage_cap_is_judged_on_its_own_book() {
    // equity 10 000 at a flat 100: the first mount may hold 15 000, its sibling has no cap
    let mounts = vec![
        StrategyEngineMount {
            budget: Some(budget(Some(1.5), None)),
            ..mount(Orders(vec![(3, 1, 100.0), (5, 1, 60.0), (7, -1, 50.0)]), &["A"])
        },
        mount(Orders(vec![(1, 1, 100.0), (5, 1, 60.0)]), &["A"]),
    ];
    let p = StrategyEngineConfig { cash: 10_000.0, ..Default::default() };
    let mut engine = StrategyEngine::new_mounted(flat_a(10), mounts, p);
    engine.run();
    // its 100 passes on its own book though the account already holds 100 (20 000 on the account's);
    // its 60 more is refused, its sibling's 60 is not; the reduce is never judged
    let dropped: Vec<String> = engine.core.dropped.iter().map(|d| crate::said(&d.reason)).collect();
    assert_eq!(dropped.len(), 1, "{dropped:?}");
    let refusal = vike_model::RefusalOrderDenialId::OverMountLeverage.template();
    assert!(dropped[0].starts_with(refusal), "{dropped:?}");
    let reports = engine.mount_reports();
    let books: Vec<(f64, usize)> =
        reports.iter().map(|r| (r.rows[0].1.size, r.leverage_refusals)).collect();
    assert_eq!(books, [(50.0, 1), (160.0, 0)]);
    assert_eq!(engine.core.position_of("A").size, 210.0);
}

/// `A` at 100 for three bars, closing 95 on the fourth and 90 on the fifth, then 90 to bar 9.
fn falling_a() -> Vec<(String, Vec<Bar>)> {
    let bar = |k: i64, open: f64, close: f64| {
        let (high, low) = (open.max(close), open.min(close));
        vike_simulator::test_support::bar(60_000 * (k + 1), open, high, low, close, 1_000.0)
    };
    let closes = [100.0, 100.0, 100.0, 95.0, 90.0, 90.0, 90.0, 90.0, 90.0, 90.0];
    let mut open = 100.0;
    let bars = (0..10)
        .map(|k| {
            let b = bar(k as i64, open, closes[k]);
            open = closes[k];
            b
        })
        .collect();
    vec![("A".to_string(), bars)]
}

/// The first mount long 100 from bar 2's open at 100 with a far limit resting, its loss budget 500
/// under `action`; its sibling, no budget, buys 10 at bar 6. Both mounts' logs and reports.
fn latched(
    action: vike_model::MountLossAction,
) -> ([Vec<String>; 2], Vec<StrategyEngineMountReport>) {
    let logs = [log(), log()];
    let first = Labelled {
        log: logs[0].clone(),
        places: vec![
            (1, "entry", 100.0, OrderPlacement::Market),
            (1, "wait", 1.0, OrderPlacement::Limit { price: 50.0 }),
            (6, "again", 10.0, OrderPlacement::Market),
        ],
        ..Default::default()
    };
    let second = Labelled {
        log: logs[1].clone(),
        places: vec![(6, "b", 10.0, OrderPlacement::Market)],
        ..Default::default()
    };
    let loss = vike_model::MountBudget { loss_action: action, ..budget(None, Some(500.0)) };
    let mounts = vec![
        StrategyEngineMount { budget: Some(loss), ..mount(first, &["A"]) },
        mount(second, &["A"]),
    ];
    let p = StrategyEngineConfig { cash: 100_000.0, ..Default::default() };
    let mut engine = StrategyEngine::new_mounted(falling_a(), mounts, p);
    engine.run();
    let dropped: Vec<String> = engine.core.dropped.iter().map(|d| crate::said(&d.reason)).collect();
    assert_eq!(dropped, ["the mount's loss budget latched it"], "the later intent alone");
    (logs.map(|l| l.take()), engine.mount_reports())
}

/// Logs each bar it hears and its `on_stop`; with `entry`, buys 100 at market at bar 1.
struct Lifecycle {
    log: Log,
    entry: bool,
}

impl Strategy<OrderBrokerSimulator> for Lifecycle {
    fn on_bar(&mut self, b: &mut OrderBrokerSimulator, _bar: &Bar) {
        self.log.borrow_mut().push(format!("bar {}", b.index));
        if self.entry && b.index == 1 {
            OrderBroker::place(b, SymbolId::OWN, "entry", 1, 100.0, OrderPlacement::Market, false);
        }
    }
    fn on_stop(&mut self, _b: &mut OrderBrokerSimulator) {
        self.log.borrow_mut().push("stop".to_string());
    }
}

/// **A budget latch is answered by the run's not-active policy, as live answers it** (decision 0305; the live twin is
/// `vike-core`'s `a_budget_latch_is_answered_by_the_mounts_policy`): the latch takes the mount out of `Active`. Under
/// `stop` the latched mount hears `on_stop` once, right after a bar it heard, and no bar after it, while its sibling
/// hears every bar and stops at the run's end; under `pause` the latched mount hears every bar too.
#[test]
fn a_budget_latch_is_answered_by_the_runs_not_active_policy() {
    let run = |policy| {
        let logs = [log(), log()];
        let loss = vike_model::MountBudget {
            loss_action: vike_model::MountLossAction::CancelOnly,
            ..budget(None, Some(500.0))
        };
        let first = Lifecycle { log: logs[0].clone(), entry: true };
        let mounts = vec![
            StrategyEngineMount { budget: Some(loss), ..mount(first, &["A"]) },
            mount(Lifecycle { log: logs[1].clone(), entry: false }, &["A"]),
        ];
        let p = StrategyEngineConfig {
            cash: 100_000.0,
            not_active_policy: policy,
            ..Default::default()
        };
        let mut engine = StrategyEngine::new_mounted(falling_a(), mounts, p);
        engine.run();
        assert!(engine.mount_reports()[0].latched_at.is_some(), "precondition: it latched");
        logs.map(|l| l.take())
    };
    let bars = |n: usize| (0..n).map(|i| format!("bar {i}")).collect::<Vec<_>>();
    let all = [bars(10), vec!["stop".to_string()]].concat();
    let [first, second] = run(vike_model::NotActivePolicy::Stop);
    let at = first.iter().position(|l| l == "stop").expect("the latched mount heard on_stop");
    assert_eq!(first, [bars(at), vec!["stop".to_string()]].concat(), "no bar after its stop");
    assert!(at < 10, "stopped before the run's end: {first:?}");
    assert_eq!(second, all, "its sibling trades on");
    let [first, _] = run(vike_model::NotActivePolicy::Pause);
    assert_eq!(first, all, "pause stops nothing");
}

/// `A` flat at 100 and `B` [`falling_a`]'s walk, ten bars each on one clock.
fn flat_a_falling_b() -> Vec<(String, Vec<Bar>)> {
    let falling = falling_a().remove(0).1;
    let flat = falling.iter().map(|b| Bar {
        open: 100.0,
        high: 100.0,
        low: 100.0,
        close: 100.0,
        ..b.clone()
    });
    vec![("A".to_string(), flat.collect()), ("B".to_string(), falling)]
}

/// **The latch-stop takes effect after the latched mount's OWN bar of the step, also on a later symbol** (decision
/// 0305): a mount trading only `B`, the second slot of the step, latches at the step's sweep; it still hears `B`'s
/// bar of that step, as live steps it on the batch's bars and stops it at the boundary after them, and then
/// `on_stop`, and nothing after.
#[test]
fn a_latch_stop_waits_for_the_mounts_own_bar_on_a_later_symbol() {
    let on_b_log = log();
    let loss = vike_model::MountBudget {
        loss_action: vike_model::MountLossAction::CancelOnly,
        ..budget(None, Some(500.0))
    };
    let on_b = Lifecycle { log: on_b_log.clone(), entry: true };
    let mounts = vec![
        StrategyEngineMount { budget: Some(loss), ..mount(on_b, &["B"]) },
        mount(Lifecycle { log: log(), entry: false }, &["A"]),
    ];
    let p = StrategyEngineConfig {
        cash: 100_000.0,
        not_active_policy: vike_model::NotActivePolicy::Stop,
        ..Default::default()
    };
    let mut engine = StrategyEngine::new_mounted(flat_a_falling_b(), mounts, p);
    engine.run();
    let latched_at = engine.mount_reports()[0].latched_at.expect("it latched");
    let step = (latched_at / 60_000 - 1) as usize;
    let heard = on_b_log.take();
    let bars: Vec<String> = (0..=step).map(|i| format!("bar {i}")).collect();
    assert_eq!(
        heard,
        [bars, vec!["stop".to_string()]].concat(),
        "its own bar of the latch step, then on_stop"
    );
}

/// The latched mount's `entry`, `wait` and `again` are its ids 1, 2 and 3; its sibling's `b` is ITS id 1.
#[test]
fn a_mounts_loss_budget_latches_it_alone_and_flatten_closes_its_own_book() {
    let entry = ["fill Some(1) A 100", "end Some(1) Filled"];
    let wait = "end Some(2) Canceled";
    // the later intent is refused as live refuses it (decision 0305): a typed `Denied` it hears
    let again = "end Some(3) Denied mount-budget-latch";
    // loss 500 at bar 3's close is not past 500; 1 000 at bar 4's is: latched there, before it steps
    let ([first, second], reports) = latched(vike_model::MountLossAction::Flatten);
    // the latch's flatten is an order no id names: its fill reaches the mount's book naming none
    let flatten = "fill None A 100";
    assert_eq!(first, [entry[0], entry[1], wait, flatten, again], "its flatten is its own fill");
    let sibling = ["fill Some(1) A 10", "end Some(1) Filled"];
    assert_eq!(second, sibling, "its sibling trades on");
    let at_bar_4 = Some(60_000 * 5);
    let books: Vec<(f64, Option<i64>)> =
        reports.iter().map(|r| (r.rows[0].1.size, r.latched_at)).collect();
    assert_eq!(books, [(0.0, at_bar_4), (10.0, None)]);

    let ([first, _], reports) = latched(vike_model::MountLossAction::CancelOnly);
    assert_eq!(first, [entry[0], entry[1], wait, again], "cancel only leaves its position");
    assert_eq!((reports[0].rows[0].1.size, reports[0].latched_at), (100.0, at_bar_4));
}

/// The order [`ModifiesAtItsLatch`] re-sizes.
#[derive(Clone, Copy)]
enum Target {
    /// The `n`-th order it placed.
    Placed(usize),
    /// An id it never minted.
    NeverMinted(u64),
}

/// `Labelled`, which re-sizes `Target` (its far limit, the second order it placed, for the plain case) the moment it
/// hears its own budget latch.
struct ModifiesAtItsLatch(Labelled, Target);

impl Strategy<OrderBrokerSimulator> for ModifiesAtItsLatch {
    fn on_bar(&mut self, b: &mut OrderBrokerSimulator, bar: &Bar) {
        self.0.on_bar(b, bar);
    }
    fn on_fill(&mut self, b: &mut OrderBrokerSimulator, fill: &Fill) {
        self.0.on_fill(b, fill);
    }
    fn on_order_event(&mut self, b: &mut OrderBrokerSimulator, event: &OrderEvent) {
        self.0.on_order_event(b, event);
    }
    fn on_trading_status(
        &mut self,
        b: &mut OrderBrokerSimulator,
        status: &vike_model::TradingStatus,
    ) {
        if status.cause() == Some(vike_model::TradingStatusCause::MountBudgetLatch) {
            let order = match self.1 {
                Target::Placed(n) => self.0.placed[n],
                Target::NeverMinted(id) => vike_model::OrderStrategyId::new(id).expect("an id"),
            };
            OrderBroker::modify(b, order, Some(2.0), None, None);
        }
    }
}

/// **A latched mount's modify is refused, heard typed** (decision 0305; 0249's latch refuses every verb but a
/// cancel): its modify inside the latch's own tell, of the limit the latch cancelled at once where live's cancel
/// would still travel, is heard `ModifyDenied { MountBudgetLatch }` after that limit's `Canceled`, as live's drain
/// answers it, and lands in `dropped` in the latch's words. Nothing ends silently.
#[test]
fn a_latched_mounts_modify_is_heard_denied_by_its_latch() {
    let first = log();
    let labelled = Labelled {
        log: first.clone(),
        places: vec![
            (1, "entry", 100.0, OrderPlacement::Market),
            (1, "wait", 1.0, OrderPlacement::Limit { price: 50.0 }),
        ],
        ..Default::default()
    };
    let loss = vike_model::MountBudget {
        loss_action: vike_model::MountLossAction::CancelOnly,
        ..budget(None, Some(500.0))
    };
    let mounts = vec![StrategyEngineMount {
        budget: Some(loss),
        ..mount(ModifiesAtItsLatch(labelled, Target::Placed(1)), &["A"])
    }];
    let p = StrategyEngineConfig { cash: 100_000.0, ..Default::default() };
    let mut engine = StrategyEngine::new_mounted(falling_a(), mounts, p);
    engine.run();
    let denial = vike_model::RefusalOrderDenial::MountBudgetLatch;
    let refused = OrderEventKind::ModifyDenied {
        error: vike_errors::NestedError::new(denial.error_code()),
        denial,
    };
    let heard = first.take();
    // `wait` is its id 2
    let modified = format!("end Some(2) {refused:?}");
    assert_eq!(heard[2..], ["end Some(2) Canceled".to_string(), modified], "{heard:?}");
    let dropped: Vec<String> = engine.core.dropped.iter().map(|d| crate::said(&d.reason)).collect();
    assert_eq!(dropped, ["the mount's loss budget latched it"]);
}

/// **A latched mount's modify of an id naming no order is `NoSuchOrder`'s, not the latch's** (live's drain asks its table
/// before the latch, `modify_now`'s doc): an id the mount never minted, and an order that ended before the latch (its
/// market entry, filled), are heard `ModifyDenied { NoSuchOrder }` in the latch's own tell, and `dropped` keeps no row
/// (the latch's `Canceled` of the far limit it cancelled is the other case, in the test above).
#[test]
fn a_latched_mounts_modify_of_an_id_naming_no_order_is_heard_no_such_order() {
    let denial = vike_model::RefusalOrderDenial::NoSuchOrder;
    let refused = OrderEventKind::ModifyDenied {
        error: vike_errors::NestedError::new(denial.error_code()),
        denial,
    };
    // `entry` is its id 1, `wait` its id 2
    for (target, id) in [(Target::NeverMinted(99), 99), (Target::Placed(0), 1)] {
        let first = log();
        let labelled = Labelled {
            log: first.clone(),
            places: vec![
                (1, "entry", 100.0, OrderPlacement::Market),
                (1, "wait", 1.0, OrderPlacement::Limit { price: 50.0 }),
            ],
            ..Default::default()
        };
        let loss = vike_model::MountBudget {
            loss_action: vike_model::MountLossAction::CancelOnly,
            ..budget(None, Some(500.0))
        };
        let mounts = vec![StrategyEngineMount {
            budget: Some(loss),
            ..mount(ModifiesAtItsLatch(labelled, target), &["A"])
        }];
        let p = StrategyEngineConfig { cash: 100_000.0, ..Default::default() };
        let mut engine = StrategyEngine::new_mounted(falling_a(), mounts, p);
        engine.run();
        let heard = first.take();
        let modified = format!("end Some({id}) {refused:?}");
        assert_eq!(heard[2..], ["end Some(2) Canceled".to_string(), modified], "{heard:?}");
        assert!(engine.core.dropped.is_empty(), "NoSuchOrder drops no row");
    }
}

/// `Labelled`, and every trading status it hears, with whether its read inside the hook agreed.
struct Listening {
    inner: Labelled,
    statuses: Rc<RefCell<Vec<String>>>,
}

impl Strategy<OrderBrokerSimulator> for Listening {
    fn on_bar(&mut self, b: &mut OrderBrokerSimulator, bar: &Bar) {
        self.inner.on_bar(b, bar);
    }
    fn on_fill(&mut self, b: &mut OrderBrokerSimulator, fill: &Fill) {
        self.inner.on_fill(b, fill);
    }
    fn on_order_event(&mut self, b: &mut OrderBrokerSimulator, event: &OrderEvent) {
        self.inner.on_order_event(b, event);
    }
    fn on_trading_status(
        &mut self,
        b: &mut OrderBrokerSimulator,
        status: &vike_model::TradingStatus,
    ) {
        let agreed = OrderBroker::trading_status(b, None) == *status;
        let line =
            format!("{:?} {:?} {} {agreed}", status.state(), status.cause(), status.since_ms());
        self.statuses.borrow_mut().push(line);
    }
}

/// A mount's budget latch is ITS trading status (`Reducing` on `MountBudgetLatch` from the close it latched at),
/// heard by that mount alone before it steps and read back inside the hook; its sibling hears the start only.
#[test]
fn a_latched_mount_hears_its_latch_and_its_sibling_hears_nothing() {
    let statuses = [log(), log()];
    let listening = |m: usize, places| Listening {
        inner: Labelled { log: log(), places, ..Default::default() },
        statuses: statuses[m].clone(),
    };
    let first = listening(0, vec![(1, "entry", 100.0, OrderPlacement::Market)]);
    let second = listening(1, Vec::new());
    let loss = vike_model::MountBudget {
        loss_action: vike_model::MountLossAction::CancelOnly,
        ..budget(None, Some(500.0))
    };
    let mounts = vec![
        StrategyEngineMount { budget: Some(loss), ..mount(first, &["A"]) },
        mount(second, &["A"]),
    ];
    let p = StrategyEngineConfig { cash: 100_000.0, ..Default::default() };
    let mut engine = StrategyEngine::new_mounted(falling_a(), mounts, p);
    engine.run();
    let start = "Active None 0 true";
    let latch = format!("Reducing Some(MountBudgetLatch) {} true", 60_000 * 5);
    assert_eq!(statuses[0].take(), [start.to_string(), latch], "the start, then its latch");
    assert_eq!(statuses[1].take(), [start], "the sibling's own status never moved");
}

#[test]
fn under_an_armed_gate_the_first_mount_faces_the_budget_first() {
    // buying power 10 000 at 1x: 60 and 50 at 100 cannot both be working
    let run = |sizes: [f64; 2]| {
        let logs = [log(), log()];
        let buy = |log: &Log, qty: f64| Labelled {
            log: log.clone(),
            places: vec![(1, "buy", qty, OrderPlacement::Market)],
            ..Default::default()
        };
        let mounts =
            vec![mount(buy(&logs[0], sizes[0]), &["A"]), mount(buy(&logs[1], sizes[1]), &["A"])];
        let p = StrategyEngineConfig { cash: 10_000.0, leverage: Some(1.0), ..Default::default() };
        let mut engine = StrategyEngine::new_mounted(flat_a(4), mounts, p);
        engine.run();
        let dropped: Vec<String> =
            engine.core.dropped.iter().map(|d| crate::said(&d.reason)).collect();
        (logs.map(|l| l.take()), dropped)
    };
    for sizes in [[60.0, 50.0], [50.0, 60.0]] {
        let ([first, second], dropped) = run(sizes);
        // each mount's `buy` is its own id 1
        let buy = Some(1);
        assert_eq!(first, [format!("fill {buy:?} A {}", sizes[0]), format!("end {buy:?} Filled")]);
        assert_eq!(second, [format!("end {buy:?} Denied insufficient-margin")]);
        assert_eq!(dropped.len(), 1, "{dropped:?}");
        assert_no_key("dropped", &dropped[0]);
    }
}

/// At bar 1: a market buy on `SymbolId::OWN` and one on `A`, a symbol the mount does not trade (the door gives it its
/// own id outside the mount's universe); records the reads.
struct OwnAndForeign {
    log: Log,
}

impl Strategy<OrderBrokerSimulator> for OwnAndForeign {
    fn on_bar(&mut self, b: &mut OrderBrokerSimulator, bar: &Bar) {
        let a = OrderBroker::symbol(b, "A").expect("the simulator's door names every symbol");
        assert!(a.index() >= OrderBroker::symbols(b).count(), "A is not a symbol of this mount");
        if b.index == 1 {
            OrderBroker::place(b, SymbolId::OWN, "own", 1, 1.0, OrderPlacement::Market, false);
            OrderBroker::place(b, a, "foreign", 1, 1.0, OrderPlacement::Market, false);
        }
        if b.index == 3 {
            let (own, a) = (OrderBroker::position(b, SymbolId::OWN), OrderBroker::position(b, a));
            let line = format!("{:?} {own} {a}", bar.symbol);
            self.log.borrow_mut().push(line);
        }
    }
    fn on_fill(&mut self, _b: &mut OrderBrokerSimulator, fill: &Fill) {
        let id = number(fill.order_strategy_id);
        self.log.borrow_mut().push(format!("fill {id:?} {}", fill.symbol));
    }
    fn on_order_event(&mut self, _b: &mut OrderBrokerSimulator, event: &OrderEvent) {
        if let OrderEventKind::Denied { denial, .. } = &event.kind {
            let id = number(event.order_strategy_id);
            self.log.borrow_mut().push(format!("denied {id:?} {denial}"));
        }
    }
}

/// `own` is the mount's id 1 and `foreign` its id 2.
#[test]
fn empty_names_the_mounts_own_symbol_and_a_symbol_it_does_not_trade_is_refused() {
    let log = log();
    let mounts = vec![mount(OwnAndForeign { log: log.clone() }, &["B"])];
    let mut engine = StrategyEngine::new_mounted(two_symbols(), mounts, Default::default());
    engine.run();
    let refusal = "A is not a symbol of this mount";
    assert_eq!(
        *log.borrow(),
        [
            "fill Some(1) B".to_string(),
            format!("denied Some(2) {}", vike_model::RefusalOrderDenial::UndeclaredSymbol),
            "Some(\"B\") 1 0".to_string(),
        ]
    );
    let dropped: Vec<String> = engine.core.dropped.iter().map(|d| crate::said(&d.reason)).collect();
    assert_eq!(dropped, [refusal]);
}

/// Records the id reads at bar 2 on its own symbol's bar, each against the simulator's own inspection read by name
/// (`OrderBrokerSimulator::price_of`).
struct IndexReads {
    log: Log,
}

impl Strategy<OrderBrokerSimulator> for IndexReads {
    fn on_bar(&mut self, b: &mut OrderBrokerSimulator, bar: &Bar) {
        if b.index != 2 || bar.symbol.as_deref() != Some("B") {
            return;
        }
        let close_at =
            |k: usize| OrderBroker::bars(b, SymbolId::from_index(k)).last().map(|x| x.close);
        let price_at = |k: usize| OrderBroker::price(b, SymbolId::from_index(k));
        let line = format!(
            "{:?} {:?} {:?} {:?} {:?} {:?}",
            OrderBroker::symbols(b).map(|s| OrderBroker::symbol_name(b, s)).collect::<Vec<_>>(),
            OrderBroker::symbol(b, "A").map(SymbolId::index),
            price_at(0) == b.price_of("B"),
            price_at(1) == b.price_of("A"),
            close_at(0) == Some(b.price_of("B")),
            close_at(1) == Some(b.price_of("A")),
        );
        self.log.borrow_mut().push(line);
    }
}

#[test]
fn the_index_reads_are_the_mounts_own_symbols_its_own_first() {
    let log = log();
    let mounts = vec![mount(IndexReads { log: log.clone() }, &["B", "A"])];
    StrategyEngine::new_mounted(two_symbols(), mounts, StrategyEngineConfig::default()).run();
    assert_eq!(*log.borrow(), ["[\"B\", \"A\"] Some(1) true true true true"]);
}

// ---- the mount leverage cap: one judge (`judge_mount_leverage`), each verb beside the mount's resting orders ----

fn reasons<S: Strategy<OrderBrokerSimulator>>(engine: &StrategyEngine<S>) -> Vec<String> {
    engine.core.dropped.iter().map(|d| crate::said(&d.reason)).collect()
}

/// The refusals the cap made, of `reasons`.
fn capped(reasons: &[String]) -> usize {
    let refusal = vike_model::RefusalOrderDenialId::OverMountLeverage.template();
    reasons.iter().filter(|r| r.starts_with(refusal)).count()
}

/// A REVERSAL is netted on the order's row, a plain run's (its one mount) and a mount's own: long 100, a
/// sell of 200 is 100 short after it (10 000 under the cap of 20 000) and fills; one of 400 more (500 short)
/// is refused. Before, the sell of 200 was judged 10 000 + 20 000 and refused: an always-in-market strategy
/// never reversed.
#[test]
fn a_reversal_is_netted_on_the_mounts_own_row() {
    let orders = || Orders(vec![(1, 1, 100.0), (3, -1, 200.0), (5, -1, 400.0)]);
    let p = || StrategyEngineConfig { cash: 10_000.0, ..Default::default() };
    let plain_p = StrategyEngineConfig { max_mount_leverage: Some(2.0), ..p() };
    let mut plain = StrategyEngine::new(flat_a(8), orders(), plain_p);
    plain.run();
    assert_eq!((plain.core.position_of("A").size, capped(&reasons(&plain))), (-100.0, 1));
    let mounts = vec![StrategyEngineMount {
        budget: Some(budget(Some(2.0), None)),
        ..mount(orders(), &["A"])
    }];
    let mut engine = StrategyEngine::new_mounted(flat_a(8), mounts, p());
    engine.run();
    assert_eq!(capped(&reasons(&engine)), 1, "{:?}", reasons(&engine));
    let report = &engine.mount_reports()[0];
    assert_eq!((report.rows[0].1.size, report.leverage_refusals), (-100.0, 1));
}

/// The MOUNT's own row decides what opens, never the account's position: `first` (cap 2) long 150 closes it
/// while its sibling's short 300 leaves the account short 150 (before: an add to that short, refused), and a
/// flat `first` cannot "reduce" its sibling's long 300 by 250 (before: covered on the account, never judged;
/// now 25 000 on its own book, refused).
#[test]
fn a_mounts_cap_reads_its_own_row_for_a_close_and_a_reduce() {
    let p = || StrategyEngineConfig { cash: 10_000.0, ..Default::default() };
    let run = |first: Vec<(usize, i32, f64)>, second: Vec<(usize, i32, f64)>| {
        let mounts = vec![
            StrategyEngineMount {
                budget: Some(budget(Some(2.0), None)),
                ..mount(Orders(first), &["A"])
            },
            mount(Orders(second), &["A"]),
        ];
        let mut engine = StrategyEngine::new_mounted(flat_a(8), mounts, p());
        engine.run();
        let reports = engine.mount_reports();
        let books: Vec<(f64, usize)> =
            reports.iter().map(|r| (r.rows[0].1.size, r.leverage_refusals)).collect();
        (books, reasons(&engine))
    };
    let (books, reasons) = run(vec![(1, 1, 150.0), (5, -1, 150.0)], vec![(3, -1, 300.0)]);
    assert_eq!(books, [(0.0, 0), (-300.0, 0)], "{reasons:?}");
    let (books, reasons) = run(vec![(3, -1, 250.0)], vec![(1, 1, 300.0)]);
    assert_eq!(books, [(0.0, 1), (300.0, 0)]);
    assert_eq!(capped(&reasons), 1, "{reasons:?}");
}

/// Labelled orders on its own symbol at a bar: `(bar, label, side, qty, order, reduce_only)` each.
struct Placed(Vec<(usize, &'static str, i32, f64, OrderPlacement, bool)>);

impl Strategy<OrderBrokerSimulator> for Placed {
    fn on_bar(&mut self, b: &mut OrderBrokerSimulator, _bar: &Bar) {
        for &(at, label, side, qty, order, reduce_only) in &self.0 {
            if at == b.index {
                OrderBroker::place(b, SymbolId::OWN, label, side, qty, order, reduce_only);
            }
        }
    }
}

/// A HOOK'S ORDERS ARE SUMMED in the order judged, as live's drain counts each intent beside the ones judged
/// before it (the mount's resting orders, decision 0249's amendment of 2026-12-19): two opening orders of one
/// `on_bar`, each under the cap, together over it (25 000): the first fills, the second is refused, whichever
/// comes first.
#[test]
fn a_hooks_orders_are_summed_in_the_order_judged() {
    for (orders, first) in
        [(vec![(1, 1, 150.0), (1, 1, 100.0)], 150.0), (vec![(1, 1, 100.0), (1, 1, 150.0)], 100.0)]
    {
        let p = StrategyEngineConfig {
            cash: 10_000.0,
            max_mount_leverage: Some(2.0),
            ..Default::default()
        };
        let mut engine = StrategyEngine::new(flat_a(4), Orders(orders), p);
        engine.run();
        assert_eq!((engine.core.position_of("A").size, capped(&reasons(&engine))), (first, 1));
    }
}

/// A REDUCE-ONLY order passes unjudged only as a covered reduce of the mount's own row: a protective stop
/// placed beside its entry (`InBarRules::reduce_only_at_fill` caps it at its fill) is judged on the flat
/// row it is sent over, beside the entry resting there (an exit never offsets it: the worse side counts), at
/// the worse of its trigger and the mark, so 100 down (10 000) rests and 250 down (25 000) is refused; and a flat
/// mount's reduce-only sell of 250 against its sibling's long 300, which the ACCOUNT's position would let
/// fill, is refused on its own book. Before, every reduce-only order passed.
#[test]
fn a_reduce_only_order_is_judged_unless_it_covers_the_mounts_own_row() {
    let run = |stop: f64| {
        let p = StrategyEngineConfig {
            cash: 10_000.0,
            max_mount_leverage: Some(2.0),
            in_bar: InBarRules { reduce_only_at_fill: true, ..InBarRules::default() },
            ..Default::default()
        };
        let trigger = OrderPlacement::Stop { trigger: 90.0 };
        let market = OrderPlacement::Market;
        let script =
            Placed(vec![(1, "in", 1, 100.0, market, false), (1, "sl", -1, stop, trigger, true)]);
        let mut engine = StrategyEngine::new(flat_a(4), script, p);
        engine.run();
        (capped(&reasons(&engine)), engine.core.pending_of("A").len())
    };
    assert_eq!(run(100.0), (0, 1), "the stop of its entry rests");
    assert_eq!(run(250.0), (1, 0), "250 down from a flat book");
    let mounts = vec![
        StrategyEngineMount {
            budget: Some(budget(Some(2.0), None)),
            ..mount(Placed(vec![(3, "x", -1, 250.0, OrderPlacement::Market, true)]), &["A"])
        },
        mount(Orders(vec![(1, 1, 300.0)]), &["A"]),
    ];
    let p = StrategyEngineConfig { cash: 10_000.0, ..Default::default() };
    let mut engine = StrategyEngine::new_mounted(flat_a(6), mounts, p);
    engine.run();
    assert_eq!(capped(&reasons(&engine)), 1, "{:?}", reasons(&engine));
    let rows: Vec<f64> = engine.mount_reports().iter().map(|r| r.rows[0].1.size).collect();
    assert_eq!(rows, [0.0, 300.0]);
}

/// A reduce-only order is judged on its STATED size, as live's drain judges it before its engine clamps it to
/// the account's position (review #8): a flat mount's reduce-only sell of 250 against its sibling's long 150 is
/// 25 000 on its own book, refused, where the clamp to the account's 150 (15 000) let it through before.
#[test]
fn a_reduce_only_order_is_judged_on_its_stated_size() {
    let mounts = vec![
        StrategyEngineMount {
            budget: Some(budget(Some(2.0), None)),
            ..mount(Placed(vec![(3, "x", -1, 250.0, OrderPlacement::Market, true)]), &["A"])
        },
        mount(Orders(vec![(1, 1, 150.0)]), &["A"]),
    ];
    let p = StrategyEngineConfig { cash: 10_000.0, ..Default::default() };
    let mut engine = StrategyEngine::new_mounted(flat_a(6), mounts, p);
    engine.run();
    assert_eq!(capped(&reasons(&engine)), 1, "{:?}", reasons(&engine));
    let rows: Vec<f64> = engine.mount_reports().iter().map(|r| r.rows[0].1.size).collect();
    assert_eq!(rows, [0.0, 150.0]);
}

/// A MODIFY is judged as its WHOLE order at its new terms, as live's drain judges it
/// (`vike_risk::mount_leverage_modify_unit`): a resting buy of 100 at 99 grown to 350 (35 000) is refused with its
/// size kept, and so is 300 (30 000), so 100 rests.
#[test]
fn a_modify_is_judged_as_its_whole_order() {
    struct Modifies(Option<OrderStrategyId>);
    impl Strategy<OrderBrokerSimulator> for Modifies {
        fn on_bar(&mut self, b: &mut OrderBrokerSimulator, _bar: &Bar) {
            let rest = OrderPlacement::Limit { price: 99.0 };
            match (b.index, self.0) {
                (1, _) => {
                    self.0 = Some(OrderBroker::place(b, SymbolId::OWN, "q", 1, 100.0, rest, false))
                }
                (2, Some(q)) => OrderBroker::modify(b, q, Some(350.0), None, None),
                (3, Some(q)) => OrderBroker::modify(b, q, Some(300.0), None, None),
                _ => {}
            }
        }
    }
    let p = StrategyEngineConfig {
        cash: 10_000.0,
        max_mount_leverage: Some(2.0),
        ..Default::default()
    };
    let mut engine = StrategyEngine::new(flat_a(5), Modifies(None), p);
    engine.run();
    assert_eq!(capped(&reasons(&engine)), 2, "{:?}", reasons(&engine));
    let resting: Vec<f64> = engine.core.pending_of("A").iter().map(|o| o.size).collect();
    assert_eq!(resting, [100.0]);
}

/// A TIMED order is judged at its RELEASE (`release_held`), the moment the live core judges it too: a buy of
/// 150 released at bar 5 fills on a flat book, and is refused once the run bought 100 meanwhile (25 000),
/// ENDING as live ends it, and UNHEARD: a held order is an inherent verb's (the seam's orders take no release),
/// which mints no id, and an order no id names reports no order event (`end_refused_release`).
#[test]
fn an_order_held_for_its_release_is_judged_at_the_release() {
    struct Timed(bool, Log);
    impl Strategy<OrderBrokerSimulator> for Timed {
        fn on_bar(&mut self, b: &mut OrderBrokerSimulator, _bar: &Bar) {
            if b.index == 1 {
                if self.0 {
                    b.submit("A", 1, 100.0, 0.0, true, None);
                }
                let release = vike_model::OrderRelease { at: 60_000 * 6, price: None };
                b.submit_market_at("A", 1, 150.0, release);
            }
        }
        fn on_order_event(&mut self, _b: &mut OrderBrokerSimulator, event: &OrderEvent) {
            self.1.borrow_mut().push(format!("{:?} {:?}", event.order_strategy_id, event.kind));
        }
    }
    for (bought, held) in [(false, 150.0), (true, 100.0)] {
        let p = StrategyEngineConfig {
            cash: 10_000.0,
            max_mount_leverage: Some(2.0),
            ..Default::default()
        };
        let heard = log();
        let mut engine = StrategyEngine::new(flat_a(8), Timed(bought, heard.clone()), p);
        engine.run();
        let refused = capped(&reasons(&engine));
        assert_eq!((engine.core.position_of("A").size, refused), (held, usize::from(bought)));
        assert_eq!(heard.take(), Vec::<String>::new(), "{bought}: no id, no event");
    }
}

/// Order lists at a bar: `(bar, legs)` each, every leg `(label, leg)`, keeping each leg's id in `placed`;
/// cancels `(bar, k)`, the `k`-th id it was handed. Hears each fill's id number and size.
#[derive(Default)]
struct Grouped {
    log: Log,
    groups: Vec<(usize, Vec<(&'static str, OrderListLeg)>)>,
    cancels: Vec<(usize, usize)>,
    placed: Vec<OrderStrategyId>,
}

impl Strategy<OrderBrokerSimulator> for Grouped {
    fn on_bar(&mut self, b: &mut OrderBrokerSimulator, _bar: &Bar) {
        for (at, legs) in &self.groups {
            if *at == b.index {
                let legs = legs.iter().map(|(t, l)| (t.to_string(), l.clone())).collect();
                self.placed.extend(OrderBroker::place_group(b, SymbolId::OWN, legs));
            }
        }
        for &(at, k) in &self.cancels {
            if at == b.index {
                OrderBroker::cancel(b, self.placed[k]);
            }
        }
    }
    fn on_fill(&mut self, _b: &mut OrderBrokerSimulator, fill: &Fill) {
        let id = number(fill.order_strategy_id);
        self.log.borrow_mut().push(format!("fill {id:?} {}", fill.size));
    }
}

/// A GTC list leg of `side` · `qty` as `order` states it, held for leg `parent`'s fill when given.
fn list_leg(side: i32, qty: f64, order: OrderPlacement, parent: Option<usize>) -> OrderListLeg {
    let (order_type, price, trigger_price, trail) = order.request_terms();
    OrderListLeg {
        side,
        qty,
        order_type,
        price,
        trigger_price,
        trail,
        reduce_only: false,
        time_in_force: TimeInForce::Gtc,
        parent,
        contingency: None,
        linked: Vec::new(),
        order_client_id: None,
    }
}

/// An OTO child is judged WITH its parent when the list is placed, as live's drain judges it, a plain run's
/// and a mount's alike, on the bar lane and the cash-gated one: cap 2 on 10 000, a market buy of 1 arming a
/// breakout buy of 1 000 at 101 reaches 1 001 (100 100), refused whole, so nothing fills. Before, the child
/// was judged only at its parent's fill, while live never judged it at all.
#[test]
fn an_oto_child_is_judged_with_its_parent_when_the_list_is_placed() {
    let legs = vec![
        ("p", list_leg(1, 1.0, OrderPlacement::Market, None)),
        ("c", list_leg(1, 1_000.0, OrderPlacement::Stop { trigger: 101.0 }, Some(0))),
    ];
    for cash_gate in [false, true] {
        let group = || Grouped { groups: vec![(1, legs.clone())], ..Default::default() };
        let p = || StrategyEngineConfig { cash: 10_000.0, cash_gate, ..Default::default() };
        let plain_p = StrategyEngineConfig { max_mount_leverage: Some(2.0), ..p() };
        let mut plain = StrategyEngine::new(flat_a(5), group(), plain_p);
        plain.run();
        assert_eq!(capped(&reasons(&plain)), 1, "{cash_gate}: {:?}", reasons(&plain));
        assert_eq!(plain.core.position_of("A").size, 0.0, "{cash_gate}: nothing filled");
        let mounts = vec![StrategyEngineMount {
            budget: Some(budget(Some(2.0), None)),
            ..mount(group(), &["A"])
        }];
        let mut engine = StrategyEngine::new_mounted(flat_a(5), mounts, p());
        engine.run();
        assert_eq!(capped(&reasons(&engine)), 1, "{cash_gate}: {:?}", reasons(&engine));
        let report = &engine.mount_reports()[0];
        assert_eq!((report.rows[0].1.size, report.leverage_refusals), (0.0, 1), "{cash_gate}");
    }
}

/// `leg` linked OCO to the legs `others`.
fn oco_leg(mut leg: OrderListLeg, others: &[usize]) -> OrderListLeg {
    leg.contingency = Some(ContingencyType::Oco);
    leg.linked = others.to_vec();
    leg
}

/// Cap 2 on 10 000 at a flat 100, a plain run: how many orders the cap refused and what rests, after `legs`
/// are placed as one list at bar 1.
fn one_list(legs: Vec<(&'static str, OrderListLeg)>) -> (usize, usize) {
    let p = StrategyEngineConfig {
        cash: 10_000.0,
        max_mount_leverage: Some(2.0),
        ..Default::default()
    };
    let group = Grouped { groups: vec![(1, legs)], ..Default::default() };
    let mut engine = StrategyEngine::new(flat_a(4), group, p);
    engine.run();
    (capped(&reasons(&engine)), engine.core.pending_of("A").len())
}

/// OCO legs are ALTERNATIVES (review #2): a buy limit of 150 at 99 OCO a breakout buy of 150 at 101 reaches
/// the worst one (15 150), never their sum (30 000), so both rest.
#[test]
fn an_oco_pairs_legs_are_judged_as_alternatives() {
    let legs = vec![
        ("lo", oco_leg(list_leg(1, 150.0, OrderPlacement::Limit { price: 99.0 }, None), &[1])),
        ("hi", oco_leg(list_leg(1, 150.0, OrderPlacement::Stop { trigger: 101.0 }, None), &[0])),
    ];
    assert_eq!(one_list(legs), (0, 2));
}

/// A list's legs are valued at their OWN prices (review #4): a market buy of 1 arming a breakout buy of 150 at
/// 140 reaches 100 + 21 000, refused whole, where valuing the child at the first leg's price (15 100) let it in.
#[test]
fn a_lists_child_priced_above_its_first_leg_is_valued_at_its_own_price() {
    let legs = vec![
        ("p", list_leg(1, 1.0, OrderPlacement::Market, None)),
        ("c", list_leg(1, 150.0, OrderPlacement::Stop { trigger: 140.0 }, Some(0))),
    ];
    assert_eq!(one_list(legs), (1, 0));
}

/// A timed order the cap refuses at its release leaves the mount's list leg filed (review #10): the refused
/// order is an inherent verb's, which no id names, so its end touches no id the mount holds, and the mount's
/// cancel of its leg's id (the second leg's, labelled nothing as the first) then reaches that leg. The list
/// rests first: sent beside the held order, it would count it and be refused itself (live's held releases count).
#[test]
fn a_refused_release_leaves_the_mounts_list_leg_filed() {
    struct Timed(Vec<OrderStrategyId>);
    impl Strategy<OrderBrokerSimulator> for Timed {
        fn on_bar(&mut self, b: &mut OrderBrokerSimulator, _bar: &Bar) {
            let far = |price: f64| OrderPlacement::Limit { price };
            match b.index {
                0 => {
                    let legs = vec![
                        ("".to_string(), oco_leg(list_leg(1, 1.0, far(50.0), None), &[1])),
                        ("".to_string(), oco_leg(list_leg(1, 1.0, far(40.0), None), &[0])),
                    ];
                    self.0 = OrderBroker::place_group(b, SymbolId::OWN, legs);
                }
                1 => {
                    b.submit("A", 1, 100.0, 0.0, true, None);
                    let release = vike_model::OrderRelease { at: 60_000 * 6, price: None };
                    b.submit_market_at("A", 1, 150.0, release);
                }
                6 => OrderBroker::cancel(b, self.0[1]),
                _ => {}
            }
        }
    }
    let budget = Some(budget(Some(2.0), None));
    let mounts = vec![StrategyEngineMount { budget, ..mount(Timed(Vec::new()), &["A"]) }];
    let p = StrategyEngineConfig { cash: 10_000.0, ..Default::default() };
    let mut engine = StrategyEngine::new_mounted(flat_a(8), mounts, p);
    engine.run();
    assert_eq!(capped(&reasons(&engine)), 1, "the release: {:?}", reasons(&engine));
    let resting: Vec<f64> = engine.core.pending_of("A").iter().filter_map(|o| o.price).collect();
    assert!(!resting.contains(&40.0), "its own cancel reached its leg: {resting:?}");
}

/// Cap 2 on 10 000 at a flat 100, a plain run of `strategy` over `bars`.
fn capped_run<S: Strategy<OrderBrokerSimulator>>(
    bars: Vec<(String, Vec<Bar>)>,
    strategy: S,
) -> StrategyEngine<S> {
    let p = StrategyEngineConfig {
        cash: 10_000.0,
        max_mount_leverage: Some(2.0),
        ..Default::default()
    };
    let mut engine = StrategyEngine::new(bars, strategy, p);
    engine.run();
    engine
}

/// An OPENING order is valued at the WORSE of its own price and the mark (review round 4 #1): a sell limit of
/// 300 at 1 fills near the mark (30 000, refused; it counted 300 and filled before), and a resting buy of 150
/// at 50 (15 000 at the mark) re-priced to 140, through the market, is judged on all it rests at the new
/// price (21 000, refused with its price kept; a price-only modify passed and filled before).
#[test]
fn an_order_priced_through_the_market_counts_at_the_market() {
    struct Through(Option<OrderStrategyId>);
    impl Strategy<OrderBrokerSimulator> for Through {
        fn on_bar(&mut self, b: &mut OrderBrokerSimulator, _bar: &Bar) {
            let low = OrderPlacement::Limit { price: 1.0 };
            let below = OrderPlacement::Limit { price: 50.0 };
            match (b.index, self.0) {
                (1, _) => {
                    OrderBroker::place(b, SymbolId::OWN, "s", -1, 300.0, low, false);
                    self.0 =
                        Some(OrderBroker::place(b, SymbolId::OWN, "q", 1, 150.0, below, false));
                }
                (2, Some(q)) => OrderBroker::modify(b, q, None, Some(140.0), None),
                _ => {}
            }
        }
    }
    let engine = capped_run(flat_a(5), Through(None));
    assert_eq!(capped(&reasons(&engine)), 2, "{:?}", reasons(&engine));
    assert_eq!(engine.core.position_of("A").size, 0.0, "nothing filled");
    let resting: Vec<Option<f64>> = engine.core.pending_of("A").iter().map(|o| o.price).collect();
    assert_eq!(resting, [Some(50.0)], "the buy keeps its price");
}

/// A modify that grows a PARKED OTO child is judged with the parent that arms it, as its list was (review
/// round 4 #2): a buy of 1 at 50 arming a buy of 100 at 101 passes (10 201); growing the parked child to 300
/// adds 200 to the parent's 1 (20 301), refused. Before, the modify found no resting order and resized the
/// parked leg unjudged.
#[test]
fn a_modify_of_a_parked_child_is_judged_with_its_parent() {
    struct Grow(Vec<OrderStrategyId>);
    impl Strategy<OrderBrokerSimulator> for Grow {
        fn on_bar(&mut self, b: &mut OrderBrokerSimulator, _bar: &Bar) {
            let at = |price: f64| OrderPlacement::Limit { price };
            match b.index {
                1 => {
                    let parent = list_leg(1, 1.0, at(50.0), None);
                    let child = list_leg(1, 100.0, at(101.0), Some(0));
                    let legs = vec![("p".into(), parent), ("c".into(), child)];
                    self.0 = OrderBroker::place_group(b, SymbolId::OWN, legs);
                }
                2 => OrderBroker::modify(b, self.0[1], Some(300.0), None, None),
                _ => {}
            }
        }
    }
    let engine = capped_run(flat_a(5), Grow(Vec::new()));
    assert_eq!(capped(&reasons(&engine)), 1, "{:?}", reasons(&engine));
}

/// A size-only grow of a PARKED child on the OPPOSITE side of its parent is judged on its WHOLE new size after
/// the parent, exactly as its list was (review round 5 #1): a buy of 100 at 99 arming a sell of 100 at 110,
/// grown to 350, reaches 250 short at 110 (27 500), refused, where its growth alone (16 500) passed; a
/// size-only decrease passes.
#[test]
fn a_grow_of_a_parked_child_on_the_far_side_is_judged_on_its_whole_size() {
    struct Far(Vec<OrderStrategyId>);
    impl Strategy<OrderBrokerSimulator> for Far {
        fn on_bar(&mut self, b: &mut OrderBrokerSimulator, _bar: &Bar) {
            let at = |price: f64| OrderPlacement::Limit { price };
            match b.index {
                1 => {
                    let parent = list_leg(1, 100.0, at(99.0), None);
                    let child = list_leg(-1, 100.0, at(110.0), Some(0));
                    let legs = vec![("p".into(), parent), ("c".into(), child)];
                    self.0 = OrderBroker::place_group(b, SymbolId::OWN, legs);
                }
                2 => OrderBroker::modify(b, self.0[1], Some(350.0), None, None),
                3 => OrderBroker::modify(b, self.0[1], Some(50.0), None, None),
                _ => {}
            }
        }
    }
    let engine = capped_run(flat_a(5), Far(Vec::new()));
    assert_eq!(capped(&reasons(&engine)), 1, "the grow alone: {:?}", reasons(&engine));
}

/// A PRICE-ONLY modify of a parked exit its own list covers passes (review round 5 #2): a resting buy of 190
/// at 99 with its reduce-only stop and target parked under it, the run long 10 since (a market buy beside the
/// resting entry, at the cap with it), re-prices its stop at 101 (the cap 20 020); the stop covers what its
/// entry puts on, so it adds nothing and passes unjudged. Judged as its whole list, it read 200 at 101 (20 200)
/// and was refused: the cover is what lets it through.
#[test]
fn a_repriced_parked_exit_its_list_covers_passes() {
    struct Reprice(Vec<OrderStrategyId>);
    impl Strategy<OrderBrokerSimulator> for Reprice {
        fn on_bar(&mut self, b: &mut OrderBrokerSimulator, _bar: &Bar) {
            let exit = |order: OrderPlacement, other: usize| {
                let leg = OrderListLeg { reduce_only: true, ..list_leg(-1, 190.0, order, Some(0)) };
                oco_leg(leg, &[other])
            };
            let below = OrderPlacement::Limit { price: 99.0 };
            match b.index {
                1 => {
                    let legs = vec![
                        ("in".into(), list_leg(1, 190.0, below, None)),
                        ("sl".into(), exit(OrderPlacement::Stop { trigger: 90.0 }, 2)),
                        ("tp".into(), exit(OrderPlacement::Limit { price: 110.0 }, 1)),
                    ];
                    self.0 = OrderBroker::place_group(b, SymbolId::OWN, legs);
                }
                2 => {
                    OrderBroker::place(
                        b,
                        SymbolId::OWN,
                        "m",
                        1,
                        10.0,
                        OrderPlacement::Market,
                        false,
                    );
                }
                4 => OrderBroker::modify(b, self.0[1], None, Some(85.0), None),
                _ => {}
            }
        }
    }
    // at 100 to bar 3, then 101: the entry at 99 never fills
    let mut bars = flat_a(6);
    for b in &mut bars[0].1[4..] {
        (b.open, b.high, b.low, b.close) = (101.0, 101.0, 101.0, 101.0);
    }
    let engine = capped_run(bars, Reprice(Vec::new()));
    assert_eq!(capped(&reasons(&engine)), 0, "{:?}", reasons(&engine));
    assert_eq!(engine.core.position_of("A").size, 10.0);
}

/// A STOP-LIMIT keeps its LIMIT as its price when a modify names only a trigger (review round 5 #6): a buy of
/// 140 stopping at 120 with a limit of 135 (18 900) grown to 160 with a new trigger of 101 rests 160 at 135
/// (21 600), refused; valued at the new trigger it read 16 160 and passed.
#[test]
fn a_stop_limits_modify_keeps_its_limit_as_its_price() {
    struct Trigger(Option<OrderStrategyId>);
    impl Strategy<OrderBrokerSimulator> for Trigger {
        fn on_bar(&mut self, b: &mut OrderBrokerSimulator, _bar: &Bar) {
            let stop_limit = OrderPlacement::StopLimit { trigger: 120.0, limit: 135.0 };
            match (b.index, self.0) {
                (1, _) => {
                    self.0 = Some(OrderBroker::place(
                        b,
                        SymbolId::OWN,
                        "s",
                        1,
                        140.0,
                        stop_limit,
                        false,
                    ));
                }
                (2, Some(s)) => OrderBroker::modify(b, s, Some(160.0), None, Some(101.0)),
                _ => {}
            }
        }
    }
    let engine = capped_run(flat_a(5), Trigger(None));
    assert_eq!(capped(&reasons(&engine)), 1, "{:?}", reasons(&engine));
}

/// A COMBO is judged as ONE unit, all its legs or none (review round 4 #3): a roll of a long 150 of `A` into
/// 150 of `B` holds 15 000 either way and rests (judged leg by leg, `B`'s leg counted 30 000 beside the long
/// and was refused), while a combo buying 110 of each on a flat book reaches 22 000, refused (each leg alone
/// was 11 000).
#[test]
fn a_combo_is_judged_as_one_unit() {
    struct Combo {
        bought: f64,
        ratios: [i32; 2],
        qty: f64,
    }
    impl Strategy<OrderBrokerSimulator> for Combo {
        fn on_bar(&mut self, b: &mut OrderBrokerSimulator, bar: &Bar) {
            if bar.symbol.as_deref() != Some("B") {
                return;
            }
            if b.index == 1 && self.bought > 0.0 {
                let a = OrderBroker::symbol(b, "A").expect("A is a symbol of the run");
                OrderBroker::place(b, a, "", 1, self.bought, OrderPlacement::Market, false);
            }
            if b.index == 3 {
                let leg = |symbol: &str, ratio| vike_model::OrderComboLeg {
                    symbol: symbol.into(),
                    ratio,
                    limit: None,
                };
                b.submit_combo(&vike_model::OrderCombo {
                    venue: vike_model::Venue::Sim,
                    side: 1,
                    qty: self.qty,
                    legs: vec![leg("A", self.ratios[0]), leg("B", self.ratios[1])],
                    net_limit: None,
                    time_in_force: TimeInForce::default(),
                    account: None,
                    order_client_id: None,
                });
            }
        }
    }
    for (bought, ratios, qty, refused) in [(150.0, [-1, 1], 150.0, 0), (0.0, [1, 1], 110.0, 1)] {
        let flat = vike_simulator::test_support::flat_minute_bars(6, 100.0, 1_000.0);
        let bars = vec![("A".to_string(), flat.clone()), ("B".to_string(), flat)];
        let engine = capped_run(bars, Combo { bought, ratios, qty });
        assert_eq!(capped(&reasons(&engine)), refused, "{bought}: {:?}", reasons(&engine));
    }
}

/// A bracket's exits net its row in QUANTITY (review round 4 #4): flat, a market buy of 190 with reduce-only
/// exits OCO under it, a stop at 90 and a take-profit at 300, is its entry (19 000) and goes; netting in
/// notional counted the far target as 57 000 of profit against the entry and refused it.
#[test]
fn a_brackets_far_take_profit_is_no_exposure() {
    let exit = |order: OrderPlacement, other: usize| {
        let leg = OrderListLeg { reduce_only: true, ..list_leg(-1, 190.0, order, Some(0)) };
        oco_leg(leg, &[other])
    };
    let legs = vec![
        ("in", list_leg(1, 190.0, OrderPlacement::Market, None)),
        ("sl", exit(OrderPlacement::Stop { trigger: 90.0 }, 2)),
        ("tp", exit(OrderPlacement::Limit { price: 300.0 }, 1)),
    ];
    assert_eq!(one_list(legs).0, 0);
}

/// A list leg labelled nothing in a portfolio run is filed under its mount's id like any other leg: its fill
/// reaches the mount that placed it, under the id that mount holds, and books into that mount's row, and a
/// mount's cancel of its leg's id reaches its own leg and not its sibling's, which holds the same id number.
#[test]
fn an_unlabelled_list_leg_stays_its_own_mounts() {
    // an OCO pair, both legs labelled nothing: a far limit (each mount's id 1), then the leg that fills (id 2)
    let oco = |a: OrderPlacement, b: OrderPlacement, qty: f64| {
        let link = |mut leg: OrderListLeg, other: usize| {
            leg.contingency = Some(ContingencyType::Oco);
            leg.linked = vec![other];
            leg
        };
        let first = link(list_leg(1, 1.0, a, None), 1);
        vec![("", first), ("", link(list_leg(1, qty, b, None), 0))]
    };
    let far = |price: f64| OrderPlacement::Limit { price };
    let logs = [log(), log()];
    let buy = |log: &Log, qty: f64| Grouped {
        log: log.clone(),
        groups: vec![(1, oco(far(50.0), OrderPlacement::Market, qty))],
        ..Default::default()
    };
    let mounts = vec![mount(buy(&logs[0], 1.0), &["A"]), mount(buy(&logs[1], 2.0), &["A"])];
    let mut engine = StrategyEngine::new_mounted(flat_a(4), mounts, Default::default());
    engine.run();
    let heard = logs.map(|l| l.take());
    assert_eq!(heard, [["fill Some(2) 1"], ["fill Some(2) 2"]], "each mount hears its own leg");
    let rows: Vec<f64> = engine.mount_reports().iter().map(|r| r.rows[0].1.size).collect();
    assert_eq!(rows, [1.0, 2.0]);

    // the first mount cancels its leg at 40, its id 2; the sibling's id 2 is its leg at 35
    let rest = |prices: [f64; 2], cancels: Vec<(usize, usize)>| Grouped {
        groups: vec![(1, oco(far(prices[0]), far(prices[1]), 1.0))],
        cancels,
        ..Default::default()
    };
    let first = rest([50.0, 40.0], vec![(2, 1)]);
    let mounts = vec![mount(first, &["A"]), mount(rest([45.0, 35.0], Vec::new()), &["A"])];
    let mut engine = StrategyEngine::new_mounted(flat_a(4), mounts, Default::default());
    engine.run();
    let resting: Vec<f64> = engine.core.pending_of("A").iter().filter_map(|o| o.price).collect();
    let its_own_went = !resting.contains(&40.0);
    let siblings_stay = resting.contains(&45.0) && resting.contains(&35.0);
    assert!(its_own_went && siblings_stay, "{resting:?}");
}

/// **A modify of an order that FILLED in the very bar the budget latched the mount is `NoSuchOrder`'s, not the
/// latch's** (the core retires an id at its order's terminal): the latch cancels nothing of it (it rests nowhere), so
/// the bar after, when the strategy re-sizes it, no cancelled key names it. `late` (id 3) is sent at bar 3, fills at
/// bar 4's open, and the loss of the mount's long 100 passes its budget at bar 4's close.
#[test]
fn a_modify_of_an_order_filled_in_the_latchs_own_bar_is_heard_no_such_order() {
    let first = log();
    let labelled = Labelled {
        log: first.clone(),
        places: vec![
            (1, "entry", 100.0, OrderPlacement::Market),
            (1, "wait", 1.0, OrderPlacement::Limit { price: 50.0 }),
            (3, "late", 1.0, OrderPlacement::Market),
        ],
        modifies: vec![(5, 2)],
        ..Default::default()
    };
    let loss = vike_model::MountBudget {
        loss_action: vike_model::MountLossAction::CancelOnly,
        ..budget(None, Some(500.0))
    };
    let mounts = vec![StrategyEngineMount { budget: Some(loss), ..mount(labelled, &["A"]) }];
    let p = StrategyEngineConfig { cash: 100_000.0, ..Default::default() };
    let mut engine = StrategyEngine::new_mounted(falling_a(), mounts, p);
    engine.run();
    let denial = vike_model::RefusalOrderDenial::NoSuchOrder;
    let refused = OrderEventKind::ModifyDenied {
        error: vike_errors::NestedError::new(denial.error_code()),
        denial,
    };
    let heard = first.take();
    assert!(heard.contains(&"fill Some(3) A 1".to_string()), "it filled at bar 4: {heard:?}");
    assert_eq!(heard.last(), Some(&format!("end Some(3) {refused:?}")), "{heard:?}");
    assert!(engine.core.dropped.is_empty(), "NoSuchOrder drops no row");
}
