//! **Every order refusal of this bridge renders back to its words** (decision 0319): each [`RefusalCtraderOrder`]
//! variant, built at the edges its holes take, has a `checked_error()` (the renderer writes its `Display` byte for
//! byte), and its `Display` is the sentence it carried before it was typed, spelled out here where its const is gone.

use std::time::Duration;

use vike_model::OrderType;

use super::*;

/// Words a hole may carry: empty, braces (never a hole), quotes, non-ASCII, a newline.
const WORDS: [&str; 5] = ["", "{why} is {not} a hole", "a \"quoted\" name", "ЗАКАЗ ❌", "a\nb"];

/// Figures a plain `{x}` hole must render as `Display` writes them.
const FIGURES: [f64; 7] = [-0.0, 3.0, -0.1, 1e300, f64::NAN, f64::INFINITY, f64::NEG_INFINITY];

fn renders(refusal: &RefusalCtraderOrder, old: &str) {
    assert!(
        refusal.checked_error().is_some(),
        "{refusal:?} does not render back to {:?}",
        refusal.to_string()
    );
    assert_eq!(refusal.to_string(), old, "{refusal:?}");
}

#[test]
fn every_fixed_sentence_renders_back_to_its_words() {
    use RefusalCtraderOrder as R;
    let fixed = [
        (R::ActorGone, "ctrader actor thread gone"),
        (R::ReduceToZero, "reduce resolved to zero closable volume"),
        (
            R::ExitLegUnmappable,
            "unmappable order (a leg of an exit that spans positions: unknown symbol, sub-minimum volume, or missing \
             price)",
        ),
        (R::AuctionLifetime, crate::execution::AUCTION_LIFETIME_UNSUPPORTED),
        (R::NothingLeftAfterTheClose, crate::execution::NOTHING_LEFT_AFTER_THE_CLOSE),
        (R::ClosingInFlight, "opposing exposure already closing in flight; retry after it settles"),
        (R::NothingToReduce, crate::execution::NOTHING_TO_REDUCE),
        (R::PositionsUnverified, crate::execution::POSITIONS_UNVERIFIED),
        (R::ExitAlreadyCovered, crate::execution::EXIT_ALREADY_COVERED),
        (R::ExitSpansPositions, crate::execution::EXIT_SPANS_POSITIONS),
        (R::NoPositionToBindAnExit, crate::execution::NO_POSITION_TO_BIND_AN_EXIT),
        (
            R::CappedBelowMinimum,
            "unmappable order (sub-minimum volume once capped at the room its position has)",
        ),
        (R::Unmappable, "unmappable order (unknown symbol, sub-minimum volume, or missing price)"),
        (R::StopLimitLifetime, crate::feed::decode::STOP_LIMIT_LIFETIME_UNSUPPORTED),
        (R::StopLimitShortOfTheTrigger, crate::feed::decode::STOP_LIMIT_LIMIT_SHORT_OF_THE_TRIGGER),
        (R::StopLimitOffThePoints, crate::feed::decode::STOP_LIMIT_LIMIT_OFF_THE_POINTS),
        (R::StopLimitPointUnknown, crate::feed::decode::STOP_LIMIT_POINT_UNKNOWN),
        (R::BookUnavailable, "ctrader: the position book is unavailable"),
        (
            R::LegNotAcknowledged,
            "no venue orderId for a leg of this exit (not yet acknowledged); nothing was cancelled",
        ),
        (R::NotAcknowledged, "no venue orderId for order client id (not yet acknowledged)"),
        (
            R::SplitExitModify,
            "ctrader: an exit that spans several positions rests as one order per position and cannot be modified \
             in place; cancel it and place the new terms",
        ),
        (
            R::StopLimitModifyNeedsPrices,
            "ctrader: a stop_limit modify needs the resting order's trigger and limit prices",
        ),
        (R::WriteFailedSubmit, "submit write failed; connection reset"),
        (R::WriteFailedCancel, "cancel write failed; connection reset"),
        (R::WriteFailedModify, "modify write failed; connection reset"),
        (R::WriteFailedClose, "close-position write failed; connection reset"),
        (
            R::ActorEnding,
            "ctrader: this connection to the venue is shutting down, so this was not sent and will not be; an \
             order it was to cancel or modify still rests at the venue as it was",
        ),
        (
            R::CloseUnanswered,
            "ctrader: the connection to the venue dropped before this close was answered, and the venue still \
             lists the position, so this close is over; send it again if it is still wanted",
        ),
        (R::ExitFilledInPart, "an exit leg ended without a fill; the exit filled in part"),
    ];
    for (refusal, old) in fixed {
        renders(&refusal, old);
    }
}

