//! An idle book KEEPS its bar's prices and makes the two references where they are read (`KeptBar`): every reader
//! (`last_taker`, `last_bar`) sees the bits the eager branch writes, whatever comes between (a quote with both sides
//! or one, a bar with sides, another symbol's bar, a bar whose quote window closes), live or history. Which bar is kept
//! is the idle word's (`busy`, `client/watched.rs`): every add door un-idles a settled book, and a state changed past
//! the door trips the word's law at the next bar.

use super::support::bar;
use super::*;
use crate::client::watched::{BUSY_KIND_LISTS, BUSY_KIND_RESTING, BUSY_TERMS};
use vike_execution::ExecutionClient;
use vike_model::Venue;

const SYMBOL: &str = "BTCUSDT";

/// The references as bits: a `-0.0` or a NaN payload that differs fails as loudly as a price.
type Bits = (Option<(u64, u64)>, Option<((u64, u64), (u64, u64), i64)>);

fn bits(c: &ExecutionClientPaper) -> Bits {
    let pair = |(a, b): (f64, f64)| (a.to_bits(), b.to_bits());
    (c.last_taker().map(pair), c.last_bar().map(|b| (pair(b.close), pair(b.open), b.window_start)))
}

/// A bar around `close` (a bar carries prices only: a quote reaches the book beside it, as its `sides`).
fn around(ts: i64, close: f64) -> Bar {
    bar(ts, close - 1.0, close + 2.0, close - 2.0, close)
}

/// A node's quote sides around `close` (what `post_only_reference` reads: each side's close).
fn sides(ts: i64, close: f64) -> BarSides {
    BarSides {
        bid: bar(ts, close - 1.1, close + 1.9, close - 2.1, close - 0.1),
        ask: around(ts, close + 0.1),
    }
}

/// One step of the run both books take.
enum Step {
    Bar(Bar),
    /// A node's bar at its stamp, closing at its price, with its quote sides (`sides`).
    Sides(i64, f64),
    Quote(f64, f64),
}

#[test]
fn a_kept_bar_reads_the_bits_the_eager_branch_writes() {
    // the eager twin takes the eager branch on every bar: its terms (a volume cap) keep it out of the idle one, and
    // a cap changes fills, never a reference
    let mut kept = ExecutionClientPaper::new(Venue::Binance, SYMBOL, 0.0, 0.0, 0.0);
    let mut eager =
        ExecutionClientPaper::new(Venue::Binance, SYMBOL, 0.0, 0.0, 0.0).with_volume_limit(0.5);
    let other = Bar { symbol: Some(Symbol::new("ETHUSDT")), ..bar(9, 1.0, 2.0, 0.5, 1.5) };
    let own = Bar { symbol: Some(Symbol::new(SYMBOL)), ..around(10, 101.0) };
    let steps = [
        Step::Quote(0.0, 99.0), // one side, before any bar: `quoted`, and still no reference
        Step::Bar(bar(1, 100.0, 102.0, 99.0, 101.0)), // its quote window closes: the eager branch on both
        Step::Bar(bar(2, 101.0, 103.0, 100.0, -0.0)), // kept
        Step::Bar(around(3, 102.0)),                  // kept
        Step::Bar(around(4, 103.0)),                  // kept
        Step::Quote(103.4, 103.6), // the taker the quote's, the bar still the kept one
        Step::Quote(0.0, 103.7),   // one side: the taker stays
        Step::Bar(bar(5, 104.0, 105.0, 103.0, 104.5)), // the quote window closes: the eager branch, the taker kept
        Step::Bar(bar(6, 104.5, 106.0, 104.0, 105.0)), // kept
        Step::Quote(0.0, 0.0),                         // no side at all
        Step::Bar(bar(7, 105.0, 106.0, 104.0, 105.5)), // the window closes
        Step::Bar(around(8, 106.0)),                   // kept
        Step::Bar(other),       // another symbol's bar: taker and bar unmoved
        Step::Bar(own),         // the book's own symbol by handle: kept
        Step::Sides(11, 107.5), // a node's bar: eager on both
        Step::Bar(bar(12, 108.0, 109.0, 107.0, 108.5)), // kept again
    ];
    assert_eq!(bits(&kept), bits(&eager), "before any bar");
    for (i, step) in steps.iter().enumerate() {
        for c in [&mut kept, &mut eager] {
            match step {
                Step::Bar(b) => c.on_bar(b),
                Step::Sides(ts, close) => {
                    let mid = bar(*ts, close - 0.5, close + 0.5, close - 1.5, *close);
                    c.on_bar_sides(&mid, Some(&sides(*ts, *close)));
                }
                Step::Quote(bid, ask) => {
                    c.on_tick_quote_key(Symbol::new(SYMBOL), *bid, *ask, 100 + i as i64)
                }
            }
        }
        assert!(eager.kept.is_none(), "step {i}: the twin keeps nothing");
        assert_eq!(bits(&kept), bits(&eager), "step {i}");
    }
    // the run took the kept branch where it says so, and ended on it
    assert!(kept.kept.is_some(), "the last bar was kept");
    assert_eq!(kept.last_taker(), Some((108.5, 108.5)));
}

