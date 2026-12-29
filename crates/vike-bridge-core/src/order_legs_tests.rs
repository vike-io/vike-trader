use super::*;

use vike_model::events::{FillEvent, PositionSide};
use vike_order_sessions::test_support::key;

fn filled() -> OrderFilled {
    OrderFilled {
        order_client_id: key("P"),
        fill: FillEvent {
            trade_id: "d1".into(),
            order_client_id: key("P"),
            venue: vike_model::Venue::Fxcm,
            symbol: "EURUSD".into(),
            side: -1,
            last_qty: 1000.0,
            last_price: 1.1,
            commission: 0.0,
            commission_asset: None,
            liquidity_side: Default::default(),
            timestamp: 7,
            mark_price: None,
            position_side: PositionSide::Both,
        },
        timestamp: 7,
    }
}

/// A leg's fill that leaves a leg resting (or a leg's replayed fill) is the order's partial fill, the same fill and
/// time; only the order's last fill is its `OrderFilled`, untouched.
#[test]
fn a_leg_fill_is_partial_until_the_orders_last() {
    assert_eq!(leg_fill(filled(), true), Event::OrderFilled(filled()));
    let w = filled();
    assert_eq!(
        leg_fill(filled(), false),
        Event::OrderPartiallyFilled(OrderPartiallyFilled {
            order_client_id: w.order_client_id,
            fill: w.fill,
            timestamp: w.timestamp,
        })
    );
}

/// The narrowing tells the size alone: no venue order id, no price, no trigger.
#[test]
fn the_narrowed_order_carries_only_its_size() {
    assert_eq!(
        narrowed(key("P"), 1500.0, 9),
        Event::OrderModified(OrderModified {
            order_client_id: key("P"),
            venue_order_id: None,
            new_qty: Some(1500.0),
            new_price: None,
            new_trigger_price: None,
            timestamp: 9,
        })
    );
}
