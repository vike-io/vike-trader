//! **A session's VENUE LINK**: what the daemon does when the connection between its adapter and the venue
//! drops by itself (decision 0164 verdict 7(b), wave 2 W14 and W14b, amended 2026-11-21): for a venue whose BRIDGE
//! declares that its session cannot heal itself (`VenueAdapter::link_probe`: IBKR's SOCKET gateway, which latches dead
//! for good at the daily logoff; FXCM's ForexConnect session, which its exec thread never logs into again once the SDK
//! gave it up). Nothing here names a venue.
//!
//! A child of `session` because it works the session's private state: the adapter, the ring, the lease.
//! The POLICY (probe, backoff, ask the rows before every attempt, hold a login the venue's calendar closes) is
//! `crate::session::reconnect`'s and the venue's facts are the lane's `VenueLinkWatchSource`; this file is the session
//! half the loop drives.
//!
//! # The four states
//!
//! ```text
//!  Up ---- two probes in a row fail (or a bridge reports its link gone) ----> Down ---- the rows say stop ----> GaveUp
//!   ^ ^                                                           |                                              ^
//!   | '------------------- restore succeeds ----------------------'                                              |
//!   '----- restore succeeds ---- Parked (a start the lane refused `venue unreachable`) ---- the rows say stop ----'
//! ```
//!
//! * **Parked** (owner ruling 2026-11-16: IBKR's gateway not logged in yet at a start, the server start no longer
//!   waits for it). A start the lane refused `venue unreachable` for a venue it gives a link to watch is kept
//!   (`AccountSession::park`) and its supervisor runs at once: no adapter, so its first pass goes straight to the
//!   restore below, which the port's answer (the bridge's 2-second probe) lets through; the restore starts the
//!   parked start, with no restart. Meanwhile a client's `TradeOpen` is accepted and its `AdapterStart` answered
//!   `venue unreachable` with the lane's words (`parked_refusal`: "IBKR gateway not logged in yet", what `trade
//!   health` shows), which the tradehub retries on its backoff: its engine is built only from a `Running` reply, so
//!   no engine mounts and no order is sent before the venue session is up. The client's final `Detach` does not
//!   retire a parked session (its orphan timeout does); the rows saying stop give it up like a `Down` one. A start the
//!   lane refused `fx_market_closed` (an FX venue's while the FX week is closed) is parked the same way, held by the
//!   calendar (below), and answered `fx_market_closed` in the calendar's words, so the tradehub waits for the open; the
//!   supervisor logs it in at the open, on its backoff.
//!
//! * **Down.** At the loss, in this order: the state goes Down and the adapter is marked dead (every command
//!   still queued is ANSWERED from then on, never dispatched to a bridge that is going away); a bounded moment
//!   is given for a bridge that REPORTS its link gone (`ExecLink{up:false}`, which the IBKR bridge does at
//!   its stream's death: a loss it reported needs no wait; one a probe found first waits out the grace) to
//!   name the orders it had in flight;
//!   the dead adapter is torn down (its client must not linger: the socket library the bridge wraps
//!   reconnects by itself, and a zombie client that came back to the returning gateway would hold
//!   the client ids the rebuilt one needs); the `AdapterStart` is parked; and **the attached lease is ended
//!   with `Bye(ServerStopping)`, after the ring has been written to it**, so the CLIENT's link goes down NOW
//!   (its `ExecLink` down, the strategies' `Disconnected`, the stuck-order watchdog deferred) instead of
//!   staying "up" for the ~85 s the gateway is away. While down, a client's `TradeOpen` is refused with
//!   words (a plain error it retries on its own schedule, which keeps its link reporting down: `Live` is
//!   announced only when the venue session is back) and the status report says the adapter is not up. Nothing
//!   is sent to the venue and no order vanishes.
//! * **Restore** (one attempt, only while the rows still say go and the port answers): the adapter is
//!   first the ring gets a NEW EPOCH (under the open lock; a lease still attached, none can be, is ended), BEFORE
//!   the adapter exists, so whatever a bridge pushes the moment it connects belongs to the new ring and is
//!   delivered to the first lease (it used to be swapped after the start and the replay was lost with the old
//!   ring). The rebuilt adapter's order client id map is empty, which is the situation `gateway_epoch` exists to name: the
//!   client answers a foreign epoch with a `ReplayUnavailable` reconcile and its `epoch_changed` re-teaching.
//!   Then the adapter is started again over the parked `AdapterStart` with NO lock held for the venue's login
//!   (it can take long: the daemon's stop and the reaper must not wait for it; `start_adapter_locked` takes
//!   the adapter lock itself, after the login, to install, and tears the adapter down if the session was
//!   retired meanwhile). An attempt the venue refuses changes nothing else. Once it is up, under the open
//!   lock: the session is marked up (and HELD, below) and a `ReconcileNow` is owed to the next lease. The
//!   client's next redial is the one that announces `Live`.
//! * **Held by the calendar** (still Down, or still Parked). While the venue's calendar closes every login (an FX venue
//!   over the FX weekend: `vike_venues::session::fx_login_closed_until`, on the lane's FX clock) no restore is ATTEMPTED.
//!   A session no lease holds is RETIRED at the hold (`link_held`, the owner's fix of 2026-12-19): the client's redial
//!   opens a fresh session whose start the lane refuses `fx_market_closed`, which PARKS it (above), so the block reaches
//!   the tradehub at its first redial. Kept `Down`, it refused every redial with words (the client redialled every 5 s)
//!   until the orphan reaper retired it 30 minutes later. A session a lease holds (a parked one) is kept, and nothing
//!   backs off: the state's words become the calendar's (`FX market closed: login at <open>`, what a reject, a refused
//!   open and `trade health` read), said in ONE line, and the first pass after the open makes the one attempt, then the
//!   backoff, for as long as the rows say go. The rows are still read on every pass. A session that is up when the market
//!   closes is left alone. A restore that FAILS after the open puts its own error in place of the calendar's words, and a
//!   parked start is answered `venue unreachable` again (`link_words`), so nothing says "market closed" once it is open.
//! * **On probation** (still Up). A bridge whose probe can say its session is up (`VenueLinkWatchSource::up`: FXCM, whose
//!   start returns before its login) has a restore counted healthy only once it said so on every probe for the bridge's
//!   probation (FXCM's 30 s); a loss before that is one more failed restore for the loop's backoff
//!   (`crate::session::reconnect`'s module doc).
//! * **GaveUp.** The rows said stop (the account is no longer active at its tier, or the venue-scoped two-tier
//!   conflict of decision 0140 arrived). The words are logged and carried by every later command's reject.
//!   A client's own `AdapterStart` clears the state and starts afresh, which the lane then judges by the
//!   rows itself. (A rows READ that failed is not a stop: the loop waits and asks again.)
//!
//! # Held: a rebuilt adapter that cannot manage the orders of the one before it
//!
//! No resting order is cancelled by any of this (owner ruling D6): they sit at the venue. A rebuilt IBKR
//! bridge starts BLIND to them: its order-client-id-to-order-id map is empty, so until it has asked the venue it can
//! neither cancel nor modify them (the cancel is refused, nothing is sent) and it misses their fills. An
//! engine that believed otherwise would hold a cancel it thinks is pending, or a position short of what the
//! venue holds. So the daemon keeps a LEDGER ([`VenueLinkSupervisorResting`]) of the orders it sent and has not seen finish, and
//! **when an adapter REPLACES another (a restore, or a client's different `AdapterStart`) over a non-empty
//! ledger the session is HELD**: every order verb (submit, cancel, modify) is answered with a terminal reject
//! (a submit) or an advisory (a cancel or modify) carrying `held_refusal` as its `error`, and is NOT sent. Queries, the
//! reconcile and the events of the venue go on.
//!
//! **The hold is released by the bridge itself.** The rebuilt IBKR bridge asks the venue for its open orders
//! the moment it connects, rebinds the ones THIS client placed (the others it ignores), replays the day's
//! executions, and only then announces `ExecLink{up:true}` (`vike-ibkr`'s `exec.rs`, `announce_link`). The
//! forwarder takes that as "this bridge is no longer blind": [`AccountSession::bridge_learned`] clears the
//! hold, and `hold_if_blind` does not set one for a bridge that announced before it was installed. An order client id
//! the venue no longer lists is finished (filled or cancelled while the connection was down): the bridge
//! does not claim to know which, the reconcile the restore owes reports it. **If the bridge's learning
//! FAILS** (a request errors or does not end in time) it announces nothing and the hold STAYS: the operator
//! cancels or confirms the resting orders at the venue, then ends the session (a client's final `Detach`,
//! the orphan timeout) or restarts the daemon. A replacement over an EMPTY ledger is not held. The reconcile
//! the restore owes still reports (under the default `quarantine` policy it reports and folds nothing).
//!
//! **The handover (W14f).** A new adapter's client is taught `(order client id, symbol)` for every order the ledger holds
//! BEFORE its bridge may replay the day's executions (`start_adapter_locked` calls `adopt_restored` as soon as the
//! lane returns the client; the IBKR bridge holds its replay until then), because a replayed fill is stamped with
//! IB's own spelling of the instrument and the engine drops one it does not mount. That books the fills of orders
//! THIS daemon sent; the fills of orders only the tradehub knew are not recovered.
//!
//! **A bridge that never learns is held too.** [`AccountSession::watch_learning`] gives a supervised venue's bridge
//! [`LEARN_BUDGET`] to announce `ExecLink{up:true}`; past it the session is held with [`unlearned_refusal`], on a first
//! start as on a rebuild, and a later announcement releases it.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use vike_execution::OrderKeyIndex;
use vike_gatewayhub_client::refusals::RefusalGatewayhubTrade;
use vike_model::AccountTier;
use vike_model::ArmingBlock;
use vike_model::OrderClientId;
use vike_model::Venue;
use vike_model::events::Event;
use vike_model::orders::client_id::OrderIdKey;
use vike_order_sessions::OrderSessions;

