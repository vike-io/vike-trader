use super::*;
use vike_marketdata::L2BookLevel;

/// The path order of a straddle's two legs (a buy at 105, a sell at 95): the nearer extreme
/// first, an exact tie low first, an open gapped past a level first of all, and a tie between
/// two equal reaches kept in the given order.
#[test]
fn several_legs_in_one_bar_fill_in_the_bars_path_order() {
    let ohlc = |o, h, l| Bar::ohlcv(0, o, h, l, o, 1.0);
    let straddle = [105.0, 95.0];
    assert_eq!(path_order(&ohlc(100.0, 106.0, 90.0), &straddle), [0, 1], "the high is nearer");
    assert_eq!(path_order(&ohlc(100.0, 110.0, 94.0), &straddle), [1, 0], "the low is nearer");
    assert_eq!(path_order(&ohlc(100.0, 106.0, 94.0), &straddle), [1, 0], "a tie: low first");
    // the sell gapped: it fills at the open, before the path moves at all
    assert_eq!(path_order(&ohlc(94.0, 106.0, 93.0), &[105.0, 94.0]), [1, 0], "the open");
    // three legs, one past the nearer extreme on the far side, two at one price
    let legs = [97.0, 103.0, 97.0];
    assert_eq!(path_order(&ohlc(100.0, 104.0, 95.0), &legs), [1, 0, 2], "high, then low twice");
    assert!(path_order(&ohlc(100.0, 101.0, 99.0), &[]).is_empty());
}

#[test]
fn a_post_only_buy_at_or_above_the_ask_crosses_and_one_below_rests() {
    assert!(post_only_would_cross(1, 101.0, 100.0), "through the ask");
    assert!(post_only_would_cross(1, 100.0, 100.0), "touching the ask lifts it");
    assert!(!post_only_would_cross(1, 99.99, 100.0), "below the ask rests");
    assert!(post_only_would_cross(-1, 99.0, 100.0), "through the bid");
    assert!(post_only_would_cross(-1, 100.0, 100.0), "touching the bid hits it");
    assert!(!post_only_would_cross(-1, 100.01, 100.0), "above the bid rests");
    assert!(!post_only_would_cross(0, 100.0, 100.0), "no side, no verdict");
    assert!(!post_only_would_cross(1, f64::NAN, 100.0), "a NaN price crosses nothing");
}

/// P5.1 (owner 2026-11-13): an order snapped onto its grid and the book's level at the same
/// tick are ONE number, so a post-only order AT the touch is judged crossing. 0.35 at tick 0.01
/// is a level where `35 × 0.01` (0.35000000000000003) and the decimal part ways: under the old
/// product snap a post-only sell at the 0.35 bid read as resting above it.
#[test]
fn a_post_only_order_snapped_to_the_touch_crosses_where_the_old_product_differed() {
    let mut book = vike_marketdata::L2Book::new(0.01);
    book.apply_snapshot(1, &[L2BookLevel::new(0.35, 5.0)], &[L2BookLevel::new(0.57, 5.0)]);
    let (bid, ask) = (book.best_bid().unwrap().price, book.best_ask().unwrap().price);
    assert_eq!((bid, ask), (0.35, 0.57));
    assert_ne!(35.0 * 0.01, 0.35, "the old snap");
    assert_ne!(57.0 * 0.01, 0.57, "the old snap");
    let snap = |px: f64| vike_model::round_to(px, Some(0.01));
    assert_eq!((snap(0.35), snap(0.57)), (bid, ask), "the order and the book name one number");
    assert!(post_only_would_cross(-1, snap(0.35), bid), "a post-only sell at the bid hits it");
    assert!(post_only_would_cross(1, snap(0.57), ask), "a post-only buy at the ask lifts it");
    assert!(!post_only_would_cross(-1, snap(0.36), bid), "a tick above the bid rests");
    assert!(!post_only_would_cross(-1, 35.0 * 0.01, bid), "what the old product snap read");
}

#[test]
fn the_reference_is_the_quote_on_the_far_side_else_the_close() {
    let bar = Bar::ohlcv(0, 50.0, 50.0, 50.0, 50.0, 1.0);
    assert_eq!(post_only_reference(1, &bar, None), 50.0, "no quote: the last price");
    let s = sides(&[(48.0, 52.0), (49.0, 51.0)]);
    assert_eq!(post_only_reference(1, &bar, Some(&s)), 51.0, "a buy takes the ask's last");
    assert_eq!(post_only_reference(-1, &bar, Some(&s)), 49.0, "a sell takes the bid's last");
}

/// A window's sides from its quotes `(bid, ask)`, in order: each side's open, high, low, close.
fn sides(quotes: &[(f64, f64)]) -> BarSides {
    let path = |px: Vec<f64>| {
        let (high, low) = px.iter().fold((f64::MIN, f64::MAX), |(h, l), &p| (h.max(p), l.min(p)));
        Bar::ohlcv(60_000, px[0], high, low, *px.last().expect("one quote at least"), 0.0)
    };
    BarSides {
        bid: path(quotes.iter().map(|q| q.0).collect()),
        ask: path(quotes.iter().map(|q| q.1).collect()),
    }
}

