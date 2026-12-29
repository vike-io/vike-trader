//! The language's reads beside a rule's own bars, on `vike-simulator`'s engine (a dev edge): an input as of
//! the bar's close and its history (`Tactics::input`, decision 0271), the rule's inputs reaching the run
//! (`Rule::inputs` through `RuleRun`), the closed trades as the engine's ledger booked them
//! (`Tactics::closed_trades`, `Tactics::closed_net`), and a frame read with lookahead on over an input's
//! whole series (`Tactics::input_whole`, decision 0271's amendment). The per-symbol reads by id: each
//! symbol at its own index in the broker's universe, the simulator answering an id as the symbol it names,
//! the grid's tick asked only when a pass needs it. The seam's reads in the language (`Tactics::symbols`,
//! `symbol_name`, `contract_value`, `index`, `now`, `perp_metrics`, `quote_vwap`, `depth_within_price`): each the
//! broker's answer to the arguments the rule gave, and the seam's default where the broker has none. One long run,
//! ignored, prints a digest that two builds of the per-bar paths must agree on.

use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicUsize, Ordering};

use vike_marketdata::{Bar, PerpMetric};
use vike_model::OrderSide::{Long, Short};
use vike_model::{
    ContractValue, Fill, Grid, OrderBroker, OrderEvent, OrderListLeg, OrderPlacement,
    OrderStrategyId, OrderStrategyIds, RiskLimits, Strategy, TradeClosedRow,
};
use vike_model::{InputId, SymbolId, SymbolIds};
use vike_simulator::{
    InputSeries, Inputs, OrderBrokerSimulator, StrategyEngine, StrategyEngineConfig,
};
use vike_tactics::higher::{
    HigherTimeframeSourceAhead, HigherTimeframeSourceCalendar, HigherTimeframeSourceIntraday,
};
use vike_tactics::{HigherTimeframePeriod, Rule, RuleDefaults, RuleRun, Tactics, TacticsTrail};

const HOUR: i64 = 3_600_000;
const DAY: i64 = 24 * HOUR;
const SYMBOL: &str = "ETHUSDT";
const DAILY: &str = "1d";

fn bar(ts: i64, close: f64) -> Bar {
    Bar {
        timestamp: ts,
        open: close,
        high: close + 1.0,
        low: close - 1.0,
        close,
        volume: 1.0,
        symbol: None,
    }
}

/// What the rule saw of its daily input on each hourly bar: `(bar ts, last close, how many closed, the
/// closes of the last two)`.
type Seen = Vec<(i64, Option<f64>, usize, Vec<f64>)>;

/// What the rule read of its closed trades on each bar: `(bar ts, closed rows, closed net)`.
type Closed = Vec<(i64, usize, Option<f64>)>;

/// Records its input on every bar; buys 1 on bar 2 and closes it on bar 5, and records its closed trades.
struct Reader {
    seen: Seen,
    /// `(bar ts, closed rows, closed net)` on each bar.
    closed: Closed,
    /// The ledger's rows on the last bar.
    rows: Vec<TradeClosedRow>,
    k: usize,
}

impl Rule for Reader {
    fn defaults(&self) -> RuleDefaults {
        RuleDefaults::PLAIN
    }

    fn inputs(&self) -> Vec<String> {
        vec![DAILY.to_string()]
    }

    fn on_bar(&mut self, strategy: &mut Tactics<'_>, bar: &Bar) {
        let input = strategy.input(DAILY);
        let last2 = input.bars(2).iter().map(|b| b.close).collect();
        self.seen.push((bar.timestamp, input.close(), input.bars(usize::MAX).len(), last2));
        assert!(strategy.input("4h").bar().is_none(), "an undeclared name reads nothing");
        let rows = strategy.closed_trades().expect("the simulator keeps a ledger");
        self.rows = rows.to_vec();
        self.closed.push((bar.timestamp, rows.len(), strategy.closed_net()));
        match self.k {
            2 => {
                strategy.entry(Long).label("L").size(1.0);
            }
            5 => {
                strategy.close(Long);
            }
            _ => {}
        }
        self.k += 1;
    }
}

struct Driven<R>(RuleRun<R>);

impl<R: Rule> Strategy<OrderBrokerSimulator> for Driven<R> {
    fn inputs(&self) -> Vec<String> {
        Strategy::<OrderBrokerSimulator>::inputs(&self.0)
    }
    fn on_bar(&mut self, broker: &mut OrderBrokerSimulator, bar: &Bar) {
        self.0.on_bar(broker, bar);
    }
    fn on_fill(&mut self, broker: &mut OrderBrokerSimulator, fill: &Fill) {
        self.0.on_fill(broker, fill);
    }
}

/// The daily input from day 0 (closes 100 to 104) and hourly bars from day 3 to day 4 05:00.
fn days_and_hours() -> (Vec<Bar>, Vec<Bar>) {
    let days: Vec<Bar> = (0..5).map(|d| bar(d * DAY, 100.0 + d as f64)).collect();
    let hours: Vec<Bar> = (0..30).map(|h| bar(3 * DAY + h * HOUR, 50.0 + h as f64)).collect();
    (days, hours)
}

/// Records what a day read with lookahead on hands out on each bar, `(day, close)`.
struct Ahead {
    days: HigherTimeframeSourceAhead,
    seen: Vec<Vec<(i64, f64)>>,
}

impl Rule for Ahead {
    fn defaults(&self) -> RuleDefaults {
        RuleDefaults::PLAIN
    }

    fn inputs(&self) -> Vec<String> {
        vec![self.days.input().to_string()]
    }

    fn on_bar(&mut self, strategy: &mut Tactics<'_>, bar: &Bar) {
        let days = self.days.next(bar, strategy);
        self.seen.push(days.iter().map(|d| (d.timestamp, d.close)).collect());
    }
}

/// The `Ahead` rule over [`days_and_hours`], its run serving the whole series when `input_whole`.
fn run_ahead(input_whole: bool) -> Vec<Vec<(i64, f64)>> {
    let (days, hours) = days_and_hours();
    let rule = Ahead {
        days: HigherTimeframeSourceAhead::new(HigherTimeframePeriod::Day),
        seen: Vec::new(),
    };
    let series = vec![InputSeries {
        name: DAILY.to_string(),
        interval_ms: DAY,
        bars: days,
        perp_metrics: Vec::new(),
        of_symbol: None,
    }];
    let params = StrategyEngineConfig {
        inputs: Inputs { bar_ms: HOUR, series },
        input_whole,
        ..StrategyEngineConfig::default()
    };
    let symbols = vec![(SYMBOL.to_string(), hours)];
    let mut engine = StrategyEngine::new(
        symbols,
        Driven(
            RuleRun::new(rule, vike_marketdata::Symbol::new(SYMBOL))
                .trade_size(vike_model::order_units(1.0)),
        ),
        params,
    );
    engine.run();
    engine.strategy.0.rule().seen.clone()
}

