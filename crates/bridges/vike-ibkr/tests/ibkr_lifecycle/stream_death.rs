//! TIER-1, the stream-death contract: the real `run_execution` loop over a socket whose order-update stream died.

use super::*;

// ---------------------------------------------------------------------------------------------
// TIER-1: the stream-death contract. `IbkrInbound::Reconnected` used to be the socket backend's
// notice that its order-update stream had TERMINATED — a name for a thing that never happened.
// Nothing reconnected, the exec loop stayed alive, and it kept accepting submits against a socket
// whose reader thread had exited. These drive the real `run_execution` loop over the SAME seam.
// ---------------------------------------------------------------------------------------------

/// **The bug, and the fix, in one test.** An order submitted after the stream dies must terminalize
/// HERE and must never reach the transport.
///
/// Before the fix this test's two assertions failed in the two ways that compound: the order WAS
/// placed (into a socket nobody reads — where `submit_order`'s write lands in the kernel buffer and
/// returns `Ok`, so not even the synchronous-failure reject fired), and NO terminal was ever
/// emitted, because every venue event arrives through the pump that had just exited. The order was
/// then unreachable in both directions — no accept, no fill, no terminal, and `cancel` could not
/// reach it either.
///
/// ⚠ The `place_calls` assertion is the load-bearing one. The event lane alone cannot distinguish a
/// refusal from a placement that is simply never answered: both show `OrderSubmitted` and then
/// silence. Only the transport recording proves the order did not go out.
#[test]
fn a_submit_after_the_stream_dies_is_rejected_and_never_reaches_the_transport() {
    vike_log::test_init();
    let (events, mut rx_events) = event_channel(64);

    let mut fake = IbkrTransportFake::new();
    fake.script(ScriptedInbound::NextValidId(101));
    fake.script(ScriptedInbound::AccountsReady);
    // The death notice, delivered before any order — exactly what the socket pump sends when its
    // subscription returns a terminal `Err`.
    fake.script(ScriptedInbound::StreamDead { reason: "connection reset by peer".into() });
    let places = fake.place_calls();

    let mut handle = run_execution_for_test(events, Box::new(fake.clone()));
    // Let the loop fold the three scripted inbounds before the submit lands.
    std::thread::sleep(Duration::from_millis(150));

    let order = OrderRequest {
        order_client_id: key("order-client-id-after-death"),
        venue: vike_model::Venue::Ibkr,
        symbol: "AAPL".into(),
        side: 1,
        qty: 10.0,
        order_type: vike_model::OrderType::Market,
        ..Default::default()
    };
    handle.submit(&order, &table()).unwrap();

    let got = drain(|| rx_events.try_recv().ok(), 2, Duration::from_secs(3));
    assert_eq!(got.len(), 2, "expected Submitted + a TERMINAL, got {got:?}");
    assert_matches!(got[0], Event::OrderSubmitted(_), "got[0]={:?}", got[0]);
    match &got[1] {
        Event::OrderRejected(r) => {
            assert_eq!(r.order_client_id, key("order-client-id-after-death"));
            // The refusal must name the ORIGINAL fault, not a generic "not connected" — that is
            // what `IbkrInbound::StreamDead` carries a `reason` for.
            assert_eq!(
                r.error.map(vike_errors::NestedError::written),
                RefusalIbkrOrder::StreamDead { words: "connection reset by peer".into() }
                    .checked_error(),
                "the stream is dead, in the transport's own diagnostic, NOT sent: {r:?}"
            );
        }
        other => panic!("expected OrderRejected after stream death, got {other:?}"),
    }
    assert!(
        places.lock().unwrap().is_empty(),
        "an order submitted after the stream died must NEVER reach the transport, but place_order \
         was called with {:?}",
        places.lock().unwrap()
    );

    handle.detach();
}

