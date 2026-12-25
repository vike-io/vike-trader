//! `OrderBrokerSimulator::submit_stop_reduce` — the backtest twin of `LiveBrokerState::submit_stop_reduce`: a stop that
//! may only REDUCE the position it meets.
//!
//! What each test pins:
//!
//! - a flat book, or a position on the order's own side, REFUSES the verb at once, in the live core's
//!   own words (`OrderBrokerSimulator::dropped`), and nothing ever rests;
//! - over a position it rests, is capped to that position and closes it (it never exceeds it);
//! - the case the verb exists for: the position is closed ANOTHER way while the stop rests, and the stop
//!   that fires afterwards drops in words instead of OPENING a new position (the plain `submit_stop`
//!   beside it does open one, which is the defect);
//! - the room is `vike_fills::fill_resolution::reduce_only_room`'s, the one law the live core and the paper book
//!   read: a DUST position (at or under `POSITION_TOLERANCE`) is flat to it, at the submit of a stop, at the
//!   submit of an order list's reduce-only leg and at the fill (`reduce_only_at_fill`). Only the shared-cash lane
//!   has no dust guard on an order's size, so a dust entry fills there and leaves a dust position.

use vike_marketdata::Bar;
use vike_model::{Fill, InBarRules, OrderType, Strategy};
use vike_simulator::{OrderBrokerSimulator, StrategyEngine, StrategyEngineConfig};

use crate::oco_law::exit;

const SYM: &str = "TEST";
/// The live core's words for a reduce-only stop that meets no position on its side
/// (`vike-core`'s `core_held_fire_quantity`), which `OrderBrokerSimulator::dropped` carries as the reason.
const REFUSED: &str = "reduce-only: there is no position on its side to reduce";

fn bar(ts: i64, o: f64, h: f64, l: f64, c: f64) -> Bar {
    vike_simulator::test_support::bar(ts, o, h, l, c, 100.0)
}

fn params() -> StrategyEngineConfig {
    StrategyEngineConfig { cash: 100_000.0, ..StrategyEngineConfig::default() }
}

/// One scripted action at one bar index.
#[derive(Clone, Copy)]
enum Act {
    /// a market order of `side`/`size`
    Enter(i32, f64),
    /// a reduce-only stop (`OrderBrokerSimulator::submit_stop_reduce`)
    StopReduce(i32, f64, f64),
    /// the PLAIN stop verb, for the contrast
    StopPlain(i32, f64, f64),
    /// close the whole position with a market order
    Close,
    /// an OCO pair of reduce-only exits of a long: a sell stop at 95 and a sell limit at 110, each of `size`
    OcoExits(f64),
}

/// Plays `script` (bar index, action) in order and collects fills.
struct Scripted {
    script: Vec<(usize, Act)>,
    fills: Vec<Fill>,
}

impl Strategy<OrderBrokerSimulator> for Scripted {
    fn on_bar(&mut self, ctx: &mut OrderBrokerSimulator, _bar: &Bar) {
        for (at, act) in self.script.clone() {
            if at != ctx.index {
                continue;
            }
            match act {
                Act::Enter(side, size) => ctx.submit(SYM, side, size, 0.0, true, None),
                Act::StopReduce(side, size, trigger) => {
                    ctx.submit_stop_reduce(SYM, side, size, trigger)
                }
                Act::StopPlain(side, size, trigger) => {
                    ctx.submit_stop(SYM, side, size, trigger, 0.0, true)
                }
                Act::Close => ctx.submit_close(SYM),
                Act::OcoExits(size) => {
                    let stop = exit(size, OrderType::Stop, None, Some(95.0));
                    let target = exit(size, OrderType::Limit, Some(110.0), None);
                    ctx.submit_oco(SYM, stop, target);
                }
            }
        }
    }
    fn on_fill(&mut self, _context: &mut OrderBrokerSimulator, fill: &Fill) {
        self.fills.push(fill.clone());
    }
}

/// Flat until bar 2 (which crosses 95), then a calm one: nothing here may open a position.
fn crossing_bars() -> Vec<Bar> {
    vec![
        bar(1_000, 100.0, 101.0, 99.0, 100.0),
        bar(2_000, 100.0, 101.0, 99.0, 100.0),
        bar(3_000, 98.0, 99.0, 90.0, 92.0), // crosses a 95 sell stop
        bar(4_000, 92.0, 93.0, 91.0, 92.0),
    ]
}

