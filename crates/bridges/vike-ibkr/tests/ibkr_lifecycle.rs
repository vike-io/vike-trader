//! Full submit→accept→fill lifecycle over the `IbkrTransportFake` — no Gateway, no ibapi.
//!
//! Drives one market BUY through the SAME `run_execution` loop the socket backend will use (Task 9) and
//! asserts the emitted events arrive in order: OrderSubmitted → OrderAccepted → OrderFilled. The
//! fake scripts, in response to `place_order(order_id, ...)`, a Submitted status + an execDetails +
//! a commission report, which fold through the real `EventMapper` (Task 7) into those events.
//!
//! Feature-gated on `test-support`: the `testing` surface (`IbkrTransportFake`/`run_execution_for_test`)
//! only exists behind that feature, so without it this integration test compiles to nothing (and
//! the plain `cargo test -p vike-ibkr` lane stays green).
#![cfg(feature = "test-support")]

use std::assert_matches;
use std::time::{Duration, Instant};

use vike_bridge_core::execution_drive::{drain, drain_ready};

use vike_execution::ExecutionClient;
use vike_execution::{Ingest, RestoredOrder, event_channel};
use vike_ibkr::refusals::RefusalIbkrOrder;
use vike_ibkr::testing::{IbkrTransportFake, ScriptedInbound};
use vike_ibkr::{client_for_test, run_execution_for_test};
use vike_log::poll::wait_until;
use vike_model::events::Event;
use vike_model::{OrderCancelIntent, OrderRequest};
use vike_order_sessions::test_support::{key, table};

#[test]
fn submit_accept_fill_emits_ordered_events() {
    vike_log::test_init();
    let (events, mut rx_events) = event_channel(64);

    // Script: NextValidId(101), AccountsReady, then — in response to the submit's place_order —
    // Submitted status, execDetails, and the commission that joins the fill (by exec_id).
    let mut fake = IbkrTransportFake::new();
    fake.script(ScriptedInbound::NextValidId(101));
    fake.script(ScriptedInbound::AccountsReady);
    fake.on_place_order(|order_id| {
        vec![
            ScriptedInbound::OrderStatus {
                order_id,
                order_ref: "order-client-id-1".into(),
                status: "Submitted".into(),
            },
            ScriptedInbound::ExecutionDetails {
                order_id,
                exec_id: "e1".into(),
                shares: 10.0,
                price: 190.0,
            },
            ScriptedInbound::Commission { exec_id: "e1".into(), commission: 1.0 },
        ]
    });

    let mut handle = run_execution_for_test(events, Box::new(fake));
    let order = OrderRequest {
        order_client_id: key("order-client-id-1"),
        venue: vike_model::Venue::Ibkr,
        symbol: "AAPL".into(),
        side: 1,
        qty: 10.0,
        order_type: vike_model::OrderType::Market,
        ..Default::default()
    };
    handle.submit(&order, &table()).unwrap();

    let got = drain(|| rx_events.try_recv().ok(), 4, Duration::from_secs(2));
    assert_eq!(got.len(), 4, "expected exactly 4 events in 2s, got {got:?}");
    assert_matches!(got[0], Event::OrderSubmitted(_), "got[0]={:?}", got[0]);
    assert_matches!(got[1], Event::OrderAccepted(_), "got[1]={:?}", got[1]);
    // The bare fill (what reaches the account) then its wrapper (what advances the order).
    assert_matches!(got[2], Event::Fill(_), "got[2]={:?}", got[2]);
    assert_matches!(got[3], Event::OrderFilled(_), "got[3]={:?}", got[3]);

    handle.detach();
}

/// **An order goes out under its key's text, and every event of it names its key** (plan D's N5″-5): the `orderRef`
/// IB holds is the key's text, and each event names the key in the table the host handed the bridge, parsing nothing.
#[test]
fn an_order_goes_out_under_its_keys_text_and_its_events_carry_its_key() {
    vike_log::test_init();
    let (events, mut rx) = event_channel(64);
    let mut fake = IbkrTransportFake::new();
    fake.script(ScriptedInbound::NextValidId(101));
    fake.script(ScriptedInbound::AccountsReady);
    fake.on_place_order(|order_id| {
        vec![
            ScriptedInbound::OrderStatus {
                order_id,
                order_ref: "order-client-id-keyed".into(),
                status: "Submitted".into(),
            },
            ScriptedInbound::ExecutionDetails {
                order_id,
                exec_id: "k1".into(),
                shares: 10.0,
                price: 190.0,
            },
            ScriptedInbound::Commission { exec_id: "k1".into(), commission: 1.0 },
        ]
    });
    let specs = fake.place_specs();
    let mut handle = run_execution_for_test(events, Box::new(fake));
    let keyed = key("order-client-id-keyed");
    let order = OrderRequest {
        order_client_id: keyed,
        venue: vike_model::Venue::Ibkr,
        symbol: "AAPL".into(),
        side: 1,
        qty: 10.0,
        order_type: vike_model::OrderType::Market,
        ..Default::default()
    };
    handle.submit(&order, &table()).expect("a key of the table");

    let got = drain(|| rx.try_recv().ok(), 4, Duration::from_secs(2));
    assert_eq!(got.len(), 4, "{got:?}");
    assert_matches!(got[0], Event::OrderSubmitted(_));
    assert_matches!(got[1], Event::OrderAccepted(_));
    assert_matches!(got[2], Event::Fill(_));
    assert_matches!(got[3], Event::OrderFilled(_));
    for event in &got {
        assert_eq!(event.order_client_id(), Some(&keyed), "{event:?} names its order's key");
    }
    let specs = specs.lock().unwrap();
    assert_eq!(specs.len(), 1);
    assert_eq!(specs[0].order_ref, "order-client-id-keyed", "the venue holds the key's text");
    drop(specs);
    handle.detach();
}

