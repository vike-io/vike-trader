#![cfg(any(feature = "data", feature = "trade"))]
//! **The trade lease's compact form against the named codec** (`src/proto/compact.rs`'s module doc): every hot
//! frame, generated with every float bit pattern and every term an order can carry, reads back from the compact form
//! as the value the named codec reads (an event on its own account's lease, which leaves the account unsaid, and on
//! another's, which names it); a compact body is refused by a named reader, a named body is never parsed as
//! a compact one, and an arbitrary body behind the compact magic is refused or read as a value that re-encodes to
//! itself, never a panic. Every hot frame of the wire goldens (`fixtures/gatewayhub_wire/`) crosses the compact form
//! too; the goldens themselves are the named form's and are not touched.
//!
//! Every order key crosses as its sender's numbers (`src/proto/order_keys.rs`'s module doc), in both forms: a frame is
//! written inside this test's lease writer (`LeaseKeysOut::write_frame`), whose declarations its reader takes in, and
//! read through that reader, both over the test table. The ids are foreign texts and our own shapes (a v1 session's,
//! a v2 one's), so the keys of session rows cross numbered too. A golden file is read in order as one lease: its
//! opening declaration taken in by a reader of its own, every later key translated into the test table.
//!
//! "The same value" is judged by the value's NAMED msgpack bytes with its orders' TEXT (the test table's), which carry
//! a float's bits (sign and NaN payload included), so `-0.0` and `0.0` differ and a NaN equals itself.
//!
//! If a counterexample appears, commit proptest's failure-persistence seed BESIDE this file as
//! crates/vike-gatewayhub-client/tests/compact_frames.proptest-regressions (written without backticks: the file
//! does not exist until a counterexample does).

use std::path::PathBuf;

use proptest::prelude::*;
use serde::de::DeserializeOwned;
use vike_gatewayhub_client::proto::{
    COMPACT_BODY_MAGIC, GATEWAY_TRADE_EVENT_FRAME_CEILING_BYTES, LeaseKeysIn, LeaseKeysOut,
    TradeDown, TradeUp, decode_trade_down, decode_trade_up, encode_compact_down, encode_compact_up,
};
use vike_hub_protocol::frame::{BodyCodec, MSGPACK_BODY_MAGIC, decode_body, encode_frame};
use vike_hub_protocol::test_support::Goldens;
use vike_model::accounts::account_keys::{AccountLabel, AccountRef};
use vike_model::events::{
    Event, FillEvent, LiquiditySide, OrderAccepted, OrderFilled, OrderSubmitted, PositionSide,
    TradeId,
};
use vike_model::orders::client_id::{OrderKeyDeclarations, with_order_table};
use vike_model::{
    ContingencyType, MarginMode, OrderAttributes, OrderComboLeg, OrderPeg, OrderPegAnchor,
    OrderRelease, OrderReleasePrice, OrderReleasePriceSide, OrderRequest, OrderStopAdjust,
    OrderStopAdjustTo, OrderType, StreamDelay, TimeInForce, TriggerBy,
};
use vike_order_sessions::test_support::{key, table};

const CEILING: u32 = GATEWAY_TRADE_EVENT_FRAME_CEILING_BYTES;

thread_local! {
    /// This test's lease over the test table: the writer's half, and the reader's, which takes each declaration in as
    /// it is written (`src/proto/compact_tests.rs`'s model).
    static LEASE: (LeaseKeysOut, LeaseKeysIn) = Default::default();
}

/// `encode` (one frame appended to `buffer`) as this test's lease writes it: its declarations taken in by the reader.
fn written(buffer: &mut Vec<u8>, encode: impl FnOnce(&mut Vec<u8>) -> bool) -> bool {
    LEASE.with(|(out, keys)| {
        out.write_frame(
            buffer,
            &table(),
            |b| Ok::<_, String>(encode(b)),
            |_, due| keys.take(due, &table()),
        )
        .expect("every declaration in bounds")
    })
}

