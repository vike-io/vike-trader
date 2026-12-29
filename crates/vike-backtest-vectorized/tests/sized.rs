//! **A sized run of the vectorized kernel**: `VectorBacktestEngine::run_sized`, held to the LAW it sizes by
//! (`vike_model::TradeSize::units`, the event engines' one sizing law) and never to another engine's code. The
//! reference of every expected quantity is a call of the law itself, compared by its bits.
//!
//! What each test holds (the kernel's module doc, "A sized run"):
//!
//! 1. `the_weight_entries_are_bit_for_bit_what_they_were`: `run`, `run_with_conversions`, `run_over_bars` and
//!    `run_over_bars_with_commissions` over one fixed tape print the digests main's kernel printed (`48740a4ad0`),
//!    before it had a sized instance ([`FROZEN`]).
//! 2. `each_size_kind_takes_the_units_the_law_gives`: `percent_of_equity` (the header's commission in it),
//!    `order_value` and `order_units`, long and short, at a unit of 1 and of 5.
//! 3. `a_reversal_is_one_order_of_the_new_units_and_the_position`: sized at the reversing bar's close and equity,
//!    and charged ONE order.
//! 4. `the_side_already_held_decides_nothing`: a repeated long, a repeated short and a close while flat.
//! 5. `a_size_the_law_gives_no_units_for_sends_no_order`: under one lot (an entry, and a reversal: the position
//!    stands) and a `percent_risk` size, which has no stop here.
//! 6. `a_converted_column_is_sized_in_the_accounts_money_and_denied_on_no_rate`: the law at the column's value in
//!    the account's currency, and the stale-rate gate of `run_with_conversions` on a sized entry.
//! 7. `a_signal_on_the_last_bar_is_listed_as_no_bar_left_to_fill`: the order the last bar's signal would send is
//!    in the record's dropped, in the core's words (`vike_model::RefusalBacktestOrder::NoBarLeftToFill`), and what
//!    sends no order lists nothing.
//! 8. `an_entry_under_one_lot_is_listed_as_the_tactics_layer_refuses_it`: the entry the law refuses for its size
//!    is in the record's dropped as the core's record lists the tactics layer's denial
//!    (`vike_tactics::refusals::RefusalTacticsOrder::SizeBelowLot`, its name, size and price; no size and no weight,
//!    the bar's close), on a reversal, on the side already held and on the last bar too.
//! 9. `a_sized_run_keeps_its_newest_denials_as_many_as_the_core_keeps`: past
//!    `vike_execution::DENIED_ORDERS_KEPT` the oldest denial rolls off and the record says how many it denied;
//!    an order no bar is left to fill follows the denials and is never rolled off.
//! 10. `sizes_that_are_not_one_a_column_are_refused` and `a_sized_run_states_its_bar_length`.
//!
//! The margin call is `tests/liquidation.rs`'s.
//!
//! ```text
//! <cargo> test -p vike-backtest-vectorized --test sized
//! ```

use std::sync::Arc;

use vike_analytics::{TradingRecord, TradingRecordSource};
use vike_backtest_vectorized::refusals::{NoteBacktestVectorized, RefusalBacktestVectorized};
use vike_backtest_vectorized::{Matrix, VectorBacktestEngine};
use vike_errors::KeptError;
use vike_execution::{ConversionSeries, DENIED_ORDERS_KEPT, delta_equity};
use vike_marketdata::{Bar, Symbol};
use vike_model::OrderSide::{Long, Short};
use vike_model::{
    AccountPerQuote, AccountPerQuoteLeg, Commission, ContractValue, Costs, OrderSide,
    RefusalBacktestOrder, RefusalOrderDenial, TradeSize, TradeSizeAt, order_units, order_value,
    percent_of_equity, percent_risk,
};
use vike_tactics::Name;
use vike_tactics::refusals::RefusalTacticsOrder;
use vike_utility::fnv::Fnv1a64;

const HOUR: i64 = 3_600_000;
const CASH: f64 = 10_000.0;
/// How near a decimal worked by hand stands to the law's bits: never a parity bound.
const HAND: f64 = 1e-9;

/// A run that charges `commission` and no slippage.
fn charged(commission: Commission) -> Costs {
    Costs { commission, commission_set: false, slippage: None, slippage_set: false }
}

