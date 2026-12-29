//! **Currency conversion in the vectorized kernel** (decision 0243): `VectorBacktestEngine::run_with_conversions`,
//! held to the LAW it books by, never to another engine's code. The reference of every expected number is a
//! call of the law itself: `vike_execution::ConversionSeries` for the rate of a moment,
//! `vike_model::ContractValue::in_account` / `units_worth` / `unrealized_pnl` and `TradeFold::apply_value` for
//! the money, `vike_fills::broker_sim::commission` then `AccountPerQuote::to_account` for a commission priced
//! on the fill's value (`vike_fills::broker_sim::commission` alone for a money amount the run states),
//! `vike_execution::delta_equity` for the equity. No tolerance: a number is compared by its bits. The decimal a
//! person computes by hand (4,687.5 units, 117.1875 dollars) stands beside the bits to `HAND`, because `1/150`
//! is no binary fraction; it never replaces them.
//!
//! What each test holds (the kernel's module doc, "Currency conversion"):
//!
//! 1. `no_conversion_is_the_plain_run_bit_for_bit`: an empty list, a pair at par, a pair naming no column and a
//!    converted column that never trades are `VectorBacktestEngine::run`, bit for bit.
//! 2. `a_yen_quoted_column_books_in_dollars_at_the_rate_of_each_bar`: sizing, the mark and the close each at
//!    the rate of its own bar (the close-time rate, never the entry rate), and what the plain run prints.
//! 3. `a_percent_commission_is_priced_in_the_quote_currency_and_booked_at_its_fills_rate`: a percent.
//! 4. `a_money_amount_commission_is_the_accounts_money_as_stated`: `per_order` and `per_contract` are booked as
//!    the fill law states them, with no rate (`vike_model::Commission::is_in_account_currency`).
//! 5. `before_the_pairs_first_close_nothing_opens`: no rate is no opening, one drop; the next rate opens.
//! 6. `a_stale_rate_denies_an_opening_and_never_a_reduce`: past twice the pair's interval an opening and a flip
//!    (whole) are dropped, a full close and a partial reduce fill at the last rate; exactly twice is not stale,
//!    and a delta decided before the rate went stale books at the next bar whatever the rate's age.
//! 7. `a_one_to_one_series_books_at_par_where_it_has_no_rate`: the declared exception is never stale.
//!    And `a_rate_is_judged_at_the_deciding_bars_close`: a run that states its bar length judges a rate's age at
//!    the deciding bar's close (the core's clock), one bar before a run that states none (tests 5 and 6, at the
//!    open).
//! 8. `a_constant_power_of_two_rate_is_an_exact_change_of_unit` (a property): at a rate `2^k` every number is
//!    the plain run's times that rate, bit for bit, and every quantity is the plain run's.
//! 9. `a_schedules_minimum_is_priced_in_the_quote_currency_and_booked_at_its_fills_rate`: a schedule's minimum
//!    no unit names, stated by the run or given by a kept row that names no currency, is quote money, booked by
//!    the ONE rule the engine's account books a fill's commission by (`vike_model::commission_in_account`).
//! 10. `a_kept_rows_minimum_in_the_accounts_currency_books_as_the_accounts_money_at_every_rate`: a kept row that
//!     names the account's currency for its money amount (ibkr's FX minimum of 2.00, dollars: the owner's word of
//!     2026-12-27) books that amount at every rate, by the ONE law (`CommissionSchedule::in_quote`); a row with no
//!     money amount, and a run that states its own commission, are what they were, bit for bit.
//!
//! The stale-rate instants are also held to a RUN on the core, over a gapped pair:
//! `crates/vike-backtest/tests/events_core/conversion.rs`'s
//! `the_vector_kernel_denies_openings_at_the_cores_instants_across_a_gap_in_its_pair`.
//!
//! FAILURE POLICY: a counterexample of the property is a finding about the kernel (never bend a bound to pass
//! it, decision 0021); commit its seed beside this file as `conversion.proptest-regressions`.
//!
//! ```text
//! <cargo> test -p vike-backtest-vectorized --test conversion
//! ```

use std::sync::Arc;

use proptest::prelude::*;
use vike_analytics::TradingRecord;
use vike_backtest_vectorized::{Matrix, VectorBacktestEngine};
use vike_execution::{ConversionSeries, delta_equity};
use vike_fills::broker_sim::commission;
use vike_fills::costs::commission_schedule_of;
use vike_marketdata::Bar;
use vike_model::{
    AccountPerQuote, AccountPerQuoteLeg, Asset, Commission, CommissionSchedule, ContractValue,
    Costs, OrderCommissions, OrderDrop, RefusalOrderDenial, TradeFold, commission_in_account,
};

const HOUR: i64 = 3_600_000;
const CASH: f64 = 10_000.0;
/// How near a decimal worked by hand stands to the law's bits (the module doc): never a parity bound.
const HAND: f64 = 1e-9;

/// A run that charges `commission` and no slippage.
fn charged(commission: Commission) -> Costs {
    Costs { commission, commission_set: false, slippage: None, slippage_set: false }
}

/// An hourly pair of `closes`, each `(open time, close)`, booking `symbols`.
fn pair(
    leg: AccountPerQuoteLeg,
    closes: &[(i64, f64)],
    symbols: &[&str],
    par_where_missing: bool,
) -> ConversionSeries {
    ConversionSeries {
        quote_currency: if par_where_missing {
            Asset::USDT
        } else {
            vike_model::currency_asset("JPY").expect("a currency code")
        },
        pair: "test:PAIR:1h".into(),
        leg,
        interval_ms: HOUR,
        bars: Arc::new(closes.iter().map(|&(ts, c)| Bar::ohlcv(ts, c, c, c, c, 1.0)).collect()),
        symbols: symbols.iter().map(|s| (*s).to_string()).collect(),
        par_where_missing,
    }
}

