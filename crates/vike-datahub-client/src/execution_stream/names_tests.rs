//! The names a connection declares (`super`'s module doc): every golden frame crosses msgpack with its names as numbers
//! and reads back whole, a resend on the connection declares nothing again, a reconnect declares again, and a number
//! the reader was not told is refused, never guessed.

use std::sync::Arc;

use vike_hub_protocol::frame::read_frame_raw;
use vike_model::orders::client_id::OrderKeyDeclarations;

use super::*;
use crate::execution_stream::ExecutionRecordBodyWire;

/// Every golden up frame.
fn goldens() -> Vec<ExecutionStreamUp> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/datahub_wire/v1_execution_stream_up.jsonl"
    );
    std::fs::read_to_string(path)
        .expect("the golden reads")
        .lines()
        .map(|line| serde_json::from_str(line).expect("a golden frame"))
        .collect()
}

/// The golden up frames but the `Names` sample (a connection's writer declares its own).
fn golden_frames() -> Vec<ExecutionStreamUp> {
    goldens().into_iter().filter(|frame| !matches!(frame, ExecutionStreamUp::Names(_))).collect()
}

/// Every frame body `wire` holds, in order.
fn bodies(wire: &[u8]) -> Vec<Vec<u8>> {
    let mut rest = wire;
    let mut out = Vec::new();
    while !rest.is_empty() {
        out.push(read_frame_raw(&mut rest).expect("a whole frame"));
    }
    out
}

/// `frames` written in msgpack by one connection's writer, its order ids rendered by `sessions`.
fn written(
    out: &mut ExecutionNamesOut,
    sessions: &Arc<OrderSessions>,
    frames: &[ExecutionStreamUp],
) -> Vec<u8> {
    let mut wire = Vec::new();
    for frame in frames {
        out.write_frame(&mut wire, BodyCodec::Msgpack, frame, sessions).expect("written");
    }
    wire
}

/// What one connection's reader makes of `wire`: its frames but the declarations it took.
fn read(reader: &mut ExecutionNamesIn, wire: &[u8]) -> Vec<ExecutionStreamUp> {
    let mut frames = Vec::new();
    for body in bodies(wire) {
        match reader.decode(&body).expect("decodes") {
            ExecutionStreamUp::Names(names) => reader.take(names).expect("in order"),
            frame => frames.push(frame),
        }
    }
    frames
}

#[test]
fn every_golden_frame_crosses_msgpack_as_numbers_and_reads_back_whole() {
    let frames = golden_frames();
    let (mut out, sessions) = (ExecutionNamesOut::default(), Arc::new(OrderSessions::new()));
    let first = written(&mut out, &sessions, &frames);
    // the same frames again on the same connection (a `Resend`): nothing is declared twice
    let again = written(&mut out, &sessions, &frames);
    assert_eq!(bodies(&again).len(), frames.len(), "no Names frame the second time");
    assert!(bodies(&first).len() > frames.len(), "the first time declares");

    let mut reader = ExecutionNamesIn::default();
    assert_eq!(read(&mut reader, &first), frames);
    assert_eq!(read(&mut reader, &again), frames);

    // a name, an order id, a closed vocabulary's word and a journal id cross as numbers
    for body in bodies(&again) {
        for text in [
            "BTCUSDT",
            "DEMO",
            "trend-btc",
            "BNB",
            "binance",
            "S0001A1K7Q2M9X4Z01",
            "web_8812734",
            "PARTIALLY_FILLED",
            "stop_limit",
            "maker",
            "SHORT",
            "BOTH",
            "Foreign",
            "6f1c0b9e",
        ] {
            assert!(!body.windows(text.len()).any(|w| w == text.as_bytes()), "{text:?} as text");
        }
    }
}

