//! **Every OANDA order refusal renders back to its words** (decision 0319): each [`RefusalOandaOrder`] and
//! [`RefusalOandaGrid`] variant, built at the edges its holes take, has a `checked_error()` (the renderer writes its
//! `Display` byte for byte), and its `Display` is the sentence the bridge wrote before it was typed, spelled out inline
//! here.

use vike_model::OrderType;

use super::*;

/// Words a venue or the transport may say: empty, braces (never a hole), quotes, non-ASCII, a newline.
const WORDS: [&str; 5] =
    ["", "{words} is {not} a hole", "OANDA REFUSES \"EUR_USD\"", "ЗАКАЗ ❌", "a\nb"];

/// Grid and quantity edges: zero both ways, tiny, a non-power-of-ten, huge, and the non-finite ones.
const FLOATS: [f64; 9] =
    [0.0, -0.0, 1e-9, 0.3, 12.5, 1e300, f64::NAN, f64::INFINITY, f64::NEG_INFINITY];

fn renders(refusal: &impl vike_errors::ErrorEnum, old: &str) {
    assert!(refusal.checked_error().is_some(), "{refusal} does not render back to its words");
    assert_eq!(refusal.to_string(), old);
}

#[test]
fn every_grid_refusal_renders_back_to_its_words() {
    for x in FLOATS {
        renders(
            &RefusalOandaGrid::PriceOff { tick: x },
            &format!(
                "its price grid ({x}) is not a whole number of decimal places from 0 to {MAX_DECIMALS}: the \
                 instrument list's displayPrecision is missing, malformed or out of range"
            ),
        );
        renders(
            &RefusalOandaGrid::UnitOff { step: x },
            &format!(
                "its unit step ({x}) is not a whole number of decimal places from 0 to {MAX_DECIMALS}: the \
                 instrument list's tradeUnitsPrecision is missing, malformed or out of range"
            ),
        );
    }
}

/// The grid literals write the bound `8` out (a const hole would not render); this is what keeps it
/// `crate::instrument`'s `MAX_DECIMALS`.
#[test]
fn the_grid_bound_is_max_decimals() {
    assert_eq!(MAX_DECIMALS, 8);
}

#[test]
fn every_order_refusal_renders_back_to_its_words() {
    renders(&RefusalOandaOrder::RejectedNoReason, "rejected");
    renders(
        &RefusalOandaOrder::UnbuiltLimitIfTouched,
        "oanda builds no limit-if-touched order (a `take_profit` with a limit price): its MARKET_IF_TOUCHED \
         `priceBound` cancels the order past the bound instead of resting a limit; refused, never sent as a \
         market-if-touched",
    );
    for tif in ["", "opg", "cls", "{tif}"] {
        renders(
            &RefusalOandaOrder::UnbuiltAuction { tif },
            &format!(
                "oanda has no auction order (time in force `{tif}`); refused, never sent as an immediate market or \
                 a resting limit"
            ),
        );
    }
    for kind in ["stop_limit", "market_to_limit", "trailing_stop", "market", "", "{kind}"] {
        let kind = OrderType::from_stored(kind);
        renders(
            &RefusalOandaOrder::UnbuiltKind { kind: kind.clone() },
            &format!(
                "oanda builds no `{kind}` order (only market, limit, stop and a market-if-touched take_profit); \
                 refused, never sent as a market order"
            ),
        );
        renders(
            &RefusalOandaOrder::ReplaceNotResting { kind: kind.clone() },
            &format!("only a resting limit or stop order can be replaced, not {kind}"),
        );
    }
    for qty in FLOATS {
        renders(
            &RefusalOandaOrder::ReplaceQtyZero { qty },
            &format!("replacement quantity {qty} rounds to zero OANDA units"),
        );
    }
    for price in [None, Some(0.0), Some(-1.5), Some(f64::NAN), Some(f64::INFINITY)] {
        renders(
            &RefusalOandaOrder::ReplacePriceNotPositive { price: format!("{price:?}") },
            &format!("replacement price {price:?} is not a positive number"),
        );
    }
    for words in WORDS {
        let w = words.to_string();
        for status in [0, 1, 400, 504, u16::MAX] {
            renders(
                &RefusalOandaOrder::Http { status, words: w.clone() },
                &format!("OANDA error {status}: {words}"),
            );
            renders(
                &RefusalOandaOrder::HttpNotSent { status, words: w.clone() },
                &format!("OANDA error {status}: {words}"),
            );
            let lost = format!("OANDA error {status}: {words}");
            renders(
                &RefusalOandaOrder::ReplaceLostOldTerms { status, words: w.clone() },
                &format!(
                    "modify outcome unknown (timed out after send; the venue may have applied it): oanda: the \
                     replace's reply was lost ({lost}) and the venue, read after it, holds the old terms; the order \
                     keeps them"
                ),
            );
            renders(
                &RefusalOandaOrder::ReplaceLostUnread { status, words: w.clone() },
                &format!(
                    "modify outcome unknown (timed out after send; the venue may have applied it): oanda: the \
                     replace's outcome is UNKNOWN ({lost}) and the order could not be read back: the venue may have \
                     replaced it; the platform keeps the old terms until a reconcile reads the order"
                ),
            );
        }
        renders(
            &RefusalOandaOrder::NameNotSent { why: w.clone() },
            &format!("oanda: {words}; nothing was sent"),
        );
        // the shared refusal's own words: this bridge adds none
        let not_lent =
            RefusalBridgeCoreOrder::GridNotLent { symbol: "EURUSD".into(), why: w.clone() };
        renders(&RefusalOandaOrder::Grid { why: not_lent.clone() }, &not_lent.to_string());
        for (why, grid) in [
            (RefusalOandaGrid::PriceOff { tick: 0.3 }, "its price grid (0.3)"),
            (RefusalOandaGrid::UnitOff { step: f64::NAN }, "its unit step (NaN)"),
        ] {
            let why_words = why.to_string();
            assert!(why_words.starts_with(grid), "{why_words}");
            renders(
                &RefusalOandaOrder::GridRow { instrument: w.clone(), why },
                &format!("oanda: {words}: {why_words}"),
            );
        }
        renders(
            &RefusalOandaOrder::ReplaceNoCreate { order_client_id: w.clone() },
            &format!("no orderCreateTransaction in the replace reply for {words}"),
        );
        renders(
            &RefusalOandaOrder::CancelNoTransaction { order_client_id: w.clone() },
            &format!("no orderCancelTransaction for {words}"),
        );
    }
}

