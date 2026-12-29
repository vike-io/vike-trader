//! The engine over a fake venue: the SAME code at `streams_per_connection` 1 and 50 on 300 streams (the «both»
//! proof), a gap that re-seeds only its book on a shared connection, a top-of-book drop said on its own stream and
//! never on the pump's link, a frame of no held stream dropped with a line, never routed, and the per-IP ceilings with
//! an exec side's sockets counted. A second fake venue ([`OneLink`]) proves the remaining Owned venues' hooks: one
//! connection for every class, an answered end said `Stale`, a refusal for now, a held dial, a top stream's freshness
//! and stall, a bars stream's health, a `Reopen` row made before it breaks, the first-quote seed and a book's record;
//! and a polled route: its pace, a closed market's quiet, a failed or panicking poll, the one-connection cap.
//!
//! The fake venue's frames are `name|payload`: `q:<px>` a quote, `d:<seq>:<px>:<qty>` a bid diff of a contiguous
//! sequence; `ack` is a control frame and anything else names no stream. Its seed answers sequence 100.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use vike_data::market_data_limits::{
    MarketDataClass, MarketDataLimits, MarketDataOwnership, MarketDataSeed,
};
use vike_marketdata::{L2Book, L2BookLevel, Symbol, TickQuote};
use vike_model::StreamStatus;
use vike_venues::venue_rate_limits::VenueRateLimitsMarket;
use vike_venues::venue_timings::{VenueTimingsDepth, VenueTimingsReconnect, VenueTimingsValue};

use super::*;
use crate::data_client::bus::seed::{DataClientBusPriority, DataClientBusSeedCost};

/// One dialled fake connection: the names it carries (its URL's, then what it was told in place), its inbox, what the
/// engine sent on it, and whether it answers a subscribe with each book's whole-book frame (`name|s:100`, a
/// stream-seeded venue's).
#[derive(Default)]
struct FakeConn {
    names: Mutex<HashSet<String>>,
    inbox: Mutex<VecDeque<String>>,
    ready: Condvar,
    closed: AtomicBool,
    sent: Mutex<Vec<String>>,
    answers: bool,
}

impl FakeConn {
    fn push(&self, frame: &str) {
        self.inbox.lock().unwrap().push_back(frame.to_string());
        self.ready.notify_one();
    }
    fn carries(&self, name: &str) -> bool {
        self.names.lock().unwrap().contains(name)
    }
}

struct FakeSocket(Arc<FakeConn>);

impl WebsocketSessionMarketStream for FakeSocket {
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
        let mut names = self.0.names.lock().unwrap();
        if let Some(list) = s.strip_prefix("SUB ") {
            names.extend(list.split('/').map(str::to_string));
            if self.0.answers {
                for name in list.split('/').filter(|n| n.ends_with("@book")) {
                    self.0.push(&format!("{name}|s:100"));
                }
            }
        } else if let Some(list) = s.strip_prefix("UNSUB ") {
            for name in list.split('/') {
                names.remove(name);
            }
        }
        Ok(())
    }
}

/// The fake venue, and every connection it was dialled. `stream_seeded`: its books seed from a whole-book frame
/// (`name|s:<seq>`) and re-seed every 300 s. `snapshots`: its shallow book is a snapshot stream of its own
/// (`<symbol>@shallow`, every `|s:<seq>` frame a whole book), and its books re-seed every 300 s.
#[derive(Default)]
struct Fake {
    dials: Mutex<Vec<Arc<FakeConn>>>,
    seeds: Mutex<HashMap<String, usize>>,
    stream_seeded: bool,
    snapshots: bool,
    /// The per-IP count its exec side shares, if any.
    budget: Option<Arc<DataClientBusIpBudget>>,
}

impl Fake {
    fn conn_of(&self, name: &str) -> Option<Arc<FakeConn>> {
        self.dials
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find(|c| !c.closed.load(Ordering::Relaxed) && c.carries(name))
            .cloned()
    }
    fn seeds_of(&self, symbol: &str) -> usize {
        self.seeds.lock().unwrap().get(symbol).copied().unwrap_or(0)
    }
}

struct FakeVenue(Arc<Fake>);

fn word(class: MarketDataClass) -> &'static str {
    match class {
        MarketDataClass::Book => "book",
        MarketDataClass::Top => "top",
        MarketDataClass::Trades => "trades",
        MarketDataClass::BarsMark => "bars",
    }
}

fn timing(value: Duration) -> VenueTimingsValue {
    VenueTimingsValue { value, why: "the fake venue's" }
}

impl DataClientBusVenue for FakeVenue {
    const VENUE: Venue = Venue::Binance;
    // Its replies echo a subscribe's id (deribit's shape), so a refusal can name the request it answers.
    const ANSWERS_BY_ID: bool = true;

    fn wire(
        &self,
        stream: &DataClientBusStream,
    ) -> Result<DataClientBusWire, vike_utility::errors::CarriedRefusal> {
        let class = word(stream.class());
        let kind = if self.book_snapshot_stream(stream) { "shallow" } else { class };
        Ok(DataClientBusWire {
            route: format!("fake://{class}"),
            name: format!("{}@{kind}", stream.symbol().as_str()),
        })
    }

    fn dial_url(&self, route: &str, names: &[&str]) -> String {
        format!("{route}?{}", names.join("/"))
    }

    fn subscribe_frame(&self, names: &[&str], _id: u64) -> String {
        format!("SUB {}", names.join("/"))
    }

    fn unsubscribe_frame(&self, names: &[&str], _id: u64) -> String {
        format!("UNSUB {}", names.join("/"))
    }

    fn frame_stream<'f>(&self, frame: &'f str) -> DataClientBusFrame<'f> {
        match frame.split_once('|') {
            Some((name, _)) => DataClientBusFrame::Stream(name.into()),
            None if frame == "ack" => DataClientBusFrame::Control,
            None if frame == "refused" => {
                DataClientBusFrame::Refused("the fake venue matched no stream".into())
            }
            // `limited#<id>`: subscribe `id` rate-limited; `refused#<id>`: refused for good.
            None if frame.starts_with("limited#") || frame.starts_with("refused#") => {
                DataClientBusFrame::RefusedOf {
                    of: DataClientBusRefused::Request(frame[8..].parse().unwrap_or(0)),
                    retry: frame.starts_with("limited#"),
                    why: "the fake venue".into(),
                }
            }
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
        if let Some(px) = frame.split_once("|q:").and_then(|(_, px)| px.parse::<f64>().ok()) {
            let quote = TickQuote {
                timestamp: 1,
                local_timestamp: 0,
                bid: px,
                ask: px,
                bid_size: 1.0,
                ask_size: 1.0,
                symbol: Symbol::default(),
            };
            out(DataClientEvent::Quote(quote), 0);
        }
    }

    fn fold(&self, frame: &str, books: &mut [&mut L2Book]) -> WebsocketSessionDepthOperation {
        // `g:<tick>`: the venue moves the book's grid (polymarket's `tick_size_change`), its levels kept.
        if let Some(tick) = frame.split_once("|g:").and_then(|(_, t)| t.parse::<f64>().ok()) {
            for book in books.iter_mut() {
                let (bids, asks) = book.top_n(usize::MAX);
                let mut moved = L2Book::new(tick);
                moved.apply_snapshot(book.last_sequence, &bids, &asks);
                **book = moved;
            }
            return WebsocketSessionDepthOperation::Updated(0);
        }
        let Some((_, diff)) = frame.split_once("|d:") else {
            return WebsocketSessionDepthOperation::Ignored;
        };
        let parts: Vec<f64> = diff.split(':').filter_map(|p| p.parse().ok()).collect();
        let [seq, price, qty] = parts[..] else {
            return WebsocketSessionDepthOperation::Ignored;
        };
        let Some(last) = books.first().map(|b| b.last_sequence) else {
            return WebsocketSessionDepthOperation::Ignored;
        };
        let seq = seq as u64;
        if seq <= last {
            return WebsocketSessionDepthOperation::Ignored;
        }
        if seq != last + 1 {
            return WebsocketSessionDepthOperation::Gap;
        }
        for book in books.iter_mut() {
            book.apply_delta(seq, &[L2BookLevel { price, qty }], &[]);
        }
        WebsocketSessionDepthOperation::Updated(0)
    }

    fn book_snapshot(&self, frame: &str) -> Option<(DataClientBusSnapshot, i64)> {
        let seq = frame.split_once("|s:")?.1.parse().ok()?;
        let level = |price| vec![L2BookLevel { price, qty: 1.0 }];
        (self.0.stream_seeded || frame.contains("@shallow|"))
            .then(|| ((seq, level(1.0), level(2.0)), 0))
    }

    fn book_snapshot_stream(&self, stream: &DataClientBusStream) -> bool {
        self.0.snapshots && matches!(stream, DataClientBusStream::ShallowBook(_))
    }

    fn seed(&self, stream: &DataClientBusStream) -> Result<DataClientBusSnapshot, String> {
        *self.0.seeds.lock().unwrap().entry(stream.symbol().as_str().to_string()).or_default() += 1;
        Ok((
            100,
            vec![L2BookLevel { price: 1.0, qty: 1.0 }],
            vec![L2BookLevel { price: 2.0, qty: 1.0 }],
        ))
    }

    fn seed_cost(&self, _: &DataClientBusStream) -> DataClientBusSeedCost {
        DataClientBusSeedCost { pool: "fake", market: VenueRateLimitsMarket::Perp, weight: 20 }
    }

    fn session(&self, _: MarketDataClass, _: &str) -> WebsocketSessionMarketOptions<'static> {
        WebsocketSessionMarketOptions {
            subscribe: None,
            keepalive: None,
            ack_timeout: None,
            idle_threshold: None,
            read_timeout: Duration::from_millis(5),
            backoff: VenueTimingsReconnect {
                initial: Duration::from_millis(100),
                max: Duration::from_millis(100),
                why: "the fake venue's",
            },
            connect_timeout: None,
            notice: None,
        }
    }

    fn depth_timings(&self) -> VenueTimingsDepth {
        VenueTimingsDepth {
            idle_threshold: timing(Duration::from_secs(30)),
            freshness_threshold: timing(Duration::from_secs(120)),
            reseed_interval: (self.0.stream_seeded || self.0.snapshots)
                .then(|| timing(Duration::from_secs(300))),
            backoff: timing(Duration::from_millis(20)),
        }
    }

    fn ip_budget(&self) -> Option<Arc<DataClientBusIpBudget>> {
        self.0.budget.clone()
    }
}

/// The row at `n` streams per connection in every class.
fn row(n: usize) -> MarketDataLimits {
    row_for_tests("binance", n)
}

/// An engine over the fake venue at `n`, and the fake.
fn engine(n: usize) -> (DataClientBusEngine<FakeVenue>, Arc<Fake>) {
    let fake = Arc::new(Fake::default());
    (engine_on(&fake, row(n)), fake)
}

