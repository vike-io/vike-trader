//! **The numbered stream through the writer** (decision 0323, `vike_tradehub_client::observe_names`; the one form of
//! protocol 6): a whole frame says the process and a patch does not; a resync's whole frame is told whole again; over a
//! real stream every reader is told names and reads numbers; and the one-shot reads answer in numbers, self-contained.

use super::*;

/// **Every whole frame says the process, a patch never, and the names come as the orders do**: the run of
/// `msgpack_rebuilds_the_very_state_json_rebuilds_over_a_long_run` over a node whose orders arrive, fill and end, each
/// writer's declarations counted.
#[test]
fn the_names_come_as_the_orders_do_and_only_a_whole_frame_says_the_process() {
    for connection in [BodyCodec::Json, BodyCodec::Msgpack] {
        // Each connection from a node at its start, so its later frames bring names its first did not hold.
        let mut node = Synthetic::new(4, 7).with_ended_orders(20);
        let mut push = push_of(connection, false, false, None);
        let mut receiver = ObserveReceiver::default();
        let mut declarations = 0;
        for step in 0..400u64 {
            let snap = node.step();
            if !step.is_multiple_of(1 + step % 4) {
                continue;
            }
            let published = published_of(&snap);
            let frame = push.frame(&published, |_| Vec::new()).expect("framed");
            let body = read_frame_raw(&mut &frame[..]).expect("a whole frame");
            let response = decode_response(&body, connection).expect("decodes");
            let Response::SnapshotPatch(patch) = &response else { panic!("not a patch") };
            declarations += usize::from(patch.names.is_some());
            let said = patch.names.as_ref().and_then(|names| names.process);
            if patch.base.is_none() {
                assert_eq!(said, Some(PROCESS), "{connection:?}: a whole frame says the process");
            } else {
                assert_eq!(said, None, "{connection:?}: a patch says no process");
            }
            let Received::Snapshot(rebuilt) = receiver.receive(response) else {
                panic!("{connection:?}: publish {} rebuilt no state", snap.sequence)
            };
            assert_eq!(read_words(&rebuilt), published_words(&published), "{connection:?}");
        }
        assert!(
            declarations > 1,
            "{connection:?}: the names came with the orders ({declarations} declarations)"
        );
    }
}

/// **Over a real stream every reader is told its names and reads numbers, and all hold the node's state.** Compression
/// on: a JSON subscriber and a msgpack one, and the real client handle; every whole frame either is sent says this
/// process, and every state each one holds is the publisher's own.
#[test]
fn over_a_real_stream_every_reader_reads_numbers_and_holds_the_state() {
    vike_log::test_init();
    let mut node = Synthetic::new(3, 4);
    let cell = Arc::new(ArcSwap::from_pointee(node.step()));
    let compressed = ObserverStream { frames_per_second: 0, compression: true };
    let (publisher, addr) = spawn_node(Arc::clone(&cell), compressed);
    let mut json = RawSubscriber::connect(addr, &asked(true, true));
    let mut msgpack = RawSubscriber::connect_in(addr, &asked(true, true), BodyCodec::Msgpack);
    let handle = vike_tradehub_client::TradehubCoreHandle::connect(addr, OBSERVE_KEY)
        .expect("the real client");
    let mut framed: BTreeMap<u64, Vec<u8>> = BTreeMap::new();
    for _ in 0..20 {
        publish_recorded(&cell, &publisher, &mut node, &mut framed);
    }
    let process = Some(vike_tradehub_client::observe_names::process());
    for (who, subscriber) in [("json", &mut json), ("msgpack", &mut msgpack)] {
        let frames = subscriber.until(node.sequence);
        assert!(frames.len() >= 2, "{who}: {} frames", frames.len());
        check(who, &frames, &framed);
        assert!(subscriber.declarations >= 1, "{who}: told its names");
        assert!(
            !subscriber.processes.is_empty()
                && subscriber.processes.iter().all(|said| *said == process),
            "{who}: every whole frame says this process: {:?}",
            subscriber.processes
        );
    }
    let deadline = Instant::now() + PATIENCE;
    while handle.snapshot().sequence != node.sequence {
        assert!(handle.is_connected(), "the real client's link ended");
        assert!(Instant::now() < deadline, "the handle never read {}", node.sequence);
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        Some(&read_words(&handle.snapshot())),
        framed.get(&node.sequence),
        "the client handle holds the node's state"
    );
    publisher.shutdown();
}

