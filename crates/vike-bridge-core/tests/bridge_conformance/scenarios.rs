//! The seven scenarios, each returning `Ok` / `Err(reason)` so the matrix records a per-cell outcome.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use vike_bridge_core::exec_actor::ExecutionClientActor;
use vike_bridge_core::exec_actor::submit_fence::{SubmitFence, VenueRestOrderSubmitFence};
use vike_bridge_core::resolve_ambiguous_submit;
use vike_bridge_core::rest::VenueRest;
// The shared scripted user-data stream double (`test-support`). Spelled `as Scripted`, the
// shorthand the sibling user-data suites use: `scripted` ALSO defines a distinct `WebsocketSessionMarketStreamScript`
// (the market/depth double), so aliasing to that name would give one type the other's spelling.
use vike_bridge_core::scripted::WebsocketSessionUserStreamScript as Scripted;
use vike_bridge_core::transport::VenueApiError;
use vike_bridge_core::websocket_session::user::{
    WebsocketSessionUserError, WebsocketSessionUserMessage, WebsocketSessionUserOpenOutcome,
    run_user,
};
use vike_execution::testing::RecordingClient;
use vike_execution::{
    Account, BalanceMode, Engine, EventBusOutbox, EventHandler, EventSender, ExecutionClient,
    Ingest, event_channel,
};
use vike_model::events::{Event, FillEvent, OrderAccepted, OrderCancelRejected, OrderSubmitted};
use vike_model::test_support::{key, table};
use vike_model::{OrderRequest, OrderStatus, RiskLimits};
use vike_risk::RiskGate;
use vike_venues::reconnect::ReconnectBackoff;

use super::fake_private_websocket::FakePrivateWebsocket;
use super::{
    AccountLane, ConformanceBridge, ContractOrder, ExecutionKind, FencedPump, FillShape,
    OwnCancelRow, SubmitFenceRow, submitted,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Scenario {
    Lifecycle,
    TransportDeath,
    CancelAfterClose,
    ReconnectMidOrder,
    PositionFold,
    SubmitFence,
    OwnCancelPlain,
}

impl Scenario {
    pub(super) const ALL: [Scenario; 7] = [
        Scenario::Lifecycle,
        Scenario::TransportDeath,
        Scenario::CancelAfterClose,
        Scenario::ReconnectMidOrder,
        Scenario::PositionFold,
        Scenario::SubmitFence,
        Scenario::OwnCancelPlain,
    ];
    pub(super) fn label(self) -> &'static str {
        match self {
            Scenario::Lifecycle => "lifecycle",
            Scenario::TransportDeath => "transport-death",
            Scenario::CancelAfterClose => "cancel-after-close",
            Scenario::ReconnectMidOrder => "reconnect-mid-order",
            Scenario::PositionFold => "position-fold",
            Scenario::SubmitFence => "submit-fence",
            Scenario::OwnCancelPlain => "own-cancel-plain",
        }
    }
}

/// A per-check assertion that records the failure reason rather than unwinding, so the coverage
/// matrix can show which cell failed and why. Uses an `if/else` guard (not `if !cond`) so a float
/// comparison inside `$cond` never trips `clippy::neg_cmp_op_on_partial_ord`.
macro_rules! check {
    ($cond:expr, $($arg:tt)*) => {
        if $cond {
        } else {
            return Err(format!($($arg)*));
        }
    };
}

pub(super) fn run_cell(bridge: &dyn ConformanceBridge, scenario: Scenario) -> Result<(), String> {
    match scenario {
        Scenario::Lifecycle => scenario_lifecycle(bridge),
        Scenario::TransportDeath => scenario_transport_death(bridge),
        Scenario::CancelAfterClose => scenario_cancel_after_close(bridge),
        Scenario::ReconnectMidOrder => scenario_reconnect(bridge),
        Scenario::PositionFold => scenario_position_fold(bridge),
        Scenario::SubmitFence => scenario_submit_fence(bridge),
        Scenario::OwnCancelPlain => scenario_own_cancel_plain(bridge),
    }
}

