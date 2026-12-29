//! A history run beside a shorter interval of its symbol (a backtest's `data.detail_interval` on the core): it steps
//! at every close any member has, the shorter interval's bars judge the paper book and the arms, and the longer's are
//! data and the mount's step clock (the owner's ruling of 2026-12-09, "main is always smaller tf").

use vike_core::history::{CoreRead, StepSink};
use vike_execution::testing::RecordingClient;
use vike_order_sessions::OrderSessions;

use super::*;

const QUARTER: i64 = HOUR / 4;

/// Arms a sell stop at 95 on its first bar, then does nothing.
struct ArmStop(bool);

impl Strategy<LiveBroker<'_>> for ArmStop {
    fn on_bar(&mut self, broker: &mut LiveBroker, _bar: &Bar) {
        if !std::mem::replace(&mut self.0, true) {
            broker.submit_stop(-1, 1.0, 95.0);
        }
    }
}

/// Each step's close, and how many orders the book had been handed by then.
#[derive(Default)]
struct Steps(Vec<(i64, usize)>);

impl StepSink<RecordingClient<OrderSessions>> for Steps {
    fn step(&mut self, ts: i64, read: CoreRead<'_, RecordingClient<OrderSessions>>) {
        self.0.push((ts, read.engine(0).client.submissions.len()));
    }
}

/// BTCUSDT's series of `interval`, as a test files it.
fn btc(interval: &str) -> vike_model::SeriesKey {
    vike_model::SeriesKey::from_words("sim", "BTCUSDT", interval).expect("a roster venue")
}

/// `n` BTCUSDT bars `width` wide from `start`: open and close 100, high 101, the `k`-th's low `low(k)`.
fn flat_bars(start: i64, width: i64, n: i64, low: impl Fn(i64) -> f64) -> Arc<Vec<Bar>> {
    let symbol = Some(vike_marketdata::Symbol::new("BTCUSDT"));
    let bar =
        |k: i64| Bar { symbol, ..Bar::ohlcv(start + k * width, 100.0, 101.0, low(k), 100.0, 1.0) };
    Arc::new((0..n).map(bar).collect())
}

/// A stepper from `start` mounting [`ArmStop`] and a reader (whose steps land in `reads`) on BTCUSDT 1h.
fn stop_stepper(reads: &Reads, start: i64) -> CoreStepper<RecordingClient<OrderSessions>> {
    let mut stop = mount_of(Venue::Sim, "BTCUSDT", "1h", Box::new(ArmStop(false)));
    stop.controller_id = Some("stop".to_string());
    let reader = Box::new(ReadAccount { label: "1h", reads: Arc::clone(reads), buy: false });
    let mut hours = mount_of(Venue::Sim, "BTCUSDT", "1h", reader);
    hours.controller_id = Some("hours".to_string());
    let config = CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(stop),
        extra_mounts: vec![hours],
        ..CoreConfig::default()
    };
    CoreStepper::new(sim_engine(), Vec::new(), config, start)
}

/// **A run beside a shorter interval of its symbol steps at every close, and the shorter one judges**: BTCUSDT on 1h
/// and 15m, a sell stop at 95 armed at the first hour's close. The run steps at each 15m close, the hour's on its
/// fourth; the 01:30–01:45 15m bar (low 94) fires the stop at its own close, and the paper book takes the 15m bars
/// alone. The 1h mounts step on the 1h bars alone.
#[test]
fn a_run_beside_a_shorter_interval_steps_at_every_close_and_the_shorter_judges() {
    let start = START - START.rem_euclid(HOUR);
    let reads: Reads = Arc::default();
    let mut stepper = stop_stepper(&reads, start);
    let quarters = flat_bars(start, QUARTER, 12, |k| if k == 6 { 94.0 } else { 98.0 });
    let hourly =
        stepper.series(btc("1h"), flat_bars(start, HOUR, 3, |k| if k == 1 { 94.0 } else { 98.0 }));
    let quarterly = stepper.series(btc("15m"), Arc::clone(&quarters));
    let mut steps = Steps::default();
    stepper.run_sampled(&[hourly, quarterly], &mut steps);
    assert_eq!(stepper.fault(), None);
    let closes: Vec<i64> = steps.0.iter().map(|s| s.0).collect();
    assert_eq!(
        closes,
        (1..=12).map(|k| start + k * QUARTER).collect::<Vec<_>>(),
        "a step at every 15m close"
    );
    let fired: Vec<usize> = steps.0.iter().map(|s| s.1).collect();
    assert_eq!(
        fired,
        [0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 1, 1],
        "the 01:30–01:45 15m bar fires the stop"
    );
    let handed: Vec<i64> = stepper.engine(0).client.bars.iter().map(|b| b.timestamp).collect();
    let opens: Vec<i64> = quarters.iter().map(|b| b.timestamp).collect();
    assert_eq!(handed, opens, "the 15m bars alone reach the book");
    let stepped: Vec<(&str, i64)> = reads.lock().unwrap().iter().map(|r| (r.0, r.1)).collect();
    assert_eq!(
        stepped,
        [0, 1, 2].map(|k| ("1h", start + k * HOUR)),
        "the 1h mount steps on its bars"
    );
}

