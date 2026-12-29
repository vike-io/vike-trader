#![cfg(feature = "data")]
//! The edge cases an independent review of the session code turned up, each held by a test that fails
//! on the defect it names: re-entrancy from a sink callback, a late ack, a stalled dial, an over-long
//! argument, a panicking sink, a volunteered `Bye(ClientClosed)`, the lookup bound, an over-long
//! request and a feed stopped mid-dial.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use vike_catalog::{CatalogMode, CatalogProvider, CatalogSearchFilter};
use vike_data::{DataClient, DataClientError, DataClientSink, RecordingSink};
use vike_gatewayhub_client::catalog::CatalogProviderGateway;
use vike_gatewayhub_client::client::GatewayTimings;
use vike_gatewayhub_client::credential::credential_presence;
use vike_gatewayhub_client::opener::StreamOpenerGateway;
use vike_gatewayhub_client::options::FeedOptionsGateway;
use vike_gatewayhub_client::proto::{Request, Response};
use vike_market_stream::market::DataClientStream;
use vike_market_stream::wire::{StreamByeReason, StreamDown, StreamUp};
use vike_marketdata::test_support::bar_interval;
use vike_marketdata::{Bar, L2Book, Symbol, TickQuote, TickTrade};
use vike_model::{AssetClass, CredentialPresence, SeriesKey, StreamStatus, StreamWord};

use vike_gatewayhub_client::test_support::fake_peer;

use fake_peer::{FakePeer, PeerConfig, Step, SubAnswer, bound_timings, fast_timings, link_to};
use vike_log::poll::wait_until;
use vike_model::InstrumentKey;

const WAIT: Duration = Duration::from_secs(8);

fn quote(ts: i64) -> TickQuote {
    TickQuote { local_timestamp: ts, ..vike_marketdata::test_support::quote(ts, 1.0, 2.0) }
}

/// A sink that holds the client and calls back into it from the READER thread, which is what a
/// consumer that reacts to a status by subscribing or closing would do.
struct ReentrantSink {
    client: Mutex<Option<DataClientStream>>,
    outcome: Mutex<Option<(String, Duration)>>,
}

impl DataClientSink for ReentrantSink {
    fn seed_bars(&self, _: SeriesKey, _: Vec<Bar>) {}
    fn close_bar(&self, _: SeriesKey, _: Bar) {}
    fn forming_bar(&self, _: SeriesKey, _: Bar) {}
    fn mark_tick(&self, _: InstrumentKey, _: f64, _: i64) {}
    fn quote(&self, _: InstrumentKey, _: TickQuote) {
        let started = Instant::now();
        let mut guard = self.client.lock().unwrap();
        let client = guard.as_mut().expect("the test stored the client");
        let refusal = match client.subscribe_trades(Symbol::new("Y")) {
            Err(DataClientError::Subscribe(text)) => text.text().to_owned(),
            other => format!("UNEXPECTED {other:?}"),
        };
        client.shutdown(); // from the reader thread: must neither wait for itself nor join itself
        *self.outcome.lock().unwrap() = Some((refusal, started.elapsed()));
    }
    fn trade(&self, _: InstrumentKey, _: TickTrade) {}
    fn book(&self, _: InstrumentKey, _: Arc<L2Book>) {}
}

#[test]
fn a_subscribe_or_shutdown_from_inside_a_sink_callback_cannot_deadlock_on_itself() {
    let peer = FakePeer::start(PeerConfig::new());
    let sink = Arc::new(ReentrantSink { client: Mutex::new(None), outcome: Mutex::new(None) });
    let dyn_sink: Arc<dyn DataClientSink> = sink.clone();
    let mut client =
        DataClientStream::new(StreamOpenerGateway::new(peer.link()), "binance", dyn_sink).unwrap();
    client.subscribe_quotes(Symbol::new("X")).unwrap();
    *sink.client.lock().unwrap() = Some(client);
    let s = peer.wait_stream(0, WAIT);
    s.send(&StreamDown::Quote { k: s.key_of("X").unwrap(), sequence: 1, quote: quote(1) });

    assert!(
        wait_until(WAIT, || sink.outcome.lock().unwrap().is_some()),
        "the callback never returned: it deadlocked on its own reader thread"
    );
    let (refusal, took) = sink.outcome.lock().unwrap().clone().unwrap();
    assert!(refusal.contains("sink callback"), "{refusal}");
    assert!(took < Duration::from_secs(2), "neither call waited on itself: {took:?}");
    // The reader winds down once the callback returned; the test thread then drops the client.
    let client = sink.client.lock().unwrap().take().unwrap();
    drop(client);
}

