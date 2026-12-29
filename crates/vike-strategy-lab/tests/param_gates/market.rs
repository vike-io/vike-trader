//! The scripted market `trace` plays: one price path, two feeds, a bar lane and a tick lane.

use vike_marketdata::{Bar, TickQuote};

use super::roster::{FUNDING_CAPTURE, FUNDING_CARRY, PAIRS_ZSCORE};

/// A mean-reverting-ish path in `(0, 1)`, so the SAME script runs at unit scale (where `bounded01`
/// and `tick` mean something) and at a 100 scale (where the ordinary `step`/`band` knobs do).
const PATH: [f64; 12] = [0.50, 0.53, 0.47, 0.58, 0.42, 0.62, 0.38, 0.66, 0.34, 0.70, 0.30, 0.52];

/// Milliseconds between steps: the script spans `0..=110_000`, inside which `trailing_scalper`'s
/// entry cutoffs are compared against `market_open_ms`/`market_close_ms`.
const STEP_MS: i64 = 10_000;

/// Fill→react rounds folded after each market event: the grid cascade (entry fill → take-profit →
/// re-arm …) is bounded here; the comparison only needs both sides bounded identically.
pub(super) const ROUNDS: usize = 3;

pub(super) enum RecordedEvent {
    Bar(Bar),
    Quote(TickQuote),
}

fn a_bar(symbol: &str, timestamp: i64, close: f64) -> Bar {
    Bar {
        timestamp,
        open: close,
        high: close * 1.02,
        low: close * 0.98,
        close,
        volume: 1.0,
        symbol: Some(symbol.into()),
    }
}

/// Which symbols a roster file's feed carries. ⚠ **Per file, and load-bearing**: fed another
/// symbol's bars, `Grid` (no `symbol`, so it takes each bar's own) hit its hard-stop band on the
/// SECOND bar and halted, making `band`, `step` and `size` look inert — three false instances.
///
/// `A`/`B` carry no funding (the `pairs_zscore` legs, whose absent perp metrics keep its
/// `funding_a`/`funding_b` fallbacks live); `F1`/`F2` do (the `funding_carry` venues and the
/// `funding_capture` decision points).
pub(super) fn feed_symbols(file: &str) -> &'static [&'static str] {
    match file {
        FUNDING_CAPTURE => &["F1"],
        FUNDING_CARRY => &["F1", "F2"],
        PAIRS_ZSCORE => &["A", "B"],
        _ => &["A"],
    }
}

/// The funding rate `symbol` settles at each of its bars: `F1` +0.01, `F2` -0.01, `A`/`B` none. `Bar` carries
/// prices only (decision 0328), so it reaches a strategy as its perp-metrics input's rows, which `trace` feeds.
pub(super) fn funding_of(symbol: &str) -> Option<f64> {
    match symbol {
        "F1" => Some(0.01),
        "F2" => Some(-0.01),
        _ => None,
    }
}

/// One pass of the script at `scale`, carrying only `symbols`.
pub(super) fn events(scale: f64, symbols: &[&str]) -> Vec<RecordedEvent> {
    let mut out = Vec::new();
    for (i, frac) in PATH.iter().enumerate() {
        let timestamp = i as i64 * STEP_MS;
        let a = frac * scale;
        let b = PATH[(i + 5) % PATH.len()] * scale;
        let f2 = PATH[(i + 2) % PATH.len()] * scale;
        for (symbol, close) in [("A", a), ("B", b), ("F1", a), ("F2", f2)] {
            if symbols.contains(&symbol) {
                out.push(RecordedEvent::Bar(a_bar(symbol, timestamp, close)));
            }
        }
        // The TICK lane, on whichever symbol this strategy's feed leads with —
        // `trailing_scalper` trades on quotes ALONE and would otherwise never run at all.
        if let Some(symbol) = symbols.first() {
            let mid = if *symbol == "F2" {
                f2
            } else if *symbol == "B" {
                b
            } else {
                a
            };
            out.push(RecordedEvent::Quote(TickQuote {
                timestamp: timestamp + 1,
                local_timestamp: timestamp + 1,
                bid: mid * 0.99,
                ask: mid * 1.01,
                bid_size: 1.0,
                ask_size: 1.0,
                symbol: (*symbol).into(),
            }));
        }
    }
    out
}
