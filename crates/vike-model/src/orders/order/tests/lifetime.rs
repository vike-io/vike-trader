//! The lifetime: `TimeInForce`'s words and bytes, the lifetime rule, the expiry law, and
//! `OrderRequest`'s `Default` against its serde.

use super::*;
use crate::test_support::key;
use crate::time::MS_PER_DAY;

#[test]
fn time_in_force_defaults_gtc_and_serializes_screaming() {
    assert_eq!(TimeInForce::default(), TimeInForce::Gtc);
    assert_eq!(serde_json::to_string(&TimeInForce::Gtc).unwrap(), "\"GTC\"");
    assert_eq!(serde_json::to_string(&TimeInForce::Ioc).unwrap(), "\"IOC\"");
    assert_eq!(serde_json::to_string(&TimeInForce::Day).unwrap(), "\"DAY\"");
}

/// `TimeInForce::ALL` is a hand list, and this is what keeps it whole: `index` has one arm per
/// variant and no wildcard, so a new variant stops this file compiling until it gets an arm, and
/// then `ARMS` (the arm count) and `ALL` must grow with it.
#[test]
fn time_in_force_all_is_every_variant_in_declaration_order() {
    const ARMS: usize = 8;
    fn index(k: TimeInForce) -> usize {
        match k {
            TimeInForce::Gtc => 0,
            TimeInForce::Ioc => 1,
            TimeInForce::Fok => 2,
            TimeInForce::Gtd => 3,
            TimeInForce::Day => 4,
            TimeInForce::PostOnly => 5,
            TimeInForce::AtOpen => 6,
            TimeInForce::AtClose => 7,
        }
    }
    assert_eq!(TimeInForce::ALL.len(), ARMS, "ALL and the arms of `idx` disagree");
    for (i, &k) in TimeInForce::ALL.iter().enumerate() {
        // `index(ALL[i]) == i` gives `ALL[index(k)] == k` AND refuses a duplicate standing in for
        // a missing variant; the discriminant pins declaration order without trusting `index`.
        assert_eq!(index(k), i, "{k:?} is not at its own index of ALL");
        assert_eq!(TimeInForce::ALL[index(k)], k);
        assert_eq!(k as usize, i, "{k:?}: ALL is not in declaration order");
    }
}

/// Post-only is a VARIANT, not a field: the request keeps its size, a default request still
/// serializes `GTC`, and the new lifetime is the one journal/wire spelling `POST_ONLY` (the
/// journal reads an older record, which never names it, as `GTC`).
#[test]
fn post_only_is_a_variant_that_adds_no_bytes_to_the_request() {
    assert_eq!(std::mem::size_of::<TimeInForce>(), 1, "a fieldless enum is one byte");
    assert_eq!(serde_json::to_string(&TimeInForce::PostOnly).unwrap(), "\"POST_ONLY\"");
    assert_eq!(
        serde_json::from_str::<TimeInForce>("\"POST_ONLY\"").unwrap(),
        TimeInForce::PostOnly
    );
    let plain = serde_json::to_string(&OrderRequest::default()).unwrap();
    assert!(plain.contains("\"time_in_force\":\"GTC\""), "the default is unchanged: {plain}");
    let post_only = OrderRequest { time_in_force: TimeInForce::PostOnly, ..Default::default() };
    let back: OrderRequest =
        serde_json::from_str(&serde_json::to_string(&post_only).unwrap()).unwrap();
    assert_eq!(back.time_in_force, TimeInForce::PostOnly);
    // an older record, written before the variant existed, still reads back as GTC
    let old = plain.replace("\"GTC\"", "\"IOC\"");
    let old: OrderRequest = serde_json::from_str(&old).unwrap();
    assert_eq!(old.time_in_force, TimeInForce::Ioc);
}

