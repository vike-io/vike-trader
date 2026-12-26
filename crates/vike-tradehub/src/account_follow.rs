//! **The account watcher: an account follows its `active` flag in the RUNNING tradehub** (decision
//! 0169, slice S1 — a `demo` account is STARTED; slice S2 — an account is STOPPED; slice S3 — a `live`
//! account and a venue the node mounted nothing for are STARTED, and a transient refusal is retried).
//!
//! One named thread (`account-watch`, outside `vike-core`, the shape of `gateway-late-arm`) holds a
//! read-only connection to the settings database and asks `PRAGMA data_version` once a second
//! ([`vike_secrets::StoreWatch`]); the number moves exactly when ANOTHER connection committed, so
//! `vike-trader account activate`, a hand edit and a restored database are all seen, and a
//! commit is never seen half written. On a change it re-reads the account rows, resolves every
//! account through the ONE authority the boot path calls (`vike_config::account_arming::account_tier`)
//! and acts on the difference between what the rows say and what runs. STOPS come first, then starts:
//!
//! * a RUNNING account whose row now says `account inactive` (or whose last non-`paper` row was
//!   deactivated, a `paper` sibling remaining) is STOPPED, in the order of decision 0169 item 4: it is
//!   put on the published NOT RUNNING list FIRST (the control edge then refuses every new order for
//!   it, with the reason), then [`HotAccounts::stop_account`] retires its reconcile leg and tells the
//!   core to cancel its OWN resting orders, begin its client's detach and tombstone its engine. A
//!   position it holds is NOT closed and NOT hidden: it is named in the reason ("position open at
//!   venue") and logged at `error`. The account stays stopped until its answer changes, and a later
//!   start appends a new engine;
//! * an account whose row says it runs and that has no engine is STARTED, one at a time, through
//!   [`HotAccounts::start_account`] (the code startup runs for an account, over a fresh arming
//!   table): the engine joins the running core, the account's reconcile leg joins the driver, and the
//!   published NOT RUNNING list loses it;
//! * a `live` account is started through the SAME gates as boot (`HotAccounts::start_account`'s module
//!   doc lists them), and a `live` start with `flags.tradehub_live` off is refused
//!   (`ArmingBlock::LiveSwitchOff`) here, where the start is decided;
//! * a refusal is that one account NOT RUNNING with its reason, said at `ARMING:`, and never a panic,
//!   a refused node or a restart. A refusal that is only a matter of time is **retried with a
//!   backoff** ([`poll_ladder`]: [`FIRST_POLL`] doubling to `MAX_POLL`, the late arm's own pauses): the gatewayhub
//!   that did not answer (`gatewayhub unavailable`, also an account the node booted without for want
//!   of it: the late-arm restart is not ordered for those any more, decision 0169 item 9), and an
//!   `adapter failed` within [`LEASE_CLOSE_GRACE`] of this watcher's own stop of the same account (its
//!   old lease was still closing, so switching an account off and on within seconds works), and an account whose
//!   venue could not be reached at its adapter start or whose SDK is not up (`venue unreachable`, `SDK not loaded`:
//!   an IB Gateway that was down), at the boot or later, until it starts: it joins the running core by itself, its
//!   mounts (halted on its placeholder meanwhile, decision 0305's ruling 3) following it with the book the boot held for
//!   it, when its venue connects (owner 2026-11-15; a node of
//!   such accounts alone starts with no engine, `vike_core::spawn_core_without_accounts`). [`is_transient`] is the
//!   one list. A REFUSAL (`adapter failed`: a key the venue declined; `preflight failed`) is said once and parks. Any other
//!   refusal stands until the rows change or the gatewayhub says what that start reads has moved (a key
//!   corrected with `vike-trader secrets set`, a venue setting, a flag: [`AccountFollowWatcher::follow_key_changes`]), and
//!   then that account is asked again once: nothing loops on it;
//! * **an account of an FX venue the gatewayhub did not start because the FX market is closed**
//!   (`ArmingBlock::FxMarketClosed`, owner ruling 2026-11-13: no login while it is closed) is NOT RUNNING with the
//!   words that name the open, and is asked again ONCE, at that open ([`fx_retry_due`]), never on a backoff; one the
//!   boot met closed is seeded the same way;
//! * a RUNNING account whose row now states ANOTHER tier (`demo` to `live`, a `paper` row left alone beside
//!   a deactivated `demo` one, ...) is STOPPED the same way and STARTED again at the tier the row states, in
//!   the same pass (decision 0169 item 11, slice S4): the stop's cancel of its own resting orders and the
//!   close of its session come first, the start crosses every gate a start crosses, and a refusal is that
//!   account NOT RUNNING with its reason, never the old tier and never a stand-in;
//! * **a RUNNING account whose row is RENAMED is the SAME account** (`AccountFollowWatcher::follow_renames`, keyed by the row's
//!   id): it keeps its one engine and its one lease under the label it started with, nothing is started under the
//!   new label (the gatewayhub keys a session by `(venue, label)`, so that would be a second session and a second
//!   engine on the same keys), and the row's answer under the new label still stops it or changes its tier. The new
//!   label takes effect at the account's next stop and start; said once at `warn`;
//! * what is not followed yet is REPORTED, never ignored (item 11): an account whose price feed was not wired
//!   at boot (that venue still waits for the late-arm restart), and a RUNNING account whose row was deleted
//!   or stopped answering (an unreadable table is never taken for "no accounts") — each an `error` line
//!   saying so, once;
//! * **a key changed under a RUNNING account is never a stop of the account here** (owner ruling 2026-10-17:
//!   stopping the account cancels its resting orders). The credential verbs tell the running gatewayhub instead
//!   (decision 0287, the owner's ruling of 2026-11-16), which reconnects that account's adapter alone: this watcher
//!   sees nothing of it but its lease dropping once and its client's re-teaching. What no verb told (a hand edit, a
//!   restored database, a verb that could not reach the gatewayhub) is a WARNING: the
//!   gatewayhub, which alone holds the key values (this tradehub reads none), fingerprints the
//!   key set each adapter started with and names the accounts whose key in the database differs; the
//!   watcher asks on every change of the rows, lists them in the observe frame (`CoreSnapshotWire::key_changed`)
//!   and in one `ARMING:` line, and drops the entry when the account stops or starts anew.
//!
//! * **a lane twin (binance's `PERP`, derived from the default account's row while it states a margin leverage)
//!   whose row vanished is kept UP while it holds a position or an order, and stopped once it is flat**
//!   (`AccountFollowWatcher::follow_lane_twins`): the stop would cancel its protection and leave the position with
//!   nothing watching and no vike path to close it.
//!
//! * **an account whose venue stated its currency AFTER the engine was started without it is stopped and started
//!   again, when it holds nothing** (`AccountFollowWatcher::remount_asked`, asked by the lease's worker through
//!   `venue_backend::gateway::late_currency::request_remount`; no row changed): the engine was anchored to an assumed
//!   currency on the mount its row states, and the start that follows moves the mount (fxcm's GBP account: `EURGBP`)
//!   exactly as a boot would. A position or a live order makes it ONE `warn!` and changes nothing.
//!
//! * **an OPERATOR may restart ONE account** (decision 0314, `vike-trader trade account restart`, the door's
//!   `server::account_restart` handing it over through [`ask_restart`]): a NOT RUNNING account is asked again NOW
//!   whatever parked it; a RUNNING one has its venue SESSION restarted over its own lease (nothing cancelled, its
//!   engine and strategies untouched), or with `--engine` its ENGINE stopped and started again only while it holds
//!   nothing ([`AccountFollowWatcher::restart_asked`]). It arms nothing: an account its rows do not run is refused.
//!
//! A writer that already knows it committed (the account-administration verbs of the observe server) may
//! [`kick`] the thread so the row is followed within one slice instead of one poll; the row stays the one
//! authority and the poll stays the only trigger a hand edit has.
//!
//! The decision (what is wanted, what runs, what to say) is a plain state machine over the `AccountFollowWorld`
//! trait, so the boundary cases are tests with a scripted world; `AccountFollowWorldLive` is the production one.
//! The late arm stays the fallback for the price feeds of a venue (`late_arm.rs`).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use vike_config::account_arming::{account_tier, known_accounts};
use vike_execution::ArmingNotRunningView;
use vike_model::AccountTier;
use vike_model::ArmingBlock;
use vike_model::accounts::account_keys::{AccountLabel, AccountNamed, AccountRef};
use vike_secrets::account_directory::AccountDirectory;
use vike_tradehub_client::wire::KEY_CHANGED_WARNING;
use vike_tradehub_core::{
    ArmingNotRunning, HotAccountStart, HotAccountStop, HotAccounts, ReconcileLegChange,
    VenueBackend,
};
use vike_venues::reconnect::ReconnectBackoff;

