//! The owner fields of the observe rows (`reduce_only`, `mount` and `shares`, the per-owner closing law's readings)
//! are forward-compatible both ways, MEASURED as `the_account_field_is_invisible_until_it_is_used.rs` measures the
//! account: a row naming no owner is the frame from before byte for byte, JSON and msgpack, and a row naming one
//! still decodes in a reader that knows none of the keys.

use super::*;
use crate::observe_decode::{map_emulated, map_held, map_order, map_position};
use crate::test_support::observe_frame::full_wire_snapshot;
use vike_hub_protocol::frame::{BodyCodec, decode_body, encode_reply};
use vike_model::MountId;
use vike_order_sessions::test_support::key;

/// The new keys, each as the msgpack string a named encoding writes for it (fixstr: `0xa0 | len`, then the bytes).
const NEW_KEYS: [&str; 3] = ["reduce_only", "mount", "shares"];

fn emulated_row() -> OrderEmulationViewWire {
    OrderEmulationViewWire {
        id: key("c-77"),
        venue: "bybit".into(),
        account: None,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        kind: "chase".into(),
        reduce_only: false,
        trigger: None,
        price: None,
        trail: None,
        peg: Some(OrderPegViewWire { anchor: "mid".into(), offset: 0.5 }),
        display_quantity: None,
        filled: 0.4,
        average_price: 60_010.0,
        child: Some(key("c-77-3")),
        waiting_says: None,
        rearms: 1,
        held: false,
        order_client_id: Some(key("op7")),
        mount: None,
    }
}

/// The four rows as the node publishes them for a book no mount owns.
fn plain_rows() -> (OrderViewWire, PositionViewWire, OrderHeldViewWire, OrderEmulationViewWire) {
    let snap = full_wire_snapshot();
    (snap.orders[0].clone(), snap.positions[0].clone(), snap.held_exits[0].clone(), emulated_row())
}

/// The same four rows naming their owner: a mount minted the order, the held exit and the emulated order, and two
/// mounts hold the position between them.
fn owned_rows() -> (OrderViewWire, PositionViewWire, OrderHeldViewWire, OrderEmulationViewWire) {
    let (mut order, mut position, mut held, mut emulated) = plain_rows();
    let maker = MountId::new("maker_a");
    order.reduce_only = true;
    order.mount = Some(maker);
    position.shares = vec![(maker, 0.3), (MountId::new("taker_b"), 0.2)];
    held.reduce_only = true;
    held.mount = Some(maker);
    emulated.mount = Some(maker);
    (order, position, held, emulated)
}

fn json_of(row: &impl serde::Serialize) -> serde_json::Value {
    serde_json::to_value(row).expect("a row serialises")
}

/// A reply body in msgpack, the 4-byte length prefix off (as `observe_stream_tests.rs` reads one).
fn msgpack_of(row: &impl serde::Serialize) -> Vec<u8> {
    encode_reply(BodyCodec::Msgpack, row).expect("a row encodes")[4..].to_vec()
}

fn has_msgpack_key(body: &[u8], name: &str) -> bool {
    let mut needle = vec![0xa0 | u8::try_from(name.len()).expect("a short key")];
    needle.extend_from_slice(name.as_bytes());
    body.windows(needle.len()).any(|w| w == needle)
}

/// The value with the new keys taken out: what an older node wrote for the same row.
fn without_new_keys(mut value: serde_json::Value) -> serde_json::Value {
    let map = value.as_object_mut().expect("a row is an object");
    for k in NEW_KEYS {
        map.remove(k);
    }
    value
}

/// ⚠ **A row naming no owner names none of the keys**, on either codec, so the bytes are the ones the node wrote
/// before the fields existed (the emulated row's `reduce_only` predates this PR and is absent for the same reason).
/// On the serialized form, not a round trip: a round trip passes as happily with `"mount":null` on the wire.
#[test]
fn a_row_naming_no_owner_serialises_without_the_keys() {
    let (order, position, held, emulated) = plain_rows();
    let rows = [json_of(&order), json_of(&position), json_of(&held), json_of(&emulated)];
    let bodies =
        [msgpack_of(&order), msgpack_of(&position), msgpack_of(&held), msgpack_of(&emulated)];
    for (js, body) in rows.iter().zip(&bodies) {
        let text = js.to_string();
        for k in NEW_KEYS {
            assert!(!text.contains(&format!("\"{k}\"")), "no owner, so no `{k}` key: {text}");
            assert!(!has_msgpack_key(body, k), "no owner, so no `{k}` key in msgpack: {text}");
        }
    }
    let frame = msgpack_of(&full_wire_snapshot());
    for k in ["mount", "shares"] {
        assert!(!has_msgpack_key(&frame, k), "a whole frame naming no owner carries no `{k}`");
    }
}

