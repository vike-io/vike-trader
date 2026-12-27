//! Every verb of the language and every rule of its book, against the recording broker: what is
//! sent, in which order, as which order (its handle `<label>#<id>`: the rule's name and the id the
//! broker returned), and what a fill or an order's end makes the book do.

#[allow(dead_code, clippy::allow_attributes)]
// a shared `tests/common` module: this suite uses part of it
mod common;

use common::{BAR_MS, Bench, Call, SYMBOL, Script, quiet, script};
use vike_model::OrderSide;
use vike_model::OrderSide::{Long, Short};
use vike_model::SymbolId;
use vike_model::{
    Commission, ContingencyType, OrderEventKind, OrderPeg, OrderPegAnchor, OrderPlacement,
    OrderType, snap_limit, snap_stop,
};
use vike_tactics::refusals::RefusalTacticsOrder;
use vike_tactics::{Name, Part, RuleDefaults, RuleRun, RuleRunOptions, Tactics, TacticsTrail};

vike_tactics::names!(GName);

const TICK: Option<f64> = Some(0.01);

fn place(handle: &str, side: i32, qty: f64, order: OrderPlacement) -> Call {
    Call::Place { handle: handle.to_string(), side, qty, order, reduce_only: false }
}

fn close_order(handle: &str, side: i32, qty: f64) -> Call {
    let order = OrderPlacement::Market;
    Call::Place { handle: handle.to_string(), side, qty, order, reduce_only: true }
}

/// A leg of an exit, joining the exit whose first leg `joins` shows (`None`: it is that first leg).
fn leg(joins: Option<&str>, handle: &str, side: i32, qty: f64, order: OrderPlacement) -> Call {
    let joins = joins.map(str::to_string);
    Call::Leg { joins, handle: handle.to_string(), side, qty, order }
}

fn cancel(handle: &str) -> Call {
    Call::Cancel { handle: handle.to_string() }
}

fn modify(handle: &str, qty: f64, price: Option<f64>, trigger: Option<f64>) -> Call {
    Call::Modify { handle: handle.to_string(), qty: Some(qty), price, trigger }
}

const MARKET: OrderPlacement = OrderPlacement::Market;

/// `.chase()`: pegged to the order's own side of the touch, no offset.
const CHASED: OrderPlacement =
    OrderPlacement::Pegged { peg: OrderPeg { anchor: OrderPegAnchor::Best, offset: 0.0 } };

fn stop(trigger: f64) -> OrderPlacement {
    OrderPlacement::Stop { trigger }
}

fn limit(price: f64) -> OrderPlacement {
    OrderPlacement::Limit { price }
}

/// A bench whose run is `run(script(on_bar))`.
fn bench(on_bar: common::Step, run: impl FnOnce(RuleRun<Script>) -> RuleRun<Script>) -> Bench {
    Bench::new(run(RuleRun::new(script(on_bar), vike_marketdata::Symbol::new(SYMBOL))
        .trade_size(vike_model::order_units(1.0))))
}

#[test]
fn side_and_header() {
    assert_eq!((i32::from(Long), i32::from(Short)), (1, -1));
    assert_eq!((f64::from(Long), f64::from(Short)), (1.0, -1.0));
    assert_eq!((-Long, -Short), (Short, Long));
    let plain = RuleDefaults::PLAIN;
    assert_eq!((plain.entries_max, plain.commission), (1, Commission::None));
}

#[test]
fn an_entry_is_a_market_order_of_the_header_size_unless_it_states_a_level() {
    fn kinds(s: &mut Tactics<'_>, k: i64) {
        if k == 0 {
            s.entry(Long).label("M");
            s.entry(Long.part(2)).label("S").size(2.0).stop(100.001);
            s.entry(Long.part(3)).label("L").limit(99.999);
            s.entry(Long.part(4)).label("SL").stop(100.019).limit(100.029);
        }
    }
    let mut b = Bench::new(
        RuleRun::new(script(kinds), vike_marketdata::Symbol::new(SYMBOL))
            .trade_size(vike_model::order_units(3.0)),
    );
    let stop_limit = OrderPlacement::StopLimit { trigger: 100.01, limit: 100.02 };
    assert_eq!(
        b.bar(0, 100.0),
        [
            place("M#1", 1, 3.0, MARKET),
            place("S#2", 1, 2.0, stop(100.01)),
            place("L#3", 1, 3.0, limit(99.99)),
            place("SL#4", 1, 3.0, stop_limit),
        ],
        "a buy stop snaps up, a buy limit down, a stop-limit's trigger as a limit"
    );
}

#[test]
fn the_same_name_again_modifies_or_replaces() {
    fn again(s: &mut Tactics<'_>, k: i64) {
        match k {
            0 | 1 => {
                s.entry(Long).label("S").stop(101.0);
            }
            2 => {
                s.entry(Long).label("S").limit(99.0);
            }
            _ => {}
        }
    }
    let mut b = Bench::of(again);
    assert_eq!(b.bar(0, 100.0), [place("S#1", 1, 1.0, stop(101.0))]);
    assert_eq!(b.bar(1, 100.0), [modify("S#1", 1.0, None, Some(101.0))], "same kind: in place");
    assert_eq!(
        b.bar(2, 100.0),
        [cancel("S#1"), place("S#2", 1, 1.0, limit(99.0))],
        "another kind: a cancel and a new order, under a new id"
    );
}

#[test]
fn a_stop_limit_named_again_with_a_moved_trigger_moves_it() {
    fn moved(s: &mut Tactics<'_>, k: i64) {
        let trigger = if k == 0 { 99.5 } else { 99.2 };
        s.entry(Short).label("A").stop(trigger).limit(99.0);
    }
    let mut b = Bench::of(moved);
    let placed = OrderPlacement::StopLimit { trigger: 99.5, limit: 99.0 };
    assert_eq!(b.bar(0, 100.0), [place("A#1", -1, 1.0, placed)]);
    let sent = b.bar(1, 100.0);
    assert!(
        matches!(sent.as_slice(), [Call::Modify { handle, trigger: Some(t), .. }]
            if handle == "A#1" && *t == 99.2),
        "the stop has not fired: the modify carries the new trigger: {sent:?}"
    );
}

#[test]
fn an_opposite_position_adds_itself_less_a_close_already_sent() {
    fn flip(s: &mut Tactics<'_>, k: i64) {
        match k {
            0 => {
                s.entry(Long).label("A");
            }
            1 => {
                s.entry(Short).label("B");
            }
            2 => {
                s.close(Long);
                s.entry(Short.part(2)).label("C");
            }
            _ => {}
        }
    }
    let mut b = Bench::of(flip);
    b.bar(0, 100.0);
    assert_eq!(b.fill("A#1", 1.0, 100.0), []);
    assert_eq!(b.bar(1, 100.0), [place("B#2", -1, 2.0, MARKET)], "1 asked + the long of 1");
    assert_eq!(
        b.bar(2, 100.0),
        [close_order("drop A#3", -1, 1.0), place("C#4", -1, 1.0, MARKET)],
        "the close already sent takes the long off what the entry adds"
    );
}

#[test]
fn a_market_entry_the_other_way_sent_first_fills_first() {
    fn both(s: &mut Tactics<'_>, k: i64) {
        if k == 0 {
            s.entry(Short).label("S");
            s.entry(Long).label("L");
        }
    }
    let mut b = Bench::of(both);
    assert_eq!(
        b.bar(0, 100.0),
        [place("S#1", -1, 1.0, MARKET), place("L#2", 1, 2.0, MARKET)],
        "the long meets the short the first leaves"
    );
}

