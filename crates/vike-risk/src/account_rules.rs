//! **The account rules of `[risk]`** (`vike_model::AccountRules`, the trade-size spec's R1–R6): the OPEN-RISK ceiling
//! (`open_risk_percent_max`) and the DRAWDOWN size cut (`drawdown_size_cut`, `drawdown_size_percent_min`). Figures in,
//! a fraction out: the live core's drain gathers the rows, asks these rules for the share of a strategy's OPENING
//! order that may go, and cuts or refuses the order BEFORE it journals it (`vike_core`'s `account_rules_cut`), so a
//! replay re-applies the order as it was cut and the pre-trade gate is unchanged. Cold, behind the codegen fence
//! (`crates/vike-risk/CLAUDE.md`): only an account whose run profile states a rule asks.
//!
//! - **Open risk** ([`open_risk`]): what each piece of the account (a position, a resting opening order, the new
//!   order's opening part) loses if the price goes from where it stands to its protective stop, by the contract's own
//!   money law (`vike_model::ContractValue::stop_risk`); a piece with no stop loses its whole value
//!   (`ContractValue::gross_notional`, the owner's «agree» of 2026-12-18), and a stop already past the price loses
//!   nothing. Of the pieces of one linked set (an OCO pair of entries) only the largest counts: one fills.
//! - **The cut** ([`open_risk_cut`]): the share of the new order's opening pieces the ceiling leaves room for, all of
//!   it when it fits, refused when no room is left ([`RefusalExecutionRisk::OpenRiskFull`]) or a figure is not a number
//!   ([`RefusalExecutionRisk::OpenRiskUnpriced`]: fail closed).
//! - **The drawdown cut** ([`drawdown_size_factor`]): `max(floor, 1 − cut · drawdown)`, the old sizer's
//!   `drawdown_throttle` on the scale 100, over the STRATEGY's own drawdown ([`mount_drawdown`], the owner's «yes в»
//!   of 2026-12-18).

use vike_model::ContractValue;

use crate::RefusalExecutionRisk;

/// One piece of an account's open risk: a position (or the part of one a stop covers), a resting opening order, or the
/// opening part of a new order.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OpenRiskRow {
    /// The direction it is exposed in: `+1` gains when the price rises (a long, a buy), `−1` when it falls.
    pub side: i32,
    /// Its quantity, above zero.
    pub quantity: f64,
    /// The price its loss is measured from: a position's mark, an order's own price (else the mark).
    pub price: f64,
    /// Its contract's money law.
    pub value: ContractValue,
    /// The level of the protective stop that closes it, `None` for none: then it counts at its whole value.
    pub stop: Option<f64>,
    /// The linked set it is an alternative in (an OCO pair of entries), numbered by the caller from 1; `0` for none.
    /// Of one set only the largest piece counts.
    pub set: usize,
}

/// **What `rows` can lose to their stops**, in the money of the contracts' quote: each row its
/// `ContractValue::stop_risk` from its price to its stop when the stop is on its losing side, nothing when the stop is
/// at or past its price (profit locked), its whole value with no stop; of a linked set only the largest. NaN or an
/// infinity when a figure is not a number, which [`open_risk_cut`] refuses.
#[inline(never)]
pub fn open_risk(rows: &[OpenRiskRow]) -> f64 {
    // `compensated_sum`'s fold fed directly, the lone rows in order and then each set's largest: the same adds in the
    // same order, so the same bits (rustc 1.101 stopped inlining `compensated_sum` over the chained iterators here)
    let mut sum = vike_math::summation::CompensatedSum::default();
    let mut sets: Vec<(usize, f64)> = Vec::new();
    for row in rows {
        let risk = row_risk(row);
        if row.set == 0 {
            sum.add(risk);
            continue;
        }
        match sets.iter_mut().find(|(set, _)| *set == row.set) {
            // a NaN must win the max, never vanish in it (`f64::max` drops it)
            Some((_, largest)) => {
                *largest =
                    if largest.is_nan() || risk.is_nan() { f64::NAN } else { largest.max(risk) };
            }
            None => sets.push((row.set, risk)),
        }
    }
    for (_, risk) in sets {
        sum.add(risk);
    }
    sum.total()
}

