//! The leg roles and groups, the replacement chain, what parses as what, the plan's refusals, the codes'
//! ranges, a fresh v2 session and the words.

use super::*;
use crate::orders::order::{ContingencyType, LadderSpec, LadderTarget, TimeInForce, build_ladder};

fn leg(order_type: OrderType, reduce_only: bool, parent: Option<usize>) -> OrderListLeg {
    OrderListLeg {
        side: -1,
        qty: 1.0,
        order_type,
        price: Some(1.0),
        trigger_price: None,
        trail: None,
        reduce_only,
        time_in_force: TimeInForce::default(),
        parent,
        contingency: None,
        linked: Vec::new(),
        order_client_id: None,
    }
}

#[test]
fn leg_roles_of_a_bracket_a_ladder_an_oco_and_an_ouo() {
    use OrderClientIdLegRole::*;
    let bracket = [
        leg(OrderType::Limit, false, None),
        leg(OrderType::Stop, true, Some(0)),
        leg(OrderType::Limit, true, Some(0)),
    ];
    assert_eq!(OrderClientIdLegRole::of(&bracket).unwrap(), OrderClientIdLegRole::BRACKET);

    let ladder = build_ladder(&LadderSpec {
        venue: crate::Venue::Bybit,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 3.0,
        entry_price: None,
        stop_loss: 90.0,
        targets: vec![LadderTarget { price: 110.0, qty: 1.0 }; 3],
        account: None,
    })
    .unwrap();
    assert_eq!(
        OrderClientIdLegRole::of(&ladder.legs).unwrap(),
        [Entry, Stop, Target(1), Target(2), Target(3)]
    );

    // An OCO exit pair, and an OCO of two entries.
    let oco = |a, b, reduce_only| {
        let mut legs = vec![leg(a, reduce_only, None), leg(b, reduce_only, None)];
        legs[0].contingency = Some(ContingencyType::Oco);
        legs[1].contingency = Some(ContingencyType::Oco);
        legs
    };
    assert_eq!(
        OrderClientIdLegRole::of(&oco(OrderType::Stop, OrderType::Limit, true)).unwrap(),
        [Stop, Target(1)]
    );
    assert_eq!(
        OrderClientIdLegRole::of(&oco(OrderType::Limit, OrderType::Limit, false)).unwrap(),
        [Member(1), Member(2)]
    );

    // An OUO of two take-profits and a second stop: the stop's role is the first stop's alone.
    let ouo = [
        leg(OrderType::TakeProfit, true, None),
        leg(OrderType::TrailingTakeProfit, true, None),
        leg(OrderType::Stop, true, None),
        leg(OrderType::StopLimit, true, None),
    ];
    assert_eq!(OrderClientIdLegRole::of(&ouo).unwrap(), [Target(1), Target(2), Stop, Member(1)]);

    // An OTO chain: only the first parent is the entry.
    let chain = [
        leg(OrderType::Limit, false, None),
        leg(OrderType::Limit, false, Some(0)),
        leg(OrderType::Market, false, Some(1)),
    ];
    assert_eq!(OrderClientIdLegRole::of(&chain).unwrap(), [Entry, Member(1), Member(2)]);

    // 35 targets of one role fit, a 36th falls back to plain ids.
    let many = |n| (0..n).map(|_| leg(OrderType::Limit, true, None)).collect::<Vec<_>>();
    assert_eq!(OrderClientIdLegRole::of(&many(35)).unwrap().last(), Some(&Target(35)));
    assert_eq!(OrderClientIdLegRole::of(&many(36)), None);
}

