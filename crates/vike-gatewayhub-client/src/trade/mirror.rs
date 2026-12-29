//! What the lease reads off the `vike-model` vocabulary it carries: which `Event` resolves or wraps
//! an order (each table EXHAUSTIVE over `Event`, with no `_` arm, so a new variant fails to COMPILE here
//! until the lease decides what it means), and the `AdoptRestored` teaching of the restored orders. Which
//! order an event names, and which it ends, are the model's (`Event::order_client_id`, `Event::closed_order`).
//!
//! The wire carries the model's own types where they are exact twins (`EventRingCursor`,
//! `OrderCancelIntent`, `CommissionSchedule`), so nothing here converts them; their variants are pinned by the
//! fixture gate instead (`crates/vike-gatewayhub-client/tests/wire_tag_fixtures.rs`'s `WIRE_ENUMS`). The
//! daemon (`vike-gatewayhub`) uses the public helpers below in the other direction.

use vike_execution::{OrderKeyIndex, RestoredOrder};
use vike_model::OrderVenueId;
use vike_model::events::Event;
use vike_model::orders::client_id::OrderIdKey;

use crate::proto::TradeUp;

/// The order client id an event RESOLVES, if it resolves one: the venue spoke about the order itself
/// (it rests, it filled, it was refused, it ended), so a submit the client held as UNKNOWN is UNKNOWN no
/// more. **EXHAUSTIVE over `Event`**: a new variant must be classified here (a `_ =>` would let an order
/// stay "unknown" for ever after its terminal event, or clear it on a mere advisory).
///
/// Four events name an order client id and RESOLVE NOTHING, and each is `None` on purpose: `OrderCancelRejected` and
/// `OrderModifyRejected` are advisories about a COMMAND ("unknown order" is exactly what a venue says to a
/// cancel of a submit it never saw), `OrderSubmitted` is the bridge's own "handed to the venue" mark, not
/// the venue's verdict, and an `OrderAccepted` that names NO venue order is an OPTIMISTIC answer to a lookup
/// that failed (`crates/bridges/ig/src/execution/mod.rs`'s `unresolved_confirm`): the fold refuses it
/// from `Initialized` (`OrderRecord::apply_over_lost_prefix` opens only for an accept that names one), so
/// the core still holds the order without its prefix and the next fill or cancel needs the client to state it
/// (W2G-4). Clearing the mark on any of them made the order vanish from `unknown_orders()`, and from the
/// tradehub's re-ask of `ResolveOrders`, while it was neither terminal nor seen (W19-D2).
pub fn resolved_order_client_id(event: &Event) -> Option<&OrderIdKey> {
    let resolves = match event {
        Event::OrderAccepted(e) => e.venue_order_id.is_some(),
        Event::Fill(_)
        | Event::OrderRejected(_)
        | Event::OrderDenied(_)
        | Event::OrderTriggered(_)
        | Event::OrderPartiallyFilled(_)
        | Event::OrderFilled(_)
        | Event::OrderCanceled(_)
        | Event::OrderExpired(_)
        | Event::OrderLiquidated(_)
        | Event::OrderModified(_) => true,
        Event::OrderSubmitted(_)
        | Event::OrderCancelRejected(_)
        | Event::OrderModifyRejected(_)
        | Event::PositionOpened(_)
        | Event::PositionChanged(_)
        | Event::PositionClosed(_)
        | Event::AccountState(_)
        | Event::Funding(_)
        | Event::PositionLiquidated(_)
        // a commission restatement says nothing new about the order's state, nor does an account rule's cut (the core's own)
        | Event::CommissionCorrection(_)
        | Event::OrderResized(_) => false,
    };
    event.order_client_id().filter(|_| resolves)
}

/// The fill a FILLED or PARTIALLY-FILLED wrap embeds, for the order client id it names (W2G-2). The dual-publish
/// contract sends the same `FillEvent` as a bare `Fill` too; a lookup states the wrap alone.
pub(crate) fn wrapped_fill(event: &Event) -> Option<&vike_model::events::FillEvent> {
    if let Event::OrderFilled(e) = event {
        Some(&e.fill)
    } else if let Event::OrderPartiallyFilled(e) = event {
        Some(&e.fill)
    } else {
        None
    }
}

