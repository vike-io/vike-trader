//! The bench every suite drives a rule on by hand: a recording `OrderBroker` (every verb the
//! language sends, in order, and the position the test says its fills make), a rule written as a
//! function of the bar's index, and the three doors (`Bench::bar`, `Bench::fill`, `Bench::end`).
//! A verb on another symbol than the run's own is recorded as `Call::On`, by its name in the recorder's universe
//! (the run's own symbol, then the symbols the run trades, as a live mount's).
//!
//! The recorder mints each order's id as a broker does (`vike_model::OrderStrategyIds`: places, list
//! legs and refusals share one counter) and shows the order as its HANDLE, `<label>#<id>`: the label
//! the language gave it (the rule's name) and the id it was handed. A test names an order by its
//! handle; the bench turns a handle back into its id for a fill or an end.

use std::collections::HashMap;

use vike_marketdata::Bar;
use vike_model::{
    Fill, FillMode, OrderBroker, OrderEvent, OrderEventKind, OrderListLeg, OrderPlacement,
    OrderStrategyId, OrderStrategyIds, Strategy, SymbolId, SymbolIds,
};
use vike_tactics::{Rule, RuleDefaults, RuleRun, Tactics, TacticsBookBinding, TacticsBookLot};

pub const BAR_MS: i64 = 60_000;
pub const SYMBOL: &str = "X";

/// One verb the language sent, each order by its handle (`<label>#<id>`, the module doc).
#[derive(Debug, Clone, PartialEq)]
pub enum Call {
    Place {
        handle: String,
        side: i32,
        qty: f64,
        order: OrderPlacement,
        reduce_only: bool,
    },
    /// A leg of an exit: `joins` is the handle of the exit's first leg it joined, `None` for that first leg.
    Leg {
        joins: Option<String>,
        handle: String,
        side: i32,
        qty: f64,
        order: OrderPlacement,
    },
    AtClose {
        handle: String,
        side: i32,
        qty: f64,
        reduce_only: bool,
    },
    Modify {
        handle: String,
        qty: Option<f64>,
        price: Option<f64>,
        trigger: Option<f64>,
    },
    Cancel {
        handle: String,
    },
    Deny {
        handle: String,
        qty: f64,
        error: vike_errors::ErrorCode,
    },
    /// An order list, each leg by its handle, in leg order.
    Group(Vec<(String, OrderListLeg)>),
    /// A verb naming another symbol than the run's own ([`SYMBOL`], recorded bare), by its name.
    On(String, Box<Call>),
}

/// A broker that records what it is sent and reads back what the test set.
#[derive(Default)]
pub struct Recorder {
    pub calls: Vec<Call>,
    /// `(handle, side)` of every order placed or refused, never drained: the order of id `k` at `k - 1`.
    pub placed: Vec<(String, i32)>,
    /// The mount's counter every placing verb mints from.
    pub ids: OrderStrategyIds,
    /// The position of [`SYMBOL`] and of any symbol not in `others`.
    pub position: f64,
    /// The position of each other symbol a fill made one on (`Bench::fill_on`).
    pub others: HashMap<String, f64>,
    pub avg: f64,
    pub mark: f64,
    pub now: i64,
    pub bars: Vec<Bar>,
    /// `OrderBroker::rests_reduce_only_while_flat`: the reference's backtest rule (on in the bench,
    /// as the lab runs), or the live one.
    pub reference: bool,
    /// The universe (`OrderBroker::symbols`): [`SYMBOL`], then the symbols the run trades ([`universe`]).
    pub universe: Vec<String>,
}

/// The universe of a recorder `run` drives: the run's own [`SYMBOL`], then each symbol it trades, as a live mount's.
pub fn universe<R: Rule>(run: &RuleRun<R>) -> Vec<String> {
    std::iter::once(SYMBOL.to_string()).chain(Strategy::<Recorder>::symbols(run)).collect()
}

impl Recorder {
    /// `call`, sent on `symbol`: bare on the run's own (`RuleRun::new`'s, the one the bench mounts),
    /// [`Call::On`] on any other, by its name.
    fn record(&mut self, symbol: SymbolId, call: Call) {
        let call = if symbol == SymbolId::OWN {
            call
        } else {
            Call::On(self.symbol_name(symbol).to_string(), Box::new(call))
        };
        self.calls.push(call);
    }

