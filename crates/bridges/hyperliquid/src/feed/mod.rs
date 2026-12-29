//! Live Hyperliquid market data on the one market-data engine (decision 0333): [`HyperliquidBus`], the venue's
//! `vike_bridge_core::data_client::bus::engine::DataClientBusVenue` (and its session clients'
//! `DataClientBusClientVenue`). The gatewayhub runs ONE engine per network, and every session client holds its streams
//! there; the pure decoders live in [`crate::feed::decode`]. What is hyperliquid's, and only this:
//!
//! - **The address and the messages**: a bare dial of the network's ONE public WS (its `data` row,
//!   [`crate::config::websocket_url`]; `DIAL_CARRIES_STREAMS` is `false`), then one
//!   `{"method":"subscribe","subscription":{"type":<t>,"coin":<coin>,…}}` per stream (the venue's subscribe names one;
//!   its row's `args_per_op` is 1) and its `unsubscribe` twin. The keepalive is an APP-LEVEL `{"method":"ping"}` every
//!   30 s (the server drops a connection idle > 60 s; the cadence is this venue's market lane,
//!   `crates/vike-venues/src/venue_timings.rs`'s `HYPERLIQUID`), answered with a `{"channel":"pong"}` frame, the
//!   connection's own.
//! - **The streams**, by class: the book `l2Book` (the DOM's `depth`: `subscribe_book` is the caps row's refusal, since
//!   an `l2Book` is a full snapshot every frame with no delta lane to record), the top of book `bbo`, the prints
//!   `trades`, the bars `candle`, and a perpetual's `activeAssetCtx` as its bars' paired MARK stream (the venue's real
//!   `markPx` and the hourly funding in force; default ON, the venue's `mark_streams` row through the client's
//!   `with_mark_streams`). A stream's wire name is its type and coin (`l2Book BTC`, `candle BTC 1m`).
//! - **The reader**: a frame names its stream by its `channel` and its coin (`data.coin`, a candle's `data.s` and
//!   `data.i`, a `subscriptionResponse`'s `subscription`), read off the text with no parse; an EMPTY `trades` frame (a
//!   never-traded coin's answer to the subscribe) names no coin and is routed to the trades stream its connection's
//!   last `subscriptionResponse` answered ([`ANSWERED_TRADES`]). An `error` frame ends the connection.
//! - **The decoders**, with a stream's own state: a candle carries no `confirm` flag, so a strictly-newer open-time
//!   closes the forming candle ([`BarCursor`]: the engine's inferred close, `close_bar` alone; a strictly-older one is a
//!   stale replay and dropped); the trades cursor ([`TradesCursor`]) drops each subscribe's unflagged history and every
//!   print already handed on. There is no REST warm-up of either: a chart fills from the first live candle forward.
//! - **The bars fill** (decision 0344: `FILLS_BARS`, beside a `SEEDS_BARS` that stays `false`): after a drop the engine
//!   asks `bars_seed` once for each bars lane, the newest [`FILL_WINDOW_BARS`] candles of the network's own
//!   `candleSnapshot` (the history module's one read, `crate::history::klines`'s `fetch_candles_range_on`) for the coin
//!   the stream subscribes. The lane hands the closes the drop lost, and the venue's WHOLE candle in place of the one
//!   [`BarCursor`] closes truncated (its snapshot from before the drop, closed by the first candle after it). One ask
//!   weighs 20 of the venue's 1,200 a minute per IP (`vike_venues::venue_rate_limits::HYPERLIQUID`'s
//!   `rest_ip_weight`): the engine's seed worker queues it and charges it into the gatewayhub's ledger
//!   ([`DataClientBusVenue::seed_cost`]), and the ONE transport this venue half keeps for its fills gates it. The
//!   worker's own gate does not exist here: it is sized from a row's weighted `history`, and this row meters none.
//!   ⚠ The engine drops a truncated close only while the fill holds the lane's buffer: one the socket sends after the
//!   fill let the buffer go still reaches the sink, as it did before the fill existed.
//! - **The book's seed is every frame**: `l2Book` is a FULL snapshot each push (no deltas, no removals, no sequence;
//!   `time` the only ordering key), so the engine rebuilds the book from it on the grid its own levels infer (HL has no
//!   fixed tick) and publishes it; no seed, no gap, no timer.
//! - **Its names** (decision 0290): every stream is asked for a USER name (`BTCUSDC.P`, `HYPEUSDC`) and subscribes the
//!   venue's `coin` (`BTC`, `@107`) read off the feed's [`Symbology`], loaded in the background from its network's
//!   `meta` + `spotMeta` ([`HyperliquidBus::with_background_symbology`]). A stream HOLDS until that list is loaded
//!   ([`SYMBOLOGY_WAIT`] at most, on the subscribing caller's thread, once after a start), then subscribes the row's
//!   coin or is refused in words; the raw name is never subscribed (audit flag HL-3).
//! - **The per-IP ceiling**: hyperliquid allows 10 WebSocket connections and 1,000 subscriptions per IP, its exec side's
//!   user-data sockets included. Each network's count is ONE process-wide budget ([`ip_budget`]): the engine takes from
//!   it, and the exec side's user-data pump counts its socket in it ([`USER_DATA_SOCKET`]).