/// Whether `event` is the bridge's SYNTHETIC answer to a cancel: exactly what
/// `vike_bridge_core::exec_actor::cancel_event(order client id, ExecutionClientActorCancelOutcome::Canceled)` makes, a terminal
/// `OrderCanceled` whose cause is `Acked` (W2G-1; `vike_model::events::OrderCanceled::is_acked`, its cause alone). A
/// venue's own cancel states its own cause,
/// polymarket's `CANCELLATION` and ibkr's cancelled status, which carry no time, included; the caller still asks
/// whether it SENT a cancel for the order client id.
pub(crate) fn synthetic_cancel_order_client_id(event: &Event) -> Option<&OrderIdKey> {
    if let Event::OrderCanceled(e) = event
        && e.is_acked()
    {
        Some(&e.order_client_id)
    } else {
        None
    }
}

/// The timestamp of an event that proves the venue holds (or held) the order PAST acceptance, for the
/// events the transition table takes only from `Accepted` or later (W2F-D1); `None` for every other event.
/// **EXHAUSTIVE over `Event`**, like [`resolved_order_client_id`].
///
/// This is the question "does the core need the order's `OrderSubmitted` and `OrderAccepted` before it can
/// apply this?". `OrderAccepted` itself is not here (a venue-named one opens the fold's lost-prefix door),
/// and neither are `OrderRejected` and `OrderDenied` (the table takes them from `Initialized`, and an
/// implied accept would make them illegal).
pub(crate) fn implied_prefix_timestamp(event: &Event) -> Option<i64> {
    match event {
        Event::Fill(e) => Some(e.timestamp),
        Event::OrderTriggered(e) => Some(e.timestamp),
        Event::OrderPartiallyFilled(e) => Some(e.timestamp),
        Event::OrderFilled(e) => Some(e.timestamp),
        Event::OrderCanceled(e) => Some(e.timestamp),
        Event::OrderExpired(e) => Some(e.timestamp),
        Event::OrderLiquidated(e) => Some(e.timestamp),
        Event::OrderModified(e) => Some(e.timestamp),
        Event::OrderSubmitted(_)
        | Event::OrderAccepted(_)
        | Event::OrderRejected(_)
        | Event::OrderDenied(_)
        | Event::OrderCancelRejected(_)
        | Event::OrderModifyRejected(_)
        | Event::PositionOpened(_)
        | Event::PositionChanged(_)
        | Event::PositionClosed(_)
        | Event::AccountState(_)
        | Event::Funding(_)
        | Event::PositionLiquidated(_)
        // not a statement about the order's lifecycle: the engine books it by trade id
        | Event::CommissionCorrection(_)
        | Event::OrderResized(_) => None,
    }
}

/// The `AdoptRestored` frame that teaches `orders` (its `command_sequence` is the link's to stamp): the pairs, and the venue
/// order id of each order that has one, each by its order's key.
pub(crate) fn adopt_restored_frame(orders: &[RestoredOrder]) -> TradeUp {
    TradeUp::AdoptRestored {
        command_sequence: 0,
        pairs: orders.iter().map(|o| (o.order_client_id, o.symbol.clone())).collect(),
        venue_ids: orders
            .iter()
            .filter_map(|o| Some((o.order_client_id, o.venue_order_id.clone()?)))
            .collect(),
    }
}

