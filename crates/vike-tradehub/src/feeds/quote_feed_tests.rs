//! Hyperliquid's price handle for a symbol the control door admitted (decision 0174): the venue's
//! feed subscribes the symbol's QUOTE lane (it has no CEX tick pump), the price it delivers is read
//! back through the same handle, and the teardown still releases everything in order.

use std::sync::{Arc, Mutex};
use vike_gatewayhub_client::trade::SymbolPropertiesRequestError;

use vike_data::{DataClient, DataClientError, DataClientSink, DataClientSubscriptionId, NoopSink};
use vike_marketdata::TickQuote;

use super::price_tap::{DataClientSinkPriceTap, PriceTap};
use super::{DataClientTracking, StrategyLaneQuote, StrategyLanesLive};
use vike_marketdata::Symbol;
use vike_model::InstrumentKey;
use vike_model::Venue;
use vike_model::{StreamLabel, StreamWord};

/// A recording double: every verb the feed sees, in order.
struct Recording {
    log: Arc<Mutex<Vec<String>>>,
    next: u64,
}

impl Recording {
    fn id(&mut self, what: String) -> Result<DataClientSubscriptionId, DataClientError> {
        self.next += 1;
        self.log.lock().unwrap().push(format!("{what} -> {}", self.next));
        Ok(DataClientSubscriptionId(self.next))
    }
}

impl DataClient for Recording {
    fn subscribe_bars(
        &mut self,
        s: vike_marketdata::Symbol,
        i: vike_marketdata::interval::BarInterval,
    ) -> Result<DataClientSubscriptionId, DataClientError> {
        self.id(format!("bars {s}@{i}"))
    }
    fn subscribe_quotes(&mut self, s: Symbol) -> Result<DataClientSubscriptionId, DataClientError> {
        let s = s.as_str();
        self.id(format!("quotes {s}"))
    }
    fn subscribe_trades(&mut self, s: Symbol) -> Result<DataClientSubscriptionId, DataClientError> {
        let s = s.as_str();
        self.id(format!("trades {s}"))
    }
    fn subscribe_book(&mut self, s: Symbol) -> Result<DataClientSubscriptionId, DataClientError> {
        let s = s.as_str();
        self.id(format!("book {s}"))
    }
    fn unsubscribe(&mut self, id: DataClientSubscriptionId) {
        self.log.lock().unwrap().push(format!("unsubscribe {}", id.0));
    }
    fn shutdown(&mut self) {
        self.log.lock().unwrap().push("shutdown".to_string());
    }
}

fn feed() -> (StrategyLaneQuote, Arc<Mutex<Vec<String>>>, Arc<PriceTap>) {
    let log = Arc::new(Mutex::new(Vec::new()));
    let tap = Arc::new(PriceTap::default());
    let tracked = DataClientTracking::new(Box::new(Recording { log: Arc::clone(&log), next: 0 }));
    (StrategyLaneQuote::new(tracked, Arc::clone(&tap)), log, tap)
}

fn seen(log: &Arc<Mutex<Vec<String>>>) -> Vec<String> {
    log.lock().unwrap().clone()
}

/// **The admitted symbol's price lane is its QUOTE subscription**, opened once however often the
/// door asks, with the case the venue spells (`kPEPE`), and the quote it delivers is the price.
#[test]
fn an_admitted_symbol_subscribes_its_quotes_once_and_reads_their_mid() {
    let (feed, log, tap) = feed();
    let watcher = feed.watcher();
    watcher.subscribe_ticks("kPEPE").expect("subscribed");
    watcher.subscribe_ticks("kPEPE").expect("idempotent");
    assert_eq!(seen(&log), vec!["quotes kPEPE -> 1".to_string()], "one subscription, exact case");

    assert_eq!(watcher.price("hyperliquid", "kPEPE"), None, "nothing delivered yet");
    let sink = DataClientSinkPriceTap::new(Arc::new(NoopSink) as Arc<dyn DataClientSink>, tap);
    let quote = TickQuote {
        timestamp: 1,
        local_timestamp: 0,
        bid: 0.25,
        ask: 0.75,
        bid_size: 0.0,
        ask_size: 0.0,
        symbol: Default::default(),
    };
    sink.quote(InstrumentKey::new(Venue::Hyperliquid, "kPEPE"), quote);
    assert_eq!(watcher.price("hyperliquid", "kPEPE"), Some(0.5));
    assert_eq!(watcher.price("hyperliquid", "KPEPE"), None, "another case is another coin");
}