pub mod decode;

use std::cell::RefCell;
use std::sync::{Arc, LazyLock, Mutex, OnceLock};

use serde_json::Value;

use vike_bridge_core::data_client::bus::client::DataClientBusClientVenue;
use vike_bridge_core::data_client::bus::engine::{
    DataClientBusDecoder, DataClientBusFrame, DataClientBusRefused, DataClientBusStream,
    DataClientBusVenue, DataClientBusWire, decoder_state,
};
use vike_bridge_core::data_client::bus::ip_budget::{DataClientBusIpBudget, DataClientBusIpUse};
use vike_bridge_core::data_client::bus::seed::{DataClientBusSeedCost, DataClientBusSnapshot};
use vike_bridge_core::data_client::event::{BarKline, DataClientEvent, DataClientMark};
use vike_bridge_core::depth::WebsocketSessionDepthOperation;
use vike_bridge_core::websocket_session::market::WebsocketSessionMarketOptions;
use vike_bridge_core::websocket_session::spec::{self, WebsocketSessionKnobs};
use vike_data::market_data_limits::MarketDataClass;
use vike_marketdata::interval::BarInterval;
use vike_marketdata::{Bar, FundingRate, L2Book, Symbol, TickTrade};
use vike_model::now_ms;
use vike_utility::errors::CarriedRefusal;
use vike_venues::venue_rate_limits::VenueRateLimitsMarket;
use vike_venues::venue_timings::{HYPERLIQUID, VenueTimingsDepth};
use vike_venues::venue_urls::{UrlChannel, UrlProtocol, UrlRefusal, VenueUrls};

use crate::instrument::symbology::{InstrumentRef, Symbology};
use crate::refusals::RefusalHyperliquidFeed;
use crate::transport::HyperliquidTransport;
use crate::transport::consts::VENUE;
use vike_model::{AssetClass, VenueNetwork};

/// The app-level keepalive frame (the cadence knob lives in `crates/vike-venues/src/venue_timings.rs`'s `HYPERLIQUID`
/// market lane). Public for the link
/// harness, which holds the market connections' sent frames to it (`crates/vike-bridge-core/tests/link_conformance/market.rs`).
pub const PING_MESSAGE: &str = r#"{"method":"ping"}"#;

/// Levels per side published to the DOM: the datahub's own per-subscriber ceiling
/// (`crates/vike-datahub-client/src/market.rs`'s `MARKET_DATA_DEPTH_LEVELS_CEILING`); an `l2Book` carries 20.
const DEPTH_LEVELS: usize = 200;

/// How many of a series' newest candles one bars fill asks for (the module doc): the hole of a drop up to this many
/// bars long is filled whole (five hours of `1m`), a longer one from its newest end. One `candleSnapshot` page (the
/// venue caps a page at 5,000 rows), kept small: the transport's schedule charges the read a flat 20 whatever its
/// rows (`crate::transport`'s `info_weight`).
const FILL_WINDOW_BARS: i64 = 300;

/// What one user-data socket of the exec side spends of its network's per-IP budget: its connection and its two
/// subscriptions (`orderUpdates`, `userFills`; `crate::execution::user_data`'s `spawn_hyperliquid_user_data` counts it
/// for the pump's life).
pub const USER_DATA_SOCKET: DataClientBusIpUse =
    DataClientBusIpUse { connections: 1, subscriptions: 2 };

static MAINNET_BUDGET: LazyLock<Arc<DataClientBusIpBudget>> = LazyLock::new(Arc::default);
static TESTNET_BUDGET: LazyLock<Arc<DataClientBusIpBudget>> = LazyLock::new(Arc::default);

/// **`network`'s ONE per-IP budget in this process**: the market-data engine of the network takes its connections and
/// subscriptions from it, and every exec user-data socket on the network counts in it (the module doc).
#[must_use]
pub fn ip_budget(network: VenueNetwork) -> Arc<DataClientBusIpBudget> {
    match network {
        VenueNetwork::Mainnet => Arc::clone(&MAINNET_BUDGET),
        VenueNetwork::Testnet => Arc::clone(&TESTNET_BUDGET),
    }
}

/// PURE: the venue mark price out of one `activeAssetCtx` frame —
/// `{"channel":"activeAssetCtx","data":{"coin":…,"ctx":{"markPx":"…",…}}}` → `markPx` (a decimal
/// string; tolerated as a bare number too). `None` for any other channel, a malformed ctx, or a
/// dead (0/neg/NaN) mark. The frame carries no timestamp — the decoder stamps receive time.
pub fn mark_from_frame(v: &Value) -> Option<f64> {
    if v.get("channel").and_then(Value::as_str) != Some("activeAssetCtx") {
        return None;
    }
    let mark = v.get("data")?.get("ctx")?.get("markPx")?;
    let px = match mark {
        Value::String(s) => s.parse::<f64>().ok()?,
        other => other.as_f64()?,
    };
    vike_bridge_core::is_valid_mark(px).then_some(px)
}

