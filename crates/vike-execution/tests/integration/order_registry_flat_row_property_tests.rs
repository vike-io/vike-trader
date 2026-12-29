//! Property suite for a history registry's FLAT rows (`crates/vike-execution/src/execution_engine/order_registry.rs`'s
//! `OrderRegistry`, its module doc's "A flat row"; plan D's N7): a freeing registry that registers its numbered orders
//! flat and steps them by the paper book's typed answers answers what the same registry answers holding each order as
//! its record, stepped by the record's own `OrderRecord::take_book_step` and `OrderRecord::take_book_fill`.
//!
//! The law, checked after EVERY step of a random walk of numbered registrations, typed steps and fills (taken or
//! refused by the one table), writes by record (a cancel's or an expiry's: the flat row turns into its record), modifies
//! written in place (`OrderRegistry::modify_terms_at`, a history core's plain modify) against the record twin's
//! `OrderRecord::apply_valued` of the `OrderModified` naming the same terms, frees by number and clones, asked by position and by number only (a first ask by name files the registry by text, after
//! which nothing registers flat):
//! 1. Each step's answer: whether the table took it, whether a free freed.
//! 2. `len`, `span`, `keys`, `live_positions` and `live`: the same orders in the same order, each one's figures bit for
//!    bit.
//! 3. Per position below `span`: `figures_at`, `key_at`, `plain_at` and the handle's number; per number held:
//!    `position_of` and `status_by_core_id`.
//!
//! At the end every order read by record (`iter`, which builds a flat row's) is the record twin's, and so is
//! `status_of` of every id, freed ones too.
//!
//! FAILURE POLICY: a counterexample is a REAL finding about the flat row; commit the seed beside this file as
//! `order_registry_flat_row_property_tests.proptest-regressions`. No wall clock is read.

use proptest::prelude::*;
use vike_execution::execution_engine::{OrderFigures, OrderRegistry};
use vike_execution::{OrderCoreId, OrderSlab};
use vike_model::{
    ContractValue, LifecycleStep, OrderClientId, OrderRecord, OrderRequest, OrderStatus, Venue,
};
use vike_order_sessions::OrderSessions;

/// The pool's size: few enough ids that an id is registered again after its order was freed.
const NAMES: usize = 12;

/// What a write by record sets (a cancel's, an expiry's, a refusal's, a trigger's status).
const WRITTEN: [OrderStatus; 5] = [
    OrderStatus::Canceled,
    OrderStatus::Expired,
    OrderStatus::Rejected,
    OrderStatus::Triggered,
    OrderStatus::PendingCancel,
];

#[derive(Debug, Clone)]
enum Step {
    /// `name`'s order is registered under a new number, sold when `sell`, at the clock `at`.
    Register {
        name: usize,
        sell: bool,
        at: i64,
    },
    /// The book answers `name`'s order `Submitted`, or `Accepted` when `accepted`.
    Answer {
        name: usize,
        accepted: bool,
    },
    /// The book fills `qty` of `name`'s order at `price`, its last fill when `full`, valued `per_unit` a unit.
    Fill {
        name: usize,
        full: bool,
        qty: f64,
        price: f64,
        per_unit: f64,
    },
    /// `name`'s order, while modifiable, takes a modify of its size to `qty` and its price to `price` (`None`: kept).
    Modify {
        name: usize,
        qty: Option<f64>,
        price: Option<f64>,
    },
    /// `name`'s order is written by record to `status`.
    Write {
        name: usize,
        status: OrderStatus,
    },
    /// The core frees `name`'s order past its linger, by its number.
    Free {
        name: usize,
    },
    Clone,
}

