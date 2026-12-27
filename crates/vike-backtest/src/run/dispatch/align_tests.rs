//! `refuse_ragged_series`: the store-free guard against ragged or misaligned multi-symbol series.

use super::*;
use vike_marketdata::Bar;

// `Bar` derives no `Default` — a full struct literal stands in for the brief's
// `Bar::default()` sketch; only `ts` varies across callers here.
fn bar(ts: i64) -> Bar {
    vike_marketdata::test_support::flat_bar_zero_volume(ts, 1.0)
}

#[test]
fn a_ragged_universe_is_named_not_panicked() {
    let loaded = vec![
        ("BTCUSDT".to_string(), vec![bar(0), bar(60_000), bar(120_000)]),
        ("PEPEUSDT".to_string(), vec![bar(60_000), bar(120_000)]),
    ];
    let err = refuse_ragged_series(&loaded).unwrap_err();
    match err {
        HarnessError::Data(m) => {
            assert!(m.contains("BTCUSDT"), "names the long series: {m}");
            assert!(m.contains("PEPEUSDT"), "names the short series: {m}");
            assert!(m.contains('3') && m.contains('2'), "names both lengths: {m}");
        }
        other => panic!("expected a data error, got {other:?}"),
    }
}

/// One length is not one clock: BTC lacks 10:00 and ETH lacks 11:00, so both hold three bars, and
/// stepping by index would fold ETH's 10:00 bar into BTC's 11:00 step. Refused at the first index
/// whose two bars open at two instants.
#[test]
fn equal_lengths_with_holes_at_different_times_are_refused_by_index() {
    const H: i64 = 3_600_000;
    let loaded = vec![
        ("BTCUSDT".to_string(), vec![bar(9 * H), bar(11 * H), bar(12 * H)]),
        ("ETHUSDT".to_string(), vec![bar(9 * H), bar(10 * H), bar(12 * H)]),
    ];
    let refusal = match refuse_ragged_series(&loaded) {
        Err(HarnessError::Validation(refusal)) => refusal,
        other => panic!("expected a refusal, got {other:?}"),
    };
    assert_eq!(
        *refusal,
        RefusalBacktestProfile::DataSeriesMisaligned {
            index: 1,
            first: "BTCUSDT".to_string(),
            first_ts: 11 * H,
            other: "ETHUSDT".to_string(),
            other_ts: 10 * H,
        }
    );
}

#[test]
fn an_aligned_universe_passes() {
    let loaded = vec![
        ("BTCUSDT".to_string(), vec![bar(0), bar(60_000)]),
        ("ETHUSDT".to_string(), vec![bar(0), bar(60_000)]),
    ];
    assert!(refuse_ragged_series(&loaded).is_ok());
}

/// A single-symbol run can never be ragged, and must not pay for the check's message.
#[test]
fn one_series_is_always_aligned() {
    let loaded = vec![("BTCUSDT".to_string(), vec![bar(0)])];
    assert!(refuse_ragged_series(&loaded).is_ok());
}

/// Zero series is the empty-slice case someone else owns; this guard must not claim it.
#[test]
fn no_series_is_not_this_guards_failure() {
    let loaded: Vec<(String, Vec<Bar>)> = Vec::new();
    assert!(refuse_ragged_series(&loaded).is_ok());
}
