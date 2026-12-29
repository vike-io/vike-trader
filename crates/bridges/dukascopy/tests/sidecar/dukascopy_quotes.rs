//! The PRICE LANE end to end against the scripted fake bridge (`src/bin/fake_jforex_bridge.rs`) - no Java, no
//! network. The exec client's reader attaches the sidecar to a `QuoteBus` on `ready`; a stream's subscription on the
//! engine that borrows the bus writes a `subscribe` line the fake answers with a `tick`; the reader hands the tick to
//! the bus, which judges it and pushes it to the engine's holders. What this proves is the Rust half over the real
//! stdio protocol; the Java half is `jforex-bridge/src/test/java/vike/jforex/TickLaneTest.java`, and a real tick
//! cadence needs a live login.

use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::support::{BRIDGE, config, spawn};
use vike_bridge_core::data_client::bus::client::DataClientBusClient;
use vike_data::{DataClient, DataClientError, DataClientSink, RecordingSink};
use vike_dukascopy::ExecutionClientDukascopy;
use vike_dukascopy::feed::{DukascopyPrices, QuoteBus};
use vike_dukascopy::refusals::{RefusalDukascopyPriceLane, RefusalDukascopyPropertiesId};
use vike_dukascopy::test_support::{engine_over, hold_kept_list_for_tests, order};
use vike_execution::testing::recv_event;
use vike_execution::{ExecutionClient, event_channel};
use vike_log::poll::wait_for;
use vike_marketdata::{Bar, L2Book, Symbol, TickQuote, TickTrade};
use vike_model::events::Event;
use vike_model::{InstrumentKey, SeriesKey};
use vike_order_sessions::test_support::{key, table};

/// A session's price stream on an engine borrowing `bus`, and what it is handed.
struct Consumer {
    stream: DataClientBusClient<DukascopyPrices>,
    sink: Arc<RecordingSink>,
}

impl Consumer {
    fn want(&mut self, symbol: &str) -> Result<(), DataClientError> {
        self.stream.subscribe_quotes(Symbol::new(symbol)).map(|_| ())
    }

    fn quotes(&self) -> Vec<(String, TickQuote)> {
        self.sink.quotes().into_iter().map(|(_, symbol, quote)| (symbol, quote)).collect()
    }

    fn count(&self) -> usize {
        self.sink.quotes().len()
    }
}

fn consumer(bus: &Arc<QuoteBus>) -> Consumer {
    hold_kept_list_for_tests();
    let sink = Arc::new(RecordingSink::default());
    let stream = DataClientBusClient::new(
        engine_over(bus),
        Arc::clone(&sink) as Arc<dyn DataClientSink>,
        || {},
    );
    Consumer { stream, sink }
}

/// The refusal a subscription answered.
fn refused(why: DataClientError) -> vike_utility::errors::CarriedRefusal {
    match why {
        DataClientError::Subscribe(refusal) => refusal,
        other => panic!("not a subscribe refusal: {other}"),
    }
}

/// How long a wait in this file allows before `vike_log::poll::wait_for` fails it.
const WAIT_FOR: Duration = Duration::from_secs(10);

#[test]
fn a_wanted_symbol_is_quoted_by_the_sidecar_and_handed_to_the_stream() {
    let bus = QuoteBus::new();
    let mut c = consumer(&bus);
    let mut client = spawn("", &bus);

    c.want("EURUSD").expect("a sidecar that announced ticks takes the subscription");
    wait_for(WAIT_FOR, "the first tick", || c.count() == 1);
    let (symbol, tick) = c.quotes().remove(0);
    assert_eq!(symbol, "EURUSD");
    assert!((tick.bid - 1.1).abs() < 1e-9 && tick.ask > tick.bid, "{tick:?}");
    let age = vike_model::now_ms() - tick.timestamp;
    assert!((0..10_000).contains(&age), "the tick carries its own, current time: {age} ms old");

    client.detach();
}

