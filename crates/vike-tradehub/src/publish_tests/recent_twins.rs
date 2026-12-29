//! The ring's typed twins across the wire: a twin the core made says, on the reader's side, the very line the core
//! wrote beside it.

use super::*;
use crate::publish::projection::project_recent_notes;
use vike_execution::{RecentLine, RecentNoteView, RecentNotes};
use vike_hub_protocol::frame::{BodyCodec, decode_body, encode_frame};
use vike_model::events::EventKind;
use vike_model::orders::client_id::{OrderIdSpace, OrderIdSuffix};
use vike_tradehub_client::observe_names::NamesOut;
use vike_tradehub_client::observe_stream::{ObserveReceiver, Received, decode_response};
use vike_tradehub_client::proto::SnapshotPatchWire;
use vike_tradehub_client::wire::CoreSnapshotWire;

/// One core-made twin of every shape and kind: each order lifecycle kind, a fill, both arms of a modify and none, each
/// position kind, an account of several venues, each amount kind, a salvaged fill; the figures at their edges (zero,
/// `-0`, tiny, huge, `f64::MAX`, the shortest-repr cases).
fn every_shape() -> Vec<RecentLine> {
    let id = key("c-1");
    let mut lines: Vec<RecentLine> = [
        EventKind::OrderSubmitted,
        EventKind::OrderAccepted,
        EventKind::OrderRejected,
        EventKind::OrderDenied,
        EventKind::OrderTriggered,
        EventKind::OrderPartiallyFilled,
        EventKind::OrderFilled,
        EventKind::OrderCanceled,
        EventKind::OrderExpired,
        EventKind::OrderLiquidated,
        EventKind::OrderCancelRejected,
        EventKind::OrderModifyRejected,
    ]
    .map(|kind| RecentLine::Order { kind, order_client_id: id, error: None })
    .into();
    for kind in [EventKind::PositionOpened, EventKind::PositionChanged, EventKind::PositionClosed] {
        lines.push(RecentLine::Position { kind, symbol: "AAPL.SMART.USD".into() });
    }
    for venue in [Venue::Binance, Venue::Ibkr, Venue::Sim] {
        lines.push(RecentLine::Account { venue });
    }
    lines.push(RecentLine::Modified { order_client_id: id, new_qty: None, new_price: None });
    for x in
        [0.0, -0.0, 1e-9, 1e300, f64::MAX, f64::MIN_POSITIVE, 0.1 + 0.2, 101.25, -1.25, 1.0 / 3.0]
    {
        lines.push(RecentLine::Fill { order_client_id: id, qty: x, price: -x });
        lines.push(RecentLine::Modified { order_client_id: id, new_qty: Some(x), new_price: None });
        lines.push(RecentLine::Modified { order_client_id: id, new_qty: None, new_price: Some(x) });
        for kind in
            [EventKind::Funding, EventKind::PositionLiquidated, EventKind::CommissionCorrection]
        {
            lines.push(RecentLine::Amount { kind, symbol: "BTCUSDT".into(), number: x });
        }
        lines.push(RecentLine::Lost(Box::new(RecentLine::Fill {
            order_client_id: id,
            qty: x,
            price: x,
        })));
    }
    lines.push(RecentLine::Lost(Box::new(RecentLine::Order {
        kind: EventKind::OrderCanceled,
        order_client_id: id,
        error: None,
    })));
    lines
}

/// **The wire twin says the core's line, byte for byte** (the ring-twins spec's §5): each twin projected to the wire
/// (`project_recent_notes`), sent in JSON and in msgpack and read back, renders through `RecentNoteWire::line` the very
/// line the core rendered from it (`RecentLine::write_to`), its figures at their edges included: the one line format
/// serves both, so a reader finds each line's twin and the twin alone can say it.
#[test]
fn the_wire_twin_says_the_core_line() {
    let lines = every_shape();
    let core_lines: Vec<String> = lines
        .iter()
        .map(|line| {
            let mut text = String::new();
            line.write_to(&mut text, &table());
            text
        })
        .collect();
    let notes =
        lines.into_iter().zip(1..).map(|(line, sequence)| RecentNoteView { sequence, line });
    let projected =
        project_recent_notes(Some(&RecentNotes { sessions: table(), notes: notes.collect() }));
    let snap = CoreSnapshotWire { recent_notes: Some(projected), ..CoreSnapshotWire::empty() };
    let reader = vike_tradehub_client::observe_decode::reader_sessions();
    for codec in [BodyCodec::Json, BodyCodec::Msgpack] {
        let frame = encode_frame(codec, &snap).expect("encodes");
        let back: CoreSnapshotWire = decode_body(&frame[4..]).expect("decodes");
        let twins = back.recent_notes.expect("said");
        assert_eq!(twins.len(), core_lines.len(), "{codec:?}: every twin read back");
        for (twin, want) in twins.iter().zip(&core_lines) {
            assert_eq!(
                twin.line(vike_errors::HubKey::LOCAL, &reader).as_deref(),
                Some(want.as_str()),
                "{codec:?}: {twin:?}"
            );
        }
    }
}

