//! The engine on a BORROWED connection, over a fake venue hand ([`Lent`]): no thread and no dial, the hand opened once
//! and lazily, a failed open remembered for the venue's backoff, a refused subscribe that holds nothing, a dependent
//! stream held first and let go last, the cap counting the venue's own places, every pushed event routed to its own
//! stream (the price check, the bar seed to its asker alone, the label on change, the status as the venue said it), the
//! venue's outage voice, the replay, the hand-off that never holds the venue's reader back; and a session's client on
//! it (the price lane, the bars that are no last-price snapshot).

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use vike_data::market_data_limits::{
    MarketDataClass, MarketDataLimits, MarketDataOwnership, MarketDataSeed, MarketDataSubscribe,
};
use vike_data::{DataClient, DataClientError, DataClientSink, RecordingSink, SinkCall};
use vike_marketdata::interval::BarInterval;
use vike_marketdata::{Bar, L2Book, Symbol, TickQuote};
use vike_model::{
    InstrumentKey, SeriesKey, StreamDelay, StreamLabel, StreamStatus, StreamWord, Venue,
};
use vike_venues::venue_timings::VenueTimingsReconnect;

use super::DataClientBusPush;
use crate::data_client::bus::DataClientBusSpecEvent;
use crate::data_client::bus::client::{DataClientBusClient, DataClientBusClientVenue};
use crate::data_client::bus::engine::{
    DataClientBusDecoder, DataClientBusDial, DataClientBusDialError, DataClientBusEngine,
    DataClientBusFrame, DataClientBusHolder, DataClientBusHolderEvent, DataClientBusLease,
    DataClientBusStream, DataClientBusVenue, DataClientBusVoice, DataClientBusWire,
};
use crate::data_client::bus::seed::DataClientBusPriority;
use crate::data_client::event::DataClientEvent;
use crate::depth::WebsocketSessionDepthOperation;
use crate::websocket_session::market::WebsocketSessionMarketOptions;

/// What the fake hand does and saw.
#[derive(Default)]
struct Hand {
    push: Mutex<Option<DataClientBusPush>>,
    opens: AtomicUsize,
    closes: AtomicUsize,
    /// How many opens fail before one works.
    failing_opens: AtomicUsize,
    /// `sub <name>`, `join <name>` and `unsub <name>`, in order.
    calls: Mutex<Vec<String>>,
    refused: Mutex<HashSet<String>>,
    places: AtomicUsize,
    /// Its top streams say no gaps (ctrader's: its outage is the recorder's tape hole alone).
    quiet_top: AtomicBool,
}

impl Hand {
    fn calls(&self) -> Vec<String> {
        std::mem::take(&mut *self.calls.lock().unwrap())
    }

    fn push(&self) -> DataClientBusPush {
        self.push.lock().unwrap().clone().expect("the hand is open")
    }
}

/// The fake venue: its hand, a `QUEUE`-event hand-off, and, with `PRICE`, a price lane (fxcm, whose caps row states no
/// live data) in place of ctrader's quotes and bars.
struct Lent<const QUEUE: usize = 0, const PRICE: bool = false>(Arc<Hand>);

fn word(stream: &DataClientBusStream) -> String {
    match stream {
        DataClientBusStream::Top(_) => "top".into(),
        DataClientBusStream::Bars(_, interval) => format!("bars:{interval}"),
        DataClientBusStream::Trades(_) => "trades".into(),
        DataClientBusStream::Book(_) | DataClientBusStream::ShallowBook(_) => "book".into(),
        DataClientBusStream::Mark(_) => "mark".into(),
    }
}

impl<const QUEUE: usize, const PRICE: bool> DataClientBusVenue for Lent<QUEUE, PRICE> {
    const VENUE: Venue = if PRICE { Venue::Fxcm } else { Venue::Ctrader };
    const PUSH_QUEUE: usize = QUEUE;

    fn wire(
        &self,
        stream: &DataClientBusStream,
    ) -> Result<DataClientBusWire, vike_utility::errors::CarriedRefusal> {
        let name = format!("{}@{}", stream.symbol().as_str(), word(stream));
        Ok(DataClientBusWire { route: "lent://actor".into(), name })
    }

    fn dial_url(&self, _: &str, _: &[&str]) -> String {
        unreachable!("a borrowed connection is never dialled")
    }

    fn subscribe_frame(&self, _: &[&str], _: u64) -> String {
        unreachable!("a borrowed connection writes no message")
    }

    fn unsubscribe_frame(&self, _: &[&str], _: u64) -> String {
        unreachable!("a borrowed connection writes no message")
    }

