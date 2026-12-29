//! A placed submit filed under its id, conditional fire/disarm, mass cancel, capability preflight, batch routing.

use super::*;
use vike_model::Venue;
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;

#[path = "conditionals_preflight/conditionals.rs"]
#[cfg(test)]
mod conditionals;

#[path = "conditionals_preflight/preflight.rs"]
#[cfg(test)]
mod preflight;

#[path = "conditionals_preflight/batch.rs"]
#[cfg(test)]
mod batch;

#[path = "conditionals_preflight/core_held_stop.rs"]
#[cfg(test)]
mod core_held_stop;

#[path = "conditionals_preflight/core_held_fire.rs"]
#[cfg(test)]
mod core_held_fire;

#[path = "conditionals_preflight/lane_order.rs"]
#[cfg(test)]
mod lane_order;

/// The errors the ring's `OrderRejected` twins carry, oldest first, the delivered events drained in first as `handle`
/// does: where a capability refusal says why (its line names only the order).
fn rejections(c: &mut CoreThread<RecordingClient<OrderSessions>>) -> Vec<vike_errors::ErrorCode> {
    c.drain_delivered();
    twin_errors(c, vike_model::events::EventKind::OrderRejected).into_iter().flatten().collect()
}

/// The capability row's refusal of the trigger kind `kind` on `venue` (`TRIGGER_UNSUPPORTED`).
fn trigger_refused(kind: &str, venue: &str) -> vike_errors::ErrorCode {
    let venue = vike_model::Venue::from_word(venue).expect("a venue");
    vike_venues::PreflightDeny::Trigger { kind: kind.into(), venue }.error_code()
}

/// The capability row's refusal of a reduce-only `kind` on `venue` (`REDUCE_ONLY_UNSUPPORTED`).
fn reduce_only_refused(kind: &str, venue: &str) -> vike_venues::PreflightDeny {
    let venue = vike_model::Venue::from_word(venue).expect("a venue");
    vike_venues::PreflightDeny::ReduceOnly { kind: kind.into(), venue }
}

/// How many arms rest across every book.
fn armed_count(c: &CoreThread<RecordingClient<OrderSessions>>) -> usize {
    c.cold.emulated.order_emulation_arms.values().map(|b| b.len()).sum()
}

fn venue_request(venue: &str, order_type: &str, tif: vike_model::TimeInForce) -> Box<OrderRequest> {
    Box::new(OrderRequest {
        order_client_id: key(&format!("pf-{venue}-{order_type}")),
        venue: vike_model::Venue::from_word(venue).expect("a venue word"),
        symbol: "X".into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::from_stored(order_type),
        price: Some(1.0),
        time_in_force: tif,
        ..Default::default()
    })
}

/// One leg on this core's own venue, carrying an OTO parent that has not filled, so the
/// single-submit arm must HOLD it rather than send it.
fn held_child_request(order_client_id: &str) -> OrderRequest {
    let mut r = *market_request(order_client_id);
    r.parent_order_id = Some(key("p-unfilled"));
    r
}

/// A core whose primary engine is `venue` (a ROSTER venue, so its capability row is enforced) on the
/// symbol `X`, holding `position` of it. `ticks` is the run profile's `guards.conditionals_on_ticks`.
fn held_core(
    venue: Venue,
    position: f64,
    ticks: bool,
) -> CoreThread<RecordingClient<OrderSessions>> {
    let mut c = core_of(
        engine_on(venue, "X", RecordingClient::<OrderSessions>::default()),
        Vec::new(),
        CoreConfig { conditionals_on_ticks: ticks, ..CoreConfig::default() },
    );
    if position != 0.0 {
        c.hot.engine.account.positions.insert(
            (vike_model::InstrumentKey::new(venue, "X"), vike_model::events::PositionSide::Both),
            vike_execution::PositionEntry {
                size: position,
                average_price: 100.0,
                ..Default::default()
            },
        );
    }
    c
}

/// The operator's `submit --type stop --trigger <px> [--reduce-only]`, as the core receives it.
fn stop_submit(venue: &str, side: i32, qty: f64, trigger: f64, reduce_only: bool) -> OrderIntent {
    OrderIntent::Submit(Box::new(stop_request(venue, side, qty, trigger, reduce_only)))
}

fn stop_request(venue: &str, side: i32, qty: f64, trigger: f64, reduce_only: bool) -> OrderRequest {
    OrderRequest {
        venue: vike_model::Venue::from_word(venue).expect("a venue word"),
        symbol: "X".into(),
        side,
        qty,
        order_type: vike_model::OrderType::Stop,
        trigger_price: Some(trigger),
        reduce_only,
        ..Default::default()
    }
}

/// The arm note of the core-held SELL stop `arm` of `qty` on `venue`'s `X` (`held_core`'s symbol) over a position of
/// `position`, armed by the operator under no id of their own: the row lacks `kind`, it fires `when` and sends
/// `sends`.
fn armed_note(
    arm: &str,
    (venue, qty, position): (Venue, f64, f64),
    kind: vike_model::OrderType,
    when: NoteCoreHeldStopTerm,
    sends: NoteCoreHeldStopTerm,
) -> NoteCoreHeldStopArm {
    let order = NoteCoreHeldStopTerm::Order { side: "SELL", qty, venue, symbol: "X".into() };
    NoteCoreHeldStopArm::Armed {
        arm: oid(arm),
        order: Box::new(order),
        when: Box::new(when),
        position,
        venue,
        what: Box::new(NoteCoreHeldStopTerm::LacksKind { kind }),
        sends: Box::new(sends),
        cancel: Box::new(NoteCoreHeldStopTerm::CancelById),
    }
}
