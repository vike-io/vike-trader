//! **An order's DISTANCES go out on the venue's grid** (decision 0220, N08). Its PRICES are the core's to judge.
//!
//! A stock's market rule is a TABLE of price bands, and the datahub's row carries it (the facts write it,
//! `crate::instrument::any_symbol`, "The grid": SMART's rule as the row's banded tick scheme): the core's pre-trade gate
//! holds an order's limit, trigger and adjustment prices to the band each falls in and refuses one off it
//! (`crates/vike-risk/src/lib.rs`'s `RefusalExecutionRisk`, `BrokenTerms`), so a price IB would refuse with
//! `[110] The price does not conform to the minimum price variation` never reaches this crate. One law, no copy here.
//!
//! A DISTANCE is the one number this module ROUNDS rather than refuses: no price the operator read off a screen but a
//! difference of prices, put on the grid toward the passive side and refused only when a non-zero one rounds to
//! nothing ([`put_distances_on_grid`]). Its step is the order's LENT grid's tick (`vike_bridge_core::grid_cell`'s
//! `GridBookLent`): the band of the price the venue's facts were read at, the coarsest of the contract's rules there
//! (a multiple of it is on every rule's grid). A pegged order's offset rounds toward the passive side in vike's sign
//! ([`peg_offset_on_grid`]); a discretionary amount, a trailing order's trail and limit offset, and an adjustment's
//! trail AMOUNT (a percent is no price) round DOWN, so the order never reaches, or trails, further than asked (the
//! coordinator's rulings of 2026-11-09). No step (no usable lent tick) leaves every distance as stated.

use vike_bridge_core::format::format_to_step_f;
use vike_model::{OrderRequest, OrderStopAdjustTo, snap_limit};

use crate::refusals::RefusalIbkrOrder;

/// A pegged order's offset ON the venue's grid of `step` (the module doc), or why it cannot be (the owner's ruling: the
/// wire owes the grid multiple): rounded toward the PASSIVE side (vike's sign: a positive, aggressive offset down toward
/// zero, a negative one further down) by [`floor_on_grid`], the model's rule written as the wire writes it.
/// `Ok(None)`: nothing to change (no peg, an offset of 0, or no step). `Err`: a non-zero offset that rounds to nothing,
/// refused in words.
pub(crate) fn peg_offset_on_grid(
    req: &OrderRequest,
    step: Option<f64>,
) -> Result<Option<f64>, RefusalIbkrOrder> {
    let Some(offset) = req.peg.map(|p| p.offset).filter(|o| *o != 0.0 && o.is_finite()) else {
        return Ok(None);
    };
    let Some(step) = step else { return Ok(None) };
    let gridded = floor_on_grid(offset, step);
    if gridded == 0.0 {
        return Err(RefusalIbkrOrder::PegOffsetOffGrid {
            offset,
            symbol: req.symbol.to_string(),
            step,
        });
    }
    Ok(Some(gridded))
}

/// `distance` floored onto the `step` grid (DOWN in vike's sign, a negative one further from zero) by the ONE model rule
/// for a passive price (`vike_model::snap_limit` of a buy, decision 0269 row 27; the owner's D11 and G2): one a few ULP
/// under a grid point names it (`0.3 - 0.2` is 0.1, not 0.05), one within a ten-thousandth of a step above it stays on
/// it. Its magnitude is read back through `format_to_step_f`, the pinned Decimal wire site, so it is the grid multiple.
fn floor_on_grid(distance: f64, step: f64) -> f64 {
    let down = snap_limit(1, distance, Some(step));
    down.signum() * format_to_step_f(down.abs(), step).parse::<f64>().unwrap_or(0.0)
}

/// `(peg offset, discretionary amount, trailing order's trail, its limit offset, adjustment's trail amount)` on the grid.
type Gridded = (Option<f64>, Option<f64>, Option<f64>, Option<f64>, Option<f64>);

/// The distances of `req` on the venue's grid of `step`, each `None` where nothing changes (none stated, or no step).
/// `Err`: the first non-zero one that rounds to nothing, in words.
fn gridded_distances(req: &OrderRequest, step: Option<f64>) -> Result<Gridded, RefusalIbkrOrder> {
    let peg = peg_offset_on_grid(req, step)?;
    let Some(step) = step else { return Ok((peg, None, None, None, None)) };
    // Rounded DOWN: never more than asked (the module doc).
    let down = |what: &str, distance: Option<f64>| -> Result<Option<f64>, RefusalIbkrOrder> {
        let Some(d) = distance.filter(|d| d.is_finite() && *d > 0.0) else { return Ok(None) };
        match floor_on_grid(d, step) {
            gridded if gridded > 0.0 => Ok(Some(gridded)),
            _ => Err(RefusalIbkrOrder::DistanceOffGrid {
                what: what.to_string(),
                distance: d,
                symbol: req.symbol.to_string(),
                step,
            }),
        }
    };
    let discretion =
        down("discretionary amount", req.attributes.and_then(|a| a.discretionary_amount))?;
    let trail = down("trail", req.trail.filter(|_| req.order_type.is_trailing()))?;
    // A `TRAIL LIMIT`'s / `TRAIL LIT`'s limit offset; one of 0 stays 0.
    let limit_offset =
        down("limit offset", req.limit_offset.filter(|_| req.order_type.is_trailing()))?;
    let adjust_trail = match req.adjust.map(|a| a.to) {
        Some(OrderStopAdjustTo::Trailing { trail, .. }) => down("adjustment's trail", trail)?,
        _ => None,
    };
    Ok((peg, discretion, trail, limit_offset, adjust_trail))
}

/// Put `req`'s distances on the venue's grid of `step` (the module doc); unchanged when nothing is to change or one is
/// refused (the refusal is [`distance_refusal`]'s to say, before the order gets here).
pub(crate) fn put_distances_on_grid(req: &mut OrderRequest, step: Option<f64>) {
    let Ok((peg, discretion, trail, limit_offset, adjust_trail)) = gridded_distances(req, step)
    else {
        return;
    };
    if let (Some(offset), Some(p)) = (peg, req.peg.as_mut()) {
        p.offset = offset;
    }
    if let (Some(d), Some(a)) = (discretion, req.attributes.as_mut()) {
        a.discretionary_amount = Some(d);
    }
    if trail.is_some() {
        req.trail = trail;
    }
    if limit_offset.is_some() {
        req.limit_offset = limit_offset;
    }
    if let (Some(t), Some(OrderStopAdjustTo::Trailing { trail, .. })) =
        (adjust_trail, req.adjust.as_mut().map(|a| &mut a.to))
    {
        *trail = Some(t);
    }
}

/// Why a distance of `req` is refused on the venue's grid of `step`: a non-zero one that rounds to nothing
/// ([`put_distances_on_grid`]); `None` when each goes on it (or there is no step).
pub(crate) fn distance_refusal(req: &OrderRequest, step: Option<f64>) -> Option<RefusalIbkrOrder> {
    gridded_distances(req, step).err()
}

#[cfg(test)]
#[path = "tick_grid_tests.rs"]
mod tick_grid_tests;
