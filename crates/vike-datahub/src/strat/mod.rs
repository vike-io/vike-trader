//! `strat` - the STRATEGY LANE of the data daemon: the tradehub's price path (decision
//! `docs/decisions/0164-one-daemon-owns-every-venue-connection-vike-gatewayhub.md`, verdict 2, and the
//! tube `docs/decisions/0167-one-live-data-tube-vike-market-stream-on-a-data-plane-tier.md`).
//!
//! # What it is
//!
//! A tradehub dials this daemon under [`vike_hub_protocol::auth::Scope::Trade`] (its own key,
//! `VIKE_DATAHUB_TRADE_KEY`), opens one stream per venue with `Request::StrategyOpen`, and from the reply
//! on speaks the TUBE's frames (`vike_market_stream::wire`): its `Sub`s arrive in-band, each answered
//! `SubscribeOk` / `SubscribeError`, and the venue's `quote` / `trade` / `book` / `seed_bars` ... verbs come back as
//! the same frames a gatewayhub stream carries. It is the gatewayhub's `DataOpen` session on the datahub:
//! the same tube, a different front door, and the same two contracts the tube holds - a sink call on the
//! venue side is lock-and-enqueue and nothing slower, and a loss is a disclosed `Gap`, never a silent hole.
//!
//! # Where it sits
//!
//! * [`StrategyLane`] owns the lane's bookkeeping: the session slots, the lane's own key caps, the venues
//!   it serves and, when the build has a pump, the tick-pump client table.
//! * Each SESSION (`session.rs`) is one tube sender: a `DataClientSinkStream` (the bounded queue), a writer thread
//!   and the reader loop on the connection thread. It subscribes through a
//!   [`crate::feeds::DataClientBrokerHandle`] held as [`crate::feeds::DataClientBrokerHolder::Strategy`], so a key the market-data hub
//!   or the recorder already holds is subscribed ONCE.
//! * [`sink::DataClientSinkStrategyLane`] is the sink the broker delivers into, and fans each frame to the sessions that
//!   hold its key.
//! * [`history::StartHistory`] is the START HISTORY of a strategy (`history.rs`'s module doc is the authority):
//!   the closed bars of the keys the sessions hold on a saved venue are written to the store as they close,
//!   the venue's own seed is compared with the store (one journal line), and, behind
//!   `flags.start_history_from_store`, a bar subscription is preloaded from the store before the venue is
//!   asked. Attached by the composition root; absent, the lane is what it was.
//! * [`funding_record::FundingRateRecorder`] RECORDS each funding settlement the live lane reports for a key a
//!   session holds into the store's `interval=funding` series (`funding_record.rs`'s module doc is the
//!   authority), the series a restarted paper engine catches up from. Attached by the composition root where
//!   the start history is; absent, nothing is recorded.
//! * The LIVE-BAR RECORDER (`flags.record_bars`, on by default: the owner's ruling of 2026-11-17) is a
//!   `vike_store::RecorderSink` handed each closed bar of a key a session holds, after the sessions: a side
//!   copy in the store's recorder lane (`kind=bar/…/source=recorder/…`) that no session reads back.
//!   Attached by the composition root; absent, nothing is recorded and the lane is what it was.
//! * The TRADE-COUNT BARS (`"60t"`, decision 0315; `count_bars.rs`'s module doc is the authority) are the one bar
//!   lane no venue serves: a session's `<n>t` subscription is folded here from exactly the trades this datahub's
//!   recorder takes, seeded from its store, and never stored. Attached by the composition root in a `record` build;
//!   absent (or no recorder running), a count word is refused by name. A session that counts a pair also hears the
//!   pair's TRADES from the fold, each right after the closes it makes, and none from its pump or the broker
//!   (`trade_gate.rs`'s module doc).
//! * The tick PUMP is the one lane that does not go through the broker: it is not a `DataClient` verb
//!   (the tube carries it as `SubscriptionOperation::Ticks`, its book on the symbol's one grid at the gatewayhub, which
//!   shares one pump per symbol across sessions), and so each session builds its own pump client ([`StrategyLaneTicksBuilder`]) delivering straight into the
//!   session's wire sink (through its trade gate).
//!
//! # What it refuses, and what fails closed
//!
//! * **No key, no lane.** The hub is mounted only by a datahub that holds the strategy-lane key
//!   (`datahub_cli`'s `start_strategy_lane`), and the verb is refused on a key-less server whatever is
//!   mounted (`crate::server`'s `strategy_open_verb`). `Welcome` advertises the lane only then.
//! * **A slow tradehub never blocks a venue pump or the market data plane.** The queue is bounded in bytes and
//!   frames; overflow evicts the oldest lossless frame of the pushing key and owes a `Gap`; a session
//!   that keeps lapsing is ended with `Bye(TooSlow)` and the client reconnects and replays. A lapse is a
//!   `Disconnected` for the consumer's dead-man, which is why [`limits`] holds the write timeout and
//!   the heartbeat under the dead-man's grace.
//! * **Its keys are its own.** They draw on [`limits::STRATEGY_LANE_MAX_KEYS_TOTAL`] and
//!   [`limits::STRATEGY_LANE_MAX_KEYS_PER_VENUE`] and never on the market-data plane's caps.
//!
//! The numbers are [`limits`]'; the protocol's own (frame ceilings, symbol guard, heartbeat range) are
//! `vike_datahub_client::proto`'s `SL_*`.

