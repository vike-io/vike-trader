//! Property tests for the price an OANDA instrument is written with ([`vike_oanda::InstrumentGrid::price`]),
//! on the two grids that matter today: five decimals (`EUR_USD` and the other majors) and three (`USD_JPY`,
//! `EUR_JPY`, `GBP_JPY`). OANDA refuses a price with more decimals than the instrument's `displayPrecision`
//! (`PRICE_PRECISION_EXCEEDED`). The writer keeps no grid law of its own: a price reaches it already put on the lent
//! grid by the gate's (`vike_risk::put_order_on_grid`, what `GridBookLent::put_on_grid` runs). So the laws are:
//!
//! (1) PRECISION: the text has EXACTLY `displayPrecision` decimals, never more;
//! (2) ROUND-TRIP: a price on the grid (`n * tick`, the gate's own product, or the shortest decimal a person
//!     types) comes out as the very grid point it names;
//! (3) THE GATE'S LAW, ONE: an off-grid limit put through the gate's law goes to the tick in the trader's favour, a
//!     BUY down and a SELL up (`vike_model::snap_limit`), and is written as that point;
//! (4) the five-decimal grid writes byte-for-byte what the adapter's old `format!("{p:.5}")` wrote for every
//!     price the engine can hand over, which is what keeps EUR/AUD/GBP/NZD unchanged.
//!
//! The integer-tick comparisons are exact; the only tolerance is the float noise (a few ULP) around the
//! half-tick bound, spelled out where it is used. The quantizer underneath is the pinned
//! `vike_bridge_core::format::format_to_step` (its own laws: `crates/vike-bridge-core/tests/format_property_tests.rs`).
//!
//! ⚠ **Docs-shaped**: the precisions are those OANDA's documentation gives for these instruments
//! (<https://developer.oanda.com/rest-live-v20/primitives-df/>); nothing was captured from a practice
//! account.

use proptest::prelude::*;
use vike_model::{OrderRequest, OrderType, SymbolProperties};
use vike_oanda::InstrumentGrid;

/// `(decimals, tick, 10^decimals)` of the two grids.
const GRIDS: [(usize, f64, f64); 2] = [(5, 0.00001, 1e5), (3, 0.001, 1e3)];

fn lent(tick: f64) -> SymbolProperties {
    SymbolProperties { tick_size: tick, step_size: 1.0, ..Default::default() }
}

fn grid(tick: f64) -> InstrumentGrid {
    InstrumentGrid::from_properties(&lent(tick)).expect("a power-of-ten tick is a grid")
}

/// A limit's price as the exec client writes it: put on the lent grid by the gate's law, then written.
fn signed(tick: f64, side: i32, price: f64) -> String {
    let mut req = OrderRequest {
        side,
        qty: 1000.0,
        price: Some(price),
        order_type: OrderType::Limit,
        ..Default::default()
    };
    vike_risk::put_order_on_grid(&mut req, &lent(tick));
    grid(tick).price(req.price.expect("a limit keeps its price"))
}

fn decimals(text: &str) -> usize {
    text.split_once('.').map_or(0, |(_, frac)| frac.len())
}

/// The text as a whole number of ticks (`"150.123"` at three decimals is 150123).
fn ticks(text: &str) -> i128 {
    text.replace('.', "").parse().unwrap_or_else(|e| panic!("{text:?} is not a plain decimal: {e}"))
}

fn any_grid() -> impl Strategy<Value = (usize, f64, f64)> {
    prop::sample::select(GRIDS.to_vec())
}

/// Float noise allowed around a bound: a few ULP of the price (`4 * EPSILON`, relative).
fn noise(price: f64) -> f64 {
    price * 4.0 * f64::EPSILON
}

