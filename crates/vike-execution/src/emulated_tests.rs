use super::*;
use vike_model::OrderEventKind;
use vike_model::lease_codes::LeaseCoded;
use vike_model::strategy::OrderBrokerMock;
use vike_order_sessions::test_support::key;
use vike_venues::OrderEmulationKind;

pub(crate) fn id(n: u64) -> OrderStrategyId {
    OrderStrategyId::new(n).expect("not zero")
}

/// A fill of the order `child` names (`None`: an order of nobody's).
pub(crate) fn fill_of(child: Option<OrderStrategyId>, size: f64) -> Fill {
    Fill {
        side: 1,
        size,
        price: 100.0,
        commission: 0.0,
        timestamp: 0,
        is_maker: true,
        symbol: Default::default(),
        mode: vike_model::FillMode::Venue,
        order_strategy_id: child,
        rebalance_strategy_id: None,
    }
}

/// An event of the order `child` names, as an engine stamps it.
pub(crate) fn event_of(child: OrderStrategyId, kind: OrderEventKind) -> OrderEvent {
    OrderEvent { order_strategy_id: Some(child), rebalance_strategy_id: None, kind }
}

/// The children a law placed through `OrderBrokerMock`'s seam, as `(label, side, qty, price)`: each a plain limit
/// on the mount's own symbol (`SymbolId::OWN`). The `k`-th is the mock's id `k`.
pub(crate) fn child_limits(b: &OrderBrokerMock) -> Vec<(String, i32, f64, f64)> {
    let own = b.placed.iter().filter(|(symbol, ..)| *symbol == vike_model::SymbolId::OWN);
    own.filter_map(|(_, label, side, qty, order, reduce_only)| match order {
        OrderPlacement::Limit { price } if !reduce_only => {
            Some((label.clone(), *side, *qty, *price))
        }
        _ => None,
    })
    .collect()
}

/// A law's stop as a build before the numbers saved it: the derive's own serde, its variant's name.
struct ByName<'a, T>(&'a T);

impl<T: LeaseCoded> Serialize for ByName<'_, T> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        self.0.derived_serialize(s)
    }
}

/// **The pin of a law's saved stops.** For each of `every` (a stop's place, the stop, the document a build before
/// the numbers saved it as, typed by hand, and the figures it saves now where a coded enum inside them saves its own
/// number, `None` where they did not move): `state` (the law's state holding it under `key`) saves it as its place,
/// bare for a unit stop and `[place, figures]` for any other, with no name in the bytes; that save reads back as
/// itself, from its bytes and through its document; and the state a build before saved, its variant's name a msgpack
/// string in the bytes (the derive's own serde writes that very document, or its name over the figures as they save
/// now), reads as the same state. First the guard every coded enum owes
/// (`vike_model::lease_codes::first_misread_place`): its reader and its writer agree on a place.
pub(crate) fn saved_stops_are_numbers_and_their_names_still_read<T, State>(
    key: &str,
    state: impl Fn(T) -> State,
    every: Vec<(u64, T, serde_json::Value, Option<serde_json::Value>)>,
) where
    T: LeaseCoded + for<'de> vike_model::lease_codes::LeaseCodedRead<'de> + std::fmt::Debug,
    State: Serialize + serde::de::DeserializeOwned + PartialEq + std::fmt::Debug,
{
    assert_eq!(vike_model::lease_codes::first_misread_place::<T>(), None);
    let spells = |bytes: &[u8], name: &str| bytes.windows(name.len()).any(|w| w == name.as_bytes());
    for (place, stop, named, now) in every {
        let (name, figures) = match &named {
            serde_json::Value::Object(variant) => {
                let (name, figures) = variant.iter().next().expect("one variant");
                (name.as_str(), Some(figures))
            }
            unit => (unit.as_str().expect("a unit stop's name"), None),
        };
        let by_name =
            now.as_ref().map_or_else(|| named.clone(), |f| serde_json::json!({ name: f }));
        let derived = StrategyState::of(&ByName(&stop)).expect("encodes").to_json_value();
        assert_eq!(derived.as_ref(), Ok(&by_name), "{stop:?}: what the derive writes by its name");
        let figures = now.as_ref().or(figures);
        let coded =
            figures.map_or_else(|| serde_json::json!(place), |f| serde_json::json!([place, f]));
        let held = state(stop);
        let saved = StrategyState::of(&held).expect("encodes");
        let mut document = saved.to_json_value().expect("msgpack");
        assert_eq!(document[key], coded, "{name} is saved as its number");
        assert!(!spells(saved.bytes(), name), "{name}: no name in the saved bytes");
        assert_eq!(saved.read::<State>().as_ref(), Ok(&held), "{name}: a new save restores");
        let through = StrategyState::from_json_value(&document);
        assert_eq!(through.read::<State>().as_ref(), Ok(&held), "{name}: through its document too");
        document[key] = named.clone();
        let before = StrategyState::from_json_value(&document);
        assert!(spells(before.bytes(), name), "{name}: the older bytes spell its name");
        assert_eq!(
            before.read::<State>().as_ref(),
            Ok(&held),
            "{name}: saved by its name, the same"
        );
    }
}