use crate::late_arm::{FIRST_POLL, poll_ladder};
use crate::refusals::{
    NotRunningWrapped, RefusalTradehubAccountRestart, RefusalTradehubNotRunning,
};
use crate::server::symbol_admission::account_of;
use crate::venue_backend::gateway::trade_lease_registry::{
    TradeLeaseRegistry, rows_arm_a_cap, rows_state_cash,
};

mod boot;
mod follow;
mod keys;
mod remount;
mod restart;
mod rows;
mod start_door;
mod start_guards;
mod stop_reasons;
mod stops;
mod twins;
mod world;

use rows::{
    AccountFollowTarget, AccountFollowTwin, configured_accounts, real_twin_label_keys,
    route_key_of_row, wanted_accounts,
};
use start_door::{await_first_balance, start_with_cap, warm_twin_price};
use start_guards::StartGuards;
use stop_reasons::{
    AccountStop, StopWords, holds_something, lane_twin_stopped_why, live_orders_of, open_positions,
    remount_held_key, with_positions,
};
use world::{AccountFollowKeyAnswer, AccountFollowWorld};

/// How often the rows are asked whether another connection committed. A constant of the watcher, not
/// a setting (decision 0169 item 3): `data_version` is a header read, and the worst-case delay of a
/// start is one tick.
pub const POLL: Duration = Duration::from_secs(1);

/// How long after this watcher stopped an account a refusal of its start as `adapter failed` is taken
/// for the old lease still closing and retried: the client's own goodbye bound is 3 s
/// (`vike_gatewayhub_client::trade::STOP_BOUND`), and a gatewayhub that fences the old connection first
/// adds its fence, so the grace is ten times that. Past it the refusal is the venue's own and stands
/// until the rows change.
pub const LEASE_CLOSE_GRACE: Duration = Duration::from_secs(30);

/// How finely the thread watches its stop flag between polls.
const SLICE: Duration = Duration::from_millis(100);

/// How long a stop waits for the venue to answer the cancels of the account's resting orders before it
/// closes the lease anyway: longer than the lease's own ack drain (2 s), so a healthy venue always settles
/// inside it, and short enough that a dead one does not hold the other accounts' follow for long.
const CANCEL_SETTLE: Duration = Duration::from_secs(5);

