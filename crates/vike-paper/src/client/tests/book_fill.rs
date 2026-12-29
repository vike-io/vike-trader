//! The book options (`client/book_fill.rs`): off, a book takes no L2 book and judges nothing on a print, as before;
//! with the walk, an order is priced by consuming the last book handed; with a queue model, a resting limit fills only
//! the excess of a print at its price past the size ahead of it (a reduce-only one's never past its position, R33), and
//! a raised size joins the back again. The fills
//! against the simulator itself are `crates/vike-simulator/tests/r7_gate.rs`'s tick rows.

use super::support::drain;
use super::*;
use vike_execution::ExecutionClient;
use vike_fills::queue_model::QueueModelKind;
use vike_marketdata::{L2Book, L2BookLevel};
use vike_model::Venue;
use vike_model::events::{CancelCause, Event};
use vike_model::{OrderRequest, OrderType};
use vike_order_sessions::test_support::{key, table};

const SYMBOL: &str = "BTCUSDT";

fn paper() -> ExecutionClientPaper {
    ExecutionClientPaper::new(Venue::Sim, SYMBOL, 0.0, 0.0, 0.0)
}

fn order(id: &str, side: i32, qty: f64, kind: OrderType, price: Option<f64>) -> OrderRequest {
    OrderRequest {
        order_client_id: key(id),
        venue: Venue::Sim,
        symbol: SYMBOL.into(),
        side,
        qty,
        order_type: kind,
        price,
        timestamp: 1,
        ..Default::default()
    }
}

/// A snapshot of `bids` and `asks`, `(price, size)` each, best first.
fn book(bids: &[(f64, f64)], asks: &[(f64, f64)]) -> Arc<L2Book> {
    let level = |&(p, q): &(f64, f64)| L2BookLevel::new(p, q);
    let mut b = L2Book::new(0.01);
    b.apply_snapshot(
        1,
        &bids.iter().map(level).collect::<Vec<_>>(),
        &asks.iter().map(level).collect::<Vec<_>>(),
    );
    Arc::new(b)
}

fn print(c: &mut ExecutionClientPaper, at: i64, price: f64, size: f64) {
    c.on_tick_trade_key(Symbol::new(SYMBOL), price, size, at);
}

/// `(size, price, timestamp)` of every fill so far.
fn fills(c: &ExecutionClientPaper) -> Vec<(f64, f64, i64)> {
    c.fills.lock().unwrap().iter().map(|f| (f.size, f.price, f.timestamp)).collect()
}

#[test]
fn a_book_with_no_book_option_takes_no_book_and_judges_nothing_on_a_print() {
    let mut c = paper();
    assert!(!c.takes_l2_books(), "the core is told not to hand books");
    c.submit(&order("m", 1, 1.0, OrderType::Market, None), &table()).unwrap();
    drain(&mut c);
    c.on_l2_book(Symbol::new(SYMBOL), &book(&[(99.0, 5.0)], &[(100.0, 5.0)]));
    print(&mut c, 2, 99.5, 3.0);
    assert!(fills(&c).is_empty(), "a print judges no order, as before");
    assert!(c.terms.is_none(), "the book kept nothing for it");
    c.on_tick_quote_key(Symbol::new(SYMBOL), 99.0, 100.0, 3);
    assert_eq!(fills(&c), [(1.0, 100.0, 3)], "the quote clock fills it at the ask, as before");
}

#[test]
fn the_walk_fills_a_market_order_at_what_the_book_offers_on_the_next_print() {
    let mut c = paper().with_book_walk();
    assert!(c.takes_l2_books());
    let shown = book(&[(99.0, 5.0)], &[(100.0, 1.0), (100.5, 4.0)]);
    c.on_l2_book(Symbol::new(SYMBOL), &shown);
    c.submit(&order("m", 1, 2.0, OrderType::Market, None), &table()).unwrap();
    drain(&mut c);
    assert!(fills(&c).is_empty(), "no quote stands: it rests until a tick judges it");
    print(&mut c, 5, 99.9, 0.5);
    let want = vike_marketdata::book_taker_price(&shown, 1, 2.0, None).expect("the book covers it");
    assert_eq!(want, 100.25, "one at 100.00 and one at 100.50");
    let got = fills(&c);
    assert_eq!(got.len(), 1);
    assert_eq!((got[0].0, got[0].1.to_bits(), got[0].2), (2.0, want.to_bits(), 5));
}