#[test]
fn entries_max_refuses_and_cancels_the_entry_resting_under_the_name() {
    fn more(s: &mut Tactics<'_>, k: i64) {
        match k {
            0 => {
                s.entry(Long).label("A");
                s.entry(Long.part(2)).label("P").stop(110.0);
            }
            1 => {
                s.entry(Long.part(2)).label("P").stop(110.0);
                s.entry(Long.part(3)).label("Q");
            }
            _ => {}
        }
    }
    let mut b = Bench::of(more);
    b.bar(0, 100.0);
    assert_eq!(b.fill("A#1", 1.0, 100.0), [], "the stop on its own side asks what it asked");
    assert_eq!(
        b.bar(1, 100.0),
        [cancel("P#2")],
        "one lot held: both refused, the resting one cancelled"
    );

    let mut two =
        bench(more, |r| r.defaults(RuleDefaults { entries_max: 2, ..RuleDefaults::PLAIN }));
    two.bar(0, 100.0);
    two.fill("A#1", 1.0, 100.0);
    assert_eq!(
        two.bar(1, 100.0),
        [modify("P#2", 1.0, None, Some(110.0)), place("Q#3", 1, 1.0, MARKET)],
        "a second lot is allowed"
    );
}

#[test]
fn an_entry_of_size_zero_only_closes() {
    fn zero(s: &mut Tactics<'_>, k: i64) {
        match k {
            0 => {
                s.entry(Long).label("A");
            }
            1 => {
                s.entry(Short).label("Z").size(0.0);
            }
            2 => {
                s.entry(Long.part(2)).label("R").stop(110.0);
            }
            3 => {
                s.entry(Long.part(2)).label("R").size(0.0).stop(110.0);
            }
            _ => {}
        }
    }
    let mut b = Bench::of(zero);
    b.bar(0, 100.0);
    b.fill("A#1", 1.0, 100.0);
    assert_eq!(b.bar(1, 100.0), [place("Z#2", -1, 1.0, MARKET)], "it closes the long");
    b.fill("Z#2", 1.0, 100.0);
    assert_eq!(b.bar(2, 100.0), [place("R#3", 1, 1.0, stop(110.0))]);
    assert_eq!(b.bar(3, 100.0), [cancel("R#3")], "flat, it cancels the one resting under its name");
}

#[test]
fn a_free_order_fills_its_stated_size_whatever_is_held() {
    fn free(s: &mut Tactics<'_>, k: i64) {
        match k {
            0 => {
                s.entry(Long).label("A");
                s.order(Short).label("F").size(3.0).stop(95.0);
                s.order(Long.part(2)).label("G").limit(90.0);
                s.order(Long.part(3)).label("N").size(0.0);
            }
            1 => {
                s.order(Long.part(4)).label("M").size(2.0);
            }
            _ => {}
        }
    }
    let mut b = Bench::of(free);
    assert_eq!(
        b.bar(0, 100.0),
        [
            place("A#1", 1, 1.0, MARKET),
            place("F#2", -1, 3.0, stop(95.0)),
            place("G#3", 1, 1.0, limit(90.0))
        ],
        "a free order of size 0 sends nothing"
    );
    b.fill("A#1", 1.0, 100.0);
    assert_eq!(
        b.bar(1, 100.0),
        [place("M#4", 1, 2.0, MARKET)],
        "the entries_max limit does not touch it"
    );
}

#[test]
fn closes_of_a_name_a_part_all_and_at_this_close() {
    fn closes(s: &mut Tactics<'_>, k: i64) {
        match k {
            0 => {
                s.entry(Long).label("A").size(2.0);
            }
            1 => {
                s.close(Long).size(0.5);
                s.close(Short);
            }
            2 => {
                s.close_all();
            }
            3 => {
                s.close(Long).here();
            }
            _ => {}
        }
    }
    let mut b = Bench::of(closes);
    b.bar(0, 100.0);
    b.fill("A#1", 2.0, 100.0);
    assert_eq!(
        b.bar(1, 100.0),
        [close_order("drop A#2", -1, 0.5)],
        "a close of a name not held does nothing"
    );
    assert_eq!(b.bar(2, 100.0), [close_order("drop #3", -1, 2.0)]);
    assert_eq!(
        b.bar(3, 100.0),
        [
            cancel("drop A#2"),
            Call::AtClose { handle: "drop A#4".to_string(), side: -1, qty: 2.0, reduce_only: true },
        ],
        "a close at this close cannot modify the one resting"
    );
}

#[test]
fn an_entry_at_this_close_is_a_market_order_there_and_a_level_refuses_it() {
    fn at_close(s: &mut Tactics<'_>, k: i64) {
        match k {
            0 => {
                s.entry(Long).label("A").size(2.0).here();
            }
            1 => {
                s.entry(Long.part(2)).label("B").size(1.0).limit(90.0).here();
            }
            _ => {}
        }
    }
    let mut b = Bench::of(at_close);
    assert_eq!(
        b.bar(0, 100.0),
        [Call::AtClose { handle: "A#1".to_string(), side: 1, qty: 2.0, reduce_only: false }]
    );
    b.fill("A#1", 2.0, 100.0);
    let here = RefusalTacticsOrder::HereNotMarket { name: "B".into() }.error_code();
    let refused = b.bar(1, 100.0);
    assert!(
        matches!(refused.as_slice(), [Call::Deny { handle, error, .. }] if handle == "B#2" && *error == here),
        "{refused:?}"
    );
}

#[test]
fn stacked_closes_are_orders_of_their_own() {
    fn halves(s: &mut Tactics<'_>, k: i64) {
        match k {
            0 => {
                s.entry(Long).label("A").size(2.0);
            }
            1 => {
                s.close(Long).size(0.5);
                s.close(Long).size(0.5);
            }
            _ => {}
        }
    }
    let mut stacked = bench(halves, |r| r.stacked_closes(true));
    stacked.bar(0, 100.0);
    stacked.fill("A#1", 2.0, 100.0);
    assert_eq!(
        stacked.bar(1, 100.0),
        [close_order("drop A 1#2", -1, 0.5), close_order("drop A 2#3", -1, 0.5)],
        "each close named by its own number, so the second is no re-issue of the first"
    );
    let mut plain = Bench::of(halves);
    plain.bar(0, 100.0);
    plain.fill("A#1", 2.0, 100.0);
    assert_eq!(
        plain.bar(1, 100.0),
        [close_order("drop A#2", -1, 0.5), modify("drop A#2", 0.5, None, None)],
        "otherwise the later replaces the earlier"
    );
}

#[test]
fn an_exit_is_a_stop_and_a_target_linked_by_the_language_and_spent_once_fired() {
    fn bracket(s: &mut Tactics<'_>, k: i64) {
        match k {
            0 => {
                s.entry(Long).label("A").size(2.0);
            }
            1.. => {
                s.exit(Long).label("X").size(1.0).stop(98.005).take(102.004);
            }
            _ => {}
        }
    }
    let mut b = Bench::of(bracket);
    b.bar(0, 100.0);
    b.fill("A#1", 2.0, 100.0);
    assert_eq!(
        b.bar(1, 100.0),
        [leg(None, "X#2", -1, 1.0, stop(98.0)), leg(Some("X#2"), "X#3", -1, 1.0, limit(102.01))],
        "a sell stop snaps down and a sell limit up, the stop first, the target joining its exit"
    );
    assert_eq!(
        b.bar(2, 100.0),
        [modify("X#2", 1.0, None, Some(98.0)), modify("X#3", 1.0, Some(102.01), None)],
        "issued again, its legs move in place"
    );
    assert_eq!(b.fill("X#2", 1.0, 98.0), [cancel("X#3")], "the stop's fill cancels the target");
    assert_eq!(b.bar(3, 100.0), [], "spent while a lot of its name lives");
}

