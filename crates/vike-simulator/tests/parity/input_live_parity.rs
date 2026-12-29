//! **The as-of agreement of a strategy's INPUTS** (decision 0271): the backtest (`OrderBrokerSimulator`'s view of
//! `StrategyEngineConfig::inputs`) and the live core (a mount's inputs, opened through `CoreConfig::input_opener`)
//! read the same input bar at every decision, because both ask the one rule, `vike_marketdata::Bar::closed_at`,
//! at the same instant: a bar step's CLOSE.
//!
//! One portable probe (`impl<B: OrderBroker> Strategy<B>`) records what it read at each decision; the two runs
//! must record the same list, tuple for tuple. The inputs are the traded symbol's own higher timeframe and a
//! user's daily lane, and the decisions cross every boundary: an input bar closing exactly at the decision
//! (seen), the bar in progress (never seen), and the decisions before the first input bar closes (nothing).
//! Each decision also records the input's whole closed history (`OrderBroker::input_bars`), which the two must hold
//! alike, bar for bar. The live run is checked twice: with every input bar in the stored history the opener answers, and with
//! the history holding only the first bar while the rest ARRIVE on the bar lane, each closing before the
//! decision that shares its close, and once more with each such bar arriving just AFTER that decision's own bar
//! (the feed promises neither order; the live moment waits, decision 0271's limit (a) closed by decision 0307).
//!
//! The STEP (`Strategy::on_bar_step`) is the same decision at the same close, so it reads the same inputs: the
//! probe recording at its step instead of its bar holds the bar's list bit for bit on the simulator's plain and
//! portfolio lanes and on the live core.

use std::sync::{Arc, Mutex};
use vike_model::Venue;
use vike_order_sessions::OrderSessions;

use vike_core::{CoreConfig, InputRead, Mount, spawn_core};
use vike_execution::testing::RecordingClient;
use vike_execution::{Account, BalanceMode, BarUpdate, Engine};
use vike_marketdata::Bar;
use vike_model::{BarStep, InputId, OrderBroker, RiskLimits, Strategy};
use vike_risk::RiskGate;
use vike_simulator::{
    InputSeries, Inputs, StrategyEngine, StrategyEngineConfig, StrategyEngineMount,
};

const VENUE: Venue = Venue::Binance;
const SYMBOL: &str = "BTCUSDT";
const H: i64 = 3_600_000;
const H4: i64 = 4 * H;
const DAY: i64 = 24 * H;
const HIGHER: &str = "binance:BTCUSDT:4h";
const LANE: &str = "user-mine:binance:USDT-USD:1d";
/// [`HIGHER`]'s and [`LANE`]'s places in the probe's declared inputs.
const HIGHER_AT: InputId = InputId::from_u32(0);
const LANE_AT: InputId = InputId::from_u32(1);
/// Thirty hourly decisions: past the day bar's close, across seven 4h closes.
const HOURS: i64 = 30;

fn bar(ts: i64, close: f64) -> Bar {
    vike_simulator::test_support::bar(ts, close, close, close, close, 1.0)
}

/// The run's own hourly bars, each close naming its hour.
fn own() -> Vec<Bar> {
    (0..HOURS).map(|k| bar(k * H, 100.0 + k as f64)).collect()
}

/// The 4h input: one bar per four hours, each close naming its index.
fn higher() -> Vec<Bar> {
    (0..8).map(|k| bar(k * H4, 10.0 * (k + 1) as f64)).collect()
}

/// The lane: two day bars.
fn lane() -> Vec<Bar> {
    vec![bar(0, 1.0), bar(DAY, 2.0)]
}

/// A decision's `(ts, the 4h input's last close, the lane's, the 4h input's closed history as closes)`.
type Look = (i64, Option<f64>, Option<f64>, Vec<f64>);

/// A look without its history.
fn head(look: &Look) -> (i64, Option<f64>, Option<f64>) {
    (look.0, look.1, look.2)
}

/// A look bit for bit.
type LookBits = (i64, Option<u64>, Option<u64>, Vec<u64>);

