//! The compact form's own rules: each hot frame reads back as the value written, every other frame is left to the
//! named codec, and a compact body is refused by a named reader and by a lease that did not agree the form. Its order
//! keys cross as their numbers through the lease, both halves over the test table here. The property suite over
//! generated values and the goldens is `tests/compact_frames.rs`.

use vike_hub_protocol::frame::{BodyCodec, decode_body, encode_frame};
use vike_model::accounts::account_keys::AccountRef;
use vike_model::events::{
    Event, FillEvent, LiquiditySide, OrderAccepted, OrderFilled, OrderRejected, OrderSubmitted,
    PositionSide, TradeId,
};
use vike_model::orders::client_id::with_order_table;
use vike_model::{MarginMode, OrderRequest, OrderType, TimeInForce};
use vike_order_sessions::test_support::{key, keys, table};

use super::{
    COMPACT_BODY_MAGIC, decode_trade_down, decode_trade_up, encode_compact_down, encode_compact_up,
};
use crate::proto::{
    GATEWAY_TRADE_EVENT_FRAME_CEILING_BYTES, LeaseKeysIn, LeaseKeysOut, TradeDown, TradeUp,
};

const CEILING: u32 = GATEWAY_TRADE_EVENT_FRAME_CEILING_BYTES;

thread_local! {
    /// This test's lease over the test table: the writer's half, and the reader's, which takes each declaration in as
    /// it is written.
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

/// `value`'s named body in `codec` as this test's lease writes it (its keys as numbers).
fn wire(codec: BodyCodec, value: &impl serde::Serialize) -> Vec<u8> {
    let mut buffer = Vec::new();
    written(&mut buffer, |b| {
        b.extend(encode_frame(codec, value).expect("encodes"));
        true
    });
    buffer
}

fn order() -> OrderRequest {
    OrderRequest {
        order_client_id: key("S00A307k3x9q2m7d1p4CSSLR2"),
        venue: vike_model::Venue::Binance,
        symbol: "BTCUSDT.P".into(),
        side: 1,
        qty: 0.002,
        order_type: OrderType::Market,
        price: Some(65_972.8),
        timestamp: 1_784_710_420_755,
        ..OrderRequest::default()
    }
}

fn fill() -> FillEvent {
    FillEvent {
        trade_id: TradeId::new("5233849823").expect("an id"),
        order_client_id: key("S00A307k3x9q2m7d1p4CSSLR2"),
        venue: vike_model::Venue::Binance,
        symbol: "BTCUSDT.P".into(),
        side: -1,
        last_qty: 0.002,
        last_price: 65_972.8,
        commission: -0.0,
        commission_asset: vike_model::Asset::from_word("USDT"),
        liquidity_side: LiquiditySide::Taker,
        timestamp: 1_784_710_420_755,
        mark_price: Some(f64::MIN_POSITIVE / 4.0),
        position_side: PositionSide::Short,
    }
}

/// The lease the frames below cross: `binance#ALT`'s.
fn lease() -> AccountRef {
    AccountRef::from_word("binance#ALT").expect("a key")
}

/// `event` on [`lease`]'s ring.
fn event(event: Event) -> TradeDown {
    event_of(lease(), event)
}

fn event_of(account: AccountRef, event: Event) -> TradeDown {
    TradeDown::Event {
        account,
        gateway_epoch: 0x5a3c_9e1f_77d2_4b10,
        sequence: 1043,
        timestamp_ms: 1_784_710_420_755,
        replayed: true,
        event,
    }
}

/// The five server frames of one market order that fills at once.
fn hot_down() -> Vec<TradeDown> {
    let id = key("S00A307k3x9q2m7d1p4CSSLR2");
    vec![
        TradeDown::CommandAck { command_sequence: 42 },
        event(Event::OrderSubmitted(OrderSubmitted { order_client_id: id, timestamp: 7 })),
        event(Event::OrderAccepted(OrderAccepted {
            order_client_id: id,
            venue_order_id: Some("8389765591357413651".into()),
            timestamp: 8,
        })),
        event(Event::OrderAccepted(OrderAccepted {
            order_client_id: id,
            venue_order_id: None,
            timestamp: 8,
        })),
        event(Event::Fill(fill())),
        event(Event::OrderFilled(OrderFilled { order_client_id: id, fill: fill(), timestamp: 9 })),
    ]
}

/// One whole compact frame's BODY (the prefix checked against the length and dropped).
fn body_of(frame: &[u8]) -> &[u8] {
    let len = u32::from_be_bytes(frame[..4].try_into().expect("a prefix"));
    assert_eq!(len as usize, frame.len() - 4, "the prefix states the body's length");
    &frame[4..]
}

fn compact_up(frame: &TradeUp) -> Vec<u8> {
    let mut buffer = Vec::new();
    assert!(
        written(&mut buffer, |b| encode_compact_up(b, frame, CEILING)),
        "{frame:?} has a compact form"
    );
    buffer
}

fn compact_down(frame: &TradeDown) -> Vec<u8> {
    let mut buffer = Vec::new();
    assert!(
        written(&mut buffer, |b| encode_compact_down(b, frame, CEILING, lease())),
        "{frame:?} has a compact form"
    );
    buffer
}

/// Named msgpack of a value (its orders' text through the test table): what "the same value" means for a float
/// too (its bits, sign and payload included).
fn named(value: &impl serde::Serialize) -> Vec<u8> {
    with_order_table(&table(), || encode_frame(BodyCodec::Msgpack, value)).expect("encodes")
}

/// [`decode_trade_up`] by this test's lease in the test table.
fn up_of(body: &[u8], compact: bool) -> std::io::Result<TradeUp> {
    LEASE.with(|(_, keys)| decode_trade_up(body, compact, &table(), keys))
}

/// [`decode_trade_down`] by this test's lease in the test table.
fn down_of(body: &[u8], compact: Option<AccountRef>) -> std::io::Result<TradeDown> {
    LEASE.with(|(_, keys)| decode_trade_down(body, compact, &table(), keys))
}

#[test]
fn every_hot_frame_reads_back_as_the_value_written() {
    let mut rare = order();
    rare.order_type = OrderType::TrailingTakeProfit;
    rare.time_in_force = TimeInForce::Gtd;
    rare.gtd_expiry = Some(-5);
    rare.linked_order_ids = keys(&["a", "", "ü"]);
    rare.parent_order_id = Some(key("p"));
    rare.margin_mode = Some(MarginMode::Isolated);
    rare.account = Some(vike_model::accounts::account_keys::AccountLabel::Default);
    rare.data_delay = Some(vike_model::StreamDelay::Delayed { lag_ms: Some(900) });
    rare.trail_percent = Some(f64::from_bits(0x7ff8_0000_0000_0001));
    for order in [order(), rare] {
        let frame = TradeUp::Submit { command_sequence: u64::MAX, order };
        let bytes = compact_up(&frame);
        let back = up_of(body_of(&bytes), true).expect("reads back");
        assert_eq!(named(&back), named(&frame));
    }
    for frame in hot_down() {
        let bytes = compact_down(&frame);
        let back = down_of(body_of(&bytes), Some(lease())).expect("reads back");
        assert_eq!(named(&back), named(&frame));
        assert_eq!(back, frame);
    }
}

#[test]
fn an_event_leaves_its_leases_account_unsaid_and_names_any_other() {
    let submitted =
        || Event::OrderSubmitted(OrderSubmitted { order_client_id: key("c"), timestamp: 7 });
    let own = compact_down(&event(submitted()));
    let other = event_of(AccountRef::from_word("bybit").expect("a key"), submitted());
    let named_other = compact_down(&other);
    // The lease's own account is `0`; any other its number on the lease (declared ahead), never its word.
    assert_eq!(named_other.len(), own.len());
    assert!(!named_other.windows(5).any(|w| w == b"bybit"), "no account word crosses");
    // So a frame of another account arrives naming it, for the client's misroute check to refuse.
    assert_eq!(down_of(body_of(&named_other), Some(lease())).expect("reads"), other);
}

/// **A paper fill's trade id crosses as its order's key and its count** (decision 0317's N5″ amendment), never its
/// `paper-…` text, and reads back as the same id; a venue's id stays its text (`hot_down`'s fills).
#[test]
fn a_paper_trade_id_crosses_as_its_keys_numbers_and_its_count() {
    let id = key("S00A307k3x9q2m7d1p4CSSLR2");
    let paper = FillEvent { trade_id: TradeId::paper(id, 3), ..fill() };
    let filled = OrderFilled { order_client_id: id, fill: paper.clone(), timestamp: 9 };
    for frame in [event(Event::Fill(paper)), event(Event::OrderFilled(filled))] {
        let bytes = compact_down(&frame);
        assert!(!bytes.windows(6).any(|w| w == b"paper-"), "no paper text crosses");
        assert_eq!(down_of(body_of(&bytes), Some(lease())).expect("reads back"), frame);
    }
}

#[test]
fn every_lifetime_and_side_has_its_place() {
    for &tif in TimeInForce::ALL {
        let frame = TradeUp::Submit {
            command_sequence: 1,
            order: OrderRequest { time_in_force: tif, ..order() },
        };
        assert_eq!(up_of(body_of(&compact_up(&frame)), true).expect("reads"), frame);
    }
    for liquidity_side in [LiquiditySide::Maker, LiquiditySide::Taker, LiquiditySide::Unknown] {
        for position_side in [PositionSide::Both, PositionSide::Long, PositionSide::Short] {
            let frame = event(Event::Fill(FillEvent { liquidity_side, position_side, ..fill() }));
            assert_eq!(
                down_of(body_of(&compact_down(&frame)), Some(lease())).expect("reads"),
                frame
            );
        }
    }
}

#[test]
fn a_frame_off_the_hot_path_is_left_to_the_named_codec() {
    let mut buffer = vec![9, 9];
    assert!(!encode_compact_up(&mut buffer, &TradeUp::Ping, CEILING));
    assert!(!encode_compact_up(
        &mut buffer,
        &TradeUp::SubmitBatch { command_sequence: 1, orders: vec![order()] },
        CEILING
    ));
    // Outside a lease's scope no key can be written: named.
    assert!(!encode_compact_up(
        &mut buffer,
        &TradeUp::Submit { command_sequence: 1, order: order() },
        CEILING
    ));
    assert!(!encode_compact_down(&mut buffer, &TradeDown::Heartbeat, CEILING, lease()));
    let rejected = event(Event::OrderRejected(OrderRejected {
        order_client_id: key("c"),
        timestamp: 1,
        cause: None,
        error: None,
    }));
    assert!(!encode_compact_down(&mut buffer, &rejected, CEILING, lease()));
    // Over its ceiling: named, which refuses it by its own rule.
    let ack = TradeDown::CommandAck { command_sequence: 1 };
    assert!(!encode_compact_down(&mut buffer, &ack, 8, lease()));
    assert_eq!(buffer, [9, 9], "a frame left to the named codec adds nothing");
    // An order kind with no code (a venue's own word) has no compact form either.
    let unrecognized =
        OrderRequest { order_type: OrderType::Unrecognized("iceberg".into()), ..order() };
    let unrecognized = TradeUp::Submit { command_sequence: 1, order: unrecognized };
    assert!(!written(&mut buffer, |b| encode_compact_up(b, &unrecognized, CEILING)));
    assert_eq!(buffer, [9, 9]);
    // Frames already in the batch are kept.
    assert!(encode_compact_down(&mut buffer, &ack, 64, lease()));
    assert_eq!(&buffer[..2], &[9, 9]);
}

#[test]
fn a_named_reader_refuses_a_compact_body_and_never_reads_a_value() {
    let submit = compact_up(&TradeUp::Submit { command_sequence: 1, order: order() });
    assert!(body_of(&submit).starts_with(&COMPACT_BODY_MAGIC));
    assert!(decode_body::<TradeUp>(body_of(&submit)).is_err());
    assert!(BodyCodec::of(body_of(&submit)) == BodyCodec::Json, "no named codec claims the magic");
    for frame in hot_down() {
        assert!(decode_body::<TradeDown>(body_of(&compact_down(&frame))).is_err(), "{frame:?}");
    }
}

#[test]
fn a_lease_that_did_not_agree_the_form_refuses_a_compact_body_and_reads_named_ones() {
    let frame = TradeUp::Submit { command_sequence: 1, order: order() };
    let compact = compact_up(&frame);
    let err = up_of(body_of(&compact), false).expect_err("not agreed");
    assert!(err.to_string().contains("did not agree"), "{err}");
    let down = compact_down(&TradeDown::CommandAck { command_sequence: 3 });
    assert!(down_of(body_of(&down), None).is_err());
    // A named body reads the same on either lease.
    let (msgpack, json) = (wire(BodyCodec::Msgpack, &frame), wire(BodyCodec::Json, &frame));
    for compact in [true, false] {
        assert_eq!(up_of(&msgpack[4..], compact).expect("named"), frame);
        assert_eq!(up_of(&json[4..], compact).expect("json"), frame);
    }
}

#[test]
fn a_compact_body_cut_short_or_running_on_is_refused() {
    let mut bodies = vec![compact_up(&TradeUp::Submit { command_sequence: 1, order: order() })];
    bodies.extend(hot_down().iter().map(compact_down));
    for frame in &bodies {
        let body = body_of(frame);
        for cut in COMPACT_BODY_MAGIC.len()..body.len() {
            let up = up_of(&body[..cut], true);
            let down = down_of(&body[..cut], Some(lease()));
            assert!(up.is_err() && down.is_err(), "a body cut at {cut} of {} read", body.len());
        }
        let longer = [body, &[0]].concat();
        assert!(up_of(&longer, true).is_err() && down_of(&longer, Some(lease())).is_err());
    }
}

#[test]
fn the_compact_form_is_agreed_only_between_one_program_and_itself() {
    use crate::proto::{trade_compact_feature, trade_compact_word};
    let features = vec!["gateway_trade".to_string(), trade_compact_feature("abc")];
    assert_eq!(trade_compact_word(&features, Some("abc")).as_deref(), Some("trade_compact=abc"));
    assert_eq!(trade_compact_word(&features, Some("abd")), None, "another program");
    assert_eq!(trade_compact_word(&features, Some("ab")), None, "a prefix of the program");
    assert_eq!(trade_compact_word(&features, None), None, "a client that states none");
    assert_eq!(
        trade_compact_word(&["gateway_trade".to_string()], Some("abc")),
        None,
        "an older daemon"
    );
    assert_eq!(trade_compact_word(&[trade_compact_feature("")], Some("")), None, "an empty build");
}

#[test]
fn a_kind_of_the_other_direction_is_refused() {
    let up = compact_up(&TradeUp::Submit { command_sequence: 1, order: order() });
    assert!(down_of(body_of(&up), Some(lease())).is_err());
    let down = compact_down(&TradeDown::CommandAck { command_sequence: 1 });
    assert!(up_of(body_of(&down), true).is_err());
    let unknown = [&COMPACT_BODY_MAGIC[..], &[0xee]].concat();
    assert!(up_of(&unknown, true).is_err() && down_of(&unknown, Some(lease())).is_err());
}

/// An order key crosses the compact form as its sender's numbers: one the reader was never told of is refused, and so
/// is one whose suffix no mint writes, as the named form refuses them.
#[test]
fn an_order_key_crosses_the_compact_form_as_its_numbers() {
    let up = TradeUp::Submit { command_sequence: 3, order: order() };
    let bytes = compact_up(&up);
    assert_eq!(up_of(body_of(&bytes), true).expect("reads back"), up);
    let fresh = LeaseKeysIn::default();
    let err = decode_trade_up(body_of(&bytes), true, &table(), &fresh).expect_err("undeclared");
    assert!(err.to_string().contains("not declared"), "{err}");
    // the prefix, the magic, the kind and the sequence, then the key: its row, its number, its suffix's three bytes
    let generation = 4 + COMPACT_BODY_MAGIC.len() + 1 + 8 + 4 + 8 + 2;
    let mut past = bytes;
    past[generation] = 200;
    let err = up_of(body_of(&past), true).expect_err("a suffix no mint writes");
    assert!(err.to_string().contains("no mint writes"), "{err}");
}

/// What the compact form writes as TEXT, by the expression its writer hands `put_str` / `put_opt_str`, each with its
/// reason (`vike_hub_protocol::test_support::wire_text`'s): a venue's own ids. A venue, an order's kind and lifetime and
/// a fill's sides are codes, a symbol, an account, a label and an asset the lease's numbers (the module doc).
const COMPACT_TEXT: &[(&str, &str)] = &[
    ("&trade_id.text()", vike_hub_protocol::test_support::wire_text::VENUE),
    (
        "venue_order_id.as_ref().map(|v| v.as_str())",
        vike_hub_protocol::test_support::wire_text::VENUE,
    ),
];

/// **Every text the compact form writes is on [`COMPACT_TEXT`]** (the owner's rule: the wire carries numbers): the
/// form is no serde, so its writers' text calls are read from the source; a new one, a venue's word or an id where a
/// code would do, fails here.
#[test]
fn every_text_the_compact_form_writes_is_pinned() {
    let source = include_str!("compact.rs");
    let mut found = std::collections::BTreeSet::new();
    for call in ["put_str(w, ", "put_opt_str(w, "] {
        for (at, _) in source.match_indices(call) {
            let rest = &source[at + call.len()..];
            let (mut depth, mut end) = (0_usize, rest.len());
            for (i, c) in rest.char_indices() {
                match c {
                    '(' => depth += 1,
                    ')' if depth == 0 => {
                        end = i;
                        break;
                    }
                    ')' => depth -= 1,
                    _ => {}
                }
            }
            let arg = rest[..end].split_whitespace().collect::<Vec<_>>().join(" ");
            // `put_opt_str`'s own body hands its value on
            if arg != "v" {
                found.insert(arg);
            }
        }
    }
    vike_hub_protocol::test_support::wire_text::assert_pinned(
        "compact trade form",
        &found,
        COMPACT_TEXT,
    );
}
