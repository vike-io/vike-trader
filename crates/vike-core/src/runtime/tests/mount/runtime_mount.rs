//! RUNTIME strategy mount/unmount tests (split-plane B5) — the regression gates for the dynamic
//! slot machinery `Command::MountStrategy` / `Command::UnmountStrategy` drive:
//!
//! - a mount added AT RUNTIME trades, and its fills route to ITS attribution (ledger + `on_fill`);
//! - unmount CANCELS the mount's attributed resting orders (the spec's named safety decision) and
//!   SAVES its durable-state sidecar, and the slot tombstones (`None`, index never reused);
//! - a duplicate mount id is a REFUSAL note in recent-events, never the spawn-time panic;
//! - an unknown unmount id, an unknown venue and a factory-less core each refuse the same way;
//! - a mount on a symbol its fail-closed account does not trade is refused before its strategy is made;
//! - the `any_mount_*` inert-when-empty gates re-derive on mount AND unmount.
//!
//! White-box, in-crate like `multi_mount_tests` (`use super::*` re-exports the runtime module);
//! commands are driven through the REAL `dispatch(Ingest::Command(..))` path so the journaled-set
//! exclusion and the arm wiring are part of what is under test.

use super::*;
use crate::scratch::Scratch;
use std::sync::Mutex as TestMutex;
use vike_execution::MountSpec;
use vike_execution::testing::RecordingClient;
use vike_model::Venue;
use vike_model::events::{FillEvent, TradeId};
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;

// The runtime's shared white-box builders: a synchronous `CoreThread<RecordingClient>` over a
// caller-supplied config, and the order client id a mount's strategy submit was minted under.
use crate::runtime::test_support::{
    core_with, mount_refusals, order_client_id_of, param, said_note, said_notes, word_id,
};
use vike_model::SymbolId;

/// What the mounted test strategy does on the next `on_feed_status` dispatch (the
/// `multi_mount_tests::Step` idiom — feed-status fans out to every mount, so one driver call
/// exercises any mount without needing a bar series).
#[derive(Clone, Copy)]
pub(super) enum Step {
    /// place a limit labelled `"bid"` (the mount's id 1 on its first quote)
    Quote,
    /// do nothing
    Idle,
}

/// The runtime-mounted test strategy: quotes/idles per its shared `step` cell, records every
/// `on_fill` under its label, and round-trips durable state through `save_state`/`load_state` so
/// the unmount-saves / re-mount-loads contract is assertable.
struct RtQuoter {
    label: &'static str,
    step: Arc<TestMutex<Step>>,
    fills: Arc<TestMutex<Vec<(&'static str, f64)>>>,
    /// what `save_state` returns (`None` = nothing durable).
    state_out: Option<serde_json::Value>,
    /// every value `load_state` received, appended in call order.
    loaded: Arc<TestMutex<Vec<serde_json::Value>>>,
}

impl Strategy<LiveBroker<'_>> for RtQuoter {
    fn on_feed_status(&mut self, broker: &mut LiveBroker, _status: FeedStatus) {
        match *self.step.lock().unwrap() {
            Step::Quote => {
                let limit = vike_model::OrderPlacement::Limit { price: 100.0 };
                OrderBroker::place(broker, SymbolId::OWN, "bid", 1, 1.0, limit, false);
            }
            Step::Idle => {}
        }
    }

    fn on_fill(&mut self, _broker: &mut LiveBroker, fill: &Fill) {
        self.fills.lock().unwrap().push((self.label, fill.size));
    }

    fn save_state(&self) -> Option<vike_model::StrategyState> {
        self.state_out.as_ref().map(vike_model::StrategyState::from_json_value)
    }

    fn load_state(
        &mut self,
        v: &vike_model::StrategyState,
    ) -> Result<(), vike_model::StrategyStateRefusal> {
        self.loaded.lock().unwrap().push(v.to_json_value().expect("a state this test saved"));
        Ok(())
    }
}