/// (1) submit → accept → fill reaches exactly one terminal (`Filled`) with `filled_qty == 1.0`.
/// A [`FillShape::Cumulative`] venue fills in two pieces (partial 0.4 → `PartiallyFilled`, then
/// 0.6 → `Filled`); a [`FillShape::Whole`] venue reports the full 1.0 in ONE execution (its mapper
/// has no partial state) → straight to `Filled`. The submit/accept setup and the terminal asserts
/// are shared; only the fill leg branches.
fn scenario_lifecycle(b: &dyn ConformanceBridge) -> Result<(), String> {
    let order_client_id = "life-1";
    let mut order = ContractOrder::new(b.order(order_client_id));

    order.fold(&submitted(order_client_id)); // Rust-side half of the emitter split
    check!(
        order.status() == OrderStatus::Submitted,
        "after submit expected Submitted, got {:?}",
        order.status()
    );

    let accepted = b.decode(&b.frame_accepted(order_client_id, "v-1"));
    check!(
        accepted.iter().any(|e| matches!(e, Event::OrderAccepted(_))),
        "accept frame did not decode to OrderAccepted: {accepted:?}"
    );
    for e in &accepted {
        order.fold(e);
    }
    check!(
        order.status() == OrderStatus::Accepted,
        "after accept expected Accepted, got {:?}",
        order.status()
    );

    match b.fill_shape() {
        FillShape::Cumulative => {
            // partial fill 0.4 of 1.0 → PartiallyFilled
            for e in &b.decode(&b.frame_fill(order_client_id, "t1", 0.4, 0.4, 1.0, 50_000.0, false))
            {
                order.fold(e);
            }
            check!(
                order.status() == OrderStatus::PartiallyFilled,
                "after partial expected PartiallyFilled, got {:?}",
                order.status()
            );
            // remaining 0.6 completes the order
            let full =
                b.decode(&b.frame_fill(order_client_id, "t2", 0.6, 1.0, 1.0, 50_000.0, true));
            check!(
                full.iter().any(|e| matches!(e, Event::OrderFilled(_))),
                "full-fill frame did not decode to OrderFilled: {full:?}"
            );
            for e in &full {
                order.fold(e);
            }
        }
        FillShape::Whole => {
            // ONE execution reports the whole 1.0 → Filled (no intermediate partial state exists).
            let full =
                b.decode(&b.frame_fill(order_client_id, "t1", 1.0, 1.0, 1.0, 50_000.0, true));
            check!(
                full.iter().any(|e| matches!(e, Event::OrderFilled(_))),
                "whole-fill frame did not decode to OrderFilled: {full:?}"
            );
            for e in &full {
                order.fold(e);
            }
        }
    }

    check!(
        order.status() == OrderStatus::Filled,
        "expected terminal Filled, got {:?}",
        order.status()
    );
    check!(
        order.terminals_applied == 1,
        "expected exactly ONE terminal, got {}",
        order.terminals_applied
    );
    check!(order.dropped_terminal_on_live == 0, "a terminal was lost on a live order");
    check!((order.filled_qty() - 1.0).abs() < 1e-9, "filled_qty {} != 1.0", order.filled_qty());
    Ok(())
}

