//! **`TradeLaneBridge` — the real [`TradeLane`]: the venue half of the fold over the registry of bridges**
//! (wave 2, W9a's `LocalBackend` moved whole into the gatewayhub by W9b).
//!
//! Every verb is the body the fold ran inline before the seam, behind the port with its order of
//! operations kept: the account's tier BEFORE any credential, the resolve-half tier interlock, the
//! no-downgrade rule, the one-sidecar refusal, the process-exclusive claim (kept only when the
//! resource runs, dropped otherwise), the bridge's `start`, the start-half interlock, and the order
//! hold wrapped around the bound client. What changed is the argument shape: `&AdapterPolicy` became the
//! three things the venue half reads of it (the account directory, the venue settings and the
//! deployment map, [`TradeLaneSnapshot`] and `vars`), and the answers are the wire's mirror DTOs
//! (`vike_gatewayhub_client::proto`) instead of the fold's own types.
//!
//! It owns what the venue half reads: the registry, the credential/deployment map (`vars`) and the
//! `account`/`venue_setting` snapshot, whose `preflight_failed` is ALWAYS empty: the startup preflight's
//! stop is the tradehub's overlay over the table, and it reaches a start as [`Withhold`], never as
//! lane state — a stop baked into the table could not be told apart from the venue's own answer.
//!
//! # Two surfaces
//!
//! * [`TradeLane`] is what the sessions drive (`crate::server::trade`): batch verbs over wire values.
//! * The per-read verbs ([`TradeLaneBridge::preflight_plan`], [`TradeLaneBridge::server_time_ms`],
//!   [`TradeLaneBridge::authed_read`], [`TradeLaneBridge::net_reading`]) are the units `TradeLane::preflight`
//!   is made of, public because the in-process roster tests drive the tradehub's fold through them.
//!   `run_preflight` re-reads a clock up to `DEFAULT_CLOCK_SAMPLES` times and interleaves two legs'
//!   budgets between reads, so the daemon answers one question at a time and the caller owns the
//!   schedule: see [`TradeLaneBridge::preflight`] (the `TradeLane` verb).
//!
//! # `confirm` (the lookup-by-order-client-id column)
//!
//! [`TradeLane::resolves_by_order_client_id`] is answered from the venue table's lookup column
//! (`crates/vike-venues/src/venue_order_client_id_budget.rs`'s `order_client_id_lookup_for`), one row per roster venue:
//! see [`TradeLaneBridge::resolves_by_order_client_id`] for what each answer means after a gatewayhub restart.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, PoisonError};

use vike_bridge_core::venue_adapter::{AdapterInputs, ClockDeclaration};
use vike_config::ArmingAccount;
use vike_execution::EventSender;
use vike_execution::recon::ReconcileClient;
use vike_gatewayhub_client::proto::{
    AdapterStart, ArmingTableWire, ClockRiskInfoWire, PreflightAnswer, PreflightLegWire,
    PreflightPlanWire, PreflightStep, SymbolPropertiesRefusal, SymbolPropertiesRefusalCode,
    SymbolPropertiesWire,
};
use vike_model::accounts::account_keys::{AccountLabel, AccountRef, parse_wire_account};
use vike_model::{AccountTier, ClockRisk, Venue};
use vike_model::{ArmingBlock, Withhold};
use vike_secrets::account_directory::AccountDirectory;
use vike_secrets::venue_setting::VenueSettings;
use vike_venues::venue_connection::{
    VenueConnectionPathReport, VenueConnectionSessionHeal, venue_wide_exec_for,
};
use vike_venues::venue_currency::{VenueBalanceCurrency, VenueCurrencyRead, venue_currency_for};
use vike_venues::venue_urls::VenueUrls;

use super::assumed_currency::{
    AssumedCurrencySaid, CURRENCY_SAID, lister_currency, read_as_asset, start_currency,
};
#[cfg(feature = "ibkr")]
use super::ibkr_roots;
use super::keyed_facts::SymbolPropertiesCacheKeyed;
use super::link_watch::{TierNow, VenueLinkWatch};
use super::probe::{clock_result, credential_result, network_result};
use super::quote_rate_asks::QuoteRateAskError;
use super::registry::{VenueAdapterRow, row_of};
use super::snapshot::TradeLaneSnapshot;
use super::started_keys::StartedKeys;
use super::startup::{
    DEFAULT_NET_PROBE_WAIT, authed_read_probe, authed_read_probes, bounded_server_time_ms,
    clock_risks, net_reading_of, spawn_net_probe,
};
use super::symbol_facts::{
    PerAccount, SymbolPropertiesCacheAccountListed, WireAnswer, coded, verdict, worded,
};
use super::{
    arming, book_identity, contract, posted_leverage, server_time, snapshot, symbol_facts,
    venue_link,
};
use crate::trade::lane::{
    AdapterRefusal, StartedAdapter, TradeLane, VenueLinkReport, VenueLinkWatchSource,
};
use vike_bridge_core::symbol_properties::{
    QuoteRateGuard, SymbolPropertiesAccountSource, SymbolPropertiesAccountSpec,
    SymbolPropertiesError, SymbolPropertiesKeyedSpec,
};
use vike_model::{
    AccountCurrency, CredentialGap, DEFAULT_CURRENCY, NetReading, QuoteRate, QuoteRateError,
    ServerTimeGap, same_currency,
};

mod currency;
mod preflight;
mod start;
mod trade_lane;
mod venue_facts;

/// A fresh read of the `account` table (rows only): what the supervised link's predicate asks before every
/// reconnect attempt. The daemon's root builds it over its credential store handle.
pub type AccountDirectorySource = Arc<dyn Fn() -> AccountDirectory + Send + Sync>;

