//! A sandboxed mount's MINT GATE on the live core (`crate::MintGate`, decision 0313 as amended 2026-12-21): while one
//! event of the mount is in flight the core mints no id for it, so a rebalance's child waits and takes the id above
//! the reply's; a mount with no gate mints at once; a gate opened with no reply (the child's restart) lets the next
//! pass mint; and a restore raises a counter only at its own mount's install, never under another mount's reply.

use std::sync::atomic::{AtomicBool, Ordering};

use super::*;
use crate::MintGate;
use vike_execution::AccountChange;
use vike_model::MountId;

/// A desk whose mount `rb` is gated by `gate` (inside its `StrategyMounted`, as its host hands a sandboxed mount in).
fn gated(gate: &Arc<MintGate>) -> Desk {
    let mut d = desk(10_000.0, false, CoreConfig::default());
    d.c.hot.mounts[0].as_mut().expect("rb is mounted").strategy.gate_with(Arc::clone(gate));
    d
}

/// A reply of mount `mount` to one hook, as its supervisor hands it: `write` into the mount's broker, answering the
/// tell `told` (called once its own consequences are delivered, when a turn runs), `applied` once the core applied it.
fn reply(
    mount: &str,
    write: impl FnOnce(&mut LiveBroker) + Send + 'static,
    told: impl FnOnce() + Send + 'static,
    applied: impl FnOnce() + Send + 'static,
) -> Ingest {
    let apply = crate::runtime::MountReplyIntents {
        write: Box::new(move |b: &mut LiveBroker| {
            write(b);
            Some(Box::new(told) as Box<dyn FnOnce()>)
        }),
        applied: Box::new(applied),
    };
    Ingest::MountReply(Box::new(vike_execution::MountReply {
        mount_id: MountId::new(mount),
        now: 0,
        on_bar: false,
        strategy_now: 0,
        apply: Box::new(apply),
    }))
}

/// **A rebalance's child waits while its mount's event is in flight, and takes the id above the reply's**: the ask
/// (id 1) is in the book, the mount's next event is sent (the gate shut), so no boundary mints; the reply places 2 and
/// asks a rebalance the drain refuses (3), and the child is minted 4 in that reply's apply, AFTER the reply's own
/// consequences are delivered (3's refusal heard) and told (what the turn delivers queues behind the mount's hooks, not
/// ahead as a consequence) and BEFORE its ack (whose next event shuts the gate again at once), so no id is ever the
/// reply's and the child's both.
#[test]
fn a_rebalance_child_waits_while_its_mounts_reply_is_in_flight_and_takes_the_id_above_the_replys() {
    let gate = Arc::new(MintGate::new());
    let mut d = gated(&gate);
    d.rebalance("rb", &[(ETH, 0.01)]);
    assert_eq!(d.sid("rb"), id(1), "the ask's own id, its hook's");
    gate.shut();
    d.boundary();
    d.boundary();
    assert!(d.sent().is_empty(), "no child while the reply is in flight: {:?}", d.sent());
    assert_eq!(d.c.hot.mount_order_ids[0].last(), Some(id(1)), "no id taken");

    let lined_up = Arc::new(AtomicBool::new(false));
    let (lined, opener, next) = (Arc::clone(&lined_up), Arc::clone(&gate), Arc::clone(&gate));
    let write = move |b: &mut LiveBroker| {
        lined.store(b.order_ids().next_is(id(2)), Ordering::SeqCst);
        OrderBroker::place(b, SymbolId::OWN, "reply", 1, 0.1, OrderPlacement::Market, false);
        // a leg named twice: refused at the drain, its `Denied` one of the reply's own deliveries
        let broken = legs_of(b, &[(BTC, 0.1), (BTC, 0.2)]);
        b.rebalance("broken", &broken, RebalanceOptions::default());
        b.spend_order_ids_through(id(3));
        // the supervisor's, once the reply's ids are spent
        opener.open();
    };
    // what the child's turn delivers is no consequence of the reply: told over AFTER the reply's own deliveries and
    // before the turn is GRANTED (the grant clears the wait), so before anything the turn delivers
    let told_before = Arc::new(AtomicBool::new(false));
    let heard_at_tell = Arc::new(Mutex::new(Vec::new()));
    let (before, teller) = (Arc::clone(&told_before), Arc::clone(&gate));
    let (at_tell, hearing) = (Arc::clone(&heard_at_tell), Arc::clone(&d.heard));
    let told = move || {
        before.store(teller.waited(), Ordering::SeqCst);
        *at_tell.lock().unwrap() =
            hearing.lock().unwrap().iter().map(|e| e.order_strategy_id).collect();
    };
    let _ = d.c.handle(reply("rb", write, told, move || next.shut()));
    assert!(lined_up.load(Ordering::SeqCst), "the reply's first id was the core's next");
    assert!(told_before.load(Ordering::SeqCst), "the reply's consequences told before the turn");
    assert!(
        heard_at_tell.lock().unwrap().contains(&Some(id(3))),
        "the reply's own refusal heard before the tell: {:?}",
        heard_at_tell.lock().unwrap()
    );
    assert_eq!(d.sid("ETHUSDT/rb"), id(4), "the child takes the id above the reply's");
    assert_eq!(d.sent(), vec![(BTC.into(), 1, 0.1, false), (ETH.into(), 1, 10.0, false)]);
    assert_eq!(gate.core_last(), Some(id(4)), "the floor of the mount's next event");
}

