//! `OrderBrokerSimulator::submit_trailing_activated`: a trailing stop that waits for a price level, then trails,
//! with both able to fall in one bar (`OrderBrokerSimulator::fill_price_for`, `trailing_path_fill`).
//!
//! The long cases below rest a sell with the level at 110 and a trail of 5, over a position entered at
//! 100, on hand-computed bars walked open, nearer extreme, farther extreme, close. What each test pins:
//!
//! - before the level nothing fires, however far the price falls;
//! - activation and the stop in one bar, whichever extreme comes first;
//! - a bar that activates and closes above the stop keeps trailing into the next;
//! - a gap through the level trails from the open, not from the level;
//! - a gap through the stop fills at the open;
//! - a live order ratchets along the path inside a bar, which the plain law cannot;
//! - a mark already past the level at the submit activates at once, from that mark;
//! - a trail placed on a protective stop's fill, judged on that same bar, starts from the mark, never from that
//!   bar's close;
//! - the buy side mirrors all of it;
//! - the sub-bar, cash-gated and tick lanes agree;
//! - `OrderBrokerSimulator::submit_trailing` carries no level and stays the frozen law, bit for bit;
//! - the live core's emulator (`vike_core::ConditionalArms`) exits on the same bar at the same price, a percent
//!   trail too: one walk on both sides (backtest = live);
//! - so does that emulator across a crash, its terms walked over the window's stored bars at the restore;
//! - on ticks, the live core judges no bar its ticks judged, as the tick run judges no bar.

use vike_marketdata::{Bar, TickQuote};
use vike_model::{Fill, OrderKind, OrderResting, OrderType, Strategy, order_fill_price};
use vike_simulator::{FillModelKind, OrderBrokerSimulator, StrategyEngine, StrategyEngineConfig};

const SYM: &str = "TEST";
const TRAIL: f64 = 5.0;
const LEVEL: f64 = 110.0;

fn bar(ts: i64, o: f64, h: f64, l: f64, c: f64) -> Bar {
    vike_simulator::test_support::bar(ts, o, h, l, c, 100.0)
}

fn params() -> StrategyEngineConfig {
    StrategyEngineConfig { cash: 100_000.0, ..StrategyEngineConfig::default() }
}

#[derive(Clone, Copy)]
enum Act {
    Enter(i32),
    /// the activated verb: `(side, trail, level)`
    Activated(i32, f64, f64),
    /// the plain verb: `(side, trail)`
    Plain(i32, f64),
    /// the percent verb's trailing stop: `(side, percent, level)`
    Percent(i32, f64, f64),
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
                Act::Enter(side) => ctx.submit(SYM, side, 1.0, 0.0, true, None),
                Act::Activated(side, trail, level) => {
                    ctx.submit_trailing_activated(SYM, side, 1.0, trail, level, 0.0, true)
                }
                Act::Plain(side, trail) => ctx.submit_trailing(SYM, side, 1.0, trail, 0.0, true),
                Act::Percent(side, pct, level) => {
                    let kind = OrderType::Trailing;
                    ctx.submit_trailing_percent(
                        SYM,
                        kind,
                        side,
                        1.0,
                        pct,
                        Some(level),
                        None,
                        0.0,
                        true,
                    )
                }
            }
        }
    }
    fn on_fill(&mut self, _context: &mut OrderBrokerSimulator, fill: &Fill) {
        self.fills.push(fill.clone());
    }
}

fn run(
    script: Vec<(usize, Act)>,
    bars: Vec<Bar>,
    p: StrategyEngineConfig,
) -> StrategyEngine<Scripted> {
    let strat = Scripted { script, fills: Vec::new() };
    let mut engine = StrategyEngine::new(vec![(SYM.into(), bars)], strat, p);
    engine.run();
    engine
}

/// `then` as bars stamped 3 000, 4 000, ... after the two flat bars at 100 (entry at the second's open).
fn after_entry(then: &[(f64, f64, f64, f64)]) -> Vec<Bar> {
    let mut bars =
        vec![bar(1_000, 100.0, 100.0, 100.0, 100.0), bar(2_000, 100.0, 100.0, 100.0, 100.0)];
    for (i, &(o, h, l, c)) in then.iter().enumerate() {
        bars.push(bar(3_000 + 1_000 * i as i64, o, h, l, c));
    }
    bars
}

