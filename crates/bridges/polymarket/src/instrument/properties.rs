//! Polymarket market catalog — a CLOB `/markets` cursor-walk resolving each market's outcome
//! `token_id`s, tick size, and the **NegRisk** flag (which selects the order-signing domain). Reads
//! are unauthenticated (the public [`RestTransport`] seam).
//!
//! **Direct point lookups (CLOB hygiene).** The official clients expose two per-token
//! endpoints the catalog walk does not need to substitute for: `GET /tick-size?token_id=…`
//! ([`fetch_tick_size_direct`]) and `GET /neg-risk?token_id=…` ([`fetch_token_neg_risk`]). Those are
//! ONE request instead of up to `TICK_SIZE_LOOKUP_MAX_PAGES` paged `/markets` requests, so
//! [`fetch_token_tick_size`] now asks the direct endpoint FIRST and keeps the page walk
//! ([`fetch_token_tick_size_paged`]) as its documented fallback on ANY failure — a REST error, an
//! unparseable body, or a deployment that does not serve the point endpoint all fall through to
//! the pre-existing walk, so the resolved VALUE can never regress for a token the walk could
//! already resolve; only the request shape shortens. A token neither resolves has NO tick: there is no
//! default grid (owner, 2026-11-13), and its order and its book are refused until a lookup succeeds.
//!
//! OWED before this rides on the LIVE market-feed subscribe path: a keyless verification of
//! `/tick-size` + `/neg-risk` through the arbdub (Dublin) host, since Polymarket is US-geo-blocked
//! from the dev box and the point endpoints have not been probed from a permitted region.
//!
//! **Wire-format oracle.** `py-clob-client` was ARCHIVED by Polymarket on 2026-05-25 and is
//! declared NON-FUNCTIONAL — the current official clients are `rs-clob-client-v2` (Rust) and
//! `clob-client-v2` (TypeScript). They are read as an ORACLE only: `rs-clob-client-v2` is
//! reqwest/tokio-based and adding it as a dependency would trip `deny.toml`'s HTTP-stack bans, so
//! it is never a dep of this crate.

use vike_bridge_core::catalog_read::{CatalogPage, CatalogPageWalk, CatalogPageWalkEnd};
use vike_bridge_core::transport::{RestTransport, VenueApiError};
use vike_model::PolymarketTokenId;

use super::rewards::RewardsConfig;

/// One outcome token of a market.
#[derive(Debug, Clone, PartialEq)]
pub struct PolymarketToken {
    /// The row's `token_id`, read at this door: a token whose id is no [`PolymarketTokenId`] word is left out.
    pub token_id: PolymarketTokenId,
    pub outcome: String,
}

/// A CLOB market (binary or multi-outcome).
#[derive(Debug, Clone, PartialEq)]
pub struct PolymarketMarket {
    pub condition_id: String,
    pub tokens: Vec<PolymarketToken>,
    /// multi-outcome market → orders sign against the NegRisk exchange domain/contract.
    pub neg_risk: bool,
    /// The row's `minimum_tick_size`; `0.0` when the row states none (never a guessed grid).
    pub tick_size: f64,
    /// The market's liquidity-rewards config, parsed from the CLOB `rewards` object
    /// (`rates`/`min_size`/`max_spread`; see [`crate::instrument::rewards::RewardsConfig`]). ADDITIVE:
    /// [`RewardsConfig::default`] (all-zero, inert) on a non-rewarded market or a `/markets`
    /// response with no `rewards` key. This shape carries the daily rate; the compact `moas`
    /// (min order age) comes only from `/clob-markets/{condition_id}` — see [`crate::instrument::rewards`].
    pub rewards: RewardsConfig,
}