/// The teardown releases what the door opened BEFORE the dial closes (the strat-link gap rule), and
/// a handle outliving the feed refuses instead of subscribing on a dead dial.
#[test]
fn the_teardown_releases_admitted_symbols_in_order_and_a_late_handle_refuses() {
    let (mut feed, log, _) = feed();
    let watcher = feed.watcher();
    watcher.subscribe_ticks("kPEPE").unwrap();
    watcher.subscribe_ticks("BTC").unwrap();
    log.lock().unwrap().clear();
    feed.shutdown();
    assert_eq!(seen(&log), vec!["unsubscribe 1", "unsubscribe 2", "shutdown"]);
    let err = watcher.subscribe_ticks("ETH").expect_err("the feed is shut down");
    assert!(format!("{err:?}").contains("shut down"), "{err:?}");
    assert_eq!(seen(&log).len(), 3, "nothing subscribed after the shutdown");
}

/// The feed variant hands the door its handle, so `bind_prices` binds hyperliquid like a CEX venue.
#[test]
fn the_hyperliquid_variant_hands_out_a_price_watcher() {
    let (feed, _, _) = feed();
    assert!(StrategyLanesLive::Hyperliquid(feed).price_watcher().is_some());
}

/// The same for deribit's variant, which the price-only wiring (`wire_price_only_feed`) relies on.
#[test]
fn the_deribit_variant_hands_out_a_price_watcher() {
    let (feed, _, _) = feed();
    assert!(StrategyLanesLive::Deribit(feed).price_watcher().is_some());
}

/// alpaca's variant hands the door its handle too (decision 0174's price lane for an admitted symbol).
#[test]
fn the_alpaca_variant_hands_out_a_price_watcher() {
    let (feed, _, _) = feed();
    assert!(StrategyLanesLive::Alpaca(feed).price_watcher().is_some());
}

/// ctrader's variant hands the door its handle too (decision 0174's price lane for an admitted symbol).
#[test]
fn the_ctrader_variant_hands_out_a_price_watcher() {
    let (feed, _, _) = feed();
    assert!(StrategyLanesLive::Ctrader(feed).price_watcher().is_some());
}

/// oanda's variant hands the door its handle too: a foreign OANDA position has a mark only through it.
#[test]
fn the_oanda_variant_hands_out_a_price_watcher() {
    let (feed, _, _) = feed();
    assert!(StrategyLanesLive::Oanda(feed).price_watcher().is_some());
}

/// ig's variant hands the door its handle too: a foreign IG epic has a price only through it.
#[test]
fn the_ig_variant_hands_out_a_price_watcher() {
    let (feed, _, _) = feed();
    assert!(StrategyLanesLive::Ig(feed).price_watcher().is_some());
}

/// **ig's lane cap**: the feed refuses a subscription past the cap NAMING it, with no round trip. A lane already
/// open is idempotent (it costs no place), the refusal
/// subscribes nothing, a lane the idle reaper closes frees its place, and an uncapped feed (every other
/// venue) is unbounded as before.
#[test]
fn a_lane_cap_refuses_the_lane_past_it_and_the_reaper_frees_a_place() {
    let (uncapped, log, _) = feed();
    let capped = uncapped.with_lane_cap(2);
    let watcher = capped.watcher();
    watcher.subscribe_ticks("CS.D.AAA.MINI.IP").expect("first");
    watcher.subscribe_ticks("CS.D.BBB.MINI.IP").expect("second");
    watcher.subscribe_ticks("CS.D.AAA.MINI.IP").expect("an open lane costs no place");
    let err = watcher.subscribe_ticks("CS.D.CCC.MINI.IP").expect_err("past the cap");
    assert!(format!("{err:?}").contains("at most 2 extra quote lanes"), "{err:?}");
    assert_eq!(seen(&log).len(), 2, "the refusal subscribed nothing: {:?}", seen(&log));

    assert!(watcher.close_ticks("ig", "CS.D.AAA.MINI.IP"));
    watcher.subscribe_ticks("CS.D.CCC.MINI.IP").expect("a freed place");

    let (open, _, _) = feed();
    let watcher = open.watcher();
    for n in 0..20 {
        watcher.subscribe_ticks(&format!("S{n}")).expect("no cap");
    }
}