    /// The next id, for an order labelled `label` on `side`, and its handle.
    fn mint(&mut self, label: &str, side: i32) -> (OrderStrategyId, String) {
        let id = self.ids.mint();
        let handle = format!("{label}#{id}");
        self.placed.push((handle.clone(), side));
        (id, handle)
    }

    /// The handle of the order `id` names.
    pub fn handle(&self, id: OrderStrategyId) -> String {
        let at = usize::try_from(id.get() - 1).expect("an id the recorder minted");
        self.placed[at].0.clone()
    }

    /// The id of the order `handle` shows, and its side.
    pub fn id_of(&self, handle: &str) -> (OrderStrategyId, i32) {
        let at = self.placed.iter().position(|(h, _)| h == handle);
        let at = at.unwrap_or_else(|| panic!("no order was placed as {handle}"));
        let id = OrderStrategyId::new(at as u64 + 1).expect("ids count from 1");
        (id, self.placed[at].1)
    }
}

impl OrderBroker for Recorder {
    fn place(
        &mut self,
        symbol: SymbolId,
        label: &str,
        side: i32,
        qty: f64,
        order: OrderPlacement,
        reduce_only: bool,
    ) -> OrderStrategyId {
        let (id, handle) = self.mint(label, side);
        self.record(symbol, Call::Place { handle, side, qty, order, reduce_only });
        id
    }
    fn place_exit_leg(
        &mut self,
        symbol: SymbolId,
        joins: Option<OrderStrategyId>,
        label: &str,
        side: i32,
        qty: f64,
        order: OrderPlacement,
    ) -> OrderStrategyId {
        let joins = joins.map(|first| self.handle(first));
        let (id, handle) = self.mint(label, side);
        self.record(symbol, Call::Leg { joins, handle, side, qty, order });
        id
    }
    fn place_at_close(
        &mut self,
        symbol: SymbolId,
        label: &str,
        side: i32,
        qty: f64,
        reduce_only: bool,
    ) -> OrderStrategyId {
        let (id, handle) = self.mint(label, side);
        self.record(symbol, Call::AtClose { handle, side, qty, reduce_only });
        id
    }
    fn place_group(
        &mut self,
        symbol: SymbolId,
        legs: Vec<(String, OrderListLeg)>,
    ) -> Vec<OrderStrategyId> {
        let mut ids = Vec::with_capacity(legs.len());
        let mut shown = Vec::with_capacity(legs.len());
        for (label, leg) in legs {
            let (id, handle) = self.mint(&label, leg.side);
            ids.push(id);
            shown.push((handle, leg));
        }
        self.record(symbol, Call::Group(shown));
        ids
    }
    fn modify(
        &mut self,
        order: OrderStrategyId,
        qty: Option<f64>,
        price: Option<f64>,
        trigger: Option<f64>,
    ) {
        let handle = self.handle(order);
        self.calls.push(Call::Modify { handle, qty, price, trigger });
    }
    fn cancel(&mut self, order: OrderStrategyId) {
        let handle = self.handle(order);
        self.calls.push(Call::Cancel { handle });
    }
    fn deny(
        &mut self,
        symbol: SymbolId,
        label: &str,
        qty: f64,
        error: vike_errors::ErrorCode,
    ) -> OrderStrategyId {
        let (id, handle) = self.mint(label, 0);
        self.record(symbol, Call::Deny { handle, qty, error });
        id
    }
    fn average_price(&self, _symbol: SymbolId) -> f64 {
        self.avg
    }
    fn rests_reduce_only_while_flat(&self) -> bool {
        self.reference
    }
    fn position(&self, symbol: SymbolId) -> f64 {
        self.others.get(self.symbol_name(symbol)).copied().unwrap_or(self.position)
    }
    fn symbols(&self) -> SymbolIds {
        SymbolIds::new(self.universe.len())
    }
    fn symbol_name(&self, id: SymbolId) -> &str {
        self.universe.get(id.index()).map_or("", String::as_str)
    }
    fn price(&self, _symbol: SymbolId) -> f64 {
        self.mark
    }
    fn equity(&self) -> f64 {
        1_000.0
    }
    fn bars(&self, _symbol: SymbolId) -> &[Bar] {
        &self.bars
    }
    fn index(&self) -> usize {
        self.bars.len().saturating_sub(1)
    }
    fn now(&self) -> i64 {
        self.now
    }
}

