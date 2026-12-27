//! **Every order's key is filed where it is numbered** (decision 0317: a text becomes a number once, where it enters),
//! white-box on the test thread: an order numbered by each way in (an operator's own id, a restored linked leg and an
//! ownership seed, a history core's text mint, a refusal id, a store's key) is read by its number as its KEY
//! (`CoreThread::key_of_leg`, what every linked leg an engine is told is read by), and the read parses nothing. Before,
//! such an order kept its text alone and every read by number rendered it and parsed it again. Debug builds count every
//! parse a thread makes (`vike_model::orders::client_id::parses_on_this_thread`), and the core runs on the test thread.
#![cfg(debug_assertions)]

use super::*;
use crate::runtime::CoreConfig;
use crate::runtime::test_support::{core_of, core_with, oid, sim_engine_with, test_core};
use vike_execution::testing::RecordingClient;
use vike_model::orders::client_id::parses_on_this_thread;
use vike_model::{OrderBracket, OrderIntent, OrderRequest, OrderType, Venue};

type Core = crate::runtime::CoreThread<RecordingClient>;

/// `order`'s key read by its number, and how many texts the read parsed on this thread.
fn read_key(core: &Core, order: OrderCoreId) -> (OrderIdKey, u64) {
    let mark = parses_on_this_thread();
    let key = core.key_of_leg(order);
    (key, parses_on_this_thread() - mark)
}

/// The key of a text the core's table already holds, asked without a parse (`OrderSessions::lookup`).
fn held_key(core: &Core, text: &str) -> OrderIdKey {
    core.key_lookup(text).expect("the core's table holds the text")
}

fn bracket() -> OrderIntent {
    OrderIntent::Bracket(Box::new(OrderBracket {
        venue: Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        entry_price: Some(100.0),
        stop_loss: 90.0,
        take_profit: 110.0,
        account: None,
        order_client_id: None,
    }))
}

/// An operator's order that names its own id: numbered under the key its door gave it, which its facts file beside
/// its text, so a read by its number parses nothing.
#[test]
fn an_operators_own_id_is_read_by_the_key_its_door_gave() {
    let mut core = test_core();
    let key = core.key_of_name("op-own-1");
    core.apply_intent(
        OrderIntent::Submit(Box::new(OrderRequest {
            venue: Venue::Sim,
            symbol: "BTCUSDT".into(),
            side: 1,
            qty: 1.0,
            price: Some(100.0),
            order_type: OrderType::Limit,
            order_client_id: key,
            ..Default::default()
        })),
        1,
    );
    let order = core.number_of_key(Some(0), key).expect("the order is numbered");
    assert!(core.hot.orders.keeps_text(order), "PREMISE: an explicit id keeps its text");
    assert_eq!(read_key(&core, order), (key, 0), "read by its filed key, nothing parsed");
}

/// A restored OCO pair (a `Snapshot`'s contingency rows, by text) and an ownership seed: each text is parsed where it
/// is re-filed, and every read of a linked leg by its number after that parses nothing.
#[test]
fn a_restored_linked_leg_is_read_by_the_key_its_restore_parsed() {
    let mut core = test_core();
    let leg = |own: &str, other: &str| vike_journal::JournalSnapshotContingency {
        order_client_id: oid(own),
        parent: None,
        linked: vec![oid(other)],
        active: true,
        held_request: None,
        contingency_type: Some(vike_model::ContingencyType::Oco),
    };
    core.restore_contingencies(vec![leg("oco-a", "oco-b"), leg("oco-b", "oco-a")]);
    let seeded = core.set_mount_of_name(&oid("owned-1"), 0);
    assert!(core.book_named("oco-a") && core.book_named("oco-b"), "PREMISE: the book links both");
    let a = core.number_named("oco-a").expect("a restored leg is numbered");
    let b = core.number_named("oco-b").expect("its sibling too");
    for (order, text) in [(a, "oco-a"), (b, "oco-b"), (seeded, "owned-1")] {
        assert_eq!(read_key(&core, order), (held_key(&core, text), 0), "{text}: nothing parsed");
    }
}

/// A history core mints a bracket's legs WITH their text (its registry finds them by number, so no key was filed for
/// them): each leg's key is the one its mint built, filed at its birth and read with no parse.
#[test]
fn a_history_cores_text_mint_is_read_by_the_key_its_mint_built() {
    let mut engine = sim_engine_with(RecordingClient::default());
    engine.registry.free_finished();
    let mut core = core_of(engine, Vec::new(), CoreConfig::default());
    let legs = core.apply_intent(bracket(), 1);
    assert_eq!(legs.len(), 3, "the bracket's three legs");
    for name in &legs {
        assert!(!name.is_empty(), "PREMISE: a history core mints a bracket's legs with their text");
        let order = core.number_named(name.as_str()).expect("each leg is numbered");
        assert_eq!(read_key(&core, order), (held_key(&core, name.as_str()), 0), "{name}");
    }
}