/// **A mount with no gate mints at once** (an in-process mount: one copy of its counter, no race).
#[test]
fn a_mount_with_no_gate_mints_at_once() {
    let mut d = desk(10_000.0, false, CoreConfig::default());
    d.rebalance("rb", &[(ETH, 0.01)]);
    d.boundary();
    assert_eq!(d.sid("ETHUSDT/rb"), id(2), "at the first boundary, as before");
    assert_eq!(d.sent(), vec![(ETH.into(), 1, 10.0, false)]);
}

/// **A reply that never comes leaves no child waiting**: the child hangs, its supervisor restarts it and opens the
/// gate with no reply of it (`Supervisor::run`), and the next boundary mints the child.
#[test]
fn a_gate_opened_with_no_reply_lets_the_next_boundary_mint() {
    let gate = Arc::new(MintGate::new());
    let mut d = gated(&gate);
    d.rebalance("rb", &[(ETH, 0.01)]);
    gate.shut();
    d.boundary();
    assert!(d.sent().is_empty(), "waits while the event is in flight");
    assert!(gate.open(), "the open owes the waiting core its turn");
    d.boundary();
    assert_eq!(d.sid("ETHUSDT/rb"), id(2));
    assert_eq!(gate.core_last(), Some(id(2)));
}

/// **A turn that panics after it minted leaves the floor at that id** (write-ahead, `MintGate::record`): the child is
/// minted 2 and its submit panics before the turn ends (the boundary's `run_guarded` catches it), yet the mount's next
/// event is sent with a floor at 2 or above, so the child never mints an id the core already took.
#[test]
fn a_turn_that_panics_after_it_minted_leaves_the_floor_at_that_id() {
    let gate = Arc::new(MintGate::new());
    let mut d = gated(&gate);
    d.rebalance("rb", &[(ETH, 0.01)]);
    d.c.hot.engine.client.panics_next_submit = true;
    d.boundary();
    assert!(d.sent().is_empty(), "the child's submit panicked: {:?}", d.sent());
    assert_eq!(d.c.hot.mount_order_ids[0].last(), Some(id(2)), "the child was minted 2");
    assert!(gate.core_last() >= Some(id(2)), "the next event's floor: {:?}", gate.core_last());
}

