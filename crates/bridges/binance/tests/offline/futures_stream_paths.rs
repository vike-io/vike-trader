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
//! stream reaches its route through the engine's own dial.
//!
//! Kill proof: empty `crates/bridges/binance/src/feed/mod.rs`'s `PATHS`' `perp_market_path` and
//! `perp_public_path` (the legacy layout) and the perp tests read `/stream?...` with no class path and fail.

use vike_binance::family::UrlTable;
use vike_data::DataClient;
use vike_marketdata::Symbol;
use vike_marketdata::interval::BarInterval;

use super::engine_loopback::{binance_urls, client, targets, venue};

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
