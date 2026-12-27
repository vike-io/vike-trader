//! **The IG history lane: the one demo-account login, the allowance ledger, the pace, the presence
//! probe, the startup line and the spec the gatewayhub's credentialed kline engine runs them through** —
//! decision 0194, which generalises decision 0097's OANDA lane to a venue whose history needs a LOGIN.
//! MOVED from the gatewayhub's `transport::ig` (owner ruling of 2026-11-12: one-venue code lives in its
//! venue's bridge); the engine is `crates/vike-gatewayhub/src/rest/credentialed_klines.rs`'s
//! `CredentialedKlinesLane` and the contract `vike_bridge_core::credentialed_klines`. The source it
//! dispatches is [`KlineSourceIg`] (the fetch half, store-free); this file is what only the gatewayhub, the
//! one process that holds the account's fields, may do for it.
//!
//! # The credential, and what the lane may do with it
//!
//! IG's history needs THREE fields of one account — `API_KEY`, `IDENTIFIER`, `PASSWORD`
//! (`crate::config::FIELDS`) — and a logged-in session. The fields are those of the ONE ACTIVE
//! unlabelled ig account at tier `demo` ([`VENUE`], `DEMO_TIER`), read through
//! `vike_secrets::CredentialStore::account_field`, the narrowest read the store offers, once per
//! CONNECTION (a connection is a request: the engine builds ONE source per connection and drops it
//! with the connection) and only when a LOGIN is needed, kept in a [`Redacted`] memo born with that
//! source. The logged-in session itself is the PROCESS's, one for every request ([`SessionCache`]:
//! reused while it is used, logged out after twenty idle minutes and at a clean shutdown), so a field
//! stored or changed while a session is held takes effect after that idle time. No credential NAME is
//! composed, a `live` account is never read, and the gateway is the demo gateway row
//! (`crate::config::ig_rest_base` over ig's `venue_url` rows, looked up once when the spec is built; a
//! missing row fails every fetch as `Fetch`, naming it).
//!
//! ⚠ **IG offers no read-only key, so a demo session CAN place demo orders.** This lane is read-only
//! by construction and by a gate, not by IG: it serves the credentialed klines fetch only,
//! `crate::history::klines::PricesApi` has one method (`get`), and
//! `crates/vike-ops/tests/venues/collector_dispatch_gate.rs`'s `the_ig_history_lane_only_reads` holds
//! this file and `crates/bridges/ig/src/history/klines.rs` to GET requests and no order builder. A change that
//! adds any write call here reopens decision 0194.
//!
//! ⚠ **Unreadable is not absent.** A store that exists and will not open is
//! [`IgCredentialError::StoreUnreadable`] and `CredentialPresence::Unreadable`, logged, and never
//! folded into the not-configured answer (0097's verdict 6). The error types carry field NAMES by
//! position and no value, so a credential cannot reach an error text by construction.
//!
//! # The allowance ledger
//!
//! IG meters history in points, one per row, against a weekly allowance that every `/prices` answer
//! states (`crate::history::klines::parse_allowance`). [`AllowanceLedger`] is what the gatewayhub believes about
//! it, ONE per process and shared by every IG history fetch, because the pool is the key's and not a
//! request's:
//!
//! * **Every answer teaches it** (`learn`): the server's figure replaces the belief, so spending by
//!   anything else (a manual run, the reconcile reads) is repaired by the next answer.
//! * **It refuses to START a chunk that would leave less than the reserve**
//!   (`crate::history::klines::RESERVE_PERCENT` of the week, rounded up): the refusal is a sentence with the
//!   numbers and the reset
//!   (`crate::history::klines::reserve_stop_words`), and nothing is asked of IG for that chunk.
//! * **It paces**: one request per `crate::history::klines::PACE` (six seconds, ten a minute, a third of IG's
//!   documented thirty non-trading requests a minute per account), in turn, whichever fetch asks; the
//!   wait asks the fetch's cancel flag every 200 milliseconds.
//! * **It remembers a wall**: a `403` allowance refusal blocks the next requests locally until the
//!   window resets (the weekly allowance) or for a minute (the per-minute ceilings), so no later chunk
//!   or fetch walks into it again.
//! * **It is asked BEFORE the login** (`precheck`: the wall, the reserve, without taking a turn), so a
//!   known refusal costs no login; and **it holds a refused login off for five minutes**
//!   (`login_failed`), because IG documents a lockout on repeated failed logins and the trading side's
//!   own re-login shares the account. A login that worked (`bind`) clears the hold.
//! * **It is keyed by IG's account id** (public, never a credential): `bind` forgets everything when
//!   the logged-in account is another, which is how a rotated credential starts a clean ledger.
//!
//! What the operator reads is in the refusal sentences and, once a request ends, one `info` line with
//! the points left and when the week resets ([`AllowanceLedger::summary`]). A field on the wire's
//! `BackfillDone` that carried it would be a shared wire change and is not built.