/// The orders an `AdoptRestored` frame teaches, as the daemon hands them to its client: each pair with the venue
/// order id `venue_ids` names for its order (the LAST one, a later teaching being the fresher), `None` for an order it
/// does not name. A venue id for an order no pair names teaches nothing. The orders are matched by KEY (decision 0317's
/// N5″ amendment), an array index each (`vike_execution::OrderKeyIndex`).
pub fn restored_orders(
    pairs: Vec<(OrderIdKey, String)>,
    venue_ids: Vec<(OrderIdKey, OrderVenueId)>,
) -> Vec<RestoredOrder> {
    let mut ids = OrderKeyIndex::default();
    for (key, venue_order_id) in venue_ids {
        ids.insert(key, venue_order_id);
    }
    pairs
        .into_iter()
        .map(|(key, symbol)| {
            let venue_order_id = ids.get(key).cloned();
            RestoredOrder { order_client_id: key, symbol, venue_order_id }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use vike_model::orders::client_id::with_order_table;
    use vike_order_sessions::test_support::{key, table};

    /// The teaching crosses the wire with and without venue ids: an order the node holds an id for gets it back,
    /// one it holds none for stays `None`, and a frame with no venue id writes none.
    #[test]
    fn a_restored_order_round_trips_with_and_without_its_venue_id() {
        let with = RestoredOrder {
            venue_order_id: Some("v-1".into()),
            ..RestoredOrder::new(key("c1"), "EURUSD")
        };
        let without = RestoredOrder::new(key("c2"), "GBPUSD");
        let orders = vec![with, without.clone()];
        let crossed = |frame: TradeUp| {
            let json =
                with_order_table(&table(), || serde_json::to_string(&frame)).expect("encodes");
            let read = with_order_table(&table(), || serde_json::from_str(&json)).expect("decodes");
            let TradeUp::AdoptRestored { pairs, venue_ids, .. } = read else { panic!("{json}") };
            (json, restored_orders(pairs, venue_ids))
        };
        let (json, taught) = crossed(adopt_restored_frame(&orders));
        assert_eq!(taught, orders, "{json}");
        let (plain, taught) = crossed(adopt_restored_frame(std::slice::from_ref(&without)));
        assert_eq!(plain, r#"{"AdoptRestored":{"command_sequence":0,"pairs":[["c2","GBPUSD"]]}}"#);
        assert_eq!(taught, vec![without]);
    }

    /// [`a_typed_venue_id_writes_the_adopt_frame_its_text_wrote`]'s frame, as the build whose venue ids were TEXT wrote
    /// it: its JSON, and its msgpack body past the frame's length and its magic, in hex.
    const ADOPT_FRAME_BYTES: &[(&str, &str)] = &[
        (
            "json",
            r#"{"AdoptRestored":{"command_sequence":0,"pairs":[["c1","EURUSD"],["c2","GBPUSD"],["c3","USDJPY"]],"venue_ids":[["c1","2100000000123456789"],["c2","8f14e45f-ceea-467f-a9d8-1c2b3a4d5e6f"]]}}"#,
        ),
        (
            "msgpack",
            "81ad41646f7074526573746f72656483b0636f6d6d616e645f73657175656e636500a570616972739392a26331a645555255534492a26332a647425055534492a26333a65553444a5059a976656e75655f6964739292a26331b33231303030303030303031323334353637383992a26332d92438663134653435662d636565612d343637662d613964382d316332623361346435653666",
        ),
    ];

    /// **A typed venue id writes the `AdoptRestored` frame its text wrote** (ORD-9 step 2): a frame teaching two venue
    /// ids, one short enough to sit inline and one past 24 bytes, and an order with none writes the bytes it wrote when
    /// the ids were `String`s, in JSON and in the lease's msgpack, and each reads back as the orders it taught.
    #[test]
    fn a_typed_venue_id_writes_the_adopt_frame_its_text_wrote() {
        use vike_hub_protocol::frame::{BodyCodec, decode_body, encode_frame};
        let taught = |text: &str, symbol: &str, id: Option<&str>| RestoredOrder {
            venue_order_id: id.map(Into::into),
            ..RestoredOrder::new(key(text), symbol)
        };
        let orders = vec![
            taught("c1", "EURUSD", Some("2100000000123456789")),
            taught("c2", "GBPUSD", Some("8f14e45f-ceea-467f-a9d8-1c2b3a4d5e6f")),
            taught("c3", "USDJPY", None),
        ];
        let frame = adopt_restored_frame(&orders);
        let read_back = |read: TradeUp| {
            let TradeUp::AdoptRestored { pairs, venue_ids, .. } = read else { panic!("{read:?}") };
            restored_orders(pairs, venue_ids)
        };
        let (json, packed) = with_order_table(&table(), || {
            let json = serde_json::to_string(&frame).expect("encodes");
            let packed = encode_frame(BodyCodec::Msgpack, &frame).expect("packs");
            let json_read = read_back(serde_json::from_str(&json).expect("decodes"));
            let packed_read = read_back(decode_body(&packed[4..]).expect("unpacks"));
            assert_eq!((json_read, packed_read), (orders.clone(), orders.clone()));
            (json, packed[8..].iter().map(|b| format!("{b:02x}")).collect::<String>())
        });
        let now = [format!("    (\"json\", {json:?}),"), format!("    (\"msgpack\", {packed:?}),")];
        let pinned: Vec<String> = ADOPT_FRAME_BYTES
            .iter()
            .map(|(codec, bytes)| format!("    ({codec:?}, {bytes:?}),"))
            .collect();
        assert!(
            now[..] == pinned[..],
            "an AdoptRestored frame's venue id bytes moved; they are now:\n{}",
            now.join("\n")
        );
    }

    /// A merged frame can name an order twice: the later id wins, and an id for an order no pair names is dropped.
    #[test]
    fn the_last_venue_id_of_an_order_wins_and_a_stray_one_teaches_nothing() {
        let pairs = vec![(key("c1"), "BTC".to_string())];
        let ids =
            vec![(key("c1"), "old".into()), (key("stray"), "x".into()), (key("c1"), "new".into())];
        assert_eq!(
            restored_orders(pairs, ids),
            vec![RestoredOrder {
                venue_order_id: Some("new".into()),
                ..RestoredOrder::new(key("c1"), "BTC")
            }]
        );
    }
}
