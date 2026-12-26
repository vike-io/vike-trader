//! The feed broker's contract, over a scripted client. See `crates/vike-datahub/src/feeds/mod.rs`.
use std::assert_matches;
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use vike_data::DataClientBuilder;

use vike_data::delivery::DataClientSinkDelivery;
use vike_data::{DataClient, DataClientError, DataClientSink, DataClientSubscriptionId};
use vike_datahub::feeds::{DataClientBrokerHolder, DataClientBrokerSharing, FeedBroker};
use vike_gatewayhub_client::credentialed_limits;
use vike_marketdata::interval::BarInterval;
use vike_marketdata::test_support::bar_interval;
use vike_marketdata::{Bar, L2Book, Symbol, TickQuote, TickTrade};
use vike_model::InstrumentKey;
use vike_model::Venue;
use vike_model::{SeriesKey, StreamDelay, StreamLabel, StreamStatus, StreamWord};

/// Every call the scripted clients received, in order, across every client the broker built.
type Log = Arc<Mutex<Vec<String>>>;
/// The sink each built client was handed, so a test can emit on the venue side.
type Sinks = Arc<Mutex<Vec<Arc<dyn DataClientSink>>>>;

struct Scripted {
    venue: String,
    sink: Arc<dyn DataClientSink>,
    log: Log,
    next: u64,
    /// How many times each `FLAKY<n>` symbol was asked for (see [`Scripted::start`]).
    asked: std::collections::HashMap<String, u32>,
}

impl Scripted {
    fn start(
        &mut self,
        verb: &str,
        symbol: &str,
    ) -> Result<DataClientSubscriptionId, DataClientError> {
        if symbol == "REFUSED" {
            return Err(DataClientError::Subscribe("scripted refusal".into()));
        }
        // `FLAKY<n>`: the first ask succeeds, the next `n` are refused as a link that is down, the rest succeed.
        if let Some(n) = symbol.strip_prefix("FLAKY").and_then(|n| n.parse::<u32>().ok()) {
            let asked = self.asked.entry(symbol.to_string()).or_default();
            *asked += 1;
            if (2..=n + 1).contains(asked) {
                return Err(DataClientError::NotNow(
                    "scripted: the link is down; the subscription was not started".into(),
                ));
            }
        }
        self.next += 1;
        self.log.lock().unwrap().push(format!("{} {verb} {symbol} -> {}", self.venue, self.next));
        Ok(DataClientSubscriptionId(self.next))
    }
}

impl DataClient for Scripted {
    /// A bar lane, logged as `"<venue> bars:<interval> <symbol> -> <id>"`. Only the strategy lane's
    /// handle ever reaches here: market data's and the recorder's answer `Unsupported` before the client.
    fn subscribe_bars(
        &mut self,
        s: Symbol,
        interval: BarInterval,
    ) -> Result<DataClientSubscriptionId, DataClientError> {
        self.start(&format!("bars:{interval}"), s.as_str())
    }
    fn subscribe_quotes(&mut self, s: Symbol) -> Result<DataClientSubscriptionId, DataClientError> {
        self.start("quotes", s.as_str())
    }
    /// Emits SYNCHRONOUSLY inside the subscribe, the way a fast venue can — which is what
    /// proves the recorder's filter bit was published BEFORE the real call.
    fn subscribe_trades(&mut self, s: Symbol) -> Result<DataClientSubscriptionId, DataClientError> {
        let s = s.as_str();
        let id = self.start("trades", s)?;
        self.sink.stream_status(
            &self.venue,
            s,
            StreamWord::Lane(StreamLabel::Trades),
            StreamStatus::Live { gap_started_timestamp_ms: None },
        );
        Ok(id)
    }
    fn subscribe_book(&mut self, s: Symbol) -> Result<DataClientSubscriptionId, DataClientError> {
        self.start("book", s.as_str())
    }
    fn subscribe_depth(&mut self, s: Symbol) -> Result<DataClientSubscriptionId, DataClientError> {
        self.start("depth", s.as_str())
    }
    fn unsubscribe(&mut self, id: DataClientSubscriptionId) {
        self.log.lock().unwrap().push(format!("{} unsubscribe {}", self.venue, id.0));
    }
    fn begin_shutdown(&mut self) {
        self.log.lock().unwrap().push(format!("{} begin_shutdown", self.venue));
    }
    /// Logged as `"<venue> set_delivery <symbol> <lane> <class>"`. `NOCLASS` declines the way a
    /// client with no class to change would; `CLASSFAIL` fails the way a lost link would.
    fn set_delivery(
        &mut self,
        symbol: &str,
        lane: StreamLabel,
        class: DataClientSinkDelivery,
    ) -> Result<(), DataClientError> {
        match symbol {
            "NOCLASS" => return Err(DataClientError::Unsupported("scripted: no class")),
            "CLASSFAIL" => return Err(DataClientError::Subscribe("scripted class failure".into())),
            _ => {}
        }
        self.log.lock().unwrap().push(format!(
            "{} set_delivery {symbol} {} {class:?}",
            self.venue,
            lane.word()
        ));
        Ok(())
    }
    /// A subscription is dead once a test writes `"dead <venue> <id>"` into the shared log.
    fn is_dead(&self, id: DataClientSubscriptionId) -> bool {
        let want = format!("dead {} {}", self.venue, id.0);
        self.log.lock().unwrap().contains(&want)
    }
    fn shutdown(&mut self) {
        self.log.lock().unwrap().push(format!("{} shutdown", self.venue));
    }
}

/// A bar series' `"venue symbol"`, as [`Seen`] logs it.
fn words(k: SeriesKey) -> String {
    format!("{} {}", k.instrument.venue.word(), k.instrument.symbol.as_str())
}

/// The series of `venue`'s `symbol` at `interval`, as a venue client hands it.
fn series(venue: &str, symbol: &str, interval: &str) -> SeriesKey {
    SeriesKey::from_words(venue, symbol, interval).expect("a series")
}

/// Counts what reached one holder's sink: `"verb venue symbol"` per call.
#[derive(Default)]
struct Seen(Mutex<Vec<String>>);
impl Seen {
    fn got(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }
    fn push(&self, s: String) {
        self.0.lock().unwrap().push(s);
    }
}
impl DataClientSink for Seen {
    fn seed_bars(&self, k: SeriesKey, _: Vec<Bar>) {
        self.push(format!("seed_bars {}", words(k)))
    }
    fn close_bar(&self, k: SeriesKey, _: Bar) {
        self.push(format!("close_bar {}", words(k)))
    }
    fn forming_bar(&self, k: SeriesKey, _: Bar) {
        self.push(format!("forming_bar {}", words(k)))
    }
    fn mark_tick(&self, key: InstrumentKey, _: f64, _: i64) {
        let (v, s) = (key.venue.word(), key.symbol.as_str());
        self.push(format!("mark_tick {v} {s}"))
    }
    fn quote(&self, key: InstrumentKey, _: TickQuote) {
        let (v, s) = (key.venue.word(), key.symbol.as_str());
        self.push(format!("quote {v} {s}"))
    }
    fn trade(&self, key: InstrumentKey, _: TickTrade) {
        let (v, s) = (key.venue.word(), key.symbol.as_str());
        self.push(format!("trade {v} {s}"))
    }
    fn book(&self, key: InstrumentKey, _: Arc<L2Book>) {
        let (v, s) = (key.venue.word(), key.symbol.as_str());
        self.push(format!("book {v} {s}"))
    }
    fn l2_snapshot(
        &self,
        v: &str,
        s: &str,
        _: f64,
        _: Vec<vike_marketdata::L2BookLevel>,
        _: Vec<vike_marketdata::L2BookLevel>,
        _: i64,
    ) {
        self.push(format!("l2_snapshot {v} {s}"))
    }
    fn stream_status(&self, v: &str, s: &str, stream: StreamWord, _: StreamStatus) {
        self.push(format!("status:{stream} {v} {s}"))
    }
    fn data_delay(&self, v: &str, s: &str, stream: StreamWord, _: StreamDelay) {
        self.push(format!("delay:{stream} {v} {s}"))
    }
}

fn quote() -> TickQuote {
    vike_marketdata::test_support::quote(1, 1.0, 2.0)
}
fn trade() -> TickTrade {
    vike_marketdata::test_support::trade(1, 1.0, 1.0, false)
}

/// A broker over scripted clients. `polymarket` is PerHolder, every other venue Shared — the
/// production policy (D4).
fn broker() -> (Arc<FeedBroker>, Log, Sinks, Arc<Seen>, Arc<Seen>) {
    let (b, log, sinks) = bare_broker();
    let market_data = Arc::new(Seen::default());
    let rec = Arc::new(Seen::default());
    b.attach_sink(
        DataClientBrokerHolder::MarketData,
        Arc::clone(&market_data) as Arc<dyn DataClientSink>,
    );
    b.attach_sink(DataClientBrokerHolder::Rec, Arc::clone(&rec) as Arc<dyn DataClientSink>);
    (b, log, sinks, market_data, rec)
}

/// The same broker with NO holder's sink attached yet (a holder attaches once: a test that wants its own
/// sinks starts here).
fn bare_broker() -> (Arc<FeedBroker>, Log, Sinks) {
    bare_broker_on(|venue| {
        if venue == "polymarket" {
            DataClientBrokerSharing::PerHolder
        } else {
            DataClientBrokerSharing::Shared
        }
    })
}

/// [`bare_broker`] over the sharing table `sharing` (a test of a real row passes the real table).
fn bare_broker_on(sharing: fn(&str) -> DataClientBrokerSharing) -> (Arc<FeedBroker>, Log, Sinks) {
    let log: Log = Arc::default();
    let sinks: Sinks = Arc::default();
    let (l, s) = (Arc::clone(&log), Arc::clone(&sinks));
    // The return type is spelled: `Box::new` is generic, so a closure passed through it gets no
    // expected signature and would infer `Box<Scripted>`, which does not coerce to the builder.
    let builder: DataClientBuilder = Box::new(
        move |venue: &str,
              sink: Arc<dyn DataClientSink>|
              -> Result<Box<dyn DataClient + Send>, String> {
            s.lock().unwrap().push(Arc::clone(&sink));
            Ok(Box::new(Scripted {
                venue: venue.into(),
                sink,
                log: Arc::clone(&l),
                next: 0,
                asked: Default::default(),
            }))
        },
    );
    (FeedBroker::new(builder, sharing), log, sinks)
}

fn count(log: &Log, needle: &str) -> usize {
    log.lock().unwrap().iter().filter(|l| l.contains(needle)).count()
}

