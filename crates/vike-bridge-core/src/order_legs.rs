//! **One engine order resting as N venue legs: the part every venue reads the same way.** A hedging venue binds an exit to
//! ONE trade or position per venue order, so an exit that spans several rests as several venue orders under the ONE order
//! the engine placed (`crates/bridges/fxcm/src/execution/exit/group.rs`'s `ExitGroup`,
//! `crates/bridges/ctrader/src/execution/exit_legs.rs`'s `ExitLegs`). The engine's FSM takes `OrderFilled` once, so each
//! bridge folds its legs' events into the order's one lifecycle, and two pieces of that fold are the same on every venue:
//!
//! * [`leg_fill`]: a leg's fill is the order's `OrderFilled` only when it is the order's LAST, else `OrderPartiallyFilled`.
//!   A replayed fill of a leg already counted is never the last, so it is a partial fill again.
//! * [`narrowed`]: a leg that ends unfilled while others rest tells the engine `OrderModified` with the size the venue
//!   still backs, so the engine never counts a cover the venue no longer holds.
//!
//! What the venues do differently by design stays in each bridge: when the accept comes (fxcm once, at placement; cTrader
//! per leg), a modify of the order (fxcm moves its legs, cTrader refuses), a restore after a restart (fxcm), a leg ended
//! before the accept or gone in a reconnect (cTrader), a venue's cut of a leg's size (fxcm tells it at once), and which
//! fill IS the last. The legs themselves are planned by [`crate::oldest_first`].

use vike_model::events::{Event, OrderFilled, OrderModified, OrderPartiallyFilled};
use vike_model::orders::client_id::OrderIdKey;

/// A leg's `OrderFilled`, already in the order's name, as the ORDER's event: itself when `last` (no leg is left resting),
/// else the same fill as `OrderPartiallyFilled`. The bridge decides `last`; a leg's replayed fill is never it.
pub fn leg_fill(filled: OrderFilled, last: bool) -> Event {
    if last {
        return Event::OrderFilled(filled);
    }
    Event::OrderPartiallyFilled(OrderPartiallyFilled {
        order_client_id: filled.order_client_id,
        fill: filled.fill,
        timestamp: filled.timestamp,
    })
}

/// The order `order_client_id` narrowed to `backed`, the size the venue still backs (what its legs filled plus what still
/// rests). Only the size moves.
pub fn narrowed(order_client_id: OrderIdKey, backed: f64, timestamp: i64) -> Event {
    Event::OrderModified(OrderModified {
        order_client_id,
        venue_order_id: None,
        new_qty: Some(backed),
        new_price: None,
        new_trigger_price: None,
        timestamp,
    })
}

#[path = "order_legs_tests.rs"]
#[cfg(test)]
mod order_legs_tests;