/// A late ack for a subscription the client no longer holds (here: abandoned after a timeout) is
/// answered with an `Unsubscribe`, so the daemon does not stream into a key nobody reads.
#[test]
fn a_late_ack_for_an_abandoned_subscription_is_unsubscribed_again() {
    let peer = FakePeer::start(PeerConfig::new().with_sub(|_, _| SubAnswer::Silent));
    let mut timings: GatewayTimings = fast_timings();
    timings.stream.sub_reply = Duration::from_millis(300);
    let sink: Arc<dyn DataClientSink> = Arc::new(RecordingSink::default());
    let mut c = DataClientStream::new(
        StreamOpenerGateway::new(peer.link().with_timings(timings)),
        "binance",
        sink,
    )
    .unwrap();
    // The first subscribe waits for the dial only `sub_reply` long: on a loaded box the dial outlasts it and no
    // subscription is ever sent.
    assert!(wait_until(WAIT, || c.is_up()), "the session opens");
    assert!(c.subscribe_quotes(Symbol::new("X")).is_err());
    let s = peer.wait_stream(0, WAIT);
    s.send(&StreamDown::SubscribeOk { sid: 1, k: 7 }); // the ack arrives after the client gave up
    assert!(
        wait_until(WAIT, || {
            peer.ups().iter().filter(|u| **u == StreamUp::Unsubscribe { sid: 1 }).count() >= 2
        }),
        "the tombstone and then the answer to the late ack: {:?}",
        peer.ups()
    );
}

/// The wait for a dial in flight is ONE deadline, not one per call: a daemon that accepted and never
/// answers costs the broker's mutex the first-connect wait once.
#[test]
fn a_stalled_first_dial_costs_the_brokers_mutex_one_wait_not_one_per_call() {
    let quiet = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = quiet.local_addr().unwrap().to_string();
    let sink: Arc<dyn DataClientSink> = Arc::new(RecordingSink::default());
    let link = link_to(&addr).with_timings(bound_timings());
    let mut c = DataClientStream::new(StreamOpenerGateway::new(link), "binance", sink).unwrap();

    let first = Instant::now();
    assert!(c.subscribe_quotes(Symbol::new("X")).is_err());
    assert!(first.elapsed() < Duration::from_secs(2), "{:?}", first.elapsed());
    let again = Instant::now();
    assert!(c.subscribe_trades(Symbol::new("X")).is_err());
    assert!(
        again.elapsed() < Duration::from_millis(200),
        "the dial's one wait is spent: {:?}",
        again.elapsed()
    );
    c.shutdown();
    drop(quiet);
}

#[test]
fn an_over_long_argument_is_refused_without_costing_the_session() {
    let peer = FakePeer::start(PeerConfig::new());
    let sink: Arc<dyn DataClientSink> = Arc::new(RecordingSink::default());
    let mut c =
        DataClientStream::new(StreamOpenerGateway::new(peer.link()), "binance", sink).unwrap();
    c.subscribe_quotes(Symbol::new("X")).unwrap();
    // A typed interval cannot be over-long, so the bar verb's over-long word is its symbol.
    let long = Symbol::new(&"X".repeat(5_000));
    let Err(DataClientError::Subscribe(text)) = c.subscribe_bars(long, bar_interval("1m")) else {
        panic!()
    };
    assert!(text.text().contains("framing guard"), "{text}");
    assert!(c.is_up(), "one bad call is not a lost session");
    c.subscribe_trades(Symbol::new("Y")).expect("the session still serves");
    assert_eq!(
        peer.ups().iter().filter(|u| matches!(u, StreamUp::Subscribe { .. })).count(),
        2,
        "the refused call sent nothing"
    );
}

/// **The client's guard is the reader's cap** (`vike_marketdata::Symbol::MAX_READ_LEN`): a symbol one byte past it is
/// refused before a frame is sent, because every row of its stream would name a symbol the reader refuses. The guard
/// was 1024 bytes, so a 257-byte subscribe went out.
#[test]
fn a_symbol_past_the_readers_cap_is_refused_at_the_guard() {
    let cap = vike_marketdata::Symbol::MAX_READ_LEN;
    let peer = FakePeer::start(PeerConfig::new());
    let sink: Arc<dyn DataClientSink> = Arc::new(RecordingSink::default());
    let mut c =
        DataClientStream::new(StreamOpenerGateway::new(peer.link()), "binance", sink).unwrap();
    let Err(DataClientError::Subscribe(text)) =
        c.subscribe_quotes(Symbol::new(&"s".repeat(cap + 1)))
    else {
        panic!("a {}-byte symbol must be refused", cap + 1)
    };
    assert!(text.text().contains(&format!("{cap}-byte framing guard")), "{text}");
    c.subscribe_quotes(Symbol::new(&"s".repeat(cap))).expect("a symbol at the cap is framed");
    assert_eq!(
        peer.ups().iter().filter(|u| matches!(u, StreamUp::Subscribe { .. })).count(),
        1,
        "the refused call sent nothing"
    );
}

