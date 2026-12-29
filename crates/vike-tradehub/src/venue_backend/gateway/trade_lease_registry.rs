//! `TradeLeaseRegistry` — where the control door gets the FACTS and the PRICE of a symbol its engine was not
//! started on (decisions 0173 and 0174): the node asks the gatewayhub over the account's OWN open
//! trade lease, because the node holds no venue connection and no key but the Trade key.
//!
//! The lease answers `TradeUp::SymbolProperties` from the venue's public instrument list
//! (`vike_gatewayhub_client::trade::TradeLease::symbol_facts`). This type is the node's side of it:
//!
//! * **One registry of open leases, by ROUTE KEY**, filled by `VenueBackendGateway::start_adapter` when the
//!   adapter answers `Live` and shared by every view of the connection (the plan loop's and the
//!   mount's backends are two views of one). An account with no entry has no lease: the answer is
//!   that, by name, never a guess from another account's lease.
//! * **A cache of answers**, keyed `(route key, symbol)`, valid for [`FACTS_TTL`] and only while the daemon's
//!   reconcile client was told every symbol this node admitted (`TradeLease::has_told`, forgotten at a gatewayhub restart): an order does not
//!   cost a round trip to the venue's instrument list. Only a SUCCESS is cached.
//! * **A refresh** ([`SymbolAdmitter::refresh`]) for a symbol this source admitted: once the answer is
//!   older than [`REFRESH_AFTER`] the next order on the symbol re-reads the facts and the door sends
//!   them as an ordinary `AdmitSymbol` refresh, so a tick or lot the venue changed is applied within
//!   minutes, not for the engine's life.
//! * **The two per-symbol money facts an answer may carry.** The symbol's own LEVERAGE (decision 0182's
//!   per-symbol twin) comes from the daemon's COMMIT only and is kept per `(route key, symbol)`
//!   ([`SymbolAdmitter::confirmed_leverage`]); a symbol quoted in ANOTHER currency than the account's (decision
//!   0183, phase 1: OANDA's crosses on a demo account) carries its quote currency and a conversion rate
//!   ([`super::quoted::judge`] refuses an answer without a usable, fresh one), which is reused for
//!   [`RATE_FRESH_FOR`] only, re-read by the next order that finds it older, and kept inside the engine's
//!   window for a held position by the timer ([`TradeLeaseRegistry::spawn_rate_refresher`]): one long-lived worker per
//!   venue, so one slow venue delays no other venue's tick, the restored positions the boot missed healed, and
//!   a held position whose rate nothing refreshes named at `warn` every minute with its age
//!   ([`TradeLeaseRegistry::unrefreshed_held`]).
//! * **A price for an admitted symbol** ([`SymbolAdmitter::price`]): the first committing ask subscribes
//!   the symbol's tick pump on its venue's feed dial ([`TradeLeaseRegistry::bind_prices`], bound once the
//!   feeds are wired), on the grid the admission carries; every ask reads the last price that pump
//!   delivered. A symbol the door gave up on before admitting is released ([`SymbolAdmitter::release`]):
//!   its pump stays open for [`IDLE_TTL`] (the operator's retry finds the same subscription), then
//!   [`TradeLeaseRegistry::close_idle_pumps`] closes it, and the number of OPEN pumps of symbols nobody
//!   admitted is bounded ([`MAX_WATCHED`]); a full set gives its oldest idle pump up before it
//!   refuses. The pump of an ADMITTED symbol is never closed here.
//! * **A held lane for the engine's OWN symbol** (decision 0197; a LABELLED engine's too since 0198): a
//!   `demo`/`live` engine that holds a position or a live order in the symbol it was started on has that
//!   symbol's price lane kept open ([`TradeLeaseRegistry::hold_price`], [`SymbolAdmitter::hold_lane`]), because nothing
//!   else prices it unless a strategy is mounted there. A held lane is the ENGINE's (like an admitted symbol's):
//!   it takes no place under [`MAX_WATCHED`], the reaper never closes it, and it goes back to the reaper when
//!   the engine is flat with no order in the symbol ([`TradeLeaseRegistry::keep_lanes`], the timer
//!   [`TradeLeaseRegistry::spawn_lane_keeper`]). Several accounts of one venue holding one symbol share ONE subscription
//!   (the dial dedupes by symbol, `held_on_venue` counts every route key of the venue), and a labelled engine's
//!   symbol is also MARKED (`sync_labelled_mark`): the core hands a venue's quote to the venue's default engine
//!   only.
//! * **A combo's LEGS are committed, not admitted** ([`TradeLeaseRegistry::tell_combo_legs`]): the core writes an accepted
//!   combo's legs into its engine itself and tells this registry (`vike_core::CoreConfig::on_combo_legs`,
//!   [`TradeLeaseRegistry::combo_leg_teller`]), and the boot tells it the legs the journal restored
//!   (`crate::readmit::combo_legs`). Each leg takes the admission's commit to the daemon alone, so its reconcile
//!   client reads the leg and a restarted gatewayhub is told it again (`TradeLease::retell_symbols`); no slot or
//!   price lane of this registry's. On the admitted-pair reaper's tick ([`TradeLeaseRegistry::settle_combo_legs`]) a commit
//!   the gatewayhub could not answer is asked again (bounded), and a leg no live combo and no position needs any more
//!   is forgotten at the daemon, which frees its read and its place there; the engine keeps listing it.
//! * **The boot window** ([`TradeLeaseRegistry::begin_boot`]): while the boot re-admission runs on the boot
//!   thread, every gatewayhub round trip waits at most the boot bound (`config.gatewayhub_connect_wait_ms`,
//!   the bound `VenueBackendGateway::start_adapter` uses) and a lease that missed it is not asked again until
//!   the window ends. The runtime any-symbol door keeps the lease's own `request_reply`.
//!
//! ⚠ No lock is held across a network call (a lease RPC, a datahub subscribe): a slow lookup must not
//! queue other orders, the 50 ms price polls or a Telegram `/panic` behind it.
//!
//! **Every key is typed**: an account is its route key (`AccountRef`, which carries its `Venue`), a venue's pump or
//! feed handle is keyed `Venue` / `(Venue, Symbol)`, and nothing here compares a venue's word. Text becomes a `Venue`
//! before it reaches the registry: the door's command at `crate::server::symbol_admission::account_of`, the settings
//! rows at `crate::account_follow`'s `configured_accounts`, an alert rule's venue in `crate::alerts`, the feed handles
//! at [`TradeLeaseRegistry::bind_prices`]; a venue's word is written again only where it leaves (a log line, a
//! refusal's words, the feeds' and the catalog's text keys).
//!
//! Layout: this root holds the registry's STATE (its constants, its private types and [`TradeLeaseRegistry`] itself);
//! its behaviour is one child per role: `accounts` (each account's lease, link and engine state, the boot window),
//! `facts` (the look-up over a lease, the commit to the daemon, the confirmed leverage), `pumps` (the price pump of a
//! symbol the door asks about, the idle reaper), `door` (the control door's four source traits), `rates` (the
//! conversion-rate timer), `foreign_mount` (a mount booked through a rate), `demo_login` (the lease that answers for
//! an engine with none, the paper engines' prices and units), `mount_lanes` (an unwired mount's marks and bar lanes),
//! `held_lane` (the held lane of an engine's own symbol), `admitted_reaper` (the admitted-pair reaper), `combo_legs`
//! (a combo's legs), `give_back` (decision 0205) and `grid_follow` (a grid the datahub recorded, to the core at once:
//! decision 0337).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use vike_execution::{Command, SymbolAdmission, VenueBlock};
use vike_gatewayhub_client::credentialed_limits::CredentialedStreamLogin;
use vike_gatewayhub_client::trade::{SymbolPropertiesRequestError, TradeLease, TradeLinkState};
use vike_marketdata::Symbol;
use vike_model::SeriesKey;
use vike_model::accounts::account_keys::{AccountNamed, AccountRef};
use vike_model::{OrderClientId, SymbolGrid, Venue, VenueRead, VenueReadKind};
use vike_secrets::account_directory::AccountDirectory;
use vike_tradehub_client::wire::{PriceLinkDownWire, TradeLinkDownWire, VenueLinkDownWire};
use vike_tradehub_core::ReconcileFirstBalance;
use vike_utility::errors::FailureOutcome;
use vike_venues::reconnect::ReconnectBackoff;