/// A refusal id under a v2 session (every production one; decision 0317's amendment of 2026-12-24): its key is BUILT
/// at its mint from the core's refusal row and its sequence, nothing parsed, and is the key its text parses to (the
/// first numbers and a large one, under two sessions). However many are minted, none is filed as a foreign id (the
/// table is the process's test table, so it is searched for the texts, never counted). It is numbered and read by
/// that key with no parse after.
#[test]
fn a_refusal_id_is_read_by_the_key_its_mint_built() {
    let fixed = CoreConfig {
        order_client_id_session: Some(("W00000000abcd".into(), 0)),
        ..CoreConfig::default()
    };
    for mut core in [test_core(), core_with(fixed)] {
        let session = core.hot.order_client_id_gen.session_str().to_string();
        assert!(core.hot.order_client_id_gen.is_v2(), "PREMISE: {session} is a v2 session");
        let mark = parses_on_this_thread();
        let mut minted = Vec::new();
        for n in [0, 1, 1 << 40] {
            core.cold.refusal_sequence = n;
            let (id, key) = core.mint_refusal_id();
            assert_eq!(id.as_str(), format!("{session}r{n}"), "the text its session mints");
            assert_eq!(held_key(&core, id.as_str()), key, "{id}: the key its text parses to");
            minted.push(id.to_string());
        }
        minted.extend((0..100).map(|_| core.mint_refusal_id().0.to_string()));
        let (id, key) = core.mint_refusal_id();
        let refused = core.set_mount_of_refusal((&id, key), 0);
        assert_eq!(parses_on_this_thread(), mark, "{session}: minted and numbered, nothing parsed");
        assert_eq!(read_key(&core, refused), (key, 0), "nothing parsed after");
        let sessions = core.hot.engine.registry.sessions();
        let foreign: Vec<String> = (0..sessions.foreign_ids() as u64)
            .filter_map(|n| sessions.foreign_of(n))
            .map(|id| id.to_string())
            .collect();
        assert!(
            minted.iter().all(|id| !foreign.contains(id)),
            "{session}: no refusal is a foreign id"
        );
    }
}

/// The fallback `mint_refusal_id` keeps, as `mint_arm_id` does: a v1 session's refusal id is written and parsed ONCE
/// at its mint, into the session's refusal row (a key of ours); a session not of the generator's shape (a test's
/// `sess`) has no row, so its refusal id is a foreign key, as before. Either is numbered and read by that key with no
/// parse after.
#[test]
fn a_refusal_id_of_a_v1_or_off_shape_session_is_parsed_once_at_its_mint() {
    for (session, ours) in [("cafef00d", true), ("sess", false)] {
        let mut core = core_with(CoreConfig {
            order_client_id_session: Some((session.into(), 0)),
            ..CoreConfig::default()
        });
        let mark = parses_on_this_thread();
        let (id, key) = core.mint_refusal_id();
        assert_eq!(
            parses_on_this_thread() - mark,
            1,
            "{session}: its text parsed once, at its mint"
        );
        assert_eq!(id.as_str(), format!("{session}r0"), "the text its session mints");
        assert_eq!(key.is_ours(), ours, "{session}");
        let mark = parses_on_this_thread();
        let refused = core.set_mount_of_refusal((&id, key), 0);
        assert_eq!(parses_on_this_thread(), mark, "numbered by the key its mint built");
        assert_eq!(read_key(&core, refused), (key, 0), "nothing parsed after");
        assert_eq!(held_key(&core, id.as_str()), key, "the key names its text");
    }
}

/// An order a store holds by KEY that the core never numbered (an adopted order a sweep walks, a held exit's release,
/// a link to an order outside its group): numbered under that key with no parse, read by it, and named by the text it
/// renders.
#[test]
fn an_order_numbered_from_a_stores_key_parses_nothing() {
    let mut core = test_core();
    let texts = ["walked-1", "row-1", "linked-1"];
    let keys = texts.map(|t| core.key_of_name(t));
    let mark = parses_on_this_thread();
    let orders = [
        core.number_of_walked(0, keys[0], None),
        core.set_row_of_key(keys[1], 0),
        core.number_in_group(0, &[], keys[2]),
    ];
    assert_eq!(parses_on_this_thread(), mark, "numbered by key: nothing parsed");
    for ((order, key), text) in orders.into_iter().zip(keys).zip(texts) {
        assert_eq!(read_key(&core, order), (key, 0), "{text}: read by its filed key");
        assert_eq!(core.name_of_number(order), oid(text), "{text}: named by its key's text");
    }
}
