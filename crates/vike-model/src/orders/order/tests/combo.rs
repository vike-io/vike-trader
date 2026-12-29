//! A combo (its bytes, its net and crossing laws, its invariants, a combo priced by its legs), the
//! request's byte identity for every field added after it, and an option exercise.

use super::*;
use crate::test_support::key;
use std::assert_matches;
use vike_marketdata::Symbol;

// ---- combo orders (PR-1: vocabulary + invariants) ----

fn call_spread() -> OrderCombo {
    OrderCombo {
        venue: crate::Venue::Deribit,
        side: 1,
        qty: 2.0,
        legs: vec![
            OrderComboLeg { symbol: "BTC-27MAR26-100000-C".into(), ratio: 1, limit: None },
            OrderComboLeg { symbol: "BTC-27MAR26-120000-C".into(), ratio: -1, limit: None },
        ],
        net_limit: Some(0.015),
        time_in_force: TimeInForce::Gtc,
        account: None,
        order_client_id: None,
    }
}

#[test]
fn order_request_without_combo_legs_is_byte_identical() {
    crate::test_support::in_table(|| {
        // THE compatibility pin: an ordinary (non-combo) request must serialize EXACTLY as it did
        // before `combo_legs` existed — `skip_serializing_if = "Vec::is_empty"` means the key is
        // absent from the JSON entirely, so every existing fixture / journal record / wire body
        // round-trips unchanged. If this string ever needs editing, a persisted schema broke.
        let req = OrderRequest {
            order_client_id: key("c"),
            venue: crate::Venue::Sim,
            symbol: "BTCUSDT".into(),
            side: 1,
            qty: 2.0,
            order_type: OrderType::Limit,
            price: Some(3.0),
            timestamp: 42,
            ..Default::default()
        };
        let js = serde_json::to_string(&req).unwrap();
        assert_eq!(
            js,
            r#"{"order_client_id":"c","venue":"sim","symbol":"BTCUSDT","side":1,"qty":2.0,"order_type":"limit","price":3.0,"trigger_price":null,"reduce_only":false,"time_in_force":"GTC","gtd_expiry":null,"timestamp":42,"parent_order_id":null,"linked_order_ids":[],"order_list_id":null,"contingency_type":null,"weight":0.0,"stop":null,"trail":null,"extreme":null,"on_close":false}"#
        );
        assert!(!js.contains("combo_legs"));
        // and an OLD payload (no combo_legs key at all) still deserializes
        let back: OrderRequest = serde_json::from_str(&js).unwrap();
        assert_eq!(back, req);
        assert!(back.combo_legs.is_empty());
    })
}

