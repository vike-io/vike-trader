//! `DataClientStrategyLane` and `StreamOpenerStrategyLane` over a real socket, against a SCRIPTED datahub (a fake peer that speaks the
//! lane's open and then the tube's frames, and that the test can kill, refuse and bring back at will). What
//! the real hub does on its side is `crates/vike-datahub/tests/default_build/strategy_lane.rs`; what is asserted here is the
//! tradehub's half: the open it sends, the numbers it reads from the reply, the held set it replays, and
//! above all how a LOST LINK is disclosed to the sink (`src/strat.rs`'s module doc).

use std::collections::HashMap;
use std::io;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use vike_data::delivery::DataClientSinkDelivery;
use vike_data::{DataClient, DataClientError, DataClientSink, RecordingSink};
use vike_datahub::test_support::eventually;
use vike_datahub_client::PROTO_VERSION;
use vike_datahub_client::proto::{
    FEATURE_STRATEGY_LANE, FEATURE_STREAM_CLASS, Request, Response,
    STRATEGY_LANE_FRAME_CEILING_BYTES, STRATEGY_LANE_HEARTBEAT_MIN,
    STRATEGY_LANE_UP_FRAME_CEILING_BYTES, strategy_venue_feature,
};
use vike_datahub_client::strat::{
    DataClientStrategyLane, StrategyLaneTimings, StreamOpenerStrategyLane,
};
use vike_hub_protocol::auth::FEATURE_AUTH;
use vike_hub_protocol::auth::{DATAHUB_DOMAIN, HubKeys, Scope};
use vike_hub_protocol::frame::{decode_body, read_frame_raw, write_frame};
use vike_hub_protocol::handshake::{HandshakeFrame, HandshakeReply};
use vike_hub_protocol::plane::DATA_PLANE_SENTINEL;
use vike_market_stream::frame::{read_capped, write_capped};
use vike_market_stream::opener::{StreamOpener, StreamTimings};
use vike_market_stream::wire::{StreamDown, StreamUp, StreamWordWire, SubscriptionOperation};
use vike_marketdata::interval::BarInterval;
use vike_marketdata::{Symbol, TickQuote};
use vike_model::InstrumentKey;
use vike_model::{SeriesKey, StreamLabel, StreamStatus, StreamWord};
use vike_venues::link_deadman::DeadManLinkSource;

const TRADE_KEY: &[u8] = b"strat-feed-test-trade-key";

fn trade_keys() -> HubKeys {
    HubKeys::new(b"o".to_vec(), b"c".to_vec()).with_trade(TRADE_KEY.to_vec())
}

fn timings() -> StrategyLaneTimings {
    StrategyLaneTimings {
        open_reply: Duration::from_secs(5),
        stream: StreamTimings {
            sub_reply: Duration::from_secs(5),
            stream_read_floor: Duration::from_secs(20),
            reconnect_base: Duration::from_millis(20),
            reconnect_max: Duration::from_millis(100),
        },
    }
}

/// How long [`eventually`] polls a condition in this file.
const EVENTUALLY: Duration = Duration::from_secs(10);

// ---- the scripted datahub ------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum Seen {
    /// A `StrategyOpen`, with whether the connection had authenticated under the Trade scope.
    Open { venue: String, network: Option<String>, trade: bool },
    /// A tube frame the client sent after the open.
    Up(StreamUp),
}

struct PeerConfig {
    keyed: bool,
    features: Vec<String>,
    heartbeat_ms: u64,
    refuse_open: Option<String>,
}

impl PeerConfig {
    fn lane() -> Self {
        Self {
            keyed: true,
            features: vec![
                FEATURE_AUTH.to_string(),
                DATA_PLANE_SENTINEL.to_string(),
                FEATURE_STRATEGY_LANE.to_string(),
                strategy_venue_feature("binance"),
                FEATURE_STREAM_CLASS.to_string(),
            ],
            heartbeat_ms: 5_000,
            refuse_open: None,
        }
    }

    fn without(mut self, feature: &str) -> Self {
        self.features.retain(|f| f != feature);
        self
    }
}

struct Peer {
    addr: SocketAddr,
    /// Accepting and serving connections; `false` accepts and drops them at once (a daemon that is down).
    up: AtomicBool,
    /// Connections whose `Hello` was read.
    hellos: AtomicUsize,
    log: Mutex<Vec<Seen>>,
    /// `sid -> k` as acknowledged, across every connection.
    keys: Mutex<HashMap<u64, u32>>,
    /// The current lane connection's writer (also what `kill` shuts down).
    current: Mutex<Option<Arc<Mutex<TcpStream>>>>,
    /// Whether to answer a `Sub` with a `SubscribeOk` (a peer that withholds the ack models a stalled replay).
    ack: AtomicBool,
}