/// An order of `kind` on the book's symbol, size 1: `price` a limit's price, `trigger` a trigger kind's trigger.
fn order(
    id: &str,
    kind: vike_model::OrderType,
    side: i32,
    price: Option<f64>,
    trigger: Option<f64>,
) -> vike_model::OrderRequest {
    vike_model::OrderRequest {
        order_client_id: vike_order_sessions::test_support::key(id),
        venue: Venue::Sim,
        symbol: SYMBOL.into(),
        side,
        qty: 1.0,
        order_type: kind,
        price,
        trigger_price: trigger,
        ..Default::default()
    }
}

/// Every fill so far, as `(stamp, price)`.
fn fills(c: &ExecutionClientPaper) -> Vec<(i64, f64)> {
    c.fills.lock().unwrap().iter().map(|f| (f.timestamp, f.price)).collect()
}

/// A book one idle bar has settled: its idle word (`busy`) says idle.
fn settled(venue: Venue, symbol: &str) -> ExecutionClientPaper {
    let mut c = ExecutionClientPaper::new(venue, symbol, 0.0, 0.0, 0.0);
    assert_eq!(c.busy, BUSY_STALE, "a new book's word is unknown");
    c.on_bar(&bar(1, 100.0, 101.0, 99.0, 100.0));
    assert_eq!(c.busy, 0, "one idle bar settles it");
    c
}

