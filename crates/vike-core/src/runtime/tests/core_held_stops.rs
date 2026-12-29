//! The hygiene of an operator's CORE-HELD reduce-only stop (`core_held.rs`): a RESTORED stop is HELD until its
//! account's first reconcile pass, a stop whose position went away is CLEARED, a stop whose close failed is
//! RE-ARMED, and the armed stops are LISTED. White-box, like `nothing_to_reduce_tests` (the stores and the
//! sweep are private to `runtime`), through the real arm (`apply_intent`), the real tick path
//! (`fire_conditionals_at_price`), the real pass (`reconcile_reports`) and the real timer arm
//! (`drive_due_timers`).
//!
//! What each test pins:
//!
//! * a restored stop that a tick crosses before its account's first pass fires NOTHING and stays armed, says so
//!   ONCE, is listed `held`, and fires the moment THAT account's pass lands (another account's pass releases
//!   nothing), whether or not the price is still through it, or nothing when the pass shows its position gone
//!   (decision 0199, ruling Б of 2026-12-09); a trailing, an adjustable and an activation arm are judged on the held
//!   prices and fire their first held crossing; a closed bar's crossing is not caught up; the hold LAPSES when no
//!   pass comes, and its crossing fires then; a stop the operator arms after the restart is not held;
//! * a covered stop is cleared when its position goes flat or flips, a stop armed on a flat book waits for its
//!   position, a part-closed position keeps its stop, a stopped account's stop is left alone;
//! * a stop that crosses while its account's trade link is down is held with its crossing and fires the moment the
//!   link is up, whether or not the price is still through it; that hold never lapses, and a restored stop's still does;
//! * a fired stop whose close was refused or part-filled is armed again (at its own trigger, for what is left),
//!   at most `MAX_STOP_REARMS` times, and not after the operator emptied the book; the watch of fired stops keeps
//!   the newest `FIRED_STOPS_MAX` in the order they fired, through a cancel from its middle and the sweep;
//! * the listing carries the core-held stops and nothing else;
//! * the sweep is a timer arm of the stuck-order clock.

use super::*;
use std::time::Duration;
use vike_execution::PositionEntry;
use vike_execution::testing::RecordingClient;
use vike_model::OrderIntent;
use vike_model::Venue;
use vike_model::events::PositionSide;
use vike_model::{OrderRequest, OrderStatus, OrderType};
use vike_order_sessions::OrderSessions;

use crate::runtime::cold::core_held::MAX_STOP_REARMS;
use crate::runtime::test_support::{core_of, said_notes};
use vike_execution::testing::engine_on;
use vike_venues::venue_restore::RESTORED_STOP_HOLD_MS;

type Core = CoreThread<RecordingClient<OrderSessions>>;

/// A venue whose row has no reduce-only stop, so the operator's stop is held by the core.
const V: Venue = Venue::Polymarket;
const SYM: &str = "X";

fn set_position(c: &mut Core, index: usize, size: f64) {
    let key = (vike_model::InstrumentKey::new(V, SYM), PositionSide::Both);
    let book = &mut c.engine_mut(index).account.positions;
    if size == 0.0 {
        book.shift_remove(&key);
    } else {
        book.insert(key, PositionEntry { size, average_price: 100.0, ..Default::default() });
    }
}

/// One account holding `position` of `X`.
fn core(position: f64) -> Core {
    let mut c = core_of(
        engine_on(V, SYM, RecordingClient::<OrderSessions>::default()),
        Vec::new(),
        CoreConfig::default(),
    );
    set_position(&mut c, 0, position);
    c
}

/// The journaled arm of a core-held stop (what a `Snapshot` or a crash tail carries): SELL `qty` below `trigger`.
fn snap_arm(
    id: &str,
    route_key: Option<&str>,
    qty: f64,
    trigger: f64,
) -> vike_journal::JournalSnapshotOrderEmulationArm {
    vike_journal::JournalSnapshotOrderEmulationArm {
        arm_id: vike_order_sessions::test_support::key(id),
        terms: vike_journal::OrderEmulationRecord {
            venue: V,
            symbol: SYM.into(),
            side: -1,
            qty,
            price: Some(trigger),
            trail: None,
            extreme: None,
            trigger_by: None,
            reduce_only: true,
            kind_terms: None,
            order_client_id: None,
        },
        route_key: route_key.map(vike_execution::testing::account_key),
        mount_id: None,
    }
}