use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use vike_bridge_core::connection_memo::{ConnectionMemo, Redacted};
use vike_bridge_core::credentialed_klines::{CredentialedKlinesSource, CredentialedKlinesSpec};
use vike_data::source::SourceError;
use vike_marketdata::Bar;
use vike_model::AccountTier;
use vike_model::CredentialPresence;
use vike_model::accounts::account_keys::AccountLabel;
use vike_venues::venue_urls::{UrlRefusal, VenueUrls};

use crate::config::{FIELDS, IgConfig, ig_rest_base};
use crate::history::klines::{
    Allowance, AllowanceGate, ConfigProvider, KlineSourceIg, SessionCache,
};
use crate::refusals::RefusalIgHistory;
use crate::transport::IgErrorCode;

/// The venue whose demo account holds the credential.
pub const VENUE: vike_model::Venue = vike_model::Venue::Ig;

/// The account's tier: IG's demo gateway is the account at tier `demo`. A `live` account is never
/// read, and the lane's host is the demo host.
pub(crate) const DEMO_TIER: AccountTier = AccountTier::Demo;

/// How long a per-minute ceiling (`error.public-api.exceeded-api-key-allowance` and its account
/// sibling) blocks the next requests locally: a minute for the ceiling to refill and five seconds'
/// margin.
const PER_MINUTE_CEILING_HOLD_MS: i64 = 65_000;

/// How long the weekly allowance blocks when IG refused it and no reset instant is known: an hour.
const UNKNOWN_RESET_HOLD_MS: i64 = 3_600_000;

/// How long a login IG refused holds the next login off locally: five minutes. IG documents a lockout on
/// repeated failed logins, and the trading side's own re-login shares the account.
const LOGIN_REFUSED_HOLD_MS: i64 = 300_000;

/// How often a wait for the pace asks whether the fetch was cancelled.
const CANCEL_SLICE: Duration = Duration::from_millis(200);

// ── the credential ─────────────────────────────────────────────────────────────────────────────

/// Why the three fields could not be had. Names by position only: no value is in scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IgCredentialError {
    /// Which of the three fields (`FIELDS`' order) are absent or blank on the demo account,
    /// or all of them when no account or no store holds them.
    NotConfigured([bool; 3]),
    /// The store exists and will not open.
    StoreUnreadable,
}

/// The account in words, for a log line or a refusal: which account, never a value.
fn demo_account_words() -> String {
    format!("the ACTIVE unlabelled {VENUE} account at tier `{DEMO_TIER}`")
}

/// The names of the fields flagged absent, `IDENTIFIER, PASSWORD`.
fn missing_words(absent: [bool; 3]) -> String {
    let names: Vec<&str> =
        FIELDS.iter().zip(absent).filter(|(_, gone)| *gone).map(|(field, _)| *field).collect();
    names.join(", ")
}

/// The refusal an absent or unreadable credential earns, naming the fix. Words and field names only.
fn refusal_words(e: IgCredentialError) -> RefusalIgHistory {
    let account = demo_account_words();
    let all = FIELDS.join(", ");
    match e {
        IgCredentialError::NotConfigured(absent) => {
            RefusalIgHistory::CredentialMissing { all, account, missing: missing_words(absent) }
        }
        IgCredentialError::StoreUnreadable => {
            RefusalIgHistory::CredentialStoreUnreadable { account, all }
        }
    }
}

/// The `error!` an unreadable store earns on the lane's reads.
fn log_store_unreadable(e: &vike_secrets::StoreReadError) {
    tracing::error!(
        error = %e,
        "the credential store could not be read for the IG history lane's demo account; a \
         credentialed fetch for ig is refused, and it is NOT the same as the fields being absent"
    );
}