proptest! {
    /// (1) + (2): the grid point the engine's own rounding names comes out exactly, written alone or signed.
    #[test]
    fn an_engine_rounded_price_is_written_as_its_grid_point(
        (d, tick, _scale) in any_grid(),
        n in 1_u64..=200_000_000,
    ) {
        let price = n as f64 * tick; // the engine's `(x / step).round() * step`
        let text = grid(tick).price(price);
        prop_assert_eq!(decimals(&text), d, "{}", text);
        prop_assert_eq!(ticks(&text), i128::from(n), "{}", text);
        for side in [1, -1] {
            prop_assert_eq!(signed(tick, side, price), text.clone(), "side {}", side);
        }
    }

    /// (2) again for the shortest decimal image (what a person types: `150.123`).
    #[test]
    fn a_typed_decimal_is_written_as_itself(
        (d, tick, scale) in any_grid(),
        n in 1_u64..=200_000_000,
    ) {
        let price = n as f64 / scale;
        let text = grid(tick).price(price);
        prop_assert_eq!(decimals(&text), d);
        prop_assert_eq!(ticks(&text), i128::from(n), "{}", text);
        for side in [1, -1] {
            prop_assert_eq!(signed(tick, side, price), text.clone(), "side {}", side);
        }
    }

    /// (3) exactly: between two grid points a BUY limit goes to the lower and a SELL to the upper.
    #[test]
    fn an_off_grid_limit_goes_to_the_tick_in_the_traders_favour(
        (d, tick, scale) in any_grid(),
        n in 1_u64..=200_000_000,
        frac in 0.05_f64..0.95,
    ) {
        let price = (n as f64 + frac) / scale;
        for (side, at) in [(1, i128::from(n)), (-1, i128::from(n) + 1)] {
            let text = signed(tick, side, price);
            prop_assert_eq!(decimals(&text), d);
            prop_assert_eq!(ticks(&text), at, "side {} {} for {}", side, text, price);
        }
    }

    /// (1) + (3) for ANY price in the real range: the decimals are exact, each side's written price is within a tick
    /// (up to float noise), and a buy is never written above a sell, one tick apart at most.
    #[test]
    fn any_price_keeps_the_precision_within_a_tick_on_its_side(
        (d, tick, _scale) in any_grid(),
        price in 1e-3_f64..1e6,
    ) {
        let (buy, sell) = (signed(tick, 1, price), signed(tick, -1, price));
        for text in [&buy, &sell] {
            prop_assert_eq!(decimals(text), d, "{} for {}", text, price);
            let written = text.parse::<f64>().expect("a plain decimal");
            prop_assert!((written - price).abs() <= tick + noise(price), "{} for {}", text, price);
        }
        let apart = ticks(&sell) - ticks(&buy);
        prop_assert!((0..=1).contains(&apart), "{} and {} for {}", buy, sell, price);
    }

    /// (4) the five-decimal grid is byte-identical to the old fixed `{:.5}` for every price the engine hands
    /// over (and for the typed decimal): EUR/AUD/GBP/NZD do not change.
    #[test]
    fn the_five_decimal_grid_is_what_the_fixed_format_wrote(n in 1_u64..=10_000_000) {
        let majors = grid(0.00001);
        for price in [n as f64 * 0.00001, n as f64 / 1e5] {
            prop_assert_eq!(majors.price(price), format!("{price:.5}"));
        }
    }
}

/// The edges a generator rarely lands on, pinned by example: a price below one tick, exactly one tick, a
/// whole number, and the gate's snap of the prices a JPY desk quotes, a buy down and a sell up.
#[test]
fn the_edges() {
    let (eur, jpy) = (grid(0.00001), grid(0.001));
    assert_eq!(eur.price(0.00001), "0.00001");
    assert_eq!(jpy.price(100.0), "100.000");
    assert_eq!(signed(0.00001, -1, 0.000_006), "0.00001");
    assert_eq!(signed(0.00001, 1, 0.000_006), "0.00000", "a buy under one tick goes down to none");
    for price in [149.9996, 149.9994] {
        assert_eq!(signed(0.001, 1, price), "149.999", "{price}");
        assert_eq!(signed(0.001, -1, price), "150.000", "{price}");
    }
}