#[test]
fn order_request_without_margin_mode_is_byte_identical() {
    crate::test_support::in_table(|| {
        // The margin-mode compatibility pin (twin of the combo_legs pin above): an ordinary
        // request with no requested mode serializes EXACTLY as before the field existed — the
        // `margin_mode` key is absent entirely, so every fixture / journal record / wire body
        // (and the journal `state_hash` fence) round-trips unchanged.
        let req = OrderRequest {
            order_client_id: key("c"),
            venue: crate::Venue::Okx,
            symbol: "BTC-USDT-SWAP".into(),
            side: 1,
            qty: 2.0,
            order_type: OrderType::Limit,
            price: Some(3.0),
            timestamp: 42,
            ..Default::default()
        };
        let js = serde_json::to_string(&req).unwrap();
        assert!(!js.contains("margin_mode"), "{js}");
        // an OLD payload (no margin_mode key at all) still deserializes as None
        let back: OrderRequest = serde_json::from_str(&js).unwrap();
        assert_eq!(back, req);
        assert_eq!(back.margin_mode, None);
        // and a requested mode round-trips
        let mut iso = req;
        iso.margin_mode = Some(crate::MarginMode::Isolated);
        let ijs = serde_json::to_string(&iso).unwrap();
        assert!(ijs.contains(r#""margin_mode":"Isolated""#), "{ijs}");
        assert_eq!(serde_json::from_str::<OrderRequest>(&ijs).unwrap(), iso);
    })
}

#[test]
fn order_request_without_trigger_by_is_byte_identical() {
    crate::test_support::in_table(|| {
        // The trigger-source compatibility pin (twin of the margin_mode pin above): a request
        // with no requested source serializes EXACTLY as before the field existed — the
        // `trigger_by` key is absent entirely, so every fixture / journal record / wire body
        // (and the journal `state_hash` fence) round-trips unchanged.
        let req = OrderRequest {
            order_client_id: key("c"),
            venue: crate::Venue::Bybit,
            symbol: "BTCUSDT".into(),
            side: -1,
            qty: 2.0,
            order_type: OrderType::Stop,
            trigger_price: Some(95.0),
            timestamp: 42,
            ..Default::default()
        };
        let js = serde_json::to_string(&req).unwrap();
        assert!(!js.contains("trigger_by"), "{js}");
        // an OLD payload (no trigger_by key at all) still deserializes as None
        let back: OrderRequest = serde_json::from_str(&js).unwrap();
        assert_eq!(back, req);
        assert_eq!(back.trigger_by, None);
        // and a requested source round-trips
        let mut mark = req;
        mark.trigger_by = Some(TriggerBy::Mark);
        let mjs = serde_json::to_string(&mark).unwrap();
        assert!(mjs.contains(r#""trigger_by":"Mark""#), "{mjs}");
        assert_eq!(serde_json::from_str::<OrderRequest>(&mjs).unwrap(), mark);
    })
}

#[test]
fn order_request_without_data_delay_is_byte_identical() {
    crate::test_support::in_table(|| {
        // The delay-label pin (decision 0140; twin of the trigger_by pin above): an unlabelled
        // request serializes to EXACTLY the bytes it had before the field existed — pinned against a
        // literal, not only "the key is absent" — so every journal record and the `state_hash` fence
        // are unchanged for an order no labelling feed priced.
        let req = OrderRequest {
            order_client_id: key("c"),
            venue: crate::Venue::Ibkr,
            symbol: "AAPL.SMART.USD".into(),
            side: 1,
            qty: 1.0,
            order_type: OrderType::Limit,
            price: Some(190.0),
            timestamp: 42,
            ..Default::default()
        };
        let js = serde_json::to_string(&req).unwrap();
        assert_eq!(
            js,
            r#"{"order_client_id":"c","venue":"ibkr","symbol":"AAPL.SMART.USD","side":1,"qty":1.0,"order_type":"limit","price":190.0,"trigger_price":null,"reduce_only":false,"time_in_force":"GTC","gtd_expiry":null,"timestamp":42,"parent_order_id":null,"linked_order_ids":[],"order_list_id":null,"contingency_type":null,"weight":0.0,"stop":null,"trail":null,"extreme":null,"on_close":false}"#
        );
        let back: OrderRequest = serde_json::from_str(&js).unwrap();
        assert_eq!(back.data_delay, None, "an old payload reads back unlabelled");
        // a labelled request carries the label and round-trips it
        let mut delayed = req;
        delayed.data_delay = Some(crate::StreamDelay::DELAYED);
        let djs = serde_json::to_string(&delayed).unwrap();
        assert!(djs.ends_with(r#","data_delay":{"Delayed":{"lag_ms":null}}}"#), "{djs}");
        assert_eq!(serde_json::from_str::<OrderRequest>(&djs).unwrap(), delayed);
    })
}

/// The display and release pin (twin of the delay-label pin above): a request with neither
/// serializes to EXACTLY the bytes it had before the fields existed (pinned against a literal), an
/// old payload reads back with neither, and each set field rides LAST, in declaration order. A
/// `OrderRelease` names exactly its known conditions: a record carrying one this build does not know is
/// REFUSED, never read as a time-only release.
#[test]
fn order_request_without_display_or_release_is_byte_identical() {
    crate::test_support::in_table(|| {
        let req = OrderRequest {
            order_client_id: key("c"),
            venue: crate::Venue::Ibkr,
            symbol: "AAPL.SMART.USD".into(),
            side: 1,
            qty: 10.0,
            order_type: OrderType::Limit,
            price: Some(190.0),
            timestamp: 42,
            ..Default::default()
        };
        let js = serde_json::to_string(&req).unwrap();
        assert_eq!(
            js,
            r#"{"order_client_id":"c","venue":"ibkr","symbol":"AAPL.SMART.USD","side":1,"qty":10.0,"order_type":"limit","price":190.0,"trigger_price":null,"reduce_only":false,"time_in_force":"GTC","gtd_expiry":null,"timestamp":42,"parent_order_id":null,"linked_order_ids":[],"order_list_id":null,"contingency_type":null,"weight":0.0,"stop":null,"trail":null,"extreme":null,"on_close":false}"#
        );
        let back: OrderRequest = serde_json::from_str(&js).unwrap();
        assert_eq!(
            (back.display_quantity, back.release),
            (None, None),
            "an old payload reads back as neither"
        );
        assert_eq!(back, req);

        let iceberg = OrderRequest {
            display_quantity: Some(2.0),
            release: Some(OrderRelease { at: 7, price: None }),
            ..req
        };
        let ijs = serde_json::to_string(&iceberg).unwrap();
        assert!(
            ijs.ends_with(r#""on_close":false,"display_quantity":2.0,"release":{"at":7}}"#),
            "{ijs}"
        );
        assert_eq!(serde_json::from_str::<OrderRequest>(&ijs).unwrap(), iceberg);

        let unknown = ijs.replace(r#"{"at":7}"#, r#"{"at":7,"price_above":100.0}"#);
        let err = serde_json::from_str::<OrderRequest>(&unknown).unwrap_err().to_string();
        assert!(err.contains("unknown field `price_above`"), "{err}");
        assert!(
            serde_json::from_str::<OrderRelease>("{}").is_err(),
            "a release states its instant"
        );
    })
}

/// The limit-offset pin: a request with no offset serializes to EXACTLY the bytes it had before the
/// field existed (a trailing request too: its `trail` was always written), an old payload reads back
/// with none, and a set one rides LAST.
#[test]
fn order_request_without_limit_offset_is_byte_identical() {
    crate::test_support::in_table(|| {
        let req = OrderRequest {
            order_client_id: key("c"),
            venue: crate::Venue::Okx,
            symbol: "BTC-USDT-SWAP".into(),
            side: -1,
            qty: 1.0,
            order_type: OrderType::Trailing,
            trigger_price: Some(105.0),
            trail: Some(2.0),
            timestamp: 42,
            ..Default::default()
        };
        let js = serde_json::to_string(&req).unwrap();
        assert_eq!(
            js,
            r#"{"order_client_id":"c","venue":"okx","symbol":"BTC-USDT-SWAP","side":-1,"qty":1.0,"order_type":"trailing","price":null,"trigger_price":105.0,"reduce_only":false,"time_in_force":"GTC","gtd_expiry":null,"timestamp":42,"parent_order_id":null,"linked_order_ids":[],"order_list_id":null,"contingency_type":null,"weight":0.0,"stop":null,"trail":2.0,"extreme":null,"on_close":false}"#
        );
        let back: OrderRequest = serde_json::from_str(&js).unwrap();
        assert_eq!((back.limit_offset, &back), (None, &req), "an old payload reads back with none");

        let limited =
            OrderRequest { order_type: OrderType::TrailingLimit, limit_offset: Some(0.5), ..req };
        let ljs = serde_json::to_string(&limited).unwrap();
        assert!(ljs.contains(r#""order_type":"trailing_limit""#), "{ljs}");
        assert!(ljs.ends_with(r#""on_close":false,"limit_offset":0.5}"#), "{ljs}");
        assert_eq!(serde_json::from_str::<OrderRequest>(&ljs).unwrap(), limited);
    })
}

/// ⚠ An absent account must serialize to NOTHING. A single-account deployment's journal is
/// byte-identical before and after this field exists, which is what lets every stage of this
/// change stop safely. Asserted rather than reasoned about.
#[test]
fn an_account_less_order_serializes_exactly_as_it_did_before() {
    let req = OrderRequest {
        venue: crate::Venue::Binance,
        symbol: "BTCUSDT".into(),
        ..Default::default()
    };
    let json = serde_json::to_string(&req).expect("serialize");
    assert!(!json.contains("account"), "an absent account must not appear on the wire: {json}");
}

/// The other direction: a journal written before this field existed still deserializes.
#[test]
fn an_old_payload_with_no_account_still_deserializes() {
    crate::test_support::in_table(|| {
        let old = r#"{"order_client_id":"c1","venue":"binance","symbol":"BTCUSDT","side":1,"qty":1.0,"order_type":"market"}"#;
        let req: OrderRequest = serde_json::from_str(old).expect("an old payload must still parse");
        assert!(req.account.is_none());
    })
}

#[test]
fn combo_request_serde_roundtrips() {
    crate::test_support::in_table(|| {
        let req = build_combo(&call_spread(), key("K")).unwrap();
        let js = serde_json::to_string(&req).unwrap();
        assert!(js.contains("combo_legs"), "{js}");
        let back: OrderRequest = serde_json::from_str(&js).unwrap();
        assert_eq!(back, req);

        let spec = call_spread();
        let sjs = serde_json::to_string(&spec).unwrap();
        assert_eq!(serde_json::from_str::<OrderCombo>(&sjs).unwrap(), spec);
    })
}

#[test]
fn build_combo_carries_signed_net_limit_and_legs() {
    let req = build_combo(&call_spread(), key("K")).unwrap();
    assert_eq!(req.order_client_id, key("K"));
    assert_eq!(req.venue, crate::Venue::Deribit);
    assert_eq!(req.symbol, "", "combo instrument is resolved by the adapter at submit");
    assert_eq!(req.side, 1);
    assert_eq!(req.qty, 2.0);
    assert_eq!(req.order_type, OrderType::Limit);
    assert_eq!(req.price, Some(0.015));
    assert_eq!(req.combo_legs.len(), 2);
    assert_eq!(req.combo_legs[1].ratio, -1);

    // market combo: no net limit
    let mut spec = call_spread();
    spec.net_limit = None;
    let m = build_combo(&spec, key("K2")).unwrap();
    assert_eq!(m.order_type, OrderType::Market);
    assert_eq!(m.price, None);

    // CREDIT combo: the negative net limit passes through verbatim — no clamp, no abs()
    let mut credit = call_spread();
    credit.side = -1;
    credit.net_limit = Some(-0.0125);
    let c = build_combo(&credit, key("K3")).unwrap();
    assert_eq!(c.price, Some(-0.0125));
    assert_eq!(c.side, -1);
}

#[test]
fn combo_net_is_signed_sum_of_ratio_times_price() {
    // debit call spread: +1 @ 50, -1 @ 30  =>  net +20 (a DEBIT, positive)
    assert_eq!(combo_net(&[(1, 50.0), (-1, 30.0)]), 20.0);
    // credit put spread: -1 @ 50, +1 @ 30  =>  net -20 (a CREDIT, negative)
    assert_eq!(combo_net(&[(-1, 50.0), (1, 30.0)]), -20.0);
    // ratios scale
    assert_eq!(combo_net(&[(2, 10.0), (-1, 5.0)]), 15.0);
    // a balanced spread nets exactly zero — legal
    assert_eq!(combo_net(&[(1, 5.0), (-1, 5.0)]), 0.0);
    assert_eq!(combo_net(&[]), 0.0);
}

/// **The combo leg law** (`OrderComboLeg::side` and `OrderComboLeg::qty`): a leg trades `|ratio| × qty` on
/// `sign(side) × sign(ratio)`, so selling the combo flips every leg and a ratio's sign never reaches the
/// size; a zero ratio or a zero side trades no side and a zero ratio no size, and a NaN quantity stays NaN.
#[test]
fn a_combo_leg_trades_its_ratio_times_the_combo_qty_on_the_combo_side_times_its_sign() {
    let leg = |ratio| OrderComboLeg { symbol: "A".into(), ratio, limit: None };
    for (ratio, combo_side, side, qty) in [
        (2, 1, 1, 3.0),
        (2, -1, -1, 3.0),
        (-3, 1, -1, 4.5),
        (-3, -1, 1, 4.5),
        // a side's magnitude is not its sign's business: only ±1 is legal, and a wider one still flips by sign
        (1, 5, 1, 1.5),
        (-1, -5, 1, 1.5),
        (0, 1, 0, 0.0),
        (1, 0, 0, 1.5),
        // the ratio's magnitude is exact, even past `i32::MAX`'s
        (i32::MIN, 1, -1, 2_147_483_648.0 * 1.5),
    ] {
        assert_eq!(leg(ratio).side(combo_side), side, "ratio {ratio}, side {combo_side}");
        assert_eq!(leg(ratio).qty(1.5).to_bits(), f64::to_bits(qty), "ratio {ratio}");
    }
    assert!(leg(-2).qty(f64::NAN).is_nan());
    // `|ratio| × qty` is bit for bit the `qty × |ratio|` some callers spelled, on a product that rounds too
    assert_eq!(leg(-3).qty(0.1).to_bits(), f64::to_bits(0.1 * 3.0));
}

#[test]
fn combo_cross_buy_fills_at_or_below_limit() {
    let legs = [(1, 50.0), (-1, 30.0)]; // net = +20
    assert_eq!(combo_net_cross(1, 20.0, &legs), Some(20.0)); // exactly at the limit
    assert_eq!(combo_net_cross(1, 25.0, &legs), Some(20.0)); // better than the limit
    assert_eq!(combo_net_cross(1, 19.0, &legs), None); // too expensive
}

#[test]
fn combo_cross_sell_fills_at_or_above_limit() {
    let legs = [(1, 50.0), (-1, 30.0)]; // net = +20
    assert_eq!(combo_net_cross(-1, 20.0, &legs), Some(20.0)); // exactly at the limit
    assert_eq!(combo_net_cross(-1, 15.0, &legs), Some(20.0)); // better than the limit
    assert_eq!(combo_net_cross(-1, 25.0, &legs), None); // not enough credit
}

#[test]
fn combo_cross_handles_credit_negative_nets() {
    // A CREDIT structure: net is NEGATIVE on both sides of the law — nothing clamps to >= 0.
    let legs = [(-1, 50.0), (1, 30.0)]; // net = -20
    assert!(combo_net(&legs) < 0.0);
    // buying a credit combo at a -10 limit: -20 <= -10 => fills
    assert_eq!(combo_net_cross(1, -10.0, &legs), Some(-20.0));
    // ...but not at -30 (we'd need net <= -30)
    assert_eq!(combo_net_cross(1, -30.0, &legs), None);
    // selling it: net >= limit
    assert_eq!(combo_net_cross(-1, -30.0, &legs), Some(-20.0));
    assert_eq!(combo_net_cross(-1, -10.0, &legs), None);
    // a zero net crosses a zero limit from BOTH sides
    assert_eq!(combo_net_cross(1, 0.0, &[(1, 5.0), (-1, 5.0)]), Some(0.0));
    assert_eq!(combo_net_cross(-1, 0.0, &[(1, 5.0), (-1, 5.0)]), Some(0.0));
}

#[test]
fn combo_cross_never_fills_on_a_zero_side_or_nan() {
    // REGRESSION: `side >= 0` treated 0 (the i32 default, e.g. a garbage/partial spec) as a
    // BUY and could report a crossing. ±1 is the workspace-wide law; anything else = no fill.
    let legs = [(1, 50.0), (-1, 30.0)]; // net = +20, crosses a buy limit of 25
    assert_eq!(combo_net_cross(1, 25.0, &legs), Some(20.0), "sanity: +1 does cross");
    assert_eq!(combo_net_cross(0, 25.0, &legs), None, "side 0 is NOT a buy");
    assert_eq!(combo_net_cross(0, -25.0, &legs), None);
    // NaN anywhere => both comparisons false => no fill (the safe verdict)
    assert_eq!(combo_net_cross(1, f64::NAN, &legs), None);
    assert_eq!(combo_net_cross(-1, f64::NAN, &legs), None);
    assert_eq!(combo_net_cross(1, 25.0, &[(1, f64::NAN), (-1, 30.0)]), None);
}

#[test]
fn combo_net_fold_is_left_to_right_in_leg_order() {
    // The doc says the naive left-to-right fold IN LEG ORDER is part of the contract. Pin it
    // with values whose sum is association-sensitive: (a+b)+c != a+(b+c) in f64.
    let a = 1e16_f64;
    let legs = [(1, a), (1, 1.0), (-1, a)];
    // left-to-right: ((0 + 1e16) + 1) - 1e16 == 0.0 (the 1 is lost to rounding)
    assert_eq!(combo_net(&legs), 0.0);
    // a reordered fold would give 1.0 — proving the order is observable, not cosmetic
    let reordered = [(1, a), (-1, a), (1, 1.0)];
    assert_eq!(combo_net(&reordered), 1.0);
    assert_ne!(
        combo_net(&legs).to_bits(),
        combo_net(&reordered).to_bits(),
        "leg order must NOT be normalized away"
    );
}

#[test]
fn combo_net_from_legs_picks_ask_for_bought_legs_and_bid_for_sold() {
    // Bridges OrderCombo.legs -> combo_net, deciding the book side ONCE.
    let legs = call_spread().legs; // +1 100k call, -1 120k call
    let quote = |_symbol: Symbol, want_ask: bool| if want_ask { 0.030 } else { 0.010 };
    // BUYING the spread: pay the ASK on the +1 leg, receive the BID on the -1 leg.
    assert_eq!(combo_net_from_legs(1, &legs, quote), 0.030 - 0.010);
    // SELLING it flips both sides: receive the BID on the +1 leg, pay the ASK on the -1.
    assert_eq!(combo_net_from_legs(-1, &legs, quote), 0.010 - 0.030);
    // and it agrees with combo_net fed the same per-leg prices, in the same leg order
    assert_eq!(combo_net_from_legs(1, &legs, quote), combo_net(&[(1, 0.030), (-1, 0.010)]));
}

#[test]
fn combo_spec_rejects_degenerate_specs() {
    // REGRESSION (the leg-count invariant): a 0-leg spec used to lower to an ordinary-looking
    // NON-combo OrderRequest (empty `combo_legs` IS the "not a combo" sentinel) on an EMPTY
    // symbol at a NEGATIVE price. Both build_combo and Deserialize must refuse it.
    let mut zero = call_spread();
    zero.legs.clear();
    zero.net_limit = Some(-5.0);
    assert_eq!(zero.validate(), Err(ComboError::TooFewLegs { legs: 0 }));
    assert_eq!(build_combo(&zero, key("K")), Err(ComboError::TooFewLegs { legs: 0 }));

    let mut one = call_spread();
    one.legs.truncate(1);
    assert_eq!(build_combo(&one, key("K")), Err(ComboError::TooFewLegs { legs: 1 }));

    let mut zero_ratio = call_spread();
    zero_ratio.legs[1].ratio = 0;
    assert_eq!(build_combo(&zero_ratio, key("K")), Err(ComboError::ZeroRatio { leg: 1 }));

    let mut empty_symbol = call_spread();
    empty_symbol.legs[0].symbol = "".into();
    assert_eq!(build_combo(&empty_symbol, key("K")), Err(ComboError::EmptyLegSymbol { leg: 0 }));

    for bad in [0, 2, -3] {
        let mut s = call_spread();
        s.side = bad;
        assert_eq!(build_combo(&s, key("K")), Err(ComboError::InvalidSide { side: bad }));
    }

    for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        let mut s = call_spread();
        s.qty = bad;
        assert_matches!(build_combo(&s, key("K")), Err(ComboError::InvalidQuantity { .. }));
    }

    let mut nan_limit = call_spread();
    nan_limit.net_limit = Some(f64::NAN);
    assert_matches!(build_combo(&nan_limit, key("K")), Err(ComboError::NonFiniteNetLimit { .. }));

    // ...while the legal shapes still build, including a CREDIT and a MARKET combo
    assert!(call_spread().validate().is_ok());
    let mut credit = call_spread();
    credit.side = -1;
    credit.net_limit = Some(-0.0125);
    assert_eq!(build_combo(&credit, key("K")).unwrap().price, Some(-0.0125));
    let mut mkt = call_spread();
    mkt.net_limit = None;
    assert!(build_combo(&mkt, key("K")).is_ok());
}

#[test]
fn combo_spec_deserialize_enforces_the_invariants() {
    // A REPLAYED journal record / wire body cannot smuggle an invalid spec past the gate.
    let js = r#"{"venue":"deribit","side":1,"qty":2.0,"legs":[],"net_limit":-5.0}"#;
    let err = serde_json::from_str::<OrderCombo>(js).unwrap_err().to_string();
    assert!(err.contains("2..=N legs"), "{err}");

    let one = r#"{"venue":"deribit","side":1,"qty":2.0,
            "legs":[{"symbol":"BTC-PERPETUAL","ratio":1}],"net_limit":1.0}"#;
    assert!(serde_json::from_str::<OrderCombo>(one).is_err());

    let side0 = r#"{"venue":"deribit","side":0,"qty":2.0,
            "legs":[{"symbol":"A","ratio":1},{"symbol":"B","ratio":-1}],"net_limit":1.0}"#;
    assert!(serde_json::from_str::<OrderCombo>(side0).is_err());

    // ...and a VALID one still decodes, with `time_in_force` ABSENT defaulting to Gtc
    // (the additive-field claim for OrderCombo itself).
    let ok = r#"{"venue":"deribit","side":-1,"qty":2.0,
            "legs":[{"symbol":"A","ratio":1},{"symbol":"B","ratio":-1}],"net_limit":-5.0}"#;
    let spec: OrderCombo = serde_json::from_str(ok).unwrap();
    assert_eq!(spec.time_in_force, TimeInForce::Gtc);
    assert_eq!(spec.net_limit, Some(-5.0), "credit net survives deserialize unclamped");
    assert_eq!(spec.legs.len(), 2);
}

// ---- wave 6 of the order kinds: a combo priced by its legs, its account, an option exercise ----

/// `call_spread` priced by its legs: buy the 100k call at 0.03 or less, sell the 120k at 0.01 or more.
fn leg_limited_spread() -> OrderCombo {
    let mut spec = call_spread();
    spec.net_limit = None;
    spec.legs[0].limit = Some(0.03);
    spec.legs[1].limit = Some(0.01);
    spec
}

/// A combo that states no leg limit and no account writes no key for either: every spec, request and
/// journal record written before the two fields keeps its bytes, and the old bytes read back as `None`.
#[test]
fn a_combo_without_leg_limits_or_an_account_keeps_its_bytes() {
    crate::test_support::in_table(|| {
        let legs = serde_json::to_string(&call_spread().legs).unwrap();
        assert_eq!(
            legs,
            r#"[{"symbol":"BTC-27MAR26-100000-C","ratio":1},{"symbol":"BTC-27MAR26-120000-C","ratio":-1}]"#
        );
        let spec = serde_json::to_string(&call_spread()).unwrap();
        assert!(!spec.contains("account") && !spec.contains("order_client_id"), "{spec}");
        let req = serde_json::to_string(&build_combo(&call_spread(), key("K")).unwrap()).unwrap();
        assert!(!req.contains(r#""limit":"#) && !req.contains("account"), "{req}");
        let old = r#"{"venue":"deribit","side":1,"qty":2.0,
            "legs":[{"symbol":"A","ratio":1},{"symbol":"B","ratio":-1}],"net_limit":1.0}"#;
        let spec: OrderCombo = serde_json::from_str(old).unwrap();
        assert!(spec.account.is_none() && spec.legs.iter().all(|l| l.limit.is_none()));
        assert_eq!(spec.order_client_id, None, "an old spec names no id: the runtime mints one");
    })
}

/// A combo its sender named an id for carries it under its own key, and reads it back.
#[test]
fn a_combo_carries_the_id_its_sender_minted() {
    crate::test_support::in_table(|| {
        let named = OrderCombo { order_client_id: Some(key("c1combo")), ..call_spread() };
        let bytes = serde_json::to_string(&named).unwrap();
        assert!(bytes.ends_with(r#","order_client_id":"c1combo"}"#), "{bytes}");
        assert_eq!(serde_json::from_str::<OrderCombo>(&bytes).unwrap(), named);
    })
}

/// A combo priced by its legs lowers to a `Limit` with NO price (its limits ride on the legs), so a
/// reader that knows only the net refuses it rather than sending it at market; it round-trips.
#[test]
fn a_combo_priced_by_its_legs_is_a_limit_with_no_net() {
    crate::test_support::in_table(|| {
        let spec = leg_limited_spread();
        assert_eq!(spec.validate(), Ok(()));
        let req = build_combo(&spec, key("K")).unwrap();
        assert_eq!(req.order_type, OrderType::Limit);
        assert_eq!(req.price, None);
        assert_eq!(req.combo_legs[0].limit, Some(0.03));
        assert_eq!(req.combo_legs[1].limit, Some(0.01));
        let js = serde_json::to_string(&spec).unwrap();
        assert!(js.contains(r#""ratio":1,"limit":0.03}"#), "{js}");
        assert_eq!(serde_json::from_str::<OrderCombo>(&js).unwrap(), spec);
        let back: OrderRequest =
            serde_json::from_str(&serde_json::to_string(&req).unwrap()).unwrap();
        assert_eq!(back, req);
    })
}

/// The leg-limit terms, refused in words by `validate`, `build_combo` and `Deserialize` alike.
#[test]
fn a_leg_limit_combo_refuses_a_net_a_missing_leg_or_a_non_finite_limit() {
    let mut both = leg_limited_spread();
    both.net_limit = Some(0.02);
    assert_eq!(build_combo(&both, key("K")), Err(ComboError::NetAndLegLimits));
    let mut one = leg_limited_spread();
    one.legs[1].limit = None;
    assert_eq!(build_combo(&one, key("K")), Err(ComboError::MissingLegLimit { leg: 1 }));
    let mut nan = leg_limited_spread();
    nan.legs[0].limit = Some(f64::NAN);
    assert_matches!(build_combo(&nan, key("K")), Err(ComboError::NonFiniteLegLimit { leg: 0, .. }));
    let half = r#"{"venue":"deribit","side":1,"qty":2.0,
            "legs":[{"symbol":"A","ratio":1,"limit":1.0},{"symbol":"B","ratio":-1}]}"#;
    let err = serde_json::from_str::<OrderCombo>(half).unwrap_err().to_string();
    assert!(err.contains("every leg states one or none does"), "{err}");
}

/// One instrument in two legs is refused in words by `validate`, `build_combo` and `Deserialize`
/// alike: the simulator and the paper book read the same rule.
#[test]
fn a_combo_refuses_a_repeated_leg_instrument() {
    let mut twice = call_spread();
    twice.legs[1].symbol = twice.legs[0].symbol;
    let err = build_combo(&twice, key("K")).unwrap_err();
    assert_eq!(err, ComboError::RepeatedLegSymbol { symbol: "BTC-27MAR26-100000-C".into() });
    assert!(err.to_string().contains("BTC-27MAR26-100000-C twice"), "{err}");
    let twice = r#"{"venue":"deribit","side":1,"qty":2.0,
            "legs":[{"symbol":"A","ratio":1},{"symbol":"A","ratio":-1}]}"#;
    let err = serde_json::from_str::<OrderCombo>(twice).unwrap_err().to_string();
    assert!(err.contains("A twice"), "{err}");
}

/// Any lifetime is the order's (a venue may take an IOC, FOK or GTD combo, deribit does), so
/// `validate`, `build_combo` and `Deserialize` take it; only the two books' rule refuses all but GTC.
#[test]
fn a_combo_takes_every_lifetime_and_only_the_books_rule_refuses_all_but_gtc() {
    assert_eq!(call_spread().book_lifetime_refusal(), None, "a GTC combo rests on either book");
    for tif in [TimeInForce::Ioc, TimeInForce::Fok, TimeInForce::Day, TimeInForce::Gtd] {
        let mut s = call_spread();
        s.time_in_force = tif;
        assert_eq!(
            build_combo(&s, key("K")).unwrap().time_in_force,
            tif,
            "the order keeps {tif:?}"
        );
        let err = s.book_lifetime_refusal().expect("refused by the books");
        assert_eq!(err, ComboError::NotGtc { tif });
        assert!(err.to_string().starts_with("a combo rests as a GTC order, not a"), "{err}");
    }
    let ioc = r#"{"venue":"deribit","side":1,"qty":2.0,
            "legs":[{"symbol":"A","ratio":1},{"symbol":"B","ratio":-1}],"time_in_force":"IOC"}"#;
    let spec: OrderCombo = serde_json::from_str(ioc).unwrap();
    assert_eq!(spec.time_in_force, TimeInForce::Ioc);
}

/// The shared per-leg law: every leg crosses its own limit at its own side of the touch, or nothing
/// fills; a bought leg reads the ask, a sold leg the bid, and selling the combo flips both.
#[test]
fn the_leg_cross_law_is_all_or_nothing_at_each_legs_own_side() {
    let legs = leg_limited_spread().legs; // +1 100k call at <= 0.03, -1 120k call at >= 0.01
    let book = |ask_a: f64, bid_b: f64| {
        move |symbol: Symbol, want_ask: bool| match (symbol.as_str(), want_ask) {
            ("BTC-27MAR26-100000-C", true) => ask_a,
            ("BTC-27MAR26-120000-C", false) => bid_b,
            _ => f64::NAN,
        }
    };
    assert_eq!(combo_legs_cross(1, &legs, book(0.03, 0.01)), Some(vec![0.03, 0.01]), "at both");
    assert_eq!(combo_legs_cross(1, &legs, book(0.02, 0.015)), Some(vec![0.02, 0.015]), "better");
    assert_eq!(combo_legs_cross(1, &legs, book(0.031, 0.02)), None, "one leg short: nothing");
    assert_eq!(combo_legs_cross(1, &legs, book(0.02, 0.009)), None, "the other leg short");
    // selling the combo sells the first leg (its bid >= 0.03) and buys the second (its ask <= 0.01)
    let flipped = |symbol: Symbol, want_ask: bool| match (symbol.as_str(), want_ask) {
        ("BTC-27MAR26-100000-C", false) => 0.04,
        ("BTC-27MAR26-120000-C", true) => 0.005,
        _ => f64::NAN,
    };
    assert_eq!(combo_legs_cross(-1, &legs, flipped), Some(vec![0.04, 0.005]));
    assert_eq!(combo_legs_cross(0, &legs, book(0.02, 0.02)), None, "side 0 is not a buy");
    assert_eq!(combo_legs_cross(1, &legs, book(f64::NAN, 0.02)), None, "no price, no fill");
    assert_eq!(combo_legs_cross(1, &legs, book(0.02, f64::INFINITY)), None, "an infinite bid");
    assert_eq!(combo_legs_cross(1, &call_spread().legs, book(0.0, 1.0)), None, "no leg limits");
    assert_eq!(combo_legs_cross(1, &[], book(0.0, 1.0)), None, "no legs");
}

/// A combo names its account on the one request it is, `Some(Default)` included (a NAME, which
/// routes differently from `None` on a venue that runs two engines), and round-trips with it.
#[test]
fn build_combo_carries_the_account() {
    use crate::accounts::account_keys::AccountLabel;
    for account in [AccountLabel::parse("PERP").unwrap(), AccountLabel::Default] {
        let mut spec = call_spread();
        spec.account = Some(account);
        assert_eq!(build_combo(&spec, key("K")).unwrap().account, Some(account));
        let js = serde_json::to_string(&spec).unwrap();
        assert_eq!(serde_json::from_str::<OrderCombo>(&js).unwrap(), spec, "{js}");
    }
}

/// An exercise names its option and a quantity above zero, keeps its bytes without an account, and
/// refuses a key it does not know (a later term is never dropped).
#[test]
fn an_exercise_names_its_option_and_a_quantity_above_zero() {
    let spec = ExerciseSpec {
        venue: crate::Venue::Ibkr,
        symbol: "AAPL 20261218C200".into(),
        qty: 2.0,
        account: None,
    };
    assert_eq!(spec.validate(), Ok(()));
    let js = serde_json::to_string(&spec).unwrap();
    assert_eq!(js, r#"{"venue":"ibkr","symbol":"AAPL 20261218C200","qty":2.0}"#);
    assert_eq!(serde_json::from_str::<ExerciseSpec>(&js).unwrap(), spec);
    let later = r#"{"venue":"ibkr","symbol":"AAPL 20261218C200","qty":2.0,"lapse":true}"#;
    assert!(serde_json::from_str::<ExerciseSpec>(later).is_err(), "an unknown term is refused");
    let unnamed = ExerciseSpec { symbol: Default::default(), ..spec.clone() };
    assert_eq!(unnamed.validate(), Err(RefusalOrderExercise::NoOption));
    for qty in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        let bad = ExerciseSpec { qty, ..spec.clone() };
        match bad.validate() {
            Err(RefusalOrderExercise::BadQuantity { qty: said, symbol }) => {
                assert_eq!(said.to_bits(), qty.to_bits(), "{qty}");
                assert_eq!(symbol, spec.symbol, "{qty}");
            }
            other => panic!("{qty}: a quantity refusal, not {other:?}"),
        }
    }
}

/// Every [`RefusalOrderExercise`] variant, at edge values, renders back to the words its `String` refusal wrote
/// (`checked_error()`: `render(error) == reason`).
#[test]
fn every_exercise_refusal_renders_back_to_its_words() {
    let mut all = vec![RefusalOrderExercise::NoOption];
    for qty in [0.0, -0.0, -1.0, 1e300, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        for symbol in ["AAPL 20261218C200", "", "ОПЦИОН-1"] {
            let symbol = symbol.into();
            all.push(RefusalOrderExercise::BadQuantity { qty, symbol });
            assert_eq!(
                RefusalOrderExercise::BadQuantity { qty, symbol }.to_string(),
                format!(
                    "an exercise of {qty} contracts of {symbol}: the quantity is not a finite number above zero"
                ),
            );
        }
    }
    for venue in [crate::Venue::Binance, crate::Venue::Ibkr] {
        all.push(RefusalOrderExercise::NoRosterVenue { venue });
    }
    assert_eq!(
        RefusalOrderExercise::NoOption.to_string(),
        "an exercise names the option it exercises; this one names none"
    );
    for refusal in all {
        assert!(refusal.checked_error().is_some(), "{refusal:?} renders back to {refusal}");
    }
}

/// Every [`ComboError`] variant, at edge values, renders back to its own words from its id and params alone
/// (`checked_error()`: `render(error) == reason`), and every id is built here.
#[test]
fn every_combo_error_renders_back_to_its_words() {
    use ComboError as E;
    let floats = [0.0, -0.0, -1.0, 1e300, f64::NAN, f64::INFINITY, f64::NEG_INFINITY];
    let mut all = vec![E::NetAndLegLimits];
    for leg in [0, 1, usize::MAX] {
        all.extend([
            E::TooFewLegs { legs: leg },
            E::ZeroRatio { leg },
            E::EmptyLegSymbol { leg },
            E::MissingLegLimit { leg },
        ]);
        all.extend(floats.map(|limit| E::NonFiniteLegLimit { leg, limit }));
    }
    for x in floats {
        all.extend([E::InvalidQuantity { qty: x }, E::NonFiniteNetLimit { net_limit: x }]);
    }
    all.extend([0, -1, i32::MIN, i32::MAX].map(|side| E::InvalidSide { side }));
    all.extend(["BTC-PERP", "ÄÖ 1"].map(|s| E::RepeatedLegSymbol { symbol: s.into() }));
    all.extend(TimeInForce::ALL.iter().map(|&tif| E::NotGtc { tif }));
    let mut built = std::collections::BTreeSet::new();
    for error in &all {
        assert!(error.checked_error().is_some(), "{error:?} does not render back to {error}");
        built.insert(error.id().word());
    }
    let every: std::collections::BTreeSet<&str> = ComboErrorId::WORDS.iter().copied().collect();
    assert_eq!(built, every, "every variant is built above");
}