/// The cap ig's arm applies leaves room for an extra epic and promises no lane past the engine's own cap on admitted
/// symbols. At that cap it no longer stops one engine early: it bounds the feed across several ig engines.
#[test]
fn igs_lane_cap_leaves_room_and_stays_within_the_engines_cap() {
    let cap = vike_gatewayhub_client::credentialed_limits::IG.max_streams;
    assert!((1..=vike_execution::MAX_EXTRA_SYMBOLS).contains(&cap), "{cap}");
}

/// **ibkr's price-only feed is lazy and prices a labelled quote, delayed included** (any-symbol price lane,
/// decision 0140): nothing is subscribed when the feed is built, the door's watcher opens ONE quote lane per
/// stock however often it asks, and only a two-sided quote of a stream that has stated a label is a price (a
/// delayed one is, and a later real-time one replaces it).
#[test]
fn the_ibkr_variant_is_lazy_and_its_watcher_prices_a_labelled_quote_delayed_included() {
    const AAPL: &str = "AAPL.SMART.USD";
    // By the arm's own const, not a literal: this file is folded into `feeds.rs` by `new_venue_gate`, which
    // reads a file naming the whole roster as a per-venue table.
    const IBKR: &str = super::ibkr::VENUE.word();
    let log = Arc::new(Mutex::new(Vec::new()));
    let tap = Arc::new(PriceTap::labelled_quotes());
    let tracked = DataClientTracking::new(Box::new(Recording { log: Arc::clone(&log), next: 0 }));
    let feed = StrategyLanesLive::Ibkr(StrategyLaneQuote::new(tracked, Arc::clone(&tap)));
    let watcher = feed.price_watcher().expect("ibkr's feed hands out a price watcher");
    assert!(seen(&log).is_empty(), "nothing is subscribed until the door asks");

    watcher.subscribe_ticks(AAPL).expect("subscribed");
    watcher.subscribe_ticks(AAPL).expect("idempotent");
    assert_eq!(seen(&log), vec![format!("quotes {AAPL} -> 1")], "one quote lane, nothing else");
    assert_eq!(watcher.door_price(IBKR, AAPL), Ok(None), "no label, no quote yet");

    let sink = DataClientSinkPriceTap::new(Arc::new(NoopSink) as Arc<dyn DataClientSink>, tap);
    let quote = TickQuote {
        timestamp: 1,
        local_timestamp: 0,
        bid: 149.0,
        ask: 151.0,
        bid_size: 0.0,
        ask_size: 0.0,
        symbol: Default::default(),
    };
    sink.quote(vike_model::InstrumentKey::new(super::ibkr::VENUE, AAPL), quote.clone());
    assert_eq!(
        watcher.door_price(IBKR, AAPL),
        Ok(None),
        "a quote of a stream with no label is no price"
    );

    sink.data_delay(
        IBKR,
        AAPL,
        StreamWord::Lane(StreamLabel::Quotes),
        vike_model::StreamDelay::DELAYED,
    );
    sink.quote(vike_model::InstrumentKey::new(super::ibkr::VENUE, AAPL), quote.clone());
    assert_eq!(watcher.door_price(IBKR, AAPL), Ok(Some(150.0)), "a delayed quote is priced");

    sink.data_delay(
        IBKR,
        AAPL,
        StreamWord::Lane(StreamLabel::Quotes),
        vike_model::StreamDelay::RealTime,
    );
    sink.quote(vike_model::InstrumentKey::new(super::ibkr::VENUE, AAPL), quote);
    assert_eq!(watcher.door_price(IBKR, AAPL), Ok(Some(150.0)));
}

