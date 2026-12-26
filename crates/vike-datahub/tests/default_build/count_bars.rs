//! The strategy lane's TRADE-COUNT bars (`"<n>t"`, decision 0315) over a real socket and a real store: a scripted
//! venue's trades go through the real routing sink into the real recorder, and the bars a tradehub reads off the
//! wire (the seed's and each live close, each with its close) are the law (`vike_marketdata::TradeCountFold`) over
//! the trades the store holds, numbered from the first live-recorded trade: whenever the key is first asked (with
//! trades flowing while it is cut), after a datahub restart whose feed replays its tape, and with rows the recorder
//! dropped. Nothing is written under `interval=<n>t`. The fold's own module doc is
//! `crates/vike-datahub/src/strat/count_bars.rs`'s.
//!
//! A session that COUNTS the pair (a count key and a trade-hearing subscription of it) hears the pair's trades from the
//! fold, each immediately after the closes it makes, and every trade once (the last section): with the broker's trades
//! lane or a pump beside it, with two keys of one pair, a count key mounted and unmounted beside a live pump, a
//! reconnect of the recorder's feed, and no recorder at all.

use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use vike_data::{
    DataClient, DataClientBuilder, DataClientError, DataClientSink, DataClientSubscriptionId,
    HistoryStore, TimestampRange,
};
use vike_datahub::feeds::{
    DataClientBrokerHandle, DataClientBrokerHolder, DataClientBrokerSharing, FeedBroker,
};
use vike_datahub::server::{ServerLanes, ServerTimings, serve_with_lanes};
use vike_datahub::strat::{StrategyLane, StrategyLaneLimits, StrategyLaneTicksBuilder};
use vike_datahub::test_support::{authed_stream, eventually, exchange, keys};
use vike_datahub_client::proto::{Request, Response, STRATEGY_LANE_FRAME_CEILING_BYTES};
use vike_hub_protocol::auth::{HubKeys, Scope};
use vike_hub_protocol::frame::write_frame;
use vike_market_stream::frame::{read_capped, write_capped};
use vike_market_stream::market::DataClientStream;
use vike_market_stream::test_support::DirectOpener;
use vike_market_stream::wire::{
    StreamDown, StreamSubscriptionErrorKind, StreamUp, SubscriptionOperation,
};
use vike_marketdata::{Bar, Symbol, TickTrade, TradeCountFold};
use vike_model::{InstrumentKey, SeriesOrigin, StreamDelay, StreamLabel, StreamStatus, StreamWord};
use vike_store::{HistoryStoreDataFusion, RecorderConfig, RecorderHandle, RecorderSink};

/// A venue whose recorded trades were always single fills (`single_fills_since` names none), so the count has no floor.
const VENUE: &str = "bybit";
/// [`VENUE`] as a `HistoryStore` verb takes it.
const ORIGIN: SeriesOrigin = SeriesOrigin::venue(vike_model::Venue::Bybit);
const SYMBOL: &str = "BTCUSDT.P";
/// Seven trades a bar: a few hundred trades make dozens of bars, every one under `START_BARS`, so the seed carries
/// every bar since the origin and the wire's bars are the law's whole list.
const N: u32 = 7;
const INTERVAL: &str = "7t";
const BASE_MS: i64 = 1_790_000_000_000;

fn trade_keys() -> HubKeys {
    keys().with_trade(b"datahub-count-bars-key".to_vec())
}

/// Trade `i` of the script: three to a millisecond (a millisecond holds several fills), prices and sizes that vary.
fn trade(i: i64) -> TickTrade {
    trade_at(BASE_MS, i)
}

/// [`trade`] from `base_ms`.
fn trade_at(base_ms: i64, i: i64) -> TickTrade {
    TickTrade {
        timestamp: base_ms + i / 3,
        local_timestamp: 0,
        price: 100.0 + (i % 17) as f64 * 0.5,
        size: 1.0 + (i % 5) as f64,
        is_buyer_maker: i % 2 == 0,
        symbol: Default::default(),
    }
}

/// The venue: a client that starts every subscription and keeps the sink it was built with, which is the broker's
/// routing sink, so a trade sent through it is a venue's emission.
struct Venue;

impl DataClient for Venue {
    fn subscribe_bars(
        &mut self,
        _: vike_marketdata::Symbol,
        _: vike_marketdata::interval::BarInterval,
    ) -> Result<DataClientSubscriptionId, DataClientError> {
        Err(DataClientError::Unsupported("no venue serves count candles"))
    }
    fn subscribe_quotes(&mut self, _: Symbol) -> Result<DataClientSubscriptionId, DataClientError> {
        Ok(DataClientSubscriptionId(1))
    }
    fn subscribe_trades(&mut self, _: Symbol) -> Result<DataClientSubscriptionId, DataClientError> {
        Ok(DataClientSubscriptionId(2))
    }
    fn subscribe_book(&mut self, _: Symbol) -> Result<DataClientSubscriptionId, DataClientError> {
        Ok(DataClientSubscriptionId(3))
    }
    fn unsubscribe(&mut self, _: DataClientSubscriptionId) {}
    fn shutdown(&mut self) {}
}

/// One datahub process over `store`: the recorder (and a live-bar recorder beside it, which must be handed no count
/// bar), the broker holding `SYMBOL`'s trades for the recorder (its recording profile's hold), the strategy lane with
/// its count bars, the server.
struct Datahub {
    venue: &'static str,
    addr: SocketAddr,
    /// The routing sink the venue's client was built with.
    feed: Arc<dyn DataClientSink>,
    rec: Arc<RecorderSink>,
    recorder: RecorderHandle,
    bars: RecorderHandle,
    /// The recording profile's hold of `SYMBOL`'s trades, and its id.
    profile: DataClientBrokerHandle,
    profile_id: DataClientSubscriptionId,
}

