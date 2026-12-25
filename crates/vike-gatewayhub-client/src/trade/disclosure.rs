//! Link-loss disclosure: what the lease tells the core when the trade link goes down and comes back.
//!
//! The core is transport-agnostic (decision 0091), so a dead link is never an `Err` a strategy sees; it
//! is a FEED STATUS. When the lease is lost the strategies mounted on the account must see
//! `FeedStatus::Disconnected` (they pull their resting quotes), the link dead-man's trade-link latch
//! must open, and on re-establishment `Live` closes it. `Stale` stays inert (the dead-man ignores it).
//! Resting orders are NOT cancelled by the client (owner ruling D6): they sit at the venue and reconcile
//! picks them up after recovery; if the outage outlasts the dead-man's grace on an armed venue, the
//! core trips `CancelAllAndHalt` and those cancels queue NEVER-SENT and flush at reconnect
//! (`crate::trade::ledger`).
//!
//! The seam is [`TradeLinkSignal`]: the link thread calls `link_lost` once per loss (`link_losing` just before
//! the lease reads down) and `link_restored` once per recovery, AFTER the held frames have been flushed. [`TradeLinkSignalCore`] is the production impl: an
//! `Ingest::TradeLink` for the account (the stuck-order watchdog defers while it is down and counts again
//! from link-up) and a `StreamStatus` on the reserved `StreamWord::TradeLink` word per mounted key (the
//! strategies' `Disconnected`/`Live` and the dead-man's trade-link latch).
//!
//! A link back is NOT a reason to reconcile: a resume the ring served lost nothing. A link that may have LOST events
//! (a new gatewayhub epoch, a ring that no longer holds this client's cursor, a seq the stream skipped, a pass the
//! gatewayhub asked for: a bridge's resync, a venue session re-established) calls
//! [`TradeLinkSignal::events_missed`] just before it asks for the account's reconcile pass, and the production impl
//! makes the core's trading status wait for that pass (`vike_execution::TradingStatusFact::EventsMissed`, decision
//! 0305).

use std::sync::{Arc, Mutex, PoisonError};

use vike_execution::{EventSender, Ingest, StreamStatusUpdate, TradeLinkUpdate, TradingStatusFact};
use vike_model::{FeedStatus, InstrumentKey, StreamWord, Venue};

use super::shared::TradeAccount;

/// What the lease link announces about itself.
pub trait TradeLinkSignal: Send + Sync {
    /// The link was lost (`why` is for the log, never a credential). Called once per loss, from the link
    /// thread, as soon as the loss is known.
    fn link_lost(&self, why: &str);
    /// The link is being lost for `why`: called on the link thread just BEFORE the lease reads down (`link_lost`
    /// follows), so a reader that finds the lease down finds what was said about it too. DEFAULT no-op; the
    /// tradehub notes the words for `trade health` here.
    fn link_losing(&self, why: &str) {
        let _ = why;
    }
    /// The link was re-established and the held frames flushed. Called once per recovery.
    fn link_restored(&self);
    /// The gatewayhub's epoch changed across a reconnect (it restarted): every in-memory state it held
    /// for this account is gone. `old` is `None` on the first connection (not called then).
    /// DEFAULT no-op; the tradehub's re-teaching and immediate reconcile (W13) hang here.
    fn epoch_changed(&self, old: u64, new: u64) {
        let _ = (old, new);
    }
    /// The link may have LOST events of the account (a new gatewayhub epoch, a ring that no longer holds this
    /// client's cursor, a seq the stream skipped, a pass the gatewayhub asked for with `ReconcileNow`): called on the
    /// thread that found it, just BEFORE the account's
    /// reconcile pass is asked for (an epoch change's pass is the tradehub's re-teaching's to ask). Never for a resume
    /// the ring served. DEFAULT no-op; the core's trading status waits for that pass here.
    fn events_missed(&self) {}
}

/// A signal that says nothing: for a caller with no mounted strategies (a tool, a smoke).
#[derive(Debug, Default, Clone, Copy)]
pub struct TradeLinkSignalNone;