/// **The demo account's three fields as an [`IgConfig`]**, read through
/// `vike_secrets::CredentialStore::account_field` — one field of one account row each, and nothing
/// else. `pub(crate)`: the result holds the password, and a `pub` here is a function any dependent crate
/// could call to bypass the [`Redacted`] memo. A store with no location holds nothing; a field that is
/// absent or blank is flagged; a store that exists and will not open is
/// [`IgCredentialError::StoreUnreadable`], logged. `rest_base` is the demo gateway, as the lane
/// looked it up (`ig_rest_base` at `DEMO_TIER`).
pub(crate) fn read_ig_history_config(
    store: &vike_secrets::CredentialStore,
    rest_base: &str,
) -> Result<IgConfig, IgCredentialError> {
    if store.location().is_none() {
        return Err(IgCredentialError::NotConfigured([true; 3]));
    }
    let mut values: [Option<vike_model::secret::Secret<String>>; 3] = [None, None, None];
    for (slot, field) in values.iter_mut().zip(FIELDS) {
        match store.account_field(VENUE.word(), &AccountLabel::Default, DEMO_TIER, field) {
            Ok(value) => *slot = value,
            Err(e) => {
                log_store_unreadable(&e);
                return Err(IgCredentialError::StoreUnreadable);
            }
        }
    }
    let [api_key, identifier, password] = values;
    match (api_key, identifier, password) {
        (Some(api_key), Some(identifier), Some(password)) => Ok(IgConfig {
            api_key,
            identifier,
            password,
            rest_base: rest_base.to_string(),
            // The history lane reads prices, not an account's money: the rule picks the account.
            account_pin: None,
            // The spec puts its own clock on each connection's copy (`CredentialedKlinesSpecIg::with_fx_clock`).
            fx_clock: None,
        }),
        (api_key, identifier, password) => Err(IgCredentialError::NotConfigured([
            api_key.is_none(),
            identifier.is_none(),
            password.is_none(),
        ])),
    }
}

/// **Whether the IG history lane's credential is STORED — a presence word, never a value.** Present
/// only when ALL THREE fields are non-blank on the demo account (one boolean per field, computed by
/// SQLite; no value becomes a Rust value in this process), so this word cannot say the lane is armed
/// when the lane then refuses. No settings directory is `Absent`; a store that exists and will not
/// read is `Unreadable`, logged, and never folded into `Absent`.
pub fn ig_history_presence(store: &vike_secrets::CredentialStore) -> CredentialPresence {
    let presence =
        store.account_fields_presence(VENUE.word(), &AccountLabel::Default, DEMO_TIER, &FIELDS);
    if presence == CredentialPresence::Unreadable {
        tracing::error!(
            "the credential store could not be read for the IG history lane's demo account; a \
             credentialed fetch for ig is refused, and it is NOT the same as the fields being absent"
        );
    }
    presence
}

/// The startup line that says whether the IG history lane is ARMED, from the presence word alone (the
/// lane's own read never runs at startup, so no value is ever in scope). The prefix `ig history lane:`
/// is what an operator greps.
pub fn ig_history_lane_line(settings_dir: Option<&Path>, presence: CredentialPresence) -> String {
    let account = demo_account_words();
    let all = FIELDS.join(", ");
    match (settings_dir, presence) {
        (None, _) => format!(
            "ig history lane: not armed — this daemon resolved no settings directory, so there is \
             no credential store to hold {all} of {account}, and a credentialed fetch for ig is \
             refused"
        ),
        (Some(_), CredentialPresence::Present) => format!(
            "ig history lane: ARMED — {all} of {account} are present in this daemon's credential \
             store. They are read when a login is needed (a connection's first FetchCredentialed \
             for ig, or the first after the session has been idle {} minutes; that request needs the \
             Control key). ONE session is logged in on IG's DEMO gateway and shared by every fetch, \
             and only prices are read through it (decision 0194). IG's weekly historical-data \
             allowance is counted here: {} percent of it is never spent, one request is capped at \
             {} percent of it, a window is refused above {} percent of the week, only 1h and 1d \
             bars are served, and requests are paced at one every {} seconds",
            crate::history::klines::SESSION_IDLE.as_secs() / 60,
            crate::history::klines::RESERVE_PERCENT,
            crate::history::klines::REQUEST_SHARE_PERCENT,
            vike_catalog::IG_WINDOW_SHARE_PERCENT,
            crate::history::klines::PACE.as_secs()
        ),
        (Some(_), CredentialPresence::Unreadable) => format!(
            "ig history lane: UNKNOWN — the credential store could not be read (the error above \
             names it), so whether {all} of {account} are stored cannot be told, and a credentialed \
             fetch for ig is refused until it can be. This is not the same as the fields being \
             absent"
        ),
        (Some(_), _) => format!(
            "ig history lane: not armed — {all} of {account} are not all present in this daemon's \
             credential store, so a credentialed fetch for ig is refused naming the missing \
             field. On THIS box, `vike-trader secrets set --id <ID> <FIELD>` stores one \
             (`vike-trader account ls` lists the rows; `vike-trader account add --venue \
             {VENUE} --tier {DEMO_TIER} --no-label` creates the account). The fields are read per \
             connection, so there is nothing to restart"
        ),
    }
}

