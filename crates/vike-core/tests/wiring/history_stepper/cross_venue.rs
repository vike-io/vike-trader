//! **A cross-venue strategy on the core's history run equals the simulator** (decision 0307 as amended 2026-12-13): a
//! spread strategy on binance BTCUSDT with ETHUSDT on bybit as its leg, acting on its own symbol's bar, folds on the
//! core's run as ONE moment of both venues' bars a close, and its fills and closed trades are bit-identical to the
//! simulator's portfolio run, once filling at the NEXT OPEN and once at the CLOSE (two runs, never merged). The
//! simulator calls `on_bar` on the leg's slot too; the strategy ignores a bar that is not its own. A run whose mount
//! decides on a series the run does not step is refused at its start.
//!
//! The leg trades a symbol of its own: a leg named like the mount's own symbol reads the mount's own bars by that name
//! (`declared_views`' first match), which this suite does not exercise.

use super::*;

use std::sync::Mutex;
use vike_model::{Fill, OrderBroker, OrderPlacement, SymbolId, TradeClosedRow};

/// What the spread strategy heard, on either engine.
#[derive(Default)]
struct Heard {
    fills: Vec<Fill>,
    trades: Vec<TradeClosedRow>,
}

/// Long 1 of its own symbol while its close less its leg's (the leg's last bar) is above that spread's EMA, short 1
/// below, from its tenth own bar on, each reversing the other at market; a bar of another symbol is ignored.
struct Spread {
    ema: f64,
    seen: usize,
    side: i32,
    heard: Arc<Mutex<Heard>>,
}

impl<B: OrderBroker> Strategy<B> for Spread {
    fn on_bar(&mut self, broker: &mut B, bar: &Bar) {
        if bar.symbol.and_then(|s| broker.symbol_id(s)) != Some(SymbolId::OWN) {
            return;
        }
        let Some(leg) = broker.bars(SymbolId::from_index(1)).last() else { return };
        let spread = bar.close - leg.close;
        self.ema = if self.seen == 0 { spread } else { self.ema + 0.2 * (spread - self.ema) };
        self.seen += 1;
        let side = if spread > self.ema { 1 } else { -1 };
        if self.seen < 10 || side == self.side {
            return;
        }
        let qty = if self.side == 0 { 1.0 } else { 2.0 };
        self.side = side;
        broker.place(SymbolId::OWN, "", side, qty, OrderPlacement::Market, false);
    }
    fn on_fill(&mut self, broker: &mut B, fill: &Fill) {
        let mut heard = self.heard.lock().unwrap();
        heard.fills.push(fill.clone());
        let booked = heard.trades.len();
        if let Some(rows) = broker.closed_trades() {
            heard.trades.extend_from_slice(&rows[booked..]);
        }
    }
}

const STEPS: i64 = 400;

/// `STEPS` 1h bars of `symbol` from `START`: a price pulled to `anchor` with LCG noise of its own `seed`.
fn walk(symbol: &str, anchor: f64, seed: u64) -> Vec<Bar> {
    let mut state = seed;
    let mut noise = move || {
        state =
            state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (state >> 11) as f64 / (1u64 << 53) as f64 - 0.5
    };
    let mut price = anchor;
    let symbol = Some(vike_marketdata::Symbol::new(symbol));
    (0..STEPS)
        .map(|k| {
            let open = price;
            price += 0.05 * (anchor - price) + 0.02 * price * noise();
            let (high, low) = (open.max(price) * 1.001, open.min(price) / 1.001);
            Bar { symbol, ..Bar::ohlcv(START + k * HOUR, open, high, low, price, 10.0) }
        })
        .collect()
}

fn spread(heard: &Arc<Mutex<Heard>>) -> Spread {
    Spread { ema: 0.0, seen: 0, side: 0, heard: Arc::clone(heard) }
}

/// The simulator's portfolio run of the spread over both series, filling at the close when `at_close`.
fn simulator(at_close: bool) -> Heard {
    let heard = Arc::new(Mutex::new(Heard::default()));
    let config = vike_simulator::StrategyEngineConfig {
        cash: 100_000.0,
        in_bar: vike_model::InBarRules {
            fill_at_close: at_close,
            ..vike_model::InBarRules::default()
        },
        inputs: vike_simulator::Inputs { bar_ms: HOUR, series: Vec::new() },
        ..vike_simulator::StrategyEngineConfig::default()
    };
    let mount = vike_simulator::StrategyEngineMount {
        strategy: Box::new(spread(&heard)),
        symbols: vec!["BTCUSDT".into(), "ETHUSDT".into()],
        budget: None,
    };
    let series = vec![
        ("BTCUSDT".into(), walk("BTCUSDT", 30_000.0, 7)),
        ("ETHUSDT".into(), walk("ETHUSDT", 2_000.0, 11)),
    ];
    let mut engine = vike_simulator::StrategyEngine::new_mounted(series, vec![mount], config);
    engine.run();
    drop(engine);
    Arc::into_inner(heard).expect("the engine is dropped").into_inner().unwrap()
}

/// A stated `paper` engine of `venue` on `symbol`'s book, no costs.
pub(super) fn paper_on(
    venue: Venue,
    symbol: &str,
) -> vike_execution::Engine<vike_paper::ExecutionClientPaper> {
    let mut engine = vike_execution::Engine::new(
        vike_execution::Account::new(1.0, venue, None, vike_execution::BalanceMode::Delta),
        vike_risk::RiskGate::new(vike_model::RiskLimits::new()),
        vike_paper::ExecutionClientPaper::new(venue, symbol, 0.0, 0.0, 0.0),
        venue,
        symbol,
    );
    engine.share_sessions(vike_order_sessions::test_support::table());
    engine.set_tier(vike_model::AccountTier::Paper);
    engine
}

