//! Property suite for the order registry's free WITHOUT A SHIFT (`crates/vike-execution/src/execution_engine/order_registry.rs`'s
//! `OrderRegistry`, the tick study's T8): a freed order leaves a hole at its position, and the holes close together
//! once they are as many as the orders held. The model is the registry it replaced, which moved every later order up a
//! place at each free: an `IndexMap` that shift-removes the freed order, its id with it (no spent id is kept, the
//! owner's «yes» of 2026-12-15).
//!
//! The law, checked after EVERY step of a random walk of registrations (numbered or bare, through a spare box or not,
//! over a held, a freed or a new id), status writes (by name and by position), frees (by name and by number), removals,
//! clears and clones: every answer of the registry is the model's.
//! 1. `len`, `is_empty` and the walks `iter` (both ways), `keys`, `values` and `live`: the same orders, the same order.
//! 2. Per position below `span`: a held order or a hole. The held ones are the model's in its order, each found at its
//!    position by `get_index_of` (and by `position_of` while it carries its number), with a handle and a write stamp; a
//!    hole has neither; `live_positions` names exactly the live ones, ascending.
//! 3. Per id of the pool: `get`, `contains_key`, indexing, `status_of`, `holds`, `status_by_core_id`.
//! 4. `frees`, equality with a clone, and the `Debug` text.
//! 5. A write stamp moves only for the order the step wrote: a free, a removal and the closing of the holes move none.
//!
//! FAILURE POLICY: a counterexample is a REAL finding about the registry; commit the seed beside this file as
//! `order_registry_no_shift_property_tests.proptest-regressions`. No wall clock is read.

use std::collections::HashMap;
use vike_order_sessions::OrderSessions;

use indexmap::IndexMap;
use proptest::prelude::*;
use vike_execution::execution_engine::OrderRegistry;
use vike_execution::{OrderCoreId, OrderSlab};
use vike_model::Venue;
use vike_model::orders::client_id::OrderIdKey;
use vike_model::{OrderClientId, OrderRecord, OrderRequest, OrderStatus};
use vike_order_sessions::test_support::{key, name};

const STATUSES: [OrderStatus; 14] = [
    OrderStatus::Initialized,
    OrderStatus::Submitted,
    OrderStatus::Accepted,
    OrderStatus::Triggered,
    OrderStatus::PartiallyFilled,
    OrderStatus::Filled,
    OrderStatus::Canceled,
    OrderStatus::Rejected,
    OrderStatus::Denied,
    OrderStatus::Expired,
    OrderStatus::PendingCancel,
    OrderStatus::Liquidated,
    OrderStatus::Emulated,
    OrderStatus::Released,
];

/// The pool's size: enough ids that holes pile up past the registry's floor before the holes close.
const NAMES: usize = 24;

/// A record under `id` in `status`; `version` tells apart the records one id is registered with.
fn record(id: &OrderClientId, status: OrderStatus, version: u32) -> OrderRecord {
    let mut order = OrderRecord::new(OrderRequest {
        order_client_id: vike_order_sessions::test_support::key(id.as_str()),
        venue: Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: f64::from(version),
        ..Default::default()
    });
    order.status = status;
    order
}

/// `id`'s key in the tests' table, what the registry is asked by.
fn key_of(id: &OrderClientId) -> OrderIdKey {
    key(id.as_str())
}

/// The registry this one replaced, as its readers saw it (the module doc).
#[derive(Default)]
struct Shifting {
    orders: IndexMap<OrderClientId, OrderRecord>,
    frees: u64,
}

impl Shifting {
    fn free(&mut self, id: &OrderClientId) -> bool {
        if !self.orders.get(id).is_some_and(|o| o.status.is_terminal()) {
            return false;
        }
        if self.orders.shift_remove(id).is_none() {
            return false;
        }
        self.frees += 1;
        true
    }
}

#[derive(Debug, Clone)]
enum Step {
    /// `name` is registered in `status`, under its number when `numbered`, through a spare box when `boxed`.
    Insert {
        name: usize,
        status: OrderStatus,
        numbered: bool,
        boxed: bool,
    },
    /// The order under `name` takes `status`, lent by name or by position.
    Write {
        name: usize,
        status: OrderStatus,
        by_position: bool,
    },
    /// The core frees `name`'s order past its linger, found by name or by number.
    Free {
        name: usize,
        by_number: bool,
    },
    Remove {
        name: usize,
    },
    Clear,
    Clone,
}

