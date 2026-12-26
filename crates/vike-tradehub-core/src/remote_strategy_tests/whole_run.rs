//! **A sandboxed strategy trades as the same strategy mounted directly, over a whole run**: a moving-average cross
//! run by `vike_tactics::RuleRun` on a stepped history core (`vike_core::history::CoreStepper`), once mounted directly
//! and once through the real proxy, supervisor and pipe (the child is [`serve`] on a thread, its strategy on
//! `ViewBroker`); every fill and every closed trade the core books is compared bit for bit.
//!
//! The stepped core runs every hook on its caller's thread and a sandboxed mount's reply comes later, on the core's
//! lane. Here each hook waits for its reply and applies it to the hook's own broker before it returns
//! ([`Piped::answer`]), so the core drains the child's calls where it drains a direct mount's and both runs meet the
//! same bars at the same moments. A reply of no calls sends nothing unless the core waits at the mount's gate, so the
//! child counts the hooks it ran ([`Counted`]) and the wait asks the gate once that hook ran: still shut, the core is
//! noted waiting and its reply comes (one of no calls too); open, the hook placed nothing.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use vike_core::history::CoreStepper;
use vike_core::testkit::mount_of;
use vike_core::{CoreConfig, LiveBroker, MintGate, MountReplyIntents};
use vike_execution::{Account, BalanceMode, Engine, Ingest};
use vike_marketdata::interval::BarInterval;
use vike_marketdata::{Bar, L2Book, TickQuote, TickTrade};
use vike_model::OrderSide::{Long, Short};
use vike_model::{
    BarStep, FeedStatus, Fill, FlowToxicity, InstrumentKey, OrderBroker, OrderEvent,
    OrderStrategyId, RiskLimits, SeriesKey, Strategy, StrategyFailures, StrategyParams,
    StrategyState, TickMark, TradeClosedRow, Venue,
};
use vike_paper::ExecutionClientPaper;
use vike_risk::RiskGate;
use vike_tactics::{Rule, RuleDefaults, RuleRun, Tactics};

use super::{BUILD, Lane, spec, thread_child};
use crate::remote_strategy::protocol::ViewBroker;
use crate::remote_strategy::{RemoteSpec, RemoteStatus, RemoteStrategy, serve};

const VENUE: Venue = Venue::Sim;
const SYMBOL: &str = "BTCUSDT";
const INTERVAL: &str = "1h";
const HOUR: i64 = 3_600_000;
/// 2020-01-01T00:00Z, the first bar's open.
const START: i64 = 1_577_836_800_000;
const CASH: f64 = 100_000.0;
const BARS: usize = 2000;

/// Long when an exponential average of the close over 10 bars crosses above the one over 20, short when it crosses
/// below, each reversing the other.
struct Cross {
    fast: f64,
    slow: f64,
    above: Option<bool>,
}

impl Rule for Cross {
    fn defaults(&self) -> RuleDefaults {
        RuleDefaults::PLAIN
    }

    fn on_bar(&mut self, strategy: &mut Tactics<'_>, bar: &Bar) {
        if self.above.is_none() {
            (self.fast, self.slow) = (bar.close, bar.close);
        }
        self.fast += (bar.close - self.fast) * 2.0 / 11.0;
        self.slow += (bar.close - self.slow) * 2.0 / 21.0;
        let above = self.fast > self.slow;
        if self.above.is_some_and(|was| was != above) {
            strategy.entry(if above { Long } else { Short });
        }
        self.above = Some(above);
    }
}

/// The strategy both mounts run: [`Cross`], one unit an order, its exits bound.
fn rule_run() -> RuleRun<Box<dyn Rule + Send>> {
    let cross: Box<dyn Rule + Send> = Box::new(Cross { fast: 0.0, slow: 0.0, above: None });
    RuleRun::new(cross, vike_marketdata::Symbol::new(SYMBOL))
        .trade_size(vike_model::order_units(1.0))
        .bound_exits(true)
}