    fn frame_stream<'f>(&self, _: &'f str) -> DataClientBusFrame<'f> {
        unreachable!("a borrowed connection reads no frame")
    }

    fn decode(
        &self,
        _: &DataClientBusStream,
        _: &mut DataClientBusDecoder,
        _: &str,
        _: &mut dyn FnMut(DataClientEvent, u64),
    ) {
        unreachable!("a borrowed connection's events come decoded")
    }

    fn fold(&self, _: &str, _: &mut [&mut L2Book]) -> WebsocketSessionDepthOperation {
        unreachable!("a borrowed connection folds no book")
    }

    fn session(&self, _: MarketDataClass, _: &str) -> WebsocketSessionMarketOptions<'static> {
        WebsocketSessionMarketOptions {
            subscribe: None,
            keepalive: None,
            ack_timeout: None,
            idle_threshold: None,
            read_timeout: Duration::from_millis(5),
            // ibkr's `REDIAL_AFTER`: a failed open stands 30 s, flat.
            backoff: VenueTimingsReconnect {
                initial: Duration::from_secs(30),
                max: Duration::from_secs(30),
                why: "the fake hand's",
            },
            connect_timeout: None,
            notice: None,
        }
    }

    fn borrow_open(&self, push: DataClientBusPush) -> Result<(), DataClientBusDialError> {
        self.0.opens.fetch_add(1, Ordering::SeqCst);
        let failing = self.0.failing_opens.load(Ordering::SeqCst);
        if failing > 0 {
            self.0.failing_opens.store(failing - 1, Ordering::SeqCst);
            return Err("the gateway gate refused the dial".into());
        }
        *self.0.push.lock().unwrap() = Some(push);
        Ok(())
    }

    fn borrow_subscribe(
        &self,
        _: &DataClientBusStream,
        name: &str,
        joining: bool,
    ) -> Result<(), DataClientError> {
        if self.0.refused.lock().unwrap().contains(name) {
            return Err(DataClientError::Subscribe(format!("lent: {name} was refused").into()));
        }
        let call = if joining { format!("join {name}") } else { format!("sub {name}") };
        self.0.calls.lock().unwrap().push(call);
        Ok(())
    }

    fn borrow_unsubscribe(&self, _: &DataClientBusStream, name: &str) {
        self.0.calls.lock().unwrap().push(format!("unsub {name}"));
    }

    fn borrow_close(&self) {
        self.0.closes.fetch_add(1, Ordering::SeqCst);
    }

    /// ctrader's: trend bars stand on their symbol's spots.
    fn requires(&self, stream: &DataClientBusStream) -> Option<DataClientBusStream> {
        match stream {
            DataClientBusStream::Bars(symbol, _) => Some(DataClientBusStream::Top(*symbol)),
            _ => None,
        }
    }

    fn places_in_use(&self, class: MarketDataClass) -> usize {
        if class == MarketDataClass::Top { self.0.places.load(Ordering::SeqCst) } else { 0 }
    }

    fn voice(&self, stream: &DataClientBusStream) -> DataClientBusVoice {
        let top = stream.class() == MarketDataClass::Top;
        DataClientBusVoice {
            gaps: top && !self.0.quiet_top.load(Ordering::SeqCst),
            ..Default::default()
        }
    }
}

impl<const QUEUE: usize, const PRICE: bool> DataClientBusClientVenue for Lent<QUEUE, PRICE> {
    const DISPLAY: &'static str = "the lent link";
    const MARK_STREAMS_DEFAULT_ON: bool = false;
    const SEEDS_BARS: bool = false;
    const DEPTH_LEVELS: usize = 5;
    const PRICE_LANE: bool = PRICE;
    const BAR_CLOSE_TICK: bool = false;
}

/// A borrowed row: `top` quote streams, 32 bar streams, ONE connection, no seed of the engine's.
fn row(top: usize) -> MarketDataLimits {
    MarketDataLimits {
        venue: "ctrader",
        ownership: MarketDataOwnership::Borrowed,
        subscribe: MarketDataSubscribe::InPlace,
        streams_per_connection: [None, Some(top), None, Some(32)],
        max_connections: Some(1),
        max_subscriptions: None,
        ceiling: None,
        dial_spacing: Duration::ZERO,
        args_per_op: 1,
        subscribe_pacing: None,
        seed: MarketDataSeed::Snapshot,
        seed_budget_percent: 0,
        reseed_window: Duration::ZERO,
        poll: None,
    }
}

/// Where the test clock starts (epoch ms).
const T0: i64 = 1_800_000_000_000;

/// An engine of `venue` on `row`, on a clock the test moves, and that clock. Its dial fails the test if asked.
fn on_clock<V: DataClientBusVenue>(
    venue: V,
    row: MarketDataLimits,
) -> (DataClientBusEngine<V>, Arc<AtomicI64>) {
    let clock = Arc::new(AtomicI64::new(T0));
    let now = Arc::clone(&clock);
    let dial: DataClientBusDial =
        Arc::new(|_, _| panic!("the engine dialled a connection it borrows"));
    let engine = DataClientBusEngine::with_dial(
        venue,
        row,
        dial,
        Arc::new(move || now.load(Ordering::SeqCst)),
    )
    .expect("the engine serves a borrowed row");
    (engine, clock)
}