/// The core's stepper over binance (BTCUSDT) and bybit (ETHUSDT), the spread mounted on binance with its leg on bybit
/// (`fill = "close"` when `at_close`), and its two series.
fn stepper(
    heard: &Arc<Mutex<Heard>>,
    at_close: bool,
) -> (
    CoreStepper<vike_paper::ExecutionClientPaper>,
    vike_core::history::SeriesId,
    vike_core::history::SeriesId,
) {
    let mut mount = mount_of(Venue::Binance, "BTCUSDT", "1h", Box::new(spread(heard)));
    mount.symbols = vec![vike_core::MountLeg::at("ETHUSDT", Venue::Bybit)];
    mount.controller_id = Some("xv".into());
    let closers = if at_close { vec![vike_model::MountId::new("xv")] } else { Vec::new() };
    let config = CoreConfig {
        seed_cash: 100_000.0,
        strategy: Some(mount),
        mount_fills_at_close: closers.into_iter().collect(),
        ..CoreConfig::default()
    };
    let extras = vec![(100_000.0, paper_on(Venue::Bybit, "ETHUSDT"))];
    let mut core = CoreStepper::new(paper_on(Venue::Binance, "BTCUSDT"), extras, config, START);
    let key = |venue: Venue, symbol: &str| {
        vike_model::SeriesKey::from_words(venue.word(), symbol, "1h").expect("a key")
    };
    let btc = core.series(key(Venue::Binance, "BTCUSDT"), Arc::new(walk("BTCUSDT", 30_000.0, 7)));
    let eth = core.series(key(Venue::Bybit, "ETHUSDT"), Arc::new(walk("ETHUSDT", 2_000.0, 11)));
    (core, btc, eth)
}

/// The core's history run of the spread over both venues' series, one joint moment a close: sampled into `told` when
/// one is given (`CoreStepper::run_sampled`).
fn core_run(at_close: bool, told: Option<&mut Told>) -> Heard {
    let heard = Arc::new(Mutex::new(Heard::default()));
    let (mut core, btc, eth) = stepper(&heard, at_close);
    match told {
        Some(told) => core.run_sampled(&[btc, eth], told),
        None => core.run(&[btc, eth]),
    }
    while let Some(due) = core.next_deadline().filter(|&due| due < i64::MAX) {
        core.at(due);
        core.boundary();
    }
    assert_eq!(core.fault(), None, "the stepped core faulted");
    drop(core.finish());
    Arc::into_inner(heard).expect("the core is dropped").into_inner().unwrap()
}

/// Every fill and closed trade of `a` and `b`, field by field, numbers by their bits.
fn assert_same(a: &Heard, b: &Heard, mode: &str) {
    let fill = |f: &Fill| {
        (
            f.timestamp,
            f.side,
            f.size.to_bits(),
            f.price.to_bits(),
            f.commission.to_bits(),
            f.is_maker,
        )
    };
    let trade = |t: &TradeClosedRow| {
        (
            t.symbol,
            t.side,
            t.entry_timestamp,
            t.entry_bar,
            t.entry_price.to_bits(),
            t.exit_timestamp,
            t.exit_bar,
            t.exit_price.to_bits(),
            t.qty.to_bits(),
            t.pnl.to_bits(),
            t.net.to_bits(),
        )
    };
    assert!(
        a.fills.len() > 10,
        "{mode}: the comparison needs real trading: {} fills",
        a.fills.len()
    );
    assert_eq!(
        a.fills.iter().map(fill).collect::<Vec<_>>(),
        b.fills.iter().map(fill).collect::<Vec<_>>(),
        "{mode}"
    );
    assert_eq!(
        a.trades.iter().map(trade).collect::<Vec<_>>(),
        b.trades.iter().map(trade).collect::<Vec<_>>(),
        "{mode}"
    );
}

#[test]
fn a_cross_venue_run_fills_as_the_simulator_at_the_next_open() {
    assert_same(&simulator(false), &core_run(false, None), "next open");
}

#[test]
fn a_cross_venue_run_fills_as_the_simulator_at_the_close() {
    assert_same(&simulator(true), &core_run(true, None), "close");
}

/// Each close a sampled run told and how many engines the core then routed to.
#[derive(Default)]
struct Told(Vec<(i64, usize)>);

impl<C: vike_execution::ExecutionClient> vike_core::history::StepSink<C> for Told {
    fn step(&mut self, ts: i64, read: vike_core::history::CoreRead<'_, C>) {
        self.0.push((ts, read.engines()));
    }
}

/// **A sampled run of two engines is told once a step and folds as the run does** (`CoreStepper::run_sampled`'s copy
/// for a core of several engines): the sink is told at every close, reading both engines, and the spread's fills and
/// closed trades are the unsampled run's.
#[test]
fn a_cross_venue_sampled_run_is_told_once_a_step() {
    let mut told = Told::default();
    let sampled = core_run(false, Some(&mut told));
    let steps: Vec<(i64, usize)> = (1..=STEPS).map(|k| (START + k * HOUR, 2)).collect();
    assert_eq!(told.0, steps, "told once a step, at its close, of both engines");
    assert_same(&core_run(false, None), &sampled, "sampled");
}

/// **A run whose mount decides on a series it does not step is refused at its start**: the spread's leg is filed but
/// not a member of the run.
#[test]
#[should_panic(expected = "a history run steps every series its mounts decide on")]
fn a_run_refuses_a_mount_whose_leg_it_does_not_step() {
    let heard = Arc::new(Mutex::new(Heard::default()));
    let (mut core, btc, _eth) = stepper(&heard, false);
    core.run(&[btc]);
}
