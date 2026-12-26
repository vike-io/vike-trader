//! **The price stream for symbols the engine was not mounted on** (any-symbol, decision 0174): ONE data client for
//! every symbol, dialled on the first symbol asked for and not before, and SUPERVISED: a connection that dies is
//! re-dialled and every held symbol subscribed again.
//!
//! The control door prices a foreign symbol before it admits it (an opening order needs a mark: the collar and the
//! exposure caps judge it). [`DataClientBusVenueIbkr`] is the venue half of that price lane for IBKR: the hand of the one
//! market-data engine on the gateway session's data connection, which the engine BORROWS
//! (`vike_bridge_core::data_client::bus::engine::borrowed`'s module doc), served by the gatewayhub as ibkr's
//! credentialed stream (`crates/vike-gatewayhub/src/data/credentialed.rs`'s `build_credentialed`, through
//! [`price_stream`]), the ONE ibkr `DataClient` a box runs. Its connection is one of its two BACKENDS
//! (`DataClientBusSpecBackendIbkr`), opened by `crate::feed`'s `connect_data_client` by the config's backend: the
//! socket's (`crate::feed::socket`'s `DataClientBusSpecBackendIbkrSocket`, `ibapi` on `data_client_id`) or the Client
//! Portal's (`crate::feed::cpapi`'s `DataClientBusSpecBackendIbkrCpapi`), each delivering into the hand's fixed sink,
//! attached to the engine's push; nothing is new at the wire. The engine counts each symbol's holders, mints the
//! caller's ids, caps the symbols at the row's number and refuses every lane but quotes; the outage voice below is the
//! engine's `Down` and `Up`:
//!
//! * **LAZY.** Building it dials nothing and subscribes nothing (the datahub opens the stream when the tradehub
//!   dials its strategy lane at boot, long before any order names a stock). The first `subscribe_quotes` opens the
//!   hand, which dials the client through the gate's data lane (`GatewayGate::dial_data`: it never delays an order-lane
//!   dial, and spends the data lane's own hourly budget as that gate's module doc says), so a box that never admits a
//!   stock holds no connection.
//! * **ONE data client for every symbol, dialled once.** Every later symbol is a `subscribe_quotes` on the same
//!   client, so N symbols are one dial and N subscriptions, never N dials. The connection is the gateway
//!   session's ([`crate::feed::price::session`]): the any-symbol lookup of the same stock JOINS it instead of dialling a
//!   second client under `data_client_id` (error 326). A dial that failed is REMEMBERED for [`REDIAL_AFTER`], the
//!   engine's backoff of this hand (its session row): every ask inside it answers the same sentence without touching
//!   the gateway (the gate's own backoff sits under this one).
//! * **At most the row's symbols** (`crates/vike-gatewayhub-client/src/market_data_limits.rs`'s `IBKR_ROW`, the number
//!   of `vike_execution::MAX_EXTRA_SYMBOLS`, the engine's own cap on admitted symbols): IBKR's market-data line limit is
//!   UNMEASURED, so the client never asks for more lines than the engine could hold.
//! * **QUOTES only.** Bars, trades, book and depth are refused (the row serves no other class); the price lane needs
//!   nothing else.
//! * **Releasing one key disturbs no other** (decision 0193 verdict 3: the reading the datahub's sharing row of ibkr
//!   rests on). `unsubscribe` stops one symbol's stream and touches nothing else: on the socket one pump and its one
//!   `cancelMarketData` (`feed/socket/wire_tests.rs`'s `releasing_one_quote_key_cancels_exactly_its_market_data_request_and_no_other`),
//!   on the Client Portal one stream, and `umd` only with the last stream of its conId. Two keys that are one symbol here
//!   (a key differs only by case) are two holds on its one stream, and the last hold stops it. A second holder in the
//!   datahub reaches none of this: the broker refcounts its key and asks once.
//!
//! What turns a quote into a PRICE is not here: the quotes and the stream's real-time label travel the tube to the
//! tradehub, whose price tap (`crates/vike-tradehub/src/feeds/price_tap.rs`'s `PriceTap::labelled_quotes`) prices
//! from a two-sided quote of any stream the venue has labelled (decision 0140: an order MAY be priced off delayed
//! data, the label is information and never a gate for a price; the one rule on an OPENING order is this crate's exec,
//! `crate::execution::delayed_order`), and records the label with the order. Whether the paper
//! account is entitled to real-time stocks is UNMEASURED (decision 0140 records delayed stocks): on a box without
//! the entitlement every stock is labelled delayed (about 15 minutes old) and is priced as such.
//!
//! # The supervisor: a dead connection is re-dialled (the crate's CLAUDE.md has the one logoff measured)
//!
//! A thread (`ibkr-px-redial`, started with the first dial, joined at the engine's end) looks at the held symbols
//! every second. When the backend's `is_dead` says a stream's connection is gone (IB's daily logoff, a lost link, a
//! closed socket), the policy in `crate::feed::price::redial` decides: the outage is DISCLOSED at once (the engine's
//! `Down`: `GapStart` on the `quotes` lane of every held symbol, once), a dial is made when the gateway can take it
//! (the schedule, the budget it shares with the lookups, the port answering), every held symbol is subscribed again on
//! the new connection, and `Live` (the engine's `Up`) follows when the connection has stood
//! `crate::feed::price::redial`'s `LIVE_AFTER`. The policy module doc has the schedule, the budget argument and the
//! daily logoff. The schedule is this venue's (its gate, its budget, its logoff), so it stays here, speaking to the
//! engine through its push.
//!
//! * **The caller's ids are STABLE.** The engine's ids stay the caller's across every re-subscribe (the client's own
//!   id changes under it), so `unsubscribe` still finds the stream: this client heals itself, and the datahub's broker
//!   must not drop and re-ask a key it is already repairing.
//! * **The dial runs OUTSIDE the lock** the caller's thread takes, so the engine's end waits for a re-dial in flight no
//!   longer than the gate's open deadline, and a `subscribe_quotes` never waits for one.
//! * **`GapStart` is a dead-man window.** The tradehub's link dead-man reads the venue source of a held symbol: a
//!   `GapStart` opens its grace window and `Live` closes it (decision 0038), and ibkr's price-only venue is armed by
//!   the two hub links while it holds an admitted symbol or a live order
//!   (`crates/vike-tradehub/src/venue_arming/deadman.rs`'s `price_only_link_disclosure`). A data outage past the
//!   grace therefore cancels ibkr's resting orders and halts ibkr (decision 0180). The daily logoff opens one every
//!   night, about 100 s long against the default 120 s grace. ⚠ A released key's window is CLOSED (the engine tells a
//!   leaving holder its gap's `Live`): a window nobody closes trips the venue after the grace.
//! * **Not detected:** a stream IB refused (no such contract), a subscription that ended cleanly, and a server link
//!   lost with the socket still up (error 1100 reaches the client's global notice stream, which the data client
//!   does not bind): those stay quiet and their prices age out of the tap (fail-closed), as they did. A quote stream
//!   IB ENDS on a data refusal is the socket pump's own (`feed/socket/quote_retry.rs`'s `run_quotes`: decision 0220's
//!   `GapStart` from the second refusal), said through the engine as the venue said it.

