//! An order's distances on the venue's grid: the step is the lent grid's tick, SAP's 0.05 at 212 EUR (its real
//! market rule, `crate::instrument::any_symbol`'s tests). Its prices are the core gate's (`vike_risk`'s
//! `RefusalExecutionRisk::BrokenTerms`), not judged here.

use super::*;

/// SAP's band at 212 EUR (market rule 1874, 200..500).
const SAP_STEP: Option<f64> = Some(0.05);

/// **A pegged order's offset goes out on the grid** of the lent tick (SAP's 0.05 at 212), rounded toward the PASSIVE
/// side: an aggressive offset down to a whole step, a passive one further down, one on the grid as it is. A non-zero
/// offset that rounds to nothing is refused by name, at the exec's distance check too; no step keeps its offset.
#[test]
fn a_peg_offset_is_put_on_the_grid_toward_passive_and_refused_when_it_rounds_to_nothing() {
    use vike_model::{OrderPeg, OrderPegAnchor, OrderType};
    let pegged = |symbol: &str, offset| OrderRequest {
        symbol: symbol.into(),
        side: 1,
        qty: 1.0,
        order_type: OrderType::Pegged,
        peg: Some(OrderPeg { anchor: OrderPegAnchor::Mid, offset }),
        ..Default::default()
    };
    let on = |offset| peg_offset_on_grid(&pegged("PEG.SMART.EUR", offset), SAP_STEP);
    assert_eq!(on(0.12), Ok(Some(0.1)), "aggressive: down to a whole step");
    assert_eq!(on(0.15), Ok(Some(0.15)), "on the grid: as it is");
    assert_eq!(on(-0.12), Ok(Some(-0.15)), "passive: further down");
    assert_eq!(on(-0.1), Ok(Some(-0.1)));
    assert_eq!(on(-0.03), Ok(Some(-0.05)), "a passive offset never rounds to nothing");
    assert_eq!(on(0.0), Ok(None), "an offset of 0 is on every grid");
    let why = on(0.03).expect_err("0.03 rounds to nothing on the 0.05 step").to_string();
    for needle in ["0.03", "0.05", "PEG.SMART.EUR", "nothing was sent"] {
        assert!(why.contains(needle), "`{needle}` missing from: {why}");
    }
    assert_eq!(
        distance_refusal(&pegged("PEG.SMART.EUR", 0.03), SAP_STEP).map(|w| w.to_string()),
        Some(why),
        "the exec's distance check says it"
    );
    assert_eq!(peg_offset_on_grid(&pegged("PEG.SMART.EUR", 0.03), None), Ok(None), "no step");
    assert_eq!(distance_refusal(&pegged("PEG.SMART.EUR", 0.03), None), None, "no step");
    let mut req = pegged("PEG.SMART.EUR", -0.12);
    put_distances_on_grid(&mut req, SAP_STEP);
    assert_eq!(req.peg.map(|p| p.offset), Some(-0.15), "the order goes out on the grid");
    let mut refused = pegged("PEG.SMART.EUR", 0.03);
    put_distances_on_grid(&mut refused, SAP_STEP);
    assert_eq!(
        refused.peg.map(|p| p.offset),
        Some(0.03),
        "a refused offset is left for the refusal"
    );
}