/// How often a stop looks at the published snapshot while it waits.
const SETTLE_POLL: Duration = Duration::from_millis(50);

/// A maker of backends over a FRESH arming table (the gatewayhub is asked again, now), for a start of
/// an account the boot table did not know. `VenueBackendFactoryGateway`'s; `None` for a backend that cannot follow.
pub type AccountFollowBackend =
    Box<dyn Fn(AccountDirectory, HashSet<String>) -> Arc<dyn VenueBackend> + Send + Sync>;

/// The settings database as the watcher sees it: a commit counter and the account rows.
pub struct AccountFollowRows {
    /// Opened BEFORE the boot read the account rows, so a commit made while the node was assembling is
    /// reported by the first poll instead of being lost between the boot's read and the watch.
    pub watch: vike_secrets::StoreWatch,
    /// The account rows now (the boot's own reader, so the two cannot disagree about what a row is).
    pub read: Box<dyn Fn() -> AccountDirectory + Send>,
}

/// Everything the watcher needs, assembled by the live mount.
pub struct AccountFollowParts {
    /// What starts one more account in the core.
    pub hot: HotAccounts,
    /// The rows to follow.
    pub rows: AccountFollowRows,
    /// A maker of fresh backends; `None` = this mount cannot follow (an in-process backend), and every
    /// start is reported as a restart.
    pub fresh_backend: Option<AccountFollowBackend>,
    /// The venues the mount withholds exec credentials from (`data_only`): applied to the rows of
    /// every start as the boot applied them.
    pub data_only: HashSet<String>,
    /// What the start wired for the price feeds, shared with the late feeds (`crate::late_feeds`, decision 0314): a
    /// venue whose feed WAITS is a transient refusal the watcher asks again until the feed joins, a venue a cap
    /// refused keeps the restart, and Hyperliquid's network decides a `live` start ([`hyperliquid_feed_refusal`](start_guards::hyperliquid_feed_refusal)).
    pub feeds: Arc<crate::late_feeds::FeedGuards>,
    /// The reconcile driver's leg mailbox; `None` when reconcile is off.
    pub reconcile_legs: Option<Sender<ReconcileLegChange>>,
    /// The accounts the node did not run at boot, with why: the list the watcher keeps current.
    pub not_running: Vec<ArmingNotRunningView>,
    /// `flags.tradehub_live`, as the mount was booted with it (a restart-class setting): a `live`
    /// account is not started while it is off.
    pub live_switch: bool,
    /// The control door's facts registry (`None` on a mount without one): told what each hot-started
    /// engine's account ceiling is, and when an engine stops, so the door answers for the engine that
    /// runs and not for the boot's rows (`TradeLeaseRegistry::engine_starting`, `TradeLeaseRegistry::engine_stopped`).
    pub facts: Option<Arc<TradeLeaseRegistry>>,
    /// Whether the box-wide `policy.account_positions_value_max` row was set at the boot (the figure every
    /// engine, hot-started ones included, is built under).
    pub policy_cap: bool,
}

/// How often the ERROR for a lane twin that is kept up (it still holds something) is repeated.
const TWIN_HELD_REPEAT: Duration = Duration::from_secs(60);

/// The least time between two ACCEPTED late-currency restarts of one account (`AccountFollowWatcher::remount_asked`). A restart
/// logs the venue out and in again, and a login that meets a transient conflict right after the teardown is started
/// on an assumed currency again, which arms the watch and, when the retry opens the session, asks for another
/// restart: each one refuses the account's orders for the length of a start, so the loop is bounded here.
const REMOUNT_WINDOW: Duration = Duration::from_secs(600);

/// The most late-currency restarts of one account in this process, whatever the time between them.
const REMOUNT_MAX: usize = 3;

/// What the rows say NOW about an account that runs, when that is not "keep running".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Change {
    /// The row went inactive: stop it and leave it stopped until its answer changes.
    Stop,
    /// The row states ANOTHER tier: stop it, then start it at that tier.
    Restart,
}

/// **Does the answer the rows give NOW change an account that runs?** Decision 0169 item 1: `active = 0`
/// stops it. The answer is `AccountInactive` when every row of the account is inactive: a [`Change::Stop`].
/// A different TIER (the row was changed in place, or the last non-`paper` row was deactivated while a
/// `paper` one stays active, or the reverse) is a [`Change::Restart`]: the account runs at the tier its
/// active row states or not at all (decision 0156), so the engine of the old tier goes and one of the new
/// tier is started. Anything else is NOT a change here (a deleted row, an unreadable table, two active
/// tiers): it is reported, and the account keeps running. In particular `NoAccountRow` and
/// `AccountNotInStore` are what an unread or unreadable table answers, and a stop must never be decided on
/// the absence of an answer.
fn change(ran_at: Option<AccountTier>, now: &Result<AccountTier, ArmingBlock>) -> Option<Change> {
    match now {
        Err(ArmingBlock::AccountInactive) => Some(Change::Stop),
        Ok(tier) if ran_at.is_some_and(|ran| ran != *tier) => Some(Change::Restart),
        Ok(_) | Err(_) => None,
    }
}

/// The reason an account is listed with while it restarts at another tier: it is not inactive, it is about
/// to run again. The positions it holds are named for the reason a stop names them.
pub(crate) fn restart_reason(to: AccountTier, open: &[(String, f64)]) -> StopWords {
    let restart = RefusalTradehubNotRunning::TierChanged { to };
    with_positions(restart.reason(), StopWords::Said(restart), open)
}

