//! The strategy drive: each mount's strategy step, the broker it is lent and what a step reads. The role is this page
//! (its contract, below, its child modules, the types the core's state and both sides name, and its rare code: a
//! hook lane's lent broker, a slot broker's making and refresh, a bar step past a moved plan generation, a step's
//! status tell and warmup ask, the moment's shared equity) and `crates/vike-core/src/runtime/hot/strategy_drive.rs`
//! (the backtest path: a moment's phases, the bar step and a history run's plain step with their strategy call,
//! the end of a step that buffered, the core clock, the kept step equity).
//! ⚠ The rare code stays on this page, not under `runtime/cold/`, while
//! `crates/vike-core/src/runtime/cold/moment.rs`'s `step_released` reads `SeriesBar` through `super::strategy_drive`:
//! a module of this name under `cold/` would take that path's place. `drain_step_buffered` (hot: every step or
//! delivery that buffered) stays here too, while `drain_broker` is visible to this module's children only.
//!
//! Strategy-driving cluster — the bar/tick/feed-status/params dispatch onto the mounted
//! strategies, the [`LiveBroker`] drain, and conditional-order firing — split out of the runtime
//! fold module (behavior byte-identical; the block moved verbatim). `use super::*` re-exports the
//! parent runtime module's full import set + items, so nothing about resolution changes.
//!
//! ⚠ **Every [`LiveBroker`] built in this file takes its `equity` from
//! [`vike_execution::Engine::sizing_equity`], never from `resolved_equity`** — the ceiling
//! `vike_config::Policy::sizing_equity_max` arms, applied at the ONE resolver rather than at each
//! construction site. This is a strategy-facing number: `LiveBroker::order_target_percent` feeds it
//! straight to `vike_model::ContractValue::units_worth`, and `vike-rhai` hands it to a Rhai strategy as
//! `ctx.equity()`, so it is a SPENDING figure and a lower one can only buy less. Unarmed
//! (`None`, every deployment with no `policy.sizing_equity_max` row) it is bit-identical to
//! `resolved_equity`.
//!
//! There is one more strategy-facing equity and it is NOT in this file: the per-fill
//! `AppliedFill::equity_after` that `drive_applied_fills` copies into `ctx.equity` comes off
//! `vike_execution::Engine::fold`, computed from `Engine::resolved_equity` (side-aware since the
//! ruling of 2026-11-15; it read the account slot's mid through `Account::equity_all` before). It is
//! capped at its own site through `Engine::equity_after_fill` (`Engine::sizing_equity` at the engine's own
//! seed and config: the coin-seed cap and the shared `min`), because a grep in this file does not find it,
//! which is how three review rounds on the abandoned predecessor each missed a different consumer.
//! `sizing_equity`'s doc is the enumeration.

// `pub(super)`: `runtime/hot/` and `runtime/cold/` name its `DrainVenue`.
pub(super) mod broker_drain;
// What the strategy drive and the order flow say in the recent-events ring (`drive_notes.rs`'s module doc).
pub(super) mod drive_notes;
mod hooks;
// The order events' root page: the types `runtime/hot/order_events.rs` and `runtime/cold/order_events.rs` both name.
pub(super) mod order_events;
// `pub(super)`: the white-box audience tests (`crates/vike-core/src/runtime/tests/audience.rs`) name
// `Audience`, and they are children of `runtime`, not of this module.
pub(super) mod subscriptions;

use broker_drain::DrainVenue;

use super::broker::state::MountUniverse;
use super::plans::StepHearer;
use super::*;
use crate::runtime::hot::strategy_drive::same_ledger;

/// The owned per-symbol read tables a DECLARED-multi mount's [`LiveBroker`] carries
/// (`Default` = all three empty, which is every single-symbol mount and costs nothing).
#[derive(Default)]
pub(crate) struct DeclaredViews {
    pub(crate) positions: Vec<(vike_marketdata::Symbol, f64)>,
    pub(crate) prices: Vec<(vike_marketdata::Symbol, f64)>,
    /// The [`vike_model::OrderBroker::bars`] table — and, because it is the only one of the three that is
    /// COMPLETE for the declared set, the membership oracle `LiveBrokerState::carries` reads. See
    /// [`CoreThread::push_view`].
    pub(crate) bar_views: Vec<(vike_marketdata::Symbol, BarHistory)>,
    /// [`CoreCold::mount_leg_values`]' row for the mount, lent by `Arc::clone` (no lookup, no
    /// allocation per dispatch).
    pub(crate) leg_values: Option<Arc<[crate::runtime::broker::state::LegFacts]>>,
}