/// FNV-1a over the bits of every number a run returns: the curve, the totals, each closed trade and each drop.
fn digest(record: &TradingRecord) -> u64 {
    let mut hash = Fnv1a64::new();
    let mut eat = |word: u64| hash.write(&word.to_le_bytes());
    record.equity_curve.iter().for_each(|e| eat(e.to_bits()));
    eat(record.final_equity.to_bits());
    eat(record.funding_paid.to_bits());
    eat(record.n_trades as u64);
    for t in &record.trades {
        for x in [t.entry_price, t.exit_price, t.size, t.pnl, t.commissions] {
            eat(x.to_bits());
        }
        for x in [t.entry_timestamp, t.exit_timestamp, i64::from(t.is_long)] {
            eat(x as u64);
        }
    }
    if let TradingRecordSource::Backtest(simulator) = &record.source {
        simulator.dropped.iter().for_each(|d| eat(d.size.to_bits()));
        simulator.dropped_at.iter().for_each(|at| eat(*at as u64));
    }
    hash.finish()
}

/// The fixed tape of test 1: `BARS` hourly bars of two columns, a seeded walk (the LCG of
/// `crates/vike-bench/benches/backtestscore.rs`), each bar opening at the last close.
const BARS: usize = 96;

struct Tape {
    ts: Vec<i64>,
    legs: [Vec<Bar>; 2],
    /// Row-major, a row a bar: a weight of `-0.5`, `0`, `0.3` or `0.6`, one decision in four `NaN`.
    weights: Vec<f64>,
    /// A funding rate on every eighth bar.
    funding: Vec<f64>,
}

impl Tape {
    fn new() -> Self {
        let mut x = 42_u64;
        let mut draw = || {
            x = x.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (x >> 11) as f64 / (1_u64 << 53) as f64 - 0.5
        };
        let ts: Vec<i64> = (0..BARS as i64).map(|i| i * HOUR).collect();
        let mut leg = |start: f64| {
            let mut last = start;
            ts.iter()
                .map(|&t| {
                    let open = last;
                    last = open * (1.0 + 0.02 * draw());
                    Bar::ohlcv(t, open, open.max(last), open.min(last), last, 1_000.0)
                })
                .collect::<Vec<Bar>>()
        };
        let legs = [leg(100.0), leg(150.0)];
        let weights = (0..BARS * 2)
            .map(|_| match ((draw() + 0.5) * 16.0) as u32 {
                0..4 => f64::NAN,
                4..8 => -0.5,
                8..10 => 0.0,
                10..13 => 0.3,
                _ => 0.6,
            })
            .collect();
        let funding = (0..BARS * 2).map(|i| if i / 2 % 8 == 7 { 0.0001 } else { 0.0 }).collect();
        Tape { ts, legs, weights, funding }
    }

    fn column(&self, field: fn(&Bar) -> f64) -> Matrix {
        let cells = (0..BARS).flat_map(|t| self.legs.iter().map(move |leg| field(&leg[t])));
        Matrix::new(cells.collect(), BARS, 2)
    }

    fn names() -> Vec<String> {
        vec!["EURUSD".into(), "EURJPY".into()]
    }

    /// USDJPY on a dollar account booking the second column, hourly, a walk around 150 with ten hours missing
    /// (bars 40 to 49), so a run over it also drops the openings a stale rate denies.
    fn usdjpy(&self) -> ConversionSeries {
        let bars = (0..BARS as i64)
            .filter(|i| !(40..50).contains(i))
            .map(|i| {
                let close = 150.0 + (i % 7) as f64 * 0.25;
                Bar::ohlcv((i - 1) * HOUR, close, close, close, close, 1.0)
            })
            .collect();
        ConversionSeries {
            quote_currency: vike_model::currency_asset("JPY").expect("a currency code"),
            pair: "test:USDJPY:1h".into(),
            leg: AccountPerQuoteLeg::AccountIsBase,
            interval_ms: HOUR,
            bars: Arc::new(bars),
            symbols: vec!["EURJPY".into()],
            par_where_missing: false,
        }
    }
}

/// What each weight entry printed on main's kernel over [`Tape`], in the order of the test below: measured at
/// `3e1f1ba54a` (main `48740a4ad0` plus this test alone, its pins empty), before the kernel had a sized instance.
const FROZEN: [&str; 4] =
    ["0x834217413626e762", "0xe63d2806530d0e2c", "0x1deba5742fe53815", "0x08b41405581230a1"];

