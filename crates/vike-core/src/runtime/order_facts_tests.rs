//! The per-order facts' unit tests: numbering, the name index, the strategy-id window.

use super::*;

fn n(text: &str) -> OrderClientId {
    OrderClientId::new(text)
}

fn id(n: u64) -> OrderStrategyId {
    OrderStrategyId::new(n).expect("an id is above zero")
}

/// A mint of `text` on `engine`, under the key its mint builds with it (its text's in the facts' own table).
fn minted(o: &mut CoreOrders, engine: usize, text: &str) -> OrderCoreId {
    let key = o.reader().parse(text);
    o.insert_minted(engine, &n(text), key)
}

/// `order` re-minted as `text` (a denial's re-mint), by the key of `text` in the facts' own table.
fn renamed(o: &mut CoreOrders, order: OrderCoreId, text: &str) {
    let key = o.reader().parse(text);
    o.rename(order, key);
}

#[test]
fn one_name_one_number_until_released() {
    let mut o = CoreOrders::default();
    let a = o.intern(None, &n("a1"));
    assert_eq!(o.intern(None, &n("a1")), a, "a known name keeps its number");
    assert_eq!(o.id_of(&n("a1")), Some(a));
    assert_eq!(o.id_of(&n("b1")), None);
    if let Some(f) = o.get_mut(a) {
        f.mount = Some(0);
    }
    assert!(!o.release(a), "a role keeps it");
    if let Some(f) = o.get_mut(a) {
        f.mount = None;
    }
    assert_eq!(o.name(a).as_deref(), Some(&n("a1")));
    assert!(o.release(a));
    assert_eq!(o.id_of(&n("a1")), None);
    assert!(o.get(a).is_none(), "a stale number answers nothing");
    let b = o.intern(None, &n("a1"));
    assert_ne!(a, b, "a name numbered again is a new number");
    assert_eq!(o.len(), 1);
}

/// Mints file nothing until a name is asked. The first question builds the index with every mint, a release and a
/// rename before it included. From then on a mint is interned: a held name keeps its number (one name, one number).
#[test]
fn the_name_index_is_built_at_its_first_question_and_kept() {
    let mut o = CoreOrders::default();
    let a = minted(&mut o, 0, "a1");
    let b = minted(&mut o, 0, "b1");
    let c = minted(&mut o, 0, "c1");
    assert!(!o.indexed.get() && o.names.borrow().is_empty(), "mints file nothing");
    assert_eq!(o.name(b).as_deref(), Some(&n("b1")));
    assert!(o.release(b));
    renamed(&mut o, c, "c2");
    assert_eq!(o.id_of(&n("a1")), Some(a), "the first question builds the index");
    assert!(o.indexed.get());
    assert_eq!((o.id_of(&n("b1")), o.id_of(&n("c1")), o.id_of(&n("c2"))), (None, None, Some(c)));
    assert_eq!(
        minted(&mut o, 0, "a1"),
        a,
        "a built index interns a mint: a held name keeps its number"
    );
    let d = minted(&mut o, 0, "d1");
    assert_eq!(o.id_of(&n("d1")), Some(d));
    assert!(o.release(d));
    assert_eq!(o.id_of(&n("d1")), None, "a release takes the name out of a built index");
}

/// A name the unbuilt index would miss is caught by the debug guard, not numbered twice.
#[test]
#[cfg(debug_assertions)]
#[should_panic(expected = "a mint the core already holds while its name index is unbuilt")]
fn a_mint_of_a_held_name_before_the_index_stops_a_debug_build() {
    let mut o = CoreOrders::default();
    minted(&mut o, 0, "x1");
    minted(&mut o, 0, "x1");
}