/// (2) A dead venue path still synthesizes a terminal — no order silently vanishes. Exercised via
/// the EXACT shared seam each venue's `ExecutionClient` uses at submit.
fn scenario_transport_death(b: &dyn ConformanceBridge) -> Result<(), String> {
    let order_client_id = "dead-1";
    match b.execution_kind() {
        ExecutionKind::CommandActor => {
            // The shared ExecutionClientActor — bybit's and okx's starts hand it out as their client, so
            // `submit` is this one. A dead venue thread
            // (login failure / panic) means the command channel is closed; submit MUST synthesize a
            // terminal OrderRejected rather than let the intent vanish.
            let (events, mut rx) = event_channel(16);
            let mut client = dead_execution_actor(events);
            client.submit(&b.order(order_client_id), &table()).expect("a key of the table");

            let event = recv_ingest_event(&mut rx)?;
            match &event {
                Event::OrderRejected(r) => {
                    check!(
                        r.order_client_id == key(order_client_id),
                        "reject order client id mismatch: {:?}",
                        r.order_client_id
                    );
                    check!(r.error.is_some(), "synthesized reject must carry its error");
                }
                other => {
                    return Err(format!(
                        "dead ExecutionClientActor must synthesize OrderRejected, got {other:?}"
                    ));
                }
            }
            // Folds to a terminal in the real FSM — no vanish.
            let mut order = ContractOrder::new(b.order(order_client_id));
            order.fold(&event);
            check!(
                order.status() == OrderStatus::Rejected,
                "expected Rejected, got {:?}",
                order.status()
            );
            check!(
                order.terminals_applied == 1,
                "expected exactly ONE terminal, got {}",
                order.terminals_applied
            );
        }
        ExecutionKind::RestPoll => {
            // The shared post-timeout resolver every REST-poll venue (binance/deribit) reaches for
            // after an E_TIMEOUT_AMBIGUOUS submit, and the verdict its ladder's confirm reaches for:
            //   confirmed absent with evidence → a TRUE terminal OrderRejected (never a silent vanish);
            //   absent on one read, inconclusive re-query → NOTHING (never a FALSE terminal that would
            //     strand a position the venue actually opened, and never an accept that takes the order
            //     out of the stuck-order ladder, which ends it).
            let absent = vike_bridge_core::rest::venue_confirms_absent(key(order_client_id), 1);
            match &absent {
                Event::OrderRejected(r) => {
                    check!(
                        r.order_client_id == key(order_client_id),
                        "reject order client id mismatch: {:?}",
                        r.order_client_id
                    )
                }
                other => {
                    return Err(format!(
                        "a confirmed-absent order must resolve to OrderRejected, got {other:?}"
                    ));
                }
            }
            let not_listed = resolve_ambiguous_submit(key(order_client_id), 1, Ok(None));
            check!(
                not_listed.is_none(),
                "one read of absent after the POST must say nothing, got {not_listed:?}"
            );
            let mut order = ContractOrder::new(b.order(order_client_id));
            order.fold(&absent);
            check!(
                order.status() == OrderStatus::Rejected,
                "expected Rejected, got {:?}",
                order.status()
            );
            check!(
                order.terminals_applied == 1,
                "expected exactly ONE terminal, got {}",
                order.terminals_applied
            );

            let inconclusive = resolve_ambiguous_submit(
                key(order_client_id),
                1,
                Err(VenueApiError { code: 0, msg: "boom".into(), http_status: None }),
            );
            check!(
                inconclusive.is_none(),
                "inconclusive re-query must say nothing: no false terminal and no accept, got {inconclusive:?}"
            );
        }
    }
    Ok(())
}

/// (3) A cancel arriving after the order already closed must be handled without corrupting the
/// single terminal — both a late venue `OrderCanceled` replay AND a late `OrderCancelRejected`.
fn scenario_cancel_after_close(b: &dyn ConformanceBridge) -> Result<(), String> {
    let order_client_id = "cac-1";
    let mut order = ContractOrder::new(b.order(order_client_id));

    // Drive to a terminal Filled first.
    order.fold(&submitted(order_client_id));
    for e in &b.decode(&b.frame_accepted(order_client_id, "v-1")) {
        order.fold(e);
    }
    for e in &b.decode(&b.frame_fill(order_client_id, "t1", 1.0, 1.0, 1.0, 50_000.0, true)) {
        order.fold(e);
    }
    check!(
        order.status() == OrderStatus::Filled,
        "setup: expected Filled, got {:?}",
        order.status()
    );
    check!(
        order.terminals_applied == 1,
        "setup: expected one terminal, got {}",
        order.terminals_applied
    );

    // (i) A late venue OrderCanceled replay (a cancel/close race). The FSM rejects Canceled-from-
    // Filled; it is dropped as a benign out-of-order artifact — NOT a lost terminal (status is
    // already terminal) — and the order stays Filled with exactly one terminal.
    let canceled = b.decode(&b.frame_canceled(order_client_id));
    check!(
        canceled.iter().any(|e| matches!(e, Event::OrderCanceled(_))),
        "cancel frame did not decode to OrderCanceled: {canceled:?}"
    );
    for e in &canceled {
        order.fold(e);
    }
    check!(
        order.status() == OrderStatus::Filled,
        "after late cancel expected still Filled, got {:?}",
        order.status()
    );
    check!(
        order.terminals_applied == 1,
        "late cancel added a second terminal: {}",
        order.terminals_applied
    );
    check!(order.dropped_terminal_on_live == 0, "late cancel wrongly counted as a lost terminal");

    // (ii) A late OrderCancelRejected advisory (the shared cancel path's failure event) after close
    // is likewise dropped — a non-terminal advisory on a terminal order — leaving state intact.
    order.fold(&Event::OrderCancelRejected(OrderCancelRejected {
        order_client_id: key(order_client_id),
        timestamp: 1,
        error: None,
    }));
    check!(
        order.status() == OrderStatus::Filled,
        "after late cancel-reject expected still Filled, got {:?}",
        order.status()
    );
    check!(
        order.terminals_applied == 1,
        "cancel-reject disturbed the single terminal: {}",
        order.terminals_applied
    );
    Ok(())
}