/// Shared cells + a factory building an [`RtQuoter`] for every resolve — the composition-root
/// closure `CoreConfig::strategy_factory` models. Refuses a spec naming neither `name` nor `rhai`
/// so a refusal-path test has a real factory error to surface.
pub(super) fn quoter_factory(
    label: &'static str,
    step: &Arc<TestMutex<Step>>,
    fills: &Arc<TestMutex<Vec<(&'static str, f64)>>>,
    state_out: Option<serde_json::Value>,
    loaded: &Arc<TestMutex<Vec<serde_json::Value>>>,
) -> StrategyFactory {
    let (step, fills, loaded) = (Arc::clone(step), Arc::clone(fills), Arc::clone(loaded));
    Box::new(move |spec: &MountSpec| {
        if spec.name.is_none() && spec.rhai.is_none() {
            return Err("mount spec names neither `name` nor `rhai`".to_string());
        }
        let quoter = RtQuoter {
            label,
            step: Arc::clone(&step),
            fills: Arc::clone(&fills),
            state_out: state_out.clone(),
            loaded: Arc::clone(&loaded),
        };
        Ok((Box::new(quoter), None))
    })
}

/// A well-formed runtime mount spec on the test core's own engine/series.
pub(super) fn spec(controller_id: &str) -> MountSpec {
    MountSpec {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        interval: vike_marketdata::test_support::bar_interval("1m"),
        account: None,
        controller_id: Some(controller_id.to_string()),
        file: None,
        name: Some("test_quoter".into()),
        rhai: None,
        params: vike_model::params::Params::new(),
        order_client_id_code: None,
    }
}

pub(super) fn mount_command(s: MountSpec) -> Ingest {
    Ingest::Command(Command::MountStrategy(Box::new(s)))
}

pub(super) fn unmount_command(id: &str) -> Ingest {
    Ingest::Command(Command::UnmountStrategy {
        controller_id: id.to_string(),
        position: vike_model::UnmountPosition::Keep,
    })
}

/// A fill for `order_client_id` on (sim, BTCUSDT) — the `multi_mount_tests::order_client_id_fill` shape.
pub(super) fn order_client_id_fill(
    order_client_id: &str,
    side: i32,
    qty: f64,
    px: f64,
) -> FillEvent {
    FillEvent {
        trade_id: TradeId::prefixed("t-", format_args!("{order_client_id}-{side}-{px}")),
        order_client_id: key(order_client_id),
        venue: Venue::Sim,
        symbol: "BTCUSDT".into(),
        side,
        last_qty: qty,
        last_price: px,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: "taker".to_string().into(),
        timestamp: 0,
        mark_price: None,
        position_side: vike_model::events::PositionSide::Both,
    }
}

/// True when some recent-events line contains `needle`.
/// The mount notes `id` the core said, each as its `mount` param (the sanitized id), oldest first.
pub(super) fn said_mounts(
    core: &CoreThread<RecordingClient<OrderSessions>>,
    id: NoteCoreMountId,
) -> Vec<String> {
    said_note(core, id.word()).iter().map(|c| param(c, "mount")).collect()
}

/// The ids of the reasons the core refused mount `mid` with (`mount_refusals`), oldest first.
pub(super) fn refused_ids(
    core: &CoreThread<RecordingClient<OrderSessions>>,
    mid: &str,
) -> Vec<vike_errors::ErrorId> {
    mount_refusals(core, mid).iter().map(|c| c.id).collect()
}

/// The id number of the refusal `id`.
pub(super) fn reason(id: RefusalCoreMountId) -> vike_errors::ErrorId {
    word_id(id.word())
}

/// A state directory for one test, removed when the returned guard drops — on a failing run too,
/// which the hand-rolled `env::temp_dir()` path this replaced never did. `reserved`, because the
/// code under test creates the directory itself. Hold the guard for the whole test and hand the
/// core `dir.to_path_buf()`: `Scratch` is not `Clone`.
fn state_dir() -> Scratch {
    Scratch::reserved("vrt-mount")
}

/// The orders a [`Sharer`] places at its next `on_feed_status`, `(side, qty)` each, oldest first: a side of `0` panics
/// there instead (a hook's panic, decision 0302).
pub(super) type ShareOrders = Arc<TestMutex<Vec<(i32, f64)>>>;

/// The stop-keep tests' strategy: it places what [`ShareOrders`] holds, each a limit at 100 on its own symbol.
struct Sharer {
    orders: ShareOrders,
}

impl Strategy<LiveBroker<'_>> for Sharer {
    fn on_feed_status(&mut self, broker: &mut LiveBroker, _status: FeedStatus) {
        let orders = std::mem::take(&mut *self.orders.lock().unwrap());
        for (side, qty) in orders {
            assert_ne!(side, 0, "the share test's hook panic");
            let limit = vike_model::OrderPlacement::Limit { price: 100.0 };
            OrderBroker::place(broker, SymbolId::OWN, "share", side, qty, limit, false);
        }
    }
}

