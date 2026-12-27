//! Live Binance MARKET data → the vike-core tick/L2 lanes (R8 HFT track): the venue's REST half of the pump the one
//! market-data engine runs (`vike_bridge_core::data_client::bus::client::hold_ticks` over binance's engine,
//! decision 0333): `<sym>@bookTicker` → `TickQuote` (on_tick_quote), `<sym>@trade` → `TickTrade` (on_tick_trade),
//! `<sym>@depth20@100ms` → `L2Book` (on_l2_book, the top-20 snapshot: no REST seed), three streams of three classes,
//! each shared with every other holder of it. A bare symbol is the SPOT book; a `.P` symbol (the lane twin
//! `binance#PERP`'s `BTCUSDT.P`) is the USDⓈ-M perpetual's, on the futures hosts, and a COIN-M one (`BTCUSD_PERP.P`) the
//! COIN-M book's, on `dstream` (`crate::feed::BinanceTables::urls_for`).
//!
//! What stays HERE is exactly the Binance-specific part: the depth paths and their weights (the hosts are binance's
//! `venue_url` rows, `crate::feed::BinanceTables`) and the snapshot fetch, the full `@depth@100ms` book's seed (the DOM's
//! and the recorder's; a COIN-M one from `dapi`). The decoders and the depth-sync rule are the family's
//! ([`crate::family::feed::tick`]), proven through this venue's own tests and aster's.

pub(crate) mod trades;

use vike_bridge_core::data_client::bus::seed::DataClientBusSnapshot;

use crate::family::feed::tick::{depth_seed_agent, depth_snapshot_url, parse_depth_snapshot};
use crate::feed::BinanceTables;

// The pure protocol, re-exported under this module's existing public paths so callers (the benches, the property
// suites, the conformance harness) are unchanged.
pub use crate::family::feed::tick::{
    DepthOutcome, apply_depth_event, decode_book_ticker, decode_trade, route_frame,
};

/// Binance's spot depth-snapshot path. A bare symbol's tick track tracks the SPOT book (Aster's twin
/// is futures-only, its central use case being perps); a `.P` symbol snapshots `PERP_DEPTH_PATH`.
const SPOT_DEPTH_PATH: &str = "api/v3/depth";

/// USDⓈ-M futures depth-snapshot path, on the USDⓈ-M REST origin (the perp half of
/// [`fetch_depth_snapshot_for`]'s host pair). Binance serves perp depth at `v1` (its aggTrades sibling is
/// `/fapi/v1/aggTrades` too); the response carries the same `lastUpdateId`/`bids`/`asks` the spot
/// one does, plus `E`/`T` the parser ignores — so [`parse_depth_snapshot`] is shared, verified
/// against the live endpoint.
const PERP_DEPTH_PATH: &str = "fapi/v1/depth";
/// COIN-M futures depth-snapshot path, on `crate::feed::BinanceTables::coin_m`'s REST origin: the
/// same `lastUpdateId`/`bids`/`asks` body plus `symbol`, `pair`, `E` and `T` (measured 2026-11-08), sizes
/// in contracts.
const COIN_M_DEPTH_PATH: &str = "dapi/v1/depth";

/// A spot depth snapshot's weight on `api`'s 6,000-a-minute `REQUEST_WEIGHT` pool (`limit=1000`: 50, the spot REST
/// documentation's table).
const SPOT_DEPTH_WEIGHT: u32 = 50;
/// A futures depth snapshot's weight (`limit=1000`: 20 on USDⓈ-M, the documentation's table; COIN-M publishes none
/// found, so its seed is counted at the USDⓈ-M figure on its own `dapi` pool).
const FUTURES_DEPTH_WEIGHT: u32 = 20;

/// The weight one book seed spends on its host's pool (the engine's seed gate charges it).
#[must_use]
pub const fn depth_seed_weight(perp: bool) -> u32 {
    if perp { FUTURES_DEPTH_WEIGHT } else { SPOT_DEPTH_WEIGHT }
}

