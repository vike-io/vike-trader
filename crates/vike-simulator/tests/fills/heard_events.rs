//! The events a strategy HEARS beside its market, as live hears them (`TickEvent::Reference`, `Mark`,
//! `Flow`, `FeedStatus`, and a traded leg on another venue, `StrategyEngineConfig::reference_legs`):
//!
//! 1. each heard event reaches its hook with its payload, in time order, not warmup-gated, and fills
//!    nothing, samples no equity and moves no warmup index;
//! 2. a strategy that ignores the hooks runs byte-identically with heard events on its tape and without;
//! 3. a traded leg fills on its own events and reaches no hook: its touch is heard on
//!    `on_tick_quote_reference` as the `Reference` events beside it, and an order naming it fills on its own
//!    tape;
//! 4. the ONE delivery order both engines keep (decision 0313's parity row): a fill of an order reaches `on_fill`
//!    BEFORE that order's terminal event, a `Filled` end and a `Canceled` that caps a partial fill alike, on the bar
//!    lane and on the tick lane (`StrategyEngine::deliver_order_ends` runs before a market hook, never while a
//!    fill is delivered);
//! 5. order events are heard by DECLARATION (`Strategy::hears_order_events`, read once a run and once a mount):
//!    a strategy, or a portfolio mount, that answers `false` hears no order event at all, and its fills still come.

use std::cell::RefCell;
use std::rc::Rc;

use vike_fills::queue_model::QueueModelKind;
use vike_marketdata::{Bar, L2Book, Symbol};
use vike_marketdata::{L2BookLevel, L2BookUpdate, L2BookUpdateKind, TickQuote, TickTrade};
use vike_model::SymbolId;
use vike_model::{
    FeedStatus, Fill, FlowToxicity, OrderBroker, OrderEvent, OrderEventKind, OrderPlacement,
    OrderStrategyId, Strategy, TickMark, Venue,
};
use vike_simulator::test_support::{quote, trade};
use vike_simulator::{
    FillModelKind, OrderBrokerSimulator, StrategyEngine, StrategyEngineConfig, StrategyEngineMount,
    TickEvent,
};

/// Every hook call, spelled with its payload.
#[derive(Clone, Default)]
struct Ear {
    heard: Rc<RefCell<Vec<String>>>,
    warmup: usize,
    /// Buys this symbol once, on the first reference quote.
    hedge: Option<&'static str>,
}

impl Ear {
    fn note(&self, line: String) {
        self.heard.borrow_mut().push(line);
    }
}

impl Strategy<OrderBrokerSimulator> for Ear {
    fn warmup(&self) -> usize {
        self.warmup
    }
    fn on_tick_quote(&mut self, _b: &mut OrderBrokerSimulator, q: &TickQuote) {
        self.note(format!("quote {} {}", q.symbol, q.timestamp));
    }
    fn on_tick_trade(&mut self, _b: &mut OrderBrokerSimulator, t: &TickTrade) {
        self.note(format!("trade {} {}", t.symbol, t.timestamp));
    }
    fn on_tick_quote_reference(
        &mut self,
        b: &mut OrderBrokerSimulator,
        venue: Venue,
        q: &TickQuote,
    ) {
        let (bid, ask, symbol, ts) = (q.bid, q.ask, &q.symbol, q.timestamp);
        self.note(format!("reference {venue} {symbol} {bid}/{ask} {ts}"));
        if let Some(leg) = self.hedge.take() {
            let leg = b.symbol(leg).expect("the hedge leg is a symbol of the run");
            b.place(leg, "", 1, 1.0, OrderPlacement::Market, false);
        }
    }
    fn on_tick_mark(&mut self, _b: &mut OrderBrokerSimulator, mark: &TickMark) {
        self.note(format!("mark {} {} {}", mark.symbol, mark.price, mark.timestamp));
    }
    fn on_flow_toxicity(&mut self, _b: &mut OrderBrokerSimulator, flow: FlowToxicity) {
        self.note(format!("flow {}/{} {}", flow.bid, flow.ask, flow.timestamp));
    }
    fn on_feed_status(&mut self, b: &mut OrderBrokerSimulator, status: FeedStatus) {
        self.note(format!("status {status:?} {}", b.now));
    }
    fn on_fill(&mut self, _b: &mut OrderBrokerSimulator, fill: &vike_model::Fill) {
        self.note(format!("fill {} {} @{}", fill.symbol, fill.size, fill.price));
    }
}