/// The grant's refusal names the command that re-issues it: the literal spells `REAUTHORIZE_COMMAND` out, so the two
/// must not drift apart.
#[test]
fn a_dead_grant_names_the_reauthorize_command_verbatim() {
    renders(
        &RefusalCtraderOrder::NotAuthorized,
        &format!(
            "ctrader: the trading account is NOT AUTHORIZED: the venue refused its access token and the refresh \
             was refused too, so nothing was sent; re-issue the grant with `{REAUTHORIZE_COMMAND}`"
        ),
    );
}

#[test]
fn every_worded_variant_renders_back_to_its_words() {
    for words in WORDS {
        let why = RefusalCtraderName::Untranslated { why: words.to_string() };
        renders(
            &RefusalCtraderOrder::NameRefused { why },
            &format!("ctrader: {words}; nothing was sent"),
        );
        renders(
            &RefusalCtraderOrder::SymbolRestricted {
                name: words.to_string(),
                mode: words,
                meaning: words,
            },
            &format!(
                "ctrader: {words} is not tradable on this account: {words} ({words}); nothing was sent. A \
                 reduce_only order, or one no larger than an open position it closes, still goes through. This is \
                 the latest state the broker reported to this session (at connect, or in a symbol-changed event)"
            ),
        );
        let kind = OrderType::Unrecognized(words.to_string());
        renders(
            &RefusalCtraderOrder::KindUnsupported { kind },
            &format!(
                "unmappable order: {words} is not supported on this venue (market, limit, stop and stop_limit only)"
            ),
        );
    }
    for kind in OrderType::KNOWN {
        let old = format!(
            "unmappable order: {} is not supported on this venue (market, limit, stop and stop_limit only)",
            kind.as_str()
        );
        renders(&RefusalCtraderOrder::KindUnsupported { kind: kind.clone() }, &old);
    }
    for hold_for in
        [Duration::ZERO, Duration::from_millis(1_500), Duration::from_secs(20), Duration::MAX]
    {
        renders(
            &RefusalCtraderOrder::NoSession { held: format!("{hold_for:?}") },
            &format!(
                "ctrader: no session with the venue for {hold_for:?}, so this was not sent and will not be"
            ),
        );
    }
}

/// **Every order refusal this bridge emits declares the outcome its event's catalog id said** (the 4c outcome sweep:
/// beside an `error` the id is no longer written, so the error alone says whether the order may be live at the
/// venue). One row per (refusal, id) pair a producer of this crate writes.
#[test]
fn each_order_refusal_declares_the_outcome_its_id_said() {
    use RefusalCtraderOrderId as Id;
    use vike_bridge_core::refusals::RefusalBridgeCoreOrderId as Shared;
    use vike_model::RefusalOrderId as Was;
    use vike_venues::refusals::RefusalVenuesOrderId as Venues;
    let mut rows: Vec<(&str, vike_utility::errors::FailureOutcome, Was)> = [
        (Id::ReduceToZero, Was::NotSent), // `crate::execution::ExecutionClientCtrader`'s `route_close`
        // `route_close`, `submit_split`, `close_all`, `submit`, `cancel_legs`, `cancel_not_sent`, `modify_by`
        (Id::ActorGone, Was::NotSent),
        (Id::ExitLegUnmappable, Was::NotSent), // `submit_split`
        (Id::AuctionLifetime, Was::VenueCapability), // `submit`
        (Id::NameRefused, Was::NotSent),       // `wire_request`: `submit`, `modify_by`
        (Id::SymbolRestricted, Was::NotSent),  // `symbol_state_refusal`
        (Id::NothingLeftAfterTheClose, Was::NotSent), // `submit`
        (Id::ClosingInFlight, Was::NotSent),   // `submit`: a market reduce, a resting exit
        (Id::NothingToReduce, Was::NotSent),   // `submit`
        (Id::PositionsUnverified, Was::NotSent), // `submit`
        (Id::ExitAlreadyCovered, Was::NotSent), // `submit`
        (Id::ExitSpansPositions, Was::NotSent), // `submit`
        (Id::NoPositionToBindAnExit, Was::NotSent), // `submit`
        (Id::CappedBelowMinimum, Was::NotSent), // `submit`
        (Id::StopLimitLifetime, Was::VenueCapability), // `submit`
        // `crate::feed::decode::stop_limit_slippage`: `submit`, and `amend_order_req` under `modify_by`
        (Id::StopLimitShortOfTheTrigger, Was::NotSent),
        (Id::StopLimitOffThePoints, Was::NotSent),
        (Id::StopLimitPointUnknown, Was::NotSent),
        (Id::Unmappable, Was::NotSent),                 // `submit`
        (Id::KindUnsupported, Was::VenueCapability),    // `submit`
        (Id::BookUnavailable, Was::NotSent),            // `cancel_legs`
        (Id::LegNotAcknowledged, Was::NotSent),         // `cancel_legs`
        (Id::NotAcknowledged, Was::NotSent),            // `cancel_by`, `modify_by`
        (Id::SplitExitModify, Was::VenueCapability),    // `modify_by`
        (Id::ModifyPastTheRoom, Was::NotSent),          // `modify_by`
        (Id::StopLimitModifyNeedsPrices, Was::NotSent), // `crate::feed::decode::amend_order_req`
        (Id::ModifyBelowMinimum, Was::NotSent),         // `amend_order_req`
        // `crate::transport::connection::outbound`'s `write_failure_event` (a close through `close_terminal_event`)
        (Id::WriteFailedSubmit, Was::NotSent),
        (Id::WriteFailedCancel, Was::NotSent),
        (Id::WriteFailedModify, Was::NotSent),
        (Id::WriteFailedClose, Was::NotSent),
        // `outbound`'s `refuse_order_command`: `session`'s `refuse_the_queue` and `HeldCommands`
        (Id::ActorEnding, Was::NotSent),
        (Id::NoSession, Was::NotSent),
        (Id::NotAuthorized, Was::NotSent),
        (Id::CloseUnanswered, Was::NotSent), // `crate::transport::connection::reconcile`'s `end_stranded_closes`
    ]
    .into_iter()
    .map(|(id, was)| (id.word(), id.failure_outcome(), was))
    .collect();
    rows.extend(
        [
            (Shared::DeadThread, Was::NotSent), // `actor`'s dead loop, through `refuse_order_command`
            // `decode::execution_event_to_events` (ORDER_REJECTED, ORDER_CANCEL_REJECTED), `inbound`'s
            // `order_refusal`, `cancel_refused` and `close_failure_terminal`
            (Shared::Said, Was::VenueRefused),
            (Shared::SaidOutcomeUnknown, Was::OutcomeUnknown), // `inbound`'s `cancel_refused`, a code left open
        ]
        .map(|(id, was)| (id.word(), id.failure_outcome(), was)),
    );
    // `refuse_order_command` while the FX market is closed (`ConnectionConfig::fx_held_words`)
    let fx = Venues::FxLoginClosed;
    rows.push((fx.word(), fx.failure_outcome(), Was::NotSent));
    vike_bridge_core::error_table::assert_outcomes_kept(&rows);
}

