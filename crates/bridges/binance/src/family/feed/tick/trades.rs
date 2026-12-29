//! The Binance-grammar aggTrade stack — WS/REST decode, the live `subscribe_trades` feed, and the
//! backward-paging backfill. Shared by vike-binance (`crate::feed::tick::trades`) and vike-aster
//! (`vike_aster::feed::tick::trades`), each passing its own [`FamilySpec`] (F9, dedup rung 2).
//!
//! Aster's `@aggTrade` wire shape (`a`/`p`/`q`/`T`/`m`, both the WS push event and the REST array
//! element) is byte-identical to Binance's, so the two venues' `feed/tick/trades.rs` files were copies. The
//! decode + splice + paging logic lives here once; the venues keep only their host resolution
//! (the [`UrlTable`] they hand in) and their thin `pub` backfill wrappers.
//!
//! Field mapping — the WS `@aggTrade` push event and each REST `aggTrades` array element share the
//! same shape (REST just omits `"e"`/`"s"`):
//!
//! | wire key | → | [`AggTrade`] / [`vike_marketdata::TickTrade`] field |
//! |----------|---|-------------------------------------------------|
//! | `"a"`    |   | `AggTrade.id` — aggregate trade id (REST ascending; the dedup/order key) |
//! | `"T"`    |   | `tick.ts` — trade time ms (NOT event time `"E"`) |
//! | `"p"`    |   | `tick.price` — string → f64 |
//! | `"q"`    |   | `tick.size` — string → f64 |
//! | `"m"`    |   | `tick.is_buyer_maker` — the aggTrades convention (see `crates/vike-marketdata/src/aggressor.rs`'s `classify`) |
//! | (caller) |   | `tick.symbol` — never read off the wire (WS carries `"s"`, REST carries none); always the caller's argument, same convention as the kline mapper |
//!
//! **Non-finite/non-positive guard:** a decoded `price`/`size` that fails to parse, is non-finite
//! (`inf`/`NaN` — Rust's `f64::from_str` parses `"inf"`/`"infinity"`/`"nan"` successfully and an
//! out-of-range exponent like `"1e400"` silently overflows to `+Inf` rather than erroring, so a
//! parse-failure check alone would NOT catch these), or is `<= 0.0` is rejected at this seam:
//! `None` from [`websocket_agg_trade`], silently skipped element-wise (not batch-failing) in
//! [`rest_agg_trades`]. A `+Inf` or zero size reaching a downstream volume fold (tick/volume-bar
//! builders) would spin or corrupt the running total — this is the one guard seam both entry
//! points share, and the guard itself is the workspace's one (`vike_bridge_core::is_valid_trade`).
//!
//! **The live tape is the market-data engine's** (decision 0333): the stream (`@trade` on a raw-lane book,
//! `@aggTrade` on an aggregate one, [`trades_stream`] on [`trades_route`]) is ONE stream the tick pump and every session
//! lane hold together, and a session lane's warm-up is its own (the client venue's `trades_warmup`, which
//! `crate::family::feed::bus`'s `FamilyBus` answers here): the newest prints of the stream's id space
//! ([`fetch_agg_trades_latest`], on a bounded agent), then what the stream delivered meanwhile, past the warm-up's last
//! id (`vike_bridge_core::data_client::bus::client`'s module doc). A reconnect does not warm up again: nothing
//! downstream de-dupes past the one splice, so re-warming would re-emit a whole historical block the sink has already
//! seen; a rare duplicate live print across a reconnect is the smaller problem for a tick/volume-bar builder.
//!
//! **Backfill: a REST error is NOT end-of-history.** The backward pager stops on an empty page,
//! because on a contiguous id space an empty page below `before_id` means there is nothing older to
//! fetch. That made the *fetch's* failure modes load-bearing, and they used to be erased twice over:
//! the backfill entry point called the page fetch through `unwrap_or_default()`, so ANY transport
//! fault, 429, or 5xx became an empty page and therefore a clean "end of history"; and a `200` whose
//! body was not a JSON array parsed to an empty vec through the deliberately-lenient
//! [`rest_agg_trades`], with the same result. `truncated` was set only by the `max_pages` cap, so an
//! error-truncated backfill was indistinguishable from a complete one — and vike-app's run-once
//! spawn guard (`bf_spawned`, insert-only) meant that symbol never refetched.
//!
//! The producer half of that is fixed here (PR #937 fixed the consumer half — it staged pages it
//! could not deliver, which does not help when the pages were never fetched):
//!
//! 1. The page fetch (`fetch_agg_trades_from_id`) now RETRIES a `429`/`418` on the shared
//!    [`vike_bridge_core::retry::retry_rate_limited`] cadence — honoring `Retry-After`, the same
//!    driver and the same classification the sibling kline pager
//!    ([`crate::family::history::klines`]'s `fetch_page_rate_limited`) uses, and a 5xx on the same cadence
//!    (owner ruling B-6). This is not a second retry layer: `ureq` has none, and this path had
//!    none. Everything else (transport fault, another 4xx, unparseable body, retry exhaustion)
//!    fails FAST with the venue's error string — a 400 `Invalid symbol` is not worth six backoffs.
//! 2. A `200` whose body is not a JSON array is an error, not an empty page
//!    ([`parse_agg_trades_page`], the strict twin of [`rest_agg_trades`]).
//! 3. The walk reports WHY it stopped — [`BackfillOutcome`]/[`BackfillStop`]. `Complete`, `Capped`
//!    and `Failed` are three distinguishable answers, and the two truncating ones warrant different
//!    operator responses: `Capped` means more history exists and a bigger cap would reach it;
//!    `Failed` means this call lost data the venue still has, so the SAME request is worth retrying.
//!
//! Whatever pages were already collected are still emitted on a `Failed` — they are good data, and
//! dropping them would just be a second silent loss.

