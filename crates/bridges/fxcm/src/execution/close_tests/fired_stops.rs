//! A fired plain stop and a fired stop-limit: each closes a trade by its id, never past the trade or the limit.

use super::*;
use vike_order_sessions::test_support::{key, table};

// ---- a fired plain stop (the owner's ruling of 2026-11-08: the first closes, the rest opens) -------------------------

/// The long a stop protects (trade 101) and a person's deliberate hedge beside it (trade 102, a short).
const LONG_AND_HEDGE: &str = r#"[
  {"trade_id":"101","instrument":"EUR/USD","buysell":"B","amount":2000,"open_time":1.0},
  {"trade_id":"102","instrument":"EUR/USD","buysell":"S","amount":500,"open_time":2.0}
]"#;

/// A market order as the core sends it. A fired plain stop is `vike-core`'s `submit_fired`: the part its position
/// covers flagged `reduce_only`, the part past it plain, behind the close. A manual opposite order is the plain one.
fn market(side: i32, qty: f64, reduce_only: bool) -> OrderRequest {
    OrderRequest { side, qty, order_type: OrderType::Market, reduce_only, ..Default::default() }
}

/// What the exec thread does with `req` on `desk` over the venue's `book` at the quote `(bid, ask)`: the route
/// (`CloseDesk::route_order`), and for a close the `(trade id, amount, price bound)` of every leg it sends.
fn legs_of(
    desk: &mut CloseDesk,
    req: &OrderRequest,
    book: &str,
    quote: Option<(f64, f64)>,
) -> (Route, Vec<(String, i32, Option<f64>)>) {
    let routed = desk.route_order(EURUSD, req, &table(), || quote, || None, Instant::now());
    let mut seen = Vec::new();
    if routed == Route::CloseByTrade {
        let bound = close_bound(req);
        let closed = close_by_trade(
            EURUSD,
            req.side >= 0,
            req.qty as i64,
            || Ok(book.to_string()),
            |id, amount| {
                seen.push((id.to_string(), amount, bound));
                Ok(placed(id))
            },
            || true,
        );
        desk.settle(EURUSD, &closed, Instant::now());
        closed.expect("the close was sent");
    }
    (routed, seen)
}

/// [`legs_of`] for a market order, whose close has no price bound.
fn dispatch(desk: &mut CloseDesk, req: &OrderRequest, book: &str) -> (Route, Vec<(String, i32)>) {
    let (routed, legs) = legs_of(desk, req, book, None);
    let legs = legs
        .into_iter()
        .map(|(id, amount, bound)| {
            assert_eq!(bound, None, "a market close has no price bound");
            (id, amount)
        })
        .collect();
    (routed, legs)
}

/// **A fired plain stop CLOSES the long by its trade id, never more than that trade holds.** On a hedging account (or one
/// whose mode is unreadable) the stop's flagged close is one `TrueMarketClose` of trade 101, never an opposite order
/// beside it, and the person's hedge (102) is not touched. A core book ahead of the venue asks for more: the trade's size
/// is the cap.
#[test]
fn a_fired_plain_stop_closes_the_long_by_its_trade_id_and_never_more_than_it_holds() {
    for mode in [PositionMode::Hedge, PositionMode::Unknown] {
        let mut desk = CloseDesk::new(mode, None, None);
        for (asked, closed) in [(1500.0, 1500), (2000.0, 2000), (5000.0, 2000)] {
            assert_eq!(
                dispatch(&mut desk, &market(-1, asked, true), LONG_AND_HEDGE),
                (Route::CloseByTrade, vec![("101".to_string(), closed)]),
                "{mode:?} {asked}"
            );
        }
    }
}

/// **Only the part of a fired stop past the position opens the opposite trade.** It comes plain, behind the close; a
/// close that went through holds nothing, so it goes out as the shim's opening order (a new short trade).
#[test]
fn the_part_of_a_fired_stop_past_the_position_opens_the_opposite_trade() {
    for mode in [PositionMode::Hedge, PositionMode::Unknown] {
        let mut desk = CloseDesk::new(mode, None, None);
        let (close, legs) = dispatch(&mut desk, &market(-1, 2000.0, true), LONG_AND_HEDGE);
        assert_eq!((close, legs.len()), (Route::CloseByTrade, 1), "{mode:?}");
        assert_eq!(
            dispatch(&mut desk, &market(-1, 1000.0, false), LONG_AND_HEDGE),
            (Route::Place, vec![]),
            "{mode:?}"
        );
    }
}

