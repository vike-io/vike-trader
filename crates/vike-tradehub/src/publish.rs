//! `publish` — the CoreSnapshot -> wire projection and the ONE publisher thread (headless two-layer
//! plan, Layer 2, PR-11; steal S9).
//!
//! ## The hot-path guarantee (the latency-gate merge condition)
//!
//! The publisher NEVER touches the vike-core hot fold. Its ONLY interaction with the core is a single
//! `snapshot_cell().load_full()` — an atomic arc-swap load of the already-published, coalesced
//! [`CoreSnapshot`] — done on ITS OWN thread. It then serializes ONCE per change and fans the frame
//! bytes out to subscribers. The core thread never serializes, never blocks on a client, and is not
//! aware a publisher exists. This is why `cargo test -p vike-core --release --test runtime_latency
//! -- --ignored` (the p99 < 10µs core-hop gate) is unaffected: no work is added to the fold, only a
//! reader of the arc-swap cell is added alongside it. Do NOT ever move serialization onto the core
//! thread or read anything but the cell here.
//!
//! ## Fan-out and lossiness (steal S9 / S6)
//!
//! On each change (the coalesced snapshot's `seq` advanced) heard by at least one subscriber (with none
//! it frames nothing, and the first to come is framed the current snapshot) the publisher [`project`]s the snapshot
//! ONCE to a [`CoreSnapshotWire`] (a shared [`PublishedFrame`]), keeps it as the newest, and wakes every subscriber's
//! [`PublisherMailbox`]; each subscriber's writer (`crate::server::observer_push`) builds its own patch, in numbers, from
//! the newest frame (protocol 6 has no plain, whole-frame-in-words subscription to frame once for).
//! A slow client's writer that slept through a wake builds from the newest frame when it wakes rather than
//! back-pressuring the publisher, so one stalled observer can never stall the fan-out or any other observer — the
//! observer is lossy by contract, exactly like the GUI's arc-swap read keeps only the latest. The publisher only ever
//! wakes (never writes a socket), so a subscriber whose own writer thread is blocked on a full OS send buffer is
//! completely isolated from the publisher and from every other subscriber.
//!
//! ## The observer on the other end of the wire
//!
//! This module and the [`crate::server`] it feeds are the CI-testable core of PR-11. The GUI half
//! landed separately in #733 as `vike-app --observe`, and since the desktop lost its local core it
//! is the ONLY mode `vike-desktop` has: `crates/vike-tradehub-client/src/observe_decode.rs`'s
//! `wire_to_core` turns each [`CoreSnapshotWire`] this module projects back into a `CoreSnapshot` for
//! the panels, received over a `vike_tradehub_client::TradehubCoreHandle`. Nothing on that side is
//! wired here. ⚠ This section was headed "vike-app is a deferred follow-up" until 2026-09-28, two months
//! after the follow-up landed.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use vike_model::orders::client_id::OrderSessionsRead;

use arc_swap::ArcSwap;
use vike_execution::{
    ArmingNotRunningView, CoreSnapshot, OrderEmulationStopView, OrderEmulationView, OrderHeldView,
    OrderView, PositionView, RecentLine, RecentNotes, ReconcileAlertView, VenueBlock,
};
use vike_hub_protocol::frame::{BodyCodec, write_reply_as};
use vike_marketdata::Bar;
use vike_model::accounts::account_keys::{AccountNamed, AccountRef};
use vike_model::orders::client_id::OrderIdKey;
use vike_order_sessions::OrderSessions;
#[cfg(doc)]
use vike_tradehub_client::proto::Response;
use vike_tradehub_client::wire::{
    ArmingNotRunningViewWire, BalanceWithheldWire, BarSeriesWire, BarWire, CoreCountersWire,
    CoreSnapshotWire, HubIdentityWire, JournalWire, LogLinesWire, OrderEmulationStopViewWire,
    OrderEmulationViewWire, OrderHeldViewWire, OrderViewWire, PositionViewWire, PriceLinkDownWire,
    RecentNoteWire, ReconcileAlertViewWire, TradeLinkDownWire, VenueBlockWire, VenueLinkDownWire,
};

pub(crate) mod door_reads;
mod fan_out;
mod mailbox;
mod mount_rows;
mod node_readings;
pub(crate) mod observe_words;
mod observer_stream;
mod projection;
mod wiring;

use fan_out::run_publisher;
use mailbox::{MailboxInner, ReaderWords};
use mount_rows::MountTopology;
use observer_stream::EventLog;
use projection::{
    project_bar_series, project_core_held_stop, project_counters, project_emulated, project_held,
    project_not_running, project_order, project_position, project_recent_notes,
    project_reconcile_alert, project_venue,
};

/// Per-subscriber mailbox depth. A handful of frames is ample slack for a briefly-busy but live
/// consumer; once exceeded, the OLDEST frame is dropped (a stale snapshot a live consumer would have
/// skipped past anyway). Small on purpose — a large buffer would only delay a slow client's frames,
/// never help, since the observer wants the LATEST state, not a backlog.
const MAILBOX_CAP: usize = 8;

/// How often the publisher samples the arc-swap cell for a `seq` change. The core publishes coalesced
/// at ≥16 ms, so a ~15 ms poll never misses a distinct publish for long and adds no measurable load
/// (one atomic Arc load per tick). It is a plain sleep loop — no timer, no core interaction.
const POLL_INTERVAL: Duration = Duration::from_millis(15);

