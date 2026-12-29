//! **What the reconcile parsers make of an order client id, pinned before the id goes by KEY** (plan D's N5″-4, the
//! alpaca bridge): an order row's `client_order_id` as it is, ours (v1, v2) or foreign (one the venue minted), and
//! an empty or absent one as no id at all; a FILL activity, which carries no client id, as no id. The whole report,
//! so the move cannot change a byte of it. These must survive the move unedited.

use super::*;

/// One `orders` row of `AAPL` naming `client_order_id` (`None`: no such field).
fn order_row(venue_order_id: &str, client_order_id: Option<&str>) -> serde_json::Value {
    let mut row = serde_json::json!({
        "id": venue_order_id, "updated_at": "2026-03-16T18:38:02.000Z", "symbol": "AAPL", "qty": "5",
        "filled_qty": "2", "filled_avg_price": "150.25", "order_type": "limit", "type": "limit",
        "limit_price": "151", "side": "buy", "status": "partially_filled"
    });
    if let Some(id) = client_order_id {
        row["client_order_id"] = id.into();
    }
    row
}

#[test]
fn an_order_rows_client_order_id_is_the_reports_id_as_it_is() {
    let rows = [
        ("v-1", Some("E000000k3x9q2m7d1p4OL"), Some("E000000k3x9q2m7d1p4OL")),
        ("v-2", Some("deadbeef17"), Some("deadbeef17")),
        (
            "v-3",
            Some("eb9e2aaf-806f-4de3-a19d-c7a3fca6862d"),
            Some("eb9e2aaf-806f-4de3-a19d-c7a3fca6862d"),
        ),
        ("v-4", Some(""), None),
        ("v-5", None, None),
    ];
    let body =
        serde_json::Value::Array(rows.iter().map(|(v, sent, _)| order_row(v, *sent)).collect())
            .to_string();
    let reports = parse_orders(&body, "AAPL", "AAPL", &vike_order_sessions::test_support::table())
        .expect("the rows");
    let want: Vec<OrderStatusReport> = rows
        .iter()
        .map(|(venue_order_id, _, id)| OrderStatusReport {
            venue: vike_model::Venue::Alpaca,
            symbol: "AAPL".into(),
            venue_order_id: (*venue_order_id).into(),
            order_client_id: id.map(vike_order_sessions::test_support::key),
            side: 1,
            order_type: OrderType::Limit,
            qty: 5.0,
            filled_qty: 2.0,
            average_price: 150.25,
            status: OrderStatus::PartiallyFilled,
            timestamp: 1_773_686_282_000,
            price: Some(151.0),
            trigger_price: None,
            trail: None,
            trail_percent: None,
        })
        .collect();
    assert_eq!(reports, want);
}

#[test]
fn a_fill_activity_names_no_client_id() {
    let body = r#"[{"id":"20260316183802000::060aa12f-1111","activity_type":"FILL","transaction_time":"2026-03-16T18:38:02.000Z","symbol":"AAPL","side":"sell","qty":"2","price":"150.25","order_id":"v-1"}]"#;
    assert_eq!(
        parse_fills(body, "AAPL", "AAPL").expect("the row"),
        [FillReport {
            venue: vike_model::Venue::Alpaca,
            symbol: "AAPL".into(),
            trade_id: TradeId::new("060aa12f-1111").expect("a trade id"),
            venue_order_id: "v-1".into(),
            order_client_id: None,
            side: -1,
            last_qty: 2.0,
            last_price: 150.25,
            commission: 0.0,
            commission_asset: None,
            liquidity_side: LiquiditySide::Unknown,
            timestamp: 1_773_686_282_000,
        }]
    );
}
