//! `feeds` — the ONE owner of venue market-data clients in this process
//! (decision record 0092, one venue client per process).
//!
//! Three holders want venue data here: the recorder, the live market-data hub and (wave 2 of
//! `vike-gatewayhub`) the STRATEGY LANE that serves the tradehub's prices. Each gets a
//! [`DataClientBrokerHandle`] — an ordinary [`DataClient`] — and the broker refcounts the REAL subscription
//! behind it per `(venue, symbol, lane)`, so a key two holders want is subscribed once.
//!
//! FEATURE-FREE, like `crate::market_data`: nothing here names a bridge, so the whole contract runs on the
//! default build in the roster lane. Only the venue table ([`venues`]) is gated, and only its
//! arms.
//!
//! # The rules this file exists for
//!
//! 1. **`begin_shutdown` raises EVERY flag a client owns** (`vike_data::DataClientRegistry::
//!    raise_stops`). A holder's `begin_shutdown` therefore reaches the real client only when that
//!    holder is the sole holder of every live key on it; the client is then DRAINING and every
//!    `acquire` is refused as TRANSIENT until the drain ends, because a new holder would otherwise
//!    share a subscription whose flag is already raised.
//! 2. **The recorder's filter bit is published BEFORE the real subscribe**, so a venue that emits
//!    inside `subscribe_*` cannot lose the first rows — the membership-before-subscribe rule of
//!    `crates/vike-recorder/src/runtime.rs`, one layer down.
//! 3. **Sharing is DECLARED per venue** ([`DataClientBrokerSharing`]). A venue whose `unsubscribe` disturbs
//!    co-tenants (polymarket's shards resubscribe their remaining tokens) gets one client per
//!    holder, each built with that holder's own sink.
//! 4. **A key's DELIVERY CLASS is the strongest need of its holders** (`vike_data::delivery`). On a
//!    `Shared` venue ONE real subscription serves both planes, and what a lagging reader may lose
//!    differs: a chart tolerates a superseded depth snapshot, a recorded `kind=depth` series does
//!    not. So a holder's join and release recompute the class (`Slot::needed`) and the broker
//!    calls `DataClient::set_delivery` on the EXISTING subscription when it changes — the recorder
//!    can join a depth key the hub already holds without any new `subscribe_*`, which is exactly the
//!    case a per-subscribe parameter would miss. A key nobody needs stronger than its lane default
//!    never sees a call. A `PerHolder` venue's client is the holder's own, so the same rule gives
//!    it the holder's class.
//! 5. **A subscription its client reports dead is dropped and asked for again**
//!    (`DataClient::is_dead`). The broker refcounts ONE real subscription behind several virtual
//!    ids, so without the question it would see `slot.real` set and never re-ask for a key whose
//!    client gave up on it; the holders' ids keep pointing at the slot, which re-subscribes at the
//!    next `acquire` (the recorder's tick is the retry).
//! 6. **The strategy lane is the THIRD holder and its keys are its own** ([`DataClientBrokerHolder::Strategy`]). It draws on
//!    no market data cap (`crate::market_data::MARKET_DATA_MAX_KEYS_PER_VENUE` is the market-data plane's, and a maker must not be
//!    refused because GUI windows used the venue's cap: `crate::strat::limits` states the lane's own),
//!    it is the one holder that may subscribe BARS (a bar interval is a [`DataLane::Bars`] lane — the
//!    recorder and market data still get `Unsupported` for it, unchanged), and it never disturbs the others: a
//!    strategy-only unsubscribe leaves a key market data or the recorder holds exactly as it was, and its
//!    frames reach it only through the explicit key set `routing::DataClientSinkRouting` keeps for it, as the
//!    recorder's reach it through `rec_keys`.
//! 7. **A venue with a STREAM CEILING counts every holder's streams together**
//!    (`vike_gatewayhub_client::credentialed_limits`, decision 0193 verdict 6). A real tick-lane
//!    subscription that would open one stream more than the venue's row allows is refused with the
//!    number and the cap mark, whoever asks; a bar lane is REST and is not counted, a join of a key
//!    another holder already holds opens nothing and is never refused, and a venue with no row has no
//!    ceiling.
//! 8. **A strategy that joins a QUIET key only the recorder holds is given a FRESH stream**, on a venue
//!    whose first price belongs to a new stream ([`first_price_comes_with_a_new_stream`], a column of
//!    `vike_gatewayhub_client::credentialed_limits::ROWS`: for one,
//!    OANDA's on-connect snapshot and the bridge's first-price read). The strategy lane is the first holder of the
//!    key and the recorder the only other, and no quote reached the recorder for [`QUIET_AFTER_MS`] (twenty
//!    seconds; `routing::DataClientSinkRouting::rec_quote_quiet`): the key's real subscription is released and asked
//!    for again BEFORE the ceiling is counted, so the swap never holds a stream more than the key had, and
//!    the joiner gets what a first holder always got. A key with recent quotes is joined with no venue
//!    traffic at all, and a quote of the strategy's own path writes nothing for any of this. On a closed
//!    market the fresh stream has no price to give either; the join is then no worse than before.
//! 9. **The market-data hub only ATTACHES to a credentialed venue's key** (decision 0193, verdict 8). It
//!    joins a live stream an operator-owned holder holds (the strategy lane, the recorder, or its own
//!    hold of a resident row: [`FeedBroker::pin_market_data_key`]) and never asks the client for anything, so an
//!    Observe subscription opens no client, causes no login and adds no venue subscription. Its hold is
//!    no ownership: with the last owner gone the stream closes under it, it is told a gap, and it reads
//!    the stream again when an owner reopens the key. Rules four and eight do not count it either, so
//!    a window never changes what a strategy or the recorder gets.
#[cfg(feature = "record")]
use std::collections::BTreeSet;
use std::collections::HashMap;
#[cfg(feature = "record")]
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use vike_data::DataClientBuilder;
use vike_data::delivery::{DataClientSinkDelivery, lane_delivery, stronger};
use vike_data::{DataClient, DataClientError, DataClientSink, DataClientSubscriptionId};
use vike_gatewayhub_client::credentialed_limits::{
    first_price_comes_with_a_new_stream, stream_limits_for,
};
use vike_marketdata::Symbol;
use vike_marketdata::interval::BarInterval;
use vike_model::{
    DataLane, FeedKey, InstrumentKey, StreamLabel, StreamWord, Venue, VenueNetwork, now_ms,
};
use vike_utility::mutex::lock;

