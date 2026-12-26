//! **An account's EQUITY in the backtest and on a paper mount of the live core** is one number, bit for bit: both
//! engines compute it by the one law, `vike_execution::delta_equity` (the seed, the balance, the realized PnL, the
//! unrealized PnL summed by `compensated_sum` in first-fill order), the simulator through
//! `OrderBrokerSimulator::equity_now` and the core through `Engine::resolved_equity`. Before the law was shared the
//! simulator summed its cash ledger and its holdings at their price, and a book of three holdings read
//! 9988.046000000002 there and 9988.046 on the core.
//!
//! ONE strategy body runs on both engines ([`Script`]): three spot holdings bought at the first close, then partly
//! sold and topped up over the next bars, each order a market order filled at the next bar's open, no rebalance. It
//! records the equity every bar hook reads; the backtest's final equity is held against the core's published one.
//! The simulator runs on both lanes (per-symbol, and shared cash with `cash_gate`); the core over
//! `vike_paper::ExecutionClientPaper`, one book a symbol, fed the same bars as filed moments
//! (`vike_core::history::CoreStepper`), each close's three bars folded together, as `rebalance_live_parity` feeds its
//! own scenarios.

use std::sync::{Arc, Mutex};

use vike_core::history::{CoreStepper, SeriesId};
use vike_core::{CoreConfig, Mount, MountLeg};
use vike_execution::{Account, BalanceMode, Engine};
use vike_marketdata::Bar;
use vike_model::{
    AccountTier, CommissionSchedule, MarginMode, OrderBroker, OrderPlacement, RiskLimits, Strategy,
    Venue,
};
use vike_paper::{ExecutionClientPaper, ExecutionClientPaperMulti};
use vike_risk::RiskGate;
use vike_simulator::{StrategyEngine, StrategyEngineConfig};

const V: Venue = Venue::Sim;
const MINUTE: i64 = 60_000;
const CASH: f64 = 10_000.0;
const FEE: f64 = 0.001;
const SYMBOLS: [&str; 3] = ["BTC", "ETH", "SOL"];

/// Each symbol's closes, one bar a minute; a bar opens at the close before it.
const CLOSES: [[f64; 8]; 3] = [
    [60_000.0, 60_310.5, 59_877.25, 61_020.75, 60_444.0, 60_999.5, 61_488.25, 60_712.0],
    [4_000.0, 4_013.37, 3_987.61, 4_061.09, 4_022.43, 3_999.99, 4_044.71, 4_031.17],
    [200.0, 201.37, 198.91, 203.33, 202.17, 199.73, 204.41, 201.89],
];

/// The orders: at the close of bar `.0`, `.1` of `SYMBOLS[.2]` on side `.3`. Three holdings bought, then partly sold
/// and topped up.
const ORDERS: &[(usize, f64, usize, i32)] = &[
    (0, 0.05, 0, 1),
    (0, 0.5, 1, 1),
    (0, 10.0, 2, 1),
    (2, 0.02, 0, -1),
    (2, 0.25, 1, 1),
    (4, 4.0, 2, -1),
    (4, 0.01, 0, 1),
    (5, 0.3, 1, -1),
];

fn ts(i: usize) -> i64 {
    MINUTE * (i as i64 + 1)
}

fn series() -> Vec<(String, Vec<Bar>)> {
    SYMBOLS
        .iter()
        .zip(CLOSES)
        .map(|(name, closes)| {
            let bars = (0..closes.len())
                .map(|i| {
                    let (open, close) = (closes[i.saturating_sub(1)], closes[i]);
                    let (high, low) = (open.max(close), open.min(close));
                    vike_simulator::test_support::bar(ts(i), open, high, low, close, 1.0e9)
                })
                .collect();
            (name.to_string(), bars)
        })
        .collect()
}

/// PORTABLE: the backtest and the live core mount this very code. Records `(bar time, equity bits)` at every bar
/// hook (one a symbol a close), and sends a close's orders at its first.
struct Script {
    acted: Option<i64>,
    reads: Arc<Mutex<Vec<(i64, u64)>>>,
}

impl<B: OrderBroker> Strategy<B> for Script {
    fn on_bar(&mut self, b: &mut B, bar: &Bar) {
        if self.acted != Some(bar.timestamp) {
            self.acted = Some(bar.timestamp);
            let index = usize::try_from(bar.timestamp / MINUTE - 1).expect("a scenario bar");
            for &(_, qty, si, side) in ORDERS.iter().filter(|o| o.0 == index) {
                let symbol = b.symbol(SYMBOLS[si]).expect("a symbol of the scenario");
                b.place(symbol, "", side, qty, OrderPlacement::Market, false);
            }
        }
        self.reads.lock().unwrap().push((bar.timestamp, b.equity().to_bits()));
    }
}