impl Peer {
    fn start(config: PeerConfig) -> Arc<Peer> {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr");
        let peer = Arc::new(Peer {
            addr,
            up: AtomicBool::new(true),
            hellos: AtomicUsize::new(0),
            log: Mutex::default(),
            keys: Mutex::default(),
            current: Mutex::default(),
            ack: AtomicBool::new(true),
        });
        let config = Arc::new(config);
        let p = Arc::clone(&peer);
        thread::spawn(move || {
            for conn in listener.incoming() {
                let Ok(conn) = conn else { continue };
                if !p.up.load(Ordering::SeqCst) {
                    drop(conn);
                    continue;
                }
                let (p, config) = (Arc::clone(&p), Arc::clone(&config));
                thread::spawn(move || {
                    let _ = serve(&p, &config, conn);
                });
            }
        });
        peer
    }

    fn opener(&self) -> StreamOpenerStrategyLane {
        StreamOpenerStrategyLane::new(self.addr.to_string(), trade_keys(), timings())
    }

    fn seen(&self) -> Vec<Seen> {
        self.log.lock().unwrap().clone()
    }

    fn subs(&self) -> Vec<(u64, SubscriptionOperation, Option<DataClientSinkDelivery>)> {
        self.seen()
            .into_iter()
            .filter_map(|s| match s {
                Seen::Up(StreamUp::Subscribe { sid, op, class }) => Some((sid, op, class)),
                _ => None,
            })
            .collect()
    }

    fn opens(&self) -> Vec<Seen> {
        self.seen().into_iter().filter(|s| matches!(s, Seen::Open { .. })).collect()
    }

    fn k_of(&self, sid: u64) -> u32 {
        *self.keys.lock().unwrap().get(&sid).expect("that sid was acknowledged")
    }

    fn send(&self, frame: &StreamDown) {
        let w = self.current.lock().unwrap().clone().expect("a lane connection is open");
        write_capped(&mut *w.lock().unwrap(), frame, STRATEGY_LANE_FRAME_CEILING_BYTES)
            .expect("peer write");
    }

    /// [`Peer::send`] as a keyed binary tick body (`vike_market_stream::binary_ticks`, version 2) of a binance session
    /// whose key is bound to `name`: what a datahub writes.
    fn send_keyed(&self, frame: &StreamDown, name: Symbol) {
        let w = self.current.lock().unwrap().clone().expect("a lane connection is open");
        let mut bytes = Vec::new();
        assert!(vike_market_stream::binary_ticks::encode_keyed_tick_into(
            &mut bytes,
            frame,
            STRATEGY_LANE_FRAME_CEILING_BYTES,
            vike_model::Venue::Binance.code(),
            Some(name),
        ));
        io::Write::write_all(&mut *w.lock().unwrap(), &bytes).expect("peer write");
    }

    /// Break the current lane connection the way a dead link does: both directions, at once.
    fn kill(&self) {
        if let Some(w) = self.current.lock().unwrap().take() {
            let _ = w.lock().unwrap().shutdown(std::net::Shutdown::Both);
        }
    }
}

fn serve(p: &Peer, config: &PeerConfig, conn: TcpStream) -> io::Result<()> {
    let mut rd = conn.try_clone()?;
    let wr = Arc::new(Mutex::new(conn));
    let nonce = [7u8; 32];
    let mut authed = false;
    loop {
        let body = read_frame_raw(&mut rd)?;
        if let Ok(frame) = decode_body::<HandshakeFrame>(&body) {
            let reply = match frame {
                HandshakeFrame::Hello { .. } => {
                    p.hellos.fetch_add(1, Ordering::SeqCst);
                    HandshakeReply::Welcome {
                        proto_version: PROTO_VERSION,
                        features: config.features.clone(),
                        nonce: config.keyed.then_some(nonce),
                        catalog: None,
                    }
                }
                HandshakeFrame::Auth { scope, mac } => {
                    let ok =
                        trade_keys().verify(DATAHUB_DOMAIN, scope, &nonce, PROTO_VERSION, &mac);
                    authed = ok && scope == Scope::Trade;
                    if ok {
                        HandshakeReply::AuthOk { scope, admitted: None }
                    } else {
                        HandshakeReply::AuthDenied { reason: "no".into() }
                    }
                }
                other => {
                    panic!("the scripted datahub got an unexpected handshake frame: {other:?}")
                }
            };
            write_frame(&mut *wr.lock().unwrap(), &reply)?;
            continue;
        }
        match decode_body::<Request>(&body)? {
            Request::StrategyOpen { venue, network } => {
                p.log.lock().unwrap().push(Seen::Open { venue, network, trade: authed });
                if let Some(text) = &config.refuse_open {
                    write_frame(&mut *wr.lock().unwrap(), &Response::Error(text.clone()))?;
                    continue;
                }
                *p.current.lock().unwrap() = Some(Arc::clone(&wr));
                write_frame(
                    &mut *wr.lock().unwrap(),
                    &Response::StrategyOpened { session: 41, heartbeat_ms: config.heartbeat_ms },
                )?;
                return lane(p, &wr, &mut rd);
            }
            Request::Ping => write_frame(&mut *wr.lock().unwrap(), &Response::Pong)?,
            other => panic!("the scripted datahub got an unexpected positional frame: {other:?}"),
        }
    }
}

