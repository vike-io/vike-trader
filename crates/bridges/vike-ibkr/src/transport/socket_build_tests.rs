//! What the socket transport writes: the contract and the `ibapi::Order` built for every kind and attribute (`build_contract`, `build_order`).

use super::{build_contract, build_order, order_type_code};
use crate::instrument::contract::parse_simplified;
use ibapi::contracts::{Expiry, SecurityType};
use std::assert_matches;
use vike_order_sessions::test_support::{key, table};

/// THE WIRE ASSERTION, made on the CONSTRUCTED `ibapi::Contract` rather than on any string:
/// this is the exact value `IbkrTransportSocket::place_order` hands the `ibapi` client, so what it
/// says here is what IBKR is asked to trade.
///
/// ⚠ Before 2026-09-16 the first case below produced `SecurityType::Stock` with an EMPTY
/// `last_trade_date_or_contract_month`, because `parse_simplified` defaulted every
/// unrecognised canonical to equity. A real E-mini order went out as a stock order.
#[test]
fn a_futures_canonical_reaches_the_wire_as_a_futures_contract() {
    let c = build_contract(&parse_simplified("ES.GLOBEX.USD.FUT.20251219").unwrap());
    assert_eq!(c.security_type, Some(SecurityType::Future));
    assert_eq!(c.symbol.as_str(), "ES");
    assert_eq!(c.exchange.as_str(), "GLOBEX");
    assert_eq!(c.currency.as_str(), "USD");
    assert_eq!(c.last_trade_date_or_contract_month, Some(day("20251219")));
    assert_eq!(c.multiplier, None, "no multiplier claimed → IBKR resolves the listed one");

    let m = build_contract(&parse_simplified("ES.GLOBEX.USD.FUT.202512.50").unwrap());
    assert_eq!(m.last_trade_date_or_contract_month, Some(day("202512")));
    assert_eq!(m.multiplier, Some(50.0));
}

/// A `YYYYMMDD`/`YYYYMM` as ibapi's typed expiry: `Expiry::Date`/`Expiry::Month`, written back as the same text.
fn day(text: &str) -> Expiry {
    let expiry: Expiry = text.parse().unwrap();
    assert_eq!(expiry.to_string(), text, "the typed expiry writes the text it was read from");
    expiry
}

#[test]
fn a_claimed_option_reaches_the_wire_with_its_strike_and_right() {
    let c = build_contract(&parse_simplified("SPY.SMART.USD.OPT.20251219.500.C").unwrap());
    assert_eq!(c.security_type, Some(SecurityType::Option));
    assert_eq!(c.last_trade_date_or_contract_month, Some(day("20251219")));
    assert_eq!(c.strike, Some(500.0));
    assert_matches!(c.right, Some(ibapi::contracts::OptionRight::Call));
}

/// The equity and forex canonicals this tree actually starts, unchanged on the wire.
#[test]
fn the_equity_and_forex_canonicals_are_unchanged_on_the_wire() {
    let a = build_contract(&parse_simplified("AAPL.SMART.USD").unwrap());
    assert_eq!(a.security_type, Some(SecurityType::Stock));
    assert_eq!(a.symbol.as_str(), "AAPL");
    assert_eq!(a.exchange.as_str(), "SMART");
    assert_eq!(a.currency.as_str(), "USD");
    assert_eq!(a.last_trade_date_or_contract_month, None);
    assert_eq!(a.strike, None);
    assert!(a.right.is_none());
    assert_eq!(a.multiplier, None);
    assert_eq!(a.contract_id, 0);

    let f = build_contract(&parse_simplified("EUR.USD.IDEALPRO").unwrap());
    assert_eq!(f.security_type, Some(SecurityType::ForexPair));
    assert_eq!(f.symbol.as_str(), "EUR");
    assert_eq!(f.exchange.as_str(), "IDEALPRO");
    assert_eq!(f.currency.as_str(), "USD");
}

