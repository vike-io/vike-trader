//! The BOOT RESTORE (`docs/decisions/0127-the-live-daemon-restores-its-core-from-the-journal-at-boot.md`):
//! what a restarted daemon takes back from its write-ahead journal before either mount assembles a
//! core, and how deep the journal let it go.
//!
//! # The one call
//!
//! [`restore_for_boot`] runs ONCE per process, in the composition root (`vike-tradehub`'s `run`),
//! after the journal is resolved and BEFORE the live core opens it — so before
//! `vike_journal::Journal::open` closes a last segment that ends in a torn frame, and while no
//! writer holds the directory. It reads the journal without the lock (only the write path locks),
//! never touches the fold, and hands back a [`RestoreReport`]; the root logs its line
//! ([`RestoreReport::log_startup_line`]) and the mount that builds the core fills its `CoreConfig`
//! with [`RestoreReport::apply_to`] — one function for the paper and the live mount, so they cannot
//! disagree about what a journal restores.
//!
//! It reads from the journal's NEWEST `Snapshot` on, never the whole journal
//! (`docs/decisions/0304-a-boot-restores-from-the-newest-snapshot-and-its-tail-and-old-segments-are-archived-never-deleted.md`,
//! `vike_journal::Journal::read_from_latest_snap_located`), so a boot costs the same whatever the uptime. Every fold
//! below sees that `Snapshot` and its tail: an order the `Snapshot` holds is its mount's by its v2 id's strategy code
//! (`refold.rs`'s `base_owners`), an arm by the mount its `Snapshot` row names, a session older than the `Snapshot` is
//! in the host's `past_sessions`, and a corrupt frame below that `Snapshot`'s segment is never read.
//!
//! # How deep (the [`RestoreOutcome`])
//!
//! - **Full** — the latest `Snapshot` plus its crash tail, refolded through a replay core
//!   (`refold_records` under `JournalReplayRefoldOptions::restore`: several engines, waker records skipped,
//!   scratch under the caller's root: `<settings>/state/restore-scratch` for `vike-tradehub`).
//! - **SnapOnly** — the refold could not run (a record of a labelled or doubled venue engine that
//!   names no engine, which only a journal written before the route key can hold; a panic; a scratch
//!   failure): the latest `Snapshot` and the PURE folds of its tail (books, owners, minted and ended
//!   orders, the id counters as overshooting bounds). The account state is the `Snapshot`'s.
//! - **TornTail** — the read halted at a torn frame of the LAST written segment (an ordinary
//!   crash): that segment is COPIED to `<dir>/torn/` first (the live open closes it, and a later
//!   archive pass moves it), the newest [`TORN_COPIES_KEPT`] copies are kept, and the readable prefix
//!   restores as above. A KILL mid-frame leaves no length, so its read ends clean: no copy, no note, and the
//!   live open closes that segment too (`crates/vike-journal/src/writer.rs`'s `close_dirty_tail`).
//! - **Broken** — the read halted with records written AFTER the corrupt frame, or at a frame
//!   another build wrote (`ParseFailed`): NOTHING is restored from it, the directory is moved aside
//!   to `<dir>.broken-<stamp>` and the live core starts a fresh journal (otherwise every later read
//!   stops at the same frame for good). The last readable `Snapshot` is still read, to name what is
//!   lost: one PROTECTION LOST line counts the conditional arms and held exits, and each lost held
//!   exit's mount hears a terminal `OrderRejected` (`RefusalCoreOrder::HeldExitLost`) at boot.
//! - **Fresh** — no directory, no record, or no `Snapshot`.
//!
//! An unreadable directory or a journal written by a NEWER build is not an outcome: it is an `Err`
//! the root turns into a refused start — the live open would fail on the same directory a moment
//! later, and a core that thinks it is journaling but is not is worse than one that does not start.
//! The restore prunes no segment: the segments the newest durable `Snapshot` superseded are MOVED to
//! `<dir>/archive/` beside the running core, by the tradehub's archive thread, whose first pass runs as the core
//! starts (`vike_journal::Journal::prune_before_latest_snap`, decision 0304's verdict 2; a boot that deleted them
//! destroyed the user's record). The whole restore holds the journal's
//! single-writer lock (`vike_journal::lock::JournalLock`), released only for a move aside, so a second
//! daemon started beside a live one is refused and changes nothing.
//!
//! # Precedence (applied by `assemble_core`)
//!
//! Settings and the run profile set every LIMIT (the journal's `RiskLimits` are never applied). The
//! journal is the one source of the order client id session and counters, the conditional and contingency
//! books and the arms' owners, and each engine's account state (positions, PnL, commissions, balances, all
//! three fill-dedup sets, the gate's rate window), matched to a live engine by ROUTE KEY. The
//! ownership file (`crate::order_owners`, decision 0113) decides who owns an order and every
//! ledger; the journal fills only what the file does not know. The venue's first successful
//! reconcile pass decides what still rests (decision 0120). A journaled trading state applies only
//! when it is STRICTER than the boot's.
//!
//! # The gateway cursors (journal v18)
//!
//! A tradehub that reaches its venues through a gateway daemon journals each venue event as an
//! `Ingest::GatewayEvent`, one record carrying the event and its position in the gateway's
//! per-account ring. The restore hands those positions back ([`RestoreReport::gateway_cursors`], and
//! `CoreConfig::gateway_cursors` so the next `Snapshot` keeps them). They are the resume point of the
//! trade session, never state the restore applies, and a cursor may only be as far along as the
//! engine state it comes back beside:
//!
//! - **Full** — per account, the latest `Snapshot`'s cursor advanced by every `GatewayEvent` of its
//!   tail, because the refold folded those events into the engines like any other venue event. A
//!   resume asks for the event AFTER the cursor and nothing is folded twice. Only an account the
//!   `Snapshot` holds an ENGINE for advances: the refold builds its replay core from the `Snapshot`'s engines
//!   alone, so the tail events of an account armed after the checkpoint reached no engine and keep the
//!   `Snapshot`'s cursor (or none: the session opens fresh and a reconcile recovers what it can).
//! - **SnapOnly** (and a torn tail that could not refold) — the latest `Snapshot`'s cursors UNADVANCED.
//!   The pure folds read the tail's events only for their facts (minted and ended orders); no tail
//!   event reaches any engine, so a cursor past the `Snapshot` would tell the gateway the tail's fills
//!   and funding were already applied and it would never send them again. An account the `Snapshot` has
//!   no cursor for opens its session with no cursor (a reconcile then recovers what it can).
//!
//! What a replayed event can still do to a book the
//! restore and a reconcile pass already settled is pinned by
//! `crates/vike-core/src/runtime/tests/boot_restore/gateway_cursor.rs`'s `a_fill_the_pass_booked_is_not_booked_again_by_the_ring_replay`
//! and its twin.
//!
//! # What the execution stream is owed (package 2's C.1b)
//!
//! An execution report a crash cut off is never lost silently (`crates/vike-core/src/replay/owed.rs`): the refold's
//! replay cores state their folds, and every report of a cause in the cut window the journal does not hold is handed
//! back ([`RestoreReport::owed_execution_reports`]) for the next core to journal before its boot `Snapshot`; what no
//! refold regenerates (snap-only, no checkpoint, a broken journal, a watchdog tick, an order outside the base, an
//! order decided on market data the journal does not hold) is one
//! `ExecutionReportsUnverified` record instead. A broken journal moved aside becomes the fresh journal's PREDECESSOR
//! in its execution stream file (`execution_stream.json`), so the publisher still sends its readable executions: the
//! fresh journal's directory then holds that file and no segment.
//!
//! # What it does not restore
//!
//! The per-mount budget latch, the PnL-curve peak and the held reconcile alerts are in no `Snapshot`;
//! a trailing stop's extreme, an activation and a stop's adjustment are the journal's as of each arm's clock (the
//! `Snapshot`'s, or its own `OrderEmulationArmed`'s) until the host walks them over its stored bars
//! ([`RestoreReport::walk_arms`], decision 0127's amendment of 2026-12-09); the stuck-order and dead-man sweeps of a skipped
//! waker tail are not reproduced (such an order can come back as a candidate, and the pass decides
//! it). No journaled order enters an engine registry at boot.
//!
//! The restore is one half of two (the apply is `crates/vike-core/src/runtime/cold/boot_restore.rs`), and neither is on the
//! fold. `crates/vike-core/src/runtime/tests/boot_reads_from_the_snapshot.rs` holds the newest-`Snapshot` read and the whole
//! read equal. The `RestoreReport`'s stop arms (plain, stop-limit, trailing, activation, adjustable) are walked by the root
//! over the datahub's stored bars to the restart: `RestoreReport::walk_arms` is generic, so compiled in the root, and fires
//! and journals nothing; a tick-law arm walks from the first bar that opens at or after its clock; an arm the window
//! CROSSED enters its book with that fire and fires at the book's first live price
//! (`crates/vike-core/src/emulator/conditional_arms.rs`'s `take_crossed`, out of line and in no generic body).
//!
//! **The order client id session (decision 0270).** `RestoreReport::apply_to` sets `CoreConfig::order_client_id_switch` with the session it
//! restores, and `crates/vike-core/src/runtime/cold/assemble.rs`'s `resume_order_client_id_generator` replaces such a session that is v1
//! or past its engines' `order_client_id_roll_point` with a fresh v2 one; `assemble_core` then writes ONE `Snapshot` before the first mint
//! (the tier refusal's write). A session a caller hands in itself (a replay core, a test's fixed session) is resumed
//! verbatim, and a fresh session is v2. The late-retry memory is the LIVE boot's alone
//! (`crates/vike-core/src/replay/boot.rs`'s `boot_memory`: the base `Snapshot`'s `recent_order_client_ids`, its registries and the
//! tail's used ids, pruned at `restore_for_boot`'s `now_ms`); a replay core takes its base `Snapshot`'s `recent_order_client_ids`
//! exactly. ⚠ A refold that crosses a `Snapshot` naming ANOTHER order client id session continues in a new replay core resuming that
//! `Snapshot`'s session (`crates/vike-core/src/replay/refold.rs`'s `TailItem::Session`), and on a v2 session the replay core
//! holds the journal's mounts (`crates/vike-core/src/replay/refold.rs`'s `replay_mounts`: every mount a tail record places
//! on a venue, and every mount the base `Snapshot` names that owns an order it holds, `base_owners`, whose tail may hold only a
//! Modify or a Cancel), owns their orders (`CoreConfig::order_client_id_owners`, so a cancel-then-new replacement past the `R` cap mints the mount's
//! labels as live did) and lowers a mount's
//! `StrategySubmit`, budget-latch `MarginCallLiquidate` and armed fire as that mount's through
//! `crates/vike-core/src/runtime/cold/apply.rs`'s `apply_routed_order` (a mount id as the route key, honoured only under
//! `CoreConfig::replay_core`; a live core keeps its `OrderOn REFUSED` note), so a replay mints a strategy's
//! order keys as live did (a v2 mint is its key alone, its id text EMPTY, rendered from the key). A v1 session replays exactly as before.