#[test]
fn an_exit_with_no_lots_and_no_entry_coming_does_nothing() {
    fn alone(s: &mut Tactics<'_>, k: i64) {
        if k == 0 {
            s.exit(Long).label("X").stop(95.0);
        }
    }
    assert_eq!(Bench::of(alone).bar(0, 100.0), []);
}

#[test]
fn a_trailing_leg_from_its_activation() {
    fn trail(s: &mut Tactics<'_>, k: i64) {
        match k {
            0 => {
                s.entry(Long).label("A");
            }
            1 => {
                s.exit(Long).label("A").trail(TacticsTrail { after_ticks: 100.0, by_ticks: 50.0 });
            }
            2 => {
                s.exit(Long).label("A").trail(TacticsTrail { after_ticks: 100.0, by_ticks: 50.0 });
            }
            3 => {
                s.exit(Long).label("A").trail(TacticsTrail { after_ticks: 200.0, by_ticks: 50.0 });
            }
            _ => {}
        }
    }
    let mut b = Bench::of(trail);
    b.bar(0, 100.0);
    b.fill("A#1", 1.0, 100.0);
    let at = |after: f64| OrderPlacement::Trailing {
        trail: 50.0 * 0.01,
        activation: Some(100.0 + after * 0.01),
    };
    assert_eq!(
        b.bar(1, 100.0),
        [leg(None, "A#2", -1, 1.0, at(100.0))],
        "named as its entry, it covers it"
    );
    assert_eq!(
        b.bar(2, 100.0),
        [modify("A#2", 1.0, None, None)],
        "the same trail moves its size only"
    );
    assert_eq!(
        b.bar(3, 100.0),
        [cancel("A#2"), leg(None, "A#3", -1, 1.0, at(200.0))],
        "another activation is a new trail, the first leg of its exit again"
    );
}

#[test]
fn a_trail_with_no_offset_is_an_if_touched_order_or_a_market_once_reached() {
    fn touch(s: &mut Tactics<'_>, k: i64) {
        match k {
            0 => {
                s.entry(Long).label("A");
            }
            1.. => {
                s.exit(Long).label("X").trail(TacticsTrail { after_ticks: 100.0, by_ticks: 0.0 });
            }
            _ => {}
        }
    }
    let if_touched = |limit| OrderPlacement::TakeProfit { trigger: 101.0, limit };
    let mut b = Bench::of(touch);
    b.bar(0, 100.0);
    b.fill("A#1", 1.0, 100.0);
    assert_eq!(
        b.bar(1, 100.0),
        [leg(None, "X#2", -1, 1.0, if_touched(Some(101.0)))],
        "a limit at its level"
    );
    assert_eq!(
        b.bar(2, 101.5),
        [cancel("X#2"), leg(None, "X#3", -1, 1.0, MARKET)],
        "a level the mark has reached leaves with the next market fill"
    );

    let mut market = bench(touch, |r| r.touch_at_market(true));
    market.bar(0, 100.0);
    market.fill("A#1", 1.0, 100.0);
    assert_eq!(
        market.bar(1, 100.0),
        [leg(None, "X#2", -1, 1.0, if_touched(None))],
        "a market once touched"
    );
}

#[test]
fn a_trail_issued_with_its_entry_waits_for_the_fill_price() {
    fn with_entry(s: &mut Tactics<'_>, k: i64) {
        if k == 0 {
            s.entry(Long).label("A");
            s.exit(Long).label("X").trail(TacticsTrail { after_ticks: 100.0, by_ticks: 50.0 });
        }
    }
    let mut b = Bench::of(with_entry);
    assert_eq!(b.bar(0, 100.0), [place("A#1", 1, 1.0, MARKET)]);
    let order =
        OrderPlacement::Trailing { trail: 50.0 * 0.01, activation: Some(102.0 + 100.0 * 0.01) };
    assert_eq!(b.fill("A#1", 1.0, 102.0), [leg(None, "X#2", -1, 1.0, order)]);
}

/// What an entry's fill does with the waiting trails: with none waiting (a plain entry alone on its book) it sends
/// nothing; with two waiting for other lots it sends nothing and both wait on; and each is sent at its own
/// entry's fill, priced from that fill, the other still waiting.
#[test]
fn an_entry_s_fill_arms_the_trails_waiting_for_its_lots_alone() {
    const TRAIL: TacticsTrail = TacticsTrail { after_ticks: 100.0, by_ticks: 50.0 };
    fn alone(s: &mut Tactics<'_>, k: i64) {
        if k == 0 {
            s.entry(Long).label("A");
        }
    }
    fn three(s: &mut Tactics<'_>, k: i64) {
        if k == 0 {
            s.entry(Long).label("A");
            s.entry(Long.part(2)).label("B");
            s.exit(Long.part(2)).label("XB").trail(TRAIL);
            s.entry(Long.part(3)).label("C");
            s.exit(Long.part(3)).label("XC").trail(TRAIL);
        }
    }
    let mut plain = Bench::of(alone);
    assert_eq!(plain.bar(0, 100.0), [place("A#1", 1, 1.0, MARKET)]);
    assert_eq!(plain.fill("A#1", 1.0, 100.0), [], "no trail waits: the fill sends nothing");
    assert_eq!(plain.bar(1, 100.0), [], "and leaves the next bar nothing to settle");

    let mut b = Bench::of(three);
    assert_eq!(
        b.bar(0, 100.0),
        [place("A#1", 1, 1.0, MARKET), place("B#2", 1, 1.0, MARKET), place("C#3", 1, 1.0, MARKET)],
        "a trail issued with its entry sends nothing yet"
    );
    let trail = |entry: f64| OrderPlacement::Trailing {
        trail: 50.0 * 0.01,
        activation: Some(entry + 100.0 * 0.01),
    };
    assert_eq!(b.fill("A#1", 1.0, 100.0), [], "none waits for these lots: both wait on");
    assert_eq!(
        b.fill("B#2", 1.0, 102.0),
        [leg(None, "XB#4", -1, 1.0, trail(102.0))],
        "its own, from its own fill"
    );
    assert_eq!(
        b.fill("C#3", 1.0, 104.0),
        [leg(None, "XC#5", -1, 1.0, trail(104.0))],
        "the other waited through both fills"
    );
}

#[test]
fn levels_in_percent_of_the_entry() {
    fn pct(s: &mut Tactics<'_>, k: i64) {
        match k {
            0 => {
                s.entry(Long).label("A");
                s.exit(Long).label("A").percent_stop(1.0).percent_take(2.0);
            }
            1 => {
                s.exit(Long).label("A").percent_stop(1.0).percent_take(2.0);
            }
            _ => {}
        }
    }
    let mut b = Bench::of(pct);
    assert_eq!(b.bar(0, 100.0), [place("A#1", 1, 1.0, MARKET)], "they wait for the entry's price");
    let cut = snap_stop(-1, 105.0 - 105.0 * 1.0 / 100.0, TICK);
    let take = snap_limit(-1, 105.0 + 105.0 * 2.0 / 100.0, TICK);
    assert_eq!(
        b.fill("A#1", 1.0, 105.0),
        [leg(None, "A#2", -1, 1.0, stop(cut)), leg(Some("A#2"), "A#3", -1, 1.0, limit(take))]
    );
    assert_eq!(
        b.bar(1, 105.0),
        [modify("A#2", 1.0, None, Some(cut)), modify("A#3", 1.0, Some(take), None)],
        "from the held entry's price, the same levels"
    );
}

