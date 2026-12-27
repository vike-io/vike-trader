//! `OrderBrokerSimulator`'s state: the broker struct, the per-symbol `OrderBrokerSimulatorSymbolState` and its audit records.

use std::cell::Cell;
use std::collections::{BTreeMap, VecDeque};
use std::rc::Rc;
use std::sync::Arc;

use indexmap::IndexMap;
use vike_marketdata::{Bar, BarSeriesShared, FundingRatePoint};
#[cfg(doc)]
use vike_model::OrderBroker;
use vike_model::{
    CommissionSchedule, Fill, ForecastRow, NotActivePolicy, OrderCommissions, OrderDrop,
    OrderResting, OrderStrategyId, Position, SymbolProperties, Trade, TradingStatus,
};
use vike_risk::RiskGate;
use vike_venues::SessionCalendar;

use vike_portfolio::sizing::PositionSizer;

use super::knobs::{FillModelKind, ShortfallCover};
#[cfg(doc)]
use super::params::StrategyEngineConfig;
use super::params::{OptionExpirySource, ResolutionSource};
use vike_model::run_request::decide::DecideMode;

/// All mutable per-symbol state — ONE per symbol.
pub struct OrderBrokerSimulatorSymbolState {
    pub pos: Position,
    pub pending: Vec<OrderResting>,
    pub realized: f64,
    /// active protective stop price (None == none)
    pub stop: Option<f64>,
    pub entry_commission: f64,
    pub entry_timestamp: i64,
    /// last seen price
    pub price: f64,
    /// higher-TF aggregates: (tf, target_ms, coarse bars)
    pub tf: Vec<(String, i64, Vec<Bar>)>,
    /// granular sub-bars bucketed per coarse step
    pub sub: Vec<Vec<Bar>>,
    /// The orders of `pending` that fill by the MAKER LAW (`StrategyEngineConfig::quotes_maker`; an
    /// emulated order's child always), each `(qid, key)` as placed, the key the broker files the order by
    /// (`OrderBrokerSimulator::key_of`). They rest in `pending` like every order and are judged, committed,
    /// modified and cancelled as every order placed through the seam is; what differs is the law:
    /// `StrategyEngine::fill_tagged` (and its queued twin) fills them in their own pass, and every other pass
    /// over `pending` (the fill lanes, the in-bar rules, `cancel_all`, a protective stop's sibling cancel)
    /// leaves them where they are. An entry outlives its order until `OrderBrokerSimulator`'s
    /// `forget_ended_orders` prunes it. Empty for every run that places none.
    pub(crate) quotes: Vec<(u64, vike_model::OrderStrategyId)>,
    /// Orders HELD off the book until their release ([`OrderBrokerSimulator::submit_released`]), the live
    /// core's held table's twin: not in `pending`, so they commit no margin and no fill lane sees
    /// them until `OrderBrokerSimulator::release_held` judges and places them. Empty for every run that holds
    /// nothing.
    pub held: Vec<OrderHeldEntry>,
    /// The EMULATED orders (decision 0275, `crates/vike-simulator/src/engine/sim_broker/emulated.rs`): a pegged
    /// order or a visible size the run's venue does not hold, by the id the strategy holds for it, in accepted
    /// order, each worked through one child at a time in `quotes` by the live core's own law. Empty for every run
    /// that sends none.
    pub(crate) emulated: IndexMap<vike_model::OrderStrategyId, super::emulated::EmulatedOrder>,
    /// Cumulative variation-margin profit already settled into realized for the CURRENT position
    /// (the `SettledProfit` accumulator). Always `0.0` unless
    /// [`StrategyEngineConfig::settlement_period_ms`] is `Some` — see [`OrderBrokerSimulator::settle_variation_margin`].
    /// Reset to `0.0` whenever the position goes flat is NOT performed here: the accumulator is a
    /// run-lifetime audit total per symbol, and the basis reset makes a per-position reset
    /// unnecessary (there is never unsettled profit left behind on a flat book).
    pub settled_profit: f64,
    /// The bar the open position's first fill was booked in (`OrderBrokerSimulator::fill_bar`), where its trades'
    /// excursion windows start; `0` before any.
    pub(crate) open_bar: usize,
    /// Every trade closed on this symbol, as its index in `OrderBrokerSimulator::trades`, the bar its position opened
    /// in and the bar its closing fill was booked in: where `OrderBrokerSimulator::measure_excursions` finds its
    /// window after the run. Cold data in the hot state, placed by measurement: here it cost fewer instructions than
    /// a list on the broker (the size note in the simulator's CLAUDE.md).
    pub(crate) closed: Vec<(usize, usize, usize)>,
}

// The size the simulator's CLAUDE.md measured (its F0 rows move with it): a field change re-measures them first.
#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<OrderBrokerSimulatorSymbolState>() == 296);

/// One order of [`OrderBrokerSimulatorSymbolState::held`]: the order, the release it waits for, and the pre-trade gate's
/// terms its verb would have been judged on (`None` for a verb the gate does not judge), which are
/// judged at the release instead.
pub struct OrderHeldEntry {
    pub release: vike_model::OrderRelease,
    pub gate: Option<SizingGateTerms>,
    pub order: OrderResting,
}

/// The request terms `OrderBrokerSimulator::gate_order` judges, kept for a held order's release.
pub struct SizingGateTerms {
    pub order_type: vike_model::OrderType,
    pub price: Option<f64>,
    pub trigger: Option<f64>,
}

// Portfolio backtest outcome is the shared `TradingRecord` (see `vike_analytics::record`).

/// A funding cashflow forwarded to the mirror (`_on_funding` twin): signed cash delta.
#[derive(Debug, Clone)]
pub struct MirrorFunding {
    pub symbol: String,
    pub amount: f64,
    pub timestamp: i64,
}

/// One binary-resolution settlement applied by the opt-in [`StrategyEngineConfig::resolution`] source
/// (pm-economics lane) — the DISTINCT tag for a settlement fill. The `Fill` fed to `on_fill` is a
/// normal full-size close with `fee == 0.0` (an option expiry's: its delivery fee,
/// [`StrategyEngineConfig::delivery_fees`]) / `is_maker == false`; this record (collected in
/// [`OrderBrokerSimulator::settlements`], insertion order) is how reports and tests tell a resolution
/// settlement apart from a trading fill.
#[derive(Debug, Clone, PartialEq)]
pub struct SettlementFill {
    pub symbol: String,
    /// terminal payout price the position was closed at (`0.0` or `1.0` for a binary market)
    pub payout: f64,
    /// unsigned settled quantity (the whole open position)
    pub qty: f64,
    /// the closing side: `-1` settled a long, `+1` settled a short
    pub side: i32,
    pub timestamp: i64,
}

/// The orders placed through the seam by key ([`OrderBrokerSimulator::order_ids`]): an insertion-ordered map from a
/// key to where its order rests, `(si, qid)`, with no hashing. A key is the run's own number (the n-th order a mount
/// places is id n, keyed with its mount: `OrderBrokerSimulator::key_of`), so its entry is found by indexing a table per
/// mount by n; an emulated parent's child's key (`super::emulated::is_child`), a number below a table's start and one
/// past any table are looked up in an ordered side map. The entries keep the order they were filed in, a key filed
/// again keeps its place, and a removal closes its gap, as `IndexMap::insert` and `IndexMap::shift_remove` keep it, so
/// every iterating caller reads the same order and walks the live entries alone (2026-12-14: hashed, whether the
/// insert's probe was inlined rode on how rustc merged the crate's codegen units, +46 instructions an order).
///
/// A table holds each entry's filing NUMBER, which never changes while it is filed: the oldest entry leaving (the
/// usual end of an order) only moves `head`, and only a removal from the middle renumbers the entries after it. The
/// usual placement, a lane's next number, is one push onto its table and one onto the entries. Memory stays the
/// working set's: the removed front is dropped once it is half the entries, and a table whose slots are at least half
/// empty drops its front half, moving the few orders still filed there (a long-resting stop) into the side map.
///
/// ⚠ It is the size of the `IndexMap` it replaced (the assertion below), its tables behind one pointer: a field of
/// another size moves `OrderBrokerSimulator`'s layout and the codegen of every hot loop that reads the broker
/// (MEASURED 2026-12-14: at 88 bytes, `tick-sim 1000000 0` +5.00 instructions a quote with no order placed).
#[derive(Default)]
pub(crate) struct OrderIds {
    /// `(key, (si, qid))` in filing order from `head` on; those before `head` were removed.
    entries: Vec<(OrderStrategyId, (usize, u64))>,
    /// The first live entry.
    head: usize,
    /// The filing number of `entries[0]`: an entry's number minus `base` is its index.
    base: u64,
    /// The lanes' tables and the side map.
    tables: Box<OrderIdsTables>,
    /// Unused: the word that keeps this the `IndexMap`'s size.
    _layout: u64,
}

