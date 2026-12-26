//! Review 18 and W14f on a rebuilt connection: suspicious snapshots, recovered and untaught fills, commands that wait for the learning, foreign tagged orders.

use super::*;

// ---- review 18: R1 (the suspicious snapshot, the recovered fill), R5 (commands wait for the learning) ----

/// **R1.** The open orders came back, all tagged with an `orderRef`, NONE attributed to this client: either
/// they are all someone else's, or the decoder did not attribute our own. Either way the connection must not
/// claim to have learned: no executions replay, no link-up (the host keeps its hold).
#[test]
fn a_snapshot_of_tagged_foreign_rows_does_not_announce_the_link_up_nor_replay_executions() {
    vike_log::test_init();
    let (events, mut rx) = event_channel(64);
    let mut fake = IbkrTransportFake::new().with_socket_identity();
    fake.script_socket_connect(101);
    fake.on_request_open_orders(|| {
        vec![
            row_of(55, "order-client-id-ours-but-unattributed", 0, ""),
            row_of(56, "theirs", 3, FAKE_ACCOUNT),
        ]
    });
    let exec_requests = fake.execution_requests();
    let mut handle = run_execution_for_test(events, Box::new(fake.clone()));
    assert!(seen(&mut rx, 0, Duration::from_millis(500)).is_empty(), "no accept, no link-up");
    assert_eq!(*exec_requests.lock().unwrap(), 0);
    handle.detach();
}

/// Rows made by hand in TWS carry no `orderRef`: that is not suspicious, the connection learned (it has
/// nothing of its own to find), and says so.
#[test]
fn hand_made_rows_alone_still_let_the_connection_announce_the_link_up() {
    vike_log::test_init();
    let (events, mut rx) = event_channel(64);
    let mut fake = IbkrTransportFake::new().with_socket_identity();
    fake.script_socket_connect(101);
    fake.on_request_open_orders(|| {
        vec![row_of(0, "", 0, FAKE_ACCOUNT), row_of(-4, "", 0, FAKE_ACCOUNT)]
    });
    let mut handle = run_execution_for_test(events, Box::new(fake.clone()));
    assert_eq!(seen(&mut rx, 1, Duration::from_millis(500)), ["link:up"]);
    handle.detach();
}

/// **R1, the recovery.** A fill the outage swallowed, for an order that is no longer open: the replay carries
/// it with our client id and our `orderRef`, nothing else explains it, and the host taught its symbol, so it is
/// recovered as a PARTIAL. An execution of ANOTHER client's order is not.
#[test]
fn a_fill_the_outage_swallowed_is_recovered_by_its_order_ref_as_a_partial() {
    vike_log::test_init();
    let (events, mut rx) = event_channel(64);
    let mut fake = IbkrTransportFake::new().with_socket_identity();
    fake.script_socket_connect(101);
    fake.on_request_executions(|| {
        let mut rows = fill_of(900, "order-client-id-old", "old1", 25.0);
        let mut theirs = fill_of(901, "theirs", "their1", 3.0);
        if let ScriptedInbound::ExecutionOf { client_id, .. } = &mut theirs[0] {
            *client_id = 3;
        }
        rows.extend(theirs);
        rows
    });
    let mut handle = client_for_test(events, Box::new(fake.clone()));
    handle.adopt_restored(&[RestoredOrder::new(key("order-client-id-old"), "AAPL")], &table());
    assert_eq!(
        seen(&mut rx, 2, Duration::from_millis(500)),
        ["PartiallyFilled:order-client-id-old", "link:up"],
        "recovered as a partial, with no accept invented for an order the venue no longer holds (F4); the other client's execution is not"
    );
    handle.detach();
}