// ── the ledger ─────────────────────────────────────────────────────────────────────────────────

/// What the ledger last heard, and when (epoch-ms on this daemon's clock).
#[derive(Debug, Clone, Copy)]
struct Seen {
    allowance: Allowance,
    at_ms: i64,
}

/// A wall IG answered with: until when requests are refused locally, and the refusal to refuse with.
#[derive(Debug)]
struct Blocked {
    until_ms: i64,
    words: RefusalIgHistory,
}

/// The ledger's one cell. IG's account id is public (the trade side logs it); the credentials are not
/// here.
#[derive(Debug, Default)]
struct Cell {
    account: Option<String>,
    seen: Option<Seen>,
    blocked: Option<Blocked>,
    /// A login IG refused: until when no new login is tried. Cleared by a login that worked (`bind`).
    login_hold: Option<Blocked>,
}

/// **What this daemon believes about IG's historical-data allowance**: see the module doc. One per
/// process, owned by the [`CredentialedKlinesSpecIg`] and shared by every connection's source through
/// [`AllowanceGate`].
#[derive(Debug)]
pub struct AllowanceLedger {
    pace: Duration,
    now_ms: fn() -> i64,
    cell: Mutex<Cell>,
    /// The instant the next request may be sent: each admission takes the later of now and this, then
    /// moves it one pace on, so requests leave in turn whichever fetch asks.
    next_slot: Mutex<Instant>,
}

impl Default for AllowanceLedger {
    fn default() -> Self {
        Self::new()
    }
}

impl AllowanceLedger {
    /// The production ledger: IG's pace ([`crate::history::klines::PACE`]) on the wall clock.
    pub fn new() -> Self {
        Self::with(crate::history::klines::PACE, vike_model::now_ms)
    }

    /// A ledger at `pace` reading "now" from `now_ms` — a suite's way to stand on a reset instant or to
    /// not wait six seconds.
    pub fn with(pace: Duration, now_ms: fn() -> i64) -> Self {
        // The first request waits for nothing: the slot starts one pace in the past.
        let first = Instant::now().checked_sub(pace).unwrap_or_else(Instant::now);
        Self { pace, now_ms, cell: Mutex::new(Cell::default()), next_slot: Mutex::new(first) }
    }

    fn cell(&self) -> MutexGuard<'_, Cell> {
        self.cell.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The last allowance an answer stated and the epoch-ms it was heard at, if any.
    pub fn last_seen(&self) -> Option<(Allowance, i64)> {
        self.cell().seen.map(|seen| (seen.allowance, seen.at_ms))
    }

    /// The closing line of a request, in words: how many points are left and when the week resets.
    /// `None` until an answer has been heard.
    pub fn summary(&self) -> Option<String> {
        let (allowance, at_ms) = self.last_seen()?;
        Some(format!(
            "ig history request ended. IG allowance left: {} of {} points. {}",
            allowance.remaining,
            allowance.total,
            crate::history::klines::reset_sentence(Some((at_ms, allowance.resets_in_s)))
        ))
    }

