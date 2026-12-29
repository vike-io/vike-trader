//! ConditionalArms — core-side emulated conditional orders (stop / trailing, and the three that
//! release a limit, below) for venues (or strategies) without native support. Port of
//! `exec/conditionals.py::ConditionalArms` (registration bypasses the gate; the FIRE goes through
//! the ONE live path as a plain market — `live_portfolio_engine.py::check_conditionals` fires
//! BEFORE `strategy.on_bar` each closed bar). The trigger predicate is the r1-parity oracle
//! `vike_model::order_fill_price` — trailing extremes ratchet IN PLACE on no-fire, exactly
//! like the Python book (and the backtest engine).
//!
//! Tick-driven upgrade (Rust-native, `CoreConfig::conditionals_on_ticks`): the same
//! book can be checked against tick prices via a degenerate OHLC bar — intra-bar
//! triggering Python explicitly lacks (`conditionals.py` names the bar-close fidelity gap).
//! One book per core (the mount's single (venue, symbol) series today; per-symbol books
//! arrive with the multi-mount runtime).
//!
//! **A bar its ticks judged does not judge again** (decision 0285's "A bar the quotes already covered judges no
//! order"; the simulator's tick run judges no bar): an arm a tick, a quote or a mark judged since its book's last
//! closed bar is not judged on that bar ([`ConditionalArms::check_bar`]). The ticks judged its stretch at the terms of
//! each moment; the bar's range would judge those prices again at the terms they moved (a ratcheted extreme, an
//! adjustment, an activation), and an arm armed inside the bar on prices from before it. A stretch of the bar no tick
//! showed (a feed gap, a wick only the venue's candle holds) is not judged either: the next tick judges the price
//! where it stands. The mark is memory only: no `Snapshot`, journal record or hash reads it. A restart is one more
//! gap: a restored arm a tick lane judges comes back marked, so the bar open across the restart does not judge again
//! the prices the ticks judged before the stop ([`ConditionalArms::mark_restored`]); a paper engine's arm, which its
//! book's quotes judge, comes back marked too ([`OrderEmulationBook::mark_restored_on_paper`]).
//!
//! **One lane at a time** (`LaneOrder`): a book's arms are judged by the best price lane that spoke in the last
//! `LANE_SILENT_MS`, never by two at once. Each lane arrives in the venue's order, but two lanes of one symbol do not
//! (a depth batch's top behind a newer quote, a print on its own socket), and a judged arm must not meet an older price
//! after a newer one: it would fire, or ratchet, on a price that was already history. The tick family leads with the
//! lane a tick backtest of the venue replays (`vike_venues::venue_history_facts::tick_tape_lead_for`: prints where the
//! store holds no quotes, quotes elsewhere; backtest = live), then the other of quotes and prints, then a book's top,
//! which the simulator never judges an order on. The mark family leads with the venue's own mark, then the price tap's
//! top (decision 0245, verdict 3: "an engine never alternates between an exchange mark and a mid"). A lower lane judges
//! once the higher one has been silent that long (0245's figure), so an arm whose lane died is still protected. The
//! order is memory only, like the mark above, and a fact of the book's key rather than of an arm.
//!
//! Trigger-source law (w2 `trigger_by`): each arm carries the [`TriggerBy`] source it was
//! requested with ([`OrderEmulationArm`]), and every check names the [`OrderEmulationPriceLane`] its price came
//! from — `None`/`Last` arms evaluate on trade/bar prices (`check_bar`/`check_price`, today's
//! law, byte-identical), `Mark` arms ONLY on the mark lane (`check_mark`, fed from the conflated
//! mark drain — ALWAYS on when a Mark arm rests, not gated by `conditionals_on_ticks`, because
//! the mark lane has no bar-close equivalent). This is what lets the emulator reproduce a
//! mark-triggering venue's timing (`crates/vike-bridge-core/src/trigger.rs` says which) instead of firing everything off last.
//!
//! **Five kinds, two releases.** A `Stop`, a `Trailing` stop and a market-if-touched `TakeProfit` (no
//! limit) fire a MARKET; a `StopLimit`, a limit-if-touched `TakeProfit` and a `TrailingLimit` fire a
//! LIMIT at [`OrderEmulationFire::limit`] (the stop-limit's limit, the trailing-limit's stop level less its
//! offset for a sell, plus it for a buy). The book decides only the TRIGGER: whether the limit then
//! fills is the venue's, so an arm whose trigger the oracle crossed fires whether or not the bar reached
//! its limit (the oracle turns such an order into its `Limit` in place; that copy is dropped with the
//! arm). A trailing stop or trailing-limit with an [`OrderResting::activation`] trails nothing until a
//! price reaches the level (a sell's from below, a buy's from above), and is judged on every bar it lives
//! by the simulator's and the paper book's walk along the bar's path
//! (`vike_fills::fill_model::trailing_path_fill`, decision 0261): the bar that activates it fires it when
//! the path then falls through its stop, where the backtest exits (backtest = live). A tick, a quote and
//! a mark are one-price bars, on which the walk is the plain law.
//!
//! **The attributes wave's three forms** (decision 0267, held only as an operator's or a mount's
//! core-held reduce-only exit): a `TrailingTakeProfit` (the if-touched mirror of the trailing stop, a
//! market or, with an offset, a limit off its trigger), a trailing kind whose distance is a PERCENT of
//! its extreme ([`OrderResting::trail_percent`]), and a `Stop` or `StopLimit` with an ADJUSTMENT
//! ([`OrderResting::adjust`]) that turns it, in place and once, into its target. All three are the
//! oracle's laws (`vike_model::order_fill_price`); the book only holds them and reads their level.
//!
//! **The conditional ARMS live under their arm id's KEY** (decision 0317): `ConditionalArms` is a
//! `Vec` of `(OrderIdKey, OrderEmulationArm, bool)` in fire order (the bool: a tick judged the arm since the book's last closed bar) (a walk of keys finds one), `OrderEmulationFire::arm` is the
//! key, and `cond_engine`, the spent operator's ids, `stop_holds` and `stop_refusals` are `vike_execution::OrderKeyMap`s
//! (sorted, a binary search); the operator's id an arm was armed under is its row's `OrderEmulationArmRoute::named`, and
//! a fired stop's close is kept by its orders' NUMBERS (`OrderEmulationStopClose::closes`, which `fold_venue_event` meets
//! by number). An arm id is keyed once where its text comes in (an operator's
//! cancel, modify or disarm at its door, the restore) in the core's table, `mint_arm_id` builds a session's key from the core's arm row and its number with no parse, and it is rendered (`CoreThread::name_of_key`) only for a
//! journal record, a note, a published row or a `Snapshot`. ⚠ A walk of an `OrderKeyMap` is in the PROCESS's key order: a
//! sweep that journals several disarms sorts them by their TEXT (`clear_stale_core_held_stops`), as the journal and a
//! replay must see one order. A test names an arm through the core's table (`armed_ids`, `arm_route`, `arm_id_named_by`;
//! a book a test builds alone, `crate::emulator`'s `arm_key`).

