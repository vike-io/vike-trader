//! **A funding schedule on the history path** (`CoreStepper::funding`, which a backtest on the core files by
//! `run.attach_funding`): a history core's engine, told no tier, is charged each settlement of the schedule as a paper
//! engine's rate lane charges a venue's (`runtime/cold/funding.rs`), told one point at a time as a venue's feed tells its
//! next settlement, and booked when the history clock reaches it: on the position the engine holds then, at the stored
//! mark else its own. A point the clock passed before a step is booked at that step's boundary, each point once.

use super::*;
use vike_core::history::{CoreRead, StepSink};
use vike_marketdata::FundingRatePoint;
use vike_paper::ExecutionClientPaper;

/// Buys 1 at market on its first bar.
struct BuyOnce(bool);

impl Strategy<LiveBroker<'_>> for BuyOnce {
    fn on_bar(&mut self, broker: &mut LiveBroker, _bar: &Bar) {
        if !std::mem::replace(&mut self.0, true) {
            let market = vike_model::OrderPlacement::Market;
            vike_model::OrderBroker::place(broker, SymbolId::OWN, "", 1, 1.0, market, false);
        }
    }
}

/// The account's funding paid at each step's close, as the step left it.
#[derive(Default)]
struct FundingAtSteps(Vec<(i64, f64)>);

impl StepSink<ExecutionClientPaper> for FundingAtSteps {
    fn step(&mut self, ts: i64, read: CoreRead<'_, ExecutionClientPaper>) {
        self.0.push((ts, read.engine(0).account.funding_paid));
    }
}

/// A settlement at `at` of `rate`, the venue's stored mark `mark`.
fn point(at: i64, rate: f64, mark: Option<f64>) -> FundingRatePoint {
    FundingRatePoint { timestamp_ms: at, rate, premium: None, mark }
}

/// What a history run of `bars` (BTCUSDT `interval`, from `start`) leaves on a core of seed 10 000 whose one mount buys 1
/// at market on the first bar, `schedule` filed and charged when `charge`: the funding paid at each step's close, then
/// after the deadlines past the last close (as a backtest's driver ends its run), and the engine's stated tier.
fn run_charged(
    start: i64,
    interval: &str,
    bars: Vec<Bar>,
    schedule: Vec<FundingRatePoint>,
    charge: bool,
) -> (Vec<(i64, f64)>, f64, Option<vike_model::AccountTier>) {
    let mut mount = mount_of(Venue::Sim, "BTCUSDT", interval, Box::new(BuyOnce(false)));
    mount.controller_id = Some("funding".to_string());
    let config = CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(mount),
        charge_paper_funding: charge,
        ..CoreConfig::default()
    };
    let engine = super::paper_moments::untold_engine();
    let mut stepper = CoreStepper::new(engine, Vec::new(), config, start);
    let key =
        vike_model::SeriesKey::from_words("sim", "BTCUSDT", interval).expect("a roster venue");
    let series = stepper.series(key, Arc::new(bars));
    stepper.funding(vike_marketdata::Symbol::new("BTCUSDT"), Arc::new(schedule));
    let mut sink = FundingAtSteps::default();
    stepper.run_sampled(&[series], &mut sink);
    while let Some(due) = stepper.next_deadline().filter(|&due| due < i64::MAX) {
        stepper.at(due);
        stepper.boundary();
    }
    assert_eq!(stepper.fault(), None);
    let engine = stepper.engine(0);
    (sink.0, engine.account.funding_paid, engine.stated_tier())
}

/// Six 1h bars, the `k`-th opening at `100 + k` and closing at `101 + k` (each opens at the close before it).
fn rising_hours() -> Vec<Bar> {
    let symbol = Some(vike_marketdata::Symbol::new("BTCUSDT"));
    let bar = |k: i64| {
        let (open, close) = (100.0 + k as f64, 101.0 + k as f64);
        Bar { symbol, ..Bar::ohlcv(START + k * HOUR, open, close, open, close, 1.0) }
    };
    (0..6).map(bar).collect()
}