/// **A discretionary amount, a trailing order's trail and limit offset, and an adjustment's trail AMOUNT go out on the grid
/// ROUNDED DOWN** (never further than asked: SAP's 0.05 at 212), each refused by name when a non-zero one rounds to
/// nothing; a trail on a kind that does not trail (the backtest-only field) and a percent are left alone; no step keeps
/// them. An adjustment's level and its target's stop and limit are PRICES: the core gate's, untouched here.
#[test]
fn the_distances_round_down_onto_the_grid() {
    use vike_model::{OrderAttributes, OrderStopAdjust, OrderStopAdjustTo, OrderType};
    let base = OrderRequest {
        symbol: "DIST.SMART.EUR".into(),
        side: -1,
        qty: 1.0,
        order_type: OrderType::Limit,
        price: Some(213.35),
        ..Default::default()
    };
    let discretion = |d| OrderRequest {
        attributes: Some(OrderAttributes { discretionary_amount: Some(d), ..Default::default() }),
        ..base.clone()
    };
    let trailing = |t| OrderRequest {
        order_type: OrderType::Trailing,
        price: None,
        trail: Some(t),
        ..base.clone()
    };
    let adjustable = |at, to| OrderRequest {
        order_type: OrderType::Stop,
        price: None,
        trigger_price: Some(200.0),
        adjust: Some(OrderStopAdjust { at, to }),
        ..base.clone()
    };
    let to_trail =
        |t| OrderStopAdjustTo::Trailing { stop: 210.0, trail: Some(t), trail_percent: None };

    let mut r = discretion(0.12);
    put_distances_on_grid(&mut r, SAP_STEP);
    assert_eq!(r.attributes.and_then(|a| a.discretionary_amount), Some(0.1), "down to a step");
    let mut r = trailing(2.53);
    put_distances_on_grid(&mut r, SAP_STEP);
    assert_eq!(r.trail, Some(2.5));
    let mut r = adjustable(220.0, to_trail(1.07));
    put_distances_on_grid(&mut r, SAP_STEP);
    assert_eq!(r.adjust.map(|a| a.to), Some(to_trail(1.05)));
    let mut r = trailing(2.5);
    put_distances_on_grid(&mut r, SAP_STEP);
    assert_eq!(r.trail, Some(2.5), "on the grid: as it is");
    // A `TRAIL LIMIT`'s (and a `TRAIL LIT`'s) limit offset rounds down the same way; one of 0 stays 0.
    let offset =
        |kind, o| OrderRequest { order_type: kind, limit_offset: Some(o), ..trailing(2.5) };
    for kind in [OrderType::TrailingLimit, OrderType::TrailingTakeProfit] {
        let mut r = offset(kind.clone(), 0.27);
        put_distances_on_grid(&mut r, SAP_STEP);
        assert_eq!(r.limit_offset, Some(0.25), "{kind:?}");
        let mut zero = offset(kind.clone(), 0.0);
        assert_eq!(distance_refusal(&zero, SAP_STEP), None, "{kind:?}: 0 is on every grid");
        put_distances_on_grid(&mut zero, SAP_STEP);
        assert_eq!(zero.limit_offset, Some(0.0));
    }

    for (req, what) in [
        (discretion(0.03), "discretionary amount 0.03"),
        (trailing(0.04), "trail 0.04"),
        (offset(OrderType::TrailingLimit, 0.02), "limit offset 0.02"),
        (adjustable(220.0, to_trail(0.02)), "adjustment's trail 0.02"),
    ] {
        let why = distance_refusal(&req, SAP_STEP).expect(what).to_string();
        assert!(
            why.contains(what) && why.contains("0.05") && why.contains("nothing was sent"),
            "{why}"
        );
        let mut kept = req.clone();
        put_distances_on_grid(&mut kept, SAP_STEP);
        assert_eq!(kept, req, "a refused distance is left for the refusal");
    }

    let mut backtest = OrderRequest { trail: Some(2.53), ..base.clone() };
    put_distances_on_grid(&mut backtest, SAP_STEP);
    assert_eq!(backtest.trail, Some(2.53), "a limit's trail is the backtest field, never judged");
    let pct = OrderStopAdjustTo::Trailing { stop: 210.0, trail: None, trail_percent: Some(1.07) };
    let mut r = adjustable(220.0, pct);
    put_distances_on_grid(&mut r, SAP_STEP);
    assert_eq!(r.adjust.map(|a| a.to), Some(pct), "a percent is no price");
    let mut never = discretion(0.03);
    assert_eq!(distance_refusal(&never, None), None, "no step");
    put_distances_on_grid(&mut never, None);
    assert_eq!(never.attributes.and_then(|a| a.discretionary_amount), Some(0.03));

    // An adjustment's prices are not this module's: off SAP's grid, they pass here (the core gate refuses them).
    let off = OrderStopAdjustTo::StopLimit { stop: 210.02, limit: 209.97 };
    assert_eq!(distance_refusal(&adjustable(220.03, off), SAP_STEP), None);
}

/// A distance goes on the grid by the ONE model rule (`vike_model::snap_limit`, the owner's D11 and G2): one a few
/// ULP under a grid point names it. `0.3 - 0.2` is `0.09999999999999998`, and the old floor sent a trail, a
/// discretionary amount and a peg offset of it a whole step short (0.05 on SAP's 0.05), a passive offset too.
#[test]
fn a_distance_a_few_ulp_under_a_grid_point_is_that_point() {
    use vike_model::{OrderAttributes, OrderPeg, OrderPegAnchor, OrderType};
    let tenth = 0.3 - 0.2;
    assert!(tenth < 0.1, "the premise: {tenth:?}");
    let base =
        OrderRequest { symbol: "ULP.SMART.EUR".into(), side: 1, qty: 1.0, ..Default::default() };
    let mut trailing =
        OrderRequest { order_type: OrderType::Trailing, trail: Some(tenth), ..base.clone() };
    put_distances_on_grid(&mut trailing, SAP_STEP);
    assert_eq!(trailing.trail, Some(0.1));
    let mut discretion = OrderRequest {
        order_type: OrderType::Limit,
        price: Some(212.0),
        attributes: Some(OrderAttributes {
            discretionary_amount: Some(tenth),
            ..Default::default()
        }),
        ..base.clone()
    };
    put_distances_on_grid(&mut discretion, SAP_STEP);
    assert_eq!(discretion.attributes.and_then(|a| a.discretionary_amount), Some(0.1));
    let pegged = |offset| OrderRequest {
        order_type: OrderType::Pegged,
        peg: Some(OrderPeg { anchor: OrderPegAnchor::Mid, offset }),
        ..base.clone()
    };
    assert_eq!(peg_offset_on_grid(&pegged(tenth), SAP_STEP), Ok(Some(0.1)), "aggressive");
    assert_eq!(peg_offset_on_grid(&pegged(-tenth), SAP_STEP), Ok(Some(-0.1)), "passive");
}
