//! A dead exec-actor thread must NOT silently swallow orders. When the venue `run()` loop has
//! returned (a refused login), `submit`/`cancel`/`modify` land on a closed channel — the actor must
//! synthesize a terminal `OrderRejected` (submit) / advisory `OrderCancelRejected` (cancel) /
//! advisory `OrderModifyRejected` (modify) so the core FSM never strands the order. When the loop
//! PANICKED, the thread stays to answer every command as never sent and the account's link reads
//! failed. Regression guard for the CLAUDE.md hard rule ("no order may silently vanish").

use std::sync::mpsc;
use std::time::Duration;

use vike_bridge_core::exec_actor::{
    DEAD_THREAD_REASON, ExecutionClientActor, ExecutionClientActorCommand,
};
use vike_bridge_core::fake_venue::order;
use vike_bridge_core::refusals::RefusalBridgeCoreOrder;
use vike_bridge_core::venue_link::venue_link;
use vike_execution::testing::recv_event;
use vike_execution::{ExecutionClient, event_channel};
use vike_model::OrderCancelIntent;
use vike_model::events::Event;
use vike_model::feed_status::DataClientConnectionState;
use vike_model::orders::client_id::OrderIdKey;
use vike_order_sessions::test_support::{key, table};

/// Spawn an actor whose venue loop returns at once (a refused login), and join its thread (`detach`) so
/// its command receiver is provably dropped — so the subsequent commands deterministically hit a closed channel.
fn dead_actor(events: vike_execution::EventSender) -> ExecutionClientActor {
    let mut actor = ExecutionClientActor::spawn("dead-venue", events, |_commands| {});
    actor.detach();
    actor
}

#[test]
fn modify_to_dead_actor_synthesizes_modify_rejection() {
    let (events, mut rx) = event_channel(16);
    let mut client = dead_actor(events);

    client.modify(&order("c1"), &table(), Some(2.0), None).unwrap();

    match recv_event(&mut rx) {
        Event::OrderModifyRejected(r) => assert_eq!(r.order_client_id, key("c1")),
        other => panic!("expected synthesized OrderModifyRejected, got {other:?}"),
    }
}

/// **A loop that PANICS leaves a thread that still answers.** The submit it was sending when it died may have
/// reached the venue, so it gets no answer here (the core's confirm and reconcile settle it); the commands queued
/// behind it and every one after it were never sent and are answered so, each in its own shape; the account's link
/// reads failed (`Error`), never up and never a clean stop.
#[test]
fn a_panicking_exec_job_fails_the_link_and_answers_every_command_unsent() {
    let route_key = vike_execution::testing::account_key("binance#EXECPANIC");
    let (lane, mut rx) = event_channel(16);
    let events = lane.routed(route_key);
    let (release, released) = mpsc::channel::<()>();
    let (took, taken) = mpsc::channel::<OrderIdKey>();
    let mut client = ExecutionClientActor::spawn("panicking-venue", events, move |commands| {
        if let Ok(ExecutionClientActorCommand::Submit(request, ..)) = commands.recv() {
            took.send(request.order_client_id).unwrap();
        }
        released.recv().unwrap(); // the venue call the next commands queue behind
        panic!("a bug in the venue's response mapper");
    });

    client.submit(&order("in-flight"), &table()).unwrap();
    assert_eq!(taken.recv_timeout(Duration::from_secs(5)).unwrap(), key("in-flight"));
    client.submit(&order("queued"), &table()).unwrap();
    client.cancel(key("resting"), &table(), OrderCancelIntent::Unspecified).unwrap();
    client.modify(&order("modified"), &table(), Some(2.0), None).unwrap();
    release.send(()).unwrap();

    let mut answered = Vec::new();
    for _ in 0..3 {
        answered.push(recv_event(&mut rx));
    }
    client.submit(&order("after"), &table()).unwrap();
    client.modify(&order("after-modify"), &table(), None, Some(1.5)).unwrap();
    answered.push(recv_event(&mut rx));
    answered.push(recv_event(&mut rx));
    let said: Vec<(&str, OrderIdKey, Option<vike_errors::ErrorCode>)> = answered
        .iter()
        .map(|event| match event {
            Event::OrderRejected(r) => {
                ("rejected", r.order_client_id, r.error.map(vike_errors::NestedError::written))
            }
            Event::OrderCancelRejected(r) => (
                "cancel refused",
                r.order_client_id,
                r.error.map(vike_errors::NestedError::written),
            ),
            Event::OrderModifyRejected(r) => (
                "modify refused",
                r.order_client_id,
                r.error.map(vike_errors::NestedError::written),
            ),
            other => panic!("only never-sent answers, got {other:?}"),
        })
        .collect();
    // DEAD_THREAD_REASON, rendered from the error each answer carries
    let dead = RefusalBridgeCoreOrder::DeadThread;
    assert_eq!(dead.to_string(), DEAD_THREAD_REASON);
    let dead = dead.checked_error();
    assert!(dead.is_some());
    assert_eq!(
        said,
        [
            ("rejected", key("queued"), dead),
            ("cancel refused", key("resting"), dead),
            ("modify refused", key("modified"), dead),
            ("rejected", key("after"), dead),
            ("modify refused", key("after-modify"), dead),
        ],
        "the in-flight submit is left to reconcile, everything else is answered unsent"
    );
    assert_eq!(
        venue_link(route_key).state().connection_state(),
        DataClientConnectionState::Error,
        "the account's link reads failed"
    );

    client.detach(); // the dead thread ends on the actor's stop, so teardown still joins
    venue_link(route_key).reset();
}

