//! ORDER OWNERSHIP across a restart, its TYPED half (decision 0113): what the core sends the ownership file
//! ([`OrderOwnerRecord`]), what a boot load of it hands the core ([`OrderOwnerLoad`] of [`OrderOwnerEntry`]) and the
//! handle the core calls ([`OrderOwnersHook`], on `vike_core::CoreConfig::order_owners`). Typed values: no line of
//! the file is spelled here.
//!
//! **A line's id enters as its key** (decision 0317's amendment of 2026-12-28): the hook keys each loaded line's id
//! where the file is read, in the table the core lends [`OrderOwnersHook::start`] (its one table), so the core reads
//! no line's text into a key.
//!
//! The file itself (its JSON lines, the `th-order-owners` writer thread, the boot read, the compaction) is
//! `crates/vike-tradehub-core/src/order_owners.rs`'s `OrderOwnerLog`, whose `//!` block is the file's contract; the
//! core's sites are `crates/vike-core/src/order_owners.rs`'s module doc.
//!
//! Why here, below the core, and not in it: the core's white-box tests link vike-tradehub-core (and so the real
//! writer) through a dev-dependency that sees a SECOND copy of vike-core. A trait of vike-core's would be another
//! trait there, and every restart test would need a recording double and a second fold; a trait of this crate's is
//! one trait in both, as the pure halves of the core's cold state machines are this crate's.

use vike_marketdata::Symbol;
use vike_model::accounts::account_keys::AccountLabel;
use vike_model::orders::client_id::{OrderIdKey, OrderSessionsRender};
use vike_model::{MountId, OrderClientId, OrderVenueId, Venue};

use crate::MountAttribution;

/// One order a mount minted, as the file remembers it: its owner and, when the `own` line carried
/// them, what the order was. This is the unit [`OrderOwnerLoad`] and the core's
/// restored-order collection (`CoreCold::restored_orders`) hold.
///
/// Every field after `mount_id` is `None`/`false` for a line written before it existed, and for an
/// order whose facts the core could not read at mint (a RiskGate denial never reaches a registry; a
/// held bracket exit may not be in one): such an entry restores OWNERSHIP only.
///
/// TYPED: the line's words are read once, where the file is read (vike-tradehub-core's `Folded::apply`), and written
/// only into a line (its `own_line`) or the restore planner's ref ([`Self::venue_account_words`]). A line whose venue
/// or account this build cannot read keeps them as words ([`Self::unread`]) and names no venue, no account and no
/// engine.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct OrderOwnerEntry {
    pub order_client_id: OrderClientId,
    /// The mount's ID (a slot index is not stable across restarts).
    pub mount_id: MountId,
    /// The exchange the order was routed to.
    pub venue: Option<Venue>,
    pub symbol: Option<Symbol>,
    /// The account label of the book the order went to, a leg's named by its account (decision 0293) too; `None` for
    /// a venue's default account.
    pub account: Option<AccountLabel>,
    /// The LABEL the strategy placed the order with (`vike_model::OrderBroker::place`): words for people, compared
    /// nowhere (decision 0313). Kept under the key `tag` on the line.
    pub tag: Option<String>,
    /// The id the mount's strategy holds for the order (decision 0313): what a restore files it back under, so its
    /// events and fills are heard under it and a strategy that saved it finds the order. `None` on a line written
    /// before the key (the restore mints one for its mount) and for an order no placing verb made.
    pub oid: Option<vike_model::OrderStrategyId>,
    /// The order's limit price, from the `own` line (written at the mint by `own_order_client_id`) or, for a
    /// line that lacks it, from the JOURNAL (`vike_core::replay::OrderOwnerCandidate::price`): the price the
    /// reconcile adoption puts on the registry entry it rebuilds from a venue report that has none
    /// (decision 0127, amending decision 0120's verdict 8). The file carries it, so a box with NO
    /// journal (or a torn one) restores it too.
    pub price: Option<f64>,
    /// Whether the order was `reduce_only`, from the `own` line or the journal (like
    /// [`Self::price`]). A venue report carries no such flag, so an adopted order would forget that
    /// it only reduces a position; the reconcile adoption puts it back on the registry entry.
    pub reduce_only: bool,
    /// The stop's trigger price, from the `own` line or the journal (see [`Self::reduce_only`]).
    pub trigger_price: Option<f64>,
    /// The order's lifetime, from the `own` line or the journal: a venue report carries none, and the
    /// venues whose modify sends one would otherwise re-place an adopted order as `GTC`. `None`: nothing
    /// remembers it (a line written before the field, with no journal), so the adopted order's
    /// `lifetime_unknown` stays set.
    pub time_in_force: Option<vike_model::TimeInForce>,
    /// The good-till-date deadline that goes with [`Self::time_in_force`].
    pub gtd_expiry: Option<i64>,
    /// What of the order is still to fill: the `own` line's quantity (the whole order at the mint), or the JOURNAL's
    /// (`vike_core::replay::OrderOwnerCandidate::remaining`: its quantity less what it filled before the stop), which
    /// wins. An order the restore finds FILLED WHILE DOWN ends for its mount only with the fill that takes the last of
    /// it (vike-core `restore.rs`'s `restore_filled`). `None`: nothing remembers it, and its first fill ends it.
    pub remaining: Option<f64>,
    /// The order's kind as the registry held it at the mint (`None`: a line written before the
    /// field, or an order the core could not read). The restore planner reads it to tell a TRIGGER
    /// kind, which a venue's open-order read may not list, from a plain one
    /// (`crate::recon::plan_restore`; `ReconcileClient::lists_trigger_orders`).
    pub order_type: Option<vike_model::OrderType>,
    /// The venue order id the venue acknowledged ([`OrderOwnerRecord::VenueId`]), `None` until the engine
    /// learned it and for a line written before the field. The restore planner joins a fill row that
    /// carries no order client id to the order by it (`crate::recon::RestoredOrderRef::venue_order_id`).
    pub venue_order_id: Option<OrderVenueId>,
    /// The venue and account words of a line this build cannot read (a venue off its roster, such as a newer
    /// build's after a rollback, or a label it cannot parse), as read; [`Self::venue`] and [`Self::account`] are
    /// then `None`. Such a line is no venue's, so no engine holds it and no pass judges it, as when the core compared
    /// words; it is never read as the off-roster `Venue::User`, whose pass would judge an order that is not its own.
    pub unread: Option<Box<UnreadWords>>,
}

