//! A range reply as `write_frame` writes it: no socket and no store, the rows read the way the store's codec reads them.

use super::{SCAN_EXECUTION_ORDERS, range_verb, row_count};
use crate::server::SCAN_EXECUTION_ORDERS_CEILING;
use vike_data::{ExecOrderRow, TimestampRange};
use vike_datahub_client::proto::Response;

/// One stored refusal's order row, its `error` read off the JSON the store keeps (`ExecOrderCodec`'s decode), so
/// reading it interns its text.
fn refused(n: usize) -> ExecOrderRow {
    let stored =
        format!(r#"{{"id":1,"params":[{{"text":"the venue said no {n}"}},{{"uint":{n}}}]}}"#);
    ExecOrderRow {
        ts: i64::try_from(n).expect("a small n"),
        order_client_id: format!("c{n}"),
        venue: "binance".into(),
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        order_type: "LIMIT".into(),
        status: "REJECTED".into(),
        price: Some(1.0),
        trigger_price: None,
        venue_order_id: None,
        filled_qty: 0.0,
        avg_fill_px: 0.0,
        account: None,
        mount_id: None,
        ownership: None,
        journal_sequence: None,
        journal_generation: None,
        reason: None,
        cancel_cause: None,
        error: Some(
            serde_json::from_str::<vike_errors::code_serde::Bare<_>>(&stored)
                .expect("a stored error")
                .0,
        ),
    }
}

/// **A reply of more refusals than the text table holds writes every one's words** (`vike_errors::KeptError`): one
/// `ScanExecOrders` read collects `TEXT_SLOTS` + 1 rows, each with a text of its own, before its reply is counted
/// against the frame and written, so the early texts have left this process's text table by then; the reply still
/// says every one, and never `<evicted>`.
#[test]
fn a_reply_of_more_refusals_than_the_text_table_holds_writes_every_ones_words() {
    let rows = vike_errors::TEXT_SLOTS + 1;
    let reply = range_verb(
        &SCAN_EXECUTION_ORDERS,
        "binance:BTCUSDT",
        TimestampRange::all(),
        None,
        SCAN_EXECUTION_ORDERS_CEILING,
        vike_hub_protocol::frame::MAX_FRAME_LEN as usize,
        |_| Ok((0..rows).map(refused).collect()),
        row_count,
        |r| r.ts,
        Response::ExecOrders,
    );
    assert!(
        matches!(&reply, Response::ExecOrders(sent) if sent.len() == rows),
        "every row in one reply"
    );
    let frame = serde_json::to_vec(&reply).expect("the frame body");
    assert!(
        !frame.windows(b"<evicted>".len()).any(|w| w == b"<evicted>"),
        "no text left as <evicted>"
    );
    // Read as plain JSON, which interns nothing, so the check cannot itself drop a text.
    let body: serde_json::Value = serde_json::from_slice(&frame).expect("JSON");
    let sent = body["ExecOrders"].as_array().expect("the rows");
    assert_eq!(sent.len(), rows);
    for (n, row) in sent.iter().enumerate() {
        let params = &row["error"]["params"];
        assert_eq!(params[0]["text"], format!("the venue said no {n}"), "row {n}");
        assert_eq!(params[1]["uint"], n, "row {n}");
    }
}
