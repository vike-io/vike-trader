//! **Order events are heard by DECLARATION, alike in the backtest and in the live core** (decision 0313;
//! `Strategy::hears_order_events`, read once when a run or a mount starts). A strategy that hears order events
//! hears EVERY order's end, an order placed with the empty label `""` as any other, under the id its placing verb
//! returned; one that answers `false` hears NO order event at all; and its fills, each naming its order's id, are
//! the same whichever it declares. Nothing is decided per order: a label is words, compared nowhere.
//!
//! One portable strategy places market orders and records what it hears; the simulator and the core must hear the
//! SAME ends (`OrderEventKind::is_terminal`) in the same order under the same ids, and the same fills under the same
//! ids, on the bar lane (the live core, `spawn_core`, over a paper book fed by the bar lane) and on the tick lane
//! (the history stepper's live door, `CoreStepper::send` of each quote as an `Ingest::Quote`, the fold the live core
//! runs). The ENDS are compared, not every event: the core also hears a plain order's `Accepted`, which the
//! simulator does not produce.
//!
//! Two paths that end an order away from its own fill are held to the same law, each against its simulator twin:
//! - **the close a held stop fires**: a reduce-only stop the core HOLDS (its venue's row has no trigger kind; a
//!   demo or live book) fires a close minted later, heard under the STOP's id, as the simulator fills the stop
//!   itself;
//! - **a held order refused at its release**: the mount leverage cap refuses an inherent verb's held order, which
//!   names no id and so no event on either engine, beside a seam entry heard under its id.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use vike_order_sessions::OrderSessions;

use vike_core::history::CoreStepper;
use vike_core::{CoreConfig, LiveBroker, Mount, spawn_core};
use vike_execution::testing::TestExecutionClient;
use vike_execution::{Account, BalanceMode, Engine, Ingest, QuoteUpdate};
use vike_marketdata::{Bar, Symbol, TickQuote};
use vike_model::MountBudget;
use vike_model::SymbolId;
use vike_model::{
    Fill, OrderBroker, OrderEvent, OrderEventKind, OrderPlacement, OrderRelease, OrderStrategyId,
    RiskLimits, Strategy, Venue,
};
use vike_paper::{ExecutionClientPaper, replay_bars};
use vike_risk::RiskGate;
use vike_simulator::test_support::{bar, flat_minute_bars};
use vike_simulator::{
    EquitySampling, FillModelKind, OrderBrokerSimulator, StrategyEngine, StrategyEngineConfig,
    TickEvent,
};

const VENUE: Venue = Venue::Sim;
const SYMBOL: &str = "BTCUSDT";
/// `vike_simulator::test_support::gen_bars` steps a minute.
const INTERVAL: &str = "1m";
const BARS: usize = 40;
/// Quotes on the tick lane, one every [`TICK_MS`], an order every [`TICK_EVERY`]-th (none on the last, so every
/// order of either engine fills).
const TICKS: usize = 1_001;
const TICK_MS: i64 = 100;
const TICK_EVERY: u64 = 10;

/// What a strategy heard, in arrival order: the ids its places returned, each fill's order id and side, and each
/// order event's id and kind.
#[derive(Debug, Default, Clone, PartialEq)]
struct Heard {
    placed: Vec<OrderStrategyId>,
    fills: Vec<(Option<OrderStrategyId>, i32)>,
    events: Vec<(Option<OrderStrategyId>, OrderEventKind)>,
}

impl Heard {
    /// The order ends heard, in order.
    fn ends(&self) -> Vec<(Option<OrderStrategyId>, OrderEventKind)> {
        self.events.iter().filter(|(_, kind)| kind.is_terminal()).cloned().collect()
    }
}

/// The fill hook every probe here shares.
fn hear_fill(heard: &Mutex<Heard>, fill: &Fill) {
    heard.lock().unwrap().fills.push((fill.order_strategy_id, fill.side));
}

/// The order-event hook every probe here shares.
fn hear_event(heard: &Mutex<Heard>, event: &OrderEvent) {
    heard.lock().unwrap().events.push((event.order_strategy_id, event.kind));
}

/// The first `n` ids a run hands out: 1, 2, 3, ... in place order, on every engine.
fn ids(n: usize) -> Vec<OrderStrategyId> {
    (1..=n as u64).map(|k| OrderStrategyId::new(k).unwrap()).collect()
}

