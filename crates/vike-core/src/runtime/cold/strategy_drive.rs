//! COLD: the strategy drive's rare code: a hook lane's lent broker (`lend_broker`, `park_broker`, the spares they keep),
//! a slot's step broker made and taken current again (`refresh_slot_broker`, `new_mount_broker`,
//! `refresh_mount_trading`) and dropped (`drop_mount_brokers`), a mount's universe and its markets' days, what a step
//! lends past its own figures (`lend_step_extras`), a bar step past a moved plan generation (`step_mount_on_bar_over`),
//! a declared hearer's step, a step's status tell and warmup ask, the clocks a drain or a contingency stamps at
//! (`seen_clock`, `core_clock_of`, `bar_step_close`) and a several-member moment's shared equity
//! (`broker_equity_shared`). The role's contract and types: `crates/vike-core/src/runtime/strategy_drive.rs`; its
//! backtest path: `crates/vike-core/src/runtime/hot/strategy_drive.rs`.

use super::*;
use crate::runtime::broker::state::MountUniverse;
use crate::runtime::hot::strategy_drive::same_ledger;
use crate::runtime::plans::StepHearer;
use crate::runtime::strategy_drive::{BrokerReads, MountBroker, SeriesBar};

/// How many spare brokers the core keeps ([`CoreCold::spare_brokers`]): one per depth a hook nests at (a bar
/// step's drain delivers an order's `Accepted`, whose hook is lent the next), so a few.
const MAX_SPARE_BROKERS: usize = 4;

/// A [`LiveBroker`] lent to one hook by [`CoreThread::lend_broker`] and taken back by [`CoreThread::park_broker`]:
/// a spare one, its buffers empty with their capacity kept. Derefs to the broker, which the hook and the drain take.
pub(crate) struct LentBroker {
    broker: Box<LiveBrokerState>,
    /// The spare's own empty history, out while the lane's is lent: back at the park, so a spare holds no series'
    /// buffer (a held refcount makes that series' next append copy, `runtime/series.rs`).
    own_bars: BarHistory,
}

impl std::ops::Deref for LentBroker {
    type Target = LiveBrokerState;
    fn deref(&self) -> &LiveBrokerState {
        &self.broker
    }
}

impl std::ops::DerefMut for LentBroker {
    fn deref_mut(&mut self) -> &mut LiveBrokerState {
        &mut self.broker
    }
}

/// A leverage row's two numbers by their bits, so the debug compare of [`CoreThread::lend_broker`] equates two NaNs.
///
/// How often: once per hook a debug build lends a broker (`lend_broker`'s assert); never in a release build.
fn bits((cap, margin): (Option<f64>, Option<f64>)) -> (Option<u64>, Option<u64>) {
    (cap.map(f64::to_bits), margin.map(f64::to_bits))
}

/// A spare broker as it is made: nothing read, nothing buffered. Its history is the one allocation it keeps.
/// (Spelled `Box::new(default)`: `Box::default()` here measured core-msg +0.3 instr/bar over main, this −0.2.)
///
/// How often: once per broker made: a hook broker with no spare to take (`new_hook_broker`) and a slot's step
/// broker after a mount change (`new_mount_broker`).
fn spare_broker() -> Box<LiveBrokerState> {
    Box::new(LiveBrokerState::default())
}

impl<C: ExecutionClient> CoreThread<C> {
    /// **The broker a hook of mount slot `slot` is lent**: the slot's own ([`CoreCold::hook_brokers`], which holds the
    /// slot's leverage row), else one made for it ([`Self::new_hook_broker`]), with `reads` written over its read side
    /// (`LiveBrokerState::lend_reads`, which names every field), so a step builds and drops no broker and its buffers
    /// keep their capacity. Its buffers are empty: [`Self::park_broker`] is the only way back in. A debug build resolves
    /// the leverage row afresh and asserts the broker's equals it (`runtime/plans.rs`).
    ///
    /// How often: once per hook a lane steps over a lent broker (`step_mount_hook_any`): a non-bar lane's hook, a
    /// lifecycle hook, a status or resize tell, a rebalance verb, a sandboxed reply, a step of a strategy that hears
    /// steps; never per bar or quote of a usual run.
    #[inline]
    pub(crate) fn lend_broker(&mut self, slot: usize, reads: BrokerReads) -> LentBroker {
        let mut broker = match self.cold.hook_brokers.get_mut(slot).and_then(Option::take) {
            Some(broker) => broker,
            None => self.new_hook_broker(slot),
        };
        debug_assert_eq!(
            bits(broker.leverage_inputs()),
            bits(self.leverage_row_now(slot)),
            "slot {slot}'s leverage row moved with no writer moving the plan generation"
        );
        let own_bars = broker.lend_reads(reads);
        // the slot's id counter, lent for the hook and taken back at its drain (`drain_broker`, decision 0313)
        broker.ids = self.hot.mount_order_ids.get(slot).copied().unwrap_or_default();
        LentBroker { broker, own_bars }
    }