use std::time::Duration;

use serde::Deserialize;
use vike_bridge_core::http::get_raw;
use vike_bridge_core::is_valid_trade;
use vike_bridge_core::retry::{RetryBackoffPolicy, RetryVerdict, retry_rate_limited};
use vike_transport::http::body_head;

use crate::family::{FamilySpec, TradesLane, UrlTable};

#[cfg(doc)]
use crate::family::history::trades::{
    AggTradePageFetch, BackfillOutcome, BackfillStop, agg_trades_backfill_reported,
    backfill_agg_trades_backward_reported,
};

/// One aggregated trade: the id used for dedup/ordering across the REST-warmup → WS-live splice,
/// plus the mapped [`vike_marketdata::TickTrade`].
///
/// `Debug` so a `Result<Vec<AggTrade>, _>` — the page shape [`AggTradePageFetch`] returns — can be
/// asserted on directly (`unwrap_err` and friends require the `Ok` type to be printable).
#[derive(Debug)]
pub struct AggTrade {
    pub id: u64,
    pub tick: vike_marketdata::TickTrade,
}

/// Wire shape shared by the WS `@aggTrade` push event and each REST `aggTrades` array element. `e`
/// is only ever present on the WS side (REST omits it — `#[serde(default)]` tolerates that).
/// `E`/`s`/`f`/`l` carry nothing this module needs and are simply left undeclared — serde ignores
/// unknown JSON keys by default.
#[derive(Deserialize)]
struct AggTradeWire {
    #[serde(default)]
    e: Option<String>,
    a: u64,
    p: String,
    q: String,
    #[serde(rename = "T")]
    ts: i64,
    m: bool,
}

/// The WS `@trade` push event and each REST `trades` array element — the RAW-trade lane's twin of
/// [`AggTradeWire`] (see [`TradesLane::Raw`]).
///
/// Two payloads, one struct, because they disagree on every field NAME while carrying the same five
/// values. Measured live:
///
/// ```text
/// WS   {"e":"trade","E":..,"T":1785701708156,"s":"BTCUSDT","t":7947574407,"p":"63437.30","q":"0.003","m":false,..}
/// REST {"id":7947579848,"price":"63440.80","qty":"0.001","time":1785702045391,"isBuyerMaker":true,..}
/// ```
///
/// `serde(alias)` accepts either spelling per field, so one `Deserialize` covers both; extra keys
/// (`X`, `st`, `quoteQty`, `isRPITrade`) are ignored as usual.
#[derive(Deserialize)]
struct RawTradeWire {
    #[serde(default)]
    e: Option<String>,
    #[serde(alias = "id")]
    t: u64,
    #[serde(alias = "price")]
    p: String,
    #[serde(alias = "qty")]
    q: String,
    #[serde(rename = "T", alias = "time")]
    ts: i64,
    #[serde(alias = "isBuyerMaker")]
    m: bool,
}