/// An engine over `fake` on `row`.
fn engine_on(fake: &Arc<Fake>, row: MarketDataLimits) -> DataClientBusEngine<FakeVenue> {
    let dials = Arc::clone(fake);
    let dial: DataClientBusDial = Arc::new(move |url, _| {
        let conn = Arc::new(FakeConn::default());
        if let Some((_, list)) = url.split_once('?') {
            conn.names.lock().unwrap().extend(list.split('/').map(str::to_string));
        }
        dials.dials.lock().unwrap().push(Arc::clone(&conn));
        Ok(Box::new(FakeSocket(conn)) as Box<dyn WebsocketSessionMarketStream + Send>)
    });
    DataClientBusEngine::with_dial(
        FakeVenue(Arc::clone(fake)),
        row,
        dial,
        Arc::new(vike_model::now_ms),
    )
    .expect("the engine serves the fake row")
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
    fn event(&self, stream: &DataClientBusStream, event: DataClientBusHolderEvent<'_>) {
        let line = match event {
            DataClientBusHolderEvent::Data(DataClientEvent::Quote(q), _) => {
                format!("{} quote {}", stream.symbol().as_str(), q.bid)
            }
            DataClientBusHolderEvent::Data(other, _) => format!("data {other:?}"),
            DataClientBusHolderEvent::Book(book) => {
                format!(
                    "book seq {} top {:?}",
                    book.last_sequence,
                    book.top_n(1).0.first().map(|l| l.qty)
                )
            }
            DataClientBusHolderEvent::Health(StreamStatus::GapStart { .. }) => "gap".to_string(),
            DataClientBusHolderEvent::Health(StreamStatus::Live { .. }) => "live".to_string(),
            DataClientBusHolderEvent::Health(other) => format!("health {other:?}"),
            DataClientBusHolderEvent::Open => return,
            DataClientBusHolderEvent::Live => return,
            DataClientBusHolderEvent::Down(why) => format!("down {why}"),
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

/// **The «both» proof**: the same engine code, 300 top-of-book streams, at `streams_per_connection` 1 (a connection
/// per stream) and 50 (six shared connections). Every frame lands on its own symbol's holder, a frame of a stream
/// nobody holds and a frame that names none are dropped and counted, and the last holders' leaving closes every
/// connection.
#[test]
fn the_same_engine_runs_a_connection_per_stream_and_a_shared_one() {
    for n in [1, 50] {
        let (engine, fake) = engine(n);
        let holders: Vec<Arc<Heard>> = (0..300).map(|_| Arc::new(Heard::default())).collect();
        let leases: Vec<DataClientBusLease> = holders
            .iter()
            .enumerate()
            .map(|(i, h)| {
                let stream = DataClientBusStream::Top(Symbol::new(&format!("S{i}")));
                engine
                    .hold(
                        stream,
                        Arc::clone(h) as Arc<dyn DataClientBusHolder>,
                        None,
                        DataClientBusPriority::Other,
                    )
                    .expect("held")
            })
            .collect();
        wait_until("every stream on a fake connection", || {
            (0..300).all(|i| fake.conn_of(&format!("S{i}@top")).is_some())
        });
        let connections = engine.connections();
        assert_eq!(connections.len(), 300_usize.div_ceil(n), "n = {n}");
        assert!(
            connections.iter().all(|c| c.class == MarketDataClass::Top && c.streams.len() <= n)
        );
        for i in 0..300 {
            let name = format!("S{i}@top");
            fake.conn_of(&name).expect("carried").push(&format!("{name}|q:{i}"));
        }
        let first = fake.conn_of("S0@top").expect("carried");
        first.push("NOBODY@top|q:999");
        first.push("garbage");
        first.push("ack");
        wait_until("every quote", || holders.iter().all(|h| !h.all().is_empty()));
        wait_until("the two dropped frames", || engine.unroutable() == 2);
        for (i, h) in holders.iter().enumerate() {
            assert_eq!(
                h.all(),
                vec![format!("S{i} quote {i}")],
                "n = {n}: S{i} heard its own frame only"
            );
        }
        drop(leases);
        wait_until("every connection closed", || engine.connections().is_empty());
    }
}

/// **A gap re-seeds only its book**: two books on ONE shared connection; one gaps, opens its gap, re-seeds in place
/// after the backoff and goes live again, while the other book is never re-seeded, never told a gap, and the
/// connection is never dialled again.
#[test]
fn a_gap_re_seeds_only_its_book_on_a_shared_connection() {
    let (engine, fake) = engine(50);
    let (a, b) = (Arc::new(Heard::default()), Arc::new(Heard::default()));
    let _leases = [("A", &a), ("B", &b)].map(|(symbol, h)| {
        engine
            .hold(
                DataClientBusStream::Book(Symbol::new(symbol)),
                Arc::clone(h) as Arc<dyn DataClientBusHolder>,
                None,
                DataClientBusPriority::Trading,
            )
            .expect("held")
    });
    wait_until("both books seeded", || {
        a.all().iter().any(|l| l.starts_with("book seq 100"))
            && b.all().iter().any(|l| l.starts_with("book seq 100"))
    });
    assert_eq!(engine.connections().len(), 1, "one shared book connection");
    let conn = fake.conn_of("A@book").expect("carried");
    assert!(conn.carries("B@book"));
    conn.push("A@book|d:101:1:5");
    conn.push("B@book|d:101:1:5");
    wait_until("both diffs folded", || {
        a.all().contains(&"book seq 101 top Some(5.0)".to_string())
            && b.all().contains(&"book seq 101 top Some(5.0)".to_string())
    });
    conn.push("A@book|d:105:1:7");
    wait_until("A re-seeded and live again", || {
        a.all().ends_with(&["gap".into(), "live".into(), "book seq 100 top Some(1.0)".into()])
    });
    assert_eq!(fake.seeds_of("A"), 2, "A's gap re-seeded A");
    assert_eq!(fake.seeds_of("B"), 1, "B was never re-seeded");
    assert!(
        !b.all().iter().any(|l| l == "gap" || l.starts_with("down")),
        "B heard no gap: {:?}",
        b.all()
    );
    assert_eq!(fake.dials.lock().unwrap().len(), 1, "the connection was never dialled again");
    // B keeps folding on the same connection.
    conn.push("B@book|d:102:1:9");
    wait_until("B folds on", || b.all().contains(&"book seq 102 top Some(9.0)".to_string()));
}

/// **A connection's reset re-seeds that connection's books, and only them**: a book on another connection of the
/// same class is not touched.
#[test]
fn a_reset_re_seeds_only_its_connections_books() {
    let (engine, fake) = engine(1);
    let (a, b) = (Arc::new(Heard::default()), Arc::new(Heard::default()));
    let _leases = [("A", &a), ("B", &b)].map(|(symbol, h)| {
        engine
            .hold(
                DataClientBusStream::Book(Symbol::new(symbol)),
                Arc::clone(h) as Arc<dyn DataClientBusHolder>,
                None,
                DataClientBusPriority::Other,
            )
            .expect("held")
    });
    wait_until("both books seeded", || fake.seeds_of("A") == 1 && fake.seeds_of("B") == 1);
    wait_until("both published", || !a.all().is_empty() && !b.all().is_empty());
    fake.conn_of("A@book").expect("carried").closed.store(true, Ordering::Relaxed);
    wait_until("A redialled and re-seeded", || {
        fake.seeds_of("A") == 2 && a.all().last().is_some_and(|l| l.starts_with("book"))
    });
    assert!(a.all().iter().any(|l| l == "gap"), "A's reset opened its gap");
    assert_eq!(fake.seeds_of("B"), 1);
    assert!(!b.all().iter().any(|l| l == "gap"));
}

/// **A snapshot stream's book is each whole-book frame, and it seeds nothing** (the binance family's
/// `@depth20@100ms`), on a REST row: a diff and a malformed frame between two whole books fold nothing and open no
/// gap; no REST seed, no timed re-seed, and the seed budget counts no such book; a reset opens its gap and the next
/// frame closes it.
#[test]
fn a_snapshot_streams_book_is_each_frame_and_seeds_nothing() {
    let fake = Arc::new(Fake { snapshots: true, ..Fake::default() });
    let engine = engine_on(&fake, row(1));
    let heard = Arc::new(Heard::default());
    let stream = DataClientBusStream::ShallowBook(Symbol::new("A"));
    let _lease = engine
        .hold(
            stream,
            Arc::clone(&heard) as Arc<dyn DataClientBusHolder>,
            None,
            DataClientBusPriority::Trading,
        )
        .expect("held");
    wait_until("A's snapshot stream carried", || fake.conn_of("A@shallow").is_some());
    let conn = fake.conn_of("A@shallow").expect("carried");
    for frame in ["A@shallow|s:7", "A@shallow|d:8:1:5", "A@shallow|s:x", "A@shallow|s:9"] {
        conn.push(frame);
    }
    wait_until("the second whole book", || heard.all().iter().any(|l| l.starts_with("book seq 9")));
    assert_eq!(heard.all(), ["book seq 7 top Some(1.0)", "book seq 9 top Some(1.0)"]);
    assert_eq!(engine.inner.next_timed(&stream, 0), None, "no timed re-seed");
    assert_eq!(
        engine.inner.books.load(Ordering::Relaxed),
        0,
        "the seed budget counts no snapshot book"
    );
    conn.closed.store(true, Ordering::Relaxed);
    wait_until("A redialled", || fake.conn_of("A@shallow").is_some());
    fake.conn_of("A@shallow").expect("carried").push("A@shallow|s:10");
    wait_until("the book after the reset", || {
        heard.all().last().is_some_and(|l| l.starts_with("book seq 10"))
    });
    assert!(heard.all().iter().any(|l| l == "gap"), "the reset opened its gap");
    assert_eq!((fake.seeds_of("A"), engine.sockets().seeds), (0, 0), "no REST seed, ever");
}

/// **A top-of-book drop opens and closes its stream's gap, and the pump's link never hears it**: the pump
/// (`hold_ticks`) and a session holder share `A`'s top stream; its socket drops: the holder hears `gap`, then `live`
/// before the next quote, while the pump's link word (the BOOK stream's, which the reconcile gate and the dead-man read)
/// stays silent and the book is not re-seeded.
#[test]
fn a_top_drop_opens_and_closes_its_gap_and_leaves_the_pumps_link_alone() {
    let (engine, fake) = engine(1);
    let (events, mut rx) = vike_execution::event_channel(1024);
    let ticks =
        vike_execution::TickSender { ingest: events.ingest.clone(), lanes: Default::default() };
    let _pump = crate::data_client::bus::client::hold_ticks(&engine, "A", Some(0.1), ticks)
        .expect("the pump holds A");
    let heard = Arc::new(Heard::default());
    let _lease = engine
        .hold(
            DataClientBusStream::Top(Symbol::new("A")),
            Arc::clone(&heard) as Arc<dyn DataClientBusHolder>,
            None,
            DataClientBusPriority::Other,
        )
        .expect("held");
    wait_until("the pump's book seeded", || fake.seeds_of("A") == 1);
    wait_until("A's top carried", || fake.conn_of("A@top").is_some());
    fake.conn_of("A@top").expect("carried").closed.store(true, Ordering::Relaxed);
    wait_until("A's top redialled", || fake.conn_of("A@top").is_some());
    fake.conn_of("A@top").expect("carried").push("A@top|q:5");
    wait_until("the quote after the drop", || heard.all().contains(&"A quote 5".to_string()));
    let said: Vec<String> = heard.all().into_iter().filter(|l| !l.starts_with("down")).collect();
    assert_eq!(
        said,
        ["gap", "live", "A quote 5"],
        "the top stream's gap, then its close before the quote"
    );
    let mut pump_quotes = 0;
    while let Ok(ingest) = rx.try_recv() {
        match ingest {
            vike_execution::Ingest::StreamStatus(u) => {
                assert_ne!(
                    u.stream,
                    vike_model::StreamWord::TickLink,
                    "the pump's link heard a top drop: {u:?}"
                );
            }
            vike_execution::Ingest::Quote(_) => pump_quotes += 1,
            _ => {}
        }
    }
    assert_eq!(pump_quotes, 1, "the pump still hears the top stream's quotes");
    assert_eq!(fake.seeds_of("A"), 1, "a top drop costs no book re-seed");
}

/// **The pump's book stands on the grid it is held on, and a regrid moves it there** (G4-b: the symbol's grid cell):
/// held on 0.25, every book the pump hands on is on 0.25; moved to 0.5, the book is re-seeded once on the open
/// connection (no dial), and every book after is on 0.5, the first with the first diff that lines up.
#[test]
fn the_pumps_book_stands_on_its_grid_and_a_regrid_moves_it_there() {
    let (engine, fake) = engine(1);
    let (events, mut rx) = vike_execution::event_channel(1024);
    let ticks =
        vike_execution::TickSender { ingest: events.ingest.clone(), lanes: Default::default() };
    let pump = crate::data_client::bus::client::hold_ticks(&engine, "A", Some(0.25), ticks)
        .expect("the pump holds A");
    let mut books: Vec<(u64, f64)> = Vec::new();
    let mut drain = |books: &mut Vec<(u64, f64)>| {
        while let Ok(ingest) = rx.try_recv() {
            if let vike_execution::Ingest::Book(u) = ingest {
                books.push((u.book.last_sequence, u.book.tick_size));
            }
        }
    };
    wait_until("the pump's first book", || {
        drain(&mut books);
        !books.is_empty()
    });
    assert!(books.iter().all(|&(_, tick)| tick == 0.25), "the held grid: {books:?}");
    // The top's and the trades' connections dial on threads of their own, and the first book can come before they
    // do: the count is read once all three streams are carried, so a dial after it is the regrid's.
    wait_until("A's three streams carried", || {
        ["A@book", "A@top", "A@trades"].iter().all(|n| fake.conn_of(n).is_some())
    });
    let dials = fake.dials.lock().unwrap().len();

    pump.regrid(0.5);
    wait_until("the re-seed on the new grid", || fake.seeds_of("A") == 2);
    drain(&mut books);
    books.clear();
    // A timed re-seed's book is published with the first live diff that lines up (`seeded`).
    fake.conn_of("A@book").expect("carried").push("A@book|d:101:1:5");
    wait_until("the diff folded on the new grid", || {
        drain(&mut books);
        books.contains(&(101, 0.5))
    });
    assert!(books.iter().all(|&(_, tick)| tick == 0.5), "no book of the grid it left: {books:?}");
    assert_eq!(fake.dials.lock().unwrap().len(), dials, "a regrid dials nothing");
    assert_eq!(fake.seeds_of("A"), 2, "one re-seed");
}

/// **A push that finds the core gone ends the pump's hold**: the pump (`hold_ticks`) holds `A`'s book, top and trades;
/// its lane's consumer exits, the next quote's push answers `CoreGone`, and the pump lets all three streams go by
/// itself (its owner still holds its lease and never stopped it), so the engine carries none of them and closes their
/// connections, and the pump is told nothing more.
#[test]
fn a_push_into_a_gone_core_ends_the_pumps_hold_and_its_streams_go() {
    let (engine, fake) = engine(1);
    let (events, rx) = vike_execution::event_channel(1024);
    let ticks =
        vike_execution::TickSender { ingest: events.ingest.clone(), lanes: Default::default() };
    let pump = crate::data_client::bus::client::hold_ticks(&engine, "A", Some(0.1), ticks)
        .expect("the pump holds A");
    let held = || engine.connections().iter().map(|c| c.streams.len()).sum::<usize>();
    wait_until("A's three streams carried", || {
        ["A@book", "A@top", "A@trades"].iter().all(|n| fake.conn_of(n).is_some())
    });
    assert_eq!(held(), 3, "book, top and trades");
    drop(rx); // the core is gone
    fake.conn_of("A@top").expect("carried").push("A@top|q:5");
    wait_until("the pump let its streams go", || held() == 0);
    assert!(engine.connections().is_empty(), "no connection is left open for a gone core");
    drop(pump); // the owner's late stop: the streams went already, nothing happens
    assert!(engine.connections().is_empty());
}

/// **A frame of no held stream is dropped with a line, never routed**: on a connection that holds `A@top`, a frame
/// naming `B@top` and a frame naming nothing reach no holder, count two, and are said once in the journal (the line
/// names the stream); `A@top`'s own frame reaches its holder.
#[test]
fn a_frame_of_no_held_stream_is_dropped_with_a_line_and_never_routed() {
    let (engine, _fake) = engine(50);
    let inner = &engine.inner;
    let conn = Conn::new(MarketDataClass::Top, "fake://top");
    let heard = Arc::new(Heard::default());
    let symbol = Symbol::new("A");
    conn.place(
        inner,
        "A@top",
        HolderSlot {
            id: 1,
            stream: DataClientBusStream::Top(symbol),
            holder: Arc::clone(&heard) as Arc<dyn DataClientBusHolder>,
            grid: None,
            priority: DataClientBusPriority::Other,
        },
        None,
    );
    let ((), events) = vike_log::capture::captured(|| {
        assert_eq!(conn.frame(inner, "B@top|q:7"), WebsocketSessionFrameOutcome::Ignore);
        assert_eq!(conn.frame(inner, "no stream at all"), WebsocketSessionFrameOutcome::Ignore);
    });
    assert!(heard.all().is_empty(), "nothing was routed: {:?}", heard.all());
    assert_eq!(engine.unroutable(), 2);
    let lines: Vec<_> =
        events.iter().filter(|e| e.message.contains("never routed to another stream")).collect();
    assert_eq!(lines.len(), 1, "said once a minute: {events:?}");
    assert_eq!(lines[0].field("stream"), Some("B@top"));
    assert_eq!(lines[0].level, tracing::Level::WARN);
    assert_eq!(conn.frame(inner, "A@top|q:3"), WebsocketSessionFrameOutcome::Confirm);
    assert_eq!(heard.all(), vec!["A quote 3".to_string()]);
}

/// ⚠ **A refusal is no link outage** (decision 0336): the venue's refusal frame (a subscribe it matched to nothing:
/// deribit's empty `result`, hyperliquid's `error` channel) is said once in the journal, keeps the connection (the
/// frame confirms it, never `Fatal`), and opens no gap and no `Down` on the streams the connection carries, whose
/// frames route on. It used to end the connection: a gap on every stream, and the refused one's never closed.
#[test]
fn a_refusal_frame_keeps_the_connection_and_opens_no_gap() {
    let (engine, _fake) = engine(50);
    let inner = &engine.inner;
    let conn = Conn::new(MarketDataClass::Top, "fake://top");
    let heard = Arc::new(Heard::default());
    conn.place(
        inner,
        "A@top",
        HolderSlot {
            id: 1,
            stream: DataClientBusStream::Top(Symbol::new("A")),
            holder: Arc::clone(&heard) as Arc<dyn DataClientBusHolder>,
            grid: None,
            priority: DataClientBusPriority::Other,
        },
        None,
    );
    assert_eq!(conn.frame(inner, "A@top|q:1"), WebsocketSessionFrameOutcome::Confirm);
    let ((), events) = vike_log::capture::captured(|| {
        assert_eq!(conn.frame(inner, "refused"), WebsocketSessionFrameOutcome::Confirm);
        assert_eq!(conn.frame(inner, "refused"), WebsocketSessionFrameOutcome::Confirm);
    });
    let lines: Vec<_> = events
        .iter()
        .filter(|e| e.message.contains("refused a request of this connection"))
        .collect();
    assert_eq!(lines.len(), 1, "said once a minute: {events:?}");
    assert_eq!(lines[0].level, tracing::Level::WARN);
    assert_eq!(conn.frame(inner, "A@top|q:3"), WebsocketSessionFrameOutcome::Confirm);
    assert_eq!(
        heard.all(),
        ["A quote 1".to_string(), "A quote 3".to_string()],
        "no gap and no down: the stream beside a refusal streams on"
    );
}

/// A holder slot of the top stream of `symbol`, heard by `heard`.
fn top_slot(id: u64, symbol: &str, heard: &Arc<Heard>) -> HolderSlot {
    HolderSlot {
        id,
        stream: DataClientBusStream::Top(Symbol::new(symbol)),
        holder: Arc::clone(heard) as Arc<dyn DataClientBusHolder>,
        grid: None,
        priority: DataClientBusPriority::Other,
    }
}

/// The id of the subscribe `conn` sent for `name`, as the engine keeps it until its answer.
fn request_of(conn: &Conn, name: &str) -> u64 {
    let shared = lock(&conn.shared);
    let found = shared.requests.iter().find(|(_, names)| names.iter().any(|n| n == name));
    *found.map(|(id, _)| id).unwrap_or_else(|| panic!("no request asked {name}"))
}

/// Two top streams on one OPEN connection, each with its holder and its own subscribe (`A@top` the open's, `B@top`
/// placed on the open connection): what the refusal tests start from.
fn two_tops_open(engine: &DataClientBusEngine<FakeVenue>) -> (Conn, Arc<Heard>, Arc<Heard>) {
    let inner = &engine.inner;
    let conn = Conn::new(MarketDataClass::Top, "fake://top");
    let (a, b) = (Arc::new(Heard::default()), Arc::new(Heard::default()));
    conn.place(inner, "A@top", top_slot(1, "A", &a), None);
    conn.opened(inner, &[]);
    conn.place(inner, "B@top", top_slot(2, "B", &b), None);
    (conn, a, b)
}

/// ⚠ **A rate-limited subscribe is asked again and its stream goes live** (decision 0336): the venue's refusal of
/// request `id` with a retryable code names the stream it asked, which gets its subscribe again once the venue's depth
/// backoff has run, through the outbox and its pacing; nobody hears a gap, `Stale` or `Down`, and the first quote
/// after streams as ever.
#[test]
fn a_rate_limited_subscribe_is_asked_again_and_its_stream_goes_live() {
    let (engine, _fake) = engine(50);
    let inner = &engine.inner;
    let (conn, a, b) = two_tops_open(&engine);
    let id = request_of(&conn, "A@top");
    lock(&conn.shared).outbox.clear();
    assert_eq!(conn.frame(inner, &format!("limited#{id}")), WebsocketSessionFrameOutcome::Confirm);
    conn.service(inner, true);
    assert!(lock(&conn.shared).outbox.is_empty(), "not before the backoff");
    std::thread::sleep(Duration::from_millis(40));
    conn.service(inner, true);
    let outbox = lock(&conn.shared).outbox.clone();
    assert_eq!(outbox, ["SUB A@top".to_string()], "the refused stream alone is asked again");
    assert_eq!(conn.frame(inner, "A@top|q:5"), WebsocketSessionFrameOutcome::Confirm);
    assert_eq!(conn.frame(inner, "B@top|q:6"), WebsocketSessionFrameOutcome::Confirm);
    assert_eq!(a.all(), ["A quote 5".to_string()], "no gap, no Stale: it simply streams");
    assert_eq!(b.all(), ["B quote 6".to_string()], "the sibling never noticed");
}

/// ⚠ **A stream refused for good is `Stale`, its siblings keep their data, and nothing opens a gap** (decision 0336): the
/// venue's permanent refusal of request `id` makes ITS stream `Stale` once (said once in the journal), the sibling on
/// the same connection streams on, a later real drop of the connection opens a gap on the sibling only (the refused
/// stream had no data to lose, so it never holds a dead-man window open), and a refused stream that speaks again says
/// `Live` before its frame.
#[test]
fn a_stream_refused_for_good_is_stale_while_its_siblings_keep_their_data() {
    let (engine, _fake) = engine(50);
    let inner = &engine.inner;
    let (conn, a, b) = two_tops_open(&engine);
    let id = request_of(&conn, "B@top");
    let ((), events) = vike_log::capture::captured(|| {
        assert_eq!(
            conn.frame(inner, &format!("refused#{id}")),
            WebsocketSessionFrameOutcome::Confirm
        );
        assert_eq!(
            conn.frame(inner, &format!("refused#{id}")),
            WebsocketSessionFrameOutcome::Confirm
        );
    });
    let lines: Vec<_> =
        events.iter().filter(|e| e.message.contains("refused these streams for good")).collect();
    assert_eq!(lines.len(), 1, "said once: {events:?}");
    assert_eq!(conn.frame(inner, "A@top|q:1"), WebsocketSessionFrameOutcome::Confirm);
    let heard_b = b.all();
    assert_eq!(heard_b.len(), 1, "{heard_b:?}");
    assert!(heard_b[0].starts_with("health Stale"), "the refused stream is Stale: {heard_b:?}");
    assert_eq!(a.all(), ["A quote 1".to_string()], "the sibling keeps its data, and no gap");
    // A real drop: a gap on the sibling, none on the refused stream.
    conn.closed(inner, "the fake venue reset the socket");
    assert!(a.all().contains(&"gap".to_string()), "{:?}", a.all());
    assert!(
        !b.all().contains(&"gap".to_string()),
        "the refused stream opens no gap: {:?}",
        b.all()
    );
    // …and a refused stream that speaks again ends its episode with a `Live` before its frame.
    conn.opened(inner, &[]);
    assert_eq!(conn.frame(inner, "B@top|q:2"), WebsocketSessionFrameOutcome::Confirm);
    let tail: Vec<String> = b.all().into_iter().filter(|l| !l.starts_with("down")).collect();
    assert_eq!(tail[1..], ["live".to_string(), "B quote 2".to_string()], "{tail:?}");
}

/// An engine over the stream-seeded fake venue at `n`, on okx's batching numbers (a `Resubscribe` row, 100 names a
/// message, 20 s windows), on a clock the test moves; the fake answers every subscribe, the dial's own included, with
/// each book's whole-book frame.
fn stream_seeded(n: usize) -> (DataClientBusEngine<FakeVenue>, Arc<Fake>, Arc<AtomicI64>) {
    let fake = Arc::new(Fake { stream_seeded: true, ..Fake::default() });
    let dials = Arc::clone(&fake);
    let dial: DataClientBusDial = Arc::new(move |url, _| {
        let conn = Arc::new(FakeConn { answers: true, ..FakeConn::default() });
        if let Some((_, list)) = url.split_once('?') {
            conn.names.lock().unwrap().extend(list.split('/').map(str::to_string));
            for name in list.split('/').filter(|n| n.ends_with("@book")) {
                conn.push(&format!("{name}|s:100"));
            }
        }
        dials.dials.lock().unwrap().push(Arc::clone(&conn));
        Ok(Box::new(FakeSocket(conn)) as Box<dyn WebsocketSessionMarketStream + Send>)
    });
    let clock = Arc::new(AtomicI64::new(1_800_000_000_000));
    let now = Arc::clone(&clock);
    let limits = MarketDataLimits {
        seed: MarketDataSeed::Resubscribe,
        seed_budget_percent: 0,
        args_per_op: 100,
        reseed_window: Duration::from_secs(20),
        ..row(n)
    };
    let engine = DataClientBusEngine::with_dial(
        FakeVenue(Arc::clone(&fake)),
        limits,
        dial,
        Arc::new(move || now.load(Ordering::SeqCst)),
    )
    .expect("the engine serves a stream-seeded row");
    (engine, fake, clock)
}

/// **300 stream-seeded books on ONE connection re-seed batched, inside okx's 480 subscribe operations an hour**: an
/// hour of the engine's clock in 10 s steps, every book re-seeded on its 300 s timer by an unsubscribe and a subscribe
/// of the books of its 20 s window, at most 100 names a message: at most 36 operations an interval (15 windows, 300
/// books), 432 an hour, and no book left out.
#[test]
fn three_hundred_stream_seeded_books_re_seed_batched_inside_the_operation_budget() {
    let (engine, fake, clock) = stream_seeded(300);
    let heard = Arc::new(Heard::default());
    let _leases: Vec<DataClientBusLease> = (0..300)
        .map(|i| {
            engine
                .hold(
                    DataClientBusStream::Book(Symbol::new(&format!("COIN{i}-USDT-SWAP"))),
                    Arc::clone(&heard) as Arc<dyn DataClientBusHolder>,
                    None,
                    DataClientBusPriority::Other,
                )
                .expect("held")
        })
        .collect();
    wait_until("every book seeded", || {
        heard.all().iter().filter(|l| l.starts_with("book seq 100")).count() >= 300
    });
    assert_eq!(engine.connections().len(), 1, "one connection at 300 a connection");
    let conn = Arc::clone(&fake.dials.lock().unwrap()[0]);
    let before = conn.sent.lock().unwrap().len();
    for _ in 0..360 {
        clock.fetch_add(10_000, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(15));
    }
    std::thread::sleep(Duration::from_millis(100));
    let sent: Vec<String> = conn.sent.lock().unwrap()[before..].to_vec();
    let mut reseeds = HashMap::<String, usize>::new();
    for message in &sent {
        let (op, list) = message.split_once(' ').expect("an op and its names");
        let names: Vec<&str> = list.split('/').collect();
        assert!(names.len() <= 100, "{} names in one message", names.len());
        if op == "SUB" {
            for name in names {
                *reseeds.entry(name.to_string()).or_default() += 1;
            }
        }
    }
    assert!(sent.len() <= 432, "{} subscribe operations in an hour on one connection", sent.len());
    assert_eq!(reseeds.len(), 300, "every book re-seeded");
    assert!(reseeds.values().all(|n| *n >= 11), "each book about every 300 s: {reseeds:?}");
}

/// A class the row does not serve is refused in words, and a row the engine does not serve yet is refused at
/// construction.
#[test]
fn what_the_row_does_not_serve_is_refused_in_words() {
    let mut no_bars = row(1);
    no_bars.streams_per_connection[MarketDataClass::BarsMark.index()] = None;
    let fake = Arc::new(Fake::default());
    let engine = DataClientBusEngine::new(FakeVenue(Arc::clone(&fake)), no_bars).expect("served");
    let refused = engine.hold(
        DataClientBusStream::Mark(Symbol::new("A")),
        Arc::new(Heard::default()),
        None,
        DataClientBusPriority::Other,
    );
    assert!(matches!(refused, Err(DataClientError::Unsupported(_))), "{refused:?}");
    let mut borrowed = row(1);
    borrowed.ownership = MarketDataOwnership::Borrowed;
    let refused = DataClientBusEngine::new(FakeVenue(fake), borrowed).err().expect("refused");
    assert!(refused.contains("not served by the engine yet"), "{refused}");
}

/// **The per-IP ceilings count the exec side's sockets** (hyperliquid's 10 connections and 1,000 subscriptions per IP,
/// its order side's user-data sockets included): with two exec sockets counted, a connection-per-stream engine opens 8
/// streams and refuses the 9th in words, spending nothing; when an exec socket goes, the 9th opens. On a shared row the
/// subscription ceiling binds the same way.
#[test]
fn the_ip_ceilings_count_the_exec_sides_sockets() {
    const USER_DATA: DataClientBusIpUse = DataClientBusIpUse { connections: 1, subscriptions: 2 };
    let hold = |engine: &DataClientBusEngine<FakeVenue>, i: usize| {
        engine.hold(
            DataClientBusStream::Top(Symbol::new(&format!("S{i}"))),
            Arc::new(Heard::default()),
            None,
            DataClientBusPriority::Other,
        )
    };
    let budget = Arc::new(DataClientBusIpBudget::default());
    let fake = Arc::new(Fake { budget: Some(Arc::clone(&budget)), ..Fake::default() });
    let ceiling =
        MarketDataLimits { max_connections: Some(10), max_subscriptions: Some(1000), ..row(1) };
    let engine = engine_on(&fake, ceiling);
    let mut orders = vec![budget.count(USER_DATA), budget.count(USER_DATA)];
    let mut leases: Vec<DataClientBusLease> =
        (0..8).map(|i| hold(&engine, i).expect("under the ceiling")).collect();
    assert_eq!(budget.used(), DataClientBusIpUse { connections: 10, subscriptions: 12 });
    let refused = hold(&engine, 8).expect_err("the 11th connection of the IP");
    let DataClientError::Cap(refusal) = &refused else { panic!("{refused:?}") };
    let words = refusal.text();
    assert!(
        words.contains("10 market-data and order-side connections are open")
            && words.contains("`S8@top` was not subscribed"),
        "{words}"
    );
    assert_eq!(budget.used().connections, 10, "a refused stream spends nothing");
    drop(orders.pop());
    leases.push(hold(&engine, 8).expect("an exec socket went: room for one"));
    drop(leases);
    wait_until("every connection given back", || budget.used() == USER_DATA);

    // On a shared row the subscriptions bind: 20 at most, 4 of them the exec side's.
    let budget = Arc::new(DataClientBusIpBudget::default());
    let fake = Arc::new(Fake { budget: Some(Arc::clone(&budget)), ..Fake::default() });
    let ceiling = MarketDataLimits { max_subscriptions: Some(20), ..row(50) };
    let engine = engine_on(&fake, ceiling);
    let _orders = [budget.count(USER_DATA), budget.count(USER_DATA)];
    let _leases: Vec<DataClientBusLease> =
        (0..16).map(|i| hold(&engine, i).expect("under the ceiling")).collect();
    let refused = hold(&engine, 16).expect_err("the 21st subscription");
    let DataClientError::Cap(refusal) = &refused else { panic!("{refused:?}") };
    assert!(refusal.text().contains("20 subscriptions are held on this IP"), "{}", refusal.text());
}

// ---- The remaining Owned venues' hooks (engine 2b-1) ------------------------------------------------------------

/// What a test sets on [`OneLink`]: each class's voice (the default where unset), whether a stall may fire now, the
/// dial holds it asks in turn, and the first quote its REST seed answers once the test lets it.
#[derive(Default)]
struct Knobs {
    voices: Mutex<HashMap<&'static str, DataClientBusVoice>>,
    stalls: AtomicBool,
    holds: Mutex<VecDeque<Duration>>,
    seed: Mutex<Option<(TickQuote, std::sync::mpsc::Receiver<()>)>>,
    /// Whether its route is a poll, the answers its polls give in turn (an empty queue: no frame, the row's quiet),
    /// and each poll's names and asked time.
    polled: AtomicBool,
    answers: Mutex<VecDeque<Answer>>,
    polls: Mutex<Vec<(Vec<String>, i64)>>,
    /// What its book grid answers: unset, the seed's grid; else the grid, or the refusal's words.
    grid: Mutex<Option<Result<Option<f64>, &'static str>>>,
}

/// One scripted poll answer: the frames and quiet, a failure in the venue's word, or a panic.
enum Answer {
    Polled(Vec<&'static str>, DataClientBusPollNext),
    Failed(DataClientBusDialError),
    Panics,
}

/// A second fake venue: ONE connection a route for every class (ig's link, alpaca's socket), its voice, dial holds,
/// book events and first-quote seed set by the test. Frames are `name|payload`: `q:<px>` a quote stamped now,
/// `ack` (no data), `bar:<ts>` a closed bar, `s:<seq>` a whole book, `d:<seq>:<px>:<qty>` a bid diff; `ends` is an
/// answered end of the connection, `later#<name>` a refusal of `name` for now (asked again in 30 ms).
struct OneLink(Arc<Knobs>);

impl DataClientBusVenue for OneLink {
    // A venue whose caps row serves every live verb the client tests ask (book, depth, quotes): deribit's.
    const VENUE: Venue = Venue::Deribit;
    const ONE_CONNECTION: bool = true;

    fn wire(
        &self,
        stream: &DataClientBusStream,
    ) -> Result<DataClientBusWire, vike_utility::errors::CarriedRefusal> {
        let name = format!("{}@{}", stream.symbol().as_str(), word(stream.class()));
        Ok(DataClientBusWire { route: "fake://link".to_string(), name })
    }

    fn dial_url(&self, route: &str, names: &[&str]) -> String {
        format!("{route}?{}", names.join("/"))
    }

    fn subscribe_frame(&self, names: &[&str], _id: u64) -> String {
        format!("SUB {}", names.join("/"))
    }

    fn unsubscribe_frame(&self, names: &[&str], _id: u64) -> String {
        format!("UNSUB {}", names.join("/"))
    }

    fn frame_stream<'f>(&self, frame: &'f str) -> DataClientBusFrame<'f> {
        if let Some((name, _)) = frame.split_once('|') {
            return DataClientBusFrame::Stream(name.into());
        }
        if let Some(name) = frame.strip_prefix("later#") {
            return DataClientBusFrame::RefusedFor {
                of: DataClientBusRefused::Stream(name.into()),
                after: Duration::from_millis(30),
                why: "the fake venue, for now".into(),
            };
        }
        match frame {
            "ends" => DataClientBusFrame::Ends {
                why: "the fake venue refused the login".into(),
                end: DataClientBusEnd::Answered,
            },
            _ => DataClientBusFrame::Unnamed,
        }
    }

    fn decode(
        &self,
        _: &DataClientBusStream,
        _: &mut DataClientBusDecoder,
        frame: &str,
        out: &mut dyn FnMut(DataClientEvent, u64),
    ) {
        let Some((_, payload)) = frame.split_once('|') else { return };
        if let Some(px) = payload.strip_prefix("q:").and_then(|px| px.parse::<f64>().ok()) {
            // No venue stamp: the engine ages it by its own clock (a test's, where one is moved).
            let quote = TickQuote {
                timestamp: 0,
                local_timestamp: 0,
                bid: px,
                ask: px,
                bid_size: 1.0,
                ask_size: 1.0,
                symbol: Symbol::default(),
            };
            out(DataClientEvent::Quote(quote), 0);
        } else if let Some(ts) = payload.strip_prefix("bar:").and_then(|ts| ts.parse().ok()) {
            let bar = vike_marketdata::Bar::ohlcv(ts, 1.0, 1.0, 1.0, 1.0, 1.0);
            out(DataClientEvent::Bar(crate::data_client::event::BarKline { bar, closed: true }), 0);
        }
    }

    fn fold(&self, frame: &str, books: &mut [&mut L2Book]) -> WebsocketSessionDepthOperation {
        FakeVenue(Arc::default()).fold(frame, books)
    }

    fn book_snapshot(&self, frame: &str) -> Option<(DataClientBusSnapshot, i64)> {
        let seq = frame.split_once("|s:")?.1.parse().ok()?;
        let level = |price| vec![L2BookLevel { price, qty: 1.0 }];
        Some(((seq, level(1.0), level(2.0)), 0))
    }

    fn timed_reseed(&self, _: &DataClientBusStream) -> bool {
        false
    }

    fn session(
        &self,
        class: MarketDataClass,
        route: &str,
    ) -> WebsocketSessionMarketOptions<'static> {
        FakeVenue(Arc::default()).session(class, route)
    }

    fn depth_timings(&self) -> VenueTimingsDepth {
        FakeVenue(Arc::default()).depth_timings()
    }

    fn dial_hold(&self, _: &str) -> Option<Duration> {
        self.0.holds.lock().unwrap().pop_front()
    }

    fn polls(&self, _: &str) -> bool {
        self.0.polled.load(Ordering::Relaxed)
    }

    fn poll(
        &self,
        _: &str,
        names: &[&str],
        asked: i64,
    ) -> Result<DataClientBusPolled, DataClientBusDialError> {
        let names = names.iter().map(|n| (*n).to_string()).collect();
        self.0.polls.lock().unwrap().push((names, asked));
        let answer = self.0.answers.lock().unwrap().pop_front();
        match answer {
            None => {
                Ok(DataClientBusPolled { frames: Vec::new(), next: DataClientBusPollNext::Every })
            }
            Some(Answer::Polled(frames, next)) => {
                let frames = frames.into_iter().map(str::to_string).collect();
                Ok(DataClientBusPolled { frames, next })
            }
            Some(Answer::Failed(failure)) => Err(failure),
            Some(Answer::Panics) => panic!("the fake venue's poll panics"),
        }
    }

    fn voice(&self, stream: &DataClientBusStream) -> DataClientBusVoice {
        let set = self.0.voices.lock().unwrap().get(word(stream.class())).copied();
        let mut voice = set.unwrap_or(DataClientBusVoice {
            gaps: stream.class() == MarketDataClass::Top,
            ..Default::default()
        });
        if !self.0.stalls.load(Ordering::Relaxed) {
            voice.stall = None;
        }
        voice
    }

    /// Every applied frame is recorded: a whole book a `Snapshot`, a diff a `Delta`, each at the book's sequence.
    fn book_events(
        &self,
        _: &DataClientBusStream,
        _: &mut DataClientBusDecoder,
        frame: &str,
        book: &L2Book,
        out: &mut dyn FnMut(DataClientEvent),
    ) {
        let kind = if frame.contains("|s:") {
            vike_marketdata::L2BookUpdateKind::Snapshot
        } else {
            vike_marketdata::L2BookUpdateKind::Delta
        };
        let update = vike_marketdata::L2BookUpdate {
            timestamp: 0,
            local_timestamp: 0,
            sequence: book.last_sequence,
            kind,
            tick_size: book.tick_size,
            bids: Vec::new(),
            asks: Vec::new(),
            symbol: Symbol::default(),
        };
        out(DataClientEvent::BookUpdate(crate::data_client::event::DataClientBookUpdate(update)));
    }
}

impl crate::data_client::bus::client::DataClientBusClientVenue for OneLink {
    const DISPLAY: &'static str = "the fake link";
    const MARK_STREAMS_DEFAULT_ON: bool = false;
    const SEEDS_BARS: bool = false;
    const DEPTH_LEVELS: usize = 5;
    const SEEDS_QUOTES: bool = true;

    fn quote_seed(&self, _: Symbol) -> Result<Option<TickQuote>, String> {
        let Some((quote, go)) = self.0.seed.lock().unwrap().take() else { return Ok(None) };
        let _ = go.recv();
        Ok(Some(quote))
    }

    fn book_grid(&self, _: Symbol) -> Result<Option<f64>, vike_utility::errors::CarriedRefusal> {
        match *self.0.grid.lock().unwrap() {
            None => Ok(None),
            Some(Ok(grid)) => Ok(grid),
            Some(Err(why)) => Err(why.to_string().into()),
        }
    }
}

/// An engine over [`OneLink`] on `row`, its dial `dial`, on the wall clock.
fn one_link(
    knobs: &Arc<Knobs>,
    row: MarketDataLimits,
    dial: DataClientBusDial,
) -> DataClientBusEngine<OneLink> {
    let venue = OneLink(Arc::clone(knobs));
    DataClientBusEngine::with_dial(venue, row, dial, Arc::new(vike_model::now_ms))
        .expect("the engine serves the row")
}

/// An engine over [`OneLink`] at 50 a connection on a clock the test moves (no real wait decides anything), and that
/// clock.
fn one_link_clocked(
    knobs: &Arc<Knobs>,
    fake: &Arc<Fake>,
) -> (DataClientBusEngine<OneLink>, Arc<AtomicI64>) {
    one_link_on_clock(knobs, fake, row(50))
}

/// An engine over [`OneLink`] on `row` on a clock the test moves (it starts at [`T0`]), and that clock.
fn one_link_on_clock(
    knobs: &Arc<Knobs>,
    fake: &Arc<Fake>,
    row: MarketDataLimits,
) -> (DataClientBusEngine<OneLink>, Arc<AtomicI64>) {
    let clock = Arc::new(AtomicI64::new(T0));
    let now = Arc::clone(&clock);
    let venue = OneLink(Arc::clone(knobs));
    let dial = fake_dial(fake);
    let engine = DataClientBusEngine::with_dial(
        venue,
        row,
        dial,
        Arc::new(move || now.load(Ordering::SeqCst)),
    )
    .expect("the engine serves the row");
    (engine, clock)
}

/// Where a test clock starts (epoch ms).
const T0: i64 = 1_800_000_000_000;

/// Move `clock` on by `ms`.
fn advance(clock: &AtomicI64, ms: i64) {
    clock.fetch_add(ms, Ordering::SeqCst);
}

/// The fake venue's ordinary dial over `fake`'s connections (each carries its URL's names).
fn fake_dial(fake: &Arc<Fake>) -> DataClientBusDial {
    let dials = Arc::clone(fake);
    Arc::new(move |url, _| {
        let conn = Arc::new(FakeConn::default());
        if let Some((_, list)) = url.split_once('?') {
            conn.names.lock().unwrap().extend(list.split('/').map(str::to_string));
        }
        dials.dials.lock().unwrap().push(Arc::clone(&conn));
        Ok(Box::new(FakeSocket(conn)) as Box<dyn WebsocketSessionMarketStream + Send>)
    })
}

/// Hold `stream` for `heard` on `engine`.
fn hold_for<V: DataClientBusVenue>(
    engine: &DataClientBusEngine<V>,
    stream: DataClientBusStream,
    heard: &Arc<Heard>,
) -> Result<DataClientBusLease, DataClientError> {
    let holder = Arc::clone(heard) as Arc<dyn DataClientBusHolder>;
    engine.hold(stream, holder, None, DataClientBusPriority::Other)
}

/// **The rows of the remaining Owned venues are served**: a `Reopen` row whose dial carries its streams (oanda's), a
/// row with no book class and no seed (`Snapshot`: oanda's, ig's); a `Snapshot` row WITH a book class is still refused,
/// in words.
#[test]
fn the_reopen_and_the_bookless_snapshot_rows_are_served() {
    let reopen = MarketDataLimits { subscribe: MarketDataSubscribe::Reopen, ..row(1) };
    assert!(DataClientBusEngine::new(FakeVenue(Arc::default()), reopen).is_ok());
    let mut bookless = MarketDataLimits { seed: MarketDataSeed::Snapshot, ..row(1) };
    let refused =
        DataClientBusEngine::new(FakeVenue(Arc::default()), bookless).err().expect("a book row");
    assert!(refused.contains("not served by the engine yet"), "{refused}");
    bookless.streams_per_connection[MarketDataClass::Book.index()] = None;
    assert!(DataClientBusEngine::new(FakeVenue(Arc::default()), bookless).is_ok());
}

/// **ONE connection carries every class, each on its own number** (ig's link, alpaca's socket per route: a second one
/// is refused or suspends the key): two quotes and two bar series of a row at 2 a class and ONE connection share it,
/// every frame lands on its own stream, and a third quote is refused in words rather than opening a second connection.
#[test]
fn one_connection_carries_every_class_each_on_its_own_number() {
    let (knobs, fake) = (Arc::new(Knobs::default()), Arc::new(Fake::default()));
    let one = MarketDataLimits { max_connections: Some(1), ..row(2) };
    let engine = one_link(&knobs, one, fake_dial(&fake));
    let minute = BarInterval::from_word("1m").expect("1m");
    let heard: Vec<Arc<Heard>> = (0..4).map(|_| Arc::new(Heard::default())).collect();
    let streams = [
        DataClientBusStream::Top(Symbol::new("A")),
        DataClientBusStream::Top(Symbol::new("B")),
        DataClientBusStream::Bars(Symbol::new("A"), minute),
        DataClientBusStream::Bars(Symbol::new("B"), minute),
    ];
    let _leases: Vec<_> =
        streams.iter().zip(&heard).map(|(s, h)| hold_for(&engine, *s, h).expect("room")).collect();
    let connections = engine.connections();
    assert_eq!(connections.len(), 1, "{connections:?}");
    assert_eq!(connections[0].streams, ["A@bars", "A@top", "B@bars", "B@top"]);
    let c = DataClientBusStream::Top(Symbol::new("C"));
    let refused = hold_for(&engine, c, &Arc::default()).expect_err("the class is full");
    assert!(matches!(refused, DataClientError::Cap(_)), "{refused:?}");
    wait_until("the link dialled", || fake.conn_of("B@top").is_some());
    let link = fake.conn_of("A@top").expect("carried");
    link.push("A@top|q:1");
    link.push("B@bars|bar:60000");
    wait_until("both frames", || !heard[0].all().is_empty() && !heard[3].all().is_empty());
    assert_eq!(heard[0].all(), ["A quote 1".to_string()]);
    assert!(heard[1].all().is_empty() && heard[2].all().is_empty(), "no frame crossed a stream");
    assert!(heard[3].all()[0].starts_with("data Bar"), "{:?}", heard[3].all());
}

/// ⚠ **An end the venue ANSWERED says `Stale`, a transport end `GapStart`** (decision 0336 point 7, the venue's word
/// per answer): a dial refused with an answer (a 4xx, a refused login) and a frame that ends the connection with one
/// (`Ends`) make the top stream `Stale`, which the link dead-man never counts, and its next quote `Live`; the socket
/// that then simply drops is a `GapStart`.
#[test]
fn an_answered_end_says_stale_and_a_transport_end_a_gap() {
    let (knobs, fake) = (Arc::new(Knobs::default()), Arc::new(Fake::default()));
    let dials = std::sync::atomic::AtomicUsize::new(0);
    let ordinary = fake_dial(&fake);
    let dial: DataClientBusDial = Arc::new(move |url, opts| {
        if dials.fetch_add(1, Ordering::SeqCst) == 0 {
            return Err(DataClientBusDialError::answered(
                "HTTP 403 (the fake venue refused the token)",
            ));
        }
        ordinary(url, opts)
    });
    let engine = one_link(&knobs, row(1), dial);
    let heard = Arc::new(Heard::default());
    let _lease =
        hold_for(&engine, DataClientBusStream::Top(Symbol::new("A")), &heard).expect("held");
    wait_until("the second dial", || fake.conn_of("A@top").is_some());
    fake.conn_of("A@top").expect("carried").push("A@top|q:1");
    wait_until("the quote", || heard.all().iter().any(|l| l == "A quote 1"));
    let said: Vec<String> = heard.all().into_iter().filter(|l| !l.starts_with("down")).collect();
    assert!(
        said[0].starts_with("health Stale"),
        "the refused open is Stale, never a gap: {said:?}"
    );
    assert_eq!(said[1..], ["live".to_string(), "A quote 1".to_string()]);

    fake.conn_of("A@top").expect("carried").push("ends");
    wait_until("the reopen", || fake.dials.lock().unwrap().len() == 2);
    let conn = fake.conn_of("A@top").expect("carried");
    conn.push("A@top|q:2");
    wait_until("the quote", || heard.all().iter().any(|l| l == "A quote 2"));
    conn.closed.store(true, Ordering::Relaxed);
    wait_until("the drop's gap", || heard.all().iter().any(|l| l == "gap"));
    let said: Vec<String> = heard.all().into_iter().filter(|l| !l.starts_with("down")).collect();
    assert!(said[3].starts_with("health Stale"), "the answered end is Stale: {said:?}");
    assert_eq!(said[4..], ["live".to_string(), "A quote 2".to_string(), "gap".to_string()]);
}

/// Two top streams of [`OneLink`] on one OPEN connection, each with its holder (what the per-stream tests start from).
fn two_links_open(engine: &DataClientBusEngine<OneLink>) -> (Conn, Arc<Heard>, Arc<Heard>) {
    let inner = &engine.inner;
    let conn = Conn::new(MarketDataClass::Top, "fake://link");
    let (a, b) = (Arc::new(Heard::default()), Arc::new(Heard::default()));
    conn.place(inner, "A@top", top_slot(1, "A", &a), None);
    conn.place(inner, "B@top", top_slot(2, "B", &b), None);
    conn.opened(inner, &[]);
    conn.live();
    lock(&conn.shared).outbox.clear();
    (conn, a, b)
}

/// **A stream refused FOR NOW is `Stale` and asked again after the venue's wait** (ig's REQERR ladder): `Stale` once
/// however often it is refused, its subscribe again once the venue's 30 ms ran, its first quote `Live`; the sibling and
/// the connection never noticed.
#[test]
fn a_stream_refused_for_now_is_stale_and_asked_again_after_the_venues_wait() {
    let knobs = Arc::new(Knobs::default());
    let (engine, clock) = one_link_clocked(&knobs, &Arc::default());
    let inner = &engine.inner;
    let (conn, a, b) = two_links_open(&engine);
    assert_eq!(conn.frame(inner, "later#B@top"), WebsocketSessionFrameOutcome::Confirm);
    assert_eq!(conn.frame(inner, "later#B@top"), WebsocketSessionFrameOutcome::Confirm);
    advance(&clock, 29);
    conn.service(inner, true);
    assert!(lock(&conn.shared).outbox.is_empty(), "not before the venue's wait");
    advance(&clock, 1);
    conn.service(inner, true);
    assert_eq!(lock(&conn.shared).outbox.clone(), ["SUB B@top".to_string()]);
    assert_eq!(conn.frame(inner, "B@top|q:1"), WebsocketSessionFrameOutcome::Confirm);
    let heard = b.all();
    assert_eq!(heard.len(), 3, "{heard:?}");
    assert!(heard[0].starts_with("health Stale"), "{heard:?}");
    assert_eq!(heard[1..], ["live".to_string(), "B quote 1".to_string()]);
    assert!(a.all().is_empty(), "the sibling never noticed: {:?}", a.all());
}

/// **A dial waits while the venue holds it** (ig's lockout after a refused login, no dial while the FX market is
/// closed): on the engine's clock, no dial while the venue's 80 ms have not run however long the test waits, the dial
/// once they have, and the venue asked again past the hold.
#[test]
fn a_held_dial_waits_the_venues_hold_and_asks_again() {
    let (knobs, fake) = (Arc::new(Knobs::default()), Arc::new(Fake::default()));
    knobs.holds.lock().unwrap().push_back(Duration::from_millis(80));
    let (engine, clock) = one_link_clocked(&knobs, &fake);
    let a = DataClientBusStream::Top(Symbol::new("A"));
    let _lease = hold_for(&engine, a, &Arc::default()).expect("held");
    wait_until("the hold asked", || knobs.holds.lock().unwrap().is_empty());
    advance(&clock, 79);
    std::thread::sleep(Duration::from_millis(100));
    assert!(fake.dials.lock().unwrap().is_empty(), "no dial while the venue holds it");
    advance(&clock, 1);
    wait_until("the dial", || !fake.dials.lock().unwrap().is_empty());
}

/// **A top stream with the venue's freshness says `Stale` behind a live connection, and `Live` before its next quote**
/// (oanda's 300 s, ig's 15 s after the ack): armed when its subscribe goes out and again at its ack, so the acked
/// stream is judged from the ack.
#[test]
fn a_top_stream_with_freshness_is_stale_when_quiet_and_live_at_its_next_quote() {
    let knobs = Arc::new(Knobs::default());
    let freshness = Some(Duration::from_millis(60));
    knobs
        .voices
        .lock()
        .unwrap()
        .insert("top", DataClientBusVoice { gaps: true, freshness, ..Default::default() });
    let (engine, clock) = one_link_clocked(&knobs, &Arc::default());
    let inner = &engine.inner;
    let (conn, a, b) = two_links_open(&engine);
    advance(&clock, 35);
    conn.frame(inner, "B@top|ack");
    advance(&clock, 35);
    conn.service(inner, true);
    assert!(a.all()[0].starts_with("health Stale"), "70 ms since its open: {:?}", a.all());
    assert!(b.all().is_empty(), "35 ms since its ack: {:?}", b.all());
    conn.frame(inner, "A@top|q:1");
    assert_eq!(a.all()[1..], ["live".to_string(), "A quote 1".to_string()]);
    advance(&clock, 40);
    conn.service(inner, true);
    assert!(b.all()[0].starts_with("health Stale"), "75 ms since its ack: {:?}", b.all());
    assert_eq!(a.all().len(), 3, "40 ms since its quote: {:?}", a.all());
}

/// **A stalled stream says `GapStart` and is subscribed again in place, alone, each stall in a row twice as late**
/// (ig's dealable item with no update): the first silence of 40 ms re-subscribes it (one gap), the second waits 80 ms
/// (no second gap), its next quote says `Live`; a venue that says no stall now (its market closed) stalls nothing.
#[test]
fn a_stalled_stream_is_subscribed_again_alone_its_wait_doubled() {
    let knobs = Arc::new(Knobs::default());
    let stall =
        DataClientBusStall { after: Duration::from_millis(40), max: Duration::from_millis(100) };
    let voice = DataClientBusVoice { gaps: true, stall: Some(stall), ..Default::default() };
    knobs.voices.lock().unwrap().insert("top", voice);
    knobs.stalls.store(true, Ordering::Relaxed);
    let (engine, clock) = one_link_clocked(&knobs, &Arc::default());
    let inner = &engine.inner;
    let (conn, a, b) = two_links_open(&engine);
    conn.frame(inner, "A@top|q:1");
    advance(&clock, 39);
    conn.service(inner, true);
    assert!(lock(&conn.shared).outbox.is_empty(), "not before its 40 ms");
    advance(&clock, 1);
    conn.service(inner, true);
    let first = std::mem::take(&mut lock(&conn.shared).outbox);
    assert_eq!(
        first,
        ["UNSUB A@top".to_string(), "SUB A@top".to_string()],
        "A alone: B had no data"
    );
    advance(&clock, 79);
    conn.service(inner, true);
    assert!(lock(&conn.shared).outbox.is_empty(), "the second stall waits 80 ms");
    advance(&clock, 1);
    conn.service(inner, true);
    assert_eq!(std::mem::take(&mut lock(&conn.shared).outbox).len(), 2, "the second stall");
    conn.frame(inner, "A@top|q:2");
    assert_eq!(a.all(), ["A quote 1", "gap", "live", "A quote 2"].map(String::from));
    assert!(b.all().is_empty(), "{:?}", b.all());
    knobs.stalls.store(false, Ordering::Relaxed);
    advance(&clock, 60);
    conn.service(inner, true);
    assert!(lock(&conn.shared).outbox.is_empty(), "no stall while the venue says none now");
}

/// **A bars stream with the venue's voice says its gaps, and `Live` AFTER the frame's bars** (oanda's caught-up closes
/// first, ig's candles): a drop opens its gap, the first bar frame after hands the bar, then `Live`.
#[test]
fn a_bars_stream_says_its_gap_and_live_after_its_bars() {
    let knobs = Arc::new(Knobs::default());
    let voice = DataClientBusVoice { gaps: true, ..Default::default() };
    knobs.voices.lock().unwrap().insert("bars", voice);
    let engine = one_link(&knobs, row(50), fake_dial(&Arc::default()));
    let inner = &engine.inner;
    let conn = Conn::new(MarketDataClass::BarsMark, "fake://link");
    let heard = Arc::new(Heard::default());
    let minute = BarInterval::from_word("1m").expect("1m");
    let slot = HolderSlot {
        id: 1,
        stream: DataClientBusStream::Bars(Symbol::new("A"), minute),
        holder: Arc::clone(&heard) as Arc<dyn DataClientBusHolder>,
        grid: None,
        priority: DataClientBusPriority::Other,
    };
    conn.place(inner, "A@bars", slot, None);
    conn.opened(inner, &[]);
    conn.closed(inner, "the fake venue reset the socket");
    conn.opened(inner, &[]);
    conn.frame(inner, "A@bars|bar:60000");
    let said: Vec<String> = heard.all().into_iter().filter(|l| !l.starts_with("down")).collect();
    assert_eq!(said.len(), 3, "{said:?}");
    assert_eq!(said[0], "gap");
    assert!(said[1].starts_with("data Bar"), "{said:?}");
    assert_eq!(said[2], "live", "after the bar");
}

/// A fake socket that records, by its dial number, when it was let go.
struct Dropped(FakeSocket, usize, Arc<Mutex<Vec<usize>>>);

impl WebsocketSessionMarketStream for Dropped {
    fn read_frame(&mut self) -> Result<String, WebsocketSessionUserError> {
        self.0.read_frame()
    }
    fn send_text(&mut self, s: &str) -> Result<(), WebsocketSessionUserError> {
        self.0.send_text(s)
    }
}

impl Drop for Dropped {
    fn drop(&mut self) {
        self.2.lock().unwrap().push(self.1);
    }
}

/// **A `Reopen` row re-opens make before break** (oanda's `instruments=`): a stream joining an open connection sends no
/// message; the new set is dialled while the old connection serves (its quotes keep coming), the old one goes only once
/// the new one is up, and the joining stream's quotes come on it; nobody heard a gap. A reopen whose dial is refused
/// says `Stale` to the joining stream alone, the old connection serving on, and the next reopen carries it.
#[test]
fn a_reopen_row_dials_the_new_set_before_it_lets_the_old_one_go() {
    let (knobs, fake) = (Arc::new(Knobs::default()), Arc::new(Fake::default()));
    let (go, gate) = std::sync::mpsc::channel::<()>();
    let gate = Mutex::new(gate);
    let dropped = Arc::new(Mutex::new(Vec::<usize>::new()));
    let (dials, gone) = (Arc::clone(&fake), Arc::clone(&dropped));
    let dial: DataClientBusDial = Arc::new(move |url, _| {
        let n = dials.dials.lock().unwrap().len();
        if n > 0 {
            // A reopen's dial waits for the test (once the test is over, it is refused); the third is refused with an
            // answer.
            if gate.lock().unwrap().recv().is_err() {
                return Err("the test is over".into());
            }
            if n == 2 {
                dials.dials.lock().unwrap().push(Arc::new(FakeConn::default()));
                return Err(DataClientBusDialError::answered("HTTP 400"));
            }
        }
        let conn = Arc::new(FakeConn::default());
        if let Some((_, list)) = url.split_once('?') {
            conn.names.lock().unwrap().extend(list.split('/').map(str::to_string));
        }
        dials.dials.lock().unwrap().push(Arc::clone(&conn));
        Ok(Box::new(Dropped(FakeSocket(conn), n, Arc::clone(&gone)))
            as Box<dyn WebsocketSessionMarketStream + Send>)
    });
    let reopen = MarketDataLimits { subscribe: MarketDataSubscribe::Reopen, ..row(50) };
    let engine = one_link(&knobs, reopen, dial);
    // Bound after the engine so it drops first: a reopen dial still at the gate when the test ends (C's or B's lease
    // dropping starts one, a failed wait unwinding leaves one) is refused, never joined forever by the engine's drop.
    let go = go;
    let (a, b, c) =
        (Arc::new(Heard::default()), Arc::new(Heard::default()), Arc::new(Heard::default()));
    let _a = hold_for(&engine, DataClientBusStream::Top(Symbol::new("A")), &a).expect("held");
    wait_until("the first dial", || fake.conn_of("A@top").is_some());
    let first = fake.conn_of("A@top").expect("carried");
    let _b = hold_for(&engine, DataClientBusStream::Top(Symbol::new("B")), &b).expect("held");
    first.push("A@top|q:1");
    wait_until("the old connection serving", || a.all().iter().any(|l| l == "A quote 1"));
    first.push("A@top|q:2");
    wait_until("still serving", || a.all().iter().any(|l| l == "A quote 2"));
    assert!(first.sent.lock().unwrap().is_empty(), "a fixed set: no message");
    assert!(dropped.lock().unwrap().is_empty(), "the old connection stays until the new one is up");
    go.send(()).expect("the dial");
    wait_until("the swap", || dropped.lock().unwrap().as_slice() == [0]);
    let second = fake.conn_of("B@top").expect("the new set");
    assert!(second.carries("A@top"), "it carries the old set too");
    second.push("B@top|q:3");
    wait_until("B's quote", || b.all().iter().any(|l| l == "B quote 3"));
    assert!(!a.all().iter().any(|l| l == "gap" || l.starts_with("down")), "{:?}", a.all());

    let _c = hold_for(&engine, DataClientBusStream::Top(Symbol::new("C")), &c).expect("held");
    go.send(()).expect("the refused dial");
    wait_until("C's refusal", || c.all().iter().any(|l| l.starts_with("health Stale")));
    second.push("A@top|q:4");
    wait_until("the old connection serving on", || a.all().iter().any(|l| l == "A quote 4"));
    go.send(()).expect("the next reopen");
    wait_until("C carried", || fake.conn_of("C@top").is_some_and(|c| c.carries("A@top")));
    fake.conn_of("C@top").expect("carried").push("C@top|q:5");
    wait_until("C's quote", || c.all().iter().any(|l| l == "C quote 5"));
    assert_eq!(c.all()[1..], ["live".to_string(), "C quote 5".to_string()]);
    assert!(!b.all().iter().any(|l| l == "gap" || l.starts_with("health")), "{:?}", b.all());
}

/// **A first-quote seed lands only before the stream's first quote** (oanda's REST first price, beside a stream open
/// that may hang): a seed that answers first is written, then the stream's quotes; a seed that answers after a live
/// quote writes nothing.
#[test]
fn a_first_quote_seed_lands_only_before_the_streams_first_quote() {
    use crate::data_client::bus::client::DataClientBusClient;
    use vike_data::{DataClient, DataClientSink, RecordingSink};
    let seeded = |bid: f64| TickQuote {
        timestamp: 1,
        local_timestamp: 0,
        bid,
        ask: bid,
        bid_size: 1.0,
        ask_size: 1.0,
        symbol: Symbol::default(),
    };
    for seed_first in [true, false] {
        let (knobs, fake) = (Arc::new(Knobs::default()), Arc::new(Fake::default()));
        let (go, gate) = std::sync::mpsc::channel();
        *knobs.seed.lock().unwrap() = Some((seeded(7.0), gate));
        let engine = Arc::new(one_link(&knobs, row(1), fake_dial(&fake)));
        let sink = Arc::new(RecordingSink::default());
        let writes = Arc::clone(&sink) as Arc<dyn DataClientSink>;
        let mut client = DataClientBusClient::new(Arc::clone(&engine), writes, || {});
        client.subscribe_quotes(Symbol::new("A")).expect("held");
        wait_until("the dial", || fake.conn_of("A@top").is_some());
        let quotes = || sink.quotes().iter().map(|(_, _, q)| q.bid).collect::<Vec<f64>>();
        if seed_first {
            go.send(()).expect("the seed");
            wait_until("the seed", || !quotes().is_empty());
            fake.conn_of("A@top").expect("carried").push("A@top|q:1");
            wait_until("the stream's quote", || quotes().len() == 2);
            assert_eq!(quotes(), [7.0, 1.0]);
        } else {
            fake.conn_of("A@top").expect("carried").push("A@top|q:1");
            wait_until("the stream's quote", || !quotes().is_empty());
            go.send(()).expect("the seed");
            std::thread::sleep(Duration::from_millis(50));
            assert_eq!(quotes(), [1.0], "a seed after a live quote writes nothing");
        }
    }
}

/// **What a book says beside itself reaches its whole-book lane alone** (polymarket's recorded snapshots and deltas,
/// the L2 archive): the book lane writes a `Snapshot` for the whole book and a `Delta` for the diff, each at the book's
/// sequence; a DOM of the same stream writes no record.
#[test]
fn a_books_record_reaches_the_book_lane_and_never_the_dom() {
    use crate::data_client::bus::client::DataClientBusClient;
    use vike_data::{DataClient, DataClientSink, RecordingSink};
    use vike_marketdata::L2BookUpdateKind::{Delta, Snapshot};
    let (knobs, fake) = (Arc::new(Knobs::default()), Arc::new(Fake::default()));
    let row = MarketDataLimits { seed: MarketDataSeed::Resubscribe, ..row(50) };
    let engine = Arc::new(one_link(&knobs, row, fake_dial(&fake)));
    let (book_sink, dom_sink) =
        (Arc::new(RecordingSink::default()), Arc::new(RecordingSink::default()));
    let to_book = Arc::clone(&book_sink) as Arc<dyn DataClientSink>;
    let to_dom = Arc::clone(&dom_sink) as Arc<dyn DataClientSink>;
    let mut book = DataClientBusClient::new(Arc::clone(&engine), to_book, || {});
    let mut dom = DataClientBusClient::new(Arc::clone(&engine), to_dom, || {});
    book.subscribe_book(Symbol::new("A")).expect("held");
    dom.subscribe_depth(Symbol::new("A")).expect("held");
    wait_until("the dial", || fake.conn_of("A@book").is_some());
    let conn = fake.conn_of("A@book").expect("carried");
    conn.push("A@book|s:100");
    conn.push("A@book|d:101:1:5");
    wait_until("both records", || book_sink.book_updates().len() == 2);
    let kinds: Vec<_> =
        book_sink.book_updates().into_iter().map(|(_, _, u)| (u.kind, u.sequence)).collect();
    assert_eq!(kinds, [(Snapshot, 100), (Delta, 101)]);
    assert!(dom_sink.book_updates().is_empty(), "a DOM writes no record");
    assert_eq!(engine.connections().len(), 1, "one book stream for both lanes");
}

/// **A book lane holds its book on the grid its venue answers, and a venue that knows none refuses the subscribe**
/// (polymarket's REST-read tick): the whole book is folded on the venue's 0.001, never on the 1.0 its levels infer; a
/// refused grid refuses the subscribe in the venue's words and dials nothing.
#[test]
fn a_book_lane_holds_its_venues_grid_and_a_refused_grid_refuses_the_subscribe() {
    use crate::data_client::bus::client::DataClientBusClient;
    use vike_data::{DataClient, DataClientSink, RecordingSink};
    let (knobs, fake) = (Arc::new(Knobs::default()), Arc::new(Fake::default()));
    *knobs.grid.lock().unwrap() = Some(Ok(Some(0.001)));
    let row = MarketDataLimits { seed: MarketDataSeed::Resubscribe, ..row(50) };
    let engine = Arc::new(one_link(&knobs, row, fake_dial(&fake)));
    let sink = Arc::new(RecordingSink::default());
    let writes = Arc::clone(&sink) as Arc<dyn DataClientSink>;
    let mut client = DataClientBusClient::new(Arc::clone(&engine), writes, || {});
    client.subscribe_book(Symbol::new("A")).expect("the venue's grid");
    wait_until("the dial", || fake.conn_of("A@book").is_some());
    fake.conn_of("A@book").expect("carried").push("A@book|s:1");
    wait_until("the book", || !sink.books().is_empty());
    assert_eq!(sink.books()[0].2.tick_size, 0.001, "the venue's grid, not the inferred 1.0");
    *knobs.grid.lock().unwrap() = Some(Err("polymarket: no tick is known for B"));
    let refused = client.subscribe_book(Symbol::new("B")).expect_err("no grid");
    assert!(
        matches!(&refused, DataClientError::Subscribe(why) if why.text().contains("no tick is known")),
        "{refused:?}"
    );
    assert_eq!(engine.connections()[0].streams, ["A@book".to_string()], "nothing was held");
}

/// What one book holder was handed: each book's tick.
#[derive(Default)]
struct Ticks(Mutex<Vec<f64>>);

impl DataClientBusHolder for Ticks {
    fn event(&self, _: &DataClientBusStream, event: DataClientBusHolderEvent<'_>) {
        if let DataClientBusHolderEvent::Book(book) = event {
            self.0.lock().unwrap().push(book.tick_size);
        }
    }
}

/// **A holder's grid the venue's fold moved outlives a drop** (polymarket's `tick_size_change`, which its book kept
/// across a reconnect before the engine): a book held on 0.01 and moved to 0.001 by the venue is rebuilt on 0.001 by
/// the whole book after the drop, never on the holder's first grid.
#[test]
fn a_book_grid_the_venue_moved_outlives_a_drop() {
    let knobs = Arc::new(Knobs::default());
    let row = MarketDataLimits { seed: MarketDataSeed::Resubscribe, ..row(50) };
    let (engine, _clock) = one_link_on_clock(&knobs, &Arc::default(), row);
    let inner = &engine.inner;
    let ticks = Arc::new(Ticks::default());
    let conn = Conn::new(MarketDataClass::Book, "fake://link");
    let slot = HolderSlot {
        id: 1,
        stream: DataClientBusStream::Book(Symbol::new("A")),
        holder: Arc::clone(&ticks) as Arc<dyn DataClientBusHolder>,
        grid: Some(0.01f64.to_bits()),
        priority: DataClientBusPriority::Other,
    };
    conn.place(inner, "A@book", slot, None);
    conn.opened(inner, &[]);
    conn.frame(inner, "A@book|s:1");
    conn.frame(inner, "A@book|g:0.001");
    conn.closed(inner, "the socket dropped");
    conn.opened(inner, &[]);
    conn.frame(inner, "A@book|s:2");
    assert_eq!(*ticks.0.lock().unwrap(), [0.01, 0.001, 0.001]);
}

/// **A stream whose voice says so is `Live` at its first frame after a drop, whatever the frame holds** (polymarket's
/// trades: a print can be hours away, and the `book` frame a reconnect's subscribe brings proves the stream flows); a
/// stream of the default voice waits for its data.
#[test]
fn a_live_at_frame_stream_is_live_at_its_first_frame_after_a_drop() {
    let knobs = Arc::new(Knobs::default());
    let voice = DataClientBusVoice { gaps: true, live_at_frame: true, ..Default::default() };
    knobs.voices.lock().unwrap().insert("trades", voice);
    let (engine, _clock) = one_link_clocked(&knobs, &Arc::default());
    let inner = &engine.inner;
    let (trades, top) = (Arc::new(Heard::default()), Arc::new(Heard::default()));
    let conn = Conn::new(MarketDataClass::Trades, "fake://link");
    let trades_slot = HolderSlot {
        id: 1,
        stream: DataClientBusStream::Trades(Symbol::new("A")),
        holder: Arc::clone(&trades) as Arc<dyn DataClientBusHolder>,
        grid: None,
        priority: DataClientBusPriority::Other,
    };
    conn.place(inner, "A@trades", trades_slot, None);
    conn.place(inner, "A@top", top_slot(2, "A", &top), None);
    conn.opened(inner, &[]);
    conn.live();
    conn.closed(inner, "the socket dropped");
    conn.opened(inner, &[]);
    conn.frame(inner, "A@trades|ack");
    conn.frame(inner, "A@top|ack");
    let said = |heard: &Heard| -> Vec<String> {
        heard.all().into_iter().filter(|line| !line.starts_with("down")).collect()
    };
    assert_eq!(said(&trades), ["gap", "live"]);
    assert_eq!(said(&top), ["gap"], "the default voice waits for the stream's data");
}

// ---- Poll (engine 2b-2) -------------------------------------------------------------------------------------------

/// fxcm's poll row: quotes and bars two a class on ONE connection (the reconcile session's table), a poll every 2 s end
/// to start, every 30 s while every wanted market is closed.
fn poll_row() -> MarketDataLimits {
    let pace = MarketDataPoll {
        every: Duration::from_millis(2_000),
        closed_every: Duration::from_millis(30_000),
    };
    MarketDataLimits {
        ownership: MarketDataOwnership::Poll,
        max_connections: Some(1),
        seed: MarketDataSeed::Snapshot,
        streams_per_connection: [None, Some(2), None, Some(2)],
        poll: Some(pace),
        ..row(2)
    }
}

/// [`OneLink`] polling its route, with `answers` scripted, on a clock the test moves.
fn polling(
    answers: Vec<Answer>,
) -> (DataClientBusEngine<OneLink>, Arc<Knobs>, Arc<Fake>, Arc<AtomicI64>) {
    let (knobs, fake) = (Arc::new(Knobs::default()), Arc::new(Fake::default()));
    knobs.polled.store(true, Ordering::Relaxed);
    knobs.answers.lock().unwrap().extend(answers);
    let (engine, clock) = one_link_on_clock(&knobs, &fake, poll_row());
    (engine, knobs, fake, clock)
}

/// How many polls `knobs` was asked.
fn polls(knobs: &Knobs) -> usize {
    knobs.polls.lock().unwrap().len()
}

/// A `Poll` row is served with its pace, refused without one.
#[test]
fn a_poll_row_is_served_with_its_pace_and_refused_without() {
    assert!(DataClientBusEngine::new(OneLink(Arc::default()), poll_row()).is_ok());
    let paceless = MarketDataLimits { poll: None, ..poll_row() };
    let refused =
        DataClientBusEngine::new(OneLink(Arc::default()), paceless).err().expect("no pace");
    assert!(refused.contains("not served by the engine yet"), "{refused}");
}

/// **A polled route reads on the row's pace and dials nothing** (fxcm's Offers table, oanda's candles): the first
/// poll at once for the streams held, asked at the engine's time, each frame routed to its stream; the next only once
/// the row's 2 s have run since the last ended, however long the test waits before; its quote delivered again, never
/// deduplicated (fxcm's every-poll quotes).
#[test]
fn a_polled_route_reads_on_the_rows_pace_redelivers_and_dials_nothing() {
    let again = || Answer::Polled(vec!["A@top|q:1"], DataClientBusPollNext::Every);
    let (engine, knobs, fake, clock) = polling(vec![again(), again()]);
    let heard = Arc::new(Heard::default());
    let _a = hold_for(&engine, DataClientBusStream::Top(Symbol::new("A")), &heard).expect("held");
    wait_until("the first poll's quote", || heard.all() == ["A quote 1"]);
    assert_eq!(knobs.polls.lock().unwrap().clone(), [(vec!["A@top".to_string()], T0)]);
    advance(&clock, 1_999);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(polls(&knobs), 1, "the row's quiet, end to start");
    advance(&clock, 1);
    wait_until("the second poll's quote", || heard.all().len() == 2);
    assert_eq!(heard.all(), ["A quote 1", "A quote 1"].map(String::from), "never deduplicated");
    assert!(fake.dials.lock().unwrap().is_empty(), "a poll dials nothing");
}

/// **A closed market polls slowly until a stream joins** (fxcm's 30 s while every wanted pair's market is closed): the
/// row's 2 s pass with no poll; a newly held stream brings the next one forward to 2 s after the last, and it reads
/// both streams.
#[test]
fn a_closed_market_polls_slowly_until_a_stream_joins() {
    let (engine, knobs, _fake, clock) =
        polling(vec![Answer::Polled(Vec::new(), DataClientBusPollNext::Closed)]);
    let a = DataClientBusStream::Top(Symbol::new("A"));
    let _a = hold_for(&engine, a, &Arc::default()).expect("held");
    wait_until("the first poll", || polls(&knobs) == 1);
    advance(&clock, 2_000);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(polls(&knobs), 1, "a closed market waits its 30 s");
    let b = DataClientBusStream::Top(Symbol::new("B"));
    let _b = hold_for(&engine, b, &Arc::default()).expect("held");
    wait_until("the poll a new stream brings forward", || polls(&knobs) == 2);
    let second = knobs.polls.lock().unwrap()[1].clone();
    assert_eq!(second, (vec!["A@top".to_string(), "B@top".to_string()], T0 + 2_000));
}

/// **A failed poll says its word, a panicking one a gap, and each polls again after the session's backoff** (fxcm's
/// refused read and its dead poller's restart): a refusal the venue answered is `Stale`, its next quote `Live`; a poll
/// that panics is a transport end, `GapStart`; the connection lives on in both.
#[test]
fn a_failed_poll_says_its_word_and_a_panicking_one_a_gap_each_polled_again() {
    let (engine, knobs, _fake, clock) = polling(vec![
        Answer::Failed(DataClientBusDialError::answered("the venue refused the read")),
        Answer::Polled(vec!["A@top|q:1"], DataClientBusPollNext::Every),
        Answer::Panics,
        Answer::Polled(vec!["A@top|q:2"], DataClientBusPollNext::Every),
    ]);
    let heard = Arc::new(Heard::default());
    let _a = hold_for(&engine, DataClientBusStream::Top(Symbol::new("A")), &heard).expect("held");
    wait_until("the quote after the refusal", || heard.all().iter().any(|l| l == "A quote 1"));
    advance(&clock, 2_000);
    wait_until("the quote after the panic", || heard.all().iter().any(|l| l == "A quote 2"));
    let said: Vec<String> = heard.all().into_iter().filter(|l| !l.starts_with("down")).collect();
    assert!(said[0].starts_with("health Stale"), "the answered refusal is Stale: {said:?}");
    assert_eq!(said[1..], ["live", "A quote 1", "gap", "live", "A quote 2"].map(String::from));
    assert_eq!(polls(&knobs), 4);
}

/// **A venue of ONE connection refuses past its number by its symbols** (fxcm's 16, dukascopy's 8; the row's number,
/// in the engine's id), and another class still fits on its own number.
#[test]
fn a_one_connection_venue_refuses_past_its_number_by_its_symbols() {
    let (engine, _knobs, _fake, _clock) = polling(Vec::new());
    let top = |s: &str| DataClientBusStream::Top(Symbol::new(s));
    let _a = hold_for(&engine, top("A"), &Arc::default()).expect("room");
    let _b = hold_for(&engine, top("B"), &Arc::default()).expect("room");
    let refused = hold_for(&engine, top("C"), &Arc::default()).expect_err("the cap");
    let DataClientError::Cap(refusal) = &refused else { panic!("{refused:?}") };
    let words = refusal.text();
    assert!(
        words.ends_with("2 top symbols are held, the venue's most (2): `C@top` was not subscribed"),
        "{words}"
    );
    let minute = BarInterval::from_word("1m").expect("1m");
    let bars = DataClientBusStream::Bars(Symbol::new("A"), minute);
    assert!(hold_for(&engine, bars, &Arc::default()).is_ok(), "bars count on their own number");
}

/// A fake socket whose reads wait while its switch is up: its connection's thread cannot see a stop meanwhile.
struct HeldSocket(FakeSocket, Arc<AtomicBool>);

impl WebsocketSessionMarketStream for HeldSocket {
    fn read_frame(&mut self) -> Result<String, WebsocketSessionUserError> {
        while self.1.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(1));
        }
        self.0.read_frame()
    }

    fn send_text(&mut self, s: &str) -> Result<(), WebsocketSessionUserError> {
        self.0.send_text(s)
    }
}

