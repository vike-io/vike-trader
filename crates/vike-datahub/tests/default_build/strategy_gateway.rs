//! The strategy lane's CLIENTS against a real gatewayhub server whose lanes are scripted: what the
//! datahub's venue table (`vike_datahub::feeds::venues`) asks the gatewayhub for when the tradehub's
//! strategy wants Hyperliquid's test network, a credentialed venue, or a CEX tick pump.
//!
//! The gatewayhub here is the real `serve` over `FeaturedLane`, a scripted data lane that ALSO
//! advertises the strategy lane's strings (`stream_network`, `gateway_feed_tick`, `cs_venue=`), which the
//! testkit's `DataLaneScript` does not. Its log is the witness: the datahub reads no venue credential,
//! so the only thing to check is WHAT it asks, under which key.

use std::net::TcpListener;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use vike_data::{DataClient, DataClientSink, RecordingSink, SinkCall};
use vike_datahub::feeds::venues::{
    build_client, build_ticks_client, client_label, real_client_table, sharing_for, split_label,
    strategy_venues,
};
use vike_datahub::feeds::{DataClientBrokerHolder, FeedBroker};
use vike_gatewayhub::data::{DataLane, DataLaneHolder, FeedTickSink, FeedTickSubscription};
use vike_gatewayhub::server::accept::serve;
use vike_gatewayhub::server::bind::bind_loopback;
use vike_gatewayhub::server::lanes::ServerLanes;
use vike_gatewayhub::server::limits::ServerConfig;
use vike_gatewayhub::testkit::data::DataLaneScript;
use vike_gatewayhub::testkit::gateway::{fast_timings, keys, read_only_keys};
use vike_gatewayhub::testkit::rest::RestLaneScript;
use vike_gatewayhub_client::client::GatewayLink;
use vike_gatewayhub_client::credentialed_limits::CREDENTIALED_VENUES;
use vike_gatewayhub_client::history::FEED_TICK_VENUES;
use vike_hub_protocol::auth::HubKeys;
use vike_log::poll::wait_for;
use vike_marketdata::Symbol;
use vike_model::Venue;

/// A scripted data lane that advertises what `DataLaneScript` does not: networks, a pump and credentialed
/// venues. Every open it serves is recorded as a line (`open binance`, `open_on hyperliquid testnet`,
/// `credentialed alpaca Write`, `pump binance BTCUSDT.P 0.1`).
#[derive(Clone)]
struct FeaturedLane {
    inner: DataLaneScript,
    networks: Vec<String>,
    pumps: Vec<String>,
    credentialed: Vec<String>,
    seen: Arc<Mutex<Vec<String>>>,
}

impl FeaturedLane {
    fn new(venues: &[&str]) -> Self {
        Self {
            inner: DataLaneScript::new(venues),
            networks: Vec::new(),
            pumps: Vec::new(),
            credentialed: Vec::new(),
            seen: Arc::default(),
        }
    }
    fn with_networks(mut self, venues: &[&str]) -> Self {
        self.networks = venues.iter().map(|v| (*v).to_string()).collect();
        self
    }
    fn with_feed_ticks(mut self, venues: &[&str]) -> Self {
        self.pumps = venues.iter().map(|v| (*v).to_string()).collect();
        self
    }
    fn with_credentialed(mut self, venues: &[&str]) -> Self {
        self.credentialed = venues.iter().map(|v| (*v).to_string()).collect();
        self
    }
    fn seen(&self) -> Vec<String> {
        self.seen.lock().unwrap().clone()
    }
    fn note(&self, line: String) {
        self.seen.lock().unwrap().push(line);
    }
}

type BuiltClient = Result<Box<dyn DataClient + Send>, String>;