/// USDJPY on a dollar account: the account is the pair's base, so a close of 150 is `1/150` dollar a yen.
fn usdjpy(closes: &[(i64, f64)], symbols: &[&str]) -> ConversionSeries {
    pair(AccountPerQuoteLeg::AccountIsBase, closes, symbols, false)
}

/// The kernel's one contract (linear, unit 1) in dollars at a USDJPY close of `mid`: the law's own call.
fn in_dollars(mid: f64) -> ContractValue {
    let rate = AccountPerQuote::of_mid(AccountPerQuoteLeg::AccountIsBase, mid).expect("a rate");
    ContractValue::linear(1.0).in_account(rate.get()).expect("a value")
}

/// The run's inputs: `names.len()` columns over the bars opening at `ts`, each matrix row-major.
struct Inputs<'a> {
    ts: &'a [i64],
    names: &'a [&'a str],
    opens: &'a [f64],
    closes: &'a [f64],
    weights: &'a [f64],
}

impl Inputs<'_> {
    fn matrix(&self, cells: &[f64]) -> Matrix {
        Matrix::new(cells.to_vec(), self.ts.len(), self.names.len())
    }

    fn zeros(&self) -> Matrix {
        self.matrix(&vec![0.0; self.ts.len() * self.names.len()])
    }

    fn names(&self) -> Vec<String> {
        self.names.iter().map(|n| (*n).to_string()).collect()
    }

    /// `VectorBacktestEngine::run_with_conversions`, with the trade list, a rate's age judged at the deciding bar's
    /// open (no bar length stated).
    fn converted(
        &self,
        costs: &Costs,
        cash: f64,
        conversions: &[ConversionSeries],
    ) -> TradingRecord {
        self.converted_over(costs, cash, conversions, 0)
    }

    /// [`Self::converted`] over bars `bar_ms` long: a rate's age judged at the deciding bar's close.
    fn converted_over(
        &self,
        costs: &Costs,
        cash: f64,
        conversions: &[ConversionSeries],
        bar_ms: i64,
    ) -> TradingRecord {
        self.converted_with(costs, cash, conversions, bar_ms, &[], &[])
    }

    /// [`Self::converted_over`] with each column's venue table schedule for its kept row (`kept_row_commissions`:
    /// one a column, or empty) and whether that row states its money amount in the account's currency
    /// (`in_account_currency`: a column past its end states none).
    fn converted_with(
        &self,
        costs: &Costs,
        cash: f64,
        conversions: &[ConversionSeries],
        bar_ms: i64,
        kept_row_commissions: &[Option<CommissionSchedule>],
        in_account_currency: &[bool],
    ) -> TradingRecord {
        VectorBacktestEngine::run_with_conversions(
            &self.matrix(self.opens),
            &self.matrix(self.closes),
            &self.zeros(),
            &self.zeros(),
            self.ts,
            &self.matrix(self.weights),
            costs,
            cash,
            1.0,
            &self.names(),
            true,
            conversions,
            bar_ms,
            kept_row_commissions,
            in_account_currency,
        )
        .expect("no slippage table to refuse")
    }

    /// `VectorBacktestEngine::run`, the entry that knows no currency.
    fn plain(&self, costs: &Costs, cash: f64) -> TradingRecord {
        VectorBacktestEngine::run(
            &self.matrix(self.opens),
            &self.matrix(self.closes),
            &self.zeros(),
            &self.zeros(),
            self.ts,
            &self.matrix(self.weights),
            costs,
            cash,
            1.0,
            Some(&self.names()),
            true,
        )
        .expect("no slippage table to refuse")
    }
}

fn dropped(record: &TradingRecord) -> (&[OrderDrop], &[i64]) {
    let simulator = record.simulator().expect("a backtest's record");
    (&simulator.dropped, &simulator.dropped_at)
}

/// A delta a stale or absent rate denied, as the record carries it.
fn stale_drop(symbol: &str, size: f64, weight: f64) -> OrderDrop {
    OrderDrop {
        symbol: symbol.into(),
        reason: RefusalOrderDenial::QuoteRateStale.error_code().into(),
        size,
        weight,
    }
}

/// Every number of `left` is `right`'s times `scale`, bit for bit, and every quantity, price and time is
/// `right`'s: at `scale` 1.0, the two records are one.
fn assert_scaled(left: &TradingRecord, right: &TradingRecord, scale: f64, what: &str) {
    let bits = |x: f64| x.to_bits();
    assert_eq!(left.equity_curve.len(), right.equity_curve.len(), "{what}: curve lengths");
    for (t, (l, r)) in left.equity_curve.iter().zip(&right.equity_curve).enumerate() {
        assert_eq!(bits(*l), bits(scale * r), "{what}: equity[{t}] {l} vs {scale} x {r}");
    }
    assert_eq!(bits(left.final_equity), bits(scale * right.final_equity), "{what}: final equity");
    assert_eq!(bits(left.funding_paid), bits(scale * right.funding_paid), "{what}: funding");
    assert_eq!(left.n_trades, right.n_trades, "{what}: trade counts");
    assert_eq!(left.trades.len(), right.trades.len(), "{what}: trade lists");
    for (i, (l, r)) in left.trades.iter().zip(&right.trades).enumerate() {
        assert_eq!(bits(l.size), bits(r.size), "{what}: trade {i} size {} vs {}", l.size, r.size);
        assert_eq!(
            bits(l.pnl),
            bits(scale * r.pnl),
            "{what}: trade {i} pnl {} vs {}",
            l.pnl,
            r.pnl
        );
        assert_eq!(
            bits(l.commissions),
            bits(scale * r.commissions),
            "{what}: trade {i} commissions"
        );
        assert_eq!(
            (bits(l.entry_price), bits(l.exit_price), l.entry_timestamp, l.exit_timestamp),
            (bits(r.entry_price), bits(r.exit_price), r.entry_timestamp, r.exit_timestamp),
            "{what}: trade {i} prices and times"
        );
        assert_eq!((&l.symbol, l.is_long), (&r.symbol, r.is_long), "{what}: trade {i} side");
    }
    assert_eq!(dropped(left), dropped(right), "{what}: drops");
}

