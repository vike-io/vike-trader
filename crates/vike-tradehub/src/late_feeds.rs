//! **A price feed the start did not wire joins the RUNNING tradehub** (decision 0314, the owner's «В2 fix now»).
//!
//! The feeds are wired once, at the start (`tradehub_cli/live_runtime.rs`'s `live_runtime_with`). Until this module a
//! feed that missed it (the datahub away, or a NOT NOW refusal of a mounted venue's feed) held that venue's accounts
//! `restart required to start`, and the late arm restarted the WHOLE process when the datahub answered, every
//! strategy with it; and the first `live` Hyperliquid account beside a price-only feed on the TEST network needed one
//! restart too. Now:
//!
//! * [`FeedGuards`] is what the start wired, shared with the account watcher (`crate::account_follow`'s `StartGuards`):
//!   a venue WAITING for its feed refuses a start as `price feeds unavailable`, which the watcher asks again on its
//!   backoff; a venue whose feed a CAP (or another fault only an operator mends) refused stays `restart required to
//!   start`.
//! * [`LateFeeds::service`], on the thread that owns the core's handle (`tradehub_cli`'s main loop, once a poll), asks
//!   the datahub again on a backoff, wires each waiting venue's feed (`crate::feeds::wire_venue_feeds`, the start's own
//!   arm) and the price-only feeds a start with no datahub wired none of (`crate::feeds::wire_price_only_feeds`),
//!   binds their watchers to the door and lets the venue go: its accounts start at the watcher's next try, and a
//!   strategy mounted there hears its bars from then on.
//! * A `live` Hyperliquid start beside a TEST-network price-only feed asks for the main network
//!   ([`FeedGuards::ask_hl_mainnet`]); `service` re-dials that feed (`crate::feeds::redial_hyperliquid_price_feed`: the
//!   same tap, every lane opened again on the new dial) and tells the core (`AccountChange::PriceSource`), so the margin
//!   call and the drawdown latch judge the account on the network its prices come from. A Hyperliquid MOUNT's feed is
//!   not re-dialled under its strategy: such a box keeps the restart, said in the refusal's words.
//!
//! Nothing here stops, restarts or cancels anything: a feed joins, and the accounts follow.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use vike_core::CoreHandle;
use vike_data::DataClientSink;
use vike_model::accounts::account_keys::{AccountLabel, AccountRef};
use vike_model::{AccountTier, VenueNetwork};
use vike_tradehub_core::MountPlacement;
use vike_venues::reconnect::ReconnectBackoff;

use crate::StrategyLanePlan;
use crate::feeds::{FeedRefusalClass, StrategyLaneFactories, StrategyLanesLive};
use crate::venue_backend::gateway::trade_lease_registry::TradeLeaseRegistry;

/// **What the start wired for the price feeds**, shared by the account watcher (which judges a start against it) and
/// [`LateFeeds`] (which wires what the start held back and moves Hyperliquid's price-only feed).
#[derive(Debug, Default)]
pub struct FeedGuards {
    /// The venues whose feed the start held back and [`LateFeeds`] wires when the price path answers.
    waiting: Mutex<HashSet<String>>,
    /// The venues whose feed does not join (a cap or a fault only an operator mends, or a start with no
    /// [`LateFeeds`]): their accounts keep the restart.
    capped: Mutex<HashSet<String>>,
    /// The network Hyperliquid's feed dials (a mount's or the price-only one), `None` when none is wired.
    hl_network: Mutex<Option<VenueNetwork>>,
    /// Hyperliquid's feed is the PRICE-ONLY one (no mount trades it): it can be moved to the main network.
    hl_movable: bool,
    /// A `live` Hyperliquid start asked for the main network; taken by [`LateFeeds::service`].
    hl_mainnet_asked: AtomicBool,
}

impl FeedGuards {
    /// The guards of a start that held back `waiting` (wired later), left `capped` unwired for good, and wired
    /// Hyperliquid on `hl_network` (`hl_movable`: as its price-only feed, which [`LateFeeds`] may move).
    #[must_use]
    pub fn new(
        waiting: HashSet<String>,
        capped: HashSet<String>,
        hl_network: Option<VenueNetwork>,
        hl_movable: bool,
    ) -> Self {
        Self {
            waiting: Mutex::new(waiting),
            capped: Mutex::new(capped),
            hl_network: Mutex::new(hl_network),
            hl_movable,
            hl_mainnet_asked: AtomicBool::new(false),
        }
    }

