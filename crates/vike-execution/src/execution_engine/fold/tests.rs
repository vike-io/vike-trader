use super::*;

/// One event of a wire tag: each payload reads what it needs of this one body and ignores the rest.
fn event_of(tag: &str) -> Event {
    serde_json::from_value(serde_json::json!({
        "type": tag, "order_client_id": "c1", "trade_id": "t1", "venue": "sim", "symbol": "s",
        "position_side": "BOTH", "qty": 1.0, "average_price": 1.0, "funding_rate": 0.0, "amount": 0.0,
        "liquidation_price": 1.0, "side": 1, "last_qty": 1.0, "last_price": 1.0, "extra_commission": 0.0,
        "asked": 2.0, "sent": 1.0,
        "fill": { "trade_id": "t1", "order_client_id": "c1", "venue": "sim", "symbol": "s",
                  "side": 1, "last_qty": 1.0, "last_price": 1.0 },
    }))
    .unwrap_or_else(|e| panic!("{tag}: {e}"))
}

/// `is_terminal_event`'s answers over the whole `Event::TABLE`, so a move cannot change them.
#[test]
fn five_variants_of_the_table_are_terminal_and_no_other() {
    vike_model::test_support::in_table(|| {
        let yes: Vec<&str> = Event::TABLE
            .iter()
            .map(|row| row.wire_tag)
            .filter(|tag| is_terminal_event(&event_of(tag)))
            .collect();
        assert_eq!(
            yes,
            ["OrderRejected", "OrderDenied", "OrderFilled", "OrderCanceled", "OrderExpired"]
        );
    })
}
