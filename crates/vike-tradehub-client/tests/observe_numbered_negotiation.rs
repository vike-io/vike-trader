//! The observe stream is NUMBERED, whatever the node advertises (protocol 6, decision 0323's amendment): a reader
//! subscribes with the one subscription, asks for no form, and reads only numbers declared on the connection; a whole
//! frame of WORDS (what a node before protocol 6 sent a subscriber that did not ask) is never read as state, it ends
//! the link. The one-shot snapshot reads its self-contained numbered reply. The real handshake against the scripted
//! node, which records every frame a client sends.

use std::time::{Duration, Instant};

use vike_tradehub_client::observe_names::NamesOut;
use vike_tradehub_client::observe_patch;
use vike_tradehub_client::proto::{
    FEATURE_OBSERVE_COMPRESSED, ObserveSubscriptionWire, Request, Response, SnapshotPatchWire,
};
use vike_tradehub_client::test_support::fake_node::{features, scripted_node};
use vike_tradehub_client::wire::CoreSnapshotWire;
use vike_tradehub_client::{TradehubCoreHandle, snapshot_once};

const KEY: &[u8] = b"DUMMY-observe-key-for-the-numbered-negotiation";

/// What a client asked a node that answers its subscription with one whole frame, in numbers (`numbered`, its names
/// declared inside it) or in words, and the sequence the client holds afterwards.
fn subscribed_to_a_node_sending(numbered: bool) -> (Vec<String>, u64) {
    let (addr, names) =
        scripted_node(KEY, features(&["observe", FEATURE_OBSERVE_COMPRESSED]), move |request| {
            let name = match request {
                Request::SubscribeWith(ObserveSubscriptionWire { compressed, .. }) => {
                    format!("subscribe-with compressed={compressed}")
                }
                other => format!("{other:?}"),
            };
            let mut frame = CoreSnapshotWire::empty();
            frame.sequence = 7;
            let (patch, names) = if numbered {
                let mut out = NamesOut::new(7, std::sync::Arc::default());
                let (tree, names) = out.write(&vike_order_sessions::test_support::table(), || {
                    observe_patch::whole(&frame)
                });
                (tree.expect("a tree"), names.map(Box::new))
            } else {
                (serde_json::to_value(&frame).expect("a tree of words"), None)
            };
            let whole = SnapshotPatchWire { frame: 1, base: None, patch, names };
            (name, Response::SnapshotPatch(Box::new(whole)))
        });
    let handle = TradehubCoreHandle::connect(addr, KEY).expect("the real handshake");
    let deadline = Instant::now() + Duration::from_secs(3);
    while handle.snapshot().sequence != 7 && handle.is_connected() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    let sequence = handle.snapshot().sequence;
    drop(handle);
    (names.recv_timeout(Duration::from_secs(5)).expect("the node's record"), sequence)
}

#[test]
fn a_reader_reads_numbers_alone_and_a_frame_of_words_is_never_its_state() {
    let numbers = subscribed_to_a_node_sending(true);
    assert_eq!(numbers, (vec!["subscribe-with compressed=true".to_string()], 7));
    let words = subscribed_to_a_node_sending(false);
    assert_eq!(words.0, ["subscribe-with compressed=true"], "the same subscription");
    assert_eq!(words.1, 0, "a frame of words is never read as the node's state");
}

/// **The one-shot snapshot reads its reply in numbers** (protocol 6: `Response::SnapshotFrame` is self-contained, its
/// names beside its tree): the plain `Snapshot` is asked, and the node's state reads back.
#[test]
fn a_one_shot_snapshot_reads_its_numbered_reply() {
    let (addr, names) = scripted_node(KEY, features(&["observe"]), |request| {
        let mut frame = CoreSnapshotWire::empty();
        frame.sequence = 9;
        frame.symbol = "BTCUSDT".into();
        match request {
            Request::Snapshot => ("Snapshot".into(), Response::SnapshotFrame(Box::new(frame))),
            other => panic!("not a one-shot read: {other:?}"),
        }
    });
    let snapshot = snapshot_once(addr, KEY).expect("the snapshot");
    assert_eq!((snapshot.sequence, snapshot.symbol.as_str()), (9, "BTCUSDT"));
    assert_eq!(
        names.recv_timeout(Duration::from_secs(5)).expect("the node's record"),
        ["Snapshot"]
    );
}