/// `value`'s named msgpack, its orders' text through the test table (the one `key` names them in): the oracle.
fn named(value: &impl serde::Serialize) -> Vec<u8> {
    with_order_table(&table(), || encode_frame(BodyCodec::Msgpack, value)).expect("encodes")
}

/// `value`'s named msgpack BODY as this test's lease writes it (its keys as numbers).
fn wire(value: &impl serde::Serialize) -> Vec<u8> {
    let mut buffer = Vec::new();
    written(&mut buffer, |b| {
        b.extend(encode_frame(BodyCodec::Msgpack, value).expect("encodes"));
        true
    });
    buffer.split_off(4)
}

/// [`decode_trade_up`] by this test's lease in the test table.
fn up(body: &[u8], compact: bool) -> std::io::Result<TradeUp> {
    LEASE.with(|(_, keys)| decode_trade_up(body, compact, &table(), keys))
}

/// [`decode_trade_down`] by this test's lease in the test table.
fn down(body: &[u8], lease: Option<AccountRef>) -> std::io::Result<TradeDown> {
    LEASE.with(|(_, keys)| decode_trade_down(body, lease, &table(), keys))
}

/// The frames of the trade golden `rel`, read in order as one lease's reader reads them (the module doc): each
/// declaration (`declaration` spells it) taken in, every key translated into the test table.
fn golden_frames<T: DeserializeOwned>(
    rel: &str,
    declaration: impl Fn(&T) -> Option<OrderKeyDeclarations>,
) -> Vec<T> {
    let keys = LeaseKeysIn::default();
    let mut frames = Vec::new();
    for line in goldens().lines(rel) {
        let frame: T = keys
            .read_frame(&table(), || serde_json::from_str(&line))
            .unwrap_or_else(|e| panic!("a golden line decodes ({e}): {line}"));
        match declaration(&frame) {
            Some(due) => keys.take(due, &table()).expect("a golden declaration is in bounds"),
            None => frames.push(frame),
        }
    }
    frames
}

/// The compact BODY of `frame` (its prefix dropped), or `None` for a frame the form does not hold.
fn compact_up(frame: &TradeUp) -> Option<Vec<u8>> {
    let mut buffer = Vec::new();
    written(&mut buffer, |b| encode_compact_up(b, frame, CEILING)).then(|| buffer.split_off(4))
}

fn compact_down(frame: &TradeDown, lease: AccountRef) -> Option<Vec<u8>> {
    let mut buffer = Vec::new();
    written(&mut buffer, |b| encode_compact_down(b, frame, CEILING, lease))
        .then(|| buffer.split_off(4))
}

/// The lease the arbitrary bodies are read on, and the one a frame crosses as another account's.
fn binance() -> AccountRef {
    AccountRef::from_word("binance").expect("a key")
}

/// The lease `frame` crosses: its event's own account's when `own` (left unsaid, as on every real lease), else
/// [`binance`]'s, on which any other account is named by its word.
fn lease_of(frame: &TradeDown, own: bool) -> AccountRef {
    match frame {
        TradeDown::Event { account, .. } if own => *account,
        _ => binance(),
    }
}

fn text() -> impl Strategy<Value = String> {
    "[A-Za-z0-9_:.ü-]{0,30}"
}

/// An order id: a foreign text, or one of OUR shapes, a v1 id (a session and its number) or a v2 one of the `E000000`
/// session (its `U` and suffix), whose keys name a session row and cross as its numbers.
fn id() -> impl Strategy<Value = String> {
    prop_oneof![text(), "[0-9a-f]{8}[1-9][0-9]{0,8}", "E000000[0-9a-z]{12}OL"]
}

/// An account key: a roster venue's default account or one of its labelled ones.
fn account() -> impl Strategy<Value = AccountRef> {
    (proptest::sample::select(vike_model::VENUES), proptest::option::of("[A-Z0-9]{1,24}"))
        .prop_filter_map("a label the grammar reads", |(venue, label)| {
            AccountRef::from_word(
                &label.map_or_else(|| venue.to_string(), |l| format!("{venue}#{l}")),
            )
            .ok()
        })
}