use indexmap::IndexMap;
use vike_execution::emulated::OrderEmulationLaw;
use vike_marketdata::Bar;
use vike_model::orders::client_id::OrderIdKey;
use vike_model::{Fill, OrderEvent, OrderKind, OrderResting, TriggerBy};

mod arm;
mod book;
mod conditional_arms;

/// A fired conditional: submit through the gate as a MARKET, or as a LIMIT at [`Self::limit`].
#[derive(Debug, Clone, PartialEq)]
pub struct OrderEmulationFire {
    /// the KEY of the runtime-minted id of the arm that fired (decision 0317): its text is the journal's
    /// [`vike_journal::JournalRecord::OrderEmulationFire`] key, so a replayed fire is attributable to the arm it
    /// consumed (emulator-journal PR-1), rendered where the record is written.
    pub arm: OrderIdKey,
    pub side: i32,
    pub qty: f64,
    /// the oracle's trigger fill price (diagnostic only — the live fill is the venue's); for a limit
    /// the bar did not reach, the bar's close (on a tick, the price the order came alive at)
    pub trigger_price: f64,
    /// The LIMIT this fire releases; `None` releases a market (a stop, a trailing stop, a
    /// market-if-touched take-profit).
    pub limit: Option<f64>,
    /// The arm as it rested, copied at the fire (a trailing arm's extreme as it stood). A core-held
    /// reduce-only arm that is held back, or re-armed after a refused close, is put back with exactly
    /// these terms (`trigger_price` is the fill price, which can be a gap's, not the arm's).
    pub armed: OrderEmulationArm,
}