/// **What an operator's restart of ONE account came to** (decision 0314, `vike-trader trade account restart`): the
/// door's answer, made on this watcher's one thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AccountRestartOutcome {
    /// It was NOT RUNNING, was asked again, and runs now.
    Started,
    /// It was asked again (or its engine stopped to be started again) and does not run: the reason it is listed with.
    NotRunning(String),
    /// Its venue session is restarting over its own lease; its engine, orders and strategies are untouched.
    SessionRestarting,
    /// Its engine was stopped and started again (it held nothing).
    EngineRestarted,
    /// Nothing was done, and why.
    Refused(RefusalTradehubAccountRestart),
}

/// One operator's restart, as the door handed it to the watcher ([`ask_restart`]): the account, whether its ENGINE is
/// restarted too, and where the answer goes (a door that stopped waiting has dropped the other end).
pub(crate) struct AccountRestartAsk {
    pub(crate) key: AccountRef,
    pub(crate) engine: bool,
    pub(crate) answer: std::sync::mpsc::Sender<AccountRestartOutcome>,
}

/// The restarts the door handed over and the watcher has not taken yet. Process-wide, like [`KICK`]: one tradehub
/// runs one watcher, and the door holds no handle to it.
static RESTARTS: std::sync::Mutex<Vec<AccountRestartAsk>> = std::sync::Mutex::new(Vec::new());

/// Whether a watcher thread follows the rows in this process ([`spawn`] sets it, its end clears it): a restart asked of a
/// node with none (a paper-only node, a mount that cannot follow the rows) is refused in words, never left waiting.
static FOLLOWING: AtomicBool = AtomicBool::new(false);

/// **Hand ONE account's restart to the running watcher** (decision 0314) and wake it; the answer arrives on the
/// returned channel once the watcher has acted (a start may take as long as a venue login and its first balance).
/// `None` when no watcher follows the rows in this process.
pub(crate) fn ask_restart(
    key: AccountRef,
    engine: bool,
) -> Option<std::sync::mpsc::Receiver<AccountRestartOutcome>> {
    if !FOLLOWING.load(Ordering::Acquire) {
        return None;
    }
    let (answer, receiver) = std::sync::mpsc::channel();
    RESTARTS.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(AccountRestartAsk {
        key,
        engine,
        answer,
    });
    kick();
    Some(receiver)
}

/// The venues whose re-teaching after a session restart rebuilds nothing of the bridge's order map, so a resting order's
/// cancel would answer "no venue order id" afterwards (`venue_backend::gateway::reteach`'s module doc, step 2): a session
/// restart of such an account is refused while it holds a resting order (decision 0314).
const SESSION_RESTART_STRANDS_ORDERS: &[vike_model::Venue] = &[vike_model::Venue::Polymarket];

/// When a transiently refused account is asked again, and the ladder of pauses that follows that attempt (the late
/// arm's, [`crate::late_arm::poll_ladder`]).
#[derive(Debug, Clone)]
struct Retry {
    due: Instant,
    ladder: ReconnectBackoff,
}

impl Retry {
    /// Asked at `due`, its first pause ([`FIRST_POLL`]) already spent: a refusal at `due` waits twice that.
    fn spent(due: Instant) -> Self {
        let mut ladder = poll_ladder();
        ladder.failed();
        Retry { due, ladder }
    }
}

/// **Whether a refusal is only a matter of time** (decision 0169 item 9; owner 2026-11-15: only a TRANSIENT cause is
/// asked again, a real refusal parks), the one list of the TRANSIENT causes, asked again on the backoff until they
/// pass, the account joining the running node by itself:
///
/// * `gatewayhub unavailable`: the gatewayhub did not answer;
/// * `price feeds unavailable`: the datahub's price path did not answer;
/// * `venue unreachable`: a venue call of the adapter start failed on a network failure (its gateway not up yet, a
///   refused or reset connection, DNS, a timeout, a TLS handshake) or another kind a later try can pass, on any
///   venue (`ArmingBlock::VenueUnreachable`, owner 2026-11-16);
/// * `SDK not loaded`: the venue's SDK is not up on the gatewayhub's box yet;
/// * `adapter failed` within [`LEASE_CLOSE_GRACE`] of this watcher's own stop of the same account (`since_stop`: how
///   long ago, `None` when it never stopped it): its old lease was still closing.
///
/// Every other block is a REFUSAL, a fact about the account, its keys, the venue's answer or the build: said once,
/// the account NOT RUNNING with it until the operator changes the rows or what the start reads (a corrected key:
/// [`AccountFollowWatcher::follow_key_changes`]) or restarts. That includes `adapter failed` itself (a key the venue
/// declined, a tier it bound wrong, an answer it cannot use) and `preflight failed` (the venue answered and refused,
/// or its clock is out of band; a probe that did not answer or could not reach the venue stops nothing). The FX
/// market's close (`FX market closed`) is neither: it is asked once, at the open ([`fx_retry_due`]).
pub(crate) fn is_transient(block: ArmingBlock, since_stop: Option<Duration>) -> bool {
    match block {
        ArmingBlock::GatewayUnavailable
        | ArmingBlock::FeedsUnavailable
        | ArmingBlock::VenueUnreachable
        | ArmingBlock::SdkAbsent => true,
        ArmingBlock::AdapterFailed => since_stop.is_some_and(|ago| ago < LEASE_CLOSE_GRACE),
        _ => false,
    }
}

