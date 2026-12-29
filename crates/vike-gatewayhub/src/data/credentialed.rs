//! The CREDENTIALED stream sessions of the strategy lane (wave 2, W10): alpaca, ctrader, ig and oanda,
//! logged in as the account the strategy trades.
//!
//! Their market data authenticates (an OAuth2 trio, a protobuf socket's two-stage auth, one IG login per
//! client, a Bearer token on a chunked pricing stream), so there is no keyless price stream to fall
//! back to. The tradehub built these feeds in its own process from a `StrategyLanePlan` that carried the
//! resolved config; after the move it carries nothing: the gatewayhub resolves the account, builds the
//! venue client and serves it on the same `DataOpen` session as a keyless one, under the `Write` scope
//! (`cs_venue=`, the datahub's control key). **No credential, label or tier crosses toward the datahub.**
//!
//! **ibkr is the fifth, and a different kind** (any-symbol price lane, decision 0174; the `ibkr` feature
//! builds it, `CredentialedStreamLane::venues` drops it otherwise): nothing is mounted on it, so its stream is
//! the one engine borrowing its connection over `vike_ibkr::feed::price::DataClientBusVenueIbkr`, built with NOTHING dialled and nothing subscribed, quotes only. The
//! first symbol the tradehub's control door asks a price for dials the gateway's one data connection (shared
//! with the any-symbol lookup of that stock) through the gate's data lane.
//!
//! **dukascopy is the sixth, and a different kind again** (any-symbol price lane, decision 0174): nothing is mounted on
//! it and its stream logs in to NOTHING. Its stream is a holder of the process's one dukascopy engine
//! (`vike_dukascopy::feed::process_engine`, a `Borrowed` row of the one market-data engine, decision 0333), which
//! borrows the process's price bus, where the sidecar the TRADE lane started for the armed `demo` account delivers its
//! ticks, so the first symbol the tradehub's control door asks a price for is one `subscribe` command to a sidecar
//! that is already up, and a box with none refuses in words. It reads no account row and spends no credential.
//!
//! **fxcm is the seventh, dukascopy's kind** (the stream's contract is `vike_fxcm::feed`' module doc; the `fxcm`
//! feature advertises it): its stream holds its pairs on the process's one fxcm engine (`vike_fxcm::feed::process_engine`,
//! a `Poll` row), which polls the Offers table of the account's RUNNING reconcile session, and it too logs in to nothing.
//!
//! # What moved, unchanged
//!
//! * **The account** is [`AccountDirectory::data_feed_credentials`] (`crate::data::accounts`).
//! * **The tier** is `Demo` for all four, as the plans had it: each venue's exec arm is demo-pinned, so
//!   the feed and the exec side agree on the environment by construction. ibkr's stream takes the same tier
//!   (the DEFAULT `demo` account's gateway session); dukascopy's and fxcm's read no account row, so they have none.
//! * **The constructors** are the ones the tradehub's `feeds/{alpaca,ctrader,ig,oanda}.rs` arms used to
//!   call; those arms now dial the datahub's strategy lane and build no venue client. oanda's is a thin
//!   session client of the account's ONE market-data engine (`OANDA_ENGINES`, decision 0333), so every
//!   session of the account shares its one pricing stream.
//! * **The refusals** are the credential refusals `crates/vike-tradehub/src/venue_plan.rs` used to make, byte
//!   for byte where they can be: an absent trio REFUSES the open (a feed-less strategy quotes into the void),
//!   and the refusal reaches the tradehub's feed arm through the datahub as the first `subscribe_*`'s error
//!   text, which refuses the mount.
//!
//! # ⚠ Startup semantics, which differ per venue and are PRESERVED
//!
//! * **ctrader's handshake is SYNCHRONOUS**: `data::connect` (the handshake, then the engine's client over it) runs inside [`build_credentialed`],
//!   so a connect or auth failure is the `DataOpen` refusal (the open reply is the handshake's answer) and
//!   the tradehub refuses to start on it, as it did.
//! * alpaca, ig and oanda construct network-free: a wrong secret shows as a reconnect-looping feed in the
//!   log, never an open error.
//! * ctrader's socket REFRESHES an expiring grant and writes the new pair back through the rotation home
//!   (`state_dir`, the project state directory this daemon's boot declared). It is the one writer of the
//!   rotated pair; the exec side's sockets share the grant (`CtraderConfig::to_connection_config`).

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, Weak};