/// The fill of `order` on its side of the window, by the bar law.
fn on_side(mut order: OrderResting, mid: &Bar, s: &BarSides) -> Option<f64> {
    let bar = side_bar(order.side, order.kind, mid, Some(s)).clone();
    FillModelBar.fill_price(&mut order, &bar)
}

/// The owner's examples (2026-11-16) and their short-side mirrors, on the law: a market order
/// crosses the spread, a limit waits for its side to reach it, a stop triggers on its side.
#[test]
fn the_owners_examples_fill_on_the_side_never_at_the_mid() {
    // Polymarket 0.48 / 0.52: a market buy pays the ask, a market sell gets the bid
    let poly = sides(&[(0.48, 0.52)]);
    let poly_mid = Bar::ohlcv(60_000, 0.50, 0.50, 0.50, 0.50, 0.0);
    let market = |side| ord(OrderKind::Market, side, 100.0, None);
    assert_eq!(on_side(market(1), &poly_mid, &poly), Some(0.52));
    assert_eq!(on_side(market(-1), &poly_mid, &poly), Some(0.48));
    assert_eq!(FillModelBar.fill_price(&mut market(1), &poly_mid), Some(0.50), "the mid's");

    // cTrader EURUSD 1.08495 / 1.08505
    let fx = sides(&[(1.08495, 1.08505)]);
    let fx_mid = Bar::ohlcv(60_000, 1.08500, 1.08500, 1.08500, 1.08500, 0.0);
    assert_eq!(on_side(market(1), &fx_mid, &fx), Some(1.08505));
    assert_eq!(on_side(market(-1), &fx_mid, &fx), Some(1.08495));

    // a buy limit at 1.08490: the mid touches it, the ask (1.08495) does not
    let dip = sides(&[(1.08495, 1.08505), (1.08485, 1.08495)]);
    let dip_mid = Bar::ohlcv(60_000, 1.08500, 1.08500, 1.08490, 1.08490, 0.0);
    let buy_limit = || ord(OrderKind::Limit, 1, 100_000.0, Some(1.08490));
    assert_eq!(FillModelBar.fill_price(&mut buy_limit(), &dip_mid), Some(1.08490), "the mid's");
    assert_eq!(on_side(buy_limit(), &dip_mid, &dip), None, "the ask never reached it");
    let reached = sides(&[(1.08495, 1.08505), (1.08480, 1.08490)]);
    assert_eq!(on_side(buy_limit(), &dip_mid, &reached), Some(1.08490), "the ask did");
    // its mirror: a sell limit at 1.08510 waits for the BID, not the mid
    let rally = sides(&[(1.08495, 1.08505), (1.08505, 1.08515)]);
    let rally_mid = Bar::ohlcv(60_000, 1.08500, 1.08510, 1.08500, 1.08510, 0.0);
    let sell_limit = || ord(OrderKind::Limit, -1, 100_000.0, Some(1.08510));
    assert_eq!(FillModelBar.fill_price(&mut sell_limit(), &rally_mid), Some(1.08510));
    assert_eq!(on_side(sell_limit(), &rally_mid, &rally), None, "the bid never reached it");

    // a sell stop at 1.08480 fires when the BID reaches it (the mid is half a pip above)
    let fall = sides(&[(1.08495, 1.08505), (1.08480, 1.08490)]);
    let fall_mid = Bar::ohlcv(60_000, 1.08500, 1.08500, 1.08485, 1.08485, 0.0);
    let sell_stop = || ord(OrderKind::Stop, -1, 100_000.0, Some(1.08480));
    assert_eq!(FillModelBar.fill_price(&mut sell_stop(), &fall_mid), None, "the mid's: late");
    assert_eq!(on_side(sell_stop(), &fall_mid, &fall), Some(1.08480));
    // its mirror: a buy stop at 1.08520 fires when the ASK reaches it
    let rise = sides(&[(1.08495, 1.08505), (1.08510, 1.08520)]);
    let rise_mid = Bar::ohlcv(60_000, 1.08500, 1.08515, 1.08500, 1.08515, 0.0);
    let buy_stop = || ord(OrderKind::Stop, 1, 100_000.0, Some(1.08520));
    assert_eq!(FillModelBar.fill_price(&mut buy_stop(), &rise_mid), None, "the mid's: late");
    assert_eq!(on_side(buy_stop(), &rise_mid, &rise), Some(1.08520));
}

/// No sides is the bar itself, and an auction keeps the traded bar: nothing a backtest replays
/// moves.
#[test]
fn without_sides_or_for_an_auction_the_bar_is_the_bar() {
    let bar = Bar::ohlcv(0, 100.0, 101.0, 99.0, 100.5, 1.0);
    let s = sides(&[(99.0, 101.0)]);
    for side in [1, -1] {
        assert!(std::ptr::eq(side_bar(side, OrderKind::Limit, &bar, None), &bar));
        for kind in [OrderKind::AuctionOpen, OrderKind::AuctionClose, OrderKind::AuctionOpenToLimit]
        {
            assert!(std::ptr::eq(side_bar(side, kind, &bar, Some(&s)), &bar), "{kind:?}");
        }
    }
    assert!(std::ptr::eq(side_bar(1, OrderKind::Stop, &bar, Some(&s)), &s.ask));
    assert!(std::ptr::eq(side_bar(-1, OrderKind::Stop, &bar, Some(&s)), &s.bid));
}