fn lane(p: &Peer, wr: &Arc<Mutex<TcpStream>>, rd: &mut TcpStream) -> io::Result<()> {
    let mut next_k = 1u32;
    loop {
        let up = read_capped::<_, StreamUp>(rd, STRATEGY_LANE_UP_FRAME_CEILING_BYTES)?;
        p.log.lock().unwrap().push(Seen::Up(up.clone()));
        if let StreamUp::Subscribe { sid, .. } = up
            && p.ack.load(Ordering::SeqCst)
        {
            let k = *p.keys.lock().unwrap().entry(sid).or_insert_with(|| {
                next_k += 1;
                next_k
            });
            write_capped(
                &mut *wr.lock().unwrap(),
                &StreamDown::SubscribeOk { sid, k },
                STRATEGY_LANE_FRAME_CEILING_BYTES,
            )?;
        }
    }
}

// ---- the host's side -------------------------------------------------------------------------------------------

fn new_feed(peer: &Peer) -> (DataClientStrategyLane, Arc<RecordingSink>) {
    let rec = Arc::new(RecordingSink::default());
    let sink: Arc<dyn DataClientSink> = rec.clone();
    (DataClientStrategyLane::new(peer.opener(), "binance", sink).expect("a thread"), rec)
}

fn link_statuses(rec: &RecordingSink, symbol: &str) -> Vec<StreamStatus> {
    rec.stream_statuses_by_symbol()
        .into_iter()
        .filter(|(s, w, _)| s == symbol && *w == StreamWord::StrategyLink.to_string())
        .map(|(_, _, st)| st)
        .collect()
}

fn lane_statuses(rec: &RecordingSink) -> Vec<(String, String, StreamStatus)> {
    rec.stream_statuses_by_symbol()
        .into_iter()
        .filter(|(_, w, _)| *w != StreamWord::StrategyLink.to_string())
        .collect()
}

// ---- the open ---------------------------------------------------------------------------------------------------

/// **The open is `StrategyOpen{venue, network}` under the Trade scope, and what the reply states fills the
/// stream**: the session, epoch 0, the heartbeat clamped into the lane's range, the class from the feature
/// string, and the write timeout armed.
#[test]
fn the_open_is_stratopen_under_trade_and_the_reply_fills_the_stream() {
    let peer = Peer::start(PeerConfig::lane());
    let stream = peer.opener().open("binance", &|_| {}).expect("the lane opens");
    assert_eq!(stream.session, 41);
    assert_eq!(stream.epoch, 0);
    assert_eq!(stream.heartbeat, Duration::from_secs(5));
    assert!(stream.delivery_class, "the daemon advertised stream_class");
    assert!(stream.stream.write_timeout().unwrap().is_some(), "the write bound is armed");
    assert_eq!(
        peer.opens(),
        vec![Seen::Open { venue: "binance".into(), network: None, trade: true }]
    );
}

#[test]
fn the_class_follows_the_feature_string_and_the_heartbeat_is_clamped() {
    let mut config = PeerConfig::lane().without(FEATURE_STREAM_CLASS);
    config.heartbeat_ms = 1;
    let peer = Peer::start(config);
    let stream = peer.opener().open("binance", &|_| {}).expect("opens");
    assert!(!stream.delivery_class, "no stream_class advertised, none claimed");
    assert_eq!(
        stream.heartbeat, STRATEGY_LANE_HEARTBEAT_MIN,
        "a stated period under the floor is clamped up"
    );
}

#[test]
fn a_network_rides_the_open() {
    let peer = Peer::start(PeerConfig::lane());
    let _ = peer.opener().on_network(Some("testnet")).open("binance", &|_| {}).expect("opens");
    assert_eq!(
        peer.opens(),
        vec![Seen::Open { venue: "binance".into(), network: Some("testnet".into()), trade: true }]
    );
}

/// No Trade key: refused before anything is dialled (a mac signed with the empty key would be sent
/// otherwise), and the refusal names the missing key.
#[test]
fn no_trade_key_dials_nothing() {
    let peer = Peer::start(PeerConfig::lane());
    let keyless = StreamOpenerStrategyLane::new(
        peer.addr.to_string(),
        HubKeys::new(b"o".to_vec(), b"c".to_vec()),
        timings(),
    );
    let e = keyless.open("binance", &|_| {}).expect_err("no Trade key");
    assert_eq!(e.kind(), io::ErrorKind::PermissionDenied);
    assert!(e.to_string().contains("trade hub key"), "{e}");
    thread::sleep(Duration::from_millis(100));
    assert_eq!(peer.hellos.load(Ordering::SeqCst), 0, "nothing was dialled");
}

