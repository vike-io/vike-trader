//! **A bars lane's fill after its connection's drop** ([`DataClientBusClientVenue::FILLS_BARS`], decision 0344), over a
//! fake venue on the engine's REAL connection, seed worker and gate: a drop across two closes is filled before the next
//! live close; a buffered close the fill holds gives way to the venue's stored bar; a failed fill lets the buffer go
//! and warns once; a reconnect inside one period asks once and hands nothing; the fill is asked on the seed worker and
//! charged into the ledger; a drop while a fill runs is filled after it; and a close the fill holds is dropped however
//! late it comes.
//!
//! The fake venue's frames are `<symbol>@bars|<c|f|i>:<minute>:<close>`: a closed (`c`) or forming (`f`) bar opening
//! `minute` minutes after `T0`, or its close as a decoder infers it (`i`). Its REST bars answer each fill in turn, each
//! held until its test lets it go.

use std::collections::VecDeque;
use std::sync::atomic::AtomicUsize;
use std::sync::mpsc::{Receiver, Sender};

use vike_data::{RecordingSink, SinkCall};
use vike_log::capture::{CapturedEvent, global};
use vike_marketdata::L2Book;
use vike_model::Venue;
use vike_venues::venue_rate_limits::VenueRateLimitsMarket;
use vike_venues::venue_timings::VenueTimingsReconnect;

use super::*;
use crate::data_client::bus::engine::{
    DataClientBusDecoder, DataClientBusFrame, DataClientBusWire, row_for_tests,
};
use crate::data_client::bus::seed::DataClientBusSeedCost;
use crate::data_client::bus::testing::{FakeWire, FakeWireConn, wait_until};
use crate::depth::WebsocketSessionDepthOperation;
use crate::read_budget::{REFUSED_IN_TESTS, install_refusing_sink_for_tests};
use crate::websocket_session::market::WebsocketSessionMarketOptions;

/// The engine's clock at the test's start: a minute's open.
const T0: i64 = 1_800_000_000_000;
const MINUTE: i64 = 60_000;
/// The target a fill's WARN is said under.
const TARGET: &str = "vike_bridge_core::data_client::bus::client";

/// One REST answer, and the gate its fetch waits on first.
type Answer = (Result<Vec<Bar>, String>, Receiver<()>);

/// The fake venue's REST: its answers in turn (none left: no bars), each ask (the symbol and the asking thread's name),
/// and the frames decoded so far (a frame counted here has reached the lane: written, or held in its buffer).
#[derive(Default)]
struct Rest {
    answers: Mutex<VecDeque<Answer>>,
    asks: Mutex<Vec<(String, String)>>,
    decoded: AtomicUsize,
}

struct Fills(Arc<Rest>);

/// The bar opening `minute` minutes after `T0`, all its prices `close`.
fn bar(minute: i64, close: f64) -> Bar {
    Bar::ohlcv(T0 + minute * MINUTE, close, close, close, close, 1.0)
}

impl DataClientBusVenue for Fills {
    const VENUE: Venue = Venue::Binance;

    fn wire(&self, stream: &DataClientBusStream) -> Result<DataClientBusWire, CarriedRefusal> {
        let name = format!("{}@bars", stream.symbol().as_str());
        Ok(DataClientBusWire { route: "fake://bars".into(), name })
    }

    fn dial_url(&self, route: &str, names: &[&str]) -> String {
        format!("{route}?{}", names.join("/"))
    }

    fn subscribe_frame(&self, names: &[&str], _: u64) -> String {
        format!("SUB {}", names.join("/"))
    }

    fn unsubscribe_frame(&self, names: &[&str], _: u64) -> String {
        format!("UNSUB {}", names.join("/"))
    }