    /// Whether `venue`'s feed is waiting for the price path (its accounts are asked again on the watcher's backoff).
    pub fn is_waiting(&self, venue: &str) -> bool {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner).contains(venue)
    }

    /// Whether `venue`'s feed was refused for a cause only an operator mends (its accounts keep the restart).
    pub fn is_capped(&self, venue: &str) -> bool {
        self.capped.lock().unwrap_or_else(PoisonError::into_inner).contains(venue)
    }

    /// The network Hyperliquid's feed dials now.
    pub fn hl_network(&self) -> Option<VenueNetwork> {
        *self.hl_network.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether Hyperliquid's feed is the price-only one, which [`LateFeeds`] can move.
    pub fn hl_movable(&self) -> bool {
        self.hl_movable
    }

    /// A `live` Hyperliquid account asks for the main network ([`LateFeeds::service`] moves the feed at its next look).
    pub fn ask_hl_mainnet(&self) {
        self.hl_mainnet_asked.store(true, Ordering::Release);
    }

    /// Whether a `live` start asked for the main network, taking the ask.
    pub(crate) fn take_hl_mainnet_ask(&self) -> bool {
        self.hl_mainnet_asked.swap(false, Ordering::AcqRel)
    }

    fn joined(&self, venue: &str) {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner).remove(venue);
    }

    fn refused(&self, venue: &str) {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner).remove(venue);
        self.capped.lock().unwrap_or_else(PoisonError::into_inner).insert(venue.to_string());
    }

    fn set_hl_network(&self, network: VenueNetwork) {
        *self.hl_network.lock().unwrap_or_else(PoisonError::into_inner) = Some(network);
    }
}

/// One mounted venue whose feed the start held back: what its arm needs to wire it, as the start had it.
pub struct WaitingFeed {
    pub venue: String,
    pub plan: StrategyLanePlan,
    pub configs: Vec<MountPlacement>,
    pub live_venues: HashSet<AccountRef>,
    pub arming: Vec<vike_config::ArmingAccount>,
    pub mount_accounts: Vec<AccountLabel>,
    pub data_only: HashSet<String>,
}

/// The price-only feeds a start with no datahub wired none of: what `wire_price_only_feeds` takes.
pub struct PriceOnlyWait {
    pub admitting: Vec<String>,
    pub mounted: Vec<String>,
    pub hl_network: Option<VenueNetwork>,
}

/// **The feeds that join the running node later** ([module doc](self)), serviced by the thread that owns the core's
/// handle and the teardown's feed list.
pub struct LateFeeds {
    waiting: Vec<WaitingFeed>,
    price_only: Option<PriceOnlyWait>,
    make: Arc<dyn StrategyLaneFactories + Send + Sync>,
    guards: Arc<FeedGuards>,
    facts: Option<Arc<TradeLeaseRegistry>>,
    next_try: Instant,
    ladder: ReconnectBackoff,
    /// The last "still waiting" reason said, so a datahub that stays away is said once, not every poll.
    said: Option<String>,
}

impl LateFeeds {
    /// The late feeds of a start: `waiting` mounted venues, the `price_only` feeds when the start wired none, over the
    /// start's own dial constructor `make`, the `guards` the account watcher reads, and the door's registry `facts`.
    #[must_use]
    pub fn new(
        waiting: Vec<WaitingFeed>,
        price_only: Option<PriceOnlyWait>,
        make: Arc<dyn StrategyLaneFactories + Send + Sync>,
        guards: Arc<FeedGuards>,
        facts: Option<Arc<TradeLeaseRegistry>>,
    ) -> Self {
        Self {
            waiting,
            price_only,
            make,
            guards,
            facts,
            next_try: Instant::now(),
            ladder: crate::late_arm::poll_ladder(),
            said: None,
        }
    }

    /// Whether nothing waits: no feed, and no Hyperliquid move a `live` start may still ask for.
    #[must_use]
    pub fn is_idle(&self) -> bool {
        let hl_may_move =
            self.guards.hl_movable() && self.guards.hl_network() == Some(VenueNetwork::Testnet);
        self.waiting.is_empty() && self.price_only.is_none() && !hl_may_move
    }

    /// **One look**: move Hyperliquid's price-only feed when a `live` start asked, and, when the backoff is due, wire
    /// every waiting feed the datahub answers for. On the thread that owns `handle`; `feeds` is the teardown's list, so
    /// a feed that joins is released with the rest at the stop.
    pub fn service(&mut self, handle: &CoreHandle, feeds: &mut Vec<StrategyLanesLive>) {
        if self.guards.take_hl_mainnet_ask() {
            self.move_hl_to_mainnet(handle, feeds);
        }
        if self.waiting.is_empty() && self.price_only.is_none() {
            return;
        }
        let now = Instant::now();
        if now < self.next_try {
            return;
        }
        let venues: Vec<String> = self.waiting.iter().map(|w| w.venue.clone()).collect();
        if let Some(down) = self.make.datahub_probe(&venues).and_then(|p| p.check()) {
            self.next_try = now + self.ladder.failed();
            let why = down.to_string();
            if self.said.as_deref() != Some(why.as_str()) {
                tracing::info!(
                    venues = %venues.join(", "),
                    "PRICE FEEDS: still waiting for the datahub before the held feeds join this running tradehub: {why}"
                );
                self.said = Some(why);
            }
            return;
        }
        self.wire_waiting(handle, feeds, now);
        self.wire_price_only(handle, feeds);
    }

