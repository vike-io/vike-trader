//! `KeptError` (`crates/vike-errors/src/kept.rs`): the `ErrorCode`'s bytes, its words held by value. ONE test, in its
//! own binary, since it fills the text table past its bound.

use vike_errors::code_serde::Bare;
use vike_errors::{ErrorCode, ErrorId, KeptError, ParamValue, TEXT_SLOTS, TextId};

/// The `ErrorCode`'s one wire shape (`lib_tests.rs`' `an_error_code_has_one_serde_shape`), every kind once.
const GOLDEN: &str = r#"{"id":18446744073709551615,"params":[{"int":-5},{"uint":7},{"float":1.5},{"venue":1},{"text":"t"},{"error":{"id":1,"params":[{"text":"inner"}]}},{"list":{"items":[{"text":"a"},{"error":{"id":1,"params":[{"text":"inner"}]}}],"more":true}},{"symbol":"BTCUSDT"}]}"#;

#[derive(Debug, serde::Deserialize)]
struct Carrier {
    #[serde(default, deserialize_with = "vike_errors::error_or_none")]
    error: Option<KeptError>,
}

/// **The same bytes, and they survive the table**: a `KeptError` writes the `ErrorCode`'s bytes and reads back from
/// them, through `error_or_none` too (what this build cannot read is no error); after `TEXT_SLOTS` × 2 newer texts
/// dropped the code's own, the code writes `<evicted>` and the kept error still writes its words, a carried error's
/// and a list's included, and `code()` interns them again into a live code of the same bytes (`assign` too).
#[test]
fn a_kept_error_writes_the_codes_bytes_and_keeps_them_after_the_table_dropped_its_texts() {
    let inner = ErrorCode::of(ErrorId(1), [ParamValue::text("inner")]);
    let code = ErrorCode::of(
        ErrorId(u64::MAX),
        [
            ParamValue::Int(-5),
            ParamValue::Uint(7),
            ParamValue::Float(1.5),
            ParamValue::Venue(1),
            ParamValue::text("t"),
            ParamValue::error(inner),
            ParamValue::list(&[ParamValue::text("a"), ParamValue::error(inner)], true)
                .expect("a list"),
            ParamValue::symbol("BTCUSDT"),
        ],
    );
    let kept = KeptError::from(code);
    assert_eq!(serde_json::to_string(&Bare(&code)).expect("writes"), GOLDEN);
    assert_eq!(serde_json::to_string(&Bare(&kept)).expect("writes"), GOLDEN);
    assert_eq!(serde_json::from_str::<Bare<KeptError>>(GOLDEN).expect("reads").0, kept);
    let bare = KeptError::from(ErrorCode::of(ErrorId(3), []));
    assert_eq!(
        serde_json::to_string(&Bare(&bare)).expect("writes"),
        r#"{"id":3}"#,
        "no params, no key"
    );
    let read = |json: &str| serde_json::from_str::<Carrier>(json).expect("the frame reads").error;
    assert_eq!(read(format!(r#"{{"error":{GOLDEN}}}"#).as_str()), Some(kept.clone()));
    assert_eq!(read(r#"{"error":{"id":7,"params":[{"seventh":1}]}}"#), None);
    assert_eq!(read("{}"), None);

    for n in 0..TEXT_SLOTS * 2 + 1 {
        let _ = TextId::new(&format!("a newer text {n}"));
    }
    let dropped = serde_json::to_string(&Bare(&code)).expect("writes");
    assert!(dropped.contains("<evicted>"), "the code's own texts are gone: {dropped}");
    assert_eq!(serde_json::to_string(&Bare(&kept)).expect("writes"), GOLDEN);
    let live = kept.code();
    assert_eq!(
        serde_json::to_string(&Bare(&live)).expect("writes"),
        GOLDEN,
        "code() interns the words again"
    );
    assert_eq!(KeptError::from(live), kept);
    let mut assigned = KeptError::from(ErrorCode::of(ErrorId(3), []));
    assigned.assign(live);
    assert_eq!(assigned, kept, "assign keeps a list's words as from() does");
}