/// **When an account the FX market's close refused (`ArmingBlock::FxMarketClosed`) is asked again: ONCE, at the
/// open** (owner ruling 2026-11-13: no login before it, and one timer to it, never a backoff of retries). The open is
/// `venue`'s next one read on the wall clock `wall_ms` (`vike_venues::session::fx_login_closed_until`), put on `now`'s
/// clock. An open that has already come (the gatewayhub's clock a few seconds behind this one) is [`FIRST_POLL`] away.
pub(crate) fn fx_retry_due(venue: &str, now: Instant, wall_ms: i64) -> Instant {
    let open = vike_model::Venue::from_word(venue)
        .and_then(|v| vike_venues::session::fx_login_closed_until(v, wall_ms));
    open.map_or(now + FIRST_POLL, |open| {
        now + Duration::from_millis(u64::try_from(open.saturating_sub(wall_ms)).unwrap_or(0))
    })
}

/// **When a box can run NOTHING without its hubs**: every account its rows run is `demo`/`live`, and none of those runs
/// without the gatewayhub (`venue_backend::gateway::needs_gateway`). `Some(datahub_too)` then: `datahub_too` is whether
/// every one of them is on a `mounted` venue too, because the price gate holds exactly those accounts while the datahub
/// is away (`feed_gate.rs`), so then none runs without the datahub either. `None` when a `paper` account runs, or the
/// rows run none. Such a box STARTS with its mounts halted (decision 0156's amendment of 2026-11-25: the start no longer
/// waits for the hubs), unless it holds no gatewayhub Trade key (`crate::tradehub_cli`'s live start refuses it as setup).
pub(crate) fn nothing_runs_without_the_hubs(
    accounts: &AccountDirectory,
    mounted: &[String],
) -> Option<bool> {
    let mut datahub_too = None;
    for wanted in wanted_accounts(accounts) {
        let Ok(tier) = wanted.tier else { continue };
        if tier == AccountTier::Paper {
            return None;
        }
        datahub_too = Some(datahub_too.unwrap_or(true) && mounted.contains(&wanted.venue));
    }
    datahub_too
}

/// The state machine: what runs, what is published as not running, and what was already said.
pub(crate) struct AccountFollowWatcher<W: AccountFollowWorld> {
    world: W,
    /// Route key -> the tier it runs at (`None` = the rows no longer say, at construction).
    running: BTreeMap<AccountRef, Option<AccountTier>>,
    /// Route key of a RUNNING engine -> the id of the row it was started on ([`AccountFollowTarget::id`]), so a rename of that
    /// row is followed as the same account ([`Self::follow_renames`]).
    ids: BTreeMap<AccountRef, i64>,
    /// Route key -> the answer the rows gave when the account was stopped. The account is not started
    /// again while its answer is still that one (a `paper` sibling would otherwise be "restart required
    /// to start" and replace the stop's reason on every commit); a different answer lifts it.
    stopped: BTreeMap<AccountRef, Result<AccountTier, ArmingBlock>>,
    /// Route key -> when this watcher stopped it (the start of the account's lease closing).
    stopped_at: BTreeMap<AccountRef, Instant>,
    /// Route key -> the next attempt of an account whose last start was refused for a transient reason.
    retry: BTreeMap<AccountRef, Retry>,
    /// `flags.tradehub_live`: a `live` account is not started while it is off.
    live_switch: bool,
    not_running: Vec<ArmingNotRunningView>,
    /// The RUNNING accounts (route keys) whose key in the database is no longer the one their session
    /// started with: published as a warning, never acted on (stopping the account cancels its resting orders,
    /// so taking the new key stays the operator's, in his next batched restart).
    key_changed: BTreeSet<AccountRef>,
    /// Lines already said, so a commit that changes nothing about an account does not repeat them.
    said: BTreeSet<String>,
    /// The RUNNING accounts (route keys) that are DERIVED lane twins: the rows named them as one while they
    /// ran. The label cannot say it (an operator's own account may spell it); only this memory of what the
    /// rows derived can, and an engine not in it is never stopped for want of a row.
    twins: BTreeSet<AccountRef>,
    /// The lane twins whose derived row is gone but which are KEPT UP because they still hold a position or
    /// an order ([`Self::follow_lane_twins`]), with when that was last said: the ERROR repeats every
    /// [`TWIN_HELD_REPEAT`] while they hold.
    held_twins: BTreeMap<AccountRef, Instant>,
    /// The kept-up twins whose ENGINE the core has been told to hold `Reducing`
    /// ([`Self::sync_twin_holds`]): what [`Self::held_twins`] was when the core was last told.
    held_told: BTreeSet<AccountRef>,
    /// The kept-up twins ([`Self::held_twins`]) that are held NOT because their row vanished but because their
    /// row now states ANOTHER tier while they hold something: route key -> the tier the rows want. A tier
    /// restart would replace the engine under the same route key with one that does not know the old one's
    /// position or resting orders (review r2, finding 5).
    restart_held: BTreeMap<AccountRef, AccountTier>,
    /// Route key -> when the last late-currency restart of it was accepted, and how many were
    /// ([`REMOUNT_WINDOW`], [`REMOUNT_MAX`]). Kept for the life of the process.
    remounted: BTreeMap<AccountRef, (Instant, usize)>,
    /// The `(real, closing)` lists the door was last told ([`Self::publish_twin_flags`]).
    twin_flags: (Vec<AccountRef>, Vec<AccountRef>),
    /// The derived twins the door was last told ([`Self::publish_derived_twins`]), sorted.
    derived_told: Vec<AccountRef>,
    /// The door was last told the rows could not be read, so it is told again as soon as they can.
    rows_unreadable: bool,
    /// The rows the last change was followed on: a commit that leaves them equal is no news ([`Self::tick`]). `None` until
    /// then on a boot that did not account for every row, whose first commit is news whatever it says.
    followed: Option<AccountDirectory>,
    /// The gatewayhub's last counters of what each account's start reads ([`Self::follow_key_changes`]).
    start_inputs: BTreeMap<AccountRef, u64>,
    /// Venue -> its kept instrument list's write time when last read, for the venues with an account a refusal parked
    /// ([`Self::ask_again_when_a_list_moved`]).
    lists_seen: BTreeMap<String, Option<std::time::SystemTime>>,
    /// Set when the core is gone: the process is going down and there is nothing left to follow.
    done: bool,
}