/// The words of a law's end, the refusal or the stop it carries: what the law said in words before its end was typed
/// (TYP-1 part 2), for the tests that read a reason by its words.
pub(crate) fn ended_words(ended: Option<OrderEmulationEnded>) -> Option<String> {
    ended.map(|ended| match ended {
        OrderEmulationEnded::Stopped { why } => why.to_string(),
        OrderEmulationEnded::IcebergStopped { stop } => stop.to_string(),
        OrderEmulationEnded::ChaseStopped { stop } => stop.to_string(),
    })
}

/// **A law's end is no wider than it was while `Stopped` held words** (the refusal-frame spec's R8: a law returns it
/// on every drive pass of the live core): 40 bytes then, and its `Option` the same, as measured on the build before it
/// was typed (2026-12-26, a 64-bit target). The refusal and both stops ride in a `Box` (the iceberg's since a
/// `KeptError` carries its producer and its stop grew past 40), so it is a box and a tag: 16.
#[cfg(target_pointer_width = "64")]
#[test]
fn a_laws_end_keeps_the_size_it_had_while_it_held_words() {
    use std::mem::size_of;
    let sizes = (size_of::<OrderEmulationEnded>(), size_of::<Option<OrderEmulationEnded>>());
    assert_eq!(
        sizes,
        (16, 16),
        "the end and its Option: R8 keeps it no wider than before it was typed"
    );
}

fn chaser() -> OrderEmulationChaseConfig {
    OrderEmulationChaseConfig {
        side: 1,
        qty: 2.0,
        anchor: OrderPegAnchor::Best,
        offset: 0.0,
        refresh_threshold: 0.0,
        max_chase: None,
        timeout_ms: None,
    }
}

/// A law's child label IS its route's word: words for people, the same on both engines.
#[test]
fn each_laws_child_label_is_its_routes_word() {
    assert_eq!(chase::LABEL, OrderEmulationKind::Chase.as_word());
    assert_eq!(iceberg::LABEL, OrderEmulationKind::Iceberg.as_word());
}

#[test]
fn the_anchor_prices_each_side_and_the_offset_sign_is_aggressive_or_passive() {
    let (bid, ask) = (100.0, 102.0);
    assert_eq!(OrderPegAnchor::Best.price(1, bid, ask, 0.5), Some(100.5));
    assert_eq!(OrderPegAnchor::Best.price(-1, bid, ask, 0.5), Some(101.5));
    assert_eq!(OrderPegAnchor::Best.price(1, bid, ask, -0.5), Some(99.5), "negative is passive");
    assert_eq!(OrderPegAnchor::Mid.price(1, bid, ask, 0.0), Some(101.0));
    assert_eq!(OrderPegAnchor::Mid.price(-1, bid, ask, 0.25), Some(100.75));
    assert_eq!(OrderPegAnchor::Best.price(1, 0.0, ask, 0.0), None, "no bid side");
    assert_eq!(OrderPegAnchor::Mid.price(1, 103.0, ask, 0.0), None, "crossed book");
    assert_eq!(OrderPegAnchor::Best.price(1, bid, f64::NAN, 0.0), None);
    assert_eq!(OrderPegAnchor::Best.price(1, bid, ask, -100.0), None, "a price at or below zero");
    assert_eq!(OrderPegAnchor::parse("best"), Some(OrderPegAnchor::Best));
    assert_eq!(OrderPegAnchor::parse("mid"), Some(OrderPegAnchor::Mid));
    assert_eq!(OrderPegAnchor::parse("Mid"), None);
}

