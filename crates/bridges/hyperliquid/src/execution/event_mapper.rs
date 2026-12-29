//! Hyperliquid exec JSON -> the canonical [`vike_model::events::Event`]. Pure, fixture-tested.
//!
//! Ports the wire semantics in `docs/research/2026-07-16-hyperliquid-adapters/README.md` sec 6
//! (order lifecycle) + sec 10 (the 29-value order-status enumeration). No I/O, no `unsafe`; every
//! function is a pure map over borrowed `serde_json` (deps: `serde_json`, `tiny-keccak`, `hex`,
//! `vike-model` — plus `tracing` for the one diagnostic below, which is a `warn!` on a MALFORMED
//! frame, i.e. per-fault and never per-message).
//!
//! ## A fill with no venue id is REFUSED, not folded
//!
//! Both fold lanes below dedup on [`vike_model::events::TradeId`], so a fill that carries no venue
//! id cannot be deduplicated at all — it re-books position and realized PnL on every reconnect
//! replay. Every `trade_id` here therefore goes through the fallible `TradeId::new`, and an
//! id-less fill yields NO event (`None` / a skipped row) with a `warn!` naming the missing field.
//! HL's schema makes both ids (`userFills.tid`, `orderUpdates.oid`) mandatory, so these paths are
//! expected to stay at zero; they exist because a malformed frame must cost a dropped fill, never a
//! double-booked one. Nothing here synthesizes a replacement id: the only other per-fill fields
//! (size / price / timestamp) REPEAT verbatim on a replay, so a synthetic id built from them would
//! collide across distinct fills while still failing to collapse the replay.
//!
//! ## Three sources, mapped onto the engine's TWO fold lanes
//!
//! The [`vike_execution`] engine folds venue events on two independent lanes, each with its own reconnect
//! dedup set: a bare [`Event::Fill`] drives `Account` (positions + PnL, keyed on `trade_id`), while
//! the `Order*` lifecycle events drive the `OrderRecord` FSM (the `OrderFilled`/`OrderPartiallyFilled`
//! wraps carry a fill for `filled_qty`/`avg_fill_px` ONLY, keyed on a SEPARATE set). Hyperliquid's
//! surfaces line up cleanly onto those lanes:
//!
//! - `/exchange` order response (synchronous submit ack, positional per submitted order) ->
//!   FSM lane. `resting` -> `OrderAccepted` (captures the venue `oid`); `filled` -> `OrderFilled` /
//!   `OrderPartiallyFilled`; `error` -> `OrderRejected`; `waitingForTrigger`/`waitingForFill` ->
//!   `OrderAccepted` (resting).
//! - WS `orderUpdates` -> FSM lane. Status mapped by SUFFIX over the 29-value enum; an unknown
//!   status is a soft no-op ([`None`]), NEVER a panic (HL grows the enum over time).
//! - WS `userFills` -> the Account lane: bare [`FillEvent`]s (the authoritative economics: real
//!   exec price, `fee`, `tid`). The `isSnapshot` flag is surfaced so the pump can drop the initial
//!   replay it has already processed.
//!
//! Account is folded ONLY from `userFills` (real `tid` keys `seen_trade_ids`); the FSM `filled`
//! wraps key their own set, so the two lanes never double-count each other. The mappers here name
//! a wrap by its `oid` (the answer's and the `orderUpdates` row's alike); the terminal one goes out
//! under the `tid` of the `userFills` row that covers it, held for it in the registry
//! (`OrderClientIdVenueRegistry::hold_wrap`), so the engine tells the order's end at its last fill. The FSM
//! wrap fills built from the response / `orderUpdates` (which carry no exec commission) are lifecycle
//! markers whose price is the request/limit price; the money-true fill always arrives via
//! `userFills`.
//!
//! ## coin / cloid carry-through
//!
//! Symbols are NOT resolved here: the venue `coin` string is carried verbatim into
//! `FillEvent.symbol`, and the caller (user_data/exec) remaps coin -> unified symbol via
//! [`crate::instrument::symbology`]. A WS row names its order by the venue `cloid` (`0x...`, else the
//! `oid`); every event carries its order's KEY (plan D's N5″-5), so the row's id is turned into one
//! HERE, once, by the caller's `name` (the pump's names the cloid back to its framework order client id
//! through the registry exec filled at submit, having derived the cloid via [`cloid_from_order_client_id`]);
//! the `&OrderSessions` doors read the venue's id as it stands. The `/exchange` response is positional and
//! the caller already knows each slot's key, so it is passed in via [`SubmittedOrder`].