/// **A key the table did not give is refused at the client's door, and nothing reaches the venue** (plan D's N5″-4): it
/// renders no text, and an order with no name must not be sent. The door answers `ORDER_KEY_NOT_IN_TABLE` before anything
/// is queued; the gatewayhub turns that answer into the order's terminal `OrderRejected` (a submit) or the not-sent
/// advisory (a cancel, a modify): `crates/vike-gatewayhub/src/trade/dispatch.rs`'s `key_refused`.
#[test]
fn a_key_of_no_table_is_refused_at_the_door_and_nothing_is_sent() {
    use vike_execution::ORDER_KEY_NOT_IN_TABLE;
    use vike_model::orders::client_id::{FOREIGN_SESSION, OrderIdKey, OrderIdSuffix};

    vike_log::test_init();
    let (events, mut rx) = event_channel(64);
    let mut fake = IbkrTransportFake::new();
    fake.script(ScriptedInbound::NextValidId(101));
    fake.script(ScriptedInbound::AccountsReady);
    let (places, cancels, modifies) =
        (fake.place_calls(), fake.cancel_calls(), fake.modify_calls());
    let mut handle = client_for_test(events, Box::new(fake));
    let table = table();
    let stranger = OrderIdKey::from_numbers(FOREIGN_SESSION, 1_000_000, OrderIdSuffix::NONE)
        .expect("a foreign key's numbers");
    let order = limit_order("order-client-id-stranger");

    let order = OrderRequest { order_client_id: stranger, ..order };

    assert_eq!(handle.submit(&order, &table), Err(ORDER_KEY_NOT_IN_TABLE));
    assert_eq!(
        handle.cancel(stranger, &table, OrderCancelIntent::Unspecified),
        Err(ORDER_KEY_NOT_IN_TABLE)
    );
    assert_eq!(handle.modify(&order, &table, Some(2.0), None), Err(ORDER_KEY_NOT_IN_TABLE));

    let heard = drain(|| rx.try_recv().ok(), 1, Duration::from_millis(300));
    assert!(heard.is_empty(), "the bridge says nothing of a request it never took: {heard:?}");
    assert!(places.lock().unwrap().is_empty(), "nothing placed");
    assert!(cancels.lock().unwrap().is_empty(), "nothing cancelled");
    assert!(modifies.lock().unwrap().is_empty(), "nothing modified");
    handle.detach();
}

/// IBKR does not replay open orders/executions on reconnect, so the bridge must re-request them
/// and rebuild its order client id⇄orderId map from the snapshot. Drives: NextValidId/AccountsReady, then a
/// `StreamResync` inbound (injected asynchronously via a cloned `IbkrTransportFake` handle, mimicking
/// the transport's own background pump signalling a dropped/re-established socket) triggers
/// `request_open_orders`, which the fake scripts to replay ONE open order (order_id 55, orderRef
/// "order-client-id-old") that was never submitted through this process. A subsequent `Cancelled` status for
/// order 55 carrying an EMPTY orderRef must still resolve to "order-client-id-old" — proving the map was
/// rebuilt from the `OpenOrder` snapshot rather than surviving in some other form.
#[test]
fn reconnect_rebuilds_id_map_from_open_orders() {
    vike_log::test_init();
    let (events, mut rx_events) = event_channel(64);

    let mut fake = IbkrTransportFake::new();
    fake.script(ScriptedInbound::NextValidId(101));
    fake.script(ScriptedInbound::AccountsReady);
    // On reconnect the transport replays an open order (order_id 55, orderRef order-client-id-old) via
    // request_open_orders → then a status update the mapper must be able to resolve.
    fake.on_request_open_orders(|| {
        vec![ScriptedInbound::OpenOrder { order_id: 55, order_ref: "order-client-id-old".into() }]
    });

    // `fake.clone()` shares the SAME underlying queue with the handle moved onto the exec loop's
    // thread, so `fake.inject(..)` below still lands on the running transport.
    let mut handle = run_execution_for_test(events, Box::new(fake.clone()));
    fake.inject(ScriptedInbound::StreamResync);
    // After resync, a Cancelled status for order 55 with an EMPTY order_ref must resolve to
    // "order-client-id-old" (proving the map was rebuilt) and emit OrderCanceled with that order_client_id.
    fake.inject(ScriptedInbound::OrderStatus {
        order_id: 55,
        order_ref: "".into(),
        status: "Cancelled".into(),
    });

    let got = drain(|| rx_events.try_recv().ok(), 1, Duration::from_secs(2));
    assert_eq!(got.len(), 1, "expected exactly 1 event in 2s, got {got:?}");
    assert_matches!(
        got[0], Event::OrderCanceled(ref e) if e.order_client_id == key("order-client-id-old"),
        "got[0]={:?}",
        got[0]
    );

    handle.detach();
}