/// Hyperliquid pays funding every hour, on the hour (its documented schedule; the frame states no
/// settlement time).
pub const FUNDING_INTERVAL_MS: i64 = 3_600_000;

/// PURE: the venue's public funding rate out of one `activeAssetCtx` frame — `ctx.funding`, the HOURLY
/// rate in force — as the sink's [`FundingRate`] for `series`, observed at `now_ms`: the settlement it
/// applies to is the next whole hour after `now_ms`, and its price is `ctx.oraclePx` (Hyperliquid charges
/// funding on the ORACLE price, not the mark; measured 4.7 bps apart). Decimal strings, bare numbers
/// tolerated. `None` for any other channel, a missing or non-finite rate; an oracle price that is not a
/// usable price is left out (the charge then falls back to the mark).
pub fn funding_from_frame(v: &Value, series: &str, now_ms: i64) -> Option<FundingRate> {
    if v.get("channel").and_then(Value::as_str) != Some("activeAssetCtx") {
        return None;
    }
    let ctx = v.get("data")?.get("ctx")?;
    let number = |k: &str| match ctx.get(k)? {
        Value::String(s) => s.parse::<f64>().ok(),
        other => other.as_f64(),
    };
    let rate = number("funding").filter(|r| r.is_finite())?;
    let next_ts = (now_ms.div_euclid(FUNDING_INTERVAL_MS) + 1) * FUNDING_INTERVAL_MS;
    Some(FundingRate {
        timestamp: now_ms,
        symbol: series.to_string(),
        rate,
        interval_ms: Some(FUNDING_INTERVAL_MS as u64),
        next_timestamp: Some(next_ts),
        predicted: None,
        price: number("oraclePx").filter(|p| vike_bridge_core::is_valid_mark(*p)),
    })
}

// --- A stream's own decoder state --------------------------------------------------------------

/// **A bars stream's rollover cursor**: the most recent snapshot of the currently forming candle. A NEW open-time
/// closes the previous candle; the SAME open-time is an in-progress update; a strictly-OLDER open-time is a stale
/// replay (only possible right after a reconnect) and is dropped. It lives with the stream, so it survives a blip.
#[derive(Default)]
struct BarCursor {
    open: Option<Bar>,
}

impl BarCursor {
    /// Fold one candle: the bar it closes (if any) and the forming one, or `None` for a stale replay.
    fn fold(&mut self, bar: Bar) -> Option<(Option<Bar>, Bar)> {
        let closed = match self.open.as_ref() {
            Some(previous) if bar.timestamp < previous.timestamp => return None,
            Some(previous) if bar.timestamp > previous.timestamp => Some(previous.clone()),
            _ => None,
        };
        self.open = Some(bar.clone());
        Some((closed, bar))
    }
}

/// **A trades stream's cursor: each print is handed on at most once, and never one from before the subscribe.**
/// Hyperliquid answers every `trades` subscribe, each reconnect's replayed one included, with its
/// `subscriptionResponse` and then ONE `trades` frame of the coin's last prints that no flag marks (up to 30, every one
/// older than the subscribe; an empty array for a coin that never traded); every later frame is one block's new prints,
/// all at the block's `time`. Measured 2026-12-05 on 8 mainnet and 4 testnet coins: `time` never went backwards and no
/// two frames shared one, while `tid` is unique but UNORDERED (most prints carry a smaller one than a print before
/// them), so the cursor is the newest `time` plus the `tid`s seen at exactly that millisecond. The history frame moves
/// the cursor and lands nothing, so a print made while the socket was down is lost: a gap, as on every venue. It lives
/// with the stream, which outlives its connection's sessions.
struct TradesCursor {
    /// The next `trades` frame answers a subscribe: it is history.
    history_next: bool,
    /// The newest venue `time` handed on or passed over as history.
    time: i64,
    /// The `tid`s seen at exactly [`Self::time`].
    tids: Vec<u64>,
}

impl Default for TradesCursor {
    /// A new stream's: its first `trades` frame is history even with no `subscriptionResponse` before it.
    fn default() -> Self {
        TradesCursor { history_next: true, time: i64::MIN, tids: Vec::new() }
    }
}

impl TradesCursor {
    /// Whether the print at `time` with `tid` is newer than every print before it, moving the cursor past it when it is.
    /// At the cursor's own millisecond only an unseen `tid` is new (a print stating none cannot be told new there).
    fn advance(&mut self, time: i64, tid: Option<u64>) -> bool {
        if time > self.time {
            self.time = time;
            self.tids.clear();
        } else if time < self.time || tid.is_none_or(|t| self.tids.contains(&t)) {
            return false;
        }
        self.tids.extend(tid);
        true
    }

    /// One frame of the stream: a `subscriptionResponse` makes the next `trades` frame the subscribe's history; a
    /// `trades` frame's prints newer than the cursor are handed on, unless the frame is that history.
    fn frame(&mut self, v: &Value) -> Vec<TickTrade> {
        if v.get("channel").and_then(Value::as_str) == Some("subscriptionResponse") {
            self.history_next = true;
            return Vec::new();
        }
        let Some(rows) = crate::feed::decode::trades_from_frame(v) else { return Vec::new() };
        let history = std::mem::take(&mut self.history_next);
        let fresh: Vec<TickTrade> = rows
            .into_iter()
            .filter(|(tid, t)| self.advance(t.timestamp, *tid))
            .map(|(_, t)| t)
            .collect();
        if history { Vec::new() } else { fresh }
    }
}

