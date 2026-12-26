use serde::{Deserialize, Serialize};

use crate::frame::{BodyCodec, decode_body, encode_frame};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(remote = "Self")]
enum Sample {
    Unit,
    #[serde(rename = "Renamed")]
    Newtype(String),
    Tuple(u8, i64),
    Struct {
        a: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        b: Option<String>,
    },
}

crate::coded_enum!(Sample { Unit = 0, Newtype as "Renamed" = 7, Tuple = 2, Struct = 3 });

fn every() -> Vec<Sample> {
    vec![
        Sample::Unit,
        Sample::Newtype("x".into()),
        Sample::Tuple(1, -2),
        Sample::Struct { a: 5, b: None },
        Sample::Struct { a: 6, b: Some("y".into()) },
    ]
}

fn msgpack(value: &impl Serialize) -> Vec<u8> {
    rmp_serde::to_vec_named(value).expect("msgpack")
}

#[test]
fn a_coded_enum_keeps_its_json_and_crosses_msgpack_by_code() {
    for value in every() {
        let json = serde_json::to_string(&value).expect("json");
        let mut named = serde_json::Serializer::new(Vec::new());
        Sample::serialize(&value, &mut named).expect("named json");
        assert_eq!(json.as_bytes(), named.into_inner(), "the JSON is the derived one");
        assert_eq!(serde_json::from_str::<Sample>(&json).expect("json back"), value);
        let packed = msgpack(&value);
        assert_eq!(rmp_serde::from_slice::<Sample>(&packed).expect("msgpack back"), value);
        for name in ["Unit", "Renamed", "Newtype", "Tuple", "Struct"] {
            assert!(
                !packed.windows(name.len()).any(|w| w == name.as_bytes()),
                "{value:?}: no variant name in its msgpack"
            );
        }
    }
}

#[test]
fn the_msgpack_tag_is_the_listed_code_and_the_old_name_form_still_reads() {
    let packed = msgpack(&Sample::Newtype("x".into()));
    // a fixmap of one, the code 7, then the payload
    assert_eq!(&packed[..2], &[0x81, 7]);
    for value in every() {
        let mut old = Vec::new();
        Sample::serialize(&value, &mut rmp_serde::Serializer::new(&mut old).with_struct_map())
            .expect("the name form");
        assert_eq!(rmp_serde::from_slice::<Sample>(&old).expect("the name form reads"), value);
    }
    let unit = rmp_serde::to_vec(&0u32).expect("a bare code");
    assert_eq!(rmp_serde::from_slice::<Sample>(&unit).expect("a bare unit code"), Sample::Unit);
    let unknown = rmp_serde::to_vec(&std::collections::BTreeMap::from([(9u32, ())])).expect("map");
    let err = rmp_serde::from_slice::<Sample>(&unknown).expect_err("no variant has code 9");
    assert!(err.to_string().contains("code 9"), "{err}");
}

#[test]
fn a_coded_enum_crosses_every_hub_body_form() {
    for value in every() {
        for codec in [BodyCodec::Json, BodyCodec::Msgpack, BodyCodec::MsgpackLz4] {
            let frame = encode_frame(codec, &value).expect("encodes");
            let back: Sample = decode_body(&frame[4..]).expect("decodes");
            assert_eq!(back, value, "{codec:?}");
        }
    }
}

crate::vocabulary! {
    /// The sample vocabulary: three words.
    mod colour: Colour as "colour" {
        code: |c: &Colour| *c as u64 + 1,
        from_code: |code| match code {
            1 => Some(Colour::Red),
            2 => Some(Colour::Green),
            3 => Some(Colour::Blue),
            _ => None,
        },
        word: |c: &Colour| format!("{c:?}").to_lowercase(),
        from_word: |w| match w {
            "red" => Some(Colour::Red),
            "green" => Some(Colour::Green),
            "blue" => Some(Colour::Blue),
            _ => None,
        },
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Colour {
    Red,
    Green,
    Blue,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Fields {
    #[serde(with = "colour")]
    typed: Colour,
    #[serde(with = "colour::option")]
    maybe: Option<Colour>,
    #[serde(with = "colour::vec")]
    many: Vec<Colour>,
    #[serde(with = "colour::text")]
    text: String,
    #[serde(with = "colour::text_option")]
    text_maybe: Option<String>,
    #[serde(with = "colour::text_vec")]
    texts: Vec<String>,
}

fn fields() -> Fields {
    Fields {
        typed: Colour::Green,
        maybe: Some(Colour::Blue),
        many: vec![Colour::Red, Colour::Blue],
        text: "red".into(),
        text_maybe: Some("user-lane".into()),
        texts: vec!["green".into(), "not-a-colour".into()],
    }
}

#[test]
fn a_vocabulary_field_is_its_word_in_json_and_its_code_in_msgpack() {
    let value = fields();
    let json = serde_json::to_value(&value).expect("json");
    assert_eq!(
        json,
        serde_json::json!({
            "typed": "green", "maybe": "blue", "many": ["red", "blue"],
            "text": "red", "text_maybe": "user-lane", "texts": ["green", "not-a-colour"],
        })
    );
    assert_eq!(serde_json::from_value::<Fields>(json).expect("json back"), value);
    let packed = msgpack(&value);
    assert_eq!(rmp_serde::from_slice::<Fields>(&packed).expect("msgpack back"), value);
    let tree: serde_json::Value = rmp_serde::from_slice(&packed).expect("tree");
    assert_eq!(
        tree,
        serde_json::json!({
            "typed": 2, "maybe": 3, "many": [1, 3],
            "text": 1, "text_maybe": "user-lane", "texts": [2, "not-a-colour"],
        }),
        "a word the vocabulary holds is its code; any other text crosses as it is"
    );
}

#[test]
fn a_vocabulary_reader_takes_the_word_too_and_refuses_an_unknown_code() {
    #[derive(Serialize)]
    struct Words<'a> {
        typed: &'a str,
        maybe: Option<&'a str>,
        many: [&'a str; 1],
        text: &'a str,
        text_maybe: Option<&'a str>,
        texts: [&'a str; 1],
    }
    let old = msgpack(&Words {
        typed: "green",
        maybe: None,
        many: ["red"],
        text: "blue",
        text_maybe: None,
        texts: ["red"],
    });
    let back: Fields = rmp_serde::from_slice(&old).expect("the word form reads");
    assert_eq!(
        (back.typed, back.many, back.text),
        (Colour::Green, vec![Colour::Red], "blue".into())
    );
    let unknown = msgpack(&serde_json::json!({
        "typed": 9, "maybe": null, "many": [], "text": 1, "text_maybe": null, "texts": [],
    }));
    let err = rmp_serde::from_slice::<Fields>(&unknown).expect_err("code 9 is no colour");
    assert!(err.to_string().contains("no colour of this build has the code 9"), "{err}");
}