impl DataLane for FeaturedLane {
    fn venues(&self) -> Vec<String> {
        self.inner.venues()
    }
    fn open(
        &self,
        venue: Venue,
        holder: &DataLaneHolder,
        sink: Arc<dyn DataClientSink>,
    ) -> BuiltClient {
        self.note(format!("open {venue}"));
        self.inner.open(venue, holder, sink)
    }
    fn network_venues(&self) -> Vec<String> {
        self.networks.clone()
    }
    fn open_on(
        &self,
        venue: Venue,
        network: &str,
        holder: &DataLaneHolder,
        sink: Arc<dyn DataClientSink>,
    ) -> BuiltClient {
        self.note(format!("open_on {venue} {network}"));
        self.inner.open(venue, holder, sink)
    }
    fn feed_tick_venues(&self) -> Vec<String> {
        self.pumps.clone()
    }
    fn open_feed_tick(
        &self,
        venue: &str,
        _holder: &DataLaneHolder,
        symbol: &str,
        _sink: FeedTickSink,
    ) -> Result<FeedTickSubscription, vike_data::DataClientError> {
        self.note(format!("pump {venue} {symbol}"));
        Ok(FeedTickSubscription::new(()))
    }
    fn credentialed_venues(&self) -> Vec<String> {
        self.credentialed.clone()
    }
    fn open_credentialed(
        &self,
        venue: &str,
        holder: &DataLaneHolder,
        sink: Arc<dyn DataClientSink>,
    ) -> BuiltClient {
        self.note(format!("credentialed {venue} {:?}", holder.scope));
        self.inner.open_credentialed(venue, holder, sink)
    }
}

/// The real gatewayhub `serve` over a [`FeaturedLane`], on an ephemeral loopback port.
struct Gateway {
    addr: String,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<std::io::Result<()>>>,
}

impl Gateway {
    fn start(lane: &FeaturedLane) -> Self {
        let listener: TcpListener = bind_loopback("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr").to_string();
        let stop = Arc::new(AtomicBool::new(false));
        let lanes =
            ServerLanes { data: Arc::new(lane.clone()), rest: Arc::new(RestLaneScript::new()) };
        let flag = Arc::clone(&stop);
        let thread = std::thread::Builder::new()
            .name("gw-featured".into())
            .spawn(move || serve(listener, keys(), lanes, ServerConfig::PRODUCTION, flag))
            .expect("spawn");
        Self { addr, stop, thread: Some(thread) }
    }
    fn link_with(&self, keys: HubKeys) -> GatewayLink {
        GatewayLink::new(self.addr.clone(), keys).with_timings(fast_timings())
    }
    fn link(&self) -> GatewayLink {
        self.link_with(keys())
    }
}