/// One row's risk ([`open_risk`]'s rule).
#[inline(never)]
fn row_risk(row: &OpenRiskRow) -> f64 {
    match row.stop {
        None => row.value.gross_notional(row.quantity, row.price),
        // the stop on the losing side of the price: what is lost getting there; at or past it, nothing
        Some(stop) if f64::from(row.side) * (row.price - stop) > 0.0 => {
            row.value.stop_risk(row.quantity, row.price, stop)
        }
        Some(stop) if stop.is_finite() => 0.0,
        Some(stop) => stop,
    }
}

/// **The share of a new order's opening part the open-risk ceiling admits**: `percent_max` percent of `equity` (the
/// account's sizing equity) is the ceiling, `held` what the account's positions and resting opening orders already
/// risk ([`open_risk`]), `order` what the new order's opening pieces would risk whole. `Ok(1.0)` when it fits, the
/// fraction `room / order` of it when only that fits, refused when no room is left ([`RefusalExecutionRisk::OpenRiskFull`])
/// or a figure is not a number or the equity not above zero ([`RefusalExecutionRisk::OpenRiskUnpriced`]). An order
/// that risks nothing (its stop at its price) is admitted whole. An order past the room by no more than the float dust
/// of `cap − held` fits ([`vike_model::cap_on_step`], decision 0346; no lot here: the share is floored on the lot by
/// its caller, whose guard is the lot's).
#[inline(never)]
pub fn open_risk_cut(
    percent_max: f64,
    equity: f64,
    held: f64,
    order: f64,
) -> Result<f64, RefusalExecutionRisk> {
    let cap = percent_max / 100.0 * equity;
    if !(cap.is_finite() && held.is_finite() && order.is_finite()) || equity <= 0.0 {
        return Err(RefusalExecutionRisk::OpenRiskUnpriced);
    }
    let room = cap - held;
    if room <= 0.0 {
        return Err(RefusalExecutionRisk::OpenRiskFull { open: held, cap });
    }
    // the plain room first: within it is within its dust's cap (the dust is never negative), so the dust is read only
    // for an order past it
    if order <= room || order <= vike_model::cap_on_step(room, cap.max(held), 0.0) {
        return Ok(1.0);
    }
    Ok(room / order)
}

/// **The size factor of the drawdown cut**: `1 − cut · drawdown`, i.e. each 1 % of `drawdown` (a fraction, `0.10` is
/// 10 %) cuts `cut` percent (`2` at 10 %: `0.8`), never below `percent_min` percent (none: no floor) and never above 1.
/// A drawdown that is not a number, or none, cuts nothing.
#[inline(never)]
pub fn drawdown_size_factor(cut: f64, percent_min: Option<f64>, drawdown: f64) -> f64 {
    let drawdown = if drawdown.is_finite() { drawdown.max(0.0) } else { 0.0 };
    let floor = percent_min.map_or(0.0, |p| p / 100.0);
    (1.0 - cut * drawdown).max(floor).min(1.0)
}

/// **A strategy's own drawdown**, a fraction: how far its profit and loss `pnl` stands below its `peak`, over what the
/// account's `equity` would be had it stayed at the peak (`equity + peak − pnl`); `0.0` at or above the peak, or for
/// an account with no equity.
#[inline(never)]
pub fn mount_drawdown(peak: f64, pnl: f64, equity: f64) -> f64 {
    let fall = peak - pnl;
    if fall.is_nan() || fall <= 0.0 {
        return 0.0;
    }
    vike_math::time_series::drawdown_fraction(equity + fall, equity).map_or(0.0, |d| d.max(0.0))
}