/// **dukascopy's price-only feed is lazy and prices a pair from its two-sided quote** (any-symbol price lane):
/// nothing is subscribed when the feed is built, the door's watcher opens ONE quote lane per pair however often it
/// asks, and the quote it delivers is the price (the gatewayhub's stream has already judged it real-time).
#[test]
fn the_dukascopy_variant_is_lazy_and_its_watcher_prices_a_pairs_quote() {
    const EURUSD: &str = "EURUSD";
    // By the arm's own const, not a literal: this file is folded into `feeds.rs` by `new_venue_gate`, which reads a
    // file naming the whole roster as a per-venue table.
    const DUKASCOPY: &str = super::dukascopy::VENUE.word();
    let (feed, log, tap) = feed();
    let feed = StrategyLanesLive::Dukascopy(feed);
    let watcher = feed.price_watcher().expect("dukascopy's feed hands out a price watcher");
    assert!(seen(&log).is_empty(), "nothing is subscribed until the door asks");

    watcher.subscribe_ticks(EURUSD).expect("subscribed");
    watcher.subscribe_ticks(EURUSD).expect("idempotent");
    assert_eq!(seen(&log), vec![format!("quotes {EURUSD} -> 1")], "one quote lane, nothing else");
    assert_eq!(watcher.price(DUKASCOPY, EURUSD), None, "no quote yet");

    let sink = DataClientSinkPriceTap::new(Arc::new(NoopSink) as Arc<dyn DataClientSink>, tap);
    let quote = TickQuote {
        timestamp: 1,
        local_timestamp: 0,
        bid: 1.1,
        ask: 1.3,
        bid_size: 0.0,
        ask_size: 0.0,
        symbol: Default::default(),
    };
    sink.quote(vike_model::InstrumentKey::new(super::dukascopy::VENUE, EURUSD), quote);
    assert_eq!(watcher.price(DUKASCOPY, EURUSD), Some((1.1 + 1.3) / 2.0));
    assert_eq!(watcher.price(DUKASCOPY, "GBPUSD"), None, "another pair is another price");
}

/// **fxcm's price-only feed is lazy and prices a pair from its two-sided quote** (any-symbol price lane, the twin
/// of dukascopy's): nothing is subscribed when the feed is built, the door's watcher opens ONE quote lane per pair
/// however often it asks, and the quote it delivers is the price (the gatewayhub's stream has already judged it a
/// live quote of an open market). A pair nobody asked for has no price.
#[test]
fn the_fxcm_variant_is_lazy_and_its_watcher_prices_a_pairs_quote() {
    const USDJPY: &str = "USDJPY";
    // By the arm's own const, not a literal (see the dukascopy test above).
    const FXCM: &str = super::fxcm::VENUE.word();
    let (feed, log, tap) = feed();
    let feed = StrategyLanesLive::Fxcm(feed);
    let watcher = feed.price_watcher().expect("fxcm's feed hands out a price watcher");
    assert!(seen(&log).is_empty(), "nothing is subscribed until the door asks");

    watcher.subscribe_ticks(USDJPY).expect("subscribed");
    watcher.subscribe_ticks(USDJPY).expect("idempotent");
    assert_eq!(seen(&log), vec![format!("quotes {USDJPY} -> 1")], "one quote lane, nothing else");
    assert_eq!(watcher.price(FXCM, USDJPY), None, "no quote yet");

    let sink = DataClientSinkPriceTap::new(Arc::new(NoopSink) as Arc<dyn DataClientSink>, tap);
    let quote = TickQuote {
        timestamp: 1,
        local_timestamp: 0,
        bid: 150.08,
        ask: 150.12,
        bid_size: 0.0,
        ask_size: 0.0,
        symbol: Default::default(),
    };
    sink.quote(vike_model::InstrumentKey::new(super::fxcm::VENUE, USDJPY), quote);
    assert_eq!(watcher.price(FXCM, USDJPY), Some((150.08 + 150.12) / 2.0));
    assert_eq!(watcher.price(FXCM, "EURUSD"), None, "another pair is another price");
}

/// A handle that outlives the feed keeps the dial alive, so the feed's own `Drop` must still release
/// in order (the `DataClientTracking` order), not leave it to the handle's.
#[test]
fn dropping_the_feed_while_a_handle_lives_still_releases_in_order() {
    let (feed, log, _) = feed();
    let watcher = feed.watcher();
    watcher.subscribe_ticks("kPEPE").unwrap();
    log.lock().unwrap().clear();
    drop(feed);
    assert_eq!(seen(&log), vec!["unsubscribe 1", "shutdown"]);
    assert!(watcher.subscribe_ticks("ETH").is_err(), "the dial is closed");
}

