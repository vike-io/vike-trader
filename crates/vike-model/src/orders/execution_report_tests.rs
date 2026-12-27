//! [`ExecutionReport`]'s serde: its typed venue and symbol keep the bytes their text wrote.

use super::*;
use vike_marketdata::Symbol;

fn report(venue: Option<crate::Venue>, symbol: &str) -> ExecutionReport {
    ExecutionReport {
        caused_by_sequence: 4,
        at_ms: 7,
        ownership: ExecutionOwnership::Foreign,
        account: None,
        venue,
        symbol: Symbol::new(symbol),
        order_client_id: OrderIdKey::EMPTY,
        venue_order_id: None,
        mount_id: None,
        strategy_code: None,
        order: None,
        fill: None,
        commission_correction: None,
        error: None,
        cancel_cause: None,
    }
}

/// The JSON a report wrote while its venue and symbol were `String`s, the empty venue (no engine and no order named
/// one) included: the typed fields write it byte for byte and read it back, and a word no venue holds is refused.
#[test]
fn a_typed_venue_and_symbol_write_the_bytes_the_text_did() {
    let text = |venue: &str, symbol: &str| {
        format!(
            r#"{{"caused_by_sequence":4,"at_ms":7,"ownership":"Foreign","venue":"{venue}","symbol":"{symbol}","order_client_id":""}}"#
        )
    };
    for (venue, word, symbol) in
        [(Some(crate::Venue::Binance), "binance", "BTCUSDT"), (None, "", "")]
    {
        let typed = report(venue, symbol);
        let json = text(word, symbol);
        assert_eq!(serde_json::to_string(&typed).expect("written"), json);
        assert_eq!(serde_json::from_str::<ExecutionReport>(&json).expect("read"), typed);
    }
    assert!(serde_json::from_str::<ExecutionReport>(&text("nosuchvenue", "BTCUSDT")).is_err());
}

/// The account a report wrote while it was a `String` (format 41's step typed it): `DEFAULT` and a label write and
/// read back byte for byte, and a word no label reads (the empty one, a lower-case one) refuses the record.
#[test]
fn a_typed_account_writes_the_bytes_its_word_did() {
    use crate::accounts::account_keys::AccountLabel;
    let text = |account: &str| {
        format!(
            r#"{{"caused_by_sequence":4,"at_ms":7,"ownership":"Foreign","account":"{account}","venue":"","symbol":"","order_client_id":""}}"#
        )
    };
    let alt = AccountLabel::parse("ALT").expect("a label");
    for (label, word) in [(AccountLabel::Default, "DEFAULT"), (alt, "ALT")] {
        let typed = ExecutionReport { account: Some(label), ..report(None, "") };
        assert_eq!(serde_json::to_string(&typed).expect("written"), text(word));
        assert_eq!(serde_json::from_str::<ExecutionReport>(&text(word)).expect("read"), typed);
    }
    for word in ["", "alt"] {
        assert!(
            serde_json::from_str::<ExecutionReport>(&text(word)).is_err(),
            "{word:?} is refused"
        );
    }
}

