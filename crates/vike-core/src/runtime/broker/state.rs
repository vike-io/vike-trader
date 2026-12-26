//! HOT: runs on every step of a usual run (`lend_reads`, `clear_buffers`); no split without an F0.
//! [`LiveBrokerState`], what a hook reads and what it buffers, kept between hooks, and the trading status it reads
//! ([`MountTradingStatus`]): the state's setters, the one write of a lane's whole read side
//! ([`LiveBrokerState::lend_reads`]) and the read rules every verb and read shares (which symbol a read names, what a
//! declared mount carries). Its eight on-demand reads and its leverage inputs are `pub(super)`: private to the broker
//! module (the module doc of `runtime/broker/mod.rs`).
//!
//! **The nine buffers have ONE door** (step A1 of the core-speed study, ruling В1 of 2026-12-03): every hook and
//! every drain asks one field whether anything was buffered ([`LiveBrokerState::buffers_anything`]), not nine. A buffer
//! is a [`BrokerBuffer`] (the mass cancel a [`BrokerFlag`]): read as its `Vec` anywhere, its rows ADDED only through
//! the door ([`LiveBrokerState::buffer`], or [`LiveBrokerState::buffer_past_submissions`] for the buffers past the
//! submissions), which sets that field, so a verb that buffers without setting it does not compile (an
//! order that silently vanishes, which the venue-adapter contract forbids, is what a forgotten field would be). Rows are
//! taken out by the drain (`BrokerBuffer::drain`, `BrokerBuffer::pop`, `std::mem::take`), which leaves the field set:
//! only [`LiveBrokerState::clear_buffers`], which empties all nine, clears it. A debug build checks the field against
//! the nine at every read ([`LiveBrokerState::buffers_anything`]).
//!
//! **The door has two leaves** (the plain order path, 2026-12-25). [`LiveBrokerState::buffer`] lends the submissions
//! and the forecasts. [`LiveBrokerState::buffer_past_submissions`] lends the seven buffers past the submissions
//! (modifications, cancels, brackets, order lists, combos, emulation arms, the mass cancel) and sets
//! [`LiveBrokerState::buffered_past_submissions`] beside the first field, so the drain's door asks ONE bit whether a
//! hook buffered anything past its submissions (`hot/broker_drain.rs`'s `drain_broker_buffered`) where it
//! asked seven buffers. A verb that buffers one of the seven without setting the bit does not compile: the drain's fast
//! path would never see its row (a bracket lost in silence). A debug build checks the bit against the seven at that read.
//!
//! ⚠ **The nine buffers of a `LiveBrokerState` have ONE door** (`crates/vike-core/src/runtime/broker/state.rs`'s module
//! doc): a row is added only through `LiveBrokerState::buffer` (`buffer_past_submissions` for a buffer past the
//! submissions), which sets the one field every reader asks (`buffers_anything`); only `clear_buffers` clears it. A new
//! verb buffers through one of the two (anything else does not compile) and gets a row in
//! `runtime/broker/tests/buffered_field.rs`; a slot broker dropped holding a row is said at
//! `error!` and on the ring (`say_dropped_buffers`), never lost in silence. The one setter over EMPTY buffers is
//! `LiveBroker::spend_order_ids_through` (a quiet drain takes no id counter back, so a hook that only spent ids must
//! not be quiet); the strict check after a strategy call (`debug_check_buffered`) allows that alone.
//!

use super::*;
use vike_model::SymbolId;

/// **One of a [`LiveBrokerState`]'s order buffers**: read as its `Vec` anywhere (`len`, `is_empty`, `iter`, an index,
/// `&b.submissions` in a loop), written only through the core's one door (`LiveBrokerState::buffer`, or its leaf for
/// the buffers past the submissions, `LiveBrokerState::buffer_past_submissions`), which marks the broker as holding
/// something, or emptied by the drain. No `DerefMut` and no `Clone` (so `.clone()` is the `Vec`'s).
pub struct BrokerBuffer<T>(Vec<T>);

/// Empty, whatever `T` (a derive would ask `T: Default`, which an id is not).
impl<T> Default for BrokerBuffer<T> {
    fn default() -> Self {
        BrokerBuffer(Vec::new())
    }
}

impl<T> std::ops::Deref for BrokerBuffer<T> {
    type Target = Vec<T>;
    fn deref(&self) -> &Vec<T> {
        &self.0
    }
}

impl<T: std::fmt::Debug> std::fmt::Debug for BrokerBuffer<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl<T: PartialEq<U>, U> PartialEq<Vec<U>> for BrokerBuffer<T> {
    fn eq(&self, other: &Vec<U>) -> bool {
        self.0 == *other
    }
}

impl<T: PartialEq<U>, U, const N: usize> PartialEq<[U; N]> for BrokerBuffer<T> {
    fn eq(&self, other: &[U; N]) -> bool {
        self.0 == *other
    }
}

impl<'a, T> IntoIterator for &'a BrokerBuffer<T> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

/// A buffer taken by value is its rows (the emulation law's throwaway broker, `emulated.rs`'s `child_intents`).
impl<T> IntoIterator for BrokerBuffer<T> {
    type Item = T;
    type IntoIter = std::vec::IntoIter<T>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

impl<T> BrokerBuffer<T> {
    /// Every row, taken out in order (the drain's loops): taking rows out leaves the broker's field as it was, so a
    /// drained broker still says it buffered until [`LiveBrokerState::clear_buffers`].
    pub(crate) fn drain(&mut self, all: std::ops::RangeFull) -> std::vec::Drain<'_, T> {
        self.0.drain(all)
    }

    /// The last row, taken out (the drain's fast path for a buffer of one, `CoreThread::drain_submission_alone`): as
    /// [`Self::drain`] leaves the broker's field.
    #[inline]
    pub(crate) fn pop(&mut self) -> Option<T> {
        self.0.pop()
    }

    /// Empty the buffer, keeping its capacity ([`LiveBrokerState::clear_buffers`]). A buffer the drain already emptied,
    /// the common case, pays one length test: dropping rows stays out of line ([`drop_rows`]), so the rows' drop glue
    /// never lands in `clear_buffers`' frame.
    #[inline]
    fn clear(&mut self) {
        if !self.0.is_empty() {
            drop_rows(&mut self.0);
        }
    }
}

/// Drop every row of a buffer that still holds some ([`BrokerBuffer::clear`]): a hook's rows no drain took.
#[cold]
#[inline(never)]
fn drop_rows<T>(rows: &mut Vec<T>) {
    rows.clear();
}

/// **The mass cancel a hook asked for** (the verb `mass_cancel()`): read as a `bool` (`*b.mass_cancel`,
/// `!b.mass_cancel`), set only through the core's one door (`LiveBrokerState::buffer_past_submissions`).
#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub struct BrokerFlag(bool);