#[test]
fn a_group_costs_one_sequence_number_and_its_legs_share_the_stem() {
    let plan = OrderClientIdPlan::new(OrderClientIdShape::FULL, OrderClientIdAccountCode::of_id(7));
    let mut g = at("", "k3x9q2m7d1p4");
    let stem = plan.generate_stem(&mut g, OrderClientIdSource::Strategy, strat("00A3"));
    assert_eq!(stem.as_str(), Some("S00A307k3x9q2m7d1p4"));
    let legs: Vec<OrderClientId> = [
        (OrderClientIdIntent::OpenLong, OrderClientIdLegRole::Entry),
        (OrderClientIdIntent::CloseLong, OrderClientIdLegRole::Stop),
        (OrderClientIdIntent::CloseLong, OrderClientIdLegRole::Target(1)),
    ]
    .into_iter()
    .map(|(intent, role)| stem.leg(&mut g, intent, role))
    .collect();
    assert_eq!(
        legs,
        ["S00A307k3x9q2m7d1p4OLEN", "S00A307k3x9q2m7d1p4CLSL", "S00A307k3x9q2m7d1p4CLTP1"]
    );
    for leg in &legs {
        let Some(OrderClientIdReading::V2(p)) = parse_order_client_id(leg.as_str()) else {
            panic!("{leg}")
        };
        assert_eq!(p.stem, "S00A307k3x9q2m7d1p4");
    }
    // The next id is one sequence number on: U ...p4 then ...p5.
    let next = plan.mint(&mut g, OrderClientIdLabels::NEUTRAL);
    assert_eq!(next, "E000007k3x9q2m7d1p5OL");

    // A stem a client sent is taken exactly, and nothing else is.
    assert_eq!(OrderClientIdStem::given("S00A307k3x9q2m7d1p4"), Some(stem.clone()));
    assert_eq!(
        OrderClientIdStem::given("wxyzWS00A3k3x9q2m7d1p4").map(|s| s.as_str().map(str::len)),
        Some(Some(22))
    );
    for bad in ["S00A307k3x9q2m7d1p4OL", "S00A307k3x9q2m7d1p", "deadbeef17", "", "EXT-1"] {
        assert_eq!(OrderClientIdStem::given(bad), None, "{bad}");
    }
}

/// A leg's KEY alone (`OrderClientIdStem::leg_key`, a live core's group) is the key its text parses to, under the
/// plan's row; a stem of another width and a v1 stem give none (their legs are minted as text).
#[test]
fn a_stems_leg_key_is_the_key_of_its_legs_text() {
    use OrderClientIdIntent::{CloseLong, OpenLong};
    use OrderClientIdLegRole::{Entry, Stop, Target};
    let plan = OrderClientIdPlan::new(OrderClientIdShape::FULL, OrderClientIdAccountCode::of_id(7));
    let t = crate::order_sessions_table::OrderSessions::new();
    let mut g = at("wxyz", "k3x9q2m7d1p4");
    let row =
        plan.mint_row(&g, OrderClientIdSource::Strategy, strat("00A3"), &t).expect("v2: ours");
    let stem = plan.generate_stem(&mut g, OrderClientIdSource::Strategy, strat("00A3"));
    for (intent, role) in [(OpenLong, Entry), (CloseLong, Stop), (CloseLong, Target(1))] {
        let key = stem.leg_key((intent, role), (row, FULL_U_WIDTH), &t).expect("a v2 stem's leg");
        let text = stem.leg(&mut g, intent, role);
        assert_eq!(key, t.parse(text.as_str()), "{text}");
        assert_eq!(t.render(key), text);
    }
    let given = OrderClientIdStem::given(stem.as_str().expect("v2")).expect("its own text");
    assert_eq!(given, stem, "a stem read from its text is the stem minted");
    // a stem's KEY, a sender's (`OrderSessionsRead::key_of_stem`): typed under its row, rendered back to its text, its
    // legs keyed off it with no text parsed
    use crate::orders::client_id::OrderSessionsRead;
    let typed = t.key_of_stem(stem.as_str().expect("v2"));
    assert!(typed.is_stem(&t), "a v2 stem's key is a stem");
    assert_eq!(typed.session(), row, "a given stem's legs are keyed under its row");
    assert_eq!(t.render(typed).as_str(), stem.as_str().expect("v2"));
    for (intent, role) in [(OpenLong, Entry), (CloseLong, Stop), (CloseLong, Target(1))] {
        let key = stem.leg_key((intent, role), (row, FULL_U_WIDTH), &t).expect("a v2 stem's leg");
        assert_eq!(typed.stem_leg((intent, role)), key);
    }
    // a stem a sender gave, of another session and width: its legs keyed under its row, no text parsed
    let sent = OrderClientIdStem::given("abWS00A3k3x9q2m").expect("a tagged 7-wide stem");
    let sent_key = t.key_of_stem("abWS00A3k3x9q2m");
    assert!(sent_key.is_stem(&t), "a tagged 7-wide stem's key is a stem");
    for (intent, role) in [(OpenLong, Entry), (CloseLong, Stop), (CloseLong, Target(1))] {
        let leg = sent.leg(&mut g, intent, role);
        assert_eq!(sent_key.stem_leg((intent, role)), t.parse(leg.as_str()), "{leg}");
    }
    // a text that is no v2 stem keys as the parse keys it, and is no stem: a word, a whole v2 id, a v1 id
    for text in ["notastem", "S00A307k3x9q2m7d1p4OL", "deadbeef17"] {
        let key = t.key_of_stem(text);
        assert_eq!(key, t.parse(text), "{text}");
        assert!(!key.is_stem(&t), "{text}");
    }
    assert_eq!(stem.leg_key((OpenLong, Entry), (row, 10), &t), None, "another width");
    let mut v1 = OrderClientIdGenerator::new(Some("deadbeef"));
    let v1_stem = plan.generate_stem(&mut v1, OrderClientIdSource::Strategy, strat("00A3"));
    assert_eq!(v1_stem.leg_key((OpenLong, Entry), (row, FULL_U_WIDTH), &t), None, "v1: whole ids");
}