    fn frame_stream<'f>(&self, frame: &'f str) -> DataClientBusFrame<'f> {
        match frame.split_once('|') {
            Some((name, _)) => DataClientBusFrame::Stream(name.into()),
            None => DataClientBusFrame::Unnamed,
        }
    }

    fn decode(
        &self,
        _: &DataClientBusStream,
        _: &mut DataClientBusDecoder,
        frame: &str,
        out: &mut dyn FnMut(DataClientEvent, u64),
    ) {
        let parts: Vec<&str> =
            frame.split_once('|').map(|(_, b)| b.split(':').collect()).unwrap_or_default();
        if let [kind, minute, close] = parts[..]
            && let (Ok(minute), Ok(close)) = (minute.parse::<i64>(), close.parse::<f64>())
        {
            let bar = bar(minute, close);
            let event = match kind {
                "i" => DataClientEvent::InferredClose(bar),
                _ => DataClientEvent::Bar(BarKline { bar, closed: kind == "c" }),
            };
            out(event, 0);
        }
        self.0.decoded.fetch_add(1, Ordering::SeqCst);
    }

    fn fold(&self, _: &str, _: &mut [&mut L2Book]) -> WebsocketSessionDepthOperation {
        WebsocketSessionDepthOperation::Ignored
    }

    fn seed_cost(&self, _: &DataClientBusStream) -> DataClientBusSeedCost {
        DataClientBusSeedCost {
            pool: "fake-klines",
            market: VenueRateLimitsMarket::Perp,
            weight: 5,
        }
    }

    fn session(&self, _: MarketDataClass, _: &str) -> WebsocketSessionMarketOptions<'static> {
        WebsocketSessionMarketOptions {
            subscribe: None,
            keepalive: None,
            ack_timeout: None,
            idle_threshold: None,
            read_timeout: Duration::from_millis(5),
            backoff: VenueTimingsReconnect {
                initial: Duration::from_millis(20),
                max: Duration::from_millis(20),
                why: "the fake venue's",
            },
            connect_timeout: None,
            notice: None,
        }
    }
}

impl DataClientBusClientVenue for Fills {
    const DISPLAY: &'static str = "the fake venue";
    const MARK_STREAMS_DEFAULT_ON: bool = false;
    const SEEDS_BARS: bool = false;
    const FILLS_BARS: bool = true;
    const DEPTH_LEVELS: usize = 5;

    fn bars_seed(&self, symbol: Symbol, _: BarInterval) -> Result<Vec<Bar>, String> {
        let thread = std::thread::current().name().unwrap_or_default().to_string();
        lock(&self.0.asks).push((symbol.as_str().to_string(), thread));
        let Some((answer, gate)) = lock(&self.0.answers).pop_front() else {
            return Ok(Vec::new());
        };
        let _ = gate.recv();
        answer
    }
}

fn minute() -> BarInterval {
    BarInterval::from_word("1m").expect("a bar interval")
}

/// A client of the fake venue holding one symbol's 1m bars, on a fake wire, at a clock the test moves.
struct Rig {
    rest: Arc<Rest>,
    wire: Arc<FakeWire>,
    clock: Arc<AtomicI64>,
    sink: Arc<RecordingSink>,
    symbol: &'static str,
    _client: DataClientBusClient<Fills>,
}

impl Rig {
    fn new(symbol: &'static str) -> Self {
        let rest = Arc::new(Rest::default());
        let wire = FakeWire::new();
        let clock = Arc::new(AtomicI64::new(T0));
        let now = Arc::clone(&clock);
        let engine = DataClientBusEngine::with_dial(
            Fills(Arc::clone(&rest)),
            row_for_tests("binance", 50),
            wire.dial(),
            Arc::new(move || now.load(Ordering::SeqCst)),
        )
        .expect("the engine serves the fake row");
        let sink = Arc::new(RecordingSink::default());
        let mut client = DataClientBusClient::new(
            Arc::new(engine),
            Arc::clone(&sink) as Arc<dyn DataClientSink>,
            || {},
        );
        client.subscribe_bars(Symbol::new(symbol), minute()).expect("the bars lane");
        let rig = Self { rest, wire, clock, sink, symbol, _client: client };
        wait_until("the first connection", || rig.conn().is_some());
        rig
    }

