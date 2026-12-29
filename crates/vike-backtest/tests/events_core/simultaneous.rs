//! **`run.decide = "simultaneous"` on the core**: the run hands the core its symbols by name
//! (`vike_core::history::CoreStepper::cross_section`), so a moment's fills, bars and strategy steps walk them in that
//! order and no permutation of `data.symbols` moves a bit. The core admits an open at its submit, as live, with no
//! shared-cash allocator at the fill: where a step's opens outrun the free cash, `both` names the simulator's
//! allocator (a declared difference: the core is right). Every run is ONE `[strategy]` over three symbols, a
//! [`Cycle`] trading each by its id in the run's universe.

use super::*;

/// Per symbol of its bars, counted from 1: one unit bought on the symbol's bar `k % 10 == 2` and sold on its
/// `k % 10 == 6`, each by the symbol's id in the run's universe; what it hears kept in [`Heard`] under
/// `{engine}/{tag}/{symbol}`.
struct Cycle {
    engine: &'static str,
    tag: String,
    seen: Vec<(Symbol, usize)>,
}

impl Cycle {
    fn of(engine: &'static str, params: &Params) -> Result<Self, String> {
        let tag = params.get("tag").and_then(|v| v.as_str()).ok_or("the cycle reads a tag")?;
        Ok(Cycle { engine, tag: tag.to_string(), seen: Vec::new() })
    }
}

impl<B: OrderBroker> Strategy<B> for Cycle {
    fn on_bar(&mut self, broker: &mut B, bar: &Bar) {
        let symbol = bar.symbol.expect("a bar of the run names its symbol");
        let k = match self.seen.iter_mut().find(|(s, _)| *s == symbol) {
            Some((_, k)) => {
                *k += 1;
                *k
            }
            None => {
                self.seen.push((symbol, 1));
                1
            }
        };
        let side = match k % 10 {
            2 => 1,
            6 => -1,
            _ => return,
        };
        let id = broker.symbol_id(symbol).expect("a symbol of the run");
        broker.place(id, "", side, 1.0, OrderPlacement::Market, false);
    }
    fn on_fill(&mut self, broker: &mut B, fill: &Fill) {
        let heard = heard(self.engine, &self.tag, fill.symbol.as_str());
        let mut heard = heard.lock().unwrap_or_else(PoisonError::into_inner);
        heard.fills.push(fill.clone());
        if let Some(rows) = broker.closed_trades() {
            heard.trades = rows.iter().filter(|r| r.symbol == fill.symbol).cloned().collect();
        }
    }
}

fn sim_cycle(
    _file: &str,
    params: &Params,
) -> Result<Box<dyn Strategy<OrderBrokerSimulator> + Send>, String> {
    Ok(Box::new(Cycle::of("sim", params)?))
}

fn core_cycle(
    _file: &str,
    params: &Params,
) -> Result<Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>, String> {
    Ok(Box::new(Cycle::of("core", params)?))
}

/// The three symbols as a store files them: each its own seed whatever order a profile lists them in.
const NAMED: [&str; 3] = ["ETHUSDT", "BTCUSDT", "SOLUSDT"];

/// One [`Cycle`] `[strategy]` over `symbols` on `word`, `n` hourly bars, `run` the `[run]` lines after `events`.
fn cycle_text(word: EventsEngine, symbols: &[&str], n: usize, tag: &str, run: &str) -> String {
    let strategy = format!(
        "[strategy]\nfile = \"trend/backtest_single_ema_cross.rs\"\n[strategy.params]\ntag = \"{tag}\"\n"
    );
    let text = probe_text_of(word, symbols, n, &strategy, "");
    let events = format!("events = \"{}\"\n", word.word());
    text.replacen(&events, &format!("{events}{run}"), 1)
}

/// The run of [`cycle_text`] over `store`.
fn cycle_run(
    text: &str,
    store: Arc<dyn HistoryStore + Send + Sync>,
) -> Result<TradingRecord, HarnessError> {
    let profile = ProfileBacktest::from_toml_str(text)
        .unwrap_or_else(|e| panic!("{e}\n{text}"))
        .with_stand_in(sim_cycle)
        .with_stand_in_core(core_cycle);
    run_backtest(&profile, store)
}

const SIMULTANEOUS: &str = "decide = \"simultaneous\"\n";