/// After a submit binds order client id→order_id, an `ExecutionClient::modify` must flow through `run_execution` as
/// `ExecutionClientActorCommand::Modify`, resolve that numeric order_id, and call `transport.modify_order` with it
/// (the socket backend inherits the default no-op; here the IbkrTransportFake records the call so we
/// prove the wiring). This is the seam the cpapi backend's native modify hangs off.
#[test]
fn modify_forwards_resolved_order_id_to_transport() {
    vike_log::test_init();
    let (events, _rx) = event_channel(64);

    let mut fake = IbkrTransportFake::new();
    fake.script(ScriptedInbound::NextValidId(101));
    fake.script(ScriptedInbound::AccountsReady);
    let recorded = fake.modify_calls();

    let mut handle = run_execution_for_test(events, Box::new(fake.clone()));
    let order = OrderRequest {
        order_client_id: key("order-client-id-1"),
        venue: vike_model::Venue::Ibkr,
        symbol: "AAPL".into(),
        side: 1,
        qty: 5.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(190.0),
        ..Default::default()
    };
    handle.submit(&order, &table()).unwrap(); // binds order_id 101 → "order-client-id-1"
    handle.modify(&order, &table(), Some(7.0), Some(191.0)).unwrap();

    // Wait (bounded) for the exec loop to process both commands in FIFO order.
    let deadline = Instant::now() + Duration::from_secs(2);
    while recorded.lock().unwrap().is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        recorded.lock().unwrap().as_slice(),
        &[101],
        "run_exec must resolve the order client id to order_id 101 and call modify_order with it"
    );
    handle.detach();
}

/// A fill whose `commissionReport` never arrives emits NOTHING — the join is the only emitter — so
/// on an order that is never cancelled it used to be held forever and the platform's position and
/// realized PnL silently ran short (`event_mapper`'s module doc trap 5). The cure is to RECOVER the
/// real commission from the venue, not to invent one: IBKR's `reqExecutions` re-delivers the day's
/// executions *and* their commission reports, and the exec loop now issues it on every reconnect —
/// the moment a socket blip is the most likely explanation for the missing half.
///
/// Drives the whole thing through the real `run_execution` loop: submit → Submitted → execDetails with
/// NO commission (the fill is provably NOT emitted), then a `StreamResync` triggers
/// `request_executions`, whose scripted replay carries both halves and completes the fill — with
/// IBKR's own commission figure on it.
#[test]
fn reconnect_replay_emits_a_fill_whose_commission_was_lost() {
    vike_log::test_init();
    let (events, mut rx_events) = event_channel(64);

    let mut fake = IbkrTransportFake::new();
    fake.script(ScriptedInbound::NextValidId(101));
    fake.script(ScriptedInbound::AccountsReady);
    // The strand: an accepted order and an execution, but the commissionReport is lost on the wire.
    fake.on_place_order(|order_id| {
        vec![
            ScriptedInbound::OrderStatus {
                order_id,
                order_ref: "order-client-id-1".into(),
                status: "Submitted".into(),
            },
            ScriptedInbound::ExecutionDetails {
                order_id,
                exec_id: "e1".into(),
                shares: 10.0,
                price: 190.0,
            },
        ]
    });
    // What `reqExecutions` answers with: BOTH halves of the day's executions.
    fake.on_request_executions(|| {
        vec![
            ScriptedInbound::ExecutionDetails {
                order_id: 101,
                exec_id: "e1".into(),
                shares: 10.0,
                price: 190.0,
            },
            ScriptedInbound::Commission { exec_id: "e1".into(), commission: 1.25 },
        ]
    });

    let mut handle = run_execution_for_test(events, Box::new(fake.clone()));
    let order = OrderRequest {
        order_client_id: key("order-client-id-1"),
        venue: vike_model::Venue::Ibkr,
        symbol: "AAPL".into(),
        side: 1,
        qty: 10.0,
        order_type: vike_model::OrderType::Market,
        ..Default::default()
    };
    handle.submit(&order, &table()).unwrap();

    let got = drain(|| rx_events.try_recv().ok(), 2, Duration::from_secs(2));
    assert_eq!(got.len(), 2, "expected Submitted + Accepted in 2s, got {got:?}");
    assert_matches!(got[0], Event::OrderSubmitted(_), "got[0]={:?}", got[0]);
    assert_matches!(got[1], Event::OrderAccepted(_), "got[1]={:?}", got[1]);
    // THE BUG, asserted directly: with its commission lost, the fill does not emit at all.
    let stranded = drain(|| rx_events.try_recv().ok(), 1, Duration::from_millis(300));
    assert!(stranded.is_empty(), "the fill must still be unemitted, got {stranded:?}");

    // THE FIX: the reconnect resync asks IBKR to replay the day's executions.
    fake.inject(ScriptedInbound::StreamResync);
    let got = drain(|| rx_events.try_recv().ok(), 2, Duration::from_secs(2));
    assert_eq!(got.len(), 2, "expected the recovered fill (Fill + wrapper) in 2s, got {got:?}");
    assert_matches!(&got[0], Event::Fill(b) if b.commission == 1.25);
    match &got[1] {
        Event::OrderFilled(f) => {
            assert_eq!(f.order_client_id, key("order-client-id-1"));
            assert_eq!(f.fill.last_qty, 10.0);
            // The REAL venue commission — never a fabricated 0.0, which would silently understate
            // cost basis on every fill this path recovers.
            assert_eq!(f.fill.commission, 1.25);
        }
        other => panic!("expected OrderFilled, got {other:?}"),
    }

    handle.detach();
}

