//! `OrderType`'s two doors and its words, an unknown lifetime word, and the side words.

use super::*;

/// `OrderKind::ALL` is a hand list, kept whole the way `TimeInForce::ALL` is (`index` has one arm per variant and no
/// wildcard), and its `Display` is the serde word: the one spelling a gate's refusal prints and a record writes.
#[test]
fn order_kind_all_is_every_variant_in_declaration_order() {
    const ARMS: usize = 14;
    fn index(k: OrderKind) -> usize {
        match k {
            OrderKind::Market => 0,
            OrderKind::MarketClose => 1,
            OrderKind::LimitClose => 2,
            OrderKind::Limit => 3,
            OrderKind::Stop => 4,
            OrderKind::Trailing => 5,
            OrderKind::StopLimit => 6,
            OrderKind::TakeProfit => 7,
            OrderKind::MarketToLimit => 8,
            OrderKind::AuctionOpen => 9,
            OrderKind::AuctionClose => 10,
            OrderKind::TrailingLimit => 11,
            OrderKind::TrailingTakeProfit => 12,
            OrderKind::AuctionOpenToLimit => 13,
        }
    }
    assert_eq!(OrderKind::ALL.len(), ARMS, "ALL and the arms of `index` disagree");
    for (i, &k) in OrderKind::ALL.iter().enumerate() {
        assert_eq!(index(k), i, "{k:?} is not at its own index of ALL");
        assert_eq!(k as usize, i, "{k:?}: ALL is not in declaration order");
        assert_eq!(
            serde_json::to_string(&k).unwrap(),
            format!("\"{k}\""),
            "{k:?}: Display is not its serde word"
        );
    }
}

/// `OrderType::KNOWN` is a hand list, kept whole the way `TimeInForce::ALL` is: `index` has one arm
/// per recognised variant and no wildcard, so a new variant stops this file compiling until it
/// gets an arm, and then `ARMS` and `KNOWN` must grow with it.
#[test]
fn order_type_known_is_every_recognised_variant_in_declaration_order() {
    const ARMS: usize = 10;
    fn index(k: &OrderType) -> Option<usize> {
        match k {
            OrderType::Market => Some(0),
            OrderType::Limit => Some(1),
            OrderType::Stop => Some(2),
            OrderType::StopLimit => Some(3),
            OrderType::TakeProfit => Some(4),
            OrderType::MarketToLimit => Some(5),
            OrderType::Trailing => Some(6),
            OrderType::TrailingLimit => Some(7),
            OrderType::Pegged => Some(8),
            OrderType::TrailingTakeProfit => Some(9),
            OrderType::Unrecognized(_) => None,
        }
    }
    assert_eq!(OrderType::KNOWN.len(), ARMS, "KNOWN and the arms of `idx` disagree");
    for (i, k) in OrderType::KNOWN.iter().enumerate() {
        assert_eq!(index(k), Some(i), "{k:?} is not at its own index of KNOWN");
        assert!(k.is_recognized(), "{k:?}");
    }
    assert!(!OrderType::Unrecognized("x".into()).is_recognized());
    assert_eq!(OrderType::default(), OrderType::Market);
}

/// Every recognised variant serializes as its lowercase word and reads back as itself; the
/// trigger set is exactly stop / stop_limit / take_profit / trailing / trailing_limit /
/// trailing_take_profit, and the trailing set its last three.
#[test]
fn order_type_round_trips_every_variant() {
    let words = [
        "market",
        "limit",
        "stop",
        "stop_limit",
        "take_profit",
        "market_to_limit",
        "trailing",
        "trailing_limit",
        "pegged",
        "trailing_take_profit",
    ];
    assert_eq!(OrderType::KNOWN.len(), words.len());
    for (k, word) in OrderType::KNOWN.iter().zip(words) {
        assert_eq!(k.as_str(), word);
        assert_eq!(k.to_string(), word);
        let json = serde_json::to_string(k).unwrap();
        assert_eq!(json, format!("\"{word}\""));
        assert_eq!(&serde_json::from_str::<OrderType>(&json).unwrap(), k);
        assert_eq!(&OrderType::from_stored(word), k);
    }
    let triggers: Vec<&OrderType> = OrderType::KNOWN.iter().filter(|k| k.is_trigger()).collect();
    assert_eq!(
        triggers,
        [
            &OrderType::Stop,
            &OrderType::StopLimit,
            &OrderType::TakeProfit,
            &OrderType::Trailing,
            &OrderType::TrailingLimit,
            &OrderType::TrailingTakeProfit
        ]
    );
    let trailing: Vec<&OrderType> = OrderType::KNOWN.iter().filter(|k| k.is_trailing()).collect();
    assert_eq!(
        trailing,
        [&OrderType::Trailing, &OrderType::TrailingLimit, &OrderType::TrailingTakeProfit]
    );
    assert!(!OrderType::Unrecognized("stop".into()).is_trigger());
    assert!(!OrderType::Unrecognized("trailing_stop".into()).is_trailing());
}