impl Drop for Gateway {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn quote_call(venue: &str, ts: i64) -> SinkCall {
    SinkCall::Quote {
        venue: venue.to_string(),
        symbol: "BTC".to_string(),
        quote: vike_marketdata::TickQuote {
            timestamp: ts,
            local_timestamp: 0,
            bid: 1.0,
            ask: 2.0,
            bid_size: 1.0,
            ask_size: 1.0,
            symbol: Default::default(),
        },
    }
}

/// How long a wait in this file allows before `vike_log::poll::wait_for` fails it.
const WAIT_FOR: Duration = Duration::from_secs(5);

// ---- the broker's name for a client --------------------------------------------------------------------

#[test]
fn a_clients_name_carries_its_network_and_splits_back() {
    assert_eq!(client_label("hyperliquid", None), "hyperliquid");
    assert_eq!(client_label("hyperliquid", Some("testnet")), "hyperliquid@testnet");
    assert_eq!(split_label("hyperliquid"), ("hyperliquid", None));
    assert_eq!(split_label("hyperliquid@testnet"), ("hyperliquid", Some("testnet")));
}

// ---- (a) Hyperliquid's test network ------------------------------------------------------------------------

/// **The test network is a stream that NAMES the network**: the gatewayhub is asked to build the venue's
/// client for `testnet` (`open_on`), the main network is the plain open, and each client delivers its own
/// session's frames to its own sink, so the lane routes them apart from the main network's.
#[test]
fn a_test_network_client_asks_the_gatewayhub_for_that_network() {
    let lane = FeaturedLane::new(&["hyperliquid"]).with_networks(&["hyperliquid"]);
    let gateway = Gateway::start(&lane);
    let link = gateway.link();

    let main_sink = Arc::new(RecordingSink::default());
    let test_sink = Arc::new(RecordingSink::default());
    let mut main = build_client("hyperliquid", main_sink.clone(), &link).expect("main client");
    let mut test =
        build_client("hyperliquid@testnet", test_sink.clone(), &link).expect("test client");
    main.subscribe_quotes(Symbol::new("BTC")).expect("main subscribe");
    test.subscribe_quotes(Symbol::new("BTC")).expect("test subscribe");

    let seen = lane.seen();
    assert!(seen.contains(&"open hyperliquid".to_string()), "{seen:?}");
    assert!(
        seen.contains(&"open_on hyperliquid testnet".to_string()),
        "the network must reach the gatewayhub: {seen:?}"
    );
    assert_eq!(seen.len(), 2, "one open per client: {seen:?}");

    // One quote per session, stamped apart (the two clients dial at once, so either may own session 0).
    lane.inner.session(0).emit(&quote_call("hyperliquid", 1));
    lane.inner.session(1).emit(&quote_call("hyperliquid", 2));
    wait_for(WAIT_FOR, "both clients deliver", || {
        !main_sink.quotes().is_empty() && !test_sink.quotes().is_empty()
    });
    // Each client hands its own session's frame to the sink it was built with, keyed by the venue alone:
    // the network is that sink's (the strategy lane hands a test-network client `DataClientSinkStrategyLaneOn`).
    let heard = |sink: &RecordingSink| -> Vec<(String, i64)> {
        sink.quotes().into_iter().map(|(venue, _, q)| (venue, q.timestamp)).collect()
    };
    let (main_heard, test_heard) = (heard(&main_sink), heard(&test_sink));
    assert_eq!((main_heard.len(), test_heard.len()), (1, 1), "{main_heard:?} {test_heard:?}");
    assert_ne!(main_heard[0].1, test_heard[0].1, "no frame crossed: {main_heard:?} {test_heard:?}");
    assert_eq!(
        (main_heard[0].0.as_str(), test_heard[0].0.as_str()),
        ("hyperliquid", "hyperliquid")
    );
}

/// **A gatewayhub that does not advertise `stream_network` is never sent a network**: it would ignore the
/// field and open the MAIN network, so a test-network strategy would trade on mainnet prices. The open
/// fails, naming the string, and no stream is opened.
#[test]
fn a_gatewayhub_without_stream_network_is_never_sent_a_network() {
    let lane = FeaturedLane::new(&["hyperliquid"]);
    let gateway = Gateway::start(&lane);
    let mut test =
        build_client("hyperliquid@testnet", Arc::new(RecordingSink::default()), &gateway.link())
            .expect("the client builds; its reader dials");
    let err = test.subscribe_quotes(Symbol::new("BTC")).expect_err("no stream_network, no stream");
    assert!(err.to_string().contains("stream_network"), "{err}");
    assert!(lane.seen().is_empty(), "nothing was opened: {:?}", lane.seen());
}

/// A network on a venue that takes none is refused at the table, before any socket is asked.
#[test]
fn a_network_on_another_venue_is_refused_by_the_table() {
    let lane = FeaturedLane::new(&["binance"]).with_networks(&["hyperliquid"]);
    let gateway = Gateway::start(&lane);
    let err = match build_client(
        "binance@testnet",
        Arc::new(RecordingSink::default()),
        &gateway.link(),
    ) {
        Ok(_) => panic!("binance takes no network"),
        Err(e) => e,
    };
    assert!(err.contains("takes no network") && err.contains("binance"), "{err}");
    assert!(lane.seen().is_empty());
}

// ---- (b) the credentialed venues ----------------------------------------------------------------------------

/// **The credentialed venues (four mounts' feeds, ibkr's and dukascopy's price streams) are served by the lane** and
/// are the lane's alone: the table builds them, each as a credentialed stream under the CONTROL key
/// (`Scope::Write`), and the datahub names no credential, label or tier anywhere in the ask.
#[test]
fn a_credentialed_venue_is_a_credentialed_stream_under_the_control_key() {
    assert_eq!(
        CREDENTIALED_VENUES,
        ["alpaca", "ctrader", "ig", "oanda", "ibkr", "dukascopy", "fxcm"]
    );
    for v in CREDENTIALED_VENUES {
        assert!(strategy_venues().contains(&v), "{v} is served by the strategy lane");
    }
    let lane = FeaturedLane::new(&["binance"]).with_credentialed(&CREDENTIALED_VENUES);
    let gateway = Gateway::start(&lane);
    let link = gateway.link();
    let mut clients = Vec::new();
    for v in CREDENTIALED_VENUES {
        let mut client = build_client(v, Arc::new(RecordingSink::default()), &link).expect(v);
        client.subscribe_quotes(Symbol::new("EURUSD")).unwrap_or_else(|e| panic!("{v}: {e}"));
        clients.push(client);
    }
    let seen = lane.seen();
    for v in CREDENTIALED_VENUES {
        assert!(seen.contains(&format!("credentialed {v} Write")), "{v}: {seen:?}");
    }
    assert!(seen.iter().all(|l| l.starts_with("credentialed ")), "no keyless open: {seen:?}");
}

/// **The strategy lane and the recorder on fxcm are ONE client and ONE `cs_venue=fxcm` session**, on the real sharing
/// table, the real client table and a real gatewayhub server. The stream that session builds is a holder of the
/// process's one fxcm engine (`crates/bridges/fxcm/src/feed.rs`'s `process_engine`), and the session guard lets one
/// session of the venue stand, so the count of opens is the count of sessions. A frame reaches both holders, one
/// holder's release tells the venue nothing while the other holds the key, and the last one out releases it.
#[test]
fn two_holders_of_fxcm_are_one_client_and_one_credentialed_session() {
    let lane = FeaturedLane::new(&["binance"]).with_credentialed(&CREDENTIALED_VENUES);
    let gateway = Gateway::start(&lane);
    let link = gateway.link();
    let broker = FeedBroker::new(real_client_table(&link), sharing_for);
    let (strategy_sink, rec_sink) =
        (Arc::new(RecordingSink::default()), Arc::new(RecordingSink::default()));
    broker.attach_sink(
        DataClientBrokerHolder::Strategy,
        Arc::clone(&strategy_sink) as Arc<dyn DataClientSink>,
    );
    broker
        .attach_sink(DataClientBrokerHolder::Rec, Arc::clone(&rec_sink) as Arc<dyn DataClientSink>);
    let mut strat = broker.handle(DataClientBrokerHolder::Strategy, "fxcm");
    let mut rec = broker.handle(DataClientBrokerHolder::Rec, "fxcm");

    let strategy_hold =
        strat.subscribe_quotes(Symbol::new("EURUSD")).expect("the strategy lane opens the key");
    let rec_hold = rec.subscribe_quotes(Symbol::new("EURUSD")).expect("the recorder joins it");
    rec.subscribe_quotes(Symbol::new("USDJPY"))
        .expect("the recorder's own key rides the same client");
    assert_eq!(lane.seen(), ["credentialed fxcm Write"], "one session for both holders");
    let sessions = lane.inner.sessions();
    assert_eq!(sessions.len(), 1, "one venue client at the gatewayhub");
    assert_eq!(broker.real_subscriptions(), 2, "one real subscription per key");

    let quote = |symbol: &str| SinkCall::Quote {
        venue: "fxcm".to_string(),
        symbol: symbol.to_string(),
        quote: vike_marketdata::test_support::quote(1, 1.0, 2.0),
    };
    let wait = Duration::from_secs(10);
    sessions[0].emit(&quote("EURUSD"));
    wait_for(wait, "the quote at both holders", || {
        !strategy_sink.quotes().is_empty() && !rec_sink.quotes().is_empty()
    });

    strat.unsubscribe(strategy_hold);
    // A subscribe's ack comes after every frame sent before it, so an unsubscribe would be in the log by then.
    rec.subscribe_quotes(Symbol::new("GBPUSD")).expect("a third key");
    let unsubscribes = || {
        sessions[0]
            .calls()
            .iter()
            .filter(|c| matches!(c, vike_gatewayhub::testkit::data::DataCall::Unsubscribe(_)))
            .count()
    };
    assert_eq!(unsubscribes(), 0, "the recorder still holds the key the strategy lane let go of");
    sessions[0].emit(&quote("EURUSD"));
    wait_for(wait, "the recorder's next quote", || rec_sink.quotes().len() >= 2);
    assert_eq!(strategy_sink.quotes().len(), 1, "the strategy lane takes nothing it let go of");

    rec.unsubscribe(rec_hold);
    wait_for(wait, "the last holder's release at the venue", || unsubscribes() == 1);
    assert_eq!(lane.seen().len(), 1, "and never a second open");
}

/// **A datahub that holds no control key cannot open a credentialed stream**: the client refuses locally,
/// naming the scope, and the gatewayhub is never asked.
#[test]
fn a_credentialed_stream_needs_the_control_key() {
    let lane = FeaturedLane::new(&["binance"]).with_credentialed(&["alpaca"]);
    let gateway = Gateway::start(&lane);
    let mut client = build_client(
        "alpaca",
        Arc::new(RecordingSink::default()),
        &gateway.link_with(read_only_keys()),
    )
    .expect("builds");
    let err = client.subscribe_quotes(Symbol::new("AAPL")).expect_err("a read key cannot");
    assert!(err.to_string().contains("control"), "{err}");
    assert!(lane.seen().is_empty());
}

// ---- (c) the pump requires gateway_feed_tick --------------------------------------------------------------------------

/// **The pump client asks for a pump session**: a gatewayhub that hosts one serves the `Ticks`
/// subscription, the symbol alone (its book's grid is the gatewayhub's own, G4-b).
#[test]
fn a_pump_client_is_served_by_a_gatewayhub_that_hosts_the_pump() {
    let lane = FeaturedLane::new(&["binance"]).with_feed_ticks(&FEED_TICK_VENUES);
    let gateway = Gateway::start(&lane);
    let mut client =
        build_ticks_client("binance", Arc::new(RecordingSink::default()), &gateway.link())
            .unwrap_or_else(|e| panic!("the pump client builds: {e}"));
    client.subscribe_ticks("BTCUSDT.P").expect("the pump subscribes");
    assert!(
        lane.seen().contains(&"pump binance BTCUSDT.P".to_string()),
        "the pump was asked: {:?}",
        lane.seen()
    );
}

/// **A gatewayhub that hosts no pump (`gateway_feed_tick` not advertised) fails the pump client's open by name**,
/// where `StreamOpenerGateway::new` would have opened a plain session whose `Ticks` the daemon then refuses.
#[test]
fn a_pump_client_requires_gateway_pump() {
    let lane = FeaturedLane::new(&["binance"]);
    let gateway = Gateway::start(&lane);
    let client = build_ticks_client("binance", Arc::new(RecordingSink::default()), &gateway.link());
    let Ok(mut client) = client else { return };
    let err = client.subscribe_ticks("BTCUSDT.P").expect_err("no pump hosted");
    assert!(err.to_string().contains("gateway_feed_tick"), "{err}");
    assert!(lane.seen().is_empty(), "no session was opened: {:?}", lane.seen());
}
