//! `vike_hyperliquid::feed::decode::scan_l2book`, the typed fast path the depth lane reads an `l2Book` push with,
//! against the `Value` decode it sits in front of, `l2book_to_snapshot` (the ORACLE: still the production fallback,
//! so it cannot drift). Wherever the scan answers, its snapshot is the oracle's bit for bit (a `NaN` level compares
//! equal to itself), and `decode_l2book` (the scan, else the oracle) is the oracle on EVERY input.
//!
//! Three lanes, as in `crates/bridges/bybit/tests/typed_frame_property_tests.rs`: (a) a proptest over frames built
//! TEXTUALLY (a `serde_json::Value` would sort the keys and hide order, repeats and escapes), every slot absent,
//! canonical or weird, keys shuffled, repeated or escaped, envelopes trailed, doubled, nested past the recursion
//! limit or carrying a lone surrogate / `1e999` where nobody reads; (b) printable text and byte noise; (c) every
//! `frame_mutations` of each push mainnet sent (`tests/fixtures/l2book_mainnet.jsonl`).
//!
//! A counterexample here is a REAL divergence: fix the scan, never the oracle.

use proptest::prelude::*;
use serde_json::Value;
use vike_bridge_core::capture::frame_mutations;
use vike_bridge_core::typed_frame_kit::{
    ANY_WEIRD, DEEP_120, TIMESTAMP_WEIRD, arb_slot, key_text, shuffle, wire_text,
};
use vike_hyperliquid::feed::decode::{L2Snapshot, decode_l2book, l2book_to_snapshot, scan_l2book};
use vike_marketdata::L2BookLevel;

/// Four `l2Book` pushes as mainnet sent them (2026-12-14: BTC twice, ETH, HYPE; 20 levels a side).
const MAINNET: &str = include_str!("fixtures/l2book_mainnet.jsonl");

type Bits = (Vec<(u64, u64)>, Vec<(u64, u64)>, i64);

fn bits(s: &L2Snapshot) -> Bits {
    let side = |l: &[L2BookLevel]| -> Vec<(u64, u64)> {
        l.iter().map(|l| (l.price.to_bits(), l.qty.to_bits())).collect()
    };
    (side(&s.bids[..]), side(&s.asks[..]), s.time)
}

fn oracle(text: &str) -> Option<L2Snapshot> {
    l2book_to_snapshot(&serde_json::from_str::<Value>(text).ok()?)
}

