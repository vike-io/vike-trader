//! **The golden run**: everything the language sends, as which order (its handle `<label>#<id>`,
//! `tests/common/mod.rs`'s `Recorder`), and what its book shows the
//! rule, over one fixed price path, written as one text and compared BYTE FOR BYTE with
//! `tests/fixtures/golden_run.txt`. Seven runs of four rules reach every list the book judges each
//! bar: exits whose legs rest, are moved, fire and stay spent; a trail waiting for its entry; an exit
//! waiting for an entry still to come (`bound_exits`, percent levels); one with no level (dormant); a
//! group; a fill no order made; the fills-a-day cap's close; a second symbol; and a rule with no exit
//! at all. The exit rules run on the reference backtest's broker and on a live one (an order list).
//!
//! The venue is a script, the same every run, not a fill law: an order rests from the call that
//! sent it and fills whole (every third fill of more than one lot, half) at the first step's price
//! that reaches it; a reduce-only one only against a position it closes; an order list's legs rest
//! at once; a close at the bar's close fills there. Each order's end is told at the next step.
//!
//! ⚠ The fixture is written by a build of the language, never by hand: a run that differs writes
//! its text to `<target>/tmp/golden_run.actual.txt` and names the first line that differs. A change
//! to what the language sends changes the fixture in the same PR, and the PR says why.

#[allow(dead_code, clippy::allow_attributes)]
// a shared `tests/common` module: this suite uses part of it
mod common;

use std::fmt::Write as _;

use common::{BAR_MS, Call, Recorder, SYMBOL, Script, script};
use vike_model::OrderSide::{Long, Short};
use vike_model::events::CancelCause;
use vike_model::{
    Fill, FillMode, OrderEvent, OrderEventKind, OrderListLeg, OrderPlacement, OrderType, Strategy,
};
use vike_tactics::Part;
use vike_tactics::{RuleDefaults, RuleRun, Tactics, TacticsTrail};

vike_tactics::names!(G, Oco);

const GOLDEN: &str = include_str!("fixtures/golden_run.txt");
/// The second symbol of the two-symbol run.
const OTHER: &str = "Y";
/// The first step: the run crosses a UTC day at step 1 440, so the fills-a-day cap lifts inside it.
const FIRST: i64 = 1_400;
const STEPS: i64 = 80;
/// The steps at which the engine closes half of what is held with a fill no order made.
const COVERS: [i64; 2] = [1_437, 1_461];

/// When a resting order fills.
#[derive(Debug, Clone, Copy)]
enum Reach {
    Now,
    AtOrBelow(f64),
    AtOrAbove(f64),
    /// `by` behind the best price since `from` was reached (at once with none).
    Trail {
        by: f64,
        from: Option<f64>,
        best: Option<f64>,
    },
}

impl Reach {
    fn of(side: i32, order: OrderPlacement) -> Reach {
        let buy = side > 0;
        let level = |at: f64, below: bool| {
            if below { Reach::AtOrBelow(at) } else { Reach::AtOrAbove(at) }
        };
        match order {
            OrderPlacement::Market | OrderPlacement::Pegged { .. } => Reach::Now,
            OrderPlacement::Limit { price } | OrderPlacement::Iceberg { price, .. } => {
                level(price, buy)
            }
            OrderPlacement::Stop { trigger } | OrderPlacement::StopLimit { trigger, .. } => {
                level(trigger, !buy)
            }
            OrderPlacement::TakeProfit { trigger, .. } => level(trigger, buy),
            OrderPlacement::Trailing { trail, activation } => {
                Reach::Trail { by: trail, from: activation, best: None }
            }
        }
    }

    fn of_leg(leg: &OrderListLeg) -> Reach {
        let buy = leg.side > 0;
        let level = |at: Option<f64>, below: bool| match at {
            Some(at) if below => Reach::AtOrBelow(at),
            Some(at) => Reach::AtOrAbove(at),
            None => Reach::Now,
        };
        match leg.order_type {
            OrderType::Limit => level(leg.price, buy),
            OrderType::Stop | OrderType::StopLimit => level(leg.trigger_price, !buy),
            OrderType::TakeProfit => level(leg.trigger_price, buy),
            OrderType::Trailing | OrderType::TrailingLimit => {
                Reach::Trail { by: leg.trail.unwrap_or(0.0), from: leg.trigger_price, best: None }
            }
            _ => Reach::Now,
        }
    }

