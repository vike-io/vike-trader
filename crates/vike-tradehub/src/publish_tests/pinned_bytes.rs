//! Frames pinned byte for byte: a healthy frame, a labelled NOT RUNNING row, and a frame over a borrowed wire.

use super::*;
use crate::publish::projection::{frame_snapshot, frame_wire};

/// **A healthy frame does not move by a byte** (re-pinned for protocol 6, the numbered reply: the words of each name in
/// its declaration, the frame in numbers). A running demo account with its lease up, an `adapter failed` row with no
/// cause noted and another NOT RUNNING row: no new key on any of them. The publisher's own clock, the core's counters
/// block and the process's random number on the stream are what is normalized (the frame's length prefix is checked
/// against the body it heads).
#[test]
fn pinned_a_healthy_frame_is_byte_identical() {
    use crate::venue_backend::gateway::trade_lease_registry::TradeLeaseRegistry;
    let mut snap =
        CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
    snap.sequence = 7;
    snap.portfolio.venues = vec![vike_execution::VenueBlock {
        venue: vike_model::Venue::Binance,
        route_key: vike_execution::testing::account_key("binance"),
        tier: Some(vike_model::AccountTier::Demo),
        balance_mode: vike_execution::BalanceMode::Authoritative,
        ..Default::default()
    }];
    let stopped = |venue: &str, reason: &str| ArmingNotRunningView {
        account: default_account_of(venue),
        tier: Some(vike_model::AccountTier::Demo),
        reason: reason.into(),
        block: None,
        refusal_id: None,
    };
    let process = format!("\"process\":{}", vike_tradehub_client::observe_names::process());
    let not_running = [stopped("ibkr", "adapter failed"), stopped("oanda", "account inactive")];
    let facts = NodeReadings::default();
    let source = Arc::new(TradeLeaseRegistry::default());
    assert!(facts.readiness.set(source.clone()).is_ok());
    assert!(facts.link_health.set(source).is_ok());

    let bytes = frame_snapshot(&snap, None, &not_running, &[], &facts, BodyCodec::Json);
    let (prefix, body) = bytes.split_at(4);
    assert_eq!(
        u32::from_be_bytes(prefix.try_into().expect("four bytes")) as usize,
        body.len(),
        "the prefix heads the body"
    );
    let text = std::str::from_utf8(body).expect("JSON").replacen(&process, "\"process\":0", 1);
    // The publisher's clock: when it was framed (a reading, so past the epoch) and the uptime, each written as 0 here.
    let (_, after) = text
        .split_once("\"published_ms\":")
        .unwrap_or_else(|| panic!("the frame is stamped: {text}"));
    let stamp: String = after.chars().take_while(char::is_ascii_digit).collect();
    assert!(stamp.parse::<i64>().is_ok_and(|ms| ms > 0), "{stamp}");
    let at_zero = |text: &str, key: &str| -> String {
        let (head, tail) = text.split_once(key).unwrap_or_else(|| panic!("{key} in {text}"));
        format!("{head}{key}0{}", tail.trim_start_matches(|c: char| c.is_ascii_digit()))
    };
    let text = at_zero(&at_zero(&text, "\"published_ms\":"), "\"uptime_ms\":");
    // The core's health counters (plan S14), all zero here: a new counter is a new key, not a moved byte.
    let zero = serde_json::to_value(CoreCountersWire::default()).expect("the block encodes");
    let counters = format!("\"counters\":{zero}");
    assert!(text.contains(&counters), "the counters, all zero: {text}");
    assert_eq!(text.replacen(&counters, "\"counters\":{}", 1), PINNED_HEALTHY_FRAME);
}