/// A key-less datahub authenticates nothing, so it can serve no lane: the connect that quietly degraded to
/// unauthenticated is refused, and no `StrategyOpen` is sent.
#[test]
fn a_keyless_datahub_serves_no_lane_and_nothing_is_opened() {
    let mut config = PeerConfig::lane().without(FEATURE_AUTH);
    config.keyed = false;
    let peer = Peer::start(config);
    let e = peer.opener().open("binance", &|_| {}).expect_err("keyless");
    assert_eq!(e.kind(), io::ErrorKind::PermissionDenied);
    assert!(e.to_string().contains("serves no strategy lane"), "{e}");
    assert!(peer.opens().is_empty());
}

/// A lane or a venue the datahub does not advertise is refused LOCALLY naming the string: nothing is sent.
#[test]
fn an_unadvertised_lane_or_venue_is_refused_before_a_byte_is_sent() {
    let peer = Peer::start(PeerConfig::lane().without(FEATURE_STRATEGY_LANE));
    let e = peer.opener().open("binance", &|_| {}).expect_err("no lane");
    assert_eq!(e.kind(), io::ErrorKind::Unsupported);
    assert!(e.to_string().contains(FEATURE_STRATEGY_LANE), "{e}");
    assert!(peer.opens().is_empty());

    let peer = Peer::start(PeerConfig::lane());
    let e = peer.opener().open("bybit", &|_| {}).expect_err("no such venue");
    assert_eq!(e.kind(), io::ErrorKind::Unsupported);
    assert!(e.to_string().contains("bybit"), "{e}");
    assert!(peer.opens().is_empty());
}

/// **The lane check is askable WITHOUT opening one** (W12c): the tradehub's feed gate reads the advertisement of
/// the datahub it just authenticated against, for every mounted venue, before a core exists, so a datahub that
/// cannot serve a venue (an older or smaller build mid-deploy) is a held feed with the words and not a start that
/// dies after its core. It sends nothing: the peer never sees a `StrategyOpen`.
#[test]
fn the_lane_check_reads_the_advertisement_and_opens_nothing() {
    let peer = Peer::start(PeerConfig::lane());
    let client = vike_datahub_client::DatahubClient::connect_strategy_lane(
        &peer.addr.to_string(),
        &trade_keys(),
        |_| {},
    )
    .expect("authenticates");
    assert!(client.check_strategy_lane("binance").is_ok());
    let e = client.check_strategy_lane("bybit").expect_err("not advertised");
    assert_eq!(e.kind(), io::ErrorKind::Unsupported);
    assert!(e.to_string().contains("bybit") && e.to_string().contains("binance"), "{e}");
    assert!(peer.opens().is_empty(), "nothing was opened");

    let no_lane = Peer::start(PeerConfig::lane().without(FEATURE_STRATEGY_LANE));
    let client = vike_datahub_client::DatahubClient::connect_strategy_lane(
        &no_lane.addr.to_string(),
        &trade_keys(),
        |_| {},
    )
    .expect("authenticates");
    let e = client.check_strategy_lane("binance").expect_err("no lane");
    assert!(e.to_string().contains(FEATURE_STRATEGY_LANE), "{e}");
}

/// The daemon's own refusal comes back as its text, unchanged.
#[test]
fn a_daemon_refusal_is_its_text() {
    let mut config = PeerConfig::lane();
    config.refuse_open = Some("this datahub's lane is full".into());
    let peer = Peer::start(config);
    let e = peer.opener().open("binance", &|_| {}).expect_err("refused");
    assert_eq!(e.to_string(), "this datahub's lane is full");
}

// ---- the contract of a DataClient ----------------------------------------------------------------------------------

/// The `1m` bar interval a subscription asks for (its wire op spells it `"1m"`).
fn one_minute() -> BarInterval {
    BarInterval::from_word("1m").expect("an interval word")
}

/// Subscriptions are in-band `Sub` frames with the engine's ids; frames the peer streams reach the sink.
#[test]
fn subscriptions_are_in_band_and_frames_reach_the_sink() {
    let peer = Peer::start(PeerConfig::lane());
    let (mut feed, rec) = new_feed(&peer);
    let id = feed.subscribe_quotes(Symbol::new("BTCUSDT")).expect("subscribes");
    feed.subscribe_bars(Symbol::new("ETHUSDT"), one_minute()).expect("subscribes");
    assert_eq!(
        peer.subs(),
        vec![
            (1, SubscriptionOperation::Quotes { symbol: "BTCUSDT".into() }, None),
            (
                2,
                SubscriptionOperation::Bars {
                    symbol: "ETHUSDT".into(),
                    interval: BarInterval::from_word("1m").expect("an interval"),
                },
                None
            ),
        ]
    );
    let quote = TickQuote {
        timestamp: 5,
        local_timestamp: 0,
        bid: 1.0,
        ask: 2.0,
        bid_size: 1.0,
        ask_size: 1.0,
        symbol: Default::default(),
    };
    peer.send(&StreamDown::Quote { k: peer.k_of(id.0), sequence: 1, quote });
    eventually(EVENTUALLY, "the quote reaches the sink", || rec.quotes().len() == 1);
    assert_eq!(rec.quotes()[0].0, "binance");
    assert_eq!(rec.quotes()[0].1, "BTCUSDT");
    assert!(feed.is_up());
}