use std::collections::{BTreeMap, BTreeSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use vike_execution::EngineSnapshot;
use vike_journal::fold::tail::RestoreLostHeldExit;
use vike_journal::fold::{
    JournalReplayTailFacts, TradeClosedTail, closed_tail, closed_tail_booked, fold_conditionals,
    fold_gateway_cursors, fold_order_client_id_origins, fold_reserved_order_client_ids,
    reserved_through, tail_facts,
};
use vike_journal::lock::JournalLock;
use vike_journal::{
    Journal, JournalCorruptCause, JournalExecutionStream, JournalPositionUnknownCause,
    JournalReadHalt, JournalSnapshotContingency, JournalSnapshotMountAttribution,
    JournalSnapshotOrderEmulationArm, JournalStrategyFile, OrderHeldRelease, OrderSessionsJournal,
};
use vike_model::accounts::account_keys::AccountLabel;
use vike_model::orders::client_id::{OrderIdKey, OrderSessionsNew, OrderSessionsRender};
use vike_model::{EventRingCursor, MountId, OrderRequest};

use super::JournalRecord;
use super::owed::{OwedExecutionReports, ReportWindow, owed_execution_reports};
use super::refold::{
    JournalReplayBaseSelection, JournalReplayRefoldOptions, JournalReplayReports, JournalTailWords,
    base_owners, mount_by_code, refold_records, registry_rows,
};
use crate::{CoreConfig, JournalConfig};

mod from_snapshot;
mod notes;
mod outcomes;
mod report;
pub use notes::{
    NoteCoreJournalCauses, NoteCoreJournalCausesId, NoteCoreJournalCounts, NoteCoreJournalCountsId,
    NoteCoreJournalEvidence, NoteCoreJournalEvidenceId, NoteCoreJournalMoved,
    NoteCoreJournalMovedId, NoteCoreJournalOutcome, NoteCoreJournalOutcomeId,
    NoteCoreJournalRestore, NoteCoreJournalRestoreId, NoteCoreJournalStamp, NoteCoreJournalStampId,
};

use from_snapshot::{intact, latest_snap, torn};
use outcomes::{broken, busy, refusal, unreadable_stream, unwritable_stream};

/// How many copies of a torn segment `<journal_dir>/torn/` keeps (the owner's ruling: the last 3).
pub const TORN_COPIES_KEPT: usize = 3;

/// One order the journal says a mount left resting — an OWNERSHIP CANDIDATE for
/// `crate::CoreConfig::journal_orders`. Ownership only supplements the ownership file (the journal's
/// price and trigger price do win over the line's, which a modify made stale): an order client id the
/// file knows keeps the file's owner. Never a registry entry: the first reconcile pass judges it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OrderOwnerCandidate {
    /// Its key in the table the journal was read under (the next core's one table): the key the ownership file's
    /// line it supplements is keyed by where the file is read, so the two meet by key, never by text.
    pub order_client_id: OrderIdKey,
    /// The minting mount's id (`vike_model::mount_id_with`).
    pub mount_id: vike_model::MountId,
    pub venue: Option<vike_model::Venue>,
    pub symbol: Option<vike_marketdata::Symbol>,
    /// The account LABEL of the engine the order is on (`None` for the default account).
    pub account: Option<vike_model::accounts::account_keys::AccountLabel>,
    /// The order's limit price, which the reconcile adoption puts back on the registry entry it
    /// rebuilds from a venue report that carries none (decision 0120's verdict 8, amended).
    pub price: Option<f64>,
    /// Whether the order was `reduce_only`: the reconcile adoption puts it back, because a venue
    /// report carries no such flag and an adopted stop that forgot it would no longer be a stop that
    /// only reduces.
    pub reduce_only: bool,
    /// The stop's trigger price, which no venue report carries either (see [`Self::reduce_only`]).
    pub trigger_price: Option<f64>,
    /// The order's lifetime, which no venue report carries either. `None`: the registry entry was itself
    /// rebuilt from a report (`vike_model::OrderRecord`'s `created_ms` is empty), so the journal's `GTC`
    /// there is the type's default and no knowledge; the ownership line says what it does remember.
    pub time_in_force: Option<vike_model::TimeInForce>,
    /// The good-till-date deadline that goes with [`Self::time_in_force`].
    pub gtd_expiry: Option<i64>,
    /// The order's kind as the registry held it (a venue report names its own kind, and the ownership
    /// file's `own` line carries it from the mint: this supplements a line that does not).
    pub order_type: Option<vike_model::OrderType>,
    /// What of the order was left to fill at the journal's end: its quantity less what its registry entry filled,
    /// which wins over the `own` line's (`vike_execution::order_owners::OrderOwnerEntry::remaining`). `None` for an order the
    /// tail minted that the restore did not refold, whose fills the journal does not say.
    pub remaining: Option<f64>,
    /// The tier the snapshot's engine stated, IN MEMORY ONLY: the boot adopts an operator's order (a
    /// candidate under the pseudo mount) only on a `demo` or `live` book, never `paper` or unstated
    /// (`runtime/cold/boot_restore.rs`'s `merge_journal_owners`). `None` for a candidate that is not an
    /// engine-registry one (a tail mint, a held exit) and for an engine that states none.
    pub tier: Option<vike_model::AccountTier>,
}