#[test]
fn submit_to_dead_actor_synthesizes_terminal_rejection() {
    let (events, mut rx) = event_channel(16);
    let mut client = dead_actor(events);

    client.submit(&order("c1"), &table()).unwrap();

    match recv_event(&mut rx) {
        Event::OrderRejected(r) => {
            assert_eq!(r.order_client_id, key("c1"));
            assert!(r.error.is_some(), "rejection must carry a reason (its error)");
        }
        other => panic!("expected synthesized OrderRejected, got {other:?}"),
    }
}

#[test]
fn cancel_to_dead_actor_synthesizes_cancel_rejection() {
    let (events, mut rx) = event_channel(16);
    let mut client = dead_actor(events);

    client.cancel(key("c1"), &table(), OrderCancelIntent::Unspecified).unwrap();

    match recv_event(&mut rx) {
        Event::OrderCancelRejected(r) => assert_eq!(r.order_client_id, key("c1")),
        other => panic!("expected synthesized OrderCancelRejected, got {other:?}"),
    }
}

// -- the core gone as well: ONE warning per actor, never one per dropped message ----------------

/// The core-gone warnings among `events`: the `vike_bridge_core` `warn!`s that say the core exited.
fn core_gone_warnings(
    events: &[vike_log::capture::CapturedEvent],
) -> Vec<&vike_log::capture::CapturedEvent> {
    events
        .iter()
        .filter(|e| e.level == tracing::Level::WARN && e.message.contains("the core has exited"))
        .collect()
}

/// ⚠ With the venue thread dead AND the core gone (the ingest receiver dropped), every synthesized
/// terminal event is dropped on the floor. That used to be silent. The first drop must raise ONE
/// `warn!` naming the actor, and the other dropped sends (submits, cancels, a batch) must stay
/// silent: this runs per order, so a line per drop would be a flood.
#[test]
fn a_core_that_is_gone_is_warned_about_once_per_actor_not_once_per_drop() {
    let (events, rx) = event_channel(16);
    let mut client = dead_actor(events);
    drop(rx); // the core thread has exited: every send on the lane now fails with `CoreGone`

    let ((), captured) = vike_log::capture::captured(|| {
        for i in 0..5 {
            client.submit(&order(&format!("c{i}")), &table()).unwrap();
        }
        client.cancel(key("c0"), &table(), OrderCancelIntent::Unspecified).unwrap();
        let both = vike_order_sessions::test_support::keys(&["c1", "c2"]);
        client.cancel_batch(&both, &table(), OrderCancelIntent::Unspecified).unwrap();
    });

    let warnings = core_gone_warnings(&captured);
    assert_eq!(
        warnings.len(),
        1,
        "8 dropped sends must log exactly ONE core-gone warning, got: {captured:?}"
    );
    assert_eq!(warnings[0].target, "vike_bridge_core");
    assert_eq!(warnings[0].field("actor"), Some("dead-venue"), "the warning names the actor");
}

/// …and a SECOND actor on the same dead lane warns once on its own: the flag is per actor, not a
/// process-wide latch that would hide the second venue's silence.
#[test]
fn each_actor_warns_for_itself() {
    let (events, rx) = event_channel(16);
    let mut first = dead_actor(events.clone());
    let mut second = dead_actor(events);
    drop(rx);

    let ((), captured) = vike_log::capture::captured(|| {
        first.submit(&order("a1"), &table()).unwrap();
        first.submit(&order("a2"), &table()).unwrap();
        second.submit(&order("b1"), &table()).unwrap();
        second.submit(&order("b2"), &table()).unwrap();
    });

    assert_eq!(core_gone_warnings(&captured).len(), 2, "one per actor, got: {captured:?}");
}

/// The negative: a core that is alive costs no warning at all.
#[test]
fn a_live_core_logs_no_core_gone_warning() {
    let (events, mut rx) = event_channel(16);
    let mut client = dead_actor(events);

    let ((), captured) = vike_log::capture::captured(|| {
        client.submit(&order("c1"), &table()).unwrap();
        client.submit(&order("c2"), &table()).unwrap();
    });

    assert!(core_gone_warnings(&captured).is_empty(), "got: {captured:?}");
    let _ = recv_event(&mut rx);
}