/// `n` 1h bars from [`START`]: a price pulled back to 30 000 with relative LCG noise, a wick each side and a volume
/// (vike-core's `core_stepper` bench's generator, so the cross trades often).
fn bars(n: usize) -> Vec<Bar> {
    let mut state: u64 = 0x2545_f491_4f6c_dd1d;
    let mut noise = move || {
        state =
            state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (state >> 11) as f64 / (1u64 << 53) as f64 - 0.5
    };
    let anchor = 30_000.0;
    let mut price: f64 = anchor;
    (0..n)
        .map(|i| {
            let open = price;
            price += 0.02 * (anchor - price) + 0.02 * price * noise();
            let close = price;
            let wick = 1.0 + 0.004 * (noise() + 0.5);
            Bar {
                timestamp: START + i as i64 * HOUR,
                open,
                high: open.max(close) * wick,
                low: open.min(close) / wick,
                close,
                volume: 10.0 + 10.0 * (noise() + 0.5),
                symbol: None,
            }
        })
        .collect()
}

/// The child's strategy: `inner`, each hook it ran counted once it returned ([`Piped::answer`] reads `ran`).
struct Counted<S> {
    inner: S,
    ran: Arc<AtomicUsize>,
}

impl<S> Counted<S> {
    fn count(&mut self, hook: impl FnOnce(&mut S)) {
        hook(&mut self.inner);
        self.ran.fetch_add(1, Ordering::SeqCst);
    }
}

impl<S: Strategy<ViewBroker>> Strategy<ViewBroker> for Counted<S> {
    fn warmup(&self) -> usize {
        self.inner.warmup()
    }
    fn inputs(&self) -> Vec<String> {
        self.inner.inputs()
    }
    fn symbols(&self) -> Vec<String> {
        self.inner.symbols()
    }
    fn commission_stated(&self) -> Option<vike_model::CommissionSchedule> {
        self.inner.commission_stated()
    }
    fn stated_slippage(&self) -> Option<vike_model::ProfileEngineSlippage> {
        self.inner.stated_slippage()
    }
    fn hears_bar_steps(&self) -> bool {
        self.inner.hears_bar_steps()
    }
    fn hears_order_events(&self) -> bool {
        self.inner.hears_order_events()
    }
    fn hears(&self) -> vike_model::StrategyHears {
        self.inner.hears()
    }
    fn on_start(&mut self, b: &mut ViewBroker) {
        self.count(|s| s.on_start(b));
    }
    fn on_bar(&mut self, b: &mut ViewBroker, bar: &Bar) {
        self.count(|s| s.on_bar(b, bar));
    }
    fn on_bar_step(&mut self, b: &mut ViewBroker, step: &BarStep<'_>) {
        self.count(|s| s.on_bar_step(b, step));
    }
    fn on_tick_quote(&mut self, b: &mut ViewBroker, q: &TickQuote) {
        self.count(|s| s.on_tick_quote(b, q));
    }
    fn on_tick_trade(&mut self, b: &mut ViewBroker, t: &TickTrade) {
        self.count(|s| s.on_tick_trade(b, t));
    }
    fn on_l2_book(&mut self, b: &mut ViewBroker, book: &L2Book) {
        self.count(|s| s.on_l2_book(b, book));
    }
    fn on_fill(&mut self, b: &mut ViewBroker, fill: &Fill) {
        self.count(|s| s.on_fill(b, fill));
    }
    fn on_feed_status(&mut self, b: &mut ViewBroker, status: FeedStatus) {
        self.count(|s| s.on_feed_status(b, status));
    }
    fn on_trading_status(&mut self, b: &mut ViewBroker, status: &vike_model::TradingStatus) {
        self.count(|s| s.on_trading_status(b, status));
    }
    fn on_tick_mark(&mut self, b: &mut ViewBroker, mark: &TickMark) {
        self.count(|s| s.on_tick_mark(b, mark));
    }
    fn on_tick_quote_reference(&mut self, b: &mut ViewBroker, venue: Venue, q: &TickQuote) {
        self.count(|s| s.on_tick_quote_reference(b, venue, q));
    }
    fn on_flow_toxicity(&mut self, b: &mut ViewBroker, flow: FlowToxicity) {
        self.count(|s| s.on_flow_toxicity(b, flow));
    }
    fn on_order_event(&mut self, b: &mut ViewBroker, event: &OrderEvent) {
        self.count(|s| s.on_order_event(b, event));
    }
    fn on_order_resized(
        &mut self,
        b: &mut ViewBroker,
        order: OrderStrategyId,
        asked: f64,
        sent: f64,
    ) {
        self.count(|s| s.on_order_resized(b, order, asked, sent));
    }
    fn on_strategy_params(&mut self, b: &mut ViewBroker, params: &StrategyParams) {
        self.count(|s| s.on_strategy_params(b, params));
    }
    fn on_stop(&mut self, b: &mut ViewBroker) {
        self.count(|s| s.on_stop(b));
    }
    fn params(&self) -> Option<StrategyParams> {
        self.inner.params()
    }
    fn save_state(&self) -> Option<StrategyState> {
        self.inner.save_state()
    }
    fn load_state(
        &mut self,
        state: &StrategyState,
    ) -> Result<(), vike_model::StrategyStateRefusal> {
        self.inner.load_state(state)
    }
    fn failures(&self) -> StrategyFailures {
        self.inner.failures()
    }
}