/// **The idle reaper closes a quote lane like a tick pump** (`TradeLeaseRegistry::close_idle_pumps` calls
/// `StrategyLaneCexWatcher::close_ticks`): the lane is unsubscribed once, its price is forgotten, the teardown does
/// not release it a second time, and a later ask for the same coin opens a fresh lane. The mount's own
/// quotes (not opened through the watcher) are never in the watcher's book.
#[test]
fn the_idle_reaper_closes_a_quote_lane_once_and_a_later_ask_reopens_it() {
    let (mut feed, log, tap) = feed();
    let watcher = feed.watcher();
    watcher.subscribe_ticks("kPEPE").unwrap();
    let sink = DataClientSinkPriceTap::new(Arc::new(NoopSink) as Arc<dyn DataClientSink>, tap);
    let quote = TickQuote {
        timestamp: 1,
        local_timestamp: 0,
        bid: 1.0,
        ask: 3.0,
        bid_size: 0.0,
        ask_size: 0.0,
        symbol: Default::default(),
    };
    sink.quote(InstrumentKey::new(Venue::Hyperliquid, "kPEPE"), quote);
    assert_eq!(watcher.price("hyperliquid", "kPEPE"), Some(2.0));

    assert!(watcher.close_ticks("hyperliquid", "kPEPE"), "one lane was closed");
    assert!(!watcher.close_ticks("hyperliquid", "kPEPE"), "nothing left to close");
    assert_eq!(watcher.price("hyperliquid", "kPEPE"), None, "its price is forgotten");
    assert_eq!(seen(&log), vec!["quotes kPEPE -> 1", "unsubscribe 1"]);

    watcher.subscribe_ticks("kPEPE").unwrap();
    assert_eq!(seen(&log).last().map(String::as_str), Some("quotes kPEPE -> 2"));
    log.lock().unwrap().clear();
    feed.shutdown();
    assert_eq!(
        seen(&log),
        vec!["unsubscribe 2", "shutdown"],
        "the closed lane is not released twice"
    );
}

// ---------------------------------------------------------------------------------------------
// The dial is lent out for a subscribe round trip, never locked across it; a capped feed remembers
// a failed subscribe
// ---------------------------------------------------------------------------------------------

/// How long a test waits for something that should be immediate before it calls it blocked.
const WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// A dial whose `SLOW` quote subscription is a round trip the test holds open: it says it began (`entered`)
/// and answers only when told (`go`: `true` = subscribed, `false` = refused). `BAD` is always refused. Every
/// other symbol answers at once.
struct Scripted {
    log: Arc<Mutex<Vec<String>>>,
    next: u64,
    entered: std::sync::mpsc::Sender<()>,
    go: std::sync::mpsc::Receiver<bool>,
}

impl DataClient for Scripted {
    fn subscribe_bars(
        &mut self,
        _: vike_marketdata::Symbol,
        _: vike_marketdata::interval::BarInterval,
    ) -> Result<DataClientSubscriptionId, DataClientError> {
        unreachable!("the door subscribes quotes only")
    }
    fn subscribe_quotes(&mut self, s: Symbol) -> Result<DataClientSubscriptionId, DataClientError> {
        let s = s.as_str();
        self.log.lock().unwrap().push(format!("quotes {s}"));
        let refused = || Err(DataClientError::Subscribe("login refused".into()));
        if s == "BAD" {
            return refused();
        }
        if s == "SLOW" {
            self.entered.send(()).unwrap();
            if !self.go.recv().unwrap_or(false) {
                return refused();
            }
        }
        self.next += 1;
        Ok(DataClientSubscriptionId(self.next))
    }
    fn subscribe_trades(&mut self, _: Symbol) -> Result<DataClientSubscriptionId, DataClientError> {
        unreachable!("the door subscribes quotes only")
    }
    fn subscribe_book(&mut self, _: Symbol) -> Result<DataClientSubscriptionId, DataClientError> {
        unreachable!("the door subscribes quotes only")
    }
    fn unsubscribe(&mut self, id: DataClientSubscriptionId) {
        self.log.lock().unwrap().push(format!("unsubscribe {}", id.0));
    }
    fn shutdown(&mut self) {
        self.log.lock().unwrap().push("shutdown".to_string());
    }
}

/// What [`scripted`] hands the test: the feed, the dial's log, the "round trip began" signal and the answer.
type ScriptedFeed = (
    StrategyLaneQuote,
    Arc<Mutex<Vec<String>>>,
    std::sync::mpsc::Receiver<()>,
    std::sync::mpsc::Sender<bool>,
);