fn reference(venue: Venue, symbol: &str, ts: i64, bid: f64, ask: f64) -> TickEvent {
    let TickEvent::Quote(q) = quote(symbol, ts, bid, ask, 1.0, 1.0) else { unreachable!() };
    TickEvent::Reference { venue, quote: Box::new(q), heard_at: ts }
}

fn heard_tape() -> Vec<TickEvent> {
    vec![
        reference(Venue::Binance, "BTC", 1_500, 99.0, 100.0),
        TickEvent::Mark {
            mark: TickMark { symbol: Symbol::new("SPOT"), price: 7.5, timestamp: 2_500 },
            heard_at: 2_500,
        },
        TickEvent::Flow(FlowToxicity { bid: 0.25, ask: 0.75, timestamp: 3_500 }),
        TickEvent::FeedStatus { status: FeedStatus::Disconnected, timestamp: 4_500 },
    ]
}

fn own_tape() -> Vec<TickEvent> {
    (1..=5).map(|k| quote("BTC", k * 1_000, 100.0 + k as f64, 101.0 + k as f64, 1.0, 1.0)).collect()
}

fn tick_params() -> StrategyEngineConfig {
    StrategyEngineConfig { fill_model: FillModelKind::Tick, ..Default::default() }
}

#[test]
fn each_heard_event_reaches_its_hook_unwarmed_and_fills_nothing() {
    // A warm-up longer than the tape: no market hook may fire, and every heard one must.
    let ear = Ear { warmup: 100, ..Ear::default() };
    let heard = Rc::clone(&ear.heard);
    let mut engine = StrategyEngine::new(vec![("BTC".into(), Vec::new())], ear, tick_params());
    let result = engine.run_ticks(&[("BTC".into(), own_tape()), ("heard".into(), heard_tape())]);
    assert_eq!(
        *heard.borrow(),
        vec![
            "reference binance BTC 99/100 1500",
            "mark SPOT 7.5 2500",
            "flow 0.25/0.75 3500",
            "status Disconnected 4500",
        ],
        "each heard event, on its own hook, in time order, through a warm-up no market hook passes"
    );
    assert_eq!(
        result.equity_curve.len(),
        5,
        "one equity sample per own quote, none per heard event"
    );
    assert_eq!(result.equity_timestamp, vec![1_000, 2_000, 3_000, 4_000, 5_000]);
    assert_eq!(result.final_equity, 10_000.0, "a heard event fills nothing");
}

/// Buys on the first own quote, sells on the third: a strategy deaf to every heard hook.
#[derive(Default)]
struct RoundTrip {
    quotes: usize,
}

impl Strategy<OrderBrokerSimulator> for RoundTrip {
    fn on_tick_quote(&mut self, b: &mut OrderBrokerSimulator, q: &TickQuote) {
        self.quotes += 1;
        match self.quotes {
            1 => {
                let own = b.symbol_id(q.symbol).expect("an own quote");
                b.place(own, "", 1, 2.0, OrderPlacement::Market, false);
            }
            3 => {
                let own = b.symbol_id(q.symbol).expect("an own quote");
                b.place(own, "", -1, 2.0, OrderPlacement::Market, false);
            }
            _ => {}
        }
    }
}

#[test]
fn a_tape_with_heard_events_runs_the_market_byte_identically() {
    let run = |streams: &[(String, Vec<TickEvent>)]| {
        let params = tick_params();
        StrategyEngine::new(vec![("BTC".into(), Vec::new())], RoundTrip::default(), params)
            .run_ticks(streams)
    };
    let plain = run(&[("BTC".into(), own_tape())]);
    let heard = run(&[("BTC".into(), own_tape()), ("heard".into(), heard_tape())]);
    assert_eq!(plain.n_trades, 1, "the fixture must trade, or the comparison proves nothing");
    assert_eq!(heard.trades, plain.trades);
    let bits = |curve: &[f64]| curve.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
    assert_eq!(bits(&heard.equity_curve), bits(&plain.equity_curve));
    assert_eq!(heard.equity_timestamp, plain.equity_timestamp);
    assert_eq!(heard.final_equity.to_bits(), plain.final_equity.to_bits());
}

fn leg_book(ts: i64, seq: u64) -> TickEvent {
    TickEvent::Book(Box::new(L2BookUpdate {
        timestamp: ts,
        local_timestamp: 0,
        sequence: seq,
        kind: L2BookUpdateKind::Snapshot,
        tick_size: 0.5,
        bids: vec![L2BookLevel::new(98.0, 3.0), L2BookLevel::new(97.5, 9.0)],
        asks: vec![L2BookLevel::new(99.5, 4.0)],
        symbol: "BTCX".into(),
    }))
}

