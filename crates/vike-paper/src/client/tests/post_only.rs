//! The post-only law at the paper book: a maker-only order that would TAKE liquidity when it
//! arrives is refused (`RejectCause::PostOnlyWouldCross`), nothing rests and nothing fills; one that
//! would rest, rests and fills later as a maker.
use super::*;
use vike_execution::ExecutionClient;
use vike_model::Venue;
use vike_model::events::RejectCause;
use vike_model::{OrderRequest, OrderType, TimeInForce};
use vike_order_sessions::test_support::{key, table};

fn post_only(order_client_id: &str, side: i32, price: f64) -> OrderRequest {
    OrderRequest {
        order_client_id: key(order_client_id),
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side,
        qty: 1.0,
        order_type: OrderType::Limit,
        price: Some(price),
        time_in_force: TimeInForce::PostOnly,
        ..Default::default()
    }
}

fn drain(c: &mut ExecutionClientPaper) -> Vec<Event> {
    std::iter::from_fn(|| c.poll_events()).collect()
}

fn book_at(close: f64) -> Bar {
    Bar::ohlcv(1_000, close, close, close, close, 10.0)
}

#[test]
fn a_crossing_post_only_buy_is_refused_and_nothing_rests() {
    let mut c = ExecutionClientPaper::new(Venue::Sim, "BTCUSDT", 0.0, 0.0, 0.0);
    c.on_bar(&book_at(100.0));
    c.submit(&post_only("po1", 1, 101.0), &table()).unwrap(); // a buy ABOVE the last price would lift it
    let events = drain(&mut c);
    let [Event::OrderSubmitted(_), Event::OrderRejected(r)] = events.as_slice() else {
        panic!("a crossing post-only order is Submitted then Rejected, got {events:?}");
    };
    assert_eq!(r.cause, Some(RejectCause::PostOnlyWouldCross));
    let shown =
        vike_execution::testing::said(r.error.map(vike_errors::NestedError::written).as_ref(), "");
    assert!(shown.contains("post-only buy at 101"), "{shown}");
    assert!(c.pending.is_empty(), "a refused post-only order must not rest");
    // and the next bar fills nothing: it never existed
    c.on_bar(&Bar::ohlcv(2_000, 100.0, 105.0, 99.0, 100.0, 10.0));
    assert!(drain(&mut c).is_empty(), "no fill for an order that was refused");
    assert!(c.fills.lock().unwrap().is_empty());
}

#[test]
fn touching_the_price_crosses_for_both_sides() {
    let mut c = ExecutionClientPaper::new(Venue::Sim, "BTCUSDT", 0.0, 0.0, 0.0);
    c.on_bar(&book_at(100.0));
    c.submit(&post_only("buy-touch", 1, 100.0), &table()).unwrap();
    c.submit(&post_only("sell-touch", -1, 100.0), &table()).unwrap();
    c.submit(&post_only("sell-through", -1, 99.0), &table()).unwrap();
    let rejected = drain(&mut c)
        .into_iter()
        .filter(|e| matches!(e, Event::OrderRejected(r) if r.cause == Some(RejectCause::PostOnlyWouldCross)))
        .count();
    assert_eq!(rejected, 3);
}

#[test]
fn a_post_only_order_below_the_market_rests_and_fills_as_a_maker_later() {
    let mut c = ExecutionClientPaper::new(Venue::Sim, "BTCUSDT", 0.0, 0.0, 0.0);
    c.on_bar(&book_at(100.0));
    c.submit(&post_only("po2", 1, 95.0), &table()).unwrap(); // a buy under the market: a maker
    let events = drain(&mut c);
    assert!(
        matches!(events.as_slice(), [Event::OrderSubmitted(_), Event::OrderAccepted(_)]),
        "{events:?}"
    );
    assert_eq!(c.pending.len(), 1);
    // the market trades down through it: the resting order fills, at its limit, as a maker
    c.on_bar(&Bar::ohlcv(2_000, 100.0, 100.0, 90.0, 92.0, 10.0));
    let fills = c.fills.lock().unwrap();
    assert_eq!(fills.len(), 1, "{fills:?}");
    assert!(fills[0].is_maker);
}

#[test]
fn a_quoted_bar_is_judged_against_the_side_the_order_would_take() {
    let mut c = ExecutionClientPaper::new(Venue::Sim, "BTCUSDT", 0.0, 0.0, 0.0);
    let bar = book_at(100.0);
    let side = |px: f64| Bar::ohlcv(bar.timestamp, px, px, px, px, 0.0);
    c.on_bar_sides(&bar, Some(&BarSides { bid: side(99.0), ask: side(101.0) }));
    c.submit(&post_only("under-ask", 1, 100.5), &table()).unwrap(); // below the ask: rests although above the last
    c.submit(&post_only("at-ask", 1, 101.0), &table()).unwrap(); // lifts the ask: refused
    let events = drain(&mut c);
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::OrderAccepted(a) if a.order_client_id == key("under-ask")))
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::OrderRejected(r) if r.order_client_id == key("at-ask")
            && r.cause == Some(RejectCause::PostOnlyWouldCross)))
    );
}