fn datahub(
    store: &Arc<HistoryStoreDataFusion>,
    config: RecorderConfig,
    retention: Option<u32>,
) -> Datahub {
    datahub_on(VENUE, store, config, retention)
}

fn datahub_on(
    venue: &'static str,
    store: &Arc<HistoryStoreDataFusion>,
    config: RecorderConfig,
    retention: Option<u32>,
) -> Datahub {
    datahub_with(venue, store, config, retention, None, true)
}

/// [`datahub_on`] with a tick pump table for the sessions (`ticks`) and, `recorded` false, a broker that is handed no
/// trade recorder: a process whose recorder takes no trades, which no count key can be served by.
fn datahub_with(
    venue: &'static str,
    store: &Arc<HistoryStoreDataFusion>,
    config: RecorderConfig,
    retention: Option<u32>,
    ticks: Option<StrategyLaneTicksBuilder>,
    recorded: bool,
) -> Datahub {
    let built: Arc<Mutex<Option<Arc<dyn DataClientSink>>>> = Arc::default();
    let into = Arc::clone(&built);
    let builder: DataClientBuilder = Box::new(
        move |_venue: &str,
              sink: Arc<dyn DataClientSink>|
              -> Result<Box<dyn DataClient + Send>, String> {
            *into.lock().unwrap() = Some(sink);
            Ok(Box::new(Venue))
        },
    );
    let broker = FeedBroker::new(builder, |_| DataClientBrokerSharing::Shared);
    let (sink, recorder) = RecorderSink::spawn(Arc::clone(store), config).expect("the recorder");
    broker.attach_sink(DataClientBrokerHolder::Rec, Arc::clone(&sink) as Arc<dyn DataClientSink>);
    if recorded {
        broker.attach_trade_recorder(Arc::clone(&sink));
    }
    let mut profile = broker.handle(DataClientBrokerHolder::Rec, venue);
    let profile_id = profile
        .subscribe_trades(Symbol::new(SYMBOL))
        .expect("the recorder holds the pair's trades");
    let feed = built.lock().unwrap().clone().expect("the venue's client was built");
    let hub =
        StrategyLane::new(broker, vec![venue.to_string()], ticks, StrategyLaneLimits::PRODUCTION);
    let bar_config = RecorderConfig {
        record_bars: true,
        max_age: Duration::from_millis(10),
        ..RecorderConfig::default()
    };
    let (bar_sink, bars) =
        RecorderSink::spawn(Arc::clone(store), bar_config).expect("bar recorder");
    hub.attach_bar_recorder(bar_sink);
    hub.attach_count_bars(Arc::clone(store), retention);
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = listener.local_addr().expect("addr");
    let served = Arc::clone(store) as Arc<dyn HistoryStore + Send + Sync>;
    let lanes = ServerLanes { strat: Some(hub), ..ServerLanes::default() };
    thread::spawn(move || {
        let timings = ServerTimings::PRODUCTION;
        let _ = serve_with_lanes(
            listener,
            served,
            None,
            Some(trade_keys()),
            None,
            None,
            lanes,
            None,
            timings,
        );
    });
    Datahub { venue, addr, feed, rec: sink, recorder, bars, profile, profile_id }
}

impl Datahub {
    fn send(&self, trades: impl IntoIterator<Item = TickTrade>) {
        let key = InstrumentKey::new(
            vike_model::Venue::from_word(self.venue).expect("a venue word"),
            SYMBOL,
        );
        for t in trades {
            self.feed.trade(key, t);
        }
    }

    /// Say the venue's trades stream of `symbol` is labelled `delay` (the routing sink withholds a delayed or frozen
    /// stream from the recorder).
    fn label(&self, symbol: &str, delay: StreamDelay) {
        self.feed.data_delay(self.venue, symbol, StreamWord::Lane(StreamLabel::Trades), delay);
    }

    /// Stop both recorders: every trade the writer took has been folded, its closes handed to the sessions.
    fn stop(self) {
        self.recorder.shutdown();
        self.bars.shutdown();
    }
}

/// A recorder that flushes every few rows, so stored parts (and the origin) exist early and a flush can land
/// between a cut and the store read after it.
fn chatty() -> RecorderConfig {
    RecorderConfig { max_rows: 20, ..RecorderConfig::default() }
}

fn open_store(dir: &Path) -> Arc<HistoryStoreDataFusion> {
    Arc::new(HistoryStoreDataFusion::open(dir).expect("store"))
}

fn wait_for_origin(store: &HistoryStoreDataFusion) {
    eventually(Duration::from_secs(10), "the first live part", || {
        store.trade_origin(VENUE, SYMBOL).ok().flatten().is_some()
    });
}

// ---- the tradehub side --------------------------------------------------------------------------------------

fn session(addr: SocketAddr) -> TcpStream {
    session_on(addr, VENUE)
}

fn session_on(addr: SocketAddr, venue: &str) -> TcpStream {
    let mut s = authed_stream(addr, &trade_keys(), Scope::Trade);
    let open = Request::StrategyOpen { venue: venue.to_string(), network: None };
    match exchange(&mut s, &open) {
        Response::StrategyOpened { .. } => {}
        other => panic!("expected StrategyOpened, got {other:?}"),
    }
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    s
}

fn ask(s: &mut TcpStream, sid: u64, symbol: &str) {
    let op = SubscriptionOperation::Bars {
        symbol: symbol.to_string(),
        interval: vike_marketdata::interval::BarInterval::from_word(INTERVAL).expect("an interval"),
    };
    write_frame(s, &StreamUp::Subscribe { sid, op, class: None }).expect("a client frame writes");
}