/// Whether every event of `answer` that ends `order_client_id` by a cancel states a PLAIN cause
/// (`CancelCause::is_plain_cancel_answer`), and at least one does.
pub(super) fn answered_plain(answer: &[Event], order_client_id: &str) -> Result<(), String> {
    let mut ends = 0;
    for event in answer {
        if let Event::OrderCanceled(canceled) = event {
            check!(
                canceled.order_client_id == key(order_client_id),
                "the answer ends another order: {canceled:?}"
            );
            check!(
                canceled.cause.is_plain_cancel_answer(),
                "our own cancel is answered {:?}: not a plain answer, so the cause the cancel was sent \
                 for is never written over it",
                canceled.cause
            );
            ends += 1;
        }
    }
    check!(ends > 0, "the answer decodes to no OrderCanceled: {answer:?}");
    Ok(())
}

/// (7) The venue's answer to a cancel WE sent is PLAIN: the precondition of the one stamp downstream. A venue
/// cannot echo why the core cancelled (an OCO sibling, an OUO leg, a rebalance), so the gatewayhub's lease writes that
/// cause over the answer, and only over a plain one (`user`, `acked`, `venue`): a real reason stays. A mapper that
/// read our own cancel as anything else would leave the order's strategy hearing the venue's word. The shared REST
/// answer (`exec_actor::cancel_event`) is held by the row's test; this cell holds the venue's own frames.
fn scenario_own_cancel_plain(b: &dyn ConformanceBridge) -> Result<(), String> {
    let order_client_id = "own-cancel-1";
    match b.own_cancel(order_client_id) {
        OwnCancelRow::Answers(frames) => {
            check!(!frames.is_empty(), "no answer frame: a venue that has none says why");
            for frame in &frames {
                answered_plain(&b.decode(frame), order_client_id)?;
            }
        }
        // The declaration must be TRUE: a mapper that starts answering plain reddens until the row is reclassified.
        OwnCancelRow::Deferred(why) => {
            check!(!why.trim().is_empty(), "a deferred row carries its reason");
            let confirmation = b.decode(&b.frame_canceled(order_client_id));
            check!(
                answered_plain(&confirmation, order_client_id).is_err(),
                "deferred, yet its cancel confirmation is answered plain: cover it ({confirmation:?})"
            );
        }
    }
    Ok(())
}