use serde_json::Value;
use tiny_keccak::{Hasher, Keccak};
use vike_bridge_core::json::{get_commission_f64, get_f64, get_str_boolless, get_str_borrowed};
use vike_bridge_core::order_status::OrderStatusTable;
use vike_bridge_core::refusals::RefusalBridgeCoreOrder;
use vike_execution::execution_engine::LOCAL_VIEW_QUANTITY_TOLERANCE;
use vike_model::OrderStatus;
use vike_model::events::{
    Event, FillEvent, LiquiditySide, OrderAccepted, OrderCanceled, OrderFilled,
    OrderPartiallyFilled, OrderRejected, OrderTriggered, PositionSide, TradeId,
};
use vike_model::orders::client_id::OrderIdKey;
use vike_order_sessions::OrderSessions;

use crate::refusals::RefusalHyperliquidOrder;

// --- loose venue-JSON coercion (HL puts px/sz/commission on the wire as decimal STRINGS, ids/times as
// numbers) -------------------------------------------------------------------------------------

/// Integer-ish field -> i64 (0 if absent). Accepts a number or a numeric string.
fn int(v: &Value, key: &str) -> i64 {
    match v.get(key) {
        Some(Value::Number(n)) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)).unwrap_or(0),
        Some(Value::String(s)) => {
            s.parse::<i64>().ok().or_else(|| s.parse::<f64>().ok().map(|f| f as i64)).unwrap_or(0)
        }
        _ => 0,
    }
}

/// HL side field: `"A"` (ask) = sell = -1; `"B"` (bid) and anything else = buy = +1. The one read of
/// the stream and the reconcile rows.
pub(crate) fn side_sign(v: &Value) -> i32 {
    match v.get("side").and_then(|s| s.as_str()) {
        Some("A") => -1,
        _ => 1,
    }
}

/// A venue `oid` as a number, from the text a row's `oid` reads as (`get_str_boolless`: a number or its text), the
/// text every wrap's trade id is minted from: the one reader the hold of an order's end keys a row and an end by
/// (`OrderClientIdVenueRegistry::hold_wrap`).
pub(crate) fn venue_oid(text: &str) -> Option<u64> {
    text.parse().ok()
}

/// The venue's name for a WS row's order, the text the caller's `name` keys: the `cloid` (`0x...`, what exec set
/// deterministically at submit -> the caller names it back to its order client id) when present, else the `oid`
/// as a string so the name is never empty (an oid-named event the engine drops as an unknown order client id).
fn venue_order_name(order: &Value) -> std::borrow::Cow<'_, str> {
    let cloid = get_str_borrowed(order, "cloid");
    if cloid.is_empty() { get_str_boolless(order, "oid").into() } else { cloid.into() }
}

// --- 1. `/exchange` order response (synchronous submit ack) ------------------------------------

/// Per-submitted-order context the caller carries positionally: the `/exchange` response echoes
/// none of it back, so slot `i`'s identity/side/size come from the order we sent.
#[derive(Debug, Clone)]
pub struct SubmittedOrder {
    /// The order's key (goes straight onto the resulting events).
    pub order_client_id: OrderIdKey,
    /// The venue `coin` for this order -> carried into the fill's `symbol` (caller remaps).
    pub coin: String,
    /// +1 buy / -1 sell, from the submitted order.
    pub side: i32,
    /// The requested size -> classifies an immediate `filled` as full vs partial.
    pub req_sz: f64,
    /// Submit-time ts (ms) stamped onto the resulting events.
    pub ts: i64,
}

