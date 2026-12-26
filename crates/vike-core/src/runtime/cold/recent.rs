//! COLD: no backtest reaches it. A history core keeps no recent-events ring (`recent_events_cap` 0, which
//! `crates/vike-core/src/runtime/cold/history.rs`'s `CoreStepper::new` sets), so `error_of` runs only on a LIVE core,
//! on every event it delivers (the ring's `note_event`), and `error_of_mut` only in a replay.
//! The recent-events ring's EVENT side: what a delivered event's twin carries beyond its figures (its error,
//! `error_of`). The line's typed form and its one format are `vike_execution`'s (`vike_execution::RecentLine`,
//! `vike_execution::RecentLineWords`): a reader renders a twin it read off the wire through the very function the core
//! renders its line with, so the two cannot drift. The ring itself holds RENDERED `Arc<str>` lines, rendered on the
//! fold at push (`crates/vike-core/src/runtime/cold/ring.rs`'s `note_event`), beside one twin per line.
//!
//! ## Why the render is on the fold (perf audit 2026-07-28, finding #2)
//!
//! Every event the `EventBus` delivers goes into a `recent_events_cap`-bounded ring, and that drain
//! (`CoreThread::drain_delivered`) runs inside the `p99 core-hop < 10 µs` gate: `fold_guarded` calls it after every
//! fold that delivered. The line is rendered there (`note_event`: the twin by `vike_execution::RecentLine::of`, its
//! line at once, both pushed), never at publish: publish also runs on every idle transition, so on a sporadic feed it
//! runs once per event and a deferred render is only relocated. `note_event`'s doc carries the measurement.
//!
//! The twin allocates nothing (the render that follows it on the fold does allocate the line), but for an event that
//! carries an error:
//! - `order_client_id` is the event's 16-byte `Copy` key, rendered through the core's table
//!   (`vike_model::orders::client_id::OrderSessions`) when the line is: the text it was minted or parsed as.
//! - `symbol` is already an interned `Symbol` on the event and `venue` a typed `Venue`, so both are stored by `Copy`.
//!   (Order client ids are deliberately NOT interned — unbounded per-order cardinality would leak the never-freed
//!   `Symbol` table; see `vike_model::events`' interning contract.)
//!
//! ## A line carries no words; its typed twin carries the figures and the error (SPEC_NO_TEXT Q4)
//!
//! A refusal's line is `{kind} {order_client_id}`, as every other order line is: `OrderRejected <id>`, never
//! `OrderRejected <id> (<reason>)`. EVERY line has a TYPED twin (`vike_execution::RecentNoteView`: the event's shape
//! with its figures and the error it carries), which the core keeps beside the ring
//! (`crates/vike-core/src/runtime/cold/ring.rs`'s `note_twin`) and publishes as `CoreSnapshot::recent_notes`; a
//! reader decides on the twin and renders its error from the catalog, never from a line.
//!
//! ## A runtime line is its catalog id; its twin says it
//!
//! A line the core writes itself (a risk watchdog's verdict) goes through
//! `crates/vike-core/src/runtime/cold/ring.rs`'s `say`: the line is the note's catalog id word alone
//! (`core.risk.drawdown_latch.tripped`), and its twin (`vike_execution::RecentLine::Runtime`) carries the note's id and
//! typed params, in the SAME twin ring and numbering as an event line's. A screen puts the words back from the catalog
//! (`vike_tradehub_client::wire::CoreSnapshotWire::recent_said`), so the core renders none.
//!
//! ## The rendering contract
//!
//! `vike_execution::RecentLine::write_to` must produce the string `recent_tests::render_matches_the_reference_format`
//! pins: the `vike-trader trade` event pane, the MCP and several live smokes match on these lines. That test keeps
//! the older `format!` body as its reference (`describe_event_reference`: its four refusal lines without their
//! words, the one change) and asserts equality over one instance of every [`vike_model::events::Event`] variant.
//!
//! **An event line on the ring carries NO words, and EVERY line has a typed twin the line is rendered from**
//! (SPEC_NO_TEXT Q4, the section above). The twin (`vike_execution::RecentNoteView`, 56 bytes: a sequence number and
//! a `vike_execution::RecentLine`, one variant per line SHAPE: an order line's `Order` with the event's
//! `vike_model::events::EventKind`, the order's key and the event's `error` as a shared `KeptError`; a fill's `Fill`
//! and a modify's `Modified` with their figures; a position's `Position`, an account's `Account`, a funding's,
//! liquidation's or commission correction's `Amount`; a salvaged event's `Lost`; or a runtime note's `Runtime`, its
//! `says` the same way (`crates/vike-core/src/runtime/watchdog/risk_notes.rs`'s module doc); its words by value,
//! since a note outlives the bounded text table's hold on them) is made by `vike_execution::RecentLine::of` and its
//! line by `vike_execution::RecentLine::write_to`, THE line format a reader of the wire twin renders with too
//! (`vike_execution::RecentLineWords`). It goes into a COLD ring (`CoreCold::recent_notes`) through the out-of-line
//! `crates/vike-core/src/runtime/cold/ring.rs`'s `note_twin`: no format, no allocation once the ring is full
//! but for an event that carries an error, and the fold names no cold field for it. `publish` clones the ring out
//! (`copy_out_recent_notes`, one allocation and a refcount per error or note) only when a twin landed since the last
//! publish, else it hands the same list again (two refcounts). The snapshot carries the core's `OrderSessions`
//! beside it (`vike_execution::RecentNotes`), so the tradehub puts each key into its text at its edge, off the fold.
//! A reader (the one-shot CLI's outcome look) reads the twin and puts the words together; a test asserts a refusal by
//! the twin's `error`, never by a line's words (`runtime/tests/unheld_cancel.rs`'s `refusals_of`).