/// Two columns over six hourly bars that open, add, reduce, flip and close, charged a percent commission and a
/// slippage fraction: every branch of the plain arithmetic.
#[test]
fn no_conversion_is_the_plain_run_bit_for_bit() {
    let ts: Vec<i64> = (1..=6).map(|i| i * HOUR).collect();
    let nan = f64::NAN;
    let opens = [160.0, 1.10, 161.5, 1.12, 159.0, 1.09, 163.25, 1.15, 162.0, 1.11, 165.5, 1.13];
    let closes = [161.0, 1.11, 160.0, 1.10, 162.5, 1.14, 164.0, 1.12, 163.0, 1.10, 166.0, 1.14];
    let traded = [0.5, -0.3, 0.8, nan, 0.2, 0.4, -0.6, 0.0, 0.0, 0.25, nan, nan];
    let costs = Costs {
        slippage: Some(vike_model::ProfileEngineSlippage {
            model: vike_model::SlippageModel::Percent,
            value: Some(0.0003),
            ticks: None,
            tick: None,
            base: None,
            exec_time: None,
            window: None,
            gamma: None,
            eta: None,
        }),
        ..charged(Commission::percent(0.07))
    };
    let names = ["EURJPY", "EURUSD"];
    let run = Inputs { ts: &ts, names: &names, opens: &opens, closes: &closes, weights: &traded };
    let plain = run.plain(&costs, CASH);
    assert!(plain.n_trades >= 4, "the schedule closes on both columns: {}", plain.n_trades);

    assert_scaled(&run.converted(&costs, CASH, &[]), &plain, 1.0, "an empty list");
    // A pair whose every close is 1.0: `ContractValue::in_account(1.0)` is the value itself.
    let hours: Vec<(i64, f64)> = (0..6).map(|i| (i * HOUR, 1.0)).collect();
    let at_par = pair(AccountPerQuoteLeg::QuoteIsBase, &hours, &names, false);
    assert_scaled(&run.converted(&costs, CASH, &[at_par]), &plain, 1.0, "a pair at par");
    // A pair that names no column converts nothing: every column takes the converting loop's bare value.
    let yen: Vec<(i64, f64)> = (0..6).map(|i| (i * HOUR, 150.0 + i as f64)).collect();
    let elsewhere = usdjpy(&yen, &["GBPJPY"]);
    assert_scaled(
        &run.converted(&costs, CASH, &[elsewhere]),
        &plain,
        1.0,
        "a pair naming no column",
    );

    // A converted column that never trades leaves the other column's numbers alone.
    let idle: Vec<f64> =
        traded.iter().enumerate().map(|(i, w)| if i % 2 == 0 { nan } else { *w }).collect();
    let run = Inputs { weights: &idle, ..run };
    let converted = run.converted(&costs, CASH, &[usdjpy(&yen, &["EURJPY"])]);
    assert_scaled(&converted, &run.plain(&costs, CASH), 1.0, "an idle converted column");
}

/// The spec's worked case. EURJPY on a dollar account, USDJPY closing 150, 150, 160 on the same hourly grid,
/// no costs, 10,000 dollars, half the equity then flat.
#[test]
fn a_yen_quoted_column_books_in_dollars_at_the_rate_of_each_bar() {
    let ts = [HOUR, 2 * HOUR, 3 * HOUR];
    let series = usdjpy(&[(0, 150.0), (HOUR, 150.0), (2 * HOUR, 160.0)], &["EURJPY"]);
    let run = Inputs {
        ts: &ts,
        names: &["EURJPY"],
        opens: &[160.0, 160.0, 164.0],
        closes: &[160.0, 162.0, 164.0],
        weights: &[0.5, 0.0, f64::NAN],
    };
    let record = run.converted(&charged(Commission::None), CASH, &[series]);

    // Bar 0: half of 10,000 dollars in EURJPY at 160 yen, a yen worth 1/150 dollar.
    let units = in_dollars(150.0).units_worth(0.5 * CASH, 160.0, 1.0).expect("a rate");
    assert!((units - 4_687.5).abs() < HAND, "5,000 / (160 / 150) = 4,687.5 units: {units}");
    // Bar 1: filled at its open, 160; marked at its close, 162, at the rate in force, 1/150.
    let unrealized = in_dollars(150.0).unrealized_pnl(160.0, 162.0, units);
    assert!((unrealized - 62.5).abs() < HAND, "(162 - 160) x 4,687.5 / 150 = 62.5: {unrealized}");
    // Bar 2: closed at its open, 164, at THAT bar's rate, 1/160.
    let mut fold = TradeFold::default();
    fold.apply_value(1, units, 160.0, 0.0, ts[1], in_dollars(150.0));
    let closed = fold
        .apply_value(-1, units, 164.0, 0.0, ts[2], in_dollars(160.0))
        .closed
        .expect("a full close");
    assert!(
        (closed.pnl - 117.1875).abs() < HAND,
        "(164 - 160) x 4,687.5 / 160 = 117.1875 at the close-time rate, not 125 at the entry rate: {}",
        closed.pnl
    );

    let expected =
        [CASH, delta_equity(CASH, 0.0, 0.0, unrealized), delta_equity(CASH, 0.0, closed.pnl, 0.0)];
    for (t, (got, want)) in record.equity_curve.iter().zip(expected).enumerate() {
        assert_eq!(got.to_bits(), want.to_bits(), "equity[{t}]: {got} vs {want}");
    }
    assert_eq!(record.final_equity.to_bits(), expected[2].to_bits());
    let [trade] = record.trades.as_slice() else { panic!("one round trip: {:?}", record.trades) };
    assert_eq!(trade.size.to_bits(), units.to_bits(), "the size is real units: {}", trade.size);
    assert_eq!(trade.pnl.to_bits(), closed.pnl.to_bits(), "{} vs {}", trade.pnl, closed.pnl);
    assert_eq!((trade.entry_price, trade.exit_price), (160.0, 164.0), "prices stay in yen");
    assert_eq!(dropped(&record), (&[][..], &[][..]), "a fresh rate drops nothing");

    // What the entry that knows no currency prints for the same bars: 31.25 "units" and 125 "dollars".
    let plain = run.plain(&charged(Commission::None), CASH);
    assert_eq!((plain.trades[0].size, plain.trades[0].pnl), (31.25, 125.0));
}