#[test]
fn two_holders_of_one_key_share_one_real_subscription() {
    let (b, log, ..) = broker();
    let (mut market_data, mut rec) = (
        b.handle(DataClientBrokerHolder::MarketData, "binance"),
        b.handle(DataClientBrokerHolder::Rec, "binance"),
    );
    let a = market_data.subscribe_depth(Symbol::new("BTCUSDT.P")).unwrap();
    let c = rec.subscribe_depth(Symbol::new("BTCUSDT.P")).unwrap();
    assert_ne!(a, c, "each holder gets its own id");
    assert_eq!(count(&log, "depth BTCUSDT.P"), 1, "ONE real subscribe");
    market_data.unsubscribe(a);
    assert_eq!(count(&log, "unsubscribe"), 0, "the recorder still holds it");
    rec.unsubscribe(c);
    assert_eq!(count(&log, "unsubscribe"), 1, "the last release is the real unsubscribe");
    assert_eq!(b.real_subscriptions(), 0);
}

#[test]
fn one_holder_twice_is_one_real_subscription_and_one_row() {
    let (b, log, sinks, _market_data, rec) = broker();
    let (mut r1, mut r2) = (
        b.handle(DataClientBrokerHolder::Rec, "binance"),
        b.handle(DataClientBrokerHolder::Rec, "binance"),
    );
    let a = r1.subscribe_depth(Symbol::new("BTCUSDT.P")).unwrap();
    let _c = r2.subscribe_depth(Symbol::new("BTCUSDT.P")).unwrap();
    assert_eq!(count(&log, "depth BTCUSDT.P"), 1);
    sinks.lock().unwrap()[0].l2_snapshot("binance", "BTCUSDT.P", 0.1, vec![], vec![], 1);
    assert_eq!(
        rec.got().iter().filter(|g| g.starts_with("l2_snapshot")).count(),
        1,
        "written ONCE"
    );
    r1.unsubscribe(a);
    assert_eq!(count(&log, "unsubscribe"), 0, "the second profile entry still holds it");
}

#[test]
fn the_recorder_never_sees_a_key_only_market_data_holds() {
    let (b, _log, sinks, market_data, rec) = broker();
    let mut m = b.handle(DataClientBrokerHolder::MarketData, "binance");
    m.subscribe_depth(Symbol::new("ETHUSDT.P")).unwrap();
    let sink = Arc::clone(&sinks.lock().unwrap()[0]);
    sink.l2_snapshot("binance", "ETHUSDT.P", 0.1, vec![], vec![], 1);
    sink.trade(InstrumentKey::new(Venue::Binance, "ETHUSDT.P"), trade());
    assert!(
        market_data.got().iter().any(|g| g == "l2_snapshot binance ETHUSDT.P"),
        "market data always sees it"
    );
    assert!(rec.got().is_empty(), "no recorder row for a key the recorder never asked for");
}

#[test]
fn the_filter_bit_is_published_before_the_real_subscribe() {
    let (b, _log, _sinks, _market_data, rec) = broker();
    let mut r = b.handle(DataClientBrokerHolder::Rec, "binance");
    r.subscribe_trades(Symbol::new("BTCUSDT.P")).unwrap();
    assert!(
        rec.got().iter().any(|g| g == "status:trades binance BTCUSDT.P"),
        "the event emitted INSIDE the subscribe reached the recorder: {:?}",
        rec.got()
    );
}

/// **Every `StreamLabel` is routed by the recorder lane it names — to a recorder that HOLDS that
/// lane, and to nobody else.** The broker keeps one filter bit per lane and decides a disclosure's
/// bit from the feed's `stream` word, so a word it fails to recognise silently drops that lane's gap
/// and stale disclosures at the recorder (the forty-day `depth` blind spot's shape). This walks the
/// whole shared vocabulary instead of spelling the words: `vike_datahub::test_support::subscribe_lane`
/// is an exhaustive `match` (a new label fails to compile there until the broker's routing is decided
/// for it), the emitted words come from `StreamLabel::word`, and a bar interval is routed to market data only.
#[test]
fn a_status_reaches_the_recorder_only_for_the_lane_it_names() {
    use vike_datahub::test_support::subscribe_lane;
    fn statuses(seen: &Seen) -> BTreeSet<String> {
        seen.got().into_iter().filter(|g| g.starts_with("status:")).collect()
    }

    for held in StreamLabel::ALL {
        let (b, _log, sinks, market_data, rec) = broker();
        let mut r = b.handle(DataClientBrokerHolder::Rec, "binance");
        subscribe_lane(&mut r, held, "S").unwrap();
        let sink = Arc::clone(&sinks.lock().unwrap()[0]);
        let live = StreamStatus::Live { gap_started_timestamp_ms: None };
        for emitted in StreamLabel::ALL {
            sink.stream_status("binance", "S", StreamWord::Lane(emitted), live);
        }
        sink.stream_status(
            "binance",
            "S",
            StreamWord::from_word("1m").expect("a stream word"),
            live,
        );

        let only_held: BTreeSet<String> =
            [format!("status:{} binance S", held.word())].into_iter().collect();
        assert_eq!(statuses(&rec), only_held, "a recorder holding {held:?}");
        let market_data_got = statuses(&market_data);
        for emitted in StreamLabel::ALL {
            assert!(
                market_data_got.contains(&format!("status:{} binance S", emitted.word())),
                "market data hears every label, {emitted:?} included: {market_data_got:?}"
            );
        }
    }
}

#[test]
fn a_quote_reaches_the_recorder_under_a_held_book_and_not_otherwise() {
    let (b, _log, sinks, _market_data, rec) = broker();
    let mut r = b.handle(DataClientBrokerHolder::Rec, "deribit");
    r.subscribe_book(Symbol::new("BTC-PERPETUAL")).unwrap();
    let sink = Arc::clone(&sinks.lock().unwrap()[0]);
    sink.quote(InstrumentKey::new(Venue::Deribit, "BTC-PERPETUAL"), quote());
    sink.quote(InstrumentKey::new(Venue::Deribit, "ETH-PERPETUAL"), quote());
    assert_eq!(rec.got(), vec!["quote deribit BTC-PERPETUAL".to_string()]);
}

#[test]
fn bar_and_mark_verbs_never_reach_the_recorder() {
    let (b, _log, sinks, market_data, rec) = broker();
    let mut r = b.handle(DataClientBrokerHolder::Rec, "binance");
    r.subscribe_trades(Symbol::new("BTCUSDT.P")).unwrap();
    let sink = Arc::clone(&sinks.lock().unwrap()[0]);
    sink.mark_tick(InstrumentKey::new(Venue::Binance, "BTCUSDT.P"), 1.0, 1);
    assert!(!rec.got().iter().any(|g| g.starts_with("mark_tick")));
    assert!(
        market_data.got().iter().any(|g| g.starts_with("mark_tick")),
        "market data gets every verb"
    );
}

#[test]
fn begin_shutdown_raises_nothing_while_the_other_holder_holds_a_live_key() {
    let (b, log, ..) = broker();
    let (mut market_data, mut rec) = (
        b.handle(DataClientBrokerHolder::MarketData, "binance"),
        b.handle(DataClientBrokerHolder::Rec, "binance"),
    );
    market_data.subscribe_depth(Symbol::new("BTCUSDT.P")).unwrap();
    rec.subscribe_trades(Symbol::new("ETHUSDT.P")).unwrap();
    market_data.begin_shutdown();
    assert_eq!(count(&log, "begin_shutdown"), 0, "raise_stops would kill the recorder's key");
    market_data.shutdown();
    assert_eq!(count(&log, "unsubscribe"), 1, "market data's own key only");
}

#[test]
fn begin_shutdown_raises_the_real_flags_for_a_sole_holder() {
    let (b, log, ..) = broker();
    let mut market_data = b.handle(DataClientBrokerHolder::MarketData, "binance");
    market_data.subscribe_depth(Symbol::new("BTCUSDT.P")).unwrap();
    market_data.begin_shutdown();
    assert_eq!(
        count(&log, "begin_shutdown"),
        1,
        "the two-phase wind-down is kept where it is safe"
    );
}

#[test]
fn an_acquire_during_a_drain_is_a_transient_refusal_that_clears() {
    let (b, _log, ..) = broker();
    let (mut market_data, mut rec) = (
        b.handle(DataClientBrokerHolder::MarketData, "binance"),
        b.handle(DataClientBrokerHolder::Rec, "binance"),
    );
    market_data.subscribe_depth(Symbol::new("BTCUSDT.P")).unwrap();
    market_data.begin_shutdown();
    match rec.subscribe_depth(Symbol::new("BTCUSDT.P")) {
        Err(DataClientError::Subscribe(msg)) => assert!(msg.text().contains("draining"), "{msg}"),
        other => panic!("expected a TRANSIENT refusal, got {other:?}"),
    }
    market_data.shutdown();
    assert!(
        rec.subscribe_depth(Symbol::new("BTCUSDT.P")).is_ok(),
        "the drain ends with market data's last release"
    );
}

#[test]
fn a_failed_real_subscribe_leaves_no_phantom_hold() {
    let (b, _log, sinks, _market_data, rec) = broker();
    let mut r = b.handle(DataClientBrokerHolder::Rec, "binance");
    assert!(r.subscribe_trades(Symbol::new("REFUSED")).is_err());
    assert_eq!(b.real_subscriptions(), 0);
    sinks.lock().unwrap()[0].trade(InstrumentKey::new(Venue::Binance, "REFUSED"), trade());
    assert!(rec.got().is_empty(), "the filter bit was withdrawn with the failure");
}

#[test]
fn a_per_holder_venue_builds_one_client_per_holder_with_that_holders_sink() {
    let (b, log, sinks, market_data, rec) = broker();
    let (mut m, mut r) = (
        b.handle(DataClientBrokerHolder::MarketData, "polymarket"),
        b.handle(DataClientBrokerHolder::Rec, "polymarket"),
    );
    m.subscribe_book(Symbol::new("TOK")).unwrap();
    r.subscribe_book(Symbol::new("TOK")).unwrap();
    assert_eq!(
        count(&log, "book TOK"),
        2,
        "polymarket shards resubscribe co-tenants — never shared"
    );
    assert_eq!(sinks.lock().unwrap().len(), 2);
    sinks.lock().unwrap()[1].trade(InstrumentKey::new(Venue::Polymarket, "TOK"), trade());
    assert_eq!(
        rec.got().len() + market_data.got().len(),
        1,
        "each per-holder client feeds ONE sink"
    );
}

#[test]
fn begin_shutdown_all_raises_every_client_before_anything_joins() {
    let (b, log, ..) = broker();
    let (mut market_data, mut rec) = (
        b.handle(DataClientBrokerHolder::MarketData, "binance"),
        b.handle(DataClientBrokerHolder::Rec, "polymarket"),
    );
    market_data.subscribe_depth(Symbol::new("BTCUSDT.P")).unwrap();
    rec.subscribe_book(Symbol::new("TOK")).unwrap();
    b.begin_shutdown_all();
    assert_eq!(count(&log, "begin_shutdown"), 2);
    assert_eq!(count(&log, "unsubscribe"), 0, "phase one joins nothing");
}

