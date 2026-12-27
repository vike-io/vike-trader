use std::sync::Arc;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use super::{BACKTESTHUB_DIAL_SLOTS, DialSlots, RefusalDialSlotId};
use crate::call::HubCallError;
use crate::plane::Plane;
use vike_utility::errors::FailureOutcome;

/// **The ninth dial waits, and takes the slot the moment one frees**: eight slots held, a ninth taker parks until one
/// connection drops, then holds it. The backtesthub's slots are a count of their own.
#[test]
fn the_ninth_dial_waits_and_takes_the_slot_that_frees() {
    let slots = Arc::new(DialSlots::new(8).waiting_at_most(Duration::from_secs(30)));
    let mut held: Vec<_> = (0..8).map(|_| slots.take(Plane::Data).unwrap()).collect();
    assert_eq!(slots.held(Plane::Data), 8);
    let backtest = slots.take(Plane::Backtest).expect("the backtesthub's slots are its own");
    assert_eq!(slots.held(Plane::Backtest), 1);
    let (sent, taken) = mpsc::channel();
    let waiter = {
        let slots = Arc::clone(&slots);
        thread::spawn(move || sent.send(slots.take(Plane::Data).map(drop)).unwrap())
    };
    assert!(
        taken.recv_timeout(Duration::from_millis(200)).is_err(),
        "a ninth dial must wait while eight are held"
    );
    drop(held.pop());
    taken.recv_timeout(Duration::from_secs(10)).expect("a freed slot wakes the waiter").unwrap();
    waiter.join().unwrap();
    assert_eq!(slots.held(Plane::Data), 7, "the waiter's own slot is back once its guard dropped");
    drop(backtest);
    assert_eq!(slots.held(Plane::Backtest), 0);
}

/// **Past the wait the dial is refused NOT NOW, under its id, and nothing is taken**: a caller asks again.
#[test]
fn a_dial_past_the_wait_is_refused_not_now_and_takes_nothing() {
    let slots = Arc::new(DialSlots::new(1).waiting_at_most(Duration::from_millis(50)));
    let _held = slots.take(Plane::Data).unwrap();
    let err = slots.take(Plane::Data).unwrap_err();
    assert_eq!(err.failure_outcome(), FailureOutcome::NotNow);
    let HubCallError::NotNow { id: Some(id), text, .. } = &err else { panic!("{err:?}") };
    assert_eq!(RefusalDialSlotId::from_word(id), Some(RefusalDialSlotId::Busy));
    assert_eq!(
        text,
        "all 1 connections to the datahub are in use and none freed within 50 ms: nothing was sent. Ask again shortly"
    );
    assert_eq!(slots.held(Plane::Data), 1);
    let backtest: Vec<_> =
        (0..BACKTESTHUB_DIAL_SLOTS).map(|_| slots.take(Plane::Backtest).unwrap()).collect();
    let err = slots.take(Plane::Backtest).unwrap_err();
    assert!(err.to_string().contains("connections to the backtesthub"), "{err}");
    drop(backtest);
}

/// **One user holds at most a quarter of a hub's slots**: user `a` at its share (two of eight) is refused NOT NOW under
/// the share's own id while user `b` still takes a slot; a waiter of `a` takes the slot `a` gives back, and a hub of
/// one slot still gives a user that one.
#[test]
fn a_user_at_its_share_is_refused_while_another_still_dials() {
    let slots = DialSlots::new(8).waiting_at_most(Duration::from_millis(50));
    let (a, b) = (slots.for_user("a"), slots.for_user("b"));
    let mut held: Vec<_> = (0..2).map(|_| a.take(Plane::Data).unwrap()).collect();
    let err = a.take(Plane::Data).unwrap_err();
    assert_eq!(err.failure_outcome(), FailureOutcome::NotNow);
    let HubCallError::NotNow { id: Some(id), text, .. } = &err else { panic!("{err:?}") };
    assert_eq!(RefusalDialSlotId::from_word(id), Some(RefusalDialSlotId::UserShare));
    assert!(text.contains("2 of the 8 connections to the datahub"), "{text}");
    assert_eq!(slots.held(Plane::Data), 2, "the refused dial took nothing");
    let _b = b.take(Plane::Data).expect("another user still dials");
    assert_eq!(slots.held(Plane::Data), 3);

    let a = Arc::new(slots.for_user("a").waiting_at_most(Duration::from_secs(30)));
    let (sent, taken) = mpsc::channel();
    let waiter = {
        let a = Arc::clone(&a);
        thread::spawn(move || sent.send(a.take(Plane::Data).map(drop)).unwrap())
    };
    assert!(taken.recv_timeout(Duration::from_millis(200)).is_err(), "a waits at its share");
    drop(held.pop());
    taken.recv_timeout(Duration::from_secs(10)).expect("a's freed slot wakes a's waiter").unwrap();
    waiter.join().unwrap();

    let one = DialSlots::new(1).for_user("a");
    drop(one.take(Plane::Data).expect("a share of one slot is that slot"));
}

/// **A panic that unwinds through a held slot returns it**: a session that dies mid-call costs the door no slot.
#[test]
fn a_panic_holding_a_slot_returns_it() {
    let slots = Arc::new(DialSlots::new(1).waiting_at_most(Duration::from_millis(50)));
    let panicked = {
        let slots = Arc::clone(&slots);
        thread::spawn(move || {
            let _slot = slots.take(Plane::Data).unwrap();
            panic!("a session dies holding its connection");
        })
        .join()
    };
    assert!(panicked.is_err());
    assert_eq!(slots.held(Plane::Data), 0);
    drop(slots.take(Plane::Data).expect("the dead session's slot is free again"));
}
