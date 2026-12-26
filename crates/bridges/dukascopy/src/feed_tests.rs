//! `crate::feed`' tests: the judgement of a tick, the spelling, the wants and their replay across sidecars, the
//! refusals in words, the engine's cap with the readers' places counted, the reader's isolation (a stalled holder never
//! reaches it), the sidecar's answers to a subscribe, the silence warning, and the two constants held equal to the Java
//! twin. The bus is driven through the process's kind of engine (`crate::test_support::engine_over`) and a session's
//! client of it, as the gatewayhub's stream drives it.

use std::collections::HashMap;
use std::sync::atomic::AtomicUsize;
use std::sync::mpsc;

use vike_bridge_core::data_client::bus::client::DataClientBusClient;
use vike_data::{DataClient, DataClientSink, DataClientSubscriptionId, RecordingSink};
use vike_log::capture::captured;
use vike_marketdata::{Bar, TickTrade};
use vike_model::{InstrumentKey, SeriesKey};

use crate::test_support::{Wire, engine_over, hold_kept_list_for_tests};

use super::*;
use vike_log::poll::wait_for;

const NOW: i64 = 1_760_000_000_000;

/// A jar of the release before the answers: it ticks and does not answer a `subscribe`.
fn ticks_only() -> Vec<String> {
    vec![FEATURE_TICKS.to_string()]
}

/// A jar that ticks and answers every symbol of a `subscribe`.
fn ticks_and_acks() -> Vec<String> {
    vec![FEATURE_TICKS.to_string(), FEATURE_TICK_ACKS.to_string()]
}

/// How long a wait in this file allows before `vike_log::poll::wait_for` fails it.
const WAIT_FOR: Duration = Duration::from_secs(10);

/// A bus whose clocks are the test's.
fn tuned(ack_ms: u64, silent_ms: u64, check_ms: u64) -> Arc<QuoteBus> {
    QuoteBus::tuned(Tuning {
        ack_wait: Duration::from_millis(ack_ms),
        silent_after: Duration::from_millis(silent_ms),
        check_every: Duration::from_millis(check_ms),
        ..Tuning::PRODUCTION
    })
}

/// The `subscribe` line the sidecar is sent for `symbols` (`quotes_rate_tests` reads it too).
pub(super) fn subscribe(symbols: &[&str]) -> String {
    encode_line(&SidecarCommand::Subscribe {
        symbols: symbols.iter().map(|s| (*s).to_string()).collect(),
    })
}

/// The `unsubscribe` line the sidecar is sent for `symbols`.
pub(super) fn unsubscribe(symbols: &[&str]) -> String {
    encode_line(&SidecarCommand::Unsubscribe {
        symbols: symbols.iter().map(|s| (*s).to_string()).collect(),
    })
}

/// The refusal a subscription answered (`Err` of a subscribe the venue refused).
fn refused(why: DataClientError) -> CarriedRefusal {
    match why {
        DataClientError::Subscribe(refusal) => refusal,
        other => panic!("not a subscribe refusal: {other}"),
    }
}

/// A bus with a sidecar attached, the engine borrowing it, and a session's client of the engine collecting what it is
/// handed; the kept list is held, so a user name finds its wire (`EURUSD` is `EURUSD`, `XAUUSD` is `XAUUSD`).
struct Rig {
    bus: Arc<QuoteBus>,
    wire: Arc<Wire>,
    sidecar: u64,
    engine: Arc<DataClientBusEngine<DukascopyPrices>>,
    stream: DataClientBusClient<DukascopyPrices>,
    sink: Arc<RecordingSink>,
    held: HashMap<String, Vec<DataClientSubscriptionId>>,
}

impl Rig {
    /// One more holder of `symbol`'s quotes.
    fn want(&mut self, symbol: &str) -> Result<(), DataClientError> {
        let id = self.stream.subscribe_quotes(Symbol::new(symbol))?;
        self.held.entry(symbol.to_string()).or_default().push(id);
        Ok(())
    }

    /// Every holder of `symbol` lets go (a symbol not held is a no-op).
    fn unwant(&mut self, symbol: &str) {
        for id in self.held.remove(symbol).unwrap_or_default() {
            self.stream.unsubscribe(id);
        }
    }

    /// The quotes the client was handed: `(symbol, quote)`.
    fn got(&self) -> Vec<(String, TickQuote)> {
        self.sink.quotes().into_iter().map(|(_, symbol, quote)| (symbol, quote)).collect()
    }
}

fn rig_on(bus: Arc<QuoteBus>, features: &[String]) -> Rig {
    hold_kept_list_for_tests();
    let wire = Arc::new(Wire::default());
    let sidecar = bus.attach(Arc::clone(&wire) as Arc<dyn LinePort>, features);
    let engine = engine_over(&bus);
    let sink = Arc::new(RecordingSink::default());
    let stream = DataClientBusClient::new(
        Arc::clone(&engine),
        Arc::clone(&sink) as Arc<dyn DataClientSink>,
        || {},
    );
    Rig { bus, wire, sidecar, engine, stream, sink, held: HashMap::new() }
}