/// The price LANE a book check is fed from — which price series produced the price under test.
/// [`TriggerBy`] names what an ARM requests; this names what a CHECK carries; the two meet in
/// [`OrderEmulationArm::evaluates_on`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrderEmulationPriceLane {
    /// trade/bar prices — closed bars ([`ConditionalArms::check_bar`]) and the quote/trade/book
    /// tick path ([`ConditionalArms::check_quote`]); today's only lane before `trigger_by`
    Last,
    /// the core's mark lane ([`ConditionalArms::check_mark`] — `Ingest::Market` mark ticks)
    Mark,
}

/// One resting arm: the oracle's [`OrderResting`] plus the requested trigger source.
/// `trigger_by` `None`/`Some(Last)` evaluates on the [`OrderEmulationPriceLane::Last`] lane (today's law,
/// byte-identical); `Some(Mark)` on the mark lane ONLY (no bar/tick ever fires it, and its
/// trailing extreme ratchets on mark prices only). `Some(Index)` matches NO lane — the core has
/// no index lane; the runtime refuses such an arm at apply time, and one smuggled in anyway
/// (e.g. a hand-edited journal) rests INERT rather than firing off the wrong series.
#[derive(Debug, Clone, PartialEq)]
pub struct OrderEmulationArm {
    pub order: OrderResting,
    pub trigger_by: Option<TriggerBy>,
}

/// Whether `o` trails: a price trail or a percent one ([`OrderResting::trail_distance`] reads either).
#[inline]
fn trails(o: &OrderResting) -> bool {
    o.trail.is_some() || o.trail_percent.is_some()
}

/// How long a lane may be silent before a lower one of its family judges (the module doc's "One lane at a time"):
/// decision 0245's `NATIVE_MARK_FRESH`, the price tap's own stand-aside window for a venue's mark.
pub(crate) const LANE_SILENT_MS: i64 = 5_000;

/// **Which lane of a price family judges a book's arms** (the module doc's "One lane at a time"): the rank of the lane
/// that judged last and when, on the core's dispatch clock. Memory only, learned from what speaks: a key fed one lane
/// is judged by it from the first price, as before.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LaneOrder {
    /// The rank of the lane that judged last (0 until one has).
    best: u8,
    /// When it last judged.
    at_ms: i64,
}

impl LaneOrder {
    /// The mark family: the venue's own mark ranks above the price tap's top (decision 0245, verdict 3).
    pub(crate) const VENUE_MARK: u8 = 1;
    /// The price tap's throttled top of book, judging a Mark arm only while the venue's mark is silent.
    pub(crate) const TAP_TOP: u8 = 0;

    /// The tick family's rank of `lane` on `venue`: the lane a tick backtest of the venue replays first
    /// ([`vike_venues::venue_history_facts::tick_tape_lead_for`]) 2, the other of quotes and prints 1, a book's top 0.
    pub(crate) fn tick_rank(venue: vike_model::Venue, lane: vike_model::StreamLabel) -> u8 {
        use vike_model::StreamLabel::{Book, Depth};
        match lane {
            Book | Depth => 0,
            lane if lane == vike_venues::venue_history_facts::tick_tape_lead_for(venue) => 2,
            _ => 1,
        }
    }

    /// Whether a price of the lane ranked `rank` judges the arms at `now_ms`, the one law: a rank at or above the
    /// last judge's, or any rank once the last judge has been silent [`LANE_SILENT_MS`], takes the lane and judges;
    /// any other is refused and touches nothing.
    pub(crate) fn admits(&mut self, rank: u8, now_ms: i64) -> bool {
        if rank < self.best && now_ms.saturating_sub(self.at_ms) < LANE_SILENT_MS {
            return false;
        }
        (self.best, self.at_ms) = (rank, now_ms);
        true
    }
}

/// The tick lane a price came on, as a zero-sized tag (`CoreThread::drive_strategy_tick` takes one): it costs the per-tick
/// fold no register, and the lane is read only on the cold path that judges an armed book.
pub(crate) trait TickLane {
    const LANE: vike_model::StreamLabel;
}

/// A quote's tag (`Ingest::Quote`, the history stepper's quotes).
pub(crate) struct QuoteTick;
/// A trade print's tag (`Ingest::Trade`).
pub(crate) struct TradeTick;
/// A book's top's tag (`Ingest::Book`): batched, and stamped with the core's clock, not the venue's.
pub(crate) struct BookTick;