/// One server frame, in either body (the lane's ticks are keyed binary; a name the key bound reads as
/// `vike_market_stream::keyed::key_name`).
fn down(s: &mut TcpStream) -> StreamDown {
    vike_hub_protocol::frame::read_frame_raw_capped(s, STRATEGY_LANE_FRAME_CEILING_BYTES)
        .and_then(|body| vike_market_stream::binary_ticks::decode_stream_down(&body))
        .expect("a server frame reads")
}

/// What the wire carried of the key: the seed's bars and closes, then each live close; every time bar's frame (none
/// carries a close) would fail the test.
#[derive(Default)]
struct Wire {
    bars: Vec<Bar>,
    closes: Vec<i64>,
    acked: bool,
    /// The statuses told on the key's own stream word, in order.
    statuses: Vec<StreamStatus>,
}

/// Read frames into `wire` until `done` says so, or fail after 20 s. A refusal fails the test.
fn read_into(s: &mut TcpStream, wire: &mut Wire, done: impl Fn(&Wire) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done(wire) {
        assert!(Instant::now() < deadline, "the wire carried {} bars and stopped", wire.bars.len());
        if let Err(err) = take(wire, down(s)) {
            panic!("refused: {err:?}");
        }
    }
}

/// Ask `SYMBOL`'s bars until an ask is acked, each under a sid of its own, reading what comes into `wire`. A NOT-NOW
/// refusal is asked again, as the tradehub asks again on its next pass: the recorder's writer did not reach the cut
/// inside the datahub's budget, which a loaded box's store commits can make it miss. Any other refusal fails the test,
/// and so do six not-nows in a row (a minute of budgets: a stuck writer, not a slow one).
fn ask_until_acked(s: &mut TcpStream, wire: &mut Wire) {
    for sid in 1..=6 {
        ask(s, sid, SYMBOL);
        while !wire.acked {
            let Err(err) = take(wire, down(s)) else { continue };
            match err.into_live_error("datahub") {
                DataClientError::NotNow(why) => {
                    eprintln!("ask {sid} refused not-now, asked again: {why}");
                    break;
                }
                other => panic!("refused: {other:?}"),
            }
        }
        if wire.acked {
            return;
        }
    }
    panic!("six asks were refused not-now");
}

/// Take one frame into `wire`; a refusal is handed back.
fn take(wire: &mut Wire, frame: StreamDown) -> Result<(), StreamSubscriptionErrorKind> {
    match frame {
        StreamDown::SubscribeOk { .. } => wire.acked = true,
        StreamDown::SubscribeError { err, .. } => return Err(err),
        StreamDown::Seed { interval, bars, closes, .. } => {
            assert_eq!(interval.to_string(), INTERVAL);
            assert_eq!(bars.len(), closes.len(), "a count seed carries a close per bar");
            wire.bars.extend(bars);
            wire.closes.extend(closes);
        }
        StreamDown::BarClose { interval, bar, close_ms, .. } => {
            assert_eq!(interval.to_string(), INTERVAL);
            wire.bars.push(bar);
            wire.closes.push(close_ms.expect("a count bar's close rides beside it"));
        }
        StreamDown::Status { stream, status, .. } => {
            if stream.to_string() == INTERVAL {
                wire.statuses.push(status);
            }
        }
        StreamDown::Heartbeat => {}
        other => panic!("unexpected frame: {other:?}"),
    }
    Ok(())
}

/// The law over every trade the store holds, numbered from the series' origin: the bars a backtest folds.
fn law(store: &HistoryStoreDataFusion) -> (Vec<Bar>, Vec<i64>) {
    let origin = store.trade_origin(VENUE, SYMBOL).expect("origin read").expect("an origin");
    let rows = store.scan_trades(ORIGIN, SYMBOL, TimestampRange::all()).expect("the stored trades");
    assert_eq!(
        rows.first().map(|t| t.timestamp),
        Some(origin),
        "every stored trade was recorded live"
    );
    TradeCountFold::from_trades(&rows, N, 0)
}

/// Every path under `root` that names an `interval=` of a count word.
fn count_partitions(root: &Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut dirs = vec![root.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.strip_prefix("interval=").is_some_and(|w| w.ends_with('t')) {
                found.push(path.display().to_string());
            }
            if path.is_dir() {
                dirs.push(path);
            }
        }
    }
    found
}

fn assert_the_wire_is_the_law(wire: &Wire, store: &HistoryStoreDataFusion, at_least: usize) {
    let (bars, closes) = law(store);
    assert!(bars.len() >= at_least, "the script makes {at_least} bars or more: {}", bars.len());
    assert_eq!(
        wire.bars.len(),
        bars.len(),
        "the seed and the live closes are every bar of the law"
    );
    assert_eq!(wire.bars, bars, "bar for bar, bit for bit");
    assert_eq!(wire.closes, closes, "each bar with its own close");
}

// ---- the tests ----------------------------------------------------------------------------------------------

