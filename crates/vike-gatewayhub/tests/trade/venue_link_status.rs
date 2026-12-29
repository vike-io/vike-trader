#![cfg(feature = "trade")]
//! **A venue path the bridge heals by itself is STATED by the status verb** (`TradeLane::venue_link`,
//! `TradeStatusReport::venue_link`), over a real loopback gatewayhub and the client crate's real `TradeLease`.
//!
//! What it pins: a lane that reports a path makes the status of a RUNNING adapter say up, then down with the
//! bridge's own words, then up again, each read live; a lane that reports none (every other venue, the trait's
//! default) leaves `venue_link` empty; and the report changes nothing else (the adapter stays up and no lease is
//! ended: this is a reading, not the IBKR link supervision of `tests/trade/ibkr_reconnect.rs`). The same verb states
//! the daemon's order table's foreign ids (`TradeStatusReport::foreign_ids`), read live too.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use vike_gatewayhub::server::limits::ServerConfig;
use vike_gatewayhub::testkit::gateway::TradeKit;
use vike_gatewayhub::testkit::trade::TradeLaneScript;
use vike_gatewayhub::trade::lane::VenueLinkReport;
use vike_gatewayhub_client::proto::{AdapterReply, VenueLinkWire};

use vike_gatewayhub::testkit::trade_rig;

use trade_rig::{open, rig_with, start_args};
use vike_log::poll::wait_until;

const WAIT: Duration = Duration::from_secs(8);

fn down(why: &str) -> VenueLinkWire {
    VenueLinkWire {
        up: false,
        why: why.to_string(),
        failed_restarts: 1,
        retry_in_ms: 10_000,
        ..VenueLinkWire::default()
    }
}

#[test]
fn a_reported_venue_path_is_stated_live_and_the_adapter_stays_up() {
    let now = Arc::new(Mutex::new(Some(VenueLinkWire::working())));
    let read = Arc::clone(&now);
    let report: VenueLinkReport =
        Arc::new(move || read.lock().unwrap_or_else(PoisonError::into_inner).clone());
    let lane = TradeLaneScript::new(&["binance"]).with_venue_link("binance", report);
    let rig = rig_with(lane, ServerConfig::PRODUCTION, TradeKit::default());
    let (session, _core) = open(&rig, "tradehub-1");
    assert!(matches!(
        session.start_adapter(start_args()).expect("answered"),
        AdapterReply::Running { .. }
    ));

    let status = session.status().expect("status");
    assert_eq!(status.venue_link, Some(VenueLinkWire::working()), "up is stated, not left blank");

    *now.lock().unwrap_or_else(PoisonError::into_inner) = Some(down("JForex session disconnected"));
    let status = session.status().expect("status");
    assert_eq!(status.venue_link, Some(down("JForex session disconnected")));
    assert!(status.adapter_up, "a reading changes nothing: the adapter is still up");

    // A bridge that cannot vouch either way states nothing: not known, never up.
    *now.lock().unwrap_or_else(PoisonError::into_inner) = None;
    let status = session.status().expect("status");
    assert_eq!(status.venue_link, None, "an unknown path is no report");
    assert!(status.adapter_up);

    *now.lock().unwrap_or_else(PoisonError::into_inner) = Some(VenueLinkWire::working());
    assert!(
        wait_until(WAIT, || {
            session.status().is_ok_and(|s| s.venue_link == Some(VenueLinkWire::working()))
        }),
        "the report follows the bridge back up"
    );
}

#[test]
fn a_venue_that_reports_no_path_leaves_the_field_empty() {
    let rig =
        rig_with(TradeLaneScript::new(&["binance"]), ServerConfig::PRODUCTION, TradeKit::default());
    let (session, _core) = open(&rig, "tradehub-1");
    assert!(matches!(
        session.start_adapter(start_args()).expect("answered"),
        AdapterReply::Running { .. }
    ));
    let status = session.status().expect("status");
    assert_eq!(
        status.venue_link, None,
        "no report is not 'up': a reader asks no more of this lease"
    );
    assert!(status.adapter_up);
}

/// **The status states the daemon's order table's foreign ids, read live** (decision 0317's reopen condition made
/// measurable): the number is the table's own count, a new foreign id raises it by one, and the same id seen again
/// adds nothing.
#[test]
fn the_status_states_the_order_tables_foreign_ids_live() {
    let rig =
        rig_with(TradeLaneScript::new(&["binance"]), ServerConfig::PRODUCTION, TradeKit::default());
    let (session, _core) = open(&rig, "tradehub-1");
    assert!(matches!(
        session.start_adapter(start_args()).expect("answered"),
        AdapterReply::Running { .. }
    ));
    // the lane's table (`TradeLaneScript::new`), which the daemon serves every account from
    let table = vike_order_sessions::test_support::table();
    let stated = || session.status().expect("status").foreign_ids;
    let before = stated().expect("the daemon states the count");
    assert_eq!(Ok(before), u64::try_from(table.foreign_ids()), "the table's own count");
    table.parse("EXT-binance-hand-1");
    assert_eq!(stated(), Some(before + 1), "an outside order's id is one more");
    table.parse("EXT-binance-hand-1");
    assert_eq!(stated(), Some(before + 1), "the same id seen again is the same entry");
}
