//! "Arbitrary input never panics" harness for the PRIVATE wire readers of this module: the pricing-line reader
//! (`tick`'s `pricing_frame_stream` and `pricing_decode`, with the stateful [`StreamHealth`] the engine drives over a
//! quote stream's data), the candles fold [`fold_candles_response`] and a bars poll's frame (`bars_frame`, its cursor),
//! and the line reader the engine reads the pricing stream through (`LineStream`) fed byte noise.
//! The public decoders under them are covered in `crates/bridges/oanda/tests/decoder_never_panics.rs`;
//! the readers are not reachable from outside the crate, so they get a sibling unit file in the
//! `feed/feed_tests.rs` style, and the reader runs here as the engine wires it.
//!
//! The property is TOTALITY (no panic, no fabricated flood): a hostile line may read to nothing, but
//! it must never kill a connection thread — a dead connection is a feed that silently goes quiet.
//!
//! REGRESSION: a PRICE whose `time` was a huge NEGATIVE epoch (`"-1e300"`) decoded, under the float read this
//! crate had, to `ts == i64::MIN`, and `StreamHealth::check_freshness` (`crates/vike-bridge-core/src/stream_health.rs`)
//! then computed `now_ms - ref_timestamp` unchecked - an overflow panic in a debug / overflow-checked build
//! (a silent wrap in release). The subtraction now saturates, and the exact read
//! (`vike_utility::calendar::parse_epoch_seconds_ms`) refuses such a time.

use crate::feed::bar::{BarCursor, bars_frame, fold_candles_response};
use crate::feed::tick::{pricing_decode, pricing_frame_stream};
use proptest::prelude::*;
use serde_json::{Value, json};
use vike_bridge_core::data_client::bus::engine::DataClientBusFrame;
use vike_bridge_core::data_client::event::{BarKline, DataClientEvent};
use vike_bridge_core::json_arb::arb_noise;
use vike_bridge_core::stream_health::StreamHealth;
use vike_bridge_core::websocket_session::market::WebsocketSessionMarketStream;
use vike_bridge_core::websocket_session::user::line_stream::{LineFraming, LineStream};

/// A well-formed PRICE / HEARTBEAT line whose `time` is drawn from `time` (a regex strategy).
fn price_line(time: &'static str) -> impl Strategy<Value = String> {
    (
        time,
        "-?[0-9]{1,3}(\\.[0-9]{1,6})?",
        "-?[0-9]{1,3}(\\.[0-9]{1,6})?",
        "[0-9]{1,8}",
        prop_oneof![Just("PRICE"), Just("HEARTBEAT")],
    )
        .prop_map(|(t, bid, ask, liquidity, kind)| {
            format!(
                r#"{{"type":"{kind}","time":"{t}","instrument":"EUR_USD","bids":[{{"price":"{bid}","liquidity":{liquidity}}}],"asks":[{{"price":"{ask}","liquidity":{liquidity}}}]}}"#
            )
        })
}

/// Epoch seconds a real venue could send: up to 12 digits, optional nanosecond fraction.
const SANE_TIME: &str = "[0-9]{1,12}(\\.[0-9]{1,9})?";
/// Negative and astronomically large epoch text, which the exact read refuses or overflows on.
const HOSTILE_TIME: &str = "-?[0-9]{1,320}(\\.[0-9]{1,9})?";

/// One line off the pricing stream: well-formed frames mixed with text, noise and truncations.
fn arb_line() -> impl Strategy<Value = String> {
    prop_oneof![
        4 => price_line(SANE_TIME),
        1 => any::<String>(),
        1 => arb_noise(),
        1 => price_line(SANE_TIME).prop_map(|l| l[..l.len() / 2].to_string()),
    ]
}

fn arb_leaf() -> impl Strategy<Value = Value> {
    prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::Bool),
        any::<i64>().prop_map(Value::from),
        Just(Value::String("1e999".to_string())),
        Just(Value::String("NaN".to_string())),
        "-?[0-9]{1,30}(\\.[0-9]{1,12})?".prop_map(Value::String),
        any::<String>().prop_map(Value::String),
    ]
}