/// **One row of a DECLARED mount's per-symbol tables** ([`CoreThread::declared_views`], the mount's own symbol first, then
/// each declared leg), as the facts stand at a plan generation (`CoreCold::mount_view_rows`, a plan row of
/// `runtime/plans.rs`): the strategy's name of the row, the instrument it reads (its venue and symbol), the engine its
/// position and price are read from ([`CoreThread::leg_engine`]), its index in the mount's rows (its place in
/// `CoreCold::mount_view_series`' row) and whether it is the first row of its name, the one that writes the name's bar,
/// position and price rows (`push_view`'s rule: each table keeps the first row of a name). So a lend resolves no venue,
/// engine or route per row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ViewRow {
    pub(crate) name: vike_marketdata::Symbol,
    pub(crate) symbol: vike_marketdata::Symbol,
    pub(crate) venue: vike_model::Venue,
    pub(crate) engine: usize,
    pub(crate) k: usize,
    pub(crate) first: bool,
}

impl DeclaredViews {
    /// A step broker's own tables, taken out to be written (their capacity kept), leaving it empty ones.
    pub(super) fn take_from(b: &mut LiveBrokerState) -> Self {
        DeclaredViews {
            positions: std::mem::take(&mut b.positions),
            prices: std::mem::take(&mut b.prices),
            bar_views: std::mem::take(&mut b.bar_views),
            leg_values: b.leg_values.take(),
        }
    }

    /// [`Self::take_from`]'s tables put back into `b`.
    pub(super) fn put_into(self, b: &mut LiveBrokerState) {
        b.positions = self.positions;
        b.prices = self.prices;
        b.bar_views = self.bar_views;
        b.leg_values = self.leg_values;
    }
}

/// **A bar step's strategy equity, valued when the strategy asks** ([`crate::runtime::broker::slot::StepQuotes::equity`]):
/// the step's engine at its seed and the core's price config, [`vike_execution::Engine::sizing_equity`], what
/// [`CoreThread::broker_equity`] values (its moment cache answers the same bits, a debug build asserts), kept for the call
/// once asked. Most steps ask none: a step that buffers something has its drain value it then
/// (`drain_opening`'s `keep_step_equity`), before anything folds.
pub(crate) struct StepEquity<'a, C: ExecutionClient> {
    pub(crate) engine: &'a Engine<C>,
    pub(crate) seed: f64,
    pub(crate) config: &'a PriceBoardConfig,
    pub(crate) kept: std::cell::Cell<Option<f64>>,
}

impl<'a, C: ExecutionClient> StepEquity<'a, C> {
    pub(crate) fn of(engine: &'a Engine<C>, seed: f64, config: &'a PriceBoardConfig) -> Self {
        StepEquity { engine, seed, config, kept: std::cell::Cell::new(None) }
    }

    fn value(&self) -> f64 {
        if let Some(equity) = self.kept.get() {
            return equity;
        }
        let equity = self.engine.sizing_equity(self.seed, self.config);
        self.kept.set(Some(equity));
        equity
    }
}

/// [`CoreThread::step_heard_plain`]'s lane: the step's own strategy equity, valued when its strategy asks
/// ([`StepEquity`]: a core of several engines' moment).
pub(crate) const PLAIN_ASKED: u8 = 0;
/// [`CoreThread::step_heard_plain`]'s lane: the moment's one strategy equity, valued before its steps and written into
/// each broker (a plain moment on an account that holds no position, whose valuation walks nothing).
pub(crate) const PLAIN_WRITTEN: u8 = 1;
/// [`CoreThread::step_heard_plain`]'s lane: the moment's one strategy equity, valued at its first ask and kept by the
/// engine for the moment (`Engine::moment_equity`: a plain moment on an account that holds positions, and a one-series
/// run's plain step, whose strategy most often asks none).
pub(crate) const PLAIN_MOMENT: u8 = 2;

/// **A plain moment's strategy equity, one for the moment's steps** (`CoreThread::fold_run_moment_plain`): the engine
/// values it at the moment's first ask and keeps it (`Engine::moment_equity`, the core forgets it as the moment's steps
/// begin), so a moment whose strategies ask none values nothing, and one whose strategies ask values once. The step
/// lends the engine itself as its quotes: no per-step value is built.
impl<C: ExecutionClient> crate::runtime::broker::slot::StepQuotes for Engine<C> {
    fn equity(&self) -> f64 {
        self.moment_equity()
    }

