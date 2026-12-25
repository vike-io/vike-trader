//! The trade-count law (`vike_marketdata::TradeCountFold`) over random tapes: its streaming form
//! equals its batch twin bit for bit, and with the first ordinal on an edge it cuts a tape exactly as
//! this crate's `TickBarBuilder` (the chart's `<n>t` bars) does. It lives here, not in
//! `vike-marketdata`, because the second property needs both crates and only this one may name both.

use proptest::prelude::*;
use vike_marketdata::test_support::trade;
use vike_marketdata::{Bar, TickTrade, TradeCountFold};
use vike_orderflow::TickBarBuilder;

/// A bar's open time, its close and every price and the volume as bits.
type Bits = (i64, i64, [u64; 5]);

fn bits(bar: &Bar, close: i64) -> Bits {
    (bar.timestamp, close, [bar.open, bar.high, bar.low, bar.close, bar.volume].map(f64::to_bits))
}

/// Up to 300 trades. Sizes are whole eighths, so a sum of them is exact in any order (the builder's
/// `buy_vol + sell_vol` then has the bits of the fold's in-order sum); a size of 0 or below is
/// skipped by both. With `bad_prices`, a NaN or infinite price now and then, which the fold skips.
fn tape(bad_prices: bool) -> impl Strategy<Value = Vec<TickTrade>> {
    let finite = (1u32..100_000).prop_map(|cents| f64::from(cents) / 100.0);
    let price = if bad_prices {
        prop_oneof![30 => finite, 1 => Just(f64::NAN), 1 => Just(f64::INFINITY)].boxed()
    } else {
        finite.boxed()
    };
    let size =
        prop_oneof![9 => 1i32..8_000, 1 => -8i32..=0].prop_map(|eighths| f64::from(eighths) / 8.0);
    prop::collection::vec((0i64..1_000, price, size, any::<bool>()), 0..300).prop_map(|rows| {
        rows.into_iter()
            .map(|(ts, price, size, is_buyer_maker)| trade(ts, price, size, is_buyer_maker))
            .collect()
    })
}

/// The streaming fold over `trades` from `first_ordinal`.
fn streamed(trades: &[TickTrade], n: u32, first_ordinal: i64) -> Vec<Bits> {
    let mut fold = TradeCountFold::new(n, first_ordinal);
    trades.iter().filter_map(|t| fold.push(t)).map(|(bar, close)| bits(&bar, close)).collect()
}

proptest! {
    #[test]
    fn streaming_equals_batch(trades in tape(true), n in 1u32..10, first_ordinal in -50i64..50) {
        let (bars, closes) = TradeCountFold::from_trades(&trades, n, first_ordinal);
        prop_assert_eq!(bars.len(), closes.len());
        let batch: Vec<Bits> = bars.iter().zip(closes).map(|(bar, close)| bits(bar, close)).collect();
        prop_assert_eq!(streamed(&trades, n, first_ordinal), batch);
    }

    #[test]
    fn on_an_edge_it_cuts_the_tape_as_the_tick_bar_builder(
        trades in tape(false),
        n in 1u32..10,
        edge in -5i64..5,
    ) {
        let mut builder = TickBarBuilder::new(n);
        let expected: Vec<Bits> = trades
            .iter()
            .filter_map(|t| builder.push(t))
            .map(|b| {
                let prices = [b.o, b.h, b.l, b.c, b.buy_vol + b.sell_vol];
                (b.first_timestamp, b.last_timestamp, prices.map(f64::to_bits))
            })
            .collect();
        prop_assert_eq!(streamed(&trades, n, edge * i64::from(n)), expected);
    }
}
