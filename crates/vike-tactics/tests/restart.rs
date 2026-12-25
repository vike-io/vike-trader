//! A run restarted between two bars (`tests/common/mod.rs`'s `Bench::restarted`): what the language's book keeps
//! through the mount's saved state (`vike_model::Strategy::save_state`, then `load_state` on the new process's
//! run), against the recording broker, which outlives the process as a venue does.

#[allow(dead_code, clippy::allow_attributes)]
// a shared `tests/common` module: this suite uses part of it
mod common;

use common::{Bench, Call, Recorder, SYMBOL, Script, Step, quiet, script};
use vike_model::OrderSide::Long;
use vike_model::{
    OrderBroker, OrderEventKind, OrderPlacement, RefusalOrderDenial, Strategy, StrategyState,
    SymbolId,
};
use vike_tactics::{Part, RuleDefaults, RuleRun, Tactics, TacticsTrail};

fn modify(handle: &str, qty: f64, trigger: f64) -> Call {
    Call::Modify { handle: handle.to_string(), qty: Some(qty), price: None, trigger: Some(trigger) }
}

fn place(handle: &str, side: i32, qty: f64, order: OrderPlacement) -> Call {
    Call::Place { handle: handle.to_string(), side, qty, order, reduce_only: false }
}

/// A run of `rule` with `header`, its options set by `options`, as [`Bench::of`] builds one.
fn bench(
    rule: Step,
    header: RuleDefaults,
    options: impl FnOnce(RuleRun<Script>) -> RuleRun<Script>,
) -> Bench {
    let run = RuleRun::new(Script { header, ..script(rule) }, vike_marketdata::Symbol::new(SYMBOL));
    Bench::new(options(run.trade_size(vike_model::order_units(1.0))))
}

/// An entry of `Long` while flat, and its stop at 95.
fn long_with_a_stop(t: &mut Tactics<'_>, _: i64) {
    if t.position() == 0.0 {
        t.entry(Long);
    }
    t.exit(Long).stop(95.0);
}

/// Long 1 at 100 from `Long#1`, its stop at 95 resting as `Long#2`; then the process restarts onto `after`.
fn held_with_a_stop(after: Step) -> Bench {
    let mut bench = Bench::of(long_with_a_stop);
    bench.bar(1, 100.0);
    bench.fill("Long#1", 1.0, 100.0);
    bench.restarted(after)
}

/// What the rule saw on the last bar: its open trades, and their average entry price.
fn last_seen(bench: &Bench) -> (Vec<vike_tactics::TacticsBookLot>, f64) {
    let rule = bench.run.rule();
    let lots = rule.lots.last().expect("a bar ran").0.clone();
    (lots, rule.seen.last().expect("a bar ran").2)
}

/// Long 1 at 100 with a stop at 95; the process restarts; the same rule runs the next bar.
#[test]
fn a_restarted_run_keeps_its_lot_and_its_stop() {
    fn rule(t: &mut Tactics<'_>, _: i64) {
        if t.position() == 0.0 {
            t.entry(Long);
        }
        t.exit(Long).stop(95.0);
    }
    let mut bench = Bench::of(rule);
    bench.bar(1, 100.0);
    bench.fill("Long#1", 1.0, 100.0);
    bench.bar(2, 100.0); // the stop rests
    let mut bench = bench.restarted(rule);
    let calls = bench.bar(3, 100.0);
    assert_eq!(
        calls,
        [modify("Long#2", 1.0, 95.0)],
        "the stop already rests: it moves in place, as on every bar, and no second one is sent"
    );
    let (_, _, avg_entry_price) = *bench.run.rule().seen.last().expect("bar 3 ran");
    assert_eq!(avg_entry_price, 100.0);
}

#[test]
fn a_restored_stop_named_again_is_modified_not_placed_twice() {
    fn tighter(t: &mut Tactics<'_>, _: i64) {
        t.exit(Long).stop(96.0);
    }
    let mut bench = held_with_a_stop(tighter);
    assert_eq!(
        bench.bar(2, 100.0),
        [modify("Long#2", 1.0, 96.0)],
        "the same order, moved in place"
    );
}

#[test]
fn entries_max_counts_the_entries_from_before_the_restart() {
    fn enter(t: &mut Tactics<'_>, _: i64) {
        t.entry(Long);
    }
    let mut bench = bench(enter, RuleDefaults { entries_max: 1, ..RuleDefaults::PLAIN }, |r| r);
    bench.bar(1, 100.0);
    bench.fill("Long#1", 1.0, 100.0);
    let mut bench = bench.restarted(enter);
    assert_eq!(bench.bar(2, 100.0), [], "the one entry allowed is held");
}

