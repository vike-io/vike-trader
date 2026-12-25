//! [`OrderVenueId`]'s form and its bytes: the text its `CompactString` held, written as that text wrote.

use std::hash::BuildHasher;

use super::*;
use crate::events::{LiquiditySide, OrderAccepted, OrderModified};
use crate::orders::{ExecutionOwnership, ExecutionReport};
use crate::test_support::{in_table, key};
use crate::{
    FillReport, OrderRecord, OrderStatus, OrderStatusReport, OrderType, Venue, VenueReadOpenOrder,
};

/// Every edge of the storage: empty, a short id, the longest inline text (24 bytes), one past it (on the heap),
/// non-ASCII and a 300-byte one.
fn texts() -> Vec<String> {
    vec![
        String::new(),
        "v-1".to_string(),
        "x".repeat(24),
        "x".repeat(25),
        "ordre-é".to_string(),
        "x".repeat(300),
    ]
}

#[test]
fn an_id_is_its_text_from_any_source_equal_and_hashed_alike() {
    let hasher = std::collections::hash_map::RandomState::new();
    for text in texts() {
        let id = OrderVenueId::new(&text);
        assert_eq!((id.as_str(), id.is_empty()), (text.as_str(), text.is_empty()));
        assert_eq!((id.to_string(), format!("{id:?}")), (text.clone(), format!("{text:?}")));
        assert_eq!(String::from(id.clone()), text);
        for built in [
            OrderVenueId::from(text.as_str()),
            OrderVenueId::from(&text),
            OrderVenueId::from(text.clone()),
            OrderVenueId::from(CompactString::new(&text)),
        ] {
            assert_eq!(built, id, "{text:?}");
            assert_eq!(hasher.hash_one(&built), hasher.hash_one(&id), "{text:?}");
        }
    }
    assert_eq!(OrderVenueId::default(), OrderVenueId::new(""));
}

/// The id alone is the bytes of the `CompactString` it holds and of the `String` two owners held, in JSON and in
/// msgpack, and it is the size of the one it holds.
#[test]
fn an_id_writes_and_reads_the_bytes_its_storage_did() {
    assert_eq!(std::mem::size_of::<OrderVenueId>(), std::mem::size_of::<CompactString>());
    assert_eq!(
        std::mem::size_of::<Option<OrderVenueId>>(),
        std::mem::size_of::<Option<CompactString>>()
    );
    for text in texts() {
        let (id, compact) = (OrderVenueId::new(&text), CompactString::new(&text));
        let json = serde_json::to_string(&id).expect("json");
        assert_eq!(json, serde_json::to_string(&compact).expect("json"), "{text:?}");
        assert_eq!(json, serde_json::to_string(&text).expect("json"), "{text:?}");
        assert_eq!(serde_json::from_str::<OrderVenueId>(&json).expect("json reads"), id);
        let packed = rmp_serde::to_vec(&id).expect("msgpack");
        assert_eq!(packed, rmp_serde::to_vec(&compact).expect("msgpack"), "{text:?}");
        assert_eq!(packed, rmp_serde::to_vec(&text).expect("msgpack"), "{text:?}");
        assert_eq!(rmp_serde::from_slice::<OrderVenueId>(&packed).expect("msgpack reads"), id);
    }
}

/// A venue's numeric id, inline.
const ID: &str = "2100000000123456789";