#[test]
fn the_weight_entries_are_bit_for_bit_what_they_were() {
    let tape = Tape::new();
    let (opens, closes, volumes) =
        (tape.column(|b| b.open), tape.column(|b| b.close), tape.column(|b| b.volume));
    let funding = Matrix::new(tape.funding.clone(), BARS, 2);
    let weights = Matrix::new(tape.weights.clone(), BARS, 2);
    let percent = charged(Commission::percent(0.05));
    let legs: Vec<&[Bar]> = tape.legs.iter().map(Vec::as_slice).collect();

    let run = VectorBacktestEngine::run(
        &opens, &closes, &volumes, &funding, &tape.ts, &weights, &percent, CASH, 2.0, None, true,
    );
    let converted = VectorBacktestEngine::run_with_conversions(
        &opens,
        &closes,
        &volumes,
        &funding,
        &tape.ts,
        &weights,
        &percent,
        CASH,
        1.0,
        &Tape::names(),
        true,
        &[tape.usdjpy()],
        HOUR,
        &[],
        &[],
    );
    let over_bars = VectorBacktestEngine::run_over_bars(&legs, &tape.weights, &percent, CASH, 1.0);
    let kept_rows = VectorBacktestEngine::run_over_bars_with_commissions(
        &legs,
        &tape.weights,
        &charged(Commission::None),
        &[Commission::percent(0.04).schedule(), None],
        CASH,
        1.0,
    );
    let records = [run, converted, over_bars, kept_rows].map(|record| record.expect("a run"));
    // The tape is no empty proof: every entry trades, and the converted one drops what a stale rate denies.
    assert!(records.iter().all(|record| record.n_trades > 0));
    let TradingRecordSource::Backtest(simulator) = &records[1].source else {
        panic!("a backtest record")
    };
    assert!(!simulator.dropped.is_empty());
    let printed = records.map(|record| format!("{:#018x}", digest(&record)));
    assert_eq!(printed, FROZEN, "a weight entry moved a bit");
}

/// One column of hourly bars under a sized run: `opens` and `closes` a bar, `sides` the signal decided at each
/// close, no funding, the trade list kept.
struct Sized<'a> {
    opens: &'a [f64],
    closes: &'a [f64],
    sides: &'a [f64],
    size: TradeSize,
    step: Option<f64>,
    header: Commission,
    costs: Costs,
    multiplier: f64,
    conversions: &'a [ConversionSeries],
}

impl Sized<'_> {
    /// A run with no costs, no lot step and a unit of 1.
    fn plain<'a>(
        opens: &'a [f64],
        closes: &'a [f64],
        sides: &'a [f64],
        size: TradeSize,
    ) -> Sized<'a> {
        Sized {
            opens,
            closes,
            sides,
            size,
            step: None,
            header: Commission::None,
            costs: charged(Commission::None),
            multiplier: 1.0,
            conversions: &[],
        }
    }

    fn ts(&self) -> Vec<i64> {
        (0..self.closes.len() as i64).map(|i| i * HOUR).collect()
    }

    fn run(&self) -> TradingRecord {
        self.run_with(&[(self.size, self.step)], HOUR).expect("a sized run")
    }

    fn run_with(
        &self,
        sizes: &[(TradeSize, Option<f64>)],
        bar_ms: i64,
    ) -> Result<TradingRecord, String> {
        let bars = self.closes.len();
        let column = |cells: &[f64]| Matrix::new(cells.to_vec(), bars, 1);
        VectorBacktestEngine::run_sized(
            &column(self.opens),
            &column(self.closes),
            &column(&vec![1_000.0; bars]),
            &column(&vec![0.0; bars]),
            &self.ts(),
            &column(self.sides),
            sizes,
            self.header,
            &self.costs,
            CASH,
            self.multiplier,
            &["EURJPY".to_string()],
            true,
            self.conversions,
            bar_ms,
            &[],
            &[],
            None,
            None,
        )
    }

    /// The ONE sizing law's units for this run's size at `price` and `equity`, a `side` entry.
    fn law(&self, price: f64, side: i32, equity: f64, value: ContractValue) -> f64 {
        let at = TradeSizeAt {
            price,
            side,
            equity,
            value,
            commission: self.header,
            step: self.step,
            stop: None,
            atr: f64::NAN,
        };
        self.size.units(&at).expect("units by the law")
    }
}

