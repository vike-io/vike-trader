//! `route_frame` (`crates/bridges/okx/src/feed/tick/mod.rs`) reads a `bbo-tbt` or `trades` frame through a typed scan
//! first and falls back to the `Value` decoder (`crates/bridges/okx/src/feed/tick/scan.rs`). The contract is that the
//! answer is the SAME on every input, so this file keeps the OLD `route_frame`, with its own copies of the quote and
//! trade decoders, as the ORACLE and requires, for every frame, the same `DataClientEvent` AND the same book
//! afterwards (every level and `last_sequence`, bit for bit, so a `NaN` compares equal to itself).
//!
//! Three lanes: (a) a proptest over frames built TEXTUALLY (a `serde_json::Value` would sort the keys and hide key
//! order, repeated keys and escapes) with every field optionally absent or of the wrong type, repeated, key-escaped,
//! in another order, and envelopes that are truncated, doubled, trailed by text, nested past the recursion limit or
//! carry a lone surrogate / `1e999` in a field nobody reads (the two inputs on which `IgnoredAny` validates less than
//! `Value`); (b) arbitrary printable text and byte noise; (c) every deterministic `frame_mutations` of a canonical
//! frame of each kind.
//!
//! A counterexample here is a REAL divergence: fix the scan, never the oracle.
//!
//! The `cost_*` cases are `#[ignore]`d and print-only: one recorded-shape `bbo-tbt` or `trades` frame through the old
//! and the new decode, `TICKS` times; `cost_setup` decodes none. Per frame is a case's `instructions:u` less
//! `cost_setup`'s, over `TICKS`, one test per process on a lane (release); the lanes carry `perf` (the F0 counter), not
//! valgrind:
//!
//! ```text
//! cargo test -p vike-okx --release --test integration --no-run
//! sudo -n <perf> stat -x, -e instructions:u -- runuser -u $(id -un) -- <integration binary> --ignored --exact typed_frame_property_tests::<case> --test-threads=1
//! ```
//!
//! Under callgrind, where installed, the same figure is `run_old`'s or `run_new`'s inclusive count over `TICKS`.

use std::hint::black_box;

use proptest::prelude::*;
use serde_json::Value;
use vike_bridge_core::capture::frame_mutations;
use vike_bridge_core::data_client::event::DataClientEvent;
use vike_bridge_core::depth::parse_levels;
use vike_bridge_core::typed_frame_kit::{
    ANY_WEIRD, DEEP_120, LEVELS_WEIRD, TIMESTAMP_WEIRD, arb_slot, key_text, seeded, shuffle,
    wire_text,
};
use vike_marketdata::{L2Book, TickQuote, TickTrade};
use vike_okx::feed::tick::route_frame;

const SYMBOL: &str = "BTC-USDT-SWAP";

// ---------------------------------------------------------------------------------------------
// The oracle: `route_frame` as it was before the typed scan (copied, not imported)
// ---------------------------------------------------------------------------------------------

fn str_f64(v: Option<&Value>) -> Option<f64> {
    v.and_then(|x| x.as_str()).and_then(|s| s.parse::<f64>().ok())
}

fn old_top(side: Option<&Value>) -> Option<(f64, f64)> {
    let level = side?.as_array()?.first()?.as_array()?;
    Some((str_f64(level.first())?, str_f64(level.get(1))?))
}

fn old_decode_bbo(d: &Value, symbol: &str) -> Option<TickQuote> {
    let (bid, bid_size) = old_top(d.get("bids"))?;
    let (ask, ask_size) = old_top(d.get("asks"))?;
    Some(TickQuote {
        timestamp: d.get("ts").and_then(Value::as_str).and_then(|s| s.parse().ok()).unwrap_or(0),
        local_timestamp: 0,
        bid,
        ask,
        bid_size,
        ask_size,
        symbol: symbol.into(),
    })
}

fn old_decode_trade(d: &Value, symbol: &str) -> Option<TickTrade> {
    let (price, size) = (str_f64(d.get("px"))?, str_f64(d.get("sz"))?);
    if !vike_bridge_core::is_valid_trade(price, size) {
        return None;
    }
    Some(TickTrade {
        timestamp: d.get("ts").and_then(Value::as_str).and_then(|s| s.parse().ok()).unwrap_or(0),
        local_timestamp: 0,
        price,
        size,
        is_buyer_maker: d.get("side").and_then(Value::as_str) == Some("sell"),
        symbol: symbol.into(),
    })
}