    /// Whether `p` fills an order of `side` waiting so; a trail moves its best first.
    fn hit(&mut self, side: i32, p: f64) -> bool {
        match self {
            Reach::Now => true,
            Reach::AtOrBelow(level) => p <= *level,
            Reach::AtOrAbove(level) => p >= *level,
            Reach::Trail { by, from, best } => {
                let (by, from, sell) = (*by, *from, side < 0);
                let reached = |f: f64| if sell { p >= f } else { p <= f };
                if best.is_none() && !from.is_none_or(reached) {
                    return false;
                }
                let b = match *best {
                    None => p,
                    Some(b) if sell => b.max(p),
                    Some(b) => b.min(p),
                };
                *best = Some(b);
                if sell { p <= b - by } else { p >= b + by }
            }
        }
    }
}

struct Resting {
    symbol: String,
    handle: String,
    side: i32,
    qty: f64,
    reach: Reach,
    reduce_only: bool,
    /// Fills at the close of the bar that sent it (`OrderBroker::place_at_close`).
    at_close: bool,
}

fn resting(
    symbol: &str,
    handle: String,
    side: i32,
    qty: f64,
    reach: Reach,
    reduce_only: bool,
) -> Resting {
    Resting { symbol: symbol.to_string(), handle, side, qty, reach, reduce_only, at_close: false }
}

/// One run: the rule, the recording broker, and the venue the script plays.
struct Golden {
    run: RuleRun<Script>,
    broker: Recorder,
    resting: Vec<Resting>,
    /// The orders that ended since the last step, told at the next one.
    ended: Vec<(String, OrderEventKind)>,
    fills: usize,
    out: String,
    /// How the fills made now are made: on the bar's walk, or at its close (stamped at the bar's end, as the engines
    /// stamp a close fill).
    mode: FillMode,
}

impl Golden {
    fn new(run: RuleRun<Script>, reference: bool) -> Golden {
        let universe = common::universe(&run);
        let mut broker = Recorder { mark: 100.0, reference, universe, ..Recorder::default() };
        broker.others.insert(OTHER.to_string(), 0.0);
        let (resting, ended, out) = (Vec::new(), Vec::new(), String::new());
        let mode = FillMode::NextOpen;
        Golden { run: run.tick(0.01), broker, resting, ended, fills: 0, out, mode }
    }

    /// What the language sent since the last read: written, and rested at the venue.
    fn heard(&mut self) {
        for call in std::mem::take(&mut self.broker.calls) {
            writeln!(self.out, "  {call:?}").unwrap();
            self.file(SYMBOL, call);
        }
    }

    fn file(&mut self, symbol: &str, call: Call) {
        match call {
            Call::Place { handle, side, qty, order, reduce_only } => {
                let reach = Reach::of(side, order);
                self.resting.push(resting(symbol, handle, side, qty, reach, reduce_only));
            }
            Call::Leg { handle, side, qty, order, .. } => {
                let reach = Reach::of(side, order);
                self.resting.push(resting(symbol, handle, side, qty, reach, true));
            }
            Call::AtClose { handle, side, qty, reduce_only } => {
                let order = resting(symbol, handle, side, qty, Reach::Now, reduce_only);
                self.resting.push(Resting { at_close: true, ..order });
            }
            Call::Group(legs) => {
                for (handle, leg) in legs {
                    let reach = Reach::of_leg(&leg);
                    self.resting.push(resting(
                        symbol,
                        handle,
                        leg.side,
                        leg.qty,
                        reach,
                        leg.reduce_only,
                    ));
                }
            }
            Call::Modify { handle, qty, price, trigger } => {
                if let Some(r) = self.resting.iter_mut().find(|r| r.handle == handle) {
                    r.qty = qty.unwrap_or(r.qty);
                    r.reach = match (r.reach, trigger.or(price)) {
                        (Reach::AtOrBelow(_), Some(at)) => Reach::AtOrBelow(at),
                        (Reach::AtOrAbove(_), Some(at)) => Reach::AtOrAbove(at),
                        (reach, _) => reach,
                    };
                }
            }
            Call::Cancel { handle } => {
                let before = self.resting.len();
                self.resting.retain(|r| r.handle != handle);
                if self.resting.len() != before {
                    let canceled =
                        OrderEventKind::Canceled { cause: CancelCause::User, error: None };
                    self.ended.push((handle, canceled));
                }
            }
            Call::Deny { handle, error, .. } => {
                let rejected = OrderEventKind::Rejected {
                    error: vike_errors::NestedError::new(error),
                    cause: None,
                };
                self.ended.push((handle, rejected));
            }
            Call::On(symbol, call) => self.file(&symbol, *call),
        }
    }