/// **Terms that cannot run are refused TYPED, each in the words it was refused in before** (TYP-1 part 2): a catalog
/// value whose words render back from its error alone, so a screen shows them from the id and its figures.
#[test]
fn the_configs_refuse_terms_that_cannot_run_typed_in_the_words_they_said_before() {
    use RefusalOrderEmulation as R;
    assert_eq!(chaser().validate(), Ok(()));
    let ice = OrderEmulationIcebergConfig { side: -1, total: 10.0, visible: 2.0, price: 50.0 };
    assert_eq!(ice.validate(), Ok(()));
    let chase = |c: OrderEmulationChaseConfig| c.validate();
    let iceberg = |c: OrderEmulationIcebergConfig| c.validate();
    let rows = [
        (
            chase(OrderEmulationChaseConfig { side: 0, ..chaser() }),
            R::Side { side: 0 },
            "side 0 must be 1 (buy) or -1 (sell)",
        ),
        (
            chase(OrderEmulationChaseConfig { qty: 0.0, ..chaser() }),
            R::Size { qty: 0.0 },
            "size 0 must be more than 0",
        ),
        (
            chase(OrderEmulationChaseConfig { offset: f64::INFINITY, ..chaser() }),
            R::Offset { offset: f64::INFINITY },
            "offset inf is not a number",
        ),
        (
            chase(OrderEmulationChaseConfig { refresh_threshold: -1.0, ..chaser() }),
            R::RefreshThreshold { refresh_threshold: -1.0 },
            "refresh_threshold -1 must be 0 or more",
        ),
        (
            chase(OrderEmulationChaseConfig { max_chase: Some(0.0), ..chaser() }),
            R::MaxChase { max_chase: 0.0 },
            "max_chase 0 must be more than 0",
        ),
        (
            chase(OrderEmulationChaseConfig { timeout_ms: Some(0), ..chaser() }),
            R::TimeoutMs { timeout_ms: 0 },
            "timeout_ms 0 must be more than 0",
        ),
        (
            iceberg(OrderEmulationIcebergConfig { visible: 11.0, ..ice }),
            R::Visible { visible: 11.0, total: 10.0 },
            "visible 11 must be more than 0 and at most total 10",
        ),
        (
            iceberg(OrderEmulationIcebergConfig { visible: 0.0, ..ice }),
            R::Visible { visible: 0.0, total: 10.0 },
            "visible 0 must be more than 0 and at most total 10",
        ),
        (
            iceberg(OrderEmulationIcebergConfig { price: 0.0, ..ice }),
            R::Price { price: 0.0 },
            "price 0 must be more than 0",
        ),
    ];
    for (refused, refusal, words) in rows {
        assert_eq!(refused, Err(refusal), "{words}");
        assert_eq!(refusal.to_string(), words);
        assert!(refusal.checked_error().is_some(), "{refusal:?} renders back from its error alone");
    }
    let nan = iceberg(OrderEmulationIcebergConfig { total: f64::NAN, ..ice }).unwrap_err();
    assert!(matches!(nan, R::Size { qty } if qty.is_nan()), "{nan:?}");
    assert_eq!(nan.to_string(), "size NaN must be more than 0");
    assert!(nan.checked_error().is_some(), "a figure that is no number renders back too");
}

/// Each `OrderEmulationUnderMinimum`'s number in a saved state: the saved format, for good. A number here NEVER
/// changes; a new variant takes the next one (the match does not compile until it has one).
fn under_place(under: &OrderEmulationUnderMinimum) -> u64 {
    match under {
        OrderEmulationUnderMinimum::Size { .. } => 0,
        OrderEmulationUnderMinimum::Notional { .. } => 1,
    }
}