// --- The reader -------------------------------------------------------------------------------

thread_local! {
    /// **The trades stream a `subscriptionResponse` last answered on THIS connection** (the engine runs each connection
    /// on a thread of its own, and reads its frames there): its history frame comes next, and an EMPTY one names no coin
    /// to route by.
    static ANSWERED_TRADES: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// The string value of the first `"key":"…"` in `frame` (the venue's compact JSON, values with no escapes).
fn field<'f>(frame: &'f str, key: &str) -> Option<&'f str> {
    let pattern = format!("\"{key}\":\"");
    let at = frame.find(&pattern)? + pattern.len();
    let rest = &frame[at..];
    Some(&rest[..rest.find('"')?])
}

/// A stream's wire name: its type and its coin (and a candle's interval), space-separated (no coin holds a space).
fn wire_name(kind: &str, coin: &str, interval: Option<&str>) -> String {
    match interval {
        Some(interval) => format!("{kind} {coin} {interval}"),
        None => format!("{kind} {coin}"),
    }
}

/// **An `error` frame, as the engine reads it** (decision 0336: a refusal is no link outage). Measured on the mainnet
/// public socket, 2026-12-20: Hyperliquid QUOTES what it refused in `data`, so the stream it names is told apart from
/// its siblings:
///
/// - `Already subscribed: {"type":"bbo","coin":"BTC"}` (a subscription it already serves): no refusal at all, the
///   stream streams on ([`DataClientBusFrame::Control`]);
/// - `Error parsing JSON into valid websocket request: {"method": "subscribe", "subscription": {...}}` (a request it
///   cannot serve, a candle interval it does not know): that stream is refused for good
///   ([`DataClientBusFrame::RefusedOf`], its wire name rebuilt from the quoted subscription);
/// - anything that quotes no subscription: a refusal the engine cannot place, journalled
///   ([`DataClientBusFrame::Refused`]).
///
/// A coin Hyperliquid does not list is no frame at all: it closes the socket (measured the same day), which
/// [`DataClientBusVenue::wire`] never lets happen, since a name is resolved against the venue's own symbology first.
/// No rate-limit frame was observed, so none is read as one to retry.
fn refusal(frame: &str) -> DataClientBusFrame<'_> {
    let data = serde_json::from_str::<Value>(frame)
        .ok()
        .and_then(|v| v.get("data").and_then(Value::as_str).map(str::to_string))
        .unwrap_or_else(|| "an error frame".to_string());
    if data.starts_with("Already subscribed") {
        return DataClientBusFrame::Control;
    }
    let quoted = data.find('{').and_then(|at| serde_json::from_str::<Value>(&data[at..]).ok());
    let subscription = quoted.as_ref().map(|q| q.get("subscription").unwrap_or(q));
    let name = subscription.and_then(|s| {
        let (kind, coin) = (s.get("type")?.as_str()?, s.get("coin")?.as_str()?);
        Some(wire_name(kind, coin, s.get("interval").and_then(Value::as_str)))
    });
    match name {
        Some(name) => DataClientBusFrame::RefusedOf {
            of: DataClientBusRefused::Stream(name.into()),
            retry: false,
            why: data,
        },
        None => DataClientBusFrame::Refused(data),
    }
}

/// The `subscribe`/`unsubscribe` message of the stream named `name` ([`wire_name`]).
fn subscription_message(method: &str, name: &str) -> String {
    let mut parts = name.split(' ');
    let (kind, coin) = (parts.next().unwrap_or_default(), parts.next().unwrap_or_default());
    let mut subscription = serde_json::json!({ "type": kind, "coin": coin });
    if let Some(interval) = parts.next() {
        subscription["interval"] = Value::from(interval);
    }
    serde_json::json!({ "method": method, "subscription": subscription }).to_string()
}

// --- The venue half ---------------------------------------------------------------------------

/// **Test support: hyperliquid's engine row at `n` streams per connection**: the gatewayhub's (the one table,
/// `crates/vike-gatewayhub-client/src/market_data_limits.rs`'s `HYPERLIQUID`, whose own test pins its numbers; today
/// `1`) for a suite or a harness that builds an engine with no gatewayhub.
#[cfg(any(test, feature = "test-support"))]
#[must_use]
pub fn engine_row_for_tests(n: usize) -> vike_data::market_data_limits::MarketDataLimits {
    use vike_data::market_data_limits::{
        MarketDataLimits, MarketDataOwnership, MarketDataSeed, MarketDataSubscribe,
    };
    MarketDataLimits {
        venue: "hyperliquid",
        ownership: MarketDataOwnership::Owned,
        subscribe: MarketDataSubscribe::InPlace,
        streams_per_connection: [Some(n); 4],
        max_connections: Some(10),
        max_subscriptions: Some(1000),
        ceiling: None,
        dial_spacing: std::time::Duration::ZERO,
        args_per_op: 1,
        subscribe_pacing: None,
        seed: MarketDataSeed::Resubscribe,
        reseed_window: std::time::Duration::ZERO,
        seed_budget_percent: 0,
        poll: None,
    }
}