use vike_model::events::Event;

/// The error `event` carries for its line's typed twin (the module doc): a refusal's, or a cancel's when the venue
/// refused the order after taking it or the node ended it (`vike_model::events::CancelCause`). Exhaustive, no `_` arm,
/// so a new variant that carries an error is a compile error here and never a twin without it.
///
/// How often: once per event a live core delivers (the ring's `note_event`: several an order and a fill) and once per
/// command record a replay reads; never in a history run, whose ring is off.
pub(crate) fn error_of(event: &Event) -> Option<vike_errors::ErrorCode> {
    match event {
        Event::OrderRejected(e) => e.error.map(vike_errors::NestedError::written),
        Event::OrderDenied(e) => e.error.map(vike_errors::NestedError::written),
        Event::OrderCanceled(e) => e.error.map(vike_errors::NestedError::written),
        Event::OrderCancelRejected(e) => e.error.map(vike_errors::NestedError::written),
        Event::OrderModifyRejected(e) => e.error.map(vike_errors::NestedError::written),
        Event::Fill(_)
        | Event::OrderSubmitted(_)
        | Event::OrderAccepted(_)
        | Event::OrderTriggered(_)
        | Event::OrderPartiallyFilled(_)
        | Event::OrderFilled(_)
        | Event::OrderExpired(_)
        | Event::OrderLiquidated(_)
        | Event::OrderModified(_)
        | Event::PositionOpened(_)
        | Event::PositionChanged(_)
        | Event::PositionClosed(_)
        | Event::AccountState(_)
        | Event::Funding(_)
        | Event::PositionLiquidated(_)
        | Event::CommissionCorrection(_)
        | Event::OrderResized(_) => None,
    }
}

/// [`error_of`]'s slot, to write: the replay rebuilds a tail event's error from the words kept at its decode
/// (`crate::replay::refold`'s `JournalTailWords`). The same variants, exhaustive for the same reason.
///
/// How often: once per event of a crash tail the replay pumps (`JournalTailWords::refresh`); never on a running
/// core's fold.
pub(crate) fn error_of_mut(event: &mut Event) -> Option<&mut vike_errors::NestedError> {
    match event {
        Event::OrderRejected(e) => e.error.as_mut(),
        Event::OrderDenied(e) => e.error.as_mut(),
        Event::OrderCanceled(e) => e.error.as_mut(),
        Event::OrderCancelRejected(e) => e.error.as_mut(),
        Event::OrderModifyRejected(e) => e.error.as_mut(),
        Event::Fill(_)
        | Event::OrderSubmitted(_)
        | Event::OrderAccepted(_)
        | Event::OrderTriggered(_)
        | Event::OrderPartiallyFilled(_)
        | Event::OrderFilled(_)
        | Event::OrderExpired(_)
        | Event::OrderLiquidated(_)
        | Event::OrderModified(_)
        | Event::PositionOpened(_)
        | Event::PositionChanged(_)
        | Event::PositionClosed(_)
        | Event::AccountState(_)
        | Event::Funding(_)
        | Event::PositionLiquidated(_)
        | Event::CommissionCorrection(_)
        | Event::OrderResized(_) => None,
    }
}

#[path = "recent_tests.rs"]
#[cfg(test)]
mod recent_tests;