use vike_bridge_core::data_client::bus::client::DataClientBusClient;
use vike_bridge_core::data_client::bus::engine::{DataClientBusEngine, DataClientBusVenue};
use vike_data::{DataClient, DataClientSink};
use vike_gatewayhub_client::credentialed_limits::{CredentialedStreamLogin, stream_login_for};
use vike_gatewayhub_client::market_data_limits::{ALPACA_ROW, IG_ROW, OANDA_ROW};
use vike_model::AccountTier;
use vike_oanda::feed::OandaBus;
use vike_secrets::account_credentials::CredentialFingerprint;
use vike_secrets::account_directory::AccountDirectory;
use vike_secrets::venue_setting::VenueSettings;
use vike_utility::mutex::lock;
use vike_utility::thread::ThreadNoAnswer;

use super::accounts::AccountSource;
use super::session_guard::{CredentialedStreamGuard, CredentialedStreamLimitsOf};
use crate::registry::{RosterLane, owned, roster};

/// The tier the account-backed credentialed streams log in at (alpaca, ctrader, ig and oanda, and ibkr's
/// gateway session; dukascopy's and fxcm's read no account row): the first four's exec arms arm a `demo` account only,
/// and the feed resolves the same one.
const FEED_TIER: AccountTier = AccountTier::Demo;

/// **How long ctrader's synchronous handshake may take inside a `DataOpen`**, and the first link of the
/// refusal-timing chain `tradehub > datahub > gatewayhub`.
///
/// The handshake is up to four sequential replies (application auth, account auth, trader, symbols), each
/// waited for up to `venue_timings::CTRADER`'s 15 s `response_timeout`, so an unbounded handshake runs a
/// minute and more. Every hop above this one waits for the open: the datahub's client for the `DataOpened`
/// reply (`GatewayTimings::lookup_reply`, 15 s) and, above it, the tradehub for the datahub's ack
/// (`StrategyLaneTimings::stream`'s `sub_reply`, 25 s). An open that outlasts the datahub's wait is a bare "reply timed out"
/// there, the gatewayhub's words are lost, and the datahub redials, which starts the handshake again: a
/// livelock that never says why. So the handshake is bounded HERE, below the datahub's wait with margin,
/// and a venue that is slow past it is a refusal in words. A well venue answers each step inside a second.
const CTRADER_HANDSHAKE_BUDGET: std::time::Duration =
    vike_gatewayhub_client::proto::GATEWAY_CREDENTIALED_OPEN_BUDGET;

/// Why a bounded synchronous open produced no answer. Four causes an operator acts on differently: a venue
/// that is slow, a handshake that crashed, a thread the OS would not give, and handshakes still running from
/// earlier opens.
#[derive(Debug, PartialEq, Eq)]
enum NoAnswer {
    /// Nothing within the budget (the handshake keeps running on its thread and is dropped when it ends).
    TimedOut,
    /// The handshake thread ended without an answer: it PANICKED (its hook has reported it).
    Panicked,
    /// The OS refused the thread (the text is the OS's).
    NotStarted(String),
    /// This many earlier handshakes are still running (abandoned after their budget): a new one is refused
    /// until they end, instead of piling threads and concurrent logins on one account.
    TooMany(usize),
}

/// How many abandoned handshakes may still be running before a new open is refused. Each ends within the
/// bridge's own per-step bounds (four steps of 15 s), and the datahub's redial backoff keeps the rate low, so
/// a few is the ordinary worst case and more is a venue that is not answering at all.
const MAX_RUNNING_HANDSHAKES: usize = 4;

/// Handshake threads running now (abandoned ones included), across every credentialed open of the process.
static HANDSHAKES_RUNNING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Run `work` on a thread of its own and wait at most `budget` for its answer. The thread is left to finish
/// when the budget passes (a handshake socket closes when its connection is dropped, which is what happens to the
/// late answer: the channel has no reader left and the value is dropped), and counts against
/// [`MAX_RUNNING_HANDSHAKES`] until it does.
fn bounded<T: Send + 'static>(
    budget: std::time::Duration,
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, NoAnswer> {
    bounded_in(&HANDSHAKES_RUNNING, MAX_RUNNING_HANDSHAKES, budget, work)
}

