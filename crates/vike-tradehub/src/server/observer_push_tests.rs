//! The observe stream's writer ([`super`]) against the real publisher and the real server on a loopback socket, over a
//! test-owned snapshot cell the tests step like a node: what a reader rebuilds, what the cap sends, what compression
//! sends, what a filter leaves out, and (ignored, a lane's) how many bytes a second each costs.

use std::collections::{BTreeMap, VecDeque};
use std::net::TcpListener;
use std::sync::Mutex;

use arc_swap::ArcSwap;
use vike_execution::{CoreSnapshot, OrderView, PositionView};
use vike_hub_protocol::auth::{HubKeys, Scope};
use vike_hub_protocol::features::FEATURE_WIRE_MSGPACK;
use vike_hub_protocol::frame::{
    MSGPACK_BODY_MAGIC, read_frame, write_frame, write_frame_as, write_frame_raw,
};
use vike_hub_protocol::handshake::{HandshakeFrame, HandshakeReply};
use vike_marketdata::Bar;
use vike_marketdata::test_support::flat_bar_unit_volume;
use vike_model::{OrderStatus, TradingState};
use vike_order_sessions::OrderSessions;
use vike_tradehub_client::auth;
use vike_tradehub_client::observe_stream::{
    COMPRESSED_BODY_MARKER, MSGPACK_DEFLATE_BODY_MAGIC, ObserveReceiver, Received, decode_response,
};
use vike_tradehub_client::proto::{NODE_PROTO_VERSION, Topic};
use vike_tradehub_client::wire::CoreSnapshotWire;

use super::*;
use crate::publish::{self, ObserverStream};
use crate::server::control::ControlLimitsConfig;
use crate::server::serve_with_link_policy;

const OBSERVE_KEY: &[u8] = b"observe-key-for-the-observer-push-tests";
const CONTROL_KEY: &[u8] = b"control-key-for-the-observer-push-tests";
/// The longest any wait here waits: far over every interval a test asks for, so a loaded box fails nothing on time alone.
const PATIENCE: Duration = Duration::from_secs(20);

// ---------------------------------------------------------------------------------------------
// A node's state, stepped: the shape the stream was measured at (2026-11-18 on the CI box: up to 16 series of 300 bars).
// ---------------------------------------------------------------------------------------------

/// One series of [`Synthetic`]: its key, its closed bars and its forming one.
/// A series by its typed key, as the read model keys it (`vike_execution::CoreSnapshot::bars`).
type SyntheticSeries = (vike_model::SeriesKey, Vec<Bar>, Bar);

/// A synthetic node: `series` bar series of 300 closed bars and a forming one, a 64-line event ring, an order every few
/// steps that fills a few steps later and stays in the registry, a position that grows with each fill.
struct Synthetic {
    sequence: u64,
    ring: VecDeque<Arc<str>>,
    series: Vec<SyntheticSeries>,
    orders: Vec<OrderView>,
    position: f64,
    /// A bar closes in every series each this many steps.
    close_every: u64,
    halted: bool,
    /// The 64-twin ring of the lines' typed twins, one each step, when asked ([`Synthetic::with_twins`]).
    twins: Option<VecDeque<vike_execution::RecentNoteView>>,
}

impl Synthetic {
    fn new(series: usize, close_every: u64) -> Self {
        let series = (0..series)
            .map(|n| {
                let key =
                    vike_model::SeriesKey::from_words("binance", &format!("SYMBOL{n}USDT"), "1m")
                        .expect("a series");
                let closed = (0..300).map(|i| bar(i, n)).collect();
                (key, closed, bar(300, n))
            })
            .collect();
        Synthetic {
            sequence: 0,
            ring: VecDeque::new(),
            series,
            orders: Vec::new(),
            position: 0.0,
            close_every,
            halted: false,
            twins: None,
        }
    }

    /// Each step's line has a typed twin too, numbered as the core numbers them (the step's sequence).
    fn with_twins(mut self) -> Self {
        self.twins = Some(VecDeque::new());
        self
    }

    /// The line every step `seq` adds to the ring, which a capped subscriber must not lose.
    fn line(seq: u64) -> String {
        match seq % 3 {
            0 => format!("OrderAccepted order-{seq}"),
            1 => format!("FillEvent order-{seq} 0.25@{}", 100 + seq % 50),
            _ => format!("OrderRejected order-{seq} (venue=binance)"),
        }
    }

    /// One publish of the node.
    fn step(&mut self) -> CoreSnapshot {
        self.sequence += 1;
        let seq = self.sequence;
        self.ring.push_back(Arc::from(Self::line(seq)));
        while self.ring.len() > 64 {
            self.ring.pop_front();
        }
        if let Some(twins) = &mut self.twins {
            twins.push_back(vike_execution::RecentNoteView {
                sequence: seq,
                line: vike_execution::RecentLine::Order {
                    kind: vike_model::events::EventKind::OrderAccepted,
                    order_client_id: vike_order_sessions::test_support::key(&format!(
                        "order-{seq}"
                    )),
                    error: None,
                },
            });
            while twins.len() > 64 {
                twins.pop_front();
            }
        }
        for (_, closed, forming) in &mut self.series {
            if seq.is_multiple_of(self.close_every) {
                closed.remove(0);
                closed.push(forming.clone());
                *forming = Bar { timestamp: forming.timestamp + 60_000, ..forming.clone() };
            }
            forming.close += 0.5;
            forming.high = forming.high.max(forming.close);
            forming.volume += 1.0;
        }
        if seq.is_multiple_of(5) {
            self.orders.push(order(&format!("order-{seq}"), OrderStatus::Accepted));
        }
        if seq % 5 == 3 && seq > 5 {
            let id = vike_order_sessions::test_support::key(&format!("order-{}", seq - 3));
            if let Some(o) = self.orders.iter_mut().find(|o| o.order_client_id == id) {
                o.status = OrderStatus::Filled;
                o.filled_qty = o.qty;
                o.average_fill_price = 100.0;
                self.position += o.qty;
            }
        }
        self.snapshot()
    }

    /// `count` orders that filled before the run, as the published list held them before it let an ended order go after
    /// an hour (the CI box on 2026-11-19: 2,021 FILLED of 2,023 after 3 h 20 m).
    fn with_ended_orders(mut self, count: usize) -> Self {
        self.orders.extend((0..count).map(|n| {
            let mut ended = order(&format!("ended-{n}"), OrderStatus::Filled);
            ended.filled_qty = ended.qty;
            ended.average_fill_price = 100.0;
            ended.venue_order_id = Some(format!("venue-{n}").into());
            ended
        }));
        self
    }

    fn snapshot(&self) -> CoreSnapshot {
        let mut snap = CoreSnapshot::empty(
            "binance",
            "SYMBOL0USDT",
            vike_order_sessions::test_support::table(),
        );
        snap.sequence = self.sequence;
        snap.recent_events = self.ring.iter().cloned().collect();
        snap.recent_notes = self.twins.as_ref().map(|twins| vike_execution::RecentNotes {
            sessions: snap.order_sessions.clone(),
            notes: twins.iter().cloned().collect(),
        });
        snap.orders = self.orders.iter().cloned().map(Arc::new).collect();
        snap.positions = vec![position(self.position)];
        snap.trading_state = if self.halted { TradingState::Halted } else { TradingState::Active };
        for (key, closed, forming) in &self.series {
            snap.bars.insert(
                *key,
                vike_execution::BarSeries {
                    closed: Arc::new(closed.clone()),
                    forming: Some(forming.clone()),
                },
            );
        }
        snap
    }
}

