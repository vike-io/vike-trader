//! **Historical funding on the core** (`run.attach_funding = true`): a run on the core files each slot's stored funding
//! schedule with the core (`vike_core::history::CoreStepper::funding`), which charges every settlement as a paper
//! engine's rate lane charges a venue's: at its instant, on the position the account holds then, at the stored mark
//! else the last close, by the one funding formula (`vike_model::ContractValue::funding`). The simulator charges a
//! settlement at the top of the first bar opening at or after it, before that bar's fills, at the stored mark else
//! that bar's open: on bars that open at the close before them and a schedule at the bars' opens, the two charge the
//! same money. A settlement past the run's last bar is charged by neither. Declared: the core's equity point at a
//! settlement's close holds it, the simulator's next one does (pinned below by what `both` names first).

use super::*;
use vike_marketdata::PerpMetric;

/// Buys 1 at market on its first bar.
struct BuyOnce(bool);

impl<B: OrderBroker> Strategy<B> for BuyOnce {
    fn on_bar(&mut self, broker: &mut B, _bar: &Bar) {
        if !std::mem::replace(&mut self.0, true) {
            broker.place(SymbolId::OWN, "", 1, 1.0, OrderPlacement::Market, false);
        }
    }
}

fn sim_buy(
    _file: &str,
    _params: &Params,
) -> Result<Box<dyn Strategy<OrderBrokerSimulator> + Send>, String> {
    Ok(Box::new(BuyOnce(false)))
}

fn core_buy(
    _file: &str,
    _params: &Params,
) -> Result<Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>, String> {
    Ok(Box::new(BuyOnce(false)))
}

/// Six hours of BTCUSDT, the `k`-th opening at `100 + k` and closing at `101 + k` (each opens at the close before it),
/// and its funding: 0.1 % at every bar's open, at a stored mark of 200 at the fourth, and two settlements past the last
/// bar's open, at its close and an hour later.
fn funded_store() -> Arc<dyn HistoryStore + Send + Sync> {
    let bar = |k: i64| {
        let (open, close) = (100.0 + k as f64, 101.0 + k as f64);
        Bar::ohlcv(START + k * HOUR, open, close, open, close, 1.0)
    };
    let bars: Vec<Bar> = (0..6).map(bar).collect();
    let rate = |k: i64| PerpMetric {
        ts: START + k * HOUR,
        funding_rate: Some(0.001),
        mark: (k == 3).then_some(200.0),
        ..PerpMetric::default()
    };
    let rates: Vec<PerpMetric> = (0..8).map(rate).collect();
    let store = HistoryStoreMemory::new();
    store.append_bars(VENUE, "BTCUSDT", HOURLY, &bars, None).expect("the double stores bars");
    store.append_perp_metrics(VENUE, "BTCUSDT", &rates, None).expect("the double stores rates");
    Arc::new(store)
}

/// Three 4h bars of BTCUSDT, flat at 100, and an hourly funding at 0.1 % from the first bar's open to the last bar's
/// close.
fn wide_store() -> Arc<dyn HistoryStore + Send + Sync> {
    let bars: Vec<Bar> =
        (0..3).map(|k| Bar::ohlcv(START + k * 4 * HOUR, 100.0, 100.0, 100.0, 100.0, 1.0)).collect();
    let rate = |k: i64| PerpMetric {
        ts: START + k * HOUR,
        funding_rate: Some(0.001),
        ..PerpMetric::default()
    };
    let rates: Vec<PerpMetric> = (0..12).map(rate).collect();
    let four_hourly = BarInterval::Time { count: 4, unit: TimeUnit::Hour };
    let store = HistoryStoreMemory::new();
    store.append_bars(VENUE, "BTCUSDT", four_hourly, &bars, None).expect("the double stores bars");
    store.append_perp_metrics(VENUE, "BTCUSDT", &rates, None).expect("the double stores rates");
    Arc::new(store)
}

/// The run of [`BuyOnce`] on `word` over [`funded_store`], `[run]` stating `funding`.
fn funded_run(word: EventsEngine, funding: &str) -> TradingRecord {
    run_over(word, funding, "1h", funded_store())
}

/// The run of [`BuyOnce`] on `word` over `store`'s `interval` bars, `[run]` stating `funding`.
fn run_over(
    word: EventsEngine,
    funding: &str,
    interval: &str,
    store: Arc<dyn HistoryStore + Send + Sync>,
) -> TradingRecord {
    let text = format!(
        r#"
name = "events-core-funding"

[data]
venue = "user"
symbols = ["BTCUSDT"]
kind = "bar"
interval = "{interval}"
from = "{START}"
to = "{to}"

[account]
initial_capital = {CASH:?}
margin_mode = "Cross"

[run]
events = "{word}"
{funding}

[strategy]
file = "trend/backtest_single_ema_cross.rs"
"#,
        to = START + 12 * HOUR,
        word = word.word(),
    );
    let profile = ProfileBacktest::from_toml_str(&text)
        .unwrap_or_else(|e| panic!("{e}\n{text}"))
        .with_stand_in(sim_buy)
        .with_stand_in_core(core_buy);
    run_backtest(&profile, store).unwrap_or_else(|e| panic!("{word}: {e}"))
}

/// What the long of 1 bought at the second bar's open pays: nothing at the run's start or at the second bar's open (it
/// is not held yet), then 1 × 102, 1 × 200 (the stored mark), 1 × 104 and 1 × 105 at 0.1 %; nothing past the last
/// bar's open.
const PAID: f64 = -(0.102 + 0.2 + 0.104 + 0.105);