impl From<RawTradeWire> for AggTradeWire {
    /// The raw lane reuses every downstream step by mapping onto the aggregate shape — its `t` (raw
    /// trade id) becomes `a`. **The two id spaces are NOT interchangeable**; see
    /// [`TradesLane::Raw`] for what that costs.
    fn from(w: RawTradeWire) -> Self {
        AggTradeWire { e: w.e, a: w.t, p: w.p, q: w.q, ts: w.ts, m: w.m }
    }
}

/// WS `@trade` event JSON → [`AggTrade`]; `None` on a non-`trade` event or a bad price/size — the
/// raw-lane twin of [`websocket_agg_trade`].
pub fn websocket_raw_trade(symbol: &str, json: &str) -> Option<AggTrade> {
    let wire: RawTradeWire = serde_json::from_str(json).ok()?;
    if wire.e.as_deref() != Some("trade") {
        return None;
    }
    map_wire(symbol, wire.into())
}

/// REST `trades` array JSON → `Vec<AggTrade>` — the raw-lane twin of [`rest_agg_trades`], with the
/// same element-wise tolerance (a malformed element is skipped; a malformed body yields empty).
pub fn rest_raw_trades(symbol: &str, json: &str) -> Vec<AggTrade> {
    let Ok(wires) = serde_json::from_str::<Vec<RawTradeWire>>(json) else {
        return Vec::new();
    };
    wires.into_iter().filter_map(|w| map_wire(symbol, w.into())).collect()
}

/// Decode+validate one wire record; `None` on an unparseable or out-of-range price/size.
fn map_wire(symbol: &str, w: AggTradeWire) -> Option<AggTrade> {
    let price = w.p.parse::<f64>().ok()?;
    let size = w.q.parse::<f64>().ok()?;
    if !is_valid_trade(price, size) {
        return None;
    }
    Some(AggTrade {
        id: w.a,
        tick: vike_marketdata::TickTrade {
            timestamp: w.ts,
            // 0 = "not stamped" sentinel (vike-model doc): mappers stay pure/deterministic;
            // the feed loop stamps machine receive time just before each sink.trade emit.
            local_timestamp: 0,
            price,
            size,
            is_buyer_maker: w.m,
            symbol: symbol.into(),
        },
    })
}

/// WS `@aggTrade` event JSON → [`AggTrade`]. `None` on a non-`aggTrade` event, malformed JSON, or a
/// non-finite/non-positive price or size (module doc).
pub fn websocket_agg_trade(symbol: &str, json: &str) -> Option<AggTrade> {
    let wire: AggTradeWire = serde_json::from_str(json).ok()?;
    if wire.e.as_deref() != Some("aggTrade") {
        return None;
    }
    map_wire(symbol, wire)
}

/// REST `aggTrades` array JSON → `Vec<AggTrade>`, ascending by id (venue order preserved).
/// Malformed top-level JSON yields an empty vec; an individual malformed/non-finite/non-positive
/// element is skipped in place rather than failing the whole batch.
pub fn rest_agg_trades(symbol: &str, json: &str) -> Vec<AggTrade> {
    let Ok(wires) = serde_json::from_str::<Vec<AggTradeWire>>(json) else {
        return Vec::new();
    };
    wires.into_iter().filter_map(|w| map_wire(symbol, w)).collect()
}

/// Strict twin of [`rest_agg_trades`] for the BACKFILL page path: identical element-wise tolerance
/// (a non-finite/non-positive element is skipped in place), but a body that is not a JSON array of
/// aggTrade records at all is an **error** instead of an empty vec.
///
/// The two callers genuinely want different things from the same bytes. The live warmup is a
/// best-effort seed — an unusable body there costs a historical prefix the buffered live trades make
/// up for, so [`rest_agg_trades`]'s lenient `Vec::new()` is right. On the backfill path an empty
/// page is a *decision*: [`backfill_agg_trades_backward_reported`] reads it as "nothing older
/// exists" and stops the walk. A garbled body must not be able to impersonate that (module doc).
pub fn parse_agg_trades_page(
    venue: &str,
    symbol: &str,
    body: &str,
) -> Result<Vec<AggTrade>, String> {
    let wires: Vec<AggTradeWire> = serde_json::from_str(body)
        .map_err(|e| format!("{venue} aggTrades json: {e}: {}", body_head(body)))?;
    Ok(wires.into_iter().filter_map(|w| map_wire(symbol, w)).collect())
}

