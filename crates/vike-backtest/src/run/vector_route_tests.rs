//! The vector route's own laws, without the kernel: which kind of run a door reads, the account's rate law replayed
//! over a run's bars, what only the loads can refuse, and the funding as one rate a bar.

use std::sync::Arc;

use super::*;

const HOUR: i64 = 3_600_000;

const BASE: &str = r#"
[data]
venue = "user"
symbols = ["EURJPY"]
kind = "bar"
interval = "1h"
from = "0"
to = "100000"

[account]
initial_capital = 1000.0
margin_mode = "Cross"

[run]
engine = "vector"

[strategy]
file = "trend/buy_hold.rs"
"#;

fn base() -> ProfileBacktest {
    ProfileBacktest::from_toml_str(BASE).expect("BASE loads")
}

/// The id and words of a refused profile.
fn refusal_of(refused: Result<(), HarnessError>) -> (&'static str, String) {
    match refused {
        Err(HarnessError::Validation(refusal)) => (refusal.id().word(), refusal.to_string()),
        other => panic!("a refusal of the profile, got {other:?}"),
    }
}

/// An hourly USDJPY pair booking EURJPY for a dollar account: a bar at each of `hours` (hours from 0) closing at
/// `close(hour)`.
fn usdjpy(hours: impl Iterator<Item = i64>, close: fn(i64) -> f64) -> ConversionSeries {
    let bars = hours.map(|h| Bar::ohlcv(h * HOUR, close(h), close(h), close(h), close(h), 1.0));
    ConversionSeries {
        quote_currency: vike_model::currency_asset("JPY").expect("a currency code"),
        pair: "user:USDJPY:1h".into(),
        leg: vike_model::AccountPerQuoteLeg::AccountIsBase,
        interval_ms: HOUR,
        bars: Arc::new(bars.collect()),
        symbols: vec!["EURJPY".into()],
        par_where_missing: false,
    }
}

/// `engine_at` reads the kind of run and refuses a vector run by what it does not carry at the door; an event run
/// passes untouched, whatever else it states.
#[test]
fn a_door_reads_the_engine_and_refuses_a_vector_run_by_its_key() {
    let vector = base();
    let at = |p: &ProfileBacktest, door| engine_at(p.run.engine.as_deref(), p, door);
    assert_eq!(at(&vector, EventsDoor::Bars), Ok(RunEngine::Vector));
    let mut refused = base();
    refused.data.warmup = Some("20".into());
    let (id, words) = refusal_of(at(&refused, EventsDoor::Bars).map(|_| ()));
    assert_eq!(id, "profile.run.engine.vector_key");
    assert_eq!(
        words,
        "run.engine = \"vector\" does not carry data.warmup, so the run is refused rather than run without it: \
         remove it, or run it with run.engine = \"events\" (absent = events)"
    );
    // the same key on an event run is the event run's own business
    refused.run.engine = None;
    assert_eq!(at(&refused, EventsDoor::Bars), Ok(RunEngine::Events));
    refused.run.engine = Some("vectro".into());
    assert_eq!(
        refusal_of(at(&refused, EventsDoor::Bars).map(|_| ())).0,
        "profile.run.engine.unknown"
    );
}

/// Hourly bars on an hourly pair: each rate arrives one bar old at its bar's close, inside the window of two.
#[test]
fn a_pair_of_the_runs_own_interval_is_admitted_at_every_bar() {
    let pair = usdjpy(-24..100, |_| 150.0);
    let opens: Vec<i64> = (0..100).map(|h| h * HOUR).collect();
    assert_eq!(refuse_unbooked_rates(&base(), &[pair], "EURJPY", &opens, HOUR), Ok(()));
}

/// **The door always judges a rate at the bar's CLOSE** (the coordinator's decision 3): on four-hour bars over an
/// hourly pair the close in force at a bar's open is four hours old at that bar's close, past the window of two, so
/// the run is refused at its first bar as a run on the core is. Judged at the open (`bar_ms = 0`) the same rates are
/// fresh, which is the run this refusal exists to stop.
#[test]
fn four_hour_bars_on_an_hourly_pair_are_refused_as_stale_at_the_first_bar() {
    let pair = [usdjpy(-24..100, |_| 150.0)];
    let opens: Vec<i64> = (0..25).map(|k| k * 4 * HOUR).collect();
    let (id, words) = refusal_of(refuse_unbooked_rates(&base(), &pair, "EURJPY", &opens, 4 * HOUR));
    assert_eq!(id, "profile.run.engine.vector_rate");
    assert_eq!(
        words,
        "run.engine = \"vector\": the conversion rate of EURJPY is refused at the bar opening at 0 ms \
         (quote-rate-stale), as a run on the core refuses it, so the run is refused rather than booked at another \
         rate: state a conversion pair whose bars are no shorter than the run's, or one without the jump"
    );
    assert_eq!(
        refuse_unbooked_rates(&base(), &pair, "EURJPY", &opens, 0),
        Ok(()),
        "judged at the open"
    );
}

/// A rate that jumps past the account's cap is refused at the bar it arrives on, never booked.
#[test]
fn a_rate_that_jumps_past_the_cap_is_refused_at_its_bar() {
    // the bar opening at hour 40 closes at twice the price: the rate halves, past the cap, at the bar opening at 41
    let pair = [usdjpy(-24..100, |h| if h == 40 { 300.0 } else { 150.0 })];
    let opens: Vec<i64> = (0..100).map(|h| h * HOUR).collect();
    let (id, words) = refusal_of(refuse_unbooked_rates(&base(), &pair, "EURJPY", &opens, HOUR));
    assert_eq!(id, "profile.run.engine.vector_rate");
    assert!(
        words.contains(&format!("at the bar opening at {} ms (quote-rate-jump)", 41 * HOUR)),
        "{words}"
    );
}