/// Every door that ADDS to a state the idle bar reads un-idles a settled book (spec D): the next own bar takes the
/// eager branch and judges, so the order fills or the quote clock holds, and the bar after that settles the word
/// again. A door the word missed would leave its order on a book whose bars are kept and never judged. The restore
/// door is the one the other suites never reach on a settled book (`restart_rest.rs` rests before any bar).
#[test]
fn every_add_door_un_idles_a_settled_book() {
    use vike_marketdata::test_support::quoted_bar;
    use vike_model::{OrderCombo, OrderComboLeg, OrderRecord, OrderRelease, OrderRequest};
    use vike_model::{OrderType, TimeInForce, build_combo};
    use vike_order_sessions::test_support::{key, table};
    let buy = |id: &str| OrderRequest {
        order_client_id: key(id),
        venue: Venue::Sim,
        symbol: SYMBOL.into(),
        side: 1,
        qty: 1.0,
        order_type: OrderType::Market,
        ..Default::default()
    };
    let gtd =
        OrderRequest { time_in_force: TimeInForce::Gtd, gtd_expiry: Some(10_000), ..buy("gtd") };
    // judged at its release against the kept bar's close (100), which it does not cross, then filled as a maker
    let post_only = OrderRequest {
        order_type: OrderType::Limit,
        price: Some(99.5),
        time_in_force: TimeInForce::PostOnly,
        release: Some(OrderRelease { at: 2, price: None }),
        ..buy("post-only")
    };
    let restored = OrderRecord::new(buy("restored"));
    for case in ["plain", "gtd", "post-only with a release", "restored"] {
        let mut c = settled(Venue::Sim, SYMBOL);
        match case {
            "plain" => c.submit(&buy(case), &table()).unwrap(),
            "gtd" => c.submit(&gtd, &table()).unwrap(),
            "post-only with a release" => c.submit(&post_only, &table()).unwrap(),
            _ => assert!(c.rest_restored(&restored, Some(100.0), 0), "restored: it rests"),
        }
        assert_ne!(c.busy, 0, "{case}: the door marked the word");
        // only a door that adds to a kind list marks their bit (`BUSY_KIND_LISTS`), and it stands until the bar that
        // leaves all four empty: a book of plain orders never takes the bar's body with the four lists' steps
        let kind_list = matches!(case, "gtd" | "post-only with a release");
        assert_eq!(c.busy & BUSY_KIND_LISTS != 0, kind_list, "{case}: the kind lists' bit");
        c.on_bar(&bar(2, 100.0, 101.0, 99.0, 100.5));
        assert!(c.kept.is_none(), "{case}: the eager branch judged the bar");
        assert_eq!(c.fills.lock().unwrap().len(), 1, "{case}: it filled");
        assert!(c.pending.is_empty() && c.expiry.is_empty(), "{case}: nothing left");
        assert!(c.kind_lists_empty(), "{case}: no kind list holds anything");
        assert_eq!(
            c.busy & BUSY_KIND_LISTS,
            0,
            "{case}: the bar that emptied the lists dropped the bit"
        );
        assert_ne!(c.busy, 0, "{case}: the word is still stale: only an idle bar settles it");
        c.on_bar(&bar(3, 100.5, 101.0, 100.0, 100.5));
        assert_eq!((c.busy, c.kept.is_some()), (0, true), "{case}: idle again");
    }

    // a combo whose first leg is the book's own symbol: its own bar must mark that leg, and the other leg's bar fills it
    let mut c = settled(Venue::Deribit, "NEAR");
    let spread = OrderCombo {
        venue: Venue::Deribit,
        side: 1,
        qty: 1.0,
        legs: vec![
            OrderComboLeg { symbol: "NEAR".into(), ratio: 1, limit: None },
            OrderComboLeg { symbol: "FAR".into(), ratio: -1, limit: None },
        ],
        net_limit: None,
        time_in_force: TimeInForce::Gtc,
        account: None,
        order_client_id: None,
    };
    c.submit(&build_combo(&spread, key("combo")).expect("a valid combo"), &table()).unwrap();
    assert_ne!(c.busy, 0, "combo: the door marked the word");
    assert_ne!(c.busy & BUSY_KIND_LISTS, 0, "combo: the kind lists' bit");
    c.on_bar(&quoted_bar(2, "NEAR", 99.0, 100.0));
    assert!(c.kept.is_none(), "combo: the own bar marked its leg");
    c.on_bar(&quoted_bar(2, "FAR", 94.0, 95.0));
    assert_eq!(c.fills.lock().unwrap().len(), 2, "combo: both legs filled");
    c.on_bar(&bar(3, 100.0, 101.0, 99.0, 100.0));
    assert_eq!((c.busy, c.kept.is_some()), (0, true), "combo: idle again, its marks dropped");

    // a quote: the next own bar closes its window and keeps the quote's taker, not the bar's
    let mut c = settled(Venue::Sim, SYMBOL);
    c.on_tick_quote_key(Symbol::new(SYMBOL), 99.9, 100.1, 2);
    assert!(c.quoted(), "quote: the clock bit");
    c.on_bar(&bar(3, 104.0, 106.0, 103.0, 105.0));
    assert!(c.kept.is_none() && !c.quoted(), "quote: the eager branch closed the window");
    assert_eq!(c.last_taker(), Some((100.1, 99.9)), "quote: the quote's taker stands");
    c.on_bar(&bar(4, 105.0, 106.0, 104.0, 105.0));
    assert_eq!((c.busy, c.kept.is_some()), (0, true), "quote: idle again");
}

/// The word's law is checked on every bar of a debug run (`keep_idle_bar`'s assert): a state changed past the door, a
/// resting list swapped in whole, which no `Watched::edit` saw, trips it at the next bar instead of leaving the order
/// unjudged.
#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "the idle word says idle while the book holds something")]
fn a_state_changed_past_the_door_trips_the_word_law() {
    use vike_model::{OrderRequest, OrderType};
    use vike_order_sessions::test_support::{key, table};
    let mut idle = settled(Venue::Sim, SYMBOL);
    let mut busy = ExecutionClientPaper::new(Venue::Sim, SYMBOL, 0.0, 0.0, 0.0);
    let order = OrderRequest {
        order_client_id: key("swapped"),
        venue: Venue::Sim,
        symbol: SYMBOL.into(),
        side: 1,
        qty: 1.0,
        order_type: OrderType::Market,
        ..Default::default()
    };
    busy.submit(&order, &table()).unwrap();
    std::mem::swap(&mut idle.pending, &mut busy.pending);
    idle.on_bar(&bar(2, 100.0, 101.0, 99.0, 100.5));
}

