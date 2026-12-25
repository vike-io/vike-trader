//! The STRATEGY LANE's additions to the data lane (wave 2, W10), behind the REAL server with the client
//! crate's real opener and the tube's real `DataClientStream` as the peer: the hosted CEX tick pump (the
//! pump twin, R14, over scripted frames), the network a session names, and the credentialed streams.
//!
//! The venue is a double everywhere: the pump is a `TickSender` the test plays frames through (the shape
//! of `spawn_*_market_data`), the network and credentialed builders hand out `fake_lanes`' recording
//! client, so nothing dials. What is under test is the lane, the server and the wire.
//!
//! Needs the `data` feature; the default build compiles this file to nothing.
#![cfg(feature = "data")]

use crate::{fake_lanes, harness};
use vike_gatewayhub::testkit::gateway::{ServedThread, fast_timings};
use vike_gatewayhub::testkit::raw_peer;

use std::collections::BTreeMap;
use std::net::{SocketAddr, TcpListener};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use vike_data::market_data_limits::StreamCeiling;
use vike_data::{DataClient, DataClientSink, RecordingSink, SinkCall};
use vike_execution::{
    BookUpdate as PumpBook, QuoteUpdate, StreamStatusUpdate, TickSender, TradeUpdate,
};
use vike_gatewayhub::data::accounts::AccountSource;
use vike_gatewayhub::data::credentialed::CredentialedStreamLane;
use vike_gatewayhub::data::feed_tick::{
    FeedTickGrids, FeedTickHandle, FeedTickHub, FeedTickSpawner,
};
use vike_gatewayhub::data::venues::DataLaneBridge;
use vike_gatewayhub::data::{DataLane, DataLaneHolder, FeedTickSink, FeedTickSubscription};
use vike_gatewayhub::registry::{RosterLane, owned};
use vike_gatewayhub::server::accept::serve;
use vike_gatewayhub::server::lanes::ServerLanes;
use vike_gatewayhub::server::limits::ServerConfig;
use vike_gatewayhub_client::client::GatewayLink;
use vike_gatewayhub_client::opener::StreamOpenerGateway;
use vike_gatewayhub_client::proto::{Request, Response};
use vike_hub_protocol::auth::Scope;
use vike_market_stream::market::DataClientStream;
use vike_market_stream::wire::{
    StreamDown, StreamSubscriptionErrorKind, StreamUp, SubscriptionOperation,
};
use vike_marketdata::{L2Book, L2BookLevel, L2BookUpdateKind, TickQuote, TickTrade};
use vike_model::{FeedStatus, StreamStatus};
use vike_secrets::account_directory::AccountDirectory;

use fake_lanes::{FakeData, FakeRest};
use raw_peer::Raw;
use vike_log::poll::wait_for;
use vike_marketdata::Symbol;
use vike_model::InstrumentKey;
use vike_model::Venue;

// ---- Fixtures --------------------------------------------------------------------------------------

/// A server on an ephemeral loopback port whose data lane is `lane`.
struct Daemon {
    _served: ServedThread,
    addr: SocketAddr,
}

impl Daemon {
    fn start(lane: Arc<dyn DataLane>) -> Daemon {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("the assigned port");
        let lanes = ServerLanes { data: lane, rest: FakeRest::new(harness::registry_facts()) };
        let served = ServedThread::spawn("test-gwh-strategy-serve", move |stop| {
            serve(listener, harness::test_keys(), lanes, ServerConfig::PRODUCTION, stop)
        });
        Daemon { _served: served, addr }
    }

    /// A link holding both keys.
    fn link(&self) -> GatewayLink {
        GatewayLink::new(self.addr.to_string(), harness::test_keys()).with_timings(fast_timings())
    }

    /// A link holding the Read key only.
    fn read_link(&self) -> GatewayLink {
        GatewayLink::new(self.addr.to_string(), harness::read_only_keys())
            .with_timings(fast_timings())
    }

    fn raw(&self, scope: Scope) -> Raw {
        Raw::open(self.addr, &harness::test_keys(), scope)
    }

    /// The `Welcome.features` a peer is told.
    fn features(&self) -> Vec<String> {
        let mut raw = Raw::connect(self.addr);
        raw.hello().1
    }
}

/// How long a wait in this file allows before `vike_log::poll::wait_for` fails it.
const WAIT_FOR: Duration = Duration::from_secs(10);

/// The kit's quote at `ts` 11: the tests compare what arrives with this same fixture.
fn quote_tick(symbol: &str, x: f64) -> TickQuote {
    vike_gatewayhub::testkit::events::quote(symbol, 11, x)
}

fn trade_tick(symbol: &str, x: f64) -> TickTrade {
    TickTrade {
        timestamp: 13,
        local_timestamp: 14,
        price: x,
        size: 0.75,
        is_buyer_maker: false,
        symbol: symbol.into(),
    }
}

fn book(seq: u64, bids: &[(f64, f64)], asks: &[(f64, f64)]) -> L2Book {
    let mut b = L2Book::new(0.5);
    let bids: Vec<_> = bids.iter().map(|&(p, q)| L2BookLevel::new(p, q)).collect();
    let asks: Vec<_> = asks.iter().map(|&(p, q)| L2BookLevel::new(p, q)).collect();
    b.apply_snapshot(seq, &bids, &asks);
    b
}

// ---- The scripted pump -------------------------------------------------------------------------------