/// The sandboxed mount's parent side: the core's lane its replies come on, its gate, and the hooks pushed and run.
struct Piped {
    lane: Lane,
    gate: Arc<MintGate>,
    ran: Arc<AtomicUsize>,
    pushed: usize,
}

impl Piped {
    /// The reply to the hook just pushed, applied to `broker` as the core applies one (`vike_core`'s
    /// `CoreThread::apply_mount_reply`: the write, the core's turn a wait at the gate owes, the tell, the ack), or
    /// nothing when the hook placed nothing (the module doc).
    fn answer(&mut self, broker: &mut LiveBroker<'_>) {
        self.pushed += 1;
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut waits = false;
        let intents = loop {
            match self.lane.try_recv() {
                Ok(Ingest::MountReply(reply)) => {
                    break Some(reply.apply.downcast::<MountReplyIntents>().expect("its intents"));
                }
                Ok(other) => panic!("not a reply: {other:?}"),
                Err(_) => {}
            }
            if !waits && self.ran.load(Ordering::SeqCst) == self.pushed {
                match self.gate.turn() {
                    Some(_) => break None,
                    None => waits = true,
                }
            }
            assert!(Instant::now() < deadline, "no answer to hook {}", self.pushed);
            std::thread::yield_now();
        };
        let Some(intents) = intents else { return };
        let MountReplyIntents { write, applied } = *intents;
        let told = write(broker);
        drop(self.gate.turn());
        if let Some(told) = told {
            told();
        }
        applied();
    }
}

/// What the core delivered to a mount: each fill, and its closed-trade ledger as its broker lent it at the last.
#[derive(Default)]
struct Heard {
    fills: Vec<Fill>,
    closed: Vec<TradeClosedRow>,
}

/// A mount's strategy, direct or the proxy (`piped`), every hook and read forwarded and each fill recorded.
struct Mounted {
    strategy: Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>,
    piped: Option<Piped>,
    heard: Arc<Mutex<Heard>>,
}

impl Mounted {
    fn step<'b>(
        &mut self,
        broker: &mut LiveBroker<'b>,
        hook: impl FnOnce(&mut (dyn for<'a> Strategy<LiveBroker<'a>> + Send), &mut LiveBroker<'b>),
    ) {
        hook(&mut *self.strategy, broker);
        if let Some(piped) = &mut self.piped {
            piped.answer(broker);
        }
    }
}

