use super::*;
use crate::test_support::trade;

/// 2025-12-01 00:00:00 UTC in epoch milliseconds (day 20 423 since the epoch).
const MIDNIGHT: i64 = 20_423 * 86_400_000;

/// Fold `trades` one at a time, and check the batch twin agrees before answering.
fn fold(trades: &[TickTrade], n: u32, first_ordinal: i64) -> Vec<(Bar, i64)> {
    let mut f = TradeCountFold::new(n, first_ordinal);
    let streamed: Vec<(Bar, i64)> = trades.iter().filter_map(|t| f.push(t)).collect();
    let (bars, closes) = TradeCountFold::from_trades(trades, n, first_ordinal);
    let batch: Vec<(Bar, i64)> = bars.into_iter().zip(closes).collect();
    assert_eq!(streamed, batch, "streaming and batch disagree");
    streamed
}

/// `count` valid trades, one per 100 ms from `ts0`, priced 100, 101, … and sized 1, 2, ….
fn tape(ts0: i64, count: usize) -> Vec<TickTrade> {
    (0..count)
        .map(|i| trade(ts0 + 100 * i as i64, 100.0 + i as f64, 1.0 + i as f64, false))
        .collect()
}

#[test]
fn n_trades_make_a_bar_that_opens_at_the_first_and_closes_at_the_nth() {
    let bars = fold(&tape(1_000, 7), 3, 0);
    assert_eq!(bars.len(), 2, "the 7th trade opens a third bar that never closes");
    let (bar, close) = &bars[0];
    assert_eq!(bar, &Bar::ohlcv(1_000, 100.0, 102.0, 100.0, 102.0, 6.0));
    assert_eq!(*close, 1_200);
    let (bar, close) = &bars[1];
    assert_eq!(bar, &Bar::ohlcv(1_300, 103.0, 105.0, 103.0, 105.0, 15.0));
    assert_eq!(*close, 1_500);
    // High and low are the extremes, not the ends.
    let swing = [
        trade(0, 10.0, 1.0, false),
        trade(1, 12.0, 1.0, true),
        trade(2, 9.0, 1.0, false),
        trade(3, 11.0, 1.0, true),
    ];
    assert_eq!(fold(&swing, 4, 0)[0].0, Bar::ohlcv(0, 10.0, 12.0, 9.0, 11.0, 4.0));
    // `n` = 1: every trade is a bar of its own, closing at its own time.
    assert_eq!(
        fold(&tape(5, 3), 1, 0).iter().map(|(b, c)| (b.timestamp, *c)).collect::<Vec<_>>(),
        [(5, 5), (105, 105), (205, 205)]
    );
}

/// 37 trades before 00:00 UTC and 23 after make ONE 60-trade bar: no day roll, no timer.
#[test]
fn a_bar_spans_midnight_like_any_other_instant() {
    let mut trades: Vec<TickTrade> =
        (0..37).map(|i| trade(MIDNIGHT - 3_700 + 100 * i, 100.0, 1.0, false)).collect();
    trades.extend((0..23 + 60).map(|i| trade(MIDNIGHT + 100 * i, 101.0, 1.0, false)));
    let bars = fold(&trades, 60, 0);
    assert_eq!(bars.len(), 2);
    let (bar, close) = &bars[0];
    assert_eq!((bar.timestamp, bar.volume), (MIDNIGHT - 3_700, 60.0));
    assert_eq!(*close, MIDNIGHT + 2_200, "it closes on the 23rd trade after midnight");
    assert_eq!(
        bars[1].0.timestamp,
        MIDNIGHT + 2_300,
        "the 24th trade after midnight opens the next bar"
    );
}

/// A negative first ordinal cuts on the same edges `k·n` as any other: the trades from ordinal 0 on
/// make the bars a fold started at 0 makes, and those before 0 make whole bars of their own.
#[test]
fn a_negative_first_ordinal_cuts_on_the_same_edges() {
    let trades = tape(0, 12);
    // Ordinals -6 … 5 with n = 3: bars [-6, -3), [-3, 0), [0, 3), [3, 6).
    let from_minus_six = fold(&trades, 3, -6);
    assert_eq!(from_minus_six.len(), 4);
    assert_eq!(from_minus_six[2..], fold(&trades[6..], 3, 0)[..]);
    // Ordinals -5 … 6: -5 and -4 are the tail of bar [-6, -3), whose start the fold never saw.
    let from_minus_five = fold(&trades, 3, -5);
    assert_eq!(
        from_minus_five[0].0.timestamp, 200,
        "the first bar opens at ordinal -3, the third trade"
    );
    assert_eq!(from_minus_five[..], fold(&trades[2..], 3, 0)[..]);
}

/// A first ordinal off an edge skips the trades up to the next edge, so no partial bar is emitted.
#[test]
fn a_first_ordinal_off_an_edge_skips_to_the_first_edge() {
    let trades = tape(0, 150);
    // Ordinal 37 with n = 60: 23 trades finish a bar the fold never saw open; the 24th opens bar 1.
    let bars = fold(&trades, 60, 37);
    assert_eq!(bars.len(), 2);
    assert_eq!(bars[0].0.timestamp, 2_300);
    assert_eq!(bars[0].1, 100 * (23 + 59));
    assert_eq!(bars[..], fold(&trades[23..], 60, 0)[..]);
    // Too short to reach the first edge: nothing at all.
    assert!(fold(&trades[..23], 60, 37).is_empty());
}

/// 120 trades in one millisecond make two whole bars with the SAME open and the same close.
#[test]
fn a_burst_of_120_trades_in_one_millisecond_makes_two_bars() {
    let trades: Vec<TickTrade> =
        (0..120).map(|i| trade(MIDNIGHT, 100.0 + i as f64, 0.5, i % 2 == 0)).collect();
    let bars = fold(&trades, 60, 0);
    assert_eq!(bars.len(), 2);
    assert_eq!(bars[0], (Bar::ohlcv(MIDNIGHT, 100.0, 159.0, 100.0, 159.0, 30.0), MIDNIGHT));
    assert_eq!(bars[1], (Bar::ohlcv(MIDNIGHT, 160.0, 219.0, 160.0, 219.0, 30.0), MIDNIGHT));
}

/// A zero, negative or non-finite size and a non-finite price are skipped and NOT counted: the bars
/// are those of the tape without them.
#[test]
fn invalid_trades_are_skipped_and_not_counted() {
    let clean = tape(0, 9);
    let mut dirty = Vec::new();
    for (i, t) in clean.iter().enumerate() {
        dirty.push(t.clone());
        let bad = [
            trade(t.timestamp, 1.0, 0.0, false),
            trade(t.timestamp, 1.0, -1.0, false),
            trade(t.timestamp, 1.0, f64::NAN, false),
            trade(t.timestamp, 1.0, f64::INFINITY, false),
            trade(t.timestamp, f64::NAN, 1.0, false),
            trade(t.timestamp, f64::INFINITY, 1.0, false),
            trade(t.timestamp, f64::NEG_INFINITY, 1.0, false),
        ];
        dirty.push(bad[i % bad.len()].clone());
    }
    for first_ordinal in [-4, 0, 2] {
        assert_eq!(
            fold(&dirty, 3, first_ordinal),
            fold(&clean, 3, first_ordinal),
            "first ordinal {first_ordinal}"
        );
    }
}

#[test]
#[should_panic(expected = "n must be >= 1")]
fn a_count_of_zero_is_refused() {
    let _ = TradeCountFold::new(0, 0);
}