/// What the scripted spawner remembers: every pump started and its stop flag.
#[derive(Default)]
struct Pumps {
    started: Mutex<Vec<Started>>,
}

/// One pump the lane started: its key, the grid its book was started on, the sender the test plays it through and
/// its stop flag.
struct Started {
    venue: String,
    symbol: String,
    grid: Option<f64>,
    ticks: TickSender,
    stop: Arc<AtomicBool>,
}

struct Stop(Arc<AtomicBool>);

impl Stop {
    fn stop(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

impl Pumps {
    fn spawner(self: &Arc<Self>) -> FeedTickSpawner {
        let me = Arc::clone(self);
        Box::new(move |venue, symbol, grid, ticks| {
            let flag = Arc::new(AtomicBool::new(false));
            me.started.lock().unwrap_or_else(PoisonError::into_inner).push(Started {
                venue: venue.into(),
                symbol: symbol.into(),
                grid,
                ticks,
                stop: Arc::clone(&flag),
            });
            Ok(FeedTickHandle::new(Stop(flag), Stop::stop, |_, _| {}))
        })
    }

    fn count(&self) -> usize {
        self.started.lock().unwrap_or_else(PoisonError::into_inner).len()
    }

    fn sender(&self, n: usize) -> TickSender {
        self.started.lock().unwrap_or_else(PoisonError::into_inner)[n].ticks.clone()
    }

    fn stopped(&self, n: usize) -> bool {
        self.started.lock().unwrap_or_else(PoisonError::into_inner)[n].stop.load(Ordering::SeqCst)
    }
}

/// The tick of every symbol's grid cell the scripted pump hub lends (G4-b): no subscriber names it.
const CELL_TICK: f64 = 0.5;

/// The data lane: the recording client where a venue client would be (a session is a venue client AND its
/// pumps; a pump-only session subscribes nothing on the client), the scripted pump hub, lending each symbol a cell of
/// [`CELL_TICK`].
fn pump_lane(pumps: &Arc<Pumps>) -> Arc<DataLaneBridge> {
    let fake = FakeData::new(&["binance", "bybit", "okx", "aster", "polymarket"]);
    let cell = vike_bridge_core::grid_cell::GridCell::new(vike_model::SymbolProperties {
        tick_size: CELL_TICK,
        step_size: 0.001,
        ..Default::default()
    });
    let grids: FeedTickGrids = Arc::new(move |_: vike_model::Venue, _: &str| {
        Ok::<_, vike_data::DataClientError>(cell.clone())
    });
    Arc::new(
        DataLaneBridge::over(Box::new(move |venue: &str, sink: Arc<dyn DataClientSink>| {
            let holder =
                DataLaneHolder { session: 0, peer: None, scope: Scope::Read, key_id: None };
            fake.build(venue, &holder, sink)
        }))
        .with_feed_ticks(FeedTickHub::lending(pumps.spawner(), grids)),
    )
}

fn pump_client(daemon: &Daemon, venue: &str) -> (DataClientStream, Arc<RecordingSink>) {
    let got = Arc::new(RecordingSink::default());
    let opener = StreamOpenerGateway::strategy(daemon.link(), None, false, true);
    let client = DataClientStream::new(opener, venue, got.clone()).expect("a reader");
    (client, got)
}

// ---- The pump twin -------------------------------------------------------------------------------------

/// **The pump over the hop**: what a venue pump pushes onto its tick channel arrives at the strategy
/// lane's client as the sink verb of the same name, in order, under the subscribed symbol: the quote and
/// the trade as the pump built them, the book as an anchor and then a delta, the link words on `"ticks"`. The
/// subscribe names no grid: the pump's book was started on the symbol's grid cell (G4-b).
#[test]
fn a_pump_session_delivers_quote_trade_book_and_link_words_in_order() {
    let pumps = Arc::new(Pumps::default());
    let daemon = Daemon::start(pump_lane(&pumps));
    let (mut client, got) = pump_client(&daemon, "binance");
    client.subscribe_ticks("BTCUSDT").expect("the pump subscription");
    assert_eq!(pumps.count(), 1);
    {
        let started = pumps.started.lock().unwrap();
        assert_eq!(
            (started[0].venue.as_str(), started[0].symbol.as_str(), started[0].grid),
            ("binance", "BTCUSDT", Some(CELL_TICK))
        );
    }

    let ticks = pumps.sender(0);
    // The pump labels its ticks with its own spelling; the wire is keyed by the subscription's.
    ticks
        .quote(QuoteUpdate {
            venue: vike_model::Venue::Binance,
            symbol: "btcusdt".into(),
            quote: quote_tick("btcusdt", 60_000.0),
            lane: vike_execution::TickLaneNo::NONE,
        })
        .expect("send");
    ticks
        .trade(TradeUpdate {
            venue: vike_model::Venue::Binance,
            symbol: "btcusdt".into(),
            trade: trade_tick("btcusdt", 60_000.25),
            lane: vike_execution::TickLaneNo::NONE,
        })
        .expect("send");
    let b1 = Arc::new(book(10, &[(100.0, 1.0), (99.5, 2.0)], &[(100.5, 1.5)]));
    let b2 = Arc::new(book(11, &[(100.0, 4.0), (99.5, 2.0)], &[(100.5, 1.5), (101.0, 3.0)]));
    for b in [&b1, &b2] {
        ticks
            .book(PumpBook {
                venue: vike_model::Venue::Binance,
                symbol: "BTCUSDT".into(),
                book: Arc::clone(b),
                lane: vike_execution::TickLaneNo::NONE,
            })
            .expect("send");
    }
    for status in [FeedStatus::Disconnected, FeedStatus::Live] {
        ticks
            .stream_status(StreamStatusUpdate {
                venue: vike_model::Venue::Binance,
                symbol: "BTCUSDT".into(),
                stream: vike_model::StreamWord::TickLink,
                status,
            })
            .expect("send");
    }
    wait_for(WAIT_FOR, "the seven frames", || got.recorded().len() >= 7);

    let calls = got.recorded();
    // A pump that has just started has no `Disconnected`/`Live` of its own, so its first word is the
    // announcement that it is up (W12b): `Live` on the ticks word, ahead of the data it precedes.
    let SinkCall::StreamStatus {
        stream,
        status: StreamStatus::Live { gap_started_timestamp_ms: None },
        ..
    } = &calls[0]
    else {
        panic!("{:?}", calls[0])
    };
    assert_eq!(stream, "ticks");
    let SinkCall::Quote { venue, symbol, quote } = &calls[1] else { panic!("{:?}", calls[1]) };
    assert_eq!((venue.as_str(), symbol.as_str()), ("binance", "BTCUSDT"));
    assert_eq!(*quote, quote_tick("btcusdt", 60_000.0), "the tick is the pump's, bit for bit");
    let SinkCall::Trade { trade, .. } = &calls[2] else { panic!("{:?}", calls[2]) };
    assert_eq!(*trade, trade_tick("btcusdt", 60_000.25));

    // The book: an anchor, then only what changed, and the client-side fold equals the pump's book.
    let SinkCall::BookUpdate { update: anchor, .. } = &calls[3] else { panic!("{:?}", calls[3]) };
    let SinkCall::BookUpdate { update: delta, .. } = &calls[4] else { panic!("{:?}", calls[4]) };
    assert_eq!((anchor.kind, delta.kind), (L2BookUpdateKind::Snapshot, L2BookUpdateKind::Delta));
    assert_eq!(delta.bids, vec![L2BookLevel::new(100.0, 4.0)]);
    assert_eq!(delta.asks, vec![L2BookLevel::new(101.0, 3.0)]);
    let mut rebuilt = L2Book::new(anchor.tick_size);
    rebuilt.apply_snapshot(anchor.sequence, &anchor.bids, &anchor.asks);
    assert!(rebuilt.apply_delta(delta.sequence, &delta.bids, &delta.asks));
    assert_eq!(rebuilt.top_n(1000), b2.top_n(1000), "the subscriber's book is the pump's");

    // The link words, on the pump's own word, with the instants the lane stamped.
    let SinkCall::StreamStatus {
        stream,
        status: StreamStatus::GapStart { at_timestamp_ms: at_ts_ms },
        ..
    } = &calls[5]
    else {
        panic!("{:?}", calls[5])
    };
    assert_eq!(stream, "ticks");
    let SinkCall::StreamStatus {
        status: StreamStatus::Live { gap_started_timestamp_ms: gap_started_ts_ms },
        ..
    } = &calls[6]
    else {
        panic!("{:?}", calls[6])
    };
    assert_eq!(*gap_started_ts_ms, Some(*at_ts_ms));
    client.shutdown();
}

/// **One venue pump per `(venue, symbol)` across sessions**, and the last one out stops it.
#[test]
fn two_sessions_on_one_key_share_one_pump_and_the_last_to_leave_stops_it() {
    let pumps = Arc::new(Pumps::default());
    let daemon = Daemon::start(pump_lane(&pumps));
    let (mut a, got_a) = pump_client(&daemon, "binance");
    let (mut b, got_b) = pump_client(&daemon, "binance");
    let id_a = a.subscribe_ticks("BTCUSDT").expect("a");
    let id_b = b.subscribe_ticks("BTCUSDT").expect("b");
    assert_eq!(pumps.count(), 1, "two sessions, one venue connection");

    pumps
        .sender(0)
        .quote(QuoteUpdate {
            venue: vike_model::Venue::Binance,
            symbol: "BTCUSDT".into(),
            quote: quote_tick("BTCUSDT", 5.0),
            lane: vike_execution::TickLaneNo::NONE,
        })
        .expect("send");
    wait_for(WAIT_FOR, "both to hear it", || {
        !got_a.recorded().is_empty() && !got_b.recorded().is_empty()
    });

    // Another symbol is another pump.
    let mut c = pump_client(&daemon, "binance").0;
    c.subscribe_ticks("ETHUSDT").expect("c");
    assert_eq!(pumps.count(), 2);

    a.unsubscribe(id_a);
    std::thread::sleep(Duration::from_millis(200));
    assert!(!pumps.stopped(0), "one holder is left");
    b.unsubscribe(id_b);
    wait_for(WAIT_FOR, "the pump to be stopped", || pumps.stopped(0));
    assert!(!pumps.stopped(1), "the other symbol's pump is untouched");
    a.shutdown();
    b.shutdown();
    c.shutdown();
    wait_for(WAIT_FOR, "the session's end to release the last pump", || pumps.stopped(1));
}

/// A session that ends (its socket closes) releases its pump without an `Unsubscribe`.
#[test]
fn a_session_that_closes_releases_its_pump() {
    let pumps = Arc::new(Pumps::default());
    let daemon = Daemon::start(pump_lane(&pumps));
    let (mut client, _got) = pump_client(&daemon, "okx");
    client.subscribe_ticks("BTC-USDT-SWAP").expect("subscribe");
    assert!(!pumps.stopped(0));
    client.shutdown();
    wait_for(WAIT_FOR, "the pump to be released", || pumps.stopped(0));
}

/// The refusals, as a raw peer sees them: a venue with no pump, a symbol the session already pumps, and a lane that
/// hosts none. Each is permanent and names why.
#[test]
fn a_pump_subscription_is_refused_by_venue_and_by_repeat() {
    let pumps = Arc::new(Pumps::default());
    let daemon = Daemon::start(pump_lane(&pumps));

    let mut raw = daemon.raw(Scope::Read);
    raw.open_stream("binance");
    let sub = |sid, symbol: &str| StreamUp::Subscribe {
        sid,
        op: SubscriptionOperation::Ticks { symbol: symbol.into() },
        class: None,
    };
    let refusal = |raw: &mut Raw, sid: u64| -> StreamSubscriptionErrorKind {
        let frames = raw.down_until(|f| matches!(f, StreamDown::SubscribeError { sid: s, .. } | StreamDown::SubscribeOk { sid: s, .. } if *s == sid));
        match frames.last() {
            Some(StreamDown::SubscribeError { err, .. }) => err.clone(),
            other => panic!("expected a refusal, got {other:?}"),
        }
    };
    raw.up(&sub(3, "BTCUSDT"));
    let acked = raw.down_until(|f| {
        matches!(
            f,
            StreamDown::SubscribeOk { sid: 3, .. } | StreamDown::SubscribeError { sid: 3, .. }
        )
    });
    assert!(matches!(acked.last(), Some(StreamDown::SubscribeOk { .. })), "{acked:?}");
    raw.up(&sub(4, "BTCUSDT"));
    match refusal(&mut raw, 4) {
        StreamSubscriptionErrorKind::SymbolRejected(t) => {
            assert!(t.contains("already pumps"), "{t}")
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(pumps.count(), 1);

    // A venue outside the pump roster: polymarket is a stream venue of the lane's fake roster here.
    let fake = FakeData::new(&["binance", "polymarket"]);
    let table = Arc::clone(&fake);
    let lane = DataLaneBridge::over(Box::new(move |venue: &str, sink: Arc<dyn DataClientSink>| {
        let holder = DataLaneHolder { session: 0, peer: None, scope: Scope::Read, key_id: None };
        table.build(venue, &holder, sink)
    }))
    .with_feed_ticks(FeedTickHub::new(pumps.spawner()));
    let daemon = Daemon::start(Arc::new(lane));
    let mut raw = daemon.raw(Scope::Read);
    raw.open_stream("polymarket");
    raw.up(&sub(1, "TOKEN"));
    match refusal(&mut raw, 1) {
        StreamSubscriptionErrorKind::Unsupported(t) => {
            assert!(t.contains("no tick pump for this venue"), "{t}")
        }
        other => panic!("{other:?}"),
    }

    // A lane that hosts no pump at all refuses the op the same way (and advertises no `gateway_feed_tick`).
    let bare = Daemon::start(FakeData::new(&["binance"]));
    assert!(!bare.features().iter().any(|f| f == "gateway_feed_tick"));
    let mut raw = bare.raw(Scope::Read);
    raw.open_stream("binance");
    raw.up(&sub(1, "BTCUSDT"));
    assert!(matches!(refusal(&mut raw, 1), StreamSubscriptionErrorKind::Unsupported(_)));
}

// ---- The advertisement ------------------------------------------------------------------------------

#[test]
fn the_strategy_lane_strings_are_advertised_exactly_when_the_lane_is_mounted() {
    let pumps = Arc::new(Pumps::default());
    let lane = DataLaneBridge::over(Box::new(|v, _s| Err(format!("none for {v}"))))
        .with_feed_ticks(FeedTickHub::new(pumps.spawner()))
        .with_networks(Box::new(|v, n, _s| Err(format!("{v}/{n}"))))
        .with_credentialed(CredentialedStreamLane::over(
            Arc::new(NoAccounts),
            Box::new(|v, _s, _d| Err(format!("none for {v}"))),
        ));
    let features = Daemon::start(Arc::new(lane)).features();
    for want in [
        "gateway_feed_tick",
        "stream_network",
        "cs_venue=alpaca",
        "cs_venue=ctrader",
        "cs_venue=ig",
        "cs_venue=oanda",
    ] {
        assert!(features.iter().any(|f| f == want), "{want} missing from {features:?}");
    }
    let bare = Daemon::start(FakeData::new(&["binance"])).features();
    for absent in ["gateway_feed_tick", "stream_network"] {
        assert!(
            !bare.iter().any(|f| f == absent),
            "{absent} advertised by a lane with none: {bare:?}"
        );
    }
    assert!(!bare.iter().any(|f| f.starts_with("cs_venue=")), "{bare:?}");
}

struct NoAccounts;

impl AccountSource for NoAccounts {
    fn directory(&self, _venue: &str) -> AccountDirectory {
        AccountDirectory::unread()
    }
}

// ---- The network ---------------------------------------------------------------------------------------

/// A lane whose network table records `(venue, network)` and hands out the recording client.
fn network_lane(seen: &Arc<Mutex<Vec<(String, String)>>>) -> (Arc<DataLaneBridge>, Arc<FakeData>) {
    let fake = FakeData::new(&["binance", "hyperliquid"]);
    let plain = Arc::clone(&fake);
    let named = Arc::clone(&fake);
    let record = Arc::clone(seen);
    let lane = DataLaneBridge::over(Box::new(move |venue: &str, sink: Arc<dyn DataClientSink>| {
        let holder = DataLaneHolder { session: 0, peer: None, scope: Scope::Read, key_id: None };
        plain.build(venue, &holder, sink)
    }))
    .with_networks(Box::new(
        move |venue: &str, network: &str, sink: Arc<dyn DataClientSink>| {
            record.lock().unwrap().push((venue.to_string(), network.to_string()));
            let holder =
                DataLaneHolder { session: 0, peer: None, scope: Scope::Read, key_id: None };
            named.build(venue, &holder, sink)
        },
    ));
    (Arc::new(lane), fake)
}

/// **A session's network reaches the lane**: the named one for the venue that takes it, none for a
/// session that names none; and the bytes are the old bytes when no network is named.
#[test]
fn a_session_on_a_named_network_builds_the_client_for_that_network() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (lane, fake) = network_lane(&seen);
    let daemon = Daemon::start(lane);
    let got = Arc::new(RecordingSink::default());
    let opener = StreamOpenerGateway::strategy(daemon.link(), Some("testnet".into()), false, false);
    let mut client = DataClientStream::new(opener, "hyperliquid", got).expect("a reader");
    client.subscribe_quotes(Symbol::new("BTC")).expect("subscribe on the test network");
    assert_eq!(*seen.lock().unwrap(), vec![("hyperliquid".to_string(), "testnet".to_string())]);
    assert_eq!(fake.opened(), 1);
    client.shutdown();

    // No network named: the plain table, the network table is not asked.
    let mut plain = DataClientStream::new(
        StreamOpenerGateway::new(daemon.link()),
        "hyperliquid",
        Arc::new(RecordingSink::default()),
    )
    .expect("a reader");
    plain.subscribe_quotes(Symbol::new("BTC")).expect("subscribe on the default network");
    assert_eq!(seen.lock().unwrap().len(), 1, "no network named, no network asked");
    plain.shutdown();

    // The wire: absent when none (every old peer's bytes), present when named.
    let none =
        serde_json::to_string(&Request::DataOpen { venue: Venue::Binance, network: None }).unwrap();
    assert_eq!(none, r#"{"DataOpen":{"venue":"binance"}}"#);
    let named = serde_json::to_string(&Request::DataOpen {
        venue: Venue::Hyperliquid,
        network: Some("testnet".into()),
    })
    .unwrap();
    assert_eq!(named, r#"{"DataOpen":{"venue":"hyperliquid","network":"testnet"}}"#);
}

/// **A network is never ignored**: a venue that takes none refuses it, an unknown word is the lane's
/// refusal, and a daemon that does not advertise `stream_network` is never sent one.
#[test]
fn a_network_is_refused_where_it_means_nothing_and_never_sent_to_a_daemon_that_ignores_it() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (lane, fake) = network_lane(&seen);
    let daemon = Daemon::start(lane);
    let mut raw = daemon.raw(Scope::Read);
    raw.send(&Request::DataOpen { venue: Venue::Binance, network: Some("testnet".into()) });
    match raw.recv::<Response>() {
        Response::Error(t) => {
            assert!(t.contains("takes no network") && t.contains("testnet"), "{t}")
        }
        other => panic!("{other:?}"),
    }
    assert!(seen.lock().unwrap().is_empty(), "the lane was not asked");
    assert_eq!(fake.opened(), 0, "nothing was opened");

    // The real table refuses an unknown word without dialling anything.
    let real = DataLaneBridge::new(BTreeMap::new());
    let daemon = Daemon::start(Arc::new(real));
    let mut raw = daemon.raw(Scope::Read);
    raw.send(&Request::DataOpen { venue: Venue::Hyperliquid, network: Some("moonnet".into()) });
    match raw.recv::<Response>() {
        Response::Error(t) => {
            assert!(t.contains("unknown network") && t.contains("moonnet"), "{t}")
        }
        other => panic!("{other:?}"),
    }
    // Both real words open a client (network-free construction) and a session that names nothing else.
    for network in ["mainnet", "testnet"] {
        let opener =
            StreamOpenerGateway::strategy(daemon.link(), Some(network.into()), false, false);
        let mut c =
            DataClientStream::new(opener, "hyperliquid", Arc::new(RecordingSink::default()))
                .expect("a reader");
        // No subscription: a session that subscribes to nothing dials nothing; the open itself must work.
        c.begin_shutdown();
        c.shutdown();
    }

    // A daemon without the string: the opener refuses locally and nothing reaches the lane.
    let fake = FakeData::new(&["hyperliquid"]);
    let old = Daemon::start(fake.clone());
    let opener = StreamOpenerGateway::strategy(old.link(), Some("testnet".into()), false, false);
    let mut c = DataClientStream::new(opener, "hyperliquid", Arc::new(RecordingSink::default()))
        .expect("a reader");
    let err = c.subscribe_quotes(Symbol::new("BTC")).expect_err("no stream_network advertised");
    assert!(
        format!("{err:?}").contains("stream_network")
            || format!("{err}").contains("stream_network"),
        "{err:?}"
    );
    assert_eq!(fake.opened(), 0, "the open was never sent");
    c.shutdown();
}

// ---- The credentialed streams ---------------------------------------------------------------------------

/// A credentialed lane whose builder records the venue and hands out the recording client.
fn credentialed_lane(built: &Arc<Mutex<Vec<String>>>) -> (Arc<DataLaneBridge>, Arc<FakeData>) {
    let fake = FakeData::new(&["alpaca", "ctrader", "ig", "oanda", "binance"]);
    let table = Arc::clone(&fake);
    let record = Arc::clone(built);
    let credentialed = CredentialedStreamLane::over(
        Arc::new(NoAccounts),
        Box::new(move |venue, sink, _directory| {
            record.lock().unwrap().push(venue.to_string());
            let holder =
                DataLaneHolder { session: 0, peer: None, scope: Scope::Write, key_id: None };
            table.build(venue, &holder, sink)
        }),
    );
    let plain = Arc::clone(&fake);
    let lane = DataLaneBridge::over(Box::new(move |venue: &str, sink: Arc<dyn DataClientSink>| {
        let holder = DataLaneHolder { session: 0, peer: None, scope: Scope::Read, key_id: None };
        plain.build(venue, &holder, sink)
    }))
    .with_credentialed(credentialed);
    (Arc::new(lane), fake)
}

/// **Credentialed streams are `Scope::Write`'s**: the control key opens one and the lane builds it; the
/// observe key is refused by the daemon (a raw peer, since the client refuses a Read link locally) and by
/// the client before it dials; a keyless venue is not a credentialed one; and no network rides along.
#[test]
fn a_credentialed_stream_is_served_to_the_control_scope_only() {
    let built = Arc::new(Mutex::new(Vec::new()));
    let (lane, _fake) = credentialed_lane(&built);
    let daemon = Daemon::start(lane);

    let opener = StreamOpenerGateway::strategy(daemon.link(), None, true, false);
    let mut client = DataClientStream::new(opener, "alpaca", Arc::new(RecordingSink::default()))
        .expect("a reader");
    client
        .subscribe_quotes(Symbol::new("AAPL"))
        .expect("the control key opens the credentialed stream");
    assert_eq!(*built.lock().unwrap(), vec!["alpaca".to_string()]);
    client.shutdown();

    // The daemon's own enforcement, seen by a raw Read peer.
    let mut raw = daemon.raw(Scope::Read);
    raw.send(&Request::DataOpen { venue: Venue::Oanda, network: None });
    match raw.recv::<Response>() {
        Response::Error(t) => assert!(t.contains("control-scope") && t.contains("oanda"), "{t}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(built.lock().unwrap().len(), 1, "the refused open built nothing");

    // A network on a credentialed venue is refused too.
    let mut raw = daemon.raw(Scope::Write);
    raw.send(&Request::DataOpen { venue: Venue::Ig, network: Some("testnet".into()) });
    match raw.recv::<Response>() {
        Response::Error(t) => assert!(t.contains("takes no network"), "{t}"),
        other => panic!("{other:?}"),
    }

    // The client refuses a Read link before dialling.
    let opener = StreamOpenerGateway::strategy(daemon.read_link(), None, true, false);
    let mut c = DataClientStream::new(opener, "alpaca", Arc::new(RecordingSink::default()))
        .expect("a reader");
    assert!(
        c.subscribe_quotes(Symbol::new("AAPL")).is_err(),
        "a Read link cannot open a credentialed stream"
    );
    c.shutdown();

    // A keyless venue asked for as credentialed is not in `cs_venue=`.
    let opener = StreamOpenerGateway::strategy(daemon.link(), None, true, false);
    let mut c = DataClientStream::new(opener, "binance", Arc::new(RecordingSink::default()))
        .expect("a reader");
    let err = c.subscribe_quotes(Symbol::new("BTCUSDT")).expect_err("binance is not credentialed");
    assert!(format!("{err:?}").contains("cs_venue=binance"), "{err:?}");
    c.shutdown();
    assert_eq!(built.lock().unwrap().len(), 1);
}

/// The lane's refusal text reaches the peer unchanged (the tradehub maps it onto its startup refusal).
#[test]
fn a_credentialed_refusal_reaches_the_peer_in_the_lanes_words() {
    let lane = DataLaneBridge::over(Box::new(|v, _s| Err(format!("none for {v}")))).with_credentialed(
        CredentialedStreamLane::over(
            Arc::new(NoAccounts),
            Box::new(|venue, _s, _d| {
                Err(format!("{venue}'s market data is CREDENTIALED: give the DEFAULT {venue} account its fields"))
            }),
        ),
    );
    let daemon = Daemon::start(Arc::new(lane));
    let mut raw = daemon.raw(Scope::Write);
    raw.send(&Request::DataOpen { venue: Venue::Oanda, network: None });
    match raw.recv::<Response>() {
        Response::Error(t) => {
            assert!(t.contains("CREDENTIALED") && t.contains("DEFAULT oanda"), "{t}")
        }
        other => panic!("{other:?}"),
    }
    // The connection stays positional after a refused open.
    raw.send(&Request::Ping);
    assert!(matches!(raw.recv::<Response>(), Response::Pong));
    // Seven: the six below, then the any-symbol price stream of the venue that polls a reconcile session
    // (`registry/mod.rs`'s `ROSTERS` is the table; this file may not spell all fourteen roster venues, or
    // `new_venue_gate` reads it as a per-venue table).
    let roster = owned(RosterLane::CredentialedStream);
    assert_eq!(roster[..6], ["alpaca", "ctrader", "ig", "oanda", "ibkr", "dukascopy"]);
    assert_eq!(roster.len(), 7, "{roster:?}");
}

// ---- The session guard of a guarded credentialed venue (decision 0193) --------------------------------------

/// OANDA guarded by three streams and a short spacing; no other venue has a row.
fn guard_rows(venue: &str) -> Option<StreamCeiling> {
    (venue == "oanda")
        .then_some(StreamCeiling { max_streams: 3, min_open_spacing: Duration::from_millis(40) })
}

/// OANDA with room for a burst of sixteen streams and a spacing too small to matter; no other venue has a row.
fn burst_rows(venue: &str) -> Option<StreamCeiling> {
    (venue == "oanda")
        .then_some(StreamCeiling { max_streams: 16, min_open_spacing: Duration::from_millis(5) })
}

/// A credentialed lane over the recording double, guarded by [`guard_rows`].
fn guarded_lane() -> (Arc<DataLaneBridge>, Arc<FakeData>) {
    guarded_lane_over(guard_rows)
}

/// A credentialed lane over the recording double, guarded by `rows`.
fn guarded_lane_over(
    rows: fn(&str) -> Option<StreamCeiling>,
) -> (Arc<DataLaneBridge>, Arc<FakeData>) {
    let fake = FakeData::new(&["alpaca", "ctrader", "ig", "oanda", "binance"]);
    let table = Arc::clone(&fake);
    let credentialed = CredentialedStreamLane::over(
        Arc::new(NoAccounts),
        Box::new(move |venue, sink, _directory| {
            let holder =
                DataLaneHolder { session: 0, peer: None, scope: Scope::Write, key_id: None };
            table.build(venue, &holder, sink)
        }),
    )
    .with_limits(rows);
    let plain = Arc::clone(&fake);
    let lane = DataLaneBridge::over(Box::new(move |venue: &str, sink: Arc<dyn DataClientSink>| {
        let holder = DataLaneHolder { session: 0, peer: None, scope: Scope::Read, key_id: None };
        plain.build(venue, &holder, sink)
    }))
    .with_credentialed(credentialed);
    (Arc::new(lane), fake)
}

/// **A second `cs_venue=oanda` session replaces the first over the real wire** (acceptance A8): the
/// first session's subscriber is told a gap on every key it held, its later subscribes are refused in
/// words naming the newer session, and the newer session streams.
#[test]
fn a_second_session_of_a_guarded_venue_replaces_the_first_over_the_wire() {
    let (lane, _fake) = guarded_lane();
    let daemon = Daemon::start(lane);
    let open = |sink: &Arc<RecordingSink>| {
        let opener = StreamOpenerGateway::strategy(daemon.link(), None, true, false);
        DataClientStream::new(opener, "oanda", Arc::clone(sink) as Arc<dyn DataClientSink>)
            .expect("a reader")
    };
    let (older_sink, newer_sink) = (Arc::new(RecordingSink::default()), Arc::default());
    let mut older = open(&older_sink);
    older.subscribe_quotes(Symbol::new("EURUSD")).expect("the first session streams");
    let mut newer = open(&newer_sink);
    newer.subscribe_quotes(Symbol::new("GBPUSD")).expect("the second session opens");

    wait_for(WAIT_FOR, "the replaced session's gap", || {
        older_sink.recorded().iter().any(|c| {
            matches!(c, SinkCall::StreamStatus { symbol, stream, status: StreamStatus::GapStart { .. }, .. }
                if symbol == "EURUSD" && stream == "quotes")
        })
    });
    let refused = older
        .subscribe_quotes(Symbol::new("AUDUSD"))
        .expect_err("a replaced session opens nothing");
    assert!(format!("{refused:?}").contains("replaced by session"), "{refused:?}");
    newer.subscribe_quotes(Symbol::new("NZDUSD")).expect("the newer session keeps streaming");
    older.shutdown();
    newer.shutdown();
}

/// **The ceiling over the wire** (acceptance A5, the gatewayhub's half): the stream past the row's
/// number is refused naming it, as a CAP (the class the tradehub does not restart on, carried typed to a client
/// that reads the refusal frame); a venue with no row is not capped at all.
#[test]
fn a_guarded_venue_refuses_the_stream_past_its_ceiling_as_a_cap() {
    let (lane, _fake) = guarded_lane();
    let daemon = Daemon::start(lane);
    let opener = StreamOpenerGateway::strategy(daemon.link(), None, true, false);
    let mut oanda = DataClientStream::new(opener, "oanda", Arc::new(RecordingSink::default()))
        .expect("a reader");
    for symbol in ["A", "B", "C"] {
        oanda.subscribe_quotes(Symbol::new(symbol)).expect("inside the ceiling");
    }
    let refused = oanda.subscribe_quotes(Symbol::new("D")).expect_err("past the ceiling");
    let vike_data::DataClientError::Cap(text) = refused else { panic!("a cap: {refused:?}") };
    assert!(text.text().contains("(3)"), "{text}");
    oanda.shutdown();

    let opener = StreamOpenerGateway::strategy(daemon.link(), None, true, false);
    let mut alpaca = DataClientStream::new(opener, "alpaca", Arc::new(RecordingSink::default()))
        .expect("a reader");
    for k in 0..6 {
        alpaca
            .subscribe_quotes(Symbol::new(&format!("S{k}")))
            .expect("a venue with no row has no ceiling");
    }
    alpaca.shutdown();
}

/// **A burst of `Unsubscribe`s does not hold up the next `Sub` over the real wire** (review of wave A, finding 2): a
/// datahub whose recorder lets eight OANDA keys go together asks for a ninth a moment later, while each stream's
/// join takes a while (a heartbeat or so; 0.6 s here, so that ONE stray join fits the harness's two-second reply
/// deadline and eight do not). The session's reader handles one frame at a time and used to join each stream in
/// turn, so the `Sub` outwaited the datahub's reply (ten seconds in production, twenty of joins at the real
/// heartbeat) and a start with a live OANDA account failed. The ack must come inside the reply timeout.
#[test]
fn eight_slow_unsubs_do_not_hold_up_the_next_sub_over_the_wire() {
    let (lane, fake) = guarded_lane_over(burst_rows);
    let daemon = Daemon::start(lane);
    let opener = StreamOpenerGateway::strategy(daemon.link(), None, true, false);
    let mut oanda = DataClientStream::new(opener, "oanda", Arc::new(RecordingSink::default()))
        .expect("a reader");
    let ids: Vec<_> = (0..8)
        .map(|k| oanda.subscribe_quotes(Symbol::new(&format!("S{k}"))).expect("inside the ceiling"))
        .collect();
    // The harness gives a `Sub` `fast_timings().stream.sub_reply` (2 s) to be acked, so one join must fit it (the reaper may
    // meet the `Sub` with one join in progress, by design: the guard's rule 4) while eight (4.8 s) do not.
    let reply = fast_timings().stream.sub_reply;
    let join = Duration::from_millis(600);
    assert!(join < reply && join * 8 > reply, "one join fits the reply deadline, eight do not");
    fake.session(0).set_join_delay(join);
    for id in ids {
        oanda.unsubscribe(id);
    }

    let asked = Instant::now();
    oanda.subscribe_quotes(Symbol::new("NEW")).expect("the next Sub is answered");
    let waited = asked.elapsed();
    assert!(
        waited < reply,
        "the Sub queued behind the joins (eight of them take 4.8 s): {waited:?}"
    );
    oanda.shutdown();
}

// ---- An Unsub releases the pump BEFORE the key ----------------------------------------------------------

/// A lane whose pump lease, when it is dropped, lets one more frame of the symbol reach the session's
/// sink: the frame a real pump has in flight while its subscriber leaves. Everything else is `FakeData`.
struct InFlightOnLeave(Arc<FakeData>);

struct EmitOnDrop(Arc<dyn DataClientSink>, String);

impl Drop for EmitOnDrop {
    fn drop(&mut self) {
        self.0.quote(InstrumentKey::new(Venue::Binance, &self.1), quote_tick(&self.1, 1.0));
    }
}

impl DataLane for InFlightOnLeave {
    fn venues(&self) -> Vec<String> {
        self.0.venues()
    }

    fn open(
        &self,
        venue: Venue,
        holder: &DataLaneHolder,
        sink: Arc<dyn DataClientSink>,
    ) -> Result<Box<dyn DataClient + Send>, String> {
        self.0.open(venue, holder, sink)
    }

    fn feed_tick_venues(&self) -> Vec<String> {
        vec!["binance".to_string()]
    }

    fn open_feed_tick(
        &self,
        _venue: &str,
        _holder: &DataLaneHolder,
        symbol: &str,
        sink: FeedTickSink,
    ) -> Result<FeedTickSubscription, vike_data::DataClientError> {
        Ok(FeedTickSubscription::new(EmitOnDrop(sink.sink, symbol.to_string())))
    }
}

/// **An `Unsubscribe` drops the pump lease BEFORE it gives the key back** (review finding 7): a frame the pump had
/// in flight when its subscriber left would otherwise find the symbol UNBOUND and bind an unsolicited key
/// for it, announced by a stray `Key` frame the subscriber never asked for (and one of the session's
/// unsolicited slots burned for good).
#[test]
fn an_unsubscribe_leaves_no_stray_key_for_a_frame_the_pump_had_in_flight() {
    let daemon = Daemon::start(Arc::new(InFlightOnLeave(FakeData::new(&["binance"]))));
    let mut raw = daemon.raw(Scope::Read);
    raw.open_stream("binance");
    raw.up(&StreamUp::Subscribe {
        sid: 1,
        op: SubscriptionOperation::Ticks { symbol: "BTCUSDT".into() },
        class: None,
    });
    let acked = raw.down_until(|f| matches!(f, StreamDown::SubscribeOk { sid: 1, .. }));
    assert!(matches!(acked.last(), Some(StreamDown::SubscribeOk { .. })), "{acked:?}");

    raw.up(&StreamUp::Unsubscribe { sid: 1 });
    // Two heartbeat round trips bracket everything the Unsub could have queued.
    let mut seen = Vec::new();
    for _ in 0..2 {
        raw.up(&StreamUp::Ping);
        loop {
            let frame = raw.down();
            if matches!(frame, StreamDown::Heartbeat) {
                break;
            }
            seen.push(frame);
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    assert!(
        !seen.iter().any(|f| matches!(f, StreamDown::Key { .. })),
        "the in-flight frame of an unsubscribed symbol bound a stray key: {seen:?}"
    );
}
