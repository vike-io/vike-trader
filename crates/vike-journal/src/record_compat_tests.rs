//! The version-compat contract per record: pre-vN frames read back, absent keys stay off the wire. Every journal here
//! is NAMED (`Journal::open_named`, the msgpack of formats 34..=38 this build reads and writes no more): these are the
//! bytes and the stamps the builds before the typed writer (format 39) wrote, and what this build reads them as.

use super::*;
use crate::format::HEADER;
use crate::frame::fnv1a32;
use crate::testutil::*;
use crate::{Journal, JournalFileConfig};
use vike_model::Venue;
use vike_model::orders::client_id::{OrderIdKey, with_order_table};
use vike_order_sessions::test_support::{key, keys, table};

/// One `Ingest::Event` carrying a balance snapshot, stamped or not.
fn account_state_ingest(route_key: Option<&str>) -> vike_execution::Ingest {
    vike_execution::Ingest::Event(vike_model::events::Event::AccountState(
        vike_model::events::AccountState {
            venue: Venue::Binance,
            balances: vec![(vike_model::Asset::USDT, 1234.5)],
            timestamp: 7,
            route_key: route_key.map(vike_execution::testing::account_key),
        },
    ))
}

/// The framed payload bytes of every record in `dir`'s single segment — what actually reaches
/// the disk, read back through the frame codec rather than re-derived from the types.
fn framed_payloads(dir: &std::path::Path) -> Vec<String> {
    let bytes = std::fs::read(segment_files(dir).remove(0)).unwrap();
    let mut out = Vec::new();
    let mut at = HEADER;
    loop {
        let len = u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
        if len == 0 {
            return out;
        }
        let payload = &bytes[at + 8..at + 8 + len];
        assert_eq!(
            fnv1a32(payload),
            u32::from_le_bytes(bytes[at + 4..at + 8].try_into().unwrap()),
            "the frame must checksum, or the bytes below are not the bytes written"
        );
        // The JSON a build before format 34 wrote for it: these tests read keys and an older reader's parse.
        out.push(payload_json(payload));
        at += 8 + len;
    }
}

#[path = "record_compat_tests/to_v16.rs"]
#[cfg(test)]
mod to_v16;

#[path = "record_compat_tests/v17_to_v21.rs"]
#[cfg(test)]
mod v17_to_v21;

#[path = "record_compat_tests/arms.rs"]
#[cfg(test)]
mod arms;

#[path = "record_compat_tests/events_and_legs.rs"]
#[cfg(test)]
mod events_and_legs;

#[path = "record_compat_tests/v24_on.rs"]
#[cfg(test)]
mod v24_on;