const _: () = assert!(
    size_of::<OrderIds>()
        == size_of::<
            IndexMap<
                OrderStrategyId,
                (usize, u64),
                std::hash::BuildHasherDefault<vike_marketdata::WordHash>,
            >,
        >()
);

/// What [`OrderIds`] finds a key's filing number in.
#[derive(Default)]
struct OrderIdsTables {
    /// Per lane: `0` a plain run's ids, `1 + m` mount `m`'s.
    lanes: Vec<OrderIdsLane>,
    /// The filing number + 1 of every key no lane's table holds.
    sparse: BTreeMap<OrderStrategyId, u64>,
}

/// One lane's table of [`OrderIds`].
#[derive(Default)]
struct OrderIdsLane {
    /// The number `slots[0]` stands for; a number below it is in `OrderIdsTables::sparse`.
    start: u64,
    /// By the order's number minus `start`: its entry's filing number + 1, `0` for none.
    slots: Vec<u64>,
    /// How many of `slots` are not `0`.
    filled: usize,
}

impl OrderIdsTables {
    /// A number at or past this is held in `sparse`, never as a table that long: no run files that many orders.
    const DENSE_NUMBERS: u64 = 1 << 32;

    /// The lane and number `key` is indexed by; `None` for a key only `sparse` can hold.
    #[inline]
    fn lane_of(key: OrderStrategyId) -> Option<(usize, u64)> {
        if super::emulated::is_child(key) {
            return None;
        }
        let (lane, n) = match OrderBrokerSimulator::split_key(key) {
            Some((mount, id)) => (mount + 1, id.map_or(0, OrderStrategyId::get)),
            None => (0, key.get()),
        };
        (n < Self::DENSE_NUMBERS).then_some((lane, n))
    }

    /// `key`'s filing number + 1, `0` when it is not filed.
    #[inline]
    fn at(&self, key: OrderStrategyId) -> u64 {
        if let Some((lane, n)) = Self::lane_of(key)
            && let Some(l) = self.lanes.get(lane)
            && n >= l.start
        {
            return l.slots.get((n - l.start) as usize).copied().unwrap_or(0);
        }
        self.sparse.get(&key).copied().unwrap_or(0)
    }

    /// Set `key`'s filing number + 1 to `at` (`0`: forget it), growing its lane's table as needed.
    fn set(&mut self, key: OrderStrategyId, at: u64) {
        if let Some((lane, n)) = Self::lane_of(key) {
            if self.lanes.len() <= lane {
                self.lanes.resize_with(lane + 1, OrderIdsLane::default);
            }
            let l = &mut self.lanes[lane];
            if n >= l.start {
                let slot = (n - l.start) as usize;
                if l.slots.len() <= slot {
                    if at == 0 {
                        return;
                    }
                    l.slots.resize(slot + 1, 0);
                }
                match (l.slots[slot] != 0, at != 0) {
                    (false, true) => l.filled += 1,
                    (true, false) => l.filled -= 1,
                    _ => {}
                }
                l.slots[slot] = at;
                return;
            }
        }
        if at == 0 {
            self.sparse.remove(&key);
        } else {
            self.sparse.insert(key, at);
        }
    }
}

impl OrderIds {
    /// A table shorter than this keeps its front, and so does `entries` while `head` is below it.
    const TRIM_FROM: usize = 64;

    pub(crate) fn get(&self, key: &OrderStrategyId) -> Option<&(usize, u64)> {
        let at = self.tables.at(*key).checked_sub(1)?;
        self.entries.get((at - self.base) as usize).map(|(_, filed)| filed)
    }

    pub(crate) fn get_mut(&mut self, key: &OrderStrategyId) -> Option<&mut (usize, u64)> {
        let at = self.tables.at(*key).checked_sub(1)?;
        self.entries.get_mut((at - self.base) as usize).map(|(_, filed)| filed)
    }

    pub(crate) fn contains_key(&self, key: &OrderStrategyId) -> bool {
        self.tables.at(*key) != 0
    }

    pub(crate) fn is_empty(&self) -> bool {
        // `entries` is cleared the moment its last live entry leaves, so live entries exist exactly when it holds any:
        // one load, as the `IndexMap`'s was (the broker asks on every bar and quote)
        self.entries.is_empty()
    }

    /// File `key` at `filed`: in its place when it is filed already, else last.
    pub(crate) fn insert(&mut self, key: OrderStrategyId, filed: (usize, u64)) {
        let at = self.base + self.entries.len() as u64 + 1;
        // the usual filing: the next number of a lane, so never filed before
        if let Some((lane, n)) = OrderIdsTables::lane_of(key)
            && let Some(l) = self.tables.lanes.get_mut(lane)
            && n >= l.start
            && (n - l.start) as usize == l.slots.len()
        {
            l.slots.push(at);
            l.filled += 1;
            self.entries.push((key, filed));
            return;
        }
        self.insert_other(key, filed, at);
    }

    /// [`Self::insert`] of a key filed already, of a lane's first or skipped number, or one the side map holds.
    #[inline(never)]
    fn insert_other(&mut self, key: OrderStrategyId, filed: (usize, u64), at: u64) {
        if let Some(was) = self.tables.at(key).checked_sub(1) {
            if let Some((_, place)) = self.entries.get_mut((was - self.base) as usize) {
                *place = filed;
            }
            return;
        }
        self.entries.push((key, filed));
        self.tables.set(key, at);
    }

    /// Forget `key`, the others keeping their order.
    pub(crate) fn shift_remove(&mut self, key: &OrderStrategyId) {
        // the usual end: a lane's slot, read and cleared once
        if let Some((lane, n)) = OrderIdsTables::lane_of(*key)
            && let Some(l) = self.tables.lanes.get_mut(lane)
            && n >= l.start
        {
            let Some(slot) = l.slots.get_mut((n - l.start) as usize) else { return };
            let Some(was) = slot.checked_sub(1) else { return };
            *slot = 0;
            l.filled -= 1;
            let trim = l.slots.len() >= Self::TRIM_FROM && 2 * l.filled <= l.slots.len();
            self.forget(was);
            if trim {
                self.trim(lane);
            }
            return;
        }
        self.shift_remove_sparse(*key);
    }

    /// [`Self::shift_remove`] of a key the side map holds. Cold and out of line, the key by value: inlined, its
    /// search took the key's address, and every order's end paid a store for it (F0 `xv-sim`, 2026-12-22).
    #[cold]
    #[inline(never)]
    fn shift_remove_sparse(&mut self, key: OrderStrategyId) {
        if let Some(was) = self.tables.sparse.remove(&key).and_then(|at| at.checked_sub(1)) {
            self.forget(was);
        }
    }

    /// Take the entry filed as number `was` out of `entries`, the others keeping their order.
    fn forget(&mut self, was: u64) {
        let index = (was - self.base) as usize;
        if index != self.head {
            self.close_gap(index);
            return;
        }
        // the oldest leaves: the front moves, and is dropped once it is half the entries
        self.head += 1;
        if self.head == self.entries.len() {
            self.base += self.head as u64;
            self.head = 0;
            self.entries.clear();
        } else if self.head >= Self::TRIM_FROM && 2 * self.head >= self.entries.len() {
            self.entries.drain(..self.head);
            self.base += self.head as u64;
            self.head = 0;
        }
    }

    /// Remove `entries[index]` (past `head`), every later entry's filing number one lower.
    #[cold]
    #[inline(never)]
    fn close_gap(&mut self, index: usize) {
        self.entries.remove(index);
        for (at, (later, _)) in self.entries.iter().enumerate().skip(index) {
            self.tables.set(*later, self.base + at as u64 + 1);
        }
    }

