use std::sync::{Arc, Mutex};
use vike_model::orders::client_id::origin::origin_of_order_client_id;
use vike_model::orders::client_id::{
    FOREIGN_SESSION, OrderClientId, OrderClientIdReading, OrderIdKey, OrderIdKeyParts,
    OrderIdRowLabels, OrderIdShape, OrderIdSpace, OrderIdSuffix, OrderKeyLease, OrderSessionsRead,
    OrderSessionsRender, lease_read, lease_write, parse_order_client_id, with_order_lease,
    with_order_table,
};

use super::*;

/// The parts of `id`, which must be ours.
fn parts(id: &str) -> (String, u8, u64, String) {
    let p = OrderIdKeyParts::split(id).unwrap_or_else(|| panic!("{id} splits"));
    (p.prefix.to_string(), p.form, p.value, p.suffix.to_string())
}

#[test]
fn our_ids_split_around_their_number() {
    assert_eq!(parts("deadbeef17"), ("deadbeef".into(), 0, 17, String::new()));
    assert_eq!(parts("deadbeef0"), ("deadbeef".into(), 0, 0, String::new()));
    assert_eq!(parts("westVdeadbeef123"), ("westVdeadbeef".into(), 0, 123, String::new()));
    let (prefix, form, _, suffix) = parts("E000000k3x9q2m7d1p4OL");
    assert_eq!((prefix.as_str(), form, suffix.as_str()), ("E000000", 12, "OL"));
    let (prefix, form, _, suffix) = parts("abWS00A3k3x9q2mCLTP1R12");
    assert_eq!((prefix.as_str(), form, suffix.as_str()), ("abWS00A3", 7, "CLTP1R12"));
}

/// A core's ARM id, `<session>a<n>` (the owner's «A да» of 2026-12-02), splits around its number under every session
/// kind, so the journal writes it as numbers, and every one is a key of ours: its prefix is a table row of any length
/// (N1's 13-byte inline key held a v2 session's arm foreign). A number with a leading zero, or no session, is no arm.
#[test]
fn an_arm_id_splits_around_its_number() {
    assert_eq!(parts("deadbeefa42"), ("deadbeefa".into(), 0, 42, String::new()));
    assert_eq!(parts("deadbeefa0"), ("deadbeefa".into(), 0, 0, String::new()));
    assert_eq!(parts("abVdeadbeefa7"), ("abVdeadbeefa".into(), 0, 7, String::new()));
    assert_eq!(parts("westVdeadbeefa7"), ("westVdeadbeefa".into(), 0, 7, String::new()));
    assert_eq!(parts("Wk3x9q2m7d1p4a42"), ("Wk3x9q2m7d1p4a".into(), 0, 42, String::new()));
    assert_eq!(parts("westWk3x9q2m7d1p4a42"), ("westWk3x9q2m7d1p4a".into(), 0, 42, String::new()));
    let t = OrderSessions::new();
    for text in [
        "deadbeefa42",
        "abVdeadbeefa7",
        "westVdeadbeefa7",
        "Wk3x9q2m7d1p4a42",
        "westWk3x9q2m7d1p4a42",
    ] {
        let key = t.parse(text);
        assert!(key.is_ours(), "{text}");
        assert_eq!(t.render(key), text);
        assert_eq!(t.parse(t.render(key).as_str()), key);
    }
    for text in [
        "deadbeefa042",
        "deadbeefa",
        "deadbeefa4x",
        "deadbeeffa4",
        "Wk3x9q2m7d1pa4",
        "a42",
        "Wk3x9q2m7d1P4a4",
    ] {
        assert_eq!(OrderIdKeyParts::split(text), None, "{text}");
        assert!(!t.parse(text).is_ours(), "{text}");
    }
}

/// A session's arm row by its numbers ([`OrderSessions::arm_row`]) is the row its arm ids' text parses into, asked
/// before the parse or after it: the prefix rendered from the session's numbers is the session's own text.
#[test]
fn a_sessions_arm_row_by_its_numbers_is_the_row_its_arm_ids_parse_into() {
    for session in [
        "deadbeef",
        "abVdeadbeef",
        "westVdeadbeef",
        "Wk3x9q2m7d1p4",
        "westWk3x9q2m7d1p4",
        "W000000000000",
    ] {
        let space = OrderIdSpace::of(session).unwrap_or_else(|| panic!("{session} is a session"));
        let mut text = String::new();
        space.write_session(&mut text);
        assert_eq!(text, session, "rendered from its numbers");
        let arm_id = format!("{session}a7");
        let first = OrderSessions::new();
        let by_number = first.arm_row(space);
        assert_eq!(first.parse(&arm_id).session(), by_number, "{session}: asked before the parse");
        let after = OrderSessions::new();
        let parsed = after.parse(&arm_id).session();
        assert_eq!(after.arm_row(space), parsed, "{session}: asked after the parse");
    }
}