/// **A replayed execution of an order nobody taught the connection never leaves the bridge.** After every
/// rebuild IB replays the day's executions of our client id; the overnight ones name the instrument
/// `AAPL.IBEOS.USD` (measured), not the `AAPL` the engine mounts (decision 0290). An untaught finished order's
/// fill could carry only that echo, so it is dropped HERE (nothing on the lane: no bare `Fill`, no wrapper),
/// and the reconcile pass is what reports a fill the engine never booked. The taught order beside it is
/// recovered under the TAUGHT symbol, unchanged.
#[test]
fn a_replayed_execution_of_an_order_nobody_taught_never_leaves_the_bridge() {
    vike_log::test_init();
    let (events, mut rx) = event_channel(64);
    let mut fake = IbkrTransportFake::new().with_socket_identity();
    fake.script_socket_connect(101);
    fake.on_request_executions(|| {
        let mut rows = Vec::new();
        for (order_id, order_client_id, exec_id) in
            [(900, "order-client-id-taught", "t1"), (901, "order-client-id-untaught", "u1")]
        {
            let mut pair = fill_of(order_id, order_client_id, exec_id, 25.0);
            if let ScriptedInbound::ExecutionOf { symbol, .. } = &mut pair[0] {
                *symbol = "AAPL.IBEOS.USD".into();
            }
            rows.extend(pair);
        }
        rows
    });
    let mut handle = client_for_test(events, Box::new(fake.clone()));
    handle.adopt_restored(&[RestoredOrder::new(key("order-client-id-taught"), "AAPL")], &table());

    let (mut fills, mut lifecycle) = (Vec::new(), Vec::new());
    let began = Instant::now();
    let mut last = began;
    // Until the two lifecycle words came (the link-up is the last), as `seen` reads, then a quiet 500 ms.
    while (lifecycle.len() < 2 && began.elapsed() < ARRIVE_WITHIN)
        || last.elapsed() < Duration::from_millis(500)
    {
        match rx.try_recv() {
            Ok(Ingest::Event(Event::Fill(f))) => {
                last = Instant::now();
                fills.push(format!("{}@{}", table().display(f.order_client_id), f.symbol));
            }
            Ok(Ingest::Event(event)) => {
                last = Instant::now();
                lifecycle.push(word(&event));
            }
            Ok(Ingest::TradeLink(u)) => {
                last = Instant::now();
                lifecycle.push(format!("link:{}", if u.up { "up" } else { "down" }));
            }
            Ok(_) => {}
            Err(_) => std::thread::sleep(Duration::from_millis(5)),
        }
    }
    assert_eq!(fills, ["order-client-id-taught@AAPL"], "the untaught order books nothing");
    assert_eq!(
        lifecycle,
        ["PartiallyFilled:order-client-id-taught", "link:up"],
        "and has no lifecycle event either; the link still comes up"
    );
    handle.detach();
}

