//! Live demo MARKET-DATA smoke — the one thing the offline suites cannot prove: that IG's
//! Lightstreamer server accepts THIS hand-rolled TLCP client. The codec's fixtures
//! (`vike_ig::feed::decode::lightstreamer`'s spec-worked-example test) pin the grammar against the published
//! TLCP 2.1.0 specification, and the normalizers' fixtures pin the field folds — but "the spec says
//! this" and "IG's server agrees" are different claims, and only a live session settles the second.
//!
//!     cargo test -p vike-ig --test ig_smokes -- --ignored --nocapture ig_market_feed_smoke::
//!
//! READ-ONLY — a market-data subscription places no order and touches no account state. Double-
//! gated like every other `*_smoke.rs`: network + a demo ig account's credentials in the credential
//! store, self-skipping (a printed note, then an early `return`) when creds are absent or the demo
//! login fails, so a cred-less rig sees a clean skip and never a red.
//!
//! ⚠ **A quote assertion would be market-hours-dependent, so there isn't one.** FX streams around
//! the clock on weekdays but IG's demo gateway still closes at the weekend, and a test that goes
//! red on a Sunday is a test people learn to ignore. What this asserts instead is the part that is
//! ALWAYS true once the protocol is right: the session comes up and IG answers the subscription.
//! Any quote that does arrive is validated (finite, bid <= offer) and printed.

use crate::common;

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::{SYMBOL, config};
use vike_bridge_core::data_client::bus::client::DataClientBusClient;
use vike_data::{DataClient, DataClientSink};
use vike_ig::feed::DataClientSpecIg;
use vike_marketdata::Symbol;
use vike_marketdata::{Bar, TickQuote};
use vike_model::InstrumentKey;
use vike_model::StreamWord;

/// How long to hold the subscription open waiting for the first frame.
const WINDOW: Duration = Duration::from_secs(25);

/// The account's client on the one market-data engine, at the gatewayhub's `IG_ROW` shape (quotes and candles on the
/// one link, each on its own number, no seed).
fn client(
    c: vike_ig::IgConfig,
    sink: Arc<dyn DataClientSink>,
    wake: impl Fn() + Send + Sync + 'static,
) -> DataClientBusClient<DataClientSpecIg> {
    let row = vike_data::market_data_limits::MarketDataLimits {
        streams_per_connection: [None, Some(16), None, Some(24)],
        max_connections: Some(1),
        seed: vike_data::market_data_limits::MarketDataSeed::Snapshot,
        seed_budget_percent: 0,
        ..vike_bridge_core::data_client::bus::engine::row_for_tests("ig", 16)
    };
    let engine = DataClientSpecIg::new(c).engine(row).expect("the engine serves the ig row");
    DataClientBusClient::new(Arc::new(engine), sink, wake)
}

/// Counting sink: records what the feed emitted, and validates each quote as it lands.
#[derive(Default)]
struct CountingSink {
    quotes: AtomicUsize,
    bars: AtomicUsize,
    statuses: Mutex<Vec<String>>,
    bad: Mutex<Vec<String>>,
    first_quote: Mutex<Option<TickQuote>>,
}

impl DataClientSink for CountingSink {
    fn seed_bars(&self, _k: vike_model::SeriesKey, _bars: Vec<Bar>) {}
    fn close_bar(&self, _k: vike_model::SeriesKey, _b: Bar) {
        self.bars.fetch_add(1, Ordering::Relaxed);
    }
    fn forming_bar(&self, _k: vike_model::SeriesKey, b: Bar) {
        self.bars.fetch_add(1, Ordering::Relaxed);
        if !(b.open.is_finite() && b.high.is_finite() && b.low.is_finite() && b.close.is_finite()) {
            self.bad.lock().unwrap().push(format!("non-finite bar: {b:?}"));
        }
        if b.high < b.low {
            self.bad.lock().unwrap().push(format!("bar high < low: {b:?}"));
        }
    }
    fn mark_tick(&self, _: InstrumentKey, _p: f64, _t: i64) {}
    fn quote(&self, key: InstrumentKey, q: TickQuote) {
        let (venue, symbol) = (key.venue.word(), key.symbol.as_str());
        self.quotes.fetch_add(1, Ordering::Relaxed);
        if venue != "ig" || symbol != SYMBOL {
            self.bad.lock().unwrap().push(format!("misrouted quote: {venue}/{symbol}"));
        }
        if !q.bid.is_finite() || !q.ask.is_finite() || q.bid <= 0.0 || q.ask <= 0.0 {
            self.bad.lock().unwrap().push(format!("implausible quote: {q:?}"));
        } else if q.bid > q.ask {
            self.bad.lock().unwrap().push(format!("crossed quote (bid > offer): {q:?}"));
        }
        self.first_quote.lock().unwrap().get_or_insert(q);
    }
    fn trade(&self, _: InstrumentKey, _t: vike_marketdata::TickTrade) {}
    fn book(&self, _: InstrumentKey, _b: Arc<vike_marketdata::L2Book>) {}
    fn stream_status(
        &self,
        _v: &str,
        _s: &str,
        stream: StreamWord,
        status: vike_model::StreamStatus,
    ) {
        self.statuses.lock().unwrap().push(format!("{stream}: {status:?}"));
    }
}