/// **A closing connection is taken back, never counted twice** (a row of ONE connection: fxcm's poll, ig's link): its
/// last stream left and its thread has not ended, so it still holds the row's one connection; a stream asked meanwhile
/// is placed on it instead of being refused `connections_full`. The same connection carries it, no second dial, and
/// the new stream's frames reach its holder.
#[test]
fn a_closing_connection_is_taken_back_by_the_next_stream() {
    let fake = Arc::new(Fake::default());
    let held = Arc::new(AtomicBool::new(false));
    let dial: DataClientBusDial = {
        let (fake, held) = (Arc::clone(&fake), Arc::clone(&held));
        Arc::new(move |url, _| {
            let conn = Arc::new(FakeConn::default());
            if let Some((_, list)) = url.split_once('?') {
                conn.names.lock().unwrap().extend(list.split('/').map(str::to_string));
            }
            fake.dials.lock().unwrap().push(Arc::clone(&conn));
            let socket = HeldSocket(FakeSocket(conn), Arc::clone(&held));
            Ok(Box::new(socket) as Box<dyn WebsocketSessionMarketStream + Send>)
        })
    };
    let one = MarketDataLimits { max_connections: Some(1), ..row(1) };
    let clock = Arc::new(vike_model::now_ms);
    let engine = DataClientBusEngine::with_dial(FakeVenue(Arc::clone(&fake)), one, dial, clock)
        .expect("the engine serves the fake row");
    let a = hold_for(&engine, DataClientBusStream::Top(Symbol::new("A")), &Arc::default())
        .expect("room");
    wait_until("the connection dialled", || fake.conn_of("A@top").is_some());
    // Its thread waits in a read, so the stop the release raises is not seen before the next stream comes.
    held.store(true, Ordering::SeqCst);
    std::thread::sleep(Duration::from_millis(30));
    drop(a);
    assert!(engine.connections().is_empty(), "the empty connection left the list");
    let heard = Arc::new(Heard::default());
    let _b = hold_for(&engine, DataClientBusStream::Top(Symbol::new("B")), &heard)
        .expect("the closing connection is taken back, not refused");
    assert_eq!(engine.connections().len(), 1);
    held.store(false, Ordering::SeqCst);
    wait_until("B subscribed on it", || fake.conn_of("B@top").is_some());
    assert_eq!(fake.dials.lock().unwrap().len(), 1, "the same connection, no second dial");
    fake.conn_of("B@top").expect("carried").push("B@top|q:2");
    wait_until("B's quote", || !heard.all().is_empty());
    assert_eq!(heard.all(), ["B quote 2".to_string()]);
}