fn arb_step() -> impl Strategy<Value = Step> {
    let name = 0..NAMES;
    let status = prop::sample::select(STATUSES.to_vec());
    prop_oneof![
        6 => (name.clone(), status.clone(), any::<bool>(), any::<bool>())
            .prop_map(|(name, status, numbered, boxed)| Step::Insert { name, status, numbered, boxed }),
        3 => (name.clone(), status, any::<bool>())
            .prop_map(|(name, status, by_position)| Step::Write { name, status, by_position }),
        6 => (name.clone(), any::<bool>()).prop_map(|(name, by_number)| Step::Free { name, by_number }),
        1 => name.prop_map(|name| Step::Remove { name }),
        1 => Just(Step::Clear),
        1 => Just(Step::Clone),
    ]
}

/// The pool's ids, the numbers the core gave some of them, and whether each held order still carries its number.
struct Pool {
    ids: Vec<OrderClientId>,
    numbers: Vec<Option<OrderCoreId>>,
    bound: Vec<bool>,
}

/// Laws 1 to 4.
fn check(
    registry: &OrderRegistry<OrderSessions>,
    model: &Shifting,
    pool: &Pool,
) -> Result<(), TestCaseError> {
    // 1. the walks
    prop_assert_eq!(registry.len(), model.orders.len(), "len");
    prop_assert_eq!(registry.is_empty(), model.orders.is_empty(), "is_empty");
    let walk: Vec<(OrderClientId, &OrderRecord)> =
        registry.iter().map(|(k, o)| (name(k), &**o)).collect();
    let want: Vec<(OrderClientId, &OrderRecord)> =
        model.orders.iter().map(|(k, o)| (k.clone(), o)).collect();
    prop_assert_eq!(&walk, &want, "iter");
    let back: Vec<OrderClientId> = registry.iter().rev().map(|(k, _)| name(k)).collect();
    prop_assert_eq!(back, model.orders.keys().rev().cloned().collect::<Vec<_>>(), "iter, reversed");
    prop_assert_eq!(
        registry.keys().map(name).collect::<Vec<_>>(),
        model.orders.keys().cloned().collect::<Vec<_>>(),
        "keys"
    );
    prop_assert_eq!(
        registry.values().map(|o| &**o).collect::<Vec<_>>(),
        model.orders.values().collect::<Vec<_>>(),
        "values"
    );
    let live: Vec<OrderClientId> =
        registry.live_positions().filter_map(|at| registry.key_at(at)).map(name).collect();
    let want_live: Vec<OrderClientId> =
        model.orders.iter().filter(|(_, o)| o.status.is_live()).map(|(k, _)| k.clone()).collect();
    prop_assert_eq!(live, want_live, "live");

    // 2. the positions
    let held: Vec<usize> =
        (0..registry.span()).filter(|&at| registry.get_index(at).is_some()).collect();
    prop_assert_eq!(held.len(), model.orders.len(), "a held order per model order");
    prop_assert!(registry.get_index(registry.span()).is_none(), "nothing past the span");
    for (n, &at) in held.iter().enumerate() {
        let got = registry.get_index(at).map(|(k, o)| (name(k), &**o));
        let want = model.orders.get_index(n).map(|(k, o)| (k.clone(), o));
        prop_assert_eq!(got, want, "position {} is the model's {}th", at, n);
        if let Some((key, _)) = registry.get_index(at) {
            prop_assert_eq!(registry.get_index_of(&key), Some(at), "found at its position");
        }
        prop_assert!(registry.handle(at).is_some(), "a held order has a handle");
        prop_assert!(registry.write_stamp(at).is_some(), "a held order has a stamp");
    }
    for at in (0..registry.span()).filter(|at| !held.contains(at)) {
        prop_assert!(registry.handle(at).is_none(), "a hole has no handle");
        prop_assert!(registry.write_stamp(at).is_none(), "a hole has no stamp");
    }
    let live_at: Vec<usize> = registry.live_positions().collect();
    let want_live_at: Vec<usize> = held
        .iter()
        .copied()
        .filter(|&at| registry.get_index(at).is_some_and(|(_, o)| o.status.is_live()))
        .collect();
    prop_assert_eq!(live_at, want_live_at, "live positions");

    // 3. per id
    for (n, id) in pool.ids.iter().enumerate() {
        let k = key_of(id);
        let want = model.orders.get(id);
        prop_assert_eq!(registry.get(&k).map(|o| &**o), want, "get {}", id.as_str());
        prop_assert_eq!(registry.contains_key(&k), want.is_some(), "contains_key {}", id.as_str());
        if let Some(want) = want {
            prop_assert_eq!(&*registry[&k], want, "index {}", id.as_str());
        }
        let status = want.map(|o| o.status);
        prop_assert_eq!(registry.status_of(&k), status, "status_of {}", id.as_str());
        prop_assert_eq!(registry.holds(&k), status.is_some(), "holds {}", id.as_str());
        if let Some(number) = pool.numbers[n] {
            let at = if pool.bound[n] { registry.get_index_of(&k) } else { None };
            prop_assert_eq!(registry.position_of(number), at, "position_of {}", id.as_str());
            let by_number = at.and(want.map(|o| o.status));
            prop_assert_eq!(
                registry.status_by_core_id(number),
                by_number,
                "status_by_core_id {}",
                id.as_str()
            );
        }
    }

    // 4. the rest
    prop_assert_eq!(registry.frees(), model.frees, "frees");
    prop_assert_eq!(format!("{registry:?}"), format!("{:?}", model.orders), "Debug");
    prop_assert!(*registry == registry.clone(), "equal to its clone");
    Ok(())
}

