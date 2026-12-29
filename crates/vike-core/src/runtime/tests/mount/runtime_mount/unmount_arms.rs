//! **The operator's stop disarms every conditional its mount armed, in either form** (`Command::UnmountStrategy`; door
//! spec §2c's point to confirm at code time: the stop's cancel does not reach an arm, so "both forms also disarm the
//! mount's arms, journaled as a disarm is today"; the owner's word of 2026-12-22 that his stop cancels every order of
//! the strategy, its core-emulated stops among them). An arm left behind fires as the mount's order after the mount is
//! gone (`keep`) or while the core closes its share (`close`). The not-active policy's own disarm (decision 0305's
//! verdict 8: only the opening arms) is `crates/vike-core/src/runtime/tests/mount/mount_policy.rs`'s.

use super::lifecycle::ten_thousand;
use super::*;
use vike_order_sessions::OrderSessions;

type Core = CoreThread<RecordingClient<OrderSessions>>;

/// The stops an [`Armer`] arms at its next `on_feed_status`, `(side, qty, trigger)` each, oldest first.
type Stops = Arc<TestMutex<Vec<(i32, f64, f64)>>>;

/// Places what [`ShareOrders`] holds (each a limit at 100, as [`Sharer`] does), then arms what [`Stops`] holds (each a
/// plain stop the core emulates for it).
struct Armer {
    orders: ShareOrders,
    stops: Stops,
}

impl Strategy<LiveBroker<'_>> for Armer {
    fn on_feed_status(&mut self, broker: &mut LiveBroker, _status: FeedStatus) {
        for (side, qty) in std::mem::take(&mut *self.orders.lock().unwrap()) {
            let limit = vike_model::OrderPlacement::Limit { price: 100.0 };
            OrderBroker::place(broker, SymbolId::OWN, "share", side, qty, limit, false);
        }
        for (side, qty, trigger) in std::mem::take(&mut *self.stops.lock().unwrap()) {
            broker.submit_stop(side, qty, trigger);
        }
    }
}

/// A core whose mount `rt-a` (slot 0) is long 3 at 100 by its own fill and holds two stops the core arms for it: an
/// OPENING buy of 1 at 120 (it adds to the long) and a PROTECTIVE sell of 3 at 90 (a covered reduce of the long). Stops
/// are judged on ticks (`CoreConfig::conditionals_on_ticks`), so one print crosses one.
fn armed_core() -> Core {
    let (orders, stops): (ShareOrders, Stops) = (share_orders(), Arc::default());
    let factory: StrategyFactory = {
        let (orders, stops) = (Arc::clone(&orders), Arc::clone(&stops));
        Box::new(move |_spec: &MountSpec| {
            let armer = Armer { orders: Arc::clone(&orders), stops: Arc::clone(&stops) };
            Ok((Box::new(armer), None))
        })
    };
    let config = CoreConfig {
        strategy_factory: Some(factory),
        conditionals_on_ticks: true,
        ..ten_thousand()
    };
    let mut core = core_with(config);
    core.dispatch(mount_command(spec("rt-a")));
    trade(&mut core, &orders, 1, 3.0, 100.0);
    stops.lock().unwrap().extend([(1, 1.0, 120.0), (-1, 3.0, 90.0)]);
    core.drive_strategy_feed_status(Venue::Sim, "BTCUSDT".into(), FeedStatus::Live);
    let arms: Vec<_> =
        core.cold.emulated.cond_engine.values().map(|a| (a.mount, a.reduce_only)).collect();
    assert_eq!(
        arms,
        [(Some(0), false); 2],
        "premise: two plain arms of the mount: {:?}",
        core.hot.recent
    );
    core
}

/// The operator's stop-and-close of mount `id`.
fn unmount_close_command(id: &str) -> Ingest {
    Ingest::Command(Command::UnmountStrategy {
        controller_id: id.to_string(),
        position: vike_model::UnmountPosition::Close,
    })
}

/// The orders sent from the `from`th on: `(side, qty, reduce_only, the mount that owns it)`.
fn sent_since(core: &Core, from: usize) -> Vec<(i32, f64, bool, Option<usize>)> {
    let sent = &core.hot.engine.client.submissions[from..];
    sent.iter()
        .map(|r| {
            let id = vike_order_sessions::test_support::name(r.order_client_id);
            (r.side, r.qty, r.reduce_only, core.mount_of_name(&id))
        })
        .collect()
}

/// The market crosses both stops: a print at 125 (the buy's trigger), then one at 85 (the sell's).
fn cross_both(core: &mut Core) {
    core.fire_conditionals_at_price("sim", "BTCUSDT", 125.0, 1);
    core.fire_conditionals_at_price("sim", "BTCUSDT", 85.0, 2);
}

/// **A plain unmount (stop, keep the position) disarms its mount's arms**: the slot is a tombstone and its share is
/// parked, so neither stop may fire afterwards as the mount's order: not the opening buy, and not the protective sell,
/// which would close the parked share as a strategy no one runs.
#[test]
fn a_plain_unmount_disarms_its_mounts_arms_so_none_fires_for_the_dead_mount() {
    let mut core = armed_core();
    core.dispatch(unmount_command("rt-a"));
    assert!(core.hot.mounts[0].is_none(), "premise: unmounted, its share parked");

    let out = core.hot.engine.client.submissions.len();
    cross_both(&mut core);
    assert_eq!(sent_since(&core, out), [], "no order goes out for a mount no strategy runs");
    assert!(
        core.cold.emulated.cond_engine.is_empty(),
        "both arms are disarmed: {:?}",
        core.cold.emulated.cond_engine
    );
}

/// **A stop-and-close disarms its mount's arms before its close goes out**: the close of the share is the only order;
/// the opening buy must not grow the share the core is closing, and the protective sell must not stack a second close
/// beside it (which, past the close in flight, would open the other side).
#[test]
fn a_stop_and_close_disarms_its_mounts_arms_and_only_its_close_goes_out() {
    let mut core = armed_core();
    let out = core.hot.engine.client.submissions.len();
    core.dispatch(unmount_close_command("rt-a"));
    assert_eq!(sent_since(&core, out), [(-1, 3.0, true, Some(0))], "the close of its share, alone");

    let out = core.hot.engine.client.submissions.len();
    cross_both(&mut core);
    assert_eq!(sent_since(&core, out), [], "nothing more goes out for a closing mount");
    assert!(
        core.cold.emulated.cond_engine.is_empty(),
        "both arms are disarmed: {:?}",
        core.cold.emulated.cond_engine
    );
}