/// The looks bit for bit: what the step's runs must hold alike.
fn bits(looks: &[Look]) -> Vec<LookBits> {
    looks
        .iter()
        .map(|(ts, higher, lane, history)| {
            let history = history.iter().map(|x| x.to_bits()).collect();
            (*ts, higher.map(f64::to_bits), lane.map(f64::to_bits), history)
        })
        .collect()
}

/// PORTABLE: the backtest and the live core mount this very code. `.1`: it records at its STEP
/// (`Strategy::on_bar_step`), else at its bar.
struct Probe(Arc<Mutex<Vec<Look>>>, bool);

impl Probe {
    fn look<B: OrderBroker>(&self, b: &B, timestamp: i64) {
        let history = b.input_bars(HIGHER_AT).iter().map(|x| x.close).collect();
        let look = (
            timestamp,
            b.input(HIGHER_AT).map(|x| x.close),
            b.input(LANE_AT).map(|x| x.close),
            history,
        );
        self.0.lock().unwrap().push(look);
    }
}

impl<B: OrderBroker> Strategy<B> for Probe {
    fn inputs(&self) -> Vec<String> {
        vec![HIGHER.to_string(), LANE.to_string()]
    }
    fn hears_bar_steps(&self) -> bool {
        self.1
    }
    fn on_bar(&mut self, b: &mut B, bar: &Bar) {
        if !self.1 {
            self.look(b, bar.timestamp);
        }
    }
    fn on_bar_step(&mut self, b: &mut B, step: &BarStep<'_>) {
        self.look(b, step.timestamp);
    }
}

fn config() -> StrategyEngineConfig {
    let series = |name: &str, interval_ms, bars| InputSeries {
        name: name.to_string(),
        interval_ms,
        bars,
        perp_metrics: Vec::new(),
        of_symbol: None,
    };
    StrategyEngineConfig {
        cash: 1_000_000.0,
        inputs: Inputs {
            bar_ms: H,
            series: vec![series(HIGHER, H4, higher()), series(LANE, DAY, lane())],
        },
        ..StrategyEngineConfig::default()
    }
}

fn backtest(step: bool) -> Vec<Look> {
    let looks = Arc::new(Mutex::new(Vec::new()));
    let probe = Probe(Arc::clone(&looks), step);
    StrategyEngine::new(vec![(SYMBOL.to_string(), own())], probe, config()).run();
    looks.lock().unwrap().clone()
}

/// The probe as the one mount of a portfolio run, recording at its step.
fn portfolio() -> Vec<Look> {
    let looks = Arc::new(Mutex::new(Vec::new()));
    let mount = StrategyEngineMount {
        strategy: Box::new(Probe(Arc::clone(&looks), true)),
        symbols: vec![SYMBOL.to_string()],
        budget: None,
    };
    StrategyEngine::new_mounted(vec![(SYMBOL.to_string(), own())], vec![mount], config()).run();
    looks.lock().unwrap().clone()
}

