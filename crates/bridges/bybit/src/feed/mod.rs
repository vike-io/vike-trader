//! The live Bybit V5 market data on the one market-data engine (decision 0333): [`bus::BybitBus`], bybit's half of
//! the engine (`vike_bridge_core::data_client::bus::engine::DataClientBusEngine`), whose session clients
//! (`vike_bridge_core::data_client::bus::client::DataClientBusClient`, the [`vike_data::DataClient`]) and tick pump
//! (`vike_bridge_core::data_client::bus::client::hold_ticks`) hold klines, mark, trades, the top of book and the books
//! over the venue's three public sockets (spot, linear, inverse).
//!
//! One file per class beside this root, each holding its decoder: `bar` (the `kline.<code>.<SYMBOL>` topic, its REST
//! warm-up the newest klines), `mark` (a `.P` perp bars subscription ALSO holds the `tickers` stream feeding the
//! REAL-mark verb `mark_tick`, default ON, the venue's `mark_streams` row), `tick::trades` (the tape) and `depth` (the
//! books and the level-1 top). The engine owns the rest: the connections (one per stream at today's numbers), the
//! session driver with this venue's pump row (subscribe-ack watchdog, the [`crate::feed::tick::KEEPALIVE`] ping and the
//! idle watchdog that hears its reply, read-timeout stop poll, stop-aware reconnect backoff), the books and their
//! re-seeds, the status words (`LIVE · Bybit`), and the one place a decoded event reaches the sink. Only the PROTOCOL
//! stays here: the frame classifiers ([`route_frame`], the tape's and the mark's), the `.P` perp split + the three-way
//! host pick, the REST warm-up, and the decoders.
//!
//! ## ⚠ THE HOST IS A ROUTING DECISION, AND IT IS THE SAME ONE THE HISTORY PATH MAKES
//!
//! `docs/decisions/0061-an-instrument-names-its-kind.md` phase 1 PINNED a contradiction inside this
//! one crate: `crates/bridges/bybit/src/history.rs`'s `route_target` REFUSED a bare symbol the venue
//! lists under both spot and inverse, while every lane in THIS file read the same string through a
//! `bool` (`.P` or not) and reached a host by construction. Phase 4 — this change — ends it.
//! [`feed_route`] IS `history.rs`'s `range_target`, so a symbol the store refuses to write is a symbol
//! this refuses to stream, and [`websocket_host`] turns the resolved `Category` into one of the venue's
//! THREE public sockets.
//!
//! Two consequences worth carrying before editing a lane here:
//!
//!   * **The socket is STRICT where the REST endpoint is lenient.** MEASURED 2026-09-16 — see
//!     [`websocket_host`]'s table for the probes. Every wrong-host lane is a `handler not found`
//!     reconnect loop, except DEPTH, where it is silent.
//!   * **The DOM's route CHANGED user-visibly** (a bare symbol's DOM moves from the perp book to the
//!     spot book): it reaches exactly the book the series label names, as every stream does.
//!   * **A symbol is a USER name on every lane** (decision 0290: the engine, the store and the picker spell one
//!     instrument alike), so in a process that keeps the venue's list (the gatewayhub) every lane routes by the
//!     name's KEPT row ([`feed_route`]): a strategy mounted on `BTCUSDT.P` hears the LINEAR candles, one on
//!     `BTCUSD.P` the inverse ones, and the bare `BTCUSDT` is the spot pair's.
//!
//! **Closed-bar detection: the `confirm` flag.** A Bybit kline datum carries `confirm` — `true` once
//! the candle is FINAL, `false` while it is still forming. This is the exact analogue of Binance's
//! kline `x`: `confirm=true` → emit a CLOSED bar via `close_bar`; `confirm=false` → a forming bar
//! via `forming_bar`.
//!
//! Endpoint: `<base>/v5/public/spot`, `<base>` the venue's `live` `data` `ws` row (`wss://stream.bybit.com`
//! in the seed), looked up ONCE by [`bus::BybitBus::new`] with the two `live` `rest` bases the streams
//! read (the listings the route asks, the kline seed). Subscribe:
//! `{"op":"subscribe","args":["kline.<code>.<SYMBOL>"]}` where `<code>` is Bybit's interval code
//! ("1","60","D",…) from [`crate::history::interval_code`] — the SAME map the REST kline fetcher uses.
//! A kline datum is a JSON OBJECT `{start,open,high,low,close,volume,confirm,…}` (named fields, so
//! JSON order is irrelevant); `start` is the bar-open ms.
//!
//! [`route_frame`]: bar::route_frame