    /// Mount slot `slot`'s hook broker at its first hook after the plan generation moved, or at a hook nested on a
    /// slot whose broker is out: a spare ([`CoreCold::spare_brokers`]) or a new one, the slot's leverage row written
    /// (resolved now, `runtime/plans.rs`).
    ///
    /// How often: once per slot's first hook after the plan generation moved, and per hook nested on a slot whose
    /// broker is out.
    #[cold]
    #[inline(never)]
    fn new_hook_broker(&mut self, slot: usize) -> Box<LiveBrokerState> {
        let mut broker = self.cold.spare_brokers.pop().unwrap_or_else(spare_broker);
        let (max_leverage, initial_margin_requirement) = self.leverage_row_now(slot);
        broker.set_leverage_inputs(max_leverage, initial_margin_requirement);
        broker.set_universe(self.cold.mount_universes.get(slot).cloned().flatten());
        broker.in_bar_facts = self.books_ask_in_bar_facts();
        broker.rests_reduce_only_while_flat = self.hot.config.rests_reduce_only_while_flat;
        broker
    }

    /// Whether a mount's orders may go to a book that asked for the in-bar facts: any engine of this core in
    /// `CoreCold::in_bar_facts_engines`, not only the slot's own, since a declared leg routes to another account's
    /// engine, resolved per order. What every slot's brokers are made with (`LiveBrokerState::in_bar_facts`); the tell
    /// still goes to an asking book alone (`tell_in_bar_facts`).
    ///
    /// How often: once per broker made (`new_hook_broker`, `new_mount_broker`) and once per strategy wrap
    /// (`note_fills_where_asked`).
    pub(crate) fn books_ask_in_bar_facts(&self) -> bool {
        !self.cold.in_bar_facts_engines.is_empty()
    }

    /// Mount slot `slot`'s symbol universe (`MountUniverse`): its own symbol, then each declared leg's name, with
    /// their handles and their markets' days ([`Self::mount_market_days`]); `None` for a slot past the mounts. `held`,
    /// the one the slot had, is kept while its handles still match, so a rebuild that changed nothing of the slot copies
    /// no name and asks no calendar.
    ///
    /// How often: once per slot per rebuild of the mount numbers (`rebuild_mount_numbers`).
    pub(crate) fn mount_universe(
        &mut self,
        slot: usize,
        held: Option<std::sync::Arc<MountUniverse>>,
    ) -> Option<std::sync::Arc<MountUniverse>> {
        let own = self.cold.mount_vs.get(slot)?.symbol;
        let legs = self.hot.mount_symbols.get(slot).map_or(&[][..], Vec::as_slice);
        let keys = std::iter::once(own).chain(legs.iter().map(|leg| leg.name_key));
        if let Some(held) = held.filter(|u| u.keys.iter().copied().eq(keys.clone())) {
            return Some(held);
        }
        let names = std::iter::once(own.as_str().to_string())
            .chain(legs.iter().map(|leg| leg.name.clone()))
            .collect();
        let universe = MountUniverse::new(names, keys.collect());
        Some(std::sync::Arc::new(universe.in_markets(self.mount_market_days(slot))))
    }

