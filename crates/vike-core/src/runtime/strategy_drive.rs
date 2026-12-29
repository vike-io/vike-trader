//! The strategy drive: each mount's strategy step, the broker it is lent and what a step reads. The role is this page
//! (its contract, below, its child modules, the types the core's state and both sides name, and `broker_equity`,
//! whose `#[inline(always)]` `runtime/cold/` refuses), `crates/vike-core/src/runtime/hot/strategy_drive.rs` (the
//! backtest path: a moment's phases, the bar step and a history run's plain step with their strategy call, the end of
//! a step that buffered and its drain, the core clock, the kept step equity) and
//! `crates/vike-core/src/runtime/cold/strategy_drive.rs` (the rare code: a hook lane's lent broker, a slot broker's
//! making and refresh, a bar step past a moved plan generation, a step's status tell and warmup ask, the moment's
//! shared equity).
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
mod hooks;
// The order events' root page: the types `runtime/hot/order_events.rs` and `runtime/cold/order_events.rs` both name.
pub(super) mod order_events;

use super::*;
use crate::runtime::cold::broker_slot::share_row;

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
/// `CoreCold::mount_view_series`' row), whether it is the first row of its name, the one that writes the name's bar,
/// position and price rows (`push_view`'s rule: each table keeps the first row of a name), and the key of the row of
/// the mount's ledger its position reads (`share_key`, [`CoreThread::leverage_row_key`]'s: the row a fill of it books
/// into). So a lend resolves no venue, engine, route or ledger row per row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ViewRow {
    pub(crate) name: vike_marketdata::Symbol,
    pub(crate) symbol: vike_marketdata::Symbol,
    pub(crate) venue: vike_model::Venue,
    pub(crate) engine: usize,
    pub(crate) k: usize,
    pub(crate) first: bool,
    pub(crate) share_key: crate::runtime::core_thread::LeverageRowKey,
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

/// **A bar step's strategy equity on a moment that shares one** ([`CoreHot::moment_equity_on`]): [`StepEquity`]'s
/// figure (the step's engine at its seed and the core's price config), kept in the engine under the moment's number
/// ([`CoreHot::moment_equity_gen`], `vike_execution::Engine::shared_equity_kept`) rather than in the step, the cell
/// [`CoreThread::broker_equity`] reads and keeps too: valued at the moment's first ask and kept while its key stands.
/// So a moment's N hearers value the account once while nothing writes it (a one-member moment's step still lends a
/// [`StepEquity`]: one step has nothing to share). A debug build values it afresh at each reuse and asserts the bits.
pub(crate) struct StepEquityShared<'a, C: ExecutionClient> {
    pub(crate) engine: &'a Engine<C>,
    pub(crate) seed: f64,
    pub(crate) config: &'a PriceBoardConfig,
    pub(crate) moment: u64,
}

impl<C: ExecutionClient> StepEquityShared<'_, C> {
    /// The figure no key keeps yet: valued and kept under the moment's.
    ///
    /// How often: once per account write (and per moment) a moment's bar steps ask the equity after.
    #[inline(never)]
    fn value(&self) -> f64 {
        let equity = self.engine.sizing_equity(self.seed, self.config);
        self.engine.shared_equity_keep(self.moment, equity);
        equity
    }

    /// The kept figure while its key stands (`Engine::shared_equity_kept`), a debug build asserting a valuation's bits.
    ///
    /// `inline(always)`: the read of every hearer's equity ask on such a moment, in line in both answers (`equity`,
    /// `asked_equity`) as `StepEquity`'s kept read is; measured in this form, F0 2026-12-26 `folio-sized-core 10000 100`
    /// -26,997 instr/step against the fill-scope base walk alone.
    ///
    /// How often: once per strategy-equity read of a bar step of a moment that shares one, and per its drain's.
    #[inline(always)]
    fn kept(&self) -> Option<f64> {
        let kept = self.engine.shared_equity_kept::<true>(self.moment);
        #[cfg(debug_assertions)]
        if let Some(equity) = kept {
            debug_assert_eq!(
                equity.to_bits(),
                self.engine.sizing_equity(self.seed, self.config).to_bits(),
                "the shared strategy equity moved with no counted write: {equity} reused"
            );
        }
        kept
    }
}