/// Calm until bar 3, which crosses 95: a market close submitted on bar 1 has filled (bar 2's open)
/// before the crossing arrives.
fn late_crossing_bars() -> Vec<Bar> {
    vec![
        bar(1_000, 100.0, 101.0, 99.0, 100.0),
        bar(2_000, 100.0, 101.0, 99.0, 100.0),
        bar(3_000, 100.0, 101.0, 99.0, 100.0),
        bar(4_000, 98.0, 99.0, 90.0, 92.0), // crosses a 95 sell stop, position already flat
        bar(5_000, 92.0, 93.0, 91.0, 92.0),
    ]
}

fn run(script: Vec<(usize, Act)>, bars: Vec<Bar>) -> StrategyEngine<Scripted> {
    run_with(script, bars, params())
}

fn run_with(
    script: Vec<(usize, Act)>,
    bars: Vec<Bar>,
    params: StrategyEngineConfig,
) -> StrategyEngine<Scripted> {
    let mut engine = StrategyEngine::new(
        vec![(SYM.into(), bars)],
        Scripted { script, fills: Vec::new() },
        params,
    );
    engine.run();
    engine
}

fn refusals(engine: &StrategyEngine<Scripted>) -> Vec<(String, f64)> {
    engine
        .core
        .dropped
        .iter()
        .filter(|d| crate::said(&d.reason) == REFUSED)
        .map(|d| (d.symbol.clone(), d.size))
        .collect()
}

#[test]
fn a_reduce_only_stop_on_a_flat_book_is_refused_in_words_and_never_opens_anything() {
    let engine = run(vec![(0, Act::StopReduce(-1, 1.0, 95.0))], crossing_bars());

    assert_eq!(
        refusals(&engine),
        vec![(SYM.to_string(), 1.0)],
        "refused at the submit, in the core's words"
    );
    assert!(
        engine.strategy.fills.is_empty(),
        "the 95 crossing on bar 2 fills nothing: {:?}",
        engine.strategy.fills
    );
    assert_eq!(engine.core.position_of(SYM).size, 0.0, "no position was opened");
}

#[test]
fn a_reduce_only_stop_on_the_positions_own_side_is_refused_too() {
    // long 1 (entered bar 0, filled at bar 1's open), then a reduce-only BUY stop: it would ADD.
    let engine = run(
        vec![(0, Act::Enter(1, 1.0)), (1, Act::StopReduce(1, 1.0, 105.0))],
        vec![
            bar(1_000, 100.0, 100.0, 100.0, 100.0),
            bar(2_000, 100.0, 100.0, 100.0, 100.0),
            bar(3_000, 104.0, 108.0, 103.0, 107.0), // would fill a 105 buy stop
        ],
    );

    assert_eq!(refusals(&engine).len(), 1, "refused: {:?}", engine.core.dropped);
    assert_eq!(
        engine.strategy.fills.len(),
        1,
        "only the entry filled: {:?}",
        engine.strategy.fills
    );
    assert_eq!(engine.core.position_of(SYM).size, 1.0, "the position did not grow");
}

#[test]
fn over_a_position_it_rests_is_capped_to_it_and_closes_it() {
    // long 1; a reduce-only sell stop for 5 at 95 is capped to the 1 held, and the bar that crosses it closes.
    let engine =
        run(vec![(0, Act::Enter(1, 1.0)), (1, Act::StopReduce(-1, 5.0, 95.0))], crossing_bars());

    let fills = &engine.strategy.fills;
    assert_eq!(fills.len(), 2, "entry + the stop: {fills:?}");
    assert_eq!(
        (fills[1].side, fills[1].size),
        (-1, 1.0),
        "capped to the position, not the 5 asked"
    );
    assert!(fills[1].price <= 95.0, "filled at the crossing: {}", fills[1].price);
    assert_eq!(engine.core.position_of(SYM).size, 0.0, "flat, not short");
    assert!(refusals(&engine).is_empty(), "nothing was refused: {:?}", engine.core.dropped);
}

#[test]
fn a_stop_that_fires_after_the_position_was_closed_another_way_drops_instead_of_opening_one() {
    // long 1; bar 1: the reduce-only stop rests AND the strategy closes by market (fills at bar 2's open, no
    // crossing); bar 3 crosses 95 with the position already flat.
    let script = |stop: Act| vec![(0, Act::Enter(1, 1.0)), (1, stop), (1, Act::Close)];

    let reduce = run(script(Act::StopReduce(-1, 1.0, 95.0)), late_crossing_bars());
    assert_eq!(reduce.core.position_of(SYM).size, 0.0, "still flat: the stop did not open a short");
    assert_eq!(
        reduce.strategy.fills.len(),
        2,
        "entry + the close only: {:?}",
        reduce.strategy.fills
    );
    assert_eq!(
        refusals(&reduce),
        vec![(SYM.to_string(), 1.0)],
        "and it said why: {:?}",
        reduce.core.dropped
    );

    // The contrast, and the defect: the PLAIN stop of the same terms opens a short.
    let plain = run(script(Act::StopPlain(-1, 1.0, 95.0)), late_crossing_bars());
    assert_eq!(
        plain.core.position_of(SYM).size,
        -1.0,
        "a plain stop fires onto the flat book and OPENS"
    );
}