    /// Drop the front half of `lane`'s table, its slots at least half empty: the orders still filed there move to
    /// the side map, and the lane's start rises past them.
    #[cold]
    #[inline(never)]
    fn trim(&mut self, lane: usize) {
        let tables = &mut *self.tables;
        let Some(l) = tables.lanes.get_mut(lane) else { return };
        let half = l.slots.len() / 2;
        if l.filled == 0 {
            // no order filed in the table, so none to move: no slot is read (a run whose orders end at once trims so)
            l.slots.drain(..half);
        } else {
            for at in l.slots.drain(..half).filter(|&at| at != 0) {
                if let Some((key, _)) = self.entries.get((at - 1 - self.base) as usize) {
                    tables.sparse.insert(*key, at);
                }
                l.filled -= 1;
            }
        }
        l.start += half as u64;
    }

    /// Every `(key, (si, qid))` in filing order.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (&OrderStrategyId, &(usize, u64))> {
        self.entries[self.head..].iter().map(|(key, filed)| (key, filed))
    }

    /// Every `(si, qid)` in filing order.
    pub(crate) fn values(&self) -> impl Iterator<Item = &(usize, u64)> {
        self.iter().map(|(_, filed)| filed)
    }
}

#[cfg(test)]
#[path = "order_ids_tests.rs"]
mod order_ids_tests;