/// One order client id on two engines is two orders under two numbers (decision 0207's point 5): each engine's
/// question finds its own, a question by the name alone finds none, and a rename or a release of one leaves the
/// other where it was.
#[test]
fn one_name_on_two_engines_is_two_numbers() {
    let mut o = CoreOrders::default();
    let a = o.intern(Some(0), &n("x1"));
    let b = o.intern(Some(1), &n("x1"));
    assert_ne!(a, b, "two engines' orders");
    assert_eq!(o.intern(Some(1), &n("x1")), b, "each engine's order keeps its number");
    assert_eq!(
        (o.id_on(0, &n("x1")), o.id_on(1, &n("x1")), o.id_on(2, &n("x1"))),
        (Some(a), Some(b), None)
    );
    assert_eq!(o.id_of(&n("x1")), None, "the name alone names no one order");
    renamed(&mut o, a, "x2");
    assert_eq!(
        (o.id_on(0, &n("x2")), o.id_on(1, &n("x1")), o.id_of(&n("x1"))),
        (Some(a), Some(b), Some(b))
    );
    assert!(o.release(b));
    assert_eq!(
        (o.id_of(&n("x1")), o.id_of(&n("x2"))),
        (None, Some(a)),
        "a release takes out its own only"
    );
}

/// A name filed under no engine (a seed by name, a refusal id) answers a question on any engine, and the first
/// engine that interns it takes it; a mint is filed under its engine.
#[test]
fn a_name_on_no_engine_is_taken_by_the_first_engine_that_interns_it() {
    let mut o = CoreOrders::default();
    let s = o.intern(None, &n("s1"));
    assert_eq!((o.id_on(0, &n("s1")), o.id_on(3, &n("s1"))), (Some(s), Some(s)));
    assert_eq!(o.intern(Some(3), &n("s1")), s);
    assert_eq!(o.get(s).and_then(|f| f.engine), Some(3));
    assert_eq!(o.id_on(0, &n("s1")), None, "taken by engine 3");
    let m = minted(&mut o, 2, "m1");
    assert_eq!((o.id_on(2, &n("m1")), o.id_on(0, &n("m1"))), (Some(m), None));
}

/// Two keys that differ only in their suffix (one number, one session row: a modify's replacement, the legs of a
/// list) are filed under two hashes, and each finds its own order.
#[test]
fn keys_that_differ_only_in_their_suffix_hash_apart_and_each_finds_its_order() {
    let mut o = CoreOrders::default();
    let first = o.reader().parse("S00A3k3x9q2m7d1p4CSSL");
    let next = first.next_generation(9).expect("a v2 key has a successor");
    assert_eq!((next.session(), next.number()), (first.session(), first.number()));
    assert_ne!(o.key_hash(first), o.key_hash(next), "the suffix is hashed");
    let a = o.insert_minted_key(0, first, false);
    let b = o.insert_minted_key(0, next, false);
    assert_eq!((o.id_of_key(first), o.id_of_key(next)), (Some(a), Some(b)));
    assert_eq!((o.id_on_key(0, first), o.id_on_key(0, next)), (Some(a), Some(b)));
    assert_eq!((o.id_on_key(1, first), o.id_on_key(1, next)), (None, None));
}

#[test]
fn a_rename_keeps_the_number() {
    // a renamed order's name is its key RENDERED, so the facts hold the table their keys come from
    let mut o = CoreOrders::new(vike_order_sessions::test_support::table());
    let a = o.intern(None, &n("old"));
    renamed(&mut o, a, "new");
    assert_eq!(o.id_of(&n("old")), None);
    assert_eq!(o.id_of(&n("new")), Some(a));
    assert_eq!(o.name(a).as_deref(), Some(&n("new")));
}

