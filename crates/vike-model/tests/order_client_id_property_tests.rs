//! Property tests of the v2 order client id (decision 0270): every shape, code and width minted
//! from its parts parses back to them, no string reads as two shapes, every id minted before v2
//! reads as v1, and the instance tag reads back off a v2 id exactly when the engine stamped it.
//! And of its KEY (decision 0317 as amended 2026-12-02): under one session table every id the minter makes is a key of
//! ours that renders it back, the plan's key of a mint is the parse of its text, and a key is one-to-one with its text.
//! And of whose a key is: the numeric ownership checks over a key and a session's space answer as the text rules do.
//!
//! A counterexample's seed is committed BESIDE this file as `order_client_id_property_tests.proptest-regressions`.

use std::sync::Arc;

use proptest::prelude::*;
use vike_model::OrderClientId;
use vike_model::is_valid_crypto_order_client_id;
use vike_model::orders::client_id::origin::{OrderClientIdOrigin, origin_of_order_client_id};
use vike_model::orders::client_id::{
    FULL_U_WIDTH, MAX_ROLE_NUMBER, OrderClientIdAccountCode, OrderClientIdGenerator,
    OrderClientIdIntent, OrderClientIdLabels, OrderClientIdLegRole, OrderClientIdPlan,
    OrderClientIdReading, OrderClientIdShape, OrderClientIdSource, OrderClientIdStrategyCode,
    OrderIdKey, OrderIdKeyParts, OrderIdShape, OrderIdSpace, U_WIDTHS,
    order_client_id_in_session_space, order_client_id_minted_by, order_client_id_readings,
    parse_order_client_id, with_order_table, write_base36,
};
use vike_order_sessions::OrderSessions;

/// `text` is one of ours under `t` and its key renders it back, and parsing that render gives the key back.
fn round_trip(t: &OrderSessions, text: &str) -> Result<(), TestCaseError> {
    let key = t.parse(text);
    prop_assert!(key.is_ours(), "{} is ours", text);
    prop_assert_eq!(t.render(key), text);
    prop_assert_eq!(t.parse(t.render(key).as_str()), key);
    Ok(())
}

fn shape() -> impl Strategy<Value = OrderClientIdShape> {
    (any::<bool>(), 0..U_WIDTHS.len(), prop::sample::select(vec![0u8, 9, 99]), any::<bool>())
        .prop_map(|(account, w, max_gen, tag)| OrderClientIdShape {
            account,
            u_width: if account { FULL_U_WIDTH } else { U_WIDTHS[w] },
            max_gen,
            tag,
        })
}

fn role() -> impl Strategy<Value = Option<OrderClientIdLegRole>> {
    prop_oneof![
        Just(None),
        Just(Some(OrderClientIdLegRole::Entry)),
        Just(Some(OrderClientIdLegRole::Stop)),
        (1..=MAX_ROLE_NUMBER).prop_map(|n| Some(OrderClientIdLegRole::Target(n))),
        (1..=MAX_ROLE_NUMBER).prop_map(|n| Some(OrderClientIdLegRole::Member(n))),
    ]
}