/// GET /api/v3/depth → the snapshot to seed the book before applying diffs. The host is a plain
/// argument (the caller's: a `venue_url` row — nothing here is env-resolved); the parse is
/// [`crate::family::feed::tick::parse_depth_snapshot`].
pub fn fetch_depth_snapshot(
    rest: &str,
    symbol: &str,
) -> Result<DataClientBusSnapshot, Box<dyn std::error::Error>> {
    let url = depth_snapshot_url(rest, SPOT_DEPTH_PATH, symbol);
    // The BOUNDED seed agent, not the shared 30 s pager — see `family::feed::tick`'s `DEPTH_SEED_TIMEOUT`
    // for why a call between a depth session's dial and its first stop poll is budgeted differently
    // from one in a backfill loop. 4xx/5xx still come back as responses, so a 429/418 body simply
    // fails the `lastUpdateId` parse below.
    let agent = depth_seed_agent();
    let mut response = agent.get(url.as_str()).call()?;
    parse_depth_snapshot(&response.body_mut().read_to_string()?)
}

/// The depth snapshot for EITHER instrument class, picking host **and** path together from `perp`.
///
/// Taking the flag rather than a raw host is the point: host and path must agree, and
/// [`fetch_depth_snapshot`] above (which takes a host and hardcodes the spot path) makes it possible
/// to pass the fapi origin and silently build `fapi.binance.com/api/v3/depth`, a 404 that surfaces as a
/// parse failure — which the DOM lane's seed treats as transient and retries forever. Aster's twin
/// already resolves its host internally for exactly this reason; this brings Binance's in line. The
/// hosts are `tables`' (binance's `venue_url` rows).
pub fn fetch_depth_snapshot_for(
    tables: &BinanceTables,
    perp: bool,
    symbol: &str,
) -> Result<DataClientBusSnapshot, Box<dyn std::error::Error>> {
    let url = depth_snapshot_url_for(tables, perp, symbol);
    // The BOUNDED seed agent — the engine's one seed worker runs this for every book of the venue
    // (the recorder's depth lane among them), and a recorder's stop waits on it:
    // `crates/vike-datahub/src/recorder.rs`'s `FEED_STOP_BUDGET_SECS`.
    let agent = depth_seed_agent();
    let mut response = agent.get(url.as_str()).call()?;
    parse_depth_snapshot(&response.body_mut().read_to_string()?)
}

/// [`fetch_depth_snapshot_for`]'s URL, split out so the host/path pairing is testable without the
/// network — the pairing IS the thing that was wrong. A perp `symbol` with a COIN-M name (the rule
/// `crate::feed::BinanceTables::urls_for` reads) seeds from `dapi`.
pub fn depth_snapshot_url_for(tables: &BinanceTables, perp: bool, symbol: &str) -> String {
    let (rest, path) = if !perp {
        (tables.linear.spot_rest, SPOT_DEPTH_PATH)
    } else if crate::instrument::names::is_coin_m(symbol) {
        (tables.coin_m.perp_rest, COIN_M_DEPTH_PATH)
    } else {
        (tables.linear.perp_rest, PERP_DEPTH_PATH)
    };
    depth_snapshot_url(rest, path, symbol)
}

#[cfg(test)]
mod tests {
    use super::*;
    use vike_bridge_core::data_client::event::DataClientEvent;
    use vike_marketdata::L2Book;
    use vike_marketdata::L2BookLevel;
    use vike_venues::venue_urls::VenueUrls;

    /// The hosts a fresh box's rows name (the release's seed).
    fn seeded() -> BinanceTables {
        crate::feed::seeded_tables()
    }

    fn combined(stream: &str, data: serde_json::Value) -> String {
        serde_json::json!({ "stream": stream, "data": data }).to_string()
    }