/// The two auction lifetimes are appended variants too: still one byte, the journal/wire spellings
/// `AT_OPEN`/`AT_CLOSE`, a default request unchanged. An older build has neither name, so a record
/// carrying one is a rollback door (as `POST_ONLY` was), and `is_auction` is exactly these two.
#[test]
fn the_auction_lifetimes_are_appended_variants_that_add_no_bytes_to_the_request() {
    assert_eq!(std::mem::size_of::<TimeInForce>(), 1);
    for (t, wire) in [(TimeInForce::AtOpen, "\"AT_OPEN\""), (TimeInForce::AtClose, "\"AT_CLOSE\"")]
    {
        assert_eq!(serde_json::to_string(&t).unwrap(), wire);
        assert_eq!(serde_json::from_str::<TimeInForce>(wire).unwrap(), t);
    }
    let plain = serde_json::to_string(&OrderRequest::default()).unwrap();
    assert!(plain.contains("\"time_in_force\":\"GTC\""), "{plain}");
    let auctions: Vec<TimeInForce> =
        TimeInForce::ALL.iter().copied().filter(|t| t.is_auction()).collect();
    assert_eq!(auctions, [TimeInForce::AtOpen, TimeInForce::AtClose]);
}

/// The operator door: the five lifetimes plus `post-only` and the two auctions, any case, an
/// underscore for the hyphen too; anything else is refused naming the accepted words (never the
/// default `Gtc`).
#[test]
fn the_time_in_force_door_reads_the_eight_words_and_refuses_the_rest() {
    for &t in TimeInForce::ALL {
        assert_eq!(TimeInForce::parse(t.as_word()), Ok(t), "{t:?}");
        assert_eq!(TimeInForce::parse(&t.as_word().to_uppercase()), Ok(t), "{t:?} upper");
    }
    assert_eq!(TimeInForce::parse("  Post_Only "), Ok(TimeInForce::PostOnly));
    assert_eq!(TimeInForce::parse("at_open"), Ok(TimeInForce::AtOpen));
    assert_eq!(TimeInForce::parse("AT-CLOSE"), Ok(TimeInForce::AtClose));
    assert_eq!(TimeInForce::parse("gtc"), Ok(TimeInForce::Gtc));
    assert_eq!(TimeInForce::parse("day "), Ok(TimeInForce::Day), "trimmed");
    for bad in ["", "good-till-cancel", "postonly", "gtx", "opg", "moc", "atopen"] {
        let e = TimeInForce::parse(bad).expect_err(bad);
        let text = e.to_string();
        assert!(text.contains("gtc, ioc, fok, gtd, day, post-only, at-open, at-close"), "{text}");
    }
}

/// The lifetime rule both doors apply: a non-default lifetime is for a limit order, `gtd` needs a
/// future expiry, and nothing else takes one. The default `gtc` is never refused, whatever the kind.
#[test]
fn the_lifetime_rule_refuses_what_an_adapter_would_drop() {
    let now = 1_000_000;
    let limit = OrderType::Limit;
    // the default is everywhere legal
    for ot in [OrderType::Market, OrderType::Limit, OrderType::Stop, OrderType::MarketToLimit] {
        assert_eq!(lifetime_refusal(&ot, TimeInForce::Gtc, None, None, now), None, "{ot}");
    }
    // every lifetime is legal on a limit order (gtd with a future expiry)
    for &tif in TimeInForce::ALL.iter().filter(|t| **t != TimeInForce::Gtd) {
        assert_eq!(lifetime_refusal(&limit, tif, None, None, now), None, "{tif:?}");
    }
    assert_eq!(lifetime_refusal(&limit, TimeInForce::Gtd, Some(now + 1), None, now), None);
    // ...and on nothing else: the word would be dropped and the order would run without it
    for ot in [OrderType::Market, OrderType::Stop, OrderType::StopLimit, OrderType::MarketToLimit] {
        let why = lifetime_refusal(&ot, TimeInForce::PostOnly, None, None, now)
            .expect("refused")
            .to_string();
        assert!(why.contains("post-only") && why.contains("limit order"), "{ot}: {why}");
    }
    // gtd needs an expiry, in the future; nothing else takes one
    assert!(
        lifetime_refusal(&limit, TimeInForce::Gtd, None, None, now)
            .unwrap()
            .to_string()
            .contains("needs an expiry")
    );
    assert!(
        lifetime_refusal(&limit, TimeInForce::Gtd, Some(now), None, now)
            .unwrap()
            .to_string()
            .contains("not in the future")
    );
    assert!(
        lifetime_refusal(&limit, TimeInForce::Day, Some(now + 5), None, now)
            .unwrap()
            .to_string()
            .contains("belongs to time in force `gtd`")
    );
}