impl<C: ExecutionClient> crate::runtime::broker::slot::StepQuotes for StepEquityShared<'_, C> {
    fn equity(&self) -> f64 {
        match self.kept() {
            Some(equity) => equity,
            None => self.value(),
        }
    }

    fn asked_equity(&self) -> Option<f64> {
        self.kept()
    }

    fn position(&self, _name: vike_marketdata::Symbol) -> Option<f64> {
        None
    }

    fn price(&self, _name: vike_marketdata::Symbol) -> Option<f64> {
        None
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

/// A declared mount's quotes on a step or a delivery ([`crate::runtime::broker::slot::StepQuotes`]): its equity, the
/// mount `slot`'s rows ([`ViewRow`], its entry of `view_rows`, `CoreCold::mount_view_rows`), the mount's ledger its
/// rows' positions read (its entry of `ledgers`, `CoreHot::mount_attribution`: a strategy sees only its own share) and
/// the engines and price config its prices take (`extras`, `CoreHot::extra_engines`), borrowed for the strategy's call
/// beside the slot's mount and broker; `skip` the name given no position or price row (a fill's own, `push_view`'s
/// rule). The three tables are lent whole and indexed only when the strategy reads a leg, as `StepReads::ledgers` is.
/// Its equity is the step's own ([`StepEquity`]) or, on a moment whose steps share one, the moment's
/// ([`StepEquityShared`]).
pub(crate) struct StepLegQuotes<'a, C: ExecutionClient, E = StepEquity<'a, C>> {
    pub(crate) equity: E,
    pub(crate) view_rows: &'a Vec<(u64, Arc<[ViewRow]>)>,
    pub(crate) slot: usize,
    pub(crate) ledgers: &'a Vec<vike_execution::MountAttribution>,
    pub(crate) primary: &'a Engine<C>,
    pub(crate) extras: &'a Vec<(f64, Engine<C>)>,
    pub(crate) config: &'a PriceBoardConfig,
    pub(crate) skip: Option<vike_marketdata::Symbol>,
}

impl<C: ExecutionClient, E> StepLegQuotes<'_, C, E> {
    /// The slot's rows (its entry of `view_rows`).
    ///
    /// How often: once per leg position or price a declared mount's strategy reads, and per scalar position read on a
    /// declared lane.
    fn rows(&self) -> &[ViewRow] {
        &self.view_rows[self.slot].1
    }

    /// The position row named `name` and its engine (`push_view`'s first row of the name; none for `skip`).
    fn row(&self, name: vike_marketdata::Symbol) -> Option<(&ViewRow, &Engine<C>)> {
        if self.skip == Some(name) {
            return None;
        }
        let row = self.rows().iter().find(|r| r.first && r.name == name)?;
        let engine = if row.engine == 0 { self.primary } else { &self.extras[row.engine - 1].1 };
        Some((row, engine))
    }

    /// What the mount holds on `row` (its ledger's row, [`share_row`]): nothing on a row it never traded.
    fn held(&self, row: &ViewRow) -> f64 {
        share_row(&self.ledgers[self.slot], &row.share_key).map_or(0.0, |r| r.size)
    }
}

impl<C: ExecutionClient, E: crate::runtime::broker::slot::StepQuotes>
    crate::runtime::broker::slot::StepQuotes for StepLegQuotes<'_, C, E>
{
    fn equity(&self) -> f64 {
        self.equity.equity()
    }

    fn asked_equity(&self) -> Option<f64> {
        self.equity.asked_equity()
    }

    fn position(&self, name: vike_marketdata::Symbol) -> Option<f64> {
        let (row, _) = self.row(name)?;
        Some(self.held(row))
    }

    /// Priced off the share's sign (its sign picks the quote's side, `Engine::resolved_position_price`), as its position
    /// reads.
    fn price(&self, name: vike_marketdata::Symbol) -> Option<f64> {
        let (row, engine) = self.row(name)?;
        let key = vike_model::InstrumentKey { venue: row.venue, symbol: row.symbol };
        engine.resolved_position_price(key, self.held(row), self.config)
    }

    /// The first row on `at` (the step's instrument: the mount's own, or a leg a series of it dispatched), whatever its
    /// name and `skip`, whose share the step's scalar position reads.
    fn share(&self, at: vike_model::InstrumentKey) -> Option<(f64, f64)> {
        let row = self.rows().iter().find(|r| r.venue == at.venue && r.symbol == at.symbol)?;
        Some(
            share_row(&self.ledgers[self.slot], &row.share_key)
                .map_or((0.0, 0.0), |r| (r.size, r.average_price)),
        )
    }
}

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

impl<C: ExecutionClient> CoreThread<C> {
    /// **The strategy equity a hook's broker is lent** (`LiveBroker::equity`) for engine `engine_index`:
    /// [`vike_execution::Engine::sizing_equity`] at its seed and price config, the one formula. While a moment's
    /// strategies step and its close fills fold ([`CoreHot::moment_equity_on`]) it is computed ONCE per account, kept
    /// in the engine with the moment's bar steps' (`vike_execution::Engine::shared_equity_kept`), and reused while its
    /// key stands: the moment's number ([`CoreHot::moment_equity_gen`]), the account's
    /// `vike_execution::Account::valuation_writes` (every write that can move it) and the engine's `now_ms` (the price
    /// board's freshness reads it, and a drain moves it). So a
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
            // the moment cache's answer under a standing key (the engine's cell, which the moment's bar steps share,
            // `Engine::shared_equity_kept`), in line; a fresh valuation out of line
            if let Some(equity) =
                self.engine(engine_index).shared_equity_kept::<false>(self.hot.moment_equity_gen)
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
}
