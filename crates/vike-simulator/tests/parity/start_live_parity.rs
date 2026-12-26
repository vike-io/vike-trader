//! **Before its first bar closes, a strategy reads no bar, in the backtest and on a live mount alike**: `bars()` is
//! empty and `index()` answers `0` (live's `bars.len().saturating_sub(1)`). The backtest calls `on_start` and tells the
//! start's trading status before its first step, and fills an order `on_start` placed at that step's open: all three
//! read no bar, where they read the first bar's high, low and close at its open before (a look-ahead). Every hook after
//! them reads what it read before: a bar step the bars up to and including its own, a fill at a later open the bars
//! before it.
//!
//! One portable script (`impl<B: OrderBroker> Strategy<B>`) records what each hook reads of the bar history, when
//! `on_start` ran and each fill's time and price, buys in `on_start` and sells at one decision. The simulator's bar
//! lane, its portfolio lane (one mount) and the live core (`vike_core::history::CoreStepper`, the live fold on the
//! calling thread, over a paper book on the bar clock) must record the same lists, on two live feeds:
//!
//! - **bars only**: the live mount starts at its first moment's OPEN, before that moment's fills and before the bar
//!   joins its series (the owner's В6 «а», 2026-12-01; `vike_core`'s `CoreThread::start_moment_hearers`), so its
//!   `on_start` runs at the first bar's open, reads no bar, and its order fills at that bar's open, as the backtest's;
//! - **a quote first**, a second before the first bar opens: the mount starts on the quote, as it did before В6, and
//!   reads and fills the same, its `on_start` a second earlier.

use std::sync::{Arc, Mutex};

use vike_core::history::CoreStepper;
use vike_core::{CoreConfig, Mount};
use vike_execution::{Account, BalanceMode, Engine, Ingest, QuoteUpdate};
use vike_marketdata::{Bar, Symbol, TickQuote};
use vike_model::SymbolId;
use vike_model::{Fill, OrderBroker, OrderPlacement, RiskLimits, Strategy, TradingStatus, Venue};
use vike_paper::ExecutionClientPaper;
use vike_risk::RiskGate;
use vike_simulator::{StrategyEngine, StrategyEngineConfig, StrategyEngineMount};

const VENUE: Venue = Venue::Sim;
const SYMBOL: &str = "BTCUSDT";
/// `vike_simulator::test_support::gen_bars` steps a minute.
const INTERVAL: &str = "1m";
const MINUTE: i64 = 60_000;
const BARS: usize = 6;
/// The decision (0-based) whose sell fills at a later open.
const SELL_AT: usize = 2;