/// The worked case charged a PERCENT: the fill law prices the commission on the QUOTE-currency value and the
/// kernel books it at the rate of the bar it fills on, as the event engine books it. (A money amount is the
/// next test's: the account's money, booked with no rate.)
#[test]
fn a_percent_commission_is_priced_in_the_quote_currency_and_booked_at_its_fills_rate() {
    let ts = [HOUR, 2 * HOUR, 3 * HOUR];
    let series = usdjpy(&[(0, 150.0), (HOUR, 150.0), (2 * HOUR, 160.0)], &["EURJPY"]);
    let run = Inputs {
        ts: &ts,
        names: &["EURJPY"],
        opens: &[160.0, 160.0, 164.0],
        closes: &[160.0, 162.0, 164.0],
        weights: &[0.5, 0.0, f64::NAN],
    };
    let costs = charged(Commission::percent(0.1));
    let record = run.converted(&costs, CASH, std::slice::from_ref(&series));
    let (flat, schedule) = costs.commission.engine_commission();
    // In yen, on the bare value, then times the fill bar's rate.
    let booked = |price: f64, size: f64, mid: f64| {
        let fresh = &mut OrderCommissions::default();
        let one = ContractValue::linear(1.0);
        let yen = commission(schedule, flat, flat, false, size, price, one, None, fresh);
        assert!(yen > 0.0, "the fill is charged");
        AccountPerQuote::of_mid(AccountPerQuoteLeg::AccountIsBase, mid)
            .expect("a rate")
            .to_account(yen)
    };
    let units = in_dollars(150.0).units_worth(0.5 * CASH, 160.0, 1.0).expect("a rate");
    let (entry, exit) = (booked(160.0, units, 150.0), booked(164.0, units, 160.0));
    let mut fold = TradeFold::default();
    fold.apply_value(1, units, 160.0, entry, ts[1], in_dollars(150.0));
    let closed = fold
        .apply_value(-1, units, 164.0, exit, ts[2], in_dollars(160.0))
        .closed
        .expect("a full close");
    let unrealized = in_dollars(150.0).unrealized_pnl(160.0, 162.0, units);
    let expected = [
        CASH,
        delta_equity(CASH, 0.0 - entry, 0.0, unrealized),
        delta_equity(CASH, 0.0 - entry - exit, closed.pnl, 0.0),
    ];
    for (t, (got, want)) in record.equity_curve.iter().zip(expected).enumerate() {
        assert_eq!(got.to_bits(), want.to_bits(), "equity[{t}]: {got} vs {want}");
    }
    let [trade] = record.trades.as_slice() else { panic!("one round trip") };
    assert_eq!(trade.commissions.to_bits(), closed.commissions.to_bits());
    assert_eq!(trade.commissions.to_bits(), (entry + exit).to_bits(), "both fills'");
}

/// The worked case charged a MONEY AMOUNT the run states (`per_order`, `per_contract`): the account's money, as
/// stated (`vike_model::Commission::is_in_account_currency`). Each fill books the fill law's own number with no
/// rate, at USDJPY 150 (the entry) and at 160 (the exit) alike: one dollar an order, then a cent a unit.
#[test]
fn a_money_amount_commission_is_the_accounts_money_as_stated() {
    let ts = [HOUR, 2 * HOUR, 3 * HOUR];
    let series = usdjpy(&[(0, 150.0), (HOUR, 150.0), (2 * HOUR, 160.0)], &["EURJPY"]);
    let run = Inputs {
        ts: &ts,
        names: &["EURJPY"],
        opens: &[160.0, 160.0, 164.0],
        closes: &[160.0, 162.0, 164.0],
        weights: &[0.5, 0.0, f64::NAN],
    };
    let units = in_dollars(150.0).units_worth(0.5 * CASH, 160.0, 1.0).expect("a rate");
    for (stated, amount) in
        [(Commission::per_order(1.0), 1.0), (Commission::per_contract(0.01), 0.01 * units)]
    {
        let costs = charged(stated);
        let record = run.converted(&costs, CASH, std::slice::from_ref(&series));
        // The fill law's number at each fill price is the stated amount, and it is what the account pays.
        let (flat, schedule) = costs.commission.engine_commission();
        for price in [160.0, 164.0] {
            let fresh = &mut OrderCommissions::default();
            let one = ContractValue::linear(1.0);
            let law = commission(schedule, flat, flat, false, units, price, one, None, fresh);
            assert_eq!(law.to_bits(), amount.to_bits(), "{stated:?}: the law states {law}");
        }
        let mut fold = TradeFold::default();
        fold.apply_value(1, units, 160.0, amount, ts[1], in_dollars(150.0));
        let closed = fold
            .apply_value(-1, units, 164.0, amount, ts[2], in_dollars(160.0))
            .closed
            .expect("a full close");
        let unrealized = in_dollars(150.0).unrealized_pnl(160.0, 162.0, units);
        let expected = [
            CASH,
            delta_equity(CASH, 0.0 - amount, 0.0, unrealized),
            delta_equity(CASH, 0.0 - amount - amount, closed.pnl, 0.0),
        ];
        for (t, (got, want)) in record.equity_curve.iter().zip(expected).enumerate() {
            assert_eq!(got.to_bits(), want.to_bits(), "{stated:?}: equity[{t}]: {got} vs {want}");
        }
        let [trade] = record.trades.as_slice() else { panic!("{stated:?}: one round trip") };
        assert_eq!(
            trade.commissions.to_bits(),
            (amount + amount).to_bits(),
            "{stated:?}: both fills', as stated: {}",
            trade.commissions
        );
    }
}