// -------------------------------------------------------------------------------------------
// URL builders (pure — each venue unit-tests them through its own wrapper, with its own hosts)
// -------------------------------------------------------------------------------------------

/// REST warmup depth (module doc: `limit=1000`) — the newest N aggTrades, ascending by id.
pub const TRADES_SEED_LIMIT: usize = 1000;
/// The route of the trade lane's stream (decision 0251): the futures `@trade` stream is PUBLIC class, `@aggTrade`
/// MARKET class; spot has no classes, so both doors are its one host.
pub fn trades_route(urls: &UrlTable, is_perp: bool) -> String {
    match urls.trades_lane(is_perp) {
        TradesLane::Raw => urls.public_websocket(is_perp),
        TradesLane::Aggregated => urls.market_websocket(is_perp),
    }
}

/// The WS stream suffix this (venue, instrument-class) pair's trade lane rides: `@trade` on
/// [`TradesLane::Raw`] (every Binance book), `@aggTrade` on [`TradesLane::Aggregated`] (Aster).
pub fn trades_stream(urls: &UrlTable, is_perp: bool) -> &'static str {
    match urls.trades_lane(is_perp) {
        TradesLane::Raw => "@trade",
        TradesLane::Aggregated => "@aggTrade",
    }
}

/// The REST warmup URL for whichever lane [`trades_stream`] picked, so the seed's ids land in the
/// SAME space as the live stream's. Pairing them wrongly would make the warm-up's splice by id compare
/// aggregate ids against raw trade ids — two unrelated sequences, so nothing would ever dedup.
pub fn trades_rest_url(urls: &UrlTable, api_symbol: &str, is_perp: bool, limit: usize) -> String {
    match urls.trades_lane(is_perp) {
        TradesLane::Raw => format!(
            "{}{}?symbol={api_symbol}&limit={limit}",
            urls.rest(is_perp),
            urls.raw_trades_path(is_perp)
        ),
        TradesLane::Aggregated => agg_trades_rest_url(urls, api_symbol, is_perp, limit, None),
    }
}

/// Spot-vs-USDⓈ-M-futures `aggTrades` REST URL (the warmup + the `fromId` backfill page share this
/// builder) for `api_symbol` (already `.P`-stripped) — the ONE place that decides which host+path
/// serves aggTrades, so the URL-builder tests and the real fetch never drift. `from_id: None`
/// builds the warmup's `?symbol=&limit=` query; `Some(id)` appends `&fromId=` for the
/// backward-paging backfill. Pure (no network).
///
/// Note the perp path is a genuine per-venue divergence carried by the [`UrlTable`], NOT unified —
/// see [`UrlTable::perp_agg_trades_path`].
pub fn agg_trades_rest_url(
    urls: &UrlTable,
    api_symbol: &str,
    is_perp: bool,
    limit: usize,
    from_id: Option<u64>,
) -> String {
    let (base, path) = (urls.rest(is_perp), urls.agg_trades_path(is_perp));
    let mut url = format!("{base}{path}?symbol={api_symbol}&limit={limit}");
    if let Some(id) = from_id {
        url.push_str(&format!("&fromId={id}"));
    }
    url
}

// -------------------------------------------------------------------------------------------
// The live tape's REST warm-up (the module doc).
// -------------------------------------------------------------------------------------------