    fn asked_equity(&self) -> Option<f64> {
        self.moment_equity_asked()
    }

    fn position(&self, _name: vike_marketdata::Symbol) -> Option<f64> {
        None
    }

    fn price(&self, _name: vike_marketdata::Symbol) -> Option<f64> {
        None
    }
}

impl<C: ExecutionClient> crate::runtime::broker::slot::StepQuotes for StepEquity<'_, C> {
    fn equity(&self) -> f64 {
        self.value()
    }

    fn asked_equity(&self) -> Option<f64> {
        self.kept.get()
    }

    fn position(&self, _name: vike_marketdata::Symbol) -> Option<f64> {
        None
    }

    fn price(&self, _name: vike_marketdata::Symbol) -> Option<f64> {
        None
    }
}

/// A declared mount's quotes on a step or a delivery ([`crate::runtime::broker::slot::StepQuotes`]): its equity, its
/// rows ([`ViewRow`]) and the engines and price config their two reads take, borrowed for the strategy's call beside
/// the slot's mount and broker; `skip` the name given no position or price row (a fill's own, `push_view`'s rule).
pub(crate) struct StepLegQuotes<'a, C: ExecutionClient> {
    pub(crate) equity: StepEquity<'a, C>,
    pub(crate) rows: &'a [ViewRow],
    pub(crate) primary: &'a Engine<C>,
    pub(crate) extras: &'a [(f64, Engine<C>)],
    pub(crate) config: &'a PriceBoardConfig,
    pub(crate) skip: Option<vike_marketdata::Symbol>,
}

impl<C: ExecutionClient> StepLegQuotes<'_, C> {
    /// The position row named `name` and its engine (`push_view`'s first row of the name; none for `skip`).
    fn row(&self, name: vike_marketdata::Symbol) -> Option<(&ViewRow, &Engine<C>)> {
        if self.skip == Some(name) {
            return None;
        }
        let row = self.rows.iter().find(|r| r.first && r.name == name)?;
        let engine = if row.engine == 0 { self.primary } else { &self.extras[row.engine - 1].1 };
        Some((row, engine))
    }
}

impl<C: ExecutionClient> crate::runtime::broker::slot::StepQuotes for StepLegQuotes<'_, C> {
    fn equity(&self) -> f64 {
        self.equity.value()
    }

    fn asked_equity(&self) -> Option<f64> {
        self.equity.kept.get()
    }

    fn position(&self, name: vike_marketdata::Symbol) -> Option<f64> {
        let (row, engine) = self.row(name)?;
        Some(engine.position_size_of_key(row.symbol, vike_model::events::PositionSide::Both))
    }

    fn price(&self, name: vike_marketdata::Symbol) -> Option<f64> {
        let (row, engine) = self.row(name)?;
        let position =
            engine.position_size_of_key(row.symbol, vike_model::events::PositionSide::Both);
        let key = vike_model::InstrumentKey { venue: row.venue, symbol: row.symbol };
        engine.resolved_position_price(key, position, self.config)
    }
}

/// How many spare brokers the core keeps ([`CoreCold::spare_brokers`]): one per depth a hook nests at (a bar
/// step's drain delivers an order's `Accepted`, whose hook is lent the next), so a few.
const MAX_SPARE_BROKERS: usize = 4;

/// The READ side of one hook's [`LiveBroker`], as a lane computes it: every field but the hook's own buffers. A
/// literal at each lane, so none can leave a field out; [`CoreThread::lend_broker`] writes it into a spare broker.
pub(crate) struct BrokerReads {
    pub(crate) position: f64,
    pub(crate) average_price: f64,
    pub(crate) price: f64,
    pub(crate) equity: f64,
    pub(crate) bars: BarHistory,
    pub(crate) index: usize,
    pub(crate) now: i64,
    pub(crate) contract_value: vike_model::ContractValue,
    pub(crate) quote_rate: f64,
    pub(crate) lot_size: f64,
    pub(crate) tick_size: f64,
    pub(crate) min_qty: f64,
    pub(crate) min_notional: f64,
    pub(crate) views: DeclaredViews,
    pub(crate) trading_status: crate::runtime::broker::state::MountTradingStatus,
    pub(crate) data_delay: Option<vike_model::StreamDelay>,
    pub(crate) inputs: Option<InputsAt>,
    pub(crate) closed_trades: Option<Arc<vike_trade_ledger::TradeClosedLedger>>,
}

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

