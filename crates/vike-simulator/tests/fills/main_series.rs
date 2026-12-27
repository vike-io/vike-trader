//! The owner's main-series rule in the simulator ("main is always smaller tf; bigger tf is only as data", 2026-12-09):
//! with the detail tape's bar length stated (`StrategyEngineConfig::granular_interval_ms`), a step the tape has no bar
//! in asks `vike_fills::main_series::run_bar_judges` before its own bar judges, as the live core's
//! `book_of_siblings` asks the same rule.
//!
//! - while the tape is awake (at most four of its bars missed) the step's bar is data only and the stop waits;
//! - once the tape stalled, the step's bar judges, but only one that opens at or after the tape's last close;
//! - a tape bar in a hole of the run's bars is walked by the next step, before it decides, and one past the run's last
//!   bar by none.
//!
//! Each case runs twice: stated, and unstated (the fallback to the step's bar at once, as before).

use vike_marketdata::Bar;
use vike_model::{Fill, Strategy};
use vike_simulator::{Inputs, OrderBrokerSimulator, StrategyEngine, StrategyEngineConfig};

const SYM: &str = "TEST";
const MIN: i64 = 60_000;
const Q: i64 = 15 * MIN;
const H: i64 = 60 * MIN;
/// An hour's open.
const T: i64 = 400_000 * H;

fn bar(ts: i64, o: f64, h: f64, l: f64, c: f64) -> Bar {
    vike_simulator::test_support::bar(ts, o, h, l, c, 100.0)
}

fn flat(ts: i64, px: f64) -> Bar {
    bar(ts, px, px, px, px)
}

/// Long 1 from step 1's open, then a reduce-only sell stop at 95 for it; each fill with the number of steps decided
/// before it, which is the step whose fills it is.
#[derive(Default)]
struct Long {
    decided: usize,
    fills: Vec<(i32, f64, i64, usize)>,
}

impl Strategy<OrderBrokerSimulator> for Long {
    fn on_bar(&mut self, ctx: &mut OrderBrokerSimulator, _bar: &Bar) {
        match self.decided {
            0 => ctx.submit(SYM, 1, 1.0, 0.0, true, None),
            1 => ctx.submit_stop_reduce(SYM, -1, 1.0, 95.0),
            _ => {}
        }
        self.decided += 1;
    }
    fn on_fill(&mut self, _ctx: &mut OrderBrokerSimulator, fill: &Fill) {
        self.fills.push((fill.side, fill.price, fill.timestamp, self.decided));
    }
}

/// The fills of a run over `bars` of `bar_ms` and its detail `tape` of `tape_ms` bars, the tape's length `stated` or
/// not: `(side, price, time, step)`.
fn fills(
    bars: Vec<Bar>,
    bar_ms: i64,
    tape: Vec<Bar>,
    tape_ms: i64,
    stated: bool,
) -> Vec<(i32, f64, i64, usize)> {
    let p = StrategyEngineConfig {
        cash: 100_000.0,
        granular_by_symbol: vec![(SYM.into(), tape)],
        granular_interval_ms: if stated { tape_ms } else { 0 },
        inputs: Inputs { bar_ms, series: Vec::new() },
        ..StrategyEngineConfig::default()
    };
    let mut engine = StrategyEngine::new(vec![(SYM.into(), bars)], Long::default(), p);
    engine.run();
    engine.strategy.fills
}

/// `n` flat 1m bars at 100 from `from`.
fn minutes(from: i64, n: i64) -> Vec<Bar> {
    (0..n).map(|m| flat(from + m * MIN, 100.0)).collect()
}

/// A 1h run over a 15m tape: hour 2 has no tape bar, so at its close the tape missed exactly four bars and is awake.
/// Its bar is data only: the stop it breaks waits, and the tape's next bar (hour 3's first quarter) judges it.
#[test]
fn a_step_whose_tape_is_awake_judges_nothing_and_its_stop_waits_for_the_tape() {
    let bars = vec![
        flat(T, 100.0),
        flat(T + H, 100.0),
        bar(T + 2 * H, 100.0, 100.0, 94.0, 97.0),
        bar(T + 3 * H, 97.0, 97.0, 94.5, 96.0),
    ];
    let mut tape: Vec<Bar> = (0..8).map(|k| flat(T + k * Q, 100.0)).collect();
    tape.push(bar(T + 3 * H, 97.0, 97.0, 94.5, 95.0));
    tape.extend((1..4).map(|k| flat(T + 3 * H + k * Q, 96.0)));
    let buy = (1, 100.0, T + H, 1);
    assert_eq!(
        fills(bars.clone(), H, tape.clone(), Q, true),
        vec![buy, (-1, 95.0, T + 3 * H, 3)],
        "hour 2's bar is data only; the stop fills on hour 3's first quarter"
    );
    assert_eq!(
        fills(bars, H, tape, Q, false),
        vec![buy, (-1, 95.0, T + 2 * H, 2)],
        "unstated, hour 2's bar judges at once"
    );
}

