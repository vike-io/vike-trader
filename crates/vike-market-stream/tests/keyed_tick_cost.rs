//! What a tick costs on the gatewayhub -> datahub hop (keyed: the key and the venue code, `src/binary_ticks.rs`'s
//! "Version 2", the one form a tick crosses in since version 1's symbol text was retired on 2026-12-16), in
//! instructions per tick. The version-1 figures it was measured against are decision 0167's amendment of 2026-12-02.
//!
//! Two halves, each the code the hop runs per tick and nothing else:
//! * the RECEIVER's read, `frame::read_down_capped` out of the reader's read-ahead, filled before the count as a
//!   `recv` leaves it (that copy is the kernel's), with the session's venue code and a key lookup shaped like
//!   `market.rs`'s `Reader::binding` (the key's boxed slot, by index): the call the datahub's `DataClientStream` makes
//!   per frame;
//! * the SENDER's encode, `encode_keyed_tick_into`: what the gatewayhub's writer (`writer.rs`'s `put_data`) does per
//!   tick.
//!
//! `#[ignore]`d and print-only. Per tick is `read_all`'s or `encode_all`'s inclusive count over `TICKS`, under
//! callgrind on a lane (release, one test per process):
//!
//! ```text
//! cargo test -p vike-market-stream --release --test keyed_tick_cost --no-run
//! valgrind --tool=callgrind --callgrind-out-file=tmp/cg.<case> <test binary> --ignored --exact <case> --test-threads=1
//! callgrind_annotate --inclusive=yes tmp/cg.<case> | grep -E 'read_all|encode_all'
//! ```
//!
//! The short run that is not ignored decodes every case back to what was encoded, so a rotted harness is red.

use std::hint::black_box;
use std::io::{BufRead, BufReader};

use vike_market_stream::binary_ticks::{KeyBinding, encode_keyed_tick_into};
use vike_market_stream::frame::read_down_capped;
use vike_market_stream::wire::StreamDown;
use vike_marketdata::{Symbol, TickQuote, TickTrade};
use vike_model::Venue;

/// Ticks per measured run: enough that the loop's own setup is noise in the per-tick figure.
const TICKS: usize = 100_000;
/// The gatewayhub's down-frame ceiling is larger than any tick here: no frame falls back to the codec form.
const CEILING: u32 = 8 * 1024 * 1024;
/// The reader's read-ahead (`market.rs`'s `READ_BUFFER_BYTES`).
const READ_AHEAD: usize = 64 * 1024;

/// One shape of feed: its venue, its symbols' names, and whether it trades or quotes.
struct Shape {
    venue: Venue,
    names: Vec<String>,
    trades: bool,
}

fn shape(case: &str) -> Shape {
    let one = |venue, name: &str, trades| Shape { venue, names: vec![name.to_string()], trades };
    match case {
        "quote_btc" => one(Venue::Binance, "BTCUSDT", false),
        "trade_btc" => one(Venue::Binance, "BTCUSDT", true),
        // A Polymarket outcome token: its name is 77 digits.
        "quote_polymarket" => one(
            Venue::Polymarket,
            "21742633143463906290569050155826241533067272736897614950488156847949938836455",
            false,
        ),
        "quote_1000_symbols" => Shape {
            venue: Venue::Binance,
            names: (0..1000).map(|i| format!("SYM{i:04}USDT")).collect(),
            trades: false,
        },
        other => panic!("no case {other}"),
    }
}

/// `ticks` frames round-robin over the shape's keys (`k` 1.., bound to the names in order).
fn frames(shape: &Shape, ticks: usize) -> Vec<StreamDown> {
    let symbols: Vec<Symbol> = shape.names.iter().map(|n| Symbol::new(n)).collect();
    (0..ticks)
        .map(|i| {
            let n = i % symbols.len();
            let k = u32::try_from(n + 1).expect("a small key");
            let sequence = u64::try_from(i / symbols.len() + 1).expect("a small sequence");
            let timestamp = 1_764_633_600_000 + i64::try_from(i).expect("a small index");
            let price = 91_234.5 + (i % 97) as f64 * 0.5;
            if shape.trades {
                let trade = TickTrade {
                    timestamp,
                    local_timestamp: timestamp + 3,
                    price,
                    size: 0.012,
                    is_buyer_maker: i % 2 == 0,
                    symbol: symbols[n],
                };
                StreamDown::Trade { k, sequence, trade }
            } else {
                let quote = TickQuote {
                    timestamp,
                    local_timestamp: timestamp + 3,
                    bid: price,
                    ask: price + 0.5,
                    bid_size: 1.25,
                    ask_size: 0.75,
                    symbol: symbols[n],
                };
                StreamDown::Quote { k, sequence, quote }
            }
        })
        .collect()
}

