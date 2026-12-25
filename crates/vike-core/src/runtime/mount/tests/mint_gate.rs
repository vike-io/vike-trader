//! [`MintGate`]'s protocol on its own: a turn is refused while an event is in flight and the core is noted waiting, the
//! open that ends that shut says so, an apply's open answers whether the core waits, a turn's end records the core's last
//! id, a shut waits out a turn in progress, and a turn's end that no shut waits for takes no lock.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use vike_model::OrderStrategyId;

use super::MintGate;

fn id(n: u64) -> Option<OrderStrategyId> {
    OrderStrategyId::new(n)
}

#[test]
fn an_open_gate_grants_a_turn_and_its_end_records_the_cores_last_id() {
    let gate = MintGate::new();
    assert_eq!(gate.core_last(), None);
    gate.turn().expect("an open gate grants a turn").end(id(3));
    assert_eq!(gate.core_last(), id(3));
    // a later turn that minted nothing never lowers it
    gate.turn().expect("still open").end(None);
    assert_eq!(gate.core_last(), id(3));
}

#[test]
fn a_shut_gate_refuses_the_turn_and_its_open_hands_the_waiting_core_its_turn() {
    let gate = MintGate::new();
    gate.shut();
    assert!(gate.turn().is_none(), "no turn while an event is in flight");
    assert!(!gate.waited(), "the core cannot take its turn before the open");
    assert!(gate.open(), "the open ends a shut the core waited at");
    assert!(gate.waited(), "the reply's apply finds the core waiting at an open gate");
    gate.turn().expect("the turn it waited for").end(id(5));
    assert!(!gate.waited(), "the turn taken, it waits no more");
    assert_eq!(gate.core_last(), id(5));
}

#[test]
fn an_open_the_core_never_waited_at_says_so() {
    let gate = MintGate::new();
    gate.shut();
    assert!(!gate.open(), "no turn refused: nothing is owed");
    assert!(!gate.open(), "an open gate opened again owes nothing");
}

#[test]
fn an_open_in_apply_answers_waited_from_its_own_word() {
    let gate = MintGate::new();
    gate.shut();
    assert!(!gate.open_in_apply(), "no turn refused: the core does not wait");
    gate.shut();
    assert!(gate.turn().is_none(), "no turn while an event is in flight");
    assert!(gate.open_in_apply(), "it opens the shut the core waited at");
    assert!(gate.waited(), "and the gate is open");
    assert!(gate.open_in_apply(), "a gate opened before a reply of no calls: the core still waits");
    gate.turn().expect("the turn it waited for").end(id(1));
    assert!(!gate.open_in_apply(), "the turn taken, it waits no more");
}

#[test]
fn a_shut_waits_out_a_turn_in_progress() {
    let gate = Arc::new(MintGate::new());
    let turn = gate.turn().expect("open");
    let shut = Arc::new(AtomicBool::new(false));
    let shutter = {
        let (gate, shut) = (Arc::clone(&gate), Arc::clone(&shut));
        std::thread::spawn(move || {
            gate.shut();
            shut.store(true, Ordering::SeqCst);
        })
    };
    std::thread::sleep(Duration::from_millis(100));
    assert!(!shut.load(Ordering::SeqCst), "the shut waits while the core mints");
    turn.end(id(2));
    shutter.join().expect("the shutter thread");
    assert!(shut.load(Ordering::SeqCst));
    assert!(gate.turn().is_none(), "shut once the turn ended");
}

#[test]
fn a_turns_end_with_no_shut_waiting_takes_no_lock() {
    let gate = Arc::new(MintGate::new());
    let held = gate.turn_lock.lock().expect("the gate's lock");
    let (done, ended) = std::sync::mpsc::channel();
    let ender = {
        let gate = Arc::clone(&gate);
        std::thread::spawn(move || {
            gate.turn().expect("open").end(id(1));
            done.send(()).expect("the test waits");
        })
    };
    ended
        .recv_timeout(Duration::from_secs(5))
        .expect("the turn's end waited on the lock no shut held");
    drop(held);
    ender.join().expect("the ender thread");
    assert_eq!(gate.core_last(), id(1));
}