/// [`bounded`] over a gauge and cap of the caller's (a test's own, so the process-wide count is not shared).
/// The thread and the wait are `vike_utility::thread::bounded`; the gauge, the cap and the four words are this
/// lane's.
fn bounded_in<T: Send + 'static>(
    running: &'static std::sync::atomic::AtomicUsize,
    cap: usize,
    budget: std::time::Duration,
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, NoAnswer> {
    use std::sync::atomic::Ordering;
    /// Gives the thread's place back when it ends, however it ends (a panic unwinds through it).
    struct Place(&'static std::sync::atomic::AtomicUsize);
    impl Drop for Place {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }
    let held = running.fetch_add(1, Ordering::SeqCst);
    if held >= cap {
        running.fetch_sub(1, Ordering::SeqCst);
        return Err(NoAnswer::TooMany(held));
    }
    let place = Place(running);
    let held_for_the_handshake = move || {
        let _place = place;
        work()
    };
    vike_utility::thread::bounded("gw-cred-open", budget, held_for_the_handshake).map_err(|e| {
        match e {
            // The closure (and its `Place`) was dropped by the failed spawn: the place is already given back.
            ThreadNoAnswer::NotStarted(e) => NoAnswer::NotStarted(e.to_string()),
            ThreadNoAnswer::TimedOut => NoAnswer::TimedOut,
            ThreadNoAnswer::Panicked => NoAnswer::Panicked,
        }
    })
}

/// How the lane builds one credentialed venue's client from a directory. A loopback test passes a
/// scripted one; production is [`build_credentialed`] over the lane's rotation home.
pub type CredentialedStreamClientBuilder = Box<
    dyn Fn(
            &str,
            Arc<dyn DataClientSink>,
            &AccountDirectory,
        ) -> Result<Box<dyn DataClient + Send>, String>
        + Send
        + Sync,
>;

/// The credentialed-stream half of a data lane.
pub struct CredentialedStreamLane {
    accounts: Arc<dyn AccountSource>,
    build: CredentialedStreamClientBuilder,
    /// One live session, a stream ceiling and an open spacing for the venues that have a row of
    /// `vike_gatewayhub_client::credentialed_limits`; every other venue's client is returned as built.
    guard: CredentialedStreamGuard,
}

impl CredentialedStreamLane {
    /// The production lane: [`build_credentialed`] over `accounts`, with `state_dir` (the declared
    /// project state directory, `None` for a box with no project) as ctrader's rotation home and
    /// `venue_settings` (every venue's `venue_setting` rows and `venue_url` addresses, the daemon's one
    /// read) for the streams that dial an address the rows name (ctrader's socket, oanda's and ig's
    /// demo rows; ibkr's `venue.ibkr.<tier>.backend` and its `ibkr <type> trade socket gateway`
    /// address). `fx_clock` is the FX login gate's clock the FX venues' streams log in and redial on
    /// (`build_credentialed`); `None` is no gate.
    pub fn new(
        accounts: Arc<dyn AccountSource>,
        state_dir: Option<PathBuf>,
        venue_settings: &BTreeMap<String, VenueSettings>,
        fx_clock: Option<Arc<dyn vike_model::Clock + Send + Sync>>,
    ) -> Self {
        let venue_settings = venue_settings.clone();
        Self::over(
            accounts,
            Box::new(move |venue, sink, directory| {
                let state_dir = state_dir.as_deref();
                build_credentialed(
                    venue,
                    sink,
                    directory,
                    state_dir,
                    &venue_settings,
                    fx_clock.as_ref(),
                )
            }),
        )
    }

    /// A lane over any builder (a test's).
    pub fn over(accounts: Arc<dyn AccountSource>, build: CredentialedStreamClientBuilder) -> Self {
        Self {
            accounts,
            build,
            guard: CredentialedStreamGuard::new(
                vike_gatewayhub_client::credentialed_limits::stream_limits_for,
            ),
        }
    }

    /// This lane guarding with `limits` instead of the production table (a test's: a short spacing).
    #[must_use]
    pub fn with_limits(mut self, limits: CredentialedStreamLimitsOf) -> Self {
        self.guard = CredentialedStreamGuard::new(limits);
        self
    }

    /// The venues this lane serves, in advertisement order: `crate::registry`'s credentialed-stream
    /// roster, less ibkr in a build without the `ibkr` feature (its stream links the bridge; advertising
    /// a venue this build cannot open would be a `cs_venue=` entry nothing serves) and less fxcm in a build
    /// without the `trade` feature (its stream is built, but no trade lane of the build registers the session it
    /// polls, so an advertised `cs_venue=fxcm` would refuse every ask).
    pub fn venues(&self) -> Vec<String> {
        owned(RosterLane::CredentialedStream)
            .into_iter()
            .filter(|venue| venue != "ibkr" || cfg!(feature = "ibkr"))
            .filter(|venue| venue != "fxcm" || cfg!(feature = "trade"))
            .collect()
    }

    /// Resolve the account (fresh, every open), refuse on an unreadable store, build the client.
    pub fn open(
        &self,
        venue: &str,
        sink: Arc<dyn DataClientSink>,
    ) -> Result<Box<dyn DataClient + Send>, String> {
        let directory = self.accounts.directory(venue);
        if let Some(Err(why)) = directory.credentials() {
            tracing::error!(
                venue, error = %why,
                "vike-gatewayhub credentialed stream: the credential store exists and would not read"
            );
            return Err(format!(
                "{venue}'s market data is CREDENTIALED, and the credential store could not be read \
                 ({why}) - this is a store fault, not an absent credential; fix the store and retry"
            ));
        }
        (self.build)(venue, sink, &directory)
    }

    /// **The `account` row `venue`'s stream logs in as NOW** (the same resolution [`Self::open`] makes, fresh), or
    /// `None` for a venue whose stream logs in as no account (`CredentialedStreamLogin::AnyDemoSession`, the client
    /// crate's `credentialed_limits` row: dukascopy's and fxcm's ride the trade lane's running session), whose credential
    /// change reconnects THAT session (decision 0287).
    pub fn feed_account(&self, venue: &str) -> Option<i64> {
        if stream_login_for(venue) == Some(CredentialedStreamLogin::AnyDemoSession) {
            return None;
        }
        self.accounts.directory(venue).data_feed_credentials(venue).account_id()
    }

    /// [`CredentialedStreamLane::open`] for session `session` of the server, with the client under the
    /// [`CredentialedStreamGuard`]: a newer session for a guarded venue replaces the older one.
    pub fn open_in_session(
        &self,
        venue: &str,
        session: u64,
        sink: Arc<dyn DataClientSink>,
    ) -> Result<Box<dyn DataClient + Send>, String> {
        let client = self.open(venue, Arc::clone(&sink))?;
        Ok(self.guard.admit(venue, session, sink, client))
    }
}

/// WHERE a missing credential goes: the VERB that writes the default account's field and the one that
/// creates the account when there is none (`venue_plan.rs`'s `set_the_fields`, moved).
fn set_the_fields(venue: &str) -> String {
    format!(
        "with `vike-trader secrets set --venue {venue} <FIELD>` on this venue's DEFAULT account, an \
         ACTIVE `demo` row (`vike-trader account add --venue {venue} --tier demo --no-label` \
         creates one; a credential write never does) - it writes the value to the settings \
         store's keys file (`settings/db/keys.db`; `settings/db/vike.db` before the split)"
    )
}

/// **ibkr's price stream** (any-symbol, decision 0174): the lazy quote client of the DEFAULT `demo` account's IB
/// Gateway session (the one engine borrowing its connection over `vike_ibkr::feed::price::DataClientBusVenueIbkr`). Building it DIALS NOTHING and subscribes nothing: the
/// first symbol the control door asks a price for dials the gateway's ONE data connection (the same connection
/// the any-symbol lookup of that stock joins) through the gate's data lane, which never delays an order-lane
/// dial and has its own hourly budget. The gateway is the tier's rows (`settings`: `venue.ibkr.demo.backend`
/// and the demo `venue_url` addresses).
#[cfg(feature = "ibkr")]
fn ibkr_stream(
    sink: Arc<dyn DataClientSink>,
    tier: AccountTier,
    creds: &vike_secrets::account_credentials::AccountCredentials<'_>,
    settings: &VenueSettings,
) -> Result<Box<dyn DataClient + Send>, String> {
    match vike_ibkr::config::load_ibkr_config_from(tier, creds, settings) {
        // The one market-data engine borrows the gateway session on ibkr's row of the one limits table.
        Some(config) => Ok(Box::new(vike_ibkr::feed::price::price_stream(
            config,
            sink,
            vike_gatewayhub_client::market_data_limits::IBKR_ROW,
        )?)),
        None => Err(format!(
            "ibkr's price stream is CREDENTIALED (it rides the logged-in IB Gateway session of an \
             account, and the ACCOUNT field names which), so a stock cannot be priced on absent \
             credentials - give the DEFAULT ibkr account its ACCOUNT field (and a gateway the \
             `venue.ibkr.demo.backend` row and the demo address rows of `vike-trader config url ls \
             --venue ibkr` can load) {set}",
            set = set_the_fields("ibkr"),
        )),
    }
}

/// The same arm in a build that links no ibkr bridge: the refusal says so (the lane does not advertise it).
#[cfg(not(feature = "ibkr"))]
fn ibkr_stream(
    _sink: Arc<dyn DataClientSink>,
    _tier: AccountTier,
    _credentials: &vike_secrets::account_credentials::AccountCredentials<'_>,
    _settings: &VenueSettings,
) -> Result<Box<dyn DataClient + Send>, String> {
    Err("gatewayhub: this build links no ibkr bridge (rebuild with `--features ibkr`)".to_string())
}

/// **One market-data engine per account** (by its key set's fingerprint, `AccountCredentials::fingerprint`) for the
/// credentialed venues on the one engine, alpaca, ig and oanda (decision 0333): every data session of the account is a thin
/// client of it, so the venue sees ONE socket per stream route (alpaca: a second gets `406 connection limit exceeded`)
/// or ONE Lightstreamer link (ig, decision 0202: a second may get the key suspended) however many sessions hold its
/// streams, and a session that replaces another holds the same streams with no reconnect. An engine is kept while a
/// session holds it (a weak entry); the next session after the last builds it again, so a rotated key set is a new one.
struct AccountEngines<V: DataClientBusVenue> {
    engines: Mutex<Vec<(CredentialFingerprint, Weak<DataClientBusEngine<V>>)>>,
}

impl<V: DataClientBusVenue> AccountEngines<V> {
    const fn new() -> Self {
        Self { engines: Mutex::new(Vec::new()) }
    }

    /// The account `key`'s engine, built by `build` when no session holds one (an account with no fingerprint, which
    /// holds no key set, gets an engine of its own).
    fn engine(
        &self,
        key: Option<CredentialFingerprint>,
        build: impl FnOnce() -> Result<DataClientBusEngine<V>, String>,
    ) -> Result<Arc<DataClientBusEngine<V>>, String> {
        let mut engines = lock(&self.engines);
        engines.retain(|(_, engine)| engine.strong_count() > 0);
        let held = key.and_then(|key| {
            engines.iter().find(|(k, _)| *k == key).and_then(|(_, engine)| engine.upgrade())
        });
        if let Some(engine) = held {
            return Ok(engine);
        }
        let engine = Arc::new(build()?);
        if let Some(key) = key {
            engines.push((key, Arc::downgrade(&engine)));
        }
        Ok(engine)
    }
}

/// Alpaca's engines, one per account ([`AccountEngines`]).
static ALPACA_ENGINES: AccountEngines<vike_alpaca::feed::DataClientSpecAlpaca> =
    AccountEngines::new();

/// IG's engines, one per account ([`AccountEngines`]).
static IG_ENGINES: AccountEngines<vike_ig::feed::DataClientSpecIg> = AccountEngines::new();

/// oanda's engines, one per account ([`AccountEngines`]): every session of an account shares the account's one
/// pricing stream and its bars polls; a rotated token is a new key set, so a new engine.
static OANDA_ENGINES: AccountEngines<OandaBus> = AccountEngines::new();

/// Build one credentialed venue's market-data client, or say WHY not. See the module doc.
/// `venue_settings` is every venue's settings; each arm reads `venue`'s own entry (its `venue_url`
/// addresses — alpaca's sandbox hosts among them — and for ibkr the gateway's `venue_setting` rows).
/// A venue with no entry has none, so its address lookups are refused by name. `fx_clock` is the FX login
/// gate's clock ctrader's and ig's streams carry (`CtraderConfig::fx_clock`, `IgConfig::fx_clock`): no login
/// and no redial of them while the FX market is closed at its time; `None` is no gate.
pub fn build_credentialed(
    venue: &str,
    sink: Arc<dyn DataClientSink>,
    directory: &AccountDirectory,
    state_dir: Option<&std::path::Path>,
    venue_settings: &BTreeMap<String, VenueSettings>,
    fx_clock: Option<&Arc<dyn vike_model::Clock + Send + Sync>>,
) -> Result<Box<dyn DataClient + Send>, String> {
    let creds = directory.data_feed_credentials(venue);
    let none = VenueSettings::default();
    let settings = venue_settings.get(venue).unwrap_or(&none);
    match venue {
        "alpaca" => {
            match vike_alpaca::load_alpaca_config_from(FEED_TIER, &creds, settings.urls()) {
                Some(Ok(config)) => {
                    let engine = ALPACA_ENGINES.engine(creds.fingerprint(), || {
                        vike_alpaca::feed::DataClientSpecAlpaca::new(config).engine(ALPACA_ROW)
                    })?;
                    Ok(Box::new(DataClientBusClient::new(engine, sink, || {})))
                }
                Some(Err(why)) => Err(why.to_string()),
                None => Err(format!(
                    "alpaca's market data is CREDENTIALED (the WS auths with the OAuth2 sandbox trio), so \
                 its feed cannot open on absent credentials - give the DEFAULT alpaca account its \
                 CLIENT_ID + CLIENT_SECRET + ACCOUNT_ID fields (the same trio arms sandbox exec) \
                 {set}",
                    set = set_the_fields("alpaca"),
                )),
            }
        }

        "ctrader" => {
            // The credential refusal is said first, as it always was; the address refusal after it.
            let endpoints = vike_ctrader::config::ctrader_host(settings.urls(), FEED_TIER);
            let unread = vike_ctrader::config::CtraderUrls::default();
            let config = vike_ctrader::config::CtraderConfig::from_credentials(
                endpoints.as_ref().unwrap_or(&unread),
                &creds,
            )
            .ok_or_else(|| {
                    format!(
                        "ctrader's market data is CREDENTIALED (the protobuf socket runs the OAuth \
                         two-stage auth), so its feed cannot open on absent credentials - give the \
                         venue its CLIENT_ID + CLIENT_SECRET (the Spotware app registration, written \
                         once for every account: `vike-trader secrets set --venue ctrader CLIENT_ID`) \
                         plus the DEFAULT ctrader account its ACCESS_TOKEN + REFRESH_TOKEN fields \
                         (and optionally ACCOUNT_ID; the same set arms DEMO exec) {set}",
                        set = set_the_fields("ctrader"),
                    )
                })?;
            let socket = endpoints
                .map(|e| format!("{}:{}", e.host, e.port))
                .map_err(|why| format!("ctrader's market data has no address to dial: {why}"))?;
            // ⚠ THE ROTATION HOME: this socket refreshes an expiring grant and must write the new pair
            // to the store, or the store keeps the spent one. The grant is SHARED with the exec side's
            // sockets (`CtraderConfig::to_connection_config` joins the process's `SharedGrant`).
            let mut config = match state_dir {
                // Stamped with this daemon's release number: the bridge's own version is the fixed 0.0.0.
                Some(dir) => config.with_rotation_home(dir, vike_buildinfo::VERSION),
                None => config,
            };
            config.fx_clock = fx_clock.cloned();
            // ⚠ SYNCHRONOUS, and a failure is the open's refusal: a live strategy whose FEED never
            // connected would tick nothing and watch nothing.
            let mut connection_config = config.to_connection_config();
            // The FX week's login hold spares this one handshake (`ConnectionConfig::fx_week_holds_login`): refused, it
            // would refuse the tradehub's whole start on a weekend. Its socket's reconnects are held on `fx_clock`.
            connection_config.fx_week_holds_login = false;
            // The one market-data engine borrows the socket on ctrader's row of the one limits table.
            let row = vike_gatewayhub_client::market_data_limits::CTRADER_ROW;
            let handshake = bounded(CTRADER_HANDSHAKE_BUDGET, move || {
                vike_ctrader::feed::connect(connection_config, sink, row)
            });
            let client = match handshake {
                Ok(answer) => answer.map_err(|e| {
                    format!(
                        "ctrader DATA connect/auth failed (the dedicated data socket): {e:?} - the \
                         daemon refuses to start rather than mount a feed-less live core; check \
                         {socket} reachability and the DEMO token pair, then restart"
                    )
                })?,
                Err(NoAnswer::TimedOut) => {
                    return Err(format!(
                        "ctrader DATA connect/auth did not finish within {} s (the dedicated data \
                         socket; the venue answers each handshake step within a second when it is \
                         well) - the daemon refuses to start rather than mount a feed-less live \
                         core; check {socket} reachability and the DEMO token pair, then restart",
                        CTRADER_HANDSHAKE_BUDGET.as_secs()
                    ));
                }
                Err(NoAnswer::Panicked) => {
                    return Err(
                        "ctrader DATA connect/auth CRASHED (the handshake thread panicked; \
                         the daemon's log carries the panic) - this is a bug to report, not a slow \
                         venue"
                            .to_string(),
                    );
                }
                Err(NoAnswer::NotStarted(why)) => {
                    return Err(format!(
                        "ctrader DATA connect/auth could not start: the OS refused the handshake \
                         thread ({why}) - the gatewayhub is out of threads or processes; free them \
                         and retry"
                    ));
                }
                Err(NoAnswer::TooMany(running)) => {
                    return Err(format!(
                        "ctrader DATA connect/auth was not attempted: {running} earlier handshakes \
                         are still running (each is abandoned after {} s and ends within the \
                         bridge's own per-step bounds) - the venue is not answering; a new login \
                         would only pile a thread and a concurrent authentication on the account",
                        CTRADER_HANDSHAKE_BUDGET.as_secs()
                    ));
                }
            };
            Ok(Box::new(client))
        }

        "ig" => match vike_ig::load_ig_config_from(FEED_TIER, &creds, settings.urls()) {
            Ok(Some(config)) => {
                let config = vike_ig::IgConfig { fx_clock: fx_clock.cloned(), ..config };
                let engine = IG_ENGINES.engine(creds.fingerprint(), || {
                    vike_ig::feed::DataClientSpecIg::new(config).engine(IG_ROW)
                })?;
                Ok(Box::new(DataClientBusClient::new(engine, sink, || {})))
            }
            Err(refusal) => Err(refusal.to_string()),
            Ok(None) => Err(format!(
                "ig's market data is CREDENTIALED (the client logs in to ig once, over REST, for the \
                 streaming credentials every Lightstreamer subscription shares), so its feed cannot \
                 open on absent credentials - give the DEFAULT ig account its API_KEY + IDENTIFIER + \
                 PASSWORD fields (the same trio arms DEMO exec) {set}",
                set = set_the_fields("ig"),
            )),
        },

        "oanda" => match vike_oanda::load_oanda_config_from(FEED_TIER, &creds, settings.urls()) {
            Ok(Some(config)) => {
                let engine = OANDA_ENGINES
                    .engine(creds.fingerprint(), || vike_oanda::feed::engine(config, OANDA_ROW))?;
                Ok(Box::new(DataClientBusClient::new(engine, sink, || {})))
            }
            Err(refusal) => Err(refusal.to_string()),
            Ok(None) => Err(format!(
                "oanda's market data is CREDENTIALED on BOTH lanes (the pricing stream and the candles \
                 endpoint are Bearer-authed against one account), so its feed cannot open on absent \
                 credentials - give the DEFAULT oanda account its API_KEY + ACCOUNT_ID fields (the \
                 same pair arms practice exec) {set}",
                set = set_the_fields("oanda"),
            )),
        },

        "ibkr" => ibkr_stream(sink, FEED_TIER, &creds, settings),

        // No login, no account row, no settings: the stream rides the trade lane's sidecar (module doc), a holder of
        // the process's one dukascopy engine, which borrows it.
        "dukascopy" => {
            Ok(Box::new(vike_bridge_core::data_client::bus::client::DataClientBusClient::new(
                vike_dukascopy::feed::process_engine()?,
                sink,
                || {},
            )))
        }

        // No login, no account row, no settings: the stream polls the running reconcile session (module doc), a
        // holder of the process's one fxcm engine.
        "fxcm" => {
            Ok(Box::new(vike_bridge_core::data_client::bus::client::DataClientBusClient::new(
                vike_fxcm::feed::process_engine()?,
                sink,
                || {},
            )))
        }

        other => Err(format!(
            "gatewayhub: venue `{other}` has no credentialed stream. Table: [{}]",
            roster(RosterLane::CredentialedStream).join(", ")
        )),
    }
}

#[cfg(test)]
#[path = "credentialed_tests.rs"]
mod credentialed_tests;