#[cfg(feature = "record")]
pub(crate) mod count_bars;
pub mod funding_record;
pub mod history;
pub mod limits;
mod session;
pub(crate) mod sink;
pub(crate) mod trade_gate;

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use vike_data::DataClientSink;
use vike_datahub_client::proto::Response;
use vike_datahub_client::refusals::RefusalDatahub;
use vike_gatewayhub_client::history::network_venues;
use vike_market_stream::market::DataClientStream;
use vike_market_stream::wire::{StreamBudgetScope, StreamSubscriptionErrorKind};
use vike_model::{Venue, VenueNetwork};

use crate::feeds::{DataClientBrokerHolder, FeedBroker};

use history::StartHistory;
pub use limits::StrategyLaneLimits;
pub(crate) use session::serve;
use sink::{DataClientSinkStrategyLane, DataClientSinkStrategyLaneOn};

/// How the hub obtains one session's tick-pump client: the venue and the session's own wire sink. The
/// production table is `crate::feeds::venues::real_ticks_table`; a test hands one over a fake peer.
pub type StrategyLaneTicksBuilder =
    Box<dyn Fn(&str, Arc<dyn DataClientSink>) -> Result<DataClientStream, String> + Send + Sync>;

/// The lane. Cheap to share (an `Arc`); built once by the composition root.
pub struct StrategyLane {
    broker: Arc<FeedBroker>,
    sink: Arc<DataClientSinkStrategyLane>,
    served: Vec<String>,
    ticks: Option<StrategyLaneTicksBuilder>,
    limits: StrategyLaneLimits,
    sessions: AtomicUsize,
    next_session: AtomicU64,
    keys: Mutex<KeyBook>,
    /// Open sessions per route (the venue and its network, the broker's client): a session's `begin_shutdown`
    /// reaches the shared venue client only when it is the route's SOLE session ([`StrategyLane::sole_on_route`]).
    routes: Mutex<HashMap<(Venue, VenueNetwork), usize>>,
    /// The start-history holder ([`history`]), attached once at startup by a process that has a store to
    /// save into. `None` is the lane exactly as it was: nothing is saved, compared or preloaded.
    history: OnceLock<Arc<StartHistory>>,
    /// The trade-count bars ([`count_bars`]), attached once by a process that records. Unset, a count word is
    /// refused by name.
    #[cfg(feature = "record")]
    count_bars: OnceLock<count_bars::CountBars>,
    /// Each open session's tube by its id, with its venue: where [`StrategyLane::grid_moved`] puts the datahub's grid
    /// push (decision 0337). Held from the session's open reply to its end.
    grid_sinks: Mutex<HashMap<u64, (Venue, vike_market_stream::sink::DataClientSinkStream)>>,
}

