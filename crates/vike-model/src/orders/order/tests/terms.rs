//! The order-terms rule, the attributes, adjustment, peg and display rules, a release's price
//! source, and the price an order states.

use super::*;
use crate::test_support::key;

/// The order-terms rule refuses ONLY a trigger kind with no trigger above zero, a stop-limit with no
/// limit above zero, a trigger kind that states a limit of zero or below, a market-to-limit that
/// states a limit at all, and a number that is not finite. A market order that carries a trigger is left alone (`fixtures/r5/risk.json` sizes one),
/// so is a plain limit at zero or below (a combo net can be negative), and so is a word this
/// platform does not know.
#[test]
fn the_order_terms_rule_refuses_only_a_missing_trigger_or_limit_and_a_non_finite_number() {
    let unknown = OrderType::Unrecognized("stop_market".into());
    let rows = [
        (OrderType::Market, None, None, None),
        (OrderType::Market, None, Some(65.6), None),
        (OrderType::Limit, Some(100.0), Some(90.0), None),
        (OrderType::Limit, None, None, None),
        (OrderType::Stop, None, Some(95.0), None),
        (OrderType::Stop, None, None, Some("a stop order needs a trigger price above zero")),
        (OrderType::Stop, None, Some(0.0), Some("needs a trigger price above zero")),
        (OrderType::Stop, None, Some(-1.0), Some("needs a trigger price above zero")),
        (OrderType::TakeProfit, None, Some(105.0), None),
        (OrderType::TakeProfit, Some(104.0), Some(105.0), None),
        (OrderType::TakeProfit, None, None, Some("a take_profit order needs a trigger price")),
        (OrderType::StopLimit, Some(99.0), Some(100.0), None),
        (OrderType::StopLimit, None, Some(100.0), Some("a stop_limit order needs a limit price")),
        (OrderType::StopLimit, Some(0.0), Some(100.0), Some("needs a limit price above zero")),
        (OrderType::StopLimit, Some(99.0), None, Some("needs a trigger price above zero")),
        (OrderType::TakeProfit, Some(0.0), Some(105.0), Some("the limit price 0 of a take_profit")),
        (OrderType::TakeProfit, Some(-1.0), Some(105.0), Some("limit price -1 of a take_profit")),
        (OrderType::Stop, Some(-1.0), Some(95.0), Some("the limit price -1 of a stop order")),
        (OrderType::Limit, Some(0.0), None, None),
        (OrderType::Limit, Some(-5.0), None, None),
        (OrderType::Limit, Some(f64::NAN), None, Some("the price NaN is not a finite number")),
        (OrderType::Market, None, Some(f64::INFINITY), Some("the trigger price inf is not")),
        (unknown, None, None, None),
        // a market-to-limit is an unpriced taker: its limit is its first fill's price
        (OrderType::MarketToLimit, None, None, None),
        (OrderType::MarketToLimit, None, Some(65.6), None),
        (
            OrderType::MarketToLimit,
            Some(100.0),
            None,
            Some("market_to_limit order takes no limit price"),
        ),
        (
            OrderType::MarketToLimit,
            Some(f64::NAN),
            None,
            Some("the price NaN is not a finite number"),
        ),
    ];
    for (order_type, price, trigger, refused) in rows {
        let got = order_terms_refusal(&order_type, price, trigger, None, None, None, None);
        match refused {
            None => assert_eq!(got, None, "{order_type} {price:?} {trigger:?}"),
            Some(words) => {
                let why =
                    got.unwrap_or_else(|| panic!("{order_type} {price:?} {trigger:?}")).to_string();
                assert!(why.contains(words), "{order_type}: {why}");
            }
        }
        // a backtest-only `trail` on any of these kinds is never judged: the same verdict
        assert_eq!(
            order_terms_refusal(&order_type, price, trigger, Some(f64::NAN), None, None, None)
                .is_some(),
            refused.is_some(),
            "{order_type}: a trail is not read off the trailing kinds"
        );
    }
}

