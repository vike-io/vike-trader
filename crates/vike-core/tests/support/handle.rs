//! Helpers over a running core's handle and its published snapshot, and the guard that joins a
//! spawned core when a test unwinds past it.

use std::time::{Duration, Instant};

use vike_execution::BarUpdate;
use vike_marketdata::Bar;

/// A spawned core that is shut down and JOINED when it leaves scope, on a failing run too.
///
/// `vike_core::CoreHandle` has no join-on-drop: dropping it closes the ingest lane and DETACHES the
/// `th-core` thread, which then runs its whole teardown (the save-on-stop sidecar write among it)
/// with nobody waiting. So a test that panics before its own `shutdown_and_join` unwinds past the
/// core, its `crate::scratch::Scratch` guard removes the state directory, and the still-running
/// teardown re-creates it through `write_json_atomic`'s `create_dir_all`: a directory nothing
/// removes, left on the failure path only. This guard's `Drop` makes the same `shutdown_and_join`
/// call the test would have made, so the teardown has finished before the next local drops.
///
/// - DECLARE IT AFTER the `Scratch` the core writes into. Locals drop in reverse declaration order,
///   so the core is joined first and the directory removed second. Declared before the `Scratch`,
///   it would join only once the directory was already gone, and close nothing.
/// - `Deref<Target = vike_core::CoreHandle>`, so `handle.bar_sender()`, `handle.is_alive()` and
///   `&handle` passed as a `&CoreHandle` read exactly as they did on the bare handle.
/// - [`Self::shutdown_and_join`] is the test's own explicit shutdown: the same call, the same
///   effect, and the `Drop` after it finds nothing left to join. A passing test runs what it ran
///   before.
/// - Not for a test whose subject is what DROPPING the handle does (the every-sender-dropped exit):
///   this guard's drop delivers `Command::Shutdown` first, which is a different exit path.
/// - A core that never answers `Command::Shutdown` makes a failing test wait here rather than
///   report: the same wait the test's own `shutdown_and_join` would have hit had it got that far.
pub(crate) struct CoreJoinGuard {
    /// `Some` for the guard's whole life; taken once, by whichever of [`Self::shutdown_and_join`]
    /// and `Drop` runs first.
    handle: Option<vike_core::CoreHandle>,
}

impl CoreJoinGuard {
    /// Own `handle` from here on: it is shut down and joined when the guard drops.
    pub(crate) fn new(handle: vike_core::CoreHandle) -> Self {
        Self { handle: Some(handle) }
    }

    /// `vike_core::CoreHandle::shutdown_and_join`, run now; the guard's `Drop` is then a no-op.
    pub(crate) fn shutdown_and_join(mut self) {
        if let Some(handle) = self.handle.take() {
            handle.shutdown_and_join();
        }
    }
}

impl std::ops::Deref for CoreJoinGuard {
    type Target = vike_core::CoreHandle;
    fn deref(&self) -> &vike_core::CoreHandle {
        // Only `shutdown_and_join(self)` and `Drop` take the handle, and both end the guard, so a
        // guard that can still be dereferenced still holds it.
        self.handle.as_ref().expect("a live CoreJoinGuard holds its handle")
    }
}

impl Drop for CoreJoinGuard {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            handle.shutdown_and_join();
        }
    }
}

/// Close `b` on the binance `symbol`/1m series through the handle's lossless bar lane.
pub(crate) fn close_binance_bar(handle: &vike_core::CoreHandle, symbol: &str, b: Bar) {
    handle
        .bar_sender()
        .close(BarUpdate {
            venue: vike_model::Venue::Binance,
            symbol: symbol.into(),
            interval: vike_marketdata::test_support::bar_interval("1m"),
            bar: b,
            sides: None,
            lane: vike_execution::SeriesLaneNo::NONE,
        })
        .unwrap();
}

/// Poll `handle`'s snapshot until `pred` holds and return it, or fail naming `what` after 10 s.
///
/// [`wait_for_snapshot`]'s shape over the HANDLE, for a test that reads the snapshot it waited for.
pub(crate) fn wait_for(
    handle: &vike_core::CoreHandle,
    what: &str,
    pred: impl Fn(&vike_execution::CoreSnapshot) -> bool,
) -> std::sync::Arc<vike_execution::CoreSnapshot> {
    wait_for_within(handle, Duration::from_secs(10), what, pred)
}