/// Locate the positional `statuses` array across the documented response envelopes:
/// `{status:"ok", response:{data:{statuses:[..]}}}`, or a bare `{data:{statuses:[..]}}`, or
/// `{statuses:[..]}`.
fn find_statuses(response: &Value) -> Option<&Vec<Value>> {
    response
        .get("response")
        .and_then(|r| r.get("data"))
        .and_then(|d| d.get("statuses"))
        .and_then(|s| s.as_array())
        .or_else(|| response.get("data").and_then(|d| d.get("statuses")).and_then(|s| s.as_array()))
        .or_else(|| response.get("statuses").and_then(|s| s.as_array()))
}

/// Map one `/exchange` `statuses[i]` -> an FSM lifecycle event, using the positional
/// [`SubmittedOrder`] for the identity/side/size the response omits. [`None`] only for an
/// unrecognized status shape (never panics).
pub fn map_order_status(
    status: &Value,
    venue: vike_model::Venue,
    order: &SubmittedOrder,
) -> Option<Event> {
    // String statuses: a trigger/limit order accepted and resting (waiting to trigger / fill).
    if let Some(s) = status.as_str() {
        return match s {
            "waitingForTrigger" | "waitingForFill" => Some(Event::OrderAccepted(OrderAccepted {
                order_client_id: order.order_client_id,
                venue_order_id: None,
                timestamp: order.ts,
            })),
            _ => None, // unrecognized string status -> soft no-op
        };
    }
    // Object statuses.
    if let Some(resting) = status.get("resting") {
        let oid = get_str_boolless(resting, "oid");
        return Some(Event::OrderAccepted(OrderAccepted {
            order_client_id: order.order_client_id,
            venue_order_id: (!oid.is_empty()).then(|| oid.into()),
            timestamp: order.ts,
        }));
    }
    if let Some(filled) = status.get("filled") {
        let total_sz = get_f64(filled, "totalSz");
        // The wrap is named by the venue `oid`, as the `orderUpdates` `filled` wrap is: the hold
        // keys both by it and sends them under the `tid` of the row that covers them, the id the
        // engine dedups them on (module doc). Without one the wrap can be neither held nor
        // deduped, so a reconnect-replayed `filled` would re-add `totalSz` to `filled_qty` and move
        // `avg_fill_px` again. Refuse the whole status — this function's documented `None` is
        // exactly "unrecognized status shape", and a `filled` with no order id is one.
        let trade_id = match TradeId::new(get_str_boolless(filled, "oid")) {
            Ok(t) => t,
            Err(_) => {
                tracing::warn!(
                    venue = venue.word(),
                    order_client_id = ?order.order_client_id,
                    "/exchange `filled` status carries no `oid` — dropping the fill wrap; an \
                     un-dedupable wrap would re-add filled_qty on every replay"
                );
                return None;
            }
        };
        let fill = FillEvent {
            trade_id,
            order_client_id: order.order_client_id,
            venue,
            symbol: order.coin.as_str().into(),
            side: order.side,
            last_qty: total_sz,
            last_price: get_f64(filled, "avgPx"),
            commission: 0.0, // commission not in the /exchange response (userFills carries it)
            commission_asset: None,
            liquidity_side: LiquiditySide::Unknown,
            timestamp: order.ts,
            mark_price: None,
            position_side: PositionSide::Both,
        };
        // Full (or unknown requested size) -> terminal Filled; else a resting PartiallyFilled. HL sizes are
        // exact decimals: the one quantity slack guards a last-ulp wire re-encode of `totalSz` against it.
        let full = order.req_sz <= 0.0 || total_sz + LOCAL_VIEW_QUANTITY_TOLERANCE >= order.req_sz;
        return Some(if full {
            Event::OrderFilled(OrderFilled {
                order_client_id: order.order_client_id,
                fill,
                timestamp: order.ts,
            })
        } else {
            Event::OrderPartiallyFilled(OrderPartiallyFilled {
                order_client_id: order.order_client_id,
                fill,
                timestamp: order.ts,
            })
        });
    }
    if let Some(err) = status.get("error") {
        let words = err.as_str();
        let why: Box<dyn vike_errors::ErrorEnum> = match words {
            Some(words) => Box::new(RefusalBridgeCoreOrder::Said { words: words.to_string() }),
            None => Box::new(RefusalHyperliquidOrder::OrderRejectedNoWords),
        };
        return Some(Event::OrderRejected(OrderRejected {
            cause: words.and_then(post_only_cause),
            order_client_id: order.order_client_id,
            timestamp: order.ts,
            error: vike_errors::ErrorEnum::checked_error(&why).map(vike_errors::NestedError::new),
        }));
    }
    None // unrecognized object shape -> soft no-op
}

