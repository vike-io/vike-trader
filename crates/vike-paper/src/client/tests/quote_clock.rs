//! The paper book's clock (decision 0285's amendment of 2026-11-16): where the venue's quotes reach it
//! they ARE the clock, so an order fills the moment the market reaches it and at the side that reached
//! it, and a `fill = "close"` strategy's bar order fills at that bar's close. The owner's four examples
//! on a 1-minute and a 1-hour bar: 12:00 opens 100.00 and closes 101.00; the next bar's first price is
//! 101.20, 300 ms after it opens (a buy pays the ask, so each price here is the ask, the bid 0.10 under).

use super::support::{bar, drain};
use super::*;
use vike_execution::ExecutionClient;
use vike_marketdata::BarSides;
use vike_model::Venue;
use vike_model::events::Event;
use vike_model::{OrderRequest, OrderStopAdjust, OrderStopAdjustTo, OrderType};
use vike_order_sessions::test_support::{key, table};

const SYMBOL: &str = "BTCUSDT";
const SPREAD: f64 = 0.10;
/// 12:00 UTC of the first day.
const NOON: i64 = 12 * 3_600_000;
const MINUTE: i64 = 60_000;
const HOUR: i64 = 3_600_000;

fn book() -> ExecutionClientPaper {
    ExecutionClientPaper::new(Venue::Binance, SYMBOL, 0.0, 0.0, 0.0)
}

fn order(id: &str, side: i32, kind: OrderType, price: Option<f64>, at: i64) -> OrderRequest {
    let stop = kind == OrderType::Stop;
    OrderRequest {
        order_client_id: key(id),
        venue: vike_model::Venue::Binance,
        symbol: SYMBOL.into(),
        side,
        qty: 1.0,
        order_type: kind,
        price: price.filter(|_| !stop),
        trigger_price: price.filter(|_| stop),
        timestamp: at,
        ..Default::default()
    }
}

/// One quote whose ask is `ask`, the bid `SPREAD` under it.
fn quote(c: &mut ExecutionClientPaper, at: i64, ask: f64) {
    c.on_tick_quote_key(Symbol::new(SYMBOL), ask - SPREAD, ask, at);
}

/// The bar of the window `start .. start + width` whose quotes were `asks` (the first at its open),
/// closed as the node closes it: the mid's path, each side's path beside it.
fn close_bar(c: &mut ExecutionClientPaper, start: i64, asks: &[f64]) {
    let path = |shift: f64| {
        let px: Vec<f64> = asks.iter().map(|a| a - shift).collect();
        let high = px.iter().copied().fold(f64::MIN, f64::max);
        let low = px.iter().copied().fold(f64::MAX, f64::min);
        bar(start, px[0], high, low, *px.last().expect("one quote at least"))
    };
    let sides = BarSides { bid: path(SPREAD), ask: path(0.0) };
    c.on_bar_sides(&path(SPREAD / 2.0), Some(&sides));
}

/// `(price, timestamp)` of every fill so far.
fn fills(c: &ExecutionClientPaper) -> Vec<(f64, i64)> {
    c.fills.lock().unwrap().iter().map(|f| (f.price, f.timestamp)).collect()
}

/// The 12:00 bar of `width`, its quotes shown to the book as they came: 100.00 at the open, 100.60 at
/// :30 (`width` / 2), 101.00 at its last instant.
fn the_noon_bar(c: &mut ExecutionClientPaper, width: i64) {
    quote(c, NOON + 100, 100.00);
    quote(c, NOON + width / 2, 100.60);
    quote(c, NOON + width - 100, 101.00);
    close_bar(c, NOON, &[100.00, 100.60, 101.00]);
}

/// Example 1, `next_open`: the order a strategy places on the 12:00 close fills at 101.20, the first
/// price of the next bar, REPORTED the moment that price comes (300 ms into the bar), not at the next
/// bar's close one bar later.
#[test]
fn a_bar_order_fills_at_the_next_bars_first_price_the_moment_it_comes() {
    for width in [MINUTE, HOUR] {
        let mut c = book();
        the_noon_bar(&mut c, width);
        let next = NOON + width;
        c.submit(&order("s", 1, OrderType::Market, None, next), &table()).unwrap();
        drain(&mut c);
        assert!(fills(&c).is_empty(), "{width}: it waits for the next bar's first price");
        quote(&mut c, next + 300, 101.20);
        assert_eq!(fills(&c), [(101.20, next + 300)], "{width}: at its first price, then");
        assert!(
            drain(&mut c).iter().any(|e| matches!(e, Event::OrderFilled(_))),
            "{width}: reported with that quote"
        );
    }
}