#[test]
fn the_queue_fills_only_the_excess_past_the_front_and_the_rest_rests_on() {
    let mut c = paper().with_queue_model(QueueModelKind::RiskAverse, 0.0);
    c.on_l2_book(Symbol::new(SYMBOL), &book(&[(99.0, 5.0)], &[(101.0, 5.0)]));
    c.submit(&order("l", 1, 4.0, OrderType::Limit, Some(99.0)), &table()).unwrap();
    drain(&mut c);
    // five ahead: 7 at 99 fills 2, then 1 fills 1, then 5 fills the last 1
    print(&mut c, 2, 99.0, 7.0);
    assert!(drain(&mut c).iter().any(|e| matches!(e, Event::OrderPartiallyFilled(_))));
    print(&mut c, 3, 99.0, 1.0);
    print(&mut c, 4, 99.0, 5.0);
    assert_eq!(fills(&c), [(2.0, 99.0, 2), (1.0, 99.0, 3), (1.0, 99.0, 4)]);
    assert!(
        drain(&mut c).iter().any(|e| matches!(e, Event::OrderFilled(_))),
        "its last fill ends it"
    );
    assert!(c.pending.is_empty(), "nothing rests");
}

/// The pieces a queued limit fills in pay the schedule's per-order minimum once, as the simulator's queued lane does
/// (`vike_fills::broker_sim::commission` over the order's own running commissions).
#[test]
fn the_queues_pieces_pay_the_orders_minimum_once() {
    let sched = vike_model::CommissionSchedule::BpsWithFloor { bps: 0.2, min: 2.0 };
    let mut c = ExecutionClientPaper::with_commission_schedule(Venue::Sim, SYMBOL, 0.0, sched)
        .with_queue_model(QueueModelKind::RiskAverse, 0.0);
    c.on_l2_book(Symbol::new(SYMBOL), &book(&[(99.0, 5.0)], &[(101.0, 5.0)]));
    c.submit(&order("l", 1, 4.0, OrderType::Limit, Some(99.0)), &table()).unwrap();
    print(&mut c, 2, 99.0, 7.0);
    print(&mut c, 3, 99.0, 1.0);
    print(&mut c, 4, 99.0, 5.0);
    let commissions: Vec<f64> = c.fills.lock().unwrap().iter().map(|f| f.commission).collect();
    assert_eq!(commissions, [2.0, 0.0, 0.0], "the minimum, once, on the first piece");
}

#[test]
fn a_raised_size_joins_the_back_of_its_level_again() {
    let run = |raise: bool| {
        let mut c = paper().with_queue_model(QueueModelKind::RiskAverse, 0.0);
        c.on_l2_book(Symbol::new(SYMBOL), &book(&[(99.0, 10.0)], &[(101.0, 5.0)]));
        let placed = order("l", 1, 2.0, OrderType::Limit, Some(99.0));
        c.submit(&placed, &table()).unwrap();
        print(&mut c, 2, 99.0, 9.0); // the front 10 -> 1
        if raise {
            c.modify(&placed, &table(), Some(3.0), None).unwrap();
        }
        print(&mut c, 3, 99.0, 2.0);
        fills(&c)
    };
    assert_eq!(run(false), [(1.0, 99.0, 3)], "one ahead: 2 at 99 fills its excess");
    assert!(run(true).is_empty(), "raised, it is ten behind again");
}

/// A SELL limit of 3 at 101 (`reduce_only` or not) on a queue book five behind at its level, the book long `long`
/// (`ExecutionClient::on_position`); a print of 7 at 101 then gives it a partial of 2. The print's events, and the book.
fn sell_partial(long: f64, reduce_only: bool) -> (Vec<Event>, ExecutionClientPaper) {
    let mut c = paper().with_queue_model(QueueModelKind::RiskAverse, 0.0);
    c.on_position(Symbol::new(SYMBOL), long);
    c.on_l2_book(Symbol::new(SYMBOL), &book(&[(99.0, 5.0)], &[(101.0, 5.0)]));
    let exit = OrderRequest { reduce_only, ..order("x", -1, 3.0, OrderType::Limit, Some(101.0)) };
    c.submit(&exit, &table()).unwrap();
    drain(&mut c);
    print(&mut c, 2, 101.0, 7.0);
    (drain(&mut c), c)
}

/// Nothing rests and no id is left behind (a missed `unrest_key` leaks an id).
fn book_is_empty(c: &ExecutionClientPaper) -> bool {
    c.pending.is_empty() && c.ids.is_empty()
}

