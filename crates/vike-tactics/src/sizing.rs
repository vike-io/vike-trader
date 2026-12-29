//! [`TacticsSizing`], what a rule works a size out from (decision 0269, W5): the account's equity, what one
//! unit of the symbol is worth, the header's commission, and the slippage and quantity step the run
//! states. It is read once ([`crate::Tactics::sizing`]) and is a value, so a size worked out from it
//! borrows nothing and can sit inside an order verb's builder.
//!
//! The one calculation is [`TacticsSizing::order_units_for`]: the units a `vike_model::TradeSize` is at a
//! price, by the order layer's money law (`vike_model::TradeSize::units`: one unit's worth
//! `vike_model::ContractValue::unit_value`, a share of the equity `vike_model::share_quantity`, a floor to the
//! quantity step `vike_model::floor_to_step`). An entry stating a size works it out by the same law, at its own
//! price, its protective stop and its ATR included (`crate::Tactics`' module doc).
//!
//! Beside it, how strategy files floor stated quantities on the step, as their originals floor
//! ([`floor_printed`], [`floor_share`]; copied from the strategy gallery, plan 2b, C3). `TacticsSizing` is named
//! at the crate root.

use vike_math::powers::power_of_ten;
use vike_model::{
    Commission, ContractValue, TradeSize, TradeSizeAt, TradeSizeShort, floor_to_step,
    floor_to_step_ulps,
};

use vike_model::OrderSide;

/// The inputs of a size, as they stood when read. Reads change only on fills, so one taken at the
/// start of a hook holds for the whole hook.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TacticsSizing {
    pub(crate) equity: f64,
    pub(crate) value: ContractValue,
    pub(crate) commission: Commission,
    pub(crate) slippage: f64,
    pub(crate) qty_step: Option<f64>,
    /// The lot size of the broker's grid for the symbol, the step the pre-trade gate judges on; none when it
    /// states none.
    pub(crate) lot: Option<f64>,
}

impl TacticsSizing {
    /// The account's equity (`vike_model::OrderBroker::equity`).
    pub fn equity(&self) -> f64 {
        self.equity
    }

    /// The quantity step a size is floored to: the run's ([`crate::RuleRun::qty_step`]), else the lot size
    /// of the broker's grid for the symbol; none when neither states a positive one.
    pub fn qty_step(&self) -> Option<f64> {
        self.qty_step.filter(|step| *step > 0.0)
    }

    /// `price` moved against the trader by the slippage the run expects on a market or stop fill
    /// ([`crate::RuleRun::slippage`]; none unless it states one), the price such a fill is sized at. The
    /// broker charges what it charges: this is a read for a size, never a fill.
    pub fn slipped(&self, side: OrderSide, price: f64) -> f64 {
        price + f64::from(side) * self.slippage
    }

    /// The units `size` is at `price` (`vike_model::TradeSize::units`, the one money law): `order_units` as
    /// stated; `percent_of_equity` with the header's commission in it and `order_value` with none, each floored
    /// to the quantity step, `Ok(0.0)` when that leaves less than one lot. Never `NaN`.
    ///
    /// `Err` hands `size` back: a `percent_risk` or `percent_risk_atr` size, which needs the protective stop or the
    /// ATR an ENTRY has and this call has not, so it is no number here (using it as one is a type error).
    /// `.size(..)` takes the answer as it is (`vike_model::TradeSize`'s `From<Result<f64, TradeSize>>`): the units,
    /// or the size handed back, which the entry works out at its own price from its exit's stop or its symbol's
    /// ATR, and refuses by name without them ([`crate::TacticsEntry::size`]).
    pub fn order_units_for(&self, size: TradeSize, price: f64) -> Result<f64, TradeSize> {
        match size.units(&self.at(price, 1)) {
            Ok(units) => Ok(units),
            Err(TradeSizeShort::BelowLot) => Ok(0.0),
            Err(_) => Err(size),
        }
    }

    /// What `size` is worked out from at `price` for a `side` entry, with no stop and no ATR yet.
    pub(crate) fn at(&self, price: f64, side: i32) -> TradeSizeAt {
        TradeSizeAt {
            price,
            side,
            equity: self.equity,
            value: self.value,
            commission: self.commission,
            step: self.qty_step(),
            stop: None,
            atr: f64::NAN,
        }
    }

    /// `qty` floored to the quantity step, as it is with none. On the gate's lot the count takes the one guard
    /// (`vike_model::floor_to_step`, decision 0346: a count within it under a whole step is that step); on a run's
    /// own step that is not the gate's lot, f64's own noise alone (`vike_model::floor_to_step_ulps`), since no cap
    /// judges on that step.
    pub fn floor(&self, qty: f64) -> f64 {
        self.qty_step().map_or(qty, |step| {
            if self.lot == Some(step) {
                floor_to_step(qty, step)
            } else {
                floor_to_step_ulps(qty, step)
            }
        })
    }
}

/// A decimal step's count of decimals and its lots per unit (0.00001 is 5 and 100,000; 1 is 0 and 1),
/// `None` for a step that is not one over a power of ten, or one finer than `1e-22`, past which no
/// power of ten is exact (`power_of_ten`).
fn decimals(step: f64) -> Option<(usize, f64)> {
    if !(step.is_finite() && step > 0.0) {
        return None;
    }
    let lots = (1.0 / step).round();
    let d = libm::log10(lots).round();
    (d >= 0.0 && power_of_ten(d as i32) == Some(lots)).then_some((d as usize, lots))
}