use super::{AccountSession, Inner, lock};
use crate::trade::dispatch::ExecutionClientDispatchCommand;

mod supervisor;

/// The state of a session's supervised venue link. See the module doc.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum VenueLinkSupervisorState {
    /// The link is up, or the venue has none the daemon supervises.
    Up,
    /// The link dropped; the daemon is bringing it back.
    Down {
        /// Why the link was called lost.
        why: String,
    },
    /// The rows said stop; the daemon is not bringing it back.
    GaveUp {
        /// What the rows said.
        why: String,
    },
    /// A start found the venue session not answering yet, or the venue's calendar closed, and waits for it (module doc,
    /// "Parked").
    Parked {
        /// The lane's words for it (`VenueLinkWatchSource::not_ready_words`), or the calendar's while it holds the start.
        why: String,
        /// What a client's start is answered with meanwhile: `VenueUnreachable`, or `FxMarketClosed` while the
        /// calendar holds the start.
        block: ArmingBlock,
    },
}

impl VenueLinkSupervisorState {
    pub(super) fn is_up(&self) -> bool {
        matches!(self, VenueLinkSupervisorState::Up)
    }

    /// The refusal a command rejected by this state carries as its `error` (`None` while up).
    pub(super) fn refusal(&self, venue: Venue) -> Option<RefusalGatewayhubTrade> {
        match self {
            VenueLinkSupervisorState::Up => None,
            VenueLinkSupervisorState::Down { why } => {
                Some(RefusalGatewayhubTrade::LinkDown { venue, why: why.clone() })
            }
            VenueLinkSupervisorState::GaveUp { why } => {
                Some(RefusalGatewayhubTrade::LinkGaveUp { venue, why: why.clone() })
            }
            VenueLinkSupervisorState::Parked { why, .. } => Some(parked_refusal(venue, why)),
        }
    }
}