fn rig() -> Rig {
    rig_on(QuoteBus::new(), &ticks_only())
}

// ---- the judgement of a tick ---------------------------------------------------------------------

#[test]
fn a_current_two_sided_tick_is_a_quote_and_every_other_kind_is_named() {
    let ok = accept("EURUSD", 1.1, 1.1002, NOW - 40, NOW).expect("a quote");
    assert_eq!(
        ok,
        PriceTick { symbol: "EURUSD".into(), bid: 1.1, ask: 1.1002, timestamp: NOW - 40 }
    );
    // a locked market (ask == bid) is still a quote
    assert!(accept("EURUSD", 1.1, 1.1, NOW, NOW).is_ok());

    for (bid, ask) in [
        (0.0, 1.1),
        (1.1, 0.0),
        (-1.1, 1.1),
        (f64::NAN, 1.1),
        (1.1, f64::NAN),
        (1.1, f64::INFINITY),
        (f64::NEG_INFINITY, 1.1),
    ] {
        assert_eq!(accept("EURUSD", bid, ask, NOW, NOW), Err(TickRefusal::OneSided), "{bid} {ask}");
    }
    assert_eq!(accept("EURUSD", 1.2, 1.1, NOW, NOW), Err(TickRefusal::Crossed));
    assert_eq!(accept("EURUSD", 1.1, 1.2, 0, NOW), Err(TickRefusal::NoTime));
    assert_eq!(accept("EURUSD", 1.1, 1.2, -5, NOW), Err(TickRefusal::NoTime));
}

/// The age bound is symmetric and inclusive: ten seconds either way is a quote, one millisecond more is not.
#[test]
fn the_age_bound_is_ten_seconds_either_way() {
    assert_eq!(MAX_TICK_AGE_MS, 10_000);
    assert!(accept("EURUSD", 1.1, 1.2, NOW - MAX_TICK_AGE_MS, NOW).is_ok());
    assert_eq!(accept("EURUSD", 1.1, 1.2, NOW - MAX_TICK_AGE_MS - 1, NOW), Err(TickRefusal::Stale));
    assert!(accept("EURUSD", 1.1, 1.2, NOW + MAX_TICK_AGE_MS, NOW).is_ok());
    assert_eq!(
        accept("EURUSD", 1.1, 1.2, NOW + MAX_TICK_AGE_MS + 1, NOW),
        Err(TickRefusal::FromTheFuture)
    );
    // extreme clocks do not overflow
    assert_eq!(accept("EURUSD", 1.1, 1.2, 1, i64::MAX), Err(TickRefusal::Stale));
    assert_eq!(accept("EURUSD", 1.1, 1.2, i64::MAX, i64::MIN), Err(TickRefusal::FromTheFuture));
    // every refusal has words
    for why in [
        TickRefusal::OneSided,
        TickRefusal::Crossed,
        TickRefusal::NoTime,
        TickRefusal::Stale,
        TickRefusal::FromTheFuture,
    ] {
        assert!(why.to_string().len() > 20, "{why:?}");
    }
}

/// **A stamp in another unit than milliseconds is refused, whichever way the unit is wrong** (`ITick.getTime()` has
/// no documented unit): seconds are behind this box's clock by decades, microseconds and nanoseconds ahead of it by
/// a factor of a thousand and a million, so none is a quote, none reaches a holder and none is kept as a rate.
#[test]
fn a_stamp_in_another_unit_than_milliseconds_is_never_a_quote_or_a_rate() {
    let seconds = NOW / 1_000;
    let micros = NOW * 1_000;
    let nanos = NOW * 1_000_000;
    assert_eq!(accept("EURUSD", 1.1, 1.2, seconds, NOW), Err(TickRefusal::Stale));
    assert_eq!(accept("EURUSD", 1.1, 1.2, micros, NOW), Err(TickRefusal::FromTheFuture));
    assert_eq!(accept("EURUSD", 1.1, 1.2, nanos, NOW), Err(TickRefusal::FromTheFuture));
    // the words name the unit, so the operator reads the cause and not "a skewed clock"
    assert!(TickRefusal::Stale.to_string().contains("seconds instead of milliseconds"));
    assert!(TickRefusal::FromTheFuture.to_string().contains("microseconds or nanoseconds"));

    // through the bus: all three are counted as refused and none is forwarded or kept for the rate reader
    let mut r = rig();
    r.want("EURUSD").expect("wanted");
    for stamp in [seconds, micros, nanos] {
        r.bus.deliver("EURUSD", 1.1, 1.1002, stamp, NOW);
    }
    assert_eq!(r.bus.state().dropped, 3, "the three mis-scaled ticks are counted");
    assert!(r.got().is_empty(), "none reached a holder");
    assert!(!r.bus.state().last.contains_key("EURUSD"), "none is kept as the freshest tick");
    // a stamp in milliseconds right after them is a quote as ever
    r.bus.deliver("EURUSD", 1.1, 1.1002, NOW - 5, NOW);
    wait_for(WAIT_FOR, "the one quote", || !r.got().is_empty());
    assert_eq!(r.got()[0].1.timestamp, NOW - 5);
}

