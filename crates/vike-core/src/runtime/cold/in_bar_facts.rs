//! **The in-bar facts seam (`vike_execution::ExecutionClient::wants_in_bar_facts`, `ExecutionClient::in_bar_facts`):
//! the fill price a book that asked hears, noted by its mounts' strategies.** Every order a fill's hook places carries
//! that fill's price (`BufferedSubmitTerms::delivered_at`), and the drain's told lane tells the book before the
//! order's submit.
//!
//! - **Who asks.** The core asks each engine's client once where the engine set changes
//!   (`crates/vike-core/src/runtime/cold/funding.rs`'s `refresh_paper_engines`, into `CoreCold::in_bar_facts_engines`)
//!   and makes a slot's brokers with the answer (`LiveBrokerState::in_bar_facts`; while any book asks, every slot's,
//!   as a leg may route to it).
//! - **Who notes.** There, and where the mounts change, it wraps each slot's strategy once ([`StrategyInBarFacts`],
//!   [`CoreThread::note_fills_where_asked`]). The wrapper notes a fill's price on what the fill's hook and its order's
//!   `Filled` end place, and forwards every `vike_model::Strategy` method by hand (its doc names the test that fails
//!   on a missed one).
//! - **Who tells.** While a book asks, every drain goes through the late judges (`RARE_DRAINS_LATE`, the flag an
//!   account rule of `[risk]` sets too): `crates/vike-core/src/runtime/cold/broker_drain.rs`'s
//!   `drain_submission_late` lowers an order with facts on the told lane (`CoreThread::lower_told_submit`), whose
//!   `lower_submit` tells the book right before the engine's submit
//!   (`crates/vike-core/src/runtime/cold/submit.rs`'s `tell_in_bar_facts`).
//!
//! ⚠ **A core whose books ask nothing tests NOTHING for the facts, per fill or per drain**: a mount's strategy is its
//! own box and the fill loop holds no test for it. A bool test and an argument in that loop cost F0 core full +0.68
//! instr/bar and xv-core +7.96/step; a const-generic second copy of `dispatch_applied_fills_rounds` behind a fn
//! pointer +0.78 and +7.70 (its callees lost their one caller), 2026-12-21. Never move the choice back into the loop.
//!
//! ⚠ **A WRAPPER of a client forwards both doors.** A client that forwards other doors forwards these two too
//! (`crates/vike-paper/src/multi.rs`'s `ExecutionClientPaperMulti`,
//! `crates/vike-gatewayhub/src/trade/adapters/exclusive.rs`'s `ExclusiveClaimClient`,
//! `crates/vike-bridge-core/src/execution_client/orders_held.rs`'s `ExecutionClientOrdersHeld`, the boxed client), or
//! the book behind it never asks.
//!
//! shortcut: an order placed in the order's end that a fill made reaches its book with that fill's price only when the
//! strategy heard the fill itself (`StrategyHears::FILLS`) and no other order's fill came between them; one deaf to its
//! fills, or an end heard after another order's fill, carries no price. Upgrade when a law that reads the price meets
//! such a strategy.
//!
//! shortcut: an order held for its release, emulated or held as an OTO child hears no facts; a group's, a bracket's or
//! a list's legs carry no fill price; an end heard after another order's fill, or by a strategy deaf to its fills,
//! carries none; the tell precedes the engine's risk gate, so a refused order leaves a fact no submit follows (a book
//! drops one no submit claimed, never keeps it waiting); and no fact survives a restart
//! (`ExecutionClient::rest_restored` carries none, the plan's E5).

use vike_execution::ExecutionClient;
use vike_marketdata::{Bar, L2Book, TickQuote, TickTrade};
use vike_model::{
    BarStep, CommissionSchedule, FeedStatus, Fill, FlowToxicity, OrderEvent, OrderEventKind,
    OrderStrategyId, ProfileEngineSlippage, Strategy, StrategyFailures, StrategyHears,
    StrategyParams, StrategyState, StrategyStateRefusal, TickMark, TradingStatus, Venue,
};

use super::{CoreThread, LiveBroker};

/// A mount's strategy as the core hands it to a book that asked for the in-bar facts: every hook is the inner
/// strategy's, and after its [`Strategy::on_fill`] (and after the `Filled` end of that fill's order, heard in the same
/// delivery or a later message's) the fill's price is noted on every order the hook buffered
/// (`LiveBrokerState::note_delivered_at`; the slot's broker was parked empty, so they are the hook's). Only while the
/// slot's broker notes the facts (`LiveBrokerState::in_bar_facts`), so a book that stops asking hears nothing more.
/// Every `vike_model::Strategy` method is forwarded by hand:
/// `crates/vike-core/src/runtime/broker/tests/in_bar_facts.rs`'s `the_strategy_wrapper_forwards_every_strategy_method`
/// fails on one it misses.
pub(crate) struct StrategyInBarFacts {
    inner: Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>,
    /// The order and the price of the fill the strategy heard last, until that order's `Filled` end takes it (an
    /// end of another order takes it too, and notes nothing).
    fill_at: Option<(OrderStrategyId, f64)>,
}