/// **What each owner of a venue order id wrote while the field was text** (`Option<CompactString>` in `OrderAccepted`,
/// `OrderModified` and `OrderRecord`, `CompactString` in `OrderStatusReport` and `FillReport`, `Option<String>` in
/// `ExecutionReport`, `String` in `VenueReadOpenOrder`): `(owner, its JSON, its msgpack with field names as hex)`, the
/// rows [`owner_rows`] builds, taken from the build before the type. ⚠ A change here is a wire, journal and fixture
/// change.
const OWNER_BYTES: &[(&str, &str, &str)] = &[
    (
        "OrderAccepted",
        r#"{"order_client_id":"c1","venue_order_id":"2100000000123456789","timestamp":7}"#,
        "83af6f726465725f636c69656e745f6964a26331ae76656e75655f6f726465725f6964b332313030303030303030313233343536373839a974696d657374616d7007",
    ),
    (
        "OrderAccepted, no id",
        r#"{"order_client_id":"c1","venue_order_id":null,"timestamp":7}"#,
        "83af6f726465725f636c69656e745f6964a26331ae76656e75655f6f726465725f6964c0a974696d657374616d7007",
    ),
    (
        "OrderModified",
        r#"{"order_client_id":"c1","venue_order_id":"2100000000123456789","new_qty":2.0,"new_price":101.5,"timestamp":7}"#,
        "85af6f726465725f636c69656e745f6964a26331ae76656e75655f6f726465725f6964b332313030303030303030313233343536373839a76e65775f717479cb4000000000000000a96e65775f7072696365cb4059600000000000a974696d657374616d7007",
    ),
    (
        "OrderModified, no id",
        r#"{"order_client_id":"c1","venue_order_id":null,"new_qty":2.0,"new_price":101.5,"timestamp":7}"#,
        "85af6f726465725f636c69656e745f6964a26331ae76656e75655f6f726465725f6964c0a76e65775f717479cb4000000000000000a96e65775f7072696365cb4059600000000000a974696d657374616d7007",
    ),
    (
        "OrderRecord",
        r#"{"request":{"order_client_id":"c1","venue":"binance","symbol":"BTCUSDT","side":-1,"qty":2.0,"order_type":"limit","price":101.5,"trigger_price":null,"reduce_only":false,"time_in_force":"GTC","gtd_expiry":null,"timestamp":0,"parent_order_id":null,"linked_order_ids":[],"order_list_id":null,"contingency_type":null,"weight":0.0,"stop":null,"trail":null,"extreme":null,"on_close":false},"status":"PartiallyFilled","venue_order_id":"2100000000123456789","filled_qty":0.5,"average_fill_price":100.0,"created_ms":null,"lifetime_unknown":true}"#,
        "87a772657175657374de0015af6f726465725f636c69656e745f6964a26331a576656e7565a762696e616e6365a673796d626f6ca742544355534454a473696465ffa3717479cb4000000000000000aa6f726465725f74797065a56c696d6974a57072696365cb4059600000000000ad747269676765725f7072696365c0ab7265647563655f6f6e6c79c2ad74696d655f696e5f666f726365a3475443aa6774645f657870697279c0a974696d657374616d7000af706172656e745f6f726465725f6964c0b06c696e6b65645f6f726465725f69647390ad6f726465725f6c6973745f6964c0b0636f6e74696e67656e63795f74797065c0a6776569676874cb0000000000000000a473746f70c0a5747261696cc0a765787472656d65c0a86f6e5f636c6f7365c2a6737461747573af5061727469616c6c7946696c6c6564ae76656e75655f6f726465725f6964b332313030303030303030313233343536373839aa66696c6c65645f717479cb3fe0000000000000b2617665726167655f66696c6c5f7072696365cb4059000000000000aa637265617465645f6d73c0b06c69666574696d655f756e6b6e6f776ec3",
    ),
    (
        "OrderRecord, no id",
        r#"{"request":{"order_client_id":"c1","venue":"binance","symbol":"BTCUSDT","side":-1,"qty":2.0,"order_type":"limit","price":101.5,"trigger_price":null,"reduce_only":false,"time_in_force":"GTC","gtd_expiry":null,"timestamp":0,"parent_order_id":null,"linked_order_ids":[],"order_list_id":null,"contingency_type":null,"weight":0.0,"stop":null,"trail":null,"extreme":null,"on_close":false},"status":"PartiallyFilled","venue_order_id":null,"filled_qty":0.5,"average_fill_price":100.0,"created_ms":null,"lifetime_unknown":true}"#,
        "87a772657175657374de0015af6f726465725f636c69656e745f6964a26331a576656e7565a762696e616e6365a673796d626f6ca742544355534454a473696465ffa3717479cb4000000000000000aa6f726465725f74797065a56c696d6974a57072696365cb4059600000000000ad747269676765725f7072696365c0ab7265647563655f6f6e6c79c2ad74696d655f696e5f666f726365a3475443aa6774645f657870697279c0a974696d657374616d7000af706172656e745f6f726465725f6964c0b06c696e6b65645f6f726465725f69647390ad6f726465725f6c6973745f6964c0b0636f6e74696e67656e63795f74797065c0a6776569676874cb0000000000000000a473746f70c0a5747261696cc0a765787472656d65c0a86f6e5f636c6f7365c2a6737461747573af5061727469616c6c7946696c6c6564ae76656e75655f6f726465725f6964c0aa66696c6c65645f717479cb3fe0000000000000b2617665726167655f66696c6c5f7072696365cb4059000000000000aa637265617465645f6d73c0b06c69666574696d655f756e6b6e6f776ec3",
    ),
    (
        "ExecutionReport",
        r#"{"caused_by_sequence":4,"at_ms":7,"ownership":"Foreign","venue":"binance","symbol":"BTCUSDT","order_client_id":"c1","venue_order_id":"2100000000123456789"}"#,
        "87b26361757365645f62795f73657175656e636504a561745f6d7307a96f776e657273686970a7466f726569676ea576656e7565a762696e616e6365a673796d626f6ca742544355534454af6f726465725f636c69656e745f6964a26331ae76656e75655f6f726465725f6964b332313030303030303030313233343536373839",
    ),
    (
        "ExecutionReport, no id",
        r#"{"caused_by_sequence":4,"at_ms":7,"ownership":"Foreign","venue":"binance","symbol":"BTCUSDT","order_client_id":"c1"}"#,
        "86b26361757365645f62795f73657175656e636504a561745f6d7307a96f776e657273686970a7466f726569676ea576656e7565a762696e616e6365a673796d626f6ca742544355534454af6f726465725f636c69656e745f6964a26331",
    ),
    (
        "OrderStatusReport",
        r#"{"venue":"binance","symbol":"BTCUSDT","venue_order_id":"2100000000123456789","order_client_id":"c1","side":-1,"order_type":"limit","qty":2.0,"filled_qty":0.5,"average_price":100.0,"status":"PARTIALLY_FILLED","timestamp":7,"price":101.5}"#,
        "8ca576656e7565a762696e616e6365a673796d626f6ca742544355534454ae76656e75655f6f726465725f6964b332313030303030303030313233343536373839af6f726465725f636c69656e745f6964a26331a473696465ffaa6f726465725f74797065a56c696d6974a3717479cb4000000000000000aa66696c6c65645f717479cb3fe0000000000000ad617665726167655f7072696365cb4059000000000000a6737461747573b05041525449414c4c595f46494c4c4544a974696d657374616d7007a57072696365cb4059600000000000",
    ),
    (
        "FillReport",
        r#"{"venue":"binance","symbol":"BTCUSDT","trade_id":"t1","venue_order_id":"2100000000123456789","order_client_id":"c1","side":1,"last_qty":0.5,"last_price":30000.0,"commission":0.1,"commission_asset":"USDT","liquidity_side":"taker","timestamp":123}"#,
        "8ca576656e7565a762696e616e6365a673796d626f6ca742544355534454a874726164655f6964a27431ae76656e75655f6f726465725f6964b332313030303030303030313233343536373839af6f726465725f636c69656e745f6964a26331a47369646501a86c6173745f717479cb3fe0000000000000aa6c6173745f7072696365cb40dd4c0000000000aa636f6d6d697373696f6ecb3fb999999999999ab0636f6d6d697373696f6e5f6173736574a455534454ae6c69717569646974795f73696465a574616b6572a974696d657374616d707b",
    ),
    (
        "VenueReadOpenOrder",
        r#"{"venue_order_id":"2100000000123456789","order_client_id":null,"symbol":"BTCUSDT","side":1,"price":0.2,"qty":5.0,"filled_qty":0.0,"status":"ACCEPTED","timestamp_ms":1700000000000}"#,
        "89ae76656e75655f6f726465725f6964b332313030303030303030313233343536373839af6f726465725f636c69656e745f6964c0a673796d626f6ca742544355534454a47369646501a57072696365cb3fc999999999999aa3717479cb4014000000000000aa66696c6c65645f717479cb0000000000000000a6737461747573a84143434550544544ac74696d657374616d705f6d73cf0000018bcfe56800",
    ),
];