impl std::fmt::Debug for StrategyLane {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StrategyLane")
            .field("served", &self.served)
            .field("ticks", &self.ticks.is_some())
            .finish_non_exhaustive()
    }
}

/// The lane's key accounting: how many sessions hold each symbol of each route, so the caps count DISTINCT
/// keys and not subscriptions, and a key held by two sessions is one key. A symbol is its text here: the caps are
/// what ADMITS a key, and a peer-named symbol is interned only once admitted.
#[derive(Default)]
struct KeyBook {
    refs: HashMap<(Venue, VenueNetwork), HashMap<String, usize>>,
    total: usize,
}

impl StrategyLane {
    /// A hub over `broker`, serving `served` venues, with `ticks` as its pump table (`None`: this build
    /// has no pump and refuses the `Ticks` lane by name). Attaches the lane's sink to the broker as
    /// [`DataClientBrokerHolder::Strategy`]; a second hub on the same broker would be ignored by the broker's own rule
    /// (one sink per holder), so a process builds one.
    pub fn new(
        broker: Arc<FeedBroker>,
        served: Vec<String>,
        ticks: Option<StrategyLaneTicksBuilder>,
        limits: StrategyLaneLimits,
    ) -> Arc<Self> {
        let sink = Arc::new(DataClientSinkStrategyLane::default());
        broker.attach_sink(
            DataClientBrokerHolder::Strategy,
            Arc::clone(&sink) as Arc<dyn DataClientSink>,
        );
        // A client on another network is handed the lane's view of that network (`sink::DataClientSinkStrategyLaneOn`).
        let lane = Arc::clone(&sink);
        broker.attach_strategy_on(Box::new(move |network| {
            Arc::new(DataClientSinkStrategyLaneOn { lane: Arc::clone(&lane), network })
                as Arc<dyn DataClientSink>
        }));
        Arc::new(StrategyLane {
            broker,
            sink,
            served,
            ticks,
            limits,
            sessions: AtomicUsize::new(0),
            next_session: AtomicU64::new(1),
            keys: Mutex::new(KeyBook::default()),
            routes: Mutex::new(HashMap::new()),
            history: OnceLock::new(),
            #[cfg(feature = "record")]
            count_bars: OnceLock::new(),
            grid_sinks: Mutex::new(HashMap::new()),
        })
    }

    /// **Tell every open session of `venue` that its kept rows of `symbols` moved** (every symbol when empty) at
    /// `stamp`: one `GridMoved` frame on each such session's tube (decision 0337, the datahub's push, protocol 12),
    /// whatever its network (one kept list per venue). Lock-and-enqueue, so a slow tradehub costs this nothing.
    /// Returns how many sessions were told.
    pub fn grid_moved(&self, venue: Venue, symbols: &[String], stamp: i64) -> usize {
        let sinks = self.grid_sinks.lock().unwrap_or_else(PoisonError::into_inner);
        let mut told = 0;
        for (held, sink) in sinks.values() {
            if *held == venue {
                sink.grid_moved(venue, symbols.to_vec(), stamp);
                told += 1;
            }
        }
        told
    }

    /// Hold session `id`'s tube for the grid push, from its open reply on ([`Self::grid_moved`]).
    fn hold_grid_sink(
        &self,
        id: u64,
        venue: Venue,
        sink: vike_market_stream::sink::DataClientSinkStream,
    ) {
        self.grid_sinks.lock().unwrap_or_else(PoisonError::into_inner).insert(id, (venue, sink));
    }

    /// Session `id` ended: no push reaches it any more.
    fn forget_grid_sink(&self, id: u64) {
        self.grid_sinks.lock().unwrap_or_else(PoisonError::into_inner).remove(&id);
    }