/// The STORED door: a word that is not EXACTLY ours (`"stop_market"`, `"LIMIT"`, `""`) reads as
/// `Unrecognized` with the text verbatim and writes back the very same bytes, both alone and
/// inside a whole `OrderRequest` — so a journal record or snapshot written before the type
/// existed re-serializes byte for byte. `from_stored` gives the same verdict as serde.
#[test]
fn order_type_stored_door_keeps_unknown_text_byte_identical() {
    crate::test_support::in_table(|| {
        for word in ["stop_market", "LIMIT", "Market", " limit", "", "trailing_stop", "TRAILING"] {
            let json = serde_json::to_string(word).unwrap();
            let read: OrderType = serde_json::from_str(&json).unwrap();
            assert_eq!(read, OrderType::Unrecognized(word.to_owned()), "{word:?}");
            assert_eq!(
                read,
                OrderType::from_stored(word),
                "{word:?}: from_stored agrees with serde"
            );
            assert_eq!(serde_json::to_string(&read).unwrap(), json, "{word:?}: bytes unchanged");
        }
        for word in ["stop_market", "LIMIT"] {
            let doc = format!(
                r#"{{"order_client_id":"c","venue":"binance","symbol":"BTCUSDT","side":1,"qty":1.0,"order_type":"{word}","price":2.0,"trigger_price":null,"reduce_only":false,"time_in_force":"GTC","gtd_expiry":null,"timestamp":0,"parent_order_id":null,"linked_order_ids":[],"order_list_id":null,"contingency_type":null,"weight":0.0,"stop":null,"trail":null,"extreme":null,"on_close":false}}"#
            );
            let req: OrderRequest = serde_json::from_str(&doc).unwrap();
            assert_eq!(req.order_type.as_str(), word);
            assert_eq!(
                serde_json::to_string(&req).unwrap(),
                doc,
                "{word}: request bytes unchanged"
            );
        }
        // a non-string is refused exactly as the `String` field refused it
        assert!(serde_json::from_str::<OrderType>("3").is_err());
        assert!(serde_json::from_str::<OrderType>("null").is_err());
    })
}

/// The INPUT door: trimmed and ASCII case-insensitive over the five words, nothing else — no
/// synonyms, never `Unrecognized` — and the refusal names every accepted word.
#[test]
fn order_type_parse_is_case_insensitive_trims_and_refuses_the_rest() {
    assert_eq!(OrderType::parse("limit"), Ok(OrderType::Limit));
    assert_eq!(OrderType::parse("LIMIT"), Ok(OrderType::Limit));
    assert_eq!(OrderType::parse(" Limit "), Ok(OrderType::Limit));
    assert_eq!(OrderType::parse("Stop_Limit"), Ok(OrderType::StopLimit));
    assert_eq!(OrderType::parse("TAKE_PROFIT\n"), Ok(OrderType::TakeProfit));
    assert_eq!(OrderType::parse("Market_To_Limit"), Ok(OrderType::MarketToLimit));
    assert_eq!(OrderType::parse(" Trailing"), Ok(OrderType::Trailing));
    assert_eq!(OrderType::parse("TRAILING_LIMIT"), Ok(OrderType::TrailingLimit));
    for bad in ["", "  ", "garbage", "stop_market", "mkt", "trailing_stop", "stop-limit", "mtl"] {
        let err = OrderType::parse(bad).unwrap_err();
        assert_eq!(err.input, bad);
        assert_eq!(
            err.to_string(),
            format!(
                "unknown order type {bad:?}: expected one of market, limit, stop, stop_limit, \
                 take_profit, market_to_limit, trailing, trailing_limit, pegged, \
                 trailing_take_profit"
            )
        );
    }
    assert_eq!(OrderType::parse(" Pegged"), Ok(OrderType::Pegged));
    assert_eq!(OrderType::parse("Trailing_Take_Profit"), Ok(OrderType::TrailingTakeProfit));
}

/// A refused lifetime word gets the order type's sentence shape (`write_unknown_word`, the two
/// errors' one writer): the input verbatim, then every accepted word in `TimeInForce::ALL` order.
#[test]
fn an_unknown_time_in_force_names_its_input_and_every_accepted_word() {
    let err = TimeInForce::parse("gtx").unwrap_err();
    assert_eq!(
        err.to_string(),
        "unknown time in force \"gtx\": expected one of gtc, ioc, fok, gtd, day, post-only, \
         at-open, at-close"
    );
}

/// The side vocabulary every order-placing text surface reads (the CLI, Telegram): six words, any
/// ASCII case, and nothing else — a word outside it is `None`, never a guessed side.
#[test]
fn side_from_word_reads_six_words_in_any_case_and_nothing_else() {
    for w in ["buy", "b", "long", "BUY", "Long", "B"] {
        assert_eq!(side_from_word(w), Some(1), "{w}");
    }
    for w in ["sell", "s", "short", "SELL", "Short", "S"] {
        assert_eq!(side_from_word(w), Some(-1), "{w}");
    }
    for w in ["", "bid", "ask", "buy ", "1", "-1", "longs", "sel"] {
        assert_eq!(side_from_word(w), None, "{w:?}");
    }
}

/// A signed side prints `BUY` above zero and `SELL` otherwise, and the word reads back as its sign.
#[test]
fn side_word_is_buy_above_zero_and_reads_back_through_side_from_word() {
    assert_eq!(
        [side_word(1), side_word(7), side_word(0), side_word(-1)],
        ["BUY", "BUY", "SELL", "SELL"]
    );
    for side in [1, -1] {
        assert_eq!(side_from_word(side_word(side)), Some(side), "{side}");
    }
}
