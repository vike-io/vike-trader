//! The event-correctness heart: IB callback reports → canonical vike `Event`s, with the four traps
//! the ibapi and reference-adapter studies surfaced baked in:
//!   1. Exec-before-open synthesis — a fill arriving before ACCEPTED synthesizes `OrderAccepted`.
//!   2. `execution_id` commission join — execDetails + commissionReport are two async messages;
//!      buffer by exec_id and emit the fill only once its commission joins (never pair by arrival).
//!      The join is **symmetric**: IBKR delivers the two halves in EITHER order, so whichever lands
//!      first is parked (`pending` for the execution, `commissions` for the commission) and the
//!      second one completes the pair.
//!      `ibapi` 3.2.1's `CommissionReport`
//!      (<https://docs.rs/ibapi/3.2.1/ibapi/orders/struct.CommissionReport.html>) is the
//!      authority — *"There is **no** temporal pairing to reason about: IBKR may deliver the
//!      ExecutionData and the matching CommissionReport in either order, but the `execution_id` is
//!      the stable key linking them … a wrapper should index commissions by `execution_id` rather
//!      than guessing at arrival order."* Only `pending` existed before, so a commission-first pair
//!      dropped the commission AND stranded its execution forever — the fill never emitted at all.
//!   3. Data-vs-Notice — advisory codes (2100–2169) emit nothing.
//!   4. Typed terminal status drives order client id⇄orderId map cleanup.
//!   5. **A commission that never arrives is RECOVERED from the venue, never invented.** The fill
//!      is emitted exclusively by the join, so an execution whose commissionReport is lost on an
//!      order that is never cancelled used to sit in `pending` forever and its fill never emitted
//!      — position and realized PnL silently short. The cure is NOT a commission-optional emit
//!      path (`FillEvent.commission` is a bare `f64` that cannot express "unknown", and a
//!      fabricated `0.0` trades a silent loss for a silent understatement of cost basis): IBKR
//!      can be ASKED again. `reqExecutions` re-delivers the CURRENT DAY's executions *and* their
//!      commission reports
//!      (`ibapi` 3.2.1's blocking `Client::executions`,
//!      <https://docs.rs/ibapi/3.2.1/ibapi/client/blocking/struct.Client.html#method.executions>
//!      — *"Along with the ExecutionData, the CommissionReport will also be returned"*), so
//!      [`EventMapper::sweep_pending`] reports a stranded execution to the exec loop, which
//!      re-requests them and lets the ordinary join emit the fill with the REAL commission. See
//!      that method for the bound, the retry budget, and the residual it does NOT close.
//!
//!   6. **A fresh connection LEARNS the venue** ([`EventMapper::begin_learning`], `on_venue_order`): the
//!      rows of the open-order snapshot that are THIS client's rebind the order client id⇄orderId map, seed the
//!      order's `fill_state` (`filled` 0, `total` from the row: the executions replay that follows adds
//!      the fills, so the first replayed partial is a partial) and announce a working order as accepted;
//!      an execution that resolves to no order is remembered as unroutable so its commission is dropped,
//!      not parked. Foreign rows never reach here (`OwnOrders`, checked by the exec loop).
//!   7. **A fill carries the symbol its ORDER was submitted under** ([`EventMapper::register_symbol_key`], [`EventMapper::fill_symbol`]),
//!      never the instrument IB echoes on the execution: the engine drops a bare `Fill` whose symbol it neither mounts nor
//!      registered the order under, in silence. An order the connection REBOUND from the venue that the host never taught
//!      ([`EventMapper::is_untaught`]), like the replayed execution of a finished order nobody taught, emits NO fill at all:
//!      it is tracked, announced and cancellable, and its fills reach the books through the reconcile.
//!   8. **A venue cancel waits for the commissions of the order's unjoined fills** ([`EventMapper::release_held_cancels`]), so a fill
//!      goes out with its real commission instead of an invented `0.0`; when the bound runs out the venue is ASKED once for the
//!      commission ([`EventMapper::ask_for_held_commissions`]: `reqExecutions`, as in trap 5), and past a second, short bound the
//!      commission is booked unknown, loudly.
//!
//! Pure + fixture-tested; owns an `OrderVenueIdAllocator`. Consumed by the exec loop (Task 8,
//! `execution::run_execution` folds transport inbound through it).
//!
//! **Clockless by construction.** Nothing here reads a clock. `sweep_pending` takes `now_ms` as a
//! PARAMETER and uses only DIFFERENCES of it, so every test passes explicit millis and stays
//! deterministic — the same event-driven-not-clock-driven discipline the parked-commission expiry
//! in [`EventMapper::on_execution_details`] already follows.
//!
//! **By KEY** (plan D's N5″-4): every table of an order here holds its [`OrderIdKey`] in the host's session table
//! (`OrderVenueIdAllocator::sessions`), and every event names its order by that key (plan D's N5″-5); its text appears
//! only in a log line. An `orderRef` IB sends is read into its key in one place
//! (`OrderVenueIdAllocator::resolve`, and [`EventMapper::key_of_ref`] for a row that binds).

use std::collections::{BTreeSet, HashMap, VecDeque};

use crate::execution::modify::{PendingModifies, PendingModify};
use crate::execution::order::OrderStatusKind;
use crate::execution::registry::{OrderVenueIdAllocator, Rebound};
use crate::refusals::RefusalIbkrOrder;
use crate::transport::error_codes::{CodeClass, classify_code};
use vike_bridge_core::per_symbol::OrderClientIdSymbols;
use vike_bridge_core::terminal_events;
use vike_errors::ErrorEnum;
use vike_execution::OrderKeyIndex;
use vike_execution::execution_engine::LOCAL_VIEW_QUANTITY_TOLERANCE;
use vike_marketdata::Symbol;
use vike_model::events::{
    CancelCause, CommissionCorrectionEvent, Event, FillEvent, OrderAccepted, OrderCanceled,
    OrderRejected, TradeId,
};
use vike_model::orders::client_id::OrderIdKey;
use vike_model::{OrderClientId, OrderVenueId, RefusalOrderId};

mod fill_join;
mod held_cancels;
mod learning;
mod orders;
mod refusals;

