//! Order-wire helpers: the TIF map, the trigger kind, the reply's new oid, the `/exchange` seam.

use serde_json::Value;

use vike_bridge_core::transport::VenueApiError;
use vike_model::orders::client_id::OrderSessions;
use vike_model::{OrderRequest, OrderStatusReport, OrderType, TimeInForce};

use crate::instrument::price;
use crate::refusals::RefusalHyperliquidOrder;
use crate::signing::action::{Action, OrderKind, TriggerParams};
use vike_model::VenueNetwork;

#[cfg(doc)]
use super::market_slippage_for;

/// Map a vike [`TimeInForce`] to HL's case-sensitive wire TIF — this venue's row of the ONE
/// cross-venue TIF authority ([`vike_venues::venue_time_in_force::venue_time_in_force`]), consumed. HL exposes only
/// `Gtc`/`Ioc`/`Alo` (the declared caps are `Gtc`+`Ioc`); `Alo` is post-only and is not expressible
/// via [`OrderRequest`] today, so `Fok` folds to the aggressive `Ioc` — the OPPOSITE direction of
/// polymarket's `Ioc`→`FOK` fold (same pair!); step 2 resolves that deliberately, behind demo
/// smokes — and `Gtc`/`Gtd`/`Day` fold to the resting `Gtc`.
pub(super) fn hl_time_in_force(tif: TimeInForce) -> &'static str {
    // `wire()` is Some for every hyperliquid row (Mapped/Coerced only) — the fallback is
    // unreachable, kept so the exec thread can never panic.
    vike_venues::venue_time_in_force::venue_time_in_force(crate::transport::consts::VENUE, tif)
        .wire()
        .unwrap_or("Gtc")
}

/// Build a stop/trigger order's `(limit_px, OrderKind::Trigger)` (research §6: the wire is
/// `t: { trigger: { isMarket, triggerPx, tpsl } }`; the HL docs confirm `tpsl="sl"` = stop-loss).
///
/// - `trigger_px` = [`price::clamp_price`] of the request's `trigger_price` (the activation level).
/// - `is_market = req.price.is_none()`: a stop-MARKET fires aggressively on trip — its protective
///   `limit_px` is the trigger price shifted ±`slippage` (the SAME band the emulated market uses, so
///   a triggered stop actually fills; the current mid is far from the trigger at placement time, so
///   the trigger — not the mid — is the reference). A stop-LIMIT (`price` present) rests at
///   `clamp_price(req.price)` once triggered and never chases.
///
/// `slippage` is the mount-resolved band ([`market_slippage_for`]), passed in rather than read from
/// a global precisely because it is the number that decides how much worse than the trigger a
/// protective exit may fill.
/// - `tpsl` is `"tp"` (take-profit — fires on a FAVORABLE move) when `req.order_type` is
///   [`OrderType::TakeProfit`], else `"sl"` (stop-loss — order_type `"stop"`, or any bare
///   `trigger_price`). The market/limit axis is orthogonal: a take-profit is stop-MARKET when
///   `price` is absent and stop-LIMIT when present, exactly like a stop-loss.
///
/// `Err` for a trigger without a `trigger_price`, or a trigger price that rounds below the grid.
pub(super) fn build_trigger_kind(
    req: &OrderRequest,
    sz_decimals: u32,
    is_spot: bool,
    is_buy: bool,
    slippage: f64,
) -> Result<(String, OrderKind), RefusalHyperliquidOrder> {
    let trigger = req.trigger_price.ok_or_else(|| RefusalHyperliquidOrder::StopWithoutTrigger {
        symbol: req.symbol.to_string(),
    })?;
    let trigger_px = price::clamp_price(trigger, sz_decimals, is_spot);
    if trigger_px == "0" {
        return Err(RefusalHyperliquidOrder::TriggerRoundsToZero);
    }
    let is_market = req.price.is_none();
    let limit_px = match req.price {
        // stop-LIMIT: rest at the requested limit once triggered.
        Some(price) => price::clamp_price(price, sz_decimals, is_spot),
        // stop-MARKET: no limit given — bound the market fill with an aggressive price off the
        // trigger (buy stop: trigger*(1+slip); sell stop: trigger*(1-slip)), mirroring the emulated
        // market order so the fill isn't stranded when the stop trips.
        None => {
            let slip = if is_buy { 1.0 + slippage } else { 1.0 - slippage };
            price::clamp_price(trigger * slip, sz_decimals, is_spot)
        }
    };
    // Take-profit vs stop-loss: an explicit `"take_profit"` order_type fires on a favorable move
    // (`"tp"`); everything else routed here (order_type `"stop"`, or a bare `trigger_price`) is a
    // stop-loss (`"sl"`). HL uses `tpsl` + side to decide the trigger comparison direction.
    let tpsl = if req.order_type == OrderType::TakeProfit { "tp" } else { "sl" };
    let kind = OrderKind::Trigger(TriggerParams { is_market, trigger_px, tpsl: tpsl.to_string() });
    Ok((limit_px, kind))
}

