//! The dukascopy price stream (a session's `vike_bridge_core::data_client::bus::client::DataClientBusClient` over this
//! crate's engine, which borrows the bus) over a scripted sidecar: nothing is dialled at build, a subscription is one
//! command to the sidecar that is already up, a quote is judged by the bus and labelled real-time once, and every
//! refusal is in words. The sidecar itself is a recording pipe on the bus (the real exec client's reader is exercised in
//! `crates/bridges/dukascopy/tests/sidecar/dukascopy_quotes.rs`); the session guard's half is the gatewayhub's
//! (`crates/vike-gatewayhub/src/data/session_guard_bus_tests.rs`).

use std::sync::Arc;
use std::time::Duration;

use vike_bridge_core::data_client::bus::client::DataClientBusClient;
use vike_bridge_core::data_client::bus::engine::DataClientBusEngine;
use vike_data::{DataClient, DataClientError, DataClientSink, RecordingSink};
use vike_log::poll::wait_for;

use super::{DukascopyPrices, FEATURE_TICKS, LinePort, QuoteBus};
use crate::refusals::RefusalDukascopyPriceLane;
use crate::test_support::{Wire, engine_over, subscribe_line, tick_now, unsubscribe_line};
use vike_marketdata::Symbol;

/// How long a wait in this file allows before `vike_log::poll::wait_for` fails it.
const WAIT_FOR: Duration = Duration::from_secs(10);

/// A bus with a sidecar attached (`ticks` = whether its jar announced the price lane), and its engine.
fn bus_with_sidecar(
    ticks: bool,
) -> (Arc<QuoteBus>, Arc<Wire>, Arc<DataClientBusEngine<DukascopyPrices>>) {
    let bus = QuoteBus::new();
    let wire = Arc::new(Wire::default());
    let features: Vec<String> = if ticks { vec![FEATURE_TICKS.to_string()] } else { Vec::new() };
    bus.attach(Arc::clone(&wire) as Arc<dyn LinePort>, &features);
    let engine = engine_over(&bus);
    (bus, wire, engine)
}

/// A price stream on `engine`, and the kept list it names a subscription's wire by (decision 0290).
fn stream(
    engine: &Arc<DataClientBusEngine<DukascopyPrices>>,
) -> (DataClientBusClient<DukascopyPrices>, Arc<RecordingSink>) {
    crate::test_support::hold_kept_list_for_tests();
    let sink = Arc::new(RecordingSink::default());
    (
        DataClientBusClient::new(
            Arc::clone(engine),
            Arc::clone(&sink) as Arc<dyn DataClientSink>,
            || {},
        ),
        sink,
    )
}

#[test]
fn building_the_stream_dials_and_subscribes_nothing() {
    let (_bus, wire, engine) = bus_with_sidecar(true);
    let (_stream, sink) = stream(&engine);
    assert!(wire.lines().is_empty(), "lazy: nothing is written until a symbol is asked for");
    assert!(sink.recorded().is_empty());
}

#[test]
fn a_subscription_is_one_command_and_a_quote_is_labelled_real_time_once() {
    let (bus, wire, engine) = bus_with_sidecar(true);
    let (mut stream, sink) = stream(&engine);
    let (mut other, other_sink) = self::stream(&engine);

    stream.subscribe_quotes(Symbol::new("EURUSD")).expect("the sidecar is up");
    other.subscribe_quotes(Symbol::new("EURUSD")).expect("a second holder");
    assert_eq!(wire.lines(), [subscribe_line(&["EURUSD"])], "one command for both holders");

    tick_now(&bus, "EURUSD", 1.1, 1.1002);
    tick_now(&bus, "EURUSD", 1.1001, 1.1003);
    wait_for(WAIT_FOR, "both quotes", || {
        sink.quotes().len() == 2 && other_sink.quotes().len() == 2
    });
    for sink in [&sink, &other_sink] {
        let calls = sink.calls();
        assert_eq!(calls.len(), 3, "{calls:?}");
        assert_eq!(
            calls[0], "data_delay:dukascopy:EURUSD:quotes:RealTime",
            "the label goes out first, once"
        );
        assert_eq!(calls[1], "quote:dukascopy:EURUSD:1.1/1.1002:0x0");
        assert_eq!(calls[2], "quote:dukascopy:EURUSD:1.1001/1.1003:0x0");
    }
    let quotes = sink.quotes();
    assert!(
        quotes[0].2.local_timestamp > 0 && quotes[0].2.timestamp > 0,
        "both stamps are carried"
    );
    assert_eq!(quotes[0].2.symbol, "EURUSD");
}

