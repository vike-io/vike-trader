//! ORDER OWNERSHIP across a process restart: which mount owns each order client id, and each
//! mount's attribution ledger, kept in ONE JSON Lines file in the daemon's strategy-state directory
//! (`docs/decisions/0113-order-ownership-survives-a-restart-in-a-state-dir-file.md` is the verdict).
//!
//! # Why it exists
//!
//! `CoreThread::order_client_id_mount` (order client id -> mount slot) and `CoreThread::mount_attr` (the per-mount ledgers)
//! live in memory. Quotes stay resting across a restart by default
//! (`CoreConfig::cancel_orders_on_shutdown` is off), the journal is off by default and its restore
//! path has no production caller, so before this file a resting order's fill after a restart
//! belonged to NO mount, and a sell closing a pre-restart long booked its mount SHORT from zero.
//!
//! # The contract
//!
//! - **One file, one writer.** [`ORDER_OWNERS_FILE`] under the strategy-state directory, beside
//!   `runtime_mounts.json` ([`crate::mount_topology`]). Only the `th-order-owners` thread this handle
//!   spawns appends to it; nothing locks it, exactly like the topology sidecar (two cores pointed at
//!   one state directory already clobber each other's sidecars).
//! - **Six record kinds, one JSON object per line**, folded in file order: `own` (a mount minted
//!   this order client id), `venue_id` (the venue acknowledged that order client id with its own order id, which no `own`
//!   line can carry because it is written at the mint), `forget` (its order has been terminal past
//!   the prune linger), `ledger` (one row of a mount's ledger after a fill, the row of a leg carrying
//!   its `venue` and `symbol`; a stopped strategy's own row is marked `parked` and names its instrument, decision 0113's
//!   verdict 5), `unmount` (nothing of a stopped mount is left: forget the mount's order client ids and its ledger) and
//!   `floor` (the highest order id a mount has used,
//!   written by a compaction: see the next point but one). An `f64` is written by `serde_json`, which
//!   prints the shortest decimal that parses
//!   back to the same bits and, with the workspace's `float_roundtrip` pin, parses it back exactly
//!   (`-0.0` included).
//! - **An `own` also says WHAT the order was.** It carries optional fields, `venue`, `symbol`,
//!   `account` (the mount's account label, when the order went to the mount's own labelled engine),
//!   `oid` (the `vike_model::OrderStrategyId` the strategy holds for it, decision 0313) and `tag` (the LABEL the
//!   strategy placed it with: words for people, the key kept from when it was the order's address), so a restart can
//!   put the order back under its id and on its engine (`CoreThread::restore_owned_order`); and, because a venue's
//!   report carries none of them, the order's kind (`order_type`), `price`, `trigger_price` and
//!   `reduce_only`, so the adoption can rebuild the full terms of a resting stop from THIS FILE
//!   when the journal is off or torn; and its quantity (`qty`), so an order the restore finds filled while down
//!   ends for its mount only once its fills took all of it. (An early shape also wrote a `held` flag nothing ever read, and a later one an
//!   `untagged` flag the ids retired; an old line that carries either still loads, the key is ignored, and a
//!   compaction drops it.) They are all known at the one
//!   call that mints the record (`own_order_client_id`: the id and the label are parameters because `drain_broker`
//!   knows them before the submit), the single writer of the line; the one fact not known then, the venue's
//!   own order id, follows as a `venue_id` record when the engine folds the accept (one send per
//!   accepted order, order cadence). A line written before a field existed parses with its default
//!   and restores what it does carry; a default is not written.
//!   This is additive, not a migration: nothing rewrites an old line, and no reader of an older
//!   shape is kept, but one: a `ledger` line from before the rename of 2026-12-23 spells its commission
//!   `fees_paid`, and `parse_line` reads it under today's key. A compaction writes the facts back out.
//! - **A mount's ids never go back** (decision 0313): a boot resumes each mount's counter above every `oid` the file
//!   names for it, and a compaction, the file's one rewrite, writes a `floor` line per mount with the highest id it
//!   ever saw, so a forgotten `own` line cannot lower the counter. A build from before the record skips that line as
//!   one garbage line (one `warn!`). An old `own` line with no `oid` is restored under an id minted at the boot for its
//!   mount, its label kept.
//! - **The fold thread only SENDS.** `OrderOwnerLog::record` is called once per ORDER (and once per
//!   fill for a ledger), never per market message: it is one send on an UNBOUNDED channel, so it can
//!   never block the fold. A bounded channel would have to drop a record under a disk stall, and a
//!   dropped `own` is exactly the unattributed fill this file exists to prevent; the cost of
//!   unbounded is memory during a stall, about a hundred bytes per order.
//! - **The writer POLLS.** It sleeps `POLL`, drains whatever arrived, and writes the batch with ONE
//!   `write_all` and one flush. A process crash loses at most the last poll's records (about
//!   20 ms of orders), an accepted cost; the flush hands a batch to the OS without an
//!   `fsync`, so a power loss can lose what the OS had not yet written. A batch that does not land
//!   is kept and written again at every poll, through a reopened file, and said at ERROR past
//!   `WRITE_ATTEMPTS` polls (`Writer::run`). Dropping the handle drains, flushes and joins (the
//!   retries then end at that bound).
//! - **Load at boot, on the caller's thread** (`assemble_core`): read the file, skip a torn or
//!   garbage line (counted, one `warn!`), fold the records, drop ownership older than [`TTL_MS`],
//!   keep at most [`OWNER_CAP`] owners (the oldest go first). Ledgers have NO time-to-live: a mount
//!   that holds a position and trades nothing for a month must not lose the position, and the rows
//!   are bounded by the number of mount ids anyway.
//! - **Compaction is the one rewrite, and it is of our own derived state.** The workspace rule is
//!   that nothing deletes, moves, truncates or wholesale-rewrites a database or a file; this file is
//!   not the user's data but a derived index this module alone writes, and an append-only log of
//!   every order would grow without bound. When the file carries many more lines than live entries
//!   (or a skipped line), the folded state replaces the file through `vike_utility::atomic_file`'s
//!   `write_atomic` (a temporary file beside it, synced, renamed over it, the directory synced), at
//!   boot and in the writer. If the rename fails the OLD file is left as it was and the temporary
//!   one removed: compaction may fail, it may never cost the file. (Decision 0113 kept a
//!   temp-sync-rename of its own because the shared writer of the day,
//!   `vike_journal::strategy_state::write_json_atomic`, removed its destination before a retry; no shared
//!   writer does any more, so the copy went.)
//! - **A file that exists and cannot be read is an ERROR, not "no owners".** It is logged with
//!   `tracing::error!`, the core runs WITHOUT persistence (an empty load, `OrderOwnerLog::record`
//!   a counted no-op) and the file is never touched. A non-empty file in which NOT ONE line parses
//!   is treated the same way: whatever it is, it is not ours to compact away. A missing file is the
//!   ordinary first boot and is created.
//! - **No environment variable and no setting.** The path is the caller's: the daemon derives it
//!   from the state directory it already has ([`OrderOwnerLog::in_state_dir`]).
//! - **It restores facts, never orders.** Nothing here (or in the boot's binding of it) puts an
//!   order into an engine registry or asks a venue anything: the file says who owned an order and
//!   what it was, the core files the owner, the tag and the engine back, and keeps the rest in
//!   `CoreCold::restored_orders` for the reconcile pass to confirm against the venue. An entry
//!   is a memory, not proof the order still rests.
//!
//! Time is an INPUT here (`crates/vike-ops/tests/architecture/clock_pin.rs`): a record's `ts` comes
//! from the core's `CoreConfig::clock`, the boot's time-to-live reference is the caller's, and the
//! writer's own compaction measures age against the newest `ts` it has seen. Nothing here reads a
//! clock.
//!
//! `src/order_owners.rs` is ORDER OWNERSHIP across a restart (decision 0113): `OrderOwnerLog`
//! (`CoreConfig::order_owners`), its `th-order-owners` writer thread, the boot load and the
//! compaction; its `//!` block is the contract. The fold only SENDS a record, through
//! `crates/vike-core/src/runtime/hot/order_events.rs`'s `own_order_client_id` and
//! `crates/vike-core/src/runtime/cold/order_events.rs`'s `record_owner`: a
//! new site that files an order a mount's strategy caused as that mount's (the `mount` of its facts in `CoreHot::orders`, `crates/vike-core/src/runtime/order_facts.rs`'s `CoreOrders`) calls `own_order_client_id`, or that
//! order loses its owner at the next restart (a refusal id, which submits nothing, does not).
//! ⚠ The file has a second reader that parses its keys BY NAME, outside this crate: the boot `wire_id_for` prefetch
//! (`crates/vike-tradehub/src/venue_backend/gateway/restore.rs`'s `BootHints`). A renamed `own` key is renamed there too, or
//! every line is skipped in silence (`an_own_line_as_the_core_writes_it_is_asked_about` pins a verbatim line).
//! ⚠ It stays std + `serde_json`. No SQLite or other storage crate enters this crate for it: the
//! record argues why; `rusqlite` is an argued exception for `vike-secrets` alone
//! (`crates/vike-boot/tests/dependency_floor.rs`'s `FLOOR_EXCEPTIONS`), not a precedent for this crate.
//! The `own` record also carries what the order WAS (the module doc lists its fields), so the file path rebuilds a resting
//! stop's terms with the journal off or torn (the journal supplements a line that lacks the kind and flags, and its price and
//! trigger price WIN where it knows them: a modify moved the order after the line was written), and
//! `crates/vike-core/src/runtime/cold/order_events.rs`'s `restore_owned_order` files a restored order under
//! its strategy id (the line's `oid`; a rebalance child's from its restored rebalance; else the mount's next one) in
//! `CoreHot::orders`, on its engine, and into `CoreCold::restored_orders` (unless the core holds it for its release), at boot and when a runtime mount binds the
//! `pending_owners` row of its id; `CoreConfig::restore_orders_off` switches all three off (ownership and ledgers still restore).
//! ⚠ **A mount's counter resumes above every id it ever used** (the module doc's `floor` record; boot also reads the restored
//! rebalances' ids, `CoreThread::resume_ids_above_rebalances`, and a mount's install reads only its OWN, so it never raises a
//! running mount's counter under a reply in flight), so a new place never takes an id a restored order holds; no
//! refusal guards it any more.
//!
//! ⚠ The ownership restore at BOOT never touches an engine registry (a PAPER book's journaled resting orders go back through the journal restore, `crates/vike-core/src/runtime/cold/boot_restore.rs`'s `rest_restored_orders`): the entries are memories the reconcile pass
//!   confirms (`crates/vike-core/src/runtime/cold/restore.rs`'s module doc). `own_order_client_id` stays the fold's single writer of the `own` line (the boot's `merge_journal_owners` writes one only for an order the file did not know, or a line that learns its lifetime): a new caller passes the id and
//!   label it knows (or `None`). The venue's own order id follows as a `venue_id` record (`runtime/cold/order_events.rs`'s `record_venue_id`;
//!   a trigger kind records no id, since its acknowledged id is the trigger order's, not its fill's), so a fill row that carries
//!   no order client id joins its order after a restart.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use vike_execution::MountAttribution;
use vike_marketdata::Symbol;
use vike_model::accounts::account_keys::{AccountLabel, AccountRef};
use vike_model::{MountId, OrderClientId, OrderVenueId, Venue};