/// The run in the backtest, on the per-symbol lane or the shared-cash one: every hook's read and the final equity.
fn backtest(cash_gate: bool) -> (Vec<(i64, u64)>, u64) {
    let reads = Arc::default();
    let config = StrategyEngineConfig {
        cash: CASH,
        commission_rate: FEE,
        taker_commission: Some(FEE),
        maker_commission: Some(FEE),
        cash_symbols: SYMBOLS.iter().map(|s| s.to_string()).collect(),
        cash_gate,
        ..StrategyEngineConfig::default()
    };
    let script = Script { acted: None, reads: Arc::clone(&reads) };
    let record = StrategyEngine::new(series(), script, config).run();
    let reads = reads.lock().unwrap().clone();
    (reads, record.final_equity.to_bits())
}

/// The run on the live core over one paper book a symbol, spot, fed each close's bars as one moment with a
/// drain-loop boundary after it: every hook's read and the equity the core publishes at the end.
fn live() -> (Vec<(i64, u64)>, u64) {
    let mut client = ExecutionClientPaperMulti::new();
    for name in SYMBOLS {
        client.add_book(ExecutionClientPaper::new(V, name, 0.0, FEE, FEE));
    }
    let modes = SYMBOLS.iter().map(|n| (n.to_string(), MarginMode::Cash)).collect();
    let account =
        Account::new(1.0, V, None, BalanceMode::Delta).with_default_margin_modes(Some(modes));
    let mut engine = Engine::new(account, RiskGate::new(RiskLimits::new()), client, V, SYMBOLS[0]);
    engine
        .set_extra_symbols(SYMBOLS[1..].iter().map(|n| vike_marketdata::Symbol::new(n)).collect());
    engine.set_tier(AccountTier::Paper);
    let bps = FEE * 10_000.0;
    engine.commission_schedule =
        Some(CommissionSchedule::PercentMakerTaker { maker_bps: bps, taker_bps: bps });

    let reads = Arc::default();
    let mount = Mount {
        order_client_id_code: None,
        account: None,
        symbols: SYMBOLS[1..].iter().map(|n| MountLeg::same_venue(*n)).collect(),
        controller_id: Some("equity".to_string()),
        underlying_symbol: None,
        venue: V,
        symbol: SYMBOLS[0].to_string(),
        interval: "1m".to_string(),
        strategy: Box::new(Script { acted: None, reads: Arc::clone(&reads) }).into(),
    };
    let config = CoreConfig { seed_cash: CASH, strategy: Some(mount), ..CoreConfig::default() };
    let mut stepper = CoreStepper::new(engine, Vec::new(), config, 0);
    let ids: Vec<SeriesId> = series()
        .into_iter()
        .map(|(name, bars)| {
            let key =
                vike_model::SeriesKey::from_words(V.word(), &name, "1m").expect("roster words");
            stepper.series(key, Arc::new(bars))
        })
        .collect();
    for i in 0..CLOSES[0].len() {
        let close = ts(i) + MINUTE;
        stepper.at(close);
        stepper.moment(&ids);
        stepper.boundary();
        while let Some(due) = stepper.next_deadline().filter(|&d| d < close + MINUTE) {
            stepper.at(due.max(close));
            stepper.boundary();
        }
    }
    assert_eq!(stepper.fault(), None, "the core faulted");
    let snapshot = stepper.finish();
    let reads = reads.lock().unwrap().clone();
    (reads, snapshot.portfolio.equity.to_bits())
}

/// **The equity a strategy reads at every bar, and the final equity, are the same bits in the backtest (both lanes)
/// and on a paper mount of the live core**, over a book of three holdings that is bought, partly sold and topped up.
#[test]
fn the_equity_is_the_same_bits_in_the_backtest_and_on_a_paper_mount() {
    let (live_reads, live_final) = live();
    assert!(live_reads.len() >= CLOSES[0].len(), "a read every bar: {live_reads:?}");
    let x = f64::from_bits;
    let first = x(live_reads[0].1);
    assert!(
        live_reads.iter().filter(|r| x(r.1) != first).count() >= 5,
        "the book moves the equity: {live_reads:?}"
    );
    for cash_gate in [false, true] {
        let (reads, last) = backtest(cash_gate);
        for (b, l) in reads.iter().zip(&live_reads) {
            assert_eq!(
                b,
                l,
                "cash_gate {cash_gate}: at {} the backtest reads {} and the paper mount {}",
                b.0,
                x(b.1),
                x(l.1)
            );
        }
        assert_eq!(reads.len(), live_reads.len(), "cash_gate {cash_gate}: as many hooks");
        assert_eq!(
            last,
            live_final,
            "cash_gate {cash_gate}: the final equity, backtest {} and paper mount {}",
            x(last),
            x(live_final)
        );
    }
}
