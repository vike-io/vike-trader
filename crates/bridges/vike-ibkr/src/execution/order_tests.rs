//! `map_order_request` and the IB order-status words, against the fixture table: every kind, lifetime and attribute an order can carry, and every refusal.

use super::*;
use crate::instrument::contract::parse_simplified;
use vike_model::OrderRequest;
use vike_order_sessions::test_support::{key, table};

/// `req`'s IB order, its key read in the process's test table.
fn map(req: &OrderRequest, contract: &IbkrContract, mag: i32) -> Result<IbkrOrderSpec, String> {
    map_order_request(req, req.order_client_id, &table(), contract, mag).map_err(|e| e.to_string())
}

fn req(side: i32, ty: &str, price: Option<f64>) -> OrderRequest {
    OrderRequest {
        order_client_id: key("order-client-id-1"),
        venue: vike_model::Venue::Ibkr,
        symbol: "AAPL.SMART.USD".into(),
        side,
        qty: 10.0,
        order_type: vike_model::OrderType::from_stored(ty),
        price,
        trigger_price: None,
        ..Default::default()
    }
}

#[test]
fn market_buy_maps() {
    let c = parse_simplified("AAPL.SMART.USD").unwrap();
    let order = req(1, "market", None);
    let spec = map_order_request(&order, order.order_client_id, &table(), &c, 1).unwrap();
    assert_eq!(spec.action, IbkrSide::Buy);
    assert_eq!(spec.order_type, "MKT");
    assert_eq!(spec.total_qty, 10.0);
    assert_eq!(spec.order_ref, "order-client-id-1"); // order_client_id rides IB orderRef
    assert!(spec.lmt_price.is_none());
}

#[test]
fn limit_sell_maps_price() {
    let c = parse_simplified("AAPL.SMART.USD").unwrap();
    let spec = map(&req(-1, "limit", Some(191.25)), &c, 1).unwrap();
    assert_eq!(spec.action, IbkrSide::Sell);
    assert_eq!(spec.order_type, "LMT");
    assert_eq!(spec.lmt_price, Some(191.25));
}

#[test]
fn stop_maps_aux_price() {
    let c = parse_simplified("AAPL.SMART.USD").unwrap();
    let mut r = req(-1, "stop", None);
    r.trigger_price = Some(180.0);
    let spec = map(&r, &c, 1).unwrap();
    assert_eq!(spec.order_type, "STP");
    assert_eq!(spec.aux_price, Some(180.0));
}

/// A stop-limit is TWS's `STP LMT`: the limit rides `lmtPrice`, the trigger `auxPrice`.
#[test]
fn stop_limit_maps_the_limit_and_the_trigger() {
    let c = parse_simplified("AAPL.SMART.USD").unwrap();
    let mut r = req(1, "stop_limit", Some(201.5));
    r.trigger_price = Some(200.0);
    let spec = map_order_request(&r, r.order_client_id, &table(), &c, 1).unwrap();
    assert_eq!(spec.order_type, "STP LMT");
    assert_eq!(spec.lmt_price, Some(201.5), "the limit is the order's price");
    assert_eq!(spec.aux_price, Some(200.0), "the trigger is the aux price");
    assert_eq!(
        (spec.action, spec.tif, spec.order_ref.as_str()),
        (IbkrSide::Buy, IbkrTif::Gtc, "order-client-id-1")
    );
}

/// A take-profit is IB's if-touched order: `MIT` with no price (the trigger as `auxPrice`, no `lmtPrice`), `LIT`
/// with one (the limit as `lmtPrice`, the trigger as `auxPrice`), each under the lifetime it was given.
#[test]
fn a_take_profit_is_mit_without_a_price_and_lit_with_one() {
    let c = parse_simplified("AAPL.SMART.USD").unwrap();
    let mut mit = req(1, "take_profit", None);
    mit.trigger_price = Some(180.0);
    let spec = map(&mit, &c, 1).unwrap();
    assert_eq!((spec.order_type, spec.lmt_price, spec.aux_price), ("MIT", None, Some(180.0)));
    assert_eq!((spec.action, spec.tif, spec.display_size), (IbkrSide::Buy, IbkrTif::Gtc, None));

    let mut lit = req(-1, "take_profit", Some(221.0));
    lit.trigger_price = Some(220.0);
    let spec = map(&lit, &c, 1).unwrap();
    assert_eq!(
        (spec.order_type, spec.lmt_price, spec.aux_price),
        ("LIT", Some(221.0), Some(220.0))
    );
    assert_eq!(spec.action, IbkrSide::Sell);
}