/// **A MANUAL opposite order stays a hedge** (the owner, 2026-10-26): it is plain, so with a long facing it it OPENS a
/// trade beside the long and closes nothing. The bridge cannot tell it from a stop's opening part, and need not: the core
/// flags what a stop closes and nothing else.
#[test]
fn a_manual_opposite_order_is_still_a_hedge() {
    for mode in [PositionMode::Hedge, PositionMode::Unknown] {
        let mut desk = CloseDesk::new(mode, None, None);
        assert_eq!(
            dispatch(&mut desk, &market(-1, 2000.0, false), LONG_AND_HEDGE),
            (Route::Place, vec![]),
            "{mode:?}"
        );
    }
}

// ---- a fired stop-limit (the owner's word of 2026-11-15) ---------------------------------------------------------------

/// A long of 10 000 EUR/USD bought at 1.1000 (trade 101).
const LONG_10K: &str =
    r#"[{"trade_id":"101","instrument":"EUR/USD","buysell":"B","amount":10000,"open_time":1.0}]"#;
/// A short of 10 000 EUR/USD sold at 1.1000 (trade 201): the mirror.
const SHORT_10K: &str =
    r#"[{"trade_id":"201","instrument":"EUR/USD","buysell":"S","amount":10000,"open_time":1.0}]"#;

/// A stop-limit's fire as the core releases it (`vike-core`'s `submit_fired`): a reduce-only LIMIT of 10 000 at its limit
/// price, so "sell at 1.0950, not below 1.0945" fires as a sell limit at 1.0945. A trailing stop-limit's fire is the same
/// order at its moving trigger's limit: the bridge sees nothing else.
fn fired_limit(side: i32, limit: f64) -> OrderRequest {
    OrderRequest {
        side,
        qty: 10_000.0,
        order_type: OrderType::Limit,
        price: Some(limit),
        reduce_only: true,
        ..Default::default()
    }
}

/// The trade-bound `L` an unreached limit becomes (`exit::plan_exits` over `book`, no exit resting): `(trade id, units, rate)`.
fn rests_as(req: &OrderRequest, book: &str) -> Vec<(String, i64, f64)> {
    let trades = parse_open_trades(book).expect("a book");
    let ask = crate::execution::exit::Ask {
        instrument: EURUSD,
        buy: req.side >= 0,
        kind: ExitKind::Limit,
        units: req.qty as i64,
        rate: req.price.expect("priced"),
    };
    crate::execution::exit::plan_exits(&trades, &[], &ask, &|_: &OrderVenueId| false)
        .expect("the take-profit binds")
        .into_iter()
        .map(|leg| (leg.trade_id, leg.units, ask.rate))
        .collect()
}

/// **Example 1: a plain stop-loss at 1.0950 is UNCHANGED.** A reduce-only stop is the trade's native `S` (the venue closes
/// at market when it fires) and asks for no quote; a core-held plain stop's fire is a market close by trade id with no price
/// bound.
#[test]
fn example_1_a_plain_stop_loss_is_unchanged() {
    let mut desk = CloseDesk::new(PositionMode::Hedge, None, None);
    let stop = OrderRequest {
        side: -1,
        qty: 10_000.0,
        order_type: OrderType::Stop,
        trigger_price: Some(1.0950),
        reduce_only: true,
        ..Default::default()
    };
    let routed = desk.route_order(
        EURUSD,
        &stop,
        &table(),
        || panic!("a stop reads no quote"),
        || None,
        Instant::now(),
    );
    assert_eq!(routed, Route::BindExit(ExitKind::Stop));
    assert_eq!(
        legs_of(&mut desk, &market(-1, 10_000.0, true), LONG_10K, Some((1.0950, 1.0952))),
        (Route::CloseByTrade, vec![("101".to_string(), 10_000, None)])
    );
}

/// **Example 2: "sell at 1.0950, not below 1.0945", the price falls smoothly.** At bid 1.0950 the market reaches the limit,
/// so trade 101 is CLOSED BY ITS ID, whole, by a Close Limit bounded at 1.0945: it fills at 1.0950 and never below 1.0945.
/// It used to go out as the trade's `L`, which the venue refuses on that side of the market (`ORA-20115`). A bid exactly
/// at the limit reaches it too.
#[test]
fn example_2_a_stop_limit_the_market_reaches_closes_the_trade_by_its_id_never_below_the_limit() {
    let mut desk = CloseDesk::new(PositionMode::Hedge, None, None);
    for bid in [1.0950, 1.0945] {
        assert_eq!(
            legs_of(&mut desk, &fired_limit(-1, 1.0945), LONG_10K, Some((bid, bid + 0.0002))),
            (Route::CloseByTrade, vec![("101".to_string(), 10_000, Some(1.0945))]),
            "bid {bid}"
        );
    }
}

