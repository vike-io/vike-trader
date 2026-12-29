//! **A bar's series number changes how fast the core finds the series, never what it decides**: the same live bars of
//! ten series of one venue (nine symbols at `1h`, and the first symbol at `2h` as well, so its paper book takes the
//! shorter series' bar: the smallest-tf rule, `CoreThread::book_bar`) sent through `CoreStepper::send` four ways: every
//! bar carrying its series' number on the bar lane (`BarUpdate::lane`, from `CoreStepper::series_no`, as a feed's sink
//! stamps it), none, a mix, and every number STALE (each bar stamped with another series' number, a different one
//! close by close). Each run reads the same equity and position at every step, books the same fills and closed trades,
//! ends on the same positions and publishes the same bars, bit for bit: a number the core holds for another key is
//! folded by the bar's own key (`CoreThread::bar_series_id`), never into the series the number names.

use std::sync::{Arc, Mutex};
use vike_model::Venue;

use vike_core::history::CoreStepper;
use vike_core::testkit::mount_of;
use vike_core::{CoreConfig, LiveBroker};
use vike_execution::{Account, BalanceMode, BarUpdate, Engine, Ingest, SeriesLaneNo};
use vike_marketdata::Bar;
use vike_model::{Fill, OrderBroker, OrderPlacement, RiskLimits, SeriesKey, Strategy};
use vike_paper::{ExecutionClientPaper, ExecutionClientPaperMulti};
use vike_risk::RiskGate;

const HOUR: i64 = 3_600_000;
/// On the `2h` grid too.
const START: i64 = 1_700_000_000_000 - 1_700_000_000_000 % (2 * HOUR);
const SYMBOLS: [&str; 9] =
    ["S0USDT", "S1USDT", "S2USDT", "S3USDT", "S4USDT", "S5USDT", "S6USDT", "S7USDT", "S8USDT"];
/// The ten series, `(symbol, interval, hours)`: one `1h` series a symbol, then the first symbol's `2h`.
const SERIES: [(usize, &str, i64); 10] = [
    (0, "1h", 1),
    (1, "1h", 1),
    (2, "1h", 1),
    (3, "1h", 1),
    (4, "1h", 1),
    (5, "1h", 1),
    (6, "1h", 1),
    (7, "1h", 1),
    (8, "1h", 1),
    (0, "2h", 2),
];
const CLOSES: i64 = 24;

/// Everything a run's strategies heard, in order: each step's `(mount, bar open, equity bits, own position bits)`, and
/// each fill and closed trade as its `Debug` (every float printed round-trip exact).
#[derive(Default, Debug, PartialEq)]
struct Heard {
    reads: Vec<(usize, i64, u64, u64)>,
    fills: Vec<String>,
    trades: Vec<String>,
}

type Log = Arc<Mutex<Heard>>;

/// Every bar: logs what it read, then moves its position to a share of the account's equity, long and short by turns;
/// every fill: logs it and the closed trades it booked.
struct Sizer {
    mount: usize,
    symbol: &'static str,
    seen: i64,
    booked: usize,
    log: Log,
}

impl Strategy<LiveBroker<'_>> for Sizer {
    fn on_bar(&mut self, b: &mut LiveBroker, bar: &Bar) {
        let (equity, position) = (OrderBroker::equity(b), b.position_now().0);
        let read = (self.mount, bar.timestamp, equity.to_bits(), position.to_bits());
        self.log.lock().unwrap().reads.push(read);
        let side = if (self.seen / 2) % 2 == 0 { 1.0 } else { -1.0 };
        self.seen += 1;
        let delta = side * (equity * 0.05 / bar.close).floor() - position;
        if delta != 0.0 {
            let side = if delta > 0.0 { 1 } else { -1 };
            let own = b.symbol(self.symbol).expect("its own symbol");
            b.place(own, "", side, delta.abs(), OrderPlacement::Market, false);
        }
    }

    fn on_fill(&mut self, b: &mut LiveBroker, fill: &Fill) {
        let mut log = self.log.lock().unwrap();
        log.fills.push(format!("{} {fill:?}", self.mount));
        if let Some(rows) = OrderBroker::closed_trades(b) {
            log.trades
                .extend(rows[self.booked..].iter().map(|row| format!("{} {row:?}", self.mount)));
            self.booked = rows.len();
        }
    }
}

/// The key of series `s`.
fn key(s: usize) -> SeriesKey {
    let (symbol, interval, _) = SERIES[s];
    SeriesKey::from_words("sim", SYMBOLS[symbol], interval).expect("a roster venue")
}

/// The bar of series `s` that closes at close `c` (hours after [`START`]), or `None` when none of it closes then.
fn bar(s: usize, c: i64) -> Option<Bar> {
    let hours = SERIES[s].2;
    if c % hours != 0 {
        return None;
    }
    let close = 100.0 * (s + 1) as f64 + ((c * 7 + s as i64 * 3) % 13) as f64;
    let open = close - 1.0 + (s % 3) as f64;
    let (high, low) = (close.max(open) + 2.0, close.min(open) - 2.0);
    Some(Bar::ohlcv(START + (c - hours) * HOUR, open, high, low, close, 1.0))
}