/// A market-to-limit is IB's `MTL`, unpriced; IB takes none on a currency pair, so a `CASH` one is refused by name.
#[test]
fn a_market_to_limit_is_mtl_and_is_refused_on_a_currency_pair() {
    let c = parse_simplified("AAPL.SMART.USD").unwrap();
    let spec = map(&req(1, "market_to_limit", None), &c, 1).unwrap();
    assert_eq!((spec.order_type, spec.lmt_price, spec.aux_price), ("MTL", None, None));
    assert_eq!(spec.tif, IbkrTif::Gtc);

    let fx = parse_simplified("EUR.USD.IDEALPRO").unwrap();
    let why = map(&req(1, "market_to_limit", None), &fx, 1).expect_err("CASH");
    assert!(
        why.contains("`MTL`") && why.contains("CASH") && why.contains("nothing was sent"),
        "{why}"
    );
}

/// **The auction lifetimes**: the open is TIF `OPG` on a `MKT` or `LMT` (market- and limit-on-open) and TIF `AUC` on
/// an `MTL`, the close is the ORDER TYPE `MOC`/`LOC` sent `DAY`. Any other kind, a product IB takes no auction order on,
/// and a limit-on-open on a future are refused by name.
#[test]
fn the_auction_lifetimes_are_opg_and_moc_or_loc() {
    use vike_model::TimeInForce::{AtClose, AtOpen};
    let c = parse_simplified("AAPL.SMART.USD").unwrap();
    let built = |ty: &str, price: Option<f64>, tif| {
        let mut r = req(1, ty, price);
        r.time_in_force = tif;
        let spec = map(&r, &c, 1).unwrap();
        (spec.order_type, spec.lmt_price, spec.tif)
    };
    assert_eq!(built("market", None, AtOpen), ("MKT", None, IbkrTif::Opg));
    assert_eq!(built("limit", Some(150.0), AtOpen), ("LMT", Some(150.0), IbkrTif::Opg));
    assert_eq!(built("market", None, AtClose), ("MOC", None, IbkrTif::Day));
    assert_eq!(built("limit", Some(150.0), AtClose), ("LOC", Some(150.0), IbkrTif::Day));
    let es = parse_simplified("ES.GLOBEX.USD.FUT.20251219").unwrap();
    let mut moc = req(-1, "market", None);
    moc.time_in_force = AtClose;
    assert_eq!(map(&moc, &es, 1).unwrap().order_type, "MOC", "a future takes one");

    let mut stop = req(1, "stop", None);
    stop.trigger_price = Some(180.0);
    stop.time_in_force = AtOpen;
    let why = map(&stop, &c, 1).expect_err("a stop has no auction");
    assert!(why.contains("`at-open`") && why.contains("stop"), "{why}");
    let fx = parse_simplified("EUR.USD.IDEALPRO").unwrap();
    let mut moo = req(1, "market", None);
    moo.time_in_force = AtOpen;
    let why = map(&moo, &fx, 1).expect_err("CASH has no auction");
    assert!(why.contains("CASH") && why.contains("nothing was sent"), "{why}");

    // The opening auction's market-to-limit is IB's `MTL` with TIF `AUC`, unpriced, on a stock or a future; the
    // close has none, and a limit-on-open on a future is refused (IB lists LOO for stocks, not futures).
    assert_eq!(built("market_to_limit", None, AtOpen), ("MTL", None, IbkrTif::Auc));
    let mut auc = req(1, "market_to_limit", None);
    auc.time_in_force = AtOpen;
    assert_eq!(map(&auc, &es, 1).unwrap().tif, IbkrTif::Auc, "a future takes one");
    auc.time_in_force = AtClose;
    let why = map(&auc, &c, 1).expect_err("no closing market-to-limit");
    assert!(why.contains("`at-close`") && why.contains("market_to_limit"), "{why}");
    let mut loo = req(1, "limit", Some(5000.0));
    loo.time_in_force = AtOpen;
    let why = map(&loo, &es, 1).expect_err("no LOO on a future");
    assert!(
        why.contains("`OPG`") && why.contains("FUT") && why.contains("nothing was sent"),
        "{why}"
    );
    let mut moo_es = req(1, "market", None);
    moo_es.time_in_force = AtOpen;
    assert_eq!(map(&moo_es, &es, 1).unwrap().tif, IbkrTif::Opg, "a future's MOO stays");

    // The venue_time_in_force row admits a lifetime; where it maps one, its wire is the TIF this bridge sends.
    for (tif, ty) in [(AtOpen, "market"), (AtClose, "limit")] {
        if let Some(wire) =
            vike_venues::venue_time_in_force::venue_time_in_force(vike_model::Venue::Ibkr, tif)
                .wire()
        {
            assert_eq!(built(ty, Some(1.0), tif).2.as_str(), wire, "{tif:?}");
        }
    }
}