/// What the venue says when an `Alo` (post-only) order would have taken liquidity: its ONLY statement
/// of the cause (the status carries no code), a fixed sentence that begins like this and ends with the
/// book it met ("..., bbo was 100.0@100.5") — MEASURED on the testnet by
/// `tests/hyperliquid_smokes/hyperliquid_post_only_smoke.rs`. It is read here and nowhere else, and only to set the typed
/// cause; the words stay the order's `error` (`Said`).
const POST_ONLY_CROSS_SENTENCE: &str = "Post only order would have immediately matched";

/// The typed cause of a rejection whose venue words are `words`, or `None`.
fn post_only_cause(words: &str) -> Option<vike_model::events::RejectCause> {
    words
        .starts_with(POST_ONLY_CROSS_SENTENCE)
        .then_some(vike_model::events::RejectCause::PostOnlyWouldCross)
}

/// Map a full `/exchange` order response -> FSM lifecycle events, positionally zipped with the
/// orders we submitted. A top-level `{status:"err", response:"<str>"}` batch failure rejects EVERY
/// submitted order with the shared reason (no order silently vanishes). So does ONE `error` status for a
/// batch of several (HL-2): the venue's error-responses page says a pre-validation error is returned once
/// for the whole payload, and "the response could be duplicated `n` times ... as the whole batch was
/// rejected for this same reason" (whether it rides `{status:"err"}` or a one-entry `statuses` is not
/// stated, so both refuse every order). An unrecognized ok-envelope (no `statuses`) yields no events —
/// the exec-side watchdog owns that fault.
pub fn map_order_response(
    response: &Value,
    venue: vike_model::Venue,
    orders: &[SubmittedOrder],
) -> Vec<Event> {
    if response.get("status").and_then(|s| s.as_str()) == Some("err") {
        let why: Box<dyn vike_errors::ErrorEnum> =
            match response.get("response").and_then(|r| r.as_str()) {
                Some(words) => Box::new(RefusalBridgeCoreOrder::Said { words: words.to_string() }),
                None => Box::new(RefusalHyperliquidOrder::OrderRequestFailed),
            };
        let error = vike_errors::ErrorEnum::checked_error(&why);
        return orders
            .iter()
            .map(|o| {
                Event::OrderRejected(OrderRejected {
                    cause: None,
                    order_client_id: o.order_client_id,
                    timestamp: o.ts,
                    error: error.map(vike_errors::NestedError::new),
                })
            })
            .collect();
    }
    match find_statuses(response).map(Vec::as_slice) {
        Some([only]) if orders.len() > 1 && only.get("error").is_some() => {
            orders.iter().filter_map(|o| map_order_status(only, venue, o)).collect()
        }
        Some(statuses) => statuses
            .iter()
            .zip(orders)
            .filter_map(|(st, o)| map_order_status(st, venue, o))
            .collect(),
        None => Vec::new(),
    }
}

// --- 2. WS `orderUpdates` (FSM lifecycle lane) -------------------------------------------------

/// Status -> canceled, by the `*Canceled` suffix (base `"canceled"` + every prefixed variant:
/// margin/selfTrade/reduceOnly/siblingFilled/delisted/liquidated/...Canceled) PLUS the one cancel
/// status HL spells without the `-ed`: `"scheduledCancel"` (the dead-man's-switch trip).
pub(crate) fn is_cancel(status: &str) -> bool {
    status == "canceled" || status.ends_with("Canceled") || status == "scheduledCancel"
}