/// **hyperliquid on the one market-data engine** (the module doc): the network's public socket and REST base, its
/// per-IP budget, and the late-populatable symbology cell every stream resolves its user name's wire coin through.
pub struct HyperliquidBus {
    network: VenueNetwork,
    /// The network's `data` socket (its `ws` row plus `/ws`) every connection dials.
    ws: String,
    /// The network's `data` REST base the background symbology and the bars fills read.
    rest: String,
    /// The ONE transport every bars fill reads through ([`DataClientBusClientVenue::bars_seed`]), made at the first
    /// fill on [`Self::rest`]: the fills of this network's engine share its one IP-weight window.
    fills: OnceLock<HyperliquidTransport>,
    /// Shared, late-populatable resolver cell. Held behind an `Arc<Mutex<…>>` (not a plain
    /// `Option`) so the app can construct the engine synchronously at startup — no blocking network
    /// I/O, matching every other venue — then fill in the symbology from a background thread
    /// via [`HyperliquidBus::symbology_cell`]. Read once per stream (rare), so the lock never
    /// contends.
    symbology: Arc<Mutex<Option<Arc<Symbology>>>>,
    /// The network's per-IP budget ([`ip_budget`]).
    budget: Arc<DataClientBusIpBudget>,
}

/// Whether a `subscribe_bars` on an instrument of `class` should ALSO hold the `activeAssetCtx` mark stream (the
/// client adds the venue's `mark_streams` row): every row but a SPOT pair, whose ctx channel is
/// `activeSpotAssetCtx` and carries no `markPx`. `None` (the list is not loaded yet) pairs it: the mark stream then
/// waits for the list itself and is refused for a spot pair in words ([`HyperliquidBus`]'s `wire`). Pure — the
/// ONE place the pairing predicate lives; the class is the row's, never read off the name.
fn should_pair_mark(class: Option<AssetClass>) -> bool {
    class != Some(AssetClass::CryptoSpot)
}

impl HyperliquidBus {
    /// The venue half reading `network`'s public `data` rows out of hyperliquid's rows `urls`
    /// (`VenueNetwork::Mainnet` for a caller that names no network: public market data is mainnet's),
    /// with no symbology: a stream then waits for one and refuses ([`resolve_instrument`]); give it one with
    /// [`Self::with_symbology`] or [`Self::with_background_symbology`].
    ///
    /// # Errors
    /// A row's refusal: nothing is dialled.
    pub fn new(network: VenueNetwork, urls: &VenueUrls) -> Result<Self, UrlRefusal> {
        Ok(HyperliquidBus {
            network,
            ws: crate::config::websocket_url(network, urls, UrlChannel::Data)?,
            rest: crate::config::base_url(network, urls, UrlChannel::Data, UrlProtocol::Rest)?
                .to_string(),
            fills: OnceLock::new(),
            symbology: Arc::new(Mutex::new(None)),
            budget: ip_budget(network),
        })
    }

    /// Thread in the resolved [`Symbology`] so a user name (`"HYPEUSDC"`, `"BTCUSDC.P"`) maps to its venue
    /// `coin` (`"@107"`, `"BTC"`) for the WS subscription.
    #[must_use]
    pub fn with_symbology(self, symbology: Arc<Symbology>) -> Self {
        *self.symbology.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(symbology);
        self
    }

    /// **Fill the symbology cell from the venue's own `meta` + `spotMeta`, on a background thread** (decision
    /// 0218): the non-blocking path [`Self::symbology_cell`] describes, so every user name (`HYPEUSDC`,
    /// `BTCUSDC.P`) resolves to its wire coin (`@107`, `BTC`) in the production engine. Reads on THIS feed's
    /// network (its `data` REST row). Three attempts, [`SYMBOLOGY_RETRY`] apart, then it gives up and a stream is
    /// refused in words once [`SYMBOLOGY_WAIT`] has passed.
    #[must_use]
    pub fn with_background_symbology(self) -> Self {
        let (cell, network, rest) = (self.symbology_cell(), self.network, self.rest.clone());
        let spawned = std::thread::Builder::new()
            .name("hyperliquid-feed-symbology".to_string())
            .spawn(move || {
                let transport = crate::transport::HyperliquidTransport::new(network, &rest);
                // Asked once per try: the tries below are this read's one retry layer, so a throttle is not
                // asked again three times inside each of them (`info_once`).
                let read = |kind: &str| transport.info_once(&serde_json::json!({ "type": kind }));
                let read_both = |attempt: u32| match (read("meta"), read("spotMeta")) {
                    (Ok(meta), Ok(spot)) => Some(Symbology::from_meta(&meta, &spot)),
                    (meta, spot) => {
                        let why = meta.err().or(spot.err()).map(|e| e.to_string());
                        tracing::warn!(
                            target: "vike_hyperliquid", attempt, why = ?why,
                            "the feed's spot symbology could not be read; a spot pair is priced only once it is"
                        );
                        None
                    }
                };
                let pauses = [SYMBOLOGY_RETRY; SYMBOLOGY_ATTEMPTS as usize - 1];
                if let Some(symbology) = vike_utility::retry::retry_on_pauses(
                    &pauses,
                    read_both,
                    Option::is_some,
                    std::thread::sleep,
                ) {
                    *cell.lock().unwrap_or_else(std::sync::PoisonError::into_inner) =
                        Some(Arc::new(symbology));
                }
            });
        if let Err(e) = spawned {
            tracing::warn!(target: "vike_hyperliquid", error = %e, "the feed's symbology thread did not start");
        }
        self
    }

