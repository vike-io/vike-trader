//! The resting record: its size, the maker rule, its byte-identical serde, its release, and the kind
//! each request rests as (`OrderResting::from_request`).

use super::*;

/// `OrderResting` rests in the live core's conditional book too, where commissions are the venue's: what
/// only a simulator needs to know about an order lives in that simulator's own side table, keyed by
/// `qid` (`vike_simulator::OrderBrokerSimulator`'s `order_commissions`), never here. Growing it is a decision, not a side
/// effect: the attributes wave (decision 0267) took it from 176 to 224 bytes (the discretion and the
/// percent trail, 16 each; the price condition's venue inside `release`, 8; the adjustment BOXED, 8,
/// where inline it would cost 48; all-or-none fits the padding); the order ids (decision 0313) to 232, the
/// strategy's id (`OrderResting::strategy_id`, 8), so a fill of the simulator names its order by one field read
/// where a lookup per fill cost the simulator's speed rows; the price condition's venue typed (`Option<Venue>`, one
/// byte in the padding where `Option<Symbol>` took 8) brought it back to 224.
#[test]
fn a_working_order_is_224_bytes() {
    assert_eq!(std::mem::size_of::<OrderResting>(), 224);
}

/// Only a `Limit` books as a maker: a `LimitClose` has rested too, and it books as a taker, and so
/// does a stop-limit or take-profit until it rests as the `Limit` at its limit.
#[test]
fn only_a_limit_books_as_a_maker() {
    use OrderKind::{
        AuctionClose, AuctionOpen, Limit, LimitClose, Market, MarketClose, MarketToLimit, Stop,
        StopLimit, TakeProfit, Trailing, TrailingLimit,
    };
    for (kind, maker) in [
        (Market, false),
        (MarketClose, false),
        (LimitClose, false),
        (Limit, true),
        (Stop, false),
        (Trailing, false),
        (StopLimit, false),
        (TakeProfit, false),
        (MarketToLimit, false),
        (AuctionOpen, false),
        (AuctionClose, false),
        (TrailingLimit, false),
        (OrderKind::TrailingTakeProfit, false),
        (OrderKind::AuctionOpenToLimit, false),
    ] {
        assert_eq!(OrderResting::new(kind, 1, 1.0).books_as_maker(), maker, "{kind:?}");
    }
    let mut rested = OrderResting { limit: Some(99.0), ..OrderResting::new(StopLimit, 1, 1.0) };
    rested.rest_as_limit();
    assert!(rested.books_as_maker());
    // a discretionary limit takes liquidity inside its discretion: a taker
    let discretionary =
        OrderResting { discretionary_amount: Some(0.5), ..OrderResting::new(Limit, 1, 1.0) };
    assert!(!discretionary.books_as_maker());
}

/// The attributes wave's compatibility pin: a working order and a request with none of the wave's
/// keys serialize to EXACTLY the bytes they had before the fields existed (pinned against literals,
/// a release whose condition names no venue included), and each key, once set, rides LAST.
#[test]
fn working_order_without_the_attribute_fields_is_byte_identical() {
    let limit = OrderResting { price: Some(100.0), ..OrderResting::new(OrderKind::Limit, 1, 2.0) };
    let js = serde_json::to_string(&limit).unwrap();
    assert_eq!(
        js,
        r#"{"kind":"limit","side":1,"size":2.0,"price":100.0,"trail":null,"extreme":null,"weight":0.0,"stop":null}"#
    );
    let cond = OrderReleasePrice {
        symbol: vike_marketdata::Symbol::from("BTCUSDT"),
        level: 100.0,
        side: OrderReleasePriceSide::Above,
        venue: None,
    };
    let held =
        OrderResting { release: Some(OrderRelease { at: 1, price: Some(cond) }), ..limit.clone() };
    let hjs = serde_json::to_string(&held).unwrap();
    assert!(
        hjs.ends_with(
            r#""release":{"at":1,"price":{"symbol":"BTCUSDT","level":100.0,"side":"above"}}}"#
        ),
        "{hjs}"
    );
    let set = OrderResting {
        all_or_none: true,
        discretionary_amount: Some(0.5),
        trail_percent: Some(1.5),
        adjust: Some(Box::new(OrderStopAdjust {
            at: 110.0,
            to: OrderStopAdjustTo::Stop { stop: 100.0 },
        })),
        ..limit
    };
    let sjs = serde_json::to_string(&set).unwrap();
    assert!(
        sjs.ends_with(
            r#""stop":null,"all_or_none":true,"discretionary_amount":0.5,"trail_percent":1.5,"adjust":{"at":110.0,"to":{"stop":{"stop":100.0}}}}"#
        ),
        "{sjs}"
    );
    assert_eq!(serde_json::from_str::<OrderResting>(&sjs).unwrap(), set);
    for (kind, word) in [
        (OrderKind::TrailingTakeProfit, "trailing_take_profit"),
        (OrderKind::AuctionOpenToLimit, "auction_open_to_limit"),
    ] {
        assert_eq!(serde_json::to_string(&kind).unwrap(), format!("\"{word}\""), "{kind:?}");
    }
}