/// One mount slot's own step broker ([`CoreHot::mount_brokers`]), kept across the slot's steps, a bar's
/// (`step_mount_on_bar_over`) and a tick's (`step_mount_on_tick`) alike: a step writes
/// only what moves per step (price, equity, index, time and the inputs) and takes the slow reads again only when they
/// moved (`CoreThread::ready_mount_broker`: the status, the id counter, the delay label and the mount's own grid by
/// `trading_seen`; a delivery: the contract value by `value_seen`; the closed-trade ledger is lent again by each writer
/// of it, so a parked broker always lends its slot's, `MountBroker::lend_ledger`); its engine reads and the series'
/// history are answered on demand (`StepReads`), and a debug build's step writes the engine reads too.
/// It stays IN ITS SLOT: a step and a delivery borrow it there with the slot's mount (`step_mount_on_bar_over`,
/// `step_mount_on_tick`, `deliver_to_slot`, under the slot's hold, `broker/slot.rs`'s `SlotHold`); only the drain of
/// a hook that buffered something takes it out, and parks it back after (`drain_step_buffered`).
pub(crate) struct MountBroker {
    pub(in crate::runtime) broker: Box<LiveBrokerState>,
    /// [`CoreHot::mount_trading_gen`] when the slot's copies were taken (the trading status, the id counter, the
    /// delay label and the mount's own grid, `refresh_mount_trading`), `None` before the first.
    pub(in crate::runtime) trading_seen: Option<u64>,
    /// The engine account's `Account::values_epoch` and the step's symbol when the contract value was read, `None`
    /// before the first: the value is read again only when either moved.
    pub(in crate::runtime) value_seen: Option<(u64, vike_marketdata::Symbol)>,
    /// Where the step's symbol's position sits in its account (`PositionAt`), `None` before the first; a delivery
    /// leaves it, since a fill moves no key's index: a bar step reads the entry at that index (checked by its key)
    /// instead of looking the key up.
    pub(in crate::runtime) position_seen: std::cell::Cell<
        Option<(vike_marketdata::Symbol, crate::runtime::broker::slot::PositionAt)>,
    >,
    /// Where the account mark of the last key a delivery priced sits (the board cell and the account slot's entry),
    /// `None` before the first: its orders' events and fills read the mark there while it stands, when their hook asks
    /// its price (`vike_execution::Engine::account_mark_kept`, `DeliveryQuotes`, [`CoreThread::mount_account_mark`]).
    pub(in crate::runtime) mark_seen:
        std::cell::Cell<Option<vike_execution::price_board::AccountMarkSlots>>,
    /// The mount's `Strategy::warmup`, asked at its first step and kept, `None` before it (a bar step asks it before
    /// its strategy call, out of the step's line, `CoreThread::ask_warmup`): a strategy's warmup is
    /// fixed for its run, as the simulator reads it once (`vike-simulator`'s `construct.rs`), and a mount change
    /// makes the slot a new broker (`rebuild_mount_numbers` clears the table). A tick step reads the same kept figure
    /// (the owner's «warmup тики да», 2026-11-30).
    pub(in crate::runtime) warmup: Option<usize>,
    /// The plan generation and the series count when a history run that keeps a declared slot's bar rows last kept or
    /// wrote them (`CoreCold::keep_bar_views`), and each row's series (`CoreCold::mount_view_series`), in the rows'
    /// order: while both stand, the rows are the slot's and only follow their series
    /// (`CoreThread::keep_bar_views_in_slot`). `None` and empty before the first, and for a slot a row of whose has no
    /// series.
    pub(in crate::runtime) views_at: Option<(u64, usize)>,
    pub(in crate::runtime) view_series: Vec<usize>,
}

impl MountBroker {
    /// Let go of the closed-trade ledger the parked broker lends, before the ledger is written in place
    /// (`CoreThread::book_closed_trade`), which lends it again as written ([`Self::lend_ledger`]).
    pub(crate) fn release_ledger(&mut self) {
        // taken out, then dropped: `lend_ledger`'s reason
        drop(self.broker.closed_trades.take());
    }