/// How deep a boot restore went; the module doc describes each.
#[derive(Debug, Clone, PartialEq)]
pub enum RestoreOutcome {
    /// No journal is configured: nothing is read, no line is logged, nothing is applied.
    Off,
    Fresh {
        why: String,
    },
    Full,
    SnapOnly {
        why: String,
    },
    /// `refolded`: the readable prefix restored through the replay core (else by the pure folds).
    TornTail {
        cause: JournalCorruptCause,
        kept_evidence: Option<PathBuf>,
        refolded: bool,
    },
    Broken {
        cause: JournalCorruptCause,
        moved_to: Option<PathBuf>,
    },
}

/// **What a boot's position snapshot may say of the books** (`vike_journal::JournalRecord::PositionSnapshot`):
/// [`RestoreReport::apply_to`] sets `CoreConfig::position_snapshot` from the outcome, and `assemble_core` journals the
/// snapshot once. A core no restore applied to (a replay core's, a test's) journals none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PositionSnapshotBasis {
    /// The restore folded the journal through its last readable record: a journaled book it put back on an engine
    /// is that account's.
    Folded,
    /// It did not (no earlier book, a tail it did not fold, a journal moved aside): no venue account's book stands
    /// for its venue's. Why, as the cause the snapshot journals (its words rendered only at display).
    NotFolded(JournalPositionUnknownCause),
}