/// A consumer bug: the sink panics on the QUOTES of one symbol (`bad`) and records everything else.
/// The in-process feeds died one thread per subscription, so a panic cost one `(symbol, lane)`.
struct PanicOnQuotesOf {
    bad: &'static str,
    attempts: std::sync::atomic::AtomicUsize,
    inner: RecordingSink,
}

impl PanicOnQuotesOf {
    fn new(bad: &'static str) -> Arc<Self> {
        Arc::new(Self {
            bad,
            attempts: std::sync::atomic::AtomicUsize::new(0),
            inner: RecordingSink::default(),
        })
    }
}

impl DataClientSink for PanicOnQuotesOf {
    fn seed_bars(&self, k: SeriesKey, b: Vec<Bar>) {
        self.inner.seed_bars(k, b);
    }
    fn close_bar(&self, k: SeriesKey, b: Bar) {
        self.inner.close_bar(k, b);
    }
    fn forming_bar(&self, k: SeriesKey, b: Bar) {
        self.inner.forming_bar(k, b);
    }
    fn mark_tick(&self, key: InstrumentKey, p: f64, t: i64) {
        self.inner.mark_tick(key, p, t);
    }
    fn quote(&self, key: InstrumentKey, q: TickQuote) {
        let s = key.symbol.as_str();
        if s == self.bad {
            self.attempts.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            panic!("a consumer bug, on purpose (session_edge_cases)");
        }
        self.inner.quote(key, q);
    }
    fn trade(&self, key: InstrumentKey, t: TickTrade) {
        self.inner.trade(key, t);
    }
    fn book(&self, key: InstrumentKey, b: Arc<L2Book>) {
        self.inner.book(key, b);
    }
    fn stream_status(&self, v: &str, s: &str, stream: StreamWord, status: StreamStatus) {
        self.inner.stream_status(v, s, stream, status);
    }
}

fn trade(ts: i64) -> TickTrade {
    TickTrade { local_timestamp: ts, ..vike_marketdata::test_support::trade(ts, 1.5, 1.0, false) }
}

