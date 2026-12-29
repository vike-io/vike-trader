#![cfg(feature = "trade")]
//! **The lease's msgpack frames: the same values as JSON, chosen per connection; keys only, and an A daemon refused by
//! name.**
//!
//! The switch is the connection's (`vike_hub_protocol::frame::BodyCodec`, `client::GatewayClient`'s module doc): a client
//! writes msgpack to a daemon that advertised `wire_msgpack`, the daemon answers in the codec the request came in, and
//! every reader reads either body. In either codec an order key is its SENDER's numbers behind a declaration
//! (`src/proto/order_keys.rs`'s module doc), so every frame below crosses a lease's writer and reader.
//!
//! * every golden `TradeUp` and `TradeDown` frame (`fixtures/gatewayhub_wire/`), read in order as one lease (its opening
//!   declaration taken in), crosses msgpack and decodes to the value its JSON decodes to, read back as the same JSON
//!   text under the test table, so every order (its text), every integer and every finite `f64` (shortest round trip:
//!   the text is injective) is identical; the sizes are printed;
//! * the money of an order and of a fill keeps its BITS through msgpack, the float classes that bite included;
//! * a body that is neither codec's frame is `InvalidData`, the fault the daemon answers with `TradeBye::Protocol`;
//! * the codec both ways: a daemon that advertises `wire_msgpack` is written msgpack from the `TradeOpen` on; one that
//!   does not is written JSON; under either, a `Bye(Protocol)` (what the daemon says when it cannot decode a frame)
//!   leaves no order unanswered: each written, unacknowledged submit gets its terminal reject;
//! * an A daemon (decision 0317's first format step: it advertises `gateway_trade_order_keys`, not
//!   `gateway_trade_order_keys_only`) is refused by name before the `TradeOpen` is written: `NotOffered`, "Nothing was
//!   sent", and the peer sees no open, no request and no lease frame.
//!
//! The daemon's half (it answers in the request's codec, refuses an undecodable msgpack frame by name, an older
//! client is answered in JSON, and an A tradehub's `TradeOpen` is refused with `TradeWireTooOld`) is
//! `crates/vike-gatewayhub/tests/trade/lease_codec.rs`, `crates/vike-gatewayhub/tests/server/session_codec.rs` and
//! `crates/vike-gatewayhub/tests/trade/trade_wire.rs`.

use std::io::{Cursor, ErrorKind};
use std::path::PathBuf;
use std::time::Duration;

use serde::Serialize;
use serde::de::DeserializeOwned;
use vike_execution::{ExecutionClient, Ingest};
use vike_gatewayhub_client::client::TradeLeaseOpenError;
use vike_gatewayhub_client::proto::{
    FEATURE_GATEWAY_TRADE_ORDER_KEYS, LeaseKeysIn, LeaseKeysOut, TradeBye, TradeDown, TradeUp,
};
use vike_gatewayhub_client::test_support::fake_trade_peer;
use vike_gatewayhub_client::trade::{LEASE_CLOSED_SUBMIT_REASON, TradeLeaseBuilder};
use vike_hub_protocol::call::HubCallError;
use vike_hub_protocol::features::FEATURE_WIRE_MSGPACK;
use vike_hub_protocol::frame::{
    BodyCodec, decode_body, encode_frame, read_frame_raw, write_frame_as,
};
use vike_hub_protocol::test_support::Goldens;
use vike_model::events::{Event, FillEvent, LiquiditySide, OrderFilled, PositionSide, TradeId};
use vike_model::orders::client_id::OrderKeyDeclarations;
use vike_order_sessions::test_support::{in_table, table};

use fake_trade_peer::{Seen, TradePeer, TradePeerConfig, accepted, open, order, rejects};
use vike_log::poll::wait_until;

const WAIT: Duration = Duration::from_secs(5);
const TRADE_UP: &str = "fixtures/gatewayhub_wire/v1_trade_up.jsonl";
const TRADE_DOWN: &str = "fixtures/gatewayhub_wire/v1_trade_down.jsonl";