/// An auction lifetime belongs to a market OR a limit order (market-on-open, limit-on-close), `at-open`
/// to a market-to-limit too (the opening auction's market-to-limit), and to nothing else, and takes no
/// expiry: the auction is its deadline.
#[test]
fn the_lifetime_rule_admits_an_auction_on_a_market_or_a_limit_order_only() {
    let now = 1_000_000;
    let mtl = OrderType::MarketToLimit;
    assert_eq!(lifetime_refusal(&mtl, TimeInForce::AtOpen, None, None, now), None);
    let why = lifetime_refusal(&mtl, TimeInForce::AtClose, None, None, now)
        .expect("at-close")
        .to_string();
    assert!(why.contains("belongs to a market or a limit order; this"), "{why}");
    for tif in [TimeInForce::AtOpen, TimeInForce::AtClose] {
        for ot in [OrderType::Market, OrderType::Limit] {
            assert_eq!(lifetime_refusal(&ot, tif, None, None, now), None, "{ot} {tif:?}");
        }
        let unknown = OrderType::Unrecognized("moc".into());
        for ot in [
            OrderType::Stop,
            OrderType::StopLimit,
            OrderType::TakeProfit,
            OrderType::TrailingTakeProfit,
            unknown,
        ] {
            let why = lifetime_refusal(&ot, tif, None, None, now).expect("refused").to_string();
            assert!(why.contains("belongs to a market or a limit order"), "{ot} {tif:?}: {why}");
        }
        let why = lifetime_refusal(&OrderType::Market, tif, Some(now + 5), None, now)
            .unwrap()
            .to_string();
        assert!(why.contains("belongs to time in force `gtd`"), "{tif:?}: {why}");
    }
}

/// A release must be in the future, and a `gtd` order must outlive it; every other lifetime takes one
/// (a day order is anchored when it is released). An order with no release is judged as before.
#[test]
fn the_lifetime_rule_refuses_a_past_release_and_one_the_order_would_not_live_to_see() {
    let now = 1_000_000;
    let at = |t| Some(OrderRelease { at: t, price: None });
    let limit = OrderType::Limit;
    for &tif in TimeInForce::ALL.iter().filter(|t| **t != TimeInForce::Gtd) {
        assert_eq!(lifetime_refusal(&limit, tif, None, at(now + 1), now), None, "{tif:?}");
    }
    for ot in [OrderType::Market, OrderType::Stop, OrderType::StopLimit, OrderType::MarketToLimit] {
        assert_eq!(lifetime_refusal(&ot, TimeInForce::Gtc, None, at(now + 1), now), None, "{ot}");
    }
    let gtd =
        |expiry, release| lifetime_refusal(&limit, TimeInForce::Gtd, Some(expiry), release, now);
    assert_eq!(gtd(now + 10, at(now + 5)), None, "expires after its release");
    for (expiry, release) in [(now + 5, now + 5), (now + 5, now + 10)] {
        let why = gtd(expiry, at(release)).expect("refused").to_string();
        assert!(why.contains("would expire before it is released"), "{expiry} {release}: {why}");
    }
    // the instant itself, the past, and a modern clock written in SECONDS
    let wall = 1_700_000_000_000;
    for past in [wall, wall - 1, 1_700_000_000] {
        let why = lifetime_refusal(&limit, TimeInForce::Gtc, None, at(past), wall)
            .expect("refused")
            .to_string();
        assert!(why.contains("is not in the future"), "{past}: {why}");
    }
    // the lifetime's own refusal comes first
    let why = lifetime_refusal(&OrderType::Stop, TimeInForce::Ioc, None, at(now - 1), now)
        .unwrap()
        .to_string();
    assert!(why.contains("belongs to a limit order"), "{why}");
}