    fn held(&self, symbol: &str) -> f64 {
        self.broker.others.get(symbol).copied().unwrap_or(self.broker.position)
    }

    /// The resting order `handle` fills at `p` if `p` reaches it.
    fn try_fill(&mut self, handle: &str, p: f64) {
        let Some(at) = self.resting.iter().position(|r| r.handle == handle) else { return };
        let held = self.held(&self.resting[at].symbol);
        let r = &mut self.resting[at];
        if r.qty <= 0.0 || !r.reach.hit(r.side, p) {
            return;
        }
        let mut size = r.qty;
        if r.reduce_only {
            if held * f64::from(r.side) >= 0.0 {
                return;
            }
            size = size.min(held.abs());
        }
        self.fills += 1;
        if self.fills.is_multiple_of(3) && size > 1.0 {
            size /= 2.0;
        }
        r.qty -= size;
        let (symbol, side, whole) = (r.symbol.clone(), r.side, r.qty <= 1e-9);
        if whole {
            self.resting.remove(at);
            self.ended.push((handle.to_string(), OrderEventKind::Filled));
        }
        self.fill(Some(handle), &symbol, side, size, p);
    }

    /// A fill of the order `handle` shows (`None`: the engine's own) at the broker's clock: the
    /// position moves, the run hears it.
    fn fill(&mut self, handle: Option<&str>, symbol: &str, side: i32, size: f64, price: f64) {
        writeln!(self.out, " fill {handle:?} {symbol} {side} {size:?} @ {price:?}").unwrap();
        let moved = f64::from(side) * size;
        if symbol == SYMBOL {
            let before = self.broker.position;
            self.broker.position += moved;
            if self.broker.position == 0.0 {
                self.broker.avg = 0.0;
            } else if before == 0.0 || (before > 0.0) != (self.broker.position > 0.0) {
                self.broker.avg = price;
            }
        } else {
            *self.broker.others.entry(symbol.to_string()).or_default() += moved;
        }
        let at_close = self.mode == FillMode::Close;
        let fill = Fill {
            side,
            size,
            price,
            commission: 0.0,
            timestamp: self.broker.now + if at_close { BAR_MS } else { 0 },
            is_maker: false,
            symbol: symbol.into(),
            mode: self.mode,
            order_strategy_id: handle.map(|h| self.broker.id_of(h).0),
            rebalance_strategy_id: None,
        };
        self.run.on_fill(&mut self.broker, &fill);
        self.heard();
    }