/// **A panic in the sink ends ONE subscription, never the venue's session** (in-process it killed one
/// feed thread). The panicking `(symbol, lane)` is disclosed down with a `GapStart` stamped where its
/// last frame left off (so a consumer's status shows it down, not `Live` forever), the daemon is told to
/// stop it, and its late frames are dropped without running the sink again; the symbol's OTHER lane,
/// another symbol, a fresh subscription and the link itself all carry on.
#[test]
fn a_panic_in_the_sink_ends_that_one_subscription_and_the_session_serves_the_rest() {
    let peer = FakePeer::start(PeerConfig::new());
    let sink = PanicOnQuotesOf::new("X");
    let dyn_sink: Arc<dyn DataClientSink> = sink.clone();
    let mut c =
        DataClientStream::new(StreamOpenerGateway::new(peer.link()), "binance", dyn_sink).unwrap();
    c.subscribe_quotes(Symbol::new("X")).unwrap(); // sid 1: the lane whose callback panics
    c.subscribe_trades(Symbol::new("X")).unwrap(); // sid 2: the same key, another lane
    c.subscribe_quotes(Symbol::new("Y")).unwrap(); // sid 3: another key
    let s = peer.wait_stream(0, WAIT);
    let (kx, ky) = (s.key_of("X").unwrap(), s.key_of("Y").unwrap());

    s.send(&StreamDown::Quote { k: kx, sequence: 1, quote: quote(10) }); // panics in the sink
    let gap_statuses = || -> Vec<(String, String, StreamStatus)> {
        sink.inner
            .recorded()
            .into_iter()
            .filter_map(|call| match call {
                vike_data::SinkCall::StreamStatus { symbol, stream, status, .. } => {
                    Some((symbol, stream, status))
                }
                _ => None,
            })
            .collect()
    };
    assert!(
        wait_until(WAIT, || !gap_statuses().is_empty()),
        "the dead subscription was never disclosed: {:?}",
        sink.inner.recorded()
    );
    assert_eq!(
        gap_statuses(),
        [("X".to_string(), "quotes".to_string(), StreamStatus::GapStart { at_timestamp_ms: 10 })],
        "one GapStart for the lane that died, at its last frame's stamp, and no Live"
    );

    // The session was never lost: the same connection, still up, and nothing replayed.
    assert!(c.is_up(), "a sink panic must not end the session");
    assert_eq!(peer.connections(), 1, "no reconnect");

    // The other lane of the SAME key, and another key, keep receiving.
    s.send(&StreamDown::Trade { k: kx, sequence: 1, trade: trade(11) });
    s.send(&StreamDown::Quote { k: ky, sequence: 1, quote: quote(12) });
    // A late frame of the dead lane is dropped without running the sink again.
    s.send(&StreamDown::Quote { k: kx, sequence: 2, quote: quote(13) });
    s.send(&StreamDown::Quote { k: ky, sequence: 2, quote: quote(14) });
    let delivered = || {
        let calls = sink.inner.recorded();
        let y_quote_14 = calls.iter().any(|c| {
            matches!(c, vike_data::SinkCall::Quote { symbol, quote, .. }
                if symbol == "Y" && quote.timestamp == 14)
        });
        let x_trade = calls
            .iter()
            .any(|c| matches!(c, vike_data::SinkCall::Trade { symbol, .. } if symbol == "X"));
        y_quote_14 && x_trade
    };
    assert!(
        wait_until(WAIT, delivered),
        "the rest of the session stopped delivering: {:?}",
        sink.inner.recorded()
    );
    assert_eq!(
        sink.attempts.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "the dead lane's late frame ran the sink again"
    );

    // The daemon was told to stop streaming the dead subscription - and only that one.
    assert!(
        wait_until(WAIT, || peer.ups().contains(&StreamUp::Unsubscribe { sid: 1 })),
        "{:?}",
        peer.ups()
    );
    assert!(!peer.ups().contains(&StreamUp::Unsubscribe { sid: 2 }));
    assert!(!peer.ups().contains(&StreamUp::Unsubscribe { sid: 3 }));

    // Later calls are served at once (the old behaviour: "shut down (or its reader thread ended)").
    let started = Instant::now();
    c.subscribe_trades(Symbol::new("Z")).expect("the session still serves new subscriptions");
    assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
    assert_eq!(c.held(), 3, "X trades, Y quotes and Z trades; X quotes is forgotten");
    c.shutdown();
}

/// Only OUR `Close` earns `Bye(ClientClosed)`. One the daemon volunteers is a loss like any other —
/// not a permanent stop with no disclosure.
#[test]
fn an_unprompted_client_closed_is_a_loss_and_the_session_is_rebuilt() {
    let peer = FakePeer::start(PeerConfig::new());
    let sink = Arc::new(RecordingSink::default());
    let dyn_sink: Arc<dyn DataClientSink> = sink.clone();
    let mut c =
        DataClientStream::new(StreamOpenerGateway::new(peer.link()), "binance", dyn_sink).unwrap();
    c.subscribe_quotes(Symbol::new("A")).unwrap();
    peer.wait_stream(0, WAIT).bye(StreamByeReason::ClientClosed);

    let statuses = || -> Vec<StreamStatus> {
        sink.recorded()
            .into_iter()
            .filter_map(|c| match c {
                vike_data::SinkCall::StreamStatus { status, .. } => Some(status),
                _ => None,
            })
            .collect()
    };
    assert!(wait_until(WAIT, || statuses().len() >= 2), "{:?}", statuses());
    let st = statuses();
    assert!(matches!(st[0], StreamStatus::GapStart { .. }), "{st:?}");
    assert!(matches!(st[1], StreamStatus::Live { gap_started_timestamp_ms: Some(_) }), "{st:?}");
    peer.wait_stream(1, WAIT);
    assert!(wait_until(WAIT, || c.is_up()));
}

/// A pure lookup (a describe, a presence word) is bounded by the short lookup window, not by the five
/// minutes a REST-backed call gets: a wedged daemon is called dead in seconds.
#[test]
fn a_wedged_daemon_is_called_dead_by_the_lookup_bound_not_the_rest_bound() {
    let peer = FakePeer::start(PeerConfig::new().with_rpc(|_| vec![Step::Hang]));
    let timings = GatewayTimings {
        lookup_reply: Duration::from_millis(300),
        reply_idle: Duration::from_secs(60),
        ..fast_timings()
    };
    let link = peer.link().with_timings(timings);

    let started = Instant::now();
    let e = CatalogProviderGateway::open(link.clone(), "binance").unwrap_err();
    assert!(e.0.text().contains("gatewayhub") && e.0.text().contains("no reply"), "{e}");
    assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());

    let started = Instant::now();
    assert_eq!(credential_presence(&link, "oanda"), CredentialPresence::NotChecked);
    assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
}