/// The ownership file's name under the strategy-state directory. Open to renaming (the owner has
/// not confirmed the name); it is spelled ONCE, here. A mount id is alphanumerics and `_`, so no
/// mount's `<mount_id>.json` sidecar can collide with it.
pub const ORDER_OWNERS_FILE: &str = "order_owners.jsonl";

/// How long an ownership entry survives without being forgotten: 30 days, measured from its `own`
/// record's `ts`. An order resting longer than this loses its owner at the next boot.
pub const TTL_MS: i64 = 30 * vike_model::MS_PER_DAY;

/// The most ownership entries a load keeps; past it the OLDEST `ts` are evicted.
pub const OWNER_CAP: usize = 20_000;

/// Is `mo` a RESTING protective stop by shape: it rests at the venue (`Accepted`, `Triggered` or
/// `PartiallyFilled`, never a `Submitted` or `PendingCancel` order whose rest cannot be claimed),
/// is `reduce_only` and is a `Stop` or `StopLimit` (a take-profit is profit-taking, not protection;
/// a stop that is not reduce-only can OPEN a position once the position it guards has closed).
/// Position cover is not asked: a reduce-only stop on a flat book is harmless.
pub(crate) fn is_resting_protective_stop(mo: &vike_model::OrderRecord) -> bool {
    mo.status.is_modifiable()
        && mo.request.reduce_only
        && matches!(
            mo.request.order_type,
            vike_model::OrderType::Stop | vike_model::OrderType::StopLimit
        )
}

/// Is `mo` a RESTING plain `Limit` order (resting as in [`is_resting_protective_stop`]): the other
/// operator's order a restart files under `vike_model::MountId::PROTECTIVE_STOP`. No flag is asked: a limit is
/// the order the operator left, and it trades only at its own price. A trigger kind keeps the stop rule.
pub(crate) fn is_resting_limit(mo: &vike_model::OrderRecord) -> bool {
    mo.status.is_modifiable() && mo.request.order_type == vike_model::OrderType::Limit
}