/// One owner's bytes, each read back to the value that wrote them.
fn written<T>(label: &'static str, value: &T) -> (&'static str, String, String)
where
    T: serde::Serialize + serde::de::DeserializeOwned + PartialEq + std::fmt::Debug,
{
    let json = serde_json::to_string(value).expect("json");
    assert_eq!(&serde_json::from_str::<T>(&json).expect("json reads"), value, "{label}");
    let packed = rmp_serde::to_vec_named(value).expect("msgpack");
    assert_eq!(&rmp_serde::from_slice::<T>(&packed).expect("msgpack reads"), value, "{label}");
    (label, json, packed.iter().map(|b| format!("{b:02x}")).collect())
}

/// The seven owners, each stating [`ID`], and the four that may state none.
fn owner_rows() -> Vec<(&'static str, String, String)> {
    let order_client_id = key("c1");
    let accepted = |id: Option<&str>| OrderAccepted {
        order_client_id,
        venue_order_id: id.map(Into::into),
        timestamp: 7,
    };
    let modified = |id: Option<&str>| OrderModified {
        order_client_id,
        venue_order_id: id.map(Into::into),
        new_qty: Some(2.0),
        new_price: Some(101.5),
        new_trigger_price: None,
        timestamp: 7,
    };
    let status_report = |id: &str| OrderStatusReport {
        venue: Venue::Binance,
        symbol: "BTCUSDT".into(),
        venue_order_id: id.into(),
        order_client_id: Some(order_client_id),
        side: -1,
        order_type: OrderType::Limit,
        qty: 2.0,
        filled_qty: 0.5,
        average_price: 100.0,
        status: OrderStatus::PartiallyFilled,
        timestamp: 7,
        price: Some(101.5),
        trigger_price: None,
        trail: None,
        trail_percent: None,
    };
    // an empty venue id is no id: the record of a report that names none holds `None`
    let record = |id: &str| OrderRecord::from_status_report(&status_report(id)).expect("named");
    let execution = |id: Option<&str>| ExecutionReport {
        caused_by_sequence: 4,
        at_ms: 7,
        ownership: ExecutionOwnership::Foreign,
        account: None,
        venue: Some(Venue::Binance),
        symbol: "BTCUSDT".into(),
        order_client_id,
        venue_order_id: id.map(Into::into),
        mount_id: None,
        strategy_code: None,
        order: None,
        fill: None,
        commission_correction: None,
        error: None,
        cancel_cause: None,
    };
    let fill_report = FillReport {
        venue: Venue::Binance,
        symbol: "BTCUSDT".into(),
        trade_id: "t1".into(),
        venue_order_id: ID.into(),
        order_client_id: Some(order_client_id),
        side: 1,
        last_qty: 0.5,
        last_price: 30000.0,
        commission: 0.1,
        commission_asset: crate::Asset::from_word("USDT"),
        liquidity_side: LiquiditySide::Taker,
        timestamp: 123,
    };
    let open_order = VenueReadOpenOrder {
        venue_order_id: ID.into(),
        order_client_id: None,
        symbol: "BTCUSDT".into(),
        side: 1,
        price: Some(0.2),
        trigger_price: None,
        order_type: None,
        qty: 5.0,
        filled_qty: 0.0,
        status: OrderStatus::Accepted,
        timestamp_ms: 1_700_000_000_000,
    };
    vec![
        written("OrderAccepted", &accepted(Some(ID))),
        written("OrderAccepted, no id", &accepted(None)),
        written("OrderModified", &modified(Some(ID))),
        written("OrderModified, no id", &modified(None)),
        written("OrderRecord", &record(ID)),
        written("OrderRecord, no id", &record("")),
        written("ExecutionReport", &execution(Some(ID))),
        written("ExecutionReport, no id", &execution(None)),
        written("OrderStatusReport", &status_report(ID)),
        written("FillReport", &fill_report),
        written("VenueReadOpenOrder", &open_order),
    ]
}

/// **No byte moved when the venue order id became a type**: every owner writes [`OWNER_BYTES`], the JSON and the
/// msgpack its text field wrote, and reads them back ([`written`]).
#[test]
fn every_owner_keeps_the_bytes_its_text_field_wrote() {
    let row = |(label, json, packed): (&str, &str, &str)| {
        format!("    ({label:?}, r#\"{json}\"#, {packed:?}),")
    };
    let now: Vec<String> =
        in_table(owner_rows).iter().map(|(l, j, p)| row((l, j.as_str(), p.as_str()))).collect();
    let pinned: Vec<String> = OWNER_BYTES.iter().map(|&r| row(r)).collect();
    assert!(now == pinned, "the bytes moved; the table they are now:\n{}", now.join("\n"));
}