/// The words a client's start a PARKED session holds is answered in: the calendar's own while it holds the start (the
/// lane's words, so the tradehub reads what it reads from a fresh start), else the parked refusal.
fn parked_text(venue: Venue, why: &str, block: ArmingBlock) -> String {
    if block == ArmingBlock::FxMarketClosed {
        why.to_string()
    } else {
        parked_refusal(venue, why).rendered()
    }
}

/// The refusal a PARKED start answers with, and `trade health` shows (it leads with the lane's words); a command
/// refused while parked carries it as its `error` (`AccountSession::synthesize`).
fn parked_refusal(venue: Venue, why: &str) -> RefusalGatewayhubTrade {
    RefusalGatewayhubTrade::StartParked { why: why.to_string(), venue }
}

/// How long the lease being replaced is given to be read to its end, after the fence, once it is forced shut.
const FORCED_CLOSE_WAIT: Duration = Duration::from_secs(2);

/// The most a loss found by a PROBE waits for the bridge to say so itself before the adapter is torn down
/// (so the bridge can name the orders it had in flight in its own stream-death log; the teardown used to
/// pre-empt it). A loss the bridge reported needs no wait. Also capped at five probe periods, so a test's
/// millisecond schedule does not wait for a production number.
const BRIDGE_REPORT_GRACE: Duration = Duration::from_millis(1_500);

