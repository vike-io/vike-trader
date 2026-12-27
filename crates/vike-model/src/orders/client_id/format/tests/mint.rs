//! The v2 mint: every worked example minted from its parts and parsed back, every Binance shape, a v1
//! session through every plan, the mint against its `format!` reference, base36, case and the intent
//! matrix.

use super::*;

fn role_code(role: Option<OrderClientIdLegRole>) -> String {
    let d = |n: u8| UPPER36[n as usize] as char;
    match role {
        None => String::new(),
        Some(OrderClientIdLegRole::Entry) => "EN".into(),
        Some(OrderClientIdLegRole::Stop) => "SL".into(),
        Some(OrderClientIdLegRole::Target(n)) => format!("TP{}", d(n)),
        Some(OrderClientIdLegRole::Member(n)) => format!("M{}", d(n)),
    }
}

/// The `format!` reference the hand-rolled mint is pinned against.
fn reference(
    tag: &str,
    o: OrderClientIdLabels,
    account: Option<OrderClientIdAccountCode>,
    u: &str,
) -> String {
    let r = if o.generation == 0 { String::new() } else { format!("R{}", o.generation) };
    format!(
        "{tag}{}{}{}{u}{}{}{r}",
        o.src.letter() as char,
        o.strat,
        account.map_or(String::new(), |a| a.to_string()),
        o.intent.code(),
        role_code(o.role),
    )
}

/// (id, tag, src, strat, account id (None = compact), U width, session U, intent, role, R)
type Example = (
    &'static str,
    &'static str,
    OrderClientIdSource,
    &'static str,
    Option<i64>,
    u8,
    &'static str,
    OrderClientIdIntent,
    Option<OrderClientIdLegRole>,
    u8,
);