/// ctrader's shape: no hand-off, its quotes and bars.
fn lent(hand: &Arc<Hand>, top: usize) -> DataClientBusEngine<Lent> {
    on_clock(Lent(Arc::clone(hand)), row(top)).0
}

/// What a holder heard, one line an event (the hand's open and the session's `Live` not written).
#[derive(Default)]
struct Heard(Mutex<Vec<String>>);

impl Heard {
    fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.0.lock().unwrap())
    }
}

fn said(status: StreamStatus) -> String {
    match status {
        StreamStatus::GapStart { at_timestamp_ms } => format!("gap@{at_timestamp_ms}"),
        StreamStatus::Live { gap_started_timestamp_ms } => {
            format!("live@{gap_started_timestamp_ms:?}")
        }
        other => format!("{other:?}"),
    }
}

impl DataClientBusHolder for Heard {
    fn event(&self, _: &DataClientBusStream, event: DataClientBusHolderEvent<'_>) {
        let line = match event {
            DataClientBusHolderEvent::Data(DataClientEvent::Quote(q), _) => {
                format!("quote {}", q.bid)
            }
            DataClientBusHolderEvent::Data(DataClientEvent::BarSeed(bars), _) => {
                format!("seed {}", bars.len())
            }
            DataClientBusHolderEvent::Data(DataClientEvent::Delay(word, delay), _) => {
                format!("delay {word} {delay:?}")
            }
            DataClientBusHolderEvent::Data(DataClientEvent::Status(word, status), _) => {
                format!("said {word} {}", said(*status))
            }
            DataClientBusHolderEvent::Data(other, _) => format!("data {other:?}"),
            DataClientBusHolderEvent::Health(status) => said(status),
            DataClientBusHolderEvent::Down(_) => "down".into(),
            DataClientBusHolderEvent::Book(_) => "book".into(),
            DataClientBusHolderEvent::Open | DataClientBusHolderEvent::Live => return,
        };
        self.0.lock().unwrap().push(line);
    }
}

fn hold<V: DataClientBusVenue>(
    engine: &DataClientBusEngine<V>,
    stream: DataClientBusStream,
    heard: &Arc<Heard>,
) -> Result<DataClientBusLease, DataClientError> {
    let holder = Arc::clone(heard) as Arc<dyn DataClientBusHolder>;
    engine.hold(stream, holder, None, DataClientBusPriority::Other)
}

fn top(symbol: &str) -> DataClientBusStream {
    DataClientBusStream::Top(Symbol::new(symbol))
}

fn minute() -> BarInterval {
    BarInterval::from_word("1m").expect("a bar interval")
}

fn bars(symbol: &str) -> DataClientBusStream {
    DataClientBusStream::Bars(Symbol::new(symbol), minute())
}

fn series(symbol: &str) -> SeriesKey {
    let instrument = InstrumentKey { venue: Venue::Ctrader, symbol: Symbol::new(symbol) };
    SeriesKey { instrument, interval: minute() }
}

fn quote(bid: f64, ask: f64) -> TickQuote {
    TickQuote {
        timestamp: T0,
        local_timestamp: 0,
        bid,
        ask,
        bid_size: 0.0,
        ask_size: 0.0,
        symbol: Symbol::default(),
    }
}

fn quote_of(symbol: &str, bid: f64, ask: f64) -> DataClientBusSpecEvent<'static> {
    DataClientBusSpecEvent::Quote { symbol: Symbol::new(symbol), quote: quote(bid, ask) }
}

/// **A borrowed row is served with no thread and no dial**: building the engine opens nothing; the first stream opens
/// the hand once, every stream is ONE subscribe through it however many hold it (a later holder's `join` only), and
/// the last holder's leaving is its one unsubscribe; one connection carries every class.
#[test]
fn a_borrowed_connection_is_opened_once_lazily_and_subscribed_once_per_stream() {
    let hand = Arc::new(Hand::default());
    let engine = lent(&hand, 32);
    assert_eq!(hand.opens.load(Ordering::SeqCst), 0, "building the engine opens nothing");
    let (a, b) = (Arc::new(Heard::default()), Arc::new(Heard::default()));
    let first = hold(&engine, top("EURUSD"), &a).expect("held");
    let second = hold(&engine, top("EURUSD"), &b).expect("joined");
    let other = hold(&engine, top("USDJPY"), &a).expect("held");
    assert_eq!(hand.opens.load(Ordering::SeqCst), 1, "the hand opens once");
    assert_eq!(hand.calls(), ["sub EURUSD@top", "join EURUSD@top", "sub USDJPY@top"]);
    let connections = engine.connections();
    assert_eq!(connections.len(), 1, "one connection: {connections:?}");
    assert_eq!(connections[0].streams, ["EURUSD@top", "USDJPY@top"]);

    drop(first);
    assert!(hand.calls().is_empty(), "a holder stays");
    drop(second);
    assert_eq!(hand.calls(), ["unsub EURUSD@top"], "its last holder left");
    drop(other);
    assert_eq!(hand.calls(), ["unsub USDJPY@top"]);
    assert!(engine.connections().is_empty());
    drop(engine);
    assert_eq!(hand.closes.load(Ordering::SeqCst), 1, "the engine's end lets the connection go");
}

