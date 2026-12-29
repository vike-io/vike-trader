//! The in-bar rules' laws (`super`), each on a small book: the rank, the cuts, the queue, the committed stop.

use vike_marketdata::Bar;
use vike_model::{OrderKind, OrderResting};

use super::{
    committed_stops, cut_levels, exit_leg_ahead, level, price_order, queue_at, trail_from_fill,
};
use crate::bar_walk::{cut_at, stretch_of};

/// An order of `kind` on `side` at `price`, keyed `qid`, reduce-only when `exit`.
fn order(qid: u64, kind: OrderKind, side: i32, price: Option<f64>, exit: bool) -> OrderResting {
    OrderResting { qid, price, reduce_only: exit, ..OrderResting::new(kind, side, 1.0) }
}

/// A bar of `volume` the stretches are cut from.
fn bar(volume: f64) -> Bar {
    Bar { timestamp: 0, open: 0.0, high: 0.0, low: 0.0, close: 0.0, volume, symbol: None }
}

fn qids(book: &[OrderResting], at: &[usize]) -> Vec<u64> {
    at.iter().map(|&i| book[i].qid).collect()
}

/// Market orders as they came, entries from the lowest, the legs of one exit together at their lowest level (its stop
/// first), a lone reduce-only order after the exits' legs of its level, the maker law's quotes last.
#[test]
fn the_book_ranks_markets_entries_exits_then_quotes() {
    let book = [
        order(1, OrderKind::Limit, -1, Some(110.0), true), // exit A's target
        order(2, OrderKind::Limit, 1, Some(97.0), false),  // an entry
        order(3, OrderKind::Stop, -1, Some(95.0), true),   // exit A's stop
        order(4, OrderKind::Market, 1, None, false),
        order(5, OrderKind::Limit, 1, Some(90.0), false), // a quote
        order(6, OrderKind::Stop, 1, Some(96.0), false),  // an entry
        order(7, OrderKind::Stop, -1, Some(95.0), true),  // reduce-only, of no exit
        order(8, OrderKind::Market, -1, None, false),
    ];
    let exit_of = |q: u64| matches!(q, 1 | 3).then_some(1u64);
    let is_quote = |q: u64| q == 5;
    let ranked = price_order(&book, exit_of, is_quote, false);
    assert_eq!(qids(&book, &ranked), [4, 8, 6, 2, 3, 1, 7, 5]);
    // each leg at its own level, in resting order: the exit's stop and the lone one share 95
    let ranked = price_order(&book, exit_of, is_quote, true);
    assert_eq!(qids(&book, &ranked), [4, 8, 6, 2, 3, 7, 1, 5]);
}

/// Three exits of a short share one stop level, each with its own target: by their lowest level the exit with the
/// farthest target fills first; under `ties` the stops fill first placed first.
#[test]
fn ties_rank_each_leg_at_its_own_level_in_resting_order() {
    let leg = |qid, kind, price| order(qid, kind, 1, Some(price), true);
    let book = [
        leg(1, OrderKind::Stop, 105.0),
        leg(2, OrderKind::Limit, 95.0),
        leg(3, OrderKind::Stop, 105.0),
        leg(4, OrderKind::Limit, 90.0),
        leg(5, OrderKind::Stop, 105.0),
        leg(6, OrderKind::Limit, 97.0),
    ];
    let exit_of = |q: u64| Some(q.div_ceil(2));
    let ranked = price_order(&book, exit_of, |_| false, false);
    assert_eq!(qids(&book, &ranked), [3, 4, 1, 2, 5, 6]);
    let ranked = price_order(&book, exit_of, |_| false, true);
    assert_eq!(qids(&book, &ranked), [4, 2, 6, 1, 3, 5]);
}

/// A NaN level ranks last among its class and cuts nothing; the stretch is cut at the other levels alone.
#[test]
fn a_nan_level_neither_cuts_nor_stops_the_run() {
    let book = [
        order(1, OrderKind::Limit, 1, Some(f64::NAN), false),
        order(2, OrderKind::Limit, 1, Some(98.0), false),
    ];
    assert_eq!(qids(&book, &price_order(&book, |_| None::<u64>, |_| false, false)), [2, 1]);
    assert!(level(&book[0]).is_nan());
    let levels = cut_levels(&book, |_| false);
    let stretch = stretch_of(&bar(0.0), 7, 100.0, 96.0);
    let pieces: Vec<(f64, f64)> =
        cut_at(&stretch, &levels).iter().map(|s| (s.open, s.close)).collect();
    assert_eq!(pieces, [(100.0, 98.0), (98.0, 96.0)]);
}