/// A holder whose every quote panics (a session's broken sink), counting the quotes it was handed.
#[derive(Default)]
struct Panics(std::sync::atomic::AtomicUsize);

impl DataClientBusHolder for Panics {
    fn event(&self, _: &DataClientBusStream, event: DataClientBusHolderEvent<'_>) {
        if let DataClientBusHolderEvent::Data(DataClientEvent::Quote(_), _) = event {
            self.0.fetch_add(1, Ordering::SeqCst);
            panic!("the holder's sink broke");
        }
    }
}

/// **A holder that panics is detached, and its connection's thread serves the others** (the old bus's rule, on an
/// owned connection): the quote that panics one holder of a stream reaches its other holder, and so does the next,
/// while the faulty holder is handed nothing more.
#[test]
fn a_holder_that_panics_is_detached_and_its_connection_serves_the_others() {
    let (engine, fake) = engine(1);
    let panics = Arc::new(Panics::default());
    let heard = Arc::new(Heard::default());
    let a = DataClientBusStream::Top(Symbol::new("A"));
    let faulty = Arc::clone(&panics) as Arc<dyn DataClientBusHolder>;
    let _faulty = engine.hold(a, faulty, None, DataClientBusPriority::Other).expect("room");
    let _held = hold_for(&engine, a, &heard).expect("held");
    wait_until("the connection dialled", || fake.conn_of("A@top").is_some());
    let link = fake.conn_of("A@top").expect("carried");
    link.push("A@top|q:1");
    link.push("A@top|q:2");
    wait_until("both quotes", || heard.all().len() == 2);
    assert_eq!(heard.all(), ["A quote 1".to_string(), "A quote 2".to_string()]);
    assert_eq!(panics.0.load(Ordering::SeqCst), 1, "detached at its first panic");
}

