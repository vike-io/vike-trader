//! An order HELD for its release on the history clock (`crates/vike-core/src/runtime/cold/held_release.rs`'s module
//! doc): judged at each step the run takes, on that step's bars, never by a timer between two steps. It is released at
//! the first step at or after its time whose prices meet its condition, then fills by the market-order law (the next
//! bar's open); one whose condition never holds stays held and the run ends.

use super::*;

use vike_model::{OrderRelease, OrderReleasePrice, OrderReleasePriceSide};

/// Holds a market buy of 2 of its own symbol on its first bar, released by its release.
struct BuyHeld(Option<OrderRelease>);

impl Strategy<LiveBroker<'_>> for BuyHeld {
    fn on_bar(&mut self, broker: &mut LiveBroker, _bar: &Bar) {
        if let Some(release) = self.0.take() {
            broker.submit_market_at(SymbolId::OWN, 1, 2.0, release);
        }
    }
}

/// BTCUSDT's 1h bars from `START`, the `k`-th opening and closing at `prices[k]`.
fn bars(prices: &[(f64, f64)]) -> Arc<Vec<Bar>> {
    let symbol = Some(vike_marketdata::Symbol::new("BTCUSDT"));
    let bar = |(k, &(open, close)): (usize, &(f64, f64))| Bar {
        timestamp: START + k as i64 * HOUR,
        open,
        high: open.max(close),
        low: open.min(close),
        close,
        volume: 10.0,
        symbol,
    };
    Arc::new(prices.iter().enumerate().map(bar).collect())
}

/// A release from bar 2's open once BTCUSDT stands at or above 101.
fn at_101() -> OrderRelease {
    let price = OrderReleasePrice {
        symbol: vike_marketdata::Symbol::new("BTCUSDT"),
        level: 101.0,
        side: OrderReleasePriceSide::Above,
        venue: None,
    };
    OrderRelease { at: START + 2 * HOUR, price: Some(price) }
}

/// The history run of [`BuyHeld`] with `release` over `prices`, then every deadline it left, as a backtest drains
/// them (`crates/vike-backtest/src/run/core_route.rs`): each fill its book made as `(hour from START, size, price)`,
/// and how many orders the run's end still holds.
fn run(release: OrderRelease, prices: &[(f64, f64)]) -> (Vec<(i64, f64, f64)>, usize) {
    let mount = mount_of(Venue::Sim, "BTCUSDT", "1h", Box::new(BuyHeld(Some(release))));
    let config =
        CoreConfig { seed_cash: 100_000.0, strategy: Some(mount), ..CoreConfig::default() };
    let mut stepper = CoreStepper::new(paper_engine(), Vec::new(), config, START);
    let key = vike_model::SeriesKey::from_words("sim", "BTCUSDT", "1h").expect("a roster venue");
    let id = stepper.series(key, bars(prices));
    stepper.run(&[id]);
    let mut left = 100;
    while let Some(due) = stepper.next_deadline().filter(|&due| due < i64::MAX) {
        left -= 1;
        assert!(left > 0, "the run's deadlines never end: the next at {}", due - START);
        stepper.at(due);
        stepper.boundary();
    }
    assert_eq!(stepper.fault(), None);
    let fills = stepper.engine(0).client.fills.lock().unwrap().clone();
    let fills = fills.iter().map(|f| ((f.timestamp - START) / HOUR, f.size, f.price)).collect();
    (fills, stepper.finish().held_exits.len())
}

/// **A price-held order is judged at each step, on its bar's close**: held from bar 2's open until BTCUSDT stands at
/// 101, it is released at bar 3's close (101.2, the first close past 101) and fills 2 at bar 4's open; the run ends.
#[test]
fn a_price_held_order_is_released_at_the_first_step_its_condition_holds() {
    let flat = (100.0, 100.0);
    let prices = [flat, flat, flat, (100.0, 101.2), (101.2, 101.3), (101.3, 101.3)];
    let (fills, held) = run(at_101(), &prices);
    assert_eq!(fills, [(4, 2.0, 101.2)], "released at bar 3's close, filled at bar 4's open");
    assert_eq!(held, 0);
}

/// **A price-held order whose condition never holds stays held, and the run ends**: no step's close reaches 101.
#[test]
fn a_price_held_order_whose_condition_never_holds_stays_held_and_the_run_ends() {
    let (fills, held) = run(at_101(), &[(100.0, 100.0); 6]);
    assert!(fills.is_empty(), "nothing released: {fills:?}");
    assert_eq!(held, 1, "the order is still held at the run's end");
}

/// **A time-held order whose time falls between two steps goes at the next step**: released at half past bar 2's open,
/// it is sent at bar 2's close and fills at bar 3's open (101), never at bar 2's (99), a price from before its release.
#[test]
fn a_time_held_order_between_two_steps_fills_from_the_next_step() {
    let release = OrderRelease { at: START + 2 * HOUR + HOUR / 2, price: None };
    let prices = [(100.0, 100.0), (100.0, 100.0), (99.0, 99.0), (101.0, 101.0), (101.0, 101.0)];
    let (fills, held) = run(release, &prices);
    assert_eq!(fills, [(3, 2.0, 101.0)], "filled at bar 3's open");
    assert_eq!(held, 0);
}