/// An id names one order of ONE mount; filing a second order under it (a restore's newer line, a replacement)
/// takes the first out, and a retired order answers nothing but keeps its id for what is still heard of it.
#[test]
fn an_id_names_one_order_of_its_mount_until_its_terminal() {
    let mut o = CoreOrders::default();
    let a = o.intern(None, &n("a"));
    let b = o.intern(None, &n("b"));
    assert_eq!(o.file_id(a, 0, id(1)), None);
    assert_eq!(o.id_order(0, id(1)), Some(a));
    assert_eq!(o.id_order(1, id(1)), None, "an id is its mount's");
    assert_eq!(o.file_id(b, 0, id(1)), Some(a), "the newer filing wins");
    let mut rare = 0;
    o.file_rebalance(&mut rare, b, id(7));
    assert_eq!(o.id_order(0, id(1)), Some(b));
    assert_eq!(o.strategy_ids(Some(a)), (None, None), "the older's end is not the id's any more");
    assert_eq!(o.strategy_ids(Some(b)), (Some(id(1)), Some(id(7))));
    assert!(o.retire_id(b), "the core holds its facts");
    assert_eq!(o.id_order(0, id(1)), None, "an ended order is named by no id");
    assert_eq!(o.strategy_ids(Some(b)), (Some(id(1)), Some(id(7))), "but its late fill is stamped");
    assert!(o.ids_is_empty());
    assert!(o.retire_id(b), "a second retirement: held, nothing filed");
    assert!(o.release(a) && o.release(b));
    assert!(!o.retire_id(b), "a freed order's number holds no facts");
}

/// The core's word hears of a rebalance child from the ONE writer of the fact ([`CoreOrders::file_rebalance`]): a
/// filing by either door writes none and tells nothing, a stale number is no child, and a second filing of the order
/// takes the fact back while the word stays told (it is never cleared).
#[test]
fn a_rebalance_child_is_written_by_one_writer_that_tells_the_cores_word() {
    let mut o = CoreOrders::default();
    let (a, b, gone) =
        (o.intern(None, &n("a")), o.intern(None, &n("b")), o.intern(None, &n("gone")));
    assert!(o.release(gone));
    let mut rare = 0;
    assert_eq!(o.file_id(a, 0, id(1)), None);
    assert_eq!(o.own_and_file(b, 0, Some(id(2))), None);
    o.file_rebalance(&mut rare, gone, id(7));
    assert_eq!(rare, 0, "a filing tells nothing, and a stale number is no child");
    assert_eq!((o.strategy_ids(Some(a)).1, o.strategy_ids(Some(b)).1), (None, None));
    o.file_rebalance(&mut rare, b, id(7));
    assert_eq!(rare, RARE_FILED_REBALANCE);
    assert_eq!(o.strategy_ids(Some(b)), (Some(id(2)), Some(id(7))));
    assert_eq!(o.get(b).and_then(OrderFacts::rebalance), Some(id(7)));
    assert_eq!(o.own_and_file(b, 0, Some(id(3))), None);
    assert_eq!(o.strategy_ids(Some(b)), (Some(id(3)), None), "a second filing is a child of none");
    assert_eq!(rare, RARE_FILED_REBALANCE, "the word is never cleared");
}

#[test]
fn an_unmount_takes_its_mounts_ids_out() {
    let mut o = CoreOrders::default();
    let orders: Vec<_> = (0..4).map(|k| o.intern(None, &n(&format!("o{k}")))).collect();
    for (k, &order) in orders.iter().enumerate() {
        o.file_id(order, k % 2, id(k as u64 + 1));
    }
    let mut dropped = o.retain_ids(1);
    dropped.sort_by_key(|o| o.index());
    assert_eq!(dropped, vec![orders[1], orders[3]]);
    assert_eq!(o.ids_len(), 2);
    let mut kept: Vec<_> = o.mount_ids(0).map(|(i, _)| i).collect();
    kept.sort_unstable();
    assert_eq!(kept, vec![id(1), id(3)]);
    assert_eq!(o.mount_ids(1).count(), 0);
}