/// **A display size is IB's `displaySize`**, a whole number of units on a plain limit order; `None` leaves it
/// unset (every order before the field), and 0 is a hidden order (the next test). Anything else is refused by name,
/// never sent at its full size.
#[test]
fn a_display_size_rides_a_plain_limit_order_as_a_whole_number() {
    let c = parse_simplified("AAPL.SMART.USD").unwrap();
    let mut iceberg = req(1, "limit", Some(150.0));
    iceberg.display_quantity = Some(2.0);
    let spec = map(&iceberg, &c, 1).unwrap();
    assert_eq!((spec.display_size, spec.hidden), (Some(2), false));
    assert_eq!(map(&req(1, "limit", Some(150.0)), &c, 1).unwrap().display_size, None);

    for shown in [-1.0, 1.5, f64::NAN, 1e12] {
        let r = OrderRequest { display_quantity: Some(shown), ..iceberg.clone() };
        let why = map(&r, &c, 1).expect_err("not a whole display");
        assert!(why.contains("displaySize") && why.contains("nothing was sent"), "{shown}: {why}");
    }
    let market = OrderRequest { display_quantity: Some(2.0), ..req(1, "market", None) };
    assert!(map(&market, &c, 1).expect_err("market").contains("`MKT`"));
    let loo = OrderRequest { time_in_force: vike_model::TimeInForce::AtOpen, ..iceberg };
    assert!(map(&loo, &c, 1).expect_err("auction").contains("in an auction"));
}

/// **The trailing kinds** (wave 3, as the paper gateway answered them on 2026-11-09): a `trailing` is `TRAIL`, the trail
/// as `auxPrice`, no `lmtPrice`, no activation. A `trailing_limit` (`TRAIL LIMIT`) is refused by name: IB wants its
/// starting stop (`[321] Please enter a stop price`), which this bridge cannot know. A trailing order with an
/// activation (its `trigger_price`, IB's price condition) is refused by name, whatever its kind. Every other kind keeps
/// both fields `None`, a stop's trigger and a backtest-only `trail` included, so its order is the one it always was.
#[test]
fn a_trailing_is_trail_and_a_trailing_limit_or_an_activation_is_refused() {
    let c = parse_simplified("AAPL.SMART.USD").unwrap();
    let mut trailing = req(-1, "trailing", None);
    trailing.trail = Some(2.5);
    let spec = map(&trailing, &c, 1).unwrap();
    assert_eq!(
        (spec.order_type, spec.lmt_price, spec.aux_price, spec.lmt_price_offset, spec.activation),
        ("TRAIL", None, Some(2.5), None, None)
    );
    assert_eq!((spec.action, spec.tif, spec.display_size), (IbkrSide::Sell, IbkrTif::Gtc, None));

    let mut trailing_limit = req(1, "trailing_limit", None);
    trailing_limit.trail = Some(2.5);
    trailing_limit.limit_offset = Some(0.25);
    let why = map(&trailing_limit, &c, 1).expect_err("no starting stop");
    assert!(
        why.contains("`TRAIL LIMIT`")
            && why.contains("trailStopPrice")
            && why.contains("Please enter a stop price")
            && why.contains("no market price")
            && why.contains("nothing was sent"),
        "{why}"
    );
    for activated in [
        OrderRequest { trigger_price: Some(170.0), ..trailing.clone() },
        OrderRequest { trigger_price: Some(170.0), ..trailing_limit },
        OrderRequest {
            trigger_price: Some(170.0),
            order_type: OrderType::TrailingTakeProfit,
            ..trailing.clone()
        },
    ] {
        let why = map(&activated, &c, 1).expect_err("an activation");
        assert!(
            why.contains("activation")
                && why.contains("price condition")
                && why.contains("nothing was sent"),
            "{why}"
        );
    }

    let mut stop = req(-1, "stop", None);
    stop.trigger_price = Some(180.0);
    stop.trail = Some(2.5);
    let spec = map(&stop, &c, 1).unwrap();
    assert_eq!(
        (spec.order_type, spec.aux_price, spec.lmt_price_offset, spec.activation),
        ("STP", Some(180.0), None, None)
    );
}

