//! Bybit on the one market-data engine: its reader, its routes, its messages and its decoders; then, through the
//! engine over a fake bybit socket (the engine's own connections, placement and books; a scripted venue that answers a
//! subscribe with its ack and each book topic's snapshot), frames routed by their own topic and a gap that re-seeds
//! only its own book.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde_json::json;
use vike_bridge_core::data_client::bus::client::{DataClientBusClient, DataClientBusClientVenue};
use vike_bridge_core::data_client::bus::engine::{
    DataClientBusDial, DataClientBusEngine, DataClientBusFrame, DataClientBusHolder,
    DataClientBusHolderEvent, DataClientBusLease, DataClientBusStream, DataClientBusVenue,
};
use vike_bridge_core::data_client::bus::seed::{DataClientBusPriority, reseed_phase_ms};
use vike_bridge_core::data_client::event::DataClientEvent;
use vike_bridge_core::websocket_session::market::WebsocketSessionMarketStream;
use vike_bridge_core::websocket_session::user::WebsocketSessionUserError;
use vike_data::market_data_limits::MarketDataClass;
use vike_data::{DataClient, DataClientSink, RecordingSink, SinkCall};
use vike_marketdata::Symbol;
use vike_marketdata::interval::BarInterval;
use vike_model::StreamStatus;
use vike_venues::venue_urls::VenueUrls;

use super::*;

const SPOT: &str = "wss://stream.bybit.com/v5/public/spot";
const LINEAR: &str = "wss://stream.bybit.com/v5/public/linear";
const INVERSE: &str = "wss://stream.bybit.com/v5/public/inverse";

fn bus() -> BybitBus {
    crate::history::kept_list_for_tests();
    BybitBus::new(&VenueUrls::seed("bybit")).expect("the seed holds bybit's public rows")
}

/// Every event `frame` decodes to on `stream`.
fn decoded(stream: DataClientBusStream, frame: &str) -> Vec<DataClientEvent> {
    let mut out = Vec::new();
    bus().decode(&stream, &mut None, frame, &mut |event, _| out.push(event));
    out
}

/// An `orderbook` frame of `topic`: one bid at 60000.0 of `qty`, one ask, sequence `u`.
fn book(topic: &str, typ: &str, u: u64, qty: &str) -> String {
    json!({
        "topic": topic, "type": typ, "ts": 1_794_153_423_421_i64,
        "data": {"s": "X", "b": [["60000.0", qty]], "a": [["60000.1", "4"]], "u": u, "seq": u}
    })
    .to_string()
}

/// A data frame names its own `topic`; an acknowledgement and both pong shapes (bybit's v5 "Connect" page) are the
/// connection's; a refused subscribe and junk name no stream.
#[test]
fn a_frame_names_its_own_topic() {
    let bus = bus();
    for topic in [
        "orderbook.50.BTCUSDT",
        "orderbook.1.ETHUSDT",
        "publicTrade.ETHUSDT",
        "kline.1.BTCUSD",
        "tickers.BTCUSDT",
    ] {
        let frame = book(topic, "delta", 2, "1");
        assert_eq!(bus.frame_stream(&frame), DataClientBusFrame::Stream(topic.into()), "{frame}");
    }
    for control in [
        r#"{"success":true,"ret_msg":"","conn_id":"x","req_id":"","op":"subscribe"}"#,
        r#"{"success":true,"ret_msg":"pong","conn_id":"0970e817-426e-429a-a679-ff7f55e0b16a","op":"ping"}"#,
        r#"{"req_id":"","op":"pong","args":["1675418560633"],"conn_id":"x"}"#,
    ] {
        assert_eq!(bus.frame_stream(control), DataClientBusFrame::Control, "{control}");
    }
    let refused = r#"{"success":false,"ret_msg":"error:handler not found","conn_id":"x","req_id":"","op":"subscribe"}"#;
    assert_eq!(bus.frame_stream(refused), DataClientBusFrame::Unnamed);
    assert_eq!(bus.frame_stream("not json"), DataClientBusFrame::Unnamed);
}

