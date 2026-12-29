//! **A Binance perpetual's kline, mark-price, depth and trade streams dial the path their stream class lives on**
//! (decision 0251).
//!
//! Binance's USDⓈ-M futures socket is routed by stream class since its March 2026 upgrade (changelog
//! entries 2026-03-05 and 2026-04-02): the legacy `/ws/<stream>` path the family used to dial keeps
//! answering and delivers the PUBLIC class
//! only (bookTicker, depth, `trade`), while kline, markPrice and aggTrade need `/market/ws/<stream>`.
//! Measured 2026-10-31 from the production node's own address, 5 s windows, frames on the legacy
//! path against `/market`: `kline_1m` 0 against 11, `markPrice@1s` 0 against 6, `aggTrade` 0 against
//! 52. The socket opens, no error comes back, and the lane retries for ever on a feed that never
//! speaks, so a perpetual mount heard no bar and no mark.
//!
//! These tests subscribe a session client of the one market-data engine (decision 0333) through the family's REAL
//! routing against a loopback listener wearing Binance's own `UrlTable` (only the host replaced) and read the request
//! target of each dial, so the path is what the shipped code builds, not a copy of it. The pure routes are pinned
//! beside the code (`crates/bridges/binance/src/feed/feed_tests.rs`); what only this file can say is that a lane's
//! stream reaches its route through the engine's own dial. The tick pump's book is held the same way, and its frames
//! are pushed too: it is the venue's top-20 snapshot stream, built with no REST seed.
//!
//! Kill proof: empty `crates/bridges/binance/src/feed/mod.rs`'s `PATHS`' `perp_market_path` and
//! `perp_public_path` (the legacy layout) and the perp tests read `/stream?...` with no class path and fail.

use std::time::{Duration, Instant};

use vike_binance::family::UrlTable;
use vike_binance::family::feed::bus::FamilyBus;
use vike_bridge_core::data_client::bus::client::hold_ticks;
use vike_bridge_core::data_client::bus::engine::{DataClientBusEngine, row_for_tests};
use vike_data::DataClient;
use vike_marketdata::interval::BarInterval;
use vike_marketdata::{L2BookLevel, Symbol};

use super::engine_loopback::{Loopback, binance_urls, client, targets, venue};

/// Binance's table with its futures host replaced; the class paths stay Binance's own.
fn perp_host(host: &'static str) -> UrlTable {
    UrlTable { perp_websocket: host, ..binance_urls() }
}

/// kline and markPrice are MARKET class: a perp's bars and the mark they pair dial `/market`.
#[test]
fn the_perp_kline_and_mark_streams_dial_the_market_path() {
    let (host, dialled) = venue(&[]);
    let (mut feeds, _sink) = client(perp_host(host));
    feeds
        .subscribe_bars(Symbol::new("BTCUSDT.P"), BarInterval::from_word("1m").expect("1m"))
        .expect("held");
    assert_eq!(
        targets(&dialled),
        ["/market/stream?streams=btcusdt@kline_1m", "/market/stream?streams=btcusdt@markPrice@1s"]
    );
}

/// depth is PUBLIC class: it still answered on the legacy path, and moves with the layout so the recorder's depth tape
/// does not depend on a path Binance has announced it retires.
#[test]
fn the_perp_depth_stream_dials_the_public_path() {
    let (host, dialled) = venue(&[]);
    let (mut feeds, _sink) = client(perp_host(host));
    feeds.subscribe_depth(Symbol::new("BTCUSDT.P")).expect("held");
    assert_eq!(targets(&dialled), ["/public/stream?streams=btcusdt@depth@100ms"]);
}

/// A perp's trades ride the futures host's PUBLIC `@trade` and a spot symbol's the spot host's `@trade` (Binance's raw
/// lane on every book), each on its own row's table.
#[test]
fn the_trade_stream_dials_the_hosts_of_its_own_table() {
    let (host, dialled) = venue(&[]);
    let (mut feeds, _sink) = client(perp_host(host));
    feeds.subscribe_trades(Symbol::new("BTCUSDT.P")).expect("held");
    assert_eq!(targets(&dialled), ["/public/stream?streams=btcusdt@trade"]);
    let (host, dialled) = venue(&[]);
    let (mut feeds, _sink) = client(UrlTable { spot_websocket: host, ..binance_urls() });
    feeds.subscribe_trades(Symbol::new("BTCUSDT")).expect("held");
    assert_eq!(targets(&dialled), ["/stream?streams=btcusdt@trade"]);
}

