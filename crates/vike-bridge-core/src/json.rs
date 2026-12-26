//! Shared venue-JSON coercion over string-or-number fields: venue payloads carry numbers as decimal
//! STRINGS (`"0.00100000"`), and this is the ONE place that convention is decoded.
//!
//! Two layers: the value-level coercions ([`json_number`]/[`json_str`]/[`json_int`]) and the keyed
//! accessors over them ([`get_f64`]/[`get_str`]/[`get_i64`] + [`get_f64_opt`], plus the Bool-LESS
//! [`get_str_boolless`], the borrowing, string-only [`get_str_borrowed`], the upper-casing
//! [`get_upper`] and the JSON-number-only [`get_f64_number_only`]). ⚠ Read [`get_str`]'s CAUTION before routing a keyed string read here: a site
//! whose bools must read `""` uses [`get_str_boolless`]. Two value-level reads with their own
//! narrower contract: [`str_f64`] (a decimal STRING only, never a JSON number) and [`json_text`]
//! (an id field as text, any non-string as its JSON text). Also [`parse_rows`], the shared
//! parse-a-JSON-array-body fold of the venue recon-report parsers.

use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;

/// A JSON number, or a string that parses as one; anything else `None`.
pub fn json_number(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.parse::<f64>().ok(),
        _ => None,
    }
}

/// String coercion of a present JSON scalar: strings pass through, numbers stringify, booleans
/// become capitalised `"True"`/`"False"`; null/array/object -> `""`. An absent key is the caller's
/// concern ([`get_str`] maps it to `""`).
///
/// ⚠ The `Bool` arm is deliberate. A site where a bool must read `""` (the venue `history` modules,
/// the binance-family perp mapper, deribit's exec `event_mapper`) uses [`get_str_boolless`], never
/// this or [`get_str`].
pub fn json_str(v: &Value) -> String {
    match v {
        Value::String(x) => x.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => if *b { "True" } else { "False" }.to_string(),
        _ => String::new(),
    }
}

/// Integer coercion: numbers via `as_i64` (a non-integer number is `None`), strings parsed as
/// `i64`; any other value `None`. [`get_i64`] adds the `0` default.
pub fn json_int(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => s.parse::<i64>().ok(),
        _ => None,
    }
}

// ---- keyed accessors: `.get(key)` + a value-level coercion above + a default ------------------

/// Keyed [`json_str`], `""` when the key is absent.
///
/// CAUTION: this inherits [`json_str`]'s `Bool` arm (`"True"`/`"False"`), so it is NOT a drop-in
/// where a bool must read `""`: that is [`get_str_boolless`].
pub fn get_str(v: &Value, key: &str) -> String {
    v.get(key).map(json_str).unwrap_or_default()
}

/// Keyed [`json_number`], `0.0` when absent or unparseable.
pub fn get_f64(v: &Value, key: &str) -> f64 {
    v.get(key).and_then(json_number).unwrap_or(0.0)
}

/// Keyed [`json_int`], `0` when absent or unparseable.
pub fn get_i64(v: &Value, key: &str) -> i64 {
    v.get(key).and_then(json_int).unwrap_or(0)
}

/// [`get_f64`] without the default, to tell an absent or unparseable field from a real `0.0`.
pub fn get_f64_opt(v: &Value, key: &str) -> Option<f64> {
    v.get(key).and_then(json_number)
}

/// A JSON NUMBER field; `0.0` when absent and for ANY other value, a quoted number included.
///
/// ⚠ NOT [`get_f64`], which also reads a quoted number: routing a site whose source writes numbers
/// through it changes which rows read a size. The field read of the fxcm reconcile parser (its shim
/// writes numbers) and vike-ibkr's Client Portal frame decoder, whose private `number`/`f` it replaces.
pub fn get_f64_number_only(v: &Value, key: &str) -> f64 {
    v.get(key).and_then(Value::as_f64).unwrap_or(0.0)
}

/// How many commission fields (binance `n`, bybit `execFee`, okx `fillFee`) this process has read that were
/// PRESENT and unreadable. See [`get_commission_f64`].
static MALFORMED_COMMISSIONS: AtomicU64 = AtomicU64::new(0);

/// The process-wide count of commission fields [`get_commission_f64`] could not read (each one booked as `0.0`).
/// Not zero is a venue that changed a frame's shape: its fills are being booked fee-free.
pub fn malformed_commission_count() -> u64 {
    MALFORMED_COMMISSIONS.load(Ordering::Relaxed)
}