fn bar(i: i64, series: usize) -> Bar {
    let price = 100.0 + series as f64 + (i % 17) as f64 * 0.25;
    Bar {
        high: price + 1.0,
        low: price - 1.0,
        ..flat_bar_unit_volume(1_700_000_000_000 + i * 60_000, price)
    }
}

fn order(order_client_id: &str, status: OrderStatus) -> OrderView {
    OrderView {
        data_delay: None,
        order_client_id: vike_order_sessions::test_support::key(order_client_id),
        venue: vike_model::Venue::Binance.into(),
        account: None,
        symbol: "SYMBOL0USDT".into(),
        side: 1,
        qty: 0.25,
        order_type: vike_model::OrderType::Limit,
        price: Some(100.0),
        trigger_price: None,
        status,
        venue_order_id: None,
        filled_qty: 0.0,
        average_fill_price: 0.0,
        pending_price: None,
        trail: None,
        limit_offset: None,
        attributes: None,
        trail_percent: None,
        adjust: None,
        release: None,
        display_quantity: None,
        error: None,
        reduce_only: false,
        mount: None,
    }
}

fn position(size: f64) -> PositionView {
    PositionView {
        venue: "binance".into(),
        symbol: "SYMBOL0USDT".into(),
        position_side: vike_model::events::PositionSide::Long,
        size,
        average_price: 100.0,
        unrealized: size * 0.5,
        mark_source: Some(vike_execution::PriceSource::Mark),
        leverage: 1.0,
        liquidation_price: 0.0,
        margin_mode: vike_model::MarginMode::Cross,
        isolated_margin: None,
        shares: Vec::new(),
        lot: None,
    }
}

// ---------------------------------------------------------------------------------------------
// The node and a raw subscriber.
// ---------------------------------------------------------------------------------------------

/// The real publisher over `cell`, handed `stream`, served by the real server on an ephemeral loopback port.
fn spawn_node(
    cell: Arc<ArcSwap<CoreSnapshot>>,
    stream: ObserverStream,
) -> (PublisherHandle, SocketAddr) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral loopback");
    let addr = listener.local_addr().expect("resolve assigned port");
    let publisher = publish::spawn(cell, None).with_observer_stream(stream);
    let keys = HubKeys::new(OBSERVE_KEY.to_vec(), CONTROL_KEY.to_vec());
    let served = publisher.clone();
    thread::spawn(move || {
        let _ = serve_with_link_policy(
            listener,
            served,
            keys,
            None,
            ControlLimitsConfig::default(),
            None,
            None,
            None,
            LinkPolicy::PRODUCTION,
        );
    });
    (publisher, addr)
}

/// A subscriber that reads every frame raw: the handshake under `Scope::Read`, then `subscribe`.
struct RawSubscriber {
    stream: TcpStream,
    /// What it writes its subscription and its words in: msgpack is a client of this build, JSON one before it.
    codec: BodyCodec,
    /// Write `FrameRead` after each snapshot (it subscribed for the newest).
    says_read: bool,
    /// What its patched frames rebuild.
    receiver: ObserveReceiver,
    /// Drop the next patch frame unread, as a reader that missed it would.
    drop_next_patch: bool,
    /// The patch frames it was sent, whole (`base` absent) or not.
    patches: Vec<Option<u64>>,
    /// The `process` each whole frame's declaration said (`None`: it said none).
    processes: Vec<Option<u32>>,
    /// How many of its patch frames carried a declaration (`SnapshotPatchWire::names`).
    declarations: usize,
    /// How many bytes it read, prefixes included.
    bytes: u64,
}

/// The handshake under `Scope::Read`, the stream authed and read under [`PATIENCE`]. The node advertises the msgpack
/// body, as every node of this build does.
fn authed(addr: SocketAddr) -> TcpStream {
    let mut stream = TcpStream::connect(addr).expect("connect");
    write_frame(&mut stream, &HandshakeFrame::Hello { proto_version: NODE_PROTO_VERSION })
        .expect("hello");
    let nonce = match read_frame::<_, HandshakeReply>(&mut stream).expect("welcome") {
        HandshakeReply::Welcome { nonce: Some(nonce), features, .. } => {
            assert!(features.iter().any(|f| f == FEATURE_WIRE_MSGPACK), "{features:?}");
            nonce
        }
        other => panic!("expected Welcome, got {other:?}"),
    };
    let mac = auth::sign(OBSERVE_KEY, &nonce, NODE_PROTO_VERSION, Scope::Read);
    write_frame(&mut stream, &HandshakeFrame::Auth { scope: Scope::Read, mac }).expect("auth");
    match read_frame::<_, HandshakeReply>(&mut stream).expect("authok") {
        HandshakeReply::AuthOk { .. } => {}
        other => panic!("expected AuthOk, got {other:?}"),
    }
    stream.set_read_timeout(Some(PATIENCE)).expect("read bound");
    stream
}

impl RawSubscriber {
    /// A client from before msgpack: it subscribes, and says its words, in JSON.
    fn connect(addr: SocketAddr, subscribe: &Request) -> Self {
        Self::connect_in(addr, subscribe, BodyCodec::Json)
    }

    fn connect_in(addr: SocketAddr, subscribe: &Request, codec: BodyCodec) -> Self {
        let mut stream = authed(addr);
        write_frame_as(&mut stream, codec, subscribe).expect("subscribe");
        let says_read = match subscribe {
            Request::SubscribeWith(s) => s.newest,
            _ => false,
        };
        RawSubscriber {
            stream,
            codec,
            says_read,
            receiver: ObserveReceiver::default(),
            drop_next_patch: false,
            patches: Vec::new(),
            processes: Vec::new(),
            declarations: 0,
            bytes: 0,
        }
    }

    /// One of the reader's words to the node, in its form.
    fn say(&mut self, word: &Request) {
        write_frame_as(&mut self.stream, self.codec, word).expect("a word");
    }

    /// The next frame that holds a state: its whole bytes (prefix included) and the state, decoded or rebuilt. A
    /// heartbeat is passed over, and so is a patch while a whole frame is awaited; a gap asks for a whole frame.
    fn next(&mut self) -> (Vec<u8>, CoreSnapshotWire) {
        loop {
            let body = read_frame_raw(&mut self.stream).expect("a frame");
            self.bytes += 4 + body.len() as u64;
            let mut whole = (body.len() as u32).to_be_bytes().to_vec();
            whole.extend_from_slice(&body);
            let response = decode_response(&body, self.codec).expect("decodes");
            let is_frame =
                matches!(response, Response::SnapshotFrame(_) | Response::SnapshotPatch(_));
            if let Response::SnapshotPatch(patch) = &response {
                self.patches.push(patch.base);
                self.declarations += usize::from(patch.names.is_some());
                if patch.base.is_none() {
                    self.processes.push(patch.names.as_ref().and_then(|names| names.process));
                }
            }
            let received = match response {
                Response::SnapshotPatch(_) if self.drop_next_patch => {
                    self.drop_next_patch = false;
                    Received::Nothing
                }
                response => self.receiver.receive(response),
            };
            if matches!(received, Received::Resync) {
                self.say(&Request::ObserveResync);
            }
            assert!(!matches!(received, Received::Violation(_)), "{received:?}");
            if self.says_read && is_frame {
                self.say(&Request::FrameRead);
            }
            if let Received::Snapshot(wire) = received {
                return (whole, *wire);
            }
        }
    }