/// A cancel after the death must synthesize NO terminal. The order may still be resting at IB — the
/// stream dying tells us we cannot see it, not that it is gone — so a fabricated `OrderCanceled`
/// would tell the platform it is flat while the venue holds live exposure. That is the inversion of
/// the vanishing-order bug and the more dangerous direction of the two. What it does say is true: the
/// cancel was NOT SENT (IB-6, decision 0303), a non-terminal `OrderCancelRejected` (`order.not_sent`); it used
/// to be a log line alone.
#[test]
fn a_cancel_after_the_stream_dies_synthesizes_no_terminal() {
    vike_log::test_init();
    let (events, mut rx_events) = event_channel(64);

    let mut fake = IbkrTransportFake::new();
    fake.script(ScriptedInbound::NextValidId(101));
    fake.script(ScriptedInbound::AccountsReady);
    fake.on_place_order(|order_id| {
        vec![ScriptedInbound::OrderStatus {
            order_id,
            order_ref: "order-client-id-resting".into(),
            status: "Submitted".into(),
        }]
    });

    let cancels = fake.cancel_calls();
    let mut handle = run_execution_for_test(events, Box::new(fake.clone()));
    let order = OrderRequest {
        order_client_id: key("order-client-id-resting"),
        venue: vike_model::Venue::Ibkr,
        symbol: "AAPL".into(),
        side: 1,
        qty: 10.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(1.0),
        ..Default::default()
    };
    handle.submit(&order, &table()).unwrap();
    let got = drain(|| rx_events.try_recv().ok(), 2, Duration::from_secs(2));
    assert_eq!(got.len(), 2, "expected Submitted + Accepted, got {got:?}");
    assert_matches!(got[1], Event::OrderAccepted(_), "got[1]={:?}", got[1]);

    // Now the stream dies under a RESTING order, and the operator tries to cancel it.
    fake.inject(ScriptedInbound::StreamDead { reason: "stream closed".into() });
    // Off the queue is folded: the loop reads a command only after the inbound it took that turn.
    assert!(wait_until(Duration::from_secs(5), || fake.undelivered() == 0), "the death folded");
    handle
        .cancel(key("order-client-id-resting"), &table(), OrderCancelIntent::Unspecified)
        .unwrap();

    // ⚠ THE assertion. The fake's `cancel_order` emits nothing either way, so checking only that no
    // event appeared would pass with the refusal deleted — the test has to key on whether the
    // cancel REACHED the transport. Its answer says the loop has read it.
    let mut after = drain(|| rx_events.try_recv().ok(), 1, Duration::from_secs(5));
    after.extend(drain(|| rx_events.try_recv().ok(), 1, Duration::from_millis(400)));
    assert!(
        cancels.lock().unwrap().is_empty(),
        "a cancel issued after the stream died must not be handed to a dead transport, but \
         cancel_order was called with {:?}",
        cancels.lock().unwrap()
    );
    assert!(
        matches!(after.as_slice(), [Event::OrderCancelRejected(r)]
            if r.order_client_id == key("order-client-id-resting")
                && r.error.map(vike_errors::NestedError::written) == RefusalIbkrOrder::CancelStreamDead.checked_error()),
        "...and it must synthesize NO terminal — the order may still be live at IB — only that the cancel \
         was not sent. Got {after:?}"
    );

    handle.detach();
}

