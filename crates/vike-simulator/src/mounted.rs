//! A PORTFOLIO run: several strategy files (MOUNTS) over ONE [`OrderBrokerSimulator`], one account, in
//! the live drain's order (`vike_core`'s `drive_strategy`), so a backtest of what runs live is possible.
//!
//! [`StrategyEngineMounts`] is itself a `Strategy<OrderBrokerSimulator>`: the engine runs it as its one
//! strategy and it hands each hook to the mounts it belongs to, the broker's current mount set first
//! (`crates/vike-simulator/src/engine/sim_broker/mounts.rs`'s module doc has what the broker keys by it).
//!
//! - **A bar** goes to every mount that trades its slot, in mount order, each gated by its own
//!   `warmup()` (the composite's is the least of them, so the engine's gate opens with the first). The
//!   fan-out is symbol-major as the run's (`cross_section` order), live's per-bar-event rule.
//! - **A fill and an order end** go to the mount that placed the order alone, under the id its strategy holds:
//!   the mount rides the order's `qid`, and inside the broker the id is keyed with it
//!   (`OrderBrokerSimulator::split_key` takes it back out). A fill no mount minted (no key: a liquidation, a
//!   settlement, a protective stop, a combo leg) reaches no mount (decision 0116).
//! - **A mount that hears no order event** (`Strategy::hears_order_events`, read once per mount as the steps are)
//!   is handed none, its fills still; the composite hears the events while any mount does.
//! - **Every order is judged when it is placed**, through the one gate, so the first mount to place faces
//!   the whole budget, as live's first-come drain does. No simultaneity is claimed.
//! - **A mount its not-active policy stopped** after its budget latch (`OrderBrokerSimulatorMount::stop_due`) hears
//!   `on_stop` once the step it latched in has fanned out its every slot (so after its own bars of that step, a
//!   later symbol's included), and no hook after it, the run's end included.
//! - **A mount that hears steps** (`Strategy::hears_bar_steps`) hears `on_bar_step` right after its LAST slot in
//!   the fan-out's order, over its own symbols (its own first), before the next slot's bars: its step's orders
//!   meet the budget before a later mount's, as live's drain takes them (decision 0300 item 4). The composite
//!   itself hears no step from the engine.
//! - `on_start` and `on_stop` go to every mount in mount order, and `failures` answers every mount's together.
//! - **An input is read by its place among the mount's OWN declared inputs** (`vike_model::InputId`): the run's view
//!   holds every mount's inputs once, and each mount's places are matched to it when the run is built.
//! - **The trading status** each mount hears is its own: the account's, folded with its budget latch, told
//!   to a mount when it moves (a latch reaches the mount it latched alone), as live tells each mount its own.
//!   The tick hooks are not routed: `run_ticks` refuses a mounted engine. Each mount's reads by NAME are
//!   account reads: a strategy sizing on `equity()` sizes on the account's, as live's does (decision 0048). Live's
//!   `position()` is the mount's own share, not the account's: two mounts on ONE symbol read different positions here
//!   and live, a named parity gap the core is right in (owner, 2026-11-27; not built here, owner, 2026-12-21).
//!
//! This module sits at the crate root, NOT under `src/engine/`: `vike-rust-strategy`'s equivalence probe
//! derives the engine's hook roster from the call sites in those files, and the composite's calls are a
//! mount's, not the engine's.

use std::rc::Rc;

use vike_marketdata::Bar;
use vike_model::{BarStep, Fill, OrderEvent, Strategy};

use crate::{OrderBrokerSimulator, StrategyEngine, StrategyEngineConfig};

/// One mount of a portfolio run: its strategy, the run symbols it trades (its own, which `""` names,
/// first) and the budget the live mount states (resolved caps).
pub struct StrategyEngineMount {
    pub strategy: Box<dyn Strategy<OrderBrokerSimulator>>,
    pub symbols: Vec<String>,
    pub budget: Option<vike_model::MountBudget>,
}