/// A long entered on bar 0 (fills at bar 1's open), the activated sell rested on bar 1.
fn long_then_exit() -> Vec<(usize, Act)> {
    vec![(0, Act::Enter(1)), (1, Act::Activated(-1, TRAIL, LEVEL))]
}

/// The exit's `(side, price, ts)`, or `None` when only the entry filled.
fn exit(engine: &StrategyEngine<Scripted>) -> Option<(i32, f64, i64)> {
    let fills = &engine.strategy.fills;
    assert!(fills.len() <= 2, "one exit at most: {fills:?}");
    fills.get(1).map(|f| (f.side, f.price, f.timestamp))
}

fn long_exit_over(then: &[(f64, f64, f64, f64)]) -> Option<(i32, f64, i64)> {
    exit(&run(long_then_exit(), after_entry(then), params()))
}

#[test]
fn before_the_level_nothing_fires_however_far_the_price_falls() {
    // A plain trailing stop would fire here: 100 - 5 = 95 is well above the low.
    let engine = run(long_then_exit(), after_entry(&[(100.0, 105.0, 80.0, 90.0)]), params());
    assert_eq!(exit(&engine), None);
    let resting = engine.core.pending_of(SYM);
    assert_eq!(resting.len(), 1, "it still rests");
    assert_eq!(resting[0].extreme, None, "not activated");
}

#[test]
fn activation_and_stop_in_one_bar_with_the_high_first() {
    // 108 -> 112 (active, extreme 112) -> 100 (through 107) -> 101.
    assert_eq!(long_exit_over(&[(108.0, 112.0, 100.0, 101.0)]), Some((-1, 107.0, 3_000)));
}

#[test]
fn activation_and_stop_in_one_bar_with_the_low_first() {
    // 100 -> 99 (not active) -> 112 (active, extreme 112) -> close 100 (through 107).
    assert_eq!(long_exit_over(&[(100.0, 112.0, 99.0, 100.0)]), Some((-1, 107.0, 3_000)));
}

#[test]
fn a_bar_that_activates_and_closes_above_the_stop_keeps_trailing_into_the_next() {
    // Bar 1: extreme 112, close 110 stays above 107. Bar 2: 109 -> 109 -> 100 (through 107).
    assert_eq!(
        long_exit_over(&[(100.0, 112.0, 99.0, 110.0), (109.0, 109.0, 100.0, 101.0)]),
        Some((-1, 107.0, 4_000))
    );
}

#[test]
fn a_gap_through_the_level_trails_from_the_open_not_the_level() {
    // Opens at 115, past 110: extreme 115 at once, so the stop is at 110, not at 105.
    assert_eq!(long_exit_over(&[(115.0, 115.0, 100.0, 101.0)]), Some((-1, 110.0, 3_000)));
    // Over two bars: 115 -> 116 -> 112 -> 113 holds a stop at 111; the next bar reaches 110.
    assert_eq!(
        long_exit_over(&[(115.0, 116.0, 112.0, 113.0), (112.0, 112.0, 110.0, 110.5)]),
        Some((-1, 111.0, 4_000))
    );
}

#[test]
fn a_gap_through_the_stop_fills_at_the_open() {
    // Extreme 112, stop 107; the next bar opens at 100, below it.
    assert_eq!(
        long_exit_over(&[(100.0, 112.0, 99.0, 110.0), (100.0, 101.0, 95.0, 96.0)]),
        Some((-1, 100.0, 4_000))
    );
}

#[test]
fn a_live_order_ratchets_along_the_path_inside_a_bar() {
    // Extreme 112. Next bar 118 -> 120 -> 112: the stop rises to 115 on the way up, and is hit coming
    // down. The plain law would test only the prior 107, against the low 112, and not fire.
    assert_eq!(
        long_exit_over(&[(100.0, 112.0, 99.0, 110.0), (118.0, 120.0, 112.0, 113.0)]),
        Some((-1, 115.0, 4_000))
    );
}