/// **Asked while trades flow, the live bars ARE the law over the stored rows.** The key is first asked after the
/// tape has a live origin and with rows still buffered; a second thread keeps the venue emitting while the key is
/// cut and seeded (a flush every twenty rows, so a flush can land between the cut and the store read; an ask refused
/// not-now, the writer short of the cut inside its budget, is asked again as the tradehub would). Whatever the
/// interleaving, every trade is folded exactly once: the wire's seed and closes are the law's every bar. And no
/// count bar was stored: no `interval=7t` anywhere under the root.
#[test]
fn bars_asked_while_trades_flow_are_the_law_over_the_stored_rows_and_none_is_stored() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = open_store(dir.path());
    let hub = datahub(&store, chatty(), None);
    hub.send((0..250).map(trade));
    wait_for_origin(&store);
    let mut s = session(hub.addr);
    let feed = Arc::clone(&hub.feed);
    let flowing = thread::spawn(move || {
        let key = InstrumentKey::new(vike_model::Venue::Bybit, SYMBOL);
        for i in 250..400 {
            feed.trade(key, trade(i));
            if i % 10 == 0 {
                thread::sleep(Duration::from_millis(1));
            }
        }
    });
    // The ack first: the recorder must not stop before the key is cut.
    let mut wire = Wire::default();
    ask_until_acked(&mut s, &mut wire);
    flowing.join().expect("the venue thread");
    hub.send((400..600).map(trade));
    hub.stop();
    let want = law(&store).0.len();
    read_into(&mut s, &mut wire, |w| w.bars.len() >= want);
    assert_the_wire_is_the_law(&wire, &store, 80);
    assert_eq!(
        count_partitions(dir.path()),
        Vec::<String>::new(),
        "a count series is never stored"
    );
}

/// **A datahub restart**: the next process's fold is seeded from the store, its feed's replay of the tape is
/// counted by neither the store nor the fold, and its bars are still the law over every stored row, the first
/// process's included.
#[test]
fn after_a_datahub_restart_the_bars_continue_the_one_count() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = open_store(dir.path());
    let first = datahub(&store, chatty(), None);
    first.send((0..230).map(trade));
    wait_for_origin(&store);
    let mut s = session(first.addr);
    ask_until_acked(&mut s, &mut Wire::default());
    first.send((230..300).map(trade));
    first.stop();
    drop(s);

    let second = datahub(&store, chatty(), None);
    // The restarted feed warms up with the tape's last trades, then goes on.
    second.send((260..300).map(trade));
    second.send((300..330).map(trade));
    let mut s = session(second.addr);
    let mut wire = Wire::default();
    ask_until_acked(&mut s, &mut wire);
    second.send((330..470).map(trade));
    second.stop();
    let want = law(&store).0.len();
    read_into(&mut s, &mut wire, |w| w.bars.len() >= want);
    assert_the_wire_is_the_law(&wire, &store, 60);
    let rows = store.scan_trades(ORIGIN, SYMBOL, TimestampRange::all()).expect("stored");
    assert_eq!(rows.len(), 470, "the replay added no row");
}

/// **A row the recorder drops is counted by neither**: a recorder trade queue 64 rows deep drops trades of a burst
/// (counted by the recorder, never written, never handed the fold), and the bars on the wire are still the law over
/// the rows the store holds.
#[test]
fn a_row_the_recorder_drops_is_counted_by_neither_engine() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = open_store(dir.path());
    // The trade queue's share of `channel_cap` is an eighth (`vike_store`'s queues by kind): 64 slots.
    let narrow = RecorderConfig { channel_cap: 512, max_rows: 50, ..RecorderConfig::default() };
    let hub = datahub(&store, narrow, None);
    hub.send((0..60).map(trade));
    wait_for_origin(&store);
    let mut s = session(hub.addr);
    let mut wire = Wire::default();
    ask_until_acked(&mut s, &mut wire);
    hub.send((60..20_060).map(trade));
    let dropped = hub.recorder.dropped();
    hub.stop();
    assert!(dropped > 0, "the burst overran the channel");
    let want = law(&store).0.len();
    read_into(&mut s, &mut wire, |w| w.bars.len() >= want);
    assert_the_wire_is_the_law(&wire, &store, 1);
}

/// Ask `symbol`'s count bars and read the refusal, in its class and words.
fn refused(s: &mut TcpStream, sid: u64, symbol: &str) -> String {
    ask(s, sid, symbol);
    loop {
        match down(s) {
            // the id rides beside the text: put it back, as the stream engine does
            StreamDown::SubscribeError { err, refusal_id, .. } => {
                return format!("{:?}", err.with_refusal_id(refusal_id));
            }
            StreamDown::Heartbeat | StreamDown::Status { .. } => {}
            other => panic!("expected a refusal, got {other:?}"),
        }
    }
}

/// **Refused by name**: a pair whose trades stream the recorder is withheld (labelled delayed), a pair recorded but
/// with no live part yet, and every key of a process whose maintenance prunes trades.
#[test]
fn a_key_no_fold_can_serve_is_refused_by_name() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = open_store(dir.path());
    let hub = datahub(&store, RecorderConfig::default(), None);
    let mut s = session(hub.addr);
    hub.label("ETHUSDT.P", StreamDelay::Delayed { lag_ms: None });
    let not_recorded = refused(&mut s, 1, "ETHUSDT.P");
    assert!(not_recorded.contains("datahub.count_bars.not_recorded"), "{not_recorded}");
    assert!(not_recorded.starts_with("Unsupported"), "no retry mends it: {not_recorded}");
    let no_tape = refused(&mut s, 2, SYMBOL);
    assert!(no_tape.contains("datahub.count_bars.no_live_tape"), "{no_tape}");
    // A not-now, worded for a client that predates the class (this one never asked for the refusal frame).
    assert!(!no_tape.starts_with("Unsupported"), "the recorder's first flush mends it: {no_tape}");
    hub.stop();

    let pruning = datahub(&store, RecorderConfig::default(), Some(30));
    let mut s = session(pruning.addr);
    let pruned = refused(&mut s, 1, SYMBOL);
    assert!(pruned.contains("datahub.trade_ordinal.trades_pruned"), "{pruned}");
    pruning.stop();
}