/// **Why a child is under the minimum is saved as its NUMBER, and one a build before saved by its NAME reads as the
/// same** (the owner's «do» of 2026-12-21: a state carries our types' numbers; nothing is migrated): `[place,
/// figures]` in a law's state, never `size` or `notional`; its readable form (JSON) is still its name.
#[test]
fn why_a_child_is_under_the_minimum_is_saved_as_its_number_and_its_name_still_reads() {
    use serde_json::json;
    let size = OrderEmulationUnderMinimum::Size { qty: 0.5, min_qty: 0.75 };
    let notional = OrderEmulationUnderMinimum::Notional {
        qty: 10.0,
        price: 99.5,
        notional: 10.0,
        min_notional: 50.0,
    };
    let rows = [
        (size, "size", json!({ "qty": 0.5, "min_qty": 0.75 })),
        (
            notional,
            "notional",
            json!({ "qty": 10.0, "price": 99.5, "notional": 10.0, "min_notional": 50.0 }),
        ),
    ];
    // msgpack's first byte: a 2-array `[place, figures]` now, a 1-map `{name: figures}` before ("notional" is also a
    // field of its figures, so the bytes' words alone cannot tell the two apart).
    let (array_of_two, map_of_one) = (0x92, 0x81);
    for (under, name, figures) in rows {
        let saved = StrategyState::of(&under).expect("encodes");
        assert_eq!(
            saved.to_json_value(),
            Ok(json!([under_place(&under), figures])),
            "{name}: its number"
        );
        assert_eq!(
            saved.bytes().first(),
            Some(&array_of_two),
            "{name}: no name in the variant's place"
        );
        assert_eq!(
            saved.read::<OrderEmulationUnderMinimum>(),
            Ok(under),
            "{name}: a new save restores"
        );
        let before = StrategyState::from_json_value(&json!({ name: figures }));
        assert_eq!(
            before.bytes().first(),
            Some(&map_of_one),
            "{name}: the older bytes hold it by its name"
        );
        assert_eq!(
            before.read::<OrderEmulationUnderMinimum>(),
            Ok(under),
            "{name}: saved by its name, the same"
        );
        let readable = serde_json::to_value(under).expect("a readable form");
        assert_eq!(readable, json!({ name: figures }), "{name}: its readable form is its name");
    }
}

#[test]
fn a_slot_places_once_reprices_in_place_without_resizing_and_cancels_by_its_id() {
    let mut b = OrderBrokerMock::default();
    let mut slot = OrderEmulationChildSlot::default();
    assert!(slot.place(&mut b, "chase", 1, 2.0, 100.0));
    assert!(!slot.place(&mut b, "chase", 1, 2.0, 101.0), "a live child is never placed again");
    assert_eq!(child_limits(&b), vec![("chase".to_string(), 1, 2.0, 100.0)]);
    slot.reprice(&mut b, 100.0);
    assert!(b.modified.is_empty(), "an unchanged price sends nothing");
    slot.reprice(&mut b, 100.5);
    assert_eq!(b.modified, vec![(id(1), None, Some(100.5))], "by the id its place returned");
    slot.cancel(&mut b);
    assert_eq!(b.cancelled, vec![id(1)]);
    assert_eq!(slot, OrderEmulationChildSlot::default());
    slot.reprice(&mut b, 99.0);
    assert_eq!(b.modified.len(), 1, "a free slot re-prices nothing");
}