/// What a strategy that declared `hears` must have heard on `engine`: its ids in a row from 1, every fill naming one
/// of them, and, hearing, every placed order's end (`Filled`) under its id in place order with every event naming a
/// placed order; not hearing, no order event at all.
fn assert_declared(heard: &Heard, hears: bool, engine: &str) {
    let placed = |id: &Option<OrderStrategyId>| id.is_some_and(|id| heard.placed.contains(&id));
    assert_eq!(heard.placed, ids(heard.placed.len()), "{engine}: the n-th order is id n");
    assert!(heard.fills.iter().all(|(id, _)| placed(id)), "{engine}: each fill's order: {heard:?}");
    if hears {
        let filled: Vec<_> =
            heard.placed.iter().map(|&id| (Some(id), OrderEventKind::Filled)).collect();
        assert_eq!(heard.ends(), filled, "{engine}: every order's end, under its id");
        assert!(heard.events.iter().all(|(id, _)| placed(id)), "{engine}: {heard:?}");
    } else {
        assert!(heard.events.is_empty(), "{engine}: declared deaf, it hears none: {heard:?}");
    }
}

/// The core and the simulator heard alike: the same ids, the same fills under them, the same ends in the same order.
fn assert_alike(core: &Heard, sim: &Heard) {
    assert_eq!(core.placed, sim.placed, "the same ids");
    assert_eq!(core.fills, sim.fills, "the same fills under the same ids");
    assert_eq!(core.ends(), sim.ends(), "the same ends in the same order under the same ids");
}

/// Waits until `heard` holds `like`'s fills and ends (or 30 s passed), then a moment longer, so an event the core
/// hears past them lands too (and fails the comparison).
fn wait_for(heard: &Mutex<Heard>, like: &Heard) {
    let short = || {
        let h = heard.lock().unwrap();
        h.fills.len() < like.fills.len() || h.ends().len() < like.ends().len()
    };
    let deadline = Instant::now() + Duration::from_secs(30);
    while short() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_millis(200));
}

/// PORTABLE: both engines mount this very code. On every `every`-th bar or quote one market order of 1 labelled
/// `label` (`""`: none), buy and sell in turn; it hears order events as `hears` declares.
struct Probe {
    label: &'static str,
    hears: bool,
    every: u64,
    seen: u64,
    side: i32,
    heard: Arc<Mutex<Heard>>,
}

impl Probe {
    fn new(label: &'static str, hears: bool, every: u64, heard: &Arc<Mutex<Heard>>) -> Self {
        Probe { label, hears, every, seen: 0, side: -1, heard: Arc::clone(heard) }
    }

    fn step<B: OrderBroker>(&mut self, b: &mut B) {
        self.seen += 1;
        if !self.seen.is_multiple_of(self.every) {
            return;
        }
        self.side = -self.side;
        let id = b.place(SymbolId::OWN, self.label, self.side, 1.0, OrderPlacement::Market, false);
        self.heard.lock().unwrap().placed.push(id);
    }
}

impl<B: OrderBroker> Strategy<B> for Probe {
    fn hears_order_events(&self) -> bool {
        self.hears
    }
    fn on_bar(&mut self, b: &mut B, _bar: &Bar) {
        self.step(b);
    }
    fn on_tick_quote(&mut self, b: &mut B, _quote: &TickQuote) {
        self.step(b);
    }
    fn on_fill(&mut self, _b: &mut B, fill: &Fill) {
        hear_fill(&self.heard, fill);
    }
    fn on_order_event(&mut self, _b: &mut B, event: &OrderEvent) {
        hear_event(&self.heard, event);
    }
}

fn mount(strategy: Probe) -> Mount {
    mount_on(VENUE, Box::new(strategy))
}

/// One mount on `venue`/[`SYMBOL`]/[`INTERVAL`] running `strategy`.
fn mount_on(venue: Venue, strategy: Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>) -> Mount {
    Mount {
        order_client_id_code: None,
        account: None,
        symbols: Vec::new(),
        controller_id: None,
        underlying_symbol: None,
        venue,
        symbol: SYMBOL.to_string(),
        interval: INTERVAL.to_string(),
        strategy: strategy.into(),
    }
}

