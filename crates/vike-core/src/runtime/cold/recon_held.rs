//! The three LOG lines of a held reconcile divergence: entered, cleared, still held.
//!
//! The state that decides WHEN one is said is `vike_execution::recon::ReconcileHeldAnnouncer`
//! (`crates/vike-execution/src/recon/held.rs`, pure: it touches no `tracing`). The lines stay here with their targets
//! written out, so moving this file cannot re-label one
//! (`crates/vike-core/src/runtime/tests/recon_held/log_lines.rs`'s `the_held_warn_keeps_its_log_target`). Reached
//! only off the fold: `crates/vike-core/src/runtime/cold/reconcile.rs`'s `hold_reconcile_alerts` and
//! `file_held_alert`.

use vike_execution::recon::{ReconcileHeldId, ReconcileHeldSummary};
use vike_model::accounts::account_keys::AccountRef;

/// The ONE warn a newly-held divergence gets. Operators and log queries key on the message text; `instance` tells
/// two same-kind divergences on one venue apart.
///
/// ⚠ `account` rides beside `venue` on all three emitters. With one account per venue the two fields carry the SAME
/// string; with fifty accounts of one exchange `venue` alone cannot say which book an operator has to look at.
/// `ReconcileManager`'s staleness ERRORs carry `account` for the same reason.
///
/// How often: once per divergence that enters the held set (the announcer's verdict), never once per pass.
pub(crate) fn warn_newly_held(alert_id: u64, id: &ReconcileHeldId, detail: &str) {
    tracing::warn!(
        target: "vike_core::runtime::recon_held",
        alert = alert_id,
        venue = %id.venue,
        account = %id.account,
        kind = ?id.kind,
        instance = %id.instance,
        detail = %detail,
        "reconcile divergence HELD — awaiting operator confirm"
    );
}

/// A held divergence the venue stopped reporting. INFO, not WARN: it is the good transition, and it
/// is the one an operator otherwise has no way to observe at all.
///
/// How often: once per held divergence a delivered reconcile pass no longer reports.
pub(crate) fn info_cleared(id: &ReconcileHeldId) {
    tracing::info!(
        target: "vike_core::reconcile",
        venue = %id.venue,
        account = %id.account,
        kind = ?id.kind,
        instance = %id.instance,
        "reconcile divergence no longer reported — was HELD, now absent from this account's pass"
    );
}

/// The periodic backlog re-statement. WARN, because an unattended backlog still needs an operator.
///
/// Takes the venue and the account because the summary is an ACCOUNT's backlog while the label an operator reads is
/// the exchange; `account` equals `venue` for a venue with one account.
///
/// How often: once per account each time the announcer's backlog summary falls due while divergences stay held.
pub(crate) fn warn_summary(venue: &str, account: AccountRef, s: &ReconcileHeldSummary) {
    tracing::warn!(
        target: "vike_core::runtime::recon_held",
        venue = %venue,
        account = %account,
        held = s.held,
        kinds = %s.kinds,
        quiet_ms = s.quiet_ms,
        "reconcile divergences still HELD — unchanged since the last line, awaiting operator confirm"
    );
}