// ---------------------------------------------------------------------------------------------
// LEARNING the venue on a fresh socket connection (the gatewayhub rebuilds the adapter after the
// gateway's daily logoff), and the loud edges of the order path. W14c deliverable B: the rework of the
// W14b bridge edit that review 12 held out of the release.
// ---------------------------------------------------------------------------------------------

use vike_ibkr::testing::{FAKE_ACCOUNT, SnapshotMode, SnapshotRequest};

fn limit_order(order_client_id: &str) -> OrderRequest {
    OrderRequest {
        order_client_id: key(order_client_id),
        venue: vike_model::Venue::Ibkr,
        symbol: "AAPL".into(),
        side: 1,
        qty: 10.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(1.0),
        ..Default::default()
    }
}

/// How long a test waits for the words it expects: a loaded box runs the loop late, and only a missing word is a failure.
const ARRIVE_WITHIN: Duration = Duration::from_secs(10);

/// What the lane carried, in order, as short words: `Accepted:order_client_id`, `PartiallyFilled:order_client_id`, ... and
/// `link:up` / `link:down` for the `ExecLink` transitions. Reads until `expect` words came (or [`ARRIVE_WITHIN`] passed),
/// then until nothing more arrived for `quiet`, so a word past the expected ones is still seen.
fn seen(
    rx: &mut tokio::sync::mpsc::Receiver<Ingest>,
    expect: usize,
    quiet: Duration,
) -> Vec<String> {
    let mut out = Vec::new();
    let began = Instant::now();
    let mut last = began;
    while (out.len() < expect && began.elapsed() < ARRIVE_WITHIN) || last.elapsed() < quiet {
        match rx.try_recv() {
            // The bare `Fill` (what reaches the account) is not what these lists are about: the lifecycle is.
            Ok(Ingest::Event(Event::Fill(_))) => last = Instant::now(),
            Ok(Ingest::Event(event)) => {
                last = Instant::now();
                out.push(word(&event));
            }
            Ok(Ingest::TradeLink(u)) => {
                last = Instant::now();
                out.push(format!("link:{}", if u.up { "up" } else { "down" }));
            }
            Ok(_) => {}
            Err(_) => std::thread::sleep(Duration::from_millis(5)),
        }
    }
    out
}

/// `event`'s short word, its order named by the text its key renders in the test table.
fn word(event: &Event) -> String {
    let kind = match event {
        Event::OrderSubmitted(_) => "Submitted",
        Event::OrderAccepted(_) => "Accepted",
        Event::OrderRejected(_) => "Rejected",
        Event::OrderPartiallyFilled(_) => "PartiallyFilled",
        Event::OrderFilled(_) => "Filled",
        Event::OrderCanceled(_) => "Canceled",
        Event::OrderCancelRejected(_) => "CancelRejected",
        Event::OrderModifyRejected(_) => "ModifyRejected",
        other => return format!("{other:?}"),
    };
    let order = event.order_client_id().copied().unwrap_or_default();
    format!("{kind}:{}", table().display(order))
}

/// A venue row of ANOTHER owner: `client_id`, `order_ref` and `account` as given.
fn row_of(order_id: i32, order_ref: &str, client_id: i32, account: &str) -> ScriptedInbound {
    ScriptedInbound::VenueOrder {
        order_id,
        order_ref: order_ref.into(),
        client_id,
        account: account.into(),
        total_qty: 10.0,
        status: "Submitted".into(),
        filled_qty: 0.0,
    }
}

fn fill_of(
    order_id: i32,
    order_client_id: &str,
    exec_id: &str,
    shares: f64,
) -> Vec<ScriptedInbound> {
    vec![
        ScriptedInbound::ExecutionOf {
            order_id,
            order_ref: order_client_id.into(),
            exec_id: exec_id.into(),
            symbol: "AAPL.SMART.USD".into(),
            shares,
            price: 190.0,
            client_id: vike_ibkr::testing::FAKE_CLIENT_ID,
        },
        ScriptedInbound::Commission { exec_id: exec_id.into(), commission: 1.0 },
    ]
}