#[test]
fn bound_exits_share_their_entry_in_the_order_issued() {
    fn pair(s: &mut Tactics<'_>, k: i64) {
        if k == 0 {
            s.entry(Long).label("E").size(2.0).stop(105.0);
            s.exit(Long.part(2)).label("half").from(Long).size(0.5).stop(95.0);
            s.exit(Long.part(3)).label("rest").from(Long).stop(99.0);
        }
    }
    let mut b = bench(pair, |r| r.bound_exits(true));
    assert_eq!(b.bar(0, 100.0), [place("E#1", 1, 2.0, stop(105.0))], "both wait for the entry");
    assert_eq!(
        b.fill("E#1", 2.0, 105.0),
        [leg(None, "half#2", -1, 0.5, stop(95.0)), leg(None, "rest#3", -1, 1.5, stop(99.0))],
        "two exits, each the first leg of its own"
    );

    let mut plain = Bench::of(pair);
    assert_eq!(
        plain.bar(0, 100.0),
        [
            place("E#1", 1, 2.0, stop(105.0)),
            leg(None, "half#2", -1, 0.5, stop(95.0)),
            leg(None, "rest#3", -1, 2.0, stop(99.0)),
        ],
        "the reference's backtest rule: each rests at once, sized to the whole entry"
    );
}

#[test]
fn live_an_exit_issued_with_its_entry_is_its_oto_child() {
    fn bracket(s: &mut Tactics<'_>, k: i64) {
        match k {
            0 => {
                s.entry(Long).label("E").stop(105.0);
                s.exit(Long).label("X").stop(95.0).take(110.0);
            }
            1 => {
                s.exit(Long).label("X").stop(96.0).take(110.0);
            }
            _ => {}
        }
    }
    let mut b = Bench::of(bracket);
    b.broker.reference = false;
    let calls = b.bar(0, 100.0);
    let [Call::Group(legs)] = calls.as_slice() else { panic!("one order list: {calls:?}") };
    let shape: Vec<_> = legs
        .iter()
        .map(|(handle, l)| {
            (
                handle.as_str(),
                l.order_type.clone(),
                l.reduce_only,
                l.parent,
                l.contingency,
                l.linked.clone(),
            )
        })
        .collect();
    assert_eq!(
        shape,
        [
            ("E#1", OrderType::Stop, false, None, None, vec![]),
            ("X#2", OrderType::Stop, true, Some(0), Some(ContingencyType::Oco), vec![2]),
            ("X#3", OrderType::Limit, true, Some(0), Some(ContingencyType::Oco), vec![1]),
        ],
        "never a reduce-only order resting while flat"
    );
    assert_eq!(
        b.bar(1, 100.0),
        [modify("X#2", 1.0, None, Some(96.0)), modify("X#3", 1.0, Some(110.0), None)],
        "the children move in place"
    );
}

#[test]
fn live_an_exit_issued_after_its_entry_was_sent_waits_for_the_fill() {
    fn later(s: &mut Tactics<'_>, k: i64) {
        match k {
            0 => {
                s.entry(Long).label("E").stop(105.0);
            }
            1 => {
                s.exit(Long).label("X").stop(95.0);
            }
            _ => {}
        }
    }
    let mut b = Bench::of(later);
    b.broker.reference = false;
    assert_eq!(
        b.bar(0, 100.0),
        [place("E#1", 1, 1.0, stop(105.0))],
        "an entry alone is sent at the end of its pass"
    );
    assert_eq!(b.bar(1, 100.0), [], "no leg can join an order already sent");
    assert_eq!(b.fill("E#1", 1.0, 105.0), [leg(None, "X#2", -1, 1.0, stop(95.0))]);
}

#[test]
fn a_group_member_s_fill_cancels_the_rest() {
    fn grouped(s: &mut Tactics<'_>, k: i64) {
        if k == 0 {
            s.entry(Long).label("A").limit(98.0).group(GName);
            s.entry(Short).label("B").limit(105.0).group(GName);
        }
    }
    let mut b = Bench::of(grouped);
    b.bar(0, 100.0);
    assert_eq!(b.fill("A#1", 1.0, 98.0), [cancel("B#2")]);
}

#[test]
fn cancel_by_name_and_all() {
    fn pulls(s: &mut Tactics<'_>, k: i64) {
        match k {
            0 => {
                s.entry(Long).label("A").stop(110.0);
                s.order(Short).label("F").limit(120.0);
            }
            1 => s.cancel(Long),
            2 => s.cancel_all(),
            _ => {}
        }
    }
    let mut b = Bench::of(pulls);
    b.bar(0, 100.0);
    assert_eq!(b.bar(1, 100.0), [cancel("A#1")]);
    assert_eq!(b.bar(2, 100.0), [cancel("F#2")], "a cancelled order is not cancelled twice");
}

#[test]
fn the_fills_a_day_cap_cancels_closes_and_blocks_the_day() {
    fn trade(s: &mut Tactics<'_>, k: i64) {
        match k {
            0 => {
                s.entry(Long).label("A");
            }
            1 => {
                s.entry(Short).label("B");
                s.order(Long.part(2)).label("F").stop(150.0);
            }
            _ => {
                s.entry(Long.part(3)).label("C");
            }
        }
    }
    let mut b = bench(trade, |r| r.fills_a_day(2));
    b.bar(0, 100.0);
    b.fill("A#1", 1.0, 100.0);
    b.bar(1, 100.0);
    assert_eq!(
        b.fill("B#2", 2.0, 101.0),
        [cancel("F#3"), close_order("cap close#4", 1, 1.0)],
        "the reversal is the day's second fill"
    );
    assert_eq!(b.bar(2, 101.0), [], "no verb acts again that day");
    let day = vike_model::MS_PER_DAY / BAR_MS;
    assert_eq!(
        b.bar(day, 101.0),
        [place("C#5", 1, 1.0, MARKET)],
        "the next day it does, the cap's close (still resting here) taken off the short it adds"
    );
}

#[test]
fn the_trading_window_and_its_last_bar() {
    // a name per bar, as `format!("F{k}")` named one before
    fn every(s: &mut Tactics<'_>, k: i64) {
        s.order(Long.part(k as u32)).label(&format!("F{k}"));
    }
    fn after(s: &mut Tactics<'_>, k: i64) {
        s.order(Short.part(k as u32)).label(&format!("R{k}"));
    }
    let rule = Script { after_fill: after, ..script(every) };
    let mut b = Bench::new(
        RuleRun::new(rule, vike_marketdata::Symbol::new(SYMBOL))
            .trade_size(vike_model::order_units(1.0))
            .trading(BAR_MS, 3 * BAR_MS),
    );
    assert_eq!(b.bar(0, 100.0), [], "before the window");
    assert_eq!(b.bar(1, 100.0), [place("F1#1", 1, 1.0, MARKET)]);
    assert_eq!(b.bar(2, 100.0), [place("F2#2", 1, 1.0, MARKET)]);
    let last = common::bar(3, 100.0);
    let fill = vike_model::Fill {
        side: 1,
        size: 1.0,
        price: 100.0,
        commission: 0.0,
        timestamp: 3 * BAR_MS,
        is_maker: false,
        symbol: SYMBOL.into(),
        mode: vike_model::FillMode::NextOpen,
        order_strategy_id: Some(b.broker.id_of("F2#2").0),
        rebalance_strategy_id: None,
    };
    b.broker.position = 1.0;
    b.run.on_fill_within(&mut b.broker, &fill, &last);
    assert_eq!(
        std::mem::take(&mut b.broker.calls),
        [place("R3#3", -1, 1.0, MARKET)],
        "a fill inside the window's last bar makes the rule act there"
    );
    assert_eq!(b.bar(3, 100.0), [], "on the window's last bar itself, nothing");
}