/// **The order carries the configured account** (decision 0140 safety review): on a login that
/// manages several accounts, an order with no account goes to the login's default one while
/// reconcile reads `config.account` only. The built order — what `place_order` hands ibapi — names
/// it, trimmed; an unset account leaves it blank (the login's default, as before).
#[test]
fn the_built_order_carries_the_configured_account() {
    let spec = crate::execution::order::IbkrOrderSpec {
        action: crate::execution::order::IbkrSide::Buy,
        total_qty: 1.0,
        order_type: "LMT",
        lmt_price: Some(1.0),
        aux_price: None,
        tif: crate::execution::order::IbkrTif::Day,
        order_ref: "order-client-id-1".to_string(),
        display_size: None,
        lmt_price_offset: None,
        activation: None,
        ..Default::default()
    };
    assert_eq!(build_order(&spec, "DU1234567", false).account, "DU1234567");
    assert_eq!(build_order(&spec, " DU1234567 ", false).account, "DU1234567");
    assert_eq!(build_order(&spec, "", false).account, "");
    assert_eq!(build_order(&spec, "DU1234567", false).order_ref, "order-client-id-1");
}

/// **A stop-limit reaches the wire as `STP LMT`** with the limit as `lmtPrice` and the trigger as `auxPrice`
/// (TWS's `Order` fields, which `place_order` hands ibapi as built here).
#[test]
fn a_stop_limit_is_built_with_its_limit_and_its_trigger() {
    let spec = crate::execution::order::IbkrOrderSpec {
        action: crate::execution::order::IbkrSide::Sell,
        total_qty: 2.0,
        order_type: "STP LMT",
        lmt_price: Some(179.5),
        aux_price: Some(180.0),
        tif: crate::execution::order::IbkrTif::Gtc,
        order_ref: "order-client-id-sl".to_string(),
        display_size: None,
        lmt_price_offset: None,
        activation: None,
        ..Default::default()
    };
    let order = build_order(&spec, "DU1234567", false);
    assert_eq!(order_type_code(order.order_type.as_ref()), "STP LMT");
    assert_eq!(order.limit_price, Some(179.5), "lmtPrice is the limit");
    assert_eq!(order.aux_price, Some(180.0), "auxPrice is the trigger");
    assert_eq!(order.tif, ibapi::orders::TimeInForce::GoodTillCanceled);
    assert!(!order.outside_rth && !order.include_overnight);
    assert_eq!(order.display_size, ibapi::orders::Order::default().display_size);
}

/// **The wave-2 kinds reach the wire as `map_order_request` built them**: a real request through the mapper and
/// `build_order` (what `place_order` hands ibapi) gives `MIT`/`LIT` with the trigger as `auxPrice`, `MTL`
/// unpriced, a market-on-open as `MKT` with TIF `OPG` (ibapi's `OnOpen`), a limit-on-close as `LOC` sent DAY,
/// and an iceberg's `displaySize`.
#[test]
fn the_wave_two_kinds_are_built_as_mapped() {
    use ibapi::orders::TimeInForce as IbapiTimeInForce;
    use vike_model::{OrderRequest, OrderType, TimeInForce};
    let c = parse_simplified("AAPL.SMART.USD").unwrap();
    let built = |r: OrderRequest| {
        build_order(
            &crate::execution::order::map_order_request(&r, r.order_client_id, &table(), &c, 1)
                .unwrap(),
            "DU1234567",
            false,
        )
    };
    let base = OrderRequest {
        order_client_id: key("w2"),
        symbol: "AAPL.SMART.USD".into(),
        side: 1,
        qty: 5.0,
        ..Default::default()
    };
    let mit = built(OrderRequest {
        order_type: OrderType::TakeProfit,
        trigger_price: Some(180.0),
        ..base.clone()
    });
    assert_eq!(
        (order_type_code(mit.order_type.as_ref()), mit.limit_price, mit.aux_price),
        ("MIT", None, Some(180.0))
    );
    let lit = built(OrderRequest {
        order_type: OrderType::TakeProfit,
        price: Some(181.0),
        trigger_price: Some(180.0),
        ..base.clone()
    });
    assert_eq!(
        (order_type_code(lit.order_type.as_ref()), lit.limit_price, lit.aux_price),
        ("LIT", Some(181.0), Some(180.0))
    );
    let mtl = built(OrderRequest { order_type: OrderType::MarketToLimit, ..base.clone() });
    assert_eq!(
        (order_type_code(mtl.order_type.as_ref()), mtl.limit_price, mtl.aux_price),
        ("MTL", None, None)
    );
    let moo = built(OrderRequest { time_in_force: TimeInForce::AtOpen, ..base.clone() });
    assert_eq!(
        (order_type_code(moo.order_type.as_ref()), &moo.tif),
        ("MKT", &IbapiTimeInForce::OnOpen)
    );
    let loc = built(OrderRequest {
        order_type: OrderType::Limit,
        price: Some(150.0),
        time_in_force: TimeInForce::AtClose,
        ..base.clone()
    });
    assert_eq!(
        (order_type_code(loc.order_type.as_ref()), loc.limit_price, &loc.tif),
        ("LOC", Some(150.0), &IbapiTimeInForce::Day)
    );
    let iceberg = built(OrderRequest {
        order_type: OrderType::Limit,
        price: Some(150.0),
        display_quantity: Some(1.0),
        ..base
    });
    assert_eq!(
        (order_type_code(iceberg.order_type.as_ref()), iceberg.display_size),
        ("LMT", Some(1))
    );
}

