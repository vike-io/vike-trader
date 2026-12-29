//! The lease's order keys (`order_keys.rs`'s module doc): a frame written from one table (the test table, which its
//! orders are named in) and read through the wire by a reader with ANOTHER table names every order as the reader's own
//! key of the same text; each row and foreign id is declared once per connection, cut into several declarations when
//! one would pass its budget; an undeclared one, a declaration out of bounds and a number past its row's form are
//! protocol violations; the empty id crosses as zeros, declared by nothing.

use serde::Serialize;
use serde::de::DeserializeOwned;
use std::sync::Arc;
use vike_model::accounts::account_keys::AccountRef;
use vike_model::events::{Event, OrderAccepted};
use vike_model::orders::client_id::{
    MAX_DECLARED_TEXT_BYTES, OrderIdKey, OrderIdSuffix, OrderKeyDeclarations, with_order_table,
};
use vike_model::{OrderCancelIntent, OrderRequest};
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::{key, table};

use super::{DECLARATION_BUDGET_BYTES, LeaseKeysIn, LeaseKeysOut};
use crate::proto::{OrderResolution, ResolveState, TradeDown, TradeUp};

/// Two ids of one session row of ours (`E000000`, form 12).
const A: &str = "E000000k3x9q2m7d1p4OL";
const B: &str = "E000000k3x9q2m7d1p5OL";

fn order(id: &str) -> OrderRequest {
    OrderRequest { order_client_id: key(id), ..OrderRequest::default() }
}

/// A frame either way: its declaration's spelling.
trait Frame: Serialize + DeserializeOwned {
    fn declaring(sessions: OrderKeyDeclarations) -> Self;
    fn declared(self) -> Result<OrderKeyDeclarations, Self>;
}

impl Frame for TradeUp {
    fn declaring(sessions: OrderKeyDeclarations) -> TradeUp {
        TradeUp::OrderSessions(sessions)
    }

    fn declared(self) -> Result<OrderKeyDeclarations, TradeUp> {
        match self {
            TradeUp::OrderSessions(sessions) => Ok(sessions),
            frame => Err(frame),
        }
    }
}

impl Frame for TradeDown {
    fn declaring(sessions: OrderKeyDeclarations) -> TradeDown {
        TradeDown::OrderSessions(sessions)
    }

    fn declared(self) -> Result<OrderKeyDeclarations, TradeDown> {
        match self {
            TradeDown::OrderSessions(sessions) => Ok(sessions),
            frame => Err(frame),
        }
    }
}

/// `frame`'s JSON with its orders' TEXT through `sessions`, the table they are named in: the oracle a crossed frame is
/// held to.
fn text(frame: &impl Serialize, sessions: &Arc<OrderSessions>) -> String {
    with_order_table(sessions, || serde_json::to_string(frame)).expect("encodes")
}

/// One lease: the writer's half over `ours` (the test table, the one its orders are named in), the reader's over
/// `theirs`.
struct Lease {
    ours: Arc<OrderSessions>,
    out: LeaseKeysOut,
    reader: LeaseKeysIn,
    theirs: Arc<OrderSessions>,
}

impl Lease {
    /// Tables whose numbers differ: the reader's holds a row and a foreign id the writer's never saw first.
    fn new() -> Lease {
        let theirs = Arc::new(OrderSessions::new());
        theirs.row("Z", 3);
        theirs.parse("manual-0");
        Lease {
            ours: table(),
            out: LeaseKeysOut::default(),
            reader: LeaseKeysIn::default(),
            theirs,
        }
    }

    /// `frame` written as JSON lines, its declarations first: the lines, or the writer's refusal.
    fn write<F: Frame>(&self, frame: &F) -> Result<Vec<String>, String> {
        let line = |buf: &mut Vec<u8>, frame: &F| {
            let start = buf.len();
            serde_json::to_writer(&mut *buf, frame).map_err(|e| {
                buf.truncate(start);
                e.to_string()
            })?;
            buf.push(b'\n');
            Ok(())
        };
        let mut buf = Vec::new();
        let wrote = self.out.write_frame(
            &mut buf,
            &self.ours,
            |buf| line(buf, frame),
            |buf, due| line(buf, &F::declaring(due)),
        );
        let lines = String::from_utf8(buf).expect("JSON").lines().map(String::from).collect();
        wrote.map(|()| lines)
    }

    /// `lines` read in order, each declaration taken in: the last frame, or the reader's protocol violation.
    fn read<F: Frame>(&self, lines: &[String]) -> Result<F, String> {
        let mut last = None;
        for line in lines {
            let frame: F = self
                .reader
                .read_frame(&self.theirs, || serde_json::from_str(line))
                .map_err(|e| e.to_string())?;
            match frame.declared() {
                Ok(due) => self.reader.take(due, &self.theirs)?,
                Err(frame) => last = Some(frame),
            }
        }
        Ok(last.expect("a frame"))
    }

