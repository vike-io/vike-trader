//! The published read model names each order's owner (door spec §9 item 1, the per-owner closing law's readings): a
//! LIVE mount's order carries its mount, the operator's names none, every order its `reduce_only`, a position each live
//! mount's share; an unmount takes the mount off the next publish (the order windows' mount epoch). A history core
//! names no owner.

use super::*;
use crate::runtime::test_support::publish_now;
use vike_model::{MountId, OrderClientId};
use vike_order_sessions::OrderSessions;

/// The published row of `id`: its mount and its flag, `None` when no row names it.
fn owner_of(snap: &CoreSnapshot, id: &str) -> Option<(Option<MountId>, bool)> {
    snap.orders.iter().find(|o| o.order_client_id == key(id)).map(|o| (o.mount, o.reduce_only))
}

/// A runtime mount `rt-a`'s resting buy, part filled (0.4 of 1), and the operator's reduce-only sell `op-1` beside it:
/// the core and the mount's order's key.
fn a_mount_holding_a_share() -> (CoreThread<RecordingClient<OrderSessions>>, OrderClientId) {
    let step = Arc::new(TestMutex::new(Step::Quote));
    let fills = Arc::new(TestMutex::new(Vec::new()));
    let loaded = Arc::new(TestMutex::new(Vec::new()));
    let mut core = core_with(CoreConfig {
        seed_cash: 10_000.0,
        strategy_factory: Some(quoter_factory("RT", &step, &fills, None, &loaded)),
        ..CoreConfig::default()
    });
    core.dispatch(mount_command(spec("rt-a")));
    core.drive_strategy_feed_status(Venue::Sim, "BTCUSDT".into(), FeedStatus::Live);
    let mine = order_client_id_of(&core, 0);
    *step.lock().unwrap() = Step::Idle;
    core.hot.bus.publish(
        Event::Fill(order_client_id_fill(mine.as_str(), 1, 0.4, 100.0)),
        &mut core.hot.engine,
    );
    core.dispatch_applied_fills();
    assert_eq!(core.hot.mount_attribution[0].size, 0.4, "PREMISE: the mount holds 0.4");
    core.apply_intent(
        OrderIntent::Submit(Box::new(OrderRequest {
            order_client_id: key("op-1"),
            venue: Venue::Sim,
            symbol: "BTCUSDT".into(),
            side: -1,
            qty: 0.2,
            order_type: vike_model::OrderType::Limit,
            price: Some(120.0),
            reduce_only: true,
            ..Default::default()
        })),
        0,
    );
    (core, mine)
}

/// [`a_mount_holding_a_share`]: the mount's row names `rt_a`, the operator's names none and carries its flag, and the
/// position names the mount's 0.4. Once the strategy unmounts its order (cancel pending) is the operator's and the
/// position names no share.
#[test]
fn a_mounts_order_and_share_are_published_under_its_mount_until_it_unmounts() {
    let (mut core, mine) = a_mount_holding_a_share();
    let snap = publish_now(&mut core);
    let rt_a = MountId::new("rt_a");
    assert_eq!(owner_of(&snap, mine.as_str()), Some((Some(rt_a), false)), "{:?}", snap.orders);
    assert_eq!(
        owner_of(&snap, "op-1"),
        Some((None, true)),
        "the operator's order: {:?}",
        snap.orders
    );
    let shares: Vec<_> = snap.positions.iter().map(|p| p.shares.clone()).collect();
    assert_eq!(shares, vec![vec![(rt_a, 0.4)]], "{:?}", snap.positions);
    assert_eq!(
        snap.portfolio.venues[0].positions, snap.positions,
        "the primary's block says the same"
    );

    core.dispatch(unmount_command("rt-a"));
    let snap = publish_now(&mut core);
    assert_eq!(owner_of(&snap, mine.as_str()), Some((None, false)), "unmounted: {:?}", snap.orders);
    assert!(snap.positions.iter().all(|p| p.shares.is_empty()), "{:?}", snap.positions);
}

/// A history core names no owner (`CoreThread::names_owners`): [`a_mount_holding_a_share`] published by a core marked
/// as a history one (`CoreCold::history_rejections`, which `crate::history::CoreStepper::new` arms) carries no mount on
/// either order and no share on the position; the flag is still published.
#[test]
fn a_history_core_names_no_owner() {
    let (mut core, mine) = a_mount_holding_a_share();
    core.cold.history_rejections = Some(crate::history::HistoryRejections::default());
    let snap = publish_now(&mut core);
    assert_eq!(owner_of(&snap, mine.as_str()), Some((None, false)), "{:?}", snap.orders);
    assert_eq!(owner_of(&snap, "op-1"), Some((None, true)), "{:?}", snap.orders);
    assert!(!snap.positions.is_empty(), "PREMISE: the mount's 0.4 is a position");
    assert!(snap.positions.iter().all(|p| p.shares.is_empty()), "{:?}", snap.positions);
}

/// A node with no mount publishes no owner at all: every order's mount and every position's share list empty.
#[test]
fn a_node_with_no_mount_names_no_owner() {
    let mut core = core_with(CoreConfig { seed_cash: 10_000.0, ..CoreConfig::default() });
    core.apply_intent(
        OrderIntent::Submit(Box::new(OrderRequest {
            order_client_id: key("op-1"),
            venue: Venue::Sim,
            symbol: "BTCUSDT".into(),
            side: 1,
            qty: 1.0,
            order_type: vike_model::OrderType::Limit,
            price: Some(90.0),
            ..Default::default()
        })),
        0,
    );
    let snap = publish_now(&mut core);
    assert_eq!(owner_of(&snap, "op-1"), Some((None, false)), "{:?}", snap.orders);
}
