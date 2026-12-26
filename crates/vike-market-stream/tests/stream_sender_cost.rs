//! What a frame costs the SENDING half of the tube, in instructions per frame: a venue pump's sink call
//! (`src/sink.rs`'s `DataClientSinkStream`: bind the symbol's key, number the frame, queue it in `src/queue.rs`'s
//! `StreamQueue`) and the writer's take of it (`DataClientSinkStream::next`, until it answers `Idle` as
//! `writer.rs`'s `drive` does when the queue runs dry), on a keyed session. No frame is encoded and no socket is
//! touched: that is the writer's encode, which `tests/keyed_tick_cost.rs` measures.
//!
//! The mix is a CEX feed's, per symbol in turn: of every 20 frames 8 quotes, 4 trades, 3 book deltas, 2 marks, a
//! forming bar at 1m and one at 5m, and a depth snapshot, round-robin over the session's subscribed symbols. The
//! writer takes either every frame as it lands (`lockstep`) or a backlog of 64 at a time (`batch`).
//!
//! `#[ignore]`d and print-only. Per frame is `send_all`'s inclusive count over `FRAMES`, under callgrind on a lane
//! (release, one test per process):
//!
//! ```text
//! cargo test -p vike-market-stream --release --test stream_sender_cost --no-run
//! valgrind --tool=callgrind --callgrind-out-file=tmp/cg.<case> <test binary> --ignored --exact <case> --test-threads=1
//! callgrind_annotate --inclusive=yes tmp/cg.<case> | grep send_all
//! ```
//!
//! The short run that is not ignored checks every case delivers each frame once, numbered without a hole.

use std::collections::HashMap;
use std::time::Duration;

use vike_data::DataClientSink;
use vike_market_stream::queue::StreamQueueLimits;
use vike_market_stream::sink::{DataClientSinkStream, StreamSinkLimits, StreamSinkNext};
use vike_market_stream::wire::StreamDown;
use vike_marketdata::{Bar, L2BookLevel, L2BookUpdate, L2BookUpdateKind, TickQuote, TickTrade};
use vike_model::{InstrumentKey, SeriesKey, Venue};

/// Frames per measured run: enough that the session's setup is noise in the per-frame figure.
const FRAMES: usize = 100_000;
/// The writer's backlog in the `batch` cases: its `BATCH_FRAMES`.
const BATCH: usize = 64;

/// One sink call, built before the count so the measured loop moves it in and builds nothing.
enum Op {
    Quote(InstrumentKey, TickQuote),
    Trade(InstrumentKey, TickTrade),
    BookDelta(InstrumentKey, L2BookUpdate),
    Mark(InstrumentKey, f64, i64),
    Forming(SeriesKey, Bar),
    Depth(String, Vec<L2BookLevel>, Vec<L2BookLevel>, i64),
}

/// The verb of each of a symbol's frames, in turn (20: the mix in the module doc).
const MIX: [u8; 20] = *b"qtqbqmqtfqbtqdqbtmq5";

fn level(price: f64) -> L2BookLevel {
    L2BookLevel { price, qty: 0.5 }
}

/// `frames` sink calls round-robin over `names`.
fn ops(names: &[String], frames: usize) -> Vec<Op> {
    let keys: Vec<InstrumentKey> =
        names.iter().map(|n| InstrumentKey::new(Venue::Binance, n)).collect();
    let series =
        |n: &str, interval: &str| SeriesKey::from_words("binance", n, interval).expect("a series");
    let m1: Vec<SeriesKey> = names.iter().map(|n| series(n, "1m")).collect();
    let m5: Vec<SeriesKey> = names.iter().map(|n| series(n, "5m")).collect();
    (0..frames)
        .map(|i| {
            let s = i % names.len();
            let ts = 1_764_633_600_000 + i64::try_from(i).expect("a small index");
            let price = 91_234.5 + (i % 97) as f64 * 0.5;
            match MIX[(i / names.len()) % MIX.len()] {
                b'q' => {
                    Op::Quote(keys[s], vike_marketdata::test_support::quote(ts, price, price + 0.5))
                }
                b't' => Op::Trade(
                    keys[s],
                    vike_marketdata::test_support::trade(ts, price, 0.012, i % 2 == 0),
                ),
                b'b' => Op::BookDelta(
                    keys[s],
                    L2BookUpdate {
                        timestamp: ts,
                        local_timestamp: ts + 3,
                        sequence: u64::try_from(i).expect("a small index"),
                        kind: L2BookUpdateKind::Delta,
                        tick_size: 0.1,
                        bids: vec![level(price)],
                        asks: vec![level(price + 0.5)],
                        symbol: keys[s].symbol,
                    },
                ),
                b'm' => Op::Mark(keys[s], price, ts),
                b'f' => {
                    Op::Forming(m1[s], vike_marketdata::test_support::distinct_ohlc_bar(ts, 3.0))
                }
                b'5' => {
                    Op::Forming(m5[s], vike_marketdata::test_support::distinct_ohlc_bar(ts, 3.0))
                }
                _ => Op::Depth(
                    names[s].clone(),
                    vec![level(price), level(price - 0.1)],
                    vec![level(price + 0.5), level(price + 0.6)],
                    ts,
                ),
            }
        })
        .collect()
}