/// Example 1, `close`: the same order fills at the 12:00 close, 101.00, at the bar's end, the moment
/// the bar closes; `next_open` (above) fills it at 101.20 300 ms later. A sell takes the bid's close.
#[test]
fn a_close_strategys_bar_order_fills_at_that_bars_close_against_next_open() {
    for width in [MINUTE, HOUR] {
        let next = NOON + width;
        for (side, price) in [(1, 101.00), (-1, 101.00 - SPREAD)] {
            let mut close = book();
            the_noon_bar(&mut close, width);
            close.submit(&order("s", side, OrderType::Market, None, next), &table()).unwrap();
            close.fill_at_close(&[key("s")], width);
            assert_eq!(fills(&close), [(price, next)], "{width} side {side}: the close");
            quote(&mut close, next + 300, 101.20);
            assert_eq!(fills(&close).len(), 1, "{width} side {side}: once");

            let mut next_open = book();
            the_noon_bar(&mut next_open, width);
            next_open.submit(&order("s", side, OrderType::Market, None, next), &table()).unwrap();
            quote(&mut next_open, next + 300, 101.20);
            let first = if side > 0 { 101.20 } else { 101.20 - SPREAD };
            assert_eq!(fills(&next_open), [(first, next + 300)], "{width} side {side}: next open");
        }
    }
}

/// `fill_at_close` fills the orders it names and nothing else: a manual order resting beside them
/// keeps waiting for the quote that reaches it.
#[test]
fn the_close_fills_only_the_orders_it_names() {
    let mut c = book();
    the_noon_bar(&mut c, MINUTE);
    c.submit(&order("manual", 1, OrderType::Market, None, NOON + MINUTE), &table()).unwrap();
    c.submit(&order("s", 1, OrderType::Market, None, NOON + MINUTE), &table()).unwrap();
    c.fill_at_close(&[key("s")], MINUTE);
    assert_eq!(fills(&c), [(101.00, NOON + MINUTE)]);
    quote(&mut c, NOON + MINUTE + 300, 101.20);
    assert_eq!(fills(&c), [(101.00, NOON + MINUTE), (101.20, NOON + MINUTE + 300)]);
}

/// A `fill = "close"` strategy's bar order that reaches the book AFTER a quote of the next bar (a
/// sandboxed strategy's reply) still fills at its bar's close at the bar's end: the core holds the
/// book while it drains such orders (`hold_for_close`), so `submit` does not meet them at that quote.
#[test]
fn a_close_order_held_past_a_later_quote_fills_at_its_bars_close() {
    for width in [MINUTE, HOUR] {
        let next = NOON + width;
        let mut c = book();
        the_noon_bar(&mut c, width);
        quote(&mut c, next + 920, 101.20);
        c.hold_for_close(true);
        c.submit(&order("s", 1, OrderType::Market, None, next), &table()).unwrap();
        c.hold_for_close(false);
        assert!(fills(&c).is_empty(), "{width}: not at the later quote");
        c.fill_at_close(&[key("s")], width);
        assert_eq!(fills(&c), [(101.00, next)], "{width}: the 12:00 close, at its end");
        // unheld, the same order meets the standing quote at once
        let mut unheld = book();
        the_noon_bar(&mut unheld, width);
        quote(&mut unheld, next + 920, 101.20);
        unheld.submit(&order("m", 1, OrderType::Market, None, next), &table()).unwrap();
        assert_eq!(fills(&unheld), [(101.20, next + 920)], "{width}: unheld");
    }
}