/// One credential read, as [`authed_read_probe`] builds it from the plan's probe map.
type CredentialReader = Box<dyn Fn(&str) -> Result<(), CredentialGap> + Send + Sync>;

/// What [`TradeLaneBridge::preflight_plan`] answers: the venue lists of the preflight.
#[derive(Debug, Clone, Default)]
pub struct PreflightPlan {
    /// The declared [`ClockRisk`] of each WIRED venue among the clock venues: the fact the tradehub's
    /// preflight turns into thresholds and a remedy.
    pub clock_risks: HashMap<String, ClockRisk>,
    /// How many clock venues have a WIRED endpoint: only wired reads buy time budget.
    pub wired_clock_reads: usize,
    /// The venues a credential read was built for, sorted: the credential leg's list IS this set.
    pub credential_venues: Vec<String>,
}

/// The books venues confirmed, shared by every generation of a refreshed lane.
type ConfirmedBooks =
    Arc<Mutex<HashMap<AccountRef, vike_bridge_core::venue_adapter::BookConfirmed>>>;

/// See the module doc.
pub struct TradeLaneBridge {
    registry: &'static [VenueAdapterRow],
    vars: Arc<HashMap<String, String>>,
    /// Always `Some` and always without a `preflight_failed` venue: the shape
    /// `bounded_server_time_ms` takes, because its probe closure must own its captures.
    snapshot: Arc<Option<TradeLaneSnapshot>>,
    /// Built by [`TradeLaneBridge::preflight_plan`], answered from by [`TradeLaneBridge::authed_read`].
    credential_reader: Mutex<Option<CredentialReader>>,
    /// The books venues confirmed themselves at a start, waiting for `record_identity` (which the
    /// tradehub makes after `resolve_commission_schedule`), keyed by the account.
    confirmed: ConfirmedBooks,
    /// The key set each started adapter was built from, so the arming table can name an account whose key in
    /// the store has changed since (`StartedKeys`). Shared by every generation of the lane.
    started_keys: Arc<StartedKeys>,
    /// Whether the bridges have spoken for the accounts the fan-out never starts (once per process).
    not_running_said: Arc<AtomicBool>,
    /// A FRESH read of the account rows, for the supervised link's predicate (`with_account_rows`); `None` =
    /// the snapshot the lane started with answers.
    rows_now: Option<AccountDirectorySource>,
    /// The data half's view of a venue's price feed, for the reconcile health gate ([`TradeLane::reconcile_degraded`]);
    /// `None` reports every venue healthy.
    health: Option<Arc<dyn crate::health::VenueHealth>>,
    /// The public instrument list behind `TradeLane::symbol_facts` (`with_symbol_facts`); `None` = the lane answers the
    /// default. Shared by every generation, so its listing cache survives a refresh.
    symbol_facts: Option<Arc<super::symbol_facts::SymbolPropertiesCache>>,
    /// The grids lent to the started bridges, filled from `symbol_facts`' rows and refreshed with them (G4,
    /// [`super::grid_cells`]). Shared by every generation, so a borrower's cell outlives a refresh of the lane.
    grid_cells: Arc<super::grid_cells::GridCells>,
    /// alpaca's facts: its instrument list needs the asking account's credentials, so the lane lists it
    /// itself ([`TradeLaneBridge::alpaca_symbol_facts`]). Shared by every generation, so its listing survives a
    /// refresh; only consulted when `symbol_facts` is set (the composition root says the lane answers facts).
    alpaca_facts: Arc<super::symbol_facts::SymbolPropertiesCacheAccount>,
    /// Hyperliquid's API-wallet approval watch (`with_agent_watch`); `None` = nothing is watched. Shared by every
    /// generation, so the watcher's memory of what it told the operator survives a refresh.
    agent_watch: Option<Arc<super::agent_watch::AgentWatch>>,
    /// **The FX login gate's clock** (`with_fx_clock`, owner ruling 2026-11-13): while the FX market is closed at its
    /// time no FX venue's adapter is started and no credential of one is read, and every bridge input this lane builds
    /// carries it (`AdapterInputs::fx_clock`), as do the cTrader and IG reads it builds itself, so no session logs in
    /// or redials. `None` (a test's lane) is no gate. Carried by every generation.
    fx_clock: Option<Arc<dyn vike_model::Clock + Send + Sync>>,
    /// **The daemon's order session table** (`TradeLane::order_sessions`, plan D's N5″-3): every start's bridge is handed
    /// it (`AdapterInputs::order_sessions`), and the hub reads the keys of its leases in it. Made with the first
    /// generation and carried by every one after.
    order_sessions: Arc<vike_model::orders::client_id::OrderSessions>,
    /// ctrader's facts, ONE per account (its symbol list is one account's protobuf session and its deposit
    /// currency is the account's own), keyed by the wire account text (`""` = the default account) AND by
    /// the catalog's `SymbolPropertiesAccountSource::account_fingerprint`, so credentials swapped under one label never
    /// answer from the old account's listing: [`TradeLaneBridge::account_listed_facts`]. Shared by every generation,
    /// like `alpaca_facts`.
    ctrader_facts: Arc<
        PerAccount<
            SymbolPropertiesCacheAccountListed<
                vike_ctrader::symbol_properties::SymbolPropertiesAccountSpecCtrader,
            >,
        >,
    >,
    /// ctrader's rate memory, ONE per account and credential fingerprint like `ctrader_facts`: the rate each
    /// currency's last ask gave (reused briefly: an order's look and its commit are one read), a failed ask
    /// (not dialled again for a while) and the account's single ask in flight. Shared by every generation.
    ctrader_rates: Arc<
        PerAccount<
            super::quote_rate_asks::QuoteRateAsks<
                vike_ctrader::symbol_properties::QuoteRateAskSpecCtrader,
            >,
        >,
    >,
    /// How many cTrader rate asks run now in the whole hub (at most `vike_ctrader::symbol_properties::HUB_RATE_ASKS`), so a slow
    /// venue cannot hold the hub's four lookup threads. Shared by every generation.
    ctrader_rate_asks: Arc<super::quote_rate_asks::QuoteRateAsksHub>,
    /// oanda's facts, ONE per account (its instrument list and its home currency are the account's own),
    /// keyed by the wire account text (`""` = the default account) AND by a fingerprint of the account id
    /// the credentials name, so a credential swap under one label never answers from the old account's
    /// list: [`TradeLaneBridge::account_listed_facts`]. Shared by every generation, like `alpaca_facts`.
    oanda_facts: Arc<
        PerAccount<
            SymbolPropertiesCacheAccountListed<vike_oanda::SymbolPropertiesAccountSpecOanda>,
        >,
    >,
    /// ig's facts, ONE per account, keyed by the wire account text (`""` = the default account) like
    /// ctrader's ([`super::symbol_facts::PerAccount`]): an epic's dealing rules and the account's
    /// currency are both read with that account's own login ([`TradeLaneBridge::ig_symbol_facts`]). Shared by
    /// every generation, like `alpaca_facts`.
    ig_accounts: Arc<
        PerAccount<
            KeyedAccount<
                vike_ig::symbol_properties::SymbolPropertiesKeyedSpecIg,
                vike_ig::IgPropertiesSource,
            >,
        >,
    >,
    /// ibkr's facts, ONE per account, keyed by the wire account text (`""` = the default account) like ig's:
    /// a stock name is resolved by asking that account's logged-in gateway
    /// ([`TradeLaneBridge::ibkr_symbol_facts`]). Shared by every generation, like `alpaca_facts`.
    #[cfg(feature = "ibkr")]
    ibkr_accounts: Arc<
        PerAccount<
            KeyedAccount<
                vike_ibkr::symbol_properties::SymbolPropertiesKeyedSpecIbkr,
                vike_ibkr::instrument::any_symbol::socket::IbkrPropertiesSource,
            >,
        >,
    >,
    /// Hyperliquid's confirmed leverage caps, kept until the account's adapter is started again
    /// ([`TradeLaneBridge::leverage_cap`]). Shared by every generation, so a refresh does not make the next
    /// `AdapterStart` re-read what the venue already confirmed.
    leverage_capabilities: Arc<super::leverage_capabilities::LeverageCapabilities>,
    /// How the lane READS a venue that posts a leverage (bybit, okx, binance; decision 0182): the bridges'
    /// own readers in production. Shared by every generation of the lane.
    posted_reads: super::posted_leverage::PostedReads,
    /// What each account's last start did about a posting venue's leverage (handed the bridge the figure, or
    /// refused), so the read-back confirms only what the start wrote. Shared by every generation.
    posted_handovers: Arc<super::posted_leverage::PostedLeverageHandovers>,
    /// The symbol the process's ONE dukascopy engine was started on (`AdapterStart::symbol` of its last SUCCESSFUL
    /// start; a refused one records nothing): the money the ledger books at par, which a labelled account may
    /// choose, so it is the start's ([`Self::dukascopy_mount`]). Shared by every generation of the lane.
    dukascopy_mount: Arc<Mutex<Option<String>>>,
}