impl TickLane for QuoteTick {
    const LANE: vike_model::StreamLabel = vike_model::StreamLabel::Quotes;
}
impl TickLane for TradeTick {
    const LANE: vike_model::StreamLabel = vike_model::StreamLabel::Trades;
}
impl TickLane for BookTick {
    const LANE: vike_model::StreamLabel = vike_model::StreamLabel::Book;
}

/// [`OrderEmulationBook::order_emulation_arms`]: one [`ConditionalArms`] per instrument, in insertion order (the fire
/// order and the `Snapshot`'s walk, whatever the hasher), hashed by the seedless `vike_marketdata::WordHash`: every key
/// is an instrument this core armed, never a peer's text, and a closed bar or an arm finds its book with no SipHash.
pub(crate) type ConditionalBooks = IndexMap<
    vike_model::InstrumentKey,
    ConditionalArms,
    std::hash::BuildHasherDefault<vike_marketdata::WordHash>,
>;

/// Books up to which [`armed_book_mut`] walks the keys instead of hashing (the price board's `LINEAR_SCAN_CELLS` rule).
/// Not a limit. Measured 2026-12-14 (the CI box, `instructions:u`, a `get_mut` of an `InstrumentKey`): SipHash 311, `WordHash`
/// 101, the walk 16 + 5.5 a book, so it is the cheaper of the two up to about 15 books.
const SCANNED_BOOKS: usize = 8;

/// `key`'s book in `books`, for the per-bar and per-mark lanes: a walk of the keys (a venue byte and a handle each) up
/// to [`SCANNED_BOOKS`] books, the `WordHash` probe past that. Keys are unique, so both find the same book.
/// `#[inline]`, as its wrapper `RareEmulation::book_mut` is: their callers are generic over the client, so they compile
/// in the crate that names the client, where a change of that crate's codegen units left each out of line in turn, its
/// call and frame paid per bar (callgrind of `sampled-core 100000 arms`, 2026-12-25: +17 instructions a bar).
/// How often: once per closed bar while a conditional is armed (`fire_armed_conditionals_on_bar`), once per tick or
/// mark on the tick lanes while one is, and once per disarm or forced close of an armed symbol.
#[inline]
pub(crate) fn armed_book_mut(
    books: &mut ConditionalBooks,
    key: vike_model::InstrumentKey,
) -> Option<&mut ConditionalArms> {
    if books.len() <= SCANNED_BOOKS {
        books.iter_mut().find_map(|(k, b)| (*k == key).then_some(b))
    } else {
        books.get_mut(&key)
    }
}

/// [`armed_book_mut`]'s read: `key`'s book by the same walk or probe.
/// How often: once per step of a one-series history run while a conditional is armed (`run_bar_owes`).
#[inline]
pub(crate) fn armed_book(
    books: &ConditionalBooks,
    key: vike_model::InstrumentKey,
) -> Option<&ConditionalArms> {
    if books.len() <= SCANNED_BOOKS {
        books.iter().find_map(|(k, b)| (*k == key).then_some(b))
    } else {
        books.get(&key)
    }
}

/// Resting conditional orders for one (venue, symbol), each under the KEY of its runtime-minted arm id
/// (decision 0317: a number, never its text) — uniqueness is STRUCTURAL (emulator PR-2): the arm id is the
/// disarm key, so an insert REFUSES a key that already rests (a list that blindly pushed let two arms carry one
/// id, and `disarm` dropped EVERY match). A `Vec` in INSERTION order, which is the fire order; an arm is found by
/// a walk of keys (a book holds a few), and a disarm shifts the survivors up, so their fire order is unchanged.
#[derive(Default)]
pub struct ConditionalArms {
    /// Each arm under its key, and whether a TICK judged it since this book's last closed bar (the module doc's
    /// "A bar its ticks judged does not judge again", [`Self::check_bar`]). The mark is memory only: [`Self::iter`],
    /// the `Snapshot`'s one capture surface, yields no mark. An arm added starts without one; a restored arm a tick
    /// lane judges starts with one, derived at the restore from the knob, its record and its engine's tier
    /// ([`Self::mark_restored`]).
    orders: Vec<(OrderIdKey, OrderEmulationArm, bool)>,
    /// count of resting `Some(Mark)` arms — the mark-lane fast-path guard
    /// ([`Self::has_mark_arms`]): the mark lane is conflated-tick cadence, so the runtime must
    /// be able to skip the book walk with one integer compare when nobody asked for Mark.
    mark_arms: usize,
    /// **The restored arms the restore walk found CROSSED** (R28–R30, the owner's ruling A of 2026-12-09), each as the
    /// fire that crossed it, seated by the restore ([`Self::cross`]): the book's next Last-lane check fires them,
    /// whatever its price ([`Self::take_crossed`]). Empty on every other book. Memory only, as the tick mark is: never
    /// in [`Self::iter`], a `Snapshot` or the hash (the fire is journaled, as any fire is).
    crossed: Vec<OrderEmulationFire>,
    /// The tick family's lane order (quotes, prints, a book's top), asked first by [`Self::check_tick`].
    tick_lanes: LaneOrder,
    /// The mark family's (the venue's mark, the price tap's top), asked first by [`Self::check_mark_lane`].
    mark_lanes: LaneOrder,
}