/// How often the publisher looks whether a hub link moved ([`NodeReadings::link_mark`]). A look takes a lock per lease and
/// per price dial, so not at [`POLL_INTERVAL`]; a quarter of a second is nothing against an outage.
const LINK_CHECK_EVERY: Duration = Duration::from_millis(250);

/// While a link stays down, a quiet node still pushes a frame this often, so a pushed frame's `down_ms` does not stand
/// still at what the first frame of the outage said (a subscriber reads the last frame it got, not the node's clock).
const LINK_AGE_STEP_MS: u64 = 5_000;

/// [`NodeReadings::link_mark`]: the trade links `(route key, closed, age step)`, the price links `(venue, age step)`, the
/// venue paths down `(route key, why, failed restarts)` and those said to be up.
type LinkMark = (
    Vec<(AccountNamed, bool, u64)>,
    Vec<(vike_model::Named<vike_model::Venue>, u64)>,
    Vec<(AccountNamed, Option<vike_errors::KeptError>, u32)>,
    Vec<AccountNamed>,
);

/// **One reading of the hub links.** A frame carries one and the publisher keeps its mark, so what the next look is
/// compared with is what the last frame SAID ([`run_publisher`]), however that frame came to be framed.
#[derive(Default)]
struct LinkReading {
    trade: Vec<TradeLinkDownWire>,
    price: Vec<PriceLinkDownWire>,
    path: Vec<VenueLinkDownWire>,
    path_up: Vec<AccountNamed>,
}

impl LinkReading {
    fn mark(&self) -> LinkMark {
        (
            self.trade
                .iter()
                .map(|l| (l.route_key.clone(), l.closed, l.down_ms / LINK_AGE_STEP_MS))
                .collect(),
            self.price.iter().map(|l| (l.venue, l.down_ms / LINK_AGE_STEP_MS)).collect(),
            self.path
                .iter()
                .map(|l| (l.route_key.clone(), l.why_says.clone(), l.failed_restarts))
                .collect(),
            self.path_up.clone(),
        )
    }
}

// ---------------------------------------------------------------------------------------------
// Projection: CoreSnapshot -> CoreSnapshotWire (the rendered display subset the GUI needs).
// ---------------------------------------------------------------------------------------------

/// The engine blocks a frame carries. The core's list only grows (decision 0169 item 7), so an account that
/// stopped and started again (a deactivation and an activation, a tier change) has TWO blocks under one route
/// key: the stopped engine's, and the new one's after it. Every consumer resolves a block by route key and takes
/// the first, which would be the stale one, so the frame carries the NEWEST block of each key. A stopped account
/// that did NOT start again keeps its block: its position is still valued and still shown (item 5). A PLACEHOLDER
/// is no account and is never carried: a core's that started with no account (`vike_core::NO_ACCOUNT_ROUTE_KEY`,
/// owner 2026-11-15) and a not-running account's that a mount waits on (`vike_core::not_running_placeholder`,
/// decision 0305's ruling 3), whose account reads its NOT RUNNING row. Both are STAND-INS
/// (`vike_execution::VenueBlock::stand_in`), which no account's engine is.
pub(crate) fn current_venue_blocks(blocks: &[VenueBlock]) -> impl Iterator<Item = &VenueBlock> {
    blocks.iter().enumerate().filter_map(move |(i, block)| {
        let superseded = blocks[i + 1..].iter().any(|later| later.route_key == block.route_key);
        (!superseded && !is_placeholder_block(block)).then_some(block)
    })
}

/// Whether `block` is a core's placeholder ([`current_venue_blocks`]), never an account's.
fn is_placeholder_block(block: &VenueBlock) -> bool {
    block.stand_in
}

/// The NOT RUNNING row of the account under `route_key`: the node-side twin of
/// `vike_tradehub_client::wire::CoreSnapshotWire::stopped_row`, whose doc says why the key alone decides.
pub(crate) fn stopped_row(
    not_running: &[ArmingNotRunningView],
    route_key: AccountRef,
) -> Option<&ArmingNotRunningView> {
    not_running.iter().find(|row| row.account_key() == Some(route_key))
}

/// The route keys of the engines that RUN: the newest block of each key ([`current_venue_blocks`]), minus the
/// accounts in `not_running` (their stopped engine's block stays published, decision 0169 item 5).
/// [`PublisherHandle::engine_route_keys`] reads it.
pub(crate) fn running_route_keys(
    blocks: &[VenueBlock],
    not_running: &[vike_execution::ArmingNotRunningView],
) -> Vec<AccountRef> {
    current_venue_blocks(blocks)
        .filter(|block| stopped_row(not_running, block.route_key).is_none())
        .map(|block| block.route_key)
        .collect()
}

/// The cross-venue equity of the blocks a frame carries ([`current_venue_blocks`]), which is NOT always the
/// core's `Portfolio::equity_total`. The core sums EVERY engine it ever held (a stop is "a zero step" for its
/// drawdown curve, `vike_core`'s `stop_engine_hot`), so an account that stopped and started again adds its stopped
/// engine's last equity to the new engine's: the venue wallet both adopted is counted twice, and the figure
/// stops being the sum of the rows beside it. Measured on the CI box (drill `n078-B1`, 2026-10-19): one deactivate and
/// activate of binance's demo account moved `equity_total` by the spot wallet's 4984.80 on top of the twin's own
/// 4996.01 (`wallet_venues` named `binance` three times). With nothing superseded this is the core's figure
/// bit for bit, so a node that never restarted an account publishes the number it always did. A stopped account
/// that did not start again keeps its block, as the rows do (decision 0169 item 5).
///
/// ONE currency, as the core's figure is: the PRIMARY block's group (`Portfolio::primary_currency`), because the
/// blocks of an engine in another currency are not in the primary's (decision 0183, item 13). A frame's other
/// groups are read off its blocks' `ledger_currency`.
pub(crate) fn current_equity_total(portfolio: &vike_execution::Portfolio) -> f64 {
    if current_venue_blocks(&portfolio.venues).count() == portfolio.venues.len() {
        portfolio.equity_total
    } else {
        let primary = portfolio.primary_currency();
        vike_math::summation::compensated_sum(
            current_venue_blocks(&portfolio.venues)
                .filter(|v| v.ledger_currency == primary)
                .map(|v| v.equity),
        )
    }
}

