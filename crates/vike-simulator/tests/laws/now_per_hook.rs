//! **What `OrderBroker::now` answers in EVERY hook, on every lane of the simulator** (the owner, 2026-11-30): the
//! bar's CLOSE in `on_bar` and `on_bar_step`, where a bar step decides; the event's own time (the engine's `now`
//! field, by which the hook's orders are judged) in every other hook. A bar run sets `OrderBrokerSimulator::deciding`
//! ONCE and clears it around every hook that is no decision, so a hook call that forgets to clear it reads the close
//! here. [`Hook`] names every hook of `vike_model::Strategy` in exhaustive matches, the lanes each one is heard on
//! among them, and [`the_hook_list_is_the_strategy_traits`] reads the trait, so a new hook fails here until it is
//! named; the live core's twin is `crates/vike-core/src/runtime/tests/now_per_hook.rs`.

use std::cell::RefCell;
use std::rc::Rc;

use vike_marketdata::{
    Bar, L2Book, L2BookLevel, L2BookUpdate, L2BookUpdateKind, Symbol, TickQuote, TickTrade,
};
use vike_model::SymbolId;
use vike_model::{
    BarStep, FeedStatus, Fill, FlowToxicity, NotActivePolicy, OrderBroker, OrderEvent,
    OrderPlacement, Strategy, StrategyParams, TickMark, TradingState, TradingStatus,
    TradingStatusCause, Venue,
};
use vike_simulator::test_support::{gen_bars, quote, trade};
use vike_simulator::{
    FillModelKind, Inputs, OrderBrokerSimulator, StrategyEngine, StrategyEngineConfig,
    StrategyEngineMount, TickEvent,
};

/// Every hook of `vike_model::Strategy`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hook {
    Start,
    Bar,
    BarStep,
    QuoteTick,
    TradeTick,
    OrderBook,
    Fill,
    FeedStatus,
    TradingStatus,
    Mark,
    ReferenceQuote,
    Flow,
    OrderEvent,
    OrderResized,
    ParamsUpdated,
    Stop,
}

/// A lane of the simulator: a plain bar run, a portfolio bar run (`StrategyEngine::new_mounted`), the tick lane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lane {
    Bars,
    Portfolio,
    Ticks,
}

impl Hook {
    const ALL: [Hook; 16] = [
        Hook::Start,
        Hook::Bar,
        Hook::BarStep,
        Hook::QuoteTick,
        Hook::TradeTick,
        Hook::OrderBook,
        Hook::Fill,
        Hook::FeedStatus,
        Hook::TradingStatus,
        Hook::Mark,
        Hook::ReferenceQuote,
        Hook::Flow,
        Hook::OrderEvent,
        Hook::OrderResized,
        Hook::ParamsUpdated,
        Hook::Stop,
    ];

    /// The trait method's name.
    fn name(self) -> &'static str {
        match self {
            Hook::Start => "on_start",
            Hook::Bar => "on_bar",
            Hook::BarStep => "on_bar_step",
            Hook::QuoteTick => "on_tick_quote",
            Hook::TradeTick => "on_tick_trade",
            Hook::OrderBook => "on_l2_book",
            Hook::Fill => "on_fill",
            Hook::FeedStatus => "on_feed_status",
            Hook::TradingStatus => "on_trading_status",
            Hook::Mark => "on_tick_mark",
            Hook::ReferenceQuote => "on_tick_quote_reference",
            Hook::Flow => "on_flow_toxicity",
            Hook::OrderEvent => "on_order_event",
            Hook::OrderResized => "on_order_resized",
            Hook::ParamsUpdated => "on_strategy_params",
            Hook::Stop => "on_stop",
        }
    }

    /// Whether the hook is a bar step's DECISION, where `now()` answers the bar's close; every other hook reads its
    /// own time. No `_` arm: a new hook is decided here.
    fn decides(self) -> bool {
        match self {
            Hook::Bar | Hook::BarStep => true,
            Hook::Start
            | Hook::QuoteTick
            | Hook::TradeTick
            | Hook::OrderBook
            | Hook::Fill
            | Hook::FeedStatus
            | Hook::TradingStatus
            | Hook::Mark
            | Hook::ReferenceQuote
            | Hook::Flow
            | Hook::OrderEvent
            | Hook::OrderResized
            | Hook::ParamsUpdated
            | Hook::Stop => false,
        }
    }

    /// Whether `lane` delivers the hook: the runs below hear exactly these. No `_` arm.
    fn heard_on(self, lane: Lane) -> bool {
        match self {
            Hook::Start | Hook::Fill | Hook::OrderEvent | Hook::TradingStatus | Hook::Stop => true,
            Hook::Bar | Hook::BarStep => lane != Lane::Ticks,
            Hook::QuoteTick
            | Hook::TradeTick
            | Hook::OrderBook
            | Hook::FeedStatus
            | Hook::Mark
            | Hook::ReferenceQuote
            | Hook::Flow => lane == Lane::Ticks,
            // a parameter update is live's alone (`vike-core`'s `now_per_hook`): the simulator has no such event
            Hook::ParamsUpdated => false,
            // an account rule's cut is the core's alone (`vike-core`'s `now_per_hook`): the simulator states no rule
            Hook::OrderResized => false,
        }
    }
}