#[test]
fn a_mark_already_past_the_level_activates_at_the_submit_from_that_mark() {
    // Bar 1 closes at 112, past the level, so the order is live with extreme 112 before the next bar,
    // which never reaches 110 and fires the stop at 107. Unactivated it would rest untouched.
    let bars = vec![
        bar(1_000, 100.0, 100.0, 100.0, 100.0),
        bar(2_000, 100.0, 112.0, 100.0, 112.0),
        bar(3_000, 109.0, 109.0, 100.0, 101.0),
    ];
    assert_eq!(exit(&run(long_then_exit(), bars, params())), Some((-1, 107.0, 3_000)));
}

/// A long entered on bar 0 under a protective stop at 97; the hook of the stop's fill rests a plain buy trail of 1.
struct StopThenTrail {
    fills: Vec<Fill>,
}

impl Strategy<OrderBrokerSimulator> for StopThenTrail {
    fn on_bar(&mut self, ctx: &mut OrderBrokerSimulator, _bar: &Bar) {
        if ctx.index == 0 {
            ctx.submit(SYM, 1, 1.0, 0.0, true, Some(97.0));
        }
    }
    fn on_fill(&mut self, ctx: &mut OrderBrokerSimulator, fill: &Fill) {
        if fill.side < 0 {
            ctx.submit_trailing(SYM, 1, 1.0, 1.0, 0.0, true);
        }
        self.fills.push(fill.clone());
    }
}

/// **A trail an EARLY fill's hook places sees nothing of the bar it is judged on.** The protective stop fires at
/// bar 2's head (97, before the bar's order pass), and the trail its hook rests is judged on bar 2 itself, so it
/// starts from the mark, bar 1's close (100): its trigger 101 is above bar 2's high, and it fires on bar 3 at 95,
/// 1 above bar 2's low. Started from bar 2's close (95), a price only that bar's end reaches, it would fire on bar 2
/// at its open, 100: a look-ahead (`OrderBrokerSimulator::seed_trailing`).
#[test]
fn a_trail_placed_on_a_protective_stops_fill_sees_no_close() {
    let bars = after_entry(&[(100.0, 100.5, 94.0, 95.0), (95.0, 95.0, 95.0, 95.0)]);
    let strat = StopThenTrail { fills: Vec::new() };
    let mut engine = StrategyEngine::new(vec![(SYM.into(), bars)], strat, params());
    engine.run();
    let fills: Vec<_> =
        engine.strategy.fills.iter().map(|f| (f.side, f.price, f.timestamp)).collect();
    assert_eq!(fills, [(1, 100.0, 2_000), (-1, 97.0, 3_000), (1, 95.0, 4_000)]);
}

/// A short entered on bar 0, the activated buy rested on bar 1: level 90, trail 5.
fn short_exit_over(then: &[(f64, f64, f64, f64)]) -> Option<(i32, f64, i64)> {
    let script = vec![(0, Act::Enter(-1)), (1, Act::Activated(1, TRAIL, 90.0))];
    exit(&run(script, after_entry(then), params()))
}

#[test]
fn the_buy_side_mirrors_it() {
    // Before the level: a rally does nothing.
    assert_eq!(short_exit_over(&[(100.0, 120.0, 95.0, 110.0)]), None);
    // One bar: 92 -> 88 (active, extreme 88) -> 100 (through 93).
    assert_eq!(short_exit_over(&[(92.0, 100.0, 88.0, 99.0)]), Some((1, 93.0, 3_000)));
    // A gap through the level trails from the open: 85 -> 85 -> 92 (through 90).
    assert_eq!(short_exit_over(&[(85.0, 92.0, 85.0, 91.0)]), Some((1, 90.0, 3_000)));
    // A gap through the stop fills at the open: extreme 88, stop 93, next bar opens at 100.
    assert_eq!(
        short_exit_over(&[(92.0, 92.0, 88.0, 89.0), (100.0, 101.0, 99.0, 100.0)]),
        Some((1, 100.0, 4_000))
    );
}