/// **A pair that could not be SUBSCRIBED is told from one that was subscribed and sent no tick**
/// ([`FreshTickError::NotSubscribed`], what the gatewayhub says once an hour): no free place (the engine holds all
/// eight), a sidecar whose pipe closed, and a quiet market are three answers of `fresh_tick`, and only the first two
/// are "not subscribed", by their variant.
#[test]
fn a_pair_that_could_not_be_subscribed_is_told_from_one_that_sent_no_tick() {
    let mut r = rig();
    for symbol in ["EURUSD", "GBPUSD", "AUDUSD", "NZDUSD", "USDCHF", "EURGBP", "EURJPY", "GBPJPY"] {
        r.want(symbol).expect("a place");
    }
    let why = r.bus.fresh_tick("USDCAD", Duration::from_millis(5)).expect_err("no place");
    let usdcad = || "USDCAD".to_string();
    assert_eq!(
        why,
        FreshTickError::NotSubscribed(RefusalDukascopyPriceLane::AtMostPriced {
            max: DUKASCOPY.max_streams,
            symbol: usdcad()
        })
    );

    let quiet = rig();
    let why = quiet.bus.fresh_tick("USDCAD", Duration::from_millis(30)).expect_err("no tick");
    assert_eq!(
        why,
        FreshTickError::NoTick(RefusalDukascopyPriceLane::NoTickInTime {
            symbol: usdcad(),
            millis: 30
        })
    );

    let gone = rig();
    gone.wire.closed.store(true, Ordering::SeqCst);
    let why = gone.bus.fresh_tick("USDCAD", Duration::from_millis(5)).expect_err("a closed pipe");
    assert_eq!(
        why,
        FreshTickError::NotSubscribed(RefusalDukascopyPriceLane::SidecarGone { symbol: usdcad() })
    );
}

// ---- wants: the refusals in words, the cap, the wire ----------------------------------------------

#[test]
fn a_want_with_no_sidecar_is_refused_in_words_and_subscribes_nothing() {
    let mut r = rig();
    r.bus.detach(r.sidecar);
    let why = refused(r.want("EURUSD").expect_err("nothing is attached"));
    let no_sidecar =
        RefusalDukascopyPriceLane::NoSidecar { symbol: "EURUSD".to_string(), purpose: "priced" };
    assert!(
        no_sidecar.template().contains("never starts one"),
        "the lane must say it starts no login"
    );
    assert_eq!(why, no_sidecar.carried());
    assert!(r.bus.state().wanted.is_empty());
    assert!(r.engine.connections().is_empty(), "a refused subscription is held by nobody");
}

#[test]
fn a_jar_that_announced_no_ticks_is_refused_and_written_nothing() {
    let mut r = rig_on(QuoteBus::new(), &[]);
    let why = refused(r.want("EURUSD").expect_err("an old jar"));
    let predates = RefusalDukascopyPriceLane::JarPredatesTicks {
        symbol: "EURUSD".to_string(),
        purpose: "priced",
    };
    assert_eq!(why, predates.carried());
    assert!(r.wire.lines().is_empty(), "an old jar is never written a command it would not answer");
}

/// **The reading behind dukascopy's `Shared` row** (`crates/vike-datahub/src/feeds/venues.rs`'s
/// `EXPLICIT_SHARING`): releasing one key is one `unsubscribe` of that symbol. Another symbol keeps ticking, and a pair
/// the rate reader also holds stays subscribed (`feed_rate_tests.rs`'s
/// `a_pair_the_rate_reader_holds_survives_the_consumer_letting_go`).
#[test]
fn releasing_one_want_stops_that_symbol_and_nothing_else() {
    let mut r = rig();
    r.want("EURUSD").expect("subscribed");
    r.want("GBPUSD").expect("subscribed");
    r.unwant("EURUSD");
    assert_eq!(
        r.wire.lines(),
        [subscribe(&["EURUSD"]), subscribe(&["GBPUSD"]), unsubscribe(&["EURUSD"])]
    );

    r.bus.deliver("EURUSD", 1.1, 1.1002, NOW, NOW);
    r.bus.deliver("GBPUSD", 1.3, 1.3002, NOW, NOW);
    wait_for(WAIT_FOR, "the other symbol's tick", || !r.got().is_empty());
    assert_eq!(r.got().iter().map(|(s, _)| s.as_str()).collect::<Vec<_>>(), ["GBPUSD"]);
}