/// A rule reads its run's window and tick, and the four switches go in and come out as one value.
#[test]
fn a_rule_reads_the_runs_window_and_tick_and_the_switches_are_one_value() {
    fn reads(s: &mut Tactics<'_>, _k: i64) {
        assert_eq!((s.window(), s.tick()), (Some((BAR_MS, 3 * BAR_MS)), TICK));
    }
    Bench::new(
        RuleRun::new(script(reads), vike_marketdata::Symbol::new(SYMBOL))
            .trade_size(vike_model::order_units(1.0))
            .trading(BAR_MS, 3 * BAR_MS),
    )
    .bar(0, 100.0);
    fn unbounded(s: &mut Tactics<'_>, _k: i64) {
        assert_eq!(s.window(), None, "a run with no window states none");
    }
    Bench::of(unbounded).bar(0, 100.0);

    let run = || {
        RuleRun::new(script(quiet), vike_marketdata::Symbol::new(SYMBOL))
            .trade_size(vike_model::order_units(1.0))
    };
    assert_eq!(run().options(), RuleRunOptions::OFF);
    let set = RuleRunOptions { bound_exits: true, fills_a_day: Some(3), ..RuleRunOptions::OFF };
    assert_eq!(run().bound_exits(true).fills_a_day(3).options(), set, "the builders' own value");
    let all = RuleRunOptions { stacked_closes: true, touch_at_market: true, ..set };
    assert_eq!(run().with(all).options(), all);
    assert_eq!(
        run().with(all).with(RuleRunOptions::OFF).options(),
        RuleRunOptions::OFF,
        "a cap lifted"
    );
}

#[test]
fn after_fill_runs_for_a_fill_inside_the_bar_under_way_only() {
    fn enter(s: &mut Tactics<'_>, k: i64) {
        if k == 0 {
            s.entry(Long).label("A");
            s.exit(Long).label("X").take(101.0);
        }
    }
    fn turn(s: &mut Tactics<'_>, _k: i64) {
        if s.position() == 0.0 {
            s.entry(Short).label("B");
        }
    }
    let mut b = Bench::new(
        RuleRun::new(
            Script { after_fill: turn, ..script(enter) },
            vike_marketdata::Symbol::new(SYMBOL),
        )
        .trade_size(vike_model::order_units(1.0)),
    );
    b.bar(0, 100.0);
    // the owner's ruling of 2026-11-30 (S8): the close fill is stamped at the closed bar's END, `BAR_MS`, the stamp of
    // the fill inside the next bar below; only its mode tells it apart, and after it nothing runs
    assert_eq!(b.fill_at_close("A#1", 1.0, 100.0), [], "a fill at the closed bar's close");
    assert_eq!(
        b.fill_at("X#2", 1.0, 101.0, BAR_MS),
        [place("B#3", -1, 1.0, MARKET)],
        "inside the bar under way, at the same stamp"
    );
    assert_eq!(b.run.rule().reruns, [0], "it read the last bar the seam shows");
}

/// `after_fill` starts on the run's own symbol whichever book the fill was for: after a fill of the own book (the
/// pass is there already) and after a fill of another symbol's (the pass moves back), an order it issues without
/// `on` is the own symbol's, sent at the pass's end.
#[test]
fn after_fill_starts_on_the_runs_own_symbol_whichever_book_filled() {
    fn both(s: &mut Tactics<'_>, k: i64) {
        if k == 0 {
            let y = s.symbol_of("Y").expect("the run trades Y");
            s.order(Long).label("A");
            s.on(y).order(Long.part(2)).label("L");
        }
    }
    fn hedge(s: &mut Tactics<'_>, _k: i64) {
        assert_eq!(s.symbol(), SymbolId::OWN, "every hook starts on the run's own symbol");
        s.order(Short).label("H");
    }
    let mut b = Bench::new(
        RuleRun::new(
            Script { after_fill: hedge, ..script(both) },
            vike_marketdata::Symbol::new(SYMBOL),
        )
        .trades(&["Y"])
        .trade_size(vike_model::order_units(1.0)),
    );
    assert_eq!(b.bar(0, 100.0), [place("A#1", 1, 1.0, MARKET), on_y(place("L#2", 1, 1.0, MARKET))]);
    assert_eq!(
        b.fill("A#1", 1.0, 100.0),
        [place("H#3", -1, 1.0, MARKET)],
        "after a fill of the own book"
    );
    assert_eq!(
        b.fill_on("Y", "L#2", 1.0, 100.0),
        [modify("H#3", 1.0, None, None)],
        "after a fill of Y's book the same name is the own book's order again, not a new one on Y"
    );
    assert_eq!(b.run.rule().reruns, [0, 0], "it ran after each");
}

#[test]
fn an_order_s_end_takes_it_off_the_book_and_its_waiting_exit_dies() {
    fn refused(s: &mut Tactics<'_>, k: i64) {
        match k {
            0 => {
                s.entry(Long).label("E").stop(105.0);
                s.exit(Long).label("X").stop(95.0);
            }
            1 => {
                s.entry(Long).label("E");
            }
            _ => {}
        }
    }
    let run = |end: bool| {
        let mut b = bench(refused, |r| r.bound_exits(true));
        b.bar(0, 100.0);
        if end {
            let error = vike_errors::NestedError::new(vike_errors::ErrorCode::UNSTATED);
            b.end("E#1", OrderEventKind::Rejected { error, cause: None });
        }
        b.bar(1, 100.0);
        b.fill("E#2", 1.0, 100.0)
    };
    assert_eq!(run(true), [], "the exit waiting for the refused entry died with it");
    assert_eq!(
        run(false),
        [leg(None, "X#3", -1, 1.0, stop(95.0))],
        "without the end the exit still waits for the name, and arms on its next entry"
    );
}

#[test]
fn a_fill_no_order_made_only_closes_lots() {
    fn guarded(s: &mut Tactics<'_>, k: i64) {
        if k == 0 {
            s.entry(Long).label("A");
        }
        if k == 1 {
            s.exit(Long).label("X").stop(95.0);
        }
    }
    let mut b = Bench::of(guarded);
    b.bar(0, 100.0);
    b.fill("A#1", 1.0, 100.0);
    b.bar(1, 100.0);
    assert_eq!(
        b.fill_side(None, -1, 1.0, 90.0, 2 * BAR_MS),
        [cancel("X#2")],
        "the engine's margin call empties the lot, and its exit dies"
    );
    assert_eq!(b.run.rule().reruns, [0], "the rule ran after its entry's fill, not after this one");
}

#[test]
fn reads_lots_first_in_first_out_and_their_average() {
    fn three(s: &mut Tactics<'_>, k: i64) {
        match k {
            0 => {
                s.entry(Long).label("A");
            }
            1 => {
                s.entry(Long.part(2)).label("B");
            }
            2 => {
                s.entry(Short).label("S").size(1.0);
            }
            _ => {}
        }
    }
    let mut b =
        bench(three, |r| r.defaults(RuleDefaults { entries_max: 2, ..RuleDefaults::PLAIN }));
    b.bar(0, 100.0);
    b.fill("A#1", 1.0, 10.0);
    b.bar(1, 100.0);
    b.fill("B#2", 1.0, 11.0);
    // the engine's own average, which the lots' must not be read from
    b.broker.avg = 99.0;
    b.bar(2, 100.0);
    b.fill("S#3", 3.0, 12.0);
    b.bar(3, 100.0);
    let rule = b.run.rule();
    assert!(rule.seen[0].2.is_nan(), "flat, the average is NaN");
    assert_eq!(rule.seen[1].2, 10.0, "one lot, its own price");
    assert_eq!(rule.seen[2], (2, 2.0, 10.5), "two lots, their average");
    let lots: Vec<_> = rule.lots[3].0.iter().map(|l| (l.name, l.side, l.qty, l.price)).collect();
    assert_eq!(
        lots,
        [(Name::from(Short), Short, 1.0, 12.0)],
        "the reversal closed both lots and opened the rest"
    );
    let named: Vec<_> = rule.lots[2].0.iter().map(|l| l.name).collect();
    assert_eq!(named, [Name::from(Long), Long.part(2)], "each lot is named by its entry's name");
}