/// A reduce-only limit of `qty` on `side` at `price`.
fn reduce_only(id: &str, side: i32, qty: f64, price: f64) -> OrderRequest {
    OrderRequest { reduce_only: true, ..order(id, side, qty, OrderType::Limit, Some(price)) }
}

fn cancel_causes(events: &[Event]) -> Vec<CancelCause> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::OrderCanceled(x) => Some(x.cause),
            _ => None,
        })
        .collect()
}

/// R33 on a queue partial, as `judge` reads it at a whole fill: long 1, a reduce-only sell of 3 whose queue lets 2
/// through fills the 1 the position holds and its rest ends (`CancelCause::ReduceOnly`), never a short of 1.
#[test]
fn a_reduce_only_queue_partial_past_the_position_fills_the_position_and_ends_the_rest() {
    let (events, c) = sell_partial(1.0, true);
    assert_eq!(fills(&c), [(1.0, 101.0, 2)], "{events:?}");
    assert_eq!(cancel_causes(&events), [CancelCause::ReduceOnly], "{events:?}");
    assert_eq!(c.position, 0.0, "flat, not short");
    assert!(book_is_empty(&c), "nothing rests");
}

/// On a flat book a reduce-only queue partial fills nothing and ends (`CancelCause::ReduceOnly`); nothing rests.
#[test]
fn a_reduce_only_queue_partial_on_a_flat_book_fills_nothing_and_ends() {
    let (events, c) = sell_partial(0.0, true);
    assert!(fills(&c).is_empty(), "{events:?}");
    assert_eq!(cancel_causes(&events), [CancelCause::ReduceOnly], "{events:?}");
    assert_eq!(c.position, 0.0, "no short opened");
    assert!(book_is_empty(&c), "nothing rests");
}

/// A reduce-only queue partial the position covers (long 5, a partial of 2) fills exactly as the plain one does.
#[test]
fn a_covered_reduce_only_queue_partial_fills_as_the_plain_one() {
    let seen = |reduce_only: bool| {
        let (events, c) = sell_partial(5.0, reduce_only);
        (events, fills(&c), c.position)
    };
    let got = seen(true);
    assert_eq!(got.1, [(2.0, 101.0, 2)], "{:?}", got.0);
    assert_eq!(got.2, 3.0);
    assert_eq!(got, seen(false));
}

/// A reduce-only partial that leaves nothing for its order to close ends the order's rest at once, as `fill_many` ends
/// a capped order's rest, on a print that found the book flat too (where R33b's sweep ends nothing). Flat; a plain buy
/// of 5 at 100 rests first and a reduce-only sell of 5 at 100 after it; one print of 3 at 100 gives the buy 2 (long 2)
/// and the sell 3 capped to 2 (the first row) or exactly 2 (the second): flat again, and the sell's rest of 3 ends.
#[test]
fn a_reduce_only_queue_partial_that_leaves_nothing_to_close_ends_its_rest() {
    // (the seed depth, the bid level of the book handed): a book whose bid at 100 shows 1 (the buy one ahead, the sell
    // none: the book's 0 at its level), or no book (both one ahead, by the seed depth)
    for (seed, bid) in [(0.0, Some((100.0, 1.0))), (1.0, None)] {
        let mut c = paper().with_queue_model(QueueModelKind::RiskAverse, seed);
        if let Some(bid) = bid {
            c.on_l2_book(Symbol::new(SYMBOL), &book(&[bid], &[(101.0, 5.0)]));
        }
        c.submit(&order("b", 1, 5.0, OrderType::Limit, Some(100.0)), &table()).unwrap();
        c.submit(&reduce_only("r", -1, 5.0, 100.0), &table()).unwrap();
        drain(&mut c);
        print(&mut c, 2, 100.0, 3.0);
        let events = drain(&mut c);
        assert_eq!(fills(&c), [(2.0, 100.0, 2), (2.0, 100.0, 2)], "seed {seed}: {events:?}");
        assert_eq!(c.position, 0.0, "seed {seed}");
        assert_eq!(cancel_causes(&events), [CancelCause::ReduceOnly], "seed {seed}: {events:?}");
        assert!(c.resting(key("r")).is_none(), "seed {seed}: the sell's rest outlived it");
        assert_eq!(c.resting(key("b")).map(|o| o.size), Some(3.0), "seed {seed}: the buy rests on");
        assert_eq!((c.pending.len(), c.ids.len()), (1, 1), "seed {seed}");
    }
}