impl PositionSnapshotBasis {
    /// The basis `outcome` leaves; `None` without a journal.
    fn of(outcome: &RestoreOutcome) -> Option<Self> {
        Some(match outcome {
            RestoreOutcome::Off => return None,
            RestoreOutcome::Full | RestoreOutcome::TornTail { refolded: true, .. } => Self::Folded,
            RestoreOutcome::Fresh { why } => {
                Self::NotFolded(JournalPositionUnknownCause::NoEarlierBook { why: why.clone() })
            }
            RestoreOutcome::SnapOnly { why } => {
                Self::NotFolded(JournalPositionUnknownCause::TailNotFolded { why: why.clone() })
            }
            RestoreOutcome::TornTail { refolded: false, .. } => {
                Self::NotFolded(JournalPositionUnknownCause::TornTail)
            }
            RestoreOutcome::Broken { .. } => {
                Self::NotFolded(JournalPositionUnknownCause::MovedAside)
            }
        })
    }
}

/// What the journal restores, as `CoreConfig` will hold it.
#[derive(Debug, Clone)]
struct BootState {
    order_client_id_session: (String, u64),
    arm_sequence: u64,
    order_emulation_arms: Vec<JournalSnapshotOrderEmulationArm>,
    /// The journal clock each restored arm's terms are as of, by arm id: its last `OrderEmulationArmed` in the tail,
    /// else the base `Snapshot`'s (`RestoreReport::walk_arms` walks each from there).
    arms_since: BTreeMap<OrderIdKey, i64>,
    /// The arms the walk found CROSSED in the window, by arm id, each with the fire that crossed it: the next core
    /// fires each at its first live price (`CoreConfig::restored_crossed_arms`). Empty until `walk_arms`.
    crossed: Vec<(OrderIdKey, crate::emulator::OrderEmulationFire)>,
    /// `(arm_id, mount_id)` of every restored arm a mount armed.
    conditional_owners: Vec<(OrderIdKey, vike_model::MountId)>,
    contingencies: Vec<JournalSnapshotContingency>,
    /// The orders held for their release (`Snapshot.held_releases`).
    held_releases: Vec<OrderHeldRelease>,
    /// The emulated parents (`Snapshot.emulated`, decision 0275).
    emulated: Vec<vike_journal::JournalSnapshotOrderEmulation>,
    /// The cancel-first modifies waiting for their old order's end (`Snapshot.modifies`).
    modifies: Vec<vike_journal::JournalSnapshotOrderModify>,
    /// The rebalances in flight (`Snapshot.rebalances` moved by the tail's steps,
    /// [`vike_journal::fold::tail::live_rebalances`]).
    rebalances: Vec<vike_journal::JournalSnapshotRebalance>,
    engines: Vec<EngineSnapshot>,
    /// The books of the accounts the core that wrote the `Snapshot` ran no engine for yet (`Snapshot.awaiting_engines`):
    /// handed to the next core beside `engines`, which restores each onto its account when it runs.
    awaiting_engines: Vec<EngineSnapshot>,
    journal_orders: Vec<OrderOwnerCandidate>,
    ledgers: Vec<JournalSnapshotMountAttribution>,
    /// Where each gateway ring stood in the engine state this restore hands back (journal v18): the
    /// latest `Snapshot`'s cursors, advanced over its tail's `GatewayEvent` records only when the refold
    /// folded that tail (Full), one per route key.
    gateway_cursors: Vec<(vike_model::accounts::account_keys::AccountRef, EventRingCursor)>,
    /// Every mount's closed-trade ledger as the latest `Snapshot` holds it, the archive's rows put in front of its
    /// own (`with_archived_rows`).
    closed_trades: Vec<vike_journal::JournalSnapshotClosedTrades>,
    /// What the ledgers book from the tail (`closed_tail`): only when the refold folded that tail (Full), so
    /// the ledgers move with the engines' positions.
    closed_tail: Vec<TradeClosedTail>,
    /// The account rules' per-mount profit-and-loss peaks the latest `Snapshot` carried (`Snapshot.mount_pnl_peaks`),
    /// handed to the next core as they are: a restart never relaxes the drawdown cut.
    mount_pnl_peaks: Vec<(vike_model::MountId, f64)>,
    /// What the flattens still out had taken ([`vike_journal::fold::tail::takes_after`]).
    takes: Vec<vike_journal::JournalOrderTakeClose>,
}

/// The counts the startup line reports.
#[derive(Debug, Clone, Default)]
struct Report {
    snap_sequence: Option<u64>,
    tail_records: usize,
    skipped_wakers: u64,
    /// Ring notes (and log lines) beyond the startup line, in order.
    notes: Vec<NoteCoreJournalRestore>,
    /// The whole id list of each note whose `List` was cut short (`NoteCoreJournalRestore::every_id`), by the note's id
    /// (each such note is said once a report): its log line names every id (`RestoreReport::log_startup_line`).
    every_id: Vec<(NoteCoreJournalRestoreId, String)>,
}

impl Report {
    /// Push `note`, which lists ids, and keep `every_id`, the whole list when its `List` cut it short, for its log line.
    fn push_listed(&mut self, note: NoteCoreJournalRestore, every_id: Option<String>) {
        if let Some(ids) = every_id {
            self.every_id.push((note.id(), ids));
        }
        self.notes.push(note);
    }
}