/// A label is display only (the owner's ruling of 2026-12-02): two orders shown by one label and named apart
/// are two orders, each moved and cancelled by its own name, never by the text they share.
#[test]
fn two_orders_of_one_label_and_two_names_stay_two() {
    fn twins(s: &mut Tactics<'_>, k: i64) {
        match k {
            0 => {
                s.entry(Long).label("same").limit(99.0);
                s.entry(Long.part(2)).label("same").limit(98.0);
            }
            1 => {
                s.entry(Long).label("same").limit(97.0);
                s.cancel(Long.part(2));
            }
            _ => {}
        }
    }
    let mut b =
        bench(twins, |r| r.defaults(RuleDefaults { entries_max: 2, ..RuleDefaults::PLAIN }));
    assert_eq!(
        b.bar(0, 100.0),
        [place("same#1", 1, 1.0, limit(99.0)), place("same#2", 1, 1.0, limit(98.0))],
        "one label, two orders"
    );
    assert_eq!(
        b.bar(1, 100.0),
        [modify("same#1", 1.0, Some(97.0), None), cancel("same#2")],
        "the first moves under its own name, the second is cancelled under its own"
    );
}

/// `RuleRun::order_name` reads the rule's name of an order its books hold, by the order's id: an entry,
/// an exit's leg, a close; `None` for an id no book holds, and for one the run forgot (a filled order).
#[test]
fn order_name_reads_the_rules_name_of_an_order_by_its_id() {
    fn named(s: &mut Tactics<'_>, k: i64) {
        match k {
            0 => {
                s.entry(Long).label("long");
                s.exit(Long).label("guard").stop(95.0);
            }
            1 => {
                s.close(Long);
            }
            _ => {}
        }
    }
    let name = |b: &Bench, handle: &str| b.run.order_name(b.broker.id_of(handle).0);
    let mut b = Bench::of(named);
    b.bar(0, 100.0);
    assert_eq!(name(&b, "long#1"), Some("long".to_string()));
    assert_eq!(name(&b, "guard#2"), Some("guard".to_string()), "an exit's leg is its exit's name");
    let unknown = vike_model::OrderStrategyId::new(9).expect("an id");
    assert_eq!(b.run.order_name(unknown), None, "an id no book holds");
    b.fill("long#1", 1.0, 100.0);
    assert_eq!(name(&b, "long#1"), None, "filled whole, it is forgotten: read it before the fill");
    b.bar(1, 100.0);
    assert_eq!(name(&b, "drop long#3"), Some("drop long".to_string()), "a close's name");
}

/// The lots match by SYMBOL, as the closed-trade ledger's do: a fill of another symbol (here an
/// engine's own close of a position the rule does not trade) closes none of the rule's lots.
#[test]
fn a_fill_of_another_symbol_leaves_the_lots() {
    fn one(s: &mut Tactics<'_>, k: i64) {
        if k == 0 {
            s.entry(Long).label("A");
        }
    }
    let mut b = Bench::of(one);
    b.bar(0, 100.0);
    b.fill("A#1", 1.0, 10.0);
    let other = vike_model::Fill {
        side: -1,
        size: 1.0,
        price: 11.0,
        commission: 0.0,
        timestamp: BAR_MS,
        is_maker: false,
        symbol: "OTHER".into(),
        mode: vike_model::FillMode::NextOpen,
        order_strategy_id: None,
        rebalance_strategy_id: None,
    };
    vike_model::Strategy::on_fill(&mut b.run, &mut b.broker, &other);
    b.bar(1, 100.0);
    let lots: Vec<_> = b.run.rule().lots[1].0.iter().map(|l| (l.name, l.qty)).collect();
    assert_eq!(lots, [(Name::from(Long), 1.0)], "the other symbol's fill is not this rule's");
}

#[test]
fn a_resting_entry_on_the_position_s_side_asks_only_what_it_asked() {
    fn resize(s: &mut Tactics<'_>, k: i64) {
        match k {
            0 => {
                s.entry(Short).label("S");
            }
            1 => {
                s.entry(Long).label("P").stop(110.0);
                s.order(Long.part(2)).label("F").size(2.0);
            }
            _ => {}
        }
    }
    let mut b = Bench::of(resize);
    b.bar(0, 100.0);
    b.fill("S#1", 1.0, 100.0);
    assert_eq!(
        b.bar(1, 100.0),
        [place("P#2", 1, 2.0, stop(110.0)), place("F#3", 1, 2.0, MARKET)],
        "facing the short it adds it"
    );
    assert_eq!(b.fill("F#3", 2.0, 100.0), [modify("P#2", 1.0, None, None)], "now long, it asks 1");
}

#[test]
fn a_rule_is_object_safe_and_side_reads_through_snaps() {
    let rules: Vec<Box<dyn vike_tactics::Rule>> = vec![Box::new(script(quiet))];
    assert_eq!(rules.len(), 1);
    fn snaps(s: &mut Tactics<'_>, _k: i64) {
        assert_eq!(
            (s.snap_stop(OrderSide::Long, 10.001), s.snap_stop(OrderSide::Short, 10.001)),
            (10.01, 10.0)
        );
        assert_eq!(
            (s.snap_limit(OrderSide::Long, 10.001), s.snap_limit(OrderSide::Short, 10.001)),
            (10.0, 10.01)
        );
    }
    Bench::of(snaps).bar(0, 100.0);
}

/// `Tactics::sizing`: the equity, the header's commission and the run's slippage and quantity step,
/// sized by the percent-of-equity law; a boxed rule (what a table of rules hands out) runs as it is.
#[test]
fn sizing_reads_the_header_and_the_run_and_a_boxed_rule_runs() {
    use vike_model::Strategy;
    fn sizes(s: &mut Tactics<'_>, _k: i64) {
        let sizing = s.sizing();
        assert_eq!((sizing.equity(), sizing.qty_step()), (1_000.0, Some(0.001)));
        assert_eq!(
            (sizing.slipped(Long, 100.0), sizing.slipped(Short, 100.0)),
            (100.0 + 0.02, 100.0 - 0.02)
        );
        // 500 over one unit of 100 with 0.1% on it, 4.995004..., floored to the step
        let half = vike_model::percent_of_equity(50.0);
        assert_eq!(sizing.order_units_for(half, 100.0), Ok(4.995));
        let cash = sizing.order_units_for(vike_model::order_value(250.0), 100.0);
        assert_eq!((cash, sizing.floor(1.234_56)), (Ok(2.5), 1.234));
        let units = vike_model::order_units(0.5);
        assert_eq!(sizing.order_units_for(units, 100.0), Ok(0.5), "units as stated");
        // a risk size needs the entry's stop or ATR: handed back, never a NaN, and `.size` takes it as it is
        let risk = vike_model::percent_risk(1.0);
        assert_eq!(sizing.order_units_for(risk, 100.0), Err(risk), "no stop here");
        assert_eq!(vike_model::TradeSize::from(sizing.order_units_for(risk, 100.0)), risk);
        let small = vike_model::order_value(0.01);
        assert_eq!(sizing.order_units_for(small, 100.0), Ok(0.0), "under a lot");
        s.entry(Long).label("L").size(sizing.order_units_for(half, 100.0));
    }
    fn plain(s: &mut Tactics<'_>, _k: i64) {
        let sizing = s.sizing();
        assert_eq!(
            (sizing.qty_step(), sizing.slipped(Long, 100.0)),
            (None, 100.0),
            "nothing stated"
        );
        let half = vike_model::percent_of_equity(50.0);
        assert_eq!(sizing.order_units_for(half, 100.0), Ok(5.0), "no commission, no step");
    }
    let header = RuleDefaults { commission: Commission::percent(0.1), ..RuleDefaults::PLAIN };
    let boxed: Box<dyn vike_tactics::Rule + Send> = Box::new(script(sizes));
    let mut run = RuleRun::new(boxed, vike_marketdata::Symbol::new(SYMBOL))
        .trade_size(vike_model::order_units(1.0))
        .defaults(header)
        .slippage(0.02)
        .qty_step(0.001);
    let universe = common::universe(&run);
    let mut broker =
        common::Recorder { mark: 100.0, reference: true, universe, ..Default::default() };
    run.on_bar(&mut broker, &common::bar(0, 100.0));
    assert_eq!(broker.calls, [place("L#1", 1, 4.995, MARKET)], "the boxed rule sent its entry");
    Bench::of(plain).bar(0, 100.0);
}

