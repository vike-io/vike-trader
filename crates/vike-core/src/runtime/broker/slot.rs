//! HOT: runs on every step of a usual run (`StepReads::position`, the `SlotHold` drop); no split without an F0.
//! What a mount slot's STEP lends its strategy and how the step holds the slot meanwhile: the reads a step answers
//! on demand ([`StepReads`]: the engine reads at the slot's kept index, [`PositionAt`], and the series' history,
//! borrowed) and the slot's hold while the strategy runs in place ([`SlotHold`], decision 0302).

use super::*;

/// Where a bar step found its symbol's position (`MountBroker::position_seen`): at an index of the account's
/// `positions`, which stays that key's while the entry there is (keys are only appended, and a restore makes a new
/// map), or held by none while the account (its `Account::values_epoch`, new at a restore) holds as many keys.
#[derive(Debug, Clone, Copy)]
pub(crate) enum PositionAt {
    At(usize),
    Absent { epoch: u64, keys: usize },
}

/// What a BAR STEP's broker (and a tick step's, and an order event's delivery's) reads from its engine when the strategy
/// asks ([`LiveBroker::stepping`]): the position and
/// its average (at the index the slot last found it, `PositionAt`), the contract value, the quote rate and the margin
/// its leverage ceiling reads, read off the engine the step borrows for its strategy call, so a step writes none of
/// them first; and the series' history, borrowed from the series. NOT the grid: the slot's broker keeps its mount's
/// own ([`grid_limits`], `CoreThread::refresh_mount_trading`).
#[derive(Clone, Copy)]
pub(crate) struct StepReads<'a> {
    pub(crate) account: &'a vike_execution::Account,
    pub(crate) limits: &'a vike_model::RiskLimits,
    /// The position's key in `account.positions`: the engine's venue, the step's symbol, `Both`.
    pub(crate) position_key: vike_execution::PositionKey,

    /// The slot's `MountBroker::position_seen`, written by a read that had to look the key up.
    pub(crate) seen: &'a std::cell::Cell<Option<(vike_marketdata::Symbol, PositionAt)>>,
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
/// [`StepQuotes::equity`]: a rare step's its own, and a one-series run's plain step and a plain moment's steps on an
/// account that holds positions one the engine keeps for the step, `Engine::moment_equity`); or a TICK step
/// (`CoreThread::step_mount_on_tick`, which lends the same kept broker, and a tick run's plain step) and an order event's
/// delivery, whose `now()` is the hook's time, with the equity valued when the strategy asks (`TickAsked`). A DECLARED
/// mount's bar step
/// (`DeclaredBar`, as `BarAsked`) and its tick step and order event (`DeclaredTick`, as `TickAsked`) answer its legs'
/// positions and prices when the strategy asks too ([`StepQuotes`]) rather than written into the broker's tables
/// before its call. In this order, so the lanes that value the equity when asked are one range of the tag.
#[derive(Clone, Copy)]
pub(crate) enum StepLane<'a> {
    Bar,
    BarAsked(&'a dyn StepQuotes),
    DeclaredBar(&'a dyn StepQuotes),
    TickAsked(&'a dyn StepQuotes),
    DeclaredTick(&'a dyn StepQuotes),
}

/// **A hook's reads answered on demand**: a bar step's strategy equity (`OrderBroker::equity` and the sizing verbs),
/// what `CoreThread::broker_equity` values for the step's engine, and on a [`StepLane::DeclaredBar`] or
/// [`StepLane::DeclaredTick`] lane a declared mount's legs' positions and prices, what `CoreThread::declared_views`
/// writes into the broker's `positions` and `prices` tables, by the same rows and the same reads
/// (`CoreThread::push_view`). Nothing moves an engine while the strategy runs (its verbs only buffer), so an answer at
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
    /// The hook's own price where its lane values it when the strategy asks (an order event's and a fill's delivery,
    /// `DeliveryQuotes`, whose broker's `price` field is `NAN`: `LiveBroker::price_now`); `NAN` on every other lane,
    /// whose field is its answer.
    fn price_asked(&self) -> f64 {
        f64::NAN
    }
}

impl StepReads<'_> {
    /// The position and its average: at the index the slot last found it, checked by its key, else looked up and
    /// the index kept.
    #[inline]
    pub(super) fn position(&self) -> (f64, f64) {
        let account = self.account;
        let symbol = self.position_key.0.symbol;
        let kept = match self.seen.get() {
            Some((seen, PositionAt::At(at))) if seen == symbol => account
                .positions
                .get_index(at)
                .filter(|(k, _)| **k == self.position_key)
                .map(|(_, p)| (p.size, p.average_price)),
            Some((seen, PositionAt::Absent { epoch, keys }))
                if seen == symbol
                    && epoch == account.values_epoch()
                    && keys == account.positions.len() =>
            {
                Some((0.0, 0.0))
            }
            _ => None,
        };
        kept.unwrap_or_else(|| self.position_found())
    }

    #[cold]
    #[inline(never)]
    fn position_found(&self) -> (f64, f64) {
        let account = self.account;
        let at = account.positions.get_index_of(&self.position_key);
        self.seen.set(Some((
            self.position_key.0.symbol,
            match at {
                Some(at) => PositionAt::At(at),
                None => PositionAt::Absent {
                    epoch: account.values_epoch(),
                    keys: account.positions.len(),
                },
            },
        )));
        at.and_then(|at| account.positions.get_index(at))
            .map_or((0.0, 0.0), |(_, p)| (p.size, p.average_price))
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

/// [`grid_limits`] of an engine holding a grid row: `grid_for`'s row search, out of the scalars' line.
#[cold]
#[inline(never)]
fn grid_of_row(limits: &vike_model::RiskLimits, symbol: vike_marketdata::Symbol) -> [f64; 4] {
    let g = limits.grid_for(symbol);
    [g.lot_size, g.tick_size, g.min_qty, g.min_notional].map(|l| l.unwrap_or(0.0))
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

impl Drop for SlotHold<'_> {
    /// Reached only by an unwind out of the strategy's call: the broker, then the mount, dropped in their slots (the
    /// order the step's two taken locals dropped in).
    ///
    /// `inline(never)` (rule R5, a rare path): unmarked, the code of the two delivery loops moved with this body's
    /// size, which a regroup of the crate's codegen units took from 1931 bytes to 187 (`dispatch_order_events` +2
    /// instructions a fill, `dispatch_applied_fills_rounds` +3); marked, both loops keep their size and their count
    /// under either grouping (F0 2026-12-25).
    #[inline(never)]
    fn drop(&mut self) {
        *self.broker = None;
        *self.mount = None;
    }
}