#[derive(Default)]
pub struct IbkrOrderStatus {
    pub order_id: i32,
    pub order_ref: String,
    pub status: String,
    pub filled: f64,
    pub average_fill_price: f64,
    /// The API client that placed the order, when the backend says (0 = it does not).
    pub client_id: i32,
    /// The venue's own id of the order when it is not `order_id`: the Client Portal numbers an order itself (its place
    /// reply's `order_id`) and `order_id` is ours. `None` = the backend names none, and an accept made off this status
    /// names the order by `order_id`: on the socket that IS the venue's id; on the Client Portal it is our allocated
    /// numeric (a status row `decode_websocket_frame` decodes, off the WS `sor` frame or a `/trades` row, and a cancel's
    /// read back, which is an end, not an accept).
    pub venue_order_id: Option<OrderVenueId>,
}

/// One row of the VENUE's open-order snapshot (IB `openOrder`), as the socket backend decodes it. Unlike the
/// bare `IbkrInbound::OpenOrder` pair (the cpapi pump's, which has no more to say), it carries what is needed to
/// tell an order of THIS client from any other (`client_id`, `account`) and to seed the order's fill tracking
/// (`total_qty`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct IbkrOpenOrder {
    pub order_id: i32,
    /// IB's `orderRef`: our order client id when this client placed the order, EMPTY for an order made in TWS.
    pub order_ref: String,
    /// The API client that placed the order (0 for an order made in TWS).
    pub client_id: i32,
    pub account: String,
    /// The order's total quantity; not a positive finite number = the row is unusable.
    pub total_qty: f64,
    /// IB's status word for the order (`Submitted`, `PreSubmitted`, ...).
    pub status: String,
    /// The quantity the VENUE says is already filled (all days, a GTC may have filled yesterday).
    pub filled_qty: f64,
    /// The order's limit price as the venue holds it (`None` = the backend did not say, or a market/stop order).
    /// Read only to confirm a modify ([`crate::execution::modify::PendingModifies`]).
    pub limit_price: Option<f64>,
    /// The order's auxiliary (stop trigger) price as the venue holds it (`None` = not said or not a stop).
    pub aux_price: Option<f64>,
}

#[derive(Default)]
pub struct IbkrExecutionDetails {
    pub order_id: i32,
    pub order_ref: String,
    pub exec_id: String,
    pub symbol: String,
    pub side_buy: bool,
    pub shares: f64,
    pub price: f64,
    pub ts: i64,
    /// The API client that placed the order, when the backend says (0 = it does not).
    pub client_id: i32,
    /// Set by the exec loop for an execution of THIS client's order (by `orderRef`) replayed while the
    /// connection learns the venue: when it matches no order the connection knows, it is a fill of an order
    /// that finished while the connection was down, and is recovered as a partial - when the host taught the
    /// order's symbol (`register_symbol`); an untaught one is dropped as unroutable. See
    /// [`EventMapper::on_execution_details`].
    pub recoverable: bool,
}

pub struct IbkrCommissionReport {
    pub exec_id: String,
    pub commission: f64,
    pub currency: String,
}

/// A fill awaiting its commission (join by exec_id).
struct PendingFill {
    order_id: i32,
    /// The IB `execution_id` as the validated dedup key, resolved ONCE at ingress
    /// ([`EventMapper::on_execution_details`]) and carried so neither of the two `FillEvent` sites — the
    /// commission join and the cancel flush — has to re-validate it or can disagree about it.
    trade_id: TradeId,
    key: OrderIdKey,
    symbol: String,
    side: i32,
    shares: f64,
    price: f64,
    ts: i64,
    /// A fill of an order that finished while the connection was down, recovered from the replay: always
    /// a PARTIAL (nothing says how the order ended) and it changes no order bookkeeping.
    recovered: bool,
    /// The fill of an order this connection REBOUND from the venue's open orders and nobody taught the symbol of
    /// ([`EventMapper::is_untaught`]), decided when the execution arrived. Its bookkeeping runs as for any fill
    /// (the order's fill tracking, the dedup, the final fill's retirement) but NO fill event is emitted for it:
    /// see [`EventMapper::log_untaught_fill`].
    untaught: bool,
    /// Monotonic-ms stamp of the FIRST [`EventMapper::sweep_pending`] that observed this entry —
    /// not of its arrival. The mapper is clockless (module doc), so time can only enter through
    /// that call's parameter; the measured age is therefore `(grace - sweep_interval, grace]`
    /// rather than exact, which is precisely the accuracy this decision needs.
    first_seen_ms: Option<i64>,
    /// Venue re-requests already spent trying to recover this entry's commissionReport, capped by
    /// [`MAX_PENDING_RECOVERY_ATTEMPTS`].
    recovery_attempts: u32,
    /// Set once the retry budget is exhausted and the entry has been reported to the operator, so
    /// the escalation is logged EXACTLY once instead of every sweep. The entry itself is still
    /// held — see [`EventMapper::sweep_pending`] for why it is never evicted.
    escalated: bool,
}

/// A commission awaiting its execution (join by exec_id) — the MIRROR of [`PendingFill`], for the
/// arrival order IBKR explicitly permits (module doc trap 2).
struct PendingCommission {
    commission: f64,
    currency: String,
    /// Monotonic park order. `HashMap` has no insertion order, and the cap needs to evict the
    /// OLDEST park — see [`EventMapper::park_commission`].
    seq: u64,
}

/// Ceiling on [`EventMapper::commissions`], the commissions parked awaiting their execution.
///
/// **Why a cap at all:** the key is a venue-supplied `execution_id`, so an unbounded map is a
/// memory hazard driven by the venue rather than by us — and unlike `pending` (whose entries are
/// each created by an execution WE can attribute to a local order), a parked commission can be for
/// an execution that will never be routable, so nothing else would ever remove it.
///
/// **Why 1024:** the join partner normally arrives on the very next message of the same stream, so
/// the realistic depth is single digits; 1024 is ~5x the largest single-order execution
/// fragmentation burst worth planning for, and ≈100 KB at the ceiling. Small enough that on an
/// account with any flow, a genuinely orphaned commission is pushed out within 1024 subsequent
/// reports instead of living for the process lifetime — the cap IS the backstop expiry (see
/// [`EventMapper::park_commission`]; the definitive expiry is in [`EventMapper::on_execution_details`]).
const MAX_PARKED_COMMISSIONS: usize = 1024;

/// How long a buffered execution may sit in [`EventMapper::pending`] without its commissionReport
/// before the bridge asks IBKR to re-deliver the day's executions (see
/// [`EventMapper::sweep_pending`]). The join partner normally arrives on the very next message of
/// the same stream, so this is ~3 orders of magnitude of slack: long enough that an ordinary pair
/// never triggers a re-request, short enough that a genuinely stranded fill is recovered inside the
/// same trading minute rather than at the next reconnect (which might be hours away, or never).
pub(crate) const PENDING_COMMISSION_GRACE_MS: i64 = 15_000;