    /// Lend `ledger`, the slot's closed-trade ledger (`CoreHot::mount_closed`) as a writer just left it: a booking
    /// (`CoreThread::book_closed_trade`), or the slot's as it stands when a broker a drain took out of its slot comes
    /// back to it (`park_mount_broker`: a fill booked meanwhile replaced it). So a parked broker always lends its
    /// slot's ledger and a step asks none (`ready_mount_broker`); a restore of the ledger moves
    /// `CoreHot::mount_trading_gen` instead (`CoreThread::restore_closed_trades`).
    pub(crate) fn lend_ledger(
        &mut self,
        ledger: Option<Arc<vike_trade_ledger::TradeClosedLedger>>,
    ) {
        // The new ledger is written first and the old one dropped as a local, so the drop's rare end
        // (`Arc::drop_slow`) is handed no slot and has nothing to clean up behind it. A plain `slot = ledger` left both
        // to what the compiler knew of that function, which hangs on the codegen unit it shares with this one (a
        // regroup cost a booking 1 instruction a fill); this form runs 3 to 4 a fill under it (F0 2026-12-25).
        drop(std::mem::replace(&mut self.broker.closed_trades, ledger));
    }
}

/// A leverage row's two numbers by their bits, so the debug compare of [`CoreThread::lend_broker`] equates two NaNs.
fn bits((cap, margin): (Option<f64>, Option<f64>)) -> (Option<u64>, Option<u64>) {
    (cap.map(f64::to_bits), margin.map(f64::to_bits))
}

/// Series `id`'s closed `bar`, the last of its `history`, and its `symbol`: what a bar step reads of the series
/// (`CoreThread::step_mount_on_bar_over`). Its callers write it once per series and lend it to each hearer's step, so a
/// step keeps one address for the four across its strategy's call, not four values to keep in registers or on its
/// stack (where they lived was the register allocator's choice, which code elsewhere in the binary moved: +4
/// instructions a step, F0 2026-12-02).
pub(crate) struct SeriesBar<'a> {
    pub(crate) id: usize,
    pub(crate) symbol: vike_marketdata::Symbol,
    pub(crate) bar: &'a Bar,
    pub(crate) history: &'a BarHistory,
}

/// A spare broker as it is made: nothing read, nothing buffered. Its history is the one allocation it keeps.
/// (Spelled `Box::new(default)`: `Box::default()` here measured core-msg +0.3 instr/bar over main, this −0.2.)
fn spare_broker() -> Box<LiveBrokerState> {
    Box::new(LiveBrokerState::default())
}

impl<C: ExecutionClient> CoreThread<C> {
    /// **The broker a hook of mount slot `slot` is lent**: the slot's own ([`CoreCold::hook_brokers`], which holds the
    /// slot's leverage row), else one made for it ([`Self::new_hook_broker`]), with `reads` written over its read side
    /// (`LiveBrokerState::lend_reads`, which names every field), so a step builds and drops no broker and its buffers
    /// keep their capacity. Its buffers are empty: [`Self::park_broker`] is the only way back in. A debug build resolves
    /// the leverage row afresh and asserts the broker's equals it (`runtime/plans.rs`).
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
    /// (resolved now, `runtime/plans.rs`). Cold.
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
    /// still goes to an asking book alone (`tell_in_bar_facts`). Cold: asked where a broker is made, and where the
    /// strategies are wrapped to note their fills (`CoreThread::note_fills_where_asked`).
    pub(crate) fn books_ask_in_bar_facts(&self) -> bool {
        !self.cold.in_bar_facts_engines.is_empty()
    }