fn arb_step() -> impl Strategy<Value = Step> {
    let name = 0..NAMES;
    prop_oneof![
        4 => (name.clone(), any::<bool>(), 0i64..1_000_000)
            .prop_map(|(name, sell, at)| Step::Register { name, sell, at }),
        4 => (name.clone(), any::<bool>()).prop_map(|(name, accepted)| Step::Answer { name, accepted }),
        5 => (
            name.clone(),
            any::<bool>(),
            prop::sample::select(vec![0.25, 0.5, 1.0, 1.75]),
            prop::sample::select(vec![99.5, 100.0, 101.25, 0.1 + 0.2]),
            prop::sample::select(vec![1.0, 0.5, 100.0]),
        )
            .prop_map(|(name, full, qty, price, per_unit)| Step::Fill { name, full, qty, price, per_unit }),
        3 => (
            name.clone(),
            prop::option::of(prop::sample::select(vec![0.5, 1.0, 3.0])),
            prop::option::of(prop::sample::select(vec![98.5, 100.0, 0.1 + 0.2])),
        )
            .prop_map(|(name, qty, price)| Step::Modify { name, qty, price }),
        1 => (name.clone(), prop::sample::select(WRITTEN.to_vec()))
            .prop_map(|(name, status)| Step::Write { name, status }),
        3 => name.prop_map(|name| Step::Free { name }),
        1 => Just(Step::Clone),
    ]
}

/// `order`'s figures as comparable bits.
fn bits(order: OrderFigures<'_>) -> (OrderRequest, OrderStatus, u64, u64, bool) {
    (
        order.request.clone(),
        order.status,
        order.filled_qty.to_bits(),
        order.average_fill_price.to_bits(),
        order.lifetime_unknown,
    )
}

