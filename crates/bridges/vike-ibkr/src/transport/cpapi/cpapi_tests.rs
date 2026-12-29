//! The cpapi transport offline: the WebSocket address and dial bounds, the timings, the order ids, the order bodies and the modify outcome.

use super::{
    CALL_BOUND, IDLE_LIMIT, IbkrInbound, ModifyOutcome, PLACE_HOLD, TIC_EVERY, TICKLE_EVERY,
    modify_outcome_of, next_call_fits, order_json, redial, resolve_numeric, venue_timings,
};
use crate::execution::event_mapper::{IbkrExecutionDetails, IbkrOrderStatus};
use crate::refusals::RefusalIbkrOrder;
use std::collections::HashMap;
use std::time::Duration;

/// The cpapi websocket is the REST row's host with `/v1/api/ws`, by the one http-to-ws rule
/// (`vike_utility::url::websocket_url_from_http`, drift U-D3): a base with no scheme dials `wss://`.
#[test]
fn the_websocket_is_the_rest_rows_host_by_the_one_http_to_websocket_rule() {
    let ws = super::websocket_url_from;
    assert_eq!(ws("https://127.0.0.1:5000"), "wss://127.0.0.1:5000/v1/api/ws");
    assert_eq!(ws("http://127.0.0.1:5000/"), "ws://127.0.0.1:5000/v1/api/ws");
    assert_eq!(ws("127.0.0.1:5000"), "wss://127.0.0.1:5000/v1/api/ws");
}

/// `pump_loop`'s cadences and waits, pinned verbatim: the exec row's 30 s REST tickle and 30 s `tic` (one hook), its
/// 60 s idle limit, a FIXED 2 s after every failed websocket dial, and the local 1 s after a drop mid-stream, the
/// sequence the pump's own loop ran before it moved onto `run_user`.
#[test]
fn the_execution_timings_are_the_rows_tickle_tic_idle_and_redial() {
    assert_eq!(TICKLE_EVERY, Duration::from_secs(30));
    assert_eq!(TIC_EVERY, Duration::from_secs(30));
    assert_eq!(IDLE_LIMIT, Duration::from_secs(60));
    assert!(venue_timings::IBKR_CPAPI.exec().reconnect().is_fixed());
    let mut b = redial();
    let s = Duration::from_secs;
    assert_eq!([b.failed(), b.failed()], [s(2), s(2)], "a failed dial");
    b.opened();
    assert_eq!(b.ended(s(3600)), s(1), "a drop mid-stream, however long the session lived");
    assert_eq!([b.failed(), b.failed()], [s(2), s(2)], "then a failed dial again");
}

/// **A place's calls end inside its hold** (the row's `submit`): a call is made only while one more at the agent's
/// 30 s bound still ends by the hold, 35 s from the top of `place_order`, so the order POST goes only within the
/// first 5 s (a slow contract-id search spends it) and every reply likewise; the place then answers by the queue's
/// 20 s plus 35 s, before the core's 60 s last resort. The refusal says nothing was placed.
#[test]
fn a_place_makes_a_call_only_while_it_can_end_inside_the_hold() {
    let s = Duration::from_secs;
    assert_eq!((CALL_BOUND, PLACE_HOLD), (s(30), s(35)));
    let top = std::time::Instant::now();
    let held_until = top + PLACE_HOLD;
    assert!(next_call_fits(top, held_until), "the first call at the top");
    assert!(next_call_fits(top + s(5), held_until), "a call that ends exactly at the hold");
    assert!(
        !next_call_fits(top + s(5) + Duration::from_millis(1), held_until),
        "one that would not"
    );
    let words = RefusalIbkrOrder::CpapiReplyOutOfHold { hold_s: PLACE_HOLD.as_secs() }.to_string();
    assert!(words.contains("NOT placed") && words.contains("35 s"), "{words}");
}