/// The cause a cancel status ([`is_cancel`]) states (SPEC_NO_TEXT §1.1, K1b): the venue's documented order-status words
/// (`canceled` is "canceled by user"); a status this build does not map (`vaultWithdrawalCanceled`,
/// `openInterestCapCanceled`, one the venue adds) is `VenueUnknown`, said at WARN with the order
/// (`vike_bridge_core::event_map::unmapped_cancel_cause`), its words said at WARN only.
pub(crate) fn cancel_status_cause(
    status: &str,
    order_client_id: OrderIdKey,
) -> vike_model::events::CancelCause {
    use vike_model::events::CancelCause;
    match status {
        "canceled" => CancelCause::User,
        "marginCanceled" | "liquidatedCanceled" => CancelCause::Margin,
        "selfTradeCanceled" => CancelCause::SelfTrade,
        "reduceOnlyCanceled" => CancelCause::ReduceOnly,
        "siblingFilledCanceled" => CancelCause::Oco,
        "delistedCanceled" => CancelCause::Settled,
        // the dead-man's-switch trip, as bybit's `CancelByDCP`
        "scheduledCancel" => CancelCause::Disconnect,
        _ => vike_bridge_core::event_map::unmapped_cancel_cause(
            vike_model::Venue::Hyperliquid,
            status,
            order_client_id,
        ),
    }
}

/// Status -> rejected, by the `*Rejected` suffix (base `"rejected"` + tick/minTradeNtl/perpMargin/
/// reduceOnly/badAloPx/... Rejected).
pub(crate) fn is_reject(status: &str) -> bool {
    status == "rejected" || status.ends_with("Rejected")
}

/// The status words this venue spells in full; every other cancel and reject is read by its suffix
/// ([`is_cancel`], [`is_reject`]).
const ORDER_STATUS: OrderStatusTable = OrderStatusTable {
    words: &[
        ("open", OrderStatus::Accepted),
        ("resting", OrderStatus::Accepted),
        ("filled", OrderStatus::Filled),
        ("triggered", OrderStatus::Triggered),
    ],
};

/// An order-status word (an `orderUpdates` row's, a status-bearing reconcile row's) as the FSM status:
/// the full words of [`ORDER_STATUS`], then the suffix rules; `None` for a word neither names.
pub(crate) fn order_status_word(status: &str) -> Option<OrderStatus> {
    ORDER_STATUS.get(status).or_else(|| {
        if is_cancel(status) {
            Some(OrderStatus::Canceled)
        } else if is_reject(status) {
            Some(OrderStatus::Rejected)
        } else {
            None
        }
    })
}

/// Build the fill an `orderUpdates` `filled` -> `OrderFilled` wrap carries. This drives the FSM
/// terminal + its `filled_qty`/`avg_fill_px` ONLY — it never folds into `Account` (the engine
/// routes bare `Event::Fill`, sourced from `userFills`, there). `orderUpdates` carries no exec
/// price/commission/trade-id, so qty = `origSz` (the full filled size; fallback `sz`), px = the order
/// `limitPx` (a lifecycle approximation), trade_id = `oid`, as the `/exchange` immediate-fill wrap's
/// (the hold sends both under the `tid` of the row that covers them, the id the engine dedups them
/// on: `OrderClientIdVenueRegistry::hold_wrap`). Authoritative economics arrive via `userFills`.
///
/// [`None`] when the row carries no `oid`: that id keys the wrap's hold and dedup, so folding one without
/// it would re-add `filled_qty` on every reconnect replay of the same `filled` row. `oid` is
/// mandatory in HL's `orderUpdates` schema, so this is a malformed-frame path.
fn order_fill(
    order: &Value,
    venue: vike_model::Venue,
    order_client_id: OrderIdKey,
    ts: i64,
) -> Option<FillEvent> {
    let orig = get_f64(order, "origSz");
    let sz = if orig != 0.0 { orig } else { get_f64(order, "sz") };
    let trade_id = match TradeId::new(get_str_boolless(order, "oid")) {
        Ok(t) => t,
        Err(_) => {
            tracing::warn!(
                venue = venue.word(),
                ?order_client_id,
                "`orderUpdates` filled row carries no `oid` — dropping the fill wrap; an \
                 un-dedupable wrap would re-add filled_qty on every replay"
            );
            return None;
        }
    };
    Some(FillEvent {
        trade_id,
        order_client_id,
        venue,
        symbol: get_str_borrowed(order, "coin").into(),
        side: side_sign(order),
        last_qty: sz,
        last_price: get_f64(order, "limitPx"),
        commission: 0.0,
        commission_asset: None,
        liquidity_side: LiquiditySide::Unknown,
        timestamp: ts,
        mark_price: None,
        position_side: PositionSide::Both,
    })
}