/// How long the writer sleeps between batches.
const POLL: Duration = Duration::from_millis(20);

/// Polls in a row a batch that does not land is retried before that is said at ERROR: 2 s at
/// [`POLL`], the bound of the journal's own stop (`crates/vike-journal/src/handoff.rs`'s
/// `STOP_RETRY_FOR`). The core running, the retries go on past it; at the stop they end there.
const WRITE_ATTEMPTS: u32 = 100;

/// A file is compacted when it holds more lines than `max(COMPACT_MIN_LINES, COMPACT_FACTOR × live
/// entries)`. The floor keeps a small book from being rewritten every few orders.
const COMPACT_MIN_LINES: usize = 10_000;
/// See [`COMPACT_MIN_LINES`].
const COMPACT_FACTOR: usize = 4;

/// One line of the file. `kind` names the variant.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum OrderOwnerRecord {
    /// `mount_id` minted `order_client_id` at `ts` (the core clock's ms). The optional fields say WHAT was
    /// minted (see [`OrderOwnerEntry`]): `venue`, `symbol`, `account`, `tag` (the label) and `oid`, and, because a venue
    /// report carries none of them, the order's kind (`order_type`), `price`, `trigger_price` and
    /// `reduce_only`. A line written before a field existed lacks it and parses with the default,
    /// and a default is not written, so an unlabelled single-account order costs no extra bytes.
    Own {
        order_client_id: OrderClientId,
        mount_id: String,
        ts: i64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        venue: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        symbol: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        account: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tag: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        order_type: Option<vike_model::OrderType>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        price: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        trigger_price: Option<f64>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        reduce_only: bool,
        /// The order's lifetime, stated even when it is the default: an ABSENT one is a line that
        /// remembers none, which is not the same as `GTC` ([`OrderOwnerEntry::time_in_force`]).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        time_in_force: Option<vike_model::TimeInForce>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gtd_expiry: Option<i64>,
        /// What of the order was left to fill when the line was written: its whole quantity at the mint
        /// ([`OrderOwnerEntry::remaining`]). Absent on a line written before the key: the restore then knows none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        qty: Option<f64>,
        /// The venue order id the venue acknowledged for the order, once the engine learned it (a
        /// fill row that carries no order client id joins to the order by it). Never known at the mint, so a
        /// line is written without it and [`OrderOwnerRecord::VenueId`] adds it; a compaction folds the
        /// two into this field.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        venue_id: Option<OrderVenueId>,
        /// The id the mount's strategy holds for it ([`OrderOwnerEntry::oid`], decision 0313): absent for an order no
        /// placing verb made (an inherent verb's, a fired stop of one) and on a line written before the key, which a
        /// build from before it ignores.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        oid: Option<vike_model::OrderStrategyId>,
    },
    /// The highest order id `mount_id` has used (decision 0313), written by a compaction so the counter a boot
    /// resumes never goes below an id an `own` line it forgot named. A build from before it skips the line.
    Floor { mount_id: String, oid: vike_model::OrderStrategyId },
    /// The venue acknowledged `order_client_id` with `venue_id` (the `Own` line is written at the mint, before
    /// any acknowledgement exists): the id a fill row of the order will carry when it carries no order client id.
    /// Applies to a live entry only; a record for a forgotten or unknown order client id is ignored.
    VenueId { order_client_id: OrderClientId, venue_id: OrderVenueId },
    /// `order_client_id`'s order has been terminal past the prune linger: it owns nothing any more.
    Forget { order_client_id: OrderClientId },
    /// One row of `mount_id`'s attribution ledger after a fill, at `ts`: the row of the mount's OWN
    /// symbol when `venue` and `symbol` are absent, which is every line of a mount with no legs (the
    /// line it always wrote), else the row of that instrument (`MountAttribution`). A build from before
    /// the key reads a leg's line as the mount's whole ledger; no build from before it can mount a leg.
    Ledger {
        mount_id: String,
        size: f64,
        avg_px: f64,
        realized_pnl: f64,
        commissions_paid: f64,
        ts: i64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        venue: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        symbol: Option<String>,
        /// The row's ACCOUNT (its wire spelling, `DEFAULT` for the unlabelled one) when it is not the book
        /// the mount's route resolves for `venue`: a leg named by another account (decision 0293). Absent
        /// on every other line, which keeps their bytes; a build from before the key reads the row as the
        /// venue's.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        account: Option<String>,
        /// The own row's VENUE (its word) on the own-row line of a stopped strategy's share ([`Self::Ledger::parked`]):
        /// with [`Self::Ledger::own_account`] and [`Self::Ledger::own_symbol`] it names the instrument the share
        /// sits on when no mount of the id runs to name it. Absent on every other line, which keeps their bytes; a
        /// build from before the key ignores it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        own_venue: Option<String>,
        /// The own row's ACCOUNT label (its text), absent for the venue's default account (see [`Self::Ledger::own_venue`]).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        own_account: Option<String>,
        /// The own row's SYMBOL (see [`Self::Ledger::own_venue`]).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        own_symbol: Option<String>,
        /// The own-row line of a STOPPED strategy's share: the operator's stop kept the position, parked under the
        /// mount id until it is closed or a mount of the id takes it back (decision 0113's verdict 5). The boot cancels
        /// a parked id's resting orders no mount takes back. Absent (false) on a running mount's line.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        parked: bool,
    },
    /// The mount id has nothing left: forget every order client id of `mount_id` and its ledger. Written when a
    /// stopped strategy's share is closed (every row zero) and no order of the id still works.
    Unmount { mount_id: String },
}

impl OrderOwnerRecord {
    /// The [`Self::Ledger`] line of one row: `key` is the row's `(venue, account, symbol)`, `None` for the
    /// mount's own. `parked` is a stopped strategy's own row's `(venue word, account label text, symbol)`, which the
    /// line states with the park mark; `None` on a running mount's line, whose bytes it keeps.
    pub(crate) fn ledger_row(
        mount_id: &str,
        row: &MountAttribution,
        key: Option<(&str, Option<&vike_model::accounts::account_keys::AccountLabel>, &str)>,
        parked: Option<(&str, Option<&str>, &str)>,
        ts: i64,
    ) -> OrderOwnerRecord {
        OrderOwnerRecord::Ledger {
            mount_id: mount_id.to_string(),
            size: row.size,
            avg_px: row.average_price,
            realized_pnl: row.realized_pnl,
            commissions_paid: row.commissions_paid,
            ts,
            venue: key.map(|(venue, ..)| venue.to_string()),
            symbol: key.map(|(.., symbol)| symbol.to_string()),
            account: key.and_then(|(_, account, _)| account.map(ToString::to_string)),
            own_venue: parked.map(|(venue, ..)| venue.to_string()),
            own_account: parked.and_then(|(_, account, _)| account.map(str::to_string)),
            own_symbol: parked.map(|(.., symbol)| symbol.to_string()),
            parked: parked.is_some(),
        }
    }
}