/// **A schedule's MINIMUM no unit names is priced in the quote currency and converts with its fill**: the one
/// commission shape the two tests above leave. A floor beside a per-contract amount and a cap is no `per_order`
/// (`vike_model::Commission::is_in_account_currency` is false of it), whether the run states the schedule or the
/// venue table gives it for a kept row that names no currency for it (one that names the account's is the next
/// test's). The fill law's number, one yen here, is the column's quote
/// money, and the engine's ONE rule (`vike_model::commission_in_account`, which
/// `crates/vike-execution/src/account/fx.rs`'s `fx_commission` books a fill's commission by) books it at the fill
/// bar's rate: 1/150 dollar at the entry and 1/160 at the exit, where `per_order = 1` is one dollar at both.
#[test]
fn a_schedules_minimum_is_priced_in_the_quote_currency_and_booked_at_its_fills_rate() {
    let ts = [HOUR, 2 * HOUR, 3 * HOUR];
    let series = usdjpy(&[(0, 150.0), (HOUR, 150.0), (2 * HOUR, 160.0)], &["EURJPY"]);
    let run = Inputs {
        ts: &ts,
        names: &["EURJPY"],
        opens: &[160.0, 160.0, 164.0],
        closes: &[160.0, 162.0, 164.0],
        weights: &[0.5, 0.0, f64::NAN],
    };
    let jpy = series.quote_currency;
    let units = in_dollars(150.0).units_worth(0.5 * CASH, 160.0, 1.0).expect("a rate");
    // 0.0001 yen a unit is under half a yen on this fill, so the one-yen minimum is the charge; the cap is far.
    let floored =
        CommissionSchedule::PerShareWithFloor { per_share: 0.0001, min: 1.0, max_percent: 0.5 };
    for (what, stated, kept_row) in [
        ("stated by the run", Commission::Schedule(floored), None),
        ("a kept row that names no currency", Commission::None, Some(floored)),
    ] {
        let costs = charged(stated);
        assert!(!costs.commission.is_in_account_currency(), "{what}: no unit names it");
        let kept: Vec<Option<CommissionSchedule>> = kept_row.into_iter().map(Some).collect();
        let record = run.converted_with(&costs, CASH, std::slice::from_ref(&series), 0, &kept, &[]);

        // The engine's side of the same two fills: the schedule by the one law, the fill law's number in the
        // column's quote, the one rule at the fill bar's rate.
        let schedule = commission_schedule_of(Some(&costs), kept_row);
        let booked = |price: f64, mid: f64| {
            let fresh = &mut OrderCommissions::default();
            let one = ContractValue::linear(1.0);
            let yen = commission(schedule, 0.0, 0.0, false, units, price, one, None, fresh);
            assert_eq!(yen, 1.0, "{what}: the minimum is the charge");
            let rate =
                AccountPerQuote::of_mid(AccountPerQuoteLeg::AccountIsBase, mid).expect("a rate");
            commission_in_account(yen, Some(jpy), Asset::USD, jpy, rate.get())
                .expect("stated in the column's quote")
        };
        let (entry, exit) = (booked(160.0, 150.0), booked(164.0, 160.0));
        assert_eq!([entry, exit], [1.0 / 150.0, 1.0 / 160.0], "{what}: a yen at each fill's rate");

        let mut fold = TradeFold::default();
        fold.apply_value(1, units, 160.0, entry, ts[1], in_dollars(150.0));
        let closed = fold
            .apply_value(-1, units, 164.0, exit, ts[2], in_dollars(160.0))
            .closed
            .expect("a full close");
        let unrealized = in_dollars(150.0).unrealized_pnl(160.0, 162.0, units);
        let expected = [
            CASH,
            delta_equity(CASH, 0.0 - entry, 0.0, unrealized),
            delta_equity(CASH, 0.0 - entry - exit, closed.pnl, 0.0),
        ];
        for (t, (got, want)) in record.equity_curve.iter().zip(expected).enumerate() {
            assert_eq!(got.to_bits(), want.to_bits(), "{what}: equity[{t}]: {got} vs {want}");
        }
        let [trade] = record.trades.as_slice() else { panic!("{what}: one round trip") };
        assert_eq!(
            trade.commissions.to_bits(),
            (entry + exit).to_bits(),
            "{what}: both fills', {} vs {entry} + {exit}",
            trade.commissions
        );
    }
}

