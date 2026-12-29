//! The HUB and the per-account SESSION.
//!
//! [`AccountSessions`] is the daemon's one trade state: the lane, the numbers, the epoch and the table of
//! [`AccountSession`]s. [`AccountSession`] is one `(venue, account)`: it owns the venue adapter once the
//! client has started it, the event ring, the threads that drive and drain the adapter and the
//! at-most-one [`TradeLeaseHold`] that is attached to it.
//!
//! # A session outlives its connections
//!
//! A link flap, a tradehub restart and a takeover all end a lease, and none of them ends the session.
//! The adapter keeps running (a resting order is never cancelled because a link dropped: owner ruling
//! D6), the ring keeps collecting what the adapter produces, and the next `TradeOpen` of the account is
//! answered with the cursor it needs. What ends a session is exactly four things: the client's final
//! `Detach` (it is done: the adapter is torn down, the live lock released), an ORPHAN timeout (no lease
//! for `orphan_ttl`: a ghost client does not keep a venue session for ever), the daemon's stop, and a
//! supervised venue session lost while its market is closed (`link` module, "Held by the calendar").
//!
//! # The epoch
//!
//! `gateway_epoch` is random per SESSION (minted in [`AccountSession::new`]) and is NOT ordered: it names one
//! ring, one watermark table, one dedup set and one adapter, and all four die with the session, so a
//! session built again after a final `Detach` or an orphan timeout is a NEW epoch even though the daemon
//! process is the same. (A per-process epoch would let a session restart its `seq` at 1 under a cursor
//! `(E, N)` the client still holds: the client's duplicate guard and the core's would drop the new
//! ring's first `N` events, and the empty watermark table would read as "the daemon never received" a
//! Written submit.) Every cursor the ring issues carries it, and a cursor of another epoch is answered
//! as no cursor (`ReplayUnavailable`), never as an old or new one: what it named is gone. A link flap
//! and a takeover keep the session, so they keep the epoch. Two acts rebuild the adapter inside the same
//! session and so swap the ring for a NEW epoch there: the restore of a lost venue link (`link`) and the
//! reconnect on what the store holds now (`AccountSession::reconnect_on_new_credentials`), which a credential
//! verb asks for (decision 0287) and the lease's own holder may ask for (`AccountSession::reconnect_asked`,
//! decision 0314).
//!
//! # Locks
//!
//! Order: the hub's table, then a session's `open_lock`, then its `adapter_lock`, then its `inner`, then
//! a lease's control lock. `inner` is never held across a lane call, a join or a send to another lease.
//! `order_symbols` is a leaf: nothing of the session is locked under it.
//!
//! # Opening
//!
//! `AccountSessions::open` refuses, in this order and with these words: a bad `client_id`; a venue this build
//! carries no adapter for (`FeatureAbsent`); a `paper` tier (a paper account opens no lease); an account
//! whose rows state no tier (the block `account_tier` names) or another tier than the client claims (a label
//! that names no row any more is judged by the `account` row the client names, `TradeOpen.row`, else by the one a
//! session of it recorded: the operator renamed the account while it ran, and the session is then served on that
//! row's keys, `AccountSession::lane_account`);
//! (an account table that cannot be READ is none of these: it is a plain error the client retries, never a
//! `TradeRefused`, which it counts);
//! a full lease table; a lease held by another client (`LeaseHeld`, unless it takes over); a live
//! account another process holds (the lock's own `AddrInUse` text). Every refusal and every open is one
//! `TRADE-OPEN:` line.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Sender, SyncSender};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use vike_boot::live_lock::LiveLock;
use vike_gatewayhub_client::proto::{
    AdapterReply, AdapterStart, SymbolPropertiesWire, TradeDown, TradeOpened,
};
use vike_gatewayhub_client::refusals::RefusalGatewayhubTrade;
use vike_hub_protocol::auth::fresh_nonce;
use vike_model::ArmingBlock;
use vike_model::EventRingCursor;
use vike_model::accounts::account_keys::{AccountLabel, AccountRef};
use vike_model::events::Event;
use vike_model::orders::client_id::OrderIdKey;
use vike_model::{AccountTier, Venue};
use vike_order_sessions::OrderSessions;
use vike_utility::mutex::lock;
use vike_utility::thread::join_within;