/// **A cancel WRITTEN before the stream died, that IB had not answered, is OUTCOME UNKNOWN** (IB-6, decision 0303):
/// the death tells it so, once, non-terminally (`order.outcome_unknown`); IB may have cancelled the order or not, and
/// nothing sends the cancel again. A cancel IB answered (here: the order's own `Cancelled`) is not told again.
#[test]
fn a_cancel_written_before_the_stream_died_is_of_unknown_outcome() {
    vike_log::test_init();
    let (events, mut rx_events) = event_channel(64);

    let mut fake = IbkrTransportFake::new();
    fake.script(ScriptedInbound::NextValidId(101));
    fake.script(ScriptedInbound::AccountsReady);
    fake.on_place_order(|order_id| {
        let order_ref = if order_id == 101 { "order-client-id-a" } else { "order-client-id-b" };
        vec![ScriptedInbound::OrderStatus {
            order_id,
            order_ref: order_ref.into(),
            status: "Submitted".into(),
        }]
    });
    let cancels = fake.cancel_calls();
    let mut handle = run_execution_for_test(events, Box::new(fake.clone()));
    handle.submit(&limit_order("order-client-id-a"), &table()).unwrap();
    handle.submit(&limit_order("order-client-id-b"), &table()).unwrap();
    let got = drain(|| rx_events.try_recv().ok(), 4, Duration::from_secs(2));
    assert_eq!(got.len(), 4, "two submitted, two accepted: {got:?}");

    handle.cancel(key("order-client-id-a"), &table(), OrderCancelIntent::Unspecified).unwrap();
    handle.cancel(key("order-client-id-b"), &table(), OrderCancelIntent::Unspecified).unwrap();
    assert!(wait_until(Duration::from_secs(2), || cancels.lock().unwrap().len() == 2));
    // IB answers the cancel of `b` before the stream dies; `a`'s answer never comes.
    fake.inject(ScriptedInbound::OrderStatus {
        order_id: 102,
        order_ref: "order-client-id-b".into(),
        status: "Cancelled".into(),
    });
    std::thread::sleep(Duration::from_millis(150));
    fake.inject(ScriptedInbound::StreamDead { reason: "stream closed".into() });

    // The death's word for `a` comes last (the queue is in order): it is waited for, not a window.
    let mut after = Vec::new();
    wait_until(Duration::from_secs(5), || {
        after.extend(drain_ready(|| rx_events.try_recv().ok()));
        after.iter().any(
            |e| matches!(e, Event::OrderCancelRejected(r) if r.order_client_id == key("order-client-id-a")),
        )
    });
    let died = RefusalIbkrOrder::CancelStreamDied { words: "stream closed".into() }.checked_error();
    let unknown: Vec<_> = after
        .iter()
        .filter_map(|e| match e {
            Event::OrderCancelRejected(r)
                if r.error.map(vike_errors::NestedError::written) == died =>
            {
                Some(r.order_client_id)
            }
            _ => None,
        })
        .collect();
    assert_eq!(unknown, [key("order-client-id-a")], "OUTCOME UNKNOWN: {after:?}");
    assert!(
        after.iter().any(
            |e| matches!(e, Event::OrderCanceled(c) if c.order_client_id == key("order-client-id-b"))
        ),
        "b's cancel was answered by IB: {after:?}"
    );
    assert!(
        !after.iter().any(
            |e| matches!(e, Event::OrderCanceled(c) if c.order_client_id == key("order-client-id-a"))
        ),
        "no end is made up for a: {after:?}"
    );
    assert_eq!(*cancels.lock().unwrap(), [101, 102], "each cancel written once, none again");

    handle.detach();
}

/// The venue stays dead. A second submit, well after the notice, is refused on the same terms —
/// the latch is not a one-shot.
#[test]
fn the_stream_death_latch_refuses_every_later_submit() {
    vike_log::test_init();
    let (events, mut rx_events) = event_channel(64);

    let mut fake = IbkrTransportFake::new();
    fake.script(ScriptedInbound::NextValidId(101));
    fake.script(ScriptedInbound::AccountsReady);
    fake.script(ScriptedInbound::StreamDead { reason: "reset".into() });
    let places = fake.place_calls();

    let mut handle = run_execution_for_test(events, Box::new(fake.clone()));
    std::thread::sleep(Duration::from_millis(150));

    for n in 0..3 {
        let order = OrderRequest {
            order_client_id: key(&format!("order-client-id-{n}")),
            venue: vike_model::Venue::Ibkr,
            symbol: "AAPL".into(),
            side: 1,
            qty: 1.0,
            order_type: vike_model::OrderType::Market,
            ..Default::default()
        };
        handle.submit(&order, &table()).unwrap();
    }

    let got = drain(|| rx_events.try_recv().ok(), 6, Duration::from_secs(3));
    let rejects = got.iter().filter(|e| matches!(e, Event::OrderRejected(_))).count();
    assert_eq!(rejects, 3, "every submit after the death must terminalize, got {got:?}");
    assert!(places.lock().unwrap().is_empty(), "none of them may reach the transport");

    handle.detach();
}