/// The healthy frame as protocol 6 writes it: the reply's declaration (the venues' roster codes, the words numbered
/// from 1 in the order the frame names them), then the frame in numbers, its keys sorted (the reply holds its tree as
/// a JSON value, `vike_tradehub_client::observe_names`'s `snapshot_reply`).
const PINNED_HEALTHY_FRAME: &str = "{\"SnapshotFrame\":{\"names\":{\"process\":0,\"venues\":[[1,\"binance\"],[10,\
    \"ibkr\"],[5,\"oanda\"]],\"words\":[[1,\"BTCUSDT\"],[2,\"active\"],[3,\"demo\"]]},\"frame\":{\"accounts_epoch\":0,\
    \"alert_deliveries_failed\":0,\"balance\":0.0,\"bars\":[],\"counters\":{},\"equity_total\":0.0,\"group_notes\":[],\
    \"held_exits\":[],\"identity\":null,\"not_running\":[{\"route_key\":[10,0],\"tier\":3,\"venue\":10},\
    {\"route_key\":[5,0],\"tier\":3,\"venue\":5}],\"orders\":[],\"positions\":[],\"published_ms\":0,\
    \"recent_notes\":[],\"sequence\":7,\"symbol\":1,\"trading_state\":2,\"uptime_ms\":0,\"venue\":1,\
    \"venues\":[{\"balance\":0.0,\"commissions_paid\":0.0,\"equity\":0.0,\"free_buying_power\":0.0,\
    \"funding_paid\":0.0,\"margin_used\":0.0,\"missing_prices\":0,\"positions\":[],\"realized_pnl\":0.0,\
    \"route_key\":[1,0],\"tier\":3,\"trading_state\":2,\"unrealized\":0.0,\"venue\":1}]}}}";

/// **A labelled NOT RUNNING row keeps its wire bytes** (owner ruling 2026-11-12, variant 2B): the view names its
/// account through ONE typed value and computes the route key, and the row projected from it is the one the loose
/// `venue` / `account` / `route_key` fields projected, key for key: the label's text and the `venue#LABEL` key
/// (`pinned_a_healthy_frame_is_byte_identical` pins the default account's rows). An account this build cannot name
/// projects as it was received.
#[test]
fn pinned_a_labelled_not_running_row_is_byte_identical() {
    use vike_model::accounts::account_keys::{AccountLabel, AccountNamed};
    let row = |account| {
        serde_json::to_string(&project_not_running(&ArmingNotRunningView {
            account,
            tier: Some(vike_model::AccountTier::Demo),
            reason: "account inactive".into(),
            block: None,
            refusal_id: None,
        }))
        .expect("serializes")
    };
    let alt = AccountLabel::parse("ALT").expect("a label");
    assert_eq!(
        row(AccountNamed::of("binance", alt)),
        "{\"venue\":\"binance\",\"account\":\"ALT\",\"route_key\":\"binance#ALT\",\"tier\":\"demo\"}"
    );
    assert_eq!(
        row(AccountNamed::from_wire("kalshi", Some("main"))),
        "{\"venue\":\"kalshi\",\"account\":\"main\",\"route_key\":\"kalshi#main\",\"tier\":\"demo\"}"
    );
}

/// The frame over a BORROWED wire is byte for byte the frame of the owned `Response::SnapshotFrame`, in every form, so
/// keeping the wire for the observer stream moved no byte of any frame.
#[test]
fn a_borrowed_frame_is_the_bytes_of_the_owned_one() {
    let mut snap =
        CoreSnapshot::empty("binance", "BTCUSDT", vike_order_sessions::test_support::table());
    snap.sequence = 7;
    snap.recent_events = [Arc::from("FillEvent c-1 1@100")].into();
    let wire = project(&snap, None, &[]);
    for codec in [BodyCodec::Json, BodyCodec::Msgpack, BodyCodec::MsgpackLz4] {
        let mut owned = Vec::new();
        vike_model::orders::client_id::with_order_table(
            &vike_order_sessions::OrderSessions::of_face(&snap.order_sessions),
            || write_reply_as(&mut owned, codec, &Response::SnapshotFrame(Box::new(wire.clone()))),
        )
        .expect("frames");
        let sessions = vike_order_sessions::OrderSessions::of_face(&snap.order_sessions);
        assert_eq!(*frame_wire(&wire, &sessions, codec), owned, "{codec:?}");
    }
}
