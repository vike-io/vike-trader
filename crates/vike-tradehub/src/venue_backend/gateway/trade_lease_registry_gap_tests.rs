//! An idle price pump under an open venue gap, for the credentialed FX venues' price-only feeds
//! (`feeds/credentialed_price_only.rs`): the reaper closes it and ENDS the gap with it, so the core's link
//! dead-man window for the symbol closes instead of tripping.

use vike_data::{DataClient, DataClientError, DataClientSink, DataClientSubscriptionId};
use vike_model::{StreamLabel, StreamStatus, StreamWord};

use super::*;
use crate::feeds::price_tap::DataClientSinkPriceTap;
use crate::feeds::{DataClientTracking, PriceTap, StrategyLaneQuote};
use vike_marketdata::Symbol;
use vike_model::InstrumentKey;

/// A scripted dial: it records the quote lanes the feed opens and closes, and fails nothing.
struct Lanes(Arc<Mutex<Vec<String>>>, u64);

impl DataClient for Lanes {
    fn subscribe_bars(
        &mut self,
        _: vike_marketdata::Symbol,
        _: vike_marketdata::interval::BarInterval,
    ) -> Result<DataClientSubscriptionId, DataClientError> {
        unreachable!("the door subscribes quotes only")
    }
    fn subscribe_quotes(
        &mut self,
        symbol: Symbol,
    ) -> Result<DataClientSubscriptionId, DataClientError> {
        let symbol = symbol.as_str();
        self.1 += 1;
        self.0.lock().unwrap().push(format!("quotes {symbol}"));
        Ok(DataClientSubscriptionId(self.1))
    }
    fn subscribe_trades(&mut self, _: Symbol) -> Result<DataClientSubscriptionId, DataClientError> {
        unreachable!("the door subscribes quotes only")
    }
    fn subscribe_book(&mut self, _: Symbol) -> Result<DataClientSubscriptionId, DataClientError> {
        unreachable!("the door subscribes quotes only")
    }
    fn unsubscribe(&mut self, id: DataClientSubscriptionId) {
        self.0.lock().unwrap().push(format!("unsubscribe {}", id.0));
    }
    fn shutdown(&mut self) {}
}

/// The core's side of the tap: every `stream_status` it was handed, as `(symbol, stream, status)`.
#[derive(Default)]
struct CoreStatuses(Mutex<Vec<(String, String, StreamStatus)>>);

impl DataClientSink for CoreStatuses {
    fn seed_bars(&self, _: vike_model::SeriesKey, _: Vec<vike_marketdata::Bar>) {}
    fn close_bar(&self, _: vike_model::SeriesKey, _: vike_marketdata::Bar) {}
    fn forming_bar(&self, _: vike_model::SeriesKey, _: vike_marketdata::Bar) {}
    fn mark_tick(&self, _: InstrumentKey, _: f64, _: i64) {}
    fn quote(&self, _: InstrumentKey, _: vike_marketdata::TickQuote) {}
    fn trade(&self, _: InstrumentKey, _: vike_marketdata::TickTrade) {}
    fn book(&self, _: InstrumentKey, _: Arc<vike_marketdata::L2Book>) {}
    fn stream_status(&self, _: &str, symbol: &str, stream: StreamWord, status: StreamStatus) {
        self.0.lock().unwrap().push((symbol.to_string(), stream.to_string(), status));
    }
}

fn key(venue: &str, symbol: &str) -> (Venue, Symbol) {
    (Venue::from_word(venue).expect("a venue's word"), Symbol::new(symbol))
}

fn entry(facts: &TradeLeaseRegistry, venue: &str, symbol: &str) -> Option<Sub> {
    facts.watched.lock().unwrap().get(&key(venue, symbol)).copied()
}

/// What [`idle_pump_under_a_gap`] builds.
struct IdlePump {
    facts: TradeLeaseRegistry,
    /// Kept alive: the feed owns the dial the lane was opened on.
    feed: StrategyLaneQuote,
    tap: Arc<PriceTap>,
    /// The dial's log: the lanes opened and closed.
    log: Arc<Mutex<Vec<String>>>,
    /// What the core was told: the `GapStart` that opened the gap, then whatever closed it.
    core: Arc<CoreStatuses>,
}