/// The PROCESS teardown (Task 7 calls `begin_shutdown_all` before the recorder's `stop_all`):
/// every flag is raised before anything joins, and a key market data still holds is not released for real.
#[test]
fn process_teardown_raises_every_flag_before_the_recorder_releases_anything() {
    let (b, log, ..) = broker();
    let (mut market_data, mut rec) = (
        b.handle(DataClientBrokerHolder::MarketData, "binance"),
        b.handle(DataClientBrokerHolder::Rec, "binance"),
    );
    market_data.subscribe_depth(Symbol::new("BTCUSDT.P")).unwrap();
    rec.subscribe_depth(Symbol::new("BTCUSDT.P")).unwrap();
    rec.subscribe_trades(Symbol::new("ETHUSDT.P")).unwrap();
    b.begin_shutdown_all();
    rec.shutdown();
    let lines = log.lock().unwrap().clone();
    let raise = lines.iter().position(|l| l.contains("begin_shutdown")).expect("raised");
    let first_unsubscribe =
        lines.iter().position(|l| l.contains("unsubscribe")).expect("a sole key released");
    assert!(raise < first_unsubscribe, "phase one before any join: {lines:?}");
    assert_eq!(
        count(&log, "unsubscribe"),
        1,
        "BTCUSDT.P is still market data's; only ETHUSDT.P is released for real"
    );
}

#[test]
fn bars_are_not_brokered() {
    let (b, ..) = broker();
    let mut r = b.handle(DataClientBrokerHolder::Rec, "binance");
    assert_matches!(
        r.subscribe_bars(Symbol::new("BTCUSDT"), bar_interval("1m")),
        Err(DataClientError::Unsupported(_))
    );
}

/// M3 — the filter's cost on a feed thread, measured rather than assumed. Ignored: run once in a
/// lane with `-- --ignored --nocapture` and paste the figure into the plan's `## Measured`.
#[test]
#[ignore]
fn m3_filter_cost_per_event() {
    let (b, _log, sinks, _market_data, _rec) = broker();
    let mut r = b.handle(DataClientBrokerHolder::Rec, "binance");
    for i in 0..64 {
        r.subscribe_trades(Symbol::new(&format!("S{i}"))).unwrap();
    }
    let sink = Arc::clone(&sinks.lock().unwrap()[0]);
    let n = 200_000u32;
    let t = std::time::Instant::now();
    for _ in 0..n {
        sink.stream_status(
            "binance",
            "S7",
            StreamWord::Lane(StreamLabel::Trades),
            StreamStatus::Live { gap_started_timestamp_ms: None },
        );
    }
    println!(
        "routing: {} ns/event (incl. the Seen sink's push)",
        t.elapsed().as_nanos() / n as u128
    );
}

// ---- rule 4: a key's delivery class is the strongest need of its holders ----

fn lines(log: &Log) -> Vec<String> {
    log.lock().unwrap().clone()
}

/// **The recorder joins a depth key the hub already holds: no second subscribe, and the class on the
/// EXISTING subscription is strengthened.** This is the case a per-subscribe parameter cannot reach
/// (the broker sends no `subscribe_*` on a join), and the one the tube's conflation would turn into a
/// thinner `kind=depth` tape with no marker.
#[test]
fn a_recorder_joining_a_depth_key_the_hub_holds_strengthens_it_without_a_second_subscribe() {
    let (b, log, ..) = broker();
    let (mut market_data, mut rec) = (
        b.handle(DataClientBrokerHolder::MarketData, "binance"),
        b.handle(DataClientBrokerHolder::Rec, "binance"),
    );
    market_data.subscribe_depth(Symbol::new("BTCUSDT.P")).unwrap();
    assert_eq!(count(&log, "set_delivery"), 0, "the hub alone runs at the lane's default");
    rec.subscribe_depth(Symbol::new("BTCUSDT.P")).unwrap();
    assert_eq!(count(&log, "depth BTCUSDT.P ->"), 1, "ONE real subscribe");
    assert_eq!(
        count(&log, "binance set_delivery BTCUSDT.P depth Lossless"),
        1,
        "strengthened once: {:?}",
        lines(&log)
    );
    assert_eq!(count(&log, "set_delivery"), 1);
    // A second recorder entry on the same key changes nothing further.
    let mut rec2 = b.handle(DataClientBrokerHolder::Rec, "binance");
    rec2.subscribe_depth(Symbol::new("BTCUSDT.P")).unwrap();
    assert_eq!(count(&log, "set_delivery"), 1, "already lossless");
}

/// **The recorder leaves a key the hub still holds: the class relaxes; the hub leaving a key the
/// recorder holds does not.**
#[test]
fn a_recorder_leaving_relaxes_the_delivery_and_the_hub_leaving_does_not() {
    let (b, log, ..) = broker();
    let (mut market_data, mut rec) = (
        b.handle(DataClientBrokerHolder::MarketData, "binance"),
        b.handle(DataClientBrokerHolder::Rec, "binance"),
    );
    let m = market_data.subscribe_depth(Symbol::new("BTCUSDT.P")).unwrap();
    let r = rec.subscribe_depth(Symbol::new("BTCUSDT.P")).unwrap();
    rec.unsubscribe(r);
    assert_eq!(
        count(&log, "binance set_delivery BTCUSDT.P depth Conflatable"),
        1,
        "{:?}",
        lines(&log)
    );
    assert_eq!(count(&log, "unsubscribe"), 0, "the hub still holds the real subscription");

    // The other way round: the hub leaves, the recorder stays: lossless stays, no call.
    let r = rec.subscribe_depth(Symbol::new("BTCUSDT.P")).unwrap();
    let before = count(&log, "set_delivery");
    market_data.unsubscribe(m);
    assert_eq!(count(&log, "set_delivery"), before, "the recorder's need is unchanged");
    // The last release is the real unsubscribe and calls nothing else.
    rec.unsubscribe(r);
    assert_eq!(count(&log, "unsubscribe"), 1);
    assert_eq!(count(&log, "set_delivery"), before);
}

/// A recorder that opens the key FIRST carries its class before the subscribe, so the very first
/// frames are already lossless; the hub joining afterwards changes nothing.
#[test]
fn a_recorder_first_key_is_lossless_from_the_subscribe() {
    let (b, log, ..) = broker();
    let (mut market_data, mut rec) = (
        b.handle(DataClientBrokerHolder::MarketData, "binance"),
        b.handle(DataClientBrokerHolder::Rec, "binance"),
    );
    rec.subscribe_depth(Symbol::new("BTCUSDT.P")).unwrap();
    let l = lines(&log);
    let at = |needle: &str| l.iter().position(|x| x.contains(needle)).unwrap();
    assert!(
        at("set_delivery BTCUSDT.P depth Lossless") < at("depth BTCUSDT.P ->"),
        "the class precedes the real subscribe: {l:?}"
    );
    market_data.subscribe_depth(Symbol::new("BTCUSDT.P")).unwrap();
    assert_eq!(count(&log, "set_delivery"), 1, "the hub needs less than the key already runs at");
}

/// Only the depth lane has a class to change: every other lane is lossless for both holders, so the
/// client is never called for them (the broker's hot path adds nothing there).
#[test]
fn lanes_that_are_lossless_for_everyone_never_see_a_class_call() {
    let (b, log, ..) = broker();
    let mut rec = b.handle(DataClientBrokerHolder::Rec, "binance");
    rec.subscribe_quotes(Symbol::new("S")).unwrap();
    rec.subscribe_trades(Symbol::new("S")).unwrap();
    rec.subscribe_book(Symbol::new("S")).unwrap();
    let mut market_data = b.handle(DataClientBrokerHolder::MarketData, "binance");
    market_data.subscribe_trades(Symbol::new("S")).unwrap();
    assert_eq!(count(&log, "set_delivery"), 0, "{:?}", lines(&log));
}

/// A `PerHolder` venue's client is the holder's own: the recorder's client is told lossless at its
/// subscribe, the hub's is never touched.
#[test]
fn a_per_holder_client_takes_its_own_holders_class() {
    let (b, log, ..) = broker();
    let (mut market_data, mut rec) = (
        b.handle(DataClientBrokerHolder::MarketData, "polymarket"),
        b.handle(DataClientBrokerHolder::Rec, "polymarket"),
    );
    market_data.subscribe_depth(Symbol::new("TOK")).unwrap();
    rec.subscribe_depth(Symbol::new("TOK")).unwrap();
    assert_eq!(count(&log, "depth TOK ->"), 2, "one client per holder");
    assert_eq!(count(&log, "polymarket set_delivery TOK depth Lossless"), 1);
    assert_eq!(count(&log, "set_delivery"), 1, "the hub's client runs at its default");
}

/// A client that DECLINES a class (`Unsupported`) does not fail the join: the key keeps running as it
/// always did, and the recorder holds it. A client that FAILS the change (a lost link) is a transient
/// refusal that leaves no phantom hold and no recorder filter bit.
#[test]
fn a_declined_class_keeps_the_join_and_a_failed_one_refuses_it_cleanly() {
    let (b, _log, sinks, _market_data, rec) = broker();
    let (mut market_data, mut r) = (
        b.handle(DataClientBrokerHolder::MarketData, "binance"),
        b.handle(DataClientBrokerHolder::Rec, "binance"),
    );
    market_data.subscribe_depth(Symbol::new("NOCLASS")).unwrap();
    assert!(r.subscribe_depth(Symbol::new("NOCLASS")).is_ok(), "declined: the join stands");

    market_data.subscribe_depth(Symbol::new("CLASSFAIL")).unwrap();
    assert!(r.subscribe_depth(Symbol::new("CLASSFAIL")).is_err(), "failed: the join is refused");
    sinks.lock().unwrap()[0].l2_snapshot("binance", "CLASSFAIL", 0.1, vec![], vec![], 1);
    assert!(
        !rec.got().iter().any(|g| g == "l2_snapshot binance CLASSFAIL"),
        "the filter bit was withdrawn with the refusal: {:?}",
        rec.got()
    );
}

// ---- rule 5: a dead subscription is replaced ----