/// Spot has no classes: the kline stream of a spot symbol keeps the one spot host, and pairs no mark.
#[test]
fn the_spot_kline_stream_keeps_its_one_path() {
    let (host, dialled) = venue(&[]);
    let (mut feeds, _sink) = client(UrlTable { spot_websocket: host, ..binance_urls() });
    feeds
        .subscribe_bars(Symbol::new("BTCUSDT"), BarInterval::from_word("1m").expect("1m"))
        .expect("held");
    assert_eq!(targets(&dialled), ["/stream?streams=btcusdt@kline_1m"]);
}

/// **The pump's book is the top-20 snapshot stream on the PUBLIC path, and it seeds nothing** (the socket-per-venue spec's question 3):
/// the pump (`hold_ticks`) holds `@depth20@100ms`, and its book is each frame's whole book, the newer one replacing the
/// older whole, a malformed frame between them replacing nothing. No REST seed is asked: the loopback's would fail and
/// no book would come. The frames are the venue's documented shape, not captures.
#[test]
fn the_pumps_book_is_the_top_20_snapshot_and_seeds_nothing() {
    const FRAMES: &[(&str, &str)] = &[
        (
            "btcusdt@depth20@100ms",
            r#"{"e":"depthUpdate","E":1571889248277,"T":1571889248276,"s":"BTCUSDT","U":390497796,"u":390497878,"pu":390497794,"b":[["7403.89","0.002"],["7403.80","1.000"]],"a":[["7405.96","3.340"]]}"#,
        ),
        ("btcusdt@depth20@100ms", r#"{"e":"depthUpdate","u":"no sequence","b":[],"a":[]}"#),
        (
            "btcusdt@depth20@100ms",
            r#"{"e":"depthUpdate","E":1571889248377,"T":1571889248376,"s":"BTCUSDT","U":390497879,"u":390497950,"pu":390497878,"b":[["7404.10","0.500"]],"a":[["7405.00","2.000"],["7405.96","1.000"]]}"#,
        ),
    ];
    let (host, dialled) = venue(FRAMES);
    let engine = DataClientBusEngine::new(
        FamilyBus(Loopback { urls: perp_host(host) }),
        row_for_tests("binance", 1),
    )
    .expect("served");
    let (events, mut rx) = vike_execution::event_channel(64);
    let ticks =
        vike_execution::TickSender { ingest: events.ingest.clone(), lanes: Default::default() };
    let _pump = hold_ticks(&engine, "BTCUSDT.P", Some(0.01), ticks).expect("the pump's streams");
    let mut books = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(15);
    while books.len() < 2 {
        assert!(Instant::now() < deadline, "the pump's books: {books:?}");
        match rx.try_recv() {
            Ok(vike_execution::Ingest::Book(u)) => {
                books.push((u.book.last_sequence, u.book.top_n(usize::MAX)));
            }
            Ok(_) => {}
            Err(_) => std::thread::sleep(Duration::from_millis(20)),
        }
    }
    let level = L2BookLevel::new;
    assert_eq!(
        books,
        [
            (
                390497878,
                (vec![level(7403.89, 0.002), level(7403.8, 1.0)], vec![level(7405.96, 3.34)])
            ),
            (390497950, (vec![level(7404.1, 0.5)], vec![level(7405.0, 2.0), level(7405.96, 1.0)])),
        ],
        "each book is its frame's, whole: nothing of the first stands in the second"
    );
    assert!(
        targets(&dialled).contains(&"/public/stream?streams=btcusdt@depth20@100ms".to_string()),
        "the book dials the public path"
    );
    assert_eq!(engine.sockets().seeds, 0, "no REST seed was asked");
}