/// One order a mount minted, as the file remembers it: its owner and, when the `own` line carried
/// them, what the order was. This is the unit [`OrderOwnerLoad`] and the core's
/// restored-order collection (`CoreCold::restored_orders`) hold.
///
/// Every field after `mount_id` is `None`/`false` for a line written before it existed, and for an
/// order whose facts the core could not read at mint (a RiskGate denial never reaches a registry; a
/// held bracket exit may not be in one): such an entry restores OWNERSHIP only.
///
/// TYPED: the line's words are read once, where the file is read ([`Folded::apply`]), and written only into a line
/// ([`Self::own_record`]) or the restore planner's ref ([`Self::venue_account_words`]). A line whose venue or account
/// this build cannot read keeps them as words ([`Self::unread`]) and names no venue, no account and no engine.
#[derive(Debug, Default, Clone, PartialEq)]
pub(crate) struct OrderOwnerEntry {
    pub(crate) order_client_id: OrderClientId,
    /// The mount's ID (a slot index is not stable across restarts).
    pub(crate) mount_id: MountId,
    /// The exchange the order was routed to.
    pub(crate) venue: Option<Venue>,
    pub(crate) symbol: Option<Symbol>,
    /// The account label of the book the order went to, a leg's named by its account (decision 0293) too; `None` for
    /// a venue's default account.
    pub(crate) account: Option<AccountLabel>,
    /// The LABEL the strategy placed the order with (`vike_model::OrderBroker::place`): words for people, compared
    /// nowhere (decision 0313). Kept under the key `tag` on the line.
    pub(crate) tag: Option<String>,
    /// The id the mount's strategy holds for the order (decision 0313): what a restore files it back under, so its
    /// events and fills are heard under it and a strategy that saved it finds the order. `None` on a line written
    /// before the key (the restore mints one for its mount) and for an order no placing verb made.
    pub(crate) oid: Option<vike_model::OrderStrategyId>,
    /// The order's limit price, from the `own` line (written at the mint by `own_order_client_id`) or, for a
    /// line that lacks it, from the JOURNAL (`crate::replay::OrderOwnerCandidate::price`): the price the
    /// reconcile adoption puts on the registry entry it rebuilds from a venue report that has none
    /// (decision 0127, amending decision 0120's verdict 8). The file carries it, so a box with NO
    /// journal (or a torn one) restores it too.
    pub(crate) price: Option<f64>,
    /// Whether the order was `reduce_only`, from the `own` line or the journal (like
    /// [`Self::price`]). A venue report carries no such flag, so an adopted order would forget that
    /// it only reduces a position; the reconcile adoption puts it back on the registry entry.
    pub(crate) reduce_only: bool,
    /// The stop's trigger price, from the `own` line or the journal (see [`Self::reduce_only`]).
    pub(crate) trigger_price: Option<f64>,
    /// The order's lifetime, from the `own` line or the journal: a venue report carries none, and the
    /// venues whose modify sends one would otherwise re-place an adopted order as `GTC`. `None`: nothing
    /// remembers it (a line written before the field, with no journal), so the adopted order's
    /// `lifetime_unknown` stays set.
    pub(crate) time_in_force: Option<vike_model::TimeInForce>,
    /// The good-till-date deadline that goes with [`Self::time_in_force`].
    pub(crate) gtd_expiry: Option<i64>,
    /// What of the order is still to fill: the `own` line's quantity (the whole order at the mint), or the JOURNAL's
    /// (`crate::replay::OrderOwnerCandidate::remaining`: its quantity less what it filled before the stop), which wins.
    /// An order the restore finds FILLED WHILE DOWN ends for its mount only with the fill that takes the last of it
    /// (`restore.rs`'s `restore_filled`). `None`: nothing remembers it, and its first fill ends it.
    pub(crate) remaining: Option<f64>,
    /// The order's kind as the registry held it at the mint (`None`: a line written before the
    /// field, or an order the core could not read). The restore planner reads it to tell a TRIGGER
    /// kind, which a venue's open-order read may not list, from a plain one
    /// (`vike_execution::recon::plan_restore`; `ReconcileClient::lists_trigger_orders`).
    pub(crate) order_type: Option<vike_model::OrderType>,
    /// The venue order id the venue acknowledged (`OrderOwnerRecord::VenueId`), `None` until the engine
    /// learned it and for a line written before the field. The restore planner joins a fill row that
    /// carries no order client id to the order by it (`vike_execution::recon::RestoredOrderRef::venue_order_id`).
    pub(crate) venue_order_id: Option<OrderVenueId>,
    /// The venue and account words of a line this build cannot read (a venue off its roster, such as a newer
    /// build's after a rollback, or a label it cannot parse), as read; [`Self::venue`] and [`Self::account`] are
    /// then `None`. Such a line is no venue's, so no engine holds it and no pass judges it, as when the core compared
    /// words; it is never read as the off-roster `Venue::User`, whose pass would judge an order that is not its own.
    pub(crate) unread: Option<Box<UnreadWords>>,
}

/// [`OrderOwnerEntry::unread`]: an `own` line's venue and account words, as read.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct UnreadWords {
    pub(crate) venue: Option<String>,
    pub(crate) account: Option<String>,
}

impl OrderOwnerEntry {
    /// The venue and account words this entry writes into its line and hands the restore planner
    /// (`vike_execution::recon::RestoredOrderRef`): an unread line's own words, else its values' words.
    pub(crate) fn venue_account_words(&self) -> (Option<String>, Option<String>) {
        match &self.unread {
            Some(words) => (words.venue.clone(), words.account.clone()),
            None => (
                self.venue.map(|v| v.word().to_string()),
                self.account.and_then(|a| a.text().map(str::to_string)),
            ),
        }
    }

    /// The line that says all of this entry, dated `ts`: its words written here.
    pub(crate) fn own_record(&self, ts: i64) -> OrderOwnerRecord {
        let (venue, account) = self.venue_account_words();
        OrderOwnerRecord::Own {
            order_client_id: self.order_client_id.clone(),
            mount_id: self.mount_id.name().to_string(),
            ts,
            venue,
            symbol: self.symbol.map(|s| s.to_string()),
            account,
            tag: self.tag.clone(),
            order_type: self.order_type.clone(),
            price: self.price,
            trigger_price: self.trigger_price,
            reduce_only: self.reduce_only,
            time_in_force: self.time_in_force,
            gtd_expiry: self.gtd_expiry,
            qty: self.remaining,
            venue_id: self.venue_order_id.clone(),
            oid: self.oid,
        }
    }
}