/// How many venue re-requests ONE stranded execution gets before it is escalated to the operator.
/// Each attempt restarts that entry's clock, so the ladder is ~15s / 30s / 45s before the
/// `error!`. Bounded because a re-request that has already failed three times is not failing for a
/// reason a fourth will fix — it means IBKR has no commissionReport for that execution, which is an
/// operator problem, not a retry problem.
pub(crate) const MAX_PENDING_RECOVERY_ATTEMPTS: u32 = 3;

/// Ceiling on [`EventMapper::emitted`], the exec_ids whose fill has already been emitted.
///
/// **Why a cap:** the key is a venue-supplied `execution_id` and entries are only ever added, so on
/// a long-lived daemon this would otherwise grow without bound — the same hazard
/// [`MAX_PARKED_COMMISSIONS`] exists for.
///
/// **Why eviction is safe here, unlike for `pending`:** evicting an `emitted` entry cannot lose a
/// fill. The worst case is that a replayed pair for an execution older than the last 4096
/// re-emits — and `vike_execution::Engine` carries an ALWAYS-ON `seen_trade_ids` /
/// `seen_fsm_trade_ids` dedup keyed on `FillEvent.trade_id` (which IS the IB `execution_id`)
/// precisely for reconnect replays, so the duplicate is dropped one layer up. The one genuine
/// residual is local: `fill_state.filled` would double-count that replay, which can only matter if
/// the SAME order is still live 4096 executions later.
const MAX_EMITTED_EXECUTION_IDS: usize = 4096;

/// One execution whose fill could not be emitted: its commissionReport never arrived and the venue
/// re-request budget is spent. Reported by [`EventMapper::sweep_pending`] so the exec loop can name
/// exactly which fill the platform is short — the entry itself is still held and still joinable.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct StrandedFill {
    pub exec_id: String,
    pub order_client_id: OrderClientId,
    pub order_id: i32,
    pub symbol: String,
    pub side: i32,
    pub shares: f64,
    pub price: f64,
}

/// What one [`EventMapper::sweep_pending`] pass found. Both vectors are sorted by `exec_id`, so the
/// result is deterministic despite `HashMap`'s random iteration order.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct PendingSweep {
    /// Executions past the grace window with retry budget left: the caller should ask the venue to
    /// re-deliver the day's executions. ONE account-wide request covers every id in here.
    pub recover: Vec<String>,
    /// Executions whose budget is spent, reported ONCE each.
    pub stranded: Vec<StrandedFill>,
}

impl PendingSweep {
    /// Nothing to do this pass — the steady state.
    pub(crate) fn is_empty(&self) -> bool {
        self.recover.is_empty() && self.stranded.is_empty()
    }
}

/// Cumulative-vs-total fill tracking for one order, keyed by `order_id` — see
/// `on_commission_report`'s partial-vs-final decision.
#[derive(Default)]
struct FillState {
    /// The filled quantity at which the order is complete. Follows the order's quantity when the venue changes
    /// it ([`EventMapper::follow_venue_qty`]): a modify that raises or lowers the quantity moves it by the same
    /// amount, so the fill that completes the modified order is final and the one before it is not.
    total: f64,
    /// The order's total quantity as the venue last said it (the `total` before any learned reduction).
    qty: f64,
    filled: f64,
    /// What the venue said was ALREADY filled when the order was learned (`IbkrOpenOrder::filled_qty`); `0`
    /// for an order placed on this connection. See [`EventMapper::settle_learned_totals`].
    venue_filled: f64,
}

/// Where the mapper is in LEARNING the venue after a fresh connection (socket backend): the open orders
/// first (the executions replay of a rebound order needs its binding), then the day's executions. See
/// [`EventMapper::begin_learning`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Learning {
    /// Nothing was asked: the connection never learns (cpapi, and every test that scripts no `Connected`).
    Idle,
    /// The open-order snapshot was requested and has not ended.
    OpenOrders,
    /// The open orders are known; the executions replay was requested and has not ended.
    Executions,
    /// Both ended complete: the bridge knows the venue's open orders and has replayed the day's fills.
    Done,
    /// A request failed or timed out: the bridge does NOT know the venue's open orders (or fills).
    Failed,
}