/// The live core over the same bars: the opener answers `stored` of each input, and every bar of the 4h
/// input it did not is sent on the bar lane just before the own bar whose close it shares, or just AFTER it
/// when `late` (the order the feed may deliver them in: the live moment waits for it).
fn live(stored: usize, late: bool, step: bool) -> Vec<Look> {
    let looks = Arc::new(Mutex::new(Vec::new()));
    let engine = Engine::new(
        Account::new(1.0, VENUE, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        RecordingClient::<OrderSessions>::default(),
        VENUE,
        SYMBOL,
    );
    let config = CoreConfig {
        seed_cash: 1_000_000.0,
        strategy: Some(Mount {
            order_client_id_code: None,
            account: None,
            symbols: Vec::new(),
            controller_id: None,
            underlying_symbol: None,
            venue: VENUE,
            symbol: SYMBOL.into(),
            interval: "1h".into(),
            strategy: Box::new(Probe(Arc::clone(&looks), step)).into(),
        }),
        input_opener: Some(Box::new(
            move |name: &str, _venue: &str, _symbol: &str, _interval: &str| match name {
                HIGHER => Ok(InputRead {
                    key: vike_model::SeriesKey::from_words(VENUE.word(), SYMBOL, "4h")
                        .expect("a series key"),
                    interval_ms: H4,
                    bars: higher().into_iter().take(stored).collect(),
                    calendar: None,
                    streamed: false,
                    perp_metrics: None,
                }),
                LANE => Ok(InputRead {
                    // a user lane: its venue's series with the lane leading its symbol (`SeriesKey`'s doc)
                    key: vike_model::SeriesKey::from_words(
                        vike_model::Venue::Binance.word(),
                        "user-mine:USDT-USD",
                        "1d",
                    )
                    .expect("a series key"),
                    interval_ms: DAY,
                    bars: lane(),
                    calendar: None,
                    streamed: false,
                    perp_metrics: None,
                }),
                other => Err(format!("no series {other}")),
            },
        )),
        ..CoreConfig::default()
    };
    let handle = spawn_core(engine, config);
    let send = |interval: &str, bar: Bar| {
        let update = BarUpdate {
            venue: VENUE,
            symbol: SYMBOL.into(),
            interval: vike_marketdata::interval::BarInterval::from_word(interval)
                .expect("a bar interval"),
            bar,
            sides: None,
            lane: vike_execution::SeriesLaneNo::NONE,
        };
        handle.bar_sender().close(update).unwrap();
    };
    let pending: Vec<Bar> = higher().into_iter().skip(stored).collect();
    for b in own() {
        let decision = b.timestamp + H;
        let shared: Vec<Bar> =
            pending.iter().filter(|p| p.timestamp + H4 == decision).cloned().collect();
        if late {
            send("1h", b);
            shared.into_iter().for_each(|p| send("4h", p));
        } else {
            shared.into_iter().for_each(|p| send("4h", p));
            send("1h", b);
        }
    }
    handle.shutdown_and_join();
    looks.lock().unwrap().clone()
}

/// **The two runs read the same input bar at every decision**, the stored history and the streamed bars
/// alike, and the boundary is where the rule puts it.
#[test]
fn the_backtest_and_the_live_core_read_an_input_as_of_the_same_close() {
    let reference = backtest(false);
    assert_eq!(reference.len(), HOURS as usize);
    // The boundary, spelled once: the decision at 04:00 (the bar opened at 03:00) sees the 4h bar that
    // closes then; the one at 03:00 does not, and nothing is seen before the first 4h close.
    assert_eq!(head(&reference[2]), (2 * H, None, None));
    assert_eq!(head(&reference[3]), (3 * H, Some(10.0), None));
    assert_eq!(head(&reference[6]), (6 * H, Some(10.0), None));
    assert_eq!(head(&reference[7]), (7 * H, Some(20.0), None));
    assert_eq!(reference[22].2, None, "the day bar in progress at 23:00 is not seen");
    assert_eq!(reference[23].2, Some(1.0), "the day bar closing at 24:00 is");
    assert_eq!(
        reference[7].3,
        vec![10.0, 20.0],
        "the history: every 4h bar closed by 08:00, oldest first"
    );
    assert_eq!(live(8, false, false), reference, "every input bar in the stored history");
    assert_eq!(
        live(1, false, false),
        reference,
        "the history's first bar, the rest on the bar lane"
    );
    // Decision 0271's limit (a), closed: the input bar of a shared close arriving AFTER the decision's own bar
    // is still read at that decision (its moment waits for it, `vike_core::MOMENT_TIMEOUT_DEFAULT_MS` at most).
    assert_eq!(live(1, true, false), reference, "each input bar arriving just after the own bar");
}

/// **The step reads its inputs where its bar does**, as of the CLOSE, bit for bit: the simulator's plain and
/// portfolio lanes and the live core (stored and streamed inputs alike) hold the bar's list. Live once lent the
/// step its inputs as of the OPEN, so the 4h bar closing at a decision went unseen there until the next one.
#[test]
fn the_step_reads_its_inputs_as_of_its_close_on_both_engines() {
    let reference = bits(&backtest(false));
    assert_eq!(bits(&backtest(true)), reference, "the simulator's plain lane");
    assert_eq!(bits(&portfolio()), reference, "the simulator's portfolio lane");
    assert_eq!(bits(&live(8, false, true)), reference, "live, every input bar stored");
    assert_eq!(bits(&live(1, false, true)), reference, "live, the input bars on the bar lane");
    assert_eq!(
        bits(&live(1, true, true)),
        reference,
        "live, each input bar just after the own bar"
    );
}

/// A perp-metrics input of the traded symbol (decision 0328, verdict 4).
const PERP: &str = "perp_metrics:binance:BTCUSDT";

/// The perp's rows: one every 90 minutes from 00:30, so they fall between decisions and exactly on them (every 3 hours
/// from 02:00); each funding rate names its index.
fn perp_rows() -> Vec<vike_marketdata::PerpMetric> {
    (0..20)
        .map(|k| vike_marketdata::PerpMetric {
            ts: H / 2 + k * 3 * H / 2,
            funding_rate: Some(k as f64),
            ..vike_marketdata::PerpMetric::default()
        })
        .collect()
}

/// A decision's `(ts, the ts of every perp-metrics row seen, the last row's funding rate)`.
type PerpLook = (i64, Vec<i64>, Option<f64>);

/// PORTABLE: records the perp-metrics rows it saw at each decision.
struct PerpProbe(Arc<Mutex<Vec<PerpLook>>>);

impl<B: OrderBroker> Strategy<B> for PerpProbe {
    fn inputs(&self) -> Vec<String> {
        vec![PERP.to_string()]
    }
    fn on_bar(&mut self, b: &mut B, bar: &Bar) {
        let input = InputId::from_u32(0);
        let seen = b.perp_metrics(input).iter().map(|r| r.ts).collect();
        let look = (bar.timestamp, seen, b.perp_metric(input).and_then(|r| r.funding_rate));
        self.0.lock().unwrap().push(look);
    }
}

/// The live core over the same bars: the opener answers the first `stored` rows, and every later row is sent as a
/// perp-metrics seed (the tradehub's timer read) just before the own bar whose decision first sees it.
fn live_perp(stored: usize) -> Vec<PerpLook> {
    let looks = Arc::new(Mutex::new(Vec::new()));
    let engine = Engine::new(
        Account::new(1.0, VENUE, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        RecordingClient::<OrderSessions>::default(),
        VENUE,
        SYMBOL,
    );
    let config = CoreConfig {
        seed_cash: 1_000_000.0,
        strategy: Some(Mount {
            order_client_id_code: None,
            account: None,
            symbols: Vec::new(),
            controller_id: None,
            underlying_symbol: None,
            venue: VENUE,
            symbol: SYMBOL.into(),
            interval: "1h".into(),
            strategy: Box::new(PerpProbe(Arc::clone(&looks))).into(),
        }),
        input_opener: Some(Box::new(move |name: &str, _: &str, _: &str, _: &str| match name {
            PERP => Ok(InputRead {
                key: vike_model::SeriesKey::from_words(VENUE.word(), SYMBOL, "1d")
                    .expect("a series key"),
                interval_ms: DAY,
                bars: Vec::new(),
                calendar: None,
                streamed: false,
                perp_metrics: Some(perp_rows().into_iter().take(stored).collect()),
            }),
            other => Err(format!("no series {other}")),
        })),
        ..CoreConfig::default()
    };
    let handle = spawn_core(engine, config);
    let mut pending: Vec<vike_marketdata::PerpMetric> =
        perp_rows().into_iter().skip(stored).collect();
    for b in own() {
        let decision = b.timestamp + H;
        let due = pending.partition_point(|r| r.ts <= decision);
        if due > 0 {
            let rows: Vec<_> = pending.drain(..due).collect();
            let seed = vike_execution::PerpMetricSeed { venue: VENUE, symbol: SYMBOL.into(), rows };
            handle.bar_sender().perp_metrics(seed).unwrap();
        }
        let update = BarUpdate {
            venue: VENUE,
            symbol: SYMBOL.into(),
            interval: vike_marketdata::interval::BarInterval::from_word("1h").expect("1h"),
            bar: b,
            sides: None,
            lane: vike_execution::SeriesLaneNo::NONE,
        };
        handle.bar_sender().close(update).unwrap();
    }
    handle.shutdown_and_join();
    looks.lock().unwrap().clone()
}

/// **The backtest and the live core see the same perp-metrics rows at every decision** (decision 0328, verdict 4): a
/// row is seen once the decision (a bar step's close) is at or past its `ts`, on both engines, whether the row was in
/// the history the opener answered or arrived later on the core's lane.
#[test]
fn the_backtest_and_the_live_core_see_the_same_perp_metrics_rows() {
    let looks = Arc::new(Mutex::new(Vec::new()));
    let series = InputSeries {
        name: PERP.to_string(),
        interval_ms: 0,
        bars: Vec::new(),
        perp_metrics: perp_rows(),
        of_symbol: None,
    };
    let config = StrategyEngineConfig {
        cash: 1_000_000.0,
        inputs: Inputs { bar_ms: H, series: vec![series] },
        ..StrategyEngineConfig::default()
    };
    StrategyEngine::new(vec![(SYMBOL.to_string(), own())], PerpProbe(Arc::clone(&looks)), config)
        .run();
    let reference = looks.lock().unwrap().clone();
    assert_eq!(reference.len(), HOURS as usize);
    // The boundary, spelled once: the decision at 01:00 sees the 00:30 row alone; the one at 02:00 the row stamped
    // exactly then too, and the one at 03:00 nothing newer (the next row is at 03:30).
    assert_eq!(reference[0], (0, vec![H / 2], Some(0.0)));
    assert_eq!(reference[1], (H, vec![H / 2, 2 * H], Some(1.0)));
    assert_eq!(reference[2], (2 * H, vec![H / 2, 2 * H], Some(1.0)));
    assert_eq!(live_perp(20), reference, "every row in the history the opener answered");
    assert_eq!(live_perp(1), reference, "the first row stored, the rest seeded on the core's lane");
}

/// The leg of the per-symbol parity below.
const LEG: &str = "ETHUSDT";

/// The leg's perp rows: one every two hours from 00:15, each funding rate 100 plus its index, so its rows differ from
/// [`perp_rows`]' in time and in value.
fn leg_rows() -> Vec<vike_marketdata::PerpMetric> {
    (0..16)
        .map(|k| vike_marketdata::PerpMetric {
            ts: H / 4 + k * 2 * H,
            funding_rate: Some(100.0 + k as f64),
            ..vike_marketdata::PerpMetric::default()
        })
        .collect()
}

/// A decision's `(ts, the ts of every row seen of [`SYMBOL`]'s own perp, of [`LEG`]'s, and each one's last rate)`.
type SymbolsLook = (i64, Vec<i64>, Vec<i64>, Option<f64>, Option<f64>);

/// PORTABLE: declares the short form `perp_metrics` and records each symbol's own rows it saw at each decision, the
/// symbols by name through the one door.
struct SymbolsProbe(Arc<Mutex<Vec<SymbolsLook>>>);

impl<B: OrderBroker> Strategy<B> for SymbolsProbe {
    fn inputs(&self) -> Vec<String> {
        vec!["perp_metrics".to_string()]
    }
    fn symbols(&self) -> Vec<String> {
        vec![LEG.to_string()]
    }
    fn on_bar(&mut self, b: &mut B, bar: &Bar) {
        let (own, leg) = (b.symbol(SYMBOL).expect("own"), b.symbol(LEG).expect("leg"));
        let seen = |id| b.perp_metrics_of(id).iter().map(|r| r.ts).collect::<Vec<_>>();
        let rate = |id| b.perp_metric_of(id).and_then(|r| r.funding_rate);
        let look = (bar.timestamp, seen(own), seen(leg), rate(own), rate(leg));
        self.0.lock().unwrap().push(look);
    }
}

/// One look per decision: each engine fans a step out to both symbols' bars, which read the same rows.
fn per_decision(mut looks: Vec<SymbolsLook>) -> Vec<SymbolsLook> {
    looks.dedup_by_key(|look| look.0);
    looks
}

/// The live core over the own bars, the leg declared: the opener answers the first `stored` rows of whichever symbol
/// it is asked the short form for, and every later row of each is sent as its perp's seed just before the own bar whose
/// decision first sees it.
fn live_symbols(stored: usize) -> Vec<SymbolsLook> {
    let looks = Arc::new(Mutex::new(Vec::new()));
    let mut engine = Engine::new(
        Account::new(1.0, VENUE, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        RecordingClient::<OrderSessions>::default(),
        VENUE,
        SYMBOL,
    );
    engine.set_extra_symbols(vec![LEG.into()]);
    let rows_of = |symbol: &str| if symbol == LEG { leg_rows() } else { perp_rows() };
    let config = CoreConfig {
        seed_cash: 1_000_000.0,
        strategy: Some(Mount {
            order_client_id_code: None,
            account: None,
            symbols: vec![vike_core::MountLeg::same_venue(LEG)],
            controller_id: None,
            underlying_symbol: None,
            venue: VENUE,
            symbol: SYMBOL.into(),
            interval: "1h".into(),
            strategy: Box::new(SymbolsProbe(Arc::clone(&looks))).into(),
        }),
        input_opener: Some(Box::new(move |name: &str, _: &str, symbol: &str, _: &str| {
            if name != "perp_metrics" {
                return Err(format!("no series {name}"));
            }
            Ok(InputRead {
                key: vike_model::SeriesKey::from_words(VENUE.word(), symbol, "1d")
                    .expect("a series key"),
                interval_ms: DAY,
                bars: Vec::new(),
                calendar: None,
                streamed: false,
                perp_metrics: Some(rows_of(symbol).into_iter().take(stored).collect()),
            })
        })),
        ..CoreConfig::default()
    };
    let handle = spawn_core(engine, config);
    let mut pending: Vec<(&str, Vec<vike_marketdata::PerpMetric>)> = [SYMBOL, LEG]
        .into_iter()
        .map(|s| (s, rows_of(s).into_iter().skip(stored).collect()))
        .collect();
    for b in own() {
        let decision = b.timestamp + H;
        for (symbol, rows) in &mut pending {
            let due = rows.partition_point(|r| r.ts <= decision);
            if due > 0 {
                let rows = rows.drain(..due).collect();
                let symbol = (*symbol).into();
                let seed = vike_execution::PerpMetricSeed { venue: VENUE, symbol, rows };
                handle.bar_sender().perp_metrics(seed).unwrap();
            }
        }
        // the own bar then the leg's, the backtest's fan-out order
        for symbol in [SYMBOL, LEG] {
            let update = BarUpdate {
                venue: VENUE,
                symbol: symbol.into(),
                interval: vike_marketdata::interval::BarInterval::from_word("1h").expect("1h"),
                bar: Bar { symbol: None, ..b.clone() },
                sides: None,
                lane: vike_execution::SeriesLaneNo::NONE,
            };
            handle.bar_sender().close(update).unwrap();
        }
    }
    handle.shutdown_and_join();
    per_decision(looks.lock().unwrap().clone())
}

/// **The backtest and the live core see the same rows of each symbol's own perp at every decision** (the short form
/// `perp_metrics` read per symbol, decision 0328's amendment of 2026-12-16): the simulator's run of two symbols, each
/// with its own series, and a live mount of the first with the second as its leg, whether a row was in the history the
/// opener answered or arrived later on the core's lane.
#[test]
fn the_backtest_and_the_live_core_see_each_symbols_own_perp_metrics_alike() {
    let looks = Arc::new(Mutex::new(Vec::new()));
    let series = |symbol: &str, perp_metrics| InputSeries {
        name: "perp_metrics".to_string(),
        interval_ms: 0,
        bars: Vec::new(),
        perp_metrics,
        of_symbol: Some(symbol.to_string()),
    };
    let config = StrategyEngineConfig {
        cash: 1_000_000.0,
        inputs: Inputs {
            bar_ms: H,
            series: vec![series(SYMBOL, perp_rows()), series(LEG, leg_rows())],
        },
        ..StrategyEngineConfig::default()
    };
    let bars = vec![(SYMBOL.to_string(), own()), (LEG.to_string(), own())];
    StrategyEngine::new(bars, SymbolsProbe(Arc::clone(&looks)), config).run();
    let reference = per_decision(looks.lock().unwrap().clone());
    assert_eq!(reference.len(), HOURS as usize);
    // Spelled once: the decision at 01:00 sees the own 00:30 row and the leg's 00:15 one, each its own rate.
    assert_eq!(reference[0], (0, vec![H / 2], vec![H / 4], Some(0.0), Some(100.0)));
    assert_eq!(live_symbols(16), reference, "every row in the history the opener answered");
    assert_eq!(
        live_symbols(1),
        reference,
        "the first row stored, the rest seeded on the core's lane"
    );
}