/// Every worked example of decision 0270 (its sections 0, 3.3 and 3.4), minted from its parts and
/// parsed back to them.
#[test]
fn every_worked_example_is_minted_from_its_parts_and_parsed_back() {
    use OrderClientIdIntent::*;
    use OrderClientIdSource::*;
    let examples: &[Example] = &[
        (
            "S00A307k3x9q2m7d1p4CSSLR2",
            "",
            Strategy,
            "00A3",
            Some(7),
            12,
            "k3x9q2m7d1p4",
            CloseShort,
            Some(OrderClientIdLegRole::Stop),
            2,
        ),
        (
            "S00A3k3x9q2m7d1p4CSSLR2",
            "",
            Strategy,
            "00A3",
            None,
            12,
            "k3x9q2m7d1p4",
            CloseShort,
            Some(OrderClientIdLegRole::Stop),
            2,
        ),
        (
            "C00000Bq7w2e9r4t1y6FLSL",
            "",
            Cli,
            "0000",
            Some(11),
            12,
            "q7w2e9r4t1y6",
            PlainCloseLong,
            Some(OrderClientIdLegRole::Stop),
            0,
        ),
        (
            "S00A408c9v8b7n6m5l3CLSLR1",
            "",
            Strategy,
            "00A4",
            Some(8),
            12,
            "c9v8b7n6m5l3",
            CloseLong,
            Some(OrderClientIdLegRole::Stop),
            1,
        ),
        (
            "M000004k3x9q2m7d1p4CLTP1",
            "",
            Mcp,
            "0000",
            Some(4),
            12,
            "k3x9q2m7d1p4",
            CloseLong,
            Some(OrderClientIdLegRole::Target(1)),
            0,
        ),
        (
            "G00000Dm4n8b2v6c1x0OLEN",
            "",
            Gui,
            "0000",
            Some(13),
            12,
            "m4n8b2v6c1x0",
            OpenLong,
            Some(OrderClientIdLegRole::Entry),
            0,
        ),
        (
            "S01Z90Fz8y7x6w5v4u3CSTP1R3",
            "",
            Strategy,
            "01Z9",
            Some(15),
            12,
            "z8y7x6w5v4u3",
            CloseShort,
            Some(OrderClientIdLegRole::Target(1)),
            3,
        ),
        (
            "T00001Ah5g4f3d2s1a9FSM2",
            "",
            Telegram,
            "0000",
            Some(46),
            12,
            "h5g4f3d2s1a9",
            PlainCloseShort,
            Some(OrderClientIdLegRole::Member(2)),
            0,
        ),
        (
            "S00C10Hp0o9i8u7y6t5CLSL",
            "",
            Strategy,
            "00C1",
            Some(17),
            12,
            "p0o9i8u7y6t5",
            CloseLong,
            Some(OrderClientIdLegRole::Stop),
            0,
        ),
        (
            "S00C20Jr5e4w3q2a1z8OLEN",
            "",
            Strategy,
            "00C2",
            Some(19),
            12,
            "r5e4w3q2a1z8",
            OpenLong,
            Some(OrderClientIdLegRole::Entry),
            0,
        ),
        ("C00000Kd1e2f3a4b5c6OL", "", Cli, "0000", Some(20), 12, "d1e2f3a4b5c6", OpenLong, None, 0),
        (
            "S00A30Mj2k3l4m5n6o7OLEN",
            "",
            Strategy,
            "00A3",
            Some(22),
            12,
            "j2k3l4m5n6o7",
            OpenLong,
            Some(OrderClientIdLegRole::Entry),
            0,
        ),
        (
            "S00A307k3x9q2m7d1p4CSTP9R99",
            "",
            Strategy,
            "00A3",
            Some(7),
            12,
            "k3x9q2m7d1p4",
            CloseShort,
            Some(OrderClientIdLegRole::Target(9)),
            99,
        ),
        (
            "wxyzWS00A307k3x9q2m7d1p4CSTP9R99",
            "wxyz",
            Strategy,
            "00A3",
            Some(7),
            12,
            "k3x9q2m7d1p4",
            CloseShort,
            Some(OrderClientIdLegRole::Target(9)),
            99,
        ),
        // 3.4's longest broker code: U = 10, no `R`. U is the LOW ten digits of base + seq.
        (
            "S00A3k3x9q2m7d1CSTP9",
            "",
            Strategy,
            "00A3",
            None,
            10,
            "00k3x9q2m7d1",
            CloseShort,
            Some(OrderClientIdLegRole::Target(9)),
            0,
        ),
    ];
    for &(id, tag, src, code, account, width, session_u, intent, role, generation) in examples {
        let shape = match account {
            Some(_) => OrderClientIdShape::FULL,
            None => compact(width, if width == 12 { 99 } else { 0 }),
        };
        let plan = OrderClientIdPlan::new(
            shape,
            account.map_or(OrderClientIdAccountCode::NONE, OrderClientIdAccountCode::of_id),
        );
        let o = order(src, code, intent, role, generation);
        let minted = plan.mint(&mut at(tag, session_u), o);
        assert_eq!(minted, id);
        assert!(is_valid_crypto_order_client_id(minted.as_str()), "{id}");
        let Some(OrderClientIdReading::V2(p)) = parse_order_client_id(id) else {
            panic!("{id} did not parse v2")
        };
        assert_eq!(p.origin, (!tag.is_empty()).then_some(tag), "{id}");
        assert_eq!(
            (p.src, p.strat, p.intent, p.role, p.generation),
            (src, strat(code), intent, role, generation),
            "{id}"
        );
        assert_eq!(p.account, account.map(OrderClientIdAccountCode::of_id), "{id}");
        assert_eq!(p.unique.len(), width as usize, "{id}");
        assert!(session_u.ends_with(p.unique), "{id}");
    }
    // The two maxima: 27 untagged, 32 (exactly `is_valid_crypto_order_client_id`'s and OKX's ceiling) tagged.
    assert_eq!(examples[12].0.len(), 27);
    assert_eq!(examples[13].0.len(), 32);
    assert_eq!(examples[14].0.len(), 20);
}

/// The 3.4 fit's shapes, each at its worst case (target 35, the highest replacement), have the
/// lengths the fit was computed with, and the fixed-width `U` continues across a restart.
#[test]
fn every_binance_shape_mints_its_worst_case_and_resumes_its_unique_part() {
    for (width, max_gen, len) in
        [(12, 99, 25), (12, 9, 24), (11, 9, 23), (11, 0, 21), (10, 0, 20), (7, 0, 17)]
    {
        for tag in ["", "wxyz"] {
            let plan =
                OrderClientIdPlan::new(compact(width, max_gen), OrderClientIdAccountCode::NONE);
            let worst = order(
                OrderClientIdSource::Strategy,
                "ZZZZ",
                OrderClientIdIntent::CloseShort,
                Some(OrderClientIdLegRole::Target(35)),
                max_gen,
            );
            let mut g = OrderClientIdGenerator::resume(format!("{tag}Wzzzzzzzzzzzz"), 12_345);
            let first = plan.mint(&mut g, worst);
            let tag_cost = if tag.is_empty() { 0 } else { tag.len() + 1 };
            assert_eq!(first.len(), len + tag_cost, "{first}");
            assert_eq!(
                parse_order_client_id(first.as_str())
                    .map(|p| matches!(p, OrderClientIdReading::V2(_))),
                Some(true),
                "{first}"
            );
            let (session, seq) = g.state();
            let next = plan.mint(&mut g, worst);
            assert_eq!(plan.mint(&mut OrderClientIdGenerator::resume(session, seq), worst), next);
            assert_ne!(first, next);
        }
    }
}

