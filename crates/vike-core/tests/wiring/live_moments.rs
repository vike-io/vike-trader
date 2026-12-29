//! **A live core decides what its backtest decides** (decision 0307's step 3): the same bars of three series of one
//! venue, folded as BACKTEST moments (`CoreStepper::series` and `CoreStepper::moment`, the members known from the
//! data) and as LIVE bars (`CoreStepper::send` of one `Ingest::BarClose` each, the `dispatch` arm a running core
//! folds them through, so its moments are ASSEMBLED, `crates/vike-core/src/runtime/moment.rs`), each close's bars
//! sent in a shuffled order. A bar never sent goes ahead at its moment's timeout, which the driver reaches through
//! `CoreStepper::next_deadline` as a live core reaches it through its wake; the backtest's data lacks that bar too. A
//! bar sent after its moment went ahead is LATE: the decision at its close equals the backtest's without it, and the
//! history then holds it where the stored data does. Every mount sizes its orders from the account's equity, so a step
//! in another order, or a decision on an account one close behind, shows in what it reads. The live bars go once with
//! their series' numbers on the bar lane (`BarUpdate::lane`, as a feed's sink stamps them) and once without: the
//! number changes how the core finds a series, never what a moment decides.

use std::sync::{Arc, Mutex};
use vike_model::Venue;

use vike_core::history::{CoreStepper, SeriesId};
use vike_core::testkit::mount_of;
use vike_core::{CoreConfig, LiveBroker};
use vike_execution::{Account, BalanceMode, BarUpdate, Engine, Ingest, SeriesLaneNo};
use vike_marketdata::Bar;
use vike_model::{OrderBroker, OrderPlacement, RiskLimits, Strategy};
use vike_paper::{ExecutionClientPaper, ExecutionClientPaperMulti};
use vike_risk::RiskGate;

const HOUR: i64 = 3_600_000;
const START: i64 = 1_700_000_000_000 - 1_700_000_000_000 % HOUR;
const SYMBOLS: [&str; 3] = ["BTCUSDT", "ETHUSDT", "SOLUSDT"];
const BARS: i64 = 12;
/// The bar no live feed delivers and no backtest data holds: SOLUSDT's, opened at hour 5.
const MISSING: (usize, i64) = (2, 5);
/// The bar a live feed delivers after its moment went ahead: ETHUSDT's, opened at hour 8.
const LATE: (usize, i64) = (1, 8);

/// What each step read: `(mount, bar open, equity bits, own position bits)`.
type Read = (&'static str, i64, u64, u64);
type Log = Arc<Mutex<Vec<Read>>>;

/// Every bar: logs what it read, then moves its position to a share of the account's equity, long and short by
/// turns.
struct Sizer {
    symbol: &'static str,
    seen: i64,
    log: Log,
}

impl Strategy<LiveBroker<'_>> for Sizer {
    fn on_bar(&mut self, b: &mut LiveBroker, bar: &Bar) {
        let (equity, position) = (OrderBroker::equity(b), b.position_now().0);
        let read = (self.symbol, bar.timestamp, equity.to_bits(), position.to_bits());
        self.log.lock().unwrap().push(read);
        let side = if (self.seen / 2) % 2 == 0 { 1.0 } else { -1.0 };
        self.seen += 1;
        let delta = side * (equity * 0.2 / bar.close).floor() - position;
        if delta != 0.0 {
            let side = if delta > 0.0 { 1 } else { -1 };
            let own = b.symbol(self.symbol).expect("its own symbol");
            b.place(own, "", side, delta.abs(), OrderPlacement::Market, false);
        }
    }
}

/// The bar of series `s` opened at hour `k`: a close each series walks its own way.
fn bar(s: usize, k: i64) -> Bar {
    let close = 100.0 * (s + 1) as f64 + ((k * 7 + s as i64 * 3) % 11) as f64;
    let open = close - 1.0 + s as f64;
    let (high, low) = (close.max(open) + 2.0, close.min(open) - 2.0);
    let symbol = Some(vike_marketdata::Symbol::new(SYMBOLS[s]));
    Bar { symbol, ..Bar::ohlcv(START + k * HOUR, open, high, low, close, 1.0) }
}

/// A stepper on one paper engine holding the three symbols, one `Sizer` mount each, in `SYMBOLS` order.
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
    // a stated paper account: the live leg's waiting moments tell its books their close (the moments spec's §3.8)
    engine.set_tier(vike_model::AccountTier::Paper);
    let mut mounts = SYMBOLS.into_iter().map(|symbol| {
        let strategy = Box::new(Sizer { symbol, seen: 0, log: Arc::clone(log) });
        mount_of(vike_model::Venue::Sim, symbol, "1h", strategy)
    });
    let config = CoreConfig {
        seed_cash: 100_000.0,
        strategy: mounts.next(),
        extra_mounts: mounts.collect(),
        ..CoreConfig::default()
    };
    CoreStepper::new(engine, Vec::new(), config, START)
}

/// What a run leaves: every step's reads, each symbol's position at the end (size and average price bits), and the
/// opens of each series' published history.
struct Outcome {
    reads: Vec<Read>,
    positions: Vec<(u64, u64)>,
    histories: Vec<Vec<i64>>,
}

fn outcome(stepper: CoreStepper<ExecutionClientPaperMulti>, log: &Log) -> Outcome {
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
    let histories = SYMBOLS
        .iter()
        .map(|symbol| {
            let key = vike_model::SeriesKey::from_words("sim", symbol, "1h").expect("a series");
            snap.bars[&key].closed.iter().map(|b| b.timestamp).collect()
        })
        .collect();
    Outcome { reads: log.lock().unwrap().clone(), positions, histories }
}

