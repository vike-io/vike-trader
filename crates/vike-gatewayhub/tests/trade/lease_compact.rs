//! **The trade lease's compact form on the daemon's side** (`vike_gatewayhub_client::proto`'s `encode_compact_down`
//! and its module doc): a daemon states the program it runs only when it knows it; a client that says the SAME
//! program in its `Reads` trades in compact frames both ways (the hot frames compact, every other frame named); a
//! client of another program, or one that says nothing, is answered named msgpack and its compact frame ends the
//! lease as undecodable; and the REAL client, of the same program or another, moves its orders and fills whole.
#![cfg(feature = "trade")]

use std::time::Duration;

use vike_execution::{ExecutionClient, Ingest};
use vike_gatewayhub::server::limits::ServerConfig;
use vike_gatewayhub::testkit::gateway::{TradeKit, trade_keys};
use vike_gatewayhub::testkit::trade::{ExecutionCall, TradeLaneScript};
use vike_gatewayhub::testkit::{raw_peer, trade_rig};
use vike_gatewayhub_client::proto::{
    AdapterReply, COMPACT_BODY_MAGIC, FEATURE_TRADE_COMPACT_PREFIX,
    GATEWAY_TRADE_UP_FRAME_CEILING_BYTES, Request, Response, TRADE_ORDER_KEYS_WORD, TradeBye,
    TradeDown, TradeUp, encode_compact_up, trade_compact_feature,
};
use vike_gatewayhub_client::test_support::fake_trade_peer::{account, lane_with_capacity};
use vike_gatewayhub_client::trade::TradeLeaseBuilder;
use vike_hub_protocol::auth::Scope;
use vike_hub_protocol::features::FEATURE_REFUSAL_FRAME;
use vike_hub_protocol::frame::{BodyCodec, write_frame_as};
use vike_hub_protocol::handshake::HandshakeFrame;
use vike_model::AccountTier;
use vike_model::events::{Event, FillEvent, LiquiditySide, OrderFilled, PositionSide, TradeId};
use vike_order_sessions::test_support::{in_table, key};

use raw_peer::Raw;
use trade_rig::{Rig, accepted, fast_trade_timings, order, rig, rig_with, start_args};
use vike_log::poll::wait_until;

const WAIT: Duration = Duration::from_secs(5);

/// The program the test daemon states it runs.
const PROGRAM: &str = "0f1e2d3c";

/// A daemon that states [`PROGRAM`].
fn compact_rig() -> Rig {
    let kit = TradeKit { build: Some(PROGRAM.into()), ..TradeKit::default() };
    rig_with(TradeLaneScript::new(&["binance"]), ServerConfig::PRODUCTION, kit)
}

/// A raw lease that says `reads` after its handshake (and that it reads order keys, as every lease must), opened in
/// msgpack, its adapter started.
fn raw_lease(rig: &Rig, reads: &[String]) -> Raw {
    let mut raw = Raw::open(rig.gw.addr(), &trade_keys(), Scope::Trade);
    let mut reads = reads.to_vec();
    reads.push(TRADE_ORDER_KEYS_WORD.to_string());
    raw.send(&HandshakeFrame::Reads { features: reads });
    let open = Request::TradeOpen {
        client_id: "compact".to_string(),
        venue: vike_model::Venue::Binance,
        account: vike_model::accounts::account_keys::AccountLabel::Default,
        tier: AccountTier::Demo,
        resume: None,
        takeover: false,
        row: None,
    };
    write_frame_as(&mut raw.stream, BodyCodec::Msgpack, &open).expect("written");
    assert!(matches!(raw.recv::<Response>(), Response::TradeOpened(_)));
    let mut start = start_args();
    start.rid = 1;
    // through the lease's writer: its symbol and account are the lease's numbers, declared ahead
    raw.send_encoded(|out| write_frame_as(out, BodyCodec::Msgpack, &TradeUp::AdapterStart(start)));
    let (frame, _) = down(&mut raw);
    assert!(matches!(frame, TradeDown::AdapterReply { rid: 1, .. }), "{frame:?}");
    raw
}