/// The production [`AccountFollowWorld`].
struct AccountFollowWorldLive {
    rows: AccountFollowRows,
    hot: HotAccounts,
    fresh_backend: Option<AccountFollowBackend>,
    data_only: HashSet<String>,
    guards: StartGuards,
    reconcile_legs: Option<Sender<ReconcileLegChange>>,
    publisher: Option<crate::publish::PublisherHandle>,
    /// The process's stop flag: a stop waiting for cancels gives up the wait when it is raised, so the
    /// shutdown join does not sit out [`CANCEL_SETTLE`].
    stop: Arc<AtomicBool>,
    facts: Option<Arc<TradeLeaseRegistry>>,
    policy_cap: bool,
}

impl AccountFollowWorld for AccountFollowWorldLive {
    fn rows_changed(&mut self) -> Result<bool, String> {
        self.rows.watch.changed().map_err(|e| e.to_string())
    }

    fn accounts(&mut self) -> AccountDirectory {
        // The boot's own `data_only` withhold, so a declared venue's exec credentials stay out.
        self.data_only.iter().fold((self.rows.read)(), |dir, venue| {
            crate::venue_arming::withhold_data_only_credentials(&dir, venue).0
        })
    }

    fn start(
        &mut self,
        accounts: &AccountDirectory,
        venue: &str,
        label: &AccountLabel,
    ) -> HotAccountStart {
        // The guards that need no network go first: nothing is dialled for an account that cannot start.
        if let Some(early) = self.hot.check(accounts, venue, label) {
            return early;
        }
        if let Some(refused) = self.guards.refusal(accounts, venue, label) {
            return refused;
        }
        // A `paper` account reaches no venue: it starts over the backend of a box that dials nothing, so it needs
        // neither the gatewayhub nor a mount that connected to it at the boot.
        let backend: Arc<dyn VenueBackend> =
            if account_tier(Some(accounts), venue, label) == Ok(AccountTier::Paper) {
                Arc::new(vike_tradehub_core::VenueBackendPaper::new(accounts))
            } else if let Some(fresh) = &self.fresh_backend {
                fresh(accounts.clone(), self.data_only.clone())
            } else {
                return HotAccountStart::RestartRequired(
                    "this mount's venue backend cannot follow the account rows".to_string(),
                );
            };
        let (hot, reconcile_legs) = (&mut self.hot, self.reconcile_legs.as_ref());
        let outcome =
            start_with_cap(self.facts.as_deref(), self.policy_cap, accounts, venue, label, || {
                hot.start_account(&backend, accounts.clone(), venue, label, reconcile_legs)
            });
        if matches!(outcome, HotAccountStart::Started { .. })
            && let Some(facts) = &self.facts
        {
            warm_twin_price(facts, accounts, venue, label);
            // THE ENGINE TAKES THE VENUE'S BALANCE BEFORE THE ACCOUNT IS REPORTED AS RUNNING (decision 0246;
            // COLD): the start returns the moment the engine and its leg are in, and the door would then hold
            // the account's opening orders for the seconds the first pass takes. Wait for it here instead,
            // bounded, so the account shows as running when it can trade; a venue that did not answer in time
            // leaves the door's hold (by name, with the leg's reason) and the account is reported as running.
            if let HotAccountStart::Started { route_key, .. } = &outcome {
                await_first_balance(
                    facts,
                    *route_key,
                    &self.stop,
                    vike_tradehub_core::FIRST_BALANCE_BOUND,
                );
            }
        }
        outcome
    }

    fn publish_not_running(&mut self, list: &[ArmingNotRunningView]) {
        if let Some(publisher) = &self.publisher {
            publisher.set_not_running(list.to_vec());
        }
    }

    fn stopping(
        &mut self,
        venue: &str,
        label: &AccountLabel,
        route_key: AccountRef,
        tier: Option<AccountTier>,
        stop: AccountStop<'_>,
    ) -> ArmingNotRunningView {
        // The positions come off the published snapshot (a read, never the fold). With no observe address
        // there is no snapshot here and they are not named; the stop does not depend on them.
        let open = self
            .publisher
            .as_ref()
            .map(|p| open_positions(&p.engine_blocks(), route_key))
            .unwrap_or_default();
        if !open.is_empty() {
            tracing::error!(
                %route_key,
                "ARMING: {route_key} is being STOPPED with a position open at the venue ({}). The stop \
                 cancels its resting orders and closes its session; it does NOT close the position and \
                 it does not hide it: the account is listed NOT RUNNING with the position in its \
                 reason. Close it with `close-all` BEFORE deactivating or changing its tier next \
                 time (decision 0169 item 5)",
                open.iter().map(|(s, n)| format!("{s} {n}")).collect::<Vec<_>>().join(", ")
            );
        }
        let (reason, block) = stop.entry_words(&open);
        ArmingNotRunningView {
            account: AccountNamed::of(venue, *label),
            tier,
            refusal_id: reason.error(),
            reason: reason.to_string(),
            block,
        }
    }