pub(crate) mod routing;
pub mod venues;

/// How long a quote key only the recorder holds may go without a quote before a strategy that joins it is
/// given a fresh stream instead (rule eight): twenty seconds, in milliseconds. A bounce is not cheap: the
/// bridge's own measurement on the CI box is that about two new `/pricing/stream` opens in three hang for the
/// ten-second head wait and are retried three seconds later (`crates/bridges/oanda/src/feed/bar/seed.rs`'s
/// module doc), so a pair that ticks every few seconds would be bounced and then wait thirteen seconds or
/// more for a price it was about to get. A major in session quotes several times a second, so a key quiet
/// for twenty seconds is a quiet pair or a closed market, where the open stream has no price for the joiner
/// and a new one has the venue's on-connect snapshot.
pub(crate) const QUIET_AFTER_MS: i64 = 20_000;

/// Which plane holds a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DataClientBrokerHolder {
    /// The live market-data hub (`crate::market_data`).
    MarketData,
    /// The recording plane (`crate::recorder`).
    Rec,
    /// The strategy lane (`crate::strat`): the tradehub's prices. Its keys are counted by the lane's own
    /// limits and never against the market-data plane's.
    Strategy,
}

impl DataClientBrokerHolder {
    /// How many holders there are (the length of a slot's `held` array).
    const COUNT: usize = 3;

    const fn index(self) -> usize {
        match self {
            DataClientBrokerHolder::MarketData => 0,
            DataClientBrokerHolder::Rec => 1,
            DataClientBrokerHolder::Strategy => 2,
        }
    }
}

/// The recorder-filter bit of one tick lane — the four `DataClient` verbs the broker carries, named
/// by the shared [`StreamLabel`] vocabulary (this module's own `Lane` enum was identical to it and
/// is gone). A bar interval is no `StreamLabel` at all, so the bars [`DataClientBrokerHolder::Strategy`] subscribes are
/// [`DataLane::Bars`] and take no bit here. Exhaustive over `StreamLabel`: a new label fails to
/// compile HERE until the broker decides whether it carries it and which bit it takes.
pub(crate) const fn lane_bit(lane: StreamLabel) -> u8 {
    match lane {
        StreamLabel::Quotes => 1,
        StreamLabel::Trades => 2,
        StreamLabel::Book => 4,
        StreamLabel::Depth => 8,
    }
}

/// How a venue's client is shared between the holders.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DataClientBrokerSharing {
    /// One real client, one real subscription per key, events routed by `routing::DataClientSinkRouting`.
    Shared,
    /// One real client PER HOLDER, built with that holder's own sink.
    PerHolder,
}

struct Slot {
    real: Option<DataClientSubscriptionId>,
    held: [u32; DataClientBrokerHolder::COUNT],
    /// How many of the strategy lane's holds on this key asked for the lossless class (a depth lane a
    /// strategy wants snapshots of: `DataClientBrokerHandle::set_delivery`). The recorder's need is its `held`
    /// count; this is the same need stated by a strategy.
    strategy_lossless: u32,
    /// The delivery class the client runs this key at: the lane's default until a holder needs more
    /// (rule 4). Meaningless for a bar lane, which has no class to change.
    class: DataClientSinkDelivery,
}

impl Slot {
    fn fresh(lane: &DataLane) -> Self {
        Slot {
            real: None,
            held: [0; DataClientBrokerHolder::COUNT],
            strategy_lossless: 0,
            class: lane
                .label()
                .map_or(DataClientSinkDelivery::Conflatable, |l| lane_delivery(l, false)),
        }
    }

    /// Whether a holder whose hold keeps a stream open holds this key (rule nine).
    fn owned(&self) -> bool {
        self.held[DataClientBrokerHolder::Rec.index()] > 0
            || self.held[DataClientBrokerHolder::Strategy.index()] > 0
    }

    /// The class the holders of this slot need: the strongest over the holders that hold it, each at
    /// its own need ([`lane_delivery`]), never below the lane's default. The recorder holding a depth
    /// key makes it lossless, and so does a strategy that asked for snapshots; with only the
    /// market-data hub left it falls back to conflatable.
    fn needed(&self, lane: StreamLabel) -> DataClientSinkDelivery {
        let lossless_need =
            self.held[DataClientBrokerHolder::Rec.index()] > 0 || self.strategy_lossless > 0;
        let mut class = lane_delivery(lane, false);
        if lossless_need {
            class = stronger(class, lane_delivery(lane, true));
        }
        class
    }
}