    /// The refusal rules, judged now and without waiting: a wall IG answered with, or a chunk that
    /// would leave less than the reserve. With nothing heard yet (the first read has not happened)
    /// there is nothing to refuse on.
    fn check(&self, points: u32, what: &str) -> Result<(), SourceError> {
        let now = (self.now_ms)();
        let cell = self.cell();
        if let Some(blocked) = &cell.blocked
            && now < blocked.until_ms
        {
            return Err(SourceError::Fetch(blocked.words.carried()));
        }
        let Some(seen) = cell.seen else { return Ok(()) };
        let allowance = seen.allowance;
        let resets_at = seen.at_ms.saturating_add(
            i64::try_from(allowance.resets_in_s.saturating_mul(1000)).unwrap_or(i64::MAX),
        );
        // A window that has reset is a full one; the next answer says so for certain.
        let remaining = if now >= resets_at { allowance.total } else { allowance.remaining };
        if remaining.saturating_sub(points)
            < crate::history::klines::reserve_points(allowance.total)
        {
            return Err(SourceError::Fetch(
                crate::history::klines::reserve_stop_words(
                    what,
                    points,
                    &Allowance { remaining, ..allowance },
                    Some((seen.at_ms, allowance.resets_in_s)),
                )
                .carried(),
            ));
        }
        Ok(())
    }

    /// Take the next slot and wait for it, asking `stop` every [`CANCEL_SLICE`].
    fn wait_for_pace(&self, stop: &dyn Fn() -> bool) -> Result<(), SourceError> {
        let slot = {
            let mut next = self.next_slot.lock().unwrap_or_else(PoisonError::into_inner);
            let slot = (*next).max(Instant::now());
            *next = slot + self.pace;
            slot
        };
        loop {
            if stop() {
                return Err(SourceError::Fetch(RefusalIgHistory::CancelledWaiting.carried()));
            }
            let now = Instant::now();
            if now >= slot {
                return Ok(());
            }
            std::thread::sleep((slot - now).min(CANCEL_SLICE));
        }
    }
}

impl AllowanceGate for AllowanceLedger {
    fn bind(&self, account_id: &str) {
        let mut cell = self.cell();
        if cell.account.as_deref() != Some(account_id) {
            *cell = Cell { account: Some(account_id.to_string()), ..Cell::default() };
        }
        // A login worked: whatever hold a refused one set is gone.
        cell.login_hold = None;
    }

    /// Before the login: a login IG refused a moment ago, a wall it answered with, a chunk that would
    /// leave less than the reserve — refused without a turn of the pace.
    fn precheck(&self, points: u32, what: &str) -> Result<(), SourceError> {
        let now = (self.now_ms)();
        {
            let cell = self.cell();
            if let Some(hold) = &cell.login_hold
                && now < hold.until_ms
            {
                return Err(SourceError::Fetch(hold.words.carried()));
            }
        }
        self.check(points, what)
    }

    fn login_failed(&self, why: &str) {
        let now = (self.now_ms)();
        let words = RefusalIgHistory::LoginHeld {
            why: why.to_string(),
            minutes: LOGIN_REFUSED_HOLD_MS / 60_000,
        };
        let until_ms = now.saturating_add(LOGIN_REFUSED_HOLD_MS);
        self.cell().login_hold = Some(Blocked { until_ms, words });
    }

    /// Refuse at once what is already known to be refused, wait for the pace, and judge again on what
    /// the wait may have taught: another fetch's answer can arrive while this one waits its turn.
    fn admit(&self, points: u32, what: &str, stop: &dyn Fn() -> bool) -> Result<(), SourceError> {
        self.check(points, what)?;
        self.wait_for_pace(stop)?;
        self.check(points, what)
    }

    fn learn(&self, allowance: Allowance) {
        let at_ms = (self.now_ms)();
        let mut cell = self.cell();
        cell.seen = Some(Seen { allowance, at_ms });
        // An answer arrived: whatever wall was remembered is gone.
        cell.blocked = None;
    }

    fn exhausted(&self, code: &IgErrorCode) -> RefusalIgHistory {
        let now = (self.now_ms)();
        let mut cell = self.cell();
        let last = cell.seen.map(|seen| (seen.at_ms, seen.allowance.resets_in_s));
        let words = crate::history::klines::exhausted_words(code, last);
        let until_ms = if *code == IgErrorCode::ExceededAccountHistoricalDataAllowance {
            last.map_or(now.saturating_add(UNKNOWN_RESET_HOLD_MS), |(at_ms, resets_in_s)| {
                at_ms.saturating_add(
                    i64::try_from(resets_in_s.saturating_mul(1000)).unwrap_or(i64::MAX),
                )
            })
        } else {
            now.saturating_add(PER_MINUTE_CEILING_HOLD_MS)
        };
        cell.blocked = Some(Blocked { until_ms, words: words.clone() });
        words
    }
}