    /// **The trading day each symbol of mount slot `slot`'s universe keeps** (decision 0329): its own symbol's, then
    /// each declared leg's (on its own venue, else the mount's), as `CoreConfig::series_calendar` answers its series
    /// (`vike_catalog::trading_calendar` over its kept row, the rule the backtest's kept rows read), typed once
    /// (`vike_venues::SessionCalendar::market_day_kind`): what `LiveBroker`'s `market_day` answers, so a strategy's
    /// frames are cut by its market's day live as in a backtest. EMPTY (the UTC day) on a core with no hook.
    ///
    /// How often: once per slot universe built anew (`mount_universe`).
    fn mount_market_days(&mut self, slot: usize) -> Vec<vike_model::MarketDayKind> {
        if self.hot.config.series_calendar.is_none() {
            return Vec::new();
        }
        let Some(own) = self.cold.mount_vs.get(slot).copied() else { return Vec::new() };
        let day = vike_marketdata::interval::BarInterval::Time {
            count: 1,
            unit: vike_marketdata::interval::TimeUnit::Day,
        };
        // the calendar is the market's, whatever the interval; the mount's own names the series asked
        let interval = self.mount_interval(slot).unwrap_or(day);
        let legs = self.hot.mount_symbols.get(slot).map_or(&[][..], Vec::as_slice);
        let instruments: Vec<vike_model::InstrumentKey> = std::iter::once(own)
            .chain(legs.iter().map(|leg| vike_model::InstrumentKey {
                venue: leg.venue.unwrap_or(own.venue),
                symbol: leg.symbol_key,
            }))
            .collect();
        let Some(ask) = self.hot.config.series_calendar.as_mut() else { return Vec::new() };
        instruments
            .into_iter()
            .map(|instrument| {
                ask(vike_model::SeriesKey { instrument, interval })
                    .map_or(vike_model::MarketDayKind::Utc, |calendar| calendar.market_day_kind())
            })
            .collect()
    }

    /// Take back a broker [`Self::lend_broker`] lent, after its drain: everything it lent is released (no spare holds a
    /// series' history, a closed-trade ledger, an input set or a status or leg table, whose next write would copy what a
    /// held refcount shares), and every buffer the drain left (a not-yet-priced mount's discarded output) is dropped, as
    /// a fresh broker's was. Kept as mount slot `slot`'s hook broker ([`CoreCold::hook_brokers`]), else (a hook
    /// nested on the slot came back first, or the table is short of the slot) by [`Self::park_hook_broker`].
    ///
    /// How often: once per hook stepped over a lent broker, its `lend_broker`'s pair.
    #[inline]
    pub(crate) fn park_broker(&mut self, slot: usize, lent: LentBroker) {
        let LentBroker { mut broker, own_bars } = lent;
        broker.bars = own_bars;
        broker.closed_trades = None;
        broker.inputs = None;
        broker.trading_status.legs = None;
        broker.leg_values = None;
        broker.positions.clear();
        broker.prices.clear();
        broker.bar_views.clear();
        broker.clear_buffers();
        match self.cold.hook_brokers.get_mut(slot) {
            Some(held @ None) => *held = Some(broker),
            _ => self.park_hook_broker(slot, broker),
        }
    }

    /// [`Self::park_broker`]'s cold end: the slot's first park after the table was emptied grows the table to it;
    /// a broker whose slot already holds one is kept as a spare, up to [`MAX_SPARE_BROKERS`].
    ///
    /// How often: once per slot's first park after the table was emptied, and per park of a nested hook's broker.
    #[cold]
    #[inline(never)]
    fn park_hook_broker(&mut self, slot: usize, broker: Box<LiveBrokerState>) {
        if self.cold.hook_brokers.len() <= slot {
            self.cold.hook_brokers.resize_with(slot + 1, || None);
        }
        if self.cold.hook_brokers[slot].is_none() {
            self.cold.hook_brokers[slot] = Some(broker);
        } else if self.cold.spare_brokers.len() < MAX_SPARE_BROKERS {
            self.cold.spare_brokers.push(broker);
        }
    }