impl std::ops::Deref for BrokerFlag {
    type Target = bool;
    fn deref(&self) -> &bool {
        &self.0
    }
}

impl std::ops::Not for BrokerFlag {
    type Output = bool;
    fn not(self) -> bool {
        !self.0
    }
}

impl std::fmt::Debug for BrokerFlag {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// The submissions and the forecasts, writable: what [`LiveBrokerState::buffer`], the one door, lends a verb. The
/// seven buffers past the submissions are [`BufferedVerbsPastSubmissions`]'s, lent by the door's other leaf.
pub(crate) struct BufferedVerbs<'a> {
    pub(crate) submissions: &'a mut Vec<BufferedSubmit>,
    pub(crate) forecasts: &'a mut Vec<(Option<String>, vike_model::Forecast)>,
}

/// The seven buffers past the submissions, writable: what [`LiveBrokerState::buffer_past_submissions`] lends a verb,
/// having set [`LiveBrokerState::buffered_past_submissions`].
pub(crate) struct BufferedVerbsPastSubmissions<'a> {
    pub(crate) modifications: &'a mut Vec<BufferedModify>,
    pub(crate) cancels: &'a mut Vec<vike_model::OrderStrategyId>,
    pub(crate) brackets: &'a mut Vec<BufferedBracket>,
    pub(crate) order_lists: &'a mut Vec<BufferedOrderList>,
    pub(crate) combos: &'a mut Vec<BufferedCombo>,
    pub(crate) order_emulation_arms: &'a mut Vec<BufferedConditional>,
    pub(crate) mass_cancel: &'a mut bool,
}

/// One row of a declared mount's leg table ([`LiveBrokerState::leg_values`]): a symbol, the value one unit
/// of it is worth as its leg's account books it, the grid its engine's gate holds for it (`None`
/// without a row of its own), and the delay label its `(venue, symbol)` stream last reported
/// (decision 0140; `None` = none stated). Named for clippy's `type_complexity`.
pub(crate) type LegFacts = (
    vike_marketdata::Symbol,
    vike_model::ContractValue,
    Option<vike_model::Grid>,
    Option<vike_model::StreamDelay>,
);

/// **The trading status a hook reads** (decision 0305, [`OrderBroker::trading_status`]): the mount's own
/// route's and each declared leg's, copied from the core's status cache when the mount was last TOLD it
/// (`CoreThread::drive_strategy_trading_status`), so a hook never reads a status it has not heard. `Default`:
/// `Active` on no route, a core that tells none.
#[derive(Debug, Clone, Default)]
pub struct MountTradingStatus {
    /// The mount's own route's status (its engine's, with its budget latch): what a read of its own symbol answers.
    pub own: vike_model::TradingStatus,
    /// `(leg name, status)` of each declared leg (decision 0293: a leg may trade another account); `None`
    /// for a mount that declared none, so a single-symbol dispatch clones nothing.
    pub legs: Option<Arc<[(vike_marketdata::Symbol, vike_model::TradingStatus)]>>,
    /// The MOUNT-WIDE status (`CoreThread::mount_status`: every route folded with the budget latch), what the drain
    /// judges every order of the mount against (decision 0305, verdict 4): `trading_status(None)` answers it.
    pub mount: vike_model::TradingStatus,
}

impl MountTradingStatus {
    /// The status of every route the mount trades on, once each, its own first: what it is told. A leg's is its
    /// route's first, and not the own route. An iterator, not a `Vec`: every mount is asked at every start tell, and a
    /// mount with no leg paid a `malloc` and a `free` for its one route (F0 2026-12-12, `CoreThread::tell_statuses`).
    pub(crate) fn routes(&self) -> impl Iterator<Item = vike_model::TradingStatus> + '_ {
        let legs = self.legs.as_deref().unwrap_or_default();
        let own = self.own;
        std::iter::once(own).chain(legs.iter().enumerate().filter_map(move |(k, &(_, status))| {
            let route = status.route();
            (route != own.route() && legs[..k].iter().all(|(_, s)| s.route() != route))
                .then_some(status)
        }))
    }
}