/// **The whole rebuilt-connection story through the real loop**, with the strangers the open-order
/// request also returns. The connection asks for the open orders on `Connected`, binds only the one
/// order that is OURS (a manual TWS order, another client's and another account's change nothing: not the
/// id map, not the id counter), announces it accepted, asks for the day's executions only once the open
/// orders ended, folds the replay (our order's partial as a PARTIAL, a finished order's execution as
/// nothing), and only then announces the link up. The order can then be cancelled under IB's own id,
/// and the fill that completes it is final.
#[test]
fn a_rebuilt_connection_learns_its_own_orders_and_nobody_elses_then_announces_the_link_up() {
    vike_log::test_init();
    let (events, mut rx) = event_channel(256);

    let mut fake = IbkrTransportFake::new().with_socket_identity();
    fake.script_socket_connect(101);
    fake.on_request_open_orders(|| {
        vec![
            ScriptedInbound::venue_order(105, "order-client-id-rested", 10.0),
            // A manual TWS order: id 0, no orderRef, client id 0.
            row_of(0, "", 0, FAKE_ACCOUNT),
            // Another API client's order, with a huge id (must not move the counter) and a ref.
            row_of(5000, "theirs", 3, FAKE_ACCOUNT),
            // Our client id, another account of the login.
            row_of(
                78,
                "order-client-id-other-account",
                vike_ibkr::testing::FAKE_CLIENT_ID,
                "DU999",
            ),
        ]
    });
    fake.on_request_executions(|| {
        let mut rows = fill_of(105, "order-client-id-rested", "e1", 4.0);
        // The day's execution of an order that finished before this connection.
        rows.extend(fill_of(900, "order-client-id-finished", "old1", 2.0));
        rows
    });
    let cancels = fake.cancel_calls();
    let places = fake.place_calls();
    let exec_requests = fake.execution_requests();
    // The REAL client (its replay waits for the host's handover): the host knows both orders, so it teaches their
    // symbols, and only then are the resting order's fills and the finished order's execution emitted.
    let mut handle = client_for_test(events, Box::new(fake.clone()));
    handle.adopt_restored(
        &[
            RestoredOrder::new(key("order-client-id-rested"), "AAPL"),
            RestoredOrder::new(key("order-client-id-finished"), "AAPL"),
        ],
        &table(),
    );

    assert_eq!(
        seen(&mut rx, 4, Duration::from_millis(400)),
        [
            "Accepted:order-client-id-rested",
            "PartiallyFilled:order-client-id-rested",
            "PartiallyFilled:order-client-id-finished",
            "link:up"
        ],
        "the order is announced, its partial is a partial, the finished order's execution is RECOVERED \
         (it was taught: a partial, by its orderRef, which the engine's trade-id dedup drops if it already \
         folded it), and the link is announced up LAST, once"
    );
    assert_eq!(*exec_requests.lock().unwrap(), 1, "the executions were asked for once");

    // The learned order is managed under IB's own id.
    handle.cancel(key("order-client-id-rested"), &table(), OrderCancelIntent::Unspecified).unwrap();
    assert!(wait_until(Duration::from_secs(3), || !cancels.lock().unwrap().is_empty()));
    assert_eq!(cancels.lock().unwrap().as_slice(), &[105]);
    // The strangers are not: a cancel of one is refused loudly and nothing is sent.
    handle.cancel(key("theirs"), &table(), OrderCancelIntent::Unspecified).unwrap();
    handle
        .cancel(key("order-client-id-other-account"), &table(), OrderCancelIntent::Unspecified)
        .unwrap();
    assert_eq!(
        seen(&mut rx, 2, Duration::from_millis(300)),
        ["CancelRejected:theirs", "CancelRejected:order-client-id-other-account"]
    );
    assert_eq!(cancels.lock().unwrap().as_slice(), &[105]);

    // A new order takes the id above OUR resting order's (106), not above the stranger's (5001).
    handle.submit(&limit_order("order-client-id-new"), &table()).unwrap();
    assert!(wait_until(Duration::from_secs(3), || !places.lock().unwrap().is_empty()));
    assert_eq!(places.lock().unwrap().as_slice(), &[106]);

    // The rest of the rebound order fills: the fill that completes it is final.
    for s in fill_of(105, "order-client-id-rested", "e2", 6.0) {
        fake.inject(s);
    }
    assert_eq!(
        seen(&mut rx, 2, Duration::from_millis(300)),
        ["Submitted:order-client-id-new", "Filled:order-client-id-rested"],
        "the completing fill is final"
    );
    handle.detach();
}

/// **Finding 1 through the loop.** A manual TWS order row (id 0, empty ref) used to bind `""` under id 0
/// and swallow the next id-less async rejection, which the bridge delivers with order id 0.
#[test]
fn a_manual_order_row_does_not_swallow_the_next_idless_rejection() {
    vike_log::test_init();
    let (events, mut rx) = event_channel(64);
    let mut fake = IbkrTransportFake::new().with_socket_identity();
    fake.script_socket_connect(101);
    fake.on_request_open_orders(|| vec![row_of(0, "", 0, FAKE_ACCOUNT)]);
    fake.on_place_order(|_| Vec::new()); // placed, never acknowledged
    let places = fake.place_calls();
    let mut handle = run_execution_for_test(events, Box::new(fake.clone()));
    assert_eq!(seen(&mut rx, 1, Duration::from_millis(300)), ["link:up"]);

    handle.submit(&limit_order("order-client-id-real"), &table()).unwrap();
    // IB's id-less refusal answers a written order: before the write it would be nobody's.
    assert!(wait_until(Duration::from_secs(5), || !places.lock().unwrap().is_empty()));
    fake.inject(ScriptedInbound::Error { code: 201, order_id: 0, msg: "order rejected".into() });
    assert_eq!(
        seen(&mut rx, 2, Duration::from_millis(300)),
        ["Submitted:order-client-id-real", "Rejected:order-client-id-real"],
        "the rejection is the real order's, not the order client id \"\""
    );
    handle.detach();
}