#[test]
fn only_a_real_time_two_sided_quote_of_a_subscribed_symbol_is_emitted() {
    let (bus, _wire, engine) = bus_with_sidecar(true);
    let (mut stream, sink) = stream(&engine);
    stream.subscribe_quotes(Symbol::new("EURUSD")).expect("subscribed");
    let now = vike_model::now_ms();
    bus.deliver("EURUSD", 0.0, 1.1, now, now); // one-sided
    bus.deliver("EURUSD", 1.2, 1.1, now, now); // crossed
    bus.deliver("EURUSD", 1.1, 1.2, now - 60_000, now); // a minute old
    bus.deliver("EURUSD", 1.1, 1.2, 0, now); // no time of its own
    bus.deliver("GBPUSD", 1.3, 1.31, now, now); // not asked for
    std::thread::sleep(Duration::from_millis(50));
    assert!(sink.quotes().is_empty(), "nothing of the above is a quote: {:?}", sink.calls());
}

/// The stream's subscribe refusal is the price lane's `refusal`, in its words.
#[track_caller]
fn refused_as(e: DataClientError, refusal: RefusalDukascopyPriceLane) {
    assert!(matches!(&e, DataClientError::Subscribe(w) if *w == refusal.carried()), "{e:?}");
}

/// No sidecar runs to price `symbol`.
fn no_sidecar(symbol: &str) -> RefusalDukascopyPriceLane {
    RefusalDukascopyPriceLane::NoSidecar { symbol: symbol.to_string(), purpose: "priced" }
}

#[test]
fn every_refusal_is_in_words() {
    // no sidecar at all
    let (mut stream, _sink) = stream(&engine_over(&QuoteBus::new()));
    refused_as(
        stream.subscribe_quotes(Symbol::new("EURUSD")).expect_err("no sidecar"),
        no_sidecar("EURUSD"),
    );

    // an old jar
    let (_bus, wire, engine) = bus_with_sidecar(false);
    let (mut stream, _sink) = self::stream(&engine);
    let old_jar = RefusalDukascopyPriceLane::JarPredatesTicks {
        symbol: "EURUSD".to_string(),
        purpose: "priced",
    };
    refused_as(stream.subscribe_quotes(Symbol::new("EURUSD")).expect_err("old jar"), old_jar);
    assert!(wire.lines().is_empty());

    // a name no kept row answers (the SDK's enum-style name of a CFD, an old spelling): refused, nothing written
    let (_bus, wire, engine) = bus_with_sidecar(true);
    let (mut stream, _sink) = self::stream(&engine);
    for name in ["COPPERCMDUSD", "AAPL.US/USD", "EUR/USD"] {
        let why = crate::instrument::names::wire_symbol(name).expect_err(name);
        refused_as(
            stream.subscribe_quotes(Symbol::new(name)).expect_err(name),
            RefusalDukascopyPriceLane::NotPriced { why },
        );
    }
    assert!(wire.lines().is_empty());

    // every other verb is refused by the caps row (no profile feed venue), and a shut-down stream is refused
    let one_minute = vike_marketdata::interval::BarInterval::from_word("1m").expect("an interval");
    for refused in [
        stream.subscribe_bars(Symbol::new("EURUSD"), one_minute),
        stream.subscribe_trades(Symbol::new("EURUSD")),
        stream.subscribe_book(Symbol::new("EURUSD")),
        stream.subscribe_depth(Symbol::new("EURUSD")),
    ] {
        assert!(matches!(refused, Err(DataClientError::Unsupported(_))), "{refused:?}");
    }
    stream.shutdown();
    let closed = stream.subscribe_quotes(Symbol::new("EURUSD")).expect_err("closed").to_string();
    assert!(closed.contains("shut down"), "{closed}");
}

/// **A subscription by the USER name subscribes the kept row's WIRE name, and its ticks are keyed by the user name
/// again** (decision 0290): the share CFD `AAPL.CFD` is `AAPL.US/USD` to the sidecar, which stamps its ticks with it, and
/// a pair is its six letters both ways.
#[test]
fn a_subscription_by_the_user_name_subscribes_the_wire_and_its_ticks_carry_the_user_name() {
    let (bus, wire, engine) = bus_with_sidecar(true);
    let (mut stream, sink) = stream(&engine);
    stream.subscribe_quotes(Symbol::new("AAPL.CFD")).expect("a share CFD");
    stream.subscribe_quotes(Symbol::new("EURUSD")).expect("a pair");
    assert_eq!(wire.lines(), [subscribe_line(&["AAPL.US/USD"]), subscribe_line(&["EURUSD"])]);
    tick_now(&bus, "AAPL.US/USD", 190.1, 190.2);
    wait_for(WAIT_FOR, "the CFD's quote", || sink.quotes().len() == 1);
    tick_now(&bus, "EURUSD", 1.1, 1.1002);
    wait_for(WAIT_FOR, "the pair's quote", || sink.quotes().len() == 2);
    let keyed: Vec<(String, String)> = sink
        .quotes()
        .into_iter()
        .map(|(_venue, symbol, quote)| (symbol, quote.symbol.to_string()))
        .collect();
    assert_eq!(
        keyed,
        [("AAPL.CFD".to_string(), "AAPL.CFD".to_string()), ("EURUSD".into(), "EURUSD".into())]
    );
}

