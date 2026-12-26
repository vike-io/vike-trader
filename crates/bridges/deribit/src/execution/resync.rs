//! Deribit WS-RPC order/trade-history → events, for the audit-A3 post-reconnect resync.
//! Mirrors `binance/history.rs`, but Deribit's `get_user_trades` row IS the WS `user.trades` row
//! (identical schema), so fills REUSE `map_deribit_trade` verbatim — a replayed fill is byte-
//! identical to a live one (same SIGNED commission, side, coin-unit qty, per-trade `state`-driven wrap).
//! `label` (our order client id) is carried directly on both trade and order rows, so no id-join is needed; it is
//! read as the order's key in the host's session table `sessions`, as the live stream's mapper reads it.
//! Non-fill terminals (orders that were cancelled/rejected during the gap without trading) come
//! from the order history, read by the live stream's own classifier
//! (`crate::execution::event_mapper::read_order_row`); `filled` order rows are SKIPPED (the fill wrap already
//! terminalizes them).

use serde_json::Value;
// `get_str_boolless as s` — the shared Bool-LESS `str(x)` coercion (a bool yields `""`, never
// Python's `"True"`). Deliberately NOT `get_str`, which carries `json_str`'s `Bool` arm — see
// `get_str_boolless`'s doc.
use vike_bridge_core::json::{get_i64 as i, get_str_boolless as s};
use vike_model::events::{CancelCause, Event, OrderCanceled, OrderRejected};
use vike_model::orders::client_id::OrderSessions;

use vike_bridge_core::refusals::RefusalBridgeCoreOrder;

use crate::execution::event_mapper::{
    EndWord, OrderRow, Whose, is_post_only_cross, map_deribit_trade, read_order_row,
};
use crate::refusals::RefusalDeribitOrder;

/// Replay recent Deribit history (audit A3). `order_history` = `private/get_order_history_by_instrument`
/// result (a bare array); `user_trades` = the already-unwrapped `.trades` array from
/// `private/get_user_trades_by_instrument`. Emits every trade's fill (via `map_deribit_trade`), then
/// a non-fill terminal for each cancelled/rejected order.
pub fn map_deribit_history(
    order_history: &Value,
    user_trades: &Value,
    venue: vike_model::Venue,
    symbol: &str,
    sessions: &OrderSessions,
) -> Vec<Event> {
    let mut events = Vec::new();

    // Fills — byte-identical to the live WS fold (map_deribit_trade reads `label`, SIGNED `fee`,
    // `direction`, coin-unit `amount`, and per-trade `state` for the OrderFilled/PartiallyFilled wrap).
    if let Some(trades) = user_trades.as_array() {
        for t in trades {
            events.extend(map_deribit_trade(t, venue, symbol, sessions));
        }
    }

    // Non-fill terminals from order history. `filled` rows are already terminalized by their fill
    // wrap; open/untriggered/triggered are still live.
    if let Some(orders) = order_history.as_array() {
        for o in orders {
            let order_client_id = sessions.parse(&s(o, "label"));
            let ts = i(o, "last_update_timestamp");
            match read_order_row(o) {
                OrderRow::EndedAfterAccept { word: EndWord::Cancelled, .. }
                | OrderRow::OrdinaryEnd(EndWord::Cancelled) => {
                    events.push(Event::OrderCanceled(OrderCanceled {
                        order_client_id,
                        timestamp: ts,
                        // neither cause is a refusal: each is the whole story (SPEC_NO_TEXT §1.1)
                        error: None,
                        cause: if is_post_only_cross(o) {
                            CancelCause::PostOnly
                        } else {
                            CancelCause::ClosedDuringGap
                        },
                        filled_qty: None,
                    }))
                }
                // Accepted long ago, so a reject is illegal for it and would leave it resting on the
                // node. Same word as the live `user.orders` row; the overlap is dropped downstream.
                OrderRow::EndedAfterAccept { word: EndWord::Rejected, whose } => {
                    let rejected = match whose {
                        Whose::Order => RefusalDeribitOrder::OrderRejectedInGap,
                        Whose::Stop => RefusalDeribitOrder::StopRejectedInGap,
                        Whose::Fired => RefusalDeribitOrder::FiredRejectedInGap,
                    };
                    events.push(Event::OrderCanceled(OrderCanceled {
                        order_client_id,
                        timestamp: ts,
                        // `error` names a refusal; a cross is `PostOnly`, the whole story (SPEC_NO_TEXT §1.1)
                        error: rejected
                            .checked_error()
                            .filter(|_| !is_post_only_cross(o))
                            .map(vike_errors::NestedError::new),
                        cause: if is_post_only_cross(o) {
                            CancelCause::PostOnly
                        } else {
                            CancelCause::Refused
                        },
                        filled_qty: None,
                    }))
                }
                OrderRow::OrdinaryEnd(EndWord::Rejected) => {
                    let rejected = RefusalBridgeCoreOrder::RejectedInGap;
                    events.push(Event::OrderRejected(OrderRejected {
                        cause: None,
                        order_client_id,
                        timestamp: ts,
                        error: rejected.checked_error().map(vike_errors::NestedError::new),
                    }))
                }
                OrderRow::Fired | OrderRow::Silent => {}
            }
        }
    }
    events
}

