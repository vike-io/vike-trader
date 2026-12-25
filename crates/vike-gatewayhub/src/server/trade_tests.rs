//! The lease writer's coalescing (`write_frames`): frames READY TOGETHER go out in one write, byte for byte the
//! frames written alone and in their order, and a frame alone waits for nothing. Its order keys (`encode_down`): each
//! session row or foreign id is declared once, before the first frame that names it, and a reader with its own table
//! reads every key back as the order the daemon named.

use std::collections::VecDeque;
use std::io::{self, Write};
use std::sync::Arc;
use std::time::Duration;

use vike_gatewayhub_client::proto::{
    GATEWAY_DOWN_FRAME_CEILING_BYTES, LeaseKeysIn, LeaseKeysOut, TradeBye, TradeDown,
    decode_trade_down, encode_compact_down,
};
use vike_hub_protocol::frame::{BodyCodec, read_frame_raw};
use vike_market_stream::frame::encode_capped_in;
use vike_model::accounts::account_keys::AccountRef;
use vike_model::events::{Event, OrderAccepted};
use vike_model::orders::client_id::OrderSessions;
use vike_model::test_support::{key, table};

use super::{COALESCE_BYTES, ceiling, write_frames};
use crate::trade::lease::TradeLeaseHoldNext;

const HEARTBEAT: Duration = Duration::from_secs(5);

/// Every `write` call the writer made, as it was handed over.
#[derive(Default)]
struct Writes(Vec<Vec<u8>>);