/// **A client that reports a held subscription dead is dropped and asked for afresh; one that does
/// not is left alone.** Without the question `slot.real` stays set for ever and nothing re-asks.
#[test]
fn a_dead_subscription_is_unsubscribed_and_resubscribed_once_and_a_live_one_is_untouched() {
    let (b, log, ..) = broker();
    let (mut market_data, mut rec) = (
        b.handle(DataClientBrokerHolder::MarketData, "binance"),
        b.handle(DataClientBrokerHolder::Rec, "binance"),
    );
    market_data.subscribe_trades(Symbol::new("BTCUSDT.P")).unwrap(); // real id 1
    rec.subscribe_trades(Symbol::new("BTCUSDT.P")).unwrap();
    assert_eq!(count(&log, "trades BTCUSDT.P ->"), 1, "alive: shared, not re-asked");
    assert_eq!(count(&log, "unsubscribe"), 0);

    log.lock().unwrap().push("dead binance 1".to_string());
    let mut rec2 = b.handle(DataClientBrokerHolder::Rec, "binance");
    rec2.subscribe_trades(Symbol::new("BTCUSDT.P")).unwrap();
    assert_eq!(
        count(&log, "binance unsubscribe 1"),
        1,
        "the dead id is released: {:?}",
        lines(&log)
    );
    assert_eq!(count(&log, "trades BTCUSDT.P ->"), 2, "and asked for afresh, once");
    assert_eq!(b.real_subscriptions(), 1);

    // The new id (2) is alive: the next join is untouched.
    let mut rec3 = b.handle(DataClientBrokerHolder::Rec, "binance");
    rec3.subscribe_trades(Symbol::new("BTCUSDT.P")).unwrap();
    assert_eq!(count(&log, "trades BTCUSDT.P ->"), 2);
    assert_eq!(count(&log, "unsubscribe"), 1);
}

/// The replacement re-sends the class: a dead DEPTH subscription the recorder holds comes back
/// lossless, after the drop and before its subscribe. And the holders' ids survive: releasing them
/// all ends the REPLACEMENT subscription, once.
#[test]
fn a_replaced_depth_subscription_comes_back_at_the_holders_class() {
    let (b, log, ..) = broker();
    let (mut market_data, mut rec) = (
        b.handle(DataClientBrokerHolder::MarketData, "binance"),
        b.handle(DataClientBrokerHolder::Rec, "binance"),
    );
    let m = market_data.subscribe_depth(Symbol::new("BTCUSDT.P")).unwrap(); // real id 1
    let r = rec.subscribe_depth(Symbol::new("BTCUSDT.P")).unwrap(); // joins: Lossless
    log.lock().unwrap().push("dead binance 1".to_string());
    let mut md2 = b.handle(DataClientBrokerHolder::MarketData, "binance");
    let m2 = md2.subscribe_depth(Symbol::new("BTCUSDT.P")).unwrap();
    assert_eq!(count(&log, "depth BTCUSDT.P ->"), 2);
    let l = lines(&log);
    let at = |needle: &str| l.iter().rposition(|x| x.contains(needle)).unwrap();
    let (dropped, class, subscribed) = (
        at("binance unsubscribe 1"),
        at("set_delivery BTCUSDT.P depth Lossless"),
        at("depth BTCUSDT.P -> 2"),
    );
    assert!(
        dropped < class && class < subscribed,
        "the class is re-sent after the drop and before the new subscribe: {l:?}"
    );
    market_data.unsubscribe(m);
    rec.unsubscribe(r);
    md2.unsubscribe(m2);
    assert_eq!(
        count(&log, "binance unsubscribe 2"),
        1,
        "the replacement ends with the last release"
    );
    assert_eq!(b.real_subscriptions(), 0);
}

/// A `PerHolder` venue: one holder's client dying replaces ITS subscription and not the other's.
#[test]
fn a_dead_per_holder_client_is_replaced_without_touching_the_other_holders() {
    let (b, log, ..) = broker();
    let (mut market_data, mut rec) = (
        b.handle(DataClientBrokerHolder::MarketData, "polymarket"),
        b.handle(DataClientBrokerHolder::Rec, "polymarket"),
    );
    market_data.subscribe_book(Symbol::new("TOK")).unwrap(); // market data's client: id 1
    rec.subscribe_book(Symbol::new("TOK")).unwrap(); // rec's client: id 1
    log.lock().unwrap().push("dead polymarket 1".to_string()); // both clients name their id 1
    let mut rec2 = b.handle(DataClientBrokerHolder::Rec, "polymarket");
    rec2.subscribe_book(Symbol::new("TOK")).unwrap();
    assert_eq!(count(&log, "polymarket unsubscribe 1"), 1, "only the recorder's client was asked");
    assert_eq!(count(&log, "book TOK ->"), 3, "market data once, the recorder's twice");
}

// ---- The strategy lane: the broker's third holder (wave 2, W5) ------------------------------------------
//
// Rules 1 to 3 above pass UNCHANGED. What follows are the rules the third holder adds: its keys are its
// own, it is the one holder that may subscribe a bar lane, it reaches only the keys and lanes it holds,
// it is called FIRST, its depth floor is a class need while the hold stands, and a strategy-only release
// leaves market data and the recorder exactly as they were.

/// The broker above with the strategy lane's sink attached as `DataClientBrokerHolder::Strategy`.
fn with_strategy() -> (Arc<FeedBroker>, Log, Sinks, Arc<Seen>, Arc<Seen>, Arc<Seen>) {
    let (b, log, sinks, market_data, rec) = broker();
    let strat = Arc::new(Seen::default());
    b.attach_sink(DataClientBrokerHolder::Strategy, Arc::clone(&strat) as Arc<dyn DataClientSink>);
    (b, log, sinks, market_data, rec, strat)
}

fn bar(ts: i64) -> Bar {
    vike_marketdata::test_support::distinct_ohlc_bar(ts, 3.0)
}

/// **MarketData, the recorder and the strategy lane share ONE real subscription**, and a strategy-only release
/// leaves the others' key exactly as it was: no unsubscribe, no class change, no begin_shutdown.
#[test]
fn a_strategy_only_release_leaves_the_key_market_data_and_the_recorder_hold_untouched() {
    let (b, log, _sinks, ..) = with_strategy();
    let (mut market_data, mut rec, mut strat) = (
        b.handle(DataClientBrokerHolder::MarketData, "binance"),
        b.handle(DataClientBrokerHolder::Rec, "binance"),
        b.handle(DataClientBrokerHolder::Strategy, "binance"),
    );
    market_data.subscribe_trades(Symbol::new("BTCUSDT.P")).unwrap();
    rec.subscribe_trades(Symbol::new("BTCUSDT.P")).unwrap();
    let s = strat.subscribe_trades(Symbol::new("BTCUSDT.P")).unwrap();
    assert_eq!(count(&log, "trades BTCUSDT.P"), 1, "ONE real subscription for three holders");
    let before = log.lock().unwrap().clone();
    strat.unsubscribe(s);
    assert_eq!(*log.lock().unwrap(), before, "the strategy's release touched the client at all");
    assert_eq!(b.real_subscriptions(), 1, "market data and the recorder still hold it");
    // ...and the strategy lane alone holding a key is released for real when it lets go.
    let t = strat.subscribe_trades(Symbol::new("ETHUSDT.P")).unwrap();
    assert_eq!(b.real_subscriptions(), 2);
    strat.unsubscribe(t);
    assert_eq!(count(&log, "unsubscribe"), 1, "the strategy's own key is the real unsubscribe");
    assert_eq!(b.real_subscriptions(), 1);
}

/// **A bar lane is the strategy lane's alone.** market data's and the recorder's handles still answer
/// `Unsupported` without asking the client, the strategy's reaches it, the bar verbs of a held interval
/// reach the strategy lane and no other interval does, the kline lane's per-symbol ticks reach it, and
/// the recorder hears none of them.
#[test]
fn only_the_strategy_lane_holds_bars_and_its_frames_follow_the_interval() {
    let (b, log, sinks, market_data, rec, strat) = with_strategy();
    for holder in [DataClientBrokerHolder::MarketData, DataClientBrokerHolder::Rec] {
        let mut h = b.handle(holder, "binance");
        assert_matches!(
            h.subscribe_bars(Symbol::new("BTCUSDT.P"), bar_interval("1m")),
            Err(DataClientError::Unsupported(_))
        );
    }
    assert_eq!(count(&log, "bars:"), 0, "the client was never asked on their behalf");

    let mut s = b.handle(DataClientBrokerHolder::Strategy, "binance");
    s.subscribe_bars(Symbol::new("BTCUSDT.P"), bar_interval("1m")).unwrap();
    assert_eq!(count(&log, "binance bars:1m BTCUSDT.P"), 1);
    let sink = Arc::clone(&sinks.lock().unwrap()[0]);
    sink.seed_bars(series("binance", "BTCUSDT.P", "1m"), vec![bar(1)]);
    sink.close_bar(series("binance", "BTCUSDT.P", "1m"), bar(2));
    sink.forming_bar(series("binance", "BTCUSDT.P", "1m"), bar(3));
    sink.forming_bar(series("binance", "BTCUSDT.P", "5m"), bar(3)); // an interval nobody here holds
    sink.mark_tick(InstrumentKey::new(Venue::Binance, "BTCUSDT.P"), 1.0, 1);
    sink.mark_tick(InstrumentKey::new(Venue::Binance, "OTHER"), 1.0, 1); // a symbol nobody here holds
    sink.stream_status(
        "binance",
        "BTCUSDT.P",
        StreamWord::from_word("1m").expect("a stream word"),
        StreamStatus::Live { gap_started_timestamp_ms: None },
    );
    sink.stream_status(
        "binance",
        "BTCUSDT.P",
        StreamWord::from_word("5m").expect("a stream word"),
        StreamStatus::Live { gap_started_timestamp_ms: None },
    );
    assert_eq!(
        strat.got(),
        vec![
            "seed_bars binance BTCUSDT.P".to_string(),
            "close_bar binance BTCUSDT.P".to_string(),
            "forming_bar binance BTCUSDT.P".to_string(),
            "mark_tick binance BTCUSDT.P".to_string(),
            "status:1m binance BTCUSDT.P".to_string(),
        ],
        "exactly the held interval's verbs, the symbol's mark tick and the held interval's status"
    );
    assert!(rec.got().is_empty(), "the recorder hears no bar verb: {:?}", rec.got());
    assert!(
        market_data.got().iter().any(|g| g == "forming_bar binance BTCUSDT.P"),
        "market data still gets every verb it always got"
    );
}

