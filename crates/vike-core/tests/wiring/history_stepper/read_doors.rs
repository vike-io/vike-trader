//! The stepper's two read doors: a mount's closed-trade ledger (`CoreStepper::closed_ledger`) and the history run told
//! after each step (`CoreStepper::run_sampled`), which folds as `CoreStepper::run` does.

use super::*;

use vike_core::history::{CoreRead, SeriesId, StepSink};
use vike_execution::{Account, BalanceMode, Engine, ExecutionClient};
use vike_paper::{ExecutionClientPaper, ExecutionClientPaperMulti};

/// Places a market order of 1 of its own symbol on each bar `k` (counted from 0) whose `plan(k)` is a side.
struct Trade {
    plan: fn(usize) -> i32,
    seen: usize,
}

impl Strategy<LiveBroker<'_>> for Trade {
    fn on_bar(&mut self, broker: &mut LiveBroker, _bar: &Bar) {
        let side = (self.plan)(self.seen);
        if side != 0 {
            let market = vike_model::OrderPlacement::Market;
            vike_model::OrderBroker::place(broker, SymbolId::OWN, "", side, 1.0, market, false);
        }
        self.seen += 1;
    }
}

/// A buy on every tenth bar from bar 2, sold four bars later: a round trip every ten bars, plain steps between.
fn every_ten(k: usize) -> i32 {
    match k % 10 {
        2 => 1,
        6 => -1,
        _ => 0,
    }
}

/// `n` 1h bars of `symbol` opening at `START`, each at the close before it, the closes a saw-tooth over `base`.
fn wave(symbol: &str, n: i64, base: f64) -> Arc<Vec<Bar>> {
    let symbol = Some(vike_marketdata::Symbol::new(symbol));
    let close_at = |k: i64| base * (1.0 + 0.003 * ((k * 7) % 13) as f64);
    let bar = |k: i64| {
        let (open, close) = (if k == 0 { base } else { close_at(k - 1) }, close_at(k));
        let (high, low) = (open.max(close) * 1.001, open.min(close) * 0.999);
        Bar { timestamp: START + k * HOUR, open, high, low, close, volume: 10.0, symbol }
    };
    Arc::new((0..n).map(bar).collect())
}

/// The sim venue's paper book of `symbol`, as the bench's: no costs, the fills read off the engine, typed answers.
fn book(symbol: &str) -> ExecutionClientPaper {
    ExecutionClientPaper::new(Venue::Sim, symbol, 0.0, 0.0, 0.0)
        .without_fill_capture()
        .answering_typed()
}

/// An engine over `client` on the sim venue's BTCUSDT, no tier stated, as the bench's.
fn engine_over<C: ExecutionClient>(client: C) -> Engine<C> {
    let account = Account::new(1.0, Venue::Sim, None, BalanceMode::Delta);
    let gate = vike_risk::RiskGate::new(vike_model::RiskLimits::new());
    Engine::new(account, gate, client, Venue::Sim, "BTCUSDT")
}

/// BTCUSDT, ETHUSDT and SOLUSDT on one engine of a paper book each, BTCUSDT its primary.
fn three_books() -> Engine<ExecutionClientPaperMulti> {
    let mut client = ExecutionClientPaperMulti::new();
    for symbol in THREE {
        client.add_book(book(symbol));
    }
    let mut engine = engine_over(client);
    engine.set_extra_symbols(THREE[1..].iter().map(|&symbol| symbol.into()).collect());
    engine
}

const THREE: [&str; 3] = ["BTCUSDT", "ETHUSDT", "SOLUSDT"];

/// A stepper over `engine` with a [`Trade`] mount on `plan` for each of `symbols`, in order, and each symbol's [`wave`]
/// of `n` bars filed: the stepper and the series' handles.
fn trading_stepper<C: ExecutionClient>(
    engine: Engine<C>,
    symbols: &[&str],
    n: i64,
    plan: fn(usize) -> i32,
) -> (CoreStepper<C>, Vec<SeriesId>) {
    stepper_of(engine, symbols, n, || Box::new(Trade { plan, seen: 0 }))
}

