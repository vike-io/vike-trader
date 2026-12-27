//! **A tick backtest reads CLOSED bars, as a live mount does** (the owner's В3 of 2026-12-01): in a quote hook
//! `bars()` holds the bars closed by that quote and `index()` is their count less one (live's
//! `bars.len().saturating_sub(1)`), and the hook opens once that index reaches `warmup()` (live's
//! `ctx.index >= warmup`).
//!
//! One portable script (`impl<B: OrderBroker> Strategy<B>`) with a warm-up of two bars records each quote with `now()`,
//! how many bars `bars()` held, `index()` and the last bar's open. The simulator's tick lane (the bars handed to `StrategyEngine::new`,
//! `StrategyEngineConfig::tick_bar_ms` their length) and the live core (`vike_core::history::CoreStepper`: each bar's
//! close as its moment, then each quote through the live door, a drain-loop boundary after each) must record the
//! same list over one tape.

use std::sync::{Arc, Mutex};

use vike_core::history::CoreStepper;
use vike_core::{CoreConfig, Mount};
use vike_execution::{Account, BalanceMode, Engine, Ingest, QuoteUpdate};
use vike_marketdata::{Bar, Symbol, TickQuote};
use vike_model::SymbolId;
use vike_model::{OrderBroker, RiskLimits, Strategy, Venue};
use vike_paper::ExecutionClientPaper;
use vike_risk::RiskGate;
use vike_simulator::{FillModelKind, StrategyEngine, StrategyEngineConfig, TickEvent};

const VENUE: Venue = Venue::Sim;
const SYMBOL: &str = "BTCUSDT";
const INTERVAL: &str = "5m";
const MINUTE: i64 = 60_000;
const STEP: i64 = 5 * MINUTE;
/// 2019-12-31 23:00 UTC: the first bar's open, an hour before the instants.
const OPEN0: i64 = 1_577_836_800_000 - 60 * MINUTE;
const BARS: usize = 24;
const WARMUP: usize = 2;