/// The slice a pause sleeps in, so a stop request or a bridge's report is heard promptly.
const PAUSE_SLICE: Duration = Duration::from_millis(50);

/// The most orders the ledger names; past it the ledger only remembers THAT it overflowed (and is then
/// never empty), which is the safe direction.
const MAX_RESTING: usize = 4096;

/// The most fill ids the ledger remembers per order (the dedup of replayed fills). Past it the order is never
/// retired by its fills (the safe direction: it stays in the ledger until a terminal event names it).
const MAX_FILLS_PER_ORDER: usize = 256;

/// One order the ledger holds.
#[derive(Debug, Default)]
struct Sent {
    /// The quantity the order asked for (0 = unknown: the order is retired only by a terminal event).
    qty: f64,
    /// The quantity of its fills seen so far, each execution counted once.
    filled: f64,
    /// The trade ids counted in `filled`.
    seen: HashSet<String>,
    /// More fills than `MAX_FILLS_PER_ORDER`: `filled` is no longer trusted.
    untrusted: bool,
    /// The symbol the order was sent under (the unified one the engine registered it with): what a rebuilt
    /// bridge is TAUGHT about the order before it replays the day's executions (see `symbols`). Empty = unknown.
    symbol: String,
}

/// The orders a SUPERVISED session sent toward its venue and has not seen finish, by the order's key (its order client
/// id in the daemon's session table, `AccountSessions::order_sessions`): the
/// only thing the daemon knows about what may rest at the venue (or be in flight to it) across a rebuild of
/// the adapter. It is filled when a `Submit` is queued for the adapter and emptied, per order, by a terminal
/// event (`finished`) **or by its fills adding up to the quantity it asked for**: a bridge that learns an
/// order finished while it was down reports the fills it missed as PARTIAL fills (it cannot know the order's
/// total), so without the sum such an order would stay here for ever and hold every later rebuild. An order
/// whose fate the adapter never reported stays in it: that is the point.
#[derive(Debug, Default)]
pub(super) struct VenueLinkSupervisorResting {
    orders: OrderKeyIndex<Sent>,
    overflowed: bool,
}

impl VenueLinkSupervisorResting {
    /// A `Submit` for order `key` (asking for `qty`, on `symbol`) was queued for the adapter.
    pub(super) fn sent(&mut self, key: OrderIdKey, qty: f64, symbol: &str) {
        if self.orders.len() >= MAX_RESTING && !self.orders.contains_key(key) {
            self.overflowed = true;
            return;
        }
        let qty = if qty.is_finite() && qty > 0.0 { qty } else { 0.0 };
        if let Some(sent) = self.orders.get_mut(key) {
            sent.qty = qty;
            sent.symbol = symbol.to_string();
        } else {
            self.orders.insert(key, Sent { qty, symbol: symbol.to_string(), ..Sent::default() });
        }
    }

    /// The symbol order `key` was sent on, while the ledger holds it (`None`: not held, or sent with none).
    pub(super) fn symbol_of(&self, key: OrderIdKey) -> Option<&str> {
        self.orders.get(key).map(|sent| sent.symbol.as_str()).filter(|symbol| !symbol.is_empty())
    }