/// The kind lists' bit (`BUSY_KIND_LISTS`) has the same law, checked wherever the idle tests are asked
/// (`lists_idle`'s assert): a deadline swapped in past the door, on a book whose bit says the four lists are empty,
/// trips it at the next bar instead of leaving a timed order to rest past its deadline.
#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "the kind bit says empty while a kind list holds something")]
fn a_kind_list_changed_past_the_door_trips_the_bit_law() {
    use vike_model::{OrderRequest, OrderType, TimeInForce};
    use vike_order_sessions::test_support::{key, table};
    let mut plain = settled(Venue::Sim, SYMBOL);
    let mut timed = ExecutionClientPaper::new(Venue::Sim, SYMBOL, 0.0, 0.0, 0.0);
    let order = OrderRequest {
        order_client_id: key("timed"),
        venue: Venue::Sim,
        symbol: SYMBOL.into(),
        side: 1,
        qty: 1.0,
        order_type: OrderType::Market,
        time_in_force: TimeInForce::Gtd,
        gtd_expiry: Some(10_000),
        ..Default::default()
    };
    timed.submit(&order, &table()).unwrap();
    assert!(!timed.expiry.is_empty(), "the timed order keeps a deadline");
    std::mem::swap(&mut plain.expiry, &mut timed.expiry);
    plain.on_bar(&bar(2, 100.0, 101.0, 99.0, 100.5));
}

/// **The kind lists' door for an edit that adds nothing** (`Watched::edit_held`): an empty list is lent to nobody and
/// no bit is set; a list that holds something is lent marked, as `Watched::edit` marks it. So the bit is raised over
/// an EMPTY kind list by `Watched::edit` alone, the door every inserter goes by (no other `&mut` to the list exists).
#[test]
fn the_kind_lists_removal_door_marks_only_a_list_that_holds_something() {
    use crate::client::watched::BUSY_REACH;
    let marked = BUSY_STALE | BUSY_REACH | BUSY_KIND_LISTS;
    let mut c = settled(Venue::Sim, SYMBOL);
    assert!(
        c.post_only_at_release.edit_held(&mut c.busy).is_none(),
        "an empty list is lent to nobody"
    );
    assert_eq!(c.busy, 0, "and nothing is marked");
    c.post_only_at_release.edit(&mut c.busy).push(7);
    assert_eq!(c.busy, marked, "the inserters' door marks the bit");
    // the test's own reset (no book door runs in between), to see the removal door mark it
    c.busy = 0;
    c.post_only_at_release.edit_held(&mut c.busy).expect("it holds one").clear();
    assert_eq!(c.busy, marked, "a list that holds something is lent marked");
    assert!(c.post_only_at_release.is_empty());
}

/// **An edit that ADDS NOTHING to a kind list leaves their bit clear on a book of plain orders**
/// (`Watched::edit_held`): a cancel by name (of an order that rests, of one the book never held), a cancel by number
/// (of one that rests, of one that left), a pass over an empty book and the reduce-only sweep. So such a book's next
/// bar takes the plain body (`ExecutionClientPaper::on_bar_eager`); before this door each of them moved it to the body
/// with the four lists' steps (`on_bar_with_kind_lists`) until its next idle bar.
///
/// ⚠ Mutation proof: make `ExecutionClient::cancel`'s `self.combos.edit_held(..)` a `self.combos.edit(..)` again and
/// the first step goes red.
#[test]
fn an_edit_that_adds_nothing_leaves_the_kind_bit_clear() {
    use vike_model::OrderCancelIntent::Unspecified;
    use vike_model::events::CancelCause;
    use vike_model::{OrderRequest, OrderType};
    use vike_order_sessions::test_support::{key, name, table};
    let order = |id: &str, side: i32, price: Option<f64>| OrderRequest {
        order_client_id: key(id),
        venue: Venue::Sim,
        symbol: SYMBOL.into(),
        side,
        qty: 1.0,
        order_type: if price.is_some() { OrderType::Limit } else { OrderType::Market },
        price,
        ..Default::default()
    };
    let clear = |c: &ExecutionClientPaper, step: &str| {
        assert_eq!(c.busy & BUSY_KIND_LISTS, 0, "{step}: the kind lists' bit");
        assert!(c.kind_lists_empty(), "{step}: and the four lists");
    };
    let mut c = settled(Venue::Sim, SYMBOL);
    // an order the book never held, and a pass over the empty book
    c.cancel(key("nobody"), &table(), Unspecified).unwrap();
    clear(&c, "a cancel by name of nothing");
    c.fill_at_open(&[key("nobody")]);
    clear(&c, "a pass over an empty book");
    // two resting limits: one leaves by its name, the other by its number, twice
    let number = vike_execution::OrderSlab::default().insert(());
    c.submit(&order("named", 1, Some(90.0)), &table()).unwrap();
    c.submit_born(&order("numbered", 1, Some(90.0)), &table(), number, Symbol::new(SYMBOL))
        .unwrap();
    assert_eq!(c.pending.len(), 2, "both rest");
    c.cancel(key("named"), &table(), Unspecified).unwrap();
    clear(&c, "a cancel by name");
    c.cancel_numbered(key("numbered"), &table(), Some(number), Unspecified, CancelCause::User)
        .unwrap();
    clear(&c, "a cancel by number");
    assert!(c.pending.is_empty(), "both left");
    c.cancel_numbered(key("numbered"), &table(), Some(number), Unspecified, CancelCause::User)
        .unwrap();
    clear(&c, "a cancel by number of an order that left");
    // the reduce-only sweep: long 1, a reduce-only limit rests above, a plain sell closes the long
    c.submit(&order("entry", 1, None), &table()).unwrap();
    c.on_bar(&bar(2, 100.0, 100.0, 100.0, 100.0));
    assert_eq!(c.position, 1.0, "long 1");
    let exit = OrderRequest { reduce_only: true, ..order("exit", -1, Some(120.0)) };
    c.submit(&exit, &table()).unwrap();
    c.submit(&order("close", -1, None), &table()).unwrap();
    super::support::drain(&mut c);
    c.on_bar(&bar(3, 100.0, 100.0, 100.0, 100.0));
    let swept: Vec<_> = super::support::drain(&mut c)
        .iter()
        .filter_map(|e| match e {
            Event::OrderCanceled(x) => Some((name(x.order_client_id).to_string(), x.cause)),
            _ => None,
        })
        .collect();
    assert_eq!(
        swept,
        [("exit".to_string(), CancelCause::ReduceOnly)],
        "the exit ends with its position"
    );
    assert!(c.position == 0.0 && c.pending.is_empty(), "flat, nothing rests");
    clear(&c, "the reduce-only sweep");
    c.on_bar(&bar(4, 100.0, 101.0, 99.0, 100.0));
    assert_eq!((c.busy, c.kept.is_some()), (0, true), "idle again");
}