mod account;
mod adapter;
mod hub;
mod inbound;
mod link;
mod relays;
mod venue_read;

/// What leads the `TRADE-LINK:` line of a session restart a credential verb asked for (decision 0287).
pub(crate) const RESTART_FOR_NEW_CREDENTIALS: &str = "the account's credentials changed";

/// What leads the `TRADE-LINK:` line of a session restart the lease's holder asked for (decision 0314).
pub(crate) const RESTART_ASKED_BY_THE_LEASE: &str =
    "the account's venue session restart was asked over its lease";

#[cfg(test)]
mod label_tests;
#[cfg(test)]
mod rename_tests;
#[cfg(test)]
mod shutdown_tests;
#[cfg(test)]
mod spelling_tests;

use super::TradeConfig;
use super::dispatch::ExecutionClientDispatchCommand;
use super::lane::{TradeLane, VenueLinkReport};
use super::lease::{TradeLeaseHold, TradeLeaseHoldSeed};
use super::once::OnceMemory;
use super::order_symbol_facts::OrderSymbolFacts;
use super::recon::ReconcileWorker;
use super::ring::{EventRing, EventRingEntry, EventRingResume};
use super::state_dir::StateDir;
use crate::budget::ledger::Budget;

/// The most `SymbolFacts` lookups the daemon runs at once: a venue call each, on a thread of its own so the
/// lease reader and the exec thread never wait on one; a client asking more is answered a reason.
const MAX_SYMBOL_FACTS_INFLIGHT: usize = 4;

/// One of the `MAX_SYMBOL_FACTS_INFLIGHT` lookup slots, given back when it is dropped (a panic included).
struct SymbolPropertiesLookupSlot(Arc<AccountSessionsShared>);

impl Drop for SymbolPropertiesLookupSlot {
    fn drop(&mut self) {
        self.0.facts_inflight.fetch_sub(1, Ordering::SeqCst);
    }
}

/// **Why a node that did not say it books margin modes (`TradeUp::SymbolProperties::modes`, decision 0218) is not
/// answered `facts`, or `None`.** A symbol the venue holds in isolated margin only, or a fully funded spot pair,
/// is answered with `SymbolPropertiesWire::margin_mode`; a node that predates the field would ignore it and book the
/// symbol CROSS, an isolated position modelled as cross being worse than a refusal. So such a node is refused
/// by name, exactly as a node that does not convert is refused a foreign-quoted symbol. A symbol that states no
/// mode (every symbol of every other venue) is never refused here.
pub(crate) fn mode_refusal(
    venue: &str,
    symbol: &str,
    facts: &SymbolPropertiesWire,
    modes: bool,
) -> Option<String> {
    let mode = facts.margin_mode.filter(|_| !modes)?;
    let held = match mode {
        vike_model::MarginMode::Isolated => "in isolated margin only",
        vike_model::MarginMode::Cash => "as a fully funded spot pair",
        vike_model::MarginMode::Cross => return None,
    };
    Some(format!(
        "{venue}: `{symbol}` is held {held}, and the node that asked books every symbol it admits in cross \
         margin (it does not say it books another mode): update the node"
    ))
}

/// The most client ids whose command watermark a session remembers.
const MAX_WATERMARKS: usize = 16;

/// How long a thread join waits before the thread is left to end on its own.
const JOIN_WAIT: Duration = Duration::from_secs(10);

/// How often the reaper looks at the table. The stop is not a tick: it ends the reaper's wait at once.
const REAPER_TICK: Duration = Duration::from_millis(500);

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

// ---- opening ---------------------------------------------------------------------------------------

/// A `TradeOpen`, decoded and handed to the hub by the wire adapter.
pub struct TradeLeaseOpenRequest {
    /// The caller's id for the lease, stable across its reconnects.
    pub client_id: String,
    /// The account the open names (the wire's `venue` and `account`, read at the request's decode).
    pub account: AccountRef,
    /// The tier the caller believes the account runs at.
    pub tier: AccountTier,
    /// The last event the caller folded.
    pub resume: Option<EventRingCursor>,
    /// Take the lease over from its holder.
    pub takeover: bool,
    /// The authenticated key's fingerprint.
    pub key_id: Option<String>,
    /// Forces the connection shut (the adapter's socket).
    pub closer: Arc<dyn Fn() + Send + Sync>,
}