/// Wall-clock ceiling on a session lane's REST warm-up ([`fetch_agg_trades_latest`]), run on the lane's
/// warm-up thread when its stream first opens.
///
/// **Why it needs its own number.** The shared `vike_transport::http::blocking_agent` carries a
/// 30 s global timeout, sized for a backfill pager; a warm-up that hangs that long keeps its lane
/// buffering the live prints it cannot hand on yet.
///
/// **Ten seconds, measured.** MEASURED 2026-08-08 from the CI box (DE), `curl -w %{time_total}` against
/// `api.binance.com/api/v3/aggTrades?symbol=BTCUSDT&limit=1000` — the exact request this issues,
/// [`TRADES_SEED_LIMIT`] and all — ten samples: 0.275, 0.278, 0.284, 0.490, 0.508, 0.714, 0.719,
/// 0.732, 0.950, 0.954 s. So a healthy warmup is a third of a second and a slow one is under one, and
/// ten seconds is 10–36× the observed range. It is deliberately the same window as the dial
/// (`vike_bridge_core::websocket_session::spec`'s `CONNECT_10S`), which is what keeps the feed-stop budget's
/// arithmetic a single largest-position number rather than a growing sum.
///
/// **What a timeout costs, so the trade is visible:** the warmup degrades to an EMPTY seed (the arm
/// below already does this for any fetch error) — the feed still goes live on buffered trades and
/// loses only the historical prefix, which is exactly what a 30 s wait was buying at 30x the
/// teardown cost.
const WARMUP_TIMEOUT: Duration = Duration::from_secs(10);

/// The agent [`fetch_agg_trades_latest`] issues its one request through — a named rung so the bound
/// is OBSERVABLE (`agent.config().timeouts().global`) rather than merely written down. See
/// `the_startup_warmup_runs_on_a_bounded_agent_not_the_pagers`.
fn warmup_agent() -> ureq::Agent {
    vike_transport::http::blocking_agent_with_timeout(WARMUP_TIMEOUT)
}

/// REST `GET …/aggTrades?symbol=&limit=` — a session trade lane's one-time warm-up. Mirrors each venue's `history.rs::fetch_klines_latest` shape exactly: one un-throttled
/// request (no paging/rate-limit retry — this is called once per connection attempt, never in a
/// backfill loop), a plain 2xx/error status split. `api_symbol` (already
/// `.P`-stripped) + `is_perp` pick the endpoint via [`agg_trades_rest_url`]; `label_symbol` is the
/// SINK/series label stamped on every decoded [`vike_marketdata::TickTrade`] — the ORIGINAL
/// (`.P`-suffixed for a perp) symbol, so a perp's ticks never collide with its spot twin's series
/// key. Spot passes `api_symbol == label_symbol` and `is_perp = false`.
///
/// ⚠ The agent is [`WARMUP_TIMEOUT`]-bounded, NOT the shared 30 s `blocking_agent` every other REST
/// helper in this file uses — see that constant for why a warm-up is budgeted differently from a
/// pager.
pub(crate) fn fetch_agg_trades_latest(
    spec: &FamilySpec,
    api_symbol: &str,
    label_symbol: &str,
    is_perp: bool,
    limit: usize,
) -> Result<Vec<AggTrade>, String> {
    let venue = spec.venue.word();
    let agent = warmup_agent();
    let url = trades_rest_url(&spec.urls, api_symbol, is_perp, limit);
    let mut response = agent.get(&url).call().map_err(|e| format!("{venue} aggTrades GET: {e}"))?;
    let status = response.status().as_u16();
    let body =
        response.body_mut().read_to_string().map_err(|e| format!("{venue} aggTrades read: {e}"))?;
    if (200..300).contains(&status) {
        // Parse in the lane the URL just fetched — the two array element shapes share no field
        // names, so a mismatch here silently yields an EMPTY seed rather than an error.
        Ok(match spec.urls.trades_lane(is_perp) {
            TradesLane::Raw => rest_raw_trades(label_symbol, &body),
            TradesLane::Aggregated => rest_agg_trades(label_symbol, &body),
        })
    } else {
        let head: String = body.chars().take(200).collect();
        Err(format!("{venue} aggTrades HTTP {status}: {head}"))
    }
}

/// The 429/418 backoff cadence for a backfill page (module doc's point 1). Deliberately the SAME
/// numbers both venues' [`crate::family::history::klines::KlineRateLimit`] carries (6 retries / 1s initial /
/// 60s ceiling) and deliberately a SHARED `const` rather than a per-venue [`FamilySpec`] field: this
/// is a retry *cadence* over the family's shared `Retry-After`+429/418 grammar, not a weight budget
/// (the thing klines keeps per-venue precisely because Binance's is live-verified and Aster's is a
/// guess). If a venue ever needs its own cadence, this becomes a parameter — do not diverge it by
/// copying the const.
const AGG_TRADES_BACKOFF: RetryBackoffPolicy = RetryBackoffPolicy {
    max_retries: 6,
    initial: Duration::from_secs(1),
    max: Duration::from_secs(60),
};