/// **One account of a venue looked up one key at a time** (ig's epics, ibkr's names): the bounded per-key answers
/// ([`SymbolPropertiesCacheKeyed`] over the bridge's spec), the answers of a node that CONVERTS a quote currency where the venue keeps
/// them apart (ibkr: the same name is refused for its currency by one and admitted by the other; ig keeps both kinds in
/// `facts`, its converting ask under its own key), and the source that asks the venue with the account's own
/// credentials, replaced when they change (the source's `serves`).
struct KeyedAccount<S: SymbolPropertiesKeyedSpec, Src> {
    facts: SymbolPropertiesCacheKeyed<S>,
    // Only ibkr's arm reads it, so a build without `ibkr` carries no never-read field.
    #[cfg(feature = "ibkr")]
    converting: SymbolPropertiesCacheKeyed<S>,
    source: Mutex<Option<Arc<Src>>>,
}

/// A keyed account and the source its lookups ask with.
type AccountAndSource<S, Src> = (Arc<KeyedAccount<S, Src>>, Arc<Src>);

impl<S: SymbolPropertiesKeyedSpec, Src> Default for KeyedAccount<S, Src> {
    fn default() -> Self {
        Self {
            facts: SymbolPropertiesCacheKeyed::default(),
            #[cfg(feature = "ibkr")]
            converting: SymbolPropertiesCacheKeyed::default(),
            source: Mutex::new(None),
        }
    }
}

/// **How long the start path waits for ONE read of the account's currency, whichever venue states it.** The start
/// holds the session's adapter lock while it waits, and the node waits for the start's reply: ig's login and
/// `GET /accounts` (`IgPropertiesSource::account_currency_within`), ibkr's base-currency read as a whole, its dial and
/// retries included (`vike_ibkr::symbol_properties::read_base_currency`), and oanda's `GET /summary` and ctrader's
/// trader-record handshake, each on a thread of its own ([`read_within`]; a same-start re-ask makes them on the lease
/// reader thread). Without it oanda waited for its shared agent's 30 s and ig for a minute.
const CURRENCY_READ_WAIT: std::time::Duration = std::time::Duration::from_secs(8);