#[test]
fn a_bad_tick_never_reaches_the_stream() {
    // The fake spoils EURUSD only; XAUUSD is asked second and answered second, so when its tick has arrived the
    // spoiled one has already been judged.
    for mode in ["ticks-stale", "ticks-one-sided", "ticks-ghost"] {
        let bus = QuoteBus::new();
        let mut c = consumer(&bus);
        let mut client = spawn(mode, &bus);
        c.want("EURUSD").expect("accepted");
        c.want("XAUUSD").expect("accepted");
        wait_for(WAIT_FOR, "the good tick", || c.count() >= 1);
        // a short settle: a tick wrongly let through would be right behind
        std::thread::sleep(Duration::from_millis(100));
        let symbols: Vec<String> = c.quotes().into_iter().map(|(s, _)| s).collect();
        assert_eq!(
            symbols,
            ["XAUUSD"],
            "{mode}: only the good tick of the asked symbol is a quote"
        );
        client.detach();
    }
}

#[test]
fn a_jar_that_announced_no_ticks_is_refused_in_words() {
    let bus = QuoteBus::new();
    let mut c = consumer(&bus);
    let mut client = spawn("old-jar", &bus);
    let why = refused(c.want("EURUSD").expect_err("an old jar"));
    let old_jar = RefusalDukascopyPriceLane::JarPredatesTicks {
        symbol: "EURUSD".to_string(),
        purpose: "priced",
    };
    assert_eq!(why, old_jar.carried());
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(c.count(), 0);
    client.detach();
}

/// A sidecar that goes away takes the lane with it (a subscription is refused in words), and the wants outlive it:
/// the next sidecar is told to quote them without anybody asking again.
#[test]
fn a_dead_sidecar_is_detached_and_its_wants_are_replayed_to_the_next_one() {
    let bus = QuoteBus::new();
    let mut c = consumer(&bus);

    let mut first = spawn("", &bus);
    c.want("EURUSD").expect("accepted");
    wait_for(WAIT_FOR, "the first sidecar's tick", || c.count() == 1);
    // shutdown + reap: the reader hits EOF, detaches the lane, and is joined before this returns
    first.detach();
    let why = refused(c.want("XAUUSD").expect_err("the sidecar is gone"));
    let gone =
        RefusalDukascopyPriceLane::NoSidecar { symbol: "XAUUSD".to_string(), purpose: "priced" };
    assert_eq!(why, gone.carried());

    let mut second = spawn("", &bus);
    wait_for(WAIT_FOR, "the replayed subscription's tick", || c.count() == 2);
    assert!(c.quotes().iter().all(|(s, _)| s == "EURUSD"));
    second.detach();
}

#[test]
fn closing_the_stream_stops_its_symbols() {
    let bus = QuoteBus::new();
    let mut c = consumer(&bus);
    let mut client = spawn("", &bus);
    c.want("EURUSD").expect("accepted");
    wait_for(WAIT_FOR, "the tick", || c.count() == 1);
    drop(c);
    // a new stream starts with no wants: the previous one's EURUSD is not quoted to it
    let mut next = consumer(&bus);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(next.count(), 0);
    next.want("XAUUSD").expect("a fresh stream asks for itself");
    wait_for(WAIT_FOR, "its own tick", || next.count() == 1);
    assert_eq!(next.quotes()[0].0, "XAUUSD");
    client.detach();
}

/// A jar that answers a `subscribe` and DECLINES an instrument: the subscription is refused with the jar's reason and
/// the place it took is free; the other symbol of the same sidecar is priced as usual.
#[test]
fn a_declined_instrument_is_refused_with_the_jars_reason_and_frees_its_place() {
    let bus = QuoteBus::new();
    let mut c = consumer(&bus);
    let mut client = spawn("ticks-nack", &bus);

    let why = refused(c.want("GBPUSD").expect_err("the sidecar declines GBPUSD"));
    let declined = RefusalDukascopyPriceLane::DeclinedToPrice {
        symbol: "GBPUSD".to_string(),
        reason: "scripted decline: unknown instrument".to_string(),
    };
    assert_eq!(why, declined.carried());
    // the place is free: a declined symbol can be asked again (and is declined again), and the cap is not used up
    c.want("GBPUSD").expect_err("declined again, not remembered as wanted");
    c.want("EURUSD").expect("the other symbol is priced");
    wait_for(WAIT_FOR, "the tick of the accepted symbol", || c.count() == 1);
    assert_eq!(c.quotes()[0].0, "EURUSD");
    client.detach();
}