    /// The `(order client id, symbol)` pairs of the orders the ledger holds, sorted: what a NEW bridge is taught before it
    /// replays the day's executions, so the fills it replays of these orders carry the symbol the engine knows
    /// them by (the execution's own instrument spelling never equals it: `AAPL.IBEOS.USD` for `AAPL`).
    /// An order sent with no symbol is not in it. No venue order id: the ledger keeps none (IBKR's bridge re-learns
    /// its ids from the venue's own replay, and its numeric id belongs to one API client id). The keys are rendered
    /// through `sessions` (the table they were parsed in) and sorted by that text.
    pub(super) fn symbols(&self, sessions: &OrderSessions) -> Vec<vike_execution::RestoredOrder> {
        let mut rows: Vec<(OrderClientId, &String, OrderIdKey)> = self
            .orders
            .iter()
            .filter(|(_, sent)| !sent.symbol.is_empty())
            .map(|(key, sent)| (sessions.render(key), &sent.symbol, key))
            .collect();
        rows.sort_unstable();
        rows.into_iter()
            .map(|(_, symbol, key)| vike_execution::RestoredOrder::new(key, symbol))
            .collect()
    }

    /// An event passed through the ring: an order that finished leaves the ledger. `key`: the key of the order the
    /// event names (`None`: it names none, or an empty id, which no ledger order has), in `sessions`, the daemon's table.
    pub(super) fn finished(
        &mut self,
        event: &Event,
        key: Option<OrderIdKey>,
        sessions: &OrderSessions,
    ) {
        let Some(key) = key else { return };
        if let Event::OrderPartiallyFilled(e) = event {
            self.filled(key, &e.fill.trade_id.text_in(sessions), e.fill.last_qty);
        } else if event.ended_order().is_some() {
            self.orders.remove(key);
        }
    }

    /// One fill of order `key` (a partial) passed: when the fills add up to the order's quantity (within the
    /// engine's one quantity tolerance) the order is done.
    fn filled(&mut self, key: OrderIdKey, trade_id: &str, qty: f64) {
        use vike_execution::execution_engine::LOCAL_VIEW_QUANTITY_TOLERANCE;
        let Some(sent) = self.orders.get_mut(key) else { return };
        if sent.untrusted || !qty.is_finite() || qty <= 0.0 {
            return;
        }
        if !sent.seen.insert(trade_id.to_string()) {
            return; // a replay of a fill already counted
        }
        if sent.seen.len() > MAX_FILLS_PER_ORDER {
            sent.untrusted = true;
            return;
        }
        sent.filled += qty;
        if sent.qty > 0.0 && sent.filled + LOCAL_VIEW_QUANTITY_TOLERANCE >= sent.qty {
            self.orders.remove(key);
        }
    }

    /// Nothing may rest: no order is open and the ledger never overflowed.
    pub(super) fn is_empty(&self) -> bool {
        self.orders.is_empty() && !self.overflowed
    }

    /// The keys of the orders the ledger holds now, in no particular order.
    pub(super) fn snapshot(&self) -> Vec<OrderIdKey> {
        self.orders.keys().collect()
    }

    /// Whether the ledger lost track (more orders than it holds).
    pub(super) fn overflowed(&self) -> bool {
        self.overflowed
    }

    /// An order the daemon has decided is finished leaves the ledger.
    pub(super) fn forget(&mut self, key: OrderIdKey) {
        self.orders.remove(key);
    }
}

/// What the BRIDGE of one adapter said about its learning of the venue, as the forwarder saw it: whether it
/// announced `ExecLink{up:true}`, and every order it announced since it started, by key (an `OrderAccepted` for each
/// order it rebound, the fills and terminals it reported). Per adapter, created before the adapter starts, so
/// what the bridge pushed the moment it connected is counted whatever the install order.
#[derive(Debug, Default)]
pub(super) struct BridgeLearning {
    learned: AtomicBool,
    announced: Mutex<OrderKeyIndex<()>>,
}