/// The live strategy seam (R7): the unified [`Strategy`] trait's `on_bar` fires ONCE per
/// CLOSED bar of the mounted series, AFTER the client's paper fills for that bar
/// (next-open discipline: orders submitted on bar i fill during bar i+1) and after the
/// bar joined the cache. Orders go through the ONE live path — OrderClientIdGenerator → RiskGate →
/// client (paper or venue). [`LiveBroker`] is the live [`OrderBroker`]: verbs BUFFER submissions
/// (drained after the handler returns) — the deferred twin of the sim broker's direct
/// mutation. Handlers are skipped until `index >= warmup()` (the R2 gate).
///
/// What a hook reads and what it buffers, kept between hooks (a mount slot's own broker, a spare): the state a
/// [`LiveBroker`] lends a strategy for one call. `Default` is a spare's: nothing read, nothing buffered.
///
/// The EIGHT READS a bar step answers from its engine when asked (`StepReads`): the position and its average, the
/// contract value, the quote rate and the four grid limits, are PRIVATE. Every other lane writes them through the
/// setters ([`Self::set_position`], [`Self::set_contract_value`], [`Self::set_quote_rate`], [`Self::set_grid`]) and a
/// strategy reads them through the [`LiveBroker`] it is lent ([`LiveBroker::position_now`], the `OrderBroker` reads
/// and the sizing verbs), never as fields: a release-build bar step does not write them, so a field read there would be
/// the last other lane's.
#[derive(Default)]
pub struct LiveBrokerState {
    /// signed position in the mounted symbol (the engine's BOTH leg)
    pub(super) position: f64,
    /// that position's average entry price (`0.0` when flat), read with `position` from ONE lookup
    /// (`Engine::position_and_average_of`; on the fill lane `AppliedFill::average_after`, the state
    /// after THIS fill): what `vike_model::OrderBroker::average_price` answers.
    pub(super) average_price: f64,
    /// the bar's close (the engine's post-fill `price` mark). ⚠ An order event's and a fill's delivery write `NAN`:
    /// their price is valued when the strategy asks (`LiveBroker::price_now`, which every read of it goes through).
    pub price: f64,
    /// resolver-priced account equity at the pre-strategy state, **CAPPED** by
    /// `vike_config::Policy::sizing_equity_max` where one is armed — this is a SPENDING lane, so it
    /// reads `Engine::sizing_equity` (under `CoreConfig::price_config`) and not
    /// `resolved_equity`, which is what the snapshot/sampler display keep. ⚠ On the `on_fill` lane
    /// it arrives as `AppliedFill::equity_after`, capped at the fold through the shared
    /// `Engine::cap_sizing_equity` so the two spellings cannot disagree; this doc named
    /// `resolved_equity` until the ceiling landed and was stale for both.
    /// ⚠ A bar step's and an order event's equity is valued when the strategy asks (`slot::StepLane`), so on those
    /// lanes this field holds an earlier lane's: a hook reads its equity through `OrderBroker::equity`, never here.
    pub equity: f64,
    /// every closed bar of the mounted series up to and INCLUDING this one (a refcount on the core's series), as a
    /// lane wrote it; a STEP and a FILL lend the series' history by borrow instead and leave this the broker's own empty
    /// one, so a hook reads the history through [`LiveBroker::history`] (or `OrderBroker::bars`), never this field
    pub bars: BarHistory,
    /// bars.len() - 1
    pub index: usize,
    /// the hook's time (epoch ms): a bar step's OPEN; what a bar step's strategy reads through `OrderBroker::now` is
    /// its close (`LiveBroker::now`, [`Self::bar_ms`] after it), where its forecasts are journaled
    /// (`CoreThread::journal_bar_forecasts`); its orders are born, judged and lowered at the core's clock, which is
    /// that close (`CoreThread::drain_step_buffered`'s doc)
    pub now: i64,
    /// A slot's bar-step broker's BAR LENGTH (`CoreThread::mount_bar_ms`), written once, when the slot's broker is made
    /// (`CoreThread::new_mount_broker`, beside its `max_leverage`; a mount change makes the slot a new one): what
    /// `LiveBroker::now` puts a bar step's close at, so a step writes nothing for it; a trade-count series' slot has it
    /// written per bar, its bar's own width (`CoreThread::count_width`). `0` on every other broker: none of them steps.
    pub(crate) bar_ms: i64,
    /// Whether a book the slot's orders may go to asked for the in-bar facts (`ExecutionClient::wants_in_bar_facts`,
    /// `CoreCold::in_bar_facts_engines`, any of the core's: `CoreThread::books_ask_in_bar_facts`): then [`OrderBroker::place_exit_leg`] notes its leg's exit and the slot's
    /// strategy, wrapped (`crate::runtime::in_bar_facts`'s `StrategyInBarFacts`), its fill's price on what its fill's
    /// hook buffered (`BufferedSubmitTerms::exit`, `delivered_at`).
    /// Written when the slot's broker is made (`CoreThread::new_mount_broker`, `new_hook_broker`), as its leverage
    /// row is; `false` on a spare, an emulated law's and a test's.
    pub(crate) in_bar_facts: bool,
    /// What [`OrderBroker::rests_reduce_only_while_flat`] answers: `CoreConfig::rests_reduce_only_while_flat`, a
    /// history core's alone, written when the broker is made as [`Self::in_bar_facts`] is.
    pub(crate) rests_reduce_only_while_flat: bool,
    /// What one unit of the mounted symbol's quantity is worth IN ITS QUOTE CURRENCY
    /// (`Account::base_value_of`; `Linear` 1.0 default, decision 0170): the kind and per-unit factor the
    /// sizing verbs read, through `vike_model::ContractValue::unit_value`, with `quote_rate`.
    pub(super) contract_value: vike_model::ContractValue,
    /// Decision 0183's factor for the mounted symbol (`Account::quote_rate_of`): account-currency units per
    /// ONE unit of its quote currency, `1.0` when it is quoted in the account's own currency, `NaN` when it
    /// is foreign-quoted and the engine holds no rate yet (the sizing verbs then size nothing).
    pub(super) quote_rate: f64,
    /// the gate's lot grid for the mount's own symbol on its own engine (`RiskLimits::grid_for`, `slot::grid_limits`;
    /// 0.0 = no grid), the slot's copy (`CoreThread::refresh_mount_trading`) — set_holdings lands on it
    pub(super) lot_size: f64,
    /// the gate's price grid and venue floors for the mount's own symbol (`RiskLimits::grid_for`: tick_size / min_qty /
    /// min_notional; 0.0 = none) — `OrderBroker::instrument_grid` answers them with `lot_size`
    pub(super) tick_size: f64,
    pub(super) min_qty: f64,
    pub(super) min_notional: f64,
    // `pub` so the maker files' white-box tests can assert on the buffered verbs (a READ: a buffer is written only
    // through `Self::buffer`, the module doc) — a TEST-only surface (the strategy-lab crate that compiles them
    // dev-deps vike-core). The live drain still owns/empties these internally.
    pub submissions: BrokerBuffer<BufferedSubmit>,
    pub modifications: BrokerBuffer<BufferedModify>,
    /// Cancels of the orders these ids name (`OrderBroker::cancel`), resolved to an order client id at drain time by
    /// the mount's index of its ids, like modifications.
    pub cancels: BrokerBuffer<vike_model::OrderStrategyId>,
    /// **The MOUNT's counter of the ids its placing verbs mint** (decision 0313), lent into the state for one hook
    /// (`CoreThread::lend_broker`, `ready_mount_broker`) and taken back at its drain, so a mount never hands an id
    /// out twice across hooks; every placing verb of [`LiveBroker`] mints exactly its next id, a refused order's
    /// included. A spare's and a test's start empty (the first mint is 1). [`LiveBroker::order_ids`] lends it to a
    /// sandboxed child's replay, which lines it up with the ids the child minted, and
    /// [`LiveBroker::spend_order_ids_through`] raises it past the ones the child spent that the core never took.
    pub ids: vike_model::OrderStrategyIds,
    /// Per-symbol position/mark for every instrument the mount declared
    /// ([`crate::Mount::symbols`]) plus its OWN symbol, MINUS the one series that
    /// dispatched — which the scalars above already answer for, with the fresher number (this bar's
    /// close, this tick's price, this fill's `position_after`). `CoreThread::declared_views` is the
    /// authority on that partition and on which ENGINE each row is read from.
    /// EMPTY for every single-symbol mount — the reads then fall through to the `position`/`price`
    /// scalars above, byte-identically. Owned (not a borrow of engine state) so the strategy call
    /// still cannot alias the rest of the core.
    ///
    /// A Vec rather than a map: a declaration is a handful of symbols, so a linear scan beats a
    /// hash, and this is rebuilt per strategy dispatch.
    pub positions: Vec<(vike_marketdata::Symbol, f64)>,
    pub prices: Vec<(vike_marketdata::Symbol, f64)>,
    /// Per-symbol CLOSED-BAR history — the [`OrderBroker::bars`] twin of `positions`/`prices`, built by
    /// the same `CoreThread::declared_views` pass, off the same per-leg venue rule, so a leg's
    /// history, its position and its orders all name ONE book.
    ///
    /// ⚠ Unlike those two it carries EVERY declared instrument, the DISPATCHING one INCLUDED. There
    /// is no per-fill freshness to protect for a bar series (the `bars` scalar is the MOUNT's own
    /// history on every lane but bar/tick, not a per-dispatch number), and that completeness is what
    /// makes this table the membership oracle all three per-symbol reads consult — see
    /// [`LiveBrokerState::carries`].
    ///
    /// EMPTY for every single-symbol mount (one whose strategy declares no `vike_model::Strategy::symbols`,
    /// so its `MountSpec::legs` is empty), which is what keeps the ordinary dispatch byte-identical:
    /// empty ⇒ every read falls through to the scalars above exactly as it did before this table
    /// existed. Its FIRST row is the mount's own symbol, which is what [`SymbolId::OWN`] reads on a declared mount.
    ///
    /// `Arc` clones (a refcount bump), never a borrow of engine state — the same rule the rest of
    /// the ctx follows.
    pub bar_views: Vec<(vike_marketdata::Symbol, BarHistory)>,
    /// What one unit of each DECLARED symbol (the mount's own and every leg) is worth, in its quote
    /// currency, as the leg's own ACCOUNT books it (`Account::base_value_of`): the table
    /// [`OrderBroker::contract_value`] answers a named symbol from on a declared mount, beside the grid the
    /// leg's engine's gate holds for it, which [`OrderBroker::instrument_grid`] answers a LEG from (`None`
    /// when the gate holds no row of its own for the symbol), and the leg's stream label, which
    /// [`OrderBroker::data_delay`] answers a LEG from. Resolved cold, when the mount's symbols, an
    /// account's values or grids, or a stream's label change (`CoreThread::rebuild_leg_values`), and
    /// lent here by `Arc::clone`, so a dispatch looks nothing up. `None` for every single-symbol mount.
    pub leg_values: Option<Arc<[LegFacts]>>,
    /// The trading status this hook reads (decision 0305): see [`MountTradingStatus`].
    pub trading_status: MountTradingStatus,
    pub brackets: BrokerBuffer<BufferedBracket>,
    /// [`Self::submit_group`], [`Self::submit_oco`], [`Self::submit_ladder`]
    pub order_lists: BrokerBuffer<BufferedOrderList>,
    /// [`Self::submit_combo`]
    pub combos: BrokerBuffer<BufferedCombo>,
    pub order_emulation_arms: BrokerBuffer<BufferedConditional>,
    pub mass_cancel: BrokerFlag,
    /// The forecasts the strategy published this step (book W35, [`OrderBroker::publish_forecast`]), each
    /// with the universe's name for the symbol it named (`None`: the own id with no universe, the dispatching
    /// series' own, resolved at the drain; one past the universe is refused, never buffered). Not an order: the drain JOURNALS them (`vike_journal::JournalRecord::Forecast`) and sends
    /// nothing, for a latched or not-yet-priced mount too, when the core journals forecasts at all
    /// (`CoreConfig::journal_forecasts`) and at most 512 a step (the rest are refused in words and counted). Empty
    /// for a strategy that publishes none, which costs the drain one `is_empty()`.
    pub forecasts: BrokerBuffer<(Option<String>, vike_model::Forecast)>,
    /// **Whether a verb buffered anything since the buffers were last cleared**: set by [`Self::buffer`], the one door
    /// to the nine buffers, cleared only by [`Self::clear_buffers`], so it is never `false` while one holds a row (the
    /// drain empties them and leaves it set). What [`Self::buffers_anything`] answers, one read where it was nine.
    /// Also set over empty buffers by [`LiveBroker::spend_order_ids_through`], whose raised [`Self::ids`] only a drain
    /// that is not quiet takes back.
    pub(super) buffered: bool,
    /// **Whether a verb buffered anything PAST the submissions since the buffers were last cleared**: a modify, a
    /// cancel, a bracket, an order list, a combo, an emulation arm or a mass cancel. Set by
    /// [`Self::buffer_past_submissions`], the one door to those seven, cleared only by [`Self::clear_buffers`] (the
    /// drain takes their rows and leaves it set, as it leaves [`Self::buffered`]). What the drain's door reads to pick
    /// its fast path (`hot/broker_drain.rs`'s `drain_broker_buffered`), one bit where it asked seven
    /// buffers; a debug build checks it against them there, before any of the seven is drained. Written nowhere else.
    pub(crate) buffered_past_submissions: bool,
    /// The delay label of the mount's OWN `(venue, symbol)` stream (decision 0140), COPIED from
    /// `CoreCold::mount_delays` at dispatch — one `Copy` field, no lookup. `None` = no label
    /// stated. [`OrderBroker::data_delay`] answers it; information, never a gate.
    pub data_delay: Option<vike_model::StreamDelay>,
    /// The mount's INPUTS as of this dispatch's decision (decision 0271, `CoreCold::inputs` lent by
    /// `Arc::clone`): what [`OrderBroker::input`] answers. `None` for a mount that reads no input.
    pub inputs: Option<InputsAt>,
    /// The mount's CLOSED-TRADE ledger as of this dispatch (decision 0271 item 8, `CoreHot::mount_closed`
    /// lent by `Arc::clone`): what [`OrderBroker::closed_trades`] answers. `None` is an empty ledger (the mount's
    /// first fill has not come), never "keeps none": a live mount always keeps one.
    pub closed_trades: Option<Arc<vike_trade_ledger::TradeClosedLedger>>,
    /// What [`OrderBroker::leverage_ceiling`] is worked out from when the strategy asks
    /// ([`Self::set_leverage_inputs`]): the mount budget's `max_leverage` as stated and its account engine's initial
    /// margin requirement, the slot's LEVERAGE ROW (`runtime/plans.rs`). Written once per broker, never per hook: a
    /// hook broker's when it is made (it is the slot's own, `CoreCold::hook_brokers`), a bar step's cap when its
    /// broker is made (it reads the margin off the step's engine when asked), a delivery's at its fill. PRIVATE as
    /// the eight engine reads are, so a margin read on a bar step could not be another lane's.
    pub(super) max_leverage: Option<f64>,
    pub(super) initial_margin_requirement: Option<f64>,
    /// The mount's symbol UNIVERSE ([`MountUniverse`]), written once per broker, as its leverage row is
    /// ([`Self::set_universe`]), never per hook: every change of a mount's names or legs makes the slot's brokers
    /// again (`CoreThread::rebuild_mount_numbers`). `None` (no universe) on a spare, an emulated law's and a test's.
    pub(super) universe: Option<Arc<MountUniverse>>,
}