#[test]
fn gtc_ioc_fok_never_expire() {
    // deadline/anchor deliberately in the deep past — none of these ever expires. A post-only
    // order rests like GTC: it is judged once, at arrival. An auction order's deadline is its
    // auction, which the book that knows the session enforces.
    for tif in [
        TimeInForce::Gtc,
        TimeInForce::Ioc,
        TimeInForce::Fok,
        TimeInForce::PostOnly,
        TimeInForce::AtOpen,
        TimeInForce::AtClose,
    ] {
        assert!(
            !time_in_force_expired(tif, Some(1), 0, 10 * MS_PER_DAY),
            "{tif:?} must never expire by this predicate"
        );
    }
}

#[test]
fn gtd_expires_inclusively_at_the_deadline() {
    // before, at, after — inclusive boundary at `now == deadline`.
    assert!(!time_in_force_expired(TimeInForce::Gtd, Some(2_000), 0, 1_999), "before the deadline");
    assert!(
        time_in_force_expired(TimeInForce::Gtd, Some(2_000), 0, 2_000),
        "AT the deadline (inclusive)"
    );
    assert!(time_in_force_expired(TimeInForce::Gtd, Some(2_000), 0, 2_001), "after the deadline");
}

#[test]
fn gtd_without_a_deadline_never_expires() {
    assert!(!time_in_force_expired(TimeInForce::Gtd, None, 0, i64::MAX / 2));
}

/// The deadline is the expiry law as one number: `gtd` at its date, `day` at the next UTC midnight after its anchor,
/// and the law says expired exactly from it on, for every lifetime.
#[test]
fn the_deadline_is_the_first_instant_the_law_says_expired() {
    let anchor = 20_650 * MS_PER_DAY + 13 * 3_600_000;
    assert_eq!(time_in_force_deadline(TimeInForce::Gtd, Some(2_000), anchor), Some(2_000));
    assert_eq!(time_in_force_deadline(TimeInForce::Gtd, None, anchor), None);
    assert_eq!(time_in_force_deadline(TimeInForce::Day, None, anchor), Some(20_651 * MS_PER_DAY));
    assert_eq!(
        time_in_force_deadline(TimeInForce::Day, None, -1),
        Some(0),
        "before 1970: the day floors"
    );
    assert_eq!(
        time_in_force_deadline(TimeInForce::Day, None, i64::MAX),
        None,
        "no later day exists"
    );
    assert!(!time_in_force_expired(TimeInForce::Day, None, i64::MAX, i64::MAX));
    for &tif in TimeInForce::ALL {
        for gtd in [None, Some(2_000), Some(anchor + 5)] {
            match time_in_force_deadline(tif, gtd, anchor) {
                Some(at) => {
                    assert!(
                        !time_in_force_expired(tif, gtd, anchor, at - 1),
                        "{tif:?} {gtd:?}: alive before"
                    );
                    assert!(
                        time_in_force_expired(tif, gtd, anchor, at),
                        "{tif:?} {gtd:?}: expired at"
                    );
                }
                None => assert!(
                    !time_in_force_expired(tif, gtd, anchor, i64::MAX),
                    "{tif:?} {gtd:?}: never"
                ),
            }
        }
    }
}

#[test]
fn day_expires_when_now_crosses_the_utc_day_boundary_from_its_anchor() {
    let anchor = 12 * 3_600_000; // mid-day on UTC day 0
    assert!(
        !time_in_force_expired(TimeInForce::Day, None, anchor, anchor),
        "the anchor moment is alive"
    );
    assert!(
        !time_in_force_expired(TimeInForce::Day, None, anchor, MS_PER_DAY - 1),
        "still alive through the end of the anchor's UTC day"
    );
    assert!(
        time_in_force_expired(TimeInForce::Day, None, anchor, MS_PER_DAY),
        "expired on the first ms of the next UTC day"
    );
}