/// The live core's emulator (`vike_core::ConditionalArms`, the book that holds a trailing exit a venue's row
/// refuses) holding the arm `act` rests, its bar check run on each of `bars` as the core's moment fold runs it on a
/// closed bar: the first fire's `(side, trigger price, ts, qty)`.
fn emulator_exit(act: Act, bars: &[Bar]) -> Option<(i32, f64, i64, f64)> {
    let (side, trail, trail_percent, level) = match act {
        Act::Activated(side, trail, level) => (side, Some(trail), None, level),
        Act::Percent(side, pct, level) => (side, None, Some(pct), level),
        Act::Enter(_) | Act::Plain(..) => unreachable!("an activated exit"),
    };
    let order = OrderResting {
        trail,
        trail_percent,
        activation: Some(level),
        ..OrderResting::new(OrderKind::Trailing, side, 1.0)
    };
    let arm = vike_core::emulator::OrderEmulationArm::of(order, None).expect("a holdable arm");
    let mut book = vike_core::ConditionalArms::new();
    assert!(book.add(vike_order_sessions::test_support::key("trail-parity"), arm));
    bars.iter().find_map(|b| {
        let fired = book.check_bar(b, None);
        fired.first().map(|f| (f.side, f.trigger_price, b.timestamp, f.qty))
    })
}

/// **The live core's emulator exits where the simulator does** (backtest = live): every bar case above, and a
/// percent trail, through the simulator and through the live core's book holding the same arm (rested on bar 1, so
/// first judged on bar 2), gives ONE exit on the same bar, at the same price, for the same size, or none on either
/// side. The bar that activates the arm can fire it on both, and an armed one ratchets along the bar's path on both.
#[test]
fn the_live_emulator_exits_on_the_bar_and_at_the_price_the_simulator_does() {
    let sell = Act::Activated(-1, TRAIL, LEVEL);
    let buy = Act::Activated(1, TRAIL, 90.0);
    type Ohlc = (f64, f64, f64, f64);
    #[rustfmt::skip]
    let cases: [(&str, Act, &[Ohlc]); 13] = [
        ("before the level", sell, &[(100.0, 105.0, 80.0, 90.0)]),
        ("activated and fired in one bar, the high first", sell, &[(108.0, 112.0, 100.0, 101.0)]),
        ("activated and fired in one bar, the low first", sell, &[(100.0, 112.0, 99.0, 100.0)]),
        ("activated, fired on the next bar", sell, &[(100.0, 112.0, 99.0, 110.0), (109.0, 109.0, 100.0, 101.0)]),
        ("a gap through the level", sell, &[(115.0, 115.0, 100.0, 101.0)]),
        ("a gap through the level, then the stop", sell, &[(115.0, 116.0, 112.0, 113.0), (112.0, 112.0, 110.0, 110.5)]),
        ("a gap through the stop", sell, &[(100.0, 112.0, 99.0, 110.0), (100.0, 101.0, 95.0, 96.0)]),
        ("a ratchet along the path inside a bar", sell, &[(100.0, 112.0, 99.0, 110.0), (118.0, 120.0, 112.0, 113.0)]),
        ("buy, before the level", buy, &[(100.0, 120.0, 95.0, 110.0)]),
        ("buy, activated and fired in one bar", buy, &[(92.0, 100.0, 88.0, 99.0)]),
        ("buy, a gap through the level", buy, &[(85.0, 92.0, 85.0, 91.0)]),
        ("buy, a gap through the stop", buy, &[(92.0, 92.0, 88.0, 89.0), (100.0, 101.0, 99.0, 100.0)]),
        // 108 -> 112 (active, extreme 112) -> 100, through 112 less 5 % of it, 106.4
        ("a percent trail activated and fired in one bar", Act::Percent(-1, 5.0, LEVEL), &[(108.0, 112.0, 100.0, 101.0)]),
    ];
    for (case, exit_act, then) in cases {
        let (Act::Activated(side, ..) | Act::Percent(side, ..)) = exit_act else {
            unreachable!("an activated exit")
        };
        let bars = after_entry(then);
        let engine = run(vec![(0, Act::Enter(-side)), (1, exit_act)], bars.clone(), params());
        let fills = &engine.strategy.fills;
        assert!(fills.len() <= 2, "{case}: one exit at most: {fills:?}");
        let backtest = fills.get(1).map(|f| (f.side, f.price, f.timestamp, f.size));
        assert_eq!(emulator_exit(exit_act, &bars[2..]), backtest, "{case}");
    }
}