pub(crate) struct EventMapper {
    ids: OrderVenueIdAllocator,
    accepted: OrderKeyIndex<()>, // the orders that have emitted OrderAccepted
    /// exec_id → fill awaiting its commission.
    ///
    /// **Deliberately UNCAPPED, and never evicted by the sweep** (module doc trap 5). The two maps
    /// are not symmetric: evicting a parked commission loses a commission figure, whereas evicting a
    /// `pending` entry would lose THE FILL ITSELF — the exact failure #949 removed. An entry that
    /// outlives its commissionReport is therefore recovered (`sweep_pending` → the exec loop asks
    /// IBKR to re-deliver the day's executions) or escalated, never dropped.
    ///
    /// Removal paths: the join (`on_commission_report` / `on_execution_details`) and
    /// `on_order_status`'s Cancelled/ApiCancelled flush. `sweep_pending` only ANNOTATES.
    pending: HashMap<String, PendingFill>,
    /// exec_id → commission awaiting its execution: the reverse index `ibapi` 3.2.1's docs
    /// prescribe (module doc trap 2). Empty in steady state — a commission that arrives after its
    /// execution joins and emits within the same call, so an entry surviving means that
    /// execution genuinely has not been delivered yet. Bounded by [`MAX_PARKED_COMMISSIONS`].
    commissions: HashMap<String, PendingCommission>,
    /// Monotonic counter stamped into each [`PendingCommission::seq`]. Only ever increments.
    commission_sequence: u64,
    /// Order ids submitted but not yet acked (active status) or terminal. The routing population
    /// for the id-less async-rejection path — see `on_error`.
    unacked: std::collections::HashSet<i32>,
    /// order id of `unacked` → since when the loop has seen it unanswered, on the loop's clock, or [`ASKED`] once the venue's
    /// open orders were read for it ([`EventMapper::silent_submit_due`]). Empty in a mapper no loop drives.
    silent_since: HashMap<i32, i64>,
    /// Per-order cumulative-vs-total fill tracking, populated by `on_submit` and consulted (and
    /// forgotten on the final fill) by `on_commission_report`. Absent entry ⇒ unknown total
    /// (external/rebound order) ⇒ single-fill-terminal fallback.
    fill_state: HashMap<i32, FillState>,
    /// exec_id → park seq, for every exec_id whose fill has ALREADY been emitted — by the join
    /// (`join_fill`) or by the cancel-with-commission-in-flight flush. Consulted, WITHOUT removing,
    /// at the top of BOTH `on_execution_details` and `on_commission_report`, so a re-delivered half is a
    /// no-op on either side.
    ///
    /// It began (#949) as `flushed`: a cancel-flush-only set, consumed on lookup. Both properties
    /// had to change for the venue re-request in trap 5 to be safe, because `reqExecutions` replays
    /// the day's executions INDISCRIMINATELY — including pairs whose fill already emitted:
    /// - **non-consuming**, so a replayed execDetails is dropped instead of re-entering `pending`
    ///   where the replayed commission would re-join it. Without this, a replayed PARTIAL of a
    ///   still-live order re-advances `fill_state.filled`, which can classify a later genuine
    ///   partial as FINAL — forgetting the order while it is still filling, so its remaining
    ///   executions resolve to nothing and are silently lost. That would be a strictly worse bug
    ///   than the one trap 5 fixes.
    /// - **exec-side too**, because a replayed commission alone would otherwise PARK (leaking one
    ///   `commissions` entry per replay per already-emitted fill).
    ///
    /// Bounded by [`MAX_EMITTED_EXECUTION_IDS`], oldest-first — see there for why evicting from THIS
    /// map is safe while evicting from `pending` is not.
    emitted: HashMap<String, u64>,
    /// Monotonic counter stamped into each `emitted` value; only ever increments. Separate from
    /// `commission_sequence` so the two caps evict independently.
    emitted_sequence: u64,
    /// Learning progress, see [`Learning`].
    learning: Learning,
    /// exec_id → park seq, for every execution that resolved to NO local order (the day's executions of
    /// orders that finished before this connection, replayed by `reqExecutions`). Its commission reaches
    /// `on_commission_report` afterwards and would PARK for ever (nothing can join it); this set drops it
    /// instead. Bounded like `emitted`.
    unroutable: HashMap<String, u64>,
    unroutable_sequence: u64,
    /// What the open-order snapshot being learned contained.
    stats: LearnStats,
    /// order client id → the canonical symbol the order was SUBMITTED under (`register_symbol`: the submit, or the host
    /// teaching a restored order). The symbol a fill carries comes from here, never from the instrument IB
    /// echoes on the execution: see [`EventMapper::fill_symbol`]. Removed when the order retires.
    symbols: OrderClientIdSymbols,
    /// The orders this connection REBOUND from the venue's open orders (`on_venue_order` during the learning): orders a
    /// previous connection of this client placed. One of them with no entry in [`EventMapper::symbols`] is UNTAUGHT
    /// ([`EventMapper::is_untaught`]): its fills emit nothing. Removed when the order retires.
    rebound: OrderKeyIndex<()>,
    /// The orders that reached a terminal on THIS connection, newest last (bounded by [`MAX_RECENT_FINISHED`]):
    /// the cancel of one of them is not the alarm a cancel of an unknown order is.
    finished: VecDeque<OrderIdKey>,
    /// A venue cancel that arrived while fills of the order still wait for their commission: the cancel (and
    /// the unjoined fills) are held back a bounded time so the fills carry their REAL commission. See
    /// [`EventMapper::release_held_cancels`].
    held_cancels: HashMap<i32, HeldCancel>,
    /// exec_id → what the engine was told about the commission of the fill emitted for it ([`CommissionBook`]): the commission the
    /// FILL carried (`0.0` with no currency for a fill booked with its commission UNKNOWN: a cancel held the unjoined
    /// fill for [`CANCEL_COMMISSION_WAIT_MS`] and the commission still did not come) and the correction told
    /// since. A commissionReport that arrives for an execution already in here (late, or IB revising it) becomes
    /// an `Event::CommissionCorrection` (decision 0238: [`EventMapper::late_commission`]). Bounded like `emitted`.
    commission_book: HashMap<String, CommissionBook>,
    commission_book_sequence: u64,
    /// The open-order snapshot of this connection is NOT known: learning is running in its first phase, or it
    /// failed there. A submit is refused while this holds (an order id handed out now could be a resting
    /// order's). False when nothing was ever asked (cpapi, scripted tests) and once the open orders ended.
    orders_unknown: bool,
    /// The host has not yet handed the client over (`execution::taught::Taught`): the executions replay of the learning is
    /// not asked for until it has, so the fills of the restored orders it replays carry the symbols the host
    /// teaches. Set by the exec loop every turn; false in every mapper that is not driven by it.
    hold_executions: bool,
    /// The open orders ended while [`EventMapper::hold_executions`] held and the replay is still to be asked for.
    executions_owed: bool,
    /// Modifies written to the venue and not yet answered (`execution::modify`).
    modifies: PendingModifies,
    /// order id → what has executed of it, for the orders `execution::ClosesOut` follows ([`EventMapper::executed`]).
    executions: HashMap<i32, f64>,
    /// order id → IB's words refusing an ACCEPTED order, kept until IB's own status ends it (that end carries them) or
    /// [`EventMapper::expire_refusals`] gives up on one: a code alone never ends an order that may still rest at IB.
    refusals: HashMap<i32, OrderRefusal>,
    /// The orders that ended on THIS connection, as `(order id, order key)`, newest last (bounded by [`MAX_RECENT_FINISHED`]):
    /// IB's refusal arriving after its order's end is logged naming the order, never attached to that end.
    ended: VecDeque<(i32, OrderIdKey)>,
    /// The exec loop's monotonic clock as of its last turn ([`EventMapper::tick`]). `None` in a mapper no loop drives:
    /// it holds no end, every end goes out at once as before [`EventMapper::fresh_ends`] existed.
    clock_ms: Option<i64>,
    /// order id → when this connection told the accept of an order it placed itself, while that is less than
    /// [`FRESH_END_WINDOW_MS`] ago and the loop has not asked to cancel it ([`EventMapper::note_cancel_sent`]).
    fresh_accepts: HashMap<i32, i64>,
    /// order id → IB's own end of a FRESH order (one of [`EventMapper::fresh_accepts`]) with no fill, held
    /// [`REFUSAL_HOLD_MS`] for the refusal IB sends right behind it: that refusal ends the order in IB's words, and with
    /// none the end goes out bare when the hold runs out ([`EventMapper::tick`]).
    fresh_ends: HashMap<i32, FreshEnd>,
    /// The order ids whose cancel the loop WROTE and IB has not answered here (no cancel end, no refusal of the cancel, the
    /// order not ended): a stream that dies leaves each of OUTCOME UNKNOWN ([`EventMapper::take_unanswered_cancels`]).
    cancels_written: BTreeSet<i32>,
}