impl BridgeLearning {
    /// An event from the bridge passed the forwarder: note the order it is about. Which events announce an
    /// order (the rebound accept, the fill wraps, the terminals) is decided here, **exhaustively over
    /// `Event`**, so a new variant must be classified; `key` is the key of the order the event names (the model's
    /// `Event::order_client_id`; `None` when it names none or an empty id).
    pub(super) fn note(&self, event: &Event, key: Option<OrderIdKey>) {
        let announces = match event {
            Event::OrderAccepted(_)
            | Event::OrderPartiallyFilled(_)
            | Event::OrderFilled(_)
            | Event::OrderCanceled(_)
            | Event::OrderRejected(_)
            | Event::OrderDenied(_)
            | Event::OrderExpired(_) => true,
            Event::Fill(_)
            | Event::OrderSubmitted(_)
            | Event::OrderTriggered(_)
            | Event::OrderLiquidated(_)
            | Event::OrderModified(_)
            | Event::OrderCancelRejected(_)
            | Event::OrderModifyRejected(_)
            | Event::CommissionCorrection(_)
            | Event::OrderResized(_)
            | Event::PositionOpened(_)
            | Event::PositionChanged(_)
            | Event::PositionClosed(_)
            | Event::AccountState(_)
            | Event::Funding(_)
            | Event::PositionLiquidated(_) => false,
        };
        let Some(key) = key.filter(|_| announces) else {
            return;
        };
        let mut announced = lock(&self.announced);
        if announced.len() < MAX_RESTING {
            announced.insert(key, ());
        }
    }

    /// The bridge announced `ExecLink{up:true}`.
    pub(super) fn mark_learned(&self) {
        self.learned.store(true, Ordering::SeqCst);
    }

    fn is_learned(&self) -> bool {
        self.learned.load(Ordering::SeqCst)
    }
}

/// The held ledger orders the bridge never announced: the ones it did not find at the venue (they finished while
/// the connection was down) or could not see. Each with its order client id (rendered through `sessions`, the table
/// the keys were parsed in), sorted by it.
pub(super) fn unaccounted(
    held: &[OrderIdKey],
    learning: &BridgeLearning,
    sessions: &OrderSessions,
) -> Vec<(OrderClientId, OrderIdKey)> {
    let announced = lock(&learning.announced);
    let mut missing: Vec<(OrderClientId, OrderIdKey)> = held
        .iter()
        .filter(|key| !announced.contains_key(**key))
        .map(|key| (sessions.render(*key), *key))
        .collect();
    missing.sort_unstable();
    missing
}

/// What a bridge's announcement that it learned the venue does to a hold, given the ledger order client ids it did not
/// account for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum VenueLinkSupervisorDecision {
    /// Every ledger order client id accounted for: lift.
    Lift,
    /// On a DEMO tier: lift, and say loudly which order client ids the bridge never mentioned; they are forgotten.
    LiftNaming(Vec<OrderClientId>),
    /// On a LIVE tier: stay held over these order client ids (a live session rebuilds unattended; the hold is its only
    /// barrier, and an order nobody can vouch for is exactly what it exists for).
    Hold(Vec<OrderClientId>),
}

pub(super) fn decide(
    tier: AccountTier,
    missing: Vec<OrderClientId>,
    overflowed: bool,
) -> VenueLinkSupervisorDecision {
    if missing.is_empty() && !overflowed {
        VenueLinkSupervisorDecision::Lift
    } else if tier == AccountTier::Live {
        VenueLinkSupervisorDecision::Hold(missing)
    } else {
        VenueLinkSupervisorDecision::LiftNaming(missing)
    }
}

/// Whether `cmd` is a verb about an order (a submit, a cancel or a modify): the ones a held session refuses.
pub(super) fn carries_order(cmd: &ExecutionClientDispatchCommand) -> bool {
    matches!(
        cmd,
        ExecutionClientDispatchCommand::Submit { .. }
            | ExecutionClientDispatchCommand::SubmitBatch { .. }
            | ExecutionClientDispatchCommand::Cancel { .. }
            | ExecutionClientDispatchCommand::CancelBatch { .. }
            | ExecutionClientDispatchCommand::Modify { .. }
    )
}

