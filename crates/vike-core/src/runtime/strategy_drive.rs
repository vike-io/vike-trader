//! HOT: runs on every bar of a usual run (each mount's hook); kept whole: no split without an F0.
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

mod broker_drain;
mod conditionals;
// What the strategy drive and the order flow say in the recent-events ring (`drive_notes.rs`'s module doc).
pub(super) mod drive_notes;
mod hooks;
mod order_events;
// The drain's trading-status gate (decision 0305): a strategy's verb refused by the one predicate before the mint.
mod status_gate;
// `pub(super)`: the white-box audience tests (`crates/vike-core/src/runtime/tests/audience.rs`) name
// `Audience`, and they are children of `runtime`, not of this module.
pub(super) mod subscriptions;
mod views;

use broker_drain::DrainVenue;
use subscriptions::Audience;

use super::broker::state::MountUniverse;
use super::plans::StepHearer;
use super::*;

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
    fn take_from(b: &mut LiveBrokerState) -> Self {
        DeclaredViews {
            positions: std::mem::take(&mut b.positions),
            prices: std::mem::take(&mut b.prices),
            bar_views: std::mem::take(&mut b.bar_views),
            leg_values: b.leg_values.take(),
        }
    }

    /// [`Self::take_from`]'s tables put back into `b`.
    fn put_into(self, b: &mut LiveBrokerState) {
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
    broker: Box<LiveBrokerState>,
    /// [`CoreHot::mount_trading_gen`] when the slot's copies were taken (the trading status, the id counter, the
    /// delay label and the mount's own grid, `refresh_mount_trading`), `None` before the first.
    trading_seen: Option<u64>,
    /// The engine account's `Account::values_epoch` and the step's symbol when the contract value was read, `None`
    /// before the first: the value is read again only when either moved.
    value_seen: Option<(u64, vike_marketdata::Symbol)>,
    /// Where the step's symbol's position sits in its account (`PositionAt`), `None` before the first; a delivery
    /// leaves it, since a fill moves no key's index: a bar step reads the entry at that index (checked by its key)
    /// instead of looking the key up.
    position_seen: std::cell::Cell<
        Option<(vike_marketdata::Symbol, crate::runtime::broker::slot::PositionAt)>,
    >,
    /// Where the account mark of the last key a delivery priced sits (the board cell and the account slot's entry),
    /// `None` before the first: its orders' events and fills read the mark there while it stands
    /// (`vike_execution::Engine::account_mark_kept`, [`CoreThread::mount_account_mark`]).
    mark_seen: std::cell::Cell<Option<vike_execution::price_board::AccountMarkSlots>>,
    /// The mount's `Strategy::warmup`, asked at its first step and kept, `None` before it (a bar step asks it before
    /// its strategy call, out of the step's line, `CoreThread::ask_warmup`): a strategy's warmup is
    /// fixed for its run, as the simulator reads it once (`vike-simulator`'s `construct.rs`), and a mount change
    /// makes the slot a new broker (`rebuild_mount_numbers` clears the table). A tick step reads the same kept figure
    /// (the owner's «warmup тики да», 2026-11-30).
    warmup: Option<usize>,
    /// The plan generation and the series count when a history run that keeps a declared slot's bar rows last kept or
    /// wrote them (`CoreCold::keep_bar_views`), and each row's series (`CoreCold::mount_view_series`), in the rows'
    /// order: while both stand, the rows are the slot's and only follow their series
    /// (`CoreThread::keep_bar_views_in_slot`). `None` and empty before the first, and for a slot a row of whose has no
    /// series.
    views_at: Option<(u64, usize)>,
    view_series: Vec<usize>,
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

/// Drop what a hook buffered and its drain left (a not-yet-priced mount's discarded output, the rows a drain does not
/// take, `park_mount_broker`) and clear the broker's field (`LiveBrokerState::clear_buffers`): out of line, as a quiet
/// step never comes here. How often: once a hook that buffered something its drain left; no `#[cold]`, which cost
/// every trading row about one instruction an order (F0 2026-12-24).
#[inline(never)]
fn drop_buffered(b: &mut LiveBrokerState) {
    b.clear_buffers();
}

/// A leverage row's two numbers by their bits, so the debug compare of [`CoreThread::lend_broker`] equates two NaNs.
fn bits((cap, margin): (Option<f64>, Option<f64>)) -> (Option<u64>, Option<u64>) {
    (cap.map(f64::to_bits), margin.map(f64::to_bits))
}

/// Whether a slot broker's closed-trade ledger `held` is the slot's ledger `now` (one `Arc`, or none on both).
fn same_ledger(
    held: &Option<Arc<vike_trade_ledger::TradeClosedLedger>>,
    now: &Option<Arc<vike_trade_ledger::TradeClosedLedger>>,
) -> bool {
    match (held, now) {
        (Some(held), Some(now)) => Arc::ptr_eq(held, now),
        (None, None) => true,
        _ => false,
    }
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

/// **A bar step's strategy call**, ONE text for the two step bodies, [`CoreThread::step_mount_heard`] and a history
/// run's plain step ([`CoreThread::step_heard_plain`]), expanded in each, so what a step writes, lends and asks of its
/// strategy is the same in both and neither pays a frame for it: mount slot `$slot`'s mount and step broker borrowed
/// in their cells (`$mount`, `$broker`, the slot's entries of `CoreHot::mounts` and `CoreHot::mount_brokers`, which the
/// plain step looked up once for its readiness; apart from `$engine`, the `&` engine the strategy reads, the mount's
/// own) under the slot's hold (`broker/slot.rs`'s `SlotHold`: an unwind out of the strategy's call empties the slot,
/// decision 0302), the per-step figures written (the close, the index, the open; the equity the lane's quotes value
/// when asked), `on_bar` past warmup over `$step`
/// ([`SeriesBar`]; the warmup the slot's broker keeps, asked before the step, [`CoreThread::ask_warmup`]: `$warmup`,
/// `Some` when the caller read it with its readiness, so the step tests it once, else `None` and read here), the hold
/// let go. `None` when the slot holds no mount or no broker; else whether the step was quiet (it buffered nothing and
/// read no input: `drain_broker`'s quiet answer, read in place). `$lane` is the step's (`broker/slot.rs`'s `StepLane`):
/// `Bar` with `$equity` written (`Some`: a plain moment's one valuation, on an account that holds no position),
/// `BarAsked` with its equity valued when asked (the step's own, [`StepEquity`], or a plain moment's one, kept by the
/// engine for the moment: `Engine::moment_equity`), or `DeclaredBar`, a declared mount's with its legs' quotes too
/// ([`StepLegQuotes`]: on a plain moment, [`CoreThread::step_heard_plain_declared`], and on the rare step).
macro_rules! bar_step_call {
    ($mount:expr, $broker:expr, $engine:ident, $cold:ident, $slot:expr, $equity:expr, $step:expr, $lane:expr, $warmup:expr) => {{
        let mount_slot: usize = $slot;
        let step: &SeriesBar<'_> = $step;
        let hold = crate::runtime::broker::slot::SlotHold { mount: $mount, broker: $broker };
        let stepped = match (hold.mount.as_deref_mut(), hold.broker.as_deref_mut()) {
            (Some(mount), Some(mb)) => {
                let (bar, symbol) = (step.bar, step.symbol);
                let index = step.history.len() - 1;
                let b = &mut *mb.broker;
                let lane: crate::runtime::broker::slot::StepLane<'_> = $lane;
                if let Some(equity) = $equity {
                    b.equity = equity;
                }
                b.price = bar.close;
                b.index = index;
                // the OPEN; its strategy's `now()` reads the close (`LiveBroker::now`), and its drain runs at the
                // core's clock, which is that close (`CoreThread::drain_step_buffered`'s doc)
                b.now = bar.timestamp;
                // the delay label is the slot's copy, taken when a new label moved the copies (`ready_mount_broker`)
                debug_assert_eq!(
                    b.data_delay, $cold.mount_delays[mount_slot],
                    "slot {mount_slot}'s delay label"
                );
                // The position, its average, the contract value and the quote rate are read when the strategy
                // asks (`StepReads`); a debug build also writes them here, as the step wrote them before, and
                // every answer on demand is asserted equal to its field. The grid is the slot's copy
                // (`refresh_mount_trading`): a debug build asserts it is still the engine's, so a grid writer
                // that moved no copy (`grid_moved`) fails here.
                // NOT the equity: a debug build valuing it here left `b.equity` right where a release build leaves the
                // last lane's, so a read of the field passed in debug and failed in release
                // (`two_accounts_on_one_series_each_hear_bars_and_ticks_against_their_own_book`)
                if cfg!(debug_assertions) {
                    let (position, average) = $engine.position_and_average_of_key(
                        symbol,
                        vike_model::events::PositionSide::Both,
                    );
                    b.set_position(position, average);
                    let value_key = ($engine.account.values_epoch(), symbol);
                    if mb.value_seen != Some(value_key) {
                        b.set_contract_value($engine.account.base_value_of_key(symbol));
                        mb.value_seen = Some(value_key);
                    }
                    b.set_quote_rate($engine.account.quote_rate_of(symbol));
                    let own = vike_marketdata::Symbol::new(&mount.symbol);
                    debug_assert_eq!(
                        b.grid().map(f64::to_bits),
                        crate::runtime::broker::slot::grid_limits(&$engine.gate.limits, || own)
                            .map(f64::to_bits),
                        "slot {mount_slot}'s kept grid moved with no `grid_moved`"
                    );
                }
                // the strategy's warmup, kept by the broker: both bodies asked it before the step, out of its line
                // (`CoreThread::ask_warmup`), so that line calls nothing but the strategy's `on_bar`; the plain step
                // hands in the figure its readiness read
                let warmup: Option<usize> = $warmup.or(mb.warmup);
                debug_assert!(mb.warmup.is_some(), "a bar step asks its strategy's warmup first");
                debug_assert_eq!(warmup, mb.warmup, "slot {mount_slot}'s warmup, as its step read it");
                #[cfg(debug_assertions)]
                let lent = mb.broker.ids;
                if warmup.is_some_and(|warmup| index >= warmup) {
                    let reads = crate::runtime::broker::slot::StepReads {
                        account: &$engine.account,
                        limits: &$engine.gate.limits,
                        position_key: (
                            vike_model::InstrumentKey { venue: $engine.venue, symbol },
                            vike_model::events::PositionSide::Both,
                        ),

                        seen: &mb.position_seen,
                        lane,
                        history: Some(step.history),
                    };
                    let mut broker = LiveBroker::stepping(&mut mb.broker, reads);
                    #[cfg(debug_assertions)]
                    broker.debug_check_step_reads();
                    mount.strategy.on_bar(&mut broker, bar);
                }
                // `drain_broker`'s quiet answer, read in place: a step that buffered nothing and read no input
                let b = &mut *mb.broker;
                #[cfg(debug_assertions)]
                b.debug_check_buffered(lent);
                let quiet = b.inputs.is_none() && !b.buffers_anything();
                // a step its drain takes keeps the equity it was lent (`drain_opening`): one valued on demand is
                // written now, the answer the strategy had if it asked (no valuation), else NaN, which the drain values
                // (`broker_equity`, under a moment's cache)
                if !quiet
                    && let crate::runtime::broker::slot::StepLane::BarAsked(q)
                    | crate::runtime::broker::slot::StepLane::DeclaredBar(q) = lane
                {
                    b.equity = q.asked_equity().unwrap_or(f64::NAN);
                }
                Some(quiet)
            }
            // checked by the caller (the slot's mount) and made by it (its broker, `ready_mount_broker`)
            _ => None,
        };
        // The strategy returned: the slot keeps its mount and its broker (the rare end takes a broker to drain out of
        // the slot, as a step's drain always did: a hook the drain reaches may take the slot's).
        std::mem::forget(hold);
        stepped
    }};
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

    /// Mount `slot`'s own step broker brought up to date IN ITS SLOT ([`CoreHot::mount_brokers`]; made at the
    /// slot's first step after a mount change), for a step or a delivery to borrow there: the slot's copies taken again
    /// when a writer moved them since (`mount_trading_gen`). The closed-trade ledger is no read here (step A1): every
    /// writer of the slot's ledger lends the parked broker the new one (`MountBroker::lend_ledger`: a booking, a broker
    /// back from a drain) or moves `mount_trading_gen` (a restore), and a debug build asserts the parked broker's is the
    /// slot's. The slot's id counter (decision 0313) is the step broker's own between steps: its drain writes it back,
    /// and a write by anything else moves `mount_trading_gen`, so a quiet step copies nothing.
    ///
    /// `inline(always)`: every step asks it, its rare half out of line (`refresh_slot_broker`: a new broker, copies a
    /// writer moved); in line it only compares one number, so the step that asks it carries no `Arc` clone or drop. F0
    /// 2026-12-08, unmarked with the 12 other bar-fold phase marks: core-msg +91/bar, folio 100 full +4279/step.
    #[inline(always)]
    fn ready_mount_broker(&mut self, slot: usize) {
        let current = Some(self.hot.mount_trading_gen);
        let ready = match self.hot.mount_brokers.get(slot) {
            Some(Some(mb)) => mb.trading_seen == current,
            _ => false,
        };
        debug_assert!(
            !ready
                || self.hot.mount_brokers[slot].as_ref().is_some_and(|mb| {
                    same_ledger(&mb.broker.closed_trades, &self.hot.mount_closed[slot])
                }),
            "slot {slot}'s closed-trade ledger was replaced with no writer lending it to the slot's broker again"
        );
        if !ready {
            self.refresh_slot_broker(slot);
        }
    }

    /// [`Self::ready_mount_broker`]'s rare half: the slot's broker (a new one when it has none) with its copies taken
    /// again when a writer moved them (`refresh_mount_trading`) and the slot's closed-trade ledger when it is another
    /// `Arc` (a new broker, a restore), back in its slot.
    #[cold]
    #[inline(never)]
    fn refresh_slot_broker(&mut self, slot: usize) {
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

    /// Write `width` as the bar length of every mount slot whose own series is `id`, a TRADE-COUNT series (decision
    /// 0315): the slot's [`CoreHot::mount_bar_ms`] and its parked bar-step broker's (`LiveBrokerState::bar_ms`), so
    /// every "open + width" law a time bar reads off its interval reads the count bar's own width
    /// ([`CoreThread::fold_count_bar`], and the live count arm between bars). Not a planned fact: a mount change writes
    /// the table anew from the interval (`rebuild_mount_numbers`), and the next count bar writes it again. The slot
    /// written when it was the only one and the slot table named it ([`CoreHot::mount_series`]), else `None`: what
    /// the fold writes its later widths by ([`Self::count_width_again`]).
    pub(crate) fn count_width(&mut self, id: usize, width: i64) -> Option<usize> {
        let mut written = None;
        let mut alone = true;
        for slot in 0..self.hot.mounts.len() {
            if self.mount_series_id(slot) != Some(id) {
                continue;
            }
            Self::set_count_width(
                &mut self.hot.mount_bar_ms,
                &mut self.hot.mount_brokers,
                slot,
                width,
            );
            // a second slot, or one only its names found, leaves the fold's later widths to the scan
            alone &=
                written.is_none() && self.hot.mount_series.get(slot).is_some_and(Option::is_some);
            written = Some(slot);
        }
        written.filter(|_| alone)
    }

    /// [`Self::count_width`] again within the fold that asked it, `slot` its answer: that slot's width written
    /// straight, else the scan. The answer stands for the fold: no fold moves a mount (a mount change is a command, and
    /// ends in `rebuild_mount_numbers`) and a filed series changes no id the slot table holds, so a scan finds the slot
    /// it found (a debug build scans and checks).
    pub(crate) fn count_width_again(&mut self, slot: Option<usize>, id: usize, width: i64) {
        let Some(slot) = slot else {
            self.count_width(id, width);
            return;
        };
        debug_assert!(
            (0..self.hot.mounts.len()).filter(|&s| self.mount_series_id(s) == Some(id)).eq([slot]),
            "series {id}'s count slot moved within its fold"
        );
        Self::set_count_width(&mut self.hot.mount_bar_ms, &mut self.hot.mount_brokers, slot, width);
    }

    /// [`Self::count_width`] at one point of a count step of a HISTORY RUN (the `COUNT` copies of
    /// `CoreThread::fold_run_bar` and `CoreThread::fold_run_plain`): the same slots, read off the resolved table
    /// ([`CoreHot::mount_series`]) with no name asked, as a run meets no slot unresolved (filing a series resolves
    /// every slot that names it, `resolve_unfiled_mount_series`; a mount change rebuilds the table). The per-bar
    /// fold's first write scans, asking each slot through `mount_series_id`, out of line (52 instructions a write:
    /// callgrind of `core-count`, 2026-12-08). A debug build checks the slots are the scan's.
    pub(crate) fn run_count_width(&mut self, id: usize, width: i64) {
        debug_assert!(
            (0..self.hot.mounts.len())
                .filter(|&slot| self.mount_series_id(slot) == Some(id))
                .eq((0..self.hot.mount_series.len())
                    .filter(|&slot| self.hot.mount_series[slot] == Some(id))),
            "series {id}'s count slots are its resolved ones"
        );
        // the slot table borrowed beside the two fields a write writes, so the walk keeps it in registers (through
        // `&mut self` each write reloaded it and checked the slot again: 31 instructions a write, callgrind)
        let CoreThread { hot: CoreHot { mount_series, mount_bar_ms, mount_brokers, .. }, .. } =
            self;
        for (slot, series) in mount_series.iter().enumerate() {
            if *series == Some(id) {
                Self::set_count_width(mount_bar_ms, mount_brokers, slot, width);
            }
        }
    }

    /// Mount slot `slot`'s bar length written as `width`: its [`CoreHot::mount_bar_ms`] and its parked bar-step
    /// broker's (`LiveBrokerState::bar_ms`), the two fields handed apart from the core. The write of
    /// [`Self::count_width`], [`Self::count_width_again`] and [`Self::run_count_width`].
    fn set_count_width(
        mount_bar_ms: &mut [Option<i64>],
        mount_brokers: &mut [Option<Box<MountBroker>>],
        slot: usize,
        width: i64,
    ) {
        if let Some(ms) = mount_bar_ms.get_mut(slot) {
            *ms = Some(width);
        }
        if let Some(Some(mb)) = mount_brokers.get_mut(slot) {
            mb.broker.bar_ms = width;
        }
    }

    /// Mount `slot`'s budget's `max_leverage` as stated: the `mount` half of what its strategy reads, judged at the read
    /// as the drain judges it (`vike_risk::mount_leverage_cap`). A cold fact, read by no bar step: one read of
    /// [`RARE_MOUNT_LEVERAGE_CAP`] while no budget caps a leverage, the slot's budget out of line.
    pub(crate) fn mount_max_leverage(&self, slot: usize) -> Option<f64> {
        if self.rare & RARE_MOUNT_LEVERAGE_CAP == 0 {
            return None;
        }
        self.mount_max_leverage_stated(slot)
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

    /// Whether mount `slot`'s step lends more than its own figures ([`Self::lend_step_extras`]): a declared mount
    /// (`declared`, its step plan's) or one that reads inputs. A plain mount's step reads this and nothing else of it. A
    /// history run keeps it in its hearer rows (`runtime/plans.rs`'s `StepHearer`): only writer 1 moves a mount's inputs.
    pub(super) fn step_has_extras(&self, slot: usize, declared: bool) -> bool {
        declared || (self.rare & RARE_INPUTS != 0 && self.slot_reads_inputs(slot))
    }

    /// Whether mount `slot` reads inputs, past [`Self::step_has_extras`]' bit: the cold book read out of line.
    #[inline(never)]
    fn slot_reads_inputs(&self, slot: usize) -> bool {
        self.cold.inputs.slot(slot).is_some()
    }

    /// What a step of mount `slot` lends besides its own figures, written into the slot's step broker (in its slot,
    /// made current by `ready_mount_broker`) before the strategy is called: a DECLARED mount's bar rows and leg values
    /// (`lend_bar_views_in_slot`, when `declared`: its legs' positions and prices are the step's to ask, its lane's
    /// `StepLegQuotes`) and the mount's
    /// INPUTS as of `at`, a tick's time, or, `at_close`, the close of the bar opened at `at`, where a bar step decides
    /// (decision 0271; `inputs_at_close`). A function of its own, asked only for a mount [`Self::step_has_extras`] says
    /// has some, so a plain mount's step holds none of it.
    fn lend_step_extras(&mut self, slot: usize, declared: bool, at: i64, at_close: bool) {
        if declared {
            self.lend_bar_views_in_slot(slot);
        }
        let inputs =
            if at_close { self.inputs_at_close(slot, at) } else { self.inputs_at(slot, at) };
        let Some(Some(mb)) = self.hot.mount_brokers.get_mut(slot) else { return };
        mb.broker.inputs = inputs;
    }

    /// Put mount `slot`'s step broker back in its slot after the drain of a hook that buffered something
    /// (`drain_step_buffered`): an input set and a declared mount's tables go back (a held refcount makes the next
    /// write copy), and the buffers are cleared with the broker's field (`drop_buffered`: what the drain left, a
    /// not-yet-priced mount's discarded output, and the field the drain leaves set; `quiet`: the drain found nothing
    /// buffered, `drain_broker`'s answer, so nothing is left to drop), as a fresh broker's were. The status copy stays:
    /// it is the slot's until a writer moves it; the ledger is lent again when a fill booked while the broker was out of
    /// its slot replaced the slot's (`MountBroker::lend_ledger`). A broker a hook nested in the drain made in the slot
    /// meanwhile gives way to this one, never with a buffered row unsaid (`say_dropped_buffers`).
    fn park_mount_broker(
        &mut self,
        slot: usize,
        mut mb: Box<MountBroker>,
        declared: bool,
        quiet: bool,
    ) {
        let b = &mut *mb.broker;
        if b.inputs.is_some() {
            b.inputs = None;
        }
        if declared {
            b.positions.clear();
            b.prices.clear();
            // kept for the next hook while a history run keeps them (`CoreCold::keep_bar_views`)
            if !self.cold.keep_bar_views {
                b.bar_views.clear();
                b.leg_values = None;
            }
        }
        if !quiet && b.buffers_anything() {
            drop_buffered(b);
        }
        // a fill booked while the broker was out of its slot replaced the slot's ledger (`book_closed_trade`)
        if !same_ledger(&mb.broker.closed_trades, &self.hot.mount_closed[slot]) {
            mb.lend_ledger(self.hot.mount_closed[slot].clone());
        }
        if self.hot.mount_brokers.len() <= slot {
            self.hot.mount_brokers.resize_with(slot + 1, || None);
        }
        if let Some(nested) = self.hot.mount_brokers[slot].replace(mb)
            && !nested.broker.buffers_empty()
        {
            self.say_dropped_buffers(slot, &nested.broker);
        }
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

    /// P3 of a moment ([`CoreThread::fold_moment`]), the CLOSING PRICE of series `id`'s closed bar, the last of
    /// `history` (its closed history with the bar LAST): the account mark and the price board of `route`, the series'
    /// account ([`CoreThread::series_account`]), then the venue's other accounts. `key` is the series'
    /// instrument, typed when it was filed. The bar, or `None` when that engine is absent or does not take
    /// the series' symbol: the bar then reaches no account check, conditional or strategy.
    ///
    /// `inline(always)`: as every phase both moment folds call; F0 2026-12-08, the 13 bar-fold phase marks unmarked
    /// together: core-msg +91/bar, folio 100 full +4279/step.
    #[inline(always)]
    pub(crate) fn moment_mark<'h>(
        &mut self,
        id: usize,
        key: vike_model::InstrumentKey,
        route: Option<usize>,
        history: &'h BarHistory,
    ) -> Option<&'h Bar> {
        let bar = history.last()?;
        // (1)+(2) fire for EVERY closed bar of any symbol any engine accepts — manual
        // ticket orders paper-fill on live bars even without a strategy mount
        // `route` is the series' account (`CoreThread::account_of`: the venue's default account, else its first
        // running one), resolved by the series (`CoreThread::series_route`) and not again per bar.
        let engine_index = route?;
        // (1) happened in P1 (`moment_fill_at_open`): paper fills + their `on_fill` deliveries fold
        // BEFORE the bar joins the cache (backtest ordering: fill → on_fill → index/price
        // advance → on_bar)
        // (2) mark to the close (the engine sets price=close after fills). THIS IS THE LOSSLESS
        // closed-bar lane, and it fires for exactly the symbols an engine holds positions in —
        // so before the law moved into `Account::set_mark_from` this was the highest-frequency
        // stomp of a fresh venue mark, ten lines above the margin-call sweep that reads it.
        // By the series' typed key (`key`) and, from its second close on, at the cell the last close
        // wrote (`CoreSeries::mark_slots`, trusted while its layout stamp stands, else checked by handle): nothing
        // compared as text, nothing hashed.
        let series = &mut self.hot.bars.as_mut_slice()[id];
        let kept = match &mut series.mark_slots {
            Some(kept) if kept.engine == engine_index => &mut kept.slots,
            other => {
                let fresh = super::series::SeriesMarkSlots {
                    engine: engine_index,
                    slots: Default::default(),
                };
                &mut other.insert(fresh).slots
            }
        };
        let engine = if engine_index == 0 {
            &mut self.hot.engine
        } else {
            &mut self.hot.extra_engines[engine_index - 1].1
        };
        // the engine's own clock stamps the cell's last price (the account mark), the bar's time its rung
        // (`Engine::write_bar_close`)
        let now = engine.now_ms;
        // the series' key names the engine's own venue: the series routes to its venue's engine (`series_route`)
        debug_assert_eq!(key.venue, engine.venue, "series {id} reached another venue's engine");
        engine.write_bar_close(key, kept, bar.close, bar.timestamp, now);
        // …and onto the venue's OTHER accounts: a bar close is a fact about the exchange, and a
        // second account of it must be able to price its own positions. Only a multi-account core has any.
        if self.rare & RARE_MULTI_ACCOUNT != 0 {
            self.mirror_bar_close(id, key, bar.close, now, bar.timestamp);
        }
        self.hot.dirty = true;
        Some(bar)
    }

    /// P3 of a HISTORY RUN's step ([`Self::moment_mark`]'s write, for `CoreThread::fold_run_bar` and
    /// `CoreThread::fold_run_moment`): the closing price of the last bar of `history`, written for the run's `account`
    /// at the cell the run keeps (`mark`, its plan's), so a step reads no series and asks no kept slot of it. The bar,
    /// or `None` when the plan has no account.
    ///
    /// `inline(always)`: its two callers are the run folds named above, once a step and member; out of line it was a
    /// frame a member (-166.7 instructions a 10-symbol full step, -2590 a 100-symbol one).
    #[inline(always)]
    pub(crate) fn run_mark<'h>(
        &mut self,
        key: vike_model::InstrumentKey,
        account: Option<usize>,
        mark: &mut vike_execution::price_board::BarCloseSlots,
        history: &'h BarHistory,
    ) -> Option<&'h Bar> {
        let bar = history.last()?;
        let engine_index = account?;
        let engine = if engine_index == 0 {
            &mut self.hot.engine
        } else {
            &mut self.hot.extra_engines[engine_index - 1].1
        };
        let now = engine.now_ms;
        debug_assert_eq!(key.venue, engine.venue, "a run's series reached another venue's engine");
        engine.write_bar_close(key, mark, bar.close, bar.timestamp, now);
        // a run's mirror keeps no row: the series id here cost every run member an instruction (folio 100, +5.59/step)
        if self.rare & RARE_MULTI_ACCOUNT != 0 {
            self.mirror_venue_price(key, bar.close, MarkSource::BarClose, now, Some(bar.timestamp));
        }
        self.hot.dirty = true;
        Some(bar)
    }

    /// P4 of a moment ([`CoreThread::fold_moment`]), the ACCOUNT CHECKS at the moment's open `open_ms`, after every
    /// closing price: the margin call, the coin seeds, the drawdown latch and the mount budgets, in that order, each
    /// behind its own switch.
    ///
    /// `inline(always)`: a moment's phase, which both folds call; F0 2026-12-08, the 13 bar-fold phase marks unmarked
    /// together: core-msg +91/bar, folio 100 full +4279/step.
    #[inline(always)]
    pub(crate) fn moment_account_checks(&mut self, open_ms: i64) {
        // Phase B margin-call sweep (opt-in): LEAN's cadence is a 5-min timer; the vike
        // twin sweeps per closed bar of the engine's own series — marks are fresh here and
        // this is the per-bar path, never the event fold (latency gate untouched). A bar may be
        // hours apart, so the CLOCK sweeps every engine too (`sweep_risk_clock`, owner ruling
        // 2026-10-25); this bar pass is the one that prices a mounted engine permissively.
        if let Some(config) = self.hot.config.margin_call {
            self.sweep_margin_call(&config, open_ms);
        }
        // A coin ledger's seed is held in coin from its first priced pass, latch or not: the sizing
        // cap reads it (`hold_coin_seeds`, decision 0258). A lone engine that is no coin ledger holds none, asked here
        // so the sweep is not called.
        if !(self.hot.extra_engines.is_empty() && self.hot.engine.account.coin_key().is_none()) {
            self.hold_coin_seeds();
        }
        // Equity-drawdown latch (audit exec#4): same per-closed-bar cadence + equity source as
        // the margin-call sweep above (marks fresh, off the event fold). Disabled unless opted in.
        if let Some(threshold) = self.hot.config.max_drawdown {
            self.sweep_drawdown_latch(threshold);
        }
        // Per-mount BUDGET latch (steal/core-per-mount-budget): the SCOPED sibling of the drawdown
        // latch above — same per-closed-bar cadence + resolver-priced source, but it latches ONE
        // mount at a time (cancel its orders + optional flatten) instead of the whole account, so
        // other mounts keep trading. Gated to a single bool read when no mount has an active budget
        // (the default), byte-identical to a budget-free runtime. Runs BEFORE the strategy step
        // (P6) so a mount latched this bar has its own post-latch orders refused at the drain.
        if self.rare & RARE_MOUNT_BUDGET != 0 {
            self.sweep_mount_budgets(open_ms);
        }
    }

    /// P6 of a moment ([`CoreThread::fold_moment`]), the STRATEGIES: every mount that hears series `id` steps on its
    /// closed `bar`, the last of `history`, in mount order (`symbol` the series' symbol, interned).
    /// A `fill = "close"` step leaves its orders to the moment's close fills (P7, [`CoreThread::fill_held_closes`]).
    ///
    /// `inline(always)`: a moment's phase, which both folds call; F0 2026-12-08, the 13 bar-fold phase marks unmarked
    /// together: core-msg +91/bar, folio 100 full +4279/step.
    #[inline(always)]
    pub(crate) fn moment_steps(
        &mut self,
        id: usize,
        symbol: vike_marketdata::Symbol,
        bar: &Bar,
        history: &BarHistory,
    ) {
        // (3) the strategy step for EVERY mount that hears this closed bar (`Audience::Bar`: who
        // that is, and why EVERY and not the first, is `mount_hears`'s). Mount order; each mount's
        // orders drain before the next mount steps, as on the feed-status lane. The hearers are the
        // series' (`bar_hearer`: the rule asked once per series and mount change), read by number.
        //
        // An index loop rather than an iterator or a collected `Vec`: each step needs `&mut self`,
        // and collecting would allocate per bar. A step borrows only its own slot, and leaves it as it
        // found it before its drain, so later slots read as they did before it ran.
        let step = SeriesBar { id, symbol, bar, history };
        let mut k = 0;
        loop {
            // the hearer's step row at this plan generation, which a step before it may have moved
            let hearer = match self.hot.bar_audience.get(id) {
                Some(Some(row)) if row.at == self.hot.plan_gen => match row.steps.get(k) {
                    Some(&hearer) => hearer,
                    None => break,
                },
                _ => match self.bar_hearer_row(id, k) {
                    Some(hearer) => hearer,
                    None => break,
                },
            };
            k += 1;
            // a slot a hook's panic emptied, which the rule answers `false` for, or one its policy stopped
            if self.hot.mounts[hearer.slot].is_none() || hearer.stopped {
                continue;
            }
            // the strategy sees the full closed series (no look-ahead: only <= this bar); an input bar closing at
            // this same instant was waited for by the live moment (`moment.rs`)
            self.step_mount_heard(&hearer, &step);
        }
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

    /// [`Self::step_mount_on_bar_over`] past its reads of the slot's cold facts, `hearer` (`runtime/plans.rs`'s
    /// [`StepHearer`], not stopped): the mount's start check and status tell, then the step. A history run's hearer
    /// row comes here straight while its plan generation stands (`runtime/dispatch.rs`'s `run_steps`). No status tell
    /// moves a fact the row holds (a stop it asks for moves the plans, and this step then ends): a debug build asserts
    /// the row equals the tables after the tell.
    ///
    /// `inline(always)`: its callers (`step_mount_on_bar_over`, `run_steps`, `moment_steps`' live loop) take it once a
    /// hearer; out of line it
    /// was a frame a hearer step (-103.2 instructions a 10-symbol full step, -1385 a 100-symbol one, -4 a message bar).
    /// A DECLARED mount's step (its tables and its legs' quotes) is its own copy, out of line
    /// ([`Self::step_declared_heard`]), so every other mount's carries none of it.
    #[inline(always)]
    pub(crate) fn step_mount_heard(&mut self, hearer: &StepHearer, step: &SeriesBar<'_>) {
        if hearer.plan.declared {
            self.step_declared_heard(hearer, step);
        } else {
            self.step_mount_heard_as::<false>(hearer, step);
        }
    }

    /// [`Self::step_mount_heard`] for a DECLARED mount's hearer. Cold: out of every other mount's step.
    #[cold]
    #[inline(never)]
    fn step_declared_heard(&mut self, hearer: &StepHearer, step: &SeriesBar<'_>) {
        self.step_mount_heard_as::<true>(hearer, step);
    }

    /// [`Self::step_mount_heard`]'s body, `DECLARED` the hearer's plan's: a declared mount's bar rows and leg values
    /// lent, and its legs' positions and prices answered at the ask (`StepLane::DeclaredBar`).
    /// `inline(always)`: the body of its one caller each copy, in line in every hearer loop as before; with the
    /// declared copy's legs in the one body F0 2026-12-14 read folio-core 10000 100 +333 instr/step.
    #[inline(always)]
    fn step_mount_heard_as<const DECLARED: bool>(
        &mut self,
        hearer: &StepHearer,
        step: &SeriesBar<'_>,
    ) {
        debug_assert_eq!(DECLARED, hearer.plan.declared, "a hearer's step copy");
        let mount_slot = hearer.slot;
        debug_assert!(
            self.hot.mounts[mount_slot].is_some(),
            "a bar step's caller skips an empty slot"
        );
        // start, status, hook (decision 0305): the mount started at this moment's open if not before
        // (`start_moment_hearers`, before the fills at it); the tell's policy may stop it, its hook may empty the slot
        debug_assert!(
            self.hot.mount_policy.get(mount_slot).is_none_or(|p| p.started),
            "a bar's hearer starts at its moment's open"
        );
        if self.rare & RARE_STATUS_TELL != 0 && self.tell_status_at_close(hearer, step) {
            return;
        }
        debug_assert_eq!(
            *hearer,
            self.step_hearer_now(mount_slot),
            "slot {mount_slot}'s step row moved with no writer moving the plan generation"
        );
        let plan = hearer.plan;
        let meidx = plan.engine;
        // a bar's hearer sits on the bar's venue (`Audience::Bar`): the drain's is the mount's own
        debug_assert_eq!(
            self.hot.bars.get_index(step.id).map(|(k, _)| k.instrument.venue),
            self.hot.mounts[mount_slot].as_ref().map(|m| m.venue),
            "a bar's hearer sits on its venue"
        );
        // The slot's own broker, its slow reads current, in its slot; below, what moves per step.
        self.ready_mount_broker(mount_slot);
        // its strategy's warmup, asked at the slot's first step out of the step's line, as the plain step asks it: in
        // the line, its call kept a hearer's values on the stack across the strategy's call (F0 2026-12-11, +3 a hearer)
        if self.hot.mount_brokers[mount_slot].as_ref().is_some_and(|mb| mb.warmup.is_none()) {
            self.ask_warmup(mount_slot);
        }
        // A DECLARED mount's per-symbol tables and a mount's inputs as of the bar's CLOSE, where a bar step decides
        // (decision 0271), lent out of this line; a mount with neither keeps its broker's empty.
        if hearer.extras {
            self.lend_step_extras(mount_slot, DECLARED, step.bar.timestamp, true);
        }
        // a step with no tail and no tables to give back: quiet, it ends here
        let plain = !(plan.tail || DECLARED);
        // The step's borrows, apart: the slot's mount and its broker (under the slot's hold) and the engine the
        // strategy reads (a `&` borrow: nothing below can move it), so the strategy call aliases nothing else. The
        // account's strategy equity is valued when the strategy asks (`StepEquity`), at the engine's seed, and a
        // declared mount's legs' positions and prices too (`StepLegQuotes`, off the slot's rows the lend made ready).
        let CoreThread {
            hot: CoreHot { mounts, mount_brokers, engine, extra_engines, config, .. },
            cold,
            ..
        } = &mut *self;
        let primary = &*engine;
        let (engine, seed) = if meidx == 0 {
            (primary, config.seed_cash)
        } else {
            let (seed, engine) = &extra_engines[meidx - 1];
            (engine, *seed)
        };
        let equity = StepEquity::of(engine, seed, &config.price_config);
        let legs = DECLARED.then(|| StepLegQuotes {
            equity: StepEquity::of(engine, seed, &config.price_config),
            rows: &cold.mount_view_rows[mount_slot].1[..],
            primary,
            extras: &extra_engines[..],
            config: &config.price_config,
            skip: None,
        });
        let lane = match &legs {
            Some(legs) => crate::runtime::broker::slot::StepLane::DeclaredBar(legs),
            None => crate::runtime::broker::slot::StepLane::BarAsked(&equity),
        };
        let stepped = bar_step_call!(
            &mut mounts[mount_slot],
            &mut mount_brokers[mount_slot],
            engine,
            cold,
            mount_slot,
            None::<f64>,
            step,
            lane,
            None::<usize>
        );
        let Some(quiet) = stepped else { return };
        if quiet && plain {
            if self.hot.mount_states[mount_slot] != MountState::Pending {
                self.hot.dirty = true;
            }
        } else {
            self.end_bar_step_rare(mount_slot, step, quiet);
        }
        self.end_paper_hold(mount_slot);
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
    fn tell_status_at_close(&mut self, hearer: &StepHearer, step: &SeriesBar<'_>) -> bool {
        let slot = hearer.slot;
        let (_, at) = self.bar_step_close(slot, step.bar.timestamp);
        self.tell_status_if_due(at);
        self.mount_is_stopped(slot) || self.hot.mounts[slot].is_none()
    }

    /// [`Self::step_mount_heard`] for a hearer of a history run's PLAIN step (`runtime/dispatch.rs`'s
    /// `fold_run_plain`, while the run's word `run_owes` is zero), the account's strategy equity lent on `LANE`
    /// ([`PLAIN_ASKED`]: valued when its strategy asks, the step's own, `StepEquity`; [`PLAIN_WRITTEN`]: `equity`, a plain
    /// moment's one valuation, written before the call; [`PLAIN_MOMENT`]: a plain moment's or a one-series step's one,
    /// which the engine keeps once a strategy asked it, `Engine::moment_equity`): no status to tell, no tables or inputs to lend,
    /// no tail, the primary engine's, so the step is the slot's broker
    /// made current and the strategy call (`bar_step_call!`, the same text). `true` when the step was quiet and so
    /// ended here (or the slot is empty); `false` when its strategy buffered something, whose end the caller hands to
    /// [`Self::end_plain_step_rare`].
    ///
    /// The slot's mount and its step broker are looked up ONCE, into the two cells its readiness reads and the step's
    /// hold then borrows (`bar_step_call!`), and its readiness is proved once, the warmup it reads handed to the step: a
    /// slot a hook's panic emptied (decision 0302) steps nothing, and a broker not made yet, whose copies a writer moved
    /// (`ready_mount_broker`'s test) or that has not asked its strategy's warmup yet is made current out of line, then
    /// the step is taken again ([`Self::step_heard_plain_unready`]). [`PLAIN_ASKED`] (a core of several engines' moment)
    /// reads the slot again in the step (`bar_step_call!` indexes it), as the declared hearer's beside it in that loop
    /// does. It writes no `dirty`: the plain fold set it at the step's append, before any hearer.
    ///
    /// `inline(always)`: its hot callers are the two plain folds (`fold_run_plain`, `fold_run_moment_plain`), once a
    /// hearer; out of line it was a frame a hearer step (−108 instructions a 10-symbol idle step, −1098 a 100-symbol).
    #[inline(always)]
    pub(crate) fn step_heard_plain<const LANE: u8>(
        &mut self,
        hearer: &StepHearer,
        step: &SeriesBar<'_>,
        equity: f64,
    ) -> bool {
        let mount_slot = hearer.slot;
        // a debug build's checks of a ready slot's step, read off the tables before the step borrows its cells
        #[cfg(debug_assertions)]
        if matches!(
            (self.hot.mounts.get(mount_slot), self.hot.mount_brokers.get(mount_slot)),
            (Some(Some(_)), Some(Some(mb)))
                if mb.trading_seen == Some(self.hot.mount_trading_gen) && mb.warmup.is_some()
        ) {
            assert!(
                self.hot.mount_brokers[mount_slot].as_ref().is_some_and(|mb| same_ledger(
                    &mb.broker.closed_trades,
                    &self.hot.mount_closed[mount_slot]
                )),
                "slot {mount_slot}'s closed-trade ledger was replaced with no writer lending it to the slot's broker again"
            );
            assert!(
                self.rare & RARE_STATUS_TELL == 0 && !hearer.stopped && !hearer.extras,
                "a plain step tells no status, steps no stopped mount and lends nothing"
            );
            assert_eq!(
                *hearer,
                self.step_hearer_now(mount_slot),
                "slot {mount_slot}'s step row moved with no writer moving the plan generation"
            );
            assert!(
                hearer.plan.engine == 0 && !hearer.plan.tail && !hearer.plan.declared,
                "a plain step's hearer trades on the primary with no tail and no tables"
            );
            assert!(
                LANE != PLAIN_WRITTEN || equity.to_bits() == self.broker_equity(0).to_bits(),
                "a plain moment's equity is the account's"
            );
        }
        if LANE == PLAIN_ASKED {
            // a core of several engines' moment (`fold_run_moment_plain::<true>`): the slot read again in the step, as
            // its declared hearer's beside it is; the two cells and the warmup held across that loop cost an xv-core
            // step +4 instructions in registers (F0 2026-12-24, xv-core and its --idle row)
            match (self.hot.mounts.get(mount_slot), self.hot.mount_brokers.get(mount_slot)) {
                (Some(Some(_)), Some(Some(mb)))
                    if mb.trading_seen == Some(self.hot.mount_trading_gen)
                        && mb.warmup.is_some() => {}
                (Some(Some(_)), _) => {
                    return self.step_heard_plain_unready::<LANE>(hearer, step, equity);
                }
                _ => return true,
            }
            let CoreThread {
                hot: CoreHot { mounts, mount_brokers, engine, config, .. }, cold, ..
            } = &mut *self;
            let engine = &*engine;
            let asked = StepEquity::of(engine, config.seed_cash, &config.price_config);
            let stepped = bar_step_call!(
                &mut mounts[mount_slot],
                &mut mount_brokers[mount_slot],
                engine,
                cold,
                mount_slot,
                None::<f64>,
                step,
                crate::runtime::broker::slot::StepLane::BarAsked(&asked),
                None::<usize>
            );
            debug_assert!(
                self.hot.dirty,
                "a plain fold marks its step's publish at the append, before any hearer"
            );
            return !matches!(stepped, Some(false));
        }
        let CoreThread {
            hot: CoreHot { mounts, mount_brokers, engine, mount_trading_gen, .. },
            cold,
            ..
        } = &mut *self;
        // the slot's two cells, looked up once: an empty slot steps nothing
        let Some(mount) = mounts.get_mut(mount_slot).filter(|mount| mount.is_some()) else {
            return true;
        };
        let broker = mount_brokers.get_mut(mount_slot);
        // ready: its copies current and its warmup asked, the figure the step reads
        let warmup = match broker.as_deref() {
            Some(Some(mb)) if mb.trading_seen == Some(*mount_trading_gen) => mb.warmup,
            _ => None,
        };
        let (Some(broker), Some(warmup)) = (broker, warmup) else {
            return self.step_heard_plain_unready::<LANE>(hearer, step, equity);
        };
        let engine = &*engine;
        let stepped = match LANE {
            PLAIN_WRITTEN => bar_step_call!(
                mount,
                broker,
                engine,
                cold,
                mount_slot,
                Some(equity),
                step,
                crate::runtime::broker::slot::StepLane::Bar,
                Some(warmup)
            ),
            _ => bar_step_call!(
                mount,
                broker,
                engine,
                cold,
                mount_slot,
                None::<f64>,
                step,
                crate::runtime::broker::slot::StepLane::BarAsked(engine),
                Some(warmup)
            ),
        };
        debug_assert!(
            LANE != PLAIN_MOMENT
                || self
                    .hot
                    .engine
                    .moment_equity_asked()
                    .is_none_or(|kept| kept.to_bits() == self.broker_equity(0).to_bits()),
            "a plain moment's equity, kept at its first ask, is the account's"
        );
        debug_assert!(
            self.hot.dirty,
            "a plain fold marks its step's publish at the append, before any hearer"
        );
        // both were read above, so the strategy was called (`None` cannot come back)
        !matches!(stepped, Some(false))
    }

    /// [`Self::step_heard_plain`] at a slot holding a mount whose step broker is not made yet, not current or has not
    /// asked its strategy's warmup: made so (`refresh_slot_broker`, `ready_mount_broker`'s rare half;
    /// [`Self::ask_warmup`]), then the step. Cold: a slot's first step, and its first after a writer moved its copies
    /// (`mount_trading_gen`).
    #[cold]
    #[inline(never)]
    fn step_heard_plain_unready<const LANE: u8>(
        &mut self,
        hearer: &StepHearer,
        step: &SeriesBar<'_>,
        equity: f64,
    ) -> bool {
        self.refresh_slot_broker(hearer.slot);
        self.ask_warmup(hearer.slot);
        self.step_heard_plain::<LANE>(hearer, step, equity)
    }

    /// [`Self::step_heard_plain`] for a DECLARED hearer of a plain moment on a core of several engines
    /// (`runtime/dispatch.rs`'s `fold_run_moment_plain::<true>`): the slot's broker made current and its warmup asked (as
    /// `step_mount_heard` does before it lends), its bar rows and leg values lent into it, in its slot, and the step on
    /// the [`StepLane::DeclaredBar`](crate::runtime::broker::slot::StepLane) lane, whose legs' positions and prices are
    /// answered when the strategy asks ([`StepLegQuotes`], off the slot's rows, `CoreCold::mount_view_rows`) instead of
    /// written first, as the rare step's, a tick step's and an order event's are (most steps read none). A quiet step
    /// leaves its bar rows and leg values in the broker for the next plain step, which keeps them while they still name
    /// its series
    /// (`keep_bar_views_in_slot`; the run's end lets them go, `release_kept_views`), and one that buffered something
    /// leaves them to its drain (`end_plain_step_rare` with `declared`, whose park empties them, as the rare step's
    /// does). A slot a hook's panic emptied steps nothing.
    ///
    /// `inline(always)`: its one caller is `fold_run_moment_plain::<true>`, once a declared hearer; out of line it was a
    /// frame a cross-venue step (xv-core -4.0 instructions an idle step, -9.6 a full one).
    #[inline(always)]
    pub(crate) fn step_heard_plain_declared(
        &mut self,
        hearer: &StepHearer,
        step: &SeriesBar<'_>,
    ) -> bool {
        let slot = hearer.slot;
        // the slot's mount and broker read once, as `step_heard_plain` reads them: a broker not made yet, whose copies a
        // writer moved or that has not asked its warmup is made current out of line (`step_heard_plain_unready`'s two)
        match (self.hot.mounts.get(slot), self.hot.mount_brokers.get(slot)) {
            (Some(Some(_)), Some(Some(mb)))
                if mb.trading_seen == Some(self.hot.mount_trading_gen) && mb.warmup.is_some() => {}
            (Some(Some(_)), _) => {
                self.refresh_slot_broker(slot);
                self.ask_warmup(slot);
            }
            _ => return true,
        }
        self.ready_view_rows(slot);
        self.keep_bar_views_in_slot(slot);
        debug_assert!(
            self.hot.mount_brokers[slot].as_ref().is_some_and(|mb| same_ledger(
                &mb.broker.closed_trades,
                &self.hot.mount_closed[slot]
            )),
            "slot {slot}'s closed-trade ledger was replaced with no writer lending it to the slot's broker again"
        );
        debug_assert!(
            self.rare & RARE_STATUS_TELL == 0
                && !hearer.stopped
                && hearer.plan.engine == 0
                && !hearer.plan.tail
                && hearer.plan.declared,
            "a plain declared step tells no status, steps no stopped mount and trades on the primary with no tail"
        );
        debug_assert_eq!(
            *hearer,
            self.step_hearer_now(slot),
            "slot {slot}'s step row moved with no writer moving the plan generation"
        );
        let CoreThread {
            hot: CoreHot { mounts, mount_brokers, engine, extra_engines, config, .. },
            cold,
            ..
        } = &mut *self;
        let legs = StepLegQuotes {
            equity: StepEquity::of(engine, config.seed_cash, &config.price_config),
            rows: &cold.mount_view_rows[slot].1[..],
            primary: &*engine,
            extras: &extra_engines[..],
            config: &config.price_config,
            skip: None,
        };
        let engine = &*engine;
        let stepped = bar_step_call!(
            &mut mounts[slot],
            &mut mount_brokers[slot],
            engine,
            cold,
            slot,
            None::<f64>,
            step,
            crate::runtime::broker::slot::StepLane::DeclaredBar(&legs),
            None::<usize>
        );
        // both were read above, so the strategy was called (`None` cannot come back); a quiet step leaves its bar rows
        // and leg values for the next plain step (`keep_bar_views_in_slot`), a debug build's positions and prices not
        let quiet = !matches!(stepped, Some(false));
        #[cfg(debug_assertions)]
        if quiet && let Some(Some(mb)) = self.hot.mount_brokers.get_mut(slot) {
            mb.broker.positions.clear();
            mb.broker.prices.clear();
        }
        quiet
    }

    /// Mount slot `slot`'s strategy asked its warmup (`Strategy::warmup`) into the slot's step broker
    /// (`MountBroker::warmup`) when the broker has not asked it yet: a bar step's first ([`Self::step_mount_heard`],
    /// [`Self::step_heard_plain`]), before its strategy call (`bar_step_call!` reads the kept figure), so that line
    /// calls nothing but the strategy's `on_bar`. Under the slot's hold, as the step's own call (`broker/slot.rs`'s
    /// `SlotHold`: a panic in it empties the slot, decision 0302). Cold: once per broker.
    #[cold]
    #[inline(never)]
    fn ask_warmup(&mut self, slot: usize) {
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

    /// The end of a history run's plain step whose strategy buffered something ([`Self::step_heard_plain`] answered
    /// `false`): [`Self::end_bar_step_rare`]'s for a step that was not quiet on a hearer with no tail, on the primary
    /// engine (its plan's, asserted), `DECLARED` its plan's (a declared hearer's tables, lent by
    /// [`Self::step_heard_plain_declared`], go back at its drain's park), then [`Self::end_paper_hold`], as
    /// [`Self::step_mount_heard`] ends it.
    pub(crate) fn end_plain_step_rare<const DECLARED: bool>(
        &mut self,
        mount_slot: usize,
        step: &SeriesBar<'_>,
    ) {
        debug_assert!(
            {
                let plan = self.step_hearer_now(mount_slot).plan;
                plan.engine == 0 && !plan.tail && plan.declared == DECLARED
            },
            "a plain step's hearer trades on the primary with no tail"
        );
        self.end_step_drain(
            mount_slot,
            false,
            DECLARED,
            DrainVenue::Step(0),
            Some(step.id),
            step.symbol,
            |core, _| core.core_clock(),
        );
        self.end_paper_hold(mount_slot);
    }

    /// [`Self::step_mount_on_bar_over`]'s end of a step that is not a plain quiet one (`quiet`: it buffered nothing
    /// and read no input), its plan read again: its tail opened (a `fill = "close"` mount on a paper engine: what this
    /// step places fills at this bar's close, P7; a mount whose strategy hears steps: its step once this was its last
    /// series of the moment, at the step's end, `end_paper_hold`), then [`Self::end_step_drain`] on the step's engine.
    fn end_bar_step_rare(&mut self, mount_slot: usize, step: &SeriesBar<'_>, quiet: bool) {
        let plan = self.step_plan(mount_slot);
        if plan.tail {
            self.open_step_tail(mount_slot, plan, step.id, step.bar.timestamp);
        }
        self.end_step_drain(
            mount_slot,
            quiet,
            plan.declared,
            DrainVenue::Step(plan.engine),
            Some(step.id),
            step.symbol,
            Self::bar_step_clock,
        );
    }

    /// **THE CORE CLOCK, the one clock an order is born on** (T2): the reading of the message or moment being folded
    /// (`OrderWindows::now_ms`, which [`Self::stamp_clock_at`] writes on every message, every history step and every
    /// timer advance), the engine's before the first. A birth reads it, or [`Self::core_clock_of`], its per-engine form:
    /// a bar step's drain (never before its bar's close, [`Self::bar_step_clock`]), an order event's delivery, a hook
    /// that a status, a feed, a flow or a parameter change runs, the status a bar step tells (at its close,
    /// [`Self::tell_status_at_close`]), an operator's order at its entry, a held release, an emulated child, a fired
    /// held stop, a mount's stop and resume, an OTO child the client pump releases. Never an engine's `now_ms`, which
    /// every order a moment lowers moves to its own time (`lower_submit`): a fired stop or the account checks' order,
    /// lowered at the bar's OPEN, would date what follows it in the fold there (the T2 round-3 re-review's C1, round
    /// 4's I1).
    ///
    /// **Its one floor** ([`Self::seen_clock`]): what a mount's hook or an order event's delivery places is never born
    /// before the close of the newest bar its mount was lent, so a live core whose source runs ahead of its clock dates
    /// the order a midnight fold delivers at or after midnight. These keep their own time, by design: a tick step's
    /// drain (the tick's), an `on_fill`'s (the fill's, at a moment's open the close of the bar its mount was told last),
    /// a fired order (its trigger's), `on_start` at a moment's open (`start_moment_hearers`, and a held step's start in
    /// `moment.rs`), the mark and the reference-quote hooks at their `ts` (`drive_strategy_mark`,
    /// `drive_strategy_reference_quote`; their orders floored as every hook's), and a rebalance's children and a
    /// cancel-first replacement, at the boundary's fresh `config.clock` reading, never earlier than this clock.
    /// Residual: a sandboxed hook's non-bar reply (`apply_mount_reply`) drains `Lent` against its mount's series as it
    /// stands when the reply lands, so a reply that crosses a bar's close is born at a close its hook was never lent (a
    /// millisecond race, felt only at midnight).
    pub(crate) fn core_clock(&self) -> i64 {
        self.hot.order_windows.now_ms().unwrap_or(self.hot.engine.now_ms)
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

    /// A bar step's drain time ([`Self::end_bar_step_rare`]'s): [`Self::core_clock`], never before the step's own close
    /// (its broker's open and bar length, the law `LiveBroker::now` reads), so a live source whose clock runs ahead of
    /// the core's never dates a day's last bar's order on the old day. On history the two are equal.
    fn bar_step_clock(&self, mb: &MountBroker) -> i64 {
        self.core_clock().max(vike_marketdata::interval::bar_close(mb.broker.now, mb.broker.bar_ms))
    }

    /// Mount `slot`'s bar opened at `open`: its close (the slot's bar length, a count bar's still in place) and the
    /// core clock never before it, the time a step decides at. ONE law for `hooks.rs`'s `deliver_bar_step` (its hook's
    /// `now()` and its drain) and [`Self::tell_status_at_close`]. `#[inline]`: a bar step's tell reaches it.
    #[inline]
    fn bar_step_close(&self, slot: usize, open: i64) -> (i64, i64) {
        let close = vike_marketdata::interval::bar_close(open, self.mount_bar_ms(slot));
        (close, self.core_clock().max(close))
    }

    /// The end of a bar or tick step that is not a plain quiet one (`quiet`: it buffered nothing and read no input):
    /// its broker, unless the step is quiet and no `declared` mount's, out of the slot as a step's drain always took it
    /// (a hook the drain reaches may take the slot's) and drained on `venue` (`drain_step_buffered`, which gives a
    /// declared mount's tables back) at `now`'s answer over the drained broker, asked only for a step that drains: a
    /// tick step's own time, a bar step's the core's clock ([`Self::bar_step_clock`], a fn item, so its caller passes
    /// nothing; the clock or an `Option` of it handed in cost `core-msg`'s every bar 1 instruction, F0 2026-12-22);
    /// else the quiet step answered in place.
    fn end_step_drain(
        &mut self,
        mount_slot: usize,
        quiet: bool,
        declared: bool,
        venue: DrainVenue,
        bar_series: Option<usize>,
        symbol: vike_marketdata::Symbol,
        now: impl FnOnce(&Self, &MountBroker) -> i64,
    ) {
        let drained =
            if quiet && !declared { None } else { self.hot.mount_brokers[mount_slot].take() };
        match drained {
            Some(mb) => {
                let now = now(self, &mb);
                self.drain_step_buffered(mount_slot, mb, venue, bar_series, symbol, now, declared)
            }
            None if quiet && self.hot.mount_states[mount_slot] != MountState::Pending => {
                self.hot.dirty = true;
            }
            None => {}
        }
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
    fn drain_step_buffered(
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

    /// Keep `equity`, the strategy equity a bar step of engine `engine_index` was lent (`broker_equity`), with what it
    /// was valued under: the engine layout (`plan_gen`), the account's `valuation_writes` and the clock
    /// ([`Self::equity_clock`]). Called at the start of that step's drain (cold: a step that buffered something), where
    /// nothing has folded since the valuation (the hook only buffers). ⚠ That key counts no MARK write (a closing price
    /// or a tick moves the board and the account mark with no count, as the moment cache's own clear says), so
    /// what is kept lives only as long as no price can have been written: to the end of the fold that stepped
    /// (`CoreThread::fold_guarded` drops it after its deliveries) and never into another moment's fold of the same
    /// dispatch (the moment assembly's `fold_held` drops it before the fold's closing prices).
    pub(crate) fn keep_step_equity(&mut self, engine_index: usize, equity: f64) {
        let key = (
            self.hot.plan_gen,
            self.engine(engine_index).account.valuation_writes(),
            self.equity_clock(engine_index),
        );
        self.hot.step_equity = Some((engine_index, key, equity));
    }

    /// **The clock a kept strategy equity's key holds** ([`Self::keep_step_equity`]): the engine's `now_ms` while the
    /// price config's freshness windows read it, else the core clock's reading of the message (or the history
    /// moment) folding (`crate::snapshot::OrderWindows::now_ms`, which `stamp_clock_at` writes). A config with no
    /// window reads no clock (`vike_execution::price_board::PriceBoardConfig::reads_clock`), so the step's own order,
    /// whose lowering stamps the engine with the step's time, moves nothing the valuation reads and keeps the key; a
    /// later message still moves it, which is what catches a price that message wrote where no guard dropped the kept
    /// equity (a test that drives `dispatch` itself).
    fn equity_clock(&self, engine_index: usize) -> i64 {
        if self.hot.config.price_config.reads_clock() {
            self.engine(engine_index).now_ms
        } else {
            self.hot.order_windows.now_ms().unwrap_or(i64::MIN)
        }
    }

    /// **The strategy equity an order event's hook reuses** for engine `engine_index`: the equity the bar step that
    /// placed the order was lent ([`Self::keep_step_equity`]) when the delivery comes in the SAME fold and the key still
    /// stands (nothing folded into the account, the clock and the engine layout unmoved: the order events a moment's
    /// own orders raise, delivered at the end of its fold), else `None`, and the hook values it when it asks
    /// (`Engine::sizing_equity` at the engine's seed and the core's price config, [`Self::broker_equity`]'s answer).
    /// Under a price config with no freshness window the key's clock is the message's, not the engine's
    /// ([`Self::equity_clock`]), so the order's own lowering keeps it. The one formula either way: a debug build values
    /// it afresh at every reuse and asserts the bits are equal.
    pub(crate) fn kept_step_equity(&self, engine_index: usize) -> Option<f64> {
        let (kept, key, equity) = self.hot.step_equity?;
        let engine = self.engine(engine_index);
        if kept != engine_index
            || key
                != (
                    self.hot.plan_gen,
                    engine.account.valuation_writes(),
                    self.equity_clock(engine_index),
                )
        {
            return None;
        }
        debug_assert_eq!(
            equity.to_bits(),
            engine
                .sizing_equity(self.seed_of(engine_index), &self.hot.config.price_config)
                .to_bits(),
            "engine {engine_index}'s strategy equity moved since its bar step valued it: the step's {equity} would be \
             reused"
        );
        Some(equity)
    }

    /// **The price a delivery to mount `slot` lends** for `key` on engine `engine_index`: its account mark
    /// (`vike_execution::Engine::account_mark`), read by the indices the slot's broker kept from its last read
    /// (`MountBroker::mark_seen`, `Engine::account_mark_kept`), so an order's event and its fill find the board cell
    /// and the account slot's entry with no hash; by key while the slot holds no broker (a drain took it out).
    #[inline]
    pub(crate) fn mount_account_mark(
        &self,
        slot: usize,
        engine_index: usize,
        key: vike_model::InstrumentKey,
    ) -> Option<f64> {
        let engine = self.engine(engine_index);
        match self.hot.mount_brokers.get(slot) {
            Some(Some(mb)) => engine.account_mark_kept(key, &mb.mark_seen),
            _ => engine.account_mark(key),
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