/// A client frame over the ceiling the daemon reads is refused before its first byte, and the
/// connection it would have poisoned is untouched.
#[test]
fn an_over_long_request_is_refused_locally_and_sends_nothing() {
    let peer = FakePeer::start(PeerConfig::new().with_rpc(|req| match req {
        Request::CatalogDescribe { .. } => vec![Step::Send(Response::CatalogDescribed {
            asset_classes: vec![AssetClass::Equity],
            mode: CatalogMode::QueryBacked,
        })],
        _ => vec![Step::Send(Response::Error("not scripted".into()))],
    }));
    let catalog = CatalogProviderGateway::open(peer.link(), "ibkr").unwrap();
    let e =
        catalog.search_remote(&"q".repeat(70_000), &CatalogSearchFilter::default()).unwrap_err();
    assert!(e.0.text().contains("ceiling") && e.0.text().contains("nothing was sent"), "{e}");
    let fetches = peer.requests().iter().filter(|r| matches!(r, Request::Fetch { .. })).count();
    assert_eq!(fetches, 0, "the over-long search never reached the wire");
}

/// A stop must break a feed whose dial is parked in the handshake on a daemon that went quiet, not wait
/// out the handshake deadline.
#[test]
fn an_options_feed_shutdown_breaks_a_handshake_parked_on_a_quiet_daemon() {
    let quiet = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = quiet.local_addr().unwrap().to_string();
    let mut feed =
        FeedOptionsGateway::markprice(link_to(&addr), vec!["btc_usd".into()], |_| {}).unwrap();
    std::thread::sleep(Duration::from_millis(150)); // the feed thread is now parked reading `Welcome`
    let started = Instant::now();
    feed.shutdown();
    assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
    drop(quiet);
}

/// **A long-lived session does not remember every symbol it ever bound.** The daemon never reuses a
/// key id within a session, so the reader's per-key state would otherwise grow with weeks of symbol
/// churn on one Shared session. The key is dropped once the last subscription of its symbol is
/// unsubscribed; a symbol still held by another lane keeps it; a late frame for a dropped key is
/// quiet; and the same symbol subscribed again binds a fresh one.
#[test]
fn a_key_is_given_back_when_the_last_subscription_of_its_symbol_ends() {
    let peer = FakePeer::start(PeerConfig::new());
    let sink = Arc::new(RecordingSink::default());
    let dyn_sink: Arc<dyn DataClientSink> = sink.clone();
    let mut c = DataClientStream::new(
        StreamOpenerGateway::new(link_to(&peer.address_string())),
        "binance",
        dyn_sink,
    )
    .unwrap();
    let ids: Vec<_> =
        (0..20).map(|i| c.subscribe_quotes(Symbol::new(&format!("SYM{i}"))).unwrap()).collect();
    let trades = c.subscribe_trades(Symbol::new("SYM0")).unwrap();
    let session = peer.wait_stream(0, WAIT);
    assert!(wait_until(WAIT, || c.bound_keys() == 20), "bound {}", c.bound_keys());

    // SYM0 keeps its key while its trades lane is held; the other 19 symbols lose theirs.
    let first = ids[0];
    let mut rest = ids;
    rest.remove(0);
    c.unsubscribe(first);
    for id in rest {
        c.unsubscribe(id);
    }
    // The reader looks at its next frame; a heartbeat is one.
    let beat = || session.send(&StreamDown::Heartbeat);
    assert!(
        wait_until(WAIT, || {
            beat();
            c.bound_keys() == 1
        }),
        "the 19 unsubscribed symbols kept their keys: {}",
        c.bound_keys()
    );
    let k = session.key_of("SYM0").expect("SYM0 was acknowledged");
    session.send(&StreamDown::Quote { k, sequence: 1, quote: quote(7) });
    assert!(
        wait_until(WAIT, || !sink.recorded().is_empty()),
        "SYM0 still has a subscription, so its key still delivers"
    );

    // The last subscription of SYM0 goes: its key goes, and a frame still in flight is dropped.
    c.unsubscribe(trades);
    assert!(wait_until(WAIT, || {
        beat();
        c.bound_keys() == 0
    }));
    let seen = sink.recorded().len();
    session.send(&StreamDown::Quote { k, sequence: 2, quote: quote(8) });
    session.send(&StreamDown::Heartbeat);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(sink.recorded().len(), seen, "a frame for a dropped key reached the sink");

    // The same symbol again binds a fresh key and delivers.
    c.subscribe_quotes(Symbol::new("SYM0")).unwrap();
    assert!(wait_until(WAIT, || c.bound_keys() == 1));
}