/// A registry whose `venue` has a price feed (at most `cap` extra lanes) with `symbol`'s quote lane open and a
/// VENUE-source gap open on it (a stream whose dial keeps failing: `GapStart` from every refused open, never a
/// `Live`) that the CORE was told about through the tap's sink, and the door's entry for it idle since long
/// enough to be reaped.
fn idle_pump_under_a_gap(venue: &str, symbol: &str, cap: usize) -> IdlePump {
    let log = Arc::new(Mutex::new(Vec::new()));
    let core = Arc::new(CoreStatuses::default());
    let tap = Arc::new(PriceTap::default());
    let sink =
        DataClientSinkPriceTap::new(Arc::clone(&core) as Arc<dyn DataClientSink>, Arc::clone(&tap));
    let feed = StrategyLaneQuote::new(
        DataClientTracking::new(Box::new(Lanes(Arc::clone(&log), 0))),
        Arc::clone(&tap),
    )
    .with_lane_cap(cap);
    let watcher = feed.watcher();
    watcher.subscribe_ticks(symbol).expect("the lane opens");
    sink.stream_status(
        venue,
        symbol,
        StreamWord::Lane(StreamLabel::Quotes),
        StreamStatus::GapStart { at_timestamp_ms: 1 },
    );
    assert!(watcher.gap_open(venue, symbol));
    let facts = TradeLeaseRegistry::default();
    facts.bind_prices(HashMap::from([(venue.to_string(), watcher)]));
    let long_ago = Instant::now().checked_sub(IDLE_TTL + Duration::from_secs(1)).unwrap();
    facts.watched.lock().unwrap().insert(key(venue, symbol), Sub::Idle(long_ago));
    IdlePump { facts, feed, tap, log, core }
}

/// **An epic whose Lightstreamer session cannot connect does not keep one of ig's four lanes for ever.** The
/// reaper closes the idle pump, the lane is unsubscribed (its redials stop and its IG login is given back), the
/// gap is ended and the tap forgets it, and the freed lane lets the next epic open. Held by the gap, a mistyped
/// epic would have starved the price-only feed of its capped lanes.
#[test]
fn an_idle_ig_lane_under_a_gap_is_reaped_and_its_place_is_given_back() {
    let IdlePump { facts, feed, tap, log, .. } =
        idle_pump_under_a_gap("ig", "CS.D.EURUSD.MINI.IP", 1);
    let watcher = feed.watcher();
    assert!(
        watcher.subscribe_ticks("CS.D.GBPUSD.MINI.IP").is_err(),
        "the only lane is held until the reaper frees it"
    );
    assert_eq!(facts.close_idle_pumps(), 1, "the place was freed");
    assert_eq!(entry(&facts, "ig", "CS.D.EURUSD.MINI.IP"), None);
    assert_eq!(
        *log.lock().unwrap(),
        ["quotes CS.D.EURUSD.MINI.IP".to_string(), "unsubscribe 1".to_string()],
        "the lane was closed, so the session stops redialling"
    );
    assert!(!tap.gap_open("ig", "CS.D.EURUSD.MINI.IP"), "a re-subscribe starts clean");
    watcher.subscribe_ticks("CS.D.GBPUSD.MINI.IP").expect("the freed lane is reusable");
}

