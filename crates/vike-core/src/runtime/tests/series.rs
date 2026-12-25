//! `CoreSeries` (`runtime/series.rs`): whatever mix of appends, re-closes, seeds and held lends, the history is
//! what a plain vector of the same writes holds, and no lend ever sees a write made after it was taken.

use vike_marketdata::Bar;

use super::series::{BarHistory, CoreSeries};

fn bar(ts: i64, close: f64) -> Bar {
    Bar::ohlcv(ts, close, close, close, close, 1.0)
}

/// 4 000 writes drawn by an LCG, the lends held as a snapshot holds one (the newest few, the oldest dropped
/// first) or dropped at once as a strategy step's are: the spare is caught up, skipped while held, and copied
/// around, and every view stays what it was.
#[test]
fn the_history_and_every_lend_hold_exactly_their_writes() {
    let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut draw = move |n: u64| {
        state =
            state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (state >> 33) % n
    };
    let mut series =
        CoreSeries::new(vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"));
    let mut model: Vec<Bar> = Vec::new();
    let mut held: Vec<(BarHistory, Vec<Bar>)> = Vec::new();
    let mut ts = 0;
    for step in 0..4_000 {
        match draw(20) {
            0 => {
                let bars: Vec<Bar> = (0..draw(5)).map(|k| bar(k as i64, -1.0)).collect();
                ts = bars.len() as i64;
                model.clone_from(&bars);
                series.seed(bars);
            }
            1..=3 if !model.is_empty() => {
                let last = bar(ts - 1, step as f64);
                *model.last_mut().expect("not empty") = last.clone();
                series.replace_last(last);
            }
            4..=7 => {
                held.push((series.closed.clone(), model.clone()));
                if held.len() > 1 + draw(3) as usize {
                    held.remove(0);
                }
            }
            _ => {
                let next = bar(ts, step as f64);
                ts += 1;
                model.push(next.clone());
                series.push(next);
            }
        }
        assert_eq!(series.closed.as_slice(), model.as_slice(), "step {step}: the history");
        for (k, (lend, then)) in held.iter().enumerate() {
            assert_eq!(
                lend.as_slice(),
                then.as_slice(),
                "step {step}: lend {k} moved under its holder"
            );
        }
    }
}

/// The bar after a publish moves onto the SPARE, the buffer the publish before held, caught up by the bar it
/// missed: no copy of the history once the older publish is let go.
#[test]
fn the_bar_after_a_publish_reuses_the_buffer_the_one_before_held() {
    let mut series =
        CoreSeries::new(vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"));
    let mut seeded = Vec::with_capacity(64);
    seeded.extend((0..4).map(|k| bar(k, 1.0)));
    series.seed(seeded);
    let first = series.closed.clone(); // publish 1 holds the buffer
    let held = first.as_slice().as_ptr();
    series.push(bar(4, 1.0)); // no spare yet: a copy, and publish 1's buffer becomes the spare
    let second = series.closed.clone(); // publish 2
    drop(first); // publish 1 is let go
    series.push(bar(5, 1.0)); // onto the spare, caught up by bar 4
    assert_eq!(series.closed.as_slice().as_ptr(), held, "the spare, not a copy");
    assert_eq!(series.closed.as_slice(), &(0..6).map(|k| bar(k, 1.0)).collect::<Vec<_>>()[..]);
    assert_eq!(second.len(), 5, "publish 2 keeps what it held");
}

/// A series filed over a source closes its bars in place, and a bar message filed onto it afterwards leaves the
/// source untouched: the history goes on as its own vector.
#[test]
fn a_stepped_history_leaves_its_source_untouched() {
    let source = std::sync::Arc::new(vec![bar(0, 1.0), bar(1, 2.0), bar(2, 3.0)]);
    let mut series =
        CoreSeries::new(vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"));
    series.closed = BarHistory::over(std::sync::Arc::clone(&source));
    assert!(series.closed.is_empty());
    series.closed.advance();
    series.closed.advance();
    assert_eq!(series.closed.as_slice(), &source[..2]);
    assert_eq!(series.closed.upcoming(), Some(&source[2]));
    assert_eq!(
        *series.closed.published(),
        source[..2].to_vec(),
        "a part of a source publishes as a copy"
    );
    series.push(bar(9, 9.0));
    assert_eq!(series.closed.as_slice(), &[bar(0, 1.0), bar(1, 2.0), bar(9, 9.0)]);
    assert_eq!(series.closed.upcoming(), None, "the history left its source");
    assert_eq!(
        source.as_slice(),
        &[bar(0, 1.0), bar(1, 2.0), bar(2, 3.0)],
        "the source is the caller's"
    );
}

/// A series' three words, typed again where they arrive, find the series the bar map filed under the same words, and
/// only it: the key hashes and compares its `Venue`, its interned symbol and its `BarInterval` (no text), so another
/// interval or another venue finds nothing; a venue word this build does not know, and an interval word no
/// `BarInterval` reads (a name shifted between two fields, an empty one), are refused at the door, never filed.
#[test]
fn typed_names_find_exactly_their_series() {
    use vike_model::{RefusalSeriesKey, SeriesKey};

    let mut bars: indexmap::IndexMap<
        SeriesKey,
        (),
        std::hash::BuildHasherDefault<vike_marketdata::WordHash>,
    > = indexmap::IndexMap::default();
    let words = [
        ("sim", "BTCUSDT", "1h"),
        ("sim", "BTCUSDT", "1m"),
        ("binance", "ETHUSDT", "1h"),
        ("user", "bc", "1h"),
        ("hyperliquid", "SYMBOL/QUOTE:SETTLE-LONGER-THAN-A-WORD", "15m"),
    ];
    for (venue, symbol, interval) in words {
        bars.insert(SeriesKey::from_words(venue, symbol, interval).expect("roster words"), ());
    }
    for (id, (venue, symbol, interval)) in words.into_iter().enumerate() {
        let key = SeriesKey::from_words(venue, symbol, interval).expect("roster words");
        assert_eq!(bars.get_index_of(&key), Some(id), "{venue} {symbol} {interval}");
    }
    for (venue, symbol, interval) in [("sim", "BTCUSDT", "4h"), ("bybit", "ETHUSDT", "1h")] {
        let key = SeriesKey::from_words(venue, symbol, interval).expect("roster words");
        assert_eq!(bars.get_index_of(&key), None, "{venue} {symbol} {interval}");
    }
    for (venue, symbol, interval) in [("sim", "BTCUSDT1", "h"), ("sim", "", "")] {
        let refused = SeriesKey::from_words(venue, symbol, interval).expect_err("no bar interval");
        assert!(
            matches!(&refused, RefusalSeriesKey::UnknownInterval { interval: word, .. } if word == interval),
            "{refused:?}"
        );
    }
    let refused =
        SeriesKey::from_words("paper", "BTCUSDT", "1h").expect_err("no venue is called `paper`");
    assert!(
        matches!(
            &refused,
            RefusalSeriesKey::UnknownVenue { venue, known, .. }
                if venue == "paper" && known.split(", ").any(|word| word == "binance")
        ),
        "{refused:?}"
    );
}