/// The gate's non-finite law (`non_finite_refusal`) refuses exactly an order with a stated number that is no finite
/// number, and the order-terms rule's first arm, which asks its test, refuses a price and a trigger price that are no
/// finite number in its words, price first, on every kind.
#[test]
fn the_order_terms_rules_non_finite_arms_say_what_the_gates_law_says() {
    let numbers = [None, Some(1.0), Some(f64::NAN), Some(f64::INFINITY), Some(f64::NEG_INFINITY)];
    for price in numbers {
        for trigger in numbers {
            for qty in numbers {
                let broken = [price, trigger, qty].into_iter().flatten().any(|x| !x.is_finite());
                let law = non_finite_refusal(price, trigger, qty);
                assert_eq!(law.is_some(), broken, "{price:?} {trigger:?} {qty:?}");
            }
        }
    }
    for kind in [OrderType::Limit, OrderType::StopLimit, OrderType::Market] {
        for price in numbers {
            for trigger in numbers {
                let Some(law) = non_finite_refusal(price, trigger, None) else { continue };
                let got = order_terms_refusal(&kind, price, trigger, None, None, None, None);
                let got = got.map(|why| why.to_string());
                assert_eq!(got, Some(law.to_string()), "{kind} {price:?} {trigger:?}");
            }
        }
    }
}

/// The trailing kinds' terms: a trail above zero, no price, an activation (the trigger price) above
/// zero when stated, and on a trailing_limit a limit offset of zero or more; a limit offset on any
/// other kind is refused. A caller with no trail to pass (`None`) refuses both kinds in these words.
#[test]
fn the_order_terms_rule_judges_a_trailing_kinds_trail_activation_and_offset() {
    let (tr, tl) = (OrderType::Trailing, OrderType::TrailingLimit);
    #[rustfmt::skip]
    let rows = [
        // (kind, price, trigger, trail, offset) → refused containing
        (tr.clone(), None, None, Some(2.0), None, None),
        (tr.clone(), None, Some(105.0), Some(2.0), None, None),
        (tl.clone(), None, None, Some(2.0), Some(0.0), None),
        (tl.clone(), None, Some(105.0), Some(2.0), Some(0.5), None),
        (tr.clone(), None, None, None, None, Some("a trailing order needs a trail distance above zero")),
        (tl.clone(), None, None, None, Some(0.5), Some("a trailing_limit order needs a trail distance above zero")),
        (tr.clone(), None, None, Some(0.0), None, Some("needs a trail distance above zero")),
        (tr.clone(), None, None, Some(-1.0), None, Some("needs a trail distance above zero")),
        (tr.clone(), None, None, Some(f64::INFINITY), None, Some("the trail inf is not a finite number")),
        (tr.clone(), Some(100.0), None, Some(2.0), None, Some("a trailing order takes no price")),
        (tl.clone(), Some(100.0), None, Some(2.0), Some(0.5), Some("a trailing_limit order takes no price")),
        (tr.clone(), None, Some(0.0), Some(2.0), None, Some("the activation price 0 of a trailing order")),
        (tl.clone(), None, Some(-1.0), Some(2.0), Some(0.5), Some("activation price -1 of a trailing_limit")),
        (tr.clone(), None, Some(f64::NAN), Some(2.0), None, Some("the trigger price NaN is not a finite")),
        (tl.clone(), None, None, Some(2.0), None, Some("needs a limit offset of zero or more")),
        (tl.clone(), None, None, Some(2.0), Some(-0.5), Some("the limit offset -0.5 of a trailing_limit")),
        (tl.clone(), None, None, Some(2.0), Some(f64::NAN), Some("the limit offset NaN is not a finite")),
        (tr.clone(), None, None, Some(2.0), Some(0.5), Some("this trailing order states 0.5")),
        (OrderType::Limit, Some(100.0), None, None, Some(0.5), Some("this limit order states 0.5")),
        (OrderType::StopLimit, Some(99.0), Some(100.0), None, Some(0.5), Some("belongs to a trailing_limit")),
    ];
    for (kind, price, trigger, trail, offset, refused) in rows {
        let got = order_terms_refusal(&kind, price, trigger, trail, offset, None, None);
        let req = OrderRequest {
            order_type: kind.clone(),
            price,
            trigger_price: trigger,
            trail,
            limit_offset: offset,
            ..Default::default()
        };
        // compared by its words: a refusal holding a NaN is not `==` itself
        assert_eq!(
            req.terms_refusal().map(|why| why.to_string()),
            got.as_ref().map(ToString::to_string),
            "the request's own call is the same rule"
        );
        let case = format!("{kind} {price:?} {trigger:?} {trail:?} {offset:?}");
        match refused {
            None => assert_eq!(got, None, "{case}"),
            Some(words) => {
                let why = got.unwrap_or_else(|| panic!("{case}")).to_string();
                assert!(why.contains(words), "{case}: {why}");
            }
        }
    }
}