/// **Example 3: the price gaps to 1.0940, then comes back to 1.0946.** At 1.0940 the limit is not reached: nothing closes,
/// and the order rests AT THE VENUE as trade 101's take-profit `L` at 1.0945, above the market, the side a long's
/// take-profit takes (measured: `docs/ops/fxcm-forexconnect.md`'s "Trade-bound stop-loss and take-profit"). When the bid is
/// back at 1.0945 or above, the venue fills that `L` and closes trade 101 by its own id; it survives a node outage.
#[test]
fn example_3_a_gapped_stop_limit_rests_as_the_trades_take_profit_at_its_limit() {
    let mut desk = CloseDesk::new(PositionMode::Hedge, None, None);
    let fired = fired_limit(-1, 1.0945);
    assert_eq!(
        legs_of(&mut desk, &fired, LONG_10K, Some((1.0940, 1.0942))),
        (Route::BindExit(ExitKind::Limit), vec![])
    );
    assert_eq!(rests_as(&fired, LONG_10K), vec![("101".to_string(), 10_000, 1.0945)]);
}

/// **Example 4: the price gaps to 1.0940 and never comes back.** Wherever the bid stays below 1.0945, no close leg is sent:
/// the `L` rests and never fills, and the trade stays open. That is the stop-limit's own meaning.
#[test]
fn example_4_a_stop_limit_the_price_never_comes_back_to_leaves_the_trade_open() {
    let mut desk = CloseDesk::new(PositionMode::Hedge, None, None);
    for bid in [1.0940, 1.0930, 1.0944] {
        assert_eq!(
            legs_of(&mut desk, &fired_limit(-1, 1.0945), LONG_10K, Some((bid, bid + 0.0002))),
            (Route::BindExit(ExitKind::Limit), vec![]),
            "bid {bid}"
        );
    }
}

/// **The short mirror: "buy at 1.1050, not above 1.1055".** Judged on the ASK: at 1.1050 trade 201 closes by its id never
/// above 1.1055; gapped to 1.1060 it rests as trade 201's `L` at 1.1055 (below the market, a short's take-profit) and never
/// back, the trade stays open. A sell is judged on the bid and a buy on the ask, never the other side.
#[test]
fn the_short_mirror_buys_on_the_ask_never_above_the_limit() {
    let mut desk = CloseDesk::new(PositionMode::Hedge, None, None);
    let fired = fired_limit(1, 1.1055);
    assert_eq!(
        legs_of(&mut desk, &fired, SHORT_10K, Some((1.1048, 1.1050))),
        (Route::CloseByTrade, vec![("201".to_string(), 10_000, Some(1.1055))])
    );
    assert_eq!(
        legs_of(&mut desk, &fired, SHORT_10K, Some((1.1058, 1.1060))),
        (Route::BindExit(ExitKind::Limit), vec![])
    );
    assert_eq!(rests_as(&fired, SHORT_10K), vec![("201".to_string(), 10_000, 1.1055)]);
    // The other side of the quote decides nothing.
    assert!(!reaches(false, 1.0945, 1.0944, 1.0946), "a sell is judged on the bid");
    assert!(!reaches(true, 1.1055, 1.1054, 1.1056), "a buy is judged on the ask");
}

/// A reached limit on a shim without `forex_connect_close_trade_limit` is refused by NAME, and so is one while a close of the
/// instrument is of unknown outcome (the hold a market close has). A netting account never asks for a quote.
#[test]
fn a_reached_limit_names_the_gap_and_the_hold() {
    let t0 = Instant::now();
    let fired = fired_limit(-1, 1.0945);
    let reached = Some((1.0950, 1.0952));
    let mut desk = CloseDesk::new(PositionMode::Hedge, None, None);
    assert_eq!(
        desk.route_order(EURUSD, &fired, &table(), || reached, || Some(no_close_limit()), t0),
        Route::Refuse(no_close_limit())
    );
    assert!(desk.settle(EURUSD, &Err((true, RefusalFxcmOrder::ShimNotLoaded)), t0));
    let held = desk.route_order(
        EURUSD,
        &fired,
        &table(),
        || reached,
        || None,
        t0 + Duration::from_secs(1),
    );
    assert!(
        matches!(&held, Route::Refuse(RefusalFxcmOrder::CloseHeld { instrument, hold_s: 60, .. })
            if instrument == EURUSD),
        "{held:?}"
    );
    let mut netted = CloseDesk::new(PositionMode::OneWay, None, None);
    assert_eq!(
        netted.route_order(
            EURUSD,
            &fired,
            &table(),
            || panic!("a netting account reads no quote"),
            || None,
            t0
        ),
        Route::Place
    );
}