/// Map one `orderUpdates` row (`{order:{coin,side,limitPx,sz,oid,cloid?,timestamp}, status,
/// statusTimestamp}`) -> an FSM lifecycle event, keyed by the status SUFFIX over the 29-value enum.
/// [`None`] for an unknown status — a SOFT no-op, NEVER a hard error (HL adds statuses over time).
/// The row's `coin` rides on any fill's `symbol` (caller remaps); the `cloid` (else `oid`) is keyed in
/// `sessions` as it stands.
pub fn map_order_update(
    row: &Value,
    venue: vike_model::Venue,
    sessions: &OrderSessions,
) -> Option<Event> {
    map_order_update_named(row, venue, |id| sessions.parse(id))
}

/// [`map_order_update`] with the row's order named by `name` (handed the `cloid`, else the `oid`), called once, for a
/// row of a status this maps.
pub(crate) fn map_order_update_named(
    row: &Value,
    venue: vike_model::Venue,
    name: impl FnOnce(&str) -> OrderIdKey,
) -> Option<Event> {
    let status = row.get("status").and_then(|s| s.as_str()).unwrap_or("");
    let null = Value::Null;
    let order = row.get("order").unwrap_or(&null);
    // an unknown status -> soft no-op (never panic), before the order is named
    let word = order_status_word(status)?;
    let order_client_id = name(&venue_order_name(order));
    // Prefer the status-change ts; fall back to the order's own timestamp.
    let ts = {
        let t = int(row, "statusTimestamp");
        if t != 0 { t } else { int(order, "timestamp") }
    };

    match word {
        OrderStatus::Accepted => {
            let oid = get_str_boolless(order, "oid");
            Some(Event::OrderAccepted(OrderAccepted {
                order_client_id,
                venue_order_id: (!oid.is_empty()).then(|| oid.into()),
                timestamp: ts,
            }))
        }
        OrderStatus::Triggered => {
            Some(Event::OrderTriggered(OrderTriggered { order_client_id, timestamp: ts }))
        }
        OrderStatus::Filled => {
            // No `oid` ⇒ no dedup key ⇒ no event at all (see [`order_fill`]). The FSM keeps the order
            // live rather than terminalizing it off an un-dedupable wrap; the money-true fill still
            // arrives on the `userFills` lane, and the confirm/recon watchdogs own the stuck order.
            let fill = order_fill(order, venue, order_client_id, ts)?;
            Some(Event::OrderFilled(OrderFilled { order_client_id, fill, timestamp: ts }))
        }
        OrderStatus::Canceled => Some(Event::OrderCanceled(OrderCanceled {
            order_client_id,
            timestamp: ts,
            error: None,
            cause: cancel_status_cause(status, order_client_id),
            filled_qty: None,
        })),
        OrderStatus::Rejected => {
            let said = RefusalBridgeCoreOrder::Said { words: status.to_string() };
            Some(Event::OrderRejected(OrderRejected {
                // `badAloPxRejected` is the venue's own status word for an `Alo` order that would have
                // crossed (MEASURED on the testnet: it follows the submit answer's sentence on the socket)
                cause: (status == "badAloPxRejected")
                    .then_some(vike_model::events::RejectCause::PostOnlyWouldCross),
                order_client_id,
                timestamp: ts,
                error: said.checked_error().map(vike_errors::NestedError::new),
            }))
        }
        // `order_status_word` names no other status
        _ => None,
    }
}