/// **The 2026-10-25 defect through the loop.** IB refused a flagged GTC limit order with 10052 "Invalid time in
/// force:GTC" (id-less on the stream, no order status after it); the order used to stay SUBMITTED until the
/// core's watchdog, a minute later. Now the refusal ends it at once.
#[test]
fn invalid_time_in_force_ends_the_order_at_once() {
    vike_log::test_init();
    let (events, mut rx) = event_channel(64);
    let mut fake = IbkrTransportFake::new().with_socket_identity();
    fake.script_socket_connect(101);
    fake.on_place_order(|_| Vec::new()); // placed, never acknowledged: IB sent only the error
    let places = fake.place_calls();
    let mut handle = run_execution_for_test(events, Box::new(fake.clone()));
    assert_eq!(seen(&mut rx, 1, Duration::from_millis(300)), ["link:up"]);

    handle.submit(&limit_order("order-client-id-flagged"), &table()).unwrap();
    // IB's id-less refusal answers a written order: before the write it would be nobody's.
    assert!(wait_until(Duration::from_secs(5), || !places.lock().unwrap().is_empty()));
    fake.inject(ScriptedInbound::Error {
        code: 10052,
        order_id: 0,
        msg: "Invalid time in force:GTC".into(),
    });
    assert_eq!(
        seen(&mut rx, 2, Duration::from_millis(300)),
        ["Submitted:order-client-id-flagged", "Rejected:order-client-id-flagged"]
    );
    handle.detach();
}

/// When the open-order request fails, the connection is NOT learned: no link-up is announced, the
/// order it could not see cannot be cancelled (said loudly), and new orders still work.
#[test]
fn a_failed_open_order_request_leaves_the_connection_unlearned_and_the_link_unannounced() {
    vike_log::test_init();
    let (events, mut rx) = event_channel(64);
    let mut fake = IbkrTransportFake::new().with_socket_identity();
    fake.script_socket_connect(101);
    fake.open_orders_end(SnapshotMode::Failed);
    let exec_requests = fake.execution_requests();
    let places = fake.place_calls();
    let mut handle = run_execution_for_test(events, Box::new(fake.clone()));

    assert!(seen(&mut rx, 0, Duration::from_millis(400)).is_empty(), "no link-up, no events");
    assert_eq!(*exec_requests.lock().unwrap(), 0, "no executions replay without the open orders");

    handle.cancel(key("order-client-id-rested"), &table(), OrderCancelIntent::Unspecified).unwrap();
    assert_eq!(
        seen(&mut rx, 1, Duration::from_millis(300)),
        ["CancelRejected:order-client-id-rested"]
    );
    // F6: a connection that does not know which orders of this client rest at the venue places no order: an id
    // handed out now could be a resting order's, and in IB's model that is a MODIFY of it.
    handle.submit(&limit_order("order-client-id-new"), &table()).unwrap();
    assert_eq!(
        seen(&mut rx, 2, Duration::from_millis(300)),
        ["Submitted:order-client-id-new", "Rejected:order-client-id-new"],
        "a terminal reject with words, never a silent drop"
    );
    assert!(places.lock().unwrap().is_empty(), "nothing reached the transport");
    handle.detach();
}

#[test]
fn a_failed_executions_replay_leaves_the_connection_unlearned_too() {
    vike_log::test_init();
    let (events, mut rx) = event_channel(64);
    let mut fake = IbkrTransportFake::new().with_socket_identity();
    fake.script_socket_connect(101);
    fake.on_request_open_orders(|| {
        vec![ScriptedInbound::venue_order(105, "order-client-id-rested", 10.0)]
    });
    fake.executions_end(SnapshotMode::Failed);
    let mut handle = run_execution_for_test(events, Box::new(fake.clone()));
    assert_eq!(
        seen(&mut rx, 1, Duration::from_millis(400)),
        ["Accepted:order-client-id-rested"],
        "the order is known, but its fills are not replayed: the link is not announced up"
    );
    handle.detach();
}

/// The executions are asked for only when the open orders have ENDED: a replayed execution resolves to
/// an order only if that order is already bound.
#[test]
fn the_executions_replay_waits_for_the_end_of_the_open_orders() {
    vike_log::test_init();
    let (events, mut rx) = event_channel(64);
    let mut fake = IbkrTransportFake::new().with_socket_identity();
    fake.script_socket_connect(101);
    fake.open_orders_end(SnapshotMode::Silent);
    let exec_requests = fake.execution_requests();
    let mut handle = run_execution_for_test(events, Box::new(fake.clone()));
    assert!(seen(&mut rx, 0, Duration::from_millis(400)).is_empty());
    assert_eq!(*exec_requests.lock().unwrap(), 0, "the open orders have not ended yet");

    fake.inject(ScriptedInbound::SnapshotEnd {
        snapshot: SnapshotRequest::OpenOrders,
        complete: true,
    });
    assert!(
        wait_until(Duration::from_secs(3), || *exec_requests.lock().unwrap() == 1),
        "now the executions are asked for"
    );
    assert_eq!(seen(&mut rx, 1, Duration::from_millis(300)), ["link:up"]);
    handle.detach();
}

/// The link is announced up ONCE: a later executions request (the stranded-fill sweep's) ending is
/// not a second learning.
#[test]
fn a_later_executions_request_ending_announces_nothing() {
    vike_log::test_init();
    let (events, mut rx) = event_channel(64);
    let mut fake = IbkrTransportFake::new().with_socket_identity();
    fake.script_socket_connect(101);
    let mut handle = run_execution_for_test(events, Box::new(fake.clone()));
    assert_eq!(seen(&mut rx, 1, Duration::from_millis(400)), ["link:up"]);
    fake.inject(ScriptedInbound::SnapshotEnd {
        snapshot: SnapshotRequest::Executions,
        complete: true,
    });
    assert!(seen(&mut rx, 0, Duration::from_millis(300)).is_empty());
    handle.detach();
}