/// A live mount's symbol UNIVERSE, what a `vike_model::SymbolId` indexes: its own symbol, then each declared leg's
/// `MountLeg::name` in `Strategy::symbols`' order. Public for one read, [`Self::keys`]: a sandboxed mount's pipe
/// numbers the universe by its handles (`vike-tradehub-core`'s `remote_strategy`); the rest stays the core's.
#[derive(Debug)]
pub struct MountUniverse {
    /// What [`OrderBroker::symbols`] answers.
    pub(crate) names: Vec<String>,
    /// `names`, each interned: what [`OrderBroker::symbol_id`] matches a row's handle against.
    pub(crate) keys: Vec<vike_marketdata::Symbol>,
    /// The names the strategy asked the door for that `names` does not hold, each with its own id outside the
    /// universe ([`OrderBroker::symbol`]): the slot's, shared by every broker the slot lends, so the id a strategy
    /// kept at start is named the same by the hook that places on it. Locked at the door and in an id's words, never
    /// on a per-event path.
    pub(crate) outside: std::sync::Mutex<vike_model::OutsideNames>,
    /// The trading day each of `names`' markets keeps (decision 0329), in their order, asked of
    /// `CoreConfig::series_calendar` once, when the universe is built (`CoreThread::mount_universe`): what
    /// [`OrderBroker::market_day`] answers, so a frame a strategy builds is cut where the stores and the backtest cut it.
    /// EMPTY (a core with no series calendar, a test's universe) answers the UTC day for every symbol.
    pub(crate) market_days: Vec<vike_model::MarketDayKind>,
}

