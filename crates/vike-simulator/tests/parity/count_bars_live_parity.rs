//! **A strategy on TRADE-COUNT bars (`"60t"`, decision 0315) in the backtest and on a paper mount of the live core**:
//! the simulator's count run (`StrategyEngine::run_counted`, the closes beside the bars, `BarSeriesShared::counted`)
//! and the history stepper's count door (`vike_core::history::CoreStepper::count_series` and `count_moment`, the live
//! core's fold over a `vike_paper::ExecutionClientPaper`) over the SAME bars give the same fills (stamp, side, size,
//! price, fee, maker, mode), the same `now()` (each bar's own close in `on_bar`, a fill's stamp in `on_fill`), the same
//! equity at every decision and at the end, and the same closed trades at every hook, bar indices included, bit for bit.
//! Both fill modes: at the next bar's open and `fill = "close"` (each bar's own close).
//!
//! The tape has a BURST: 120 trades in one millisecond make two bars that open and close at that millisecond (bars 10
//! and 11), each its own step on both engines, neither replacing the other. A fill there books in the bar of the step
//! it happens in, never a later one that opens in the same millisecond (the owner's Т1 and Т2, 2026-12-02): a fill at
//! bar 10's open in bar 10 though bar 11 opens then too, a `fill = "close"` fill at bar 10's close in bar 10 though bar
//! 11's first trade shares it. And a rebalance on count bars is refused by name on both (the owner's Т3).

use std::sync::{Arc, Mutex};

use vike_core::history::CoreStepper;
use vike_core::{CoreConfig, Mount};
use vike_execution::rebalance::RebalanceBroken;
use vike_execution::{Account, BalanceMode, Engine};
use vike_marketdata::{Bar, BarSeriesShared, Symbol, TickTrade, TradeCountFold};
use vike_model::InBarRules;
use vike_model::SymbolId;
use vike_model::{
    AccountTier, Fill, FillMode, OrderBroker, OrderEvent, OrderEventKind, OrderPlacement,
    RebalanceOptions, RefusalOrderDenial, RiskLimits, Strategy, TradeClosedRow, Venue,
};
use vike_paper::ExecutionClientPaper;
use vike_risk::RiskGate;
use vike_simulator::{StrategyEngine, StrategyEngineConfig};

const VENUE: Venue = Venue::Sim;
const SYMBOL: &str = "BTCUSDT";
const INTERVAL: &str = "60t";
const CASH: f64 = 100_000.0;
const SLIPPAGE: f64 = 0.0002;
const MAKER: f64 = 0.0002;
const TAKER: f64 = 0.0007;
/// 2020-01-01T00:00Z, the first trade's time.
const START: i64 = 1_577_836_800_000;
/// 25 bars of 60 trades.
const TRADES: usize = 1_500;
/// The trades of bars 10 and 11, all in their first trade's millisecond.
const BURST: std::ops::Range<usize> = 600..720;

/// At the decision on bar `.0`, a market order: side `.1`, quantity `.2`. Long 2, add 1, sell 2.5 (the first lot
/// whole and half the second), flip short into the burst, cover half of it, flip back long, sell one. Filled at the
/// next bar's open: the flip decided on bar 9 at bar 10's open, which bar 11 shares (Т1), the cover decided on bar 10
/// at bar 11's open, in bar 10's millisecond.
const NEXT_OPEN: &[(usize, i32, f64)] = &[
    (2, 1, 2.0),
    (5, 1, 1.0),
    (7, -1, 2.5),
    (9, -1, 1.5),
    (10, 1, 0.5),
    (14, 1, 2.0),
    (18, -1, 1.0),
];
/// The same under `fill = "close"`, each order at its own bar's close: the flip at bar 10's close, where bar 11's
/// first trade is (Т2), the cover at bar 11's.
const AT_CLOSE: &[(usize, i32, f64)] = &[
    (2, 1, 2.0),
    (5, 1, 1.0),
    (9, -1, 2.5),
    (10, -1, 1.5),
    (11, 1, 0.5),
    (14, 1, 2.0),
    (18, -1, 1.0),
];