/// The result of [`restore_for_boot`]: the outcome, what it restores, and what it says.
#[derive(Debug, Clone)]
pub struct RestoreReport {
    outcome: RestoreOutcome,
    dir: Option<PathBuf>,
    state: Option<BootState>,
    lost_held_exits: Vec<RestoreLostHeldExit>,
    /// The late-retry memory ([`Self::recent_order_client_ids`]): kept beside `state`, because a journal with
    /// records and no checkpoint restores nothing else and still remembers the ids it used.
    recent_order_client_ids: Vec<(OrderIdKey, i64)>,
    /// Which strategy file each mount last ran ([`Self::strategy_files`]): a statement about the journal,
    /// never state a core applies, so it is kept beside `state` too.
    strategy_files: Vec<(vike_model::MountId, JournalStrategyFile)>,
    /// What the next core journals for the execution stream ([`Self::owed_execution_reports`]).
    owed: OwedExecutionReports,
    /// What the refold's replay cores stated, until [`restore_for_boot`] reads what is owed off it.
    replayed: Option<JournalReplayReports>,
    /// `CoreConfig::restored_downtime_ms`: the newest record clock of a journal the restore folded through
    /// its last record and the restore's own clock, else `None`.
    downtime_ms: Option<(i64, i64)>,
    /// The table the journal was read under (`CoreConfig::order_sessions`), by its render face: every key the restored
    /// state holds is its. `None` when nothing was read.
    sessions: Option<Arc<dyn OrderSessionsRender>>,
    report: Report,
}

/// THE BOOT RESTORE: read `journal`'s directory and decide what the next core restores from it
/// (the module doc). `scratch_root` is the parent of the replay core's scratch journal
/// (`<settings>/state/restore-scratch`: a sandboxed daemon writes only its granted paths);
/// `now_ms` stamps the names of a torn copy and a moved-aside directory and is the clock the late-retry
/// memory is pruned at (this crate reads no clock). `past_sessions` are this install's order client id sessions as
/// the host recorded them (`vike.db`'s `order_client_id_session` rows, `(session, last_sequence)`; this crate reads no
/// store): every replay core holds them, so a late fill on an id a session older than the readable journal minted is
/// regenerated as OURS, never as foreign. `Ok(RestoreReport::off())` for `None`; `Err` — a refused start — for a
/// directory that cannot be read, a journal a newer build wrote, or an execution stream file that exists and does not
/// read (or must be created for an unverified window and cannot be written).
///
/// `S` is the host's session table type (`vike_order_sessions::OrderSessions`): the journal is read under a new one,
/// which the next core takes by its render face ([`RestoreReport::apply_to`]); no crate of vike-core's closure names
/// the type (decision 0317's amendment of 2026-12-28), and the restore holds it by the journal's face alone
/// (`vike_journal::OrderSessionsJournal`), so it hands the journal's walk its table and reads no text through it (the
/// fence's P9).
pub fn restore_for_boot<S: OrderSessionsJournal + OrderSessionsNew>(
    journal: Option<&JournalConfig>,
    scratch_root: &Path,
    now_ms: i64,
    past_sessions: &[(String, u64)],
) -> Result<RestoreReport, String> {
    restore_for_boot_reading::<S>(
        journal,
        scratch_root,
        now_ms,
        past_sessions,
        Journal::read_from_latest_snap_located_each::<S>,
    )
}

/// The records and the halt a boot restore reads (`Journal::read_from_latest_snap_located_each` in production), under
/// the table it is handed, each record also handed to the observer as it is decoded (the refold's
/// `JournalTailWords`, which keeps the tail's error words).
pub(crate) type JournalBootRead<S> =
    fn(
        &Path,
        &Arc<S>,
        &mut dyn FnMut(&JournalRecord),
    ) -> std::io::Result<(Vec<JournalRecord>, Option<JournalReadHalt>)>;

