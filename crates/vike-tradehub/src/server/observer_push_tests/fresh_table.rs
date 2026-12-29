//! **The node frames every snapshot inside its core's order table** (the observe typed-wire spec's §2.5; PR 2 wave 2):
//! each node path that serializes a frame, over a snapshot whose `order_sessions` is a FRESH table (never the test
//! table): the writer's whole frame and its patch (`ObserverPush::frame`), over a real stream in JSON and msgpack, and the
//! one-shot `Request::Snapshot` reply. Outside a scope a key's codec falls back to the reader's table, which in a
//! production node is empty and in a test is the test table, so a path that lost its scope declares `""` or another id
//! here, never the text below. A reader translates each declared key into its own table, and the state it rebuilds,
//! serialized outside any scope, writes the texts the node declared.

use super::*;
use serde_json::Value;
use vike_order_sessions::OrderSessions;

const ORDER: &str = "fresh-order-1";
const ORDER_2: &str = "fresh-order-2";
const HELD: &str = "fresh-held-1";
const EMULATED: &str = "fresh-chase-1";
const CHILD: &str = "fresh-child-1";
const CHILD_2: &str = "fresh-child-2";
const OPERATOR: &str = "fresh-operator-1";
const ARM: &str = "fresh-arm-1";
const OPERATOR_STOP: &str = "fresh-operator-2";

/// A snapshot whose every order key is `sessions`'s: an order, a held exit of it, a working emulated order with its
/// child, an armed core-held stop and a recent-events twin naming the order. `later` adds a second order and moves the
/// emulated order onto its next child, what a patch then carries.
fn fresh_snapshot(sessions: &Arc<OrderSessions>, sequence: u64, later: bool) -> CoreSnapshot {
    let key = |text: &str| sessions.parse(text);
    let mut snap =
        CoreSnapshot::empty("binance", "SYMBOL0USDT", vike_order_sessions::test_support::table());
    snap.order_sessions = sessions.clone();
    snap.sequence = sequence;
    let resting = |id: &str| {
        Arc::new(OrderView { order_client_id: key(id), ..order("", OrderStatus::Accepted) })
    };
    snap.orders = if later { vec![resting(ORDER), resting(ORDER_2)] } else { vec![resting(ORDER)] };
    snap.held_exits = vec![vike_execution::OrderHeldView {
        order_client_id: key(HELD),
        venue: vike_model::Venue::Binance.into(),
        symbol: "SYMBOL0USDT".into(),
        side: -1,
        qty: 0.25,
        order_type: vike_model::OrderType::Limit,
        price: Some(110.0),
        trigger_price: None,
        parent_order_id: Some(key(ORDER)),
        account: None,
        release: None,
        waiting_says: None,
        attributes: None,
        trail_percent: None,
        adjust: None,
        display_quantity: None,
        reduce_only: false,
        mount: None,
    }];
    snap.emulated_orders = vec![vike_execution::OrderEmulationView {
        id: key(EMULATED),
        venue: vike_model::Venue::Binance.into(),
        account: None,
        symbol: "SYMBOL0USDT".into(),
        side: 1,
        qty: 1.0,
        kind: Some(vike_execution::OrderEmulationViewKind::Chase),
        reduce_only: false,
        trigger: None,
        price: None,
        trail: None,
        peg: None,
        display_quantity: None,
        filled: 0.0,
        average_price: 0.0,
        child: Some(key(if later { CHILD_2 } else { CHILD })),
        waiting_says: None,
        rearms: 0,
        held: false,
        order_client_id: Some(key(OPERATOR)),
        mount: None,
    }];
    snap.core_held_stops = vec![vike_execution::OrderEmulationStopView {
        arm_id: key(ARM),
        venue: vike_model::Venue::Binance,
        symbol: "SYMBOL0USDT".into(),
        route_key: vike_execution::testing::account_key("binance"),
        side: -1,
        qty: 0.25,
        trigger_price: 90.0,
        held: false,
        rearms: 0,
        order_client_id: Some(key(OPERATOR_STOP)),
    }];
    snap.recent_notes = Some(vike_execution::RecentNotes {
        sessions: sessions.clone(),
        notes: [vike_execution::RecentNoteView {
            sequence: 1,
            line: vike_execution::RecentLine::Order {
                kind: vike_model::events::EventKind::OrderCancelRejected,
                order_client_id: key(ORDER),
                error: None,
            },
        }]
        .into(),
    });
    snap
}

/// Every order id `frame` (a `CoreSnapshotWire` as JSON) carries, as `list.field=text`, in frame order.
fn ids(frame: &Value) -> Vec<String> {
    const FIELDS: [(&str, &[&str]); 5] = [
        ("orders", &["order_client_id"]),
        ("held_exits", &["order_client_id", "parent_order_id"]),
        ("emulated_orders", &["id", "child", "order_client_id"]),
        ("core_held_stops", &["arm_id", "order_client_id"]),
        ("recent_notes", &["order_client_id"]),
    ];
    let mut ids = Vec::new();
    for (list, fields) in FIELDS {
        for row in frame[list].as_array().into_iter().flatten() {
            for field in fields {
                ids.push(format!("{list}.{field}={}", row[field].as_str().unwrap_or("<no text>")));
            }
        }
    }
    ids
}