    /// Frames until one carries `sequence` (or later).
    fn until(&mut self, sequence: u64) -> Vec<(Vec<u8>, CoreSnapshotWire)> {
        let deadline = Instant::now() + PATIENCE;
        let mut seen = Vec::new();
        loop {
            assert!(Instant::now() < deadline, "no frame reached {sequence}");
            let frame = self.next();
            let reached = frame.1.sequence >= sequence;
            seen.push(frame);
            if reached {
                return seen;
            }
        }
    }
}

fn asked(newest: bool, compressed: bool) -> Request {
    Request::SubscribeWith(ObserveSubscriptionWire {
        topics: vec![Topic::All],
        newest,
        compressed,
        series: None,
    })
}

/// The process the writers built here speak for.
const PROCESS: u32 = 0x5eed;

/// A writer for a subscription in `connection`'s form, deflated when `compressed`, carrying the twins of the frames it
/// skipped when `carry` (the cap is on), showing `series` (`None`: every series).
fn push_of(
    connection: BodyCodec,
    compressed: bool,
    carry: bool,
    series: Option<&[SeriesKeyWire]>,
) -> ObserverPush {
    let (codec, deflate) = ObserverPush::form(connection, compressed);
    ObserverPush {
        carry,
        codec,
        deflate,
        sent_twins_end: None,
        patching: Patching::default(),
        series: series.map(|keys| keys.iter().cloned().collect()),
        names: NamesOut::new(PROCESS, Arc::default()),
    }
}

/// `wire` in words (serialized outside every numbered scope), its order keys said through `sessions`: what two states
/// are compared by, since a state a reader rebuilt holds its keys in the reader's table and the publisher's in the core's.
fn words_in<S: vike_model::orders::client_id::OrderSessionsRead + ?Sized>(
    wire: &CoreSnapshotWire,
    sessions: &Arc<S>,
) -> Vec<u8> {
    vike_model::orders::client_id::with_order_table(sessions, || serde_json::to_vec(wire))
        .expect("a state serializes")
}

/// The publisher's state of a publish, in words ([`words_in`]).
fn published_words(published: &PublishedFrame) -> Vec<u8> {
    words_in(&published.wire, &published.sessions)
}

/// A state a reader rebuilt, in words ([`words_in`] through the reader's table).
fn read_words(wire: &CoreSnapshotWire) -> Vec<u8> {
    words_in(wire, &vike_tradehub_client::observe_decode::reader_sessions())
}

/// Every frame one write of a writer carries, decoded on `connection`, each handed to `receiver`: the state it rebuilt.
fn rebuild(
    receiver: &mut ObserveReceiver,
    bytes: &[u8],
    connection: BodyCodec,
) -> Option<Box<CoreSnapshotWire>> {
    let mut rest = bytes;
    let mut rebuilt = None;
    while !rest.is_empty() {
        let body = read_frame_raw(&mut rest).expect("a whole frame");
        match receiver.receive(decode_response(&body, connection).expect("decodes")) {
            Received::Snapshot(wire) => rebuilt = Some(wire),
            Received::Nothing => {}
            other => panic!("{connection:?}: {other:?}"),
        }
    }
    rebuilt
}

/// Step `node` into `cell` once, wait for the publisher to frame it and record its state, in words, under its sequence.
fn publish_recorded(
    cell: &ArcSwap<CoreSnapshot>,
    publisher: &PublisherHandle,
    node: &mut Synthetic,
    framed: &mut BTreeMap<u64, Vec<u8>>,
) {
    cell.store(Arc::new(node.step()));
    let deadline = Instant::now() + PATIENCE;
    loop {
        if let Some(latest) = publisher.latest_frame()
            && latest.wire.sequence == node.sequence
        {
            framed.insert(node.sequence, published_words(&latest));
            return;
        }
        assert!(Instant::now() < deadline, "the publisher never framed {}", node.sequence);
        thread::sleep(Duration::from_millis(2));
    }
}

/// Step `node` into `cell` `steps` times, one every `every`, and return its last sequence.
fn drive(cell: &ArcSwap<CoreSnapshot>, node: &mut Synthetic, steps: u64, every: Duration) -> u64 {
    for _ in 0..steps {
        cell.store(Arc::new(node.step()));
        thread::sleep(every);
    }
    node.sequence
}

