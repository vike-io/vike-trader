//! **What `OrderBroker::now` answers a strategy, in the backtest and on a paper mount** (the owner, 2026-11-30): through
//! `on_bar` both answer the bar's CLOSE, by the one law (`vike_marketdata::interval::bar_close`), while the orders that
//! step places are judged at its open as before, so they fill at the same instants and prices; every other hook answers
//! its own time (a fill's hook, the fill's).
//!
//! One portable script (`impl<B: OrderBroker> Strategy<B>`) records `now()` at every bar and every fill, buys at one
//! decision and sells at a later one. The simulator stating the run's bar length (as the harness does) and the live core
//! over a `vike_paper::ExecutionClientPaper` fed the same bars must record the same list, tuple for tuple.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use vike_model::Venue;

use vike_core::{CoreConfig, Mount, spawn_core};
use vike_execution::{Account, BalanceMode, Engine};
use vike_marketdata::Bar;
use vike_model::SymbolId;
use vike_model::{Fill, OrderBroker, OrderPlacement, RiskLimits, Strategy};
use vike_paper::{ExecutionClientPaper, replay_bars};
use vike_risk::RiskGate;
use vike_simulator::{Inputs, StrategyEngine, StrategyEngineConfig};

const VENUE: Venue = Venue::Sim;
const SYMBOL: &str = "BTCUSDT";
/// `vike_simulator::test_support::gen_bars` steps a minute.
const INTERVAL: &str = "1m";
const MINUTE: i64 = 60_000;
const BARS: usize = 12;
/// At the k-th decision, the market order sent: a buy, then the sell that closes it.
const SCRIPT: &[(usize, i32)] = &[(2, 1), (6, -1)];
const SLIPPAGE: f64 = 0.0002;
const MAKER: f64 = 0.0002;
const TAKER: f64 = 0.0007;

/// What one hook read: the hook, its event's own time (the bar's open, the fill's stamp), `now()`, the fill's price
/// bits (`0` on a bar).
type Read = (&'static str, i64, i64, u64);

/// PORTABLE: the backtest and the live core mount this very code.
struct Clock {
    decisions: usize,
    reads: Arc<Mutex<Vec<Read>>>,
}

impl<B: OrderBroker> Strategy<B> for Clock {
    fn on_bar(&mut self, b: &mut B, bar: &Bar) {
        self.reads.lock().unwrap().push(("bar", bar.timestamp, b.now(), 0));
        if let Some(&(_, side)) = SCRIPT.iter().find(|s| s.0 == self.decisions) {
            let symbol = bar.symbol.map_or(Some(SymbolId::OWN), |s| b.symbol_id(s));
            b.place(
                symbol.expect("the bar's symbol"),
                "",
                side,
                1.0,
                OrderPlacement::Market,
                false,
            );
        }
        self.decisions += 1;
    }
    fn on_fill(&mut self, b: &mut B, fill: &Fill) {
        self.reads.lock().unwrap().push(("fill", fill.timestamp, b.now(), fill.price.to_bits()));
    }
}

fn clock(reads: &Arc<Mutex<Vec<Read>>>) -> Clock {
    Clock { decisions: 0, reads: Arc::clone(reads) }
}

/// The backtest, stating `bar_ms` as its run's bar length (`0`: unstated).
fn backtest(bars: &[Bar], bar_ms: i64) -> Vec<Read> {
    let reads = Arc::default();
    let params = StrategyEngineConfig {
        cash: 10_000.0,
        slippage: SLIPPAGE,
        maker_commission: Some(MAKER),
        taker_commission: Some(TAKER),
        inputs: Inputs { bar_ms, series: Vec::new() },
        ..StrategyEngineConfig::default()
    };
    StrategyEngine::new(vec![(SYMBOL.to_string(), bars.to_vec())], clock(&reads), params).run();
    reads.lock().unwrap().clone()
}

/// The paper stack over the same bars, waited on until it has read `expect` times (or 30 s passed).
fn paper(bars: &[Bar], expect: usize) -> Vec<Read> {
    let reads = Arc::default();
    let engine = Engine::new(
        Account::new(1.0, VENUE, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        ExecutionClientPaper::new(VENUE, SYMBOL, SLIPPAGE, MAKER, TAKER),
        VENUE,
        SYMBOL,
    );
    let handle = spawn_core(
        engine,
        CoreConfig {
            seed_cash: 10_000.0,
            strategy: Some(Mount {
                order_client_id_code: None,
                account: None,
                symbols: Vec::new(),
                controller_id: None,
                underlying_symbol: None,
                venue: VENUE,
                symbol: SYMBOL.to_string(),
                interval: INTERVAL.to_string(),
                strategy: Box::new(clock(&reads)).into(),
            }),
            ..CoreConfig::default()
        },
    );
    replay_bars(
        &handle.bar_sender(),
        VENUE,
        SYMBOL,
        vike_marketdata::interval::BarInterval::from_word(INTERVAL).expect("a bar interval"),
        bars,
    );
    let deadline = Instant::now() + Duration::from_secs(30);
    while reads.lock().unwrap().len() < expect && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    handle.shutdown_and_join();
    reads.lock().unwrap().clone()
}

/// **The backtest and the paper mount answer `now()` alike**: a bar's close through `on_bar`, a fill's own stamp in
/// `on_fill`; and the orders the bar steps placed fill at the next bar's open, at the same prices, whether or not
/// the backtest states its bar length.
#[test]
fn the_backtest_and_a_paper_mount_answer_now_at_the_bars_close() {
    let bars = vike_simulator::test_support::gen_bars(BARS, None);
    let reference = backtest(&bars, MINUTE);
    assert_eq!(reference.len(), BARS + SCRIPT.len(), "{reference:#?}");
    for &(hook, at, now, _) in &reference {
        match hook {
            "bar" => {
                assert_eq!(now, at + MINUTE, "a bar step decides at its close: {reference:#?}")
            }
            _ => assert_eq!(now, at, "a fill's hook answers the fill's own time: {reference:#?}"),
        }
    }
    // The buy decided at the bar of index 2 fills at the open of bar 3, the sell decided at 6 at the open of bar 7.
    let fills: Vec<Read> = reference.iter().filter(|r| r.0 == "fill").copied().collect();
    let opens: Vec<i64> = fills.iter().map(|r| r.1).collect();
    assert_eq!(opens, [bars[3].timestamp, bars[7].timestamp]);
    // An unstated bar length answers the open through `on_bar` and judges the orders there, and moves no fill.
    let unstated = backtest(&bars, 0);
    let unstated_fills: Vec<Read> = unstated.iter().filter(|r| r.0 == "fill").copied().collect();
    assert_eq!(unstated_fills, fills, "the orders fill at the next open either way");
    assert!(unstated.iter().filter(|r| r.0 == "bar").all(|r| r.2 == r.1), "{unstated:#?}");

    assert_eq!(paper(&bars, reference.len()), reference);
}