/// `read` on a thread of its own, waited on for `limit` at most: its answer, or an error that names the wait. The
/// read is not cancelled when the wait ends (its answer is dropped).
pub(super) fn read_within<T: Send + 'static>(
    limit: std::time::Duration,
    what: &str,
    read: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name(format!("gw-{what}").replace(' ', "-"))
        .spawn(move || {
            let _ = tx.send(read());
        })
        .map_err(|e| format!("could not start the {what}: {e}"))?;
    rx.recv_timeout(limit)
        .unwrap_or_else(|_| Err(format!("the {what} did not answer within {limit:?}")))
}

/// **What a start tells the node about the account's currency** (`TradeLane::account_currency`): the venue's
/// statement, or nothing. `read` is the venue's answer (oanda's summary, ig's `GET /accounts`).
///
/// An IG account that is not in USD is told AS WHAT IT IS, like every other venue's: the node converts for it (the
/// ledger is the account's own money and the mounted EUR/USD epic is declared quoted in USD, rated by this lane's
/// facts, which state the account's currency on every answer), where it used to refuse to run it. A failed read
/// is logged at `warn` and tells nothing.
pub(super) fn told_currency(
    venue: &str,
    account: &str,
    read: Result<String, String>,
) -> Option<String> {
    match read {
        Ok(currency) => Some(currency),
        Err(why) => {
            tracing::warn!(
                venue,
                account,
                "{venue}: the account's currency could not be read ({why}); the engine keeps the \
                 ledger label it has and the node refuses a symbol quoted in another currency"
            );
            None
        }
    }
}

/// **What the operator typed as a Polymarket symbol, resolved to the outcome's token id** (`slug:Outcome`, the market's
/// address: one or two Gamma reads; a token id answers itself with none). A refusal of the NAME (a slug Gamma does not
/// list, a market with several outcomes, a closed market) is the bridge's own sentence, a verdict the node may remember;
/// a failed READ (`vike_polymarket::catalog::market_ref::MarketNameRefusal::Unread`) is worded as a failure of the
/// list, so the node treats it as "not now" and asks again. Gamma is the venue's row among `urls` (the loaded
/// settings); no settings for the venue is a refusal in words.
fn polymarket_resolve(
    urls: Option<&VenueUrls>,
    typed: &str,
) -> Result<String, SymbolPropertiesRefusal> {
    let urls = urls.ok_or_else(|| {
        verdict("polymarket: no venue settings were loaded, so Gamma has no address")
    })?;
    vike_polymarket::catalog::market_ref::canonical_polymarket_symbol(typed, urls)
        .map_err(unavailable_if_unread)
}

/// [`polymarket_resolve`]'s refusal of a name: a read that failed is "not now" (coded as a failure of the list),
/// anything else is the verdict.
pub(super) fn unavailable_if_unread(
    refusal: vike_polymarket::catalog::market_ref::MarketNameRefusal,
) -> SymbolPropertiesRefusal {
    use vike_polymarket::catalog::market_ref::MarketNameRefusal;
    worded(
        "polymarket",
        match refusal {
            MarketNameRefusal::Unread(why) => SymbolPropertiesError::ListUnavailable(why.into()),
            MarketNameRefusal::Refused(why) => SymbolPropertiesError::Refused(why.into()),
        },
    )
}

/// **One account's guard in front of a venue's costly rate ask** (ctrader's: [`TradeLaneBridge::ctrader_rate_guard`]),
/// handed the quote currency and the venue's ask: the ask's answer or a kept one, or why neither.
pub(super) type RateGuard = Arc<
    dyn Fn(
            &str,
            &mut dyn FnMut() -> Result<(QuoteRate, String), QuoteRateError>,
        ) -> Result<(QuoteRate, String), QuoteRateAskError>
        + Send
        + Sync,
>;

/// The slug of an account-listed venue's source: its spec's.
fn listed_venue<C: SymbolPropertiesAccountSource>() -> &'static str {
    <C::Spec as SymbolPropertiesAccountSpec>::VENUE.word()
}

/// **A venue's rate read (`rate`, the bridge's `SymbolPropertiesAccountSource::rate`) through the hub's `guard`, as its
/// refusal on the wire**: the guard types its "busy" where it decides (ctrader's `QuoteRateAsks::read`), and the bridge
/// words it inside its own rate sentence, so the refusal is coded `Busy` from the guard's answer, never from those
/// words; every other refusal is the bridge's kind ([`worded`]).
pub(super) fn guarded_rate(
    venue: &str,
    mut guard: impl FnMut(
        &str,
        &mut dyn FnMut() -> Result<(QuoteRate, String), QuoteRateError>,
    ) -> Result<(QuoteRate, String), QuoteRateAskError>,
    rate: impl FnOnce(&mut QuoteRateGuard<'_>) -> Result<Option<QuoteRate>, SymbolPropertiesError>,
) -> Result<Option<QuoteRate>, SymbolPropertiesRefusal> {
    let mut busy = false;
    let answer = rate(&mut |quote, ask| {
        guard(quote, ask).map_err(|refused| {
            busy = matches!(refused, QuoteRateAskError::Busy(_));
            refused.into()
        })
    });
    answer.map_err(|e| {
        let refusal = worded(venue, e);
        if busy { coded(SymbolPropertiesRefusalCode::Busy, refusal.reason) } else { refusal }
    })
}

/// The account's label text, as the "said once" memory of the owner's USD default keys it (`default` for the
/// default account).
pub(super) fn account_key(account: AccountRef) -> &'static str {
    account.label.text().unwrap_or("default")
}