/// **A failed open is remembered for the venue's session backoff** (ibkr's `REDIAL_AFTER`): every hold inside it is
/// answered the same words and asks the venue nothing; past it, the next hold opens the hand again.
#[test]
fn a_failed_open_is_remembered_for_the_backoff_and_asks_nothing_inside_it() {
    let hand = Arc::new(Hand::default());
    hand.failing_opens.store(1, Ordering::SeqCst);
    let (engine, clock) = on_clock(Lent::<0, false>(Arc::clone(&hand)), row(16));
    let heard = Arc::new(Heard::default());
    let words = |held: Result<DataClientBusLease, DataClientError>| {
        format!("{:?}", held.expect_err("refused"))
    };
    let first = words(hold(&engine, top("AAPL"), &heard));
    assert!(
        first.contains("bridge.market_data.no_connection")
            && first.contains(
                "ctrader: no market-data connection for AAPL: the gateway gate refused the dial"
            ),
        "{first}"
    );
    clock.fetch_add(29_999, Ordering::SeqCst);
    assert_eq!(words(hold(&engine, top("MSFT"), &heard)), first, "the same words, nothing asked");
    assert_eq!(hand.opens.load(Ordering::SeqCst), 1);
    assert!(hand.calls().is_empty(), "nothing subscribed");
    clock.fetch_add(1, Ordering::SeqCst);
    let _held = hold(&engine, top("MSFT"), &heard).expect("the backoff ran: the hand opens again");
    assert_eq!(hand.opens.load(Ordering::SeqCst), 2);
    assert_eq!(hand.calls(), ["sub MSFT@top"]);
}

/// **A subscribe the hand refuses is that hold's error, and holds nothing**: no stream, no unsubscribe, the connection
/// and every other stream untouched (a refusal is no transport end: ctrader's connection is its order socket).
#[test]
fn a_refused_subscribe_is_the_holds_error_and_holds_nothing() {
    let hand = Arc::new(Hand::default());
    let engine = lent(&hand, 32);
    let heard = Arc::new(Heard::default());
    let _kept = hold(&engine, top("EURUSD"), &heard).expect("held");
    hand.refused.lock().unwrap().insert("XAUUSD@top".into());
    let refused = format!("{:?}", hold(&engine, top("XAUUSD"), &heard).expect_err("refused"));
    assert!(refused.contains("lent: XAUUSD@top was refused"), "{refused}");
    assert_eq!(hand.calls(), ["sub EURUSD@top"], "no unsubscribe of a stream never subscribed");
    assert_eq!(engine.connections()[0].streams, ["EURUSD@top"]);
    hand.push().deliver(quote_of("EURUSD", 1.1, 1.2));
    assert_eq!(heard.take(), ["quote 1.1"], "the held stream goes on");
}

/// **A dependent stream holds the one it stands on first and lets it go last** (ctrader's trend bars on their symbol's
/// spots, decision 0193): releasing the quote key keeps the spots of the bar key of the same symbol, and the bar key's
/// end unsubscribes its trend bars before the spots.
#[test]
fn a_dependent_stream_holds_the_one_it_stands_on_first_and_lets_it_go_last() {
    let hand = Arc::new(Hand::default());
    let engine = lent(&hand, 32);
    let heard = Arc::new(Heard::default());
    let bar_key = hold(&engine, bars("EURUSD"), &heard).expect("held");
    assert_eq!(hand.calls(), ["sub EURUSD@top", "sub EURUSD@bars:1m"], "the spots first");
    let quote_key = hold(&engine, top("EURUSD"), &heard).expect("held");
    assert_eq!(hand.calls(), ["join EURUSD@top"], "the quote key joins the spots");
    drop(quote_key);
    assert!(hand.calls().is_empty(), "the bar key still stands on the spots");
    drop(bar_key);
    assert_eq!(hand.calls(), ["unsub EURUSD@bars:1m", "unsub EURUSD@top"], "the trend bars first");
}