    /// Attach the trade-count bars (once; a second call is ignored): from then on a session's `<n>t` subscription
    /// is folded from the trades this process's recorder takes and seeded from `store` ([`count_bars`]). Mounted
    /// by `datahub_cli/lanes.rs`'s `arm_count_bars`; `trade_retention_days` is that process's `kind=trade`
    /// retention, which refuses every count key by name (decision 0315).
    #[cfg(feature = "record")]
    pub fn attach_count_bars(
        &self,
        store: Arc<vike_store::HistoryStoreDataFusion>,
        trade_retention_days: Option<u32>,
    ) {
        let _ = self.count_bars.set(count_bars::CountBars::new(
            Arc::clone(&self.broker),
            store,
            Arc::clone(&self.sink),
            trade_retention_days,
        ));
    }

    /// Attach the start-history holder (once; a second call is ignored): from then on the lane saves the
    /// closed bars of the keys its sessions hold on a saved venue, compares the venue's seed with the store,
    /// and, if the holder serves, preloads a bar subscription's start history before the venue is asked.
    /// Mounted by `datahub_cli/lanes.rs`'s `arm_start_history`, only in a process that compacts its store.
    pub fn attach_start_history(&self, history: Arc<StartHistory>) {
        self.sink.attach_history(Arc::clone(&history));
        let _ = self.history.set(history);
    }

    /// Attach the funding recorder (once; a second call is ignored): from then on each funding settlement the
    /// live lane reports for a key a session holds is written into the store's funding series. Mounted by
    /// `datahub_cli/lanes.rs`'s `arm_start_history`, where the start history is.
    pub fn attach_funding_recorder(&self, recorder: Arc<funding_record::FundingRateRecorder>) {
        self.sink.attach_funding_recorder(recorder);
    }

    /// Attach the live-bar recorder (once; a second call is ignored): from then on each CLOSED bar of a key a
    /// session holds is handed to `recorder`'s `close_bar` after the sessions, a side copy no session reads
    /// back. Mounted by `datahub_cli/lanes.rs`'s `arm_bar_recorder` (`flags.record_bars`).
    pub fn attach_bar_recorder(&self, recorder: Arc<dyn vike_data::DataClientSink>) {
        self.sink.attach_bar_recorder(recorder);
    }

    /// The attached start-history holder, if any.
    pub(crate) fn history(&self) -> Option<Arc<StartHistory>> {
        self.history.get().cloned()
    }

    /// The venues the lane serves, in advertisement order.
    pub fn served_venues(&self) -> &[String] {
        &self.served
    }

    /// Whether this hub serves the tick pump lane.
    pub fn serves_ticks(&self) -> bool {
        self.ticks.is_some()
    }

    /// The numbers this hub runs with.
    pub fn limits(&self) -> &StrategyLaneLimits {
        &self.limits
    }

    /// How many sessions are open right now.
    pub fn sessions(&self) -> usize {
        self.sessions.load(Ordering::Acquire)
    }