    /// The newest connection the venue has not reset.
    fn conn(&self) -> Option<Arc<FakeWireConn>> {
        self.wire.conns().into_iter().rev().find(|c| !c.is_reset())
    }

    /// The venue sends `body` on the live connection; back once the lane has it.
    fn push(&self, body: &str) {
        let decoded = self.rest.decoded.load(Ordering::SeqCst);
        self.conn().expect("a live connection").push(&format!("{}@bars|{body}", self.symbol));
        wait_until("the lane to read the frame", || {
            self.rest.decoded.load(Ordering::SeqCst) > decoded
        });
    }

    /// The engine's clock reads `minute` minutes and `secs` seconds after `T0`.
    fn at(&self, minute: i64, secs: i64) {
        self.clock.store(T0 + minute * MINUTE + secs * 1_000, Ordering::SeqCst);
    }

    /// The venue resets the live connection; back once the engine dialled the next.
    fn drop_and_reconnect(&self) {
        let before = self.wire.conns().len();
        self.conn().expect("a live connection").reset();
        wait_until("the next connection", || self.wire.conns().len() > before);
    }

    /// The REST answers the next fill with `answer`, held until the returned gate goes (sent to, or dropped).
    fn rest(&self, answer: Result<Vec<Bar>, String>) -> Sender<()> {
        let (go, gate) = channel();
        lock(&self.rest.answers).push_back((answer, gate));
        go
    }

    /// Each ask of the venue's REST bars: the symbol and the asking thread's name.
    fn asks(&self) -> Vec<(String, String)> {
        lock(&self.rest.asks).clone()
    }

    /// What the lane wrote of its bars, in order: `close m:c`, `fill m:c m:c`, `forming m:c`.
    fn bars(&self) -> Vec<String> {
        let one = |bar: &Bar| format!("{}:{}", (bar.timestamp - T0) / MINUTE, bar.close);
        let said = |call: &SinkCall| match call {
            SinkCall::CloseBar { bar, .. } => Some(format!("close {}", one(bar))),
            SinkCall::FillBars { bars, .. } => {
                Some(format!("fill {}", bars.iter().map(one).collect::<Vec<_>>().join(" ")))
            }
            SinkCall::FormingBar { bar, .. } => Some(format!("forming {}", one(bar))),
            _ => None,
        };
        self.sink.recorded().iter().filter_map(said).collect()
    }

    /// Whether the lane wrote `line` last.
    fn wrote_last(&self, line: &str) -> bool {
        self.bars().last().is_some_and(|last| last == line)
    }

    /// The lane hands bar 0's close live, at 1:01.
    fn closed_bar_zero(&self) {
        self.at(1, 1);
        self.push("c:0:1");
        wait_until("bar 0's close", || self.wrote_last("close 0:1"));
    }
}

/// The fill WARNs said of `symbol`'s lane, from the process's one global capture (the WARN is said on the lane's
/// warm-up thread, which a scoped capture never sees).
fn warns(symbol: &str) -> Vec<CapturedEvent> {
    let series = format!("{symbol}@1m");
    global(TARGET)
        .into_iter()
        .filter(|e| e.level == tracing::Level::WARN && e.field("series") == Some(series.as_str()))
        .collect()
}

/// **A drop across two closes is filled before the next live close**: the lane handed bar 0's close, the connection
/// dropped through bars 1 and 2, and the venue's REST bars for them reach the lane as ONE fill, asked once at the
/// reconnect; the live close that came meanwhile waits in the buffer and goes after it; the REST's forming bar and the
/// bar the lane already had are not handed.
#[test]
fn a_drop_across_two_closes_is_filled_before_the_next_live_close() {
    let rig = Rig::new("TWOCLOSES");
    rig.closed_bar_zero();
    let rest = rig.rest(Ok(vec![bar(0, 1.0), bar(1, 2.0), bar(2, 3.0), bar(3, 3.5)]));
    rig.at(3, 30);
    rig.drop_and_reconnect();
    wait_until("the fill to ask", || rig.asks().len() == 1);
    rig.push("c:3:4.5");
    assert_eq!(rig.bars(), ["close 0:1"], "the live close waits for the fill");
    drop(rest);
    wait_until("the buffered close", || rig.wrote_last("close 3:4.5"));
    assert_eq!(rig.bars(), ["close 0:1", "fill 1:2 2:3", "close 3:4.5"]);
    assert_eq!(rig.asks().len(), 1, "one ask");
}