/// **The strategy lane is admitted by the lanes it holds**, as the recorder is: a quote under `Quotes`
/// OR `Book`, a trade under `Trades`, a status for a lane's own word; and a symbol it does not hold
/// reaches it never. A release withdraws the lane.
#[test]
fn the_strategy_lane_reaches_only_the_keys_and_lanes_it_holds() {
    let (b, _log, sinks, _market_data, rec, strat) = with_strategy();
    let mut s = b.handle(DataClientBrokerHolder::Strategy, "binance");
    let q = s.subscribe_quotes(Symbol::new("A")).unwrap();
    s.subscribe_book(Symbol::new("B")).unwrap();
    let sink = Arc::clone(&sinks.lock().unwrap()[0]);
    let live = StreamStatus::Live { gap_started_timestamp_ms: None };
    sink.quote(InstrumentKey::new(Venue::Binance, "A"), quote());
    sink.trade(InstrumentKey::new(Venue::Binance, "A"), trade()); // A is held under Quotes only
    sink.quote(InstrumentKey::new(Venue::Binance, "B"), quote()); // a book pump may derive L1
    sink.quote(InstrumentKey::new(Venue::Binance, "C"), quote()); // not held
    sink.stream_status("binance", "A", StreamWord::Lane(StreamLabel::Quotes), live);
    sink.stream_status("binance", "A", StreamWord::Lane(StreamLabel::Trades), live);
    assert_eq!(
        strat.got(),
        vec![
            "quote binance A".to_string(),
            "quote binance B".to_string(),
            "status:quotes binance A".to_string(),
        ]
    );
    assert!(rec.got().is_empty(), "a strategy hold publishes nothing to the recorder's key set");
    s.unsubscribe(q);
    sink.quote(InstrumentKey::new(Venue::Binance, "A"), quote());
    assert_eq!(strat.got().len(), 3, "the released lane no longer reaches the strategy lane");
}

/// Records the order in which the three holders' sinks are called for one frame.
struct Tagged(&'static str, Arc<Mutex<Vec<&'static str>>>);
impl DataClientSink for Tagged {
    fn seed_bars(&self, _: SeriesKey, _: Vec<Bar>) {}
    fn close_bar(&self, _: SeriesKey, _: Bar) {}
    fn forming_bar(&self, _: SeriesKey, _: Bar) {}
    fn mark_tick(&self, _: InstrumentKey, _: f64, _: i64) {}
    fn trade(&self, _: InstrumentKey, _: TickTrade) {
        self.1.lock().unwrap().push(self.0);
    }
    fn book(&self, _: InstrumentKey, _: Arc<L2Book>) {}
    fn quote(&self, _: InstrumentKey, _: TickQuote) {
        self.1.lock().unwrap().push(self.0);
    }
}

/// **The strategy lane is called FIRST.** The routing sink calls its holders serially from the venue
/// client's one thread, so whatever sits ahead of a holder delays it; the tradehub's prices are the
/// latency-critical consumer, and its enqueue is lock-and-enqueue, so it goes before a slow market data fold or a
/// recorder write.
#[test]
fn the_strategy_enqueue_is_first_in_the_sink_order() {
    let order: Arc<Mutex<Vec<&'static str>>> = Arc::default();
    let (b, _log, sinks) = bare_broker();
    b.attach_sink(
        DataClientBrokerHolder::MarketData,
        Arc::new(Tagged("market_data", Arc::clone(&order))),
    );
    b.attach_sink(DataClientBrokerHolder::Rec, Arc::new(Tagged("rec", Arc::clone(&order))));
    b.attach_sink(DataClientBrokerHolder::Strategy, Arc::new(Tagged("strat", Arc::clone(&order))));
    let mut handles = Vec::new();
    for holder in [
        DataClientBrokerHolder::MarketData,
        DataClientBrokerHolder::Rec,
        DataClientBrokerHolder::Strategy,
    ] {
        let mut h = b.handle(holder, "binance");
        h.subscribe_trades(Symbol::new("BTCUSDT.P")).unwrap();
        handles.push(h); // keep the hold for the whole test
    }
    let sink = Arc::clone(&sinks.lock().unwrap()[0]);
    sink.trade(InstrumentKey::new(Venue::Binance, "BTCUSDT.P"), trade());
    assert_eq!(*order.lock().unwrap(), vec!["strat", "rec", "market_data"]);
    order.lock().unwrap().clear();
    // ...and for a quote, where the recorder and the strategy lane are admitted by Quotes OR Book.
    let mut s = b.handle(DataClientBrokerHolder::Strategy, "binance");
    s.subscribe_quotes(Symbol::new("ETHUSDT.P")).unwrap();
    sink.quote(InstrumentKey::new(Venue::Binance, "ETHUSDT.P"), quote());
    assert_eq!(*order.lock().unwrap(), vec!["strat", "market_data"]);
}

/// **A strategy's depth floor is a class need while the hold stands** (rule 4, the other holder that
/// states one): stated before the subscribe it rides it - the client is told BEFORE it is asked to
/// subscribe -, stated after it raises the live key, and cleared or released it relaxes - and market data and the
/// recorder, whose class is their own, decline to state one.
#[test]
fn a_strategy_depth_floor_raises_the_class_while_the_hold_stands_and_relaxes_with_it() {
    let (b, log, ..) = with_strategy();
    let mut s = b.handle(DataClientBrokerHolder::Strategy, "binance");
    // Stated BEFORE the subscribe.
    s.set_delivery("BTCUSDT.P", StreamLabel::Depth, DataClientSinkDelivery::Lossless).unwrap();
    let id = s.subscribe_depth(Symbol::new("BTCUSDT.P")).unwrap();
    let lines = log.lock().unwrap().clone();
    let raised = lines.iter().position(|l| l.contains("set_delivery BTCUSDT.P depth Lossless"));
    let subscribed = lines.iter().position(|l| l.contains("depth BTCUSDT.P ->"));
    assert!(
        raised.is_some_and(|r| subscribed.is_some_and(|sub| r < sub)),
        "the floor reaches the client before the subscribe: {lines:?}"
    );
    // Cleared AFTER: the live key relaxes.
    s.set_delivery("BTCUSDT.P", StreamLabel::Depth, DataClientSinkDelivery::Conflatable).unwrap();
    assert_eq!(count(&log, "set_delivery BTCUSDT.P depth Conflatable"), 1, "relaxed live");
    // Stated AFTER the subscribe: the live key is raised, and releasing the hold relaxes it again.
    s.set_delivery("BTCUSDT.P", StreamLabel::Depth, DataClientSinkDelivery::Lossless).unwrap();
    assert_eq!(count(&log, "set_delivery BTCUSDT.P depth Lossless"), 2, "raised live");
    let mut market_data = b.handle(DataClientBrokerHolder::MarketData, "binance");
    market_data.subscribe_depth(Symbol::new("BTCUSDT.P")).unwrap(); // market data joins the strategy's already-lossless key
    s.unsubscribe(id);
    assert_eq!(
        count(&log, "set_delivery BTCUSDT.P depth Conflatable"),
        2,
        "the strategy left, market data's need is the lane's default: the key relaxes"
    );
    for holder in [DataClientBrokerHolder::MarketData, DataClientBrokerHolder::Rec] {
        let mut h = b.handle(holder, "binance");
        assert_matches!(
            h.set_delivery("BTCUSDT.P", StreamLabel::Depth, DataClientSinkDelivery::Lossless),
            Err(DataClientError::Unsupported(_))
        );
    }
}

/// The two-phase wind-down is kept where it is safe: a strategy handle that is the sole holder of every
/// live key raises the real flags, and one that shares a key with market data does not.
#[test]
fn a_strategy_begin_shutdown_raises_nothing_while_market_data_holds_a_live_key() {
    let (b, log, ..) = with_strategy();
    let (mut market_data, mut s) = (
        b.handle(DataClientBrokerHolder::MarketData, "binance"),
        b.handle(DataClientBrokerHolder::Strategy, "binance"),
    );
    market_data.subscribe_trades(Symbol::new("BTCUSDT.P")).unwrap();
    s.subscribe_trades(Symbol::new("BTCUSDT.P")).unwrap();
    s.begin_shutdown();
    assert_eq!(count(&log, "begin_shutdown"), 0, "raise_stops would kill market data's key");
    s.shutdown();
    market_data.shutdown();
    let mut sole = b.handle(DataClientBrokerHolder::Strategy, "binance");
    sole.subscribe_trades(Symbol::new("ETHUSDT.P")).unwrap();
    sole.begin_shutdown();
    assert_eq!(count(&log, "begin_shutdown"), 1, "sole holder: the wind-down is raised");
}

/// A `PerHolder` venue gives the strategy lane its OWN client with its own sink, and market data and the
/// recorder theirs: three clients, three sinks, nothing crossing.
#[test]
fn a_per_holder_venue_gives_the_strategy_lane_its_own_client_and_sink() {
    let (b, log, sinks, market_data, rec, strat) = with_strategy();
    let mut handles = Vec::new();
    for holder in [
        DataClientBrokerHolder::MarketData,
        DataClientBrokerHolder::Rec,
        DataClientBrokerHolder::Strategy,
    ] {
        let mut h = b.handle(holder, "polymarket");
        h.subscribe_book(Symbol::new("TOK")).unwrap();
        handles.push(h);
    }
    assert_eq!(count(&log, "book TOK"), 3, "one client per holder");
    assert_eq!(sinks.lock().unwrap().len(), 3);
    // The strategy lane's client is the third built; its sink is the lane's, handed to it directly.
    sinks.lock().unwrap()[2].trade(InstrumentKey::new(Venue::Polymarket, "TOK"), trade());
    assert_eq!(
        rec.got().len() + market_data.got().len(),
        0,
        "nothing the strategy's client emits reaches them"
    );
    assert_eq!(strat.got(), vec!["trade polymarket TOK".to_string()]);
}

/// A failed subscribe leaves no phantom hold and withdraws the strategy lane's key set, like the
/// recorder's bit.
#[test]
fn a_failed_strategy_subscribe_withdraws_its_key_set() {
    let (b, _log, sinks, _market_data, _rec, strat) = with_strategy();
    let mut s = b.handle(DataClientBrokerHolder::Strategy, "binance");
    assert!(s.subscribe_trades(Symbol::new("REFUSED")).is_err());
    assert!(s.subscribe_bars(Symbol::new("REFUSED"), bar_interval("1m")).is_err());
    assert_eq!(b.real_subscriptions(), 0);
    let sink = Arc::clone(&sinks.lock().unwrap()[0]);
    sink.trade(InstrumentKey::new(Venue::Binance, "REFUSED"), trade());
    sink.close_bar(series("binance", "REFUSED", "1m"), bar(1));
    assert!(strat.got().is_empty(), "{:?}", strat.got());
}

// ---- decision 0193: the stream ceiling and the withheld recorder --------------------------------------------------

