//! Whose id is ours: the session space and the ownership reads over every shape this install mints. Every case runs
//! as a KEY too: the numeric checks over the id's key and the session's space answer as the text rules do.

use super::*;
use crate::orders::client_id::OrderIdSpace;

/// [`order_client_id_minted_by`], asserted equal to `OrderSessions::minted_by` of the id's key and the session's
/// space when the session is of the generator's shape.
fn minted_by(id: &str, session: &str, sequence: u64) -> bool {
    let text = order_client_id_minted_by(id, session, sequence);
    if let Some(space) = OrderIdSpace::of(session) {
        let t = crate::order_sessions_table::OrderSessions::new();
        assert_eq!(
            t.minted_by(t.parse(id), space, sequence),
            text,
            "{id} of {session} < {sequence}"
        );
    }
    text
}

/// [`order_client_id_in_session_space`], asserted equal to `OrderSessions::in_space` as [`minted_by`] is.
fn in_space(id: &str, session: &str) -> bool {
    let text = order_client_id_in_session_space(id, session);
    if let Some(space) = OrderIdSpace::of(session) {
        let t = crate::order_sessions_table::OrderSessions::new();
        assert_eq!(t.in_space(t.parse(id), space), text, "{id} in {session}'s space");
    }
    text
}

/// The ids one session mints in a shape: a plain order, a group leg and a replacement, the session's state
/// after them, and the id minted after that state was read (the session's sequence had not reached it).
fn minted(
    g: &mut OrderClientIdGenerator,
    shape: OrderClientIdShape,
) -> (Vec<String>, (String, u64), String) {
    let plan = OrderClientIdPlan::new(shape, OrderClientIdAccountCode::of_id(3));
    let labels = OrderClientIdLabels::new(
        OrderClientIdSource::Strategy,
        strat("0001"),
        OrderClientIdIntent::OpenLong,
    );
    let first = plan.mint(g, labels);
    let stem = plan.generate_stem(g, OrderClientIdSource::Strategy, strat("0001"));
    let leg = stem.leg(g, OrderClientIdIntent::CloseLong, OrderClientIdLegRole::Stop);
    let replaced = crate::test_support::key(first.as_str())
        .next_generation(9)
        .map(crate::test_support::name)
        .expect("a v2 id has a successor");
    let state = g.state();
    let later = plan.mint(g, labels);
    (vec![first.into(), leg.into(), replaced.into()], state, later.into())
}

/// C.1d: every shape this install mints (full, Binance compact 11 and 10, tagged 7, a tag-dropping engine,
/// a leg, `R<n>`) is its session's, across the wrap of the low digits; v1 ids are their session's too.
#[test]
fn an_id_of_this_installs_session_is_ours() {
    let shapes = [
        OrderClientIdShape::FULL,
        compact(11, 9),
        compact(10, 0),
        compact(7, 0),
        OrderClientIdShape { tag: false, ..compact(10, 0) },
    ];
    for tag in ["", "west"] {
        for shape in shapes {
            if shape.u_width == 7 && tag.is_empty() {
                continue; // width 7 exists only on a tagged engine
            }
            let mut g = at(tag, "zzzzzzzzzzzy");
            let (ids, (session, sequence), later) = minted(&mut g, shape);
            for id in &ids {
                assert!(minted_by(id, &session, sequence), "{id} of {session}");
            }
            assert!(!minted_by(&later, &session, sequence), "{later} came later");
        }
    }
    for origin in [None, Some(OrderClientIdOrigin::parse("west").unwrap())] {
        let mut g = OrderClientIdGenerator::with_origin(origin.as_ref(), Some("deadbeef"));
        let ids = [g.generate(), g.generate()];
        let (session, sequence) = g.state();
        for id in &ids {
            assert!(minted_by(id.as_str(), &session, sequence), "{id} of {session}");
        }
        assert!(!minted_by(&format!("{session}2"), &session, sequence));
        assert!(!minted_by(&format!("{session}01"), &session, sequence));
    }
}

/// Decision 0207's amendment of 2026-11-28: the session's id space is every id its generator mints, PAST and FUTURE
/// (every shape, a leg, `R<n>`, the next id), under the core's sources; a client's id (its own source), another tag's,
/// an id no shape reads and a v1 text off the session are not in it.
#[test]
fn the_session_space_is_every_id_its_generator_mints_and_no_client_id() {
    for tag in ["", "west"] {
        for shape in [OrderClientIdShape::FULL, compact(11, 9), compact(10, 0)] {
            let mut g = at(tag, "zzzzzzzzzzzy");
            let (ids, (session, _), later) = minted(&mut g, shape);
            for id in ids.iter().chain([&later]) {
                assert!(in_space(id, &session), "{id} of {session}");
            }
            let engine = OrderClientIdPlan::new(shape, OrderClientIdAccountCode::NONE).mint(
                &mut g,
                order(OrderClientIdSource::Engine, "0000", OrderClientIdIntent::OpenLong, None, 0),
            );
            assert!(in_space(engine.as_str(), &session), "the engine's {engine}");
            for src in [
                OrderClientIdSource::Gui,
                OrderClientIdSource::Cli,
                OrderClientIdSource::Telegram,
                OrderClientIdSource::Mcp,
            ] {
                let client = OrderClientIdPlan::new(shape, OrderClientIdAccountCode::NONE)
                    .mint(&mut g, order(src, "0000", OrderClientIdIntent::OpenLong, None, 0));
                assert!(!in_space(client.as_str(), &session), "a client's {client}");
            }
        }
    }
    let mut east = at("east", "000000000001");
    let (ids, _, _) = minted(&mut east, compact(10, 0));
    let west = at("west", "000000000001").state().0;
    assert!(!in_space(&ids[0], &west), "another tag's {}", ids[0]);
    for id in ["", "EXT-1", "my hedge"] {
        assert!(!in_space(id, &west), "{id:?}");
    }
    let mut v1 = OrderClientIdGenerator::with_origin(None, Some("deadbeef"));
    let first = v1.generate();
    let (session, _) = v1.state();
    for id in [String::from(first), format!("{session}0"), format!("{session}987")] {
        assert!(in_space(&id, &session), "{id} of {session}");
    }
    for id in [format!("{session}01"), format!("{session}x"), session.clone(), "cafef00d1".into()] {
        assert!(!in_space(&id, &session), "{id} not of {session}");
    }
    assert!(!in_space("1", ""), "an empty session mints nothing");
}