/// The next lease frame that is not a heartbeat, read by a reader of THIS build (either form) on [`raw_lease`]'s
/// account, and its body.
fn down(raw: &mut Raw) -> (TradeDown, Vec<u8>) {
    let lease =
        vike_model::accounts::account_keys::AccountRef::sole_account_of(vike_model::Venue::Binance);
    loop {
        let (frame, body) = raw.recv_down(Some(lease)).expect("a lease frame");
        if !matches!(frame, TradeDown::Heartbeat) {
            return (frame, body);
        }
    }
}

/// Send `TradeUp::Submit` of `order_client_id` in the compact form, as one whole frame (its key declared first).
fn send_compact_submit(raw: &mut Raw, command_sequence: u64, order_client_id: &str) {
    let submit = TradeUp::Submit { command_sequence, order: order(order_client_id) };
    raw.send_encoded(|frame| {
        assert!(encode_compact_up(frame, &submit, GATEWAY_TRADE_UP_FRAME_CEILING_BYTES));
        Ok(())
    });
}

fn says(words: &[&str]) -> Vec<String> {
    words.iter().map(|w| (*w).to_string()).collect()
}

#[test]
fn a_daemon_states_its_program_only_when_it_knows_it() {
    let states = |rig: &Rig| {
        let raw = Raw::open(rig.gw.addr(), &trade_keys(), Scope::Trade);
        raw.features
            .iter()
            .filter(|f| f.starts_with(FEATURE_TRADE_COMPACT_PREFIX))
            .cloned()
            .collect::<Vec<_>>()
    };
    assert_eq!(states(&rig()), Vec::<String>::new(), "a daemon that states no program");
    assert_eq!(states(&compact_rig()), vec![trade_compact_feature(PROGRAM)]);
}

#[test]
fn a_client_of_the_same_program_trades_in_compact_frames_both_ways() {
    let rig = compact_rig();
    let word = trade_compact_feature(PROGRAM);
    let mut raw = raw_lease(&rig, &says(&[FEATURE_REFUSAL_FRAME, &word]));
    let adapter = rig.lane.adapter("binance", None).expect("the adapter was started");
    send_compact_submit(&mut raw, 1, "c1");
    let (ack, body) = down(&mut raw);
    assert_eq!(ack, TradeDown::CommandAck { command_sequence: 1 });
    assert!(body.starts_with(&COMPACT_BODY_MAGIC), "the ack is compact");
    assert!(wait_until(WAIT, || !adapter.calls().is_empty()));
    assert_eq!(adapter.calls()[0], ExecutionCall::Submit(order("c1")));
    assert!(adapter.emit(accepted("c1")));
    let (event, body) = down(&mut raw);
    assert!(
        matches!(&event, TradeDown::Event { event, .. } if *event == accepted("c1")),
        "{event:?}"
    );
    assert!(body.starts_with(&COMPACT_BODY_MAGIC), "the event is compact");
    // The lease's own account rides as a tag byte alone (`0`), right after the magic and the kind.
    assert_eq!(body[COMPACT_BODY_MAGIC.len() + 1], 0, "the event names no account");
    let TradeDown::Event { account, .. } = &event else { panic!("{event:?}") };
    assert_eq!(account.word(), "binance", "the reader puts the lease's account back");
    // A frame off the hot path stays named (its tag its place, through the lease's writer), on this lease too.
    raw.send_encoded(|out| write_frame_as(out, BodyCodec::Msgpack, &TradeUp::Ping));
    let (pong, body) = down(&mut raw);
    assert_eq!(pong, TradeDown::Pong);
    assert_eq!(BodyCodec::of(&body), BodyCodec::Msgpack);
}