/// Pull the first `statuses[i].resting.oid` out of an `/exchange` response — the NEW oid a
/// cancel-replace `modify` produces (research §6). `None` when the response has no resting oid
/// (filled/error/malformed).
pub(super) fn parse_first_resting_oid(response: &Value) -> Option<u64> {
    response
        .get("response")?
        .get("data")?
        .get("statuses")?
        .as_array()?
        .first()?
        .get("resting")?
        .get("oid")?
        .as_u64()
}

/// What the venue answered to a native `modify` (cancel-replace) action.
#[derive(Debug, PartialEq)]
pub(super) enum ModifyReply {
    /// The replace landed. `new_oid` is the (possibly new) venue oid, `None` when the ok-envelope
    /// carried none (the resting order is then still keyed by the oid we sent).
    Applied { new_oid: Option<u64> },
    /// The venue refused: a top-level `{status:"err",response:"<str>"}` or a `statuses[0].error`, in its words.
    /// `/exchange` answers HTTP 200 for BOTH — the transport cannot tell them apart.
    Refused(String),
    /// The venue refused in no words: the refusal says which of the two shapes it was.
    RefusedNoWords(RefusalHyperliquidOrder),
}

/// Classify a `modify` reply. `place` returns `Ok` for any HTTP 2xx and the body is not inspected
/// there, so a refusal arrives as an `Ok(response)` that must be read here (the submit/cancel twins are
/// `map_order_response`/`map_cancel_response`). A `filled` status (the replacement crossed the book)
/// is an applied replace whose new oid rides on the `filled` object; the fill itself arrives through
/// the WS `userFills`/`orderUpdates` lanes. An ok-envelope with no recognizable status is treated as
/// applied (the venue said `ok`), exactly as before this classifier existed.
pub(super) fn parse_modify_reply(response: &Value) -> ModifyReply {
    if response.get("status").and_then(|s| s.as_str()) == Some("err") {
        return match response.get("response").and_then(|r| r.as_str()) {
            Some(words) => ModifyReply::Refused(words.to_string()),
            None => ModifyReply::RefusedNoWords(RefusalHyperliquidOrder::ModifyRequestFailed),
        };
    }
    let first = response
        .get("response")
        .and_then(|r| r.get("data"))
        .and_then(|d| d.get("statuses"))
        .and_then(|s| s.as_array())
        .and_then(|s| s.first());
    if let Some(err) = first.and_then(|st| st.get("error")) {
        return match err.as_str() {
            Some(words) => ModifyReply::Refused(words.to_string()),
            None => ModifyReply::RefusedNoWords(RefusalHyperliquidOrder::ModifyRejectedNoWords),
        };
    }
    let new_oid = parse_first_resting_oid(response).or_else(|| {
        first.and_then(|st| st.get("filled")).and_then(|f| f.get("oid")).and_then(|o| o.as_u64())
    });
    ModifyReply::Applied { new_oid }
}