/// **A venue with a stream ceiling counts every holder's streams TOGETHER** (rule 7): the strategy lane and
/// the recorder fill OANDA's row between them, the next stream is refused for either of them with the
/// number and the cap mark (the class the tradehub does not restart on), a bar lane is REST and not
/// counted, a join of a held key opens nothing and is never refused, and a released key makes room.
#[test]
fn a_venue_with_a_stream_ceiling_counts_every_holders_streams_together() {
    let (b, log, ..) = with_strategy();
    let cap = credentialed_limits::OANDA.max_streams;
    let mut strat = b.handle(DataClientBrokerHolder::Strategy, "oanda");
    let mut rec = b.handle(DataClientBrokerHolder::Rec, "oanda");
    let mut first = None;
    for k in 0..cap {
        let symbol = format!("P{k}");
        let asked = if k % 2 == 0 {
            strat.subscribe_quotes(Symbol::new(&symbol))
        } else {
            rec.subscribe_quotes(Symbol::new(&symbol))
        };
        let id = asked.unwrap_or_else(|e| panic!("stream {k} of {cap} must fit: {e}"));
        if k == 0 {
            first = Some(id);
        }
    }
    assert_eq!(b.real_subscriptions(), cap);
    for refused in
        [strat.subscribe_quotes(Symbol::new("EXTRA")), rec.subscribe_quotes(Symbol::new("EXTRA"))]
    {
        let refused = refused.expect_err("the stream past the ceiling");
        let DataClientError::Cap(text) = refused else {
            panic!("a cap refusal, not a link: {refused:?}")
        };
        assert!(text.text().contains(&cap.to_string()), "it names the number: {text}");
    }
    assert_eq!(count(&log, "EXTRA"), 0, "the venue client was never asked");
    assert_eq!(b.real_subscriptions(), cap, "a refused stream leaves no hold");

    // A join of a key the other holder holds opens no stream.
    rec.subscribe_quotes(Symbol::new("P0")).expect("a join is never refused by the ceiling");
    // A bar lane is a REST poll: not a stream.
    strat
        .subscribe_bars(Symbol::new("EXTRA"), bar_interval("1m"))
        .expect("a bar lane is not counted");
    // The strategy lane leaves P0, but the recorder still holds it: no room is made.
    strat.unsubscribe(first.expect("the first stream's id"));
    assert!(
        rec.subscribe_quotes(Symbol::new("EXTRA")).is_err(),
        "P0 is still held by the recorder's join"
    );
    // Only the last holder out frees the stream.
    drop(rec); // the handle's drop releases everything it held
    strat
        .subscribe_quotes(Symbol::new("EXTRA"))
        .expect("the recorder's streams were released: there is room");
}

/// **The recorder's followed feed records what the strategy lane holds, and nothing only the recorder holds**,
/// for every venue this build follows (decision 0193 verdict 7, acceptance A2/A3/A4): the strategy lane's
/// QUOTE keys (a bar-only symbol is not a quote key), re-resolved on each ask; the recorder's own hold of a
/// key never keeps it looking strategy-held; and a venue not followed has no such feed. A venue's sharing row
/// brings it into this loop with no edit here.
#[cfg(feature = "record")]
#[test]
fn the_recorders_followed_feed_follows_the_strategy_lanes_quote_keys() {
    use vike_datahub::recording::{build_strategy_followed_feed, strategy_followed};
    use vike_recorder::runtime::VenueFeed;

    assert!(strategy_followed().contains(&"oanda"));
    for venue in strategy_followed() {
        let (b, _log, _sinks, _market_data, _rec, _strategy) = with_strategy();
        let mut strat = b.handle(DataClientBrokerHolder::Strategy, venue);
        strat.subscribe_quotes(Symbol::new("EURUSD")).unwrap();
        let usdjpy = strat.subscribe_quotes(Symbol::new("USDJPY")).unwrap();
        strat.subscribe_bars(Symbol::new("AUDUSD"), bar_interval("1m")).unwrap();
        let names = |set: BTreeSet<String>| set.into_iter().collect::<Vec<_>>();

        let mut feed = build_strategy_followed_feed(venue, &b).unwrap();
        assert_eq!((feed.venue(), feed.family()), (venue, None));
        assert_eq!(names(feed.desired(0).unwrap()), ["EURUSD", "USDJPY"]);

        // The recorder joins USDJPY, then the strategy lane leaves it: the key is nobody's but the recorder's.
        feed.client().subscribe_quotes(Symbol::new("USDJPY")).unwrap();
        strat.unsubscribe(usdjpy);
        assert_eq!(
            b.real_subscriptions(),
            3,
            "`{venue}`: EURUSD, the recorder's USDJPY and AUDUSD's bar lane"
        );
        // ...but it stays WANTED for two ticks (a restarting tradehub finds its stream open, and nothing is
        // released at the venue just to be asked for again a few seconds later) and is dropped on the third ask.
        assert_eq!(names(feed.desired(30_000).unwrap()), ["EURUSD", "USDJPY"]);
        assert_eq!(names(feed.desired(59_999).unwrap()), ["EURUSD", "USDJPY"]);
        assert_eq!(names(feed.desired(60_000).unwrap()), ["EURUSD"]);
        // A symbol the strategy lane takes up later joins on the next ask.
        strat.subscribe_quotes(Symbol::new("GBPUSD")).unwrap();
        assert_eq!(names(feed.desired(90_000).unwrap()), ["EURUSD", "GBPUSD"]);

        // The followed feed asks for quotes alone, whatever the profile requests.
        assert_eq!(feed.narrow(&StreamLabel::ALL), [StreamLabel::Quotes]);

        assert!(build_strategy_followed_feed("binance", &b).is_err());
    }
}

/// **A held key the store cannot name is skipped and said once**, for every venue this build follows: the writer
/// would refuse every flush of it (`refuse_a_path_hostile_symbol`), and a feed of such keys alone is not worth
/// mounting (it would read as a venue that never resolved a symbol).
#[cfg(feature = "record")]
#[test]
fn a_held_key_the_store_cannot_name_is_not_followed_and_is_said_once() {
    use vike_datahub::recording::{
        build_strategy_followed_feed, strategy_followed, strategy_holds_a_recordable_key,
    };
    use vike_recorder::runtime::VenueFeed;

    for venue in strategy_followed() {
        let (b, ..) = with_strategy();
        let mut strat = b.handle(DataClientBrokerHolder::Strategy, venue);
        strat.subscribe_quotes(Symbol::new("COPPER.CMD/USD")).unwrap();
        assert!(!strategy_holds_a_recordable_key(&b, venue), "`{venue}`");

        let mut feed = build_strategy_followed_feed(venue, &b).unwrap();
        let (wanted, lines) = vike_log::capture::captured(|| {
            (0..3).map(|tick| feed.desired(tick).unwrap()).collect::<Vec<_>>()
        });
        assert!(wanted.iter().all(BTreeSet::is_empty), "`{venue}`: {wanted:?}");
        assert_eq!(lines.len(), 1, "`{venue}`: three ticks, ONE line: {lines:?}");

        strat.subscribe_quotes(Symbol::new("EURUSD")).unwrap();
        assert!(strategy_holds_a_recordable_key(&b, venue), "`{venue}`");
        assert_eq!(feed.desired(3).unwrap().into_iter().collect::<Vec<_>>(), ["EURUSD"]);
    }
}

/// **The recorder leaving a key the strategy lane holds disturbs nothing** (acceptance A3), and the
/// strategy lane leaving a key the recorder holds closes nothing either (A4): one real stream per key
/// through both, no unsubscribe at the venue while a holder remains, no status or label to the strategy
/// lane, and the frames keep flowing to whoever stays.
#[test]
fn either_holder_leaving_a_shared_oanda_key_closes_nothing_while_the_other_stays() {
    let (b, log, sinks, _market_data, rec, strat) = with_strategy();
    let mut s = b.handle(DataClientBrokerHolder::Strategy, "oanda");
    let mut r = b.handle(DataClientBrokerHolder::Rec, "oanda");
    let held_by_strategy = s.subscribe_quotes(Symbol::new("EURUSD")).unwrap();
    let held_by_rec = r.subscribe_quotes(Symbol::new("EURUSD")).unwrap();
    assert_eq!(count(&log, "quotes EURUSD"), 1, "one stream at the venue for the two holders");
    let sink = Arc::clone(&sinks.lock().unwrap()[0]);

    // A3: the recorder leaves.
    r.unsubscribe(held_by_rec);
    assert_eq!(
        count(&log, "unsubscribe"),
        0,
        "the venue is not told: the strategy lane still holds it"
    );
    sink.quote(InstrumentKey::new(Venue::Oanda, "EURUSD"), quote());
    assert_eq!(strat.got(), vec!["quote oanda EURUSD".to_string()], "and its prices keep coming");
    assert_eq!(rec.got().len(), 0, "the recorder takes nothing it no longer holds");

    // A4: the recorder is back, the strategy lane leaves.
    let held_by_rec = r.subscribe_quotes(Symbol::new("EURUSD")).unwrap();
    s.unsubscribe(held_by_strategy);
    assert_eq!(count(&log, "unsubscribe"), 0, "the recorder still holds it");
    sink.quote(InstrumentKey::new(Venue::Oanda, "EURUSD"), quote());
    assert_eq!(rec.got(), vec!["quote oanda EURUSD".to_string()]);
    assert_eq!(strat.got().len(), 1, "the strategy lane left: it takes nothing more");
    // The last holder out closes the stream, once.
    r.unsubscribe(held_by_rec);
    assert_eq!(count(&log, "unsubscribe"), 1);
    assert_eq!(b.real_subscriptions(), 0);
}

/// **The recorder following an IG key opens nothing at IG** (decision 0193 verdict 7), over the REAL sharing table,
/// which the generic tests above replace with their own. One client is one `cs_venue=ig` session at the gatewayhub,
/// one data client and one login and socket (`crates/bridges/ig/tests/offline/quote_feed.rs`'s
/// `the_lanes_of_a_client_share_one_login_and_one_socket`), and a `subscribe_*` is the only way anything reaches that
/// socket. So a recorder that builds no second client and asks for no subscription costs IG nothing. All it may send
/// is a delivery class, and IG's client has none to change (`DataClient::set_delivery`'s default). An epic is also a
/// name the store takes, and a quiet key only the recorder holds gets a fresh subscription for a joining strategy.
#[cfg(feature = "record")]
#[test]
fn the_recorder_following_an_ig_key_builds_no_client_and_asks_for_no_subscription() {
    use vike_datahub::recording::{
        build_strategy_followed_feed, session_bounded, strategy_followed,
        strategy_holds_a_recordable_key,
    };
    use vike_recorder::runtime::VenueFeed;

    const EPIC: &str = "CS.D.EURUSD.MINI.IP";
    const QUIET: &str = "CS.D.GBPUSD.MINI.IP";
    assert!(strategy_followed().contains(&"ig") && session_bounded().contains(&"ig"));

    let (b, log, sinks) = bare_broker_on(vike_datahub::feeds::venues::sharing_for);
    for holder in [DataClientBrokerHolder::Strategy, DataClientBrokerHolder::Rec] {
        b.attach_sink(holder, Arc::new(Seen::default()) as Arc<dyn DataClientSink>);
    }
    let mut strat = b.handle(DataClientBrokerHolder::Strategy, "ig");
    strat.subscribe_quotes(Symbol::new(EPIC)).unwrap();
    strat.subscribe_bars(Symbol::new(EPIC), bar_interval("1m")).unwrap();
    assert!(strategy_holds_a_recordable_key(&b, "ig"), "the store can name an epic");

    let mut feed = build_strategy_followed_feed("ig", &b).unwrap();
    assert_eq!(feed.desired(0).unwrap().into_iter().collect::<Vec<_>>(), [EPIC]);
    let asked_before = log.lock().unwrap().len();
    feed.client().subscribe_quotes(Symbol::new(EPIC)).unwrap();
    let asked: Vec<String> = log.lock().unwrap()[asked_before..].to_vec();
    assert!(
        asked.iter().all(|line| line.starts_with("ig set_delivery ")),
        "the recorder's join asked the client for more than a delivery class: {asked:?}"
    );
    assert_eq!(
        sinks.lock().unwrap().len(),
        1,
        "one client for both holders: one session, one login"
    );
    assert_eq!(b.real_subscriptions(), 2, "the epic's quote key and its candle key, nothing more");

    feed.client().subscribe_quotes(Symbol::new(QUIET)).unwrap();
    strat.subscribe_quotes(Symbol::new(QUIET)).unwrap();
    assert_eq!(count(&log, &format!("quotes {QUIET} ->")), 2, "{:?}", log.lock().unwrap());
    assert_eq!(most_streams_open(&log, "ig"), 3, "never the old and the new subscription together");
}

