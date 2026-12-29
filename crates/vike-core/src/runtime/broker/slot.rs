//! The root page of a slot's step lend: its types, and `grid_limits`, which files outside the role name by this path.
//! The backtest path is `crates/vike-core/src/runtime/hot/broker_slot.rs` (`StepReads::position`); a leg's row find
//! (`share_row`), a grid row's search and the `SlotHold` drop are `crates/vike-core/src/runtime/cold/broker_slot.rs`.
//!
//! What a mount slot's STEP lends its strategy and how the step holds the slot meanwhile: the reads a step answers
//! on demand ([`StepReads`]: the mount's own share, its ledger row, the engine's reads and the series' history,
//! borrowed) and the slot's hold while the strategy runs in place ([`SlotHold`], decision 0302).

use crate::runtime::cold::broker_slot::grid_of_row;

use super::*;

/// What a BAR STEP's broker (and a tick step's, and an order event's delivery's) reads when the strategy asks
/// ([`LiveBroker::stepping`]): the position and its average off the mount's OWN SHARE (its ledger row, `ledgers` at
/// `slot`: a strategy sees only what it traded, never the account's position, owner's ruling of 2026-12-23), and the
/// contract
/// value, the quote rate and the margin its leverage ceiling reads off the engine the step borrows for its strategy
/// call, so a step writes none of them first; and the series' history, borrowed from the series. NOT the grid: the
/// slot's broker keeps its mount's own ([`grid_limits`], `CoreThread::refresh_mount_trading`).
#[derive(Clone, Copy)]
pub(crate) struct StepReads<'a> {
    pub(crate) account: &'a vike_execution::Account,
    pub(crate) limits: &'a vike_model::RiskLimits,
    /// The step's symbol, the key its contract value and quote rate read. With the engine's venue, which only a
    /// declared lane reads and so only a declared lane carries ([`StepLane::DeclaredBar`]), it is the step's
    /// instrument, whose row of the mount's ledger a declared lane's position is ([`StepQuotes::share`]). The venue
    /// lent here on every lane: tick-core +2 a quote (F0 2026-12-29: its load and its store, every step).
    pub(crate) symbol: vike_marketdata::Symbol,
    /// Every slot's ledger (`CoreHot::mount_attribution`), indexed at the step broker's slot
    /// (`LiveBrokerState::slot`, never renumbered: slots are only appended) only when the strategy reads its position:
    /// the slot's own row is what the step's position reads on every lane that declares no leg. The vector, not the
    /// slot's entry, so a step lends one address and checks no bound (F0 2026-12-29, the entry lent: core +5/bar, core
    /// idle +6/bar, tick-core +8/quote); and no slot, which the read finds on the broker it is lent with (the slot lent
    /// here: tick-core +2/quote, a register kept for it up to the lend).
    pub(crate) ledgers: &'a Vec<vike_execution::MountAttribution>,
    /// The lane the reads are lent on ([`StepLane`]): a bar step's strategy reads the bar's close as `now()`, a tick
    /// step's (and an order event's delivery's) the hook's time.
    pub(crate) lane: StepLane<'a>,
    /// The series' closed history, lent by BORROW for the call ([`LiveBroker::history`]): a bar step's with its bar
    /// last, a tick step's as `on_bar` would see it. `None` on a tick step of a mount whose series holds no bar yet,
    /// which reads the state's own empty history.
    pub(crate) history: Option<&'a BarHistory>,
}