#[test]
fn a_chase_is_a_pegged_order_and_an_iceberg_a_limit_showing_its_slice() {
    fn kinds(s: &mut Tactics<'_>, k: i64) {
        if k == 0 {
            s.entry(Long).label("C").chase();
            s.order(Short).label("O").chase();
            s.entry(Long.part(2)).label("I").size(30.0).limit(99.999).iceberg(10.0);
            s.order(Short.part(2)).label("J").size(3.0).limit(100.001).iceberg(1.0);
        }
    }
    assert_eq!(
        Bench::of(kinds).bar(0, 100.0),
        [
            place("C#1", 1, 1.0, CHASED),
            place("O#2", -1, 1.0, CHASED),
            place("I#3", 1, 30.0, OrderPlacement::Iceberg { price: 99.99, display: 10.0 }),
            place("J#4", -1, 3.0, OrderPlacement::Iceberg { price: 100.01, display: 1.0 }),
        ],
        "pegged to its own side with no offset; an iceberg's limit snaps as a limit does"
    );
}

#[test]
fn an_iceberg_of_zero_and_terms_no_kind_states_are_refused_by_name() {
    fn bad(s: &mut Tactics<'_>, k: i64) {
        match k {
            0 => {
                s.entry(Long).label("I").size(10.0).limit(99.0).iceberg(5.0);
            }
            1 => {
                s.entry(Long).label("I").size(10.0).limit(99.0).iceberg(0.0);
            }
            2 => {
                s.entry(Long.part(2)).label("A").iceberg(5.0);
                s.entry(Long.part(3)).label("B").stop(101.0).limit(99.0).iceberg(5.0);
                s.entry(Long.part(4)).label("C").limit(99.0).chase();
                s.order(Long.part(5)).label("D").chase().iceberg(1.0);
                s.order(Long.part(6)).label("E").limit(99.0).iceberg(f64::NAN);
            }
            _ => {}
        }
    }
    let mut b = Bench::of(bad);
    let iceberg = OrderPlacement::Iceberg { price: 99.0, display: 5.0 };
    assert_eq!(b.bar(0, 100.0), [place("I#1", 1, 10.0, iceberg)]);
    let refusal = Box::new(RefusalTacticsOrder::IcebergNoSlice { name: "I".into(), display: 0.0 });
    let hidden = RefusalTacticsOrder::RestingCancelled { refusal, label: "I".into() }.error_code();
    assert_eq!(
        b.bar(1, 100.0),
        [cancel("I#1"), Call::Deny { handle: "I#2".into(), qty: 10.0, error: hidden }],
        "a hidden order is denied by name, never dropped; as a re-issue it cancels the one resting"
    );
    let denied: Vec<(String, vike_errors::ErrorCode)> = b
        .bar(2, 100.0)
        .into_iter()
        .map(|c| match c {
            Call::Deny { handle, error, .. } => (handle, error),
            other => panic!("only refusals: {other:?}"),
        })
        .collect();
    let named = |name: &str| name.to_string();
    let want = [
        ("A#3", RefusalTacticsOrder::IcebergNotLimit { name: named("A"), display: 5.0 }),
        ("B#4", RefusalTacticsOrder::IcebergNotLimit { name: named("B"), display: 5.0 }),
        ("C#5", RefusalTacticsOrder::ChaseWithTerms { name: named("C") }),
        ("D#6", RefusalTacticsOrder::ChaseWithTerms { name: named("D") }),
        ("E#7", RefusalTacticsOrder::IcebergNoSlice { name: named("E"), display: f64::NAN }),
    ]
    .map(|(handle, refusal)| (handle.to_string(), refusal.error_code()));
    assert_eq!(denied, want, "each refused by name under an id of its own");
}

#[test]
fn a_pegged_order_is_replaced_never_modified() {
    fn again(s: &mut Tactics<'_>, k: i64) {
        match k {
            0 => {
                s.entry(Short).label("S");
            }
            1 | 2 => {
                s.entry(Long).label("C").chase();
            }
            3 => {
                s.order(Long.part(2)).label("F").size(2.0);
            }
            _ => {}
        }
    }
    let mut b = Bench::of(again);
    b.bar(0, 100.0);
    b.fill("S#1", 1.0, 100.0);
    assert_eq!(b.bar(1, 100.0), [place("C#2", 1, 2.0, CHASED)], "facing the short it adds it");
    assert_eq!(
        b.bar(2, 100.0),
        [],
        "the same order again sends nothing (the seam modifies no peg)"
    );
    assert_eq!(b.bar(3, 100.0), [place("F#3", 1, 2.0, MARKET)]);
    assert_eq!(
        b.fill("F#3", 2.0, 100.0),
        [cancel("C#2"), place("C#4", 1, 1.0, CHASED)],
        "now long, it asks 1: placed anew under a new id, never modified"
    );
}

#[test]
fn live_an_exit_issued_with_a_chased_entry_waits_for_its_fill() {
    fn chased(s: &mut Tactics<'_>, k: i64) {
        if k == 0 {
            s.entry(Long).label("E").chase();
            s.exit(Long).label("X").stop(95.0);
        }
    }
    let mut b = Bench::of(chased);
    b.broker.reference = false;
    assert_eq!(
        b.bar(0, 100.0),
        [place("E#1", 1, 1.0, CHASED)],
        "an order list's leg carries no peg: the entry goes alone"
    );
    assert_eq!(b.fill("E#1", 1.0, 100.0), [leg(None, "X#2", -1, 1.0, stop(95.0))]);
}

// ---- several symbols (`RuleRun::trades`, `Tactics::on`) ----

/// `call` on the symbol `Y`, the run's second.
fn on_y(call: Call) -> Call {
    Call::On("Y".to_string(), Box::new(call))
}

#[test]
fn on_moves_the_verbs_to_another_symbol_until_the_hook_ends() {
    fn two(s: &mut Tactics<'_>, k: i64) {
        assert_eq!(s.symbol(), SymbolId::OWN, "each hook starts on the run's own symbol");
        let y = s.symbol_of("Y").expect("the run trades Y");
        match k {
            0 => {
                s.order(Long).label("A");
                s.on(y).order(Long.part(2)).label("L").limit(99.0);
                s.order(Short).label("M");
                assert_eq!(s.symbol(), y, "on holds until the next on");
                s.on(SymbolId::OWN).order(Short.part(2)).label("B");
            }
            1 => {
                s.order(Long.part(3)).label("C");
                let own = s.symbol_of(SYMBOL).expect("the run's own symbol");
                s.on(own).order(Long.part(4)).label("D");
            }
            _ => {}
        }
    }
    let mut b = bench(two, |r| r.trades(&["Y"]));
    assert_eq!(
        b.bar(0, 100.0),
        [
            place("A#1", 1, 1.0, MARKET),
            on_y(place("L#2", 1, 1.0, limit(99.0))),
            on_y(place("M#3", -1, 1.0, MARKET)),
            place("B#4", -1, 1.0, MARKET),
        ],
        "an id names one order of the mount, whatever its symbol: one count for every symbol"
    );
    assert_eq!(
        b.bar(1, 100.0),
        [place("C#5", 1, 1.0, MARKET), place("D#6", 1, 1.0, MARKET)],
        "OWN and the run's own symbol's id both name it"
    );
}