/// A venue's COMMISSION field: [`get_f64`], except that a field which is PRESENT, not empty and not a
/// number is COUNTED ([`malformed_commission_count`]) and said, instead of becoming a silent `0.0`.
///
/// A missing key, a JSON `null` and an empty string are the venues' ordinary "no commission on this frame"
/// (okx sends `fillFee: ""` on a row that is not a fill) and stay a quiet `0.0`. Anything else that
/// does not parse (a word, a bool, an object, padding) is a frame this decoder does not understand,
/// and a fill booked fee-free for that reason must not look like a fill that had none. The booking is
/// unchanged (`0.0`: the fill is never dropped for its commission, reconcile re-converges the balance);
/// only the silence is. The line is said on the 1st, 10th, 100th... occurrence, so a venue that
/// changes the shape for good is one line per decade, not one per fill; `venue` and `key` name the
/// frame, and the value is cut to 40 characters.
pub fn get_commission_f64(v: &Value, key: &str, venue: &str) -> f64 {
    match v.get(key) {
        None | Some(Value::Null) => 0.0,
        Some(Value::String(s)) if s.is_empty() => 0.0,
        Some(x) => json_number(x).unwrap_or_else(|| {
            if let Some(n) = count_at_decade(&MALFORMED_COMMISSIONS) {
                let shown: String = json_text(x).chars().take(40).collect();
                tracing::warn!(
                    venue,
                    key,
                    value = %shown,
                    times = n,
                    "COMMISSION NOT READ: this frame's commission field is present and is not a number, so the \
                     fill is booked with a commission of 0.0 (the venue's balance holds the real charge and \
                     reconcile re-converges it)"
                );
            }
            0.0
        }),
    }
}

/// Count one more occurrence of a standing fault on `counter` and answer the new total when it is a
/// decade (1, 10, 100, ...): the occurrence worth a line. The caller says the line, under its own
/// target and words (the commission read above, cTrader's and FXCM's unmeasured-sign bookings).
pub fn count_at_decade(counter: &AtomicU64) -> Option<u64> {
    let n = counter.fetch_add(1, Ordering::Relaxed) + 1;
    is_power_of_ten(n).then_some(n)
}

/// Whether `n` is 1, 10, 100, ... — the cadence a standing fault is said at.
fn is_power_of_ten(mut n: u64) -> bool {
    while n >= 10 && n.is_multiple_of(10) {
        n /= 10;
    }
    n == 1
}