/// A keyed binance session with `names` subscribed and their `SubscribeOk`s already taken.
fn session(names: &[String]) -> DataClientSinkStream {
    let limits = StreamSinkLimits {
        queue: StreamQueueLimits { bytes: 1 << 22, frames: 1 << 15, control_frames: 1024 },
        max_keys: names.len(),
        max_unsolicited: 0,
    };
    let sink = DataClientSinkStream::new("binance", limits);
    for (sid, name) in (1..).zip(names) {
        let opened = sink.open_sub(name).expect("a key");
        sink.sub_ok(sid, name, opened);
    }
    while let StreamSinkNext::Frame(_) = sink.next(Duration::ZERO) {}
    sink
}

/// The pump's calls and the writer's takes: every `batch` calls, the writer takes until the queue is dry. Each take
/// is moved into `out` (reserved), so no frame is dropped inside the count.
#[inline(never)]
fn send_all(
    sink: &DataClientSinkStream,
    ops: Vec<Op>,
    batch: usize,
    out: &mut Vec<StreamSinkNext>,
) {
    let mut ops = ops.into_iter().peekable();
    while ops.peek().is_some() {
        for op in ops.by_ref().take(batch) {
            match op {
                Op::Quote(key, quote) => sink.quote(key, quote),
                Op::Trade(key, trade) => sink.trade(key, trade),
                Op::BookDelta(key, update) => sink.book_update(key, update),
                Op::Mark(key, price, ts) => sink.mark_tick(key, price, ts),
                Op::Forming(key, bar) => sink.forming_bar(key, bar),
                Op::Depth(symbol, bids, asks, ts) => {
                    sink.l2_snapshot("binance", &symbol, 0.1, bids, asks, ts);
                }
            }
        }
        loop {
            match sink.next(Duration::ZERO) {
                StreamSinkNext::Idle => break,
                taken => out.push(taken),
            }
        }
    }
}

/// Send `frames` frames of the mix over `symbols` symbols, the writer taking every `batch`; the frames written.
fn run(symbols: usize, batch: usize, frames: usize) -> Vec<StreamDown> {
    let names: Vec<String> = (0..symbols).map(|i| format!("SYM{i:04}USDT")).collect();
    let sink = session(&names);
    let ops = ops(&names, frames);
    let mut out = Vec::with_capacity(frames + 1);
    send_all(&sink, ops, batch, &mut out);
    out.into_iter()
        .map(|next| match next {
            StreamSinkNext::Frame(taken) => {
                assert!(taken.gaps.is_empty(), "a hole in an unbounded run");
                assert!(taken.name.is_some(), "a keyed session's frame without its key's name");
                taken.item.into_frame()
            }
            other => panic!("not a frame: {other:?}"),
        })
        .collect()
}

/// Every case delivers each lossless frame once, numbered from 1 without a hole per key and verb, and every
/// conflatable frame that was not superseded.
#[test]
fn every_case_delivers_each_frame_numbered_without_a_hole() {
    for (symbols, batch) in [(1, 1), (100, 1), (1, BATCH), (100, BATCH)] {
        let frames = run(symbols, batch, 4000);
        let mut next: HashMap<(u32, &str), u64> = HashMap::new();
        let mut lossless = 0;
        for frame in &frames {
            let (k, verb, sequence) = match frame {
                StreamDown::Quote { k, sequence, .. } => (*k, "quote", *sequence),
                StreamDown::Trade { k, sequence, .. } => (*k, "trade", *sequence),
                StreamDown::BookDelta { k, sequence, .. } => (*k, "book", *sequence),
                _ => continue,
            };
            lossless += 1;
            let expected = next.entry((k, verb)).or_insert(1);
            assert_eq!(sequence, *expected, "{symbols} symbols, batch {batch}: {verb} of key {k}");
            *expected += 1;
        }
        // 15 of every 20 frames are lossless.
        assert_eq!(lossless, 4000 / 20 * 15, "{symbols} symbols, batch {batch}");
        if batch == 1 {
            assert_eq!(frames.len(), 4000, "lockstep supersedes nothing");
        }
    }
}

#[test]
#[ignore = "a measurement: run under callgrind (the module doc)"]
fn lockstep_1_symbol() {
    run(1, 1, FRAMES);
}

#[test]
#[ignore = "a measurement: run under callgrind (the module doc)"]
fn lockstep_100_symbols() {
    run(100, 1, FRAMES);
}

#[test]
#[ignore = "a measurement: run under callgrind (the module doc)"]
fn batch_1_symbol() {
    run(1, BATCH, FRAMES);
}

#[test]
#[ignore = "a measurement: run under callgrind (the module doc)"]
fn batch_100_symbols() {
    run(100, BATCH, FRAMES);
}
