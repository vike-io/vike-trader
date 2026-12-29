//! Pure Binance-grammar executionReport → vike event mapper (no socket; golden-gated with
//! Python-scripted frames). Exact port of `exec/binance/mapper.py`. Shared by vike-binance
//! (`crate::execution::event_mapper::spot`) and vike-aster (`vike_aster::execution::event_mapper::spot`) — Aster's spot user-data
//! stream is Binance-verbatim (same field letters, listenKey transport), so both venues call
//! straight into this, each passing its own `venue`.
//!
//! The WS executionReport is the SOLE source of truth for fills. On x=TRADE we emit BOTH
//! a bare FillEvent (the Account folds it) AND the wrapping OrderPartiallyFilled/
//! OrderFilled (the FSM registry applies it) — the dual-publish contract. Commission is
//! carried on FillEvent.commission, NEVER netted into last_price. trade_id = venue `t`
//! (the reconnect dedup key); order_client_id = `c` on NEW/TRADE.
//!
//! Order client id source is STATUS-DEPENDENT (live-capture finding, PR #604). On a report that
//! TERMINATES a resting order via cancel — CANCELED, and the cancel-triggered
//! EXPIRED/REJECTED — Binance puts the RESTING order's order client id in `C` (origClientOrderId) and
//! the cancel *request's* own auto-generated id in `c`. Reading `c` there would decode the
//! event under the throwaway cancel-request id, which the OMS can't correlate back to the
//! resting order. So the cancel-family arms resolve the order client id from `C`, falling back to `c`
//! only when `C` is empty (a natural GTD/IOC expiry or a placement-time reject never rested,
//! so `C` is empty and `c` IS its order client id). See `resting_order_client_id`.
//!
//! **Broker-prefix strip (unified cross-venue attribution, task 6, INBOUND half).** Binance
//! echoes back whatever `newClientOrderId` it stored, so once a link id is configured
//! `crate::family::execution::order_map::binance_broker_order_client_id` has prefixed the outbound id
//! (`x-<link_id>-<order client id>`) — every `c`/`C` read here is passed through the paired
//! [`crate::family::execution::order_map::strip_broker_order_client_id_prefix`] before it becomes an event's
//! `order_client_id`, or the local registry (keyed by the BARE order client id) could never match the
//! report again. It strips ONLY the account's own prefix (`link_id`, owner ruling V8): another
//! broker's `x-...` id, and any `x-...` id when no link id is configured (aster's case: it never
//! prefixes), stays exactly as received, so it matches no local order and stays foreign.

use serde_json::Value;
// Loose venue-JSON coercion: the shared keyed accessors, under this module's short local names.
// These wrappers were re-declared per venue; `vike_bridge_core::json` is the one home. `s` keeps
// `json_str`'s Bool arm here — this mapper's spot executionReport has no bool-valued field read
// through it, unlike perp_mapper's deliberately Bool-less `s`.
use vike_bridge_core::json::{
    get_commission_f64 as commission_f, get_f64 as f, get_i64 as i, get_str as s,
};
use vike_model::events::LiquiditySide;
use vike_model::events::{
    AccountState, CancelCause, Event, FillEvent, OrderAccepted, OrderCanceled, OrderExpired,
    OrderRejected,
};
use vike_model::orders::client_id::OrderIdKey;
use vike_order_sessions::OrderSessions;

use crate::family::execution::order_map::{
    is_replace_cancel_id, order_key, strip_broker_order_client_id_prefix,
};
use crate::family::execution::spot_commission::spot_commission_in_quote;

/// The RESTING order's order client id for a cancel-family executionReport. Binance carries it in `C`
/// (origClientOrderId) on CANCELED / cancel-triggered EXPIRED / REJECTED — with `c` holding the
/// cancel *request's* own auto-generated id — but leaves `C` empty on NEW/TRADE and on a natural
/// (non-cancel) expiry or a placement-time reject, where `c` IS the resting order client id. So prefer `C`,
/// fall back to `c`. This is the id the OMS correlates a cancel back to the resting order by;
/// reading `c` on a cancel would surface an id nothing local can match (live-capture bug, #604).
/// Broker-prefix stripped (task 6) — see this module's doc — and read to its key in `sessions`.
fn resting_order_client_id(
    frame: &Value,
    link_id: Option<&str>,
    sessions: &OrderSessions,
) -> OrderIdKey {
    let orig = s(frame, "C");
    let raw = if orig.is_empty() { s(frame, "c") } else { orig };
    order_key(sessions, &raw, link_id)
}