/// **A close leaves on its `n`th trade's own sink call, never after a writer flush.** The recorder's writer is held
/// inside a flush (its free-space check blocks until let go); the venue keeps sending, and the key's bars still close
/// on the wire while the writer is held. Let go, the store catches up and the bars are the law over it.
#[test]
fn a_close_leaves_on_the_venues_thread_while_the_writer_is_held_in_a_flush() {
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let entered = Arc::new(AtomicBool::new(false));
    let (held, inside) = (Arc::clone(&gate), Arc::clone(&entered));
    let floor: Arc<dyn Fn() -> Option<String> + Send + Sync> = Arc::new(move || {
        let (hold, wake) = &*held;
        let mut hold = hold.lock().unwrap();
        while *hold {
            inside.store(true, Ordering::SeqCst);
            hold = wake.wait(hold).unwrap();
        }
        None
    });
    let config =
        RecorderConfig { max_rows: 5, write_floor: Some(floor), ..RecorderConfig::default() };
    let dir = tempfile::tempdir().expect("tempdir");
    let store = open_store(dir.path());
    let hub = datahub(&store, config, None);
    hub.send((0..30).map(trade));
    wait_for_origin(&store);
    let mut s = session(hub.addr);
    let mut wire = Wire::default();
    ask_until_acked(&mut s, &mut wire);
    read_into(&mut s, &mut wire, |w| !w.bars.is_empty());
    // Hold the writer at its next flush: five rows make one.
    *gate.0.lock().unwrap() = true;
    hub.send((30..40).map(trade));
    eventually(Duration::from_secs(10), "the writer held in a flush", || {
        entered.load(Ordering::SeqCst)
    });
    let before = wire.bars.len();
    hub.send((40..70).map(trade));
    read_into(&mut s, &mut wire, |w| w.bars.len() >= before + 4);
    assert!(*gate.0.lock().unwrap(), "the closes came while the writer was still held");
    *gate.0.lock().unwrap() = false;
    gate.1.notify_all();
    hub.stop();
    let want = law(&store).0.len();
    read_into(&mut s, &mut wire, |w| w.bars.len() >= want);
    assert_the_wire_is_the_law(&wire, &store, 9);
}

/// **The recorder follows a counted pair, and says when it cannot record it.** Once the key is live, the recording
/// profile letting the pair go does not stop its trades being recorded: the store keeps every one and the bars are
/// still the law. A trades stream labelled delayed, which the recorder is withheld, is told to the key's session as a
/// `GapStart` on its own word, and real time again as `Live`: a stopped count series is never silent.
#[test]
fn a_counted_pair_stays_recorded_when_the_profile_lets_it_go_and_a_withheld_one_is_said() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = open_store(dir.path());
    let mut hub = datahub(&store, chatty(), None);
    hub.send((0..100).map(trade));
    wait_for_origin(&store);
    let mut s = session(hub.addr);
    let mut wire = Wire::default();
    ask_until_acked(&mut s, &mut wire);
    let id = hub.profile_id;
    hub.profile.unsubscribe(id);
    hub.send((100..200).map(trade));
    hub.label(SYMBOL, StreamDelay::Delayed { lag_ms: None });
    read_into(&mut s, &mut wire, |w| {
        w.statuses.iter().any(|st| matches!(st, StreamStatus::GapStart { .. }))
    });
    hub.label(SYMBOL, StreamDelay::RealTime);
    read_into(&mut s, &mut wire, |w| {
        w.statuses
            .iter()
            .any(|st| matches!(st, StreamStatus::Live { gap_started_timestamp_ms: Some(_) }))
    });
    hub.stop();
    let rows = store.scan_trades(ORIGIN, SYMBOL, TimestampRange::all()).expect("stored");
    assert_eq!(rows.len(), 200, "the pair stayed recorded after the profile let it go");
    let want = law(&store).0.len();
    read_into(&mut s, &mut wire, |w| w.bars.len() >= want);
    assert_the_wire_is_the_law(&wire, &store, 25);
}

/// **A first ask that fails after its cut takes its follower back.** Binance's USDⓈ-M tape before its single-fill
/// floor is aggregated, so the store refuses to count it by name AFTER the key is cut; the recorder is left with no
/// follower, and every later trade of the pair goes out with no tap.
///
/// The key is asked once the writer has STORED the whole tape: one [`chatty`] part, its buffer then empty, so the
/// cut's marker is the writer's next message and the refusal is the store's. Asked while the writer still had parts
/// to commit, a loaded box let it miss the datahub's cut budget, and the ask was refused not-now, before its cut.
#[test]
fn a_first_ask_that_fails_after_its_cut_leaves_no_follower_behind() {
    // Before `BINANCE_USDM_SINGLE_FILLS_SINCE` (2026-08-02T22:16:00.572Z).
    const AGGREGATED_MS: i64 = 1_780_000_000_000;
    let tape = chatty().max_rows;
    let dir = tempfile::tempdir().expect("tempdir");
    let store = open_store(dir.path());
    let hub = datahub_on("binance", &store, chatty(), None);
    hub.send((0..tape).map(|i| trade_at(AGGREGATED_MS, i as i64)));
    let origin = SeriesOrigin::venue(vike_model::Venue::Binance);
    eventually(Duration::from_secs(10), "the writer stored the whole tape", || {
        store.scan_trades(origin, SYMBOL, TimestampRange::all()).is_ok_and(|r| r.len() == tape)
    });
    let mut s = session_on(hub.addr, "binance");
    let aggregated = refused(&mut s, 1, SYMBOL);
    assert!(aggregated.contains("data.trade_ordinal.aggregated"), "{aggregated}");
    assert_eq!(hub.rec.follows(), 0, "the failed ask's follower was taken back");
    hub.send((tape..2 * tape).map(|i| trade_at(AGGREGATED_MS, i as i64)));
    assert_eq!(hub.rec.follows(), 0);
    hub.stop();
}