/// A refused re-price (`ModifyDenied`, `ModifyRejected`) did not move the child: the slot forgets the price it sent,
/// so the next re-price to the same target is sent again instead of being taken as done (decision 0305's defect 1).
#[test]
fn a_refused_reprice_is_sent_again_at_the_next_touch() {
    for refused in [
        OrderEventKind::ModifyDenied {
            error: vike_errors::NestedError::new(
                vike_model::RefusalOrderDenial::Halted.error_code(),
            ),
            denial: vike_model::RefusalOrderDenial::Halted,
        },
        OrderEventKind::ModifyRejected {
            error: vike_errors::NestedError::new(vike_errors::ErrorCode::UNSTATED),
        },
    ] {
        let mut b = OrderBrokerMock::default();
        let mut slot = OrderEmulationChildSlot::default();
        slot.place(&mut b, "chase", 1, 2.0, 100.0);
        assert!(slot.on_order_event(&event_of(id(1), OrderEventKind::Accepted)));
        slot.reprice(&mut b, 100.5);
        assert!(slot.on_order_event(&event_of(id(1), refused)));
        assert!(slot.live, "a refused modify ends nothing");
        slot.reprice(&mut b, 100.5);
        let sent = vec![(id(1), None, Some(100.5)); 2];
        assert_eq!(b.modified, sent, "the target is sent again");
    }
}

/// A fill counts for the child only when it names the child's id; its size filling, or its own terminal event,
/// frees the slot.
#[test]
fn a_slot_frees_when_its_size_has_filled_or_its_order_ends() {
    let mut b = OrderBrokerMock::default();
    let mut slot = OrderEmulationChildSlot::default();
    slot.place(&mut b, "slice", 1, 1.0, 100.0);
    slot.on_fill(&fill_of(Some(id(9)), 1.0));
    slot.on_fill(&fill_of(None, 1.0));
    assert!(slot.live && slot.filled == 0.0, "a fill of another order is not the child's");
    slot.on_fill(&fill_of(Some(id(1)), 0.7));
    slot.on_fill(&fill_of(Some(id(1)), 0.2));
    assert!(slot.live);
    slot.on_fill(&fill_of(Some(id(1)), 0.1));
    assert!(!slot.live, "0.7 + 0.2 + 0.1 fills a 1.0 child though the float sum is below 1.0");
    slot.place(&mut b, "slice", 1, 1.0, 100.0);
    let canceled = event_of(
        id(2),
        OrderEventKind::Canceled { cause: vike_model::events::CancelCause::Venue, error: None },
    );
    assert!(slot.on_order_event(&canceled));
    assert!(!slot.live);
}

/// After a restart the engine names a child the saved state does not hold (placed after the last save): its first
/// sign of life adopts it, terms unknown, and it is re-priced by its id, never placed again. Outside a restart, and
/// for an event naming no order, nothing is adopted.
#[test]
fn a_child_the_state_saved_predates_is_adopted_and_then_repriced_not_resubmitted() {
    let mut b = OrderBrokerMock::default();
    let mut slot = OrderEmulationChildSlot::default();
    assert!(!slot.on_order_event(&event_of(id(5), OrderEventKind::Accepted)), "no restart");
    slot.restored();
    let unnamed =
        OrderEvent { order_strategy_id: None, ..event_of(id(5), OrderEventKind::Accepted) };
    assert!(!slot.on_order_event(&unnamed), "an event naming no order is not the slot's");
    assert!(!slot.live);
    assert!(slot.on_order_event(&event_of(id(5), OrderEventKind::Accepted)));
    assert_eq!((slot.live, slot.price, slot.qty), (true, None, None), "adopted, terms unknown");
    slot.on_fill(&fill_of(Some(id(5)), 5.0));
    assert!(slot.live, "an adopted child of unknown size is freed only by its terminal event");
    slot.reprice(&mut b, 100.0);
    assert!(child_limits(&b).is_empty());
    assert_eq!(b.modified, vec![(id(5), None, Some(100.0))]);
    let saved = serde_json::to_value(&slot).unwrap();
    assert_eq!(saved["child"], serde_json::json!(5), "the id as a plain number");
    assert_eq!(
        serde_json::from_value::<OrderEmulationChildSlot>(saved).unwrap(),
        slot,
        "save_state carries the slot, its child's id included"
    );
    assert!(slot.on_order_event(&event_of(id(5), OrderEventKind::Filled)));
    assert!(!slot.live);
}