const NAN: f64 = f64::NAN;

#[test]
fn each_size_kind_takes_the_units_the_law_gives() {
    // Decided at bar 0 (close 100, the starting equity), filled at bar 1's open; closed at bar 3's open.
    let (opens, closes) = ([100.0, 100.0, 104.0, 108.0, 96.0], [100.0, 104.0, 108.0, 96.0, 96.0]);
    let kinds = [
        // 1,000 of equity over 100 a unit with 0.05% reserved is 9.995002..., floored to 9.995.
        (percent_of_equity(10.0), Some(0.001), Commission::percent(0.05), 9.995),
        (order_value(1_000.0), Some(0.001), Commission::None, 10.0),
        // As stated: never floored to the step.
        (order_units(1.5), Some(1.0), Commission::percent(0.05), 1.5),
    ];
    for (size, step, header, by_hand) in kinds {
        for side in [1, -1] {
            for multiplier in [1.0, 5.0] {
                let sides = [f64::from(side), NAN, 0.0, NAN, NAN];
                let run = Sized {
                    step,
                    header,
                    multiplier,
                    ..Sized::plain(&opens, &closes, &sides, size)
                };
                let law = run.law(100.0, side, CASH, ContractValue::linear(multiplier));
                let record = run.run();
                let [trade] = record.trades.as_slice() else {
                    panic!("{size} side {side}: one closed trade, got {}", record.trades.len())
                };
                assert_eq!(trade.size.to_bits(), law.to_bits(), "{size} side {side} x{multiplier}");
                assert_eq!(
                    (trade.is_long, trade.entry_timestamp, trade.exit_timestamp),
                    (side > 0, HOUR, 3 * HOUR),
                    "{size}: filled at the next open, closed at the open after the close signal"
                );
                if multiplier == 1.0 {
                    assert!(
                        (law - by_hand).abs() < HAND,
                        "{size}: {law} by the law, {by_hand} by hand"
                    );
                } else if size.stated_units().is_none() {
                    assert!(
                        (law - by_hand / 5.0).abs() < 1e-3,
                        "{size}: a unit worth 5 buys a fifth"
                    );
                }
            }
        }
    }
}

#[test]
fn a_reversal_is_one_order_of_the_new_units_and_the_position() {
    let (opens, closes) =
        ([100.0, 100.0, 110.0, 120.0, 120.0, 90.0], [100.0, 110.0, 120.0, 120.0, 90.0, 90.0]);
    let sides = [1.0, NAN, -1.0, NAN, 0.0, NAN];
    let run = Sized {
        costs: charged(Commission::per_order(1.0)),
        ..Sized::plain(&opens, &closes, &sides, percent_of_equity(50.0))
    };
    let record = run.run();
    let value = ContractValue::linear(1.0);
    let [long, short] = record.trades.as_slice() else {
        panic!("a long closed by the reversal and the short it opened, got {}", record.trades.len())
    };
    // The long: the law at bar 0. The short: the law at the reversing bar, its close and ITS equity.
    assert_eq!(long.size.to_bits(), run.law(100.0, 1, CASH, value).to_bits());
    assert_eq!(short.size.to_bits(), run.law(120.0, -1, record.equity_curve[2], value).to_bits());
    assert_ne!(short.size.to_bits(), long.size.to_bits(), "sized anew, never the old units");
    assert_eq!((long.is_long, long.exit_timestamp), (true, 3 * HOUR));
    assert_eq!(
        (short.is_long, short.entry_timestamp, short.exit_timestamp),
        (false, 3 * HOUR, 5 * HOUR)
    );
    // Three orders paid one unit of money each: the entry, the ONE reversing order, the close.
    let paid = delta_equity(CASH, -3.0, long.pnl + short.pnl, 0.0);
    assert_eq!(record.final_equity.to_bits(), paid.to_bits(), "a reversal is one order");
}

