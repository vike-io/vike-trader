//! An order placed while a live moment WAITS (the moments spec's §3.8, `ExecutionClient::bars_closed`): the bar that
//! closed before it and is handed over when its moment goes must not fill it, since that bar's path holds prices from
//! before the order. The next bar does. An order placed before the core said the bars closed fills as ever, and a book
//! the core says nothing to (every backtest, the r7 gate) judges every order on every bar, byte for byte.

use super::support::bar;
use super::*;
use vike_execution::ExecutionClient;
use vike_model::Venue;
use vike_model::{OrderRelease, OrderReleasePrice, OrderReleasePriceSide, OrderRequest, OrderType};
use vike_order_sessions::test_support::{key, table};

const SYMBOL: &str = "BTCUSDT";
const HOUR: i64 = 3_600_000;
/// The waiting bar's open; it closes at `NOON + HOUR`.
const NOON: i64 = 12 * HOUR;

fn book() -> ExecutionClientPaper {
    ExecutionClientPaper::new(Venue::Binance, SYMBOL, 0.0, 0.0, 0.0)
}

/// A buy limit at `price`, which the waiting bar's low reaches.
fn buy_limit(id: &str, price: f64) -> OrderRequest {
    OrderRequest {
        order_client_id: key(id),
        venue: vike_model::Venue::Binance,
        symbol: SYMBOL.into(),
        side: 1,
        qty: 1.0,
        order_type: OrderType::Limit,
        price: Some(price),
        ..Default::default()
    }
}

/// The stamp of every fill so far.
fn filled(c: &ExecutionClientPaper) -> Vec<i64> {
    c.fills.lock().unwrap().iter().map(|f| f.timestamp).collect()
}

/// The bar 12:00 to 13:00 trades down to 95; the one after, 13:00 to 14:00, opens at 99 and trades down to 98.
fn waiting_bar() -> Bar {
    bar(NOON, 100.0, 101.0, 95.0, 100.0)
}

fn next_bar() -> Bar {
    bar(NOON + HOUR, 99.0, 100.0, 98.0, 99.5)
}

/// **The waiting bar does not fill an order placed while it waited**: the core says the 13:00 bars closed, a buy limit
/// at 96 comes in (12:00's low of 95 would fill it), and the 12:00 bar handed over at the moment's release leaves it
/// resting; the 13:00 bar's path, all after the order, is where it is judged (its low of 98 does not reach 96, so it
/// rests on, and a limit its low does reach fills there).
#[test]
fn an_order_placed_while_its_moment_waits_skips_the_bar_that_closed_before_it() {
    let mut c = book();
    c.on_bar(&bar(NOON - HOUR, 100.0, 100.0, 100.0, 100.0));
    c.bars_closed(NOON + HOUR);
    c.submit(&buy_limit("during-the-wait", 96.0), &table()).unwrap();
    c.submit(&buy_limit("during-the-wait-too", 98.5), &table()).unwrap();
    c.on_bar(&waiting_bar());
    assert!(filled(&c).is_empty(), "no order placed after the close fills on the bar before it");
    c.on_bar(&next_bar());
    assert_eq!(
        filled(&c),
        [NOON + HOUR],
        "the next bar's path judges them: the limit at 98.5 fills there"
    );
}