/// **An ADMITTED epic's lane is the engine's, never the reaper's, and the cap's refusal says so**: the lane of
/// an epic an account admitted prices that engine's position, so `close_idle_pumps` leaves it open (the node
/// cannot see from here that the engine holds no order and no position) and it keeps its place under ig's four
/// until the account's engine stops (`engine_stopped` hands the epic to the reaper) or the node restarts.
#[test]
fn an_admitted_ig_lane_keeps_its_place_until_its_engine_stops() {
    let epic = "CS.D.EURUSD.MINI.IP";
    let IdlePump { facts, feed, log, core, .. } = idle_pump_under_a_gap("ig", epic, 1);
    facts.set_idle_ttl(Duration::ZERO);
    let watcher = feed.watcher();
    facts.admitted(vike_execution::testing::account_key("ig"), epic);
    assert_eq!(entry(&facts, "ig", epic), None, "an admitted epic is not the door's to count");
    assert_eq!(facts.close_idle_pumps(), 0, "nothing idle to reap");
    let err = watcher.subscribe_ticks("CS.D.GBPUSD.MINI.IP").expect_err("the cap");
    assert!(
        format!("{err:?}").contains("engine stops or the node restarts"),
        "the words promise only what happens: {err:?}"
    );
    assert_eq!(*log.lock().unwrap(), ["quotes CS.D.EURUSD.MINI.IP".to_string()]);
    assert_eq!(
        core.0.lock().unwrap().len(),
        1,
        "the admitted epic's gap is still the core's to hear"
    );

    facts.engine_stopped(vike_execution::testing::account_key("ig"));
    assert_eq!(facts.close_idle_pumps(), 1, "the stopped engine's epic is the reaper's again");
    watcher.subscribe_ticks("CS.D.GBPUSD.MINI.IP").expect("the lane was freed");
}

/// **A venue the dead-man ARMS gets its pump closed under a gap too, and the core's window closes with it**
/// (A55): ctrader's row is `Inert`, which `DeadManLinkDisclosure::StrategyLinkOnly` arms for the two hub links, so
/// the core holds a link dead-man window for an open gap, and a window that nobody closes trips after its grace
/// (cancel and a HALT of the venue). The reaper used to keep such a pump for as long as the gap stayed open, which
/// held one of the node's [`MAX_WATCHED`] places for ever; now it closes the pump and says `Live` for the symbol,
/// on the stream that opened the gap, so the window closes.
#[test]
fn an_idle_ctrader_pump_under_a_gap_is_closed_and_its_dead_man_window_with_it() {
    let IdlePump { facts, tap, log, core, .. } = idle_pump_under_a_gap("ctrader", "GBPUSD", 8);
    assert_eq!(
        *core.0.lock().unwrap(),
        [(
            "GBPUSD".to_string(),
            "quotes".to_string(),
            StreamStatus::GapStart { at_timestamp_ms: 1 }
        )],
        "the core holds the window the gap opened"
    );

    assert_eq!(facts.close_idle_pumps(), 1, "the place was freed");
    assert_eq!(entry(&facts, "ctrader", "GBPUSD"), None);
    assert_eq!(
        *log.lock().unwrap(),
        ["quotes GBPUSD".to_string(), "unsubscribe 1".to_string()],
        "the lane was closed"
    );
    assert!(!tap.gap_open("ctrader", "GBPUSD"));
    assert_eq!(
        core.0.lock().unwrap()[1..],
        [(
            "GBPUSD".to_string(),
            "quotes".to_string(),
            StreamStatus::Live { gap_started_timestamp_ms: Some(1) }
        )],
        "the core was told the stream is over: its window closes instead of tripping"
    );
}

/// **The door's word on a price lane in a gap names the venue by its word** (pinned on the text keys, before theme 2's
/// t2-th2 typed them).
#[test]
fn pinned_a_lane_in_a_gap_is_said_with_the_venues_word() {
    let IdlePump { facts, .. } = idle_pump_under_a_gap("ig", "CS.D.EURUSD.MINI.IP", 1);
    let why = facts
        .lane_verdict(vike_execution::testing::account_key("ig"), "CS.D.EURUSD.MINI.IP")
        .expect("the lane is in a gap");
    assert!(
        why.starts_with("its price stream is DOWN (ig's stream for it has been in a gap for "),
        "{why}"
    );
    assert!(
        why.ends_with(
            " s: the venue refused the subscription or dropped the connection; the gatewayhub's log has the \
             venue's words)"
        ),
        "{why}"
    );
}