/// **A keyed binary tick body needs no ask** (decision 0167's amendment of 2026-12-16): the client sends nothing
/// before its `Subscribe`, and the quote the datahub writes as a keyed binary body (the key and the venue code, no
/// symbol text) reaches the sink exactly as the codec-form quote does.
#[test]
fn a_keyed_binary_tick_reaches_the_sink_like_a_codec_one_with_no_ask() {
    let quote = TickQuote {
        timestamp: 1_763_500_000_123,
        local_timestamp: 1_763_500_000_125,
        bid: 97_123.4,
        ask: 97_123.5,
        bid_size: 0.003,
        ask_size: 1.25,
        symbol: "BTCUSDT".into(),
    };
    for binary in [false, true] {
        let peer = Peer::start(PeerConfig::lane());
        let (mut feed, rec) = new_feed(&peer);
        let id = feed.subscribe_quotes(Symbol::new("BTCUSDT")).expect("subscribes");
        let ups: Vec<StreamUp> = peer
            .seen()
            .into_iter()
            .filter_map(|s| match s {
                Seen::Up(up) => Some(up),
                Seen::Open { .. } => None,
            })
            .collect();
        assert!(
            matches!(ups.as_slice(), [StreamUp::Subscribe { .. }]),
            "no ask before the Subscribe: {ups:?}"
        );
        let frame = StreamDown::Quote { k: peer.k_of(id.0), sequence: 1, quote: quote.clone() };
        if binary {
            peer.send_keyed(&frame, Symbol::new("BTCUSDT"));
        } else {
            peer.send(&frame);
        }
        eventually(EVENTUALLY, "the quote reaches the sink", || rec.quotes().len() == 1);
        assert_eq!(rec.quotes()[0].2, quote, "the same values whichever body carried them");
    }
}

/// The tick pump is the tube's inherent verb: it rides as `SubscriptionOperation::Ticks`, the symbol alone (the book's
/// grid is the gatewayhub's, G4-b).
#[test]
fn the_tick_pump_rides_as_a_ticks_subscription() {
    let peer = Peer::start(PeerConfig::lane());
    let (mut feed, _rec) = new_feed(&peer);
    feed.subscribe_ticks("BTCUSDT").expect("subscribes");
    assert_eq!(peer.subs()[0].1, SubscriptionOperation::Ticks { symbol: "BTCUSDT".into() });
}

/// Only a depth subscription raises a lane's class: the floor rides the `Sub`. A daemon that does not
/// advertise the class cannot honour it: the subscription still runs, conflated.
#[test]
fn only_depth_raises_the_class() {
    let peer = Peer::start(PeerConfig::lane());
    let (mut feed, _rec) = new_feed(&peer);
    feed.subscribe_quotes(Symbol::new("BTCUSDT")).expect("quotes");
    feed.subscribe_trades(Symbol::new("BTCUSDT")).expect("trades");
    feed.subscribe_book(Symbol::new("BTCUSDT")).expect("book");
    feed.subscribe_depth(Symbol::new("BTCUSDT")).expect("depth");
    let classes: Vec<Option<DataClientSinkDelivery>> =
        peer.subs().into_iter().map(|(_, _, c)| c).collect();
    assert_eq!(classes, vec![None, None, None, Some(DataClientSinkDelivery::Lossless)]);

    let peer = Peer::start(PeerConfig::lane().without(FEATURE_STREAM_CLASS));
    let (mut feed, _rec) = new_feed(&peer);
    feed.subscribe_depth(Symbol::new("BTCUSDT")).expect("depth still subscribes");
    assert_eq!(peer.subs()[0].2, None, "no class is sent to a daemon that does not serve it");
}

/// A down link answers a transient `Err` and does not park the caller.
#[test]
fn a_down_link_is_an_err_not_a_wait() {
    let peer = Peer::start(PeerConfig::lane());
    peer.up.store(false, Ordering::SeqCst);
    let (mut feed, _rec) = new_feed(&peer);
    let t = Instant::now();
    let e = feed.subscribe_quotes(Symbol::new("BTCUSDT")).expect_err("the datahub is down");
    assert!(matches!(e, DataClientError::NotNow(_)), "a down link is NOT NOW: {e:?}");
    assert!(t.elapsed() < Duration::from_secs(5), "the caller waited {:?}", t.elapsed());
}

/// `begin_shutdown` is a frame, and the feed is usable afterwards.
#[test]
fn begin_shutdown_is_a_frame_and_the_feed_stays_usable() {
    let peer = Peer::start(PeerConfig::lane());
    let (mut feed, _rec) = new_feed(&peer);
    feed.subscribe_quotes(Symbol::new("BTCUSDT")).expect("subscribes");
    feed.begin_shutdown();
    eventually(EVENTUALLY, "the frame arrives", || {
        peer.seen().contains(&Seen::Up(StreamUp::BeginShutdown))
    });
    feed.subscribe_trades(Symbol::new("BTCUSDT")).expect("usable after the first phase");
}

// ---- loss ------------------------------------------------------------------------------------------------------------