/// Whether the pair has no bar opening at `hour`: its weekend.
fn weekend(hour: &i64) -> bool {
    (70..118).contains(hour)
}

/// A weekend the pair ALONE sleeps through offers no rate while it lasts and refuses nothing: the orders of its bars
/// are the kernel's to deny, bar by bar, as the core denies them.
#[test]
fn a_weekend_only_the_pair_misses_refuses_nothing() {
    let pair = usdjpy((-24..200).filter(|h| !weekend(h)), |_| 150.0);
    let opens: Vec<i64> = (0..200).map(|h| h * HOUR).collect();
    assert_eq!(refuse_unbooked_rates(&base(), &[pair], "EURJPY", &opens, HOUR), Ok(()));
}

/// A weekend the run sleeps through WITH its pair is refused, as the core's loop refuses it: the pair's last close
/// before the weekend arrives at the run's first bar after it, two days old.
#[test]
fn a_weekend_the_run_sleeps_through_with_its_pair_is_refused_as_the_core_refuses_it() {
    let pair = usdjpy((-24..200).filter(|h| !weekend(h)), |_| 150.0);
    let opens: Vec<i64> = (0..200).filter(|h| !weekend(h)).map(|h| h * HOUR).collect();
    let (id, words) = refusal_of(refuse_unbooked_rates(&base(), &[pair], "EURJPY", &opens, HOUR));
    assert_eq!(id, "profile.run.engine.vector_rate");
    assert!(
        words.contains(&format!("at the bar opening at {} ms (quote-rate-stale)", 118 * HOUR)),
        "{words}"
    );
}

/// A run no pair books, and a pair that books another symbol, replay nothing.
#[test]
fn a_run_no_pair_books_replays_nothing() {
    let opens: Vec<i64> = (0..25).map(|k| k * 4 * HOUR).collect();
    assert_eq!(refuse_unbooked_rates(&base(), &[], "EURJPY", &opens, 4 * HOUR), Ok(()));
    let other = ConversionSeries { symbols: vec!["GBPJPY".into()], ..usdjpy(-24..100, |_| 150.0) };
    assert_eq!(refuse_unbooked_rates(&base(), &[other], "EURJPY", &opens, 4 * HOUR), Ok(()));
}

/// What only the loads can say is refused by the same family: pairs of two intervals by their own id, a coin-margined
/// symbol, an option commission and an input by their words.
#[test]
fn what_the_loads_state_and_the_kernel_lacks_is_refused() {
    let p = base();
    let refused = |state: fn(&mut StrategyEngineConfig)| {
        let mut params = StrategyEngineConfig::default();
        state(&mut params);
        refusal_of(refuse_unbuilt_loaded(&p, &params))
    };
    assert_eq!(refuse_unbuilt_loaded(&p, &StrategyEngineConfig::default()), Ok(()));
    let (id, _) = refused(|c| {
        c.conversions.push(usdjpy(0..1, |_| 150.0));
        c.conversions.push(ConversionSeries { interval_ms: 24 * HOUR, ..usdjpy(0..1, |_| 150.0) });
    });
    assert_eq!(id, "profile.run.engine.vector_conversion");
    let one_interval = |c: &mut StrategyEngineConfig| {
        c.conversions.push(usdjpy(0..1, |_| 150.0));
        c.conversions.push(usdjpy(0..1, |_| 150.0));
    };
    let mut params = StrategyEngineConfig::default();
    one_interval(&mut params);
    assert_eq!(refuse_unbuilt_loaded(&p, &params), Ok(()), "pairs of one interval run");
    let (id, words) = refused(|c| c.coin_volume.push("EURJPY".into()));
    assert_eq!(id, "profile.run.engine.vector_key");
    assert!(words.contains("does not carry a coin-margined symbol of data.symbols"), "{words}");
    let (_, words) = refused(|c| c.commission_underlyings.push(("OPT".into(), "EURJPY".into())));
    assert!(words.contains("does not carry the strategy file's option commission"), "{words}");
    let (_, words) = refused(|c| {
        c.inputs.series.push(vike_simulator::InputSeries {
            name: "binance:ETHUSDT:1h".into(),
            interval_ms: HOUR,
            bars: Vec::new(),
            perp_metrics: Vec::new(),
            of_symbol: None,
        });
    });
    assert!(words.contains("does not carry strategy.inputs"), "{words}");
}

/// A funding point is owed by the bar that opened last before it: a settlement at a bar's own open is the bar
/// before's, points of one bar add up, and a point outside the run charges nothing.
#[test]
fn funding_is_one_rate_a_bar_owed_by_the_bar_that_held_the_position() {
    let point = |timestamp_ms: i64, rate: f64| FundingRatePoint {
        timestamp_ms,
        rate,
        premium: None,
        mark: None,
    };
    let opens = [0, HOUR, 2 * HOUR];
    let points = [
        point(0, 0.5),            // at the first open: nothing was held before the run
        point(HOUR, 0.01),        // at the second bar's open: the first bar's
        point(HOUR + 1, 0.02),    // inside the second bar
        point(2 * HOUR, 0.03),    // at the third bar's open: the second bar's too
        point(3 * HOUR, 0.04),    // at the last close: the third bar's
        point(3 * HOUR + 1, 0.9), // after the run
    ];
    let rates = funding_of(&points, &opens, HOUR);
    assert_eq!(rates, [0.01, 0.02 + 0.03, 0.04]);
    assert_eq!(funding_of(&[], &opens, HOUR), [0.0; 3]);
    assert!(funding_of(&points, &[], HOUR).is_empty());
}