/// **A running account's whole instrument list, kept as its venue's held list** (oanda, ctrader;
/// `vike_catalog::held_list`, decision 0062's decision 3 as amended 2026-11-13): the symbol facts just read it with
/// that account's own session, so the datahub's kept `instruments/<venue>.json` is filled from it and nothing more is
/// asked of the venue. An empty read is not kept: it would answer as a venue that lists nothing.
pub(super) fn hold_listing(venue: &str, rows: &[vike_model::Instrument]) {
    if !rows.is_empty() {
        vike_catalog::held_list::hold(venue, rows.to_vec());
    }
}

/// The line that says why the lane answers a pass `None` for the balance of an account whose currency is only
/// ASSUMED ([`TradeLane::balance_withheld`]).
fn balance_withheld_words(venue: &str) -> String {
    format!(
        "{venue}: the account's currency is only ASSUMED ({}), and the venue's balance carries no currency, so \
         it is not handed to the engine (a figure in the account's real currency would be labelled {}); it \
         lands once a start reads the account's currency from the venue",
        DEFAULT_CURRENCY, DEFAULT_CURRENCY
    )
}

impl TradeLaneBridge {
    /// A lane over `registry`, the credential/deployment map and the settings snapshot the daemon read.
    #[must_use]
    pub fn new(
        registry: &'static [VenueAdapterRow],
        vars: HashMap<String, String>,
        accounts: &AccountDirectory,
        venue_settings: &std::collections::BTreeMap<String, VenueSettings>,
    ) -> Self {
        Self::with_snapshot(
            registry,
            vars,
            TradeLaneSnapshot {
                accounts: accounts.clone(),
                venue_settings: venue_settings.clone(),
                ..TradeLaneSnapshot::default()
            },
        )
    }

    /// [`TradeLaneBridge::new`] over a snapshot already built (the tests'). The snapshot's
    /// `preflight_failed` is dropped (see the module doc).
    #[must_use]
    pub fn with_snapshot(
        registry: &'static [VenueAdapterRow],
        vars: HashMap<String, String>,
        mut snapshot: TradeLaneSnapshot,
    ) -> Self {
        snapshot.preflight_failed.clear();
        TradeLaneBridge {
            registry,
            vars: Arc::new(vars),
            snapshot: Arc::new(Some(snapshot)),
            credential_reader: Mutex::new(None),
            confirmed: Arc::new(Mutex::new(HashMap::new())),
            started_keys: Arc::new(StartedKeys::default()),
            not_running_said: Arc::new(AtomicBool::new(false)),
            rows_now: None,
            health: None,
            symbol_facts: None,
            grid_cells: Arc::default(),
            alpaca_facts: Arc::default(),
            ctrader_facts: Arc::default(),
            ctrader_rates: Arc::default(),
            ctrader_rate_asks: Arc::default(),
            oanda_facts: Arc::default(),
            ig_accounts: Arc::default(),
            #[cfg(feature = "ibkr")]
            ibkr_accounts: Arc::default(),
            leverage_capabilities: Arc::default(),
            posted_reads: super::posted_leverage::PostedReads::bridges(),
            posted_handovers: Arc::default(),
            dukascopy_mount: Arc::default(),
            agent_watch: None,
            fx_clock: None,
            order_sessions: Arc::default(),
        }
    }

    /// **The next generation of this lane**: the same registry over a freshly read `vars` and snapshot,
    /// carrying what must survive a refresh (the books venues confirmed at a start and not yet recorded, and
    /// the once-per-process not-running report). The credential reader a preflight plan built is
    /// the old generation's own.
    #[must_use]
    pub(crate) fn successor(
        &self,
        vars: HashMap<String, String>,
        mut snapshot: TradeLaneSnapshot,
    ) -> Self {
        snapshot.preflight_failed.clear();
        TradeLaneBridge {
            registry: self.registry,
            vars: Arc::new(vars),
            snapshot: Arc::new(Some(snapshot)),
            credential_reader: Mutex::new(None),
            confirmed: Arc::clone(&self.confirmed),
            started_keys: Arc::clone(&self.started_keys),
            not_running_said: Arc::clone(&self.not_running_said),
            rows_now: self.rows_now.clone(),
            health: self.health.clone(),
            symbol_facts: self.symbol_facts.clone(),
            grid_cells: Arc::clone(&self.grid_cells),
            alpaca_facts: Arc::clone(&self.alpaca_facts),
            ctrader_facts: Arc::clone(&self.ctrader_facts),
            ctrader_rates: Arc::clone(&self.ctrader_rates),
            ctrader_rate_asks: Arc::clone(&self.ctrader_rate_asks),
            oanda_facts: Arc::clone(&self.oanda_facts),
            ig_accounts: Arc::clone(&self.ig_accounts),
            #[cfg(feature = "ibkr")]
            ibkr_accounts: Arc::clone(&self.ibkr_accounts),
            leverage_capabilities: Arc::clone(&self.leverage_capabilities),
            posted_reads: self.posted_reads.clone(),
            posted_handovers: Arc::clone(&self.posted_handovers),
            dukascopy_mount: Arc::clone(&self.dukascopy_mount),
            agent_watch: self.agent_watch.clone(),
            fx_clock: self.fx_clock.clone(),
            order_sessions: Arc::clone(&self.order_sessions),
        }
    }

    /// Record what a start handed the bridge for `account` (the read-back tests' stand-in for a start, which
    /// would also consume the scripted venue's reads).
    #[cfg(test)]
    pub(crate) fn handed_over_for_test(&self, account: AccountRef, outcome: Result<f64, String>) {
        self.posted_handovers.record(account, outcome);
    }

    /// The lane reading a posting venue through `reads` (the tests' scripted readers and clock).
    #[cfg(test)]
    #[must_use]
    pub(crate) fn with_posted_reads(mut self, reads: super::posted_leverage::PostedReads) -> Self {
        self.posted_reads = reads;
        self
    }

