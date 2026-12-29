use super::*;
use vike_model::{ContractValue, LifecycleStep};
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;

fn named(key: OrderIdKey, qty: f64) -> OrderRecord {
    OrderRecord::new(vike_model::OrderRequest { order_client_id: key, qty, ..Default::default() })
}

/// A live registry files each order under its key from its registration, a freeing one at the first ask (the
/// module doc), and both are asked by key alike and take a re-registration in place.
#[test]
fn a_live_and_a_freeing_registry_are_asked_by_key_alike() {
    let ids: Vec<OrderIdKey> =
        ["deadbeef7", "E000000k3x9q2m7d1p4OL", "EXT-ORD-1", ""].iter().map(|t| key(t)).collect();
    for frees in [false, true] {
        let mut registry = OrderRegistry::<OrderSessions>::default();
        registry.share_sessions(vike_order_sessions::test_support::table());
        if frees {
            registry.free_finished();
        }
        for &id in &ids {
            registry.insert(id, named(id, 1.0));
        }
        assert_eq!(matches!(registry.index, NameIndex::Key(_)), !frees);
        for (at, id) in ids.iter().enumerate() {
            assert_eq!(registry.get_index_of(id), Some(at), "{at}");
            assert!(registry.holds(id), "{at}");
        }
        assert_eq!(registry.get_index_of(&key("deadbeef8")), None);
        let old = registry.insert(ids[1], named(ids[1], 2.0));
        assert_eq!(old.map(|o| o.request.qty), Some(1.0), "a re-registration keeps its place");
        assert_eq!(registry.len(), ids.len());
        assert_eq!(registry.get(&ids[1]).map(|o| o.request.qty), Some(2.0));
    }
}

/// The key index finds every key by number with no hash: the legs of one group share a number (one slot's chain), a
/// far number opens its own window, a foreign id sits in the foreign row's window, and a key taken out of the middle
/// of a chain leaves the others found.
#[test]
fn the_key_index_finds_by_number_windows_and_chains() {
    let t = OrderSessions::new();
    let texts = [
        "S00A307k3x9q2m7d1p4CLEN",
        "S00A307k3x9q2m7d1p4CLSL",
        "S00A307k3x9q2m7d1p4CLTP1",
        "S00A307k3x9q2m7d1p5OL",
        "S00A307zzzzzzzzzzzzOL",
        "deadbeef7",
        "EXT-ORD-1",
        "EXT-ORD-2",
    ];
    let keys: Vec<OrderIdKey> = texts.iter().map(|text| t.parse(text)).collect();
    let mut index = KeyIndex::default();
    for (at, &key) in keys.iter().enumerate() {
        assert_eq!(index.find(key), None, "{}", texts[at]);
        index.file(key, at);
    }
    for (at, &key) in keys.iter().enumerate() {
        assert_eq!(index.find(key), Some(at), "{}", texts[at]);
    }
    assert!(index.windows.len() >= 2, "a far number opens a window");
    index.unfile(1);
    assert_eq!(index.find(keys[1]), None, "taken out of the middle of its chain");
    for at in [0, 2, 3, 4, 5, 6, 7] {
        assert_eq!(index.find(keys[at]), Some(at), "{}", texts[at]);
    }
    assert_eq!(index.filed, texts.len() - 1);
    // the registry over it, keyed under its own table: a test's shift_remove refiles the windows
    let mut registry = OrderRegistry::<OrderSessions>::default();
    let keys: Vec<OrderIdKey> = texts.iter().map(|text| registry.sessions().parse(text)).collect();
    for &key in &keys {
        registry.insert(key, named(key, 1.0));
    }
    assert!(registry.shift_remove(&keys[0]).is_some());
    for (at, key) in keys.iter().enumerate().skip(1) {
        assert_eq!(registry.get_index_of(key), Some(at - 1), "{}", texts[at]);
    }
}