use crate::feeds::StrategyLaneCexWatcher;
use crate::feeds::price_links::PriceLinks;
use crate::server::symbol_admission::{
    AccountReadiness, BalanceHoldReason, BalanceWait, LinkHealth, StartRefusal, SymbolAdmitter,
    VenueReads,
};

mod accounts;
mod admitted_reaper;
mod combo_legs;
mod demo_login;
mod door;
mod facts;
mod foreign_mount;
mod give_back;
pub(crate) mod grid_follow;
mod held_lane;
mod mount_lanes;
mod pumps;
mod rates;

/// How long a looked-up admission is reused by [`SymbolAdmitter::admission`].
pub const FACTS_TTL: Duration = Duration::from_secs(3600);

/// How old an admitted symbol's facts may get before the next order re-reads them.
pub const REFRESH_AFTER: Duration = Duration::from_secs(600);

/// How long a failed refresh waits before the next order tries again.
const RETRY_AFTER: Duration = Duration::from_secs(60);

/// **How long a conversion rate is reused** (decision 0183, phase 1): an answer that carries one is served,
/// and counts as fresh, for this long and no longer, where the facts around it live [`FACTS_TTL`] and are
/// refreshed every [`REFRESH_AFTER`]. The engine calls a rate stale at 120 s and then denies opening orders,
/// so an order older than this finds its rate re-read BEFORE it is judged (the door's refresh), and the
/// timer ([`TradeLeaseRegistry::spawn_rate_refresher`]) keeps a held position's rate inside the window with no order.
pub const RATE_FRESH_FOR: Duration = Duration::from_secs(30);

/// How long a failed rate refresh waits before the next order (or the next tick) tries again.
const RATE_RETRY_AFTER: Duration = Duration::from_secs(10);

/// How often the rate timer re-reads the rate of a held foreign-quoted position (decision 0183, phase 1:
/// about once a minute): two chances inside the engine's 120 s window.
pub const RATE_REFRESH_EVERY: Duration = Duration::from_secs(60);

/// The first wait before the rate timer tries a restored foreign-quoted position the boot missed AGAIN after a
/// failed try; each further failure doubles it, up to [`OWED_RETRY_CAP_FACTOR`] times this (15 minutes). The heal
/// asks the gateway's data lane, rationed by the hour (`crates/bridges/vike-ibkr/src/transport/gateway_gate.rs`'s
/// `DataDials`): tried every tick (a minute) by every owed symbol it would use that ration up and refuse every new
/// symbol until the hour rolled.
const OWED_RETRY_FIRST: Duration = Duration::from_secs(60);

/// The most [`OWED_RETRY_FIRST`] is multiplied by: the wait between two tries of one owed symbol never exceeds it.
const OWED_RETRY_CAP_FACTOR: u32 = 15;

/// How long the rate timer waits before it looks again at a boot window that is still open
/// ([`TradeLeaseRegistry::spawn_rate_refresher`]).
const BOOT_RECHECK: Duration = Duration::from_secs(1);

/// How long a definitive refusal is remembered by [`SymbolAdmitter::admission`].
const NEGATIVE_TTL: Duration = Duration::from_secs(30);

/// The most price pumps this process holds OPEN for symbols that were not mounted and are not (yet)
/// admitted: a place is held from the subscribe until the pump is closed, not until the door lets go
/// of it. Admitted symbols are capped at the engine (`vike_execution::MAX_EXTRA_SYMBOLS` per account), so a
/// stream of refused symbols cannot hold pumps open without end.
pub const MAX_WATCHED: usize = 32;

/// How long the pump of a symbol the door gave up on stays open before [`TradeLeaseRegistry::close_idle_pumps`]
/// closes it: long enough for the operator's retry of a "no price yet" refusal to find it.
pub const IDLE_TTL: Duration = Duration::from_secs(30);

/// How often the reaper thread ([`TradeLeaseRegistry::spawn_idle_reaper`]) looks for idle pumps.
const REAP_EVERY: Duration = Duration::from_secs(5);

/// The most refusals [`TradeLeaseRegistry`] remembers at once (one per distinct refused name).
const MAX_FAILED: usize = 256;

/// **How long the node waits for the gatewayhub's answer to an operator's venue read**
/// ([`VenueReads::venue_read`]): a venue read is one or two signed REST calls at the bridge's own
/// HTTP timeout, so a venue that is slow comes back as the daemon's words well inside this, and one that
/// is silent comes back as the lease's timeout. Held BELOW `vike_tradehub_client::liveness::ONE_SHOT_REPLY_TIMEOUT`
/// (the wait of the client that asked, asserted below) so a slow read reaches the operator as a sentence
/// and not as the client's own timeout.
pub const VENUE_READ_BOUND: Duration = Duration::from_secs(45);

const _: () = assert!(
    VENUE_READ_BOUND.as_secs() < vike_tradehub_client::liveness::ONE_SHOT_REPLY_TIMEOUT.as_secs(),
    "the node must answer an operator's venue read before the one-shot client gives up on it"
);

/// How long an open-orders read waits for the wire ids of the account's own live orders after the venue answered
/// ([`VenueReads::wire_ids`]): a pure function on the account's dispatch thread, so only a queue behind it is slow,
/// and then the rows stay as the venue listed them. Inside the one-shot client's wait together with the read.
pub const WIRE_IDS_BOUND: Duration = Duration::from_secs(5);

const _: () = assert!(
    VENUE_READ_BOUND.as_secs() + WIRE_IDS_BOUND.as_secs()
        < vike_tradehub_client::liveness::ONE_SHOT_REPLY_TIMEOUT.as_secs(),
    "the read and the wire-id join must both fit in the one-shot client's wait"
);