/// One `candles` element: `complete` mostly a real bool so both lanes run.
fn arb_candle() -> impl Strategy<Value = Value> {
    (
        prop_oneof![6 => any::<bool>().prop_map(Value::Bool), 1 => arb_leaf()],
        arb_leaf(),
        arb_leaf(),
        [arb_leaf(), arb_leaf(), arb_leaf(), arb_leaf()],
    )
        .prop_map(|(complete, time, volume, [o, h, l, c])| {
            json!({"complete": complete, "time": time, "volume": volume,
                   "mid": {"o": o, "h": h, "l": l, "c": c}})
        })
}

/// One pricing line as the engine reads a quote stream's: which stream it names, its quotes, and the health steps a
/// top-of-book stream with freshness takes over each (a gap's close, the data's stamp, the freshness verdict). The
/// quotes it held.
fn read_line(line: &str, health: &mut StreamHealth, now: i64) -> usize {
    let named = matches!(pricing_frame_stream(line), DataClientBusFrame::Stream(_));
    let mut quotes = 0;
    pricing_decode(line, &mut |event, _| {
        if let DataClientEvent::Quote(quote) = event {
            let _ = health.recover();
            health.observe_data(if quote.timestamp > 0 { quote.timestamp } else { now });
            let _ = health.check_freshness(now);
            quotes += 1;
        }
    });
    let _ = health.check_freshness(now);
    assert!(named || quotes == 0, "a quote from a line that names no stream: {line:?}");
    quotes
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// (c) A run of lines read into ONE `StreamHealth` at a moving clock never panics, and one line holds at most one
    /// quote, only where it names its stream.
    #[test]
    fn a_pricing_line_sequence_reads_without_a_panic(
        lines in prop::collection::vec(arb_line(), 1..8),
        steps in prop::collection::vec(0i64..400_000, 8),
        start in 0i64..2_000_000_000_000,
        threshold in prop_oneof![Just(0i64), 1i64..600_000],
    ) {
        let mut health = StreamHealth::new(threshold);
        let mut now = start;
        for (line, step) in lines.iter().zip(steps) {
            now += step;
            prop_assert!(read_line(line, &mut health, now) <= 1);
        }
    }

    /// The same read across a transport gap opening and closing between lines.
    #[test]
    fn a_pricing_line_sequence_reads_across_gaps(
        lines in prop::collection::vec(arb_line(), 1..8),
        gaps in prop::collection::vec(any::<bool>(), 8),
        start in 0i64..2_000_000_000_000,
    ) {
        let mut health = StreamHealth::new(300_000);
        let mut now = start;
        for (line, gap) in lines.iter().zip(gaps) {
            now += 1_000;
            if gap {
                let _ = health.enter_gap(now);
            }
            let _ = read_line(line, &mut health, now);
        }
    }

    /// REGRESSION, see the module doc: a hostile (negative / astronomical) `time` reaches
    /// `StreamHealth::check_freshness`.
    #[test]
    fn a_pricing_line_survives_hostile_venue_times(
        lines in prop::collection::vec(price_line(HOSTILE_TIME), 1..6),
        start in 0i64..2_000_000_000_000,
    ) {
        let mut health = StreamHealth::new(300_000);
        for line in &lines {
            let _ = read_line(line, &mut health, start);
        }
    }

    /// `fold_candles_response` is total over candle responses with hostile prices / times /
    /// completeness and an arbitrary watermark: it only ever emits bars NEWER than the watermark,
    /// never more than the response carries, and the advanced watermark is that of the last bar.
    #[test]
    fn fold_candles_response_survives_hostile_candles(
        candles in prop::collection::vec(arb_candle(), 0..6),
        last_closed_timestamp in any::<i64>(),
        free in prop_oneof![arb_leaf(), arb_candle()],
    ) {
        let n = candles.len();
        let response = json!({ "candles": candles });
        let (fresh, _forming, new_last) = fold_candles_response(&response, last_closed_timestamp);
        prop_assert!(fresh.len() <= n);
        prop_assert!(fresh.iter().all(|b| b.timestamp > last_closed_timestamp));
        prop_assert_eq!(new_last, fresh.last().map_or(last_closed_timestamp, |b| b.timestamp));
        let _ = fold_candles_response(&free, last_closed_timestamp);
    }

    /// A run of hostile poll answers read through ONE bars cursor, each after a failed poll or not, never panics: the
    /// first answer emits no close, a later one no more closed bars than it carries and only past the cursor, and each
    /// at most one forming bar. A fill comes only after a failed poll: one, never empty, ahead of the one live close.
    #[test]
    fn a_bars_poll_sequence_reads_without_a_panic(
        answers in prop::collection::vec(
            (prop::collection::vec(arb_candle(), 0..6), any::<bool>()),
            1..5,
        ),
    ) {
        let cursor = BarCursor::default();
        for (n, (candles, missed)) in answers.into_iter().enumerate() {
            let carried = candles.len();
            let before = cursor.last();
            // Each fill as its bars' times and how many closes came before it.
            let (mut closes, mut fills, mut forming) = (Vec::new(), Vec::new(), 0);
            let body = json!({ "candles": candles });
            bars_frame(&cursor, None, missed, &body, &mut |event, _| match event {
                DataClientEvent::Bar(BarKline { bar, closed: true }) => closes.push(bar.timestamp),
                DataClientEvent::Bar(BarKline { closed: false, .. }) => forming += 1,
                DataClientEvent::BarFill(bars) => {
                    let times: Vec<i64> = bars.iter().map(|b| b.timestamp).collect();
                    fills.push((times, closes.len()));
                }
                _ => {}
            });
            if n == 0 || before.is_none() {
                prop_assert!(closes.is_empty(), "a first answer re-emits no seeded close");
                prop_assert!(fills.is_empty(), "and fills nothing");
            }
            let filled: Vec<i64> = fills.iter().flat_map(|(times, _)| times.clone()).collect();
            prop_assert!(closes.len() + filled.len() <= carried && forming <= 1);
            prop_assert!(closes.iter().chain(&filled).all(|ts| before.is_none_or(|last| *ts > last)));
            match fills.as_slice() {
                [] => prop_assert!(!missed || closes.len() <= 1, "closes past a failed poll"),
                [(times, closes_before)] => {
                    prop_assert!(missed && !times.is_empty(), "no failed poll, or an empty fill");
                    prop_assert!(*closes_before == 0 && closes.len() == 1, "the fill, then one close");
                }
                more => prop_assert!(false, "{} fills from one answer", more.len()),
            }
        }
    }

    /// The line reader the engine reads the pricing stream through, fed byte noise and well-formed lines over a run of
    /// bodies, with the quote reader riding every frame the way the engine wires it: never a panic, every body ends in a
    /// close (never a frame from nothing), never more quotes than frames.
    #[test]
    fn the_line_reader_survives_byte_noise_bodies(
        bodies in prop::collection::vec(
            prop_oneof![
                prop::collection::vec(any::<u8>(), 0..300),
                prop::collection::vec(arb_line(), 0..6).prop_map(|ls| ls.join("\n").into_bytes()),
            ],
            1..4,
        ),
    ) {
        let mut health = StreamHealth::new(300_000);
        let (mut frames, mut quotes) = (0usize, 0usize);
        for body in bodies {
            let most = body.len() + 1;
            let body = std::io::Cursor::new(body);
            let mut lines = LineStream::new(body, LineFraming::NewlineDelimitedJson);
            let mut reads = 0;
            while let Ok(frame) = lines.read_frame() {
                frames += 1;
                reads += 1;
                prop_assert!(reads <= most, "{reads} frames from a body of {most} bytes");
                quotes += read_line(&frame, &mut health, 1_700_000_000_000);
            }
        }
        prop_assert!(quotes <= frames, "{quotes} quotes from {frames} frames");
    }
}