/// **A post-only order is judged against its OWN symbol's bar, never a combo leg's** (MOM-3's open question 2): the
/// core hands a book resting a combo every leg's bar, tagged with the leg's symbol, and in a moment where the leg ranks
/// after the book's own symbol the leg's bar comes last. A buy under the book's own close rests although the leg closed
/// lower, and a buy over it is refused although the leg closed higher; on a plain book and on one resting a combo (the
/// body with the kind lists' steps).
#[test]
fn a_post_only_order_is_judged_against_its_own_symbols_bar_never_a_legs() {
    use vike_model::{OrderCombo, OrderComboLeg, build_combo};
    let leg = |close: f64| Bar { symbol: Some(Symbol::new("ETHUSDT")), ..book_at(close) };
    for resting_combo in [false, true] {
        let mut c = ExecutionClientPaper::new(Venue::Sim, "BTCUSDT", 0.0, 0.0, 0.0);
        if resting_combo {
            // never fills: no bar of its second leg comes
            let spread = OrderCombo {
                venue: Venue::Sim,
                side: 1,
                qty: 1.0,
                legs: vec![
                    OrderComboLeg { symbol: "ETHUSDT".into(), ratio: 1, limit: None },
                    OrderComboLeg { symbol: "SOLUSDT".into(), ratio: -1, limit: None },
                ],
                net_limit: None,
                time_in_force: TimeInForce::Gtc,
                account: None,
                order_client_id: None,
            };
            c.submit(&build_combo(&spread, key("combo")).expect("a valid combo"), &table())
                .unwrap();
            assert_eq!(c.combos.len(), 1, "precondition: the combo rests");
        }
        // the book's own bar at 100, then the leg's at 50: a buy at 99 meets no ask of its own symbol
        c.on_bar(&book_at(100.0));
        c.on_bar(&leg(50.0));
        drain(&mut c);
        c.submit(&post_only("under-own", 1, 99.0), &table()).unwrap();
        let events = drain(&mut c);
        assert!(
            matches!(events.as_slice(), [Event::OrderSubmitted(_), Event::OrderAccepted(_)]),
            "combo {resting_combo}: a buy under its own close rests, got {events:?}"
        );
        // the book's own bar at 100 again, then the leg's at 200: a buy at 101 lifts its own symbol's ask
        c.on_bar(&book_at(100.0));
        c.on_bar(&leg(200.0));
        drain(&mut c);
        c.submit(&post_only("over-own", 1, 101.0), &table()).unwrap();
        let events = drain(&mut c);
        let [Event::OrderSubmitted(_), Event::OrderRejected(r)] = events.as_slice() else {
            panic!("combo {resting_combo}: a buy over its own close is refused, got {events:?}");
        };
        assert_eq!(r.cause, Some(RejectCause::PostOnlyWouldCross), "combo {resting_combo}");
    }
}

#[test]
fn before_the_first_bar_there_is_no_price_to_judge_and_the_order_rests() {
    let mut c = ExecutionClientPaper::new(Venue::Sim, "BTCUSDT", 0.0, 0.0, 0.0);
    c.submit(&post_only("early", 1, 1_000_000.0), &table()).unwrap();
    let events = drain(&mut c);
    assert!(matches!(events.last(), Some(Event::OrderAccepted(_))), "{events:?}");
}

#[test]
fn a_post_only_market_order_is_refused_without_a_cause() {
    let mut c = ExecutionClientPaper::new(Venue::Sim, "BTCUSDT", 0.0, 0.0, 0.0);
    c.on_bar(&book_at(100.0));
    let mut req = post_only("m1", 1, 100.0);
    req.order_type = OrderType::Market;
    req.price = None;
    c.submit(&req, &table()).unwrap();
    let events = drain(&mut c);
    let Some(Event::OrderRejected(r)) = events.last() else { panic!("{events:?}") };
    assert_eq!(r.cause, None);
    let shown =
        vike_execution::testing::said(r.error.map(vike_errors::NestedError::written).as_ref(), "");
    assert!(shown.contains("needs a limit order"), "{shown}");
}

#[test]
fn every_other_time_in_force_is_untouched_by_the_post_only_law() {
    // a plain GTC buy at 101 against a last price of 100 is a marketable limit: the paper book
    // accepts it exactly as before (it fills as the engine's limit does), post-only or not.
    let mut c = ExecutionClientPaper::new(Venue::Sim, "BTCUSDT", 0.0, 0.0, 0.0);
    c.on_bar(&book_at(100.0));
    let mut req = post_only("gtc", 1, 101.0);
    req.time_in_force = TimeInForce::Gtc;
    c.submit(&req, &table()).unwrap();
    let events = drain(&mut c);
    assert!(matches!(events.last(), Some(Event::OrderAccepted(_))), "{events:?}");
}
