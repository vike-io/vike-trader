//! An order the core TOOK after a bar closed by its clock takes no part in that bar (MOM-6, PR2): a bar handed after
//! the take that closed at or before it (a bars fill after a reconnect, a late bar) holds prices from before the order.
//! The bar the take fell inside takes part as ever (the in-bar law), an order resting since before such a bar fills
//! on it, a restored order keeps the old meaning, and a book whose core's clock never met its bars (history replayed
//! through a live core on the wall clock: the r7 gate) holds nothing. A combo is held by the same law, and a
//! `fill_at_open` naming a held order does not lift its hold.

use super::support::bar;
use super::*;
use vike_execution::ExecutionClient;
use vike_marketdata::test_support::{quote_sides, quoted_bar};
use vike_model::{OrderCombo, OrderComboLeg, TimeInForce, build_combo};
use vike_model::{OrderRecord, OrderRequest, OrderType, Venue};
use vike_order_sessions::test_support::{key, table};

const SYMBOL: &str = "BTCUSDT";
/// The bars' width, `i`.
const STEP: i64 = 60_000;
/// The pre-hole close `T`: the last bar the book saw before the hole opened at `T - STEP`.
const T: i64 = 1_800_000_000_000;

fn book() -> ExecutionClientPaper {
    ExecutionClientPaper::new(Venue::Binance, SYMBOL, 0.0, 0.0, 0.0)
}

/// A buy limit at 96 the core took at `taken`.
fn buy_limit(id: &str, taken: i64) -> OrderRequest {
    OrderRequest {
        order_client_id: key(id),
        venue: Venue::Binance,
        symbol: SYMBOL.into(),
        side: 1,
        qty: 1.0,
        order_type: OrderType::Limit,
        price: Some(96.0),
        timestamp: taken,
        ..Default::default()
    }
}

/// A bar opened at `open` that stays at 100: it reaches no limit at 96.
fn flat(open: i64) -> Bar {
    bar(open, 100.0, 100.0, 100.0, 100.0)
}

/// A bar opened at `open` that trades down to 95: it fills a limit at 96.
fn dip(open: i64) -> Bar {
    bar(open, 100.0, 100.0, 95.0, 100.0)
}

/// The stamp of every fill so far.
fn filled(c: &ExecutionClientPaper) -> Vec<i64> {
    c.fills.lock().unwrap().iter().map(|f| f.timestamp).collect()
}

/// The book up to the hole: the bar `T - 2i` seen, an order taken half way through the next bar (the core's clock
/// inside a bar's span: it is the bars' clock), then that bar `T - i`, which judges it and does not reach it.
fn before_the_hole() -> ExecutionClientPaper {
    let mut c = book();
    c.on_bar(&flat(T - 2 * STEP));
    c.submit(&buy_limit("before", T - STEP / 2), &table()).unwrap();
    c.on_bar(&flat(T - STEP));
    c
}

/// **An order taken during the hole fills on no bar that closed before it**: taken at `T + 3i`, it is passed over by
/// the fill bars closing at `T + i`, `T + 2i` and `T + 3i` (taken at the very close of a bar it takes no part in it
/// either, as a bar step's order is taken at its bar's close and the next bar is its first), and fills on the bar
/// closing at `T + 4i`. The order resting since before the hole fills on the first fill bar, which reaches it.
#[test]
fn an_order_taken_in_a_hole_skips_the_fill_bars_that_closed_before_it() {
    let mut c = before_the_hole();
    c.submit(&buy_limit("during", T + 3 * STEP), &table()).unwrap();
    for open in [T, T + STEP, T + 2 * STEP] {
        c.on_bar(&dip(open));
    }
    assert_eq!(filled(&c), [T], "only the order resting before the hole fills on the fill bars");
    c.on_bar(&dip(T + 3 * STEP));
    assert_eq!(filled(&c), [T, T + 3 * STEP], "the bar it was taken inside fills it");
}