/// A core's REFUSAL id, `<session>r<n>` (the owner's «yes» of 2026-12-24), is the arm id's twin under its own letter.
/// Under every session kind the key built from the session's refusal row ([`OrderSessions::refusal_row`]) and a
/// number, with no text, IS its text's key (the first numbers and the last, asked before the parse or after it),
/// renders that text and is no order's id; any number of them adds no row and no foreign id. A leading zero, no
/// session, or both letters in one text, is a foreign id.
#[test]
fn a_refusal_id_is_a_key_of_its_sessions_refusal_row() {
    assert_eq!(parts("deadbeefr42"), ("deadbeefr".into(), 0, 42, String::new()));
    assert_eq!(parts("westWk3x9q2m7d1p4r0"), ("westWk3x9q2m7d1p4r".into(), 0, 0, String::new()));
    for session in [
        "deadbeef",
        "abVdeadbeef",
        "westVdeadbeef",
        "Wk3x9q2m7d1p4",
        "westWk3x9q2m7d1p4",
        // both letters inside the session: the LAST one is the id's
        "W0000000000ar",
    ] {
        let space = OrderIdSpace::of(session).unwrap_or_else(|| panic!("{session} is a session"));
        let (first, after) = (OrderSessions::new(), OrderSessions::new());
        let row = first.refusal_row(space);
        assert_ne!(row, first.arm_row(space), "{session}: its own row, never the arm's");
        let table = (first.rows(), first.foreign_ids());
        for n in [0, 1, 7, u64::MAX] {
            let text = format!("{session}r{n}");
            let key = OrderIdKey::from_numbers(row, n, OrderIdSuffix::NONE).expect("a key of ours");
            assert_eq!(first.render(key), text, "rendered from the row and the number");
            assert_eq!(first.parse(&text), key, "{text}: asked before the parse");
            assert_eq!(first.lookup(&text), Some(key), "{text}");
            let parsed = after.parse(&text);
            assert!(parsed.is_ours(), "{text}");
            assert_eq!(after.refusal_row(space), parsed.session(), "{text}: asked after the parse");
            assert_eq!(after.render(parsed), text);
            assert_eq!(first.shape_of(key), OrderIdShape::of_text(&text), "{text}");
            assert!(
                !first.minted_by(key, space, u64::MAX) && !first.in_space(key, space),
                "{text}"
            );
            assert_eq!(first.row_labels(key), None, "{text}");
        }
        assert_eq!((first.rows(), first.foreign_ids()), table, "{session}: nothing added");
    }
    let t = OrderSessions::new();
    for text in [
        "deadbeefr042",
        "deadbeefr",
        "deadbeefr4x",
        "deadbeeffr4",
        "Wk3x9q2m7d1pr4",
        "r42",
        "Wk3x9q2m7d1P4r4",
        "deadbeefR4",
        "deadbeefa4r5",
        "deadbeefr4a5",
    ] {
        assert_eq!(OrderIdKeyParts::split(text), None, "{text}");
        assert!(!t.parse(text).is_ours(), "{text}");
    }
}

/// Ours by numbers: one session row per (prefix, form), the number, the suffix as three numbers; ids of one prefix
/// share a row, a tagged v1 session's 14-byte prefix included (N1's 13-byte inline key made it foreign).
#[test]
fn our_ids_are_a_session_row_a_number_and_a_suffix() {
    let t = OrderSessions::new();
    let a = t.parse("deadbeef17");
    let b = t.parse("deadbeef18");
    let c = t.parse("westVdeadbeef123");
    let leg = t.parse("abWS00A3k3x9q2mCLTP1R12");
    assert!(a.is_ours() && b.is_ours() && c.is_ours() && leg.is_ours());
    assert_eq!((a.session(), a.number(), a.suffix()), (b.session(), 17, OrderIdSuffix::NONE));
    assert_eq!(b.number(), 18);
    assert_ne!(c.session(), a.session(), "another prefix, another row");
    assert_eq!(leg.suffix().write().as_str(), "CLTP1R12");
    assert_eq!(t.rows(), 4, "the foreign row and three prefixes");
    assert_eq!(t.parse("deadbeef17"), a, "a text parsed again is the same key");
}