    /// Step `k` at `p`: the ends of the last step told, the fills inside bar `k`, its close, and the
    /// orders that fill at that close.
    fn step(&mut self, k: i64, p: f64) {
        writeln!(self.out, "{k} {p:?}").unwrap();
        for (handle, kind) in std::mem::take(&mut self.ended) {
            writeln!(self.out, " end {handle} {kind:?}").unwrap();
            let event = OrderEvent {
                order_strategy_id: Some(self.broker.id_of(&handle).0),
                rebalance_strategy_id: None,
                kind,
            };
            self.run.on_order_event(&mut self.broker, &event);
            self.heard();
        }
        self.broker.mark = p;
        self.broker.now = k * BAR_MS;
        let inside: Vec<String> =
            self.resting.iter().filter(|r| !r.at_close).map(|r| r.handle.clone()).collect();
        for handle in inside {
            self.try_fill(&handle, p);
        }
        let held = self.broker.position;
        if COVERS.contains(&k) && held != 0.0 {
            self.fill(None, SYMBOL, vike_model::closing_side(held), held.abs() / 2.0, p);
        }
        let bar = common::bar(k, p);
        self.run.on_bar(&mut self.broker, &bar);
        self.broker.bars.push(bar);
        self.heard();
        let at_close: Vec<String> =
            self.resting.iter().filter(|r| r.at_close).map(|r| r.handle.clone()).collect();
        self.mode = FillMode::Close;
        for handle in at_close {
            self.try_fill(&handle, p);
        }
        self.mode = FillMode::NextOpen;
    }
}

/// `run` over the price path, as text: every step's calls, fills and ends, then what the rule saw.
fn golden(title: &str, run: RuleRun<Script>, reference: bool) -> String {
    let mut g = Golden::new(run, reference);
    let (mut price, mut seed) = (100.0_f64, 0x9e37_79b9_7f4a_7c15_u64);
    for k in FIRST..FIRST + STEPS {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        let step = ((seed >> 33) % 201) as f64 / 100.0 - 1.0;
        price = ((price + step + (100.0 - price) * 0.1) * 100.0).round() / 100.0;
        g.step(k, price);
    }
    let mut out = format!("== {title}\n{}", g.out);
    let rule = g.run.rule();
    for ((k, position, avg), (lots, bindings)) in rule.seen.iter().zip(&rule.lots) {
        writeln!(out, "seen {k} {position:?} {avg:?} {lots:?} {bindings:?}").unwrap();
    }
    writeln!(out, "after fills {:?}", rule.reruns).unwrap();
    out
}

/// An entry of 2 with a stop and a target, a trail and a touch, a short with exits in percent, closes of
/// part (one at the bar's close), a free order and an iceberg, a group of two entries, the exit moved
/// while held, and an entry refused by name.
fn exits(s: &mut Tactics<'_>, k: i64) {
    let p = s.price();
    match k % 12 {
        0 => {
            s.entry(Long).label("L").size(2.0);
            s.exit(Long.part(5)).label("X").from(Long).stop(p - 1.5).take(p + 2.0);
            s.exit(Long.part(6))
                .label("T")
                .from(Long)
                .trail(TacticsTrail { after_ticks: 50.0, by_ticks: 30.0 });
        }
        2 => {
            s.exit(Long.part(7))
                .label("touch")
                .from(Long)
                .trail(TacticsTrail { after_ticks: 40.0, by_ticks: 0.0 });
        }
        3 => {
            s.order(Short).label("ice").iceberg(0.5).limit(p + 1.5);
        }
        4 => {
            s.entry(Short.part(2)).label("S").stop(p - 0.5);
            s.exit(Short.part(2)).label("S").percent_stop(1.0).percent_take(1.5);
        }
        6 => {
            s.close(Long).size(0.5).here();
        }
        7 => {
            s.close(Long).size(1.0);
        }
        9 => {
            s.order(Long.part(2)).label("free").limit(p - 1.0).size(0.5);
        }
        10 => {
            s.close_all();
        }
        _ => {}
    }
    if k % 3 == 1 && s.position() > 0.0 {
        s.exit(Long.part(5)).label("X").from(Long).stop(p - 1.0).take(p + 2.5);
    }
    if k % 17 == 5 {
        s.entry(Long.part(3)).label("Z").limit(p - 0.8).group(G);
        s.entry(Short.part(3)).label("W").limit(p + 0.8).group(G);
    }
    if k % 23 == 11 {
        // a chase with a level: refused by name
        s.entry(Long.part(4)).label("bad").chase().stop(p + 1.0);
    }
}

/// After a fill inside a bar: the stop moved under what is held.
fn refill(s: &mut Tactics<'_>, k: i64) {
    if k % 2 == 0 && s.position() > 0.0 {
        let p = s.price();
        s.exit(Long.part(5)).label("X").from(Long).stop(p - 2.0);
    }
}