/// The jar of the release before the answers announces `ticks` and no `tick-acks`: its `subscribe` is not waited for
/// (the ack wait is five seconds) and prices as it always did.
#[test]
fn a_jar_that_announces_ticks_but_no_answers_is_priced_without_a_wait() {
    let bus = QuoteBus::new();
    let mut c = consumer(&bus);
    let mut client = spawn("ticks-no-acks", &bus);
    let started = Instant::now();
    c.want("EURUSD").expect("accepted");
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "waited {:?} for an answer",
        started.elapsed()
    );
    wait_for(WAIT_FOR, "the tick", || c.count() == 1);
    client.detach();
}

/// A sink that panics on every quote (a holder's bug).
struct Panicking;

impl DataClientSink for Panicking {
    fn seed_bars(&self, _: SeriesKey, _: Vec<Bar>) {}
    fn close_bar(&self, _: SeriesKey, _: Bar) {}
    fn forming_bar(&self, _: SeriesKey, _: Bar) {}
    fn mark_tick(&self, _: InstrumentKey, _: f64, _: i64) {}
    fn quote(&self, _: InstrumentKey, _: TickQuote) {
        panic!("a holder bug");
    }
    fn trade(&self, _: InstrumentKey, _: TickTrade) {}
    fn book(&self, _: InstrumentKey, _: Arc<L2Book>) {}
}

/// **The guarantee: a fault in the price stream never stops the fills.** The holder panics on its first tick, on the
/// engine's hand-off thread; the exec client's reader, which pumps fills, never waits on that thread and keeps pumping:
/// an order placed afterwards runs its whole lifecycle through the ingest lane.
#[test]
fn a_panicking_holder_never_stops_the_fills() {
    hold_kept_list_for_tests();
    let bus = QuoteBus::new();
    let mut stream = DataClientBusClient::new(engine_over(&bus), Arc::new(Panicking), || {});
    let (events, mut rx) = event_channel(64);
    let mut client = ExecutionClientDukascopy::spawn_with_program_quoting(
        BRIDGE,
        &[],
        &config(),
        events,
        Arc::clone(&bus),
    )
    .expect("the fake sidecar says ready");

    // The fake answers the subscribe with its tick at once, and the holder panics on that tick.
    stream.subscribe_quotes(Symbol::new("EURUSD")).expect("subscribed");
    for _ in 0..50 {
        vike_dukascopy::test_support::tick_now(&bus, "EURUSD", 1.1, 1.1002);
    }

    client.submit(&order("c1"), &table()).unwrap();
    assert!(
        matches!(recv_event(&mut rx), Event::OrderSubmitted(e) if e.order_client_id == key("c1"))
    );
    assert!(
        matches!(recv_event(&mut rx), Event::OrderAccepted(e) if e.order_client_id == key("c1"))
    );
    assert!(matches!(recv_event(&mut rx), Event::Fill(f) if f.order_client_id == key("c1")));
    assert!(matches!(recv_event(&mut rx), Event::OrderFilled(e) if e.order_client_id == key("c1")));
    client.detach();
}

// ---- the venue's terms of a metal or a CFD, over the real stdio protocol --------------------------------------

/// **The terms line travels the stdio protocol**: a `venue_terms` ask subscribes the instrument by its WIRE spelling (a CFD
/// by the SDK's slashed name), the fake writes the `terms` line before the instrument's first tick, the reader hands it to
/// the bus, and the figures come back whole. A second ask is answered from what the bus kept and writes nothing.
#[test]
fn a_metal_and_a_cfd_state_their_terms_over_the_protocol() {
    let bus = QuoteBus::new();
    let mut client = spawn("", &bus);
    let gold = bus.venue_terms("XAUUSD", Duration::from_secs(10)).expect("gold's terms");
    assert_eq!((gold.class.as_str(), gold.min, gold.step), ("METAL", Some(1.0), Some(1.0)));
    let copper =
        bus.venue_terms("COPPER.CMD/USD", Duration::from_secs(10)).expect("copper's terms");
    assert_eq!(copper.symbol, "COPPER.CMD/USD");
    assert_eq!(
        (copper.class.as_str(), copper.min, copper.quote.as_deref()),
        ("CFD", Some(20.0), Some("USD"))
    );
    let silver = bus.venue_terms("XAGUSD", Duration::from_secs(10)).expect("silver's terms");
    assert_eq!((silver.min, silver.step), (Some(50.0), Some(10.0)));
    // kept: asking again is instant and needs no sidecar round trip
    let again = bus.venue_terms("XAUUSD", Duration::from_millis(1)).expect("kept");
    assert_eq!(again, gold);
    client.detach();
}

