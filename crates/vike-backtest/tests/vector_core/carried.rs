//! The keys a vector run carries that a run on the core refuses (`account.multiplier`,
//! `risk.liquidation_buffer`), so no parity row can hold them: each is held at the door
//! instead, by what the record shows when the profile states it and when it does not. The laws themselves are held
//! in the kernel's own crate; this holds that the door hands the key over.

use vike_marketdata::PerpMetric;

use super::*;

/// The kernel's record of `case` over `held`, the profile first handed to `prepare`.
fn vector_with(case: &Case, held: &Store, prepare: fn(&mut ProfileBacktest)) -> TradingRecord {
    let mut profile = profile(&case.text(Route::Vector));
    prepare(&mut profile);
    run_backtest(&profile, Arc::clone(held)).unwrap_or_else(|e| panic!("{e}"))
}

/// `account.multiplier`: one unit is worth the price times it, so each round trip of the same units makes exactly
/// twice the PnL at a multiplier of two.
#[test]
fn the_accounts_multiplier_reaches_the_kernel() {
    let params = rows::params("order_units = 1.0", "");
    let case = Case { params: &params, ..CASE };
    let held = store_of(&case);
    let plain = vector_with(&case, &held, |_| {});
    let doubled = vector_with(&case, &held, |p| p.account.multiplier = 2.0);
    assert!(plain.n_trades > 0 && plain.n_trades == doubled.n_trades, "the same round trips");
    for (one, two) in plain.trades.iter().zip(&doubled.trades) {
        assert_eq!(one.size.to_bits(), two.size.to_bits(), "the same units");
        assert_eq!((2.0 * one.pnl).to_bits(), two.pnl.to_bits(), "twice the PnL a unit");
    }
    // the closed-trade block books at the same value (the core refuses the key, so no parity row holds it)
    let rows = |record: &TradingRecord| record.closed_trades.clone().unwrap_or_default().trades;
    let (one, two) = (rows(&plain), rows(&doubled));
    assert!(
        !one.is_empty() && one.len() == two.len(),
        "the same rows: {} and {}",
        one.len(),
        two.len()
    );
    for (one, two) in one.iter().zip(&two) {
        assert_eq!((2.0 * one.net).to_bits(), two.net.to_bits(), "twice a free row's net a unit");
    }
}

/// A price that falls one percent a bar from 100, on [`CASE`]'s hours.
fn falling() -> Vec<Bar> {
    let bars = lcg_bars(CASE.bars + 1, SEED).into_iter().enumerate();
    bars.map(|(i, bar)| {
        let open = 100.0 * 0.99_f64.powi(i as i32);
        let close = open * 0.99;
        Bar { open, high: open, low: close, close, ..bar }
    })
    .collect()
}

/// `risk.maint_margin` arms the core's margin call and `risk.liquidation_buffer` is its buffer: a long of about
/// three times the capital, held down a falling price to its own close at bar 41. With no key the law is asked
/// nothing and the long runs to that close; with the rate stated the law closes part of it before; and a wider
/// buffer lets it run longer before the first forced close (the law acts when the margin in use passes the equity
/// times one plus the buffer).
#[test]
fn risk_maint_margin_arms_the_margin_call_and_the_buffer_is_the_laws() {
    let plan = format!("L{}C", ".".repeat(39));
    let params = format!("plan = \"{plan}\"\nsize = {{ order_units = 3000.0 }}\n");
    let held = store(&[(Venue::User, CASE.symbol, HOURLY, &falling())]);
    let first_exit = |tables: &str| {
        let record = vector_with(&Case { params: &params, tables, ..CASE }, &held, |_| {});
        let exits = record.trades.iter().map(|t| t.exit_timestamp);
        (exits.min().expect("the long was closed"), record.n_trades)
    };
    let own_close = START + 41 * HOUR;
    assert_eq!(first_exit(""), (own_close, 1), "no key: the long runs to its own close");
    let (narrow, _) = first_exit("[risk]\nmaint_margin = 0.05\n");
    let (wide, _) = first_exit("[risk]\nmaint_margin = 0.05\nliquidation_buffer = 0.5\n");
    assert!(narrow < wide, "a wider buffer acts later: {narrow} then {wide}");
    assert!(wide < own_close, "and both before the long's own close: {wide} then {own_close}");
}

/// `run.attach_funding`: the funding the profile attached is charged to the position the bar held, at that bar's
/// close. The long is filled at bar 3's open, so the settlement AT that open finds it flat (it is bar 2's) and the
/// one at bar 5's open is bar 4's, which held one unit. Without the key nothing is charged.
#[test]
fn attached_funding_is_charged_to_the_bar_that_held_the_position() {
    let bars = lcg_bars(CASE.bars + 1, SEED);
    let rate = |at: i64| PerpMetric { ts: at, funding_rate: Some(0.01), ..PerpMetric::default() };
    let origin = || SeriesOrigin::venue(Venue::Binance);
    let memory = HistoryStoreMemory::new();
    memory.append_bars(origin(), "BTCUSDT.P", HOURLY, &bars, None).expect("the double stores bars");
    let rates = [rate(START + 3 * HOUR), rate(START + 5 * HOUR)];
    memory.append_perp_metrics(origin(), "BTCUSDT.P", &rates, None).expect("and funding rows");
    let held: Store = Arc::new(memory);

    let params = "plan = \"..L\"\nsize = { order_units = 1.0 }\n";
    let case = Case { venue: "binance", symbol: "BTCUSDT.P", params, ..CASE };
    let unattached = vector_with(&case, &held, rows::binance_perp);
    assert_eq!(unattached.funding_paid, 0.0, "no key, no funding");
    let attached = vector_with(&case, &held, |p| {
        rows::binance_perp(p);
        p.run.attach_funding = Some(true);
    });
    let owed = -(bars[4].close * 0.01);
    assert_eq!(
        attached.funding_paid.to_bits(),
        owed.to_bits(),
        "one unit at bar 4's close, one percent: {owed:?}, got {:?}",
        attached.funding_paid
    );
}