/// **The cap is the engine's, at the row's number** (`bridge.market_data.symbols_full`), the same eight as the bus's.
#[test]
fn the_cap_is_the_engines() {
    let (_bus, _wire, engine) = bus_with_sidecar(true);
    let (mut stream, _sink) = stream(&engine);
    let pairs = ["EURUSD", "GBPUSD", "AUDUSD", "NZDUSD", "USDJPY", "USDCAD", "USDCHF", "EURGBP"];
    for p in pairs {
        stream.subscribe_quotes(Symbol::new(p)).expect(p);
    }
    let refused = stream.subscribe_quotes(Symbol::new("EURJPY")).expect_err("past the cap");
    let DataClientError::Cap(why) = refused else { panic!("a cap: {refused:?}") };
    assert!(why.text().contains("(8)") && why.text().contains("EURJPY"), "{why}");
}

#[test]
fn an_unsubscribe_stops_the_command_and_the_quotes_and_a_resubscribe_labels_again() {
    let (bus, wire, engine) = bus_with_sidecar(true);
    let (mut stream, sink) = stream(&engine);
    let id = stream.subscribe_quotes(Symbol::new("EURUSD")).expect("subscribed");
    tick_now(&bus, "EURUSD", 1.1, 1.2);
    wait_for(WAIT_FOR, "the first quote", || sink.quotes().len() == 1);
    stream.unsubscribe(id);
    stream.unsubscribe(id); // unknown now: a no-op
    assert_eq!(wire.lines(), [subscribe_line(&["EURUSD"]), unsubscribe_line(&["EURUSD"])]);
    tick_now(&bus, "EURUSD", 1.1, 1.2);
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(sink.quotes().len(), 1, "a stopped symbol is not emitted");

    stream.subscribe_quotes(Symbol::new("EURUSD")).expect("again");
    tick_now(&bus, "EURUSD", 1.1, 1.2);
    wait_for(WAIT_FOR, "the re-subscribed quote", || sink.quotes().len() == 2);
    let labels = sink.calls().iter().filter(|c| c.starts_with("data_delay")).count();
    assert_eq!(labels, 2, "a fresh subscription is labelled afresh");
}

/// **Each symbol has an id of its own, and an unsubscribe stops that symbol alone**: two streaming symbols never share
/// an id, so letting one go leaves the other priced.
#[test]
fn each_symbol_has_its_own_id_and_an_unsubscribe_stops_that_symbol_alone() {
    let (bus, wire, engine) = bus_with_sidecar(true);
    let (mut stream, sink) = stream(&engine);
    let eur = stream.subscribe_quotes(Symbol::new("EURUSD")).expect("a");
    let gbp = stream.subscribe_quotes(Symbol::new("GBPUSD")).expect("b");
    assert_ne!(eur, gbp, "one id per symbol");
    stream.unsubscribe(eur);
    assert_eq!(
        wire.lines(),
        [subscribe_line(&["EURUSD"]), subscribe_line(&["GBPUSD"]), unsubscribe_line(&["EURUSD"])]
    );
    tick_now(&bus, "GBPUSD", 1.3, 1.31);
    wait_for(WAIT_FOR, "the other symbol's quote", || sink.quotes().len() == 1);
    assert_eq!(sink.quotes()[0].2.symbol, "GBPUSD");
}

/// **Holders are counted: one leaving holder never stops a symbol another still holds.** Each subscribe is a holder
/// with an id of its own; the sidecar hears the `unsubscribe` only when the LAST holder of the symbol leaves.
#[test]
fn a_symbol_stops_only_when_its_last_holder_leaves() {
    let (bus, wire, engine) = bus_with_sidecar(true);
    let (mut stream, sink) = stream(&engine);
    let first = stream.subscribe_quotes(Symbol::new("EURUSD")).expect("a holder");
    let second = stream.subscribe_quotes(Symbol::new("EURUSD")).expect("another holder");
    assert_ne!(first, second, "one id per holder");

    stream.unsubscribe(first);
    assert_eq!(wire.lines(), [subscribe_line(&["EURUSD"])], "the other holder still holds it");
    tick_now(&bus, "EURUSD", 1.1, 1.2);
    wait_for(WAIT_FOR, "the remaining holder's quote", || sink.quotes().len() == 1);

    stream.unsubscribe(first); // gone already: a no-op
    assert_eq!(wire.lines(), [subscribe_line(&["EURUSD"])]);
    stream.unsubscribe(second);
    assert_eq!(
        wire.lines(),
        [subscribe_line(&["EURUSD"]), unsubscribe_line(&["EURUSD"])],
        "the last holder left"
    );
}