/// What [`OrderEmulationBook::cond_engine`] remembers about one armed conditional.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct OrderEmulationArmRoute {
    /// The routing index of the engine the arm will fire onto.
    pub(crate) engine: usize,
    /// The mount whose strategy armed it; `None` for an operator's or any non-mount arm.
    pub(crate) mount: Option<usize>,
    /// An operator's CORE-HELD reduce-only stop (`CoreThread::arm_conditional_as`): its fire is capped
    /// to the live position of `engine` and sent `reduce_only`, or dropped when that position is gone
    /// (`CoreThread::submit_fired`). It lives HERE and not on `OrderEmulationArm` because the book is
    /// the latency-gated crate's hot structure and the fire's checks (`check_lane`) stay untouched.
    /// ⚠ Restore must re-insert it (`CoreThread::restore_arm_routes`): a single-account box has no
    /// route key and no mount to resolve an engine from, so without that insert the flag would be lost.
    pub(crate) reduce_only: bool,
    /// Core-held stops only: the node has SEEN a position on the side this stop reduces (at the arm, or at
    /// a sweep). A stop with `covered` set whose position later goes flat or flips is CLEARED by
    /// `CoreThread::sweep_core_held_stops`; one armed on a flat book that no sweep has found a position
    /// for is left alone (an operator may arm the stop before the entry fills).
    pub(crate) covered: bool,
    /// Core-held stops only: how many times this stop was RE-ARMED after its close was refused or only
    /// partly filled (`0` = as the operator armed it). Not journaled: a restart counts again from zero.
    pub(crate) rearms: u8,
    /// The id its mount's strategy holds for it (`CoreHot::placing_id` at the arm, decision 0313): every order its
    /// fire releases is filed under it, so the strategy hears their events and fills as the stop's. `None` for an
    /// operator's arm and an inherent verb's. Not journaled and not snapped: an arm a restart rebuilds fires unfiled.
    pub(crate) id: Option<vike_model::OrderStrategyId>,
    /// **The key of the operator's explicit order client id this arm was armed under** (decision 0207's amendment of
    /// 2026-11-26, option Б): a core-held stop keeps the id its `Submit` brought beside its own minted arm id, so
    /// `cancel <it>` disarms the arm (`CoreThread::cancel_armed`) and a modify of it is refused in the arm's words.
    /// One id names at most ONE live arm ([`OrderEmulationBook::tie`]); [`OrderEmulationBook::arm_named_by`] walks the
    /// rows. Set at the arm, at a re-arm after a failed close (the fired stop hands its id on:
    /// `OrderEmulationStopClose`) and at a restore; it leaves with its row. `None` for an arm armed under no id.
    pub(crate) named: Option<OrderIdKey>,
}

/// What a child told the book since the last pass, fed to the law at the next one.
pub(crate) enum OrderEmulationChildReport {
    Fill(Fill),
    Event(OrderEvent),
}