/// How often the lane keeper ([`TradeLeaseRegistry::spawn_lane_keeper`]) reads the published engines for a position or a
/// live order in an engine's own symbol: the longest an out-of-band holding (a reconcile-adopted position, a
/// strategy's order) goes without a lane, and, with [`HOLD_GRACE`] and [`IDLE_TTL`], the delay before a flat
/// engine's lane is closed.
pub const LANE_KEEP_EVERY: Duration = Duration::from_secs(15);

/// How long a held lane survives the engine's last sighting of a position or a live order in the symbol: an
/// order the door has just let through is not in the published snapshot yet, and an engine that closes and
/// reopens must not flap the datahub subscription.
pub const HOLD_GRACE: Duration = Duration::from_secs(30);

/// How long a lane the node could not have (a venue ceiling, a closed market, no feed) waits before the next try.
const HOLD_RETRY_AFTER: Duration = Duration::from_secs(60);

/// How long an admitted symbol of a venue whose pump goes back when the engine holds nothing in it (A39: its
/// credentialed row's `reaps_idle_admitted`, `vike_gatewayhub_client::credentialed_limits`; everywhere else an
/// admitted symbol's pump is permanent, because a position left unpriced is the worse failure) must have shown the
/// engine holding nothing (no position, no live order) before its pump goes back: long enough that a trader who closes and comes back in
/// a few minutes does not meet the "no price yet, retry" of a pair opened afresh. A door order on the symbol
/// starts the count again at once, because the published snapshot lags the order.
pub const ADMITTED_IDLE_GRACE: Duration = Duration::from_secs(300);

/// How long a requested give-back of an admitted symbol waits for the engine to let it go before the node
/// concludes the engine REFUSED it and drops the request ([`TradeLeaseRegistry::settle_releases`]): the published snapshot
/// lags the core by its coalescing and the tick below, a refusal leaves the symbol listed for ever, and the
/// engine's note in the recent events says why.
pub const RELEASE_WAIT: Duration = Duration::from_secs(60);

/// How long a give-back the engine took but the node could not finish (the gatewayhub did not answer the forget) is
/// tried again before it is given up and said at `warn`: the symbol then stays in this registry's tables and the
/// daemon's reconcile list until the account's engine stops, which costs a slot there, never an order.
pub const RELEASE_RETRY_FOR: Duration = Duration::from_secs(600);

/// How long a combo leg's commit (or forget) the gatewayhub could not answer is asked again, once per tick of the
/// admitted-pair reaper ([`TradeLeaseRegistry::settle_combo_legs`]), before it is given up and said at `warn`: a leg not told
/// is read only from the fills the bridge saw itself, a leg not forgotten keeps a place in the daemon's list.
pub const COMBO_LEG_RETRY_FOR: Duration = Duration::from_secs(600);

/// How long after a combo last named a leg the node waits before it may stop the daemon reading the leg
/// ([`TradeLeaseRegistry::settle_combo_legs`]): the published snapshot lags the core (a combo just sent may not be listed
/// yet), and the venue's late word on a combo that ended in the same instant needs the read. Twice the engine's own
/// quiet minute for a symbol it gives back (`vike_execution::UNADMIT_QUIET_MS`).
pub const COMBO_LEG_QUIET: Duration = Duration::from_secs(120);

/// One combo leg [`TradeLeaseRegistry::tell_combo_legs`] told, or owes, the daemon behind its account's lease.
#[derive(Debug, Clone)]
struct ComboLeg {
    /// The combos (order client ids) that named the leg: while one of them is live, the leg is needed.
    combos: Vec<String>,
    /// When a combo (or the boot) last named the leg: [`COMBO_LEG_QUIET`] counts from here.
    named: Instant,
    /// The daemon granted its commit at least once: only then is there a read to forget.
    told: bool,
    /// Since when its commit is owed (the gatewayhub could not be asked); `None` once told or given up.
    owed: Option<Instant>,
    /// Since when its forget is owed (nothing needs it and the gatewayhub did not answer).
    forgetting: Option<Instant>,
}

/// Where a symbol's price subscription stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sub {
    /// Someone is subscribing right now (the RPCs run outside the lock).
    Opening,
    /// Subscribed, and an order is using it.
    Open,
    /// Subscribed, and the door let go of the symbol at this instant without admitting it.
    Idle(Instant),
    /// The reaper is closing the pump right now (the RPC runs outside the lock).
    Closing,
}

/// Where an engine's hold on the price lane of its OWN symbol stands ([`TradeLeaseRegistry::hold_price`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hold {
    /// A thread is opening the lane right now (the RPCs run outside the lock) for the engine as of `generation`.
    Opening { generation: u64 },
    /// The lane is open and wanted; `seen` is the last time the engine was seen holding something in the symbol.
    Open { seen: Instant },
    /// The lane could not be had (said once); not asked again before [`HOLD_RETRY_AFTER`] has passed.
    Refused { at: Instant },
}

/// Where the BAR lane of a mount the boot did not wire stands ([`TradeLeaseRegistry::keep_bars`], decision 0245).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BarHold {
    /// A thread is subscribing right now (the datahub round trip runs with no lock held).
    Opening,
    /// Subscribed; the feed's teardown releases it.
    Open,
    /// The lane could not be had (said once); not asked again before [`HOLD_RETRY_AFTER`] has passed.
    Refused { at: Instant },
}

/// The boot re-admission window ([`TradeLeaseRegistry::begin_boot`]).
struct Boot {
    /// What one gatewayhub round trip may take.
    bound: Duration,
    /// The route keys whose lease already missed `bound` in this window: not asked again.
    missed: HashSet<AccountRef>,
}

/// Ends the boot window when dropped ([`TradeLeaseRegistry::begin_boot`]).
pub struct BootWindow<'a>(&'a TradeLeaseRegistry);

impl Drop for BootWindow<'_> {
    fn drop(&mut self) {
        *self.0.boot.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
}

/// Ends one retry round's bounded window when dropped ([`TradeLeaseRegistry::begin_round`]).
pub struct RoundWindow<'a>(&'a TradeLeaseRegistry);

impl Drop for RoundWindow<'_> {
    fn drop(&mut self) {
        self.0
            .rounds
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&std::thread::current().id());
    }
}

/// What the hot starts and stops of one account's engine left behind.
#[derive(Default)]
struct EngineState {
    /// Bumped by every start and stop of the account's engine ([`TradeLeaseRegistry::generation`]).
    generation: u64,
    /// `Some` once a hot start or stop spoke: whether THAT engine carries an account ceiling (a stopped
    /// one reads `false`, so the door refuses until the next start says otherwise). `None`: the boot's
    /// engine, answered by the boot's rows.
    cap: Option<bool>,
    /// An engine (the boot's or a hot start's) whose venue balance has not landed yet: the cell its reconcile
    /// leg fills and when the start announced it ([`TradeLeaseRegistry::engine_awaiting_balance`]). `None`: nothing waits
    /// (a `paper` account, a start with no reconcile leg, a stopped account).
    awaiting: Option<(Arc<ReconcileFirstBalance>, Instant)>,
    /// The engine was stopped (or its start was refused) and has not been started since: it has no lease, and
    /// no price lane is held for it ([`TradeLeaseRegistry::hold_price`]). The boot's engines have no entry: they run.
    stopped: bool,
    /// `Some` once a hot start spoke: whether THAT engine's account is a CASH account (decision 0338), read from the
    /// rows the start built it from ([`TradeLeaseRegistry::engine_cash_account`]). `None`: the boot's engine, answered
    /// by the boot's rows ([`TradeLeaseRegistry::bind_cash_accounts`]).
    cash: Option<bool>,
}

