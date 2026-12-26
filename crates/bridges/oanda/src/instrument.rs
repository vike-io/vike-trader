//! The grid ONE OANDA instrument is written on, read from the instrument's OWN row.
//!
//! OANDA refuses a price written with more decimals than the instrument's `displayPrecision`
//! (`PRICE_PRECISION_EXCEEDED`) and a unit count with more decimals than its `tradeUnitsPrecision`, and
//! the two differ by instrument: 5 for `EUR_USD`, 3 for `USD_JPY`, `EUR_JPY` and `GBP_JPY`; units are whole
//! for a currency pair. So the exec client no longer writes one fixed precision: it writes each order on its
//! instrument's grid as the gatewayhub lends it ([`lent_grid`]), the datahub's row of the account's instrument list
//! (`GET /v3/accounts/{id}/instruments`, the list `crate::catalog::parse_instruments` parses for the gatewayhub's
//! facts). The exec client reads no list of its own, and keeps no grid law: an order's price, trigger and size are
//! put on the lent grid by the gate's own law (`GridBookLent::put_on_grid`, a replace's `modified_on`), and
//! [`InstrumentGrid`] only WRITES them in OANDA's decimals.
//!
//! **Docs-shaped, not captured.** The shapes are those of OANDA's documentation, no practice-account
//! payload has been recorded: the endpoint is
//! <https://developer.oanda.com/rest-live-v20/account-ep/> and the `Instrument` fields
//! (`displayPrecision`: "the number of decimal places that should be used to display prices for this
//! instrument"; `tradeUnitsPrecision`: "the amount of decimal places that may be provided when specifying
//! the number of units traded") are at <https://developer.oanda.com/rest-live-v20/primitives-df/>.
//! Whether the venue accepts every price that has FEWER decimals than `displayPrecision` is the same
//! reading of the docs and is unproven on the wire.
//!
//! # Fail closed
//!
//! A row whose precision is missing, not an integer, negative or beyond `MAX_DECIMALS` has NO grid: its
//! [`InstrumentGrid`] is an `Err` with a sentence, and an order on it is refused ([`lent_grid`]). Nothing
//! here ever falls back to five decimals. The ONE five-decimal constant, `InstrumentGrid::MAJORS`, is the
//! grid of the offline fixtures' `EUR_USD` (`build_order_body`, `build_replace_body`); `run_on` never reads it.
//!
//! # One rule for the door and the exec client
//!
//! [`grid_refusal`] is the gatewayhub's admission fence and [`InstrumentGrid::from_properties`] is the exec
//! client's grid; both read the SAME [`SymbolProperties`] a catalog row carries (`tick_size` =
//! `10^-displayPrecision`, `step_size` = `10^-tradeUnitsPrecision`), so the grid the engine judges an order
//! on is the grid the wire writes it on.
//!
//! # What stays refused
//!
//! Only a `CURRENCY` row is admitted on its own price grid, and only on whole units. A metal's or a CFD's
//! amount unit is unmeasured (the Dukascopy lesson), so every other class keeps the grid the adapter was
//! proven on (five decimals, whole units): what the door refused before it still refuses, and what it
//! admitted it still admits. [`InstrumentGrid::units`] already writes fractional units for an instrument
//! whose `tradeUnitsPrecision` is above zero, so lifting that refusal later is a fence edit, not an
//! adapter one.
//!
//! **Measured 2026-10-26 (practice account 14):** its instrument list holds 68 rows, all `CURRENCY`, and every
//! one passes the rule above (`tests/offline/practice_instrument_list.rs`); it lists no metal, index,
//! commodity or bond, and OANDA refuses an order on one (`INSTRUMENT_NOT_TRADEABLE`), so the rows this
//! refusal exists for cannot be measured on it. `tests/oanda_smokes/oanda_unit_semantics_smoke.rs` is the measurement for
//! an account that lists them; the fence is lifted by that run, not before.

use vike_bridge_core::format::format_to_step;
use vike_math::powers::power_of_ten;
use vike_model::SymbolProperties;
use vike_utility::errors::CarriedRefusal;

use crate::refusals::{RefusalOandaGrid, RefusalOandaOrder, RefusalOandaProperties};

/// The most decimals a price or unit grid is believed to have. Real rows sit in `0..=5`; the bound only
/// keeps a garbage integer from becoming a grid. A grid's tick `10^-k` and scale `10^k` are
/// `vike_math::powers::power_of_ten`'s, the f64 NEAREST to the decimal (the literal's bits, what
/// `crate::catalog`'s `pow10` reads too), so `==` against a catalog tick is exact.
pub(crate) const MAX_DECIMALS: u32 = 8;

/// The venue word a `CURRENCY` row carries (`crate::catalog`'s `parse_instruments` keeps OANDA's `type`).
const VENUE_WORD_CURRENCY: &str = "CURRENCY";

/// The price grid of the five-decimal instruments the adapter was proven on.
pub(crate) const LEGACY_TICK: f64 = 0.00001;

/// How many decimals `x` (a catalog tick or step) is, when it is `10^-k` for a `k` this adapter can write.
/// An EXACT match, never a count of the step's digits: any other value (`0.25`, `20`, `1e-9`) has none.
fn decimals_of(x: f64) -> Option<u32> {
    (0..=MAX_DECIMALS).find(|&k| power_of_ten(-(k as i32)) == Some(x))
}

/// The `format_to_step` step text of `decimals` decimals: `"1"`, `"0.1"`, `"0.001"` ...
fn step_text(decimals: u32) -> String {
    if decimals == 0 {
        "1".to_string()
    } else {
        format!("0.{}1", "0".repeat(decimals as usize - 1))
    }
}