    /// The deployment map this generation reads (the refresh tests' window).
    #[cfg(all(test, feature = "data"))]
    pub(crate) fn vars_for_test(&self) -> HashMap<String, String> {
        self.vars.as_ref().clone()
    }

    /// The kept leverage caps (the start tests' window).
    #[cfg(test)]
    pub(crate) fn leverage_capabilities_for_test(
        &self,
    ) -> &super::leverage_capabilities::LeverageCapabilities {
        &self.leverage_capabilities
    }

    /// oanda's kept per-account facts (the quoted-facts tests prime a listing through it, so no request is made).
    #[cfg(test)]
    pub(crate) fn oanda_facts_for_test(
        &self,
    ) -> &PerAccount<SymbolPropertiesCacheAccountListed<vike_oanda::SymbolPropertiesAccountSpecOanda>>
    {
        &self.oanda_facts
    }

    /// How many venue-confirmed books wait for `record_identity` (shared by every generation).
    #[cfg(test)]
    pub(crate) fn confirmed_books_for_test(&self) -> usize {
        self.confirmed.lock().unwrap_or_else(PoisonError::into_inner).len()
    }

    /// How many accounts have a recorded start key set (`StartedKeys`, shared by every generation).
    #[cfg(test)]
    pub(crate) fn started_keys_for_test(&self) -> usize {
        self.started_keys.recorded()
    }

    /// The venue settings this generation reads (the refresh tests' window).
    #[cfg(all(test, feature = "data"))]
    pub(crate) fn venue_settings_for_test(
        &self,
    ) -> std::collections::BTreeMap<String, VenueSettings> {
        self.snapshot().venue_settings.clone()
    }

    /// The flags this generation reads (the refresh tests' window).
    #[cfg(all(test, feature = "data"))]
    pub(crate) fn flags_for_test(&self) -> vike_config::Flags {
        self.snapshot().flags
    }

    /// The lane with a FRESH read of the account rows behind the supervised link's predicate
    /// (`TradeLane::link_watch`): every call of `rows` re-reads the store, so an `account.active` flip made
    /// since the start is seen at the next reconnect attempt. Without it the predicate answers from the
    /// snapshot the lane started with, which never changes.
    #[must_use]
    pub fn with_account_rows(mut self, rows: AccountDirectorySource) -> Self {
        self.rows_now = Some(rows);
        self
    }

    /// This lane answering the reconcile health gate from `health` (the tick pumps' view, `crate::health`).
    #[must_use]
    pub fn with_health(mut self, health: Arc<dyn crate::health::VenueHealth>) -> Self {
        self.health = Some(health);
        self
    }

    /// This lane answering `TradeLane::symbol_facts` from `facts` (carried by every generation), and lending the
    /// started bridges their grids from the same rows, which the grid detector this starts reads again (G4, decision
    /// 0337: [`super::grid_cells`], [`super::grid_watch`]).
    #[must_use]
    pub fn with_symbol_facts(
        mut self,
        facts: Arc<super::symbol_facts::SymbolPropertiesCache>,
    ) -> Self {
        self.grid_cells.read_public(&facts);
        self.symbol_facts = Some(facts);
        self.grid_cells.spawn_watcher();
        self
    }

    /// This lane lending its grids from `cells` (carried by every generation): the daemon's ONE table, which the tick
    /// pumps borrow too (`super::grid_cells::book_grids`), so a pump's book and a `live` account's wire stand on one cell.
    #[must_use]
    pub fn with_grid_cells(mut self, cells: Arc<super::grid_cells::GridCells>) -> Self {
        self.grid_cells = cells;
        if let Some(facts) = &self.symbol_facts {
            self.grid_cells.read_public(facts);
        }
        self.grid_cells.spawn_watcher();
        self
    }

    /// The grid detector's table (decision 0337): `TradeLane::grid_cells` of a lane that answers facts.
    pub(crate) fn grid_cells_lent(&self) -> Option<Arc<super::grid_cells::GridCells>> {
        self.symbol_facts.as_ref().map(|_| Arc::clone(&self.grid_cells))
    }

    /// **The grids a start of `account` at `tier` borrows** (`AdapterRequest::grids`): the lender over this lane's facts,
    /// `None` without facts and for ctrader (its session's symbol table). Every lender's cells stand on the datahub's
    /// row ([`super::grid_cells::lender_over`]), so the wire signs on the row the engine is told. alpaca, ig, ibkr, fxcm
    /// and dukascopy sign on nothing else (their bridges refuse an order with no lent grid): a symbol with no usable row
    /// reads the door's facts of the account, as the detector does. oanda's symbol with no usable row reads the account's
    /// OWN list: its door facts
    /// (`oanda_listed_facts`), read by a lane over this generation's snapshot (the credentials the start runs on) that
    /// shares the door's per-account listing, so the list is read once for the door and the wire alike.
    pub(crate) fn grid_lender(
        &self,
        account: AccountRef,
        tier: AccountTier,
    ) -> Option<vike_bridge_core::grid_cell::GridLender> {
        let facts = self.symbol_facts.as_ref()?;
        if account.venue == Venue::Ctrader {
            // Not lent (its bridge signs on its session's own symbol table), but watched over that session.
            return None;
        }
        if matches!(
            account.venue,
            Venue::Alpaca | Venue::Ig | Venue::Ibkr | Venue::Fxcm | Venue::Dukascopy
        ) {
            // Their bridges sign ONLY on this lender's cells (decision 0337 item 4): the datahub's row first, else the
            // door's facts of the account, as the detector reads them (`read_account_grids`; fxcm through its
            // converting ask).
            let lane = Arc::new(self.successor((*self.vars).clone(), self.snapshot().clone()));
            let scope = format!("{}\u{1f}{}\u{1f}{}", account.venue, account.label, tier.as_str());
            let venue = account.venue;
            return Some(super::grid_cells::lender_over(
                &self.grid_cells,
                venue,
                scope,
                move |symbol| {
                    let facts = if venue == Venue::Fxcm {
                        lane.symbol_facts_quoted(account, tier, symbol)
                    } else {
                        lane.symbol_facts(account, tier, symbol)
                    };
                    facts.map(|wire| wire.properties).map_err(|refusal| refusal.reason)
                },
            ));
        }
        if account.venue != Venue::Oanda {
            return super::grid_cells::lender(&self.grid_cells, facts, account.venue);
        }
        let mut lane = TradeLaneBridge::with_snapshot(
            self.registry,
            (*self.vars).clone(),
            self.snapshot().clone(),
        );
        lane.oanda_facts = Arc::clone(&self.oanda_facts);
        lane.fx_clock.clone_from(&self.fx_clock);
        let lane = Arc::new(lane);
        let scope = format!("{}\u{1f}{}\u{1f}{}", account.venue, account.label, tier.as_str());
        // The detector reads oanda through the account's own list too, ONE read of it for every watched symbol (the
        // start installed it: `read_account_grids`).
        Some(super::grid_cells::lender_over(&self.grid_cells, Venue::Oanda, scope, move |symbol| {
            lane.oanda_listed_facts(account, tier, symbol, false)
                .map(|wire| wire.properties)
                .map_err(|refusal| refusal.reason)
        }))
    }