/// Map one executionReport to events (empty for an unknown exec type). The WS stream is
/// account-wide; the frame's `s` field carries the true order symbol (fall back to the
/// passed `symbol` only when absent). `link_id` is the broker link id the account's orders carry; `sessions` the
/// host's order table, each order client id read to its key in it.
pub fn map_execution_report(
    frame: &Value,
    venue: vike_model::Venue,
    symbol: &str,
    link_id: Option<&str>,
    sessions: &OrderSessions,
) -> Vec<Event> {
    let mounted = symbol;
    let symbol = match frame.get("s") {
        Some(Value::String(v)) => v.clone(),
        _ => symbol.to_string(),
    };
    // Broker-prefix stripped (task 6) — see this module's doc.
    let c = s(frame, "c");
    let order_client_id = strip_broker_order_client_id_prefix(&c, link_id);
    let ts = i(frame, "T");
    match frame.get("x").and_then(|x| x.as_str()) {
        Some("NEW") => vec![Event::OrderAccepted(OrderAccepted {
            order_client_id: sessions.parse(order_client_id),
            venue_order_id: Some(s(frame, "i").into()),
            timestamp: ts,
        })],
        // The CANCEL half of a spot cancel-replace modify: the replacement rests under the SAME
        // order client id, so this report must not terminate the order (see `REPLACE_CANCEL_ID_PREFIX`). A
        // cancel report always names the resting order in `C`; an empty `C` is never this case.
        Some("CANCELED") if !s(frame, "C").is_empty() && is_replace_cancel_id(&s(frame, "c")) => {
            Vec::new()
        }
        Some("CANCELED") => {
            let words = s(frame, "r");
            let order_client_id = resting_order_client_id(frame, link_id, sessions);
            vec![Event::OrderCanceled(OrderCanceled {
                order_client_id,
                // `r` is the report's reject reason: `NONE` on a cancel says no more than an empty one does
                cause: if words == "NONE" {
                    CancelCause::Venue
                } else {
                    vike_bridge_core::event_map::unmapped_cancel_cause(
                        venue,
                        &words,
                        order_client_id,
                    )
                },
                timestamp: ts,
                error: None,
                // `z`, the report's cumulative filled quantity: the order's final count
                filled_qty: crate::family::execution::rest_reads::stated_filled_qty(frame, "z"),
            })]
        }
        Some("REJECTED") => {
            let said =
                vike_bridge_core::refusals::RefusalBridgeCoreOrder::Said { words: s(frame, "r") };
            vec![Event::OrderRejected(OrderRejected {
                cause: None,
                order_client_id: resting_order_client_id(frame, link_id, sessions),
                timestamp: ts,
                error: said.checked_error().map(vike_errors::NestedError::new),
            })]
        }
        Some("EXPIRED") => {
            vec![Event::OrderExpired(OrderExpired {
                order_client_id: resting_order_client_id(frame, link_id, sessions),
                timestamp: ts,
            })]
        }
        Some("TRADE") => {
            // `t` (tradeId) is the fill DEDUP key, and Binance documents it on every
            // executionReport whose `x` is TRADE — so an absent/empty `t` here is a malformed
            // frame, not a shape the venue has. DROP the whole fill rather than fold an
            // un-dedupable one: the audit-A3 resync replays this same fill out of `myTrades`
            // (`crate::family::execution::resync`'s `map_history`), and with no id the engine's
            // `seen_trade_ids` guard cannot collapse the pair — qty, commission and realized PnL
            // would all be booked TWICE. The bare `Event::Fill` and the `OrderFilled`/
            // `OrderPartiallyFilled` wrap `vike_bridge_core::terminal_events` mints from it stand
            // or fall TOGETHER: publishing the wrap alone would terminalize the FSM for a fill the
            // Account never folded. No id is synthesized — nothing else on this frame is a unique
            // key, and a clock/counter id differs on the second run, which defeats dedup outright.
            let Ok(trade_id) = crate::family::fill_trade_id(&s(frame, "t"), &symbol, mounted)
            else {
                tracing::warn!(
                    venue = venue.word(),
                    symbol = %symbol,
                    order_client_id = %order_client_id,
                    "executionReport x=TRADE carries no `t` (tradeId) — dropping the fill and its \
                     wrap; an un-dedupable fill double-books commission and realized PnL when the \
                     reconnect resync replays it"
                );
                return Vec::new();
            };
            let last_price_value = f(frame, "L");
            let buy = frame.get("S").and_then(|v| v.as_str()) == Some("BUY");
            // The commission in QUOTE units, and a BUY's quantity net of the base coin it paid (see `spot_commission`).
            let fee = spot_commission_in_quote(
                &symbol,
                f(frame, "l"),
                commission_f(frame, "n", venue.word()),
                &s(frame, "N"),
                last_price_value,
                buy,
                venue.word(),
            );
            let key = sessions.parse(order_client_id);
            let fill = FillEvent {
                trade_id,
                // a fill of an order placed by hand carries no client id (the spot rule)
                order_client_id: crate::family::execution::order_map::spot_fill_order_client_id(
                    order_client_id,
                    key,
                ),
                venue,
                symbol: symbol.into(),
                side: if buy { 1 } else { -1 },
                last_qty: fee.net_qty,
                last_price: last_price_value,
                commission: fee.commission,
                commission_asset: fee.commission_asset,
                liquidity_side: LiquiditySide::from_maker(
                    frame.get("m").and_then(|m| m.as_bool()).unwrap_or(false),
                ),
                timestamp: ts,
                mark_price: None,
                position_side: vike_model::events::PositionSide::Both,
            };
            let is_filled = frame.get("X").and_then(|x| x.as_str()) == Some("FILLED");
            vike_bridge_core::terminal_events(key, fill, ts, is_filled)
        }
        _ => Vec::new(),
    }
}