    /// Mount slot `slot`'s symbol universe (`MountUniverse`): its own symbol, then each declared leg's name, with
    /// their handles and their markets' days ([`Self::mount_market_days`]); `None` for a slot past the mounts. `held`,
    /// the one the slot had, is kept while its handles still match, so a rebuild that changed nothing of the slot copies
    /// no name and asks no calendar. Cold: [`Self::rebuild_mount_numbers`] builds the table of them.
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
    /// frames are cut by its market's day live as in a backtest. EMPTY (the UTC day) on a core with no hook. Cold: asked
    /// only when a slot's universe is built anew.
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
    #[cold]
    #[inline(never)]
    pub(super) fn refresh_slot_broker(&mut self, slot: usize) {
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
    /// step's `now()` puts its close at): out of line, as that is once. Both are the slot's for the broker's life:
    /// every writer of `mount_budget` and of `mount_bar_ms` (a mount, an unmount) ends in `rebuild_mount_numbers`,
    /// which clears the table.
    #[cold]
    #[inline(never)]
    fn new_mount_broker(&self, slot: usize) -> Box<MountBroker> {
        let mut broker = spare_broker();
        broker.set_leverage_inputs(self.mount_max_leverage(slot), None);
        broker.bar_ms = self.mount_bar_ms(slot);
        broker.ids = self.hot.mount_order_ids.get(slot).copied().unwrap_or_default();
        broker.set_universe(self.cold.mount_universes.get(slot).cloned().flatten());
        broker.in_bar_facts = self.books_ask_in_bar_facts();
        broker.rests_reduce_only_while_flat = self.hot.config.rests_reduce_only_while_flat;
        Box::new(MountBroker {
            broker,
            trading_seen: None,
            value_seen: None,
            position_seen: std::cell::Cell::new(None),
            mark_seen: std::cell::Cell::new(None),
            warmup: None,
            views_at: None,
            view_series: Vec::new(),
        })
    }

    /// [`Self::mount_max_leverage`] while some budget caps a leverage.
    #[cold]
    #[inline(never)]
    pub(crate) fn mount_max_leverage_stated(&self, slot: usize) -> Option<f64> {
        self.cold.mount_budget.get(slot).and_then(Option::as_ref).and_then(|b| b.max_leverage)
    }

    /// [`Self::ready_mount_broker`]'s copies of the slot's facts, taken again: out of line, as a writer of any of them is
    /// rare.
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
    pub(crate) fn grid_moved(&mut self) {
        self.hot.mount_trading_gen = self.hot.mount_trading_gen.wrapping_add(1);
    }

    /// Whether mount `slot` reads inputs, past [`Self::step_has_extras`]' bit: the cold book read out of line.
    #[inline(never)]
    pub(super) fn slot_reads_inputs(&self, slot: usize) -> bool {
        self.cold.inputs.slot(slot).is_some()
    }

    /// What a step of mount `slot` lends besides its own figures, written into the slot's step broker (in its slot,
    /// made current by `ready_mount_broker`) before the strategy is called: a DECLARED mount's bar rows and leg values
    /// (`lend_bar_views_in_slot`, when `declared`: its legs' positions and prices are the step's to ask, its lane's
    /// `StepLegQuotes`) and the mount's
    /// INPUTS as of `at`, a tick's time, or, `at_close`, the close of the bar opened at `at`, where a bar step decides
    /// (decision 0271; `inputs_at_close`). A function of its own, asked only for a mount [`Self::step_has_extras`] says
    /// has some, so a plain mount's step holds none of it.
    pub(super) fn lend_step_extras(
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
    /// the row it keeps (`runtime/dispatch.rs`'s `run_steps`).
    pub(crate) fn step_mount_on_bar_over(&mut self, mount_slot: usize, step: &SeriesBar<'_>) {
        // a bar step held for a mount its not-active policy has since stopped steps nothing (`mount_policy.rs`); an
        // empty slot is never stepped (its callers skip it)
        if self.mount_is_stopped(mount_slot) {
            return;
        }
        // ⚠ THE MOUNT'S OWN ENGINE for everything the STRATEGY reads. The engine the MARKET message
        // belongs to (the venue's default account — marks and the price board are per-exchange
        // facts) is `moment_mark`'s `engine_index`; a mount that named an account reads its position,
        // equity, multiplier and lot size from THAT account's book. The two were one index until a
        // mount could name an account, and keeping them one would have left a labelled mount sizing
        // against the default account's position while trading its own — a worse defect than the
        // routing one, and one no order test would catch. It, with the step's other cold facts, is the slot's step
        // plan (`runtime/plans.rs`).
        let plan = self.step_plan(mount_slot);
        let hearer = StepHearer {
            slot: mount_slot,
            stopped: false,
            plan,
            extras: self.step_has_extras(mount_slot, plan.declared),
        };
        self.step_mount_heard(&hearer, step);
    }

    /// [`Self::step_mount_heard`] for a DECLARED mount's hearer. Cold: out of every other mount's step.
    #[cold]
    #[inline(never)]
    pub(super) fn step_declared_heard(&mut self, hearer: &StepHearer, step: &SeriesBar<'_>) {
        self.step_mount_heard_as::<true>(hearer, step);
    }

    /// [`Self::step_mount_heard_as`]'s status tell, due: at the step's drain time, `hooks.rs`'s `deliver_bar_step`'s
    /// (the core clock, never before the close of `step`'s bar, by the hearer's slot's bar length: a count bar's is
    /// still in place here), so what `on_trading_status` and `on_order_resized` place there is born where the step
    /// decides, as `on_bar`'s orders are (the T2 round-5 re-review's I1). Then whether the tell's policy stopped the
    /// mount or its hook emptied the slot (the step ends there). Cold: only when a status moved or a cut waits. It
    /// takes the step's two references and answers the stop itself, so the step's line is one test and one call: with
    /// the slot and the open handed in and the stop asked in the line, F0 2026-12-22 read +1.00 instr a quote on both
    /// `tick-core-msg` rows (`dispatch`, which takes the live bar step in line, re-laid out).
    #[cold]
    #[inline(never)]
    pub(super) fn tell_status_at_close(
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
    /// [`Self::ask_warmup`]), then the step. Cold: a slot's first step, and its first after a writer moved its copies
    /// (`mount_trading_gen`).
    #[cold]
    #[inline(never)]
    pub(super) fn step_heard_plain_unready<const LANE: u8>(
        &mut self,
        hearer: &StepHearer,
        step: &SeriesBar<'_>,
        equity: f64,
    ) -> bool {
        self.refresh_slot_broker(hearer.slot);
        self.ask_warmup(hearer.slot);
        self.step_heard_plain::<LANE>(hearer, step, equity)
    }

    /// Mount slot `slot`'s strategy asked its warmup (`Strategy::warmup`) into the slot's step broker
    /// (`MountBroker::warmup`) when the broker has not asked it yet: a bar step's first ([`Self::step_mount_heard`],
    /// [`Self::step_heard_plain`]), before its strategy call (`bar_step_call!` reads the kept figure), so that line
    /// calls nothing but the strategy's `on_bar`. Under the slot's hold, as the step's own call (`broker/slot.rs`'s
    /// `SlotHold`: a panic in it empties the slot, decision 0302). Cold: once per broker.
    #[cold]
    #[inline(never)]
    pub(super) fn ask_warmup(&mut self, slot: usize) {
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
    /// close before it); at a moment's open (P1) the newest bar is the one before, whose close is that open. Cold: only
    /// such a drain that buffered a verb asks it.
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
    pub(crate) fn core_clock_of(&self, index: usize) -> i64 {
        self.core_clock().max(self.engine(index).now_ms)
    }

    /// Mount `slot`'s bar opened at `open`: its close (the slot's bar length, a count bar's still in place) and the
    /// core clock never before it, the time a step decides at. ONE law for `hooks.rs`'s `deliver_bar_step` (its hook's
    /// `now()` and its drain) and [`Self::tell_status_at_close`]. `#[inline]`: a bar step's tell reaches it.
    #[inline]
    fn bar_step_close(&self, slot: usize, open: i64) -> (i64, i64) {
        let close = vike_marketdata::interval::bar_close(open, self.mount_bar_ms(slot));
        (close, self.core_clock().max(close))
    }

    /// The drain of a step that buffered a verb or a forecast or read an input (a bar step's,
    /// [`Self::step_mount_on_bar_over`], or a tick step's, `step_mount_on_tick`), `mb` its broker, out of the slot: a
    /// bar step's forecasts journaled at the CLOSE of series `bar_series`' bar, where it decided, then its orders
    /// drained on `venue` through the one live path (`drain_broker`), then the broker parked back
    /// (`park_mount_broker`: the inputs and a declared mount's tables let go, anything the drain left dropped) before
    /// the close's fills. Cold: a step that placed nothing never comes here.
    ///
    /// **A bar step's drain runs at the step's clock** (T2, the coordinator's ruling of 2026-12-22): its callers
    /// (`end_plain_step_rare`, `end_bar_step_rare`) hand it the core's clock ([`Self::core_clock`], the reading
    /// stamped once per message, which no order lowered earlier in the moment moves), which is the bar's CLOSE, where
    /// its strategy decided (`LiveBroker::now`): on the history core by construction (the stepper stamps each
    /// moment's close before its steps, `CoreStepper::fold_run_plain`), on the live core the reading taken when the
    /// close was heard, never before the close ([`Self::bar_step_clock`]). So its orders are born, judged and lowered
    /// when they were decided, with no per-order arithmetic: a `day` order placed on a UTC day's last bar lives the
    /// next day, and a daily bar's lives the day after its bar, a stop fired at its open or not. The live clock is
    /// never set back to the close: its other readers want the wall (a mark's freshness, a moment's deadline, the
    /// order watchdog, a timer). A tick step keeps its tick's time and an `on_fill` its fill's; an order event's
    /// delivery is floored at the close of the newest bar its mount was lent ([`Self::seen_clock`]).
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn drain_step_buffered(
        &mut self,
        mount_slot: usize,
        mut mb: Box<MountBroker>,
        venue: DrainVenue,
        bar_series: Option<usize>,
        symbol: vike_marketdata::Symbol,
        now: i64,
        declared: bool,
    ) {
        // (the series' words are read only for a step that published one)
        if !mb.broker.forecasts.is_empty()
            && let Some(id) = bar_series
            && let Some(key) = self.hot.bars.get_index(id).map(|(k, _)| k.instrument)
        {
            self.journal_bar_forecasts(mount_slot, key.venue, key.symbol, &mut mb.broker);
        }
        let quiet = self.drain_broker(&mut mb.broker, venue, symbol, now, mount_slot);
        self.park_mount_broker(mount_slot, mb, declared, quiet);
    }

    /// **The strategy equity a hook's broker is lent** (`LiveBroker::equity`) for engine `engine_index`:
    /// [`vike_execution::Engine::sizing_equity`] at its seed and price config, the one formula. While a moment's
    /// strategies step and its close fills fold ([`CoreHot::moment_equity_on`]) it is computed ONCE per account
    /// and reused while its key stands: the account's `vike_execution::Account::valuation_writes` (every write that
    /// can move it) and the engine's `now_ms` (the price board's freshness reads it, and a drain moves it). So a
    /// moment's N steps value the account's positions once, not N times, and a fill, a commission or a moved clock between
    /// two steps is valued again, a moved clock only under a price config whose freshness windows read it (the cold
    /// path, [`Self::broker_equity_shared`]). ⚠ A debug build values it afresh at every reuse and asserts the bits are
    /// equal: a write the count misses fails there. Everywhere else (a one-member moment's steps among them: one step
    /// has nothing to share) it is valued afresh, as before.
    ///
    /// `inline(always)`: that read, and the cache's answer under a standing key, stay in line in every step; only a
    /// valuation the cache keeps is a call (F0 2026-12-08: folio 10 full -127/step, folio 100 full -2050/step, #3977).
    #[inline(always)]
    pub(crate) fn broker_equity(&mut self, engine_index: usize) -> f64 {
        if self.hot.moment_equity_on {
            // the moment cache's answer under a standing key, in line; a fresh valuation out of line
            let engine = self.engine(engine_index);
            let key = (engine.account.valuation_writes(), engine.now_ms);
            if let Some(&Some((writes, now, equity))) = self.hot.moment_equity.get(engine_index)
                && (writes, now) == key
            {
                debug_assert_eq!(
                    equity.to_bits(),
                    self.engine(engine_index)
                        .sizing_equity(self.seed_of(engine_index), &self.hot.config.price_config)
                        .to_bits(),
                    "engine {engine_index}'s strategy equity moved with no counted write: {equity} reused"
                );
                return equity;
            }
            self.broker_equity_shared(engine_index)
        } else {
            self.engine(engine_index)
                .sizing_equity(self.seed_of(engine_index), &self.hot.config.price_config)
        }
    }

    /// [`Self::broker_equity`] while a several-member moment's steps and close fills run and its cache holds no
    /// equity under the key that stands: kept under that key, valued afresh unless the valuation reads no clock
    /// (`vike_execution::price_board::PriceBoardConfig::reads_clock`) and this moment already valued the same account
    /// writes at another clock: its cache's entry (a step's order stamped the engine with its step's time, which moves
    /// the key's clock and nothing the valuation reads), else the equity the last bar step that buffered was lent
    /// while its key stands ([`Self::keep_step_equity`]: a plain moment's one valuation, which the cache was cleared of
    /// when the moment stopped being plain). A debug build values it afresh at each reuse and asserts the bits.
    #[inline(never)]
    fn broker_equity_shared(&mut self, engine_index: usize) -> f64 {
        let engine = self.engine(engine_index);
        let key = (engine.account.valuation_writes(), engine.now_ms);
        let reused = if self.hot.config.price_config.reads_clock() {
            None
        } else {
            match (self.hot.moment_equity.get(engine_index), self.hot.step_equity) {
                (Some(&Some((writes, _, equity))), _) if writes == key.0 => Some(equity),
                (_, Some((kept, step_key, equity)))
                    if kept == engine_index
                        && step_key
                            == (self.hot.plan_gen, key.0, self.equity_clock(engine_index)) =>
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
        if self.hot.moment_equity.len() <= engine_index {
            self.hot.moment_equity.resize(engine_index + 1, None);
        }
        self.hot.moment_equity[engine_index] = Some((key.0, key.1, equity));
        equity
    }
}