    /// **The grid detector reads `account`'s venue as the door does** (decision 0337's periodic pass, for a venue the
    /// door answers from the account's own list or session: oanda, ctrader, alpaca, ig, ibkr, fxcm, dukascopy): the
    /// door's facts of the account, over a generation of this lane on the snapshot the start runs on, which shares every
    /// per-account cache, so the detector costs no read the door's keep already holds
    /// (`super::grid_watch::account_reader`; fxcm, which answers only a converting ask, through that ask). ctrader is
    /// read over the account's RUNNING exec session (`super::grid_watch::session_reader` over
    /// `vike_ctrader::transport::connection::live_grids`), never through the door's listing: past its ten-minute keep
    /// that is a one-shot session of its own (a dial, an application auth and an account auth) at every pass.
    /// Installed by the start before its own reads, which go through the reader returned, THIS account's (`start.rs`'s
    /// grid step: a mount of such a venue whose row states no grid starts on these facts once the datahub keeps them).
    /// shortcut: the last account of a venue started is the one the periodic pass reads with; read per account if two
    /// accounts of one venue ever list apart.
    fn read_account_grids(
        &self,
        account: AccountRef,
        tier: AccountTier,
    ) -> super::grid_watch::VenueGridReader {
        if account.venue == Venue::Ctrader {
            use vike_ctrader::transport::connection::live_grids;
            let label = account.label;
            let reader = super::grid_watch::session_reader(move |symbol| {
                let grids =
                    live_grids::read(&label, &[symbol]).map_err(|refusal| refusal.to_string())?;
                grids.of(symbol).map_err(|refusal| refusal.to_string())
            });
            self.grid_cells.read_with(account.venue, reader.clone());
            return reader;
        }
        let lane = Arc::new(self.successor((*self.vars).clone(), self.snapshot().clone()));
        let scope = format!("{}\u{1f}{}\u{1f}{}", account.venue, account.label, tier.as_str());
        let reader = super::grid_watch::account_reader(account.venue, scope, move |symbol| {
            if account.venue == Venue::Fxcm {
                lane.symbol_facts_quoted(account, tier, symbol)
            } else {
                lane.symbol_facts(account, tier, symbol)
            }
        });
        self.grid_cells.read_with(account.venue, reader.clone());
        reader
    }

    /// This lane watching hyperliquid accounts' API-wallet approval (carried by every generation).
    #[must_use]
    pub fn with_agent_watch(mut self, watch: Arc<super::agent_watch::AgentWatch>) -> Self {
        self.agent_watch = Some(watch);
        self
    }

    /// This lane holding the FX venues to the FX week on `clock` (`TradeLaneBridge::fx_clock`; carried by every
    /// generation): the gatewayhub's wall clock, a test's fixed instant.
    #[must_use]
    pub fn with_fx_clock(mut self, clock: Arc<dyn vike_model::Clock + Send + Sync>) -> Self {
        self.fx_clock = Some(clock);
        self
    }

    /// The words an FX venue's new session is refused in while the FX market is closed on this lane's clock; `None`
    /// when it may log in, which every venue always may on a lane with no clock.
    fn fx_closed_words(&self, venue: &str) -> Option<String> {
        let now_ms = self.fx_clock.as_ref()?.now_ms();
        vike_model::Venue::from_word(venue)
            .and_then(|v| vike_venues::session::fx_login_closed_until(v, now_ms))
            .map(vike_venues::session::fx_login_closed_words)
    }

    fn snapshot(&self) -> &TradeLaneSnapshot {
        self.snapshot.as_ref().as_ref().expect("a TradeLaneBridge always holds a snapshot")
    }