#[test]
fn the_sub_bar_and_cash_gated_lanes_agree() {
    let coarse = (108.0, 112.0, 100.0, 101.0);
    let tape = StrategyEngineConfig {
        // the same bar as its path: one price, then one leg per sub-bar
        granular_by_symbol: vec![(
            SYM.into(),
            vec![
                bar(3_000, 108.0, 108.0, 108.0, 108.0),
                bar(3_001, 108.0, 112.0, 108.0, 112.0),
                bar(3_002, 112.0, 112.0, 100.0, 100.0),
                bar(3_003, 100.0, 101.0, 100.0, 101.0),
            ],
        )],
        ..params()
    };
    let walked = run(long_then_exit(), after_entry(&[coarse]), tape);
    assert_eq!(exit(&walked), Some((-1, 107.0, 3_002)));

    let gated = StrategyEngineConfig { cash_gate: true, ..params() };
    let engine = run(long_then_exit(), after_entry(&[coarse]), gated);
    assert_eq!(exit(&engine), Some((-1, 107.0, 3_000)));
}

/// The live core's book holding `act`'s arm (rested on bar 1, as [`emulator_exit`]'s) across a CRASH: it judges `pre`;
/// the journal keeps its terms as they stood then (its `Snapshot`); the window's bars reach only the store, and the
/// restore walks the terms over them (`vike_core::replay::RestoreReport::walked_arm`); the restarted core judges
/// `after`. The first fire's `(side, trigger price, ts, qty)`.
fn restored_exit(
    act: Act,
    pre: &[Bar],
    window: &[Bar],
    after: &[Bar],
) -> Option<(i32, f64, i64, f64)> {
    let order = match act {
        Act::Activated(side, trail, level) => OrderResting {
            trail: Some(trail),
            activation: Some(level),
            ..OrderResting::new(OrderKind::Trailing, side, 1.0)
        },
        // the plain verb's extreme is the mark at the submit: bar 1's close
        Act::Plain(side, trail) => OrderResting {
            trail: Some(trail),
            extreme: Some(100.0),
            ..OrderResting::new(OrderKind::Trailing, side, 1.0)
        },
        Act::Enter(_) | Act::Percent(..) => unreachable!("a trailing exit"),
    };
    let key = vike_order_sessions::test_support::key("trail-restore");
    let judge = |book: &mut vike_core::ConditionalArms, bars: &[Bar]| {
        bars.iter().find_map(|b| {
            let fired = book.check_bar(b, None);
            fired.first().map(|f| (f.side, f.trigger_price, b.timestamp, f.qty))
        })
    };
    let mut book = vike_core::ConditionalArms::new();
    assert!(
        book.add(key, vike_core::emulator::OrderEmulationArm::of(order, None).expect("holdable"))
    );
    if let Some(exit) = judge(&mut book, pre) {
        return Some(exit);
    }
    let snapped = book.iter().next().map(|(_, a)| a.clone()).expect("it rests");
    let (walked, _) = vike_core::replay::RestoreReport::walked_arm(&snapped, window);
    let mut restarted = vike_core::ConditionalArms::new();
    assert!(restarted.add(key, walked));
    judge(&mut restarted, after)
}