#[test]
fn the_side_already_held_decides_nothing() {
    let (opens, closes) = (
        [100.0, 100.0, 105.0, 111.0, 108.0, 120.0, 90.0],
        [100.0, 105.0, 111.0, 108.0, 120.0, 90.0, 95.0],
    );
    for side in [1.0, -1.0] {
        // Repeated while held, and a close repeated while flat ...
        let repeated = [side, side, NAN, side, 0.0, 0.0, NAN];
        // ... is the signal given once.
        let once = [side, NAN, NAN, NAN, 0.0, NAN, NAN];
        let run = |sides: &[f64]| {
            let costs = charged(Commission::percent(0.05));
            Sized { costs, ..Sized::plain(&opens, &closes, sides, percent_of_equity(40.0)) }.run()
        };
        let (repeated, once) = (run(&repeated), run(&once));
        assert_eq!(once.n_trades, 1, "side {side}");
        assert_eq!(digest(&repeated), digest(&once), "side {side}: a repeated signal traded");
    }
    // A close with nothing held, and nothing at all: the starting cash on every bar.
    let flat =
        Sized::plain(&opens, &closes, &[0.0, 0.0, NAN, 0.0, NAN, NAN, NAN], order_units(1.0));
    let record = flat.run();
    assert_eq!((record.n_trades, record.equity_curve), (0, vec![CASH; 7]));
}

#[test]
fn a_size_the_law_gives_no_units_for_sends_no_order() {
    let flat = [100.0; 4];
    // 50 of money at 100 a unit is half a unit: under a lot of 1, no entry.
    let under = Sized {
        step: Some(1.0),
        ..Sized::plain(&flat, &flat, &[1.0, NAN, 0.0, NAN], order_value(50.0))
    };
    let record = under.run();
    assert_eq!((record.n_trades, record.equity_curve), (0, vec![CASH; 4]), "under one lot");

    // `percent_risk` has no stop here: the law gives no units, so no order (the door refuses it first).
    let risk = Sized::plain(&flat, &flat, &[1.0, NAN, 0.0, NAN], percent_risk(1.0));
    assert_eq!(risk.run().n_trades, 0, "percent_risk");

    // 150 of money buys 1 unit at 100 and floors to none at 200: the reversal sends NO order, so the long stands
    // until the close signal, never closed by the short it could not open.
    let (opens, closes) =
        ([100.0, 100.0, 100.0, 200.0, 200.0, 200.0], [100.0, 100.0, 200.0, 200.0, 200.0, 200.0]);
    let sides = [1.0, NAN, -1.0, NAN, 0.0, NAN];
    let reversal =
        Sized { step: Some(1.0), ..Sized::plain(&opens, &closes, &sides, order_value(150.0)) };
    let record = reversal.run();
    let [long] = record.trades.as_slice() else {
        panic!("the long alone, got {} trades", record.trades.len())
    };
    assert_eq!((long.size, long.is_long, long.exit_timestamp), (1.0, true, 5 * HOUR));
}

/// USDJPY on a dollar account booking the one column: hourly closes, each `(open time, close)`.
fn usdjpy(closes: &[(i64, f64)]) -> ConversionSeries {
    ConversionSeries {
        quote_currency: vike_model::currency_asset("JPY").expect("a currency code"),
        pair: "test:USDJPY:1h".into(),
        leg: AccountPerQuoteLeg::AccountIsBase,
        interval_ms: HOUR,
        bars: Arc::new(closes.iter().map(|&(ts, c)| Bar::ohlcv(ts, c, c, c, c, 1.0)).collect()),
        symbols: vec!["EURJPY".into()],
        par_where_missing: false,
    }
}

#[test]
fn a_converted_column_is_sized_in_the_accounts_money_and_denied_on_no_rate() {
    let flat = [160.0; 5];
    let sides = [1.0, 1.0, NAN, 0.0, NAN];
    // The pair's first bar opens at hour 0 and closes at hour 1: bar 0 decides with no rate, bar 1 with 150.
    let pair = [usdjpy(&[(0, 150.0), (HOUR, 150.0), (2 * HOUR, 150.0), (3 * HOUR, 150.0)])];
    let run =
        Sized { conversions: &pair, ..Sized::plain(&flat, &flat, &sides, order_value(1_000.0)) };
    let record = run.run();

    // One unit is 160 yen, a dollar and 1/15 at 150 yen a dollar: 1,000 dollars buy 937.5 units.
    let rate = AccountPerQuote::of_mid(AccountPerQuoteLeg::AccountIsBase, 150.0).expect("a rate");
    let in_dollars = ContractValue::linear(1.0).in_account(rate.get()).expect("a value");
    let law = run.law(160.0, 1, CASH, in_dollars);
    assert!((law - 937.5).abs() < HAND, "{law}");
    let [trade] = record.trades.as_slice() else {
        panic!("the entry bar 1 decided, got {} trades", record.trades.len())
    };
    assert_eq!((trade.size.to_bits(), trade.entry_timestamp), (law.to_bits(), 2 * HOUR));

    // Bar 0's entry had no rate: dropped in the live gate's words, judged at its close.
    let TradingRecordSource::Backtest(simulator) = &record.source else {
        panic!("a backtest record")
    };
    let [drop] = simulator.dropped.as_slice() else {
        panic!("one drop, got {}", simulator.dropped.len())
    };
    assert_eq!(drop.reason, RefusalOrderDenial::QuoteRateStale.error_code().into());
    assert_eq!(simulator.dropped_at, [HOUR], "judged at the deciding bar's close");
}

