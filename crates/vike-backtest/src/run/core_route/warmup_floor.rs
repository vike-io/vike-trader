//! **A mount's strategy under the run's `data.warmup`** ([`StrategyWarmupFloor`]): its warmup is the strategy's own
//! raised to the floor, never lowered, as the simulator's gate takes it (`vike_simulator::StrategyEngineConfig::warmup`);
//! every other `vike_model::Strategy` method is the strategy's own, forwarded by hand. The core asks a mount's warmup
//! of its strategy wherever it gates (the bar step's kept figure, the tick lane's, a bar-step hearer's, a declared
//! leg's), so the floor reaches each of them through this one answer, and the core's code is the code of a run
//! without the key.
//!
//! A run without the key mounts its strategy bare ([`StrategyWarmupFloor::floored`]): its hooks call nothing new. Only
//! a run with the key pays the wrapper's forward, one call a hook.

use vike_core::LiveBroker;
use vike_marketdata::{Bar, L2Book, TickQuote, TickTrade};
use vike_model::{
    BarStep, CommissionSchedule, FeedStatus, Fill, FlowToxicity, OrderEvent, OrderStrategyId,
    ProfileEngineSlippage, Strategy, StrategyFailures, StrategyHears, StrategyParams,
    StrategyState, StrategyStateRefusal, TickMark, TradingStatus, Venue,
};

/// A mount's strategy with its warmup raised to the run's floor (the module doc). Every `vike_model::Strategy` method
/// is forwarded by hand: `crates/vike-backtest/src/run/core_route/warmup_floor_tests.rs`'s
/// `the_floor_wrapper_forwards_every_strategy_method` fails on one it misses.
pub(super) struct StrategyWarmupFloor {
    inner: Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>,
    /// The run's `data.warmup`, in bars, above `0`.
    floor: usize,
}

impl StrategyWarmupFloor {
    /// `strategy` under the run's `data.warmup` of `floor` bars: wrapped for a floor above `0`, else bare.
    ///
    /// How often: once per mount of a run on the core.
    pub(super) fn floored(
        strategy: Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>,
        floor: Option<usize>,
    ) -> Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send> {
        match floor {
            Some(floor) if floor > 0 => Box::new(StrategyWarmupFloor { inner: strategy, floor }),
            _ => strategy,
        }
    }
}