/// The POLICY of the price stream's supervised re-dial (pure, over a clock it is handed): when a dead data
/// connection is dialled again, the backoff, the daily logoff's quiet hint and when the outage is over.
pub(crate) mod redial;
/// The ONE data connection per gateway session that the price stream, the any-symbol lookup and the grid
/// pre-fetch share (error 326 otherwise: IB refuses a second client under an id in use).
#[cfg(feature = "ibkr-socket")]
pub(crate) mod session;

use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use vike_bridge_core::data_client::bus::client::{DataClientBusClient, DataClientBusClientVenue};
use vike_bridge_core::data_client::bus::engine::borrowed::DataClientBusPush;
use vike_bridge_core::data_client::bus::engine::{
    DataClientBusDecoder, DataClientBusDialError, DataClientBusEngine, DataClientBusFrame,
    DataClientBusStream, DataClientBusVenue, DataClientBusWire,
};
use vike_bridge_core::data_client::bus::{
    DataClientBusSink, DataClientBusSpecEvent, DataClientBusSpecKey,
};
use vike_bridge_core::data_client::event::DataClientEvent;
use vike_bridge_core::depth::WebsocketSessionDepthOperation;
use vike_bridge_core::websocket_session::market::WebsocketSessionMarketOptions;
use vike_data::market_data_limits::{MarketDataClass, MarketDataLimits};
use vike_data::{DataClientError, DataClientSink, DataClientSubscriptionId};
use vike_marketdata::L2Book;
use vike_utility::errors::CarriedRefusal;
use vike_venues::venue_timings::VenueTimingsReconnect;