    /// Whether `route` has no other open session than the caller's: the only case in which a session's
    /// `begin_shutdown` may drain the venue client it shares. All strategy sessions are ONE holder to the
    /// broker, which cannot tell them apart, so one session's shutdown (its end, a hot reload) would
    /// refuse the subscribes of another on the same client until real subscriptions dropped to zero.
    pub(crate) fn sole_on_route(&self, route: (Venue, VenueNetwork)) -> bool {
        self.routes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&route)
            .is_none_or(|n| *n <= 1)
    }

    /// Reserve a session slot for `venue` (and `network`), or say why not. The reservation is the
    /// returned guard: it is TAKEN at the door, before the mode switch, so a refusal is a positional
    /// `Response::Error` on a connection that stays usable, and a guard dropped unused frees its slot
    /// (`crate::market_data::MarketDataHub::open_session`'s shape).
    ///
    /// The refusals, the reply the door answers with, in the order a caller can act on them: a venue this build does
    /// not serve (the served list is named), a `network` the venue does not take or this daemon cannot open (each an
    /// `Error`), and a full lane: a CAP, the refusal frame with its id ([`RefusalDatahub::StrategyLaneFull`]), which
    /// a tradehub never restarts on.
    pub fn open_session(
        self: &Arc<Self>,
        venue: &str,
        network: Option<&str>,
    ) -> Result<StrategyLaneGuard, Box<Response>> {
        let typed = Venue::from_word(venue).filter(|_| self.served.iter().any(|v| v == venue));
        let Some(typed) = typed else {
            return Err(Box::new(Response::Error(format!(
                "strategy lane: no stream is served for venue `{venue}` (this datahub's Welcome \
                 advertises strategy_venue= for: [{}]); nothing was opened and this connection is unchanged",
                self.served.join(", ")
            ))));
        };
        let network = check_network(venue, network).map_err(|e| Box::new(Response::Error(e)))?;
        // Typed once, here: the route every key, cap and client of the session is held under.
        let route =
            (typed, network.and_then(VenueNetwork::from_word).unwrap_or(VenueNetwork::Mainnet));
        let cap = self.limits.max_stream_connections;
        let mut held = self.sessions.load(Ordering::Acquire);
        loop {
            if held >= cap {
                return Err(Box::new(Response::Refused(
                    RefusalDatahub::StrategyLaneFull { cap }.into(),
                )));
            }
            match self.sessions.compare_exchange(
                held,
                held + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break,
                Err(now) => held = now,
            }
        }
        let id = self.next_session.fetch_add(1, Ordering::Relaxed);
        *self.routes.lock().unwrap_or_else(PoisonError::into_inner).entry(route).or_insert(0) += 1;
        Ok(StrategyLaneGuard {
            hub: Arc::clone(self),
            id,
            venue: venue.to_string(),
            network: network.map(str::to_string),
            route,
        })
    }

    /// Count `symbol` of `route` against the lane's caps. `Ok` when the key is already held by another
    /// session (it is one key) or there is room; a `Budget` naming the cap that is full otherwise.
    fn reserve_key(
        &self,
        route: (Venue, VenueNetwork),
        symbol: &str,
    ) -> Result<(), StreamSubscriptionErrorKind> {
        let mut book = self.keys.lock().unwrap_or_else(PoisonError::into_inner);
        let held_on_venue = book.refs.get(&route).map_or(0, HashMap::len);
        let already = book.refs.get(&route).and_then(|m| m.get(symbol)).is_some();
        if !already {
            if book.total >= self.limits.max_keys_total {
                return Err(budget(
                    StreamBudgetScope::StrategyKeys,
                    book.total,
                    self.limits.max_keys_total,
                ));
            }
            if held_on_venue >= self.limits.max_keys_per_venue {
                return Err(budget(
                    StreamBudgetScope::StrategyKeysOnVenue,
                    held_on_venue,
                    self.limits.max_keys_per_venue,
                ));
            }
            book.total += 1;
        }
        *book.refs.entry(route).or_default().entry(symbol.to_string()).or_default() += 1;
        Ok(())
    }

    /// Give back one session's hold on `symbol` of `route`.
    fn release_key(&self, route: (Venue, VenueNetwork), symbol: &str) {
        let mut book = self.keys.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(by_symbol) = book.refs.get_mut(&route) else { return };
        let Some(n) = by_symbol.get_mut(symbol) else { return };
        *n -= 1;
        if *n == 0 {
            by_symbol.remove(symbol);
            if by_symbol.is_empty() {
                book.refs.remove(&route);
            }
            book.total -= 1;
        }
    }

    /// Distinct keys held right now (the tests' witness).
    pub fn keys_held(&self) -> usize {
        self.keys.lock().unwrap_or_else(PoisonError::into_inner).total
    }
}

fn budget(scope: StreamBudgetScope, held: usize, cap: usize) -> StreamSubscriptionErrorKind {
    StreamSubscriptionErrorKind::Budget {
        scope,
        held: u32::try_from(held).unwrap_or(u32::MAX),
        cap: u32::try_from(cap).unwrap_or(u32::MAX),
    }
}

