use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use super::{assert_pinned, text_sites};

#[derive(Serialize)]
enum Side {
    Buy,
}

#[derive(Serialize)]
enum Hook {
    Bar(Row),
    Mark { label: String },
}

#[derive(Serialize)]
struct Row {
    side: Side,
    symbol: String,
    #[serde(serialize_with = "code")]
    coded: Side,
    qty: f64,
    absent: Option<String>,
    words: BTreeMap<String, u8>,
    #[serde(with = "crate::child_pipe::named")]
    island: Island,
}

#[derive(Serialize)]
struct Island {
    tag: String,
    n: u8,
}

fn code<S: serde::Serializer>(_: &Side, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_u8(0)
}

fn row() -> Row {
    Row {
        side: Side::Buy,
        symbol: "BTCUSDT".into(),
        coded: Side::Buy,
        qty: 1.0,
        absent: None,
        words: BTreeMap::from([("k".into(), 1)]),
        island: Island { tag: "bid".into(), n: 2 },
    }
}

/// Every place a message writes text, named by the field or variant it sits in: an enum by name (a unit variant and a
/// variant with a payload alike), a string, a map's string key and a string inside a named island; a value given a
/// code, a number and an absent option write none, and a field's own key is never one.
#[test]
fn the_probe_names_each_text_by_where_it_sits() {
    let sites: Vec<String> =
        text_sites(&vec![Hook::Bar(row()), Hook::Mark { label: "x".into() }]).into_iter().collect();
    assert_eq!(
        sites,
        [
            "(root): Hook variant",
            "Hook::Mark.label: text",
            "Row.island island.tag: text",
            "Row.side: Side variant",
            "Row.symbol: text",
            "Row.words key: text",
        ]
        .map(String::from)
    );
}

/// The pinned list holds both ways: a site off the list fails, and so does a row no sample writes.
#[test]
fn a_new_site_and_a_stale_row_each_fail() {
    let found: BTreeSet<String> = ["A.x: text".to_owned()].into();
    assert_pinned("wire", &found, &[("A.x: text", super::DEBT)]);
    let new = std::panic::catch_unwind(|| assert_pinned("wire", &found, &[]));
    assert!(new.is_err(), "a site off the list passed");
    let stale = std::panic::catch_unwind(|| {
        assert_pinned("wire", &found, &[("A.x: text", super::DEBT), ("B.y: text", super::USER)]);
    });
    assert!(stale.is_err(), "a stale row passed");
}