/// Laws 2 and 3, asking `flat` and `kept` nothing by name.
fn check(
    flat: &OrderRegistry<OrderSessions>,
    kept: &OrderRegistry<OrderSessions>,
    numbers: &[Option<OrderCoreId>],
) -> Result<(), TestCaseError> {
    prop_assert_eq!((flat.len(), flat.span()), (kept.len(), kept.span()), "len and span");
    prop_assert!(flat.keys().eq(kept.keys()), "keys");
    prop_assert!(flat.live_positions().eq(kept.live_positions()), "live positions");
    let live = |r: &OrderRegistry<OrderSessions>| {
        r.live_positions().map(|at| (r.key_at(at), r.figures_at(at).map(bits))).collect::<Vec<_>>()
    };
    prop_assert_eq!(live(flat), live(kept), "live");
    for at in 0..=flat.span() {
        prop_assert_eq!(flat.figures_at(at).map(bits), kept.figures_at(at).map(bits), "at {}", at);
        prop_assert_eq!(flat.key_at(at), kept.key_at(at), "key at {}", at);
        prop_assert_eq!(flat.plain_at(at), kept.plain_at(at), "plain at {}", at);
        let number = |r: &OrderRegistry<OrderSessions>| r.handle(at).map(|h| h.order_core_id);
        prop_assert_eq!(number(flat), number(kept), "number at {}", at);
    }
    for &number in numbers.iter().flatten() {
        prop_assert_eq!(flat.position_of(number), kept.position_of(number), "position_of");
        prop_assert_eq!(
            flat.status_by_core_id(number),
            kept.status_by_core_id(number),
            "status_by_core_id"
        );
    }
    prop_assert!(!flat.filed_by_key() && !kept.filed_by_key(), "asked nothing by key");
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 512, ..ProptestConfig::default() })]

    /// **A flat row answers what its record answers, after every step** (the module doc's "A flat row").
    #[test]
    fn a_flat_row_answers_what_its_record_answers(
        steps in prop::collection::vec(arb_step(), 1..200),
    ) {
        let ids: Vec<OrderClientId> = (0..NAMES).map(|n| OrderClientId::new(&format!("o{n}"))).collect();
        let keys: Vec<vike_model::orders::client_id::OrderIdKey> =
            ids.iter().map(|id| vike_order_sessions::test_support::key(id.as_str())).collect();
        let mut numbers: Vec<Option<OrderCoreId>> = vec![None; NAMES];
        let mut slab: OrderSlab<usize> = OrderSlab::default();
        let (mut flat, mut kept) = (OrderRegistry::<OrderSessions>::default(), OrderRegistry::<OrderSessions>::default());
        flat.share_sessions(vike_order_sessions::test_support::table());
        kept.share_sessions(vike_order_sessions::test_support::table());
        flat.free_finished();
        kept.free_finished();
        for step in &steps {
            match step.clone() {
                Step::Register { name, sell, at } => {
                    if numbers[name].is_some_and(|n| kept.position_of(n).is_some()) {
                        continue; // held: a flat registration is a new number's
                    }
                    let number = slab.insert(name);
                    numbers[name] = Some(number);
                    let request = OrderRequest {
                        order_client_id: keys[name],
                        venue: Venue::Sim,
                        symbol: "BTCUSDT".into(),
                        side: if sell { -1 } else { 1 },
                        qty: 2.0,
                        ..Default::default()
                    };
                    prop_assert!(flat.takes_flat(number), "a new number registers flat");
                    let (got, _) = flat.insert_flat(Box::new(request.clone()), number, None, at);
                    let record = OrderRecord { created_ms: Some(at), ..OrderRecord::new(request) };
                    let (want, old) = kept.insert_full_as(keys[name], record, Some(number));
                    prop_assert_eq!((got, old), (want, None), "registered at one position");
                }
                Step::Answer { name, accepted } => {
                    let Some(at) = numbers[name].and_then(|n| kept.position_of(n)) else { continue };
                    let step = if accepted { LifecycleStep::Accepted } else { LifecycleStep::Submitted };
                    let took = match flat.take_flat_book_step(at, step) {
                        Some(took) => took,
                        None => flat.get_index_mut(at).is_some_and(|o| o.take_book_step(step).is_ok()),
                    };
                    let want = kept.get_index_mut(at).is_some_and(|o| o.take_book_step(step).is_ok());
                    prop_assert_eq!(took, want, "the table took {:?}", step);
                }
                Step::Fill { name, full, qty, price, per_unit } => {
                    let Some(at) = numbers[name].and_then(|n| kept.position_of(n)) else { continue };
                    let step = if full { LifecycleStep::Filled } else { LifecycleStep::PartiallyFilled };
                    let value = ContractValue::linear(per_unit);
                    let took = match flat.take_flat_book_fill(at, step, qty, price, value) {
                        Some(took) => took,
                        None => flat
                            .get_index_mut(at)
                            .is_some_and(|o| o.take_book_fill(step, qty, price, value).is_ok()),
                    };
                    let want = kept
                        .get_index_mut(at)
                        .is_some_and(|o| o.take_book_fill(step, qty, price, value).is_ok());
                    prop_assert_eq!(took, want, "the table took {:?}", step);
                }
                Step::Modify { name, qty, price } => {
                    let Some(at) = numbers[name].and_then(|n| kept.position_of(n)) else { continue };
                    let Some(order) = kept.get_index_mut(at) else { continue };
                    if !order.status.is_modifiable() {
                        continue; // the plain modify asks `is_modifiable` first
                    }
                    let modified = vike_model::events::OrderModified {
                        order_client_id: keys[name],
                        venue_order_id: None,
                        new_qty: qty,
                        new_price: price,
                        new_trigger_price: None,
                        timestamp: 0,
                    };
                    let prices = vike_model::modified_prices(&order.request.order_type, price, None);
                    let event = vike_model::events::Event::OrderModified(modified);
                    prop_assert!(order.apply_valued(&event, ContractValue::linear(1.0)).is_ok(), "a modify applies");
                    prop_assert!(flat.modify_terms_at(at, qty, prices), "written in place");
                }
                Step::Write { name, status } => {
                    let Some(at) = numbers[name].and_then(|n| kept.position_of(n)) else { continue };
                    for registry in [&mut flat, &mut kept] {
                        if let Some(order) = registry.get_index_mut(at) {
                            order.status = status;
                        }
                    }
                }
                Step::Free { name } => {
                    let Some(number) = numbers[name] else { continue };
                    let freed = flat.free_finished_core_id(number);
                    prop_assert_eq!(freed, kept.free_finished_core_id(number), "freed");
                }
                Step::Clone => {
                    flat = flat.clone();
                    kept = kept.clone();
                }
            }
            check(&flat, &kept, &numbers)?;
        }
        // by record and by name, last: the records a read builds, and every id's status, freed ones too
        let records = |r: &OrderRegistry<OrderSessions>| {
            r.iter().map(|(id, order)| (id, (**order).clone())).collect::<Vec<_>>()
        };
        prop_assert_eq!(records(&flat), records(&kept), "every record");
        for (id, key) in ids.iter().zip(&keys) {
            prop_assert_eq!(flat.status_of(key), kept.status_of(key), "status_of {}", id.as_str());
        }
    }
}