use crate::config::IbkrConfig;
use crate::feed::price::redial::{PROBE_EVERY, PriceRedial, PriceRedialStep};
use crate::feed::{VENUE, connect_data_client, redial_data_client, redial_ready};
use crate::transport::error_codes::IbkrError;

/// How long a failed first dial is remembered, so a burst of orders does not become a burst of dials: the engine's
/// backoff of this hand (its session row, flat).
pub const REDIAL_AFTER: Duration = Duration::from_secs(30);

/// How often the supervisor looks at the held symbols.
const TICK: Duration = Duration::from_secs(1);

/// The route the one borrowed connection names.
const ROUTE: &str = "ibkr://gateway-data";

/// Why the client is being dialled: the first dial of the stream, or the supervisor's re-dial of a connection it had
/// (which spends the re-dial lane's share of the gateway's hourly data budget).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DialKind {
    /// The first dial, made by the first symbol asked for.
    First,
    /// A re-dial after the connection died.
    Redial,
}

/// **One backend's dialled data connection, as [`DataClientBusVenueIbkr`] drives it** (the module doc): the socket's
/// (`crate::feed::socket`'s `DataClientBusSpecBackendIbkrSocket`) or the Client Portal's (`crate::feed::cpapi`'s
/// `DataClientBusSpecBackendIbkrCpapi`), delivering into the hand's fixed sink. Each serves quotes, trades and bars
/// and refuses a book; the row serves quotes alone (owner ruling B-12: the price stream stays quotes-only), so only a
/// quotes key reaches a backend today.
pub(crate) trait DataClientBusSpecBackendIbkr: Send {
    /// Open `key`'s stream. The id names it to [`Self::unwant`] and [`Self::is_dead`]; it is this connection's own
    /// (the caller's stays stable across a re-dial, the module doc).
    fn want(
        &mut self,
        key: &DataClientBusSpecKey,
    ) -> Result<DataClientSubscriptionId, DataClientError>;
    /// Stop the stream `id` names and nothing else. An unknown id is a no-op.
    fn unwant(&mut self, id: DataClientSubscriptionId);
    /// Whether `id`'s stream ended because its CONNECTION is gone: the supervisor re-dials on it. The default `false`
    /// is the Client Portal's, whose pump redials by itself.
    fn is_dead(&self, _id: DataClientSubscriptionId) -> bool {
        false
    }
    /// Stop every stream and give the connection back.
    fn shutdown(&mut self);
}

/// How the source opens its connection over the sink (the production dial is [`DataClientBusVenueIbkr::for_config`];
/// a test passes a scripted one).
pub(crate) type Dial = Box<
    dyn Fn(
            Arc<dyn DataClientSink>,
            DialKind,
        ) -> Result<Box<dyn DataClientBusSpecBackendIbkr>, IbkrError>
        + Send
        + Sync,
>;

/// Whether the gateway can take a re-dial right now: `Ok`, or how long to wait before asking again (its port is
/// closed, a turn is held, the data lane's backoff or budget says no). Asked before every re-dial; spends nothing.
pub type Ready = Box<dyn Fn() -> Result<(), Duration> + Send + Sync>;