/// Subscribe to live L1 quotes and prove the TLCP session comes up against the real server.
#[test]
#[ignore = "live demo; needs a demo ig account's credentials — read-only (no order), run manually (see module doc)"]
fn ig_quotes_feed_smoke() {
    let Some(c) = config() else {
        eprintln!("skip: no demo ig account credentials");
        return;
    };
    // A login failure here is a rotated password / gateway outage — a skip, not a red. Proven up
    // front so the feed thread's own failure below can be read as a PROTOCOL failure.
    if vike_ig::IgSession::login(&c).is_err() {
        eprintln!("skip: IG demo login failed (creds present but session not established)");
        return;
    }

    // The lane is asked for the USER name and reads the epic off the kept row (decision 0290).
    common::hold_kept_list();
    let sink = Arc::new(CountingSink::default());
    let woke = Arc::new(AtomicBool::new(false));
    let woke_c = Arc::clone(&woke);
    let mut feeds = client(c, Arc::clone(&sink) as Arc<dyn DataClientSink>, move || {
        woke_c.store(true, Ordering::Relaxed);
    });

    let id = feeds.subscribe_quotes(Symbol::new(SYMBOL)).expect("subscribe_quotes");
    let started = Instant::now();
    while started.elapsed() < WINDOW && sink.quotes.load(Ordering::Relaxed) == 0 {
        std::thread::sleep(Duration::from_millis(200));
    }
    let status = feeds.status();
    let quotes = sink.quotes.load(Ordering::Relaxed);
    println!("status after {:?}: {status:?}", started.elapsed());
    println!("quotes: {quotes}");
    println!("stream_status events: {:?}", sink.statuses.lock().unwrap());
    if let Some(q) = sink.first_quote.lock().unwrap().as_ref() {
        println!("first quote: bid={} offer={} ts={}", q.bid, q.ask, q.timestamp);
    }

    feeds.unsubscribe(id);
    feeds.shutdown();

    let bad = sink.bad.lock().unwrap().clone();
    assert!(bad.is_empty(), "sink validation failures: {bad:?}");

    // The protocol claim, market-hours-independent: the session came up (the engine's `Connected` on its first
    // confirmed frame, never the `Error` of a failed session: a TLCP or auth failure); a `REQERR` of the item is the
    // stream's `Stale`, printed above. The state is read, never the words.
    assert_eq!(
        status.state,
        vike_model::feed_status::DataClientConnectionState::Connected,
        "IG market feed never established a working session — status: {status:?}"
    );
    if quotes > 0 {
        assert!(woke.load(Ordering::Relaxed), "a delivered quote must have woken the UI");
    } else {
        eprintln!(
            "note: session up but no quote inside {WINDOW:?} — expected OUTSIDE market hours \
             (the handshake assertion above is the protocol proof)"
        );
    }
}

/// The candle lane's refusal law is offline-checkable and market-hours-independent: IG's
/// Lightstreamer serves four chart scales, and any other interval must be refused up front rather
/// than opening a socket that can never deliver.
#[test]
#[ignore = "live demo; needs a demo ig account's credentials — read-only, run manually (see module doc)"]
fn ig_bars_refuse_non_streaming_intervals() {
    let Some(c) = config() else {
        eprintln!("skip: no demo ig account credentials");
        return;
    };
    let sink = Arc::new(CountingSink::default());
    let mut feeds = client(c, Arc::clone(&sink) as Arc<dyn DataClientSink>, || {});
    for unsupported in ["15m", "4h", "1d"] {
        let interval =
            vike_marketdata::interval::BarInterval::from_word(unsupported).expect("an interval");
        let err = feeds
            .subscribe_bars(vike_marketdata::Symbol::new(SYMBOL), interval)
            .expect_err("a REST-only resolution must be refused, not silently opened");
        println!("{unsupported} -> {err}");
    }
    // ...and the venue serves no tape or ladder at all — caps-driven refusals, no socket opened.
    assert!(feeds.subscribe_trades(Symbol::new(SYMBOL)).is_err(), "IG has no public trade tape");
    assert!(feeds.subscribe_book(Symbol::new(SYMBOL)).is_err(), "IG streams L1 only, no L2 ladder");
    assert!(
        feeds.subscribe_depth(Symbol::new(SYMBOL)).is_err(),
        "IG streams L1 only, no depth ladder"
    );
    feeds.shutdown();
}