    /// A clone of the shared symbology cell so a caller can populate it *after* construction — the
    /// non-blocking path: build the feed at startup, then fetch `meta`/`spotMeta` on a background
    /// thread and `*cell.lock().unwrap() = Some(Arc::new(symbol))`. Until it's filled, a stream waits
    /// ([`resolve_instrument`]).
    pub fn symbology_cell(&self) -> Arc<Mutex<Option<Arc<Symbology>>>> {
        Arc::clone(&self.symbology)
    }
}

impl DataClientBusVenue for HyperliquidBus {
    const VENUE: vike_model::Venue = VENUE;
    const DIAL_CARRIES_STREAMS: bool = false;

    /// `stream`'s symbol is a USER name: its wire name carries the row's coin, which may wait for the background
    /// symbology ([`resolve_instrument`], up to [`SYMBOLOGY_WAIT`], once after a start). A spot pair has no mark; the
    /// pump's shallow book is the `l2Book` stream itself (20 levels a side, a whole book every push).
    fn wire(&self, stream: &DataClientBusStream) -> Result<DataClientBusWire, CarriedRefusal> {
        let symbol = stream.symbol();
        let instrument = resolve_instrument(&self.symbology, symbol.as_str(), SYMBOLOGY_WAIT)
            .map_err(|refusal| refusal.carried())?;
        let coin = instrument.coin.as_str();
        let name = match stream {
            DataClientBusStream::Book(_) | DataClientBusStream::ShallowBook(_) => {
                wire_name("l2Book", coin, None)
            }
            DataClientBusStream::Top(_) => wire_name("bbo", coin, None),
            DataClientBusStream::Trades(_) => wire_name("trades", coin, None),
            DataClientBusStream::Bars(_, interval) => {
                wire_name("candle", coin, Some(interval.to_string().as_str()))
            }
            DataClientBusStream::Mark(_) if instrument.asset_class == AssetClass::CryptoSpot => {
                let symbol = symbol.as_str().to_string();
                return Err(RefusalHyperliquidFeed::SpotHasNoMark { symbol }.carried());
            }
            DataClientBusStream::Mark(_) => wire_name("activeAssetCtx", coin, None),
        };
        Ok(DataClientBusWire { route: self.ws.clone(), name })
    }

    /// The bare public socket: its streams are subscribed by message.
    fn dial_url(&self, route: &str, _names: &[&str]) -> String {
        route.to_string()
    }

    /// One subscription a message: the row's `args_per_op` is 1, so `names` holds one.
    fn subscribe_frame(&self, names: &[&str], _id: u64) -> String {
        subscription_message("subscribe", names.first().copied().unwrap_or_default())
    }

    fn unsubscribe_frame(&self, names: &[&str], _id: u64) -> String {
        subscription_message("unsubscribe", names.first().copied().unwrap_or_default())
    }