#[test]
fn a_fill_goes_to_its_symbols_book_and_an_end_to_the_book_of_its_id() {
    fn guarded(s: &mut Tactics<'_>, k: i64) {
        let y = s.symbol_of("Y").expect("the run trades Y");
        match k {
            0 => {
                s.on(y).entry(Long).label("L");
                s.exit(Long).label("L").stop(95.0);
                s.entry(Long.part(2)).label("W").limit(90.0);
            }
            1 => {
                assert_eq!((s.position(), s.position_of(y)), (0.0, 1.0));
                assert!(s.open_trades().is_empty(), "the run's own book holds none of Y's lots");
                let lots: Vec<_> = s.on(y).open_trades().iter().map(|l| l.name).collect();
                assert_eq!((lots, s.position()), (vec![Name::from(Long)], 1.0));
                s.entry(Long.part(2)).label("W").limit(90.0);
            }
            _ => {}
        }
    }
    let two = |r: RuleRun<Script>| {
        r.trades(&["Y"]).defaults(RuleDefaults { entries_max: 2, ..RuleDefaults::PLAIN })
    };
    let mut b = bench(guarded, two);
    assert_eq!(
        b.bar(0, 100.0),
        [
            on_y(place("L#1", 1, 1.0, MARKET)),
            on_y(leg(None, "L#2", -1, 1.0, stop(95.0))),
            on_y(place("W#3", 1, 1.0, limit(90.0))),
        ]
    );
    assert_eq!(b.fill_on("Y", "L#1", 1.0, 100.0), []);
    b.end(
        "W#3",
        OrderEventKind::Canceled { cause: vike_model::events::CancelCause::Venue, error: None },
    );
    assert_eq!(
        b.bar(1, 100.0),
        [on_y(place("W#4", 1, 1.0, limit(90.0)))],
        "its end took W#3 off Y's book: named again, it is placed anew, not modified"
    );
    assert_eq!(b.fill_on("Y", "L#2", 1.0, 95.0), [], "Y's stop fills on Y's book");
}

#[test]
fn a_run_states_its_tick_step_and_slippage_for_its_own_symbol_alone() {
    fn sizes(s: &mut Tactics<'_>, k: i64) {
        if k == 0 {
            let own = s.sizing();
            let own = (own.qty_step(), own.slipped(Long, 100.0), s.tick());
            assert_eq!(own, (Some(0.5), 100.25, TICK));
            let y = s.symbol_of("Y").expect("the run trades Y");
            let other = s.on(y).sizing();
            assert_eq!(
                (other.qty_step(), other.slipped(Long, 100.0), s.tick()),
                (None, 100.0, None),
                "another symbol takes the broker's grid (none here) and no slippage"
            );
        }
    }
    let mut b = bench(sizes, |r| r.trades(&["Y"]).qty_step(0.5).slippage(0.25));
    assert_eq!(b.bar(0, 100.0), []);
}

/// The size an entry or a free order takes (the trade-size spec of 2026-12-17): the run's (10% of equity unless the
/// run states another) or its own, worked out when it is lowered at the price it enters at (the mark for a market
/// order, its level for a limit), floored to the lot step; a `percent_risk` entry sized by the stop its exit states in
/// the same pass, a `percent_risk_atr` one by the ATR of the symbol's own bars; one with no size refused by name,
/// never sent as 0. The recorder's equity is 1,000.
#[test]
fn a_size_is_worked_out_at_the_entrys_price_and_refused_by_name_without_one() {
    use vike_model::{order_value, percent_risk, percent_risk_atr};
    let denied = |calls: &[Call], at: &str, why: RefusalTacticsOrder| {
        let want = why.error_code();
        assert!(
            matches!(calls, [Call::Deny { handle, error, .. }] if handle == at && *error == want),
            "{calls:?}"
        );
    };
    // `bench` pins one unit; these take the run's own default, 10% of equity
    let ten_percent = |run: RuleRun<Script>| run.trade_size(vike_model::TRADE_SIZE_DEFAULT);

    // the run's 10% at the mark, and money at a limit's level
    fn priced(s: &mut Tactics<'_>, _k: i64) {
        assert_eq!(s.size(), vike_model::TRADE_SIZE_DEFAULT, "the size the run resolved");
        s.entry(Long).label("P");
        s.order(Short.part(2)).label("V").size(vike_model::order_value(250.0)).limit(125.0);
    }
    let mut b = bench(priced, ten_percent);
    assert_eq!(
        b.bar(0, 100.0),
        [place("P#1", 1, 1.0, MARKET), place("V#2", -1, 2.0, limit(125.0))]
    );

    // under one lot: refused, never sent as 0
    fn small(s: &mut Tactics<'_>, _k: i64) {
        s.entry(Long).label("L").size(vike_model::order_value(50.0));
    }
    let mut b = bench(small, |run| run.qty_step(1.0));
    let size = order_value(50.0).to_string();
    let below = RefusalTacticsOrder::SizeBelowLot { name: "L".into(), size, price: 100.0 };
    denied(&b.bar(0, 100.0), "L#1", below);

    // the loss to the stop the entry's exit states: 1% of 1,000 over 100 - 95
    fn risked(s: &mut Tactics<'_>, _k: i64) {
        s.entry(Long).label("R").size(vike_model::percent_risk(1.0));
        s.exit(Long).label("G").stop(95.0);
    }
    let mut b = bench(risked, ten_percent);
    assert_eq!(
        b.bar(0, 100.0),
        [place("R#1", 1, 2.0, MARKET), leg(None, "G#2", -1, 2.0, stop(95.0))]
    );

    // a stop in percent of the entry's price: 2% of 100
    fn risked_pct(s: &mut Tactics<'_>, _k: i64) {
        s.entry(Long).label("R").size(vike_model::percent_risk(1.0));
        s.exit(Long).label("G").percent_stop(2.0);
    }
    let mut b = bench(risked_pct, ten_percent);
    assert_eq!(b.bar(0, 100.0), [place("R#1", 1, 5.0, MARKET)]);

    // no stop, and a stop on the entry's own side
    fn unstopped(s: &mut Tactics<'_>, _k: i64) {
        s.entry(Long).label("N").size(vike_model::percent_risk(1.0));
    }
    let size = percent_risk(1.0).to_string();
    let needs = RefusalTacticsOrder::SizeNeedsStop { name: "N".into(), size: size.clone() };
    denied(&bench(unstopped, ten_percent).bar(0, 100.0), "N#1", needs);
    fn above(s: &mut Tactics<'_>, _k: i64) {
        s.entry(Long).label("W").size(vike_model::percent_risk(1.0));
        s.exit(Long).label("G").stop(105.0);
    }
    let wrong = RefusalTacticsOrder::SizeStopWrongSide {
        name: "W".into(),
        size,
        stop: 105.0,
        price: 100.0,
    };
    denied(&bench(above, ten_percent).bar(0, 100.0), "W#1", wrong);

    // one ATR of the symbol's own bars: none before its two bars, then (0 + 2) / 2 = 1 at the mark 101
    fn by_atr(s: &mut Tactics<'_>, k: i64) {
        if k >= 1 {
            s.entry(Long).label("A").size(vike_model::percent_risk_atr(1.0, 2));
        }
    }
    let mut b = bench(by_atr, ten_percent);
    assert!(b.bar(0, 100.0).is_empty());
    let size = percent_risk_atr(1.0, 2).to_string();
    denied(&b.bar(1, 102.0), "A#1", RefusalTacticsOrder::SizeNeedsAtr { name: "A".into(), size });
    assert_eq!(b.bar(2, 101.0), [place("A#2", 1, 10.0, MARKET)]);
}
