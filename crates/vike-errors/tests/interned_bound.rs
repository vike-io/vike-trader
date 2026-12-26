//! The tables behind `ParamValue`'s handles hold each value once and stay bounded
//! (`crates/vike-errors/src/interned.rs`). ONE test, in its own binary, so nothing else interns between its counts.

vike_errors::error_enum! {
    /// A refusal with a text, a number, a carried refusal and a list, as a producer's.
    #[derive(Debug)]
    enum BoundRefusal with ids BoundRefusalId {
        Refused { symbol: String, why: String, at: u64 } => "bound.refused": "{symbol}: {why} at {at}",
        Carries { inner: Box<BoundRefusal> } => "bound.carries": "{inner}",
        Listed { orders: vike_errors::List } => "bound.listed": "sent {orders}",
    }
}

#[test]
fn a_repeated_error_adds_nothing_and_new_texts_stay_within_the_bound() {
    use vike_errors::{LIST_SLOTS, List, ParamValue, TEXT_SLOTS, table_sizes};
    let refusal = BoundRefusal::Carries {
        inner: Box::new(BoundRefusal::Refused {
            symbol: "BTCUSDT".into(),
            why: "the venue said no".into(),
            at: 7,
        }),
    };
    let first = refusal.error_code();
    let listed = BoundRefusal::Listed { orders: List::texts(["c-1", "c-2"]) };
    let first_list = listed.error_code();
    let before = table_sizes();
    for _ in 0..1_000_000 {
        assert_eq!(refusal.error_code(), first);
        assert_eq!(listed.error_code(), first_list);
    }
    assert_eq!(table_sizes(), before, "a million builds of one error intern nothing new");

    // A new text every time (a venue's own message): the table holds at most its bound, and a handle whose entry it
    // dropped writes the fixed fallback, never another text.
    let oldest = ParamValue::text("the oldest");
    for n in 0..2 * TEXT_SLOTS {
        let _ = ParamValue::text(&format!("venue message {n}"));
    }
    assert!(table_sizes().0 <= TEXT_SLOTS, "{:?}", table_sizes());
    assert_eq!(serde_json::to_string(&oldest).expect("writes"), r#"{"text":"<evicted>"}"#);
    let fresh = ParamValue::text("the newest");
    assert_eq!(serde_json::to_string(&fresh).expect("writes"), r#"{"text":"the newest"}"#);

    // A new list every time: the list table holds at most its bound, and a list it dropped writes one fallback item.
    let oldest = ParamValue::list(&[ParamValue::Uint(u64::MAX)], false).expect("a list");
    for n in 0..2 * LIST_SLOTS as u64 {
        let _ = ParamValue::list(&[ParamValue::Uint(n)], false);
    }
    assert!(table_sizes().2 <= LIST_SLOTS, "{:?}", table_sizes());
    assert_eq!(
        serde_json::to_string(&oldest).expect("writes"),
        r#"{"list":{"items":[{"text":"<evicted>"}]}}"#
    );
    assert_eq!(
        vike_errors::render_template("{x}", &["x"], &[oldest]),
        None,
        "a screen shows the text"
    );
    let fresh = ParamValue::list(&[ParamValue::Uint(1)], true).expect("a list");
    assert_eq!(
        serde_json::to_string(&fresh).expect("writes"),
        r#"{"list":{"items":[{"uint":1}],"more":true}}"#
    );
}