/// The price decimals and the unit decimals of ONE instrument. Built only from a row that states both
/// ([`Self::from_properties`]); there is no `Default`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InstrumentGrid {
    price_decimals: u32,
    unit_decimals: u32,
}

impl InstrumentGrid {
    /// The grid of the five-decimal, whole-unit majors (`EUR_USD`, `GBP_USD`, `AUD_USD`, `NZD_USD`): what
    /// the offline body builders (`build_order_body`, `build_replace_body`) and their fixtures write. The
    /// live exec loop reads the instrument's own row instead and refuses an instrument without one.
    pub(crate) const MAJORS: Self = Self { price_decimals: 5, unit_decimals: 0 };

    /// The grid a catalog row's properties state: `tick_size` must be exactly `10^-k` and `step_size`
    /// exactly `10^-u` with `k` and `u` in `0..=MAX_DECIMALS`. A missing field (`0.0`), a negative
    /// precision (a tick above 1), an out-of-range one or a non-power-of-ten is `Err` with the refusal.
    pub fn from_properties(p: &SymbolProperties) -> Result<Self, RefusalOandaGrid> {
        let price_decimals =
            decimals_of(p.tick_size).ok_or(RefusalOandaGrid::PriceOff { tick: p.tick_size })?;
        let unit_decimals =
            decimals_of(p.step_size).ok_or(RefusalOandaGrid::UnitOff { step: p.step_size })?;
        Ok(Self { price_decimals, unit_decimals })
    }

    /// Decimals of a price (OANDA's `displayPrecision`).
    #[must_use]
    pub const fn price_decimals(&self) -> u32 {
        self.price_decimals
    }

    /// Decimals of a unit count (OANDA's `tradeUnitsPrecision`).
    #[must_use]
    pub const fn unit_decimals(&self) -> u32 {
        self.unit_decimals
    }

    /// `price` as the wire text, with EXACTLY [`Self::price_decimals`] decimals: the text of
    /// `vike_bridge_core::format::format_to_step`, the pinned Decimal wire site. It only writes, rounding nothing: the
    /// price is already on the lent grid (`GridBookLent::put_on_grid` / `modified_on`, the gate's own law), and a
    /// grid point is written as itself.
    #[must_use]
    pub fn price(&self, price: f64) -> String {
        format_to_step(price, &step_text(self.price_decimals))
    }

    /// The signed unit count as the wire text with EXACTLY [`Self::unit_decimals`] decimals, negative for a SELL
    /// (`side < 0`), written as [`Self::price`] writes a price: the size is already on the lent lot. `None` when it is
    /// nothing (or not a number). A whole-unit grid is written as an integer, byte-for-byte the way `exec` always
    /// wrote units.
    #[must_use]
    pub fn units(&self, side: i32, qty: f64) -> Option<String> {
        if !qty.is_finite() {
            return None;
        }
        let text = format_to_step(qty.abs(), &step_text(self.unit_decimals));
        if text.bytes().all(|b| b == b'0' || b == b'.') {
            return None;
        }
        Some(if side < 0 { format!("-{text}") } else { text })
    }
}

/// Why the gatewayhub cannot admit an OANDA instrument on this grid, or `None`. `venue_word` is the
/// row's OANDA `type` (`CURRENCY`, `CFD`, `METAL`; `None` when the row states none).
///
/// * a `CURRENCY` row is admitted on its OWN price grid (any `displayPrecision` from 0 to
///   `MAX_DECIMALS`, 8: 5 for `EUR_USD`, 3 for a JPY pair) and on whole units;
/// * every other row keeps the grid the adapter was proven on, five decimals and whole units (the
///   module doc says why).
///
/// A row with no tick at all never gets here: `SymbolFacts::facts_via` refuses it first, in its own
/// words.
#[must_use]
pub fn grid_refusal(
    symbol: &str,
    venue_word: Option<&str>,
    p: &SymbolProperties,
) -> Option<CarriedRefusal> {
    let (symbol, tick) = (symbol.to_string(), p.tick_size);
    let refusal = if venue_word == Some(VENUE_WORD_CURRENCY) && decimals_of(tick).is_none() {
        RefusalOandaProperties::GridNotDecimal { symbol, tick }
    } else if venue_word != Some(VENUE_WORD_CURRENCY) && (tick - LEGACY_TICK).abs() > 1e-12 {
        RefusalOandaProperties::GridNotLegacy { symbol, tick }
    } else if (p.step_size - 1.0).abs() > 1e-9 {
        RefusalOandaProperties::NotWholeUnits { symbol, step: p.step_size }
    } else {
        return None;
    };
    Some(refusal.carried())
}

/// The decimals an order is written in as `instrument` (OANDA's name): those of `grid`, the LENT grid it was put on
/// (`GridBookLent::put_on_grid` / `GridBookLent::grid_of`, the datahub's row the gatewayhub's door admitted it on),
/// read ONCE per order, so a cell stored meanwhile cannot put it on one grid and write it on another. A lent grid
/// OANDA's decimals cannot write is refused; nothing is read from the venue here.
pub(crate) fn lent_grid(
    grid: &SymbolProperties,
    instrument: &str,
) -> Result<InstrumentGrid, RefusalOandaOrder> {
    InstrumentGrid::from_properties(grid)
        .map_err(|why| RefusalOandaOrder::GridRow { instrument: instrument.to_string(), why })
}

#[path = "instrument_tests.rs"]
#[cfg(test)]
mod instrument_tests;
