//! `ExecutionClient::fill_at_open` on the BAR clock (spec §3.4, "the core over paper"): the increases a rebalance
//! releases once its reductions filled at a bar's open are placed after that bar closed, which this book meets on the
//! NEXT bar; the core names them, and they fill at the open of the last bar the book was shown, stamped with its window
//! start, as the simulator fills both waves at one open. An order it does not name keeps resting; nothing fills before
//! the first bar; and an order submitted after the core said the bars closed (`bars_closed`) meets that open all the
//! same when it is named.

use super::support::{bar, drain};
use super::*;
use vike_execution::ExecutionClient;
use vike_marketdata::BarSides;
use vike_model::Venue;
use vike_model::events::Event;
use vike_model::{OrderRequest, OrderType};
use vike_order_sessions::test_support::{key, table};

const SYMBOL: &str = "BTCUSDT";
/// 12:00 UTC of the first day, the bar's window start.
const NOON: i64 = 12 * 3_600_000;
const HOUR: i64 = 3_600_000;

fn book() -> ExecutionClientPaper {
    ExecutionClientPaper::new(Venue::Binance, SYMBOL, 0.0, 0.0, 0.0)
}

fn market(id: &str, side: i32, at: i64) -> OrderRequest {
    OrderRequest {
        order_client_id: key(id),
        venue: vike_model::Venue::Binance,
        symbol: SYMBOL.into(),
        side,
        qty: 1.0,
        order_type: OrderType::Market,
        timestamp: at,
        ..Default::default()
    }
}

/// `(side, price, timestamp)` of every fill so far, in emit order.
fn fills(c: &ExecutionClientPaper) -> Vec<(i32, f64, i64)> {
    c.fills.lock().unwrap().iter().map(|f| (f.side, f.price, f.timestamp)).collect()
}

/// **A named order fills at the last bar's open, at its window start; an unnamed one waits for the next bar.** A buy
/// and a sell on a bare candle both meet its open; on a bar with quote sides each meets its own side's open.
#[test]
fn a_named_order_fills_at_the_last_bars_open_and_an_unnamed_one_keeps_resting() {
    let mut c = book();
    c.on_bar(&bar(NOON, 100.0, 101.0, 99.0, 100.5));
    c.submit(&market("buy", 1, NOON + HOUR), &table()).unwrap();
    c.submit(&market("sell", -1, NOON + HOUR), &table()).unwrap();
    c.submit(&market("manual", 1, NOON + HOUR), &table()).unwrap();
    drain(&mut c);
    assert!(
        fills(&c).is_empty(),
        "the bar clock meets an order placed after the bar on the next one"
    );
    c.fill_at_open(&[key("buy"), key("sell")]);
    assert_eq!(
        fills(&c),
        [(1, 100.0, NOON), (-1, 100.0, NOON)],
        "both at the candle's open, stamped at its window start"
    );
    assert!(drain(&mut c).iter().any(|e| matches!(e, Event::OrderFilled(_))), "reported");
    c.on_bar(&bar(NOON + HOUR, 102.0, 103.0, 101.0, 102.5));
    assert_eq!(fills(&c)[2], (1, 102.0, NOON + HOUR), "the unnamed one: the next bar");

    let mut sided = book();
    let sides = BarSides {
        bid: bar(NOON, 99.9, 100.9, 98.9, 100.4),
        ask: bar(NOON, 100.0, 101.0, 99.0, 100.5),
    };
    sided.on_bar_sides(&bar(NOON, 99.95, 100.95, 98.95, 100.45), Some(&sides));
    sided.submit(&market("buy", 1, NOON + HOUR), &table()).unwrap();
    sided.submit(&market("sell", -1, NOON + HOUR), &table()).unwrap();
    sided.fill_at_open(&[key("buy"), key("sell")]);
    assert_eq!(fills(&sided), [(1, 100.0, NOON), (-1, 99.9, NOON)], "each at its own side's open");
}

/// **Nothing before the first bar**: a book shown no bar has no open to fill at, so a named order keeps resting.
#[test]
fn nothing_fills_at_an_open_before_the_first_bar() {
    let mut c = book();
    c.submit(&market("buy", 1, NOON), &table()).unwrap();
    c.fill_at_open(&[key("buy")]);
    assert!(fills(&c).is_empty());
    c.on_bar(&bar(NOON, 100.0, 101.0, 99.0, 100.5));
    assert_eq!(fills(&c), [(1, 100.0, NOON)], "it met its first bar as any order does");
}

/// **An order submitted after the core said the bars closed meets that open when it is named**: the deferral
/// `bars_closed` gives it (no bar that opened before it judges it) is the one the core lifts by naming it; an unnamed
/// order submitted then still waits for the next bar.
#[test]
fn a_named_order_meets_the_open_though_the_bars_were_said_closed() {
    let mut c = book();
    c.on_bar(&bar(NOON, 100.0, 101.0, 99.0, 100.5));
    c.bars_closed(NOON + HOUR);
    c.submit(&market("buy", 1, NOON + HOUR), &table()).unwrap();
    c.submit(&market("manual", 1, NOON + HOUR), &table()).unwrap();
    c.fill_at_open(&[key("buy")]);
    assert_eq!(fills(&c), [(1, 100.0, NOON)]);
    c.on_bar(&bar(NOON + HOUR, 102.0, 103.0, 101.0, 102.5));
    assert_eq!(fills(&c)[1], (1, 102.0, NOON + HOUR));
}
