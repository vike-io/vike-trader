//! What THIS crate proves of the shared market-data stack: the pump's spot refusal and Aster's depth-snapshot URL.
//! The frame-routing tests (quote, trade, depth sync, unknown stream) call `vike_binance::family::feed::tick::route_frame`
//! directly, not an Aster wrapper, so they live once, in `crates/bridges/binance/src/feed/tick/mod.rs`'s tests.

use super::*;
use crate::transport::urls::seeded::{mainnet, testnet};

/// The `.P` START spelling is the perpetual's pump.
#[test]
fn a_perp_symbol_is_pumped() {
    assert_eq!(refuse_spot("BTCUSDT.P"), Ok(()));
}

/// **ASTER-1:** a bare symbol is the SPOT pair, and this track dials only the futures book, so it is
/// refused, never given the perpetual's quotes under the spot's name; the refusal names the perpetual.
#[test]
fn a_spot_symbol_is_refused_rather_than_fed_the_perpetuals_quotes() {
    let why = refuse_spot("BTCUSDT").expect_err("spot is refused");
    assert_eq!(why, RefusalAsterFeed::SpotTickPump { symbol: "BTCUSDT".to_string() });
}

#[test]
fn depth_snapshot_url_perp_is_futures_v3_spot_is_api_v3() {
    assert_eq!(
        depth_snapshot_url(testnet().rest(true), "BTCUSDT", true),
        "https://fapi.asterdex-testnet.com/fapi/v3/depth?symbol=BTCUSDT&limit=1000"
    );
    assert_eq!(
        depth_snapshot_url(testnet().rest(false), "BTCUSDT", false),
        "https://sapi.asterdex-testnet.com/api/v3/depth?symbol=BTCUSDT&limit=1000"
    );
    assert_eq!(
        depth_snapshot_url(mainnet().rest(true), "BTCUSDT", true),
        "https://fapi.asterdex.com/fapi/v3/depth?symbol=BTCUSDT&limit=1000"
    );
}