impl MountUniverse {
    /// The universe of `names`, each with its interned key, and no outside name asked yet; every market the UTC day.
    pub(crate) fn new(names: Vec<String>, keys: Vec<vike_marketdata::Symbol>) -> MountUniverse {
        MountUniverse { names, keys, outside: std::sync::Mutex::default(), market_days: Vec::new() }
    }

    /// The universe with each symbol's market day, in `names`' order (`market_days`).
    pub(crate) fn in_markets(self, market_days: Vec<vike_model::MarketDayKind>) -> MountUniverse {
        MountUniverse { market_days, ..self }
    }

    /// Each id's handle, in `SymbolId` order: `[0]` the mount's own symbol, then each declared leg's name.
    #[inline]
    #[must_use]
    pub fn keys(&self) -> &[vike_marketdata::Symbol] {
        &self.keys
    }

    /// The table of outside names, a poisoned lock's included (a door that panicked left a whole table).
    pub(crate) fn outside(&self) -> std::sync::MutexGuard<'_, vike_model::OutsideNames> {
        self.outside.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl LiveBrokerState {
    /// The signed position in the mounted symbol and its average entry price (`0.0` flat), as a lane read them.
    ///
    /// `inline(always)`: live path, runtime_latency only; no F0 row.
    #[inline(always)]
    pub fn set_position(&mut self, position: f64, average_price: f64) {
        (self.position, self.average_price) = (position, average_price);
    }

    /// What one unit of the mounted symbol is worth in its quote currency (`Account::base_value_of`).
    pub fn set_contract_value(&mut self, contract_value: vike_model::ContractValue) {
        self.contract_value = contract_value;
    }

    /// Decision 0183's factor for the mounted symbol (`Account::quote_rate_of`; `NaN`: no rate yet).
    ///
    /// `inline(always)`: live path, runtime_latency only; no F0 row.
    #[inline(always)]
    pub fn set_quote_rate(&mut self, quote_rate: f64) {
        self.quote_rate = quote_rate;
    }

    /// The gate's grid for the mounted symbol, each `0.0` when unset (`RiskLimits`).
    pub fn set_grid(&mut self, lot_size: f64, tick_size: f64, min_qty: f64, min_notional: f64) {
        (self.lot_size, self.tick_size, self.min_qty, self.min_notional) =
            (lot_size, tick_size, min_qty, min_notional);
    }

    /// [`Self::set_grid`]'s four as held, `[lot_size, tick_size, min_qty, min_notional]`.
    pub(crate) fn grid(&self) -> [f64; 4] {
        [self.lot_size, self.tick_size, self.min_qty, self.min_notional]
    }

    /// What the mount's leverage ceiling ([`OrderBroker::leverage_ceiling`]) is worked out from: its budget's
    /// `max_leverage` as stated (judged by `vike_risk::mount_leverage_cap` at the read) and its account
    /// engine's initial margin requirement (`vike_model::LeverageCeiling::margined_at` at the read).
    ///
    /// `inline(always)`: a write of the step broker's lend, once a step; F0 2026-12-08, unmarked with `lend_reads`:
    /// folio 10 full +7.4/step, folio 100 full +79.6/step.
    #[inline(always)]
    pub fn set_leverage_inputs(
        &mut self,
        max_leverage: Option<f64>,
        initial_margin_requirement: Option<f64>,
    ) {
        (self.max_leverage, self.initial_margin_requirement) =
            (max_leverage, initial_margin_requirement);
    }

    /// The mount's symbol universe ([`Self::universe()`], the slot's shared one), over whatever a spare held.
    pub(crate) fn set_universe(&mut self, universe: Option<Arc<MountUniverse>>) {
        debug_assert!(universe.as_ref().is_none_or(|u| u.names.len() == u.keys.len()));
        self.universe = universe;
    }

    /// A test's universe: `names` in order (the mount's own first, then its legs), each interned, as
    /// `CoreThread::mount_universe` builds a mount slot's, for a broker read or placed on by a leg's id.
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_universe_names(&mut self, names: &[&str]) {
        let names: Vec<String> = names.iter().map(|n| n.to_string()).collect();
        let keys = names.iter().map(|n| vike_marketdata::Symbol::new(n)).collect();
        self.set_universe(Some(Arc::new(MountUniverse::new(names, keys))));
    }

    /// A test's universe whose markets keep `days`, in `names`' order ([`Self::set_universe_names`]'s, as
    /// `CoreThread::mount_universe` types a slot's off its series calendar).
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_universe_markets(&mut self, names: &[&str], days: &[vike_model::MarketDayKind]) {
        let names: Vec<String> = names.iter().map(|n| n.to_string()).collect();
        let keys = names.iter().map(|n| vike_marketdata::Symbol::new(n)).collect();
        let universe = MountUniverse::new(names, keys).in_markets(days.to_vec());
        self.set_universe(Some(Arc::new(universe)));
    }

    /// The mount's symbol universe (the slot's shared one), `None` without one (a spare's, a test's): what a sandboxed
    /// mount's proxy lends its pipe by refcount, to number the universe by [`MountUniverse::keys`].
    #[inline]
    #[must_use]
    pub fn universe(&self) -> Option<&Arc<MountUniverse>> {
        self.universe.as_ref()
    }

    /// [`Self::universe()`]'s names, none without one.
    pub(super) fn universe_names(&self) -> &[String] {
        self.universe.as_deref().map_or(&[], |u| &u.names)
    }

    /// The two inputs [`Self::set_leverage_inputs`] wrote, for the plan's debug compare (`CoreThread::lend_broker`).
    pub(crate) fn leverage_inputs(&self) -> (Option<f64>, Option<f64>) {
        (self.max_leverage, self.initial_margin_requirement)
    }

    /// A lane's whole read side (`reads`) written over a spare (`CoreThread::lend_broker`); the spare's own empty
    /// history comes back, for the park. Every field is named below (no `..`) and every binding is used, so a field
    /// added here is decided for every lane, never left holding a previous hook's value.
    ///
    /// `inline(always)`: a lane's whole lend, once a step; F0 2026-12-08, unmarked with `set_leverage_inputs`: folio
    /// 10 full +7.4/step, folio 100 full +79.6/step.
    #[inline(always)]
    pub(crate) fn lend_reads(
        &mut self,
        reads: crate::runtime::strategy_drive::BrokerReads,
    ) -> BarHistory {
        debug_assert!(
            !self.buffered && !self.buffered_past_submissions && self.buffers_empty(),
            "a spare broker holds a buffered verb"
        );
        let LiveBrokerState {
            position,
            average_price,
            price,
            equity,
            bars,
            index,
            now,
            // a spare never steps, so `LiveBroker::now` never reads its bar length
            bar_ms: _,
            // the slot's, written when the slot's hook broker is made, never per hook
            in_bar_facts: _,
            rests_reduce_only_while_flat: _,
            contract_value,
            quote_rate,
            lot_size,
            tick_size,
            min_qty,
            min_notional,
            positions,
            prices,
            bar_views,
            leg_values,
            trading_status,
            data_delay,
            inputs,
            closed_trades,
            // the hook's own writes, empty on a spare (asserted above): `CoreThread::park_broker` cleared them
            submissions: _,
            modifications: _,
            cancels: _,
            brackets: _,
            order_lists: _,
            combos: _,
            order_emulation_arms: _,
            mass_cancel: _,
            forecasts: _,
            buffered: _,
            buffered_past_submissions: _,
            // the slot's leverage row: written when the slot's hook broker is made (`runtime/plans.rs`), never per hook
            max_leverage: _,
            initial_margin_requirement: _,
            // the mount's id counter: lent by the lend itself (`CoreThread::lend_broker`), never a read
            ids: _,
            // the slot's universe: written when the slot's hook broker is made, never per hook
            universe: _,
        } = self;
        *position = reads.position;
        *average_price = reads.average_price;
        *price = reads.price;
        *equity = reads.equity;
        let own_bars = std::mem::replace(bars, reads.bars);
        *index = reads.index;
        *now = reads.now;
        *contract_value = reads.contract_value;
        *quote_rate = reads.quote_rate;
        *lot_size = reads.lot_size;
        *tick_size = reads.tick_size;
        *min_qty = reads.min_qty;
        *min_notional = reads.min_notional;
        *positions = reads.views.positions;
        *prices = reads.views.prices;
        *bar_views = reads.views.bar_views;
        *leg_values = reads.views.leg_values;
        *trading_status = reads.trading_status;
        *data_delay = reads.data_delay;
        *inputs = reads.inputs;
        *closed_trades = reads.closed_trades;
        own_bars
    }

    /// Whether a hook buffered any write the drain acts on (an order verb, a forecast): a hook that buffered
    /// none changes nothing a publish shows (`CoreThread::drive_strategy_trading_status`). The [`Self::buffered`]
    /// field, one read: every reader (the drain's quiet answer, a step's, a tick's, a delivery's, a status tell's, a
    /// park's) asks here, and a debug build checks here that no buffer holds a row the field does not say. After the
    /// drain the field may stand over empty buffers (it took their rows); that costs a park's clear, never an order.
    pub(crate) fn buffers_anything(&self) -> bool {
        debug_assert!(
            self.buffered || self.buffers_empty(),
            "a buffer holds a row its broker's field does not say: it was written past `LiveBrokerState::buffer`"
        );
        self.buffered
    }

    /// The nine buffers, each asked: what [`Self::buffered`] stands for, read where the field is checked (a debug
    /// build) and where a broker is dropped (`CoreThread::drop_mount_brokers`, `park_mount_broker`), so a buffer a door
    /// was skipped for is said, never lost in silence.
    pub(crate) fn buffers_empty(&self) -> bool {
        self.submissions.is_empty()
            && self.modifications.is_empty()
            && self.cancels.is_empty()
            && self.brackets.is_empty()
            && self.order_lists.is_empty()
            && self.combos.is_empty()
            && self.order_emulation_arms.is_empty()
            && !self.mass_cancel
            && self.forecasts.is_empty()
    }

    /// **THE ONE DOOR to the nine buffers**, its leaf for the submissions and the forecasts
    /// ([`Self::buffer_past_submissions`] is the other seven's): marks the broker as holding something
    /// ([`Self::buffered`]) and lends them writable. Every verb that buffers writes through the door
    /// (`broker/verbs.rs`), so none can buffer and leave the field saying nothing; the strict debug check after a
    /// strategy call (`step_mount_heard`, `step_mount_on_tick`, `deliver_to_slot`) catches one that opens it and
    /// buffers nothing.
    pub(crate) fn buffer(&mut self) -> BufferedVerbs<'_> {
        self.buffered = true;
        BufferedVerbs { submissions: &mut self.submissions.0, forecasts: &mut self.forecasts.0 }
    }