/// The key a frame of [`frames`] carries.
fn key_of(frame: &StreamDown) -> u32 {
    match frame {
        StreamDown::Quote { k, .. } | StreamDown::Trade { k, .. } => *k,
        other => panic!("not a tick: {other:?}"),
    }
}

/// The sender's per-tick encode, every frame into one buffer, keyed with `venue_code`.
#[inline(never)]
fn encode_all(frames: &[StreamDown], code: u8, names: &[Symbol], out: &mut Vec<u8>) {
    for frame in frames {
        let name = names[usize::try_from(key_of(frame)).expect("a small key") - 1];
        let written = encode_keyed_tick_into(out, frame, CEILING, code, Some(name));
        assert!(written, "a tick fell back to the codec form");
    }
}

/// What the session bound key `k` to, as `market.rs`'s `Reader::binding` finds it: slot `k`, boxed.
fn binding(keys: &[Option<Box<Symbol>>], k: u32) -> KeyBinding {
    keys.get(k as usize)
        .and_then(Option::as_deref)
        .map_or(KeyBinding::Unknown, |s| KeyBinding::Bound(*s))
}

/// The receiver's per-frame read of `ticks` frames, as `market.rs`'s `serve` reads its socket: out of its read-ahead,
/// which `reader` holds already filled.
#[inline(never)]
fn read_all(
    reader: &mut BufReader<&[u8]>,
    ticks: usize,
    venue_code: u8,
    keys: &[Option<Box<Symbol>>],
) -> usize {
    let mut body = Vec::new();
    let mut read = 0;
    for _ in 0..ticks {
        let frame =
            read_down_capped(reader, CEILING, &mut body, Some(venue_code), |k| binding(keys, k))
                .expect("decodes");
        black_box(&frame);
        read += 1;
    }
    read
}

/// Encode and read `ticks` frames of `case`, check the read against the frames, and print the bytes.
fn run(case: &str, ticks: usize) {
    let shape = shape(case);
    let frames = frames(&shape, ticks);
    let names: Vec<Symbol> = shape.names.iter().map(|n| Symbol::new(n)).collect();
    // Key `k` at slot `k`; keys count from 1.
    let keys: Vec<Option<Box<Symbol>>> =
        std::iter::once(None).chain(names.iter().map(|s| Some(Box::new(*s)))).collect();
    let code = shape.venue.code();
    let mut bytes = Vec::with_capacity(ticks * 256);
    encode_all(&frames, code, &names, &mut bytes);
    // Every frame already in the read-ahead, as a `recv` leaves it: that copy is the kernel's, not the read's.
    let mut reader = BufReader::with_capacity(bytes.len(), black_box(bytes.as_slice()));
    reader.fill_buf().expect("in memory");
    let read = read_all(&mut reader, ticks, code, &keys);
    assert_eq!(read, ticks);
    // Through the reader's read-ahead (most frames lie whole in it, some straddle its refill), and through one
    // smaller than any frame (every frame is read into the kept buffer).
    for read_ahead in [READ_AHEAD, 16] {
        let mut rest = BufReader::with_capacity(read_ahead, bytes.as_slice());
        let mut body = Vec::new();
        for frame in &frames {
            let got =
                read_down_capped(&mut rest, CEILING, &mut body, Some(code), |k| binding(&keys, k))
                    .expect("decodes");
            // `StreamDown` has no `PartialEq`; its `Debug` spells every field, each `f64` exactly.
            assert_eq!(format!("{got:?}"), format!("{frame:?}"), "{case}");
        }
        assert!(rest.buffer().is_empty() && rest.get_ref().is_empty());
    }
    println!("{case} v2: {} bytes per framed tick", bytes.len() as f64 / ticks as f64);
}

#[test]
fn every_case_reads_back_what_it_encoded() {
    for case in ["quote_btc", "trade_btc", "quote_polymarket", "quote_1000_symbols"] {
        run(case, 2000);
    }
}

#[test]
#[ignore = "a measurement: run under callgrind (the module doc)"]
fn quote_btc_v2() {
    run("quote_btc", TICKS);
}

#[test]
#[ignore = "a measurement: run under callgrind (the module doc)"]
fn trade_btc_v2() {
    run("trade_btc", TICKS);
}

#[test]
#[ignore = "a measurement: run under callgrind (the module doc)"]
fn quote_polymarket_v2() {
    run("quote_polymarket", TICKS);
}

#[test]
#[ignore = "a measurement: run under callgrind (the module doc)"]
fn quote_1000_symbols_v2() {
    run("quote_1000_symbols", TICKS);
}