    #[test]
    fn book_ticker_decodes_to_quote() {
        let frame = combined(
            "btcusdt@bookTicker",
            serde_json::json!({"u":1,"s":"BTCUSDT","b":"60000.1","B":"1.5","a":"60000.2","A":"2.0"}),
        );
        let mut book = L2Book::new(0.1);
        match route_frame(&frame, "BTCUSDT", &mut book) {
            DataClientEvent::Quote(q) => {
                assert_eq!(q.bid, 60000.1);
                assert_eq!(q.ask, 60000.2);
                assert_eq!(q.bid_size, 1.5);
                assert_eq!(q.ask_size, 2.0);
                assert_eq!(q.symbol, "BTCUSDT");
            }
            other => panic!("expected Quote, got {other:?}"),
        }
    }

    #[test]
    fn trade_decodes_to_trade_tick() {
        let frame = combined(
            "btcusdt@trade",
            serde_json::json!({"e":"trade","T":1234,"s":"BTCUSDT","p":"60000.5","q":"0.3","m":true}),
        );
        let mut book = L2Book::new(0.1);
        match route_frame(&frame, "BTCUSDT", &mut book) {
            DataClientEvent::Trade(t) => {
                assert_eq!(t.timestamp, 1234);
                assert_eq!(t.price, 60000.5);
                assert_eq!(t.size, 0.3);
                assert!(t.is_buyer_maker);
            }
            other => panic!("expected Trade, got {other:?}"),
        }
    }

    #[test]
    fn depth_sync_snapshot_delta_stale_and_gap() {
        let mut book = L2Book::new(0.1);
        // snapshot seeds last_sequence = 100
        book.apply_snapshot(
            100,
            &[L2BookLevel::new(60000.0, 5.0)],
            &[L2BookLevel::new(60001.0, 5.0)],
        );
        assert_eq!(book.last_sequence, 100);

        // stale: u <= 100 -> dropped, no change
        let stale = combined(
            "btcusdt@depth",
            serde_json::json!({"U":90,"u":100,"b":[["60000.0","9"]],"a":[]}),
        );
        assert_eq!(route_frame(&stale, "BTCUSDT", &mut book), DataClientEvent::Ignored);
        assert_eq!(book.best_bid(), Some(L2BookLevel::new(60000.0, 5.0)), "stale must not apply");

        // contiguous: U(101) == last_sequence+1 -> applied, best bid qty updated
        let ok = combined(
            "btcusdt@depth",
            serde_json::json!({"U":101,"u":105,"b":[["60000.0","8"]],"a":[["60001.0","0"]]}),
        );
        assert_eq!(
            route_frame(&ok, "BTCUSDT", &mut book),
            DataClientEvent::BookUpdated { timestamp_ms: 0 }
        );
        assert_eq!(book.best_bid(), Some(L2BookLevel::new(60000.0, 8.0)));
        assert_eq!(book.best_ask(), None, "qty 0 removed the ask");
        assert_eq!(book.last_sequence, 105);

        // gap: U(200) > last_sequence+1(106) -> Resync
        let gap = combined(
            "btcusdt@depth",
            serde_json::json!({"U":200,"u":210,"b":[["60000.0","1"]],"a":[]}),
        );
        assert_eq!(route_frame(&gap, "BTCUSDT", &mut book), DataClientEvent::Resync);
        assert_eq!(book.last_sequence, 105, "a gap must not advance the book");
    }

    #[test]
    fn unknown_stream_is_ignored() {
        let mut book = L2Book::new(0.1);
        assert_eq!(
            route_frame(&combined("btcusdt@kline_1m", serde_json::json!({})), "BTCUSDT", &mut book),
            DataClientEvent::Ignored
        );
        assert_eq!(route_frame("not json", "BTCUSDT", &mut book), DataClientEvent::Ignored);
    }