/// **The pegged order** (wave 5, the module doc, as the paper gateway answered it on 2026-11-09): a mid peg is `PEG MID`,
/// no `lmtPrice`, the offset NEGATED into `auxPrice` (IB's positive offset is passive there), a zero offset never
/// negative. Every other anchor (`PEG MKT`, `REL`, `PEG BEST`, on any route) is refused by name with what the gateway
/// did; a pegged order with no peg is refused, never sent as something else.
#[test]
fn a_mid_peg_is_peg_mid_with_its_offset_in_ibs_sign_and_every_other_anchor_is_refused() {
    use vike_model::{OrderPeg, OrderPegAnchor};
    let c = parse_simplified("AAPL.SMART.USD").unwrap();
    let ats = parse_simplified("AAPL.IBKRATS.USD.STK").unwrap();
    let pegged = |side, anchor, offset| OrderRequest {
        peg: Some(OrderPeg { anchor, offset }),
        ..req(side, "pegged", None)
    };
    let built = |r: &OrderRequest, c| {
        let spec = map(r, c, 1).unwrap();
        (spec.order_type, spec.lmt_price, spec.aux_price)
    };
    assert_eq!(built(&pegged(1, OrderPegAnchor::Mid, 0.02), &c), ("PEG MID", None, Some(-0.02)));
    assert_eq!(built(&pegged(-1, OrderPegAnchor::Mid, -0.05), &c), ("PEG MID", None, Some(0.05)));
    let zero = built(&pegged(1, OrderPegAnchor::Mid, 0.0), &c).2.unwrap();
    assert!(zero == 0.0 && zero.is_sign_positive(), "a zero offset is +0, got {zero}");
    let spec = map(&pegged(1, OrderPegAnchor::Mid, 0.01), &c, 1).unwrap();
    assert_eq!(
        (spec.action, spec.tif, spec.display_size, spec.activation),
        (IbkrSide::Buy, IbkrTif::Gtc, None, None)
    );

    for (anchor, code, route) in [
        (OrderPegAnchor::Market, "`PEG MKT`", &c),
        (OrderPegAnchor::Primary, "`REL`", &c),
        (OrderPegAnchor::Best, "`PEG BEST`", &ats),
        (OrderPegAnchor::Best, "`PEG BEST`", &c),
    ] {
        let why = map(&pegged(1, anchor, 0.01), route, 1).expect_err(code);
        assert!(
            why.contains(code)
                && why.contains("not proven")
                && why.contains("2026-11-09")
                && why.contains("`PEG MID`")
                && why.contains("nothing was sent"),
            "{why}"
        );
    }
    let bare = req(1, "pegged", None);
    let why = map(&bare, &c, 1).expect_err("no peg");
    assert!(why.contains("needs its peg") && why.contains("nothing was sent"), "{why}");
}

/// A kind this bridge does not build is refused in words, never sent as MARKET (the old `_ => MKT`).
#[test]
fn a_kind_this_bridge_does_not_build_is_refused_by_name_not_sent_as_market() {
    let c = parse_simplified("AAPL.SMART.USD").unwrap();
    for word in ["moc", "trail"] {
        let mut r = req(1, word, Some(190.0));
        r.trigger_price = Some(189.0);
        let why = map(&r, &c, 1).expect_err(word);
        assert!(why.contains(&format!("`{word}`")) && why.contains("nothing was sent"), "{why}");
    }
}

