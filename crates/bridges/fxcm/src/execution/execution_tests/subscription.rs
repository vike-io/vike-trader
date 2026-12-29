//! The reason an instrument could not be subscribed, riding on the order's refusal, and a first order's one subscription.

// ---- the reason an instrument could not be subscribed rides on the order's refusal ---------------------

fn unknown_note() -> crate::instrument::subscription::Failure {
    crate::instrument::subscription::Failure {
        why: crate::refusals::RefusalFxcmSubscribe::CannotItself {
            instrument: "EUR/JPY".to_string(),
            gap: "the shim is older".to_string(),
        },
        transient: true,
    }
}

fn offer_not_found() -> crate::refusals::RefusalFxcmOrder {
    crate::refusals::RefusalFxcmOrder::Native { code: -3, message: "offer not found".into() }
}

fn refused_by_the_venue() -> super::Placement {
    Err((vike_model::RefusalOrderId::VenueRefused, Box::new(offer_not_found()), None))
}

/// A refusal by the venue of an order whose subscription could not be made (unknown outcome, an older shim, a
/// connection that is not `Demo`) carries BOTH reasons, so the operator is never left with the bare "offer not found".
#[test]
fn a_refused_order_carries_why_its_instrument_was_not_subscribed() {
    let note = unknown_note();
    let merged = super::with_subscription_note(Some(&note), refused_by_the_venue());
    let Err((refusal, why, _)) = merged else { panic!("still a refusal") };
    assert_eq!(refusal, vike_model::RefusalOrderId::VenueRefused, "a refusal stays a refusal");
    assert_eq!(
        *why,
        crate::refusals::RefusalFxcmOrder::WithSubscriptionNote {
            why: Box::new(offer_not_found()),
            note: note.why.clone(),
        }
    );
    assert!(why.checked_error().is_some());
    assert_eq!(
        why.to_string(),
        "FXCM native error -3: offer not found; fxcm: the bridge cannot subscribe `EUR/JPY` for trading itself: the shim is older"
    );
    // An order never sent (a check before the send, a capability) carries the same words under its NOT SENT twin.
    for not_sent in
        [vike_model::RefusalOrderId::NotSent, vike_model::RefusalOrderId::VenueCapability]
    {
        let never: super::Placement = Err((not_sent, Box::new(offer_not_found()), None));
        let Err((refusal, never, _)) = super::with_subscription_note(Some(&note), never) else {
            panic!("still a refusal")
        };
        assert_eq!(refusal, not_sent);
        assert_eq!(
            *never,
            crate::refusals::RefusalFxcmOrder::WithSubscriptionNoteNotSent {
                why: Box::new(offer_not_found()),
                note: note.why.clone(),
            }
        );
        assert_eq!(never.to_string(), why.to_string(), "the same words");
    }
}

/// Everything else is left exactly as it is: no note, an accepted order, a placement whose OUTCOME is unknown (it was
/// not refused: nothing to explain), and a DEFINITE subscription failure (it ended the order in its own words).
#[test]
fn only_a_refusal_with_an_unknown_subscription_outcome_takes_the_note() {
    let note = unknown_note();
    let placed = || {
        Ok(super::PlacedOrder {
            order_id: "416153400".into(),
            offer_id: "9".into(),
            account_id: "1".into(),
            rate: 0.0,
        })
    };
    assert!(
        matches!(super::with_subscription_note(Some(&note), placed()), Ok(p) if p.order_id.as_str() == "416153400")
    );
    let unknown = vike_model::RefusalOrderId::OutcomeUnknown;
    let no_answer =
        || crate::refusals::RefusalFxcmOrder::Native { code: -11, message: "no answer".into() };
    let lost: super::Placement = Err((unknown, Box::new(no_answer()), None));
    assert!(
        matches!(super::with_subscription_note(Some(&note), lost), Err((refusal, r, _)) if refusal == unknown && *r == no_answer())
    );
    assert!(matches!(
        super::with_subscription_note(None, refused_by_the_venue()),
        Err((_, r, _)) if *r == offer_not_found()
    ));
    let definite = crate::instrument::subscription::Failure {
        why: crate::refusals::RefusalFxcmSubscribe::Refused {
            instrument: "EUR/JPY".to_string(),
            said: "refused".to_string(),
        },
        transient: false,
    };
    assert!(matches!(
        super::with_subscription_note(Some(&definite), refused_by_the_venue()),
        Err((_, r, _)) if *r == offer_not_found()
    ));
}

/// **A close never subscribes**, an opening order does once per instrument per session, and a session that cannot
/// subscribe at all answers without asking. The closure stands for the shim: it counts how often it was asked.
#[test]
fn only_an_opening_order_asks_the_venue_to_subscribe_and_only_once() {
    let asked = std::cell::Cell::new(0);
    let ask = || {
        asked.set(asked.get() + 1);
        Ok(())
    };
    let mut memory = crate::instrument::subscription::Attempts::default();

    // A close (a flatten after a restart is the first order of its session): no round trip, no refusal.
    let (note, was_asked) = super::ensure_for_order(true, None, "EUR/JPY", &mut memory, ask);
    assert_eq!((note, was_asked, asked.get()), (None, false, 0));

    // The first opening order asks; the second finds it done.
    let (note, was_asked) = super::ensure_for_order(false, None, "EUR/JPY", &mut memory, ask);
    assert_eq!((note, was_asked, asked.get()), (None, true, 1));
    let (note, was_asked) = super::ensure_for_order(false, None, "EUR/JPY", &mut memory, ask);
    assert_eq!((note, was_asked, asked.get()), (None, false, 1), "once per instrument per session");

    // A session that cannot subscribe: a TRANSIENT note naming the gap, nothing asked, the order still goes.
    let (note, was_asked) =
        super::ensure_for_order(false, Some("the shim is older"), "EUR/CAD", &mut memory, ask);
    let note = note.expect("the gap is said");
    assert!(note.transient, "{note:?}");
    assert_eq!(
        note.why,
        crate::refusals::RefusalFxcmSubscribe::CannotItself {
            instrument: "EUR/CAD".to_string(),
            gap: "the shim is older".to_string(),
        }
    );
    assert_eq!((was_asked, asked.get()), (false, 1));
}

/// A refusal is remembered (no retry storm: the second order does not ask again and does not claim to have asked) and
/// a DEFINITE one is the order's refusal.
#[test]
fn a_refused_subscription_is_not_asked_again_by_the_next_order() {
    let refusal = crate::instrument::subscription::Failure {
        why: crate::refusals::RefusalFxcmSubscribe::Refused {
            instrument: "EUR/AUD".to_string(),
            said: "FXCM said no".to_string(),
        },
        transient: false,
    };
    let asked = std::cell::Cell::new(0);
    let mut memory = crate::instrument::subscription::Attempts::default();
    for round in 1..=3 {
        let (note, was_asked) =
            super::ensure_for_order(false, None, "EUR/AUD", &mut memory, || {
                asked.set(asked.get() + 1);
                Err(refusal.clone())
            });
        assert_eq!(note.as_ref(), Some(&refusal), "round {round}");
        assert_eq!(was_asked, round == 1, "only the first order asks (and so only it logs)");
    }
    assert_eq!(asked.get(), 1);
}