    /// The module doc's reader: `channel` and coin, off the text.
    fn frame_stream<'f>(&self, frame: &'f str) -> DataClientBusFrame<'f> {
        let Some(channel) = field(frame, "channel") else { return DataClientBusFrame::Unnamed };
        let named = |name: String| DataClientBusFrame::Stream(name.into());
        match channel {
            "pong" => DataClientBusFrame::Control,
            "error" => refusal(frame),
            "subscriptionResponse" => {
                let (Some(kind), Some(coin)) = (field(frame, "type"), field(frame, "coin")) else {
                    return DataClientBusFrame::Control;
                };
                let name = wire_name(kind, coin, field(frame, "interval"));
                if kind == "trades" {
                    ANSWERED_TRADES.with(|answered| *answered.borrow_mut() = Some(name.clone()));
                }
                named(name)
            }
            "trades" => {
                let answered = ANSWERED_TRADES.with(|answered| answered.borrow_mut().take());
                match field(frame, "coin") {
                    Some(coin) => named(wire_name("trades", coin, None)),
                    None => answered.map_or(DataClientBusFrame::Control, named),
                }
            }
            "candle" => match (field(frame, "s"), field(frame, "i")) {
                (Some(coin), Some(interval)) => named(wire_name("candle", coin, Some(interval))),
                _ => DataClientBusFrame::Unnamed,
            },
            "l2Book" | "bbo" | "activeAssetCtx" => match field(frame, "coin") {
                Some(coin) => named(wire_name(channel, coin, None)),
                None => DataClientBusFrame::Unnamed,
            },
            _ => DataClientBusFrame::Unnamed,
        }
    }

    /// A quote, a block's new prints (the stream's [`TradesCursor`]), a candle (its close inferred by the stream's
    /// [`BarCursor`]), or a perpetual's ctx: the hourly funding in force and the venue mark, stamped at receipt (the
    /// frame states no time). Labels are the client's: a decoder states the wire's.
    fn decode(
        &self,
        stream: &DataClientBusStream,
        state: &mut DataClientBusDecoder,
        frame: &str,
        out: &mut dyn FnMut(DataClientEvent, u64),
    ) {
        let Ok(v) = serde_json::from_str::<Value>(frame) else { return };
        match stream {
            DataClientBusStream::Top(_) => {
                if let Some(quote) = crate::feed::decode::bbo_to_quote(&v) {
                    out(DataClientEvent::Quote(quote), 0);
                }
            }
            DataClientBusStream::Trades(_) => {
                let Some(cursor) = decoder_state::<TradesCursor>(state) else { return };
                let fresh = cursor.frame(&v);
                if !fresh.is_empty() {
                    out(DataClientEvent::Trades(fresh), 0);
                }
            }
            DataClientBusStream::Bars(..) => {
                let Some(bar) = crate::feed::decode::candle_to_bar(&v) else { return };
                let Some((closed, forming)) =
                    decoder_state::<BarCursor>(state).and_then(|cursor| cursor.fold(bar))
                else {
                    return; // a stale replay: the forming candle stands
                };
                if let Some(closed) = closed {
                    out(DataClientEvent::InferredClose(closed), 0);
                }
                out(DataClientEvent::Bar(BarKline { bar: forming, closed: false }), 0);
            }
            DataClientBusStream::Mark(symbol) => {
                let now = now_ms();
                if let Some(funding) = funding_from_frame(&v, symbol.as_str(), now) {
                    out(DataClientEvent::Funding(funding), 0);
                }
                if let Some(px) = mark_from_frame(&v) {
                    out(DataClientEvent::Mark(DataClientMark { px, ts: now }), 0);
                }
            }
            DataClientBusStream::Book(_) | DataClientBusStream::ShallowBook(_) => {}
        }
    }

    /// Never a fold: every `l2Book` frame is a whole book ([`Self::book_snapshot`]).
    fn fold(&self, _frame: &str, _books: &mut [&mut L2Book]) -> WebsocketSessionDepthOperation {
        WebsocketSessionDepthOperation::Ignored
    }

    /// An `l2Book` push, read without a `Value` tree in the venue's own shape ([`crate::feed::decode::decode_l2book`]),
    /// its levels best first, its venue `time` both the sequence and the frame's time.
    fn book_snapshot(&self, frame: &str) -> Option<(DataClientBusSnapshot, i64)> {
        let snapshot = crate::feed::decode::decode_l2book(frame)?;
        let seq = u64::try_from(snapshot.time).unwrap_or(0);
        Some(((seq, snapshot.bids, snapshot.asks), snapshot.time))
    }

    /// Every `l2Book` push is a whole book: none re-seeds on a timer.
    fn timed_reseed(&self, _stream: &DataClientBusStream) -> bool {
        false
    }

    /// The venue's pump row and its app-level ping, every class alike. hyperliquid documents no close notice:
    /// disconnects "may happen periodically and without announcement".
    fn session(
        &self,
        _class: MarketDataClass,
        _route: &str,
    ) -> WebsocketSessionMarketOptions<'static> {
        let row = WebsocketSessionKnobs { subscribe_frame: false, ..spec::row(VENUE.word()) };
        row.opts(None, Some(PING_MESSAGE))
    }

    fn depth_timings(&self) -> VenueTimingsDepth {
        HYPERLIQUID.depth()
    }

    /// The network's ONE budget, which the exec side's user-data sockets count in.
    fn ip_budget(&self) -> Option<Arc<DataClientBusIpBudget>> {
        Some(Arc::clone(&self.budget))
    }

    /// A bars fill's one `candleSnapshot` (the module doc), on the venue's one REST pool: what the seed worker charges
    /// into the ledger. Nothing else here seeds by REST (a book seeds on its own stream).
    fn seed_cost(&self, stream: &DataClientBusStream) -> DataClientBusSeedCost {
        let weight = match stream {
            DataClientBusStream::Bars(..) => crate::transport::info_weight("candleSnapshot") as u32,
            _ => 0,
        };
        DataClientBusSeedCost { pool: "info", market: VenueRateLimitsMarket::Perp, weight }
    }
}

impl DataClientBusClientVenue for HyperliquidBus {
    const DISPLAY: &'static str = "Hyperliquid";
    /// This venue's mark wire is documented, so its mark stream ships ON;
    /// `venue.hyperliquid.mark_streams = 0` turns it off (decision 0095).
    const MARK_STREAMS_DEFAULT_ON: bool = true;
    /// No REST warm-up: a chart fills from the first live candle forward. ⚠ It stays `false` though [`Self::bars_seed`]
    /// answers, and `FILLS_BARS` does not make it `true`: the two read ONE method for two things. A warm-up REPLACES the
    /// lane's whole series at every subscribe with what `bars_seed` answers (here a fill's short window, where the
    /// start history is the datahub's), and asks it on the lane's own thread, outside the seed worker and the ledger; a
    /// fill only adds the closed bars a drop lost.
    const SEEDS_BARS: bool = false;
    /// A drop's hole is filled from [`Self::bars_seed`] (the module doc's bars fill, decision 0344).
    const FILLS_BARS: bool = true;
    const DEPTH_LEVELS: usize = DEPTH_LEVELS;

