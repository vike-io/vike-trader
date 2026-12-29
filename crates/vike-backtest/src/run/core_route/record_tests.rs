//! `closed_block`'s mark of a converted symbol: the value a pair's cursor steps to at each open
//! ([`pair_value_at`]) is the one that pair's rate there books (`vike_execution::ConversionSeries::rate_at`, one where
//! it has none), across a hole, the turn to one-to-one and back, and past the last bar.

use std::sync::Arc;

use vike_execution::ConversionSeries;
use vike_marketdata::Bar;
use vike_model::ContractValue;

use super::pair_value_at;

const HOUR: i64 = 3_600_000;

/// A 4h USDT pair whose bars open at these multiples of 4h: two, a hole of four, five more.
fn pair(par: bool) -> ConversionSeries {
    let four = 4 * HOUR;
    let bar = |j: i64| Bar {
        timestamp: j * four,
        open: 1.0,
        high: 1.0,
        low: 1.0,
        close: 1.0 + j as f64 / 1024.0,
        volume: 1.0,
        symbol: None,
    };
    ConversionSeries {
        quote_currency: vike_model::Asset::USDT,
        pair: "user:USDT-USD:4h".into(),
        leg: vike_model::AccountPerQuoteLeg::QuoteIsBase,
        interval_ms: four,
        bars: Arc::new([0, 1, 6, 7, 8, 9, 10].iter().map(|&j| bar(j)).collect()),
        symbols: vec!["BTCUSDT".into()],
        par_where_missing: par,
    }
}

#[test]
fn a_pairs_cursor_marks_each_open_at_the_rate_there() {
    for par in [true, false] {
        let pair = pair(par);
        let mut cursor = (0, 0..0, ContractValue::default());
        let mut values = Vec::new();
        // half-hour opens from before the first bar to past the last close by more than an interval
        for half in -4..120 {
            let open = half * HOUR / 2;
            let rate = pair.rate_at(open).map_or(1.0, |r| r.account_per_quote.get());
            let booked = ContractValue::default().in_account(rate).unwrap_or_default();
            let value = pair_value_at(&pair, &mut cursor, open, ContractValue::default());
            assert_eq!(value, booked, "par {par}: the open at half-hour {half}");
            if values.last() != Some(&value) {
                values.push(value);
            }
        }
        // every close of the pair moved the mark, and a par series turned to one and back
        assert!(values.len() >= 7 + usize::from(par) * 2, "par {par}: {values:?}");
    }
}