/// On a window of ONE quote the side law IS the tick tier's quote rule, kind by kind: the paper
/// book's quoted bars and the simulator's quote ticks agree on what a fill is.
#[test]
fn on_one_quote_the_side_law_is_the_tick_tiers_quote_rule() {
    let (bid, ask) = (0.28, 0.30);
    let tick = tick_bar(); // trades 0.30, bid 0.28 / ask 0.30
    let s = sides(&[(bid, ask)]);
    let cases: Vec<OrderResting> = [1, -1]
        .into_iter()
        .flat_map(|side| {
            [
                ord(OrderKind::Market, side, 10.0, None),
                ord(OrderKind::MarketClose, side, 10.0, None),
                ord(OrderKind::MarketToLimit, side, 10.0, None),
                ord(OrderKind::Limit, side, 10.0, Some(0.29)),
                ord(OrderKind::Limit, side, 10.0, Some(0.31)),
                ord(OrderKind::Limit, side, 10.0, Some(0.27)),
                ord(OrderKind::Stop, side, 10.0, Some(0.29)),
                ord(OrderKind::Stop, side, 10.0, Some(0.27)),
                ord(OrderKind::Stop, side, 10.0, Some(0.31)),
                trigger_ord(OrderKind::StopLimit, side, 10.0, 0.29, Some(0.31)),
                trigger_ord(OrderKind::StopLimit, side, 10.0, 0.29, Some(0.27)),
                trigger_ord(OrderKind::TakeProfit, side, 10.0, 0.29, None),
                trigger_ord(OrderKind::TakeProfit, side, 10.0, 0.31, Some(0.295)),
                OrderResting {
                    trail: Some(0.01),
                    extreme: Some(0.30),
                    ..ord(OrderKind::Trailing, side, 10.0, None)
                },
                OrderResting {
                    trail: Some(0.05),
                    extreme: Some(0.30),
                    ..ord(OrderKind::Trailing, side, 10.0, None)
                },
                trailing_limit(side, 10.0, 0.30, 0.01, 0.02),
                trailing_take_profit(side, 10.0, 0.26, 0.01, None),
                trailing_take_profit(side, 10.0, 0.32, 0.01, Some(0.005)),
            ]
        })
        .collect();
    for order in cases {
        let (mut by_side, mut by_tick) = (order.clone(), order.clone());
        let bar = side_bar(order.side, order.kind, &tick, Some(&s)).clone();
        let side_fill = FillModelBar.fill_price(&mut by_side, &bar);
        let tick_fill = FillModelTick.fill_price(&mut by_tick, &tick, QUOTE);
        let what = format!("{:?} side {} at {:?}", order.kind, order.side, order.price);
        assert_eq!(side_fill, tick_fill, "{what}");
        assert_eq!(
            (by_side.kind, by_side.price, by_side.limit, by_side.extreme),
            (by_tick.kind, by_tick.price, by_tick.limit, by_tick.extreme),
            "{what}: the order after"
        );
    }
}

fn book() -> L2Book {
    let mut b = L2Book::new(0.01);
    // asks 0.30 x100, 0.31 x100, 0.35 x1000 ; bids 0.28 x100, 0.27 x100
    b.apply_snapshot(
        1,
        &[L2BookLevel::new(0.28, 100.0), L2BookLevel::new(0.27, 100.0)],
        &[
            L2BookLevel::new(0.30, 100.0),
            L2BookLevel::new(0.31, 100.0),
            L2BookLevel::new(0.35, 1000.0),
        ],
    );
    b
}

fn ord(kind: OrderKind, side: i32, size: f64, price: Option<f64>) -> OrderResting {
    OrderResting { price, ..OrderResting::new(kind, side, size) }
}

/// The quote of [`tick_bar`]'s tick, `(bid, ask)`: its ask is the TOP of book.
const QUOTE: Option<(f64, f64)> = Some((0.28, 0.30));

/// [`FillModelL2Book::fill_price_book_valued`] on [`QUOTE`] at the default linear unit.
fn l2(order: &mut OrderResting, bar: &Bar, book: Option<&L2Book>) -> Option<f64> {
    FillModelL2Book.fill_price_book_valued(order, bar, QUOTE, book, ContractValue::default())
}

/// A tick bar whose quoted ask ([`QUOTE`]) is the TOP of book — the price the L1 tier fills any
/// size at. The whole point of the L2 tier is that this is not what a real taker pays.
fn tick_bar() -> Bar {
    Bar {
        timestamp: 1_000,
        open: 0.30,
        high: 0.30,
        low: 0.30,
        close: 0.30,
        volume: 0.0,
        symbol: None,
    }
}

