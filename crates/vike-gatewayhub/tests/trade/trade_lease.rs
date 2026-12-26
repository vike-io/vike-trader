//! **The trade LEASE, against the real server and the real client** (B.6 and B.7 of the wave-2 plan):
//! who may open one, what a refusal looks like, the explicit fenced takeover, the watermark a reconnect
//! is answered with, the heartbeat that releases a ghost client, the exemption from the idle read
//! timeout, and the daemon's stop.
#![cfg(feature = "trade")]

use std::time::Duration;

use vike_gatewayhub::testkit::gateway::{LoopbackGateway, TradeKit, keys, trade_keys};
use vike_gatewayhub::testkit::trade::{ScriptedStart, TradeCall, TradeLaneScript};
use vike_gatewayhub_client::client::TradeLeaseOpenError;
use vike_gatewayhub_client::proto::{
    KNOWN_TRADE_FEATURES, Request, Response, TradeDown, TradeUp, advertised_trade_venues,
};
use vike_gatewayhub_client::trade::{TradeLeaseBuilder, TradeLinkState};
use vike_hub_protocol::auth::Scope;
use vike_model::AccountTier;
use vike_model::ArmingBlock;

use vike_gatewayhub::testkit::{raw_peer, trade_rig};

use raw_peer::Raw;
use trade_rig::{Rig, fast_trade_timings, open, order, quick_config, rig, rig_with, start_args};
use vike_gatewayhub::testkit::data::DataLaneScript;
use vike_gatewayhub::testkit::rest::RestLaneScript;
use vike_gatewayhub_client::test_support::fake_trade_peer::{account, lane};
use vike_log::poll::wait_until;

const WAIT: Duration = Duration::from_secs(5);

fn open_request(client_id: &str, venue: &str, tier: AccountTier) -> Request {
    Request::TradeOpen {
        client_id: client_id.to_string(),
        venue: vike_model::Venue::from_word(venue).expect("a roster venue"),
        account: vike_model::accounts::account_keys::AccountLabel::Default,
        tier,
        resume: None,
        takeover: false,
        row: None,
    }
}

/// A raw trade connection that says it reads order keys, as every client that opens a lease must.
fn raw_trade(rig: &Rig) -> Raw {
    let mut raw = Raw::open(rig.gw.addr(), &trade_keys(), Scope::Trade);
    raw.reads_order_keys();
    raw
}