/// **The price lane starts no process.** It holds a pipe the exec client attached: a box with no sidecar is
/// a refusal in words, never a second JVM on one platform cache (`crate::adapter`'s one-sidecar rule).
#[test]
fn the_price_lane_holds_a_pipe_and_starts_no_process() {
    let source = include_str!("feed.rs");
    let code = &source[..source.find("#[cfg(test)]").expect("the test modules' declaration")];
    for word in ["std::process", "Stdio", "Child"] {
        assert!(!code.contains(word), "`quotes.rs` names `{word}`");
    }
}

/// One `subscribe` per symbol however many hold it, one `unsubscribe` when its last holder leaves, and the bus speaks
/// the wire as the engine hands it (the kept row's: decision 0290), a CFD's the SDK's slashed name.
#[test]
fn a_want_writes_one_subscribe_and_is_idempotent_and_an_unwant_writes_one_unsubscribe() {
    let mut r = rig();
    r.want("EURUSD").expect("subscribed");
    r.want("EURUSD").expect("a second holder");
    r.want("XAUUSD").expect("a second pair");
    assert_eq!(r.wire.lines(), [subscribe(&["EURUSD"]), subscribe(&["XAUUSD"])]);
    r.unwant("EURUSD");
    r.unwant("EURUSD"); // already stopped: no second line
    r.unwant("GBPUSD"); // never asked
    assert_eq!(r.wire.lines().last(), Some(&unsubscribe(&["EURUSD"])));
    assert_eq!(r.wire.lines().len(), 3);
    r.want("EURUSD").expect("again");
    r.want("AAPL.CFD").expect("a share CFD, by its user name");
    assert_eq!(
        r.wire.lines()[3..],
        [subscribe(&["EURUSD"]), subscribe(&["AAPL.US/USD"])],
        "the wire carries the sidecar's spelling"
    );
    // the bus's own seam takes the wire as it is handed it
    r.bus.want(Symbol::new("COPPER.CMD/USD"), "COPPER.CMD/USD").expect("a CFD's slashed name");
    assert_eq!(r.wire.lines().last(), Some(&subscribe(&["COPPER.CMD/USD"])));
}

/// **The cap is the engine's, at the row's number**: the ninth symbol is refused as a cap naming the eight
/// (`bridge.market_data.symbols_full`) and is never written, and a freed place is usable.
#[test]
fn the_cap_bounds_the_symbols_priced_at_once_and_a_freed_place_is_usable() {
    let mut r = rig();
    let pairs = ["EURUSD", "GBPUSD", "AUDUSD", "NZDUSD", "USDJPY", "USDCAD", "USDCHF", "EURGBP"];
    assert_eq!(pairs.len(), DUKASCOPY.max_streams);
    for p in pairs {
        r.want(p).expect(p);
    }
    let why = r.want("EURJPY").expect_err("past the cap");
    let DataClientError::Cap(why) = why else { panic!("a cap: {why:?}") };
    assert!(why.text().contains("(8)") && why.text().contains("EURJPY"), "{why}");
    assert_eq!(r.wire.lines().len(), 8, "the refused ninth was not written");
    r.unwant("EURUSD");
    r.want("EURJPY").expect("the freed place");
}

/// **The rate and terms readers' places count toward the cap while a lookup waits on them** (`places_in_use`): a place
/// a lookup cannot give up now is no place for the engine either, and one it can give up yields to the engine.
#[test]
fn a_place_a_waiting_lookup_holds_counts_toward_the_cap_and_an_idle_one_yields() {
    let mut r = rig();
    for p in ["EURUSD", "GBPUSD", "AUDUSD", "NZDUSD", "USDJPY", "USDCAD", "USDCHF"] {
        r.want(p).expect(p);
    }
    r.bus.state().rated.insert("EURJPY".to_string(), Rated { asked: Instant::now(), waiting: 1 });
    assert_eq!(r.bus.places_in_use(), 1);
    let why = r.want("EURGBP").expect_err("the eighth place is the lookup's");
    assert!(matches!(why, DataClientError::Cap(_)), "{why:?}");

    r.bus.state().rated.get_mut("EURJPY").expect("rated").waiting = 0;
    assert_eq!(r.bus.places_in_use(), 0, "an idle conversion pair can yield");
    r.want("EURGBP").expect("the idle pair yields its place");
    assert!(!r.bus.state().rated.contains_key("EURJPY"), "given back to the sidecar");
    assert!(r.wire.lines().contains(&unsubscribe(&["EURJPY"])));
}

// ---- the wire dies, the sidecar changes -----------------------------------------------------------