/// **The plain door stamps the same wait** (`ExecutionClient::submit_born_plain`, `ExecutionClientPaper::submit_as`'s
/// copy with no kind arm: the closed bars are the BOOK's fact, so the stamp stands in both copies). The scene above,
/// its two limits held plain and sent by the plain door: each rests with its release at the close, the waiting bar
/// fills neither, and the next bar fills the limit its low reaches.
///
/// ⚠ Mutation proof: put the `closed_through` stamp behind `!PLAIN` and both limits fill on the waiting bar.
#[test]
fn a_plain_order_placed_while_its_moment_waits_skips_the_bar_that_closed_before_it() {
    let mut slab = vike_execution::OrderSlab::default();
    let mut c = book();
    c.on_bar(&bar(NOON - HOUR, 100.0, 100.0, 100.0, 100.0));
    c.bars_closed(NOON + HOUR);
    for (id, price) in [("during-the-wait", 96.0), ("during-the-wait-too", 98.5)] {
        let mut request = buy_limit(id, price);
        let held = vike_model::OrderRequestPlain::write(&mut request, Some(price))
            .expect("a limit at a finite price");
        c.submit_born_plain(held.lent(), &table(), slab.insert(()), held.symbol).unwrap();
    }
    let at_the_close = Some(OrderRelease { at: NOON + HOUR, price: None });
    assert!(c.pending.iter().all(|o| o.release == at_the_close), "{:?}", *c.pending);
    c.on_bar(&waiting_bar());
    assert!(filled(&c).is_empty(), "no order placed after the close fills on the bar before it");
    c.on_bar(&next_bar());
    assert_eq!(
        filled(&c),
        [NOON + HOUR],
        "the next bar's path judges them: the limit at 98.5 fills there"
    );
}

/// **An order placed BEFORE the core said the bars closed fills on the waiting bar, as ever**, and a book the core says
/// nothing to (a backtest) fills both orders on it.
#[test]
fn an_order_placed_before_the_close_and_every_order_of_a_backtest_fill_as_before() {
    let mut c = book();
    c.on_bar(&bar(NOON - HOUR, 100.0, 100.0, 100.0, 100.0));
    c.submit(&buy_limit("before", 96.0), &table()).unwrap();
    c.bars_closed(NOON + HOUR);
    c.submit(&buy_limit("during", 96.0), &table()).unwrap();
    c.on_bar(&waiting_bar());
    assert_eq!(filled(&c), [NOON], "only the order placed before the close fills on its bar");

    let mut backtest = book();
    backtest.on_bar(&bar(NOON - HOUR, 100.0, 100.0, 100.0, 100.0));
    backtest.submit(&buy_limit("one", 96.0), &table()).unwrap();
    backtest.submit(&buy_limit("two", 96.0), &table()).unwrap();
    backtest.on_bar(&waiting_bar());
    assert_eq!(
        filled(&backtest),
        [NOON, NOON],
        "told nothing, the book judges every order on every bar"
    );
}

/// **The placement rides the resting order's own release**: one the order states stays when it is later, and is raised
/// to the close (its price condition kept) when it is earlier; the request's release is untouched. A book the core says
/// nothing to rests an order with no release at all, byte for byte.
#[test]
fn an_order_placed_while_its_moment_waits_rests_with_a_release_no_earlier_than_the_close() {
    let condition = Some(OrderReleasePrice {
        symbol: SYMBOL.into(),
        level: 90.0,
        side: OrderReleasePriceSide::Above,
        venue: None,
    });
    let rows = [
        ("no release of its own", None, Some(OrderRelease { at: NOON + HOUR, price: None })),
        (
            "a later release of its own",
            Some(OrderRelease { at: NOON + 2 * HOUR, price: None }),
            Some(OrderRelease { at: NOON + 2 * HOUR, price: None }),
        ),
        (
            "an earlier conditional release",
            Some(OrderRelease { at: NOON - HOUR, price: condition }),
            Some(OrderRelease { at: NOON + HOUR, price: condition }),
        ),
    ];
    for (case, own, rests) in rows {
        let mut c = book();
        c.on_bar(&bar(NOON - 2 * HOUR, 100.0, 100.0, 100.0, 100.0));
        c.bars_closed(NOON + HOUR);
        let request = OrderRequest { release: own, ..buy_limit("o", 96.0) };
        c.submit(&request, &table()).unwrap();
        assert_eq!(c.pending[0].release, rests, "{case}");
    }
    let mut backtest = book();
    backtest.submit(&buy_limit("o", 96.0), &table()).unwrap();
    assert_eq!(backtest.pending[0].release, None, "told nothing: no release");
}