/// "Does this account (by route key) run with an account-wide exposure ceiling?" (and, bound apart, "is it a CASH
/// account?": one shape, a yes or no per account).
type ExposureCap = Box<dyn Fn(AccountRef) -> bool + Send + Sync>;

/// "Is a strategy mounted on this `(venue, symbol)`?": its feed prices the symbol already.
type MountedPairs = Box<dyn Fn(Venue, &str) -> bool + Send + Sync>;

/// "When (epoch ms) was the engine's standing rate for this quote currency of this account (by route key)
/// observed?" `None`: the engine holds no rate row for it.
type RateRows = Box<dyn Fn(AccountRef, &str) -> Option<i64> + Send + Sync>;

/// One venue's share of a rate-timer tick: the symbols it has rated answers for, and the journaled ones nothing
/// has rated yet (`(route key, symbol)` pairs).
type VenueShare = (Vec<(AccountRef, String)>, Vec<(AccountRef, String)>);

/// Where the timer's heal of one owed symbol stands: how many tries failed in a row, when the next may be made and
/// the ladder that spaces them. Present exactly while the symbol is failing; a try that heals it removes it.
#[derive(Debug, Clone)]
struct OwedBackoff {
    fails: u32,
    next_at: Instant,
    ladder: ReconnectBackoff,
}

impl OwedBackoff {
    /// The state after one more failed try at `now`, given the state before it (`None`: this is the first failure).
    /// The wait doubles with each failure from `first` and never exceeds [`OWED_RETRY_CAP_FACTOR`] times it (the one
    /// ladder, `vike_venues::reconnect::ReconnectBackoff`).
    fn failed(before: Option<Self>, now: Instant, first: Duration) -> Self {
        let (fails, mut ladder) = before.map_or_else(
            || (0, ReconnectBackoff::new(first, first.saturating_mul(OWED_RETRY_CAP_FACTOR))),
            |b| (b.fails, b.ladder),
        );
        Self { fails: fails.saturating_add(1), next_at: now + ladder.failed(), ladder }
    }

    /// Whether the next try may be made at `now`.
    fn due(&self, now: Instant) -> bool {
        now >= self.next_at
    }
}

/// The timer's `held` question, `(route key, symbol)` to "does the account still have something in it", shared by
/// the venues' rate workers.
type HeldCheck = dyn Fn(AccountRef, &str) -> bool + Send + Sync;

/// What a venue's long-lived rate worker is, from the timer's side ([`RatePool`]).
struct RateWorker {
    /// The next share of the venue's symbols to read. Dropping it ends the worker.
    jobs: std::sync::mpsc::Sender<VenueShare>,
    /// Whether a share is being read and whether a tick was skipped meanwhile ([`Handover`]).
    state: Arc<Mutex<Handover>>,
}

/// The hand-over between the timer and one venue's worker, under ONE lock: with `busy` and `missed` as two atomics a
/// tick that saw `busy` just before the worker cleared it set `missed` after the worker had last looked, and the
/// skipped tick was never caught up (the venue then waited a whole period more, and the engine calls a rate stale at
/// two).
#[derive(Default)]
struct Handover {
    /// A share is being read: set by the timer when it hands one over, cleared by the worker when it is done.
    busy: bool,
    /// A tick came while `busy`: the worker reads its share once more, at once, when it is done.
    missed: bool,
}

/// What [`RatePool::hand_over`] did with a venue's share.
enum Handed {
    /// The venue's worker has it.
    Queued,
    /// The worker is still reading the share of an earlier tick: this one is skipped (and the worker told).
    Busy,
    /// No worker could be had (the OS refused a thread, or the worker was gone): the share comes back, and the
    /// timer reads it on its own thread.
    Failed(VenueShare),
}

/// **One long-lived rate worker per venue, and the channel their results come back on** (A53). The rate timer
/// ([`TradeLeaseRegistry::spawn_rate_refresher`]) used to read every venue's symbols on scoped threads it joined before the
/// next tick, so one slow venue (an IBKR gateway that takes seconds per quiet pair) held the NEXT tick of every
/// venue behind it. Now the timer only hands a venue's share to that venue's worker ([`Self::hand_over`]) and goes
/// on; the worker reads it ([`TradeLeaseRegistry::refresh_venue`]) and puts the commands on `done`, which the timer sends
/// on as they arrive ([`Self::send_finished_until`]). A worker is started at a venue's first share and lives until
/// the registry is dropped; it holds only a `Weak`.
struct RatePool {
    weak: std::sync::Weak<TradeLeaseRegistry>,
    held: Arc<HeldCheck>,
    workers: HashMap<Venue, RateWorker>,
    done_tx: std::sync::mpsc::Sender<Vec<Command>>,
    done_rx: std::sync::mpsc::Receiver<Vec<Command>>,
}

impl RatePool {
    fn new(weak: std::sync::Weak<TradeLeaseRegistry>, held: Arc<HeldCheck>) -> Self {
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        Self { weak, held, workers: HashMap::new(), done_tx, done_rx }
    }

    /// Hand `venue`'s `share` to its worker, starting the worker at the venue's first share.
    fn hand_over(&mut self, venue: Venue, share: VenueShare) -> Handed {
        if !self.workers.contains_key(&venue) {
            match self.start_worker(venue) {
                Ok(worker) => {
                    self.workers.insert(venue, worker);
                }
                Err(e) => {
                    tracing::warn!(
                        %venue,
                        "could not start the conversion-rate worker of {venue} ({e}); this tick reads its share \
                         on the timer's own thread"
                    );
                    return Handed::Failed(share);
                }
            }
        }
        let worker = &self.workers[&venue];
        {
            let mut state = worker.state.lock().unwrap_or_else(PoisonError::into_inner);
            if state.busy {
                state.missed = true;
                return Handed::Busy;
            }
            // The worker reads this share once, so a catch-up asked by an earlier skip is answered by it.
            *state = Handover { busy: true, missed: false };
        }
        match worker.jobs.send(share) {
            Ok(()) => Handed::Queued,
            // The worker is gone (it ended with the registry): forget it, the next tick starts another.
            Err(std::sync::mpsc::SendError(share)) => {
                self.workers.remove(&venue);
                Handed::Failed(share)
            }
        }
    }