    /// The mainnet hosts + the spot depth path this venue face pins — the URLs the family's shared
    /// pump/snapshot builders resolve to for Binance, from the release's rows. Guards the rung-2
    /// extraction and the move into rows: these must stay byte-identical to the inline `format!`s.
    #[test]
    fn binance_urls_are_spot_mainnet_and_unchanged() {
        let t = seeded().linear;
        assert_eq!(
            depth_snapshot_url(t.spot_rest, SPOT_DEPTH_PATH, "BTCUSDT"),
            "https://api.binance.com/api/v3/depth?symbol=BTCUSDT&limit=1000"
        );
        assert!(BinanceTables::from_urls(&VenueUrls::default()).is_err(), "no row, no pump");
    }

    /// **A `.P` symbol is pumped from the FUTURES hosts** (the lane twin `binance#PERP`'s `BTCUSDT.P`): the
    /// stream names and the depth seed carry the exchange symbol, the seed goes to `fapi`, and the ticks
    /// keep the caller's `.P` label. The v0.1.78 pump took the raw `.P` symbol onto the spot host: a stream
    /// nothing serves and a seed that answers `-1121`, so the twin was never priced.
    #[test]
    fn a_perp_symbol_is_pumped_from_the_futures_hosts_and_seeded_from_fapi() {
        assert_eq!(
            depth_snapshot_url_for(&seeded(), true, "BTCUSDT"),
            "https://fapi.binance.com/fapi/v1/depth?symbol=BTCUSDT&limit=1000"
        );
        assert_eq!((depth_seed_weight(true), depth_seed_weight(false)), (20, 50));
    }

    /// **A COIN-M symbol is pumped from `dstream` and seeded from `dapi`**, and its RECORDED frames decode
    /// under the caller's `.P` label. Recorded from `wss://dstream.binance.com/public/stream` (bookTicker, trade,
    /// depth@100ms; public, no account) and `GET https://dapi.binance.com/dapi/v1/depth` on 2026-11-08. The
    /// sizes are the venue's quantity, CONTRACTS (100 USD each on BTC), the unit a COIN-M order is in.
    #[test]
    fn a_coin_m_symbol_is_pumped_from_dstream_and_seeded_from_dapi() {
        assert_eq!(
            depth_snapshot_url_for(&seeded(), true, "BTCUSD_PERP"),
            "https://dapi.binance.com/dapi/v1/depth?symbol=BTCUSD_PERP&limit=1000"
        );

        let snapshot = r#"{"symbol":"BTCUSD_PERP","pair":"BTCUSD","lastUpdateId":12049825961016,"E":1794160421649,"T":1794160421646,"bids":[["75632.8","10139"],["75632.7","7"],["75632.0","51"],["75631.8","486"],["75631.7","3"]],"asks":[["75632.9","43"],["75633.5","1"],["75635.4","2"],["75635.7","133"],["75635.8","32"]]}"#;
        let (seq, bids, asks) = parse_depth_snapshot(snapshot).expect("dapi's snapshot parses");
        assert_eq!((seq, bids.len(), asks.len()), (12049825961016, 5, 5));
        assert_eq!(
            (bids[0], asks[0]),
            (L2BookLevel::new(75632.8, 10139.0), L2BookLevel::new(75632.9, 43.0))
        );

        let mut book = L2Book::new(0.1);
        let ticker = r#"{"stream":"btcusd_perp@bookTicker","data":{"e":"bookTicker","u":12049811784400,"s":"BTCUSD_PERP","ps":"BTCUSD","b":"75639.9","B":"10562","a":"75640.0","A":"4563","T":1794160196960,"E":1794160196960,"st":2}}"#;
        match route_frame(ticker, "BTCUSD_PERP.P", &mut book) {
            DataClientEvent::Quote(q) => {
                assert_eq!(
                    (q.bid, q.ask, q.bid_size, q.ask_size),
                    (75639.9, 75640.0, 10562.0, 4563.0)
                );
                assert_eq!(q.symbol, "BTCUSD_PERP.P");
            }
            other => panic!("expected Quote, got {other:?}"),
        }
        let trade = r#"{"stream":"btcusd_perp@trade","data":{"e":"trade","E":1794160198677,"T":1794160198676,"s":"BTCUSD_PERP","t":1163308152,"p":"75640.0","q":"18","X":"MARKET","m":false,"st":2}}"#;
        match route_frame(trade, "BTCUSD_PERP.P", &mut book) {
            DataClientEvent::Trade(t) => {
                assert_eq!(
                    (t.timestamp, t.price, t.size, t.is_buyer_maker),
                    (1794160198676, 75640.0, 18.0, false)
                );
                assert_eq!(t.symbol, "BTCUSD_PERP.P");
            }
            other => panic!("expected Trade, got {other:?}"),
        }
        // Three consecutive diffs: each `pu` is the previous `u` (the USDⓈ-M grammar). The first one's span
        // covers an anchor at its own `U`, the documented first-post-seed shape.
        let diffs = [
            r#"{"stream":"btcusd_perp@depth@100ms","data":{"e":"depthUpdate","E":1794160399159,"T":1794160399147,"s":"BTCUSD_PERP","ps":"BTCUSD","U":12049824271678,"u":12049824276516,"pu":12049824269360,"b":[["68069.5","2"],["75629.2","2"],["75629.6","0"]],"a":[],"st":2}}"#,
            r#"{"stream":"btcusd_perp@depth@100ms","data":{"e":"depthUpdate","E":1794160399271,"T":1794160399267,"s":"BTCUSD_PERP","ps":"BTCUSD","U":12049824277873,"u":12049824282449,"pu":12049824276516,"b":[["68069.5","2"],["75254.6","1"],["75620.3","219"],["75630.6","182"],["75632.8","1189"]],"a":[],"st":2}}"#,
            r#"{"stream":"btcusd_perp@depth@100ms","data":{"e":"depthUpdate","E":1794160399381,"T":1794160399357,"s":"BTCUSD_PERP","ps":"BTCUSD","U":12049824283197,"u":12049824287616,"pu":12049824282449,"b":[["68069.5","2"],["75576.1","1"]],"a":[["75740.6","12716"],["75745.7","0"]],"st":2}}"#,
        ];
        let mut book = L2Book::new(0.1);
        book.apply_snapshot(12049824271678, &[], &[]);
        for diff in diffs {
            assert_eq!(
                route_frame(diff, "BTCUSD_PERP.P", &mut book),
                DataClientEvent::BookUpdated { timestamp_ms: 0 },
                "{diff}"
            );
        }
        assert_eq!(book.last_sequence, 12049824287616);
        assert_eq!(book.best_bid(), Some(L2BookLevel::new(75632.8, 1189.0)));
        assert_eq!(book.best_ask(), Some(L2BookLevel::new(75740.6, 12716.0)));
    }