/// A feed over a [`Scripted`] dial; `memory` = the failure memory of a capped feed (`None`: an uncapped one).
fn scripted(memory: Option<std::time::Duration>) -> ScriptedFeed {
    let log = Arc::new(Mutex::new(Vec::new()));
    let (entered, entered_rx) = std::sync::mpsc::channel();
    let (go_tx, go) = std::sync::mpsc::channel();
    let dial = Scripted { log: Arc::clone(&log), next: 0, entered, go };
    let feed = StrategyLaneQuote::new(
        DataClientTracking::new(Box::new(dial)),
        Arc::new(PriceTap::default()),
    );
    let feed = match memory {
        Some(ttl) => feed.with_lane_limits(4, ttl),
        None => feed,
    };
    (feed, log, entered_rx, go_tx)
}

/// Run `f` on another thread and fail, rather than hang, when it does not come back: it was queued behind
/// a round trip it must not wait for.
fn within<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx.recv_timeout(WAIT).expect("blocked behind a subscribe round trip")
}

fn subscribe_on_a_thread(
    watcher: &super::StrategyLaneCexWatcher,
    symbol: &'static str,
) -> std::thread::JoinHandle<Result<(), DataClientError>> {
    let watcher = watcher.clone();
    std::thread::spawn(move || watcher.subscribe_ticks(symbol))
}

/// **A close and a shutdown never wait for a subscribe round trip** (a first ctrader handshake is ~12 s, an
/// IG subscribe is a login). While `SLOW` is out at the venue the reaper's close of `FAST` and the feed's
/// shutdown both return at once; the close is applied, and the dial closed, when the round trip gives the
/// dial back, in the order a shutdown keeps (lanes first, then the dial), and the lane the late subscribe
/// returned is released too.
#[test]
fn a_close_and_a_shutdown_never_wait_for_a_subscribe_round_trip() {
    let (feed, log, entered, go) = scripted(None);
    let watcher = feed.watcher();
    watcher.subscribe_ticks("FAST").unwrap();
    let slow = subscribe_on_a_thread(&watcher, "SLOW");
    entered.recv_timeout(WAIT).expect("the round trip began");

    let w = watcher.clone();
    assert!(within(move || w.close_ticks("ig", "FAST")), "the lane was closed");
    let feed = within(move || {
        let mut feed = feed;
        feed.shutdown();
        feed
    });
    assert_eq!(seen(&log), vec!["quotes FAST", "quotes SLOW"], "the dial was out: nothing yet");

    go.send(true).unwrap();
    slow.join().unwrap().expect("a subscribe that outlived the shutdown is not an error");
    assert_eq!(
        seen(&log),
        vec!["quotes FAST", "quotes SLOW", "unsubscribe 1", "unsubscribe 2", "shutdown"],
        "the deferred close, the late lane, then the dial"
    );
    drop(feed);
    assert_eq!(seen(&log).len(), 5, "nothing is released twice");
}

/// **Another subscriber still queues for the dial** (the feed has ONE `&mut` dial) and lands after the first:
/// the round trip is out of the lock, not parallel.
#[test]
fn a_second_subscriber_waits_for_the_dial_and_then_lands() {
    let (mut feed, log, entered, go) = scripted(None);
    let watcher = feed.watcher();
    let first = subscribe_on_a_thread(&watcher, "SLOW");
    entered.recv_timeout(WAIT).expect("the round trip began");
    let second = subscribe_on_a_thread(&watcher, "OTHER");
    go.send(true).unwrap();
    first.join().unwrap().expect("first");
    second.join().unwrap().expect("second");
    assert_eq!(seen(&log), vec!["quotes SLOW", "quotes OTHER"]);
    feed.shutdown();
    assert_eq!(seen(&log)[2..], ["unsubscribe 1", "unsubscribe 2", "shutdown"]);
}

