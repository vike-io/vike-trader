//! The spec's rows 8 and 9: a yen cross on a dollar account, booked through its conversion pair (decision 0243), on
//! the kernel and on the core. The series are `crate::events_core::conversion`'s own: the cross every hour, the pair
//! from a day before the window, closed every weekend.
//!
//! - Row 8 holds that the door tells the kernel the bar's length: a rate's age is judged at the deciding bar's CLOSE,
//!   so the openings a weekend's stale rate denies are the core's, stamp for stamp. Judged at the open (no length)
//!   the kernel would deny a bar late at the start of every weekend.
//! - Row 9 holds that a run the core refuses for a rate is refused by the vector door too, at the bar the core's loop
//!   refuses the rate at and in the law's word, before the kernel books anything at another rate.

use super::*;

/// Hours each run reads: two of the pair's weekends, whose denials the core keeps whole (its newest 32).
const N: usize = 400;
const CROSS: &str = "BTCJPY";
/// The pair's weekend is no hole to the data plan.
const COVERAGE: &str = "require_coverage = true\nmax_gap = \"3d\"\n";
const PAIR: &str = "[account.conversion]\nJPY = \"user:USDJPY:1h\"\n";
/// An entry every fourth bar and a close two bars after it: an opening for every weekend to deny.
const PLAN: &str = "plan = \"L.C.\"\nrepeat = true\nsize = { order_units = 1.0 }\n";

/// Whether the pair has no bar opening `hour` hours after [`START`] (a Wednesday's midnight): its weekend, Friday
/// 22:00 to Sunday 22:00.
fn weekend(hour: i64) -> bool {
    (70..118).contains(&hour.rem_euclid(168))
}

fn every_hour(_: i64) -> bool {
    false
}

/// `traded` (the cross's bars, at `interval`) and the hourly pair from a day before [`START`] to the bar opening at
/// the window's end, its bars at an hour `missing` names left out and each price times `scale` of its hour.
fn converted_store(
    traded: &[Bar],
    interval: BarInterval,
    missing: fn(i64) -> bool,
    scale: fn(i64) -> f64,
) -> Store {
    let pair: Vec<Bar> = lcg_bars(N + 25, SEED ^ 0x5eed)
        .into_iter()
        .map(|b| {
            let timestamp = b.timestamp - 24 * HOUR;
            let k = scale((timestamp - START) / HOUR);
            Bar {
                timestamp,
                open: b.open * k,
                high: b.high * k,
                low: b.low * k,
                close: b.close * k,
                ..b
            }
        })
        .filter(|b| !missing((b.timestamp - START) / HOUR))
        .collect();
    store(&[(Venue::User, CROSS, interval, traded), (Venue::User, "USDJPY", HOURLY, &pair)])
}

/// The hourly cross over [`N`] hours, booked through the pair.
const HOURLY_CROSS: Case<'static> =
    Case { symbol: CROSS, bars: N, data: COVERAGE, params: PLAN, tables: PAIR, ..CASE };

/// When `record` dropped an order because its conversion rate was stale: each drop's stamp, the instant it was judged
/// at.
fn stale_drops(record: &TradingRecord) -> Vec<i64> {
    let stale =
        vike_errors::KeptError::from(vike_model::RefusalOrderDenial::QuoteRateStale.error_code());
    let stale = stale.id().0;
    drops(record).into_iter().filter(|drop| drop.2 == stale).map(|drop| drop.1).collect()
}

/// **Row 8**. EQUAL: the openings denied, each at the instant the core judged it (the pair's last close before the
/// weekend is at hour 70 of the week, so with a window of twice its hour a decision judged at a close up to hour 72
/// is fresh and one judged at hour 73 to 119 is stale); every trade; the equity after every bar (row 13).
#[test]
fn row_8_a_yen_cross_is_denied_its_openings_at_the_bars_the_core_denies_them() {
    let held = converted_store(&lcg_bars(N + 1, SEED), HOURLY, weekend, |_| 1.0);
    let ran = |route| run(&HOURLY_CROSS, route, &held).unwrap_or_else(|e| panic!("{route:?}: {e}"));
    let (vector, core) = (ran(Route::Vector), ran(Route::Core));
    let (denied, denied_on_core) = (stale_drops(&vector), stale_drops(&core));
    assert!(!denied.is_empty(), "a weekend's stale rate denied an opening");
    assert_eq!(denied, denied_on_core, "the kernel's denials, then the core's");
    for at in &denied {
        let hour_of_week = ((at - START) / HOUR).rem_euclid(168);
        assert!((73..=119).contains(&hour_of_week), "denied at hour {hour_of_week} of its week");
    }
    assert!(vector.n_trades > 0, "the plan traded between the weekends");
    assert_trades_alike("row 8", &vector, &core);
    assert_equity_alike("row 8", &vector, &core);
}