/// Hold `stream` and let it go, `times` times in a row on `engine`, the next hold coming 0 to 6 ms after each release
/// (before, while and after the connection's thread sees its stop and ends): a one-connection row refuses none.
fn churn<V: DataClientBusVenue>(
    engine: &DataClientBusEngine<V>,
    stream: DataClientBusStream,
    times: usize,
) {
    for i in 0..times {
        let lease = hold_for(engine, stream, &Arc::default())
            .unwrap_or_else(|e| panic!("hold {i} of a one-connection row was refused: {e:?}"));
        if i % 2 == 0 {
            std::thread::sleep(Duration::from_millis(1));
        }
        drop(lease);
        let micros = u64::try_from(i.wrapping_mul(1543) % 6000).expect("under 6000");
        std::thread::sleep(Duration::from_micros(micros));
    }
    assert!(engine.connections().is_empty(), "the last release closed it");
}

/// ⚠ **A one-connection row never refuses the next stream as `connections_full` while its one connection ends**: the
/// connection's share of the count is given back in the same step, under the same lock, as its thread decides to end
/// (`Conn::end`), so a stream finds it either still to take back or no longer counted. 2,000 holds and releases on a
/// socket route (fxcm's flake was this window: an ended thread still counted).
#[test]
fn a_one_connection_socket_route_never_refuses_the_next_stream_while_it_ends() {
    let fake = Arc::new(Fake::default());
    let engine = engine_on(&fake, MarketDataLimits { max_connections: Some(1), ..row(1) });
    churn(&engine, DataClientBusStream::Top(Symbol::new("A")), 2_000);
}

