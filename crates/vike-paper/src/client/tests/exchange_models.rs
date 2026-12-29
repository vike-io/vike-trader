//! The opt-in exchange models of a paper book (`client/models.rs`): off, each builder adds nothing; on, the latency
//! gate holds what is sent on the quote clock and what the core hears of a quote's fill, the stale-price wait holds a
//! market order past a stale bar, and the maker law fills a quote whole outside the volume cap. Their bit-for-bit
//! identity with the simulator is held by `crates/vike-simulator/tests/r7_gate/exchange_models.rs`.

use super::support::{bar, drain};
use super::*;
use vike_execution::ExecutionClient;
use vike_fills::latency::LatencyModelKind;
use vike_model::events::CancelCause;
use vike_model::{OrderCancelIntent, OrderType, Venue};
use vike_order_sessions::test_support::{key, table};

const SYMBOL: &str = "BTCUSDT";
const MINUTE: i64 = 60_000;
const MS: i64 = 1_000_000;

fn book() -> ExecutionClientPaper {
    ExecutionClientPaper::new(Venue::Sim, SYMBOL, 0.0, 0.0, 0.0)
}

fn req(
    id: &str,
    kind: OrderType,
    side: i32,
    qty: f64,
    price: Option<f64>,
    at: i64,
) -> OrderRequest {
    OrderRequest {
        order_client_id: key(id),
        venue: Venue::Sim,
        symbol: SYMBOL.into(),
        side,
        qty,
        order_type: kind,
        price,
        timestamp: at,
        ..Default::default()
    }
}

/// `(size, price, timestamp)` of every fill the book made so far, at the match.
fn fills(c: &ExecutionClientPaper) -> Vec<(f64, f64, i64)> {
    c.fills.lock().unwrap().iter().map(|f| (f.size, f.price, f.timestamp)).collect()
}

fn heard_fills(events: &[Event]) -> usize {
    events.iter().filter(|e| matches!(e, Event::OrderFilled(_))).count()
}

fn quote(c: &mut ExecutionClientPaper, at: i64, bid: f64, ask: f64) {
    c.on_tick_quote_key(Symbol::new(SYMBOL), bid, ask, at);
}

/// The cause of each `OrderCanceled` in `events`, in order.
fn causes(events: Vec<Event>) -> Vec<CancelCause> {
    events
        .iter()
        .filter_map(|event| match event {
            Event::OrderCanceled(canceled) => Some(canceled.cause),
            _ => None,
        })
        .collect()
}

/// **Off, every builder adds nothing**: the book holds no terms, so its bar and quote doors are the plain book's.
#[test]
fn the_models_off_add_no_terms() {
    let c = book().with_latency_model(None).with_price_staleness(None).with_maker_law(false);
    assert!(c.terms.is_none(), "an off model must not arm the terms");
}

/// **A market order waits out a stale bar** (`vike_fills::staleness`, bound 0): placed after a traded bar, it skips the
/// next bar, which traded nothing, and fills at the open of the first bar that traded; without the wait it fills on
/// the quiet bar.
#[test]
fn a_market_order_waits_out_a_stale_bar() {
    let run = |bound: Option<i64>| {
        let mut c = book().with_price_staleness(bound);
        c.on_bar(&Bar { volume: 10.0, ..bar(0, 100.0, 100.0, 100.0, 100.0) });
        c.submit(&req("m", OrderType::Market, 1, 1.0, None, 0), &table()).unwrap();
        c.on_bar(&bar(MINUTE, 101.0, 101.0, 101.0, 101.0));
        c.on_bar(&Bar { volume: 5.0, ..bar(2 * MINUTE, 102.0, 102.0, 102.0, 102.0) });
        fills(&c)
    };
    assert_eq!(run(None), [(1.0, 101.0, MINUTE)]);
    assert_eq!(run(Some(0)), [(1.0, 102.0, 2 * MINUTE)]);
}

/// **An order sent on a quote rests only `entry()` later, and its fill is heard `response()` after it filled**: a
/// market buy sent at the quote of 0 with an entry of 250 ms meets no quote before 300, fills there at its ask, and the
/// core hears the fill at the next quote (a response of 0 still waits one event, the simulator's drain).
#[test]
fn an_order_sent_on_a_quote_waits_its_entry_latency() {
    let mut c = book().with_latency_model(Some(LatencyModelKind::constant(250 * MS, 0)));
    quote(&mut c, 0, 99.0, 100.0);
    c.submit(&req("m", OrderType::Market, 1, 1.0, None, 0), &table()).unwrap();
    for at in [100, 200] {
        quote(&mut c, at, 99.0, 100.0);
    }
    assert!(fills(&c).is_empty(), "in flight until 250 ms");
    quote(&mut c, 300, 100.0, 101.0);
    assert_eq!(fills(&c), [(1.0, 101.0, 300)], "the first quote at or after its landing");
    assert_eq!(heard_fills(&drain(&mut c)), 0, "the fill is held for the response leg");
    quote(&mut c, 400, 100.0, 101.0);
    assert_eq!(heard_fills(&drain(&mut c)), 1, "heard at the next event");
}

