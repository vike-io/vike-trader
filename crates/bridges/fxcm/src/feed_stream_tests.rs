//! The fxcm price stream (a session's `vike_bridge_core::data_client::bus::client::DataClientBusClient` over this crate's
//! engine) over a SCRIPTED session (docs-shaped Offers rows; nothing here has met a ForexConnect session): nothing is
//! asked of the venue at build, a quote is judged by the reader and labelled real-time once, every other verb is refused,
//! a pair let go stops being read, and two streams share one poll. The poll's own rules are
//! `crates/bridges/fxcm/src/feed_tests.rs`'s; the real registry and the engine's money are
//! `crates/bridges/fxcm/tests/fxcm_price_lane_money.rs`'s; the session guard's half is the gatewayhub's
//! (`crates/vike-gatewayhub/src/data/session_guard_bus_tests.rs`).

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use vike_bridge_core::data_client::bus::client::DataClientBusClient;
use vike_bridge_core::data_client::bus::engine::DataClientBusEngine;
use vike_data::{DataClient, DataClientError, DataClientSink, RecordingSink};
use vike_log::poll::wait_for;

use super::FxcmPrices;
use crate::test_support::{ScriptedSession, offer, paced_engine, standard_offers};
use vike_marketdata::Symbol;

/// How long a wait in this file allows before `vike_log::poll::wait_for` fails it.
const WAIT_FOR: Duration = Duration::from_secs(10);