impl StrategyInBarFacts {
    /// The fill's price `at` on what the hook buffered, on a broker that notes the facts.
    /// How often: once per fill and once per `Filled` end the wrapped strategy hears; only on a core whose book asked
    /// for the in-bar facts.
    fn note(broker: &mut LiveBroker<'_>, at: f64) {
        if broker.in_bar_facts {
            broker.note_delivered_at(at);
        }
    }
}

/// The strategy that holds a slot for the instant its own is moved into the wrapper: nothing.
struct StrategyMoved;

impl<'a> Strategy<LiveBroker<'a>> for StrategyMoved {}

impl<'a> Strategy<LiveBroker<'a>> for StrategyInBarFacts {
    /// How often: where the core asks the mount's strategy for it, not per bar, tick, order or fill; only on a core
    /// whose book asked for the in-bar facts.
    fn warmup(&self) -> usize {
        self.inner.warmup()
    }
    /// How often: where the core asks the mount's strategy for it, not per bar, tick, order or fill; only on a core
    /// whose book asked for the in-bar facts.
    fn inputs(&self) -> Vec<String> {
        self.inner.inputs()
    }
    /// How often: where the core asks the mount's strategy for it, not per bar, tick, order or fill; only on a core
    /// whose book asked for the in-bar facts.
    fn symbols(&self) -> Vec<String> {
        self.inner.symbols()
    }
    /// How often: where the core asks the mount's strategy for it, not per bar, tick, order or fill; only on a core
    /// whose book asked for the in-bar facts.
    fn commission_stated(&self) -> Option<CommissionSchedule> {
        self.inner.commission_stated()
    }
    /// How often: where the core asks the mount's strategy for it, not per bar, tick, order or fill; only on a core
    /// whose book asked for the in-bar facts.
    fn stated_slippage(&self) -> Option<ProfileEngineSlippage> {
        self.inner.stated_slippage()
    }
    /// How often: where the core asks the mount's strategy for it, not per bar, tick, order or fill; only on a core
    /// whose book asked for the in-bar facts.
    fn hears_bar_steps(&self) -> bool {
        self.inner.hears_bar_steps()
    }
    /// How often: where the core asks the mount's strategy for it, not per bar, tick, order or fill; only on a core
    /// whose book asked for the in-bar facts.
    fn hears_order_events(&self) -> bool {
        self.inner.hears_order_events()
    }
    /// How often: where the core asks the mount's strategy for it, not per bar, tick, order or fill; only on a core
    /// whose book asked for the in-bar facts.
    fn hears(&self) -> StrategyHears {
        self.inner.hears()
    }
    /// How often: once per mount, at its start; only on a core whose book asked for the in-bar facts.
    fn on_start(&mut self, broker: &mut LiveBroker<'a>) {
        self.inner.on_start(broker)
    }
    /// How often: once per bar the mount hears; only on a core whose book asked for the in-bar facts.
    fn on_bar(&mut self, broker: &mut LiveBroker<'a>, bar: &Bar) {
        self.inner.on_bar(broker, bar)
    }
    /// How often: once per bar step the mount hears; only on a core whose book asked for the in-bar facts.
    fn on_bar_step(&mut self, broker: &mut LiveBroker<'a>, step: &BarStep<'_>) {
        self.inner.on_bar_step(broker, step)
    }
    /// How often: once per quote the mount hears; only on a core whose book asked for the in-bar facts.
    fn on_tick_quote(&mut self, broker: &mut LiveBroker<'a>, q: &TickQuote) {
        self.inner.on_tick_quote(broker, q)
    }
    /// How often: once per trade print the mount hears; only on a core whose book asked for the in-bar facts.
    fn on_tick_trade(&mut self, broker: &mut LiveBroker<'a>, t: &TickTrade) {
        self.inner.on_tick_trade(broker, t)
    }
    /// How often: once per book update the mount hears; only on a core whose book asked for the in-bar facts.
    fn on_l2_book(&mut self, broker: &mut LiveBroker<'a>, book: &L2Book) {
        self.inner.on_l2_book(broker, book)
    }
    /// How often: once per fill the mount hears; only on a core whose book asked for the in-bar facts.
    fn on_fill(&mut self, broker: &mut LiveBroker<'a>, fill: &Fill) {
        self.inner.on_fill(broker, fill);
        self.fill_at = fill.order_strategy_id.map(|order| (order, fill.price));
        Self::note(broker, fill.price);
    }
    /// How often: once per feed status change the mount hears; only on a core whose book asked for the in-bar facts.
    fn on_feed_status(&mut self, broker: &mut LiveBroker<'a>, status: FeedStatus) {
        self.inner.on_feed_status(broker, status)
    }
    /// How often: once per trading status told to the mount; only on a core whose book asked for the in-bar facts.
    fn on_trading_status(&mut self, broker: &mut LiveBroker<'a>, status: &TradingStatus) {
        self.inner.on_trading_status(broker, status)
    }
    /// How often: once per mark the mount hears; only on a core whose book asked for the in-bar facts.
    fn on_tick_mark(&mut self, broker: &mut LiveBroker<'a>, mark: &TickMark) {
        self.inner.on_tick_mark(broker, mark)
    }
    /// How often: once per reference quote the mount hears; only on a core whose book asked for the in-bar facts.
    fn on_tick_quote_reference(
        &mut self,
        broker: &mut LiveBroker<'a>,
        venue: Venue,
        q: &TickQuote,
    ) {
        self.inner.on_tick_quote_reference(broker, venue, q)
    }
    /// How often: once per flow reading the mount hears; only on a core whose book asked for the in-bar facts.
    fn on_flow_toxicity(&mut self, broker: &mut LiveBroker<'a>, flow: FlowToxicity) {
        self.inner.on_flow_toxicity(broker, flow)
    }
    /// How often: once per order event the mount hears; only on a core whose book asked for the in-bar facts.
    fn on_order_event(&mut self, broker: &mut LiveBroker<'a>, event: &OrderEvent) {
        self.inner.on_order_event(broker, event);
        // the end of the order a fill completed: in that fill's delivery right after its `on_fill`, or alone in a
        // later message (the order-ends lane); its own fill's price only, never another order's
        if matches!(event.kind, OrderEventKind::Filled)
            && let Some((order, at)) = self.fill_at.take()
            && event.order_strategy_id == Some(order)
        {
            Self::note(broker, at);
        }
    }
    /// How often: once per order of the mount the account rules cut; only on a core whose book asked for the in-bar
    /// facts.
    fn on_order_resized(
        &mut self,
        broker: &mut LiveBroker<'a>,
        order: OrderStrategyId,
        asked: f64,
        sent: f64,
    ) {
        self.inner.on_order_resized(broker, order, asked, sent)
    }
    /// How often: once per params change sent to the mount; only on a core whose book asked for the in-bar facts.
    fn on_strategy_params(&mut self, broker: &mut LiveBroker<'a>, params: &StrategyParams) {
        self.inner.on_strategy_params(broker, params)
    }
    /// How often: once per mount, at its stop; only on a core whose book asked for the in-bar facts.
    fn on_stop(&mut self, broker: &mut LiveBroker<'a>) {
        self.inner.on_stop(broker)
    }
    /// How often: where the core asks the mount's strategy for it, not per bar, tick, order or fill; only on a core
    /// whose book asked for the in-bar facts.
    fn params(&self) -> Option<StrategyParams> {
        self.inner.params()
    }
    /// How often: where the core asks the mount's strategy for it, not per bar, tick, order or fill; only on a core
    /// whose book asked for the in-bar facts.
    fn save_state(&self) -> Option<StrategyState> {
        self.inner.save_state()
    }
    /// How often: where the core asks the mount's strategy for it, not per bar, tick, order or fill; only on a core
    /// whose book asked for the in-bar facts.
    fn load_state(&mut self, state: &StrategyState) -> Result<(), StrategyStateRefusal> {
        self.inner.load_state(state)
    }
    /// How often: where the core asks the mount's strategy for it, not per bar, tick, order or fill; only on a core
    /// whose book asked for the in-bar facts.
    fn failures(&self) -> StrategyFailures {
        self.inner.failures()
    }
}