/// The bounded per-series closed-bar tail the node ships to observers. The core's own `closed` vec is
/// UNBOUNDED (it grows for the whole session — the fold never trims it), so the cap MUST be applied
/// HERE at the projection edge: `project` runs on every `seq` bump (far more frequent than bar closes),
/// and `frame_snapshot` `.expect()`s the body fits `MAX_FRAME_LEN` — an unbounded history would both
/// re-serialize the whole growing vec many times/sec AND eventually panic the framer. ~300 = a chart's
/// worth.
const CHART_BARS_CAP: usize = 300;

/// Cap on the NUMBER of series ONE published frame carries — [`CHART_BARS_CAP`]'s other half.
///
/// The bar lane costs `series × CHART_BARS_CAP` candles re-serialized on EVERY `seq` bump (~38/s on
/// the live node), so the frame needs a bound in BOTH dimensions. The venue/symbol filter this
/// replaced was supplying the second one by accident — while being wrong about which series it
/// kept, see [`project_bar_series`] — so removing it without putting a real bound in its place
/// would trade a silent emptiness for an unbounded frame.
///
/// 16 × 300 candles is ~0.4 MB of JSON per frame: far under `MAX_FRAME_LEN` (64 MiB, which
/// [`frame_snapshot`] `.expect()`s), and far above any mount table this daemon wires. It is a
/// CEILING over a set already bounded by the feeds a mount subscribed, not an expected working
/// limit — a node that reaches it holds more series than a human is charting.
const MAX_BAR_SERIES: usize = 16;

/// Warn ONCE that a frame dropped series past [`MAX_BAR_SERIES`]. The publisher re-projects at the
/// publish cadence, so an unconditional warn would be a log flood — and a dropped series is a
/// standing configuration fact, not an event, so the first line says everything a later one would.
/// It warns AT ALL because a silently-missing bar series is precisely the failure this function was
/// fixed for.
fn warn_series_truncated(total: usize) {
    static WARNED: AtomicBool = AtomicBool::new(false);
    if WARNED.compare_exchange(false, true, Ordering::Relaxed, Ordering::Relaxed).is_ok() {
        tracing::warn!(
            series = total,
            cap = MAX_BAR_SERIES,
            "this node holds more bar series than one published frame carries; the excess is \
             dropped from the observer chart lane (mounted series are kept first)"
        );
    }
}