fn agree(text: &str) -> Result<(), TestCaseError> {
    let want = oracle(text).as_ref().map(bits);
    if let Ok(scanned) = scan_l2book(text) {
        prop_assert_eq!(Some(bits(&scanned)), want.clone(), "the scan differs on {:?}", text);
    }
    prop_assert_eq!(
        decode_l2book(text).as_ref().map(bits),
        want,
        "the decode differs on {:?}",
        text
    );
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// (a) textual frames
// ---------------------------------------------------------------------------------------------

const CHANNEL_WEIRD: &[&str] =
    &[r#""bbo""#, r#""l2book""#, r#""l2Book""#, r#""""#, "1", "null", r#"["l2Book"]"#];
const DATA_WEIRD: &[&str] = &["null", "[]", "{}", r#""x""#, "1", r#"{"levels":null}"#];
const SIDES_WEIRD: &[&str] = &["[]", "null", "{}", r#""x""#, "[null]", "[[]]", "[[],[],[]]"];
const DEC_WEIRD: &[&str] = &[
    r#""NaN""#,
    r#""inf""#,
    r#""-1.5""#,
    r#""1e999""#,
    r#""""#,
    r#""abc""#,
    r#""1e3""#,
    "1.5",
    "null",
    "true",
    "[]",
    "{}",
    r#""\ud800""#,
    r#"" 1""#,
    r#""0""#,
    r#""-0""#,
    r#""+5""#,
    r#""46""#,
];

#[derive(Debug, Clone)]
struct Spec {
    channel: Option<u8>,
    data: Option<u8>,
    time: Option<u8>,
    coin: Option<u8>,
    levels: Option<u8>,
    n_bids: u8,
    n_asks: u8,
    /// One level spoiled: (which level, which field: px, sz, n, an extra key, a repeated px; the weird value).
    spoil: Option<(u8, u8, u8)>,
    seed: u64,
    dup: Option<u8>,
    esc: Option<u8>,
    env: u8,
}

fn arb_spec() -> impl Strategy<Value = Spec> {
    let slots = (arb_slot(), arb_slot(), arb_slot(), arb_slot(), arb_slot());
    let rest = (
        0u8..6,
        0u8..6,
        prop::option::weighted(0.3, (0u8..12, 0u8..5, 0u8..40)),
        any::<u64>(),
        prop::option::weighted(0.1, 0u8..5),
        prop::option::weighted(0.1, 0u8..5),
        prop_oneof![8 => Just(0u8), 2 => 1u8..14],
    );
    (slots, rest).prop_map(
        |((channel, data, time, coin, levels), (n_bids, n_asks, spoil, seed, dup, esc, env))| {
            Spec { channel, data, time, coin, levels, n_bids, n_asks, spoil, seed, dup, esc, env }
        },
    )
}

fn weird(table: &[&str], variant: u8) -> String {
    table[(usize::from(variant) - 1) % table.len()].to_string()
}

/// A JSON object from `(key, value)` pairs in a seeded order, with the spec's repeated and escaped keys.
fn object(spec: &Spec, pairs: Vec<(&str, String)>, seed: u64) -> String {
    let mut text: Vec<String> = pairs
        .iter()
        .enumerate()
        .map(|(i, (k, v))| format!("{}:{v}", key_text(k, spec.esc == Some(i as u8))))
        .collect();
    if let Some(d) = spec.dup.filter(|_| !pairs.is_empty()) {
        let (k, v) = &pairs[usize::from(d) % pairs.len()];
        text.push(format!("{}:{v}", key_text(k, false)));
    }
    shuffle(&mut text, seed);
    format!("{{{}}}", text.join(","))
}

fn side(spec: &Spec, n: u8, bid: bool, first: usize) -> String {
    let levels: Vec<String> = (0..usize::from(n))
        .map(|i| {
            let px = if bid { 46_769.0 - i as f64 } else { 46_770.0 + i as f64 };
            let mut pairs = vec![
                ("px", format!(r#""{px:.1}""#)),
                ("sz", format!(r#""{}.{:05}""#, i % 7, i * 3_701 % 100_000)),
                ("n", (i % 9 + 1).to_string()),
            ];
            if let Some((_, field, value)) = spec.spoil.filter(|s| usize::from(s.0) == first + i) {
                let (dec, any) = (weird(DEC_WEIRD, value.max(1)), weird(ANY_WEIRD, value.max(1)));
                match field {
                    0 => pairs[0].1 = dec,
                    1 => pairs[1].1 = dec,
                    2 => pairs[2].1 = any,
                    3 => pairs.push(("x", any)),
                    _ => pairs.push(("px", dec)),
                }
            }
            let mut order: Vec<String> =
                pairs.iter().map(|(k, v)| format!(r#""{k}":{v}"#)).collect();
            shuffle(&mut order, spec.seed ^ i as u64);
            format!("{{{}}}", order.join(","))
        })
        .collect();
    format!("[{}]", levels.join(","))
}

fn render(spec: &Spec) -> String {
    let (bids, asks) = (side(spec, spec.n_bids, true, 0), side(spec, spec.n_asks, false, 6));
    let mut data_pairs = Vec::new();
    if let Some(v) = spec.coin {
        data_pairs
            .push(("coin", if v == 0 { r#""BTC""#.to_string() } else { weird(ANY_WEIRD, v) }));
    }
    if let Some(v) = spec.time {
        let t = if v == 0 { "1797251750395".to_string() } else { weird(TIMESTAMP_WEIRD, v) };
        data_pairs.push(("time", t));
    }
    if let Some(v) = spec.levels {
        let levels = match v {
            0 => format!("[{bids},{asks}]"),
            1 => format!("[{bids}]"),
            2 => format!("[{bids},{asks},{bids}]"),
            3 => format!("[null,{asks}]"),
            4 => format!("[{bids},null]"),
            _ => weird(SIDES_WEIRD, v),
        };
        data_pairs.push(("levels", levels));
    }
    let data = match spec.data {
        None => None,
        Some(0) => Some(object(spec, data_pairs, spec.seed.rotate_left(17))),
        Some(v) => Some(weird(DATA_WEIRD, v)),
    };
    let channel = spec
        .channel
        .map(|v| if v == 0 { r#""l2Book""#.to_string() } else { weird(CHANNEL_WEIRD, v) });
    let mut pairs = Vec::new();
    pairs.extend(channel.map(|c| ("channel", c)));
    pairs.extend(data.clone().map(|d| ("data", d)));
    let body = object(spec, pairs, spec.seed.rotate_left(33));
    let data = data.unwrap_or_else(|| "{}".to_string());
    let deep = |n: usize| format!("{}1{}", "[".repeat(n), "]".repeat(n));
    let inner = body.trim_start_matches('{').trim_end_matches('}');
    let sep = if inner.is_empty() { "" } else { "," };
    match spec.env {
        1 => format!("{body} trailing"),
        2 => format!("{body}{body}"),
        3 => format!(r#"{{{inner}{sep}"z":{}}}"#, deep(DEEP_120)),
        4 => format!(r#"{{{inner}{sep}"z":{}}}"#, deep(DEEP_120 + 20)),
        5 => format!(r#"{{{inner}{sep}"z":"\ud800"}}"#),
        6 => format!(r#"{{{inner}{sep}"z":1e999}}"#),
        7 => format!("  \n{body}\t\r\n "),
        8 => format!("\u{feff}{body}"),
        9 => format!(r#"["l2Book",{data}]"#),
        10 => format!(r#"{{{inner}{sep}"data":{data}}}"#),
        11 => format!(r#"{{{inner}{sep}"channel":"l2Book"}}"#),
        // Cut on a char boundary: a weird value may hold a multi-byte char, and half the BYTE length can land inside it.
        12 => body[..body.floor_char_boundary(body.len() / 2)].to_string(),
        13 => "null".to_string(),
        _ => body,
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// The scan answers only as the `Value` decode does, on frames canonical, nearly canonical and hostile.
    #[test]
    fn the_scan_matches_the_value_decode(spec in arb_spec()) {
        agree(&render(&spec))?;
    }

    /// (b) arbitrary printable text.
    #[test]
    fn the_scan_matches_the_value_decode_on_text(text in "[ -~]{0,200}") {
        agree(&text)?;
    }

    /// (b') byte noise (controls, newlines, lossy-decoded invalid UTF-8).
    #[test]
    fn the_scan_matches_the_value_decode_on_byte_noise(bytes in prop::collection::vec(any::<u8>(), 0..200)) {
        agree(&String::from_utf8_lossy(&bytes))?;
    }
}

// ---------------------------------------------------------------------------------------------
// (c) the recorded pushes
// ---------------------------------------------------------------------------------------------

/// Every push mainnet sent takes the scan (so (a) is not all fallback), and every deterministic near-miss of it
/// decodes as the oracle does.
#[test]
fn every_recorded_push_and_each_of_its_mutations_agrees() {
    let mut texts = Vec::new();
    for line in MAINNET.lines() {
        let scanned = scan_l2book(line).expect("a push in the venue's own shape takes the scan");
        assert_eq!(scanned.bids.len() + scanned.asks.len(), 40, "20 levels a side");
        texts.push(line.to_string());
        let frame: Value = serde_json::from_str(line).expect("a recorded push is JSON");
        texts.extend(frame_mutations(&frame).iter().map(|m| wire_text(m, "channel")));
    }
    assert!(texts.len() > 400, "only {} frames — the corpus is broken", texts.len());
    let (mut scanned, mut decoded) = (0, 0);
    for text in &texts {
        agree(text).unwrap_or_else(|e| panic!("{e}"));
        scanned += usize::from(scan_l2book(text).is_ok());
        decoded += usize::from(oracle(text).is_some());
    }
    // Both arms must be reached, or "they agree" says nothing about the one missed.
    assert!(
        scanned > 0 && scanned < decoded && decoded < texts.len(),
        "{scanned} {decoded} {}",
        texts.len()
    );
}