fn goldens() -> Goldens {
    Goldens::at(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."))
}

/// `msg`'s frame BODY in `codec` (msgpack behind its magic): a value that names no order, since a key is written only
/// inside a lease ([`Lease::cross`]).
fn body_of(codec: BodyCodec, msg: &impl Serialize) -> std::io::Result<Vec<u8>> {
    Ok(encode_frame(codec, msg)?.split_off(4))
}

/// `msg` appended to `buffer` as one whole frame in `codec`, its length prefix set.
fn framed(buffer: &mut Vec<u8>, codec: BodyCodec, msg: &impl Serialize) -> std::io::Result<()> {
    write_frame_as(buffer, codec, msg)
}

/// A lease frame either way: its declaration's spelling.
trait Leased: Serialize + DeserializeOwned {
    fn declaring(due: OrderKeyDeclarations) -> Self;
    fn declared(self) -> Result<OrderKeyDeclarations, Self>;
}

impl Leased for TradeUp {
    fn declaring(due: OrderKeyDeclarations) -> TradeUp {
        TradeUp::OrderSessions(due)
    }

    fn declared(self) -> Result<OrderKeyDeclarations, TradeUp> {
        match self {
            TradeUp::OrderSessions(due) => Ok(due),
            frame => Err(frame),
        }
    }
}

impl Leased for TradeDown {
    fn declaring(due: OrderKeyDeclarations) -> TradeDown {
        TradeDown::OrderSessions(due)
    }

    fn declared(self) -> Result<OrderKeyDeclarations, TradeDown> {
        match self {
            TradeDown::OrderSessions(due) => Ok(due),
            frame => Err(frame),
        }
    }
}

/// One lease over the test table: a writer, and the reader that takes in what it declares.
#[derive(Default)]
struct Lease {
    out: LeaseKeysOut,
    keys: LeaseKeysIn,
}

impl Lease {
    /// `frame` written in `codec` as a lease writes it (the declarations it needs ahead of it) and read back by this
    /// lease's reader: the frame read, and the BODIES written, its declarations' and its own.
    fn cross<T: Leased>(&self, codec: BodyCodec, frame: &T) -> (T, Vec<Vec<u8>>) {
        let mut wire = Vec::new();
        self.out
            .write_frame(
                &mut wire,
                &table(),
                |w| framed(w, codec, frame),
                |w, due| framed(w, codec, &T::declaring(due)),
            )
            .expect("the lease writes it");
        let (mut read, mut bodies) = (None, Vec::new());
        let mut cursor = Cursor::new(wire);
        while let Ok(body) = read_frame_raw(&mut cursor) {
            let got: T =
                self.keys.read_frame(&table(), || decode_body(&body)).expect("the lease reads it");
            match got.declared() {
                Ok(due) => self.keys.take(due, &table()).expect("a declaration in bounds"),
                Err(got) => read = Some(got),
            }
            bodies.push(body);
        }
        (read.expect("the frame after its declarations"), bodies)
    }
}

/// Every golden line of `rel`, in order, through msgpack: read by the golden's own lease reader (its opening
/// declaration taken in), crossed by a lease as msgpack, the same JSON text under the test table as the JSON read.
/// Returns `(JSON bytes, msgpack bytes)` summed over the file, declarations included.
fn crosses_msgpack<T: Leased>(rel: &str) -> (usize, usize) {
    let (golden, lease) = (LeaseKeysIn::default(), Lease::default());
    let (mut json_bytes, mut msgpack_bytes) = (0, 0);
    let lines = goldens().lines(rel);
    assert!(!lines.is_empty(), "{rel} holds goldens");
    for line in lines {
        json_bytes += line.len();
        let from_json: T =
            golden.read_frame(&table(), || decode_body(line.as_bytes())).expect("a golden decodes");
        let from_json = match from_json.declared() {
            Ok(due) => {
                golden.take(due, &table()).expect("a golden declaration is in bounds");
                continue;
            }
            Err(frame) => frame,
        };
        let (from_msgpack, bodies) = lease.cross(BodyCodec::Msgpack, &from_json);
        for body in &bodies {
            assert_eq!(BodyCodec::of(body), BodyCodec::Msgpack, "{line}");
            msgpack_bytes += body.len();
        }
        assert_eq!(
            in_table(|| serde_json::to_string(&from_msgpack)).expect("encodes"),
            in_table(|| serde_json::to_string(&from_json)).expect("encodes"),
            "a value moved through msgpack: {line}"
        );
    }
    (json_bytes, msgpack_bytes)
}

#[test]
fn every_golden_lease_frame_crosses_msgpack_with_the_values_its_json_carries() {
    let (up_json, up_msgpack) = crosses_msgpack::<TradeUp>(TRADE_UP);
    let (down_json, down_msgpack) = crosses_msgpack::<TradeDown>(TRADE_DOWN);
    println!(
        "LEASE-CODEC golden TradeUp: {up_json} B json, {up_msgpack} B msgpack; TradeDown: {down_json} B json, \
         {down_msgpack} B msgpack"
    );
    assert!(up_msgpack < up_json && down_msgpack < down_json, "msgpack is the smaller spelling");
}

/// The float classes a price, a size or a commission can take, the ones JSON text and a careless codec get wrong.
const MONEY: [f64; 9] = [
    0.1 + 0.2,
    -0.0,
    f64::MIN_POSITIVE,
    f64::MIN_POSITIVE / 4.0, // subnormal
    5e-324,
    f64::MAX,
    -123_456_789.123_456_79,
    1e-8,
    0.000_001_234_567_890_123,
];

#[test]
fn the_money_of_an_order_and_of_a_fill_keeps_its_bits_through_msgpack() {
    let lease = Lease::default();
    for (i, money) in MONEY.into_iter().enumerate() {
        let mut submit = order(&format!("m{i}"));
        submit.qty = money;
        submit.price = Some(-money);
        submit.trigger_price = Some(money / 3.0);
        let up = TradeUp::Submit { command_sequence: 1, order: submit };
        let (TradeUp::Submit { order: got, .. }, _) = lease.cross(BodyCodec::Msgpack, &up) else {
            panic!("a submit decodes as a submit")
        };
        assert_eq!(got.qty.to_bits(), money.to_bits(), "qty {money:e}");
        assert_eq!(got.price.map(f64::to_bits), Some((-money).to_bits()), "price {money:e}");
        assert_eq!(got.trigger_price.map(f64::to_bits), Some((money / 3.0).to_bits()));

        let fill = FillEvent {
            trade_id: TradeId::new(format!("t{i}")).expect("an id"),
            order_client_id: vike_order_sessions::test_support::key(&format!("m{i}")),
            venue: vike_model::Venue::Binance,
            symbol: "BTCUSDT".into(),
            side: -1,
            last_qty: money,
            last_price: -money,
            commission: money / 7.0,
            commission_asset: vike_model::Asset::from_word("USDT"),
            liquidity_side: LiquiditySide::Maker,
            timestamp: i64::MAX,
            mark_price: Some(money),
            position_side: PositionSide::Both,
        };
        let down = TradeDown::Event {
            account: vike_model::accounts::account_keys::AccountRef::from_word("binance")
                .expect("a key"),
            gateway_epoch: u64::MAX,
            sequence: 1,
            timestamp_ms: i64::MIN,
            replayed: false,
            event: Event::OrderFilled(OrderFilled {
                order_client_id: vike_order_sessions::test_support::key(&format!("m{i}")),
                fill: fill.clone(),
                timestamp: 7,
            }),
        };
        let (
            TradeDown::Event {
                gateway_epoch, timestamp_ms, event: Event::OrderFilled(got), ..
            },
            _,
        ) = lease.cross(BodyCodec::Msgpack, &down)
        else {
            panic!("a fill decodes as a fill")
        };
        assert_eq!((gateway_epoch, timestamp_ms), (u64::MAX, i64::MIN));
        let bits = |f: &FillEvent| {
            [f.last_qty, f.last_price, f.commission, f.mark_price.unwrap_or(f64::NAN)]
                .map(f64::to_bits)
        };
        assert_eq!(bits(&got.fill), bits(&fill), "fill money {money:e}");
        assert_eq!(got.fill, fill);
    }
}

/// msgpack carries a non-finite `f64` as its bits, where JSON writes `null`; the client still refuses such an
/// order before it is written (`ledger.rs`'s `screen_finite`), so the lease never carries one either way.
#[test]
fn a_non_finite_float_keeps_its_bits_through_msgpack_where_json_writes_null() {
    let nan = f64::from_bits(0x7ff8_0000_dead_beef);
    for value in [nan, f64::INFINITY, f64::NEG_INFINITY] {
        let body = body_of(BodyCodec::Msgpack, &value).expect("encodes");
        let back: f64 = decode_body(&body).expect("decodes");
        assert_eq!(back.to_bits(), value.to_bits());
        assert_eq!(body_of(BodyCodec::Json, &value).expect("encodes"), b"null");
    }
}

#[test]
fn a_body_that_is_neither_codecs_frame_is_invalid_data() {
    let lease = Lease::default();
    let submit = TradeUp::Submit { command_sequence: 1, order: order("t") };
    let (_, bodies) = lease.cross(BodyCodec::Msgpack, &submit);
    let mut truncated = bodies.last().expect("the submit's body").clone();
    truncated.truncate(truncated.len() / 2);
    // msgpack's magic over `0xc1` (the one marker msgpack never uses), a cut msgpack body, a JSON body naming no
    // verb, and another NUL-led magic; read by the lease that declared the submit's order, so the cut is the fault.
    let bodies: [&[u8]; 4] = [b"\0MPK\xc1", truncated.as_slice(), br#"{"NoSuchVerb":1}"#, b"\0BAR"];
    for body in bodies {
        let err = lease
            .keys
            .read_frame(&table(), || decode_body::<TradeUp>(body))
            .expect_err("not a frame");
        assert_eq!(err.kind(), ErrorKind::InvalidData, "{body:?}: {err}");
    }
    for codec in [BodyCodec::Json, BodyCodec::Msgpack] {
        let body = body_of(codec, &TradeUp::Ping).expect("encodes");
        assert_eq!(decode_body::<TradeUp>(&body).expect("decodes"), TradeUp::Ping, "{codec:?}");
    }
}

/// A daemon that does not advertise the codec (every string but `wire_msgpack`): the lease is JSON.
fn a_json_daemon() -> TradePeerConfig {
    let config = TradePeerConfig::new();
    let features = config.features.iter().filter(|f| *f != FEATURE_WIRE_MSGPACK).cloned().collect();
    config.with_features(features)
}

/// An A daemon (deploy A, decision 0317's first format step): every string but keys only, and the word A advertises
/// for its text-and-keys lease.
fn an_a_daemon() -> TradePeerConfig {
    let config = TradePeerConfig::new();
    let mut features: Vec<String> = config
        .features
        .iter()
        .filter(|f| *f != FEATURE_GATEWAY_TRADE_ORDER_KEYS)
        .cloned()
        .collect();
    features.push("gateway_trade_order_keys".to_string());
    config.with_features(features)
}

/// Whether the `TradeOpen` came in msgpack against `config`; an order and an event cross the lease.
fn lease_against(config: TradePeerConfig) -> bool {
    let peer = TradePeer::start(config);
    let (session, mut lane) = open(&peer, "tradehub-1");
    let msgpack = peer
        .seen()
        .iter()
        .find_map(|s| match s {
            Seen::Open { msgpack, .. } => Some(*msgpack),
            _ => None,
        })
        .expect("a TradeOpen");
    let mut exec = session.execution_client();
    let mut sent = order("c1");
    sent.qty = 0.1 + 0.2;
    exec.submit(&sent, &table()).expect("the gateway client answers Ok");
    assert!(wait_until(WAIT, || peer.received_through("tradehub-1") >= 1));
    let got = peer.ups().into_iter().find_map(|f| match f {
        TradeUp::Submit { order, .. } => Some(order),
        _ => None,
    });
    assert_eq!(got, Some(sent), "the order crossed whole");
    peer.push_event(accepted("c1"));
    let seen = lane.collect_until(WAIT, 1, |i| matches!(i, Ingest::GatewayEvent(_)));
    assert!(
        matches!(seen.first(), Some(Ingest::GatewayEvent(g)) if g.event == accepted("c1")),
        "the event crossed whole: {seen:?}"
    );
    msgpack
}

#[test]
fn a_daemon_that_advertises_the_codec_is_written_msgpack_and_the_lease_runs() {
    assert!(lease_against(TradePeerConfig::new()));
}

#[test]
fn a_daemon_without_the_codec_is_written_json_and_the_lease_runs() {
    assert!(!lease_against(a_json_daemon()));
}

/// The client refuses an A daemon by name BEFORE its `TradeOpen` (`client::GatewayClient::open_trade`): a lease of keys
/// only has nothing to say to a peer that reads text, so no open, no order and no declaration reaches it, and the
/// refusal says what to update.
#[test]
fn an_a_daemon_is_refused_by_name_and_nothing_is_sent() {
    let peer = TradePeer::start(an_a_daemon());
    let (events, _lane) = fake_trade_peer::lane();
    let refused =
        TradeLeaseBuilder::new(peer.link(), fake_trade_peer::account("tradehub-1"), events)
            .with_timings(fake_trade_peer::fast_trade_timings())
            .open()
            .expect_err("an A daemon is refused");
    match refused {
        TradeLeaseOpenError::Link(HubCallError::NotOffered { feature, text }) => {
            assert_eq!(feature, FEATURE_GATEWAY_TRADE_ORDER_KEYS);
            assert!(text.contains("does not speak order keys"), "{text}");
            assert!(text.contains("Nothing was sent"), "{text}");
        }
        other => panic!("refused by name, not {other:?}"),
    }
    // The client dialled and read the daemon's features; nothing after the handshake reached the peer.
    assert!(peer.hellos() >= 1, "the client dialled");
    let sent = wait_until(Duration::from_millis(250), || {
        peer.seen()
            .iter()
            .any(|s| matches!(s, Seen::Open { .. } | Seen::Rpc { .. } | Seen::Up { .. }))
    });
    assert!(!sent, "the peer saw an open, a request or a lease frame: {:?}", peer.seen());
}

/// What the daemon says when it cannot decode a frame, under either codec: the written, unacknowledged submits
/// were not read, and each gets its terminal reject; none vanishes.
fn a_protocol_bye_rejects_the_unacknowledged_submits(config: TradePeerConfig) {
    let peer = TradePeer::start(config.never_ack());
    let (session, mut lane) = open(&peer, "tradehub-1");
    let mut exec = session.execution_client();
    exec.submit(&order("w1"), &table()).expect("the gateway client answers Ok");
    exec.submit(&order("w2"), &table()).expect("the gateway client answers Ok");
    assert!(wait_until(WAIT, || peer.received_through("tradehub-1") >= 2));
    let why = "gatewayhub: an undecodable trade frame: a frame it could not read";
    assert!(peer.send(&TradeDown::Bye(TradeBye::Protocol(why.into()))));
    let mut rejected = rejects(&lane.collect_until(WAIT, 2, |_| true));
    rejected.sort();
    assert_eq!(
        rejected,
        [
            ("w1".to_string(), LEASE_CLOSED_SUBMIT_REASON.to_string()),
            ("w2".to_string(), LEASE_CLOSED_SUBMIT_REASON.to_string()),
        ]
    );
    assert!(session.unknown_orders().is_empty(), "nothing is both rejected and unknown");
}

#[test]
fn a_protocol_bye_on_a_msgpack_lease_rejects_every_unacknowledged_submit() {
    a_protocol_bye_rejects_the_unacknowledged_submits(TradePeerConfig::new());
}

#[test]
fn a_protocol_bye_on_a_json_lease_rejects_every_unacknowledged_submit() {
    a_protocol_bye_rejects_the_unacknowledged_submits(a_json_daemon());
}