/// [`trading_stepper`], each mount's strategy `strategy()`.
fn stepper_of<C: ExecutionClient>(
    engine: Engine<C>,
    symbols: &[&str],
    n: i64,
    strategy: impl Fn() -> Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>,
) -> (CoreStepper<C>, Vec<SeriesId>) {
    let mut mounts = symbols.iter().map(|&symbol| mount_of(Venue::Sim, symbol, "1h", strategy()));
    let config = CoreConfig {
        seed_cash: 100_000.0,
        strategy: mounts.next(),
        extra_mounts: mounts.collect(),
        ..CoreConfig::default()
    };
    let mut stepper = CoreStepper::new(engine, Vec::new(), config, START);
    let ids = symbols
        .iter()
        .zip(1_u32..)
        .map(|(&symbol, k)| {
            let key =
                vike_model::SeriesKey::from_words("sim", symbol, "1h").expect("a roster venue");
            stepper.series(key, wave(symbol, n, 100.0 * f64::from(k)))
        })
        .collect();
    (stepper, ids)
}

/// A closed trade by every field, every number as its bits.
type RowBits = (vike_marketdata::Symbol, String, [u64; 11]);

fn row_bits(t: &vike_model::TradeClosedRow) -> RowBits {
    let numbers = [
        t.side as u64,
        t.entry_timestamp as u64,
        t.entry_bar as u64,
        t.entry_price.to_bits(),
        t.exit_timestamp as u64,
        t.exit_bar as u64,
        t.exit_price.to_bits(),
        t.qty.to_bits(),
        t.pnl.to_bits(),
        t.commission.to_bits(),
        t.net.to_bits(),
    ];
    (t.symbol, t.tag.to_string(), numbers)
}

/// **A mount's closed-trade ledger is read off the stepper** (`CoreStepper::closed_ledger`): a mount buys 1 on bar 1
/// and sells it on bar 3 of 10, each filled at the next bar's open. Before any fill the mount has no ledger; after the
/// run it holds the one round trip, entered at bar 2's open and left at bar 4's, and no open lot.
#[test]
fn closed_ledger_holds_the_round_trip_the_mount_made() {
    let round_trip = |k| match k {
        1 => 1,
        3 => -1,
        _ => 0,
    };
    let (mut stepper, ids) =
        trading_stepper(engine_over(book("BTCUSDT")), &["BTCUSDT"], 10, round_trip);
    assert!(stepper.closed_ledger(0).is_none(), "no ledger before the mount's first fill");
    stepper.run(&ids);
    assert_eq!(stepper.fault(), None);
    let ledger = stepper.closed_ledger(0).expect("the mount filled");
    assert_eq!(ledger.rows().len(), 1, "one round trip: {:?}", ledger.rows());
    let row = &ledger.rows()[0];
    assert_eq!(row.qty, 1.0);
    assert_eq!(
        (row.entry_timestamp, row.exit_timestamp),
        (START + 2 * HOUR, START + 4 * HOUR),
        "filled at the opens of bars 2 and 4"
    );
    assert!(ledger.lots().is_empty(), "flat after the sell: {:?}", ledger.lots());
}

/// What a sink was told at each step: its close and how many round trips the mount's ledger then held.
#[derive(Default)]
struct Told(Vec<(i64, usize)>);

impl<C: ExecutionClient> StepSink<C> for Told {
    fn step(&mut self, ts: i64, read: CoreRead<'_, C>) {
        assert_eq!(read.engines(), 1, "the stepper's one engine");
        self.0.push((ts, read.closed_ledger(0).map_or(0, |ledger| ledger.rows().len())));
    }
}

/// The published equity's bits and the mount's closed trades of a stepper whose run is done.
fn ended<C: ExecutionClient>(stepper: CoreStepper<C>) -> (u64, Vec<RowBits>) {
    assert_eq!(stepper.fault(), None);
    let ledger = stepper.closed_ledger(0).expect("the mount traded");
    let rows = ledger.rows().iter().map(row_bits).collect();
    (stepper.finish().portfolio.equity.to_bits(), rows)
}