/// **A cancel sent too late cannot save its order**: a buy limit at 99.5 sent at 100 ms lands at 250, its cancel sent
/// at 200 lands at 350, and the ask touches 99 at 300: it fills there; with no latency the cancel wins.
#[test]
fn a_cancel_sent_too_late_cannot_save_its_order() {
    let run = |model: Option<LatencyModelKind>| {
        let mut c = book().with_latency_model(model);
        quote(&mut c, 0, 100.0, 101.0);
        quote(&mut c, 100, 100.0, 101.0);
        c.submit(&req("l", OrderType::Limit, 1, 1.0, Some(99.5), 100), &table()).unwrap();
        quote(&mut c, 200, 100.0, 101.0);
        c.cancel(key("l"), &table(), OrderCancelIntent::Unspecified).unwrap();
        quote(&mut c, 300, 98.0, 99.0);
        quote(&mut c, 400, 98.0, 99.0);
        fills(&c)
    };
    assert!(run(None).is_empty(), "no latency: the cancel lands first");
    assert_eq!(run(Some(LatencyModelKind::constant(150 * MS, 0))), [(1.0, 99.0, 300)]);
}

/// **A cancel the gate holds lands with the cause it was sent for**: a resting buy's cancel sent for an OCO at 300 ms
/// under an entry of 150 ms says nothing until it lands at 450, and its `OrderCanceled` there states `oco`.
#[test]
fn a_held_cancel_lands_with_the_cause_it_was_sent_for() {
    let mut c = book().with_latency_model(Some(LatencyModelKind::constant(150 * MS, 0)));
    quote(&mut c, 0, 100.0, 101.0);
    quote(&mut c, 100, 100.0, 101.0);
    c.submit(&req("l", OrderType::Limit, 1, 1.0, Some(90.0), 100), &table()).unwrap();
    quote(&mut c, 300, 100.0, 101.0);
    assert!(c.resting(key("l")).is_some(), "the order landed at 250 ms and rests");
    c.cancel_numbered(key("l"), &table(), None, OrderCancelIntent::Unspecified, CancelCause::Oco)
        .unwrap();
    quote(&mut c, 400, 100.0, 101.0);
    assert!(causes(drain(&mut c)).is_empty(), "in flight until 450 ms");
    quote(&mut c, 500, 100.0, 101.0);
    quote(&mut c, 600, 100.0, 101.0);
    assert_eq!(causes(drain(&mut c)), [CancelCause::Oco]);
    assert!(fills(&c).is_empty(), "it never filled");
}

/// **A cancel that names a stale number is held by its key, with its cause**: the gate finds no order under the
/// number and the book rests none under it, so the door asks the gate again by the key alone (`cancel_numbered`'s
/// second `hold_cancel`); the cancel says nothing until it lands at 450 ms, and its `OrderCanceled` states `ouo`.
#[test]
fn a_held_cancel_found_by_its_key_alone_lands_with_its_cause() {
    let mut slab = vike_execution::OrderSlab::default();
    let (known, stale) = (slab.insert(()), slab.insert(()));
    let mut c = book().with_latency_model(Some(LatencyModelKind::constant(150 * MS, 0)));
    quote(&mut c, 0, 100.0, 101.0);
    quote(&mut c, 100, 100.0, 101.0);
    let limit = req("l", OrderType::Limit, 1, 1.0, Some(90.0), 100);
    c.submit_numbered(&limit, &table(), Some(known), Symbol::new(SYMBOL)).unwrap();
    quote(&mut c, 300, 100.0, 101.0);
    c.cancel_numbered(
        key("l"),
        &table(),
        Some(stale),
        OrderCancelIntent::Unspecified,
        CancelCause::Ouo,
    )
    .unwrap();
    quote(&mut c, 400, 100.0, 101.0);
    assert!(causes(drain(&mut c)).is_empty(), "PREMISE: the gate holds it, in flight until 450 ms");
    quote(&mut c, 500, 100.0, 101.0);
    quote(&mut c, 600, 100.0, 101.0);
    assert_eq!(causes(drain(&mut c)), [CancelCause::Ouo]);
}

/// **A quote of the maker law fills whole outside the volume cap**: a buy of 2 at 95 on a bar that trades 4 down
/// through it, under a cap of a quarter, fills 1 by the ordinary law and 2 by the maker law (`quotes_law.rs`'s rule).
#[test]
fn a_quote_fills_whole_outside_the_volume_cap() {
    let run = |optimistic: bool| {
        let mut c = book().with_volume_limit(0.25).with_maker_law(optimistic);
        c.on_bar(&Bar { volume: 4.0, ..bar(0, 100.0, 101.0, 99.0, 100.0) });
        c.submit(&req("q", OrderType::Limit, 1, 2.0, Some(95.0), 0), &table()).unwrap();
        c.on_bar(&Bar { volume: 4.0, ..bar(MINUTE, 100.0, 100.0, 94.0, 95.0) });
        fills(&c)
    };
    assert_eq!(run(false), [(1.0, 95.0, MINUTE)]);
    assert_eq!(run(true), [(2.0, 95.0, MINUTE)]);
}