#[test]
fn a_traded_leg_is_heard_on_its_reference_events_and_fills_on_its_own_tape() {
    let ear = Ear { hedge: Some("BTCX"), ..Ear::default() };
    let heard = Rc::clone(&ear.heard);
    let params = StrategyEngineConfig {
        reference_legs: vec![("BTCX".into(), "binance".into())],
        ..tick_params()
    };
    let slots = vec![("BTC".into(), Vec::new()), ("BTCX".into(), Vec::new())];
    let mut engine = StrategyEngine::new(slots, ear, params);
    let leg = vec![
        quote("BTCX", 1_500, 97.0, 98.0, 1.0, 1.0),
        trade("BTCX", 1_600, 98.0, 1.0),
        leg_book(1_700, 1),
        quote("BTCX", 2_500, 99.0, 100.0, 1.0, 1.0),
    ];
    // Its touch as the caller hears it: each quote, and the book's top.
    let touch = vec![
        reference(Venue::Binance, "BTCX", 1_500, 97.0, 98.0),
        reference(Venue::Binance, "BTCX", 1_700, 98.0, 99.5),
        reference(Venue::Binance, "BTCX", 2_500, 99.0, 100.0),
    ];
    engine.run_ticks(&[
        ("BTC".into(), vec![quote("BTC", 1_000, 100.0, 101.0, 1.0, 1.0)]),
        ("BTCX".into(), leg),
        ("heard".into(), touch),
    ]);
    assert_eq!(
        *heard.borrow(),
        vec![
            "quote BTC 1000",
            "reference binance BTCX 97/98 1500",
            // the leg's print fills the hedge sent on its quote, and reaches no hook
            "fill BTCX 1 @98",
            "reference binance BTCX 98/99.5 1700",
            "reference binance BTCX 99/100 2500",
        ],
        "the leg is heard on the reference hook only, its book as its top, and its hedge fills there"
    );
    assert_eq!(engine.core.position_of("BTCX").size, 1.0);
    assert_eq!(engine.core.position_of("BTC").size, 0.0);
}

// ---- 4 and 5: one delivery order, and order events by declaration ----

/// The words a log line names an order by: its id, or `-` for none.
fn named(id: Option<OrderStrategyId>) -> String {
    id.map_or_else(|| "-".to_string(), |id| id.to_string())
}

/// A log line of one order event: the order's id and the event's kind.
fn heard(event: &OrderEvent) -> String {
    let kind = match &event.kind {
        OrderEventKind::Filled => "filled".to_string(),
        OrderEventKind::Canceled { cause, .. } => format!("canceled ({})", cause.word()),
        other => format!("{other:?}"),
    };
    format!("end {} {kind}", named(event.order_strategy_id))
}

/// Places ONE order (a buy of `size`: at market on its first bar, a limit at 99 on its first book event), cancels it
/// on its first fill when `cancel`, and logs every fill and every order event it hears, in the order it hears them.
/// `deaf` answers `Strategy::hears_order_events` with `false`.
#[derive(Clone, Default)]
struct Ends {
    size: f64,
    cancel: bool,
    deaf: bool,
    placed: Option<OrderStrategyId>,
    log: Rc<RefCell<Vec<String>>>,
}

impl Ends {
    fn new(size: f64, cancel: bool, deaf: bool) -> Self {
        Ends { size, cancel, deaf, ..Ends::default() }
    }
}

impl Strategy<OrderBrokerSimulator> for Ends {
    fn hears_order_events(&self) -> bool {
        !self.deaf
    }
    fn on_bar(&mut self, b: &mut OrderBrokerSimulator, _bar: &Bar) {
        if self.placed.is_none() {
            let market = OrderPlacement::Market;
            self.placed = Some(b.place(SymbolId::OWN, "buy", 1, self.size, market, false));
        }
    }
    fn on_l2_book(&mut self, b: &mut OrderBrokerSimulator, _book: &L2Book) {
        if self.placed.is_none() {
            let limit = OrderPlacement::Limit { price: 99.0 };
            self.placed = Some(b.place(SymbolId::OWN, "bid", 1, self.size, limit, false));
        }
    }
    fn on_fill(&mut self, b: &mut OrderBrokerSimulator, fill: &Fill) {
        self.log.borrow_mut().push(format!("fill {} {}", named(fill.order_strategy_id), fill.size));
        if self.cancel
            && let Some(id) = fill.order_strategy_id
        {
            b.cancel(id);
        }
    }
    fn on_order_event(&mut self, _b: &mut OrderBrokerSimulator, event: &OrderEvent) {
        self.log.borrow_mut().push(heard(event));
    }
}