/// A freeing registry asked nothing by key finds its orders by their numbers and files no key (the module doc);
/// the first ask by key files them all.
#[test]
fn a_freeing_registry_finds_its_orders_by_number_until_asked_by_key() {
    let mut slab: crate::OrderSlab<usize> = crate::OrderSlab::default();
    let mut registry = OrderRegistry::<OrderSessions>::default();
    registry.share_sessions(vike_order_sessions::test_support::table());
    registry.free_finished();
    let ids: Vec<OrderIdKey> = (0..5).map(|n| key(&format!("deadbeef{n}"))).collect();
    let numbers: Vec<OrderCoreId> = (0..ids.len()).map(|n| slab.insert(n)).collect();
    for (&id, &number) in ids.iter().zip(&numbers) {
        registry.insert_full_as(id, named(id, 1.0), Some(number));
    }
    assert!(!registry.filed_by_key(), "nothing filed by key");
    let (at, old) = registry.insert_full_as(ids[2], named(ids[2], 2.0), Some(numbers[2]));
    assert_eq!((at, old.map(|o| o.request.qty)), (2, Some(1.0)), "a held number: its order again");
    assert_eq!((registry.len(), registry.position_of(numbers[4])), (ids.len(), Some(4)));
    for (at, id) in ids.iter().enumerate() {
        assert_eq!(registry.get_index_of(id), Some(at), "{at}");
    }
    assert!(registry.filed_by_key(), "the first ask by key filed them");
}

/// A registry made to free its finished orders while it holds some keeps them filed under their keys.
#[test]
fn freeing_keeps_the_orders_held_filed_under_their_keys() {
    let ids: Vec<OrderIdKey> = (0..40).map(|n| key(&format!("deadbeef{n}"))).collect();
    let mut registry: OrderRegistry<OrderSessions> =
        ids.iter().map(|&id| (id, named(id, 1.0))).collect();
    registry.free_finished();
    assert!(registry.filed_by_key());
    for (at, id) in ids.iter().enumerate() {
        assert_eq!(registry.get_index_of(id), Some(at), "{at}");
    }
}

/// A registration's record takes a freed order's box, every field of the freed record renewed, and the request it
/// came in is left empty by a new box and holds the freed order's request after a freed one ([`OrderRegistry::boxed`]).
#[test]
fn a_registration_takes_a_freed_box() {
    let order = |id: &str| OrderRequest {
        order_client_id: key(id),
        venue: vike_model::Venue::Binance,
        symbol: "BTCUSDT".into(),
        qty: 1.0,
        ..Default::default()
    };
    let mut registry = OrderRegistry::<OrderSessions>::default();
    let mut request = order("a");
    let mut first = registry.boxed(&mut request);
    assert_eq!(*first, OrderRecord::new(order("a")), "a new record");
    assert_eq!(request, OrderRequest::default(), "no freed box: left empty");
    lived(&mut first);
    let freed: *const OrderRecord = &*first;
    registry.spare.push(first);
    let mut request = order("b");
    let second = registry.boxed(&mut request);
    assert_eq!(*second, OrderRecord::new(order("b")), "a new record");
    assert!(std::ptr::eq(&*second, freed), "in the freed box");
    assert_eq!(request, order("a"), "the freed order's request exchanged into it");
}

/// [`mark`] keeps the live positions ascending: one put in at its place once, the last, the first and the middle one
/// taken out alike, one not held left out.
#[test]
fn mark_keeps_the_live_positions_ascending() {
    let mut live = Vec::new();
    for at in [4, 1, 7, 9, 1] {
        mark(&mut live, at, true);
    }
    assert_eq!(live, [1, 4, 7, 9]);
    mark(&mut live, 9, false);
    assert_eq!(live, [1, 4, 7], "the last");
    mark(&mut live, 1, false);
    assert_eq!(live, [4, 7], "the first");
    mark(&mut live, 5, false);
    assert_eq!(live, [4, 7], "not held");
    mark(&mut live, 8, true);
    mark(&mut live, 7, false);
    assert_eq!(live, [4, 8], "the middle");
}