/// Parse a `/markets` response `data` array into markets.
pub fn parse_markets(v: &serde_json::Value) -> Vec<PolymarketMarket> {
    let Some(arr) = v.get("data").and_then(|d| d.as_array()) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|m| {
            let condition_id = m.get("condition_id")?.as_str()?.to_string();
            let tokens = m
                .get("tokens")
                .and_then(|t| t.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|tk| {
                            Some(PolymarketToken {
                                token_id: PolymarketTokenId::from_word(
                                    tk.get("token_id")?.as_str()?,
                                )
                                .ok()?,
                                outcome: tk
                                    .get("outcome")
                                    .and_then(|o| o.as_str())
                                    .unwrap_or_default()
                                    .to_string(),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            let neg_risk = m.get("neg_risk").and_then(serde_json::Value::as_bool).unwrap_or(false);
            let tick_size = m
                .get("minimum_tick_size")
                .or_else(|| m.get("tick_size"))
                .and_then(vike_bridge_core::json::json_number)
                .unwrap_or(0.0);
            let rewards =
                m.get("rewards").map(RewardsConfig::from_clob_rewards).unwrap_or_default();
            Some(PolymarketMarket { condition_id, tokens, neg_risk, tick_size, rewards })
        })
        .collect()
}

/// The pagination cursor to fetch the next page, or `None` at the end (`""`/`"LTE="`).
pub fn next_cursor(v: &serde_json::Value) -> Option<String> {
    v.get("next_cursor")
        .and_then(|c| c.as_str())
        .filter(|c| !c.is_empty() && *c != "LTE=")
        .map(str::to_string)
}

/// Fetch one `/markets` page (empty `cursor` = first page) from the CLOB at `clob` (every `clob` in
/// this module is the venue's CLOB row, `crate::config`'s `clob_base`). Returns the raw response so
/// the caller can both [`parse_markets`] and read [`next_cursor`].
pub fn fetch_markets_page(
    t: &dyn RestTransport,
    clob: &str,
    cursor: &str,
) -> Result<serde_json::Value, VenueApiError> {
    let params =
        if cursor.is_empty() { Vec::new() } else { vec![("next_cursor", cursor.to_string())] };
    t.public(clob, "/markets", &params)
}

/// Walk every `/markets` page into one catalog (bounded by `max_pages`), on the shared
/// `CatalogPageWalk`: strict (any page failing is the error); a repeated cursor and the ceiling (the
/// caller's page count) each end it with the markets read and a warn line.
pub fn fetch_all_markets(
    t: &dyn RestTransport,
    clob: &str,
    max_pages: usize,
) -> Result<Vec<PolymarketMarket>, VenueApiError> {
    let walk = CatalogPageWalk { max_pages, strict: true };
    let (out, end) = walk.walk(String::new(), |cursor| {
        let page = fetch_markets_page(t, clob, cursor)?;
        Ok(CatalogPage { rows: parse_markets(&page), next: next_cursor(&page) })
    })?;
    match end {
        CatalogPageWalkEnd::Repeated { page } => tracing::warn!(
            "polymarket /markets repeated its page cursor at page {page}; stopping with {} markets",
            out.len()
        ),
        CatalogPageWalkEnd::Ceiling => tracing::warn!(
            "polymarket /markets still offered a page after {max_pages}; stopping with {} markets",
            out.len()
        ),
        CatalogPageWalkEnd::Listed | CatalogPageWalkEnd::Failed { .. } => {}
    }
    Ok(out)
}

/// Bounded `/markets` cursor-walk pages a single `fetch_token_tick_size` lookup will scan before
/// giving up — the CLOB API has no per-token market-by-token endpoint (only
/// `/book?token_id=`/`/midpoint?token_id=`, neither of which carries `minimum_tick_size`), so this
/// mirrors [`fetch_all_markets`]'s walk with an early exit on the first page containing the token.
const TICK_SIZE_LOOKUP_MAX_PAGES: usize = 50;

/// The official clients' per-token tick-size endpoint (`GET /tick-size?token_id=…`),
/// answering `{"minimum_tick_size": 0.01}`.
const TICK_SIZE_PATH: &str = "/tick-size";
/// The official clients' per-token neg-risk endpoint (`GET /neg-risk?token_id=…`),
/// answering `{"neg_risk": true}`.
const NEG_RISK_PATH: &str = "/neg-risk";

/// Read a tick size out of a `/tick-size` (or any tick-carrying) response body: `minimum_tick_size`
/// first, then the plain `tick_size` alias — string OR number wire form (`json_number`), the same
/// tolerance [`parse_markets`] applies. `None` for an absent/unparseable field or a non-finite /
/// non-positive value (a zero tick would silently disable rounding downstream).
pub fn parse_tick_size(v: &serde_json::Value) -> Option<f64> {
    v.get("minimum_tick_size")
        .or_else(|| v.get("tick_size"))
        .and_then(vike_bridge_core::json::json_number)
        .filter(|t| t.is_finite() && *t > 0.0)
}

/// Read the NegRisk flag out of a `/neg-risk` response body. Accepts the JSON `true`/`false` form
/// and (defensively) the stringified `"true"`/`"false"` one; `None` when the field is absent or
/// carries anything else — a caller must NOT read that as `false` (the signing domain would be
/// wrong), which is why this is `Option<bool>` rather than a defaulting read.
pub fn parse_neg_risk(v: &serde_json::Value) -> Option<bool> {
    parse_bool_field(v, "neg_risk")
}

/// Read the flag `key` of a venue body: the JSON `true`/`false` form and (defensively) the
/// stringified `"true"`/`"false"` one; `None` when absent or anything else. [`parse_neg_risk`] and
/// `crate::instrument::taker_hold`'s `parse_itode` read their flags here.
pub(crate) fn parse_bool_field(v: &serde_json::Value, key: &str) -> Option<bool> {
    match v.get(key)? {
        serde_json::Value::Bool(b) => Some(*b),
        serde_json::Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

/// ONE direct `GET /tick-size?token_id=…` (the official clients' point lookup). `None` on a REST
/// failure, an unparseable body, or a deployment that does not serve the endpoint — the caller then
/// falls back to the `/markets` page walk ([`fetch_token_tick_size_paged`]).
pub fn fetch_tick_size_direct<T: RestTransport>(
    t: &T,
    clob: &str,
    token_id: PolymarketTokenId,
) -> Option<f64> {
    match t.public(clob, TICK_SIZE_PATH, &[("token_id", token_id.word())]) {
        Ok(v) => parse_tick_size(&v),
        Err(e) => {
            tracing::debug!(
                %token_id,
                error = %e,
                "fetch_tick_size_direct: /tick-size unavailable, falling back to the /markets walk"
            );
            None
        }
    }
}

/// ONE direct `GET /neg-risk?token_id=…` (the official clients' point lookup) — the per-token read,
/// where a fetched catalog's [`PolymarketMarket::neg_risk`] needs the whole walk. `None` on a REST failure
/// or an unparseable/absent flag; a caller that cannot resolve it must NOT assume `false` (that picks
/// the wrong EIP-712 signing domain — see [`PolymarketMarket::neg_risk`]).
pub fn fetch_token_neg_risk<T: RestTransport>(
    t: &T,
    clob: &str,
    token_id: PolymarketTokenId,
) -> Option<bool> {
    match t.public(clob, NEG_RISK_PATH, &[("token_id", token_id.word())]) {
        Ok(v) => parse_neg_risk(&v),
        Err(e) => {
            tracing::debug!(%token_id, error = %e, "fetch_token_neg_risk: /neg-risk request failed");
            None
        }
    }
}

/// The FALLBACK tick-size resolution (unchanged behavior, extracted): walk `/markets` pages until a
/// market carrying `token_id` is found (early exit — does NOT walk the whole catalog once matched).
/// `None` on a REST failure, a page-budget exhaustion, the token simply not existing in the
/// catalog, or its market's row stating no tick; [`fetch_token_tick_size`] answers `None` then too.
pub fn fetch_token_tick_size_paged<T: RestTransport>(
    t: &T,
    clob: &str,
    token_id: PolymarketTokenId,
) -> Option<f64> {
    fetch_token_tick_size_paged_while(t, clob, token_id, &|| true)
}

/// [`fetch_token_tick_size_paged`] with a CONTINUE PREDICATE consulted before every page request.
///
/// **Why a bound on the agent is not enough.** The walk is up to [`TICK_SIZE_LOOKUP_MAX_PAGES`]
/// sequential requests, so a per-request ceiling multiplies by fifty; a caller on a thread with a
/// stop budget needs the LOOP to end, not just each request. `keep_going` is that caller's stop
/// flag, checked in front of each request, so the longest a raised flag can be ignored here is the
/// ONE request already in flight — the same "one blocking window, then a stop check" discipline
/// `crates/vike-datahub/src/recorder.rs`'s `FEED_STOP_BUDGET_SECS` is derived from.
///
/// A `false` predicate answers `None`, indistinguishable from "not found" on purpose: the caller
/// that raised the flag is tearing down, and inventing a tick size would be worse than having none.
pub(crate) fn fetch_token_tick_size_paged_while<T: RestTransport>(
    t: &T,
    clob: &str,
    token_id: PolymarketTokenId,
    keep_going: &dyn Fn() -> bool,
) -> Option<f64> {
    let mut cursor = String::new();
    for _ in 0..TICK_SIZE_LOOKUP_MAX_PAGES {
        if !keep_going() {
            tracing::debug!(
                %token_id,
                "fetch_token_tick_size: stop raised — abandoning the /markets walk"
            );
            return None;
        }
        let page = match fetch_markets_page(t, clob, &cursor) {
            Ok(p) => p,
            Err(e) => {
                tracing::warn!(
                    %token_id,
                    error = %e,
                    "fetch_token_tick_size: /markets request failed"
                );
                return None;
            }
        };
        if let Some(m) = parse_markets(&page)
            .into_iter()
            .find(|m| m.tokens.iter().any(|tk| tk.token_id == token_id))
        {
            // The token's market is found: its tick, or none when its row states none.
            return (m.tick_size.is_finite() && m.tick_size > 0.0).then_some(m.tick_size);
        }
        match next_cursor(&page) {
            Some(c) => cursor = c,
            None => break,
        }
    }
    None
}

/// Resolve one outcome `token_id`'s tick size: the DIRECT `/tick-size` point lookup first, the
/// `/markets` page walk as the documented fallback, and `None` with a `tracing::warn!` when neither
/// resolves it: never a guessed default (owner, 2026-11-13). Callers that resolve many tokens should
/// cache the result themselves — this is a plain lookup, not a cache (the caching, re-fetch-on-reject
/// shape is [`crate::instrument::tick_regime::TickRegime`]).
pub fn fetch_token_tick_size<T: RestTransport>(
    t: &T,
    clob: &str,
    token_id: PolymarketTokenId,
) -> Option<f64> {
    fetch_token_tick_size_while(t, clob, token_id, &|| true)
}

/// [`fetch_token_tick_size`] with a CONTINUE PREDICATE consulted before EVERY request it makes —
/// the point lookup and each page of the fallback walk.
///
/// This is what the market feed's tick read calls (`crates/bridges/polymarket/src/feed/mod.rs`'s
/// `PolymarketBus`, its `book_grid`, at a book lane's subscribe): its predicate is the read's own bound,
/// so a read past it ends rather than pays for up to `1 + TICK_SIZE_LOOKUP_MAX_PAGES` more round trips.
///
/// An interrupted resolution answers `None` — the same answer an unresolvable token gets, and a
/// `debug!` rather than the `warn!` below, because "we stopped asking" is not the same finding as "the
/// venue does not know this token".
pub(crate) fn fetch_token_tick_size_while<T: RestTransport>(
    t: &T,
    clob: &str,
    token_id: PolymarketTokenId,
    keep_going: &dyn Fn() -> bool,
) -> Option<f64> {
    if !keep_going() {
        tracing::debug!(%token_id, "fetch_token_tick_size: stop raised before the lookup");
        return None;
    }
    if let Some(tick) = fetch_tick_size_direct(t, clob, token_id) {
        return Some(tick);
    }
    if let Some(tick) = fetch_token_tick_size_paged_while(t, clob, token_id, keep_going) {
        return Some(tick);
    }
    if keep_going() {
        tracing::warn!(
            %token_id,
            "fetch_token_tick_size: neither /tick-size nor the /markets catalog walk resolved this token; \
             it has no tick until a lookup succeeds (never a guessed one)"
        );
    } // else: already disclosed at `debug!` by the walk
    None
}

#[path = "properties_tests.rs"]
#[cfg(test)]
mod properties_tests;
