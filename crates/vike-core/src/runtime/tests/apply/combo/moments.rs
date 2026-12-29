//! A resting combo in a MOMENT of several members (decision 0307's parity row "Combos": the paper book's combo pass
//! runs inside each member's `on_bar_sides`). One paper book (`vike_paper::ExecutionClientPaper`, the book that rests a
//! combo) on BTCUSDT takes both legs; a buy of ETHUSDT against a sell of SOLUSDT rests on it under a net limit from the
//! start. Every close is one moment of three members, made so by one mount declaring both legs, or by three mounts, one
//! a series. The same bars go through the history run (`CoreStepper::run`), the moment door by hand
//! (`CoreStepper::moment`) and the live bar arm (`CoreStepper::send`, each close's bars in another order, so the core
//! assembles the moment). The combo fills ONCE, at the first close whose two leg bars cross the net, each leg at its OWN
//! bar's close (`vike_paper`'s `LegMark`, no quote sides), stamped at that bar's open: no leg is judged twice, none
//! against another member's bar or an older bar of its own. A leg bar missing from its moment (the data lacks it; live,
//! it never comes) fills nothing there, and the combo waits for the next close with both legs in one moment. A leg bar
//! that comes LATE folds its fills at its open (decision 0307 item 7), so the combo fills on it as the backtest over the
//! full data does. Legs on two intervals (one leg's book series `1h`, the other's `1m`) fill on their own bars of the
//! one moment both close in, stamped at the open of the latest leg bar, whichever leg ranks first (the core tells the
//! book each bar's close, `ExecutionClient::moment_close`, the clock of its leg marks).

use super::*;
use crate::history::{CoreStepper, SeriesId};
use std::sync::{Arc, Mutex};
use vike_execution::{BarUpdate, Ingest, SeriesLaneNo};
use vike_marketdata::{Bar, Symbol};
use vike_paper::ExecutionClientPaper;

const HOUR: i64 = 3_600_000;
/// An hour's open, the first bar's.
const START: i64 = 472_222 * HOUR;
/// The book's own symbol, then the leg the combo buys, then the leg it sells.
const SYMBOLS: [&str; 3] = ["BTCUSDT", "ETHUSDT", "SOLUSDT"];
const BARS: i64 = 6;
/// Combo units; each leg's ratio is 1, so each leg trades this many.
const QTY: f64 = 2.0;
/// The most the buy pays a unit: ETHUSDT's close less SOLUSDT's, `10 - 3k`, at or under it from hour [`CROSS`] on.
const NET_LIMIT: f64 = 2.5;
const CROSS: i64 = 3;
/// SOLUSDT's bar opened at the crossing hour.
const SHORT_AT_CROSS: (usize, i64) = (2, CROSS);

/// Series `s`'s close at hour `k`: BTCUSDT `100 + k` (no leg), ETHUSDT `50 - 2k`, SOLUSDT `40 + k`.
fn close(s: usize, k: i64) -> f64 {
    let k = k as f64;
    [100.0 + k, 50.0 - 2.0 * k, 40.0 + k][s]
}

/// Series `s`'s bar opened at hour `k`, its open half a point over its close: a leg priced off anything but its own
/// close shows.
fn bar(s: usize, k: i64) -> Bar {
    let c = close(s, k);
    let symbol = Some(Symbol::new(SYMBOLS[s]));
    Bar { symbol, ..Bar::ohlcv(START + k * HOUR, c + 0.5, c + 1.0, c - 1.0, c, 1.0) }
}

/// Orders nothing: a mount on a series makes the core hear it, so a live close's bars are one moment.
struct Quiet;

impl vike_model::Strategy<crate::runtime::LiveBroker<'_>> for Quiet {}

/// A stepper with the combo resting on its book, the combo's id, and the book's fills.
struct Rig {
    stepper: CoreStepper<ExecutionClientPaper>,
    order: OrderClientId,
    fills: Arc<Mutex<Vec<vike_model::Fill>>>,
}