/// The facts a gatewayhub answers from those terms, over the same fake: the metal's and the CFDs' grid are the venue's,
/// and GAS.CMD/USD (100 units per contract) is refused as a verdict. Pins the chain `instruments` line -> the bus's list
/// -> `facts_basis`, and `venue_terms` -> `facts_from_terms`.
#[test]
fn the_terms_the_fake_states_admit_a_metal_and_a_cfd_and_refuse_a_contract_of_a_hundred() {
    use vike_dukascopy::instrument::any_symbol::{
        DukascopyPropertiesBasis, facts_basis, facts_from_terms,
    };
    let bus = QuoteBus::new();
    let mut client = spawn("", &bus);
    // the list the sidecar stated right after its `ready` (the reader keeps it on the bus before anything is asked)
    let until = std::time::Instant::now() + Duration::from_secs(10);
    let rows = loop {
        match bus.instrument_list() {
            Ok(rows) => break rows,
            Err(why) => {
                assert!(
                    std::time::Instant::now() < until,
                    "the fake's list never reached the bus: {why}"
                );
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    };
    assert_eq!(
        rows.len(),
        vike_dukascopy::test_support::listed().len(),
        "the whole line, every row"
    );
    for (symbol, min, step, tick) in [
        ("XAUUSD", 1.0, 1.0, 0.001),
        ("XAGUSD", 50.0, 10.0, 0.001),
        ("COPPER.CMD/USD", 20.0, 1.0, 0.0001),
        ("AAPL.US/USD", 1.0, 1.0, 0.001),
    ] {
        let Ok(DukascopyPropertiesBasis::VenueTerms(row)) = facts_basis(&rows, symbol) else {
            panic!("{symbol}")
        };
        let terms = bus.venue_terms(symbol, Duration::from_secs(10)).expect(symbol);
        let (properties, quote) =
            facts_from_terms(&row, &terms).unwrap_or_else(|e| panic!("{symbol}: {e}"));
        assert_eq!(
            (properties.min_qty, properties.step_size, properties.tick_size),
            (min, step, tick),
            "{symbol}"
        );
        assert_eq!(quote, "USD", "{symbol}");
    }
    let Ok(DukascopyPropertiesBasis::VenueTerms(gas)) = facts_basis(&rows, "GAS.CMD/USD") else {
        panic!("gas")
    };
    let terms = bus.venue_terms("GAS.CMD/USD", Duration::from_secs(10)).expect("gas terms");
    let why = facts_from_terms(&gas, &terms).expect_err("100 per contract");
    assert_eq!(why.id(), RefusalDukascopyPropertiesId::PerContract, "{why}");
    client.detach();
}

/// A jar that announces no `terms`, and a sidecar that announces it and never states a line (a closed market), are each
/// refused in words: the first before anything is written to the sidecar, the second after the wait.
#[test]
fn a_jar_without_terms_and_a_silent_market_are_refused_in_words() {
    let bus = QuoteBus::new();
    let mut old = spawn("ticks-no-terms", &bus);
    let why =
        bus.venue_terms("XAUUSD", Duration::from_millis(200)).expect_err("a jar without terms");
    assert_eq!(why, RefusalDukascopyPriceLane::JarPredatesTerms { symbol: "XAUUSD".to_string() });
    old.detach();

    let quiet_bus = QuoteBus::new();
    let mut quiet = spawn("terms-silent", &quiet_bus);
    let why = quiet_bus
        .venue_terms("XAUUSD", Duration::from_millis(300))
        .expect_err("a closed market states nothing");
    assert_eq!(
        why,
        RefusalDukascopyPriceLane::NoTermsInTime { symbol: "XAUUSD".to_string(), millis: 300 }
    );
    quiet.detach();
}