/// THE bug, as a test: the L1 tier fills 250 shares at the top of book; the L2 tier charges
/// the walk. A 250-share buy must pay the 0.30/0.31/0.35 ladder, not 0.30 flat.
#[test]
fn a_taker_pays_the_walk_not_the_top_of_book() {
    let (b, bar) = (book(), tick_bar());
    let mut o = ord(OrderKind::Market, 1, 250.0, None);
    assert_eq!(
        FillModelTick.fill_price(&mut o, &bar, QUOTE),
        Some(0.30),
        "L1: any size at the top"
    );

    let got = l2(&mut o, &bar, Some(&b)).unwrap();
    let want = (0.30 * 100.0 + 0.31 * 100.0 + 0.35 * 50.0) / 250.0;
    assert!((got - want).abs() < 1e-12, "{got} vs {want}");
    assert!(got > 0.30, "the walk is strictly worse than the top of book");
}

/// On an INVERSE contract the walk's price is the HARMONIC average of the levels it takes (each
/// level costs its coins, `q/p`): 250 dollars across 0.30/0.31/0.35 pay `250 / Σ(q/p)`, below
/// the arithmetic VWAP the walk charged before. A linear contract at any unit is the walk itself.
#[test]
fn an_inverse_taker_pays_the_harmonic_walk() {
    let (b, bar) = (book(), tick_bar());
    let inverse = ContractValue::inverse(1.0);
    let mut o = ord(OrderKind::Market, 1, 250.0, None);
    let got =
        FillModelL2Book.fill_price_book_valued(&mut o, &bar, QUOTE, Some(&b), inverse).unwrap();
    let want = 250.0 / (100.0 / 0.30 + 100.0 / 0.31 + 50.0 / 0.35);
    assert!((got - want).abs() < 1e-12, "{got} vs {want}");
    let arithmetic = (0.30 * 100.0 + 0.31 * 100.0 + 0.35 * 50.0) / 250.0;
    assert!(arithmetic - got > 1e-4, "the arithmetic VWAP {arithmetic} overcharges {got}");
    let mut l = ord(OrderKind::Market, 1, 250.0, None);
    let linear = FillModelL2Book.fill_price_book_valued(
        &mut l,
        &bar,
        QUOTE,
        Some(&b),
        ContractValue::linear(10.0),
    );
    assert_eq!(linear, l2(&mut o, &bar, Some(&b)));
}

/// One share still pays the top of book — the tier is not a blanket haircut, it is a walk.
#[test]
fn a_single_share_still_fills_at_the_best_level() {
    let (b, bar) = (book(), tick_bar());
    let mut o = ord(OrderKind::Market, 1, 1.0, None);
    assert_eq!(l2(&mut o, &bar, Some(&b)), Some(0.30));
    // and a sell walks the BID side
    let mut s = ord(OrderKind::Market, -1, 1.0, None);
    assert_eq!(l2(&mut s, &bar, Some(&b)), Some(0.28));
}

/// Depth the book never showed is never filled — the order waits instead.
#[test]
fn size_beyond_the_displayed_depth_does_not_fill() {
    let (b, bar) = (book(), tick_bar());
    let mut o = ord(OrderKind::Market, 1, 5_000.0, None);
    assert_eq!(l2(&mut o, &bar, Some(&b)), None, "1,200 displayed cannot honour 5,000");
    // ...and the L1 tier would happily have filled all 5,000 at 0.30
    assert_eq!(FillModelTick.fill_price(&mut o, &bar, QUOTE), Some(0.30));
}

/// A marketable limit crosses only up to its own price; a limit the book has moved away from
/// does NOT fill and therefore rests. This is the "booked, not filled" outcome.
#[test]
fn a_limit_fills_only_from_liquidity_inside_its_own_price_and_rests_otherwise() {
    let (b, bar) = (book(), tick_bar());
    // marketable at 0.31, 150 shares: 100 @ 0.30 + 50 @ 0.31
    let mut o = ord(OrderKind::Limit, 1, 150.0, Some(0.31));
    let got = l2(&mut o, &bar, Some(&b)).unwrap();
    let want = (0.30 * 100.0 + 0.31 * 50.0) / 150.0;
    assert!((got - want).abs() < 1e-12, "{got} vs {want}");

    // 250 shares at 0.31: only 200 are inside the limit -> no fill, the order rests
    let mut big = ord(OrderKind::Limit, 1, 250.0, Some(0.31));
    assert_eq!(l2(&mut big, &bar, Some(&b)), None);

    // a limit below the whole ask side never crosses
    let mut away = ord(OrderKind::Limit, 1, 10.0, Some(0.25));
    assert_eq!(l2(&mut away, &bar, Some(&b)), None);
}

/// With no book the tier IS the L1 tier — byte for byte, including the trigger bookkeeping.
#[test]
fn bookless_is_exactly_the_tick_tier() {
    let bar = tick_bar();
    for kind in [OrderKind::Market, OrderKind::MarketClose, OrderKind::Limit, OrderKind::Stop] {
        let price = (kind != OrderKind::Market).then_some(0.29);
        let mut a = ord(kind, 1, 10.0, price);
        let mut c = ord(kind, 1, 10.0, price);
        assert_eq!(
            l2(&mut a, &bar, None),
            FillModelTick.fill_price(&mut c, &bar, QUOTE),
            "{kind:?}"
        );
        assert_eq!(a.extreme, c.extreme, "{kind:?}: trigger bookkeeping must match too");
    }
}