#[test]
fn a_closed_pipe_refuses_the_want_detaches_the_sidecar_and_keeps_no_phantom_want() {
    let mut r = rig();
    r.wire.closed.store(true, Ordering::SeqCst);
    let why = refused(r.want("EURUSD").expect_err("the pipe is closed"));
    assert_eq!(
        why,
        RefusalDukascopyPriceLane::SidecarGone { symbol: "EURUSD".to_string() }.carried()
    );
    assert!(r.bus.state().wanted.is_empty(), "a symbol nothing serves is not held");
    let again = refused(r.want("EURUSD").expect_err("detached"));
    let no_sidecar =
        RefusalDukascopyPriceLane::NoSidecar { symbol: "EURUSD".to_string(), purpose: "priced" };
    assert_eq!(again, no_sidecar.carried());
}

/// The wants outlive a sidecar: the next one that attaches is told to quote them, in one line.
#[test]
fn the_wants_are_replayed_to_the_next_sidecar() {
    let mut r = rig();
    r.want("EURUSD").expect("a");
    r.want("XAUUSD").expect("b");
    r.bus.detach(r.sidecar);
    assert!(r.want("GBPUSD").is_err(), "between sidecars a want is refused");
    assert_eq!(r.bus.state().wanted.len(), 2, "...and the held wants stand");

    let next = Arc::new(Wire::default());
    r.bus.attach(Arc::clone(&next) as Arc<dyn LinePort>, &ticks_only());
    assert_eq!(next.lines(), [subscribe(&["EURUSD", "XAUUSD"])]);
    // a stale detach (the old reader's EOF arriving late) does not take the new sidecar away
    r.bus.detach(r.sidecar);
    r.want("GBPUSD").expect("the new sidecar is still attached");
    // and a replayed want's ticks reach its holders again
    r.bus.deliver("EURUSD", 1.1, 1.1002, NOW, NOW);
    wait_for(WAIT_FOR, "the replayed want's tick", || !r.got().is_empty());
}

#[test]
fn a_replay_to_a_dead_sidecar_detaches_it() {
    let mut r = rig();
    r.want("EURUSD").expect("a");
    r.bus.detach(r.sidecar);
    let dead = Arc::new(Wire::default());
    dead.closed.store(true, Ordering::SeqCst);
    r.bus.attach(Arc::clone(&dead) as Arc<dyn LinePort>, &ticks_only());
    assert!(r.want("GBPUSD").is_err());
}

// ---- ticks ---------------------------------------------------------------------------------------

/// Only an accepted tick of a wanted symbol reaches a holder, keyed by the user name it was held by and labelled
/// real-time ahead of it; a refused tick of a wanted symbol is counted, one no longer wanted is not.
#[test]
fn only_an_accepted_tick_of_a_wanted_symbol_reaches_a_holder() {
    let mut r = rig();
    r.want("EURUSD").expect("wanted");
    r.bus.deliver("EURUSD", 1.1, 1.1002, NOW - 5, NOW);
    r.bus.deliver("GBPUSD", 1.3, 1.3002, NOW - 5, NOW); // not wanted
    r.bus.deliver("EURUSD", 0.0, 1.1002, NOW - 5, NOW); // one-sided
    r.bus.deliver("EURUSD", 1.1, 1.1002, NOW - 60_000, NOW); // a cached tick
    r.bus.deliver("EURUSD", 1.1, 1.1002, 0, NOW); // no time
    wait_for(WAIT_FOR, "the one quote", || !r.got().is_empty());
    let got = r.got();
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!(
        (got[0].0.as_str(), got[0].1.bid, got[0].1.ask, got[0].1.timestamp),
        ("EURUSD", 1.1, 1.1002, NOW - 5)
    );
    assert_eq!(r.sink.calls()[0], "data_delay:dukascopy:EURUSD:quotes:RealTime", "labelled first");
    assert_eq!(r.bus.state().dropped, 3, "the three refused ticks of a wanted symbol are counted");

    r.unwant("EURUSD");
    r.bus.deliver("EURUSD", 1.1, 1.1002, NOW - 5, NOW); // the unsubscribe still in flight
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(r.got().len(), 1, "a symbol no longer wanted is not forwarded");
    assert_eq!(r.bus.state().dropped, 3, "...and is not counted as a fault");
}

/// Dropping a session's client lets every one of its wants go; the next client starts clean.
#[test]
fn a_client_that_shuts_down_stops_every_want_and_the_next_client_starts_clean() {
    let mut r = rig();
    r.want("EURUSD").expect("a");
    r.want("GBPUSD").expect("b");
    r.stream.shutdown();
    let lines = r.wire.lines();
    assert!(
        lines.ends_with(&[unsubscribe(&["EURUSD"]), unsubscribe(&["GBPUSD"])])
            || lines.ends_with(&[unsubscribe(&["GBPUSD"]), unsubscribe(&["EURUSD"])]),
        "{lines:?}"
    );
    assert!(r.bus.state().wanted.is_empty());
    let mut next =
        DataClientBusClient::new(Arc::clone(&r.engine), Arc::new(RecordingSink::default()), || {});
    next.subscribe_quotes(Symbol::new("EURUSD")).expect("starts clean");
}