/// **The core charges the stored schedule on the position held at each settlement**, and books it as the record's
/// funding: the long pays [`PAID`], and the run's final equity is the capital, the long's gain and that funding.
#[test]
fn the_core_charges_the_stored_schedule_on_the_position_held_at_each_settlement() {
    let record = funded_run(EventsEngine::Core, "attach_funding = true");
    assert!((record.funding_paid - PAID).abs() < 1e-9, "paid {}", record.funding_paid);
    let gain = 106.0 - 101.0;
    let want = CASH + gain + PAID;
    assert!((record.final_equity - want).abs() < 1e-9, "{} against {want}", record.final_equity);
    let unfunded = funded_run(EventsEngine::Core, "");
    assert_eq!(unfunded.funding_paid, 0.0, "no funding unless the profile attaches it");
}

/// **Declared: a settlement at a bar's close is in that close's equity point on the core, in the next one on the
/// simulator.** The two charge the same money ([`PAID`]) on the same fills and end on the same equity, but the core books
/// a settlement at its instant, before the step that closes there is sampled, and the simulator books it at the top of
/// the bar opening there. So the second bar's point (stamped at its open, START + 1 h, closing at START + 2 h) already
/// holds the first settlement paid, 1 × 102 × 0.1 %, on the core, and not yet on the simulator. `both` names that point
/// first. The four points from it to the fifth differ, and the last agrees again (the run's last settlement is at the
/// last bar's open).
#[test]
fn attached_funding_on_both_names_the_first_settled_close_first() {
    let sim = funded_run(EventsEngine::Simulator, "attach_funding = true");
    let core = funded_run(EventsEngine::Core, "attach_funding = true");
    let both = funded_run(EventsEngine::Both, "attach_funding = true");
    assert!((sim.funding_paid - PAID).abs() < 1e-9, "the simulator pays {}", sim.funding_paid);
    assert_eq!(sim.funding_paid.to_bits(), core.funding_paid.to_bits(), "the same money");
    assert_eq!(sim.final_equity.to_bits(), core.final_equity.to_bits(), "the same end");
    let (at_sim, at_core) = (sim.equity_curve[1], core.equity_curve[1]);
    assert_eq!(at_sim, CASH + 1.0, "the simulator's second point: the long's gain alone");
    assert!((at_core - (CASH + 1.0 - 0.102)).abs() < 1e-9, "the core's has paid: {at_core}");
    let differing = sim
        .equity_curve
        .iter()
        .zip(&core.equity_curve)
        .filter(|(a, b)| a.to_bits() != b.to_bits())
        .count();
    assert_eq!(differing, 4, "the second point through the fifth");
    let counts = NoteBacktestEventsCounts::Counted {
        fills_simulator: 1,
        fills_core: 1,
        closed_simulator: 0,
        closed_core: 0,
        points_simulator: 6,
        points_core: 6,
        curve_points_differing: differing,
    };
    let note = NoteBacktestEvents::EnginesDiffer {
        what: EventsCompared::CurvePoint,
        at: 1,
        place: NoteBacktestEventsPlace::Point { timestamp: START + HOUR },
        simulator: NoteBacktestEventsValue::Number { value: at_sim },
        core: NoteBacktestEventsValue::Number { value: at_core },
        counts,
        uncompared: NoteBacktestEventsUncompared::Kinds,
    };
    assert_eq!(format!("{both:?}"), with_line(&core, &note), "the core's record, one line more");
}

/// **Declared: inside a bar wider than the schedule, the core charges the position its last close folded.** On three 4h
/// bars with an hourly schedule, the long bought at the second bar's open (4 h) joins the core's account at that bar's
/// close (8 h), where its paper book folds the bar. So the core books 4 h to 7 h flat and 8 h to 11 h on the long.
/// The simulator books the long from the instant it holds it: 5 h to 8 h, at the top of the third bar, and none past
/// that bar's open. Four settlements each, the same money and the same end. `both` names the second bar's point first:
/// the core's already holds the 8 h settlement.
#[test]
fn funding_inside_a_wider_bar_on_both_names_the_first_settled_close_first() {
    let run = |word| run_over(word, "attach_funding = true", "4h", wide_store());
    let (sim, core, both) =
        (run(EventsEngine::Simulator), run(EventsEngine::Core), run(EventsEngine::Both));
    assert!((sim.funding_paid + 0.4).abs() < 1e-12, "four settlements: {}", sim.funding_paid);
    assert_eq!(sim.funding_paid.to_bits(), core.funding_paid.to_bits(), "the same money");
    assert_eq!(sim.final_equity.to_bits(), core.final_equity.to_bits(), "the same end");
    let (at_sim, at_core) = (sim.equity_curve[1], core.equity_curve[1]);
    assert_eq!(at_sim, CASH, "the simulator's second point: flat at 100, nothing paid yet");
    assert!((at_core - (CASH - 0.1)).abs() < 1e-9, "the core's has paid at 8 h: {at_core}");
    let counts = NoteBacktestEventsCounts::Counted {
        fills_simulator: 1,
        fills_core: 1,
        closed_simulator: 0,
        closed_core: 0,
        points_simulator: 3,
        points_core: 3,
        curve_points_differing: 1,
    };
    let note = NoteBacktestEvents::EnginesDiffer {
        what: EventsCompared::CurvePoint,
        at: 1,
        place: NoteBacktestEventsPlace::Point { timestamp: START + 4 * HOUR },
        simulator: NoteBacktestEventsValue::Number { value: at_sim },
        core: NoteBacktestEventsValue::Number { value: at_core },
        counts,
        uncompared: NoteBacktestEventsUncompared::Kinds,
    };
    assert_eq!(format!("{both:?}"), with_line(&core, &note), "the core's record, one line more");
}