/// An accepted open.
pub struct TradeLeaseOpenAcceptance {
    /// The reply to write.
    pub reply: TradeOpened,
    /// The lease the connection now serves.
    pub lease: Arc<TradeLeaseHold>,
}

/// A refused open: what to answer instead of `TradeOpened`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TradeLeaseOpenRefusal {
    /// A positional `Response::Error` (a malformed or unserved request).
    Error(String),
    /// `Response::LeaseHeld`.
    LeaseHeld {
        /// The holder's key id.
        holder_key_id: String,
        /// When the holder took the lease, epoch ms.
        since_ms: i64,
    },
    /// `Response::TradeRefused`: the account's own state.
    Refused {
        /// Why the account does not run (the wire's `block_word`).
        block: ArmingBlock,
        /// The words.
        text: String,
    },
}

/// `Response::TradeRefused` for `block`, saying `refusal` under its id (the frame has no id slot).
fn refused(block: ArmingBlock, refusal: &RefusalGatewayhubTrade) -> TradeLeaseOpenRefusal {
    TradeLeaseOpenRefusal::Refused { block, text: refusal.rendered() }
}

/// A positional `Response::Error` saying `refusal` under its id: the client asks again, uncounted.
fn positional_error(refusal: &RefusalGatewayhubTrade) -> TradeLeaseOpenRefusal {
    TradeLeaseOpenRefusal::Error(refusal.rendered())
}

/// The served venues as a refusal names them to the operator: their words, comma-separated.
fn words_of(venues: &[Venue]) -> String {
    venues.iter().map(|v| v.word()).collect::<Vec<_>>().join(", ")
}

/// What a session is shared with: the lane, the numbers, the table.
pub(crate) struct AccountSessionsShared {
    pub(crate) lane: Arc<dyn TradeLane>,
    pub(crate) config: TradeConfig,
    pub(crate) budget: Arc<Budget>,
    pub(crate) state: Option<StateDir>,
    pub(crate) token: OnceLock<String>,
    pub(crate) next_lease: AtomicU64,
    pub(crate) leases: AtomicUsize,
    /// `SymbolFacts` lookups running on their own threads (bounded by `MAX_SYMBOL_FACTS_INFLIGHT`).
    pub(crate) facts_inflight: AtomicUsize,
    /// Which operator reads may reach a venue now (`venue_read.rs`).
    pub(crate) venue_reads: Arc<venue_read::VenueReadGate>,
    pub(crate) stopping: AtomicBool,
    /// How long (ms) a supervised bridge has to announce that it learned the venue before the session is held
    /// (`link::LEARN_BUDGET`; `AccountSessions::set_learning_budget`).
    pub(crate) learn_budget_ms: AtomicU64,
    pub(crate) sessions: Mutex<HashMap<AccountRef, Arc<AccountSession>>>,
    /// The daemon's ONE order session table (decision 0317's N5″ amendment): every lease reads its peer's keys into
    /// it and writes its own from it (`crate::server::trade`).
    pub(crate) order_sessions: Arc<OrderSessions>,
}

/// The daemon's trade state. See the module doc.
pub struct AccountSessions {
    shared: Arc<AccountSessionsShared>,
    /// The reaper's stop (dropping the sender wakes it) and its thread.
    reaper: Mutex<Option<(Sender<()>, JoinHandle<()>)>>,
}

impl std::fmt::Debug for AccountSessions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AccountSessions").finish_non_exhaustive()
    }
}