impl Write for Writes {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.push(bytes.to_vec());
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Run the writer over `script` (then `Closed`): the writes it made and the waits it asked `next` for.
fn run(script: Vec<TradeLeaseHoldNext>) -> (Vec<Vec<u8>>, Vec<Duration>) {
    run_in(script, false)
}

/// [`run`] on a lease that agreed the compact form (`compact`, on `binance`'s account) or not, the daemon's table the
/// test's (its events' keys are `key`'s).
fn run_in(script: Vec<TradeLeaseHoldNext>, compact: bool) -> (Vec<Vec<u8>>, Vec<Duration>) {
    let mut script = VecDeque::from(script);
    let (mut out, mut waits) = (Writes::default(), Vec::new());
    write_frames(
        &mut out,
        BodyCodec::Msgpack,
        compact.then(lease),
        &table(),
        HEARTBEAT,
        "test",
        |wait| {
            waits.push(wait);
            script.pop_front().unwrap_or(TradeLeaseHoldNext::Closed)
        },
    )
    .expect("no write fault");
    (out.0, waits)
}

/// `list` encoded one frame at a time through ONE connection's keys (the declarations each needs ahead of it), each
/// hot frame compact when `compact` is the lease's account: what a write of each by itself carries, in order.
fn alone_in(list: &[TradeDown], compact: Option<AccountRef>) -> Vec<Vec<u8>> {
    let (keys, daemon) = (LeaseKeysOut::default(), table());
    list.iter()
        .map(|frame| {
            let mut bytes = Vec::new();
            keys.write_frame(
                &mut bytes,
                &daemon,
                |bytes| {
                    if let Some(lease) = compact
                        && encode_compact_down(bytes, frame, ceiling(frame), lease)
                    {
                        return Ok(());
                    }
                    encode_capped_in(bytes, BodyCodec::Msgpack, frame, ceiling(frame))
                },
                |bytes, due| {
                    let declaration = TradeDown::OrderSessions(due);
                    encode_capped_in(
                        bytes,
                        BodyCodec::Msgpack,
                        &declaration,
                        GATEWAY_DOWN_FRAME_CEILING_BYTES,
                    )
                },
            )
            .expect("encodes");
            bytes
        })
        .collect()
}

/// [`alone_in`] on a named lease.
fn alone(list: &[TradeDown]) -> Vec<Vec<u8>> {
    alone_in(list, None)
}

/// The account of the lease the events below are on.
fn lease() -> AccountRef {
    vike_execution::testing::account_key("binance")
}

fn event(sequence: u64) -> TradeDown {
    event_of(sequence, &format!("c{sequence}"))
}

fn event_of(sequence: u64, order_client_id: &str) -> TradeDown {
    TradeDown::Event {
        account: lease(),
        gateway_epoch: 7,
        sequence,
        timestamp_ms: 1_700_000_000_000,
        replayed: false,
        event: Event::OrderAccepted(OrderAccepted {
            order_client_id: key(order_client_id),
            venue_order_id: None,
            timestamp: 1,
        }),
    }
}

fn ack(command_sequence: u64) -> TradeDown {
    TradeDown::CommandAck { command_sequence }
}

fn frames(list: &[TradeDown]) -> Vec<TradeLeaseHoldNext> {
    list.iter().cloned().map(TradeLeaseHoldNext::Frame).collect()
}

#[test]
fn frames_ready_together_go_out_in_one_write_of_their_own_bytes_in_order() {
    let list = [ack(1), event(1), event(2)];
    let mut script = frames(&list);
    script.push(TradeLeaseHoldNext::Idle);
    let (writes, waits) = run(script);
    assert_eq!(writes, vec![alone(&list).concat()]);
    // The first frame is waited for; the rest only asked for as ready now; then the next wait is a heartbeat.
    assert_eq!(waits, [HEARTBEAT, Duration::ZERO, Duration::ZERO, Duration::ZERO, HEARTBEAT]);
}

#[test]
fn a_frame_alone_is_written_at_once_and_a_quiet_period_is_a_heartbeat() {
    let (writes, waits) = run(vec![
        TradeLeaseHoldNext::Frame(ack(1)),
        TradeLeaseHoldNext::Idle,
        TradeLeaseHoldNext::Idle,
        TradeLeaseHoldNext::Idle,
        TradeLeaseHoldNext::Frame(event(1)),
    ]);
    assert_eq!(writes, alone(&[ack(1), TradeDown::Heartbeat, event(1)]));
    assert_eq!(waits.first(), Some(&HEARTBEAT));
    assert!(waits.iter().filter(|w| w.is_zero()).count() == 3, "{waits:?}");
}

#[test]
fn a_bye_follows_what_was_gathered_and_ends_the_writer() {
    let mut script = frames(&[ack(1), event(1)]);
    script.push(TradeLeaseHoldNext::Bye(TradeBye::ClientClosed));
    script.push(TradeLeaseHoldNext::Frame(event(2)));
    let (writes, _) = run(script);
    let expected = alone(&[ack(1), event(1), TradeDown::Bye(TradeBye::ClientClosed)]);
    assert_eq!(writes, vec![expected[..2].concat(), expected[2].clone()]);
}

/// A lease of one program: the ack and the event go out compact, a reply off the hot path named, in one batch.
#[test]
fn a_compact_lease_writes_its_hot_frames_compact_and_the_rest_named_in_one_write() {
    let list = [ack(1), event(1), TradeDown::Pong];
    let mut script = frames(&list);
    script.push(TradeLeaseHoldNext::Idle);
    let (writes, _) = run_in(script, true);
    let expected = alone_in(&list, Some(lease()));
    assert_ne!(expected[1], alone(&list)[1], "the event is compact, not named");
    assert_eq!(writes, vec![expected.concat()]);
}

#[test]
fn a_long_run_is_cut_into_writes_of_about_the_coalescing_bound() {
    let list: Vec<TradeDown> = (1..=1_000).map(event).collect();
    let (writes, _) = run(frames(&list));
    assert!(writes.len() > 1, "a run past the bound is more than one write");
    assert!(
        writes[..writes.len() - 1].iter().all(|w| w.len() >= COALESCE_BYTES),
        "only the last is short"
    );
    assert_eq!(writes.concat(), alone(&list).concat());
}

/// The ids the keyed tests name: two of one session row of ours and a foreign one.
const OURS: [&str; 2] = ["E000000k3x9q2m7d1p4OL", "E000000k3x9q2m7d1p5OL"];

/// The row and the foreign id are declared ONCE each, right before the first event that names them, and a client's
/// reader (its own table) reads every event's key back as the order the daemon named.
#[test]
fn a_lease_declares_each_row_once_and_its_reader_reads_every_key_back() {
    let list = [event_of(1, OURS[0]), event(2), event_of(3, OURS[1]), event(2), ack(1)];
    let (writes, _) = run(frames(&list));
    let bytes = writes.concat();
    let (mut body, reader, client) =
        (&bytes[..], LeaseKeysIn::default(), Arc::new(OrderSessions::default()));
    let (mut declared, mut read) = (Vec::new(), Vec::new());
    while !body.is_empty() {
        let raw = read_frame_raw(&mut body).expect("a frame");
        match decode_trade_down(&raw, None, &client, &reader).expect("every key was declared first")
        {
            TradeDown::OrderSessions(d) => {
                declared.push((d.rows.len(), d.foreign.len(), read.len()));
                reader.take(d, &client).expect("a declaration in bounds");
            }
            frame => read.push(frame),
        }
    }
    // the row before the first event, the foreign id before the second, nothing after
    assert_eq!(declared, [(1, 0, 0), (0, 1, 1)]);
    assert_eq!(read.len(), list.len());
    for (sent, got) in list.iter().zip(&read) {
        match (sent, got) {
            (TradeDown::Event { event: sent, .. }, TradeDown::Event { event: got, .. }) => {
                let id = table().render(*sent.order_client_id().expect("an order's event"));
                let back = client.render(*got.order_client_id().expect("an order's event"));
                assert_eq!(back, id, "the client's key names the daemon's order");
            }
            (TradeDown::CommandAck { .. }, TradeDown::CommandAck { .. }) => {}
            other => panic!("not the frame sent: {other:?}"),
        }
    }
}

/// **An oversize refusal goes out with its error's words cut** (SPEC_NO_TEXT §5): a venue body of 100 KB rides the
/// `error`'s `Text` param (inside a carried error and a list too), past the event ceiling; the writer sends the event
/// again with each text cut to `MAX_SHRUNK_REASON_BYTES`, never as a `ReplayUnavailable`, and the reader gets the cut
/// words from the `error`.
#[test]
fn an_oversize_refusal_goes_out_with_its_errors_words_cut() {
    use vike_errors::{ErrorCode, ErrorId, ParamValue};
    let body = "x".repeat(100_000);
    let inner = ErrorCode::of(ErrorId(2), [ParamValue::text(&body)]);
    let list = ParamValue::list(&[ParamValue::text(&body)], true).expect("a list");
    let error =
        ErrorCode::of(ErrorId(1), [ParamValue::text(&body), ParamValue::error(inner), list]);
    let refused = TradeDown::Event {
        account: lease(),
        gateway_epoch: 7,
        sequence: 1,
        timestamp_ms: 1_700_000_000_000,
        replayed: false,
        event: Event::OrderRejected(vike_model::events::OrderRejected {
            order_client_id: key("c1"),
            timestamp: 1,
            cause: None,
            error: Some(vike_errors::NestedError::new(error)),
        }),
    };
    let (writes, _) = run(frames(&[refused]));
    let bytes = writes.concat();
    let (mut rest, reader, client) =
        (&bytes[..], LeaseKeysIn::default(), Arc::new(OrderSessions::default()));
    let mut events = Vec::new();
    while !rest.is_empty() {
        let raw = read_frame_raw(&mut rest).expect("a frame");
        match decode_trade_down(&raw, None, &client, &reader).expect("decodes") {
            TradeDown::OrderSessions(d) => reader.take(d, &client).expect("in bounds"),
            TradeDown::Event { event: Event::OrderRejected(r), .. } => events.push(r),
            other => panic!("the refusal itself, not {other:?}"),
        }
    }
    let [r] = events.as_slice() else { panic!("one refusal: {events:?}") };
    let code = &r.error.map(vike_errors::NestedError::written).expect("the error rides");
    let cut_text = |param: &ParamValue| match param {
        ParamValue::Text(text) => text.written().to_string(),
        other => panic!("a text, not {other:?}"),
    };
    let outer = cut_text(&code.params()[0]);
    assert!(
        outer.starts_with(&body[..4096])
            && outer.ends_with("[cut: the venue's text was 100000 bytes]")
    );
    let ParamValue::Error(carried) = code.params()[1] else { panic!("the carried error rides") };
    assert_eq!(
        cut_text(&carried.written().params()[0]),
        outer,
        "a carried error's text is cut too"
    );
    let (items, more) = code.params()[2].list_items().expect("the list rides");
    assert_eq!((items.len(), more), (1, true));
    assert_eq!(cut_text(&items[0]), outer, "a list's text item is cut too");
}