/// **The kind lists' bit drops on a book that never idles**: a limit that never fills keeps the book busy, so no idle
/// bar settles its word; a timed order beside it raises the bit, and the bar that fills it (the four lists empty
/// again) drops the bit, so the next bar takes the plain body where it took the body with the four lists' steps for
/// as long as anything rested.
///
/// ⚠ Mutation proof: take `on_bar_with_kind_lists`' clear of `BUSY_KIND_LISTS` away and the bit stands after the fill.
#[test]
fn the_kind_lists_bit_drops_on_a_book_that_never_idles() {
    use vike_model::{OrderRequest, OrderType, TimeInForce};
    use vike_order_sessions::test_support::table;
    let mut c = settled(Venue::Sim, SYMBOL);
    c.submit(&order("rests", OrderType::Limit, 1, Some(50.0), None), &table()).unwrap();
    let timed = OrderRequest {
        time_in_force: TimeInForce::Gtd,
        gtd_expiry: Some(10_000),
        ..order("timed", OrderType::Market, 1, None, None)
    };
    c.submit(&timed, &table()).unwrap();
    assert_ne!(c.busy & BUSY_KIND_LISTS, 0, "the timed order's deadline raised the bit");
    c.on_bar(&bar(2, 100.0, 101.0, 99.0, 100.5));
    assert_eq!(fills(&c), [(2, 100.0)], "the timed order filled");
    assert_eq!(c.pending.len(), 1, "the limit rests on: the book is not idle");
    assert!(c.kind_lists_empty(), "its deadline left with it");
    assert_eq!(c.busy & BUSY_KIND_LISTS, 0, "the bar that emptied the lists dropped their bit");
    c.on_bar(&bar(3, 100.5, 101.0, 100.0, 100.5));
    assert_eq!(c.busy & BUSY_KIND_LISTS, 0, "and the next bar, the plain body's, leaves it clear");
    assert!(c.kept.is_none() && c.pending.len() == 1, "the book never idled");
}