fn stream_on(
    engine: &Arc<DataClientBusEngine<FxcmPrices>>,
) -> (DataClientBusClient<FxcmPrices>, Arc<RecordingSink>) {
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

fn stream(session: &Arc<ScriptedSession>) -> (DataClientBusClient<FxcmPrices>, Arc<RecordingSink>) {
    stream_on(&paced_engine(session))
}

#[test]
fn building_the_stream_asks_the_venue_nothing() {
    let session = ScriptedSession::up(standard_offers());
    let (_stream, sink) = stream(&session);
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(
        session.asked.load(Ordering::SeqCst),
        0,
        "lazy: nothing is read until a pair is asked for"
    );
    assert!(sink.recorded().is_empty());
}

/// **The first price**: a pair asked for is read off the table and reaches the sink two-sided, labelled real-time
/// once whatever the number of its holders, and with both stamps.
#[test]
fn a_subscription_prices_the_pair_and_the_quote_is_labelled_real_time_once() {
    let session = ScriptedSession::up(standard_offers());
    let (mut stream, sink) = stream(&session);
    let id = stream.subscribe_quotes(Symbol::new("USDJPY")).expect("a session is up");
    assert_ne!(stream.subscribe_quotes(Symbol::new("USDJPY")).expect("a second holder"), id);
    wait_for(WAIT_FOR, "two quotes", || sink.quotes().len() >= 2);
    let calls = sink.calls();
    assert_eq!(calls[0], "data_delay:fxcm:USDJPY:quotes:RealTime", "the label goes out first");
    let first = calls.iter().position(|c| c.starts_with("quote:")).expect("a quote");
    assert_eq!(calls[first], "quote:fxcm:USDJPY:150.08/150.12:0x0");
    let quotes = sink.quotes();
    assert!(
        quotes[0].2.local_timestamp > 0 && quotes[0].2.timestamp > 0,
        "both stamps are carried"
    );
    assert!(
        quotes[0].2.timestamp <= quotes[0].2.local_timestamp,
        "a quote is never stamped after its receipt"
    );
    assert_eq!(quotes[0].2.symbol, "USDJPY");
    assert!(sink.quotes().iter().all(|q| q.1 == "USDJPY"), "only the pair asked for is priced");
    // The stream is labelled once, to the holders it has then (one or both here): never once a poll.
    let labels = sink.calls().iter().filter(|c| c.starts_with("data_delay")).count();
    assert!((1..=2).contains(&labels), "{labels} labels: {calls:?}");
}

/// A closed market and a frozen quote are no quote, the price returns with the market, and a pair the table
/// does not list is never priced.
#[test]
fn a_closed_stale_or_missing_pair_emits_nothing_and_the_price_returns() {
    let mut closed = offer("EUR/USD", 1.0998, 1.1002);
    closed.trading_status = "C".to_string();
    let mut frozen = offer("GBP/USD", 1.3498, 1.3502);
    frozen.quote_age_ms = Some(121_000);
    let session = ScriptedSession::up(vec![closed, frozen]);
    let (mut stream, sink) = stream(&session);
    for pair in ["EURUSD", "GBPUSD", "AUDNZD"] {
        stream.subscribe_quotes(Symbol::new(pair)).expect("a subscription is not a price");
    }
    wait_for(WAIT_FOR, "several reads", || session.asked.load(Ordering::SeqCst) >= 4);
    assert!(sink.recorded().is_empty(), "no price: {:?}", sink.calls());
    *session.table.lock().unwrap() = standard_offers();
    wait_for(WAIT_FOR, "the market's return", || sink.quotes().len() >= 2);
    assert!(sink.quotes().iter().all(|q| q.1 == "EURUSD" || q.1 == "GBPUSD"));
}

/// **Quotes only**: every other verb is refused by the venue's caps row (fxcm states no live data: no profile feed
/// venue), before anything is asked.
#[test]
fn every_other_verb_is_refused_before_anything_is_asked() {
    let session = ScriptedSession::up(standard_offers());
    let (mut stream, _sink) = stream(&session);
    let one_minute = vike_marketdata::interval::BarInterval::from_word("1m").expect("an interval");
    for refused in [
        stream.subscribe_bars(Symbol::new("EURUSD"), one_minute),
        stream.subscribe_trades(Symbol::new("EURUSD")),
        stream.subscribe_book(Symbol::new("EURUSD")),
        stream.subscribe_depth(Symbol::new("EURUSD")),
    ] {
        assert!(matches!(refused, Err(DataClientError::Unsupported(_))), "{refused:?}");
    }
    assert_eq!(session.asked.load(Ordering::SeqCst), 0);
}

/// **Idle release**: once the last pair is let go the venue is not read again; a fresh subscription labels afresh.
#[test]
fn an_unsubscribe_stops_the_reads_and_the_quotes_and_a_resubscribe_labels_again() {
    let session = ScriptedSession::up(standard_offers());
    let engine = paced_engine(&session);
    let (mut stream, sink) = stream_on(&engine);
    let id = stream.subscribe_quotes(Symbol::new("EURUSD")).expect("subscribed");
    wait_for(WAIT_FOR, "the first quote", || !sink.quotes().is_empty());
    stream.unsubscribe(id);
    stream.unsubscribe(id); // unknown now: a no-op
    wait_for(WAIT_FOR, "the poll to end", || engine.connections().is_empty());
    // A read already out lands before the poll ends.
    std::thread::sleep(Duration::from_millis(50));
    let (asked, quotes) = (session.asked.load(Ordering::SeqCst), sink.quotes().len());
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(session.asked.load(Ordering::SeqCst), asked, "nothing held, nothing read");
    assert_eq!(sink.quotes().len(), quotes, "a stopped pair is not emitted");

    stream.subscribe_quotes(Symbol::new("EURUSD")).expect("again");
    wait_for(WAIT_FOR, "the re-subscribed quote", || sink.quotes().len() > quotes);
    let labels = sink.calls().iter().filter(|c| c.starts_with("data_delay")).count();
    assert_eq!(labels, 2, "a fresh subscription is labelled afresh");
}

/// **Holders are counted: one leaving holder never stops a pair another still holds**; the pair stops being read only
/// when its LAST holder leaves.
#[test]
fn a_pair_stops_only_when_its_last_holder_leaves() {
    let session = ScriptedSession::up(standard_offers());
    let engine = paced_engine(&session);
    let (mut stream, sink) = stream_on(&engine);
    let first = stream.subscribe_quotes(Symbol::new("EURUSD")).expect("a holder");
    let second = stream.subscribe_quotes(Symbol::new("EURUSD")).expect("another holder");
    stream.unsubscribe(first);
    let quotes = sink.quotes().len();
    wait_for(WAIT_FOR, "the remaining holder's quotes", || sink.quotes().len() > quotes + 1);

    stream.unsubscribe(second);
    wait_for(WAIT_FOR, "the poll to end", || engine.connections().is_empty());
    std::thread::sleep(Duration::from_millis(50));
    let asked = session.asked.load(Ordering::SeqCst);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(
        session.asked.load(Ordering::SeqCst),
        asked,
        "the last holder left: nothing is read"
    );
}

#[test]
fn a_shutdown_stops_every_pair_and_a_fresh_stream_starts_clean() {
    let session = ScriptedSession::up(standard_offers());
    let engine = paced_engine(&session);
    let (mut stream, _sink) = stream_on(&engine);
    stream.subscribe_quotes(Symbol::new("EURUSD")).expect("a");
    stream.subscribe_quotes(Symbol::new("GBPUSD")).expect("b");
    stream.begin_shutdown();
    stream.shutdown();
    wait_for(WAIT_FOR, "the poll to end", || engine.connections().is_empty());
    drop(stream);
    let (mut next, sink) = stream_on(&engine);
    // At once: the closing poll is taken back by the next stream, so a one-connection row refuses nothing here.
    next.subscribe_quotes(Symbol::new("EURUSD")).expect("starts clean");
    wait_for(WAIT_FOR, "the fresh stream's quote", || !sink.quotes().is_empty());
}

/// **Two streams share ONE poll and neither silences the other** (decision 0193, now the engine's holders): what the
/// desk's one consumer place once guarded against cannot happen, so a second stream is no takeover. One stream
/// letting its pair go leaves the other's quotes alone.
#[test]
fn two_streams_share_one_poll_and_neither_silences_the_other() {
    let session = ScriptedSession::up(standard_offers());
    let engine = paced_engine(&session);
    let (mut older, older_sink) = stream_on(&engine);
    let (mut newer, newer_sink) = stream_on(&engine);
    let held = older.subscribe_quotes(Symbol::new("EURUSD")).expect("the first stream");
    newer.subscribe_quotes(Symbol::new("EURUSD")).expect("the second stream");
    newer.subscribe_quotes(Symbol::new("GBPUSD")).expect("a pair of its own");
    wait_for(WAIT_FOR, "both streams' quotes", || {
        older_sink.quotes().iter().any(|q| q.1 == "EURUSD")
            && newer_sink.quotes().iter().any(|q| q.1 == "GBPUSD")
    });
    assert_eq!(engine.connections().len(), 1, "one poll for both");
    assert!(older_sink.quotes().iter().all(|q| q.1 == "EURUSD"), "each stream gets its own pairs");

    older.unsubscribe(held);
    let before = newer_sink.quotes().iter().filter(|q| q.1 == "EURUSD").count();
    wait_for(WAIT_FOR, "the newer stream's pair to go on", || {
        newer_sink.quotes().iter().filter(|q| q.1 == "EURUSD").count() > before
    });
}
