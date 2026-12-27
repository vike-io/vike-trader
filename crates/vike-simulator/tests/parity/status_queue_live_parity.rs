//! **A halt and its resume between two hooks are both told, in order, in the backtest and on a live mount alike**
//! (the owner's В4, 2026-12-01): the simulator tells each point of its status schedule, and the live core tells every
//! change since a mount's last tell (`vike_core`'s `CoreCold::status_queue`), where it told only the status standing
//! at the tell. The not-active policy answers each change on both engines: `pause` cancels the mount's resting opening
//! order at the halt, and the strategy hears it `Canceled` after both tells, before its next bar.
//!
//! One portable script (`impl<B: OrderBroker> Strategy<B>`) rests a tagged buy far below the market at its first bar
//! and records each bar, each status it is told (with the read inside the hook and `now()`) and each `Canceled`. The
//! simulator's bar lane takes `Halted` and `Active` at one instant, the open of bar 3; the live core
//! (`vike_core::history::CoreStepper` over a paper book) folds bar 2's close and then the two commands at that same
//! instant with no hook between them, and its drain-loop boundary tells them.

use std::sync::{Arc, Mutex};

use vike_core::history::CoreStepper;
use vike_core::{CoreConfig, Mount};
use vike_execution::{Account, BalanceMode, Command, Engine, Ingest};
use vike_marketdata::Bar;
use vike_model::SymbolId;
use vike_model::{
    NotActivePolicy, OrderBroker, OrderEvent, OrderEventKind, OrderPlacement, RiskLimits, Strategy,
    TradingState, TradingStatus, TradingStatusCause, Venue,
};
use vike_paper::ExecutionClientPaper;
use vike_risk::RiskGate;
use vike_simulator::{StrategyEngine, StrategyEngineConfig};

const VENUE: Venue = Venue::Sim;
const SYMBOL: &str = "BTCUSDT";
/// `vike_simulator::test_support::gen_bars` steps a minute.
const INTERVAL: &str = "1m";
const MINUTE: i64 = 60_000;
const BARS: usize = 6;
/// The bar whose open the halt and the resume land on.
const AT: usize = 3;

/// What one hook heard: a bar (its open), a status (its state and cause, whether the read inside the hook answered
/// that state, and `now()`), or a `Canceled`.
#[derive(Debug, Clone, PartialEq)]
enum Heard {
    Bar(i64),
    Status(TradingState, Option<TradingStatusCause>, bool, i64),
    Canceled,
}

/// PORTABLE: the backtest and the live core mount this very code.
struct Listener {
    rested: bool,
    heard: Arc<Mutex<Vec<Heard>>>,
}

impl<B: OrderBroker> Strategy<B> for Listener {
    fn on_bar(&mut self, b: &mut B, bar: &Bar) {
        self.heard.lock().unwrap().push(Heard::Bar(bar.timestamp));
        if !self.rested {
            self.rested = true;
            let price = bar.close * 0.5;
            b.place(SymbolId::OWN, "rest", 1, 1.0, OrderPlacement::Limit { price }, false);
        }
    }
    fn on_trading_status(&mut self, b: &mut B, status: &TradingStatus) {
        let read = b.trading_status(None).state() == status.state();
        let heard = Heard::Status(status.state(), status.cause(), read, b.now());
        self.heard.lock().unwrap().push(heard);
    }
    fn on_order_event(&mut self, _b: &mut B, event: &OrderEvent) {
        // the venue's `Accepted` is live's alone (sdk-8 settles it): the policy's cancel is what both hear
        if matches!(event.kind, OrderEventKind::Canceled { .. }) {
            self.heard.lock().unwrap().push(Heard::Canceled);
        }
    }
}

/// The simulator's bar run: `Halted` (the operator's) and `Active` at bar [`AT`]'s open, under `pause`.
fn backtest(bars: &[Bar]) -> Vec<Heard> {
    let heard = Arc::default();
    let at = bars[AT].timestamp;
    let halted = TradingStatus::new(None, TradingState::Halted, TradingStatusCause::Operator, at)
        .expect("the operator's cause halts");
    let params = StrategyEngineConfig {
        cash: 100_000.0,
        trading_status: vec![halted, TradingStatus::active(None, at)],
        not_active_policy: NotActivePolicy::Pause,
        ..StrategyEngineConfig::default()
    };
    let listener = Listener { rested: false, heard: Arc::clone(&heard) };
    StrategyEngine::new(vec![(SYMBOL.to_string(), bars.to_vec())], listener, params).run();
    heard.lock().unwrap().clone()
}

/// The live core over a paper book: each bar's close as its moment and a boundary after it; at bar [`AT`]'s open, right
/// after the moment of the bar closing there, the operator's halt and resume, then one boundary.
fn live(bars: &[Bar]) -> Vec<Heard> {
    let heard = Arc::default();
    let engine = Engine::new(
        Account::new(1.0, VENUE, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        ExecutionClientPaper::new(VENUE, SYMBOL, 0.0, 0.0, 0.0),
        VENUE,
        SYMBOL,
    );
    let mount = Mount {
        order_client_id_code: None,
        account: None,
        symbols: Vec::new(),
        controller_id: None,
        underlying_symbol: None,
        venue: VENUE,
        symbol: SYMBOL.to_string(),
        interval: INTERVAL.to_string(),
        strategy: Box::new(Listener { rested: false, heard: Arc::clone(&heard) }).into(),
    };
    let config =
        CoreConfig { seed_cash: 100_000.0, strategy: Some(mount), ..CoreConfig::default() };
    let mut core = CoreStepper::new(engine, Vec::new(), config, bars[0].timestamp);
    let key =
        vike_model::SeriesKey::from_words(VENUE.word(), SYMBOL, INTERVAL).expect("roster words");
    let series = core.series(key, Arc::new(bars.to_vec()));
    for (k, bar) in bars.iter().enumerate() {
        core.at(bar.timestamp + MINUTE);
        core.moment(&[series]);
        if k + 1 == AT {
            // no hook between the two: the tell at the boundary below must tell both
            core.send(Ingest::Command(Command::SetTradingState(TradingState::Halted)));
            core.send(Ingest::Command(Command::SetTradingState(TradingState::Active)));
        }
        core.boundary();
    }
    assert_eq!(core.fault(), None);
    drop(core.finish());
    heard.lock().unwrap().clone()
}

/// **Both changes are told, in order, each with the read inside its hook agreeing, and the halt's `pause` cancels the
/// resting order before the next bar**, on the simulator and on the live core alike.
#[test]
fn a_halt_and_its_resume_between_two_hooks_are_both_told_on_both_engines() {
    let bars = vike_simulator::test_support::gen_bars(BARS, None);
    let at = bars[AT].timestamp;
    let reference = backtest(&bars);
    let mut want = vec![Heard::Status(TradingState::Active, None, true, bars[0].timestamp)];
    for (k, bar) in bars.iter().enumerate() {
        if k == AT {
            want.push(Heard::Status(
                TradingState::Halted,
                Some(TradingStatusCause::Operator),
                true,
                at,
            ));
            want.push(Heard::Status(TradingState::Active, None, true, at));
            want.push(Heard::Canceled);
        }
        want.push(Heard::Bar(bar.timestamp));
    }
    assert_eq!(reference, want, "the simulator");
    assert_eq!(live(&bars), reference, "the live core");
}