impl Drop for AccountSessions {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// What the `account` row `row` answers NOW, under the label it carries now: the account a label that names no row
/// any more is (the operator renamed it while it ran).
struct RowNow {
    row: i64,
    /// The label the row carries now.
    label: AccountLabel,
    answer: Result<AccountTier, ArmingBlock>,
}

/// [`RowNow`] of `venue`'s row `row` (`TradeLane::row_label`, then `TradeLane::account_tier` of that label), or
/// `None` when no row of `venue` has that id.
fn row_now(lane: &dyn TradeLane, venue: Venue, row: i64) -> Option<RowNow> {
    let label = lane.row_label(venue, row)?;
    let answer = lane.account_tier(AccountRef { venue, label });
    Some(RowNow { row, label, answer })
}

/// The `account` row a session's adapter signs with, and the label lane calls address it by while the operator has
/// it renamed. A LEAF lock: taken alone, never held across a call or while another lock is taken.
#[derive(Debug, Default)]
struct RowFollow {
    /// The row: the caller's `TradeOpen.row`, else `TradeLane::row_of` at the adapter's start.
    id: Option<i64>,
    /// The label the row carries now, while it is not the session's own: [`AccountSession::lane_account`]
    /// addresses the lane by it, so a start reads THIS row's keys. `None` while the session's label names the account.
    renamed: Option<AccountLabel>,
}

/// How a log line or a refusal names `account`: the venue, and the label when there is one.
fn subject(account: AccountRef) -> String {
    match account.label.text() {
        None => account.venue.word().to_string(),
        Some(label) => format!("{} account `{label}`", account.venue),
    }
}

/// Every `REAPER_TICK`, retire what is orphaned, until the hub's stop drops `stop`'s sender: that ends the
/// wait at once (a sleep would hold the stop for the rest of the tick), and no pass runs after it.
fn reaper(shared: &Arc<AccountSessionsShared>, stop: &mpsc::Receiver<()>) {
    while let Err(mpsc::RecvTimeoutError::Timeout) = stop.recv_timeout(REAPER_TICK) {
        let sessions: Vec<Arc<AccountSession>> = lock(&shared.sessions).values().cloned().collect();
        let ttl = shared.config.orphan_ttl;
        for session in sessions {
            let reaped =
                session.retire_if("no client has held the lease for the orphan timeout", |i| {
                    // A session whose adapter the supervisor took down is waiting to bring it back: it
                    // is not an orphan until the orphan timeout says so.
                    (i.adapter.is_none() && i.supervised.is_none())
                        || i.detached_since.is_some_and(|t| t.elapsed() >= ttl)
                });
            if reaped {
                tracing::warn!(
                    venue = %session.account.venue,
                    "TRADE-LINK: an orphaned session was torn down (no client held its lease)"
                );
            }
        }
    }
}

// ---- the session -------------------------------------------------------------------------------------

/// What [`AccountSession::pull`] found at a `seq`.
pub(crate) enum EventRingPull {
    /// The event, with the account spelling and epoch its frame carries.
    Event { entry: EventRingEntry, account: AccountRef, gateway_epoch: u64 },
    /// The ring evicted that `seq`: the oldest held is `floor`.
    Gap { floor: u64 },
    /// Not produced yet.
    Nothing,
}

enum Attach {
    /// The session was retired while the open waited: build a fresh one.
    Retired,
    /// The venue session went down while the open waited (see `link_refuses_open`).
    Down(TradeLeaseOpenRefusal),
    Refused(TradeLeaseOpenRefusal),
}

struct Adapter {
    start: AdapterStart,
    reply: AdapterReply,
    /// When the venue was last asked the account's currency for this adapter (`None`: never, a restored one).
    /// A reply that carries none is asked again at the next start, after
    /// `TradeConfig::account_currency_retry_after` (`retry_account_currency`).
    account_currency_asked: Option<Instant>,
    bound_tier: AccountTier,
    command_tx: SyncSender<ExecutionClientDispatchCommand>,
    reconcile: Option<ReconcileWorker>,
    exec: Option<JoinHandle<()>>,
    /// Set by the dispatch thread when the bridge panicked (see `dispatch::run`), and by the supervisor when
    /// it takes the adapter down for a lost venue link: every command read from then on is answered, not
    /// dispatched.
    dead: Arc<AtomicBool>,
    /// What the bridge said when it disclosed its venue link gone (`ExecLink{up:false}` on its event lane,
    /// caught by the forwarder); `None` while it has said nothing. The supervisor reads it: a bridge that
    /// reports its own death is acted on at once (the IBKR bridge does, W14c B), and the supervisor's own
    /// probes remain the fallback for one that never notices.
    reported: Arc<Mutex<Option<String>>>,
    /// What the bridge said about its LEARNING of the venue: `ExecLink{up:true}` (its connection has learned the
    /// venue's open orders) and the order client ids it announced since it started (`link::BridgeLearning`). A rebuilt
    /// session held for orders it could not manage is released by the first, judged by the second.
    learning: Arc<link::BridgeLearning>,
    /// The venue path the bridge owns and heals itself, when the lane names one (`TradeLane::venue_link`): what
    /// the status verb states of it. Read, never acted on.
    link_report: Option<VenueLinkReport>,
    /// The count its event lane carries of what this session lost unread (`vike_execution::EventSender::lost_unread`),
    /// moved by [`Inner::forget_unread`].
    lost_unread: Arc<AtomicU64>,
    forwarder: Option<JoinHandle<()>>,
    trigger: Option<JoinHandle<()>>,
}

struct Inner {
    tier: AccountTier,
    ring: EventRing,
    /// The first-wins memory in front of `ring` (`once` module): one record per fact. It lives and dies with the
    /// ring's epoch (`link_restore` clears it where it swaps the ring).
    once: OnceMemory,
    route_key: AccountRef,
    watermarks: HashMap<String, u64>,
    lease: Option<Arc<TradeLeaseHold>>,
    adapter: Option<Adapter>,
    live_lock: Option<LiveLock>,
    detached_since: Option<Instant>,
    pending_reconcile: Option<String>,
    commands: u64,
    foreign_ingest_warned: bool,
    /// The state of the supervised venue session (`link` module); `Up` for every venue that has none.
    link: link::VenueLinkSupervisorState,
    /// The start the supervisor replays when it brings a lost adapter back (set while `link` is `Down`).
    parked: Option<AdapterStart>,
    /// The stop flag of the supervisor thread watching this session's venue link, while one runs.
    supervised: Option<Arc<AtomicBool>>,
    /// The orders this SUPERVISED session sent toward its venue and has not seen finish (`link` module): the
    /// daemon's only knowledge of what may rest at the venue across a rebuild of the adapter.
    resting: link::VenueLinkSupervisorResting,
    /// Set when an adapter was rebuilt while `resting` held orders, or its bridge never learned the venue: the
    /// refusal every order verb carries as its `error` from then on (`link` module). It lasts as long as the session.
    held: Option<vike_gatewayhub_client::refusals::RefusalGatewayhubTrade>,
    /// The ledger's orders when the hold was set, by key, in no particular order: what the bridge has to ACCOUNT for
    /// before it is lifted.
    held_order_client_ids: Vec<OrderIdKey>,
    /// The ledger had overflowed when the hold was set (so it cannot be accounted for).
    held_overflowed: bool,
    /// Set by a restore: the ring is a NEW epoch whose first events were pushed by the rebuilt adapter before
    /// any lease attached; the first lease takes them (see `attach`).
    carry: bool,
    /// An adapter was installed in this session before (so the next one REPLACES a bridge: `link::hold_if_blind`).
    had_adapter: bool,
}

impl Inner {
    /// **The client will never read some of the events the ring took**: it reconciles, and what fell out comes back by
    /// the venue's redelivery. The first-wins memory forgets, so that redelivery is a first report, and the adapter's
    /// event lane is told, so the bridge's history replay sends again the fills it had already sent once
    /// (`crates/vike-bridge-core/src/exec_actor.rs`'s `run_loop`, which otherwise sends each replayed fill once).
    fn forget_unread(&mut self) {
        self.once.clear();
        if let Some(adapter) = &self.adapter {
            adapter.lost_unread.fetch_add(1, Ordering::Release);
        }
    }
}

/// One account. See the module doc.
pub struct AccountSession {
    shared: Arc<AccountSessionsShared>,
    /// The account, the session table's key, read once at the request's decode (a label the grammar refuses never
    /// makes a session, so it never borrows the default account's identity): the live lock's name, the same key
    /// `AdapterStart.route_key` carries.
    account: AccountRef,
    open_lock: Mutex<()>,
    adapter_lock: Mutex<()>,
    retired: AtomicBool,
    inner: Mutex<Inner>,
    /// The account's row, and its label while renamed ([`RowFollow`]; a leaf lock).
    row: Mutex<RowFollow>,
    /// What an order asks about its symbol, worked out once per symbol ([`OrderSymbolFacts`]): asked by the lease's
    /// reader and the dispatch thread. A leaf lock: only the kept lists' own locks are taken under it.
    order_symbols: Mutex<OrderSymbolFacts>,
}

impl AccountSession {
    fn attach(
        self: &Arc<Self>,
        req: &TradeLeaseOpenRequest,
    ) -> Result<TradeLeaseOpenAcceptance, Attach> {
        let sh = Arc::clone(&self.shared);
        let _open = lock(&self.open_lock);
        if self.retired.load(Ordering::SeqCst) {
            return Err(Attach::Retired);
        }
        // The supervisor takes `open_lock` to put the session down, so an open that waited behind it sees the
        // state it left.
        if let Some(refusal) = self.link_refuses_open() {
            return Err(Attach::Down(refusal));
        }
        // The previous holder, if any, is dealt with BEFORE this open is answered.
        let old = lock(&self.inner).lease.clone();
        if let Some(old) = old {
            if old.is_ended() {
                old.wait_finished(sh.config.fence_drain);
            } else {
                if old.client_id != req.client_id && !req.takeover {
                    return Err(Attach::Refused(TradeLeaseOpenRefusal::LeaseHeld {
                        holder_key_id: old.key_id.clone(),
                        since_ms: old.since_ms,
                    }));
                }
                if old.client_id != req.client_id {
                    tracing::warn!(
                        old_client = %old.client_id,
                        old_key_id = %old.key_id,
                        by_key_id = req.key_id.as_deref().unwrap_or("-"),
                        "TRADE-LINK: lease taken over; the previous holder is told and fenced"
                    );
                    old.bye(vike_gatewayhub_client::proto::TradeBye::Takeover {
                        by_key_id: req.key_id.clone().unwrap_or_default(),
                    });
                } else {
                    tracing::info!(
                        client = %old.client_id,
                        "TRADE-LINK: the holder reconnected; its previous connection is read to its end first"
                    );
                }
                old.fence();
                if !old.wait_finished(sh.config.fence_drain) {
                    tracing::warn!(
                        client = %old.client_id,
                        "TRADE-LINK: the previous connection did not finish inside the fence; closing it"
                    );
                    old.force_close();
                    old.wait_finished(Duration::from_secs(2));
                }
            }
        }
        // A running adapter runs at ONE tier.
        {
            let inner = lock(&self.inner);
            if inner.adapter.is_some() && inner.tier != req.tier {
                return Err(Attach::Refused(refused(
                    ArmingBlock::AdapterFailed,
                    &RefusalGatewayhubTrade::AdapterAtOtherTier {
                        subject: subject(self.account),
                        running: inner.tier,
                        opened: req.tier,
                    },
                )));
            }
        }
        // The lease table has a bound.
        if sh.leases.load(Ordering::SeqCst) >= sh.config.max_leases
            && lock(&self.inner).lease.is_none()
        {
            return Err(Attach::Refused(positional_error(&RefusalGatewayhubTrade::LeasesFull {
                cap: sh.config.max_leases,
            })));
        }
        // One live process per account.
        let holds_lock = lock(&self.inner).live_lock.is_some();
        let needs_lock = !holds_lock && self.armed_live(req.tier);
        if needs_lock {
            let Some(state) = &sh.state else {
                return Err(Attach::Refused(refused(
                    ArmingBlock::AdapterFailed,
                    &RefusalGatewayhubTrade::LiveLockWithoutStateDirectory,
                )));
            };
            match state.claim_live(self.account) {
                Ok(guard) => lock(&self.inner).live_lock = Some(guard),
                Err(e) => {
                    // A lease refusal, not an account's: the whole live mount is refused (the tradehub
                    // records a `LeaseHeld` into `lease_refusals`; a `TradeRefused` is only this
                    // account's), as the lock's `AddrInUse` did when the tradehub claimed it. The
                    // lock's own sentence rides in the holder field, the one string a `LeaseHeld`
                    // carries; `open_at_row` logs it.
                    return Err(Attach::Refused(TradeLeaseOpenRefusal::LeaseHeld {
                        holder_key_id: format!("the live-account lock: {e}"),
                        since_ms: now_ms(),
                    }));
                }
            }
        }
        let token = sh
            .token
            .get_or_init(|| match sh.state.as_ref().map(StateDir::project_token) {
                Some(Ok(token)) => token,
                Some(Err(why)) => {
                    tracing::warn!("TRADE-OPEN: no project token: {why}");
                    String::new()
                }
                None => String::new(),
            })
            .clone();

        let id = sh.next_lease.fetch_add(1, Ordering::SeqCst);
        let mut inner = lock(&self.inner);
        let last = inner.ring.last_sequence();
        let plan = inner.ring.plan_resume(req.resume.as_ref());
        let (mut next_sequence, gap) = match plan {
            EventRingResume::Fresh => (last + 1, None),
            EventRingResume::Replay { from } => (from, None),
            EventRingResume::Unavailable { floor } => (last + 1, Some(floor)),
        };
        // A client that cannot be replayed what it missed reconciles, and may leave an order UNKNOWN: the
        // venue's own row is what resolves that, so no row may be taken for a repeat of one it never got. A client
        // with no cursor read nothing here, so nothing fell out for it and the bridge's replay is not asked again.
        match plan {
            EventRingResume::Replay { .. } => {}
            EventRingResume::Unavailable { .. } => inner.forget_unread(),
            EventRingResume::Fresh => inner.once.clear(),
        }
        // The first lease after a restore starts at the new ring's first event: what the rebuilt adapter pushed
        // while nobody was attached (a bridge may replay events the moment it connects) is the first lease's,
        // not skipped as "before it attached". The client's duplicate guards drop what its reconcile also finds.
        if std::mem::take(&mut inner.carry)
            && inner.ring.floor() != 0
            && !matches!(plan, EventRingResume::Replay { .. })
        {
            next_sequence = inner.ring.floor();
        }
        let lease = TradeLeaseHold::new(
            Arc::clone(self),
            TradeLeaseHoldSeed {
                id,
                client_id: req.client_id.clone(),
                key_id: req.key_id.clone().unwrap_or_default(),
                since_ms: now_ms(),
                next_sequence,
                live_from: last + 1,
                control_cap: sh.config.control_queue,
                closer: Arc::clone(&req.closer),
            },
        );
        if let Some(floor) = gap {
            lease.send(TradeDown::ReplayUnavailable { floor });
        }
        if let Some(reason) = inner.pending_reconcile.take() {
            lease.send(TradeDown::ReconcileNow { reason });
        }
        let reply = TradeOpened {
            gateway_epoch: inner.ring.gateway_epoch(),
            lease_epoch: id,
            received_through_command_sequence: inner
                .watermarks
                .get(&req.client_id)
                .copied()
                .unwrap_or(0),
            project_token: token,
            heartbeat_ms: u64::try_from(sh.config.heartbeat.as_millis()).unwrap_or(u64::MAX),
            event_ring_floor: Some(inner.ring.floor()),
        };
        let replaced = inner.lease.replace(Arc::clone(&lease)).is_some();
        inner.tier = req.tier;
        inner.detached_since = None;
        drop(inner);
        if !replaced {
            sh.leases.fetch_add(1, Ordering::SeqCst);
        }
        Ok(TradeLeaseOpenAcceptance { reply, lease })
    }

