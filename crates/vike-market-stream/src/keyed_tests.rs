//! A frame leaves its key's own name out and keeps any other: the writer's mark, the codec forms (JSON and msgpack)
//! and the receiver's resolve, for every row that carries a name.

use vike_hub_protocol::frame::{BodyCodec, encode_reply};
use vike_marketdata::interval::BarInterval;
use vike_marketdata::{
    Bar, FundingRate, L2BookLevel, L2BookUpdate, L2BookUpdateKind, Symbol, TickQuote, TickTrade,
};

use super::*;
use crate::binary_ticks::{KeyBinding, decode_stream_down_bound};

fn quote(symbol: &str) -> StreamDown {
    StreamDown::Quote {
        k: 3,
        sequence: 1,
        quote: TickQuote {
            timestamp: 1,
            local_timestamp: 2,
            bid: 1.0,
            ask: 1.5,
            bid_size: 3.0,
            ask_size: 4.0,
            symbol: Symbol::new(symbol),
        },
    }
}

fn bar(symbol: Option<&str>) -> Bar {
    Bar { symbol: symbol.map(Symbol::new), ..Bar::ohlcv(7, 1.0, 2.0, 0.5, 1.5, 10.0) }
}

/// Every named frame kind, its rows spelling `own` (`None`: a bare bar).
fn frames(own: Option<&str>) -> Vec<StreamDown> {
    let name = own.unwrap_or("");
    vec![
        quote(name),
        StreamDown::Trade {
            k: 3,
            sequence: 2,
            trade: TickTrade {
                timestamp: 1,
                local_timestamp: 2,
                price: 1.5,
                size: 0.5,
                is_buyer_maker: true,
                symbol: Symbol::new(name),
            },
        },
        StreamDown::BookDelta {
            k: 3,
            sequence: 3,
            update: Box::new(L2BookUpdate {
                timestamp: 1,
                local_timestamp: 2,
                sequence: 3,
                kind: L2BookUpdateKind::Snapshot,
                tick_size: 0.5,
                bids: vec![L2BookLevel::new(100.0, 1.0)],
                asks: vec![],
                symbol: Symbol::new(name),
            }),
        },
        StreamDown::Seed {
            k: 3,
            sequence: 4,
            interval: BarInterval::from_word("1m").expect("an interval"),
            bars: vec![bar(own), bar(own)],
            closes: Vec::new(),
        },
        StreamDown::BarClose {
            k: 3,
            sequence: 5,
            interval: BarInterval::from_word("60t").expect("an interval"),
            bar: bar(own),
            close_ms: Some(9),
        },
        StreamDown::Forming {
            k: 3,
            sequence: 6,
            interval: BarInterval::from_word("5m").expect("an interval"),
            bar: bar(own),
        },
        StreamDown::BarFill {
            k: 3,
            sequence: 8,
            interval: BarInterval::from_word("1m").expect("an interval"),
            bars: vec![bar(own), bar(own)],
            more: true,
        },
        StreamDown::Funding {
            k: 3,
            sequence: 7,
            funding: FundingRate {
                timestamp: 1,
                symbol: name.to_string(),
                rate: 0.0001,
                interval_ms: Some(28_800_000),
                next_timestamp: None,
                predicted: None,
                price: None,
            },
        },
    ]
}

/// The decode a receiver of key 3, bound to `name`, makes of `body`.
fn received(body: &[u8], name: Symbol) -> StreamDown {
    decode_stream_down_bound(body, None, |k| {
        if k == 3 { KeyBinding::Bound(name) } else { KeyBinding::Unknown }
    })
    .expect("decodes")
}

#[test]
fn the_keys_own_name_is_left_out_and_resolved_back_in_every_codec_form() {
    let name = Symbol::new("BTCUSDT");
    for frame in frames(Some("BTCUSDT")) {
        let mut marked = frame.clone();
        assert!(mark(&mut marked, name));
        for codec in [BodyCodec::Json, BodyCodec::Msgpack] {
            let body = encode_reply(codec, &marked).expect("encodes").split_off(4);
            assert!(
                !body.windows(7).any(|w| w == b"BTCUSDT"),
                "{codec:?}: the key's name crossed as text: {frame:?}"
            );
            let back = received(&body, name);
            assert_eq!(format!("{back:?}"), format!("{frame:?}"), "{codec:?}");
        }
    }
}

#[test]
fn a_name_that_is_not_the_keys_crosses_as_itself_and_is_never_replaced() {
    let name = Symbol::new("BTCUSDT");
    for own in [Some("BTCUSDT.BINANCE"), Some(""), None] {
        for frame in frames(own) {
            let mut marked = frame.clone();
            assert!(mark(&mut marked, name));
            assert_eq!(format!("{marked:?}"), format!("{frame:?}"), "nothing to leave out");
            for codec in [BodyCodec::Json, BodyCodec::Msgpack] {
                let body = encode_reply(codec, &marked).expect("encodes").split_off(4);
                let back = received(&body, name);
                assert_eq!(format!("{back:?}"), format!("{frame:?}"), "{codec:?} {own:?}");
            }
        }
    }
}