/// [`rig_of`] mounted by ONE mount declaring both legs (`declared`) or by one mount a series, every one `1h`.
fn rig(declared: bool) -> Rig {
    let mount = |symbol: &str| crate::testkit::mount_of(Venue::Sim, symbol, "1h", Box::new(Quiet));
    let (strategy, extra_mounts) = if declared {
        let mut legs = mount(SYMBOLS[0]);
        legs.symbols = SYMBOLS[1..].iter().map(|&s| MountLeg::same_venue(s)).collect();
        (legs, Vec::new())
    } else {
        (mount(SYMBOLS[0]), SYMBOLS[1..].iter().map(|&s| mount(s)).collect())
    };
    rig_of(strategy, extra_mounts)
}

/// One paper book of BTCUSDT taking both legs on a stated paper account, mounted by `strategy` and `extra_mounts`;
/// the legs marked at their first close (the combo's risk gate reads a leg's mark), then the combo lowered onto the
/// book before any bar.
fn rig_of(strategy: crate::Mount, extra_mounts: Vec<crate::Mount>) -> Rig {
    let book = ExecutionClientPaper::new(Venue::Sim, SYMBOLS[0], 0.0, 0.0, 0.0);
    let fills = Arc::clone(&book.fills);
    let mut engine = sim_engine_with(book);
    engine.set_extra_symbols(SYMBOLS[1..].iter().map(|s| Symbol::new(s)).collect());
    engine.set_tier(vike_model::AccountTier::Paper);
    for (s, &symbol) in SYMBOLS.iter().enumerate().skip(1) {
        let px = close(s, 0);
        engine.account.set_mark_from(Venue::Sim, symbol, px, MarkSource::VenueMark, START);
        let leg = vike_model::InstrumentKey::new(Venue::Sim, symbol);
        engine.price_board.set_mark(leg, px, START);
    }
    let config = CoreConfig {
        seed_cash: 100_000.0,
        strategy: Some(strategy),
        extra_mounts,
        ..CoreConfig::default()
    };
    let mut stepper = CoreStepper::new(engine, Vec::new(), config, START);
    let leg = |s: usize, ratio| vike_model::OrderComboLeg {
        symbol: SYMBOLS[s].into(),
        ratio,
        limit: None,
    };
    let spec = vike_model::OrderCombo {
        venue: Venue::Sim,
        side: 1,
        qty: QTY,
        legs: vec![leg(1, 1), leg(2, -1)],
        net_limit: Some(NET_LIMIT),
        time_in_force: vike_model::TimeInForce::Gtc,
        account: None,
        order_client_id: None,
    };
    // the venue's combo row is handed in (`lower_combo`'s doc): `sim` declares none, and the paper book rests it
    let mut ids = stepper.core.lower_combo(spec, START, true, EngineRoute::Payload);
    assert_eq!(ids.len(), 1, "precondition: the combo rests on the paper book");
    Rig { stepper, order: ids.remove(0), fills }
}

/// What a door leaves: the combo's status, the book's fills `(symbol, side, size, price, stamp)`, and each leg's
/// position `(size, average price)`.
#[derive(Debug, PartialEq)]
struct Outcome {
    status: vike_model::OrderStatus,
    fills: Vec<(Symbol, i32, f64, f64, i64)>,
    positions: Vec<(f64, f64)>,
}

fn outcome(rig: &Rig) -> Outcome {
    assert_eq!(rig.stepper.fault(), None, "the core faulted");
    let engine = rig.stepper.engine(0);
    let status = engine.registry[&key(rig.order.as_str())].status;
    let leg_fill = |f: &vike_model::Fill| (f.symbol, f.side, f.size, f.price, f.timestamp);
    let fills = rig.fills.lock().unwrap().iter().map(leg_fill).collect();
    let both = vike_model::events::PositionSide::Both;
    let positions = SYMBOLS[1..]
        .iter()
        .map(|s| engine.position_and_average_of_key(Symbol::new(s), both))
        .collect();
    Outcome { status, fills, positions }
}