#[test]
fn a_client_of_another_program_is_answered_named_and_its_compact_frame_ends_the_lease() {
    let rig = compact_rig();
    let other = trade_compact_feature("another-program");
    for reads in [says(&[FEATURE_REFUSAL_FRAME, &other]), says(&[FEATURE_REFUSAL_FRAME])] {
        let mut raw = raw_lease(&rig, &reads);
        let submit = TradeUp::Submit { command_sequence: 1, order: order("n1") };
        raw.send_encoded(|out| write_frame_as(out, BodyCodec::Msgpack, &submit));
        let (ack, body) = down(&mut raw);
        assert_eq!(ack, TradeDown::CommandAck { command_sequence: 1 });
        assert_eq!(BodyCodec::of(&body), BodyCodec::Msgpack, "a named ack for {reads:?}");
        send_compact_submit(&mut raw, 2, "n2");
        match down(&mut raw) {
            (TradeDown::Bye(TradeBye::Protocol(words)), body) => {
                assert!(
                    words.contains("undecodable") && words.contains("did not agree"),
                    "{words}"
                );
                assert_eq!(BodyCodec::of(&body), BodyCodec::Msgpack);
            }
            other => panic!("{other:?}"),
        }
        assert!(raw.closed_within(Duration::from_secs(3)), "the connection closes after the Bye");
    }
}

/// The real client of `program` against the daemon of [`PROGRAM`]: the lease speaks compact exactly when the two
/// are one program, and its orders and fills cross whole either way, the money's bits included.
fn real_client_round_trip(program: &str, compact: bool) {
    let rig = compact_rig();
    let (events, mut lane) = lane_with_capacity(4096);
    let link = rig.gw.trade_link().with_build(Some(program.into()));
    let session = TradeLeaseBuilder::new(link, account("tradehub-1"), events)
        .with_timings(fast_trade_timings())
        .open()
        .expect("the lease opens");
    assert_eq!(session.speaks_compact(), compact, "{program}");
    assert!(matches!(
        session.start_adapter(start_args()).expect("answered"),
        AdapterReply::Running { .. }
    ));
    let adapter = rig.lane.adapter("binance", None).expect("the adapter was started");
    let mut sent = order("c1");
    sent.qty = 0.1 + 0.2;
    sent.price = Some(f64::MIN_POSITIVE / 4.0);
    let mut exec = session.execution_client();
    exec.submit(&sent, &vike_order_sessions::test_support::table()).expect("sent");
    assert!(wait_until(WAIT, || !adapter.calls().is_empty()));
    assert_eq!(adapter.calls()[0], ExecutionCall::Submit(sent.clone()));
    let fill = FillEvent {
        trade_id: TradeId::new("t1").expect("an id"),
        order_client_id: key("c1"),
        venue: vike_model::Venue::Binance,
        symbol: "BTCUSDT".into(),
        side: 1,
        last_qty: sent.qty,
        last_price: -0.0,
        commission: 1e-300,
        commission_asset: vike_model::Asset::from_word("USDT"),
        liquidity_side: LiquiditySide::Taker,
        timestamp: 9,
        mark_price: Some(f64::MAX),
        position_side: PositionSide::Both,
    };
    let event = Event::OrderFilled(OrderFilled { order_client_id: key("c1"), fill, timestamp: 9 });
    assert!(adapter.emit(event.clone()));
    let seen = lane.collect_until(WAIT, 1, |i| matches!(i, Ingest::GatewayEvent(_)));
    let Some(Ingest::GatewayEvent(g)) = seen.first() else { panic!("{seen:?}") };
    let json = |e: &Event| in_table(|| serde_json::to_string(e).unwrap());
    assert_eq!(json(&g.event), json(&event));
    assert_eq!(g.event, event);
}

#[test]
fn the_real_client_of_the_same_program_runs_compact_and_moves_orders_and_fills_whole() {
    real_client_round_trip(PROGRAM, true);
}

#[test]
fn the_real_client_of_another_program_falls_back_to_named_and_moves_them_whole() {
    real_client_round_trip("another-program", false);
}