/// A triggered stop is priced as the taker it is, but its TRIGGER decision is untouched.
#[test]
fn a_stop_keeps_the_l1_trigger_and_gains_the_walk_price() {
    let (b, bar) = (book(), tick_bar());
    // buy-stop at 0.29: ask 0.30 >= 0.29 -> triggered by the L1 law
    let mut hit = ord(OrderKind::Stop, 1, 250.0, Some(0.29));
    let got = l2(&mut hit, &bar, Some(&b)).unwrap();
    assert!((got - (0.30 * 100.0 + 0.31 * 100.0 + 0.35 * 50.0) / 250.0).abs() < 1e-12);
    // buy-stop at 0.40: ask 0.30 < 0.40 -> NOT triggered, and the book cannot override that
    let mut miss = ord(OrderKind::Stop, 1, 10.0, Some(0.40));
    assert_eq!(l2(&mut miss, &bar, Some(&b)), None);
}

fn trigger_ord(kind: OrderKind, side: i32, size: f64, t: f64, l: Option<f64>) -> OrderResting {
    OrderResting { limit: l, ..ord(kind, side, size, Some(t)) }
}

/// The quote law (bid 0.28 / ask 0.30): the stop-limit triggers as a stop, the take-profit as a
/// limit; the limit part fills at the quote within L and otherwise rests as the `Limit` at L.
#[test]
fn a_stop_limit_and_a_take_profit_trigger_and_fill_on_the_quote() {
    let bar = tick_bar();
    let (stop_limit, take_profit) = (OrderKind::StopLimit, OrderKind::TakeProfit);
    for (case, kind, side, t, l, fill, rests) in [
        ("sl buy, ask within L", stop_limit, 1, 0.29, Some(0.31), Some(0.30), false),
        ("sl buy, ask above L: rests", stop_limit, 1, 0.29, Some(0.295), None, true),
        ("sl buy, not triggered", stop_limit, 1, 0.31, Some(0.32), None, false),
        ("sl sell, bid within L", stop_limit, -1, 0.29, Some(0.27), Some(0.28), false),
        ("mit buy, ask at or below T", take_profit, 1, 0.31, None, Some(0.30), false),
        ("mit buy, not touched", take_profit, 1, 0.29, None, None, false),
        ("lit sell, bid below L: rests", take_profit, -1, 0.27, Some(0.285), None, true),
    ] {
        let mut o = trigger_ord(kind, side, 10.0, t, l);
        assert_eq!(FillModelTick.fill_price(&mut o, &bar, QUOTE), fill, "{case}");
        let after = if rests { (OrderKind::Limit, l, None) } else { (kind, Some(t), l) };
        assert_eq!((o.kind, o.price, o.limit), after, "{case}");
    }
}

/// The tick tier's stop and stop-limit trigger is `vike_model::stop_trigger_reached` on the side's
/// quote (bid 0.28 / ask 0.30): a trigger exactly AT the quote fires, one a tick past it does not,
/// and a NaN trigger or quote fires nothing, for a buy and a sell alike.
#[test]
fn a_stop_triggers_at_the_quote_itself_and_never_on_nan() {
    let bar = tick_bar();
    let nan = Some((f64::NAN, f64::NAN));
    for (case, side, t, quote, fill) in [
        ("buy at the ask", 1, 0.30, QUOTE, Some(0.30)),
        ("buy a tick above the ask", 1, 0.31, QUOTE, None),
        ("buy, NaN trigger", 1, f64::NAN, QUOTE, None),
        ("buy, NaN quote", 1, 0.30, nan, None),
        ("sell at the bid", -1, 0.28, QUOTE, Some(0.28)),
        ("sell a tick below the bid", -1, 0.27, QUOTE, None),
        ("sell, NaN trigger", -1, f64::NAN, QUOTE, None),
        ("sell, NaN quote", -1, 0.28, nan, None),
    ] {
        let mut stop = ord(OrderKind::Stop, side, 10.0, Some(t));
        let got = FillModelTick.fill_price(&mut stop, &bar, quote);
        assert_eq!(got, fill, "stop, {case}");
        // its limit a tick through the trigger: a fired stop-limit fills at the quote
        let limit = Some(t + 0.01 * f64::from(side));
        let mut stop_limit = trigger_ord(OrderKind::StopLimit, side, 10.0, t, limit);
        let got = FillModelTick.fill_price(&mut stop_limit, &bar, quote);
        assert_eq!(got, fill, "stop-limit, {case}");
    }
}