/// Off loopback the websocket dial is bounded through the handshake, like
/// `crates/bridges/deribit/tests/offline/dial_bound.rs`'s: a peer that accepts and says nothing would
/// hold the order-update pump for ever. `0.0.0.0` reaches the listener on Linux and is not a loopback
/// address to `is_loopback_url`, so this dials the off-loopback arm with no network.
#[test]
fn off_loopback_a_silent_peer_cannot_hold_the_websocket_dial() {
    assert!(!vike_utility::url::is_loopback_url("ws://0.0.0.0:5000"));
    vike_bridge_core::silent_peer::dial_silent_peer("0.0.0.0:0", |url| {
        super::connect_websocket(&url).map(drop)
    });
}

/// On loopback, the arm production always takes (the Client Portal Gateway is `https://127.0.0.1:5000`), a gateway
/// that accepts and never answers the TLS ClientHello fails the dial inside the off-loopback arm's `CONNECT_10S`
/// instead of holding the order-update pump for ever, deaf to its `stop`. Runs about 10 s: the bound is the
/// production one, `connect_websocket` takes none.
#[test]
fn on_loopback_a_gateway_that_never_answers_tls_cannot_hold_the_websocket_dial() {
    let dial = vike_bridge_core::silent_peer::dial_silent_peer("127.0.0.1:0", |url| {
        let url = url.replacen("ws://", "wss://", 1);
        assert!(vike_utility::url::is_loopback_url(&url));
        super::connect_websocket(&url).map(drop)
    });
    assert!(dial.failure.contains("10s"), "the dial spent CONNECT_10S, got: {}", dial.failure);
}

fn status(order_ref: &str) -> IbkrInbound {
    IbkrInbound::OrderStatus(IbkrOrderStatus {
        order_id: 0,
        order_ref: order_ref.into(),
        status: "Submitted".into(),
        filled: 0.0,
        average_fill_price: 0.0,
        ..Default::default()
    })
}

fn order_id_of(inbound: &IbkrInbound) -> i32 {
    match inbound {
        IbkrInbound::OrderStatus(s) => s.order_id,
        IbkrInbound::ExecutionDetails(e) => e.order_id,
        IbkrInbound::OpenOrder { order_id, .. } => *order_id,
        _ => panic!("no order_id"),
    }
}

#[test]
fn own_session_order_client_id_resolves_to_allocated_id() {
    let mut map = HashMap::from([("order-client-id-A".to_string(), 101)]);
    let mut synth = -1;
    let out = resolve_numeric(&mut map, &mut synth, status("order-client-id-A"));
    assert_eq!(order_id_of(&out), 101);
    assert_eq!(synth, -1, "no synthetic id allocated for a known order client id");
}

#[test]
fn distinct_foreign_order_client_ids_get_distinct_stable_synthetic_ids() {
    let mut map = HashMap::new();
    let mut synth = -1;
    let a = order_id_of(&resolve_numeric(&mut map, &mut synth, status("foreign-1")));
    let b = order_id_of(&resolve_numeric(&mut map, &mut synth, status("foreign-2")));
    assert_ne!(
        a, b,
        "distinct foreign order client ids must not collide (the reviewer's finding #2)"
    );
    assert!(a < 0 && b < 0, "synthetic ids are negative (never collide with 101+ allocations)");
    // The same order client id resolves to the SAME id on a later inbound.
    let a2 = order_id_of(&resolve_numeric(&mut map, &mut synth, status("foreign-1")));
    assert_eq!(a, a2, "an order client id's synthetic id is stable across inbound");
}

#[test]
fn execution_details_numeric_is_filled_too() {
    let mut map = HashMap::from([("order-client-id-X".to_string(), 202)]);
    let mut synth = -1;
    let e = IbkrInbound::ExecutionDetails(IbkrExecutionDetails {
        order_id: 0,
        order_ref: "order-client-id-X".into(),
        exec_id: "e1".into(),
        symbol: "S".into(),
        side_buy: true,
        shares: 1.0,
        price: 1.0,
        ts: 0,
        ..Default::default()
    });
    assert_eq!(order_id_of(&resolve_numeric(&mut map, &mut synth, e)), 202);
}