/// A v2 key's labels are its session row's, read with no text: what the parse of its text reads, in every v2 shape
/// (full, compact, tagged, a leg, a replacement). A v1 id, an arm and a foreign id have none: their text is read.
#[test]
fn a_v2_keys_row_labels_are_its_texts() {
    let t = OrderSessions::new();
    for id in [
        "E000000k3x9q2m7d1p4OL",
        "S00A307k3x9q2m7d1p4CSTP9",
        "wxyzWS00A307k3x9q2m7d1p4CSTP9R12",
        "abWS00A3k3x9q2mCLTP1R12",
        "S00A3k3x9q2m7d1p4CSSL",
    ] {
        let Some(OrderClientIdReading::V2(p)) = parse_order_client_id(id) else {
            panic!("{id} is v2")
        };
        let want = OrderIdRowLabels { src: p.src, strat: p.strat, account: p.account };
        assert_eq!(t.row_labels(t.parse(id)), Some(want), "{id}");
    }
    for id in ["deadbeef17", "westVdeadbeef123", "deadbeefa42", "EXT-ORD-12", ""] {
        assert_eq!(t.row_labels(t.parse(id)), None, "{id}");
    }
}

/// A key's shape is its text's reading, a key of ours answered with no text: v1, tagged v1, v2 (full, tagged, a leg),
/// an arm under a v1 and a v2 session (an untagged v2 one starts upper-case: no v1 reading), and foreign ids (a
/// test's `c1` reads as v1, `EXT-ORD-12` as nothing).
#[test]
fn a_keys_shape_is_its_texts() {
    let t = OrderSessions::new();
    for id in [
        "deadbeef17",
        "westVdeadbeef123",
        "E000000k3x9q2m7d1p4OL",
        "wxyzWS00A307k3x9q2m7d1p4CSTP9R12",
        "abWS00A3k3x9q2mCLTP1R12",
        "deadbeefa42",
        "abVdeadbeefa7",
        "Wk3x9q2m7d1p4a42",
        "westWk3x9q2m7d1p4a42",
        "c1",
        "EXT-ORD-12",
        "",
    ] {
        assert_eq!(t.shape_of(t.parse(id)), OrderIdShape::of_text(id), "{id}");
    }
    assert_eq!(t.shape_of(t.parse("deadbeef17")), Some(OrderIdShape::V1));
    assert_eq!(t.shape_of(t.parse("Wk3x9q2m7d1p4a42")), None);
    assert!(matches!(t.shape_of(t.parse("E000000k3x9q2m7d1p4OL")), Some(OrderIdShape::V2(_))));
}

/// A key's instance tag is its text's (`origin_of_order_client_id`), asked by key: tagged and untagged v1 and v2 ids,
/// their arms, and foreign ids (a tag-shaped foreign text included).
#[test]
fn a_keys_origin_is_its_texts() {
    let t = OrderSessions::new();
    for id in [
        "deadbeef17",
        "westVdeadbeef123",
        "E000000k3x9q2m7d1p4OL",
        "wxyzWS00A307k3x9q2m7d1p4CSTP9R12",
        "abWS00A3k3x9q2mCLTP1R12",
        "deadbeefa42",
        "abVdeadbeefa7",
        "Wk3x9q2m7d1p4a42",
        "westWk3x9q2m7d1p4a42",
        "eastVdeadbeef",
        "c1",
        "EXT-ORD-12",
        "",
    ] {
        assert_eq!(t.origin_of(t.parse(id)).as_deref(), origin_of_order_client_id(id), "{id}");
    }
    assert_eq!(t.origin_of(t.parse("westVdeadbeef123")).as_deref(), Some("west"));
    assert_eq!(t.origin_of(t.parse("wxyzWS00A307k3x9q2m7d1p4CSTP9R12")).as_deref(), Some("wxyz"));
    assert_eq!(t.origin_of(t.parse("deadbeef17")), None);
}

/// Every id we did not mint, and every id the split would misread (a leading zero, no number, a session that is no
/// hex, a suffix no mint writes), is a foreign key: numbered once, rendered back, equal to no key of ours.
#[test]
fn every_other_id_is_a_foreign_key_and_equal_to_none_of_ours() {
    let t = OrderSessions::new();
    let ours = ["deadbeef17", "deadbeef1", "E000000k3x9q2m7d1p4OL"].map(|id| t.parse(id));
    for text in [
        "0x3fa9c1d2e3f40516",
        "EXT-ORD-12",
        "deadbeef017",
        "deadbeef",
        "sess1234",
        "ünïcode-id",
        "",
        "E000000k3x9q2m7d1p4OLR05",
    ] {
        let key = t.parse(text);
        assert!(!key.is_ours() && key.session() == FOREIGN_SESSION, "{text}");
        assert_eq!(t.render(key), text);
        assert_eq!(t.parse(text), key, "{text}: numbered once");
        assert!(ours.iter().all(|o| *o != key), "{text}");
    }
    assert_eq!(t.foreign_ids(), 8);
    assert!(ours.iter().all(OrderIdKey::is_ours));
}

