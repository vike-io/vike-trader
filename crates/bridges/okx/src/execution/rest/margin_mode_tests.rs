//! The margin-mode step-2 un-hardcode, offline: `swap_td_mode`'s total mapping, the
//! byte-identity of the unset/Cross default vs the pre-flip hardcode, and the loud
//! no-wire deny for Cash (the `NoWire` transport PANICS on any REST call, proving a
//! denied mode never leaves the process). The golden-fixture pins live in
//! `tests/offline/r6_okx_parity.rs`; these are the scripted-transport twins.

use super::*;
use crate::test_support::{NoWire, signer};
use std::assert_matches;
use vike_order_sessions::test_support::key;

fn client() -> VenueRestOkx<NoWire> {
    VenueRestOkx {
        signer: signer(),
        transport: NoWire,
        base_url: "https://stub".into(),
        symbol: "BTC-USDT-SWAP".into(),
        properties: SymbolProperties {
            tick_size: 0.1,
            step_size: 0.01,
            min_qty: 0.01,
            ..Default::default()
        },
        ct_val: 0.01,
        leverage: 2.0,
        broker_code: None,
        sessions: vike_order_sessions::test_support::table(),
    }
}

fn limit_request(mode: Option<MarginMode>) -> OrderRequest {
    OrderRequest {
        order_client_id: key("vtMgnT1"),
        venue: vike_model::Venue::Okx,
        symbol: "BTC-USDT-SWAP".into(),
        side: 1,
        qty: 0.0002,
        order_type: vike_model::OrderType::Limit,
        price: Some(30000.0),
        margin_mode: mode,
        ..Default::default()
    }
}

#[test]
fn swap_td_mode_total_mapping() {
    assert_eq!(swap_td_mode(None).unwrap(), "cross", "unset = the pre-flip hardcode");
    assert_eq!(swap_td_mode(Some(MarginMode::Cross)).unwrap(), "cross");
    assert_eq!(swap_td_mode(Some(MarginMode::Isolated)).unwrap(), "isolated");
    let err = swap_td_mode(Some(MarginMode::Cash)).unwrap_err().to_string();
    assert!(err.contains("cash"), "{err}");
}

/// THE ADAPTER TIE for `VenueCapabilities::default_margin_mode` — the reason that field moved out of
/// the venue-OFFERS table and into the enforced one.
///
/// Every other field on the margin axis is vendor-doc transcription with nothing in the repo
/// to check it against. `default_margin_mode` is different in kind: it claims something about
/// bytes THIS adapter emits, and okx is the one venue whose builder actually emits them
/// (`swap_td_mode` → `tdMode`). So the declaration is asserted against the REAL builder rather
/// than against another declaration — the shape
/// `crates/bridges/deribit/src/execution/execution_tests.rs`'s `modify_answers_with_an_event_and_the_capabilities_say_it_is_supported` uses to tie
/// `supports_modify` to a real `rest.modify_order` call.
///
/// What is proven here, precisely: the mode the table NAMES as vike's default maps through the
/// real builder to the exact wire value an UNSET request produces. Declaring `Isolated` while
/// the builder still emits `"cross"` fails; changing the builder's unset arm to `"isolated"`
/// while the table still says `Cross` fails too. Neither side can move alone.
#[test]
fn okx_default_margin_mode_matches_the_td_mode_builder() {
    let declared = vike_venues::capabilities_for(VENUE).default_margin_mode;

    // The declared default, driven through the real builder, is what an unset request sends.
    assert_eq!(
        swap_td_mode(Some(declared)).expect("declared default must be a mode okx accepts"),
        swap_td_mode(None).expect("unset always builds"),
        "okx: default_margin_mode must name the mode an unset request actually wires"
    );

    // ...and that is `"cross"` today — spelled out so the pair above cannot pass by both
    // sides drifting together.
    assert_eq!(swap_td_mode(None).unwrap(), "cross");
    assert_eq!(declared, MarginMode::Cross);

    // The same value, through the FULL order path rather than the helper alone: tdMode is the
    // second param and carries exactly the declared default.
    let params = client().build_order_params(&limit_request(None), None).expect("unset builds");
    assert_eq!(params[1], ("tdMode", json!(swap_td_mode(Some(declared)).unwrap())));

    // Intra-table: an explicit request for the default is preflight-honorable.
    assert!(vike_venues::capabilities_for(VENUE).margin_modes.contains(&declared));
}

