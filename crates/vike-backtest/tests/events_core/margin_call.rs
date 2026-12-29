//! **The margin call on the core** (`risk.maint_margin`, with `risk.liquidation_buffer`): a run on the core hands the
//! profile's rate and buffer to the core's own watchdog (`vike_core::CoreConfig::margin_call`), the live watchdog's
//! rule, judged at each moment's account checks after every closing price; its cut is a reduce-only market close of
//! the excess alone, which the slot's paper book fills at the next bar's open. The simulator asks the same rule
//! (`vike_risk::margin_call::check_margin_call`) at each bar's adverse extreme and cuts there, at that price: a declared
//! difference (the core follows its live law), whose first difference `both` names is pinned below. A run whose margin
//! is never short agrees on both.

use super::*;

/// Buys its params' `qty` at market on its first bar, and keeps the fills it hears in [`Heard`] under its params'
/// `tag`.
struct BuyOnce {
    heard: Arc<Mutex<Heard>>,
    qty: f64,
    placed: bool,
}

impl BuyOnce {
    fn of(engine: &str, params: &Params) -> Result<Self, String> {
        let tag = params.get("tag").and_then(|v| v.as_str()).ok_or("the buy reads a tag")?;
        let qty = params.get("qty").and_then(|v| v.as_f64()).ok_or("the buy reads a qty")?;
        Ok(BuyOnce { heard: heard(engine, tag, "BTCUSDT"), qty, placed: false })
    }
}

impl<B: OrderBroker> Strategy<B> for BuyOnce {
    fn on_bar(&mut self, broker: &mut B, _bar: &Bar) {
        if !std::mem::replace(&mut self.placed, true) {
            broker.place(SymbolId::OWN, "", 1, self.qty, OrderPlacement::Market, false);
        }
    }
    fn on_fill(&mut self, _broker: &mut B, fill: &Fill) {
        self.heard.lock().unwrap_or_else(PoisonError::into_inner).fills.push(fill.clone());
    }
}

fn sim_buy(
    _file: &str,
    params: &Params,
) -> Result<Box<dyn Strategy<OrderBrokerSimulator> + Send>, String> {
    Ok(Box::new(BuyOnce::of("sim", params)?))
}

fn core_buy(
    _file: &str,
    params: &Params,
) -> Result<Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>, String> {
    Ok(Box::new(BuyOnce::of("core", params)?))
}

/// Five hours of BTCUSDT: flat at 100, the third closing at 94 (low 93), the fourth opening at 95.
fn falling_store() -> Arc<dyn HistoryStore + Send + Sync> {
    let bar =
        |k: i64, open, high, low, close| Bar::ohlcv(START + k * HOUR, open, high, low, close, 1.0);
    let bars = [
        bar(0, 100.0, 100.0, 100.0, 100.0),
        bar(1, 100.0, 100.0, 100.0, 100.0),
        bar(2, 100.0, 100.0, 93.0, 94.0),
        bar(3, 95.0, 96.0, 94.0, 95.0),
        bar(4, 95.0, 95.0, 95.0, 95.0),
    ];
    let store = HistoryStoreMemory::new();
    store.append_bars(VENUE, "BTCUSDT", HOURLY, &bars, None).expect("the double stores bars");
    Arc::new(store)
}

/// The run of [`BuyOnce`] of `qty` on `word` over [`falling_store`], on the probes' capital, `[risk]` stating `risk`.
fn margin_run(word: EventsEngine, tag: &str, qty: f64, risk: &str) -> TradingRecord {
    let strategy = format!(
        "[strategy]\nfile = \"trend/backtest_single_ema_cross.rs\"\n[strategy.params]\ntag = \"{tag}\"\nqty = {qty:?}\n"
    );
    let text = probe_text_of(word, &["BTCUSDT"], 5, &strategy, &format!("[risk]\n{risk}\n"));
    let profile = ProfileBacktest::from_toml_str(&text)
        .unwrap_or_else(|e| panic!("{e}\n{text}"))
        .with_stand_in(sim_buy)
        .with_stand_in_core(core_buy);
    run_backtest(&profile, falling_store()).unwrap_or_else(|e| panic!("{word}: {e}"))
}

/// What the mount tagged `tag` heard on `engine`: each fill's `(timestamp, side, size, price)`.
fn heard_fills(engine: &str, tag: &str) -> Vec<(i64, i32, f64, f64)> {
    let heard = heard(engine, tag, "BTCUSDT");
    let heard = heard.lock().unwrap_or_else(PoisonError::into_inner);
    heard.fills.iter().map(|f| (f.timestamp, f.side, f.size, f.price)).collect()
}

/// Ten thousand units bought at 100 on 100 000: ten times the capital, a maintenance of 50 000 at 5 %.
const QTY: f64 = 10_000.0;