// ---- a counting session's trades: the fold's, each right after the closes it makes ----------------------------------

/// A trade as this section compares it: time, price, size and side (a trade carries no id; the script's differ).
type Print = (i64, f64, f64, bool);

fn print(t: &TickTrade) -> Print {
    (t.timestamp, t.price, t.size, t.is_buyer_maker)
}

/// One thing a session's wire carried after a count key's seed: a count bar's close (its key's word, the bar, its
/// close) or a trade.
#[derive(Debug, Clone, PartialEq)]
enum Heard {
    Close(String, Bar, i64),
    Trade(Print),
}

/// What a session's wire carried: the sids acked, each count seed (its word and bars), and every close and trade, in
/// order.
#[derive(Default)]
struct Tape {
    acked: Vec<u64>,
    seeds: Vec<(String, Vec<Bar>)>,
    heard: Vec<Heard>,
}

impl Tape {
    fn heard_trade(&self, t: &TickTrade) -> bool {
        self.heard.contains(&Heard::Trade(print(t)))
    }
}

/// Read frames into `tape` until `done`, or fail after 20 s. A refusal is handed back.
fn read_tape(
    s: &mut TcpStream,
    tape: &mut Tape,
    done: impl Fn(&Tape) -> bool,
) -> Result<(), StreamSubscriptionErrorKind> {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done(tape) {
        assert!(Instant::now() < deadline, "the wire stopped after {} frames", tape.heard.len());
        match down(s) {
            StreamDown::SubscribeOk { sid, .. } => tape.acked.push(sid),
            StreamDown::SubscribeError { err, .. } => return Err(err),
            StreamDown::Seed { interval, bars, .. } => {
                tape.seeds.push((interval.to_string(), bars))
            }
            StreamDown::BarClose { interval, bar, close_ms, .. } => {
                let close = close_ms.expect("a count bar's close rides beside it");
                tape.heard.push(Heard::Close(interval.to_string(), bar, close));
            }
            StreamDown::Trade { trade, .. } => tape.heard.push(Heard::Trade(print(&trade))),
            StreamDown::Status { .. } | StreamDown::Delay { .. } | StreamDown::Heartbeat => {}
            other => panic!("unexpected frame: {other:?}"),
        }
    }
    Ok(())
}

/// Subscribe `op` under `sid` and read until it is acked; a refusal fails the test.
fn subscribe(s: &mut TcpStream, tape: &mut Tape, sid: u64, op: SubscriptionOperation) {
    write_frame(s, &StreamUp::Subscribe { sid, op, class: None }).expect("a client frame writes");
    if let Err(err) = read_tape(s, tape, |t| t.acked.contains(&sid)) {
        panic!("refused: {err:?}");
    }
}

/// Ask `SYMBOL`'s `interval` bars until an ask is acked, under sids from `first`, a not-now asked again as
/// [`ask_until_acked`] does: the sid acked.
fn count_until_acked(s: &mut TcpStream, tape: &mut Tape, first: u64, interval: &str) -> u64 {
    for sid in first..first + 6 {
        let op = SubscriptionOperation::Bars {
            symbol: SYMBOL.to_string(),
            interval: vike_marketdata::interval::BarInterval::from_word(interval)
                .expect("an interval"),
        };
        write_frame(s, &StreamUp::Subscribe { sid, op, class: None })
            .expect("a client frame writes");
        let Err(err) = read_tape(s, tape, |t| t.acked.contains(&sid)) else { return sid };
        match err.into_live_error("datahub") {
            DataClientError::NotNow(why) => {
                eprintln!("ask {sid} refused not-now, asked again: {why}")
            }
            other => panic!("refused: {other:?}"),
        }
    }
    panic!("six asks were refused not-now");
}

fn trades_op() -> SubscriptionOperation {
    SubscriptionOperation::Trades { symbol: SYMBOL.to_string() }
}

/// Every stored trade of the pair, the first of them the series' origin (each numbered from 0 by the law).
fn stored(store: &HistoryStoreDataFusion) -> Vec<TickTrade> {
    let rows = store.scan_trades(ORIGIN, SYMBOL, TimestampRange::all()).expect("the stored trades");
    let origin = store.trade_origin(VENUE, SYMBOL).expect("origin read").expect("an origin");
    assert_eq!(
        rows.first().map(|t| t.timestamp),
        Some(origin),
        "every stored trade was recorded live"
    );
    rows
}

/// What a session that counts the pair by `keys` (each `(word, n, its first live bar)`, in the order they were
/// mounted) hears of stored rows `span`, by the law over every stored row: at each row, the close of each key's bar it
/// ends, then the row itself.
fn law_heard(
    rows: &[TickTrade],
    span: std::ops::Range<usize>,
    keys: &[(&str, u32, usize)],
) -> Vec<Heard> {
    let laws: Vec<_> =
        keys.iter().map(|&(_, n, _)| TradeCountFold::from_trades(rows, n, 0)).collect();
    let mut out = Vec::new();
    for i in span {
        for (&(word, n, first), (bars, closes)) in keys.iter().zip(&laws) {
            let n = n as usize;
            if (i + 1) % n == 0 && (i + 1) / n > first {
                let b = (i + 1) / n - 1;
                out.push(Heard::Close(word.to_string(), bars[b].clone(), closes[b]));
            }
        }
        out.push(Heard::Trade(print(&rows[i])));
    }
    out
}