/// A row of a stopped strategy's share by its instrument and its account (`None`: its route's book for the venue).
pub(crate) type ShareRowKey = (vike_model::InstrumentKey, Option<AccountLabel>);

/// What a boot load hands `assemble_core`: ownership and ledgers keyed by MOUNT ID (a slot index is
/// not stable across restarts), in a deterministic order (owners by `ts` then order client id, ledgers and floors by
/// the mount id's TEXT, the order the file has always written them in).
#[derive(Debug, Default, Clone, PartialEq)]
pub(crate) struct OrderOwnerLoad {
    /// Oldest mint first, so of two lines naming one id the later wins when they are applied in order.
    pub(crate) order_client_ids: Vec<OrderOwnerEntry>,
    /// `(mount_id, ledger)`.
    pub(crate) ledgers: Vec<(MountId, MountAttribution)>,
    /// `(mount_id, the highest order id it ever used)` (decision 0313), by mount id: what each mount's counter
    /// resumes above, the forgotten lines' ids included.
    pub(crate) floors: Vec<(MountId, vike_model::OrderStrategyId)>,
    /// `(mount_id, its own row's instrument and account)` of every id whose own row the file says is PARKED (a
    /// stopped strategy's share, [`OrderOwnerRecord::Ledger::parked`]), by mount id: the instrument `None` when this
    /// build cannot read the line's words.
    pub(crate) parked: Vec<(MountId, Option<ShareRowKey>)>,
}

/// The folded state of a record stream: what is live after every record so far. Each line's mount id is interned
/// once, where the line is read, and the maps are keyed by it.
#[derive(Debug, Default)]
struct Folded {
    /// order client id -> (the order, ts).
    owners: HashMap<OrderClientId, (OrderOwnerEntry, i64)>,
    /// The `own` lines whose venue field holds a labelled account's key word (`read_venue_account`), as read: a
    /// compaction writes them back unchanged, where the entry would write the venue and the label apart. Empty while
    /// every line is this build's own.
    verbatim: HashMap<OrderClientId, OrderOwnerRecord>,
    /// mount_id -> (ledger, ts).
    ledgers: HashMap<MountId, (MountAttribution, i64)>,
    /// mount_id -> the highest order id any of its lines named (decision 0313). Never shrinks: not at a `forget`,
    /// an expiry or an `unmount`, so an id is never handed out twice under one mount id.
    floors: HashMap<MountId, vike_model::OrderStrategyId>,
    /// mount_id -> its PARKED own row's `(venue, account, symbol)` words, as its last keyless `ledger` line stated them
    /// ([`OrderOwnerRecord::Ledger::parked`]): a keyless line without the mark takes the id out, and so does an `unmount`.
    parked: HashMap<MountId, (String, Option<String>, String)>,
    /// The newest `ts` seen: the writer's age reference.
    newest_timestamp: i64,
}

impl Folded {
    /// Raise `mount_id`'s floor to `oid`.
    fn raise_floor(&mut self, mount_id: MountId, oid: vike_model::OrderStrategyId) {
        let floor = self.floors.entry(mount_id).or_insert(oid);
        *floor = (*floor).max(oid);
    }
}

/// The `(venue, account, exact)` a typed entry reads from an `own` line's words, `exact` false when the entry would
/// not write them back byte for byte. A venue field holding a labelled account's KEY word (`venue#LABEL`, decision
/// 0041) names that account. `None` when this build cannot read them (a venue off its roster, a label it cannot
/// parse): [`OrderOwnerEntry::unread`].
fn read_venue_account(
    venue: Option<&str>,
    account: Option<&str>,
) -> Option<(Option<Venue>, Option<AccountLabel>, bool)> {
    let label = match account.map(AccountLabel::parse) {
        Some(Err(_)) => return None,
        read => read.and_then(Result::ok),
    };
    let Some(word) = venue else {
        return Some((None, label, true));
    };
    if let Some(v) = Venue::from_word(word) {
        // a label parsed from its text writes back as that text
        return Some((Some(v), label, v.word() == word));
    }
    match AccountRef::from_word(word) {
        Ok(key) if label.is_none() => {
            Some((Some(key.venue), Some(key.label).filter(|l| !l.is_default()), false))
        }
        _ => None,
    }
}

impl Folded {
    fn apply(&mut self, rec: OrderOwnerRecord) {
        if let OrderOwnerRecord::Own { order_client_id, mount_id, venue, account, .. } = &rec {
            // the line's words read once, here; a key word's line is kept as it was, an unread one keeps its words
            let read = read_venue_account(venue.as_deref(), account.as_deref());
            let unread = read
                .is_none()
                .then(|| Box::new(UnreadWords { venue: venue.clone(), account: account.clone() }));
            let (typed_venue, typed_account) = read.map_or((None, None), |(v, a, _)| (v, a));
            let (order_client_id, mount_id) = (order_client_id.clone(), MountId::new(mount_id));
            if read.is_none_or(|(_, _, exact)| exact) {
                self.verbatim.remove(&order_client_id);
            } else {
                self.verbatim.insert(order_client_id.clone(), rec.clone());
            }
            let OrderOwnerRecord::Own {
                ts,
                symbol,
                tag,
                order_type,
                price,
                trigger_price,
                reduce_only,
                time_in_force,
                gtd_expiry,
                qty,
                venue_id,
                oid,
                ..
            } = rec
            else {
                return;
            };
            self.newest_timestamp = self.newest_timestamp.max(ts);
            if let Some(oid) = oid {
                self.raise_floor(mount_id, oid);
            }
            let order = OrderOwnerEntry {
                order_client_id: order_client_id.clone(),
                mount_id,
                venue: typed_venue,
                symbol: symbol.as_deref().map(Symbol::new),
                account: typed_account,
                tag,
                oid,
                price,
                reduce_only,
                trigger_price,
                time_in_force,
                gtd_expiry,
                remaining: qty,
                order_type,
                venue_order_id: venue_id,
                unread,
            };
            self.owners.insert(order_client_id, (order, ts));
            return;
        }
        match rec {
            OrderOwnerRecord::Own { .. } => {}
            OrderOwnerRecord::Floor { mount_id, oid } => {
                self.raise_floor(MountId::new(&mount_id), oid);
            }
            OrderOwnerRecord::VenueId { order_client_id, venue_id } => {
                if let Some(OrderOwnerRecord::Own { venue_id: kept, .. }) =
                    self.verbatim.get_mut(&order_client_id)
                {
                    *kept = Some(venue_id.clone());
                }
                if let Some((order, _)) = self.owners.get_mut(&order_client_id) {
                    order.venue_order_id = Some(venue_id);
                }
            }
            OrderOwnerRecord::Forget { order_client_id } => {
                self.owners.remove(&order_client_id);
                self.verbatim.remove(&order_client_id);
            }
            OrderOwnerRecord::Ledger {
                mount_id,
                size,
                avg_px,
                realized_pnl,
                commissions_paid,
                ts,
                venue,
                symbol,
                account,
                own_venue,
                own_account,
                own_symbol,
                parked,
            } => {
                self.newest_timestamp = self.newest_timestamp.max(ts);
                let row = MountAttribution {
                    size,
                    average_price: avg_px,
                    realized_pnl,
                    commissions_paid,
                    legs: Vec::new(),
                };
                let id = MountId::new(&mount_id);
                // the own row's line says whether the id is parked; a leg's leaves it
                if venue.is_none() && symbol.is_none() {
                    match (parked, own_venue, own_symbol) {
                        (true, Some(v), Some(s)) => {
                            self.parked.insert(id, (v, own_account, s));
                        }
                        _ => {
                            self.parked.remove(&id);
                        }
                    }
                }
                let (ledger, stamped) = self.ledgers.entry(id).or_default();
                ledger.put_row(venue, account, symbol, row);
                *stamped = ts;
            }
            OrderOwnerRecord::Unmount { mount_id } => {
                let mount_id = MountId::new(&mount_id);
                self.owners.retain(|_, (o, _)| o.mount_id != mount_id);
                self.ledgers.remove(&mount_id);
                self.parked.remove(&mount_id);
                self.keep_verbatim_of_live();
            }
        }
    }