fn spec(
    order_type: &'static str,
    lmt: Option<f64>,
    aux: Option<f64>,
) -> crate::execution::order::IbkrOrderSpec {
    crate::execution::order::IbkrOrderSpec {
        action: crate::execution::order::IbkrSide::Buy,
        total_qty: 5.0,
        order_type,
        lmt_price: lmt,
        aux_price: aux,
        tif: crate::execution::order::IbkrTif::Gtc,
        order_ref: "c1".into(),
        display_size: None,
        lmt_price_offset: None,
        activation: None,
        ..Default::default()
    }
}

/// A stop is sent WITH its trigger (`auxPrice`); a limit's body stays the live-verified one, without it.
#[test]
fn a_stop_body_carries_its_trigger_and_a_limit_body_does_not() {
    let c = crate::instrument::contract::parse_simplified("AAPL.SMART.USD").unwrap();
    let stop = order_json(&spec("STP", None, Some(180.0)), &c).unwrap();
    assert_eq!(stop["auxPrice"], 180.0);
    assert_eq!(stop["orderType"], "STP");
    let limit = order_json(&spec("LMT", Some(190.0), None), &c).unwrap();
    assert!(limit.get("auxPrice").is_none(), "{limit}");
    assert_eq!(limit["price"], 190.0);
}

/// A stop-limit goes out as this API's `STOP_LIMIT`, its limit in `price` and its trigger in `auxPrice`; the other
/// kinds keep the TWS code they always sent.
#[test]
fn a_stop_limit_body_is_stop_limit_with_its_limit_and_its_trigger() {
    let c = crate::instrument::contract::parse_simplified("AAPL.SMART.USD").unwrap();
    let body = order_json(&spec("STP LMT", Some(201.5), Some(200.0)), &c).unwrap();
    assert_eq!(body["orderType"], "STOP_LIMIT", "{body}");
    assert_eq!(body["price"], 201.5, "the limit");
    assert_eq!(body["auxPrice"], 200.0, "the trigger");
    for code in ["MKT", "LMT", "STP"] {
        assert_eq!(order_json(&spec(code, None, None), &c).unwrap()["orderType"], code);
    }
}

/// **The wave-2 kinds on the Web API**: a market- or limit-on-open is the ticket's own `tif` `OPG` and is sent; the
/// kinds the ticket's schema names no order type for (`MIT`, `LIT`, `MTL`, `MOC`, `LOC`, the four pegs) and an iceberg (no display
/// field) are refused in words, never sent under a guessed spelling.
#[test]
fn an_opening_auction_is_sent_and_the_kinds_the_ticket_does_not_name_are_refused() {
    let c = crate::instrument::contract::parse_simplified("AAPL.SMART.USD").unwrap();
    let loo = order_json(
        &crate::execution::order::IbkrOrderSpec {
            tif: crate::execution::order::IbkrTif::Opg,
            ..spec("LMT", Some(150.0), None)
        },
        &c,
    )
    .unwrap();
    assert_eq!((loo["orderType"].as_str(), loo["tif"].as_str()), (Some("LMT"), Some("OPG")));
    for code in ["MIT", "LIT", "MTL", "MOC", "LOC", "PEG BEST", "PEG MID", "PEG MKT", "REL"] {
        let why =
            order_json(&spec(code, Some(150.0), Some(149.0)), &c).expect_err(code).to_string();
        assert!(why.contains(&format!("`{code}`")) && why.contains("Nothing was sent"), "{why}");
    }
    let iceberg = crate::execution::order::IbkrOrderSpec {
        display_size: Some(1),
        ..spec("LMT", Some(150.0), None)
    };
    assert!(order_json(&iceberg, &c).expect_err("iceberg").to_string().contains("display size"));
}

