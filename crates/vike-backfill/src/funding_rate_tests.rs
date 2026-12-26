use super::*;
use crate::test_support::store;
use vike_marketdata::interval::BarInterval;
use vike_model::{SeriesOrigin, Venue};

/// The fake source's venue: a real origin, as the ingest refuses any other word.
const VENUE: SeriesOrigin = SeriesOrigin::venue(Venue::Hyperliquid);

// --- map + key ---
// (The registry test that stood here went with `source_by_name`/`SOURCES`: the funding roster is
// the gatewayhub's `FUNDING_SOURCES` now (the datahub folds the client's copy of its order), pinned by
// `crates/vike-datahub/tests/backfill_serve/backfill_roundtrip.rs`'s
// `the_real_table_serves_funding_for_exactly_its_funding_sources` — docs/decisions/0094.)

/// One point → one row: the rate, the published price and the premium, open interest left to the panel.
#[test]
fn a_point_becomes_one_row_with_its_rate_mark_and_premium() {
    let row = point_to_perp_metric(&FundingRatePoint {
        timestamp_ms: 1_699_999_200_000,
        rate: 0.0001,
        premium: Some(0.0002),
        mark: Some(76_038.8),
    });
    assert_eq!(
        row,
        PerpMetric {
            ts: 1_699_999_200_000,
            funding_rate: Some(0.0001),
            mark: Some(76_038.8),
            premium: Some(0.0002),
            open_interest: None,
        }
    );
}

/// ⚠ A ZERO premium is a REAL observation (the perp at its oracle) and is kept; an absent one stays
/// absent, never a zero. A price that is not positive is no price.
#[test]
fn a_zero_premium_is_kept_and_an_absent_one_or_a_non_positive_mark_is_none() {
    let p = |premium, mark| FundingRatePoint { timestamp_ms: 0, rate: 0.0001, premium, mark };
    let with = point_to_perp_metric(&p(Some(0.0), Some(0.0)));
    assert_eq!(with.premium.map(f64::to_bits), Some(0.0_f64.to_bits()));
    assert_eq!(with.mark, None, "a zero price is no price");
    assert_eq!(point_to_perp_metric(&p(None, None)).premium, None);
}

#[test]
fn commit_key_has_venue_symbol_and_window() {
    assert_eq!(
        funding_rate_commit_key("binance", "BTCUSDT", 1000, 2000),
        "funding_rate:binance:BTCUSDT:1000-2000"
    );
}

/// ⚠ The stamp jitter that made every stored hour UNMATCHABLE, pinned with the observed values:
/// Hyperliquid stamps funding at `…000006`/`…000030` — milliseconds past the hour — while price bars
/// sit exactly on it (measured: the ported cohort study ran with `funding_z_24h`/`premium_z_24h`
/// all-NaN and nothing said so).
#[test]
fn a_jittered_stamp_floors_onto_its_nominal_hour() {
    let p = FundingRatePoint {
        timestamp_ms: 1_775_538_000_006,
        rate: 6.365e-7,
        premium: Some(-4.949083e-4),
        mark: None,
    };
    assert_eq!(point_to_perp_metric(&p).ts, 1_775_538_000_000);
}

// --- the ingest, observed on the store ---
//
// `backfill_funding_rate` itself, which is what the datahub's funding lane runs, driven with a FAKE
// source over a temp store — the venue is the only thing missing. Every test gets its own store: a
// shared one would turn a second call into a commit-key no-op for the wrong reason.

/// A source that answers every window with the same fixed points and touches no network.
struct FixedFunding(Vec<FundingRatePoint>);

impl FundingRateSource for FixedFunding {
    fn venue(&self) -> &str {
        VENUE.word()
    }

    fn fetch(
        &self,
        _symbol: &str,
        _start_ms: i64,
        _end_ms: i64,
    ) -> Result<Vec<FundingRatePoint>, vike_data::source::SourceError> {
        Ok(self.0.clone())
    }
}

/// An on-the-hour stamp, so [`floor_to_hour`] leaves every point where it is and the read-back
/// compares exactly.
const T0: i64 = 1_699_999_200_000;

/// Two consecutive points: one carrying a premium (Hyperliquid's shape), one without (Binance's).
fn two_points() -> Vec<FundingRatePoint> {
    vec![
        FundingRatePoint { timestamp_ms: T0, rate: 0.0001, premium: Some(-0.00025), mark: None },
        FundingRatePoint { timestamp_ms: T0 + HOUR_MS, rate: -0.00005, premium: None, mark: None },
    ]
}