fn old_route_frame(text: &str, symbol: &str, book: &mut L2Book) -> DataClientEvent {
    let Ok(v) = serde_json::from_str::<Value>(text) else {
        return DataClientEvent::Ignored;
    };
    let channel = v.get("arg").and_then(|a| a.get("channel")).and_then(Value::as_str);
    let rows = v.get("data").and_then(Value::as_array);
    if channel == Some("trades") {
        let trades: Vec<TickTrade> = rows
            .map(|rows| rows.iter().filter_map(|d| old_decode_trade(d, symbol)).collect())
            .unwrap_or_default();
        return if trades.is_empty() {
            DataClientEvent::Ignored
        } else {
            DataClientEvent::Trades(trades)
        };
    }
    match (channel, rows.and_then(|d| d.first())) {
        (Some("bbo-tbt"), Some(d)) => {
            old_decode_bbo(d, symbol).map_or(DataClientEvent::Ignored, DataClientEvent::Quote)
        }
        (Some("books5"), Some(d)) => {
            let seq = d.get("ts").and_then(Value::as_str).and_then(|s| s.parse().ok()).unwrap_or(0);
            book.apply_snapshot(seq, &parse_levels(d.get("bids")), &parse_levels(d.get("asks")));
            DataClientEvent::BookUpdated { timestamp_ms: 0 }
        }
        _ => DataClientEvent::Ignored,
    }
}

// ---------------------------------------------------------------------------------------------
// The comparison
// ---------------------------------------------------------------------------------------------

/// The new decode and the oracle, from the same book, on the same text: same event, same book.
fn agree(text: &str, last_sequence: u64) -> Result<(), TestCaseError> {
    vike_bridge_core::typed_frame_kit::agree(
        text,
        last_sequence,
        |t, b| old_route_frame(t, SYMBOL, b),
        |t, b| route_frame(t, SYMBOL, b),
    )
}

// ---------------------------------------------------------------------------------------------
// (a) textual frames
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy)]
enum Ty {
    Dec,
    Ts,
    Side,
    Levels,
    Any,
}

/// A row's fields: the `bbo-tbt` and `books5` row (OKX V5 docs), and the `trades` row.
const BOOK_ROW: [(&str, Ty); 4] =
    [("asks", Ty::Levels), ("bids", Ty::Levels), ("ts", Ty::Ts), ("seqId", Ty::Any)];
const TRADE_ROW: [(&str, Ty); 9] = [
    ("instId", Ty::Any),
    ("tradeId", Ty::Any),
    ("px", Ty::Dec),
    ("sz", Ty::Dec),
    ("side", Ty::Side),
    ("ts", Ty::Ts),
    ("count", Ty::Any),
    ("source", Ty::Any),
    ("seqId", Ty::Any),
];

