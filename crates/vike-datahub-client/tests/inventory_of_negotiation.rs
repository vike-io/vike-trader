//! The CAPABILITY NEGOTIATION of the inventory of named kinds and venues ([`Request::InventoryOf`],
//! [`FEATURE_INVENTORY_OF`]), decision 0112's three legs:
//!
//! - **the advertisement is a BUILD fact** — the real `serve` advertises it and answers exactly the inventory's rows
//!   of those kinds and venues, in its order, through `DatahubClient` and through `HistoryStoreDatahub`;
//! - **new client, server without the capability** — nothing new is sent: `DatahubClient::inventory_of` answers
//!   `None`, and the seam asks the whole `Inventory` (one frame) and keeps those rows on its own side.
//!
//! Loopback + in-memory only.

use std::sync::Arc;
use vike_marketdata::Bar;
use vike_marketdata::interval::{BarInterval, TimeUnit};
use vike_model::{SeriesOrigin, StoreKindId, SymbolProperties, Venue};

use vike_data::{HistoryStore, HistoryStoreMemory, SeriesCoverage, SeriesId};
use vike_datahub_client::proto::{FEATURE_INVENTORY_OF, Request, Response, request_kind};
use vike_datahub_client::{DatahubClient, HistoryStoreDatahub};

use vike_datahub::test_support::spawn_server;
use vike_datahub_client::test_support::spawn_fake_peer;

/// Bars of two venues, a properties tape, and a token's grid under a venue no ask below names.
fn store() -> HistoryStoreMemory {
    let store = HistoryStoreMemory::new();
    let minute = BarInterval::Time { count: 1, unit: TimeUnit::Minute };
    let bars = [Bar::ohlcv(60_000, 1.0, 1.0, 1.0, 1.0, 1.0)];
    for (venue, symbol) in
        [(Venue::Binance, "BTCUSDT"), (Venue::Binance, "ETHUSDT"), (Venue::Okx, "BTC-USDT")]
    {
        store.append_bars(SeriesOrigin::venue(venue), symbol, minute, &bars, None).unwrap();
    }
    let grid = [(1, SymbolProperties::default())];
    store
        .append_symbol_properties(SeriesOrigin::venue(Venue::Binance), "BTCUSDT", &grid, None)
        .unwrap();
    store
        .append_symbol_properties(SeriesOrigin::venue(Venue::Polymarket), "0xTOK", &grid, None)
        .unwrap();
    store
}

/// The `kind/venue/symbol` of each row, in its order.
fn keys(rows: &[(SeriesId, SeriesCoverage)]) -> Vec<String> {
    rows.iter().map(|(id, _)| format!("{}/{}/{}", id.kind, id.venue, id.symbol)).collect()
}

/// Leg 1: the REAL server advertises `inventory_of` and answers the rows of exactly the named kinds and venues; an
/// empty list names nothing; the seam answers what the store's own default answers.
#[test]
fn the_server_answers_the_named_kinds_and_venues_alone() {
    let store = Arc::new(store());
    let addr = spawn_server(Arc::clone(&store) as Arc<dyn HistoryStore + Send + Sync>);
    let mut client = DatahubClient::connect(addr).expect("handshake");
    assert!(client.serves_inventory_of(), "{:?}", client.features());

    let binance = [SeriesOrigin::venue(Venue::Binance)];
    let bars = client.inventory_of(&[StoreKindId::Bar], &binance).unwrap().expect("served");
    assert_eq!(keys(&bars), ["bar/binance/BTCUSDT", "bar/binance/ETHUSDT"]);
    let both = client
        .inventory_of(&[StoreKindId::Bar, StoreKindId::Properties], &binance)
        .unwrap()
        .expect("served");
    assert_eq!(
        keys(&both),
        ["bar/binance/BTCUSDT", "bar/binance/ETHUSDT", "properties/binance/BTCUSDT"]
    );
    assert!(client.inventory_of(&[], &binance).unwrap().expect("served").is_empty(), "no kind");

    let remote = HistoryStoreDatahub::new(addr.to_string());
    let (kinds, venues) = (
        [StoreKindId::Bar],
        [SeriesOrigin::venue(Venue::Binance), SeriesOrigin::venue(Venue::Okx)],
    );
    assert_eq!(
        remote.inventory_of(&kinds, &venues).unwrap(),
        store.inventory_of(&kinds, &venues).unwrap(),
        "the seam answers what the store answers"
    );
}

/// Leg 2: a server without `inventory_of` is sent NOTHING new — the direct read answers `None` having sent nothing,
/// and the seam asks the whole `Inventory` (one frame) and keeps the named kinds and venues here.
#[test]
fn an_older_server_is_asked_its_inventory_and_kept_here() {
    let inventory = store().inventory().unwrap();
    let (kinds, venues) = ([StoreKindId::Bar], [SeriesOrigin::venue(Venue::Okx)]);

    let (addr, rx, handle) = spawn_fake_peer(Vec::new(), |_| None);
    let mut client = DatahubClient::connect(addr).expect("handshake");
    assert_eq!(client.inventory_of(&kinds, &venues), Ok(None), "an older server");
    drop(client);
    assert!(rx.recv().expect("fake reports").is_empty(), "nothing was sent");
    handle.join().expect("fake joins");

    let (addr, rx, handle) = spawn_fake_peer(Vec::new(), {
        let inventory = inventory.clone();
        move |r| matches!(r, Request::Inventory).then(|| Response::Inventory(inventory.clone()))
    });
    let remote = HistoryStoreDatahub::new(addr.to_string());
    assert_eq!(keys(&remote.inventory_of(&kinds, &venues).unwrap()), ["bar/okx/BTC-USDT"]);
    drop(remote);
    let asked: Vec<&str> = rx.recv().expect("fake reports").iter().map(request_kind).collect();
    assert_eq!(asked, ["Inventory"], "one whole-inventory read, no new verb");
    handle.join().expect("fake joins");
}

/// The advertised word is the one the client reads.
#[test]
fn the_word_is_inventory_of() {
    assert_eq!(FEATURE_INVENTORY_OF, "inventory_of");
}