/// One WORKING emulated order (a chase, an iceberg): its request as accepted plus the law's own working state
/// (the slot of its live child, its progress) and what the book keeps beside it. No price, size or side is
/// copied out of the request. A TRIGGER kind's order is its [`OrderEmulationArm`] (a `OrderResting` and its
/// trigger source), kept by kind in [`ConditionalArms`]; both sit in [`OrderEmulationBook`].
pub(crate) struct OrderEmulation {
    /// The engine it works on, by route key.
    pub(crate) route_key: vike_model::accounts::account_keys::AccountRef,
    /// The owning mount's id; `None` for an operator's order.
    pub(crate) mount_id: Option<vike_model::MountId>,
    /// The parent as accepted.
    pub(crate) request: vike_model::OrderRequest,
    /// `None` only while a pass has it out.
    pub(crate) law: Option<OrderEmulationLaw>,
    /// The live child's key; `None` between two children.
    pub(crate) child: Option<OrderIdKey>,
    /// The live child's id in the LAW's own space ([`Self::ids`], decision 0313): what its events and fills reach the
    /// law under, so the law's slot knows its child by it (`vike_execution::emulated::OrderEmulationChildSlot`). An
    /// older child's late events reach the law under no id, and are no child's of the slot. `None` with no live child.
    pub(crate) child_id: Option<vike_model::OrderStrategyId>,
    /// The counter the law's children take their ids from: the law's own, never the mount's (a child is never shown
    /// to the strategy, which hears ONE order under the parent's id).
    pub(crate) ids: vike_model::OrderStrategyIds,
    /// Every child still mapped to this parent, the live one included, by key (the `Snapshot` writes their text).
    pub(crate) children: Vec<OrderIdKey>,
    pub(crate) filled: f64,
    pub(crate) average_price: f64,
    /// The live child's size as placed and how much of it the book counted filled: its completion.
    pub(crate) child_qty: f64,
    pub(crate) child_filled: f64,
    /// Heard since the last pass (a live core only).
    pub(crate) heard: Vec<OrderEmulationChildReport>,
    /// The newest market stamp the law was handed.
    pub(crate) seen_ms: i64,
    /// Why it places nothing now: said once per change on the ring, and written as its view's `waiting_says`.
    pub(crate) waiting: Option<crate::NoteCoreEmulatedWait>,
    /// [`Self::waiting`]'s twin, made once per change of it: its view's `waiting_says`, a refcount per publish.
    pub(crate) waiting_says: Option<std::sync::Arc<vike_errors::KeptError>>,
    /// Restored with a live child the venue has not confirmed yet.
    pub(crate) unconfirmed: bool,
    /// Its law refused its saved state at the restore (it places nothing more and ends): its slot holds no id of the
    /// live child, so the core pulls that child for it (`CoreThread::drive_parent`).
    pub(crate) state_refused: bool,
}