/// REST `GET …/aggTrades?symbol=&limit=&fromId=` — the (up to) `limit` aggTrades with id
/// `>= from_id`, ascending by id. Same agent/URL/label shape as [`fetch_agg_trades_latest`] (every
/// error string is unchanged: `"{venue} aggTrades GET: …"` / `" read: …"` / `" HTTP {status}: …"`);
/// the differences are the `fromId` query param and the retry policy below. This is the production
/// `fetch` callback for [`backfill_agg_trades_backward_reported`]'s backward-paging loop, wired up
/// in [`agg_trades_backfill_reported`]. SPOT-only on both venues (orderflow's paged
/// backward-backfill never pages perp).
///
/// **Retry policy — 429/418 and (owner ruling B-6, 2026-11-12) any 5xx; everything else fails fast.**
/// A 5xx is waited out on the same cadence and exhausts as "venue unavailable" (the shared driver's
/// words); the paragraphs below predate the ruling and still hold for every other status. The backfill bursts up to
/// `max_pages` (300) requests with no throttle between them, so a rate-limit response is the ONE
/// failure this loop provokes itself and the one worth waiting out: it is transient by definition,
/// the venue tells us how long to wait (`Retry-After`), and ignoring a Binance 429 escalates to a
/// 418 IP ban. Those two statuses ride the shared [`retry_rate_limited`] driver at
/// [`AGG_TRADES_BACKOFF`] — the exact driver + classification the sibling kline pager
/// ([`crate::family::history::klines`]'s `fetch_page_rate_limited`) uses, and NOT a second layer on top of an
/// existing one: `ureq` 3 has no request retry at all and this path had none.
///
/// Everything else propagates on the first attempt: a transport fault, any other 4xx (a `400 Invalid
/// symbol` will not become valid after six backoffs), an unparseable body, and retry
/// exhaustion. All of them reach the caller as `Err` — the point of this change is that the caller
/// can tell an error from an end of history, not that errors are papered over.
pub(crate) fn fetch_agg_trades_from_id(
    spec: &FamilySpec,
    symbol: &str,
    from_id: u64,
    limit: usize,
) -> Result<Vec<AggTrade>, String> {
    let venue = spec.venue.word();
    let label = format!("{venue} aggTrades");
    let agent = vike_transport::http::blocking_agent();
    let url = agg_trades_rest_url(&spec.urls, symbol, false, limit, Some(from_id));
    // `debug` (not `info`): one line per backfill page (up to `max_pages`) — too chatty for the
    // default console level, but still captured by vike-log's always-`trace` JSON file, which is
    // exactly what makes "did backfill actually page any `fromId` requests" externally
    // observable/greppable (the gap that made this bug hard to spot: 0 REST calls logged nowhere,
    // silently indistinguishable from "not run yet").
    tracing::debug!(target: "vike_binance::family::feed::tick::trades", venue, url = %url, "aggTrades backfill page fetch");
    retry_rate_limited(AGG_TRADES_BACKOFF, &label, || {
        // `get_raw` captures status + `Retry-After` BEFORE draining the body, which is what lets the
        // 429 arm honor the server's own wait. The shared agent sets `http_status_as_error(false)`,
        // so a 429 arrives here as a STATUS, never as a transport error.
        let raw = get_raw(&agent, &url, &label, &[])?;
        match raw.status {
            200..=299 => Ok(RetryVerdict::Done(parse_agg_trades_page(venue, symbol, &raw.body)?)),
            429 | 418 => Ok(RetryVerdict::RateLimited {
                retry_after: raw.retry_after,
                note: format!("HTTP {} (rate limited)", raw.status),
            }),
            // owner ruling B-6: a 5xx is waited out like a rate limit
            500..=599 => {
                Ok(RetryVerdict::Unavailable { retry_after: raw.retry_after, status: raw.status })
            }
            other => Err(format!("{venue} aggTrades HTTP {other}: {}", body_head(&raw.body))),
        }
    })
}

#[path = "dial_tests.rs"]
#[cfg(test)]
mod dial_tests;

#[path = "perp_lane_tests.rs"]
#[cfg(test)]
mod perp_lane_tests;