/// The id index files, moves and takes out its entries through every growth of the table, beside a name index
/// that grows and renames: each `(mount, id)` answers its own order, a moved one its new place, a retired one
/// nothing.
#[test]
fn the_id_index_answers_every_lookup_through_growth() {
    let mut o = CoreOrders::default();
    let orders: Vec<_> = (0..300).map(|k| o.intern(None, &n(&format!("o{k}")))).collect();
    for (k, &order) in orders.iter().enumerate() {
        assert_eq!(o.file_id(order, k % 3, id(k as u64 + 1)), None);
    }
    for k in (0..300).step_by(7) {
        renamed(&mut o, orders[k], &format!("r{k}"));
    }
    for k in (0..300).step_by(5) {
        o.retire_id(orders[k]);
        assert!(o.release(orders[k]), "o{k}: no role keeps it");
    }
    // a second filing of an id onto a fresh order hands the old one back
    let fresh = o.intern(None, &n("fresh"));
    assert_eq!(o.file_id(fresh, 1, id(2)), Some(orders[1]));
    for (k, &order) in orders.iter().enumerate() {
        let name = if k % 7 == 0 { format!("r{k}") } else { format!("o{k}") };
        let freed = k % 5 == 0;
        assert_eq!(o.id_of(&n(&name)), (!freed).then_some(order), "{name}");
        let filed = if k == 1 { Some(fresh) } else { (!freed).then_some(order) };
        assert_eq!(o.id_order(k % 3, id(k as u64 + 1)), filed, "id {}", k + 1);
    }
    assert_eq!(o.id_of(&n("o7")), None, "a renamed order answers its new name only");
}

/// A mount's window ([`MountIds`]): an order that outlives [`ID_WINDOW`] later ids moves to the table and is still
/// found, a restored id below the window and a jump far past it are filed and found, and the window's cleared
/// front is dropped as orders end.
#[test]
fn a_mounts_window_spills_its_long_lived_orders_and_keeps_every_id() {
    let mut o = CoreOrders::default();
    let long = o.intern(None, &n("long"));
    assert_eq!(o.file_id(long, 0, id(1)), None);
    let span = ID_WINDOW as u64 + 10;
    let mut short = Vec::new();
    for k in 2..=span {
        let order = o.intern(None, &n(&format!("s{k}")));
        o.file_id(order, 0, id(k));
        short.push((k, order));
    }
    assert!(o.ids[0].far.contains_key(&1), "the long-lived order moved to the table");
    assert!(o.ids[0].end - o.ids[0].base <= ID_WINDOW as u64);
    assert_eq!(o.id_order(0, id(1)), Some(long));
    for &(k, order) in &short {
        assert_eq!(o.id_order(0, id(k)), Some(order), "id {k}");
        o.retire_id(order);
    }
    assert_eq!(
        o.ids[0].base, o.ids[0].end,
        "every short order ended: the window's front went with them"
    );
    assert_eq!(o.ids_len(), 1);
    // a restored id below the window, and a jump far past it
    let restored = o.intern(None, &n("restored"));
    let jumped = o.intern(None, &n("jumped"));
    assert_eq!(o.file_id(jumped, 0, id(span + 5_000)), None);
    assert_eq!(o.file_id(restored, 0, id(span / 2)), None);
    assert_eq!(o.id_order(0, id(span + 5_000)), Some(jumped));
    assert_eq!(o.id_order(0, id(span / 2)), Some(restored));
    assert_eq!(o.id_order(0, id(span / 2 + 1)), None);
    o.retire_id(long);
    assert_eq!(o.id_order(0, id(1)), None);
    let mut ids: Vec<_> = o.mount_ids(0).map(|(i, _)| i.get()).collect();
    ids.sort_unstable();
    assert_eq!(ids, vec![span / 2, span + 5_000]);
}