/// `OrderRequest::terms_refusal` hands the rule the request's peg and trail percent too, not only
/// the prices the two tables above vary.
#[test]
fn the_requests_own_terms_call_reads_its_peg_and_its_trail_percent() {
    let peg = OrderPeg { anchor: OrderPegAnchor::Mid, offset: 0.0 };
    let pegged = OrderRequest { order_type: OrderType::Pegged, ..Default::default() };
    let with_peg = OrderRequest { peg: Some(peg), ..pegged.clone() };
    let percent_on_a_limit = OrderRequest {
        order_type: OrderType::Limit,
        price: Some(100.0),
        trail_percent: Some(1.0),
        ..Default::default()
    };
    assert!(pegged.terms_refusal().is_some_and(|why| why.to_string().contains("needs its peg")));
    assert_eq!(with_peg.terms_refusal(), None);
    assert!(
        percent_on_a_limit
            .terms_refusal()
            .is_some_and(|why| why.to_string().contains("trail percent"))
    );
}

/// The attributes wave's terms: a trailing kind trails by exactly one distance, a price or a percent
/// above 0 and below 100 (a percent on any other kind is refused); a trailing take-profit takes an
/// optional offset of zero or more, no price and, in this wave, no activation.
#[test]
fn the_order_terms_rule_judges_a_percent_trail_and_a_trailing_take_profit() {
    let (tr, ttp) = (OrderType::Trailing, OrderType::TrailingTakeProfit);
    #[rustfmt::skip]
    let rows = [
        // (kind, price, trigger, trail, offset, percent) → refused containing
        (tr.clone(), None, None, None, None, Some(1.5), None),
        (OrderType::TrailingLimit, None, Some(105.0), None, Some(0.5), Some(99.9), None),
        (tr.clone(), None, None, Some(2.0), None, Some(1.5), Some("by a distance or by a percent, not both")),
        (tr.clone(), None, None, None, None, Some(0.0), Some("the trail percent 0 of a trailing order is not above 0 and below 100")),
        (tr.clone(), None, None, None, None, Some(100.0), Some("not above 0 and below 100")),
        (tr.clone(), None, None, None, None, Some(f64::NAN), Some("the trail percent NaN is not a finite number")),
        (OrderType::Stop, None, Some(95.0), None, None, Some(1.5), Some("a trail percent belongs to a trailing order; this stop order")),
        (ttp.clone(), None, None, Some(2.0), None, None, None),
        (ttp.clone(), None, None, Some(2.0), Some(0.0), None, None),
        (ttp.clone(), None, None, None, Some(0.5), Some(1.0), None),
        (ttp.clone(), None, None, None, None, None, Some("a trailing_take_profit order needs a trail distance above zero")),
        (ttp.clone(), Some(100.0), None, Some(2.0), None, None, Some("a trailing_take_profit order takes no price (its trigger trails")),
        (ttp.clone(), None, Some(105.0), Some(2.0), None, None, Some("takes no activation price in this build")),
        (ttp.clone(), None, None, Some(2.0), Some(-0.5), None, Some("the limit offset -0.5 of a trailing_take_profit")),
        (OrderType::Limit, Some(100.0), None, None, Some(0.5), None, Some("(or a trailing_take_profit one)")),
    ];
    for (kind, price, trigger, trail, offset, percent, refused) in rows {
        let got = order_terms_refusal(&kind, price, trigger, trail, offset, None, percent);
        let case = format!("{kind} {price:?} {trigger:?} {trail:?} {offset:?} {percent:?}");
        match refused {
            None => assert_eq!(got, None, "{case}"),
            Some(words) => {
                let why = got.unwrap_or_else(|| panic!("{case}")).to_string();
                assert!(why.contains(words), "{case}: {why}");
            }
        }
    }
}