/// **The cap counts the streams holders asked for and the places the venue's own readers hold** (dukascopy's rate and
/// terms readers), never a stream only a dependant holds (ctrader's bar keys' spots), and refuses past it by its
/// symbols.
#[test]
fn the_cap_counts_the_asked_streams_and_the_venues_own_places() {
    let hand = Arc::new(Hand::default());
    let engine = lent(&hand, 2);
    let heard = Arc::new(Heard::default());
    let _bars = hold(&engine, bars("GBPUSD"), &heard).expect("a bar key is no quote stream");
    let _a = hold(&engine, top("EURUSD"), &heard).expect("one");
    let b = hold(&engine, top("USDJPY"), &heard).expect("two");
    let full = format!("{:?}", hold(&engine, top("AUDUSD"), &heard).expect_err("full"));
    assert!(full.contains("bridge.market_data.symbols_full") && full.contains("(2)"), "{full}");
    let joined = format!("{:?}", hold(&engine, top("GBPUSD"), &heard).expect_err("full"));
    assert!(
        joined.contains("symbols_full"),
        "a quote key on a bar key's spots counts now: {joined}"
    );
    drop(b);
    hand.places.store(1, Ordering::SeqCst);
    let held =
        format!("{:?}", hold(&engine, top("USDJPY"), &heard).expect_err("a place is the venue's"));
    assert!(held.contains("symbols_full"), "{held}");
}

/// **Every pushed event reaches its own stream's holders**: a quote passes the price check (owner ruling B-11), a label
/// is told when first known and when it changes and to a later holder at once, a status as the venue said it, and an
/// event of no held stream is dropped and counted.
#[test]
fn pushed_events_reach_their_own_streams_checked_labelled_and_said_as_the_venue_said_them() {
    let hand = Arc::new(Hand::default());
    let engine = lent(&hand, 32);
    let (eur, jpy) = (Arc::new(Heard::default()), Arc::new(Heard::default()));
    let _eur = hold(&engine, top("EURUSD"), &eur).expect("held");
    let _jpy = hold(&engine, top("USDJPY"), &jpy).expect("held");
    let push = hand.push();
    push.deliver(quote_of("EURUSD", 1.1, 1.2));
    push.deliver(quote_of("EURUSD", 1.3, 1.2));
    push.deliver(quote_of("EURUSD", 0.0, 1.2));
    push.deliver(quote_of("EURUSD", f64::NAN, 1.2));
    let quotes = StreamWord::Lane(StreamLabel::Quotes);
    for delay in [StreamDelay::Frozen, StreamDelay::Frozen, StreamDelay::RealTime] {
        push.deliver(DataClientBusSpecEvent::Delay { symbol: "EURUSD", stream: quotes, delay });
    }
    let hole = StreamStatus::GapStart { at_timestamp_ms: 7 };
    let tape = StreamWord::TapeHole;
    push.deliver(DataClientBusSpecEvent::Status { symbol: "EURUSD", stream: tape, status: hole });
    assert_eq!(
        eur.take(),
        ["quote 1.1", "delay quotes Frozen", "delay quotes RealTime", "said tape-hole gap@7",],
        "a crossed, a non-positive and a non-finite quote are dropped; a label is told on change"
    );
    assert!(jpy.take().is_empty(), "nothing of another stream");
    let later = Arc::new(Heard::default());
    let _later = hold(&engine, top("EURUSD"), &later).expect("joined");
    assert_eq!(later.take(), ["delay quotes RealTime"], "a later holder hears the label at once");
    let before = engine.unroutable();
    push.deliver(quote_of("XAUUSD", 1.0, 1.1));
    assert_eq!(engine.unroutable(), before + 1, "a tick of no held stream");
}

/// **A bar seed answers the holders whose subscribe asked it, and no other** (a seed REPLACES a running series).
#[test]
fn a_bar_seed_reaches_only_the_holders_whose_subscribe_asked_it() {
    let hand = Arc::new(Hand::default());
    let engine = lent(&hand, 32);
    let (first, second) = (Arc::new(Heard::default()), Arc::new(Heard::default()));
    let seed = |n: i64| DataClientBusSpecEvent::BarSeed {
        key: series("EURUSD"),
        bars: (0..n).map(|i| Bar::ohlcv(i * 60_000, 1.0, 1.0, 1.0, 1.0, 1.0)).collect(),
    };
    let _first = hold(&engine, bars("EURUSD"), &first).expect("held");
    hand.push().deliver(seed(3));
    let _second = hold(&engine, bars("EURUSD"), &second).expect("joined");
    assert_eq!(hand.calls(), ["sub EURUSD@top", "sub EURUSD@bars:1m", "join EURUSD@bars:1m"]);
    hand.push().deliver(seed(2));
    let closed = DataClientBusSpecEvent::Bar {
        key: series("EURUSD"),
        bar: Bar::ohlcv(180_000, 1.0, 1.0, 1.0, 1.0, 1.0),
        closed: true,
    };
    hand.push().deliver(closed);
    assert_eq!(
        first.take().iter().filter(|l| l.starts_with("seed")).collect::<Vec<_>>(),
        ["seed 3"]
    );
    let heard = second.take();
    assert_eq!(heard.iter().filter(|l| l.starts_with("seed")).collect::<Vec<_>>(), ["seed 2"]);
    assert!(
        heard.iter().any(|l| l.starts_with("data Bar")),
        "a bar reaches every holder: {heard:?}"
    );
}