#[test]
fn next_generation_walks_a_chain_to_its_shape_cap() {
    // the successor of an id, through its key (`OrderIdKey::next_generation`) and back
    let next_generation = |id: &str, max_gen: u8| {
        crate::test_support::key(id).next_generation(max_gen).map(crate::test_support::name)
    };
    let first = "wxyzWS00A307k3x9q2m7d1p4CSTP9";
    let mut id = OrderClientId::from(first);
    for n in 1..=99u8 {
        id = next_generation(id.as_str(), 99).unwrap();
        let Some(OrderClientIdReading::V2(p)) = parse_order_client_id(id.as_str()) else {
            panic!("{id}")
        };
        assert_eq!((p.generation, p.chain), (n, first));
        assert!(is_valid_crypto_order_client_id(id.as_str()));
    }
    assert_eq!(id, "wxyzWS00A307k3x9q2m7d1p4CSTP9R99");
    assert_eq!(next_generation(id.as_str(), 99), None, "past R99");

    let r9 = (0..9).fold(OrderClientId::from("S00A3k3x9q2m7d1p4CSSL"), |id, _| {
        next_generation(id.as_str(), 9).unwrap()
    });
    assert_eq!(r9, "S00A3k3x9q2m7d1p4CSSLR9");
    assert_eq!(next_generation(r9.as_str(), 9), None, "a tight engine's R9 cap");
    assert_eq!(next_generation("S00A3k3x9q2m7d1CSTP9", 0), None, "a no-R shape");
    assert_eq!(
        next_generation("S00A307k3x9q2m7d1p4OL", 99).as_ref().map(OrderClientId::as_str),
        Some("S00A307k3x9q2m7d1p4OLR1")
    );
    for not_v2 in ["deadbeef17", "westVdeadbeef17", "EXT-binance-7", ""] {
        assert_eq!(next_generation(not_v2, 99), None, "{not_v2}");
    }
}

#[test]
fn ids_minted_before_v2_parse_v1_and_foreign_strings_parse_as_nothing() {
    assert_eq!(
        parse_order_client_id("deadbeef17"),
        Some(OrderClientIdReading::V1 { origin: None })
    );
    assert_eq!(
        parse_order_client_id("westVdeadbeef17"),
        Some(OrderClientIdReading::V1 { origin: Some("west") })
    );
    for desktop in ["uideadbeef17", "domdeadbeef0", "polydeadbeef3", "optdeadbeef9"] {
        assert_eq!(
            parse_order_client_id(desktop),
            Some(OrderClientIdReading::V1 { origin: None }),
            "{desktop}"
        );
    }
    for foreign in [
        "EXT-binance-771",
        "0x9f3c1a2b4d5e6f708192a3b4c5d6e7f8",
        "vkrp1760000000000-1",
        "my hedge",
        "",
        "ui-3-7",
        "XYZ123",
        "S00A307k3x9q2m7d1p4CSSLR0",
        "S00A307k3x9q2m7d1p4CSSLR100",
        "S00A307k3x9q2m7d1p4XX",
        "S00A307k3x9q2m7d1p4CSM0",
        // A retired draft letter is no source: the same id under `B` (now `S`) reads as nothing.
        "B00A307k3x9q2m7d1p4CSSL",
    ] {
        assert_eq!(parse_order_client_id(foreign), None, "{foreign}");
    }
}