/// The book walk is capped at L: depth the limit cannot cover rests the order as the `Limit` at
/// L; a take-profit with no limit walks uncapped.
#[test]
fn a_stop_limit_walks_the_book_up_to_its_limit_and_rests_beyond_it() {
    let (b, bar) = (book(), tick_bar());
    let mut fits = trigger_ord(OrderKind::StopLimit, 1, 150.0, 0.29, Some(0.31));
    let got = l2(&mut fits, &bar, Some(&b)).unwrap();
    assert!((got - (0.30 * 100.0 + 0.31 * 50.0) / 150.0).abs() < 1e-12, "{got}");

    let mut deep = trigger_ord(OrderKind::StopLimit, 1, 250.0, 0.29, Some(0.31));
    assert_eq!(l2(&mut deep, &bar, Some(&b)), None);
    assert_eq!((deep.kind, deep.price, deep.limit), (OrderKind::Limit, Some(0.31), None));

    let mut mit = trigger_ord(OrderKind::TakeProfit, 1, 250.0, 0.31, None);
    let got = l2(&mut mit, &bar, Some(&b)).unwrap();
    assert!((got - (0.30 * 100.0 + 0.31 * 100.0 + 0.35 * 50.0) / 250.0).abs() < 1e-12);
}

fn trailing_limit(side: i32, size: f64, extreme: f64, trail: f64, offset: f64) -> OrderResting {
    OrderResting {
        trail: Some(trail),
        extreme: Some(extreme),
        limit_offset: Some(offset),
        ..ord(OrderKind::TrailingLimit, side, size, None)
    }
}

/// The quote law (bid 0.28 / ask 0.30): the trailing-limit fires as the trailing stop does, its
/// limit is the stop less (a sell) or plus (a buy) its offset, and it fills at the quote within L,
/// else rests as the `Limit` at L; unfired, the extreme ratchets as the trailing stop's does.
#[test]
fn a_trailing_limit_fires_on_the_quote_and_fills_within_its_limit_or_rests() {
    let bar = tick_bar();
    let mut fits = trailing_limit(-1, 10.0, 0.30, 0.01, 0.02);
    assert_eq!(FillModelTick.fill_price(&mut fits, &bar, QUOTE), Some(0.28), "the bid, within L");
    assert_eq!((fits.kind, fits.limit), (OrderKind::TrailingLimit, Some(0.30 - 0.01 - 0.02)));

    let mut rests = trailing_limit(-1, 10.0, 0.30, 0.01, 0.005);
    assert_eq!(FillModelTick.fill_price(&mut rests, &bar, QUOTE), None, "the bid is below L");
    assert_eq!(
        (rests.kind, rests.price, rests.limit),
        (OrderKind::Limit, Some(0.30 - 0.01 - 0.005), None)
    );

    let mut waits = trailing_limit(-1, 10.0, 0.30, 0.03, 0.0);
    let mut plain = OrderResting { kind: OrderKind::Trailing, ..waits.clone() };
    assert_eq!(FillModelTick.fill_price(&mut waits, &bar, QUOTE), None);
    assert_eq!(FillModelTick.fill_price(&mut plain, &bar, QUOTE), None);
    assert_eq!((waits.kind, waits.extreme), (OrderKind::TrailingLimit, plain.extreme));
}

/// The book walk is capped at the limit set at the fire: depth inside it fills, depth beyond it
/// rests the order as the `Limit` at L.
#[test]
fn a_trailing_limit_walks_the_book_up_to_its_limit_and_rests_beyond_it() {
    let (b, bar) = (book(), tick_bar()); // asks 0.30 x100, 0.31 x100, 0.35 x1000
    // a buy trailing a low of 0.28 by 0.01 stops at 0.29; its limit is 0.29 + 0.025
    let mut fits = trailing_limit(1, 150.0, 0.28, 0.01, 0.025);
    let got = l2(&mut fits, &bar, Some(&b)).unwrap();
    assert!((got - (0.30 * 100.0 + 0.31 * 50.0) / 150.0).abs() < 1e-12, "{got}");

    let mut deep = trailing_limit(1, 250.0, 0.28, 0.01, 0.025);
    assert_eq!(l2(&mut deep, &bar, Some(&b)), None);
    let limit = 0.28 + 0.01 + 0.025;
    assert_eq!((deep.kind, deep.price, deep.limit), (OrderKind::Limit, Some(limit), None));
}

fn trailing_take_profit(
    side: i32,
    size: f64,
    extreme: f64,
    trail: f64,
    offset: Option<f64>,
) -> OrderResting {
    OrderResting {
        trail: Some(trail),
        extreme: Some(extreme),
        limit_offset: offset,
        ..ord(OrderKind::TrailingTakeProfit, side, size, None)
    }
}