    fn pairs_mark(&self, symbol: &str) -> bool {
        let loaded =
            self.symbology.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
        should_pair_mark(loaded.as_deref().and_then(|s| s.by_symbol(symbol)).map(|i| i.asset_class))
    }

    /// A bars lane's FILL read, never its warm-up (`SEEDS_BARS`): the newest [`FILL_WINDOW_BARS`] candles of `symbol`'s
    /// `interval` up to now, the forming one included (the engine keeps the closed ones after the lane's last close),
    /// from this network's `candleSnapshot` for the coin the stream subscribes. The list is not waited for: a lane that
    /// fills has streamed, so it is loaded. A series with no fixed width has no window, and the engine fills none.
    fn bars_seed(&self, symbol: Symbol, interval: BarInterval) -> Result<Vec<Bar>, String> {
        let Some(step_ms) = interval.step_ms() else { return Ok(Vec::new()) };
        let instrument =
            resolve_instrument(&self.symbology, symbol.as_str(), std::time::Duration::ZERO)
                .map_err(|refusal| refusal.to_string())?;
        let transport =
            self.fills.get_or_init(|| HyperliquidTransport::new(self.network, &self.rest));
        let now = now_ms();
        crate::history::klines::fetch_candles_range_on(
            transport,
            &instrument.coin,
            &interval.to_string(),
            now - FILL_WINDOW_BARS * step_ms,
            now,
        )
        .map_err(|refusal| refusal.to_string())
    }
}

/// Max time a stream waits for the background symbology load before it is refused: long enough for
/// [`HyperliquidBus::with_background_symbology`]'s three attempts [`SYMBOLOGY_RETRY`] apart.
const SYMBOLOGY_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

/// How many times [`HyperliquidBus::with_background_symbology`] tries the two reads, and the pause between tries.
const SYMBOLOGY_ATTEMPTS: u32 = 3;
const SYMBOLOGY_RETRY: std::time::Duration = std::time::Duration::from_secs(5);

/// Resolve a USER name (`"BTCUSDC.P"`, `"HYPEUSDC"`) to the venue `coin` (`"BTC"`, `"@107"`) for a WS
/// subscription: [`resolve_instrument`]'s row's coin.
///
/// # Errors
/// [`resolve_instrument`]'s.
#[cfg(test)]
fn resolve_coin(
    cell: &Arc<Mutex<Option<Arc<Symbology>>>>,
    symbol: &str,
) -> Result<String, RefusalHyperliquidFeed> {
    resolve_instrument(cell, symbol, SYMBOLOGY_WAIT).map(|instrument| instrument.coin)
}

/// The row of the USER name `symbol` in the feed's [`Symbology`], which is loaded on a BACKGROUND thread after the
/// feed is constructed (so startup stays network-free) — so this WAITS up to `wait` (a stream passes
/// [`SYMBOLOGY_WAIT`]) for the cell to fill, but only WHILE it is still empty. It runs on the subscribing caller's
/// thread (a session reader, which a venue call may block), once after a start. This closes the startup /
/// restored-workspace race: a chart present at launch subscribes once the list is read.
///
/// # Errors
/// The list is not loaded within `wait`, or it holds no row of that user name (an old spelling such
/// as `BTC` or `HYPE/USDC` included): each in words, and nothing is subscribed. The raw name is never sent as a
/// coin (audit flag HL-3). A miss names the loaded listing again by the kept list as it is now
/// (`Symbology::named_again`, no venue read) first, so a list refreshed after the load counts.
fn resolve_instrument(
    cell: &Arc<Mutex<Option<Arc<Symbology>>>>,
    symbol: &str,
    wait: std::time::Duration,
) -> Result<InstrumentRef, RefusalHyperliquidFeed> {
    let deadline = std::time::Instant::now() + wait;
    loop {
        let loaded = cell.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
        if let Some(symbology) = loaded {
            // Symbology loaded: resolve now — a miss won't change with more waiting.
            if let Some(instrument) = symbology.by_symbol(symbol) {
                return Ok(instrument.clone());
            }
            let again = Arc::new(symbology.named_again());
            *cell.lock().unwrap_or_else(std::sync::PoisonError::into_inner) =
                Some(Arc::clone(&again));
            return again.by_symbol(symbol).cloned().ok_or_else(|| {
                let fix = again.why_unnamed().map(|why| format!("; {why}")).unwrap_or_default();
                RefusalHyperliquidFeed::NoInstrument { symbol: symbol.to_string(), fix }
            });
        }
        if std::time::Instant::now() >= deadline {
            let symbol = symbol.to_string();
            return Err(RefusalHyperliquidFeed::ListNotLoaded {
                symbol,
                wait_ms: wait.as_millis(),
            });
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

#[path = "feed_tests.rs"]
#[cfg(test)]
mod feed_tests;