/// **The trailing kind reaches the wire as mapped**: a `trailing` is `TRAIL` with the trail as `auxPrice` and nothing
/// else priced, no `trailStopPrice` and no condition (a `trailing_limit` and an activation are refused by the mapper;
/// the price condition an activation would be is `place_order`'s, `socket_tests.rs`).
#[test]
fn the_trailing_kind_is_built_as_mapped() {
    use vike_model::{OrderRequest, OrderType};
    let c = parse_simplified("AAPL.SMART.USD").unwrap();
    let r = OrderRequest {
        order_client_id: key("w3"),
        symbol: "AAPL.SMART.USD".into(),
        side: -1,
        qty: 5.0,
        trail: Some(2.5),
        order_type: OrderType::Trailing,
        ..Default::default()
    };
    let trail = build_order(
        &crate::execution::order::map_order_request(&r, r.order_client_id, &table(), &c, 1)
            .unwrap(),
        "DU1234567",
        false,
    );
    assert_eq!(
        (
            order_type_code(trail.order_type.as_ref()),
            trail.limit_price,
            trail.aux_price,
            trail.limit_price_offset
        ),
        ("TRAIL", None, Some(2.5), None)
    );
    assert_eq!(trail.trail_stop_price, None);
    assert_eq!(trail.trailing_percent, None);
    assert!(trail.conditions.is_empty());
    assert_eq!(trail.tif, ibapi::orders::TimeInForce::GoodTillCanceled);
}

/// **The mid peg reaches the wire as mapped**: `PEG MID` carries the offset (IB's sign) as `auxPrice` and nothing else,
/// no `lmtPrice`, not `notHeld` (the other anchors are refused by the mapper).
#[test]
fn the_mid_peg_is_built_as_mapped() {
    use vike_model::{OrderPeg, OrderPegAnchor, OrderRequest, OrderType};
    let c = parse_simplified("AAPL.SMART.USD").unwrap();
    let r = OrderRequest {
        order_client_id: key("w5"),
        symbol: "AAPL.SMART.USD".into(),
        side: 1,
        qty: 5.0,
        order_type: OrderType::Pegged,
        peg: Some(OrderPeg { anchor: OrderPegAnchor::Mid, offset: 0.02 }),
        ..Default::default()
    };
    let order = build_order(
        &crate::execution::order::map_order_request(&r, r.order_client_id, &table(), &c, 1)
            .unwrap(),
        "DU1234567",
        false,
    );
    assert_eq!(
        (order_type_code(order.order_type.as_ref()), order.limit_price, order.aux_price),
        ("PEG MID", None, Some(-0.02))
    );
    assert_eq!((order.compete_against_best_offset, order.not_held), (None, false));
}