/// **A refused intent's id crosses the observe stream as NUMBERS and a person reads the same words** (decision 0317's
/// amendment of 2026-12-24). The keys are built as the core builds them (`vike_core`'s `mint_refusal_id`: the session's
/// refusal row in the NODE's own table and the sequence, no text), projected (`project_recent_notes`), framed in the
/// numbered form and read by a fresh reader in each codec. The frame holds a key's numbers and declares its row once
/// (`<session>r`, canonical decimal), no foreign id; the words shown (`CoreSnapshotWire::recent_said`: the REPL's
/// `recent`, `--json`'s and the MCP's `recent_events`) are `OrderDenied <session>r<n>`, the text the core wrote before;
/// and the reader's table files none of the ids as a foreign id, however many it reads (the table is the process's
/// test table, so it is searched for the texts, never counted).
#[test]
fn a_refused_intents_id_crosses_as_numbers_and_reads_as_the_same_words() {
    const SESSION: &str = "Wk3x9q2m7d1p4";
    let node = Arc::new(OrderSessions::new());
    let row = node.refusal_row(OrderIdSpace::of(SESSION).expect("a generator's session"));
    let ids: Vec<String> = (0..40).map(|n| format!("{SESSION}r{n}")).collect();
    let notes = (0..ids.len() as u64).map(|n| RecentNoteView {
        sequence: n + 1,
        line: RecentLine::Order {
            kind: EventKind::OrderDenied,
            order_client_id: OrderIdKey::from_numbers(row, n, OrderIdSuffix::NONE)
                .expect("a key of ours"),
            error: None,
        },
    });
    let notes = RecentNotes { sessions: node.clone(), notes: notes.collect() };
    let snap = CoreSnapshotWire {
        recent_notes: Some(project_recent_notes(Some(&notes))),
        ..CoreSnapshotWire::empty()
    };
    let want: Vec<String> = ids.iter().map(|id| format!("OrderDenied {id}")).collect();
    let reader = vike_tradehub_client::observe_decode::reader_sessions();
    for codec in [BodyCodec::Json, BodyCodec::Msgpack] {
        let mut out = NamesOut::new(7, Arc::default());
        let (patch, names) = out.write(&node, || vike_tradehub_client::observe_patch::whole(&snap));
        let (patch, names) = (patch.expect("a tree"), names.expect("a whole frame's declaration"));
        let on_wire = &patch["recent_notes"][1]["order_client_id"];
        assert_eq!(
            (on_wire[0].as_u64(), on_wire[1].as_u64(), on_wire.as_array().map(Vec::len)),
            (Some(u64::from(row)), Some(1), Some(5)),
            "the key's numbers, never its text: {on_wire}"
        );
        assert_eq!(names.orders.rows, vec![(row, format!("{SESSION}r"), 0)], "its row, once");
        assert!(names.orders.foreign.is_empty(), "no foreign id: {:?}", names.orders);
        let frame = Response::SnapshotPatch(Box::new(SnapshotPatchWire {
            frame: 1,
            base: None,
            patch,
            names: Some(Box::new(names)),
        }));
        let bytes = encode_frame(codec, &frame).expect("encodes");
        let response = decode_response(&bytes[4..], codec).expect("decodes");
        let Received::Snapshot(read) = ObserveReceiver::default().receive(response) else {
            panic!("{codec:?}: the whole frame rebuilt no state")
        };
        assert_eq!(
            read.recent_said(vike_errors::HubKey::LOCAL, &reader),
            want,
            "{codec:?}: the words a person reads"
        );
    }
    let foreign: Vec<String> = (0..reader.foreign_ids() as u64)
        .filter_map(|n| reader.foreign_of(n))
        .map(|id| id.to_string())
        .collect();
    assert!(
        ids.iter().all(|id| !foreign.contains(id)),
        "the reader filed no refusal id as foreign"
    );
}