/// The two bar stamps a book is shown, and the one END a close fill takes: a venue candle stamped at
/// its window's START (12:00 for [12:00, 12:01)) and a synthesizer's bar stamped at its END (12:01),
/// its sides stamped at the start either way (`QuoteSidePaths`), so both close fills land at 12:01.
#[test]
fn a_close_fill_is_stamped_at_the_bars_end_whichever_stamp_the_bar_carries() {
    for width in [MINUTE, HOUR] {
        let sides = |start: i64| BarSides {
            bid: bar(start, 99.9, 100.9, 99.9, 100.9),
            ask: bar(start, 100.0, 101.0, 100.0, 101.0),
        };
        for (convention, stamp) in [("start", NOON), ("end", NOON + width)] {
            let mut c = book();
            c.on_bar_sides(&bar(stamp, 99.95, 100.95, 99.95, 100.95), Some(&sides(NOON)));
            c.submit(&order("s", 1, OrderType::Market, None, NOON + width), &table()).unwrap();
            c.fill_at_close(&[key("s")], width);
            assert_eq!(fills(&c), [(101.00, NOON + width)], "{width}, stamped at its {convention}");
        }
        // a candle no quote came beside is a venue candle: stamped at its start
        let mut bare = book();
        bare.on_bar(&bar(NOON, 100.0, 101.0, 99.0, 100.5));
        bare.submit(&order("s", 1, OrderType::Market, None, NOON + width), &table()).unwrap();
        bare.fill_at_close(&[key("s")], width);
        assert_eq!(fills(&bare), [(100.5, NOON + width)], "{width}: a bare candle");
    }
}

/// Example 2: a stop-loss at 99.50 under a long SELLS at 99.50 the moment the bid reaches it, 20 s into
/// the next bar, not at a bar's open two bars later.
#[test]
fn a_stop_loss_sells_the_moment_the_bid_reaches_it() {
    for width in [MINUTE, HOUR] {
        let mut c = book();
        the_noon_bar(&mut c, width);
        let next = NOON + width;
        c.submit(&order("long", 1, OrderType::Market, None, next), &table()).unwrap();
        quote(&mut c, next + 300, 101.20);
        c.submit(&order("stop", -1, OrderType::Stop, Some(99.50), next + 400), &table()).unwrap();
        c.on_tick_quote_key(Symbol::new(SYMBOL), 99.80, 99.90, next + 10_000);
        assert_eq!(fills(&c).len(), 1, "{width}: the bid above the stop");
        c.on_tick_quote_key(Symbol::new(SYMBOL), 99.50, 99.60, next + 20_000);
        assert_eq!(fills(&c)[1], (99.50, next + 20_000), "{width}: at the bid that reached it");
        // a bid that gaps through the stop sells at that bid: the side that touched it
        let mut gap = book();
        the_noon_bar(&mut gap, width);
        gap.submit(&order("stop", -1, OrderType::Stop, Some(99.50), next), &table()).unwrap();
        gap.on_tick_quote_key(Symbol::new(SYMBOL), 99.30, 99.40, next + 20_000);
        assert_eq!(fills(&gap), [(99.30, next + 20_000)], "{width}: a gap");
    }
}

/// Example 3: a manual market buy at 12:00:30, the ask 100.60 then, fills at 100.60 at 12:00:30, not
/// at the 12:00 open, a price from before the order.
#[test]
fn a_manual_market_order_fills_at_the_standing_quote_at_once() {
    for width in [MINUTE, HOUR] {
        let mut c = book();
        quote(&mut c, NOON + 100, 100.00);
        let at = NOON + width / 2;
        quote(&mut c, at - 100, 100.60);
        c.submit(&order("m", 1, OrderType::Market, None, at), &table()).unwrap();
        assert_eq!(fills(&c), [(100.60, at)], "{width}");
        close_bar(&mut c, NOON, &[100.00, 100.60, 101.00]);
        assert_eq!(fills(&c).len(), 1, "{width}: the bar fills nothing again");
    }
}