/// One mount's figures at the end of a portfolio run ([`StrategyEngine::mount_reports`]), from its own
/// book: the fills its own orders made, folded by the live ledger's law. The account's record is `run`'s;
/// what it holds beyond the mounts' sum (a liquidation, a settlement, fills no mount minted) is the
/// residual.
#[derive(Debug, Clone)]
pub struct StrategyEngineMountReport {
    /// Each run symbol the mount trades (its own first) with its attributed row there.
    pub rows: Vec<(String, vike_execution::MountAttribution)>,
    /// Its realized net plus unrealized PnL at each of the record's points
    /// (`vike_analytics::TradingRecord::equity_timestamp`).
    pub pnl_curve: Vec<f64>,
    /// Its closed-trade statistics (trades, win percent, ...) when the run armed the report
    /// (`StrategyEngineConfig::closed_trades`), its open lots at their last price.
    pub closed_trades: Option<vike_trade_ledger::TradeClosedMetrics>,
    /// When its loss budget latched it, if it did.
    pub latched_at: Option<i64>,
    /// How many opening orders its leverage cap refused.
    pub leverage_refusals: usize,
}

/// The mounts of a portfolio run as the engine's one strategy (this module's doc).
pub struct StrategyEngineMounts {
    strategies: Vec<Box<dyn Strategy<OrderBrokerSimulator>>>,
    /// Each mount's own `warmup()`, read once.
    warmups: Vec<usize>,
    /// The `(state, cause)` each mount was last told (`on_trading_status`), `None` before its first.
    told: Vec<Option<(vike_model::TradingState, Option<vike_model::TradingStatusCause>)>>,
    /// Each mount's own `hears_bar_steps()`, read once.
    steps: Vec<bool>,
    /// Each mount's own `hears_order_events()`, read once, until its loss budget latches it: then `false` here
    /// (the hook's one test, as before) and `true` in [`Self::latched_hears`].
    events: Vec<bool>,
    /// Each LATCHED mount that hears order events, armed at its tell (the tell precedes the step's ends): its ends
    /// are handed by [`Self::on_order_event_aside`], which records a latch-cancelled order's end first.
    latched_hears: Vec<bool>,
    /// Some mount is in [`Self::latched_hears`]: the one flag a stopped or deaf mount's end reads before it returns.
    latched_armed: bool,
    /// Per run slot: the mounts whose step falls right after it (`plan_steps`), in mount order.
    steps_after: Vec<Vec<usize>>,
    /// Some mount hears steps (`plan_steps`): with none, the fan-out's tail is its end alone, as before steps.
    stepping: bool,
    /// The slots the fan-out's tail follows, in its order (`plan_steps`): each slot a step follows, then its end.
    tails: Vec<usize>,
    /// Which of `tails` comes next.
    tail_at: usize,
    /// `tails[tail_at]`, the one read every slot pays (`usize::MAX` with no slot).
    tail_slot: usize,
}