struct VenueState {
    client: Box<dyn DataClient + Send>,
    slots: HashMap<(String, DataLane), Slot>,
    /// A virtual id to what it stands for: the holder, the symbol, the lane, and whether THIS hold
    /// asked for the lossless class (only a strategy hold ever does besides the recorder's own).
    virt: HashMap<DataClientSubscriptionId, (DataClientBrokerHolder, String, DataLane, bool)>,
    draining: bool,
}

/// A client's route, typed once per handle (`venues::route_of_label`): the venue and its network, and the holder for
/// a `PerHolder` client (`None`: the one shared client).
type ClientKey = ((Venue, VenueNetwork), Option<DataClientBrokerHolder>);

pub struct FeedBroker {
    builder: DataClientBuilder,
    sharing: fn(&str) -> DataClientBrokerSharing,
    clients: Mutex<HashMap<ClientKey, Arc<Mutex<VenueState>>>>,
    routing: Arc<routing::DataClientSinkRouting>,
    next_virtual: AtomicU64,
    joined_live_book: AtomicU64,
    /// The recorder's own sink, beside its holder's sink above: what the strategy lane's trade-count bars cut a
    /// trade series on (`vike_store::RecorderSink::follow_trades`). Set once by `crate::recorder::record`.
    #[cfg(feature = "record")]
    trade_recorder: OnceLock<Arc<vike_store::RecorderSink>>,
}

impl std::fmt::Debug for FeedBroker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FeedBroker").finish_non_exhaustive()
    }
}

fn subscribe_real(
    client: &mut (dyn DataClient + Send),
    symbol: &str,
    lane: &DataLane,
) -> Result<DataClientSubscriptionId, DataClientError> {
    match lane {
        DataLane::Tick(StreamLabel::Quotes) => client.subscribe_quotes(Symbol::new(symbol)),
        DataLane::Tick(StreamLabel::Trades) => client.subscribe_trades(Symbol::new(symbol)),
        DataLane::Tick(StreamLabel::Book) => client.subscribe_book(Symbol::new(symbol)),
        DataLane::Tick(StreamLabel::Depth) => client.subscribe_depth(Symbol::new(symbol)),
        DataLane::Bars(interval) => client.subscribe_bars(Symbol::new(symbol), *interval),
    }
}

impl FeedBroker {
    pub fn new(
        builder: DataClientBuilder,
        sharing: fn(&str) -> DataClientBrokerSharing,
    ) -> Arc<Self> {
        Arc::new(FeedBroker {
            builder,
            sharing,
            clients: Mutex::new(HashMap::new()),
            routing: Arc::new(routing::DataClientSinkRouting::default()),
            next_virtual: AtomicU64::new(1),
            joined_live_book: AtomicU64::new(0),
            #[cfg(feature = "record")]
            trade_recorder: OnceLock::new(),
        })
    }

    /// Attach a holder's sink. Once per holder; a second call is ignored.
    pub fn attach_sink(&self, holder: DataClientBrokerHolder, sink: Arc<dyn DataClientSink>) {
        self.routing.attach(holder, sink);
    }

    /// Attach what builds the strategy lane's sink for a client on a non-main network (`routing`'s
    /// `DataClientSinkRouting::sink_of`). Once; a second call is ignored.
    pub(crate) fn attach_strategy_on(&self, on: Box<routing::StrategySinkOnNetwork>) {
        self.routing.attach_strategy_on(on);
    }

    /// Attach the market-data plane's per-lane key counts, so a `Shared` client's depth snapshot is handed to
    /// market data only while it holds a depth key (`routing.rs`'s module doc). Once; a second call is ignored.
    #[cfg(feature = "datafusion-serve")]
    pub(crate) fn attach_market_data_lanes(
        &self,
        lanes: Arc<crate::market_data::sink::MarketDataLaneKeys>,
    ) {
        self.routing.attach_market_data_lanes(lanes);
    }

    /// Attach the recorder's own sink, the one its holder's sink delivers into. Once; a second call is ignored.
    #[cfg(feature = "record")]
    pub fn attach_trade_recorder(&self, sink: Arc<vike_store::RecorderSink>) {
        let _ = self.trade_recorder.set(sink);
    }

    /// The recorder's sink, when one runs.
    #[cfg(feature = "record")]
    pub(crate) fn trade_recorder(&self) -> Option<Arc<vike_store::RecorderSink>> {
        self.trade_recorder.get().cloned()
    }

    /// Whether the recorder records `key`'s trades now (its main network's): it holds the key's trades lane and is
    /// not withheld it. The strategy lane's trade-count bars fold those rows and no others.
    #[cfg(feature = "record")]
    pub(crate) fn records_trades(&self, key: InstrumentKey) -> bool {
        let feed = FeedKey { instrument: key, network: VenueNetwork::Mainnet };
        self.routing.rec_records(feed, StreamLabel::Trades)
    }

    /// Whether an operator-owned holder holds this tick key right now (rule nine): what the market-data
    /// hub asks before it takes a credentialed key. Takes no venue lock.
    pub fn operator_holds(&self, venue: &str, symbol: &str, label: StreamLabel) -> bool {
        self.routing.operator_holds(venue, symbol, label)
    }

    /// The operator named this key in `config.datahub_live_resident`: market data's hold of it is the operator's
    /// own, so it may open the stream (rule nine). Called for a row the hub admitted, before the hub's
    /// threads start.
    pub fn pin_market_data_key(&self, venue: &str, symbol: &str, label: StreamLabel) {
        self.routing.pin_market_data(venue, symbol, label);
    }

