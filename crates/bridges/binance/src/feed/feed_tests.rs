//! Binance's delta on the one market-data engine: its rows, its streams' routes and names, its seeds and their weight,
//! and its perp naming. What every venue's engine does (placement, routing, the books, the seed gate, the warm-ups) is
//! the engine's own suite (`crates/vike-bridge-core/src/data_client/bus/engine_tests.rs`).

use std::sync::Arc;

use vike_bridge_core::data_client::bus::client::{DataClientBusClient, DataClientBusClientVenue};
use vike_bridge_core::data_client::bus::engine::{
    DataClientBusEngine, DataClientBusStream, DataClientBusVenue, row_for_tests,
};
use vike_bridge_core::market_feed_pins;
use vike_data::RecordingSink;
use vike_data::market_data_limits::MarketDataClass;
use vike_marketdata::Symbol;
use vike_marketdata::interval::BarInterval;
use vike_venues::venue_rate_limits::VenueRateLimitsMarket;

use super::{BinanceBus, MARK_STREAM_DEFAULT_ON};
use crate::family::feed::bus::{FamilyBus, FamilyBusVenue};

fn bus() -> FamilyBus<BinanceBus> {
    // a stream is named by USER name, read off its kept row (decision 0290): the tests' one list
    crate::instrument::names::kept_list_for_tests();
    FamilyBus(
        BinanceBus::new(&vike_venues::venue_urls::VenueUrls::seed("binance"))
            .expect("the seed holds every row"),
    )
}

/// The URL a connection carrying `stream` alone dials.
fn dialled(stream: DataClientBusStream) -> String {
    let bus = bus();
    let wire = bus.wire(&stream).expect("binance routes the stream");
    bus.dial_url(&wire.route, &[&wire.name])
}

fn book(symbol: &str) -> DataClientBusStream {
    DataClientBusStream::Book(Symbol::new(symbol))
}

/// A venue half over a table without binance's rows is refused at construction, naming the row: nothing is dialled on
/// a guessed host.
#[test]
fn a_feed_without_its_address_rows_is_refused() {
    let empty = vike_venues::venue_urls::VenueUrls::default();
    let why = BinanceBus::new(&empty).err().expect("no row, no feed").to_string();
    assert!(why.contains("live data ws product=spot"), "{why}");
}

/// Binance's caps row serves no lossless book, so its session client refuses it before any stream is held (its
/// quotes are the `@bookTicker` top-of-book stream).
#[test]
fn the_book_is_unsupported() {
    let engine = DataClientBusEngine::new(bus(), row_for_tests("binance", 1)).expect("served");
    let client =
        DataClientBusClient::new(Arc::new(engine), Arc::new(RecordingSink::default()), || {});
    market_feed_pins::refuses_book(client, "BTCUSDT");
}