#[test]
fn a_number_the_reader_was_not_told_is_refused_and_a_reconnect_declares_again() {
    let frames: Vec<ExecutionStreamUp> = golden_frames()
        .into_iter()
        .filter(|f| matches!(f, ExecutionStreamUp::Records(_)))
        .take(1)
        .collect();
    let sessions = Arc::new(OrderSessions::new());
    let wire = written(&mut ExecutionNamesOut::default(), &sessions, &frames);
    let all = bodies(&wire);
    let records = all.last().expect("the frame");
    let err = ExecutionNamesIn::default().decode(records).expect_err("a protocol violation");
    assert!(err.to_string().contains("not declared"), "{err}");
    // outside every reader's scope a number is no name either
    assert!(decode_body::<ExecutionStreamUp>(records).is_err());
    // a new connection's writer declares again, the same
    assert_eq!(bodies(&written(&mut ExecutionNamesOut::default(), &sessions, &frames)), all);
}

#[test]
fn a_declaration_out_of_order_or_bounds_is_refused() {
    let declare = |n: u32, name: String| ExecutionNamesWire {
        names: vec![(n, name)],
        orders: OrderKeyDeclarations::default(),
    };
    let mut reader = ExecutionNamesIn::default();
    reader.take(declare(1, "BTCUSDT".into())).expect("the first");
    let long = "x".repeat(EXECUTION_STREAM_STRING_CEILING_BYTES + 1);
    for (n, name) in [(1, "again".to_string()), (3, "skips".to_string()), (2, long)] {
        let err = reader.take(declare(n, name)).expect_err("refused");
        assert!(err.contains("out of order or bounds"), "{err}");
    }
    reader.take(declare(2, "ETHUSDT".into())).expect("the next");
}

#[test]
fn json_keeps_every_word_and_declares_nothing() {
    let sessions = Arc::new(OrderSessions::new());
    let mut out = ExecutionNamesOut::default();
    for frame in golden_frames() {
        let mut wire = Vec::new();
        out.write_frame(&mut wire, BodyCodec::Json, &frame, &sessions).expect("written");
        assert_eq!(bodies(&wire), vec![serde_json::to_vec(&frame).expect("json")]);
    }
}

/// The golden `Names` frame is what one connection's writer declares for the other golden frames, in their order.
#[test]
fn the_names_golden_is_what_a_writer_declares_for_the_other_goldens() {
    let (mut out, sessions) = (ExecutionNamesOut::default(), Arc::new(OrderSessions::new()));
    for frame in golden_frames() {
        out.scoped(&sessions, || encode_frame(BodyCodec::Msgpack, &frame)).expect("encodes");
    }
    let golden: Vec<ExecutionNamesWire> = goldens()
        .into_iter()
        .filter_map(|frame| match frame {
            ExecutionStreamUp::Names(names) => Some(names),
            _ => None,
        })
        .collect();
    assert_eq!(out.take_due(), golden);
}

/// A name too long to declare crosses as its text, and an empty order id as zeros: both read back as they were.
#[test]
fn a_long_name_crosses_as_text_and_the_empty_id_as_zeros() {
    let mut frames = golden_frames();
    let Some(ExecutionStreamUp::Records(records)) = frames.first_mut() else {
        panic!("the first golden is a Records frame")
    };
    let ExecutionRecordBodyWire::Report(report) = &mut records[0].body else {
        panic!("its first record is a report")
    };
    let long = "L".repeat(EXECUTION_STREAM_STRING_CEILING_BYTES + 1);
    report.symbol = long.clone();
    report.order_client_id = String::new();
    let frames = vec![frames.swap_remove(0)];
    let sessions = Arc::new(OrderSessions::new());
    let wire = written(&mut ExecutionNamesOut::default(), &sessions, &frames);
    assert_eq!(read(&mut ExecutionNamesIn::default(), &wire), frames);
    let body = bodies(&wire).pop().expect("the frame");
    assert!(body.windows(long.len()).any(|w| w == long.as_bytes()), "the long name is text");
}