/// While a restored slot awaits, the end of a child it does not hold is the engine's word only when it holds none
/// (the one placed after the save ended while the node was down): it awaits no more. A slot holding its own
/// child waits for THAT child's word.
#[test]
fn a_restored_slot_ends_its_wait_on_a_missed_childs_end_only_when_it_holds_none() {
    let mut b = OrderBrokerMock { now: 1_000, ..Default::default() };
    let gone = event_of(
        id(4),
        OrderEventKind::Canceled { cause: vike_model::events::CancelCause::Venue, error: None },
    );

    let mut slot = OrderEmulationChildSlot { live: true, child: Some(id(3)), ..Default::default() };
    slot.restored();
    assert!(!slot.on_order_event(&gone), "another child's end: its own fate is still unknown");
    assert!(!slot.confirmed(&mut b, ADOPTION_DEADLINE_MS) && slot.live);

    let mut slot = OrderEmulationChildSlot::default();
    slot.restored();
    assert!(slot.on_order_event(&gone), "the missed child ended");
    assert!(slot.confirmed(&mut b, ADOPTION_DEADLINE_MS), "it awaits no more");
    assert!(slot.place(&mut b, "chase", 1, 2.0, 100.0));
}

/// Every child has its own id, so the slot matches an event by it: a late event of the previous child, or of any
/// child but the one it holds, neither frees nor ends it.
#[test]
fn a_late_event_of_an_older_child_neither_frees_nor_ends_the_current_one() {
    let mut b = OrderBrokerMock::default();
    let mut slot = OrderEmulationChildSlot::default();
    slot.place(&mut b, "slice", 1, 1.0, 100.0);
    assert!(slot.on_order_event(&event_of(id(1), OrderEventKind::Accepted)));
    slot.on_fill(&fill_of(Some(id(1)), 1.0));
    assert!(!slot.live, "its size filled: the fill names it");
    assert!(!slot.on_order_event(&event_of(id(1), OrderEventKind::Filled)), "freed already");
    slot.place(&mut b, "slice", 1, 1.0, 100.0);
    for late in [
        OrderEventKind::Filled,
        OrderEventKind::Canceled { cause: vike_model::events::CancelCause::Venue, error: None },
    ] {
        assert!(!slot.on_order_event(&event_of(id(1), late)), "the previous child's straggler");
    }
    assert!(slot.live, "child 2 still rests");
    assert!(slot.on_order_event(&event_of(id(2), OrderEventKind::Accepted)));
    let rejected = OrderEventKind::Rejected {
        error: vike_errors::NestedError::new(vike_errors::ErrorCode::UNSTATED),
        cause: None,
    };
    assert!(!slot.on_order_event(&event_of(id(9), rejected)));
    assert!(slot.live);
    assert!(slot.on_order_event(&event_of(id(2), OrderEventKind::Filled)));
    assert!(!slot.live);
}