/// **A kept row that names the ACCOUNT's currency for its money amount books that amount at every rate** (the
/// owner's word of 2026-12-27, «usd»: ibkr's FX row, 0.2 bps with a minimum of 2.00, is two DOLLARS). The worked
/// case on that row: 0.2 bps of 750,000 yen is 15 yen, under the minimum, so each fill pays the minimum. The kernel
/// writes the row in quote money at each rate it puts in force (`CommissionSchedule::in_quote`: 300 yen at 150, 320
/// at 160) and books the fill law's number at the fill bar's rate, as every schedule's: two dollars at the entry and
/// at the exit, where the same row with no currency named reads its 2.00 as 2 yen, under its 0.2 bps, and pays
/// that rate term: a tenth of a dollar a fill.
#[test]
fn a_kept_rows_minimum_in_the_accounts_currency_books_as_the_accounts_money_at_every_rate() {
    let ts = [HOUR, 2 * HOUR, 3 * HOUR];
    let series = usdjpy(&[(0, 150.0), (HOUR, 150.0), (2 * HOUR, 160.0)], &["EURJPY"]);
    let run = Inputs {
        ts: &ts,
        names: &["EURJPY"],
        opens: &[160.0, 160.0, 164.0],
        closes: &[160.0, 162.0, 164.0],
        weights: &[0.5, 0.0, f64::NAN],
    };
    let none = charged(Commission::None);
    let units = in_dollars(150.0).units_worth(0.5 * CASH, 160.0, 1.0).expect("a rate");
    let row = CommissionSchedule::BpsWithFloor { bps: 0.2, min: 2.0 };
    let pair = std::slice::from_ref(&series);
    let record = run.converted_with(&none, CASH, pair, 0, &[Some(row)], &[true]);

    // The law's side of the two fills: the row in quote money at the fill bar's rate, the fill law's number, booked
    // at that rate.
    let booked = |price: f64, mid: f64| {
        let rate = AccountPerQuote::of_mid(AccountPerQuoteLeg::AccountIsBase, mid).expect("a rate");
        let quoted = row.in_quote(rate.get()).expect("a rate the law takes");
        let fresh = &mut OrderCommissions::default();
        let one = ContractValue::linear(1.0);
        let yen = commission(Some(quoted), 0.0, 0.0, false, units, price, one, None, fresh);
        rate.to_account(yen)
    };
    let (entry, exit) = (booked(160.0, 150.0), booked(164.0, 160.0));
    assert!((entry - 2.0).abs() < HAND, "the minimum is two dollars at USDJPY 150: {entry}");
    assert!((exit - 2.0).abs() < HAND, "and two dollars at 160: {exit}");

    let mut fold = TradeFold::default();
    fold.apply_value(1, units, 160.0, entry, ts[1], in_dollars(150.0));
    let closed = fold
        .apply_value(-1, units, 164.0, exit, ts[2], in_dollars(160.0))
        .closed
        .expect("a full close");
    let unrealized = in_dollars(150.0).unrealized_pnl(160.0, 162.0, units);
    let expected = [
        CASH,
        delta_equity(CASH, 0.0 - entry, 0.0, unrealized),
        delta_equity(CASH, 0.0 - entry - exit, closed.pnl, 0.0),
    ];
    for (t, (got, want)) in record.equity_curve.iter().zip(expected).enumerate() {
        assert_eq!(got.to_bits(), want.to_bits(), "equity[{t}]: {got} vs {want}");
    }
    let [trade] = record.trades.as_slice() else { panic!("one round trip") };
    assert_eq!(trade.commissions.to_bits(), (entry + exit).to_bits(), "both fills'");

    // What it was, bit for bit: the row with no currency named (a list that marks no column, or marks it false);
    // a row with no money amount, marked or not; a run that states its own commission, whatever its row names.
    let same = |what: &str, left: &TradingRecord, right: &TradingRecord| {
        let bits =
            |r: &TradingRecord| r.equity_curve.iter().map(|e| e.to_bits()).collect::<Vec<_>>();
        assert_eq!(bits(left), bits(right), "{what}");
    };
    let unnamed = run.converted_with(&none, CASH, pair, 0, &[Some(row)], &[]);
    same(
        "marked false",
        &unnamed,
        &run.converted_with(&none, CASH, pair, 0, &[Some(row)], &[false]),
    );
    let bps = |price: f64, mid: f64| 0.2 / 10_000.0 * units * price / mid;
    assert!(
        (unnamed.trades[0].commissions - (bps(160.0, 150.0) + bps(164.0, 160.0))).abs() < HAND,
        "no currency named: 0.2 bps of each fill, over the 2 yen its minimum then is, {}",
        unnamed.trades[0].commissions
    );
    let percent = Commission::percent(0.04).schedule();
    same(
        "a row with no money amount",
        &run.converted_with(&none, CASH, pair, 0, &[percent], &[]),
        &run.converted_with(&none, CASH, pair, 0, &[percent], &[true]),
    );
    let stated = charged(Commission::percent(0.1));
    same(
        "a run that states its commission",
        &run.converted_with(&stated, CASH, pair, 0, &[Some(row)], &[]),
        &run.converted_with(&stated, CASH, pair, 0, &[Some(row)], &[true]),
    );
}

/// No rate before the pair's first close: the column opens nothing and the record says what was denied; once
/// the pair has closed a bar, the same target opens.
#[test]
fn before_the_pairs_first_close_nothing_opens() {
    let ts = [HOUR, 2 * HOUR, 3 * HOUR, 4 * HOUR];
    // The pair's first bar opens at 2h and closes at 3h, the open of bar 2.
    let series = usdjpy(&[(2 * HOUR, 150.0), (3 * HOUR, 150.0)], &["EURJPY"]);
    let run = Inputs {
        ts: &ts,
        names: &["EURJPY"],
        opens: &[160.0; 4],
        closes: &[160.0, 160.0, 160.0, 162.0],
        weights: &[0.5, f64::NAN, 0.5, f64::NAN],
    };
    let record = run.converted(&charged(Commission::None), CASH, &[series]);
    // The denied delta is sized on the value the column carries with no rate, its quote-currency one.
    let in_yen = ContractValue::linear(1.0).units_worth(0.5 * CASH, 160.0, 1.0).expect("a value");
    let (drops, at) = dropped(&record);
    assert_eq!(drops, [stale_drop("EURJPY", in_yen, 0.5)]);
    assert_eq!(at, [HOUR]);
    let units = in_dollars(150.0).units_worth(0.5 * CASH, 160.0, 1.0).expect("a rate");
    let held = delta_equity(CASH, 0.0, 0.0, in_dollars(150.0).unrealized_pnl(160.0, 162.0, units));
    assert_eq!(record.equity_curve[..3], [CASH; 3], "nothing is held before the first rate");
    assert_eq!(record.equity_curve[3].to_bits(), held.to_bits(), "bar 2's target opened at bar 3");
    assert_eq!(record.n_trades, 0);
}

