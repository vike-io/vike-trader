//! Safe-state entry, the stuck-order watchdog ladder, the in-flight confirm, the confirm command.

use super::*;
use vike_model::Venue;
use vike_order_sessions::test_support::key;

use crate::runtime::test_support::core_of;
use vike_execution::testing::engine_on;

#[path = "core_safe_state/watchdog_ladder.rs"]
#[cfg(test)]
mod watchdog_ladder;

#[path = "core_safe_state/inflight_confirm.rs"]
#[cfg(test)]
mod inflight_confirm;

#[path = "core_safe_state/trade_link.rs"]
#[cfg(test)]
mod trade_link;

#[path = "core_safe_state/price_only_ladder.rs"]
#[cfg(test)]
mod price_only_ladder;

fn link(route_key: &str, up: bool, at: i64) -> Ingest {
    Ingest::TradeLink(Box::new(vike_execution::TradeLinkUpdate {
        route_key: vike_execution::testing::account_key(route_key),
        venue: vike_model::Venue::Sim,
        up,
        at_timestamp_ms: at,
    }))
}