/// The attributes rule: any attribute belongs to a limit order outside an auction; all-or-none takes
/// no `ioc`/`fok`, sweep-to-fill and a discretion no post-only (both take liquidity), and a
/// discretion is a finite number above zero.
#[test]
fn the_attributes_rule_refuses_an_attribute_off_a_limit_and_its_impossible_lifetimes() {
    use TimeInForce::{AtOpen, Day, Fok, Gtc, Ioc, PostOnly};
    let aon = OrderAttributes { all_or_none: true, ..Default::default() };
    let sweep = OrderAttributes { sweep_to_fill: true, ..Default::default() };
    let disc = |d| OrderAttributes { discretionary_amount: Some(d), ..Default::default() };
    #[rustfmt::skip]
    let rows = [
        (OrderType::Limit, Gtc, Some(aon), None),
        (OrderType::Limit, Day, Some(sweep), None),
        (OrderType::Limit, PostOnly, Some(aon), None),
        (OrderType::Limit, Gtc, Some(disc(0.25)), None),
        (OrderType::Limit, Gtc, None, None),
        (OrderType::Market, Gtc, None, None),
        (OrderType::Market, Gtc, Some(aon), Some("belongs to a limit order; this is a market order")),
        (OrderType::Stop, Gtc, Some(disc(1.0)), Some("this is a stop order")),
        (OrderType::Limit, Ioc, Some(aon), Some("takes no time in force `ioc` (all-or-none at once is `fok`)")),
        (OrderType::Limit, Fok, Some(aon), Some("takes no time in force `fok`")),
        (OrderType::Limit, PostOnly, Some(sweep), Some("a sweep-to-fill order takes liquidity at once")),
        (OrderType::Limit, PostOnly, Some(disc(0.25)), Some("a discretionary order takes liquidity inside its discretion, so it takes no time in force `post-only`")),
        (OrderType::Limit, Day, Some(disc(0.25)), None),
        (OrderType::Limit, AtOpen, Some(disc(1.0)), Some("takes no auction lifetime (`at-open`)")),
        (OrderType::Limit, Gtc, Some(disc(0.0)), Some("the discretionary amount 0 is not a finite number above zero")),
        (OrderType::Limit, Gtc, Some(disc(f64::NAN)), Some("the discretionary amount NaN")),
    ];
    for (kind, tif, attributes, refused) in rows {
        let got = attributes_refusal(&kind, tif, attributes.as_ref());
        let case = format!("{kind} {tif:?} {attributes:?}");
        match refused {
            None => assert_eq!(got, None, "{case}"),
            Some(words) => {
                let why = got.unwrap_or_else(|| panic!("{case}")).to_string();
                assert!(why.contains(words), "{case}: {why}");
            }
        }
    }
}

/// The adjustment rule: a stop or stop-limit only; its level above zero and on the PROTECTED side (a
/// sell stop's above its stop, a buy stop's below); the target's stop on the NEAR side of the level and
/// its terms the terms rule's (a stop-limit's limit, exactly one trailing distance).
#[test]
fn the_adjustment_rule_judges_its_level_side_and_target() {
    let at = |at, to| Some(OrderStopAdjust { at, to });
    let stop = |s| OrderStopAdjustTo::Stop { stop: s };
    let trail = |t, p| OrderStopAdjustTo::Trailing { stop: 100.0, trail: t, trail_percent: p };
    #[rustfmt::skip]
    let rows = [
        // (kind, side, stop, adjust) → refused containing
        (OrderType::Stop, -1, Some(95.0), at(105.0, stop(100.0)), None),
        (OrderType::StopLimit, -1, Some(95.0), at(105.0, OrderStopAdjustTo::StopLimit { stop: 100.0, limit: 99.5 }), None),
        (OrderType::Stop, -1, Some(95.0), at(105.0, trail(Some(3.0), None)), None),
        (OrderType::Stop, -1, Some(95.0), at(105.0, trail(None, Some(2.0))), None),
        (OrderType::Stop, 1, Some(105.0), at(95.0, stop(100.0)), None),
        (OrderType::Stop, -1, Some(95.0), None, None),
        (OrderType::Limit, -1, None, at(105.0, stop(100.0)), Some("belongs to a stop or a stop_limit order; this is a limit order")),
        (OrderType::Stop, -1, Some(95.0), at(90.0, stop(85.0)), Some("not on the protected side of the stop 95")),
        (OrderType::Stop, 1, Some(105.0), at(110.0, stop(108.0)), Some("not on the protected side")),
        (OrderType::Stop, -1, Some(95.0), at(f64::NAN, stop(100.0)), Some("the adjustment level NaN")),
        (OrderType::Stop, -1, Some(95.0), at(105.0, stop(106.0)), Some("not on the near side of its level 105")),
        (OrderType::Stop, 1, Some(105.0), at(95.0, stop(94.0)), Some("not on the near side")),
        (OrderType::Stop, -1, Some(95.0), at(105.0, stop(0.0)), Some("target stop 0 is not a finite number above zero")),
        (OrderType::Stop, -1, Some(95.0), at(105.0, OrderStopAdjustTo::StopLimit { stop: 100.0, limit: 0.0 }), Some("the adjustment's target: a stop_limit order needs a limit price above zero")),
        (OrderType::Stop, -1, Some(95.0), at(105.0, trail(None, None)), Some("needs a trail distance above zero")),
        (OrderType::Stop, -1, Some(95.0), at(105.0, trail(Some(3.0), Some(2.0))), Some("not both")),
    ];
    for (kind, side, trigger, adjust, refused) in rows {
        let got = stop_adjust_refusal(&kind, side, trigger, adjust.as_ref());
        let case = format!("{kind} {side} {trigger:?} {adjust:?}");
        match refused {
            None => assert_eq!(got, None, "{case}"),
            Some(words) => {
                let why = got.unwrap_or_else(|| panic!("{case}")).to_string();
                assert!(why.contains(words), "{case}: {why}");
            }
        }
    }
}