/// The pair's last bar closes at 2h, so its rate is two intervals old at 4h (not stale) and stale from 5h.
/// `weights` decide on EURJPY at the bars opening 1h to 6h.
fn over_a_gap(weights: [f64; 6]) -> TradingRecord {
    let ts: Vec<i64> = (1..=6).map(|i| i * HOUR).collect();
    let run = Inputs {
        ts: &ts,
        names: &["EURJPY"],
        opens: &GAP_OPENS,
        closes: &GAP_CLOSES,
        weights: &weights,
    };
    let series = usdjpy(&[(0, 150.0), (HOUR, 150.0)], &["EURJPY"]);
    run.converted(&charged(Commission::None), CASH, &[series])
}

const GAP_OPENS: [f64; 6] = [160.0, 160.0, 161.0, 162.0, 163.0, 164.0];
const GAP_CLOSES: [f64; 6] = [160.0, 161.0, 162.0, 163.0, 164.0, 165.0];

#[test]
fn a_stale_rate_denies_an_opening_and_never_a_reduce() {
    let nan = f64::NAN;
    let last = in_dollars(150.0); // the last rate, which valuation and every later booking keep
    let sized = |weight: f64, equity: f64, close: f64| {
        last.units_worth(weight * equity, close, 1.0).expect("a rate")
    };

    // An opening decided at 4h (the rate exactly two intervals old) is queued, and books at 5h at the last
    // rate, stale by then: judged where decided, booked where filled.
    let record = over_a_gap([nan, nan, nan, 0.5, nan, nan]);
    assert_eq!(dropped(&record), (&[][..], &[][..]), "exactly twice the interval is not stale");
    let units = sized(0.5, CASH, GAP_CLOSES[3]);
    let held =
        delta_equity(CASH, 0.0, 0.0, last.unrealized_pnl(GAP_OPENS[4], GAP_CLOSES[5], units));
    assert_eq!(record.final_equity.to_bits(), held.to_bits(), "{}", record.final_equity);

    // The same opening decided at 5h is dropped: nothing is held, and the record says why.
    let record = over_a_gap([nan, nan, nan, nan, 0.5, nan]);
    let (drops, at) = dropped(&record);
    assert_eq!(drops, [stale_drop("EURJPY", sized(0.5, CASH, GAP_CLOSES[4]), 0.5)]);
    assert_eq!(at, [5 * HOUR]);
    assert_eq!((record.final_equity, record.n_trades), (CASH, 0));

    // A position opened on a fresh rate (decided at 1h, filled at 2h), then a decision at the stale 5h bar.
    let units = sized(0.5, CASH, GAP_CLOSES[0]);
    let entry = GAP_OPENS[1];
    let equity_at_5h =
        delta_equity(CASH, 0.0, 0.0, last.unrealized_pnl(entry, GAP_CLOSES[4], units));
    let decided = |weight: f64| over_a_gap([0.5, nan, nan, nan, weight, nan]);
    let realized = |size: f64| {
        let mut fold = TradeFold { size: units, average_price: entry, ..TradeFold::default() };
        fold.apply_value(-1, size, GAP_OPENS[5], 0.0, 6 * HOUR, last).closed.expect("a reduce").pnl
    };

    // A full close fills, at the last rate.
    let record = decided(0.0);
    assert_eq!(dropped(&record), (&[][..], &[][..]), "a close is never held up");
    let [trade] = record.trades.as_slice() else { panic!("one close: {:?}", record.trades) };
    assert_eq!(trade.size.to_bits(), units.to_bits());
    assert_eq!(trade.pnl.to_bits(), realized(units).to_bits(), "{}", trade.pnl);

    // A partial reduce fills too.
    let record = decided(0.25);
    assert_eq!(dropped(&record), (&[][..], &[][..]), "a reduce is never held up");
    let reduce = units - sized(0.25, equity_at_5h, GAP_CLOSES[4]);
    assert!(reduce > 0.0 && reduce < units, "a partial reduce: {reduce} of {units}");
    let [trade] = record.trades.as_slice() else { panic!("one reduce: {:?}", record.trades) };
    assert_eq!(trade.size.to_bits(), reduce.to_bits(), "{} vs {reduce}", trade.size);
    assert_eq!(trade.pnl.to_bits(), realized(reduce).to_bits(), "{}", trade.pnl);

    // A flip is denied WHOLE, never split into its closing half: the position stands.
    let record = decided(-0.5);
    let flip = units - sized(-0.5, equity_at_5h, GAP_CLOSES[4]);
    assert!(flip > units, "a flip exceeds the position: {flip} over {units}");
    let (drops, at) = dropped(&record);
    assert_eq!(drops, [stale_drop("EURJPY", flip, -0.5)]);
    assert_eq!(at, [5 * HOUR]);
    assert_eq!(record.n_trades, 0, "nothing closed");
    let held = delta_equity(CASH, 0.0, 0.0, last.unrealized_pnl(entry, GAP_CLOSES[5], units));
    assert_eq!(record.final_equity.to_bits(), held.to_bits(), "the position is held whole");

    // An add is an opening: dropped.
    let record = decided(1.0);
    let add = sized(1.0, equity_at_5h, GAP_CLOSES[4]) - units;
    assert_eq!(dropped(&record).0, [stale_drop("EURJPY", add, 1.0)]);
}