/// An arm or refusal id (`{session}a{n}`, `{session}r{n}`) never reads as a v2 id, under a v1 or a
/// v2 session, tagged or not.
#[test]
fn arm_and_refusal_ids_never_parse_v2() {
    for session in
        ["deadbeef", "westVdeadbeef", "Wk3x9q2m7d1p4", "westWk3x9q2m7d1p4", "aWzzzzzzzzzzzz"]
    {
        for n in 0..2_000u64 {
            for kind in ['a', 'r'] {
                let id = format!("{session}{kind}{n}");
                assert!(
                    !matches!(parse_order_client_id(&id), Some(OrderClientIdReading::V2(_))),
                    "{id}"
                );
            }
        }
    }
}

/// The two shapes a full id with an all-digit account and a compact id two digits wider could be
/// confused for: one reading each, which [`FULL_U_WIDTH`] guarantees.
#[test]
fn a_digit_account_code_never_makes_a_full_id_read_as_compact() {
    assert_eq!(order_client_id_readings("S00A307k3x9q2m7d1p4OL"), 1);
    let Some(OrderClientIdReading::V2(full)) = parse_order_client_id("S00A307k3x9q2m7d1p4OL")
    else {
        panic!()
    };
    assert_eq!(
        (full.account, full.unique),
        (Some(OrderClientIdAccountCode::of_id(7)), "k3x9q2m7d1p4")
    );
    // The same bytes as a full id with a 10-wide U: read as compact-12 alone, never both.
    assert_eq!(order_client_id_readings("S00A307k3x9q2m7d1OL"), 1);
    let Some(OrderClientIdReading::V2(p)) = parse_order_client_id("S00A307k3x9q2m7d1OL") else {
        panic!()
    };
    assert_eq!((p.account, p.unique), (None, "07k3x9q2m7d1"));
}

#[test]
#[should_panic(expected = "U width")]
fn a_plan_refuses_a_full_shape_at_a_width_the_parser_does_not_read() {
    OrderClientIdPlan::new(
        OrderClientIdShape { u_width: 10, ..OrderClientIdShape::FULL },
        OrderClientIdAccountCode::NONE,
    );
}

#[test]
fn is_mintable_is_exactly_what_a_plan_takes() {
    assert!(OrderClientIdShape::FULL.is_mintable());
    for w in U_WIDTHS {
        assert!(compact(w, 0).is_mintable(), "compact {w}");
    }
    assert!(!OrderClientIdShape { u_width: 10, ..OrderClientIdShape::FULL }.is_mintable());
    assert!(!compact(13, 0).is_mintable());
    assert!(!compact(9, 0).is_mintable());
    assert!(
        !OrderClientIdShape { max_gen: MAX_GENERATION + 1, ..OrderClientIdShape::FULL }
            .is_mintable()
    );
}

#[test]
#[should_panic(expected = "U width")]
fn a_plan_refuses_a_compact_shape_wider_than_the_full_one() {
    OrderClientIdPlan::new(compact(13, 0), OrderClientIdAccountCode::NONE);
}

#[test]
fn the_codes_cover_their_ranges_and_refuse_beyond() {
    assert_eq!(OrderClientIdStrategyCode::new(0), Some(OrderClientIdStrategyCode::NONE));
    assert_eq!(OrderClientIdStrategyCode::new(363).unwrap().as_str(), "00A3");
    assert_eq!(
        OrderClientIdStrategyCode::new(OrderClientIdStrategyCode::MAX_ID).unwrap().as_str(),
        "ZZZZ"
    );
    assert_eq!(OrderClientIdStrategyCode::new(OrderClientIdStrategyCode::MAX_ID + 1), None);
    assert_eq!(OrderClientIdStrategyCode::new(-1), None);
    for id in [0, 1, 35, 36, 363, 1_679_615] {
        assert_eq!(OrderClientIdStrategyCode::new(id).unwrap().id(), id);
    }
    assert_eq!(OrderClientIdStrategyCode::parse("00a3"), None, "upper-case only");
    assert_eq!(OrderClientIdAccountCode::of_id(7).as_str(), "07");
    assert_eq!(OrderClientIdAccountCode::of_id(46).as_str(), "1A");
    assert_eq!(OrderClientIdAccountCode::of_id(OrderClientIdAccountCode::MAX_ID).as_str(), "ZZ");
    for none in [0, -3, OrderClientIdAccountCode::MAX_ID + 1] {
        assert_eq!(OrderClientIdAccountCode::of_id(none), OrderClientIdAccountCode::NONE, "{none}");
    }
    assert_eq!(OrderClientIdAccountCode::of_id(1_295).number(), Some(1_295));
    assert_eq!(OrderClientIdAccountCode::NONE.number(), None);
    assert_eq!(serde_json::to_string(&strat("00A3")).unwrap(), "\"00A3\"");
    assert_eq!(
        serde_json::from_str::<OrderClientIdAccountCode>("\"0B\"").unwrap(),
        OrderClientIdAccountCode::of_id(11)
    );
    assert!(serde_json::from_str::<OrderClientIdAccountCode>("\"0b\"").is_err());
}

