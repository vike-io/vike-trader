//! The fixed layout (`fixed.rs`): every hot message it carries reads back as it was sent, every other one crosses as
//! msgpack, and a malformed body is refused in words, never a panic.

use std::io;

use vike_hub_protocol::child_pipe::FIXED_BODY;
use vike_marketdata::{Bar, TickQuote, TickTrade};
use vike_model::{
    ContractValue, FlowToxicity, Grid, LeverageCeiling, MarketDayKind, OrderPeg, OrderPegAnchor,
    OrderPlacement, OrderStrategyId, StreamDelay, TickMark, TradingState, TradingStatus,
    TradingStatusCause, Venue,
};

use super::super::{
    BrokerCall, CHILD_MAX_FRAME_LEN, Event, FromChild, Hook, PipeStatus, SentRows, SeriesDelta,
    ToChild, View, ViewBroker, ViewRow,
};
use super::{read_from_child, read_to_child, write_event, write_reply};

fn id(n: u64) -> OrderStrategyId {
    OrderStrategyId::new(n).expect("not zero")
}

fn quote() -> TickQuote {
    TickQuote {
        timestamp: 5,
        local_timestamp: 6,
        bid: 100.0,
        ask: 100.5,
        bid_size: 1.0,
        ask_size: 2.0,
        symbol: Default::default(),
    }
}

/// A row with every optional field held, a NaN average price and a status whose route is two numbers.
fn row(price: f64) -> ViewRow {
    ViewRow {
        position: 0.25,
        price,
        average_price: f64::NAN,
        data_delay: Some(StreamDelay::Delayed { lag_ms: Some(900_000) }),
        grid: Some(Grid {
            tick_size: Some(0.1),
            lot_size: None,
            min_notional: Some(5.0),
            min_qty: None,
        }),
        contract_value: Some(ContractValue::inverse(100.0)),
        market_day: MarketDayKind::FxWeek,
        trading_status: PipeStatus {
            status: TradingStatus::active(None, 7),
            route_venue: Venue::Bybit.code(),
            route_label: 1,
        },
    }
}

fn view(rows: Vec<ViewRow>, places: Option<Vec<u32>>) -> View {
    View {
        rows,
        places,
        seq: 2,
        equity: 1_000.5,
        index: 41,
        now: 1_763_510_400_000,
        bars: vec![SeriesDelta {
            place: 0,
            from: 40,
            bars: vec![Bar::ohlcv(1, 1.0, 2.0, 0.5, 1.5, 3.0)],
            symbol: Some(0),
            symbols: Vec::new(),
        }],
        inputs: vec![SeriesDelta {
            place: 0,
            from: 0,
            bars: Vec::new(),
            symbol: None,
            symbols: Vec::new(),
        }],
        closed_from: 3,
        closed: Vec::new(),
        closed_symbols: Vec::new(),
        trading_status: PipeStatus::default(),
        leverage_ceiling: LeverageCeiling { mount: Some(3.0), account: None },
        universe: None,
        perp_metrics: Vec::new(),
    }
}

fn event(hook: Hook, view: View) -> Event {
    Event {
        sequence: 9,
        hook,
        view: Some(view),
        order_ids_floor: Some(id(40)),
        symbol: Some(0),
        names: Vec::new(),
    }
}

/// Every hook the layout carries.
fn hot_hooks() -> Vec<Hook> {
    vec![
        Hook::Start,
        Hook::Stop,
        Hook::Bar(Bar::ohlcv(60_000, 1.0, 2.0, 0.5, 1.5, 3.0)),
        Hook::TickQuote(quote()),
        Hook::TickTrade(TickTrade {
            timestamp: 1,
            local_timestamp: 2,
            price: 3.0,
            size: 4.0,
            is_buyer_maker: true,
            symbol: Default::default(),
        }),
        Hook::Mark(TickMark { symbol: Default::default(), price: 2.5, timestamp: 3 }),
        Hook::ReferenceQuote { venue: Venue::Binance, quote: quote() },
        Hook::Flow(FlowToxicity { bid: 0.25, ask: 0.75, timestamp: 4 }),
    ]
}

/// `event` written by the supervisor's path, the frame's body, and the event the child's path reads from it.
fn trip(event: Event) -> (Vec<u8>, Event) {
    let mut frame = Vec::new();
    write_event(&mut frame, event).expect("written");
    let ToChild::Event(back) = read_to_child(&mut frame.as_slice()).expect("read") else {
        panic!("not an event")
    };
    (frame.split_off(4), *back)
}

