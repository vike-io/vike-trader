//! [`OrderIds`] against the `IndexMap` it replaced: the same answers and the same iteration order under a long
//! seeded mix of filings, re-filings and removals across a plain run's lane, two mounts' lanes and an emulated
//! child's keys, the tables trimming their fronts on the way.

use indexmap::IndexMap;
use vike_model::OrderStrategyId;

use super::{OrderBrokerSimulator, OrderIds};

fn key(raw: u64) -> OrderStrategyId {
    OrderStrategyId::new(raw).expect("a nonzero key")
}

#[test]
fn order_ids_answer_and_iterate_as_the_index_map_did() {
    let mut ids = OrderIds::default();
    let mut map: IndexMap<OrderStrategyId, (usize, u64)> = IndexMap::new();
    let mut next = [1u64; 3];
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut draw = |n: u64| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) % n
    };
    let child = |n: u64| key((1 << 62) | n);
    let mut moved = false;
    for step in 0..30_000u64 {
        let lane = draw(3) as usize;
        let id = |n: u64| match lane {
            0 => key(n),
            m => OrderBrokerSimulator::mount_key(m - 1, Some(key(n))),
        };
        match draw(20) {
            // a new order of the lane, last
            0..=7 => {
                let k = id(next[lane]);
                next[lane] += 1;
                ids.insert(k, (lane, step));
                map.insert(k, (lane, step));
            }
            // a filed order forgotten, whichever lane holds it
            8..=16 if !map.is_empty() => {
                let k = *map.get_index(draw(map.len() as u64) as usize).expect("an entry").0;
                ids.shift_remove(&k);
                map.shift_remove(&k);
            }
            // a filed order filed again keeps its place
            17 if !map.is_empty() => {
                let k = *map.get_index(draw(map.len() as u64) as usize).expect("an entry").0;
                ids.insert(k, (9, step));
                map.insert(k, (9, step));
            }
            // an emulated child's key, filed or forgotten
            _ => {
                let k = child(draw(40) + 1);
                if draw(2) == 0 {
                    ids.insert(k, (7, step));
                    map.insert(k, (7, step));
                } else {
                    ids.shift_remove(&k);
                    map.shift_remove(&k);
                }
            }
        }
        let read: Vec<_> = ids.iter().map(|(k, v)| (*k, *v)).collect();
        let want: Vec<_> = map.iter().map(|(k, v)| (*k, *v)).collect();
        assert_eq!(read, want, "step {step}: the filing order");
        assert_eq!(ids.is_empty(), map.is_empty());
        let probe = id(draw(next[lane]) + 1);
        assert_eq!(ids.get(&probe), map.get(&probe), "step {step}: {probe:?}");
        assert_eq!(ids.contains_key(&probe), map.contains_key(&probe));
        moved |= ids.tables.sparse.keys().any(|k| k.get() & (1 << 62) == 0);
    }
    assert_eq!(ids.get(&key(u64::MAX - 5)), None, "a key no run files");
    assert!(ids.tables.lanes.iter().any(|l| l.start > 0), "a table dropped its front");
    assert!(moved, "an order still filed in a dropped front moved to the side map");
}