/// IB's end of an order it ended right after accepting it, held for IB's words ([`EventMapper::fresh_ends`]).
struct FreshEnd {
    key: OrderIdKey,
    /// What the end says without IB's words (the venue's end for `Cancelled`, the `Inactive` refusal for that word).
    end: CancelEnd,
    held_ms: i64,
}

/// What an order's `OrderCanceled` says: why it ended and, for a refusal or the node's own reading, which (its
/// `error`). A [`CancelCause::Refused`] end is IB's refusal of an order it had taken, in its words or its `Inactive` /
/// `Rejected` status.
struct CancelEnd {
    cause: CancelCause,
    error: Option<vike_errors::NestedError>,
}

impl CancelEnd {
    /// IB's end of an order with no words of IB's (`status`, its order status word, `over`: the sentence an
    /// `Inactive`, a `Rejected` or an undocumented word reads in): an `ApiCancelled` is the user's cancel; a word nobody
    /// documents ends it by the node's own reading (the owner's ruling, `order_over_words`); `Inactive` or `Rejected` is
    /// IB's refusal of an order it had taken, in the sentence for its word (`Inactive` is "rejected or canceled", IB does
    /// not say which); any other is the venue's end, which says nothing more (`Cancelled`).
    fn of_status(kind: OrderStatusKind, over: Option<&RefusalIbkrOrder>) -> Self {
        match over {
            Some(why @ RefusalIbkrOrder::IbOrderOverUndocumented { .. }) => Self {
                cause: CancelCause::Node,
                error: why.checked_error().map(vike_errors::NestedError::new),
            },
            Some(why) => Self::refused(why),
            None if kind == OrderStatusKind::ApiCancelled => {
                Self { cause: CancelCause::User, error: None }
            }
            None => Self { cause: CancelCause::Venue, error: None },
        }
    }

    /// IB's (or the backend's) refusal `why` of an order it had taken. Off the status stream's common path.
    #[cold]
    #[inline(never)]
    fn refused(why: &dyn ErrorEnum) -> Self {
        Self {
            cause: CancelCause::Refused,
            error: why.checked_error().map(vike_errors::NestedError::new),
        }
    }
}

/// An end IB sends this soon after the accept of an order this connection placed (and was not asked to cancel) is held
/// for IB's refusal ([`EventMapper::fresh_ends`]). MEASURED on the paper gateway 2026-11-09 (account #12, six orders IB
/// refused with `[201]`): the accept (the `openOrder` row) and IB's `Cancelled` came within 0.2 ms of each other, every
/// time. Generous on purpose: an end later than this is a venue end of a working order, sent at once as always.
pub(crate) const FRESH_END_WINDOW_MS: i64 = 2_000;

/// How long such an end waits for IB's refusal. MEASURED the same day: the `[201]` followed the `Cancelled` by 2 to 41 ms.
/// The cost: an order IB ends on its own right after taking it with no refusal (an IOC or FOK that met nothing) reports
/// its end this much later.
pub(crate) const REFUSAL_HOLD_MS: i64 = 500;

/// [`EventMapper::silent_since`]'s mark of an order the venue's open orders were already read for.
const ASKED: i64 = i64::MAX;

/// IB's words refusing an accepted order, waiting for its status ([`EventMapper::refusals`]).
struct OrderRefusal {
    words: String,
    /// The refusal the words are, as the end's `error`.
    error: Option<vike_errors::NestedError>,
    /// Stamped by the first sweep that sees it (the mapper has no clock), like [`HeldCancel::first_seen_ms`].
    first_seen_ms: Option<i64>,
}

/// What the engine was told about the commission of ONE emitted fill, kept so a later `commissionReport` for the same
/// `execId` can be told as a correction ([`EventMapper::late_commission`], `Event::CommissionCorrection`, decision 0238).
/// Everything the event needs that the report does not carry rides here: the order, the symbol the fill was stamped
/// with, its price and its time.
struct CommissionBook {
    trade_id: TradeId,
    key: OrderIdKey,
    symbol: String,
    px: f64,
    ts: i64,
    /// The commission the FILL carried: `0.0` with no currency when it went out with the commission unknown.
    fill_commission: f64,
    fill_asset: String,
    /// How much more than [`Self::fill_commission`] the engine has been told the commission is, in total (`0.0` until a
    /// correction went out), and the currency that was told. The next report is compared with this, so a repeated
    /// figure (IB re-sending, a `reqExecutions` replay) emits nothing.
    told_extra: f64,
    told_asset: String,
    /// Monotonic park order, for the oldest-first cap of [`EventMapper::note_commission_book`].
    seq: u64,
}

/// Two commissions closer than this are the same figure (IB states a few decimals; a re-sent report is bit-equal, so
/// this only absorbs a re-encoding).
const COMMISSION_EPS: f64 = 1e-9;

/// A cancel waiting for the commissions of the order's unjoined fills. See [`EventMapper::release_held_cancels`].
struct HeldCancel {
    key: OrderIdKey,
    /// Stamped by the first release pass that saw it (the mapper has no clock), like `PendingFill::first_seen_ms`.
    first_seen_ms: Option<i64>,
    /// When the venue was ASKED for the missing commission ([`EventMapper::ask_for_held_commissions`]); the commission is booked
    /// unknown only [`COMMISSION_REREQUEST_WAIT_MS`] after that, so the answer has a chance to land first.
    asked_ms: Option<i64>,
    /// What the `OrderCanceled` says: the venue's end for IB's own `Cancelled`, which says what it is.
    end: CancelEnd,
}

/// What an order ended by IB's `word` reads in the engine, and an unknown word said in the log: an unknown word is a fact
/// about IB worth seeing, and the order is read as over on the owner's ruling, not on anything the word says.
fn order_over_words(order_client_id: &OrderClientId, word: &str) -> RefusalIbkrOrder {
    if word == "Inactive" || word == "Rejected" {
        return RefusalIbkrOrder::IbOrderOver { word: word.to_string() };
    }
    tracing::warn!(%order_client_id, status = %word, "ibkr: an order status word nobody documents: reading the order as over");
    RefusalIbkrOrder::IbOrderOverUndocumented { word: word.to_string() }
}