#[cfg(test)]
mod tests {
    use super::*;
    use vike_model::test_support::table;

    fn kinds(evs: &[Event]) -> Vec<String> {
        let table = table();
        let id = |key| table.render(key);
        evs.iter()
            .map(|e| match e {
                Event::Fill(fill) => format!("Fill:{}:{}", id(fill.order_client_id), fill.trade_id),
                Event::OrderFilled(w) => format!("OrderFilled:{}", id(w.order_client_id)),
                Event::OrderPartiallyFilled(w) => {
                    format!("OrderPartiallyFilled:{}", id(w.order_client_id))
                }
                Event::OrderCanceled(w) => format!("OrderCanceled:{}", id(w.order_client_id)),
                Event::OrderRejected(w) => format!("OrderRejected:{}", id(w.order_client_id)),
                other => format!("other:{other:?}"),
            })
            .collect()
    }

    #[test]
    fn replays_fills_then_cancel_and_reject_terminals() {
        // one filled trade (state=filled → OrderFilled wrap) + a cancelled and a rejected order.
        let user_trades = serde_json::json!([
            {"trade_id": "t1", "label": "c_fill", "order_id": "o9", "price": 50000.0, "amount": 10.0,
             "direction": "buy", "fee": -0.001, "liquidity": "M", "timestamp": 5, "state": "filled"}
        ]);
        let order_history = serde_json::json!([
            {"label": "c_fill", "order_id": "o9", "order_state": "filled", "last_update_timestamp": 7},
            {"label": "c_cancel", "order_id": "o10", "order_state": "cancelled", "last_update_timestamp": 8},
            {"label": "c_rej", "order_id": "o11", "order_state": "rejected", "last_update_timestamp": 9},
            {"label": "c_open", "order_id": "o12", "order_state": "open", "last_update_timestamp": 6}
        ]);
        let evs = map_deribit_history(
            &order_history,
            &user_trades,
            vike_model::Venue::Deribit,
            "BTC-PERPETUAL",
            &table(),
        );
        assert_eq!(
            kinds(&evs),
            vec![
                "Fill:c_fill:t1".to_string(),
                "OrderFilled:c_fill".to_string(),
                // c_fill order row (filled) is skipped — terminalized by the wrap above
                "OrderCanceled:c_cancel".to_string(),
                "OrderRejected:c_rej".to_string(),
                // c_open (open) → no terminal
            ]
        );
        // commission stays SIGNED (a maker rebate is negative — never abs'd)
        if let Event::Fill(fill) = &evs[0] {
            assert!(
                fill.commission < 0.0,
                "maker rebate stays a negative fee: {}",
                fill.commission
            );
        } else {
            panic!("first event must be the bare Fill");
        }
    }
}