/// **No reply id is left unanswered across a restore's jump** (decision 0313 as amended 2026-12-21): a parked mount `a`
/// whose restored rebalance names ids 3 to 5 (and no ownership line) resumes above them at its OWN install, before its
/// first hook; the later install of mount `b`, whose ownership file names id 9, raises `b`'s counter alone. So a reply
/// of `a` in flight across `b`'s install, its ids minted above the floor `a`'s event was sent with, lines up with the
/// core's counter: none of its ids falls under a jump, where it would be answered nothing.
#[test]
fn no_reply_id_is_left_unanswered_across_a_restores_jump() {
    let parked = |name: &str| {
        let strategy = Rb { calls: Arc::default(), heard: Arc::default(), react: Arc::default() };
        let mut mount = crate::testkit::mount_of(V, BTC, "1m", Box::new(strategy));
        mount.controller_id = Some(name.to_string());
        mount
    };
    let child = |label: &str, n: u64| vike_execution::RebalanceChildRef {
        label: label.into(),
        reduce_only: true,
        order_client_id: vike_order_sessions::test_support::key(&format!("S-{n}")),
        id: Some(id(n)),
    };
    let restored = vike_journal::JournalSnapshotRebalance {
        mount_id: MountId::new("a"),
        label: "rb".into(),
        id: Some(id(3)),
        law: serde_json::Value::Null,
        children: vec![child("BTCUSDT/rb", 4), child("ETHUSDT/rb", 5)],
    };
    let config = CoreConfig {
        extra_mounts: vec![parked("a"), parked("b")],
        mounts_awaiting_strategy: vec![MountId::new("a"), MountId::new("b")],
        rebalances: vec![restored],
        ..CoreConfig::default()
    };
    let mut c = crate::runtime::test_support::core_with(config);
    c.cold.pending_owners.with(&mut c.rare, |t| {
        t.get_or_default(MountId::new("b")).ids_floor = Some(id(9));
    });
    let add = |c: &mut Core, name: &str| {
        let mounts = Box::new(vec![parked(name)]);
        c.apply_account_change(AccountChange::AddMounts { mounts }, 0);
    };

    add(&mut c, "a");
    let a = c.hot.mount_ids.position(MountId::new("a")).expect("a mounted");
    let floor = c.hot.mount_order_ids[a].last();
    assert_eq!(
        floor,
        Some(id(5)),
        "a resumes above its restored rebalance's ids at its own install"
    );
    // a's event is sent with that floor; its reply is in flight while b installs
    add(&mut c, "b");
    let b = c.hot.mount_ids.position(MountId::new("b")).expect("b mounted");
    assert_eq!(c.hot.mount_order_ids[b].last(), Some(id(9)), "b's restore raises b's counter");
    assert_eq!(c.hot.mount_order_ids[a].last(), floor, "and never a's");

    let lined_up = Arc::new(AtomicBool::new(false));
    let lined = Arc::clone(&lined_up);
    let write = move |b: &mut LiveBroker| {
        lined.store(b.order_ids().next_is(id(6)), Ordering::SeqCst);
        OrderBroker::place(b, SymbolId::OWN, "reply", 1, 0.1, OrderPlacement::Market, false);
    };
    let _ = c.handle(reply("a", write, || {}, || {}));
    assert!(lined_up.load(Ordering::SeqCst), "the reply's first id is the core's next");
    assert_eq!(c.hot.mount_order_ids[a].last(), Some(id(6)), "filed under the child's id");
}

/// **A parked mount takes its gate from the parcel that brings its strategy** (`add_mounts_hot`): the gate is born with
/// the strategy's proxy, so the boot's placeholder never holds one, and the slot holds the parcel's.
#[test]
fn a_parked_mount_takes_its_gate_from_the_parcel() {
    let parked = || {
        let strategy = Rb { calls: Arc::default(), heard: Arc::default(), react: Arc::default() };
        let mut mount = crate::testkit::mount_of(V, BTC, "1m", Box::new(strategy));
        mount.controller_id = Some("a".to_string());
        mount
    };
    let config = CoreConfig {
        extra_mounts: vec![parked()],
        mounts_awaiting_strategy: vec![MountId::new("a")],
        ..CoreConfig::default()
    };
    let mut c = crate::runtime::test_support::core_with(config);
    let gate = Arc::new(MintGate::new());
    let mut parcel = parked();
    parcel.strategy.gate_with(Arc::clone(&gate));
    let mounts = Box::new(vec![parcel]);
    c.apply_account_change(AccountChange::AddMounts { mounts }, 0);
    let a = c.hot.mount_ids.position(MountId::new("a")).expect("a mounted");
    let held = c.hot.mounts[a].as_ref().and_then(|m| m.strategy.mint_gate());
    assert!(held.is_some_and(|g| Arc::ptr_eq(g, &gate)), "the parcel's gate, in a's slot");
}