/// Equivalence gate for the `venue_time_in_force` routing: the four recorded IB TIF strings, asserted
/// BOTH through the mapped spec and against this venue's row of the cross-venue table
/// (byte-for-byte). Post-only is refused BY NAME before the wire (`deny_unsupported_time_in_force`: IB has no
/// such order). Good-till-date: the socket sends its date (`goodTillDate`, [`ibkr_utc`]) where the row
/// maps `GTD` (it does, behind the paper smoke), and a GTD with no expiry is refused; were the row
/// `Unsupported` the submit path would refuse it by name. The operator can ask for both since
/// `trade order submit --time-in-force/--post-only`.
#[test]
fn time_in_force_matches_the_venue_time_in_force_row() {
    use vike_model::TimeInForce::{Day, Fok, Gtc, Gtd, Ioc, PostOnly};
    let c = parse_simplified("AAPL.SMART.USD").unwrap();
    for (tif, want) in [(Gtc, "GTC"), (Ioc, "IOC"), (Fok, "FOK"), (Day, "DAY")] {
        let mut r = req(1, "limit", Some(100.0));
        r.time_in_force = tif;
        let spec = map(&r, &c, 1).unwrap();
        assert_eq!((spec.tif.as_str(), spec.good_till_date), (want, None), "{tif:?}");
        assert_eq!(
            vike_venues::venue_time_in_force::venue_time_in_force(vike_model::Venue::Ibkr, tif)
                .wire(),
            Some(want),
            "table row {tif:?}"
        );
    }
    let mut post_only = req(1, "limit", Some(100.0));
    post_only.time_in_force = PostOnly;
    assert_eq!(
        vike_venues::venue_time_in_force::venue_time_in_force(vike_model::Venue::Ibkr, PostOnly)
            .wire(),
        None
    );
    assert!(
        vike_venues::venue_time_in_force::deny_unsupported_time_in_force(
            vike_model::Venue::Ibkr,
            &post_only
        )
        .is_some()
    );

    let gtd = OrderRequest {
        time_in_force: Gtd,
        gtd_expiry: Some(1_794_234_600_000),
        ..req(1, "limit", Some(100.0))
    };
    match vike_venues::venue_time_in_force::venue_time_in_force(vike_model::Venue::Ibkr, Gtd).wire()
    {
        Some(wire) => {
            let spec = map(&gtd, &c, 1).unwrap();
            assert_eq!(
                (spec.tif.as_str(), spec.good_till_date.as_deref()),
                (wire, Some("20261109-14:30:00"))
            );
            let dateless = OrderRequest { gtd_expiry: None, ..gtd.clone() };
            let why = map(&dateless, &c, 1).expect_err("no expiry");
            assert!(why.contains("goodTillDate") && why.contains("nothing was sent"), "{why}");
        }
        None => assert!(
            vike_venues::venue_time_in_force::deny_unsupported_time_in_force(
                vike_model::Venue::Ibkr,
                &gtd
            )
            .is_some(),
            "an unmapped GTD is refused by name before it reaches the wire"
        ),
    }
}

/// **IB's UTC instant**: `yyyyMMdd-HH:mm:ss`, a sub-second rest rounded UP (a release goes no earlier than asked).
#[test]
fn ibkr_utc_spells_the_instant_to_the_second_rounding_up() {
    assert_eq!(ibkr_utc(0), "19700101-00:00:00");
    assert_eq!(ibkr_utc(1_794_234_600_000), "20261109-14:30:00");
    assert_eq!(ibkr_utc(1_794_234_600_001), "20261109-14:30:01");
    assert_eq!(ibkr_utc(1_803_859_199_000), "20270228-23:59:59");
    assert_eq!(ibkr_utc(1_803_859_199_500), "20270301-00:00:00");
}