/// A 15m run over a 1m tape that stops three minutes into step 2: step 2 walks those three minutes alone (its own
/// bar, which breaks the stop after them, judges nothing), and step 3, 27 tape bars later and opening after the
/// tape's last close, judges on its own bar.
#[test]
fn once_the_tape_stalled_the_steps_bar_judges() {
    let bars = vec![
        flat(T, 100.0),
        flat(T + Q, 100.0),
        bar(T + 2 * Q, 100.0, 100.0, 94.0, 96.0),
        bar(T + 3 * Q, 96.0, 96.0, 94.0, 95.0),
    ];
    let tape = minutes(T, 33);
    let want = vec![(1, 100.0, T + Q, 1), (-1, 95.0, T + 3 * Q, 3)];
    assert_eq!(fills(bars.clone(), Q, tape.clone(), MIN, true), want);
    assert_eq!(fills(bars, Q, tape, MIN, false), want, "the fallback the step had already");
}

/// The tape's last bar opens 30 s before step 3 does and closes 30 s after: step 3's bar would judge again a price the
/// tape judged, so it is data only, and step 4's bar, opening after that close, judges.
#[test]
fn a_stalled_tape_is_taken_over_only_from_its_last_close() {
    let bars = vec![
        flat(T, 100.0),
        flat(T + Q, 100.0),
        flat(T + 2 * Q, 100.0),
        bar(T + 3 * Q, 100.0, 100.0, 94.0, 96.0),
        bar(T + 4 * Q, 96.0, 96.0, 94.0, 95.0),
    ];
    let mut tape = minutes(T, 44);
    tape.push(flat(T + 44 * MIN + MIN / 2, 100.0));
    let buy = (1, 100.0, T + Q, 1);
    assert_eq!(
        fills(bars.clone(), Q, tape.clone(), MIN, true),
        vec![buy, (-1, 95.0, T + 4 * Q, 4)]
    );
    assert_eq!(fills(bars, Q, tape, MIN, false), vec![buy, (-1, 95.0, T + 3 * Q, 3)]);
}

/// The run's bar of 10:45 is missing and the tape is not: the tape's minutes of that hole are walked by the next step
/// (10:30's bar decided before them), never by the step before, whose decision would see a fill from after its close.
/// Past the run's last bar no step walks the tape.
#[test]
fn a_tape_bar_in_a_hole_of_the_run_is_walked_by_the_next_step_and_past_the_last_bar_by_none() {
    let bars =
        vec![flat(T, 100.0), flat(T + Q, 100.0), flat(T + 2 * Q, 100.0), flat(T + 4 * Q, 100.0)];
    let mut tape = minutes(T, 75);
    tape[50] = bar(T + 50 * MIN, 100.0, 100.0, 94.0, 100.0);
    let buy = (1, 100.0, T + Q, 1);
    assert_eq!(
        fills(bars.clone(), Q, tape.clone(), MIN, true),
        vec![buy, (-1, 95.0, T + 50 * MIN, 3)],
        "the step after the hole walks it"
    );
    assert_eq!(fills(bars, Q, tape.clone(), MIN, false), vec![buy, (-1, 95.0, T + 50 * MIN, 2)]);
    // the run ends with 10:30's bar: its minute 50 is past every bar's close
    let short = vec![flat(T, 100.0), flat(T + Q, 100.0), flat(T + 2 * Q, 100.0)];
    assert_eq!(fills(short.clone(), Q, tape.clone(), MIN, true), vec![buy]);
    assert_eq!(fills(short, Q, tape, MIN, false), vec![buy, (-1, 95.0, T + 50 * MIN, 2)]);
}
