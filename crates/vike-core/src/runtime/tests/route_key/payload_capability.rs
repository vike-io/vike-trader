//! The doubly loaded payload venue (residual 2), and the real wire: venue-tagged fills.

use super::*;

use vike_model::Venue;
use vike_order_sessions::test_support::key;

#[path = "payload_capability/capabilities_row.rs"]
#[cfg(test)]
mod capabilities_row;

#[path = "payload_capability/wire_and_ring.rs"]
#[cfg(test)]
mod wire_and_ring;

#[path = "payload_capability/labelled_only_venue.rs"]
#[cfg(test)]
mod labelled_only_venue;

fn ring(key: &str) -> Option<vike_model::accounts::account_keys::AccountRef> {
    Some(vike_execution::testing::account_key(key))
}

/// A gateway event as the remote execution client's reader delivers it.
fn from_ring(event: Event, key: &str, seq: u64) -> Ingest {
    Ingest::GatewayEvent(Box::new(GatewayEvent {
        event,
        route_key: vike_execution::testing::account_key(key),
        cursor: EventRingCursor { gateway_epoch: 1, sequence: seq, timestamp_ms: 0 },
    }))
}

const BYBIT: Venue = Venue::Bybit;