#[test]
fn a_shutdown_stops_every_symbol_and_a_fresh_stream_starts_clean() {
    let (bus, wire, engine) = bus_with_sidecar(true);
    let (mut stream, sink) = stream(&engine);
    stream.subscribe_quotes(Symbol::new("EURUSD")).expect("a");
    stream.subscribe_quotes(Symbol::new("XAUUSD")).expect("b");
    stream.begin_shutdown();
    stream.shutdown();
    assert_eq!(wire.lines().len(), 4, "two subscribes, then each symbol stopped");
    tick_now(&bus, "EURUSD", 1.1, 1.2);
    std::thread::sleep(Duration::from_millis(50));
    assert!(sink.quotes().is_empty());
    drop(stream);
    // a fresh stream on the same engine starts clean
    let (mut next, _sink) = self::stream(&engine);
    next.subscribe_quotes(Symbol::new("EURUSD")).expect("starts clean");
}

/// **Dropping a stream stops each of its symbols, as a shutdown does**: one `unsubscribe` per symbol.
#[test]
fn dropping_the_stream_stops_each_symbol_as_a_shutdown_does() {
    let (_bus, wire, engine) = bus_with_sidecar(true);
    let (mut stream, _sink) = stream(&engine);
    stream.subscribe_quotes(Symbol::new("EURUSD")).expect("a");
    stream.subscribe_quotes(Symbol::new("XAUUSD")).expect("b");
    drop(stream);
    let lines = wire.lines();
    assert_eq!(lines.len(), 4, "two subscribes, then each symbol stopped: {lines:?}");
    assert!(
        lines.contains(&unsubscribe_line(&["EURUSD"]))
            && lines.contains(&unsubscribe_line(&["XAUUSD"])),
        "{lines:?}"
    );
}

/// **Two streams share one symbol and neither silences the other** (decision 0193, now the engine's holders): what the
/// bus's one consumer place once guarded against cannot happen, so a second stream is no takeover, and the first one
/// leaving touches nothing of the second's.
#[test]
fn two_streams_share_a_symbol_and_neither_silences_the_other() {
    let (bus, wire, engine) = bus_with_sidecar(true);
    let (mut old, old_sink) = stream(&engine);
    let (mut newer, newer_sink) = self::stream(&engine);
    old.subscribe_quotes(Symbol::new("EURUSD")).expect("the first stream");
    newer.subscribe_quotes(Symbol::new("EURUSD")).expect("the second stream");
    newer.subscribe_quotes(Symbol::new("XAUUSD")).expect("a symbol of its own");
    assert_eq!(wire.lines(), [subscribe_line(&["EURUSD"]), subscribe_line(&["XAUUSD"])]);
    tick_now(&bus, "EURUSD", 1.1, 1.2);
    wait_for(WAIT_FOR, "both streams' quote", || {
        old_sink.quotes().len() == 1 && newer_sink.quotes().len() == 1
    });
    drop(old);
    assert_eq!(wire.lines().len(), 2, "the newer one still holds EURUSD: {:?}", wire.lines());
    tick_now(&bus, "EURUSD", 1.1, 1.2);
    wait_for(WAIT_FOR, "the second quote", || newer_sink.quotes().len() == 2);
}

/// **A repeat holder of a symbol already streaming is admitted without asking the sidecar again**: with the sidecar gone,
/// the streaming symbol still admits another holder while a new one is refused in the bus's words.
#[test]
fn a_repeat_holder_of_a_streaming_symbol_is_admitted_without_asking_the_sidecar() {
    crate::test_support::hold_kept_list_for_tests();
    let bus = QuoteBus::new();
    let wire = Arc::new(Wire::default());
    let sidecar = bus.attach(Arc::clone(&wire) as Arc<dyn LinePort>, &[FEATURE_TICKS.to_string()]);
    let engine = engine_over(&bus);
    let (mut stream, _sink) = stream(&engine);
    let id = stream.subscribe_quotes(Symbol::new("EURUSD")).expect("the sidecar is up");
    bus.detach(sidecar);
    assert_ne!(
        stream.subscribe_quotes(Symbol::new("EURUSD")).expect("admitted by the bus's wants"),
        id
    );
    refused_as(
        stream.subscribe_quotes(Symbol::new("GBPUSD")).expect_err("no sidecar"),
        no_sidecar("GBPUSD"),
    );
    assert_eq!(wire.lines(), [subscribe_line(&["EURUSD"])], "one command, and no second ask");
}