/// A grid of 200 levels a tick apart cuts each stretch only at the levels strictly inside it, in the order the price
/// meets them, each piece stamped as the stretch; a quote cuts nothing.
#[test]
fn a_grid_of_200_levels_cuts_each_stretch_only_inside_it() {
    let mut book: Vec<OrderResting> = (0..200u64)
        .map(|k| order(k, OrderKind::Limit, 1, Some(90.0 + k as f64 * 0.1), false))
        .collect();
    book.push(order(999, OrderKind::Limit, 1, Some(100.05), false));
    let levels = cut_levels(&book, |q| q == 999);
    assert_eq!(levels.len(), 200, "the quote's level is no cut");
    let bar = bar(3.0);
    // down from 100.0 to 99.0: the levels strictly between, about 9, met from the highest
    let pieces = cut_at(&stretch_of(&bar, 42, 100.0, 99.0), &levels);
    let inside = levels.iter().filter(|&&l| l > 99.0 && l < 100.0).count();
    assert_eq!(pieces.len(), inside + 1);
    assert!(pieces.windows(2).all(|p| p[0].close == p[1].open && p[1].close < p[0].close));
    assert!(pieces.iter().all(|p| p.timestamp == 42 && p.volume == 3.0));
    assert_eq!((pieces[0].open, pieces[inside].close), (100.0, 99.0));
    // a stretch no level is inside stays whole
    assert_eq!(cut_at(&stretch_of(&bar, 42, 120.0, 121.0), &levels).len(), 1);
}

/// The queue: a new market order after the resting markets, a buy ahead of the first resting sell, anything else
/// last; a reduce-only stop the delivered fill is already past leads the book; a quote is passed over.
#[test]
fn a_new_order_joins_the_queue_where_its_kind_and_side_go() {
    let book = [
        order(1, OrderKind::Market, 1, None, false),
        order(2, OrderKind::Limit, 1, Some(90.0), false), // a quote
        order(3, OrderKind::Stop, -1, Some(99.0), false),
        order(4, OrderKind::Limit, 1, Some(101.0), false),
    ];
    let quote = |q: u64| q == 2;
    let market = order(5, OrderKind::Market, -1, None, false);
    assert_eq!(queue_at(&book, &market, None, quote), 2, "after the markets, past the quote");
    let buy = order(5, OrderKind::Limit, 1, Some(100.0), false);
    assert_eq!(queue_at(&book, &buy, None, quote), 2, "ahead of the first sell");
    let sell = order(5, OrderKind::Limit, -1, Some(102.0), false);
    assert_eq!(queue_at(&book, &sell, None, quote), 4, "a sell goes last");
    let guard = order(5, OrderKind::Stop, -1, Some(101.0), true);
    assert_eq!(queue_at(&book, &guard, Some(100.0), quote), 0, "the fill is past its level");
    assert_eq!(queue_at(&book, &guard, Some(101.5), quote), 4, "not yet past: last");
    assert_eq!(queue_at(&book, &guard, None, quote), 4, "placed on a bar: last");
}

/// An if-touched leg of an exit goes ahead of its exit's resting limit; no other leg moves.
#[test]
fn an_if_touched_leg_goes_ahead_of_its_exits_limit() {
    let book = [
        order(1, OrderKind::Limit, -1, Some(110.0), true),
        order(2, OrderKind::Limit, -1, Some(111.0), true),
        order(3, OrderKind::TakeProfit, -1, Some(108.0), true),
    ];
    let exit_of = |q: u64| Some(if q == 1 { 7u64 } else { 8 });
    assert_eq!(exit_leg_ahead(&book, 2, 8, exit_of), Some(1));
    assert_eq!(exit_leg_ahead(&book, 1, 8, exit_of), None, "a limit leg stays");
    assert_eq!(exit_leg_ahead(&book, 2, 9, exit_of), None, "no limit of its exit before it");
}

/// A lone stop of an exit the open gaps through is committed; not beside a market order, not when another leg of its
/// exit gaps at that open, not a stop of no exit.
#[test]
fn a_lone_gapped_exit_stop_is_committed() {
    let exit_stop = order(1, OrderKind::Stop, -1, Some(95.0), true);
    let entry = order(2, OrderKind::Stop, -1, Some(97.0), false);
    let exit_of = |q: u64| (q == 1 || q == 3).then_some(1u64);
    assert_eq!(committed_stops(&[exit_stop.clone(), entry.clone()], 94.0, exit_of), [1]);
    assert!(committed_stops(&[exit_stop.clone(), entry.clone()], 96.0, exit_of).is_empty());
    let market = order(4, OrderKind::Market, 1, None, false);
    assert!(committed_stops(&[exit_stop.clone(), market], 94.0, exit_of).is_empty());
    let target = order(3, OrderKind::Limit, -1, Some(93.0), true);
    assert!(committed_stops(&[exit_stop.clone(), target], 94.0, exit_of).is_empty());
    assert!(committed_stops(&[exit_stop], 94.0, |_| None::<u64>).is_empty());
}

/// A trailing order with a level placed while a fill is delivered waits for it; one with no level, or placed on a bar,
/// is seeded as any.
#[test]
fn a_trailing_order_with_a_level_placed_in_a_fill_waits() {
    assert!(trail_from_fill(Some(101.0), Some(100.0)));
    assert!(!trail_from_fill(None, Some(100.0)));
    assert!(!trail_from_fill(Some(101.0), None));
}