/// **The venue's outage voice**: `Down` opens ONE gap at its time on every stream whose voice says gaps (a repeat opens
/// none), a holder joining meanwhile hears it at once, a holder leaving hears its `Live`, and `Up` closes it; a stream
/// that says no gaps (ctrader's, whose tape hole is said by the venue) hears only that the connection went down.
#[test]
fn the_venues_down_opens_one_gap_its_up_closes_it_and_a_leaver_hears_live() {
    let hand = Arc::new(Hand::default());
    let engine = lent(&hand, 32);
    let (a, b, quiet) =
        (Arc::new(Heard::default()), Arc::new(Heard::default()), Arc::new(Heard::default()));
    let _a = hold(&engine, top("AAPL"), &a).expect("held");
    let b_lease = hold(&engine, top("AAPL"), &b).expect("joined");
    let _quiet = hold(&engine, bars("MSFT"), &quiet).expect("held");
    let push = hand.push();
    push.deliver(DataClientBusSpecEvent::Down { at_ms: 5 });
    push.deliver(DataClientBusSpecEvent::Down { at_ms: 9 });
    assert_eq!(a.take(), ["down", "gap@5"], "one gap, at the venue's time");
    assert_eq!(quiet.take(), ["down"], "a stream that says no gaps opens none");
    let late = Arc::new(Heard::default());
    let _late = hold(&engine, top("AAPL"), &late).expect("joined");
    assert_eq!(late.take(), ["gap@5"], "a holder joining meanwhile hears the open gap");
    let fresh = Arc::new(Heard::default());
    let _fresh = hold(&engine, top("TSLA"), &fresh).expect("held");
    assert!(fresh.take().is_empty(), "a stream started meanwhile waits for the venue's word");
    push.deliver(DataClientBusSpecEvent::Down { at_ms: 9 });
    assert_eq!(fresh.take(), ["gap@9"], "at the venue's next Down, at its time");
    assert!(a.take().is_empty(), "no gap is nested");
    drop(b_lease);
    assert_eq!(b.take(), ["down", "gap@5", "live@Some(5)"], "a leaver's window is closed");
    push.deliver(DataClientBusSpecEvent::Up);
    assert_eq!(a.take(), ["live@Some(5)"]);
    assert_eq!(late.take(), ["live@Some(5)"]);

    hand.quiet_top.store(true, Ordering::SeqCst);
    let ctrader = Arc::new(Heard::default());
    let _ctrader = hold(&engine, top("EURUSD"), &ctrader).expect("held");
    push.deliver(DataClientBusSpecEvent::Down { at_ms: 11 });
    assert_eq!(ctrader.take(), ["down"], "no quotes gap: its own tape hole is the recorder's");
}

/// **The replay** ([`DataClientBusPush::reopened`]): every held stream is asked again through the hand, the streams
/// others stand on first; a refusal during it is the replay's error.
#[test]
fn reopened_asks_every_held_stream_again_the_ones_others_stand_on_first() {
    let hand = Arc::new(Hand::default());
    let engine = lent(&hand, 32);
    let heard = Arc::new(Heard::default());
    let _bars = hold(&engine, bars("EURUSD"), &heard).expect("held");
    let _top = hold(&engine, top("USDJPY"), &heard).expect("held");
    hand.calls();
    hand.push().reopened().expect("replayed");
    let calls = hand.calls();
    assert_eq!(calls.len(), 3, "{calls:?}");
    assert_eq!(
        calls.last().map(String::as_str),
        Some("sub EURUSD@bars:1m"),
        "the dependant last: {calls:?}"
    );
    assert!(calls.iter().all(|c| c.starts_with("sub ")), "a replay is no join: {calls:?}");
    hand.refused.lock().unwrap().insert("USDJPY@top".into());
    assert!(hand.push().reopened().is_err(), "a refused replay says so");
}

/// A holder that holds the venue's reader back: it waits on its first quote until the test lets it go.
struct Slow {
    quotes: AtomicUsize,
    downs: AtomicUsize,
    first: Mutex<Option<Receiver<()>>>,
}