/// The trailing take-profit's quote law (bid 0.28 / ask 0.30), the mirror of the trailing stop's:
/// a sell trailing a low of 0.26 by 0.01 fires on the bid, at the bid; by 0.05 it does not, and its
/// low stays; a buy trailing a high of 0.32 fires on the ask. On L2 a limit-offset one walks the
/// book capped at its limit and rests as the `Limit` there when the depth cannot cover it.
#[test]
fn a_trailing_take_profit_fires_on_the_quote_from_the_favourable_side() {
    let bar = tick_bar();
    let mut sell = trailing_take_profit(-1, 10.0, 0.26, 0.01, None);
    assert_eq!(FillModelTick.fill_price(&mut sell, &bar, QUOTE), Some(0.28));
    let mut far = trailing_take_profit(-1, 10.0, 0.26, 0.05, None);
    assert_eq!(FillModelTick.fill_price(&mut far, &bar, QUOTE), None);
    assert_eq!(far.extreme, Some(0.26), "the bid is above the low: it stays");
    let mut buy = trailing_take_profit(1, 10.0, 0.32, 0.01, Some(0.005));
    assert_eq!(FillModelTick.fill_price(&mut buy, &bar, QUOTE), Some(0.30), "the ask, within L");
    let mut waits = trailing_take_profit(1, 10.0, 0.32, 0.05, None);
    assert_eq!(FillModelTick.fill_price(&mut waits, &bar, QUOTE), None);
    assert_eq!(waits.extreme, Some(0.32));

    let b = book(); // asks 0.30 x100, 0.31 x100, 0.35 x1000
    let mut fits = trailing_take_profit(1, 150.0, 0.32, 0.01, Some(0.005));
    let got = l2(&mut fits, &bar, Some(&b)).unwrap();
    assert!((got - (0.30 * 100.0 + 0.31 * 50.0) / 150.0).abs() < 1e-12, "{got}");
    let mut deep = trailing_take_profit(1, 250.0, 0.32, 0.01, Some(0.005));
    assert_eq!(l2(&mut deep, &bar, Some(&b)), None);
    assert_eq!(deep.kind, OrderKind::Limit, "rests as the Limit at its limit");
}

/// On the quote a percent trail of 10 at an extreme of 0.5 is the price trail of 0.05 there.
#[test]
fn a_percent_trail_on_the_quote_is_the_price_trail_of_its_distance() {
    let bar = tick_bar();
    for side in [-1, 1] {
        let by = |trail, trail_percent| OrderResting {
            trail,
            trail_percent,
            extreme: Some(0.5),
            ..ord(OrderKind::Trailing, side, 10.0, None)
        };
        let (mut price, mut percent) = (by(Some(0.05), None), by(None, Some(10.0)));
        assert_eq!(
            FillModelTick.fill_price(&mut price, &bar, QUOTE),
            FillModelTick.fill_price(&mut percent, &bar, QUOTE),
            "{side}"
        );
        assert_eq!(price.extreme, percent.extreme, "{side}");
    }
}

/// A stop the quote does not fire is adjusted when the quote reaches its level (a sell stop at 0.20
/// adjusted at 0.25 by the bid 0.28), and a discretionary limit is judged at its discretion on L1
/// and on L2 (a buy at 0.29 with 0.025 of discretion lifts the 0.30 ask; the plain one does not).
#[test]
fn a_stop_adjusts_and_a_discretionary_limit_reaches_on_the_quote_and_the_book() {
    let bar = tick_bar();
    let adjust = Some(Box::new(vike_model::OrderStopAdjust {
        at: 0.25,
        to: vike_model::OrderStopAdjustTo::Stop { stop: 0.22 },
    }));
    let mut stop = OrderResting { adjust, ..ord(OrderKind::Stop, -1, 10.0, Some(0.20)) };
    assert_eq!(FillModelTick.fill_price(&mut stop, &bar, QUOTE), None);
    assert_eq!((stop.kind, stop.price, stop.adjust), (OrderKind::Stop, Some(0.22), None));

    let limit =
        |d| OrderResting { discretionary_amount: d, ..ord(OrderKind::Limit, 1, 150.0, Some(0.29)) };
    assert_eq!(FillModelTick.fill_price(&mut limit(None), &bar, QUOTE), None);
    assert_eq!(FillModelTick.fill_price(&mut limit(Some(0.025)), &bar, QUOTE), Some(0.30));
    let got = l2(&mut limit(Some(0.025)), &bar, Some(&book()));
    let want = (0.30 * 100.0 + 0.31 * 50.0) / 150.0;
    assert!((got.unwrap() - want).abs() < 1e-12, "{got:?}");
}

/// On L1 a market-to-limit is the market order it starts as (it crosses the quote, or takes the
/// open with no quote), and an auction clears at the traded price, never across the quote.
#[test]
fn on_l1_a_market_to_limit_crosses_the_quote_and_an_auction_takes_the_traded_price() {
    let bar = tick_bar(); // trades 0.30, bid 0.28 / ask 0.30
    let mut mtl = ord(OrderKind::MarketToLimit, -1, 10.0, None);
    assert_eq!(FillModelTick.fill_price(&mut mtl, &bar, QUOTE), Some(0.28), "a sell hits the bid");
    let mut mtl = ord(OrderKind::MarketToLimit, 1, 10.0, None);
    assert_eq!(FillModelTick.fill_price(&mut mtl, &bar, None), Some(0.30), "the open");
    let mut to_limit = ord(OrderKind::AuctionOpenToLimit, 1, 5_000.0, None);
    let to_limit_l2 = l2(&mut to_limit, &bar, Some(&book()));
    assert_eq!(to_limit_l2, Some(0.30), "the opening auction's market-to-limit: the traded price");
    for kind in [OrderKind::AuctionOpen, OrderKind::AuctionClose] {
        let mut sell = ord(kind, -1, 10.0, None);
        assert_eq!(FillModelTick.fill_price(&mut sell, &bar, QUOTE), Some(0.30), "{kind:?}");
        let mut loo = ord(kind, 1, 10.0, Some(0.29));
        assert_eq!(FillModelTick.fill_price(&mut loo, &bar, QUOTE), None, "{kind:?}: passed");
        // the L2 tier does not walk the book for an auction
        let mut big = ord(kind, 1, 5_000.0, None);
        assert_eq!(l2(&mut big, &bar, Some(&book())), Some(0.30));
    }
}