fn opt_f64() -> impl Strategy<Value = Option<f64>> {
    proptest::option::of(any::<f64>())
}

/// An order with every term set to a rare value: the shapes the compact form carries as their own msgpack.
fn every_term() -> OrderRequest {
    OrderRequest {
        order_client_id: key("all"),
        venue: vike_model::Venue::Ibkr,
        symbol: "AAPL".into(),
        side: -1,
        qty: 3.0,
        order_type: OrderType::TrailingLimit,
        contingency_type: Some(ContingencyType::Oco),
        combo_legs: vec![
            OrderComboLeg { symbol: "AAPL".into(), ratio: 1, limit: Some(1.5) },
            OrderComboLeg { symbol: "MSFT".into(), ratio: -2, limit: None },
        ],
        margin_mode: Some(MarginMode::Cash),
        trigger_by: Some(TriggerBy::Mark),
        release: Some(OrderRelease {
            at: 1_784_710_420_755,
            price: Some(OrderReleasePrice {
                symbol: "SPY".into(),
                level: 512.25,
                side: OrderReleasePriceSide::Above,
                venue: Some(vike_model::Venue::Ibkr),
            }),
        }),
        peg: Some(OrderPeg { anchor: OrderPegAnchor::Mid, offset: -0.01 }),
        attributes: Some(OrderAttributes {
            all_or_none: true,
            sweep_to_fill: false,
            discretionary_amount: Some(0.5),
        }),
        adjust: Some(OrderStopAdjust { at: 101.0, to: OrderStopAdjustTo::Stop { stop: 99.5 } }),
        ..OrderRequest::default()
    }
}

prop_compose! {
    fn order()(
        (order_client_id, venue, symbol) in
            (id(), proptest::sample::select(vike_model::Venue::ALL.to_vec()), text()),
        (side, qty, price, trigger_price) in (any::<i32>(), any::<f64>(), opt_f64(), opt_f64()),
        order_type in prop_oneof![
            proptest::sample::select(OrderType::KNOWN.to_vec()),
            "x_[a-z]{1,8}".prop_map(OrderType::Unrecognized),
        ],
        time_in_force in proptest::sample::select(TimeInForce::ALL.to_vec()),
        (reduce_only, on_close, gtd_expiry, timestamp) in
            (any::<bool>(), any::<bool>(), proptest::option::of(any::<i64>()), any::<i64>()),
        (parent_order_id, linked_order_ids, order_list_id) in
            (proptest::option::of(id()), proptest::collection::vec(id(), 0..4), proptest::option::of(id())),
        (weight, stop, trail, extreme) in (any::<f64>(), opt_f64(), opt_f64(), opt_f64()),
        (display_quantity, limit_offset, trail_percent) in (opt_f64(), opt_f64(), opt_f64()),
        account in prop_oneof![
            Just(None),
            Just(Some(AccountLabel::Default)),
            Just(Some(AccountLabel::Named("ALT".into()))),
        ],
        data_delay in proptest::option::of(prop_oneof![
            Just(StreamDelay::RealTime),
            Just(StreamDelay::Frozen),
            proptest::option::of(any::<u64>()).prop_map(|lag_ms| StreamDelay::Delayed { lag_ms }),
        ]),
        margin_mode in proptest::option::of(proptest::sample::select(vec![
            MarginMode::Cash, MarginMode::Cross, MarginMode::Isolated,
        ])),
        rare in any::<bool>(),
    ) -> OrderRequest {
        let terms = if rare { every_term() } else { OrderRequest::default() };
        let (order_client_id, parent_order_id, order_list_id) = (
            key(&order_client_id),
            parent_order_id.map(|id| key(&id)),
            order_list_id.map(|id| key(&id)),
        );
        let linked_order_ids = linked_order_ids.iter().map(|id| key(id)).collect();
        let symbol = symbol.as_str().into();
        OrderRequest {
            order_client_id, venue, symbol, side, qty, order_type, price, trigger_price, reduce_only,
            time_in_force, gtd_expiry, timestamp, parent_order_id, linked_order_ids, order_list_id, stop,
            trail, extreme, on_close, account, data_delay, margin_mode, display_quantity, limit_offset,
            trail_percent, weight,
            ..terms
        }
    }
}

