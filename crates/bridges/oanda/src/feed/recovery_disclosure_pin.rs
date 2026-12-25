//! **The bars lane must rewrite its healthy string on RECOVERY, not only at seed time** — the
//! oanda half of the 2026-09-10 feed-health latch.
//!
//! The defect this held was STRICTLY WORSE than bybit's: the old bar thread's healthy write sat inside
//! `if !seeded`, so after one failed poll wrote its error — stated `Error` — every LATER SUCCESSFUL poll
//! rewrote nothing. Permanent, with no session boundary to hang a cure on, on a status line shared
//! last-writer-wins with the quote lane.
//!
//! The poll now IS a session: the one market-data engine's polled route rides the shared market driver
//! (`vike_bridge_core::websocket_session::market`'s `run_market_on`), a failed poll ends the session and the
//! poll after the backoff opens the next, whose first frame the driver says `Live` and the session client
//! writes as the healthy line (`vike_bridge_core::data_client::bus::client`'s `DataClientBusLane`). This pin
//! holds that BEHAVIOUR, the string AND its state, through the real engine and a loopback candles host: a
//! seed, a failure and a recovery (`crates/vike-ops/tests/venues/feed_success_disclosure_gate.rs`'s call-site
//! scan sees the driver's entry points, not this venue's words).

use super::feed_tests::bars_rig;
use vike_bridge_core::data_client::bus::testing::wait_until;
use vike_model::feed_status::DataClientConnectionState;

/// **A failed candle poll after the seed is stated `Error`, and the poll that RECOVERS states the healthy line
/// `Connected`**: the seed writes the healthy line once; the failed poll ends its session in its words; the poll after
/// the backoff is a new session whose first frame writes the healthy line again, the write that latched for good when
/// it was missing.
#[test]
fn a_recovered_poll_rewrites_the_healthy_status_string() {
    let rig = bars_rig(502);
    rig.first_poll();
    wait_until("the seed, stated Connected", || {
        rig.client.status().state == DataClientConnectionState::Connected
    });
    let live = rig.client.status();
    assert!(live.text.starts_with("LIVE"), "{live:?}");
    rig.failed_poll();
    wait_until("the failed poll, stated Error", || {
        rig.client.status().state == DataClientConnectionState::Error
    });
    let failed = rig.client.status();
    assert!(failed.text.contains("EURUSD@1m") && failed.text.contains("502"), "{failed:?}");
    rig.recovered();
    wait_until("the recovering poll, stated Connected", || rig.client.status() == live);
    rig.server.release();
}