/// The price-source rule: a roster id exactly, never an alias, another case or a word with no bridge.
#[test]
fn a_price_source_is_a_roster_venue_exactly() {
    assert_eq!(price_source("binance"), Ok(crate::Venue::Binance));
    assert_eq!(price_source("ibkr"), Ok(crate::Venue::Ibkr));
    for bad in ["Binance", "binance-perp", "", "nyse", "sim"] {
        let why = price_source(bad).expect_err(bad);
        assert!(why.contains(&format!("`{bad}` is not a venue this platform knows")), "{why}");
        assert!(why.contains("binance, bybit"), "{why}");
    }
}

/// The attributes wave's arms of `OrderResting::from_request`: a trailing take-profit rests as its own
/// kind with its trail or percent and its offset (no activation is read: the rule refuses one), an
/// at-open market-to-limit is the opening auction's, a limit carries all-or-none and its discretion,
/// a stop or stop-limit its adjustment, and a percent only where a kind trails.
#[test]
fn the_attributes_waves_requests_rest_with_their_terms() {
    let ttp = OrderRequest {
        side: -1,
        qty: 1.0,
        order_type: OrderType::TrailingTakeProfit,
        trail_percent: Some(1.5),
        limit_offset: Some(0.25),
        extreme: Some(90.0),
        ..Default::default()
    };
    let o = OrderResting::from_request(&ttp);
    assert_eq!(
        (o.kind, o.trail, o.trail_percent),
        (OrderKind::TrailingTakeProfit, None, Some(1.5))
    );
    assert_eq!((o.limit_offset, o.extreme, o.activation), (Some(0.25), Some(90.0), None));
    assert!(o.is_limit_bounded());

    let mtl = |tif| OrderRequest {
        order_type: OrderType::MarketToLimit,
        time_in_force: tif,
        qty: 1.0,
        ..Default::default()
    };
    assert_eq!(
        OrderResting::from_request(&mtl(TimeInForce::AtOpen)).kind,
        OrderKind::AuctionOpenToLimit
    );
    assert_eq!(OrderResting::from_request(&mtl(TimeInForce::Gtc)).kind, OrderKind::MarketToLimit);

    let attrs =
        OrderAttributes { all_or_none: true, sweep_to_fill: true, discretionary_amount: Some(0.5) };
    let limit = OrderRequest {
        order_type: OrderType::Limit,
        price: Some(100.0),
        qty: 1.0,
        attributes: Some(attrs),
        trail_percent: Some(1.0),
        ..Default::default()
    };
    let l = OrderResting::from_request(&limit);
    assert_eq!(
        (l.kind, l.all_or_none, l.discretionary_amount),
        (OrderKind::Limit, true, Some(0.5))
    );
    assert_eq!(l.trail_percent, None, "a percent belongs to a trailing kind only");

    let adjust = OrderStopAdjust { at: 105.0, to: OrderStopAdjustTo::Stop { stop: 100.0 } };
    for (kind, carried) in [
        (OrderType::Stop, true),
        (OrderType::StopLimit, true),
        (OrderType::TakeProfit, false),
        (OrderType::Limit, false),
    ] {
        let req = OrderRequest {
            order_type: kind.clone(),
            trigger_price: Some(95.0),
            price: Some(94.0),
            qty: 1.0,
            adjust: Some(adjust),
            ..Default::default()
        };
        let got = OrderResting::from_request(&req).adjust.map(|a| *a);
        assert_eq!(got, carried.then_some(adjust), "{kind}");
    }
}