/// **Every EMULATED order the core holds, in ONE entity** (decision 0275): the TRIGGER kinds that fire
/// once (stop, trailing, take-profit, stop-limit, trailing-limit and the attribute forms, in their
/// per-`(venue, symbol)` [`ConditionalArms`]s, keyed by arm id) and the WORKING kinds that keep one child
/// resting (a chase, an iceberg, keyed by the parent's order client id). One id space, one cancel, one end of scope,
/// one list (`CoreSnapshot::emulated_orders`). The per-kind law stays per kind: the trigger books are
/// checked on the fold as they always were (`crate::emulator`'s oracle, `RARE_TICK_CONDITIONALS`),
/// the working laws at the drain-loop boundary. The trigger journal records and `Snapshot.conditionals` are
/// unchanged byte for byte; the working steps ADD `Command::Emulated` and `Snapshot.emulated` to the family.
#[derive(Default)]
pub(crate) struct OrderEmulationBook {
    /// Phase C/D: emulated conditional orders per instrument, by its typed key — checked per closed
    /// bar BEFORE `on_bar` (oracle firing order), optionally per tick.
    pub(crate) order_emulation_arms: ConditionalBooks,
    /// **arm id → who armed it, written when the conditional is ARMED** — `CoreThread::order_client_id_venue`'s
    /// twin for the one order the core mints with no request behind it. The value is an
    /// [`OrderEmulationArmRoute`]: the routing index (`engine`) AND the mount that armed it (`mount`), so one map
    /// carries both and has one bound.
    ///
    /// `conditional_books` is keyed by `(venue, symbol)`, which is a fact about the EXCHANGE, so
    /// two accounts of one venue arm into ONE book and a fired arm carries no account. The FIRE
    /// (`CoreThread::submit_fired`) used to lower through `apply_intent`, i.e. by the payload's
    /// venue, which resolves the venue's DEFAULT engine: a labelled mount's `LiveBrokerState::submit_stop`
    /// armed against its own book and, on trigger, sold into somebody else's — the protective exit
    /// silently opening a naked position on the default account while the position it was armed to
    /// close stayed open. The arm's engine is known at ARM time (`cold/conditional.rs`'s
    /// `arm_conditional` already resolves it to read the seeding mark), so it is recorded here
    /// and spent at the fire.
    ///
    /// Bounded by the book: an entry is written when an arm enters a `ConditionalArms` and removed
    /// when it leaves one (fired, disarmed, or cleared by a mass-cancel).
    ///
    /// Byte-identical on every single-account core, and NOT because it is skipped there: the
    /// recorded index is `route_of(route, venue)`, which on a core with one engine per venue IS
    /// what the fire's payload lookup resolved.
    ///
    /// The MOUNT is what keeps the fired order a strategy's own: `submit_fired` writes it into
    /// `CoreThread::order_client_id_mount` beside the minted order client id, so the stop's fill books into the arming mount's
    /// ledger and reaches that mount's `on_fill`, rather than the first mount on the pair. `None`
    /// for an operator's arm.
    ///
    /// By the arm id's KEY (decision 0317): sorted, a binary search, never a hash of the id. The operator's id an arm
    /// was armed under is its row's [`OrderEmulationArmRoute::named`].
    pub(crate) cond_engine: vike_execution::OrderKeyMap<OrderEmulationArmRoute>,
    /// **Every explicit id a core-held stop was armed under**, by its KEY, with the time it was first armed (0 for one
    /// a restore found): SPENT for the life of the node, as a finished order's id is (decision 0207: the registry never
    /// evicts), so a later order under it is refused whether its stop rests, fired, was re-armed or ended. Never shrinks,
    /// and rides every `Snapshot`'s `recent_order_client_ids` (`CoreThread::write_snap`, by its keys), so a
    /// replay core from that `Snapshot` refuses what this process refuses, up to the `Snapshot` copy's 65,536-entry cap
    /// (`crates/vike-core/src/runtime/cold/recent_order_client_ids.rs`'s `RECENT_ORDER_CLIENT_ID_CAP`, the newest kept): when a
    /// fired stop's reservation ends is the sweep's decision,
    /// which no record a replay re-applies carries, so the id can never be FREED deterministically.
    pub(crate) spent_order_client_ids: vike_execution::OrderKeyMap<i64>,
    /// The WORKING parents by their number (plan D's N4′: each numbered at its lowering), in accepted order.
    pub(crate) working: vike_execution::OrderSlotList<OrderEmulation>,
    /// Every working child's number back to its parent's.
    pub(crate) child_of: vike_execution::OrderSlotList<vike_execution::OrderCoreId>,
    /// The parents a restart handed back, not numbered yet: `CoreThread::rework_restored_emulated` numbers each, and
    /// its children, into [`Self::working`] and [`Self::child_of`] once the core can. Empty past the assembly.
    pub(crate) restored: Vec<OrderEmulation>,
    /// The id the law's place returned for the child the step being applied places (`CoreThread::drive_parent`, around
    /// its command), what `CoreThread::apply_emulated_step` gives the placed child (`OrderEmulation::child_id`). `None`
    /// outside, and on a replay core, which holds no law. Transient.
    pub(crate) placing: Option<vike_model::OrderStrategyId>,
    /// The fires of the closed bar being judged (`CoreThread::fire_armed_conditionals_on_bar`): the core's own list,
    /// kept across bars and EMPTY between them, so a bar that fires reuses its room instead of allocating a list past
    /// the allocator's small-block cache. Holds nothing outside one bar's judge, so it has no bit. Transient.
    pub(crate) fired: Vec<OrderEmulationFire>,
}

/// The key of the arm id `id` under ONE table the tests share, so one text is one key (decision 0317): for a book a
/// test builds on its own. A book inside a core takes the core's table.
#[cfg(test)]
pub(crate) fn arm_key(id: &str) -> OrderIdKey {
    static SESSIONS: std::sync::LazyLock<vike_order_sessions::OrderSessions> =
        std::sync::LazyLock::new(vike_order_sessions::OrderSessions::new);
    SESSIONS.parse(id)
}

#[path = "emulator_tests.rs"]
#[cfg(test)]
mod emulator_tests;