/// **Every stream rides the socket of the book its user name's KEPT row names, under its own topic** (decisions 0231
/// and 0290): a wrong-host subscription is answered `handler not found` and streams nothing. The perpetual `BTCUSDT.P`
/// is the LINEAR book's `BTCUSDT`, the pair `BTCUSDT` the spot book's, `BTCUSD.P` and `BTCUSD_261225` the inverse
/// book's `BTCUSD` and `BTCUSDZ26`; a name with no kept row is no stream, refused in words, never the linear socket
/// (BYB-6). The dial is the socket alone: every topic is a message.
#[test]
fn every_stream_rides_its_books_socket_under_its_topic() {
    use DataClientBusStream::{Bars, Book, Mark, ShallowBook, Top, Trades};
    let bus = bus();
    let one = BarInterval::from_word("1m").expect("1m");
    let (perp, inverse) = (Symbol::new("BTCUSDT.P"), Symbol::new("BTCUSD.P"));
    for (stream, route, name) in [
        (Book(perp), LINEAR, "orderbook.200.BTCUSDT"),
        (ShallowBook(perp), LINEAR, "orderbook.50.BTCUSDT"),
        (Top(perp), LINEAR, "orderbook.1.BTCUSDT"),
        (Trades(perp), LINEAR, "publicTrade.BTCUSDT"),
        (Bars(perp, one), LINEAR, "kline.1.BTCUSDT"),
        (Mark(perp), LINEAR, "tickers.BTCUSDT"),
        (ShallowBook(inverse), INVERSE, "orderbook.50.BTCUSD"),
        (Mark(inverse), INVERSE, "tickers.BTCUSD"),
        (Trades(Symbol::new("BTCUSDT")), SPOT, "publicTrade.BTCUSDT"),
        (Top(Symbol::new("DOGEUSDT")), SPOT, "orderbook.1.DOGEUSDT"),
        (ShallowBook(Symbol::new("BTCUSDC.P")), LINEAR, "orderbook.50.BTCPERP"),
        (ShallowBook(Symbol::new("ETHUSDT_261106")), LINEAR, "orderbook.50.ETHUSDT-06NOV26"),
        (ShallowBook(Symbol::new("BTCUSD_261225")), INVERSE, "orderbook.50.BTCUSDZ26"),
    ] {
        let wire = bus.wire(&stream).expect("routed");
        assert_eq!((wire.route.as_str(), wire.name.as_str()), (route, name), "{stream:?}");
    }
    for unplaced in ["XYZ", "BTCUSDZ26", "DOGEUSDT.S"] {
        let why =
            bus.wire(&ShallowBook(Symbol::new(unplaced))).expect_err("no kept row: no stream");
        assert!(why.text().contains(unplaced), "{why}");
    }
    assert_eq!(bus.dial_url(LINEAR, &["orderbook.50.BTCUSDT"]), LINEAR);
    assert!(bus.refuse_bars("7m").is_err(), "no interval code for 7m");
    assert!(bus.refuse_bars("1h").is_ok());
}

/// Every topic joins and leaves an open connection by bybit's one message shape, several in one message.
#[test]
fn the_in_place_messages_name_their_topics() {
    let bus = bus();
    let parsed = |f: String| serde_json::from_str::<serde_json::Value>(&f).expect("JSON");
    assert_eq!(
        parsed(bus.subscribe_frame(&["orderbook.50.BTCUSDT", "publicTrade.BTCUSDT"], 7)),
        json!({"op": "subscribe", "args": ["orderbook.50.BTCUSDT", "publicTrade.BTCUSDT"]})
    );
    assert_eq!(
        parsed(bus.unsubscribe_frame(&["kline.1.BTCUSDT"], 8)),
        json!({"op": "unsubscribe", "args": ["kline.1.BTCUSDT"]})
    );
}