/// **The attributes ride a plain limit**: all-or-none is `allOrNone`, sweep-to-fill `sweepToFill` and a
/// discretionary amount `discretionaryAmt`; the last two on a stock only (IB: STK), all-or-none on any product. On
/// anything but a plain limit (a market, an auction's) they are refused by name, never dropped; and an order with
/// none keeps every new field empty (the order it always was).
#[test]
fn the_attributes_ride_a_plain_limit_and_two_of_them_a_stock_only() {
    use vike_model::OrderAttributes;
    let c = parse_simplified("AAPL.SMART.USD").unwrap();
    let es = parse_simplified("ES.GLOBEX.USD.FUT.20251219").unwrap();
    let with = |attributes: OrderAttributes, ty: &str| OrderRequest {
        attributes: Some(attributes),
        ..req(1, ty, Some(150.0))
    };
    let all =
        OrderAttributes { all_or_none: true, sweep_to_fill: true, discretionary_amount: Some(0.5) };
    let spec = map(&with(all, "limit"), &c, 1).unwrap();
    assert_eq!(
        (spec.order_type, spec.all_or_none, spec.sweep_to_fill, spec.discretionary_amt),
        ("LMT", true, true, Some(0.5))
    );
    // The keyed builder: the one that writes the `orderRef` this whole-spec comparison names.
    let r = req(1, "limit", Some(150.0));
    let plain = map_order_request(&r, r.order_client_id, &table(), &c, 1).unwrap();
    assert_eq!(
        plain,
        IbkrOrderSpec {
            action: IbkrSide::Buy,
            total_qty: 10.0,
            order_type: "LMT",
            lmt_price: Some(150.0),
            tif: IbkrTif::Gtc,
            order_ref: "order-client-id-1".into(),
            ..Default::default()
        },
        "an order with no new term sets none"
    );

    let aon = OrderAttributes { all_or_none: true, ..Default::default() };
    assert!(map(&with(aon, "limit"), &es, 1).unwrap().all_or_none);
    for (one, word) in [
        (OrderAttributes { sweep_to_fill: true, ..Default::default() }, "`sweepToFill`"),
        (
            OrderAttributes { discretionary_amount: Some(0.5), ..Default::default() },
            "`discretionaryAmt`",
        ),
    ] {
        let why = map(&with(one, "limit"), &es, 1).expect_err(word);
        assert!(why.contains(word) && why.contains("stock only") && why.contains("FUT"), "{why}");
    }
    let why = map(&with(aon, "market"), &c, 1).expect_err("a market");
    assert!(why.contains("plain limit") && why.contains("`MKT`"), "{why}");
    let loc =
        OrderRequest { time_in_force: vike_model::TimeInForce::AtClose, ..with(aon, "limit") };
    assert!(map(&loc, &c, 1).expect_err("LOC").contains("`LOC`"));
}

/// **A display of zero is IB's `hidden`**, `displaySize` unset, on a plain limit of a STOCK only (IB applies it to
/// NASDAQ-routed stock orders; elsewhere the order would rest shown).
#[test]
fn a_display_of_zero_is_a_hidden_limit_with_no_display_size() {
    let c = parse_simplified("AAPL.SMART.USD").unwrap();
    let hidden = OrderRequest { display_quantity: Some(0.0), ..req(1, "limit", Some(150.0)) };
    let spec = map(&hidden, &c, 1).unwrap();
    assert_eq!((spec.order_type, spec.hidden, spec.display_size), ("LMT", true, None));
    for other in ["ES.GLOBEX.USD.FUT.20251219", "EUR.USD.IDEALPRO"] {
        let why = map(&hidden, &parse_simplified(other).unwrap(), 1).expect_err(other);
        assert!(why.contains("`hidden`") && why.contains("stock only"), "{why}");
    }
    let stop = OrderRequest { trigger_price: Some(180.0), ..req(1, "stop", None) };
    let why =
        map(&OrderRequest { display_quantity: Some(0.0), ..stop }, &c, 1).expect_err("a stop");
    assert!(why.contains("hidden") && why.contains("`STP`"), "{why}");
    let loo = OrderRequest { time_in_force: vike_model::TimeInForce::AtOpen, ..hidden };
    assert!(map(&loo, &c, 1).expect_err("LOO").contains("in an auction"));
}

/// **The trailing take-profit is TWS's `TRAIL MIT`** (no limit offset), the trail as `auxPrice`, no `lmtPrice`, no
/// activation, on a stock only; with a limit offset it would be `TRAIL LIT`, refused by name like `TRAIL LIMIT` (IB wants
/// its starting stop). **A percent trail** is `trailingPercent` with no `auxPrice`, on the two codes built (`TRAIL`,
/// `TRAIL MIT`).
#[test]
fn a_trailing_take_profit_is_trail_mit_and_a_percent_trail_is_trailing_percent() {
    let c = parse_simplified("AAPL.SMART.USD").unwrap();
    let ttp = OrderRequest { trail: Some(2.5), ..req(-1, "trailing_take_profit", None) };
    let shape = |r: &OrderRequest| {
        let s = map(r, &c, 1).unwrap();
        (
            s.order_type,
            s.lmt_price,
            s.aux_price,
            s.lmt_price_offset,
            s.trailing_percent,
            s.activation,
        )
    };
    assert_eq!(shape(&ttp), ("TRAIL MIT", None, Some(2.5), None, None, None));
    let lit = OrderRequest { limit_offset: Some(0.25), ..ttp.clone() };
    let why = map(&lit, &c, 1).expect_err("TRAIL LIT");
    assert!(why.contains("`TRAIL LIT`") && why.contains("trailStopPrice"), "{why}");
    let es = parse_simplified("ES.GLOBEX.USD.FUT.20251219").unwrap();
    let why = map(&ttp, &es, 1).expect_err("a future");
    assert!(why.contains("`TRAIL MIT`") && why.contains("stock only"), "{why}");

    for (ty, code) in [("trailing", "TRAIL"), ("trailing_take_profit", "TRAIL MIT")] {
        let pct = OrderRequest { trail_percent: Some(1.5), ..req(1, ty, None) };
        assert_eq!(shape(&pct), (code, None, None, None, Some(1.5), None), "{code}");
    }
    for (ty, code) in [("trailing_limit", "`TRAIL LIMIT`"), ("trailing_take_profit", "`TRAIL LIT`")]
    {
        let pct =
            OrderRequest { trail_percent: Some(1.5), limit_offset: Some(0.25), ..req(1, ty, None) };
        let why = map(&pct, &c, 1).expect_err(code);
        assert!(why.contains(code) && why.contains("trailStopPrice"), "{why}");
    }
    let stop = OrderRequest {
        trigger_price: Some(180.0),
        trail_percent: Some(1.5),
        ..req(-1, "stop", None)
    };
    assert_eq!(map(&stop, &c, 1).unwrap().trailing_percent, None);
}