    /// Whether market data may only attach to this key: a credentialed venue's, and no resident row's.
    fn market_data_attaches_only(&self, venue: &str, symbol: &str, lane: &DataLane) -> bool {
        vike_gatewayhub_client::credentialed_limits::CREDENTIALED_VENUES.contains(&venue)
            && !lane.label().is_some_and(|l| self.routing.market_data_pinned(venue, symbol, l))
    }

    /// Rule nine: market data joins a live stream an owner holds, or is refused. It asks the client nothing but
    /// whether the stream is dead, and it builds no client: `existing`, never `state`, because a
    /// credentialed client is a login.
    fn attach_market_data(
        &self,
        route: (Venue, VenueNetwork),
        venue: &str,
        symbol: &str,
        lane: &DataLane,
    ) -> Result<DataClientSubscriptionId, DataClientError> {
        let not_held = || {
            DataClientError::Subscribe(format!(
                "{venue}: `{symbol}` ({lane}) is held by no strategy, recorder or resident row, and \
                 the market-data plane only attaches to a key one of them holds"
            ).into())
        };
        let (vs, _) =
            self.existing(DataClientBrokerHolder::MarketData, route, venue).ok_or_else(not_held)?;
        let mut guard = lock(&vs);
        let VenueState { client, slots, virt, draining } = &mut *guard;
        let k = (symbol.to_string(), *lane);
        let slot = slots.get_mut(&k).ok_or_else(not_held)?;
        if *draining || !slot.owned() || slot.real.is_none_or(|id| client.is_dead(id)) {
            return Err(not_held());
        }
        slot.held[DataClientBrokerHolder::MarketData.index()] += 1;
        let vid = DataClientSubscriptionId(self.next_virtual.fetch_add(1, Ordering::Relaxed));
        virt.insert(vid, (DataClientBrokerHolder::MarketData, symbol.to_string(), *lane, false));
        if let Some(label) = lane.label() {
            self.routing.restate_delay_to_market_data(venue, symbol, label);
        }
        Ok(vid)
    }

    /// `holder`'s view of the client `venue` names: a venue, or a venue and its network (`hyperliquid@testnet`,
    /// `venues::client_label`). The name is typed here, once for the handle's life (`venues::route_of_label`); a name
    /// no venue is refuses every subscribe.
    pub fn handle(
        self: &Arc<Self>,
        holder: DataClientBrokerHolder,
        venue: &str,
    ) -> DataClientBrokerHandle {
        DataClientBrokerHandle {
            broker: Arc::clone(self),
            venue: venue.to_string(),
            route: venues::route_of_label(venue),
            holder,
            mine: Vec::new(),
            floors: HashMap::new(),
        }
    }

    /// Live REAL subscriptions across every client — the status line, and the tests' witness.
    pub fn real_subscriptions(&self) -> usize {
        lock(&self.clients)
            .values()
            .map(|v| lock(v).slots.values().filter(|s| s.real.is_some()).count())
            .sum()
    }

    /// The symbols the STRATEGY LANE holds on `venue` in tick lane `lane` right now: the key set
    /// `routing::DataClientSinkRouting` admits the lane's frames by. The recorder's "held by strategies"
    /// resolver reads it (`crate::recording`), so a strategy's quote key is recorded without the
    /// operator naming it. Only `DataClientBrokerHolder::Strategy` publishes into it, so the recorder's own hold of a key
    /// never makes the key look strategy-held.
    #[cfg(feature = "record")]
    pub(crate) fn strategy_held(&self, venue: &str, lane: StreamLabel) -> BTreeSet<String> {
        self.routing.strategy_symbols(venue, lane)
    }

    /// How many times the recorder joined a LIVE `Book` key — rows before the venue's next
    /// snapshot anchor are deltas with no anchor. Zero by construction under the shipped
    /// [`DataClientBrokerSharing`] table (no `Shared` venue has a book lane); a guard, not a feature.
    pub fn joined_live_book(&self) -> u64 {
        self.joined_live_book.load(Ordering::Relaxed)
    }

    /// Phase one of the PROCESS teardown: raise every client's flags, join nothing. Every client
    /// is left DRAINING — the process is going down and nothing may subscribe again.
    pub fn begin_shutdown_all(&self) {
        for v in lock(&self.clients).values() {
            let mut st = lock(v);
            st.draining = true;
            st.client.begin_shutdown();
        }
    }

    /// The client `holder` holds `route` through: the one shared client, or the holder's own. ⚠ A client on a
    /// network other than the venue's main one is NEVER shared, whatever the sharing table says: the routing sink
    /// carries the main network's frames alone (`routing.rs`' module doc), and the recorder and market data hold no
    /// test network's key. `venue` is the client's broker name, the word the sharing table is asked.
    fn client_key(
        &self,
        holder: DataClientBrokerHolder,
        route: (Venue, VenueNetwork),
        venue: &str,
    ) -> ClientKey {
        let shared = route.1 == VenueNetwork::Mainnet
            && (self.sharing)(venue) == DataClientBrokerSharing::Shared;
        (route, (!shared).then_some(holder))
    }

    fn existing(
        &self,
        holder: DataClientBrokerHolder,
        route: (Venue, VenueNetwork),
        venue: &str,
    ) -> Option<(Arc<Mutex<VenueState>>, bool)> {
        let key = self.client_key(holder, route, venue);
        let shared = key.1.is_none();
        lock(&self.clients).get(&key).map(|v| (Arc::clone(v), shared))
    }

