use serde::{Deserialize, Serialize};

use super::*;

#[derive(Debug, Serialize, Deserialize)]
enum Shape {
    Point(f64),
    Pair { a: f64, b: Option<f64> },
}

#[derive(Debug, Serialize, Deserialize)]
struct Doc {
    plain: f64,
    maybe: Option<f64>,
    some: Option<f64>,
    curve: Vec<f64>,
    pairs: Vec<(String, f64)>,
    shapes: Vec<Shape>,
    nested: Option<Box<Doc>>,
}

/// **A `null` where a float is asked reads as NaN, and nowhere else**: a plain float, a list's, a pair's, an enum
/// variant's and a nested struct's `null` read as NaN; an `Option<f64>`'s `null` stays `None` and its number `Some`;
/// and the document writes back into its very text. MUTATION PROOF: read the same text with `serde_json` alone and
/// it is refused.
#[test]
fn a_null_where_a_float_is_asked_reads_as_nan_and_writes_back_as_itself() {
    let text = "{\"plain\":null,\"maybe\":null,\"some\":1.5,\"curve\":[1.0,null,-0.0],\"pairs\":[[\"a\",null]],\
                \"shapes\":[{\"Point\":null},{\"Pair\":{\"a\":null,\"b\":null}}],\"nested\":{\"plain\":2.0,\
                \"maybe\":null,\"some\":null,\"curve\":[],\"pairs\":[],\"shapes\":[],\"nested\":null}}";
    assert!(serde_json::from_str::<Doc>(text).is_err(), "serde_json alone refuses a null float");
    let doc: Doc = read(text).expect("reads");
    assert!(doc.plain.is_nan() && doc.curve[1].is_nan() && doc.pairs[0].1.is_nan());
    assert_eq!((doc.maybe, doc.some), (None, Some(1.5)));
    assert!(matches!(doc.shapes[0], Shape::Point(v) if v.is_nan()));
    assert!(matches!(doc.shapes[1], Shape::Pair { a, b: None } if a.is_nan()));
    assert!(doc.nested.as_ref().is_some_and(|n| n.plain == 2.0 && n.some.is_none()));
    assert_eq!(serde_json::to_string(&doc).unwrap(), text, "the very text");
    let value: Doc = read_value(serde_json::from_str(text).unwrap()).expect("reads from a value");
    assert_eq!(serde_json::to_string(&value).unwrap(), text);
    assert!(read::<Doc>(&format!("{text} 1")).is_err(), "nothing after the document");
}