/// Project a rendered [`CoreSnapshot`] to the standalone [`CoreSnapshotWire`] the node publishes. Pure
/// over its arguments — a read-only mapping of the display fields, never a fold. This is the ONE
/// place the core snapshot shape crosses into the versioned wire schema. `identity` is the node's
/// process-static identity block (split-plane B3), threaded from [`spawn`]'s caller; `None`
/// publishes the pre-identity shape byte-identically.
///
/// `not_running` is the node's process-static list of the accounts it does NOT run (decision 0156;
/// `vike_tradehub_core::RuntimeAssembly::not_running`), attached HERE, off the fold: the core publishes none of them
/// (`vike_execution::CoreSnapshot::not_running`'s doc says why), so the frame's list is this one. Empty
/// writes no key, byte-identically to a node with every account running.
pub fn project(
    snap: &CoreSnapshot,
    identity: Option<&HubIdentityWire>,
    not_running: &[ArmingNotRunningView],
) -> CoreSnapshotWire {
    CoreSnapshotWire {
        identity: identity.cloned(),
        not_running: not_running.iter().map(project_not_running).collect(),
        // Stamped by `frame_snapshot`, off the fold, from the account watcher's list.
        key_changed: Vec::new(),
        // Stamped by `NodeReadings::stamp` from the lease registry's balance gates: the core holds none.
        balance_withheld: Vec::new(),
        // ...and the venue paths that are down or said to be up, stamped beside it from the lease registry.
        venue_link_down: Vec::new(),
        venue_path_up: Vec::new(),
        // ...and this node's own links to the other two hubs, from the same registry.
        trade_link_down: Vec::new(),
        price_link_down: Vec::new(),
        price_dials_up: None,
        // The operator's armed core-held reduce-only stops, which only the core knows: copied as the
        // core published them (an empty list is not on the wire).
        core_held_stops: snap.core_held_stops.iter().map(project_core_held_stop).collect(),
        // Every order the core emulates, one list (decision 0275), copied as published (none writes no key).
        emulated_orders: snap.emulated_orders.iter().map(project_emulated).collect(),
        reconcile: snap.reconcile.alerts.iter().map(project_reconcile_alert).collect(),
        // Copied, never recomputed here. `accounts_epoch_of` is the ONE digest and the core already
        // ran it over the engines themselves; a second call at the projection edge would be a
        // second answer to "which accounts does this node mount", computed from a different vantage
        // point at a different moment.
        accounts_epoch: snap.accounts_epoch,
        sequence: snap.sequence,
        // The primary engine's typed names, copied (a placeholder's none kept as the empty word, written `""`).
        venue: snap.venue.map_or(
            vike_model::Named::Unknown(vike_marketdata::Symbol::EMPTY),
            vike_model::Named::Known,
        ),
        symbol: snap.symbol,
        trading_state: snap.trading_state,
        balance: snap.balance,
        equity_total: current_equity_total(&snap.portfolio),
        venues: current_venue_blocks(&snap.portfolio.venues).map(project_venue).collect(),
        // Each row's keys copied: said as their text where the frame is framed, inside the snapshot's own table
        // (`projection::frame_wire`), off the fold.
        orders: snap.orders.iter().map(|o| project_order(o)).collect(),
        positions: snap.positions.iter().map(project_position).collect(),
        held_exits: snap.held_exits.iter().map(project_held).collect(),
        // The core's ring lines and its fault's words stay home (protocol 6): their twins ride, `recent_notes` below
        // and the fault's `error`.
        error: snap.error.clone(),
        bars: project_bar_series(snap),
        // The publisher's own readings of the node, stamped by `frame_snapshot` (the doc of
        // `NodeReadings`): this projection is pure over the core snapshot and carries none of them.
        uptime_ms: None,
        halt_sentinel: None,
        // The currency `equity_total` and every other total of this frame are in, STATED because the frame's
        // first block need not be the primary's (the newest block of each account is carried, so a primary
        // that restarted moves to the end). `None`, so absent from the frame, for the dollar group.
        primary_currency: vike_model::Asset::from_word(snap.portfolio.primary_currency().as_str()),
        // Stamped by `snapshot_wire_reading`, when it is framed.
        published_ms: 0,
        counters: Some(project_counters(&snap.counters)),
        // The process's own line counts, stamped by `NodeReadings::stamp_reading`: the core holds none.
        log_lines: None,
        // The alert mount's count, stamped by `NodeReadings::stamp_reading` too.
        alert_deliveries_failed: None,
        // The journal watch's last measure, stamped by `NodeReadings::stamp_reading` too.
        journal: None,
        // The core's notes on a linked group, copied as published: ALWAYS said, empty before the first, so an observer
        // tells this node from one that predates the field.
        group_notes: Some(snap.group_notes.as_deref().map(<[_]>::to_vec).unwrap_or_default()),
        recent_notes: Some(project_recent_notes(snap.recent_notes.as_ref())),
    }
}

// ---------------------------------------------------------------------------------------------
// What the OBSERVER STREAM is handed beside the bytes: the settings rows, the wire, the event serials.
// ---------------------------------------------------------------------------------------------

/// **The observer stream's two settings rows** (`config.observer_frames_per_second`, `config.observer_frame_compression`),
/// read once by the daemon's root and handed to the publisher ([`PublisherHandle::with_observer_stream`]). The default is
/// both OFF, which sends every subscriber the frames this publisher always sent, byte for byte. What each does is
/// `crate::server::observer_push`'s module doc.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ObserverStream {
    /// At most this many frames a second to each subscriber; `0` is off.
    pub frames_per_second: u32,
    /// Deflate the frames of a subscriber that asked for it.
    pub compression: bool,
}

impl ObserverStream {
    /// The shortest gap between two frames to one subscriber, `None` with the cap off.
    pub fn frame_gap(&self) -> Option<Duration> {
        (self.frames_per_second > 0).then(|| Duration::from_secs(1) / self.frames_per_second)
    }
}

/// One publish as the observer stream holds it: the wire, which every subscriber's writer builds its own frames from
/// (`crate::server::observer_push`), and the table its keys are.
pub(crate) struct PublishedFrame {
    pub(crate) wire: CoreSnapshotWire,
    /// The table [`Self::wire`]'s order keys are (the snapshot's `order_sessions`, the core's): every frame and patch
    /// of it is serialized inside it (a numbered writer's lease over it), so each of our keys writes its numbers.
    pub(crate) sessions: Arc<dyn OrderSessionsRead>,
}

/// What woke a shaped subscription's writer ([`PublisherSubscription::wait_shaped`]).
#[derive(Debug)]
pub(crate) enum ShapedWake {
    /// The mailbox is closed: the publisher stopped, or the subscriber left.
    Closed,
    /// A frame was pushed since the last look (`framed`; the writer takes the publisher's newest, never the queue), the
    /// reader said something, or the wait ran out.
    Woke { framed: bool, words: ReaderWords },
}

// ---------------------------------------------------------------------------------------------
// What the PUBLISHER knows about the node and the core does not.
// ---------------------------------------------------------------------------------------------

/// When this process started, as far as the daemon can tell: the FIRST call fixes it.
///
/// `tradehub_cli.rs`'s `run` asks for it before it reads its arguments, so the clock is the process's
/// own and not the publisher's: the publisher is spawned only once the accounts are up, which can be
/// minutes after the process started, and an uptime counted from there would call a node that
/// restarted two minutes ago "up for ten seconds". A process that never asked early (a test, a tool)
/// gets the instant of its first frame, which is the age of its publisher.
pub fn process_started() -> Instant {
    static STARTED: OnceLock<Instant> = OnceLock::new();
    *STARTED.get_or_init(Instant::now)
}