/// The most order client ids [`EventMapper::finished`] remembers.
const MAX_RECENT_FINISHED: usize = 256;

/// The most submitted-symbol entries [`EventMapper::symbols`] holds: past it a new order is not registered and
/// its fills carry the echoed instrument (loudly). Entries leave with their order, so this is a leak guard.
const MAX_REGISTERED_SYMBOLS: usize = 4096;

/// [`EventMapper::symbols`]' line when a new order finds it full (this venue's words, on this module's target).
fn symbol_table_full(order_client_id: &str, cap: usize) {
    tracing::warn!(
        order_client_id,
        cap,
        "ibkr: submitted-symbol table full - this order's fills will carry the instrument IB \
         echoes, which an engine may not mount"
    );
}

/// Whether IB's echo of an execution's instrument (`SYMBOL.EXCHANGE.CURRENCY`, the exec contract) names the one the
/// order was `registered` under (its USER name, read through its kept row as the order was placed:
/// `crate::instrument::contract::contract_of_user_name`): the same symbol and currency, on the same exchange or, for an
/// order routed `SMART`, on any (the echo then names the venue that filled it: `AAPL.ARCA.USD`, `AAPL.IEX.USD`). A
/// forex pair's echo is `USD.IDEALPRO.JPY` for `USDJPY`. Anything else, or a name no kept row reads, is a real mismatch.
fn echo_names(registered: &str, echoed: &str) -> bool {
    let Ok(order) = crate::instrument::contract::contract_of_user_name(registered) else {
        return false;
    };
    let mut fields = echoed.split('.');
    let (Some(symbol), Some(exchange), Some(currency), None) =
        (fields.next(), fields.next(), fields.next(), fields.next())
    else {
        return false;
    };
    symbol.eq_ignore_ascii_case(&order.symbol)
        && currency.eq_ignore_ascii_case(&order.currency)
        && (order.exchange.eq_ignore_ascii_case("SMART")
            || exchange.eq_ignore_ascii_case(&order.exchange))
}

/// How long a venue cancel is held back for the commissions of the order's unjoined fills before they are booked
/// with an UNKNOWN commission (booked as 0.0, named in an `error!`). IB sends a commission report right behind its
/// execution, so this is the "the report is not coming" bound, not a normal-path delay.
pub(crate) const CANCEL_COMMISSION_WAIT_MS: i64 = 5_000;

/// How long a held cancel waits AFTER the venue was asked for the missing commission ([`EventMapper::ask_for_held_commissions`])
/// before the commission is booked unknown. The ask is `reqExecutions`, which re-delivers the day's executions and their commission
/// reports (module doc, trap 5): the first re-request of the stranded-fill ladder falls at [`PENDING_COMMISSION_GRACE_MS`],
/// three times later than the cancel's own bound, so without this the release always preempted the one mechanism that could
/// have recovered the real commission.
pub(crate) const COMMISSION_REREQUEST_WAIT_MS: i64 = 5_000;

impl EventMapper {
    pub(crate) fn new(ids: OrderVenueIdAllocator) -> Self {
        let modifies = PendingModifies::new(std::sync::Arc::clone(ids.sessions()));
        EventMapper {
            ids,
            accepted: Default::default(),
            pending: Default::default(),
            commissions: Default::default(),
            commission_sequence: 0,
            unacked: Default::default(),
            silent_since: Default::default(),
            fill_state: Default::default(),
            emitted: Default::default(),
            emitted_sequence: 0,
            learning: Learning::Idle,
            unroutable: Default::default(),
            unroutable_sequence: 0,
            stats: LearnStats::default(),
            symbols: OrderClientIdSymbols::with_cap(MAX_REGISTERED_SYMBOLS, symbol_table_full),
            rebound: Default::default(),
            finished: Default::default(),
            held_cancels: Default::default(),
            commission_book: Default::default(),
            commission_book_sequence: 0,
            orders_unknown: false,
            hold_executions: false,
            executions_owed: false,
            modifies,
            executions: Default::default(),
            refusals: Default::default(),
            ended: Default::default(),
            clock_ms: None,
            fresh_accepts: Default::default(),
            fresh_ends: Default::default(),
            cancels_written: Default::default(),
        }
    }

    /// The exec loop's turn: its monotonic clock (`now_ms`, only differences of it are used), the fresh accepts that
    /// aged out, and the ends whose hold for IB's words ran out, which go out now, bare (the `OrderCanceled` IB's end
    /// always was). Each turn, so a hold lasts [`REFUSAL_HOLD_MS`] to within a loop turn. `i64::MAX` releases every one.
    pub(crate) fn tick(&mut self, now_ms: i64) -> Vec<Event> {
        self.clock_ms = Some(now_ms);
        self.fresh_accepts.retain(|_, at| now_ms.saturating_sub(*at) <= FRESH_END_WINDOW_MS);
        let mut due: Vec<i32> = self
            .fresh_ends
            .iter()
            .filter(|(_, end)| now_ms.saturating_sub(end.held_ms) >= REFUSAL_HOLD_MS)
            .map(|(order_id, _)| *order_id)
            .collect();
        due.sort_unstable();
        let mut out = Vec::new();
        for order_id in due {
            let Some(end) = self.fresh_ends.remove(&order_id) else { continue };
            // Still this order's id (a fill that completed it meanwhile ended it already).
            if self.ids.order_key_of(order_id) == Some(end.key) {
                out.extend(self.end_over(order_id, end.key, end.end));
            }
        }
        out
    }

    /// Emit OrderAccepted once per order (idempotent) — used both by a real Submitted/PreSubmitted
    /// status AND by the exec-before-open synthesis path. It names the order by `venue_order_id` when the backend
    /// said one ([`IbkrOrderStatus::venue_order_id`]), else by `order_id`.
    fn ensure_accepted(
        &mut self,
        key: OrderIdKey,
        order_id: i32,
        venue_order_id: Option<&OrderVenueId>,
    ) -> Option<Event> {
        // Active/filling ⇒ acked: it leaves the unacked set so a later id-less rejection can no
        // longer be misattributed to it.
        self.unacked.remove(&order_id);
        if self.accepted.insert(key, ()).is_none() {
            // An order this connection placed (a rebound one is a previous connection's): IB's end right behind this
            // accept may be a refusal whose words are still on their way (`fresh_ends`).
            if let Some(now) = self.clock_ms
                && !self.rebound.contains_key(key)
            {
                self.fresh_accepts.insert(order_id, now);
            }
            Some(Event::OrderAccepted(OrderAccepted {
                order_client_id: key,
                venue_order_id: Some(
                    venue_order_id.cloned().unwrap_or_else(|| order_id.to_string().into()),
                ),
                timestamp: 0,
            }))
        } else {
            None
        }
    }