impl<C: ExecutionClient> CoreThread<C> {
    /// Wrap the strategy of every live mount on a core where a book asked for the in-bar facts
    /// ([`StrategyInBarFacts`]; any mount, as a leg may route to that book: `CoreThread::books_ask_in_bar_facts`), each
    /// slot once (`CoreCold::fills_noted`; a slot is never reused, an unmount leaves its tombstone). Asked where the
    /// engine set changes (`refresh_paper_engines`) and where the mounts change (`recompute_mount_gates`).
    /// How often: once where the engine set changes (at assembly, an account change) and once per mount added at run
    /// time; never on the fold.
    #[cold]
    pub(crate) fn note_fills_where_asked(&mut self) {
        if !self.books_ask_in_bar_facts() {
            return;
        }
        self.cold.fills_noted.resize(self.hot.mounts.len(), false);
        for slot in 0..self.hot.mounts.len() {
            if self.cold.fills_noted[slot] {
                continue;
            }
            if let Some(mount) = self.hot.mounts[slot].as_mut() {
                // wrapped in place: a sandboxed strategy keeps its gate (`StrategyMounted`)
                let boxed = mount.strategy.boxed_mut();
                let inner = std::mem::replace(boxed, Box::new(StrategyMoved));
                *boxed = Box::new(StrategyInBarFacts { inner, fill_at: None });
                self.cold.fills_noted[slot] = true;
            }
        }
    }
}