/// How many streams a venue's client had open at its busiest, read from the log: a `-> <id>` subscribe opens
/// one, an `unsubscribe` closes one. The swap of rule eight must never have a key's old and new stream open
/// together.
fn most_streams_open(log: &Log, venue: &str) -> usize {
    let (mut open, mut most) = (0_usize, 0_usize);
    for line in log.lock().unwrap().iter().filter(|l| l.starts_with(venue)) {
        if line.contains("->") {
            open += 1;
            most = most.max(open);
        } else if line.contains("unsubscribe") {
            open = open.saturating_sub(1);
        }
    }
    most
}

/// **A strategy that joins an OANDA quote key only the recorder holds, and that has had no quote, is given a
/// FRESH stream** (decision 0193, review of wave A): an open stream gives a joiner no first price (OANDA's
/// on-connect snapshot and the bridge's first-price read belong to a new stream's start), so the broker
/// releases the quiet stream and asks for it afresh, in that order. The recorder keeps its hold through the
/// swap and gets the new stream's first frame too.
#[test]
fn a_strategy_joining_a_quiet_recorder_held_oanda_key_gets_a_fresh_stream() {
    let (b, log, sinks, _market_data, rec, strat) = with_strategy();
    let mut r = b.handle(DataClientBrokerHolder::Rec, "oanda");
    let held_by_rec = r.subscribe_quotes(Symbol::new("EURUSD")).unwrap();
    assert_eq!(count(&log, "quotes EURUSD"), 1);

    let mut s = b.handle(DataClientBrokerHolder::Strategy, "oanda");
    let held_by_strategy = s.subscribe_quotes(Symbol::new("EURUSD")).unwrap();

    let lines = log.lock().unwrap().clone();
    let opened: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter_map(|(i, l)| l.contains("quotes EURUSD ->").then_some(i))
        .collect();
    let closed = lines.iter().position(|l| l == "oanda unsubscribe 1");
    assert_eq!(opened.len(), 2, "the venue is asked for the key again: {lines:?}");
    assert!(
        closed.is_some_and(|c| opened[0] < c && c < opened[1]),
        "the quiet stream is released BEFORE the fresh one is asked for: {lines:?}"
    );
    assert_eq!(b.real_subscriptions(), 1, "one stream for the key, as before");
    assert_eq!(most_streams_open(&log, "oanda"), 1, "never the old and the new together");

    // The fresh stream's first frame reaches the strategy AND the recorder, which kept its hold.
    sinks.lock().unwrap()[0].quote(InstrumentKey::new(Venue::Oanda, "EURUSD"), quote());
    assert_eq!(strat.got(), vec!["quote oanda EURUSD".to_string()]);
    assert_eq!(rec.got(), vec!["quote oanda EURUSD".to_string()]);

    // Both holders out closes the fresh stream, once.
    s.unsubscribe(held_by_strategy);
    assert_eq!(count(&log, "unsubscribe 2"), 0, "the recorder still holds it");
    r.unsubscribe(held_by_rec);
    assert_eq!(count(&log, "unsubscribe 2"), 1);
}

/// **cTrader's quiet key is swapped the same way**: the venue's last price is the first spot event after a
/// subscribe, even on a closed market, so a joiner of an open subscription would have none.
#[test]
fn a_strategy_joining_a_quiet_recorder_held_ctrader_key_gets_a_fresh_stream() {
    let (b, log, ..) = with_strategy();
    let mut r = b.handle(DataClientBrokerHolder::Rec, "ctrader");
    r.subscribe_quotes(Symbol::new("EURUSD")).unwrap();
    let mut s = b.handle(DataClientBrokerHolder::Strategy, "ctrader");
    s.subscribe_quotes(Symbol::new("EURUSD")).unwrap();

    assert_eq!(count(&log, "ctrader quotes EURUSD"), 2, "asked again: {:?}", log.lock().unwrap());
    assert_eq!(count(&log, "ctrader unsubscribe"), 1, "the quiet one released");
    assert_eq!(b.real_subscriptions(), 1, "one stream for the key, as before");
}

/// **A strategy that joins a key with recent quotes joins it with no venue traffic at all**, and so does one
/// that is back right after it let the key go: the quote clock is written by a quote only the recorder took,
/// and seeded at the hand-over from the strategy lane to the recorder. Another venue's key is never swapped
/// (rule eight is for the venue whose first price belongs to a new stream).
#[test]
fn a_strategy_joining_a_key_with_recent_quotes_opens_and_closes_nothing_at_the_venue() {
    let (b, log, sinks, ..) = with_strategy();
    let mut r = b.handle(DataClientBrokerHolder::Rec, "oanda");
    r.subscribe_quotes(Symbol::new("EURUSD")).unwrap();
    // A quote reaches the recorder alone: the key is active.
    sinks.lock().unwrap()[0].quote(InstrumentKey::new(Venue::Oanda, "EURUSD"), quote());
    let mut s = b.handle(DataClientBrokerHolder::Strategy, "oanda");
    let first = s.subscribe_quotes(Symbol::new("EURUSD")).unwrap();
    assert_eq!(
        count(&log, "quotes EURUSD"),
        1,
        "joined the open stream: {:?}",
        log.lock().unwrap()
    );
    assert_eq!(count(&log, "unsubscribe"), 0);

    // The strategy lets the key go to the recorder and is back at once, with no quote in between: the
    // hand-over seeded the clock.
    s.unsubscribe(first);
    s.subscribe_quotes(Symbol::new("EURUSD")).unwrap();
    assert_eq!(count(&log, "quotes EURUSD"), 1, "still the one stream: {:?}", log.lock().unwrap());
    assert_eq!(count(&log, "unsubscribe"), 0);

    // Control: a venue whose first price does not wait for a new stream is never swapped, quiet or not.
    let mut rb = b.handle(DataClientBrokerHolder::Rec, "binance");
    rb.subscribe_quotes(Symbol::new("BTCUSDT")).unwrap();
    let mut sb = b.handle(DataClientBrokerHolder::Strategy, "binance");
    sb.subscribe_quotes(Symbol::new("BTCUSDT")).unwrap();
    assert_eq!(count(&log, "binance quotes BTCUSDT"), 1);
    assert_eq!(count(&log, "binance unsubscribe"), 0);
}

/// **The swap never needs a stream more than the key had**: with the venue's ceiling full of quiet keys the
/// recorder holds, the strategy's join of one of them is not refused for the ceiling, the venue never has more
/// streams open than the ceiling, and a key nobody holds is still refused.
#[test]
fn the_swap_of_a_quiet_key_never_exceeds_the_ceiling() {
    let (b, log, ..) = with_strategy();
    let cap = credentialed_limits::OANDA.max_streams;
    let mut r = b.handle(DataClientBrokerHolder::Rec, "oanda");
    for k in 0..cap {
        r.subscribe_quotes(Symbol::new(&format!("P{k}"))).unwrap();
    }
    assert_eq!(b.real_subscriptions(), cap);

    let mut s = b.handle(DataClientBrokerHolder::Strategy, "oanda");
    s.subscribe_quotes(Symbol::new("P0"))
        .expect("a join is never refused by the ceiling, a swap included");
    assert_eq!(b.real_subscriptions(), cap, "the same number of streams as before");
    assert!(
        most_streams_open(&log, "oanda") <= cap,
        "the venue was over its ceiling during the swap"
    );
    assert_eq!(count(&log, "quotes P0 ->"), 2, "and the key WAS swapped");
    let refused = s.subscribe_quotes(Symbol::new("EXTRA")).expect_err("a new key past the ceiling");
    assert!(matches!(refused, DataClientError::Cap(_)), "{refused:?}");
}

/// **A swap whose fresh subscribe fails once is tried again, and the joiner is served** (second review of
/// wave A): the swap released the recorder's stream, so a failed fresh subscribe (a link that is down, the
/// gatewayhub's transient refusal behind a slow join) would leave the recorder holding a key with no stream
/// until the strategy happened to retry. One retry inside the same `acquire` carries the common case.
#[test]
fn a_swap_whose_fresh_subscribe_fails_once_is_tried_again_and_the_joiner_is_served() {
    let (b, log, ..) = with_strategy();
    let mut r = b.handle(DataClientBrokerHolder::Rec, "oanda");
    r.subscribe_quotes(Symbol::new("FLAKY1")).unwrap();
    let mut s = b.handle(DataClientBrokerHolder::Strategy, "oanda");
    s.subscribe_quotes(Symbol::new("FLAKY1"))
        .expect("the fresh subscribe fails once and is asked again");
    assert_eq!(b.real_subscriptions(), 1, "the key has its stream again, for both holders");
    assert_eq!(count(&log, "quotes FLAKY1 ->"), 2, "the first stream and the one that took");
}

/// A swap whose fresh subscribe fails twice is the joiner's refusal (the retry is ONE, so a venue that is
/// really down is not asked in a loop with the venue's mutex held), the recorder's key is left without a
/// stream, and the joiner's next ask revives it.
#[test]
fn a_swap_whose_fresh_subscribe_fails_twice_is_the_joiners_refusal_and_the_next_ask_revives_the_key()
 {
    let (b, ..) = with_strategy();
    let mut r = b.handle(DataClientBrokerHolder::Rec, "oanda");
    r.subscribe_quotes(Symbol::new("FLAKY2")).unwrap();
    let mut s = b.handle(DataClientBrokerHolder::Strategy, "oanda");
    s.subscribe_quotes(Symbol::new("FLAKY2")).expect_err("both attempts of the swap are refused");
    assert_eq!(b.real_subscriptions(), 0, "the recorder's key has no stream until the next ask");
    s.subscribe_quotes(Symbol::new("FLAKY2")).expect("the next ask subscribes the key afresh");
    assert_eq!(b.real_subscriptions(), 1);
}