/// **One strategy over three symbols fills and closes on the core as on the simulator** (the form `simultaneous`
/// needs, sequential): what it heard of each symbol on the core is the simulator's, fill for fill and row for row.
#[test]
fn a_multi_symbol_strategy_on_the_core_fills_as_the_simulator() {
    let tag = "multi-sequential";
    for word in [EventsEngine::Simulator, EventsEngine::Core] {
        let text = cycle_text(word, &NAMED, 2_000, tag, "");
        cycle_run(&text, hourly_store(&NAMED, 2_000)).expect("the run");
    }
    assert_heard_alike(tag, &NAMED);
}

/// **With the cash for every open, `simultaneous` agrees on both engines**: `both` finds every figure it compares
/// equal, each symbol heard alike.
#[test]
fn simultaneous_on_both_agrees_when_cash_suffices() {
    let run = |word, tag: &str| {
        let text = cycle_text(word, &NAMED, 2_000, tag, SIMULTANEOUS);
        cycle_run(&text, hourly_store(&NAMED, 2_000))
    };
    assert_both_runs_agree("simultaneous-both", &NAMED, false, "cycle", run);
}

/// **Under `simultaneous` no permutation of `data.symbols` moves a bit on the core**: the run over SOLUSDT, ETHUSDT,
/// BTCUSDT fills, closes and books its equity curve as the run over ETHUSDT, BTCUSDT, SOLUSDT, bit for bit.
#[test]
fn permuting_data_symbols_moves_no_bit_on_the_core() {
    let run = |symbols: &[&str], tag: &str| {
        let text = cycle_text(EventsEngine::Core, symbols, 2_000, tag, SIMULTANEOUS);
        cycle_run(&text, hourly_store(&NAMED, 2_000)).expect("the core runs")
    };
    let listed = run(&NAMED, "permute-listed");
    let permuted = run(&["SOLUSDT", "ETHUSDT", "BTCUSDT"], "permute-permuted");
    for symbol in NAMED {
        let (a, b) =
            (heard("core", "permute-listed", symbol), heard("core", "permute-permuted", symbol));
        let (a, b) = (
            a.lock().unwrap_or_else(PoisonError::into_inner),
            b.lock().unwrap_or_else(PoisonError::into_inner),
        );
        assert!(a.fills.len() >= 11, "{symbol}: the run traded ({} fills)", a.fills.len());
        assert_eq!(fill_bits(&b.fills), fill_bits(&a.fills), "{symbol}: the fills");
        assert_eq!(row_bits(&b.trades), row_bits(&a.trades), "{symbol}: the closed rows");
    }
    let bits = |r: &TradingRecord| r.equity_curve.iter().map(|e| e.to_bits()).collect::<Vec<_>>();
    assert_eq!(bits(&permuted), bits(&listed), "the equity curve");
}

/// Four hourly bars of each of [`NAMED`], flat at 100.
fn flat_store() -> Arc<dyn HistoryStore + Send + Sync> {
    let store = HistoryStoreMemory::new();
    for symbol in NAMED {
        let bars: Vec<Bar> =
            (0..4).map(|k| flat_bar_unit_volume(START + k * HOUR, 100.0)).collect();
        store.append_bars(VENUE, symbol, HOURLY, &bars, None).expect("the double stores bars");
    }
    Arc::new(store)
}

/// **Where a step's opens outrun the free cash, `both` names the simulator's allocator**: 150 of capital, three buys
/// of one unit at 100. The simulator's allocator admits the first by name (BTCUSDT) and drops the others; the core
/// admits each at its submit, as live, and fills all three (a declared difference: the core is right).
#[test]
fn simultaneous_on_both_names_the_cash_allocator() {
    let text = |word, tag: &str| {
        let text = cycle_text(word, &NAMED, 4, tag, SIMULTANEOUS);
        text.replace("initial_capital = 300000.0", "initial_capital = 150.0")
    };
    let both = cycle_run(&text(EventsEngine::Both, "cash-both"), flat_store()).expect("both run");
    let filled = |engine: &str, symbol: &str| {
        let heard = heard(engine, "cash-both", symbol);
        heard.lock().unwrap_or_else(PoisonError::into_inner).fills.len()
    };
    assert_eq!(NAMED.map(|s| filled("core", s)), [1, 1, 1], "the core fills every buy");
    assert_eq!(
        NAMED.map(|s| filled("sim", s)),
        [0, 1, 0],
        "the simulator's allocator, BTCUSDT's alone"
    );
    let line = both.data_warnings.last().map(|w| w.words.clone()).unwrap_or_default();
    let differ = "run.events = \"both\": the simulator and the core differ";
    assert!(line.starts_with(differ), "{line}");
}