#[test]
fn every_hot_hook_crosses_fixed_and_reads_back_as_it_was() {
    for hook in hot_hooks() {
        let sent = event(hook, view(vec![row(1.5), row(2.5)], Some(vec![0, 3])));
        let want = format!("{sent:?}");
        let (body, back) = trip(sent);
        assert_eq!(body.first(), Some(&FIXED_BODY), "fixed: {want}");
        assert_eq!(format!("{back:?}"), want);
    }
    // no row changed, nothing optional held
    let bare_view =
        View { leverage_ceiling: LeverageCeiling::default(), ..view(Vec::new(), Some(Vec::new())) };
    let bare = Event { order_ids_floor: None, symbol: None, ..event(Hook::Start, bare_view) };
    let want = format!("{bare:?}");
    let (body, back) = trip(bare);
    assert_eq!(body.first(), Some(&FIXED_BODY));
    assert_eq!(format!("{back:?}"), want);
}

#[test]
fn an_event_the_layout_does_not_carry_crosses_as_msgpack() {
    let halted = TradingStatus::new(None, TradingState::Halted, TradingStatusCause::Operator, 1)
        .expect("a cause at its step");
    let not_carried = [
        // a whole view (a child's first, a rebuilt universe)
        event(Hook::Start, view(vec![row(1.0)], None)),
        // a name told
        Event {
            names: vec!["BTCUSDT".into()],
            ..event(Hook::Start, view(Vec::new(), Some(Vec::new())))
        },
        // a status with a cause
        event(
            Hook::Start,
            View { trading_status: PipeStatus::of(halted), ..view(Vec::new(), Some(Vec::new())) },
        ),
        // a hook the layout does not carry
        event(Hook::FeedStatus(vike_model::FeedStatus::Stale), view(Vec::new(), Some(Vec::new()))),
        // a series whose bars name their symbols one by one
        event(
            Hook::Start,
            View {
                bars: vec![SeriesDelta {
                    place: 0,
                    from: 0,
                    bars: vec![Bar::ohlcv(1, 1.0, 1.0, 1.0, 1.0, 1.0)],
                    symbol: None,
                    symbols: vec![Some(1)],
                }],
                ..view(Vec::new(), Some(Vec::new()))
            },
        ),
    ];
    for sent in not_carried {
        let want = format!("{sent:?}");
        let (body, back) = trip(sent);
        assert_ne!(body.first(), Some(&FIXED_BODY), "msgpack: {want}");
        assert_eq!(format!("{back:?}"), want);
    }
}

/// Every call the layout carries, one of each order kind.
fn hot_calls() -> Vec<BrokerCall> {
    let place = |n: u64, label: &str, order| BrokerCall::Place {
        id: id(n),
        symbol: 1,
        label: label.into(),
        side: -1,
        qty: 0.5,
        order,
        reduce_only: n.is_multiple_of(2),
    };
    vec![
        place(1, "bid", OrderPlacement::Market),
        place(2, "", OrderPlacement::Limit { price: 99.5 }),
        place(3, "café", OrderPlacement::Stop { trigger: 98.0 }),
        place(4, "sl", OrderPlacement::StopLimit { trigger: 98.0, limit: 97.5 }),
        place(5, "tp", OrderPlacement::TakeProfit { trigger: 105.0, limit: None }),
        place(6, "tp", OrderPlacement::TakeProfit { trigger: 105.0, limit: Some(105.5) }),
        place(7, "tr", OrderPlacement::Trailing { trail: 1.5, activation: Some(101.0) }),
        place(8, "tr", OrderPlacement::Trailing { trail: 1.5, activation: None }),
        place(
            9,
            "peg",
            OrderPlacement::Pegged {
                peg: OrderPeg { anchor: OrderPegAnchor::Primary, offset: -0.1 },
            },
        ),
        place(10, "ice", OrderPlacement::Iceberg { price: 99.0, display: 0.1 }),
        BrokerCall::Modify {
            order: id(1),
            new_qty: None,
            new_price: Some(99.6),
            new_trigger: None,
        },
        BrokerCall::Modify {
            order: id(2),
            new_qty: Some(0.25),
            new_price: None,
            new_trigger: Some(f64::NAN),
        },
        BrokerCall::Cancel { order: id(3) },
    ]
}

fn reply_frame(calls: Vec<BrokerCall>) -> Vec<u8> {
    let mut frame = Vec::new();
    write_reply(&mut frame, 7, calls).expect("written");
    frame
}

fn read_reply_frame(frame: &[u8]) -> io::Result<FromChild> {
    read_from_child(&mut &frame[..])
}