fn bars() -> Vec<Bar> {
    (0..4)
        .map(|k| vike_simulator::test_support::bar(k * 1_000, 100.0, 101.0, 99.0, 100.0, 100.0))
        .collect()
}

/// A bid level 10 deep at 99 ahead of the order, then trades of 4 and 5 at 99 that grind that front to 1, so the
/// trade of 3 at ts 4 has an excess of 2 (`order_broker_law`'s tape): an order of 2 fills whole there, one of 5 fills
/// 2 and rests 3. A quote at ts 5 is the market hook the ends are delivered before.
fn queued_tape() -> Vec<TickEvent> {
    let snap = TickEvent::Book(Box::new(L2BookUpdate {
        timestamp: 1,
        local_timestamp: 0,
        sequence: 1,
        kind: L2BookUpdateKind::Snapshot,
        tick_size: 0.01,
        bids: vec![L2BookLevel::new(99.0, 10.0)],
        asks: vec![L2BookLevel::new(101.0, 5.0)],
        symbol: "BTC".into(),
    }));
    let tr = |ts, size| trade("BTC", ts, 99.0, size);
    vec![snap, tr(2, 4.0), tr(3, 5.0), tr(4, 3.0), quote("BTC", 5, 99.5, 100.5, 1.0, 1.0)]
}

/// The tick lane under the queue model, which fills a resting limit in parts.
fn queued_run(ends: Ends) -> Vec<String> {
    let log = Rc::clone(&ends.log);
    let params = StrategyEngineConfig {
        queue_model: Some(QueueModelKind::RiskAverse),
        ..StrategyEngineConfig::default()
    };
    let mut engine = StrategyEngine::new(vec![("BTC".into(), Vec::new())], ends, params);
    engine.run_ticks(&[("BTC".into(), queued_tape())]);
    log.take()
}

#[test]
fn a_fill_is_heard_before_its_orders_end_on_the_tick_lane() {
    // filled whole: the fill, then `Filled`
    assert_eq!(queued_run(Ends::new(2.0, false, false)), vec!["fill 1 2", "end 1 filled"]);
    // filled in part and cancelled in the same step, inside its own fill's delivery: the fill, then `Canceled`
    assert_eq!(queued_run(Ends::new(5.0, true, false)), vec!["fill 1 2", "end 1 canceled (user)"]);
}

#[test]
fn a_fill_is_heard_before_its_orders_end_on_the_bar_lane() {
    let ends = Ends::new(1.0, false, false);
    let log = Rc::clone(&ends.log);
    let mut engine = StrategyEngine::new(vec![("BTC".into(), bars())], ends, Default::default());
    engine.run();
    assert_eq!(log.take(), vec!["fill 1 1", "end 1 filled"]);
}

#[test]
fn a_strategy_that_hears_no_order_events_hears_none_and_its_fills_still_come() {
    assert_eq!(queued_run(Ends::new(2.0, false, true)), vec!["fill 1 2"]);
    assert_eq!(queued_run(Ends::new(5.0, true, true)), vec!["fill 1 2"]);
    let ends = Ends::new(1.0, false, true);
    let log = Rc::clone(&ends.log);
    let mut engine = StrategyEngine::new(vec![("BTC".into(), bars())], ends, Default::default());
    engine.run();
    assert_eq!(log.take(), vec!["fill 1 1"], "the bar lane too");
}

#[test]
fn a_mount_that_hears_no_order_events_hears_none_beside_one_that_does() {
    let (hears, deaf) = (Ends::new(1.0, false, false), Ends::new(1.0, false, true));
    let (heard, unheard) = (Rc::clone(&hears.log), Rc::clone(&deaf.log));
    let mount = |ends: Ends| StrategyEngineMount {
        strategy: Box::new(ends),
        symbols: vec!["BTC".to_string()],
        budget: None,
    };
    let mut engine = StrategyEngine::new_mounted(
        vec![("BTC".into(), bars())],
        vec![mount(hears), mount(deaf)],
        StrategyEngineConfig { cash: 100_000.0, ..StrategyEngineConfig::default() },
    );
    engine.run();
    // each mount's id 1 is its own order
    assert_eq!(heard.take(), vec!["fill 1 1", "end 1 filled"]);
    assert_eq!(unheard.take(), vec!["fill 1 1"], "its fills still come, no event");
}