/// THE neutral-plan pin: on a v1 session every plan and every label mints exactly what
/// `generate` minted, and a stem mints each leg whole, one sequence number per leg.
#[test]
fn a_v1_session_mints_exactly_the_ids_generate_mints_through_every_plan() {
    let shapes =
        [OrderClientIdShape::FULL, compact(12, 99), compact(11, 9), compact(10, 0), compact(7, 0)];
    for session in ["deadbeef", "westVdeadbeef", "ui", "a1b2c3d4"] {
        let mut old = OrderClientIdGenerator::resume(session.to_string(), 0);
        let mut new = OrderClientIdGenerator::resume(session.to_string(), 0);
        assert!(!new.is_v2());
        for (i, shape) in shapes.iter().cycle().take(200).enumerate() {
            let plan = OrderClientIdPlan::new(*shape, OrderClientIdAccountCode::of_id(i as i64));
            let o = order(
                OrderClientIdSource::ALL[i % 6],
                "00A3",
                OrderClientIdIntent::ALL[i % 6],
                Some(OrderClientIdLegRole::Stop),
                3,
            );
            assert_eq!(plan.mint(&mut new, o), old.generate());
            let stem = plan.generate_stem(
                &mut new,
                OrderClientIdSource::Strategy,
                OrderClientIdStrategyCode::NONE,
            );
            assert_eq!(stem.as_str(), None);
            assert_eq!(
                stem.leg(&mut new, OrderClientIdIntent::OpenLong, OrderClientIdLegRole::Entry),
                old.generate()
            );
            assert_eq!(
                stem.leg(&mut new, OrderClientIdIntent::CloseLong, OrderClientIdLegRole::Stop),
                old.generate()
            );
        }
        assert_eq!(new.state(), old.state());
    }
    let mut neutral = OrderClientIdGenerator::new(Some("deadbeef"));
    assert_eq!(
        OrderClientIdPlan::NEUTRAL.mint(&mut neutral, OrderClientIdLabels::NEUTRAL),
        "deadbeef0"
    );
}

/// The mint functions are byte-identical to a `format!` reference, across shapes, tags, labels and
/// a wide sequence range.
#[test]
fn the_mint_is_byte_identical_to_a_format_reference() {
    let shapes =
        [OrderClientIdShape::FULL, compact(12, 99), compact(11, 9), compact(10, 0), compact(7, 0)];
    let roles = [
        None,
        Some(OrderClientIdLegRole::Entry),
        Some(OrderClientIdLegRole::Stop),
        Some(OrderClientIdLegRole::Target(1)),
        Some(OrderClientIdLegRole::Target(35)),
        Some(OrderClientIdLegRole::Member(27)),
    ];
    for tag in ["", "a", "wxyz"] {
        for shape in shapes {
            for no_tag in [false, true] {
                let shape = OrderClientIdShape { tag: !no_tag, ..shape };
                let account = OrderClientIdAccountCode::of_id(1_295);
                let plan = OrderClientIdPlan::new(shape, account);
                let base = 36u64.pow(12) - 5_000; // the 12-digit U wraps inside the range below
                let mut g = OrderClientIdGenerator::resume(
                    v2_session(OrderClientIdOrigin::parse(tag).ok().as_ref(), base),
                    0,
                );
                for seq in 0..10_000u64 {
                    let o = order(
                        OrderClientIdSource::ALL[(seq % 6) as usize],
                        "Z0A9",
                        OrderClientIdIntent::ALL[(seq % 6) as usize],
                        roles[(seq % 6) as usize],
                        (seq % (u64::from(shape.max_gen) + 1)) as u8,
                    );
                    let mut u = [0u8; 12];
                    let u = std::str::from_utf8(write_base36(
                        base + seq,
                        shape.u_width as usize,
                        &mut u,
                    ))
                    .unwrap()
                    .to_string();
                    let shown_tag =
                        if tag.is_empty() || no_tag { String::new() } else { format!("{tag}W") };
                    let want = reference(&shown_tag, o, shape.account.then_some(account), &u);
                    assert_eq!(plan.mint(&mut g, o), want, "seq {seq}");
                }
            }
        }
    }
}