/// **The readings the publisher itself takes of the node and stamps onto every frame it builds**
/// ([`CoreSnapshotWire::uptime_ms`], [`CoreSnapshotWire::halt_sentinel`], [`OrderViewWire::age_ms`],
/// [`CoreSnapshotWire::log_lines`], [`CoreSnapshotWire::alert_deliveries_failed`], [`CoreSnapshotWire::journal`]), after
/// [`project`] and off the fold: the core holds none of them, and a field of `vike_execution::CoreSnapshot`
/// would put a clock read, or a file stat, on the measured hot path's side of the line. `project`
/// stays pure over its arguments and its golden JSON is untouched; a frame is `project` plus
/// [`Self::stamp`].
///
/// One value per publisher, shared by its thread (push frames) and by every connection thread that
/// answers a `Request::Snapshot` ([`PublisherHandle::snapshot_frame_now`]), which is why the state is
/// behind a `Mutex`/`OnceLock`: each reader of the same node must see the same first-seen instants.
#[derive(Default)]
struct NodeReadings {
    /// The first instant this process saw each order that was not terminal, by its key in the core's one order table
    /// (the snapshots' `order_sessions`, one per process, so a key names one order for the process's life). An
    /// order that ended (or left the registry) is dropped by the next [`Self::stamp`], so the map
    /// holds only what rests, however long the registry (which never prunes) has grown.
    first_seen: Mutex<BTreeMap<OrderIdKey, Instant>>,
    /// **How every order this process published ENDED, by its key** (as [`Self::first_seen`]). The core's list lets an
    /// ended order go an hour after it ended (`vike_core::snapshot::ENDED_ORDER_PUBLISH_MS`), and the door still refuses
    /// a command that brings its id again, in its status's words ([`PublisherHandle::orders_named_by`]), as it did while
    /// the list held every order. The key and the status only (what that refusal reads), never the order's view.
    ended: Mutex<BTreeMap<OrderIdKey, vike_model::OrderStatus>>,
    /// The HALT sentinel's path, handed over by the daemon's composition root
    /// ([`PublisherHandle::with_halt_sentinel_path`]). Unset = this publisher was never told where the
    /// switch is, and the frame says nothing about it (`halt_sentinel: None`), which is not "clear".
    halt_path: OnceLock<PathBuf>,
    /// The lease registry the control edge also reads ([`PublisherHandle::with_symbol_sources`]), asked for the
    /// accounts whose venue balance the node holds back
    /// ([`crate::server::symbol_admission::AccountReadiness::balance_withheld`]) and why a start was refused. Unset = a
    /// node with no gatewayhub lease: the frame lists none, as an older node's does.
    readiness: OnceLock<Arc<dyn crate::server::symbol_admission::AccountReadiness>>,
    /// The same registry, asked for the node's links ([`crate::server::symbol_admission::LinkHealth`]). Unset = none
    /// listed.
    link_health: OnceLock<Arc<dyn crate::server::symbol_admission::LinkHealth>>,
    /// The alert mount's count of alerts that failed every ask ([`PublisherHandle::count_alert_deliveries`]). Unset =
    /// no alerting mounted, which nothing failed in: the frame says `0`.
    alert_deliveries_failed: OnceLock<Arc<AtomicU64>>,
    /// The journal watch's last measure ([`PublisherHandle::show_journal`]). Unset = no journal watched: the frame says
    /// nothing of it.
    journal: OnceLock<Arc<Mutex<Option<JournalWire>>>>,
}

// ---------------------------------------------------------------------------------------------
// Mailbox: a bounded, drop-oldest, single-producer/single-consumer wake queue.
// ---------------------------------------------------------------------------------------------

/// A per-connection BOUNDED, DROP-OLDEST queue of WAKES: the publisher [`push`](PublisherMailbox::push)es one per
/// publish (never blocking), and the connection's writer builds its frame from the publisher's newest
/// ([`PublisherSubscription::wait_shaped`]), so a wake it slept through is one it never needed — the lossy-observer
/// contract.
pub struct PublisherMailbox {
    inner: Mutex<MailboxInner>,
    cv: Condvar,
    cap: usize,
}

// ---------------------------------------------------------------------------------------------
// Publisher: the poll+fan-out thread and its registry of subscribers.
// ---------------------------------------------------------------------------------------------

struct Subscriber {
    id: u64,
    /// Its writer builds its own frames from [`RegistryInner::last_frame`] and is only woken.
    mailbox: Arc<PublisherMailbox>,
}

struct RegistryInner {
    subs: Vec<Subscriber>,
    /// The most recently framed snapshot, handed to a NEW subscriber immediately so it renders
    /// current state without waiting for the next change, and the one a shaped subscriber's writer builds from.
    last_frame: Option<Arc<PublishedFrame>>,
}