/// Every birth of an order's facts files its key beside them (the module doc): a text mint and a refusal id before the
/// name index is built and after it, a key-only mint, a name interned (a seed, an explicit id, a restore), and a name
/// numbered again after its release.
#[test]
fn every_birth_files_its_key() {
    use vike_order_sessions::test_support::{key, table};
    let mut o = CoreOrders::new(table());
    let early = [
        (o.insert_minted(0, &n("f-m1"), key("f-m1")), "f-m1"),
        (o.insert_minted_refusal(&n("f-r1"), key("f-r1")), "f-r1"),
        (o.insert_minted_key(0, key("f-k1"), false), "f-k1"),
    ];
    assert!(!o.names_indexed(), "PREMISE: the mints above came before any question by name");
    let seeded = o.intern(None, &n("f-seed"));
    assert!(o.names_indexed(), "PREMISE: the intern built the index");
    let late = [
        (seeded, "f-seed"),
        (o.insert_minted(0, &n("f-m2"), key("f-m2")), "f-m2"),
        (o.insert_minted_refusal(&n("f-r2"), key("f-r2")), "f-r2"),
        (o.intern_key(Some(1), key("f-e1"), &OrderClientId::default()), "f-e1"),
    ];
    for (order, text) in early.into_iter().chain(late) {
        assert_eq!(o.key(order), Some(key(text)), "{text}: its key filed at its birth");
        assert_eq!(o.id_of(&n(text)), Some(order), "{text}: found by its name through that key");
    }
    assert!(o.release(seeded));
    let again = o.intern(None, &n("f-seed"));
    assert_ne!(again, seeded, "PREMISE: a name numbered again is a new number");
    assert_eq!(o.key(again), Some(key("f-seed")), "its new birth files its key again");
}

/// A freed number answers NO key from its release on: the slot's key is cleared where the slot is freed, so a store
/// still holding the number reads nothing, as its facts' generation check answers.
#[test]
fn a_freed_number_answers_no_key() {
    use vike_order_sessions::test_support::{key, table};
    let mut o = CoreOrders::new(table());
    let freed = o.insert_minted_key(0, key("x-k1"), false);
    assert_eq!(o.key(freed), Some(key("x-k1")), "PREMISE: its key filed at its birth");
    assert!(o.release(freed), "PREMISE: no role keeps it");
    assert_eq!(o.key(freed), None, "a freed number answers no key");
}

/// A history core's plain order filed by its key alone (decision 0270's amendment of 2026-12-08) is named by the
/// text its key renders wherever a reader asks: by number, in a batch sorted by name (the text's order, beside a
/// text mint), by name once the index is built, and a key mint after the build is interned under that text.
#[test]
fn a_key_only_order_is_named_by_its_rendered_key() {
    use vike_order_sessions::test_support::{key, table};
    let mut o = CoreOrders::new(table());
    let b = o.insert_minted_key(0, key("k-b2"), false);
    let a = o.insert_minted_key(0, key("k-a1"), false);
    let t = o.insert_minted(0, &n("k-c3"), key("k-c3"));
    assert_eq!(o.name(a).as_deref(), Some(&n("k-a1")), "rendered from its key");
    assert_eq!(o.name(t).as_deref(), Some(&n("k-c3")), "a text mint keeps its text");
    for x in [a, b, t] {
        if let Some(f) = o.get_mut(x) {
            f.mount = Some(0);
        }
    }
    assert_eq!(o.names_where(|f| f.mount == Some(0)), vec![n("k-a1"), n("k-b2"), n("k-c3")]);
    assert_eq!(
        o.keys_where(|f| f.mount == Some(0)),
        vec![key("k-a1"), key("k-b2"), key("k-c3")],
        "the keys, in their texts' order"
    );
    assert!(!o.names_indexed(), "nothing asked by name yet");
    assert_eq!(o.id_of(&n("k-b2")), Some(b), "the index is built from the rendered names");
    let d = o.insert_minted_key(0, key("k-d4"), false);
    assert_eq!(o.id_on(0, &n("k-d4")), Some(d));
    assert_eq!(o.name(d).as_deref(), Some(&n("k-d4")));
    assert_eq!(o.key(d), Some(key("k-d4")));
}
