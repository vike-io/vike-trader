//! **One codec switch per connection, on the daemon's side** (`src/server/connection.rs`'s module doc), for the
//! classes the trade lease does not cover: a request written in msgpack (a client that saw `wire_msgpack` advertised)
//! is answered in msgpack, a fetch's every frame included, and one written in JSON (an older client) in JSON, with
//! the same rows; an undecodable msgpack request is refused in words on a connection that survives; and the
//! `stream` class speaks the form its `DataOpen` came in, its ticks as the tube's keyed binary bodies (version 2, no
//! symbol text) on every session, with no ask.

use crate::harness;
use vike_gatewayhub::testkit::raw_peer;

use vike_gatewayhub_client::proto::{FetchRows, FetchWhat, Request, Response};
use vike_hub_protocol::auth::Scope;
use vike_hub_protocol::features::FEATURE_WIRE_MSGPACK;
use vike_hub_protocol::frame::{
    BodyCodec, MSGPACK_BODY_MAGIC, decode_body, read_frame_raw, write_frame_as,
};
use vike_market_stream::binary_ticks::{
    BINARY_TICKS_MARKER, KEYED_TICKS_VERSION, KeyBinding, decode_stream_down_bound,
};
use vike_market_stream::wire::{StreamDown, StreamUp, SubscriptionOperation};
use vike_marketdata::{Symbol, TickQuote};
use vike_model::Venue;

use harness::{Harness, bars, test_keys};
use raw_peer::Raw;
use vike_model::InstrumentKey;

fn klines(rid: u64) -> Request {
    Request::Fetch {
        rid,
        what: FetchWhat::Klines {
            venue: "binance".into(),
            symbol: "BTCUSDT".into(),
            interval: "1m".into(),
            start_ms: 0,
            end_ms: 1,
        },
    }
}

#[test]
fn a_fetch_written_in_each_codec_is_answered_in_it_with_the_same_bars() {
    let h = Harness::start();
    let served = bars(30_000);
    let rows = served.clone();
    h.rest.set_fetch(move |_, _, _, _| Ok(FetchRows::Bars(rows.clone())));
    for codec in [BodyCodec::Msgpack, BodyCodec::Json] {
        let mut raw = Raw::open(h.addr, &test_keys(), Scope::Write);
        assert!(raw.features.iter().any(|f| f == FEATURE_WIRE_MSGPACK), "{:?}", raw.features);
        write_frame_as(&mut raw.stream, codec, &klines(9)).expect("written");
        let (mut got, mut frames) = (Vec::new(), 0);
        loop {
            let body = read_frame_raw(&mut raw.stream).expect("a frame");
            assert_eq!(BodyCodec::of(&body), codec, "every frame of the fetch");
            frames += 1;
            match decode_body::<Response>(&body).expect("decodes") {
                Response::FetchProgress(_) => {}
                Response::FetchPage { rows: FetchRows::Bars(page), .. } => got.extend(page),
                Response::FetchDone { rows, .. } => {
                    assert_eq!(rows, served.len() as u64);
                    break;
                }
                other => panic!("{other:?}"),
            }
        }
        assert!(frames >= 3, "a progress, a page and the end");
        assert_eq!(
            serde_json::to_string(&got).expect("encodes"),
            serde_json::to_string(&served).expect("encodes"),
            "{codec:?}: the bars moved"
        );
        assert!(got == served, "{codec:?}");
    }
}