/// **A chain's first generation is its root** (`OrderIdKey::first_generation`): every successor
/// `OrderIdKey::next_generation` makes, up to the shape's cap, has the chain's first key back, and so does a replacement
/// read from its text; a key never replaced, a v1 id, an arm and a foreign id are their own first generation.
#[test]
fn every_generation_of_a_chain_has_its_root_for_its_first() {
    let t = OrderSessions::new();
    for (first, cap) in [("wxyzWS00A307k3x9q2m7d1p4CSTP9", 99), ("S00A3k3x9q2m7d1p4CSSL", 9)] {
        let root = t.parse(first);
        let mut key = root;
        for n in 1..=cap {
            key = key.next_generation(cap).unwrap_or_else(|| panic!("{first}: generation {n}"));
            assert_ne!(key, root, "{first}: generation {n} is another key");
            assert_eq!(key.first_generation(), root, "{first}: generation {n}");
        }
    }
    let read = t.parse("abWS00A3k3x9q2mCLTP1R12").first_generation();
    assert_eq!(t.render(read), "abWS00A3k3x9q2mCLTP1", "a replacement read from its text");
    for id in
        ["S00A307k3x9q2m7d1p4OL", "deadbeef17", "westVdeadbeef123", "deadbeefa42", "EXT-ORD-12", ""]
    {
        let key = t.parse(id);
        assert_eq!(key.first_generation(), key, "{id}");
    }
}

/// **Within one session row `Ord` is mint order, then generation order** (`OrderIdKey`'s doc): each generation of a
/// mint is greater than the one before, and the next mint of the row is greater than every generation of it.
#[test]
fn within_one_session_row_a_key_orders_by_mint_then_generation() {
    let t = OrderSessions::new();
    let root = t.parse("wxyzWS00A307k3x9q2m7d1p4CSTP9");
    let gens: Vec<OrderIdKey> =
        std::iter::successors(Some(root), |k| k.next_generation(99)).collect();
    assert_eq!(gens.len(), 100, "PREMISE: the root and its 99 generations");
    assert!(gens.windows(2).all(|w| w[0] < w[1]), "each generation is greater than the one before");
    let next_mint = OrderIdKey::from_numbers(root.session(), root.number() + 1, root.suffix());
    let next_mint = next_mint.expect("the row's next mint");
    assert!(gens.iter().all(|&k| k < next_mint), "the next mint is greater than every generation");
}

#[test]
fn a_key_renders_its_text() {
    let t = OrderSessions::new();
    for text in [
        "deadbeef17",
        "westVdeadbeef123",
        "E000000k3x9q2m7d1p4OL",
        "abWS00A3k3x9q2mCLTP1R12",
        "EXT-ORD-12",
    ] {
        let key = t.parse(text);
        assert_eq!(t.render(key), text);
        assert_eq!(t.parse(t.render(key).as_str()), key);
    }
}

/// The lookup is the parse that adds nothing: a text the table holds (a foreign id it numbered, or any number of a
/// session row it holds) is the parse's key; a text the parse would ADD a row or a foreign id for is `None`, and the
/// table is unchanged by the asking.
#[test]
fn a_lookup_finds_what_the_parse_finds_and_adds_nothing() {
    let t = OrderSessions::new();
    let held =
        ["deadbeef17", "E000000k3x9q2m7d1p4OL", "EXT-ORD-12", "E000000k3x9q2m7d1p4OLR05", ""];
    let keys = held.map(|text| t.parse(text));
    let (rows, foreign) = (t.rows(), t.foreign_ids());
    for (text, key) in held.iter().zip(keys) {
        assert_eq!(t.lookup(text), Some(key), "{text}");
    }
    // another number of a held row is no new row: its key, as the parse gives it
    assert_eq!(t.lookup("deadbeef18"), Some(t.parse("deadbeef18")));
    for unknown in ["cafef00d17", "typo", "E000001k3x9q2m7d1p4OL", "deadbeefa3", "deadbeefr3"] {
        assert_eq!(t.lookup(unknown), None, "{unknown}");
    }
    assert_eq!((t.rows(), t.foreign_ids()), (rows, foreign), "the lookups added nothing");
}