impl StrategyEngine<StrategyEngineMounts> {
    /// A portfolio run of `mounts` over `bars_by_symbol` (the run's slots), on one account of `p`.
    /// `run` returns the ACCOUNT's record.
    ///
    /// # Panics
    ///
    /// The last line (the harness refuses each in words first): no mount, a mount with no symbol, a
    /// symbol that is no slot of the run, `p.max_mount_leverage` set (each mount's budget states its
    /// own), `p.decide` simultaneous (the fan-out is the drain's order). `run_ticks` panics on a
    /// mounted engine.
    pub fn new_mounted(
        bars_by_symbol: Vec<(String, Vec<Bar>)>,
        mounts: Vec<StrategyEngineMount>,
        p: StrategyEngineConfig,
    ) -> Self {
        assert!(
            p.max_mount_leverage.is_none(),
            "a portfolio run states each mount's leverage cap in its budget, not the run's"
        );
        assert!(!p.decide.is_simultaneous(), "a portfolio run decides in mount order");
        let mut table = Vec::with_capacity(mounts.len());
        let mut strategies = Vec::with_capacity(mounts.len());
        for m in mounts {
            table.push((m.symbols, m.budget));
            strategies.push(m.strategy);
        }
        let warmups = strategies.iter().map(|s| s.warmup()).collect();
        let declared: Vec<Vec<String>> = strategies.iter().map(|s| s.inputs()).collect();
        let told = vec![None; strategies.len()];
        let steps = strategies.iter().map(|s| s.hears_bar_steps()).collect();
        let events = strategies.iter().map(|s| s.hears_order_events()).collect();
        let latched_hears = vec![false; strategies.len()];
        let composite = StrategyEngineMounts {
            strategies,
            warmups,
            told,
            steps,
            events,
            latched_hears,
            latched_armed: false,
            steps_after: Vec::new(),
            stepping: false,
            tails: Vec::new(),
            tail_at: 0,
            tail_slot: usize::MAX,
        };
        let mut engine = StrategyEngine::new(bars_by_symbol, composite, p);
        engine.core.inputs.set_places(&declared, &engine.core.symbols);
        engine.core.install_mounts(table);
        engine.strategy.plan_steps(&engine.core);
        engine
    }

    /// Each mount's figures so far, in mount order ([`StrategyEngineMountReport`]); after `run`, the
    /// run's.
    pub fn mount_reports(&self) -> Vec<StrategyEngineMountReport> {
        self.core.mount_reports()
    }
}

impl StrategyEngineMounts {
    /// Where each mount that hears steps takes its step: after its LAST slot in the fan-out's order
    /// (`OrderBrokerSimulator::cross_section`, fixed for the run); and the fan-out's last slot, where a latched mount
    /// stops. Planned once, so a run where no mount hears steps compares each slot with its last alone.
    fn plan_steps(&mut self, broker: &OrderBrokerSimulator) {
        let cross = broker.cross_section();
        self.steps_after = vec![Vec::new(); broker.symbols.len()];
        for (m, mount) in broker.mounts.iter().enumerate() {
            if let Some(&si) = cross.iter().rev().find(|&&si| self.steps[m] && mount.hears[si]) {
                self.steps_after[si].push(m);
            }
        }
        self.stepping = self.steps_after.iter().any(|after| !after.is_empty());
        let last = cross.len().checked_sub(1);
        self.tails = cross
            .iter()
            .enumerate()
            .filter(|&(k, &si)| Some(k) == last || !self.steps_after[si].is_empty())
            .map(|(_, &si)| si)
            .collect();
        self.tail_at = 0;
        self.tail_slot = self.tails.first().copied().unwrap_or(usize::MAX);
    }

    /// The fan-out's tail at slot `si` when some mount hears steps: the steps of the mounts whose last slot of the
    /// fan-out is `si` ([`Self::plan_steps`]), in mount order, then the next tail's slot; `true` at the fan-out's end.
    /// Out of line: only a run where a mount hears steps comes here.
    #[inline(never)]
    fn step_tail(&mut self, broker: &mut OrderBrokerSimulator, si: usize) -> bool {
        for k in 0..self.steps_after[si].len() {
            let m = self.steps_after[si][k];
            self.step_mount(broker, m);
        }
        self.tail_at = (self.tail_at + 1) % self.tails.len();
        self.tail_slot = self.tails[self.tail_at];
        broker.cross_section().last() == Some(&si)
    }

    /// Mount `m`'s step: its own symbols' bars at the run's current step (each slot has one: the run's series
    /// are aligned), past its warmup, unless it is stopped.
    fn step_mount(&mut self, broker: &mut OrderBrokerSimulator, m: usize) {
        if broker.mounts[m].stopped || broker.index < self.warmups[m] {
            return;
        }
        let series: Vec<_> =
            broker.mounts[m].slots.iter().map(|&s| Rc::clone(&broker.bars[s])).collect();
        let bars: Vec<Option<&Bar>> = series.iter().map(|s| s.get(broker.index)).collect();
        let timestamp = bars.iter().flatten().next().map_or(broker.now, |b| b.timestamp);
        broker.mount = m;
        self.strategies[m]
            .on_bar_step(broker, &BarStep { timestamp, bars: &bars, joined: &[], left: &[] });
    }