/// BYTE-IDENTITY: an unset margin_mode builds EXACTLY the params it always built (tdMode
/// "cross"), and an explicit Cross is indistinguishable from unset. Isolated flips ONLY the
/// tdMode pair.
#[test]
fn unset_and_cross_are_byte_identical_isolated_flips_only_tdmode() {
    let c = client();
    let unset = c.build_order_params(&limit_request(None), None).expect("unset builds");
    let cross =
        c.build_order_params(&limit_request(Some(MarginMode::Cross)), None).expect("cross builds");
    assert_eq!(unset, cross, "explicit Cross must equal the unset default");
    assert_eq!(unset[1], ("tdMode", json!("cross")));

    let iso = c
        .build_order_params(&limit_request(Some(MarginMode::Isolated)), None)
        .expect("isolated builds");
    assert_eq!(iso[1], ("tdMode", json!("isolated")));
    for (i, (pair_unset, pair_iso)) in unset.iter().zip(iso.iter()).enumerate() {
        if i != 1 {
            assert_eq!(pair_unset, pair_iso, "only tdMode may differ (index {i})");
        }
    }
    assert_eq!(unset.len(), iso.len());
}

/// Unified cross-venue attribution (task 4): a configured FD-broker code stamps `tag` onto the
/// wire body; absent, the key never appears at all — byte-identical to before `broker_code`
/// existed.
#[test]
fn tag_is_stamped_when_broker_code_present_and_absent_otherwise() {
    let c = client();
    let with = c
        .build_order_params(&limit_request(None), Some("5328c82e5542BCDE"))
        .expect("with-code builds");
    assert!(with.iter().any(|(k, v)| *k == "tag" && v == &json!("5328c82e5542BCDE")));
    let without = c.build_order_params(&limit_request(None), None).expect("without-code builds");
    assert!(without.iter().all(|(k, _)| *k != "tag"));
}

#[test]
fn cash_never_reaches_the_wire_on_submit() {
    let c = client();
    let events = c.submit_order(
        &limit_request(Some(MarginMode::Cash)),
        &vike_order_sessions::test_support::table(),
    );
    assert_eq!(events.len(), 2, "{events:?}");
    assert_matches!(events[0], Event::OrderSubmitted(_));
    match &events[1] {
        Event::OrderRejected(r) => {
            assert_eq!(r.order_client_id, key("vtMgnT1"));
            assert_eq!(
                r.error.map(vike_errors::NestedError::written),
                RefusalOkxOrder::CashOnSwap.checked_error(),
                "the venue's capability: {r:?}"
            );
        }
        other => panic!("want OrderRejected, got {other:?}"),
    }
}

#[test]
fn cash_never_reaches_the_wire_on_stop_algo() {
    let c = client();
    let mut req = limit_request(Some(MarginMode::Cash));
    req.order_type = vike_model::OrderType::Stop;
    req.trigger_price = Some(25000.0);
    let events = c.submit_order(&req, &vike_order_sessions::test_support::table()); // routes to submit_stop_algo
    assert_eq!(events.len(), 2, "{events:?}");
    assert_matches!(events[0], Event::OrderSubmitted(_));
    let Event::OrderRejected(r) = &events[1] else { panic!("{events:?}") };
    assert_eq!(
        r.error.map(vike_errors::NestedError::written),
        RefusalOkxOrder::CashOnSwap.checked_error(),
        "the venue's capability: {r:?}"
    );
}