struct PublisherShared {
    /// The core's published snapshot cell — read (never written) via `load_full`. This is the ONLY
    /// coupling to the core, and it is off the hot fold by construction.
    cell: Arc<ArcSwap<CoreSnapshot>>,
    /// The node's process-static identity block (split-plane B3), stamped into every published
    /// frame. `None` = an identity-less node (publishes the pre-identity wire shape verbatim).
    identity: Option<HubIdentityWire>,
    /// The node's process-static per-mount rows (split-plane I10) — one `MountViewWire` per mounted
    /// strategy, in mount order; the server's source for the `StrategyStatus` mounts `Vec`. Empty
    /// = the pre-I10 caller shape, where the server derives the one row from `identity` instead
    /// (see `server.rs`'s `Request::StrategyStatus` arm). NOT stamped into pushed frames — the
    /// wire snapshot carries only the identity block, exactly as before.
    mounts: Vec<vike_tradehub_client::wire::MountViewWire>,
    /// The node's list of the accounts it does NOT run, each with why (decision 0156;
    /// `vike_tradehub_core::RuntimeAssembly::not_running`): stamped into every published frame
    /// ([`project`]), and read by the control edge so a command addressed to one is refused with
    /// its reason. Empty = every account the node knows runs (or a caller with no node). Static from
    /// start until decision 0169: an account started in the running node leaves it
    /// ([`PublisherHandle::set_not_running`]), so it is a cell, not a field.
    not_running: ArcSwap<Vec<ArmingNotRunningView>>,
    /// The route keys of the RUNNING accounts whose key in the database differs from the one their session
    /// started with ([`PublisherHandle::set_key_changed`]); stamped into every frame beside `not_running`.
    key_changed: ArcSwap<Vec<AccountRef>>,
    /// What the publisher reads off the node itself and stamps onto every frame ([`NodeReadings`]).
    facts: NodeReadings,
    /// Where the core records its runtime mounts ([`PublisherHandle::with_mount_topology_dir`]).
    topology: OnceLock<MountTopology>,
    /// Raised by [`PublisherHandle::set_not_running`]: the publisher thread frames the current snapshot once
    /// more even though its `seq` did not move, so a changed list reaches subscribers without waiting for the
    /// core's next publish.
    reframe: AtomicBool,
    /// The observer stream's settings rows ([`PublisherHandle::with_observer_stream`]); unset is both off.
    observer_stream: OnceLock<ObserverStream>,
    /// What each `.rs` mount the start deactivated for its BUILD says now (the owner's ruling of 2026-11-14), read by
    /// [`PublisherHandle::mount_rows_now`] and [`Self::identity_now`]; set once by [`PublisherHandle::with_mount_builds`].
    /// Unset on a node whose every mount ran at the start.
    mount_builds: OnceLock<crate::config::MountBuilds>,
    /// The identity [`Self::identity_now`] last made, with the [`crate::config::MountBuilds::generation`] it was made
    /// at (`None` inside: the boot's serves). Reused while the generation holds, so a frame rebuilds no line.
    identity_made: Mutex<Option<(u64, Option<Arc<HubIdentityWire>>)>>,
    /// Every recent-event line the publisher thread framed, numbered ([`EventLog`]).
    events: Mutex<EventLog>,
    reg: Mutex<RegistryInner>,
    next_id: AtomicU64,
    stop: AtomicBool,
}

/// One mount as the LIVE core reports it: the id an `UpdateParams` addresses it by, its series key
/// and its typed params. What [`PublisherHandle::live_mount_params`] returns, in the core's mount
/// order.
#[derive(Debug, Clone, PartialEq)]
pub struct MountLiveParams {
    /// `vike_execution::MountView::mount_id`: the stored, sanitized mount id.
    pub mount_id: vike_model::MountId,
    /// The mount's series key, as the core's row holds it (`None`: the row names none).
    pub venue: Option<vike_model::Venue>,
    pub symbol: vike_marketdata::Symbol,
    pub interval: Option<vike_marketdata::interval::BarInterval>,
    /// The mount's own answer (`vike_model::Strategy::params`' default is `None`), as the core's
    /// serde JSON.
    pub typed_params: Option<serde_json::Value>,
    /// `vike_execution::MountView::latched`: the mount's budget latch is spent (decision 0239).
    pub latched: bool,
    /// `vike_execution::MountView::stopped`: why the mount is stopped, `None` while it runs.
    pub stopped: Option<vike_execution::MountStopCause>,
}

/// A cheap, cloneable handle to the running publisher: `subscribe_shaped` to
/// join the fan-out, [`snapshot_frame_now`](PublisherHandle::snapshot_frame_now) for a point-in-time
/// frame, and [`shutdown`](PublisherHandle::shutdown) to stop the thread and release subscribers.
#[derive(Clone)]
pub struct PublisherHandle {
    shared: Arc<PublisherShared>,
    /// The poll thread's join handle, shared so any clone may [`shutdown`](Self::shutdown) once.
    join: Arc<Mutex<Option<JoinHandle<()>>>>,
    /// Where the control edge looks up the facts of a symbol an engine was not started on
    /// (`crate::server::symbol_admission`); `None` on a node with no gatewayhub lease to ask.
    /// Process-static like `not_running`, set once by [`Self::with_symbol_sources`] before the handle
    /// is cloned into the server.
    admitter: Option<Arc<dyn crate::server::symbol_admission::SymbolAdmitter>>,
    /// Where an operator's venue read is asked (`crate::server::venue_read`), set with [`Self::admitter`].
    venue_reads: Option<Arc<dyn crate::server::symbol_admission::VenueReads>>,
    /// The node's LATE-RETRY memory (decision 0270, D7): the order client ids its orders used before the last
    /// restart, which the control door refuses (`ControlLimits::with_boot_order_client_ids`). Process-static like
    /// [`Self::admitter`], set once by [`Self::with_boot_order_client_ids`] before the handle is cloned into the server;
    /// EMPTY on a node with no journal.
    boot_order_client_ids: Arc<std::collections::HashSet<String>>,
    /// The session the core mints its own order client ids under (`vike_core::CoreHandle::order_client_id_session`),
    /// whose id space the control door refuses (`ControlLimits::with_order_client_id_session`). Set once by
    /// [`Self::with_order_client_id_session`] like [`Self::boot_order_client_ids`]; EMPTY until then.
    order_client_id_session: Arc<str>,
    /// The core's order-session table, which the Preview looks a cancel's or a modify's id up in as the send does
    /// (`crate::server::control::lowering::unknown_order_refusal`). Set once by [`Self::with_order_sessions`] like
    /// [`Self::order_client_id_session`]; `None` until then.
    order_sessions: Option<Arc<dyn OrderSessionsRead>>,
}