/// **The routes and names of every class** (decision 0251): spot on `stream.binance.com`; a perp's book, top and raw
/// trades on the futures PUBLIC path, its klines and mark on the MARKET path; each on the combined endpoint.
#[test]
fn every_stream_rides_its_class_route() {
    let interval = BarInterval::from_word("1m").expect("1m");
    let perp = Symbol::new("BTCUSDT.P");
    for (stream, url) in [
        (book("BTCUSDT"), "wss://stream.binance.com:9443/stream?streams=btcusdt@depth@100ms"),
        (book("BTCUSDT.P"), "wss://fstream.binance.com/public/stream?streams=btcusdt@depth@100ms"),
        (
            DataClientBusStream::Top(perp),
            "wss://fstream.binance.com/public/stream?streams=btcusdt@bookTicker",
        ),
        (
            DataClientBusStream::Trades(perp),
            "wss://fstream.binance.com/public/stream?streams=btcusdt@trade",
        ),
        (
            DataClientBusStream::Bars(perp, interval),
            "wss://fstream.binance.com/market/stream?streams=btcusdt@kline_1m",
        ),
        (
            DataClientBusStream::Mark(perp),
            "wss://fstream.binance.com/market/stream?streams=btcusdt@markPrice@1s",
        ),
        (
            DataClientBusStream::Bars(Symbol::new("BTCUSDT"), interval),
            "wss://stream.binance.com:9443/stream?streams=btcusdt@kline_1m",
        ),
        // A dated USDⓈ-M USER name reaches the futures stream by its kept row (decision 0290), never the spot one.
        (
            book("BTCUSDT_261225"),
            "wss://fstream.binance.com/public/stream?streams=btcusdt_261225@depth@100ms",
        ),
        // The pump's shallow book is the venue's top-20 snapshot stream, on the book's route.
        (
            DataClientBusStream::ShallowBook(perp),
            "wss://fstream.binance.com/public/stream?streams=btcusdt@depth20@100ms",
        ),
        (
            DataClientBusStream::ShallowBook(Symbol::new("BTCUSDT")),
            "wss://stream.binance.com:9443/stream?streams=btcusdt@depth20@100ms",
        ),
    ] {
        assert_eq!(dialled(stream), url, "{stream:?}");
    }
    // No stream is named with the lane suffix, and spot has no mark.
    assert!(bus().wire(&DataClientBusStream::Mark(Symbol::new("BTCUSDT"))).is_err());
    // The book's and the top's connections are two: a top reset costs the book nothing.
    let (b, t) = (
        bus().wire(&book("BTCUSDT.P")).unwrap(),
        bus().wire(&DataClientBusStream::Top(perp)).unwrap(),
    );
    assert_eq!(b.route, t.route);
    assert_ne!(DataClientBusStream::Top(perp).class(), book("BTCUSDT.P").class());
}

/// **A COIN-M name's streams dial `dstream` and its book seeds from `dapi`**; every other symbol keeps
/// [`super::BinanceTables::linear`]. The hosts were measured from the dev box 2026-11-08: `dstream.binance.com`
/// answers every one of these streams for `btcusd_perp`, and `fstream` lists no COIN-M symbol.
#[test]
fn a_coin_m_name_dials_dstream_and_seeds_from_dapi() {
    use crate::family::feed::tick::trades::trades_rest_url;
    use crate::feed::tick::depth_snapshot_url_for;
    let coin_m = Symbol::new("BTCUSD.P");
    assert_eq!(
        dialled(DataClientBusStream::Bars(coin_m, BarInterval::from_word("1m").expect("1m"))),
        "wss://dstream.binance.com/market/stream?streams=btcusd_perp@kline_1m"
    );
    assert_eq!(
        dialled(DataClientBusStream::Mark(coin_m)),
        "wss://dstream.binance.com/market/stream?streams=btcusd_perp@markPrice@1s"
    );
    assert_eq!(
        dialled(book("BTCUSD.P")),
        "wss://dstream.binance.com/public/stream?streams=btcusd_perp@depth@100ms"
    );
    assert_eq!(
        dialled(DataClientBusStream::Trades(coin_m)),
        "wss://dstream.binance.com/public/stream?streams=btcusd_perp@trade"
    );
    let urls = bus().0.family("BTCUSD_PERP.P").urls;
    assert_eq!(
        trades_rest_url(&urls, "BTCUSD_PERP", true, 1000),
        "https://dapi.binance.com/dapi/v1/trades?symbol=BTCUSD_PERP&limit=1000"
    );
    let tables = super::seeded_tables();
    assert_eq!(
        depth_snapshot_url_for(&tables, true, "BTCUSD_PERP"),
        "https://dapi.binance.com/dapi/v1/depth?symbol=BTCUSD_PERP&limit=1000"
    );
    assert_eq!(
        depth_snapshot_url_for(&tables, true, "BTCUSDT"),
        "https://fapi.binance.com/fapi/v1/depth?symbol=BTCUSDT&limit=1000"
    );
    assert_eq!(
        depth_snapshot_url_for(&tables, false, "BTCUSDT"),
        "https://api.binance.com/api/v3/depth?symbol=BTCUSDT&limit=1000"
    );
    // A COIN-M quarterly is the same book; a USDⓈ-M perpetual, a USDⓈ-M quarterly and spot keep the linear table.
    assert_eq!(bus().0.family("BTCUSD_261225.P").urls, urls);
    for symbol in ["BTCUSDT.P", "BTCUSDT_261225.P", "BTCUSDT"] {
        assert_eq!(
            bus().0.family(symbol),
            crate::feed::tick::trades::spec(tables.linear),
            "{symbol}"
        );
    }
}