#[test]
fn an_undecodable_msgpack_request_is_refused_in_words_on_a_connection_that_survives() {
    let h = Harness::start();
    let mut raw = Raw::open(h.addr, &test_keys(), Scope::Write);
    // The msgpack magic, then `0xc1`, the one marker msgpack never uses.
    let mut frame = 5u32.to_be_bytes().to_vec();
    frame.extend_from_slice(&MSGPACK_BODY_MAGIC);
    frame.push(0xc1);
    raw.send_bytes(&frame);
    let body = read_frame_raw(&mut raw.stream).expect("a reply");
    assert_eq!(BodyCodec::of(&body), BodyCodec::Msgpack, "answered in the codec it came in");
    match decode_body::<Response>(&body).expect("decodes") {
        Response::Error(words) => assert!(words.contains("undecodable"), "{words}"),
        other => panic!("{other:?}"),
    }
    write_frame_as(&mut raw.stream, BodyCodec::Msgpack, &Request::Ping).expect("written");
    let body = read_frame_raw(&mut raw.stream).expect("a reply");
    assert!(matches!(decode_body::<Response>(&body), Ok(Response::Pong)));
}

/// The stream session in each form: a `DataOpen` written in msgpack (a current datahub) gets every frame down in
/// msgpack and reads its frames up in msgpack, one in JSON (a test) stays JSON; and every session gets its ticks as
/// the tube's keyed binary body (version 2: the key and the venue code, no symbol text), whatever its form, with no
/// ask, and no feature word advertises it any more. The same quote every way.
#[test]
fn a_stream_session_speaks_its_open_form_and_its_ticks_are_keyed_binary() {
    let h = Harness::start();
    let quote = TickQuote {
        symbol: Symbol::new("BTCUSDT"),
        ..vike_marketdata::test_support::quote(7, 91_234.5, 91_235.25)
    };
    for codec in [BodyCodec::Json, BodyCodec::Msgpack] {
        let mut raw = Raw::open(h.addr, &test_keys(), Scope::Read);
        assert!(
            !raw.features.iter().any(|f| f == "stream_binary_ticks" || f == "stream_keyed_ticks"),
            "the retired words are advertised no more: {:?}",
            raw.features
        );
        let open = Request::DataOpen { venue: Venue::Binance, network: None };
        write_frame_as(&mut raw.stream, codec, &open).expect("written");
        let body = read_frame_raw(&mut raw.stream).expect("the open reply");
        assert_eq!(BodyCodec::of(&body), codec, "{codec:?}: the open reply");
        assert!(matches!(decode_body::<Response>(&body), Ok(Response::DataOpened { .. })));
        let op = SubscriptionOperation::Quotes { symbol: "BTCUSDT".into() };
        write_frame_as(&mut raw.stream, codec, &StreamUp::Subscribe { sid: 1, op, class: None })
            .expect("written");
        let mut bound: Option<u32> = None;
        loop {
            let body = read_frame_raw(&mut raw.stream).expect("a frame");
            let binary = body.first() == Some(&BINARY_TICKS_MARKER)
                && !body.starts_with(&MSGPACK_BODY_MAGIC);
            // The receiver's read: its session's venue code and what it bound the key to (`read_down_capped`).
            let binding = |k: u32| match bound {
                Some(b) if b == k => KeyBinding::Bound(Symbol::new("BTCUSDT")),
                _ => KeyBinding::Unknown,
            };
            match decode_stream_down_bound(&body, Some(Venue::Binance.code()), binding)
                .expect("decodes")
            {
                StreamDown::SubscribeOk { sid: 1, k } => {
                    assert_eq!(
                        BodyCodec::of(&body),
                        codec,
                        "{codec:?}: a frame that is not a tick"
                    );
                    bound = Some(k);
                    let sink = h.data.session(h.data.opened() - 1).sink.clone();
                    sink.quote(InstrumentKey::new(Venue::Binance, "BTCUSDT"), quote.clone());
                }
                StreamDown::Quote { quote: got, .. } => {
                    assert!(bound.is_some());
                    assert!(binary, "{codec:?}: a tick is a binary body");
                    assert_eq!(body[1], KEYED_TICKS_VERSION, "{codec:?}");
                    assert!(!body.windows(7).any(|w| w == b"BTCUSDT"), "{codec:?}: no symbol text");
                    assert_eq!(got, quote);
                    break;
                }
                StreamDown::Heartbeat => {}
                other => panic!("{other:?}"),
            }
        }
    }
}