    /// A bare symbol is the spot book, byte for byte what the pump always dialled and seeded from.
    #[test]
    fn a_spot_symbol_is_pumped_exactly_as_before() {
        assert_eq!(
            depth_snapshot_url_for(&seeded(), false, "BTCUSDT"),
            "https://api.binance.com/api/v3/depth?symbol=BTCUSDT&limit=1000"
        );
    }

    /// A futures frame (the stream carries the exchange symbol; the venue adds `e`/`E`/`T`) decodes under the
    /// caller's `.P` label: the core routes a tick to the engine that trades that exact string.
    #[test]
    fn a_futures_frame_is_labelled_with_the_callers_perp_symbol() {
        let frame = combined(
            "btcusdt@bookTicker",
            serde_json::json!({
                "e":"bookTicker","u":400900217,"E":1568014460893_i64,"T":1568014460891_i64,
                "s":"BTCUSDT","b":"60000.1","B":"1.5","a":"60000.2","A":"2.0"
            }),
        );
        let mut book = L2Book::new(0.1);
        match route_frame(&frame, "BTCUSDT.P", &mut book) {
            DataClientEvent::Quote(q) => {
                assert_eq!((q.bid, q.ask), (60000.1, 60000.2));
                assert_eq!(q.symbol, "BTCUSDT.P");
            }
            other => panic!("expected Quote, got {other:?}"),
        }
    }
}