/// Every held order's write stamp, by id.
fn stamps(registry: &OrderRegistry<OrderSessions>) -> HashMap<OrderClientId, (u64, u64)> {
    registry
        .keys()
        .filter_map(|k| {
            let at = registry.get_index_of(&k)?;
            Some((name(k), registry.write_stamp(at)?))
        })
        .collect()
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 512, ..ProptestConfig::default() })]

    /// **The registry answers what the shifting one answered, after every step** (the module doc).
    #[test]
    fn a_free_without_a_shift_answers_what_the_shifting_registry_answered(
        steps in prop::collection::vec(arb_step(), 1..300),
        frees in prop::bool::weighted(0.9),
    ) {
        let mut pool = Pool {
            ids: (0..NAMES).map(|n| OrderClientId::new(&format!("o{n}"))).collect(),
            numbers: vec![None; NAMES],
            bound: vec![false; NAMES],
        };
        let mut slab: OrderSlab<usize> = OrderSlab::default();
        let mut registry = OrderRegistry::<OrderSessions>::default();
        registry.share_sessions(vike_order_sessions::test_support::table());
        let mut model = Shifting::default();
        if frees {
            registry.free_finished();
        }
        let mut version = 0;
        for step in &steps {
            let before = stamps(&registry);
            // the order the step writes, whose stamp may move
            let mut wrote = None;
            match step.clone() {
                Step::Insert { name, status, numbered, boxed } => {
                    version += 1;
                    let id = pool.ids[name].clone();
                    let order = record(&id, status, version);
                    let number = numbered.then(|| *pool.numbers[name].get_or_insert_with(|| slab.insert(name)));
                    let old = if boxed {
                        // the registration's box (a freed order's when one is spare), the stepped record written in it
                        let mut boxed_order = registry.boxed(&mut order.request.clone());
                        *boxed_order = order.clone();
                        registry.insert_boxed_as(key_of(&id), boxed_order, number, None).1.map(|o| *o)
                    } else {
                        registry.insert_full_as(key_of(&id), order.clone(), number).1
                    };
                    let held = model.orders.contains_key(&id);
                    prop_assert_eq!(old, model.orders.insert(id.clone(), order), "the record replaced");
                    pool.bound[name] = numbered || (held && pool.bound[name]);
                    wrote = Some(id);
                }
                Step::Write { name, status, by_position } => {
                    let id = &pool.ids[name];
                    let lent = if by_position {
                        registry.get_index_of(&key_of(id)).and_then(|at| registry.get_index_mut(at))
                    } else {
                        registry.get_mut(&key_of(id))
                    };
                    prop_assert_eq!(lent.is_some(), model.orders.contains_key(id), "lent");
                    if let Some(order) = lent {
                        order.status = status;
                    }
                    if let Some(order) = model.orders.get_mut(id) {
                        order.status = status;
                    }
                    wrote = Some(id.clone());
                }
                Step::Free { name, by_number } => {
                    let id = pool.ids[name].clone();
                    let freed = match (by_number, pool.numbers[name]) {
                        (true, Some(number)) => registry.free_finished_core_id(number),
                        _ => registry.free_finished_order(&key_of(&id)),
                    };
                    let reachable = !by_number || pool.numbers[name].is_none() || pool.bound[name];
                    let want = frees && reachable && model.free(&id);
                    prop_assert_eq!(freed, want, "freed {}", id.as_str());
                    if freed {
                        pool.bound[name] = false;
                    }
                }
                Step::Remove { name } => {
                    let id = &pool.ids[name];
                    prop_assert_eq!(registry.shift_remove(&key_of(id)), model.orders.shift_remove(id), "removed");
                    pool.bound[name] = false;
                }
                Step::Clear => {
                    registry.clear();
                    model.orders.clear();
                    pool.bound = vec![false; NAMES];
                }
                Step::Clone => registry = registry.clone(),
            }
            check(&registry, &model, &pool)?;
            // 5. the stamps: a clone draws its own identity, so it is the one step that moves them all
            if !matches!(step, Step::Clone) {
                let after = stamps(&registry);
                for (id, stamp) in &before {
                    let Some(now) = after.get(id) else { continue };
                    if wrote.as_ref() == Some(id) {
                        prop_assert_ne!(now, stamp, "the written order's stamp moved: {}", id.as_str());
                    } else {
                        prop_assert_eq!(now, stamp, "an order nobody wrote keeps its stamp: {}", id.as_str());
                    }
                }
            }
        }
    }
}