    /// [`Self::ready_mount_broker`]'s rare half: the slot's broker (a new one when it has none) with its copies taken
    /// again when a writer moved them (`refresh_mount_trading`) and the slot's closed-trade ledger when it is another
    /// `Arc` (a new broker, a restore), back in its slot.
    ///
    /// How often: once per slot's first step or delivery, and its first after a writer moved its copies
    /// (`mount_trading_gen`) or its closed-trade ledger.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn refresh_slot_broker(&mut self, slot: usize) {
        let mut mb = match self.hot.mount_brokers.get_mut(slot).and_then(Option::take) {
            Some(mb) => mb,
            None => self.new_mount_broker(slot),
        };
        if mb.trading_seen != Some(self.hot.mount_trading_gen) {
            self.refresh_mount_trading(slot, &mut mb);
        }
        let ledger = &self.hot.mount_closed[slot];
        if !same_ledger(&mb.broker.closed_trades, ledger) {
            mb.broker.closed_trades = ledger.clone();
        }
        if self.hot.mount_brokers.len() <= slot {
            self.hot.mount_brokers.resize_with(slot + 1, || None);
        }
        self.hot.mount_brokers[slot] = Some(mb);
    }

    /// Mount `slot`'s step broker as its first step (or delivery) after a mount change makes it, with the slot's
    /// cold `max_leverage` written (what [`LiveBroker`]'s `leverage_ceiling` judges on a bar step beside the margin it
    /// reads off the step's engine; a delivery writes both) and its bar length (`LiveBrokerState::bar_ms`, what a bar
    /// step's `now()` puts its close at) and its slot (`LiveBrokerState::slot`, the ledger entry a step's position
    /// reads): out of line, as that is once. All are the slot's for the broker's life: every writer of `mount_budget`
    /// and of `mount_bar_ms` (a mount, an unmount) ends in `rebuild_mount_numbers`, which clears the table, and a
    /// broker a drain takes out goes back to its own slot (`park_mount_broker`).
    ///
    /// How often: once per slot's first step or delivery after a mount change.
    #[cold]
    #[inline(never)]
    fn new_mount_broker(&self, slot: usize) -> Box<MountBroker> {
        let mut broker = spare_broker();
        broker.set_leverage_inputs(self.mount_max_leverage(slot), None);
        broker.bar_ms = self.mount_bar_ms(slot);
        broker.slot = slot;
        broker.ids = self.hot.mount_order_ids.get(slot).copied().unwrap_or_default();
        broker.set_universe(self.cold.mount_universes.get(slot).cloned().flatten());
        broker.in_bar_facts = self.books_ask_in_bar_facts();
        broker.rests_reduce_only_while_flat = self.hot.config.rests_reduce_only_while_flat;
        Box::new(MountBroker {
            broker,
            trading_seen: None,
            value_seen: None,
            mark_seen: std::cell::Cell::new(None),
            warmup: None,
            views_at: None,
            view_series: Vec::new(),
        })
    }

    /// [`Self::mount_max_leverage`] while some budget caps a leverage.
    ///
    /// How often: past `RARE_MOUNT_LEVERAGE_CAP` only: once per drain and slot broker made while some budget caps a
    /// leverage; never while none does.
    #[cold]
    #[inline(never)]
    pub(crate) fn mount_max_leverage_stated(&self, slot: usize) -> Option<f64> {
        self.cold.mount_budget.get(slot).and_then(Option::as_ref).and_then(|b| b.max_leverage)
    }

    /// [`Self::ready_mount_broker`]'s copies of the slot's facts, taken again: out of line, as a writer of any of them is
    /// rare.
    ///
    /// How often: once per slot broker taken current after a writer moved its copies (`refresh_slot_broker`).
    #[cold]
    #[inline(never)]
    fn refresh_mount_trading(&self, slot: usize, mb: &mut MountBroker) {
        mb.broker.trading_status = self.cold.mount_trading.get(slot).cloned().unwrap_or_default();
        // ...and the slot's id counter, which a hook's drain, a core-minted refusal or a restore floor may have moved
        mb.broker.ids = self.hot.mount_order_ids.get(slot).copied().unwrap_or_default();
        // ...and the delay label of the mount's own stream, which a new label moved (`note_data_delay`)
        mb.broker.data_delay = self.cold.mount_delays.get(slot).copied().flatten();
        // ...and the grid of the mount's own symbol on its own engine, which only a grid writer moves (`grid_moved`):
        // taken here once, never per step or delivery
        let own = self.mount_symbol(slot);
        let engine = self.engine(self.hot.mount_engine.get(slot).copied().unwrap_or(0));
        let [lot, tick, min_qty, min_notional] = own.map_or([0.0; 4], |own| {
            crate::runtime::broker::slot::grid_limits(&engine.gate.limits, || own)
        });
        mb.broker.set_grid(lot, tick, min_qty, min_notional);
        mb.trading_seen = Some(self.hot.mount_trading_gen);
    }

    /// **A grid writer moved some engine's grid** (an admission's row or statement of a mount's grid, decision 0337; a
    /// release; a mount rebound to another engine): every slot's broker takes its mount's own grid again at its next
    /// step or delivery (`refresh_mount_trading`), the one place a step's broker reads it from. Lot size and price step
    /// change rarely, so no step or delivery reads the engine's grid: a new writer of one (a datahub grid update, a
    /// refresh a reject asks) calls this, or its mounts keep the grid they took.
    ///
    /// How often: once per grid writer (an admission's row or statement of a grid, a release, a mount rebound to
    /// another engine); never on a backtest's bar.
    pub(crate) fn grid_moved(&mut self) {
        self.hot.mount_trading_gen = self.hot.mount_trading_gen.wrapping_add(1);
    }

    /// Whether mount `slot` reads inputs, past [`Self::step_has_extras`]' bit: the cold book read out of line.
    ///
    /// How often: once per step past the inputs bit (`RARE_INPUTS`, `step_has_extras`); never on a core with no
    /// input.
    #[inline(never)]
    pub(in crate::runtime) fn slot_reads_inputs(&self, slot: usize) -> bool {
        self.cold.inputs.slot(slot).is_some()
    }

    /// What a step of mount `slot` lends besides its own figures, written into the slot's step broker (in its slot,
    /// made current by `ready_mount_broker`) before the strategy is called: a DECLARED mount's bar rows and leg values
    /// (`lend_bar_views_in_slot`, when `declared`: its legs' positions and prices are the step's to ask, its lane's
    /// `StepLegQuotes`) and the mount's
    /// INPUTS as of `at`, a tick's time, or, `at_close`, the close of the bar opened at `at`, where a bar step decides
    /// (decision 0271; `inputs_at_close`). A function of its own, asked only for a mount [`Self::step_has_extras`] says
    /// has some, so a plain mount's step holds none of it.
    ///
    /// How often: once per step of a slot that lends extras (a declared mount, a mount that reads inputs); never for
    /// a plain mount's step.
    pub(in crate::runtime) fn lend_step_extras(
        &mut self,
        slot: usize,
        declared: bool,
        at: i64,
        at_close: bool,
    ) {
        if declared {
            self.lend_bar_views_in_slot(slot);
        }
        let inputs =
            if at_close { self.inputs_at_close(slot, at) } else { self.inputs_at(slot, at) };
        let Some(Some(mb)) = self.hot.mount_brokers.get_mut(slot) else { return };
        mb.broker.inputs = inputs;
    }

    /// Drop every slot's step broker (a mount change, `rebuild_mount_numbers`: the next step makes each anew), none with
    /// a buffered row unsaid ([`Self::say_dropped_buffers`]).
    ///
    /// How often: once per mount change (`rebuild_mount_numbers`) and per change of the books that ask for the
    /// in-bar facts.
    pub(crate) fn drop_mount_brokers(&mut self) {
        for (slot, mb) in std::mem::take(&mut self.hot.mount_brokers).into_iter().enumerate() {
            if let Some(mb) = mb
                && !mb.broker.buffers_empty()
            {
                self.say_dropped_buffers(slot, &mb.broker);
            }
        }
    }

    /// **A slot's step broker dropped while a buffer holds a row**, the one door's release net (step A1): said at
    /// `error!` and on the ring, never lost in silence. A broker is dropped where a mount change clears the slots
    /// ([`Self::drop_mount_brokers`]) and where one a hook nested in a drain made gives way (`park_mount_broker`), each
    /// drained before, so a row here is a verb that reached no drain: a buffer written past
    /// `LiveBrokerState::buffer`, or a reader that trusted a field the door did not set.
    ///
    /// How often: never in a sound run; once per step broker dropped holding a buffered row.
    pub(crate) fn say_dropped_buffers(&mut self, slot: usize, b: &LiveBrokerState) {
        let mount = self.hot.mount_ids.get(slot).unwrap_or_default();
        let rows = b.submissions.len()
            + b.modifications.len()
            + b.cancels.len()
            + b.brackets.len()
            + b.order_lists.len()
            + b.combos.len()
            + b.order_emulation_arms.len()
            + usize::from(*b.mass_cancel)
            + b.forecasts.len();
        tracing::error!(
            target: "vike_core::broker",
            mount = %mount,
            slot,
            rows,
            "BUFFERED ORDER DROPPED: a mount's step broker was dropped holding verbs no drain reached"
        );
        self.say_strategy_drive(NoteCoreStrategyDrive::BufferedDropped { slot, mount, rows });
    }

    /// Step (3) of [`Self::moment_steps`] for ONE subscribed mount over `step` ([`SeriesBar`]: the series' id, its
    /// symbol interned, what the position is read by, and its closed history with the bar LAST): its [`LiveBroker`]
    /// over the mount's OWN engine, `on_bar` past warmup, then its orders drained through the one live path. The
    /// history is lent to the strategy by borrow (`StepReads`), never cloned into the broker.
    ///
    /// The mount and its step broker stay IN THEIR SLOTS: the step borrows the slot's mount, its broker and the engine
    /// the strategy reads, three fields of the core, apart, under the slot's hold (`broker/slot.rs`'s `SlotHold`: an
    /// unwind out of the strategy's call empties the slot, decision 0302). A step that buffered nothing is answered in
    /// place; one that buffered something or read an input, and a declared mount's (its tables go back there), is
    /// drained with its broker out of the slot (`drain_step_buffered`).
    ///
    /// ⚠ **What it does on every step is field reads and writes, and what it does rarely is out of its line** (F0,
    /// 2026-12-02): a declared mount's tables and a mount's inputs are lent by [`Self::lend_step_extras`] behind one
    /// read, a new broker or a moved copy is `ready_mount_broker`'s rare half, and after the strategy's call one `bool`
    /// sends any step but a plain quiet one to [`Self::end_bar_step_rare`], which reads the plan again. Every step paid
    /// +4 instructions as the register allocator kept this body's values in registers or on its stack, which edits that
    /// ran no code here decided (plan D's N4′, a field of `CoreThread` added elsewhere). A new per-step read goes in as
    /// a field read; a rare one behind a switch, out of this line.
    ///
    /// The slot's cold facts (its stop, its step plan, whether it lends extras) are read here, from the tables, into
    /// the slot's [`StepHearer`], and the step is [`Self::step_mount_heard`]'s, which a history run calls straight with
    /// the row it keeps (`runtime/hot/dispatch.rs`'s `run_steps`).
    ///
    /// How often: once per hearer a run steps after a step moved the plan generation (`run_steps`); every other bar
    /// step is `step_mount_heard`'s or `step_heard_plain`'s, with the row it holds.
    pub(crate) fn step_mount_on_bar_over<const SHARED: bool>(
        &mut self,
        mount_slot: usize,
        step: &SeriesBar<'_>,
    ) {
        // a bar step held for a mount its not-active policy has since stopped steps nothing (`mount_policy.rs`); an
        // empty slot is never stepped (its callers skip it)
        if self.mount_is_stopped(mount_slot) {
            return;
        }
        // ⚠ THE MOUNT'S OWN ENGINE for everything the STRATEGY reads. The engine the MARKET message
        // belongs to (the venue's default account — marks and the price board are per-exchange
        // facts) is `moment_mark`'s `engine_index`; a mount that named an account reads its position,
        // equity, multiplier and lot size from THAT account's book. Keeping them one index would leave a
        // labelled mount sizing against the default account's position while trading its own — a worse defect than the
        // routing one, and one no order test would catch. It, with the step's other cold facts, is the slot's step
        // plan (`runtime/plans.rs`).
        let plan = self.step_plan(mount_slot);
        let hearer = StepHearer {
            slot: mount_slot,
            stopped: false,
            plan,
            extras: self.step_has_extras(mount_slot, plan.declared),
        };
        self.step_mount_heard::<SHARED>(&hearer, step);
    }

    /// [`Self::step_mount_heard`] for a DECLARED mount's hearer. Cold: out of every other mount's step.
    ///
    /// How often: once per bar step of a declared mount's hearer; never for a single-symbol mount.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn step_declared_heard<const SHARED: bool>(
        &mut self,
        hearer: &StepHearer,
        step: &SeriesBar<'_>,
    ) {
        self.step_mount_heard_as::<true, SHARED>(hearer, step);
    }

    /// [`Self::step_mount_heard_as`]'s status tell, due: at the step's drain time, `hooks.rs`'s `deliver_bar_step`'s
    /// (the core clock, never before the close of `step`'s bar, by the hearer's slot's bar length: a count bar's is
    /// still in place here), so what `on_trading_status` and `on_order_resized` place there is born where the step
    /// decides, as `on_bar`'s orders are (the T2 round-5 re-review's I1). Then whether the tell's policy stopped the
    /// mount or its hook emptied the slot (the step ends there). It takes the step's two references and answers the
    /// stop itself, so the step's line is one test and one call: with
    /// the slot and the open handed in and the stop asked in the line, F0 2026-12-22 read +1.00 instr a quote on both
    /// `tick-core-msg` rows (`dispatch`, which takes the live bar step in line, re-laid out).
    ///
    /// How often: once per bar step with a status tell owed (`RARE_STATUS_TELL`: a status moved or a cut waits).
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn tell_status_at_close(
        &mut self,
        hearer: &StepHearer,
        step: &SeriesBar<'_>,
    ) -> bool {
        let slot = hearer.slot;
        let (_, at) = self.bar_step_close(slot, step.bar.timestamp);
        self.tell_status_if_due(at);
        self.mount_is_stopped(slot) || self.hot.mounts[slot].is_none()
    }

    /// [`Self::step_heard_plain`] at a slot holding a mount whose step broker is not made yet, not current or has not
    /// asked its strategy's warmup: made so (`refresh_slot_broker`, `ready_mount_broker`'s rare half;
    /// [`Self::ask_warmup`]), then the step.
    ///
    /// How often: once per slot's first plain step, and its first after a writer moved its copies.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn step_heard_plain_unready<const LANE: u8>(
        &mut self,
        hearer: &StepHearer,
        symbol: vike_marketdata::Symbol,
        bar: &Bar,
        history: &BarHistory,
        equity: f64,
    ) -> bool {
        self.refresh_slot_broker(hearer.slot);
        self.ask_warmup(hearer.slot);
        self.step_heard_plain::<LANE>(hearer, symbol, bar, history, equity)
    }

    /// Mount slot `slot`'s strategy asked its warmup (`Strategy::warmup`) into the slot's step broker
    /// (`MountBroker::warmup`) when the broker has not asked it yet: a bar step's first ([`Self::step_mount_heard`],
    /// [`Self::step_heard_plain`]), before its strategy call (`bar_step_call!` reads the kept figure), so that line
    /// calls nothing but the strategy's `on_bar`. Under the slot's hold, as the step's own call (`broker/slot.rs`'s
    /// `SlotHold`: a panic in it empties the slot, decision 0302).
    ///
    /// How often: once per step broker, at its first bar step.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn ask_warmup(&mut self, slot: usize) {
        let hold = crate::runtime::broker::slot::SlotHold {
            mount: &mut self.hot.mounts[slot],
            broker: &mut self.hot.mount_brokers[slot],
        };
        if let (Some(mount), Some(mb)) = (hold.mount.as_deref_mut(), hold.broker.as_deref_mut())
            && mb.warmup.is_none()
        {
            mb.warmup = Some(mount.strategy.warmup());
        }
        // the strategy returned: the slot keeps its mount and its broker
        std::mem::forget(hold);
    }

    /// **The core clock's one floor for mount `slot`'s birth at `now`**: never before the CLOSE of the newest bar of the
    /// mount's own series (its open and the slot's bar length), the history its hooks are lent, so a strategy never
    /// acts before what it has seen (the coordinator's ruling on the T2 round-5 re-review's m1). What a lent hook's drain
    /// (`step_mount_hook_any`'s) and an order event's (`deliver_to_slot`'s) are stamped at, asked in the drain's cold
    /// body (`drain_broker_buffered`) so no hook's or delivery's line pays for it (asked in those lines, F0 2026-12-22
    /// read +0.57 instr a bar on `core` and `core-msg`). On the history core a no-op (the stepper stamps each moment's
    /// close before it); at a moment's open (P1) the newest bar is the one before, whose close is that open.
    ///
    /// How often: once per lent hook's or delivery's drain that buffered a verb (`drain_broker`'s `seen`).
    #[cold]
    #[inline(never)]
    pub(crate) fn seen_clock(&self, slot: usize, now: i64) -> i64 {
        let newest = self.mount_series_id(slot).and_then(|id| self.hot.bars.get_index(id));
        match newest.and_then(|(_, series)| series.closed.last()) {
            Some(bar) => now
                .max(vike_marketdata::interval::bar_close(bar.timestamp, self.mount_bar_ms(slot))),
            None => now,
        }
    }

    /// [`Self::core_clock`] for a birth on engine `index`: never before it, nor before the last order this message
    /// lowered on that engine (its `now_ms`, which a bar step's drain moved to the step's close, [`Self::bar_step_clock`]).
    /// What the client pump stamps an OTO child its fill releases with, and journals that fill at: a child is never
    /// born before the parent a bar step placed on its own engine, nor at the open a fire or an `on_fill` lowered at
    /// on another engine or before it (the T2 round-4 re-review's m1).
    ///
    /// How often: once per contingency the core drives (`drive_contingency`) and per birth a live book pump stamps;
    /// never on a usual run's bar.
    pub(crate) fn core_clock_of(&self, index: usize) -> i64 {
        self.core_clock().max(self.engine(index).now_ms)
    }

    /// Mount `slot`'s bar opened at `open`: its close (the slot's bar length, a count bar's still in place) and the
    /// core clock never before it, the time a step decides at. ONE law for `hooks.rs`'s `deliver_bar_step` (its hook's
    /// `now()` and its drain) and [`Self::tell_status_at_close`]. `#[inline]`: a bar step's tell reaches it.
    ///
    /// How often: once per step of a strategy that hears steps (`deliver_bar_step`) and per bar step with a status
    /// tell owed (`tell_status_at_close`).
    #[inline]
    pub(super) fn bar_step_close(&self, slot: usize, open: i64) -> (i64, i64) {
        let close = vike_marketdata::interval::bar_close(open, self.mount_bar_ms(slot));
        (close, self.core_clock().max(close))
    }

    /// [`Self::broker_equity`] while a several-member moment's steps and close fills run and its cache holds no
    /// equity under the key that stands (the engine's cell answers one kept at another clock where the valuation reads
    /// none, `Engine::shared_equity_kept`): kept under that key (`Engine::shared_equity_keep`), valued afresh unless the
    /// valuation reads no clock (`vike_execution::price_board::PriceBoardConfig::reads_clock`) and the last bar step
    /// that buffered was lent an equity whose key stands ([`Self::keep_step_equity`]: a plain moment's one valuation,
    /// which the cache was opened afresh of when the moment stopped being plain). A debug build values it afresh at each
    /// reuse and asserts the bits.
    ///
    /// How often: once per strategy equity asked in a several-member moment whose cache holds none under the
    /// standing key (`broker_equity`'s miss); never on a one-member moment.
    #[inline(never)]
    pub(in crate::runtime) fn broker_equity_shared(&mut self, engine_index: usize) -> f64 {
        let engine = self.engine(engine_index);
        let moment = self.hot.moment_equity_gen;
        if let Some(equity) = engine.shared_equity_kept::<true>(moment) {
            debug_assert_eq!(
                equity.to_bits(),
                engine
                    .sizing_equity(self.seed_of(engine_index), &self.hot.config.price_config)
                    .to_bits(),
                "engine {engine_index}'s strategy equity moved with no counted write: {equity} reused at another \
                 clock"
            );
            return equity;
        }
        let writes = engine.account.valuation_writes();
        let reused = if self.hot.config.price_config.reads_clock() {
            None
        } else {
            match self.hot.step_equity {
                Some((kept, step_key, equity))
                    if kept == engine_index
                        && step_key
                            == (self.hot.plan_gen, writes, self.equity_clock(engine_index)) =>
                {
                    Some(equity)
                }
                _ => None,
            }
        };
        let equity = match reused {
            Some(equity) => {
                debug_assert_eq!(
                    equity.to_bits(),
                    engine
                        .sizing_equity(self.seed_of(engine_index), &self.hot.config.price_config)
                        .to_bits(),
                    "engine {engine_index}'s strategy equity moved with no counted write: {equity} reused at another \
                     clock"
                );
                equity
            }
            None => engine.sizing_equity(self.seed_of(engine_index), &self.hot.config.price_config),
        };
        engine.shared_equity_keep(moment, equity);
        equity
    }
}