/// **A lost link is disclosed under the strat-link word, once per held symbol, the instant it happens;
/// the venue's own open outage is neither closed nor duplicated by it; the replay under the original
/// ids closes it with the stamp it opened at.**
#[test]
fn a_lost_link_is_disclosed_under_its_own_word_and_closed_by_the_replay() {
    let peer = Peer::start(PeerConfig::lane());
    let (mut feed, rec) = new_feed(&peer);
    let q = feed.subscribe_quotes(Symbol::new("BTCUSDT")).expect("quotes");
    feed.subscribe_bars(Symbol::new("ETHUSDT"), one_minute()).expect("bars");
    // The venue's own socket is down at hop one, which the datahub forwards: that is the VENUE's outage.
    let venue_gap = StreamStatus::GapStart { at_timestamp_ms: 50 };
    peer.send(&StreamDown::Status {
        k: peer.k_of(q.0),
        stream: StreamWordWire::Lane(StreamLabel::Quotes),
        status: venue_gap,
    });
    eventually(EVENTUALLY, "the forwarded venue status passes with its lane word", || {
        lane_statuses(&rec).len() == 1
    });

    peer.kill();
    eventually(EVENTUALLY, "both held symbols are disclosed under the link word", || {
        !link_statuses(&rec, "BTCUSDT").is_empty() && !link_statuses(&rec, "ETHUSDT").is_empty()
    });
    // ... and then the replay closes each, under original ids.
    eventually(EVENTUALLY, "both are closed by the replay", || {
        link_statuses(&rec, "BTCUSDT").len() == 2 && link_statuses(&rec, "ETHUSDT").len() == 2
    });
    for symbol in ["BTCUSDT", "ETHUSDT"] {
        let seq = link_statuses(&rec, symbol);
        let StreamStatus::GapStart { at_timestamp_ms: at_ts_ms } = seq[0] else {
            panic!("opens with a GapStart: {seq:?}")
        };
        assert_eq!(
            seq[1],
            StreamStatus::Live { gap_started_timestamp_ms: Some(at_ts_ms) },
            "{symbol}: the close echoes when the gap OPENED"
        );
    }
    assert_eq!(
        lane_statuses(&rec),
        vec![("BTCUSDT".to_string(), "quotes".to_string(), venue_gap)],
        "the link added no lane-word status: the venue's outage stays the venue's"
    );
    let subs = peer.subs();
    assert_eq!(subs.len(), 4, "two subscriptions, replayed once: {subs:?}");
    assert_eq!(
        subs[2..].iter().map(|s| s.0).collect::<Vec<_>>(),
        subs[..2].iter().map(|s| s.0).collect::<Vec<_>>(),
        "the held set replays under its ORIGINAL ids"
    );
    assert_eq!(feed.open_link_gaps(), 0);
}

/// **An unsubscribe during an outage still closes the gap**, at once and from the caller's thread, and the
/// reconnect then replays nothing for it. (Else the dead-man's window for the key stays open until it
/// trips.)
#[test]
fn an_unsubscribe_during_an_outage_closes_the_gap() {
    let peer = Peer::start(PeerConfig::lane());
    let (mut feed, rec) = new_feed(&peer);
    let q = feed.subscribe_quotes(Symbol::new("BTCUSDT")).expect("quotes");
    peer.up.store(false, Ordering::SeqCst);
    peer.kill();
    eventually(EVENTUALLY, "the loss is disclosed", || !link_statuses(&rec, "BTCUSDT").is_empty());
    assert_eq!(feed.open_link_gaps(), 1);

    feed.unsubscribe(q);
    let seq = link_statuses(&rec, "BTCUSDT");
    assert_eq!(seq.len(), 2, "closed before unsubscribe returned: {seq:?}");
    let StreamStatus::GapStart { at_timestamp_ms: at_ts_ms } = seq[0] else { panic!("{seq:?}") };
    assert_eq!(seq[1], StreamStatus::Live { gap_started_timestamp_ms: Some(at_ts_ms) });
    assert_eq!(feed.open_link_gaps(), 0);

    let hellos = peer.hellos.load(Ordering::SeqCst);
    peer.up.store(true, Ordering::SeqCst);
    eventually(EVENTUALLY, "the datahub is dialled again", || {
        peer.hellos.load(Ordering::SeqCst) > hellos
    });
    thread::sleep(Duration::from_millis(300));
    assert_eq!(peer.subs().len(), 1, "nothing is replayed for the unsubscribed key");
    assert_eq!(link_statuses(&rec, "BTCUSDT").len(), 2, "and nothing more is disclosed");
}