/// The combo filled whole on hour `k`'s leg bars: each leg once, at its own close, stamped at its open.
fn filled_at(k: i64) -> Outcome {
    let at = START + k * HOUR;
    let (long, short) = (close(1, k), close(2, k));
    Outcome {
        status: vike_model::OrderStatus::Filled,
        fills: vec![
            (Symbol::new(SYMBOLS[1]), 1, QTY, long, at),
            (Symbol::new(SYMBOLS[2]), -1, QTY, short, at),
        ],
        positions: vec![(QTY, long), (-QTY, short)],
    }
}

fn series_key(s: usize) -> vike_model::SeriesKey {
    vike_model::SeriesKey::from_words("sim", SYMBOLS[s], "1h").expect("a roster venue")
}

/// Every series filed with its bars less those of `missing`.
fn filed(rig: &mut Rig, missing: &[(usize, i64)]) -> Vec<SeriesId> {
    (0..SYMBOLS.len())
        .map(|s| {
            let bars = (0..BARS).filter(|&k| !missing.contains(&(s, k))).map(|k| bar(s, k));
            rig.stepper.series(series_key(s), Arc::new(bars.collect()))
        })
        .collect()
}

/// The HISTORY RUN over every bar: a backtest's door.
fn run_door(declared: bool) -> Outcome {
    let mut rig = rig(declared);
    let ids = filed(&mut rig, &[]);
    rig.stepper.run(&ids);
    outcome(&rig)
}

/// The moment door by hand over the data less the bars of `missing`: each close's moment holds the series with a bar
/// then.
fn moment_door(declared: bool, missing: &[(usize, i64)]) -> Outcome {
    let mut rig = rig(declared);
    let ids = filed(&mut rig, missing);
    for k in 0..BARS {
        rig.stepper.at(START + (k + 1) * HOUR);
        let members: Vec<SeriesId> =
            (0..SYMBOLS.len()).filter(|&s| !missing.contains(&(s, k))).map(|s| ids[s]).collect();
        rig.stepper.moment(&members);
        rig.stepper.boundary();
    }
    outcome(&rig)
}

/// Series `s`'s bar opened at hour `k` as a live bar message ([`send_bar`]).
fn send(rig: &mut Rig, s: usize, k: i64) {
    send_bar(rig, s, "1h", bar(s, k));
}

/// `bar` of series `s` on `interval` as a live bar message, naming no symbol (the core stamps it).
fn send_bar(rig: &mut Rig, s: usize, interval: &str, bar: Bar) {
    rig.stepper.send(Ingest::BarClose(BarUpdate {
        venue: Venue::Sim,
        symbol: SYMBOLS[s].into(),
        interval: vike_marketdata::test_support::bar_interval(interval),
        bar: Bar { symbol: None, ..bar },
        sides: None,
        lane: SeriesLaneNo::NONE,
    }));
}

/// LIVE: one bar message each, every close's in another order (at the crossing hour SOLUSDT's first and BTCUSDT's
/// last), the bars of `missing` never sent and those of `late` sent once their moment's timeout passed.
fn live_door(declared: bool, missing: &[(usize, i64)], late: &[(usize, i64)]) -> Outcome {
    let mut rig = rig(declared);
    for k in 0..BARS {
        let closes_at = START + (k + 1) * HOUR;
        rig.stepper.at(closes_at);
        let mut arrival: Vec<usize> = (0..SYMBOLS.len()).collect();
        arrival.rotate_left(k as usize % SYMBOLS.len());
        if k % 2 == 1 {
            arrival.reverse();
        }
        for s in arrival {
            if !missing.contains(&(s, k)) && !late.contains(&(s, k)) {
                send(&mut rig, s, k);
            }
        }
        rig.stepper.boundary();
        while let Some(due) = rig.stepper.next_deadline().filter(|&due| due < closes_at + HOUR) {
            rig.stepper.at(due);
            rig.stepper.boundary();
        }
        for &(s, _) in late.iter().filter(|l| l.1 == k) {
            send(&mut rig, s, k);
        }
    }
    outcome(&rig)
}