    /// [`Self::verbatim`] keeps only the lines of a live owner.
    fn keep_verbatim_of_live(&mut self) {
        if !self.verbatim.is_empty() {
            let owners = &self.owners;
            self.verbatim.retain(|c, _| owners.contains_key(c));
        }
    }

    /// Drop ownership older than [`TTL_MS`] before `now_ms`, then evict the oldest past
    /// [`OWNER_CAP`]. Ledgers are kept (see the module doc).
    fn expire(&mut self, now_ms: i64) {
        self.owners.retain(|_, (_, ts)| now_ms.saturating_sub(*ts) <= TTL_MS);
        if self.owners.len() > OWNER_CAP {
            let mut by_age: Vec<(i64, OrderClientId)> =
                self.owners.iter().map(|(c, (_, ts))| (*ts, c.clone())).collect();
            by_age.sort_unstable();
            for (_, order_client_id) in by_age.into_iter().take(self.owners.len() - OWNER_CAP) {
                self.owners.remove(&order_client_id);
            }
        }
        self.keep_verbatim_of_live();
    }

    fn live(&self) -> usize {
        self.owners.len()
            + self.ledgers.values().map(|(a, _)| 1 + a.legs.len()).sum::<usize>()
            + self.floors.len()
    }

    /// The floors by the mount id's TEXT (each id once), the order the file has always written them in.
    fn floors_in_order(&self) -> Vec<(MountId, vike_model::OrderStrategyId)> {
        let mut floors: Vec<(MountId, vike_model::OrderStrategyId)> =
            self.floors.iter().map(|(m, oid)| (*m, *oid)).collect();
        floors.sort_unstable_by(|a, b| a.0.name().cmp(b.0.name()));
        floors
    }

    /// The ledgers by the mount id's TEXT, as [`Self::floors_in_order`].
    fn ledgers_in_order(&self) -> Vec<(MountId, &(MountAttribution, i64))> {
        let mut ledgers: Vec<(MountId, &(MountAttribution, i64))> =
            self.ledgers.iter().map(|(m, l)| (*m, l)).collect();
        ledgers.sort_unstable_by(|a, b| a.0.name().cmp(b.0.name()));
        ledgers
    }

    /// The owners oldest first (`ts`, then order client id) — the order [`OrderOwnerLoad::order_client_ids`] documents.
    fn owners_in_order(&self) -> Vec<&(OrderOwnerEntry, i64)> {
        let mut owners: Vec<&(OrderOwnerEntry, i64)> = self.owners.values().collect();
        owners
            .sort_unstable_by(|a, b| (a.1, &a.0.order_client_id).cmp(&(b.1, &b.0.order_client_id)));
        owners
    }

    /// The live state as records, in [`OrderOwnerLoad`]' order — what a compaction writes.
    fn records(&self) -> Vec<OrderOwnerRecord> {
        // a line read only in part goes back as it was read
        let own = self.owners_in_order().into_iter().map(|(o, ts)| {
            self.verbatim.get(&o.order_client_id).cloned().unwrap_or_else(|| o.own_record(*ts))
        });
        // A mount's own row last, as the `Snapshot` writes it: a build from before the key reads the last.
        let led = self.ledgers_in_order().into_iter().flat_map(|(m, (a, ts))| {
            let legs = a.legs.iter().map(move |l| {
                let key = Some((l.key.venue.word(), l.account.as_ref(), l.key.symbol.as_str()));
                OrderOwnerRecord::ledger_row(m.name(), &l.attr, key, None, *ts)
            });
            let parked =
                self.parked.get(&m).map(|(v, l, s)| (v.as_str(), l.as_deref(), s.as_str()));
            legs.chain(std::iter::once(OrderOwnerRecord::ledger_row(
                m.name(),
                a,
                None,
                parked,
                *ts,
            )))
        });
        // each mount's floor first, so the `own` lines after it raise nothing a reader has not seen already
        let floors = self.floors_in_order().into_iter().map(|(mount_id, oid)| {
            OrderOwnerRecord::Floor { mount_id: mount_id.name().to_string(), oid }
        });
        floors.chain(own).chain(led).collect()
    }

    fn loaded(&self) -> OrderOwnerLoad {
        let order_client_ids = self.owners_in_order().into_iter().map(|(o, _)| o.clone()).collect();
        let ledgers =
            self.ledgers_in_order().into_iter().map(|(m, (a, _))| (m, a.clone())).collect();
        // each parked id's words read once, here, as an `own` line's are
        let mut parked: Vec<(MountId, Option<ShareRowKey>)> = (self.parked.iter())
            .map(|(m, (v, l, s))| {
                let read = read_venue_account(Some(v), l.as_deref());
                let own = read.and_then(|(venue, label, _)| {
                    Some((vike_model::InstrumentKey::new(venue?, s), label))
                });
                (*m, own)
            })
            .collect();
        parked.sort_unstable_by(|a, b| a.0.name().cmp(b.0.name()));
        OrderOwnerLoad { order_client_ids, ledgers, floors: self.floors_in_order(), parked }
    }
}