/// The journal's writer reads a key's parts as the split reads its text; a foreign key has none.
#[test]
fn a_keys_parts_are_its_texts() {
    let t = OrderSessions::new();
    for text in ["deadbeef17", "abWS00A3k3x9q2mCLTP1R12", "Wk3x9q2m7d1p4a42", "Wk3x9q2m7d1p4r42"] {
        let key = t.parse(text);
        let want = OrderIdKeyParts::split(text);
        t.with_parts(key, |parts| assert_eq!(parts, want, "{text}"));
    }
    t.with_parts(t.parse("EXT-1"), |parts| assert!(parts.is_none()));
}

/// Parts no text of ours has render nothing: a form past base36's widest, a value its width cannot hold.
#[test]
fn parts_no_id_has_render_nothing() {
    let at = |form, value| OrderIdKeyParts { prefix: "E000000", form, value, suffix: "OL" };
    assert_eq!(at(13, 1).render(), None);
    assert_eq!(at(2, 36 * 36).render(), None);
    assert_eq!(at(2, 36 * 36 - 1).render(), Some(OrderClientId::new("E000000zzOL")));
}

/// A suffix reads only as a mint writes it: every intent, role and replacement, and nothing else.
#[test]
fn a_suffix_is_one_a_mint_writes() {
    use vike_model::orders::client_id::{
        MAX_GENERATION, MAX_ROLE_NUMBER, OrderClientIdIntent, OrderClientIdLegRole,
    };
    let roles = [None, Some(OrderClientIdLegRole::Entry), Some(OrderClientIdLegRole::Stop)]
        .into_iter()
        .chain((1..=MAX_ROLE_NUMBER).map(|n| Some(OrderClientIdLegRole::Target(n))))
        .chain((1..=MAX_ROLE_NUMBER).map(|n| Some(OrderClientIdLegRole::Member(n))));
    let mut seen = std::collections::BTreeSet::new();
    for role in roles {
        for intent in OrderClientIdIntent::ALL {
            for generation in 0..=MAX_GENERATION {
                let suffix = OrderIdSuffix::of_labels(intent, role, generation);
                let text = suffix.write();
                assert_eq!(OrderIdSuffix::read(text.as_str().as_bytes()), Some(suffix), "{text}");
                assert!(seen.insert(suffix), "{text}: one suffix, one text");
            }
        }
    }
    assert_eq!(seen.len(), 6 * 73 * 100);
    assert_eq!(OrderIdSuffix::read(b""), Some(OrderIdSuffix::NONE));
    for text in ["OLR0", "OLR05", "OLR100", "OLTP0", "OLXX", "XXEN", "OLENSL", "OL EN", "ol"] {
        assert_eq!(OrderIdSuffix::read(text.as_bytes()), None, "{text}");
    }
}

/// The trade lease's numbers (decision 0317's N5″ amendment; its frames write them, `vike_gatewayhub_client`'s
/// `proto::order_keys`): a key reads back from its sender's five numbers only when its suffix is one a mint writes and
/// a foreign key carries none; a row and a foreign id are declared from the table by number, and the same row in
/// another table renders the same text.
#[test]
fn a_key_crosses_the_lease_as_its_numbers() {
    let table = OrderSessions::new();
    let ours = table.parse("E000000k3x9q2m7d1p4OL");
    let foreign = table.parse("manual-1");
    for key in [ours, foreign, table.parse("deadbeef17"), OrderIdKey::EMPTY] {
        assert_eq!(OrderIdKey::from_numbers(key.session(), key.number(), key.suffix()), Some(key));
    }
    let suffix = |intent, role, generation| OrderIdSuffix { intent, role, generation };
    assert_eq!(
        OrderIdKey::from_numbers(0, 0, suffix(1, 0, 0)),
        None,
        "a foreign key has no suffix"
    );
    assert_eq!(
        OrderIdKey::from_numbers(1, 0, suffix(0, 1, 0)),
        None,
        "no mint writes a role alone"
    );
    assert_eq!(
        OrderIdKey::from_numbers(1, 0, suffix(1, 0, 100)),
        None,
        "past the last replacement"
    );
    let (prefix, form) = table.row_of(ours.session()).expect("its row is declared");
    assert_eq!((&*prefix, form), ("E000000", 12));
    assert_eq!(table.row_of(FOREIGN_SESSION), None);
    assert_eq!(table.row_of(99), None);
    assert_eq!(table.foreign_of(foreign.number()), Some(OrderClientId::new("manual-1")));
    assert_eq!(table.foreign_of(99), None);
    let other = OrderSessions::new();
    let row = other.row(&prefix, form);
    assert_eq!(other.render(ours.in_row(row)), OrderClientId::new("E000000k3x9q2m7d1p4OL"));
}