/// A connection that never queues `Connected` (a script that predates the learning, and the cpapi
/// backend) announces no link-up: only a connection that learned says so.
#[test]
fn a_connection_that_learned_nothing_announces_nothing() {
    vike_log::test_init();
    let (events, mut rx) = event_channel(64);
    let mut fake = IbkrTransportFake::new();
    fake.script(ScriptedInbound::NextValidId(101));
    fake.script(ScriptedInbound::AccountsReady);
    let mut handle = run_execution_for_test(events, Box::new(fake.clone()));
    assert!(seen(&mut rx, 0, Duration::from_millis(400)).is_empty());
    handle.detach();
}

/// The death AFTER the connection learned is still announced once, as the link going down.
#[test]
fn the_death_of_a_learned_connection_is_announced_down_once() {
    vike_log::test_init();
    let (tx, mut rx) = event_channel(64);
    let events = tx.routed(
        vike_model::accounts::account_keys::AccountRef::from_word("ibkr#PAPER2").expect("a key"),
    );
    let mut fake = IbkrTransportFake::new().with_socket_identity();
    fake.script_socket_connect(101);
    let mut handle = run_execution_for_test(events, Box::new(fake.clone()));
    assert_eq!(seen(&mut rx, 1, Duration::from_millis(300)), ["link:up"]);
    fake.inject(ScriptedInbound::StreamDead { reason: "connection reset by peer".into() });
    fake.inject(ScriptedInbound::StreamDead { reason: "stream closed".into() });
    assert_eq!(seen(&mut rx, 1, Duration::from_millis(400)), ["link:down"], "once, not twice");
    handle.detach();
}

/// The route key the transition is stamped with is the account's.
#[test]
fn the_link_transitions_carry_the_accounts_route_key() {
    vike_log::test_init();
    let (tx, mut rx) = event_channel(64);
    let events = tx.routed(
        vike_model::accounts::account_keys::AccountRef::from_word("ibkr#PAPER2").expect("a key"),
    );
    let mut fake = IbkrTransportFake::new().with_socket_identity();
    fake.script_socket_connect(101);
    let mut handle = run_execution_for_test(events, Box::new(fake.clone()));
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut keys = Vec::new();
    while keys.is_empty() && Instant::now() < deadline {
        match rx.try_recv() {
            Ok(Ingest::TradeLink(u)) => {
                keys.push((u.up, u.route_key.to_string(), u.venue.to_string()))
            }
            Ok(_) => {}
            Err(_) => std::thread::sleep(Duration::from_millis(5)),
        }
    }
    assert_eq!(keys, vec![(true, "ibkr#PAPER2".to_string(), "ibkr".to_string())]);
    handle.detach();
}

/// **Review of W14b, test gap: a death folded INSIDE the readiness wait.** A submit that arrives before
/// the handshake completes waits for it; a stream that dies in that wait used to be folded without being
/// announced, so the host learned of it by a probe.
#[test]
fn a_death_inside_the_readiness_wait_is_announced_and_the_submit_is_rejected() {
    vike_log::test_init();
    let (events, mut rx) = event_channel(64);
    let mut fake = IbkrTransportFake::new();
    fake.script(ScriptedInbound::NextValidId(101)); // no AccountsReady: the handshake is incomplete
    let places = fake.place_calls();
    let mut handle = run_execution_for_test(events, Box::new(fake.clone()));

    handle.submit(&limit_order("order-client-id-early"), &table()).unwrap();
    std::thread::sleep(Duration::from_millis(150)); // the loop is in its readiness wait now
    fake.inject(ScriptedInbound::StreamDead { reason: "connection reset by peer".into() });

    let got = seen(&mut rx, 3, Duration::from_millis(500));
    assert_eq!(
        got,
        ["Submitted:order-client-id-early", "link:down", "Rejected:order-client-id-early"],
        "got {got:?}"
    );
    assert!(places.lock().unwrap().is_empty(), "nothing reached the transport");
    handle.detach();
}

/// Review of W14b, finding 9: the highest id was handed out twice (a second order took the first one's
/// live id, a MODIFY in IB's model). The id space spent, the intent is refused instead.
#[test]
fn when_the_id_space_is_spent_the_next_order_is_refused_not_placed_under_a_live_id() {
    vike_log::test_init();
    let (events, mut rx) = event_channel(64);
    let mut fake = IbkrTransportFake::new();
    fake.script(ScriptedInbound::NextValidId(i32::MAX));
    fake.script(ScriptedInbound::AccountsReady);
    let places = fake.place_calls();
    let mut handle = run_execution_for_test(events, Box::new(fake.clone()));

    handle.submit(&limit_order("order-client-id-last"), &table()).unwrap();
    handle.submit(&limit_order("order-client-id-after"), &table()).unwrap();
    let got = seen(&mut rx, 3, Duration::from_millis(500));
    assert_eq!(
        got,
        [
            "Submitted:order-client-id-last",
            "Submitted:order-client-id-after",
            "Rejected:order-client-id-after"
        ],
        "got {got:?}"
    );
    assert_eq!(places.lock().unwrap().as_slice(), &[i32::MAX], "MAX was used once");
    handle.detach();
}

