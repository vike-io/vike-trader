//! **Every shared bridge refusal renders back to its words** (decision 0319): each [`RefusalBridgeCoreOrder`]
//! variant, built at the edges its holes take, has a `checked_error()` (the renderer writes its `Display` byte for
//! byte), and its `Display` is the sentence its `format!` wrote before, spelled out inline here.

use super::*;
use crate::transport::{E_TIMEOUT_AMBIGUOUS, VenueApiError};
use vike_marketdata::Symbol;

/// Words a venue may say: empty, braces (never a hole), quotes, non-ASCII, a newline.
const WORDS: [&str; 5] =
    ["", "{words} is {not} a hole", "okx exec REFUSES \"BTC-USD-SWAP\"", "ЗАКАЗ ❌", "a\nb"];

/// Figures a plain `{x}` hole must render as `Display` writes them.
const HELD: [f64; 7] = [-0.0, 3.0, -0.1, 1e300, f64::NAN, f64::INFINITY, f64::NEG_INFINITY];

/// Waits a `{x:.1}` hole renders: an `Instant`'s elapsed seconds, always finite.
const WAITED: [f64; 4] = [0.0, 20.05, 21.0, 1e15];

fn renders(refusal: &RefusalBridgeCoreOrder) {
    assert!(
        refusal.checked_error().is_some(),
        "{refusal:?} does not render back to {:?}",
        refusal.to_string()
    );
}

#[test]
fn every_words_variant_renders_back_to_its_words() {
    for words in WORDS {
        let w = || words.to_string();
        for (refusal, old) in [
            (RefusalBridgeCoreOrder::Said { words: w() }, words.to_string()),
            (RefusalBridgeCoreOrder::SaidOutcomeUnknown { words: w() }, words.to_string()),
            (RefusalBridgeCoreOrder::Unreached { words: w() }, words.to_string()),
            (
                RefusalBridgeCoreOrder::ModifyOutcomeUnknown { words: w() },
                format!(
                    "modify outcome unknown (timed out after send; the venue may have applied it): {words}"
                ),
            ),
            (
                RefusalBridgeCoreOrder::CancelOutcomeUnknown { words: w() },
                format!(
                    "cancel outcome unknown (the venue may have cancelled it; the order stays live until the venue's \
                     word or a read by its order client id ends it): {words}"
                ),
            ),
            (
                RefusalBridgeCoreOrder::TriggerByUnsupported { source: w(), venue: w() },
                format!(
                    "trigger_by {words} is not supported on {words} — order refused, never silently coerced to a \
                     different trigger price series"
                ),
            ),
            (
                RefusalBridgeCoreOrder::PropertiesNotLoaded { venue: w(), symbol: w(), why: w() },
                format!(
                    "{words}: {words}: properties not loaded ({words}); the order was NOT sent, and the properties \
                     are fetched again"
                ),
            ),
        ] {
            renders(&refusal);
            assert_eq!(refusal.to_string(), old);
        }
        for code in [0, E_TIMEOUT_AMBIGUOUS, -2011, i64::MIN, i64::MAX] {
            let err = VenueApiError { code, msg: w(), http_status: None };
            let coded = RefusalBridgeCoreOrder::coded(&err);
            renders(&coded);
            assert_eq!(
                coded.to_string(),
                err.to_string(),
                "the carrier writes the error as its Display does"
            );
        }
    }
}