use vike_venues::venue_urls::{UrlChannel, UrlProtocol, UrlRefusal, UrlType, VenueUrls};

use crate::history::Category;

mod depth;
pub mod mark;

pub mod bar;
pub mod bus;
// The typed fast path in front of `tick::route_frame` (`market_scan`); its scanning blocks are
// `vike_bridge_core::frame_scan`.
pub(crate) mod decode;
pub mod tick;

const VENUE: vike_model::Venue = vike_model::Venue::Bybit;
const SEED_LIMIT: usize = 1000; // newest N klines for the REST warmup (Bybit's per-request cap)
/// The public streams' path on the `live` `data` `ws` base: one STRICT socket per book,
/// `/v5/public/spot`, `/v5/public/linear` and `/v5/public/inverse` ([`websocket_host`]).
const PATH_PUBLIC_WEBSOCKET: &str = "/v5/public/";

/// **The ONE host decision**, and the twin of `crates/bridges/bybit/src/history.rs`'s `rest_category`:
/// the same [`Category`] value picks the REST category and this socket (`<base>/v5/public/<category>`,
/// the category's own wire word), so a lane's warmup seed and its stream can never reach different
/// books. `websocket_base` is the venue's `live` `data` `ws` row. The spot socket matches `history::CATEGORY =
/// "spot"`; the linear one serves `BTCUSDT` linear (what `VenueRestBybit` trades), the same
/// `orderbook.200.<SYM>`/`kline.<code>.<SYM>` topic shapes as spot; a symbol the venue lists on
/// `category=linear` routes there, never by a `.P` suffix alone — see [`feed_route`].
///
/// ⚠ **The inverse (coin-settled) socket is the reason the live feed had to change at all, and it is
/// the half no prose in this crate had measured.** `/v5/market/kline` resolves `category` LENIENTLY —
/// MEASURED 2026-09-16, `category=linear&symbol=BTCUSD` returns the inverse tape byte-identically — so
/// the REST side was quietly correct. **The socket is STRICT, in both directions**, MEASURED the same
/// day against the real hosts with the real topics this file builds:
///
/// | host | topic | answer |
/// |---|---|---|
/// | `…/public/linear` | `orderbook.200.BTCUSD`, `orderbook.50.BTCUSD`, `kline.1.BTCUSD`, `publicTrade.BTCUSD`, `tickers.BTCUSD` | `success=false`, `error:handler not found` |
/// | `…/public/inverse` | all five of the above | `type=snapshot` DATA |
/// | `…/public/inverse` | `kline.1.BTCUSDT` | `success=false`, `error:handler not found` |
///
/// So an inverse symbol on the linear socket is a `WebsocketSessionFrameOutcome::Fatal` and a reconnect loop on the
/// kline/trades/mark lanes — and on the DEPTH lane it is SILENT: a `success=false` ack folds to
/// `BookOp::Ignored`, the book never seeds, and the driver's idle watchdog reconnects forever with no
/// error text anywhere. That is why widening the catalog without the inverse socket would have been
/// worse than leaving the instruments unreachable.
///
/// The category's wire word is a `match` with no catch-all on purpose (`rest_category`) — a fourth
/// category (bybit serves `option` too) must fail to COMPILE rather than default onto one of these three.
pub(crate) fn websocket_host(websocket_base: &str, book: Category) -> String {
    format!("{websocket_base}{PATH_PUBLIC_WEBSOCKET}{}", book.wire())
}

/// **The public bases one [`bus::BybitBus`] dials, resolved ONCE by [`bus::BybitBus::new`]** from the
/// venue's `live` rows: every account reads MAINNET market data, a demo one included, as it always has.
#[derive(Debug)]
pub(crate) struct BybitUrlsFeed {
    /// The public sockets' base (`live` `data` `ws`), [`websocket_host`] appends the book's path.
    pub(crate) ws: String,
    /// The keyless instrument listings [`feed_route`] reads (`live` `data` `rest`).
    pub(crate) listings: String,
    /// The kline warmup seed's base (`live` `history` `rest`).
    pub(crate) history: String,
}

