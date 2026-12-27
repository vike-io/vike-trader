//! Live Aster public MARKET data → the vike-core tick/L2 lanes (R8 HFT track): aster's face of the pump the one
//! market-data engine runs (`vike_bridge_core::data_client::bus::client::hold_ticks` over aster's engine, decision
//! 0333): `<sym>@bookTicker` → `TickQuote` (on_tick_quote), `<sym>@trade` → `TickTrade` (on_tick_trade),
//! `<sym>@depth20@100ms` → `L2Book` (on_l2_book, the family's top-20 snapshot: no REST seed), each stream shared with
//! every other holder of it.
//!
//! **Futures, not spot.** Aster's central use case is perp trading, so the tick track a mounted maker/directional
//! strategy reads from tracks the futures book, and a SPOT symbol is refused ([`hold_aster_feed_tick`]) rather than
//! handed the perpetual's prices under its name. What stays HERE is exactly Aster's own part: the spot-vs-futures depth
//! path split and its snapshot fetch ([`fetch_depth_snapshot`], which the engine's book seeds call through
//! `crate::feed::AsterBus`), and the pump's spot refusal.

pub(crate) mod trades;

use vike_binance::family::feed::bus::FamilyBus;
use vike_binance::family::feed::tick::parse_depth_snapshot;
use vike_bridge_core::data_client::bus::client::{DataClientBusTickLease, hold_ticks};
use vike_bridge_core::data_client::bus::engine::DataClientBusEngine;
use vike_bridge_core::data_client::bus::seed::DataClientBusSnapshot;
use vike_execution::TickSender;

use crate::feed::AsterBus;
use crate::refusals::RefusalAsterFeed;
use crate::transport::urls::{AsterUrls, VENUE};

/// A depth snapshot's weight (`limit=1000`: 20, the binance-fork table aster publishes), on either book's pool.
pub(crate) const DEPTH_SEED_WEIGHT: u32 = 20;

/// Build the `GET .../depth` URL for a resolved REST host — pure so the host/path swap is
/// unit-testable without network. `perp` picks `/fapi/v3/depth` (futures) vs `/api/v3/depth`
/// (spot) — see [`fetch_depth_snapshot`]'s doc for which caller uses which. The path choice is
/// ASTER's (Binance's futures depth is a different endpoint version), which is why it is decided
/// here and not in the shared builder.
fn depth_snapshot_url(rest: &str, symbol: &str, perp: bool) -> String {
    let path = if perp { "fapi/v3/depth" } else { "api/v3/depth" };
    vike_binance::family::feed::tick::depth_snapshot_url(rest, path, symbol)
}

/// GET `.../depth` → the snapshot to seed the book before applying diffs. Picks the REST host of
/// `urls` by `perp` INTERNALLY ([`AsterUrls::rest`]) rather than taking a raw host string, so a
/// caller cannot pass a mismatched (host, perp) pair — e.g. `sapi_rest` with
/// `perp=true` would silently build the nonexistent `{sapi_rest}/fapi/v3/depth` and both call sites
/// discard the `Err`. `perp = true` hits the USDⓈ-M futures endpoint (`fapi_rest`, `/fapi/v3/depth`
/// — this module's own HFT tick track, per the design spec's `GET /fapi/v3/depth`); `perp = false`
/// hits the spot endpoint (`sapi_rest`, `/api/v3/depth` — `feed/mod.rs`'s DOM depth lane, which
/// stays spot-only matching binance's own template choice, see that module's doc). One shared
/// function so the fetch+parse logic isn't duplicated across the two depth consumers even though
/// they track different books on different hosts. `pub` — shared with `feed/mod.rs`.
pub fn fetch_depth_snapshot(
    urls: AsterUrls,
    symbol: &str,
    perp: bool,
) -> Result<DataClientBusSnapshot, Box<dyn std::error::Error>> {
    let url = depth_snapshot_url(urls.rest(perp), symbol, perp);
    // The BOUNDED seed agent shared with binance (`vike_binance::family::feed::tick`'s
    // `DEPTH_SEED_TIMEOUT`), not the 30 s pager: this call runs on the engine's one seed worker,
    // which every book of the venue (each DOM lane, the pump) queues behind, and an engine's drop
    // waits for it. 4xx/5xx still come back as responses, so a 429/418 body
    // simply fails the `lastUpdateId` parse below.
    let agent = vike_binance::family::feed::tick::depth_seed_agent();
    let mut response = agent.get(url.as_str()).call()?;
    parse_depth_snapshot(&response.body_mut().read_to_string()?)
}

/// Hold `symbol`'s pump on aster's `engine` (its book on the `grid` tick, the symbol's grid cell's; `None`: the grid
/// its seed infers; its top of book, its trades), into `ticks`.
///
/// ⚠ **A SPOT symbol is refused.** This track is the futures book's only, so a bare `BTCUSDT` (the spot pair, by the
/// catalog's rule) would get the PERPETUAL's quotes and book under the spot's name: wrong prices that look healthy.
/// The `.P` START spelling (`crates/vike-venues/src/venue_wiring.rs`'s `VENUE_WIRING` pins `BTCUSDT.P`) reaches the
/// wire as the exchange's own `btcusdt` (the family bus's routing), and every tick keeps the caller's spelling.
///
/// # Errors
/// A spot symbol, or a stream the engine refused: nothing is held.
pub fn hold_aster_feed_tick(
    engine: &DataClientBusEngine<FamilyBus<AsterBus>>,
    ticks: TickSender,
    symbol: &str,
    grid: Option<f64>,
) -> Result<DataClientBusTickLease, String> {
    refuse_spot(symbol).map_err(|refusal| refusal.to_string())?;
    hold_ticks(engine, symbol, grid, ticks)
}

/// The pump's spot refusal ([`hold_aster_feed_tick`]).
fn refuse_spot(symbol: &str) -> Result<(), RefusalAsterFeed> {
    if vike_catalog::split_perp_at(VENUE.word(), symbol).1 {
        Ok(())
    } else {
        Err(RefusalAsterFeed::SpotTickPump { symbol: symbol.to_string() })
    }
}

#[path = "tick_tests.rs"]
#[cfg(test)]
mod tick_tests;