impl<'b> Strategy<LiveBroker<'b>> for Mounted {
    fn warmup(&self) -> usize {
        Strategy::<LiveBroker<'b>>::warmup(&*self.strategy)
    }
    fn inputs(&self) -> Vec<String> {
        Strategy::<LiveBroker<'b>>::inputs(&*self.strategy)
    }
    fn symbols(&self) -> Vec<String> {
        Strategy::<LiveBroker<'b>>::symbols(&*self.strategy)
    }
    fn commission_stated(&self) -> Option<vike_model::CommissionSchedule> {
        Strategy::<LiveBroker<'b>>::commission_stated(&*self.strategy)
    }
    fn stated_slippage(&self) -> Option<vike_model::ProfileEngineSlippage> {
        Strategy::<LiveBroker<'b>>::stated_slippage(&*self.strategy)
    }
    fn hears_bar_steps(&self) -> bool {
        Strategy::<LiveBroker<'b>>::hears_bar_steps(&*self.strategy)
    }
    fn hears_order_events(&self) -> bool {
        Strategy::<LiveBroker<'b>>::hears_order_events(&*self.strategy)
    }
    fn hears(&self) -> vike_model::StrategyHears {
        Strategy::<LiveBroker<'b>>::hears(&*self.strategy)
    }
    fn on_start(&mut self, broker: &mut LiveBroker<'b>) {
        self.step(broker, |s, b| s.on_start(b));
    }
    fn on_bar(&mut self, broker: &mut LiveBroker<'b>, bar: &Bar) {
        self.step(broker, |s, b| s.on_bar(b, bar));
    }
    fn on_bar_step(&mut self, broker: &mut LiveBroker<'b>, step: &BarStep<'_>) {
        self.step(broker, |s, b| s.on_bar_step(b, step));
    }
    fn on_tick_quote(&mut self, broker: &mut LiveBroker<'b>, q: &TickQuote) {
        self.step(broker, |s, b| s.on_tick_quote(b, q));
    }
    fn on_tick_trade(&mut self, broker: &mut LiveBroker<'b>, t: &TickTrade) {
        self.step(broker, |s, b| s.on_tick_trade(b, t));
    }
    fn on_l2_book(&mut self, broker: &mut LiveBroker<'b>, book: &L2Book) {
        self.step(broker, |s, b| s.on_l2_book(b, book));
    }
    fn on_fill(&mut self, broker: &mut LiveBroker<'b>, fill: &Fill) {
        self.step(broker, |s, b| s.on_fill(b, fill));
        let mut heard = self.heard.lock().expect("the log's lock");
        heard.fills.push(fill.clone());
        heard.closed = broker.closed_trades().unwrap_or_default().to_vec();
    }
    fn on_feed_status(&mut self, broker: &mut LiveBroker<'b>, status: FeedStatus) {
        self.step(broker, |s, b| s.on_feed_status(b, status));
    }
    fn on_trading_status(
        &mut self,
        broker: &mut LiveBroker<'b>,
        status: &vike_model::TradingStatus,
    ) {
        self.step(broker, |s, b| s.on_trading_status(b, status));
    }
    fn on_tick_mark(&mut self, broker: &mut LiveBroker<'b>, mark: &TickMark) {
        self.step(broker, |s, b| s.on_tick_mark(b, mark));
    }
    fn on_tick_quote_reference(
        &mut self,
        broker: &mut LiveBroker<'b>,
        venue: Venue,
        q: &TickQuote,
    ) {
        self.step(broker, |s, b| s.on_tick_quote_reference(b, venue, q));
    }
    fn on_flow_toxicity(&mut self, broker: &mut LiveBroker<'b>, flow: FlowToxicity) {
        self.step(broker, |s, b| s.on_flow_toxicity(b, flow));
    }
    fn on_order_event(&mut self, broker: &mut LiveBroker<'b>, event: &OrderEvent) {
        self.step(broker, |s, b| s.on_order_event(b, event));
    }
    fn on_order_resized(
        &mut self,
        broker: &mut LiveBroker<'b>,
        order: OrderStrategyId,
        asked: f64,
        sent: f64,
    ) {
        self.step(broker, |s, b| s.on_order_resized(b, order, asked, sent));
    }
    fn on_strategy_params(&mut self, broker: &mut LiveBroker<'b>, params: &StrategyParams) {
        self.step(broker, |s, b| s.on_strategy_params(b, params));
    }
    fn on_stop(&mut self, broker: &mut LiveBroker<'b>) {
        self.step(broker, |s, b| s.on_stop(b));
    }
    fn params(&self) -> Option<StrategyParams> {
        Strategy::<LiveBroker<'b>>::params(&*self.strategy)
    }
    fn save_state(&self) -> Option<StrategyState> {
        Strategy::<LiveBroker<'b>>::save_state(&*self.strategy)
    }
    /// Pushed to the child with no answer to wait for (`RemoteStrategy`'s): never asked in this run, which restores
    /// nothing.
    fn load_state(
        &mut self,
        state: &StrategyState,
    ) -> Result<(), vike_model::StrategyStateRefusal> {
        Strategy::<LiveBroker<'b>>::load_state(&mut *self.strategy, state)
    }
    fn failures(&self) -> StrategyFailures {
        Strategy::<LiveBroker<'b>>::failures(&*self.strategy)
    }
}