    pub(crate) fn on_order_status(&mut self, s: IbkrOrderStatus) -> Vec<Event> {
        let Some(key) = self.resolve(s.order_id, &s.order_ref) else {
            return vec![]; // already terminal/forgotten, or unknown external order
        };
        let kind = OrderStatusKind::from_ibkr(&s.status);
        let mut out = vec![];
        if kind.is_active()
            && let Some(event) = self.ensure_accepted(key, s.order_id, s.venue_order_id.as_ref())
        {
            out.push(event);
        }
        // ⚠ **IB's `Inactive`, and a word nobody documents (the owner's ruling: an unknown IBKR status is never resting), end
        // the order here too.** This path used to emit nothing for them, true in recon alone: `PendingSubmit` or `PreSubmitted`
        // gave `Accepted` (which empties `unacked`), then IB said `Inactive`, and the order read `Accepted` for ever. Never
        // accepted it is a reject; accepted, the FSM refuses a reject, so it ends as a cancel. An empty word says nothing.
        let inactive = kind == OrderStatusKind::Inactive && !s.status.is_empty();
        let over = inactive.then(|| order_over_words(&self.text(key), &s.status));
        if let Some(over) = &over
            && self.unacked.contains(&s.order_id)
        {
            return self.reject(s.order_id, key, over);
        }
        if inactive || matches!(kind, OrderStatusKind::Cancelled | OrderStatusKind::ApiCancelled) {
            // IB said the order's end: a cancel written for it is answered, even while that end is held.
            self.cancels_written.remove(&s.order_id);
            if self.fresh_ends.contains_key(&s.order_id) {
                return out; // IB says the end it already said; the held one stands
            }
            // IB's refusal of this order, said before its status: the end carries IB's words. Said after: behind an end
            // IB made right after the accept it is waited for (`fresh_ends`); behind any other it is only logged
            // (`on_error`), and the end goes out at once, as it always did.
            if let Some(r) = self.refusals.remove(&s.order_id) {
                let end = CancelEnd { cause: CancelCause::Refused, error: r.error };
                out.extend(self.end_over(s.order_id, key, end));
            } else {
                let end = CancelEnd::of_status(kind, over.as_ref());
                if let Some(held_ms) = self.hold_fresh_end(s.order_id) {
                    self.fresh_ends.insert(s.order_id, FreshEnd { key, end, held_ms });
                } else {
                    out.extend(self.end_over(s.order_id, key, end));
                }
            }
        }
        // Filled status is folded from execDetails+commission (below), not here (avg-price-only
        // status can't carry the exec_id vike's FillEvent needs).
        out
    }

    /// End `order_id` as over at the venue: an `OrderCanceled` as `end` says, or held back while a fill of it
    /// still waits for its commission.
    ///
    /// Fills still awaiting their commission: the cancel is HELD back for them (a bounded time,
    /// `release_held_cancels`) rather than flushing the fills with an invented commission. The real
    /// commission follows the execution within milliseconds, and the fill carries it when it does;
    /// the terminal then follows the fills, which is the order the engine's FSM needs
    /// ([...PartiallyFilled, Canceled]). `commissions` is deliberately NOT swept here: a parked
    /// commission is keyed only by exec_id and its execution never arrived, so there is nothing to
    /// attribute it to this order_id with. It expires on its own terms - when its execDetails finally
    /// arrives and resolves to no local order (this cancel forgot the id), `on_execution_details`
    /// releases it with a `warn!`. `end` says why ([`CancelEnd`]).
    fn end_over(&mut self, order_id: i32, key: OrderIdKey, end: CancelEnd) -> Vec<Event> {
        if self.has_unjoined(order_id) {
            tracing::debug!(
                order_client_id = %self.text(key),
                order_id,
                "ibkr: cancel held back until the commission of the order's fill(s) arrives"
            );
            self.held_cancels.entry(order_id).or_insert_with(|| HeldCancel {
                key,
                first_seen_ms: None,
                asked_ms: None,
                end,
            });
            return vec![];
        }
        self.end_as_cancelled(order_id, key, end)
    }

    /// Expose the registry for reconnect resync (Task 10).
    pub(crate) fn ids_mut(&mut self) -> &mut OrderVenueIdAllocator {
        &mut self.ids
    }

    /// Read-only registry access — the readiness/stream-death queries `execution::run_execution` makes on
    /// every command, which have no business taking a `&mut`.
    pub(crate) fn ids(&self) -> &OrderVenueIdAllocator {
        &self.ids
    }

    /// Every order client id this mapper still holds live per-order state for: submitted-but-unacked orders
    /// plus accepted ones. Used by `execution::run_execution`'s stream-death arm to NAME the orders whose
    /// venue state became unknowable, since nothing can be synthesized for them truthfully.
    pub(crate) fn live_order_client_ids(&self) -> Vec<OrderClientId> {
        let mut out: Vec<OrderClientId> = self
            .unacked
            .iter()
            .filter_map(|oid| self.ids.order_key_of(*oid))
            .chain(self.accepted.keys())
            .map(|key| self.text(key))
            .collect();
        out.sort_unstable_by(|a, b| a.as_str().cmp(b.as_str()));
        out.dedup();
        out
    }

