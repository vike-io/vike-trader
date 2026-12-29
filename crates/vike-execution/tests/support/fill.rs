//! The plain taker `FillEvent` (no commission, `ts` 1, one-way position side) the engine and risk
//! suites fold through `on_event`; each suite passes its own venue.

use vike_model::events::{FillEvent, PositionSide};
use vike_order_sessions::test_support::key;

pub fn fill(
    venue: &str,
    order_client_id: &str,
    trade_id: &'static str,
    symbol: &str,
    side: i32,
    qty: f64,
    px: f64,
) -> FillEvent {
    FillEvent {
        trade_id: trade_id.into(),
        order_client_id: key(order_client_id),
        venue: vike_model::Venue::from_word(venue).expect("a venue word"),
        symbol: symbol.into(),
        side,
        last_qty: qty,
        last_price: px,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: "taker".into(),
        timestamp: 1,
        mark_price: None,
        position_side: PositionSide::Both,
    }
}