/// The bar runs' bar length (`gen_bars` steps a minute), stated as the harness states it.
const BAR_MS: i64 = 60_000;

/// One hook call: the hook, what `now()` answered, what the rule says it answers.
type Heard = Rc<RefCell<Vec<(Hook, i64, i64)>>>;

/// Notes every hook against the rule, and sends one tagged market order at its third bar or second quote.
struct Probe {
    heard: Heard,
    bars: usize,
    quotes: usize,
}

impl Probe {
    fn new(heard: &Heard) -> Self {
        Probe { heard: Rc::clone(heard), bars: 0, quotes: 0 }
    }

    /// `hook` heard over `b`: a decision on the bar opened at `open` closes [`BAR_MS`] later; any other hook reads
    /// the engine's own clock.
    fn note(&self, hook: Hook, b: &OrderBrokerSimulator, open: i64) {
        let rule =
            if hook.decides() { vike_marketdata::interval::bar_close(open, BAR_MS) } else { b.now };
        self.heard.borrow_mut().push((hook, OrderBroker::now(b), rule));
    }
}

impl Strategy<OrderBrokerSimulator> for Probe {
    fn hears_bar_steps(&self) -> bool {
        true
    }
    fn on_start(&mut self, b: &mut OrderBrokerSimulator) {
        self.note(Hook::Start, b, b.now);
    }
    fn on_bar(&mut self, b: &mut OrderBrokerSimulator, bar: &Bar) {
        self.note(Hook::Bar, b, bar.timestamp);
        self.bars += 1;
        if self.bars == 3 {
            b.place(SymbolId::OWN, "t", 1, 1.0, OrderPlacement::Market, false);
        }
    }
    fn on_bar_step(&mut self, b: &mut OrderBrokerSimulator, step: &BarStep<'_>) {
        self.note(Hook::BarStep, b, step.timestamp);
    }
    fn on_tick_quote(&mut self, b: &mut OrderBrokerSimulator, q: &TickQuote) {
        self.note(Hook::QuoteTick, b, b.now);
        self.quotes += 1;
        if self.quotes == 2 {
            let own = b.symbol_id(q.symbol).expect("an own quote");
            b.place(own, "t", 1, 1.0, OrderPlacement::Market, false);
        }
    }
    fn on_tick_trade(&mut self, b: &mut OrderBrokerSimulator, _t: &TickTrade) {
        self.note(Hook::TradeTick, b, b.now);
    }
    fn on_l2_book(&mut self, b: &mut OrderBrokerSimulator, _book: &L2Book) {
        self.note(Hook::OrderBook, b, b.now);
    }
    fn on_fill(&mut self, b: &mut OrderBrokerSimulator, _fill: &Fill) {
        self.note(Hook::Fill, b, b.now);
    }
    fn on_feed_status(&mut self, b: &mut OrderBrokerSimulator, _status: FeedStatus) {
        self.note(Hook::FeedStatus, b, b.now);
    }
    fn on_trading_status(&mut self, b: &mut OrderBrokerSimulator, _status: &TradingStatus) {
        self.note(Hook::TradingStatus, b, b.now);
    }
    fn on_tick_mark(&mut self, b: &mut OrderBrokerSimulator, _mark: &TickMark) {
        self.note(Hook::Mark, b, b.now);
    }
    fn on_tick_quote_reference(
        &mut self,
        b: &mut OrderBrokerSimulator,
        _venue: Venue,
        _q: &TickQuote,
    ) {
        self.note(Hook::ReferenceQuote, b, b.now);
    }
    fn on_flow_toxicity(&mut self, b: &mut OrderBrokerSimulator, _flow: FlowToxicity) {
        self.note(Hook::Flow, b, b.now);
    }
    fn on_order_event(&mut self, b: &mut OrderBrokerSimulator, _event: &OrderEvent) {
        self.note(Hook::OrderEvent, b, b.now);
    }
    fn on_strategy_params(&mut self, b: &mut OrderBrokerSimulator, _params: &StrategyParams) {
        self.note(Hook::ParamsUpdated, b, b.now);
    }
    fn on_stop(&mut self, b: &mut OrderBrokerSimulator) {
        self.note(Hook::Stop, b, b.now);
    }
}

/// A status point of the run's one account (no route: the run is one account).
fn status(at: i64, state: TradingState) -> TradingStatus {
    match state {
        TradingState::Active => TradingStatus::active(None, at),
        _ => TradingStatus::new(None, state, TradingStatusCause::Operator, at)
            .expect("a cause at its point"),
    }
}

/// Every hook heard on `lane` answers `now()` by the rule, and the lane hears exactly the hooks it delivers.
fn check(lane: Lane, heard: &Heard) {
    let heard = heard.borrow().clone();
    for &(hook, now, rule) in &heard {
        assert_eq!(
            now,
            rule,
            "{lane:?} {}: now() = {now}, the rule says {rule}: {heard:?}",
            hook.name()
        );
    }
    for hook in Hook::ALL {
        let got = heard.iter().any(|(h, _, _)| *h == hook);
        assert_eq!(got, hook.heard_on(lane), "{lane:?} {}: heard {got}: {heard:?}", hook.name());
    }
}

