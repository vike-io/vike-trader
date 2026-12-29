//! `OrderKeyIndex` against a plain list of pairs: the same answers under any walk, its windows never overlap and never
//! keep an empty end, and a FIFO memory's index stays one window.

use vike_model::orders::client_id::{OrderIdKey, OrderIdSuffix};
use vike_order_sessions::OrderSessions;

use super::*;

/// A v1 id of session `session` (8 hex) and number `n`: two sessions share numbers, so their keys chain in one slot.
fn key(sessions: &OrderSessions, session: &str, n: u64) -> OrderIdKey {
    sessions.parse(&format!("{session}{n}"))
}

/// xorshift64: a fixed walk, the same every run.
fn next(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}

#[test]
fn it_answers_what_a_list_of_pairs_answers_through_any_inserts_and_removes() {
    let sessions = OrderSessions::new();
    // numbers near each other (one window), far apart (several), shared by two sessions (a chain), and foreign ids
    let mut universe = Vec::new();
    for n in (0..40).chain(5_000..5_010).chain(20_000..20_005) {
        universe.push(key(&sessions, "deadbeef", n));
        universe.push(key(&sessions, "cafebabe", n));
    }
    for n in 0..20 {
        universe.push(sessions.parse(&format!("hand-{n}")));
    }
    let mut index = OrderKeyIndex::default();
    let mut model: Vec<(OrderIdKey, u64)> = Vec::new();
    let mut state = 0x9e37_79b9_7f4a_7c15;
    for step in 0..20_000u64 {
        let k = universe[(next(&mut state) % universe.len() as u64) as usize];
        let held = model.iter().position(|(m, _)| *m == k);
        if next(&mut state).is_multiple_of(3) {
            assert_eq!(index.remove(k), held.map(|at| model.remove(at).1), "step {step}");
        } else {
            assert_eq!(
                index.insert(k, step),
                held.map(|at| std::mem::replace(&mut model[at].1, step))
            );
            if held.is_none() {
                model.push((k, step));
            }
        }
        assert_eq!(index.len(), model.len());
        if step % 97 == 0 {
            for k in &universe {
                assert_eq!(index.get(*k), model.iter().find(|(m, _)| m == k).map(|(_, v)| v));
            }
            let mut got: Vec<(OrderIdKey, u64)> = index.iter().map(|(k, v)| (k, *v)).collect();
            got.sort_unstable();
            let mut want = model.clone();
            want.sort_unstable();
            assert_eq!(got, want);
            for w in index.windows.windows(2) {
                assert!(w[0].lo < w[1].lo && w[0].past(w[1].lo).is_some(), "windows never overlap");
            }
            for w in &index.windows {
                assert_ne!(w.slots.front(), Some(&NO_ENTRY), "a window's ends are filed");
                assert_ne!(w.slots.back(), Some(&NO_ENTRY), "a window's ends are filed");
            }
        }
    }
    index.clear();
    assert!(index.is_empty() && index.iter().next().is_none());
}

#[test]
fn a_fifo_holds_the_numbers_between_its_oldest_and_newest_key_only() {
    let sessions = OrderSessions::new();
    let mut index = OrderKeyIndex::default();
    let mut order = std::collections::VecDeque::new();
    for n in 0..100_000 {
        let k = key(&sessions, "deadbeef", n);
        index.insert(k, ());
        order.push_back(k);
        if order.len() > 64 {
            let old = order.pop_front();
            assert_eq!(old.and_then(|old| index.remove(old)), Some(()));
        }
    }
    assert_eq!(index.len(), 64);
    assert_eq!(index.windows.len(), 1);
    assert_eq!(index.windows[0].slots.len(), 64, "the evicted numbers' slots are gone");
    assert!(index.entries.len() <= 65, "a freed entry is reused");
}

#[test]
fn keys_numbered_at_the_top_of_the_range_are_found_and_nothing_wraps() {
    let at = |number| OrderIdKey::from_numbers(1, number, OrderIdSuffix::NONE).expect("a key");
    let numbers = [u64::MAX, u64::MAX - 1, 0, u64::MAX - 5000];
    let mut index = OrderKeyIndex::default();
    for number in numbers {
        assert_eq!(index.insert(at(number), number), None);
    }
    for number in numbers {
        assert_eq!(index.get(at(number)), Some(&number));
    }
    assert!(!index.contains_key(at(u64::MAX - 2)));
    assert_eq!(index.remove(at(u64::MAX)), Some(u64::MAX));
    assert_eq!(index.get(at(u64::MAX - 1)), Some(&(u64::MAX - 1)));
    assert_eq!(index.len(), 3);
}