/// [`restore_for_boot`] over the records `read` returns: a test hands it the WHOLE journal
/// (`Journal::read_all_located_each`) to show that the newest `Snapshot` and its tail restore the same state (decision
/// 0304).
pub(crate) fn restore_for_boot_reading<S: OrderSessionsJournal + OrderSessionsNew>(
    journal: Option<&JournalConfig>,
    scratch_root: &Path,
    now_ms: i64,
    past_sessions: &[(String, u64)],
    read: JournalBootRead<S>,
) -> Result<RestoreReport, String> {
    let Some(jc) = journal else {
        return Ok(RestoreReport::off());
    };
    let dir = jc.dir.as_path();
    if !dir.exists() {
        return Ok(RestoreReport::fresh(dir, "the journal directory does not exist yet"));
    }
    // ⚠ The journal's single-writer lock, held for the whole restore: the repair, the copy and the move
    // aside below CHANGE the directory, and a second daemon started beside a live one must not
    // touch the live one's journal. A held lock is a refused start (the live open would refuse the
    // same directory a moment later); it is released before a move aside (a directory with an open
    // handle inside cannot be renamed on Windows) and when this returns.
    let lock = JournalLock::acquire(dir).map_err(|e| busy(dir, &e))?;
    // The journal's identity on the execution stream, its floor and the journals moved aside that still owe the
    // datahub executions: read before anything below changes the directory. A file that exists and does not read
    // REFUSES the start, nothing touched: a move aside or a fresh file would drop all three in silence.
    let stream = JournalExecutionStream::load(dir).map_err(|e| unreadable_stream(dir, &e))?;
    // The asynchronous journal (decision 0279): after a power cut a working segment may hold less
    // than its durable copy; repair every one BEFORE the read below, under the same lock.
    for note in vike_journal::repair_from_durable_copies(dir).map_err(|e| refusal(dir, &e))? {
        tracing::warn!(target: "vike_core::replay", dir = %dir.display(), "{note}");
    }
    // Journal fix C: what a holder kept of the stages of a process that crashed is copied into the working segments
    // now, under the same lock and before the read below (`vike_journal::drain_held_stages`).
    for note in vike_journal::drain_held_stages(dir).map_err(|e| refusal(dir, &e))? {
        tracing::warn!(target: "vike_core::replay", dir = %dir.display(), "{note}");
    }
    // From the newest `Snapshot` on, never the whole journal (decision 0304): every fact below reads that `Snapshot`
    // and its tail, so the read and the folds cost the same whatever the uptime.
    // Read under a table of its own, which the next core takes (`RestoreReport::apply_to`): its keys mean that.
    let table = S::new_order_sessions();
    let sessions: Arc<dyn OrderSessionsRender> = table.clone();
    // the tail's error words, kept as each record is decoded: a tail may hold more texts than the table does
    let mut words = JournalTailWords::default();
    let (records, halt) =
        read(dir, &table, &mut |rec| words.keep(rec)).map_err(|e| refusal(dir, &e))?;
    let gaps = sequence_gaps(dir, &records);
    let strategy_files = fold_strategy_files(&records);
    // What the execution stream may be owed: read before a refold consumes the records.
    let window = ReportWindow::of(&records, &*sessions);
    let journal_end_ms = records.iter().map(vike_journal::record_now_ms).max();
    let stamp = format!("{:013}", now_ms.max(0));
    let mut br = match halt {
        Some(h) if h.cause == JournalCorruptCause::ParseFailed || !h.in_tail => {
            broken(dir, &records, &h, &stamp, lock, &*sessions)
        }
        Some(h) => {
            torn(dir, (records, &words), &h, scratch_root, &stamp, (now_ms, past_sessions), &table)
        }
        None => intact(dir, (records, &words), scratch_root, now_ms, past_sessions, &table),
    };
    // Only a book folded through the journal's last record knows every fill before it, so only then may the first
    // pass book a fill of our own order stamped after it, before the account's venue link start or else this boot
    // (`CoreConfig::restored_downtime_ms`).
    if PositionSnapshotBasis::of(&br.outcome) == Some(PositionSnapshotBasis::Folded) {
        br.downtime_ms = journal_end_ms.map(|end| (end, now_ms));
    }
    // The journal the window is of, always under a real id: a journal moved aside is the fresh one's predecessor on
    // the execution stream and keeps its own (one with none is given one); an open journal with no stream file yet
    // is given its file once a window needs its id, and the publisher then streams under that same id.
    let journal_id = match &br.outcome {
        RestoreOutcome::Broken { moved_to: Some(moved_to), .. } => {
            let (journal_id, recorded) =
                JournalExecutionStream::record_predecessor(dir, moved_to, stream);
            let (path, id) = (moved_to.display().to_string(), journal_id.clone());
            br.report.notes.push(match recorded {
                Ok(()) => NoteCoreJournalRestore::PredecessorRecorded { path, journal_id: id },
                Err(e) => NoteCoreJournalRestore::PredecessorNotRecorded {
                    path,
                    journal_id: id,
                    error: e.to_string(),
                },
            });
            Some(journal_id)
        }
        _ => stream.map(|s| s.journal_id),
    };
    br.owed = owed_execution_reports(&br.outcome, window, br.replayed.take(), now_ms);
    if let Some(unverified) = br.owed.unverified.as_mut() {
        unverified.journal_id = match journal_id {
            Some(journal_id) => journal_id,
            None => {
                let fresh = JournalExecutionStream::fresh();
                fresh.store(dir).map_err(|e| unwritable_stream(dir, &e))?;
                fresh.journal_id
            }
        };
    }
    for (mount_id, file) in &strategy_files {
        br.report.notes.push(NoteCoreJournalRestore::StrategyFile {
            mount: *mount_id,
            path: file.path.clone(),
            sha256: file.sha256.clone(),
        });
    }
    br.strategy_files = strategy_files;
    br.report.notes.extend(gaps);
    br.sessions = Some(sessions);
    Ok(br)
}

/// The sequences `records` skip, each said as an ERROR and returned as a note. A journal's records number on by one
/// across its segments, so a gap is records lost (a lost segment, a write thread that gave up at a stop with copies
/// that did not take the rest), and no reader notices one. Never a refused start: the records are already gone, and
/// refusing would only stop the restart.
fn sequence_gaps(dir: &Path, records: &[JournalRecord]) -> Vec<NoteCoreJournalRestore> {
    let mut gaps = Vec::new();
    for pair in records.windows(2) {
        let (before, after) =
            (vike_journal::record_sequence(&pair[0]), vike_journal::record_sequence(&pair[1]));
        if after > before.saturating_add(1) {
            let note = NoteCoreJournalRestore::RecordsMissing {
                first: before + 1,
                last: after - 1,
                dir: dir.display().to_string(),
                before,
                after,
            };
            tracing::error!(target: "vike_core::replay", "{note}");
            gaps.push(note);
        }
    }
    gaps
}

/// [`RestoreReport::strategy_files`]: the latest `Snapshot`'s own mount rows, then every `StrategyFileMounted` after
/// it, a later one replacing its mount's (all of them when there is no `Snapshot`). A pure fold, read once at boot.
fn fold_strategy_files(
    records: &[JournalRecord],
) -> Vec<(vike_model::MountId, JournalStrategyFile)> {
    let mut files: Vec<(vike_model::MountId, JournalStrategyFile)> = Vec::new();
    let mut put = |mount_id: vike_model::MountId, file: &JournalStrategyFile| match files
        .iter()
        .position(|(m, _)| *m == mount_id)
    {
        Some(i) => files[i].1 = file.clone(),
        None => files.push((mount_id, file.clone())),
    };
    for record in &records[latest_snap(records).unwrap_or(0)..] {
        match record {
            JournalRecord::Snapshot { mount_attribution: mount_attribute, .. } => {
                for row in mount_attribute.iter().filter(|r| r.venue.is_none()) {
                    if let Some(file) = &row.strategy_file {
                        put(row.mount_id, file);
                    }
                }
            }
            JournalRecord::StrategyFileMounted { mount_id, strategy_file, .. } => {
                put(*mount_id, strategy_file)
            }
            // every other record: not this lookup's business
            _ => {}
        }
    }
    files
}