/// Dispatch a Binance-grammar WS user-data frame → events:
/// non-object / ACK echo (top-level status|result|error) → [];
/// unwrap the `{"subscriptionId":0,"event":{...}}` envelope (tolerate raw listenKey frames,
/// which carry no envelope — `.get("event")` falls back to the frame itself);
/// `e == "executionReport"` → map_execution_report;
/// `e == "outboundAccountPosition"` → AccountState (full snapshot; balanceUpdate is
/// deliberately NOT mapped — a single-asset delta, not a snapshot); anything else → [].
///
/// Re-exported as `map_binance_private` by binance; aster's `map_aster_private` calls it with no link
/// id. `link_id` is the broker link id the account's orders carry; `sessions` the host's order table.
pub fn map_private(
    frame: &Value,
    venue: vike_model::Venue,
    symbol: &str,
    link_id: Option<&str>,
    sessions: &OrderSessions,
) -> Vec<Event> {
    let Some(obj) = frame.as_object() else {
        return Vec::new();
    };
    if obj.contains_key("status") || obj.contains_key("result") || obj.contains_key("error") {
        return Vec::new();
    }
    let inner = frame.get("event").unwrap_or(frame);
    if !inner.is_object() {
        return Vec::new();
    }
    match inner.get("e").and_then(|e| e.as_str()) {
        Some("executionReport") => map_execution_report(inner, venue, symbol, link_id, sessions),
        Some("outboundAccountPosition") => {
            // Spot balance snapshot: B[].{a=asset, f=free, l=locked}; total = free+locked.
            // Python wraps the row in try/except (TypeError, ValueError) — an unparseable
            // f/l SKIPS THE WHOLE ROW, it does not default to 0.
            let ts = i(inner, "E");
            let strict = |row: &Value, key: &str| -> Option<f64> {
                match row.get(key) {
                    None => Some(0.0), // Python .get(key, 0) default
                    Some(Value::Number(n)) => n.as_f64(),
                    Some(Value::String(v)) => v.parse::<f64>().ok(), // float("bad") raises
                    Some(Value::Null) => Some(0.0),                  // float(None or 0) = 0.0
                    Some(_) => None,                                 // float(dict/list) raises
                }
            };
            let mut balances: Vec<(vike_model::Asset, f64)> = Vec::new();
            for row in inner.get("B").and_then(|b| b.as_array()).unwrap_or(&vec![]) {
                let asset = row.get("a").and_then(|a| a.as_str()).unwrap_or("");
                let (Some(free), Some(locked)) = (strict(row, "f"), strict(row, "l")) else {
                    continue; // row skipped, Python-style
                };
                if let Some(asset) = vike_model::Asset::from_word(asset) {
                    balances.push((asset, free + locked));
                }
            }
            if balances.is_empty() {
                Vec::new()
            } else {
                vec![Event::AccountState(AccountState {
                    venue,
                    balances,
                    timestamp: ts,
                    // A bridge holds ONE credential set and knows no account labels: the START stamps
                    // the route key (`vike_tradehub_core::account_event_sender`), never a venue adapter.
                    route_key: None,
                })]
            }
        }
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    //! Pins the STATUS-DEPENDENT order client id source (live-capture bug #604): cancel-family reports read
    //! `C` (origClientOrderId, the resting order's order client id), NEW/TRADE read `c`.
    use super::*;
    use serde_json::json;
    use std::assert_matches;
    use vike_order_sessions::test_support::{key, table};

    fn order_client_id_of(event: &Event) -> OrderIdKey {
        match event {
            Event::OrderAccepted(a) => a.order_client_id,
            Event::OrderCanceled(c) => c.order_client_id,
            Event::OrderRejected(r) => r.order_client_id,
            Event::OrderExpired(e) => e.order_client_id,
            Event::Fill(f) => f.order_client_id,
            other => panic!("unexpected event: {other:?}"),
        }
    }

    /// A CANCELED report carries the resting order client id in `C` and the throwaway cancel-request id in
    /// `c` — the mapper must decode `OrderCanceled` under `C`, never `c`.
    #[test]
    fn canceled_takes_resting_order_client_id_from_capital_c() {
        let frame = json!({
            "e": "executionReport", "s": "BTCUSDT", "x": "CANCELED", "X": "CANCELED",
            "C": "RESTING-123", "c": "cancel-req-xyz", "r": "NONE", "T": 7, "i": 9
        });
        let events =
            map_execution_report(&frame, vike_model::Venue::Binance, "BTCUSDT", None, &table());
        assert_eq!(events.len(), 1);
        assert_matches!(events[0], Event::OrderCanceled(_));
        assert_eq!(
            order_client_id_of(&events[0]),
            key("RESTING-123"),
            "cancel order client id must come from `C`"
        );
        // K1b: the reject reason `NONE` states no cause: the venue's plain cancel, no refusal
        let Event::OrderCanceled(c) = &events[0] else { unreachable!() };
        assert_eq!(
            (&c.cause, c.error.map(vike_errors::NestedError::written).as_ref()),
            (&CancelCause::Venue, None)
        );
    }

    /// A CANCELED report states the order's final filled quantity in `z` (its cumulative filled quantity): the
    /// `OrderCanceled` carries it (`OrderCanceled::filled_qty`). A report without a readable one, or with nothing
    /// filled, states none (`stated_filled_qty`: a zero says nothing the folded fills do not).
    #[test]
    fn a_canceled_report_carries_its_cumulative_filled_quantity() {
        let filled = |z: Value| {
            let mut frame = json!({
                "e": "executionReport", "s": "BTCUSDT", "x": "CANCELED", "X": "CANCELED",
                "C": "RESTING-123", "c": "cancel-req-xyz", "r": "NONE", "T": 7, "i": 9
            });
            if !z.is_null() {
                frame["z"] = z;
            }
            match map_execution_report(
                &frame,
                vike_model::Venue::Binance,
                "BTCUSDT",
                None,
                &table(),
            )
            .as_slice()
            {
                [Event::OrderCanceled(c)] => c.filled_qty,
                other => panic!("one cancel: {other:?}"),
            }
        };
        assert_eq!(filled(json!("0.00200000")), Some(0.002));
        assert_eq!(filled(json!("0.00000000")), None, "nothing filled: the event it always was");
        assert_eq!(filled(Value::Null), None);
        assert_eq!(filled(json!("-1")), None, "a negative count is no count");
    }

    /// The CANCEL half of a spot cancel-replace modify is NOT a cancel of the order: the replacement
    /// rests under the same order client id, so the report is dropped. Only the stamped throwaway id (in `c`,
    /// with the resting order client id in `C`) is dropped — a user's own cancel of the same order still maps.
    #[test]
    fn the_cancel_half_of_a_replace_modify_is_dropped_and_a_real_cancel_is_not() {
        let replace_cancel = json!({
            "e": "executionReport", "s": "BTCUSDT", "x": "CANCELED", "X": "CANCELED",
            "C": "RESTING-123", "c": "vkrp1760000000000-1", "r": "NONE", "T": 7, "i": 9
        });
        assert!(
            map_execution_report(
                &replace_cancel,
                vike_model::Venue::Binance,
                "BTCUSDT",
                None,
                &table()
            )
            .is_empty()
        );

        let real_cancel = json!({
            "e": "executionReport", "s": "BTCUSDT", "x": "CANCELED", "X": "CANCELED",
            "C": "RESTING-123", "c": "web_cancel_1", "r": "NONE", "T": 7, "i": 9
        });
        assert_eq!(
            map_execution_report(
                &real_cancel,
                vike_model::Venue::Binance,
                "BTCUSDT",
                None,
                &table()
            )
            .len(),
            1
        );

        // an empty `C` is never the replace case, whatever `c` looks like
        let no_resting = json!({
            "e": "executionReport", "s": "BTCUSDT", "x": "CANCELED", "X": "CANCELED",
            "c": "vkrp-looks-like-ours", "r": "NONE", "T": 7, "i": 9
        });
        assert_eq!(
            map_execution_report(
                &no_resting,
                vike_model::Venue::Binance,
                "BTCUSDT",
                None,
                &table()
            )
            .len(),
            1
        );
    }

    /// A cancel-triggered REJECTED / EXPIRED likewise carries the resting order client id in `C`.
    #[test]
    fn cancel_triggered_reject_and_expire_take_capital_c() {
        for x in ["REJECTED", "EXPIRED"] {
            let frame = json!({
                "e": "executionReport", "s": "BTCUSDT", "x": x, "X": x,
                "C": "RESTING-9", "c": "req-throwaway", "r": "NONE", "T": 1, "i": 2
            });
            let events =
                map_execution_report(&frame, vike_model::Venue::Binance, "BTCUSDT", None, &table());
            assert_eq!(
                order_client_id_of(&events[0]),
                key("RESTING-9"),
                "{x}: order client id must come from `C`"
            );
        }
    }

    /// A natural (non-cancel) expiry / placement-reject leaves `C` empty, so the order client id falls back
    /// to `c` — the resting order's own id.
    #[test]
    fn expire_and_reject_fall_back_to_c_when_capital_c_empty() {
        for x in ["EXPIRED", "REJECTED"] {
            // `C` absent
            let f1 = json!({"e":"executionReport","s":"BTCUSDT","x":x,"X":x,"c":"own-order-client-id","r":"NONE","T":1,"i":2});
            assert_eq!(
                order_client_id_of(
                    &map_execution_report(
                        &f1,
                        vike_model::Venue::Binance,
                        "BTCUSDT",
                        None,
                        &table()
                    )[0]
                ),
                key("own-order-client-id")
            );
            // `C` present but empty
            let f2 = json!({"e":"executionReport","s":"BTCUSDT","x":x,"X":x,"C":"","c":"own-order-client-id","r":"NONE","T":1,"i":2});
            assert_eq!(
                order_client_id_of(
                    &map_execution_report(
                        &f2,
                        vike_model::Venue::Binance,
                        "BTCUSDT",
                        None,
                        &table()
                    )[0]
                ),
                key("own-order-client-id")
            );
        }
    }

    /// Regression guard: NEW and TRADE ALWAYS read `c` — an incidental `C` on those reports must
    /// NOT hijack the order client id.
    #[test]
    fn new_and_trade_always_read_c() {
        let new = json!({
            "e": "executionReport", "s": "BTCUSDT", "x": "NEW", "X": "NEW",
            "C": "should-be-ignored", "c": "the-order-client-id", "T": 1, "i": 9
        });
        assert_eq!(
            order_client_id_of(
                &map_execution_report(&new, vike_model::Venue::Binance, "BTCUSDT", None, &table())
                    [0]
            ),
            key("the-order-client-id")
        );

        // an id of ours (alphanumeric): a fill of an order placed by hand carries none (the test below)
        let trade = json!({
            "e": "executionReport", "s": "BTCUSDT", "x": "TRADE", "X": "FILLED",
            "C": "should-be-ignored", "c": "thecoid1", "S": "BUY",
            "l": "1.0", "L": "100.0", "n": "0.1", "N": "USDT", "t": "42", "m": false, "T": 1
        });
        let events =
            map_execution_report(&trade, vike_model::Venue::Binance, "BTCUSDT", None, &table());
        // [Fill, OrderFilled] — both under `c`.
        assert_eq!(
            order_client_id_of(&events[0]),
            key("thecoid1"),
            "fill order client id reads `c`"
        );
        let Event::OrderFilled(w) = &events[1] else { panic!("expected OrderFilled: {events:?}") };
        assert_eq!(w.order_client_id, key("thecoid1"), "wrap order client id reads `c`");
    }

    /// **A spot fill of an order placed by hand carries NO client id** (the spot rule, owner 2026-11-11): the venue's
    /// app (`web_…`, `android_…`) or another tool names its order with an id this workspace never mints, and the fold
    /// keeps a spot fill with no id out of the strategy's position. A fill of ours keeps its id, broker prefix
    /// stripped; the order's own wrap keeps the venue's id (it is that order's lifecycle event).
    #[test]
    fn a_spot_fill_of_an_order_placed_by_hand_carries_no_client_id() {
        let trade = |c: &str| {
            json!({
                "e": "executionReport", "s": "BTCUSDT", "x": "TRADE", "X": "FILLED", "c": c, "S": "SELL",
                "l": "1.0", "L": "100.0", "n": "0.1", "N": "USDT", "t": "42", "m": false, "T": 1
            })
        };
        // The account's orders carry the link id `LINK` (V8: a prefix is stripped only when it is ours).
        let fill_order_client_id = |c: &str| match &map_execution_report(
            &trade(c),
            vike_model::Venue::Binance,
            "BTCUSDT",
            Some("LINK"),
            &table(),
        )[..]
        {
            [Event::Fill(f), Event::OrderFilled(w)] => {
                let t = table();
                (t.render(f.order_client_id).to_string(), t.render(w.order_client_id).to_string())
            }
            other => panic!("expected [Fill, OrderFilled]: {other:?}"),
        };
        assert_eq!(
            fill_order_client_id("web_ab12cd34"),
            (String::new(), "web_ab12cd34".to_string())
        );
        assert_eq!(fill_order_client_id("android_9Zx").0, "");
        assert_eq!(fill_order_client_id("abc123").0, "abc123", "ours keeps its id");
        assert_eq!(
            fill_order_client_id("x-LINK-abc123").0,
            "abc123",
            "broker prefix stripped, ours"
        );
    }

    /// Unified cross-venue attribution (task 6) round-trip: a venue that echoes back the
    /// broker-prefixed `newClientOrderId` (`x-<link_id>-<order client id>`, what
    /// `crate::family::execution::order_map::binance_broker_order_client_id` stamped on submit) must decode to the BARE
    /// local order client id the registry keys orders by — on NEW (reads `c`) and on CANCELED (reads `C`,
    /// with an unrelated throwaway `c`).
    #[test]
    fn broker_prefixed_order_client_id_round_trips_to_bare_on_new_and_canceled() {
        let prefixed = crate::family::execution::order_map::binance_broker_order_client_id(
            Some("ABC123"),
            "deadbeef01",
        );
        assert_eq!(prefixed, "x-ABC123-deadbeef01");

        let new = json!({
            "e": "executionReport", "s": "BTCUSDT", "x": "NEW", "X": "NEW",
            "c": prefixed, "T": 1, "i": 9
        });
        assert_eq!(
            order_client_id_of(
                &map_execution_report(
                    &new,
                    vike_model::Venue::Binance,
                    "BTCUSDT",
                    Some("ABC123"),
                    &table()
                )[0]
            ),
            key("deadbeef01"),
            "NEW must decode the prefixed `c` back to the bare local order client id"
        );

        let canceled = json!({
            "e": "executionReport", "s": "BTCUSDT", "x": "CANCELED", "X": "CANCELED",
            "C": prefixed, "c": "cancel-req-xyz", "r": "NONE", "T": 7, "i": 9
        });
        assert_eq!(
            order_client_id_of(
                &map_execution_report(
                    &canceled,
                    vike_model::Venue::Binance,
                    "BTCUSDT",
                    Some("ABC123"),
                    &table()
                )[0]
            ),
            key("deadbeef01"),
            "CANCELED must decode the prefixed `C` back to the bare local order client id"
        );

        // A bare (unconfigured / Aster) order client id passes through untouched.
        let unconfigured = json!({
            "e": "executionReport", "s": "BTCUSDT", "x": "NEW", "X": "NEW",
            "c": "deadbeef01", "T": 1, "i": 9
        });
        assert_eq!(
            order_client_id_of(
                &map_execution_report(
                    &unconfigured,
                    vike_model::Venue::Binance,
                    "BTCUSDT",
                    None,
                    &table()
                )[0]
            ),
            key("deadbeef01")
        );
    }
}