/// **A buffered close the fill holds gives way to the venue's stored bar**: the socket's first close after the
/// reconnect is bar 1's, truncated to what the new connection saw; the REST's whole bar 1 is handed in the fill, the
/// truncated close is dropped, and the forming bar after it goes on.
#[test]
fn a_truncated_buffered_close_is_replaced_by_the_stored_bar() {
    let rig = Rig::new("TRUNCATED");
    rig.closed_bar_zero();
    let rest = rig.rest(Ok(vec![bar(0, 1.0), bar(1, 7.0), bar(2, 8.0)]));
    rig.at(2, 30);
    rig.drop_and_reconnect();
    wait_until("the fill to ask", || rig.asks().len() == 1);
    rig.push("c:1:5");
    rig.push("f:2:8");
    drop(rest);
    wait_until("the forming bar", || rig.wrote_last("forming 2:8"));
    assert_eq!(rig.bars(), ["close 0:1", "fill 1:7", "forming 2:8"]);
}

/// **A failed fill lets the buffer go as it is and warns once**: the REST read fails, every buffered bar is written
/// in its order, and one WARN names the lane and the failure.
#[test]
fn a_failed_fill_releases_the_buffer_and_warns_once() {
    global(TARGET);
    let rig = Rig::new("FAILS");
    rig.closed_bar_zero();
    let rest = rig.rest(Err("the fake venue's REST is down".into()));
    rig.at(2, 30);
    rig.drop_and_reconnect();
    wait_until("the fill to ask", || rig.asks().len() == 1);
    rig.push("c:1:5");
    rig.push("f:2:6");
    drop(rest);
    wait_until("the buffer", || rig.wrote_last("forming 2:6"));
    assert_eq!(rig.bars(), ["close 0:1", "close 1:5", "forming 2:6"], "the buffer goes as it is");
    wait_until("the WARN", || !warns("FAILS").is_empty());
    let said = warns("FAILS");
    assert_eq!(said.len(), 1, "one WARN: {said:?}");
    assert!(
        said[0].field("error").is_some_and(|e| e.contains("the fake venue's REST is down")),
        "{said:?}"
    );
}

/// **A reconnect inside one period asks once and hands nothing**: no bar closed while the connection was down, so the
/// fill's one ask holds none after bar 0 and nothing is handed or said; the live bars go on.
#[test]
fn a_quick_reconnect_inside_one_period_asks_once_and_hands_nothing() {
    global(TARGET);
    let rig = Rig::new("QUICK");
    rig.closed_bar_zero();
    drop(rig.rest(Ok(vec![bar(0, 1.0), bar(1, 1.5)])));
    rig.at(1, 20);
    rig.drop_and_reconnect();
    wait_until("the fill to ask", || rig.asks().len() == 1);
    rig.push("f:1:1.6");
    wait_until("the forming bar", || rig.wrote_last("forming 1:1.6"));
    assert_eq!(rig.bars(), ["close 0:1", "forming 1:1.6"], "no fill handed");
    assert_eq!(rig.asks().len(), 1, "one ask");
    assert!(warns("QUICK").is_empty(), "nothing said: {:?}", warns("QUICK"));
}