/// **The `Snapshot`'s closed-trade ledgers with the ARCHIVE's rows put in front of their own**
/// (`crates/vike-core/src/runtime/mount/closed_trades.rs`'s "A restart"): the archive beside the journal in `dir` is read
/// ONCE, here (`vike_journal::read_closed_archive`: a torn or duplicate frame dropped by its check and its number),
/// and each ledger that says the archive holds its rows `0..archived` gets them, then its own. A row the archive
/// lost (bytes gone from the disk under it, never a crash mid-append, which only loses rows a `Snapshot` still carries)
/// is an ERROR naming the mount: the list goes on without the rows from the first one missing to `archived`, and
/// the `Snapshot`'s own move up to the first number missing, under which the mount writes them to the archive again.
/// Not read at all while no ledger says the archive holds a row.
fn with_archived_rows(
    dir: &Path,
    mut ledgers: Vec<vike_journal::JournalSnapshotClosedTrades>,
    notes: &mut Vec<NoteCoreJournalRestore>,
) -> Vec<vike_journal::JournalSnapshotClosedTrades> {
    if ledgers.iter().all(|c| c.archived == 0) {
        return ledgers;
    }
    let read = vike_journal::read_closed_archive(dir).unwrap_or_else(|e| {
        tracing::error!(
            target: "vike_core::replay",
            dir = %dir.display(),
            error = %e,
            "journal restore: the closed-trade archive cannot be read"
        );
        notes.push(NoteCoreJournalRestore::ClosedArchiveUnreadable {
            dir: dir.display().to_string(),
            error: e.to_string(),
        });
        vike_journal::TradeClosedArchiveRead::default()
    });
    if read.torn > 0 || read.duplicates > 0 {
        notes.push(NoteCoreJournalRestore::ClosedArchiveDropped {
            torn: read.torn,
            duplicates: read.duplicates,
        });
    }
    for c in &mut ledgers {
        let by_n = read.trades.get(&c.mount_id);
        let mut rows = Vec::with_capacity(c.rows.len() + usize::try_from(c.archived).unwrap_or(0));
        rows.extend((0..c.archived).map_while(|n| by_n.and_then(|m| m.get(&n)).cloned()));
        let found = rows.len() as u64;
        if found < c.archived {
            tracing::error!(
                target: "vike_core::replay",
                mount_id = %c.mount_id,
                found,
                archived = c.archived,
                "journal restore: the closed-trade archive lost rows its Snapshot says it holds"
            );
            notes.push(NoteCoreJournalRestore::ClosedArchiveShort {
                found,
                archived: c.archived,
                mount: c.mount_id,
            });
        }
        rows.append(&mut c.rows);
        (c.rows, c.archived) = (rows, found);
    }
    ledgers
}

/// The account LABEL an engine's route key names on `venue` — `vike_execution::order_owners::OrderOwnerEntry::account`'s
/// (`None` for the venue's default account, and for a key that is not one of `venue`'s). The venue is compared as a
/// value.
fn account_label(
    venue: vike_model::Venue,
    route_key: Option<vike_model::accounts::account_keys::AccountRef>,
) -> Option<AccountLabel> {
    route_key.filter(|k| k.venue == venue).map(|k| k.label).filter(|l| !l.is_default())
}

