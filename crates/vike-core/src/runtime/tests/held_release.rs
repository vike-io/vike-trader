//! The HELD-FOR-RELEASE table (`held_release.rs`): an order with a `vike_model::OrderRelease` is accepted and
//! preflighted now, held off the venue and out of every registry, published as a held row, and sent through
//! one journaled `OrderOn` when its release holds at the boundary timer. White-box, on the real
//! `lower_submit` and `drive_due_timers`; the restart half is `tests/journal/held_release_restart.rs`.

use std::sync::{Arc, Mutex};
use vike_model::Venue;
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;

use super::*;
use vike_execution::testing::{RecordingClient, engine_on};
use vike_model::{
    AccountTier, OrderEvent, OrderRelease, OrderReleasePrice, OrderReleasePriceSide, OrderStatus,
    OrderType, TimeInForce,
};

use crate::runtime::cold::held_release::RELEASE_PRICE_POLL_MS;
use crate::runtime::test_support::{RARE_FLAGS, core_of};
use crate::runtime::unheld_cancel_tests::refusals_of;

type Core = CoreThread<RecordingClient<OrderSessions>>;

const SYM: &str = "X";
/// The accept instant every test submits at (the dispatch clock of a release is the wall clock, later).
const NOW: i64 = 1_000;
/// A `gtd` expiry far after any wall clock (2100-01-01).
const FAR: i64 = 4_102_444_800_000;

fn core_on(venue: Venue, tier: Option<AccountTier>) -> Core {
    let mut engine = engine_on(venue, SYM, RecordingClient::<OrderSessions>::default());
    if let Some(t) = tier {
        engine.set_tier(t);
    }
    core_of(engine, Vec::new(), CoreConfig::default())
}

fn at(t: i64) -> Option<OrderRelease> {
    Some(OrderRelease { at: t, price: None })
}

/// A limit BUY of 1 at 100 on `venue`, released at `release`.
fn limit(venue: &str, release: Option<OrderRelease>) -> OrderRequest {
    OrderRequest {
        venue: vike_model::Venue::from_word(venue).expect("a venue word"),
        symbol: SYM.into(),
        side: 1,
        qty: 1.0,
        order_type: OrderType::Limit,
        price: Some(100.0),
        release,
        ..Default::default()
    }
}

fn submit(c: &mut Core, req: OrderRequest) -> OrderClientId {
    c.apply_intent(OrderIntent::Submit(Box::new(req)), NOW).pop().expect("an order client id")
}

/// How many times `c` said `note`, its id and every param (`crate::runtime::test_support::said_times`).
fn said(c: &Core, note: NoteCoreHeldRelease) -> usize {
    crate::runtime::test_support::said_times(c, note.error_code())
}

/// The errors the ring's `OrderRejected` twins carry, the delivered events drained in first as `handle` does: where a
/// refusal at accept says why (its line names only the order).
fn rejections(c: &mut Core) -> Vec<vike_errors::ErrorCode> {
    c.drain_delivered();
    crate::runtime::test_support::twin_errors(c, vike_model::events::EventKind::OrderRejected)
        .into_iter()
        .flatten()
        .collect()
}

#[path = "held_release/list_legs.rs"]
#[cfg(test)]
mod list_legs;

#[path = "held_release/holding.rs"]
#[cfg(test)]
mod holding;

#[path = "held_release/conditions.rs"]
#[cfg(test)]
mod conditions;

#[path = "held_release/releasing.rs"]
#[cfg(test)]
mod releasing;

#[path = "held_release/restart_window.rs"]
#[cfg(test)]
mod restart_window;