/// **A rate's age is judged at the deciding bar's CLOSE** when the run states its bar length: the live core's clock,
/// which the event engine's bar step judges by too (decision 0271), the weekend case. The pair's last bar closes at
/// 2h (its Friday's last close): an opening decided on the bar opening at 3h is judged at 4h, exactly two intervals,
/// and is queued; one decided on the bar opening at 4h is judged at 5h, three intervals, and is dropped, stamped at
/// that close, where a run that states no bar length judges it at its open, 4h, and queues it ([`over_a_gap`]).
#[test]
fn a_rate_is_judged_at_the_deciding_bars_close() {
    let nan = f64::NAN;
    let ts: Vec<i64> = (1..=6).map(|i| i * HOUR).collect();
    let series = usdjpy(&[(0, 150.0), (HOUR, 150.0)], &["EURJPY"]);
    let at_close = |weights: &[f64]| {
        let run =
            Inputs { ts: &ts, names: &["EURJPY"], opens: &GAP_OPENS, closes: &GAP_CLOSES, weights };
        run.converted_over(&charged(Commission::None), CASH, std::slice::from_ref(&series), HOUR)
    };

    let record = at_close(&[nan, nan, 0.5, nan, nan, nan]);
    assert_eq!(
        dropped(&record),
        (&[][..], &[][..]),
        "judged at 4h: twice the interval is not stale"
    );

    let record = at_close(&[nan, nan, nan, 0.5, nan, nan]);
    let sized = in_dollars(150.0).units_worth(0.5 * CASH, GAP_CLOSES[3], 1.0).expect("a rate");
    let (drops, at) = dropped(&record);
    assert_eq!(drops, [stale_drop("EURJPY", sized, 0.5)]);
    assert_eq!(at, [5 * HOUR], "stamped at the close it was judged at");
    assert_eq!((record.final_equity, record.n_trades), (CASH, 0), "nothing held");

    let at_open = over_a_gap([nan, nan, nan, 0.5, nan, nan]);
    assert_eq!(dropped(&at_open), (&[][..], &[][..]), "judged at its open, 4h, it was queued");
}

/// A USDT quote on a dollar ledger (`ConversionSeries::par_where_missing`): where the series has no rate, a
/// hole here, one USDT is one dollar, a rate that is never stale. The same hole on any other pair is stale.
#[test]
fn a_one_to_one_series_books_at_par_where_it_has_no_rate() {
    let ts: Vec<i64> = (1..=7).map(|i| i * HOUR).collect();
    let nan = f64::NAN;
    let run = Inputs {
        ts: &ts,
        names: &["BTCUSDT"],
        opens: &[100.0, 100.0, 100.0, 100.0, 100.0, 101.0, 104.0],
        closes: &[100.0, 100.0, 100.0, 100.0, 100.0, 102.0, 104.0],
        weights: &[nan, nan, nan, nan, 0.5, 0.0, nan],
    };
    let free = charged(Commission::None);
    let plain = run.plain(&free, CASH);
    assert_eq!(plain.n_trades, 1, "the schedule opens at 6h and closes at 7h");
    // Two bars at half a dollar, the last closing at 2h; from 3h on the bar that should have closed is missing.
    let bars = [(0, 0.5), (HOUR, 0.5)];
    for (what, bars) in [("a hole from 3h", &bars[..]), ("no bar at all", &[][..])] {
        let usdt = pair(AccountPerQuoteLeg::QuoteIsBase, bars, &["BTCUSDT"], true);
        let record = run.converted(&free, CASH, &[usdt]);
        // Decided at 5h and booked at 6h and 7h, all in the hole: at one to one, the plain run's bits.
        assert_scaled(&record, &plain, 1.0, what);
        assert_eq!(dropped(&record), (&[][..], &[][..]), "{what}: a par rate is never stale");
    }
    // The same bars on a pair that is not the declared exception: the opening at 5h is stale, and dropped.
    let other = pair(AccountPerQuoteLeg::QuoteIsBase, &bars, &["BTCUSDT"], false);
    let record = run.converted(&free, CASH, &[other]);
    assert_eq!(dropped(&record).1, [5 * HOUR]);
    assert_eq!(record.n_trades, 0);
}

const BARS: usize = 12;
const COLUMNS: usize = 2;

proptest! {
    #![proptest_config(ProptestConfig::with_cases(96))]

    /// A CONSTANT rate that is a power of two is an exact change of unit: scaling by `2^k` commutes with every
    /// rounding of `+ - * /`, so the converted run on `cash` is the plain run on `cash / rate` with every
    /// money number times `rate`, bit for bit, and every quantity, price and time the same. It holds the rate
    /// into each booked number at once: the sizing, the commission, the realized PnL and the mark.
    #[test]
    fn a_constant_power_of_two_rate_is_an_exact_change_of_unit(
        shift in 0_u32..=16,
        cells in prop::collection::vec(
            (50.0_f64..150.0, 50.0_f64..150.0, prop_oneof![1 => Just(f64::NAN), 3 => -1.5_f64..1.5]),
            BARS * COLUMNS,
        ),
        percent in 0.0_f64..0.2,
    ) {
        // 2^-8 to 2^8, each exact (and no platform `pow`).
        let rate = f64::from(1_u32 << shift) / 256.0;
        let ts: Vec<i64> = (1..=BARS as i64).map(|i| i * HOUR).collect();
        let column = |pick: fn(&(f64, f64, f64)) -> f64| cells.iter().map(pick).collect::<Vec<f64>>();
        let (opens, closes, weights) = (column(|c| c.0), column(|c| c.1), column(|c| c.2));
        let names = ["AAA", "BBB"];
        let run = Inputs { ts: &ts, names: &names, opens: &opens, closes: &closes, weights: &weights };
        // A QUOTE/ACCOUNT pair closing at `rate` every hour, its first bar closed by the run's first open.
        let hours: Vec<(i64, f64)> = (0..BARS as i64).map(|i| (i * HOUR, rate)).collect();
        let series = pair(AccountPerQuoteLeg::QuoteIsBase, &hours, &names, false);
        let costs = charged(Commission::percent(percent));

        let converted = run.converted(&costs, CASH, &[series]);
        let plain = run.plain(&costs, CASH / rate);
        assert_scaled(&converted, &plain, rate, &format!("rate {rate}"));
    }
}