/// `strategy` (with `piped`, the proxy's) mounted alone on its own stepped core over [`BARS`] bars: what the core
/// delivered to it.
fn stepped(
    strategy: Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>,
    piped: Option<Piped>,
) -> Heard {
    let heard = Arc::new(Mutex::new(Heard::default()));
    let mounted = Mounted { strategy, piped, heard: Arc::clone(&heard) };
    let engine = Engine::new(
        Account::new(1.0, VENUE, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        ExecutionClientPaper::new(VENUE, SYMBOL, 0.0, 0.0, 0.0)
            .without_fill_capture()
            .answering_typed(),
        VENUE,
        SYMBOL,
    );
    let config = CoreConfig {
        seed_cash: CASH,
        strategy: Some(mount_of(VENUE, SYMBOL, INTERVAL, Box::new(mounted))),
        ..CoreConfig::default()
    };
    let mut core = CoreStepper::new(engine, Vec::new(), config, START);
    let interval = BarInterval::from_word(INTERVAL).expect("a bar interval");
    let key = SeriesKey { instrument: InstrumentKey::new(VENUE, SYMBOL), interval };
    let series = core.series(key, Arc::new(bars(BARS)));
    core.run(&[series]);
    while let Some(due) = core.next_deadline().filter(|&due| due < i64::MAX) {
        core.at(due);
        core.boundary();
    }
    assert_eq!(core.fault(), None, "the stepped core faulted");
    drop(core);
    std::mem::take(&mut *heard.lock().expect("the log's lock"))
}

/// Each row's `Debug` line: an `f64`'s is its exact value (`-0.0` apart from `0.0`), so equal lines are equal bits.
fn lines<T: std::fmt::Debug>(rows: &[T]) -> Vec<String> {
    rows.iter().map(|row| format!("{row:?}")).collect()
}

#[test]
fn a_rule_run_through_the_pipe_fills_as_mounted_directly() {
    let direct = stepped(Box::new(rule_run()), None);
    let ran = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&ran);
    let launcher: crate::remote_strategy::Launcher = Box::new(move || {
        let ran = Arc::clone(&counter);
        thread_child(false, move |child_in, child_out, ring| {
            let _ = serve(child_in, child_out, BUILD, ring, |_| {
                Ok((Counted { inner: rule_run(), ran }, None))
            });
        })
    });
    let spec = RemoteSpec {
        facts: vike_model::params::MountFacts {
            interval: BarInterval::from_word(INTERVAL),
            ..spec().facts
        },
        ..spec()
    };
    let (proxy, handle) = RemoteStrategy::open(spec, launcher).expect("the strategy opens");
    let (lane, rx) = vike_execution::event_channel(64);
    handle.attach(lane);
    let piped = Piped { lane: rx, gate: handle.mint_gate(), ran, pushed: 0 };
    let piped = stepped(Box::new(proxy), Some(piped));
    assert!(direct.fills.len() >= 11, "the rule must trade: {} fills", direct.fills.len());
    assert!(!direct.closed.is_empty(), "and close trades");
    assert_eq!(lines(&piped.fills), lines(&direct.fills), "every fill, bit for bit");
    assert_eq!(lines(&piped.closed), lines(&direct.closed), "every closed trade, bit for bit");
    assert_eq!(
        (handle.status(), handle.crashes()),
        (RemoteStatus::Running, 0),
        "no reply refused, no child restarted"
    );
}