/// A slot restored from saved state FREE: before the engine names a child, a market hook places nothing, because a
/// child placed after the last save may be resting; the event adopts it. A slot restored holding its child is
/// re-priced by that child's id and confirmed by its event. A state saved before the id reads as a child with no
/// id: nothing is sent to it until the engine names it.
#[test]
fn a_restored_slot_places_nothing_until_the_engine_names_a_child() {
    let mut b = OrderBrokerMock { now: 1_000, ..Default::default() };
    let mut slot = OrderEmulationChildSlot::default();
    slot.restored();
    assert!(!slot.confirmed(&mut b, ADOPTION_DEADLINE_MS), "a quote before the event");
    assert!(!slot.place(&mut b, "chase", 1, 2.0, 100.0));
    assert!(
        child_limits(&b).is_empty(),
        "nothing goes out beside a child the saved state predates"
    );
    assert!(!serde_json::to_value(&slot).unwrap().to_string().contains("await"), "never saved");
    assert!(slot.on_order_event(&event_of(id(7), OrderEventKind::Accepted)));
    assert!(slot.live, "adopted");
    assert!(slot.confirmed(&mut b, ADOPTION_DEADLINE_MS), "the engine named it");
    assert!(b.cancelled.is_empty());

    // Restored LIVE under its own id and then named by the engine: the child stays, at its saved price.
    let mut slot = OrderEmulationChildSlot {
        live: true,
        price: Some(100.0),
        qty: Some(2.0),
        child: Some(id(3)),
        ..Default::default()
    };
    slot.restored();
    slot.reprice(&mut b, 100.5);
    assert_eq!(b.modified, vec![(id(3), None, Some(100.5))], "a restored live child is re-priced");
    assert!(slot.on_order_event(&event_of(id(3), OrderEventKind::Accepted)));
    assert!(slot.confirmed(&mut b, ADOPTION_DEADLINE_MS));
    assert_eq!((slot.live, slot.price), (true, Some(100.5)));

    // A state saved before the id: live, no id; nothing is sent to it, and the engine's word adopts it.
    let before = serde_json::json!({
        "live": true, "price": 100.0, "qty": 2.0, "filled": 0.0,
        "order_client_id": "c1", "previous_order_client_id": "c0",
    });
    let mut slot: OrderEmulationChildSlot = serde_json::from_value(before).unwrap();
    assert_eq!((slot.live, slot.child), (true, None));
    slot.restored();
    slot.reprice(&mut b, 101.0);
    assert_eq!(b.modified.len(), 1, "no id to re-price by");
    assert!(slot.on_order_event(&event_of(id(4), OrderEventKind::Accepted)));
    slot.reprice(&mut b, 101.0);
    assert_eq!(b.modified.last(), Some(&(id(4), None, Some(101.0))));
}

/// No event within the deadline: the restored child is taken as gone, pulled by its id first so the next child can
/// never stand beside it; a slot that holds no child pulls nothing.
#[test]
fn the_adoption_deadline_releases_a_restored_slot_after_pulling_its_child() {
    let mut b = OrderBrokerMock { now: 1_000, ..Default::default() };
    b.ids.resume_above(id(3));
    let mut slot = OrderEmulationChildSlot {
        live: true,
        price: Some(100.0),
        qty: Some(2.0),
        child: Some(id(3)),
        ..Default::default()
    };
    slot.restored();
    assert!(!slot.confirmed(&mut b, 5_000), "the clock starts at the first hook");
    b.now = 5_999;
    assert!(!slot.confirmed(&mut b, 5_000));
    b.now = 6_000;
    assert!(!slot.confirmed(&mut b, 5_000), "the deadline: pulled, nothing placed yet");
    assert_eq!(b.cancelled, vec![id(3)]);
    assert!(!slot.live && slot.price.is_none());
    assert!(slot.confirmed(&mut b, 5_000), "the next hook places");
    assert!(slot.place(&mut b, "chase", 1, 2.0, 100.0));
    assert_eq!(child_limits(&b).len(), 1);

    // Cancelling while it awaits pulls the child it holds; a slot holding none sends nothing.
    let mut slot = OrderEmulationChildSlot { live: true, child: Some(id(8)), ..Default::default() };
    slot.restored();
    slot.cancel(&mut b);
    let mut slot = OrderEmulationChildSlot::default();
    slot.restored();
    slot.cancel(&mut b);
    assert_eq!(b.cancelled, vec![id(3), id(8)]);
}