/// The row array of a WS frame: `data` when the frame is the `{channel, data:[..]}` envelope, else
/// the value itself when it is already an array; empty otherwise.
fn rows_of(frame: &Value) -> &[Value] {
    frame
        .get("data")
        .and_then(|d| d.as_array())
        .or_else(|| frame.as_array())
        .map(|v| v.as_slice())
        .unwrap_or(&[])
}

/// Map a full `orderUpdates` frame (`{channel, data:[rows]}` or a bare `[rows]`) -> FSM lifecycle
/// events. Unknown-status rows drop out (soft no-op), so the result is only the recognized lifecycle.
pub fn map_order_updates(
    frame: &Value,
    venue: vike_model::Venue,
    sessions: &OrderSessions,
) -> Vec<Event> {
    map_order_updates_named(frame, venue, |id| sessions.parse(id))
}

/// [`map_order_updates`] with each row's order named by `name` ([`map_order_update_named`]).
pub(crate) fn map_order_updates_named(
    frame: &Value,
    venue: vike_model::Venue,
    name: impl Fn(&str) -> OrderIdKey,
) -> Vec<Event> {
    rows_of(frame).iter().filter_map(|row| map_order_update_named(row, venue, &name)).collect()
}

// --- 3. WS `userFills` (Account fold lane) -----------------------------------------------------

/// A mapped `userFills` batch: the bare [`FillEvent`]s (for the `Event::Fill` / `Account` lane)
/// plus the `is_snapshot` flag the WS pump needs.
#[derive(Debug, Clone, PartialEq)]
pub struct UserFills {
    /// True for the initial `userFills` snapshot frame (HL replays recent fills on subscribe). The
    /// caller drops it once it has processed the snapshot, so fills never double-fold.
    pub is_snapshot: bool,
    /// The fills, in frame order. The caller wraps each as `Event::Fill` for the account fold.
    pub fills: Vec<FillEvent>,
}

/// One `userFills` fill row -> a bare [`FillEvent`] (Account lane). `side` "A" = sell / "B" = buy;
/// `crossed` true -> taker, false -> maker; `fee` is SIGNED into `commission` (HL: positive = cost,
/// negative = rebate — the vike convention); `feeToken` -> `commission_asset`; `tid` -> `trade_id`;
/// `coin` -> `symbol` (caller remaps); `cloid` (else `oid`) -> `order_client_id`, keyed by `name`.
///
/// [`None`] when `tid` is absent/null/empty. This is the ACCOUNT lane — `tid` is the key
/// `seen_trade_ids` holds, and an id-less fill is the one shape that guard cannot collapse, so a
/// reconnect snapshot would re-fold it and double-count position + realized PnL without bound. The
/// row is refused here rather than downstream, because the type makes an id-less `FillEvent`
/// unconstructible; `oid` is deliberately NOT used as a substitute (one order yields many fills, so
/// oid-keyed fills would collapse into each other and LOSE real economics). Beside the fill: the row's `oid`.
fn map_one_fill<T>(
    f: &Value,
    venue: vike_model::Venue,
    name: &mut impl FnMut(&str) -> (OrderIdKey, T),
) -> Option<(FillEvent, Option<u64>, T)> {
    let crossed = f.get("crossed").and_then(|c| c.as_bool()).unwrap_or(false);
    let trade_id = TradeId::new(get_str_boolless(f, "tid")).ok()?;
    let (order_client_id, tag) = name(&venue_order_name(f));
    let fill = FillEvent {
        trade_id,
        order_client_id,
        venue,
        symbol: get_str_borrowed(f, "coin").into(),
        side: side_sign(f),
        last_qty: get_f64(f, "sz"),
        last_price: get_f64(f, "px"),
        commission: get_commission_f64(f, "fee", venue.word()),
        commission_asset: vike_model::Asset::from_word(get_str_borrowed(f, "feeToken")),
        liquidity_side: LiquiditySide::from_maker(!crossed),
        timestamp: int(f, "time"),
        mark_price: None,
        position_side: PositionSide::Both,
    };
    Some((fill, venue_oid(&get_str_boolless(f, "oid")), tag))
}