/// (4) A mid-order reconnect (through the REAL shared pump) that replays the mid-order state must
/// not duplicate/lose the terminal or double-count a fill.
///
/// [`FillShape::Cumulative`]: session 1 delivers accept + partial(t1) then drops; session 2 REPLAYS
/// accept + partial(t1) (as a resync would) then delivers the full fill(t2) — proving the replayed
/// partial is deduped by `trade_id` (no double-count) and exactly one terminal survives.
/// [`FillShape::Whole`]: a whole-fill venue's terminal fill inherently ENDS the pump (it sets
/// `stop`), so it can never be replayed across a reconnect — the mid-order state is the resting
/// ACCEPTED order. Session 1 delivers accept then drops; session 2 replays accept (the FSM folds the
/// second accept as a benign idempotent drop, not a lost terminal) then delivers the whole fill. It
/// proves the reconnect neither duplicates nor loses the eventual terminal; the fill-dedup guarantee
/// is the Cumulative variant's to make.
fn scenario_reconnect(b: &dyn ConformanceBridge) -> Result<(), String> {
    let order_client_id = "recon-1";
    let mut order = ContractOrder::new(b.order(order_client_id));
    order.fold(&submitted(order_client_id)); // Rust-side submit before the venue stream opens

    let accept = || {
        Ok(WebsocketSessionUserMessage::Text(b.frame_accepted(order_client_id, "v-1").to_string()))
    };
    let (s1, s2) = match b.fill_shape() {
        FillShape::Cumulative => {
            let partial = || {
                Ok(WebsocketSessionUserMessage::Text(
                    b.frame_fill(order_client_id, "t1", 0.4, 0.4, 1.0, 50_000.0, false).to_string(),
                ))
            };
            let s1 = Scripted::new(vec![
                accept(),
                partial(),
                Err(WebsocketSessionUserError::Closed("mid-order drop".into())),
            ]);
            let s2 = Scripted::new(vec![
                accept(),  // replayed accept
                partial(), // replayed partial — must be deduped, not double-counted
                Ok(WebsocketSessionUserMessage::Text(
                    b.frame_fill(order_client_id, "t2", 0.6, 1.0, 1.0, 50_000.0, true).to_string(),
                )),
            ]);
            (s1, s2)
        }
        FillShape::Whole => {
            // No partial exists to replay: the drop lands after the resting accept, and the whole
            // fill arrives only after the reconnect (it would otherwise stop the pump before it).
            let s1 = Scripted::new(vec![
                accept(),
                Err(WebsocketSessionUserError::Closed("mid-order drop".into())),
            ]);
            let s2 = Scripted::new(vec![
                accept(), // replayed accept — benign idempotent drop in the FSM
                Ok(WebsocketSessionUserMessage::Text(
                    b.frame_fill(order_client_id, "t1", 1.0, 1.0, 1.0, 50_000.0, true).to_string(),
                )),
            ]);
            (s1, s2)
        }
    };
    let mut sessions = vec![s2, s1]; // popped from the end → session 1 opens first
    let mut reconnects = 0usize;

    let stop = AtomicBool::new(false);
    let result = run_user(
        || match sessions.pop() {
            Some(s) => WebsocketSessionUserOpenOutcome::Ready(s),
            None => WebsocketSessionUserOpenOutcome::Stopped,
        },
        |frame| b.decode(frame),
        |event| {
            let terminal = matches!(event, Event::OrderFilled(_));
            order.fold(&event);
            if terminal {
                stop.store(true, Ordering::Relaxed); // full fill folded — end the pump cleanly
            }
            true
        },
        &stop,
        Duration::from_millis(1),
        ReconnectBackoff::new(Duration::from_secs(1), Duration::from_millis(2)), // tiny backoff so the reconnect sleep is fast
        None,
        || reconnects += 1,
        None, // no silent-stall watchdog
        None,
    );

    check!(result.is_ok(), "pump ended with an auth error: {result:?}");
    check!(reconnects == 1, "expected exactly ONE reconnect, got {reconnects}");
    check!(
        order.status() == OrderStatus::Filled,
        "expected terminal Filled, got {:?}",
        order.status()
    );
    check!(
        order.terminals_applied == 1,
        "reconnect produced {} terminals (want exactly 1)",
        order.terminals_applied
    );
    check!(order.dropped_terminal_on_live == 0, "reconnect lost a terminal");
    check!(
        (order.filled_qty() - 1.0).abs() < 1e-9,
        "reconnect miscounted the fill (a replay was double-counted): filled_qty {} != 1.0",
        order.filled_qty()
    );
    Ok(())
}