/// **The trailing kinds on the Web API are refused by name** (`order_json`'s doc): the ticket names `TRAIL` and
/// `TRAILLMT` but wants the stop price in `auxPrice`, which a vike trailing order does not state, and has no limit
/// offset field; an activation (a socket price condition) has no field either.
#[test]
fn the_trailing_kinds_are_refused_on_the_web_api() {
    let c = crate::instrument::contract::parse_simplified("AAPL.SMART.USD").unwrap();
    for code in ["TRAIL", "TRAIL LIMIT"] {
        let why = order_json(&spec(code, None, Some(2.5)), &c).expect_err(code).to_string();
        assert!(
            why.contains(&format!("`{code}`"))
                && why.contains("auxPrice")
                && why.contains("Nothing was sent"),
            "{why}"
        );
    }
}

/// **The attributes wave on the Web API** (`order_json`'s doc): all-or-none is the body's `allOrNone`, and a plain
/// limit's body is unchanged without it; `TRAIL MIT` / `TRAIL LIT` and every other new item are refused by name.
#[test]
fn all_or_none_is_sent_and_every_other_attribute_is_refused_on_the_web_api() {
    use crate::execution::order::{IbkrAdjust, IbkrOrderSpec};
    let c = crate::instrument::contract::parse_simplified("AAPL.SMART.USD").unwrap();
    let limit = spec("LMT", Some(150.0), None);
    let aon = order_json(&IbkrOrderSpec { all_or_none: true, ..limit.clone() }, &c).unwrap();
    assert_eq!((aon["orderType"].as_str(), aon["allOrNone"].as_bool()), (Some("LMT"), Some(true)));
    assert!(order_json(&limit, &c).unwrap().get("allOrNone").is_none());

    for code in ["TRAIL MIT", "TRAIL LIT"] {
        let why = order_json(&spec(code, None, Some(2.5)), &c).expect_err(code).to_string();
        assert!(why.contains(&format!("`{code}`")) && why.contains("Nothing was sent"), "{why}");
    }
    let adjust = IbkrAdjust {
        trigger_price: 200.0,
        order_type: "STP",
        stop_price: 195.0,
        stop_limit_price: None,
        trailing_amount: None,
        trailing_unit: 0,
    };
    for (one, word) in [
        (IbkrOrderSpec { hidden: true, ..limit.clone() }, "`hidden`"),
        (IbkrOrderSpec { sweep_to_fill: true, ..limit.clone() }, "`sweepToFill`"),
        (IbkrOrderSpec { discretionary_amt: Some(0.5), ..limit.clone() }, "`discretionaryAmt`"),
        (IbkrOrderSpec { trailing_percent: Some(1.0), ..limit.clone() }, "`trailingPercent`"),
        (
            IbkrOrderSpec { adjust: Some(adjust), ..spec("STP", None, Some(180.0)) },
            "`triggerPrice`",
        ),
        (
            IbkrOrderSpec {
                tif: crate::execution::order::IbkrTif::Gtd,
                good_till_date: Some("20261109-14:30:00".into()),
                ..limit.clone()
            },
            "`goodTillDate`",
        ),
        (
            IbkrOrderSpec { good_after_time: Some("20261109-14:30:00".into()), ..limit.clone() },
            "`goodAfterTime`",
        ),
    ] {
        let why = order_json(&one, &c).expect_err(word).to_string();
        assert!(why.contains(word) && why.contains("Nothing was sent"), "{why}");
    }
}

/// **What one read of the order list says of a cancel in doubt**: only the cancel's end ends the order; a row still
/// working or pending the cancel, or a list that could not be read, is read again; a fill, another end, a word nobody
/// documents or no row settles nothing here.
#[test]
fn a_cancel_is_read_back_ended_only_by_its_end() {
    use super::{CancelRead, cancel_read};
    for word in ["Cancelled", "ApiCancelled", "Canceled"] {
        assert_eq!(cancel_read(true, Some(word)), CancelRead::Ended, "{word}");
    }
    for word in [
        "PendingCancel",
        "PreCancelled",
        "Submitted",
        "PreSubmitted",
        "PendingSubmit",
        "ApiPending",
    ] {
        assert_eq!(cancel_read(true, Some(word)), CancelRead::Again, "{word}");
    }
    assert_eq!(cancel_read(false, None), CancelRead::Again, "the list could not be read");
    for word in [Some("Filled"), Some("Inactive"), Some("SomethingNew"), None] {
        assert_eq!(cancel_read(true, word), CancelRead::Elsewhere, "{word:?}");
    }
}