/// A sink that holds every quote until the test lets go.
struct Stalled {
    gate: Mutex<mpsc::Receiver<()>>,
    handled: Arc<AtomicUsize>,
}

impl DataClientSink for Stalled {
    fn seed_bars(&self, _: SeriesKey, _: Vec<Bar>) {}
    fn close_bar(&self, _: SeriesKey, _: Bar) {}
    fn forming_bar(&self, _: SeriesKey, _: Bar) {}
    fn mark_tick(&self, _: InstrumentKey, _: f64, _: i64) {}
    fn quote(&self, _: InstrumentKey, _: TickQuote) {
        // held until the test lets go (a closed gate answers at once, so the drain after it is quick)
        let _ = self.gate.lock().unwrap().recv();
        self.handled.fetch_add(1, Ordering::SeqCst);
    }
    fn trade(&self, _: InstrumentKey, _: TickTrade) {}
    fn book(&self, _: InstrumentKey, _: Arc<L2Book>) {}
}

/// **A holder that stalls never blocks the reader** (the engine's bounded hand-off): `deliver` never waits, the
/// surplus ticks are dropped and counted by the engine, and when the holder wakes it drains what was queued.
#[test]
fn a_stalled_holder_never_blocks_the_reader_and_the_surplus_is_dropped() {
    const SENT: usize = LISTENER_QUEUE * 3;
    hold_kept_list_for_tests();
    let bus = QuoteBus::new();
    let wire = Arc::new(Wire::default());
    bus.attach(Arc::clone(&wire) as Arc<dyn LinePort>, &ticks_only());
    let engine = engine_over(&bus);
    let (release, gate) = mpsc::channel::<()>();
    let handled = Arc::new(AtomicUsize::new(0));
    let sink = Arc::new(Stalled { gate: Mutex::new(gate), handled: Arc::clone(&handled) });
    let mut stream = DataClientBusClient::new(Arc::clone(&engine), sink, || {});
    stream.subscribe_quotes(Symbol::new("EURUSD")).expect("wanted");

    let reader_bus = Arc::clone(&bus);
    let (done, finished) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        for _ in 0..SENT {
            let now = vike_model::now_ms();
            reader_bus.deliver("EURUSD", 1.1, 1.1002, now, now);
        }
        let _ = done.send(());
    });
    finished
        .recv_timeout(Duration::from_secs(10))
        .expect("the reader was held up by a stalled holder");

    drop(release);
    wait_for(WAIT_FOR, "the holder to drain the hand-off", || {
        handled.load(Ordering::SeqCst) >= LISTENER_QUEUE
    });
    std::thread::sleep(Duration::from_millis(50));
    assert!(
        handled.load(Ordering::SeqCst) < SENT,
        "the surplus was dropped, not queued without a bound"
    );
}

// ---- the sidecar's answers to a subscribe ----------------------------------------------------------

/// A rig over an ANSWERING sidecar; `ack_ms` is the bus's patience.
fn answering(ack_ms: u64) -> Rig {
    rig_on(tuned(ack_ms, 120_000, 60_000), &ticks_and_acks())
}

/// A subscription of `symbol` on a client of its own, on its own thread (it waits for the sidecar's answer); the
/// result arrives on the channel with the client, which keeps holding what it got.
type Asked = mpsc::Receiver<(DataClientBusClient<DukascopyPrices>, Result<(), DataClientError>)>;

fn ask(r: &Rig, symbol: &'static str) -> Asked {
    let (tx, rx) = mpsc::channel();
    let mut client =
        DataClientBusClient::new(Arc::clone(&r.engine), Arc::new(RecordingSink::default()), || {});
    std::thread::spawn(move || {
        let answer = client.subscribe_quotes(Symbol::new(symbol)).map(|_| ());
        let _ = tx.send((client, answer));
    });
    rx
}

fn answer_of(asked: &Asked) -> (DataClientBusClient<DukascopyPrices>, Result<(), DataClientError>) {
    asked.recv_timeout(Duration::from_secs(10)).expect("the want never returned")
}