proptest! {
    /// ROUND TRIP over all shapes, codes and widths, with the tag read back by both `parse_order_client_id`
    /// and `origin_of_order_client_id`, and exactly one shape reading the id.
    #[test]
    fn a_minted_v2_id_parses_back_to_its_parts(
        tag in proptest::option::of("[a-z0-9]{1,4}"),
        shape in shape(),
        strat_id in 0..=OrderClientIdStrategyCode::MAX_ID,
        account_id in 0i64..1_400,
        src in 0..OrderClientIdSource::ALL.len(),
        intent in 0..OrderClientIdIntent::ALL.len(),
        role in role(),
        generation in 0u8..=99,
        base in 0u64..36u64.pow(12),
        seq in 0u64..(1 << 40),
    ) {
        let origin = tag.as_deref().map(|t| OrderClientIdOrigin::parse(t).unwrap());
        let mut u12 = [0u8; 12];
        let session = format!(
            "{}W{}",
            tag.as_deref().unwrap_or(""),
            std::str::from_utf8(write_base36(base, 12, &mut u12)).unwrap()
        );
        let mut order_client_ids = OrderClientIdGenerator::resume(session, seq);
        prop_assert!(order_client_ids.is_v2());
        prop_assert_eq!(order_client_ids.origin(), origin.as_ref().map(OrderClientIdOrigin::as_str));
        let account = OrderClientIdAccountCode::of_id(account_id);
        let plan = OrderClientIdPlan::new(shape, account);
        let order = OrderClientIdLabels {
            src: OrderClientIdSource::ALL[src],
            strat: OrderClientIdStrategyCode::new(strat_id).unwrap(),
            intent: OrderClientIdIntent::ALL[intent],
            role,
            generation: generation.min(shape.max_gen),
        };
        let id = String::from(plan.mint(&mut order_client_ids, order));
        prop_assert!(is_valid_crypto_order_client_id(&id), "{}", id);
        prop_assert_eq!(order_client_id_readings(&id), 1, "{}", id);
        let shown = if shape.tag { tag.as_deref() } else { None };
        prop_assert_eq!(origin_of_order_client_id(&id), shown, "{}", id);
        let Some(OrderClientIdReading::V2(p)) = parse_order_client_id(&id) else {
            return Err(TestCaseError::fail(format!("{id} did not parse v2")));
        };
        let mut u = [0u8; 12];
        let want_u = std::str::from_utf8(write_base36(base + seq, shape.u_width as usize, &mut u)).unwrap();
        prop_assert_eq!(p.origin, shown);
        prop_assert_eq!(p.src, order.src);
        prop_assert_eq!(p.strat, order.strat);
        prop_assert_eq!(p.account, shape.account.then_some(account));
        prop_assert_eq!(p.unique, want_u);
        prop_assert_eq!(p.intent, order.intent);
        prop_assert_eq!(p.role, order.role);
        prop_assert_eq!(p.generation, order.generation);
        prop_assert!(id.starts_with(p.chain) && p.chain.starts_with(p.stem), "{}", id);
        prop_assert_eq!(order_client_ids.state().1, seq + 1, "one id, one sequence number");
    }

    /// NO STRING READS AS TWO SHAPES, over strings built from the grammar's own pieces (the
    /// all-digit account code that a compact `U` could swallow included) and over any alphanumeric
    /// string.
    #[test]
    fn no_string_parses_as_two_shapes(
        grammar in "([a-z0-9]{1,4}W)?[GCTMSE][0-9A-Z]{4}([0-9]{2}|[0-9A-Z]{2})?[0-9a-z]{5,16}(OL|OS|CL|CS|FL|FS)(EN|SL|TP[1-9A-Z]|M[1-9A-Z])?(R[1-9][0-9]?)?",
        any_id in "[A-Za-z0-9]{0,32}",
    ) {
        prop_assert!(order_client_id_readings(&grammar) <= 1, "{}", grammar);
        prop_assert!(order_client_id_readings(&any_id) <= 1, "{}", any_id);
    }

    /// EVERY v1 ID PARSES V1: the core's and the clients' ids, tagged or not, and the desktop's
    /// prefixed ones, with their instance tag read by `origin_of_order_client_id` as before.
    #[test]
    fn every_v1_id_parses_v1(
        hex in "[0-9a-f]{8}",
        tag in proptest::option::of("[a-z0-9]{1,4}"),
        prefix in prop::sample::select(vec!["", "ui", "dom", "poly", "opt"]),
        seq in 0u64..1_000_000_000,
    ) {
        let origin = tag.as_deref().map(|t| OrderClientIdOrigin::parse(t).unwrap());
        let mut order_client_ids = OrderClientIdGenerator::with_origin(origin.as_ref(), Some(hex.as_str()));
        let (session, _) = order_client_ids.state();
        order_client_ids = OrderClientIdGenerator::resume(session, seq);
        prop_assert!(!order_client_ids.is_v2());
        let id = format!("{prefix}{}", order_client_ids.generate());
        prop_assert_eq!(parse_order_client_id(&id), Some(OrderClientIdReading::V1 { origin: origin_of_order_client_id(&id) }), "{}", id);
        if prefix.is_empty() {
            prop_assert_eq!(origin_of_order_client_id(&id), tag.as_deref(), "{}", id);
        }
    }

    /// EVERY V2 ID THE MINTER MAKES IS ONE KEY OF OURS (decision 0317), over all shapes, codes and widths, tagged or
    /// not: a plain mint, a group's leg and a replacement each render back from their key, and the plan's key of a
    /// mint is the split of the id the same mint makes, one sequence number drawn alike.
    #[test]
    fn every_minted_v2_id_is_one_key_of_ours(
        tag in proptest::option::of("[a-z0-9]{1,4}"),
        shape in shape(),
        strat_id in 0..=OrderClientIdStrategyCode::MAX_ID,
        account_id in 0i64..1_400,
        src in 0..OrderClientIdSource::ALL.len(),
        intent in 0..OrderClientIdIntent::ALL.len(),
        role in role(),
        generation in 0u8..=99,
        base in 0u64..36u64.pow(12),
        seq in 0u64..(1 << 40),
    ) {
        let mut u12 = [0u8; 12];
        let session = format!(
            "{}W{}",
            tag.as_deref().unwrap_or(""),
            std::str::from_utf8(write_base36(base, 12, &mut u12)).unwrap()
        );
        let mut minter = OrderClientIdGenerator::resume(session.clone(), seq);
        let mut twin = OrderClientIdGenerator::resume(session, seq);
        let plan = OrderClientIdPlan::new(shape, OrderClientIdAccountCode::of_id(account_id));
        let order = OrderClientIdLabels {
            src: OrderClientIdSource::ALL[src],
            strat: OrderClientIdStrategyCode::new(strat_id).unwrap(),
            intent: OrderClientIdIntent::ALL[intent],
            role,
            generation: generation.min(shape.max_gen),
        };
        let t = OrderSessions::new();
        let id = plan.mint(&mut minter, order);
        let key = plan.mint_key(&mut twin, order, &t);
        prop_assert_eq!(twin.state(), minter.state(), "one sequence number, drawn alike");
        prop_assert_eq!(key, t.parse(id.as_str()), "{}", id);
        round_trip(&t, id.as_str())?;
        let leg = plan
            .generate_stem(&mut minter, order.src, order.strat)
            .leg(&mut minter, order.intent, role.unwrap_or(OrderClientIdLegRole::Entry));
        round_trip(&t, leg.as_str())?;
        // the keyed mint and the keyed leg: the same texts, and the key of each is its text's, under the plan's row
        let row = plan.mint_row(&twin, order.src, order.strat, &t);
        prop_assert!(row.is_some(), "a v2 session's mints are ours");
        let row = row.unwrap_or_default();
        let (keyed, key) = plan.mint_keyed(&mut twin, order, row, &t);
        prop_assert_eq!(key, t.parse(keyed.as_str()), "{}", keyed);
        let stem = plan.generate_stem(&mut twin, order.src, order.strat);
        let leg_role = role.unwrap_or(OrderClientIdLegRole::Entry);
        // the plain leg of the same stem, from a generator where the keyed leg's starts
        let (session, next) = twin.state();
        let mut again = OrderClientIdGenerator::resume(session, next);
        let (keyed_leg, key) =
            stem.leg_keyed(&mut twin, (order.intent, leg_role), row, &t);
        prop_assert_eq!(&keyed_leg, &stem.leg(&mut again, order.intent, leg_role));
        prop_assert_eq!(key, t.parse(keyed_leg.as_str()), "{}", keyed_leg);
        if let Some(next) = t.parse(id.as_str()).next_generation(shape.max_gen) {
            let next = t.render(next);
            round_trip(&t, next.as_str())?;
            // the successor is the same chain, one replacement on
            let (Some(OrderClientIdReading::V2(old)), Some(OrderClientIdReading::V2(new))) =
                (parse_order_client_id(id.as_str()), parse_order_client_id(next.as_str()))
            else {
                return Err(TestCaseError::fail(format!("{id} and {next} read as v2")));
            };
            prop_assert_eq!((new.chain, new.generation), (old.chain, old.generation + 1));
        }
    }

    /// EVERY V1 ID IS ONE KEY OF OURS, tagged or not, and the plan's key of a v1 mint is the split of its id.
    #[test]
    fn every_v1_id_is_one_key_of_ours(
        hex in "[0-9a-f]{8}",
        tag in proptest::option::of("[a-z0-9]{1,4}"),
        seq in 0u64..u64::MAX / 2,
    ) {
        let origin = tag.as_deref().map(|t| OrderClientIdOrigin::parse(t).unwrap());
        let (session, _) = OrderClientIdGenerator::with_origin(origin.as_ref(), Some(hex.as_str())).state();
        let mut minter = OrderClientIdGenerator::resume(session.clone(), seq);
        let mut twin = OrderClientIdGenerator::resume(session, seq);
        let t = OrderSessions::new();
        let id = minter.generate();
        round_trip(&t, id.as_str())?;
        let key = OrderClientIdPlan::NEUTRAL.mint_key(&mut twin, OrderClientIdLabels::NEUTRAL, &t);
        prop_assert_eq!(key, t.parse(id.as_str()));
        prop_assert_eq!(twin.state(), minter.state());
        // the keyed mint under its row: the next id and its key, which is its text's
        let plan = OrderClientIdPlan::NEUTRAL;
        let row =
            plan.mint_row(&twin, OrderClientIdSource::Engine, OrderClientIdStrategyCode::NONE, &t);
        prop_assert!(row.is_some(), "a v1 session of our shape mints ours");
        let row = row.unwrap_or_default();
        let (keyed, key) = plan.mint_keyed(&mut twin, OrderClientIdLabels::NEUTRAL, row, &t);
        prop_assert_eq!(&keyed, &minter.generate());
        prop_assert_eq!(key, t.parse(keyed.as_str()));
    }

    /// A KEY IS ITS TEXT: every text renders back from its key, two texts have equal keys exactly when they are
    /// equal, and a text that is not of our shape (near-misses of both versions included) is a foreign key, never
    /// equal to a key of ours.
    #[test]
    fn a_key_is_its_text(
        a in prop_oneof![
            "\\PC{0,36}",
            "([a-z0-9]{1,4}V)?[0-9a-fA-F]{6,9}[0-9]{0,22}",
            "([a-z0-9]{1,4}W)?[GCTMSEX][0-9A-Z]{4}([0-9A-Z]{2})?[0-9a-zA-Z]{5,14}(OL|CS|XX)(EN|TP[1-9A-Z])?(R[0-9]{1,3})?",
            // an arm id and its near misses, under a v1 and a v2 session
            "([a-z0-9A-Z]{1,5}V)?[0-9a-fA-F]{7,9}a[0-9]{0,22}",
            "([a-z0-9A-Z]{1,5})?W[0-9a-zA-Z]{11,13}a[0-9]{0,22}",
            // a refusal id and its near misses, and both letters in one text
            "([a-z0-9A-Z]{1,5}V)?[0-9a-fA-F]{7,9}r[0-9]{0,22}",
            "([a-z0-9A-Z]{1,5})?W[0-9a-zA-Z]{11,13}r[0-9]{0,22}",
            "([a-z0-9]{1,4}[VW])?[0-9a-z]{8,12}[ar][0-9]{0,3}[ar][0-9]{0,3}",
        ],
        b in "\\PC{0,36}",
        hex in "[0-9a-f]{8}",
        seq in any::<u64>(),
    ) {
        let t = OrderSessions::new();
        let key = t.parse(&a);
        prop_assert_eq!(t.render(key), a.as_str());
        prop_assert_eq!(t.parse(t.render(key).as_str()), key);
        prop_assert_eq!(t.parse(&b) == key, a == b);
        // the shape a key answers with no text is its text's reading
        prop_assert_eq!(t.shape_of(key), OrderIdShape::of_text(&a), "{}", a);
        let ours = t.parse(&format!("{hex}{seq}"));
        prop_assert!(ours.is_ours());
        prop_assert_eq!(ours == key, format!("{hex}{seq}") == a);
        if !key.is_ours() {
            prop_assert!(t.with_parts(key, |parts| parts.is_none()));
            prop_assert_ne!(ours, key, "a foreign key is never one of ours");
        }
        // the journal's writer: a key of ours lends exactly the parts the split reads off its text (decision 0316)
        if key.is_ours() {
            let want = OrderIdKeyParts::split(&a);
            prop_assert!(t.with_parts(key, |parts| parts == want), "{}", a);
        }
        // the scoped serde: a key writes and reads the bytes its text does (`with_order_table`)
        let t = Arc::new(t);
        let json = serde_json::to_string(&OrderClientId::new(&a)).unwrap();
        let packed = rmp_serde::to_vec_named(&OrderClientId::new(&a)).unwrap();
        with_order_table(&t, || -> Result<(), TestCaseError> {
            prop_assert_eq!(&serde_json::to_string(&key).unwrap(), &json);
            prop_assert_eq!(&rmp_serde::to_vec_named(&key).unwrap(), &packed);
            prop_assert_eq!(serde_json::from_str::<OrderIdKey>(&json).unwrap(), key);
            prop_assert_eq!(rmp_serde::from_slice::<OrderIdKey>(&packed).unwrap(), key);
            Ok(())
        })?;
    }

    /// AN ARM ID (`<session>a<n>`, the owner's «A да» of 2026-12-02) AND A REFUSAL ID (`<session>r<n>`, his «yes» of
    /// 2026-12-24) under any session a generator mints, v1 or v2, tagged or not, splits around its number and renders
    /// back, so the journal writes it as numbers. In memory it is a key of ours whatever its prefix's length (a session
    /// row), one-to-one with its text, and the key built from the session's row and the number with no text; a leading
    /// zero keeps it foreign.
    #[test]
    fn an_arm_or_refusal_id_splits_around_its_number(
        tag in proptest::option::of("[a-z0-9]{1,4}"),
        v2 in any::<bool>(),
        hex in "[0-9a-f]{8}",
        base in 0u64..36u64.pow(12),
        n in any::<u64>(),
        refusal in any::<bool>(),
    ) {
        let mark = if refusal { 'r' } else { 'a' };
        let session = if v2 {
            let mut u12 = [0u8; 12];
            let body = std::str::from_utf8(write_base36(base, 12, &mut u12)).unwrap().to_string();
            format!("{}W{body}", tag.as_deref().unwrap_or(""))
        } else {
            tag.as_deref().map_or_else(|| hex.clone(), |t| format!("{t}V{hex}"))
        };
        let text = format!("{session}{mark}{n}");
        let prefix = format!("{session}{mark}");
        let parts = OrderIdKeyParts::split(&text);
        prop_assert_eq!(parts, Some(OrderIdKeyParts { prefix: &prefix, form: 0, value: n, suffix: "" }));
        let t = OrderSessions::new();
        let key = t.parse(&text);
        prop_assert_eq!(t.render(key), text.as_str());
        prop_assert_eq!(t.parse(t.render(key).as_str()), key);
        prop_assert!(key.is_ours(), "{}", text);
        // the row asked by the session's numbers is the row the text parsed into (its render is the session's text),
        // so the key a core builds from that row and the number is the text's; the other letter's row is another
        let space = OrderIdSpace::of(&session).expect("a generator's session");
        let (row, other) = (t.refusal_row(space), t.arm_row(space));
        let (row, other) = if refusal { (row, other) } else { (other, row) };
        prop_assert_eq!(row, key.session(), "{}", session);
        prop_assert_ne!(other, key.session(), "{}", session);
        prop_assert_eq!(OrderIdKey::from_numbers(row, n, key.suffix()), Some(key), "{}", text);
        let padded = format!("{session}{mark}0{n}");
        prop_assert_eq!(OrderIdKeyParts::split(&padded), None, "{}", padded);
        prop_assert!(!t.parse(&padded).is_ours());
    }

    /// **THE OWNERSHIP CHECKS ON A KEY ANSWER AS THE TEXT ONES** (the generator's session as numbers): under any
    /// session of the generator's shape, v1 or v2, tagged or not, for any id (one the session minted, in any shape and
    /// with any labels; one ANOTHER v2 session of the same tag minted, which shares the session's rows; the session's
    /// text and a decimal, an arm or a refusal number after it; any text, near-misses of both versions included) and any
    /// sequence, `OrderSessions::minted_by` of the id's key and the session's space is `order_client_id_minted_by` of
    /// the texts, and `OrderSessions::in_space` is `order_client_id_in_session_space`; neither adds a row or a foreign
    /// id. A session has a space exactly when the generator keys its ids by a session row of its own.
    #[test]
    fn the_ownership_checks_on_a_key_answer_as_the_text_ones(
        (kind, tag, hex, base) in (0..3, proptest::option::of("[a-z0-9]{1,4}"), "[0-9a-f]{8}", 0u64..36u64.pow(12)),
        junk in prop_oneof!["\\PC{0,16}", "([a-zA-Z0-9]{1,5}[VWv])?[0-9a-zA-Z]{7,13}"],
        (shape, labels, account_id) in (shape(), labels(), 0i64..1_400),
        (seq, other) in (0u64..(1 << 40), prop_oneof![0u64..(1 << 41), 0u64..36u64.pow(12)]),
        sequence in prop_oneof![0u64..(1 << 41), any::<u64>()],
        pick in 0..6,
        text in prop_oneof![
            "\\PC{0,36}",
            "([a-z0-9]{1,4}V)?[0-9a-fA-F]{6,9}[0-9]{0,22}",
            "([a-z0-9]{1,4}W)?[GCTMSEX][0-9A-Z]{4}([0-9A-Z]{2})?[0-9a-zA-Z]{5,14}(OL|CS|XX)(EN|TP[1-9A-Z])?(R[0-9]{1,3})?",
        ],
        digits in "[0-9]{0,22}",
    ) {
        let v2 = |base: u64| {
            let mut u12 = [0u8; 12];
            let body = std::str::from_utf8(write_base36(base, 12, &mut u12)).unwrap().to_string();
            format!("{}W{body}", tag.as_deref().unwrap_or(""))
        };
        let session = match kind {
            0 => tag.as_deref().map_or_else(|| hex.clone(), |t| format!("{t}V{hex}")),
            1 => v2(base),
            _ => junk,
        };
        let plan = OrderClientIdPlan::new(shape, OrderClientIdAccountCode::of_id(account_id));
        // a space exactly where the generator keys its ids under a row of its own session
        let space = OrderIdSpace::of(&session);
        let id = match pick {
            // only a session of the generator's shape mints (a junk one trips its charset assert): junk takes `text`
            0 if space.is_some() => {
                String::from(plan.mint(&mut OrderClientIdGenerator::resume(session.clone(), seq), labels))
            }
            // another v2 session of the same tag, its base `other` past this one's
            1 => {
                let theirs = v2((base + other) % 36u64.pow(12));
                String::from(plan.mint(&mut OrderClientIdGenerator::resume(theirs, seq), labels))
            }
            2 => format!("{session}{digits}"),
            3 => format!("{session}a{digits}"),
            4 => format!("{session}r{digits}"),
            _ => text,
        };
        let own_row = OrderClientIdPlan::NEUTRAL.mint_row(
            &OrderClientIdGenerator::resume(session.clone(), 0),
            OrderClientIdSource::Engine,
            OrderClientIdStrategyCode::NONE,
            &OrderSessions::new(),
        );
        prop_assert_eq!(space.is_some(), own_row.is_some(), "{:?}", session);
        prop_assert!(kind == 2 || space.is_some(), "a session the generator mints decodes: {:?}", session);
        let Some(space) = space else { return Ok(()) };
        prop_assert_eq!(space.is_v2(), OrderClientIdGenerator::resume(session.clone(), 0).is_v2());
        let t = OrderSessions::new();
        let key = t.parse(&id);
        let table = (t.rows(), t.foreign_ids());
        prop_assert_eq!(
            t.minted_by(key, space, sequence),
            order_client_id_minted_by(&id, &session, sequence),
            "{:?} of {:?} below {}", id, session, sequence
        );
        prop_assert_eq!(
            t.in_space(key, space),
            order_client_id_in_session_space(&id, &session),
            "{:?} in {:?}'s space", id, session
        );
        prop_assert_eq!((t.rows(), t.foreign_ids()), table, "a check adds no row and no foreign id");
    }
}

fn labels() -> impl Strategy<Value = OrderClientIdLabels> {
    (
        0..OrderClientIdSource::ALL.len(),
        0..=OrderClientIdStrategyCode::MAX_ID,
        0..OrderClientIdIntent::ALL.len(),
        role(),
        0u8..=99,
    )
        .prop_map(|(src, strat, intent, role, generation)| OrderClientIdLabels {
            src: OrderClientIdSource::ALL[src],
            strat: OrderClientIdStrategyCode::new(strat).unwrap(),
            intent: OrderClientIdIntent::ALL[intent],
            role,
            generation,
        })
}