/// While the symbol still has another lane the gap stays open through one lane's unsubscribe, and the
/// surviving lane's replay closes it.
#[test]
fn a_symbol_with_a_surviving_lane_is_closed_by_its_replay() {
    let peer = Peer::start(PeerConfig::lane());
    let (mut feed, rec) = new_feed(&peer);
    let q = feed.subscribe_quotes(Symbol::new("BTCUSDT")).expect("quotes");
    feed.subscribe_trades(Symbol::new("BTCUSDT")).expect("trades");
    peer.up.store(false, Ordering::SeqCst);
    peer.kill();
    eventually(EVENTUALLY, "the loss is disclosed", || !link_statuses(&rec, "BTCUSDT").is_empty());
    feed.unsubscribe(q);
    assert_eq!(link_statuses(&rec, "BTCUSDT").len(), 1, "a lane is still held: still open");
    peer.up.store(true, Ordering::SeqCst);
    eventually(EVENTUALLY, "the replay closes it", || link_statuses(&rec, "BTCUSDT").len() == 2);
    assert_eq!(
        peer.subs()
            .iter()
            .filter(|(_, op, _)| matches!(op, SubscriptionOperation::Quotes { .. }))
            .count(),
        1,
        "the unsubscribed quotes lane was not replayed"
    );
}

/// The deliberate stop synthesizes no loss: a feed shut down is not a link that died.
#[test]
fn a_deliberate_shutdown_discloses_nothing() {
    let peer = Peer::start(PeerConfig::lane());
    let (mut feed, rec) = new_feed(&peer);
    feed.subscribe_quotes(Symbol::new("BTCUSDT")).expect("quotes");
    feed.shutdown();
    thread::sleep(Duration::from_millis(200));
    assert!(rec.stream_statuses_by_symbol().is_empty(), "{:?}", rec.stream_statuses_by_symbol());
}

// ---- W10b: windows left open ---------------------------------------------------------------------------------------

/// The dead-man's windows as the tradehub's `LinkDeadMan` keeps them, folded out of the statuses the host's
/// sink was handed: one per `(symbol, source)`, opened by a `GapStart`, closed ONLY by a `Live` of the SAME
/// source (`vike_venues::link_deadman::DeadManLinkSource::of`).
fn open_windows(rec: &RecordingSink) -> std::collections::BTreeSet<(String, DeadManLinkSource)> {
    let mut open = std::collections::BTreeSet::new();
    for (symbol, word, status) in rec.stream_statuses_by_symbol() {
        let key =
            (symbol, DeadManLinkSource::of(StreamWord::from_word(&word).expect("a stream's word")));
        match status {
            StreamStatus::GapStart { .. } => {
                open.insert(key);
            }
            StreamStatus::Live { .. } => {
                open.remove(&key);
            }
            StreamStatus::Stale { .. } => {}
        }
    }
    open
}

/// **A Venue-source window opened before a datahub restart is closed by the joiner's `Live`** (review
/// finding 2). The pump disclosed `GapStart` on its `"ticks"` word (the venue blipped), then the datahub
/// restarted: the link's own loss and replay close ONLY the strat-link window, and the engine's replay
/// `Live` is withheld, so without a word from the venue side the Venue window stays open until the
/// dead-man trips on a healthy feed. The gatewayhub tells a joiner onto an UP pump `Live{None}` on the
/// pump's word (`crates/vike-gatewayhub/src/data/feed_tick.rs`'s `Shared::add`); here the scripted datahub
/// plays that frame after the replay, and the window must close.
#[test]
fn a_venue_window_open_across_a_datahub_restart_closes_when_the_joiner_hears_live() {
    let peer = Peer::start(PeerConfig::lane());
    let (mut feed, rec) = new_feed(&peer);
    let pump = feed.subscribe_ticks("BTCUSDT").expect("the pump");
    let k = peer.k_of(pump.0);
    peer.send(&StreamDown::Status {
        k,
        stream: StreamWordWire::Link,
        status: StreamStatus::GapStart { at_timestamp_ms: 50 },
    });
    eventually(EVENTUALLY, "the venue's disconnect is forwarded", || {
        !lane_statuses(&rec).is_empty()
    });
    assert_eq!(
        open_windows(&rec),
        std::collections::BTreeSet::from([("BTCUSDT".to_string(), DeadManLinkSource::Venue)]),
        "the venue's window is open"
    );

    // The datahub restarts; the venue recovered meanwhile, and its `Live` went into the dead socket.
    peer.kill();
    eventually(EVENTUALLY, "the link's own window opens and closes with the replay", || {
        link_statuses(&rec, "BTCUSDT").len() == 2
    });
    assert_eq!(
        open_windows(&rec),
        std::collections::BTreeSet::from([("BTCUSDT".to_string(), DeadManLinkSource::Venue)]),
        "the replay closed the LINK's window and could not close the venue's: this is the stuck state"
    );

    // The new session joined an up pump; the gatewayhub says so.
    peer.send(&StreamDown::Status {
        k,
        stream: StreamWordWire::Link,
        status: StreamStatus::Live { gap_started_timestamp_ms: None },
    });
    eventually(EVENTUALLY, "the venue window closes", || open_windows(&rec).is_empty());
    assert_eq!(
        lane_statuses(&rec).last(),
        Some(&(
            "BTCUSDT".to_string(),
            "ticks".to_string(),
            StreamStatus::Live { gap_started_timestamp_ms: None }
        )),
        "the Live reached the sink on the pump's own word, not withheld"
    );
}