/// (5) The MONEY side of the Lifecycle frames. The same submit → accept → fill(s) sequence, folded
/// through a REAL `Engine` started on the symbol the venue's own order names (its `symbol`
/// IS the production start's spelling — see [`ConformanceBridge::order`]). For a
/// [`AccountLane::FillFrames`] venue every bare `Event::Fill` the frames decode to must fold, so the
/// engine's net position on that symbol equals their signed sum; for a [`AccountLane::Separate`]
/// venue the frames must decode to NO bare fill and the position must stay flat.
///
/// This is the row that sees a LABEL mismatch: the engine folds a fill only when its `symbol` is
/// the started string (`vike_execution::Engine::accepts_symbol`), while rows 1-4 fold the FSM by
/// order client id and so stay green when every fill is dropped.
fn scenario_position_fold(b: &dyn ConformanceBridge) -> Result<(), String> {
    let order_client_id = "pos-1";
    let order_key = key(order_client_id);
    let order = b.order(order_client_id);
    let engine_symbol = order.symbol;
    let venue =
        vike_model::Venue::from_word(b.venue()).ok_or("the bridge names no roster venue")?;
    let mut engine = Engine::new(
        Account::new(1.0, venue, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        RecordingClient::default(),
        venue,
        &engine_symbol,
    );
    // The process's test table, the one the bridge's mapper reads ids in.
    engine.share_sessions(table());
    let mut outbox = EventBusOutbox::default();
    engine.submit_order(&order, 1, &mut outbox);
    check!(engine.registry.contains_key(&order_key), "the RiskGate refused the scenario order");

    let mut stream = vec![submitted(order_client_id)];
    stream.extend(b.decode(&b.frame_accepted(order_client_id, "v-1")));
    match b.fill_shape() {
        FillShape::Cumulative => {
            stream.extend(b.decode(&b.frame_fill(
                order_client_id,
                "t1",
                0.4,
                0.4,
                1.0,
                50_000.0,
                false,
            )));
            stream.extend(b.decode(&b.frame_fill(
                order_client_id,
                "t2",
                0.6,
                1.0,
                1.0,
                50_000.0,
                true,
            )));
        }
        FillShape::Whole => {
            stream.extend(b.decode(&b.frame_fill(
                order_client_id,
                "t1",
                1.0,
                1.0,
                1.0,
                50_000.0,
                true,
            )));
        }
    }
    for event in &stream {
        engine.on_event(event, &mut outbox);
    }

    let bare: Vec<&FillEvent> = stream
        .iter()
        .filter_map(|e| match e {
            Event::Fill(f) => Some(f),
            _ => None,
        })
        .collect();
    let held: f64 = engine
        .local_view()
        .positions
        .iter()
        .filter(|((symbol, _), _)| *symbol == engine_symbol)
        .map(|(_, qty)| *qty)
        .sum();
    match b.account_lane() {
        AccountLane::FillFrames => {
            check!(
                !bare.is_empty(),
                "the fill frames decoded to no bare Fill — if this venue books positions on another \
                 lane, declare AccountLane::Separate with the reason"
            );
            let want: f64 = bare.iter().map(|f| f64::from(f.side) * f.last_qty).sum();
            let fill_labels: Vec<&str> = bare.iter().map(|f| f.symbol.as_str()).collect();
            check!(
                want.abs() > 1e-9,
                "the bare fills net to zero, so the check cannot fail: {fill_labels:?}"
            );
            check!(
                (held - want).abs() < 1e-9,
                "the engine mounted on {engine_symbol:?} holds {held} after bare fills labelled \
                 {fill_labels:?} netting {want} (order {:?}) — a fill was DROPPED from the position \
                 bookkeeping",
                engine.registry.get(&order_key).map(|mo| mo.status)
            );
        }
        AccountLane::Separate(lane) => {
            check!(
                bare.is_empty(),
                "declared AccountLane::Separate({lane:?}) but the lifecycle frames decoded {} bare \
                 fill(s) — reclassify the venue",
                bare.len()
            );
            check!(held.abs() < 1e-9, "no bare fill was decoded, yet the position moved to {held}");
        }
    }
    Ok(())
}

// ===================================================================================================
// Shared test scaffolding.
// ===================================================================================================

/// Spawn an `ExecutionClientActor` whose venue loop returns at once (a refused login), and join its thread
/// (`detach`) so the command receiver is provably gone — so the subsequent `submit` deterministically lands on a
/// closed channel. Mirrors `exec_actor_dead_thread.rs`.
fn dead_execution_actor(events: EventSender) -> ExecutionClientActor {
    let mut actor = ExecutionClientActor::spawn("dead-venue", events, |_commands| {});
    actor.detach();
    actor
}

/// Block (bounded) for the next `Event` on the ingest lane. Uses a private current-thread runtime so
/// the harness needs no `#[tokio::test]`; mirrors the model tests' `recv_event`.
fn recv_ingest_event(rx: &mut tokio::sync::mpsc::Receiver<Ingest>) -> Result<Event, String> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .map_err(|e| format!("runtime build: {e}"))?;
    let ingest = rt
        .block_on(async { tokio::time::timeout(Duration::from_secs(10), rx.recv()).await })
        .map_err(|_| "timed out waiting for an ingest event".to_string())?
        .ok_or_else(|| "ingest channel closed with no event".to_string())?;
    match ingest {
        Ingest::Event(event) => Ok(event),
        other => Err(format!("expected a venue event, got {other:?}")),
    }
}