/// [`get_str`]'s twin WITHOUT the `Bool` arm: a present string passes through, a number
/// stringifies, EVERYTHING else (booleans included) is `""`. For the sites that read their bool
/// fields (`isMaker`…) via `as_bool` and must never see `"True"` out of a string accessor (the
/// venue `history` modules, the binance-family perp mapper, deribit's exec `event_mapper`).
pub fn get_str_boolless(v: &Value, key: &str) -> String {
    match v.get(key) {
        Some(Value::String(x)) => x.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

/// A present JSON STRING field, borrowed; `""` for an absent key and for ANY non-string value (a
/// number too, unlike [`get_str`] and [`get_str_boolless`], which stringify it and allocate). The
/// field read of the fxcm and oanda recon parsers, whose former private `s` it replaces.
pub fn get_str_borrowed<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

/// A present, non-empty JSON STRING field, upper-cased; `None` for an absent key, an empty string
/// and any non-string value: the code read the catalog parsers each spelled privately (the binance
/// family's `field`, deribit's `upper`; bybit's `upper` is it with `unwrap_or_default`), a venue
/// lower-casing a code on some rows.
pub fn get_upper(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_uppercase)
}

/// A STRING-ONLY number read: a present JSON string that parses as `f64`; a JSON NUMBER, any other
/// value and an absent field are all `None`.
///
/// ⚠ NOT [`json_number`]: that also accepts a JSON number, and routing a string-only site through it
/// changes which frames decode. The sites that read here are the market-data decoders whose venues
/// quote every price and size as a decimal string (`vike_bridge_core::depth`'s `parse_levels`, the
/// binance-family `bookTicker`/`aggTrade` decoders, the bybit and okx trade/top-of-book decoders).
pub fn str_f64(v: Option<&Value>) -> Option<f64> {
    v.and_then(|x| x.as_str()).and_then(|s| s.parse::<f64>().ok())
}

/// A venue id field as text: a JSON string passes through verbatim, ANY other value is its serde
/// JSON text (a number `123` → `"123"`, `null` → `"null"`, `true` → `"true"`, an array or object →
/// its compact JSON). The order-id / row-id read of the bybit, okx and deribit adapters.
///
/// ⚠ Not the binance-family `json_id` (`crates/bridges/binance/src/family/execution/order_map.rs`'s
/// `json_id`), which maps every non-string, non-number value to `""`; and not
/// [`crate::signer::py_str`] (`null` → `"None"`, bools capitalised). The three disagree on
/// `null`/bool input, so they stay three.
pub fn json_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// Parse a JSON-ARRAY response body and map every row through `f`: the shared fold of the venue
/// recon-report parsers. Errors: serde's own message for unparseable JSON, `"expected a JSON
/// array"` for a parsed non-array. `f` is infallible per row: a malformed row maps to a default-y
/// report and never aborts the batch.
pub fn parse_rows<T>(body: &str, f: impl Fn(&Value) -> T) -> Result<Vec<T>, String> {
    let v: Value = serde_json::from_str(body).map_err(|e| e.to_string())?;
    let rows = v.as_array().ok_or_else(|| "expected a JSON array".to_string())?;
    Ok(rows.iter().map(f).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn get_f64_folds_like_the_former_wrapper_body() {
        let v = serde_json::json!({ "n": 1.5, "s": "2.5", "bad": "x", "b": true });
        assert_eq!(get_f64(&v, "n"), 1.5);
        assert_eq!(get_f64(&v, "s"), 2.5);
        assert_eq!(get_f64(&v, "bad"), 0.0); // unparseable string → the `or 0` default
        assert_eq!(get_f64(&v, "absent"), 0.0);
        assert_eq!(get_f64(&v, "b"), 0.0); // a bool is not a number
    }

    #[test]
    fn get_i64_folds_like_the_former_wrapper_body() {
        let v = serde_json::json!({ "n": 7, "s": "8", "f": 1.5, "bad": "x" });
        assert_eq!(get_i64(&v, "n"), 7);
        assert_eq!(get_i64(&v, "s"), 8);
        assert_eq!(get_i64(&v, "f"), 0); // non-integer JSON number → as_i64 is None → 0
        assert_eq!(get_i64(&v, "bad"), 0);
        assert_eq!(get_i64(&v, "absent"), 0);
    }

    #[test]
    fn get_str_carries_the_bool_arm_a_bool_less_s_does_not() {
        let v = serde_json::json!({ "s": "hi", "n": 3, "b": true });
        assert_eq!(get_str(&v, "s"), "hi");
        assert_eq!(get_str(&v, "n"), "3");
        // Delegating to json_str means a bool stringifies to "True": why a Bool-less site must not
        // route here.
        assert_eq!(get_str(&v, "b"), "True");
        assert_eq!(get_str(&v, "absent"), "");
    }

    #[test]
    fn get_str_boolless_yields_empty_for_a_bool_unlike_get_str() {
        let v = serde_json::json!({ "s": "hi", "n": 3, "b": true, "arr": [1] });
        assert_eq!(get_str_boolless(&v, "s"), "hi");
        assert_eq!(get_str_boolless(&v, "n"), "3");
        // THE divergence from get_str:
        assert_eq!(get_str_boolless(&v, "b"), "");
        assert_eq!(get_str(&v, "b"), "True");
        assert_eq!(get_str_boolless(&v, "arr"), "");
        assert_eq!(get_str_boolless(&v, "absent"), "");
    }

    /// Golden outputs of the two `s(v, key)` copies this replaces (fxcm and oanda `recon_client.rs`).
    #[test]
    fn get_str_borrowed_reads_a_string_and_nothing_else() {
        let v = serde_json::json!({
            "s": "EUR/USD", "empty": "", "ws": " x ", "n": 3, "f": 1.5, "b": true, "z": null,
            "arr": ["a"], "obj": {"k": "v"}
        });
        assert_eq!(get_str_borrowed(&v, "s"), "EUR/USD");
        assert_eq!(get_str_borrowed(&v, "empty"), "");
        assert_eq!(get_str_borrowed(&v, "ws"), " x ", "no trim");
        for key in ["n", "f", "b", "z", "arr", "obj", "absent"] {
            assert_eq!(get_str_borrowed(&v, key), "", "{key}");
        }
        assert_eq!(get_str_borrowed(&serde_json::json!([1]), "s"), "", "not an object");
        // THE divergence from the allocating reads: a number is not a string here
        assert_eq!(get_str(&v, "n"), "3");
        assert_eq!(get_str_boolless(&v, "n"), "3");
    }

    /// Golden outputs of the catalog parsers' three upper-cased reads this replaces (the binance
    /// family's `field`, deribit's `upper`: `None` for absent, empty or a non-string; bybit's `upper`
    /// is this with `unwrap_or_default`).
    #[test]
    fn get_upper_reads_a_non_empty_string_and_nothing_else() {
        let v = serde_json::json!({
            "s": "btc", "mixed": "BtcUsdt", "up": "ETH", "ws": " x ", "empty": "", "n": 3, "b": true,
            "z": null, "arr": ["a"]
        });
        assert_eq!(get_upper(&v, "s").as_deref(), Some("BTC"));
        assert_eq!(get_upper(&v, "mixed").as_deref(), Some("BTCUSDT"));
        assert_eq!(get_upper(&v, "up").as_deref(), Some("ETH"));
        assert_eq!(get_upper(&v, "ws").as_deref(), Some(" X "), "no trim");
        for key in ["empty", "n", "b", "z", "arr", "absent"] {
            assert_eq!(get_upper(&v, key), None, "{key}");
        }
    }

    #[test]
    fn parse_rows_maps_each_row_and_keeps_the_error_strings() {
        let out = parse_rows(r#"[{"x":1},{"x":2}]"#, |v| get_i64(v, "x")).unwrap();
        assert_eq!(out, vec![1, 2]);
        assert!(parse_rows("[]", |_| 0).unwrap().is_empty());
        // a parsed NON-array keeps the exact error string
        assert_eq!(parse_rows(r#"{"a":1}"#, |_| 0).unwrap_err(), "expected a JSON array");
        // unparseable JSON surfaces serde's own message
        assert!(parse_rows("not json", |_| 0).is_err());
    }

    /// Golden outputs of the four string-only `f`/`number` copies this replaced (binance-family
    /// `depth.rs`, bybit and okx `market_data.rs`, `depth::parse_levels`' inner `number`).
    #[test]
    fn str_f64_reads_a_decimal_string_and_nothing_else() {
        let v = serde_json::json!({
            "s": "0.00100000", "neg": "-2.5", "exp": "1e3", "int": "42", "nan": "NaN",
            "inf": "inf", "ws": " 1.5", "empty": "", "bad": "x", "n": 1.5, "b": true, "z": null,
            "arr": ["1"]
        });
        assert_eq!(str_f64(v.get("s")), Some(0.001));
        assert_eq!(str_f64(v.get("neg")), Some(-2.5));
        assert_eq!(str_f64(v.get("exp")), Some(1000.0));
        assert_eq!(str_f64(v.get("int")), Some(42.0));
        assert!(str_f64(v.get("nan")).is_some_and(f64::is_nan)); // Rust's parse accepts "NaN"
        assert_eq!(str_f64(v.get("inf")), Some(f64::INFINITY));
        assert_eq!(str_f64(v.get("ws")), None); // no trim
        assert_eq!(str_f64(v.get("empty")), None);
        assert_eq!(str_f64(v.get("bad")), None);
        assert_eq!(str_f64(v.get("n")), None); // a JSON NUMBER is refused, unlike json_number
        assert_eq!(str_f64(v.get("b")), None);
        assert_eq!(str_f64(v.get("z")), None);
        assert_eq!(str_f64(v.get("arr")), None);
        assert_eq!(str_f64(v.get("absent")), None);
        assert_eq!(str_f64(None), None);
    }

    /// Golden outputs of the seven `String(s) => s.clone(), other => other.to_string()` copies
    /// this replaced (bybit `perp.rs` and the former bybit `py_str`, okx `perp.rs` ×3, deribit
    /// `client.rs` ×2).
    #[test]
    fn json_text_passes_a_string_through_and_prints_anything_else_as_json() {
        let v = serde_json::json!({
            "s": "abc-1", "q": "with \"quote\"", "empty": "", "i": 123, "big": 1_234_567_890_123_i64,
            "neg": -7, "f": 1.5, "t": true, "fa": false, "z": null, "arr": [1, "a"], "obj": {"k": 1}
        });
        let t = |k: &str| json_text(&v[k]);
        assert_eq!(t("s"), "abc-1");
        assert_eq!(t("q"), "with \"quote\""); // verbatim, never re-quoted
        assert_eq!(t("empty"), "");
        assert_eq!(t("i"), "123");
        assert_eq!(t("big"), "1234567890123");
        assert_eq!(t("neg"), "-7");
        assert_eq!(t("f"), "1.5");
        assert_eq!(t("t"), "true"); // NOT "True" (json_str) and NOT "" (binance-family json_id)
        assert_eq!(t("fa"), "false");
        assert_eq!(t("z"), "null"); // NOT "None" (signer::py_str) and NOT ""
        assert_eq!(t("arr"), r#"[1,"a"]"#);
        assert_eq!(t("obj"), r#"{"k":1}"#);
    }

    /// ONE test, because the count is process-wide: a second test in this binary calling
    /// `get_commission_f64` would move the deltas asserted here.
    #[test]
    fn get_commission_f64_reads_what_get_f64_reads_and_counts_what_it_cannot() {
        let v = serde_json::json!({
            "n": 0.5, "s": "0.25", "neg": "-0.1", "zero": "0", "empty": "", "null": null,
            "word": "abc", "pad": " 1", "flag": true, "obj": {"x": 1}, "arr": [1],
        });
        let before = malformed_commission_count();
        // everything `get_f64` reads, it reads the same, and none of it is counted
        for key in ["n", "s", "neg", "zero"] {
            assert_eq!(
                get_commission_f64(&v, key, "t").to_bits(),
                get_f64(&v, key).to_bits(),
                "{key}"
            );
        }
        // the venues' ordinary "no commission on this frame" stays quiet
        for key in ["empty", "null", "absent"] {
            assert_eq!(get_commission_f64(&v, key, "t"), 0.0, "{key}");
        }
        assert_eq!(malformed_commission_count(), before, "nothing above is malformed");
        // present and unreadable: still 0.0, but counted
        for (i, key) in ["word", "pad", "flag", "obj", "arr"].into_iter().enumerate() {
            assert_eq!(get_commission_f64(&v, key, "t"), 0.0, "{key}");
            assert_eq!(malformed_commission_count(), before + 1 + i as u64, "{key} is counted");
        }
    }

    #[test]
    fn the_malformed_commission_line_is_said_on_decades_only() {
        let said: Vec<u64> = (1..=1_000u64).filter(|n| is_power_of_ten(*n)).collect();
        assert_eq!(said, vec![1, 10, 100, 1_000]);
        assert!(!is_power_of_ten(0), "0 is not a decade");
        assert!(!is_power_of_ten(20) && !is_power_of_ten(110) && !is_power_of_ten(11));
    }

    /// The pin of cTrader's and FXCM's former `note_unmeasured_booking` counters: each call counts
    /// once, and only the 1st, 10th, 100th, 1000th answer their total. Red on a mutant that answers
    /// every call, or counts from 0.
    #[test]
    fn a_decade_count_answers_on_the_decades_and_counts_every_call() {
        let counter = AtomicU64::new(0);
        let said: Vec<u64> = (0..1_000).filter_map(|_| count_at_decade(&counter)).collect();
        assert_eq!(said, vec![1, 10, 100, 1_000]);
        assert_eq!(counter.load(Ordering::Relaxed), 1_000);
    }

    /// Golden outputs of the two JSON-number-only copies this replaced (fxcm `recon_client.rs`'s
    /// `number`, vike-ibkr cpapi `decode.rs`'s `f`).
    #[test]
    fn get_f64_number_only_reads_a_json_number_and_nothing_else() {
        let v = serde_json::json!({
            "f": 1.5, "i": -7, "big": 1_234_567_890_123_i64, "s": "2.5", "empty": "", "b": true,
            "z": null, "arr": [1], "obj": {"x": 1}
        });
        assert_eq!(get_f64_number_only(&v, "f"), 1.5);
        assert_eq!(get_f64_number_only(&v, "i"), -7.0);
        assert_eq!(get_f64_number_only(&v, "big"), 1_234_567_890_123.0);
        for key in ["s", "empty", "b", "z", "arr", "obj", "absent"] {
            assert_eq!(get_f64_number_only(&v, key), 0.0, "{key}");
        }
        assert_eq!(get_f64_number_only(&serde_json::json!([1.5]), "f"), 0.0, "not an object");
        // THE divergence from get_f64: a quoted number is not a number here
        assert_eq!(get_f64(&v, "s"), 2.5);
    }

    #[test]
    fn get_f64_opt_tells_absent_apart_from_zero() {
        let v = serde_json::json!({ "z": 0.0, "s": "0", "bad": "x" });
        assert_eq!(get_f64_opt(&v, "z"), Some(0.0));
        assert_eq!(get_f64_opt(&v, "s"), Some(0.0));
        assert_eq!(get_f64_opt(&v, "bad"), None);
        assert_eq!(get_f64_opt(&v, "absent"), None);
    }
}