/// **A session that counts a pair hears each bar close immediately before its closing trade, and every trade once**,
/// through the real path: the venue's trades go through the real routing sink to the session's broker trades lane
/// (dropped there: the session counts the pair) and to the real recorder, whose follower closes the bars and hands
/// each trade on after the closes it made. Three trades a millisecond put a bar edge at every place in a
/// millisecond's burst. After the seed, the wire is, trade by trade, the law over the stored rows: the order
/// `crates/vike-simulator/tests/parity/count_trade_hook_live_parity.rs` proves the live core reads as the tick lane.
#[test]
fn a_counting_session_hears_each_close_just_before_its_closing_trade_and_every_trade_once() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = open_store(dir.path());
    let hub = datahub(&store, chatty(), None);
    hub.send((0..250).map(trade));
    wait_for_origin(&store);
    let mut s = session(hub.addr);
    let mut tape = Tape::default();
    count_until_acked(&mut s, &mut tape, 1, INTERVAL);
    subscribe(&mut s, &mut tape, 10, trades_op());
    hub.send((250..600).map(trade));
    hub.stop();
    read_tape(&mut s, &mut tape, |t| t.heard_trade(&trade(599))).expect("no refusal");
    let rows = stored(&store);
    assert_eq!(rows.len(), 600);
    let (bars, _) = TradeCountFold::from_trades(&rows, N, 0);
    assert_eq!(
        tape.seeds,
        [(INTERVAL.to_string(), bars[..35].to_vec())],
        "the bars before row 250"
    );
    assert_eq!(tape.heard, law_heard(&rows, 250..600, &[(INTERVAL, N, 35)]));
}

/// **Two count keys of one pair share its one follower**, the second cut inside it (`RecorderSink::cut_trades`) while
/// the venue keeps trading: a trade that ends a bar of both is handed on after both closes, in the order the keys
/// were mounted, every trade still once; and the second key's bars, seed and live closes, are its law's newest.
#[test]
fn two_count_keys_of_a_pair_close_in_one_follower_before_their_closing_trade() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = open_store(dir.path());
    let hub = datahub(&store, chatty(), None);
    hub.send((0..250).map(trade));
    wait_for_origin(&store);
    let mut s = session(hub.addr);
    let mut tape = Tape::default();
    count_until_acked(&mut s, &mut tape, 1, INTERVAL);
    subscribe(&mut s, &mut tape, 10, trades_op());
    let feed = Arc::clone(&hub.feed);
    let flowing = thread::spawn(move || {
        let key = InstrumentKey::new(vike_model::Venue::Bybit, SYMBOL);
        for i in 250..400 {
            feed.trade(key, trade(i));
            if i % 10 == 0 {
                thread::sleep(Duration::from_millis(1));
            }
        }
    });
    count_until_acked(&mut s, &mut tape, 20, "3t");
    flowing.join().expect("the venue thread");
    hub.send((400..600).map(trade));
    assert_eq!(hub.rec.follows(), 1, "one follower for the pair");
    hub.stop();
    read_tape(&mut s, &mut tape, |t| t.heard_trade(&trade(599))).expect("no refusal");
    let rows = stored(&store);
    let (threes, _) = TradeCountFold::from_trades(&rows, 3, 0);
    let seed = &tape.seeds.iter().find(|(word, _)| word == "3t").expect("the 3t seed").1;
    let last = threes.iter().position(|b| Some(b) == seed.last()).expect("a law bar");
    assert_eq!(seed[..], threes[last + 1 - seed.len()..=last], "the seed is the law's newest");
    let keys = [(INTERVAL, N, 35), ("3t", 3, last + 1)];
    assert_eq!(tape.heard, law_heard(&rows, 250..600, &keys));
}

/// A fake gatewayhub stream peer behind the session's tick pump: it acks each `Ticks` subscription on key 1 and writes
/// the trades the test hands it, in order.
struct Pump {
    addr: SocketAddr,
    out: Arc<Mutex<Option<TcpStream>>>,
    sequence: AtomicU64,
}

impl Pump {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr");
        let out: Arc<Mutex<Option<TcpStream>>> = Arc::default();
        let into = Arc::clone(&out);
        thread::spawn(move || {
            let Ok((socket, _)) = listener.accept() else { return };
            let mut reader = socket.try_clone().expect("the pump's socket");
            *into.lock().unwrap() = Some(socket);
            while let Ok(frame) = read_capped::<_, StreamUp>(&mut reader, 64 * 1024) {
                if let StreamUp::Subscribe { sid, .. } = frame {
                    let mut out = into.lock().unwrap();
                    let socket = out.as_mut().expect("the pump's socket");
                    let _ = write_capped(socket, &StreamDown::SubscribeOk { sid, k: 1 }, 1 << 20);
                }
            }
        });
        Self { addr, out, sequence: AtomicU64::new(0) }
    }

    fn table(&self) -> StrategyLaneTicksBuilder {
        let addr = self.addr.to_string();
        Box::new(
            move |venue: &str, sink: Arc<dyn DataClientSink>| -> Result<DataClientStream, String> {
                DataClientStream::new(DirectOpener(addr.clone()), venue, sink)
                    .map_err(|e| e.to_string())
            },
        )
    }

    fn send(&self, trade: TickTrade) {
        let mut out = self.out.lock().unwrap();
        let socket = out.as_mut().expect("the pump is dialled");
        let sequence = self.sequence.fetch_add(1, Ordering::Relaxed) + 1;
        write_capped(socket, &StreamDown::Trade { k: 1, sequence, trade }, 1 << 20)
            .expect("the pump writes");
    }
}