/// **The plain door keeps the take too** (`ExecutionClient::submit_born_plain`, `ExecutionClientPaper::submit_as`'s
/// copy with no kind arm: the take is the BOOK's fact, so both copies keep it). The scene above, the order held plain.
#[test]
fn a_plain_order_taken_in_a_hole_skips_the_fill_bars_that_closed_before_it() {
    let mut slab = vike_execution::OrderSlab::default();
    let mut c = before_the_hole();
    let mut request = buy_limit("during", T + 3 * STEP);
    let held = vike_model::OrderRequestPlain::write(&mut request, Some(96.0))
        .expect("a limit at a finite price");
    c.submit_born_plain(held.lent(), &table(), slab.insert(()), held.symbol).unwrap();
    for open in [T, T + STEP, T + 2 * STEP] {
        c.on_bar(&dip(open));
    }
    assert_eq!(filled(&c), [T], "only the order resting before the hole fills on the fill bars");
    c.on_bar(&dip(T + 3 * STEP));
    assert_eq!(filled(&c), [T, T + 3 * STEP], "the bar it was taken inside fills it");
}

/// **The in-bar law stands**: an order taken half way through a bar takes part in that bar, and a bar step's order,
/// taken at its bar's close, in the next one.
#[test]
fn an_order_taken_inside_a_bar_or_at_the_close_before_it_takes_part_in_it() {
    let mut c = book();
    c.on_bar(&flat(T - 2 * STEP));
    c.on_bar(&flat(T - STEP));
    c.submit(&buy_limit("mid-bar", T + STEP / 2), &table()).unwrap();
    c.on_bar(&dip(T));
    assert_eq!(filled(&c), [T], "taken inside the bar, it fills on it");
    c.submit(&buy_limit("at-the-close", T + STEP), &table()).unwrap();
    c.on_bar(&dip(T + STEP));
    assert_eq!(filled(&c), [T, T + STEP], "taken at the close before the bar, it fills on it");
}

/// **A restored order keeps the old meaning**: its journaled take is not the book's, so a bar that closed before it
/// still judges it.
#[test]
fn a_restored_order_takes_part_in_every_bar_as_before() {
    let mut c = before_the_hole();
    let record = OrderRecord::new(buy_limit("restored", T + 3 * STEP));
    assert!(c.rest_restored(&record, None, 0), "it rests again");
    c.on_bar(&dip(T));
    assert_eq!(filled(&c), [T, T], "both orders fill on the bar that reaches them");
}

/// **A book whose core's clock never met its bars holds nothing**: history replayed through a live core on the wall
/// clock (the r7 gate's paper stack) takes every order long after every bar closed, and each fills on the next bar
/// as a backtest's does.
#[test]
fn a_book_whose_clock_never_met_its_bars_judges_every_order_on_the_next_bar() {
    let mut c = book();
    c.on_bar(&flat(0));
    c.on_bar(&flat(STEP));
    c.submit(&buy_limit("replayed", T), &table()).unwrap();
    c.on_bar(&dip(2 * STEP));
    assert_eq!(filled(&c), [2 * STEP], "the next bar fills it");
}

/// A market buy the core took at `taken`.
fn buy_market(id: &str, taken: i64) -> OrderRequest {
    OrderRequest { order_type: OrderType::Market, price: None, ..buy_limit(id, taken) }
}