// ---- (6) SubmitFence: a fill pushed before the submit's answer ----------------------------------

/// (6) A `Fenced` bridge (see [`SubmitFenceRow`]): the venue pushes the order's FULL fill on its
/// private stream BEFORE it answers the order's submit. The lane must still carry
/// `OrderSubmitted, OrderAccepted, Fill, OrderFilled` and the order must fold to exactly one `Filled`
/// with no terminal lost. Run once with the bridge's REAL mapper in process, and again through the
/// bridge's REAL user-data pump against a fake socket when it hands the pump over. An `Unfenced`
/// bridge has nothing to run: its reason is the claim, printed by the matrix.
fn scenario_submit_fence(b: &dyn ConformanceBridge) -> Result<(), String> {
    let pump = match b.submit_fence() {
        SubmitFenceRow::Unfenced(why) => {
            check!(!why.trim().is_empty(), "an unfenced bridge carries its reason");
            return Ok(());
        }
        SubmitFenceRow::Fenced { pump } => pump,
    };
    fence_leg(b, None)?;
    if let Some(pump) = pump {
        fence_leg(b, Some(&pump))?;
    }
    silent_leg(b)
}

/// The order got no answer (its POST and the re-query failed, so its submit returned `OrderSubmitted` alone) and the
/// venue's fill arrives anyway: through the bridge's REAL mapper it must end the order `Filled`, with no terminal dropped.
/// The table has no `Submitted -> Filled` edge, so this needs the accept the fill implies, on every fenced venue.
fn silent_leg(b: &dyn ConformanceBridge) -> Result<(), String> {
    let order_client_id = "silent-order-client-id-1";
    let (events, mut rx) = event_channel(64);
    let fence = SubmitFence::new(events);
    fence.submit(key(order_client_id), || vec![submitted(order_client_id)]);
    let frame = b.frame_fill(order_client_id, "t-silent-1", 1.0, 1.0, 1.0, 50_000.0, true);
    for event in b.decode(&frame) {
        fence.deliver(event);
    }
    let mut order = ContractOrder::new(b.order(order_client_id));
    while let Ok(ingest) = rx.try_recv() {
        if let Some(event) = ingest.into_venue_event() {
            order.fold(&event);
        }
    }
    check!(
        order.status() == OrderStatus::Filled,
        "[silent] a filled order with no answer folded to {:?}, not Filled",
        order.status()
    );
    check!(
        order.dropped_terminal_on_live == 0,
        "[silent] a terminal was dropped on a live order {} time(s)",
        order.dropped_terminal_on_live
    );
    Ok(())
}

/// The venue as the race needs it: `submit_order` runs `push` (the stream delivering the fill) and
/// only then answers `[OrderSubmitted, OrderAccepted]`, as the REST client of a bridge does.
struct FillFirst<'a> {
    push: &'a (dyn Fn() + Sync),
}

impl VenueRest for FillFirst<'_> {
    fn submit_order(
        &self,
        request: &OrderRequest,
        _: &vike_model::orders::client_id::OrderSessions,
    ) -> Vec<Event> {
        (self.push)();
        let order_client_id = request.order_client_id;
        vec![
            Event::OrderSubmitted(OrderSubmitted { order_client_id, timestamp: 1 }),
            Event::OrderAccepted(OrderAccepted {
                order_client_id,
                venue_order_id: Some("v-fence".to_string().into()),
                timestamp: 1,
            }),
        ]
    }
    fn cancel_order_typed(
        &self,
        _: vike_model::orders::client_id::OrderIdKey,
        _: &vike_model::orders::client_id::OrderSessions,
    ) -> Result<vike_bridge_core::rest::OrderCancelAck, vike_bridge_core::refusals::VenueFailure>
    {
        Ok(vike_bridge_core::rest::OrderCancelAck::Canceled)
    }
}

