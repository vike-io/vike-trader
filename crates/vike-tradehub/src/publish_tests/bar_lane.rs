//! The bar lane: every series the node holds is published, mounted series first, bounded in both dimensions.

use super::*;

// -----------------------------------------------------------------------------------------
// The bar lane (`project_bar_series`). ⚠ Until these landed, NOTHING in this workspace built a
// `CoreSnapshot` carrying bars and asserted what the projection emits: the only other
// `BarSeriesWire` sites are client-side hand-built round-trips, which never reach this filter.
// That is exactly how a structurally empty bar lane shipped with every test green.
// -----------------------------------------------------------------------------------------

/// ⚠ **THE LIVE CONFIGURATION, and the case nothing covered.** The daemon mounts bybit;
/// `vike_tradehub_core::assemble_runtime` makes its hardcoded binance paper engine the PRIMARY, so
/// `CoreSnapshot::venue` reads `"binance"` while the only series the core's bar cache holds is
/// the bybit feed's. The old projection compared the two and published `bars: []` — every
/// frame, forever, on a daemon that was otherwise healthy and publishing ~38 snapshots/second.
#[test]
fn a_bybit_mount_under_a_binance_primary_publishes_its_bars() {
    // `empty`'s arguments ARE the primary engine's (venue, symbol) — the untraded binance one.
    let mut snap =
        CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
    snap.mounts = vec![mount_row("bybit", "BTCUSDT", "1m")].into();
    snap.bars.insert(
        series_key("bybit", "BTCUSDT", "1m"),
        series(
            vec![flat_bar_unit_volume(1, 100.0), flat_bar_unit_volume(2, 101.0)],
            Some(flat_bar_unit_volume(3, 102.0)),
        ),
    );

    let wire = project(&snap, None, &[]);
    assert_eq!(
        wire.venue,
        vike_model::Named::Known(Venue::Binance),
        "the primary-mirroring scalars are untouched by the fix"
    );
    assert_eq!(
        wire.bars.len(),
        1,
        "the MOUNTED series must be published — this is the whole defect: a bybit-mounted, \
             binance-primary daemon published an empty bar lane"
    );
    let s = &wire.bars[0];
    assert_eq!(
        (s.venue.get(), s.symbol.as_str(), s.interval.get()),
        (Some(Venue::Bybit), "BTCUSDT", Some(vike_marketdata::test_support::bar_interval("1m")))
    );
    assert_eq!(s.closed.len(), 2);
    assert_eq!(
        s.forming.as_ref().expect("the forming candle rides along").c.to_bits(),
        102.0_f64.to_bits()
    );
}

/// A MULTI-mount daemon publishes EVERY series it holds, not one. This is the half that a
/// "filter to `mounts[0]`" repair would have left broken — it would have made the live box work
/// and kept the defect one mount later.
#[test]
fn every_mounted_series_is_published_not_just_one() {
    let mut snap =
        CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
    snap.mounts =
        vec![mount_row("bybit", "BTCUSDT", "1m"), mount_row("okx", "BTC-USDT", "5m")].into();
    snap.bars.insert(
        series_key("bybit", "BTCUSDT", "1m"),
        series(vec![flat_bar_unit_volume(1, 1.0)], None),
    );
    snap.bars.insert(
        series_key("okx", "BTC-USDT", "5m"),
        series(vec![flat_bar_unit_volume(1, 2.0)], None),
    );

    let wire = project(&snap, None, &[]);
    let mut got: Vec<(String, &str)> =
        wire.bars.iter().map(|s| (s.venue.to_string(), s.symbol.as_str())).collect();
    got.sort_unstable();
    assert_eq!(got, vec![("bybit".to_string(), "BTCUSDT"), ("okx".to_string(), "BTC-USDT")]);
}

/// `mounts` ORDERS the frame, it never FILTERS it: a core with feeds and no strategy mount
/// still publishes its bars. A mount-gated projection would be the same empty chart wearing a
/// new argument.
#[test]
fn a_mount_less_core_still_publishes_its_bars() {
    let mut snap =
        CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
    snap.bars.insert(
        series_key("bybit", "BTCUSDT", "1m"),
        series(vec![flat_bar_unit_volume(1, 1.0)], None),
    );
    assert!(snap.mounts.is_empty(), "no mount rows at all");
    assert_eq!(project(&snap, None, &[]).bars.len(), 1);
}

/// The frame is bounded in BOTH dimensions, and a truncated one keeps the MOUNTED series. The
/// cap replaces the bounding the removed venue filter was doing by accident; the mounted-first
/// ordering is what makes a truncated frame still the useful one. Every unmounted series is
/// inserted FIRST here, so insertion order alone would have evicted the traded one.
#[test]
fn the_series_cap_bounds_the_frame_and_keeps_the_mounted_series_first() {
    let mut snap =
        CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
    for i in 0..(MAX_BAR_SERIES + 4) {
        snap.bars.insert(
            series_key("binance", &format!("ALT{i}"), "1m"),
            series(vec![flat_bar_unit_volume(1, 1.0)], None),
        );
    }
    snap.mounts = vec![mount_row("bybit", "BTCUSDT", "1m")].into();
    snap.bars.insert(
        series_key("bybit", "BTCUSDT", "1m"),
        series(vec![flat_bar_unit_volume(1, 9.0)], None),
    );

    let wire = project(&snap, None, &[]);
    assert_eq!(wire.bars.len(), MAX_BAR_SERIES, "the frame carries at most the series cap");
    assert_eq!(
        (wire.bars[0].venue.get(), wire.bars[0].symbol.as_str()),
        (Some(Venue::Bybit), "BTCUSDT"),
        "the mounted series sorts FIRST, so a capped frame still carries what is traded"
    );
}

/// Each series is still tail-sliced to [`CHART_BARS_CAP`] — the per-series bound is unchanged
/// by the filter's removal, and it keeps the TAIL (the recent candles), not the head.
#[test]
fn each_series_is_tail_sliced_to_the_chart_bars_cap() {
    let mut snap =
        CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
    let bars: Vec<Bar> =
        (0..(CHART_BARS_CAP as i64 + 10)).map(|i| flat_bar_unit_volume(i, i as f64)).collect();
    snap.bars.insert(series_key("bybit", "BTCUSDT", "1m"), series(bars, None));

    let wire = project(&snap, None, &[]);
    assert_eq!(wire.bars[0].closed.len(), CHART_BARS_CAP);
    assert_eq!(wire.bars[0].closed[0].timestamp, 10, "the TAIL survives, not the head");
}