/// Called under `inner` when an adapter is installed (a start, or the supervisor's restore). An adapter that
/// REPLACES one (`restore`, or a start after a first one) is a new bridge that is blind to every order the ledger
/// still holds, so the session is HELD; returns the words, for the log line. `None` = nothing held.
///
/// `learning`: the bridge may already have announced that it learned the venue (`ExecLink{up:true}`, which can
/// beat this install): it is then judged at once, exactly as `bridge_learned` would judge it. `sessions`: the table
/// the ledger's keys were parsed in, which renders them for the words.
pub(super) fn hold_if_blind(
    inner: &mut Inner,
    venue: Venue,
    restore: bool,
    learning: &BridgeLearning,
    sessions: &OrderSessions,
) -> Option<String> {
    let replaces = restore || inner.had_adapter;
    inner.had_adapter = true;
    if !replaces || inner.resting.is_empty() {
        if learning.is_learned() {
            inner.held = None;
            inner.held_order_client_ids.clear();
        }
        return None;
    }
    inner.held_order_client_ids = inner.resting.snapshot();
    inner.held_overflowed = inner.resting.overflowed();
    if learning.is_learned() {
        return settle(inner, venue, learning, sessions);
    }
    let refusal = held_refusal(
        venue,
        inner.held_order_client_ids.len().to_string(),
        sample(&inner.held_order_client_ids, sessions),
    );
    let words = refusal.to_string();
    inner.held = Some(refusal);
    Some(words)
}

/// Judge a bridge that says it learned the venue against the ledger order client ids the hold is waiting on: lifts the
/// hold, or leaves it (naming the order client ids nobody vouched for); returns the words while it stays held.
fn settle(
    inner: &mut Inner,
    venue: Venue,
    learning: &BridgeLearning,
    sessions: &OrderSessions,
) -> Option<String> {
    let (missing, keys): (Vec<OrderClientId>, Vec<OrderIdKey>) =
        unaccounted(&inner.held_order_client_ids, learning, sessions).into_iter().unzip();
    match decide(inner.tier, missing, inner.held_overflowed) {
        VenueLinkSupervisorDecision::Lift => {
            inner.held = None;
            inner.held_order_client_ids.clear();
            None
        }
        VenueLinkSupervisorDecision::LiftNaming(named) => {
            tracing::error!(
                venue = %venue,
                unaccounted = ?named,
                overflowed = inner.held_overflowed,
                "TRADE-LINK: the rebuilt bridge learned the venue but never mentioned these orders the \
                 session had sent: they finished while the connection was down, or the bridge cannot see \
                 them. The session is RELEASED (demo tier) and forgets them; a fill among them is the \
                 reconcile to find"
            );
            // `named` is `missing`, and `keys` are its keys.
            for key in keys {
                inner.resting.forget(key);
            }
            inner.held = None;
            inner.held_order_client_ids.clear();
            None
        }
        VenueLinkSupervisorDecision::Hold(named) => {
            let count = if inner.held_overflowed {
                format!("more than {MAX_RESTING}")
            } else {
                named.len().to_string()
            };
            let named_text: Vec<&str> = named.iter().map(OrderClientId::as_str).collect();
            let refusal = held_refusal(venue, count, named_text.join(", "));
            tracing::error!(
                venue = %venue,
                unaccounted = ?named,
                "TRADE-LINK: the rebuilt bridge learned the venue but never mentioned these orders the \
                 session had sent. This is a LIVE session: it stays HELD"
            );
            let words = refusal.to_string();
            inner.held = Some(refusal);
            Some(words)
        }
    }
}

/// Up to ten of the orders' client ids (rendered through `sessions`), sorted, for a log line or a reject.
fn sample(keys: &[OrderIdKey], sessions: &OrderSessions) -> String {
    let mut sorted: Vec<OrderClientId> = keys.iter().map(|key| sessions.render(*key)).collect();
    sorted.sort_unstable();
    sorted.truncate(10);
    sorted.iter().map(OrderClientId::as_str).collect::<Vec<_>>().join(", ")
}

impl AccountSession {
    /// The bridge of the CURRENT adapter (`learning` is that adapter's cell) announced `ExecLink{up:true}`:
    /// its connection has learned the venue's open orders (rebound the ones it still lists, replayed the day's
    /// executions). The hold is JUDGED against what the bridge announced ([`settle`]): lifted when every ledger
    /// order client id is accounted for, and otherwise by tier (a demo session lifts with the rest named and forgotten, a
    /// live session stays held). A bridge whose adapter has been replaced since is not the current one and
    /// releases nothing. If the learning FAILED the bridge never announces, and the hold stays: the fallback.
    pub(super) fn bridge_learned(&self, learning: &Arc<BridgeLearning>) {
        let mut inner = lock(&self.inner);
        let current = inner.adapter.as_ref().is_some_and(|a| Arc::ptr_eq(&a.learning, learning));
        if !current || inner.held.is_none() {
            return;
        }
        let still = settle(&mut inner, self.account.venue, learning, &self.shared.order_sessions);
        drop(inner);
        if still.is_none() {
            tracing::warn!(
                venue = %self.account.venue,
                "TRADE-LINK: RELEASED: the rebuilt bridge reported it has learned the venue's open orders; the \
                 session takes order verbs again"
            );
        }
    }
}