fn paper_engine() -> Engine<ExecutionClientPaper> {
    Engine::new(
        Account::new(1.0, VENUE, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        ExecutionClientPaper::new(VENUE, SYMBOL, 0.0, 0.0, 0.0),
        VENUE,
        SYMBOL,
    )
}

/// The simulator's bar run.
fn backtest_bars(bars: &[Bar], label: &'static str, hears: bool) -> Heard {
    let heard = Arc::default();
    let params = StrategyEngineConfig { cash: 100_000.0, ..StrategyEngineConfig::default() };
    let probe = Probe::new(label, hears, 3, &heard);
    StrategyEngine::new(vec![(SYMBOL.to_string(), bars.to_vec())], probe, params).run();
    heard.lock().unwrap().clone()
}

/// The live core over a paper book, fed the same bars on the bar lane, waited on until it has heard what the
/// simulator heard ([`wait_for`]).
fn live_bars(bars: &[Bar], hears: bool, like: &Heard) -> Heard {
    let heard = Arc::new(Mutex::new(Heard::default()));
    let config = CoreConfig {
        seed_cash: 100_000.0,
        strategy: Some(mount(Probe::new("", hears, 3, &heard))),
        ..CoreConfig::default()
    };
    let handle = spawn_core(paper_engine(), config);
    replay_bars(
        &handle.bar_sender(),
        VENUE,
        SYMBOL,
        vike_marketdata::interval::BarInterval::from_word(INTERVAL).expect("a bar interval"),
        bars,
    );
    wait_for(&heard, like);
    handle.shutdown_and_join();
    heard.lock().unwrap().clone()
}

/// **The bar lane: a strategy that hears order events hears every order's end on both engines**, an order with no
/// label as any other: the same ends in the same order under the same ids, and the same fills. A label decides
/// nothing: the run of a labelled twin is the unlabelled one's.
#[test]
fn every_orders_end_is_heard_on_the_bar_lane_in_both_engines() {
    let bars = vike_simulator::test_support::gen_bars(BARS, None);
    let sim = backtest_bars(&bars, "", true);
    assert!(sim.fills.len() > 5, "the run trades: {sim:?}");
    assert_declared(&sim, true, "the simulator");
    assert_eq!(backtest_bars(&bars, "q", true), sim, "a label is words");
    let core = live_bars(&bars, true, &sim);
    assert_declared(&core, true, "the core");
    assert_alike(&core, &sim);
}

/// **The bar lane: a strategy that declares it hears no order event hears none on either engine**, and the same
/// fills under the same ids as one that hears them.
#[test]
fn a_strategy_that_hears_no_order_events_hears_none_on_the_bar_lane_in_both_engines() {
    let bars = vike_simulator::test_support::gen_bars(BARS, None);
    let sim = backtest_bars(&bars, "", false);
    assert!(sim.fills.len() > 5, "the run trades: {sim:?}");
    assert_declared(&sim, false, "the simulator");
    assert_eq!(sim.fills, backtest_bars(&bars, "", true).fills, "the declaration moves no fill");
    let core = live_bars(&bars, false, &sim);
    assert_declared(&core, false, "the core");
    assert_alike(&core, &sim);
}

/// One symbol's quotes, a price walking around 30 000 (deterministic: an LCG), a spread of 1.0.
fn quotes() -> Vec<TickQuote> {
    let mut state: u64 = 0x2545_f491_4f6c_dd1d;
    let mut price = 30_000.0;
    (0..TICKS as i64)
        .map(|i| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            price += 0.0005 * price * ((state >> 11) as f64 / (1u64 << 53) as f64 - 0.5);
            TickQuote {
                timestamp: 1_577_836_800_000 + i * TICK_MS,
                local_timestamp: 0,
                bid: price - 0.5,
                ask: price + 0.5,
                bid_size: 1.0,
                ask_size: 1.0,
                symbol: Symbol::from(SYMBOL),
            }
        })
        .collect()
}

/// The simulator's tick lane, as the harness's tick replay configures it.
fn backtest_ticks(quotes: &[TickQuote], hears: bool) -> Heard {
    let heard = Arc::default();
    let config = StrategyEngineConfig {
        cash: 100_000.0,
        equity_sampling: EquitySampling::Off,
        fill_model: FillModelKind::Tick,
        default_venue: Some(VENUE.word().to_string()),
        ..StrategyEngineConfig::default()
    };
    let tape: Vec<TickEvent> = quotes.iter().cloned().map(TickEvent::Quote).collect();
    let mut engine = StrategyEngine::new(
        vec![(SYMBOL.to_string(), Vec::new())],
        Probe::new("", hears, TICK_EVERY, &heard),
        config,
    );
    engine.run_ticks(&[(SYMBOL.to_string(), &tape[..])]);
    drop(engine);
    heard.lock().unwrap().clone()
}