/// What one hook read: the hook, `now()`, how many bars `bars()` held, `index()`, the last bar's open.
type Read = (&'static str, i64, usize, usize, Option<i64>);

/// PORTABLE: the backtest and the live core mount this very code.
struct Reads {
    reads: Arc<Mutex<Vec<Read>>>,
}

impl Reads {
    fn note<B: OrderBroker>(&self, hook: &'static str, b: &B) {
        let bars = b.bars(SymbolId::OWN);
        let read = (hook, b.now(), bars.len(), b.index(), bars.last().map(|bar| bar.timestamp));
        self.reads.lock().unwrap().push(read);
    }
}

impl<B: OrderBroker> Strategy<B> for Reads {
    fn warmup(&self) -> usize {
        WARMUP
    }
    fn on_tick_quote(&mut self, b: &mut B, _q: &TickQuote) {
        self.note("quote", b);
    }
}

/// Five-minute bars from [`OPEN0`].
fn bars() -> Vec<Bar> {
    let mut bars = vike_simulator::test_support::gen_bars(BARS, None);
    for (k, bar) in bars.iter_mut().enumerate() {
        bar.timestamp = OPEN0 + k as i64 * STEP;
    }
    bars
}

/// A quote on every bar's open (so on the close before it), two minutes in and four and a half, about that bar's
/// open.
fn quotes(bars: &[Bar]) -> Vec<TickQuote> {
    let quote = |timestamp: i64, px: f64| TickQuote {
        timestamp,
        local_timestamp: 0,
        bid: px - 0.5,
        ask: px + 0.5,
        bid_size: 1.0,
        ask_size: 1.0,
        symbol: Symbol::from(SYMBOL),
    };
    bars.iter()
        .flat_map(|bar| {
            [0, 2 * MINUTE, 9 * MINUTE / 2].map(|after| quote(bar.timestamp + after, bar.open))
        })
        .collect()
}

/// The simulator's tick lane over `bars` and `quotes`.
fn backtest(bars: &[Bar], quotes: &[TickQuote]) -> Vec<Read> {
    let reads = Arc::default();
    let config = StrategyEngineConfig {
        cash: 100_000.0,
        fill_model: FillModelKind::Tick,
        tick_bar_ms: STEP,
        ..StrategyEngineConfig::default()
    };
    let tape: Vec<TickEvent> = quotes.iter().cloned().map(TickEvent::Quote).collect();
    let script = Reads { reads: Arc::clone(&reads) };
    StrategyEngine::new(vec![(SYMBOL.to_string(), bars.to_vec())], script, config)
        .run_ticks(&[(SYMBOL.to_string(), &tape[..])]);
    reads.lock().unwrap().clone()
}

/// The live core: before each quote, the moment of every bar closed by its time (the clock at that close), then the
/// quote at its own; a drain-loop boundary after each.
fn live(bars: &[Bar], quotes: &[TickQuote]) -> Vec<Read> {
    let reads = Arc::default();
    let engine = Engine::new(
        Account::new(1.0, VENUE, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        ExecutionClientPaper::new(VENUE, SYMBOL, 0.0, 0.0, 0.0),
        VENUE,
        SYMBOL,
    );
    let mount = Mount {
        order_client_id_code: None,
        account: None,
        symbols: Vec::new(),
        controller_id: None,
        underlying_symbol: None,
        venue: VENUE,
        symbol: SYMBOL.to_string(),
        interval: INTERVAL.to_string(),
        strategy: Box::new(Reads { reads: Arc::clone(&reads) }).into(),
    };
    let config =
        CoreConfig { seed_cash: 100_000.0, strategy: Some(mount), ..CoreConfig::default() };
    let mut core = CoreStepper::new(engine, Vec::new(), config, quotes[0].timestamp);
    let key =
        vike_model::SeriesKey::from_words(VENUE.word(), SYMBOL, INTERVAL).expect("roster words");
    let series = core.series(key, Arc::new(bars.to_vec()));
    let mut folded = 0;
    for q in quotes {
        while bars.get(folded).is_some_and(|bar| bar.timestamp + STEP <= q.timestamp) {
            core.at(bars[folded].timestamp + STEP);
            core.moment(&[series]);
            core.boundary();
            folded += 1;
        }
        core.at(q.timestamp);
        core.send(Ingest::Quote(QuoteUpdate {
            venue: VENUE,
            symbol: SYMBOL.into(),
            quote: q.clone(),
            lane: vike_execution::TickLaneNo::NONE,
        }));
        core.boundary();
    }
    assert_eq!(core.fault(), None);
    drop(core.finish());
    reads.lock().unwrap().clone()
}

/// What a hook at `now` reads: the bars closed by then, their count less one, the last one's open.
fn read_at(hook: &'static str, now: i64, bars: &[Bar]) -> Read {
    let closed = bars.iter().filter(|bar| bar.timestamp + STEP <= now).count();
    (hook, now, closed, closed.saturating_sub(1), closed.checked_sub(1).map(|k| bars[k].timestamp))
}

/// **A quote hook reads the bars closed by its quote and opens at the warm-up's closed bar**, on the simulator's tick
/// lane and on the live core alike.
#[test]
fn a_tick_backtest_reads_closed_bars_as_a_live_mount() {
    let bars = bars();
    let quotes = quotes(&bars);
    let mut want = Vec::new();
    for q in &quotes {
        let read = read_at("quote", q.timestamp, &bars);
        if read.2 > WARMUP {
            want.push(read);
        }
    }
    let reference = backtest(&bars, &quotes);
    assert_eq!(reference, want, "the tick lane");
    // the first heard quote is the one at the warm-up's closed bar: three closed, index 2
    assert_eq!(reference[0], ("quote", OPEN0 + 3 * STEP, 3, 2, Some(OPEN0 + 2 * STEP)));
    assert_eq!(live(&bars, &quotes), reference, "the live core");
}