/// An hourly schedule at 0.1 % from the run's start through the fifth bar's open, the fourth settlement at a stored
/// mark of 200, and the fifth stated twice (a store's duplicate, at another rate).
fn hourly_schedule() -> Vec<FundingRatePoint> {
    let mut points: Vec<FundingRatePoint> =
        (0..6).map(|k| point(START + k * HOUR, 0.001, (k == 3).then_some(200.0))).collect();
    points.insert(5, point(START + 4 * HOUR, 0.5, None));
    points
}

/// **Each settlement is booked at its instant on the position held then**, at the stored mark else the engine's last
/// close: the settlement at a bar's close is booked at that close's boundary, before the step is told. The buy decided at
/// the first close fills at the second bar's open (101) and joins the account at the second close, so the settlements at
/// the start and at the first close find it flat; then 1 × 102 × 0.1 % at the second close, 1 × 200 × 0.1 % at the
/// third (the stored mark), 104 and 105 at the next two. The duplicate of the fifth is never booked, nothing is left after
/// the last close, and the engine is still told no tier.
#[test]
fn a_history_run_books_each_settlement_at_its_instant_on_the_position_held_then() {
    let (steps, paid, tier) = run_charged(START, "1h", rising_hours(), hourly_schedule(), true);
    let want = [0.0, 0.102, 0.302, 0.406, 0.511, 0.511];
    assert_eq!(steps.len(), want.len(), "one step a bar: {steps:?}");
    for (k, ((ts, paid), want)) in steps.iter().zip(want).enumerate() {
        assert_eq!(*ts, START + (k as i64 + 1) * HOUR, "the {k}-th step closes its bar");
        assert!((paid + want).abs() < 1e-12, "step {k}: paid {paid}, want -{want}: {steps:?}");
    }
    assert!((paid + 0.511).abs() < 1e-12, "nothing more after the last close: {paid}");
    assert_eq!(tier, None, "the engine is still told no tier");
}

/// **A bar wider than the schedule books every settlement inside it**: on 4h bars an hourly schedule's points before a
/// close are booked at its boundary at once (one point a time, each told after the one before is booked), the rest
/// before the next close at their own instants. The buy filled at the second bar's open joins the account at the second
/// close, so the settlements through its open find it flat (0 h to 7 h), and the four from the second close on are each
/// 1 × 100 × 0.1 %.
#[test]
fn a_bar_wider_than_the_schedule_books_every_settlement_inside_it() {
    let start = START - START.rem_euclid(4 * HOUR);
    let symbol = Some(vike_marketdata::Symbol::new("BTCUSDT"));
    let bars: Vec<Bar> = (0..3)
        .map(|k| Bar {
            symbol,
            ..Bar::ohlcv(start + k * 4 * HOUR, 100.0, 100.0, 100.0, 100.0, 1.0)
        })
        .collect();
    let schedule = (0..12).map(|k| point(start + k * HOUR, 0.001, None)).collect();
    let (steps, paid, _) = run_charged(start, "4h", bars, schedule, true);
    let steps: Vec<(i64, i64)> =
        steps.iter().map(|&(ts, paid)| (ts, (paid * 1e6).round() as i64)).collect();
    assert_eq!(
        steps,
        [(start + 4 * HOUR, 0), (start + 8 * HOUR, -100_000), (start + 12 * HOUR, -400_000)],
        "flat through the second bar's open, then a settlement at the second close and three before the third"
    );
    assert!((paid + 0.4).abs() < 1e-12, "four settlements booked: {paid}");
}

/// **Charged only when the core is asked to charge funding**: the same schedule on a core with
/// `CoreConfig::charge_paper_funding` off books nothing.
#[test]
fn a_history_run_books_no_schedule_unless_funding_is_charged() {
    let (steps, paid, _) = run_charged(START, "1h", rising_hours(), hourly_schedule(), false);
    assert!(steps.iter().all(|&(_, paid)| paid == 0.0), "nothing at any step: {steps:?}");
    assert_eq!(paid, 0.0);
}