/// The core, each quote through the live door.
fn live_ticks(quotes: &[TickQuote], hears: bool) -> Heard {
    let heard = Arc::default();
    let mut engine = paper_engine();
    // a quote is a paper book's clock only on an engine stated paper
    engine.set_tier(vike_model::AccountTier::Paper);
    let config = CoreConfig {
        seed_cash: 100_000.0,
        strategy: Some(mount(Probe::new("", hears, TICK_EVERY, &heard))),
        ..CoreConfig::default()
    };
    let mut core = CoreStepper::new(engine, Vec::new(), config, quotes[0].timestamp);
    for q in quotes {
        core.at(q.timestamp);
        core.send(Ingest::Quote(QuoteUpdate {
            venue: VENUE,
            symbol: SYMBOL.into(),
            quote: q.clone(),
            lane: vike_execution::TickLaneNo::NONE,
        }));
        core.boundary();
    }
    assert_eq!(core.fault(), None);
    drop(core.finish());
    heard.lock().unwrap().clone()
}

/// **The tick lane: order events are heard by declaration on both engines**: hearing, every order's end under its
/// id; deaf, none; the same fills under the same ids either way.
#[test]
fn order_events_are_heard_by_declaration_on_the_tick_lane_in_both_engines() {
    let quotes = quotes();
    let [heard, deaf] = [true, false].map(|hears| {
        let sim = backtest_ticks(&quotes, hears);
        assert_eq!(sim.placed.len(), (TICKS - 1) / TICK_EVERY as usize, "{sim:?}");
        assert_eq!(sim.fills.len(), sim.placed.len(), "every order fills: a quote follows each");
        assert_declared(&sim, hears, "the simulator");
        let core = live_ticks(&quotes, hears);
        assert_declared(&core, hears, "the core");
        assert_alike(&core, &sim);
        sim
    });
    assert_eq!(deaf.fills, heard.fills, "the declaration moves no fill");
}

/// The trigger of [`StopProbe`]'s stop, below the flat 100 and above [`stop_bars`]' dip to 90.
const STOP_AT: f64 = 95.0;

/// PORTABLE: buys 1 at its 2nd bar, then rests a reduce-only SELL stop of 1 at [`STOP_AT`] at its 4th, both with
/// no label; records what it hears, hearing order events as `hears` declares.
struct StopProbe {
    hears: bool,
    seen: u64,
    heard: Arc<Mutex<Heard>>,
}

impl<B: OrderBroker> Strategy<B> for StopProbe {
    fn hears_order_events(&self) -> bool {
        self.hears
    }
    fn on_bar(&mut self, b: &mut B, _bar: &Bar) {
        self.seen += 1;
        let id = match self.seen {
            2 => b.place(SymbolId::OWN, "", 1, 1.0, OrderPlacement::Market, false),
            4 => {
                b.place(SymbolId::OWN, "", -1, 1.0, OrderPlacement::Stop { trigger: STOP_AT }, true)
            }
            _ => return,
        };
        self.heard.lock().unwrap().placed.push(id);
    }
    fn on_fill(&mut self, _b: &mut B, fill: &Fill) {
        hear_fill(&self.heard, fill);
    }
    fn on_order_event(&mut self, _b: &mut B, event: &OrderEvent) {
        hear_event(&self.heard, event);
    }
}

/// Ten minute bars flat at 100 but the 6th, which dips to 90 and closes at 92 (the stop's trigger is crossed there).
fn stop_bars() -> Vec<Bar> {
    let mut bars = flat_minute_bars(10, 100.0, 1.0);
    let ts = bars[5].timestamp;
    bars[5] = bar(ts, 100.0, 100.0, 90.0, 92.0, 1.0);
    bars
}

/// The simulator over [`stop_bars`]: it fills the stop itself.
fn held_stop_in_the_simulator(hears: bool) -> Heard {
    let heard = Arc::default();
    let params = StrategyEngineConfig { cash: 100_000.0, ..StrategyEngineConfig::default() };
    let probe = StopProbe { hears, seen: 0, heard: Arc::clone(&heard) };
    StrategyEngine::new(vec![(SYMBOL.to_string(), stop_bars())], probe, params).run();
    heard.lock().unwrap().clone()
}