/// A position under `vike_fills::fill_resolution::POSITION_TOLERANCE` (1e-12): dust.
const DUST: f64 = 5e-13;

/// Calm until bar 3, which crosses a 95 sell stop.
fn dust_bars() -> Vec<Bar> {
    vec![
        bar(1_000, 100.0, 101.0, 99.0, 100.0),
        bar(2_000, 100.0, 101.0, 99.0, 100.0),
        bar(3_000, 100.0, 101.0, 99.0, 100.0),
        bar(4_000, 98.0, 99.0, 90.0, 92.0),
        bar(5_000, 92.0, 93.0, 91.0, 92.0),
    ]
}

/// The shared-cash lane: the one fill lane with no dust guard on an order's SIZE (`bar_fills.rs`), so a market buy of
/// `DUST` on bar 0 fills at bar 1's open and leaves a dust position, which the trade fold never leaves by a reduce.
fn dust_params() -> StrategyEngineConfig {
    StrategyEngineConfig { cash_gate: true, ..params() }
}

/// The dust position is the premise: it was built, and is what the reduce-only order met.
fn assert_dust_entry(engine: &StrategyEngine<Scripted>) {
    let entry = engine.strategy.fills.first().expect("the dust entry filled");
    assert_eq!((entry.side, entry.size), (1, DUST), "{:?}", engine.strategy.fills);
}

#[test]
fn a_reduce_only_stop_over_a_dust_position_is_refused_as_over_a_flat_book() {
    // `reduce_only_room` (the live core's and the paper book's law): a position at or under 1e-12 has no room.
    let script = vec![(0, Act::Enter(1, DUST)), (1, Act::StopReduce(-1, 1.0, 95.0))];
    let engine = run_with(script, dust_bars(), dust_params());

    assert_dust_entry(&engine);
    assert_eq!(
        refusals(&engine),
        vec![(SYM.to_string(), 1.0)],
        "refused at the submit, not rested at a size of {DUST}: {:?}",
        engine.core.dropped
    );
    assert_eq!(
        engine.strategy.fills.len(),
        1,
        "the 95 crossing fills nothing: {:?}",
        engine.strategy.fills
    );
    assert_eq!(engine.core.position_of(SYM).size, DUST, "the dust stays, untouched");
}

#[test]
fn a_reduce_only_stop_judged_at_its_fill_finds_a_dust_position_flat() {
    // `InBarRules::reduce_only_at_fill`: nothing is judged at the submit, so the stop rests at its stated size and
    // the FILL asks the law, which says a dust position is flat.
    let p = StrategyEngineConfig {
        in_bar: InBarRules { reduce_only_at_fill: true, ..InBarRules::default() },
        ..dust_params()
    };
    let script = vec![(0, Act::Enter(1, DUST)), (1, Act::StopReduce(-1, 1.0, 95.0))];
    let engine = run_with(script, dust_bars(), p);

    assert_dust_entry(&engine);
    assert_eq!(
        refusals(&engine),
        vec![(SYM.to_string(), 1.0)],
        "dropped at the fill in the core's words: {:?}",
        engine.core.dropped
    );
    assert_eq!(engine.strategy.fills.len(), 1, "no fill of {DUST}: {:?}", engine.strategy.fills);
    assert_eq!(engine.core.position_of(SYM).size, DUST, "the dust stays, untouched");
}

#[test]
fn a_list_of_reduce_only_exits_over_a_dust_position_is_refused_whole() {
    let script = vec![(0, Act::Enter(1, DUST)), (1, Act::OcoExits(1.0))];
    let engine = run_with(script, dust_bars(), dust_params());

    assert_dust_entry(&engine);
    assert_eq!(
        refusals(&engine),
        vec![(SYM.to_string(), 1.0)],
        "the list is refused whole, in the core's words: {:?}",
        engine.core.dropped
    );
    assert!(engine.core.pending_of(SYM).is_empty(), "no leg rests at a size of {DUST}");
}