/// A cancel of an id the connection does not know used to be a silent no-op. The caller believed the
/// order was being cancelled while it rested at IB. It now gets a NON-terminal `OrderCancelRejected`
/// naming the order client id, and nothing is sent.
#[test]
fn a_cancel_of_an_unknown_order_is_refused_loudly_not_dropped() {
    vike_log::test_init();
    let (events, mut rx_events) = event_channel(64);

    let mut fake = IbkrTransportFake::new();
    fake.script(ScriptedInbound::NextValidId(101));
    fake.script(ScriptedInbound::AccountsReady);
    let cancels = fake.cancel_calls();
    let mut handle = run_execution_for_test(events, Box::new(fake.clone()));

    handle
        .cancel(key("order-client-id-nobody-knows"), &table(), OrderCancelIntent::Unspecified)
        .unwrap();
    let got = drain(|| rx_events.try_recv().ok(), 1, Duration::from_secs(2));
    match got.as_slice() {
        [Event::OrderCancelRejected(r)] => {
            assert_eq!(r.order_client_id, key("order-client-id-nobody-knows"));
            assert_eq!(
                r.error.map(vike_errors::NestedError::written),
                RefusalIbkrOrder::UnknownOrder.checked_error(),
                "no venue order, and NOT sent: {r:?}"
            );
        }
        other => panic!("expected one non-terminal OrderCancelRejected, got {other:?}"),
    }
    assert!(cancels.lock().unwrap().is_empty(), "nothing reached the transport");
    handle.detach();
}

#[test]
fn a_modify_of_an_unknown_order_is_refused_loudly_not_dropped() {
    vike_log::test_init();
    let (events, mut rx_events) = event_channel(64);

    let mut fake = IbkrTransportFake::new();
    fake.script(ScriptedInbound::NextValidId(101));
    fake.script(ScriptedInbound::AccountsReady);
    let modifies = fake.modify_calls();
    let mut handle = run_execution_for_test(events, Box::new(fake.clone()));

    handle
        .modify(&limit_order("order-client-id-nobody-knows"), &table(), Some(5.0), Some(2.0))
        .unwrap();
    let got = drain(|| rx_events.try_recv().ok(), 1, Duration::from_secs(2));
    match got.as_slice() {
        [Event::OrderModifyRejected(r)] => {
            assert_eq!(r.order_client_id, key("order-client-id-nobody-knows"));
            assert_eq!(
                r.error.map(vike_errors::NestedError::written),
                RefusalIbkrOrder::UnknownOrder.checked_error(),
                "no venue order, NOT sent: {r:?}"
            );
        }
        other => panic!("expected one non-terminal OrderModifyRejected, got {other:?}"),
    }
    assert!(modifies.lock().unwrap().is_empty(), "nothing reached the transport");
    handle.detach();
}

/// The control: a cancel of an order this connection DID place is still sent and says nothing extra.
#[test]
fn a_cancel_of_a_known_order_is_sent_and_adds_no_advisory() {
    vike_log::test_init();
    let (events, mut rx_events) = event_channel(64);

    let mut fake = IbkrTransportFake::new();
    fake.script(ScriptedInbound::NextValidId(101));
    fake.script(ScriptedInbound::AccountsReady);
    fake.on_place_order(|order_id| {
        vec![ScriptedInbound::OrderStatus {
            order_id,
            order_ref: "order-client-id-known".into(),
            status: "Submitted".into(),
        }]
    });
    let cancels = fake.cancel_calls();
    let mut handle = run_execution_for_test(events, Box::new(fake.clone()));
    handle.submit(&limit_order("order-client-id-known"), &table()).unwrap();
    assert_eq!(
        drain(|| rx_events.try_recv().ok(), 2, Duration::from_secs(2)).len(),
        2,
        "Submitted + Accepted"
    );
    handle.cancel(key("order-client-id-known"), &table(), OrderCancelIntent::Unspecified).unwrap();
    assert!(wait_until(Duration::from_secs(3), || !cancels.lock().unwrap().is_empty()));
    assert_eq!(cancels.lock().unwrap().as_slice(), &[101]);
    let extra = drain(|| rx_events.try_recv().ok(), 1, Duration::from_millis(300));
    assert!(extra.is_empty(), "a known cancel adds no advisory, got {extra:?}");
    handle.detach();
}

/// The cpapi pump's resync keeps its old shape: `StreamResync` asks for both at once, rows are the bare
/// `OpenOrder` pair, and nothing is announced (the learning belongs to the socket's `Connected`).
#[test]
fn the_cpapi_style_resync_is_unchanged_and_announces_nothing() {
    vike_log::test_init();
    let (events, mut rx) = event_channel(64);
    let mut fake = IbkrTransportFake::new();
    fake.script(ScriptedInbound::NextValidId(101));
    fake.script(ScriptedInbound::AccountsReady);
    fake.on_request_open_orders(|| {
        vec![ScriptedInbound::OpenOrder { order_id: 55, order_ref: "order-client-id-old".into() }]
    });
    let opens = fake.open_order_requests();
    let execs = fake.execution_requests();
    let mut handle = run_execution_for_test(events, Box::new(fake.clone()));
    fake.inject(ScriptedInbound::StreamResync);
    assert!(wait_until(Duration::from_secs(3), || *opens.lock().unwrap() == 1
        && *execs.lock().unwrap() == 1));
    assert!(seen(&mut rx, 0, Duration::from_millis(300)).is_empty());
    handle.detach();
}

#[path = "ibkr_lifecycle/stream_death.rs"]
mod stream_death;

#[path = "ibkr_lifecycle/learning_review.rs"]
mod learning_review;