/// Whether a file of `lines` lines holding `live` entries is worth rewriting.
fn needs_compaction(lines: usize, live: usize) -> bool {
    lines > COMPACT_MIN_LINES.max(COMPACT_FACTOR.saturating_mul(live))
}

/// Append one record as one line.
fn encode(buffer: &mut Vec<u8>, rec: &OrderOwnerRecord) {
    // A record is strings, integers and finite-or-not floats; `to_writer` into a `Vec` cannot fail
    // on any of them (a non-finite float is written as `null`, and that one line then fails to
    // parse at the next load and is skipped and counted).
    if serde_json::to_writer(&mut *buffer, rec).is_ok() {
        buffer.push(b'\n');
    }
}

/// Replace the file at `path` with `records`, through `vike_utility::atomic_file::write_atomic`: on
/// a failed write or rename the temporary file is removed and `path` is left exactly as it was.
fn compact_to(path: &Path, records: &[OrderOwnerRecord]) -> std::io::Result<()> {
    let mut bytes = Vec::with_capacity(records.len() * 96);
    for r in records {
        encode(&mut bytes, r);
    }
    vike_utility::atomic_file::write_atomic(path, &bytes)
}

/// Open `path` for appending, creating it, and make sure the next line starts on a fresh line (a
/// torn last line left by a crash must not swallow the first record written after it).
fn open_append(path: &Path) -> std::io::Result<std::fs::File> {
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
    if vike_utility::atomic_file::ends_mid_line(path)? {
        f.write_all(b"\n")?;
    }
    Ok(f)
}

/// The handle a composition root puts on `CoreConfig::order_owners`, and the core keeps for its
/// lifetime. Constructing one touches nothing; `assemble_core` starts it (load, then the writer).
/// Dropping it drains every record sent so far into the file and joins the writer.
pub struct OrderOwnerLog {
    path: PathBuf,
    /// `None` until started, and forever when persistence is off (an unreadable file, a failed
    /// open or spawn): every record is then a counted no-op.
    tx: Option<mpsc::Sender<OrderOwnerRecord>>,
    writer: Option<std::thread::JoinHandle<()>>,
    /// Records that did not reach the writer.
    unpersisted: u64,
}

impl std::fmt::Debug for OrderOwnerLog {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OrderOwnerLog")
            .field("path", &self.path)
            .field("persisting", &self.tx.is_some())
            .field("unpersisted", &self.unpersisted)
            .finish()
    }
}

impl OrderOwnerLog {
    /// A log at `path` (normally [`Self::in_state_dir`]). Reads and creates nothing yet.
    pub fn open(path: impl Into<PathBuf>) -> Self {
        OrderOwnerLog { path: path.into(), tx: None, writer: None, unpersisted: 0 }
    }

    /// [`ORDER_OWNERS_FILE`] under `state_dir` — the daemon's strategy-state directory, the one
    /// `CoreConfig::state_dir` names.
    pub fn in_state_dir(state_dir: &Path) -> Self {
        Self::open(state_dir.join(ORDER_OWNERS_FILE))
    }

    /// The file this log reads and appends.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Whether the writer runs — `false` before [`Self::start`] and for good after a start that
    /// found the file unusable (unreadable, unparsable, its directory or the writer not creatable),
    /// which is how `assemble_core` tells "the file knows nothing" from "the file could not say".
    pub(crate) fn is_persisting(&self) -> bool {
        self.tx.is_some()
    }

    /// BOOT: load the file (time-to-live measured back from `now_ms`), compact it when worthwhile,
    /// and start the writer. Returns what the file says; an empty answer when the file is missing,
    /// or cannot be read (then persistence stays OFF and the error is logged). Call once.
    pub(crate) fn start(&mut self, now_ms: i64) -> OrderOwnerLoad {
        if self.tx.is_some() {
            return OrderOwnerLoad::default();
        }
        let path = self.path.clone();
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
            && let Err(e) = std::fs::create_dir_all(parent)
        {
            tracing::error!(
                target: "vike_core::order_owners",
                path = %path.display(),
                error = %e,
                "order-ownership file's directory cannot be created — running WITHOUT ownership \
                 persistence (a resting order's fill after the next restart reaches no mount)"
            );
            return OrderOwnerLoad::default();
        }
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => {
                tracing::error!(
                    target: "vike_core::order_owners",
                    path = %path.display(),
                    error = %e,
                    "order-ownership file exists and cannot be read — running WITHOUT ownership \
                     persistence and leaving the file untouched (a resting order's fill after the \
                     next restart reaches no mount)"
                );
                return OrderOwnerLoad::default();
            }
        };
        let (mut folded, lines, skipped) = fold_bytes(&bytes);
        if lines > 0 && lines == skipped {
            tracing::error!(
                target: "vike_core::order_owners",
                path = %path.display(),
                lines,
                "order-ownership file holds no line this build can read — running WITHOUT \
                 ownership persistence and leaving the file untouched"
            );
            return OrderOwnerLoad::default();
        }
        if skipped > 0 {
            tracing::warn!(
                target: "vike_core::order_owners",
                path = %path.display(),
                skipped,
                lines,
                "order-ownership file had torn or unreadable lines — skipped; the file is compacted"
            );
        }
        folded.expire(now_ms);
        let loaded = folded.loaded();
        let mut file_lines = lines;
        if (skipped > 0 || needs_compaction(lines, folded.live()))
            && warn_compaction(&path, compact_to(&path, &folded.records()))
        {
            file_lines = folded.live();
        }
        let file = match open_append(&path) {
            Ok(f) => f,
            Err(e) => {
                tracing::error!(
                    target: "vike_core::order_owners",
                    path = %path.display(),
                    error = %e,
                    "order-ownership file cannot be opened for appending — running WITHOUT \
                     ownership persistence"
                );
                return loaded;
            }
        };
        let (tx, rx) = mpsc::channel::<OrderOwnerRecord>();
        let writer = Writer { path: path.clone(), file: Some(file), folded, file_lines };
        match std::thread::Builder::new()
            .name("th-order-owners".into())
            .spawn(move || writer.run(rx))
        {
            Ok(join) => {
                self.tx = Some(tx);
                self.writer = Some(join);
            }
            Err(e) => {
                tracing::error!(
                    target: "vike_core::order_owners",
                    error = %e,
                    "order-ownership writer thread cannot be spawned — running WITHOUT ownership \
                     persistence"
                );
            }
        }
        loaded
    }

    /// Send one record to the writer — the fold thread's whole cost (one channel send). A no-op,
    /// counted, when persistence is off.
    pub(crate) fn record(&mut self, rec: OrderOwnerRecord) {
        let Some(tx) = self.tx.as_ref() else {
            self.unpersisted += 1;
            return;
        };
        if tx.send(rec).is_err() {
            // The writer is gone (it only exits on a disconnect, so this is a panic in it).
            if self.unpersisted == 0 {
                tracing::error!(
                    target: "vike_core::order_owners",
                    path = %self.path.display(),
                    "order-ownership writer stopped — later records are not persisted"
                );
            }
            self.unpersisted += 1;
        }
    }
}

