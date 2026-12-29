//! **The margin call on the history path** (`CoreConfig::margin_call`, the live watchdog's rule, which a backtest on
//! the core arms by `risk.maint_margin`): at a moment's account checks, after every closing price, an account whose
//! maintenance at the closes is over its equity by more than the buffer sends a reduce-only market close of the excess
//! alone, which the paper book fills at the next bar's open. The history run and the moment door cut alike; the same
//! bars under a wider buffer, or with no margin call, cut nothing.

use super::*;

/// Buys `.0` at market on its first bar.
struct BuyOnce(f64, bool);

impl Strategy<LiveBroker<'_>> for BuyOnce {
    fn on_bar(&mut self, broker: &mut LiveBroker, _bar: &Bar) {
        if !std::mem::replace(&mut self.1, true) {
            let market = vike_model::OrderPlacement::Market;
            vike_model::OrderBroker::place(broker, SymbolId::OWN, "", 1, self.0, market, false);
        }
    }
}

/// A BTCUSDT 1h bar opening `k` hours after [`START`], of `[open, high, low, close]`.
fn hour_bar(k: i64, [open, high, low, close]: [f64; 4]) -> Bar {
    let symbol = Some(vike_marketdata::Symbol::new("BTCUSDT"));
    Bar { symbol, ..Bar::ohlcv(START + k * HOUR, open, high, low, close, 1.0) }
}

/// Five hours: flat at 100, the third closing at 94 (low 93), the fourth opening at 95.
fn falling_bars() -> Vec<Bar> {
    vec![
        hour_bar(0, [100.0; 4]),
        hour_bar(1, [100.0; 4]),
        hour_bar(2, [100.0, 100.0, 93.0, 94.0]),
        hour_bar(3, [95.0, 96.0, 94.0, 95.0]),
        hour_bar(4, [95.0; 4]),
    ]
}

/// The engine a backtest on the core builds: told no tier (`crates/vike-backtest/src/run/core_route.rs`'s `drive`).
fn untold_engine() -> vike_execution::Engine<vike_paper::ExecutionClientPaper> {
    let mut engine = vike_execution::Engine::new(
        vike_execution::Account::new(1.0, Venue::Sim, None, vike_execution::BalanceMode::Delta),
        vike_risk::RiskGate::new(vike_model::RiskLimits::new()),
        vike_paper::ExecutionClientPaper::new(Venue::Sim, "BTCUSDT", 0.0, 0.0, 0.0),
        Venue::Sim,
        "BTCUSDT",
    );
    engine.share_sessions(vike_order_sessions::test_support::table());
    engine
}

/// The paper book's fills, `(timestamp, side, size, price)` each, of [`falling_bars`] through `door` on a core of seed
/// 1 000 whose margin call is `margin_call`, its one mount buying 100 at market on the first bar.
fn fills_under(
    door: Door,
    margin_call: Option<vike_model::MarginCallConfig>,
) -> Vec<(i64, i32, f64, f64)> {
    let bars = falling_bars();
    let mut mount = mount_of(Venue::Sim, "BTCUSDT", "1h", Box::new(BuyOnce(100.0, false)));
    mount.controller_id = Some("margin".to_string());
    let config = CoreConfig {
        seed_cash: 1_000.0,
        strategy: Some(mount),
        margin_call,
        ..CoreConfig::default()
    };
    let mut stepper = CoreStepper::new(untold_engine(), Vec::new(), config, START);
    let key = vike_model::SeriesKey::from_words("sim", "BTCUSDT", "1h").expect("a roster venue");
    let series = stepper.series(key, Arc::new(bars.clone()));
    if door == Door::Run {
        stepper.run(&[series]);
    } else {
        for (i, bar) in bars.iter().enumerate() {
            stepper.at(bar.timestamp + HOUR);
            stepper.moment(&[series]);
            stepper.boundary();
            let next = bars.get(i + 1).map_or(i64::MAX, |b| b.timestamp + HOUR);
            while let Some(due) = stepper.next_deadline().filter(|&due| due < next) {
                stepper.at(due);
                stepper.boundary();
            }
        }
    }
    assert_eq!(stepper.fault(), None);
    let fills = stepper.engine(0).client.fills.lock().unwrap().clone();
    fills.iter().map(|f| (f.timestamp, f.side, f.size, f.price)).collect()
}

/// The live watchdog's terms at a maintenance rate of 5 % and `buffer`.
fn call(buffer: f64) -> Option<vike_model::MarginCallConfig> {
    Some(vike_model::MarginCallConfig {
        maintenance_margin_requirement: 0.05,
        buffer,
        ..vike_model::MarginCallConfig::default()
    })
}

/// **A long past its maintenance is cut by the excess at the next bar's open**, through the history run and the moment
/// door: long 100 from the second bar's open at 100, the third bar closes at 94, so the equity is 1 000 − 600 = 400
/// against a maintenance of 100 · 94 · 5 % = 470, over 400 · 1.1. The excess, 70, is 70 / (94 · 5 %) units, sold
/// reduce-only at market and filled at the fourth bar's open, 95; after it the account is healthy and nothing more is
/// cut. The simulator judges the same rule at the bar's low and fills there (the backtest's declared difference).
#[test]
fn a_history_run_cuts_a_long_past_its_maintenance_by_the_excess_at_the_next_open() {
    for door in [Door::Run, Door::Moment] {
        let fills = fills_under(door, call(0.1));
        let [buy, cut] = fills.as_slice() else { panic!("the buy and one cut: {fills:?}") };
        assert_eq!(*buy, (START + HOUR, 1, 100.0, 100.0), "the buy at the second bar's open");
        let (at, side, size, price) = *cut;
        assert_eq!(
            (at, side, price),
            (START + 3 * HOUR, -1, 95.0),
            "sold at the fourth bar's open"
        );
        let excess = 70.0 / (94.0 * 0.05);
        assert!((size - excess).abs() < 1e-9, "the excess alone: {size} against {excess}");
    }
}

/// **The buffer is the rule's**: under a buffer of 50 % the same maintenance, 470, is not over 400 · 1.5, so nothing is
/// cut; and with no margin call the core asks the rule nothing.
#[test]
fn a_history_run_cuts_nothing_within_the_buffer_or_with_no_margin_call() {
    for door in [Door::Run, Door::Moment] {
        let buy = [(START + HOUR, 1, 100.0, 100.0)];
        assert_eq!(fills_under(door, call(0.5)), buy, "within the buffer");
        assert_eq!(fills_under(door, None), buy, "no margin call");
    }
}