impl BybitUrlsFeed {
    fn from_urls(urls: &VenueUrls) -> Result<Self, UrlRefusal> {
        let live =
            |channel, protocol| urls.url(UrlType::Live, channel, protocol, "").map(str::to_string);
        Ok(BybitUrlsFeed {
            ws: live(UrlChannel::Data, UrlProtocol::Websocket)?,
            listings: live(UrlChannel::Data, UrlProtocol::Rest)?,
            history: live(UrlChannel::History, UrlProtocol::Rest)?,
        })
    }
}

/// Split an incoming feed symbol into `(api_symbol, is_perp)`: a trailing `.P` marks a perpetual
/// (the catalog's distinct-symbol tag, matching `BYBIT:BTCUSDT.P`) and is STRIPPED to the exchange
/// symbol that drives the WS subscribe topic + REST seed, while the ORIGINAL `.P`-suffixed symbol
/// stays the sink/core series label (so a perp's series key never collides with its spot twin). An
/// owning wrapper over [`vike_catalog::split_perp_at`], which is where that split is defined for
/// every venue.
///
/// ⚠ **It answers "is this a perpetual", NOT "which book".** That was the whole defect: every lane
/// in this file read this one `bool` as a host, so `.P` MEANT linear. [`feed_route`] is the function
/// that answers the host question now, and this one survives only where a plain perp/not-perp
/// predicate is genuinely what is wanted ([`should_pair_mark`] — spot has no mark price, and that is
/// true of both derivative books).
fn perp_split(symbol: &str) -> (String, bool) {
    let (api, perp) = vike_catalog::split_perp_at(VENUE.word(), symbol);
    (api.to_string(), perp)
}

/// **Resolve a feed symbol to `(api_symbol, category)`** — the live twin of
/// `crates/bridges/bybit/src/history.rs`'s `range_target`, and the end of the contradiction this file
/// used to PIN.
///
/// `docs/decisions/0061-an-instrument-names-its-kind.md` phase 1 recorded that *"bybit's own crate
/// reads one string two ways … Two live, opposite readings, one venue, one crate"* and said to PIN
/// it rather than fix it, because changing a live subscription's route was phase 4. This is phase 4:
/// the history path and the live path now call the same `route_target` through the same venue
/// listings, so a symbol that the store refuses to write is a symbol this refuses to stream.
///
/// ⚠ **It can REFUSE, and a caller must surface the refusal rather than fall back.** A bare symbol
/// the venue lists under both spot and inverse has no route (the collision refusal), and a listing
/// read that FAILED is not permission to guess. The engine refuses the subscription in these words.
///
/// A process that keeps the venue's list (the gatewayhub, the one process that runs the engine) reads the name's KEPT
/// row, with no network: a strategy mounted on `BTCUSDT.P` gets the LINEAR candles, its bare `BTCUSDT` the spot
/// pair's (decision 0290). One that keeps none (a tool, a smoke) reads the listings on its first call per process —
/// the derivation is cached in [`crate::instrument::listing`] (read at [`BybitUrlsFeed::listings`]) — on the
/// subscribing thread.
fn feed_route(hosts: &BybitUrlsFeed, symbol: &str) -> Result<(String, Category), String> {
    crate::history::live_route(&hosts.listings, symbol)
}

/// Whether a bars subscription on `symbol` also opens the `tickers` mark stream (the engine adds the
/// venue's `mark_streams` row): a perpetual, the `.P` of its user name, or a coin-margined dated contract by its
/// KEPT row (`BTCUSD_261225`, the inverse book, as before decision 0290). Pure but for that row — the ONE place the
/// pairing predicate lives, so the spec and its tests read the same law. Spot has no mark price at all.
fn should_pair_mark(symbol: &str) -> bool {
    let inverse = || {
        crate::instrument::class::venue_symbol(symbol)
            .is_ok_and(|(_, book)| book == Category::Inverse)
    };
    perp_split(symbol).1 || inverse()
}

#[path = "feed_tests.rs"]
#[cfg(test)]
mod feed_tests;