/// A day read with lookahead on (`vike_tactics::higher::HigherTimeframeSourceAhead`) is handed out on its
/// first bar at its FINAL values, every day before the window with it: day 3's close (103) on day 3's
/// first hour, which a closed-bar read shows only from its last. The whole series ends at the run's last
/// bar, so day 4, still in progress there, is never handed out.
#[test]
fn a_day_read_ahead_comes_on_its_first_bar_at_its_final_values() {
    let seen = run_ahead(true);
    assert_eq!(seen.len(), 30);
    assert_eq!(seen[0], [(0, 100.0), (DAY, 101.0), (2 * DAY, 102.0), (3 * DAY, 103.0)]);
    assert!(seen[1..].iter().all(Vec::is_empty), "{seen:?}");
}

/// A run that serves no whole series (a file not marked `runs_on = "backtest"`) is refused in words on
/// the frame's first bar, never run on a frame that hands out nothing.
#[test]
#[should_panic(expected = "runs_on = \"backtest\"")]
fn a_day_read_ahead_refuses_a_run_that_serves_no_whole_series() {
    run_ahead(false);
}

/// Hourly bars from day 3, a daily input from day 0, the rule run over them: what it saw, and the bars.
fn run() -> (Seen, Closed, Vec<TradeClosedRow>, Vec<Bar>) {
    let (days, hours) = days_and_hours();
    let rule = Reader { seen: Vec::new(), closed: Vec::new(), rows: Vec::new(), k: 0 };
    let run = RuleRun::new(rule, vike_marketdata::Symbol::new(SYMBOL))
        .trade_size(vike_model::order_units(1.0))
        .trading(0, hours.last().expect("bars").timestamp);
    let declared = Strategy::<OrderBrokerSimulator>::inputs(&run);
    assert_eq!(declared, vec![DAILY.to_string()], "Run hands its rule's inputs on");
    let series = vec![InputSeries {
        name: DAILY.to_string(),
        interval_ms: DAY,
        bars: days,
        perp_metrics: Vec::new(),
        of_symbol: None,
    }];
    let params = StrategyEngineConfig {
        cash: 1_000_000.0,
        inputs: Inputs { bar_ms: HOUR, series },
        ..StrategyEngineConfig::default()
    };
    let symbols = vec![(SYMBOL.to_string(), hours.clone())];
    let mut engine = StrategyEngine::new(symbols, Driven(run), params);
    engine.run();
    let r = engine.strategy.0.rule();
    (r.seen.clone(), r.closed.clone(), r.rows.clone(), hours)
}

#[test]
fn an_input_reads_its_last_bar_closed_by_the_bar_s_close_and_its_history() {
    let (seen, _, _, hours) = run();
    // Day 2 closed at the window's open: the first bar sees it and every day before it.
    assert_eq!(seen[0], (hours[0].timestamp, Some(102.0), 3, vec![101.0, 102.0]));
    // Day 3 closes at 4 * DAY, the close of the bar opened at 3 * DAY + 23 h: seen there, not a bar earlier.
    let (before, at) = (&seen[22], &seen[23]);
    assert_eq!((before.1, before.2), (Some(102.0), 3), "the day in progress is never read");
    assert_eq!(at.0, 3 * DAY + 23 * HOUR);
    assert_eq!((at.1, at.2, at.3.clone()), (Some(103.0), 4, vec![102.0, 103.0]));
}

#[test]
fn the_closed_trades_are_the_engine_s_ledger_and_their_net_its_rows_in_order() {
    let (_, closed, rows, hours) = run();
    // Bought at bar 3's open, closed at bar 6's: no row before that fill, one from it on.
    assert_eq!(closed[5].1, 0, "nothing closed before the close fills");
    assert_eq!(closed[5].2, Some(0.0));
    assert_eq!(closed[6].1, 1, "the close's row, booked before the rule's next bar");
    let [row] = rows.as_slice() else { panic!("one row: {rows:?}") };
    assert_eq!(
        (row.side, row.qty, row.entry_timestamp, row.exit_timestamp),
        (1, 1.0, hours[3].timestamp, hours[6].timestamp)
    );
    let net = closed.last().and_then(|c| c.2).expect("a net");
    assert_eq!(net.to_bits(), (0.0 + row.net).to_bits(), "closed_net adds the rows' nets in order");
}

const QUARTER: i64 = 900_000;
const OTHER: &str = "BTCUSDT";

/// Trades its days against its weeks (`HigherTimeframeSourceCalendar` over the daily input), sized from
/// money every bar, on stop entries and exits snapped to the grid's tick, one of them trailing, and holds
/// a tenth of its position against it on a second symbol: the language's per-bar reads, all of them.
struct DaysAgainstWeeks {
    days: HigherTimeframeSourceCalendar,
    weeks: HigherTimeframeSourceCalendar,
    day: Option<f64>,
    week: Option<f64>,
    handed: (usize, usize),
}

impl Rule for DaysAgainstWeeks {
    fn defaults(&self) -> RuleDefaults {
        RuleDefaults::PLAIN
    }

    fn inputs(&self) -> Vec<String> {
        vec![DAILY.to_string()]
    }

    fn on_bar(&mut self, strategy: &mut Tactics<'_>, bar: &Bar) {
        if bar.symbol.as_deref() == Some(OTHER) {
            let want = -0.1 * strategy.position();
            let other = strategy.symbol_of(OTHER).expect("the run trades OTHER");
            let gap = want - strategy.on(other).position();
            if gap.abs() > 1e-9 {
                let side = if gap > 0.0 { Long } else { Short };
                strategy.order(side).label("hedge").size(gap.abs());
            }
            return;
        }
        let sizing = strategy.sizing();
        for d in self.days.next(bar, strategy.input(DAILY)) {
            (self.day, self.handed.0) = (Some(d.close), self.handed.0 + 1);
        }
        for w in self.weeks.next(bar, strategy.input(DAILY)) {
            (self.week, self.handed.1) = (Some(w.close), self.handed.1 + 1);
        }
        let (Some(day), Some(week)) = (self.day, self.week) else { return };
        let (held, mark) = (strategy.position(), strategy.price());
        let size = sizing.order_units_for(vike_model::percent_of_equity(10.0), mark);
        if held <= 0.0 && mark > day && day > week {
            strategy.entry(Long).label("long").size(size).stop(bar.high + 0.013);
            strategy.exit(Long).label("long guard").stop(bar.low - 1.07).take(mark + 2.03);
        } else if held >= 0.0 && mark < day && day < week {
            strategy.entry(Short).label("short").size(size).stop(bar.low - 0.013);
            let trail = TacticsTrail { after_ticks: 20.0, by_ticks: 10.0 };
            strategy.exit(Short).label("short guard").stop(bar.high + 1.07).trail(trail);
        }
    }
}