/// IBKR's documented success of a modify (`orderSubmitSuccess`, the schema's own example) naming the modified order in
/// a working status is `Acknowledged` under that id (which `modify_order` keeps only once the order list shows the asked
/// terms: `tests/ibkr_cpapi_restored_cancel.rs`); a success naming another order, or no working status, says nothing of
/// the modify: UNCONFIRMED, of unknown outcome. The documented error (`orderModifyErrorExample`) is the venue's refusal,
/// and a question refuses.
#[test]
fn a_modify_reply_naming_the_order_in_a_working_status_is_acknowledged_under_its_id() {
    let ok = serde_json::json!([{ "order_id": "1370093239", "order_status": "PreSubmitted", "encrypt_message": "1" }]);
    assert_eq!(
        modify_outcome_of(&ok, &"1370093239".into()),
        ModifyOutcome::Acknowledged { venue_order_id: "1370093239".into() }
    );
    for (reply, key) in [
        (ok.clone(), "42"),
        (serde_json::json!([{ "order_id": "1370093239" }]), "1370093239"),
        (serde_json::json!([{ "order_id": "1370093239", "order_status": "Filled" }]), "1370093239"),
    ] {
        match modify_outcome_of(&reply, &key.into()) {
            ModifyOutcome::Refused(why, refusal) => {
                assert!(why.to_string().contains("modify unconfirmed"), "{why}");
                assert_eq!(refusal, vike_model::RefusalOrderId::OutcomeUnknown);
            }
            other => panic!("expected Refused(unconfirmed) for {reply} of {key}, got {other:?}"),
        }
    }
    let bad = serde_json::json!({ "error": "OrderID 123456 doesn't exist" });
    match modify_outcome_of(&bad, &"123456".into()) {
        ModifyOutcome::Refused(why, refusal) => {
            assert!(why.to_string().contains("doesn't exist"), "{why}");
            assert_eq!(refusal, vike_model::RefusalOrderId::VenueRefused);
        }
        other => panic!("expected Refused, got {other:?}"),
    }
    let q = serde_json::json!([{ "id": "r1", "message": ["sure?"] }]);
    assert!(matches!(modify_outcome_of(&q, &"1370093239".into()), ModifyOutcome::Refused(..)));
}

/// The Client Portal's ticket says the side and the lifetime in IB's words, written from the typed spec here and read
/// back nowhere: `BUY`/`SELL`, and each lifetime the ticket takes as its own word.
#[test]
fn the_ticket_writes_the_side_and_the_lifetime_in_ibs_words() {
    use crate::execution::order::{IbkrOrderSpec, IbkrSide, IbkrTif};
    let c = crate::instrument::contract::parse_simplified("AAPL.SMART.USD").unwrap();
    let limit = spec("LMT", Some(150.0), None);
    for (action, word) in [(IbkrSide::Buy, "BUY"), (IbkrSide::Sell, "SELL")] {
        let body = order_json(&IbkrOrderSpec { action, ..limit.clone() }, &c).unwrap();
        assert_eq!(body["side"], word);
    }
    for (tif, word) in [
        (IbkrTif::Gtc, "GTC"),
        (IbkrTif::Day, "DAY"),
        (IbkrTif::Ioc, "IOC"),
        (IbkrTif::Fok, "FOK"),
        (IbkrTif::Opg, "OPG"),
    ] {
        let body = order_json(&IbkrOrderSpec { tif, ..limit.clone() }, &c).unwrap();
        assert_eq!(body["tif"], word, "{tif:?}");
    }
}