#[test]
fn a_reply_of_places_modifies_and_cancels_crosses_fixed_and_reads_back_as_it_was() {
    let calls = hot_calls();
    let want = format!("{:?}", FromChild::Reply { sequence: 7, calls: calls.clone() });
    let frame = reply_frame(calls);
    assert_eq!(frame.get(4), Some(&FIXED_BODY));
    assert_eq!(format!("{:?}", read_reply_frame(&frame).expect("read")), want);
    // the empty reply, every hook's most common answer
    let empty = reply_frame(Vec::new());
    assert_eq!(empty.get(4), Some(&FIXED_BODY));
    assert!(
        matches!(read_reply_frame(&empty), Ok(FromChild::Reply { sequence: 7, calls }) if calls.is_empty())
    );
    // a call the layout does not carry: the whole reply as msgpack
    let mut mixed = hot_calls();
    mixed.push(BrokerCall::PlaceGroup { first: None, symbol: 0, legs: Vec::new() });
    let want = format!("{:?}", FromChild::Reply { sequence: 7, calls: mixed.clone() });
    let frame = reply_frame(mixed);
    assert_ne!(frame.get(4), Some(&FIXED_BODY));
    assert_eq!(format!("{:?}", read_reply_frame(&frame).expect("read")), want);
}

/// The frame with `body` as its body.
fn framed(body: &[u8]) -> Vec<u8> {
    let mut frame = u32::try_from(body.len()).expect("small").to_be_bytes().to_vec();
    frame.extend_from_slice(body);
    frame
}