/// `record` as a freed order leaves it: every field it has beside its request moved off [`OrderRecord::new`]'s.
fn lived(record: &mut OrderRecord) {
    record.status = OrderStatus::Canceled;
    record.venue_order_id = Some("v-1".into());
    record.filled_qty = 0.5;
    record.average_fill_price = 2.0;
    record.created_ms = Some(5);
    let canceled = vike_model::events::OrderCanceled {
        order_client_id: record.request.order_client_id,
        timestamp: 1,
        error: None,
        cause: vike_model::events::CancelCause::User,
        filled_qty: None,
    };
    record.deferred_events.push(vike_model::events::Event::OrderCanceled(canceled));
    record.replaces = Some(key("z"));
    record.lifetime_unknown = true;
    record.combo_leg_fills.push([0.5, 1.0]);
}

/// A flat row written by record takes a freed order's box, every field of the freed record renewed to the record the
/// row is, and the freed order's request goes to the row's request box, kept for the next flat registration
/// ([`OrderRegistry::unflatten`]).
#[test]
fn a_flat_row_written_by_record_takes_a_freed_box() {
    let order = |id: &str| OrderRequest {
        order_client_id: key(id),
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 2.0,
        ..Default::default()
    };
    let mut slab: crate::OrderSlab<usize> = crate::OrderSlab::default();
    let mut registry = OrderRegistry::<OrderSessions>::default();
    registry.share_sessions(vike_order_sessions::test_support::table());
    registry.free_finished();
    let (at, _) = registry.insert_flat(Box::new(order("a")), slab.insert(0), None, 7);
    assert_eq!(registry.take_flat_book_step(at, LifecycleStep::Submitted), Some(true));
    let mut record = OrderRecord { created_ms: Some(7), ..OrderRecord::new(order("a")) };
    record.take_book_step(LifecycleStep::Submitted).expect("the table takes it");
    let mut spent = Box::new(OrderRecord::new(order("z")));
    lived(&mut spent);
    let freed: *const OrderRecord = &*spent;
    registry.spare.push(spent);
    let written = registry.get_index_mut(at).expect("held");
    assert_eq!(*written, record, "the record the row is");
    assert!(std::ptr::eq(&*written, freed), "in the freed box");
    assert_eq!(
        registry.spare_requests.last().map(|r| &**r),
        Some(&order("z")),
        "the freed order's request, in the row's box"
    );
}

