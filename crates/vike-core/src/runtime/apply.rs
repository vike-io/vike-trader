//! The order-write role's root page: its contract (below), its `apply/` children, the two contingency-link
//! strippers (`strip_contingency_links`, which `apply/modify.rs` reaches through its glob, and
//! `strip_contingency_links_in_place`) and the white-box tests. Its doors are
//! `crates/vike-core/src/runtime/cold/apply.rs`, the per-order link test
//! `crates/vike-core/src/runtime/hot/apply.rs`'s `has_contingency_links`; the submit, the conditional arms, the combo
//! and the order list are `runtime/hot/` and `runtime/cold/` (`submit.rs`, `conditional.rs`, `combo.rs`,
//! `order_list.rs`).
//!
//! `apply_intent` — THE order-write lowering site: every OrderIntent from every origin (external
//! Command path, LiveBroker strategy drain, conditional FIRE, margin-call liquidation) is meant to
//! flow through here — mint → route → RiskGate (inside `submit_order`) → client — so order
//! submission has one gated, mint-consistent path. (A source-scan test in the control-boundary
//! tests enforces that no engine submit call lives outside this file and its `apply/` children.) `use super::*` re-exports
//! the parent fold module's imports.
//!
//! **An order is born at the core's clock, where the core sends it** (T2, PR #4651): an operator's at its entry
//! (`crates/vike-core/src/runtime/cold/apply.rs`'s `enter_operator_order`, whose doc lists every site), a bar step's at the core's
//! clock, which is its bar's CLOSE (the stepper's moment close on history, the reading at the close live and never before
//! it; never a per-order sum: `crates/vike-core/src/runtime/strategy_drive.rs`'s `drain_step_buffered`). ⚠ That clock is
//! `core_clock`'s, the reading stamped once per message and per due timer, NEVER an engine's `now_ms`: every order a moment
//! lowers before its steps (a fired stop, the account checks') moves that to the bar's OPEN. A birth reads it (the
//! order events' and ends' deliveries, the hooks', the status and the cuts a bar step tells, at its close, a timer's arm, a
//! book's emulated step; its doc lists them and the ones that keep their own time by design: a tick's, an `on_fill`'s, a
//! fired order's, `on_start` at a moment's open, the mark and reference-quote hooks), or `core_clock_of` where an
//! engine's own event releases a child (an OTO's, an OUO's resize), and a sandboxed bar reply its hook's `now()`
//! (`MountReply::strategy_now`). ⚠ **Its one floor** (`seen_clock`): what a hook or an order event's delivery places is
//! never born before the close of the newest bar its mount was lent, so a live core whose source runs ahead of its clock
//! dates a midnight fold's order at or after midnight (a no-op on history). And a held release,
//! a released OTO child, an emulated child and a modify's replacement when each is sent. A paper book anchors a `day` on the
//! stamp; the core's own day sweep on `created_ms`, a replacement on its chain root's (`sweep_gtd_expiry`). ⚠ **A journal
//! whose FIRST `Snapshot` predates this PR replays with the new stamps, and the offline fence (the `replay_journal` bin,
//! `replay_offline`) reads `HashMismatch`** when the older build journaled after that `Snapshot` any of: an operator's
//! order (now stamped at its record's `now_ms`; the older build sent it unstamped), a held release, a released OTO or
//! order-list child, an emulated child, or a cancel-then-new replacement (each now stamped at its replayed clock; the
//! older build kept its parent's or original's stamp). A one-time replay-check mismatch across the upgrade, never for a
//! journal begun after it, as the native time release's: it lasts until the archive pass moves the older segments out
//! (`vike_journal`'s `prune_before_latest_snap`). Only a one-engine journal with no waker record reaches that check (its
//! core armed none of the risk clock, the stuck-order watchdog and a dead-man): a live core always arms the risk clock,
//! whose journaled waker ticks `replay_from` refuses first (`Unsupported`). A strategy's order carries its stamp in its
//! record and replays as written. The boot restore is
//! unaffected: it takes its base `Snapshot` as written (a paper book rests an unstamped order on
//! its `created_ms`, `vike_paper`'s `rest_journaled`), and a crash tail it refolds stamps those orders at their records'
//! clocks (`crates/vike-core/tests/journal/boot_restore/paper_book_orders.rs`'s `a_day_order_keeps_its_day_across_a_restart`).
//! No journal format step: it would keep the older build's stamping at five sites as a second law, gated per record, and
//! a reader exposes only the latest segment's version (`vike_journal::Journal::latest_segment_version`), for one offline
//! check.

use super::*;

/// What an arm, a disarm and a core-held stop say in the recent-events ring (`conditional_notes.rs`'s module doc).
pub(crate) mod conditional_notes;
/// The OTO/OCO/OUO drive (`contingency.rs`'s module doc).
pub(crate) mod contingency;
/// What the OTO/OCO/OUO drive says in the recent-events ring (`contingency_notes.rs`'s module doc).
pub(crate) mod contingency_notes;
mod exit;
/// The modify of a resting order: native, or cancel-then-new (`modify.rs`'s module doc).
pub(crate) mod modify;
/// A history core's cancel and modify by the order's number (`numbered.rs`'s module doc).
mod numbered;
mod routed;

/// Strip the OTO/OCO linkage from a request about to go to the VENUE. The core emulates OTO/OCO in
/// its own [`vike_execution::ContingencyBook`], so the venue — or an OCO-enforcing test client like the
/// paper exchange — must see a PLAIN order. Left intact, a client that also holds OTO children would
/// RE-hold a just-released exit (whose parent already filled and can never re-arm it there),
/// dead-locking the fill. No mounted venue enforces OCO/OTO natively today; a future native-OCO
/// venue would pass the linkage through here instead of stripping it.
pub(in crate::runtime) fn strip_contingency_links(mut req: OrderRequest) -> OrderRequest {
    strip_contingency_links_in_place(&mut req);
    req
}

/// [`strip_contingency_links`] of a request where it lies: nothing of it is moved.
pub(in crate::runtime) fn strip_contingency_links_in_place(req: &mut OrderRequest) {
    req.parent_order_id = None;
    req.linked_order_ids.clear();
    req.contingency_type = None;
    req.order_list_id = None;
}

#[path = "tests/apply.rs"]
#[cfg(test)]
mod apply_tests;