/// A LATE first pass, after the deadline gave the restored child up: the given-up child's own event takes it back
/// while the slot is still free, so nothing is placed beside it; once a new child rests, the old one's event is a
/// straggler, and any refusal of the new child is the slot's.
#[test]
fn a_late_pass_hands_back_the_restored_child_the_deadline_gave_up() {
    let given_up = |b: &mut OrderBrokerMock| {
        let mut slot =
            OrderEmulationChildSlot { live: true, child: Some(id(41)), ..Default::default() };
        slot.restored();
        assert!(!slot.confirmed(b, 5_000));
        b.now += 5_000;
        assert!(!slot.confirmed(b, 5_000), "the deadline gives child 41 up");
        slot
    };

    let mut b = OrderBrokerMock { now: 1_000, ..Default::default() };
    b.ids.resume_above(id(41));
    let mut slot = given_up(&mut b);
    assert!(slot.on_order_event(&event_of(id(41), OrderEventKind::Accepted)), "taken back");
    assert!(slot.live && slot.confirmed(&mut b, 5_000));
    assert!(!slot.place(&mut b, "slice", 1, 1.0, 100.0), "no twin beside it");
    assert!(
        slot.on_order_event(&event_of(id(41), OrderEventKind::Filled)) && !slot.live,
        "its death is its own"
    );

    let mut slot = given_up(&mut b);
    assert!(slot.confirmed(&mut b, 5_000) && slot.place(&mut b, "slice", 1, 1.0, 100.0));
    let new = b.ids.last().expect("placed");
    assert!(
        !slot.on_order_event(&event_of(id(41), OrderEventKind::Accepted)),
        "a new child rests: child 41's event is stale"
    );
    let denial = vike_model::RefusalOrderDenial::OverMaxNotional;
    let other = OrderEventKind::Denied {
        error: vike_errors::NestedError::new(denial.error_code()),
        denial,
    };
    assert!(slot.on_order_event(&event_of(new, other)), "a refusal of its child is the slot's");
    assert!(!slot.live);
}

/// **A state that does not ENCODE is saved as one that does not read, never as none** (decision 0275 item
/// 7's amendment): the journal's document is [`STATE_UNSAVED`], not the `null` a fresh parent restores
/// from, so after a restart each law ends its parent (and pulls its child on the next hook) instead of
/// working the whole size again beside the child still resting.
#[test]
fn a_state_that_does_not_encode_is_saved_as_one_that_ends_the_parent_at_the_restart() {
    // a law's state always encodes, so the stand-in each law's `state_saved` falls back to is taken directly
    let document = state_unsaved(chase::LABEL, key("parent-1"), "refused")
        .to_json_value()
        .expect("the journal keeps it as a JSON document");
    assert_eq!(document, serde_json::Value::from(STATE_UNSAVED), "never the journal's `null`");

    let request = OrderRequest {
        order_client_id: key("parent-1"),
        side: 1,
        qty: 2.0,
        price: Some(100.0),
        display_quantity: Some(1.0),
        ..Default::default()
    };
    for route in [OrderEmulationKind::Chase, OrderEmulationKind::Iceberg] {
        let mut law = OrderEmulationLaw::of(&request, route, i64::MAX);
        assert_eq!(law.ended(), None, "{route:?} works the parent");
        let refused = law
            .hooks::<OrderBrokerMock>()
            .load_state(&StrategyState::from_json_value(&document))
            .expect_err("the unsaved state is refused");
        assert_eq!(
            ended_words(law.ended()).as_deref(),
            Some(refused.reason()),
            "{route:?}: the restore ends the parent"
        );
    }
}

/// **The Canceled a strategy hears for a parent its law ended short carries the law's end TYPED** (`law_ended`, both
/// engines; the live core journals the same code): a chaser's stop as `ChaseStopped`, a refusal as `Stopped`, each
/// with what it carries, never words.
#[test]
fn the_end_a_strategy_hears_carries_the_laws_stop_or_refusal_typed() {
    let stop = chase::OrderEmulationChaseStop::ChildPulled { filled: 0.5, qty: 2.0 };
    for (ended, id) in [
        (
            OrderEmulationEnded::ChaseStopped { stop: Box::new(stop) },
            OrderEmulationEndedId::ChaseStopped,
        ),
        (
            OrderEmulationEnded::Stopped { why: Box::new(RefusalOrderEmulation::BarRun) },
            OrderEmulationEndedId::Stopped,
        ),
    ] {
        let vike_model::OrderEventKind::Canceled { cause, error: Some(error) } =
            crate::execution_engine::law_ended(&ended)
        else {
            panic!("{ended:?}: a Canceled with its error");
        };
        assert_eq!(cause, vike_model::events::CancelCause::Node, "{ended:?}");
        assert_eq!(error.written(), ended.error_code(), "{ended:?}: the end's own code");
        assert_eq!(error.written().id, id.number(), "{ended:?}");
        assert!(ended.checked_error().is_some(), "{ended:?} renders back from its error alone");
    }
}