/// **A venue with no ceiling row has no ceiling**: a keyless venue keeps the behaviour it had.
#[test]
fn a_venue_with_no_ceiling_row_is_never_refused_by_one() {
    let (b, ..) = with_strategy();
    let mut strat = b.handle(DataClientBrokerHolder::Strategy, "binance");
    for k in 0..64 {
        strat.subscribe_quotes(Symbol::new(&format!("S{k}"))).expect("no row, no ceiling");
    }
}

/// The production table's ibkr client, with the recorder's and the strategy lane's sinks attached.
fn ibkr_broker() -> (Arc<FeedBroker>, Log, Sinks, Arc<Seen>, Arc<Seen>) {
    let (b, log, sinks) = bare_broker_on(vike_datahub::feeds::venues::sharing_for);
    let (rec, strat) = (Arc::new(Seen::default()), Arc::new(Seen::default()));
    b.attach_sink(DataClientBrokerHolder::Rec, Arc::clone(&rec) as Arc<dyn DataClientSink>);
    b.attach_sink(DataClientBrokerHolder::Strategy, Arc::clone(&strat) as Arc<dyn DataClientSink>);
    (b, log, sinks, rec, strat)
}

/// **A recorder beside a strategy opens no second IBKR data client** (decision 0193, on the production sharing row):
/// IB refuses a second client under the gateway's `data_client_id` (error 326), so the two holders of a key are ONE
/// client and ONE subscription, and a holder that leaves closes nothing while the other stays. What the one client
/// does at the gateway is the bridge's test (`crates/bridges/vike-ibkr/src/feed/socket/wire_tests.rs`'s
/// `every_holder_of_the_gateway_session_rides_one_connection_under_the_data_client_id`).
#[test]
fn a_recorder_beside_a_strategy_opens_no_second_ibkr_data_client() {
    const AAPL: &str = "AAPL.SMART.USD";
    let (b, log, sinks, ..) = ibkr_broker();
    let (mut s, mut r) = (
        b.handle(DataClientBrokerHolder::Strategy, "ibkr"),
        b.handle(DataClientBrokerHolder::Rec, "ibkr"),
    );
    let strategy_hold = s.subscribe_quotes(Symbol::new(AAPL)).unwrap();
    let rec_hold = r.subscribe_quotes(Symbol::new(AAPL)).unwrap();
    assert_eq!(sinks.lock().unwrap().len(), 1, "one client for both holders");
    assert_eq!(count(&log, "quotes AAPL"), 1, "one subscription for both holders");

    s.unsubscribe(strategy_hold);
    assert_eq!(count(&log, "unsubscribe"), 0, "the recorder still holds the key");
    let back = s.subscribe_quotes(Symbol::new(AAPL)).unwrap();
    assert_eq!(count(&log, "quotes AAPL"), 1, "a returning strategy inside the quiet window joins");
    r.unsubscribe(rec_hold);
    assert_eq!(count(&log, "unsubscribe"), 0, "the strategy still holds the key");
    s.unsubscribe(back);
    assert_eq!(count(&log, "unsubscribe"), 1, "the last holder's release is the one real one");
    assert_eq!(sinks.lock().unwrap().len(), 1, "and still the one client");
}

/// **A strategy that joins an IBKR key only the recorder holds is given a fresh stream**, because IB states a
/// contract's top of book to a NEW request and a delayed name is quiet for long (rule eight, on `ibkr`'s word). A
/// delayed stream writes the recorder no quote clock, so it reads as quiet: on this box every stock takes this path.
/// It is still the one client.
#[test]
fn a_strategy_joining_a_delayed_ibkr_key_the_recorder_holds_gets_a_fresh_stream_on_the_one_client()
{
    const AAPL: &str = "AAPL.SMART.USD";
    let (b, log, sinks, rec, _strategy) = ibkr_broker();
    let (mut s, mut r) = (
        b.handle(DataClientBrokerHolder::Strategy, "ibkr"),
        b.handle(DataClientBrokerHolder::Rec, "ibkr"),
    );
    r.subscribe_quotes(Symbol::new(AAPL)).unwrap();
    let sink = Arc::clone(&sinks.lock().unwrap()[0]);
    sink.data_delay("ibkr", AAPL, StreamWord::Lane(StreamLabel::Quotes), StreamDelay::DELAYED);
    sink.quote(InstrumentKey::new(Venue::Ibkr, AAPL), quote());
    assert!(rec.got().is_empty(), "a delayed stream is not recorded");

    s.subscribe_quotes(Symbol::new(AAPL)).unwrap();
    assert_eq!(count(&log, "unsubscribe"), 1, "the open stream is released");
    assert_eq!(count(&log, "quotes AAPL"), 2, "and asked for afresh");
    assert_eq!(sinks.lock().unwrap().len(), 1, "on the one client");
}

/// **One IBKR client carries a delayed stock and a real-time pair, and neither label touches the other's key**: the
/// label is per symbol, so the recorder stores the real-time one and is withheld the delayed one, and a re-subscribe
/// of the delayed key leaves it withheld (only a `RealTime` label lets the recorder back in).
#[test]
fn one_ibkr_client_records_a_real_time_symbol_beside_a_delayed_one() {
    const AAPL: &str = "AAPL.SMART.USD";
    const EUR: &str = "EUR.USD.IDEALPRO";
    let (b, _log, sinks, rec, strat) = ibkr_broker();
    let (mut s, mut r) = (
        b.handle(DataClientBrokerHolder::Strategy, "ibkr"),
        b.handle(DataClientBrokerHolder::Rec, "ibkr"),
    );
    let aapl = s.subscribe_quotes(Symbol::new(AAPL)).unwrap();
    let rec_aapl = r.subscribe_quotes(Symbol::new(AAPL)).unwrap();
    s.subscribe_quotes(Symbol::new(EUR)).unwrap();
    r.subscribe_quotes(Symbol::new(EUR)).unwrap();
    let sink = Arc::clone(&sinks.lock().unwrap()[0]);
    sink.data_delay("ibkr", AAPL, StreamWord::Lane(StreamLabel::Quotes), StreamDelay::DELAYED);
    sink.data_delay("ibkr", EUR, StreamWord::Lane(StreamLabel::Quotes), StreamDelay::RealTime);
    sink.quote(InstrumentKey::new(Venue::Ibkr, AAPL), quote());
    sink.quote(InstrumentKey::new(Venue::Ibkr, EUR), quote());
    assert_eq!(rec.got(), vec![format!("quote ibkr {EUR}")], "only the real-time symbol");
    assert_eq!(strat.got().iter().filter(|l| l.starts_with("quote ")).count(), 2);

    s.unsubscribe(aapl);
    r.unsubscribe(rec_aapl);
    r.subscribe_quotes(Symbol::new(AAPL)).unwrap();
    sink.quote(InstrumentKey::new(Venue::Ibkr, AAPL), quote());
    assert_eq!(rec.got().len(), 1, "a re-subscribe does not clear the label");
    sink.data_delay("ibkr", AAPL, StreamWord::Lane(StreamLabel::Quotes), StreamDelay::RealTime);
    sink.quote(InstrumentKey::new(Venue::Ibkr, AAPL), quote());
    assert_eq!(rec.got().last(), Some(&format!("quote ibkr {AAPL}")), "a RealTime label does");
}

/// **A stream whose last delay label is `Delayed` or `Frozen` is withheld from the recorder**, from the
/// label on and until a `RealTime` one, whether or not the recorder held the key when the label came
/// (a label is sent when first known and when it changes, never to a late joiner). The strategy lane
/// is told the label and keeps every frame: it is information for it, never a gate. The rule names no venue
/// (`DataClientSinkRouting::data_delay`), and this holds it for every venue the recorder could ever follow.
#[test]
fn a_stream_labelled_delayed_is_withheld_from_the_recorder_and_only_from_the_recorder() {
    for venue in vike_gatewayhub_client::credentialed_limits::CREDENTIALED_VENUES {
        let (b, _log, sinks, _market_data, rec, strat) = with_strategy();
        let mut s = b.handle(DataClientBrokerHolder::Strategy, venue);
        let mut r = b.handle(DataClientBrokerHolder::Rec, venue);
        let typed = Venue::from_word(venue).expect("a credentialed venue");
        let (aapl, tsla) = (InstrumentKey::new(typed, "AAPL"), InstrumentKey::new(typed, "TSLA"));
        s.subscribe_quotes(Symbol::new("AAPL")).unwrap();
        r.subscribe_quotes(Symbol::new("AAPL")).unwrap();
        let sink = Arc::clone(&sinks.lock().unwrap()[0]);
        sink.quote(aapl, quote());
        assert_eq!((rec.got().len(), strat.got().len()), (1, 1), "`{venue}`");

        sink.data_delay(venue, "AAPL", StreamWord::Lane(StreamLabel::Quotes), StreamDelay::DELAYED);
        sink.quote(aapl, quote());
        assert_eq!(
            rec.got().len(),
            1,
            "`{venue}`: a delayed stream is not recorded as if it were real time"
        );
        assert_eq!(
            strat.got(),
            vec![
                format!("quote {venue} AAPL"),
                format!("delay:quotes {venue} AAPL"),
                format!("quote {venue} AAPL")
            ],
            "the strategy lane is told the label and keeps every frame"
        );
        sink.data_delay(venue, "AAPL", StreamWord::Lane(StreamLabel::Quotes), StreamDelay::Frozen);
        sink.quote(aapl, quote());
        assert_eq!(rec.got().len(), 1, "`{venue}`: frozen is withheld too");

        sink.data_delay(
            venue,
            "AAPL",
            StreamWord::Lane(StreamLabel::Quotes),
            StreamDelay::RealTime,
        );
        sink.quote(aapl, quote());
        assert_eq!(rec.got().len(), 2, "`{venue}`: real time again: recorded");

        // A bar word is the strategy lane's and touches nothing of the recorder's.
        sink.data_delay(
            venue,
            "AAPL",
            StreamWord::from_word("1m").expect("a stream word"),
            StreamDelay::DELAYED,
        );
        sink.quote(aapl, quote());
        assert_eq!(rec.got().len(), 3, "`{venue}`");

        // The label came BEFORE the recorder held the key: it is withheld from its first frame.
        sink.data_delay(venue, "TSLA", StreamWord::Lane(StreamLabel::Quotes), StreamDelay::DELAYED);
        s.subscribe_quotes(Symbol::new("TSLA")).unwrap();
        r.subscribe_quotes(Symbol::new("TSLA")).unwrap();
        sink.quote(tsla, quote());
        assert_eq!(
            rec.got().len(),
            3,
            "`{venue}`: a late joiner is not handed a stream it was never told is delayed"
        );
    }
}