/// **The attributes wave reaches the wire as mapped** (a real request through the mapper and `build_order`, what
/// `place_order` hands ibapi): `hidden`, `allOrNone`, `sweepToFill`, `discretionaryAmt` on the `LMT`; `TRAIL MIT`
/// with the trail as `auxPrice` (a `TRAIL LIT` is refused by the mapper); a percent trail as `trailingPercent`
/// with no `auxPrice`; the adjustable stop's `triggerPrice` and `adjusted*` fields on the `STP`; an opening `MTL` with
/// TIF `AUC`; a time release as `goodAfterTime`. A plain limit keeps every one of them at `Order::default`'s.
#[test]
fn the_attributes_wave_is_built_as_mapped() {
    use ibapi::orders::TimeInForce as IbapiTimeInForce;
    use vike_model::{
        OrderAttributes, OrderRelease, OrderRequest, OrderStopAdjust, OrderStopAdjustTo, OrderType,
        TimeInForce,
    };
    let c = parse_simplified("AAPL.SMART.USD").unwrap();
    let built = |r: OrderRequest| {
        build_order(
            &crate::execution::order::map_order_request(&r, r.order_client_id, &table(), &c, 1)
                .unwrap(),
            "DU1234567",
            false,
        )
    };
    let base = OrderRequest {
        order_client_id: key("at"),
        symbol: "AAPL.SMART.USD".into(),
        side: 1,
        qty: 5.0,
        order_type: OrderType::Limit,
        price: Some(150.0),
        ..Default::default()
    };
    let plain = built(base.clone());
    let default = ibapi::orders::Order::default();
    assert_eq!(
        (plain.hidden, plain.all_or_none, plain.sweep_to_fill, plain.discretionary_amt),
        (default.hidden, default.all_or_none, default.sweep_to_fill, default.discretionary_amt)
    );
    assert_eq!(
        (&plain.good_after_time, &plain.good_till_date, plain.trailing_percent),
        (&default.good_after_time, &default.good_till_date, default.trailing_percent)
    );
    assert_eq!(
        (&plain.adjusted_order_type, plain.trigger_price, plain.adjustable_trailing_unit),
        (&default.adjusted_order_type, default.trigger_price, default.adjustable_trailing_unit)
    );

    let attributed = built(OrderRequest {
        display_quantity: Some(0.0),
        attributes: Some(OrderAttributes {
            all_or_none: true,
            sweep_to_fill: true,
            discretionary_amount: Some(0.5),
        }),
        ..base.clone()
    });
    assert_eq!(
        (
            order_type_code(attributed.order_type.as_ref()),
            attributed.hidden,
            attributed.display_size,
            attributed.all_or_none,
            attributed.sweep_to_fill,
            attributed.discretionary_amt
        ),
        ("LMT", true, default.display_size, true, true, 0.5),
        "a hidden order keeps `Order::default`'s display size"
    );

    let trail = OrderRequest {
        order_type: OrderType::TrailingTakeProfit,
        price: None,
        trail: Some(2.5),
        ..base.clone()
    };
    let mit = built(trail.clone());
    assert_eq!(
        (
            order_type_code(mit.order_type.as_ref()),
            mit.limit_price,
            mit.aux_price,
            mit.limit_price_offset
        ),
        ("TRAIL MIT", None, Some(2.5), None)
    );
    let pct = built(OrderRequest { trail: None, trail_percent: Some(1.5), ..trail });
    assert_eq!(
        (order_type_code(pct.order_type.as_ref()), pct.aux_price, pct.trailing_percent),
        ("TRAIL MIT", None, Some(1.5))
    );
    for order in [&mit, &pct] {
        assert_eq!(order.trail_stop_price, None);
        assert!(order.conditions.is_empty());
    }

    let adjustable = built(OrderRequest {
        side: -1,
        order_type: OrderType::Stop,
        price: None,
        trigger_price: Some(180.0),
        adjust: Some(OrderStopAdjust {
            at: 200.0,
            to: OrderStopAdjustTo::Trailing { stop: 195.0, trail: None, trail_percent: Some(1.0) },
        }),
        ..base.clone()
    });
    assert_eq!(
        (
            order_type_code(adjustable.order_type.as_ref()),
            adjustable.aux_price,
            adjustable.trigger_price
        ),
        ("STP", Some(180.0), Some(200.0))
    );
    assert_eq!(
        (
            order_type_code(adjustable.adjusted_order_type.as_ref()),
            adjustable.adjusted_stop_price,
            adjustable.adjusted_stop_limit_price,
            adjustable.adjusted_trailing_amount,
            i32::from(adjustable.adjustable_trailing_unit)
        ),
        ("TRAIL", Some(195.0), None, Some(1.0), 100)
    );

    let auction = built(OrderRequest {
        order_type: OrderType::MarketToLimit,
        price: None,
        time_in_force: TimeInForce::AtOpen,
        ..base.clone()
    });
    assert_eq!(
        (order_type_code(auction.order_type.as_ref()), auction.limit_price, &auction.tif),
        ("MTL", None, &IbapiTimeInForce::Auction)
    );

    let released = built(OrderRequest {
        release: Some(OrderRelease { at: 1_794_234_600_000, price: None }),
        ..base
    });
    assert_eq!(
        (released.good_after_time.as_str(), &released.tif),
        ("20261109-14:30:00", &IbapiTimeInForce::GoodTillCanceled)
    );
}