/// **An adjustable stop is IB's**: `triggerPrice` its level, `adjustedOrderType` the target, its prices, and
/// `adjustableTrailingUnit` 0 for a trail in price, 100 for a percent; on a `STP` / `STP LMT` only.
#[test]
fn an_adjustable_stop_carries_its_level_and_its_target() {
    use vike_model::{OrderStopAdjust, OrderStopAdjustTo};
    let c = parse_simplified("AAPL.SMART.USD").unwrap();
    let adjusted = |ty: &str, to| OrderRequest {
        trigger_price: Some(180.0),
        price: (ty == "stop_limit").then_some(179.0),
        adjust: Some(OrderStopAdjust { at: 200.0, to }),
        ..req(-1, ty, None)
    };
    let ibkr = |r: &OrderRequest| map(r, &c, 1).unwrap().adjust.unwrap();
    let at =
        |order_type, stop_price, stop_limit_price, trailing_amount, trailing_unit| IbkrAdjust {
            trigger_price: 200.0,
            order_type,
            stop_price,
            stop_limit_price,
            trailing_amount,
            trailing_unit,
        };
    assert_eq!(
        ibkr(&adjusted("stop", OrderStopAdjustTo::Stop { stop: 195.0 })),
        at("STP", 195.0, None, None, 0)
    );
    assert_eq!(
        ibkr(&adjusted("stop_limit", OrderStopAdjustTo::StopLimit { stop: 195.0, limit: 194.5 })),
        at("STP LMT", 195.0, Some(194.5), None, 0)
    );
    let trail = OrderStopAdjustTo::Trailing { stop: 195.0, trail: Some(2.0), trail_percent: None };
    assert_eq!(ibkr(&adjusted("stop", trail)), at("TRAIL", 195.0, None, Some(2.0), 0));
    let pct = OrderStopAdjustTo::Trailing { stop: 195.0, trail: None, trail_percent: Some(1.0) };
    assert_eq!(ibkr(&adjusted("stop", pct)), at("TRAIL", 195.0, None, Some(1.0), 100));
    let spec = map(&adjusted("stop", pct), &c, 1).unwrap();
    assert_eq!(
        (spec.order_type, spec.aux_price),
        ("STP", Some(180.0)),
        "the stop itself is unchanged"
    );

    let limit = OrderRequest {
        adjust: Some(OrderStopAdjust { at: 200.0, to: OrderStopAdjustTo::Stop { stop: 195.0 } }),
        ..req(-1, "limit", Some(190.0))
    };
    let why = map(&limit, &c, 1).expect_err("a limit");
    assert!(why.contains("adjustment") && why.contains("`LMT`"), "{why}");
}