/// On L2 a market-to-limit takes the best opposite level only, at its price: covered, it fills
/// there; not covered, the WHOLE order rests as the `Limit` at that price; an empty side leaves
/// it waiting as it was.
#[test]
fn on_l2_a_market_to_limit_takes_the_best_level_or_rests_whole_as_its_limit() {
    let (b, bar) = (book(), tick_bar()); // asks 0.30 x100 …, bids 0.28 x100 …
    let mut fits = ord(OrderKind::MarketToLimit, 1, 100.0, None);
    assert_eq!(l2(&mut fits, &bar, Some(&b)), Some(0.30));
    let mut deep = ord(OrderKind::MarketToLimit, -1, 150.0, None);
    assert_eq!(l2(&mut deep, &bar, Some(&b)), None);
    assert_eq!((deep.kind, deep.price, deep.limit), (OrderKind::Limit, Some(0.28), None));
    let mut empty = L2Book::new(0.01);
    empty.apply_snapshot(1, &[L2BookLevel::new(0.28, 100.0)], &[]);
    let mut waits = ord(OrderKind::MarketToLimit, 1, 10.0, None);
    assert_eq!(l2(&mut waits, &bar, Some(&empty)), None);
    assert_eq!((waits.kind, waits.limit), (OrderKind::MarketToLimit, None));
}

/// The path walk, trail 2, a sell waiting for 104 (vike-simulator's `tests/laws/trailing_activation.rs`
/// and `tests/laws/trailing_limit_law.rs` drive it through every lane): activated at the open
/// 104.5, up to 106, down through P 104. A trailing stop fills at P; a trailing limit with an
/// offset of 1 fills there too (L 103 reached). On a bar that opens at 102, past L, and only
/// gets back to 102.5, the trailing limit rests as the `Limit` at 103.
#[test]
fn the_path_walk_activates_ratchets_and_fires_on_one_bar() {
    let walk = |kind: OrderKind| {
        let fresh = || OrderResting {
            trail: Some(2.0),
            activation: Some(104.0),
            limit_offset: (kind == OrderKind::TrailingLimit).then_some(1.0),
            ..OrderResting::new(kind, -1, 1.0)
        };
        let mut one_bar = fresh();
        let fired =
            trailing_path_fill(&mut one_bar, &Bar::ohlcv(0, 104.5, 106.0, 100.0, 101.0, 1.0));
        let mut o = fresh();
        assert_eq!(
            trailing_path_fill(&mut o, &Bar::ohlcv(0, 104.5, 106.0, 104.5, 105.5, 1.0)),
            None
        );
        assert_eq!(o.extreme, Some(106.0), "{kind:?}: activated and ratcheted, not fired");
        let gap = trailing_path_fill(&mut o, &Bar::ohlcv(1, 102.0, 102.5, 100.0, 101.0, 1.0));
        (fired, gap, o.kind, o.price)
    };
    assert_eq!(walk(OrderKind::Trailing), (Some(104.0), Some(102.0), OrderKind::Trailing, None));
    let rests = (Some(104.0), None, OrderKind::Limit, Some(103.0));
    assert_eq!(walk(OrderKind::TrailingLimit), rests);
}

/// With no activation a trailing order starts from a mark above 0, and has none to start from otherwise (its
/// caller refuses it); with an activation it starts only from a mark above 0 that has reached the level, else it
/// waits unarmed. A sell's level is reached from above it, a buy's from below.
#[test]
fn a_trailing_seed_is_a_mark_above_zero_that_reached_its_level() {
    assert_eq!(trailing_seed(-1, Some(100.0), None), Some(100.0));
    assert_eq!(trailing_seed(-1, None, None), None, "no mark: nothing to trail from");
    assert_eq!(trailing_seed(1, Some(0.0), None), None, "a mark of 0 is none");
    assert_eq!(trailing_seed(1, Some(-1.0), None), None);
    assert!(trailing_seed(-1, Some(f64::NAN), None).is_some_and(f64::is_nan), "a NaN mark is kept");
    assert_eq!(trailing_seed(-1, Some(105.0), Some(104.0)), Some(105.0), "a sell past its level");
    assert_eq!(trailing_seed(-1, Some(103.0), Some(104.0)), None, "short of it: waits");
    assert_eq!(trailing_seed(1, Some(99.0), Some(100.0)), Some(99.0), "a buy past its level");
    assert_eq!(trailing_seed(1, Some(101.0), Some(100.0)), None);
    assert_eq!(trailing_seed(1, Some(0.0), Some(100.0)), None, "a mark of 0 reaches nothing");
    assert_eq!(trailing_seed(-1, None, Some(-5.0)), None, "nor does none");
}

// The shared law's own refusals are pinned beside the law itself:
// `crates/vike-marketdata/src/orderbook/walk_tests.rs`'s
// `book_taker_price_refuses_rather_than_inventing_liquidity`.