/// A live subscription: holds the receive [`PublisherMailbox`] and DEREGISTERS from the publisher on drop, so
/// a connection's writer thread ending cleans up its registry slot automatically.
pub struct PublisherSubscription {
    shared: Arc<PublisherShared>,
    id: u64,
    mailbox: Arc<PublisherMailbox>,
}

/// Spawn the publisher thread over the core's snapshot `cell` (from `CoreHandle::snapshot_cell()`).
/// The thread polls the cell for a `seq` change, projects+frames each new snapshot ONCE, and fans the
/// bytes to every subscriber. Returns a [`PublisherHandle`]; the server clones it to register
/// connections.
pub fn spawn(
    cell: Arc<ArcSwap<CoreSnapshot>>,
    identity: Option<HubIdentityWire>,
) -> PublisherHandle {
    spawn_with_mounts(cell, identity, Vec::new(), Vec::new())
}

/// [`spawn`] with the node's per-mount rows (split-plane I10): one
/// [`vike_tradehub_client::wire::MountViewWire`] per mounted strategy, in mount order — what the
/// server's `StrategyStatus` read verb answers with. [`spawn`] passes an EMPTY vec, under which
/// the server falls back to deriving the one row from `identity` (the pre-I10 behaviour,
/// byte-identical for every existing caller).
///
/// `not_running` is the node's list of the accounts it does NOT run (decision 0156,
/// `vike_tradehub_core::RuntimeAssembly::not_running`), published with every frame; [`spawn`] passes none.
pub fn spawn_with_mounts(
    cell: Arc<ArcSwap<CoreSnapshot>>,
    identity: Option<HubIdentityWire>,
    mounts: Vec<vike_tradehub_client::wire::MountViewWire>,
    not_running: Vec<ArmingNotRunningView>,
) -> PublisherHandle {
    let shared = Arc::new(PublisherShared {
        cell,
        identity,
        mounts,
        not_running: ArcSwap::from_pointee(not_running),
        key_changed: ArcSwap::from_pointee(Vec::new()),
        facts: NodeReadings::default(),
        topology: OnceLock::new(),
        reframe: AtomicBool::new(false),
        observer_stream: OnceLock::new(),
        mount_builds: OnceLock::new(),
        identity_made: Mutex::new(None),
        events: Mutex::new(EventLog::default()),
        reg: Mutex::new(RegistryInner { subs: Vec::new(), last_frame: None }),
        next_id: AtomicU64::new(0),
        stop: AtomicBool::new(false),
    });

    let thread_shared = Arc::clone(&shared);
    let join = std::thread::Builder::new()
        .name("th-publish".into())
        .spawn(move || run_publisher(thread_shared))
        .expect("spawn th-publish thread");

    PublisherHandle {
        shared,
        join: Arc::new(Mutex::new(Some(join))),
        admitter: None,
        venue_reads: None,
        boot_order_client_ids: Arc::default(),
        order_client_id_session: Arc::from(""),
        order_sessions: None,
    }
}

/// Whether a subscriber is registered. With none, the newest frame is dropped too, under the same lock: the change
/// the caller frames nothing for makes it stale, and a subscriber that comes now must be handed the fresh frame the next
/// poll makes (`PublisherHandle::subscribe_shaped`), never that one.
fn listened(shared: &PublisherShared) -> bool {
    let mut g = shared.reg.lock().expect("registry poisoned");
    g.subs.retain(|s| !s.mailbox.is_closed());
    if g.subs.is_empty() {
        g.last_frame = None;
    }
    !g.subs.is_empty()
}

