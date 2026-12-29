//! The quote reach's levels (`client/reach.rs`): each kind moves the book at the price its bar law fires, triggers or
//! adjusts it on a quote, the level itself included, and nowhere inside; a kind any quote may move makes every price
//! reach. Equality with a book judging every quote is `crates/vike-paper/tests/quote_reach.rs`'s.

use super::support::bar;
use super::*;
use vike_execution::ExecutionClient;
use vike_model::{
    OrderAttributes, OrderRelease, OrderRequest, OrderStopAdjust, OrderStopAdjustTo, OrderType,
    TimeInForce, Venue,
};
use vike_order_sessions::test_support::{key, table};

const SYMBOL: &str = "BTCUSDT";

fn order(
    id: &str,
    side: i32,
    kind: OrderType,
    price: Option<f64>,
    trigger: Option<f64>,
) -> OrderRequest {
    OrderRequest {
        order_client_id: key(id),
        venue: Venue::Binance,
        symbol: SYMBOL.into(),
        side,
        qty: 1.0,
        order_type: kind,
        price,
        trigger_price: trigger,
        ..Default::default()
    }
}

/// A book that has seen one bar at 100 and no quote, so every order rests at its submit.
fn book() -> ExecutionClientPaper {
    let mut c = ExecutionClientPaper::new(Venue::Binance, SYMBOL, 0.0, 0.0, 0.0);
    c.on_bar(&bar(0, 100.0, 100.0, 100.0, 100.0));
    c
}

/// Each level moves the book at itself and not a quarter inside it; the reach is read again after each order.
#[test]
fn each_kind_moves_the_book_at_its_own_level() {
    let mut c = book();
    let sessions = table();
    let inside = |c: &mut ExecutionClientPaper| !c.quote_moves(99.0, 101.0);
    assert!(inside(&mut c), "an empty book: no quote moves it");
    // a buy limit at 95 (the ask), with a discretion of 1: 96
    let mut buy = order("buy", 1, OrderType::Limit, Some(95.0), None);
    buy.attributes =
        Some(OrderAttributes { discretionary_amount: Some(1.0), ..Default::default() });
    c.submit(&buy, &sessions).unwrap();
    assert!(inside(&mut c));
    assert!(!c.quote_moves(90.0, 96.25) && c.quote_moves(90.0, 96.0), "the ask at the discretion");
    // a sell limit at 105 (the bid)
    c.submit(&order("sell", -1, OrderType::Limit, Some(105.0), None), &sessions).unwrap();
    assert!(!c.quote_moves(104.75, 110.0) && c.quote_moves(105.0, 110.0), "the bid at the limit");
    // a sell stop at 90 adjusted at 102, a buy stop at 110, a buy take-profit at 97
    let mut stop = order("stop", -1, OrderType::Stop, None, Some(90.0));
    stop.adjust = Some(OrderStopAdjust { at: 102.0, to: OrderStopAdjustTo::Stop { stop: 99.0 } });
    c.submit(&stop, &sessions).unwrap();
    c.submit(&order("cover", 1, OrderType::Stop, None, Some(110.0)), &sessions).unwrap();
    c.submit(&order("touch", 1, OrderType::TakeProfit, None, Some(97.0)), &sessions).unwrap();
    assert!(inside(&mut c), "the reach holds every level, none inside 99 / 101");
    assert!(c.quote_moves(90.0, 100.0) && !c.quote_moves(90.25, 100.0), "the bid at the stop");
    assert!(
        c.quote_moves(102.0, 103.0) && !c.quote_moves(101.75, 103.0),
        "the bid at the adjustment"
    );
    assert!(c.quote_moves(99.0, 110.0) && !c.quote_moves(99.0, 109.75), "the ask at the buy stop");
    assert!(c.quote_moves(96.0, 97.0) && !c.quote_moves(96.0, 97.25), "the ask at the take-profit");
    // a cancel reads the reach again: the take-profit's level is gone, the limit's 96 holds the ask's side
    c.cancel(key("touch"), &sessions, vike_model::OrderCancelIntent::Unspecified).unwrap();
    assert!(!c.quote_moves(96.0, 96.75), "the take-profit's level left with it");
}

/// A kind any quote may move (a market order resting before the first quote, a trailing order, a post-only order
/// held for its release) makes every price reach, and the book's reach comes back once it has left.
#[test]
fn a_kind_any_quote_moves_makes_every_price_reach() {
    let sessions = table();
    let trailing =
        OrderRequest { trail: Some(5.0), ..order("trail", -1, OrderType::Trailing, None, None) };
    let held = OrderRequest {
        time_in_force: TimeInForce::PostOnly,
        release: Some(OrderRelease { at: 1_000_000, price: None }),
        ..order("held", 1, OrderType::Limit, Some(90.0), None)
    };
    for (case, request) in [
        ("market", order("market", 1, OrderType::Market, None, None)),
        ("trailing", trailing),
        ("post-only held", held),
    ] {
        let mut c = book();
        c.submit(&order("far", 1, OrderType::Limit, Some(50.0), None), &sessions).unwrap();
        assert!(!c.quote_moves(99.0, 101.0), "{case}: the far limit alone");
        c.submit(&request, &sessions).unwrap();
        assert!(c.quote_moves(99.0, 101.0), "{case}: every price reaches");
        c.cancel(request.order_client_id, &sessions, vike_model::OrderCancelIntent::Unspecified)
            .unwrap();
        // the next pass forgets a cancelled post-only order held for its release (`judge`), the others leave at once
        c.on_tick_quote_key(Symbol::new(SYMBOL), 99.0, 101.0, 1);
        assert!(!c.quote_moves(99.0, 101.0), "{case}: gone, the far limit's reach again");
    }
}