/// The orders the journal says a MOUNT left RESTING, as the ownership candidates the boot restore
/// hands the core (`crate::CoreConfig::journal_orders`) — the fix to
/// [`vike_journal::fold::fold_order_client_id_mounts`]' "every
/// order client id ever minted", which is the third reason decision 0113 gave for not restoring from the
/// journal.
///
/// "Resting" is: NON-terminal in a restored engine's registry (and not `Emulated`, a local order no
/// venue holds); when the restore could not refold the tail (`tail` is `Some`), additionally every
/// order the tail MINTED, and minus every order client id the tail ended. PLUS every HELD exit of
/// `contingencies` (an OTO child kept off the venue until its parent fills): no venue reports it,
/// but its fill after a release must still find its mount. An order the gate refused before it
/// reached a registry is not one. Only an order client id some mount minted
/// ([`vike_journal::fold::fold_order_client_id_mounts`]' `owners`)
/// becomes a candidate under its MOUNT (an operator's order has none: the exception below). Each
/// carries what the journal knows: the venue and symbol, the account label of the
/// engine it is on (a held exit takes its parent's), its limit price (decision 0120's verdict
/// 8: the price an adopted order is put back with) and, because a venue report carries none of
/// them, its kind, `reduce_only` flag and trigger price (so an adopted stop stays one), plus the tier
/// of the engine's snapshot (`OrderOwnerCandidate::tier`, in memory).
///
/// **One exception to "only an order client id some mount minted":** a RESTING PROTECTIVE STOP
/// (`crate::order_owners::is_resting_protective_stop`) or a RESTING LIMIT
/// (`crate::order_owners::is_resting_limit`) with no mount owner, in the registry of an engine that
/// is not a paper book, is an operator's (the control door, the Trade window), and becomes a
/// candidate under the reserved pseudo mount (`vike_model::MountId::PROTECTIVE_STOP`), so the
/// pass adopts it instead of leaving our own order an `UnknownOrder`. Only the registry is read for
/// that: an order minted in an un-refolded tail stays as it was (the final `Snapshot` of a clean stop has
/// everything). This function only NAMES the candidate; whether it is adopted (a `demo` or `live` book, a venue
/// whose restore gate is open) is `runtime/cold/boot_restore.rs`'s `merge_journal_owners`.
pub(crate) fn resting_orders(
    engines: &[EngineSnapshot],
    tail: Option<&JournalReplayTailFacts>,
    contingencies: &[JournalSnapshotContingency],
    owners: &BTreeMap<OrderIdKey, MountId>,
    sessions: &dyn OrderSessionsRender,
) -> Vec<OrderOwnerCandidate> {
    let ended = |order_client_id: OrderIdKey| tail.is_some_and(|t| t.ended(order_client_id));
    let mut out: Vec<OrderOwnerCandidate> = Vec::new();
    let mut seen: BTreeSet<OrderIdKey> = BTreeSet::new();
    // order client id -> the account label of the engine holding it, for a held exit's parent.
    let mut account_of: BTreeMap<OrderIdKey, Option<AccountLabel>> = BTreeMap::new();
    // `(tier of the engine it rests on, operator's order)` besides the order itself, and what of it filled when known.
    let mut push = |order_client_id: OrderIdKey,
                    req: &OrderRequest,
                    account: Option<AccountLabel>,
                    origin: (Option<vike_model::AccountTier>, bool, bool),
                    filled: Option<f64>| {
        let (tier, operator_order, lifetime_known) = origin;
        let owner = owners
            .get(&order_client_id)
            .copied()
            .or(operator_order.then_some(MountId::PROTECTIVE_STOP));
        if let Some(mount_id) = owner
            && seen.insert(order_client_id)
        {
            out.push(OrderOwnerCandidate {
                order_client_id,
                mount_id,
                venue: Some(req.venue),
                symbol: Some(req.symbol),
                account,
                price: req.price,
                reduce_only: req.reduce_only,
                trigger_price: req.trigger_price,
                time_in_force: lifetime_known.then_some(req.time_in_force),
                gtd_expiry: req.gtd_expiry,
                order_type: Some(req.order_type.clone()),
                remaining: filled.map(|f| (req.qty - f).max(0.0)),
                tier,
            });
        }
    };
    for e in engines {
        let account = account_label(e.venue, Some(e.account().0));
        // A paper book's orders come back through its registry (`boot_restore::rest_restored_orders`), not as
        // candidates: its operator orders are none. An engine that states no tier is an old or paper one.
        let venue_book = e.tier.is_some_and(|t| t != vike_model::AccountTier::Paper);
        for (order_client_id, mo) in registry_rows(e, sessions) {
            account_of.insert(order_client_id, account);
            let gone = mo.status.is_terminal() || mo.status == vike_model::OrderStatus::Emulated;
            if gone || ended(order_client_id) {
                continue;
            }
            let operator_order = venue_book
                && (crate::order_owners::is_resting_protective_stop(mo)
                    || crate::order_owners::is_resting_limit(mo));
            // Only an order the node placed carries `created_ms`. A report's rebuild has none, and the
            // previous release's `Snapshot` of one states no `lifetime_unknown`, only the type's `GTC`. What
            // this release put back on an adopted order, its ownership line remembers (`merge_journal_owners`).
            let lifetime_known = mo.created_ms.is_some();
            let origin = (e.tier, operator_order, lifetime_known);
            push(order_client_id, &mo.request, account, origin, Some(mo.filled_qty));
        }
    }
    if let Some(t) = tail {
        for (req, route_key) in &t.minted {
            let account = account_label(req.venue, *route_key);
            let order_client_id = req.order_client_id;
            account_of.insert(order_client_id, account);
            if order_client_id.is_empty() || t.ended(order_client_id) {
                continue;
            }
            push(order_client_id, req, account, (None, false, true), None);
        }
    }
    for c in contingencies {
        let Some(req) = &c.held_request else { continue };
        if ended(c.order_client_id) || c.parent.is_some_and(ended) {
            continue;
        }
        let account = c.parent.and_then(|p| account_of.get(&p).copied()).flatten();
        // held off the venue: nothing of it filled
        push(c.order_client_id, req, account, (None, false, true), Some(0.0));
    }
    out
}

/// [`RestoreReport::recent_order_client_ids`]: the union of the `base` `Snapshot`'s carried memory and registries and the
/// ids its tail used, pruned at `now_ms` (the restore's own clock read). `base` is `None` for a journal
/// with no checkpoint, whose records are all tail. A pure fold of the records; every key is `sessions'` (the table the
/// journal was read under), which also says each id's text for the cap's order.
fn boot_memory(
    base: Option<&JournalRecord>,
    tail: &JournalReplayTailFacts,
    now_ms: i64,
    sessions: &dyn OrderSessionsRender,
) -> Vec<(OrderIdKey, i64)> {
    let mut carried: Vec<(OrderIdKey, i64)> = Vec::new();
    if let Some(JournalRecord::Snapshot {
        now_ms: snap_ms, engines, recent_order_client_ids, ..
    }) = base
    {
        carried.extend(recent_order_client_ids.iter().copied());
        for e in engines {
            carried.extend(
                registry_rows(e, sessions).map(|(order_client_id, mo)| {
                    (order_client_id, mo.created_ms.unwrap_or(*snap_ms))
                }),
            );
        }
    }
    carried.extend(tail.used.iter().copied());
    crate::runtime::cold::recent_order_client_ids::prune_carried(&mut carried, now_ms, sessions);
    carried
}

#[cfg(test)]
mod memory_tests {
    use super::*;
    use crate::runtime::cold::recent_order_client_ids::RECENT_ORDER_CLIENT_ID_CAP;

    /// The boot memory is capped, newest kept, and one id used twice is carried once.
    #[test]
    fn the_boot_memory_is_capped_newest_first_and_one_pair_per_id() {
        let now = 1_000_000_000;
        use vike_order_sessions::test_support::{key, table};
        let mut tail = tail_facts(&[]);
        tail.used = (0..RECENT_ORDER_CLIENT_ID_CAP as i64 + 2)
            .map(|i| (key(&format!("t{i}")), now - i))
            .collect();
        tail.used.push((key("t0"), now - 5));
        let memory = boot_memory(None, &tail, now, &table());
        assert_eq!(memory.len(), RECENT_ORDER_CLIENT_ID_CAP);
        assert!(
            memory.iter().any(|&(id, at)| id == key("t0") && at == now),
            "the newest of t0 is kept"
        );
        assert!(!memory.iter().any(|&(id, _)| id == key("t65537")), "the oldest goes first");
    }
}