/// Long `long`, a PLAIN sell "x" of 3 at 101 five behind, a reduce-only sell stop "sl" of 2 at 90 (not reached) and a
/// reduce-only buy "rb" of 1 at 95 (the other side) resting; a print of 7 at 101 fills the plain sell's 2. The print's
/// events, and the book.
fn plain_partial_beside_exits(long: f64) -> (Vec<Event>, ExecutionClientPaper) {
    let mut c = paper().with_queue_model(QueueModelKind::RiskAverse, 0.0);
    c.on_position(Symbol::new(SYMBOL), long);
    c.on_l2_book(Symbol::new(SYMBOL), &book(&[(99.0, 5.0)], &[(101.0, 5.0)]));
    c.submit(&order("x", -1, 3.0, OrderType::Limit, Some(101.0)), &table()).unwrap();
    let stop = order("sl", -1, 2.0, OrderType::Stop, None);
    let stop = OrderRequest { reduce_only: true, trigger_price: Some(90.0), ..stop };
    c.submit(&stop, &table()).unwrap();
    c.submit(&reduce_only("rb", 1, 1.0, 95.0), &table()).unwrap();
    drain(&mut c);
    print(&mut c, 2, 101.0, 7.0);
    (drain(&mut c), c)
}

/// R33b on a queue partial whatever order's partial it is: long 2 and a PLAIN sell's partial of 2 closes it, so the
/// reduce-only sell stop (its closing side) ends; the reduce-only buy and the plain sell's rest of 1 rest on.
#[test]
fn a_plain_queue_partial_that_closes_the_position_ends_that_sides_reduce_only_orders() {
    let (events, c) = plain_partial_beside_exits(2.0);
    assert_eq!(fills(&c), [(2.0, 101.0, 2)], "{events:?}");
    assert_eq!(c.position, 0.0);
    assert_eq!(cancel_causes(&events), [CancelCause::ReduceOnly], "{events:?}");
    assert!(c.resting(key("sl")).is_none(), "the stop ends with its position");
    assert!(c.resting(key("rb")).is_some(), "the other side's rests on");
    assert_eq!(c.resting(key("x")).map(|o| o.size), Some(1.0), "the plain sell rests on at 1");
}

/// Its twin for a TURN: long 1 and the plain sell's partial of 2 leaves the book short 1, so the stop ends and the
/// reduce-only buy, which reduces the short now, rests on (the closing side is the one the pass FOUND).
#[test]
fn a_plain_queue_partial_that_turns_the_position_ends_the_closing_sides_reduce_only_orders() {
    let (events, c) = plain_partial_beside_exits(1.0);
    assert_eq!(fills(&c), [(2.0, 101.0, 2)], "{events:?}");
    assert_eq!(c.position, -1.0);
    assert_eq!(cancel_causes(&events), [CancelCause::ReduceOnly], "{events:?}");
    assert!(c.resting(key("sl")).is_none(), "the stop ends with its position");
    assert!(c.resting(key("rb")).is_some(), "the buy reduces the short: it rests on");
    assert_eq!(c.resting(key("x")).map(|o| o.size), Some(1.0), "the plain sell rests on at 1");
}

/// The queue twin of `two_reduce_only_stops_hit_in_one_bar_close_the_position_once` (`tests/reduce_only.rs`): long 3,
/// two reduce-only sells of 3 at 101, each five behind; one print of 7 gives each a partial of 2. The first fills 2,
/// the second the 1 left, and both rests end: flat, never short.
#[test]
fn two_reduce_only_queue_partials_on_one_print_close_the_position_once() {
    let mut c = paper().with_queue_model(QueueModelKind::RiskAverse, 0.0);
    c.on_position(Symbol::new(SYMBOL), 3.0);
    c.on_l2_book(Symbol::new(SYMBOL), &book(&[(99.0, 5.0)], &[(101.0, 5.0)]));
    c.submit(&reduce_only("a", -1, 3.0, 101.0), &table()).unwrap();
    c.submit(&reduce_only("b", -1, 3.0, 101.0), &table()).unwrap();
    drain(&mut c);
    print(&mut c, 2, 101.0, 7.0);
    let events = drain(&mut c);
    assert_eq!(fills(&c), [(2.0, 101.0, 2), (1.0, 101.0, 2)], "{events:?}");
    assert_eq!(cancel_causes(&events), [CancelCause::ReduceOnly; 2], "{events:?}");
    assert_eq!(c.position, 0.0);
    assert!(book_is_empty(&c), "nothing rests");
}