/// **The holes close once they are as many as the orders held**, and not before: the positions run past `len` until
/// then, every walk skips the holes, and after it the registry is dense again, in registration order.
#[test]
fn the_holes_close_once_they_are_as_many_as_the_orders_held() {
    let ids: Vec<OrderClientId> = (0..40).map(|n| OrderClientId::new(&format!("k{n}"))).collect();
    let mut registry = OrderRegistry::<OrderSessions>::default();
    registry.share_sessions(vike_order_sessions::test_support::table());
    registry.free_finished();
    for (n, id) in ids.iter().enumerate() {
        registry.insert(key_of(id), record(id, OrderStatus::Filled, n as u32));
    }
    let tail = registry.write_stamp(39);
    for (n, id) in ids.iter().take(19).enumerate() {
        assert!(registry.free_finished_order(&key_of(id)));
        assert_eq!(registry.len(), 39 - n, "a freed order is no order");
        assert_eq!(registry.span(), 40, "and its position stays a hole");
        assert!(registry.get_index(n).is_none(), "which answers nothing");
        assert_eq!(
            registry.keys().next().map(name),
            ids.get(n + 1).cloned(),
            "every walk skips the holes"
        );
    }
    assert_eq!(registry.get_index_of(&key_of(&ids[39])), Some(39), "no order moved");
    assert!(registry.free_finished_order(&key_of(&ids[19])));
    assert_eq!((registry.len(), registry.span()), (20, 20), "20 holes for 20 orders: closed");
    assert_eq!(registry.keys().map(name).collect::<Vec<_>>(), ids[20..].to_vec());
    assert_eq!(
        registry.get_index_of(&key_of(&ids[39])),
        Some(19),
        "every order moved down over the holes"
    );
    assert_eq!(registry.write_stamp(19), tail, "with its stamp");
    assert_eq!(registry.frees(), 20);
    assert!(
        ids[..20].iter().all(|id| registry.status_of(&key_of(id)).is_none()),
        "freed, not kept"
    );
}