/// What the lock guards: the client, the symbols held, and the outage state.
struct Core {
    client: Option<Box<dyn DataClientBusSpecBackendIbkr>>,
    /// Each held stream by its wire name (its symbol upper case), with its key and the id the CURRENT client gave it.
    held: HashMap<String, (DataClientBusSpecKey, DataClientSubscriptionId)>,
    policy: PriceRedial,
    closed: bool,
}

/// What the hand and its supervisor share.
struct Source {
    dial: Dial,
    ready: Ready,
    /// The sink the dialled client delivers into, attached to the engine's push; the supervisor says the connection's
    /// `Down`/`Up` through it.
    relay: Arc<DataClientBusSink>,
    core: Mutex<Core>,
    /// Raised to stop the supervisor, with the condvar that wakes its wait.
    stop: (Mutex<bool>, Condvar),
    driver: Mutex<Option<JoinHandle<()>>>,
    /// Whether the supervisor thread is started (a test drives [`DataClientBusVenueIbkr::supervise`] by hand instead).
    driven: bool,
}

/// **ibkr's price stream as the one engine's borrowed connection** (the module doc). The engine counts the holders of
/// each symbol, mints the ids (stable for the caller across every re-subscribe: the client's own change under them),
/// caps the symbols, refuses every lane but quotes, remembers a failed open and says an outage per held symbol; this
/// hand dials the one data client, re-dials a dead one and subscribes every held symbol again. The client delivers into
/// the hand's fixed sink, attached to the engine's push, so its quotes, labels and statuses meet the engine's rules.
#[derive(Clone)]
pub struct DataClientBusVenueIbkr(Arc<Source>);

/// ibkr's price stream on `row` (the gatewayhub's `IBKR_ROW`): a client of the engine borrowing `config`'s gateway
/// session, writing `sink`. Builds dial nothing (module doc: LAZY).
///
/// # Errors
/// A row the engine does not serve (a table bug), in words.
pub fn price_stream(
    config: IbkrConfig,
    sink: Arc<dyn DataClientSink>,
    row: MarketDataLimits,
) -> Result<DataClientBusClient<DataClientBusVenueIbkr>, String> {
    let engine = DataClientBusEngine::new(DataClientBusVenueIbkr::for_config(config), row)?;
    Ok(DataClientBusClient::new(Arc::new(engine), sink, || {}))
}

/// The engine numbers of the production row (`crates/vike-gatewayhub-client/src/market_data_limits.rs`'s `IBKR_ROW`,
/// which the gatewayhub hands [`price_stream`]), for a test or a live smoke that builds the stream with no gatewayhub
/// (ungated: the smokes' binary takes no `test-support`).
#[must_use]
pub fn standalone_row() -> MarketDataLimits {
    use vike_data::market_data_limits::{MarketDataOwnership, MarketDataSeed, MarketDataSubscribe};
    MarketDataLimits {
        venue: "ibkr",
        ownership: MarketDataOwnership::Borrowed,
        subscribe: MarketDataSubscribe::InPlace,
        streams_per_connection: [None, Some(vike_execution::MAX_EXTRA_SYMBOLS), None, None],
        max_connections: Some(1),
        max_subscriptions: None,
        ceiling: None,
        dial_spacing: Duration::ZERO,
        args_per_op: 1,
        subscribe_pacing: None,
        seed: MarketDataSeed::Snapshot,
        seed_budget_percent: 0,
        reseed_window: Duration::ZERO,
        poll: None,
    }
}

impl DataClientBusVenueIbkr {
    /// A hand that opens its connection with `dial` on the first symbol subscribed and re-dials a dead one when
    /// `ready` allows.
    #[must_use]
    pub(crate) fn new(dial: Dial, ready: Ready) -> Self {
        Self::build(dial, ready, true)
    }

    fn build(dial: Dial, ready: Ready, driven: bool) -> Self {
        let core = Core {
            client: None,
            held: HashMap::new(),
            policy: PriceRedial::default(),
            closed: false,
        };
        Self(Arc::new(Source {
            dial,
            ready,
            relay: Arc::default(),
            core: Mutex::new(core),
            stop: (Mutex::new(false), Condvar::new()),
            driver: Mutex::new(None),
            driven,
        }))
    }