    /// The order end of a mount the hot path of `on_order_event` set aside: a stopped mount hears none, a mount that
    /// declared it hears none is handed none, and a LATCHED mount that hears them has the end of a latch-cancelled
    /// order recorded first (`hear_latch_end`) and is then handed it as any mount is.
    #[cold]
    #[inline(never)]
    fn on_order_event_aside(
        &mut self,
        broker: &mut OrderBrokerSimulator,
        event: &OrderEvent,
        m: usize,
        id: Option<vike_model::OrderStrategyId>,
    ) {
        if broker.mounts[m].stopped || !self.latched_hears[m] {
            return;
        }
        if let Some(key) = event.order_strategy_id {
            broker.hear_latch_end(m, key);
        }
        let event = OrderEvent { order_strategy_id: id, ..*event };
        broker.mount = m;
        self.strategies[m].on_order_event(broker, &event);
    }
}

/// A latched mount's `on_stop` inside the fan-out: the clock moved to the step's close for its hook when the run
/// `deciding` (a bar run's), where live's drain-loop boundary stops it, and back to the open after
/// (`OrderBrokerSimulator::set_now` stamping the drops made before each move). Out of line, so the per-step mount loop
/// that asks for it keeps its shape.
#[cold]
#[inline(never)]
fn stop_at_close(
    strategy: &mut dyn Strategy<OrderBrokerSimulator>,
    broker: &mut OrderBrokerSimulator,
    deciding: bool,
) {
    let open = broker.now;
    broker.set_now(if deciding { broker.inputs.close_of(open) } else { open });
    strategy.on_stop(broker);
    broker.set_now(open);
}

impl Strategy<OrderBrokerSimulator> for StrategyEngineMounts {
    fn warmup(&self) -> usize {
        self.warmups.iter().copied().min().unwrap_or(0)
    }

    /// The events a mount's order ends in reach it only while it declared it hears them (`events`): the composite
    /// hears them while ANY mount does.
    fn hears_order_events(&self) -> bool {
        self.events.iter().chain(&self.latched_hears).any(|&hears| hears)
    }

    fn on_start(&mut self, broker: &mut OrderBrokerSimulator) {
        for (m, strategy) in self.strategies.iter_mut().enumerate() {
            broker.mount = m;
            strategy.on_start(broker);
        }
    }

    /// Each mount hears ITS OWN status (`OrderBrokerSimulator::mount_trading_status`: the account's, folded with its
    /// budget latch), in mount order: at the first tell every mount, after it only a mount whose state or cause
    /// moved, so a latch is heard by the mount it latched and by no sibling. The engine's `status` is the
    /// account's, which each mount's folds in.
    fn on_trading_status(
        &mut self,
        broker: &mut OrderBrokerSimulator,
        _status: &vike_model::TradingStatus,
    ) {
        for (m, strategy) in self.strategies.iter_mut().enumerate() {
            // a latch tells before the step's order ends are handed out (`step_rare`'s DECIDE): from here the mount's
            // ends take `on_order_event_aside`, which records a latch-cancelled order's end as it is handed out
            if self.events[m] && broker.mounts[m].latched_at.is_some() {
                (self.events[m], self.latched_hears[m], self.latched_armed) = (false, true, true);
            }
            let own = broker.mount_trading_status(m);
            let said = Some((own.state(), own.cause()));
            if self.told[m] != said {
                self.told[m] = said;
                broker.mount = m;
                strategy.on_trading_status(broker, &own);
            }
        }
    }