/// **A resting order of a kind sends the bar's pass the kind way, and only while one may rest**
/// (`BUSY_KIND_RESTING`): a stop-limit among plain limits raises the bit at its submit and the pass judges it by its
/// kind (triggered short of its limit it rests on as the `Limit` and says so with ONE `OrderTriggered`; the next bar
/// fills it at its open), while the plain limits beside it fill at their own prices. The bit stands while anything
/// rests (it says "may": the released order is a `Limit` by then) and drops with the book's last order; a limit placed
/// after that is judged by the plain pass.
///
/// ⚠ Mutation proof: take the setter in `submit_as` away, or the bit out of `on_bar_eager`'s test, and the stop-limit
/// meets the plain pass: a debug build stops at `judge_order`'s assert, a release build never says `OrderTriggered`.
#[test]
fn a_resting_order_of_a_kind_takes_the_kind_pass_until_nothing_rests() {
    use vike_model::OrderType::{Limit, StopLimit};
    use vike_order_sessions::test_support::{name, table};
    let kinds = BUSY_KIND_RESTING | BUSY_KIND_LISTS;
    let mut c = settled(Venue::Sim, SYMBOL);
    c.submit(&order("low", Limit, 1, Some(90.0), None), &table()).unwrap();
    c.submit(&order("high", Limit, -1, Some(110.0), None), &table()).unwrap();
    assert_eq!(c.busy & kinds, 0, "two plain limits: no bit");
    c.submit(&order("stop", StopLimit, 1, Some(100.0), Some(101.0)), &table()).unwrap();
    assert_eq!(c.busy & kinds, BUSY_KIND_RESTING, "an order of a kind rests");
    super::support::drain(&mut c);
    // triggered at the open (103 is past 101) and short of its limit (the low of 102 does not come down to 100)
    c.on_bar(&bar(2, 103.0, 105.0, 102.0, 104.0));
    let said = super::support::drain(&mut c);
    let [Event::OrderTriggered(t)] = said.as_slice() else {
        panic!("the release is said once: {said:?}");
    };
    assert_eq!((name(t.order_client_id).as_str(), t.timestamp), ("stop", 2));
    assert!(fills(&c).is_empty(), "nothing filled on that bar");
    // the released limit fills at the open under it; then each plain limit at its own price, a bar apiece
    let bars = [
        (bar(3, 99.0, 101.0, 98.0, 100.0), 2),
        (bar(4, 100.0, 100.5, 89.5, 95.0), 1),
        (bar(5, 95.0, 110.5, 94.0, 105.0), 0),
    ];
    for (b, left) in bars {
        assert_eq!(c.busy & kinds, BUSY_KIND_RESTING, "the bit stands while anything rests");
        c.on_bar(&b);
        assert_eq!(c.pending.len(), left, "after the bar at {}", b.timestamp);
    }
    assert_eq!(fills(&c), [(3, 99.0), (4, 90.0), (5, 110.0)], "the fills, as before the bit");
    assert_eq!(c.busy & kinds, 0, "the bar that left nothing resting dropped the bit");
    // a book of plain limits again
    c.submit(&order("again", Limit, 1, Some(80.0), None), &table()).unwrap();
    c.on_bar(&bar(6, 100.0, 101.0, 99.0, 100.0));
    assert_eq!(
        (c.busy & kinds, c.pending.len()),
        (0, 1),
        "a plain limit: the plain pass, and it rests"
    );
}

/// **A book of plain limits takes the plain pass, which fills as the kind pass fills**: the same orders and bars on
/// two books, one left to its bit (clear on every bar: a market and a limit raise none) and one whose bit the test
/// raises before every bar, which the law allows (it may say "rests" of a book that rests none) and which sends its
/// pass the kind way, the pass every bar took before the bit. Every event, every fill and what rests are the same.
#[test]
fn a_book_of_plain_limits_takes_the_plain_pass_and_fills_as_the_kind_pass_does() {
    use vike_model::OrderType::{Limit, Market};
    use vike_order_sessions::test_support::table;
    let kinds = BUSY_KIND_RESTING | BUSY_KIND_LISTS;
    let run = |kind_pass: bool| {
        let mut c = settled(Venue::Sim, SYMBOL);
        c.submit(&order("market", Market, 1, None, None), &table()).unwrap();
        c.submit(&order("bid", Limit, 1, Some(95.0), None), &table()).unwrap();
        c.submit(&order("offer", Limit, -1, Some(105.0), None), &table()).unwrap();
        c.submit(&order("far", Limit, 1, Some(50.0), None), &table()).unwrap();
        let bars = [
            bar(2, 100.0, 101.0, 99.0, 100.5),  // the market order, at the open
            bar(3, 100.5, 101.0, 94.5, 96.0),   // the buy limit at 95
            bar(4, 96.0, 105.5, 95.5, 104.0),   // the sell limit at 105
            bar(5, 104.0, 104.5, 103.0, 104.0), // nothing: the far limit rests on
        ];
        let mut heard = Vec::new();
        for b in &bars {
            if kind_pass {
                c.busy |= BUSY_KIND_RESTING;
            } else {
                assert_eq!(c.busy & kinds, 0, "the bar at {}: neither bit", b.timestamp);
            }
            c.on_bar(b);
            heard.extend(super::support::drain(&mut c).iter().map(|e| format!("{e:?}")));
        }
        (heard, fills(&c), format!("{:?}", *c.pending))
    };
    let plain = run(false);
    assert_eq!(plain.1, [(2, 100.0), (3, 95.0), (4, 105.0)], "the plain pass's fills");
    assert_eq!(run(true), plain, "the kind pass over the same book");
}