/// Each class decodes its own frames: the level-1 top straight into a quote from its two levels (exact bits, no
/// grid), a one-sided top into nothing; every print of a trade frame; a kline into a bar its `confirm` closes; a
/// `tickers` snapshot into its funding and its mark, and a delta that moves only the mark into the mark alone.
#[test]
fn each_class_decodes_its_frames() {
    let symbol = Symbol::new("ETHUSDT.P");
    let top = r#"{"topic":"orderbook.1.ETHUSDT","type":"snapshot","ts":1794153423421,"data":{"s":"ETHUSDT","b":[["3012.34","12.5"]],"a":[["3012.35","3.1"]],"u":12345,"seq":678},"cts":1794153423419}"#;
    match decoded(DataClientBusStream::Top(symbol), top).as_slice() {
        [DataClientEvent::Quote(q)] => {
            assert_eq!(
                (q.bid.to_bits(), q.ask.to_bits()),
                (3012.34_f64.to_bits(), 3012.35_f64.to_bits())
            );
            assert_eq!((q.bid_size, q.ask_size, q.timestamp), (12.5, 3.1, 1_794_153_423_421));
        }
        other => panic!("one quote: {other:?}"),
    }
    let one_sided = r#"{"topic":"orderbook.1.ETHUSDT","type":"snapshot","ts":1,"data":{"s":"ETHUSDT","b":[["3012.34","12.5"]],"a":[],"u":1,"seq":1}}"#;
    assert!(decoded(DataClientBusStream::Top(symbol), one_sided).is_empty());

    let trades = r#"{"topic":"publicTrade.ETHUSDT","type":"snapshot","ts":2,"data":[{"T":1,"s":"ETHUSDT","S":"Buy","v":"0.5","p":"3012.3"},{"T":2,"s":"ETHUSDT","S":"Sell","v":"0.25","p":"3012.2"}]}"#;
    match decoded(DataClientBusStream::Trades(symbol), trades).as_slice() {
        [DataClientEvent::Trades(prints)] => {
            assert_eq!(prints.iter().map(|t| t.timestamp).collect::<Vec<_>>(), [1, 2]);
            assert!(!prints[0].is_buyer_maker && prints[1].is_buyer_maker);
        }
        other => panic!("every print: {other:?}"),
    }

    let kline = r#"{"topic":"kline.1.ETHUSDT","data":[{"start":1700000060000,"open":"1","close":"2","high":"3","low":"0.5","volume":"8","confirm":true}],"ts":1,"type":"snapshot"}"#;
    let bars = DataClientBusStream::Bars(symbol, BarInterval::from_word("1m").expect("1m"));
    match decoded(bars, kline).as_slice() {
        [DataClientEvent::Bar(k)] => assert!(k.closed && k.bar.close == 2.0),
        other => panic!("one bar: {other:?}"),
    }

    let snapshot = r#"{"topic":"tickers.ETHUSDT","type":"snapshot","data":{"symbol":"ETHUSDT","markPrice":"3012.3","fundingIntervalHour":"8","nextFundingTime":"1794153600000","fundingRate":"0.0001"},"cs":1,"ts":1794153423421}"#;
    let mark_only = r#"{"topic":"tickers.ETHUSDT","type":"delta","data":{"symbol":"ETHUSDT","markPrice":"3012.4"},"cs":2,"ts":1794153423821}"#;
    let bus = bus();
    let mut out = Vec::new();
    for frame in [snapshot, mark_only] {
        let mark = DataClientBusStream::Mark(symbol);
        bus.decode(&mark, &mut None, frame, &mut |event, _| out.push(event));
    }
    match out.as_slice() {
        [DataClientEvent::Funding(f), DataClientEvent::Mark(m), DataClientEvent::Mark(m2)] => {
            assert_eq!(
                (f.symbol.as_str(), f.rate),
                ("ETHUSDT.P", 0.0001),
                "filed under the holder's name"
            );
            assert_eq!((m.px, m2.px), (3012.3, 3012.4));
        }
        other => panic!("a funding and two marks: {other:?}"),
    }
}

/// An `orderbook.1.ETHUSDT` frame as the venue spells it (`topic` first): `typ`, sequence `u` (its `ts` too), and the
/// levels of each side (`""`: an empty side).
fn top(typ: &str, u: u64, bids: &str, asks: &str) -> String {
    format!(
        r#"{{"topic":"orderbook.1.ETHUSDT","type":"{typ}","ts":{u},"data":{{"s":"ETHUSDT","b":[{bids}],"a":[{asks}],"u":{u},"seq":{u}}},"cts":{u}}}"#
    )
}

/// Every quote one bus decodes from `frames` on one top stream, in order, as `(ts, bid, bid size, ask, ask size)`; the
/// same frames with their keys reordered (the typed scan declines them, the `Value` decode reads them) answer the same.
fn top_quotes(frames: &[String]) -> Vec<(i64, f64, f64, f64, f64)> {
    let run = |frames: Vec<String>| {
        let (bus, mut quotes) = (bus(), Vec::new());
        let (top, mut state) = (DataClientBusStream::Top(Symbol::new("ETHUSDT.P")), None);
        for frame in frames {
            bus.decode(&top, &mut state, &frame, &mut |e, _| {
                if let DataClientEvent::Quote(q) = e {
                    quotes.push((q.timestamp, q.bid, q.bid_size, q.ask, q.ask_size));
                }
            });
        }
        quotes
    };
    let scanned = run(frames.to_vec());
    let reordered = frames
        .iter()
        .map(|f| serde_json::from_str::<serde_json::Value>(f).expect("JSON").to_string())
        .collect();
    assert_eq!(scanned, run(reordered), "the Value decode answers the same");
    scanned
}