/// **A resting combo fills once in a moment of several members, each leg on its own bar**: at the crossing close,
/// ETHUSDT at 44 and SOLUSDT at 43 (net 1, under 2.5; the close before, net 4, does not cross), stamped at that hour's
/// open, and nothing before; through the history run, the moment door and the live arm alike, with one mount declaring
/// both legs and with one mount a series.
#[test]
fn a_resting_combo_fills_once_in_a_moment_each_leg_on_its_own_bar() {
    let want = filled_at(CROSS);
    for declared in [true, false] {
        assert_eq!(run_door(declared), want, "the history run, declared legs {declared}");
        assert_eq!(moment_door(declared, &[]), want, "the moment door, declared legs {declared}");
        assert_eq!(live_door(declared, &[], &[]), want, "live, declared legs {declared}");
    }
}

/// **A leg bar missing from its moment fills nothing there; a late one fills as the full data does**: without
/// SOLUSDT's crossing bar ETHUSDT's alone crosses nothing (SOLUSDT's mark is a close older), and the combo fills on the
/// next close's two bars (ETHUSDT at 42, SOLUSDT at 44), in the data that lacks it and live where it never comes; sent
/// after its moment went ahead, it folds its fills at its open and the combo fills on it, as over the full data.
#[test]
fn a_leg_missing_from_its_moment_fills_nothing_there_and_a_late_one_fills_on_arrival() {
    let want = filled_at(CROSS + 1);
    for declared in [true, false] {
        let missing = moment_door(declared, &[SHORT_AT_CROSS]);
        assert_eq!(missing, want, "the data lacks it, declared legs {declared}");
        let never = live_door(declared, &[SHORT_AT_CROSS], &[]);
        assert_eq!(never, want, "live, never sent, declared legs {declared}");
        let late = live_door(declared, &[], &[SHORT_AT_CROSS]);
        assert_eq!(late, filled_at(CROSS), "live, sent late, declared legs {declared}");
    }
}

const MINUTE: i64 = 60_000;
/// The `1m` leg's bars: three hours of them.
const MINUTES: i64 = 3 * 60;
/// ETHUSDT's hour bar at whose close the legs of two intervals first cross (it closes at hour 2).
const HOUR_AT_CROSS: i64 = 1;
/// SOLUSDT's minute bar that closes with [`HOUR_AT_CROSS`]'s hour bar.
const MINUTE_AT_CROSS: i64 = (HOUR_AT_CROSS + 1) * 60 - 1;

/// SOLUSDT's `1m` bar opened at minute `j`: it closes at 40, but at 46 at the crossing moment ([`MINUTE_AT_CROSS`])
/// and at 45.5 the minute before, which crosses too: what a leg priced off its bar of the moment BEFORE would read.
/// Each open half a point over its close, as the hour bars'.
fn minute_bar(j: i64) -> Bar {
    let c = match j - MINUTE_AT_CROSS {
        0 => 46.0,
        -1 => 45.5,
        _ => 40.0,
    };
    let symbol = Some(Symbol::new(SYMBOLS[2]));
    Bar { symbol, ..Bar::ohlcv(START + j * MINUTE, c + 0.5, c + 1.0, c - 1.0, c, 1.0) }
}

/// The book of [`rig_of`] with BTCUSDT and ETHUSDT on `1h` and SOLUSDT on `1m` (another mount trades it there), one
/// mount a series: ETHUSDT's mount before SOLUSDT's (`hour_first`) or after it, so ETHUSDT's bar ranks before
/// SOLUSDT's in their moment or after it (decision 0300's slot rule).
fn mixed_rig(hour_first: bool) -> Rig {
    let mount = |s: usize, interval: &str| {
        crate::testkit::mount_of(Venue::Sim, SYMBOLS[s], interval, Box::new(Quiet))
    };
    let mut extra_mounts = vec![mount(1, "1h"), mount(2, "1m")];
    if !hour_first {
        extra_mounts.reverse();
    }
    rig_of(mount(0, "1h"), extra_mounts)
}