#[test]
fn the_trade_class_is_advertised_by_a_trade_daemon_and_refused_by_a_data_one() {
    let rig = rig();
    let mut raw = raw_trade(&rig);
    for fixed in KNOWN_TRADE_FEATURES {
        assert!(raw.features.iter().any(|f| f == fixed), "{fixed} is not advertised");
    }
    assert_eq!(advertised_trade_venues(&raw.features), vec!["binance".to_string()]);
    raw.send(&Request::ArmingQuery);
    assert!(
        matches!(raw.recv::<Response>(), Response::ArmingTable(_)),
        "the Trade scope admits the trade queries"
    );

    // A daemon with no trade lane serves no Trade scope: the same coarse refusal as a wrong key, and
    // nothing trade-shaped in its Welcome.
    let data_only = LoopbackGateway::start(DataLaneScript::new(&[]), RestLaneScript::new());
    let mut raw = Raw::connect(data_only.addr());
    let (_, features) = raw.hello();
    assert!(
        features.iter().all(|f| !f.starts_with("gateway_trade") && !f.starts_with("trade_venue="))
    );
    match raw.authenticate(trade_keys().key_for(Scope::Trade), Scope::Trade) {
        vike_hub_protocol::handshake::HandshakeReply::AuthDenied { reason } => {
            assert_eq!(reason, "bad mac")
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_write_key_cannot_open_a_lease_it_is_the_trade_scope_alone() {
    let rig = rig();
    let mut raw = Raw::open(rig.gw.addr(), &keys(), Scope::Write);
    raw.send(&open_request("c1", "binance", AccountTier::Demo));
    match raw.recv::<Response>() {
        Response::Error(text) => {
            assert!(text.contains("TradeOpen") && text.contains("trade"), "{text}");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(rig.lane.starts(), 0);
}

#[test]
fn an_open_is_answered_with_the_epoch_the_lease_generation_and_the_stated_heartbeat() {
    let rig = rig();
    let (session, _lane) = open(&rig, "tradehub-1");
    let opened = session.opened().expect("the open reply is kept");
    assert_ne!(opened.gateway_epoch, 0);
    assert!(opened.lease_epoch >= 1);
    assert_eq!(opened.heartbeat_ms, 2_000, "production states the protocol's own period");
    assert_eq!((opened.received_through_command_sequence, opened.event_ring_floor), (0, Some(0)));
    assert_eq!(opened.project_token, "", "no project state directory was handed to this daemon");
}

#[test]
fn every_refusal_is_a_word_and_leaves_the_connection_positional() {
    let rig = rig_with(
        TradeLaneScript::new(&["binance", "okx"]).with_tier(
            "okx",
            None,
            Err(ArmingBlock::AccountInactive),
        ),
        quick_config(),
        TradeKit::default(),
    );
    let mut raw = raw_trade(&rig);
    let mut refusal = |request: Request| -> Response {
        raw.send(&request);
        let response = raw.recv::<Response>();
        raw.send(&Request::ArmingQuery);
        assert!(
            matches!(raw.recv::<Response>(), Response::ArmingTable(_)),
            "the connection is still positional after {response:?}"
        );
        response
    };

    // A venue this build carries no adapter for.
    match refusal(open_request("c1", "bybit", AccountTier::Demo)) {
        Response::TradeRefused { block_word, text } => {
            assert_eq!(
                block_word,
                vike_model::ArmingBlockWire::Known(vike_model::ArmingBlock::FeatureAbsent)
            );
            assert!(text.contains("bybit") && text.contains("binance"), "{text}");
        }
        other => panic!("{other:?}"),
    }
    // An account whose rows state no tier: the block account_tier names.
    match refusal(open_request("c1", "okx", AccountTier::Demo)) {
        Response::TradeRefused { block_word, .. } => {
            assert_eq!(
                block_word,
                vike_model::ArmingBlockWire::Known(vike_model::ArmingBlock::AccountInactive)
            );
        }
        other => panic!("{other:?}"),
    }
    // The tier the client believes is re-derived, never trusted.
    match refusal(open_request("c1", "binance", AccountTier::Live)) {
        Response::TradeRefused { block_word, text } => {
            assert_eq!(
                block_word,
                vike_model::ArmingBlockWire::Known(vike_model::ArmingBlock::AdapterFailed)
            );
            assert!(text.contains("Demo") && text.contains("Live"), "{text}");
        }
        other => panic!("{other:?}"),
    }
    // A paper account opens no lease.
    match refusal(open_request("c1", "binance", AccountTier::Paper)) {
        Response::TradeRefused { block_word, .. } => {
            assert_eq!(
                block_word,
                vike_model::ArmingBlockWire::Known(vike_model::ArmingBlock::PaperTier)
            );
        }
        other => panic!("{other:?}"),
    }
    // Malformed requests are positional errors.
    assert!(matches!(
        refusal(open_request("", "binance", AccountTier::Demo)),
        Response::Error(text) if text.contains("client id")
    ));
    assert!(matches!(
        refusal(open_request(&"x".repeat(500), "binance", AccountTier::Demo)),
        Response::Error(text) if text.contains("client id")
    ));
    // A label the grammar refuses does not decode: written by hand, as no typed open can say it.
    raw.send(&serde_json::json!({"TradeOpen": {
        "client_id": "c1", "venue": "binance", "account": "lower case", "tier": "demo",
        "resume": null, "takeover": false,
    }}));
    assert!(
        matches!(raw.recv::<Response>(), Response::Error(text) if text.contains("account label"))
    );
    raw.send(&Request::ArmingQuery);
    assert!(matches!(raw.recv::<Response>(), Response::ArmingTable(_)), "still positional");
    assert_eq!(rig.lane.starts(), 0, "nothing was started by a refusal");
}

/// **A store that cannot be READ at a `TradeOpen` is a transient plain error, never a refusal of the
/// account** (review 15, finding 3). `Response::TradeRefused` is what a client counts: three in a row on
/// a redial close its lease for good, and the adapter would run on with no tradehub. The store being
/// unreadable says nothing about the account, so the daemon answers `Response::Error` (which the client
/// retries on its dial schedule, uncounted) and keeps `TradeRefused` for the definitive answers: an
/// account that is inactive, has no row, or conflicts.
#[test]
fn an_unreadable_account_store_is_a_retryable_error_and_an_inactive_account_stays_a_refusal() {
    let rig = rig_with(
        TradeLaneScript::new(&["binance", "okx"])
            .with_tier("binance", None, Err(ArmingBlock::AccountNotInStore))
            .with_tier("okx", None, Err(ArmingBlock::AccountInactive)),
        quick_config(),
        TradeKit::default(),
    );
    let mut raw = raw_trade(&rig);
    raw.send(&open_request("c1", "binance", AccountTier::Demo));
    match raw.recv::<Response>() {
        Response::Error(text) => {
            assert!(text.contains("could not be read"), "the reason is named: {text}");
            assert!(text.contains("open again"), "…and it says to retry: {text}");
        }
        other => panic!("an unreadable store must not be an account refusal: {other:?}"),
    }
    raw.send(&open_request("c1", "okx", AccountTier::Demo));
    match raw.recv::<Response>() {
        Response::TradeRefused { block_word, .. } => {
            assert_eq!(
                block_word,
                vike_model::ArmingBlockWire::Known(ArmingBlock::AccountInactive),
                "a definitive answer stays one"
            );
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(rig.lane.starts(), 0);
}

#[test]
fn a_second_client_is_refused_naming_the_holder_and_a_takeover_displaces_it() {
    let rig = rig();
    let (first, _l1) = open(&rig, "tradehub-A");
    let holder = trade_keys().key_id(Scope::Trade).expect("the trade key has an id");

    let mut raw = raw_trade(&rig);
    raw.send(&open_request("tradehub-B", "binance", AccountTier::Demo));
    match raw.recv::<Response>() {
        Response::LeaseHeld { holder_key_id, since_ms } => {
            assert_eq!(holder_key_id, holder, "named by key id, never by key");
            assert!(since_ms > 0);
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(
        first.link_state(),
        TradeLinkState::Up,
        "the holder was not disturbed by the refusal"
    );

    // Through the client: a takeover is explicit.
    let (events, _l2) = lane();
    let err = TradeLeaseBuilder::new(rig.gw.trade_link(), account("tradehub-B"), events)
        .with_timings(fast_trade_timings())
        .open()
        .expect_err("held");
    assert!(matches!(err, TradeLeaseOpenError::LeaseHeld { .. }), "{err:?}");
    let (events, _l3) = lane();
    let second = TradeLeaseBuilder::new(rig.gw.trade_link(), account("tradehub-B"), events)
        .with_timings(fast_trade_timings())
        .with_takeover(true)
        .open()
        .expect("a takeover is granted");
    assert!(
        wait_until(WAIT, || first.link_state() == TradeLinkState::Closed),
        "the displaced holder was told and closed for good (it does not fight back)"
    );
    assert_eq!(second.link_state(), TradeLinkState::Up);
    let reason = first.closed_reason().expect("a reason");
    assert!(reason.contains("taken over") || reason.contains("takeover"), "{reason}");
}

#[test]
fn a_reconnect_is_fenced_the_old_connection_is_read_to_its_end_before_the_new_open_is_answered() {
    // The first connection's reader is held inside a slow adapter start while its client has already
    // written three orders: they sit unread in the kernel. The reconnect must not be answered until they
    // are read, so the watermark it is handed counts them.
    let rig = rig_with(
        TradeLaneScript::new(&["binance"]).with_start(
            "binance",
            None,
            ScriptedStart::live().after(Duration::from_millis(500)),
        ),
        quick_config(),
        TradeKit::default(),
    );
    let mut old = raw_trade(&rig);
    old.send(&open_request("tradehub-1", "binance", AccountTier::Demo));
    assert!(matches!(old.recv::<Response>(), Response::TradeOpened(_)));
    let mut start = start_args();
    start.rid = 1;
    start.route_key = vike_execution::testing::account_key("binance");
    old.send(&TradeUp::AdapterStart(start));
    for cseq in 1..=3 {
        old.send(&TradeUp::Submit { command_sequence: cseq, order: order(&format!("c{cseq}")) });
    }
    assert!(
        wait_until(WAIT, || rig.lane.calls().iter().any(|c| matches!(c, TradeCall::Start { .. }))),
        "the slow start is under way"
    );

    let mut new = raw_trade(&rig);
    new.send(&open_request("tradehub-1", "binance", AccountTier::Demo));
    match new.recv::<Response>() {
        Response::TradeOpened(opened) => {
            assert_eq!(
                opened.received_through_command_sequence, 3,
                "everything the old connection sent was read"
            );
        }
        other => panic!("{other:?}"),
    }
    let adapter = rig.lane.adapter("binance", None).expect("the adapter outlived the connection");
    assert!(
        wait_until(WAIT, || adapter.submitted().len() == 3),
        "and EXECUTED: {:?}",
        adapter.submitted()
    );
}

#[test]
fn a_silent_client_cannot_hold_a_lease_and_the_daemon_heartbeats_meanwhile() {
    let mut config = quick_config();
    config.timings.trade_heartbeat = Duration::from_millis(100);
    // The release deadline is max(read floor, 3 x heartbeat), and the daemon's reader and writer run on their own
    // threads: quick_config's 2 s floor is twenty beats, so the two counted below are written before the release
    // unless the box withholds the writer for most of two seconds. (A 300 ms floor left one beat of slack, and a
    // loaded lane released the lease before the second.)
    let deadline = config.timings.trade_read_floor.max(config.timings.trade_heartbeat * 3);
    let rig = rig_with(TradeLaneScript::new(&["binance"]), config, TradeKit::default());
    let mut ghost = raw_trade(&rig);
    ghost.send(&open_request("ghost", "binance", AccountTier::Demo));
    assert!(matches!(ghost.recv::<Response>(), Response::TradeOpened(_)));
    // The ghost says nothing. The daemon keeps writing a heartbeat at the period it stated...
    let mut beats = 0;
    while beats < 2 {
        match ghost.recv_within::<TradeDown>(Duration::from_secs(2)) {
            Ok(TradeDown::Heartbeat) => beats += 1,
            Ok(other) => panic!("unexpected {other:?}"),
            Err(e) => panic!("no heartbeat: {e}"),
        }
    }
    // ...and releases the lease at max(read floor, 3 x heartbeat): another client now gets it with no
    // takeover.
    assert!(
        wait_until(deadline + WAIT, || {
            let (events, _l) = lane();
            TradeLeaseBuilder::new(rig.gw.trade_link(), account("tradehub-2"), events)
                .with_timings(fast_trade_timings())
                .open()
                .is_ok()
        }),
        "a ghost client held the lease past its deadline"
    );
}

#[test]
fn a_trade_connection_is_exempt_from_the_idle_read_timeout() {
    let mut config = quick_config();
    config.timings.idle_read_timeout = Duration::from_millis(300);
    config.timings.trade_heartbeat = Duration::from_millis(200);
    config.timings.trade_read_floor = Duration::from_secs(5);
    let rig = rig_with(TradeLaneScript::new(&["binance"]), config, TradeKit::default());

    // The control: an rpc connection that says nothing IS reaped at the idle timeout.
    let mut idle_rpc = raw_trade(&rig);
    assert!(idle_rpc.closed_within(Duration::from_secs(3)), "the idle rpc connection survived");

    // The lease says nothing for several idle timeouts and is still there, heartbeating.
    let mut lease = raw_trade(&rig);
    lease.send(&open_request("c1", "binance", AccountTier::Demo));
    assert!(matches!(lease.recv::<Response>(), Response::TradeOpened(_)));
    // Seven heartbeats, counted and not timed: the daemon writes one per 200 ms of silence, so they span four idle
    // timeouts on its own clock, and a lease the timeout reaped reads as a closed socket at once. A count inside a
    // 1.4 s window (and 500 ms per beat) read how soon the box ran the daemon's writer.
    for beats in 0..7 {
        match lease.recv_within::<TradeDown>(Duration::from_secs(5)) {
            Ok(TradeDown::Heartbeat) => {}
            Ok(other) => panic!("unexpected {other:?}"),
            Err(e) => panic!("the lease went quiet or closed after {beats} heartbeats: {e}"),
        }
    }
    lease.send(&TradeUp::Ping);
    loop {
        match lease.recv::<TradeDown>() {
            TradeDown::Pong => break,
            TradeDown::Heartbeat => {}
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn the_daemons_stop_says_goodbye_to_a_lease_and_detaches_its_adapter() {
    let Rig { gw, lane: scripted } = rig();
    let (events, _core) = lane();
    let session = TradeLeaseBuilder::new(gw.trade_link(), account("tradehub-1"), events)
        .with_timings(fast_trade_timings())
        .open()
        .expect("opens");
    assert!(matches!(
        session.start_adapter(start_args()).expect("answered"),
        vike_gatewayhub_client::proto::AdapterReply::Running { .. }
    ));
    let adapter = scripted.adapter("binance", None).expect("the adapter");
    assert!(!adapter.is_detached());
    drop(gw);
    assert!(wait_until(WAIT, || adapter.is_detached()), "the adapter was not detached at the stop");
    assert!(
        wait_until(WAIT, || session.link_state() != TradeLinkState::Up),
        "the client was not told the daemon stopped"
    );
}

#[test]
fn a_clients_final_detach_is_answered_bye_client_closed_and_ends_the_session_not_a_link_flap() {
    let rig = rig();
    let mut raw = raw_trade(&rig);
    raw.send(&open_request("tradehub-1", "binance", AccountTier::Demo));
    assert!(matches!(raw.recv::<Response>(), Response::TradeOpened(_)));
    let mut start = start_args();
    start.rid = 1;
    start.route_key = vike_execution::testing::account_key("binance");
    raw.send(&TradeUp::AdapterStart(start));
    loop {
        match raw.recv::<TradeDown>() {
            TradeDown::AdapterReply { .. } => break,
            TradeDown::Heartbeat => {}
            other => panic!("{other:?}"),
        }
    }
    let adapter = rig.lane.adapter("binance", None).expect("the adapter");

    // Phase one raises nothing on the daemon's adapter: a client that dies between the phases must not
    // leave a half-stopped adapter behind a lease that survives it.
    raw.send(&TradeUp::Detach { phase: vike_gatewayhub_client::proto::DetachPhase::Begin });
    std::thread::sleep(Duration::from_millis(100));
    assert!(!adapter.is_detached());

    raw.send(&TradeUp::Detach { phase: vike_gatewayhub_client::proto::DetachPhase::Final });
    loop {
        match raw.recv::<TradeDown>() {
            TradeDown::Bye(vike_gatewayhub_client::proto::TradeBye::ClientClosed) => break,
            TradeDown::Heartbeat => {}
            other => panic!("{other:?}"),
        }
    }
    assert!(wait_until(WAIT, || adapter.is_detached()), "a final detach tears the adapter down");

    // A new open is a NEW session: a new adapter.
    let (session, _lane) = open(&rig, "tradehub-1");
    session.start_adapter(start_args()).expect("started");
    assert_eq!(rig.lane.starts(), 2);
}

/// **The real client reads an unreadable account store as a daemon ERROR, not a refusal, over the real
/// wire** (review 15, finding 3): `TradeLeaseOpenError::Daemon` is what the link retries on its dial schedule
/// without counting it, `TradeLeaseOpenError::Refused` is what closes a lease after three. Once the store
/// reads, the very same open is accepted.
#[test]
fn the_real_client_retries_an_unreadable_store_and_is_accepted_once_it_reads() {
    let rig = rig_with(
        TradeLaneScript::new(&["binance"]).with_tier(
            "binance",
            None,
            Err(ArmingBlock::AccountNotInStore),
        ),
        quick_config(),
        TradeKit::default(),
    );
    let attempt = |rig: &Rig| {
        let (events, _lane) = lane();
        TradeLeaseBuilder::new(rig.gw.trade_link(), account("tradehub-A"), events)
            .with_timings(fast_trade_timings())
            .open()
    };
    match attempt(&rig) {
        Err(TradeLeaseOpenError::Daemon(text)) => {
            assert!(text.contains("could not be read"), "{text}");
        }
        Err(other) => {
            panic!("an unreadable store must reach the client as a daemon error: {other}")
        }
        Ok(_) => panic!("an account whose store cannot be read must not be admitted"),
    }
    rig.lane.set_tier("binance", None, Ok(AccountTier::Demo));
    assert!(attempt(&rig).is_ok(), "the store reads again: the same open is accepted");
}