    fn state(
        &self,
        holder: DataClientBrokerHolder,
        route: (Venue, VenueNetwork),
        venue: &str,
    ) -> Result<(Arc<Mutex<VenueState>>, bool), DataClientError> {
        let key = self.client_key(holder, route, venue);
        let shared = key.1.is_none();
        let mut map = lock(&self.clients);
        if let Some(v) = map.get(&key) {
            return Ok((Arc::clone(v), shared));
        }
        let sink: Arc<dyn DataClientSink> = if shared {
            Arc::clone(&self.routing) as Arc<dyn DataClientSink>
        } else {
            self.routing.sink_of(holder, route.1).ok_or_else(|| {
                DataClientError::Subscribe(
                    format!("{venue}: no {holder:?} sink is attached").into(),
                )
            })?
        };
        let client =
            (self.builder)(venue, sink).map_err(|why| DataClientError::Subscribe(why.into()))?;
        let st = Arc::new(Mutex::new(VenueState {
            client,
            slots: HashMap::new(),
            virt: HashMap::new(),
            draining: false,
        }));
        map.insert(key, Arc::clone(&st));
        Ok((st, shared))
    }

    /// Publish (`on`) or withdraw the routing filter of the holder that has one for `lane`: the
    /// recorder's tick-lane bit, the strategy lane's key set. market data has none.
    fn set_filter(&self, holder: DataClientBrokerHolder, key: FeedKey, lane: &DataLane, on: bool) {
        match holder {
            DataClientBrokerHolder::Rec => {
                if let Some(label) = lane.label() {
                    self.routing.set_rec(key, label, on);
                }
            }
            DataClientBrokerHolder::Strategy => self.routing.set_strategy(key, lane, on),
            DataClientBrokerHolder::MarketData => {}
        }
    }