    /// The production hand: the account's data connection by its backend (the socket's or the Client Portal's,
    /// `DataClientBusSpecBackendIbkr`), first dialled through `connect_data_client` and re-dialled through the
    /// re-dial lane, which asks the gateway's readiness first.
    #[must_use]
    pub fn for_config(config: IbkrConfig) -> Self {
        let ready_config = config.clone();
        let dial: Dial = Box::new(move |sink, kind| match kind {
            DialKind::First => connect_data_client(&config, sink),
            DialKind::Redial => redial_data_client(&config, sink),
        });
        Self::new(dial, Box::new(move || redial_ready(&ready_config)))
    }

    fn lock(&self) -> MutexGuard<'_, Core> {
        self.0.core.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Start the supervisor with the first dial (never before: a box that holds nothing runs no thread).
    fn ensure_driver(&self) {
        let mut driver = self.0.driver.lock().unwrap_or_else(PoisonError::into_inner);
        if !self.0.driven || driver.is_some() {
            return;
        }
        let source = self.clone();
        *driver = std::thread::Builder::new()
            .name("ibkr-px-redial".into())
            .spawn(move || source.run())
            .map_err(|e| {
                tracing::warn!(error = %e, "ibkr price stream: could not start its supervisor; a dead data connection will not be re-dialled");
            })
            .ok();
    }

    /// The engine is going: the supervisor stops, the data client is shut down, the supervisor is joined (a re-dial in
    /// flight is waited for no longer than the gate's open deadline), and nothing more reaches the engine.
    fn close(&self) {
        let (stopped, wake) = &self.0.stop;
        *stopped.lock().unwrap_or_else(PoisonError::into_inner) = true;
        wake.notify_all();
        let client = {
            let mut core = self.lock();
            core.closed = true;
            core.held.clear();
            core.client.take()
        };
        if let Some(mut client) = client {
            client.shutdown();
        }
        if let Some(driver) = self.0.driver.lock().unwrap_or_else(PoisonError::into_inner).take() {
            let _ = driver.join();
        }
        self.0.relay.detach();
    }

    /// The supervisor's loop: one [`Self::supervise`] per `TICK` until the stop.
    fn run(&self) {
        let (stopped, wake) = &self.0.stop;
        loop {
            let guard = stopped.lock().unwrap_or_else(PoisonError::into_inner);
            let (guard, _) = wake
                .wait_timeout_while(guard, TICK, |stopped| !*stopped)
                .unwrap_or_else(PoisonError::into_inner);
            if *guard {
                return;
            }
            drop(guard);
            self.supervise(Instant::now(), vike_model::now_ms());
        }
    }

    /// Whether a held symbol's stream says its connection is gone.
    fn any_dead(core: &Core) -> bool {
        core.client
            .as_ref()
            .is_some_and(|client| core.held.values().any(|(_, inner)| client.is_dead(*inner)))
    }

    /// Subscribe every held key on `fresh`, then make it the client and hand back the old one (to be shut down
    /// outside the lock). A key `fresh` refuses fails the whole install: `fresh` is shut down and the old client
    /// stays.
    fn install(
        core: &mut Core,
        mut fresh: Box<dyn DataClientBusSpecBackendIbkr>,
    ) -> Result<Option<Box<dyn DataClientBusSpecBackendIbkr>>, String> {
        let mut ids = Vec::with_capacity(core.held.len());
        for (name, (key, _)) in &core.held {
            match fresh.want(key) {
                Ok(id) => ids.push((name.clone(), id)),
                Err(e) => {
                    fresh.shutdown();
                    let symbol = key.symbol();
                    return Err(format!("{symbol} was refused on the new connection: {e}"));
                }
            }
        }
        for (name, id) in ids {
            if let Some((_, inner)) = core.held.get_mut(&name) {
                *inner = id;
            }
        }
        Ok(core.client.replace(fresh))
    }