prop_compose! {
    fn fill()(
        (trade_id, order_client_id) in ("[A-Za-z0-9-]{1,20}", id()),
        (venue, symbol, commission_asset) in (
            proptest::sample::select(vike_model::Venue::ALL.to_vec()), "[A-Z0-9.]{0,12}", "[A-Z]{0,5}",
        ),
        (side, last_qty, last_price, commission) in (any::<i32>(), any::<f64>(), any::<f64>(), any::<f64>()),
        liquidity_side in proptest::sample::select(vec![
            LiquiditySide::Maker, LiquiditySide::Taker, LiquiditySide::Unknown,
        ]),
        position_side in proptest::sample::select(vec![
            PositionSide::Both, PositionSide::Long, PositionSide::Short,
        ]),
        (timestamp, mark_price) in (any::<i64>(), opt_f64()),
    ) -> FillEvent {
        FillEvent {
            trade_id: TradeId::new(trade_id).expect("non-empty"),
            order_client_id: key(&order_client_id),
            venue,
            symbol: symbol.as_str().into(),
            side,
            last_qty,
            last_price,
            commission,
            commission_asset: vike_model::Asset::from_word(&commission_asset),
            liquidity_side,
            timestamp,
            mark_price,
            position_side,
        }
    }
}

fn hot_event() -> impl Strategy<Value = Event> {
    prop_oneof![
        (id(), any::<i64>()).prop_map(|(order_client_id, timestamp)| {
            Event::OrderSubmitted(OrderSubmitted {
                order_client_id: key(&order_client_id),
                timestamp,
            })
        }),
        (id(), proptest::option::of(text()), any::<i64>()).prop_map(
            |(order_client_id, venue_order_id, timestamp)| {
                Event::OrderAccepted(OrderAccepted {
                    order_client_id: key(&order_client_id),
                    venue_order_id: venue_order_id.map(Into::into),
                    timestamp,
                })
            }
        ),
        fill().prop_map(Event::Fill),
        (id(), fill(), any::<i64>()).prop_map(|(order_client_id, fill, timestamp)| {
            Event::OrderFilled(OrderFilled {
                order_client_id: key(&order_client_id),
                fill,
                timestamp,
            })
        }),
    ]
}

fn hot_down() -> impl Strategy<Value = TradeDown> {
    prop_oneof![
        any::<u64>().prop_map(|command_sequence| TradeDown::CommandAck { command_sequence }),
        (account(), any::<u64>(), any::<u64>(), any::<i64>(), any::<bool>(), hot_event()).prop_map(
            |(account, gateway_epoch, sequence, timestamp_ms, replayed, event)| TradeDown::Event {
                account,
                gateway_epoch,
                sequence,
                timestamp_ms,
                replayed,
                event,
            }
        ),
    ]
}