/// One run of the SubmitFence scenario: the fill reaches the fence through `pump` (the bridge's real
/// pump on a fake socket) or, with `None`, by the bridge's mapper decoding the same frame in process.
fn fence_leg(b: &dyn ConformanceBridge, pump: Option<&FencedPump>) -> Result<(), String> {
    let leg = if pump.is_some() { "real pump" } else { "in process" };
    // OUR shape (`vike_model::is_valid_crypto_order_client_id`): a spot fill of an id this workspace never mints is a
    // hand trade and carries no id (the spot rule, decision 0276), so it would pass the fence unheld.
    let order_client_id = "fencecoid1";
    let order_key = key(order_client_id);
    let (events, mut rx) = event_channel(64);
    let fence = Arc::new(SubmitFence::new(events.clone()));
    let frame = b.frame_fill(order_client_id, "t-fence-1", 1.0, 1.0, 1.0, 50_000.0, true);
    let streamed = b.decode(&frame);
    check!(
        streamed.iter().any(|e| matches!(e, Event::OrderFilled(_))),
        "[{leg}] the full-fill frame did not decode to OrderFilled: {streamed:?}"
    );

    // The bridge's pump, where it is handed over: dialled against the fake socket and subscribed
    // BEFORE the order is submitted, so the pushed frame can only reach it through its own sink.
    let fake = pump.map(|p| FakePrivateWebsocket::spawn(p.handshake_replies));
    let stop = match (pump, &fake) {
        (Some(p), Some(fake)) => {
            let stop = (p.spawn)(fake.url(), events.clone(), Arc::clone(&fence));
            if let Err(why) = fake.wait_ready() {
                stop();
                return Err(format!("[{leg}] {why}"));
            }
            Some(stop)
        }
        _ => None,
    };

    // The stream's part: the fill reaches the fence and waits there, while the submit is open. For
    // the real pump that is observed (the fence has parked the fill), not slept for; a pump that
    // bypasses the fence parks nothing, and the wait ends at its bound instead.
    let push = || match &fake {
        Some(fake) => {
            fake.push(&frame.to_string());
            let deadline = Instant::now() + Duration::from_secs(3);
            while fence.parked(order_key) < streamed.len() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        None => {
            for event in streamed.iter().cloned() {
                fence.deliver(event);
            }
        }
    };
    let rest = FillFirst { push: &push };
    let returned = VenueRestOrderSubmitFence::new(&rest, &fence)
        .submit_order(&b.order(order_client_id), &table());
    if let Some(stop) = stop {
        stop();
    }
    drop(fake);
    check!(returned.is_empty(), "[{leg}] the fence sends the order's events itself: {returned:?}");

    let mut received = Vec::new();
    while let Ok(ingest) = rx.try_recv() {
        received.extend(ingest.into_venue_event());
    }
    let kinds: Vec<&str> = received
        .iter()
        .map(|e| match e {
            Event::OrderSubmitted(_) => "OrderSubmitted",
            Event::OrderAccepted(_) => "OrderAccepted",
            Event::Fill(_) => "Fill",
            Event::OrderFilled(_) => "OrderFilled",
            _ => "other",
        })
        .collect();
    check!(
        kinds == ["OrderSubmitted", "OrderAccepted", "Fill", "OrderFilled"],
        "[{leg}] the lane carried {kinds:?}, not the order's own answer first and its fill after: {received:?}"
    );

    let mut order = ContractOrder::new(b.order(order_client_id));
    for e in &received {
        order.fold(e);
    }
    check!(
        order.status() == OrderStatus::Filled,
        "[{leg}] the order folded to {:?}, not Filled",
        order.status()
    );
    check!(
        order.terminals_applied == 1,
        "[{leg}] {} terminal transitions, expected exactly 1",
        order.terminals_applied
    );
    check!(
        order.dropped_terminal_on_live == 0,
        "[{leg}] a terminal was dropped on a live order {} time(s)",
        order.dropped_terminal_on_live
    );
    Ok(())
}