/// [`wait_for`] under the caller's own bound.
pub(crate) fn wait_for_within(
    handle: &vike_core::CoreHandle,
    within: Duration,
    what: &str,
    pred: impl Fn(&vike_execution::CoreSnapshot) -> bool,
) -> std::sync::Arc<vike_execution::CoreSnapshot> {
    let mut snap = handle.snapshot();
    poll_within(within, what, || {
        snap = handle.snapshot();
        pred(&snap)
    });
    snap
}

/// Poll the snapshot until `pred` holds, or fail after `secs`.
///
/// Fails by DEADLINE rather than hanging: a core that never reaches the state turns into an
/// assertion naming `what`, polled every 5 ms.
pub(crate) fn wait_for_snapshot(
    cell: &arc_swap::ArcSwap<vike_execution::CoreSnapshot>,
    secs: u64,
    what: &str,
    pred: impl Fn(&vike_execution::CoreSnapshot) -> bool,
) {
    poll_within(Duration::from_secs(secs), what, || pred(&cell.load_full()));
}

/// Wait for the core's next publish after this call, in place of a fixed sleep "for the core to get there".
///
/// A command marks the core dirty, so that publish comes at the latest at the end of the batch that takes it. The
/// core takes its lane in order and publishes only after a dirty batch and its boundary, so:
/// - a boundary has run by then;
/// - a test that sent ONE message before the call (a quote) reads that message's batch in the snapshot this returns:
///   the hooks it ran and what they placed or did not.
///
/// `Command::SetTradingState(Active)` on an active core changes nothing; a journaled core writes it as one more
/// `Command` record.
pub(crate) fn settle(
    handle: &vike_core::CoreHandle,
) -> std::sync::Arc<vike_execution::CoreSnapshot> {
    let before = handle.snapshot().sequence;
    handle.send_command(vike_execution::Command::SetTradingState(vike_model::TradingState::Active));
    wait_for(handle, "the core's next publish", |s| s.sequence > before)
}

/// This kit's ONE poll loop: ask `probe` every 5 ms until it holds, or fail naming `what` once
/// `within` has passed.
///
/// It is not `vike_log::poll::wait_until`: it predates this crate's vike-log dev edge (the capture door's), whose
/// note in `crates/vike-core/Cargo.toml` says what joins `runtime_latency`'s test graph.
pub(crate) fn poll_within(within: Duration, what: &str, mut probe: impl FnMut() -> bool) {
    let deadline = Instant::now() + within;
    while !probe() {
        assert!(Instant::now() < deadline, "timed out waiting for: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Whether the snapshot's recent-event ring holds the line `OrderDenied <order_client_id>` (no words: SPEC_NO_TEXT Q4)
/// and its typed twin carries `denial`'s code (a lane that names no figure, `RefusalExecutionRisk::Plain`).
pub(crate) fn denied_by(
    s: &vike_execution::CoreSnapshot,
    order_client_id: &str,
    denial: vike_model::RefusalOrderDenial,
) -> bool {
    let line = format!("OrderDenied {order_client_id}");
    s.recent_events.iter().any(|l| **l == *line)
        && twin_error(s, vike_model::events::EventKind::OrderDenied, order_client_id)
            == Some(denial.error_code())
}

/// The error the newest published twin of a `kind` event on `order_client_id` carries
/// (`vike_execution::CoreSnapshot::recent_notes`): `None` when no such twin was published, or it carries none.
pub(crate) fn twin_error(
    s: &vike_execution::CoreSnapshot,
    kind: vike_model::events::EventKind,
    order_client_id: &str,
) -> Option<vike_errors::ErrorCode> {
    let twins = s.recent_notes.as_ref()?;
    twins.notes.iter().rev().find_map(|n| match &n.line {
        vike_execution::RecentLine::Order { kind: k, order_client_id: id, error }
            if *k == kind && twins.sessions.render(*id) == order_client_id =>
        {
            Some(error.as_deref().map(vike_errors::KeptError::code))
        }
        _ => None,
    })?
}