    fn stop(&mut self, entry: &ArmingNotRunningView) -> HotAccountStop {
        // Phase one cancels the account's own orders and keeps its client attached; the lease is closed
        // only after the venue has answered them (or the bound has passed), in `settle`. A lease closed at
        // once would drop the venue's `OrderCanceled` and leave the cancelled orders `Accepted` in the core.
        let stopped = self.hot.stop_account(entry.clone(), self.reconcile_legs.as_ref());
        if stopped == HotAccountStop::Stopped
            && let Some(facts) = &self.facts
            && let Some(key) = entry.account_key()
        {
            facts.engine_stopped(key);
        }
        stopped
    }

    fn settle(&mut self, stopped: &[ArmingNotRunningView]) {
        let keys: Vec<AccountRef> =
            stopped.iter().filter_map(ArmingNotRunningView::account_key).collect();
        self.await_cancels(&keys);
        for key in keys {
            // A core that is gone ends the watcher at its next command; there is nothing to do about it here.
            let _ = self.hot.detach_account(key);
        }
    }

    fn now(&mut self) -> Instant {
        Instant::now()
    }

    fn has_exposure(&mut self, route_key: AccountRef) -> bool {
        holds_something(self.publisher.as_ref(), route_key)
    }

    fn publish_lane_twin_flags(&mut self, real: &[AccountRef], closing: &[AccountRef]) {
        if let Some(facts) = &self.facts {
            facts.set_lane_twin_flags(real, closing);
        }
    }

    fn publish_derived_lane_twins(&mut self, derived: &[AccountRef]) {
        if let Some(facts) = &self.facts {
            facts.set_derived_lane_twins(derived);
        }
    }

    fn publish_configured_accounts(
        &mut self,
        configured: Result<HashMap<vike_model::Venue, Vec<AccountRef>>, String>,
    ) {
        if let Some(facts) = &self.facts {
            facts.set_configured_accounts(configured);
        }
    }

    fn key_changed(&mut self, accounts: &AccountDirectory) -> Option<AccountFollowKeyAnswer> {
        // One dial of the gatewayhub, on this thread, per commit: the gatewayhub holds the key values and
        // fingerprints what each adapter started with, this process reads no value. A mount that cannot
        // follow has no fresh backend and says nothing.
        let fresh = self.fresh_backend.as_ref()?;
        let backend = fresh(accounts.clone(), self.data_only.clone());
        Some(AccountFollowKeyAnswer {
            changed: backend.key_changed()?,
            start_inputs: backend.start_inputs().unwrap_or_default(),
        })
    }

    fn publish_key_changed(&mut self, list: &[AccountRef]) {
        if let Some(publisher) = &self.publisher {
            publisher.set_key_changed(list.to_vec());
        }
    }

    fn hold_account(&mut self, route_key: AccountRef, hold: bool) -> bool {
        self.hot.hold_account(route_key, hold)
    }

    fn take_remount(&mut self, route_key: AccountRef) -> bool {
        crate::venue_backend::gateway::late_currency::take_remount(route_key)
    }

    fn remount_refusal(
        &mut self,
        accounts: &AccountDirectory,
        venue: &str,
        label: &AccountLabel,
    ) -> Option<String> {
        if self.fresh_backend.is_none() {
            return Some("this mount's venue backend cannot follow the account rows".to_string());
        }
        match self.guards.refusal(accounts, venue, label) {
            Some(HotAccountStart::RestartRequired(why)) => Some(why),
            _ => None,
        }
    }

    fn take_restarts(&mut self) -> Vec<AccountRestartAsk> {
        std::mem::take(&mut *RESTARTS.lock().unwrap_or_else(std::sync::PoisonError::into_inner))
    }

    fn restart_session(
        &mut self,
        route_key: AccountRef,
    ) -> Result<(), RefusalTradehubAccountRestart> {
        match self.facts.as_ref().and_then(|facts| facts.reconnect(route_key)) {
            None => Err(RefusalTradehubAccountRestart::NoLease { route_key }),
            Some(Ok(())) => Ok(()),
            Some(Err(why)) => {
                Err(RefusalTradehubAccountRestart::SessionNotRestarted { route_key, why })
            }
        }
    }

    fn session_restart_strands_orders(&mut self, route_key: AccountRef) -> bool {
        // Unknown (no published snapshot) is not "no order": the restart would strand one.
        SESSION_RESTART_STRANDS_ORDERS.contains(&route_key.venue)
            && self
                .publisher
                .as_ref()
                .is_none_or(|p| live_orders_of(&p.published_orders(), route_key) > 0)
    }
}