impl DataClientBusHolder for Slow {
    fn event(&self, _: &DataClientBusStream, event: DataClientBusHolderEvent<'_>) {
        match event {
            DataClientBusHolderEvent::Data(DataClientEvent::Quote(_), _) => {
                self.quotes.fetch_add(1, Ordering::SeqCst);
                if let Some(go) = self.first.lock().unwrap().take() {
                    let _ = go.recv();
                }
            }
            DataClientBusHolderEvent::Down(_) => {
                self.downs.fetch_add(1, Ordering::SeqCst);
            }
            _ => {}
        }
    }
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < until, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// **The hand-off never holds the venue's reader back** (`PUSH_QUEUE`, dukascopy's sidecar reader): behind a holder that
/// does not take, the venue's pushes return at once, the ticks past the bound are dropped, and a `Down` waits for room
/// and is never dropped.
#[test]
fn the_hand_off_never_holds_the_venues_reader_back_and_drops_ticks_past_its_bound() {
    let hand = Arc::new(Hand::default());
    let (engine, _clock) = on_clock(Lent::<2, false>(Arc::clone(&hand)), row(8));
    let (go, first) = channel();
    let slow = Arc::new(Slow {
        quotes: AtomicUsize::new(0),
        downs: AtomicUsize::new(0),
        first: Mutex::new(Some(first)),
    });
    let _held = engine
        .hold(
            top("EURUSD"),
            Arc::clone(&slow) as Arc<dyn DataClientBusHolder>,
            None,
            DataClientBusPriority::Other,
        )
        .expect("held");
    let push = hand.push();
    push.deliver(quote_of("EURUSD", 1.0, 1.1));
    wait_until("the drain holds the first quote", || slow.quotes.load(Ordering::SeqCst) == 1);
    let reader = std::thread::spawn(move || {
        for i in 0..9 {
            push.deliver(quote_of("EURUSD", 1.0 + f64::from(i), 2.0 + f64::from(i)));
        }
        push
    });
    let push = reader.join().expect("the venue's reader was never held back");
    go.send(()).expect("the holder waits");
    wait_until("the held ticks", || slow.quotes.load(Ordering::SeqCst) == 3);
    push.deliver(DataClientBusSpecEvent::Down { at_ms: 1 });
    wait_until("the down", || slow.downs.load(Ordering::SeqCst) == 1);
    assert_eq!(
        slow.quotes.load(Ordering::SeqCst),
        3,
        "the bound's two and the one in hand; the rest dropped"
    );
}

/// **A session's client on a borrowed connection**: a label and a status reach the sink under the venue's word, a bar
/// seed is the series' seed, a bars fill is ONE fill (never its bars as closes), and a bar that is no last-price
/// snapshot (`BAR_CLOSE_TICK` off: ctrader's) reaches the bar lane alone.
#[test]
fn a_client_writes_the_venues_words_its_seed_and_bars_that_tick_no_bar_close() {
    let hand = Arc::new(Hand::default());
    let engine = Arc::new(lent(&hand, 32));
    let sink = Arc::new(RecordingSink::default());
    let mut client = DataClientBusClient::new(
        Arc::clone(&engine),
        Arc::clone(&sink) as Arc<dyn DataClientSink>,
        || {},
    );
    client.subscribe_quotes(Symbol::new("EURUSD")).expect("quotes");
    client.subscribe_bars(Symbol::new("EURUSD"), minute()).expect("bars");
    let push = hand.push();
    let quotes = StreamWord::Lane(StreamLabel::Quotes);
    push.deliver(DataClientBusSpecEvent::Delay {
        symbol: "EURUSD",
        stream: quotes,
        delay: StreamDelay::Frozen,
    });
    let hole = StreamStatus::GapStart { at_timestamp_ms: 7 };
    push.deliver(DataClientBusSpecEvent::Status {
        symbol: "EURUSD",
        stream: StreamWord::TapeHole,
        status: hole,
    });
    let seed = vec![Bar::ohlcv(0, 1.0, 1.0, 1.0, 1.0, 1.0)];
    push.deliver(DataClientBusSpecEvent::BarSeed { key: series("EURUSD"), bars: seed });
    let bar = Bar::ohlcv(60_000, 1.0, 1.0, 1.0, 1.0, 1.0);
    push.deliver(DataClientBusSpecEvent::Bar { key: series("EURUSD"), bar, closed: true });
    let fill = vec![
        Bar::ohlcv(120_000, 2.0, 2.0, 2.0, 2.0, 1.0),
        Bar::ohlcv(180_000, 3.0, 3.0, 3.0, 3.0, 1.0),
    ];
    push.deliver(DataClientBusSpecEvent::BarFill { key: series("EURUSD"), bars: fill.clone() });
    assert_eq!(sink.data_delays().len(), 1, "{:?}", sink.data_delays());
    assert_eq!(sink.data_delays()[0].2, "quotes");
    let statuses = sink.stream_statuses();
    assert!(
        statuses.iter().any(|(_, s, w, st)| s == "EURUSD" && w == "tape-hole" && *st == hole),
        "{statuses:?}"
    );
    assert!(
        !statuses.iter().any(|(_, _, w, _)| w == "quotes"),
        "the venue's word alone: {statuses:?}"
    );
    assert_eq!(sink.seeded_bars().len(), 1);
    assert_eq!(sink.closed_bars().len(), 1, "a fill's bars are no closes");
    let fills: Vec<Vec<Bar>> = sink
        .recorded()
        .into_iter()
        .filter_map(|call| match call {
            SinkCall::FillBars { bars, .. } => Some(bars),
            _ => None,
        })
        .collect();
    assert_eq!(fills, [fill], "the venue's fill reaches the bar lane as ONE fill");
    assert!(
        !sink.recorded().iter().any(|call| matches!(call, SinkCall::BarCloseTick { .. })),
        "a bar that is no last-price snapshot"
    );
}

/// **The two teardown verbs**: a `begin_shutdown` lets every stream go and keeps the client usable (the next session
/// subscribes on it); a `shutdown` lets go of the engine too, so an engine only this client held ends with it and its
/// borrowed connection closes (ibkr's data client, ctrader's data-only actor), and a later subscribe is refused.
#[test]
fn begin_shutdown_keeps_the_client_and_shutdown_ends_an_engine_only_it_held() {
    let hand = Arc::new(Hand::default());
    let engine = Arc::new(lent(&hand, 32));
    let sink: Arc<dyn DataClientSink> = Arc::new(RecordingSink::default());
    let mut client = DataClientBusClient::new(engine, sink, || {});
    client.subscribe_quotes(Symbol::new("EURUSD")).expect("quotes");
    client.begin_shutdown();
    assert_eq!(hand.calls(), ["sub EURUSD@top", "unsub EURUSD@top"]);
    client.subscribe_quotes(Symbol::new("EURUSD")).expect("the client is still usable");
    assert_eq!(hand.closes.load(Ordering::SeqCst), 0);
    client.shutdown();
    assert_eq!(hand.calls(), ["sub EURUSD@top", "unsub EURUSD@top"]);
    assert_eq!(hand.closes.load(Ordering::SeqCst), 1, "the engine went with its only client");
    let refused =
        format!("{:?}", client.subscribe_quotes(Symbol::new("EURUSD")).expect_err("shut down"));
    assert!(refused.contains("shut down"), "{refused}");
}

/// **A venue's price lane is served though its caps row states no live data** (`PRICE_LANE`: fxcm's), and every other
/// lane still asks the caps row.
#[test]
fn a_price_lane_serves_quotes_the_caps_row_does_not_list_and_nothing_else() {
    let hand = Arc::new(Hand::default());
    let engine = Arc::new(on_clock(Lent::<0, true>(Arc::clone(&hand)), row(16)).0);
    let sink: Arc<dyn DataClientSink> = Arc::new(RecordingSink::default());
    let mut client = DataClientBusClient::new(engine, sink, || {});
    client.subscribe_quotes(Symbol::new("EURUSD")).expect("the price lane");
    assert_eq!(hand.calls(), ["sub EURUSD@top"]);
    assert!(
        client.subscribe_bars(Symbol::new("EURUSD"), minute()).is_err(),
        "the caps row refuses bars"
    );
}

/// A holder whose every quote panics (a session's broken sink), counting the quotes it was handed.
#[derive(Default)]
struct Panics(AtomicUsize);

impl DataClientBusHolder for Panics {
    fn event(&self, _: &DataClientBusStream, event: DataClientBusHolderEvent<'_>) {
        if let DataClientBusHolderEvent::Data(DataClientEvent::Quote(_), _) = event {
            self.0.fetch_add(1, Ordering::SeqCst);
            panic!("the holder's sink broke");
        }
    }
}

/// **A holder that panics is detached, and the hand-off thread serves the others** (the old bus's rule; dukascopy's
/// quotes stopped until a restart when the drain died): the quote that panics one holder of a stream reaches its other
/// holder, and so does the next, while the faulty holder is handed nothing more.
#[test]
fn a_holder_that_panics_is_detached_and_the_hand_off_serves_the_others() {
    let hand = Arc::new(Hand::default());
    let (engine, _clock) = on_clock(Lent::<8, false>(Arc::clone(&hand)), row(8));
    let panics = Arc::new(Panics::default());
    let heard = Arc::new(Heard::default());
    let faulty = Arc::clone(&panics) as Arc<dyn DataClientBusHolder>;
    let _faulty =
        engine.hold(top("EURUSD"), faulty, None, DataClientBusPriority::Other).expect("held");
    let _held = hold(&engine, top("EURUSD"), &heard).expect("held");
    let push = hand.push();
    push.deliver(quote_of("EURUSD", 1.0, 1.1));
    push.deliver(quote_of("EURUSD", 2.0, 2.1));
    wait_until("both quotes past the faulty holder", || heard.0.lock().unwrap().len() == 2);
    assert_eq!(heard.take(), ["quote 1", "quote 2"]);
    assert_eq!(panics.0.load(Ordering::SeqCst), 1, "detached at its first panic");
}