/// The refusal a HELD session refuses every order verb with. Its first sentence names the state, the second
/// is the sentence the operator acts on.
fn held_refusal(venue: Venue, count: String, order_client_ids: String) -> RefusalGatewayhubTrade {
    RefusalGatewayhubTrade::SessionHeld {
        venue,
        count,
        order_client_ids,
        lane: venue.word().to_uppercase(),
    }
}

/// How long a SUPERVISED venue's bridge has, after its adapter is installed, to announce that it learned the
/// venue's open orders before the session is HELD (finding 2 of the third IBKR review: a learning that failed
/// on a first start left no hold, no line and a session that looked Live). Past the bridge's own attempts
/// (three, each bounded at 30 s, with waits of 2 s and 5 s between them), so a bridge that is merely slow is
/// not held. A bridge that announces late releases the hold when it does.
pub(super) const LEARN_BUDGET: Duration = Duration::from_secs(120);

/// The slice the learning watch sleeps in, so a retire or a stop is heard promptly.
const WATCH_SLICE: Duration = Duration::from_millis(50);

/// The refusal a session held because its bridge never learned the venue refuses every order verb with, `secs` whole
/// seconds after the bridge started.
fn unlearned_refusal(venue: Venue, secs: u64) -> RefusalGatewayhubTrade {
    RefusalGatewayhubTrade::SessionUnlearned { venue, secs, lane: venue.word().to_uppercase() }
}

impl AccountSession {
    /// Watch the bridge of the adapter just installed (`learning` is its cell): when it has not announced that it
    /// learned the venue within the hub's learning budget the session is HELD with [`unlearned_refusal`], loudly,
    /// so a failed learning is a state the tradehub sees (every order verb answered with that refusal) and not
    /// only an error line. The bridge announcing later lifts the hold (`bridge_learned`). The thread ends as
    /// soon as the bridge announces, the adapter is replaced or torn down, or the session or daemon stops.
    pub(super) fn watch_learning(self: &Arc<Self>, learning: Arc<BridgeLearning>) {
        let budget = Duration::from_millis(self.shared.learn_budget_ms.load(Ordering::SeqCst));
        let session = Arc::clone(self);
        let spawned = std::thread::Builder::new().name("gw-trade-learn".into()).spawn(move || {
            let started = Instant::now();
            loop {
                if learning.is_learned()
                    || session.retired.load(Ordering::SeqCst)
                    || session.hub_stopping()
                {
                    return;
                }
                let current = lock(&session.inner)
                    .adapter
                    .as_ref()
                    .is_some_and(|a| Arc::ptr_eq(&a.learning, &learning));
                if !current {
                    return;
                }
                let waited = started.elapsed();
                if waited >= budget {
                    break;
                }
                std::thread::sleep((budget - waited).min(WATCH_SLICE));
            }
            let mut inner = lock(&session.inner);
            let current =
                inner.adapter.as_ref().is_some_and(|a| Arc::ptr_eq(&a.learning, &learning));
            if !current || learning.is_learned() {
                return;
            }
            let refusal = unlearned_refusal(session.account.venue, started.elapsed().as_secs());
            let words = refusal.to_string();
            if inner.held.is_none() {
                inner.held_order_client_ids.clear();
                inner.held_overflowed = false;
                inner.held = Some(refusal);
            }
            drop(inner);
            tracing::error!(venue = %session.account.venue, "TRADE-LINK: HELD: {words}");
        });
        if let Err(e) = spawned {
            tracing::error!(
                venue = %self.account.venue,
                error = %e,
                "TRADE-LINK: could not start the learning watch; a bridge that never learns the venue is not surfaced"
            );
        }
    }
}

#[cfg(test)]
mod tests;
