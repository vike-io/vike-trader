//! **The RL and hedging environments' byte pin**: one FNV-1a digest (`vike_utility::fnv`) per lane, each
//! folding `f64::to_bits` of everything the lane answers, held against a recorded constant.
//!
//! - [`BAR_EPISODE`]: one bar-lane episode drawn by a fixed seed from a history split by time
//!   (`with_training_end`), under nonzero commissions and slippage, driven by a scripted mix of
//!   `TargetPosition` and `Quotes`: every step's observation, reward and end, then the episode's equity
//!   curve and closed trades.
//! - [`TICK_EPISODE`]: one tick-lane episode under a latency model and a queue model, the same folds.
//! - [`TRAINING_ROWS`]: `hedging_training_rows`' features, labels and path count.
//! - [`HEDGE_EPISODE`]: one `HedgingEnvironment` episode's rewards and observed features.
//!
//! The constants were recorded where the environments were written, so a crate move that carries them
//! keeps every bit (the move's proof). A deliberate engine-law change re-records them in its own PR and
//! says why; nothing else may.

use vike_analytics::TradingRecord;
use vike_fills::latency::LatencyModelKind;
use vike_fills::queue_model::QueueModelKind;
use vike_marketdata::{Bar, L2BookLevel, L2BookUpdate, L2BookUpdateKind, OptionKind};
use vike_ml_agent_training::{
    AgentAction, AgentEnvironment, AgentEvent, AgentObservation, AgentQuote, AgentStep,
    HedgedOption, HedgingEnvironment, hedging_training_rows,
};
use vike_simulator::test_support::{bar, quote, trade};
use vike_simulator::{StrategyEngineConfig, TickEvent};
use vike_utility::fnv::Fnv1a64;

// Recorded 2026-12-14 in vike-simulator, at the environments' first home (37 and 55 closed trades).
const BAR_EPISODE: u64 = 0x44be_8674_ab16_5d97;
const TICK_EPISODE: u64 = 0x832a_f57e_aa66_62bd;
const TRAINING_ROWS: u64 = 0x1bae_b5ee_4510_b830;
const HEDGE_EPISODE: u64 = 0xc8d4_fbd2_d5c6_0908;

const SYMBOL: &str = "PIN";

/// The digest in progress: every number folded as its bits, little-endian.
struct Digest(Fnv1a64);

impl Digest {
    fn new() -> Self {
        Digest(Fnv1a64::new())
    }

    fn float(&mut self, x: f64) {
        self.0.write(&x.to_bits().to_le_bytes());
    }

    fn int(&mut self, x: i64) {
        self.0.write(&x.to_le_bytes());
    }

    fn observation(&mut self, seen: &AgentObservation) {
        self.int(seen.timestamp);
        self.int(match &seen.event {
            AgentEvent::Bar(_) => 0,
            AgentEvent::Quote(_) => 1,
            AgentEvent::Trade(_) => 2,
            AgentEvent::Book(_) => 3,
        });
        for x in [seen.price, seen.position, seen.average_price, seen.equity] {
            self.float(x);
        }
    }

    fn step(&mut self, step: &AgentStep) {
        self.observation(&step.observation);
        self.float(step.reward);
        self.int(i64::from(step.done));
    }

    fn record(&mut self, record: &TradingRecord) {
        record.equity_curve.iter().for_each(|x| self.float(*x));
        for trade in &record.trades {
            for x in [trade.entry_price, trade.exit_price, trade.size, trade.pnl, trade.commissions]
            {
                self.float(x);
            }
            self.int(trade.entry_timestamp);
            self.int(trade.exit_timestamp);
            self.int(i64::from(trade.is_long));
        }
        self.float(record.final_equity);
        self.float(record.commissions_paid);
    }
}

/// A tape whose close walks a fixed integer cycle around 100, each bar opening at the close before it.
fn bars(n: usize) -> Vec<Bar> {
    let mut close = 100.0;
    (0..n)
        .map(|i| {
            let open = close;
            close += ((i * 7 % 11) as f64 - 5.0) * 0.25;
            let volume = 1_000.0 + (i % 13) as f64 * 10.0;
            bar(
                i as i64 * 60_000,
                open,
                open.max(close) + 0.5,
                open.min(close) - 0.5,
                close,
                volume,
            )
        })
        .collect()
}

fn costs() -> StrategyEngineConfig {
    StrategyEngineConfig {
        commission_rate: 0.0005,
        maker_commission: Some(0.0002),
        slippage: 0.0003,
        ..Default::default()
    }
}

/// The scripted action at decision `k` over a mark of `price`.
fn action(k: usize, price: f64) -> AgentAction {
    let quote = |offset: f64, size: f64| Some(AgentQuote { price: price + offset, size });
    match k % 6 {
        0 => AgentAction::TargetPosition([1.0, -2.0, 0.5, 0.0][k / 6 % 4]),
        1 => AgentAction::Quotes { bid: quote(-0.25, 1.0), ask: quote(0.25, 1.5) },
        2 => AgentAction::Quotes { bid: quote(-0.5, 2.0), ask: None },
        3 => AgentAction::TargetPosition(-1.0),
        4 => AgentAction::Quotes { bid: None, ask: quote(0.75, 0.5) },
        _ => AgentAction::TargetPosition(0.25 * (k % 9) as f64 - 1.0),
    }
}