fn stored(hist: &HistoryStoreDataFusion) -> Vec<PerpMetric> {
    hist.scan_perp_metrics(VENUE, "BTC", vike_data::TimestampRange::all()).unwrap()
}

/// **One fetch writes one `perp_metrics` row per point and NO bar**: each row its point's rate and,
/// where the venue gave one, its premium. A second identical call writes nothing: the window key was spent.
#[test]
fn the_ingest_writes_one_perp_metrics_row_per_point_and_no_bar() {
    let (_d, hist) = store();
    let source = FixedFunding(two_points());

    assert_eq!(backfill_funding_rate(&hist, &source, "BTC", T0, T0 + HOUR_MS).unwrap(), 2);
    assert_eq!(stored(&hist), two_points().iter().map(point_to_perp_metric).collect::<Vec<_>>());
    assert!(
        hist.load_bars(VENUE, "BTC", BarInterval::Funding, vike_data::TimestampRange::all())
            .unwrap()
            .is_empty(),
        "no funding bar is written any more (decision 0328)"
    );

    assert_eq!(
        backfill_funding_rate(&hist, &source, "BTC", T0, T0 + HOUR_MS).unwrap(),
        0,
        "a re-run of the same window is a no-op: the commit key is spent"
    );
    assert_eq!(stored(&hist).len(), 2, "and nothing was appended twice");
}

/// **An OVERLAPPING window writes only the settlements the series does not hold**: one rate per
/// settlement hour across windows (the store dedups by commit key and never by row, so a second window's
/// fresh key would otherwise store the shared hour twice), a jittered stamp of a held hour included; an
/// hour holding only another producer's row (the panel's open interest) is not held.
#[test]
fn an_overlapping_window_writes_only_the_settlements_the_series_does_not_hold() {
    let (_d, hist) = store();
    backfill_funding_rate(&hist, &FixedFunding(two_points()), "BTC", T0, T0 + HOUR_MS).unwrap();
    let oi =
        PerpMetric { ts: T0 + 2 * HOUR_MS, open_interest: Some(27_788.4), ..PerpMetric::default() };
    hist.append_perp_metrics(VENUE, "BTC", &[oi], Some("perp_panel:x")).unwrap();
    let wider = FixedFunding(vec![
        FundingRatePoint {
            timestamp_ms: T0 + HOUR_MS + 7,
            rate: -0.00005,
            premium: None,
            mark: None,
        },
        FundingRatePoint {
            timestamp_ms: T0 + 2 * HOUR_MS,
            rate: 0.0002,
            premium: None,
            mark: None,
        },
    ]);
    let written =
        backfill_funding_rate(&hist, &wider, "BTC", T0 + HOUR_MS, T0 + 2 * HOUR_MS).unwrap();
    assert_eq!(written, 1, "only the hour the series held no rate for");
    let rates = vike_data::perp_metrics_log::funding_rows(&stored(&hist));
    let times: Vec<i64> = rates.iter().map(|r| r.ts).collect();
    assert_eq!(times, vec![T0, T0 + HOUR_MS, T0 + 2 * HOUR_MS], "one rate per settlement");
    assert_eq!(rates[2].open_interest, Some(27_788.4), "the panel's row merges into its hour");
}

/// An EMPTY fetch writes nothing and spends no key, so a later non-empty fetch of the SAME window
/// still writes — the promise [`backfill_funding_rate`]'s doc makes ("an empty fetch is NOT
/// committed, so a later re-run still retries it").
#[test]
fn an_empty_fetch_writes_nothing_and_leaves_the_window_retryable() {
    let (_d, hist) = store();

    let empty =
        backfill_funding_rate(&hist, &FixedFunding(Vec::new()), "BTC", T0, T0 + HOUR_MS).unwrap();
    assert_eq!(empty, 0);
    assert!(stored(&hist).is_empty(), "an empty fetch writes no row");

    let later =
        backfill_funding_rate(&hist, &FixedFunding(two_points()), "BTC", T0, T0 + HOUR_MS).unwrap();
    assert_eq!(
        later, 2,
        "the empty fetch spent the window's commit key, so the retry wrote nothing"
    );
}