/// **A repeated `u` is no quote**: bybit pushes a level-1 book unchanged for 3 s again with the SAME `u` (its v5
/// "Orderbook" page). A new `u` is a quote only when it changed the top.
#[test]
fn a_repeated_u_is_no_quote() {
    let (bid, ask) = (r#"["100.0","1"]"#, r#"["100.5","2"]"#);
    let quotes = top_quotes(&[
        top("snapshot", 10, bid, ask),
        top("snapshot", 10, bid, ask),
        top("delta", 10, r#"["100.0","0"]"#, ""),
        top("snapshot", 11, bid, ask),
        top("snapshot", 12, r#"["100.0","3"]"#, ask),
    ]);
    assert_eq!(quotes, [(10, 100.0, 1.0, 100.5, 2.0), (12, 100.0, 3.0, 100.5, 2.0)]);
}

/// **A delta moves only the side it names, and a size of 0 removes that side's level**: a delta naming the bid alone
/// keeps the held ask; a 0 at the held ask's price empties that side (one-sided: no quote); a 0 at another price is
/// not the held level; the next live ask makes the top two-sided again.
#[test]
fn a_delta_moves_only_the_side_it_names() {
    let quotes = top_quotes(&[
        top("snapshot", 1, r#"["100.0","1"]"#, r#"["100.5","2"]"#),
        top("delta", 2, r#"["100.1","4"],["100.0","0"]"#, ""),
        top("delta", 3, "", r#"["100.6","0"]"#),
        top("delta", 4, "", r#"["100.5","0"]"#),
        top("delta", 5, r#"["100.2","5"]"#, ""),
        top("delta", 6, "", r#"["100.4","7"]"#),
    ]);
    let quoted =
        [(1, 100.0, 1.0, 100.5, 2.0), (2, 100.1, 4.0, 100.5, 2.0), (6, 100.2, 5.0, 100.4, 7.0)];
    assert_eq!(quotes, quoted);
}

/// **A snapshot resets the held top**, a `u` that went back included (bybit's `u`=1 is a service restart's snapshot):
/// its empty side is empty, never the side a delta left.
#[test]
fn a_snapshot_resets_the_held_top() {
    let quotes = top_quotes(&[
        top("snapshot", 1, r#"["100.0","1"]"#, r#"["100.5","2"]"#),
        top("delta", 2, r#"["100.1","4"]"#, ""),
        top("snapshot", 3, "", r#"["100.5","2"]"#),
        top("delta", 4, r#"["100.2","1"]"#, ""),
        top("snapshot", 1, r#"["99.0","1"]"#, r#"["99.5","2"]"#),
    ]);
    assert_eq!(
        quotes,
        [
            (1, 100.0, 1.0, 100.5, 2.0),
            (2, 100.1, 4.0, 100.5, 2.0),
            (4, 100.2, 1.0, 100.5, 2.0),
            (1, 99.0, 1.0, 99.5, 2.0),
        ]
    );
}

/// **A delta before any snapshot, or with a `u` that went back, is a gap**: the top is dropped and nothing is quoted
/// until the next snapshot seeds it again (the stream's own seed, as a `Resubscribe` book's).
#[test]
fn a_gap_waits_for_the_next_snapshot() {
    let (bid, ask) = (r#"["100.0","1"]"#, r#"["100.5","2"]"#);
    let quotes = top_quotes(&[
        top("delta", 5, bid, ask),
        top("delta", 6, r#"["100.1","1"]"#, ""),
        top("snapshot", 7, bid, ask),
        top("delta", 6, r#"["100.2","1"]"#, ""),
        top("delta", 8, r#"["100.3","1"]"#, ask),
        top("snapshot", 9, bid, ask),
    ]);
    assert_eq!(quotes, [(7, 100.0, 1.0, 100.5, 2.0), (9, 100.0, 1.0, 100.5, 2.0)]);
}

/// The connections run on the timings they always did: every class pings with [`KEEPALIVE`] on the venue's pump row
/// and no per-session frame (the engine writes the subscribes); a BOOK connection takes the depth row's 30 s
/// dead-socket watchdog and its fixed 3 s backoff; the books' freshness limit is 120 s and their timed re-seed 300 s.
#[test]
fn the_connections_run_on_the_timings_they_always_did() {
    let bus = bus();
    for class in MarketDataClass::ALL {
        let opts = bus.session(class, LINEAR);
        assert_eq!(opts.subscribe, None, "{class:?}");
        assert_eq!(opts.keepalive.map(|k| k.payload), Some(KEEPALIVE), "{class:?}");
    }
    let book = bus.session(MarketDataClass::Book, LINEAR);
    assert_eq!(book.idle_threshold, Some(Duration::from_secs(30)));
    assert_eq!(
        (book.backoff.initial, book.backoff.max),
        (Duration::from_secs(3), Duration::from_secs(3))
    );
    let depth = bus.depth_timings();
    assert_eq!(depth.freshness_threshold(), Duration::from_secs(120));
    assert_eq!(depth.reseed_interval(), Duration::from_secs(300));
    assert!(bus.timed_reseed(&DataClientBusStream::ShallowBook(Symbol::new("BTCUSDT.P"))));
}

// ---- the engine over a fake bybit socket ---------------------------------------------------------------------------

/// One dialled fake connection: what the engine sent on it, and the frames it will read. A subscribe is answered with
/// its acknowledgement and, for every book topic it names, the topic's snapshot (sequence 100, the bid's size 5).
/// `closed`: the venue reset it, so its next read fails.
#[derive(Default)]
struct Socket {
    sent: Mutex<Vec<String>>,
    inbox: Mutex<VecDeque<String>>,
    ready: Condvar,
    closed: AtomicBool,
}

impl Socket {
    fn push(&self, frame: &str) {
        self.inbox.lock().unwrap().push_back(frame.to_string());
        self.ready.notify_one();
    }

    /// What the engine sent, its keepalives left out.
    fn sent(&self) -> Vec<String> {
        self.sent.lock().unwrap().iter().filter(|s| *s != KEEPALIVE).cloned().collect()
    }
}

struct Reader(Arc<Socket>);

impl WebsocketSessionMarketStream for Reader {
    fn read_frame(&mut self) -> Result<String, WebsocketSessionUserError> {
        if self.0.closed.load(Ordering::Relaxed) {
            return Err(WebsocketSessionUserError::Closed(
                "the fake venue reset the socket".into(),
            ));
        }
        let inbox = self.0.inbox.lock().unwrap();
        let (mut inbox, _) = self
            .0
            .ready
            .wait_timeout_while(inbox, Duration::from_millis(5), |q| q.is_empty())
            .unwrap();
        inbox.pop_front().ok_or(WebsocketSessionUserError::Timeout)
    }

    fn send_text(&mut self, s: &str) -> Result<(), WebsocketSessionUserError> {
        self.0.sent.lock().unwrap().push(s.to_string());
        let message: serde_json::Value = serde_json::from_str(s).expect("the engine sends JSON");
        if message["op"] == "subscribe" {
            self.0.push(
                r#"{"success":true,"ret_msg":"","conn_id":"x","req_id":"","op":"subscribe"}"#,
            );
            for topic in message["args"].as_array().into_iter().flatten().filter_map(|t| t.as_str())
            {
                if topic.starts_with("orderbook.") {
                    self.0.push(&book(topic, "snapshot", 100, "5"));
                }
            }
        }
        Ok(())
    }
}

/// Every connection the engine dialled.
#[derive(Default)]
struct Dialled(Mutex<Vec<Arc<Socket>>>);

impl Dialled {
    fn count(&self) -> usize {
        self.0.lock().unwrap().len()
    }
    fn first(&self) -> Arc<Socket> {
        Arc::clone(&self.0.lock().unwrap()[0])
    }
}

/// What one holder heard, in order.
#[derive(Default)]
struct Heard(Mutex<Vec<String>>);

impl Heard {
    fn all(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }
}

impl DataClientBusHolder for Heard {
    fn event(&self, _: &DataClientBusStream, event: DataClientBusHolderEvent<'_>) {
        let line = match event {
            DataClientBusHolderEvent::Book(book) => {
                format!("book {} {:?}", book.last_sequence, book.best_bid().map(|l| l.qty))
            }
            DataClientBusHolderEvent::Health(StreamStatus::GapStart { .. }) => "gap".to_string(),
            DataClientBusHolderEvent::Health(StreamStatus::Live { .. }) => "live".to_string(),
            DataClientBusHolderEvent::Down(why) => format!("down {why}"),
            DataClientBusHolderEvent::Data(DataClientEvent::Quote(q), _) => {
                format!("quote {}", q.bid_size)
            }
            _ => return,
        };
        self.0.lock().unwrap().push(line);
    }
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < until, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The book symbol whose timed re-seed must not fall inside the test's clock steps.
const QUIET: &str = "ETHUSDT.P";

/// An engine over the fake socket at `n` streams a connection, on a clock the test moves: it starts just past
/// [`QUIET`]'s timed re-seed instant, so that book re-seeds next a whole interval later.
fn engine(n: usize) -> (DataClientBusEngine<BybitBus>, Arc<Dialled>, Arc<AtomicI64>) {
    let dialled = Arc::new(Dialled::default());
    let sockets = Arc::clone(&dialled);
    let dial: DataClientBusDial = Arc::new(move |_url, _opts| {
        let socket = Arc::new(Socket::default());
        sockets.0.lock().unwrap().push(Arc::clone(&socket));
        Ok(Box::new(Reader(socket)) as Box<dyn WebsocketSessionMarketStream + Send>)
    });
    let interval = 300_000;
    let start = 1_800_000_000_000 + reseed_phase_ms("bybit", QUIET, interval, 0) + 1;
    let clock = Arc::new(AtomicI64::new(start));
    let now = Arc::clone(&clock);
    let engine = DataClientBusEngine::with_dial(
        bus(),
        row_for_tests(n),
        dial,
        Arc::new(move || now.load(Ordering::SeqCst)),
    )
    .expect("the engine serves bybit's row");
    (engine, dialled, clock)
}

/// **Frames route by their own topic, and a gap re-seeds only its own book**: two pump books on ONE shared connection
/// (a test row at 50 a connection; production's is 1), each seeded by the snapshot its subscribe brought. Each diff
/// lands on its own topic's book. A's dropped delta opens A's gap; after the depth row's 3 s backoff (the engine's
/// clock) A alone is re-subscribed in place on the same socket, an unsubscribe and a subscribe naming A only, and
/// its fresh snapshot makes it live again; B folds on, never told a gap, and the socket is never dialled again.
#[test]
fn frames_route_by_topic_and_a_gap_re_seeds_only_its_own_book() {
    let (engine, dialled, clock) = engine(50);
    let (a, b) = (Arc::new(Heard::default()), Arc::new(Heard::default()));
    let _leases = [("BTCUSDT.P", &a), (QUIET, &b)].map(|(symbol, heard)| {
        engine
            .hold(
                DataClientBusStream::ShallowBook(Symbol::new(symbol)),
                Arc::clone(heard) as Arc<dyn DataClientBusHolder>,
                Some(0.1),
                DataClientBusPriority::Trading,
            )
            .expect("held")
    });
    let seeded = "book 100 Some(5.0)".to_string();
    wait_until("both books seeded", || a.all().contains(&seeded) && b.all().contains(&seeded));
    assert_eq!((dialled.count(), engine.connections().len()), (1, 1), "one shared book connection");
    let socket = dialled.first();
    socket.push(&book("orderbook.50.BTCUSDT", "delta", 101, "6"));
    socket.push(&book("orderbook.50.ETHUSDT", "delta", 101, "7"));
    wait_until("each diff on its own book", || {
        a.all().contains(&"book 101 Some(6.0)".to_string())
            && b.all().contains(&"book 101 Some(7.0)".to_string())
    });
    assert!(!b.all().iter().any(|l| l.contains("6.0")), "A's diff never reached B: {:?}", b.all());

    let before = socket.sent().len();
    socket.push(&book("orderbook.50.BTCUSDT", "delta", 105, "9"));
    wait_until("A's gap", || a.all().contains(&"gap".to_string()));
    clock.fetch_add(3_001, Ordering::SeqCst);
    wait_until("A re-subscribed and live again", || {
        a.all().ends_with(&["gap".into(), "live".into(), seeded.clone()])
    });
    assert_eq!(
        socket.sent()[before..],
        [
            json!({"op": "unsubscribe", "args": ["orderbook.50.BTCUSDT"]}).to_string(),
            json!({"op": "subscribe", "args": ["orderbook.50.BTCUSDT"]}).to_string(),
        ],
        "A alone, in place"
    );
    assert!(!b.all().iter().any(|l| l == "gap" || l.starts_with("down")), "B: {:?}", b.all());
    assert_eq!(dialled.count(), 1, "the connection was never dialled again");
    socket.push(&book("orderbook.50.ETHUSDT", "delta", 102, "8"));
    wait_until("B folds on", || b.all().contains(&"book 102 Some(8.0)".to_string()));
}

/// **A tape reaches each lane under its own name**: two session lanes' trade streams share one connection (a test row
/// at 50), each print lands on the lane of its own topic, labelled with the lane's user name (the linear wire's
/// `BTCUSDT` is the lane's `BTCUSDT.P`), with no warm-up to splice (bybit's tape is live-only).
#[test]
fn a_tape_reaches_each_lane_under_its_own_name() {
    let (engine, dialled, _clock) = engine(50);
    let sink = Arc::new(RecordingSink::default());
    let mut client = DataClientBusClient::new(
        Arc::new(engine),
        Arc::clone(&sink) as Arc<dyn DataClientSink>,
        || {},
    );
    for symbol in ["BTCUSDT.P", QUIET] {
        client.subscribe_trades(Symbol::new(symbol)).expect("held");
    }
    wait_until("both topics subscribed", || {
        dialled.count() == 1
            && ["publicTrade.BTCUSDT", "publicTrade.ETHUSDT"]
                .iter()
                .all(|t| dialled.first().sent().iter().any(|s| s.contains(t)))
    });
    let print = |wire: &str, price: &str| {
        json!({"topic": format!("publicTrade.{wire}"), "type": "snapshot", "ts": 1,
               "data": [{"T": 1, "s": wire, "S": "Buy", "v": "1", "p": price}]})
        .to_string()
    };
    let socket = dialled.first();
    socket.push(&print("ETHUSDT", "3000"));
    socket.push(&print("BTCUSDT", "60000"));
    let trades = |calls: &[SinkCall]| -> Vec<(String, String, f64)> {
        calls
            .iter()
            .filter_map(|c| match c {
                SinkCall::Trade { symbol, trade, .. } => {
                    Some((symbol.clone(), trade.symbol.as_str().to_string(), trade.price))
                }
                _ => None,
            })
            .collect()
    };
    wait_until("both prints", || trades(&sink.recorded()).len() == 2);
    let mut got = trades(&sink.recorded());
    got.sort_by(|x, y| x.2.total_cmp(&y.2));
    assert_eq!(
        got,
        [
            ("ETHUSDT.P".to_string(), "ETHUSDT.P".to_string(), 3000.0),
            ("BTCUSDT.P".to_string(), "BTCUSDT.P".to_string(), 60000.0),
        ]
    );
    client.shutdown();
}

/// `heard`'s hold of `BTCUSDT.P`'s top (`orderbook.1.BTCUSDT`) on `engine`.
fn hold_top(engine: &DataClientBusEngine<BybitBus>, heard: &Arc<Heard>) -> DataClientBusLease {
    engine
        .hold(
            DataClientBusStream::Top(Symbol::new("BTCUSDT.P")),
            Arc::clone(heard) as Arc<dyn DataClientBusHolder>,
            None,
            DataClientBusPriority::Other,
        )
        .expect("held")
}

/// **A redial's first snapshot quotes the top at once, a repeated `u` included**: a holder of a top hears the snapshot
/// its subscribe brought (sequence 100); the venue resets the socket; the redial's subscribe brings the SAME snapshot,
/// which closes the stream's gap and quotes (`gap`, `live`, the quote) without waiting for the top to change, because
/// the subscribe forgot the held top.
#[test]
fn a_redials_first_snapshot_quotes_the_top() {
    let (engine, dialled, _clock) = engine(1);
    let heard = Arc::new(Heard::default());
    let _lease = hold_top(&engine, &heard);
    wait_until("the subscribe's snapshot quoted", || heard.all() == ["quote 5"]);
    dialled.first().closed.store(true, Ordering::Relaxed);
    let said = || heard.all().into_iter().filter(|l| !l.starts_with("down")).collect::<Vec<_>>();
    wait_until("the redial's snapshot quoted", || said().len() == 4);
    assert_eq!(said(), ["quote 5", "gap", "live", "quote 5"]);
    assert_eq!(dialled.count(), 2, "one redial");
}

/// **A holder joining a running top hears the venue's next re-push**: `A` holds a top and hears its subscribe's
/// snapshot; `B` joins the same stream, which sends no second subscribe (one stream however many hold it) and hands a
/// joiner no quote; the venue's 3 s re-push of the unchanged book (the SAME `u`) quotes once more, to both, because
/// the join forgot the held top. A second re-push is a repeat again; the next change is a quote.
#[test]
fn a_joining_holder_hears_the_next_re_push() {
    let (engine, dialled, _clock) = engine(1);
    let (a, b) = (Arc::new(Heard::default()), Arc::new(Heard::default()));
    let _a = hold_top(&engine, &a);
    wait_until("A heard the subscribe's snapshot", || a.all() == ["quote 5"]);
    let _b = hold_top(&engine, &b);
    let socket = dialled.first();
    let subscribes = socket.sent().iter().filter(|s| s.contains(r#""op":"subscribe""#)).count();
    assert_eq!(subscribes, 1, "B joined the running stream: no second subscribe");
    let topic = "orderbook.1.BTCUSDT";
    socket.push(&book(topic, "snapshot", 100, "5"));
    wait_until("B heard the re-push", || b.all() == ["quote 5"]);
    socket.push(&book(topic, "snapshot", 100, "5"));
    socket.push(&book(topic, "snapshot", 101, "6"));
    wait_until("B heard the change", || b.all().len() == 2);
    assert_eq!(b.all(), ["quote 5", "quote 6"], "the second re-push is a repeat again");
    assert_eq!(a.all(), ["quote 5", "quote 5", "quote 6"]);
}

// ---- the bars fill, on the engine over the shared fake wire and a loopback REST ------------------------------------

/// The recorded klines page (`GET /v5/market/kline`): three BTCUSDT minutes, the newest first.
const KLINES: &str = include_str!("../../tests/fixtures/bybit_klines_btcusdt_1m.json");

/// The `kline.1.BTCUSDT` push of the recorded page's newest candle: the same numbers, confirmed (closed) or not.
fn kline_push(confirm: bool) -> String {
    let page: serde_json::Value = serde_json::from_str(KLINES).expect("the recorded page");
    let row = &page["result"]["list"][0];
    let text = |i: usize| row[i].as_str().unwrap_or_default();
    let start: i64 = text(0).parse().expect("the candle's open, in ms");
    json!({
        "topic": "kline.1.BTCUSDT", "type": "snapshot", "ts": start + 30_000,
        "data": [{"start": start, "end": start + 59_999, "interval": "1", "open": text(1), "high": text(2),
                  "low": text(3), "close": text(4), "volume": text(5), "turnover": text(6),
                  "confirm": confirm, "timestamp": start + 30_000}]
    })
    .to_string()
}

/// **A drop that loses a close is filled before the next live close** (`FILLS_BARS`, decision 0344), through bybit's
/// real venue half: the engine over a fake socket, the klines host a loopback REST answering the recorded page. The
/// lane warms up in minute 1 (minute 0 seeded, minute 1 forming); the socket drops and is back in minute 2; the fill,
/// ONE klines request, hands minute 1 (the page's newest candle still forms by the engine's clock: the stream's own to
/// confirm); the stream then confirms minute 2. Red before the flip: no second request, and minute 1 is never handed.
#[test]
fn a_drop_is_filled_before_the_next_live_close() {
    use vike_bridge_core::data_client::bus::testing::FakeWire;
    use vike_marketdata::Bar;
    use vike_venues::venue_urls::{UrlChannel, UrlProtocol, UrlType, VENUE_URL_SEED};

    crate::history::kept_list_for_tests();
    let [m0, m1, m2]: [Bar; 3] =
        vike_bridge_core::kline_fixture::btcusdt_1m_bars().try_into().expect("three minutes");
    // The warm-up's page ends at minute 1 (the recorded one less its newest candle), the fill's is the whole one.
    let mut warm: serde_json::Value = serde_json::from_str(KLINES).expect("the recorded page");
    warm["result"]["list"].as_array_mut().expect("the candles").remove(0);
    let (rest, asked) = vike_log::loopback::serve_replies(
        "",
        vec![(200, warm.to_string()), (200, KLINES.to_string())],
    );
    // Leaked on purpose: the seed's rows are `&'static str`, and a test process is short-lived.
    let rest: &'static str = Box::leak(rest.into_boxed_str());
    let history = ("bybit", UrlType::Live, UrlChannel::History, UrlProtocol::Rest, "", rest);
    let seed =
        VENUE_URL_SEED.iter().map(|s| (s.venue, s.ty, s.channel, s.protocol, s.product, s.url));
    let venue =
        BybitBus::new(&VenueUrls::from_rows("bybit", seed.chain([history]))).expect("the rows");

    let clock = Arc::new(AtomicI64::new(m1.timestamp + 30_000));
    let now = Arc::clone(&clock);
    let wire = FakeWire::new();
    let engine = DataClientBusEngine::with_dial(
        venue,
        row_for_tests(50),
        wire.dial(),
        Arc::new(move || now.load(Ordering::SeqCst)),
    )
    .expect("the engine serves bybit's row");
    let sink = Arc::new(RecordingSink::default());
    let mut client = DataClientBusClient::new(
        Arc::new(engine),
        Arc::clone(&sink) as Arc<dyn DataClientSink>,
        || {},
    );
    let minute = BarInterval::from_word("1m").expect("1m");
    client.subscribe_bars(Symbol::new("BTCUSDT"), minute).expect("the bars lane");

    // What the lane wrote of its bars, in order.
    let bars = || -> Vec<(&'static str, Vec<Bar>)> {
        sink.recorded()
            .into_iter()
            .filter_map(|call| match call {
                SinkCall::SeedBars { bars, .. } => Some(("seed", bars)),
                SinkCall::FillBars { bars, .. } => Some(("fill", bars)),
                SinkCall::FormingBar { bar, .. } => Some(("forming", vec![bar])),
                SinkCall::CloseBar { bar, .. } => Some(("close", vec![bar])),
                _ => None,
            })
            .collect()
    };
    let wrote_last = |what: &str, bar: &Bar| {
        bars().last().is_some_and(|(said, bars)| *said == what && bars == std::slice::from_ref(bar))
    };

    wait_until("the warm-up's seed", || wrote_last("forming", &m1));
    // The socket drops in minute 1 and is back in minute 2: minute 1's close is lost.
    wire.conns()[0].reset();
    clock.store(m2.timestamp + 30_000, Ordering::SeqCst);
    wait_until("the reconnect", || wire.conns().len() == 2);
    let socket = Arc::clone(&wire.conns()[1]);
    socket.push(&kline_push(false));
    wait_until("minute 2 forming", || wrote_last("forming", &m2));
    // The stream confirms minute 2.
    clock.store(m2.timestamp + 61_000, Ordering::SeqCst);
    socket.push(&kline_push(true));
    wait_until("minute 2's close", || wrote_last("close", &m2));

    assert_eq!(
        bars(),
        [
            ("seed", vec![m0]),
            ("forming", vec![m1.clone()]),
            ("fill", vec![m1]),
            ("forming", vec![m2.clone()]),
            ("close", vec![m2]),
        ],
        "the fill hands the minute the drop lost, once, before the stream's next close"
    );
    let asked = asked.lock().expect("the request log").len();
    assert_eq!(asked, 2, "one klines request warms the lane up, one fills it");
}