    /// `acquire`'s ask of `symbol` on `route` by the holder that admitted it. Its symbol is interned here, AFTER the
    /// holder's own admission (its caps, its rows): a peer-named text interned before it would be kept for good.
    fn acquire(
        &self,
        holder: DataClientBrokerHolder,
        route: (Venue, VenueNetwork),
        venue: &str,
        symbol: &str,
        lane: &DataLane,
        lossless: bool,
    ) -> Result<DataClientSubscriptionId, DataClientError> {
        if holder == DataClientBrokerHolder::MarketData
            && self.market_data_attaches_only(venue, symbol, lane)
        {
            return self.attach_market_data(route, venue, symbol, lane);
        }
        let feed = FeedKey { instrument: InstrumentKey::new(route.0, symbol), network: route.1 };
        let (vs, shared) = self.state(holder, route, venue)?;
        let mut guard = lock(&vs);
        let VenueState { client, slots, virt, draining } = &mut *guard;
        if *draining {
            return Err(DataClientError::Subscribe(format!(
                "{venue}: the client is draining (a holder began its shutdown) — retried next pass"
            ).into()));
        }
        let k = (symbol.to_string(), *lane);
        let label = lane.label();
        let first_for_holder = slots.get(&k).is_none_or(|s| s.held[holder.index()] == 0);
        let default =
            label.map_or(DataClientSinkDelivery::Conflatable, |l| lane_delivery(l, false));
        // Rule 5: a real subscription its client reports dead is dropped and asked for afresh, by
        // whoever asks next; the other holders' ids keep pointing at the slot, which now re-subscribes.
        if let Some(id) = slots.get(&k).and_then(|s| s.real)
            && client.is_dead(id)
        {
            tracing::warn!(
                venue,
                symbol,
                lane = %lane,
                "feed broker: the venue client reports a held subscription dead — dropping it and \
                 subscribing afresh"
            );
            client.unsubscribe(id);
            if let Some(s) = slots.get_mut(&k) {
                s.real = None;
                s.class = default;
            }
        }
        // Rule 8: the first strategy holder of a quote key only the recorder holds, on a venue whose first price
        // comes with a NEW stream, finds the key quiet: release the open stream and ask for it afresh below, so
        // the joiner gets the on-connect snapshot and the first-price read. The slot is freed here, before the
        // ceiling is counted, so the swap never needs a stream more than the key already had. The class is
        // reset as rule 5 does: the client forgets a key's class with its subscription.
        let mut swapped = false;
        if holder == DataClientBrokerHolder::Strategy
            && first_for_holder
            && *lane == DataLane::Tick(StreamLabel::Quotes)
            && first_price_comes_with_a_new_stream(venue)
            // Not market data's hold, on purpose (rule nine): an attached window must not cost the joiner its price.
            && slots.get(&k).is_some_and(|s| s.real.is_some() && s.held[DataClientBrokerHolder::Rec.index()] > 0)
            && self.routing.rec_quote_quiet(feed, now_ms(), QUIET_AFTER_MS)
            && let Some(slot) = slots.get_mut(&k)
            && let Some(old) = slot.real.take()
        {
            tracing::info!(
                venue,
                symbol,
                "feed broker: a strategy joined a quote key only the recorder holds and no quote came for a \
                 while - releasing the open stream and asking for it afresh, so the joiner gets the venue's \
                 first price"
            );
            client.unsubscribe(old);
            slot.class = default;
            swapped = true;
        }
        let live = slots.get(&k).is_some_and(|s| s.real.is_some());
        // Rule 7: the stream ceiling, checked before anything is published so a refusal has nothing to
        // undo. A key that is already live opens no stream and is never refused here.
        if !live
            && matches!(lane, DataLane::Tick(_))
            && let Some(limits) = stream_limits_for(venue)
        {
            let open = slots
                .iter()
                .filter(|((_, l), s)| matches!(l, DataLane::Tick(_)) && s.real.is_some())
                .count();
            if open >= limits.max_streams {
                return Err(DataClientError::Cap(
                    format!(
                        "{venue}: {open} streams are already open and the ceiling for all holders \
                     together is {cap}: `{symbol}` ({lane}) was not subscribed - stop a \
                     strategy or a recorded symbol that holds a stream and try again (the ceiling \
                     is built into this release: `credentialed_limits`)",
                        cap = limits.max_streams,
                    )
                    .into(),
                ));
            }
        }
        // The filter a holder's frames are admitted through is published BEFORE the real subscribe
        // (rule 2), for the holders that have one and only on a shared client: a PerHolder client
        // delivers into the holder's own sink and needs none.
        let filtered = shared && holder != DataClientBrokerHolder::MarketData && first_for_holder;
        if filtered {
            self.set_filter(holder, feed, lane, true);
        }
        // Rule 4: the class this subscription must run at once this holder joins. The client is
        // told only when it differs from what the client already runs (the lane's default for a
        // fresh key), so a key nobody needs stronger sees no call at all. A bar lane has no class.
        let mut class = default;
        if let Some(label) = label {
            let own = lane_delivery(label, holder == DataClientBrokerHolder::Rec || lossless);
            let (running, needed) = match slots.get(&k) {
                Some(s) => (s.class, stronger(s.needed(label), own)),
                None => (default, stronger(default, own)),
            };
            class = running;
            if needed != running {
                match client.set_delivery(symbol, label, needed) {
                    Ok(()) => class = needed,
                    // Declined (an older daemon, a client with no class to change): the key runs at what
                    // it ran at before this change, as every key did before the class existed.
                    Err(DataClientError::Unsupported(why)) => tracing::warn!(
                        venue,
                        symbol,
                        lane = %lane,
                        why,
                        "feed broker: the venue client declined a delivery class — the key keeps its \
                         previous one"
                    ),
                    Err(e) => {
                        if filtered {
                            self.set_filter(holder, feed, lane, false);
                        }
                        return Err(e);
                    }
                }
            }
        }
        if !live {
            let mut started = subscribe_real(client.as_mut(), symbol, lane);
            // A swap released the recorder's stream: a fresh subscribe that fails (a link that is down, the
            // gatewayhub's transient refusal behind a slow join) would leave the recorder holding a key with
            // no stream until the strategy retries. ONE more ask carries the common case; a second failure is
            // the joiner's refusal, not a loop with the venue's mutex held.
            if swapped && let Err(first) = &started {
                tracing::warn!(
                    venue,
                    symbol,
                    error = %first,
                    "feed broker: the fresh stream a swap asked for was refused - asking once more, the \
                     recorder still holds the key"
                );
                started = subscribe_real(client.as_mut(), symbol, lane);
            }
            match started {
                Ok(id) => {
                    let slot = slots.entry(k.clone()).or_insert_with(|| Slot::fresh(lane));
                    slot.real = Some(id);
                    slot.class = class;
                    // Rule nine: a window attached to this key was told a gap when its stream closed.
                    if holder != DataClientBrokerHolder::MarketData
                        && slot.held[DataClientBrokerHolder::MarketData.index()] > 0
                        && self.market_data_attaches_only(venue, symbol, lane)
                    {
                        let live =
                            vike_model::StreamStatus::Live { gap_started_timestamp_ms: None };
                        self.routing.market_data_status(
                            venue,
                            symbol,
                            StreamWord::from(*lane),
                            live,
                        );
                    }
                }
                Err(e) => {
                    if filtered {
                        self.set_filter(holder, feed, lane, false);
                    }
                    if let Some(label) = label
                        && class != default
                    {
                        // Best effort: do not leave the client remembering a class for a key it
                        // never opened.
                        let _ = client.set_delivery(symbol, label, default);
                    }
                    return Err(e);
                }
            }
        } else if let Some(slot) = slots.get_mut(&k) {
            slot.class = class;
            if holder == DataClientBrokerHolder::Rec
                && first_for_holder
                && label == Some(StreamLabel::Book)
            {
                self.joined_live_book.fetch_add(1, Ordering::Relaxed);
                tracing::warn!(
                    venue,
                    symbol,
                    "feed broker: the recorder joined a LIVE book subscription — its first rows are \
                     deltas until the venue's next snapshot anchor"
                );
            }
        }
        let slot = slots.entry(k).or_insert_with(|| Slot::fresh(lane));
        slot.held[holder.index()] += 1;
        let lossless_hold =
            holder == DataClientBrokerHolder::Strategy && lossless && label.is_some();
        if lossless_hold {
            slot.strategy_lossless += 1;
        }
        let vid = DataClientSubscriptionId(self.next_virtual.fetch_add(1, Ordering::Relaxed));
        virt.insert(vid, (holder, symbol.to_string(), *lane, lossless_hold));
        // A resident row's key opens its stream here, and a label said before it was held is owed too.
        if holder == DataClientBrokerHolder::MarketData
            && let Some(label) = label
        {
            self.routing.restate_delay_to_market_data(venue, symbol, label);
        }
        Ok(vid)
    }