/// **A failed subscribe on a capped feed is remembered**, per venue: while the memory lasts a retry is
/// refused with the failure's words and reaches no dial (each attempt is an IG login, and a failing one is
/// no lane, so the cap never counted it); an UNCAPPED feed and an expired memory ask the dial each time, as
/// before.
#[test]
fn a_capped_feed_remembers_a_failed_subscribe_so_a_retry_spends_no_login() {
    let (feed, log, _, _) = scripted(Some(std::time::Duration::from_secs(3600)));
    let watcher = feed.watcher();
    watcher.subscribe_ticks("BAD").expect_err("the login is refused");
    let again = watcher.subscribe_ticks("BAD").expect_err("remembered");
    assert!(format!("{again:?}").contains("login refused"), "{again:?}");
    assert!(format!("{again:?}").contains("not retried"), "{again:?}");
    watcher.subscribe_ticks("GOOD").expect_err("the memory is the venue's, not the symbol's");
    assert_eq!(seen(&log), vec!["quotes BAD"], "only the first attempt reached the venue");

    for memory in [Some(std::time::Duration::ZERO), None] {
        let (feed, log, _, _) = scripted(memory);
        let watcher = feed.watcher();
        watcher.subscribe_ticks("BAD").expect_err("refused");
        watcher.subscribe_ticks("BAD").expect_err("refused again");
        assert_eq!(seen(&log).len(), 2, "{memory:?}: every attempt asks the venue");
    }
}

/// **A subscriber queued behind a round trip that fails does not spend a login of its own**: it re-reads
/// the memory once it has the dial.
#[test]
fn a_subscriber_queued_behind_a_failing_round_trip_is_refused_by_its_memory() {
    let (feed, log, entered, go) = scripted(Some(std::time::Duration::from_secs(3600)));
    let watcher = feed.watcher();
    let first = subscribe_on_a_thread(&watcher, "SLOW");
    entered.recv_timeout(WAIT).expect("the round trip began");
    let second = subscribe_on_a_thread(&watcher, "OTHER");
    go.send(false).unwrap();
    first.join().unwrap().expect_err("the login is refused");
    let refused = second.join().unwrap().expect_err("refused by the memory");
    assert!(format!("{refused:?}").contains("not retried"), "{refused:?}");
    assert_eq!(seen(&log), vec!["quotes SLOW"], "the queued subscriber reached no dial");
}

/// **The cap's refusal says plainly which lanes the reaper frees**: an epic past the cap is refused while the cap's
/// lanes are open, and the words name that only a symbol no account admitted is reaped, an admitted one
/// staying until its engine stops or the node restarts.
#[test]
fn the_cap_refusal_says_an_admitted_lane_stays_until_the_engine_stops_or_the_node_restarts() {
    let (uncapped, _, _) = feed();
    let capped = uncapped.with_lane_cap(1);
    let watcher = capped.watcher();
    watcher.subscribe_ticks("CS.D.AAA.MINI.IP").expect("first");
    let err = watcher.subscribe_ticks("CS.D.BBB.MINI.IP").expect_err("past the cap");
    let words = format!("{err:?}");
    assert!(words.contains("at most 1 extra quote lanes"), "{words}");
    assert!(words.contains("no account admitted"), "{words}");
    assert!(words.contains("engine stops or the node restarts"), "{words}");
}

// ---------------------------------------------------------------------------------------------
// A NEW OANDA pair whose pricing stream is silent: the REST first price (the bridge's
// `market_feed/seed.rs`, served by the gatewayhub's feed) is what the door's price wait reads
// ---------------------------------------------------------------------------------------------

/// The gatewayhub side of a new OANDA pair as the door sees it through the datahub: opening the quote
/// lane starts a pricing stream that NEVER delivers (the hung open of the evidence) and, beside it, the
/// REST first price, which lands `after` later carrying the VENUE's own time (seconds in the past).
/// Nothing else ticks. The bridge cannot be linked here (the tradehub links no bridge), so the seed is
/// what the bridge's loopback tests pin, delivered through the same `DataClientSink` seam.
struct SilentStreamWithSeed {
    sink: Arc<dyn DataClientSink>,
    seed: TickQuote,
    after: std::time::Duration,
    next: u64,
}

impl DataClient for SilentStreamWithSeed {
    fn subscribe_bars(
        &mut self,
        _: vike_marketdata::Symbol,
        _: vike_marketdata::interval::BarInterval,
    ) -> Result<DataClientSubscriptionId, DataClientError> {
        unreachable!("the door subscribes quotes only")
    }
    fn subscribe_quotes(&mut self, s: Symbol) -> Result<DataClientSubscriptionId, DataClientError> {
        let (sink, seed, after) = (Arc::clone(&self.sink), self.seed.clone(), self.after);
        let key = vike_model::InstrumentKey { venue: SEEDED_VENUE, symbol: s };
        std::thread::spawn(move || {
            std::thread::sleep(after);
            sink.quote(key, seed);
        });
        self.next += 1;
        Ok(DataClientSubscriptionId(self.next))
    }
    fn subscribe_trades(&mut self, _: Symbol) -> Result<DataClientSubscriptionId, DataClientError> {
        unreachable!("the door subscribes quotes only")
    }
    fn subscribe_book(&mut self, _: Symbol) -> Result<DataClientSubscriptionId, DataClientError> {
        unreachable!("the door subscribes quotes only")
    }
    fn unsubscribe(&mut self, _: DataClientSubscriptionId) {}
    fn shutdown(&mut self) {}
}