/// A host sink that panics on a quote (a bug in a strategy's callback) and records the statuses it is told:
/// the engine ends the lane the callback killed (`is_dead`), which the feed's bookkeeping must notice.
struct PanicOnQuote(Arc<RecordingSink>);

impl DataClientSink for PanicOnQuote {
    fn seed_bars(&self, k: SeriesKey, b: Vec<vike_marketdata::Bar>) {
        self.0.seed_bars(k, b);
    }

    fn close_bar(&self, k: SeriesKey, b: vike_marketdata::Bar) {
        self.0.close_bar(k, b);
    }

    fn forming_bar(&self, k: SeriesKey, b: vike_marketdata::Bar) {
        self.0.forming_bar(k, b);
    }

    fn mark_tick(&self, key: InstrumentKey, p: f64, t: i64) {
        self.0.mark_tick(key, p, t);
    }

    fn trade(&self, key: InstrumentKey, t: vike_marketdata::TickTrade) {
        self.0.trade(key, t);
    }

    fn book(&self, key: InstrumentKey, b: Arc<vike_marketdata::L2Book>) {
        self.0.book(key, b);
    }

    fn quote(&self, _: InstrumentKey, _quote: TickQuote) {
        panic!("a strategy callback that panics");
    }

    fn stream_status(&self, venue: &str, symbol: &str, stream: StreamWord, status: StreamStatus) {
        self.0.stream_status(venue, symbol, stream, status);
    }
}

/// **The last SERVED lane's unsubscribe closes the gap even when a sibling lane died** (review finding 5):
/// `held` still lists a lane the engine ended on its own, and counting it kept the symbol's strat-link
/// window open after the owner had given up everything that was alive.
#[test]
fn the_last_served_lane_closes_the_gap_though_a_dead_sibling_is_still_listed() {
    let peer = Peer::start(PeerConfig::lane());
    let rec = Arc::new(RecordingSink::default());
    let sink: Arc<dyn DataClientSink> = Arc::new(PanicOnQuote(Arc::clone(&rec)));
    let mut feed = DataClientStrategyLane::new(peer.opener(), "binance", sink).expect("a thread");
    let quotes = feed.subscribe_quotes(Symbol::new("BTCUSDT")).expect("quotes");
    let trades = feed.subscribe_trades(Symbol::new("BTCUSDT")).expect("trades");
    let quote = TickQuote {
        timestamp: 5,
        local_timestamp: 0,
        bid: 1.0,
        ask: 2.0,
        bid_size: 1.0,
        ask_size: 1.0,
        symbol: Default::default(),
    };
    peer.send(&StreamDown::Quote { k: peer.k_of(quotes.0), sequence: 1, quote });
    // The engine ends the lane the callback killed and discloses it as the lane's own `GapStart`.
    eventually(EVENTUALLY, "the panicking lane is ended by the engine", || {
        lane_statuses(&rec)
            .iter()
            .any(|(_, w, s)| w == "quotes" && matches!(s, StreamStatus::GapStart { .. }))
    });

    peer.up.store(false, Ordering::SeqCst);
    peer.kill();
    eventually(EVENTUALLY, "the loss is disclosed for the served lane", || {
        !link_statuses(&rec, "BTCUSDT").is_empty()
    });
    feed.unsubscribe(trades);
    assert_eq!(
        link_statuses(&rec, "BTCUSDT").len(),
        2,
        "nothing served is left, so the window closes: {:?}",
        link_statuses(&rec, "BTCUSDT")
    );
    assert_eq!(feed.open_link_gaps(), 0);
}

/// **Shutting a feed down closes the windows it still has open** (W6 DOUBT 3): a hot reload or a disarm
/// leaves no lane in doubt, and the window would otherwise trip the dead-man on a feed nobody reads.
#[test]
fn shutting_a_feed_down_closes_its_open_gaps() {
    let peer = Peer::start(PeerConfig::lane());
    let (mut feed, rec) = new_feed(&peer);
    feed.subscribe_quotes(Symbol::new("BTCUSDT")).expect("quotes");
    peer.up.store(false, Ordering::SeqCst);
    peer.kill();
    eventually(EVENTUALLY, "the loss is disclosed", || !link_statuses(&rec, "BTCUSDT").is_empty());
    assert_eq!(feed.open_link_gaps(), 1);
    feed.shutdown();
    let seq = link_statuses(&rec, "BTCUSDT");
    assert_eq!(seq.len(), 2, "closed by the shutdown: {seq:?}");
    let StreamStatus::GapStart { at_timestamp_ms: at_ts_ms } = seq[0] else { panic!("{seq:?}") };
    assert_eq!(seq[1], StreamStatus::Live { gap_started_timestamp_ms: Some(at_ts_ms) });
    assert!(open_windows(&rec).is_empty());
    drop(feed);
    assert_eq!(link_statuses(&rec, "BTCUSDT").len(), 2, "the drop after it says nothing more");
}