/// **A flat row is the record its steps make** (the module doc's "A flat row"): a freeing registry's numbered order,
/// registered flat and stepped by the typed answers, reads as the record registered and stepped alike (its figures,
/// and the record a read by record builds), the table refusing what the record's refuses; a write by record turns it
/// into that very record; a flat row's free hands its request box to the next one.
#[test]
fn a_flat_row_is_the_record_its_steps_make() {
    use LifecycleStep::{Accepted, Filled, PartiallyFilled, Submitted};
    let order = |id: &str| OrderRequest {
        order_client_id: key(id),
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 2.0,
        ..Default::default()
    };
    let value = ContractValue::linear(1.0);
    let mut slab: crate::OrderSlab<usize> = crate::OrderSlab::default();
    let mut registry = OrderRegistry::<OrderSessions>::default();
    registry.share_sessions(vike_order_sessions::test_support::table());
    registry.free_finished();
    let a = slab.insert(0);
    assert!(registry.takes_flat(a));
    let (at, _) = registry.insert_flat(Box::new(order("a")), a, None, 7);
    assert!(!registry.takes_flat(a), "a held number is its order's");
    let mut record = OrderRecord { created_ms: Some(7), ..OrderRecord::new(order("a")) };
    let same = |registry: &OrderRegistry<OrderSessions>, record: &OrderRecord| {
        let f = registry.figures_at(at).expect("held");
        assert_eq!(
            (f.request, f.status, f.filled_qty.to_bits(), f.average_fill_price.to_bits()),
            (
                &record.request,
                record.status,
                record.filled_qty.to_bits(),
                record.average_fill_price.to_bits()
            )
        );
        assert_eq!(f.lifetime_unknown, record.lifetime_unknown);
        assert_eq!(registry.get_index(at).map(|(_, o)| &**o), Some(record), "a read builds it");
    };
    same(&registry, &record);
    for step in [Submitted, Accepted] {
        let stamp = registry.write_stamp(at);
        assert_eq!(registry.take_flat_book_step(at, step), Some(true));
        assert_ne!(registry.write_stamp(at), stamp, "a step stamps the row");
        record.take_book_step(step).expect("the table takes it");
        same(&registry, &record);
    }
    assert_eq!(registry.take_flat_book_step(at, Submitted), Some(false), "refused");
    assert!(record.clone().take_book_step(Submitted).is_err(), "as the record refuses it");
    for (qty, price) in [(0.5, 101.25), (0.75, 99.5)] {
        assert_eq!(
            registry.take_flat_book_fill(at, PartiallyFilled, qty, price, value),
            Some(true)
        );
        record.take_book_fill(PartiallyFilled, qty, price, value).expect("the table takes it");
        same(&registry, &record);
    }
    let written = registry.get_index_mut(at).expect("held");
    assert_eq!(*written, record, "a write by record lends the record the row is");
    written.take_book_fill(Filled, 0.75, 100.0, value).expect("the table takes it");
    record.take_book_fill(Filled, 0.75, 100.0, value).expect("the table takes it");
    assert_eq!(registry.take_flat_book_step(at, Accepted), None, "a record now, for good");
    same(&registry, &record);
    assert_eq!(registry.live().count(), 0, "filled: none live");

    // a flat row filled and freed: its request box goes to the next flat registration
    let b = slab.insert(1);
    let request = Box::new(order("b"));
    let freed: *const OrderRequest = &*request;
    let (at, _) = registry.insert_flat(request, b, None, 8);
    for step in [Submitted, Accepted] {
        assert_eq!(registry.take_flat_book_step(at, step), Some(true));
    }
    assert_eq!(registry.take_flat_book_fill(at, Filled, 2.0, 100.0, value), Some(true));
    assert!(registry.free_finished_core_id(b));
    let (_, spare) = registry.insert_flat(Box::new(order("c")), slab.insert(2), None, 9);
    assert!(std::ptr::eq(&*spare, freed), "the freed row's box");
    // asked by key last: the first ask files every order by key, after which none registers flat
    assert_eq!(registry.status_of(&key("b")), None, "freed: its id is not kept");
    assert!(registry.holds(&key("c")), "the order held answers");
}

/// **A registry takes its table before it holds an order** (the compile fence's P8): every share is of an empty
/// registry (a fresh engine's, a restore's before its rows) or of the table it holds, so no key is moved between
/// tables through its text. A new table under orders already held is refused, never refiled.
#[test]
#[should_panic(expected = "takes its table before it holds an order")]
fn a_registry_holding_an_order_refuses_a_new_table() {
    let table = vike_order_sessions::test_support::table();
    let mut registry = OrderRegistry::<OrderSessions>::default();
    registry.share_sessions(std::sync::Arc::clone(&table));
    registry.insert(key("deadbeef7"), named(key("deadbeef7"), 1.0));
    registry.share_sessions(table); // the table it holds: nothing to do
    registry.share_sessions(std::sync::Arc::new(OrderSessions::new()));
}

/// Two registries under DIFFERENT tables are equal when they hold the same orders under the same ids' text, as
/// `IndexMap`'s equality was: each id's text is the one its own table renders, and none is read back into a key.
#[test]
fn registries_of_two_tables_compare_by_their_ids_text() {
    let registry = |texts: &[&str]| {
        let sessions = std::sync::Arc::new(OrderSessions::new());
        let mut registry = OrderRegistry::<OrderSessions>::default();
        registry.share_sessions(std::sync::Arc::clone(&sessions));
        for text in texts {
            let key = sessions.parse(text);
            registry.insert(key, named(key, 1.0));
        }
        registry
    };
    let held = registry(&["deadbeef7", "EXT-ORD-1"]);
    assert!(held == registry(&["deadbeef7", "EXT-ORD-1"]), "the same orders under the same ids");
    assert!(held != registry(&["deadbeef8", "EXT-ORD-1"]), "another id");
    assert!(held != registry(&["deadbeef7"]), "fewer orders");
}