/// **A seed spends its own REST host's pool at its own weight**: spot `api` 50, USDⓈ-M `fapi` and COIN-M `dapi` 20,
/// each a pool of its own (one gate each).
#[test]
fn a_seed_spends_its_hosts_pool() {
    let cost = |symbol| bus().seed_cost(&book(symbol));
    let spot = cost("BTCUSDT");
    assert_eq!(
        (spot.pool, spot.market, spot.weight),
        ("binance-api", VenueRateLimitsMarket::Spot, 50)
    );
    let usdm = cost("BTCUSDT.P");
    assert_eq!(
        (usdm.pool, usdm.market, usdm.weight),
        ("binance-fapi", VenueRateLimitsMarket::Perp, 20)
    );
    let coin_m = cost("BTCUSD.P");
    assert_eq!(
        (coin_m.pool, coin_m.market, coin_m.weight),
        ("binance-dapi", VenueRateLimitsMarket::Perp, 20)
    );
}

/// The pairing PREDICATE (mark-slot semantics, W2-T4): only a futures-lane name pairs a mark stream (the client adds
/// the venue's `mark_streams` row). Spot has no venue mark price at all.
#[test]
fn only_perps_pair_a_mark_stream() {
    assert!(bus().pairs_mark("BTCUSDT.P"));
    assert!(bus().pairs_mark("BTCUSD.P"), "the COIN-M perpetual, by its user name");
    assert!(
        bus().pairs_mark("BTCUSDT_261225"),
        "a dated future is on the futures lane by its kept row"
    );
    assert!(!bus().pairs_mark("BTCUSD_PERP.P"), "a lane name is no user name");
    assert!(!bus().pairs_mark("BTCUSDT"), "spot has no mark price");
}

/// The spot streams' `serverShutdown`, raw or combined, is the announced close in the venue's words; a kline, an
/// aggTrade, a futures event and a frame merely naming it are not. Only a spot connection arms the hook.
#[test]
fn server_shutdown_is_the_only_market_notice_and_spot_only() {
    let raw = r#"{"e":"serverShutdown","E":1770123456789,"T":1770124000000}"#;
    let combined = r#"{"stream":"!serverShutdown","data":{"e":"serverShutdown","E":1,"T":2}}"#;
    for frame in [raw, combined] {
        let words = super::market_server_shutdown_notice(frame).expect("the notice");
        assert!(words.contains("serverShutdown"), "{words}");
    }
    for other in [
        r#"{"e":"kline","E":1,"s":"BTCUSDT","k":{"t":1,"o":"1","h":"1","l":"1","c":"1","v":"1","x":false}}"#,
        r#"{"e":"aggTrade","E":1,"s":"BTCUSDT","a":1,"p":"1","q":"1","T":1,"m":true}"#,
        r#"{"e":"markPriceUpdate","E":1,"s":"BTCUSDT","p":"1"}"#,
        r#"{"e":"aggTrade","s":"serverShutdown"}"#,
        "serverShutdown",
    ] {
        assert_eq!(super::market_server_shutdown_notice(other), None, "{other}");
    }
    let armed = |symbol: &str| {
        let wire = bus().wire(&book(symbol)).expect("routed");
        bus().session(MarketDataClass::Book, &wire.route).notice.is_some()
    };
    assert!(armed("BTCUSDT"), "spot");
    assert!(!armed("BTCUSDT.P"), "USDⓈ-M documents no notice");
}

/// The default this feed runs and the one `config show` prints are ONE fact: the charter constant is
/// `venue.binance.mark_streams`'s declared default, and the venue half hands it to the client.
#[test]
fn the_charter_default_is_the_declared_fields() {
    market_feed_pins::charter_default_is_declared("binance", MARK_STREAM_DEFAULT_ON);
    assert_eq!(
        <FamilyBus<BinanceBus> as DataClientBusClientVenue>::MARK_STREAMS_DEFAULT_ON,
        MARK_STREAM_DEFAULT_ON
    );
    assert_eq!(<BinanceBus as FamilyBusVenue>::KEEPALIVE, None, "the server pings every book");
}