    fn on_bar(&mut self, broker: &mut OrderBrokerSimulator, bar: &Bar) {
        let si = broker.dispatching_slot;
        for (m, strategy) in self.strategies.iter_mut().enumerate() {
            let heard = broker.mounts[m].hears[si] && !broker.mounts[m].stopped;
            if heard && broker.index >= self.warmups[m] {
                broker.mount = m;
                strategy.on_bar(broker, bar);
            }
        }
        // A latch this step's sweep made, answered by `stop`: the mount stops once the step's LAST slot fanned out,
        // after every bar of the step it trades (a mount on a later symbol hears its own), as live's drain-loop
        // boundary stops it after the batch. Each mount whose last slot this is hears its step first, before the
        // next slot's bars (`step_tail`); with no such mount the tail's slot is the fan-out's last (`plan_steps`).
        if si != self.tail_slot {
            return;
        }
        if self.stepping && !self.step_tail(broker, si) {
            return;
        }
        for (m, strategy) in self.strategies.iter_mut().enumerate() {
            if std::mem::take(&mut broker.mounts[m].stop_due) {
                broker.mounts[m].stopped = true;
                broker.mount = m;
                // a stop is no decision (`OrderBrokerSimulator::deciding`): its hook reads the clock, the step's close
                // inside a bar run's fan-out, where live's drain-loop boundary stops it (`stop_at_close`)
                let deciding = std::mem::take(&mut broker.deciding);
                stop_at_close(&mut **strategy, broker, deciding);
                broker.deciding = deciding;
            }
        }
    }

    fn on_fill(&mut self, broker: &mut OrderBrokerSimulator, fill: &Fill) {
        let Some((m, id)) = fill.order_strategy_id.and_then(OrderBrokerSimulator::split_key) else {
            return;
        };
        if broker.mounts[m].stopped {
            return;
        }
        // the id its strategy holds; `None` for an order of the mount no id names (the latch's flatten)
        let fill = Fill { order_strategy_id: id, ..fill.clone() };
        broker.mount = m;
        self.strategies[m].on_fill(broker, &fill);
    }

    fn on_order_event(&mut self, broker: &mut OrderBrokerSimulator, event: &OrderEvent) {
        let Some((m, id)) = event.order_strategy_id.and_then(OrderBrokerSimulator::split_key)
        else {
            return;
        };
        // A mount that is stopped, or declared it hears no order event, is handed none, as on main; a LATCHED mount that
        // hears them is the aside's, and `latched_armed` keeps that call off a run no mount latched in: a deaf mount's
        // end returns here, inline.
        if broker.mounts[m].stopped || !self.events[m] {
            if self.latched_armed {
                self.on_order_event_aside(broker, event, m, id);
            }
            return;
        }
        let event = OrderEvent { order_strategy_id: id, ..*event };
        broker.mount = m;
        self.strategies[m].on_order_event(broker, &event);
    }

    /// An account rule's cut, routed by the order's id to the mount that placed it, as an order event is. The
    /// simulator states no account rule, so its own run never calls this; a caller that drives it does.
    fn on_order_resized(
        &mut self,
        broker: &mut OrderBrokerSimulator,
        order: vike_model::OrderStrategyId,
        asked: f64,
        sent: f64,
    ) {
        let Some((m, Some(id))) = OrderBrokerSimulator::split_key(order) else { return };
        if broker.mounts[m].stopped {
            return;
        }
        broker.mount = m;
        self.strategies[m].on_order_resized(broker, id, asked, sent);
    }

    fn on_stop(&mut self, broker: &mut OrderBrokerSimulator) {
        for (m, strategy) in self.strategies.iter_mut().enumerate() {
            // a mount its policy stopped heard its one `on_stop` then
            if !broker.mounts[m].stopped {
                broker.mount = m;
                strategy.on_stop(broker);
            }
        }
    }

    /// Every mount's failures together. shortcut: the record says how often the account's strategies
    /// failed, not which mount; a per-mount row when a portfolio report needs it.
    fn failures(&self) -> vike_model::StrategyFailures {
        let mut all = vike_model::StrategyFailures::default();
        for strategy in &self.strategies {
            all.merge(&strategy.failures());
        }
        all
    }
}