impl AccountFollowWorldLive {
    /// Wait ONCE, at most [`CANCEL_SETTLE`] for the whole batch, until the published snapshot holds no live
    /// order of any of `route_keys`. With no published snapshot (no observe address) there is nothing to read
    /// and the lease's own bounded ack drain is all the wait there is.
    ///
    /// ⚠ This blocks the ONE `account-watch` thread, so for up to [`CANCEL_SETTLE`] no other account's start,
    /// stop or retry is looked at. It ends at once when the process stop flag is raised. (The core refuses
    /// new orders to a stopped account from phase one, so a healthy venue settles well inside the bound.)
    fn await_cancels(&self, route_keys: &[AccountRef]) {
        let Some(publisher) = &self.publisher else { return };
        let started = Instant::now();
        let mut left: Vec<AccountRef> = Vec::new();
        while started.elapsed() < CANCEL_SETTLE && !self.stop.load(Ordering::Relaxed) {
            let orders = publisher.published_orders();
            left = route_keys.iter().copied().filter(|k| live_orders_of(&orders, *k) > 0).collect();
            if left.is_empty() {
                return;
            }
            std::thread::sleep(SETTLE_POLL);
        }
        if !left.is_empty() {
            tracing::warn!(
                accounts = ?left,
                "ARMING: {left:?} still have live orders {CANCEL_SETTLE:?} after the stop; their leases \
                 close anyway. The cancels were sent first, so the venue has them; the core's view settles \
                 at the next reconcile or restart"
            );
        }
    }
}

/// Set by [`kick`], cleared by the watcher thread when it acts on it. Process-wide: one tradehub runs one
/// watcher, and the writers that kick it (the observe server's account verbs) hold no handle to it.
static KICK: AtomicBool = AtomicBool::new(false);

/// **Wake the watcher now.** For a writer that has just committed an account row: the thread follows it within
/// one slice (100 ms) instead of at the next poll. It wakes the watcher and nothing else: the row stays the
/// one authority, a kick that finds nothing changed starts and stops nothing, and a hand edit or the CLI is
/// still seen by the poll.
pub fn kick() {
    KICK.store(true, Ordering::Release);
}

/// Whether a [`kick`] is waiting, taking it.
fn take_kick() -> bool {
    KICK.swap(false, Ordering::AcqRel)
}

/// Whether this slice runs a tick: the poll is due, or a writer kicked.
fn tick_due(next: Duration, kicked: bool) -> bool {
    kicked || next.is_zero()
}

/// A running watcher thread.
pub struct AccountFollowHandle {
    thread: Option<std::thread::JoinHandle<()>>,
}

impl AccountFollowHandle {
    /// Join the thread (it ends within one slice of `stop`, or after the start it is inside returns).
    pub fn join(mut self) {
        // A panic in the watcher has been reported by its hook; teardown goes on.
        let _ = self.thread.take().map(std::thread::JoinHandle::join);
    }
}

/// Start the `account-watch` thread over `parts`. `publisher` is the observe server's (`None` when no
/// node address is configured), `stop` the process's one stop flag. `None` when the thread cannot be
/// spawned (said at `error`: the accounts then follow the restart path, as before this slice).
pub fn spawn(
    parts: AccountFollowParts,
    publisher: Option<crate::publish::PublisherHandle>,
    stop: Arc<AtomicBool>,
) -> Option<AccountFollowHandle> {
    let AccountFollowParts {
        hot,
        rows,
        fresh_backend,
        data_only,
        feeds,
        reconcile_legs,
        not_running,
        live_switch,
        facts,
        policy_cap,
    } = parts;
    let running_keys = hot.running_route_keys();
    let world = AccountFollowWorldLive {
        rows,
        hot,
        fresh_backend,
        data_only,
        guards: StartGuards { feeds },
        reconcile_legs,
        publisher,
        stop: Arc::clone(&stop),
        facts,
        policy_cap,
    };
    let spawned = std::thread::Builder::new().name("account-watch".to_string()).spawn(move || {
        let mut watcher =
            AccountFollowWatcher::new(world, running_keys, not_running).with_live_switch(live_switch);
        // From here an operator's restart (decision 0314) has a thread to answer it.
        FOLLOWING.store(true, Ordering::Release);
        tracing::info!(
            "the account rows are followed: an account that becomes active starts in this running \
             tradehub (at its own tier, on any venue), an account that becomes inactive STOPS in it \
             (its resting orders are cancelled, its session and lease close; a position is left where \
             it is), an account whose row states another tier is stopped and started at that tier, \
             and a start the gatewayhub refused for want of an answer is asked again on a backoff"
        );
        // The first poll reports whatever committed while the node was assembling (the watch was
        // opened before the boot read the rows).
        let mut next = Duration::ZERO;
        while !stop.load(Ordering::Relaxed) && !watcher.done() {
            if tick_due(next, take_kick()) {
                // A bug in one tick must not end the following of the rows for the process's life: a
                // second start of an account the core already holds is refused by the core itself, so
                // trying again after a panic is safe.
                if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| watcher.tick()))
                    .is_err()
                {
                    tracing::error!(
                        "ARMING: the account watcher panicked while following the rows; it keeps \
                         following, and an account it was starting is tried again at the next \
                         change of the rows"
                    );
                }
                next = POLL;
            }
            std::thread::sleep(SLICE.min(next));
            next = next.saturating_sub(SLICE);
        }
        // No restart is taken from here on; one still waiting is told so, never left to time out.
        FOLLOWING.store(false, Ordering::Release);
        for ask in watcher.world.take_restarts() {
            let _ = ask.answer.send(AccountRestartOutcome::Refused(RefusalTradehubAccountRestart::Stopping));
        }
        // The driver this node started itself (reconciliation turned on by an account that started hot) is
        // ours to end; the boot's own is the teardown's.
        watcher.world.hot.begin_shutdown_hot_reconcile();
    });
    match spawned {
        Ok(thread) => Some(AccountFollowHandle { thread: Some(thread) }),
        Err(e) => {
            tracing::error!(error = %e, "the account-watch thread could not be spawned; accounts start with a restart only");
            None
        }
    }
}

#[path = "account_follow_tests.rs"]
#[cfg(test)]
mod account_follow_tests;