/// Whether `network` is one this daemon opens for `venue`, and the network the session is ON when it
/// is not the venue's main one (`None`: the main network, which is what a request naming no network
/// and a request naming `mainnet` both get - ONE client, as before).
///
/// Only Hyperliquid's feed follows the account tier, so it is the only venue that takes a network;
/// any other venue given one is refused rather than ignored (a silently ignored network would put a
/// testnet strategy on a mainnet feed). Hyperliquid's test network is served as its OWN client:
/// the broker keys the strategy lane's clients by the venue and the network (the session's typed route, built
/// under [`crate::feeds::venues::client_label`]'s word), and the gatewayhub is asked for the network on `DataOpen`.
///
/// ⚠ **No network word is the MAIN network, here and at the gatewayhub** (`(_, None)` below;
/// `vike-gatewayhub`'s `build_client`, which has no network parameter and builds the feed's default,
/// `VenueNetwork::Mainnet`). The bridge maps a `demo` AND a `paper` account to the TESTNET
/// (`VenueNetwork::for_tier`), so a caller that builds a Hyperliquid feed for a demo account and forgets to name
/// the network is fed MAINNET prices without a word said: the tradehub names it for every Hyperliquid
/// feed (`vike_tradehub`'s feed-side `strategy_network`), and a new caller must do the same.
fn check_network<'n>(venue: &str, network: Option<&'n str>) -> Result<Option<&'n str>, String> {
    match (network_venues().contains(&venue), network) {
        (_, None) => Ok(None),
        (false, Some(n)) => Err(format!(
            "strategy lane: venue `{venue}` takes no network (asked for `{n}`); only {} \
             has a feed that follows the account tier. Nothing was opened",
            network_venues().join(", ")
        )),
        // EXACT (`from_word`): the word is forwarded as written, and the gatewayhub matches it exactly.
        (true, Some(n)) => match VenueNetwork::from_word(n) {
            Some(VenueNetwork::Mainnet) => Ok(None),
            Some(VenueNetwork::Testnet) => Ok(Some(n)),
            None => Err(format!(
                "strategy lane: unknown network `{n}` for {venue} (the words are \
                 `{}` and `{}`). Nothing was opened",
                VenueNetwork::Mainnet.word(),
                VenueNetwork::Testnet.word()
            )),
        },
    }
}

/// One reserved session slot. Dropping it frees the slot, however the session ended (including a
/// panic): it rides the mode switch into the session and is dropped last.
#[derive(Debug)]
pub struct StrategyLaneGuard {
    hub: Arc<StrategyLane>,
    id: u64,
    venue: String,
    /// The network the session is on when it is not the venue's main one.
    network: Option<String>,
    /// The two typed once, at the door: the route the session's keys, caps and client are held under.
    route: (Venue, VenueNetwork),
}

impl StrategyLaneGuard {
    /// The session's id.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// The venue the session serves.
    pub fn venue(&self) -> &str {
        &self.venue
    }

    /// The network the session is on when it is not the venue's main one.
    pub fn network(&self) -> Option<&str> {
        self.network.as_deref()
    }

    /// The venue and the network the session is on, typed at the door.
    pub fn route(&self) -> (Venue, VenueNetwork) {
        self.route
    }

    /// The word the broker builds this session's client under, and a log line names it by: the venue, and its
    /// network when it is not the main one ([`crate::feeds::venues::client_label`]).
    pub fn label(&self) -> String {
        crate::feeds::venues::client_label(&self.venue, self.network())
    }
}

impl Drop for StrategyLaneGuard {
    fn drop(&mut self) {
        let mut routes = self.hub.routes.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(n) = routes.get_mut(&self.route) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                routes.remove(&self.route);
            }
        }
        drop(routes);
        self.hub.sessions.fetch_sub(1, Ordering::AcqRel);
    }
}

#[cfg(test)]
#[path = "strategy_tests.rs"]
mod strategy_tests;
