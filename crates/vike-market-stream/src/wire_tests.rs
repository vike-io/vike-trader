//! Unit tests of the stream wire's tables: the stream-word maps, the sub-op lane words and the
//! start-failure round trip. The wire's BYTES are pinned elsewhere (`tests/stream_tag_fixtures.rs`,
//! over the committed `fixtures/stream_wire/` goldens).

use vike_hub_protocol::frame::{BodyCodec, decode_body, encode_reply};
use vike_hub_protocol::wire_code::CodedEnum;
use vike_marketdata::interval::BarInterval;
use vike_model::{StreamLabel, StreamWord};

use super::*;

fn interval(word: &str) -> BarInterval {
    BarInterval::from_word(word).expect("an interval")
}

/// Every word a sink is handed survives the wire, typed both ways: the receiver reads the sender's word back with
/// no text in between, through either body.
#[test]
fn the_wire_stream_word_reads_back_to_the_word_sent() {
    for text in [
        "1m",
        "15s",
        "1d",
        "60t",
        "funding",
        "tape-hole",
        "gateway-strat",
        "gateway-trade",
        "ticks",
        "quotes",
        "depth",
    ] {
        let word = StreamWord::from_word(text).expect("a stream word");
        let wire = StreamWordWire::from(word);
        assert_eq!(StreamWord::from(wire), word, "the word {text:?} must survive");
        assert_eq!(wire.to_string(), text);
        for codec in [BodyCodec::Json, BodyCodec::Msgpack] {
            let body = encode_reply(codec, &wire).expect("encodes");
            assert_eq!(decode_body::<StreamWordWire>(&body[4..]).expect("decodes"), wire);
            if codec == BodyCodec::Msgpack {
                assert!(
                    !body.windows(text.len()).any(|w| w == text.as_bytes()),
                    "{text}: a number"
                );
            }
        }
    }
    for label in StreamLabel::ALL {
        assert_eq!(StreamWordWire::from(StreamWord::Lane(label)), StreamWordWire::Lane(label));
    }
    assert_eq!(StreamWordWire::from(StreamWord::TickLink), StreamWordWire::Link);
    assert_eq!(StreamWordWire::from(StreamWord::TapeHole), StreamWordWire::TapeHole);
}

#[test]
fn a_sub_op_names_the_stream_word_its_disclosures_carry() {
    let op = SubscriptionOperation::Bars { symbol: "BTCUSDT".into(), interval: interval("5m") };
    assert_eq!(op.symbol(), "BTCUSDT");
    assert_eq!(op.stream(), StreamWordWire::Bar(interval("5m")));
    for (op, label) in [
        (SubscriptionOperation::Quotes { symbol: "X".into() }, StreamLabel::Quotes),
        (SubscriptionOperation::Trades { symbol: "X".into() }, StreamLabel::Trades),
        (SubscriptionOperation::Book { symbol: "X".into() }, StreamLabel::Book),
        (SubscriptionOperation::Depth { symbol: "X".into() }, StreamLabel::Depth),
    ] {
        assert_eq!(op.stream(), StreamWordWire::Lane(label));
        assert_eq!(op.stream().to_string(), label.word());
    }
}

/// The writer frames a seed and a book from borrowed parts under these codes (`crate::writer`): they are
/// `StreamDown`'s own.
#[test]
fn the_by_reference_codes_are_stream_downs_own() {
    let seed = StreamDown::Seed {
        k: 1,
        sequence: 1,
        interval: interval("1m"),
        bars: Vec::new(),
        closes: Vec::new(),
    };
    assert_eq!(seed.wire_code(), StreamDown::SEED_CODE);
    let book =
        StreamDown::Book { k: 1, sequence: 1, book: Box::new(vike_marketdata::L2Book::new(0.5)) };
    assert_eq!(book.wire_code(), StreamDown::BOOK_CODE);
}

/// A budget's words are a person's, made from its code where the refusal is read.
#[test]
fn a_budget_refusal_reads_in_its_old_words() {
    let err = StreamSubscriptionErrorKind::Budget {
        scope: StreamBudgetScope::SubscriptionsPerSession,
        held: 2,
        cap: 2,
    };
    assert_eq!(
        err.into_live_error("gatewayhub").to_string(),
        vike_data::DataClientError::NotNow(
            "gatewayhub budget: subscriptions per session holds 2 of 2".into()
        )
        .to_string()
    );
}