/// The kind bit's law is held on every order the plain pass judges in a debug run (`judge_order`'s assert): a
/// resting stop on a book whose bit says none rests (cleared here, past its two doors) stops the pass, instead of
/// being judged without its kind tests.
#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "the kind bit says no order of a kind rests while one does")]
fn a_resting_order_of_a_kind_under_a_clear_bit_trips_the_bit_law() {
    use vike_order_sessions::test_support::table;
    let mut c = settled(Venue::Sim, SYMBOL);
    c.submit(&order("stop", vike_model::OrderType::Stop, -1, None, Some(90.0)), &table()).unwrap();
    assert_ne!(c.busy & BUSY_KIND_RESTING, 0, "the door raised the bit");
    c.busy &= !BUSY_KIND_RESTING;
    c.on_bar(&bar(2, 100.0, 101.0, 99.0, 100.5));
}

/// **A book that only rests an order of a kind takes the list-free body with the kind tests, and a timed one the
/// cold body until its lists empty**: a `Gtd` market order beside a `Gtc` stop raises both bits; the bar that fills
/// the timed order (the four lists empty again) drops the lists' bit and leaves the stop's; the next bar, the
/// list-free body's, fires the stop by its kind and, nothing resting, drops that bit too. Then a `Gtd` stop alone:
/// the cold body's bar that fills it leaves neither bit. Every event, fill and resting order is what a book the test
/// holds on the cold body answers (its lists' bit raised before every bar, which the law allows): the body every
/// such bar took before the list-free one.
///
/// ⚠ Mutation proof: send `on_bar_eager`'s `BUSY_KIND_LISTS` branch the list-free way and its debug assert stops the
/// first bar; give the list-free branch the plain pass and `judge_order`'s assert stops the stop's bar; take either
/// clear of `BUSY_KIND_RESTING` away and the bit stands where this reads it gone.
#[test]
fn a_book_that_only_rests_a_kind_leaves_the_cold_body_and_fills_as_it_does() {
    use vike_model::OrderType::{Market, Stop};
    use vike_model::{OrderRequest, TimeInForce};
    use vike_order_sessions::test_support::table;
    let kinds = BUSY_KIND_RESTING | BUSY_KIND_LISTS;
    let timed = |o: OrderRequest| OrderRequest {
        time_in_force: TimeInForce::Gtd,
        gtd_expiry: Some(10_000),
        ..o
    };
    let run = |cold: bool| {
        let mut c = settled(Venue::Sim, SYMBOL);
        let mut heard = Vec::new();
        // one bar, and the two bits before and after it on the book left to its own word
        let mut step = |c: &mut ExecutionClientPaper, before: u8, b: Bar, after: u8| {
            if cold {
                c.busy |= BUSY_KIND_LISTS;
            } else {
                assert_eq!(c.busy & kinds, before, "before the bar at {}", b.timestamp);
            }
            c.on_bar(&b);
            if !cold {
                assert_eq!(c.busy & kinds, after, "after the bar at {}", b.timestamp);
            }
            heard.extend(super::support::drain(c).iter().map(|e| format!("{e:?}")));
        };
        c.submit(&timed(order("timed", Market, 1, None, None)), &table()).unwrap();
        c.submit(&order("stop", Stop, -1, None, Some(95.0)), &table()).unwrap();
        // the timed order fills at the open; the stop's 95 is not reached
        step(&mut c, kinds, bar(2, 100.0, 101.0, 99.0, 100.5), BUSY_KIND_RESTING);
        assert_eq!(c.pending.len(), 1, "the stop rests on");
        // the low of 94 fires the stop
        step(&mut c, BUSY_KIND_RESTING, bar(3, 100.5, 101.0, 94.0, 96.0), 0);
        assert!(c.pending.is_empty(), "the stop left");
        // a timed stop alone: the high of 106 fires it
        c.submit(&timed(order("late", Stop, 1, None, Some(105.0))), &table()).unwrap();
        step(&mut c, kinds, bar(4, 96.0, 106.0, 95.0, 100.0), 0);
        (heard, fills(&c), format!("{:?}", *c.pending))
    };
    let own = run(false);
    let stamps: Vec<i64> = own.1.iter().map(|f| f.0).collect();
    assert_eq!(stamps, [2, 3, 4], "a fill a bar: the timed order, the stop, the timed stop");
    assert_eq!(run(true), own, "the cold body over the same book");
}