#[test]
fn day_survives_its_whole_anchor_day_at_a_modern_clock() {
    // guards the seconds-vs-ms / born-expired class: a modern anchor lives out its own day.
    let today = 20_650 * MS_PER_DAY;
    assert!(
        !time_in_force_expired(TimeInForce::Day, None, today, today),
        "born on its day, not expired"
    );
    assert!(
        !time_in_force_expired(TimeInForce::Day, None, today, today + MS_PER_DAY - 1),
        "alive to the last ms of the anchor day"
    );
    assert!(
        time_in_force_expired(TimeInForce::Day, None, today, today + MS_PER_DAY),
        "expired the next UTC day"
    );
}

#[test]
fn day_boundary_holds_across_a_leap_day() {
    // 2024-02-29 is UTC day 19782; 2024-03-01 is 19783 — a Day order anchored on the leap day
    // survives it and expires the next calendar day, exactly like any other pair of days.
    let leap = 19_782 * MS_PER_DAY;
    assert_eq!(utc_day(leap + 23 * 3_600_000), 19_782, "23:00 on the leap day is the same day");
    assert!(!time_in_force_expired(TimeInForce::Day, None, leap, leap + 23 * 3_600_000));
    assert!(
        time_in_force_expired(TimeInForce::Day, None, leap, leap + MS_PER_DAY),
        "the day after"
    );
}

#[test]
fn order_request_time_in_force_is_additive() {
    crate::test_support::in_table(|| {
        // a serialized request WITHOUT time_in_force deserializes as GTC (back-compat)
        let r: OrderRequest = serde_json::from_str(
            r#"{"order_client_id":"c","venue":"sim","symbol":"s","side":1,"qty":1.0,"order_type":"market"}"#,
        )
        .unwrap();
        assert_eq!(r.time_in_force, TimeInForce::Gtc);
        assert_eq!(r.gtd_expiry, None);
    })
}

#[test]
fn default_literal_matches_serde() {
    crate::test_support::in_table(|| {
        // Piece-1 refactor guard: the live runtime builds OrderRequest via `..Default::default()`
        // instead of a `serde_json` round-trip. This pins that the two produce byte-identical
        // values — i.e. every field's Rust `Default` equals its `#[serde(default)]`. If a future
        // field's two defaults diverge, this fails before the hot-path construction can drift.
        let via_literal = OrderRequest {
            order_client_id: key("c"),
            venue: crate::Venue::Binance,
            symbol: "s".into(),
            side: 1,
            qty: 2.0,
            order_type: OrderType::Limit,
            price: Some(3.0),
            reduce_only: true,
            timestamp: 42,
            ..Default::default()
        };
        let via_serde: OrderRequest = serde_json::from_value(serde_json::json!({
            "order_client_id": "c", "venue": "binance", "symbol": "s",
            "side": 1, "qty": 2.0, "order_type": "limit", "price": 3.0,
            "reduce_only": true, "timestamp": 42,
        }))
        .unwrap();
        assert_eq!(via_literal, via_serde);
        // `order_type`'s Rust default is `Market` (it was the empty string while the field was a
        // `String`); serde has NO default for it — a payload without the field is refused, as before.
        assert_eq!(OrderRequest::default().order_type, OrderType::Market);
        let missing = serde_json::from_value::<OrderRequest>(serde_json::json!({
            "order_client_id": "c", "venue": "binance", "symbol": "s", "side": 1, "qty": 2.0,
        }));
        assert!(missing.is_err(), "order_type stays a required field");
        // `venue`'s Rust default is the tests' book (`Venue` has none); serde still requires the field, and reads only
        // a word of the roster: the typed field writes the word the `String` wrote and refuses one no venue holds.
        assert_eq!(OrderRequest::default().venue, crate::Venue::Sim);
        let typed = serde_json::to_value(&via_literal).unwrap();
        assert_eq!(
            (&typed["venue"], &typed["symbol"]),
            (&serde_json::json!("binance"), &serde_json::json!("s"))
        );
        let off_roster = serde_json::from_value::<OrderRequest>(serde_json::json!({
            "order_client_id": "c", "venue": "v", "symbol": "s", "side": 1, "qty": 2.0, "order_type": "limit",
        }));
        assert!(
            off_roster.is_err(),
            "a word no venue holds is refused, never read as another venue"
        );
    })
}