/// The BACKTEST over the data less the bars of `missing`: each close's moment holds the series that have a bar then.
fn backtest(missing: &[(usize, i64)]) -> Outcome {
    let present = |s: usize, k: i64| !missing.contains(&(s, k));
    let log = Log::default();
    let mut stepper = stepper(&log);
    let ids: Vec<SeriesId> = (0..SYMBOLS.len())
        .map(|s| {
            let bars = (0..BARS).filter(|&k| present(s, k)).map(|k| bar(s, k)).collect();
            stepper.series(
                vike_model::SeriesKey::from_words("sim", SYMBOLS[s], "1h").expect("a roster venue"),
                Arc::new(bars),
            )
        })
        .collect();
    for k in 0..BARS {
        stepper.at(START + (k + 1) * HOUR);
        let members: Vec<SeriesId> =
            (0..SYMBOLS.len()).filter(|&s| present(s, k)).map(|s| ids[s]).collect();
        stepper.moment(&members);
        stepper.boundary();
    }
    outcome(stepper, &log)
}

/// Series `s`'s bar opened at hour `k` as a live bar message, carrying the series' lane number when `numbered`.
fn send(stepper: &mut CoreStepper<ExecutionClientPaperMulti>, s: usize, k: i64, numbered: bool) {
    let key = vike_model::SeriesKey::from_words("sim", SYMBOLS[s], "1h").expect("a roster venue");
    let lane = if numbered { stepper.series_no(key) } else { SeriesLaneNo::NONE };
    stepper.send(Ingest::BarClose(BarUpdate {
        venue: vike_model::Venue::Sim,
        symbol: SYMBOLS[s].into(),
        interval: vike_marketdata::test_support::bar_interval("1h"),
        // a live bar names no symbol: the core stamps it
        bar: Bar { symbol: None, ..bar(s, k) },
        sides: None,
        lane,
    }));
}

/// LIVE: one bar message each, every close's in another order, the bars of `missing` never sent and those of `late`
/// sent once their moment's timeout passed, before the next close; each carrying its series' lane number when
/// `numbered`.
fn live(missing: &[(usize, i64)], late: &[(usize, i64)], numbered: bool) -> Outcome {
    let log = Log::default();
    let mut stepper = stepper(&log);
    for k in 0..BARS {
        let close = START + (k + 1) * HOUR;
        stepper.at(close);
        let mut order: Vec<usize> = (0..SYMBOLS.len()).collect();
        order.rotate_left(k as usize % SYMBOLS.len());
        if k % 2 == 1 {
            order.reverse();
        }
        for s in order {
            if !missing.contains(&(s, k)) && !late.contains(&(s, k)) {
                send(&mut stepper, s, k, numbered);
            }
        }
        stepper.boundary();
        while let Some(due) = stepper.next_deadline().filter(|&due| due < close + HOUR) {
            stepper.at(due);
            stepper.boundary();
        }
        for &(s, _) in late.iter().filter(|l| l.1 == k) {
            send(&mut stepper, s, k, numbered);
        }
    }
    outcome(stepper, &log)
}

/// **Shuffled and missing bars decide live what the backtest decides**: every step reads the same equity and
/// position, bit for bit, mount for mount and close for close, every position ends the same, and so does every
/// history.
#[test]
fn shuffled_and_missing_bars_decide_live_what_the_backtest_decides() {
    let backtest = backtest(&[MISSING]);
    let unnumbered = live(&[MISSING], &[], false);
    let live = live(&[MISSING], &[], true);
    assert_eq!(
        backtest.reads.len() as i64,
        3 * BARS - 1,
        "every mount stepped on every bar its series has"
    );
    assert!(
        !backtest
            .reads
            .iter()
            .any(|r| r.0 == SYMBOLS[MISSING.0] && r.1 == START + MISSING.1 * HOUR),
        "no step on the missing bar"
    );
    assert!(backtest.positions.iter().any(|p| f64::from_bits(p.0) != 0.0), "the run traded");
    assert_eq!(live.reads, backtest.reads, "the same reads, step for step");
    assert_eq!(live.positions, backtest.positions, "the same positions at the end");
    assert_eq!(live.histories, backtest.histories, "the same histories");
    assert_eq!(unnumbered.reads, backtest.reads, "unnumbered: the same reads, step for step");
    assert_eq!(unnumbered.positions, backtest.positions, "unnumbered: the same positions");
    assert_eq!(unnumbered.histories, backtest.histories, "unnumbered: the same histories");
}

/// **A late bar's decision is the backtest's without it, and its history the stored data's**: every step up to its
/// close and every step AT its close reads what the backtest over the data lacking it reads (its mount takes no step
/// then), while afterwards its series' history holds it at the index the full data does.
#[test]
fn a_late_bar_decides_as_a_missing_one_and_joins_the_history() {
    let without = backtest(&[MISSING, LATE]);
    let full = backtest(&[MISSING]);
    let unnumbered = live(&[MISSING], &[LATE], false);
    let live = live(&[MISSING], &[LATE], true);
    assert_eq!(unnumbered.reads, live.reads, "a late bar decides alike numbered and not");
    assert_eq!(unnumbered.histories, live.histories, "and joins the history alike");
    let through = |o: &Outcome| -> Vec<Read> {
        o.reads.iter().filter(|r| r.1 <= START + LATE.1 * HOUR).copied().collect()
    };
    assert_eq!(through(&live), through(&without), "the decisions through the late bar's close");
    assert!(
        !live.reads.iter().any(|r| r.0 == SYMBOLS[LATE.0] && r.1 == START + LATE.1 * HOUR),
        "the late bar stepped no strategy"
    );
    assert_eq!(
        live.histories, full.histories,
        "the history holds the late bar where the data does"
    );
}