/// Map a `userFills` frame (`{isSnapshot?, fills:[..]}`, optionally wrapped in `{channel, data:{..}}`)
/// -> bare [`FillEvent`]s plus the surfaced `isSnapshot` flag. See [`map_one_fill`] for the per-fill
/// field mapping.
/// A row with no `tid` is SKIPPED and counted into one `warn!` per frame — see [`map_one_fill`] for
/// why an id-less fill must not reach the Account fold. The drop is unconditional (not
/// replay-only): the engine's `seen_trade_ids` cannot hold an id that does not exist, so admitting
/// one on first connect only defers the double-count to the first reconnect.
/// Each row's `cloid` (else `oid`) is keyed in `sessions` as it stands.
pub fn map_user_fills(
    frame: &Value,
    venue: vike_model::Venue,
    sessions: &OrderSessions,
) -> UserFills {
    let (is_snapshot, fills) = map_user_fills_named(frame, venue, |id| (sessions.parse(id), ()));
    UserFills { is_snapshot, fills: fills.into_iter().map(|(fill, _, ())| fill).collect() }
}

/// [`map_user_fills`] with each row's order named by `name` (handed the `cloid`, else the `oid`), each fill beside its
/// row's `oid` and the tag `name` gave with its key: `(is_snapshot, fills)`.
pub(crate) fn map_user_fills_named<T>(
    frame: &Value,
    venue: vike_model::Venue,
    mut name: impl FnMut(&str) -> (OrderIdKey, T),
) -> (bool, Vec<(FillEvent, Option<u64>, T)>) {
    // Unwrap the {channel, data:{..}} envelope if present; else the frame is the body itself.
    let body = frame.get("data").unwrap_or(frame);
    let is_snapshot = body.get("isSnapshot").and_then(|b| b.as_bool()).unwrap_or(false);
    let rows = body.get("fills").and_then(|f| f.as_array()).map(|a| a.as_slice()).unwrap_or(&[]);
    let mut fills: Vec<(FillEvent, Option<u64>, T)> =
        rows.iter().filter_map(|f| map_one_fill(f, venue, &mut name)).collect();
    let untagged = rows.len() - fills.len();
    if untagged > 0 {
        tracing::warn!(
            venue = venue.word(),
            dropped = untagged,
            is_snapshot,
            "`userFills` rows carry no `tid` — dropped; the engine cannot dedup an untagged fill, \
             so folding one would double-count position and realized PnL on every reconnect. HL's \
             schema makes `tid` mandatory, so this is a malformed frame; VIKE_RECONCILE recovers \
             the economics if these were real fills."
        );
    }
    fills.retain(|(fill, _, _)| vike_bridge_core::event_map::fill_is_bookable(fill));
    (is_snapshot, fills)
}

// --- 4. deterministic cloid ---------------------------------------------------------------------

/// Framework order-client-id -> the HL `cloid`: `"0x"` + the first 16 bytes of
/// `keccak256(order_client_id.as_bytes())` as 32 lowercase hex chars (a 128-bit id). Deterministic and
/// table-free: exec sets the cloid this way at submit, and the WS mappers read it back on
/// `orderUpdates`/`userFills`. See research sec 6.
pub fn cloid_from_order_client_id(order_client_id: &str) -> String {
    let mut k = Keccak::v256();
    k.update(order_client_id.as_bytes());
    let mut out = [0u8; 32];
    k.finalize(&mut out);
    format!("0x{}", vike_utility::hex::hex_lower(&out[..16]))
}

#[path = "event_mapper_tests.rs"]
#[cfg(test)]
mod event_mapper_tests;