/// [`Driven`] with every fill and order end it was delivered logged, in order.
struct Logged {
    run: RuleRun<DaysAgainstWeeks>,
    log: Vec<String>,
}

impl Strategy<OrderBrokerSimulator> for Logged {
    fn inputs(&self) -> Vec<String> {
        Strategy::<OrderBrokerSimulator>::inputs(&self.run)
    }
    fn on_bar(&mut self, broker: &mut OrderBrokerSimulator, bar: &Bar) {
        self.run.on_bar(broker, bar);
    }
    fn on_fill(&mut self, broker: &mut OrderBrokerSimulator, f: &Fill) {
        let (ts, symbol, id) = (f.timestamp, &f.symbol, f.order_strategy_id);
        self.log.push(format!("{ts} {symbol} {id:?} {} {:?} @ {:?}", f.side, f.size, f.price));
        self.run.on_fill(broker, f);
    }
    fn on_order_event(&mut self, broker: &mut OrderBrokerSimulator, event: &OrderEvent) {
        self.log.push(format!("end {:?} {:?}", event.order_strategy_id, event.kind));
        self.run.on_order_event(broker, event);
    }
}

/// A walk from `price` in hundredths (integer arithmetic and one division: the same bits on every box),
/// one bar at each of `stamps`.
fn walk(stamps: &[i64], mut seed: u64, mut price: f64) -> Vec<Bar> {
    let mut out = Vec::with_capacity(stamps.len());
    for &ts in stamps {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        let step = ((seed >> 33) % 401) as f64 / 100.0 - 2.0;
        let open = price;
        price = (price + step).max(5.0);
        out.push(Bar {
            timestamp: ts,
            open,
            high: open.max(price) + 0.37,
            low: open.min(price) - 0.29,
            close: price,
            volume: 1_000.0,
            symbol: None,
        });
    }
    out
}

/// **One run held to the same bits on two builds** of the language's per-bar paths (the higher timeframe's
/// unseen days, the grid's tick, the own symbol's reads) and of the closed-trade ledger's marks: the rule
/// above over 40,000 15-minute bars of two symbols (a 3-day hole in them), its daily input from 60 days before
/// with every 17th day and a 10-day stretch missing, the grid's tick and the closed-trade ledger armed.
/// Prints a digest of the trades, the curve, the closed-trade report and every fill and order end; the same
/// command on both builds must print the same line.
#[test]
#[ignore = "a digest across two builds: cargo test -p vike-tactics --release --test reads -- --ignored --nocapture --exact a_long_run_prints_one_digest_on_every_build"]
fn a_long_run_prints_one_digest_on_every_build() {
    let start = 18_500 * DAY;
    let stamps: Vec<i64> = (0..40_288)
        .filter(|q| !(20_000..20_288).contains(q))
        .map(|q| start + q * QUARTER)
        .collect();
    let days: Vec<i64> = (-60..440)
        .filter(|d| d % 17 != 0 && !(150..160).contains(d))
        .map(|d| start + d * DAY)
        .collect();
    let rule = DaysAgainstWeeks {
        days: HigherTimeframeSourceCalendar::new(HigherTimeframePeriod::Day),
        weeks: HigherTimeframeSourceCalendar::new(HigherTimeframePeriod::Week),
        day: None,
        week: None,
        handed: (0, 0),
    };
    let series = vec![InputSeries {
        name: DAILY.to_string(),
        interval_ms: DAY,
        bars: walk(&days, 0x1A_9E7C_0FFE_E000, 100.0),
        perp_metrics: Vec::new(),
        of_symbol: None,
    }];
    let params = StrategyEngineConfig {
        cash: 100_000.0,
        commission_rate: 0.000_6,
        slippage: 0.000_4,
        risk_limits: Some(RiskLimits { tick_size: Some(0.05), ..RiskLimits::new() }),
        closed_trades: Some(Default::default()),
        inputs: Inputs { bar_ms: QUARTER, series },
        ..StrategyEngineConfig::default()
    };
    let symbols = vec![
        (SYMBOL.to_string(), walk(&stamps, 0x5EED_FACE_C0DE_1234, 100.0)),
        (OTHER.to_string(), walk(&stamps, 0x0DD5_EED0_2BAD_C0DE, 60.0)),
    ];
    let run = RuleRun::new(rule, vike_marketdata::Symbol::new(SYMBOL))
        .trade_size(vike_model::order_units(1.0))
        .trades(&[OTHER]);
    let mut engine = StrategyEngine::new(symbols, Logged { run, log: Vec::new() }, params);
    let r = engine.run();
    let (log, handed) = (&engine.strategy.log, engine.strategy.run.rule().handed);
    let text = format!(
        "{:?}\n{:?}\n{:?}\n{:?}\n{:?}\n{:?}\n{:?}\n{log:?}",
        r.trades,
        r.equity_curve.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
        r.equity_timestamp,
        r.final_equity.to_bits(),
        r.per_symbol_pnl,
        r.commissions_paid.to_bits(),
        r.closed_trades,
    );
    // the hedge is the one order on OTHER
    let hedges = log.iter().filter(|l| l.contains(&format!(" {OTHER} "))).count();
    println!(
        "DIGEST {:016x}: {} trades, {} fills and ends ({hedges} on the hedge), {} days and {} weeks \
         handed out, final equity {:?}",
        vike_utility::fnv::fnv1a64(text.as_bytes()),
        r.trades.len(),
        log.len(),
        handed.0,
        handed.1,
        r.final_equity,
    );
    assert!(r.trades.len() > 50 && hedges > 0, "the rule trades all along, on both symbols");
    assert!(r.trades.iter().any(|t| t.is_long) && r.trades.iter().any(|t| !t.is_long));
    assert!(handed.0 > 300 && handed.1 > 40, "{handed:?}: days and weeks reach the rule");
    assert!(r.closed_trades.is_some(), "the closed-trade ledger marked every bar");
}