/// **A crash and the restore walk leave the exit where the backtest has it** (R28–R30, decision 0127's amendment of
/// 2026-12-09): an activation the window reached, a ratchet the window made (an activated arm, and the plain verb's),
/// and a quiet window. Each case's bars after the entry are `pre` (judged before the crash), `window` (the crash and
/// the downtime: only the store holds them) and `after`; the simulator runs them all. One exit on both sides, on the
/// same bar, at the same price, for the same size. (A window that crossed the stop is the backtest's exit inside the
/// window, which the walk itself never fires: the restarted core fires the arm at its first live price, wherever that
/// price is: `vike-core`'s `a_window_that_crossed_the_stop_fires_it_at_the_first_live_price_wherever_it_is`.)
#[test]
#[rustfmt::skip]
fn a_crash_and_the_restore_walk_leave_the_exit_where_the_backtest_has_it() {
    let sell = Act::Activated(-1, TRAIL, LEVEL);
    let plain = Act::Plain(-1, TRAIL);
    // one call per case, not a typed table: the table's type is over clippy's `type_complexity` bar
    // waiting for 110 at the crash; the window reaches 112 (a stop at 107), the restart falls through it
    exits_alike("an activation in the window", sell,
        &[(100.0, 105.0, 99.0, 104.0)], &[(108.0, 112.0, 108.0, 111.0)], &[(111.0, 111.0, 100.0, 101.0)]);
    // active at 112 at the crash; the window runs to 120 (a stop at 115), the restart falls through it
    exits_alike("a ratchet in the window", sell,
        &[(108.0, 112.0, 108.0, 111.0)], &[(111.0, 120.0, 111.0, 119.0)], &[(119.0, 119.0, 110.0, 111.0)]);
    // the plain law: 103 at the crash, 110 in the window (a stop at 105), the restart falls through it
    exits_alike("the plain verb's ratchet in the window", plain,
        &[(100.0, 103.0, 100.0, 102.0)], &[(102.0, 110.0, 102.0, 109.0)], &[(109.0, 109.0, 104.0, 105.0)]);
    exits_alike("a quiet window", sell,
        &[(100.0, 105.0, 99.0, 104.0)], &[(104.0, 106.0, 103.0, 105.0)],
        &[(105.0, 112.0, 105.0, 111.0), (111.0, 111.0, 100.0, 101.0)]);
}

/// One case of the test above: the simulator over `pre`, `window` and `after`, against the live emulator across a
/// crash after `pre` and the walk over `window`.
fn exits_alike(
    case: &str,
    exit_act: Act,
    pre: &[(f64, f64, f64, f64)],
    window: &[(f64, f64, f64, f64)],
    after: &[(f64, f64, f64, f64)],
) {
    let then: Vec<_> = pre.iter().chain(window).chain(after).copied().collect();
    let bars = after_entry(&then);
    let engine = run(vec![(0, Act::Enter(1)), (1, exit_act)], bars.clone(), params());
    let fills = &engine.strategy.fills;
    assert!(fills.len() <= 2, "{case}: one exit at most: {fills:?}");
    let backtest = fills.get(1).map(|f| (f.side, f.price, f.timestamp, f.size));
    assert!(backtest.is_some(), "{case}: the backtest exits after the restart");
    let (pre_bars, rest) = bars[2..].split_at(pre.len());
    let (window_bars, after_bars) = rest.split_at(window.len());
    assert_eq!(restored_exit(exit_act, pre_bars, window_bars, after_bars), backtest, "{case}");
}

/// On the first quote: the activated sell, level 110, trail 5.
struct TickArm {
    armed: bool,
    fills: Vec<Fill>,
}

impl Strategy<OrderBrokerSimulator> for TickArm {
    fn on_tick_quote(&mut self, ctx: &mut OrderBrokerSimulator, _q: &TickQuote) {
        if !self.armed {
            self.armed = true;
            ctx.submit_trailing_activated(SYM, -1, 1.0, TRAIL, LEVEL, 0.0, true);
        }
    }
    fn on_fill(&mut self, _context: &mut OrderBrokerSimulator, fill: &Fill) {
        self.fills.push(fill.clone());
    }
}

#[test]
fn the_tick_lane_activates_and_trails_on_the_bid_and_fills_at_it() {
    // bid 111 activates with extreme 111 (the mid 111.5 would put the stop at 106.5), bid 106.2 holds
    // above the stop at 106, and bid 105 fires at the bid, the tick tier's own price.
    let quote = |ts, bid, ask| vike_simulator::test_support::quote(SYM, ts, bid, ask, 1.0, 1.0);
    let ticks = vec![(
        SYM.to_string(),
        vec![
            quote(1_000, 108.0, 109.0),
            quote(2_000, 111.0, 112.0),
            quote(3_000, 106.2, 107.2),
            quote(4_000, 105.0, 106.0),
        ],
    )];
    let p = StrategyEngineConfig { fill_model: FillModelKind::Tick, ..params() };
    let strat = TickArm { armed: false, fills: Vec::new() };
    let mut engine = StrategyEngine::new(vec![(SYM.into(), Vec::new())], strat, p);
    engine.run_ticks(&ticks);
    let fills = &engine.strategy.fills;
    assert_eq!(fills.len(), 1, "{fills:?}");
    assert_eq!((fills[0].side, fills[0].price, fills[0].timestamp), (-1, 105.0, 4_000));
}