// ── the spec ───────────────────────────────────────────────────────────────────────────────────

/// `KlineSourceIg` as a connection's source: its fetch asks the request's cancel flag while it waits for the
/// pace and before each request of a chunk.
impl CredentialedKlinesSource for KlineSourceIg {
    fn fetch_until(
        &self,
        symbol: &str,
        interval: &str,
        start_ms: i64,
        end_ms: i64,
        stop: &dyn Fn() -> bool,
    ) -> Result<Vec<Bar>, SourceError> {
        KlineSourceIg::fetch_until(self, symbol, interval, start_ms, end_ms, stop)
    }
}

/// How the spec builds a connection's source around its credential provider and the process's ledger:
/// `KlineSourceIg::new` in production, a scripted source in a suite.
pub type SourceFor = Arc<
    dyn Fn(ConfigProvider, Arc<dyn AllowanceGate>) -> Box<dyn CredentialedKlinesSource>
        + Send
        + Sync,
>;

/// The memo a connection keeps the three fields in: read once, the answer kept (an error included),
/// dropped with the connection. Its error half carries field names and no value.
type ConfigMemo = ConnectionMemo<Redacted<IgConfig>, IgCredentialError>;

/// What one connection holds for the IG lane: the source (which holds the credential provider, the
/// memo inside it, and the logged-in session once the first fetch has logged in) and the ledger it
/// reports to.
///
/// The memo is reachable from the provider alone — the OANDA lane's cycle rule, for the same reason:
/// the memo holds neither the source nor this, so dropping the connection drops the source (and its
/// session lease), then the provider, then the fields.
struct ConnectionSource {
    source: Box<dyn CredentialedKlinesSource>,
    ledger: Arc<AllowanceLedger>,
}

impl CredentialedKlinesSource for ConnectionSource {
    fn fetch_until(
        &self,
        symbol: &str,
        interval: &str,
        start_ms: i64,
        end_ms: i64,
        stop: &dyn Fn() -> bool,
    ) -> Result<Vec<Bar>, SourceError> {
        self.source.fetch_until(symbol, interval, start_ms, end_ms, stop)
    }
}

impl Drop for ConnectionSource {
    /// A request ends when its connection closes: say what the week has left, once.
    fn drop(&mut self) {
        if let Some(line) = self.ledger.summary() {
            tracing::info!("{line}");
        }
    }
}

/// **The credentialed kline lane's spec for IG**: the store handle (a location and a scope, no value),
/// the demo gateway, the process's one ledger and the way a connection's source is built.
pub struct CredentialedKlinesSpecIg {
    store: vike_secrets::CredentialStore,
    /// The demo gateway (`ig_rest_base` at `DEMO_TIER` over the venue's rows), or why its row was
    /// refused: then every fetch is refused with those words, before the store is read.
    rest_base: Result<String, UrlRefusal>,
    ledger: Arc<AllowanceLedger>,
    source_for: SourceFor,
    /// The FX login gate's clock every login of the lane reads (`IgConfig::fx_clock`); `None` is no gate.
    fx_clock: Option<Arc<dyn vike_model::Clock + Send + Sync>>,
}

impl CredentialedKlinesSpecIg {
    /// The production spec: `KlineSourceIg` around each connection's provider, reading `store`, on the demo
    /// gateway row of `urls` (ig's `venue_url` rows).
    pub fn new(store: vike_secrets::CredentialStore, urls: &VenueUrls) -> Self {
        // The process's ONE logged-in session: every connection's source logs in through this cache, so
        // a fetch of many calendar-year pieces shares a session instead of opening one per piece. It
        // lives as long as the spec (the source builder holds it) and logs the session out on a clean
        // shutdown.
        let sessions = SessionCache::new();
        Self::with_source(
            store,
            urls,
            Arc::new(
                move |config: ConfigProvider,
                      gate: Arc<dyn AllowanceGate>|
                      -> Box<dyn CredentialedKlinesSource> {
                    Box::new(KlineSourceIg::new(config, gate, &sessions))
                },
            ),
        )
    }