/// Example 4: a manual buy limit at 100.20, placed at 12:00:30 with the ask at 100.60, fills at 100.20
/// when the ask touches it at 12:00:45. An ask under it BEFORE the order (12:00:10) is no fill, and
/// neither is the bar whose path holds that ask.
#[test]
fn a_manual_limit_fills_when_the_ask_touches_it_and_never_on_a_price_from_before_it() {
    for width in [MINUTE, HOUR] {
        let mut c = book();
        quote(&mut c, NOON + 100, 100.00);
        quote(&mut c, NOON + width / 6, 100.10);
        let at = NOON + width / 2;
        quote(&mut c, at - 100, 100.60);
        c.submit(&order("l", 1, OrderType::Limit, Some(100.20), at), &table()).unwrap();
        assert!(fills(&c).is_empty(), "{width}: the ask is above it");
        close_bar(&mut c, NOON, &[100.00, 100.10, 100.60]);
        assert!(fills(&c).is_empty(), "{width}: the bar's 100.10 came before the order");
        let mut d = book();
        quote(&mut d, at - 100, 100.60);
        d.submit(&order("l", 1, OrderType::Limit, Some(100.20), at), &table()).unwrap();
        let touch = NOON + width * 3 / 4;
        quote(&mut d, touch, 100.20);
        assert_eq!(fills(&d), [(100.20, touch)], "{width}: at its level, when touched");
    }
}

/// No quote reaches the book (every stored bar, a feed with no quotes): the bars are the clock exactly
/// as before, a market order filling at the next bar's open.
#[test]
fn a_book_no_quote_reaches_keeps_the_bar_clock() {
    let mut c = book();
    c.on_bar(&bar(NOON, 100.0, 101.0, 99.0, 100.5));
    c.submit(&order("s", 1, OrderType::Market, None, NOON + MINUTE), &table()).unwrap();
    assert!(fills(&c).is_empty());
    c.on_bar(&bar(NOON + MINUTE, 102.0, 103.0, 101.0, 102.5));
    assert_eq!(fills(&c), [(102.0, NOON + MINUTE)]);
}

/// The words of the `OrderCanceled` that ended `id`, if one did.
fn cancel_reason(events: &[Event], id: &str) -> Option<String> {
    events.iter().find_map(|e| match e {
        // a refusal's cancel carries its error: its words are the error's, as a screen renders them
        Event::OrderCanceled(c) if c.order_client_id == key(id) => {
            Some(vike_execution::testing::said(
                c.error.map(vike_errors::NestedError::written).as_ref(),
                "",
            ))
        }
        _ => None,
    })
}

/// **A paper market order fills at the CURRENT quote or not at all** (the owner, 2026-11-17). After a quote
/// that states a bid and no ask, a market buy is refused in words at once, never filled at the ask of the
/// older two-sided quote, and a market sell fills at that bid. A market buy a bar left resting meets the
/// next quote: one that states no ask refuses it, it is never left waiting.
#[test]
fn a_market_order_meets_the_current_quote_or_is_refused_in_words() {
    let mut c = book();
    c.on_tick_quote_key(Symbol::new(SYMBOL), 100.00, 100.10, NOON);
    c.on_tick_quote_key(Symbol::new(SYMBOL), 100.20, f64::NAN, NOON + 1_000);
    c.submit(&order("b", 1, OrderType::Market, None, NOON + 2_000), &table()).unwrap();
    let why = vike_execution::testing::rejection(&drain(&mut c)).expect("the buy is refused");
    assert!(why.starts_with("no ask") && why.contains(SYMBOL), "{why}");
    assert!(fills(&c).is_empty(), "never at the older quote's ask");
    c.submit(&order("s", -1, OrderType::Market, None, NOON + 3_000), &table()).unwrap();
    assert_eq!(fills(&c), [(100.20, NOON + 3_000)], "the sell meets the current bid");

    c.on_bar(&bar(NOON, 100.0, 100.3, 99.9, 100.2));
    c.submit(&order("rests", 1, OrderType::Market, None, NOON + MINUTE), &table()).unwrap();
    assert_eq!(c.pending.len(), 1, "a buy placed on the bar waits for the next quote");
    drain(&mut c);
    c.on_tick_quote_key(Symbol::new(SYMBOL), 100.30, 0.0, NOON + MINUTE + 300);
    let events = drain(&mut c);
    let why = cancel_reason(&events, "rests").expect("the resting buy is ended");
    assert!(why.starts_with("no ask"), "{why}");
    // the venue's refusal after it took the order: its cause and its error
    assert!(
        events.iter().any(|e| matches!(e, Event::OrderCanceled(x)
            if x.cause == vike_model::events::CancelCause::Refused && x.error.is_some())),
        "{events:?}"
    );
    assert!(c.pending.is_empty(), "nothing is left waiting");
    assert_eq!(fills(&c).len(), 1, "only the sell filled");
}