    fn release(
        &self,
        holder: DataClientBrokerHolder,
        route: (Venue, VenueNetwork),
        venue: &str,
        vid: DataClientSubscriptionId,
    ) {
        let Some((vs, shared)) = self.existing(holder, route, venue) else { return };
        let mut guard = lock(&vs);
        let VenueState { client, slots, virt, draining } = &mut *guard;
        let Some((h, symbol, lane, lossless_hold)) = virt.remove(&vid) else { return };
        let k = (symbol, lane);
        let Some(slot) = slots.get_mut(&k) else { return };
        slot.held[h.index()] = slot.held[h.index()].saturating_sub(1);
        if lossless_hold {
            slot.strategy_lossless = slot.strategy_lossless.saturating_sub(1);
        }
        if shared && h != DataClientBrokerHolder::MarketData && slot.held[h.index()] == 0 {
            let feed = FeedKey { instrument: InstrumentKey::new(route.0, &k.0), network: route.1 };
            self.set_filter(h, feed, &k.1, false);
            // The strategy lane let a quote key go to the recorder alone: the key was live up to now, so its
            // quote clock starts here (rule eight) and a strategy that is back within the quiet window joins
            // the open stream with no venue traffic.
            if h == DataClientBrokerHolder::Strategy
                && k.1 == DataLane::Tick(StreamLabel::Quotes)
                && slot.held[DataClientBrokerHolder::Rec.index()] > 0
                && first_price_comes_with_a_new_stream(venue)
            {
                self.routing.stamp_rec_quote(feed, now_ms());
            }
        }
        if slot.held.iter().all(|n| *n == 0) {
            if let Some(id) = slot.real.take() {
                client.unsubscribe(id);
            }
            slots.remove(&k);
        } else if slot.real.is_some()
            && !slot.owned()
            && self.market_data_attaches_only(venue, &k.0, &k.1)
        {
            // Rule nine: the last owner left and an attached window holds no stream open.
            if let Some(id) = slot.real.take() {
                client.unsubscribe(id);
            }
            slot.class = Slot::fresh(&k.1).class;
            let gap = vike_model::StreamStatus::GapStart { at_timestamp_ms: now_ms() };
            self.routing.market_data_status(venue, &k.0, StreamWord::from(k.1), gap);
        } else if let Some(label) = k.1.label()
            && slot.real.is_some()
            && !*draining
        {
            // Rule 4, the other direction: the strongest holder left, so the key may relax (the
            // recorder released a depth key the hub still holds: back to conflatable). Not while the
            // client is DRAINING: the process is going down and a class change would only race the stop.
            let needed = slot.needed(label);
            if needed != slot.class {
                match client.set_delivery(&k.0, label, needed) {
                    Ok(()) => slot.class = needed,
                    // A release cannot fail: the key keeps running at the stronger class, which
                    // loses nothing, and the next change retries.
                    Err(e) => tracing::warn!(
                        venue,
                        symbol = k.0.as_str(),
                        lane = label.word(),
                        error = %e,
                        "feed broker: the venue client could not relax a delivery class — the key \
                         keeps the stronger one"
                    ),
                }
            }
        }
        if *draining && !slots.values().any(|s| s.real.is_some()) {
            *draining = false;
        }
    }

    /// A strategy hold's lossless need CHANGED while it is held (`DataClientBrokerHandle::set_delivery` after the
    /// subscribe): move the slot's count and re-run rule 4 in whichever direction it points. A hold
    /// that is not the strategy lane's, or on a bar lane, has no need to state and is left alone.
    fn restate(
        &self,
        holder: DataClientBrokerHolder,
        route: (Venue, VenueNetwork),
        venue: &str,
        vid: DataClientSubscriptionId,
        lossless: bool,
    ) -> Result<(), DataClientError> {
        if holder != DataClientBrokerHolder::Strategy {
            return Ok(());
        }
        let Some((vs, _)) = self.existing(holder, route, venue) else { return Ok(()) };
        let mut guard = lock(&vs);
        let VenueState { client, slots, virt, draining } = &mut *guard;
        let Some(entry) = virt.get_mut(&vid) else { return Ok(()) };
        let (_, symbol, lane, held_lossless) = entry;
        let Some(label) = lane.label() else { return Ok(()) };
        if *held_lossless == lossless {
            return Ok(());
        }
        let k = (symbol.clone(), *lane);
        let Some(slot) = slots.get_mut(&k) else { return Ok(()) };
        *held_lossless = lossless;
        if lossless {
            slot.strategy_lossless += 1;
        } else {
            slot.strategy_lossless = slot.strategy_lossless.saturating_sub(1);
        }
        if slot.real.is_none() || *draining {
            return Ok(());
        }
        let needed = slot.needed(label);
        if needed == slot.class {
            return Ok(());
        }
        match client.set_delivery(symbol, label, needed) {
            Ok(()) => {
                slot.class = needed;
                Ok(())
            }
            // A relax that fails keeps the stronger class, which loses nothing; a raise that fails
            // is the caller's to hear about (it asked for a stronger rule than the key runs at).
            Err(e) if needed < slot.class => {
                tracing::warn!(
                    venue,
                    symbol = symbol.as_str(),
                    lane = label.word(),
                    error = %e,
                    "feed broker: the venue client could not relax a delivery class — the key keeps \
                     the stronger one"
                );
                Ok(())
            }
            Err(e) => Err(e),
        }
    }

    fn begin_shutdown_if_sole(
        &self,
        holder: DataClientBrokerHolder,
        route: (Venue, VenueNetwork),
        venue: &str,
    ) {
        let Some((vs, _)) = self.existing(holder, route, venue) else { return };
        let mut st = lock(&vs);
        let mut live = st.slots.iter().filter(|(_, s)| s.real.is_some()).peekable();
        let any = live.peek().is_some();
        // Rule nine: a window attached to a key does not make its owner less sole.
        if any
            && live.all(|((symbol, lane), s)| {
                s.held.iter().enumerate().all(|(i, held)| {
                    i == holder.index()
                        || *held == 0
                        || (i == DataClientBrokerHolder::MarketData.index()
                            && self.market_data_attaches_only(venue, symbol, lane))
                })
            })
        {
            st.draining = true;
            st.client.begin_shutdown();
        }
    }
}