/// [`RefusalOandaOrder::http`] writes the transport's error as its own `Display` does, under OANDA's prefix: the words
/// every refused POST carried before it was typed, and the lost reply the replace refusals quote.
#[test]
fn the_http_refusal_is_the_transport_errors_words() {
    for words in WORDS {
        for status in [0, 1, 400, 404, 504] {
            let e = crate::transport::OANDA_HTTP.error(status, words);
            let http = RefusalOandaOrder::http(&e);
            assert_eq!(http.to_string(), e.to_string());
            assert!(http.checked_error().is_some(), "{http:?}");
        }
    }
}

/// **Each order refusal declares the outcome the catalog id its events carried said** (SPEC_NO_TEXT §5: beside an
/// `error` the id is no longer written, so the error alone says whether the order may be live): every pair
/// `crate::execution` writes, the POST's failure for each kind of status.
#[test]
fn each_order_refusal_declares_the_outcome_its_id_said() {
    use RefusalOandaOrderId as Id;
    use vike_bridge_core::refusals::RefusalBridgeCoreOrderId as Shared;
    use vike_model::RefusalOrderId as Was;
    // `reject_reason` is `map_order_response`'s, `map_replace_response`'s and `events_from_transactions`'
    let own = [
        (Id::RejectedNoReason, Was::VenueRefused), // `reject_reason`
        (Id::UnbuiltAuction, Was::VenueCapability), // `run_on`'s submit: `unbuilt_kind`
        (Id::UnbuiltLimitIfTouched, Was::VenueCapability), // `run_on`'s submit: `unbuilt_kind`
        (Id::UnbuiltKind, Was::VenueCapability),   // `run_on`'s submit: `unbuilt_kind`
        (Id::NameNotSent, Was::NotSent), // `run_on`'s submit and modify: `crate::names::wire_name`
        (Id::GridRow, Was::NotSent),     // `run_on`'s submit and modify: `lent_grid`
        (Id::Grid, Was::NotSent),        // `run_on`'s submit and modify: `GridBookLent`'s read
        (Id::ReplaceNotResting, Was::NotSent), // `run_on`'s modify: `resting_price`
        (Id::ReplaceQtyZero, Was::NotSent), // `run_on`'s modify: `build_replace_body_on`
        (Id::ReplacePriceNotPositive, Was::NotSent), // `run_on`'s modify: `build_replace_body_on`
        (Id::ReplaceNoCreate, Was::OutcomeUnknown), // `map_replace_response`
        (Id::ReplaceLostOldTerms, Was::OutcomeUnknown), // `modify_after_lost_reply`
        (Id::ReplaceLostUnread, Was::OutcomeUnknown), // `modify_after_lost_reply`
        (Id::CancelNoTransaction, Was::OutcomeUnknown), // `run_on`'s cancel
    ]
    .map(|(id, was)| (id.word(), id.failure_outcome(), was));
    let shared = [
        (Shared::Said, Was::VenueRefused),       // `reject_reason`
        (Shared::TooOldToSend, Was::NotSent),    // `run_on`'s submit, both asks
        (Shared::LateCloseFlat, Was::NotSent),   // `run_on`'s submit: `late_close_size`
        (Shared::LateCloseFacing, Was::NotSent), // `run_on`'s submit: `late_close_size`
        (Shared::TooOldToModify, Was::NotSent),  // `run_on`'s modify, both asks
        (Shared::GridNoLender, Was::NotSent),    // `GridBookLent`'s read, carried by `Grid`
        (Shared::GridNotLent, Was::NotSent),     // `GridBookLent`'s read, carried by `Grid`
    ]
    .map(|(id, was)| (id.word(), id.failure_outcome(), was));
    let mut rows = [own.as_slice(), shared.as_slice()].concat();
    // `run_on`'s submit: the POST's failure as `RefusalOandaOrder::http` names it, beside its error's id (never sent,
    // OANDA's refusal); one of unknown outcome is resolved, never refused.
    for status in [0, 400, 404] {
        let e = crate::transport::OANDA_HTTP.error(status, "m");
        let why = RefusalOandaOrder::http(&e);
        rows.push((why.id().word(), why.id().failure_outcome(), e.to_venue_error().refusal()));
    }
    // Not here: `vike_execution`'s `RefusalExecutionOrder::OrderKeyNotInTable` (`run_on`'s submit through
    // `vike_bridge_core::rest::refused`, and its modify) rides `order.not_sent` but declares Refused: vike-execution's.
    vike_bridge_core::error_table::assert_outcomes_kept(&rows);
}
