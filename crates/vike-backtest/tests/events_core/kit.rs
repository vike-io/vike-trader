//! What the two suites that hold the core's run to the simulator's share, each by `#[path]`: this crate's
//! `tests/events_core.rs` (a stand-in's run) and `crates/vike-strategy-sandbox/tests/backtest_child.rs` (a built file's
//! run in the sandboxed child). The deterministic hourly series both run over, and a round trip as the two engines
//! must agree on it.

use vike_marketdata::Bar;
use vike_model::Trade;

pub(crate) const HOUR: i64 = 3_600_000;
/// 2020-01-01T00:00Z, the first bar's open.
pub(crate) const START: i64 = 1_577_836_800_000;
/// The first symbol's LCG seed; a portfolio's other symbols mix their index into it.
pub(crate) const SEED: u64 = 0x2545_f491_4f6c_dd1d;

/// `n` hourly bars from [`START`]: a price pulled back to 30 000 with relative LCG noise, a wick each side and a
/// volume (the bench's `bars`, bit for bit, so its parity runs and these read one series).
pub(crate) fn lcg_bars(n: usize, seed: u64) -> Vec<Bar> {
    let mut state: u64 = seed;
    let mut noise = move || {
        state =
            state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (state >> 11) as f64 / (1u64 << 53) as f64 - 0.5
    };
    let anchor = 30_000.0;
    let mut price: f64 = anchor;
    (0..n)
        .map(|i| {
            let open = price;
            price += 0.02 * (anchor - price) + 0.02 * price * noise();
            let close = price;
            let wick = 1.0 + 0.004 * (noise() + 0.5);
            Bar {
                timestamp: START + i as i64 * HOUR,
                open,
                high: open.max(close) * wick,
                low: open.min(close) / wick,
                close,
                volume: 10.0 + 10.0 * (noise() + 0.5),
                symbol: None,
            }
        })
        .collect()
}

/// A round trip of the record, its excursions aside (a caller that holds them compares the pairs of `mae` and `mfe`).
pub(crate) type TradeBits = (String, bool, i64, u64, i64, u64, u64, u64, u64);

pub(crate) fn trade_bits(trades: &[Trade]) -> Vec<TradeBits> {
    trades
        .iter()
        .map(|t| {
            (
                t.symbol.clone(),
                t.is_long,
                t.entry_timestamp,
                t.entry_price.to_bits(),
                t.exit_timestamp,
                t.exit_price.to_bits(),
                t.size.to_bits(),
                t.pnl.to_bits(),
                t.commissions.to_bits(),
            )
        })
        .collect()
}