#[test]
fn every_figured_variant_renders_back_to_its_words() {
    for q in FIGURES {
        for room in FIGURES {
            renders(
                &RefusalCtraderOrder::ModifyPastTheRoom { qty: q, room },
                &format!(
                    "ctrader: a bound reduce_only exit cannot be modified to {q} units: its position has room for \
                     {room} units of this kind of exit (it would close more than the position holds)"
                ),
            );
            renders(
                &RefusalCtraderOrder::ModifyBelowMinimum { qty: q, min: room },
                &format!(
                    "ctrader: the new quantity {q} is below the symbol's minimum order volume ({room} units)"
                ),
            );
        }
    }
}

/// **Every link note renders back to the words the session's consts held** (decision 0319; the observe spec's §3 row
/// L): its checked code is its code, and its `Display` and a screen's words (`vike_execution::testing::said`, through
/// the generated table) are the old literal, kept here; every id is built.
#[test]
fn every_link_note_renders_back_to_its_words() {
    use NoteCtraderLink as N;
    let old = [
        (
            N::SessionGone,
            "the venue says this trading account is not authorized on its socket; a new session is being opened",
        ),
        (
            N::SessionGoneAgain,
            "the venue says this trading account is not authorized on its socket, again, less than a minute after a new session opened",
        ),
        (
            N::OnTheSameSocket,
            "orders still go out on this socket and the venue answers each, refusing it while it says this; a new session is tried at most once a minute",
        ),
        (
            N::WaitingForASession,
            "an order or a modify waits up to 20 s for the new session and goes out when it opens; past that it is refused by name and never sent; a close or a cancel waits for the session however long it takes",
        ),
        (
            N::GrantIsDead,
            "every order, close, modify and cancel is refused by name and nothing is sent until the grant works again",
        ),
    ];
    for (note, old) in &old {
        assert_eq!(note.checked_error(), Some(note.error_code()), "{note:?}");
        assert_eq!(note.to_string(), *old, "{note:?}: its words are the old ones");
        let screen = vike_execution::testing::said(Some(&note.error_code()), "<not in the table>");
        assert_eq!(screen, *old, "{note:?}: a screen's words");
    }
    let built: Vec<_> = old.iter().map(|(note, _)| note.id()).collect();
    assert_eq!(built, NoteCtraderLinkId::ALL, "every id is built");
}