    /// Re-seed the order client id⇄orderId map from one row of an open-order snapshot delivered after
    /// reconnect. IBKR does NOT replay open orders/executions on its own — `orderRef` IS the order client id
    /// (that's how it round-trips through the venue), so this `bind`s `order_id → order_ref` into
    /// the `OrderVenueIdAllocator` exactly like a fresh submit would.
    ///
    /// Two cases, distinguished by the `unacked` set ("core submitted this but has NOT yet seen its
    /// `OrderAccepted`"):
    ///
    /// - **`order_id` was in `unacked`** — the order was mid-flight when the socket blipped: the
    ///   core submitted it, IB accepted it server-side, but the confirming
    ///   `OrderStatus(Submitted/PreSubmitted)` was lost before it arrived. The core is still waiting
    ///   for the accept, so we MUST emit `OrderAccepted` (via the idempotent `ensure_accepted` idiom,
    ///   exactly like the exec-before-open synthesis in `on_execution_details`) to unstick it — otherwise
    ///   the `OrderRecord` FSM never leaves `Submitted` and the order's eventual terminal is dropped
    ///   as an invalid transition → the order silently vanishes.
    /// - **`order_id` was NOT in `unacked`** — an EXTERNAL order (opened in a previous
    ///   session/process this instance never submitted), or one already accepted before the blip
    ///   (already in `accepted`). Mark it accepted SILENTLY and emit nothing: re-emitting would be a
    ///   spurious duplicate, or an accept for an order client id the core never submitted.
    ///
    /// `key` is the row's `orderRef` read in this mapper's table ([`EventMapper::key_of_ref`]); `venue_order_id` is the
    /// row's own id of the order when it is not `order_id` (the Client Portal list's `orderId`), which that accept
    /// names it by.
    pub(crate) fn rebind_open_order_key(
        &mut self,
        order_id: i32,
        key: OrderIdKey,
        venue_order_id: Option<&OrderVenueId>,
    ) -> Vec<Event> {
        self.ids.bind(order_id, key);
        if self.unacked.remove(&order_id) {
            // Mid-flight: its accept was lost in the blip — synthesize it (idempotent).
            self.ensure_accepted(key, order_id, venue_order_id).into_iter().collect()
        } else {
            // External / already-accepted: mark accepted so a later status emits no duplicate.
            self.accepted.insert(key, ());
            vec![]
        }
    }

    /// [`EventMapper::rebind_open_order_key`] of a row's `orderRef` as the venue sent it (the cpapi pump's
    /// `IbkrInbound::OpenOrder`, and the order list's answer to `IbkrTransport::locate_restored`): THE parse of those.
    pub(crate) fn rebind_open_order_ref(
        &mut self,
        order_id: i32,
        order_ref: &str,
        venue_order_id: Option<&OrderVenueId>,
    ) -> Vec<Event> {
        let key = self.key_of_ref(order_ref);
        self.rebind_open_order_key(order_id, key, venue_order_id)
    }
}

/// What the exec loop does next after a snapshot request ended ([`EventMapper::snapshot_ended`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LearnStep {
    /// Not the request the mapper is waiting for (the stranded-fill sweep asks for executions too).
    Ignore,
    /// The open orders are known: ask for the day's executions now.
    RequestExecutions,
    /// Both ended complete: the bridge knows the venue.
    Done,
    /// A request failed or timed out: the bridge does not know the venue.
    Failed,
    /// The open orders ENDED, but what they said cannot be trusted: rows exist, none is this client's, and some
    /// carry an `orderRef` (an order of ours that the decoder did not attribute to us looks exactly like that).
    /// The connection is NOT learned; the exec loop says so loudly. See [`LearnStats::suspicious`].
    Suspicious,
}

/// What the open-order snapshot of a fresh connection contained, for the operator's log and for the one
/// judgement the bridge makes about it ([`LearnStats::suspicious`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct LearnStats {
    /// Rows the venue returned.
    pub rows: usize,
    /// Rows that are this client's.
    pub ours: usize,
    /// Rows that are NOT this client's but carry an `orderRef` (someone else's tagged order, a hand-typed note
    /// in TWS, or ours that the decoder did not attribute to us). Informational: a foreign row whose client id
    /// or account DID decode is just somebody else's order.
    pub foreign_with_ref: usize,
    /// Rows that are not this client's, carry a bridge-shaped `orderRef` AND whose client id and account did not
    /// decode at all (client id 0, empty account): the shape a blind decoder gives every row, ours included.
    /// This is what [`LearnStats::suspicious`] counts.
    pub undecoded_with_ref: usize,
    /// The order client ids this connection rebound (a working or resting order of ours).
    pub bound: Vec<String>,
}

impl LearnStats {
    /// Rows exist, none is ours, and some are UNDECODED and tagged (client id 0, no account, a bridge-shaped
    /// `orderRef`). A decoder that left the client id and account empty gives every row exactly that shape, ours
    /// included, and a "learned" connection over such rows would be blind: it must not claim to have learned.
    /// Rows whose client id or account DID decode are somebody else's orders and not suspicious, whatever their
    /// `orderRef` says: a hand-typed note in TWS, another API client's tag (review of W14e, finding 2: one such
    /// row used to block all trading).
    pub(crate) fn suspicious(&self) -> bool {
        self.rows > 0 && self.ours == 0 && self.undecoded_with_ref > 0
    }
}

/// The tests' words: an order named by its text, read in this mapper's table.
#[cfg(test)]
impl EventMapper {
    fn key_of(&self, order_client_id: &OrderClientId) -> OrderIdKey {
        self.ids.sessions().parse(order_client_id.as_str())
    }

    pub(crate) fn rebind_open_order(&mut self, order_id: i32, order_ref: &str) -> Vec<Event> {
        self.rebind_open_order_ref(order_id, order_ref, None)
    }

    pub(crate) fn register_symbol(&mut self, order_client_id: &OrderClientId, symbol: &str) {
        self.register_symbol_key(self.key_of(order_client_id), symbol);
    }

    pub(crate) fn recently_finished(&self, order_client_id: &OrderClientId) -> bool {
        self.recently_finished_key(self.key_of(order_client_id))
    }

    fn retire(&mut self, order_client_id: &OrderClientId) {
        self.retire_key(self.key_of(order_client_id));
    }

    pub(crate) fn note_modify(
        &mut self,
        order_client_id: &OrderClientId,
        pending: PendingModify,
    ) -> Option<Event> {
        self.note_modify_key(self.key_of(order_client_id), pending)
    }

    pub(crate) fn take_modify(&mut self, order_client_id: &OrderClientId) -> Option<PendingModify> {
        self.take_modify_key(self.key_of(order_client_id))
    }

    pub(crate) fn modify_acknowledged(
        &mut self,
        order_client_id: &OrderClientId,
        order_id: i32,
        qty: f64,
        price: Option<f64>,
    ) {
        self.modify_acknowledged_key(self.key_of(order_client_id), order_id, qty, price);
    }
}

#[path = "event_mapper_tests.rs"]
#[cfg(test)]
mod event_mapper_tests;

#[path = "event_mapper_property_tests.rs"]
#[cfg(test)]
mod event_mapper_property_tests;
