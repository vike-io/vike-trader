//! OKX on the one market-data engine: its reader, its routes, its messages and its decoders; then, through the engine
//! over a fake okx socket (the engine's own connections, placement and books; a scripted venue that answers a subscribe
//! with its acknowledgement and each book channel's whole-book frame), frames routed by their own `arg` and a gap that
//! re-seeds only its own book.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde_json::json;
use vike_bridge_core::data_client::bus::client::{DataClientBusClient, DataClientBusClientVenue};
use vike_bridge_core::data_client::bus::engine::{
    DataClientBusDial, DataClientBusEngine, DataClientBusFrame, DataClientBusHolder,
    DataClientBusHolderEvent, DataClientBusStream, DataClientBusVenue,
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

const PUBLIC: &str = "wss://ws.okx.com:8443/ws/v5/public";
const BUSINESS: &str = "wss://ws.okx.com/ws/v5/business";

fn bus() -> OkxBus {
    crate::instrument::kept_list_for_tests();
    OkxBus::new(&VenueUrls::seed("okx")).expect("the seed holds okx's live data rows")
}

/// Every event `frame` decodes to on `stream`.
fn decoded(stream: DataClientBusStream, frame: &str) -> Vec<DataClientEvent> {
    let mut out = Vec::new();
    bus().decode(&stream, &mut None, frame, &mut |event, _| out.push(event));
    out
}

/// A `books` frame of `inst` (`action` snapshot or update): one bid at 60000.0 of `qty`, one ask; `seqId` `seq`
/// chained to `prev`.
fn books(inst: &str, action: &str, seq: u64, prev: i64, qty: &str) -> String {
    json!({
        "arg": {"channel": "books", "instId": inst}, "action": action,
        "data": [{"bids": [["60000.0", qty, "0", "1"]], "asks": [["60000.1", "4", "0", "1"]],
                  "ts": "1794153423421", "checksum": 0, "seqId": seq, "prevSeqId": prev}]
    })
    .to_string()
}

/// A data frame names its stream in its `arg` (the venue's own spelling borrowed, any other spelling of the same two
/// fields named canonically); a `funding-rate` frame names the mark stream it rides with; an acknowledgement and the
/// raw `pong` are the connection's; an error and junk name no stream.
#[test]
fn a_frame_names_its_own_stream() {
    let bus = bus();
    for channel in ["books", "books5", "bbo-tbt", "trades", "candle1m", "mark-price"] {
        let frame =
            format!(r#"{{"arg":{{"channel":"{channel}","instId":"BTC-USDT-SWAP"}},"data":[]}}"#);
        let name = arg_name(channel, "BTC-USDT-SWAP");
        let read = bus.frame_stream(&frame);
        assert_eq!(read, DataClientBusFrame::Stream(name.as_str().into()), "{frame}");
        assert!(
            matches!(read, DataClientBusFrame::Stream(std::borrow::Cow::Borrowed(_))),
            "borrowed"
        );
    }
    let funding = r#"{"arg":{"channel":"funding-rate","instId":"BTC-USDT-SWAP"},"data":[]}"#;
    assert_eq!(
        bus.frame_stream(funding),
        DataClientBusFrame::Stream(arg_name("mark-price", "BTC-USDT-SWAP").into()),
        "the funding twin rides its mark stream"
    );
    let reordered =
        r#"{"action":"update","arg":{"instId":"BTC-USDT","channel":"books"},"data":[]}"#;
    assert_eq!(
        bus.frame_stream(reordered),
        DataClientBusFrame::Stream(arg_name("books", "BTC-USDT").into())
    );
    for control in [
        r#"{"event":"subscribe","arg":{"channel":"books","instId":"BTC-USDT"},"connId":"a4d3ae55"}"#,
        r#"{"event":"unsubscribe","arg":{"channel":"books","instId":"BTC-USDT"},"connId":"a4d3ae55"}"#,
        "pong",
    ] {
        assert_eq!(bus.frame_stream(control), DataClientBusFrame::Control, "{control}");
    }
    let error = r#"{"event":"error","code":"60012","msg":"Invalid request","connId":"a4d3ae55"}"#;
    assert_eq!(bus.frame_stream(error), DataClientBusFrame::Unnamed);
    assert_eq!(bus.frame_stream("not json"), DataClientBusFrame::Unnamed);
}

/// **Every stream rides its socket under okx's own `arg`**: the candles the BUSINESS socket (the only one serving
/// `candle<bar>`: a candle lane on the public one never delivers a bar, live proof 2026-10-31), every other stream
/// the PUBLIC one; a user name reads its kept row's instId (decision 0290), and a name with no kept row is no stream.
/// From `6h` up the candles are OKX's UTC-day channel (`candle1Dutc`, never `candle1D`, which OKX cuts on the Hong Kong
/// day: measured 2026-12-16).
#[test]
fn every_stream_rides_its_socket_under_its_name() {
    use DataClientBusStream::{Bars, Book, Mark, ShallowBook, Top, Trades};
    let bus = bus();
    assert_eq!(
        (bus.public_websocket.as_str(), bus.business_websocket.as_str(), bus.history_rest.as_str()),
        (PUBLIC, BUSINESS, "https://www.okx.com")
    );
    let interval = |word| BarInterval::from_word(word).expect("an interval");
    let perp = Symbol::new("BTCUSDT.P");
    for (stream, route, channel) in [
        (Book(perp), PUBLIC, "books"),
        (ShallowBook(perp), PUBLIC, "books5"),
        (Top(perp), PUBLIC, "bbo-tbt"),
        (Trades(perp), PUBLIC, "trades"),
        (Mark(perp), PUBLIC, "mark-price"),
        (Bars(perp, interval("1m")), BUSINESS, "candle1m"),
        (Bars(perp, interval("6h")), BUSINESS, "candle6Hutc"),
        (Bars(perp, interval("1d")), BUSINESS, "candle1Dutc"),
    ] {
        let wire = bus.wire(&stream).expect("routed");
        let want = arg_name(channel, "BTC-USDT-SWAP");
        assert_eq!((wire.route.as_str(), wire.name.as_str()), (route, want.as_str()), "{stream:?}");
    }
    let why = bus.wire(&Trades(Symbol::new("NOSUCHUSDT.P"))).expect_err("no kept row: no stream");
    assert!(why.text().contains("NOSUCHUSDT.P"), "{why}");
    assert!(
        vike_utility::errors::Declared::declared_id(&why).is_some(),
        "okx's refusal of the name keeps its id: {why:?}"
    );
    assert_eq!(bus.dial_url(PUBLIC, &["x"]), PUBLIC, "the dial is the socket alone");
    assert!(bus.refuse_bars("7m").is_err() && bus.refuse_bars("1h").is_ok());
}

/// Every stream joins and leaves an open connection by okx's one message shape, several in one message, and a mark
/// stream names its `funding-rate` twin beside it.
#[test]
fn the_in_place_messages_name_their_streams_and_the_marks_funding_twin() {
    let bus = bus();
    let parsed = |f: String| serde_json::from_str::<serde_json::Value>(&f).expect("JSON");
    let (candle, mark) = (arg_name("candle1m", "X-SWAP"), arg_name("mark-price", "X-SWAP"));
    assert_eq!(
        parsed(bus.subscribe_frame(&[&candle, &mark], 1)),
        json!({"op": "subscribe", "args": [
            {"channel": "candle1m", "instId": "X-SWAP"},
            {"channel": "mark-price", "instId": "X-SWAP"},
            {"channel": "funding-rate", "instId": "X-SWAP"}
        ]})
    );
    assert_eq!(
        parsed(bus.unsubscribe_frame(&[&arg_name("books", "X-SWAP")], 2)),
        json!({"op": "unsubscribe", "args": [{"channel": "books", "instId": "X-SWAP"}]})
    );
}

/// Each class decodes its own frames: the `bbo-tbt` top into a quote off its first levels; every print of a trade
/// frame; a candle into a bar its `confirm` closes; a `mark-price` row into a mark; and a `funding-rate` row (RECORDED
/// on 2026-11-08) into the holder's funding, never a mark.
#[test]
fn each_class_decodes_its_frames() {
    let symbol = Symbol::new("BTCUSDT.P");
    let bbo = r#"{"arg":{"channel":"bbo-tbt","instId":"BTC-USDT-SWAP"},"data":[{"asks":[["60000.2","2.0","0","3"]],"bids":[["60000.1","1.5","0","2"]],"ts":"111","seqId":1}]}"#;
    match decoded(DataClientBusStream::Top(symbol), bbo).as_slice() {
        [DataClientEvent::Quote(q)] => {
            assert_eq!(
                (q.bid, q.ask, q.bid_size, q.ask_size, q.timestamp),
                (60000.1, 60000.2, 1.5, 2.0, 111)
            );
        }
        other => panic!("one quote: {other:?}"),
    }
    let trades = r#"{"arg":{"channel":"trades","instId":"BTC-USDT-SWAP"},"data":[{"instId":"BTC-USDT-SWAP","tradeId":"1","px":"60000","sz":"0.3","side":"sell","ts":"9"},{"instId":"BTC-USDT-SWAP","tradeId":"2","px":"60001","sz":"0.1","side":"buy","ts":"10"}]}"#;
    match decoded(DataClientBusStream::Trades(symbol), trades).as_slice() {
        [DataClientEvent::Trades(prints)] => {
            assert_eq!(prints.iter().map(|t| t.timestamp).collect::<Vec<_>>(), [9, 10]);
            assert!(prints[0].is_buyer_maker && !prints[1].is_buyer_maker);
        }
        other => panic!("every print: {other:?}"),
    }
    let candle = r#"{"arg":{"channel":"candle1Dutc","instId":"BTC-USDT-SWAP"},"data":[["1797379200000","1","2","0.5","1.5","100","1","150","1"]]}"#;
    let bars = DataClientBusStream::Bars(symbol, BarInterval::from_word("1d").expect("1d"));
    match decoded(bars, candle).as_slice() {
        [DataClientEvent::Bar(k)] => assert!(k.closed && k.bar.timestamp == 1_797_379_200_000),
        other => panic!("one bar: {other:?}"),
    }
    let mark = r#"{"arg":{"channel":"mark-price","instId":"BTC-USDT-SWAP"},"data":[{"instId":"BTC-USDT-SWAP","markPx":"64000.5","ts":"1700000000000"}]}"#;
    match decoded(DataClientBusStream::Mark(symbol), mark).as_slice() {
        [DataClientEvent::Mark(m)] => assert_eq!((m.px, m.ts), (64000.5, 1_700_000_000_000)),
        other => panic!("one mark: {other:?}"),
    }
    let funding = r#"{"arg":{"channel":"funding-rate","instId":"BTC-USDT-SWAP"},"data":[{"formulaType":"withRate","fundingRate":"0.0000127303089891","fundingTime":"1794153600000","impactValue":"20000.0000000000000000","instId":"BTC-USDT-SWAP","instType":"SWAP","interestRate":"0.0001000000000000","maxFundingRate":"0.00375","method":"current_period","minFundingRate":"-0.00375","nextFundingRate":"","nextFundingTime":"1794182400000","premium":"-0.0005087740517345","prevFundingTime":"1794124800000","settFundingRate":"0.0000335788804851","settState":"settled","ts":"1794153374629"}]}"#;
    match decoded(DataClientBusStream::Mark(symbol), funding).as_slice() {
        [DataClientEvent::Funding(f)] => {
            assert_eq!(
                (f.symbol.as_str(), f.rate),
                ("BTCUSDT.P", 0.0000127303089891),
                "the holder's name"
            );
        }
        other => panic!("one funding, no mark: {other:?}"),
    }
}

/// The books' frames as the engine reads them: every `books5` push is a WHOLE book (its `ts` the sequence, clocked on
/// receive), a `books` snapshot is one (its `seqId`, its venue time) and an update is none; `books5` never re-seeds on
/// the timer, `books` does.
#[test]
fn the_whole_book_frames_and_the_timed_re_seed() {
    let bus = bus();
    let books5 = r#"{"arg":{"channel":"books5","instId":"BTC-USDT-SWAP"},"data":[{"asks":[["60001.0","4","0","1"]],"bids":[["60000.0","5","0","1"]],"instId":"BTC-USDT-SWAP","ts":"222","seqId":7}]}"#;
    let ((seq, bids, asks), ts) = bus.book_snapshot(books5).expect("a whole book");
    assert_eq!((seq, ts, bids.len(), asks.len()), (222, 0, 1, 1));
    let ((seq, _, _), ts) =
        bus.book_snapshot(&books("BTC-USDT", "snapshot", 10, -1, "5")).expect("a whole book");
    assert_eq!((seq, ts), (10, 1_794_153_423_421));
    assert_eq!(bus.book_snapshot(&books("BTC-USDT", "update", 11, 10, "6")), None);
    let perp = Symbol::new("BTCUSDT.P");
    assert!(
        !bus.timed_reseed(&DataClientBusStream::ShallowBook(perp)),
        "books5: nothing to repair"
    );
    assert!(
        bus.timed_reseed(&DataClientBusStream::Book(perp)),
        "books: no checksum since 2026-06-23"
    );
}

/// The connections run on the timings they always did: every class pings with [`KEEPALIVE`] on the venue's pump row,
/// reads the `64008` notice and sends no per-session frame (the engine writes the subscribes); a BOOK connection takes
/// the depth row's 30 s dead-socket watchdog and its fixed 3 s backoff; the books' freshness limit is 120 s and their
/// timed re-seed 300 s.
#[test]
fn the_connections_run_on_the_timings_they_always_did() {
    let bus = bus();
    for class in MarketDataClass::ALL {
        let opts = bus.session(class, PUBLIC);
        assert_eq!(opts.subscribe, None, "{class:?}");
        assert_eq!(opts.keepalive.map(|k| k.payload), Some(KEEPALIVE), "{class:?}");
        assert!(opts.notice.is_some(), "{class:?} reads the 64008 notice");
    }
    let book = bus.session(MarketDataClass::Book, PUBLIC);
    assert_eq!(book.idle_threshold, Some(Duration::from_secs(30)));
    assert_eq!(
        (book.backoff.initial, book.backoff.max),
        (Duration::from_secs(3), Duration::from_secs(3))
    );
    let depth = bus.depth_timings();
    assert_eq!(depth.freshness_threshold(), Duration::from_secs(120));
    assert_eq!(depth.reseed_interval(), Duration::from_secs(300));
}

// ---- the engine over a fake okx socket -----------------------------------------------------------------------------

/// One dialled fake connection: what the engine sent on it, and the frames it will read. A subscribe is answered with
/// an acknowledgement per `arg` and, for every `books` arg it names, the book's snapshot (`seqId` 100, the bid's size
/// 5).
#[derive(Default)]
struct Socket {
    sent: Mutex<Vec<String>>,
    inbox: Mutex<VecDeque<String>>,
    ready: Condvar,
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
        let Ok(message) = serde_json::from_str::<serde_json::Value>(s) else { return Ok(()) };
        if message["op"] == "subscribe" {
            for arg in message["args"].as_array().into_iter().flatten() {
                self.0.push(&json!({"event": "subscribe", "arg": arg, "connId": "x"}).to_string());
                if arg["channel"] == "books" {
                    let inst = arg["instId"].as_str().unwrap_or_default();
                    self.0.push(&books(inst, "snapshot", 100, -1, "5"));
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
/// [`QUIET`]'s timed re-seed instant (okx's 20 s window floors it), so that book re-seeds next a whole interval later.
fn engine(n: usize) -> (DataClientBusEngine<OkxBus>, Arc<Dialled>, Arc<AtomicI64>) {
    let dialled = Arc::new(Dialled::default());
    let sockets = Arc::clone(&dialled);
    let dial: DataClientBusDial = Arc::new(move |_url, _opts| {
        let socket = Arc::new(Socket::default());
        sockets.0.lock().unwrap().push(Arc::clone(&socket));
        Ok(Box::new(Reader(socket)) as Box<dyn WebsocketSessionMarketStream + Send>)
    });
    let start = 1_800_000_000_000 + reseed_phase_ms("okx", QUIET, 300_000, 20_000) + 1;
    let clock = Arc::new(AtomicI64::new(start));
    let now = Arc::clone(&clock);
    let engine = DataClientBusEngine::with_dial(
        bus(),
        row_for_tests(n),
        dial,
        Arc::new(move || now.load(Ordering::SeqCst)),
    )
    .expect("the engine serves okx's row");
    (engine, dialled, clock)
}

/// **Frames route by their own `arg`, and a gap re-seeds only its own book**: two DOM books (`books`) on ONE shared
/// connection (a test row at 50 a connection; production's is 1), each seeded by the snapshot its subscribe brought.
/// Each update lands on its own instId's book. A's broken `prevSeqId` chain opens A's gap; after the depth row's 3 s
/// backoff (the engine's clock) A alone is re-subscribed in place on the same socket, an unsubscribe and a subscribe
/// naming A only, and its fresh snapshot makes it live again; B folds on, never told a gap, and the socket is never
/// dialled again.
#[test]
fn frames_route_by_arg_and_a_gap_re_seeds_only_its_own_book() {
    let (engine, dialled, clock) = engine(50);
    let (a, b) = (Arc::new(Heard::default()), Arc::new(Heard::default()));
    let _leases = [("BTCUSDT.P", &a), (QUIET, &b)].map(|(symbol, heard)| {
        engine
            .hold(
                DataClientBusStream::Book(Symbol::new(symbol)),
                Arc::clone(heard) as Arc<dyn DataClientBusHolder>,
                None,
                DataClientBusPriority::Other,
            )
            .expect("held")
    });
    let seeded = "book 100 Some(5.0)".to_string();
    wait_until("both books seeded", || a.all().contains(&seeded) && b.all().contains(&seeded));
    assert_eq!((dialled.count(), engine.connections().len()), (1, 1), "one shared book connection");
    let socket = dialled.first();
    socket.push(&books("BTC-USDT-SWAP", "update", 101, 100, "6"));
    socket.push(&books("ETH-USDT-SWAP", "update", 101, 100, "7"));
    wait_until("each update on its own book", || {
        a.all().contains(&"book 101 Some(6.0)".to_string())
            && b.all().contains(&"book 101 Some(7.0)".to_string())
    });
    assert!(
        !b.all().iter().any(|l| l.contains("6.0")),
        "A's update never reached B: {:?}",
        b.all()
    );

    let before = socket.sent().len();
    socket.push(&books("BTC-USDT-SWAP", "update", 105, 104, "9"));
    wait_until("A's gap", || a.all().contains(&"gap".to_string()));
    clock.fetch_add(3_001, Ordering::SeqCst);
    wait_until("A re-subscribed and live again", || {
        a.all().ends_with(&["gap".into(), "live".into(), seeded.clone()])
    });
    let a_books = arg_name("books", "BTC-USDT-SWAP");
    assert_eq!(
        socket.sent()[before..],
        [op_frame("unsubscribe", &[&a_books]), op_frame("subscribe", &[&a_books])],
        "A alone, in place"
    );
    assert!(!b.all().iter().any(|l| l == "gap" || l.starts_with("down")), "B: {:?}", b.all());
    assert_eq!(dialled.count(), 1, "the connection was never dialled again");
    socket.push(&books("ETH-USDT-SWAP", "update", 102, 101, "8"));
    wait_until("B folds on", || b.all().contains(&"book 102 Some(8.0)".to_string()));
}

/// **A tape reaches each lane under its own name**: two session lanes' trade streams share one connection (a test row
/// at 50), each print lands on the lane of its own instId, labelled with the lane's user name (the venue's
/// `BTC-USDT-SWAP` is the lane's `BTCUSDT.P`), stamped at receipt, with no warm-up to splice (okx's tape is
/// live-only).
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
    wait_until("both instIds subscribed", || {
        dialled.count() == 1
            && ["BTC-USDT-SWAP", "ETH-USDT-SWAP"]
                .iter()
                .all(|i| dialled.first().sent().iter().any(|s| s.contains(i)))
    });
    let print = |inst: &str, px: &str| {
        json!({"arg": {"channel": "trades", "instId": inst},
               "data": [{"instId": inst, "tradeId": "1", "px": px, "sz": "1", "side": "buy", "ts": "1"}]})
        .to_string()
    };
    let socket = dialled.first();
    socket.push(&print("ETH-USDT-SWAP", "3000"));
    socket.push(&print("BTC-USDT-SWAP", "60000"));
    let trades = |calls: &[SinkCall]| -> Vec<(String, String, f64, bool)> {
        calls
            .iter()
            .filter_map(|c| match c {
                SinkCall::Trade { symbol, trade, .. } => Some((
                    symbol.clone(),
                    trade.symbol.as_str().to_string(),
                    trade.price,
                    trade.local_timestamp > 0,
                )),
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
            ("ETHUSDT.P".to_string(), "ETHUSDT.P".to_string(), 3000.0, true),
            ("BTCUSDT.P".to_string(), "BTCUSDT.P".to_string(), 60000.0, true),
        ]
    );
    client.shutdown();
}

// ---- the bars fill, on the engine over the shared fake wire and a loopback REST ------------------------------------

/// The recorded candles page (`GET /api/v5/market/history-candles`): three BTC-USDT minutes, the newest first.
const CANDLES: &str = include_str!("../../tests/fixtures/okx_klines_btcusdt_1m.json");

/// The recorded page less its `newest` newest candles: what `history-candles`, closed candles only, answers earlier.
fn candles_less(newest: usize) -> String {
    let mut page: serde_json::Value = serde_json::from_str(CANDLES).expect("the recorded page");
    let rows = page["data"].as_array_mut().expect("the candles");
    *rows = rows.split_off(newest);
    page.to_string()
}

/// The `candle1m` push of the recorded page's newest candle: the same row, its `confirm` `"1"` (closed) or `"0"`.
fn candle_push(confirm: &str) -> String {
    let page: serde_json::Value = serde_json::from_str(CANDLES).expect("the recorded page");
    let mut row = page["data"][0].clone();
    row[8] = confirm.into();
    json!({"arg": {"channel": "candle1m", "instId": "BTC-USDT"}, "data": [row]}).to_string()
}

/// **A drop that loses a close is filled before the next live close** (`FILLS_BARS`, decision 0344), through okx's real
/// venue half: the engine over a fake socket, the candles host a loopback REST answering the recorded page. The lane
/// warms up in minute 1 (minute 0 seeded: `history-candles` holds no forming candle); the socket drops and is back in
/// minute 2; the fill, ONE `history-candles` request, hands minute 1; the stream then forms and confirms minute 2. Red
/// before the flip: no second request, and minute 1 is never handed.
#[test]
fn a_drop_is_filled_before_the_next_live_close() {
    use vike_bridge_core::data_client::bus::testing::FakeWire;
    use vike_marketdata::Bar;
    use vike_venues::venue_urls::{UrlChannel, UrlProtocol, UrlType, VENUE_URL_SEED};

    crate::instrument::kept_list_for_tests();
    let [m0, m1, m2]: [Bar; 3] =
        vike_bridge_core::kline_fixture::btcusdt_1m_bars().try_into().expect("three minutes");
    // The warm-up's page holds minute 0, the fill's minutes 0 and 1: minute 2 has not closed at either.
    let (rest, asked) =
        vike_log::loopback::serve_replies("", vec![(200, candles_less(2)), (200, candles_less(1))]);
    // Leaked on purpose: the seed's rows are `&'static str`, and a test process is short-lived.
    let rest: &'static str = Box::leak(rest.into_boxed_str());
    let history = ("okx", UrlType::Live, UrlChannel::History, UrlProtocol::Rest, "", rest);
    let seed =
        VENUE_URL_SEED.iter().map(|s| (s.venue, s.ty, s.channel, s.protocol, s.product, s.url));
    let venue = OkxBus::new(&VenueUrls::from_rows("okx", seed.chain([history]))).expect("the rows");

    let clock = Arc::new(AtomicI64::new(m1.timestamp + 30_000));
    let now = Arc::clone(&clock);
    let wire = FakeWire::new();
    let engine = DataClientBusEngine::with_dial(
        venue,
        row_for_tests(50),
        wire.dial(),
        Arc::new(move || now.load(Ordering::SeqCst)),
    )
    .expect("the engine serves okx's row");
    let sink = Arc::new(RecordingSink::default());
    let mut client = DataClientBusClient::new(
        Arc::new(engine),
        Arc::clone(&sink) as Arc<dyn DataClientSink>,
        || {},
    );
    // The spot pair's user name, as its kept row spells it.
    let pair = Symbol::new(&crate::instrument::user_name_of("BTC-USDT"));
    let minute = BarInterval::from_word("1m").expect("1m");
    client.subscribe_bars(pair, minute).expect("the bars lane");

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

    wait_until("the warm-up's seed", || wrote_last("seed", &m0));
    // The socket drops in minute 1 and is back in minute 2: minute 1's close is lost.
    wire.conns()[0].reset();
    clock.store(m2.timestamp + 30_000, Ordering::SeqCst);
    wait_until("the reconnect", || wire.conns().len() == 2);
    let socket = Arc::clone(&wire.conns()[1]);
    socket.push(&candle_push("0"));
    wait_until("minute 2 forming", || wrote_last("forming", &m2));
    // The stream confirms minute 2.
    clock.store(m2.timestamp + 61_000, Ordering::SeqCst);
    socket.push(&candle_push("1"));
    wait_until("minute 2's close", || wrote_last("close", &m2));

    assert_eq!(
        bars(),
        [
            ("seed", vec![m0]),
            ("fill", vec![m1]),
            ("forming", vec![m2.clone()]),
            ("close", vec![m2]),
        ],
        "the fill hands the minute the drop lost, once, before the stream's next close"
    );
    let asked = asked.lock().expect("the request log").len();
    assert_eq!(asked, 2, "one candles request warms the lane up, one fills it");
}