/// The venue the seed is handed under (a tick names a venue; the tap keys by its word).
const SEEDED_VENUE: vike_model::Venue = vike_model::Venue::Oanda;

/// The door's price source over a feed's watcher: what `TradeLeaseRegistry::price` does for a venue's feed,
/// subscribe on the ask and read the tap, with nothing else around it.
struct WatcherDoor(super::StrategyLaneCexWatcher);

impl crate::server::symbol_admission::SymbolAdmitter for WatcherDoor {
    fn admission(
        &self,
        _: vike_model::accounts::account_keys::AccountRef,
        _: &str,
    ) -> Result<vike_execution::SymbolAdmission, SymbolPropertiesRequestError> {
        unreachable!("the price wait asks for a price only")
    }
    fn price(
        &self,
        route_key: vike_model::accounts::account_keys::AccountRef,
        symbol: &str,
        subscribe: bool,
    ) -> Result<Option<f64>, String> {
        if subscribe {
            self.0.subscribe_ticks(symbol).map_err(|e| format!("{e:?}"))?;
        }
        self.0.door_price(route_key.venue.word(), symbol)
    }
}

impl crate::server::symbol_admission::AccountReadiness for WatcherDoor {
    fn generation(&self, _: vike_model::accounts::account_keys::AccountRef) -> u64 {
        0
    }
}

/// **An order on a NEW OANDA pair, its stream silent and its REST first price landing, is priced
/// without hitting the door's hold.** The tick carries the venue's time five seconds old, and the door
/// accepts it (the tap ages a price from its ARRIVAL, which is why the bridge bounds the seed's own age).
/// The stream's tick, when it comes, replaces it.
#[test]
fn an_order_on_a_new_oanda_pair_with_a_silent_stream_is_priced_by_the_rest_seed_inside_the_hold() {
    use crate::server::symbol_admission::price_wait::{PRICE_WAIT, PriceWait, await_price};
    let quote = |bid: f64, ask: f64, age_ms: i64| TickQuote {
        timestamp: vike_model::now_ms() - age_ms,
        local_timestamp: 0,
        bid,
        ask,
        bid_size: 0.0,
        ask_size: 0.0,
        symbol: Default::default(),
    };
    let seed = quote(146.50, 146.52, 5_000);
    let tap = Arc::new(PriceTap::default());
    let idle = Arc::new(NoopSink) as Arc<dyn DataClientSink>;
    let sink =
        Arc::new(DataClientSinkPriceTap::new(idle, Arc::clone(&tap))) as Arc<dyn DataClientSink>;
    let dial = SilentStreamWithSeed {
        sink: Arc::clone(&sink),
        seed: seed.clone(),
        after: std::time::Duration::from_millis(300),
        next: 0,
    };
    let feed = StrategyLanesLive::Oanda(StrategyLaneQuote::new(
        DataClientTracking::new(Box::new(dial)),
        tap,
    ));
    let watcher = feed.price_watcher().expect("oanda's feed hands out a price watcher");
    let wait = PriceWait { route_key: vike_execution::testing::account_key("oanda#1") };

    let started = std::time::Instant::now();
    let px = await_price(&WatcherDoor(watcher.clone()), &wait, "USDJPY")
        .expect("the REST first price prices the order");
    assert_eq!(px, seed.mid());
    assert!(
        started.elapsed() < PRICE_WAIT / 2,
        "the order was held {:?} of the {PRICE_WAIT:?} hold for a silent stream",
        started.elapsed()
    );

    let stream = quote(146.60, 146.62, 0);
    sink.quote(vike_model::InstrumentKey::new(SEEDED_VENUE, "USDJPY"), stream.clone());
    assert_eq!(
        watcher.price(SEEDED_VENUE.word(), "USDJPY"),
        Some(stream.mid()),
        "the stream takes over"
    );
}
