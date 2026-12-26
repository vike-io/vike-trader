//! The CAPABILITY NEGOTIATION of one symbol's properties records over a range ([`Request::ScanProperties`],
//! [`FEATURE_SCAN_PROPERTIES`]), decision 0112's three legs:
//!
//! - **the advertisement is a BUILD fact** — the real `serve` advertises it and answers exactly the store's scan, each
//!   record with its timestamp, through `DatahubClient` and through `HistoryStoreDatahub`; the point-in-time read an
//!   older client sends (`PropertiesAsOf`) still answers beside it;
//! - **new client, server without the capability** — nothing new is sent: `DatahubClient::scan_properties` answers
//!   `None`, and the seam answers `HistoryStoreError::Unsupported`, which a backtest reads as "ask day by day".
//!
//! Loopback + in-memory only.

use std::sync::Arc;
use vike_model::{SeriesOrigin, SymbolProperties, Venue};

use vike_data::{HistoryStore, HistoryStoreError, HistoryStoreMemory, TimestampRange};
use vike_datahub_client::proto::FEATURE_SCAN_PROPERTIES;
use vike_datahub_client::{DatahubClient, HistoryStoreDatahub};

use vike_datahub::test_support::spawn_server;
use vike_datahub_client::test_support::spawn_fake_peer;

const BINANCE: SeriesOrigin = SeriesOrigin::venue(Venue::Binance);

/// A record of tick `tick`.
fn record(tick: f64) -> SymbolProperties {
    SymbolProperties { tick_size: tick, ..Default::default() }
}

/// Three records of one symbol whose tick changes, and one of another symbol.
fn store() -> HistoryStoreMemory {
    let store = HistoryStoreMemory::new();
    let tape = [(1_000, record(0.1)), (5_000, record(0.05)), (9_000, record(0.01))];
    store.append_symbol_properties(BINANCE, "BTCUSDT", &tape, None).unwrap();
    store.append_symbol_properties(BINANCE, "ETHUSDT", &[(2_000, record(0.5))], None).unwrap();
    store
}

/// Leg 1: the REAL server advertises `scan_properties` and answers the store's own scan — bounds inclusive, an open
/// bound unbounded, another symbol's records never; the seam answers the same; `PropertiesAsOf` still answers.
#[test]
fn the_server_answers_the_store_scan_with_timestamps() {
    let store = Arc::new(store());
    let addr = spawn_server(Arc::clone(&store) as Arc<dyn HistoryStore + Send + Sync>);
    let mut client = DatahubClient::connect(addr).expect("handshake");
    assert!(client.serves_scan_properties(), "{:?}", client.features());

    for range in [
        TimestampRange::of(1_000, 5_000),
        TimestampRange { start: Some(4_000), end: None },
        TimestampRange::all(),
        TimestampRange::of(6_000, 8_000),
    ] {
        let want = store.scan_symbol_properties(BINANCE, "BTCUSDT", range).unwrap();
        let got = client.scan_properties("binance", "BTCUSDT", range).unwrap().expect("served");
        assert_eq!(got, want, "{range:?}");
        let remote = HistoryStoreDatahub::new(addr.to_string());
        assert_eq!(remote.scan_symbol_properties(BINANCE, "BTCUSDT", range).unwrap(), want);
    }
    let both = client.scan_properties("binance", "BTCUSDT", TimestampRange::of(1_000, 5_000));
    assert_eq!(both.unwrap().expect("served"), [(1_000, record(0.1)), (5_000, record(0.05))]);

    assert_eq!(client.properties_as_of("binance", "BTCUSDT", 6_000).unwrap(), Some(record(0.05)));
}

/// Leg 2: a server without `scan_properties` is sent NOTHING — the direct read answers `None`, the seam a capability
/// answer naming the method.
#[test]
fn an_older_server_is_sent_nothing_and_the_seam_answers_unsupported() {
    let (addr, rx, handle) = spawn_fake_peer(Vec::new(), |_| None);
    let mut client = DatahubClient::connect(addr).expect("handshake");
    assert!(!client.serves_scan_properties());
    assert_eq!(client.scan_properties("binance", "BTCUSDT", TimestampRange::all()), Ok(None));
    drop(client);
    assert!(rx.recv().expect("fake reports").is_empty(), "nothing was sent");
    handle.join().expect("fake joins");

    let (addr, rx, handle) = spawn_fake_peer(Vec::new(), |_| None);
    let remote = HistoryStoreDatahub::new(addr.to_string());
    match remote.scan_symbol_properties(BINANCE, "BTCUSDT", TimestampRange::all()) {
        Err(HistoryStoreError::Unsupported(why)) => {
            assert!(why.contains("datahub.scan_properties.not_offered"), "{why}");
        }
        other => panic!("a capability answer, got {other:?}"),
    }
    drop(remote);
    assert!(rx.recv().expect("fake reports").is_empty(), "nothing was sent");
    handle.join().expect("fake joins");
}

/// The advertised word is the one the client reads.
#[test]
fn the_word_is_scan_properties() {
    assert_eq!(FEATURE_SCAN_PROPERTIES, "scan_properties");
}