/// The live core over a DEMO-style book on polymarket (no trigger kind in its row, no paper tier: the core HOLDS a
/// reduce-only stop, `arm_core_held_stop`), each order filled at once at 100 (`TestExecutionClient`), fed
/// [`stop_bars`]; waited on until it heard what the simulator heard ([`wait_for`]).
fn held_stop_on_the_core(hears: bool, like: &Heard) -> Heard {
    let venue = Venue::Polymarket;
    let heard = Arc::new(Mutex::new(Heard::default()));
    let engine = Engine::new(
        Account::new(1.0, venue, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        TestExecutionClient::<OrderSessions>::new(venue, 100.0),
        venue,
        SYMBOL,
    );
    let probe = StopProbe { hears, seen: 0, heard: Arc::clone(&heard) };
    let config = CoreConfig {
        seed_cash: 100_000.0,
        strategy: Some(mount_on(venue, Box::new(probe))),
        ..CoreConfig::default()
    };
    let handle = spawn_core(engine, config);
    replay_bars(
        &handle.bar_sender(),
        venue,
        SYMBOL,
        vike_marketdata::interval::BarInterval::from_word(INTERVAL).expect("a bar interval"),
        &stop_bars(),
    );
    wait_for(&heard, like);
    handle.shutdown_and_join();
    heard.lock().unwrap().clone()
}

/// **The close a held stop fires is heard by declaration, under the stop's id, in both engines.** The simulator
/// fills the stop itself; the core holds it and fires a close minted later. Both hear two fills (the entry, the
/// exit) under ids 1 and 2 and, hearing, both orders' ends under those ids; deaf, no order event.
#[test]
fn the_close_a_held_stop_fires_is_heard_by_declaration_in_both_engines() {
    for hears in [true, false] {
        let sim = held_stop_in_the_simulator(hears);
        assert_eq!((sim.placed.len(), sim.fills.len()), (2, 2), "the simulator: {sim:?}");
        assert_declared(&sim, hears, "the simulator");
        let core = held_stop_on_the_core(hears, &sim);
        assert_declared(&core, hears, "the core");
        assert_alike(&core, &sim);
    }
}

/// When [`HeldCore`] and [`HeldSim`] release their held buy: past the 4th bar's close, where the run bought 100.
const RELEASE_AT: i64 = 60_000 * 6;

/// The mount leverage cap both engines judge the release under: 25 000 of position on 10 000 is 2.5.
const CAP: f64 = 2.0;

/// The core's twin of [`HeldSim`]: at its first bar it buys 100 through the seam and holds a buy of 150 for
/// [`RELEASE_AT`] (an inherent verb: no id).
struct HeldCore {
    hears: bool,
    done: bool,
    heard: Arc<Mutex<Heard>>,
}

impl Strategy<LiveBroker<'_>> for HeldCore {
    fn hears_order_events(&self) -> bool {
        self.hears
    }
    fn on_bar(&mut self, b: &mut LiveBroker, _bar: &Bar) {
        if std::mem::replace(&mut self.done, true) {
            return;
        }
        let own = b.symbol(SYMBOL).expect("a symbol of the run");
        let id = OrderBroker::place(b, own, "", 1, 100.0, OrderPlacement::Market, false);
        self.heard.lock().unwrap().placed.push(id);
        b.submit_market_at(own, 1, 150.0, OrderRelease { at: RELEASE_AT, price: None });
    }
    fn on_fill(&mut self, _b: &mut LiveBroker, fill: &Fill) {
        hear_fill(&self.heard, fill);
    }
    fn on_order_event(&mut self, _b: &mut LiveBroker, event: &OrderEvent) {
        hear_event(&self.heard, event);
    }
}

/// The simulator's twin of [`HeldCore`] (`portfolio_mounts.rs`'s `an_order_held_for_its_release_is_judged_at_the_release`).
struct HeldSim {
    hears: bool,
    done: bool,
    heard: Arc<Mutex<Heard>>,
}

impl Strategy<OrderBrokerSimulator> for HeldSim {
    fn hears_order_events(&self) -> bool {
        self.hears
    }
    fn on_bar(&mut self, b: &mut OrderBrokerSimulator, _bar: &Bar) {
        if std::mem::replace(&mut self.done, true) {
            return;
        }
        let id = OrderBroker::place(
            b,
            b.symbol(SYMBOL).expect("a symbol of the run"),
            "",
            1,
            100.0,
            OrderPlacement::Market,
            false,
        );
        self.heard.lock().unwrap().placed.push(id);
        b.submit_market_at(SYMBOL, 1, 150.0, OrderRelease { at: RELEASE_AT, price: None });
    }
    fn on_fill(&mut self, _b: &mut OrderBrokerSimulator, fill: &Fill) {
        hear_fill(&self.heard, fill);
    }
    fn on_order_event(&mut self, _b: &mut OrderBrokerSimulator, event: &OrderEvent) {
        hear_event(&self.heard, event);
    }
}