    /// `frame` written and read: how many declarations went before it. Every order it names is the reader's own key
    /// of the same text.
    fn cross<F: Frame>(&self, frame: &F) -> usize {
        let lines = self.write(frame).expect("written");
        let read: F = self.read(&lines).expect("every key declared");
        assert_eq!(text(&read, &self.theirs), text(frame, &self.ours));
        lines.len() - 1
    }
}

fn up_frames() -> Vec<TradeUp> {
    vec![
        TradeUp::Submit { command_sequence: 1, order: order(A) },
        TradeUp::SubmitBatch { command_sequence: 2, orders: vec![order(A), order(B)] },
        TradeUp::Cancel {
            command_sequence: 3,
            order_client_id: key("c1"),
            intent: OrderCancelIntent::Routine,
        },
        TradeUp::CancelBatch {
            command_sequence: 4,
            order_client_ids: vec![key(A), key("c1")],
            intent: OrderCancelIntent::RiskOff,
        },
        TradeUp::Modify {
            command_sequence: 5,
            order: order("c2"),
            new_qty: Some(1.0),
            new_price: None,
            new_trigger_price: None,
        },
        TradeUp::Confirm { command_sequence: 6, order_client_id: key(B) },
        TradeUp::AdoptRestored {
            command_sequence: 7,
            pairs: vec![(key(A), "BTCUSDT".into()), (key("c3"), "BTCUSDT".into())],
            venue_ids: vec![(key("c3"), "81234567".into())],
        },
        TradeUp::WireIds { rid: 8, order_client_ids: vec![key("c4")] },
        TradeUp::ResolveOrders { rid: 9, order_client_ids: vec![key(A), key("c4")] },
        // an order's parent, links and list are keys too
        TradeUp::Submit {
            command_sequence: 10,
            order: OrderRequest {
                parent_order_id: Some(key("c5")),
                linked_order_ids: vec![key(B), key("c6")],
                order_list_id: Some(key("c7")),
                ..order(A)
            },
        },
    ]
}

#[test]
fn every_up_frame_reads_as_the_readers_own_keys_declared_once() {
    let lease = Lease::new();
    let declared: Vec<usize> =
        (0..2).flat_map(|_| up_frames()).map(|frame| lease.cross(&frame)).collect();
    // A's row, then c1, c2, c3, c4 and c5..c7 as each is first named; the second pass names nothing new
    let first = [1, 0, 1, 0, 1, 0, 1, 1, 0, 1];
    assert_eq!(declared, [first, [0; 10]].concat());
}

#[test]
fn every_down_frame_reads_as_the_readers_own_keys() {
    let lease = Lease::new();
    let accepted = |id: &str| TradeDown::Event {
        account: AccountRef::from_word("binance").expect("a key"),
        gateway_epoch: 1,
        sequence: 1,
        timestamp_ms: 1,
        replayed: false,
        event: Event::OrderAccepted(OrderAccepted {
            order_client_id: key(id),
            venue_order_id: None,
            timestamp: 1,
        }),
    };
    let frames = [
        accepted(A),
        accepted("c1"),
        accepted(""),
        TradeDown::WireIdsReply { rid: 1, pairs: vec![(key("c1"), "0x1".into())] },
        TradeDown::OrdersResolved {
            rid: 2,
            results: vec![OrderResolution {
                order_client_id: key(B),
                state: ResolveState::Tracked,
            }],
        },
    ];
    let declared: Vec<usize> = frames.iter().map(|frame| lease.cross(frame)).collect();
    assert_eq!(declared, [1, 1, 0, 0, 0], "the empty id needs no declaration");
}

/// A key whose row or foreign number the peer never declared ends the lease: nothing reads it as another order.
#[test]
fn an_undeclared_row_or_foreign_id_is_a_protocol_violation() {
    for id in [A, "c1"] {
        let lease = Lease::new();
        let lines = lease
            .write(&TradeUp::Confirm { command_sequence: 1, order_client_id: key(id) })
            .expect("written");
        assert_eq!(lines.len(), 2, "{id} is declared first");
        let why = lease.read::<TradeUp>(&lines[1..]).expect_err("undeclared");
        assert!(why.contains("not declared"), "{why}");
    }
}