#[test]
fn write_base36_renders_the_low_digits_zero_padded() {
    let mut b = [0u8; 12];
    assert_eq!(write_base36(0, 12, &mut b), b"000000000000");
    assert_eq!(write_base36(35, 3, &mut b), b"00z");
    assert_eq!(write_base36(36, 2, &mut b), b"10");
    assert_eq!(write_base36(36u64.pow(12) - 1, 12, &mut b), b"zzzzzzzzzzzz");
    assert_eq!(write_base36(36u64.pow(12), 12, &mut b), b"000000000000", "mod 36^12");
    assert_eq!(write_base36(7, 0, &mut b), b"");
    for n in [1u64, 35, 36, 1_000_000, 4_738_381_338_321_616_895, u64::MAX] {
        let mut s = String::new();
        let mut m = n;
        while m > 0 {
            s.insert(0, LOWER36[(m % 36) as usize] as char);
            m /= 36;
        }
        let low12 = format!("{s:0>12}");
        let low12 = &low12[low12.len() - 12..];
        assert_eq!(std::str::from_utf8(write_base36(n, 12, &mut b)).unwrap(), low12, "{n}");
    }
}

/// Two of our ids of one shape never differ only by case: `U` is lower-case, every label upper-case.
#[test]
fn no_two_ids_of_one_generator_differ_only_by_case() {
    let shapes =
        [OrderClientIdShape::FULL, compact(12, 99), compact(11, 9), compact(10, 0), compact(7, 0)];
    let mut g = OrderClientIdGenerator::resume("apWzzzzzzzzzzzz".into(), 0);
    let mut ids = std::collections::HashSet::new();
    let mut folded = std::collections::HashSet::new();
    for i in 0..20_000usize {
        let plan = OrderClientIdPlan::new(
            shapes[i % shapes.len()],
            OrderClientIdAccountCode::of_id((i % 1_300) as i64),
        );
        let o = order(
            OrderClientIdSource::ALL[i % 6],
            "00A3",
            OrderClientIdIntent::ALL[(i / 6) % 6],
            None,
            0,
        );
        let id = plan.mint(&mut g, o);
        folded.insert(id.as_str().to_ascii_lowercase());
        assert!(ids.insert(id));
    }
    assert_eq!(folded.len(), ids.len());
}

/// The intent rule over its whole domain: spot or margin, reduce-only or not, buy or sell, and a
/// short, flat or long position.
#[test]
fn the_intent_matrix_is_exhaustive() {
    // (cash, reduce_only, side) -> the codes at position -1, 0, +1
    let table: [(bool, bool, i32, [&str; 3]); 8] = [
        (true, false, 1, ["OL", "OL", "OL"]),
        (true, true, 1, ["OL", "OL", "OL"]),
        (true, false, -1, ["CL", "CL", "CL"]),
        (true, true, -1, ["CL", "CL", "CL"]),
        (false, true, 1, ["CS", "CS", "CS"]),
        (false, true, -1, ["CL", "CL", "CL"]),
        (false, false, 1, ["FS", "OL", "OL"]),
        (false, false, -1, ["OS", "OS", "FL"]),
    ];
    for (cash, reduce_only, side, codes) in table {
        for (position, code) in [-1.0, 0.0, 1.0].into_iter().zip(codes) {
            let intent = OrderClientIdIntent::of(side, reduce_only, cash, position);
            assert_eq!(
                intent.code(),
                code,
                "cash {cash} reduce-only {reduce_only} side {side} at {position}"
            );
            assert_eq!(OrderClientIdIntent::from_code(code.as_bytes()), Some(intent));
            if cash {
                assert!(matches!(
                    intent,
                    OrderClientIdIntent::OpenLong | OrderClientIdIntent::CloseLong
                ));
            }
        }
    }
}