    fn start_worker(&self, venue: Venue) -> std::io::Result<RateWorker> {
        let (jobs, inbox) = std::sync::mpsc::channel();
        let state = Arc::new(Mutex::new(Handover::default()));
        let worker = RateWorkerThread {
            venue,
            weak: self.weak.clone(),
            held: Arc::clone(&self.held),
            inbox,
            state: Arc::clone(&state),
            done: self.done_tx.clone(),
        };
        std::thread::Builder::new()
            .name(format!("lease-facts-rates:{venue}"))
            .spawn(move || worker.run())?;
        Ok(RateWorker { jobs, state })
    }

    /// Send on, the moment each arrives, what the workers have read, until `deadline`.
    fn send_finished_until(&self, deadline: Instant, send: &mut dyn FnMut(Command)) {
        loop {
            let wait = deadline.saturating_duration_since(Instant::now());
            match self.done_rx.recv_timeout(wait) {
                Ok(commands) => commands.into_iter().for_each(&mut *send),
                // `self` holds a sender, so the channel cannot close; this is the deadline.
                Err(_) => return,
            }
        }
    }
}

/// What a venue's rate worker thread owns.
struct RateWorkerThread {
    venue: Venue,
    weak: std::sync::Weak<TradeLeaseRegistry>,
    held: Arc<HeldCheck>,
    inbox: std::sync::mpsc::Receiver<VenueShare>,
    state: Arc<Mutex<Handover>>,
    done: std::sync::mpsc::Sender<Vec<Command>>,
}

impl RateWorkerThread {
    /// Read each share the timer hands over, put the commands on `done`, and read the same share once more at once
    /// when a tick came meanwhile ([`Handover::missed`]). Ends when the registry is dropped or the pool is.
    fn run(self) {
        while let Ok((rated, owed)) = self.inbox.recv() {
            loop {
                let Some(facts) = self.weak.upgrade() else { return };
                // A panic costs this read, not the worker: its symbols keep the rate they have, and the next tick
                // tries again (a worker that died would leave `busy` set for ever).
                let commands = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    facts.refresh_venue(&rated, &owed, &*self.held)
                }))
                .unwrap_or_else(|_| {
                    tracing::error!(
                        venue = %self.venue,
                        "a conversion-rate worker panicked; its symbols keep the rate they have"
                    );
                    Vec::new()
                });
                drop(facts);
                if self.done.send(commands).is_err() {
                    return;
                }
                // Looked at and cleared under the timer's lock: a tick skipped meanwhile is caught up, and a tick
                // that comes after `busy` is cleared is handed over (not skipped).
                let again = {
                    let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                    let again = std::mem::take(&mut state.missed);
                    state.busy = again;
                    again
                };
                if !again {
                    break;
                }
            }
        }
    }
}

/// How old a held foreign-quoted position's rate may get before the timer says it is NOT being refreshed: past
/// the timer's own cadence and its retry ([`RATE_REFRESH_EVERY`] and a half), short of the engine's 120 s
/// staleness, so the line comes up while the engine is about to deny opening orders, not after.
pub const RATE_UNREFRESHED_AFTER: Duration = Duration::from_secs(90);

/// One held foreign-quoted position whose conversion rate the timer could not keep fresh.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unrefreshed {
    /// The account.
    pub route_key: AccountRef,
    /// The symbol.
    pub symbol: String,
    /// The currency it is quoted in.
    pub currency: String,
    /// How old the engine's rate for that currency is, in seconds; `None`: the engine holds no row for it.
    pub age_s: Option<i64>,
}

/// How often the mount rate timer's tick looks at the mounts it keeps rated ([`TradeLeaseRegistry::spawn_mount_rater`]): a
/// mount noted at a start is read at the next tick, so the engine's first rate for it lands within seconds of the
/// start, not a [`RATE_REFRESH_EVERY`] later. A tick that finds nothing due reads nothing.
pub const MOUNT_RATE_TICK: Duration = Duration::from_secs(2);

/// How long after a successful read the mount rate timer reads a mount again: inside the engine's 120 s staleness
/// window with room for one failed read and its retry ([`RATE_RETRY_AFTER`]), and tighter than the timer of a HELD
/// position's rate ([`RATE_REFRESH_EVERY`]) because the mount is the engine's own symbol: a strategy mounted on it
/// and the operator's orders on it have no other source of its rate.
pub const MOUNT_RATE_EVERY: Duration = Duration::from_secs(40);

/// How long after its venue's market opens a paper account's missing demo login is still that login coming up, not a
/// fault ([`TradeLeaseRegistry::state_paper_units`]): the demo account is started at the open
/// (`crate::account_follow::fx_retry_due`) and its login takes seconds, while the stater ticks every
/// [`MOUNT_RATE_TICK`]. The boot's re-admission of what such an account holds waits it out too
/// (`crate::readmit::open_retry_pauses`).
pub(crate) const PAPER_UNITS_OPEN_GRACE: Duration = Duration::from_secs(120);

/// The engine's mounted symbol that is booked through a rate ([`TradeLeaseRegistry::note_foreign_mount`]); its venue is
/// its route key's.
#[derive(Debug, Clone, PartialEq, Eq)]
struct MountQuote {
    /// The symbol the engine was started on.
    symbol: String,
    /// The currency it is quoted in (not the ledger's).
    currency: vike_model::Asset,
}

/// How long a kept answer is served: [`FACTS_TTL`], or [`RATE_FRESH_FOR`] when it carries a conversion rate.
fn kept_for(admission: &SymbolAdmission) -> Duration {
    if admission.quote_rate.is_some() { RATE_FRESH_FOR } else { FACTS_TTL }
}

/// How long a kept answer waits before an order re-reads it: [`REFRESH_AFTER`], or [`RATE_FRESH_FOR`] when
/// it carries a conversion rate.
fn refresh_after(admission: &SymbolAdmission) -> Duration {
    if admission.quote_rate.is_some() { RATE_FRESH_FOR } else { REFRESH_AFTER }
}

/// How long the gatewayhub's word that a venue path is up stands with no newer one: three asks, so one slow answer does
/// not read as not knowing.
const VENUE_PATH_UP_FRESH: Duration =
    Duration::from_secs(super::venue_link::ASK_EVERY.as_secs() * 3);

/// The most characters of a link's or a refusal's words one frame row carries.
const FRAME_WORDS_LIMIT: usize = 400;

/// A peer's or a bridge's words as an observe frame carries them: bounded, on one line.
pub(crate) fn frame_words(text: &str) -> String {
    text.chars().take(FRAME_WORDS_LIMIT).map(|c| if c.is_control() { ' ' } else { c }).collect()
}