/// A pegged order's terms: it carries its peg (any anchor, any finite offset, either sign) and states
/// no price and no trigger; a peg on any other kind is refused, and so is a pegged order a caller with
/// no peg to pass hands over.
#[test]
fn the_order_terms_rule_judges_a_pegged_orders_peg_and_refuses_a_peg_elsewhere() {
    let pegged = OrderType::Pegged;
    let mid = OrderPeg { anchor: OrderPegAnchor::Mid, offset: -0.05 };
    let nan = OrderPeg { offset: f64::NAN, ..mid };
    #[rustfmt::skip]
    let rows = [
        // (kind, price, trigger, peg) → refused containing
        (pegged.clone(), None, None, Some(mid), None),
        (pegged.clone(), None, None, Some(OrderPeg { anchor: OrderPegAnchor::Primary, offset: 0.0 }), None),
        (pegged.clone(), None, None, None, Some("a pegged order needs its peg: an anchor (best, mid, market, primary)")),
        (pegged.clone(), Some(100.0), None, Some(mid), Some("a pegged order takes no price")),
        (pegged.clone(), None, Some(100.0), Some(mid), Some("a pegged order takes no trigger price")),
        (pegged.clone(), None, None, Some(nan), Some("the peg offset NaN is not a finite number")),
        (OrderType::Limit, Some(100.0), None, Some(mid), Some("a peg belongs to a pegged order; this limit order")),
        (OrderType::Market, None, None, Some(mid), Some("states one (to the mid price)")),
    ];
    for (kind, price, trigger, peg, refused) in rows {
        let got = order_terms_refusal(&kind, price, trigger, None, None, peg.as_ref(), None);
        let case = format!("{kind} {price:?} {trigger:?} {peg:?}");
        match refused {
            None => assert_eq!(got, None, "{case}"),
            Some(words) => {
                let why = got.unwrap_or_else(|| panic!("{case}")).to_string();
                assert!(why.contains(words), "{case}: {why}");
            }
        }
    }
}

/// The anchors: each prices its side of the touch (`Primary` as `Best`, `Market` on the far side), the
/// offset is aggressive when positive, and the four words are serde's, exactly.
#[test]
fn the_peg_anchors_price_their_side_and_their_words_are_serdes() {
    let (bid, ask) = (100.0, 102.0);
    assert_eq!(
        OrderPegAnchor::Market.price(1, bid, ask, 0.5),
        Some(102.5),
        "a buy at the ask, plus"
    );
    assert_eq!(
        OrderPegAnchor::Market.price(-1, bid, ask, -0.5),
        Some(100.5),
        "a sell at the bid, passive"
    );
    assert_eq!(
        OrderPegAnchor::Primary.price(1, bid, ask, 0.5),
        OrderPegAnchor::Best.price(1, bid, ask, 0.5)
    );
    assert_eq!(OrderPegAnchor::Primary.price(-1, bid, ask, 0.0), Some(102.0));
    for anchor in OrderPegAnchor::ALL {
        let json = serde_json::to_string(&anchor).unwrap();
        assert_eq!(json, format!("\"{}\"", anchor.as_word()));
        assert_eq!(OrderPegAnchor::parse(anchor.as_word()), Some(anchor));
        assert_eq!(serde_json::from_str::<OrderPegAnchor>(&json).unwrap(), anchor);
    }
    assert_eq!(OrderPegAnchor::parse("Market"), None, "exact words only");
    assert_eq!(OrderPegAnchor::accepted_words(), "best, mid, market, primary");
}