/// ...and naming one moves NOTHING else: take the new keys out of an owned row and the rest is the plain row's
/// value, so the fields only add keys.
#[test]
fn naming_an_owner_only_adds_the_keys() {
    let (order, position, held, emulated) = plain_rows();
    let (o, p, h, e) = owned_rows();
    let pairs = [
        (json_of(&order), json_of(&o)),
        (json_of(&position), json_of(&p)),
        (json_of(&held), json_of(&h)),
        (json_of(&emulated), json_of(&e)),
    ];
    for (plain, owned) in pairs {
        assert_ne!(plain, owned, "the owned row says more");
        assert_eq!(without_new_keys(owned), plain, "the new keys are all that moved");
    }
    let js = json_of(&o).to_string();
    assert!(js.contains(r#""reduce_only":true"#) && js.contains(r#""mount":"maker_a""#), "{js}");
    let js = json_of(&p).to_string();
    assert!(js.contains(r#""shares":[["maker_a",0.3],["taker_b",0.2]]"#), "{js}");
}

/// ⚠ **An OLD client reads the new bytes**: the row types refuse no unknown key, so a reader built before the
/// fields (the same types without them) skips them, and a key from later is skipped the same way. On both codecs.
#[test]
fn a_reader_that_knows_none_of_the_keys_still_decodes_the_row() {
    let (o, p, h, e) = owned_rows();
    let later = |mut value: serde_json::Value| {
        value
            .as_object_mut()
            .expect("a row is an object")
            .insert("a_key_from_later".into(), serde_json::json!([1, "x"]));
        value
    };
    let order: OrderViewWire =
        serde_json::from_value(later(json_of(&o))).expect("an order decodes");
    let position: PositionViewWire =
        serde_json::from_value(later(json_of(&p))).expect("a position decodes");
    let held: OrderHeldViewWire =
        serde_json::from_value(later(json_of(&h))).expect("a held row decodes");
    let emulated: OrderEmulationViewWire =
        serde_json::from_value(later(json_of(&e))).expect("an emulated row decodes");
    assert_eq!((order, position, held, emulated), (o.clone(), p.clone(), h.clone(), e.clone()));

    let order: OrderViewWire =
        decode_body(&msgpack_of(&later(json_of(&o)))).expect("msgpack order");
    let position: PositionViewWire =
        decode_body(&msgpack_of(&later(json_of(&p)))).expect("msgpack position");
    assert_eq!((order, position), (o, p));
}

/// The other direction: a frame from a node before the fields decodes, each reading as NAMED NOTHING.
#[test]
fn a_pre_field_row_reads_as_no_owner() {
    let (order, position, held, emulated) = plain_rows();
    let decoded: OrderViewWire = serde_json::from_value(json_of(&order)).expect("decodes");
    assert!(!decoded.reduce_only && decoded.mount.is_none());
    let decoded: PositionViewWire = serde_json::from_value(json_of(&position)).expect("decodes");
    assert!(decoded.shares.is_empty());
    let decoded: OrderHeldViewWire = serde_json::from_value(json_of(&held)).expect("decodes");
    assert!(!decoded.reduce_only && decoded.mount.is_none());
    let decoded: OrderEmulationViewWire =
        serde_json::from_value(json_of(&emulated)).expect("decodes");
    assert!(decoded.mount.is_none());
}

/// A whole frame naming owners round-trips through msgpack, and the decode carries every owner field to the read
/// model the preview's warning reads.
#[test]
fn the_owner_fields_round_trip_and_reach_the_read_model() {
    let (o, p, h, e) = owned_rows();
    let mut frame = full_wire_snapshot();
    frame.orders = vec![o.clone()];
    frame.positions = vec![p.clone()];
    frame.held_exits = vec![h.clone()];
    frame.emulated_orders = vec![e.clone()];
    let back: CoreSnapshotWire = decode_body(&msgpack_of(&frame)).expect("a frame decodes");
    assert_eq!(back, frame);

    let maker = MountId::new("maker_a");
    let order = map_order(&o);
    assert!(order.reduce_only);
    assert_eq!(order.mount, Some(maker));
    assert_eq!(map_position(&p).shares, vec![(maker, 0.3), (MountId::new("taker_b"), 0.2)]);
    let held = map_held(&h);
    assert!(held.reduce_only);
    assert_eq!(held.mount, Some(maker));
    assert_eq!(map_emulated(&e).mount, Some(maker));
}
