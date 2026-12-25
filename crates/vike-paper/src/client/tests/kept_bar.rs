//! An idle book KEEPS its bar's prices and makes the two references where they are read (`KeptBar`): every reader
//! (`last_taker`, `last_bar`) sees the bits the eager branch writes, whatever comes between (a quote with both sides
//! or one, a bar with sides, another symbol's bar, a bar whose quote window closes), live or history. Which bar is kept
//! is the idle word's (`busy`, `client/watched.rs`): every add door un-idles a settled book, and a state changed past
//! the door trips the word's law at the next bar.

use super::support::bar;
use super::*;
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
        Step::Bar(other),       // another symbol's bar: its taker, the bar unmoved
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
    use vike_model::test_support::{key, table};
    use vike_model::{OrderCombo, OrderComboLeg, OrderRecord, OrderRelease, OrderRequest};
    use vike_model::{OrderType, TimeInForce, build_combo};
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
        c.on_bar(&bar(2, 100.0, 101.0, 99.0, 100.5));
        assert!(c.kept.is_none(), "{case}: the eager branch judged the bar");
        assert_eq!(c.fills.lock().unwrap().len(), 1, "{case}: it filled");
        assert!(c.pending.is_empty() && c.expiry.is_empty(), "{case}: nothing left");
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
    use vike_model::test_support::{key, table};
    use vike_model::{OrderRequest, OrderType};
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