#[test]
fn a_decline_is_the_refusal_and_frees_the_place() {
    let r = answering(10_000);
    let asked = ask(&r, "GBPUSD");
    wait_for(WAIT_FOR, "the subscribe", || r.wire.lines() == [subscribe(&["GBPUSD"])]);
    let (_, events) = captured(|| r.bus.subscription("GBPUSD", false, "unknown instrument"));
    let (_client, answer) = answer_of(&asked);
    let why = refused(answer.expect_err("declined"));
    let declined = RefusalDukascopyPriceLane::DeclinedToPrice {
        symbol: "GBPUSD".to_string(),
        reason: "unknown instrument".to_string(),
    };
    assert_eq!(why, declined.carried());
    let st = r.bus.state();
    assert!(st.wanted.is_empty(), "the place the want took is free");
    assert!(st.awaiting.is_empty() && st.declined.is_empty() && st.quiet.is_empty());
    drop(st);
    assert!(r.engine.connections().is_empty(), "a declined stream is held by nobody");
    assert!(
        events
            .iter()
            .any(|e| e.level == tracing::Level::WARN && e.message.contains("unknown instrument")),
        "a decline is said at warn with the jar's reason: {events:?}"
    );
}

#[test]
fn an_ok_answer_ends_the_wait_and_keeps_the_want() {
    let r = answering(10_000);
    let asked = ask(&r, "EURUSD");
    wait_for(WAIT_FOR, "the subscribe", || r.wire.lines() == [subscribe(&["EURUSD"])]);
    r.bus.subscription("EURUSD", true, "");
    let (_client, answer) = answer_of(&asked);
    answer.expect("acknowledged");
    assert!(r.bus.state().wanted.contains("EURUSD"));
    assert!(r.bus.state().awaiting.is_empty());
}

/// No answer in time is what a jar that never answers always was (the want stands), plus one warning; a decline that
/// arrives after the wait gave up still frees the place, and a late `ok` changes nothing.
#[test]
fn no_answer_in_time_keeps_the_want_with_one_warning_and_a_late_decline_frees_it() {
    let mut r = answering(50);
    let (out, events) = captured(|| r.want("EURUSD"));
    out.expect("no answer in time is not a refusal");
    assert!(r.bus.state().wanted.contains("EURUSD"));
    let warns: Vec<_> = events.iter().filter(|e| e.level == tracing::Level::WARN).collect();
    assert_eq!(warns.len(), 1, "{events:?}");
    assert!(warns[0].message.contains("did not answer"), "{}", warns[0].message);

    r.bus.subscription("EURUSD", true, ""); // late ok: nothing
    assert!(r.bus.state().wanted.contains("EURUSD"));
    r.bus.subscription("EURUSD", false, "too late"); // late decline: the place is freed
    assert!(r.bus.state().wanted.is_empty());
    assert!(
        r.bus.state().declined.is_empty(),
        "nobody is waiting, so nothing is parked for a later want"
    );
}

/// A jar that announced no `tick-acks` is never waited for: its `subscribe` is fire-and-forget, as before.
#[test]
fn a_jar_without_tick_acks_is_not_waited_for() {
    let mut r = rig(); // production patience (five seconds) and a jar that only ticks
    let started = Instant::now();
    r.want("EURUSD").expect("subscribed");
    assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
    assert!(r.bus.state().awaiting.is_empty());
}

#[test]
fn a_sidecar_that_goes_away_mid_wait_ends_the_wait_and_the_want_stands_for_the_next_one() {
    let r = answering(10_000);
    let asked = ask(&r, "EURUSD");
    wait_for(WAIT_FOR, "the subscribe", || r.wire.lines() == [subscribe(&["EURUSD"])]);
    r.bus.detach(r.sidecar);
    let (_client, answer) = answer_of(&asked);
    answer.expect("a gone sidecar is not a decline");
    assert!(r.bus.state().wanted.contains("EURUSD"), "the next sidecar is told to quote it");
}

/// A replay to a new sidecar is not waited for, but a decline of one of its symbols frees that want too.
#[test]
fn a_decline_of_a_replayed_want_frees_it() {
    let r = answering(10_000);
    let asked = ask(&r, "EURUSD");
    wait_for(WAIT_FOR, "the subscribe", || r.wire.lines() == [subscribe(&["EURUSD"])]);
    r.bus.subscription("EURUSD", true, "");
    let (_client, answer) = answer_of(&asked);
    answer.expect("acknowledged");
    r.bus.detach(r.sidecar);

    let next = Arc::new(Wire::default());
    r.bus.attach(Arc::clone(&next) as Arc<dyn LinePort>, &ticks_and_acks());
    assert_eq!(next.lines(), [subscribe(&["EURUSD"])], "replayed");
    assert!(r.bus.state().awaiting.is_empty(), "attach does not wait for the replay's answer");
    r.bus.subscription("EURUSD", false, "gone from the SDK");
    assert!(r.bus.state().wanted.is_empty());
}

// ---- silence ---------------------------------------------------------------------------------------