    /// One look of the supervisor at `now` (`wall_ms` is the same instant on the wall clock): the policy
    /// (`crate::feed::price::redial`) decides; an outage is disclosed (the engine's `Down` opens one `GapStart` per held
    /// symbol) and a recovery told (`Up`, a `Live` echoing each), and a dial the gateway can take is made OUTSIDE the
    /// lock.
    pub(crate) fn supervise(&self, now: Instant, wall_ms: i64) {
        {
            let mut core = self.lock();
            if core.closed {
                return;
            }
            let dead = Self::any_dead(&core);
            match core.policy.observe(now, wall_ms, dead) {
                PriceRedialStep::Healthy => return,
                PriceRedialStep::Recovered => {
                    self.0.relay.send(DataClientBusSpecEvent::Up);
                    tracing::info!(
                        symbols = core.held.len(),
                        "ibkr price stream: the data connection is back and its quote streams are live again"
                    );
                    return;
                }
                PriceRedialStep::Down { opened, attempt } => {
                    self.0.relay.send(DataClientBusSpecEvent::Down { at_ms: wall_ms });
                    if opened {
                        let left = |at: Instant| at.saturating_duration_since(now).as_secs();
                        tracing::warn!(
                            symbols = core.held.len(),
                            next_dial_in_s = core.policy.next_dial().map_or(0, left),
                            daily_logoff_quiet_s = ?core.policy.quiet_until().map(left),
                            "ibkr price stream: the data connection is DOWN (GapStart disclosed for every held symbol); \
                             it is re-dialled on a spaced schedule and the prices go stale (none yet) meanwhile"
                        );
                    }
                    if !attempt {
                        return;
                    }
                }
            }
        }
        if let Err(wait) = (self.0.ready)() {
            if wait > PROBE_EVERY {
                tracing::warn!(
                    wait_s = wait.as_secs(),
                    "ibkr price stream: the data connection is down and the gate allows no re-dial for another {} s \
                     (its backoff, or the re-dial lane's share of the hourly data budget): the symbols stay down",
                    wait.as_secs()
                );
            }
            self.lock().policy.not_ready(now, wait);
            return;
        }
        let dialled =
            (self.0.dial)(Arc::clone(&self.0.relay) as Arc<dyn DataClientSink>, DialKind::Redial);
        let mut core = self.lock();
        if core.closed {
            drop(core);
            if let Ok(mut fresh) = dialled {
                fresh.shutdown();
            }
            return;
        }
        let outcome = dialled
            .map_err(|why| why.to_string())
            .and_then(|fresh| Self::install(&mut core, fresh));
        match outcome {
            Ok(old) => {
                core.policy.redialled(now);
                tracing::info!(
                    symbols = core.held.len(),
                    down_s = core.policy.down_for(now).as_secs(),
                    "ibkr price stream: re-dialled; every held symbol is subscribed again (live after a short probation)"
                );
                drop(core);
                if let Some(mut old) = old {
                    old.shutdown();
                }
            }
            Err(why) => {
                core.policy.dial_failed(now);
                tracing::warn!(
                    failed_dials = core.policy.failed(),
                    down_s = core.policy.down_for(now).as_secs(),
                    "ibkr price stream: the re-dial failed ({why}); the next one waits its backoff (60 s, 2 and 5 min)"
                );
            }
        }
    }
}

impl DataClientBusVenue for DataClientBusVenueIbkr {
    const VENUE: vike_model::Venue = VENUE;

    /// A quote stream's name is its symbol in the engine's spelling (trimmed, upper case): two keys that differ only by
    /// case are two holds on one stream. The row serves no other class.
    fn wire(&self, stream: &DataClientBusStream) -> Result<DataClientBusWire, CarriedRefusal> {
        let name = stream.symbol().as_str().trim().to_ascii_uppercase();
        Ok(DataClientBusWire { route: ROUTE.to_string(), name })
    }

