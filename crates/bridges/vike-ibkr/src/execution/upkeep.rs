//! The loop's upkeep turn: the stranded-fill sweep, the held cancels, the refusal of a submit the venue cannot take
//! now, the learning's settle, and the delivery of mapped events.

use super::commands::still_learning;
use super::inbound::{announce_link, fold_inbound};
use super::*;

/// One pass of the loop's periodic upkeep: a cancel held back for a commission asks the venue for it once its bound runs
/// out, the cancels whose commission is not coming go out (also with the stream dead: no commission can arrive then),
/// then the stranded-fill sweep. Takes the clock
/// and both bounds as parameters so a test drives it without waiting.
pub(super) fn sweep_tick(
    mapper: &mut EventMapper,
    transport: &mut dyn IbkrTransport,
    events: &EventSender,
    now_ms: i64,
    grace_ms: i64,
    cancel_wait_ms: i64,
) {
    // A cancel whose bound ran out with a fill still unjoined asks the venue for the commission ONCE before the commission is
    // booked unknown: the stranded-fill ladder's first ask falls at `PENDING_COMMISSION_GRACE_MS`, after this release.
    if mapper.ask_for_held_commissions(now_ms, cancel_wait_ms) {
        transport.request_executions();
    }
    // `CoreGone` = the host has exited = shutting down; nothing to deliver to.
    for event in mapper.release_held_cancels(now_ms, cancel_wait_ms) {
        let _ = events.blocking_send(event);
    }
    // IB's words for an accepted order whose status never said it ended: logged, the order left live.
    mapper.expire_refusals(now_ms, cancel_wait_ms);
    // ...and the modifies TWS never echoed (`execution::modify`): reported, not left in flight for ever.
    for event in mapper.sweep_modifies(now_ms, MODIFY_CONFIRM_WAIT_MS) {
        let _ = events.blocking_send(event);
    }
    sweep_stranded_fills(mapper, transport, now_ms, grace_ms);
}

/// One stranded-fill sweep pass: age `pending`, re-request the day's executions if anything is past
/// `grace_ms` with retry budget left, and escalate whatever has run out. Split out of the loop (and
/// taking `now_ms`/`grace_ms` as parameters rather than reading a clock) so it is directly
/// unit-testable — see this module's tests.
///
/// `now_ms` is an opaque MONOTONIC stamp; only differences of it are used.
pub(super) fn sweep_stranded_fills(
    mapper: &mut EventMapper,
    transport: &mut dyn IbkrTransport,
    now_ms: i64,
    grace_ms: i64,
) {
    // A dead stream ends the ladder. `request_executions` is answered THROUGH the pump, so once the
    // pump has exited the replay can never arrive — an ungated sweep would spend the whole finite
    // retry budget on writes nobody can answer, exhausting the one mechanism that could still have
    // recovered those fills on a rebuilt connection. The executions stay BUFFERED either way (nothing is
    // evicted here), so this forfeits nothing but the futile requests.
    if mapper.ids().stream_dead() {
        return;
    }
    // Not while the connection LEARNS the venue: the sweep's own executions request would end into the
    // learning's `SnapshotEnd` (`EventMapper::snapshot_ended` cannot tell the two requests apart) and close the
    // learning before ITS replay finished. The entries stay buffered and are swept once the learning is over.
    if still_learning(mapper) {
        return;
    }
    let sweep = mapper.sweep_pending(now_ms, grace_ms);
    if sweep.is_empty() {
        return; // the steady state
    }
    if !sweep.recover.is_empty() {
        tracing::warn!(
            exec_ids = ?sweep.recover,
            grace_ms,
            "ibkr: execution(s) buffered past the commission grace window — re-requesting the \
             day's executions so the fill can be emitted with the REAL commission"
        );
        // ONE account-wide request covers every id in `recover`.
        transport.request_executions();
    }
    for s in sweep.stranded {
        tracing::error!(
            exec_id = %s.exec_id,
            order_client_id = %s.order_client_id,
            order_id = s.order_id,
            symbol = %s.symbol,
            side = s.side,
            qty = s.shares,
            price = s.price,
            attempts = MAX_PENDING_RECOVERY_ATTEMPTS,
            "ibkr: FILL NOT EMITTED — no commissionReport for this execution and the venue replay \
             did not recover it, so position and realized PnL are SHORT by this fill. The \
             execution is still held: a late commissionReport will still emit it correctly."
        );
    }
}