/// **Row 8**, the sizes worked out from money, on the same cross. EQUAL: each trade's quantity, bit for bit, with its
/// prices, PnL and commission; the openings a weekend's stale rate denies, stamp for stamp; and the equity after
/// every bar. Both hand the sizing law one unit's value in the ACCOUNT's currency (the cross's price at the pair's
/// rate), so the money buys that money: a cross near 30,000 yen at a pair near 30,759 yen a dollar is about a dollar
/// a unit, hundreds of units for 1000 dollars, never the thirtieth of a unit the cross's own price gives at no rate
/// (the core's answer until #5073, when the door refused this profile).
#[test]
fn row_8_a_size_from_money_on_a_yen_cross_is_the_same_quantity_on_both() {
    let held = converted_store(&lcg_bars(N + 1, SEED), HOURLY, weekend, |_| 1.0);
    for size in ["order_value = 1000.0", "percent_of_equity = 10.0"] {
        let params = format!("plan = \"L.C.\"\nrepeat = true\nsize = {{ {size} }}\n");
        let case = Case { params: &params, ..HOURLY_CROSS };
        let ran =
            |route| run(&case, route, &held).unwrap_or_else(|e| panic!("{size}, {route:?}: {e}"));
        let (vector, core) = (ran(Route::Vector), ran(Route::Core));
        let first = vector.trades.first().unwrap_or_else(|| panic!("{size}: the plan traded")).size;
        assert!(first > 100.0, "{size}: the money at the pair's rate, not at no rate: {first:?}");
        let (denied, denied_on_core) = (stale_drops(&vector), stale_drops(&core));
        assert!(!denied.is_empty(), "{size}: a weekend's stale rate denied an opening");
        assert_eq!(denied, denied_on_core, "{size}: the kernel's denials, then the core's");
        assert_trades_alike(size, &vector, &core);
        assert_equity_alike(size, &vector, &core);
    }
}

/// The refusal of a run on the core whose engine refused a rate.
fn refused_on_core() -> HarnessError {
    let (word, key) = (EventsEngine::Core, "account.conversion".to_string());
    HarnessError::from(RefusalBacktestProfile::RunEventsCoreConversion { word, key })
}

/// The vector door's refusal of the same run: the law's word, and the open of the bar the rate arrived at.
fn refused_at_the_door(why: &str, hour: i64) -> HarnessError {
    let (symbol, why) = (CROSS.to_string(), why.to_string());
    let at_ms = START + hour * HOUR;
    HarnessError::from(RefusalBacktestProfile::RunEngineVectorRate { symbol, why, at_ms })
}

/// **Row 9**, four-hour bars on an hourly pair: the close in force at a bar's open is four hours old at that bar's
/// close, past the pair's window of two. EQUAL: both refuse the run; the door at the first bar, in the law's word.
#[test]
fn row_9_bars_longer_than_the_pairs_window_refuse_the_run_as_the_core_refuses_it() {
    let four_hours = BarInterval::Time { count: 4, unit: TimeUnit::Hour };
    let traded: Vec<Bar> = lcg_bars(N / 4 + 1, SEED)
        .into_iter()
        .enumerate()
        .map(|(i, b)| Bar { timestamp: START + i as i64 * 4 * HOUR, ..b })
        .collect();
    let held = converted_store(&traded, four_hours, every_hour, |_| 1.0);
    let case = Case { interval: "4h", step: 4 * HOUR, bars: N / 4, ..HOURLY_CROSS };
    assert_eq!(refused(run(&case, Route::Core, &held)), refused_on_core());
    assert_eq!(
        refused(run(&case, Route::Vector, &held)),
        refused_at_the_door("quote-rate-stale", 0)
    );
}

/// **Row 9**, a rate that jumps past the account's cap in one step (`vike_execution::MAX_QUOTE_RATE_STEP`): the
/// pair trebles from hour 200, so the close of its bar opening then arrives at the bar opening at hour 201. EQUAL:
/// both refuse the run; the door at that bar, in the law's word.
#[test]
fn row_9_a_rate_past_the_cap_refuses_the_run_as_the_core_refuses_it() {
    let trebled = |hour: i64| if hour >= 200 { 3.0 } else { 1.0 };
    let held = converted_store(&lcg_bars(N + 1, SEED), HOURLY, every_hour, trebled);
    assert_eq!(refused(run(&HOURLY_CROSS, Route::Core, &held)), refused_on_core());
    assert_eq!(
        refused(run(&HOURLY_CROSS, Route::Vector, &held)),
        refused_at_the_door("quote-rate-jump", 201)
    );
}