/// What the book said of an order besides a fill: its `OrderTriggered` (a release to its limit) and its
/// `OrderModified` (an adjustment), each with its time and the new trigger it states.
fn moved(events: &[Event]) -> Vec<(&'static str, i64, Option<f64>)> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::OrderTriggered(t) => Some(("triggered", t.timestamp, None)),
            Event::OrderModified(m) => Some(("modified", m.timestamp, m.new_trigger_price)),
            _ => None,
        })
        .collect()
}

/// **R22: a trigger order the standing quote is already past is judged from the NEXT quote**, never at its
/// submit, as the core judges its own arm (`arm_conditional_as` arms; only the next quote or bar judges it). At
/// the submit nothing fills, triggers or adjusts; at the next quote each does, at that quote's side, stamped
/// with its time: a stop, a stop-limit short of its limit, a market- and a limit-if-touched order, a stop past
/// its adjustment level, on both sides.
#[test]
fn a_trigger_order_already_past_its_trigger_waits_for_the_next_quote() {
    use OrderType::{Stop, StopLimit, TakeProfit};
    let adjust = OrderStopAdjust { at: 105.0, to: OrderStopAdjustTo::Stop { stop: 100.0 } };
    let (submit, next) = (NOON + 2_000, NOON + 3_000);
    // (case, side, kind, trigger, limit, adjustment, the standing bid, the next bid, its fill, what it says)
    #[rustfmt::skip]
    let rows = [
        ("sell stop", -1, Stop, 105.0, None, None, 100.00, 99.90, Some(99.90), None),
        ("buy stop", 1, Stop, 95.0, None, None, 100.00, 100.10, Some(100.10 + SPREAD), None),
        ("sell stop-limit short of its limit", -1, StopLimit, 105.0, Some(104.0), None, 100.00, 99.90, None, Some(("triggered", None))),
        ("buy stop-limit short of its limit", 1, StopLimit, 95.0, Some(96.0), None, 100.00, 100.10, None, Some(("triggered", None))),
        ("sell market-if-touched", -1, TakeProfit, 95.0, None, None, 100.00, 99.90, Some(99.90), None),
        ("buy market-if-touched", 1, TakeProfit, 105.0, None, None, 100.00, 100.10, Some(100.10 + SPREAD), None),
        ("sell limit-if-touched", -1, TakeProfit, 95.0, Some(95.0), None, 100.00, 99.90, Some(99.90), None),
        ("buy limit-if-touched", 1, TakeProfit, 105.0, Some(105.0), None, 100.00, 100.10, Some(100.10 + SPREAD), None),
        ("sell stop past its adjustment level", -1, Stop, 95.0, None, Some(adjust), 106.00, 106.10, None, Some(("modified", Some(100.0)))),
    ];
    for (case, side, kind, trigger, limit, adjust, standing, next_bid, fill, said) in rows {
        let mut c = book();
        c.on_tick_quote_key(Symbol::new(SYMBOL), standing, standing + SPREAD, NOON + 1_000);
        let request = OrderRequest {
            price: limit,
            trigger_price: Some(trigger),
            adjust,
            ..order(case, side, kind, None, submit)
        };
        c.submit(&request, &table()).unwrap();
        let at_submit = drain(&mut c);
        assert!(fills(&c).is_empty(), "{case}: no fill at the standing quote");
        assert_eq!(moved(&at_submit), [], "{case}: nothing triggered or adjusted at the submit");
        c.on_tick_quote_key(Symbol::new(SYMBOL), next_bid, next_bid + SPREAD, next);
        let filled: Vec<(f64, i64)> = fill.map(|px| (px, next)).into_iter().collect();
        assert_eq!(fills(&c), filled, "{case}: its fill at the next quote");
        let said: Vec<_> = said.map(|(what, trigger)| (what, next, trigger)).into_iter().collect();
        assert_eq!(moved(&drain(&mut c)), said, "{case}: said at the next quote");
    }
}