/// [`ids`] of [`fresh_snapshot`]`(_, _, later)`: the texts the fresh table holds.
fn want(later: bool) -> Vec<String> {
    let mut want = vec![format!("orders.order_client_id={ORDER}")];
    if later {
        want.push(format!("orders.order_client_id={ORDER_2}"));
    }
    want.extend([
        format!("held_exits.order_client_id={HELD}"),
        format!("held_exits.parent_order_id={ORDER}"),
        format!("emulated_orders.id={EMULATED}"),
        format!("emulated_orders.child={}", if later { CHILD_2 } else { CHILD }),
        format!("emulated_orders.order_client_id={OPERATOR}"),
        format!("core_held_stops.arm_id={ARM}"),
        format!("core_held_stops.order_client_id={OPERATOR_STOP}"),
        format!("recent_notes.order_client_id={ORDER}"),
    ]);
    want
}

/// **The subscription's frames and the one-shot reply declare each key of a fresh table as its text.** A subscriber in
/// JSON and one in msgpack each rebuild a state whose keys say the texts the node's table holds; a `Request::Snapshot` in
/// each codec is answered by `snapshot_frame_now` (`frame_snapshot`), which reads back to the same texts.
#[test]
fn the_publishers_frame_and_the_snapshot_reply_write_each_key_of_a_fresh_table_as_its_text() {
    vike_log::test_init();
    let sessions = Arc::new(OrderSessions::new());
    let cell = Arc::new(ArcSwap::from_pointee(fresh_snapshot(&sessions, 1, false)));
    let (publisher, addr) = spawn_node(Arc::clone(&cell), ObserverStream::default());
    for (n, codec) in [BodyCodec::Json, BodyCodec::Msgpack].into_iter().enumerate() {
        let mut subscriber = RawSubscriber::connect_in(addr, &asked(false, false), codec);
        // A publish after it subscribed, so a frame comes whatever the publisher sends a newcomer.
        cell.store(Arc::new(fresh_snapshot(&sessions, 2 + n as u64, false)));
        let (bytes, wire) = subscriber.next();
        assert_eq!(BodyCodec::of(&bytes[4..]), codec, "written in the subscription's codec");
        let tree = serde_json::to_value(&wire).expect("a tree");
        assert_eq!(ids(&tree), want(false), "the subscription's frame in {codec:?}");
    }
    let mut stream = authed(addr);
    for codec in [BodyCodec::Json, BodyCodec::Msgpack, BodyCodec::MsgpackLz4] {
        write_frame_as(&mut stream, codec, &Request::Snapshot).expect("ask");
        let body = read_frame_raw(&mut stream).expect("the reply");
        let Ok(Response::SnapshotFrame(wire)) = decode_body(&body) else { panic!("no snapshot") };
        let tree = serde_json::to_value(&*wire).expect("a tree");
        assert_eq!(ids(&tree), want(false), "the one-shot reply in {codec:?}");
    }
    publisher.shutdown();
}

/// **The numbered writer declares each key of a fresh table, and its reader reads the text**: the keys cross as the
/// node's numbers, their rows and foreign ids declared (`vike_tradehub_client::observe_names`), and the reader translates
/// them into its own table, so the state it rebuilds, framed outside any scope, writes the very texts the fresh table
/// holds: the whole frame's, then the later state's that a patch brings. A writer under the cap, which frames a wire of
/// its own when it carries a skipped twin, declares them alike.
#[test]
fn the_numbered_writer_declares_each_key_of_a_fresh_table_and_its_reader_reads_the_text() {
    let sessions = Arc::new(OrderSessions::new());
    let first = published_of(&fresh_snapshot(&sessions, 1, false));
    let later = published_of(&fresh_snapshot(&sessions, 2, true));
    for codec in [BodyCodec::Json, BodyCodec::Msgpack] {
        for carry in [false, true] {
            let mut numbered = push_of(codec, false, carry, None);
            // Under the cap the first frame's twin (numbered 1) follows a skipped one, carried ahead of it.
            numbered.sent_twins_end = carry.then_some(0);
            let mut receiver = ObserveReceiver::default();
            for (published, is_later) in [(&first, false), (&later, true)] {
                let bytes = numbered
                    .frame(published, |twins| {
                        twins
                            .map(|sequence| RecentNoteWire {
                                sequence,
                                kind: Some(vike_model::events::EventKind::OrderAccepted.into()),
                                ..RecentNoteWire::default()
                            })
                            .collect()
                    })
                    .expect("framed");
                let rebuilt = rebuild(&mut receiver, &bytes, codec).expect("a state");
                let tree = serde_json::to_value(&*rebuilt).expect("a tree");
                let mut ids = ids(&tree);
                if carry && !is_later {
                    assert_eq!(
                        ids.remove(ids.len() - 2),
                        "recent_notes.order_client_id=<no text>",
                        "the carried twin"
                    );
                }
                assert_eq!(ids, want(is_later), "the numbered writer in {codec:?}, carry={carry}");
            }
        }
    }
}
