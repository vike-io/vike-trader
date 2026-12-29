//! Point-in-time read of what the journal believes happened — the third leg of the three-way
//! cross-check `recon::diff` runs when handed one. Built from the vike-data journal's materialized
//! `exec_fill`/`execution_order` series (the live store read is injected via
//! `CoreConfig::journal_view_provider` at the `reconcile_reports` call site in `vike-core::runtime`
//! — the binary owns the store); callers and tests may also construct a `ReconcileJournalView` directly.
//! Optional: `diff(..., journal: None)` is the plain local-vs-venue (two-way) comparison; `Some`
//! unlocks `Divergence::JournalDivergence` for the restore/persistence-bug class this edge exists
//! to catch — a venue fill the journal recorded but live in-memory local state (the
//! `Account`/registry) has since lost, e.g. after a bad restore or a fold that dropped an event.
//!
//! Its orders are kept by KEY (decision 0317; plan D's N5″-5.0b), under the table of the registry the pass is
//! judged against: the builder is handed that table's render face (`ReconcileJournalViewHook`'s second argument),
//! opens it as its host (`vike_order_sessions::OrderSessions::of_face`) and parses each journaled id once, so `diff`
//! finds the journal's record of a venue row by the row's key.

use std::collections::HashSet;

use vike_model::OrderStatus;

use crate::OrderKeyMap;

/// A point-in-time snapshot of the journal's view of orders and fills, borrowed by
/// `recon::diff` alongside the live `ReconcileLocalView` and the venue reports.
///
/// `Default` is the EMPTY view — no recorded trade ids, no recorded orders — and it is
/// deliberately available because a builder that could not read the journal has to return
/// something. ⚠ An empty view is behaviourally IDENTICAL to `diff(..., journal: None)`: every
/// `seen_trade_ids.contains` and every `orders.get` misses, so the fill leg falls through to
/// `MissingFill` and the order leg to `UnknownOrder`, exactly as the two-way comparison does. That
/// is why `vike_tradehub_core::journal_view_from_store` LOGS on the paths that produce one — the value
/// itself cannot tell a caller that the third leg went missing.
#[derive(Default)]
pub struct ReconcileJournalView {
    /// venue trade_ids the journal has recorded (fill dedup source of truth, journal side).
    pub seen_trade_ids: HashSet<String>,
    /// order client id (its key under the registry's table) -> last known order status, per the journal.
    pub orders: OrderKeyMap<OrderStatus>,
}