/// [`OrderOwnerEntry::unread`]: an `own` line's venue and account words, as read.
#[derive(Debug, Clone, PartialEq)]
pub struct UnreadWords {
    pub venue: Option<String>,
    pub account: Option<String>,
}

impl OrderOwnerEntry {
    /// The venue and account words this entry writes into its line and hands the restore planner
    /// (`crate::recon::RestoredOrderRef`): an unread line's own words, else its values' words.
    pub fn venue_account_words(&self) -> (Option<String>, Option<String>) {
        match &self.unread {
            Some(words) => (words.venue.clone(), words.account.clone()),
            None => (
                self.venue.map(|v| v.word().to_string()),
                self.account.and_then(|a| a.text().map(str::to_string)),
            ),
        }
    }
}

/// A row of a stopped strategy's share by its instrument and its account (`None`: its route's book for the venue).
pub type ShareRowKey = (vike_model::InstrumentKey, Option<AccountLabel>);

/// What a boot load hands `assemble_core`: ownership and ledgers keyed by MOUNT ID (a slot index is
/// not stable across restarts), in a deterministic order (owners by `ts` then order client id, ledgers and floors by
/// the mount id's TEXT, the order the file has always written them in).
#[derive(Debug, Default, Clone, PartialEq)]
pub struct OrderOwnerLoad {
    /// Oldest mint first, so of two lines naming one id the later wins when they are applied in order. Each beside
    /// its id's KEY, keyed once by the hook in the table [`OrderOwnersHook::start`] is lent.
    pub order_client_ids: Vec<(OrderIdKey, OrderOwnerEntry)>,
    /// `(mount_id, ledger)`.
    pub ledgers: Vec<(MountId, MountAttribution)>,
    /// `(mount_id, the highest order id it ever used)` (decision 0313), by mount id: what each mount's counter
    /// resumes above, the forgotten lines' ids included.
    pub floors: Vec<(MountId, vike_model::OrderStrategyId)>,
    /// `(mount_id, its own row's instrument and account, parked)` of every id whose last own-row line names its
    /// instrument ([`OrderOwnerRecord::Ledger`]'s `own`), by mount id: the instrument `None` when this build cannot
    /// read the line's words, `parked` when the line marks a stopped strategy's share.
    pub own: Vec<(MountId, Option<ShareRowKey>, bool)>,
}