/// The named body of `frame` as the lease writes it, with the compact magic in place of its own: named bytes put where
/// a compact reader looks. Never a value.
fn named_behind_the_compact_magic(frame: &impl serde::Serialize) -> Vec<u8> {
    let body = wire(frame);
    [&COMPACT_BODY_MAGIC[..], body.strip_prefix(&MSGPACK_BODY_MAGIC[..]).expect("msgpack")].concat()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn a_submit_reads_back_from_the_compact_form_as_the_named_value(
        command_sequence in any::<u64>(),
        order in order(),
    ) {
        let recognized = order.order_type.is_recognized();
        let frame = TradeUp::Submit { command_sequence, order };
        let Some(body) = compact_up(&frame) else {
            // an order kind with no code (a venue's own word) has no compact form: its frame goes named
            prop_assert!(!recognized, "a submit of a recognised kind has a compact form");
            return Ok(());
        };
        let back = up(&body, true).expect("reads back");
        prop_assert_eq!(named(&back), named(&frame));
        prop_assert!(decode_body::<TradeUp>(&body).is_err(), "a named reader read a compact body");
        prop_assert!(up(&body, false).is_err(), "a lease that did not agree read it");
        prop_assert!(up(&named_behind_the_compact_magic(&frame), true).is_err());
        let cut = body.len() / 2;
        prop_assert!(up(&body[..cut], true).is_err());
    }

    #[test]
    fn a_hot_server_frame_reads_back_from_the_compact_form_as_the_named_value(
        frame in hot_down(),
        own in any::<bool>(),
    ) {
        let account = lease_of(&frame, own);
        let lease = Some(account);
        let body = compact_down(&frame, account).expect("a hot frame has a compact form");
        let back = down(&body, lease).expect("reads back");
        prop_assert_eq!(named(&back), named(&frame));
        prop_assert!(decode_body::<TradeDown>(&body).is_err(), "a named reader read a compact body");
        prop_assert!(down(&body, None).is_err(), "a lease that did not agree read it");
        prop_assert!(down(&named_behind_the_compact_magic(&frame), lease).is_err());
        let cut = body.len() - 1;
        prop_assert!(down(&body[..cut], lease).is_err());
        // The named body, on a compact lease, is the named value.
        prop_assert_eq!(named(&down(&wire(&frame), lease).expect("named")), named(&frame));
    }

    #[test]
    fn any_body_behind_the_compact_magic_is_refused_or_a_value_that_re_encodes_to_itself(
        tail in proptest::collection::vec(any::<u8>(), 0..256),
        kind in 0u8..8,
    ) {
        let body = [&COMPACT_BODY_MAGIC[..], &[kind], &tail].concat();
        if let Ok(frame) = up(&body, true) {
            let again = compact_up(&frame).expect("a read frame writes back");
            prop_assert_eq!(named(&up(&again, true).expect("reads")), named(&frame));
        }
        if let Ok(frame) = down(&body, Some(binance())) {
            let again = compact_down(&frame, binance()).expect("a read frame writes back");
            prop_assert_eq!(
                named(&down(&again, Some(binance())).expect("reads")),
                named(&frame)
            );
        }
    }
}

fn goldens() -> Goldens {
    Goldens::at(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."))
}

/// Every hot frame of the wire goldens crosses the compact form as the value its golden line decodes to.
#[test]
fn every_hot_frame_of_the_goldens_crosses_the_compact_form() {
    let mut crossed = 0;
    let ups = golden_frames("fixtures/gatewayhub_wire/v1_trade_up.jsonl", |f: &TradeUp| match f {
        TradeUp::OrderSessions(due) => Some(due.clone()),
        _ => None,
    });
    for frame in ups {
        if let Some(body) = compact_up(&frame) {
            assert_eq!(named(&up(&body, true).expect("reads")), named(&frame), "{frame:?}");
            crossed += 1;
        }
    }
    let downs =
        golden_frames("fixtures/gatewayhub_wire/v1_trade_down.jsonl", |f: &TradeDown| match f {
            TradeDown::OrderSessions(due) => Some(due.clone()),
            _ => None,
        });
    for frame in downs {
        let lease = lease_of(&frame, true);
        if let Some(body) = compact_down(&frame, lease) {
            assert_eq!(
                named(&down(&body, Some(lease)).expect("reads")),
                named(&frame),
                "{frame:?}"
            );
            crossed += 1;
        }
    }
    assert!(crossed >= 3, "the goldens carry a submit, an ack and an event: {crossed} crossed");
}
