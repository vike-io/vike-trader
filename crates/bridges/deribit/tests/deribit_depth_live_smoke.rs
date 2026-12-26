//! Live smoke for the DOM lane (`DataClient::subscribe_depth` of a session client on deribit's one market-data
//! engine, `vike_deribit::feed::DeribitBus`) — connects to REAL Deribit mainnet (public, keyless, read-only: no auth,
//! no order, no account). `#[ignore]`d so CI never dials the venue; run it explicitly to prove the production path end
//! to end — the engine's connection, the `book.{inst}.100ms` snapshot and change chain and the `l2_snapshot` emission —
//! against the real wire, which the captured-frame unit tests in `src/feed/feed_tests.rs` cannot:
//!
//! ```sh
//! cargo test -p vike-deribit --test integration -- --ignored --nocapture deribit_depth_live_smoke::
//! ```
//!
//! Three instrument shapes are asked for, by USER name (decision 0290), because the lane's inputs differ by shape and
//! not by name: an inverse perpetual (USD-notional contracts, a 0.5 grid), a spot pair (a 1.1 MB snapshot, a 0.01
//! grid) and a name no kept row holds (refused in words, nothing dialled).

use std::sync::Arc;
use std::time::{Duration, Instant};

use vike_bridge_core::data_client::bus::client::DataClientBusClient;
use vike_bridge_core::data_client::bus::engine::DataClientBusEngine;
use vike_data::{DataClient, RecordingSink};
use vike_deribit::feed::{DeribitBus, engine_row_for_tests};
use vike_log::poll::wait_until;
use vike_marketdata::Symbol;

/// deribit's engine on the seed's mainnet rows, with the committed listing held as the kept list.
fn engine() -> Arc<DataClientBusEngine<DeribitBus>> {
    vike_deribit::names::hold_deribit_kept_rows();
    let seed = vike_venues::venue_urls::VenueUrls::seed("deribit");
    let bus = DeribitBus::new(&seed).expect("the seed's live rows");
    Arc::new(DataClientBusEngine::new(bus, engine_row_for_tests(1)).expect("served"))
}

/// Subscribe `symbol`'s DOM lane, wait for `want` snapshots, stop it, and hand back the sink — so a
/// test reads what the lane actually published rather than what it was told.
fn stream(symbol: &str, want: usize, within: Duration) -> (Arc<RecordingSink>, bool, Duration) {
    let sink = Arc::new(RecordingSink::default());
    let mut feeds = DataClientBusClient::new(engine(), sink.clone(), || {});
    let id = feeds.subscribe_depth(Symbol::new(symbol)).expect("subscribe_depth holds the book");
    let flowing = wait_until(within, || sink.l2_snapshots().len() >= want);
    // The let-go never blocks: the engine stops a stream nobody holds on its own connection's thread.
    let stopping = Instant::now();
    feeds.unsubscribe(id);
    let stopped_in = stopping.elapsed();
    feeds.shutdown();
    (sink, flowing, stopped_in)
}

#[test]
#[ignore = "hits real Deribit mainnet WS; run explicitly with --ignored"]
fn the_dom_lane_streams_a_live_ladder_for_the_inverse_perpetual() {
    let (sink, flowing, stopped_in) = stream("BTCUSD.P", 3, Duration::from_secs(20));
    assert!(flowing, "no three l2 snapshots from BTCUSD.P within 20 s");
    let snaps = sink.l2_snapshots();
    let (venue, symbol, tick, bids, asks, ts) = snaps.last().expect("a snapshot");
    println!(
        "{} snapshots; last: tick {tick}, {} bids / {} asks, best {:?} / {:?}, ts {ts}; stopped in {stopped_in:?}",
        snaps.len(),
        bids.len(),
        asks.len(),
        bids.first(),
        asks.first()
    );
    assert_eq!((venue.as_str(), symbol.as_str()), ("deribit", "BTCUSD.P"));
    assert!((*tick - 0.5).abs() < 1e-9, "BTC-PERPETUAL trades on a 0.5 grid, got {tick}");
    assert!((50..=200).contains(&bids.len()), "bids published: {}", bids.len());
    assert!((50..=200).contains(&asks.len()), "asks published: {}", asks.len());
    assert!(bids[0].price < asks[0].price, "a real resting book is not crossed");
    assert!(bids.windows(2).all(|w| w[0].price > w[1].price), "bids descend from the best");
    assert!(asks.windows(2).all(|w| w[0].price < w[1].price), "asks ascend from the best");
    assert!(bids.iter().chain(asks).all(|l| l.qty > 0.0), "a published level has a size");
    assert!(*ts > 0, "stamped");
    assert!(stopped_in < Duration::from_secs(1), "the let-go took {stopped_in:?}");
}

#[test]
#[ignore = "hits real Deribit mainnet WS; run explicitly with --ignored"]
fn the_dom_lane_streams_a_live_ladder_for_a_spot_pair() {
    // The spot snapshot is 1.1 MB (23,912 bids / 18,450 asks measured 2026-10-04): give it room.
    let (sink, flowing, stopped_in) = stream("BTCUSDC", 3, Duration::from_secs(30));
    assert!(flowing, "no three l2 snapshots from BTCUSDC within 30 s");
    let snaps = sink.l2_snapshots();
    let (venue, symbol, tick, bids, asks, _) = snaps.last().expect("a snapshot");
    println!(
        "{} snapshots; last: tick {tick}, {} bids / {} asks; stopped in {stopped_in:?}",
        snaps.len(),
        bids.len(),
        asks.len()
    );
    assert_eq!((venue.as_str(), symbol.as_str()), ("deribit", "BTCUSDC"));
    assert!((*tick - 0.01).abs() < 1e-6, "BTC_USDC trades on a 0.01 grid, got {tick}");
    // A deep spot book: the lane publishes its DEPTH_LEVELS cap, not the whole of it.
    assert_eq!((bids.len(), asks.len()), (200, 200), "capped at the lane's top-N");
    assert!(bids[0].price < asks[0].price);
    assert!(stopped_in < Duration::from_secs(1), "the let-go took {stopped_in:?}");
}

#[test]
#[ignore = "hits real Deribit mainnet WS; run explicitly with --ignored"]
fn a_name_no_kept_row_holds_is_refused_and_nothing_dials() {
    let engine = engine();
    let mut feeds =
        DataClientBusClient::new(Arc::clone(&engine), Arc::new(RecordingSink::default()), || {});
    let refused = feeds.subscribe_depth(Symbol::new("NOT-AN-INSTRUMENT"));
    assert!(refused.is_err(), "{refused:?}");
    assert!(engine.connections().is_empty(), "nothing dialled");
}
