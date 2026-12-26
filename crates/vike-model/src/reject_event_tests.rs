use super::*;
use crate::test_support::key;
use compact_str::CompactString;
use serde::{Deserialize, Serialize};

#[test]
fn order_cancel_rejected_round_trips_with_wire_tag() {
    crate::test_support::in_table(|| {
        let event = Event::OrderCancelRejected(OrderCancelRejected {
            order_client_id: key("c1"),
            timestamp: 42,
            error: None,
        });
        let json = serde_json::to_string(&event).expect("serialize");
        assert!(
            json.contains("\"type\":\"OrderCancelRejected\""),
            "wire tag must be OrderCancelRejected, got {json}"
        );
        let back: Event = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(event, back);
    })
}

#[test]
fn order_modify_rejected_round_trips_with_wire_tag() {
    crate::test_support::in_table(|| {
        let event = Event::OrderModifyRejected(OrderModifyRejected {
            order_client_id: key("c2"),
            timestamp: 7,
            denial: None,
            error: None,
        });
        let json = serde_json::to_string(&event).expect("serialize");
        assert!(
            json.contains("\"type\":\"OrderModifyRejected\""),
            "wire tag must be OrderModifyRejected, got {json}"
        );
        let back: Event = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(event, back);
    })
}

/// An `OrderRejected` that carries no cause writes no `cause` key (journal segments, gateway ring frames,
/// fixtures), and an old record, one that still carries its `reason` words, reads back with `cause: None` and
/// the words dropped.
#[test]
fn an_uncaused_rejection_is_byte_identical() {
    crate::test_support::in_table(|| {
        let event = Event::OrderRejected(OrderRejected {
            order_client_id: key("c"),
            timestamp: 3,
            cause: None,
            error: None,
        });
        let json = serde_json::to_string(&event).expect("serialize");
        assert_eq!(json, r#"{"type":"OrderRejected","order_client_id":"c","timestamp":3}"#);
        let old = r#"{"type":"OrderRejected","order_client_id":"c","reason":"r","timestamp":3}"#;
        assert_eq!(serde_json::from_str::<Event>(old).expect("an old record reads"), event);
    })
}

/// The typed cause rides the same event and spells itself in snake case; it survives a round trip.
#[test]
fn a_nothing_to_reduce_cause_round_trips() {
    crate::test_support::in_table(|| {
        let event = Event::OrderRejected(OrderRejected {
            order_client_id: key("c"),
            timestamp: 3,
            cause: Some(RejectCause::NothingToReduce),
            error: None,
        });
        let json = serde_json::to_string(&event).expect("serialize");
        assert!(json.ends_with(r#","cause":"nothing_to_reduce"}"#), "{json}");
        assert_eq!(serde_json::from_str::<Event>(&json).expect("deserialize"), event);
    })
}

/// The post-only refusal is a typed cause too: snake case on the wire, and it round-trips.
#[test]
fn a_post_only_would_cross_cause_round_trips() {
    crate::test_support::in_table(|| {
        let event = Event::OrderRejected(OrderRejected {
            order_client_id: key("c"),
            timestamp: 3,
            cause: Some(RejectCause::PostOnlyWouldCross),
            error: None,
        });
        let json = serde_json::to_string(&event).expect("serialize");
        assert!(json.ends_with(r#","cause":"post_only_would_cross"}"#), "{json}");
        assert_eq!(serde_json::from_str::<Event>(&json).expect("deserialize"), event);
    })
}

/// The journal's msgpack: every struct a map of its field names, serde's human-readable mode
/// (`crates/vike-journal/src/frame.rs`'s `encode_into`).
fn journal_bytes(value: &impl Serialize) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut serializer =
        rmp_serde::Serializer::new(&mut bytes).with_struct_map().with_human_readable();
    value.serialize(&mut serializer).expect("serializes");
    bytes
}

/// The four refusal events as an older build declared them, the words (`reason`, `refusal_id`) still on each (and
/// before a cause word it did not know read as `None`): the OLDER RECORD and the OLDER READER of the test below.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum OlderRejectCause {
    NothingToReduce,
    PostOnlyWouldCross,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct OlderOrderRejected {
    order_client_id: String,
    #[serde(default)]
    reason: CompactString,
    #[serde(default)]
    timestamp: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cause: Option<OlderRejectCause>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    refusal_id: Option<CompactString>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct OlderRefusal {
    order_client_id: String,
    #[serde(default)]
    reason: CompactString,
    #[serde(default)]
    timestamp: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    refusal_id: Option<CompactString>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
#[expect(clippy::enum_variant_names, reason = "the variants are the four events' wire tags")]
enum OlderEvent {
    OrderRejected(OlderOrderRejected),
    OrderDenied(OlderRefusal),
    OrderCancelRejected(OlderRefusal),
    OrderModifyRejected(OlderRefusal),
}

/// The four refusal events of this build: no words.
fn the_four() -> [Event; 4] {
    let (order_client_id, timestamp) = (key("c"), 3);
    [
        Event::OrderRejected(OrderRejected {
            order_client_id,
            timestamp,
            cause: None,
            error: None,
        }),
        Event::OrderDenied(OrderDenied { order_client_id, timestamp, denial: None, error: None }),
        Event::OrderCancelRejected(OrderCancelRejected { order_client_id, timestamp, error: None }),
        Event::OrderModifyRejected(OrderModifyRejected {
            order_client_id,
            timestamp,
            denial: None,
            error: None,
        }),
    ]
}

/// The same four as an older build writes them, with these words and this id.
fn the_four_as_an_older_build(reason: &str, refusal_id: Option<&str>) -> [OlderEvent; 4] {
    let refusal_id = refusal_id.map(CompactString::from);
    let refusal = || OlderRefusal {
        order_client_id: "c".into(),
        reason: reason.into(),
        timestamp: 3,
        refusal_id: refusal_id.clone(),
    };
    [
        OlderEvent::OrderRejected(OlderOrderRejected {
            order_client_id: "c".into(),
            reason: reason.into(),
            timestamp: 3,
            cause: None,
            refusal_id: refusal_id.clone(),
        }),
        OlderEvent::OrderDenied(refusal()),
        OlderEvent::OrderCancelRejected(refusal()),
        OlderEvent::OrderModifyRejected(refusal()),
    ]
}

/// The words' removal crosses both ways, in JSON and in the journal's msgpack: an older record, its `reason` words and
/// its `refusal_id` on it, reads in this build with both dropped (serde ignores the keys: a replay after an upgrade),
/// and an OLDER reader (a rollback's replay, an older desktop or CLI) decodes this build's event with empty words and no
/// id, both declared `default` there.
#[test]
fn a_refusal_reads_across_the_words_removal_both_ways() {
    crate::test_support::in_table(|| {
        let worded =
            the_four_as_an_older_build("r", Some(crate::RefusalOrderDenialId::Halted.word()));
        for ((event, old), rolled_back) in
            the_four().iter().zip(worded).zip(the_four_as_an_older_build("", None))
        {
            let old_json = serde_json::to_string(&old).expect("serialize");
            assert_eq!(&serde_json::from_str::<Event>(&old_json).expect("an old record"), event);
            let old_frame = journal_bytes(&old);
            assert_eq!(&rmp_serde::from_slice::<Event>(&old_frame).expect("an old frame"), event);
            let json = serde_json::to_string(event).expect("serialize");
            assert!(!json.contains("reason") && !json.contains("refusal_id"), "{json}");
            assert_eq!(
                serde_json::from_str::<OlderEvent>(&json).expect("an older reader"),
                rolled_back
            );
            let replayed: OlderEvent =
                rmp_serde::from_slice(&journal_bytes(event)).expect("an older replay");
            assert_eq!(replayed, rolled_back);
        }
        assert_eq!(
            serde_json::to_string(&the_four()[1]).expect("serialize"),
            r#"{"type":"OrderDenied","order_client_id":"c","timestamp":3}"#
        );
    })
}

/// A cause word this build does not know (a newer node's typed cause) reads as no cause, in JSON and in
/// the journal's msgpack, whatever its shape: the rejection decodes (an older record's words and id dropped).
#[test]
fn a_cause_this_build_does_not_know_reads_as_none() {
    crate::test_support::in_table(|| {
        let expected = Event::OrderRejected(OrderRejected {
            order_client_id: key("c"),
            timestamp: 3,
            cause: None,
            error: None,
        });
        for cause in [r#""a_later_cause""#, r#"{"a_later_cause":{"code":-2010}}"#, "7"] {
            let json = format!(
                r#"{{"type":"OrderRejected","order_client_id":"c","reason":"r","timestamp":3,"cause":{cause},"refusal_id":"order.venue_refused"}}"#
            );
            assert_eq!(serde_json::from_str::<Event>(&json).expect("decodes"), expected, "{json}");
            let value: serde_json::Value = serde_json::from_str(&json).expect("json");
            let frame = journal_bytes(&value);
            assert_eq!(
                rmp_serde::from_slice::<Event>(&frame).expect("decodes"),
                expected,
                "{json}"
            );
        }
        let known = r#"{"type":"OrderRejected","order_client_id":"c","reason":"r","timestamp":3,"cause":"post_only_would_cross"}"#;
        let Event::OrderRejected(read) = serde_json::from_str::<Event>(known).expect("known")
        else {
            panic!("an OrderRejected");
        };
        assert_eq!(read.cause, Some(RejectCause::PostOnlyWouldCross));
    })
}

fn json_bytes(value: &impl Serialize) -> Vec<u8> {
    serde_json::to_vec(value).expect("serializes")
}

fn json_read<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> T {
    serde_json::from_slice(bytes).expect("reads")
}

/// The hub frame's msgpack (`vike_hub_protocol::frame::BodyCodec`): field names, no human-readable mode.
fn hub_bytes(value: &impl Serialize) -> Vec<u8> {
    rmp_serde::to_vec_named(value).expect("serializes")
}

fn hub_read<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> T {
    rmp_serde::from_slice(bytes).expect("reads")
}

fn journal_read<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> T {
    let mut deserializer = rmp_serde::Deserializer::from_read_ref(bytes).with_human_readable();
    T::deserialize(&mut deserializer).expect("reads")
}

type Codec<Before> = (
    &'static str,
    fn(&Event) -> Vec<u8>,
    fn(&Before) -> Vec<u8>,
    fn(&[u8]) -> Event,
    fn(&[u8]) -> Before,
);

/// Every encoding an event rides, each with its writer and reader for this build's [`Event`] and for `Before`, the
/// event as an older build declared it: JSON (fixtures, the journal before format 34, a hub's JSON leg), a hub's
/// msgpack and the journal's.
fn codecs<Before: Serialize + serde::de::DeserializeOwned>() -> [Codec<Before>; 3] {
    [
        ("json", json_bytes, json_bytes, json_read, json_read),
        ("hub msgpack", hub_bytes, hub_bytes, hub_read, hub_read),
        ("journal msgpack", journal_bytes, journal_bytes, journal_read, journal_read),
    ]
}

/// Every cancel cause at its code and its word, the ONE table every surface writes (the journal's position, the
/// execution stream's column, the ABI): a code is append-only and never reused, and a code or a word this build does
/// not know reads as `Unstated`.
#[test]
fn every_cancel_cause_keeps_its_code_and_word() {
    let table: [(CancelCause, u8, &str); 28] = [
        (CancelCause::Unstated, 0, "unstated"),
        (CancelCause::User, 1, "user"),
        (CancelCause::Acked, 2, "acked"),
        (CancelCause::Venue, 3, "venue"),
        (CancelCause::Oco, 4, "oco"),
        (CancelCause::Ouo, 5, "ouo"),
        (CancelCause::ParentEnded, 6, "parent_ended"),
        (CancelCause::Expired, 7, "expired"),
        (CancelCause::PostOnly, 8, "post_only"),
        (CancelCause::ReduceOnly, 9, "reduce_only"),
        (CancelCause::Margin, 10, "margin"),
        (CancelCause::SelfTrade, 11, "self_trade"),
        (CancelCause::Disconnect, 12, "disconnect"),
        (CancelCause::MarketMakerProtection, 13, "market_maker_protection"),
        (CancelCause::Settled, 14, "settled"),
        (CancelCause::ClosedDuringGap, 15, "closed_during_gap"),
        (CancelCause::Reconciled, 16, "reconciled"),
        (CancelCause::GoneAtRestart, 17, "gone_at_restart"),
        (CancelCause::PaperLostAtRestart, 18, "paper_lost_at_restart"),
        (CancelCause::ReleaseRefused, 19, "release_refused"),
        (CancelCause::VolumeCap, 20, "volume_cap"),
        (CancelCause::SimulationEnded, 21, "simulation_ended"),
        (CancelCause::Refused, 22, "refused"),
        (CancelCause::Node, 23, "node"),
        (CancelCause::VenueUnknown, 24, "venue_words"),
        (CancelCause::MarketHalted, 25, "market_halted"),
        (CancelCause::VenueAdmin, 26, "venue_admin"),
        (CancelCause::Rebalance, 27, "rebalance"),
    ];
    for (cause, code, word) in &table {
        assert_eq!(cause.code(), *code, "{cause:?}'s code");
        assert_eq!(cause.word(), *word, "{cause:?}'s word");
        assert_eq!(&CancelCause::of_code(u64::from(*code)), cause, "code {code}");
        assert_eq!(&CancelCause::of_word(word), cause, "word {word}");
        let json = serde_json::to_string(cause).expect("serializes");
        assert_eq!(json, format!("\"{word}\""));
        let read: CancelCause = serde_json::from_str(&json).expect("reads");
        assert_eq!(read, *cause, "{word}: the read");
    }
    for (i, cause) in CANCEL_CAUSE_BY_CODE.iter().enumerate() {
        assert_eq!(usize::from(cause.code()), i, "{cause:?} sits at its code");
    }
    assert_eq!(table.len(), CANCEL_CAUSE_BY_CODE.len(), "a cause was added: give it the next code");
    for code in [28, 255, u64::MAX] {
        assert!(CancelCause::of_code(code).is_unstated(), "a later code {code}");
    }
    for json in [r#""a_later_cause""#, r#"{"a_later_cause":1}"#, "7", "null"] {
        let read: CancelCause = serde_json::from_str(json).expect("a later cause reads");
        assert!(read.is_unstated(), "{json}");
    }
}

/// A PLAIN cancel answer is the user's, a venue's REST answer to ours or a venue's end that names nothing more (what a
/// cause the core sent the cancel for replaces in what its strategy hears); every other cause, a real reason the venue
/// named and the core's own causes included, is not.
#[test]
fn a_plain_cancel_answer_is_the_users_the_acks_or_the_venues_bare_end() {
    let plain = [CancelCause::User, CancelCause::Acked, CancelCause::Venue];
    for code in 0..=27 {
        let cause = CancelCause::of_code(code);
        assert_eq!(cause.is_plain_cancel_answer(), plain.contains(&cause), "{cause:?}");
    }
}

/// [`OrderCanceled`] as a build before `cause` declared it (`error` its last field), its words (`reason`,
/// `post_only_would_cross`, `refusal_id`) still on it, inside the one-variant shape of its `Event`: what an older
/// reader decodes.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
enum EventBeforeTheCause {
    OrderCanceled(CanceledBeforeTheCause),
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct CanceledBeforeTheCause {
    order_client_id: String,
    #[serde(default)]
    reason: CompactString,
    #[serde(default)]
    timestamp: i64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    post_only_would_cross: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    refusal_id: Option<CompactString>,
}

/// A cancel's cause crosses every encoding an event rides, both ways: a record from before the field (and a cancel this
/// build cannot say the cause of) reads back `Unstated`, its words, post-only flag and id dropped, a stated cause
/// round-trips as its word, and an older reader decodes a caused cancel with empty words. `VenueUnknown` writes the
/// word code 24 always wrote, `venue_words`; its venue's words are on no record.
#[test]
fn a_cancel_cause_reads_both_ways() {
    crate::test_support::in_table(|| {
        let cancel = |cause| {
            Event::OrderCanceled(OrderCanceled {
                order_client_id: key("c"),
                timestamp: 3,
                error: None,
                cause,
                filled_qty: None,
            })
        };
        let before = |reason: &str, post_only_would_cross, refusal_id: Option<&str>| {
            EventBeforeTheCause::OrderCanceled(CanceledBeforeTheCause {
                order_client_id: "c".into(),
                reason: reason.into(),
                timestamp: 3,
                post_only_would_cross,
                refusal_id: refusal_id.map(CompactString::from),
            })
        };
        let caused = [CancelCause::User, CancelCause::Acked, CancelCause::VenueUnknown];
        for (codec, write, write_before, read, read_before) in codecs::<EventBeforeTheCause>() {
            for old in [
                before("CancelByUser", false, None),
                before("rejected", true, Some("order.venue_refused")),
            ] {
                let unstated = cancel(CancelCause::Unstated);
                assert_eq!(read(&write_before(&old)), unstated, "{codec}: an older record");
            }
            for cause in &caused {
                let event = cancel(*cause);
                assert_eq!(read(&write(&event)), event, "{codec}: {cause:?}'s round trip");
                let rolled_back = before("", false, None);
                assert_eq!(read_before(&write(&event)), rolled_back, "{codec}: an older reader");
            }
        }
        assert_eq!(
            String::from_utf8(json_bytes(&cancel(CancelCause::User))).expect("text"),
            r#"{"type":"OrderCanceled","order_client_id":"c","timestamp":3,"cause":"user"}"#
        );
        assert_eq!(
            String::from_utf8(json_bytes(&cancel(CancelCause::VenueUnknown))).expect("text"),
            r#"{"type":"OrderCanceled","order_client_id":"c","timestamp":3,"cause":"venue_words"}"#
        );
        let later = r#"{"type":"OrderCanceled","order_client_id":"c","reason":"w","timestamp":3,"cause":"a_later_cause"}"#;
        assert_eq!(json_read::<Event>(later.as_bytes()), cancel(CancelCause::Unstated));
    })
}

/// [`OrderCanceled::is_acked`]: the bridge's answer to our cancel is `Acked`, and a venue's own cancel is not, whatever
/// its time; an `Unstated` cancel with no time (the ack's shape before the cause) is not one either: no older
/// gatewayhub's ring sends it (the owner's Q1).
#[test]
fn only_an_acked_cancel_is_our_cancels_answer() {
    crate::test_support::in_table(|| {
        let cancel = |timestamp, cause| OrderCanceled {
            order_client_id: key("c"),
            timestamp,
            error: None,
            cause,
            filled_qty: None,
        };
        assert!(cancel(0, CancelCause::Acked).is_acked());
        assert!(!cancel(0, CancelCause::Venue).is_acked(), "polymarket's, ibkr's own cancel");
        assert!(!cancel(9, CancelCause::User).is_acked());
        assert!(!cancel(0, CancelCause::Unstated).is_acked(), "the ack's shape before the cause");
        assert!(!cancel(9, CancelCause::Unstated).is_acked(), "an older venue row");
    })
}

/// LiquiditySide must be byte-identical to the old `String` field: lowercase maker/taker,
/// empty string for the unsurfaced case, and any unknown/legacy label folds to Unknown.
#[test]
fn liquidity_side_wire_is_byte_identical() {
    for (variant, wire) in [
        (LiquiditySide::Maker, "\"maker\""),
        (LiquiditySide::Taker, "\"taker\""),
        (LiquiditySide::Unknown, "\"\""),
    ] {
        assert_eq!(serde_json::to_string(&variant).unwrap(), wire);
        assert_eq!(serde_json::from_str::<LiquiditySide>(wire).unwrap(), variant);
    }
    // legacy/unknown labels and a missing field both fold to Unknown (the old "" default)
    assert_eq!(serde_json::from_str::<LiquiditySide>("\"foo\"").unwrap(), LiquiditySide::Unknown);
    assert_eq!(LiquiditySide::default(), LiquiditySide::Unknown);
}