/// Under `bound_exits`: an entry with a half exit, a dormant one and an OCO pair, a short with exits in
/// percent, and a close of everything.
fn bound(s: &mut Tactics<'_>, k: i64) {
    let p = s.price();
    if k % 5 == 0 {
        s.entry(Long).label("E");
        s.exit(Long.part(2)).label("half").from(Long).size(0.5).stop(p - 1.0);
        s.exit(Long.part(3)).label("rest").from(Long);
        s.exit(Long.part(4)).label("tp").from(Long).take(p + 1.5).group(Oco);
        s.exit(Long.part(5)).label("sl").from(Long).stop(p - 2.0).group(Oco);
    }
    if k % 13 == 6 {
        s.entry(Short).label("F").size(1.5);
        s.exit(Short).label("F").percent_take(1.0).percent_stop(0.5);
    }
    if k % 9 == 4 {
        s.close_all();
    }
}

/// No exit at all: a long and a short, each reversing the other.
fn plain(s: &mut Tactics<'_>, k: i64) {
    match k % 6 {
        0 => {
            s.entry(Long).label("up");
        }
        3 => {
            s.entry(Short).label("down");
        }
        _ => {}
    }
}

/// The own symbol with a stop, and [`OTHER`] with a stop and a target and a close.
fn two(s: &mut Tactics<'_>, k: i64) {
    let p = s.price();
    if k % 8 == 0 {
        s.entry(Long).label("own");
        s.exit(Long).label("own").stop(p - 1.0);
    }
    s.on(s.symbol_of(OTHER).expect("the run trades OTHER"));
    if k % 8 == 2 {
        s.entry(Short).label("o");
        s.exit(Short).label("o").take(p - 1.0).stop(p + 1.0);
    }
    if k % 8 == 6 {
        s.close(Short);
    }
}

fn transcript() -> String {
    let exit_run = || {
        RuleRun::new(
            Script { after_fill: refill, ..script(exits) },
            vike_marketdata::Symbol::new(SYMBOL),
        )
        .trade_size(vike_model::order_units(1.0))
    };
    let bound_run = || {
        let header = RuleDefaults { entries_max: 2, ..RuleDefaults::PLAIN };
        RuleRun::new(script(bound), vike_marketdata::Symbol::new(SYMBOL))
            .trade_size(vike_model::order_units(1.0))
            .defaults(header)
            .bound_exits(true)
            .fills_a_day(8)
    };
    let runs = [
        ("exits, reference", exit_run(), true),
        ("exits, live", exit_run(), false),
        (
            "exits, stacked closes at market",
            exit_run().stacked_closes(true).touch_at_market(true),
            true,
        ),
        ("bound, capped, reference", bound_run(), true),
        ("bound, capped, live", bound_run(), false),
        (
            "no exit",
            RuleRun::new(script(plain), vike_marketdata::Symbol::new(SYMBOL))
                .trade_size(vike_model::order_units(1.0)),
            true,
        ),
        (
            "two symbols",
            RuleRun::new(script(two), vike_marketdata::Symbol::new(SYMBOL))
                .trade_size(vike_model::order_units(1.0))
                .trades(&[OTHER]),
            true,
        ),
    ];
    runs.into_iter().map(|(title, run, reference)| golden(title, run, reference)).collect()
}

#[test]
fn the_language_sends_what_the_golden_run_holds_byte_for_byte() {
    let text = transcript();
    if text == GOLDEN {
        return;
    }
    let actual = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("golden_run.actual.txt");
    std::fs::write(&actual, &text).expect("the run's text is written");
    let first = text.lines().zip(GOLDEN.lines()).position(|(a, b)| a != b);
    let (ours, theirs) = (text.lines().count(), GOLDEN.lines().count());
    panic!(
        "the golden run differs from tests/fixtures/golden_run.txt at line {:?} ({ours} lines \
         against {theirs}); this run's text is {}",
        first.map(|at| at + 1),
        actual.display()
    );
}