/// **A feed's refusal keeps its id across the tube**: the frame writes it beside the text, its NUMBER in msgpack and
/// its word in JSON (`vike_hub_protocol::catalog_id`), the reader puts it back, a person sees it once; a refusal with no
/// id writes no key (the bytes every older peer reads), and an older reader's wording keeps the id.
#[test]
fn a_carried_refusal_id_crosses_the_subscribe_error_frame() {
    use vike_data::DataClientError;
    use vike_utility::errors::{CarriedRefusal, Declared};

    let id = "fxcm.price.not_listening";
    let carried = CarriedRefusal::new(Some(id.to_owned()), "fxcm: the price desk is down".into());
    let frame = StreamSubscriptionErrorKind::from_live_error(&DataClientError::NotNow(carried))
        .into_frame(7);
    let json = serde_json::to_value(&frame).expect("json");
    assert_eq!(json["SubscribeError"]["refusal_id"], id, "{json}");
    assert_eq!(json["SubscribeError"]["err"]["NotNow"], "fxcm: the price desk is down", "{json}");
    for codec in [BodyCodec::Json, BodyCodec::Msgpack] {
        let body = encode_reply(codec, &frame).expect("encodes");
        if codec == BodyCodec::Msgpack {
            assert!(
                !body.windows(id.len()).any(|w| w == id.as_bytes()),
                "msgpack carries the number"
            );
        }
        let StreamDown::SubscribeError { sid: 7, err, refusal_id } =
            decode_body::<StreamDown>(&body[4..]).expect("decodes")
        else {
            panic!("{codec:?}: not the refusal")
        };
        let live = err.with_refusal_id(refusal_id).into_live_error("gatewayhub");
        assert_eq!(live.declared_id(), Some(id), "{codec:?}");
        assert_eq!(
            format!("{live:?}"),
            format!("NotNow(\"error [{id}]: fxcm: the price desk is down\")"),
            "{codec:?}: the id is shown once"
        );
    }
    let free = StreamSubscriptionErrorKind::Subscribe("venue busy".into()).into_frame(8);
    assert!(
        serde_json::to_value(&free).expect("json")["SubscribeError"].get("refusal_id").is_none()
    );
    let older = crate::legacy::as_older_kind(StreamSubscriptionErrorKind::Cap(
        CarriedRefusal::new(Some(id.to_owned()), "the pump cap is full".into()),
    ));
    assert_eq!(older.refusal().and_then(Declared::declared_id), Some(id));
}

#[test]
fn a_start_failure_crosses_the_wire_both_ways_with_its_variant_and_its_text() {
    use vike_data::DataClientError;

    let failures = [
        DataClientError::Subscribe("the OS refused a feed thread".into()),
        DataClientError::Unsupported(
            "venue's declared VenueCapabilities.live_data serves no live trade prints",
        ),
        DataClientError::Unsupported("a bridge's own reason: no live depth feed"),
        DataClientError::NotNow("gatewayhub: a join is still in progress".into()),
        DataClientError::Cap("gatewayhub: already hosting 16 tick pumps".into()),
    ];
    for original in failures {
        let wire = StreamSubscriptionErrorKind::from_live_error(&original);
        let json = serde_json::to_string(&wire).expect("encodes");
        let back: StreamSubscriptionErrorKind = serde_json::from_str(&json).expect("decodes");
        let again = back.into_live_error("gatewayhub");
        assert_eq!(again.to_string(), original.to_string(), "the text is unchanged");
        assert_eq!(std::mem::discriminant(&again), std::mem::discriminant(&original));
    }
}

#[test]
fn a_sub_op_names_its_tick_lane_and_a_bar_lane_has_none() {
    assert_eq!(
        SubscriptionOperation::Quotes { symbol: "X".into() }.lane(),
        Some(StreamLabel::Quotes)
    );
    assert_eq!(
        SubscriptionOperation::Trades { symbol: "X".into() }.lane(),
        Some(StreamLabel::Trades)
    );
    assert_eq!(SubscriptionOperation::Book { symbol: "X".into() }.lane(), Some(StreamLabel::Book));
    assert_eq!(
        SubscriptionOperation::Depth { symbol: "X".into() }.lane(),
        Some(StreamLabel::Depth)
    );
    assert_eq!(
        SubscriptionOperation::Bars { symbol: "X".into(), interval: interval("1m") }.lane(),
        None
    );
}