/// **An OPEN, partly filled order nobody taught emits no fill after a rebuild; its taught twin does.** The venue lists
/// two working orders of ours, 4 of 10 filled each, and replays the executions the engine already folded, under the
/// overnight venue's name for the instrument. Both are rebound and announced accepted. The taught one's replayed fill
/// is a partial under the TAUGHT symbol; the other's leaves nothing on the lane (no bare `Fill`, no wrapper), and it
/// is still managed under IB's own id (a cancel reaches the transport) and still cancels.
#[test]
fn an_open_partly_filled_order_nobody_taught_emits_no_fill_and_its_taught_twin_does() {
    vike_log::test_init();
    let (events, mut rx) = event_channel(64);
    let mut fake = IbkrTransportFake::new().with_socket_identity();
    fake.script_socket_connect(101);
    fake.on_request_open_orders(|| {
        ["order-client-id-untaught", "order-client-id-taught"]
            .into_iter()
            .zip([105, 106])
            .map(|(order_client_id, id)| {
                let mut row = ScriptedInbound::venue_order(id, order_client_id, 10.0);
                if let ScriptedInbound::VenueOrder { filled_qty, .. } = &mut row {
                    *filled_qty = 4.0;
                }
                row
            })
            .collect()
    });
    fake.on_request_executions(|| {
        let mut rows = Vec::new();
        for (order_id, order_client_id, exec_id) in
            [(105, "order-client-id-untaught", "u1"), (106, "order-client-id-taught", "t1")]
        {
            let mut pair = fill_of(order_id, order_client_id, exec_id, 4.0);
            if let ScriptedInbound::ExecutionOf { symbol, .. } = &mut pair[0] {
                *symbol = "AAPL.IBEOS.USD".into();
            }
            rows.extend(pair);
        }
        rows
    });
    let cancels = fake.cancel_calls();
    let mut handle = client_for_test(events, Box::new(fake.clone()));
    handle.adopt_restored(&[RestoredOrder::new(key("order-client-id-taught"), "AAPL")], &table());

    let (mut fills, mut lifecycle) = (Vec::new(), Vec::new());
    let began = Instant::now();
    let mut last = began;
    // Until the four lifecycle words came (the link-up is the last), as `seen` reads, then a quiet 500 ms.
    while (lifecycle.len() < 4 && began.elapsed() < ARRIVE_WITHIN)
        || last.elapsed() < Duration::from_millis(500)
    {
        match rx.try_recv() {
            Ok(Ingest::Event(Event::Fill(f))) => {
                last = Instant::now();
                fills.push(format!("{}@{}", table().display(f.order_client_id), f.symbol));
            }
            Ok(Ingest::Event(event)) => {
                last = Instant::now();
                lifecycle.push(word(&event));
            }
            Ok(Ingest::TradeLink(u)) => {
                last = Instant::now();
                lifecycle.push(format!("link:{}", if u.up { "up" } else { "down" }));
            }
            Ok(_) => {}
            Err(_) => std::thread::sleep(Duration::from_millis(5)),
        }
    }
    assert_eq!(
        fills,
        ["order-client-id-taught@AAPL"],
        "only the taught order's fill leaves the bridge"
    );
    assert_eq!(
        lifecycle,
        [
            "Accepted:order-client-id-untaught",
            "Accepted:order-client-id-taught",
            "PartiallyFilled:order-client-id-taught",
            "link:up"
        ],
        "both are announced; the untaught one has no partial"
    );

    // The untaught order is still managed: its cancel goes out under IB's own id.
    handle
        .cancel(key("order-client-id-untaught"), &table(), OrderCancelIntent::Unspecified)
        .unwrap();
    assert!(wait_until(Duration::from_secs(3), || !cancels.lock().unwrap().is_empty()));
    assert_eq!(cancels.lock().unwrap().as_slice(), &[105]);
    handle.detach();
}

/// **R5.** A submit that arrives while the connection is still learning waits (bounded) for the learning
/// to finish: it would otherwise rest on an id the venue may already use.
#[test]
fn a_submit_during_the_learning_waits_for_it_to_finish() {
    vike_log::test_init();
    let (events, mut rx) = event_channel(64);
    let mut fake = IbkrTransportFake::new().with_socket_identity();
    fake.script_socket_connect(101);
    fake.open_orders_end(SnapshotMode::Silent);
    let places = fake.place_calls();
    let mut handle = run_execution_for_test(events, Box::new(fake.clone()));
    std::thread::sleep(Duration::from_millis(100));

    handle.submit(&limit_order("order-client-id-new"), &table()).unwrap();
    std::thread::sleep(Duration::from_millis(400));
    assert!(places.lock().unwrap().is_empty(), "not placed while the open orders are unknown");

    // The venue lists a resting order of ours at id 106, then ends the snapshot.
    fake.inject(ScriptedInbound::venue_order(106, "order-client-id-rested", 10.0));
    fake.inject(ScriptedInbound::SnapshotEnd {
        snapshot: SnapshotRequest::OpenOrders,
        complete: true,
    });
    assert!(wait_until(Duration::from_secs(3), || !places.lock().unwrap().is_empty()));
    assert_eq!(
        places.lock().unwrap().as_slice(),
        &[107],
        "placed after the learning, ABOVE the resting order's id"
    );
    let got = seen(&mut rx, 1, Duration::from_millis(300));
    assert!(got.contains(&"Submitted:order-client-id-new".to_string()), "{got:?}");
    handle.detach();
}