/// **The core cuts a long past its maintenance by the excess at the next bar's open**: long 10 000 from the second
/// bar's open at 100, the third bar closes at 94, so the equity is 100 000 − 60 000 = 40 000 against a maintenance of
/// 10 000 · 94 · 5 % = 47 000, over 40 000 · 1.1. The excess, 7 000, is 7 000 / (94 · 5 %) units, sold reduce-only at
/// market and filled at the fourth bar's open, 95; the account is healthy after it. The cut is no order of the mount's,
/// so the mount hears its entry alone; the record books the cut as a closed trade of the long.
#[test]
fn the_core_cuts_a_long_past_its_maintenance_by_the_excess_at_the_next_open() {
    let record = margin_run(EventsEngine::Core, "mc-core", QTY, "maint_margin = 0.05");
    assert_eq!(heard_fills("core", "mc-core"), [(START + HOUR, 1, QTY, 100.0)], "the entry heard");
    let block = record.closed_trades.as_ref().expect("the block is on by default");
    let [cut] = block.trades.as_slice() else { panic!("one closed trade, the cut: {block:?}") };
    let excess = 7_000.0 / (94.0 * 0.05);
    assert_eq!((cut.exit_timestamp, cut.exit_price), (START + 3 * HOUR, 95.0), "{cut:?}");
    assert!((cut.qty.abs() - excess).abs() < 1e-6, "the excess alone: {cut:?} against {excess}");
    let [open] = block.open_trades.as_slice() else { panic!("the rest stays open: {block:?}") };
    assert!((open.qty - (QTY - excess)).abs() < 1e-6, "{open:?}");
}

/// **A wider buffer is the rule's on the core**: under `liquidation_buffer = 0.5` the same 47 000 is not over
/// 40 000 · 1.5, so nothing is cut; and with no `maint_margin` the core asks the rule nothing.
#[test]
fn the_core_cuts_nothing_within_the_buffer_or_with_no_maint_margin() {
    for (tag, risk) in [
        ("mc-wide", "maint_margin = 0.05\nliquidation_buffer = 0.5"),
        ("mc-none", "maint_margin = 0.0"),
    ] {
        let record = margin_run(EventsEngine::Core, tag, QTY, risk);
        let block = record.closed_trades.as_ref().expect("the block is on by default");
        assert!(block.trades.is_empty(), "{tag}: nothing cut: {block:?}");
    }
}

/// **A run whose margin is never short agrees on both**: a hundred units on 100 000 hold a maintenance of 470 at the
/// low, never near the equity, so neither engine cuts and `both` finds every figure it compares equal.
#[test]
fn a_maint_margin_never_short_agrees_on_both() {
    let both = margin_run(EventsEngine::Both, "mc-calm", 100.0, "maint_margin = 0.05");
    let line = both.data_warnings.last().map(|w| w.words.clone()).unwrap_or_default();
    let agree = "run.events = \"both\": the simulator and the core agree on everything compared";
    assert!(line.starts_with(agree), "{line}");
}

/// **Declared: the simulator cuts at the bar's adverse extreme, the core at the next open** (the core follows its live
/// watchdog). On the long of [`the_core_cuts_a_long_past_its_maintenance_by_the_excess_at_the_next_open`] the
/// simulator judges the third bar at its low, 93: an equity of 30 000 against 46 500, so it sells
/// 16 500 / (93 · 5 %) units at 93 inside that bar, where the core sells the excess at its close at the fourth bar's
/// open. `both` names that second fill first: its time, the third bar's on the simulator and the fourth's on the core.
#[test]
fn maint_margin_on_both_names_the_cut_first_at_its_time() {
    let both = margin_run(EventsEngine::Both, "mc-both", QTY, "maint_margin = 0.05");
    let sim = margin_run(EventsEngine::Simulator, "mc-both-sim", QTY, "maint_margin = 0.05");
    let core = margin_run(EventsEngine::Core, "mc-both-core", QTY, "maint_margin = 0.05");
    let line = both.data_warnings.last().map(|w| w.words.clone()).unwrap_or_default();
    assert!(line.contains("fill_timestamp"), "the cut's time first: {line}");
    let rows = |r: &TradingRecord| r.closed_trades.as_ref().map_or(0, |b| b.trades.len());
    let differing = sim
        .equity_curve
        .iter()
        .zip(&core.equity_curve)
        .filter(|(a, b)| a.to_bits() != b.to_bits())
        .count();
    let counts = NoteBacktestEventsCounts::Counted {
        fills_simulator: 2,
        fills_core: 2,
        closed_simulator: rows(&sim),
        closed_core: rows(&core),
        points_simulator: sim.equity_curve.len(),
        points_core: core.equity_curve.len(),
        curve_points_differing: differing,
    };
    let note = NoteBacktestEvents::EnginesDiffer {
        what: EventsCompared::FillTimestamp,
        at: 1,
        place: NoteBacktestEventsPlace::Entry {
            symbol: "BTCUSDT".to_string(),
            timestamp: START + 2 * HOUR,
        },
        simulator: NoteBacktestEventsValue::Number { value: (START + 2 * HOUR) as f64 },
        core: NoteBacktestEventsValue::Number { value: (START + 3 * HOUR) as f64 },
        counts,
        uncompared: NoteBacktestEventsUncompared::Kinds,
    };
    assert_eq!(format!("{both:?}"), with_line(&core, &note), "the core's record, one line more");
}