/// A single-account core that RESTORED the arms, holding `position`.
fn restored(arms: Vec<vike_journal::JournalSnapshotOrderEmulationArm>, position: f64) -> Core {
    let mut c = core_of(
        engine_on(V, SYM, RecordingClient::<OrderSessions>::default()),
        Vec::new(),
        CoreConfig { order_emulation_arms: arms, ..CoreConfig::default() },
    );
    set_position(&mut c, 0, position);
    c
}

/// The operator's `submit polymarket X sell <qty> --type stop --trigger <trigger> --reduce-only`; the arm id.
fn arm(c: &mut Core, qty: f64, trigger: f64, now: i64) -> String {
    let before: std::collections::HashSet<String> = c.armed_ids().into_iter().collect();
    c.apply_intent(
        OrderIntent::Submit(Box::new(OrderRequest {
            venue: V,
            symbol: SYM.into(),
            side: -1,
            qty,
            order_type: OrderType::Stop,
            trigger_price: Some(trigger),
            reduce_only: true,
            ..Default::default()
        })),
        now,
    );
    c.armed_ids().into_iter().find(|k| !before.contains(k)).expect("the stop was armed")
}

fn armed(c: &Core) -> usize {
    c.cold.emulated.order_emulation_arms.values().map(|b| b.len()).sum()
}

fn tick(c: &mut Core, px: f64, ts: i64) {
    c.fire_conditionals_at_price(V.word(), SYM, px, ts);
}

/// How many notes of the core-held stop id `id` `c` said.
fn says(c: &Core, id: NoteCoreHeldStopId) -> usize {
    crate::runtime::test_support::said_note(c, id.word()).len()
}

/// How many notes `c` said that a restored stop's hold LAPSED: one stop's at its crossing, or the sweep's.
fn lapsed(c: &Core) -> usize {
    says(c, NoteCoreHeldStopId::HoldLapsed) + says(c, NoteCoreHeldStopId::HoldsLapsed)
}

fn sent(c: &Core) -> usize {
    c.hot.engine.client.submissions.len()
}

/// One pass of the venue's account `route_key` (`None` = the sole account), empty under `quarantine`.
fn pass(route_key: Option<&str>) -> ReconcileReports {
    ReconcileReports {
        venue: V,
        since: 0,
        orders: Vec::new(),
        fills: Vec::new(),
        positions: Vec::new(),
        policy: vike_execution::recon::ReconcilePolicy {
            default: vike_execution::recon::ReconcileMode::Quarantine,
            ..Default::default()
        },
        balance: None,
        generate_missing_orders: false,
        reconcile_balance: false,
        balance_tol: vike_execution::recon::ReconcileBalanceTolerance::default(),
        route_key: route_key.map(vike_execution::testing::account_key),
        admitted_symbols: None,
        lists_trigger_orders: false,
        fetch_started_ms: None,
        balance_read_ms: None,
        balance_failed: false,
    }
}

/// A journaled PLAIN arm (no `reduce_only`): `side` `qty` crossing `trigger`, with no route key and no mount, as an
/// operator's arm on a single-account box comes back (so with no side record: its fire takes the payload route).
fn plain_arm(
    id: &str,
    side: i32,
    qty: f64,
    trigger: f64,
) -> vike_journal::JournalSnapshotOrderEmulationArm {
    let mut arm = snap_arm(id, None, qty, trigger);
    (arm.terms.side, arm.terms.reduce_only) = (side, false);
    arm
}

#[path = "core_held_stops/replay_core.rs"]
#[cfg(test)]
mod replay_core;

#[path = "core_held_stops/held_until_pass.rs"]
#[cfg(test)]
mod held_until_pass;

#[path = "core_held_stops/held_crossing.rs"]
#[cfg(test)]
mod held_crossing;

#[path = "core_held_stops/cleared.rs"]
#[cfg(test)]
mod cleared;

#[path = "core_held_stops/re_armed.rs"]
#[cfg(test)]
mod re_armed;

#[path = "core_held_stops/listing_clock_grid.rs"]
#[cfg(test)]
mod listing_clock_grid;

#[path = "core_held_stops/restored_opening.rs"]
#[cfg(test)]
mod restored_opening;

#[path = "core_held_stops/trade_link_hold.rs"]
#[cfg(test)]
mod trade_link_hold;