    // The engine's own connection's five methods: a borrowed row never calls them (the gateway session is the hand's
    // to dial, its requests the hand's, its frames the backend's to read and decode, and no book is served), so each
    // answers inertly.
    fn dial_url(&self, _: &str, _: &[&str]) -> String {
        String::new()
    }

    fn subscribe_frame(&self, _: &[&str], _: u64) -> String {
        String::new()
    }

    fn unsubscribe_frame(&self, _: &[&str], _: u64) -> String {
        String::new()
    }

    fn frame_stream<'f>(&self, _: &'f str) -> DataClientBusFrame<'f> {
        DataClientBusFrame::Unnamed
    }

    fn decode(
        &self,
        _: &DataClientBusStream,
        _: &mut DataClientBusDecoder,
        _: &str,
        _: &mut dyn FnMut(DataClientEvent, u64),
    ) {
    }

    fn fold(&self, _: &str, _: &mut [&mut L2Book]) -> WebsocketSessionDepthOperation {
        WebsocketSessionDepthOperation::Ignored
    }

    /// Only the backoff is read on a borrowed connection: a failed open stands [`REDIAL_AFTER`], flat.
    fn session(&self, _: MarketDataClass, _: &str) -> WebsocketSessionMarketOptions<'static> {
        WebsocketSessionMarketOptions {
            subscribe: None,
            keepalive: None,
            ack_timeout: None,
            idle_threshold: None,
            read_timeout: TICK,
            backoff: VenueTimingsReconnect::new(
                REDIAL_AFTER,
                REDIAL_AFTER,
                "ibkr's price stream: a failed first dial stands 30 s, so a burst of orders is no burst of dials",
            ),
            connect_timeout: None,
            notice: None,
        }
    }

    /// The first stream ever held dials the one data client (LAZY, the module doc) and starts the supervisor.
    fn borrow_open(&self, push: DataClientBusPush) -> Result<(), DataClientBusDialError> {
        self.0.relay.attach(push.deliver_fn());
        let client =
            (self.0.dial)(Arc::clone(&self.0.relay) as Arc<dyn DataClientSink>, DialKind::First)
                .map_err(|why| DataClientBusDialError::from(why.to_string()))?;
        self.lock().client = Some(client);
        self.ensure_driver();
        Ok(())
    }

    /// A symbol's first holder opens its quote stream on the client; a later holder of it opens nothing.
    fn borrow_subscribe(
        &self,
        stream: &DataClientBusStream,
        name: &str,
        joining: bool,
    ) -> Result<(), DataClientError> {
        if joining {
            return Ok(());
        }
        let key = DataClientBusSpecKey::Quotes(name.to_string());
        let mut core = self.lock();
        let Some(client) = core.client.as_mut() else {
            return Err(DataClientError::Subscribe("ibkr: no market-data connection".into()));
        };
        let inner = client.want(&key).map_err(|e| {
            let symbol = stream.symbol();
            DataClientError::Subscribe(
                format!("ibkr: the quote stream of {} was refused: {e}", symbol.as_str()).into(),
            )
        })?;
        core.held.insert(name.to_string(), (key, inner));
        Ok(())
    }

    /// The symbol's last holder left: its one stream stops (one `cancelMarketData` on the socket, `umd` on the Client
    /// Portal with the last stream of its conId) and nothing else does.
    fn borrow_unsubscribe(&self, _: &DataClientBusStream, name: &str) {
        let mut core = self.lock();
        let Some((_, inner)) = core.held.remove(name) else { return };
        if let Some(client) = core.client.as_mut() {
            client.unwant(inner);
        }
    }

    fn borrow_close(&self) {
        self.close();
    }
}

impl DataClientBusClientVenue for DataClientBusVenueIbkr {
    const DISPLAY: &'static str = "IBKR";
    const MARK_STREAMS_DEFAULT_ON: bool = false;
    /// The price stream serves no bars.
    const SEEDS_BARS: bool = false;
    /// The price stream serves no book.
    const DEPTH_LEVELS: usize = 0;
}

#[cfg(test)]
#[path = "price_tests.rs"]
mod price_tests;