/// See the module doc.
#[derive(Default)]
pub struct TradeLeaseRegistry {
    sessions: Mutex<HashMap<AccountRef, TradeLease>>,
    /// `(route key, leg)` -> a combo leg this registry told, or owes, the daemon ([`Self::tell_combo_legs`]), until
    /// nothing needs it ([`Self::settle_combo_legs`]) or its engine stops.
    combo_legs: Mutex<HashMap<(AccountRef, String), ComboLeg>>,
    answers: Mutex<HashMap<(AccountRef, String), (Instant, SymbolAdmission)>>,
    /// Route key -> the symbol its start mounted and the grid the start stated for it ([`Self::note_own_grid`]), moved
    /// by the grid follower when the datahub records a new one (`grid_follow`).
    own_grids: Mutex<HashMap<AccountRef, (String, SymbolGrid)>>,
    /// `(route key, leg)` -> the grid the start stated for each leg its strategy declared ([`Self::note_leg_grids`]),
    /// moved by the grid follower as [`Self::own_grids`] is (decision 0337 items 3 and 6).
    leg_grids: Mutex<HashMap<(AccountRef, String), SymbolGrid>>,
    /// `(route key, symbol)` -> the kept row's grid (the venue's units) the grid follower last saw for a held symbol
    /// (`grid_follow`): an equal row costs no read. Beside it, since when a moved row's facts still state the held grid.
    grid_seen: Mutex<HashMap<(AccountRef, String), grid_follow::GridSeen>>,
    /// Each venue's feed handle, bound once the feeds are wired, and one more for a venue whose feed joins the
    /// running node later (decision 0314: `crate::late_feeds`).
    prices: Mutex<HashMap<Venue, StrategyLaneCexWatcher>>,
    /// `(venue, symbol)` -> the state of its price subscription.
    watched: Mutex<HashMap<(Venue, Symbol), Sub>>,
    /// `(route key, symbol)` pairs the door (or the boot) sent `AdmitSymbol` for.
    admitted: Mutex<HashSet<(AccountRef, String)>>,
    /// `(route key, symbol)` pairs a started lane twin warmed ([`Self::warm_price`]), until its engine stops:
    /// the twin's own symbol is never admitted, so [`Self::engine_stopped`] would not find its pump in
    /// [`Self::admitted`] and the pump would hold its place and its datahub subscription to the session's end.
    warmed: Mutex<HashSet<(AccountRef, String)>>,
    /// `(route key, own symbol)` -> where an engine's (default or labelled) hold on its own symbol's price lane stands
    /// ([`Hold`]): kept while the engine holds a position or a live order in the symbol, handed to the idle
    /// reaper when it does not. Not counted under [`MAX_WATCHED`]: the lane is the engine's.
    held: Mutex<HashMap<(AccountRef, String), Hold>>,
    /// This registry's own handle, set by [`Self::spawn_lane_keeper`]: what lets [`SymbolAdmitter::hold_lane`] (a
    /// `&self` call on the control door) open a lane on a thread of its own instead of on the order's.
    me: OnceLock<std::sync::Weak<TradeLeaseRegistry>>,
    /// Whether a strategy is mounted on a `(venue, symbol)`, bound by the root ([`Self::bind_mounted`]): the
    /// mount's feed holds that lane (the gatewayhub allows one tick pump per symbol per session, so a second
    /// subscription of the symbol on the same dial would be refused).
    mounted: OnceLock<MountedPairs>,
    /// The `(venue, symbol)` pairs whose tap mount mark is switched on right now ([`Self::sync_mount_marks`]).
    mount_marks: Mutex<HashSet<(Venue, Symbol)>>,
    /// The `(venue, symbol)` pairs whose quotes the tap folds into a paper book's bars right now
    /// ([`Self::sync_paper_quotes`]).
    paper_bars: Mutex<HashSet<(Venue, Symbol)>>,
    /// The route keys of the paper engines this registry says have no demo login to be priced through
    /// ([`Self::sync_paper_quotes`]).
    paper_unpriced: Mutex<HashSet<AccountRef>>,
    /// The bar series the boot's mounts subscribed ([`Self::bind_boot_bars`]): [`Self::keep_bars`] never asks for
    /// one of them again.
    boot_bars: OnceLock<HashSet<SeriesKey>>,
    /// The bar lanes opened for mounts the boot did not wire ([`Self::keep_bars`]) and for price alerts
    /// (`SymbolAdmitter::keep_bars`), kept to the process's end.
    bars: Mutex<HashMap<SeriesKey, BarHold>>,
    /// The keyless facts look-up an account with NO trade lease asks ([`Self::bind_keyless_facts`]): a paper account
    /// never logs in, so its symbol's facts come from the datahub's strategy lane (`StrategySymbolFacts`).
    keyless: OnceLock<KeylessFacts>,
    /// The series the mount keeper last asked for ([`Self::keep_bars`]): only a lane of one of them counts as a
    /// paper book's price source ([`SymbolAdmitter::bar_series`]). An alert's lane carries candles and no quotes, so
    /// a paper order it admitted would fill on a bar's open from before the order, on no side.
    mount_bars: Mutex<HashSet<SeriesKey>>,
    /// `(route key, symbol)` -> the leverage the venue was SEEN holding for the symbol at the last COMMIT
    /// to the daemon (`TradeLease::admit_symbol_confirmed`): set on a figure, removed when the commit
    /// confirmed none. The facts LOOK reads it (`lookup`), so a refresh sent later (every
    /// [`REFRESH_AFTER`]) restates the symbol's margin rate instead of dropping it; only a commit writes
    /// it, because only a commit may ask the exchange anything.
    leverage: Mutex<HashMap<(AccountRef, String), f64>>,
    /// Route key -> the currency the VENUE stated for the account when its adapter came up (`AdapterReply::Running`'s
    /// `account_currency`), which the engine's ledger is anchored to for an account that converts. A symbol quoted in
    /// another currency is admitted only for a route key that has one: every rate the engine is then handed is
    /// expressed in that currency, and an engine whose ledger label is a default nobody agreed to would be
    /// handed rates in a currency it does not know ([`Self::anchor_currency`]).
    anchored: Mutex<HashMap<AccountRef, String>>,
    /// The route keys whose [`Self::anchored`] currency came from the JOURNAL and that no rate can confirm
    /// (the venue's rates do not state their ledger: its `vike_venues::venue_currency` row's `rate_ledger_stamp` is
    /// `Optional`): a symbol quoted in another
    /// currency is NOT admitted on such an anchor ([`Self::anchor_unconfirmed`]).
    unconfirmed: Mutex<HashSet<AccountRef>>,
    /// Route key -> why the account's currency was NOT anchored although the venue (or the journal) stated one: the
    /// mount fence's words ([`Self::note_unanchorable_mount`]). A refusal of a symbol quoted in another currency says
    /// them, instead of "the currency is not known".
    unanchorable: Mutex<HashMap<AccountRef, String>>,
    /// Route key -> the engine's MOUNTED symbol and the currency it is quoted in, for an account whose ledger is
    /// not in that currency and whose venue rates the mount (decision 0183, the mounted-symbol amendment;
    /// [`Self::note_foreign_mount`]). The engine DECLARES such a mount at assembly and books it through a rate;
    /// this is what the node keeps rated ([`Self::rate_foreign_mounts`]) and re-rates at the door
    /// ([`SymbolAdmitter::own_symbol_rate`]). Replaced by every start, dropped with the lease and the engine.
    mounts: Mutex<HashMap<AccountRef, MountQuote>>,
    /// Route key -> when the mount rate timer may read that mount again and how many reads failed in a row
    /// ([`Self::rate_foreign_mounts`]): absent means due now (a mount just noted).
    mount_next: Mutex<HashMap<AccountRef, (Instant, u32)>>,
    /// Route key -> the short reason the account's balance gate holds its venue balance back ([`Self::set_balance_held`]),
    /// for the operator surfaces ([`AccountReadiness::balance_held`]); written by the gate itself (`balance_gate`), so it
    /// follows what the gate does and not what the start decided.
    held_balances: Mutex<BTreeMap<AccountRef, BalanceHoldReason>>,
    /// Route key -> the flag that lifts the hold of an engine bound to an ASSUMED currency
    /// ([`Self::note_assumed_hold`]): raised by the first facts answer that states the engine's anchor as the VENUE's
    /// own word ([`Self::confirm_assumed_anchor`]), read by the account's balance gate. Replaced by every start,
    /// dropped with the lease and the engine.
    assumed_holds: Mutex<HashMap<AccountRef, Arc<AtomicBool>>>,
    /// Route key -> the account's venue path while it is DOWN ([`Self::set_venue_link_down`]), as the gatewayhub's
    /// status report last said it, for the observe frame ([`LinkHealth::venue_link_down`]); written by the lease
    /// worker's poll (`reteach`), cleared with the lease.
    venue_links: Mutex<BTreeMap<AccountRef, VenueLinkDownWire>>,
    /// Route key -> when the gatewayhub last said the account's venue path is up ([`Self::note_venue_path_up`]). Only a
    /// fresh answer is stamped ([`VENUE_PATH_UP_FRESH`]): an ask that stopped being answered says nothing any more.
    venue_paths_up: Mutex<BTreeMap<AccountRef, Instant>>,
    /// Route key -> when the account's trade link went down and why ([`Self::set_trade_link_lost`]), written on the
    /// link thread. Only the words and the instant: whether a lease is up at all is the session's own state, read at
    /// the stamp ([`LinkHealth::trade_link_down`]).
    trade_links: Mutex<HashMap<AccountRef, TradeLinkLoss>>,
    /// The price feeds' dials ([`Self::bind_price_links`]); unset on a node with none.
    price_links: OnceLock<Arc<PriceLinks>>,
    /// Route key -> why the account's last start was refused ([`Self::set_start_refusal`]): the cause behind the one
    /// word `adapter failed`, which `vike_execution::ArmingNotRunningView` cannot carry (it is in the core's closure),
    /// with the node's code beside its own words.
    start_refusals: Mutex<HashMap<AccountRef, StartRefusal>>,
    /// Route key -> the `(symbol, quote currency)` pairs the JOURNAL says the account's restored engine held
    /// quoted in another currency ([`Self::note_journaled_foreign`]). A restored position's rate is as old as the
    /// snapshot; the rate timer keeps these symbols' rates fresh even when the boot's re-admission missed them
    /// (no answer is cached for them, so [`Self::rated_symbols`] does not list them), and says so when it cannot.
    journaled: Mutex<HashMap<AccountRef, Vec<(String, String)>>>,
    /// The age of the engine's standing rate for `(route key, currency)`, bound by the root from the core's
    /// snapshot ([`Self::bind_rate_rows`]): what the timer's "this rate is not being refreshed" line reads.
    rate_rows: OnceLock<RateRows>,
    /// `(route key, symbol)` -> when the gatewayhub last REFUSED the symbol (unknown, no tick size, ...), and
    /// why: not asked again for [`NEGATIVE_TTL`] (a flood of orders must not become a flood of lookups).
    /// A link failure or a busy daemon is never entered.
    failed: Mutex<HashMap<(AccountRef, String), (Instant, SymbolPropertiesRequestError)>>,
    /// Whether an account has an account-wide exposure ceiling armed, bound by the root from the
    /// policy and the account rows.
    exposure: OnceLock<ExposureCap>,
    /// Whether an account is a CASH account (decision 0338), bound by the root from the boot's account rows: what the
    /// boot's engines answer when no hot start spoke ([`EngineState::cash`]).
    cash_accounts: OnceLock<ExposureCap>,
    /// Route key -> what the HOT starts and stops of the account's engine left ([`EngineState`]). The
    /// cap outranks [`Self::exposure`], which describes the boot's rows: the door must answer for the
    /// engine that actually runs. Cap and generation share ONE lock, so they change together.
    engines: Mutex<HashMap<AccountRef, EngineState>>,
    /// The bound a boot round trip gets, set once by the backend that knows
    /// `config.gatewayhub_connect_wait_ms` ([`Self::set_boot_wait`]).
    boot_wait: OnceLock<Duration>,
    /// `Some` while the boot re-admission runs ([`Self::begin_boot`]).
    boot: Mutex<Option<Boot>>,
    /// The retry rounds in flight, by the thread that runs each ([`Self::begin_round`]): the boot's
    /// bound and `missed` short-circuit for THAT thread alone, so the door's own lookups keep the
    /// lease's `request_reply`.
    rounds: Mutex<HashMap<std::thread::ThreadId, Boot>>,
    /// An override of [`IDLE_TTL`] (tests).
    idle_ttl: OnceLock<Duration>,
    /// `(route key, symbol)` of an ADMITTED symbol of a venue that reaps one (`credentialed_limits::reaps_idle_admitted`) -> when the reaper first saw
    /// its engine hold nothing in it ([`Self::reap_idle_admitted`]); absent while the engine holds something, or the
    /// door has just asked for the symbol.
    idle_admitted: Mutex<HashMap<(AccountRef, String), Instant>>,
    /// `(route key, symbol)` -> when the door sent the engine a statement that GIVES the symbol back
    /// ([`SymbolAdmitter::release_requested`], decision 0205), for [`Self::settle_releases`] to finish once the
    /// published snapshot shows the engine no longer lists it. A re-admission of the symbol drops the entry.
    releasing: Mutex<HashMap<(AccountRef, String), Instant>>,
    /// `(venue, symbol)` pumps of admitted symbols the reaper closed -> when re-opening one last failed (`None`: it
    /// has not been tried). Cleared by the next subscribe of the pump, whoever makes it.
    reaped: Mutex<HashMap<(Venue, Symbol), Option<Instant>>>,
    /// An override of [`ADMITTED_IDLE_GRACE`] (tests).
    admitted_idle_grace: OnceLock<Duration>,
    /// `(route key, symbol)` -> where the rate timer's heal of an owed symbol stands ([`OwedBackoff`]).
    owed_backoff: Mutex<HashMap<(AccountRef, String), OwedBackoff>>,
    /// An override of [`OWED_RETRY_FIRST`] (tests).
    owed_retry_first: OnceLock<Duration>,
    /// What the account watcher knows about lane twins that a published block cannot say
    /// ([`Self::set_lane_twin_flags`]).
    twin_flags: Mutex<TwinFlags>,
    /// `(route key, symbol)` of a PAPER engine whose own symbol's contract value comes from the venue's demo login
    /// -> its last try ([`Self::state_paper_units`]).
    paper_units: Mutex<HashMap<(AccountRef, String), PaperUnitTry>>,
}