/// Play one episode from `first` with the scripted actions, folding every step and then the result.
fn play(environment: &mut AgentEnvironment, first: AgentObservation) -> (u64, usize) {
    let mut digest = Digest::new();
    digest.observation(&first);
    let mut price = first.price;
    let mut k = 0;
    loop {
        let step = environment.step(action(k, price)).expect("a step");
        digest.step(&step);
        k += 1;
        if step.done {
            break;
        }
        price = step.observation.price;
    }
    let result = environment.episode_result().expect("the episode's result");
    digest.record(result);
    (digest.0.finish(), result.trades.len())
}

fn bar_episode() -> (u64, usize) {
    let mut environment =
        AgentEnvironment::over_bars(SYMBOL, bars(300), costs).with_training_end(200);
    let first = environment.reset(42, 60).expect("a training episode");
    play(&mut environment, first)
}

/// A book of 3 a side, then quotes and prints walking around it.
fn ticks() -> Vec<TickEvent> {
    let mut tape = vec![TickEvent::Book(Box::new(L2BookUpdate {
        timestamp: 1,
        local_timestamp: 0,
        sequence: 1,
        kind: L2BookUpdateKind::Snapshot,
        tick_size: 0.01,
        bids: vec![L2BookLevel::new(99.0, 3.0)],
        asks: vec![L2BookLevel::new(101.0, 3.0)],
        symbol: SYMBOL.into(),
    }))];
    for i in 1..90_i64 {
        let ts = 1 + i * 10;
        let drift = ((i % 7) as f64 - 3.0) * 0.25;
        tape.push(match i % 3 {
            0 => quote(SYMBOL, ts, 99.0 + drift, 101.0 + drift, 3.0, 3.0),
            1 => trade(SYMBOL, ts, 99.0 + drift, 2.5),
            _ => trade(SYMBOL, ts, 101.0 + drift, 2.5),
        });
    }
    tape
}

fn tick_episode() -> (u64, usize) {
    let config = || StrategyEngineConfig {
        latency_model: Some(LatencyModelKind::constant(2_000_000, 1_000_000)),
        queue_model: Some(QueueModelKind::ProbPower(2.0)),
        ..costs()
    };
    let mut environment = AgentEnvironment::over_ticks(SYMBOL, ticks(), config);
    let first = environment.reset(7, 80).expect("a tick episode");
    play(&mut environment, first)
}

fn short_call() -> HedgedOption {
    HedgedOption {
        right: OptionKind::Call,
        strike_ratio: 1.02,
        quantity: -1.5,
        premium_ratio: 0.03,
    }
}

fn training_rows() -> u64 {
    let rows = hedging_training_rows(&bars(120), &short_call(), 20, 7).expect("rows");
    let mut digest = Digest::new();
    rows.features.iter().for_each(|x| digest.float(*x));
    rows.labels.iter().for_each(|x| digest.0.write(&x.to_bits().to_le_bytes()));
    digest.int(rows.paths as i64);
    digest.0.finish()
}

fn hedge_episode() -> u64 {
    let mut environment = HedgingEnvironment::over_bars(SYMBOL, bars(200), short_call(), costs)
        .expect("an environment");
    let first = environment.reset(11, 40).expect("an episode");
    let mut digest = Digest::new();
    first.features().iter().for_each(|x| digest.float(*x));
    let mut k = 0;
    loop {
        let step = environment.step(0.25 * (k % 7) as f64).expect("a step");
        digest.float(step.reward);
        step.observation.features().iter().for_each(|x| digest.float(*x));
        digest.observation(&step.observation.market);
        k += 1;
        if step.done {
            break;
        }
    }
    digest.record(environment.episode_result().expect("the hedge's run"));
    digest.0.finish()
}

#[test]
fn the_environments_answer_the_recorded_bits() {
    let (bar, bar_trades) = bar_episode();
    let (tick, tick_trades) = tick_episode();
    let (rows, hedge) = (training_rows(), hedge_episode());
    println!(
        "BAR_EPISODE = {bar:#018x} ({bar_trades} trades)\nTICK_EPISODE = {tick:#018x} ({tick_trades} \
         trades)\nTRAINING_ROWS = {rows:#018x}\nHEDGE_EPISODE = {hedge:#018x}"
    );
    assert!(bar_trades > 0 && tick_trades > 0, "an episode that trades nothing pins nothing");
    assert_eq!(
        (bar, tick, rows, hedge),
        (BAR_EPISODE, TICK_EPISODE, TRAINING_ROWS, HEDGE_EPISODE),
        "the environments' bits moved"
    );
}