/// What a script does on bar `k` (and after a fill inside bar `k`).
pub type Step = fn(&mut Tactics<'_>, i64);

/// A rule written as what it does on bar `k`, and after a fill inside bar `k`.
pub struct Script {
    pub header: RuleDefaults,
    pub on_bar: Step,
    pub after_fill: Step,
    /// What the rule saw: `(k, position, avg_entry_price)` on every bar.
    pub seen: Vec<(i64, f64, f64)>,
    /// The lots and bindings it saw on every bar.
    pub lots: Vec<(Vec<TacticsBookLot>, Vec<TacticsBookBinding>)>,
    /// The `k` of every bar `after_fill` ran with.
    pub reruns: Vec<i64>,
}

pub fn quiet(_: &mut Tactics<'_>, _: i64) {}

impl Rule for Script {
    fn defaults(&self) -> RuleDefaults {
        self.header
    }
    fn on_bar(&mut self, strategy: &mut Tactics<'_>, bar: &Bar) {
        let k = bar.timestamp / BAR_MS;
        self.seen.push((k, strategy.position(), strategy.avg_entry_price()));
        self.lots.push((strategy.open_trades().to_vec(), strategy.bindings().to_vec()));
        (self.on_bar)(strategy, k);
    }
    fn after_fill(&mut self, strategy: &mut Tactics<'_>, bar: &Bar) {
        self.reruns.push(bar.timestamp / BAR_MS);
        (self.after_fill)(strategy, bar.timestamp / BAR_MS);
    }
}

pub fn script(on_bar: Step) -> Script {
    let (seen, lots, reruns) = (Vec::new(), Vec::new(), Vec::new());
    Script { header: RuleDefaults::PLAIN, on_bar, after_fill: quiet, seen, lots, reruns }
}

/// A flat bar `k` at `price`.
pub fn bar(k: i64, price: f64) -> Bar {
    Bar {
        timestamp: k * BAR_MS,
        open: price,
        high: price,
        low: price,
        close: price,
        volume: 0.0,
        symbol: None,
    }
}

/// A rule on the recorder, driven by hand.
pub struct Bench {
    pub run: RuleRun<Script>,
    pub broker: Recorder,
}

impl Bench {
    /// `run`, with a tick of 0.01.
    pub fn new(run: RuleRun<Script>) -> Bench {
        let universe = universe(&run);
        let broker = Recorder { mark: 100.0, reference: true, universe, ..Recorder::default() };
        Bench { run: run.tick(0.01), broker }
    }

    pub fn of(on_bar: Step) -> Bench {
        Bench::new(
            RuleRun::new(script(on_bar), vike_marketdata::Symbol::new(SYMBOL))
                .trade_size(vike_model::order_units(1.0)),
        )
    }

    /// The process restarts: a new run of `on_bar` over a new [`Script`] with this run's header, options and
    /// symbols, [`Bench::of`]'s size and tick, on the SAME recorder (its ids, position and bars, as a venue
    /// outlives the process), holding what this run saved (`Strategy::save_state`, then `Strategy::load_state`;
    /// a run that saves nothing loads nothing).
    pub fn restarted(self, on_bar: Step) -> Bench {
        let saved = Strategy::<Recorder>::save_state(&self.run);
        self.restarted_from(saved, on_bar)
    }

    /// [`Bench::restarted`] from `saved`, a save this run made earlier: what the old process heard after it is lost.
    pub fn restarted_from(self, saved: Option<vike_model::StrategyState>, on_bar: Step) -> Bench {
        let rule = Script { header: self.run.rule().header, ..script(on_bar) };
        let symbols = Strategy::<Recorder>::symbols(&self.run);
        let run = RuleRun::new(rule, vike_marketdata::Symbol::new(SYMBOL))
            .trades(&symbols)
            .with(self.run.options())
            .trade_size(vike_model::order_units(1.0))
            .tick(0.01);
        let mut bench = Bench { run, broker: self.broker };
        if let Some(state) = saved {
            Strategy::<Recorder>::load_state(&mut bench.run, &state).expect("the saved book loads");
        }
        bench
    }

    /// Bar `k` at `price` closes: the rule runs. What it sent.
    pub fn bar(&mut self, k: i64, price: f64) -> Vec<Call> {
        let b = bar(k, price);
        self.broker.now = b.timestamp;
        self.broker.mark = price;
        self.run.on_bar(&mut self.broker, &b);
        self.broker.bars.push(b);
        std::mem::take(&mut self.broker.calls)
    }

    /// The order `handle` shows fills `size` at `price`, stamped `ts`: the position moves by its side
    /// (read off what was placed as it), and the average is `price` when it opens. What the
    /// language sent in answer.
    pub fn fill_at(&mut self, handle: &str, size: f64, price: f64, ts: i64) -> Vec<Call> {
        let side = self.broker.id_of(handle).1;
        self.fill_side(Some(handle), side, size, price, ts)
    }

    /// A fill of `handle` stamped inside the bar after the last one closed.
    pub fn fill(&mut self, handle: &str, size: f64, price: f64) -> Vec<Call> {
        let ts = self.broker.bars.last().map_or(0, |b| b.timestamp + BAR_MS);
        self.fill_at(handle, size, price, ts)
    }

    /// A fill of `handle` at the CLOSE of the last bar closed (`FillMode::Close`), stamped at that bar's end: the stamp
    /// of a fill inside the bar after it, which only the mode tells apart.
    pub fn fill_at_close(&mut self, handle: &str, size: f64, price: f64) -> Vec<Call> {
        let ts = self.broker.bars.last().map_or(0, |b| b.timestamp + BAR_MS);
        let side = self.broker.id_of(handle).1;
        self.fill_made(Some(handle), side, size, price, (ts, FillMode::Close))
    }

    /// A fill of the order `handle` shows (`None`: the engine's own), of `side`, on a bar's walk
    /// (`FillMode::NextOpen`).
    pub fn fill_side(
        &mut self,
        handle: Option<&str>,
        side: i32,
        size: f64,
        price: f64,
        ts: i64,
    ) -> Vec<Call> {
        self.fill_made(handle, side, size, price, (ts, FillMode::NextOpen))
    }

    /// [`Bench::fill_side`] stamped `ts` and made in `mode`.
    fn fill_made(
        &mut self,
        handle: Option<&str>,
        side: i32,
        size: f64,
        price: f64,
        (ts, mode): (i64, FillMode),
    ) -> Vec<Call> {
        let order_strategy_id = handle.map(|h| self.broker.id_of(h).0);
        let before = self.broker.position;
        self.broker.position += f64::from(side) * size;
        if self.broker.position == 0.0 {
            self.broker.avg = 0.0;
        } else if before == 0.0 || (before > 0.0) != (self.broker.position > 0.0) {
            self.broker.avg = price;
        }
        self.broker.now = ts;
        let fill = Fill {
            side,
            size,
            price,
            commission: 0.0,
            timestamp: ts,
            is_maker: false,
            symbol: SYMBOL.into(),
            mode,
            order_strategy_id,
            rebalance_strategy_id: None,
        };
        self.run.on_fill(&mut self.broker, &fill);
        std::mem::take(&mut self.broker.calls)
    }

    /// [`Bench::fill`] of an order on `symbol`, another than the run's own: that symbol's position
    /// moves by its side.
    pub fn fill_on(&mut self, symbol: &str, handle: &str, size: f64, price: f64) -> Vec<Call> {
        let (id, side) = self.broker.id_of(handle);
        *self.broker.others.entry(symbol.to_string()).or_default() += f64::from(side) * size;
        let ts = self.broker.bars.last().map_or(0, |b| b.timestamp + BAR_MS);
        self.broker.now = ts;
        let fill = Fill {
            side,
            size,
            price,
            commission: 0.0,
            timestamp: ts,
            is_maker: false,
            symbol: symbol.into(),
            mode: FillMode::NextOpen,
            order_strategy_id: Some(id),
            rebalance_strategy_id: None,
        };
        self.run.on_fill(&mut self.broker, &fill);
        std::mem::take(&mut self.broker.calls)
    }

    /// The order `handle` shows ended without a fill (`kind`).
    pub fn end(&mut self, handle: &str, kind: OrderEventKind) -> Vec<Call> {
        let event = OrderEvent {
            order_strategy_id: Some(self.broker.id_of(handle).0),
            rebalance_strategy_id: None,
            kind,
        };
        self.run.on_order_event(&mut self.broker, &event);
        std::mem::take(&mut self.broker.calls)
    }
}