/// **A time release is IB's `goodAfterTime`** (IB holds it), in [`ibkr_utc`]'s spelling; a release with a price
/// condition is the core's alone and is refused here, never sent on its time.
#[test]
fn a_time_release_is_good_after_time_and_a_price_condition_is_never_sent() {
    use vike_model::{OrderRelease, OrderReleasePrice, OrderReleasePriceSide};
    let c = parse_simplified("AAPL.SMART.USD").unwrap();
    let timed = OrderRequest {
        release: Some(OrderRelease { at: 1_794_234_600_000, price: None }),
        ..req(1, "limit", Some(150.0))
    };
    let spec = map(&timed, &c, 1).unwrap();
    assert_eq!(
        (spec.order_type, spec.tif, spec.good_after_time.as_deref()),
        ("LMT", IbkrTif::Gtc, Some("20261109-14:30:00"))
    );
    let priced = OrderRequest {
        release: Some(OrderRelease {
            at: 1_794_234_600_000,
            price: Some(OrderReleasePrice {
                symbol: "AAPL.SMART.USD".into(),
                level: 200.0,
                side: OrderReleasePriceSide::Above,
                venue: None,
            }),
        }),
        ..timed
    };
    let why = map(&priced, &c, 1).expect_err("a price condition");
    assert!(why.contains("price condition") && why.contains("goodAfterTime"), "{why}");
}

#[test]
fn status_terminality() {
    assert!(OrderStatusKind::Filled.is_terminal());
    assert!(OrderStatusKind::Cancelled.is_terminal());
    assert!(OrderStatusKind::ApiCancelled.is_terminal());
    assert!(OrderStatusKind::Submitted.is_active());
    assert!(!OrderStatusKind::Submitted.is_terminal());
    assert_eq!(OrderStatusKind::from_ibkr("PreSubmitted"), OrderStatusKind::PreSubmitted);
}

/// The two words of a live order the socket and the Client Portal share with the recon table, and the unknown one the
/// owner's ruling reads as over. `WarnState` and `PreCancelled` used to fold into `Inactive`.
#[test]
fn the_words_of_a_live_order_are_live_and_an_unknown_one_is_not() {
    let warn = OrderStatusKind::from_ibkr("WarnState");
    assert!(warn.is_active() && !warn.is_terminal());
    assert_eq!(OrderStatusKind::from_ibkr("PreCancelled"), OrderStatusKind::PendingCancel);
    assert_eq!(OrderStatusKind::from_ibkr("SomeNewIbWord"), OrderStatusKind::Inactive);
    assert_eq!(OrderStatusKind::from_ibkr("pending_submit"), OrderStatusKind::Inactive);
}

/// **The side is a type from the request to the spec**: a buy (and a side of 0, as before) is [`IbkrSide::Buy`], a sell
/// [`IbkrSide::Sell`], on every kind and lifetime this bridge builds, and each says its own Client Portal word. The
/// spec used to carry `"BUY"`/`"SELL"`, and the socket sent every word but exactly `BUY` as SELL.
#[test]
fn a_buy_is_built_a_buy_and_a_sell_a_sell() {
    use vike_model::TimeInForce::{AtClose, AtOpen, Day, Gtc, Ioc};
    let c = parse_simplified("AAPL.SMART.USD").unwrap();
    for (side, want) in [(1, IbkrSide::Buy), (0, IbkrSide::Buy), (-1, IbkrSide::Sell)] {
        for (ty, price) in [("market", None), ("limit", Some(150.0))] {
            for tif in [Gtc, Day, Ioc, AtOpen, AtClose] {
                let r = OrderRequest { time_in_force: tif, ..req(side, ty, price) };
                let spec = map(&r, &c, 1).unwrap_or_else(|why| panic!("{ty} {tif:?}: {why}"));
                assert_eq!(spec.action, want, "side {side} {ty} {tif:?}");
            }
        }
    }
    assert_eq!((IbkrSide::Buy.as_str(), IbkrSide::Sell.as_str()), ("BUY", "SELL"));
}

/// **A time-in-force word that names no IB lifetime is REFUSED, never sent as another** ([`tif_of_word`], the one read
/// of the TIF table's word): every lifetime reads back from its own word, and another case, a padded word, an unknown
/// one and the empty word read as none and refuse the order in words. The socket used to send every word it did not
/// list as DAY.
#[test]
fn an_unexpected_time_in_force_word_is_refused_never_sent_as_another() {
    for tif in IbkrTif::ALL {
        assert_eq!(IbkrTif::from_wire(tif.as_str()), Some(tif));
        assert_eq!(tif_of_word(tif.as_str()), Ok(tif));
    }
    for word in ["gtc", "Day", " DAY", "DAY ", "GTX", ""] {
        assert_eq!(IbkrTif::from_wire(word), None, "{word:?}");
        let why = tif_of_word(word).expect_err(word).to_string();
        assert!(why.contains(&format!("`{word}`")) && why.contains("nothing was sent"), "{why}");
    }
}
