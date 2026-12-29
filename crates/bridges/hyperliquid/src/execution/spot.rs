//! The SPOT half of the exec lane (decision 0218): what a spot pair needs that a perpetual does not. Pure
//! functions over a resolved [`InstrumentRef`], so every rule here is proven with no key and no network.
//!
//! * **A spot order carries no reduce-only flag** ([`reduce_only_on_wire`]). A spot sell cannot open a short (the
//!   venue refuses a sale of tokens the account does not hold), so the flag has nothing to guard, and the engine's
//!   closes (a flatten, a margin-call exit, a core-held stop's fire) are reduce-only MARKETS that must not be
//!   refused for a flag spot does not take.
//! * **A commission paid in the BASE token is netted out of the fill** ([`net_base_commission`]). HL charges a spot commission in the
//!   token it hands over: a BUY of HYPE/USDC pays it in HYPE, so the account receives `sz - fee` HYPE while the
//!   fill row says `sz`. Folded as it stands the engine would hold `sz` HYPE (a later full-size sale is refused for
//!   want of `fee`) and charge `fee` dollars where `fee x px` were paid. So the fill is reported net: the quantity
//!   the account really got or gave, and the commission in the QUOTE token at the fill price. The equity comes out
//!   identical to the venue's at every mark (`net_base_commission_keeps_the_equity_identical_at_every_mark`).
//!
//! Applied at the two places a fill row becomes an engine fill, so the live stream and the reconcile read agree to
//! the digit: [`crate::execution::user_data`]'s `userFills` mapping and [`crate::reconcile`]'s fill read.

use vike_bridge_core::event_map::{
    SpotCommissionArm, SpotCommissionArms, spot_base_commission_net,
};
use vike_model::events::FillEvent;
use vike_model::{AssetClass, FillReport};

use crate::instrument::symbology::InstrumentRef;

/// The `reduce_only` flag the order wire carries: the request's, except for a spot pair, which carries none.
pub(crate) fn reduce_only_on_wire(instrument: &InstrumentRef, requested: bool) -> bool {
    requested && instrument.asset_class != AssetClass::CryptoSpot
}

/// `(net quantity, commission in the quote token, the quote token)` of a spot fill whose commission is paid in the pair's
/// BASE token, or `None` when the fill needs no netting: not a spot pair, no commission, a commission in any other token (the
/// quote, as a sale pays it), or a row that would net to nothing.
///
/// The quantity moves AGAINST the commission: a buy receives `qty - fee`, a sell (were its commission ever taken in the base)
/// gives `qty + fee`. A negative commission (a maker rebate in the base) moves it the other way. The commission keeps the
/// fee's sign.
pub(crate) fn net_base_commission(
    instrument: &InstrumentRef,
    side: i32,
    qty: f64,
    px: f64,
    fee: f64,
    fee_token: &str,
) -> Option<(f64, f64, String)> {
    if instrument.asset_class != AssetClass::CryptoSpot
        || fee == 0.0
        || fee_token != instrument.base
    {
        return None;
    }
    let quote = instrument.quote.as_deref()?;
    let (net, commission) = spot_base_commission_net(side, qty, px, fee, SPOT_COMMISSION_ARMS)?;
    (net.is_finite() && px.is_finite() && px > 0.0).then(|| (net, commission, quote.to_string()))
}

/// The wallet's move on both arms, the one venue whose rule states them: a sale charged in the base gives `qty + fee`,
/// a rebate in the base receives more. Neither is on a measured row: a sale pays in USDC, and no spot fill was placed
/// (decision 0218). The rebate arm is a stated knob until a ruling.
const SPOT_COMMISSION_ARMS: SpotCommissionArms =
    SpotCommissionArms { sell: SpotCommissionArm::Net, rebate: SpotCommissionArm::Net };

/// [`net_base_commission`] applied to a live fill, in place.
pub(crate) fn net_fill_event(fill: &mut FillEvent, instrument: &InstrumentRef) {
    if let Some((qty, commission, asset)) = net_base_commission(
        instrument,
        fill.side,
        fill.last_qty,
        fill.last_price,
        fill.commission,
        vike_model::asset_word(&fill.commission_asset),
    ) {
        fill.last_qty = qty;
        fill.commission = commission;
        fill.commission_asset = vike_model::Asset::from_word(&asset);
    }
}

/// [`net_base_commission`] applied to a reconcile fill report, in place.
pub(crate) fn net_fill_report(report: &mut FillReport, instrument: &InstrumentRef) {
    if let Some((qty, commission, asset)) = net_base_commission(
        instrument,
        report.side,
        report.last_qty,
        report.last_price,
        report.commission,
        vike_model::asset_word(&report.commission_asset),
    ) {
        report.last_qty = qty;
        report.commission = commission;
        report.commission_asset = vike_model::Asset::from_word(&asset);
    }
}

#[path = "spot_tests.rs"]
#[cfg(test)]
pub(crate) mod spot_tests;