#[test]
fn a_signal_on_the_last_bar_is_listed_as_no_bar_left_to_fill() {
    let flat = [100.0; 4];
    let dropped = |sides: &[f64; 4]| {
        let record = Sized::plain(&flat, &flat, sides, order_units(3.0)).run();
        assert_eq!(record.equity_curve, vec![CASH; 4], "nothing the last bar decides fills");
        let TradingRecordSource::Backtest(simulator) = record.source else {
            panic!("a backtest record")
        };
        (simulator.dropped, simulator.dropped_at)
    };

    // Long 3 since bar 0, reversed at the last close: ONE order of the new 3 and the 3 held, which no bar is left
    // to fill. Listed as the core lists a market order its run's end found live: its size, no weight, the bar's close.
    let (listed, at) = dropped(&[1.0, NAN, NAN, -1.0]);
    let [drop] = listed.as_slice() else { panic!("one drop, got {}", listed.len()) };
    assert_eq!(drop.reason, RefusalBacktestOrder::NoBarLeftToFill.error_code().into());
    assert_eq!((drop.symbol, drop.size), (Symbol::new("EURJPY"), 6.0));
    assert!(drop.weight.is_nan(), "the core's row states no weight");
    assert_eq!(at, [4 * HOUR], "stamped at the last bar's close");

    // What sends no order lists nothing: the side already held, a close while flat, no signal.
    for sides in [[1.0, NAN, NAN, 1.0], [NAN, NAN, NAN, 0.0], [1.0, NAN, NAN, NAN]] {
        assert!(dropped(&sides).0.is_empty(), "{sides:?}");
    }
}

/// What `record` lists dropped, each row whole: its stamp, its reason (the id and its words' figures) and the bits of
/// its size and of its weight.
fn dropped(record: &TradingRecord) -> Vec<(i64, KeptError, u64, u64)> {
    let TradingRecordSource::Backtest(simulator) = &record.source else {
        panic!("a backtest record")
    };
    assert_eq!(simulator.dropped.len(), simulator.dropped_at.len(), "a stamp a row");
    assert!(simulator.dropped.iter().all(|d| d.symbol == Symbol::new("EURJPY")));
    let rows = simulator.dropped_at.iter().zip(&simulator.dropped);
    rows.map(|(&at, d)| (at, d.reason.clone(), d.size.to_bits(), d.weight.to_bits())).collect()
}