/// The orders in a published snapshot's `orders` that `cmd` names, for the two verbs that carry a
/// order client id of their own and the give-back of a symbol. Every other command gets an empty
/// `Vec`, which allocates nothing.
///
/// * **A `Modify` names every row of its id, any account and status**, as a `Cancel` does: the several-accounts
///   gate counts them as the core counts the engines holding the id (decision 0207's amendment of 2026-11-28; the
///   owner's A6 of 2026-11-29: a FILLED row on one account and an open one on another named the open one alone,
///   so the door Acked a modify the core then refused). Every gate that reads the order a modify CHANGES asks for
///   its OPEN row itself (not terminal, `vike_execution::CoreSnapshot::open_order`'s question): the notional
///   ceiling's way to the instrument it rests on, the stopped-account refusal's way to its account.
/// * **A `Submit` names the order that already carries its id, in ANY status**, FILLED included:
///   `crate::server::refusal::order_client_id_reuse_refusal`'s input. A terminal order is exactly the case that
///   gate exists for.
/// * **An `UnadmitSymbol` names every order in its symbol that has not ended**, any account (case
///   ignored, the engine's question: `Engine::unadmit_symbol` refuses on a status that is not
///   terminal): `crate::server::unadmit::plan_unadmit`'s input, which keeps the ones of the addressed
///   account by their route key.
/// * **A `Cancel` names every order of its id, any account and status**: the verbs naming an order by its text alone
///   are the core's table (`OrderIntent::order_client_ids_named_by_text`), and
///   `crate::server::refusal::order_on_several_accounts_refusal` refuses one whose id two accounts' orders carry.
///
/// Filtering here, before the clone, is the point of the signature: `orders` is every open order of every
/// engine and every one that ended within the hour (`vike_core::snapshot::ENDED_ORDER_PUBLISH_MS`), so cloning
/// it per command would grow with the node's trading, while the one order a command names is a single small clone.
///
/// ONE function behind [`PublisherHandle::orders_named_by`], so the send and the Preview cannot
/// disagree about which order a command names; that handle adds a STAND-IN view ([`stand_in_view`]) for an id
/// `orders` does not carry: an order the node holds itself (`EMULATED`, [`held_by_node`]) or an ended one the list let go.
///
/// The command's ids are TEXT (operator input); each is looked up ONCE in `sessions` (the snapshot's `order_sessions`,
/// the table the rows' keys are said in) without adding to it, and the rows are compared by key: a text the table holds
/// no key for names no row.
pub(crate) fn named_orders(
    cmd: &vike_tradehub_client::wire::CommandWire,
    orders: &[Arc<OrderView>],
    sessions: &dyn OrderSessionsRead,
) -> Vec<OrderView> {
    use vike_tradehub_client::wire::CommandWire;
    let copy = |o: &Arc<OrderView>| OrderView::clone(o);
    // The rows of the one id `text` names.
    let rows_of = |text: &str| -> Vec<OrderView> {
        let Some(key) = sessions.lookup(text) else { return Vec::new() };
        orders.iter().filter(|o| o.order_client_id == key).map(copy).collect()
    };
    match cmd {
        CommandWire::Modify { order_client_id, .. } => rows_of(order_client_id),
        CommandWire::Submit(req) => rows_of(&req.order_client_id),
        // An order list, a combo and a bracket name ids of their own too (every leg's, the combo's, every leg a
        // bracket's stem can name: `command_order_client_ids`), and the orders that already carry one, any status, are what the
        // door's `order_client_id_reuse_refusal` refuses them WHOLE by. Until these arms the door was handed none for them.
        CommandWire::OrderList(_) | CommandWire::Combo(_) | CommandWire::Bracket(_) => {
            let keys: Vec<OrderIdKey> = crate::server::refusal::command_order_client_ids(cmd)
                .map(|(ids, _)| ids)
                .unwrap_or_default()
                .iter()
                .filter_map(|id| sessions.lookup(id))
                .collect();
            orders.iter().filter(|o| keys.contains(&o.order_client_id)).map(copy).collect()
        }
        // A give-back names the orders of its SYMBOL that have not ended, of any account: the door's
        // `server::unadmit::plan_unadmit` keeps the ones of its own route key. Until this arm the verb was
        // handed none, so the door never refused a symbol with an order in it, on any engine.
        CommandWire::UnadmitSymbol { symbol, .. } => {
            // An order's and a typed symbol are USER names (decision 0290), one per kept row ignoring case, so a match
            // ignoring case names one instrument, hyperliquid's included (`KPEPEUSDC.P`, never the wire `kPEPE`).
            let typed = symbol.trim();
            orders
                .iter()
                .filter(|o| !o.status.is_terminal() && o.symbol.eq_ignore_ascii_case(typed))
                .map(copy)
                .collect()
        }
        // A verb that names orders by their text alone (a cancel: the core's table,
        // `OrderIntent::order_client_ids_named_by_text`) names every row of its ids, any account, any status:
        // `order_on_several_accounts_refusal`'s input.
        _ => {
            // the ids it names, keyed in a table of its own (the lowering adds to the table it is handed), each text
            // then looked up once in the rows' table
            let table = OrderSessions::new();
            let intent = crate::server::refusal::lowered_intent(cmd, &table);
            let Some((_, ids)) = intent.as_ref().and_then(|i| i.order_client_ids_named_by_text())
            else {
                return Vec::new();
            };
            let keys: Vec<OrderIdKey> =
                ids.iter().filter_map(|&key| sessions.lookup(table.render(key).as_str())).collect();
            orders.iter().filter(|o| keys.contains(&o.order_client_id)).map(copy).collect()
        }
    }
}

/// The REAL mount rows of a published snapshot's `mounts` for an `UnlatchMount` (decision 0239), a `ResumeMount`
/// (decision 0305) and an order (a submit, a bracket, an order list, a combo), and an empty `Vec` for every other
/// command (allocating nothing): the residual row describes no mount and is left out. The door's
/// `server::unlatch::plan_unlatch` judges an un-latch against them, `server::unlatch::plan_resume` a resume, and `server::symbol_admission::paper::paper_unmounted_refusal` a paper order on a node with no source to ask. ONE
/// function behind [`PublisherHandle::mounts_named_by`], as [`named_orders`] is for orders.
pub(crate) fn named_mounts(
    cmd: &vike_tradehub_client::wire::CommandWire,
    mounts: &[vike_execution::MountView],
) -> Vec<vike_execution::MountView> {
    use vike_tradehub_client::wire::CommandWire;
    if !matches!(
        cmd,
        CommandWire::UnlatchMount { .. }
            | CommandWire::ResumeMount { .. }
            | CommandWire::Submit(_)
            | CommandWire::Bracket(_)
            | CommandWire::OrderList(_)
            | CommandWire::Combo(_)
    ) {
        return Vec::new();
    }
    mounts.iter().filter(|m| m.kind == vike_execution::MountViewKind::Mount).cloned().collect()
}
#[path = "publish_tests.rs"]
#[cfg(test)]
mod publish_tests;

#[path = "publish_order_list_tests.rs"]
#[cfg(test)]
mod publish_order_list_tests;