/// **The fill is asked on the engine's seed worker and charged into the ledger**: its REST read runs on
/// `gw-md-seed`, the one worker whose pool gate meters every seed; a charge the ledger refuses fetches nothing, and the
/// fill fails as one that did: the buffer goes, one WARN.
#[test]
fn the_fill_is_charged_into_the_gate() {
    global(TARGET);
    install_refusing_sink_for_tests();
    let admitted = Rig::new("GATED");
    admitted.closed_bar_zero();
    admitted.at(2, 30);
    admitted.drop_and_reconnect();
    wait_until("the fill to ask", || admitted.asks().len() == 1);
    assert_eq!(admitted.asks(), [("GATED".to_string(), "gw-md-seed".to_string())]);

    let refused = Rig::new(REFUSED_IN_TESTS);
    refused.closed_bar_zero();
    refused.at(2, 30);
    refused.drop_and_reconnect();
    wait_until("the refused fill's WARN", || !warns(REFUSED_IN_TESTS).is_empty());
    refused.push("f:2:6");
    wait_until("the forming bar", || refused.wrote_last("forming 2:6"));
    assert!(refused.asks().is_empty(), "a refused charge fetches nothing");
    let said = warns(REFUSED_IN_TESTS);
    assert_eq!(said.len(), 1, "one WARN: {said:?}");
    assert!(said[0].field("error").is_some_and(|e| e.contains("refused")), "{said:?}");
}

/// **A drop while a fill runs is filled after it**: the second drop's hole is kept apart from what the first fill's
/// buffer held before it, and its own fill runs once the first answered, from the close then handed last; what came
/// after the second drop waits for it.
#[test]
fn a_second_drop_while_a_fill_runs_is_filled_after_it() {
    let rig = Rig::new("TWODROPS");
    rig.closed_bar_zero();
    let first = rig.rest(Ok(vec![bar(0, 1.0), bar(1, 2.0)]));
    let second = rig.rest(Ok(vec![bar(2, 3.0), bar(3, 4.0)]));
    rig.at(5, 30);
    rig.drop_and_reconnect();
    wait_until("the first fill to ask", || rig.asks().len() == 1);
    rig.push("c:2:3");
    rig.drop_and_reconnect();
    drop(first);
    wait_until("the second fill to ask", || rig.asks().len() == 2);
    rig.push("c:4:5");
    assert_eq!(rig.bars(), ["close 0:1", "fill 1:2", "close 2:3"], "the second hole waits");
    drop(second);
    wait_until("the last close", || rig.wrote_last("close 4:5"));
    assert_eq!(rig.bars(), ["close 0:1", "fill 1:2", "close 2:3", "fill 3:4", "close 4:5"]);
}

/// **A close the fill holds is dropped however late it comes**: the fill answered and was handed while nothing waited
/// in its buffer (a quiet market), and the lane hands live again. The stream then closes bar 2 by inference, cut off
/// at the drop (a decoder that closes a bar at its successor's first push keeps its state across the reconnect), and
/// sends bar 1's close again: neither is handed, for the venue's stored bars were. The forming bar goes on, and the
/// next new close is handed once.
#[test]
fn a_close_the_fill_holds_is_dropped_however_late_it_comes() {
    let rig = Rig::new("LATECLOSE");
    rig.closed_bar_zero();
    drop(rig.rest(Ok(vec![bar(0, 1.0), bar(1, 2.0), bar(2, 3.0), bar(3, 3.5)])));
    rig.at(3, 30);
    rig.drop_and_reconnect();
    wait_until("the fill", || rig.wrote_last("fill 1:2 2:3"));
    // A forming bar the lane wrote: the fill let its buffer go, so what comes now is handed as it comes.
    rig.push("f:3:3.6");
    wait_until("the forming bar", || rig.wrote_last("forming 3:3.6"));
    rig.push("i:2:9");
    rig.push("c:1:8");
    rig.push("c:3:4");
    wait_until("bar 3's close", || rig.wrote_last("close 3:4"));
    assert_eq!(rig.bars(), ["close 0:1", "fill 1:2 2:3", "forming 3:3.6", "close 3:4"]);
}