    /// The lease's connection is over: release the hold (unless a newer lease already replaced it).
    pub(crate) fn lease_ended(&self, lease: &TradeLeaseHold) {
        let mut inner = lock(&self.inner);
        if inner.lease.as_ref().is_some_and(|l| l.id == lease.id) {
            inner.lease = None;
            inner.detached_since = Some(Instant::now());
            drop(inner);
            self.shared.leases.fetch_sub(1, Ordering::SeqCst);
            tracing::info!(
                client = %lease.client_id,
                "TRADE-LINK: lease released; the adapter keeps running with no client until one reconnects"
            );
        }
    }
}

/// A fresh random, non-zero `gateway_epoch` for one session (`0` means "none" on the wire).
fn mint_epoch() -> u64 {
    let epoch =
        fresh_nonce()[..8].iter().fold(0u64, |accumulator, b| (accumulator << 8) | u64::from(*b));
    epoch.max(1)
}

/// Whether two adapter starts ask for the same thing (everything but the request id).
fn same_start(a: &AdapterStart, b: &AdapterStart) -> bool {
    let mut a = a.clone();
    a.rid = b.rid;
    a == *b
}

/// [`join_within`], and the words for a thread left running.
fn join_bounded(handle: JoinHandle<()>, max: Duration, name: &str) {
    if join_within(handle, max).is_err() {
        tracing::warn!(
            thread = name,
            "TRADE-LINK: a thread did not end in time; it is left to finish on its own"
        );
    }
}

/// The key of the order `event` names (`None`: it names none, or the empty id).
pub(crate) fn event_key(event: &Event) -> Option<OrderIdKey> {
    event.order_client_id().copied().filter(|key| !key.is_empty())
}