/// **A count key mounted and unmounted beside a live pump hands no trade twice**, and loses only the rest of each
/// switch's own millisecond (`crates/vike-datahub/src/strat/trade_gate.rs`'s module doc). The session hears its
/// pump's trades; a count key mounted after trade 148 (the second of its millisecond) switches the pair to its fold,
/// whose 149 (the same millisecond) is dropped and whose 150 on is handed on, each after the closes it made, while the
/// pump's are dropped; the key unmounted after 199 switches back, the pump's 200 (199's millisecond) dropped and its
/// 201 on handed on. Both feeds carry the same script, each switch made with both at the same trade.
#[test]
fn a_count_key_mounted_and_unmounted_beside_a_live_pump_hands_no_trade_twice() {
    let pump = Pump::start();
    let dir = tempfile::tempdir().expect("tempdir");
    let store = open_store(dir.path());
    let hub = datahub_with(VENUE, &store, chatty(), None, Some(pump.table()), true);
    hub.send((0..100).map(trade));
    wait_for_origin(&store);
    let mut s = session(hub.addr);
    let mut tape = Tape::default();
    let ticks = SubscriptionOperation::Ticks { symbol: SYMBOL.to_string() };
    subscribe(&mut s, &mut tape, 1, ticks);
    let both = |span: std::ops::Range<i64>| {
        for i in span {
            pump.send(trade(i));
            hub.send([trade(i)]);
        }
    };
    both(100..149);
    read_tape(&mut s, &mut tape, |t| t.heard_trade(&trade(148))).expect("no refusal");
    let count = count_until_acked(&mut s, &mut tape, 2, INTERVAL);
    both(149..200);
    read_tape(&mut s, &mut tape, |t| t.heard_trade(&trade(199))).expect("no refusal");
    write_frame(&mut s, &StreamUp::Unsubscribe { sid: count }).expect("a client frame writes");
    // A subscription after the unsubscribe, acked: the session's reader has taken the unsubscribe.
    let quotes = SubscriptionOperation::Quotes { symbol: SYMBOL.to_string() };
    subscribe(&mut s, &mut tape, 30, quotes);
    both(200..300);
    read_tape(&mut s, &mut tape, |t| t.heard_trade(&trade(299))).expect("no refusal");
    hub.stop();
    let rows = stored(&store);
    assert_eq!(rows.len(), 300);
    let pumped = |span: std::ops::Range<i64>| span.map(|i| Heard::Trade(print(&trade(i))));
    let mut want: Vec<Heard> = pumped(100..149).collect();
    want.extend(law_heard(&rows, 150..200, &[(INTERVAL, N, 0)]));
    want.extend(pumped(201..300));
    assert_eq!(tape.heard, want);
}

/// **A reconnect of the recorder's feed hands the counting session no trade twice.** The venue's link drops (a
/// `GapStart` on its trades lane), the trades of the outage never come, and back up (`Live`) the feed replays its
/// last trades before going on: the replay is taken by neither the store nor the fold (the writer's one replay rule),
/// so the session hears each stored trade once, the outage a gap in its trades as in the store, and each close still
/// right before its closing trade.
#[test]
fn a_reconnect_of_the_recorders_feed_hands_the_counting_session_no_trade_twice() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = open_store(dir.path());
    let hub = datahub(&store, chatty(), None);
    hub.send((0..250).map(trade));
    wait_for_origin(&store);
    let mut s = session(hub.addr);
    let mut tape = Tape::default();
    count_until_acked(&mut s, &mut tape, 1, INTERVAL);
    subscribe(&mut s, &mut tape, 10, trades_op());
    hub.send((250..400).map(trade));
    let lane = StreamWord::Lane(StreamLabel::Trades);
    let down_at = BASE_MS + 133;
    hub.feed.stream_status(
        VENUE,
        SYMBOL,
        lane,
        StreamStatus::GapStart { at_timestamp_ms: down_at },
    );
    let up = StreamStatus::Live { gap_started_timestamp_ms: Some(down_at) };
    hub.feed.stream_status(VENUE, SYMBOL, lane, up);
    // 400..420 fell into the outage; back up, the feed warms up with its last twenty trades, then goes on.
    hub.send((380..400).map(trade));
    hub.send((420..600).map(trade));
    hub.stop();
    read_tape(&mut s, &mut tape, |t| t.heard_trade(&trade(599))).expect("no refusal");
    let rows = stored(&store);
    assert_eq!(rows.len(), 580, "the replay added no row");
    assert_eq!(tape.heard, law_heard(&rows, 250..580, &[(INTERVAL, N, 35)]));
}

/// **A count key with no recorder behind it stays refused, and the pair's trades stay the feed's**: a process whose
/// broker hands its recorder no trades refuses the key by name, and the session's trades lane is handed every trade
/// as before.
#[test]
fn a_count_key_with_no_recorder_is_refused_and_the_trades_stay_the_feeds() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = open_store(dir.path());
    let hub = datahub_with(VENUE, &store, RecorderConfig::default(), None, None, false);
    let mut s = session(hub.addr);
    let mut tape = Tape::default();
    subscribe(&mut s, &mut tape, 1, trades_op());
    let not_recorded = refused(&mut s, 2, SYMBOL);
    assert!(not_recorded.contains("datahub.count_bars.not_recorded"), "{not_recorded}");
    hub.send((0..50).map(trade));
    read_tape(&mut s, &mut tape, |t| t.heard_trade(&trade(49))).expect("no refusal");
    let want: Vec<Heard> = (0..50).map(|i| Heard::Trade(print(&trade(i)))).collect();
    assert_eq!(tape.heard, want);
    hub.stop();
}