/// The JSON a frame that keeps its name writes is the bytes it always wrote: the twins are the types' own serde.
#[test]
fn a_frame_that_keeps_its_name_writes_the_types_own_json() {
    let row = bar(Some("BTCUSDT.BINANCE"));
    let own = serde_json::to_string(&row).expect("json");
    let mut twin = serde_json::Serializer::new(Vec::new());
    BarKeyed::serialize(&row, &mut twin).expect("json");
    assert_eq!(own.as_bytes(), twin.into_inner());
    let bare = bar(None);
    let mut twin = serde_json::Serializer::new(Vec::new());
    BarKeyed::serialize(&bare, &mut twin).expect("json");
    assert_eq!(serde_json::to_string(&bare).expect("json").as_bytes(), twin.into_inner());
    assert!(serde_json::to_string(&bare).expect("json").contains(r#""symbol":null"#));
}

/// A frame whose key is not bound keeps the left-out name as [`key_name`], so the reader drops it as a stray and
/// never hands a sink a guessed name.
#[test]
fn a_left_out_name_of_a_key_not_bound_stays_unresolved() {
    let mut marked = quote("BTCUSDT");
    assert!(mark(&mut marked, Symbol::new("BTCUSDT")));
    let body = encode_reply(BodyCodec::Msgpack, &marked).expect("encodes").split_off(4);
    let back = decode_stream_down_bound(&body, None, |_| KeyBinding::Unknown).expect("decodes");
    match back {
        StreamDown::Quote { quote, .. } => assert_eq!(quote.symbol, key_name()),
        other => panic!("{other:?}"),
    }
}

/// A book update's kind crosses a binary body as its code, its JSON keeps the word.
#[test]
fn a_book_updates_kind_is_its_code_on_a_binary_body() {
    let frame = &frames(Some("X"))[2];
    let json = encode_reply(BodyCodec::Json, frame).expect("encodes");
    assert!(json.windows(10).any(|w| w == b"\"Snapshot\""));
    let packed = encode_reply(BodyCodec::Msgpack, frame).expect("encodes");
    assert!(!packed.windows(8).any(|w| w == b"Snapshot"), "no kind word in the msgpack");
}

/// **A feed's own spelling is never read as its key's**, whatever it is: a NUL (the marker this module once used, which
/// the tube's round-trip property found a book delta named, `crates/vike-gatewayhub-client/tests/event_roundtrip.rs`)
/// or any control character crosses as itself under a key bound to another name, in both codec forms and in the keyed
/// binary body.
#[test]
fn a_feeds_own_control_character_name_crosses_as_itself_under_another_key() {
    let name = Symbol::new("\u{a1}");
    for own in ["\u{0}", "\u{0}\u{0}", "\u{1}"] {
        for frame in frames(Some(own)) {
            let mut marked = frame.clone();
            assert!(mark(&mut marked, name), "{own:?}: an own name is sendable");
            assert_eq!(format!("{marked:?}"), format!("{frame:?}"), "nothing to leave out");
            for codec in [BodyCodec::Json, BodyCodec::Msgpack] {
                let body = encode_reply(codec, &marked).expect("encodes").split_off(4);
                let back = received(&body, name);
                assert_eq!(format!("{back:?}"), format!("{frame:?}"), "{codec:?} {own:?}");
            }
            let mut body = Vec::new();
            let code = vike_model::Venue::Binance.code();
            if crate::binary_ticks::encode_keyed_tick_into(
                &mut body,
                &frame,
                u32::MAX,
                code,
                Some(name),
            ) {
                let back = decode_stream_down_bound(&body[4..], Some(code), |k| {
                    if k == 3 { KeyBinding::Bound(name) } else { KeyBinding::Unknown }
                })
                .expect("decodes");
                assert_eq!(format!("{back:?}"), format!("{frame:?}"), "keyed body {own:?}");
            }
        }
    }
}

/// **The marker is a name no frame can carry**: longer than a symbol read admits, so a frame spelling it is refused
/// on read; and a sender's row already named it is refused by [`mark`] (the frame untouched, the writer's hole), never
/// sent as the key's.
#[test]
fn the_marker_is_no_readable_name_and_a_row_named_it_is_refused() {
    assert!(key_name().as_str().len() > Symbol::MAX_READ_LEN);
    let name = Symbol::new("BTCUSDT");
    for frame in frames(Some(key_name().as_str())) {
        let mut marked = frame.clone();
        assert!(!mark(&mut marked, name), "{frame:?}: a row named the marker is refused");
        assert_eq!(format!("{marked:?}"), format!("{frame:?}"), "untouched");
    }
    let mut bars = vec![bar(Some("BTCUSDT")), bar(Some(key_name().as_str()))];
    let before = bars.clone();
    assert!(!mark_bars(&mut bars, name));
    assert_eq!(bars, before, "untouched");
    // Written by hand: the frame's own serde leaves the marker out, which is the point of it.
    let mut spelled = serde_json::to_value(quote("BTCUSDT.BINANCE")).expect("json");
    spelled["Quote"]["quote"]["symbol"] = serde_json::Value::from(key_name().as_str());
    let spelled = serde_json::to_vec(&spelled).expect("json");
    let read = decode_stream_down_bound(&spelled, None, |_| KeyBinding::Bound(name));
    assert!(read.is_err(), "a frame spelling the marker is refused on read: {read:?}");
}