/// **A `fill_at_open` lifts a release's deferral, never a take's hold**: an order the core took after the bar closed,
/// held out of it, stays held when the core names it to meet that bar's open; an order the core placed after the bar
/// came (a rebalance's released increase, deferred by `bars_closed`) meets that open as before.
#[test]
fn a_fill_at_open_never_lifts_the_hold_of_an_order_taken_after_the_bar_closed() {
    let mut c = before_the_hole();
    c.submit(&buy_market("during", T + 3 * STEP), &table()).unwrap();
    c.on_bar(&flat(T));
    assert!(filled(&c).is_empty(), "the fill bar holds the order taken after it closed");
    c.bars_closed(T + 3 * STEP);
    c.submit(&buy_market("released", T + 3 * STEP), &table()).unwrap();
    c.fill_at_open(&[key("during"), key("released")]);
    assert_eq!(filled(&c), [T], "only the order placed after the bar came meets its open");
    for open in [T + STEP, T + 2 * STEP, T + 3 * STEP] {
        c.on_bar(&flat(open));
    }
    assert_eq!(
        filled(&c),
        [T, T + 3 * STEP],
        "the held order fills on the bar it was taken inside"
    );
}

/// A combo book (`client/tests/combo.rs`'s): its combos rest on the legs `NEAR` and `FAR`.
fn combo_book() -> ExecutionClientPaper {
    ExecutionClientPaper::new(Venue::Deribit, "COMBO", 0.0, 0.0, 0.0)
}

/// A spread bought at `net_limit` (buy `NEAR`, sell `FAR`; `None` a market spread) the core took at `taken`.
fn spread(id: &str, net_limit: Option<f64>, taken: i64) -> OrderRequest {
    let spec = OrderCombo {
        venue: Venue::Deribit,
        side: 1,
        qty: 1.0,
        legs: vec![
            OrderComboLeg { symbol: "NEAR".into(), ratio: 1, limit: None },
            OrderComboLeg { symbol: "FAR".into(), ratio: -1, limit: None },
        ],
        net_limit,
        time_in_force: TimeInForce::Gtc,
        account: None,
        order_client_id: None,
    };
    OrderRequest { timestamp: taken, ..build_combo(&spec, key(id)).expect("a valid spread") }
}

/// Both legs' bars opened at `open` (a net of 100 - 94 = 6), the core saying first that they close a step on
/// (`ExecutionClient::moment_close`, which a live core says before each bar while a combo rests).
fn legs(c: &mut ExecutionClientPaper, open: i64) {
    c.moment_close(open + STEP);
    for (symbol, bid, ask) in [("NEAR", 99.0, 100.0), ("FAR", 94.0, 95.0)] {
        c.on_bar_sides(&quoted_bar(open, symbol, bid, ask), Some(&quote_sides(open, bid, ask)));
    }
}

/// **A combo taken during the hole fills on no bar that closed before it**, by the single orders' law: a market
/// spread taken at `T + 3i` is passed over by the legs' fill bars closing at `T + i`, `T + 2i` and `T + 3i`, and both
/// its legs fill on the bars closing at `T + 4i`. A spread that never crosses, taken half way through the bar `T - i`,
/// shows the core's clock is the bars'.
#[test]
fn a_combo_taken_in_a_hole_skips_the_fill_bars_that_closed_before_it() {
    let mut c = combo_book();
    c.submit(&spread("inside", Some(-100.0), T - STEP / 2), &table()).unwrap();
    legs(&mut c, T - STEP);
    c.submit(&spread("during", None, T + 3 * STEP), &table()).unwrap();
    for open in [T, T + STEP, T + 2 * STEP] {
        legs(&mut c, open);
    }
    assert!(filled(&c).is_empty(), "no fill bar fills the spread taken after it closed");
    legs(&mut c, T + 3 * STEP);
    assert_eq!(filled(&c), [T + 3 * STEP; 2], "the bars it was taken inside fill both its legs");
}

/// **A combo book whose core's clock never met its bars holds nothing either** (the single orders' gate): a spread
/// taken long after every bar closed fills on the first bars that mark both its legs.
#[test]
fn a_combo_book_whose_clock_never_met_its_bars_fills_on_the_next_bars() {
    let mut c = combo_book();
    c.submit(&spread("replayed", None, T), &table()).unwrap();
    legs(&mut c, STEP);
    assert_eq!(filled(&c), [STEP; 2], "the first bars of both legs fill it");
}