impl<'a> Strategy<LiveBroker<'a>> for StrategyWarmupFloor {
    /// The strategy's own warmup raised to the floor, never lowered.
    ///
    /// How often: where the core asks the mount's warmup (once per step broker, once per mount change, once per bar
    /// step of a mount hearing bar steps); only on a run with `data.warmup`.
    fn warmup(&self) -> usize {
        self.inner.warmup().max(self.floor)
    }
    /// How often: where the core asks the mount's strategy for it, not per bar; only on a run with `data.warmup`.
    fn inputs(&self) -> Vec<String> {
        self.inner.inputs()
    }
    /// How often: where the core asks the mount's strategy for it, not per bar; only on a run with `data.warmup`.
    fn symbols(&self) -> Vec<String> {
        self.inner.symbols()
    }
    /// How often: where the core asks the mount's strategy for it, not per bar; only on a run with `data.warmup`.
    fn commission_stated(&self) -> Option<CommissionSchedule> {
        self.inner.commission_stated()
    }
    /// How often: where the core asks the mount's strategy for it, not per bar; only on a run with `data.warmup`.
    fn stated_slippage(&self) -> Option<ProfileEngineSlippage> {
        self.inner.stated_slippage()
    }
    /// How often: where the core asks the mount's strategy for it, not per bar; only on a run with `data.warmup`.
    fn hears_bar_steps(&self) -> bool {
        self.inner.hears_bar_steps()
    }
    /// How often: where the core asks the mount's strategy for it, not per bar; only on a run with `data.warmup`.
    fn hears_order_events(&self) -> bool {
        self.inner.hears_order_events()
    }
    /// How often: where the core asks the mount's strategy for it, not per bar; only on a run with `data.warmup`.
    fn hears(&self) -> StrategyHears {
        self.inner.hears()
    }
    /// How often: once per mount, at its start; only on a run with `data.warmup`.
    fn on_start(&mut self, broker: &mut LiveBroker<'a>) {
        self.inner.on_start(broker)
    }
    /// How often: once per bar the mount hears; only on a run with `data.warmup`.
    fn on_bar(&mut self, broker: &mut LiveBroker<'a>, bar: &Bar) {
        self.inner.on_bar(broker, bar)
    }
    /// How often: once per bar step the mount hears; only on a run with `data.warmup`.
    fn on_bar_step(&mut self, broker: &mut LiveBroker<'a>, step: &BarStep<'_>) {
        self.inner.on_bar_step(broker, step)
    }
    /// How often: once per quote the mount hears; only on a run with `data.warmup`.
    fn on_tick_quote(&mut self, broker: &mut LiveBroker<'a>, q: &TickQuote) {
        self.inner.on_tick_quote(broker, q)
    }
    /// How often: once per trade print the mount hears; only on a run with `data.warmup`.
    fn on_tick_trade(&mut self, broker: &mut LiveBroker<'a>, t: &TickTrade) {
        self.inner.on_tick_trade(broker, t)
    }
    /// How often: once per book update the mount hears; only on a run with `data.warmup`.
    fn on_l2_book(&mut self, broker: &mut LiveBroker<'a>, book: &L2Book) {
        self.inner.on_l2_book(broker, book)
    }
    /// How often: once per fill the mount hears; only on a run with `data.warmup`.
    fn on_fill(&mut self, broker: &mut LiveBroker<'a>, fill: &Fill) {
        self.inner.on_fill(broker, fill)
    }
    /// How often: once per feed status change the mount hears; only on a run with `data.warmup`.
    fn on_feed_status(&mut self, broker: &mut LiveBroker<'a>, status: FeedStatus) {
        self.inner.on_feed_status(broker, status)
    }
    /// How often: once per trading status told to the mount; only on a run with `data.warmup`.
    fn on_trading_status(&mut self, broker: &mut LiveBroker<'a>, status: &TradingStatus) {
        self.inner.on_trading_status(broker, status)
    }
    /// How often: once per mark the mount hears; only on a run with `data.warmup`.
    fn on_tick_mark(&mut self, broker: &mut LiveBroker<'a>, mark: &TickMark) {
        self.inner.on_tick_mark(broker, mark)
    }
    /// How often: once per reference quote the mount hears; only on a run with `data.warmup`.
    fn on_tick_quote_reference(
        &mut self,
        broker: &mut LiveBroker<'a>,
        venue: Venue,
        q: &TickQuote,
    ) {
        self.inner.on_tick_quote_reference(broker, venue, q)
    }
    /// How often: once per flow reading the mount hears; only on a run with `data.warmup`.
    fn on_flow_toxicity(&mut self, broker: &mut LiveBroker<'a>, flow: FlowToxicity) {
        self.inner.on_flow_toxicity(broker, flow)
    }
    /// How often: once per order event the mount hears; only on a run with `data.warmup`.
    fn on_order_event(&mut self, broker: &mut LiveBroker<'a>, event: &OrderEvent) {
        self.inner.on_order_event(broker, event)
    }
    /// How often: once per order of the mount the account rules cut; only on a run with `data.warmup`.
    fn on_order_resized(
        &mut self,
        broker: &mut LiveBroker<'a>,
        order: OrderStrategyId,
        asked: f64,
        sent: f64,
    ) {
        self.inner.on_order_resized(broker, order, asked, sent)
    }
    /// How often: once per params change sent to the mount; only on a run with `data.warmup`.
    fn on_strategy_params(&mut self, broker: &mut LiveBroker<'a>, params: &StrategyParams) {
        self.inner.on_strategy_params(broker, params)
    }
    /// How often: where the core asks the mount's strategy for it, not per bar; only on a run with `data.warmup`.
    fn params(&self) -> Option<StrategyParams> {
        self.inner.params()
    }
    /// How often: once per mount, at its stop; only on a run with `data.warmup`.
    fn on_stop(&mut self, broker: &mut LiveBroker<'a>) {
        self.inner.on_stop(broker)
    }
    /// How often: where the core asks the mount's strategy for it, not per bar; only on a run with `data.warmup`.
    fn save_state(&self) -> Option<StrategyState> {
        self.inner.save_state()
    }
    /// How often: where the core asks the mount's strategy for it, not per bar; only on a run with `data.warmup`.
    fn load_state(&mut self, state: &StrategyState) -> Result<(), StrategyStateRefusal> {
        self.inner.load_state(state)
    }
    /// How often: where the core asks the mount's strategy for it, not per bar; only on a run with `data.warmup`.
    fn failures(&self) -> StrategyFailures {
        self.inner.failures()
    }
}

#[cfg(test)]
#[path = "warmup_floor_tests.rs"]
mod warmup_floor_tests;