/// A request with no peg is the bytes it always was; a pegged one round-trips with its peg, and a peg
/// carrying a term this build does not know is refused rather than read without it.
#[test]
fn order_request_without_peg_is_byte_identical() {
    crate::test_support::in_table(|| {
        let plain = OrderRequest { order_client_id: key("c"), qty: 1.0, ..Default::default() };
        assert!(!serde_json::to_string(&plain).unwrap().contains("peg"));
        let pegged = OrderRequest {
            order_type: OrderType::Pegged,
            peg: Some(OrderPeg { anchor: OrderPegAnchor::Best, offset: 0.01 }),
            ..plain
        };
        let json = serde_json::to_string(&pegged).unwrap();
        assert!(json.contains(r#""order_type":"pegged""#), "{json}");
        assert!(json.contains(r#""peg":{"anchor":"best","offset":0.01}"#), "{json}");
        assert_eq!(serde_json::from_str::<OrderRequest>(&json).unwrap(), pegged);
        let later = json.replace(r#""offset":0.01}"#, r#""offset":0.01,"cap":5.0}"#);
        assert!(serde_json::from_str::<OrderRequest>(&later).is_err(), "{later}");
    })
}

/// The display rule refuses ONLY a display on a non-limit order, one not above zero, and one at least the
/// order's quantity; a display named nowhere is no refusal on any kind.
#[test]
fn the_display_rule_refuses_a_display_off_a_limit_at_or_below_zero_or_not_below_the_quantity() {
    let rows = [
        (OrderType::Limit, 10.0, None, None),
        (OrderType::Market, 10.0, None, None),
        (OrderType::Limit, 10.0, Some(1.0), None),
        (OrderType::Limit, 10.0, Some(9.999), None),
        (OrderType::Limit, 10.0, Some(10.0), Some("not below the order's quantity 10")),
        (OrderType::Limit, 10.0, Some(11.0), Some("it hides nothing")),
        (OrderType::Limit, 10.0, Some(f64::INFINITY), Some("not below the order's quantity")),
        // a display of zero is a HIDDEN order (the venue's `hidden` attribute judges it)
        (OrderType::Limit, 10.0, Some(0.0), None),
        (OrderType::Market, 10.0, Some(0.0), Some("belongs to a limit order")),
        (OrderType::Limit, 10.0, Some(-1.0), Some("the display quantity -1 is not zero or more")),
        (OrderType::Limit, 10.0, Some(f64::NAN), Some("NaN is not zero or more")),
        (OrderType::Market, 10.0, Some(1.0), Some("belongs to a limit order; this is a market")),
        (OrderType::StopLimit, 10.0, Some(1.0), Some("this is a stop_limit order")),
        (OrderType::MarketToLimit, 10.0, Some(1.0), Some("this is a market_to_limit order")),
    ];
    for (order_type, qty, shown, refused) in rows {
        let got = display_refusal(&order_type, qty, shown);
        match refused {
            None => assert_eq!(got, None, "{order_type} {qty} {shown:?}"),
            Some(words) => {
                let why = got.unwrap_or_else(|| panic!("{order_type} {qty} {shown:?}")).to_string();
                assert!(why.contains(words), "{order_type}: {why}");
            }
        }
    }
}

/// **The price an order states** (`OrderRequest::stated_price`): its price, else its trigger, kept only when it is a
/// finite number above zero; a MARKET order states none, whatever number it names (it fills at the market).
#[test]
fn an_order_states_its_price_else_its_trigger_when_finite_and_above_zero() {
    let rows = [
        (OrderType::Limit, Some(100.0), Some(90.0), Some(100.0)),
        (OrderType::Stop, None, Some(95.0), Some(95.0)),
        (OrderType::Market, Some(1.0), None, None),
        (OrderType::Market, None, Some(1.0), None),
        (OrderType::Market, None, None, None),
        // a price that is no finite positive number hides no trigger behind it: the order states nothing
        (OrderType::Limit, Some(0.0), Some(90.0), None),
        (OrderType::Limit, Some(-1.0), None, None),
        (OrderType::Limit, Some(f64::NAN), Some(90.0), None),
        (OrderType::Stop, None, Some(f64::INFINITY), None),
    ];
    for (order_type, price, trigger_price, stated) in rows {
        let req = OrderRequest { order_type, price, trigger_price, ..Default::default() };
        assert_eq!(req.stated_price(), stated, "{} {price:?} {trigger_price:?}", req.order_type);
    }
}
