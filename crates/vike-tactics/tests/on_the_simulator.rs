//! Rules written in the language, run on `vike-simulator`'s engine with the in-bar rules the strategy lab
//! runs (`vike_model::InBarRules`): each drill is one of the lab's own (`desk.rs`'s self-check), and its
//! fills are the ones the lab's rows were booked from. The runner holds the bars, as the lab's does,
//! so the rule reads the bar under way after its own fill (`RuleRun::on_fill_within`). A run of several
//! symbols trades another through `Tactics::on` as it would trade it as its own.

use vike_marketdata::Bar;
use vike_model::InBarRules;
use vike_model::OrderSide::{Long, Short};
use vike_model::{
    Commission, Fill, OrderBroker, OrderEvent, OrderEventKind, OrderStrategyId, Slippage, Strategy,
};
use vike_simulator::{OrderBrokerSimulator, StrategyEngine, StrategyEngineConfig};
use vike_tactics::Part;
use vike_tactics::{Rule, RuleDefaults, RuleRun, Tactics, TacticsTrail};

const BAR_MS: i64 = 900_000;
const SYMBOL: &str = "ETHUSDT";

fn bar(k: i64, open: f64, high: f64, low: f64, close: f64) -> Bar {
    Bar { timestamp: k * BAR_MS, open, high, low, close, volume: 0.0, symbol: None }
}

fn flat(k: i64, price: f64) -> Bar {
    bar(k, price, price, price, price)
}