/// Engine state + strategy-facing verbs/reads — the ctx every Strategy handler receives.
pub struct OrderBrokerSimulator {
    pub symbols: Vec<String>,
    /// `symbols` interned, each on its slot's first fill or at a tick run's start (`OrderBrokerSimulator::symbol_key`;
    /// empty until one, so a bar run that fills nothing interns nothing), or all at construction under an armed gate
    /// (its per-symbol reads, `OrderBrokerSimulator::symbol_of`) or an armed closed-trade report: a fill's typed
    /// symbol (`Fill::symbol`), so a fill interns no text, and the handle a tick run finds an event's slot by and the
    /// closed-trade ledger is marked by.
    pub(crate) symbol_keys: Vec<Option<vike_marketdata::Symbol>>,
    pub bars: Vec<Rc<BarSeriesShared>>, // indexed like symbols; Rc so the dispatch loop can hand the
    // strategy a &Bar via a cheap refcount-bump handle instead of cloning (String alloc) each bar
    // — bars_for keeps reading the live series (unlike the mem::take that broke r4).
    pub n: usize,
    pub commission_rate: f64,
    pub cash: f64,
    /// The cash the run started with: the seed of the equity law (`vike_execution::delta_equity`).
    pub(crate) seed: f64,
    /// What the ledger booked besides its trades, ONE running total in event order: every fee out
    /// ([`Self::fold_fill`]) and every funding in (`−ContractValue::funding`), as the live core's
    /// `vike_execution::Account::balance` books them. A term of the equity law ([`Self::equity_now`]).
    pub(crate) balance: f64,
    /// Every closed portion's PnL and every variation-margin settlement, ONE running total in booking order
    /// across the symbols, as the live core's `vike_execution::Account::realized_pnl` books it. A term of the
    /// equity law ([`Self::equity_now`]).
    pub(crate) realized_pnl: f64,
    /// The symbols in the order of their FIRST fill, the order the live core's `vike_execution::Account::positions`
    /// holds them in: the order the equity law sums the unrealized PnL in. `booked[si]` says whether `symbols[si]`
    /// is in it.
    pub(crate) book: Vec<usize>,
    pub(crate) booked: Vec<bool>,
    /// Running NET funding cashflow (received-positive / paid-negative), the backtest twin of
    /// `vike_execution::Account.funding_paid`: the sum of every per-interval `MirrorFunding.amount`
    /// (`= -ContractValue::funding`) accrued in the bar loop. Observability only — funding already moves
    /// `cash`; this breaks it out so a report can show funding P&L distinctly. Surfaced on
    /// [`vike_analytics::TradingRecord::funding_paid`].
    pub funding_paid: f64,
    pub slippage: f64,
    /// see [`StrategyEngineConfig::slippage_amount`]
    pub slippage_amount: f64,
    pub maker_commission: f64,
    pub taker_commission: f64,
    /// The EXACT per-fill fee schedule, set by [`crate::StrategyEngine::new`] for every
    /// [`StrategyEngineConfig::commission_schedule`] shape EXCEPT the two it names as flattenable
    /// ([`CommissionSchedule::PercentMakerTaker`] and [`CommissionSchedule::Free`], for which a flat fraction
    /// is the whole shape and the arithmetic is identical). `None` there — and for the default
    /// `commission_schedule: None` — keeps the frozen `fee(size, price, rate, mult)` fold
    /// byte-identical.
    ///
    /// ⚠ The field name still says "curve" because `ProbabilityScaled`'s `p(1−p)` curve was the
    /// first shape to need it; it now carries a floor and a cap too. The name is left alone
    /// deliberately — it is `pub(crate)` and renaming it would churn call sites for a word,
    /// while `crate::StrategyEngine::new`'s own comment is the authority on what reaches it.
    pub(crate) fee_curve: Option<CommissionSchedule>,
    /// Index si -> the schedule si's fills are charged at exactly ([`StrategyEngineConfig::fee_schedules`]),
    /// `None` for a symbol on the run-wide path. EMPTY unless the run lists one.
    pub(crate) fee_by_si: Vec<Option<CommissionSchedule>>,
    /// Index si -> the index of the symbol whose mark is si's underlying
    /// ([`StrategyEngineConfig::commission_underlyings`]). EMPTY unless the run lists one, so the default fee path
    /// pays one `Vec::get`; `None` for a symbol whose schedule is not `PercentOfUnderlying`.
    pub(crate) fee_underlying_by_si: Vec<Option<usize>>,
    /// Index si -> the delivery fee an expiry settlement of si pays ([`StrategyEngineConfig::delivery_fees`]),
    /// `None` for a symbol not listed. EMPTY unless the run lists one.
    pub(crate) delivery_fee_by_si: Vec<Option<CommissionSchedule>>,
    /// Per-symbol CONTRACT VALUE (index si, see [`StrategyEngineConfig::contract_values`]): the linear value of
    /// the symbol's multiplier unless the run listed another. The ONE source of a symbol's factor: every
    /// money site reads it through its `ContractValue` methods, so a linear symbol books the product it
    /// always did and an inverse one books its settle coin.
    pub(crate) value_by_si: Vec<vike_model::ContractValue>,
    /// The conversion series of the run ([`StrategyEngineConfig::conversions`]), as it stated them.
    pub(crate) conversions: Vec<vike_execution::ConversionSeries>,
    /// Per-symbol (index si): the booking of a symbol quoted in another currency than the ledger through
    /// its series in [`Self::conversions`] (`crates/vike-simulator/src/engine/sim_broker/conversion.rs`'s
    /// module doc), whose rate in force is written into [`Self::value_by_si`]. EMPTY unless the run names one.
    pub(crate) quote_conversion_by_si: Vec<Option<super::conversion::QuoteConversionCursor>>,
    /// Per-symbol (index si): whether its series counts volume in the settle coin, an inverse symbol
    /// listed in [`StrategyEngineConfig::coin_volume`] ([`Self::coin_volume_of`]).
    pub(crate) coin_volume_by_si: Vec<bool>,
    /// Per-symbol (index si): whether it trades on a spot (cash) account, listed in
    /// [`StrategyEngineConfig::cash_symbols`] ([`Self::cash_refusal`]).
    pub(crate) cash_by_si: Vec<bool>,
    pub leverage: Option<f64>,
    /// leverage-breach outcome shape: `false` (default) = deny whole through the live gate,
    /// `true` = truncate (see [`StrategyEngineConfig::clamp_to_leverage`])
    pub clamp_to_leverage: bool,
    /// THE ONE JUDGE (deny-vs-clamp phase 2): the literal live `vike_risk::RiskGate`, mounted by
    /// [`OrderBrokerSimulator::build_risk_gate`] — `Some` exactly when a pre-trade gate is armed
    /// ([`StrategyEngineConfig::risk_limits`] given, or `leverage` mapped to `initial_margin_requirement = 1/L`)
    /// AND the clamp escape hatch is off. `None` = the submit path never builds a context and is
    /// byte-identical to the pre-phase-2 engine.
    pub(crate) risk_gate: Option<RiskGate>,
    /// see [`StrategyEngineConfig::max_mount_leverage`]
    pub(crate) max_mount_leverage: Option<f64>,
    /// Set while the mount leverage cap judges no verb: a COMBO's legs meeting the other gates
    /// (`OrderBrokerSimulator::judge_combo`, the cap judged the combo whole), and an emulated parent's drive
    /// (`OrderBrokerSimulator::drive_emulated`: the live core lowers its law's verbs unjudged).
    pub(crate) leverage_judged: bool,
    /// A capped bar hook's order lists and modifies, waiting for the hook's end to be judged in the live core's
    /// order (`mount_leverage.rs`'s "The core's order"); empty on every other run.
    pub(crate) hook_verbs: Vec<super::mount_leverage::HookVerb>,
    /// The refusal of the last order `OrderBrokerSimulator::gate_order` (or the mount leverage cap) dropped, taken by
    /// the seam end it is heard as (`Denied`, decision 0305), so a strategy hears the denial and the error, figures
    /// and all, that live's drain and engine state (`vike_core`'s `DrainRefusal`, `Engine`'s `publish_denial`). The
    /// refusal, not its code: the code is built only where a refusal is heard. Cleared when a seam order starts.
    pub(crate) gate_denial: Option<vike_risk::RefusalExecutionRisk>,
    pub maint_margin: f64,
    /// see [`StrategyEngineConfig::venue_style_liquidation`]
    pub venue_style_liquidation: bool,
    /// see [`StrategyEngineConfig::liquidation_buffer`]
    pub liquidation_buffer: f64,
    /// see [`StrategyEngineConfig::shortfall_cover`]
    pub shortfall_cover: Option<ShortfallCover>,
    /// The cuts [`StrategyEngineConfig::shortfall_cover`] has filled, counted BEFORE each one reaches
    /// `on_fill`, so a strategy that sees this move knows the fill in hand is a margin call and no
    /// order of its own.
    pub shortfall_cover_fills: u64,
    /// Per symbol, the last step and side of a fill that reduced its position, kept only while
    /// [`StrategyEngineConfig::shortfall_cover`] is set: an opening fill on that side in that step is the
    /// entry of a close-then-enter reversal, which the rule does not refuse.
    pub(crate) shortfall_reduced: Vec<Option<(usize, i32)>>,
    /// Per symbol, its position size at the start of the step, and the account's equity then; kept only while
    /// [`StrategyEngineConfig::shortfall_cover`] is set (`OrderBrokerSimulator::note_bar_start`), for the fill gate's stacking exemption.
    pub(crate) shortfall_bar_size: Vec<f64>,
    pub(crate) shortfall_bar_equity: f64,
    /// The rows the default margin call hands `vike_risk::margin_call::check_margin_call`
    /// (`StrategyEngine::run_cross_plan`): one buffer, cleared and refilled per margined bar or tick.
    pub(crate) margin_rows: Vec<vike_risk::margin_call::MarginPosition>,
    pub cash_gate: bool,
    /// see [`StrategyEngineConfig::decide`] / [`DecideMode`]
    pub decide: DecideMode,
    /// The order every cross-sectional walk takes, as indices into [`Self::symbols`] — built
    /// ONCE at construction by [`DecideMode::cross_section_order`] and read through
    /// [`Self::cross_section()`].
    ///
    /// Stored rather than recomputed because [`Self::equity_now`] is on the per-step path and is
    /// also called from inside `size_entry` for every submit: sorting `n` strings there would put
    /// a comparison-sort in the sizing path for a value that cannot change after construction
    /// (`symbols` is fixed by `StrategyEngine::new`). Under [`DecideMode::Sequential`] it is the
    /// identity permutation, which is what keeps every fold's f64 bits frozen.
    pub(crate) cross_section: Vec<usize>,
    pub(crate) active_mask: Option<Vec<(String, Vec<bool>)>>,
    pub max_open_positions: usize,
    pub max_open_long: usize,
    pub max_open_short: usize,
    pub(crate) sizer: Box<dyn PositionSizer>,
    pub volume_limit: Option<f64>,
    pub equity_peak: f64,
    pub step: usize,
    /// One `OrderDrop` (symbol, refusal, size, weight) per refused order or fill: the run's refusal diagnostics,
    /// which the run's record, its run record and its report carry (no strategy reads it). Each reason is the typed
    /// refusal itself, its catalog id and figures, pushed by the one cold function (`crate::refusals`'
    /// `push_drop`): the order kind for the bar lane's four gates
    /// (`vike_model::RefusalBacktestOrder::GateOpenCap` and its three), the volume cap and the latency rejection, and
    /// the live `RiskGate`'s own lanes from the default deny-whole submit gate
    /// ([`Self::gate_order`]), so a backtest denial says the words the live path would publish in `OrderDenied`.
    pub dropped: Vec<OrderDrop>,
    /// When each of [`Self::dropped`] was refused, aligned by index: [`Self::now`] when the drop was
    /// pushed, stamped as the clock moves on ([`Self::set_now`]) and once more at the end of a run
    /// ([`Self::stamp_drops`]); one judged at another time (`Self::judge_now`, a bar step's close) is stamped as it is
    /// pushed (`crate::refusals::push_drop_judged`). Mirrored into the run's result
    /// (`vike_analytics::TradingRecordSimulator::dropped_at`).
    pub dropped_at: Vec<i64>,
    /// ⚠ **Counts the below-min REVERSALS this engine SPLIT**, where the LIVE `RiskGate` denies the
    /// whole order.
    ///
    /// The condition: the order opposes the position, EXCEEDS it (so it flips through flat, which
    /// `vike_model::is_covered_reduce` does not treat as a reduce), and falls below a venue floor.
    /// [`Self::fill_terms`] fills the closing half and refuses the opening half in [`Self::dropped`].
    /// So neither engine opens the far side; a split still flattens where a denial would have left
    /// the position standing, because the fill lane must not strand a close.
    ///
    /// ⚠ **AT REAL VENUE FLOORS THIS IS UNREACHABLE ABOVE DUST, and that is the useful result** —
    /// the counter records it rather than discovers it.
    ///
    /// A flip must EXCEED the position, so the condition needs `|position| < flip < min_qty`: the
    /// position must ALREADY be below the floor. An opening order cannot create that state (the same
    /// floor refuses it), so it takes a prior COVERED REDUCE leaving a sub-floor remainder, or a
    /// venue RAISING its minimum over a position's life. Then the flip itself must also be below the
    /// floor. Against the real floors of a BTC perpetual as the venues listed them — binance
    /// `min_notional` 5.0, bybit 5.0, okx 1.0 — that means
    /// REVERSING A POSITION WORTH UNDER ~$5. Any strategy sizing above a few dollars per order can
    /// never reach it.
    ///
    /// The counter turns the argument above into something a run can contradict: a non-zero reading
    /// on a real profile would mean the reasoning here is wrong, and a run that reads zero cannot
    /// have moved by the split.
    pub below_min_reversals: u64,
    /// Every closed trade, in close order. Its `mae`/`mfe` read `0.0` during the run and in `Strategy::on_stop`:
    /// `OrderBrokerSimulator::measure_excursions` sets them after.
    pub trades: Vec<Trade>,
    /// Every forecast the strategy published (`OrderBroker::publish_forecast`, book W35), in the order it
    /// published them, each stamped when it was decided (a bar step's at its close, `Inputs::bar_ms` after
    /// its open; any other hook's at its `now`): mirrored into the run's result after the fold loop as
    /// `trades` is. Empty for a strategy that publishes none.
    pub forecasts: Vec<ForecastRow>,
    pub intrabar_both_hit: u32,
    pub symbol: Vec<OrderBrokerSimulatorSymbolState>, // indexed like symbols
    pub now: i64,
    /// A bar run's strategy is DECIDING: set once for `StrategyEngine::run`'s loop and cleared around every hook that
    /// is no decision (an order's end, a status change, a stop; a fill under delivery is told by
    /// `InBar::delivering`, which `OrderBroker::now` reads), so through `on_bar` and
    /// `on_bar_step` alone `OrderBroker::now` answers the bar's close (`InputView::close_of` of the step's open) and a
    /// forecast is stamped there, and their orders are judged there (`OrderBrokerSimulator::judge_now`); a step
    /// writes nothing for it. [`Self::now`] stays the event's time. False on the tick lane.
    pub(crate) deciding: bool,
    /// The engine's OWN work at a bar step's close while [`Self::deciding`] is set (the step's settle in
    /// `StrategyEngine::step_rare`, an emulated law's drive, `Self::after_decide`'s in-bar rules, the rebalances'
    /// release in `StrategyEngine::after_step_rare`): no decision, so `OrderBrokerSimulator::judge_now` answers the
    /// clock there. Set by those rare phases alone, never per step.
    pub(crate) engine_work: bool,
    pub fill_model: FillModelKind,
    /// opt-in emulator-mirroring stop release (see [`StrategyEngineConfig::emulator_release_stops`]);
    /// `false` (default) = a triggered resting stop fills same-event, byte-identical
    pub emulator_release_stops: bool,
    /// current step index (Python: strategy.index); `usize::MAX` from a bar run's start until its first step's fills
    /// are done (`StrategyEngine::run`): no bar has closed, so a strategy reads no bar and `OrderBroker::index`
    /// answers `0`, as live does before its first close (`OrderBrokerSimulator::closed_bars`). `usize::MAX - 1` on a
    /// TICK run, whose series are cut by their bars' closes, not by a step (`StrategyEngine::run_ticks`):
    /// `OrderBroker::index` answers its own closed bars there.
    pub index: usize,
    /// ledger mirror sinks (Some when mirror enabled; `_on_fill`/`_on_funding` twins): each fill
    /// with the EXACT signed fee subtracted from cash, naming no order (the mirror adapter mints ids
    /// itself). A settlement's fill reaches it too, after its [`SettlementFill`] in `settlements`.
    pub mirror_fills: Option<Vec<Fill>>,
    pub mirror_funding: Option<Vec<MirrorFunding>>,
    /// The log of every event that moved cash or a position (`ledger_events.rs`'s module doc), `Some` to record
    /// it ([`Self::start_ledger_log`]): a harness run that saves its log, and every bar run of the test build.
    pub ledger_events: Option<Vec<super::ledger_events::LedgerEvent>>,
    /// the closed-trade ledger, folding every fill on every run: what the strategy reads
    /// (`OrderBroker::closed_trades`); [`StrategyEngineConfig::closed_trades`] states its options and arms its report
    pub(crate) closed_trades: vike_trade_ledger::TradeClosedLedger,
    /// What the bar loop does after a step's hooks and before its equity point, as bits: the closed-trade ledger's
    /// marks ([`Self::AFTER_STEP_CLOSED_TRADES`]: [`StrategyEngineConfig::closed_trades`] was stated, so the ledger
    /// is marked each bar and reported) and the rebalances' release ([`Self::AFTER_STEP_REBALANCE`]: one is asked or
    /// in flight, `OrderBrokerSimulator::note_rebalances`) and a latch's keys ([`Self::AFTER_STEP_LATCH`]: a mount
    /// latched this step). ZERO on a run that arms none: the loop's ONE test of it, the one the closed-trade marks
    /// always took, is all such a run pays (F0).
    pub(crate) after_step: u8,
    /// point-in-time instrument-filter lookup, or `None` for an unconstrained fill path
    #[expect(clippy::type_complexity)]
    pub(crate) properties:
        Option<Arc<dyn Fn(&str, &str, i64) -> Option<SymbolProperties> + Send + Sync>>,
    /// Each symbol's tick from its CURRENT kept row ([`StrategyEngineConfig::kept_ticks`]), indexed like
    /// `symbols`; EMPTY when none was given.
    pub(crate) kept_tick_by_si: Vec<Option<f64>>,
    /// Each symbol's market day ([`StrategyEngineConfig::market_days`]), indexed like `symbols`; EMPTY when none was
    /// given, which answers the UTC day.
    pub(crate) market_day_by_si: Vec<vike_model::MarketDayKind>,
    /// Each symbol's tick the run's `risk_limits` STATE, indexed like `symbols`: kept apart because a
    /// properties source rewrites the gate's own copy at every check. EMPTY with no gate.
    pub(crate) stated_tick_by_si: Vec<Option<f64>>,
    /// Whether a fill can land on a lot ([`Self::held_lot`]): a properties source dates one, or the gate's limits,
    /// which nothing else rewrites, state one for some symbol. Fixed at construction, so a run with none reads no lot.
    pub(crate) lot_held: bool,
    /// Whether a fill's fold does more than book it ([`Self::fold_fill`]): log it ([`Self::ledger_events`], turned on
    /// by [`Self::start_ledger_log`]) or put the position on a lot ([`Self::lot_held`]). One byte a fill for both.
    pub(crate) fold_more: bool,
    /// A strategy read `symbols[si]`'s tick from `kept_tick_by_si`, and why (the bits of
    /// `lookups.rs`'s `KEPT_NO_RECORD`, `KEPT_RECORD_WITHOUT_TICK`), so the run's data warnings say so
    /// once (`OrderBrokerSimulator::note_kept_ticks`). Sized with `kept_tick_by_si`.
    pub(crate) kept_tick_read: Vec<Cell<u8>>,
    /// The dated record's tick a strategy reads in a run that does not snap
    /// ([`StrategyEngineConfig::dated_ticks`]); `None` reads none.
    #[expect(clippy::type_complexity)]
    pub(crate) dated_ticks: Option<Arc<dyn Fn(&str, i64) -> Option<f64> + Send + Sync>>,
    /// `(UTC day, answer)` of `dated_ticks` per symbol, indexed like `symbols`: asked once a day
    /// (`OrderBrokerSimulator::dated_record`). EMPTY without a source.
    pub(crate) dated_tick_day: Vec<Cell<(i64, Option<f64>)>>,
    /// opt-in perp funding-rate source (see [`StrategyEngineConfig::funding_source`]); `None` (default) =
    /// a bar charges no funding
    #[expect(clippy::type_complexity)]
    pub(crate) funding_source: Option<Arc<dyn Fn(&str, &str, i64) -> Option<f64> + Send + Sync>>,
    /// The per-symbol funding schedule by symbol index (see [`StrategyEngineConfig::funding_schedule`]) and
    /// the index of each list's next uncharged entry. BOTH EMPTY when no schedule was given, so the
    /// default path pays one `is_empty` branch per symbol and step.
    pub(crate) funding_schedule: Vec<Option<Arc<Vec<FundingRatePoint>>>>,
    pub(crate) funding_next: Vec<usize>,
    /// venue key used with `properties`/`funding_source` (mirrors `StrategyEngineConfig::default_venue`)
    pub(crate) venue: Option<String>,
    /// opt-in binary-resolution settlement source (see [`StrategyEngineConfig::resolution`]); `None`
    /// (default) = every path byte-identical
    pub(crate) resolution: Option<ResolutionSource>,
    /// as-of ts for the end-of-run resolution sweep (see [`StrategyEngineConfig::resolution_end_timestamp`])
    pub(crate) resolution_end_timestamp: Option<i64>,
    /// opt-in option-expiry settlement source (see [`StrategyEngineConfig::option_specs`]); `None`
    /// (default) = every path byte-identical
    pub(crate) option_specs: Option<OptionExpirySource>,
    /// as-of ts for the end-of-run option-expiry sweep (see [`StrategyEngineConfig::option_expiry_end_timestamp`])
    pub(crate) option_expiry_end_timestamp: Option<i64>,
    /// Per-symbol "this option could not settle, and that was already reported" latch, indexed like
    /// `symbols`. EMPTY unless an `option_specs` source is configured. It exists only so the warning
    /// `OrderBrokerSimulator::option_payout` raises for an option it cannot settle (a spec naming no
    /// underlying, an underlying with no price yet) fires ONCE per symbol rather than on every step
    /// (`crates/vike-simulator/src/engine/settlement.rs`'s module doc).
    pub(crate) option_unsettled_reported: Vec<bool>,
    /// What this engine found wrong with its data and ran anyway, one sentence each, handed out as
    /// `TradingRecord::data_warnings` (the harness appends its own): an expired option whose underlying
    /// had no price to settle it against, and a tick read from a current kept row. Empty for every run that finds
    /// none. Each line its note (`super::data_notes::NoteSimulatorData`) with its words.
    pub(crate) data_warnings: Vec<vike_analytics::record::DataWarning>,
    /// Per-symbol "this market has resolved / this option has expired" latch, indexed like
    /// `symbols`. EMPTY unless a `resolution` OR `option_specs` source is configured — so the
    /// default path pays a single `is_empty` branch at order intake and never allocates or indexes.
    /// Once latched it never clears: the market is settled (or the option expired) and cannot trade
    /// again (see [`Self::is_resolved`]). Shared by both terminal-settlement lanes.
    pub(crate) resolved: Vec<bool>,
    /// settlement fills applied by the `resolution` source, insertion order — the distinct
    /// settlement record (see [`SettlementFill`]); empty unless `resolution` fired
    pub settlements: Vec<SettlementFill>,
    /// opt-in variation-margin cadence in ms (see [`StrategyEngineConfig::settlement_period_ms`]); `None`
    /// (default) = the settlement hook is a single `is_none` branch and every path is byte-identical
    pub(crate) settlement_period_ms: Option<i64>,
    /// the settlement bucket (`ts.div_euclid(period)`) the run is currently inside; `None` until
    /// the first step anchors it. Always `None` when `settlement_period_ms` is `None`.
    pub(crate) settle_bucket: Option<i64>,
    /// variation-margin settlements applied, insertion order (see [`SettlementVariation`]);
    /// empty unless `settlement_period_ms` is `Some` and a position was open across a boundary
    pub variation_settlements: Vec<SettlementVariation>,
    /// opt-in stale-price wait bound (see [`StrategyEngineConfig::max_price_staleness_ms`]); `None`
    /// (default) = the freshness bookkeeping below never runs and every lane is byte-identical
    pub(crate) max_price_staleness_ms: Option<i64>,
    /// Per-symbol ts of the last FRESH PRINT, indexed like `symbols`. EMPTY unless
    /// `max_price_staleness_ms` is configured — so the default fill path pays exactly one
    /// `Option::is_none` branch and never allocates or indexes. `None` in-slot means "this symbol
    /// has not printed yet" (stale by definition — see [`vike_fills::staleness::is_stale`]).
    pub(crate) last_print_timestamp: Vec<Option<i64>>,
    /// How many times a market/market-close order was DEFERRED by the wait discipline (a
    /// diagnostic, so a run that never got a fresh print can say so instead of silently
    /// producing zero trades). Always `0` when `max_price_staleness_ms` is `None`.
    ///
    /// Mirrored onto [`vike_analytics::TradingRecordSimulator::stale_deferrals`] by both `run` and `run_ticks`,
    /// so callers that drop the engine (`run::run_backtest`, the `backtesthub` bin) can read it
    /// too — the diagnostic is not engine-owner-only.
    pub stale_deferrals: u64,
    /// Per-symbol opt-in session calendar (see [`StrategyEngineConfig::session_gate`]), indexed like
    /// `symbols`. EMPTY (default) = the gate is off and no fill lane consults it — the fill path
    /// pays a single `Vec::get`-returns-`None` branch and never indexes (mirrors `last_print_timestamp`).
    /// A `None` in-slot means "no calendar pins this symbol" ⇒ fail-permissive always-open.
    pub(crate) session: Vec<Option<SessionCalendar>>,
    /// How many times the session gate refused a fill because the venue was closed — resting
    /// orders deferred plus maker-pass and protective-stop passes skipped. A diagnostic twin of
    /// [`Self::stale_deferrals`], mirrored onto [`vike_analytics::TradingRecordSimulator::session_deferrals`] so a
    /// run with suspiciously few trades can distinguish "the venue was shut" from "the strategy
    /// never traded". Always `0` when `session_gate` is `false`.
    pub session_deferrals: u64,
    /// opt-in market-impact slippage model (see [`StrategyEngineConfig::impact`]); `None` (default) =
    /// the flat-slippage fill path, byte-identical
    pub(crate) impact: Option<Arc<dyn vike_fills::market_impact::ImpactModel>>,
    /// rolling-window length for `impact` (see [`StrategyEngineConfig::impact_window`])
    pub(crate) impact_window: usize,
    /// The TICK lane's rolling market context for `impact`, indexed like `symbols` — the tick
    /// twin of the bar lane's [`vike_fills::market_impact::window_stats`] read over `bars`.
    ///
    /// EMPTY on every other path, and sized by `StrategyEngine::run_ticks` ONLY when an `impact`
    /// model is configured — the same arm-for-the-replay-then-clear discipline as `latency` /
    /// `shadow_pos` / `books`. That is what makes the extension byte-identical by construction
    /// rather than by review: with no model the vector stays empty, [`Self::impact_context`]'s
    /// `Vec::get` returns `None`, and the bar-window read below it is the frozen line verbatim.
    ///
    /// It exists because the bar read cannot answer on a tick tape at all: `run_ticks` is
    /// routinely driven with an EMPTY `bars` series per symbol, so `window_stats` measured
    /// `None` and the model silently charged nothing — the tick lane looked wired and was inert.
    pub(crate) impact_ticks: Vec<vike_fills::market_impact::ImpactModelTickWindow>,
    /// How many fills were priced with the adverse move ON ITS FLOOR — i.e. how many times
    /// [`Self::slippage_for`] returned a fraction that would have carried the price through zero,
    /// and [`vike_fills::broker_sim::adverse_fill_price`] saturated at
    /// [`vike_fills::broker_sim::MIN_ADVERSE_FACTOR`] instead of inverting it (the case that module's
    /// docs open with). `0` on every sane run, and `0` by construction whenever the flat
    /// `slippage` is under 1.0 and no [`StrategyEngineConfig::impact`] model is configured — the default.
    /// [`StrategyEngineConfig::slippage_amount`] counts here too when it would sell a positive quote at or
    /// below zero ([`vike_fills::broker_sim::adverse_fill_amount`]), the same floor reached by a fixed amount.
    ///
    /// A diagnostic in the same spirit as [`Self::stale_deferrals`] / [`Self::session_deferrals`]
    /// and [`Self::dropped`]: a strategy reads it off its `ctx`, and a run whose cost model
    /// saturated must be able to SAY so rather than hand back a plausible-looking equity curve
    /// built on fills nobody could get. It is NOT a refusal and deliberately does not go into
    /// `dropped` — the fill happened, at the floored price — because `dropped` is the denial
    /// channel [`vike_analytics::zero_trade::aggregate_denials`] reads to explain why orders did NOT fill.
    ///
    /// Counted at [`Self::apply_fill`] ONLY: the twin `adverse_fill_price` call in
    /// `StrategyEngine`'s cash pre-check prices the same fill a second time and counting there too
    /// would double every entry. Not (yet) mirrored onto [`vike_analytics::TradingRecord`] the way the two
    /// deferral counters are, so `run::run_backtest` and the `backtesthub` bin cannot read it —
    /// that mirror touches four more construction sites and is left as its own change.
    pub slippage_saturations: u64,
    /// Fills at which an impact model (a profile's `market_impact` slippage) was CONFIGURED and
    /// then charged NOTHING, because the market
    /// context it needs could not be measured.
    ///
    /// The failure this exists for is silent by construction: [`Self::slippage_for`] falls back to
    /// the flat `slippage` when [`Self::impact_context`] answers `None`, so an operator who
    /// configured an impact model gets a run priced without one — no error, no warning, and a
    /// number that looks exactly like a priced number.
    ///
    /// ⚠ It is not hypothetical, and the cause is usually the DATA rather than the config:
    /// `vike_fills::market_impact::window_stats` folds through `measure_series`, which returns `None` on "a
    /// non-positive mean size" — so a bar series carrying `volume = 0` disables impact entirely, at
    /// every coefficient. Measured 2026-09-07 against a the CI box store whose hyperliquid bars are
    /// zero-volume in every series (and flat-OHLC besides): two runs differing only in
    /// the impact table were bit-identical, and raising the coefficients 5,000x moved nothing.
    ///
    /// A NON-ZERO count is not automatically a fault — the first fills of a run legitimately
    /// precede a measurable window. A count equal to the fill count is the loud case: impact was
    /// never priced at all.
    ///
    /// Counted at [`Self::apply_fill`] ONLY, for the reason [`Self::slippage_saturations`] gives:
    /// `StrategyEngine`'s cash pre-check prices the same fill a second time. UNLIKE that
    /// counter this one IS mirrored onto [`vike_analytics::TradingRecordSimulator::impact_unpriced`] — a diagnostic
    /// only tests can read would not have told the operator anything, which is the whole defect.
    pub impact_unpriced: u64,
    /// ORDER FILLS booked as MAKER, and its taker twin below — the REALISED maker/taker mix,
    /// counted where the fee is charged so the two can never disagree.
    ///
    /// ⚠ **It records the `is_maker` the FEE was computed under, and nothing else.** The dispatch
    /// sites set that from the order KIND rather than from crossing aggressiveness (the caveat
    /// [`Self::apply_fill`] carries in its own source), so the count inherits exactly that
    /// classification. That is the property worth having: a consumer comparing "what mix did this
    /// run realise" against "what schedule did it resolve" must read the mix the CHARGE used, not
    /// a second derivation of it.
    ///
    /// Incremented in [`Self::fold_fill`] and ONLY for an order fill — a settlement
    /// ([`Self::settle_at_payout`]) folds through the same function with `settlement = true` and no
    /// order behind it, so counting it would report a taker fill nobody placed.
    /// Mirrored onto [`vike_analytics::TradingRecordSimulator::maker_fills`] at end-of-run, like
    /// [`Self::impact_unpriced`] and for the same reason: a diagnostic only tests can read tells
    /// an operator nothing.
    pub maker_fills: u64,
    /// ORDER FILLS booked as TAKER — the other half of [`Self::maker_fills`], same rules, same
    /// increment site.
    pub taker_fills: u64,
    /// The running TOTAL of per-fill commission, the same `fee` [`Self::fold_fill`] debits from
    /// [`Self::cash`] — summed rather than recomputed, so the reported number is the charged one.
    /// Signed: a rebate-bearing schedule contributes negative terms. Order fills, and the one fee a
    /// settlement pays, an option expiry's delivery fee ([`StrategyEngineConfig::delivery_fees`]; every
    /// other settlement adds `0.0`). Mirrored onto [`vike_analytics::TradingRecord::commissions_paid`].
    pub commissions_paid: f64,
    /// What each resting order a fill left partly filled has been charged so far, by its `qid`, with
    /// its symbol: what `vike_fills::broker_sim::commission` needs to charge a per-ORDER minimum
    /// once. The simulator's own table, so `OrderResting` (which the live core's book holds too)
    /// carries none of it. Empty unless an order fills in pieces (a market-to-limit's remainder, the
    /// queue model's partial fills). [`Self::note_order_fees`] keeps and drops the entries.
    pub(crate) order_commissions: IndexMap<u64, (usize, OrderCommissions)>,
    /// [`StrategyEngineConfig::quotes_maker`]: a plain limit placed through the seam while it is set fills
    /// by the maker law (`OrderBrokerSimulatorSymbolState::quotes`).
    pub(crate) quotes_maker: bool,
    /// The ONE source of `OrderResting::qid` ([`Self::next_queue_id`]): starts at 1, `0` is unstamped.
    pub(crate) queue_id_sequence: u64,
    /// ARMED opt-in order-latency gate ([`vike_fills::latency`]). Always `None` at construction and
    /// while the BAR engine runs: `StrategyEngine::run_ticks` installs it for the duration of a
    /// tick replay and takes it back out at the end, which is what structurally guarantees the
    /// bar path and the vector kernel can never consult a latency model. While `Some`, the
    /// strategy-facing write verbs below queue their mutation instead of applying it.
    pub(crate) latency: Option<vike_fills::latency::LatencyGate>,
    /// STRATEGY-VISIBLE shadow position, indexed like `symbols` — the response leg's other half.
    ///
    /// EMPTY unless the latency gate is armed (`run_ticks` sizes it at arm time from the true
    /// positions and clears it at disarm), so every other path costs one `is_empty` branch and the
    /// frozen behavior is byte-identical. While non-empty it is advanced ONLY by fills the
    /// response leg has actually DELIVERED, and it is what [`OrderBroker::position`] returns, a maker's
    /// `position("")` included.
    ///
    /// Why it exists: `apply_fill` folds a fill into `symbol[si].pos` the instant it matches, so a
    /// strategy that POLLS its inventory (rather than accumulating it in `on_fill`) used to see
    /// every fill with zero response latency — which made the whole response leg inert for
    /// the spread maker file's `SpreadMaker`, the flagship maker, whose inventory skew
    /// and Avellaneda–Stoikov reservation price are driven by exactly that poll.
    ///
    /// Deliberately NOT shadowed: `position_of`, `pending_of`, `equity_now` and
    /// the engine's own internals, which stay EXCHANGE TRUTH — they are the accounting surface
    /// `TradingRecord` is built from, and a shadowed `on_stop` would disagree with it.
    pub(crate) shadow_pos: Vec<f64>,
    /// The replay's current L2 book per symbol, indexed like `symbols` — the state the
    /// [`FillModelKind::L2Book`] tier prices from and the [`OrderBroker::quote_vwap`] /
    /// [`OrderBroker::depth_within_price`] reads answer from.
    ///
    /// EMPTY except while `run_ticks` is replaying a tape that carries `Tick::Book` events (it
    /// sizes this at the start of the run and folds each book event into it under the
    /// [`vike_marketdata::L2Book::delta_decision`] law). Every other path — the bar engine, the vector
    /// kernel, a tick replay with no book series — leaves it empty, so those lanes pay one
    /// `Vec::get`-returns-`None` branch and are byte-identical.
    ///
    /// `Rc` rather than a bare `L2Book` for one reason, and it is not premature: delivering
    /// `Strategy::on_l2_book(&mut broker, &book)` needs the book and the broker borrowed at
    /// once. An `Rc` clone is O(1) and lets the strategy hold a real book while ALSO calling the
    /// liquidity reads above on the same broker — the alternative (moving the book out for the
    /// duration of the callback) would make a strategy's own symbol look book-less exactly inside
    /// the handler that just told it the book changed. `Rc::make_mut` clones only when a delivery
    /// borrow is still alive, which it never is by the next event, so the fold stays O(1) too.
    pub(crate) books: Vec<Option<Rc<vike_marketdata::L2Book>>>,
    /// The best bid and ask the priced tick in hand carries, `(bid, ask)`: a quote tick's, `None` on a trade
    /// print and on every bar (a `vike_marketdata::Bar` carries prices only, decision 0328). Set by `run_ticks` as
    /// each priced tick's fill pass starts (`fill_pending_tick`); the tick tier's price ([`Self::fill_price_for`]),
    /// the combos' marks and the volume cap's traded size read it.
    pub(crate) tick_quote: Option<(f64, f64)>,
    /// The release every order submitted inside [`Self::submit_released`] carries; `None` outside
    /// it, which is every other submit.
    pub(crate) releasing: Option<vike_model::OrderRelease>,
    /// The gate terms [`Self::gate_order`] deferred for the order being submitted inside a release,
    /// taken by [`Self::push_pending`] into its [`OrderHeldEntry`] entry. `None` otherwise.
    pub(crate) held_terms: Option<SizingGateTerms>,
    /// Whether [`StrategyEngineConfig::queue_model`] is set: the iceberg verb is refused under it
    /// ([`Self::submit_limit_iceberg`]).
    pub(crate) queue_model: bool,
    /// The order lists placed ([`Self::submit_group`]): their book and their held children. Empty
    /// for every run that places none.
    pub(crate) groups: super::groups::OrderLists,
    /// The combos placed ([`Self::submit_combo`]) and their legs' marks. Empty for every run that
    /// places none.
    pub(crate) combos: super::combos::Combos,
    /// The orders placed through `vike_model::OrderBroker` (decision 0269), by their key
    /// ([`Self::key_of`]: the id the strategy holds, keyed with its mount in a portfolio run, decision 0313)
    /// `→ (si, qid)`, in the order they were placed: each rests in the book of `symbols[si]`, the symbol the
    /// verb named (an order list's leg in its group), under its own `OrderResting::qid`. Empty for every run
    /// that places none. The other way, `qid → key`, is no map: the order carries its key
    /// (`vike_model::OrderResting::strategy_id`), so a fill lane's id stamp ([`Self::stamp_fill`]) is one field read.
    /// Indexed by the key's number, never hashed ([`OrderIds`]): a key is the run's own number.
    pub(crate) order_ids: OrderIds,
    /// Each mount's counter of the ids its strategy's placing verbs return (`vike_model::OrderStrategyIds`), by
    /// mount (one on a plain run): the n-th order a mount places is id n, as live.
    pub(crate) strategy_ids: Vec<vike_model::OrderStrategyIds>,
    /// The keys of `order_ids` a fill has named since they were filed, so an order's end says
    /// `Filled` rather than `Canceled` (decision 0269's wave 3: the simulator sends the end of an
    /// order placed through the seam as live does). The flag marks an order whose rest the volume cap ended
    /// (`OrderBrokerSimulator::note_volume_capped`): its end says `Canceled` in
    /// `vike_fills::fill_resolution::VOLUME_CAP_REASON`'s words instead. In this one list, never a field of its own,
    /// so the struct every fill lane reads keeps its layout (F0: one more field moved `run_ticks` +2 a quote).
    pub(crate) seam_filled: Vec<(vike_model::OrderStrategyId, bool)>,
    /// The keys of the emulated parents (`OrderBrokerSimulatorSymbolState::emulated`) placed through the seam, so
    /// their end reaches the strategy as any seam order's does. Empty for every run that places none.
    pub(crate) seam_parents: Vec<vike_model::OrderStrategyId>,
    /// `(child key, rebalance id)`: each filed child of a rebalance, so its fills and its end carry the id of the
    /// rebalance it is a child of (`vike_model::Fill::rebalance_strategy_id`). Pruned with the child's entry in
    /// `order_ids`; empty for every run that sends no rebalance.
    pub(crate) rebalance_children: Vec<(vike_model::OrderStrategyId, vike_model::OrderStrategyId)>,
    /// The ends of orders placed through the seam not yet delivered to the strategy
    /// ([`Self::ended_seam_orders`]). Both empty for every run that places none.
    pub(crate) seam_ended: Vec<vike_model::OrderEvent>,
    /// The in-bar fill rules this run switched on (`StrategyEngineConfig::in_bar`) and what their verbs
    /// filed. Every rule off and nothing filed for every run that sets none.
    pub(crate) in_bar: super::in_bar::InBar,
    /// The strategy's inputs as of the current event (`StrategyEngineConfig::inputs`, decision 0271), what
    /// `OrderBroker::input` reads. Empty for every run whose strategy declares none.
    pub(crate) inputs: super::inputs::InputView,
    /// How the fills booked now are made (`vike_model::Fill::mode`), read once per fill by `fold_fill`: `NextOpen`
    /// on the bar lane, `Tick` for a tick run (`run_ticks`), and `Close` while a close point's fills book (the
    /// granular walk's head `stage_close` put there, `StrategyEngine::fill_step_gated_at_close`), which
    /// `apply_order_fill` also stamps at the bar's end (`vike_marketdata::interval::bar_close`).
    pub(crate) fill_mode: vike_model::FillMode,
    /// The freshness bound (ms) every leg's mark must meet when a combo fills, the paper book's
    /// `combo_mark_staleness_ms` (`vike_fills::staleness::is_stale`: stale when STRICTLY older).
    /// Default 0, every leg priced at the event's own ts; a tape whose legs print a few ms apart
    /// widens it to that spacing. There is no off state.
    pub combo_mark_staleness_ms: i64,
    /// The mounts of a portfolio run (`crates/vike-simulator/src/engine/sim_broker/mounts.rs`'s module
    /// doc), in mount order. EMPTY on every other run, which is what keeps every branch they add inert.
    pub(crate) mounts: Vec<super::mounts::OrderBrokerSimulatorMount>,
    /// The mount whose hook runs now (`crate::mounted`'s composite sets it); `0` on a plain run.
    pub(crate) mount: usize,
    /// The slot whose bar the `on_bar` fan-out hands the strategy now, so the composite gives it to the
    /// mounts that trade that slot.
    pub(crate) dispatching_slot: usize,
    /// The trading status orders are judged at now (`crates/vike-simulator/src/engine/sim_broker/trading_status.rs`'s
    /// module doc): `Active` until the clock passes [`StrategyEngineConfig::trading_status`]'s first point.
    pub(crate) trading_status: TradingStatus,
    /// [`StrategyEngineConfig::trading_status`]'s points the clock has not passed yet, in order.
    pub(crate) trading_status_due: VecDeque<TradingStatus>,
    /// Whether the run's first event set the status the run starts at, which is no change the policy answers.
    pub(crate) trading_status_started: bool,
    /// see [`StrategyEngineConfig::not_active_policy`]
    pub(crate) not_active_policy: NotActivePolicy,
    /// Whether the not-active policy STOPPED the strategy (`NotActivePolicy::Stop`): it heard its `on_stop`,
    /// and no hook reaches it any more.
    pub(crate) strategy_stopped: bool,
    /// A portfolio mount latched at this close (`latch_mount`): its own trading status moved, so the bar loop tells
    /// the mounts again after the sweep (`crate::mounted`'s composite tells only the mounts whose status moved).
    pub(crate) latch_tell_pending: bool,
    /// The rebalances in flight, at most one a mount, `(mount, law)` in accepted order
    /// (`crates/vike-simulator/src/engine/sim_broker/rebalance.rs`'s module doc). EMPTY for every run that sends
    /// none; only the fill passes test it, never the bar loop.
    pub(crate) rebalances: Vec<(usize, vike_execution::rebalance::RebalanceLaw)>,
    /// The rebalances asked since the last boundary and not accepted yet, `(mount, request, cancelled)` in the order
    /// asked (`cancelled`: its strategy cancelled its id meanwhile); the boundary after the hook accepts them, so
    /// their children take their ids after every id the hook minted, as the live core's.
    pub(crate) rebalance_asks: Vec<(usize, vike_model::RebalanceRequest, bool)>,
    /// The names a strategy asked the door for that its universe does not hold, each with its own id outside the
    /// universe (`vike_model::OutsideNames`, `OrderBroker::symbol`): the run's, every mount's asks in one table.
    /// Written at the door and read in an id's words (`OrderBrokerSimulator::id_text`, a refused forecast's), never
    /// on a per-bar path.
    pub(crate) outside: std::cell::RefCell<vike_model::OutsideNames>,
    /// Per symbol, per step: the step's bar is DATA ONLY, its detail tape awake with no bar in it (the owner's
    /// main-series rule, `vike_fills::main_series::run_bar_judges`, asked by `StrategyEngine::new_shared` when
    /// `StrategyEngineConfig::granular_interval_ms` is stated), so the step judges no stop and fills no order of that
    /// symbol. Such a step's walk (`OrderBrokerSimulatorSymbolState::sub`) holds its own bar, never walked, so the fill
    /// passes route it to `StrategyEngine::fill_pending_granular` by the test they already make, and only that lane
    /// and `walked_step` read this, through `crate::engine::is_data_only`. EMPTY for every run with no such step.
    pub(crate) data_only: Vec<Vec<bool>>,
}

/// One variation-margin settlement point for one symbol — the audit record of a daily mark-to-market
/// sweep applied by the opt-in [`StrategyEngineConfig::settlement_period_ms`] cadence. Unlike a
/// [`SettlementFill`] this closes NOTHING: the position size is untouched, only its cost basis moves
/// to `mark` while `amount` crosses from unrealized into realized.
#[derive(Debug, Clone, PartialEq)]
pub struct SettlementVariation {
    pub symbol: String,
    /// settlement timestamp — the ts of the step that opened the new bucket
    pub timestamp: i64,
    /// the settlement price (that step's last seen price) the basis was reset to
    pub mark: f64,
    /// signed profit/loss realized at this settlement:
    /// `size * (mark - prior average_price) * multiplier`
    pub amount: f64,
    /// the symbol's cumulative settled profit AFTER this settlement
    /// ([`OrderBrokerSimulatorSymbolState::settled_profit`])
    pub settled_profit: f64,
}