/// ⚠ The host reads the child's bytes as untrusted: a body cut anywhere, a byte changed anywhere, a count past the
/// body, a code outside its values, a label that is not UTF-8 or a byte after the last label is refused as
/// `InvalidData` or read as some reply, never a panic.
#[test]
fn a_malformed_reply_is_refused_never_a_panic() {
    let body = reply_frame(hot_calls()).split_off(4);
    for cut in 1..body.len() {
        let read = read_reply_frame(&framed(&body[..cut]));
        assert_eq!(
            read.expect_err("a cut body").kind(),
            io::ErrorKind::InvalidData,
            "cut at {cut}"
        );
    }
    for at in 1..body.len() {
        for byte in [0x00, 0x01, 0x07, 0x7f, 0x80, 0xff] {
            let mut changed = body.clone();
            changed[at] = byte;
            if let Err(e) = read_reply_frame(&framed(&changed)) {
                assert_eq!(e.kind(), io::ErrorKind::InvalidData, "byte {byte:#x} at {at}");
            }
        }
    }
    let head = 2 + 8;
    let refused = |body: &[u8], why: &str| {
        let e = read_reply_frame(&framed(body)).expect_err(why);
        assert_eq!(e.kind(), io::ErrorKind::InvalidData, "{why}: {e}");
    };
    let mut huge = body.clone();
    huge[head..head + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    refused(&huge, "a count past the body");
    let call = head + 4;
    for (offset, byte, why) in
        [(0, 9, "a call verb"), (1, 8, "an order kind"), (2, 2, "a reduce-only flag")]
    {
        let mut bad = body.clone();
        bad[call + offset] = byte;
        refused(&bad, why);
    }
    let mut zero_id = body.clone();
    zero_id[call + 13..call + 21].fill(0);
    refused(&zero_id, "an order id of 0");
    let mut trailing = body.clone();
    trailing.push(0);
    refused(&trailing, "a byte after the last label");
    let mut not_utf8 = body.clone();
    let last = not_utf8.len() - 1;
    not_utf8[last] = 0xff;
    refused(&not_utf8, "a label that is not UTF-8");
}

/// The child reads the host's event as carefully: a cut or changed body is refused, never a panic.
#[test]
fn a_malformed_event_is_refused_never_a_panic() {
    let (body, _) = trip(event(hot_hooks()[2].clone(), view(vec![row(1.5)], Some(vec![0]))));
    for cut in 1..body.len() {
        let read = read_to_child(&mut framed(&body[..cut]).as_slice());
        assert_eq!(
            read.expect_err("a cut body").kind(),
            io::ErrorKind::InvalidData,
            "cut at {cut}"
        );
    }
    for at in 1..body.len() {
        for byte in [0x00, 0x01, 0x7f, 0x80, 0xff] {
            let mut changed = body.clone();
            changed[at] = byte;
            if let Err(e) = read_to_child(&mut framed(&changed).as_slice()) {
                assert_eq!(e.kind(), io::ErrorKind::InvalidData, "byte {byte:#x} at {at}");
            }
        }
    }
}

/// The rows a child is sent are the ones that changed (a NaN row is not "changed" by being NaN), every row on its
/// first view; a change it cannot place (a missed view) is refused in words, and a restarted child, sent everything
/// again, takes it.
#[test]
fn only_changed_rows_cross_and_a_missed_change_is_refused() {
    let mut sent = SentRows::default();
    let (rows, places, seq) = sent.rows(vec![row(1.0), row(2.0)]);
    assert_eq!((rows.len(), places, seq), (2, None, 1), "the first view: every row");
    let (rows, places, seq) = sent.rows(vec![row(1.0), row(2.0)]);
    assert_eq!(
        (rows.len(), places, seq),
        (0, Some(Vec::new()), 2),
        "nothing changed, the NaN row included"
    );
    let (rows, places, seq) = sent.rows(vec![row(1.0), row(2.5)]);
    assert_eq!((rows.len(), places.clone(), seq), (1, Some(vec![1]), 3), "one row moved");

    // the child of a mount with no series: the rows alone, the route's label told as name 0
    let at = |seq: u32, rows: Vec<ViewRow>, places: Option<Vec<u32>>| View {
        seq,
        bars: Vec::new(),
        inputs: Vec::new(),
        closed_from: 0,
        ..view(rows, places)
    };
    let mut child = ViewBroker::default();
    child.learn(vec!["DEMO".into()]);
    child.absorb(at(1, vec![row(1.0), row(2.0)], None)).expect("a whole view");
    let why =
        child.absorb(at(3, rows.clone(), places.clone())).expect_err("view 2 was never taken");
    assert_eq!(why, "a change of rows for view 3, view 1 held");
    child.absorb(at(2, Vec::new(), Some(Vec::new()))).expect("view 2");
    child.absorb(at(3, rows, places)).expect("view 3");
    assert_eq!(vike_model::OrderBroker::price(&child, vike_model::SymbolId::from_index(1)), 2.5);
    let past = child.absorb(at(4, vec![row(9.0)], Some(vec![5])));
    assert_eq!(past.expect_err("no row 5"), "a changed row at 5 past the 2 held");
}

/// A fixed frame passes the child's cap exactly as a msgpack one does: a length over [`CHILD_MAX_FRAME_LEN`] is refused
/// at its four bytes, before anything is allocated or waited for, whatever the body's first byte says; one at the cap
/// is read (and its body then judged).
#[test]
fn a_fixed_frame_over_the_child_cap_is_refused_before_it_is_read() {
    let over = CHILD_MAX_FRAME_LEN + 1;
    let mut frame = over.to_be_bytes().to_vec();
    frame.extend_from_slice(&[FIXED_BODY, 2]);
    let e = read_reply_frame(&frame).expect_err("over the cap");
    assert_eq!(e.kind(), io::ErrorKind::InvalidData);
    assert!(e.to_string().contains(&format!("{CHILD_MAX_FRAME_LEN}-byte cap")), "{e}");
    let mut at_cap = CHILD_MAX_FRAME_LEN.to_be_bytes().to_vec();
    at_cap.extend_from_slice(&[FIXED_BODY, 2]);
    let e = read_reply_frame(&at_cap).expect_err("declared, never sent");
    assert_eq!(
        e.kind(),
        io::ErrorKind::UnexpectedEof,
        "read up to the cap, then the bytes ran out: {e}"
    );
}

/// The largest reply a strategy sends in practice, 10,000 places, crosses fixed far under the child's cap and reads
/// back whole through the capped read.
#[test]
fn a_fixed_reply_of_ten_thousand_places_is_far_under_the_child_cap() {
    let calls: Vec<BrokerCall> = (1..=10_000u32)
        .map(|n| BrokerCall::Place {
            id: id(u64::from(n)),
            symbol: 0,
            label: format!("level-{n}"),
            side: 1,
            qty: 1.0,
            order: OrderPlacement::Limit { price: 100.0 + f64::from(n) },
            reduce_only: false,
        })
        .collect();
    let frame = reply_frame(calls);
    assert_eq!(frame.get(4), Some(&FIXED_BODY));
    println!(
        "MEASURED a fixed reply of 10,000 places: {} bytes; the cap {CHILD_MAX_FRAME_LEN}",
        frame.len()
    );
    assert!(frame.len() < CHILD_MAX_FRAME_LEN as usize / 8, "{} bytes", frame.len());
    let read = read_reply_frame(&frame);
    assert!(matches!(read, Ok(FromChild::Reply { calls, .. }) if calls.len() == 10_000));
}