/// The MOMENT DOOR by hand over the two intervals: each minute's close is one moment of SOLUSDT's minute bar, and of
/// the two hour bars that close with it on the hour.
fn mixed_moment_door(hour_first: bool) -> Outcome {
    let mut rig = mixed_rig(hour_first);
    let ids: Vec<SeriesId> = (0..SYMBOLS.len())
        .map(|s| {
            let (interval, bars): (&str, Vec<Bar>) = if s == 2 {
                ("1m", (0..MINUTES).map(minute_bar).collect())
            } else {
                ("1h", (0..MINUTES / 60).map(|k| bar(s, k)).collect())
            };
            let key = vike_model::SeriesKey::from_words("sim", SYMBOLS[s], interval)
                .expect("a roster venue");
            rig.stepper.series(key, Arc::new(bars))
        })
        .collect();
    for j in 0..MINUTES {
        rig.stepper.at(START + (j + 1) * MINUTE);
        let members = if (j + 1) % 60 == 0 { ids.clone() } else { vec![ids[2]] };
        rig.stepper.moment(&members);
        rig.stepper.boundary();
    }
    outcome(&rig)
}

/// LIVE over the two intervals: SOLUSDT's minute bar each minute, and on the hour the two hour bars after it, so the
/// core assembles the moment.
fn mixed_live_door(hour_first: bool) -> Outcome {
    let mut rig = mixed_rig(hour_first);
    for j in 0..MINUTES {
        let closes_at = START + (j + 1) * MINUTE;
        rig.stepper.at(closes_at);
        send_bar(&mut rig, 2, "1m", minute_bar(j));
        if (j + 1) % 60 == 0 {
            for s in [1, 0] {
                send(&mut rig, s, (j + 1) / 60 - 1);
            }
        }
        rig.stepper.boundary();
        while let Some(due) = rig.stepper.next_deadline().filter(|&due| due < closes_at + MINUTE) {
            rig.stepper.at(due);
            rig.stepper.boundary();
        }
    }
    outcome(&rig)
}

/// **Legs on different intervals fill on their own bars of ONE moment** (MOM-3's open question 1): ETHUSDT's book
/// series is `1h`, SOLUSDT's `1m` (another mount trades it there). At hour 2 ETHUSDT's hour bar and SOLUSDT's minute
/// bar close together, and the combo fills there once on both, ETHUSDT at 48 and SOLUSDT at 46 (net 2), stamped at the
/// open of the latest leg bar (SOLUSDT's minute), whichever leg ranks first: never on SOLUSDT's minute bar before (45.5,
/// which crosses too), and between the hours a minute bar alone finds ETHUSDT's mark a moment older and fills nothing.
/// Through the moment door and the live arm.
#[test]
fn legs_on_different_intervals_fill_on_their_own_bars_of_one_moment() {
    let at = minute_bar(MINUTE_AT_CROSS).timestamp;
    let (long, short) = (close(1, HOUR_AT_CROSS), minute_bar(MINUTE_AT_CROSS).close);
    let want = Outcome {
        status: vike_model::OrderStatus::Filled,
        fills: vec![
            (Symbol::new(SYMBOLS[1]), 1, QTY, long, at),
            (Symbol::new(SYMBOLS[2]), -1, QTY, short, at),
        ],
        positions: vec![(QTY, long), (-QTY, short)],
    };
    for hour_first in [true, false] {
        let door = mixed_moment_door(hour_first);
        assert_eq!(door, want, "the moment door, the hour leg first {hour_first}");
        assert_eq!(mixed_live_door(hour_first), want, "live, the hour leg first {hour_first}");
    }
}