/// R22 on a quote that states one side: a sell stop the standing bid is already under waits for the next
/// quote too, and fills at its bid.
#[test]
fn a_trigger_order_past_its_trigger_on_a_one_sided_quote_waits_too() {
    let mut c = book();
    c.on_tick_quote_key(Symbol::new(SYMBOL), 100.00, f64::NAN, NOON + 1_000);
    c.submit(&order("stop", -1, OrderType::Stop, Some(105.0), NOON + 2_000), &table()).unwrap();
    assert!(fills(&c).is_empty(), "not at the standing bid");
    c.on_tick_quote_key(Symbol::new(SYMBOL), 99.90, f64::NAN, NOON + 3_000);
    assert_eq!(fills(&c), [(99.90, NOON + 3_000)], "at the next bid");
}

/// R22 for a trailing kind: on a quoted book it trails from the standing quote's side (a sell from the bid, a
/// buy from the ask), as the core's arm seeds from its side's price, so it is never past its stop at its
/// submit. The close was 100 and the trail is 5: the bid fell to 94, so the sell trails from 94 (stop 89) and
/// fills at 88, not at 94 at once; the buy mirrors it from an ask of 106. A standing bid above the close (110)
/// trails from it as before and fills at 104.
#[test]
fn a_trailing_order_on_a_quoted_book_trails_from_the_standing_quote() {
    let at = NOON + MINUTE;
    // (case, side, the standing bid, the next two bids, the fill on the second)
    #[rustfmt::skip]
    let rows = [
        ("a sell, the bid under the close", -1, 94.00, [90.00, 88.00], 88.00),
        ("a buy, the ask over the close", 1, 105.90, [109.90, 111.90], 111.90 + SPREAD),
        ("a sell, the bid over the close", -1, 110.00, [106.00, 104.00], 104.00),
    ];
    for (case, side, standing, after, fill) in rows {
        let mut c = book();
        c.on_bar(&bar(NOON, 100.0, 100.0, 100.0, 100.0));
        c.on_tick_quote_key(Symbol::new(SYMBOL), standing, standing + SPREAD, at + 1_000);
        let request = OrderRequest {
            trail: Some(5.0),
            ..order(case, side, OrderType::Trailing, None, at + 2_000)
        };
        c.submit(&request, &table()).unwrap();
        assert!(fills(&c).is_empty(), "{case}: nothing at its submit");
        c.on_tick_quote_key(Symbol::new(SYMBOL), after[0], after[0] + SPREAD, at + 3_000);
        assert!(fills(&c).is_empty(), "{case}: its stop not reached");
        c.on_tick_quote_key(Symbol::new(SYMBOL), after[1], after[1] + SPREAD, at + 4_000);
        assert_eq!(fills(&c), [(fill, at + 4_000)], "{case}");
    }
}

/// R22 on the close clock: a `fill = "close"` strategy's stop the bar's close is already through (the bid
/// closed at 100.90, the sell stop is at 101.50) is not filled at that close; it meets the next quote's bid,
/// 101.10, as the core's own arm of it does. A market order beside it still fills at the close.
#[test]
fn a_close_strategys_trigger_order_past_its_trigger_waits_for_the_next_quote() {
    for width in [MINUTE, HOUR] {
        let next = NOON + width;
        let mut c = book();
        the_noon_bar(&mut c, width);
        c.hold_for_close(true);
        c.submit(&order("m", 1, OrderType::Market, None, next), &table()).unwrap();
        c.submit(&order("stop", -1, OrderType::Stop, Some(101.50), next), &table()).unwrap();
        c.hold_for_close(false);
        c.fill_at_close(&[key("m"), key("stop")], width);
        assert_eq!(fills(&c), [(101.00, next)], "{width}: the market at the close, the stop not");
        quote(&mut c, next + 300, 101.20);
        assert_eq!(
            fills(&c),
            [(101.00, next), (101.20 - SPREAD, next + 300)],
            "{width}: the stop at the next bid"
        );
    }
}