/// A broker that records the id each per-symbol read is asked with (as `#<index>`), and how often its
/// universe is.
struct Asked {
    universe: Vec<String>,
    universe_asked: Cell<usize>,
    reads: RefCell<Vec<(&'static str, String)>>,
    /// The mount's counter its placing verbs mint from.
    ids: OrderStrategyIds,
    /// What it answers as every symbol's position.
    held: f64,
    /// The level each close sent in reaction to a fill was handed (`OrderBroker::place_close_from_fill`).
    closes: Vec<f64>,
}

impl Asked {
    fn read(&self, what: &'static str, symbol: SymbolId) {
        self.reads.borrow_mut().push((what, format!("#{}", symbol.index())));
    }
}

impl OrderBroker for Asked {
    fn place(
        &mut self,
        _: SymbolId,
        _: &str,
        _: i32,
        _: f64,
        _: OrderPlacement,
        _: bool,
    ) -> OrderStrategyId {
        self.ids.mint()
    }
    fn place_group(
        &mut self,
        _: SymbolId,
        legs: Vec<(String, OrderListLeg)>,
    ) -> Vec<OrderStrategyId> {
        legs.iter().map(|_| self.ids.mint()).collect()
    }
    fn place_close_from_fill(
        &mut self,
        _: SymbolId,
        _: &str,
        _: i32,
        _: f64,
        level: f64,
    ) -> OrderStrategyId {
        self.closes.push(level);
        self.ids.mint()
    }
    fn modify(&mut self, _: OrderStrategyId, _: Option<f64>, _: Option<f64>, _: Option<f64>) {}
    fn cancel(&mut self, _: OrderStrategyId) {}
    fn deny(&mut self, _: SymbolId, _: &str, _: f64, _: vike_errors::ErrorCode) -> OrderStrategyId {
        self.ids.mint()
    }
    fn average_price(&self, _: SymbolId) -> f64 {
        0.0
    }
    fn symbols(&self) -> SymbolIds {
        self.universe_asked.set(self.universe_asked.get() + 1);
        SymbolIds::new(self.universe.len())
    }
    fn symbol_name(&self, id: SymbolId) -> &str {
        self.universe.get(id.index()).map_or("", String::as_str)
    }
    // The door searches the list itself: `universe_asked` counts only a walk of the universe.
    fn symbol(&self, name: &str) -> Option<SymbolId> {
        if name.is_empty() {
            return Some(SymbolId::OWN);
        }
        self.universe.iter().position(|s| s == name).map(SymbolId::from_index)
    }
    fn position(&self, symbol: SymbolId) -> f64 {
        self.read("position", symbol);
        self.held
    }
    fn price(&self, symbol: SymbolId) -> f64 {
        self.read("price", symbol);
        100.0
    }
    fn equity(&self) -> f64 {
        1_000.0
    }
    fn bars(&self, _: SymbolId) -> &[Bar] {
        &[]
    }
    fn index(&self) -> usize {
        7
    }
    fn now(&self) -> i64 {
        1_234
    }
    fn instrument_grid(&self, symbol: SymbolId) -> Option<Grid> {
        self.read("grid", symbol);
        Some(Grid { tick_size: Some(0.5), lot_size: None, min_notional: None, min_qty: None })
    }
    fn contract_value(&self, symbol: SymbolId) -> Option<ContractValue> {
        self.read("value", symbol);
        Some(ContractValue::linear(1.0))
    }
    fn perp_metrics(&self, input: InputId) -> &[PerpMetric] {
        self.reads.borrow_mut().push(("perp", format!("@{}", input.index())));
        &METRICS
    }
    // a buy walks up from 100, a sell down, by its size: the side and the size reach the broker as given
    fn quote_vwap(&self, symbol: SymbolId, side: i32, qty: f64) -> Option<f64> {
        self.read("vwap", symbol);
        Some(100.0 + f64::from(side) * qty)
    }
    fn depth_within_price(&self, symbol: SymbolId, side: i32, limit_px: f64) -> f64 {
        self.read("depth", symbol);
        f64::from(side) * (limit_px - 100.0)
    }
}

/// The perp-metrics rows [`Asked`] answers for every input.
static METRICS: [PerpMetric; 1] = [PerpMetric {
    ts: 9,
    funding_rate: Some(0.000_1),
    mark: None,
    premium: None,
    open_interest: None,
}];

/// A rule that does `step` on bar `k`.
struct Steps(fn(&mut Tactics<'_>, i64));

impl Rule for Steps {
    fn defaults(&self) -> RuleDefaults {
        RuleDefaults::PLAIN
    }
    fn on_bar(&mut self, strategy: &mut Tactics<'_>, bar: &Bar) {
        (self.0)(strategy, bar.timestamp / HOUR);
    }
}

/// The reads `run` asked a broker whose universe is `universe` over three bars, and how often it asked
/// for the universe.
fn asked(universe: &[&str], run: RuleRun<Steps>) -> (Vec<(&'static str, String)>, usize) {
    let mut broker = Asked {
        universe: universe.iter().map(|s| s.to_string()).collect(),
        universe_asked: Cell::new(0),
        reads: RefCell::default(),
        ids: OrderStrategyIds::default(),
        held: 0.0,
        closes: Vec::new(),
    };
    let mut run = run.trades(&[OTHER]);
    for k in 0..3 {
        Strategy::<Asked>::on_bar(&mut run, &mut broker, &bar(k * HOUR, 100.0));
    }
    (broker.reads.take(), broker.universe_asked.get())
}

/// Each symbol is read by its id, its index in the broker's universe (sparing a strategy file's host the
/// name's check and search): the run's own at 0 ([`SymbolId::OWN`]), a leg at its own. The tactics keeps the
/// ids it is given and never walks the universe. (A read by name on a broker with no universe and a run's
/// own symbol standing after a leg's are removed behaviour: a symbol is named by its id, and OWN is 0.)
#[test]
fn every_symbol_is_read_by_its_own_index_where_the_universe_holds_it() {
    fn reads_all(s: &mut Tactics<'_>, _: i64) {
        assert_eq!(s.symbol_of(SYMBOL), Some(SymbolId::OWN), "the run's own symbol answers OWN");
        s.position();
        s.price();
        s.sizing();
        s.tick();
        let other = s.symbol_of(OTHER).expect("the broker trades OTHER");
        s.on(other).position();
        s.price();
    }
    let three_bars = |own: &str, other: &str| {
        let own = ["position", "price", "value", "grid", "grid"].map(|w| (w, own.to_string()));
        let other = ["position", "price"].map(|w| (w, other.to_string()));
        let bar: Vec<_> = own.into_iter().chain(other).collect();
        bar.iter().chain(&bar).chain(&bar).cloned().collect::<Vec<_>>()
    };
    let (reads, universe_asked) = asked(
        &[SYMBOL, OTHER],
        RuleRun::new(Steps(reads_all), vike_marketdata::Symbol::new(SYMBOL))
            .trade_size(vike_model::order_units(1.0)),
    );
    assert_eq!(reads, three_bars("#0", "#1"));
    assert_eq!(universe_asked, 0, "the tactics keeps the ids it is given");
}

/// The grid is asked for its tick only by a pass that needs one, and once a pass for each symbol made
/// current: a bar that only reads its position asks nothing, a bar stating five levels asks once, and the
/// snapped levels are the ones the grid's tick gives. With the run's own tick (`RuleRun::tick`) the run's
/// own symbol asks the grid nothing at all.
#[test]
fn the_grid_is_asked_for_its_tick_once_a_pass_and_only_when_a_level_needs_it() {
    fn levels(s: &mut Tactics<'_>, k: i64) {
        match k {
            0 => {
                s.position();
            }
            1 => {
                s.entry(Long).label("A").stop(101.3).limit(101.9);
                s.exit(Long).label("A guard").stop(90.2).take(110.7);
                assert_eq!(s.snap_limit(Short, 99.1), 99.5);
            }
            _ => {
                let own = s.snap_stop(Long, 100.3);
                let other = s.symbol_of(OTHER).expect("the broker trades OTHER");
                let other = s.on(other).snap_stop(Long, 60.3);
                let back = s.on(SymbolId::OWN).snap_stop(Long, 100.3);
                assert_eq!((own, other, back), (100.5, 60.5, 100.5));
            }
        }
    }
    let grid = |reads: Vec<(&'static str, String)>| -> Vec<String> {
        reads.into_iter().filter(|(what, _)| *what == "grid").map(|(_, symbol)| symbol).collect()
    };
    let (reads, _) = asked(
        &[SYMBOL, OTHER],
        RuleRun::new(Steps(levels), vike_marketdata::Symbol::new(SYMBOL))
            .trade_size(vike_model::order_units(1.0)),
    );
    assert_eq!(grid(reads), ["#0", "#0", "#1", "#0"], "bar 1 once, bar 2 per symbol made current");
    let (reads, _) = asked(
        &[SYMBOL, OTHER],
        RuleRun::new(Steps(levels), vike_marketdata::Symbol::new(SYMBOL))
            .trade_size(vike_model::order_units(1.0))
            .tick(0.5),
    );
    assert_eq!(grid(reads), ["#1"], "the run's own tick is the own symbol's");
}

/// A fill asks the grid for its tick only to price a trail that waited for it (and, on a run with a fills-a-day
/// cap, that cap's close): the fill of a plain entry asks the grid nothing, the fill of an entry a trail waits
/// for asks once.
#[test]
fn a_fill_asks_the_grid_for_its_tick_only_when_a_trail_waits_for_it() {
    fn plain(s: &mut Tactics<'_>, k: i64) {
        if k == 0 {
            s.entry(Long);
        }
    }
    fn trailed(s: &mut Tactics<'_>, k: i64) {
        if k == 0 {
            s.entry(Long);
            s.exit(Long).trail(TacticsTrail { after_ticks: 4.0, by_ticks: 2.0 });
        }
    }
    // The grid reads the fill of the entry `step` places on its first bar asks, and how many orders were sent in all.
    let at_its_fill = |step: fn(&mut Tactics<'_>, i64)| {
        let mut broker = Asked {
            universe: vec![SYMBOL.to_string()],
            universe_asked: Cell::new(0),
            reads: RefCell::default(),
            ids: OrderStrategyIds::default(),
            held: 0.0,
            closes: Vec::new(),
        };
        let mut run = RuleRun::new(Steps(step), vike_marketdata::Symbol::new(SYMBOL))
            .trade_size(vike_model::order_units(1.0));
        Strategy::<Asked>::on_bar(&mut run, &mut broker, &bar(0, 100.0));
        let entry = broker.ids.last().expect("the bar placed the entry");
        broker.reads.borrow_mut().clear();
        let fill = Fill {
            side: 1,
            size: 1.0,
            price: 100.0,
            commission: 0.0,
            timestamp: HOUR,
            is_maker: false,
            symbol: SYMBOL.into(),
            mode: vike_model::FillMode::NextOpen,
            order_strategy_id: Some(entry),
            rebalance_strategy_id: None,
        };
        Strategy::<Asked>::on_fill(&mut run, &mut broker, &fill);
        let grid = broker.reads.take().into_iter().filter(|(what, _)| *what == "grid").count();
        (grid, broker.ids.last().map(OrderStrategyId::get))
    };
    assert_eq!(
        at_its_fill(plain),
        (0, Some(1)),
        "no trail waits: no tick is needed, nothing is sent"
    );
    assert_eq!(at_its_fill(trailed), (1, Some(2)), "its trail is sent, in the grid's ticks");
}

/// The fills-a-day cap's close goes at the fill's price on the grid (`vike_model::round_to`), so the fill that
/// reaches the cap asks the grid for its tick with no trail waiting: on a broker whose tick is 0.5 (the run states
/// none), a fill at 100.2 closes at 100.0, not at 100.2.
#[test]
fn the_cap_s_close_is_priced_on_the_grid_s_tick_with_no_trail_waiting() {
    fn plain(s: &mut Tactics<'_>, k: i64) {
        if k == 0 {
            s.entry(Long);
        }
    }
    let mut broker = Asked {
        universe: vec![SYMBOL.to_string()],
        universe_asked: Cell::new(0),
        reads: RefCell::default(),
        ids: OrderStrategyIds::default(),
        held: 0.0,
        closes: Vec::new(),
    };
    let mut run = RuleRun::new(Steps(plain), vike_marketdata::Symbol::new(SYMBOL))
        .trade_size(vike_model::order_units(1.0))
        .fills_a_day(1);
    Strategy::<Asked>::on_bar(&mut run, &mut broker, &bar(0, 100.0));
    let entry = broker.ids.last().expect("the bar placed the entry");
    // the entry filled whole: the broker holds its lot, and the first fill of the day reaches the cap
    broker.held = 1.0;
    let fill = Fill {
        side: 1,
        size: 1.0,
        price: 100.2,
        commission: 0.0,
        timestamp: HOUR,
        is_maker: false,
        symbol: SYMBOL.into(),
        mode: vike_model::FillMode::NextOpen,
        order_strategy_id: Some(entry),
        rebalance_strategy_id: None,
    };
    Strategy::<Asked>::on_fill(&mut run, &mut broker, &fill);
    assert_eq!(broker.closes, [100.0], "the cap's close, at the fill's price on the 0.5 grid");
}

/// **The seam's reads, in the language**: each answers what the broker answers, asked of the symbol, input, side and
/// size the rule named (a side as the language's `OrderSide`, `+1` buy / `-1` sell to the broker). `symbols` walks the
/// broker's universe once a call, ids only.
#[test]
fn the_reads_answer_the_brokers() {
    fn reads_the_seam(s: &mut Tactics<'_>, _: i64) {
        let other = s.symbol_of(OTHER).expect("the broker trades OTHER");
        let view: &Tactics<'_> = s;
        let names: Vec<&str> = view.symbols().map(|id| view.symbol_name(id)).collect();
        assert_eq!(names, [SYMBOL, OTHER]);
        assert_eq!(s.contract_value(other), Some(ContractValue::linear(1.0)));
        assert_eq!((s.index(), s.now()), (7, 1_234));
        assert_eq!(s.perp_metrics(InputId::nth(1)), &METRICS[..]);
        assert_eq!(s.quote_vwap(other, Long, 2.5), Some(102.5));
        assert_eq!(s.quote_vwap(SymbolId::OWN, Short, 2.5), Some(97.5));
        assert_eq!(s.depth_within_price(other, Long, 103.0), 3.0);
        assert_eq!(s.depth_within_price(SymbolId::OWN, Short, 98.0), 2.0);
    }
    let (reads, universe_asked) = asked(
        &[SYMBOL, OTHER],
        RuleRun::new(Steps(reads_the_seam), vike_marketdata::Symbol::new(SYMBOL))
            .trade_size(vike_model::order_units(1.0)),
    );
    let bar = [("value", "#1"), ("perp", "@1"), ("vwap", "#1"), ("vwap", "#0")];
    let bar = bar.into_iter().chain([("depth", "#1"), ("depth", "#0")]);
    let bar: Vec<_> = bar.map(|(what, arg)| (what, arg.to_string())).collect();
    let three = [bar.clone(), bar.clone(), bar].concat();
    assert_eq!(reads, three, "each read forwarded, on each of three bars");
    assert_eq!(universe_asked, 3, "one walk of the universe a symbols() call");
}

/// A broker that answers only what every engine must (`OrderBroker`'s reads without a default), each defaulted read
/// left to the trait: a book-less engine with no universe.
struct Bare(OrderStrategyIds);

impl OrderBroker for Bare {
    fn place(
        &mut self,
        _: SymbolId,
        _: &str,
        _: i32,
        _: f64,
        _: OrderPlacement,
        _: bool,
    ) -> OrderStrategyId {
        self.0.mint()
    }
    fn place_group(
        &mut self,
        _: SymbolId,
        legs: Vec<(String, OrderListLeg)>,
    ) -> Vec<OrderStrategyId> {
        legs.iter().map(|_| self.0.mint()).collect()
    }
    fn modify(&mut self, _: OrderStrategyId, _: Option<f64>, _: Option<f64>, _: Option<f64>) {}
    fn cancel(&mut self, _: OrderStrategyId) {}
    fn deny(&mut self, _: SymbolId, _: &str, _: f64, _: vike_errors::ErrorCode) -> OrderStrategyId {
        self.0.mint()
    }
    fn average_price(&self, _: SymbolId) -> f64 {
        0.0
    }
    fn position(&self, _: SymbolId) -> f64 {
        0.0
    }
    fn price(&self, _: SymbolId) -> f64 {
        100.0
    }
    fn equity(&self) -> f64 {
        1_000.0
    }
    fn bars(&self, _: SymbolId) -> &[Bar] {
        &[]
    }
    fn index(&self) -> usize {
        0
    }
    fn now(&self) -> i64 {
        0
    }
}

/// The passes [`a_read_the_engine_lacks_answers_the_seam_default`]'s rule ran to its end.
static DEFAULTS_READ: AtomicUsize = AtomicUsize::new(0);

/// **A read the engine lacks answers the seam's default**, never one the language invents: no universe, no name, no
/// contract value, no perp rows, no price for a size, nothing within a price.
#[test]
fn a_read_the_engine_lacks_answers_the_seam_default() {
    fn reads_the_defaults(s: &mut Tactics<'_>, _: i64) {
        let own = SymbolId::OWN;
        assert_eq!(s.symbols().len(), 0, "no universe");
        assert_eq!(s.symbol_name(own), "");
        assert_eq!(s.contract_value(own), None);
        assert!(s.perp_metrics(InputId::nth(0)).is_empty());
        assert_eq!(s.quote_vwap(own, Long, 1.0), None, "a book-less engine does not know");
        assert_eq!(s.depth_within_price(own, Short, 99.0), 0.0, "nothing available");
        DEFAULTS_READ.fetch_add(1, Ordering::Relaxed);
    }
    let mut run = RuleRun::new(Steps(reads_the_defaults), vike_marketdata::Symbol::new(SYMBOL))
        .trade_size(vike_model::order_units(1.0));
    let mut broker = Bare(OrderStrategyIds::default());
    Strategy::<Bare>::on_bar(&mut run, &mut broker, &bar(0, 100.0));
    assert_eq!(DEFAULTS_READ.load(Ordering::Relaxed), 1, "the rule read every default");
}

/// Before each bar reaches the rule: the simulator answers every id read exactly as its own inspection read
/// of the symbol that id names (`OrderBrokerSimulator::position_of`, `OrderBrokerSimulator::price_of`, the run's
/// series in `OrderBrokerSimulator::bars`), bit for bit, for each of the two symbols the rule trades (so a read
/// of the wrong one would differ: their positions, prices and contract values do), and its daily input by its
/// declared place; `""` and the mounted symbol's name both answer [`SymbolId::OWN`]. The grid read has no
/// inspection twin left to compare with; the contract value is held to the run's own terms.
struct IdIsName {
    run: RuleRun<DaysAgainstWeeks>,
    checked: usize,
    held: usize,
}

impl Strategy<OrderBrokerSimulator> for IdIsName {
    fn inputs(&self) -> Vec<String> {
        Strategy::<OrderBrokerSimulator>::inputs(&self.run)
    }
    fn on_bar(&mut self, b: &mut OrderBrokerSimulator, bar: &Bar) {
        // The trait's own answers, each against the simulator's inspection read by name.
        let view: &OrderBrokerSimulator = b;
        let at = bar.timestamp;
        let names: Vec<&str> =
            OrderBroker::symbols(view).map(|id| OrderBroker::symbol_name(view, id)).collect();
        assert_eq!(names, [SYMBOL, OTHER]);
        assert_eq!(OrderBroker::symbol(view, ""), Some(SymbolId::OWN));
        assert_eq!(OrderBroker::symbol(view, SYMBOL), Some(SymbolId::OWN));
        let other = OrderBroker::symbol(view, OTHER);
        assert_eq!(other, Some(SymbolId::from_index(1)));
        let other = other.expect("the run trades OTHER");
        for (id, name) in [(SymbolId::OWN, SYMBOL), (other, OTHER)] {
            let same = |by_id: f64, by_name: f64, what: &str| {
                assert_eq!(by_id.to_bits(), by_name.to_bits(), "{what} of {name:?} at {at}");
            };
            let held = view.position_of(name);
            same(OrderBroker::position(view, id), held.size, "position");
            same(OrderBroker::price(view, id), view.price_of(name), "price");
            // a flat position's average reads 0 (the trait's word), a held one its entry's
            let average = if held.size == 0.0 { 0.0 } else { held.average_price };
            same(OrderBroker::average_price(view, id), average, "average");
            let slot = view.symbols.iter().position(|s| s == name).expect("a symbol of the run");
            let (by_id, series): (&[Bar], &[Bar]) = (OrderBroker::bars(view, id), &view.bars[slot]);
            assert_eq!(by_id.as_ptr(), series.as_ptr(), "{name:?}'s own series at {at}");
            assert!(by_id.len() <= series.len(), "{name:?} at {at}");
        }
        let values = (
            OrderBroker::contract_value(view, SymbolId::OWN),
            OrderBroker::contract_value(view, other),
        );
        assert_eq!(values.1, Some(ContractValue::linear(0.5)), "OTHER's value is the run's terms");
        assert_ne!(values.0, values.1, "the two symbols' values differ");
        // the daily input by its declared place, as of now; a place past the declared inputs reads nothing
        let daily = OrderBroker::input_bars(view, vike_model::InputId::nth(0));
        assert!(daily.iter().all(|d| d.timestamp <= at), "the daily input as of {at}");
        assert!(OrderBroker::input_bars(view, vike_model::InputId::nth(1)).is_empty(), "at {at}");
        self.held += usize::from(OrderBroker::position(view, SymbolId::OWN) != 0.0);
        self.checked += 1;
        self.run.on_bar(b, bar);
    }
    fn on_fill(&mut self, b: &mut OrderBrokerSimulator, f: &Fill) {
        self.run.on_fill(b, f);
    }
    fn on_order_event(&mut self, b: &mut OrderBrokerSimulator, event: &OrderEvent) {
        self.run.on_order_event(b, event);
    }
}

#[test]
fn the_simulator_answers_each_id_as_the_symbol_it_names() {
    let start = 18_500 * DAY;
    let stamps: Vec<i64> = (0..6_000).map(|q| start + q * QUARTER).collect();
    let days: Vec<i64> = (-60..70).filter(|d| d % 17 != 0).map(|d| start + d * DAY).collect();
    let rule = DaysAgainstWeeks {
        days: HigherTimeframeSourceCalendar::new(HigherTimeframePeriod::Day),
        weeks: HigherTimeframeSourceCalendar::new(HigherTimeframePeriod::Week),
        day: None,
        week: None,
        handed: (0, 0),
    };
    let series = vec![InputSeries {
        name: DAILY.to_string(),
        interval_ms: DAY,
        bars: walk(&days, 0x1A_9E7C_0FFE_E000, 100.0),
        perp_metrics: Vec::new(),
        of_symbol: None,
    }];
    let params = StrategyEngineConfig {
        cash: 100_000.0,
        risk_limits: Some(RiskLimits { tick_size: Some(0.05), ..RiskLimits::new() }),
        contract_values: vec![(OTHER.to_string(), ContractValue::linear(0.5))],
        inputs: Inputs { bar_ms: QUARTER, series },
        ..StrategyEngineConfig::default()
    };
    let symbols = vec![
        (SYMBOL.to_string(), walk(&stamps, 0x5EED_FACE_C0DE_1234, 100.0)),
        (OTHER.to_string(), walk(&stamps, 0x0DD5_EED0_2BAD_C0DE, 60.0)),
    ];
    let run = RuleRun::new(rule, vike_marketdata::Symbol::new(SYMBOL))
        .trade_size(vike_model::order_units(1.0))
        .trades(&[OTHER]);
    let probe = IdIsName { run, checked: 0, held: 0 };
    let mut engine = StrategyEngine::new(symbols, probe, params);
    let r = engine.run();
    let probe = &engine.strategy;
    assert_eq!(probe.checked, 2 * 6_000, "every bar of both symbols was checked");
    let (held, trades) = (probe.held, r.trades.len());
    assert!(held > 100 && trades > 1, "{held} bars held, {trades} trades: a read compared nothing");
}

const HALF: i64 = HOUR / 2;
/// 2024-01-07, a Sunday in New York's winter, 00:00 UTC: the FX week opens at 22:00 UTC.
const WINTER_SUNDAY: i64 = 19_729 * DAY;
/// 2024-07-07, a Sunday in New York's summer, 00:00 UTC: the FX week opens at 21:00 UTC.
const SUMMER_SUNDAY: i64 = 19_911 * DAY;

/// What each frame handed out, `(chart bar, frame, its stamp)`: `'d'` a day built from 30-minute bars, `'w'` a week
/// built from the daily input, `'4'` a 4-hour bar read ahead.
type Handed = Vec<(i64, char, i64)>;

/// A strategy file's three frame sources, each cut by the market its input names (`TacticsInput::market_day`).
struct MarketFrames {
    days: HigherTimeframeSourceIntraday,
    weeks: HigherTimeframeSourceCalendar,
    fours: HigherTimeframeSourceAhead,
    handed: Handed,
}

impl Rule for MarketFrames {
    fn defaults(&self) -> RuleDefaults {
        RuleDefaults::PLAIN
    }

    fn inputs(&self) -> Vec<String> {
        vec![vike_tactics::higher::HALF_HOUR.to_string(), DAILY.to_string()]
    }

    fn on_bar(&mut self, strategy: &mut Tactics<'_>, bar: &Bar) {
        let half_hours = strategy.input(vike_tactics::higher::HALF_HOUR);
        let days = self.days.next(bar, half_hours);
        let weeks = self.weeks.next(bar, strategy.input(DAILY));
        let fours = self.fours.next(bar, strategy);
        for (frame, bars) in [('d', days), ('w', weeks), ('4', fours)] {
            self.handed.extend(bars.iter().map(|b| (bar.timestamp, frame, b.timestamp)));
        }
    }
}

/// The FX week's 30-minute bars from `open` (its Sunday evening) to Friday's close, then `then` bars of the next week,
/// and the daily input of the market's days (each opened at the day's start, the evening before its date).
fn fx_weeks(open: i64, then: i64) -> (Vec<Bar>, Vec<Bar>) {
    let week = (0..240).map(|k| open + k * HALF);
    let next = (0..then).map(|k| open + 7 * DAY + k * HALF);
    let half_hours: Vec<Bar> = week.chain(next).map(|ts| bar(ts, 1.0)).collect();
    let days = (0..5).chain(7..9).map(|d| bar(open + d * DAY, 1.0)).collect();
    (half_hours, days)
}

/// [`MarketFrames`] on the simulator over [`fx_weeks`], the symbol's market day `market` as the harness states it
/// (`StrategyEngineConfig::market_days`; `None`: none stated, the UTC day).
fn run_market_frames(open: i64, market: Option<vike_model::MarketDayKind>) -> Handed {
    let (half_hours, days) = fx_weeks(open, 52);
    let rule = MarketFrames {
        days: HigherTimeframeSourceIntraday::new(1_440),
        weeks: HigherTimeframeSourceCalendar::new(HigherTimeframePeriod::Week),
        fours: HigherTimeframeSourceAhead::new(HigherTimeframePeriod::Minutes(240)),
        handed: Vec::new(),
    };
    let half_hour = vike_tactics::higher::HALF_HOUR.to_string();
    let series = vec![
        InputSeries {
            name: half_hour,
            interval_ms: HALF,
            bars: half_hours.clone(),
            perp_metrics: Vec::new(),
            of_symbol: None,
        },
        InputSeries {
            name: DAILY.to_string(),
            interval_ms: DAY,
            bars: days,
            perp_metrics: Vec::new(),
            of_symbol: None,
        },
    ];
    let params = StrategyEngineConfig {
        inputs: Inputs { bar_ms: HALF, series },
        input_whole: true,
        market_days: market.map(|m| vec![(SYMBOL.to_string(), m)]).unwrap_or_default(),
        ..StrategyEngineConfig::default()
    };
    let run = Driven(
        RuleRun::new(rule, vike_marketdata::Symbol::new(SYMBOL))
            .trade_size(vike_model::order_units(1.0)),
    );
    let mut engine = StrategyEngine::new(vec![(SYMBOL.to_string(), half_hours)], run, params);
    engine.run();
    engine.strategy.0.rule().handed.clone()
}

/// The stamps `handed` holds of `frame`.
fn stamps(handed: &Handed, frame: char) -> Vec<i64> {
    handed.iter().filter(|h| h.1 == frame).map(|h| h.2).collect()
}

/// **A strategy file's frames are cut by its symbol's market day** (decision 0329), as the harness's are: on an FX
/// pair the day built from 30-minute bars opens at 17:00 New York (22:00 UTC in winter, 21:00 in summer), the `4h`
/// read ahead is OANDA's `H4` grid from the day's start, and the week built from the market's days is stamped at its
/// Sunday-evening start and handed out at Friday's close. The same file on a market of the UTC day (none stated, a
/// coin's) cuts at 00:00 UTC and hands the week out with the next week's first day.
#[test]
fn a_strategy_files_frames_are_cut_by_its_symbols_market_day() {
    let fx = vike_model::MarketDayKind::FxWeek;
    let open = WINTER_SUNDAY + 22 * HOUR;
    let winter = run_market_frames(open, Some(fx));
    let days = stamps(&winter, 'd');
    let want: Vec<i64> = (0..5).chain(7..8).map(|d| open + d * DAY).collect();
    assert_eq!(days, want, "each FX day from 22:00 UTC, Friday's handed out at its close");
    let friday_close = open + 5 * DAY;
    let week: Vec<_> = winter.iter().filter(|h| h.1 == 'w').copied().collect();
    assert_eq!(week, [(friday_close - HALF, 'w', open)], "the FX week, on Friday's last bar");
    let fours = stamps(&winter, '4');
    assert!(
        fours.len() > 30 && fours.iter().all(|ts| ts.rem_euclid(4 * HOUR) == 2 * HOUR),
        "{fours:?}"
    );

    let summer = run_market_frames(SUMMER_SUNDAY + 21 * HOUR, Some(fx));
    let days = stamps(&summer, 'd');
    assert!(days.len() == 6 && days.iter().all(|ts| ts.rem_euclid(DAY) == 21 * HOUR), "{days:?}");
    assert!(stamps(&summer, '4').iter().all(|ts| ts.rem_euclid(4 * HOUR) == HOUR));

    let utc = run_market_frames(open, None);
    let days = stamps(&utc, 'd');
    assert!(days.len() > 5 && days.iter().all(|ts| ts.rem_euclid(DAY) == 0), "{days:?}");
    let week: Vec<_> = utc.iter().filter(|h| h.1 == 'w').copied().collect();
    let monday = WINTER_SUNDAY + DAY;
    let next_monday_close = open + 8 * DAY;
    assert_eq!(
        week,
        [(next_monday_close - HALF, 'w', monday)],
        "the UTC week, with the next week's first day"
    );
    assert!(stamps(&utc, '4').iter().all(|ts| ts.rem_euclid(4 * HOUR) == 0));
    assert_eq!(
        utc,
        run_market_frames(open, Some(vike_model::MarketDayKind::Utc)),
        "the UTC day stated is none"
    );
}

/// What a run's hooks hear (`Strategy::hears`): its bars, its fills and its orders' ENDS, which its book reads, and
/// with them a modify our gate refused (`vike_model::OrderEventKind::is_heard_with_ends`: one refused as naming no
/// order ends a restored order, `crates/vike-tactics/src/saved.rs`); no tick, mark, reference quote, flow or order
/// update (it implements none of those hooks), so an engine leaves a `rule` file out of its markets' tick tables and
/// builds it no `Accepted`.
#[test]
fn a_rule_run_hears_its_fills_its_orders_ends_and_a_refused_modify_and_no_tick_or_update() {
    use vike_model::StrategyHears as H;
    fn none(_: &mut Tactics<'_>, _: i64) {}
    let run = RuleRun::new(Steps(none), vike_marketdata::Symbol::new(SYMBOL))
        .trade_size(vike_model::order_units(1.0));
    let hears = Strategy::<OrderBrokerSimulator>::hears(&run);
    let unheard =
        [H::QUOTES, H::TRADES, H::BOOKS, H::MARKS, H::REFERENCE_QUOTES, H::FLOW, H::ORDER_UPDATES];
    for kind in unheard {
        assert!(!hears.any(kind), "{kind:?}");
    }
    assert!(hears.any(H::FILLS) && hears.any(H::ORDER_ENDS), "{hears:?}");
    let gone = vike_model::RefusalOrderDenial::NoSuchOrder;
    let refused = vike_model::OrderEventKind::ModifyDenied {
        error: vike_errors::NestedError::new(gone.error_code()),
        denial: gone,
    };
    assert!(refused.is_heard_with_ends(), "a refused modify comes with the ends it hears");
    assert!(Strategy::<OrderBrokerSimulator>::hears_order_events(&run), "its ends need the events");
}
