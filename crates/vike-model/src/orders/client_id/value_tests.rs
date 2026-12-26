use std::collections::HashMap;
use std::fmt::Write;
use std::hash::BuildHasher;

use super::*;

const MINTED: &str = "0123456789abcdefghijklmnopqrstuv"; // 32: the longest id this workspace mints
const FOREIGN: &str = "0x9f2c4e6a8b0d1f3e5a7c9b1d3f5e7a9c2b4d6f8e0a1c3e5"; // longer: a venue's own name

/// Every edge of the form: empty, one under the buffer, the buffer, one past it, non-ASCII (short), a NUL (short)
/// and a 300-byte foreign id.
fn texts() -> Vec<String> {
    vec![
        String::new(),
        MINTED[..31].to_string(),
        MINTED.to_string(),
        format!("{MINTED}w"),
        "ordre-é".to_string(),
        "a\0b".to_string(),
        "x".repeat(300),
    ]
}

fn inline(text: &str) -> bool {
    text.len() <= ORDER_CLIENT_ID_INLINE_LEN
}

#[test]
fn an_id_is_inline_exactly_when_its_text_can_be_and_reads_the_same_either_way() {
    for text in texts() {
        let id = OrderClientId::new(&text);
        assert_eq!(id.as_str(), text);
        assert_eq!(id.len(), text.len());
        assert_eq!(id.is_empty(), text.is_empty());
        assert_eq!(String::from(id.clone()), text);
        assert_eq!(matches!(id.0, Repr::Inline(_)), inline(&text), "{text:?}");
        assert_eq!(matches!(OrderClientId::from(text.clone()).0, Repr::Inline(_)), inline(&text));
    }
}

#[test]
fn an_id_built_from_any_source_is_one_value_equal_and_hashed_alike() {
    let hasher = std::collections::hash_map::RandomState::new();
    for text in texts() {
        let mut written = OrderClientId::default();
        let (head, tail) = text.split_at(text.len() / 2);
        written.push_str(head);
        written.push_str(tail);
        let built = [
            OrderClientId::new(&text),
            OrderClientId::from(text.as_str()),
            OrderClientId::from(&text),
            OrderClientId::from(text.clone()),
            serde_json::from_str(&serde_json::to_string(&text).unwrap()).unwrap(),
            written,
        ];
        for id in &built {
            assert_eq!(*id, built[0], "{text:?}");
            assert_eq!(hasher.hash_one(id), hasher.hash_one(&built[0]), "{text:?}");
            assert!(*id == *text.as_str() && *id == text.as_str() && *id == text);
        }
    }
}

#[test]
fn a_written_id_moves_to_the_heap_only_when_it_outgrows_the_buffer() {
    let mut id = OrderClientId::default();
    write!(id, "{}", &MINTED[..20]).unwrap();
    id.push_str(&MINTED[20..]);
    assert!(matches!(id.0, Repr::Inline(_)));
    assert_eq!(id, MINTED);
    id.push_str("w");
    assert!(matches!(id.0, Repr::Heap(_)));
    assert_eq!(id.as_str(), format!("{MINTED}w"));
    id.push_str("x");
    assert_eq!(id.as_str(), format!("{MINTED}wx"));
    id.clear();
    assert!(id.is_empty() && matches!(id.0, Repr::Inline(_)));
    id.push_str("é");
    assert!(matches!(id.0, Repr::Inline(_)), "a short non-ASCII id is inline too");
    assert_eq!(id, "é");
}

#[test]
fn an_id_compares_orders_and_prints_as_its_text() {
    let id = OrderClientId::new("abc");
    let owned = String::from("abc");
    assert!(id == "abc" && id == *"abc" && id == owned);
    assert!("abc" == id && *"abc" == id && owned == id);
    for other in ["ab", "abc\0", "abcd", "", "abd"] {
        assert!(id != other, "{other:?}");
    }
    assert!(OrderClientId::new("") != "\0");
    let mut sorted: Vec<OrderClientId> = texts().iter().map(OrderClientId::from).collect();
    sorted.sort();
    let mut by_text = texts();
    by_text.sort();
    assert_eq!(sorted, by_text, "an id orders as its text, inline and heap alike");
    assert!(OrderClientId::new("abc") < OrderClientId::new("abd"));
    assert_eq!(format!("{id}"), "abc");
    assert_eq!(format!("{id:?}"), format!("{:?}", "abc"));
    let mut table: HashMap<OrderClientId, u32> = HashMap::new();
    table.insert(OrderClientId::new(FOREIGN), 1);
    table.insert(id, 2);
    assert_eq!(table.get(&OrderClientId::new("abc")), Some(&2));
    assert_eq!(table.get(&OrderClientId::from(FOREIGN.to_string())), Some(&1));
}

#[test]
fn an_id_serializes_as_the_string_it_replaced_in_json_and_msgpack() {
    for text in texts() {
        let id = OrderClientId::new(&text);
        let json = serde_json::to_string(&id).unwrap();
        assert_eq!(json, serde_json::to_string(&text).unwrap());
        assert_eq!(serde_json::from_str::<OrderClientId>(&json).unwrap(), id);
        let packed = rmp_serde::to_vec(&id).unwrap();
        assert_eq!(packed, rmp_serde::to_vec(&text).unwrap());
        assert_eq!(rmp_serde::from_slice::<OrderClientId>(&packed).unwrap(), id);
    }
}