#[test]
fn a_restored_stop_that_fills_closes_its_lot() {
    let mut bench = held_with_a_stop(quiet);
    bench.fill("Long#2", 1.0, 95.0);
    bench.bar(2, 95.0);
    let (lots, avg_entry_price) = last_seen(&bench);
    assert_eq!(lots, [], "the stop's fill closed the lot it protected");
    assert!(avg_entry_price.is_nan(), "{avg_entry_price}");
}

#[test]
fn an_order_that_ended_while_down_leaves_the_book() {
    fn stop_at_95(t: &mut Tactics<'_>, _: i64) {
        t.exit(Long).stop(95.0);
    }
    let mut bench = held_with_a_stop(stop_at_95);
    let cause = vike_model::events::CancelCause::Venue;
    bench.end("Long#2", OrderEventKind::Canceled { cause, error: None });
    let stop = OrderPlacement::Stop { trigger: 95.0 };
    let leg = Call::Leg { joins: None, handle: "Long#3".into(), side: -1, qty: 1.0, order: stop };
    assert_eq!(bench.bar(2, 100.0), [leg], "the stop is placed again, under a new id");
}

/// The old process heard its stop end after its last save (with no save timer, the save of the clean shutdown
/// before): restarted from that save, the book still holds the stop and modifies it, the core refuses a modify of an
/// id it holds no order under (`NoSuchOrder`), and that refusal is the stop's end: the open lot gets its stop again.
#[test]
fn a_restored_order_that_ended_after_the_save_ends_at_its_refused_modify() {
    fn stop_at_95(t: &mut Tactics<'_>, _: i64) {
        t.exit(Long).stop(95.0);
    }
    let mut bench = Bench::of(long_with_a_stop);
    bench.bar(1, 100.0);
    bench.fill("Long#1", 1.0, 100.0);
    let saved = Strategy::<Recorder>::save_state(&bench.run);
    let cause = vike_model::events::CancelCause::Venue;
    bench.end("Long#2", OrderEventKind::Canceled { cause, error: None });
    let mut bench = bench.restarted_from(saved, stop_at_95);
    assert_eq!(bench.bar(2, 100.0), [modify("Long#2", 1.0, 95.0)], "the saved book still holds it");
    // the core's answer to that modify (`broker_drain.rs`'s `deny_modify_of_no_order`)
    let denial = RefusalOrderDenial::NoSuchOrder;
    let error = vike_errors::NestedError::new(denial.error_code());
    assert_eq!(bench.end("Long#2", OrderEventKind::ModifyDenied { error, denial }), []);
    let stop = OrderPlacement::Stop { trigger: 95.0 };
    let leg = Call::Leg { joins: None, handle: "Long#3".into(), side: -1, qty: 1.0, order: stop };
    assert_eq!(bench.bar(3, 100.0), [leg], "the stop is placed again, under a new id");
}

/// The state is saved on a timer, so a crash can lose the save of an order sent after it: its fill
/// names an id the restored book does not hold, and books an unnamed lot, as a fill no order made does.
#[test]
fn a_fill_of_an_order_newer_than_the_save_opens_an_unnamed_lot() {
    let mut bench = held_with_a_stop(quiet);
    // what the process sent after its last save, before it went down
    bench.broker.place(SymbolId::OWN, "Long", 1, 1.0, OrderPlacement::Market, false);
    bench.fill("Long#3", 1.0, 101.0);
    bench.bar(2, 101.0);
    let (lots, _) = last_seen(&bench);
    assert_eq!(lots.len(), 2, "{lots:?}");
    assert_eq!((lots[0].name.to_string(), lots[1].name.to_string()), ("Long".into(), "".into()));
}

#[test]
fn a_cancelled_order_is_restored_cancelled() {
    fn then_cancel(t: &mut Tactics<'_>, k: i64) {
        match k {
            1 => {
                t.entry(Long).limit(99.0);
            }
            2 => t.cancel(Long),
            _ => {}
        }
    }
    fn at_99(t: &mut Tactics<'_>, _: i64) {
        t.entry(Long).limit(99.0);
    }
    // restarted before the cancel's end is heard
    let cancelled = || {
        let mut bench = Bench::of(then_cancel);
        bench.bar(1, 100.0);
        assert_eq!(bench.bar(2, 100.0), [Call::Cancel { handle: "Long#1".into() }]);
        bench.restarted(at_99)
    };
    let mut bench = cancelled();
    let limit = OrderPlacement::Limit { price: 99.0 };
    assert_eq!(
        bench.bar(3, 100.0),
        [place("Long#2", 1, 1.0, limit)],
        "a cancelled order rests no more"
    );
    // it filled before its cancel landed, heard before the next bar forgets it: the restored book still files it
    let mut bench = cancelled();
    bench.fill("Long#1", 1.0, 99.0);
    bench.bar(3, 100.0);
    let names: Vec<String> = last_seen(&bench).0.iter().map(|l| l.name.to_string()).collect();
    assert_eq!(names, ["Long"], "not an unnamed lot, as a fill no order made books");
}