/// A stepper on one paper engine holding the nine symbols, one `Sizer` mount a series, in [`SERIES`] order.
fn stepper(log: &Log) -> CoreStepper<ExecutionClientPaperMulti> {
    let mut client = ExecutionClientPaperMulti::new();
    for symbol in SYMBOLS {
        client.add_book(ExecutionClientPaper::new(Venue::Sim, symbol, 0.0, 0.0, 0.0));
    }
    let mut engine = Engine::new(
        Account::new(1.0, Venue::Sim, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        client,
        Venue::Sim,
        SYMBOLS[0],
    );
    engine.share_sessions(vike_order_sessions::test_support::table());
    engine
        .set_extra_symbols(SYMBOLS[1..].iter().map(|s| vike_marketdata::Symbol::new(s)).collect());
    engine.set_tier(vike_model::AccountTier::Paper);
    let mut mounts = SERIES.iter().enumerate().map(|(mount, &(symbol, interval, _))| {
        let symbol = SYMBOLS[symbol];
        let strategy = Box::new(Sizer { mount, symbol, seen: 0, booked: 0, log: Arc::clone(log) });
        mount_of(Venue::Sim, symbol, interval, strategy)
    });
    let config = CoreConfig {
        seed_cash: 1_000_000.0,
        strategy: mounts.next(),
        extra_mounts: mounts.collect(),
        ..CoreConfig::default()
    };
    CoreStepper::new(engine, Vec::new(), config, START)
}

/// How each bar is numbered.
#[derive(Clone, Copy)]
enum Numbers {
    Every,
    None,
    /// every other bar, by series and close
    Mixed,
    /// each bar stamped with the number of another series, a different one close by close
    Stale,
}

/// What a run leaves: what its strategies heard, each symbol's position at the end (size and average price bits) and
/// each series' published bars (open and close bits).
#[derive(Debug, PartialEq)]
struct Outcome {
    heard: Heard,
    positions: Vec<(u64, u64)>,
    published: Vec<Vec<(i64, u64)>>,
}

/// LIVE: at each close, every series' bar that closes then as one bar message, in an order that turns close by close,
/// numbered as `numbers` says.
fn live(numbers: Numbers) -> Outcome {
    let log = Log::default();
    let mut stepper = stepper(&log);
    // the numbers a feed's sinks would have asked, once a series, in an order of their own (the last series first)
    let mut lanes = vec![SeriesLaneNo::NONE; SERIES.len()];
    for s in (0..SERIES.len()).rev() {
        lanes[s] = stepper.series_no(key(s));
    }
    for c in 1..=CLOSES {
        let close = START + c * HOUR;
        stepper.at(close);
        let mut order: Vec<usize> = (0..SERIES.len()).collect();
        order.rotate_left(c as usize % SERIES.len());
        if c % 2 == 1 {
            order.reverse();
        }
        for s in order {
            let Some(bar) = bar(s, c) else { continue };
            let lane = match numbers {
                Numbers::Every => lanes[s],
                Numbers::None => SeriesLaneNo::NONE,
                Numbers::Mixed if (s as i64 + c) % 2 == 0 => lanes[s],
                Numbers::Mixed => SeriesLaneNo::NONE,
                Numbers::Stale => lanes[(s + 1 + c as usize) % SERIES.len()],
            };
            let key = key(s);
            stepper.send(Ingest::BarClose(BarUpdate {
                venue: key.instrument.venue,
                symbol: key.instrument.symbol,
                interval: key.interval,
                bar,
                sides: None,
                lane,
            }));
        }
        stepper.boundary();
        while let Some(due) = stepper.next_deadline().filter(|&due| due < close + HOUR) {
            stepper.at(due);
            stepper.boundary();
        }
    }
    assert_eq!(stepper.fault(), None, "the core faulted");
    let positions = SYMBOLS
        .iter()
        .map(|symbol| {
            let both = vike_model::events::PositionSide::Both;
            let (size, average) =
                stepper.engine(0).position_and_average_of_key((*symbol).into(), both);
            (size.to_bits(), average.to_bits())
        })
        .collect();
    let snap = stepper.finish();
    let published = SERIES
        .iter()
        .map(|&(symbol, interval, _)| {
            let key = vike_model::SeriesKey::from_words("sim", SYMBOLS[symbol], interval)
                .expect("a series");
            snap.bars[&key].closed.iter().map(|b| (b.timestamp, b.close.to_bits())).collect()
        })
        .collect();
    let heard = std::mem::take(&mut *log.lock().unwrap());
    Outcome { heard, positions, published }
}

/// **Numbered, unnumbered, mixed and stale bars fold alike**: the same reads step for step, the same fills and closed
/// trades, the same positions and the same published bars, the `2h` series' mount filled on its symbol's `1h` bar by
/// the smallest-tf rule in every run.
#[test]
fn numbered_unnumbered_mixed_and_stale_bars_fold_alike() {
    let unnumbered = live(Numbers::None);
    let steps = (0..SERIES.len()).map(|s| CLOSES / SERIES[s].2).sum::<i64>();
    assert_eq!(unnumbered.heard.reads.len() as i64, steps, "every mount stepped on every bar");
    assert!(!unnumbered.heard.fills.is_empty(), "the run traded");
    assert!(
        unnumbered.heard.fills.iter().any(|f| f.starts_with("9 ")),
        "the 2h series' mount was filled"
    );
    assert!(!unnumbered.heard.trades.is_empty(), "the run closed trades");
    assert!(
        unnumbered.published.iter().zip(SERIES).all(|(bars, s)| bars.len() as i64 == CLOSES / s.2),
        "every series published every bar"
    );
    for (name, numbers) in
        [("numbered", Numbers::Every), ("mixed", Numbers::Mixed), ("stale", Numbers::Stale)]
    {
        let run = live(numbers);
        assert_eq!(run.heard, unnumbered.heard, "{name}: the same reads, fills and closed trades");
        assert_eq!(run.positions, unnumbered.positions, "{name}: the same positions");
        assert_eq!(run.published, unnumbered.published, "{name}: the same published bars");
    }
}