/// The simulator under [`CAP`], ten flat bars at 100: what it heard; it refused the release.
fn held_release_in_the_simulator(hears: bool) -> Heard {
    let heard = Arc::default();
    let params = StrategyEngineConfig {
        cash: 10_000.0,
        max_mount_leverage: Some(CAP),
        ..StrategyEngineConfig::default()
    };
    let probe = HeldSim { hears, done: false, heard: Arc::clone(&heard) };
    let mut engine = StrategyEngine::new(
        vec![(SYMBOL.to_string(), flat_minute_bars(10, 100.0, 1.0))],
        probe,
        params,
    );
    engine.run();
    assert_eq!(engine.core.position_of(SYMBOL).size, 100.0, "the simulator refused the release");
    drop(engine);
    heard.lock().unwrap().clone()
}

/// The history core over a paper book (the bench's), [`HeldCore`] mounted under the leverage `cap` (none: `None`), fed
/// ten flat bars at 100 with every due timer driven: what it heard and the position it ended with.
fn held_release_on_the_core(cap: Option<f64>, hears: bool) -> (Heard, f64) {
    let heard = Arc::new(Mutex::new(Heard::default()));
    let engine = Engine::new(
        Account::new(1.0, VENUE, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        ExecutionClientPaper::new(VENUE, SYMBOL, 0.0, 0.0, 0.0)
            .without_fill_capture()
            .answering_typed(),
        VENUE,
        SYMBOL,
    );
    let budget = cap.map(|cap| MountBudget {
        max_loss: None,
        max_notional: None,
        loss_action: vike_model::MountLossAction::CancelOnly,
        max_leverage: Some(cap),
    });
    let config = CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(mount_on(
            VENUE,
            Box::new(HeldCore { hears, done: false, heard: Arc::clone(&heard) }),
        )),
        mount_budget_default: budget,
        ..CoreConfig::default()
    };
    let bars = flat_minute_bars(10, 100.0, 1.0);
    let closes: Vec<i64> = bars.iter().map(|b| b.timestamp + 60_000).collect();
    let mut core = CoreStepper::new(engine, Vec::new(), config, bars[0].timestamp);
    let key =
        vike_model::SeriesKey::from_words(VENUE.word(), SYMBOL, INTERVAL).expect("roster words");
    let series = core.series(key, Arc::new(bars));
    for (i, &close) in closes.iter().enumerate() {
        core.at(close);
        core.moment(&[series]);
        core.boundary();
        let next = closes.get(i + 1).copied().unwrap_or(i64::MAX);
        while let Some(due) = core.next_deadline().filter(|&due| due < next) {
            core.at(due);
            core.boundary();
        }
    }
    assert_eq!(core.fault(), None);
    let held = core.engine(0).gate_position_size_of_key(SYMBOL.into());
    drop(core.finish());
    (heard.lock().unwrap().clone(), held)
}

/// **A held order refused at its release: both engines hear alike, by declaration.** Bought 100 through the seam
/// (id 1), a buy of 150 held for its release by an inherent verb is refused there by the mount leverage cap
/// (25 000 on 10 000 is past [`CAP`]). Each engine hears the entry's one fill under id 1 and, hearing, its end;
/// the refused held order names no id, so no event reports it on either. The control: without the cap the release
/// fills (250 held), so the cap is what refused it.
#[test]
fn a_held_order_refused_at_its_release_is_heard_alike_in_both_engines() {
    for hears in [true, false] {
        let sim = held_release_in_the_simulator(hears);
        assert_eq!((sim.placed.len(), sim.fills.len()), (1, 1), "the simulator: {sim:?}");
        assert_declared(&sim, hears, "the simulator");
        let (core, held) = held_release_on_the_core(Some(CAP), hears);
        assert_eq!(held, 100.0, "the core refused the release");
        assert_declared(&core, hears, "the core");
        assert_alike(&core, &sim);
    }
    let (_, released) = held_release_on_the_core(None, true);
    assert_eq!(released, 250.0, "uncapped, the release fills");
}