/// **The codes a report's words cross our own wires as** (the datahub's execution stream), every one pinned and read
/// back, and the code past the last one refused: a code is FOR GOOD, so a change here is a wire change.
#[test]
fn the_report_vocabularies_have_their_pinned_wire_codes() {
    for (ownership, code) in [(ExecutionOwnership::Ours, 1), (ExecutionOwnership::Foreign, 2)] {
        assert_eq!(ownership.code(), code, "{ownership:?}");
        assert_eq!(ExecutionOwnership::from_code(code.into()), Some(ownership));
        assert_eq!(ExecutionOwnership::from_word(ownership.word()), Some(ownership));
        let json = serde_json::to_string(&ownership).expect("written");
        assert_eq!(json, format!("\"{}\"", ownership.word()), "the word is the serde name");
    }
    assert_eq!(ExecutionOwnership::from_code(3), None);

    let kinds = [
        (OrderType::Market, 0),
        (OrderType::Limit, 1),
        (OrderType::Stop, 2),
        (OrderType::StopLimit, 3),
        (OrderType::TakeProfit, 4),
        (OrderType::MarketToLimit, 5),
        (OrderType::Trailing, 6),
        (OrderType::TrailingLimit, 7),
        (OrderType::Pegged, 8),
        (OrderType::TrailingTakeProfit, 9),
    ];
    assert_eq!(kinds.len(), OrderType::KNOWN.len(), "every known kind has a code");
    for (kind, code) in kinds {
        assert_eq!(kind.code(), Some(code), "{kind:?}");
        assert_eq!(OrderType::from_code(code), Some(kind));
    }
    assert_eq!(OrderType::Unrecognized("LIMIT".into()).code(), None);
    assert_eq!(OrderType::from_code(10), None);

    let statuses = [
        (OrderStatus::Initialized, 1),
        (OrderStatus::Submitted, 2),
        (OrderStatus::Accepted, 3),
        (OrderStatus::Triggered, 4),
        (OrderStatus::PartiallyFilled, 5),
        (OrderStatus::Filled, 6),
        (OrderStatus::Canceled, 7),
        (OrderStatus::Rejected, 8),
        (OrderStatus::Denied, 9),
        (OrderStatus::Expired, 10),
        (OrderStatus::PendingCancel, 11),
        (OrderStatus::Liquidated, 12),
        (OrderStatus::Emulated, 13),
        (OrderStatus::Released, 14),
    ];
    for (status, code) in statuses {
        assert_eq!(status.code(), code, "{status:?}");
        assert_eq!(OrderStatus::from_code(code.into()), Some(status));
    }
    assert_eq!(OrderStatus::from_code(15), None);

    for (side, code, word) in [
        (LiquiditySide::Maker, 0, "maker"),
        (LiquiditySide::Taker, 1, "taker"),
        (LiquiditySide::Unknown, 2, ""),
    ] {
        assert_eq!(side.code(), code, "{side:?}");
        assert_eq!(LiquiditySide::from_code(code), Some(side));
        assert_eq!((side.to_string().as_str(), LiquiditySide::from_word(word)), (word, Some(side)));
    }
    assert_eq!((LiquiditySide::from_code(3), LiquiditySide::from_word("MAKER")), (None, None));

    for (side, code, word) in [
        (PositionSide::Both, 0, "BOTH"),
        (PositionSide::Long, 1, "LONG"),
        (PositionSide::Short, 2, "SHORT"),
    ] {
        assert_eq!(side.code(), code, "{side:?}");
        assert_eq!(PositionSide::from_code(code), Some(side));
        assert_eq!((side.to_string().as_str(), PositionSide::from_word(word)), (word, Some(side)));
    }
    assert_eq!((PositionSide::from_code(3), PositionSide::from_word("")), (None, None));
}

/// **The booked rate on a report's fill (decision 0243 item 6) is skipped while unstamped**: an unstamped fill writes no
/// key of it, so its JSON is the one it wrote before the two fields, and that JSON reads back unstamped; a stamped one
/// writes the same keys first, then both, and reads back whole.
#[test]
fn an_unstamped_report_fill_writes_no_rate_key_and_a_stamped_one_round_trips() {
    let fill = ExecutionReportFill {
        trade_id: TradeId::new("t-1").expect("an id"),
        side: 1,
        qty: 2.0,
        price: 150.25,
        commission: 30.0,
        commission_asset: crate::Asset::from_word("JPY"),
        liquidity_side: LiquiditySide::Taker,
        mark_price: None,
        position_side: PositionSide::Both,
        quote_currency: None,
        account_per_quote: None,
    };
    let json = serde_json::to_string(&fill).expect("written");
    assert!(!json.contains("quote_currency") && !json.contains("account_per_quote"), "{json}");
    assert_eq!(serde_json::from_str::<ExecutionReportFill>(&json).expect("read"), fill);
    let stamped = ExecutionReportFill {
        quote_currency: crate::Asset::from_word("JPY"),
        account_per_quote: Some(1.0 / 150.0),
        ..fill.clone()
    };
    let json_stamped = serde_json::to_string(&stamped).expect("written");
    assert!(json_stamped.starts_with(json.trim_end_matches('}')), "{json_stamped}");
    assert_eq!(serde_json::from_str::<ExecutionReportFill>(&json_stamped).expect("read"), stamped);
}