/// The cancel and modify answers of a failed call keep the words they had: OUTCOME UNKNOWN for a reply lost after
/// the send, the venue's words verbatim for a venue's code, and a call coded `0` (never sent) the transport's words,
/// never the venue's.
#[test]
fn a_failed_cancel_or_modify_is_worded_by_its_code() {
    let lost = VenueApiError {
        code: E_TIMEOUT_AMBIGUOUS,
        msg: "read timed out".into(),
        http_status: None,
    };
    let said = VenueApiError { code: -2011, msg: "Unknown order sent.".into(), http_status: None };
    let unsent = VenueApiError {
        code: 0,
        msg: "network error: connection refused".into(),
        http_status: None,
    };
    for failed in [
        RefusalBridgeCoreOrder::cancel_failed(&unsent),
        RefusalBridgeCoreOrder::modify_failed(&unsent),
    ] {
        assert_eq!(failed, RefusalBridgeCoreOrder::Unreached { words: unsent.msg.clone() });
    }
    match crate::rest::cancel_rejected(vike_order_sessions::test_support::key("c0"), &unsent) {
        vike_model::events::Event::OrderCancelRejected(r) => {
            let unreached = RefusalBridgeCoreOrder::Unreached { words: unsent.msg.clone() };
            assert_eq!(r.error.map(vike_errors::NestedError::written), unreached.checked_error());
            assert!(r.error.is_some());
            // the error's id names what its code did (`order.not_sent`'s outcome): nothing beside it
            assert_eq!(
                unreached.id().failure_outcome(),
                vike_utility::errors::FailureOutcome::NotSent
            );
            assert_eq!(unsent.refusal(), vike_model::RefusalOrderId::NotSent);
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(
        RefusalBridgeCoreOrder::cancel_failed(&lost),
        RefusalBridgeCoreOrder::CancelOutcomeUnknown { words: "read timed out".into() }
    );
    assert_eq!(
        RefusalBridgeCoreOrder::modify_failed(&lost),
        RefusalBridgeCoreOrder::ModifyOutcomeUnknown { words: "read timed out".into() }
    );
    for failed in
        [RefusalBridgeCoreOrder::cancel_failed(&said), RefusalBridgeCoreOrder::modify_failed(&said)]
    {
        assert_eq!(failed, RefusalBridgeCoreOrder::Said { words: "Unknown order sent.".into() });
    }
    let key = vike_order_sessions::test_support::key("c1");
    match crate::rest::cancel_rejected(key, &lost) {
        vike_model::events::Event::OrderCancelRejected(r) => {
            let unknown = RefusalBridgeCoreOrder::CancelOutcomeUnknown { words: lost.msg.clone() };
            assert!(unknown.to_string().starts_with("cancel outcome unknown"));
            assert_eq!(r.error.map(vike_errors::NestedError::written), unknown.checked_error());
            assert!(r.error.is_some());
        }
        other => panic!("{other:?}"),
    }
    match crate::rest::modify_rejected(key, &said, 5) {
        vike_model::events::Event::OrderModifyRejected(r) => {
            let venue_said = RefusalBridgeCoreOrder::Said { words: "Unknown order sent.".into() };
            assert_eq!(
                (r.error.map(vike_errors::NestedError::written), r.timestamp),
                (venue_said.checked_error(), 5)
            );
            assert!(r.error.is_some());
        }
        other => panic!("{other:?}"),
    }
    // A key the table did not give is our own refusal, carried in a `VenueApiError` by the doors: never `Said`.
    let unkeyed = VenueApiError {
        code: 0,
        msg: vike_execution::ORDER_KEY_NOT_IN_TABLE.into(),
        http_status: None,
    };
    let keyed =
        vike_execution::execution_engine::RefusalExecutionOrder::OrderKeyNotInTable.checked_error();
    match crate::rest::cancel_rejected(key, &unkeyed) {
        vike_model::events::Event::OrderCancelRejected(r) => {
            assert!(keyed.is_some());
            assert_eq!(r.error.map(vike_errors::NestedError::written), keyed);
        }
        other => panic!("{other:?}"),
    }
    match crate::rest::modify_rejected(key, &unkeyed, 5) {
        vike_model::events::Event::OrderModifyRejected(r) => {
            assert_eq!(r.error.map(vike_errors::NestedError::written), keyed);
        }
        other => panic!("{other:?}"),
    }
    match crate::rest::venue_confirms_absent(key, 9) {
        vike_model::events::Event::OrderRejected(r) => {
            let absent = RefusalBridgeCoreOrder::SubmitAbsent;
            assert_eq!(absent.to_string(), "submit timed out; venue confirms order absent");
            assert_eq!(r.error.map(vike_errors::NestedError::written), absent.checked_error());
            assert!(r.error.is_some());
        }
        other => panic!("{other:?}"),
    }
}

/// **Each shared refusal declares the outcome the catalog id its events carried said** (SPEC_NO_TEXT §5: beside an
/// `error` the id is no longer written, so the error alone says whether the order may be live): the doors' fixed
/// pairs, and the carriers a failed call is worded by against `VenueApiError::refusal` for every kind of code.
#[test]
fn each_shared_refusal_declares_the_outcome_its_id_said() {
    use RefusalBridgeCoreOrderId as Id;
    use vike_model::RefusalOrderId as Was;
    let mut rows: Vec<(&str, vike_utility::errors::FailureOutcome, Was)> = [
        (Id::SubmitAbsent, Was::NotSent), // `crate::rest::venue_confirms_absent`
        (Id::SubmitBatchUndeclared, Was::NotSent), // `crate::rest::refused`
        (Id::CancelBatchUndeclared, Was::VenueCapability),
        (Id::ExecThreadUnavailable, Was::NotSent), // `crate::exec_actor`'s `answer_unsent`
        (Id::DeadThread, Was::NotSent),
        (Id::DiedSending, Was::OutcomeUnknown),
        (Id::TooOldToSend, Was::NotSent), // `submit_refused`: `crate::rest::refused`
        (Id::TooOldToModify, Was::NotSent), // `crate::rest::modify_not_sent`
        (Id::LateCloseFlat, Was::NotSent),
        (Id::LateCloseFacing, Was::NotSent),
        (Id::PropertiesNotLoaded, Was::NotSent),
        (Id::TriggerByUnsupported, Was::VenueCapability),
        (Id::AlreadyGone, Was::VenueRefused),
        (Id::RejectedInGap, Was::VenueRefused), // binance's and deribit's resync
        // `crate::rest::VenueRestRefusing`'s cancel of an earlier process's order (`VenueFailure::own` coded `0`)
        (Id::CancelNotSentEarlierOrder, Was::NotSent),
    ]
    .into_iter()
    .map(|(id, was)| (id.word(), id.failure_outcome(), was))
    .collect();
    // never sent, a lost reply, a venue's code, an HTTP status, a bridge-local code
    for code in [0, E_TIMEOUT_AMBIGUOUS, -2011, 404, -9_001] {
        let err = VenueApiError { code, msg: "m".into(), http_status: None };
        for carrier in [
            RefusalBridgeCoreOrder::words_of(&err),
            RefusalBridgeCoreOrder::cancel_failed(&err),
            RefusalBridgeCoreOrder::modify_failed(&err),
        ] {
            rows.push((carrier.id().word(), carrier.id().failure_outcome(), err.refusal()));
        }
    }
    crate::error_table::assert_outcomes_kept(&rows);
}

/// The shared hook: a bridge's OWN sentence riding a cancel's failure is answered as the bridge's refusal, its words
/// byte for byte and the catalog id its code names; a lost reply stays OUTCOME UNKNOWN in the shared words, and a
/// failure that is not the bridge's own is `cancel_rejected`'s answer.
#[test]
fn a_cancel_failure_in_the_bridges_own_words_carries_its_refusal() {
    let own = RefusalBridgeCoreOrder::PropertiesNotLoaded {
        venue: "v".into(),
        symbol: "S".into(),
        why: "no row".into(),
    };
    let key = vike_order_sessions::test_support::key("c2");
    for code in [0, -9_002, 51_412] {
        let failure = VenueFailure::own(code, own.clone());
        assert_eq!(failure.err, VenueApiError { code, msg: own.to_string(), http_status: None });
        assert_eq!(failure.to_string(), own.to_string());
        match crate::rest::cancel_rejected_by(key, &failure) {
            vike_model::events::Event::OrderCancelRejected(r) => {
                // the bridge's own refusal, alone: it renders the words its `err` carries
                assert_eq!(r.error.map(vike_errors::NestedError::written), own.checked_error());
                assert!(r.error.is_some());
            }
            other => panic!("{other:?}"),
        }
    }
    let lost = VenueFailure::own(E_TIMEOUT_AMBIGUOUS, own.clone());
    assert_eq!(
        crate::rest::cancel_rejected_by(key, &lost),
        crate::rest::cancel_rejected(key, &lost.err),
        "a lost reply is OUTCOME UNKNOWN whoever worded it"
    );
    for err in [
        VenueApiError { code: -2011, msg: "Unknown order sent.".into(), http_status: None },
        VenueApiError { code: 0, msg: "network error: refused".into(), http_status: None },
    ] {
        let failure = VenueFailure::from(err.clone());
        assert_eq!(failure.own, None);
        assert_eq!(
            crate::rest::cancel_rejected_by(key, &failure),
            crate::rest::cancel_rejected(key, &err)
        );
        assert_eq!(failure.err, err);
    }
}

/// `crate::rest::VenueRestRefusing`'s cancel of an earlier process's order is OUR sentence with the refusal inside:
/// a typed refusal as its own error (never its words), a refusal with no error (a venue's words) as text. Each renders back, and a
/// screen reads the whole sentence.
#[test]
fn the_refusing_cancel_carries_its_refusal_typed() {
    let reason = RefusalBridgeCoreOrder::PropertiesNotLoaded {
        venue: "v".into(),
        symbol: "S".into(),
        why: "no row".into(),
    };
    let untyped =
        VenueFailure::from(VenueApiError { code: 0, msg: "refused".into(), http_status: None });
    for (why, param) in [
        (
            vike_errors::CarriedReason::of(&reason),
            vike_errors::ParamValue::error(reason.error_code()),
        ),
        (vike_errors::CarriedReason::of(&untyped), vike_errors::ParamValue::text("refused")),
    ] {
        let words = format!(
            "{why}; this cancel was NOT sent, and an earlier process placed this order, so the venue may still \
             hold it"
        );
        let refusal = RefusalBridgeCoreOrder::CancelNotSentEarlierOrder { why };
        renders(&refusal);
        assert_eq!(refusal.to_string(), words);
        let code = refusal.checked_error().expect("renders");
        assert_eq!(code.params(), [param]);
        assert_eq!(
            Some(vike_errors_table::words_of(vike_errors::HubKey::LOCAL, &code)),
            Some(words)
        );
    }
}

/// The unit variants are the constants other crates match, their one home.
#[test]
fn every_unit_variant_renders_back_to_its_constant() {
    for (refusal, words) in [
        (RefusalBridgeCoreOrder::AlreadyGone, crate::exec_actor::ALREADY_GONE_REASON),
        (RefusalBridgeCoreOrder::SubmitAbsent, "submit timed out; venue confirms order absent"),
        (RefusalBridgeCoreOrder::RejectedInGap, "reconcile: order rejected during reconnect gap"),
        (RefusalBridgeCoreOrder::ClosedInGap, "reconcile: order closed during reconnect gap"),
        (
            RefusalBridgeCoreOrder::CancelBatchUndeclared,
            crate::exec_actor::CANCEL_BATCH_UNDECLARED_REASON,
        ),
        (
            RefusalBridgeCoreOrder::SubmitBatchUndeclared,
            crate::exec_actor::SUBMIT_BATCH_UNDECLARED_REASON,
        ),
        (RefusalBridgeCoreOrder::ExecThreadUnavailable, "venue exec thread unavailable"),
        (RefusalBridgeCoreOrder::DeadThread, crate::exec_actor::DEAD_THREAD_REASON),
        (RefusalBridgeCoreOrder::DiedSending, crate::exec_actor::DIED_SENDING_REASON),
    ] {
        renders(&refusal);
        assert_eq!(refusal.to_string(), words);
    }
}

#[test]
fn every_figure_variant_renders_back_to_its_old_words() {
    for waited_s in WAITED {
        for max_s in [0, 20, u64::MAX] {
            let send = RefusalBridgeCoreOrder::TooOldToSend { waited_s, max_s };
            renders(&send);
            assert_eq!(
                send.to_string(),
                format!(
                    "this order was NOT sent. It waited {waited_s:.1} s behind earlier calls to the venue, past the \
                     {max_s} s an order may wait, so nothing was signed or sent. Send it again if it is still wanted."
                )
            );
            let modify = RefusalBridgeCoreOrder::TooOldToModify { waited_s, max_s };
            renders(&modify);
            assert_eq!(
                modify.to_string(),
                format!(
                    "this modify was NOT sent. It waited {waited_s:.1} s behind earlier calls to the venue, past the \
                     {max_s} s an modify may wait, so the order keeps its terms. Send it again if it is still wanted."
                )
            );
        }
    }
    for symbol in [Symbol::new("BTCUSDT"), Symbol::new("ETH/USD"), Symbol::new("ЖЁЛТЫЙ-PERP")]
    {
        let flat = RefusalBridgeCoreOrder::LateCloseFlat { symbol };
        renders(&flat);
        assert_eq!(flat.to_string(), late_close("flat", &symbol));
        for held in HELD {
            let facing = RefusalBridgeCoreOrder::LateCloseFacing { held, symbol };
            renders(&facing);
            assert_eq!(facing.to_string(), late_close(&format!("{held}"), &symbol));
        }
    }
}

/// `crate::exec_actor::late_close_size`'s sentence before it was typed.
fn late_close(held: &str, symbol: &Symbol) -> String {
    format!(
        "this close was NOT sent: it waited behind earlier calls to the venue, and the venue now holds nothing it \
         could close ({held} on `{symbol}`), so sending it would open a position. Check the position"
    )
}

/// What a shared door wrote: `event`'s `error`, checked to be `want`'s, and the words a screen renders from it through
/// `want`'s template, its holes named `names`.
fn written_alone(
    event: &vike_model::events::Event,
    want: &RefusalBridgeCoreOrder,
    names: &[&str],
) -> String {
    use vike_model::events::Event;
    let error = match event {
        Event::OrderRejected(r) => &r.error,
        Event::OrderCancelRejected(r) => &r.error,
        Event::OrderModifyRejected(r) => &r.error,
        other => panic!("not a refusal: {other:?}"),
    };
    let error = error.map(vike_errors::NestedError::written).expect("the error");
    assert_eq!(error, want.error_code(), "{event:?}");
    vike_errors::render_template(want.template(), names, error.params()).expect("renders")
}

/// **A shared door writes the `error` ALONE, and it renders the words the door wrote before** (the 4c step formats
/// nothing): each door's event, its error rendered through its id's template, is byte for byte the `reason` it carried
/// (the refusal's `Display`); words no variant carries leave no error and no words.
#[test]
fn a_shared_door_writes_the_error_alone_and_it_renders_the_old_words() {
    let key = vike_order_sessions::test_support::key("c3");
    let request = crate::execution_drive::limit(vike_model::Venue::Sim, "c3", "BTCUSDT", 0.01, 1.0);

    let absent = RefusalBridgeCoreOrder::SubmitAbsent;
    assert_eq!(
        written_alone(&crate::rest::venue_confirms_absent(key, 9), &absent, &[]),
        "submit timed out; venue confirms order absent"
    );

    let lost = VenueApiError {
        code: E_TIMEOUT_AMBIGUOUS,
        msg: "read timed out".into(),
        http_status: None,
    };
    let unknown = RefusalBridgeCoreOrder::CancelOutcomeUnknown { words: lost.msg.clone() };
    assert_eq!(
        written_alone(&crate::rest::cancel_rejected(key, &lost), &unknown, &["words"]),
        "cancel outcome unknown (the venue may have cancelled it; the order stays live until the venue's word or a \
         read by its order client id ends it): read timed out"
    );

    let said =
        VenueApiError { code: -2011, msg: "Unknown {order} sent.".into(), http_status: None };
    let venue_said = RefusalBridgeCoreOrder::Said { words: said.msg.clone() };
    assert_eq!(
        written_alone(&crate::rest::modify_rejected(key, &said, 5), &venue_said, &["words"]),
        "Unknown {order} sent."
    );

    let properties = crate::venue_adapter::properties_not_loaded("binance", "ETHUSDT", "HTTP 503");
    let refused = crate::rest::refused(&request, properties.clone());
    assert_eq!(
        written_alone(&refused[1], &properties, &["venue", "symbol", "why"]),
        "binance: ETHUSDT: properties not loaded (HTTP 503); the order was NOT sent, and the properties are \
         fetched again"
    );

    for waited_s in WAITED {
        let too_old = RefusalBridgeCoreOrder::TooOldToModify { waited_s, max_s: 5 };
        let refusal = vike_model::RefusalOrderId::NotSent;
        let event = crate::rest::modify_refused(key, refusal, too_old.clone(), 1);
        let words = written_alone(&event, &too_old, &["waited_s", "max_s"]);
        assert_eq!(words, too_old.to_string());
        assert!(words.contains(&format!("{waited_s:.1} s")), "{words}");
    }

    // A refusal with no error (a venue's words): no error (and, since the 4c step, no words).
    let words = VenueApiError { code: 0, msg: "no grid row for X".into(), http_status: None };
    let untyped = crate::rest::refused(&request, VenueFailure::from(words));
    match &untyped[1] {
        vike_model::events::Event::OrderRejected(r) => assert!(r.error.is_none(), "{r:?}"),
        other => panic!("{other:?}"),
    }
}