#[test]
fn an_entry_under_one_lot_is_listed_as_the_tactics_layer_refuses_it() {
    // 150 of money buys 1 unit at 100 and floors to none at 200, the close from bar 2 on (a lot of 1).
    let (opens, closes) =
        ([100.0, 100.0, 100.0, 200.0, 200.0, 200.0], [100.0, 100.0, 200.0, 200.0, 200.0, 200.0]);
    let size = order_value(150.0);
    let run = |sides: &[f64; 6]| {
        Sized { step: Some(1.0), ..Sized::plain(&opens, &closes, sides, size) }.run()
    };
    // The core's row of the tactics layer's denial: the refusal with the entry's name, the size as a run writes it
    // and the price it was sized at; no size and no weight (`NaN`, by its bits); stamped at the deciding bar's close.
    let unknown = f64::NAN.to_bits();
    let row = |bar: i64, side: OrderSide| {
        let name = Name::from(side).to_string();
        let refusal =
            RefusalTacticsOrder::SizeBelowLot { name, size: size.to_string(), price: 200.0 };
        ((bar + 1) * HOUR, KeptError::from(refusal.error_code()), unknown, unknown)
    };
    let cases = [
        ("an entry", [NAN, NAN, 1.0, NAN, NAN, NAN], vec![row(2, Long)], 0),
        ("a reversal: the long stands", [1.0, NAN, -1.0, NAN, 0.0, NAN], vec![row(2, Short)], 1),
        // the order language sizes an entry before it asks whether its side is held
        ("the side already held", [1.0, NAN, 1.0, NAN, 0.0, NAN], vec![row(2, Long)], 1),
        ("bar by bar", [NAN, NAN, 1.0, -1.0, NAN, NAN], vec![row(2, Long), row(3, Short)], 0),
        // the refusal, never "no bar left to fill": no order was sent
        ("on the last bar", [NAN, NAN, NAN, NAN, NAN, -1.0], vec![row(5, Short)], 0),
        ("a size of one lot, and its close", [1.0, 0.0, NAN, NAN, NAN, NAN], vec![], 1),
    ];
    for (tag, sides, listed, trades) in cases {
        let record = run(&sides);
        assert_eq!(dropped(&record), listed, "{tag}");
        assert_eq!(record.n_trades, trades, "{tag}");
    }
    // `percent_risk` has no stop here: no order and no row (the door refuses that size before the run).
    let sides = [1.0, NAN, NAN, NAN, NAN, NAN];
    let risk = Sized::plain(&opens, &closes, &sides, percent_risk(1.0)).run();
    assert!(dropped(&risk).is_empty(), "percent_risk");
}

#[test]
fn a_sized_run_keeps_its_newest_denials_as_many_as_the_core_keeps() {
    // 150 of money floors to no lot at 200 (a lot of 1): a long signalled every bar is denied every bar, and on a
    // last bar at 100 it is one unit, an order no bar is left to fill.
    let size = order_value(150.0);
    let run = |denied: usize| {
        let closes = [vec![200.0; denied], vec![100.0]].concat();
        let sides = vec![1.0; denied + 1];
        Sized { step: Some(1.0), ..Sized::plain(&closes, &closes, &sides, size) }.run()
    };
    let unknown = f64::NAN.to_bits();
    let name = Name::from(Long).to_string();
    let below_lot =
        RefusalTacticsOrder::SizeBelowLot { name, size: size.to_string(), price: 200.0 };
    let below_lot = KeptError::from(below_lot.error_code());
    let no_bar_left = KeptError::from(RefusalBacktestOrder::NoBarLeftToFill.error_code());
    for (tag, denied) in
        [("as many as it keeps", DENIED_ORDERS_KEPT), ("three more", DENIED_ORDERS_KEPT + 3)]
    {
        let record = run(denied);
        // the newest denials, each at its bar's close, then the last bar's order, whose bar is `denied`
        let mut listed: Vec<_> = (denied - DENIED_ORDERS_KEPT..denied)
            .map(|bar| ((bar as i64 + 1) * HOUR, below_lot.clone(), unknown, unknown))
            .collect();
        listed.push(((denied as i64 + 1) * HOUR, no_bar_left.clone(), 1.0_f64.to_bits(), unknown));
        assert_eq!(dropped(&record), listed, "{tag}");
        let says: Vec<&str> = record.data_warnings.iter().map(|w| w.words.as_str()).collect();
        let total = denied as u64;
        let cut = NoteBacktestVectorized::DenialsTruncated { kept: DENIED_ORDERS_KEPT, total };
        let cut = cut.to_string();
        let said = if denied > DENIED_ORDERS_KEPT { vec![cut.as_str()] } else { vec![] };
        assert_eq!(says, said, "{tag}");
    }
}

#[test]
fn sizes_that_are_not_one_a_column_are_refused() {
    let flat = [100.0; 3];
    let run = Sized::plain(&flat, &flat, &[1.0, NAN, NAN], order_units(1.0));
    for given in [0, 2] {
        let refused = run.run_with(&vec![(order_units(1.0), None); given], HOUR);
        let words = RefusalBacktestVectorized::SizesNotOneAColumn { given, columns: 1 }.to_string();
        assert_eq!(refused.err(), Some(words), "{given} sizes for one column");
    }
}

#[test]
#[should_panic(expected = "states its bar length")]
fn a_sized_run_states_its_bar_length() {
    let flat = [100.0; 3];
    let run = Sized::plain(&flat, &flat, &[1.0, NAN, NAN], order_units(1.0));
    let _ = run.run_with(&[(order_units(1.0), None)], 0);
}