/// A declaration out of bounds, and a key whose number its row's form cannot write, end the lease.
#[test]
fn a_declaration_out_of_bounds_or_a_number_past_its_form_is_a_protocol_violation() {
    let theirs = OrderSessions::new();
    let long = "E".repeat(MAX_DECLARED_TEXT_BYTES + 1);
    for rows in [vec![(0, "E".into(), 2)], vec![(1, "E".into(), 13)], vec![(1, long.clone(), 2)]] {
        let declared = OrderKeyDeclarations { rows, ..OrderKeyDeclarations::default() };
        assert!(LeaseKeysIn::default().take(declared, &theirs).is_err());
    }
    for foreign in [vec![(0, "".into())], vec![(5, long.as_str().into())]] {
        let declared = OrderKeyDeclarations { foreign, ..OrderKeyDeclarations::default() };
        assert!(LeaseKeysIn::default().take(declared, &theirs).is_err());
    }
    // a name numbered 0, of no kind, past the text bound, or whose word its kind does not read
    for names in [
        vec![(0, 1, "BTCUSDT".to_string())],
        vec![(1, 9, "BTCUSDT".to_string())],
        vec![(1, 1, long.clone())],
        vec![(1, 2, "nowhere#ALT".to_string())],
    ] {
        let declared = OrderKeyDeclarations { names, ..OrderKeyDeclarations::default() };
        assert!(LeaseKeysIn::default().take(declared, &theirs).is_err());
    }
    let lease = Lease::new();
    let row = OrderKeyDeclarations {
        rows: vec![(1, "E000000".into(), 2)],
        ..OrderKeyDeclarations::default()
    };
    lease.reader.take(row, &lease.theirs).expect("in bounds");
    // `Confirm` is `TradeUp`'s place 6 on the lease (`vike_model::lease_codes`)
    let past = format!(r#"[6,{{"command_sequence":1,"order_client_id":[1,{},0,0,0]}}]"#, 36 * 36);
    let why = lease.read::<TradeUp>(&[past]).expect_err("two digits hold less");
    assert!(why.contains("past its row's form"), "{why}");
    let within = r#"[6,{"command_sequence":1,"order_client_id":[1,7,0,0,0]}]"#.to_string();
    assert!(lease.read::<TradeUp>(&[within]).is_ok());
}

/// shortcut's end (`LeaseKeysOut::write_frame`): a frame whose declaration would pass the budget goes after several
/// declarations, each under it.
#[test]
fn a_declaration_over_its_budget_is_cut_into_several() {
    let lease = Lease::new();
    let ids = (0..64).map(|i| key(&format!("{i:0>200}"))).collect::<Vec<_>>();
    let frame = TradeUp::CancelBatch {
        command_sequence: 1,
        order_client_ids: ids,
        intent: OrderCancelIntent::RiskOff,
    };
    let lines = lease.write(&frame).expect("written");
    assert!(lines.len() > 2, "{} declarations", lines.len() - 1);
    for line in &lines[..lines.len() - 1] {
        assert!(line.len() <= DECLARATION_BUDGET_BYTES, "{} bytes", line.len());
    }
    let read: TradeUp = lease.read(&lines).expect("every key declared");
    assert_eq!(text(&read, &lease.theirs), text(&frame, &lease.ours));
}

/// A frame's key is its SENDER's five numbers; the empty id is zeros, declared by nothing.
#[test]
fn a_frame_writes_its_keys_as_numbers_and_the_empty_id_as_zeros() {
    let lease = Lease::new();
    let ours = key(A);
    let OrderIdSuffix { intent, role, generation } = ours.suffix();
    let one = format!("[{},{},{intent},{role},{generation}]", ours.session(), ours.number());
    let lines = lease
        .write(&TradeUp::WireIds { rid: 1, order_client_ids: vec![ours, OrderIdKey::EMPTY] })
        .expect("written");
    assert_eq!(lines.len(), 2, "A's row alone is declared");
    assert!(lines[0].contains(r#""foreign":[]"#), "{}", lines[0]);
    assert!(
        lines[1].ends_with(&format!(r#""order_client_ids":[{one},[0,0,0,0,0]]}}]"#)),
        "{}",
        lines[1]
    );
    let read: TradeUp = lease.read(&lines).expect("declared");
    let TradeUp::WireIds { order_client_ids, .. } = read else { unreachable!() };
    assert_eq!(order_client_ids[1], OrderIdKey::EMPTY, "the reader's own empty key");
}

/// A key whose text no declaration may carry refuses its frame, and marks nothing: the next frame naming it is
/// refused again rather than sent undeclared.
#[test]
fn a_key_that_cannot_be_declared_refuses_its_frame() {
    let lease = Lease::new();
    let long = key(&"x".repeat(MAX_DECLARED_TEXT_BYTES + 1));
    let cancel = TradeUp::Cancel {
        command_sequence: 1,
        order_client_id: long,
        intent: OrderCancelIntent::Routine,
    };
    for _ in 0..2 {
        let why = lease.write(&cancel).expect_err("refused");
        assert!(why.contains("cannot be declared"), "{why}");
    }
}