/// **A sampled run is told once a step and folds as the run does** (`CoreStepper::run_sampled`): two steppers of one
/// trading mount over the same 1000 bars, one run by `run`, one by `run_sampled`. The sink is told at every bar's close,
/// in order (the plain steps between the trades too), and the two end with the same equity and the same closed trades,
/// bit for bit.
#[test]
fn run_sampled_calls_the_sink_once_a_step_and_changes_nothing() {
    const BARS: i64 = 1000;
    let fresh = || trading_stepper(engine_over(book("BTCUSDT")), &["BTCUSDT"], BARS, every_ten);
    let (mut stepper, ids) = fresh();
    stepper.run(&ids);
    let run = ended(stepper);
    let (mut stepper, ids) = fresh();
    let mut told = Told::default();
    stepper.run_sampled(&ids, &mut told);
    let sampled = ended(stepper);
    let closes: Vec<i64> = told.0.iter().map(|&(ts, _)| ts).collect();
    let steps: Vec<i64> = (1..=BARS).map(|k| START + k * HOUR).collect();
    assert_eq!(closes, steps, "the sink is told once a step, at its close");
    assert!(run.1.len() > 10, "the mount trades: {} round trips", run.1.len());
    assert_eq!(
        told.0.last().map(|&(_, rows)| rows),
        Some(run.1.len()),
        "the last step read every round trip"
    );
    assert_eq!(sampled, run, "a sampled run folds as the run does");
}

/// What `read` reads off the primary engine after each step a sink is told.
struct Readings<C: ExecutionClient, T> {
    read: fn(&Engine<C>) -> T,
    seen: Vec<T>,
}

impl<C: ExecutionClient, T> StepSink<C> for Readings<C, T> {
    fn step(&mut self, _ts: i64, read: CoreRead<'_, C>) {
        self.seen.push((self.read)(read.engine(0)));
    }
}

/// The engine's decision-path equity's bits.
fn equity<C: ExecutionClient>(engine: &Engine<C>) -> u64 {
    engine.resolved_equity(engine.equity_seed, &engine.price_config).to_bits()
}

/// `read` of the primary engine after each of `n` steps of `fresh()`'s stepper: told to `run_sampled`'s sink, and the
/// `drift` way (`crates/vike-core/benches/core_stepper.rs`'s `run_core`: at each close the moment, the boundary, every
/// deadline before the next close, then the read).
fn both_ways<C: ExecutionClient, T>(
    fresh: impl Fn() -> (CoreStepper<C>, Vec<SeriesId>),
    n: i64,
    read: fn(&Engine<C>) -> T,
) -> (Vec<T>, Vec<T>) {
    let (mut stepper, ids) = fresh();
    let mut sampled = Readings { read, seen: Vec::new() };
    stepper.run_sampled(&ids, &mut sampled);
    assert_eq!(stepper.fault(), None);
    let (mut stepper, ids) = fresh();
    let mut drift = Vec::new();
    for k in 1..=n {
        let close = START + k * HOUR;
        stepper.at(close);
        stepper.moment(&ids);
        stepper.boundary();
        let next = if k < n { close + HOUR } else { i64::MAX };
        while let Some(due) = stepper.next_deadline().filter(|&due| due < next) {
            stepper.at(due);
            stepper.boundary();
        }
        drift.push(read(stepper.engine(0)));
    }
    assert_eq!(stepper.fault(), None);
    (sampled.seen, drift)
}

/// **A sampled run's equity is the moment-by-moment run's** (`CoreStepper::run_sampled` against the `drift` way): the
/// primary engine's decision-path equity read in the sink after each step equals, bit for bit, the equity read after
/// each step folded by `moment`, on one symbol (the one-series run) and on three (one mount each, one account, the run
/// of moments), the equity moving as the mounts trade.
#[test]
fn run_sampled_equity_matches_moment_stepping() {
    const BARS: i64 = 500;
    let one = || trading_stepper(engine_over(book("BTCUSDT")), &["BTCUSDT"], BARS, every_ten);
    let three = || trading_stepper(three_books(), &THREE, BARS, every_ten);
    for (run, (sampled, drift)) in [
        ("one symbol", both_ways(one, BARS, equity)),
        ("three symbols", both_ways(three, BARS, equity)),
    ] {
        assert_eq!(sampled.len(), BARS as usize, "one equity a step ({run})");
        assert!(sampled.windows(2).any(|w| w[0] != w[1]), "the equity moves ({run})");
        assert_eq!(sampled, drift, "the sampled run's equity is the moments' ({run})");
    }
}