/// A size the rule states, floored to the step as its shortest printed decimal reads, as the
/// originals floor an explicit quantity, where the double may lie a hair under it: 0.155 * 3 prints
/// 0.46499999999999997 and enters as 0.46499 on a step of 0.00001. 0 for a size that is not a positive
/// number. With no decimal step it is left as it is.
pub fn floor_printed(qty: f64, step: Option<f64>) -> f64 {
    if !qty.is_finite() || qty <= 0.0 {
        return 0.0;
    }
    let Some((decimals, lots_per_unit)) = step.and_then(decimals) else {
        return qty;
    };
    let text = format!("{qty}");
    let (whole, frac) = text.split_once('.').unwrap_or((&text, ""));
    let frac: String = frac.chars().chain(std::iter::repeat('0')).take(decimals).collect();
    let lots: f64 = format!("{whole}{frac}").parse().expect("a printed number is digits");
    lots / lots_per_unit
}

/// A share of `of` that a rule closes or exits (a percentage of a position or of an entry): its magnitude
/// floored to the step as a position's lots are (`vike_model::floor_to_step`: a product within the
/// guard of a whole step is that step), and never under one step while `of` holds one. With no decimal step
/// it is left as it is.
pub fn floor_share(qty: f64, of: f64, step: Option<f64>) -> f64 {
    let Some((step, (_, lots_per_unit))) = step.and_then(|s| decimals(s).map(|d| (s, d))) else {
        return qty;
    };
    let size = floor_to_step(qty.abs(), step);
    if size == 0.0 && qty != 0.0 && floor_to_step(of.abs(), step) != 0.0 {
        1.0 / lots_per_unit
    } else {
        size
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A decimal step as a run states it: one over its lots per unit.
    fn step(decimals: i32) -> Option<f64> {
        Some(1.0 / 10f64.powi(decimals))
    }

    #[test]
    fn a_stated_size_and_a_share_floor_as_their_originals_do() {
        let btc = step(5);
        assert_eq!(btc.and_then(decimals), Some((5, 100_000.0)));
        assert_eq!(
            floor_printed(0.155 + 0.155 + 0.155, btc),
            0.46499,
            "the double under its decimal loses a step"
        );
        assert_eq!(floor_printed(0.16 + 0.16 + 0.16, btc), 0.48);
        assert_eq!(
            (floor_printed(2.0, btc), floor_printed(0.000019, btc), floor_printed(0.0, btc)),
            (2.0, 0.00001, 0.0)
        );
        assert_eq!(floor_share(0.46499 * 0.3, 0.46499, btc), 0.13949);
        assert_eq!(
            floor_share(0.48 * 0.3, 0.48, btc),
            0.144,
            "a few ulps under a step is that step"
        );
        assert_eq!(floor_share(0.00002 * 0.3, 0.00002, btc), 0.00001, "never under one step");
        // A symbol with another step: DOGEUSDT trades whole coins, ETHUSDT in 0.0001.
        let doge = step(0);
        assert_eq!((floor_printed(2.7, doge), floor_printed(0.9, doge)), (2.0, 0.0));
        assert_eq!(
            (floor_share(0.3 * 2.0, 2.0, doge), floor_share(0.3 * 1.0, 1.0, doge)),
            (1.0, 1.0)
        );
        assert_eq!(floor_printed(0.123_49, step(4)), 0.1234);
        assert_eq!(
            (floor_printed(0.123_49, None), floor_share(0.3, 1.0, None)),
            (0.123_49, 0.3),
            "no step"
        );
    }

    /// One dust guard (decision 0346): a size a few ulps under a whole step is that step.
    #[test]
    fn a_size_a_few_ulps_under_a_step_floors_to_that_step() {
        let on = |lot: f64| TacticsSizing {
            equity: 0.0,
            value: ContractValue::linear(1.0),
            commission: Commission::None,
            slippage: 0.0,
            qty_step: Some(1.0),
            lot: Some(lot),
        };
        // a run step of 1 on a gate lot of 0.001: f64's own noise alone
        let run = on(0.001);
        assert_eq!(run.floor(0.3 / 0.1), 3.0, "2.9999999999999996 counts 3");
        assert_eq!(run.floor(2.999_999_999_95), 2.0, "past the ulps on a step no cap judges on");
        assert_eq!(run.floor(2.999_999_99), 2.0, "a real shortfall stays under");
        // the step IS the gate's lot: the one guard, a billionth of a step
        let gate = on(1.0);
        assert_eq!(gate.floor(0.3 / 0.1), 3.0);
        assert_eq!(gate.floor(2.999_999_999_95), 3.0, "within the guard the gate's caps cover");
        assert_eq!(gate.floor(2.999_999_99), 2.0, "a real shortfall stays under");
    }

    /// Every decimal step from `1` to `1e-12` reads as its decimals and its exact lots per unit (the
    /// power of ten is `vike_math::powers::power_of_ten`, the bits `libm::pow` gave here before).
    #[test]
    fn a_decimal_step_reads_as_its_decimals_and_lots() {
        for d in 0..=12 {
            assert_eq!(step(d).and_then(decimals), Some((d as usize, 10f64.powi(d))), "1e-{d}");
        }
    }
}