/// The silence bound is 2 s, so "not silent yet" has room for a stalled thread (at 300 ms it had a stall's worth); each
/// sleep is past it, and a longer one only makes the silence surer.
#[test]
fn a_silent_symbol_is_warned_once_and_a_tick_re_arms_it() {
    let mut r = rig_on(tuned(5_000, 2_000, 60_000), &ticks_only());
    r.want("EURUSD").expect("a");
    r.want("GBPUSD").expect("b");
    assert!(r.bus.warn_silent().is_empty(), "just asked for: not silent yet");

    std::thread::sleep(Duration::from_millis(2_100));
    let (said, events) = captured(|| r.bus.warn_silent());
    assert_eq!(said, ["EURUSD", "GBPUSD"]);
    let warns = events.iter().filter(|e| e.level == tracing::Level::WARN).count();
    assert_eq!(warns, 2, "one line per silent symbol: {events:?}");
    assert!(r.bus.warn_silent().is_empty(), "said once, not every check");

    r.bus.deliver("EURUSD", 1.1, 1.1002, NOW, NOW); // EURUSD is alive again
    std::thread::sleep(Duration::from_millis(2_100));
    assert_eq!(
        r.bus.warn_silent(),
        ["EURUSD"],
        "re-armed by its tick; GBPUSD's silence was already said"
    );
}

/// The 2 s bound of the test above, for the same room after the new sidecar's attach.
#[test]
fn silence_is_only_said_while_a_ticking_sidecar_is_attached() {
    let mut r = rig_on(tuned(5_000, 2_000, 60_000), &ticks_only());
    r.want("EURUSD").expect("wanted");
    r.bus.detach(r.sidecar);
    std::thread::sleep(Duration::from_millis(2_100));
    assert!(r.bus.warn_silent().is_empty(), "no sidecar, no silence to blame it for");
    // a new sidecar starts the clock over
    r.bus.attach(Arc::new(Wire::default()) as Arc<dyn LinePort>, &ticks_only());
    assert!(r.bus.warn_silent().is_empty());
}

/// The check is the silence watch's own, from the engine's first subscription: with no tick arriving at all, it still
/// looks.
#[test]
fn the_silence_watch_looks_by_itself() {
    let mut r = rig_on(tuned(5_000, 30, 10), &ticks_only());
    r.want("EURUSD").expect("wanted");
    wait_for(WAIT_FOR, "the silence to be said", || {
        r.bus.state().quiet.get("EURUSD").is_some_and(|q| q.warned)
    });
}

// ---- held equal to the Java twin ------------------------------------------------------------------

/// The sidecar's cap and its feature word are the Java's own, and the engine's row says the same cap. The Java is read
/// at run time (the public mirror ships no `jforex-bridge/` sources a test may `include_str!`), and a checkout without
/// it says so.
#[test]
fn the_capabilities_and_the_feature_word_agree_with_the_java() {
    assert_eq!(
        DUKASCOPY_ROW.per_connection(MarketDataClass::Top),
        Some(DUKASCOPY.max_streams),
        "the engine's cap is the sidecar's"
    );
    let java = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("jforex-bridge/src/main/java/vike/jforex");
    let (Ok(lane), Ok(proto)) = (
        std::fs::read_to_string(java.join("TickLane.java")),
        std::fs::read_to_string(java.join("Proto.java")),
    ) else {
        eprintln!("SKIPPED: {} is not in this checkout", java.display());
        return;
    };
    let cap = lane
        .lines()
        .find(|l| l.contains("int MAX_INSTRUMENTS"))
        .expect("TickLane.java declares MAX_INSTRUMENTS");
    let value = cap.split('=').nth(1).and_then(|v| v.split(';').next()).map(str::trim);
    assert_eq!(value.and_then(|v| v.parse::<usize>().ok()), Some(DUKASCOPY.max_streams), "{cap}");
    let features = proto
        .lines()
        .find(|l| l.contains("String[] FEATURES"))
        .expect("Proto.java declares FEATURES");
    assert!(features.contains(&format!("\"{FEATURE_TICKS}\"")), "{features}");
    assert!(features.contains(&format!("\"{FEATURE_TERMS}\"")), "{features}");
}

#[test]
fn the_process_bus_is_one_bus() {
    assert!(Arc::ptr_eq(&process_bus(), &process_bus()));
}

/// **A start that failed says why in the sidecar's words**, and one that did not has nothing to add.
#[test]
fn a_failed_start_is_worded_from_the_sidecars_own_reason() {
    assert_eq!(start_failure_of(&VenueLinkState::Up), None);
    let refused = VenueLinkState::Down(vike_bridge_core::venue_link::VenueLinkDown {
        why: "the sidecar said fatal: JForex platform descriptor (JNLP) could not be fetched"
            .to_string(),
        ..vike_bridge_core::venue_link::VenueLinkDown::default()
    });
    assert_eq!(
        start_failure_of(&refused).as_deref(),
        Some(
            "the JForex sidecar would not start: the sidecar said fatal: JForex platform descriptor (JNLP) could \
             not be fetched"
        )
    );
}