#[test]
fn a_state_of_another_shape_is_refused_in_words() {
    // msgpack of `{"v": 2}`: a later build's book
    let newer = StrategyState::from_bytes(vec![0x81, 0xa1, b'v', 2]);
    let mut fresh = Bench::of(quiet);
    let refused = Strategy::<Recorder>::load_state(&mut fresh.run, &newer).expect_err("refused");
    assert!(refused.reason().contains("version 2"), "{refused}");
    fresh.bar(1, 100.0);
    assert_eq!(last_seen(&fresh).0, [], "the book is empty");

    fn enter(t: &mut Tactics<'_>, _: i64) {
        t.entry(Long);
    }
    let mut two = bench(enter, RuleDefaults::PLAIN, |r| r.trades(&["ETH"]));
    two.bar(1, 100.0);
    two.fill("Long#1", 1.0, 100.0);
    let state = Strategy::<Recorder>::save_state(&two.run).expect("a run always saves");
    let mut one = Bench::of(quiet);
    let refused = Strategy::<Recorder>::load_state(&mut one.run, &state).expect_err("refused");
    assert!(refused.reason().contains("\"ETH\""), "{refused}");
    one.bar(1, 100.0);
    assert_eq!(last_seen(&one).0, [], "nothing of it is loaded, the own book's lot neither");
}

/// Saved twice, before the entry fills (exits and a trail waiting for it, a pegged entry resting) and after (their legs
/// resting, a lot and its binding, a second entry resting, a third one cancelled with its end not yet heard, an exit
/// with no level, the day's fills counted), each read back by a restarted run that goes on with the rule.
#[test]
fn a_saved_book_reads_back_byte_for_byte() {
    fn rich(t: &mut Tactics<'_>, k: i64) {
        match k {
            1 => {
                t.entry(Long).label("E");
                t.exit(Long).label("X").size(0.5).stop(95.0).take(110.0);
                let trail = TacticsTrail { after_ticks: 100.0, by_ticks: 50.0 };
                t.exit(Long.part(9)).from(Long).size(0.25).trail(trail);
                t.entry(Long.part(3)).limit(80.0);
                t.entry(Long.part(4)).chase();
            }
            2 => {
                t.entry(Long.part(2)).limit(90.0);
                t.exit(Long.part(8)).from(Long);
                t.cancel(Long.part(3));
            }
            _ => {}
        }
    }
    let saved = |bench: &Bench| Strategy::<Recorder>::save_state(&bench.run).expect("always saved");
    let reads_back = |bench: Bench| {
        let first = saved(&bench);
        let bench = bench.restarted(rich);
        assert_eq!(first.bytes(), saved(&bench).bytes());
        bench
    };
    let header = RuleDefaults { entries_max: 4, ..RuleDefaults::PLAIN };
    let mut bench = bench(rich, header, |r| r.bound_exits(true).fills_a_day(5));
    let calls = bench.bar(1, 100.0);
    let pegged = |c: &Call| {
        matches!(
            c,
            Call::Place { order: OrderPlacement::Pegged { .. }, .. }
                | Call::Leg { order: OrderPlacement::Pegged { .. }, .. }
        )
    };
    assert!(calls.iter().any(pegged), "{calls:?}");
    let mut bench = reads_back(bench);
    bench.fill("E#1", 1.0, 100.0);
    let calls = bench.bar(2, 100.0);
    assert!(calls.iter().any(|c| matches!(c, Call::Cancel { .. })), "{calls:?}");
    let mut bench = reads_back(bench);
    bench.bar(3, 100.0);
    assert_eq!(last_seen(&bench).0.len(), 1, "the restored book holds the lot");
}

#[test]
fn the_fills_a_day_cap_survives_a_restart() {
    fn enter(t: &mut Tactics<'_>, _: i64) {
        t.entry(Long);
    }
    let mut bench = bench(enter, RuleDefaults::PLAIN, |r| r.fills_a_day(1));
    bench.bar(1, 100.0);
    bench.fill("Long#1", 1.0, 100.0);
    // the same UTC day
    let mut bench = bench.restarted(enter);
    assert_eq!(bench.bar(2, 100.0), [], "the day's cap is reached: no verb acts");
}