/// A rule written as what it does on bar `k`, and after a fill inside bar `k`.
struct Script {
    on_bar: fn(&mut Tactics<'_>, i64),
    after_fill: fn(&mut Tactics<'_>, i64),
}

fn quiet(_: &mut Tactics<'_>, _: i64) {}

impl Rule for Script {
    fn defaults(&self) -> RuleDefaults {
        RuleDefaults::PLAIN
    }
    fn on_bar(&mut self, strategy: &mut Tactics<'_>, bar: &Bar) {
        (self.on_bar)(strategy, bar.timestamp / BAR_MS);
    }
    fn after_fill(&mut self, strategy: &mut Tactics<'_>, bar: &Bar) {
        (self.after_fill)(strategy, bar.timestamp / BAR_MS);
    }
}

/// The run, the fills it got, `(ts, side, size, price)`, and every order event it heard.
struct Taped {
    run: RuleRun<Script>,
    bars: Vec<Bar>,
    fills: Vec<(i64, i32, f64, f64)>,
    events: Vec<OrderEvent>,
}

impl Strategy<OrderBrokerSimulator> for Taped {
    fn on_bar(&mut self, broker: &mut OrderBrokerSimulator, bar: &Bar) {
        self.run.on_bar(broker, bar);
    }
    fn on_fill(&mut self, broker: &mut OrderBrokerSimulator, fill: &Fill) {
        self.fills.push((fill.timestamp, fill.side, fill.size, fill.price));
        let at = self.bars.partition_point(|b| b.timestamp <= broker.now()).saturating_sub(1);
        let under_way = self.bars[at].clone();
        self.run.on_fill_within(broker, fill, &under_way);
    }
    fn on_order_event(&mut self, broker: &mut OrderBrokerSimulator, event: &OrderEvent) {
        self.events.push(*event);
        self.run.on_order_event(broker, event);
    }
}

/// The fills of `rule` over `bars`, trading up to the last bar, the lab's in-bar rules on.
fn tape(
    bars: &[Bar],
    rule: Script,
    run: impl FnOnce(RuleRun<Script>) -> RuleRun<Script>,
) -> Vec<(i64, i32, f64, f64)> {
    taped(bars, rule, run).fills
}

/// The lab's in-bar rules, with cash enough for any drill.
fn lab_params() -> StrategyEngineConfig {
    StrategyEngineConfig {
        cash: 1_000_000.0,
        in_bar: InBarRules {
            path_walk: true,
            queue_order: true,
            trail_from_fill: true,
            reduce_only_at_fill: true,
            ..InBarRules::default()
        },
        ..StrategyEngineConfig::default()
    }
}

/// [`tape`]'s whole run: its fills and the order events it heard.
fn taped(
    bars: &[Bar],
    rule: Script,
    run: impl FnOnce(RuleRun<Script>) -> RuleRun<Script>,
) -> Taped {
    let last = bars.last().expect("bars").timestamp;
    let run = run(RuleRun::new(rule, vike_marketdata::Symbol::new(SYMBOL))
        .trade_size(vike_model::order_units(1.0))
        .tick(0.01)
        .trading(0, last));
    let params = lab_params();
    let taped = Taped { run, bars: bars.to_vec(), fills: Vec::new(), events: Vec::new() };
    let mut engine = StrategyEngine::new(vec![(SYMBOL.to_string(), bars.to_vec())], taped, params);
    let result = engine.run();
    assert_eq!(
        result.simulator().unwrap().intrabar_both_hit,
        0,
        "the coarse lane settled an order"
    );
    engine.strategy
}

fn plain(on_bar: fn(&mut Tactics<'_>, i64)) -> Script {
    Script { on_bar, after_fill: quiet }
}

const B: i64 = BAR_MS;

#[test]
fn a_trail_issued_with_its_entry_activates_and_fires_in_the_entry_bar() {
    fn trailing(s: &mut Tactics<'_>, k: i64) {
        if k == 0 {
            s.entry(Long).label("A");
            s.exit(Long).label("X").trail(TacticsTrail { after_ticks: 100.0, by_ticks: 50.0 });
        }
    }
    fn touching(s: &mut Tactics<'_>, k: i64) {
        if k == 0 {
            s.entry(Long).label("A");
            s.exit(Long).label("X").trail(TacticsTrail { after_ticks: 100.0, by_ticks: 0.0 });
        }
    }
    let trailed = [flat(0, 100.0), bar(1, 100.0, 102.0, 99.9, 100.5), flat(2, 100.5)];
    assert_eq!(
        tape(&trailed, plain(trailing), |r| r),
        [(B, 1, 1.0, 100.0), (B, -1, 1.0, 101.5)],
        "it activates at 101 and fires 0.5 under the high"
    );
    assert_eq!(
        tape(&trailed, plain(touching), |r| r),
        [(B, 1, 1.0, 100.0), (B, -1, 1.0, 101.0)],
        "with no offset it leaves at 101 itself"
    );
}

#[test]
fn the_rule_run_again_after_its_target_turns_short_at_the_next_point_of_the_walk() {
    fn enter(s: &mut Tactics<'_>, k: i64) {
        if k == 0 {
            s.entry(Long).label("A");
            s.exit(Long).label("X").take(101.0);
        }
    }
    fn turn(s: &mut Tactics<'_>, k: i64) {
        if k == 1 && s.position() == 0.0 {
            s.entry(Short).label("B");
        }
    }
    let rerun = [flat(0, 100.0), bar(1, 100.0, 102.0, 99.5, 101.5), flat(2, 101.5)];
    assert_eq!(
        tape(&rerun, Script { on_bar: enter, after_fill: turn }, |r| r),
        [(B, 1, 1.0, 100.0), (B, -1, 1.0, 101.0), (B, -1, 1.0, 102.0)]
    );
}

#[test]
fn a_buy_stop_and_a_sell_stop_at_one_level_go_buy_first() {
    fn tie(s: &mut Tactics<'_>, k: i64) {
        if k == 0 {
            s.entry(Short).label("S").stop(100.0);
            s.entry(Long).label("B").stop(100.0);
        }
    }
    let bars = [flat(0, 100.0), flat(1, 100.0), flat(2, 100.0)];
    assert_eq!(tape(&bars, plain(tie), |r| r), [(B, 1, 1.0, 100.0), (B, -1, 1.0, 100.0)]);
}

#[test]
fn a_free_stop_closes_and_opens_and_a_free_limit_closes_that() {
    fn free(s: &mut Tactics<'_>, k: i64) {
        match k {
            0 => {
                s.entry(Long).label("A");
                s.order(Short).label("S").size(3.0).stop(95.0);
            }
            3 => {
                s.order(Long.part(2)).label("B").size(2.0).limit(93.0);
            }
            _ => {}
        }
    }
    let bars = [
        flat(0, 100.0),
        flat(1, 100.0),
        bar(2, 100.0, 100.0, 94.0, 94.0),
        flat(3, 94.0),
        bar(4, 94.0, 94.0, 92.0, 92.0),
        flat(5, 92.0),
    ];
    assert_eq!(
        tape(&bars, plain(free), |r| r),
        [(B, 1, 1.0, 100.0), (2 * B, -1, 3.0, 95.0), (4 * B, 1, 2.0, 93.0)]
    );
}

#[test]
fn the_fill_that_reaches_the_cap_closes_and_no_entry_follows() {
    fn trade(s: &mut Tactics<'_>, k: i64) {
        match k {
            0 => {
                s.entry(Long).label("A");
            }
            1 => {
                s.entry(Short).label("B");
            }
            2 => {
                s.entry(Long.part(2)).label("C");
            }
            _ => {}
        }
    }
    let bars = [flat(0, 100.0), flat(1, 100.0), flat(2, 101.0), flat(3, 102.0), flat(4, 102.0)];
    assert_eq!(
        tape(&bars, plain(trade), |r| r.fills_a_day(2)),
        [(B, 1, 1.0, 100.0), (2 * B, -1, 2.0, 101.0), (2 * B, 1, 1.0, 101.0)]
    );
}

#[test]
fn an_exit_issued_with_its_resting_entry_by_both_rules() {
    fn resting(s: &mut Tactics<'_>, k: i64) {
        if k == 0 {
            s.entry(Long).label("E").stop(105.0);
            s.exit(Long).label("X").stop(95.0);
        }
    }
    let dip_then_rise =
        [flat(0, 100.0), bar(1, 100.0, 106.0, 94.0, 100.0), bar(2, 100.0, 100.0, 90.0, 91.0)];
    assert_eq!(
        tape(&dip_then_rise, plain(resting), |r| r),
        [(B, 1, 1.0, 105.0)],
        "the reference's backtest rule: the dip spends the stop before the entry fills"
    );
    assert_eq!(
        tape(&dip_then_rise, plain(resting), |r| r.bound_exits(true)),
        [(B, 1, 1.0, 105.0), (2 * B, -1, 1.0, 95.0)],
        "bound to its entry, the stop works from the entry's fill"
    );
}

#[test]
fn on_the_simulator_an_iceberg_fills_as_its_whole_limit_and_a_chase_on_bars_ends_unfilled() {
    fn limit(s: &mut Tactics<'_>, k: i64) {
        if k == 0 {
            s.entry(Long).label("A").size(3.0).limit(99.5);
        }
    }
    fn iceberg(s: &mut Tactics<'_>, k: i64) {
        if k == 0 {
            s.entry(Long).label("A").size(3.0).limit(99.5).iceberg(1.0);
        }
    }
    fn chase(s: &mut Tactics<'_>, k: i64) {
        if k == 0 {
            s.entry(Long).label("A").chase();
        }
    }
    let dip = [flat(0, 100.0), bar(1, 100.0, 100.0, 99.0, 99.5), flat(2, 99.5)];
    let whole = tape(&dip, plain(limit), |r| r);
    assert_eq!(whole, [(B, 1, 3.0, 99.5)]);
    assert_eq!(
        tape(&dip, plain(iceberg), |r| r),
        whole,
        "no bar shows a queue: the whole limit's fills"
    );
    // the one emulation law (decision 0275) follows a book's touch, so a bar run ends it unfilled,
    // and the strategy hears that end under the order's id
    let chased = taped(&dip, plain(chase), |r| r);
    assert!(chased.fills.is_empty(), "{:?}", chased.fills);
    let ends: Vec<_> = chased.events.iter().filter(|e| e.kind.is_terminal()).collect();
    assert!(
        matches!(ends.as_slice(), [e] if e.order_strategy_id == OrderStrategyId::new(1)),
        "one end, under the first order's id: {:?}",
        chased.events
    );
}

#[test]
fn on_the_simulator_the_strategy_hears_a_refused_iceberg_as_a_denied_order() {
    fn hidden(s: &mut Tactics<'_>, k: i64) {
        if k == 0 {
            s.entry(Long).label("A").limit(99.5).iceberg(0.0);
        }
    }
    let dip = [flat(0, 100.0), bar(1, 100.0, 100.0, 99.0, 99.5), flat(2, 99.5)];
    let run = taped(&dip, plain(hidden), |r| r);
    let no_slice = vike_tactics::refusals::RefusalTacticsOrder::IcebergNoSlice {
        name: "A".into(),
        display: 0.0,
    }
    .error_code();
    assert!(run.fills.is_empty(), "{:?}", run.fills);
    let heard: Vec<(Option<u64>, &OrderEventKind)> = run
        .events
        .iter()
        .map(|e| (e.order_strategy_id.map(OrderStrategyId::get), &e.kind))
        .collect();
    assert!(
        matches!(heard.as_slice(), [(Some(1), OrderEventKind::Denied { error, .. })]
            if error.written() == no_slice),
        "one terminal Denied, under the id its refusal took, by name: {heard:?}"
    );
}

#[test]
fn on_the_simulator_a_fired_stop_limit_entry_named_again_restates_no_trigger() {
    // named again every bar, as `tactics_cross`'s short is: a sell stop at 99.5 limited at 99.0
    fn restated(s: &mut Tactics<'_>, _: i64) {
        s.entry(Short).label("A").stop(99.5).limit(99.0);
    }
    // bar 1 gaps under the stop and never reaches the limit: the stop fires, the order rests as the
    // plain limit it released, unfilled, with no trigger left to move
    let gap = [
        flat(0, 100.0),
        bar(1, 98.0, 98.4, 97.5, 98.0),
        flat(2, 98.0),
        flat(3, 98.0),
        flat(4, 98.0),
    ];
    let run = taped(&gap, plain(restated), |r| r);
    assert!(run.fills.is_empty(), "the released limit never fills: {:?}", run.fills);
    assert!(!run.events.iter().any(|e| e.kind.is_terminal()), "it still works: {:?}", run.events);
    let refused: Vec<_> = run
        .events
        .iter()
        .filter(|e| matches!(e.kind, OrderEventKind::ModifyRejected { .. }))
        .collect();
    assert!(refused.is_empty(), "a fired entry's trigger is restated: {refused:?}");
}

// ---- several symbols (`RuleRun::trades`, `Tactics::on`) ----

/// The symbol the two-symbol drill reads its signal on, and the run's own there.
const SIGNAL: &str = "BTCUSDT";

/// Acts on the bars of `signal`, trading `trade` through `Tactics::on` (the run's own symbol when
/// the two are one), and keeps `(k, position, position_of(trade))` as each of its hooks starts.
struct Signal {
    signal: &'static str,
    trade: &'static str,
    held: Vec<(i64, f64, f64)>,
}

impl Rule for Signal {
    fn defaults(&self) -> RuleDefaults {
        RuleDefaults::PLAIN
    }
    fn on_bar(&mut self, s: &mut Tactics<'_>, bar: &Bar) {
        if bar.symbol.as_deref() != Some(self.signal) {
            return;
        }
        let k = bar.timestamp / BAR_MS;
        let trade = s.symbol_of(self.trade).expect("the run trades its trade symbol");
        self.held.push((k, s.position(), s.position_of(trade)));
        let s = s.on(trade);
        match k {
            0 => {
                s.entry(Long).label("L");
                s.exit(Long).label("L").stop(95.0);
            }
            3 => {
                s.entry(Short).label("S");
            }
            4 => {
                s.close(Short);
            }
            _ => {}
        }
    }
}

/// A run over every series in `bars`, and each fill it got: `(ts, symbol, side, size, price, id)`, the
/// id of the order it names (`0` for none).
struct Several {
    run: RuleRun<Signal>,
    fills: Vec<(i64, String, i32, f64, f64, u64)>,
}

impl Strategy<OrderBrokerSimulator> for Several {
    fn on_bar(&mut self, broker: &mut OrderBrokerSimulator, bar: &Bar) {
        self.run.on_bar(broker, bar);
    }
    fn on_fill(&mut self, broker: &mut OrderBrokerSimulator, fill: &Fill) {
        let (symbol, id) =
            (fill.symbol.to_string(), fill.order_strategy_id.map_or(0, |id| id.get()));
        self.fills.push((fill.timestamp, symbol, fill.side, fill.size, fill.price, id));
        self.run.on_fill(broker, fill);
    }
    fn on_order_event(&mut self, broker: &mut OrderBrokerSimulator, event: &OrderEvent) {
        self.run.on_order_event(broker, event);
    }
}

/// `run` over `bars`, on the lab's in-bar rules.
fn several(bars: Vec<(String, Vec<Bar>)>, run: RuleRun<Signal>) -> Several {
    let several = Several { run, fills: Vec::new() };
    let mut engine = StrategyEngine::new(bars, several, lab_params());
    let result = engine.run();
    assert_eq!(
        result.simulator().unwrap().intrabar_both_hit,
        0,
        "the coarse lane settled an order"
    );
    engine.strategy
}

/// The plan's example: the signal is BTC, the trade is ETH, one rule. ETH's entry, its stop, a short
/// and its close fill exactly as the same rule trading ETH as its own symbol, under the same ids, the
/// position read through `position_of` while the run's own stays flat.
#[test]
fn on_the_simulator_a_signal_on_one_symbol_trades_another_as_its_own_would_be() {
    let eth = vec![
        flat(0, 100.0),
        flat(1, 101.0),
        bar(2, 101.0, 101.0, 94.0, 96.0),
        flat(3, 96.0),
        flat(4, 97.0),
        flat(5, 98.0),
        flat(6, 98.0),
    ];
    let btc: Vec<Bar> = (0..7).map(|k| flat(k, 50_000.0)).collect();
    let rule = |signal| Signal { signal, trade: SYMBOL, held: Vec::new() };

    let two = several(
        vec![(SIGNAL.to_string(), btc), (SYMBOL.to_string(), eth.clone())],
        RuleRun::new(rule(SIGNAL), vike_marketdata::Symbol::new(SIGNAL))
            .trade_size(vike_model::order_units(1.0))
            .tick(0.01)
            .trades(&[SYMBOL]),
    );
    let at =
        |k: i64, side: i32, price: f64, id: u64| (k * B, SYMBOL.to_string(), side, 1.0, price, id);
    assert_eq!(
        two.fills,
        [at(1, 1, 101.0, 1), at(2, -1, 95.0, 2), at(4, -1, 97.0, 3), at(5, 1, 98.0, 4)],
        "the entry, its stop, the short and its close, each under the id its placing returned"
    );
    let held = &two.run.rule().held;
    assert!(held.iter().all(|h| h.1 == 0.0), "the run's own symbol stays flat: {held:?}");
    let eth_held: Vec<f64> = held.iter().map(|h| h.2).collect();
    assert_eq!(eth_held, [0.0, 1.0, 0.0, 0.0, -1.0, 0.0, 0.0]);

    let one = several(
        vec![(SYMBOL.to_string(), eth)],
        RuleRun::new(rule(SYMBOL), vike_marketdata::Symbol::new(SYMBOL))
            .trade_size(vike_model::order_units(1.0))
            .tick(0.01),
    );
    assert_eq!(
        one.fills, two.fills,
        "on its own symbol the same rule fills the same, under the same ids"
    );
}

/// Book W35: a rule's forecast reaches the simulator's record of the run at the bar it was published
/// at, on the run's own symbol, inside the run's window only, as an order (the window `[0, 2B)` leaves
/// the last bar out); one published on a symbol the run does not hold (the door's id outside the universe) is
/// REFUSED (decision 0318: a strategy forecasts only a symbol of its universe): nothing recorded, one warn naming
/// it; no order moves.
#[test]
fn on_the_simulator_a_rules_forecasts_are_recorded_in_the_runs_result() {
    fn forecast(value: f64) -> vike_model::Forecast {
        vike_model::Forecast::new(value, BAR_MS, None).expect("a forecast the rule takes")
    }
    fn forecasting(s: &mut Tactics<'_>, k: i64) {
        s.forecast(forecast(0.01 * k as f64));
    }
    struct Beside(RuleRun<Script>);
    impl Strategy<OrderBrokerSimulator> for Beside {
        fn on_bar(&mut self, broker: &mut OrderBrokerSimulator, bar: &Bar) {
            self.0.on_bar(broker, bar);
            if bar.timestamp == B {
                let btc =
                    OrderBroker::symbol(broker, "BTCUSDT").expect("its own id outside the run");
                OrderBroker::publish_forecast(broker, btc, forecast(-0.5));
            }
        }
    }
    let bars: Vec<Bar> = (0..3).map(|k| flat(k, 100.0)).collect();
    let run = RuleRun::new(plain(forecasting), vike_marketdata::Symbol::new(SYMBOL))
        .trade_size(vike_model::order_units(1.0))
        .tick(0.01)
        .trading(0, 2 * BAR_MS);
    let config = StrategyEngineConfig::default();
    let mut engine = StrategyEngine::new(vec![(SYMBOL.to_string(), bars)], Beside(run), config);
    let (result, logs) = vike_log::capture::captured(|| engine.run());
    let got: Vec<(i64, &str, f64)> = result
        .forecasts
        .iter()
        .map(|r| (r.timestamp, r.symbol.as_str(), r.forecast.value()))
        .collect();
    assert_eq!(got, [(0, SYMBOL, 0.0), (B, SYMBOL, 0.01)], "the outside one is refused");
    let refused: Vec<&str> = logs
        .iter()
        .filter(|e| {
            e.level.to_string() == "WARN" && e.message.contains("declare it to forecast it")
        })
        .map(|e| e.message.as_str())
        .collect();
    assert_eq!(refused, ["BTCUSDT is not in this strategy's symbols(); declare it to forecast it"]);
    assert!(result.forecasts.iter().all(|r| r.forecast.horizon_ms() == BAR_MS));
    assert!(
        result.trades.is_empty() && result.simulator().unwrap().dropped.is_empty(),
        "a forecast is no order"
    );
}

/// A rule's header commission is the commission it states to its run (`vike_model::Strategy::commission_stated`,
/// decision 0269, which a backtest charges when its profile states none): `per_contract(0.05)` on one
/// contract in and out, charged with that schedule, pays 0.10 a round trip; a plain header states none.
#[test]
fn a_per_contract_header_states_the_schedule_that_charges_it() {
    fn round_trip(s: &mut Tactics<'_>, k: i64) {
        if k == 0 {
            s.entry(Long).label("A");
        }
        if k == 2 {
            s.close(Long);
        }
    }
    let header = RuleDefaults { commission: Commission::per_contract(0.05), ..RuleDefaults::PLAIN };
    let run = RuleRun::new(plain(round_trip), vike_marketdata::Symbol::new(SYMBOL))
        .trade_size(vike_model::order_units(1.0))
        .defaults(header)
        .trading(0, 4 * BAR_MS);
    let stated = Strategy::<OrderBrokerSimulator>::commission_stated(&run);
    let per_contract = vike_model::CommissionSchedule::PerShareWithFloor {
        per_share: 0.05,
        min: 0.0,
        max_percent: 0.0,
    };
    assert_eq!(stated, Some(per_contract));
    let free = RuleRun::new(plain(quiet), vike_marketdata::Symbol::new(SYMBOL))
        .trade_size(vike_model::order_units(1.0));
    assert_eq!(
        Strategy::<OrderBrokerSimulator>::commission_stated(&free),
        None,
        "a free header states none"
    );
    let bars: Vec<Bar> = (0..5).map(|k| flat(k, 100.0)).collect();
    let config = StrategyEngineConfig { commission_schedule: stated, ..lab_params() };
    let mut engine = StrategyEngine::new(vec![(SYMBOL.to_string(), bars)], run, config);
    let result = engine.run();
    assert!(
        (result.commissions_paid - 0.10).abs() < 1e-12,
        "a round trip paid {}",
        result.commissions_paid
    );
}

/// A rule's header slippage is the slippage table it states to its run
/// (`vike_model::Strategy::stated_slippage`, the owner's ruling of 2026-11-18): a percent as a rule
/// states it is the table's fraction, ticks keep their tick, and none (the plain header) states none.
#[test]
fn a_header_states_its_slippage_as_the_profiles_table() {
    let stated = |slippage| {
        let run = RuleRun::new(plain(quiet), vike_marketdata::Symbol::new(SYMBOL))
            .trade_size(vike_model::order_units(1.0))
            .defaults(RuleDefaults { slippage, ..RuleDefaults::PLAIN });
        Strategy::<OrderBrokerSimulator>::stated_slippage(&run)
    };
    let ticks = stated(Slippage::ticks(2.0, 0.25)).expect("stated");
    assert_eq!((ticks.model.word(), ticks.ticks, ticks.tick), ("ticks", Some(2.0), Some(0.25)));
    assert_eq!(ticks.check(), Ok(()), "a table the profile's own check takes");
    let percent = stated(Slippage::percent(0.05)).expect("stated");
    assert_eq!((percent.model.word(), percent.value), ("percent", Some(0.05 / 100.0)));
    assert_eq!(stated(Slippage::None), None);
    let plain_run = RuleRun::new(plain(quiet), vike_marketdata::Symbol::new(SYMBOL))
        .trade_size(vike_model::order_units(1.0));
    assert_eq!(
        Strategy::<OrderBrokerSimulator>::stated_slippage(&plain_run),
        None,
        "PLAIN states none"
    );
}