/// A bar run's config: its bar length stated, a halt and a resume mid-run (status changes the strategy hears).
fn bar_params(bars: &[Bar]) -> StrategyEngineConfig {
    StrategyEngineConfig {
        cash: 10_000.0,
        inputs: Inputs { bar_ms: BAR_MS, series: Vec::new() },
        trading_status: vec![
            status(bars[8].timestamp, TradingState::Halted),
            status(bars[9].timestamp, TradingState::Active),
        ],
        not_active_policy: NotActivePolicy::KeepRunning,
        ..StrategyEngineConfig::default()
    }
}

/// **A plain bar run**: `on_bar` and `on_bar_step` at the bar's close, every other hook at its own time.
#[test]
fn a_bar_runs_hooks_answer_now_by_the_rule() {
    let bars = gen_bars(12, None);
    let heard = Heard::default();
    StrategyEngine::new(
        vec![("A".to_string(), bars.clone())],
        Probe::new(&heard),
        bar_params(&bars),
    )
    .run();
    check(Lane::Bars, &heard);
}

/// **A portfolio bar run**: the same rule through the composite's routing.
#[test]
fn a_portfolio_runs_hooks_answer_now_by_the_rule() {
    let bars = gen_bars(12, None);
    let heard = Heard::default();
    let mounts = vec![StrategyEngineMount {
        strategy: Box::new(Probe::new(&heard)),
        symbols: vec!["A".into()],
        budget: None,
    }];
    StrategyEngine::new_mounted(vec![("A".to_string(), bars.clone())], mounts, bar_params(&bars))
        .run();
    check(Lane::Portfolio, &heard);
}

/// **The tick lane**: no hook decides at a bar's close, every one answers its own time.
#[test]
fn the_tick_lanes_hooks_answer_now_by_the_rule() {
    let mut own: Vec<TickEvent> =
        (1..=5).map(|k| quote("BTC", k * 1_000, 100.0, 101.0, 5.0, 5.0)).collect();
    own.push(trade("BTC", 5_500, 100.5, 1.0));
    own.push(TickEvent::Book(Box::new(L2BookUpdate {
        timestamp: 6_000,
        local_timestamp: 0,
        sequence: 1,
        kind: L2BookUpdateKind::Snapshot,
        tick_size: 0.5,
        bids: vec![L2BookLevel::new(100.0, 3.0)],
        asks: vec![L2BookLevel::new(101.0, 4.0)],
        symbol: "BTC".into(),
    })));
    let TickEvent::Quote(touch) = quote("BTC", 1_500, 99.0, 100.0, 1.0, 1.0) else {
        unreachable!()
    };
    let heard_tape = vec![
        TickEvent::Reference { venue: Venue::Binance, quote: Box::new(touch), heard_at: 1_500 },
        TickEvent::Mark {
            mark: TickMark { symbol: Symbol::new("SPOT"), price: 7.5, timestamp: 2_500 },
            heard_at: 2_500,
        },
        TickEvent::Flow(FlowToxicity { bid: 0.25, ask: 0.75, timestamp: 3_500 }),
        TickEvent::FeedStatus { status: FeedStatus::Disconnected, timestamp: 4_500 },
    ];
    let params = StrategyEngineConfig {
        fill_model: FillModelKind::Tick,
        trading_status: vec![
            status(3_200, TradingState::Halted),
            status(3_300, TradingState::Active),
        ],
        not_active_policy: NotActivePolicy::KeepRunning,
        ..StrategyEngineConfig::default()
    };
    let heard = Heard::default();
    StrategyEngine::new(vec![("BTC".to_string(), Vec::new())], Probe::new(&heard), params)
        .run_ticks(&[("BTC".to_string(), own), ("heard".to_string(), heard_tape)]);
    check(Lane::Ticks, &heard);
}

/// **[`Hook`] is the trait's hook list**: every `fn on_*` of `vike_model::Strategy`, read from its source, and no
/// other, so a hook added to the trait fails here until the rule and the lanes above name it.
#[test]
fn the_hook_list_is_the_strategy_traits() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../vike-model/src/strategy/mod.rs");
    let text = std::fs::read_to_string(path).expect("vike-model's strategy module");
    let start = text.find("pub trait Strategy<B: OrderBroker> {").expect("the Strategy trait");
    let body = &text[start..];
    let body = &body[..body.find("\n}\n").expect("the trait's end")];
    let mut in_trait: Vec<&str> = body
        .lines()
        .filter_map(|l| l.trim_start().strip_prefix("fn "))
        .filter_map(|l| l.split('(').next())
        .filter(|name| name.starts_with("on_"))
        .collect();
    in_trait.sort_unstable();
    let mut named: Vec<&str> = Hook::ALL.iter().map(|h| h.name()).collect();
    named.sort_unstable();
    assert_eq!(in_trait, named, "the hooks of `vike_model::Strategy` and `Hook`");
}
