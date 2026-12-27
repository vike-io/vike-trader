//! Store-backed gates for the mark-to-market read (`mtm_curve_from_store`), over the shared
//! `vike_data::HistoryStoreMemory` double (`vike-data`'s `test-support`, which this crate's
//! dev-dependency turns on), seeded through `append_bars` keyed exactly as the code under test reads it:
//! fold a synthetic fill stream against a seeded bar store and check the reconstructed mark-to-market
//! equity/exposure, including a sample with no as-of price (the missing-price gap is FLAGGED, not
//! dropped).
//!
//! These were vike-backend's integration test `tests/mtm_store.rs` (from `vike-report` before
//! 2026-10-11) and moved here with the body on 2026-11-17. The stored-`TOTAL` tests left with
//! `default_equity_curve` on 2026-11-18.

use super::mtm_curve_from_store;
use vike_analytics::{MarkToMarketRuntimeStatistics, mtm_equity_curve};
use vike_data::{HistoryStore, HistoryStoreMemory};
use vike_marketdata::Bar;
use vike_marketdata::interval::{BarInterval, TimeUnit};
use vike_model::events::{FillEvent, PositionSide, TradeId};
use vike_model::{SeriesOrigin, Venue};

/// A `HistoryStoreMemory` holding `bars` for `(venue, symbol)` at the `1m` interval every test reads.
fn seeded(venue: SeriesOrigin, symbol: &str, bars: Vec<Bar>) -> HistoryStoreMemory {
    let store = HistoryStoreMemory::new();
    store
        .append_bars(
            venue,
            symbol,
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            &bars,
            None,
        )
        .expect("HistoryStoreMemory accepts the seed bars");
    store
}

fn fill(side: i32, qty: f64, px: f64, ts: i64) -> FillEvent {
    FillEvent {
        // minted here, not read off a wire — same `t<ts>` bytes as before
        trade_id: TradeId::prefixed("t", ts),
        order_client_id: Default::default(),
        venue: vike_model::Venue::Binance,
        symbol: "BTCUSDT".into(),
        side,
        last_qty: qty,
        last_price: px,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: "taker".into(),
        timestamp: ts,
        mark_price: Some(px),
        position_side: PositionSide::Both,
    }
}

use vike_marketdata::test_support::flat_bar_zero_volume;

#[test]
fn mtm_curve_from_store_reconstructs_marked_equity() {
    // A long round-trip; the bar closes rise 100 -> 110 -> 120 across the hold.
    let store = seeded(
        SeriesOrigin::venue(Venue::Binance),
        "BTCUSDT",
        vec![
            flat_bar_zero_volume(1000, 100.0),
            flat_bar_zero_volume(2000, 110.0),
            flat_bar_zero_volume(3000, 120.0),
            flat_bar_zero_volume(4000, 120.0),
        ],
    );
    let fills = vec![fill(1, 1.0, 100.0, 1000), fill(-1, 1.0, 120.0, 3000)];
    let points = mtm_curve_from_store(
        &store,
        &fills,
        1_000.0,
        SeriesOrigin::venue(Venue::Binance),
        BarInterval::Time { count: 1, unit: TimeUnit::Minute },
    )
    .expect("mtm");

    // Sample grid = union of the fill timestamps {1000,3000} and the bars inside the fill window
    // [1000,3000] = {1000,2000,3000}; the 4000 bar is outside the window, so it is not a mark.
    let (eq, ts) = mtm_equity_curve(&points);
    assert_eq!(ts, vec![1000, 2000, 3000]);
    // 1000: flat @ mark 100. 2000: long marked at 110 -> +10. 3000: closed +20, flat.
    assert_eq!(eq, vec![1_000.0, 1_010.0, 1_020.0]);
    assert!(points.iter().all(|p| p.missing_prices == 0), "every sample is priced");

    let rs = MarkToMarketRuntimeStatistics::from_points(&points);
    assert_eq!(rs.traded_notional, 220.0, "|1|*100 + |1|*120");
    assert_eq!(rs.peak_margin_used, 110.0, "peak gross notional is the 110 mark at ts 2000");
}

#[test]
fn store_flags_missing_price_before_first_bar() {
    // The buy lands at ts 500, BEFORE the first bar (1000) — so the ts-500 sample has no as-of
    // price for the open position: it must be FLAGGED missing, not dropped.
    let store = seeded(
        SeriesOrigin::venue(Venue::Binance),
        "BTCUSDT",
        vec![flat_bar_zero_volume(1000, 100.0), flat_bar_zero_volume(2000, 110.0)],
    );
    let fills = vec![fill(1, 1.0, 100.0, 500), fill(-1, 1.0, 110.0, 2000)];
    let points = mtm_curve_from_store(
        &store,
        &fills,
        1_000.0,
        SeriesOrigin::venue(Venue::Binance),
        BarInterval::Time { count: 1, unit: TimeUnit::Minute },
    )
    .expect("mtm");

    // grid = {500,2000} ∪ bars in [500,2000] {1000,2000} = {500,1000,2000}.
    assert_eq!(points.len(), 3, "three samples, including the pre-bar one");
    let at500 = points.iter().find(|p| p.timestamp == 500).expect("a sample at ts 500");
    assert_eq!(at500.missing_prices, 1, "no bar at/before 500 -> flagged, not dropped");
    assert_eq!(at500.unrealized, 0.0, "silent-zero for the unpriceable open position");
    assert_eq!(at500.gross_notional, 0.0, "unpriceable -> excluded from notional (LEAN skip)");
    assert_eq!(at500.equity, 1_000.0, "equity still resolves through the gap");
    let at1000 = points.iter().find(|p| p.timestamp == 1000).expect("a sample at ts 1000");
    assert_eq!(at1000.missing_prices, 0, "the 1000 bar prices the position");
}