/// **A resync's whole frame is told whole again**: after the reader asks, the writer's next frame is whole and the
/// declaration inside it says the process and names every entry it uses, so a FRESH reader told only that frame
/// rebuilds the state. The patch between carries no process.
#[test]
fn a_numbered_resync_tells_its_whole_frame_whole_again() {
    let mut node = Synthetic::new(2, 3).with_ended_orders(5);
    let mut push = push_of(BodyCodec::Msgpack, false, false, None);
    let write = |push: &mut ObserverPush, published: &Arc<PublishedFrame>| {
        let bytes = push.frame(published, |_| Vec::new()).expect("framed");
        let body = read_frame_raw(&mut &bytes[..]).expect("a whole frame");
        decode_response(&body, BodyCodec::Msgpack).expect("decodes")
    };
    let says_process = |sent: &Response| match sent {
        Response::SnapshotPatch(p) => p.names.as_ref().and_then(|names| names.process),
        other => panic!("a patch frame a write: {other:?}"),
    };
    let first = write(&mut push, &published_of(&node.step()));
    assert_eq!(says_process(&first), Some(PROCESS), "the first frame says the process");
    let second = write(&mut push, &published_of(&node.step()));
    assert_eq!(says_process(&second), None, "a patch says no process");
    push.resync();
    let third = published_of(&node.step());
    let sent = write(&mut push, &third);
    assert_eq!(says_process(&sent), Some(PROCESS), "a resync's frame says the process again");
    let Response::SnapshotPatch(whole) = &sent else { unreachable!("checked above") };
    assert_eq!(whole.base, None, "a resync's frame is whole");
    let Received::Snapshot(rebuilt) = ObserveReceiver::default().receive(sent) else {
        panic!("a fresh reader told only the resync's declaration rebuilt no state")
    };
    assert_eq!(read_words(&rebuilt), published_words(&third));
}

/// The real publisher over `cell` with `status`'s identity and mount rows, served by the real server on an ephemeral
/// loopback port.
fn spawn_node_with(
    cell: Arc<ArcSwap<CoreSnapshot>>,
    status: vike_tradehub_client::wire::StrategyStatusWire,
) -> (PublisherHandle, SocketAddr) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral loopback");
    let addr = listener.local_addr().expect("resolve assigned port");
    let publisher =
        publish::spawn_with_mounts(cell, Some(status.identity), status.mounts, Vec::new());
    let keys = HubKeys::new(OBSERVE_KEY.to_vec(), CONTROL_KEY.to_vec());
    let served = publisher.clone();
    thread::spawn(move || {
        let _ = serve_with_link_policy(
            listener,
            served,
            keys,
            None,
            ControlLimitsConfig::default(),
            None,
            None,
            None,
            LinkPolicy::PRODUCTION,
        );
    });
    (publisher, addr)
}

/// `wire` without the readings a node stamps at each ask (its clock, its uptime, an order's age, its log lines), so two
/// asks of one state compare.
fn steady(mut wire: CoreSnapshotWire) -> CoreSnapshotWire {
    wire.published_ms = 0;
    wire.uptime_ms = None;
    wire.log_lines = None;
    wire.journal = None;
    for order in &mut wire.orders {
        order.age_ms = None;
    }
    wire
}

/// **The one-shot reads answer in numbers, self-contained, and read back alike in every codec**, against the real node:
/// the strategy status and the snapshot each asked in JSON and in msgpack on one connection, each reply's tree holding a
/// word as its number beside its own declaration; and the real client's `strategy_status` and `snapshot_once` read the
/// same answers.
#[test]
fn the_one_shot_reads_answer_in_numbers_and_read_back_alike_in_every_codec() {
    vike_log::test_init();
    let mut node = Synthetic::new(2, 4);
    for _ in 0..6 {
        node.step();
    }
    let cell = Arc::new(ArcSwap::from_pointee(node.step()));
    let canned = vike_tradehub_client::test_support::strategy_node::canned_status();
    let (publisher, addr) = spawn_node_with(Arc::clone(&cell), canned);
    let mut stream = authed(addr);
    let ask = |stream: &mut TcpStream, codec: BodyCodec, request: &Request| -> Vec<u8> {
        write_frame_as(stream, codec, request).expect("ask");
        read_frame_raw(stream).expect("an answer")
    };
    let (mut statuses, mut snapshots) = (Vec::new(), Vec::new());
    for codec in [BodyCodec::Json, BodyCodec::Msgpack] {
        let body = ask(&mut stream, codec, &Request::StrategyStatus);
        let tree: serde_json::Value = decode_body(&body).expect("a tree");
        let reply = &tree["StrategyStatus"];
        assert!(
            reply["status"]["identity"]["strategy"].is_u64(),
            "{codec:?}: a word is its number"
        );
        assert!(reply["names"].is_object(), "{codec:?}: its own declaration beside it");
        let Response::StrategyStatus(status) = decode_response(&body, codec).expect("decodes")
        else {
            panic!("{codec:?}: no status")
        };
        statuses.push(*status);

        let body = ask(&mut stream, codec, &Request::Snapshot);
        let tree: serde_json::Value = decode_body(&body).expect("a tree");
        assert!(
            tree["SnapshotFrame"]["frame"]["symbol"].is_u64(),
            "{codec:?}: a word is its number"
        );
        let Response::SnapshotFrame(wire) = decode_response(&body, codec).expect("decodes") else {
            panic!("{codec:?}: no snapshot")
        };
        snapshots.push(steady(*wire));
    }
    assert_eq!(statuses[0], statuses[1], "the status reads back alike in both codecs");
    assert_eq!(snapshots[0], snapshots[1], "the snapshot reads back alike in both codecs");
    let read = vike_tradehub_client::strategy_status(addr, OBSERVE_KEY).expect("the real client");
    assert_eq!(read, statuses[0], "the real client reads the same status");
    let snap = vike_tradehub_client::snapshot_once(addr, OBSERVE_KEY).expect("the real client");
    assert_eq!(snap.sequence, node.sequence);
    publisher.shutdown();
}