    /// **The door's leaf for the seven buffers PAST the submissions**: marks the broker as holding something
    /// ([`Self::buffered`]) and as holding something past its submissions ([`Self::buffered_past_submissions`]), and
    /// lends the seven writable. The only write of any of them, so a verb that buffers a modify, a cancel, a bracket,
    /// a list, a combo, an arm or a mass cancel cannot leave the drain's fast path taking the hook for one that placed
    /// orders alone.
    ///
    /// How often: once per such verb a strategy calls (the verbs a strategy of plain orders never calls); never per
    /// bar or per message.
    pub(crate) fn buffer_past_submissions(&mut self) -> BufferedVerbsPastSubmissions<'_> {
        self.buffered = true;
        self.buffered_past_submissions = true;
        BufferedVerbsPastSubmissions {
            modifications: &mut self.modifications.0,
            cancels: &mut self.cancels.0,
            brackets: &mut self.brackets.0,
            order_lists: &mut self.order_lists.0,
            combos: &mut self.combos.0,
            order_emulation_arms: &mut self.order_emulation_arms.0,
            mass_cancel: &mut self.mass_cancel.0,
        }
    }

    /// Empty all nine buffers, keeping their capacity, and clear [`Self::buffered`] and
    /// [`Self::buffered_past_submissions`]: the ONE way either field goes back to `false` (a lent broker's park,
    /// `CoreThread::park_broker`; a slot broker's, `drop_buffered`).
    pub(crate) fn clear_buffers(&mut self) {
        self.submissions.clear();
        self.modifications.clear();
        self.cancels.clear();
        self.brackets.clear();
        self.order_lists.clear();
        self.combos.clear();
        self.order_emulation_arms.clear();
        self.mass_cancel.0 = false;
        self.forecasts.clear();
        self.buffered = false;
        self.buffered_past_submissions = false;
    }

    /// [`OrderBroker::place_exit_leg`]'s note on a broker whose book asked for the in-bar facts ([`Self::in_bar_facts`]):
    /// the leg it just buffered is one of the exit `first` names (`BufferedSubmitTerms::exit`; its mount the drain's to
    /// stamp, a broker knows no slot). Cold: such a broker's exit legs alone come here.
    #[cold]
    #[inline(never)]
    pub(crate) fn note_exit_leg(&mut self, first: vike_model::OrderStrategyId) {
        if let Some(s) = self.buffer().submissions.last_mut() {
            let exit = vike_model::InBarExit { mount: 0, first };
            s.terms.get_or_insert_with(Box::default).exit = Some(exit);
        }
    }

    /// A fill's note on such a broker, at the end of the fill's hook (`crate::runtime::in_bar_facts`'s `StrategyInBarFacts`):
    /// every order the hook buffered was placed answering the fill at `at` (`BufferedSubmitTerms::delivered_at`). The
    /// slot's broker is parked empty, so what it holds is the hook's. Cold.
    #[cold]
    #[inline(never)]
    pub(crate) fn note_delivered_at(&mut self, at: f64) {
        if self.submissions.is_empty() {
            return;
        }
        for s in self.buffer().submissions.iter_mut() {
            s.terms.get_or_insert_with(Box::default).delivered_at = Some(at);
        }
    }

    /// A debug build's STRICT check right after a strategy call on a slot's step broker (a bar step, a tick step, a
    /// delivery), which was parked with nothing buffered: the field says exactly whether a buffer holds a row (no
    /// drain has run yet to empty one under a set field), or, over empty buffers, that the call spent ids past the
    /// counter it was `lent` ([`LiveBroker::spend_order_ids_through`]).
    #[cfg(debug_assertions)]
    pub(crate) fn debug_check_buffered(&self, lent: vike_model::OrderStrategyIds) {
        let spent = self.ids.last() > lent.last();
        assert!(
            if self.buffered { !self.buffers_empty() || spent } else { self.buffers_empty() },
            "a strategy call's broker field disagrees with its nine buffers"
        );
    }

    /// The core's key for the symbol an order verb names by its id, the key its name always made: [`SymbolId::OWN`] is
    /// `None` (the mount's own, as `""` was); a declared leg its universe handle ([`MountUniverse::keys`], its name
    /// interned once); an id past the universe the key of its words ([`Self::untraded_key`]: an outside name's exact
    /// text, the key that text always made), which no leg of the mount carries, so the drain refuses it in words
    /// naming it (`resolve_intent_key`), never the mount's own.
    #[inline]
    pub(super) fn key_of(&self, symbol: SymbolId) -> Option<vike_marketdata::Symbol> {
        if symbol == SymbolId::OWN {
            return None;
        }
        let key = self.universe.as_deref().and_then(|u| u.keys.get(symbol.index()));
        Some(key.copied().unwrap_or_else(|| self.untraded_key(symbol)))
    }

    /// The key the read tables ([`Self::bar_views`], `positions`, `prices`, [`Self::leg_values`], the legs'
    /// statuses) key a read of `symbol` by, a handle compare where it was a text compare: [`SymbolId::OWN`] the
    /// mount's own (decision 0277's rule 1: on a DECLARED mount [`Self::bar_views`]' first row, which
    /// `CoreThread::declared_views` writes first, whichever series dispatched; on every other mount the empty symbol,
    /// which the scalars answer), a declared leg its handle ([`MountUniverse::keys`], interned where it was declared,
    /// the key its row was written under); `None` past the universe, a symbol the mount does not trade, which every
    /// read answers as not traded.
    #[inline]
    pub(super) fn read_key(&self, symbol: SymbolId) -> Option<vike_marketdata::Symbol> {
        if symbol == SymbolId::OWN {
            return Some(
                self.bar_views
                    .first()
                    .map_or_else(vike_marketdata::Symbol::default, |(own, _)| *own),
            );
        }
        self.universe.as_deref().and_then(|u| u.keys.get(symbol.index())).copied()
    }

    /// A forecast on an id past the universe is REFUSED (decision 0318: a strategy forecasts only a symbol of its
    /// universe): nothing is buffered, and it is said at `warn!` once per name, in words naming its text
    /// (`vike_model::OutsideNames::refuse_forecast`, from the slot's table).
    #[cold]
    pub(super) fn refuse_forecast(&self, symbol: SymbolId) {
        let said = match self.universe.as_deref() {
            Some(u) => u.outside().refuse_forecast(symbol),
            None => vike_model::OutsideNames::default().refuse_forecast(symbol),
        };
        if let Some(said) = said {
            tracing::warn!(target: "vike_core::broker", "{said}");
        }
    }

    /// The symbol a rebalance leg names by its id: the universe's handle for it (the own id the mount's own symbol,
    /// `""` with no universe), an id past it the key of its words, which the law refuses as undeclared.
    pub(super) fn leg_key(&self, symbol: SymbolId) -> vike_marketdata::Symbol {
        match self.universe.as_deref().and_then(|u| u.keys.get(symbol.index())) {
            Some(key) => *key,
            None if symbol == SymbolId::OWN => vike_marketdata::Symbol::default(),
            None => self.untraded_key(symbol),
        }
    }

    /// The key of an id past the universe: its words ([`Self::outside_words`]), interned.
    #[cold]
    fn untraded_key(&self, symbol: SymbolId) -> vike_marketdata::Symbol {
        vike_marketdata::Symbol::new(&self.outside_words(symbol))
    }

    /// The words of an id past the universe (`vike_model::OutsideNames::words`): the exact text of a name the door
    /// gave it to, else words that never show the untraded sentinel's number.
    #[cold]
    pub(super) fn outside_words(&self, symbol: SymbolId) -> String {
        match self.universe.as_deref() {
            Some(u) => u.outside().words(symbol),
            None => vike_model::OutsideNames::default().words(symbol),
        }
    }

    /// The door's answer for `name`, a text the universe does not hold ([`OrderBroker::symbol`]): its own id outside
    /// the universe, from the slot's table ([`MountUniverse::outside`]), said at `warn!` at its first ask; `None` with
    /// no universe (a spare's, a test's), which keeps no table, said too.
    #[cold]
    pub(super) fn outside_id(&self, name: &str) -> Option<SymbolId> {
        let Some(universe) = self.universe.as_deref() else {
            tracing::warn!(
                target: "vike_core::broker",
                symbol = name,
                "the strategy asked for `{name}`, which a broker with no universe does not trade: it has no id"
            );
            return None;
        };
        let (id, said) = universe.outside().door(name);
        if let Some(said) = said {
            tracing::warn!(target: "vike_core::broker", symbol = name, "{said}");
        }
        Some(id)
    }

    /// Whether a read of `symbol` is the own symbol of a mount that declared no leg: the scalars answer it, the
    /// answer the tables' walk gives it, without the walk (a strategy asks every bar).
    #[inline]
    pub(super) fn own_plain(&self, symbol: SymbolId) -> bool {
        symbol == SymbolId::OWN && self.bar_views.is_empty()
    }

    /// [`OrderBroker::trading_status`] of an id other than the own: a declared leg's route's, the own route's for
    /// the own symbol's name and an id past the universe. Out of line, so the own id's read stays a field read
    /// where it is asked; by reference, so every arm of the read hands back a place and the answer is copied once (by
    /// value, each arm's answer went through a temporary: +2 instr a read, 2026-12-12).
    #[inline(never)]
    pub(super) fn leg_status(&self, symbol: SymbolId) -> &vike_model::TradingStatus {
        let own = &self.trading_status.own;
        let Some(symbol) = self.read_key(symbol) else { return own };
        if self.names_own(symbol) {
            return own;
        }
        self.trading_status
            .legs
            .as_deref()
            .and_then(|legs| legs.iter().find(|(s, _)| *s == symbol).map(|(_, status)| status))
            .unwrap_or(own)
    }

    /// [`OrderBroker::data_delay`] of an id other than the own: a declared leg's stream label, the own stream's for the
    /// own symbol's key (and any id on an undeclared mount), `None` past the universe. Out of line, as
    /// [`Self::leg_status`] is: in line, the walk's registers were saved and restored on the own id's read too (26
    /// instr a read, 2026-12-12).
    #[inline(never)]
    pub(super) fn leg_delay(&self, symbol: SymbolId) -> Option<vike_model::StreamDelay> {
        let symbol = self.read_key(symbol)?;
        if self.names_own(symbol) {
            return self.data_delay;
        }
        self.leg_values
            .as_deref()?
            .iter()
            .find(|(s, ..)| *s == symbol)
            .and_then(|(.., delay)| *delay)
    }

    /// Whether a read keyed `symbol` ([`Self::read_key`]) asks about the mount's OWN stream (its delay label and the
    /// gate's grid, which the ctx carries for the mount's own symbol alone): any symbol on an undeclared mount, the
    /// own symbol's key on a declared one (what [`SymbolId::OWN`] reads there).
    pub(super) fn names_own(&self, symbol: vike_marketdata::Symbol) -> bool {
        self.bar_views.first().is_none_or(|(own, _)| *own == symbol)
    }

    /// A per-symbol read, or `None` for "this table cannot answer" — which [`OrderBroker::position`] /
    /// [`OrderBroker::price`] then resolve through [`LiveBrokerState::carries`], NOT by falling back blindly.
    /// Empty table (every single-symbol mount) never answers.
    ///
    /// ⚠ A miss is one of exactly THREE things, and they do not get the same answer. (1) The
    /// DISPATCHING symbol on the fill lane, which `CoreThread::declared_views` deliberately leaves
    /// out so the scalar — this fill's `position_after` — stays the answer. (2) A declared leg whose
    /// PRICE the resolver could not produce (the position row still landed; see
    /// `CoreThread::push_view`). (3) A symbol this mount never declared, which gets the EMPTY answer
    /// rather than the dispatching series' number.
    pub(super) fn declared_read(
        &self,
        table: &[(vike_marketdata::Symbol, f64)],
        symbol: vike_marketdata::Symbol,
    ) -> Option<f64> {
        table.iter().find(|(s, _)| *s == symbol).map(|(_, v)| *v)
    }

    /// **Is `symbol` an instrument this broker can answer about at all?**
    ///
    /// This is the one predicate that separates "the mount carries it, the tables just did not have
    /// a row this dispatch" from "the mount does not carry it", and it reads [`Self::bar_views`]
    /// because that table alone is COMPLETE for the declared set (`positions` drops the fill lane's
    /// dispatching symbol; `prices` drops anything the resolver could not price).
    ///
    /// Two shapes answer TRUE without a lookup, and both are load-bearing:
    ///
    /// - an EMPTY table ⇒ a single-symbol mount, where [`OrderBroker::bars`]' own contract licenses
    ///   ignoring the argument, `resolve_intent_key` likewise routes every intent to the mount's
    ///   own symbol, and shipped strategies pass the mount's symbol meaning "mine". Answering
    ///   "not carried" there would break every strategy running today to fix a mount shape that does
    ///   not exist yet.
    /// - the OWN id ⇒ "my mount": [`Self::read_key`] gives it the table's first row.
    pub(super) fn carries(&self, symbol: vike_marketdata::Symbol) -> bool {
        self.bar_views.is_empty() || self.bar_views.iter().any(|(s, _)| *s == symbol)
    }

    /// A sizing answer of the one law (`vike_model::ContractValue::unit_value`, decision 0170 item 9 as
    /// amended 2026-11-08), passed through; `None` (the symbol is quoted in a currency the engine holds
    /// no rate for) is said ONCE per process at `error!`, and the verb then sizes nothing, never at par.
    pub(super) fn said<T>(answer: Option<T>, verb: &str) -> Option<T> {
        if answer.is_none() {
            Self::refuse_unrated(verb);
        }
        answer
    }

    #[cold]
    fn refuse_unrated(verb: &str) {
        static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if !SAID.swap(true, std::sync::atomic::Ordering::Relaxed) {
            tracing::error!(
                target: "vike_core::broker",
                verb,
                "REFUSED: the mounted symbol is quoted in a currency this engine holds no rate for \
                 yet, so a value or a percent of equity has no size; size it in units with \
                 order_target (said once per process)"
            );
        }
    }
}