/// **No quote is not "not reached"** (the live demo of 2026-11-16, account fxcm #9: the quote read found no row, the
/// stop-limit "sell 1000 at 1.10041, not below 1.10011" fired with the bid at 1.1004, went out as trade's `L` at 1.10011 and
/// was refused `ORA-20115` four times). With no quote the Close Limit goes FIRST, bounded at the limit, so the trade is
/// closed by its id when the market is there and a miss rests the `L` (the exec thread's `rest_refused`). Only a shim
/// that cannot close under a price, or a close hold, keeps the `L` with no quote.
#[test]
fn with_no_quote_a_fired_stop_limit_closes_the_trade_by_id_under_its_limit_first() {
    let t0 = Instant::now();
    let fired = OrderRequest {
        order_client_id: key(LIVE_FIRED_CLOSE),
        side: -1,
        qty: 1000.0,
        order_type: OrderType::Limit,
        price: Some(1.10011),
        reduce_only: true,
        ..Default::default()
    };
    let one_long = r#"[{"trade_id":"101","instrument":"EUR/USD","buysell":"B","amount":1000,"open_time":1.0}]"#;
    let mut desk = CloseDesk::new(PositionMode::Hedge, None, None);
    assert_eq!(
        legs_of(&mut desk, &fired, one_long, None),
        (Route::CloseByTrade, vec![("101".to_string(), 1000, Some(1.10011))])
    );
    assert_eq!(
        desk.route_order(EURUSD, &fired, &table(), || None, || Some(no_close_limit()), t0),
        Route::BindExit(ExitKind::Limit),
        "an old shim: the take-profit, as before"
    );
    assert!(desk.settle(EURUSD, &Err((true, RefusalFxcmOrder::ShimNotLoaded)), t0));
    assert_eq!(
        desk.route_order(EURUSD, &fired, &table(), || None, || None, t0 + Duration::from_secs(1)),
        Route::BindExit(ExitKind::Limit),
        "a close hold: the take-profit, which closes nothing"
    );
}

/// A shim without `forex_connect_close_trade_limit` ([`crate::transport::sys::FxcmSession::close_limit_gap`]'s shape).
fn no_close_limit() -> RefusalFxcmOrder {
    RefusalFxcmOrder::CloseLimitGap {
        shim: "the shim".into(),
        missing: "forex_connect_close_trade_limit".into(),
    }
}

/// The id the core gave the live fired stop-limit's close on 2026-11-16 (`E`: the engine's own), and the operator's own
/// stop order of the same session (`C`: the CLI).
const LIVE_FIRED_CLOSE: &str = "E000009lq6ie7tdnopzCL";
const LIVE_OPERATOR_ORDER: &str = "C000009uwoofvyjgw8qCL";

/// **With no quote, ONLY a fired close goes Close Limit first** (the review of batch 1d, finding 4). An ordinary take-profit
/// (the operator's, a strategy's, a bracket's leg, an id from before v2) is the trade's `L`, as it always was: a Close Limit
/// tried for it would gain nothing, and its lost reply would start the close hold that then refuses a protective stop's
/// close. A quote still judges every one of them alike.
#[test]
fn with_no_quote_only_a_fired_close_tries_the_close_limit_and_a_take_profit_rests() {
    let t0 = Instant::now();
    let limit = |id: &str| OrderRequest {
        order_client_id: key(id),
        side: -1,
        qty: 1000.0,
        order_type: OrderType::Limit,
        price: Some(1.10011),
        reduce_only: true,
        ..Default::default()
    };
    let mut desk = CloseDesk::new(PositionMode::Hedge, None, None);
    assert!(fired_by_the_engine(LIVE_FIRED_CLOSE));
    assert_eq!(
        desk.route_order(EURUSD, &limit(LIVE_FIRED_CLOSE), &table(), || None, || None, t0),
        Route::CloseByTrade
    );
    for take_profit in
        [LIVE_OPERATOR_ORDER, "S000109lq6ie7tdnopzCL", "E000009lq6ie7tdnopzCLTP1", "deadbeef17", ""]
    {
        assert!(!fired_by_the_engine(take_profit), "{take_profit}");
        assert_eq!(
            desk.route_order(EURUSD, &limit(take_profit), &table(), || None, || None, t0),
            Route::BindExit(ExitKind::Limit),
            "{take_profit}: the take-profit rests"
        );
        assert_eq!(
            desk.route_order(
                EURUSD,
                &limit(take_profit),
                &table(),
                || Some((1.1002, 1.1004)),
                || None,
                t0
            ),
            Route::CloseByTrade,
            "{take_profit}: a quote that reaches its limit closes it, as for any limit"
        );
    }
}

/// A quote judges a limit only when both sides are positive and finite (`forex_connect_quote` writes zeros when it reads none).
#[test]
fn a_quote_judges_a_limit_only_with_two_positive_sides() {
    assert_eq!(usable_quote(1.095, 1.0952), Some((1.095, 1.0952)));
    for (bid, ask) in
        [(0.0, 1.0952), (1.095, 0.0), (f64::NAN, 1.0952), (1.095, f64::INFINITY), (-1.0, 1.0)]
    {
        assert_eq!(usable_quote(bid, ask), None, "{bid} {ask}");
    }
}