/// What one hook read: the hook, its event's own time (the bar's open, the fill's stamp), `now()`, the equity bits at a
/// decision (`0` at a fill), the closed trades.
type Read = (&'static str, i64, i64, u64, Vec<TradeClosedRow>);
/// A fill's stamp, side, size, price and fee bits, maker flag and mode.
type FillBits = (i64, i32, u64, u64, u64, bool, FillMode);

/// The tape: an LCG price around 30 000, a trade every 7 to 19 ms, the [`BURST`] in one millisecond.
fn tape() -> Vec<TickTrade> {
    let mut state: u64 = 0x2545_f491_4f6c_dd1d;
    let mut noise = move || {
        state =
            state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (state >> 11) as f64 / (1u64 << 53) as f64 - 0.5
    };
    let (mut price, mut timestamp) = (30_000.0, START);
    (0..TRADES)
        .map(|k| {
            price += 25.0 * noise();
            if !(BURST.start < k && k < BURST.end) {
                timestamp += 7 + (k % 13) as i64;
            }
            TickTrade {
                timestamp,
                local_timestamp: 0,
                price,
                size: 0.5 + noise(),
                is_buyer_maker: false,
                symbol: Symbol::default(),
            }
        })
        .collect()
}

/// The `60t` bars of [`tape`] and their closes, the first trade on an edge.
fn count_bars() -> (Vec<Bar>, Vec<i64>) {
    TradeCountFold::from_trades(&tape(), 60, 0)
}

/// PORTABLE: the backtest and the live core mount this very code.
struct Script {
    plan: &'static [(usize, i32, f64)],
    decisions: usize,
    reads: Arc<Mutex<Vec<Read>>>,
    fills: Arc<Mutex<Vec<FillBits>>>,
}

impl Script {
    fn read<B: OrderBroker>(&self, hook: &'static str, at: i64, equity: u64, b: &B) {
        let rows = b.closed_trades().expect("both keep a closed-trade ledger").to_vec();
        self.reads.lock().unwrap().push((hook, at, b.now(), equity, rows));
    }
}

impl<B: OrderBroker> Strategy<B> for Script {
    fn on_bar(&mut self, b: &mut B, bar: &Bar) {
        self.read("bar", bar.timestamp, b.equity().to_bits(), b);
        if let Some(&(_, side, qty)) = self.plan.iter().find(|s| s.0 == self.decisions) {
            b.place(SymbolId::OWN, "", side, qty, OrderPlacement::Market, false);
        }
        self.decisions += 1;
    }
    fn on_fill(&mut self, b: &mut B, fill: &Fill) {
        self.read("fill", fill.timestamp, 0, b);
        let bits = (fill.size.to_bits(), fill.price.to_bits(), fill.commission.to_bits());
        let row = (fill.timestamp, fill.side, bits.0, bits.1, bits.2, fill.is_maker, fill.mode);
        self.fills.lock().unwrap().push(row);
    }
}

/// One run's record: every hook's read, every fill, the final equity's bits.
type Run = (Vec<Read>, Vec<FillBits>, u64);

/// What a run's script records, shared with the run that reads it back.
type Kept<T> = Arc<Mutex<Vec<T>>>;

/// The script of `plan` and what it will record.
fn script(plan: &'static [(usize, i32, f64)]) -> (Script, Kept<Read>, Kept<FillBits>) {
    let (reads, fills) = (Arc::default(), Arc::default());
    let script =
        Script { plan, decisions: 0, reads: Arc::clone(&reads), fills: Arc::clone(&fills) };
    (script, reads, fills)
}

/// The backtest: the simulator's count run, its close fills on or off, on the per-symbol lane or the shared-cash one
/// (`cash_gate`, whose close pass is `fill_step_gated_at_close`).
fn backtest(plan: &'static [(usize, i32, f64)], at_close: bool, cash_gate: bool) -> Run {
    let (bars, closes) = count_bars();
    let (script, reads, fills) = script(plan);
    let config = StrategyEngineConfig {
        cash: CASH,
        slippage: SLIPPAGE,
        maker_commission: Some(MAKER),
        taker_commission: Some(TAKER),
        in_bar: InBarRules { fill_at_close: at_close, ..InBarRules::default() },
        cash_gate,
        ..StrategyEngineConfig::default()
    };
    let series = vec![(SYMBOL.to_string(), BarSeriesShared::counted(bars, closes))];
    let record = StrategyEngine::new_shared(series, script, config).run_counted();
    let reads = reads.lock().unwrap().clone();
    let fills = fills.lock().unwrap().clone();
    (reads, fills, record.final_equity.to_bits())
}

/// The live core over a paper book, a mount on `60t` (`fill = "close"` when `at_close`), the bars filed with their
/// closes and each folded at its close, then a drain-loop boundary and any deadline before the next close.
fn live(plan: &'static [(usize, i32, f64)], at_close: bool) -> Run {
    let (bars, closes) = count_bars();
    let (script, reads, fills) = script(plan);
    let client = ExecutionClientPaper::new(VENUE, SYMBOL, SLIPPAGE, MAKER, TAKER);
    let account = Account::new(1.0, VENUE, None, BalanceMode::Delta);
    let mut engine = Engine::new(account, RiskGate::new(RiskLimits::new()), client, VENUE, SYMBOL);
    engine.set_tier(AccountTier::Paper);
    let mount = Mount {
        order_client_id_code: None,
        account: None,
        symbols: Vec::new(),
        controller_id: Some("counter".to_string()),
        underlying_symbol: None,
        venue: VENUE,
        symbol: SYMBOL.to_string(),
        interval: INTERVAL.to_string(),
        strategy: Box::new(script).into(),
    };
    let closers = if at_close { vec![vike_model::MountId::new("counter")] } else { Vec::new() };
    let config = CoreConfig {
        seed_cash: CASH,
        strategy: Some(mount),
        mount_fills_at_close: closers.into_iter().collect(),
        ..CoreConfig::default()
    };
    let mut stepper = CoreStepper::new(engine, Vec::new(), config, bars[0].timestamp);
    let closes = Arc::new(closes);
    let key =
        vike_model::SeriesKey::from_words(VENUE.word(), SYMBOL, INTERVAL).expect("roster words");
    let id = stepper.count_series(key, Arc::new(bars), Arc::clone(&closes));
    for (k, &close) in closes.iter().enumerate() {
        stepper.at(close);
        stepper.count_moment(&id);
        stepper.boundary();
        let next = closes.get(k + 1).copied().unwrap_or(i64::MAX);
        while let Some(due) = stepper.next_deadline().filter(|&d| d < next) {
            stepper.at(due.max(close));
            stepper.boundary();
        }
    }
    assert_eq!(stepper.fault(), None, "the core faulted");
    let equity = stepper.finish().portfolio.equity;
    let reads = reads.lock().unwrap().clone();
    let fills = fills.lock().unwrap().clone();
    (reads, fills, equity.to_bits())
}

/// Every read, fill and the final equity alike, hook for hook.
fn assert_same(mode: &str, backtest: &Run, live: &Run) {
    for (k, (b, l)) in backtest.0.iter().zip(&live.0).enumerate() {
        assert_eq!(b, l, "{mode}: hook {k}, backtest then live");
    }
    assert_eq!(backtest.0.len(), live.0.len(), "{mode}: as many hooks");
    assert_eq!(backtest.1, live.1, "{mode}: the fills");
    assert_eq!(
        backtest.2,
        live.2,
        "{mode}: the final equity, backtest {} and live {}",
        f64::from_bits(backtest.2),
        f64::from_bits(live.2)
    );
}

/// The tape makes the burst: bars 10 and 11 open and close in one millisecond, every other bar opens after the close
/// before it.
#[test]
fn the_tape_has_two_bars_in_one_millisecond() {
    let (bars, closes) = count_bars();
    assert_eq!(bars.len(), TRADES / 60);
    let t = bars[10].timestamp;
    assert_eq!((bars[11].timestamp, closes[10], closes[11]), (t, t, t));
    for k in (1..bars.len()).filter(|&k| k != 11) {
        assert!(closes[k - 1] < bars[k].timestamp, "bar {k} opens after the close before it");
    }
}

/// The closed trades a run's last hook read.
fn last_rows(run: &Run) -> &[TradeClosedRow] {
    &run.0.last().expect("a read").4
}

/// **Next-open fills**: the same reads, fills and equity on both engines (the backtest's both lanes); `now()` in
/// `on_bar` is each bar's own close. The flip decided on bar 9 fills at bar 10's open and books in bar 10, though bar
/// 11 opens in that millisecond too (Т1): the long it closes exits there, the short it opens enters there; the cover
/// decided on bar 10 fills at bar 11's open, in the same millisecond, and books in bar 11.
#[test]
fn next_open_fills_are_the_same_on_a_count_series() {
    let (bars, closes) = count_bars();
    let reference = backtest(NEXT_OPEN, false, false);
    let decided: Vec<(i64, i64)> =
        reference.0.iter().filter(|r| r.0 == "bar").map(|r| (r.1, r.2)).collect();
    let expected: Vec<(i64, i64)> =
        bars.iter().zip(&closes).map(|(b, &c)| (b.timestamp, c)).collect();
    assert_eq!(decided, expected, "now() in on_bar is each bar's own close");
    assert_eq!(reference.1.len(), NEXT_OPEN.len(), "every order fills");
    assert!(reference.1.iter().all(|f| f.6 == FillMode::NextOpen));
    assert!(
        reference.1.iter().any(|f| f.0 == bars[11].timestamp),
        "a fill at the burst's second open"
    );
    let rows = last_rows(&reference);
    assert!(rows.len() >= 4, "the run closes trades: {rows:?}");
    let t = bars[10].timestamp;
    assert!(
        rows.iter().any(|r| r.exit_timestamp == t && r.exit_bar == 10),
        "the long the flip closes exits in bar 10: {rows:?}"
    );
    assert!(
        rows.iter().any(|r| (r.entry_bar, r.exit_bar) == (10, 11)),
        "the short the flip opens enters in bar 10, its cover exits in bar 11: {rows:?}"
    );
    let live = live(NEXT_OPEN, false);
    assert_same("next open", &reference, &live);
    assert_same("next open, shared cash", &backtest(NEXT_OPEN, false, true), &live);
}

/// **`fill = "close"`**: every order fills at its own bar's close, stamped there, and its `on_fill` hears that close,
/// on both engines alike (the backtest's both lanes: the close pass of each walks at the next step's head). The flip
/// at bar 10's close books in bar 10, though bar 11's first trade shares that millisecond (Т2): the long it closes
/// exits there, the short it opens enters there; the cover at bar 11's close books in bar 11.
#[test]
fn close_fills_are_the_same_on_a_count_series() {
    let (_, closes) = count_bars();
    let reference = backtest(AT_CLOSE, true, false);
    let stamps: Vec<i64> = reference.1.iter().map(|f| f.0).collect();
    let expected: Vec<i64> = AT_CLOSE.iter().map(|o| closes[o.0]).collect();
    assert_eq!(stamps, expected, "each at its bar's own close");
    assert!(reference.1.iter().all(|f| f.6 == FillMode::Close));
    let heard: Vec<i64> = reference.0.iter().filter(|r| r.0 == "fill").map(|r| r.2).collect();
    assert_eq!(heard, expected, "a close fill's hook hears its own close");
    let rows = last_rows(&reference);
    assert!(
        rows.iter().any(|r| r.exit_timestamp == closes[10] && r.exit_bar == 10),
        "the long the flip closes exits in bar 10: {rows:?}"
    );
    assert!(
        rows.iter().any(|r| (r.entry_bar, r.exit_bar) == (10, 11)),
        "the short the flip opens enters in bar 10, its cover exits in bar 11: {rows:?}"
    );
    let live = live(AT_CLOSE, true);
    assert_same("fill = close", &reference, &live);
    assert_same("fill = close, shared cash", &backtest(AT_CLOSE, true, true), &live);
}

/// Rebalances its own symbol to half its equity at the decision on bar 2, and records each order event it hears.
struct Rebalancer {
    decisions: usize,
    events: Kept<String>,
}

impl<B: OrderBroker> Strategy<B> for Rebalancer {
    fn on_bar(&mut self, b: &mut B, _bar: &Bar) {
        if self.decisions == 2 {
            let own = b.symbol(SYMBOL).expect("the run's own symbol");
            b.rebalance("half", &[(own, 0.5)], RebalanceOptions::default());
        }
        self.decisions += 1;
    }
    fn on_order_event(&mut self, _b: &mut B, event: &OrderEvent) {
        self.events.lock().unwrap().push(format!("{:?}", event.kind));
    }
    fn on_fill(&mut self, _b: &mut B, fill: &Fill) {
        self.events.lock().unwrap().push(format!("fill at {}", fill.timestamp));
    }
}

/// **A rebalance on trade-count bars is refused by name** (the owner's Т3, 2026-12-02), as a portfolio on them is:
/// one `Denied` under the rebalance's id in `RefusalOrderDenial::BrokenRebalance` with `RebalanceBroken::CountBars`'s
/// error, nothing sent, alike in the backtest and on the live core.
#[test]
fn a_rebalance_on_count_bars_is_refused_by_name() {
    let denial = RefusalOrderDenial::BrokenRebalance;
    let error = RebalanceBroken::CountBars.checked_error().unwrap_or_else(|| denial.error_code());
    let refused = OrderEventKind::Denied { error: vike_errors::NestedError::new(error), denial };
    let rebalancer =
        |events: &Kept<String>| Rebalancer { decisions: 0, events: Arc::clone(events) };
    let (bars, closes) = count_bars();
    let backtest_events = Kept::default();
    let series = vec![(SYMBOL.to_string(), BarSeriesShared::counted(bars.clone(), closes.clone()))];
    let config = StrategyEngineConfig { cash: CASH, ..StrategyEngineConfig::default() };
    StrategyEngine::new_shared(series, rebalancer(&backtest_events), config).run_counted();
    let backtest_events = backtest_events.lock().unwrap().clone();
    assert_eq!(backtest_events, [format!("{refused:?}")], "one refusal by name, nothing sent");

    let live_events = Kept::default();
    let client = ExecutionClientPaper::new(VENUE, SYMBOL, 0.0, 0.0, 0.0);
    let account = Account::new(1.0, VENUE, None, BalanceMode::Delta);
    let mut engine = Engine::new(account, RiskGate::new(RiskLimits::new()), client, VENUE, SYMBOL);
    engine.set_tier(AccountTier::Paper);
    let mount = Mount {
        order_client_id_code: None,
        account: None,
        symbols: Vec::new(),
        controller_id: None,
        underlying_symbol: None,
        venue: VENUE,
        symbol: SYMBOL.to_string(),
        interval: INTERVAL.to_string(),
        strategy: Box::new(rebalancer(&live_events)).into(),
    };
    let config = CoreConfig { seed_cash: CASH, strategy: Some(mount), ..CoreConfig::default() };
    let mut stepper = CoreStepper::new(engine, Vec::new(), config, bars[0].timestamp);
    let key =
        vike_model::SeriesKey::from_words(VENUE.word(), SYMBOL, INTERVAL).expect("roster words");
    let closes = Arc::new(closes);
    let id = stepper.count_series(key, Arc::new(bars), Arc::clone(&closes));
    for &close in closes.iter() {
        stepper.at(close);
        stepper.count_moment(&id);
        stepper.boundary();
    }
    assert_eq!(stepper.fault(), None, "the core faulted");
    drop(stepper.finish());
    assert_eq!(*live_events.lock().unwrap(), backtest_events, "the live core refuses it alike");
}