    /// A spec whose source is built by `source_for` — the seam a suite scripts a source through, so
    /// the REAL memo, the REAL store read, the REAL ledger and the REAL engine are under test with no
    /// IG host.
    pub fn with_source(
        store: vike_secrets::CredentialStore,
        urls: &VenueUrls,
        source_for: SourceFor,
    ) -> Self {
        let rest_base = ig_rest_base(urls, DEMO_TIER).map(str::to_string);
        let ledger = Arc::new(AllowanceLedger::new());
        Self { store, rest_base, ledger, source_for, fx_clock: None }
    }

    /// The same spec with the FX login gate on `fx_clock`: no login of the lane while the FX market is closed at its
    /// time (the gatewayhub hands its wall clock).
    #[must_use]
    pub fn with_fx_clock(
        mut self,
        fx_clock: Option<Arc<dyn vike_model::Clock + Send + Sync>>,
    ) -> Self {
        self.fx_clock = fx_clock;
        self
    }

    /// The same spec over `ledger` — a suite's ledger (no pace, a fixed clock).
    #[must_use]
    pub fn with_ledger(mut self, ledger: Arc<AllowanceLedger>) -> Self {
        self.ledger = ledger;
        self
    }

    /// The process's ledger.
    pub fn ledger(&self) -> &Arc<AllowanceLedger> {
        &self.ledger
    }

    /// The provider a connection's source asks: the memo's answer, read from the store on the first
    /// ask. It holds the store HANDLE and the memo, never the source. A missing address row is `Fetch`,
    /// as on every venue (`crates/vike-gatewayhub/src/rest/kline_sources.rs`'s `Unbuilt`: adding the row
    /// and restarting cures it), and it holds no IG login off (only IG refusing one does); a
    /// field the store does not hold is `Refused`.
    fn config_provider(&self, memo: &Arc<ConfigMemo>) -> ConfigProvider {
        let store = self.store.clone();
        let rest_base = self.rest_base.clone();
        let (memo, fx_clock) = (Arc::clone(memo), self.fx_clock.clone());
        Arc::new(move || {
            let rest_base =
                rest_base.as_ref().map_err(|e| SourceError::Fetch(e.to_string().into()))?;
            match memo.get_or_read(|| read_ig_history_config(&store, rest_base).map(Redacted::new))
            {
                Ok(config) => {
                    Ok(IgConfig { fx_clock: fx_clock.clone(), ..config.expose().clone() })
                }
                Err(e) => Err(SourceError::Refused(refusal_words(*e).carried())),
            }
        })
    }
}

impl CredentialedKlinesSpec for CredentialedKlinesSpecIg {
    fn venue(&self) -> vike_model::Venue {
        VENUE
    }

    /// Only the measured intervals, whoever asks: the datahub refuses the same ones first, but a client
    /// that dials the gatewayhub directly would otherwise reach the source with a minute series.
    fn admit(&self, interval: &str) -> Result<(), SourceError> {
        if !vike_catalog::ig_interval_admitted(interval) {
            return Err(SourceError::Refused(vike_catalog::ig_unmeasured_words(interval).into()));
        }
        Ok(())
    }

    /// The connection's source, around a provider whose memo is born with it and the process's ledger:
    /// the store is read on the first fetch that gets as far as needing a login (a refusal before it, for
    /// a symbol IG's history does not serve, reads nothing) and never again for this connection. A
    /// cancel is seen while the pace is waited out and before each request of a chunk; never inside a
    /// request.
    fn connection_source(&self) -> Box<dyn CredentialedKlinesSource> {
        let memo = Arc::new(ConfigMemo::default());
        let source = (self.source_for)(
            self.config_provider(&memo),
            Arc::clone(&self.ledger) as Arc<dyn AllowanceGate>,
        );
        Box::new(ConnectionSource { source, ledger: Arc::clone(&self.ledger) })
    }

    fn presence(&self) -> CredentialPresence {
        ig_history_presence(&self.store)
    }

    /// The presence word of the demo account's three fields, asked of the store as booleans — no value
    /// of the three is ever read at startup, so none can reach the line.
    fn startup_line(&self, settings_dir: Option<&Path>) -> (CredentialPresence, String) {
        let presence = ig_history_presence(&self.store);
        (presence, ig_history_lane_line(settings_dir, presence))
    }
}

impl std::fmt::Debug for CredentialedKlinesSpecIg {
    /// The store's location is a path, never a value; the constructor has nothing printable.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CredentialedKlinesSpecIg").finish_non_exhaustive()
    }
}

#[cfg(test)]
#[path = "credentialed_klines_tests.rs"]
mod credentialed_klines_tests;