/// Buys 1 of its own symbol on bar `on` (counted from 0), held by the core until half an hour after that bar's close:
/// a timer the strategy arms between two steps.
struct BuyHalfAnHourLater {
    on: usize,
    seen: usize,
}

impl Strategy<LiveBroker<'_>> for BuyHalfAnHourLater {
    fn on_bar(&mut self, broker: &mut LiveBroker, bar: &Bar) {
        if self.seen == self.on {
            let release =
                vike_model::OrderRelease { at: bar.timestamp + HOUR + HOUR / 2, price: None };
            broker.submit_market_at(SymbolId::OWN, 1, 1.0, release);
        }
        self.seen += 1;
    }
}

/// The engine's orders and its positions' summed size (a number, not its bits: an empty sum is `-0.0`).
fn orders_and_position<C: ExecutionClient>(engine: &Engine<C>) -> (usize, f64) {
    (engine.registry.len(), engine.account.positions.values().map(|p| p.size).sum())
}

/// **A step is told before the deadlines that follow it** (`CoreStepper::run_sampled`): a mount buys on bar 2, held
/// until half an hour after its close. The sink reads the engine at bar 2's close with no order and no position, while
/// the `drift` way, reading after the release's deadline, sees the released order; at every other step the two read
/// the same, and the buy fills.
#[test]
fn run_sampled_tells_a_step_before_the_deadlines_that_follow_it() {
    const BARS: i64 = 10;
    const ON: usize = 2;
    let fresh = || {
        stepper_of(engine_over(book("BTCUSDT")), &["BTCUSDT"], BARS, || {
            Box::new(BuyHalfAnHourLater { on: ON, seen: 0 })
        })
    };
    let (sampled, drift) = both_ways(fresh, BARS, orders_and_position);
    assert_eq!(sampled[ON], (0, 0.0), "the sink reads the step before the release");
    assert_ne!(drift[ON], sampled[ON], "the release's deadline moves the engine: {drift:?}");
    for (k, (s, d)) in sampled.iter().zip(&drift).enumerate().filter(|&(k, _)| k != ON) {
        assert_eq!(s, d, "step {k}: no deadline between it and the next");
    }
    assert_eq!(sampled.last().map(|r| r.1), Some(1.0), "the released buy filled");
}

/// **A run with another interval of its symbol filed beside it is told once a step too** (`CoreStepper::run_sampled`
/// through its moment-by-moment copy): BTCUSDT's 4h series filed beside the traded 1h one, the run of the 1h series is
/// told at each of its closes and ends as `run` does.
#[test]
fn run_sampled_with_a_sibling_interval_filed_is_told_once_a_step() {
    const BARS: i64 = 40;
    let fresh = || {
        let (mut stepper, ids) =
            trading_stepper(engine_over(book("BTCUSDT")), &["BTCUSDT"], BARS, every_ten);
        let symbol = Some(vike_marketdata::Symbol::new("BTCUSDT"));
        let four = |k: i64| Bar {
            symbol,
            ..Bar::ohlcv(START + 4 * k * HOUR, 100.0, 101.0, 99.0, 100.0, 40.0)
        };
        let key =
            vike_model::SeriesKey::from_words("sim", "BTCUSDT", "4h").expect("a roster venue");
        stepper.series(key, Arc::new((0..BARS / 4).map(four).collect()));
        (stepper, ids)
    };
    let (mut stepper, ids) = fresh();
    stepper.run(&ids);
    let run = ended(stepper);
    let (mut stepper, ids) = fresh();
    let mut told = Told::default();
    stepper.run_sampled(&ids, &mut told);
    let sampled = ended(stepper);
    let closes: Vec<i64> = told.0.iter().map(|&(ts, _)| ts).collect();
    let steps: Vec<i64> = (1..=BARS).map(|k| START + k * HOUR).collect();
    assert_eq!(closes, steps, "the sink is told once a step, at its close");
    assert_eq!(sampled, run, "a sampled run folds as the run does");
}