/// Each state in `frames` a reader rebuilt is the publisher's own state of that publish, where it was recorded.
fn check(who: &str, frames: &[(Vec<u8>, CoreSnapshotWire)], framed: &BTreeMap<u64, Vec<u8>>) {
    for (_, wire) in frames {
        if let Some(expected) = framed.get(&wire.sequence) {
            assert_eq!(
                &read_words(wire),
                expected,
                "{who}: the rebuilt state of {} differs",
                wire.sequence
            );
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The properties.
// ---------------------------------------------------------------------------------------------

/// **With the cap on, a subscriber gets at most N frames a second, the LATEST state, and every recent event.** The node
/// publishes about a hundred times a second, one event each (its typed twin), and halts at the end; a four-a-second
/// subscriber is sent no more than the cap allows, its last frame is the node's last state (the halt, every fill in the
/// order registry), and every twin the node ever put in its 64-event ring reached it in some frame.
#[test]
fn the_cap_sends_at_most_n_frames_a_second_the_latest_state_and_every_event() {
    vike_log::test_init();
    let mut node = Synthetic::new(1, 10).with_twins();
    let cell = Arc::new(ArcSwap::from_pointee(node.step()));
    let (publisher, addr) =
        spawn_node(Arc::clone(&cell), ObserverStream { frames_per_second: 4, compression: false });
    let since = Instant::now();
    let mut capped = RawSubscriber::connect(addr, &asked(false, false));
    // The writer's own stamps of what it wrote this subscriber, by the address it writes to (`FRAMES_WRITTEN`).
    let to = capped.stream.local_addr().expect("the subscriber's address");
    let started = Instant::now();
    let reader = thread::spawn(move || {
        let mut frames: Vec<(Instant, CoreSnapshotWire)> = Vec::new();
        loop {
            let (_, wire) = capped.next();
            let halted = wire.trading_state == TradingState::Halted;
            frames.push((Instant::now(), wire));
            if halted {
                return frames;
            }
        }
    });
    let last = drive(&cell, &mut node, 300, Duration::from_millis(10));
    let publishing = started.elapsed();
    node.halted = true;
    cell.store(Arc::new(node.step()));
    let frames = reader.join().expect("the reader");

    // The pacing is read off the WRITER's stamps, the clock the cap decides on: when the reader read a frame says how
    // soon its thread got the CPU, and a reader woken late once read two frames 186 ms apart that were written 250 ms
    // apart (#3654's CI). The writer stamps a frame once its flush returns, so the reader can hold the last frame
    // before its stamp is in: wait for the stamps, never read them at the reader's return.
    let stamped = || -> Vec<Instant> {
        super::FRAMES_WRITTEN
            .lock()
            .expect("the stamps")
            .iter()
            .filter(|(peer, at)| *peer == to && *at >= since)
            .map(|(_, at)| *at)
            .collect()
    };
    let deadline = Instant::now() + PATIENCE;
    let mut written = stamped();
    while written.len() < frames.len() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(2));
        written = stamped();
    }
    assert!(written.len() >= frames.len(), "every frame read was written, and stamped");
    let within = written.iter().filter(|at| at.duration_since(started) <= publishing).count();
    let allowed = (publishing.as_secs_f64() * 4.0).ceil() as usize + 1;
    assert!(within <= allowed, "{within} frames in {publishing:?}, the cap allows {allowed}");
    assert!(within >= 2, "frames flowed: {within}");
    for pair in written.windows(2) {
        let gap = pair[1].duration_since(pair[0]);
        assert!(
            gap >= Duration::from_millis(250),
            "two frames written {gap:?} apart under a 250 ms cap"
        );
    }

    let (_, newest) = frames.last().expect("a frame");
    assert_eq!(newest.sequence, last + 1, "the last frame is the node's last state");
    assert_eq!(newest.trading_state, TradingState::Halted);
    let filled = newest
        .orders
        .iter()
        .filter(|o| o.status == vike_model::Named::Known(vike_model::OrderStatus::Filled))
        .count();
    assert_eq!(filled, node.orders.iter().filter(|o| o.status == OrderStatus::Filled).count());

    let twins: std::collections::HashSet<u64> = frames
        .iter()
        .flat_map(|(_, w)| w.recent_notes.iter().flatten().map(|t| t.sequence))
        .collect();
    let lost: Vec<u64> = (1..=node.sequence).filter(|n| !twins.contains(n)).collect();
    assert!(
        lost.is_empty(),
        "{} twins never reached the subscriber: {:?}",
        lost.len(),
        &lost[..lost.len().min(5)]
    );
    publisher.shutdown();
}

/// **With compression on, a subscriber that asked is sent compressed bodies that decode to the states one that did not
/// ask is sent plain.** The real client handle reads the same state.
#[test]
fn compression_reaches_only_a_subscriber_that_asked_and_decodes_to_the_same_frames() {
    vike_log::test_init();
    let mut node = Synthetic::new(4, 3);
    let cell = Arc::new(ArcSwap::from_pointee(node.step()));
    let (publisher, addr) =
        spawn_node(Arc::clone(&cell), ObserverStream { frames_per_second: 0, compression: true });
    let mut unasked = RawSubscriber::connect(addr, &asked(true, false));
    let mut asking = RawSubscriber::connect(addr, &asked(true, true));
    let handle = vike_tradehub_client::TradehubCoreHandle::connect(addr, OBSERVE_KEY)
        .expect("the real client");
    let last = drive(&cell, &mut node, 20, Duration::from_millis(20));

    let plain_frames = unasked.until(last);
    for (bytes, _) in &plain_frames {
        assert_eq!(bytes[4], b'{', "a subscriber that did not ask reads a plain body");
    }
    let by_sequence: BTreeMap<u64, CoreSnapshotWire> =
        plain_frames.into_iter().map(|(_, w)| (w.sequence, w)).collect();
    let compressed = asking.until(last);
    let mut compared = 0;
    for (bytes, wire) in &compressed {
        assert_eq!(
            bytes[4], COMPRESSED_BODY_MARKER,
            "a subscriber that asked reads a compressed body"
        );
        if let Some(plain) = by_sequence.get(&wire.sequence) {
            assert_eq!(wire, plain, "frame {} decodes to another state", wire.sequence);
            compared += 1;
        }
    }
    assert!(compared >= 1, "frames were compared");
    let deadline = Instant::now() + PATIENCE;
    while handle.snapshot().sequence != last {
        assert!(Instant::now() < deadline, "the client handle never read frame {last}");
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(*handle.snapshot(), by_sequence[&last], "the client handle reads the same state");
    publisher.shutdown();
}

/// The builder alone: with the cap off it carries nothing; with the cap on it carries the twins of a frame it skipped
/// ahead of the newest frame's twins, and only once.
#[test]
fn the_builder_carries_the_skipped_twins_only_under_the_cap() {
    let twin = |sequence| RecentNoteWire {
        sequence,
        kind: Some(vike_model::events::EventKind::OrderAccepted.into()),
        ..RecentNoteWire::default()
    };
    let wire = |sequence: u64, twins: &[u64]| {
        let mut wire = CoreSnapshotWire::empty();
        wire.sequence = sequence;
        wire.recent_notes = Some(twins.iter().map(|&n| twin(n)).collect());
        wire
    };
    let first = Arc::new(PublishedFrame::new(wire(1, &[1]), Arc::new(OrderSessions::default())));
    let later = Arc::new(PublishedFrame::new(wire(3, &[3, 4]), Arc::new(OrderSessions::default())));
    let numbers = |rebuilt: Option<Box<CoreSnapshotWire>>| -> Vec<u64> {
        let rebuilt = rebuilt.expect("a state");
        rebuilt.recent_notes.iter().flatten().map(|t| t.sequence).collect()
    };

    let mut off = push_of(BodyCodec::Json, false, false, None);
    let mut receiver = ObserveReceiver::default();
    let unasked =
        |_: Range<u64>| -> Vec<RecentNoteWire> { panic!("nothing is carried with the cap off") };
    let frame = off.frame(&first, unasked).expect("framed");
    assert_eq!(numbers(rebuild(&mut receiver, &frame, BodyCodec::Json)), [1]);
    let frame = off.frame(&later, unasked).expect("framed");
    assert_eq!(numbers(rebuild(&mut receiver, &frame, BodyCodec::Json)), [3, 4], "nothing carried");

    let mut capped = push_of(BodyCodec::Json, false, true, None);
    let mut receiver = ObserveReceiver::default();
    let missed = |twins: Range<u64>| twins.map(twin).collect::<Vec<_>>();
    let frame = capped.frame(&first, missed).expect("framed");
    assert_eq!(numbers(rebuild(&mut receiver, &frame, BodyCodec::Json)), [1]);
    let frame = capped.frame(&later, missed).expect("framed");
    assert_eq!(
        numbers(rebuild(&mut receiver, &frame, BodyCodec::Json)),
        [2, 3, 4],
        "the skipped twin rides ahead of the frame's twins"
    );
    let frame = capped.frame(&later, missed).expect("framed");
    assert_eq!(numbers(rebuild(&mut receiver, &frame, BodyCodec::Json)), [3, 4], "and only once");
}

/// The publisher's frame of `snap`, as `run_publisher` makes it.
fn published_of(snap: &CoreSnapshot) -> Arc<PublishedFrame> {
    Arc::new(PublishedFrame::new(
        publish::project(snap, None, &[]),
        vike_order_sessions::OrderSessions::of_face(&snap.order_sessions),
    ))
}

/// **Patches rebuild the very state a whole frame carries, value for value, over a long run.** Two thousand publishes of
/// a node whose four series close a bar every seven steps (the forming bar of each moving every step), whose orders
/// arrive and fill and whose position grows; the writer is handed one publish in `k` (`k` from 1 to 4, as the cap and
/// the newest skip), and after each frame the reader's rebuilt snapshot, in words, is the publisher's state of that
/// publish. After the first, every frame is a patch, and far smaller than the whole one. MUTATION PROOF: make
/// `observe_patch`'s typed diff skip the orders (or the closed bars) and this fails.
#[test]
fn patches_rebuild_the_very_state_a_whole_frame_carries_over_a_long_run() {
    let mut node = Synthetic::new(4, 7);
    let mut push = push_of(BodyCodec::Json, false, false, None);
    let mut receiver = ObserveReceiver::default();
    let (mut whole, mut patched, mut frames) = (0usize, 0usize, 0usize);
    for step in 0..2_000u64 {
        let snap = node.step();
        if !step.is_multiple_of(1 + step % 4) {
            continue;
        }
        let published = published_of(&snap);
        let frame = push.frame(&published, |_| Vec::new()).expect("framed");
        let body = read_frame_raw(&mut &frame[..]).expect("a whole frame");
        let response = decode_response(&body, BodyCodec::Json).expect("decodes");
        let Response::SnapshotPatch(sent) = &response else {
            panic!("not a patch frame: {response:?}")
        };
        if frames == 0 {
            assert_eq!(sent.base, None, "the first frame is whole");
            whole = frame.len();
        } else {
            assert_eq!(sent.base, Some(sent.frame - 1), "each patch names the frame before it");
            patched = patched.max(frame.len());
        }
        frames += 1;
        let Received::Snapshot(rebuilt) = receiver.receive(response) else {
            panic!("frame {frames} did not rebuild a state")
        };
        assert_eq!(
            read_words(&rebuilt),
            published_words(&published),
            "the rebuilt state of publish {} differs",
            snap.sequence
        );
    }
    assert!(frames > 500, "{frames} frames");
    assert!(
        patched * 10 < whole,
        "the largest patch frame {patched} B against the whole first frame of {whole} B"
    );
}

/// **A subscriber rebuilds the publisher's own state, and a gap brings a whole frame.** The reader drops one patch
/// unread, as a reader that missed it would: the next patch names a frame it does not hold, it asks for a whole frame,
/// and the node's next frame is whole.
#[test]
fn a_patched_subscriber_rebuilds_the_state_and_a_gap_brings_a_whole_frame() {
    vike_log::test_init();
    let mut node = Synthetic::new(3, 5);
    let cell = Arc::new(ArcSwap::from_pointee(node.step()));
    let (publisher, addr) = spawn_node(Arc::clone(&cell), ObserverStream::default());
    let mut patched = RawSubscriber::connect(addr, &asked(true, false));
    let mut framed: BTreeMap<u64, Vec<u8>> = BTreeMap::new();
    for _ in 0..5 {
        publish_recorded(&cell, &publisher, &mut node, &mut framed);
    }
    check("patched", &patched.until(node.sequence), &framed);
    assert_eq!(patched.patches.first(), Some(&None), "the first frame is whole");
    assert!(
        patched.patches[1..].iter().all(Option::is_some),
        "then patches: {:?}",
        patched.patches
    );

    patched.drop_next_patch = true;
    let before_gap = patched.patches.len();
    for _ in 0..8 {
        publish_recorded(&cell, &publisher, &mut node, &mut framed);
        thread::sleep(Duration::from_millis(30));
    }
    check("patched", &patched.until(node.sequence), &framed);
    let after_gap = &patched.patches[before_gap..];
    assert!(
        after_gap.iter().skip(1).any(Option::is_none),
        "the gap brought a whole frame: {after_gap:?}"
    );
    publisher.shutdown();
}

/// **A subscriber that comes after a spell with none is sent the current state whole, then patches, and a second one
/// beside it a stream of its own.** The node publishes to nobody first, so nothing is framed and no frame can be the base
/// of a patch nobody was sent; a subscriber then comes, and its first frame is whole and the node's state as it stands;
/// a second one comes later and starts whole too. Every state either rebuilds is the publisher's own state of that
/// publish, and after each one's first frame every frame is a patch.
#[test]
fn a_late_subscriber_is_sent_the_current_state_whole_then_patches_and_a_second_its_own_stream() {
    vike_log::test_init();
    let mut node = Synthetic::new(3, 5);
    let cell = Arc::new(ArcSwap::from_pointee(node.step()));
    let (publisher, addr) = spawn_node(Arc::clone(&cell), ObserverStream::default());
    drive(&cell, &mut node, 20, Duration::from_millis(5));
    thread::sleep(Duration::from_millis(100));
    assert!(publisher.latest_frame().is_none(), "nobody listens: nothing is framed");

    let mut framed: BTreeMap<u64, Vec<u8>> = BTreeMap::new();
    let mut first = RawSubscriber::connect(addr, &asked(false, false));
    let joined = first.next();
    assert_eq!(joined.1.sequence, node.sequence, "the state as it stands, not an older one");
    let latest = publisher.latest_frame().expect("framed for the subscriber");
    framed.insert(latest.wire.sequence, published_words(&latest));
    assert_eq!(framed.get(&joined.1.sequence), Some(&read_words(&joined.1)), "the joined state");
    for _ in 0..5 {
        publish_recorded(&cell, &publisher, &mut node, &mut framed);
    }
    check("first", &first.until(node.sequence), &framed);

    let mut second = RawSubscriber::connect(addr, &asked(false, false));
    let joined = second.next();
    assert_eq!(joined.1.sequence, node.sequence, "the second one's state as it stands");
    assert_eq!(framed.get(&joined.1.sequence), Some(&read_words(&joined.1)), "its joined state");
    for _ in 0..5 {
        publish_recorded(&cell, &publisher, &mut node, &mut framed);
    }
    for (who, subscriber) in [("first", &mut first), ("second", &mut second)] {
        check(who, &subscriber.until(node.sequence), &framed);
        assert_eq!(subscriber.patches.first(), Some(&None), "the first frame is whole");
        assert!(
            subscriber.patches[1..].iter().all(Option::is_some),
            "then patches: {:?}",
            subscriber.patches
        );
    }
    publisher.shutdown();
}

fn key(symbol: &str) -> SeriesKeyWire {
    SeriesKeyWire { venue: "binance".into(), symbol: symbol.into(), interval: "1m".into() }
}

/// **A subscription filters BARS and nothing else.** A reader that shows one series of three is sent that series' bars
/// and the other two by their keys with no bar, and its orders, fills, positions, events and trading state (a halt
/// included) are the very ones a reader of every series is sent beside it; saying it shows every series again brings
/// the whole state back, value for value.
#[test]
fn a_subscription_filters_the_bars_and_never_the_orders_fills_positions_or_halts() {
    vike_log::test_init();
    let mut node = Synthetic::new(3, 4).with_twins();
    let cell = Arc::new(ArcSwap::from_pointee(node.step()));
    let (publisher, addr) = spawn_node(Arc::clone(&cell), ObserverStream::default());
    let mut every = RawSubscriber::connect(addr, &asked(true, false));
    let shown = Request::SubscribeWith(ObserveSubscriptionWire {
        topics: vec![Topic::All],
        newest: true,
        compressed: false,
        series: Some(vec![key("SYMBOL1USDT")]),
    });
    let mut one = RawSubscriber::connect(addr, &shown);
    let mut framed = BTreeMap::new();
    for _ in 0..20 {
        publish_recorded(&cell, &publisher, &mut node, &mut framed);
    }
    node.halted = true;
    publish_recorded(&cell, &publisher, &mut node, &mut framed);

    let whole: BTreeMap<u64, CoreSnapshotWire> =
        every.until(node.sequence).into_iter().map(|(_, w)| (w.sequence, w)).collect();
    let (_, filtered) = one.until(node.sequence).pop().expect("a frame");
    let full = &whole[&filtered.sequence];
    assert_eq!(filtered.trading_state, TradingState::Halted, "the halt flows");
    assert_eq!(filtered.orders, full.orders, "every order and fill flows");
    assert_eq!(filtered.positions, full.positions, "the positions flow");
    assert_eq!(filtered.recent_notes, full.recent_notes, "the events flow");
    assert_eq!(filtered.venues, full.venues, "the accounts flow");
    let keys = |w: &CoreSnapshotWire| w.bars.iter().map(|s| s.symbol).collect::<Vec<_>>();
    assert_eq!(keys(&filtered), keys(full), "every series is still named");
    for (series, whole_series) in filtered.bars.iter().zip(&full.bars) {
        if series.symbol == "SYMBOL1USDT" {
            assert_eq!(series, whole_series, "the series shown carries its bars");
            assert_eq!(series.closed.len(), 300);
        } else {
            assert!(
                series.closed.is_empty() && series.forming.is_none(),
                "{} sends no bar",
                series.symbol
            );
        }
    }

    // Every series again: the next frame rebuilds the whole state.
    write_frame(&mut one.stream, &Request::ObserveSeries { series: None }).expect("say it");
    node.halted = false;
    for _ in 0..3 {
        publish_recorded(&cell, &publisher, &mut node, &mut framed);
        thread::sleep(Duration::from_millis(30));
    }
    let (_, again) = one.until(node.sequence).pop().expect("a frame");
    assert_eq!(
        Some(&read_words(&again)),
        framed.get(&again.sequence),
        "every series, value for value"
    );
    check("every", &every.until(node.sequence), &framed);
    publisher.shutdown();
}

/// **The measurement of a patch frame on a node up for hours** (a lane's, `--release --ignored --nocapture`): 16 series
/// of 300 bars and 2,000 ended orders (the CI box on 2026-11-19 held 2,023), the time a msgpack writer takes to build one
/// frame ([`ObserverPush::frame`]: the typed diff, in numbers), every series and one shown (the desktop's). Medians over
/// 200 publishes, the first (whole) frame not counted.
#[test]
#[ignore = "a measurement: a few seconds of framing; run on a lane with --release --nocapture"]
fn measure_patch_frame_build_with_ended_orders() {
    let mut node = Synthetic::new(16, 900).with_ended_orders(2_000);
    let published: Vec<Arc<PublishedFrame>> =
        (0..201).map(|_| published_of(&node.step())).collect();
    println!(
        "a patch frame, msgpack: 16 series x 300 bars, {} orders; median of 200, µs",
        published[0].wire.orders.len()
    );
    let one = [key("SYMBOL0USDT")];
    for (name, shown) in [("every series", None), ("one series shown", Some(&one[..]))] {
        let mut push = push_of(BodyCodec::Msgpack, false, false, shown);
        let (mut took, mut whole, mut bytes) = (Vec::new(), 0, 0);
        for (n, publish) in published.iter().enumerate() {
            let started = Instant::now();
            let frame = push.frame(publish, |_| Vec::new()).expect("framed");
            let elapsed = started.elapsed();
            if n == 0 {
                whole = frame.len();
            } else {
                took.push(elapsed);
                bytes = bytes.max(frame.len());
            }
        }
        took.sort();
        let median = took[took.len() / 2].as_secs_f64() * 1e6;
        println!("{name:<18} | {median:>8.1} µs | whole frame {whole} B | largest patch {bytes} B");
    }
}

/// **A msgpack reader rebuilds the very state a JSON reader rebuilds, over a long recorded run**: the run of
/// [`patches_rebuild_the_very_state_a_whole_frame_carries_over_a_long_run`] (two thousand publishes, one in `k` handed
/// to the writers), written by two writers per connection form (plain or compressed). After every frame each reader's
/// state, in words, is the publisher's state of that publish. A msgpack writer's body is msgpack or, compressed, msgpack
/// deflated behind its own magic, every frame, whole or patch; a JSON writer's is JSON or deflated JSON. MUTATION
/// PROOF: send a compressed msgpack subscriber the codec's LZ4 form, or deflate a JSON one behind the msgpack magic, and
/// this fails.
///
/// The writers share nothing but the publishes, so each runs on its own thread, handed every publish in order.
#[test]
fn msgpack_rebuilds_the_very_state_json_rebuilds_over_a_long_run() {
    let frames = std::thread::scope(|scope| {
        let mut lanes = Vec::new();
        for connection in [BodyCodec::Json, BodyCodec::Msgpack] {
            for compressed in [false, true] {
                let (lane, publishes) =
                    std::sync::mpsc::sync_channel::<(u64, Arc<PublishedFrame>)>(16);
                lanes.push(lane);
                scope.spawn(move || {
                    let mut push = push_of(connection, compressed, false, None);
                    let mut receiver = ObserveReceiver::default();
                    for (sequence, published) in publishes {
                        let frame = push.frame(&published, |_| Vec::new()).expect("framed");
                        let body = read_frame_raw(&mut &frame[..]).expect("a whole frame");
                        let form = BodyCodec::of(&body);
                        let deflated_msgpack = body.starts_with(&MSGPACK_DEFLATE_BODY_MAGIC);
                        let fits = match (connection, compressed) {
                            (BodyCodec::Json, false) => form == BodyCodec::Json && body[0] == b'{',
                            (BodyCodec::Json, true) => {
                                body[0] == COMPRESSED_BODY_MARKER && !deflated_msgpack
                            }
                            (_, false) => form == BodyCodec::Msgpack,
                            (_, true) => deflated_msgpack,
                        };
                        assert!(
                            fits,
                            "{connection:?} compressed={compressed}: a body opening {:?}",
                            &body[..4]
                        );
                        let response = decode_response(&body, connection).expect("decodes");
                        let Received::Snapshot(rebuilt) = receiver.receive(response) else {
                            panic!("{connection:?}: publish {sequence} rebuilt no state")
                        };
                        assert_eq!(
                            read_words(&rebuilt),
                            published_words(&published),
                            "{connection:?} compressed={compressed}: the rebuilt state of publish {sequence} differs",
                        );
                    }
                });
            }
        }
        let mut node = Synthetic::new(4, 7);
        let mut frames = 0;
        for step in 0..2_000u64 {
            let snap = node.step();
            if !step.is_multiple_of(1 + step % 4) {
                continue;
            }
            let published = published_of(&snap);
            for lane in &lanes {
                // A writer that panicked has hung up; the scope fails the test with its panic.
                let _ = lane.send((snap.sequence, Arc::clone(&published)));
            }
            frames += 1;
        }
        frames
    });
    assert!(frames > 500, "{frames} frames");
}

/// **Over a real stream, a JSON client and a msgpack client both hold the node's state.** Compression on: a JSON
/// subscription (a desktop of 2026-11-18's form) is written deflate; this build's subscriber (the same subscription in
/// msgpack) is written deflated msgpack; the real client handle speaks msgpack to this node. Every state each one reads
/// is the publisher's own state of that publish.
#[test]
fn over_a_real_stream_a_json_and_a_msgpack_client_both_hold_the_state() {
    vike_log::test_init();
    let mut node = Synthetic::new(3, 4);
    let cell = Arc::new(ArcSwap::from_pointee(node.step()));
    let compressed = ObserverStream { frames_per_second: 0, compression: true };
    let (publisher, addr) = spawn_node(Arc::clone(&cell), compressed);
    let mut json = RawSubscriber::connect(addr, &asked(true, true));
    let mut msgpack = RawSubscriber::connect_in(addr, &asked(true, true), BodyCodec::Msgpack);
    let handle = vike_tradehub_client::TradehubCoreHandle::connect(addr, OBSERVE_KEY)
        .expect("the real client");
    let mut framed: BTreeMap<u64, Vec<u8>> = BTreeMap::new();
    for _ in 0..20 {
        publish_recorded(&cell, &publisher, &mut node, &mut framed);
    }
    for (who, subscriber) in [("json", &mut json), ("msgpack", &mut msgpack)] {
        let frames = subscriber.until(node.sequence);
        assert!(frames.len() >= 2, "{who}: {} frames", frames.len());
        for (bytes, _) in &frames {
            let body = &bytes[4..];
            let deflated_msgpack = body.starts_with(&MSGPACK_DEFLATE_BODY_MAGIC);
            let fits = match who {
                "json" => body[0] == COMPRESSED_BODY_MARKER && !deflated_msgpack,
                _ => deflated_msgpack,
            };
            assert!(fits, "{who}: a body opening {:#04x}", body[0]);
        }
        check(who, &frames, &framed);
    }
    let deadline = Instant::now() + PATIENCE;
    while handle.snapshot().sequence != node.sequence {
        assert!(Instant::now() < deadline, "the handle never read {}", node.sequence);
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        Some(&read_words(&handle.snapshot())),
        framed.get(&node.sequence),
        "the client handle holds the node's state"
    );
    publisher.shutdown();
}

/// **Each request is answered in the form it came in, on one connection**: a msgpack `Snapshot` gets a msgpack frame of
/// the node's state, a JSON `Ping` after it the JSON `Pong` it always got, a msgpack `Ping` a msgpack one, an LZ4-form
/// `Snapshot` an LZ4 frame (and an LZ4-form `Ping` a plain msgpack `Pong`, which LZ4 would not shrink), and a
/// well-framed msgpack body that is no request a msgpack refusal, the connection kept.
#[test]
fn a_request_is_answered_in_the_codec_it_came_in() {
    vike_log::test_init();
    let mut node = Synthetic::new(1, 4);
    let cell = Arc::new(ArcSwap::from_pointee(node.step()));
    let (publisher, addr) = spawn_node(Arc::clone(&cell), ObserverStream::default());
    let mut stream = authed(addr);
    let ask = |stream: &mut TcpStream, codec: BodyCodec, request: &Request| {
        write_frame_as(stream, codec, request).expect("ask");
        read_frame_raw(stream).expect("an answer")
    };
    let body = ask(&mut stream, BodyCodec::Msgpack, &Request::Snapshot);
    assert_eq!(BodyCodec::of(&body), BodyCodec::Msgpack);
    let Ok(Response::SnapshotFrame(wire)) = decode_body(&body) else { panic!("not a frame") };
    assert_eq!(wire.sequence, node.sequence, "the node's state");
    let body = ask(&mut stream, BodyCodec::Json, &Request::Ping);
    assert_eq!(body, br#""Pong""#, "JSON, byte for byte as before");
    let body = ask(&mut stream, BodyCodec::Msgpack, &Request::Ping);
    assert_eq!(BodyCodec::of(&body), BodyCodec::Msgpack);
    assert_eq!(decode_body::<Response>(&body).ok(), Some(Response::Pong));
    // The thin-link form is answered in kind where LZ4 shrinks the answer.
    let body = ask(&mut stream, BodyCodec::MsgpackLz4, &Request::Snapshot);
    assert_eq!(BodyCodec::of(&body), BodyCodec::MsgpackLz4);
    let Ok(Response::SnapshotFrame(wire)) = decode_body(&body) else { panic!("not a frame") };
    assert_eq!(wire.sequence, node.sequence, "the node's state, in LZ4");
    let body = ask(&mut stream, BodyCodec::MsgpackLz4, &Request::Ping);
    assert_eq!(BodyCodec::of(&body), BodyCodec::Msgpack, "a Pong LZ4 cannot shrink");
    // `{"Bad": nil}`: a well-framed msgpack body naming no request.
    let mut bad = MSGPACK_BODY_MAGIC.to_vec();
    bad.extend_from_slice(&[0x81, 0xa3, b'B', b'a', b'd', 0xc0]);
    write_frame_raw(&mut stream, &bad).expect("write");
    let body = read_frame_raw(&mut stream).expect("a refusal");
    assert_eq!(BodyCodec::of(&body), BodyCodec::Msgpack);
    let refusal: Response = decode_body(&body).expect("decodes");
    assert!(matches!(&refusal, Response::Error(e) if e.contains("undecodable")), "{refusal:?}");
    let body = ask(&mut stream, BodyCodec::Json, &Request::Ping);
    assert_eq!(decode_body::<Response>(&body).ok(), Some(Response::Pong), "the connection kept");
    publisher.shutdown();
}

/// **The measurement** (a lane's, `--ignored --nocapture`): bytes a second to one subscriber of a synthetic node shaped
/// like the CI box's on 2026-11-18 (16 series of 300 one-minute bars, every forming bar moving, an event, an order every few
/// frames, about 15 frames a second), per settings rows and per client: every series and one series shown, each in JSON
/// (a desktop from before msgpack) and in msgpack (this build). Steady state: the first second (the whole first frame)
/// is not counted.
#[test]
#[ignore = "a measurement: about 30 s of a synthetic node at 15 frames a second; run on a lane with --nocapture"]
fn measure_observer_stream_bytes_per_second() {
    const WINDOW: Duration = Duration::from_secs(6);
    const WARM_UP: Duration = Duration::from_secs(1);
    let node = Arc::new(Mutex::new(Synthetic::new(16, 900)));
    let first = node.lock().expect("node").step();
    let cell = Arc::new(ArcSwap::from_pointee(first));
    let driving = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let driver = {
        let (node, cell, driving) = (Arc::clone(&node), Arc::clone(&cell), Arc::clone(&driving));
        thread::spawn(move || {
            while driving.load(std::sync::atomic::Ordering::Relaxed) {
                let snap = node.lock().expect("node").step();
                cell.store(Arc::new(snap));
                thread::sleep(Duration::from_millis(66));
            }
        })
    };
    let shown = Request::SubscribeWith(ObserveSubscriptionWire {
        topics: vec![Topic::All],
        newest: true,
        compressed: true,
        series: Some(vec![key("SYMBOL0USDT")]),
    });
    let clients: [(&str, Request, BodyCodec); 4] = [
        ("every series, JSON", asked(true, true), BodyCodec::Json),
        ("every series, msgpack", asked(true, true), BodyCodec::Msgpack),
        ("one series, JSON", shown.clone(), BodyCodec::Json),
        ("one series, msgpack", shown, BodyCodec::Msgpack),
    ];
    let rows = [
        ("defaults (both off)", ObserverStream::default()),
        ("cap 2/s", ObserverStream { frames_per_second: 2, compression: false }),
        ("cap 4/s", ObserverStream { frames_per_second: 4, compression: false }),
        ("compression on", ObserverStream { frames_per_second: 0, compression: true }),
        ("cap 2/s + compression", ObserverStream { frames_per_second: 2, compression: true }),
    ];
    let mut table = Vec::new();
    for (row, stream) in rows {
        let (publisher, addr) = spawn_node(Arc::clone(&cell), stream);
        let readers: Vec<_> = clients
            .iter()
            .map(|(client, subscribe, codec)| {
                let mut subscriber = RawSubscriber::connect_in(addr, subscribe, *codec);
                let client = *client;
                thread::spawn(move || {
                    let started = Instant::now();
                    let (mut counted, mut frames) = (0u64, 0u64);
                    loop {
                        let before = subscriber.bytes;
                        subscriber.next();
                        let at = started.elapsed();
                        if at > WARM_UP + WINDOW {
                            break;
                        }
                        if at >= WARM_UP {
                            counted += subscriber.bytes - before;
                            frames += 1;
                        }
                    }
                    let seconds = WINDOW.as_secs_f64();
                    (client, counted as f64 / seconds, frames as f64 / seconds)
                })
            })
            .collect();
        for reader in readers {
            let (client, rate, frames) = reader.join().expect("a reader");
            table.push(format!(
                "{row:<24} | {client:<34} | {rate:>12.0} B/s | {frames:>5.1} frames/s"
            ));
        }
        publisher.shutdown();
    }
    driving.store(false, std::sync::atomic::Ordering::Relaxed);
    driver.join().expect("the driver");
    println!("observer stream, synthetic node: 16 series x 300 bars, ~15 publishes/s");
    for line in table {
        println!("{line}");
    }
}

/// **The measurement of ONE publish** (a lane's, `--release --ignored --nocapture`), JSON against msgpack, on the
/// node of [`measure_observer_stream_bytes_per_second`] (16 series of 300 bars): the bytes and the time of each step a
/// publish costs, per form: JSON and deflated JSON (a desktop of 2026-11-18), msgpack, msgpack deflated (what this
/// stream sends a compressed msgpack subscriber) and the codec's LZ4 form of msgpack (what it does not, measured beside it
/// to say why). `whole frame`: a fresh writer's first frame of the publish in that form, in numbers; `reader's decode`: a
/// reader's decode of that whole frame; `patch`: a writer's frame of the next publish (the typed diff, the body) and the
/// reader's decode and apply of it. Medians over 100 publishes.
#[test]
#[ignore = "a measurement: a few seconds of framing; run on a lane with --release --nocapture"]
fn measure_bytes_and_time_per_publish() {
    let mut node = Synthetic::new(16, 900);
    let published: Vec<Arc<PublishedFrame>> =
        (0..201).map(|_| published_of(&node.step())).collect();
    let median = |mut runs: Vec<(Duration, usize)>| {
        runs.sort();
        let (time, bytes) = runs[runs.len() / 2];
        (time.as_secs_f64() * 1e6, bytes)
    };
    let timed = |run: &mut dyn FnMut() -> usize| {
        let started = Instant::now();
        let bytes = run();
        (started.elapsed(), bytes)
    };
    println!("one publish, synthetic node: 16 series x 300 bars (median of 100; µs, bytes)");
    // (the form written, the connection it is read on, whether it is deflated)
    let forms = [
        (BodyCodec::Json, BodyCodec::Json, false),
        (BodyCodec::Json, BodyCodec::Json, true),
        (BodyCodec::Msgpack, BodyCodec::Msgpack, false),
        (BodyCodec::Msgpack, BodyCodec::Msgpack, true),
        (BodyCodec::MsgpackLz4, BodyCodec::Msgpack, false),
    ];
    for (codec, connection, deflate) in forms {
        let fresh = || ObserverPush { codec, deflate, ..push_of(connection, false, false, None) };
        let (mut frame, mut decode) = (Vec::new(), Vec::new());
        for publish in &published[..100] {
            let mut whole = Vec::new();
            frame.push(timed(&mut || {
                whole = fresh().frame(publish, |_| Vec::new()).expect("framed").to_vec();
                whole.len() - 4
            }));
            decode.push(timed(&mut || {
                decode_response(&whole[4..], connection).expect("decodes");
                whole.len() - 4
            }));
        }
        let mut push = fresh();
        let mut receiver = ObserveReceiver::default();
        let (mut patch, mut apply) = (Vec::new(), Vec::new());
        for (n, publish) in published[100..].iter().enumerate() {
            let mut sent = Vec::new();
            let made = timed(&mut || {
                sent = push.frame(publish, |_| Vec::new()).expect("framed").to_vec();
                sent.len()
            });
            let applied = timed(&mut || {
                let response = decode_response(&sent[4..], connection).expect("decodes");
                assert!(matches!(receiver.receive(response), Received::Snapshot(_)));
                sent.len()
            });
            // The first frame of a stream is whole.
            if n > 0 {
                patch.push(made);
                apply.push(applied);
            }
        }
        let name = if deflate { format!("{codec:?}+deflate") } else { format!("{codec:?}") };
        let row = |what: &str, (microseconds, bytes): (f64, usize)| {
            println!("{name:<15} | {what:<30} | {bytes:>9} B | {microseconds:>9.1} µs");
        };
        row("whole frame", median(frame));
        row("reader's decode of the frame", median(decode));
        row("patch frame (diff, body)", median(patch));
        row("reader's decode and apply", median(apply));
    }
}

#[path = "observer_push_tests/fresh_table.rs"]
mod fresh_table;

#[path = "observer_push_tests/numbered.rs"]
#[cfg(test)]
mod numbered;
