//! A catalog id crosses a binary form as its number and a readable one as its word (`super`'s module doc).

use serde::{Deserialize, Serialize};
use vike_errors::ErrorId;

use super::{number_of, word_of};

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Frame {
    #[serde(with = "super")]
    id: String,
    #[serde(with = "super::option", default)]
    carried: Option<String>,
}

fn frame(id: &str, carried: Option<&str>) -> Frame {
    Frame { id: id.to_owned(), carried: carried.map(str::to_owned) }
}

/// What a binary body holds, read as a tree.
fn tree(packed: &[u8]) -> serde_json::Value {
    rmp_serde::from_slice(packed).expect("a tree")
}

/// **A wire number never moves when an id is added elsewhere**: it is the FNV-1a 64 of its own word, never a place in
/// a table, so these literals (two ids' numbers as the generated table has held them since it was cut) hold whatever
/// is declared beside them. A change here is a wire change for every id at once.
#[test]
fn an_ids_number_is_its_own_words_alone() {
    assert_eq!(number_of("tradehub.starting"), ErrorId(0x02ae_e8af_72c2_4dee));
    assert_eq!(number_of("execution.recon.what.journal"), ErrorId(0x0000_81f6_d4c2_cd4d));
    assert_eq!(
        number_of("#02aee8af72c24dee"),
        ErrorId(0x02ae_e8af_72c2_4dee),
        "a held number is that number"
    );
}

/// msgpack carries the number, read back as the word this process wrote; JSON carries the word, byte for byte.
#[test]
fn a_binary_form_carries_the_number_and_a_readable_one_the_word() {
    let sent = frame("tradehub.starting", Some("ibkr.symbol.class.option"));
    let packed = rmp_serde::to_vec_named(&sent).expect("msgpack");
    let value = tree(&packed);
    assert_eq!(value["id"].as_u64(), Some(0x02ae_e8af_72c2_4dee), "{value}");
    assert!(value["carried"].as_u64().is_some(), "{value}");
    assert_eq!(rmp_serde::from_slice::<Frame>(&packed).expect("reads"), sent);
    let json = serde_json::to_string(&sent).expect("json");
    assert_eq!(json, r#"{"id":"tradehub.starting","carried":"ibkr.symbol.class.option"}"#);
    assert_eq!(serde_json::from_str::<Frame>(&json).expect("reads"), sent);
}

/// A number this process cannot word is held as `#` and its hex, and writes back as the same number: a relay loses
/// nothing. An older peer's word in a binary body reads as that word.
#[test]
fn an_unknown_number_is_held_and_relayed_and_an_older_word_still_reads() {
    #[derive(Serialize)]
    struct Newer {
        id: u64,
    }
    #[derive(Serialize)]
    struct Older {
        id: &'static str,
    }
    let unknown = 0x7fff_0000_dead_beef_u64;
    assert_eq!(word_of(ErrorId(unknown)), "#7fff0000deadbeef");
    let packed = rmp_serde::to_vec_named(&Newer { id: unknown }).expect("msgpack");
    let read: Frame = rmp_serde::from_slice(&packed).expect("reads");
    assert_eq!(read, frame("#7fff0000deadbeef", None));
    let again = tree(&rmp_serde::to_vec_named(&read).expect("msgpack"));
    assert_eq!(again["id"].as_u64(), Some(unknown), "the same number goes on");
    let older = rmp_serde::to_vec_named(&Older { id: "datahub.newer" }).expect("msgpack");
    assert_eq!(rmp_serde::from_slice::<Frame>(&older).expect("reads").id, "datahub.newer");
}