#[test]
fn a_fresh_v2_session_is_self_describing_and_rolls_at_its_point() {
    let plain = OrderClientIdGenerator::new_v2(None);
    let (session, seq) = plain.state();
    assert_eq!((session.len(), session.as_bytes()[0], seq), (13, b'W', 0));
    assert!(plain.is_v2() && plain.origin().is_none());
    let (base, tag_len) = decode_v2_session(&session).unwrap();
    assert!(base < V2_BASE_LIMIT && tag_len == 0);

    let west = OrderClientIdOrigin::parse("west").unwrap();
    let tagged = OrderClientIdGenerator::new_v2(Some(&west));
    assert!(tagged.state().0.starts_with("westW") && tagged.origin() == Some("west"));
    assert!(OrderClientIdGenerator::resume(tagged.state().0, 9).is_v2(), "the journal round trip");

    // A v1 session is always due (the one-time switch); a v2 one at its roll point.
    let point = order_client_id_roll_point([OrderClientIdShape::FULL]);
    assert_eq!(point, 1 << 39);
    assert_eq!(
        order_client_id_roll_point([OrderClientIdShape::FULL, compact(7, 0)]),
        36u64.pow(7) / 2
    );
    assert_eq!(order_client_id_roll_point(Vec::new()), 1 << 39);
    assert!(OrderClientIdGenerator::new(Some("deadbeef")).due_to_roll(point));
    assert!(!plain.due_to_roll(point));
    assert!(OrderClientIdGenerator::resume(session.clone(), point).due_to_roll(point));
    assert!(!OrderClientIdGenerator::resume(session, point - 1).due_to_roll(point));

    // Not v2: a mark too deep, an upper-case tag, a body of the wrong width or case.
    for v1 in
        ["abcdeWk3x9q2m7d1p4", "AWk3x9q2m7d1p4", "Wk3x9q2m7d1p", "Wk3x9q2m7d1p45", "WK3X9Q2M7D1P4"]
    {
        assert_eq!(decode_v2_session(v1), None, "{v1}");
    }
}

#[test]
fn the_words_name_every_source_and_intent() {
    let words = |id: &str| describe_order_client_id(&parse_order_client_id(id).unwrap());
    let mut w = words("C00000Bq7w2e9r4t1y6FLSL");
    w.account_label = Some("PERP".into());
    assert_eq!(
        w.to_string(),
        "CLI (by hand) · no strategy · account #11 PERP · closes long with a plain order (may open \
         a short) · stop of group q7w2e9r4t1y6"
    );
    assert_eq!(
        words("wxyzWS00A307k3x9q2m7d1p4CSTP9R99").to_string(),
        "strategy (auto) · strategy 00A3 · account #7 · closes short (cannot open) · target 9 of \
         group k3x9q2m7d1p4 · replacement 99 · instance wxyz"
    );
    let mut named = words("S00A3k3x9q2m7d1p4OL");
    named.strategy_name = Some("sma_cross".into());
    assert_eq!(named.to_string(), "strategy (auto) · strategy 00A3 sma_cross · opens or adds long");
    assert_eq!(
        words("E000000k3x9q2m7d1p4OL").to_string(),
        "engine (the core itself) · no strategy · no account · opens or adds long"
    );
    assert_eq!(words("deadbeef17").to_string(), "minted before v2");
    assert_eq!(words("westVdeadbeef17").to_string(), "minted before v2 · instance west");
    for src in OrderClientIdSource::ALL {
        for intent in OrderClientIdIntent::ALL {
            let id = format!("{}000004k3x9q2m7d1p4{}", src.letter() as char, intent.code());
            let text = words(&id).to_string();
            assert!(
                text.starts_with(src.words()) && text.ends_with(intent.words()),
                "{id}: {text}"
            );
        }
    }
}