/// What one hook read of the bar history: the hook, how many bars `bars()` held, `index()`, the last bar's open.
type Read = (&'static str, usize, usize, Option<i64>);

/// When `on_start` ran and what each fill was: `("start", now(), 0)`, `("fill", the fill's time, its price's bits)`.
type When = (&'static str, i64, u64);

/// What one run heard.
#[derive(Debug, Default, Clone, PartialEq)]
struct Heard {
    reads: Vec<Read>,
    when: Vec<When>,
}

/// PORTABLE: the backtest and the live core mount this very code.
struct Reads {
    decisions: usize,
    heard: Arc<Mutex<Heard>>,
}

impl Reads {
    fn new(heard: &Arc<Mutex<Heard>>) -> Self {
        Reads { decisions: 0, heard: Arc::clone(heard) }
    }

    fn note<B: OrderBroker>(&self, hook: &'static str, b: &B) {
        let bars = b.bars(SymbolId::OWN);
        let read = (hook, bars.len(), b.index(), bars.last().map(|bar| bar.timestamp));
        self.heard.lock().unwrap().reads.push(read);
    }
}

impl<B: OrderBroker> Strategy<B> for Reads {
    fn on_start(&mut self, b: &mut B) {
        self.note("start", b);
        self.heard.lock().unwrap().when.push(("start", b.now(), 0));
        b.place(SymbolId::OWN, "", 1, 1.0, OrderPlacement::Market, false);
    }
    fn on_trading_status(&mut self, b: &mut B, _status: &TradingStatus) {
        self.note("status", b);
    }
    fn on_bar(&mut self, b: &mut B, _bar: &Bar) {
        self.note("bar", b);
        if self.decisions == SELL_AT {
            b.place(SymbolId::OWN, "", -1, 1.0, OrderPlacement::Market, false);
        }
        self.decisions += 1;
    }
    fn on_fill(&mut self, b: &mut B, fill: &Fill) {
        self.note("fill", b);
        self.heard.lock().unwrap().when.push(("fill", fill.timestamp, fill.price.to_bits()));
    }
}

fn params() -> StrategyEngineConfig {
    StrategyEngineConfig { cash: 100_000.0, ..StrategyEngineConfig::default() }
}

/// The simulator's plain bar run.
fn backtest(bars: &[Bar]) -> Heard {
    let heard = Arc::default();
    StrategyEngine::new(vec![(SYMBOL.to_string(), bars.to_vec())], Reads::new(&heard), params())
        .run();
    heard.lock().unwrap().clone()
}

/// The simulator's portfolio run, the script its one mount.
fn portfolio(bars: &[Bar]) -> Heard {
    let heard = Arc::default();
    let mounts = vec![StrategyEngineMount {
        strategy: Box::new(Reads::new(&heard)),
        symbols: vec![SYMBOL.to_string()],
        budget: None,
    }];
    StrategyEngine::new_mounted(vec![(SYMBOL.to_string(), bars.to_vec())], mounts, params()).run();
    heard.lock().unwrap().clone()
}

/// The live core over a paper book on the bar clock: each bar's close as its moment, a drain-loop boundary after each;
/// with `quote_first`, a quote a second before the first bar opens first (the mount's first hook, where it starts).
fn live(bars: &[Bar], quote_first: bool) -> Heard {
    let heard = Arc::default();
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
        strategy: Box::new(Reads::new(&heard)).into(),
    };
    let config =
        CoreConfig { seed_cash: 100_000.0, strategy: Some(mount), ..CoreConfig::default() };
    let before = bars[0].timestamp - QUOTE_EARLY;
    let mut core = CoreStepper::new(engine, Vec::new(), config, before);
    let key =
        vike_model::SeriesKey::from_words(VENUE.word(), SYMBOL, INTERVAL).expect("roster words");
    let series = core.series(key, Arc::new(bars.to_vec()));
    if quote_first {
        let quote = TickQuote {
            timestamp: before,
            local_timestamp: 0,
            bid: bars[0].open - 0.5,
            ask: bars[0].open + 0.5,
            bid_size: 1.0,
            ask_size: 1.0,
            symbol: Symbol::from(SYMBOL),
        };
        let quote = QuoteUpdate {
            venue: VENUE,
            symbol: SYMBOL.into(),
            quote,
            lane: vike_execution::TickLaneNo::NONE,
        };
        core.send(Ingest::Quote(quote));
        core.boundary();
    }
    for bar in bars {
        core.at(bar.timestamp + MINUTE);
        core.moment(&[series]);
        core.boundary();
    }
    assert_eq!(core.fault(), None);
    drop(core.finish());
    heard.lock().unwrap().clone()
}

/// How long before the first bar opens the quote-first feed's quote comes.
const QUOTE_EARLY: i64 = 1_000;

/// What every run must read: `on_start`, the start's status and the fill of `on_start`'s order no bar, every bar the
/// bars closed by it, the sell decided at [`SELL_AT`] filling at the next open over the bars closed before it.
fn want_reads(bars: &[Bar]) -> Vec<Read> {
    let mut want: Vec<Read> =
        vec![("start", 0, 0, None), ("status", 0, 0, None), ("fill", 0, 0, None)];
    for (k, bar) in bars.iter().enumerate() {
        if k == SELL_AT + 1 {
            want.push(("fill", k, k - 1, Some(bars[k - 1].timestamp)));
        }
        want.push(("bar", k + 1, k, Some(bar.timestamp)));
    }
    want
}

/// **`on_start`, the start's status and the fill of `on_start`'s order read no bar, and every later hook reads the
/// bars closed by it**, on the simulator's bar and portfolio lanes and on the live core alike.
#[test]
fn before_the_first_close_a_strategy_reads_no_bar_in_the_backtest_and_on_a_live_mount() {
    let bars = vike_simulator::test_support::gen_bars(BARS, None);
    let reference = backtest(&bars);
    assert_eq!(reference.reads, want_reads(&bars), "the bar lane");
    assert_eq!(portfolio(&bars), reference, "the portfolio lane");
    // a mount a quote starts before its first bar keeps that start: `on_start` at the quote's time, the rest alike
    let quoted = live(&bars, true);
    assert_eq!(quoted.reads, reference.reads, "the live core, its first hook a quote");
    assert_eq!(quoted.when[0], ("start", bars[0].timestamp - QUOTE_EARLY, 0), "{quoted:?}");
    assert_eq!(quoted.when[1..], reference.when[1..], "the same fills");
}

/// **On a bar-only feed a live mount starts at its first moment's OPEN, as the backtest starts before its first step**
/// (the owner's В6 «а», 2026-12-01): its `on_start` reads `now()` = the first bar's open, no bar and `index()` 0, and
/// the order it places fills at that bar's open, at the backtest's price; every later read and fill is the backtest's.
/// It started at the first bar's close before, reading that bar, and its order filled at the second bar's open.
#[test]
fn on_a_bar_only_feed_a_live_mount_starts_at_its_first_moments_open() {
    let bars = vike_simulator::test_support::gen_bars(BARS, None);
    let reference = backtest(&bars);
    assert_eq!(reference.when[0], ("start", bars[0].timestamp, 0), "{reference:?}");
    assert_eq!(reference.when[1], ("fill", bars[0].timestamp, bars[0].open.to_bits()));
    assert_eq!(live(&bars, false), reference, "the live core");
}