/// The same on a polled route (fxcm's Offers poll): 2,000 holds and releases, none refused.
#[test]
fn a_one_connection_polled_route_never_refuses_the_next_stream_while_it_ends() {
    let (engine, _knobs, _fake, _clock) = polling(Vec::new());
    churn(&engine, DataClientBusStream::Top(Symbol::new("A")), 2_000);
}

/// **Two venues' engines say one `market-data sockets` line each** (`sockets::sockets_lines` over one read of each):
/// binance's fake at 1 a connection holds two books and a top on three connections, and one book's socket resets (a
/// dial and an end more, its REST seed asked again); deribit's ONE-connection link carries a top and a bar series, each
/// class counting the one connection. In venue order, every class said, one with no stream `0/0`.
#[test]
fn two_venues_engines_say_one_sockets_line_each() {
    let fake = Arc::new(Fake::default());
    let binance = engine_on(&fake, MarketDataLimits { max_connections: Some(8), ..row(1) });
    let heard = Arc::new(Heard::default());
    let (a, b) = (Symbol::new("A"), Symbol::new("B"));
    let _binance: Vec<_> =
        [DataClientBusStream::Book(a), DataClientBusStream::Book(b), DataClientBusStream::Top(a)]
            .into_iter()
            .map(|stream| hold_for(&binance, stream, &heard).expect("held"))
            .collect();
    wait_until("both books seeded and the top dialled", || {
        fake.seeds_of("A") == 1 && fake.seeds_of("B") == 1 && fake.conn_of("A@top").is_some()
    });
    fake.conn_of("A@book").expect("carried").closed.store(true, Ordering::Relaxed);
    wait_until("A redialled and re-seeded", || fake.seeds_of("A") == 2);
    let (knobs, link) = (Arc::new(Knobs::default()), Arc::new(Fake::default()));
    let deribit = one_link(&knobs, row(50), fake_dial(&link));
    let (x, minute) = (Symbol::new("X"), BarInterval::from_word("1m").expect("1m"));
    let _deribit: Vec<_> = [DataClientBusStream::Top(x), DataClientBusStream::Bars(x, minute)]
        .into_iter()
        .map(|stream| hold_for(&deribit, stream, &heard).expect("held"))
        .collect();
    wait_until("the link dialled", || link.conn_of("X@top").is_some());
    assert_eq!(
        sockets::sockets_lines(&[deribit.sockets(), binance.sockets()]),
        [
            "market-data sockets venue=binance book=2/2 top=1/1 trades=0/0 bars+mark=0/0 connections=3 max=8 \
             dials=4 endings=1 seeds=3",
            "market-data sockets venue=deribit book=0/0 top=1/1 trades=0/0 bars+mark=1/1 connections=1 max=none \
             dials=1 endings=0 seeds=0",
        ]
    );
}