/// Seam over the signed `/exchange` POST + the `allMids` read, so the command handling below is
/// unit-testable with a fake (no network, no real orders) — the twin of the Bybit/OKX `VenueRest`
/// mock seam. `place` owns nonce assignment + signing; `mid` backs the emulated-market price.
pub(crate) trait HyperliquidExchange {
    /// Sign + POST one `/exchange` action (assigning the next monotonic nonce). Returns the raw
    /// `{status,response}` body, or a transport error the caller classifies (`must_requery` vs dead).
    fn place(&self, action: &Action) -> Result<Value, VenueApiError>;
    /// Current mid for a venue `coin` (from `allMids`) — the reference for the emulated-market px.
    fn mid(&self, coin: &str) -> Option<f64>;
    /// What `cloid`'s order is NOW (`info` `orderStatus` by cloid): `Err` the request failed (says
    /// nothing about the order). Default [`OrderStatusAnswer::NotOpen`]: only the live exchange asks
    /// the venue.
    fn resting_oid(&self, _cloid: &str) -> Result<OrderStatusAnswer, ()> {
        Ok(OrderStatusAnswer::NotOpen)
    }
    /// The account's resting orders NOW (`info` `frontendOpenOrders`, the read that produced a held
    /// reconcile row), `coin` on each row's `symbol`, each row's `cloid` parsed into `sessions` as the venue sent
    /// it: `Err` the read failed (says nothing about any order). Default empty: only the live exchange asks the venue.
    fn resting_orders(&self, _sessions: &OrderSessions) -> Result<Vec<OrderStatusReport>, ()> {
        Ok(Vec::new())
    }
    /// One keyless `POST /info` read through the exchange's own weight-gated transport: the universe
    /// (`meta`, `spotMeta`) and the account's margin state (`activeAssetData`, `clearinghouseState`).
    /// Default: the read FAILS, which every caller treats as "the venue did not say" — only the live
    /// exchange asks the venue, and a test scripts the answers.
    fn info(&self, _body: &Value) -> Result<Value, VenueApiError> {
        Err(VenueApiError {
            code: 0,
            msg: "info reads are not wired on this exchange".to_string(),
            http_status: None,
        })
    }
    /// The network this exchange signs on: whose universe an order is judged against, named in the
    /// refusal of a coin that universe lacks.
    fn network(&self) -> VenueNetwork;
    /// The MASTER address the account's `/info` reads are scoped to (an agent key's own address sees
    /// nothing).
    fn master(&self) -> &str;
}

/// True for the venue's own `cloid` spelling: `0x` and 32 hex digits (the first 16 bytes of the
/// keccak digest of OUR order client id, [`crate::execution::event_mapper::cloid_from_order_client_id`]). An order client id this
/// workspace mints is `^[A-Za-z0-9]{1,32}$` (`vike_model::is_valid_crypto_order_client_id`), so a 34-character
/// `0x` id is the venue's printing of an order, never an id of ours.
pub(super) fn is_wire_cloid(id: &str) -> bool {
    id.strip_prefix("0x")
        .is_some_and(|hex| hex.len() == 32 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// What an `info` `orderStatus` by cloid says about the order ([`HyperliquidExchange::resting_oid`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OrderStatusAnswer {
    /// Open under this oid.
    Open(u64),
    /// The venue says `unknownOid`: it has no such order. The one "not open" answer that is
    /// DEFINITIVE (a one-shot requery may be spent on it).
    UnknownOid,
    /// Anything else that is not an open order (filled/canceled/replaced/rejected, or a reply that
    /// is none of these): the status can lag or flip under a replace, so it settles nothing.
    NotOpen,
}

/// The `info` `orderStatus` request for `cloid`, scoped to the MASTER address. It takes the cloid (`0x`
/// hex) in its `oid` field. The modify's requery and the active confirm (`super::confirm`) both send it.
pub(super) fn order_status_body(master: &str, cloid: &str) -> Value {
    serde_json::json!({ "type": "orderStatus", "user": master, "oid": cloid })
}

/// The [`OrderStatusAnswer`] in an `info` `orderStatus` reply
/// (`{status:"order", order:{order:{oid,..}, status:"open", ..}}` or `{status:"unknownOid"}`).
pub(super) fn parse_order_status(response: &Value) -> OrderStatusAnswer {
    let status = response.get("status").and_then(Value::as_str);
    if status == Some("unknownOid") {
        return OrderStatusAnswer::UnknownOid;
    }
    let open_oid = (status == Some("order"))
        .then(|| response.get("order"))
        .flatten()
        .filter(|wrap| wrap.get("status").and_then(Value::as_str) == Some("open"))
        .and_then(|wrap| wrap.get("order")?.get("oid")?.as_u64());
    open_oid.map_or(OrderStatusAnswer::NotOpen, OrderStatusAnswer::Open)
}