/// One record the core SENDS the ownership file, typed: the writer spells its line (vike-tradehub-core's
/// `OrderOwnerLine`), on its own thread. Five of the file's six kinds; the sixth, `floor`, only a compaction writes.
#[derive(Debug, Clone, PartialEq)]
pub enum OrderOwnerRecord {
    /// A mount minted `entry`'s order client id at `ts` (the core clock's ms): the `own` line of the entry, every
    /// fact it carries (an unread line's words as read).
    Own { entry: Box<OrderOwnerEntry>, ts: i64 },
    /// The venue acknowledged `order_client_id` with `venue_id` (the `own` line is written at the mint, before
    /// any acknowledgement exists): the id a fill row of the order will carry when it carries no order client id.
    VenueId { order_client_id: OrderClientId, venue_id: OrderVenueId },
    /// `order_client_id`'s order has been terminal past the prune linger: it owns nothing any more.
    Forget { order_client_id: OrderClientId },
    /// One row of `mount_id`'s attribution ledger, at `ts`: a leg's row when `leg` names its instrument and account,
    /// else the mount's OWN row, whose line names its instrument and account when `own` does and marks a stopped
    /// strategy's share `parked` (decision 0113's verdict 5).
    Ledger {
        mount_id: MountId,
        size: f64,
        avg_px: f64,
        realized_pnl: f64,
        commissions_paid: f64,
        ts: i64,
        leg: Option<ShareRowKey>,
        own: Option<ShareRowKey>,
        parked: bool,
    },
    /// The mount id has nothing left: forget every order client id of `mount_id` and its ledger. Sent when a
    /// stopped strategy's share is closed (every row zero) and no order of the id still works.
    Unmount { mount_id: MountId },
}

impl OrderOwnerRecord {
    /// The [`Self::Ledger`] record of one row: `leg` is the row's `(instrument, account)`, `None` for the mount's own.
    /// `own` is the own row's `(instrument, account label)`, which its line states (`None` on a leg's line), and
    /// `parked` marks a stopped strategy's own row.
    pub fn ledger_row(
        mount_id: MountId,
        row: &MountAttribution,
        leg: Option<ShareRowKey>,
        own: Option<ShareRowKey>,
        parked: bool,
        ts: i64,
    ) -> OrderOwnerRecord {
        OrderOwnerRecord::Ledger {
            mount_id,
            size: row.size,
            avg_px: row.average_price,
            realized_pnl: row.realized_pnl,
            commissions_paid: row.commissions_paid,
            ts,
            leg,
            own,
            parked,
        }
    }
}

/// **What the core calls to load the ownership file at boot and to record into it** (`vike_core::CoreConfig::order_owners`):
/// the node's is vike-tradehub-core's `OrderOwnerLog`. The core calls it on its own thread, in its own order.
pub trait OrderOwnersHook: Send {
    /// BOOT: read the file (time-to-live measured back from `now_ms`) and start recording. What the file says, each
    /// line's id keyed once in `sessions`, the core's one table, which the core hands by its render face and the host
    /// opens to read the file's ids into (`vike_order_sessions::OrderSessions::of_face`, the fence's P9); an empty
    /// answer when it is missing or cannot be read. Called once.
    ///
    /// How often: once per core, at `assemble_core`.
    fn start(
        &mut self,
        now_ms: i64,
        sessions: &std::sync::Arc<dyn OrderSessionsRender>,
    ) -> OrderOwnerLoad;

    /// Whether records reach the file: `false` before [`Self::start`] and for good after a start that found the file
    /// unusable, which is how `assemble_core` tells "the file knows nothing" from "the file could not say".
    ///
    /// How often: once per core, at `assemble_core`.
    fn is_persisting(&self) -> bool;

    /// Send one record; never blocks the caller (a counted no-op when the file is off).
    ///
    /// How often: never in a backtest (no ownership file); live, once per order a mount mints, per venue accept, per
    /// pruned order, per attributed fill's ledger row and per share stop, close and unmount.
    fn record(&mut self, rec: OrderOwnerRecord);
}
