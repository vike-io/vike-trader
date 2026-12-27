use super::*;

const HOUR: i64 = 3_600_000;

/// A settlement venue's points are the charges, mark and all; a continuous venue's hour is cut into
/// sixty one-minute slices ending at the point, the rate shared out and the mark kept.
#[test]
fn the_charges_follow_the_venues_accrual() {
    let points = [(8 * HOUR, 0.0003, Some(76_000.0)), (16 * HOUR, -0.0001, None)];
    let settled = funding_charges(&points, FundingAccrual::of_venue("binance"));
    assert_eq!(
        settled,
        vec![
            FundingRatePoint {
                timestamp_ms: 8 * HOUR,
                rate: 0.0003,
                premium: None,
                mark: Some(76_000.0)
            },
            FundingRatePoint { timestamp_ms: 16 * HOUR, rate: -0.0001, premium: None, mark: None },
        ]
    );
    let accrual = FundingAccrual::of_venue("deribit");
    assert_eq!(accrual, FundingAccrual::Continuous { period_ms: HOUR });
    let sliced = funding_charges(&[(HOUR, 0.0006, Some(2_000.0))], accrual);
    assert_eq!(sliced.len(), 60);
    assert_eq!(
        (sliced[0].timestamp_ms, sliced[59].timestamp_ms),
        (ACCRUAL_SLICE_MS, HOUR),
        "the hour ENDING at the point"
    );
    assert!(sliced.iter().all(|c| c.rate == 0.0006 / 60.0 && c.mark == Some(2_000.0)));
    for venue in ["bybit", "okx", "hyperliquid", "aster"] {
        assert_eq!(FundingAccrual::of_venue(venue), FundingAccrual::AtSettlement, "{venue}");
    }
}

/// The yardstick is the series' own spacing around a point: a symbol on 1h is held to 1h, one on 8h
/// to 8h, and one re-cadenced from 8h to 4h has no hole at the change.
#[test]
fn a_gap_is_judged_against_the_series_own_spacing() {
    let hourly: Vec<i64> = (0..10).map(|h| h * HOUR).collect();
    assert!(funding_gaps("BTC", &hourly, 0, 9 * HOUR).is_empty());
    let mut holed = hourly.clone();
    holed.retain(|&t| t != 4 * HOUR && t != 5 * HOUR);
    let lines = funding_gaps("BTC", &holed, 0, 9 * HOUR);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].words.contains("1 gap(s)") && lines[0].words.contains("3.0h"), "{}", lines[0]);
    assert!(lines[0].note.is_some(), "the line keeps its id");
    // 8h settlements are not a hole at 8h apart, and a re-cadence DOWN (8h then 4h) is none either.
    let mixed = [0, 8 * HOUR, 16 * HOUR, 20 * HOUR, 24 * HOUR, 28 * HOUR];
    assert!(funding_gaps("ETH", &mixed, 0, 28 * HOUR).is_empty());
    // A series that starts or ends far inside the run says so.
    let edges = funding_gaps("ETH", &[10 * HOUR, 11 * HOUR, 12 * HOUR], 0, 20 * HOUR);
    assert_eq!(edges.len(), 2, "{edges:?}");
    assert!(funding_gaps("ETH", &[HOUR], 0, 20 * HOUR).is_empty(), "one point: no spacing");
}

/// **A spacing of exactly one and a half times the wider spacing around it is no hole, a millisecond more
/// is one**, at an edge as inside: the rule the live catch-up judges a restart by too (the same spacings
/// as `crates/vike-core/src/runtime/tests/paper_funding.rs`'s
/// `a_gap_of_exactly_one_and_a_half_spacings_is_no_hole`).
#[test]
fn a_gap_of_exactly_one_and_a_half_spacings_is_no_hole() {
    for (wide, holes) in [(12 * HOUR, 0), (12 * HOUR + 1, 1)] {
        let ts = [0, 8 * HOUR, 16 * HOUR, 16 * HOUR + wide, 24 * HOUR + wide];
        assert_eq!(funding_gaps("BTC", &ts, 0, ts[4]).len(), holes, "inside, {wide} ms");
        let late = [wide, wide + 8 * HOUR, wide + 16 * HOUR];
        assert_eq!(funding_gaps("BTC", &late, 0, late[2]).len(), holes, "at the start, {wide} ms");
    }
}