/// A `Subscribe` without a class is byte-for-byte the frame a peer without the feature reads and writes: the
/// field is absent, not `null`, and an older frame decodes to `None`.
#[test]
fn a_sub_without_a_class_is_the_frame_every_older_peer_speaks() {
    let op = SubscriptionOperation::Depth { symbol: "BTCUSDT".into() };
    let plain = StreamUp::Subscribe { sid: 5, op: op.clone(), class: None };
    let json = serde_json::to_string(&plain).expect("encodes");
    assert!(!json.contains("class"), "{json}");
    assert_eq!(json, r#"{"Subscribe":{"sid":5,"op":{"Depth":{"symbol":"BTCUSDT"}}}}"#);
    let back: StreamUp = serde_json::from_str(&json).expect("decodes");
    assert_eq!(back, plain);

    let raised = StreamUp::Subscribe { sid: 5, op, class: Some(DataClientSinkDelivery::Lossless) };
    let json = serde_json::to_string(&raised).expect("encodes");
    assert!(json.ends_with(r#""class":"Lossless"}}"#), "{json}");
    assert_eq!(serde_json::from_str::<StreamUp>(&json).expect("decodes"), raised);
}

/// **The pump's `Ticks` op names the link word and no tick lane**, its symbol is the symbol, and its
/// frame is the one the golden pins: the symbol alone, no grid (G4-b: the book stands on the sender's grid cell).
#[test]
fn the_ticks_op_discloses_under_the_link_word_and_has_no_lane_to_raise() {
    let op = SubscriptionOperation::Ticks { symbol: "BTCUSDT.P".into() };
    assert_eq!(op.symbol(), "BTCUSDT.P");
    assert_eq!(op.stream(), StreamWordWire::Link);
    assert_eq!(op.stream().to_string(), "ticks");
    assert_eq!(op.lane(), None, "a pump's frames are the verbs' own classes: there is no floor");

    let sub = StreamUp::Subscribe { sid: 7, op: op.clone(), class: None };
    let json = serde_json::to_string(&sub).expect("encodes");
    assert_eq!(json, r#"{"Subscribe":{"sid":7,"op":{"Ticks":{"symbol":"BTCUSDT.P"}}}}"#);
    assert_eq!(serde_json::from_str::<StreamUp>(&json).expect("decodes"), sub);
    let packed = encode_reply(BodyCodec::Msgpack, &sub).expect("msgpack");
    assert_eq!(decode_body::<StreamUp>(&packed[4..]).expect("decodes"), sub);
}

/// **A subscriber from before G4-b named a grid; the field reads as unknown and is ignored**, in either body: the op is
/// the symbol's pump on the sender's grid, whatever number the old frame carried.
#[test]
fn an_old_ticks_frame_that_names_a_grid_reads_as_the_symbols_pump() {
    let old = serde_json::json!({"Subscribe": {"sid": 7, "op": {"Ticks": {"symbol": "BTCUSDT.P", "tick_size": 0.1}}}});
    let want = StreamUp::Subscribe {
        sid: 7,
        op: SubscriptionOperation::Ticks { symbol: "BTCUSDT.P".into() },
        class: None,
    };
    assert_eq!(serde_json::from_value::<StreamUp>(old.clone()).expect("JSON"), want);
    let packed = encode_reply(BodyCodec::Msgpack, &old).expect("msgpack");
    assert_eq!(decode_body::<StreamUp>(&packed[4..]).expect("msgpack, by name"), want);
}

/// **One spelling rule for both hubs, under the limit the host names**, in the words a refused
/// subscription has always carried.
#[test]
fn a_spelling_is_refused_blank_overlong_or_with_a_control_character() {
    let quotes = |s: &str| SubscriptionOperation::Quotes { symbol: s.to_string() };
    let words = |op: SubscriptionOperation| op.refuse_spelling(8);
    assert_eq!(words(quotes("BTCUSDT")), None);
    assert_eq!(words(quotes("12345678")), None, "the limit itself is accepted");
    assert_eq!(words(quotes("  ")).as_deref(), Some("the symbol is blank"));
    assert_eq!(
        words(quotes("123456789")).as_deref(),
        Some("the symbol is 9 bytes, over the 8-byte limit")
    );
    assert_eq!(words(quotes("A\nB")).as_deref(), Some("the symbol carries a control character"));
    let bars = |symbol: &str| SubscriptionOperation::Bars {
        symbol: symbol.to_string(),
        interval: interval("1m"),
    };
    assert_eq!(words(bars("BTC")), None);
    assert_eq!(words(bars(" ")).as_deref(), Some("the symbol is blank"));
    assert_eq!(
        quotes("123456789").refuse_spelling(9),
        None,
        "the limit is the host's, not this crate's"
    );
}
