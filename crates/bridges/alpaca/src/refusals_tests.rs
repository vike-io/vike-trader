//! **Every alpaca order refusal renders back to its words** (decision 0319): each [`RefusalAlpacaOrder`] variant, built
//! at the edges its holes take, has a `checked_error()` (the renderer writes its `Display` byte for byte), and its
//! `Display` is the sentence the bridge wrote before it was typed, spelled out inline here.

use super::*;

/// Words a venue or the transport may say: empty, braces (never a hole), quotes, non-ASCII, a newline.
const WORDS: [&str; 5] =
    ["", "{words} is {not} a hole", "alpaca REFUSES \"BTC/USD\"", "ЗАКАЗ ❌", "a\nb"];

/// The fix [`RefusalAlpacaName::NotKept`] names, as the bridge's `ADD_A_ROW` wrote it before the literal held it.
const ADD_A_ROW: &str = "alpaca publishes no instrument list, so its kept list is the operator's rows: add a share \
     with `vike-trader data instruments add --venue alpaca AAPL --asset-class equity --quote USD --tick 0.01 --point-scale \
     100`, a coin the same way under the venue's pair and `--asset-class crypto_spot` (`BTC/USD`)";

fn renders(refusal: &RefusalAlpacaOrder, old: &str) {
    assert!(
        refusal.checked_error().is_some(),
        "{refusal:?} does not render back to {:?}",
        refusal.to_string()
    );
    assert_eq!(refusal.to_string(), old);
}

#[test]
fn every_order_refusal_renders_back_to_its_words() {
    renders(
        &RefusalAlpacaOrder::RefusedAfterTaking,
        "rejected: Alpaca refused the order after taking it; no further updates will occur",
    );
    renders(
        &RefusalAlpacaOrder::CancelRefused,
        "order_cancel_rejected: Alpaca refused the cancel (the order is already filled or closed, or a replace of \
         it is pending)",
    );
    for words in WORDS {
        for status in [0, 1, 422, u16::MAX] {
            let http = RefusalAlpacaOrder::Http { status, words: words.to_string() };
            renders(&http, &format!("alpaca HTTP {status}: {words}"));
            let not_sent = RefusalAlpacaOrder::HttpNotSent { status, words: words.to_string() };
            renders(&not_sent, &format!("alpaca HTTP {status}: {words}"));
            renders(
                &RefusalAlpacaOrder::CancelUnknownOrder {
                    order_client_id: words.to_string(),
                    status,
                    words: words.to_string(),
                },
                &format!("unknown order {words}: alpaca HTTP {status}: {words}"),
            );
            renders(
                &RefusalAlpacaOrder::CancelLookupFailed { status, words: words.to_string() },
                &format!("cancel not sent: the order lookup failed: alpaca HTTP {status}: {words}"),
            );
        }
        renders(
            &RefusalAlpacaOrder::CancelLookupNoOrder { order_client_id: words.to_string() },
            &format!("cancel not sent: the order lookup named no order for {words}"),
        );
        let not_kept = RefusalAlpacaName::NotKept { why: words.to_string() };
        assert_eq!(not_kept.to_string(), format!("alpaca: {words}; {ADD_A_ROW}"));
        assert!(not_kept.checked_error().is_some(), "{not_kept:?}");
        renders(
            &RefusalAlpacaOrder::NameNotSent { why: not_kept },
            &format!("alpaca: {words}; {ADD_A_ROW}; nothing was sent"),
        );
        renders(
            &RefusalAlpacaOrder::NameNotSent {
                why: RefusalAlpacaName::RowUnnamed { why: words.into() },
            },
            &format!("{words}; nothing was sent"),
        );
    }
}

/// [`RefusalAlpacaOrder::http`] writes the transport's error as its own `Display` does, under alpaca's prefix: the
/// words every refused POST, mint and cancel carried before they were typed.
#[test]
fn the_http_refusal_is_the_transport_errors_words() {
    for words in WORDS {
        for status in [0, 1, 404, 422, 503] {
            let e = crate::transport::ALPACA_HTTP.error(status, words);
            let http = RefusalAlpacaOrder::http(&e);
            assert_eq!(http.to_string(), e.to_string());
            assert!(http.checked_error().is_some(), "{http:?}");
            let not_sent = RefusalAlpacaOrder::http_not_sent(&e);
            assert_eq!(not_sent.to_string(), e.to_string());
            assert!(not_sent.checked_error().is_some(), "{not_sent:?}");
        }
    }
}

/// **Every order refusal this bridge emits declares the outcome its event's catalog id said** (the 4c outcome sweep:
/// beside an `error` the id is no longer written, so the error alone says whether the order may be live at the
/// venue). One row per (refusal, id) pair a producer of this crate writes; [`RefusalAlpacaOrder::http`]'s choice is
/// read against the id `VenueApiHttpError::to_venue_error` gives each status it is built at.
#[test]
fn each_order_refusal_declares_the_outcome_its_id_said() {
    use RefusalAlpacaOrderId as Id;
    use vike_bridge_core::refusals::RefusalBridgeCoreOrderId as Shared;
    use vike_model::RefusalOrderId as Was;
    let mut rows: Vec<(&str, vike_utility::errors::FailureOutcome, Was)> = [
        (Id::NameNotSent, Was::NotSent), // `crate::execution`'s `VenueRestAlpaca::rejected`, from `submit_as`
        (Id::HttpNotSent, Was::NotSent), // `rejected`: the token mint before the POST (`http_not_sent`)
        (Id::RefusedAfterTaking, Was::VenueRefused), // `crate::execution::event_mapper::decode_trade_event`
        (Id::CancelRefused, Was::VenueRefused),      // `decode_trade_event`
        // `VenueRestAlpaca::cancel_order_typed`, answered by `vike_bridge_core::rest::cancel_rejected_by`
        (Id::CancelUnknownOrder, Was::VenueRefused),
        (Id::CancelLookupFailed, Was::NotSent),
        (Id::CancelLookupNoOrder, Was::NotSent),
    ]
    .into_iter()
    .map(|(id, was)| (id.word(), id.failure_outcome(), was))
    .collect();
    rows.extend(
        [
            // `rejected` (`too_old_to_post`, `late_close_size`) and `submit_refused`'s `refused`
            (Shared::TooOldToSend, Was::NotSent),
            (Shared::LateCloseFlat, Was::NotSent),
            (Shared::LateCloseFacing, Was::NotSent),
        ]
        .map(|(id, was)| (id.word(), id.failure_outcome(), was)),
    );
    // `event_mapper::map_submit_answer` and the cancel DELETE (`cancel_failure`'s code, a status kept as itself): never
    // sent, Alpaca's refusals. A status that may have reached Alpaca ends nothing on a POST and is the shared
    // outcome-unknown words on a cancel.
    for status in [0, 404, 422] {
        let e = crate::transport::ALPACA_HTTP.error(status, "m");
        let why = RefusalAlpacaOrder::http(&e);
        rows.push((why.id().word(), why.id().failure_outcome(), e.to_venue_error().refusal()));
    }
    // left, another crate's (listed): `submit_order`'s key refusal, vike-execution's
    // `RefusalExecutionOrder::OrderKeyNotInTable` (declared refused) under `refused`'s `order.not_sent`
    vike_bridge_core::error_table::assert_outcomes_kept(&rows);
}