const DEC_WEIRD: &[&str] = &[
    r#""NaN""#,
    r#""inf""#,
    r#""-1.5""#,
    r#""1e999""#,
    r#""""#,
    r#""abc""#,
    r#""1e3""#,
    r#""60.5""#,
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
    r#""\u0031""#,
];
/// OKX's `ts` is a decimal STRING: the string forms a number reader would never see, then the kit's non-strings.
const TS_STRING_WEIRD: &[&str] = &[
    r#""abc""#,
    r#""""#,
    r#""-5""#,
    r#""9223372036854775808""#,
    r#""1.5""#,
    r#""\u0031""#,
    r#"" 1""#,
];
const SIDE_WEIRD: &[&str] = &[
    r#""buy""#,
    r#""sell""#,
    r#""Sell""#,
    r#""""#,
    "1",
    "null",
    "true",
    "[]",
    "{}",
    r#""s\u0065ll""#,
];
/// OKX book sides: four-element levels, short, long, non-string, escaped, invalid past the first level.
const OKX_LEVELS_WEIRD: &[&str] = &[
    r#"[["60000.1","1.5"]]"#,
    r#"[["60000.1","1.5","0"]]"#,
    r#"[["60000.1","1.5","0","2","x"]]"#,
    r#"[["60000.1","1.5",0,2]]"#,
    r#"[["60000.1","1.5","0","2"],["1"]]"#,
    r#"[["60000.1","1.5","0","2"],null]"#,
    r#"[["60000.1","1.5","0","2"],["NaN","x"]]"#,
    r#"[["\u0036","1.5","0","2"]]"#,
    r#"[["60000.1","1.5","0","\ud800"]]"#,
    r#"[["60000.1","1.5","0",1e999]]"#,
    r#"[["60000.1","1.5","0","2"],[1e999]]"#,
    r#"[["NaN","1.5","0","2"]]"#,
    r#"[["60000.1","inf","0","2"]]"#,
];
const CHANNELS: [&str; 4] = ["bbo-tbt", "trades", "books5", "tickers"];
const CHANNEL_WEIRD: &[&str] =
    &[r#""bbo\u002dtbt""#, r#""""#, "1", "null", r#""trade""#, r#""books""#, r#""BBO-TBT""#];

#[derive(Debug, Clone)]
struct Spec {
    /// 0 `bbo-tbt`, 1 `trades`, 2 `books5`, 3 another channel
    kind: u8,
    /// 0 the kind's channel, n the n-th weird one
    channel_variant: u8,
    /// per slot: `None` = key absent, `Some(0)` = canonical value, `Some(n)` = the n-th weird one
    slots: Vec<Option<u8>>,
    n_rows: u8,
    second_row_variant: u8,
    order_seed: u64,
    dup: Option<(u8, u8)>,
    esc_key: Option<u8>,
    env: u8,
    last_sequence: u64,
    n_levels: u8,
    c: u8,
}

fn arb_spec() -> impl Strategy<Value = Spec> {
    let shape = (
        0u8..4,
        prop_oneof![8 => Just(0u8), 1 => 1u8..12],
        prop::collection::vec(arb_slot(), 9),
        0u8..4,
        prop_oneof![3 => Just(0u8), 2 => 1u8..40],
        any::<u64>(),
    );
    let rest = (
        prop::option::weighted(0.15, (0u8..9, 0u8..40)),
        prop::option::weighted(0.1, 0u8..9),
        prop_oneof![10 => Just(0u8), 1 => 1u8..30],
        prop_oneof![3 => Just(0u64), 3 => 1u64..8, 1 => Just(u64::MAX)],
        0u8..7,
        any::<u8>(),
    );
    (shape, rest).prop_map(
        |(
            (kind, channel_variant, slots, n_rows, second_row_variant, order_seed),
            (dup, esc_key, env, last_sequence, n_levels, c),
        )| Spec {
            kind,
            channel_variant,
            slots,
            n_rows,
            second_row_variant,
            order_seed,
            dup,
            esc_key,
            env,
            last_sequence,
            n_levels,
            c,
        },
    )
}

/// `n` four-element levels walking away from the touch.
fn okx_levels(n: u8, c: u8, bid: bool) -> String {
    let rows: Vec<String> = (0..n)
        .map(|i| {
            let step = f64::from(i) * 0.5;
            let px = if bid { 60000.0 - step } else { 60000.5 + step };
            format!(r#"["{px:.1}","{}.{}","0","{}"]"#, 1 + c % 5, i, 1 + i)
        })
        .collect();
    format!("[{}]", rows.join(","))
}

fn value_text(ty: Ty, key: &str, variant: u8, spec: &Spec) -> String {
    if variant == 0 {
        return match ty {
            Ty::Dec => format!(r#""{}.{}""#, 60000 + u32::from(spec.c % 20), spec.c % 10),
            Ty::Ts => format!(r#""{}""#, 1_765_704_000_000_i64 + i64::from(spec.c)),
            Ty::Side => {
                (if spec.c.is_multiple_of(2) { r#""sell""# } else { r#""buy""# }).to_string()
            }
            Ty::Levels => okx_levels(spec.n_levels.max(1), spec.c, key == "bids"),
            Ty::Any => r#""BTC-USDT-SWAP""#.to_string(),
        };
    }
    let pick = |lists: &[&[&str]]| -> String {
        let all: Vec<&str> = lists.iter().flat_map(|l| l.iter().copied()).collect();
        all[(variant as usize - 1) % all.len()].to_string()
    };
    match ty {
        Ty::Dec => pick(&[DEC_WEIRD]),
        Ty::Ts => pick(&[TS_STRING_WEIRD, TIMESTAMP_WEIRD]),
        Ty::Side => pick(&[SIDE_WEIRD]),
        Ty::Levels => pick(&[OKX_LEVELS_WEIRD, LEVELS_WEIRD]),
        Ty::Any => pick(&[ANY_WEIRD]),
    }
}

/// A JSON object from the slots of `layout`, in a shuffled order, with the spec's repeated and escaped keys.
fn object_text(spec: &Spec, layout: &[(&str, Ty)], variants: &[Option<u8>], seed: u64) -> String {
    let mut pairs: Vec<String> = Vec::new();
    for (index, (key, ty)) in layout.iter().enumerate() {
        if let Some(Some(variant)) = variants.get(index) {
            let escaped = spec.esc_key == Some(index as u8);
            pairs.push(format!(
                "{}:{}",
                key_text(key, escaped),
                value_text(*ty, key, *variant, spec)
            ));
        }
    }
    if let Some((slot, variant)) = spec.dup {
        let (key, ty) = layout[usize::from(slot) % layout.len()];
        pairs.push(format!("{}:{}", key_text(key, false), value_text(ty, key, variant, spec)));
    }
    shuffle(&mut pairs, seed);
    format!("{{{}}}", pairs.join(","))
}

fn render(spec: &Spec) -> String {
    let channel = if spec.channel_variant == 0 {
        format!("\"{}\"", CHANNELS[usize::from(spec.kind)])
    } else {
        CHANNEL_WEIRD[(usize::from(spec.channel_variant) - 1) % CHANNEL_WEIRD.len()].to_string()
    };
    let layout: &[(&str, Ty)] = if spec.kind == 1 { &TRADE_ROW } else { &BOOK_ROW };
    let mut rows = vec![object_text(spec, layout, &spec.slots, spec.order_seed)];
    for n in 1..spec.n_rows {
        let variants: Vec<Option<u8>> = (0..layout.len())
            .map(|i| if i == usize::from(n) { Some(spec.second_row_variant) } else { Some(0) })
            .collect();
        rows.push(object_text(spec, layout, &variants, spec.order_seed ^ u64::from(n)));
    }
    if spec.n_rows == 0 && spec.c.is_multiple_of(2) {
        rows.clear();
    }
    let data = format!("[{}]", rows.join(","));
    let arg = format!(r#"{{"channel":{channel},"instId":"{SYMBOL}"}}"#);
    let deep = |n: usize| format!("{}1{}", "[".repeat(n), "]".repeat(n));
    match spec.env {
        0 => format!(r#"{{"arg":{arg},"data":{data}}}"#),
        1 => format!(r#"{{"data":{data},"arg":{arg}}}"#),
        2 => format!(r#"{{"arg":{arg},"data":{data},"x":1}}"#),
        3 => format!(r#"{{"arg":{{"instId":"{SYMBOL}","channel":{channel}}},"data":{data}}}"#),
        4 => format!(r#"{{"arg":{arg},"data":{data}}} trailing"#),
        5 => format!(r#"{{"arg":{arg}}}"#),
        6 => format!(r#"{{"event":"subscribe","arg":{arg},"connId":"a4d3ae55"}}"#),
        7 => format!(r#"{{"arg":{arg},"arg":{arg},"data":{data}}}"#),
        8 => format!(r#"{{"arg":{arg},"data":{data},"data":{data}}}"#),
        9 => format!("[{arg},{data}]"),
        10 => format!("  {{\n \"arg\" : {arg} ,\n\t\"data\" :\r\n {data}\n}}  "),
        11 => format!(r#"{{"arg":{arg},"data":null}}"#),
        12 => format!(r#"{{"arg":{arg},"data":{{}}}}"#),
        13 => format!("\u{feff}{{\"arg\":{arg},\"data\":{data}}}"),
        14 => "{}".to_string(),
        15 => "null".to_string(),
        16 => format!(r#"{{"arg":{arg},"data":{data}}}{{"arg":{arg},"data":{data}}}"#),
        17 => format!(r#"{{"arg":{arg},"data":{data},"z":{}}}"#, deep(DEEP_120)),
        18 => format!(r#"{{"arg":{arg},"data":{data},"z":{}}}"#, deep(DEEP_120 + 20)),
        19 => format!(r#"{{"arg":{arg},"data":{data},"z":"\ud800"}}"#),
        20 => format!(r#"{{"arg":{arg},"data":{data},"z":1e999}}"#),
        21 => format!(r#"{{"arg":{arg},"data":{data},"z":"😀"}}"#),
        22 => format!(r#"{{"arg":{{"channel":{channel},"channel":"x"}},"data":{data}}}"#),
        23 => format!(r#"{{"arg":{channel},"data":{data}}}"#),
        24 => format!(r#"{{"arg":{{"channel":{channel},"z":"\ud800"}},"data":{data}}}"#),
        25 => format!(r#"{{"\u0061rg":{arg},"data":{data}}}"#),
        26 => format!(r#"{{"arg":{arg},"d\u0061ta":{data}}}"#),
        27 => format!(r#"{{"arg":{arg},"data":[{}]"#, rows.join(",")),
        _ => format!(r#"{{"arg":{arg},"data":{data}}}"#),
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// The typed scan + fallback answer exactly as the `Value` decoder did, on frames that are canonical, nearly
    /// canonical and hostile in every way the generator knows.
    #[test]
    fn route_frame_matches_the_value_decoder(spec in arb_spec()) {
        agree(&render(&spec), spec.last_sequence)?;
    }

    /// (b) arbitrary printable text.
    #[test]
    fn route_frame_matches_the_value_decoder_on_text(text in "[ -~]{0,200}", last_sequence in 0u64..10) {
        agree(&text, last_sequence)?;
    }

    /// (b') byte noise (controls, newlines, lossy-decoded invalid UTF-8).
    #[test]
    fn route_frame_matches_the_value_decoder_on_byte_noise(
        bytes in prop::collection::vec(any::<u8>(), 0..200),
        last_sequence in 0u64..10,
    ) {
        agree(&String::from_utf8_lossy(&bytes), last_sequence)?;
    }
}

// ---------------------------------------------------------------------------------------------
// (c) deterministic corpus
// ---------------------------------------------------------------------------------------------

/// A `bbo-tbt` push in the venue's recorded shape (OKX V5 docs).
const BBO: &str = r#"{"arg":{"channel":"bbo-tbt","instId":"BTC-USDT-SWAP"},"data":[{"asks":[["60000.2","2.05","0","3"]],"bids":[["60000.1","1.52","0","2"]],"ts":"1765704000123","seqId":36399633701}]}"#;
/// A one-print `trades` push in the venue's recorded shape (OKX V5 docs).
const TRADES: &str = r#"{"arg":{"channel":"trades","instId":"BTC-USDT-SWAP"},"data":[{"instId":"BTC-USDT-SWAP","tradeId":"1302639474","px":"60000.1","sz":"0.12","side":"buy","ts":"1765704000123","count":"1","source":"0","seqId":36399633702}]}"#;

/// One real-shaped frame of each kind the pump consumes, and of the kinds it ignores.
fn canonical_frames() -> Vec<Value> {
    let parse = |text: &str| serde_json::from_str::<Value>(text).expect("a canonical frame");
    vec![
        parse(BBO),
        parse(TRADES),
        serde_json::json!({
            "arg": {"channel": "trades", "instId": SYMBOL},
            "data": [
                {"instId": SYMBOL, "tradeId": "1", "px": "60000.1", "sz": "0.1", "side": "buy", "ts": "1"},
                {"instId": SYMBOL, "tradeId": "2", "px": "60000.2", "sz": "0.2", "side": "sell", "ts": "2"}
            ]
        }),
        serde_json::json!({
            "arg": {"channel": "books5", "instId": SYMBOL},
            "data": [{"asks": [["60000.5", "4", "0", "1"], ["60001.0", "2", "0", "1"]],
                      "bids": [["60000.0", "5", "0", "1"]], "instId": SYMBOL, "ts": "222", "seqId": 7}]
        }),
        serde_json::json!({"arg": {"channel": "tickers", "instId": SYMBOL}, "data": [{"last": "1"}]}),
    ]
}

/// Every deterministic near-miss of a canonical frame of each kind.
#[test]
fn every_mutation_of_every_canonical_frame_agrees() {
    let mut texts: Vec<String> = vec![BBO.to_string(), TRADES.to_string()];
    for frame in canonical_frames() {
        texts.push(wire_text(&frame, "arg"));
        texts.extend(frame_mutations(&frame).iter().map(|m| wire_text(m, "arg")));
    }
    assert!(texts.len() > 100, "only {} frames — the corpus is broken", texts.len());

    let mut seen = std::collections::BTreeSet::new();
    for text in &texts {
        for last_sequence in [0, 5, 1000] {
            agree(text, last_sequence).unwrap_or_else(|e| panic!("{e}"));
            let tag = match old_route_frame(text, SYMBOL, &mut seeded(last_sequence)) {
                DataClientEvent::Quote(_) => "quote",
                DataClientEvent::Trades(_) => "trade",
                DataClientEvent::BookUpdated { .. } => "book",
                DataClientEvent::Ignored => "ignored",
                other => unreachable!("okx's tick route answers no {other:?}"),
            };
            seen.insert(tag);
        }
    }
    // The corpus must reach every arm, or "they agree" says nothing about the arms it missed.
    assert_eq!(
        seen.into_iter().collect::<Vec<_>>(),
        ["book", "ignored", "quote", "trade"],
        "the mutation corpus no longer reaches every DataClientEvent arm"
    );
}

/// The recorded frames decode through the scan to the venue's values, so the agreement above is not two decoders
/// agreeing on nothing.
#[test]
fn the_recorded_frames_decode_to_the_venues_values() {
    match route_frame(BBO, SYMBOL, &mut seeded(0)) {
        DataClientEvent::Quote(q) => assert_eq!(
            (q.bid, q.bid_size, q.ask, q.ask_size, q.timestamp, q.symbol.as_str()),
            (60000.1, 1.52, 60000.2, 2.05, 1_765_704_000_123, SYMBOL)
        ),
        other => panic!("expected Quote, got {other:?}"),
    }
    match route_frame(TRADES, SYMBOL, &mut seeded(0)) {
        DataClientEvent::Trades(t) => {
            assert_eq!(t.len(), 1);
            assert_eq!(
                (t[0].price, t[0].size, t[0].is_buyer_maker, t[0].timestamp),
                (60000.1, 0.12, false, 1_765_704_000_123)
            );
        }
        other => panic!("expected Trades, got {other:?}"),
    }
}

/// The specific inputs on which a derived/`IgnoredAny` reader would have diverged from `Value`, pinned by name so a
/// regression names its cause. Each is a frame the oracle drops.
#[test]
fn the_inputs_ignored_any_would_accept_are_still_dropped() {
    let deep = format!(r#","z":{}1{}}}"#, "[".repeat(129), "]".repeat(129));
    let tails = [r#","z":"\ud800"}"#.to_string(), r#","z":1e999}"#.to_string(), deep];
    for tail in tails {
        for row in [
            r#"{"asks":[["60000.2","2","0","3"]],"bids":[["60000.1","1","0","2"]],"ts":"1""#,
            r#"{"px":"60000.1","sz":"0.5","side":"buy""#,
        ] {
            let channel = if row.contains("asks") { "bbo-tbt" } else { "trades" };
            let text = format!(r#"{{"arg":{{"channel":"{channel}"}},"data":[{row}{tail}]}}"#);
            assert_eq!(
                old_route_frame(&text, SYMBOL, &mut seeded(0)),
                DataClientEvent::Ignored,
                "premise: the oracle drops this frame"
            );
            assert_eq!(route_frame(&text, SYMBOL, &mut seeded(0)), DataClientEvent::Ignored);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The cost cases (callgrind; print-only)
// ---------------------------------------------------------------------------------------------

/// Frames per measured run: enough that the setup is noise in the per-frame figure.
const TICKS: usize = 100_000;

#[inline(never)]
fn run_old(text: &str, ticks: usize) {
    let mut book = L2Book::new(0.1);
    for _ in 0..ticks {
        black_box(old_route_frame(black_box(text), SYMBOL, &mut book));
    }
}

#[inline(never)]
fn run_new(text: &str, ticks: usize) {
    let mut book = L2Book::new(0.1);
    for _ in 0..ticks {
        black_box(route_frame(black_box(text), SYMBOL, &mut book));
    }
}

#[test]
#[ignore = "cost case (the module doc's command)"]
fn cost_setup() {
    run_new(BBO, 0);
    println!("setup: no frame");
}

#[test]
#[ignore = "cost case (the module doc's command)"]
fn cost_bbo_old() {
    run_old(BBO, TICKS);
    println!("old: {TICKS} bbo-tbt frames");
}

#[test]
#[ignore = "cost case (the module doc's command)"]
fn cost_bbo_new() {
    run_new(BBO, TICKS);
    println!("new: {TICKS} bbo-tbt frames");
}

#[test]
#[ignore = "cost case (the module doc's command)"]
fn cost_trades_old() {
    run_old(TRADES, TICKS);
    println!("old: {TICKS} trades frames");
}

#[test]
#[ignore = "cost case (the module doc's command)"]
fn cost_trades_new() {
    run_new(TRADES, TICKS);
    println!("new: {TICKS} trades frames");
}