/// **A book told only the facts of its money keeps the plain doors, and answers as the terms body did**
/// (`ExecutionClientPaper::with_converted_quote`, what a run on the core tells a converted symbol's book; the
/// account's currency and a commission in it alike): the facts leave `BUSY_TERMS` clear, so the book's ordinary bar
/// idles (nothing resting: the bar is kept) or takes the plain body, its quote the plain door, and only its fills read
/// the facts (each states the quote). The same orders, bars and quote on a twin the test holds on the terms' cold
/// doors (its bit and `quote_cold` raised before every step, which the law allows: it may say "busy" of an idle book),
/// the doors every such step took before, say every event, fill and resting order the same.
///
/// ⚠ Mutation proof: give `with_converted_quote` the builders' door (`terms_mut`) again and the first bar is not
/// kept.
#[test]
fn a_book_told_only_its_moneys_facts_keeps_the_plain_doors_and_fills_as_the_terms_body_does() {
    use vike_model::Asset;
    use vike_model::OrderType::{Limit, Market};
    use vike_order_sessions::test_support::table;
    let book = || ExecutionClientPaper::new(Venue::Sim, SYMBOL, 0.0, 0.001, 0.002);
    for told in [
        book().with_account_currency(Asset::USD),
        book().with_commission_in_account_currency(Asset::USD),
    ] {
        assert_eq!(told.busy & BUSY_TERMS, 0, "a fact of the book's money: no term bit");
        assert!(!told.quote_cold, "and no cold quote");
    }
    let capped = book().with_volume_limit(0.5);
    assert!(capped.busy & BUSY_TERMS != 0 && capped.quote_cold, "a term raises both");
    let run = |cold: bool| {
        let mut c = book().with_converted_quote(Asset::USDT);
        let mut heard = Vec::new();
        let mut step = |c: &mut ExecutionClientPaper, quote: Option<(f64, f64)>, b: Option<Bar>| {
            if cold {
                c.busy |= BUSY_TERMS;
                c.quote_cold = true;
            }
            if let Some((bid, ask)) = quote {
                c.on_tick_quote_key(Symbol::new(SYMBOL), bid, ask, 5);
            }
            if let Some(b) = b {
                c.on_bar(&b);
            }
            heard.extend(super::support::drain(c).iter().map(|e| format!("{e:?}")));
        };
        let idle = |c: &ExecutionClientPaper, at: &str| {
            if !cold {
                assert_eq!((c.busy, c.kept.is_some()), (0, true), "{at}: nothing rests, kept");
            }
        };
        step(&mut c, None, Some(bar(1, 100.0, 101.0, 99.0, 100.0)));
        idle(&c, "the first bar");
        c.submit(&order("market", Market, 1, None, None), &table()).unwrap();
        c.submit(&order("bid", Limit, 1, Some(95.0), None), &table()).unwrap();
        // the market order at the open, then the limit at its price, then nothing rests
        step(&mut c, None, Some(bar(2, 100.0, 101.0, 99.0, 100.5)));
        step(&mut c, None, Some(bar(3, 100.5, 101.0, 94.5, 96.0)));
        step(&mut c, None, Some(bar(4, 96.0, 97.0, 95.5, 96.5)));
        idle(&c, "the bar after the fills");
        // an offer the next quote's bid reaches, and the bar that ends the quote's window
        c.submit(&order("offer", Limit, -1, Some(97.0), None), &table()).unwrap();
        step(&mut c, Some((97.2, 97.4)), None);
        step(&mut c, None, Some(bar(6, 97.0, 98.0, 96.5, 97.5)));
        step(&mut c, None, Some(bar(7, 97.5, 98.0, 97.0, 97.5)));
        idle(&c, "the bar after the quote's window");
        (heard, fills(&c), format!("{:?}", *c.pending))
    };
    let plain = run(false);
    let stamps: Vec<i64> = plain.1.iter().map(|f| f.0).collect();
    assert_eq!(stamps, [2, 3, 5], "the market order, the bid, the offer on the quote");
    let stated: Vec<&String> = plain.0.iter().filter(|e| e.starts_with("Fill(")).collect();
    let quote = "commission_asset: Some(\"USDT\")";
    assert!(stated.len() == 3 && stated.iter().all(|e| e.contains(quote)), "{stated:?}");
    assert_eq!(run(true), plain, "the terms' cold doors over the same book");
}