/// One account's lost trade link ([`TradeLeaseRegistry::set_trade_link_lost`]): since when, and why in the words the
/// frame carries with their twin (`crate::link_notes::framed`).
#[derive(Debug)]
struct TradeLinkLoss {
    since: Instant,
    words: String,
    says: Option<vike_errors::KeptError>,
}

/// One try of [`TradeLeaseRegistry::state_paper_units`] for a paper engine's own symbol.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PaperUnitTry {
    /// The engine generation it was made for ([`TradeLeaseRegistry::generation`]).
    generation: u64,
    /// Why it failed; `None`: the contract value was stated to that engine.
    failed: Option<String>,
}

/// The account watcher's last word on the lane twins ([`TradeLeaseRegistry::set_lane_twin_flags`]), both as route keys.
#[derive(Default)]
struct TwinFlags {
    /// Accounts that are an operator's REAL ones and spell a lane twin's label (no twin is derived for them).
    real: HashSet<AccountRef>,
    /// Lane twins kept up only to be closed: their row is gone and they still hold something.
    closing: HashSet<AccountRef>,
    /// Lane twins the node DERIVED from the rows and RUNS ([`TradeLeaseRegistry::set_derived_lane_twins`]): the positive
    /// evidence a `live` engine needs before the door treats it as the twin.
    derived: HashSet<AccountRef>,
    /// Every account the rows configure, by venue, or why they could not be read
    /// ([`TradeLeaseRegistry::set_configured_accounts`]). `None` until the watcher's first read.
    configured: Option<Result<HashMap<Venue, Vec<AccountRef>>, String>>,
}