/// **A GTD order carries its date** (`goodTillDate`, `crate::execution::order::ibkr_utc`'s spelling) beside TIF `GTD`; `tif`
/// reads the spec's word, so this holds as soon as the `venue_time_in_force` row maps `GTD`.
#[test]
fn a_good_till_date_rides_the_gtd_order() {
    let spec = crate::execution::order::IbkrOrderSpec {
        action: crate::execution::order::IbkrSide::Buy,
        total_qty: 1.0,
        order_type: "LMT",
        lmt_price: Some(150.0),
        tif: crate::execution::order::IbkrTif::Gtd,
        order_ref: "gtd".into(),
        good_till_date: Some(crate::execution::order::ibkr_utc(1_794_234_600_000)),
        ..Default::default()
    };
    let order = build_order(&spec, "DU1234567", false);
    assert_eq!(order.tif, ibapi::orders::TimeInForce::GoodTillDate);
    assert_eq!(order.good_till_date, "20261109-14:30:00");
}

/// **The side and the lifetime reach `ibapi` as themselves**: a request's buy is `Action::Buy` and its sell
/// `Action::Sell` through `map_order_request` and `build_order`, the extended-hours switch on or off, and each of the
/// bridge's lifetimes is its own ibapi time in force, none a stand-in. Both used to be words read back here: every side
/// word but exactly `BUY` went out as SELL, every lifetime word the socket did not list as DAY.
#[test]
fn the_side_and_the_lifetime_reach_ibapi_as_themselves() {
    use crate::execution::order::{IbkrOrderSpec, IbkrTif, map_order_request};
    use ibapi::orders::{Action, TimeInForce as IbTif};
    use vike_model::{OrderRequest, OrderType};
    let c = parse_simplified("AAPL.SMART.USD").unwrap();
    for (side, want) in [(1, Action::Buy), (-1, Action::Sell)] {
        let r = OrderRequest {
            order_client_id: key("side"),
            symbol: "AAPL.SMART.USD".into(),
            side,
            qty: 5.0,
            order_type: OrderType::Limit,
            price: Some(150.0),
            ..Default::default()
        };
        let spec = map_order_request(&r, r.order_client_id, &table(), &c, 1).unwrap();
        for flagged in [false, true] {
            assert_eq!(build_order(&spec, "DU1234567", flagged).action, want, "side {side}");
        }
    }
    for (tif, want) in [
        (IbkrTif::Gtc, IbTif::GoodTillCanceled),
        (IbkrTif::Day, IbTif::Day),
        (IbkrTif::Ioc, IbTif::ImmediateOrCancel),
        (IbkrTif::Fok, IbTif::FillOrKill),
        (IbkrTif::Gtd, IbTif::GoodTillDate),
        (IbkrTif::Opg, IbTif::OnOpen),
        (IbkrTif::Auc, IbTif::Auction),
    ] {
        let spec = IbkrOrderSpec { tif, order_type: "LMT", ..Default::default() };
        assert_eq!(build_order(&spec, "", false).tif, want, "{tif:?}");
    }
}