    /// **Put a started hyperliquid account under the approval watch** (`agent_watch`): only the signer's
    /// public ADDRESS is derived from the account's key (the key is not kept), and the account is dropped
    /// from the watch once its row no longer says it runs at this tier (the same fresh read the supervised
    /// link asks). ⚠ The predicate lives as long as the watcher thread, so it keeps the snapshot's ROWS
    /// only (`AccountDirectory::without_credentials`): a book of every account's keys held there would
    /// outlive a rotation. Nothing here can fail a start: no watch, no key, or no usable key is a quiet
    /// return.
    pub(crate) fn watch_agent(&self, account: AccountRef, tier: AccountTier) {
        let Some(watch) = &self.agent_watch else { return };
        let accounts = &self.snapshot().accounts;
        let creds = accounts.credentials_for(account.venue.word(), &account.label, tier);
        // No venue rows read: no address, so nothing to watch (the start refuses the same row loudly).
        let urls =
            self.snapshot().venue_settings.get(account.venue.word()).map(VenueSettings::urls);
        let Some(subject) = urls.and_then(|urls| {
            vike_hyperliquid::account::agent_expiry::subject_of(tier, &creds, urls)
        }) else {
            return;
        };
        let (snapshot_rows, rows_now) = (accounts.without_credentials(), self.rows_now.clone());
        let (venue, label) = (account.venue, account.label);
        let name = label.text().unwrap_or("default").to_string();
        watch.watch(super::agent_watch::AgentWatchAccount {
            key: format!("{venue}/{name}/{}", tier.as_str()),
            account: name,
            subject,
            still_runs: Box::new(move || {
                let directory = match &rows_now {
                    Some(read) => read(),
                    None => snapshot_rows.clone(),
                };
                matches!(
                    vike_config::account_arming::account_tier(
                        Some(&directory),
                        venue.word(),
                        &label
                    ),
                    Ok(now) if now == tier
                )
            }),
        });
    }

    /// The snapshot a START reads: this lane's, with the venue's credentials withheld (and, for a
    /// preflight stop, the venue named in `preflight_failed`) when the tradehub asked.
    fn snapshot_for(&self, venue: &str, withhold: Option<Withhold>) -> TradeLaneSnapshot {
        let mut snapshot = self.snapshot().clone();
        if let Some(withhold) = withhold {
            let (kept, _withheld) = snapshot.accounts.without_venue_credentials(venue);
            snapshot.accounts = kept;
            if withhold == Withhold::PreflightFailed {
                snapshot.preflight_failed.insert(venue.to_string());
            }
        }
        snapshot
    }

    /// The currency the dukascopy sidecar STATES for the account (whether or not the mounted pair is quoted in
    /// it: the node's mount fence judges that, `vike_dukascopy::ledger::currency_read`), else `None` and the engine
    /// keeps the label it has. Only a `demo` account has a sidecar. Said at `info` for an old jar: an ordinary
    /// state, and the node's refusal of a foreign-quoted symbol names it again.
    fn dukascopy_account_currency(&self, account: AccountRef, tier: AccountTier) -> Option<String> {
        match self.dukascopy_currency_read(account, tier)? {
            AccountCurrency::Stated(currency) => Some(currency.word().to_string()),
            AccountCurrency::Assumed { why } => {
                tracing::info!(
                    venue = %account.venue, account = account_key(account),
                    "{why}; the engine keeps the ledger label it has and the node refuses a symbol quoted in \
                     another currency"
                );
                None
            }
        }
    }

    /// **The process's currency memory ([`CURRENCY_SAID`]) bound to the credentials this account holds NOW.** Every use
    /// of the memory goes through here, so keys re-pointed under one label to an account in another currency
    /// forget what the old account's venue stated and what was assumed for it ([`AssumedCurrencySaid::bind`]) instead of
    /// answering for the new account until a restart.
    fn said_for(&self, account: AccountRef, tier: AccountTier) -> &'static AssumedCurrencySaid {
        let credentials =
            self.snapshot().accounts.credentials_for(account.venue.word(), &account.label, tier);
        CURRENCY_SAID.bind(account.venue.word(), account_key(account), credentials.fingerprint());
        &CURRENCY_SAID
    }

    /// ctrader's facts: the account-listed arm over its catalog, its per-account facts and its rate guard.
    fn ctrader_listed_facts(
        &self,
        account: AccountRef,
        tier: AccountTier,
        symbol: &str,
        convert: bool,
    ) -> Result<SymbolPropertiesWire, SymbolPropertiesRefusal> {
        self.account_listed_facts::<vike_ctrader::CatalogProviderCtrader>(
            &self.ctrader_facts,
            |label, fingerprint| Some(self.ctrader_rate_guard(label, fingerprint)),
            account,
            tier,
            symbol,
            convert,
        )
    }

    /// oanda's facts: the account-listed arm over its catalog and its per-account facts (its rate is one REST read,
    /// asked with no guard).
    fn oanda_listed_facts(
        &self,
        account: AccountRef,
        tier: AccountTier,
        symbol: &str,
        convert: bool,
    ) -> Result<SymbolPropertiesWire, SymbolPropertiesRefusal> {
        self.account_listed_facts::<vike_oanda::CatalogProviderOanda>(
            &self.oanda_facts,
            |_, _| None,
            account,
            tier,
            symbol,
            convert,
        )
    }

    /// **ctrader's guard in front of one account's rate asks** (each ask is a whole authenticated session): the
    /// account's memory (`ctrader_rates`, keyed by the wire account text and the credentials' fingerprint) hands out a
    /// rate read a moment ago (the order's look and its commit), does not redial a failed ask for a while and caps the
    /// asks in flight (`ctrader_rate_asks`, the hub's).
    fn ctrader_rate_guard(&self, account: &str, fingerprint: Option<u64>) -> RateGuard {
        let memory = self.ctrader_rates.of(account, fingerprint);
        let hub = Arc::clone(&self.ctrader_rate_asks);
        Arc::new(
            move |quote: &str,
                  ask: &mut dyn FnMut() -> Result<(QuoteRate, String), QuoteRateError>| {
                memory.read(&hub, quote, ask)
            },
        )
    }
}