/// One holder's view of one venue — an ordinary [`DataClient`].
pub struct DataClientBrokerHandle {
    broker: Arc<FeedBroker>,
    /// The broker name the handle was asked for: what the builder, the sharing table and a log line are told.
    venue: String,
    /// `venue` typed once, when the handle was made: the client the handle holds. `None` for a name no venue (or
    /// network) is, whose every subscribe is refused.
    route: Option<(Venue, VenueNetwork)>,
    holder: DataClientBrokerHolder,
    mine: Vec<(DataClientSubscriptionId, String, DataLane)>,
    /// The delivery floors the strategy lane stated by `set_delivery`, per `(symbol, lane)`: read at
    /// the next subscribe on the pair, and re-applied to a hold already taken.
    floors: HashMap<(String, StreamLabel), DataClientSinkDelivery>,
}

impl DataClientBrokerHandle {
    fn take(
        &mut self,
        symbol: &str,
        lane: DataLane,
    ) -> Result<DataClientSubscriptionId, DataClientError> {
        let lossless = lane.label().is_some_and(|label| {
            self.floors
                .get(&(symbol.to_string(), label))
                .is_some_and(|class| *class >= DataClientSinkDelivery::Lossless)
        });
        let Some(route) = self.route else {
            // not-a-refusal: every holder names a venue its own door checked (a served one, a typed route): a bug
            return Err(DataClientError::Subscribe(format!(
                "feed broker: `{}` names no venue (and network) this build knows; nothing was subscribed",
                self.venue
            ).into()));
        };
        let id = self.broker.acquire(self.holder, route, &self.venue, symbol, &lane, lossless)?;
        self.mine.push((id, symbol.to_string(), lane));
        Ok(id)
    }
}

impl DataClient for DataClientBrokerHandle {
    /// Bars are the strategy lane's alone: the market-data hub and the recorder never subscribe a bar
    /// lane through the broker (rule 6), and a handle held by either still says so.
    fn subscribe_bars(
        &mut self,
        symbol: Symbol,
        interval: BarInterval,
    ) -> Result<DataClientSubscriptionId, DataClientError> {
        if self.holder == DataClientBrokerHolder::Strategy {
            self.take(symbol.as_str(), DataLane::Bars(interval))
        } else {
            Err(DataClientError::Unsupported("the feed broker carries tick lanes only"))
        }
    }
    fn subscribe_quotes(
        &mut self,
        symbol: Symbol,
    ) -> Result<DataClientSubscriptionId, DataClientError> {
        self.take(symbol.as_str(), DataLane::Tick(StreamLabel::Quotes))
    }
    fn subscribe_trades(
        &mut self,
        symbol: Symbol,
    ) -> Result<DataClientSubscriptionId, DataClientError> {
        self.take(symbol.as_str(), DataLane::Tick(StreamLabel::Trades))
    }
    fn subscribe_book(
        &mut self,
        symbol: Symbol,
    ) -> Result<DataClientSubscriptionId, DataClientError> {
        self.take(symbol.as_str(), DataLane::Tick(StreamLabel::Book))
    }
    fn subscribe_depth(
        &mut self,
        symbol: Symbol,
    ) -> Result<DataClientSubscriptionId, DataClientError> {
        self.take(symbol.as_str(), DataLane::Tick(StreamLabel::Depth))
    }
    fn unsubscribe(&mut self, id: DataClientSubscriptionId) {
        if let Some(p) = self.mine.iter().position(|(m, ..)| *m == id)
            && let Some(route) = self.route
        {
            self.mine.swap_remove(p);
            self.broker.release(self.holder, route, &self.venue, id);
        }
    }
    /// A STRATEGY handle states its lane's floor (a strategy that wants depth snapshots): the broker
    /// raises the key's class for as long as the hold stands (rule 4), and a floor stated before the
    /// subscribe rides it. Any other holder's class is its own ([`lane_delivery`] for the recorder,
    /// the lane's default for market data), so it declines.
    fn set_delivery(
        &mut self,
        symbol: &str,
        lane: StreamLabel,
        class: DataClientSinkDelivery,
    ) -> Result<(), DataClientError> {
        if self.holder != DataClientBrokerHolder::Strategy {
            return Err(DataClientError::Unsupported(
                "only the strategy lane states a delivery floor through the broker",
            ));
        }
        let key = (symbol.to_string(), lane);
        let lossless = class >= DataClientSinkDelivery::Lossless;
        if lossless {
            self.floors.insert(key, class);
        } else {
            self.floors.remove(&key);
        }
        let held: Vec<DataClientSubscriptionId> = self
            .mine
            .iter()
            .filter(|(_, s, l)| s == symbol && *l == DataLane::Tick(lane))
            .map(|(id, ..)| *id)
            .collect();
        if let Some(route) = self.route {
            for id in held {
                self.broker.restate(self.holder, route, &self.venue, id, lossless)?;
            }
        }
        Ok(())
    }
    /// Rule 1 — see the module doc.
    fn begin_shutdown(&mut self) {
        if let Some(route) = self.route {
            self.broker.begin_shutdown_if_sole(self.holder, route, &self.venue);
        }
    }
    fn shutdown(&mut self) {
        let Some(route) = self.route else { return };
        for (id, ..) in std::mem::take(&mut self.mine) {
            self.broker.release(self.holder, route, &self.venue, id);
        }
    }
}

impl Drop for DataClientBrokerHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}