/// **The live core does not judge again a bar its ticks judged, as the tick run judges no bar** (decision 0285's "A
/// bar the quotes already covered judges no order"). The activated sell (level 110, trail 5) through the simulator's
/// tick run on the bids 108 (it rests), 100, 112 (activated, the stop 107), 111 and 106.5: one exit, at the 106.5
/// bid. The live core's book holds the same arm from the first quote on, judges each later quote and, before the
/// last one, the bar those quotes form (108, 112, 100, 111), whose assumed path (108, 112, 100) would fire it at 107,
/// an order of prices its ticks contradicted. It exits where the tick run does.
#[test]
fn the_live_emulator_judges_a_bar_its_ticks_covered_as_the_tick_run_does() {
    let bids = [108.0, 100.0, 112.0, 111.0, 106.5];
    let at = |i: usize| 1_000 * (i as i64 + 1);
    let quotes: Vec<_> = bids
        .iter()
        .enumerate()
        .map(|(i, &bid)| vike_simulator::test_support::quote(SYM, at(i), bid, bid + 1.0, 1.0, 1.0))
        .collect();
    let p = StrategyEngineConfig { fill_model: FillModelKind::Tick, ..params() };
    let strat = TickArm { armed: false, fills: Vec::new() };
    let mut engine = StrategyEngine::new(vec![(SYM.into(), Vec::new())], strat, p);
    engine.run_ticks(&[(SYM.to_string(), quotes)]);
    let fills = &engine.strategy.fills;
    assert_eq!(fills.len(), 1, "{fills:?}");
    let backtest = (fills[0].side, fills[0].price, fills[0].timestamp);

    let order = OrderResting {
        trail: Some(TRAIL),
        activation: Some(LEVEL),
        ..OrderResting::new(OrderKind::Trailing, -1, 1.0)
    };
    let arm = vike_core::emulator::OrderEmulationArm::of(order, None).expect("a holdable arm");
    let mut book = vike_core::ConditionalArms::new();
    assert!(book.add(vike_order_sessions::test_support::key("ticks-then-bar"), arm));
    let mut live = None;
    for (i, &bid) in bids.iter().enumerate().skip(1) {
        if i == bids.len() - 1 {
            let fired = book.check_bar(&bar(at(0), 108.0, 112.0, 100.0, 111.0), None);
            assert!(fired.is_empty(), "the bar its ticks judged: {fired:?}");
        }
        if let Some(f) = book.check_quote(bid, bid + 1.0, at(i)).first() {
            live = Some((f.side, f.trigger_price, at(i)));
            break;
        }
    }
    assert_eq!(live, Some(backtest));
}

#[test]
fn the_plain_verb_carries_no_level_and_stays_the_frozen_law() {
    let script = vec![(0, Act::Enter(1)), (1, Act::Plain(-1, TRAIL))];

    let resting = run(script.clone(), after_entry(&[]), params());
    let o = &resting.core.pending_of(SYM)[0];
    assert_eq!((o.price, o.extreme), (None, Some(100.0)), "no level, trailing from the mark");

    // The bars the activated order stops on at 107 in one bar: the plain law trails from 100 and
    // fires a bar later, at that bar's open. The oracle walked by hand is the frozen law itself.
    let then = [(108.0, 112.0, 100.0, 101.0), (101.0, 102.0, 90.0, 91.0)];
    let engine = run(script, after_entry(&then), params());
    let mut oracle = OrderResting::new(OrderKind::Trailing, -1, 1.0);
    oracle.trail = Some(TRAIL);
    oracle.extreme = Some(100.0);
    let first = bar(3_000, then[0].0, then[0].1, then[0].2, then[0].3);
    let second = bar(4_000, then[1].0, then[1].1, then[1].2, then[1].3);
    assert_eq!(order_fill_price(&mut oracle, &first), None);
    let want = order_fill_price(&mut oracle, &second).expect("fires");
    let fired = &engine.strategy.fills[1];
    assert_eq!((fired.side, fired.timestamp), (-1, 4_000));
    assert_eq!(fired.price.to_bits(), want.to_bits());
    assert_eq!(fired.price, 101.0);
}