/// The empty id is one fixed key, foreign number 0 of every table, before any other id is numbered; it is the
/// default key and renders back to the empty text.
#[test]
fn the_empty_id_is_foreign_number_zero_of_every_table() {
    let t = OrderSessions::new();
    assert_eq!(t.foreign_ids(), 1, "the empty id, numbered by the table's birth");
    assert_eq!(t.foreign_of(0), Some(OrderClientId::default()));
    let first = t.parse("manual-1");
    assert_eq!((first.session(), first.number()), (FOREIGN_SESSION, 1), "the next foreign id");
    for table in [&t, &OrderSessions::new()] {
        assert_eq!(table.parse(""), OrderIdKey::EMPTY);
        assert_eq!(table.render(OrderIdKey::EMPTY), "");
        assert!(table.with_parts(OrderIdKey::EMPTY, |parts| parts.is_none()));
    }
    assert_eq!(OrderIdKey::default(), OrderIdKey::EMPTY);
    assert!(OrderIdKey::EMPTY.is_empty() && !OrderIdKey::EMPTY.is_ours());
    assert!(!first.is_empty() && !t.parse("deadbeef17").is_empty());
}

/// A key's serde is its text through the table in scope, the bytes its text writes in JSON and in named msgpack;
/// outside every scope it is an error both ways, never a number, but for the empty id, `""` in every table. Scopes
/// nest and the outer table is back after.
#[test]
fn a_keys_serde_is_its_text_under_the_table_in_scope() {
    use std::sync::Arc;

    let t = Arc::new(OrderSessions::new());
    let texts = ["E000000k3x9q2m7d1p4OL", "deadbeef17", "Wk3x9q2m7d1p4a42", "manual-1", ""];
    for text in texts {
        let key = t.parse(text);
        let id = OrderClientId::new(text);
        let json = serde_json::to_string(&id).expect("a text serializes");
        let packed = rmp_serde::to_vec_named(&id).expect("a text packs");
        if text.is_empty() {
            assert_eq!(serde_json::to_string(&key).expect("the empty id needs no table"), json);
            assert_eq!(serde_json::from_str::<OrderIdKey>(&json).expect("no table"), key);
        } else {
            assert!(serde_json::to_string(&key).is_err(), "{text}: no scope, no bytes");
            assert!(serde_json::from_str::<OrderIdKey>(&json).is_err(), "{text}: no scope, no key");
        }
        with_order_table(&t, || {
            assert_eq!(serde_json::to_string(&key).expect("in scope"), json, "{text}");
            assert_eq!(rmp_serde::to_vec_named(&key).expect("in scope"), packed, "{text}");
            assert_eq!(serde_json::from_str::<OrderIdKey>(&json).expect("in scope"), key);
            assert_eq!(rmp_serde::from_slice::<OrderIdKey>(&packed).expect("in scope"), key);
        });
    }
    let err = serde_json::to_string(&t.parse("c1")).expect_err("no scope");
    assert!(err.to_string().contains("outside its table's scope"), "{err}");
    // `c1` is foreign number 2 of `t` (after the empty id and `manual-1`), and number 2 of `inner` is `c2`
    let inner = Arc::new(OrderSessions::new());
    inner.parse("c3");
    inner.parse("c2");
    let c1 = t.parse("c1");
    with_order_table(&t, || {
        with_order_table(&inner, || {
            assert_eq!(serde_json::to_string(&c1).expect("in scope"), r#""c2""#, "the inner table");
        });
        assert_eq!(serde_json::to_string(&c1).expect("in scope"), r#""c1""#, "the outer one back");
    });
    assert!(serde_json::to_string(&c1).is_err(), "no scope after the last");
}

/// A log line's key renders through its table, as its text.
#[test]
fn a_keys_display_is_its_text() {
    let t = OrderSessions::new();
    for text in ["E000000k3x9q2m7d1p4OL", "manual-1", ""] {
        assert_eq!(t.display(t.parse(text)).to_string(), text);
    }
}

/// A lease's hook that numbers a peer's row `n` as row `n + 1` here and notes every key written.
struct Shift(Vec<OrderIdKey>);

impl OrderKeyLease for Shift {
    fn write(
        &mut self,
        key: OrderIdKey,
        _sessions: &dyn OrderSessionsRender,
    ) -> Result<(), String> {
        self.0.push(key);
        Ok(())
    }

    fn read(&mut self, key: OrderIdKey) -> Result<OrderIdKey, String> {
        if key.is_ours() { Ok(key.in_row(key.session() + 1)) } else { Err("not declared".into()) }
    }
}

/// Inside a lease scope a key is its numbers, noted by the hook as it is written and translated by it as it is read;
/// the empty id is foreign number 0 and needs neither; outside the scope the text form is back.
#[test]
fn a_keys_serde_in_a_lease_scope_is_its_numbers_through_the_hook() {
    let t = Arc::new(OrderSessions::new());
    let key = t.parse("deadbeef17");
    let foreign = t.parse("manual-1");
    let hook = Arc::new(Mutex::new(Shift(Vec::new())));
    let json = with_order_lease(&t, hook.clone(), || {
        serde_json::to_string(&(key, OrderIdKey::EMPTY)).expect("in a lease scope")
    });
    assert_eq!(json, format!("[[{},17,0,0,0],[0,0,0,0,0]]", key.session()));
    assert_eq!(hook.lock().expect("the hook").0, vec![key], "the empty id is noted by none");
    let read: (OrderIdKey, OrderIdKey) =
        with_order_lease(&t, hook.clone(), || serde_json::from_str(&json)).expect("declared");
    assert_eq!(read, (key.in_row(key.session() + 1), OrderIdKey::EMPTY), "the hook's translation");
    let undeclared = format!("[0,{},0,0,0]", foreign.number());
    let refused = with_order_lease(&t, hook, || serde_json::from_str::<OrderIdKey>(&undeclared));
    assert!(refused.is_err(), "a number the hook refuses ends the read");
    assert!(lease_write(key).is_err() && lease_read(1, 1, OrderIdSuffix::NONE).is_err());
    let text = with_order_table(&t, || serde_json::to_string(&key)).expect("in scope");
    assert_eq!(text, r#""deadbeef17""#, "the text form outside the lease scope");
}

/// **A session not of the generator's shape** (an older vike.db's past one) is numbered once by its text, adding no
/// row and no foreign id, and the table tells a FOREIGN key it minted by that number: the key's text by the session's
/// text rule, read inside the table. A key of ours is none of its (the rule's known limit: a 7-hex `deadbee`'s
/// `deadbee12` splits as a v1 id), nor is a number the table never gave.
#[test]
fn a_session_off_shape_tells_its_foreign_ids_by_key() {
    let t = OrderSessions::new();
    let before = (t.rows(), t.foreign_ids());
    let sess = t.session_off_shape("sess");
    let deadbee = t.session_off_shape("deadbee");
    assert_eq!((t.rows(), t.foreign_ids()), before, "a session adds no row and no foreign id");
    assert_eq!(t.session_off_shape("sess"), sess, "numbered once");
    assert_ne!(sess, deadbee);
    let minted = |id: &str, session: u32, last: u64| {
        OrderSessionsRender::minted_by_off_shape(&t, t.parse(id), session, last)
    };
    assert!(minted("sess2", sess, 3), "below its last");
    assert!(!minted("sess3", sess, 3), "at its last");
    assert!(!minted("sess02", sess, 3), "not a canonical number");
    assert!(!minted("sess2", deadbee, 3), "another session's");
    assert!(t.parse("deadbee12").is_ours() && !minted("deadbee12", deadbee, 20), "a key of ours");
    assert!(!minted("sess2", deadbee + 1, 3), "a number the table never gave");
}

/// **A venue order's `EXT-` key from its typed parts is the key a parse of its text gives** (the fence's P6): its text
/// never splits (no id of ours has the shape, whatever the venue's own id), so it is the same FOREIGN key, and the
/// journal and a snapshot, which write a foreign key as its text, keep their bytes. A look-up adds nothing.
#[test]
fn an_external_key_from_its_parts_is_its_texts_parse() {
    use vike_model::Venue;
    use vike_model::events::PositionSide;
    use vike_model::orders::client_id::OrderIdExternal;

    let t = OrderSessions::new();
    let ids = ["v9", "17", "deadbeef17", "a42", "Wk3x9q2m7d1p4", "E000000k3x9q2m7d1p4OL", ""]
        .map(vike_model::OrderVenueId::new);
    let mut cases: Vec<(OrderIdExternal<'_>, String)> = ids
        .iter()
        .map(|id| {
            let ext = OrderIdExternal::VenueOrder { venue: Venue::Bybit, venue_order_id: id };
            (ext, format!("EXT-bybit-{id}"))
        })
        .collect();
    // a report's symbol: this crate links no `vike-marketdata` to name the type
    let symbol = vike_model::PositionStatusReport::flat(Venue::Bybit, "BTCUSDT.P").symbol;
    cases.push((
        OrderIdExternal::PositionLeg { venue: Venue::Binance, symbol, ts: 7, leg: 1 },
        "EXT-binance-POS-BTCUSDT.P-7-1".into(),
    ));
    cases.push((
        OrderIdExternal::PositionDrop {
            venue: Venue::Bybit,
            symbol,
            position_side: PositionSide::Short,
            ts: 61_000,
        },
        "EXT-bybit-DROP-BTCUSDT.P-SHORT-61000".into(),
    ));
    for (ext, text) in cases {
        assert_eq!(ext.to_string(), text, "the parts render the text the pass wrote");
        assert_eq!(t.lookup_external(ext), None, "a look-up adds nothing: {text}");
        let key = t.key_of_external(ext);
        assert!(!key.is_ours(), "foreign: {text}");
        assert_eq!(key, t.parse(&text), "the parse of its text: {text}");
        assert_eq!(t.render(key), text.as_str(), "it renders back");
        assert_eq!(t.lookup_external(ext), Some(key));
    }
}

/// A face of another implementation: what [`OrderSessions::of_face`] must refuse to open.
#[derive(Debug)]
struct OtherFace;

impl OrderSessionsRender for OtherFace {
    fn as_face(&self) -> &dyn OrderSessionsRender {
        self
    }
    fn into_face(self: Arc<Self>) -> Arc<dyn OrderSessionsRender> {
        self
    }
    fn into_any(self: Arc<Self>) -> Arc<dyn std::any::Any + Send + Sync> {
        self
    }
    fn arm_row(&self, _: OrderIdSpace) -> u32 {
        0
    }
    fn refusal_row(&self, _: OrderIdSpace) -> u32 {
        0
    }
    fn session_row(&self, _: OrderIdSpace) -> u32 {
        0
    }
    fn mint_row(&self, _: OrderIdSpace, _: bool, _: OrderIdRowLabels, _: u8) -> u32 {
        0
    }
    fn key_of_external(&self, _: vike_model::orders::client_id::OrderIdExternal<'_>) -> OrderIdKey {
        OrderIdKey::EMPTY
    }
    fn lookup_external(
        &self,
        _: vike_model::orders::client_id::OrderIdExternal<'_>,
    ) -> Option<OrderIdKey> {
        None
    }
    fn key_reads_back(&self, _: OrderIdKey) -> bool {
        false
    }
    fn render(&self, _: OrderIdKey) -> OrderClientId {
        OrderClientId::default()
    }
    fn with_parts_lent(&self, _: OrderIdKey, f: &mut dyn FnMut(Option<OrderIdKeyParts<'_>>)) {
        f(None);
    }
    fn row_of(&self, _: u32) -> Option<(Box<str>, u8)> {
        None
    }
    fn row_labels(&self, _: OrderIdKey) -> Option<OrderIdRowLabels> {
        None
    }
    fn origin_of(&self, _: OrderIdKey) -> Option<String> {
        None
    }
    fn shape_of(&self, _: OrderIdKey) -> Option<OrderIdShape> {
        None
    }
    fn minted_by(&self, _: OrderIdKey, _: OrderIdSpace, _: u64) -> bool {
        false
    }
    fn in_space(&self, _: OrderIdKey, _: OrderIdSpace) -> bool {
        false
    }
    fn session_off_shape(&self, _: &str) -> u32 {
        0
    }
    fn minted_by_off_shape(&self, _: OrderIdKey, _: u32, _: u64) -> bool {
        false
    }
    fn foreign_of(&self, _: u64) -> Option<OrderClientId> {
        None
    }
    fn rows(&self) -> usize {
        0
    }
    fn foreign_ids(&self) -> usize {
        0
    }
}

/// A host OPENS the face a core handed it (the fence's P9, decision 0317's amendment of 2026-12-29): the same table,
/// by this crate's type, so a text it parses is a key the core's rows carry. A key's own text reads back into it, and a
/// key of no row of the table does not.
#[test]
fn a_host_opens_the_face_a_core_hands_it_and_a_key_reads_back_its_own_text() {
    let table = Arc::new(OrderSessions::new());
    let face: Arc<dyn OrderSessionsRender> = table.clone();
    let opened = OrderSessions::of_face(&face);
    assert!(Arc::ptr_eq(&opened, &table), "the same table, not a copy");
    let key = opened.parse("deadbeef17");
    assert_eq!(face.render(key), "deadbeef17", "the core's face renders the host's key");
    assert!(face.key_reads_back(key), "a key's own text reads back into it");
    let rowless = OrderIdKey::of(9_999, 1, OrderIdSuffix::NONE);
    assert!(!face.key_reads_back(rowless), "a key of no row renders nothing that reads back");
}

/// A face of another implementation is no core's: opening it is a bug of ours, and it says so.
#[test]
#[should_panic(expected = "every core keys its orders under OrderSessions")]
fn a_face_of_another_implementation_does_not_open() {
    let other: Arc<dyn OrderSessionsRender> = Arc::new(OtherFace);
    let _ = OrderSessions::of_face(&other);
}