    fn wire_waiting(
        &mut self,
        handle: &CoreHandle,
        feeds: &mut Vec<StrategyLanesLive>,
        now: Instant,
    ) {
        let wrap = |base: Arc<dyn DataClientSink>| -> Arc<dyn DataClientSink> { base };
        let mut still = Vec::new();
        for w in std::mem::take(&mut self.waiting) {
            let configs: Vec<&MountPlacement> = w.configs.iter().collect();
            let wired = crate::feeds::wire_venue_feeds(
                &w.plan,
                &configs,
                handle,
                &w.live_venues,
                &w.arming,
                &w.mount_accounts,
                &w.data_only,
                &wrap,
                &*self.make,
            );
            match wired {
                Ok(feed) => {
                    if let (Some(facts), Some(watcher)) = (&self.facts, feed.price_watcher()) {
                        facts.bind_prices(HashMap::from([(w.venue.clone(), watcher)]));
                    }
                    feeds.push(feed);
                    self.guards.joined(&w.venue);
                    tracing::warn!(
                        venue = %w.venue,
                        "PRICE FEED JOINED: {}'s price feed is wired in this running tradehub (decision 0314); its \
                         accounts start at the account watcher's next try, with no restart",
                        w.venue
                    );
                }
                Err(refusal) if refusal.class == FeedRefusalClass::NotNow => {
                    tracing::warn!(
                        venue = %w.venue,
                        reason = %refusal.text,
                        "PRICE FEEDS: {}'s price feed was refused NOT NOW; it is asked again",
                        w.venue
                    );
                    still.push(w);
                }
                Err(refusal) => {
                    tracing::error!(
                        venue = %w.venue,
                        reason = %refusal.text,
                        "PRICE FEEDS: {}'s price feed was refused for a cause only an operator mends; it is not \
                         asked again, and its accounts start only with a restart of this tradehub",
                        w.venue
                    );
                    self.guards.refused(&w.venue);
                }
            }
        }
        if !still.is_empty() {
            self.next_try = now + self.ladder.failed();
        }
        self.waiting = still;
    }

    fn wire_price_only(&mut self, handle: &CoreHandle, feeds: &mut Vec<StrategyLanesLive>) {
        let Some(wait) = self.price_only.take() else { return };
        let wrap = |base: Arc<dyn DataClientSink>| -> Arc<dyn DataClientSink> { base };
        let built = crate::feeds::wire_price_only_feeds(
            &wait.admitting,
            &wait.mounted,
            wait.hl_network,
            handle,
            &wrap,
            &*self.make,
        );
        if let Some(facts) = &self.facts {
            facts.bind_prices(built.watchers);
        }
        if let Some(network) = built.hl_network {
            self.guards.set_hl_network(network);
        }
        let joined = built.feeds.len();
        feeds.extend(built.feeds);
        tracing::warn!(
            feeds = joined,
            "PRICE FEEDS: the price-only feeds joined this running tradehub (decision 0314)"
        );
    }

    /// **Hyperliquid's price-only feed, moved to the main network** for a `live` account that asked: re-dialled with every
    /// lane it holds (`crate::feeds::redial_hyperliquid_price_feed`), then the core told, then the guard. A feed that is
    /// already on the main network, or none, moves nothing.
    fn move_hl_to_mainnet(&mut self, handle: &CoreHandle, feeds: &[StrategyLanesLive]) {
        if !self.guards.hl_movable() || self.guards.hl_network() != Some(VenueNetwork::Testnet) {
            return;
        }
        let Some(feed) = feeds.iter().find(|f| matches!(f, StrategyLanesLive::Hyperliquid(_)))
        else {
            return;
        };
        if let Err(why) = crate::feeds::redial_hyperliquid_price_feed(
            feed,
            VenueNetwork::Mainnet,
            handle,
            &*self.make,
        ) {
            tracing::error!(
                "PRICE FEEDS: Hyperliquid's price-only feed could not move to the main network ({why}); it stays on \
                 the test network, and the `live` account that asked is asked again on the watcher's backoff"
            );
            return;
        }
        if handle
            .event_sender()
            .set_price_source(vike_model::Venue::Hyperliquid, AccountTier::Live)
            .is_err()
        {
            return;
        }
        self.guards.set_hl_network(VenueNetwork::Mainnet);
        tracing::warn!(
            "PRICE FEED MOVED: Hyperliquid's price-only feed now dials the MAIN network (decision 0314), for the first \
             `live` Hyperliquid account; a `demo` Hyperliquid account is priced off it from now on, as at a start with a \
             `live` account (mainnet wins)"
        );
    }
}

#[cfg(test)]
#[path = "late_feeds_tests.rs"]
mod late_feeds_tests;