/// **A run beside a shorter interval goes on when that one ends first**: BTCUSDT's 15m bars for its first hour alone
/// and four 1h bars. The run steps at the four 15m closes, then at each later 1h close, and the 1h mount hears all
/// four of its bars.
#[test]
fn a_run_beside_a_shorter_interval_goes_on_when_that_one_ends_first() {
    let start = START - START.rem_euclid(HOUR);
    let reads: Reads = Arc::default();
    let mut stepper = stop_stepper(&reads, start);
    let hourly = stepper.series(btc("1h"), flat_bars(start, HOUR, 4, |_| 98.0));
    let quarterly = stepper.series(btc("15m"), flat_bars(start, QUARTER, 4, |_| 98.0));
    let mut steps = Steps::default();
    // named shorter first: the run's steps are its closes, whatever order it is handed its members in
    stepper.run_sampled(&[quarterly, hourly], &mut steps);
    assert_eq!(stepper.fault(), None);
    let closes: Vec<i64> = steps.0.iter().map(|s| s.0).collect();
    let quarter_closes = (1..=4).map(|k| start + k * QUARTER);
    let hour_closes = (2..=4).map(|k| start + k * HOUR);
    assert_eq!(closes, quarter_closes.chain(hour_closes).collect::<Vec<_>>());
    let stepped: Vec<(&str, i64)> = reads.lock().unwrap().iter().map(|r| (r.0, r.1)).collect();
    assert_eq!(
        stepped,
        [0, 1, 2, 3].map(|k| ("1h", start + k * HOUR)),
        "the 1h mount hears every bar"
    );
}

/// **A stalled shorter interval hands the book to the longer one, and takes it back** (the owner's fallback of
/// 2026-12-09, `vike_fills::main_series`): BTCUSDT's 15m tape misses hours 1 and 2. At the 02:00 close it missed four
/// closes, still awake, so the 01–02 1h bar is data; at 03:00 it missed eight, and the 02–03 1h bar (low 94) judges and
/// fires the stop armed at 01:00; from 03:00 the 15m bars judge again.
#[test]
fn a_stalled_detail_hands_the_book_to_the_strategy_bars() {
    let start = START - START.rem_euclid(HOUR);
    let reads: Reads = Arc::default();
    let mut stepper = stop_stepper(&reads, start);
    let hours = flat_bars(start, HOUR, 4, |k| if k == 2 { 94.0 } else { 98.0 });
    let hourly = stepper.series(btc("1h"), hours);
    let quarters: Vec<Bar> = flat_bars(start, QUARTER, 16, |_| 98.0)
        .iter()
        .filter(|b| b.timestamp < start + HOUR || b.timestamp >= start + 3 * HOUR)
        .cloned()
        .collect();
    let quarterly = stepper.series(btc("15m"), Arc::new(quarters));
    let mut steps = Steps::default();
    stepper.run_sampled(&[hourly, quarterly], &mut steps);
    assert_eq!(stepper.fault(), None);
    let quarter_closes = |hour: i64| (1..=4).map(move |k| start + hour * HOUR + k * QUARTER);
    let closes: Vec<i64> = steps.0.iter().map(|s| s.0).collect();
    let hole = [start + 2 * HOUR, start + 3 * HOUR];
    let want: Vec<i64> = quarter_closes(0).chain(hole).chain(quarter_closes(3)).collect();
    assert_eq!(closes, want, "the 15m closes, and the hole's 1h closes");
    let fired: Vec<usize> = steps.0.iter().map(|s| s.1).collect();
    assert_eq!(fired, [0, 0, 0, 0, 0, 1, 1, 1, 1, 1], "the 02–03 1h bar fires the stop at 03:00");
    let handed: Vec<i64> = stepper.engine(0).client.bars.iter().map(|b| b.timestamp).collect();
    let quarter_opens = |hour: i64| (0..4).map(move |k| start + hour * HOUR + k * QUARTER);
    let want: Vec<i64> =
        quarter_opens(0).chain([start + 2 * HOUR]).chain(quarter_opens(3)).collect();
    assert_eq!(handed, want, "the 15m bars, the 02–03 1h bar in the hole, then the 15m bars");
}
