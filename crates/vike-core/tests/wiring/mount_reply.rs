//! `Ingest::MountReply`, the door a SANDBOXED strategy's answer comes in by (decision 0273 item 3, plan 2b
//! F5): the intents are applied as the named mount's own orders, through the one drain, and a reply for a
//! mount that is gone, or a parcel of another type, applies nothing and says so.

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use vike_model::Venue;
use vike_order_sessions::OrderSessions;

use vike_core::testkit::mount_of;
use vike_core::{CoreConfig, LiveBroker, MountReplyIntents, spawn_core};
use vike_execution::testing::RecordingClient;
use vike_execution::{Account, BalanceMode, Engine, MountReply};
use vike_model::SymbolId;
use vike_model::{OrderBroker, OrderPlacement, RiskLimits, Strategy};
use vike_risk::RiskGate;

/// A strategy that does nothing in the core: its orders come only through the door.
struct Silent;

impl Strategy<LiveBroker<'_>> for Silent {}

fn run(replies: Vec<MountReply>) -> Arc<vike_execution::CoreSnapshot> {
    let t = Arc::new(AtomicI64::new(0));
    let config = CoreConfig {
        seed_cash: 1_000_000.0,
        clock: Box::new(move || t.fetch_add(1, Ordering::Relaxed)),
        strategy: Some(mount_of(vike_model::Venue::Binance, "BTCUSDT", "1m", Box::new(Silent))),
        ..CoreConfig::default()
    };
    let mut engine = Engine::new(
        Account::new(1.0, Venue::Binance, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        RecordingClient::<OrderSessions>::default(),
        Venue::Binance,
        "BTCUSDT",
    );
    engine.share_sessions(vike_order_sessions::test_support::table());
    let handle = spawn_core(engine, config);
    let cell = handle.snapshot_cell();
    for reply in replies {
        handle.event_sender().mount_reply(reply).unwrap();
    }
    handle.shutdown_and_join();
    Arc::clone(&cell.load())
}

fn bid(mount_id: &str, applied: &Arc<std::sync::atomic::AtomicUsize>) -> MountReply {
    let applied = Arc::clone(applied);
    let apply = MountReplyIntents {
        write: Box::new(|b: &mut LiveBroker| {
            b.place(SymbolId::OWN, "bid", 1, 2.0, OrderPlacement::Limit { price: 99.0 }, false);
            None
        }),
        applied: Box::new(move || {
            applied.fetch_add(1, Ordering::SeqCst);
        }),
    };
    MountReply {
        mount_id: mount_id.into(),
        now: 5,
        on_bar: false,
        strategy_now: 5,
        apply: Box::new(apply),
    }
}

#[test]
fn a_reply_is_applied_as_the_mounts_own_order() {
    let applied = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let snap = run(vec![bid("binance__BTCUSDT__1m", &applied)]);
    let orders: Vec<_> = snap.orders.iter().map(|o| (o.symbol.as_str(), o.side, o.qty)).collect();
    assert_eq!(orders, vec![("BTCUSDT", 1, 2.0)], "the placed bid reached the engine");
    assert_eq!(applied.load(Ordering::SeqCst), 1, "the sender is told the reply was applied");
}

#[test]
fn a_reply_for_no_live_mount_or_of_another_type_applies_nothing() {
    let wrong = MountReply {
        mount_id: "binance__BTCUSDT__1m".into(),
        now: 5,
        on_bar: false,
        strategy_now: 5,
        apply: Box::new(7_u8),
    };
    let applied = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let snap = run(vec![bid("binance__ETHUSDT__1m", &applied), wrong]);
    assert_eq!(
        applied.load(Ordering::SeqCst),
        0,
        "nothing was applied, so nothing is acknowledged"
    );
    assert!(snap.orders.is_empty(), "nothing was applied: {:?}", snap.orders);
    use vike_core::runtime::NoteCoreStrategyDrive::{ReplyNoMount, ReplyWrongParcel};
    let (gone, wrong) = (
        ReplyNoMount { mount: "binance__ETHUSDT__1m".into() },
        ReplyWrongParcel { mount: "binance__BTCUSDT__1m".into() },
    );
    let said =
        vike_execution::testing::said_notes_in(&snap, &[gone.id().word(), wrong.id().word()]);
    assert_eq!(said, [gone.error_code(), wrong.error_code()], "{:?}", snap.recent_events);
}