/// Whether an engine built from `rows` for the account `route_key` carries an account-wide exposure ceiling:
/// the box-wide policy row (`policy_cap`), or the account's own `max_exposure` row (the engine takes
/// the tighter of the two, so either one means a ceiling). Rows that were not read, or could not be,
/// arm nothing: the engine reads the same rows the same way, so the door's answer is the engine's.
#[must_use]
pub fn rows_arm_a_cap(policy_cap: bool, rows: &AccountDirectory, route_key: AccountRef) -> bool {
    policy_cap
        || rows
            .rows()
            .and_then(Result::ok)
            .and_then(|rows| rows.max_exposure_of(route_key.venue.word(), route_key.label.text()))
            .is_some()
}

/// Whether an engine built from `rows` for the account `route_key` is a CASH account's (decision 0338): an active row
/// states `account.margin_mode = Cash` (`vike_secrets::AccountRows::margin_mode_of`, the reading the engine's mount
/// makes). Rows that were not read, or could not be, state nothing: the venue's marks, as the engine reads them.
#[must_use]
pub fn rows_state_cash(rows: &AccountDirectory, route_key: AccountRef) -> bool {
    rows.rows()
        .and_then(Result::ok)
        .and_then(|rows| rows.margin_mode_of(route_key.venue.word(), route_key.label.text()))
        == Some(vike_model::MarginMode::Cash)
}

/// **Which running lease is `venue`'s DEMO LOGIN, the one its price stream rides** (`login`,
/// `crate::feeds::paper_price_login`, the venue's credentialed row in `vike_gatewayhub_client::credentialed_limits`): for a
/// stream that logs in as the venue's DEFAULT account (ibkr's IB Gateway session), that account's own `demo` lease and no
/// other, so the order check and the stream always agree; for one that rides whatever session a running demo account
/// holds in the gatewayhub process (dukascopy's sidecar, fxcm's reconcile session), any `demo` lease of the venue, the
/// lowest route key so the answer is stable. `None` for any other venue (a keyless stream logs in to nothing), and when
/// no such lease runs. `leases` is `(route key, tier)` of every open lease (the route key carries the venue). Pure.
pub(crate) fn pick_demo_login(
    login: Option<CredentialedStreamLogin>,
    venue: Venue,
    leases: impl Iterator<Item = (AccountRef, vike_model::AccountTier)>,
) -> Option<AccountRef> {
    let mut demo = leases
        .filter(|(route_key, tier)| {
            route_key.venue == venue && *tier == vike_model::AccountTier::Demo
        })
        .map(|(route_key, _)| route_key);
    match login? {
        CredentialedStreamLogin::DefaultAccount => demo.find(|route_key| route_key.is_default()),
        CredentialedStreamLogin::AnyDemoSession => demo.min(),
    }
}

/// `symbol`'s tick size on `venue`'s KEPT instrument list (`vike_catalog::kept_row_of`: the row whose STORED user name
/// it is, decision 0290), or `None` when no list is held, the list has no such row, or the row states no tick.
fn kept_tick(venue: Venue, symbol: &str) -> Option<f64> {
    vike_catalog::kept_row_of(venue.word(), symbol)
        .map(|row| row.properties.tick_size)
        .filter(|tick| tick.is_finite() && *tick > 0.0)
}

/// The keyless facts look-up ([`TradeLeaseRegistry::bind_keyless_facts`]): for `(route_key, symbol)`, the symbol's
/// facts when the route key is a `paper` account's, `None` for any other account. A failure says what it DID
/// (`Refused`: the datahub's answer; any other word: a link that carried none) and its text.
type KeylessFacts = Box<
    dyn Fn(
            AccountRef,
            &str,
        ) -> Option<Result<vike_model::SymbolProperties, (FailureOutcome, String)>>
        + Send
        + Sync,
>;

/// What [`TradeLeaseRegistry::claim_pump`] decided for a symbol the door asks a price of.
enum Claim {
    /// The caller subscribes the pump.
    Subscribe,
    /// A pump is open (or opening): read the price.
    Held,
    /// The reaper is closing the pump: no price now, the retry subscribes afresh.
    Closing,
}

/// Remember a refusal of `key`, keeping the map within [`MAX_FAILED`]: a full map first drops what has
/// expired, and a refusal that still does not fit is simply not remembered (the next order asks again).
fn remember_refusal(
    failed: &mut HashMap<(AccountRef, String), (Instant, SymbolPropertiesRequestError)>,
    key: (AccountRef, String),
    why: SymbolPropertiesRequestError,
) {
    if failed.len() >= MAX_FAILED && !failed.contains_key(&key) {
        failed.retain(|_, (at, _)| at.elapsed() < NEGATIVE_TTL);
    }
    if failed.len() < MAX_FAILED || failed.contains_key(&key) {
        failed.insert(key, (Instant::now(), why));
    }
}

#[path = "trade_lease_registry_tests.rs"]
#[cfg(test)]
mod trade_lease_registry_tests;

#[path = "trade_lease_registry_gap_tests.rs"]
#[cfg(test)]
mod trade_lease_registry_gap_tests;

#[path = "trade_lease_registry_combo_legs_tests.rs"]
#[cfg(test)]
mod trade_lease_registry_combo_legs_tests;

#[path = "trade_lease_registry_cash_tests.rs"]
#[cfg(test)]
mod trade_lease_registry_cash_tests;