/// Trigger-source pins on the pure stop-algo body: `None` emits NO `slTriggerPxType`
/// (byte-identical to the pre-`trigger_by` params — the venue default `last` rules); a
/// requested source appends the authority row's wire string as the tail param, base
/// params untouched.
#[test]
fn stop_algo_trigger_by_maps_and_default_stays_bare() {
    let c = client();
    let stop = |tb: Option<vike_model::TriggerBy>| {
        let mut r = limit_request(None);
        r.order_type = vike_model::OrderType::Stop;
        r.price = None;
        r.trigger_price = Some(25000.0);
        r.trigger_by = tb;
        r
    };
    // the id the client renders for the request's key
    let id = |r: &OrderRequest| c.sessions.render(r.order_client_id);
    let bare = c.build_stop_algo_params(&stop(None), &id(&stop(None)), "cross");
    assert!(bare.iter().all(|(k, _)| *k != "slTriggerPxType"), "None = venue default, no param");
    assert_eq!(bare.last().unwrap().0, "slOrdPx", "unchanged tail");
    for (tb, wire) in [
        (vike_model::TriggerBy::Last, "last"),
        (vike_model::TriggerBy::Mark, "mark"),
        (vike_model::TriggerBy::Index, "index"),
    ] {
        let request = stop(Some(tb));
        let params = c.build_stop_algo_params(&request, &id(&request), "cross");
        assert_eq!(params.last().unwrap(), &("slTriggerPxType", json!(wire)), "{tb:?}");
        assert_eq!(&params[..params.len() - 1], &bare[..], "{tb:?}: base params untouched");
    }
}

/// **OKX-1 at the call sites:** a client whose instId is of no known form (`BTCUSDT`, a binance name) names no
/// `instType`: the order body, the stop and both history reads are refused in words and nothing reaches the wire
/// (`NoWire` panics on any request). Before, each was stamped `instType=SWAP`.
#[test]
fn an_id_of_no_known_form_is_refused_with_nothing_sent() {
    let c = VenueRestOkx { symbol: "BTCUSDT".into(), ..client() };
    let unknown =
        crate::refusals::RefusalOkxInstrument::UnknownForm { inst_id: "BTCUSDT".to_string() };
    let why = c.build_order_params(&limit_request(None), None).expect_err("no class, no body");
    assert_eq!(why, unknown.to_string());
    let mut stop = limit_request(None);
    stop.order_type = vike_model::OrderType::Stop;
    stop.trigger_price = Some(29_000.0);
    let events = c.submit_stop_algo(&stop);
    let [Event::OrderSubmitted(_), Event::OrderRejected(r)] = &events[..] else {
        panic!("{events:?}")
    };
    assert_eq!(
        r.error.map(vike_errors::NestedError::written),
        unknown.checked_error(),
        "not guessed, NOT sent: {r:?}"
    );
    for read in [c.get_orders_history(10), c.get_fills_history(10)] {
        let why = read.expect_err("no class, no read");
        assert_eq!(why.msg, unknown.to_string());
    }
}

#[test]
fn batch_of_denied_modes_rejects_all_without_wire() {
    let c = client();
    let mut r2 = limit_request(Some(MarginMode::Cash));
    r2.order_client_id = key("vtMgnT2");
    let events = VenueRestOkx::submit_batch(&c, &[limit_request(Some(MarginMode::Cash)), r2]);
    // 2 Submitted then 2 Rejected — no chunk is ever sent (NoWire would panic).
    assert_eq!(events.len(), 4, "{events:?}");
    assert_matches!(events[0], Event::OrderSubmitted(_));
    assert_matches!(events[1], Event::OrderSubmitted(_));
    assert_matches!(&events[2], Event::OrderRejected(r) if r.order_client_id == key("vtMgnT1"));
    assert_matches!(&events[3], Event::OrderRejected(r) if r.order_client_id == key("vtMgnT2"));
    for event in &events[2..] {
        let Event::OrderRejected(r) = event else { unreachable!() };
        assert_eq!(
            r.error.map(vike_errors::NestedError::written),
            RefusalOkxOrder::CashOnSwap.checked_error(),
            "the venue's capability: {r:?}"
        );
    }
}