/// The lane a [`StepReads`] is lent on: a BAR step, whose strategy reads the bar's close as `now()`, with its equity
/// written before the call (`Bar`: a plain moment's steps on an account that holds no position, whose one valuation
/// costs no walk, `CoreThread::fold_run_moment_plain`) or valued when the strategy asks (`BarAsked`,
/// [`StepQuotes::equity`]: a rare step's its own, a several-member moment's step the moment's one per account
/// (`StepEquityShared`), and a one-series run's plain step and a plain moment's steps on an account that holds
/// positions one the engine keeps for the step, `Engine::moment_equity`); or a TICK step
/// (`CoreThread::step_mount_on_tick`, which lends the same kept broker, and a tick run's plain step) and an order event's
/// delivery, whose `now()` is the hook's time, with the equity valued when the strategy asks (`TickAsked`). A DECLARED
/// mount's bar step
/// (`DeclaredBar`, as `BarAsked`) and its tick step and order event (`DeclaredTick`, as `TickAsked`) answer its legs'
/// positions and prices when the strategy asks too ([`StepQuotes`]) rather than written into the broker's tables
/// before its call, and carry the step's engine's venue, with [`StepReads::symbol`] the instrument whose row their
/// position reads. A live mount's WARM bar (`BarWarm`, as `BarAsked`: `cold/warm_start.rs`'s `step_mount_warm`) is
/// a bar step whose every order is refused `warming-up` before it reaches an engine (`LiveBroker::warming_up`). In this
/// order, so the bar lanes are one range of the tag and the lanes that value the equity when asked another.
#[derive(Clone, Copy)]
pub(crate) enum StepLane<'a> {
    Bar,
    BarAsked(&'a dyn StepQuotes),
    DeclaredBar(&'a dyn StepQuotes, vike_model::Venue),
    BarWarm(&'a dyn StepQuotes),
    TickAsked(&'a dyn StepQuotes),
    DeclaredTick(&'a dyn StepQuotes, vike_model::Venue),
}

/// **A hook's reads answered on demand**: a bar step's strategy equity (`OrderBroker::equity` and the sizing verbs),
/// what `CoreThread::broker_equity` values for the step's engine, and on a [`StepLane::DeclaredBar`] or
/// [`StepLane::DeclaredTick`] lane a declared mount's legs' positions and prices, what `CoreThread::declared_views`
/// writes into the broker's `positions` and `prices` tables, by the same rows and the same reads
/// (`CoreThread::push_view`: each leg's row of the mount's ledger, priced off the engine). Nothing moves an engine while the strategy runs (its verbs only buffer), so an answer at
/// the ask is the one a write before the call held; a debug build writes them too and asserts every answer equals its
/// field or row.
pub(crate) trait StepQuotes {
    /// The step's strategy equity, valued at its first ask and kept for the call.
    fn equity(&self) -> f64;
    /// The equity [`Self::equity`] kept, `None` while the strategy asked none (nothing is valued here).
    fn asked_equity(&self) -> Option<f64>;
    /// The position row of `name` (the strategy's name of a declared row): `None` where the table holds no row of it.
    fn position(&self, name: vike_marketdata::Symbol) -> Option<f64>;
    /// The price row of `name`: `None` where the table holds no row of it (no position row, or a price the resolver
    /// cannot answer).
    fn price(&self, name: vike_marketdata::Symbol) -> Option<f64>;
    /// The size and average of `_at`'s row of the mount's ledger (the step's own instrument on a declared lane, the
    /// row its fill would book into, `share_row`): `(0, 0)` for a row the mount never traded; `None` on a lane that
    /// lends no legs, or where no row of the mount names `at`, whose step reads its own row (`StepReads::ledgers`).
    fn share(&self, _at: vike_model::InstrumentKey) -> Option<(f64, f64)> {
        None
    }
    /// The hook's own price where its lane values it when the strategy asks (an order event's and a fill's delivery,
    /// `DeliveryQuotes`, whose broker's `price` field is `NAN`: `LiveBroker::price_now`); `NAN` on every other lane,
    /// whose field is its answer.
    fn price_asked(&self) -> f64 {
        f64::NAN
    }
}

/// **`symbol`'s grid as its engine's gate rounds its orders on it** (`vike_model::RiskLimits::grid_for`: its own row
/// over the engine's scalars, the scalars alone for a symbol with no row), as `[lot_size, tick_size, min_qty,
/// min_notional]`, each `0.0` unset: what a slot's step broker keeps for the mount's own symbol
/// (`CoreThread::refresh_mount_trading`, taken again only after a grid writer's `CoreThread::grid_moved`) and a hook's
/// broker is lent, which `LiveBroker::limits_now` answers. ⚠ Never the engine's scalars alone: a mount on a symbol of
/// its engine that is not the engine's own (a backtest's second `[[mounts]]` symbol, an admitted one) read the
/// engine's symbol's tick while the gate rounded its orders on its own. Never read per step or per delivery: one
/// compare (`SymbolRows::holds_grids`) while no symbol of the engine has a grid row, a live engine's own margin row
/// (`Engine::admit_symbol`, the restore) included, and `symbol` is asked only when one has (`grid_of_row`).
#[inline]
pub(crate) fn grid_limits(
    limits: &vike_model::RiskLimits,
    symbol: impl FnOnce() -> vike_marketdata::Symbol,
) -> [f64; 4] {
    if limits.symbol_rows.holds_grids() {
        return grid_of_row(limits, symbol());
    }
    // `grid_for`'s answer with no grid row: the scalars
    [limits.lot_size, limits.tick_size, limits.min_qty, limits.min_notional]
        .map(|l| l.unwrap_or(0.0))
}

/// **A bar step's hold on its slot while the slot's strategy runs** (`CoreThread::step_mount_on_bar_over`): the
/// mount and its step broker stay in their slots, lent to the call by disjoint borrows, and an UNWIND out of the call
/// empties both slots, as taking the mount out of its slot for the call did (decision 0302: a strategy that panicked
/// is never stepped again; the unwind goes on to the fold's guard, `CoreThread::fold_guarded`, which enters the safe
/// state). The step forgets the hold once its strategy returned (`std::mem::forget`), so the normal path runs no drop:
/// the hold costs a step nothing, where a `catch_unwind` around the call is a call of its own.
pub(crate) struct SlotHold<'a> {
    pub(crate) mount: &'a mut Option<Box<Mount>>,
    pub(crate) broker: &'a mut Option<Box<crate::runtime::strategy_drive::MountBroker>>,
}