impl TradeLinkSignal for TradeLinkSignalNone {
    fn link_lost(&self, _why: &str) {}
    fn link_restored(&self) {}
}

/// The `(venue, symbol)` keys the account's strategies are mounted on, shared between the composition
/// root (which adds a key as it mounts one) and the signal (which discloses to each). Typed: the
/// disclosure hands the core its names, never words it would parse.
#[derive(Debug, Clone, Default)]
pub struct TradeLinkMountedKeys(Arc<Mutex<Vec<InstrumentKey>>>);

impl TradeLinkMountedKeys {
    /// An empty set.
    pub fn new() -> Self {
        Self::default()
    }

    /// Add a mounted key (idempotent).
    pub fn add(&self, venue: Venue, symbol: &str) {
        let mut keys = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let key = InstrumentKey::new(venue, symbol);
        if !keys.contains(&key) {
            keys.push(key);
        }
    }

    /// The keys, in the order they were added.
    pub fn snapshot(&self) -> Vec<InstrumentKey> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

/// The production [`TradeLinkSignal`]: one `Ingest::TradeLink` for the account and a `StreamStatus` on the core's
/// lane for each mounted key, stamped with the reserved trade-link word ([`StreamWord::TradeLink`]). Every
/// `Disconnected` is closed by a `Live` with the SAME
/// word, or by process exit.
#[derive(Clone)]
pub struct TradeLinkSignalCore {
    events: EventSender,
    route_key: vike_model::accounts::account_keys::AccountRef,
    keys: TradeLinkMountedKeys,
}

impl std::fmt::Debug for TradeLinkSignalCore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TradeLinkSignalCore")
            .field("route_key", &self.route_key)
            .field("keys", &self.keys)
            .finish()
    }
}

impl TradeLinkSignalCore {
    /// A signal over the core's lane for `account` (its route key and venue name the `ExecLink`);
    /// `keys` is the account's mounted `(venue, symbol)` set, extended as strategies mount.
    pub fn new(events: &EventSender, account: &TradeAccount, keys: TradeLinkMountedKeys) -> Self {
        Self { events: events.clone(), route_key: account.route_key, keys }
    }

    fn execution_link(&self, up: bool) {
        let update = TradeLinkUpdate {
            route_key: self.route_key,
            venue: self.route_key.venue,
            up,
            at_timestamp_ms: vike_model::now_ms(),
        };
        // `CoreGone` = the core has exited = shutting down; there is nobody left to tell.
        let _ = self.events.execution_link(update);
    }

    fn disclose(&self, status: FeedStatus) {
        for InstrumentKey { venue, symbol } in self.keys.snapshot() {
            let update =
                StreamStatusUpdate { venue, symbol, stream: StreamWord::TradeLink, status };
            // `CoreGone` = the core has exited = shutting down; there is nobody left to tell.
            let _ = self.events.ingest.blocking_send(Ingest::StreamStatus(Box::new(update)));
        }
    }
}

impl TradeLinkSignal for TradeLinkSignalCore {
    fn link_lost(&self, why: &str) {
        tracing::warn!(why, "gatewayhub trade link lost: ExecLink down and Disconnected disclosed");
        self.execution_link(false);
        self.disclose(FeedStatus::Disconnected);
    }

    fn link_restored(&self) {
        tracing::info!("gatewayhub trade link restored: ExecLink up and Live disclosed");
        self.execution_link(true);
        self.disclose(FeedStatus::Live);
    }

    fn events_missed(&self) {
        // Stamped before the pass is asked for, on the wall clock the reconcile manager stamps its passes with: the
        // pass asked for begins after it, and one fetched before ends no wait.
        let fact = TradingStatusFact::EventsMissed {
            route_key: self.route_key,
            at_ms: vike_model::now_ms(),
        };
        // `CoreGone` = the core has exited = shutting down; there is nobody left to tell.
        let _ = self.events.trading_status_fact(fact);
    }
}