/// Another install's id is foreign though its strategy and account codes equal ours: its `U` is outside our
/// session's range, or its tag is another's.
#[test]
fn another_installs_id_with_an_equal_strategy_code_is_foreign() {
    let (_, (ours, sequence), _) = minted(&mut at("", "00000000abcd"), OrderClientIdShape::FULL);
    let (theirs, ..) = minted(&mut at("", "0000000zz000"), OrderClientIdShape::FULL);
    for id in &theirs {
        assert!(!minted_by(id, &ours, sequence), "{id} is not {ours}'s");
    }
    let (_, (west, west_sequence), _) = minted(&mut at("west", "00000000abcd"), compact(7, 0));
    let (east, ..) = minted(&mut at("east", "00000000abcd"), compact(7, 0));
    for id in &east {
        assert!(!minted_by(id, &west, west_sequence), "{id}: another tag");
    }
    let (tagged, ..) = minted(&mut at("east", "00000000abcd"), OrderClientIdShape::FULL);
    for id in &tagged {
        assert!(!minted_by(id, &ours, sequence), "{id}: a tag, an untagged session");
    }
}

/// An UNTAGGED id on a tagged session (the shape a tag-dropping engine mints) is ours only by its `U` range: one
/// of the full width 12 from a range this session never had is foreign, though its tag cannot tell it apart.
#[test]
fn an_untagged_id_from_a_range_we_never_had_is_foreign() {
    let untagged = OrderClientIdShape { tag: false, ..OrderClientIdShape::FULL };
    let (_, (west, sequence), _) = minted(&mut at("west", "00000000abcd"), untagged);
    let (ours, ..) = minted(&mut at("west", "00000000abcd"), untagged);
    let (stranger, ..) = minted(&mut at("", "0000000zz000"), OrderClientIdShape::FULL);
    for id in &ours {
        assert!(id.starts_with('S'), "untagged: {id}");
        assert!(minted_by(id, &west, sequence), "{id}: in our range");
    }
    for id in &stranger {
        assert!(!minted_by(id, &west, sequence), "{id}: a range we never had");
    }
}

/// A past session (a v1 to v2 switch, a roll, a journal moved aside) is ours below its last sequence only.
#[test]
fn an_id_of_a_past_session_is_ours_only_below_its_last_sequence() {
    let mut g = at("", "00000000abcd");
    let plan = OrderClientIdPlan::new(OrderClientIdShape::FULL, OrderClientIdAccountCode::of_id(3));
    let ids: Vec<String> =
        (0..3).map(|_| plan.mint(&mut g, OrderClientIdLabels::NEUTRAL).into()).collect();
    let session = g.state().0;
    assert!(minted_by(&ids[0], &session, 2));
    assert!(minted_by(&ids[1], &session, 2));
    assert!(!minted_by(&ids[2], &session, 2), "past its last sequence");
}

/// Only a v2 id whose strategy code is not `0000` names a strategy: a manual id, a v1 id and a foreign one name none.
#[test]
fn only_a_v2_id_with_a_strategy_code_names_a_strategy() {
    for id in ["S00010Bq7w2e9r4t1y6OL", "S00A30Bq7w2e9r4t1y6CSSLR2"] {
        assert!(names_a_strategy(id), "{id}");
    }
    for id in ["M00000Bq7w2e9r4t1y6OL", "C00000Bq7w2e9r4t1y6FLSL", "deadbeef17", "EXT-1", ""] {
        assert!(!names_a_strategy(id), "{id}");
    }
}

/// What no session reads is foreign (a reconcile id, a venue's own id, free text, nothing), and an empty
/// session string owns nothing.
#[test]
fn an_unparsed_id_is_foreign() {
    let v2 = at("", "00000000abcd").state().0;
    for id in ["EXT-1", "0x5f3c9a", "my hedge", "", "deadbeef0"] {
        assert!(!minted_by(id, &v2, u64::MAX), "{id:?}");
    }
    for id in ["EXT-1", "0x5f3c9a", "my hedge", ""] {
        assert!(!minted_by(id, "deadbeef", u64::MAX), "{id:?}");
    }
    assert!(!minted_by("deadbeef0", "", u64::MAX), "an empty session owns nothing");
}