pub(super) fn share_orders() -> ShareOrders {
    Arc::new(TestMutex::new(Vec::new()))
}

/// A factory building a [`Sharer`] over `orders` for every spec.
pub(super) fn sharer_factory(orders: &ShareOrders) -> StrategyFactory {
    let orders = Arc::clone(orders);
    Box::new(move |_spec: &MountSpec| Ok((Box::new(Sharer { orders: Arc::clone(&orders) }), None)))
}

/// The mount behind `orders` places `side` `qty` (on `sim`/`BTCUSDT`): the order client id it was given.
pub(super) fn place(
    core: &mut CoreThread<RecordingClient<OrderSessions>>,
    orders: &ShareOrders,
    side: i32,
    qty: f64,
) -> OrderClientId {
    orders.lock().unwrap().push((side, qty));
    core.drive_strategy_feed_status(Venue::Sim, "BTCUSDT".into(), FeedStatus::Live);
    vike_order_sessions::test_support::name(
        core.hot.engine.client.submissions.last().expect("the mount placed").order_client_id,
    )
}

/// The venue fills `qty` of `order_client_id` at `px`, folded and delivered.
pub(super) fn fill_at(
    core: &mut CoreThread<RecordingClient<OrderSessions>>,
    order_client_id: &str,
    side: i32,
    qty: f64,
    px: f64,
) {
    core.hot.bus.publish(
        Event::Fill(order_client_id_fill(order_client_id, side, qty, px)),
        &mut core.hot.engine,
    );
    core.dispatch_applied_fills();
}

/// [`place`], then the venue fills all of it at `px`.
pub(super) fn trade(
    core: &mut CoreThread<RecordingClient<OrderSessions>>,
    orders: &ShareOrders,
    side: i32,
    qty: f64,
    px: f64,
) -> OrderClientId {
    let id = place(core, orders, side, qty);
    fill_at(core, id.as_str(), side, qty, px);
    id
}

/// The operator's ticket `id` (`side` `qty` on `sim`/`BTCUSDT`, a limit at `px`), filled whole at `px`: a hand trade.
pub(super) fn ticket(
    core: &mut CoreThread<RecordingClient<OrderSessions>>,
    id: &str,
    side: i32,
    qty: f64,
    px: f64,
) {
    let req = OrderRequest {
        venue: Venue::Sim,
        symbol: "BTCUSDT".into(),
        side,
        qty,
        order_type: vike_model::OrderType::Limit,
        price: Some(px),
        order_client_id: key(id),
        ..Default::default()
    };
    core.dispatch(Ingest::Command(Command::Order(OrderIntent::Submit(Box::new(req)))));
    fill_at(core, id, side, qty, px);
}

#[path = "runtime_mount/lifecycle.rs"]
#[cfg(test)]
mod lifecycle;

#[path = "runtime_mount/unmount_close.rs"]
#[cfg(test)]
mod unmount_close;

#[path = "runtime_mount/unmount_arms.rs"]
#[cfg(test)]
mod unmount_arms;

#[path = "runtime_mount/profile_stop.rs"]
#[cfg(test)]
mod profile_stop;

#[path = "runtime_mount/topology.rs"]
#[cfg(test)]
mod topology;

#[path = "runtime_mount/legs_and_inputs.rs"]
#[cfg(test)]
mod legs_and_inputs;

#[path = "runtime_mount/published_owner.rs"]
#[cfg(test)]
mod published_owner;

#[path = "runtime_mount/admission.rs"]
#[cfg(test)]
mod admission;