/// Why a submit must be refused right now, or `None` when the venue can take it.
///
/// Three refusals, and they are NOT the same condition — which is the whole point of splitting
/// `IbkrInbound::StreamResync` into [`crate::transport::IbkrInbound::StreamResync`] and
/// [`crate::transport::IbkrInbound::StreamDead`]:
///
/// * **the stream is DEAD** — terminal, immediate, no wait. Nothing will re-establish it, so there
///   is nothing to wait for.
/// * **the gateway has no link to IBKR's servers** ([`IbkrTransport::server_link_broken`], [`RefusalIbkrOrder::NoServerLink`]) — refused at once, for as
///   long as it says so. Below the watchdog's `LOST_AFTER` (5 minutes; a nightly window measured 94 s) nothing else stops
///   an order, and written to such a gateway it waits there: the stuck-order ladder ends it at 60 s, and if the gateway
///   sends it at the `1102` the venue holds an order the engine calls dead, its accept dropped. A refused
///   order has not reached anything, so this is safe on a `live` account too.
/// * **the handshake has not landed yet** — transient, so this drains inbound for up to
///   [`READINESS_WAIT`] (folding normally, so nothing is dropped on the floor) before deciding.
///   Folding is what makes the wait productive: the very inbounds it is waiting for are the ones it
///   is draining. They go through [`deliver`] like every other inbound, so a stream that dies INSIDE
///   the wait is disclosed to the host like one that dies in the loop.
///
/// This is the caller `crates/bridges/vike-ibkr/src/execution/registry.rs`'s `is_connected` was written
/// for and did not have. It shipped `#[allow(dead_code)]` under a comment promising a "Task 10"
/// caller, while `crates/bridges/vike-ibkr/tests/ibkr_smokes/ibkr_smoke.rs`'s module doc asked a human to
/// confirm against a real Gateway that "the bridge does not accept `submit` before the Gateway has
/// signalled account readiness" — a gate that did not exist, so that item could only ever be
/// confirmed by mistake.
pub(super) fn submit_refusal(
    mapper: &mut EventMapper,
    transport: &mut dyn IbkrTransport,
    events: &EventSender,
) -> Option<RefusalIbkrOrder> {
    if let Some(reason) = mapper.ids().stream_death_reason() {
        return Some(RefusalIbkrOrder::StreamDead { words: reason.to_string() });
    }
    if transport.server_link_broken() {
        return Some(RefusalIbkrOrder::NoServerLink);
    }
    if mapper.ids().is_connected() {
        return None;
    }
    let deadline = Instant::now() + READINESS_WAIT;
    while Instant::now() < deadline {
        if let Some(inbound) = transport.next_recv(Duration::from_millis(20)) {
            deliver(mapper, transport, events, inbound);
        }
        if let Some(reason) = mapper.ids().stream_death_reason() {
            return Some(RefusalIbkrOrder::StreamDiedInHandshake { words: reason.to_string() });
        }
        if mapper.ids().is_connected() {
            return None;
        }
    }
    Some(RefusalIbkrOrder::HandshakeIncomplete { wait_s: READINESS_WAIT.as_secs() })
}

/// While the connection is still LEARNING the venue, fold inbound for at most `within` or until it has
/// finished (or the stream died), so a command that depends on what it learns sees it. Everything folded
/// goes through [`deliver`]. Waits for nothing once the learning is over (or was never started). Once it is over,
/// what was [`Deferred`] during it is retried HERE, before the command that waited: those arrived first.
///
/// ⚠ A connection that has not begun learning may only not have FOLDED its start yet: the socket queues its connect
/// (`socket_connect_seed`: the next valid id, the account, `Connected`) before the loop runs, and the loop folds one
/// inbound a turn. So the inbound already queued is folded first, without waiting; read as "never started", a command
/// in that window found the order unknown (a cancel of a restored order right after a restart was answered with the
/// advisory and dropped) or placed a submit before the venue's open orders were known.
pub(super) fn settle_learning(
    mapper: &mut EventMapper,
    transport: &mut dyn IbkrTransport,
    events: &EventSender,
    within: Duration,
    deferred: &mut Vec<Deferred>,
    retry_left: bool,
) {
    while mapper.learning() == Learning::Idle && !mapper.ids().stream_dead() {
        let Some(inbound) = transport.next_recv(Duration::ZERO) else { break };
        deliver(mapper, transport, events, inbound);
    }
    let learning =
        |m: &EventMapper| matches!(m.learning(), Learning::OpenOrders | Learning::Executions);
    let deadline = Instant::now() + within;
    while learning(mapper) && !mapper.ids().stream_dead() && Instant::now() < deadline {
        if let Some(inbound) = transport.next_recv(Duration::from_millis(20)) {
            deliver(mapper, transport, events, inbound);
        }
    }
    retry_deferred(mapper, transport, events, deferred, retry_left);
}

/// Fold one inbound and send what it produced. The ONE door every inbound takes (the loop's own drain
/// and the submit gate's readiness wait both use it), so the link transitions are disclosed from one
/// place: the fold that turns the stream dead tells the lane (`up: false`), once, and the fold that
/// finishes LEARNING the venue tells it the link is up (`up: true`), once.
pub(super) fn deliver(
    mapper: &mut EventMapper,
    transport: &mut dyn IbkrTransport,
    events: &EventSender,
    inbound: IbkrInbound,
) {
    let was_dead = mapper.ids().stream_dead();
    let was_done = mapper.learning() == Learning::Done;
    for event in fold_inbound(mapper, transport, inbound) {
        // `CoreGone` = the host has exited = shutting down; nothing to deliver to.
        let _ = events.blocking_send(event);
    }
    if !was_dead && mapper.ids().stream_dead() {
        announce_link(events, false);
        if let Some(key) = history_key(events) {
            let why = mapper.ids().stream_death_reason().map(ToString::to_string);
            vike_bridge_core::link_history::closed(
                key,
                why.as_deref().unwrap_or("the stream died"),
            );
        }
    }
    if !was_done && mapper.learning() == Learning::Done && !mapper.ids().stream_dead() {
        announce_link(events, true);
        if let Some(key) = history_key(events) {
            vike_bridge_core::link_history::opened(key);
        }
    }
}