/// A cancel of an order client id the connection does not know yet waits for the learning, then goes out under IB's id.
#[test]
fn a_cancel_during_the_learning_waits_and_then_reaches_the_order_the_venue_listed() {
    vike_log::test_init();
    let (events, mut rx) = event_channel(64);
    let mut fake = IbkrTransportFake::new().with_socket_identity();
    fake.script_socket_connect(101);
    fake.open_orders_end(SnapshotMode::Silent);
    let cancels = fake.cancel_calls();
    let mut handle = run_execution_for_test(events, Box::new(fake.clone()));
    std::thread::sleep(Duration::from_millis(100));

    handle.cancel(key("order-client-id-rested"), &table(), OrderCancelIntent::Unspecified).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    assert!(cancels.lock().unwrap().is_empty());
    fake.inject(ScriptedInbound::venue_order(105, "order-client-id-rested", 10.0));
    fake.inject(ScriptedInbound::SnapshotEnd {
        snapshot: SnapshotRequest::OpenOrders,
        complete: true,
    });
    assert!(wait_until(Duration::from_secs(3), || !cancels.lock().unwrap().is_empty()));
    assert_eq!(cancels.lock().unwrap().as_slice(), &[105]);
    let got = seen(&mut rx, 0, Duration::from_millis(300));
    assert!(!got.iter().any(|w| w.starts_with("CancelRejected")), "no refusal: {got:?}");
    handle.detach();
}

// ---- W14f, finding 2: one foreign TAGGED order must not block all trading ----

/// A hand-typed note in TWS (the account decoded, client id 0), another API client's tagged order and an order
/// of ours in ANOTHER account are somebody else's orders, not a blind decoder: the connection learns, announces
/// the link up and takes the next submit. (One such row used to fail the learning for good: no link-up, and every
/// submit refused for the life of the process.)
#[test]
fn foreign_orders_whose_owner_decoded_do_not_block_the_connection() {
    vike_log::test_init();
    let (events, mut rx) = event_channel(64);
    let mut fake = IbkrTransportFake::new().with_socket_identity();
    fake.script_socket_connect(101);
    fake.on_request_open_orders(|| {
        vec![
            row_of(0, "hedge-note", 0, FAKE_ACCOUNT),
            row_of(56, "theirs", 3, FAKE_ACCOUNT),
            row_of(
                57,
                "order-client-id-elsewhere",
                vike_ibkr::testing::FAKE_CLIENT_ID,
                "DU9999999",
            ),
        ]
    });
    let places = fake.place_calls();
    let mut handle = run_execution_for_test(events, Box::new(fake.clone()));
    assert_eq!(seen(&mut rx, 1, Duration::from_millis(500)), ["link:up"]);
    handle.submit(&limit_order("order-client-id-new"), &table()).unwrap();
    assert!(
        wait_until(Duration::from_secs(3), || !places.lock().unwrap().is_empty()),
        "the next submit is placed"
    );
    assert_eq!(places.lock().unwrap().as_slice(), &[101], "no foreign row moved the id counter");
    handle.detach();
}

/// The shape a BLIND decoder gives every row (client id 0, no account, an order-client-id-shaped ref) is still not a learned
/// venue: no link-up, no executions replay, and the submit is refused with words, not placed.
#[test]
fn rows_with_nothing_decoded_are_still_a_blind_decoder() {
    vike_log::test_init();
    let (events, mut rx) = event_channel(64);
    let mut fake = IbkrTransportFake::new().with_socket_identity();
    fake.script_socket_connect(101);
    fake.on_request_open_orders(|| {
        vec![row_of(55, "order-client-id-a", 0, ""), row_of(56, "order-client-id-b", 0, "")]
    });
    let places = fake.place_calls();
    let exec_requests = fake.execution_requests();
    let mut handle = run_execution_for_test(events, Box::new(fake.clone()));
    assert!(seen(&mut rx, 0, Duration::from_millis(500)).is_empty(), "no accept, no link-up");
    handle.submit(&limit_order("order-client-id-new"), &table()).unwrap();
    let got = seen(&mut rx, 2, Duration::from_millis(400));
    assert_eq!(got, ["Submitted:order-client-id-new", "Rejected:order-client-id-new"], "{got:?}");
    assert!(places.lock().unwrap().is_empty(), "nothing was placed");
    assert_eq!(*exec_requests.lock().unwrap(), 0);
    handle.detach();
}