impl Drop for OrderOwnerLog {
    fn drop(&mut self) {
        // Disconnect first: the writer drains what is queued, writes it, and exits.
        self.tx = None;
        if let Some(join) = self.writer.take() {
            // A `join` Err is a writer panic; `append` already announced it (writer stopped).
            let _ = join.join();
        }
    }
}

/// The key a `ledger` line spelled its commission with before the rename of 2026-12-23 (journal format 50), and the
/// key it has now.
const LEDGER_COMMISSION_KEY_BEFORE_THE_RENAME: (&str, &str) =
    ("\"fees_paid\":", "\"commissions_paid\":");

/// One line's record. A `ledger` line written before the rename spells its commission `fees_paid`: it is read under
/// today's key, so a restart keeps the mount's row, and the next compaction writes it back in today's words.
fn parse_line(line: &[u8]) -> Option<OrderOwnerRecord> {
    serde_json::from_slice::<OrderOwnerRecord>(line).ok().or_else(|| {
        let (before, now) = LEDGER_COMMISSION_KEY_BEFORE_THE_RENAME;
        let text = std::str::from_utf8(line).ok().filter(|text| text.contains(before))?;
        serde_json::from_slice(text.replacen(before, now, 1).as_bytes()).ok()
    })
}

/// Fold a file's bytes: `(state, non-blank lines, skipped lines)`.
fn fold_bytes(bytes: &[u8]) -> (Folded, usize, usize) {
    let mut folded = Folded::default();
    let (mut lines, mut skipped) = (0usize, 0usize);
    for line in bytes.split(|b| *b == b'\n') {
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        lines += 1;
        match parse_line(line) {
            Some(rec) => folded.apply(rec),
            None => skipped += 1,
        }
    }
    (folded, lines, skipped)
}

/// Log a failed compaction; `true` when it succeeded.
fn warn_compaction(path: &Path, outcome: std::io::Result<()>) -> bool {
    match outcome {
        Ok(()) => true,
        Err(e) => {
            tracing::warn!(
                target: "vike_core::order_owners",
                path = %path.display(),
                error = %e,
                "order-ownership file could not be compacted — kept as it was, still appended to"
            );
            false
        }
    }
}

/// The `th-order-owners` thread's state.
struct Writer {
    path: PathBuf,
    /// `None` while a compaction renames over the file, and after a write or a reopen failed (the
    /// next batch reopens it).
    file: Option<std::fs::File>,
    /// The live state, kept so a compaction needs no read of the file.
    folded: Folded,
    /// Lines in the file now (or the count a compaction is next measured against).
    file_lines: usize,
}

impl Writer {
    /// A batch that does not land is KEPT and written again whole at every poll, through a reopened
    /// file (`open_append` ends the line a partial write tore first): what a partial write did land
    /// is followed by the whole batch again, in order, and a fold ends where the batch alone ends
    /// (each record sets or removes an entry). It is said at WARN on the first failure and at ERROR once
    /// [`WRITE_ATTEMPTS`] polls in a row have failed; the retries go on while the core runs, and end
    /// there at the stop, which says what it gives up.
    fn run(mut self, rx: mpsc::Receiver<OrderOwnerRecord>) {
        // The records not in the file yet, and how many.
        let mut buffer: Vec<u8> = Vec::new();
        let mut pending = 0usize;
        // Polls in a row whose write did not land.
        let mut failures = 0u32;
        loop {
            std::thread::sleep(POLL);
            let mut closed = false;
            loop {
                match rx.try_recv() {
                    Ok(rec) => {
                        encode(&mut buffer, &rec);
                        self.folded.apply(rec);
                        pending += 1;
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        closed = true;
                        break;
                    }
                }
            }
            if !buffer.is_empty() {
                // `None` after a failed write or a failed reopen: reopened here, at every poll.
                let wrote = match self.file.take() {
                    Some(f) => Ok(f),
                    None => open_append(&self.path),
                }
                .and_then(|mut f| {
                    f.write_all(&buffer)?;
                    f.flush()?;
                    Ok(f)
                });
                match wrote {
                    Ok(f) => {
                        self.file = Some(f);
                        if failures > 0 {
                            tracing::warn!(
                                target: "vike_core::order_owners",
                                path = %self.path.display(),
                                failures,
                                "order-ownership file writable again: the kept records are written"
                            );
                        }
                        failures = 0;
                        self.file_lines += pending;
                        pending = 0;
                        buffer.clear();
                    }
                    Err(e) => {
                        failures = failures.saturating_add(1);
                        if failures == 1 {
                            tracing::warn!(
                                target: "vike_core::order_owners",
                                path = %self.path.display(),
                                error = %e,
                                "order-ownership batch not written — kept, and retried at every poll"
                            );
                        } else if failures == WRITE_ATTEMPTS {
                            tracing::error!(
                                target: "vike_core::order_owners",
                                path = %self.path.display(),
                                error = %e,
                                pending,
                                "order-ownership file still takes no write — these orders lose their \
                                 owner at the next restart unless it takes one before"
                            );
                        }
                    }
                }
            }
            if needs_compaction(self.file_lines, self.folded.live()) {
                self.compact();
            }
            if closed && (buffer.is_empty() || failures >= WRITE_ATTEMPTS) {
                if !buffer.is_empty() {
                    tracing::error!(
                        target: "vike_core::order_owners",
                        path = %self.path.display(),
                        pending,
                        "order-ownership writer stopped with records not written — these orders lose \
                         their owner at the next restart"
                    );
                }
                break;
            }
        }
    }

    /// Rewrite the file to the folded state (time-to-live measured from the newest `ts` seen),
    /// closing the append handle first and reopening it after, whichever way the rename went.
    fn compact(&mut self) {
        self.folded.expire(self.folded.newest_timestamp);
        self.file = None;
        if warn_compaction(&self.path, compact_to(&self.path, &self.folded.records())) {
            self.file_lines = self.folded.live();
        } else {
            // Back off: the next attempt waits for another full threshold of lines.
            self.file_lines = 0;
        }
        match open_append(&self.path) {
            Ok(f) => self.file = Some(f),
            Err(e) => tracing::warn!(
                target: "vike_core::order_owners",
                path = %self.path.display(),
                error = %e,
                "order-ownership file cannot be reopened after compaction — the next batch \
                 reopens it"
            ),
        }
    }
}

#[cfg(test)]
#[path = "order_owners_tests.rs"]
mod tests;
