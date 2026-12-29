//! Test-only builders the crate's unit tests share: one `Trade` fixture, one returns-to-equity fold, and the
//! curves and the digest of the curve statistics' bit pins.

use vike_model::Trade;

/// A closed one-unit `BTCUSDT` trade: entered at 100.0 at `exit_timestamp - 1`, exited at `100.0 + pnl`
/// at `exit_timestamp`, no excursions recorded.
pub(crate) fn trade(pnl: f64, commissions: f64, is_long: bool, exit_ts: i64) -> Trade {
    Trade {
        entry_price: 100.0,
        exit_price: 100.0 + pnl,
        size: 1.0,
        pnl,
        commissions,
        entry_timestamp: exit_ts - 1,
        exit_timestamp: exit_ts,
        symbol: "BTCUSDT".to_string(),
        mae: 0.0,
        mfe: 0.0,
        is_long,
    }
}

/// An equity curve starting at `start` whose per-step simple returns equal `rets` exactly.
pub(crate) fn equity_from_returns(start: f64, rets: &[f64]) -> Vec<f64> {
    let mut curve = vec![start];
    for &r in rets {
        curve.push(curve.last().unwrap() * (1.0 + r));
    }
    curve
}

/// The equity curves the bit pins of the curve statistics fold over (`crate::metrics`' test
/// `every_curve_door_keeps_its_bits`, `crate::results`' `the_report_keeps_its_bytes`): every length a guard
/// reads, a constant curve, zero, negative and non-finite equity, tied returns, and three seeded walks (one
/// that touches zero and has flat stretches, one mostly flat, one long and positive).
pub(crate) fn pinned_curves() -> Vec<Vec<f64>> {
    let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut draw = move || {
        state =
            state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (state >> 11) as f64 / (1_u64 << 53) as f64 - 0.5
    };
    let mut equity = 100_000.0;
    let broken: Vec<f64> = (0..20_001_u64)
        .map(|i| {
            let step = draw();
            match i % 10_007 {
                5_000 => equity = 0.0,
                5_001 => equity = 50_000.0,
                _ if i % 97 < 3 => {}
                _ => equity *= 1.0 + step * 0.004,
            }
            equity
        })
        .collect();
    let mut equity = 10_000.0;
    let mostly_flat: Vec<f64> = (0..30_000_u64)
        .map(|i| {
            let step = draw();
            if i % 40 == 0 {
                equity *= 1.0 + step * 0.01;
            }
            equity
        })
        .collect();
    let mut equity = 10_000.0;
    let long: Vec<f64> = (0..250_000)
        .map(|_| {
            equity *= 1.0 + draw() * 0.002;
            equity
        })
        .collect();
    let mut curves: Vec<Vec<f64>> = (0..6).map(|n| broken[..n].to_vec()).collect();
    curves.extend([
        vec![100.0; 10],
        vec![0.0, 0.0, 100.0, 100.0],
        vec![100.0, 50.0, -10.0, 20.0, 30.0, 25.0],
        vec![100.0, f64::NAN, 101.0, 102.0, 99.0, 103.0],
        vec![f64::NAN, 100.0, 101.0, 99.0, 102.0],
        vec![100.0, 110.0, f64::INFINITY, 120.0, 90.0, 95.0],
        vec![100.0, 101.0, 101.0, 101.0, 100.0, 100.0, 102.0, 102.0, 101.0, 101.0, 103.0],
        broken,
        mostly_flat,
        long,
    ]);
    curves
}

/// The digest of `values`' bits, every NaN as one (its sign and payload are the platform's): a pin a change that
/// keeps the numbers does not move.
pub(crate) fn bits_digest(values: impl IntoIterator<Item = f64>) -> String {
    let mut digest = vike_utility::fnv::Fnv1a64::new();
    for v in values {
        let v = if v.is_nan() { f64::NAN } else { v };
        digest.write(&v.to_bits().to_le_bytes());
    }
    format!("{:016x}", digest.finish())
}