/// The request's twin: no new key, no new byte; the three new keys ride LAST; a target or an
/// attribute set with a term this build does not know REFUSES the record (`deny_unknown_fields`), and
/// so does a price condition naming a key it does not know.
#[test]
fn order_request_without_the_attribute_keys_is_byte_identical() {
    crate::test_support::in_table(|| {
        let plain = OrderRequest {
            order_client_id: crate::test_support::key("c1"),
            venue: crate::Venue::Ibkr,
            symbol: "AAPL".into(),
            side: 1,
            qty: 1.0,
            order_type: OrderType::Limit,
            price: Some(100.0),
            ..Default::default()
        };
        let js = serde_json::to_string(&plain).unwrap();
        for key in ["attributes", "trail_percent", "adjust"] {
            assert!(!js.contains(key), "{key} in {js}");
        }
        let attributed = OrderRequest {
            attributes: Some(OrderAttributes { all_or_none: true, ..Default::default() }),
            ..plain.clone()
        };
        let ajs = serde_json::to_string(&attributed).unwrap();
        assert!(ajs.ends_with(r#""attributes":{"all_or_none":true}}"#), "{ajs}");
        assert_eq!(serde_json::from_str::<OrderRequest>(&ajs).unwrap(), attributed);
        let trailing =
            OrderStopAdjustTo::Trailing { stop: 95.0, trail: None, trail_percent: Some(2.0) };
        let adjusted = OrderRequest {
            order_type: OrderType::Stop,
            price: None,
            trigger_price: Some(90.0),
            adjust: Some(OrderStopAdjust { at: 105.0, to: trailing }),
            side: -1,
            ..plain
        };
        let djs = serde_json::to_string(&adjusted).unwrap();
        assert!(
            djs.ends_with(
                r#""adjust":{"at":105.0,"to":{"trailing":{"stop":95.0,"trail_percent":2.0}}}}"#
            ),
            "{djs}"
        );
        assert_eq!(serde_json::from_str::<OrderRequest>(&djs).unwrap(), adjusted);
        let unknown_attribute = r#"{"all_or_none":true,"iceberg":true}"#;
        assert!(serde_json::from_str::<OrderAttributes>(unknown_attribute).is_err());
        for bad in [
            r#"{"at":105.0,"to":{"stop":{"stop":100.0,"limit":99.0}}}"#,
            r#"{"at":105.0,"to":{"bracket":{"stop":100.0}}}"#,
            r#"{"at":105.0,"to":{"stop":{"stop":100.0}},"once":true}"#,
        ] {
            assert!(serde_json::from_str::<OrderStopAdjust>(bad).is_err(), "{bad}");
        }
        let unknown = r#"{"symbol":"BTCUSDT","level":1.0,"side":"above","feed":"x"}"#;
        assert!(serde_json::from_str::<OrderReleasePrice>(unknown).is_err());
        let on = r#"{"symbol":"BTCUSDT","level":1.0,"side":"above","venue":"binance"}"#;
        let read: OrderReleasePrice = serde_json::from_str(on).unwrap();
        assert_eq!(read.venue.map(|v| v.to_string()).as_deref(), Some("binance"));
        assert_eq!(serde_json::to_string(&read).unwrap(), on, "a venue rides last");
    })
}

/// The limit compatibility pin: a working order with no limit serializes to EXACTLY the bytes it had
/// before the field existed (pinned against a literal), an old body reads back with no limit, and a
/// stop-limit carries its limit after the fields that were there.
#[test]
fn working_order_without_limit_is_byte_identical() {
    let stop = OrderResting { price: Some(100.0), ..OrderResting::new(OrderKind::Stop, -1, 2.0) };
    let js = serde_json::to_string(&stop).unwrap();
    assert_eq!(
        js,
        r#"{"kind":"stop","side":-1,"size":2.0,"price":100.0,"trail":null,"extreme":null,"weight":0.0,"stop":null}"#
    );
    let back: OrderResting = serde_json::from_str(&js).unwrap();
    assert_eq!(back, stop);
    assert_eq!(back.limit, None);

    let stop_limit = OrderResting { kind: OrderKind::StopLimit, limit: Some(99.0), ..stop };
    let sjs = serde_json::to_string(&stop_limit).unwrap();
    assert!(sjs.starts_with(r#"{"kind":"stop_limit","#), "{sjs}");
    assert!(sjs.ends_with(r#""stop":null,"limit":99.0}"#), "{sjs}");
    assert_eq!(serde_json::from_str::<OrderResting>(&sjs).unwrap(), stop_limit);
    assert_eq!(
        serde_json::to_string(&OrderKind::TakeProfit).unwrap(),
        r#""take_profit""#,
        "the stored word"
    );
}

/// The release compatibility pin: a working order with no release serializes to EXACTLY the bytes it
/// had before the field existed (pinned against a literal), an old body reads back with none, a
/// released order carries it LAST, and the three new kinds are their stored words.
#[test]
fn working_order_without_release_is_byte_identical() {
    let limit = OrderResting { price: Some(100.0), ..OrderResting::new(OrderKind::Limit, 1, 2.0) };
    let js = serde_json::to_string(&limit).unwrap();
    assert_eq!(
        js,
        r#"{"kind":"limit","side":1,"size":2.0,"price":100.0,"trail":null,"extreme":null,"weight":0.0,"stop":null}"#
    );
    let back: OrderResting = serde_json::from_str(&js).unwrap();
    assert_eq!((back.release, &back), (None, &limit));

    let held = OrderResting { release: Some(OrderRelease { at: 1_700, price: None }), ..limit };
    let hjs = serde_json::to_string(&held).unwrap();
    assert!(hjs.ends_with(r#""stop":null,"release":{"at":1700}}"#), "{hjs}");
    assert_eq!(serde_json::from_str::<OrderResting>(&hjs).unwrap(), held);
    for (kind, word) in [
        (OrderKind::MarketToLimit, "market_to_limit"),
        (OrderKind::AuctionOpen, "auction_open"),
        (OrderKind::AuctionClose, "auction_close"),
    ] {
        assert_eq!(serde_json::to_string(&kind).unwrap(), format!("\"{word}\""), "{kind:?}");
    }
}

/// The trailing compatibility pin: a trailing order with no activation and no offset serializes to
/// EXACTLY the bytes it had before the fields existed (pinned against a literal), an old body reads
/// back with neither, a set one rides LAST, in declaration order, and the new kind is its stored word.
#[test]
fn working_order_without_activation_or_offset_is_byte_identical() {
    let trailing = OrderResting {
        trail: Some(2.0),
        extreme: Some(100.0),
        ..OrderResting::new(OrderKind::Trailing, -1, 1.0)
    };
    let js = serde_json::to_string(&trailing).unwrap();
    assert_eq!(
        js,
        r#"{"kind":"trailing","side":-1,"size":1.0,"price":null,"trail":2.0,"extreme":100.0,"weight":0.0,"stop":null}"#
    );
    let back: OrderResting = serde_json::from_str(&js).unwrap();
    assert_eq!((back.activation, back.limit_offset, &back), (None, None, &trailing));

    let limited = OrderResting {
        kind: OrderKind::TrailingLimit,
        activation: Some(105.0),
        limit_offset: Some(0.5),
        ..trailing
    };
    let ljs = serde_json::to_string(&limited).unwrap();
    assert!(ljs.starts_with(r#"{"kind":"trailing_limit","#), "{ljs}");
    assert!(ljs.ends_with(r#""stop":null,"activation":105.0,"limit_offset":0.5}"#), "{ljs}");
    assert_eq!(serde_json::from_str::<OrderResting>(&ljs).unwrap(), limited);
    assert!(limited.is_limit_bounded() && !limited.books_as_maker());
    assert_eq!(limited.trailing_limit_at(98.0), 97.5, "a sell's limit sits below its stop");
    let buy = OrderResting { side: 1, ..limited };
    assert_eq!(buy.trailing_limit_at(98.0), 98.5, "a buy's above it");
}

/// `fill_limit` reads each limit-bounded kind's limit where it keeps it, and none for the rest: with
/// every limit field set (a fired order's), it is `Some` for exactly the kinds `is_limit_bounded` names.
#[test]
fn fill_limit_is_the_worst_price_the_order_may_fill_at() {
    let limit = OrderResting { price: Some(103.0), ..OrderResting::new(OrderKind::Limit, 1, 1.0) };
    assert_eq!(limit.fill_limit(), Some(103.0));
    let discretion = OrderResting { discretionary_amount: Some(0.5), ..limit.clone() };
    assert_eq!(discretion.fill_limit(), Some(103.5));
    let stop_limit = OrderResting {
        price: Some(100.0),
        limit: Some(101.0),
        ..OrderResting::new(OrderKind::StopLimit, 1, 1.0)
    };
    assert_eq!(stop_limit.fill_limit(), Some(101.0));
    let auction =
        OrderResting { price: Some(99.0), ..OrderResting::new(OrderKind::AuctionOpen, -1, 1.0) };
    assert_eq!(auction.fill_limit(), Some(99.0));
    assert_eq!(OrderResting::new(OrderKind::Market, 1, 1.0).fill_limit(), None);
    let stop = OrderResting { price: Some(100.0), ..OrderResting::new(OrderKind::Stop, 1, 1.0) };
    assert_eq!(stop.fill_limit(), None);
    for &kind in OrderKind::ALL {
        let fired = OrderResting {
            price: Some(100.0),
            limit: Some(101.0),
            limit_offset: Some(1.0),
            ..OrderResting::new(kind, 1, 1.0)
        };
        assert_eq!(fired.fill_limit().is_some(), fired.is_limit_bounded(), "{kind:?}");
    }
}

/// A held order is held strictly BEFORE its release instant and live from it on; an order with no
/// release is never held.
#[test]
fn an_order_is_held_until_its_release_and_live_from_it() {
    let none = |_: vike_marketdata::Symbol| None;
    let mut o = OrderResting::new(OrderKind::Market, 1, 1.0);
    assert!(!o.is_held(i64::MIN, none), "no release: never held");
    o.release = Some(OrderRelease { at: 1_000, price: None });
    assert!(o.is_held(999, none));
    assert!(!o.is_held(1_000, none), "live at the instant itself");
    assert!(!o.is_held(1_001, none));
    assert!(OrderRelease { at: 1_000, price: None }.holds(1_000, none));
    assert!(!OrderRelease { at: 1_000, price: None }.holds(999, none));
}

/// A CONDITIONAL release (time AND price): it holds only once the time has come AND its symbol's price
/// stands at or beyond the level on its side; an unknown or non-finite price releases nothing; the price
/// is not even asked before the time; and a time-only release ignores the lookup.
#[test]
fn a_conditional_release_holds_on_time_and_price_together() {
    let cond = |side| OrderReleasePrice {
        symbol: vike_marketdata::Symbol::from("BTCUSDT"),
        level: 100.0,
        side,
        venue: None,
    };
    let up = OrderRelease { at: 1_000, price: Some(cond(OrderReleasePriceSide::Above)) };
    let down = OrderRelease { at: 1_000, price: Some(cond(OrderReleasePriceSide::Below)) };
    let px = |p: f64| move |s: vike_marketdata::Symbol| (s == "BTCUSDT").then_some(p);
    assert!(up.holds(1_000, px(100.0)), "the level itself meets it");
    assert!(up.holds(1_000, px(101.0)) && !up.holds(1_000, px(99.9)));
    assert!(down.holds(1_000, px(100.0)) && down.holds(1_000, px(99.0)));
    assert!(!down.holds(1_000, px(100.1)));
    assert!(!up.holds(1_000, |_| None), "no price known: not released");
    assert!(!up.holds(1_000, px(f64::NAN)), "a price that is no number meets nothing");
    assert!(
        !up.holds(999, |_| panic!("the price is not asked before the time")),
        "the time alone holds it back"
    );
    let plain = OrderRelease { at: 1_000, price: None };
    assert!(plain.holds(1_000, |_| None), "a time-only release needs no price");

    // The wire shape: a time-only release keeps its bytes, a conditional one names its condition.
    assert_eq!(serde_json::to_string(&plain).unwrap(), r#"{"at":1000}"#);
    let js = serde_json::to_string(&up).unwrap();
    assert_eq!(js, r#"{"at":1000,"price":{"symbol":"BTCUSDT","level":100.0,"side":"above"}}"#);
    assert_eq!(serde_json::from_str::<OrderRelease>(&js).unwrap(), up);
    assert!(
        serde_json::from_str::<OrderReleasePrice>(r#"{"symbol":"X","level":1.0,"side":"up"}"#)
            .is_err(),
        "a side outside the two words is refused"
    );
}

/// Both trigger kinds reach their own working kind with the trigger as `price` and the limit as
/// `limit`; before this arm they fell through to a MARKET order. Every older arm is unchanged.
#[test]
fn a_stop_limit_and_a_take_profit_rest_as_their_own_kinds() {
    let req = |order_type, price| OrderRequest {
        side: 1,
        qty: 2.0,
        order_type,
        price,
        trigger_price: Some(101.0),
        weight: 0.5,
        ..Default::default()
    };
    for (order_type, price, kind) in [
        (OrderType::StopLimit, Some(100.0), OrderKind::StopLimit),
        (OrderType::TakeProfit, Some(100.0), OrderKind::TakeProfit),
        (OrderType::TakeProfit, None, OrderKind::TakeProfit),
    ] {
        let o = OrderResting::from_request(&req(order_type.clone(), price));
        assert_eq!(o.kind, kind, "{order_type}");
        assert_eq!((o.price, o.limit), (Some(101.0), price), "{order_type}");
        assert_eq!((o.side, o.size, o.weight, o.stop), (1, 2.0, 0.5, None), "{order_type}");
    }
    let stop = OrderResting::from_request(&req(OrderType::Stop, Some(100.0)));
    assert_eq!((stop.kind, stop.price, stop.limit), (OrderKind::Stop, Some(101.0), None));
    let market = OrderResting::from_request(&req(OrderType::Market, None));
    assert_eq!((market.kind, market.price, market.limit), (OrderKind::Market, None, None));
    let limit = OrderResting::from_request(&req(OrderType::Limit, Some(100.0)));
    assert_eq!((limit.kind, limit.price, limit.limit), (OrderKind::Limit, Some(100.0), None));
}

/// The wave-2 arms: an auction lifetime on a market or a limit order is its auction kind (a market
/// one unpriced whatever `price` it carries), a market-to-limit is its own kind, each carries the
/// protective `stop` the plain entries carry, and EVERY kind carries the request's release. An
/// auction lifetime on any other kind does not change it (the doors refuse that pair).
#[test]
fn the_auction_and_market_to_limit_entries_rest_as_their_own_kinds_and_every_kind_carries_its_release()
 {
    let release = Some(OrderRelease { at: 5_000, price: None });
    let req = |order_type, price, tif| OrderRequest {
        side: -1,
        qty: 3.0,
        order_type,
        price,
        trigger_price: Some(101.0),
        time_in_force: tif,
        weight: 0.5,
        stop: Some(110.0),
        release,
        ..Default::default()
    };
    use OrderKind::{AuctionClose, AuctionOpen, Limit, Market, MarketToLimit, Stop, StopLimit};
    use TimeInForce::{AtClose, AtOpen, Gtc};
    #[rustfmt::skip]
    let rows = [
        // (order_type, price, tif) → (kind, price, stop)
        (OrderType::Market, Some(99.0), AtOpen, (AuctionOpen, None, Some(110.0))),
        (OrderType::Limit, Some(99.0), AtOpen, (AuctionOpen, Some(99.0), Some(110.0))),
        (OrderType::Market, None, AtClose, (AuctionClose, None, Some(110.0))),
        (OrderType::Limit, Some(99.0), AtClose, (AuctionClose, Some(99.0), Some(110.0))),
        (OrderType::MarketToLimit, None, Gtc, (MarketToLimit, None, Some(110.0))),
        (OrderType::Stop, None, AtOpen, (Stop, Some(101.0), None)),
        (OrderType::StopLimit, Some(99.0), AtClose, (StopLimit, Some(101.0), None)),
        (OrderType::Limit, Some(99.0), Gtc, (Limit, Some(99.0), Some(110.0))),
        (OrderType::Market, None, Gtc, (Market, None, Some(110.0))),
    ];
    for (order_type, price, tif, want) in rows {
        let o = OrderResting::from_request(&req(order_type.clone(), price, tif));
        assert_eq!((o.kind, o.price, o.stop), want, "{order_type} {tif:?}");
        assert_eq!((o.side, o.size, o.weight), (-1, 3.0, 0.5), "{order_type} {tif:?}");
        assert_eq!(o.release, release, "{order_type} {tif:?} carries its release");
    }
    let trailing = OrderRequest {
        trail: Some(2.0),
        extreme: Some(100.0),
        ..req(OrderType::Market, None, Gtc)
    };
    assert_eq!(OrderResting::from_request(&trailing).release, release, "the trailing arm too");
    let now = OrderResting::from_request(&OrderRequest {
        release: None,
        ..req(OrderType::Limit, Some(1.0), Gtc)
    });
    assert_eq!(now.release, None);
}

/// The trailing kinds rest as their own kinds, the trigger price their activation and a
/// trailing_limit's offset carried; a `trail` on any other request keeps its backtest-only lowering
/// to a trailing stop with NO activation (its trigger price unread) and no offset, byte for byte.
#[test]
fn the_trailing_kinds_rest_as_their_own_kinds_with_their_activation() {
    let req = |order_type, trigger_price| OrderRequest {
        side: -1,
        qty: 2.0,
        order_type,
        trigger_price,
        trail: Some(3.0),
        extreme: Some(110.0),
        limit_offset: Some(0.5),
        weight: 0.5,
        ..Default::default()
    };
    use OrderKind::{Trailing, TrailingLimit};
    #[rustfmt::skip]
    let rows = [
        // (order_type, trigger price) → (kind, activation, limit offset)
        (OrderType::Trailing, Some(115.0), (Trailing, Some(115.0), None)),
        (OrderType::Trailing, None, (Trailing, None, None)),
        (OrderType::TrailingLimit, Some(115.0), (TrailingLimit, Some(115.0), Some(0.5))),
        (OrderType::TrailingLimit, None, (TrailingLimit, None, Some(0.5))),
        (OrderType::Market, Some(115.0), (Trailing, None, None)),
        (OrderType::Stop, Some(115.0), (Trailing, None, None)),
    ];
    for (order_type, trigger, want) in rows {
        let o = OrderResting::from_request(&req(order_type.clone(), trigger));
        assert_eq!((o.kind, o.activation, o.limit_offset), want, "{order_type} {trigger:?}");
        assert_eq!((o.price, o.trail, o.extreme), (None, Some(3.0), Some(110.0)), "{order_type}");
        assert_eq!((o.side, o.size, o.weight, o.limit), (-1, 2.0, 0.5, None), "{order_type}");
    }
}

/// A request of each term a plain order cannot carry, one at a time: every other field as a plain limit has it.
fn not_plain_requests() -> Vec<(&'static str, OrderRequest)> {
    let plain = |side, order_type, price| OrderRequest {
        side,
        qty: 2.0,
        order_type,
        price,
        ..Default::default()
    };
    let limit = || plain(1, OrderType::Limit, Some(100.0));
    let leg = OrderComboLeg { symbol: "X".into(), ratio: 1, limit: None };
    let adjust = OrderStopAdjust { at: 1.0, to: OrderStopAdjustTo::Stop { stop: 1.0 } };
    vec![
        ("a priced market", plain(1, OrderType::Market, Some(100.0))),
        ("a limit with no price", plain(1, OrderType::Limit, None)),
        ("a limit at no number", plain(1, OrderType::Limit, Some(f64::NAN))),
        ("a stop", OrderRequest { order_type: OrderType::Stop, ..limit() }),
        ("a lifetime", OrderRequest { time_in_force: TimeInForce::Ioc, ..limit() }),
        ("a trigger", OrderRequest { trigger_price: Some(1.0), ..limit() }),
        ("an expiry", OrderRequest { gtd_expiry: Some(1), ..limit() }),
        ("a parent", OrderRequest { parent_order_id: Some(OrderIdKey::EMPTY), ..limit() }),
        ("a link", OrderRequest { linked_order_ids: vec![OrderIdKey::EMPTY], ..limit() }),
        ("a list", OrderRequest { order_list_id: Some(OrderIdKey::EMPTY), ..limit() }),
        ("a contingency", OrderRequest { contingency_type: Some(ContingencyType::Oco), ..limit() }),
        ("a weight", OrderRequest { weight: 0.5, ..limit() }),
        ("a protective stop", OrderRequest { stop: Some(1.0), ..limit() }),
        ("a trail", OrderRequest { trail: Some(1.0), ..limit() }),
        ("an extreme", OrderRequest { extreme: Some(1.0), ..limit() }),
        ("on close", OrderRequest { on_close: true, ..limit() }),
        ("a combo leg", OrderRequest { combo_legs: vec![leg], ..limit() }),
        ("a visible size", OrderRequest { display_quantity: Some(1.0), ..limit() }),
        (
            "a release",
            OrderRequest { release: Some(OrderRelease { at: 1, price: None }), ..limit() },
        ),
        ("a limit offset", OrderRequest { limit_offset: Some(1.0), ..limit() }),
        (
            "a peg",
            OrderRequest {
                peg: Some(OrderPeg { anchor: OrderPegAnchor::Mid, offset: 0.0 }),
                ..limit()
            },
        ),
        ("an attribute", OrderRequest { attributes: Some(OrderAttributes::default()), ..limit() }),
        ("a percent trail", OrderRequest { trail_percent: Some(1.0), ..limit() }),
        ("an adjustment", OrderRequest { adjust: Some(adjust), ..limit() }),
    ]
}

/// A plain request (`OrderRequestPlain::write`'s) rests through `OrderResting::from_request_plain` as the full
/// dispatch rests it, a market and a limit on both sides, reduce-only or not (the flag is the caller's, and a book
/// sets it on the resting order after either lowering); and each term a plain order cannot carry, one at a time,
/// makes a request not plain (so a plain door's debug assertion would refuse it).
#[test]
fn a_plain_request_rests_as_the_full_dispatch_rests_it() {
    for (side, reduce_only) in [(1, false), (-1, false), (1, true), (-1, true)] {
        for (price, kind) in [(None, OrderKind::Market), (Some(100.0), OrderKind::Limit)] {
            let mut req = OrderRequest { side, qty: 2.0, reduce_only, ..Default::default() };
            let held = OrderRequestPlain::write(&mut req, price).expect("a plain order");
            assert!(held.is_plain() && held.reduce_only == reduce_only, "{kind:?}");
            let o = OrderResting::from_request_plain(held.lent());
            assert_eq!(o, OrderResting::from_request(&held), "{kind:?}");
            assert_eq!((o.kind, o.price, o.side, o.size), (kind, price, side, 2.0));
        }
    }
    for (what, req) in not_plain_requests() {
        assert!(!req.is_plain(), "{what}");
    }
}

/// **A plain limit whose price the gate's grid snapped off the finite numbers rests as the full dispatch rests it**
/// (`OrderRequest::is_plain_sent`, `sent_on_grid`'s infinity for a buy and NaN for a sell): it is no longer
/// `is_plain`, the doors behind the gate still take it, and `OrderResting::from_request_plain` answers what
/// `from_request` answers, compared by their words (a NaN equals nothing). Every term a plain order cannot carry
/// still refuses the request, at such a price too.
#[test]
fn a_plain_limit_the_grid_snapped_off_the_numbers_rests_as_the_full_dispatch_rests_it() {
    for side in [1, -1] {
        for price in [f64::INFINITY, f64::NAN, f64::NEG_INFINITY] {
            let req = OrderRequest {
                side,
                qty: 2.0,
                order_type: OrderType::Limit,
                price: Some(price),
                ..Default::default()
            };
            assert!(!req.is_plain() && req.is_plain_sent(), "{price}");
            // the engine's word behind its gate, where the request is held untyped
            let o = OrderResting::from_request_plain(OrderRequestPlain::promise(&req));
            let full = OrderResting::from_request(&req);
            assert_eq!(format!("{o:?}"), format!("{full:?}"), "{price}");
            assert_eq!((o.kind, o.side, o.size), (OrderKind::Limit, side, 2.0));
            assert_eq!(o.price.map(f64::to_bits), Some(price.to_bits()));
        }
    }
    for (what, req) in not_plain_requests() {
        // a limit at a NaN is the one of them that is a plain limit but for its price
        assert_eq!(req.is_plain_sent(), what == "a limit at no number", "{what}");
        let snapped = OrderRequest { price: Some(f64::INFINITY), ..req };
        let plain_limit = ["a limit with no price", "a limit at no number"].contains(&what);
        assert_eq!(snapped.is_plain_sent(), plain_limit, "{what} at an infinity");
    }
}

/// `OrderRequestPlain::write` is the one maker of a plain request. Over a request that carries ANY term (each one a
/// plain order cannot, one at a time, then all of them in one box) it leaves a plain market or a plain limit, every kind
/// field at the value a default request has; it keeps what an order of any kind has (id, symbol, side, size, time, the
/// reduce-only flag, margin mode, trigger source, account, delay label); and a limit at no finite number comes back NOT
/// held plain, written the same, for the full door to refuse.
#[test]
fn the_plain_writer_writes_every_kind_field_and_keeps_the_callers() {
    let leg = OrderComboLeg { symbol: "X".into(), ratio: 1, limit: None };
    let every_term = OrderRequest {
        order_client_id: crate::order_sessions_table::OrderSessions::new().parse("kept"),
        // not a default request's (`Venue::Sim`), so a writer that reset it would be seen
        venue: crate::Venue::Binance,
        symbol: "KEPT".into(),
        side: -1,
        qty: 3.0,
        timestamp: 7,
        margin_mode: Some(crate::MarginMode::Cash),
        trigger_by: Some(TriggerBy::Mark),
        account: Some(crate::accounts::account_keys::AccountLabel::Default),
        data_delay: Some(crate::StreamDelay::RealTime),
        order_type: OrderType::StopLimit,
        price: Some(1.0),
        trigger_price: Some(1.0),
        reduce_only: true,
        time_in_force: TimeInForce::Gtd,
        gtd_expiry: Some(9),
        parent_order_id: Some(OrderIdKey::EMPTY),
        linked_order_ids: vec![OrderIdKey::EMPTY],
        order_list_id: Some(OrderIdKey::EMPTY),
        contingency_type: Some(ContingencyType::Oco),
        weight: 0.5,
        stop: Some(1.0),
        trail: Some(1.0),
        extreme: Some(1.0),
        on_close: true,
        combo_legs: vec![leg],
        display_quantity: Some(1.0),
        release: Some(OrderRelease { at: 1, price: None }),
        limit_offset: Some(1.0),
        peg: Some(OrderPeg { anchor: OrderPegAnchor::Mid, offset: 0.0 }),
        attributes: Some(OrderAttributes::default()),
        trail_percent: Some(1.0),
        adjust: Some(OrderStopAdjust { at: 1.0, to: OrderStopAdjustTo::Stop { stop: 1.0 } }),
    };
    let cases = not_plain_requests().into_iter().chain([("every term", every_term)]);
    for (what, carried) in cases {
        for price in [None, Some(100.0)] {
            // what the writer must leave: the caller's fields, and a default request's everywhere else
            let want = OrderRequest {
                order_client_id: carried.order_client_id,
                venue: carried.venue,
                symbol: carried.symbol,
                side: carried.side,
                qty: carried.qty,
                timestamp: carried.timestamp,
                reduce_only: carried.reduce_only,
                margin_mode: carried.margin_mode,
                trigger_by: carried.trigger_by,
                account: carried.account,
                data_delay: carried.data_delay,
                order_type: if price.is_some() { OrderType::Limit } else { OrderType::Market },
                price,
                ..Default::default()
            };
            let mut req = carried.clone();
            let held =
                OrderRequestPlain::write(&mut req, price).expect("a market or a finite limit");
            assert!(held.is_plain(), "{what} {price:?}");
            assert_eq!(*held, want, "{what} {price:?}");
            // the owned holder is written the same, and gives its box back
            let boxed =
                OrderRequestPlain::write(Box::new(carried.clone()), price).expect("the same");
            assert_eq!(*boxed.into_inner(), want, "{what} {price:?}");
        }
        for no_number in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let mut req = carried.clone();
            let back = OrderRequestPlain::write(&mut req, Some(no_number)).expect_err("not plain");
            assert!(!back.is_plain(), "{what} {no_number}");
            assert_eq!(
                back.order_type,
                OrderType::Limit,
                "{what}: written as the limit it was asked as"
            );
            assert!(
                back.trigger_price.is_none()
                    && back.reduce_only == carried.reduce_only
                    && back.combo_legs.is_empty()
            );
        }
    }
}
