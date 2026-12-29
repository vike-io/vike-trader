use super::*;
use ModifyOrderStatus::{Filled, Gone, Partly, Pending, Refused, Resting, Unknown};
use vike_model::OrderType;

fn nf() -> ModifyReplace {
    ModifyReplace::begin(ModifyPlacement::NewFirst, 0)
}

fn cf() -> ModifyReplace {
    ModifyReplace::begin(ModifyPlacement::CancelFirst, 0)
}

fn req(order_type: OrderType, reduce_only: bool) -> OrderRequest {
    OrderRequest { order_type, reduce_only, ..Default::default() }
}

#[test]
fn only_a_reduce_only_trigger_order_goes_new_first() {
    assert_eq!(ModifyPlacement::of(&req(OrderType::Stop, true)), ModifyPlacement::NewFirst);
    assert_eq!(ModifyPlacement::of(&req(OrderType::StopLimit, true)), ModifyPlacement::NewFirst);
    assert_eq!(ModifyPlacement::of(&req(OrderType::TakeProfit, true)), ModifyPlacement::NewFirst);
    // an ENTRY stop, a limit (reduce-only or not): cancel first
    assert_eq!(ModifyPlacement::of(&req(OrderType::Stop, false)), ModifyPlacement::CancelFirst);
    assert_eq!(ModifyPlacement::of(&req(OrderType::Limit, false)), ModifyPlacement::CancelFirst);
    assert_eq!(ModifyPlacement::of(&req(OrderType::Limit, true)), ModifyPlacement::CancelFirst);
}

#[test]
fn the_status_reduction_covers_every_status() {
    use OrderStatus as S;
    for (status, want) in [
        (S::Initialized, Pending),
        (S::Submitted, Pending),
        (S::Accepted, Resting),
        (S::Triggered, Resting),
        (S::PendingCancel, Resting),
        (S::Emulated, Resting),
        (S::Released, Resting),
        (S::PartiallyFilled, Partly),
        (S::Filled, Filled),
        (S::Canceled, Gone),
        (S::Expired, Gone),
        (S::Liquidated, Gone),
        (S::Rejected, Refused),
        (S::Denied, Refused),
    ] {
        assert_eq!(ModifyOrderStatus::of(Some(status)), want, "{status:?}");
    }
    assert_eq!(ModifyOrderStatus::of(None), Unknown);
}

// ---- new-first (a reduce-only stop) -------------------------------------------------------------

/// REPLACE-OK: the new stop is answered, the old is cancelled, the old is gone: replaced, and at no
/// pass is the old order cancelled before the new one is in force.
#[test]
fn new_first_places_then_cancels_then_ends_replaced() {
    let mut r = nf();
    // the new stop is out, the venue has not answered
    assert_eq!(r.step(Resting, Pending, 1), ModifyStep::WAIT);
    // answered: now (and only now) the old one is cancelled
    assert_eq!(r.step(Resting, Resting, 2), ModifyStep::send(ModifyAct::CancelOld));
    // the cancel is out, not yet confirmed
    assert_eq!(r.step(Resting, Resting, 3), ModifyStep::WAIT);
    // confirmed
    assert_eq!(r.step(Gone, Resting, 4), ModifyStep::end(ModifyAct::Nothing, ModifyEnd::Replaced));
}

/// REPLACE-NEW-REJECTED: the venue refuses the new stop; the old one is never touched.
#[test]
fn a_refused_new_stop_leaves_the_old_one_standing() {
    let mut r = nf();
    let step = r.step(Resting, Refused, 1);
    assert_eq!(
        step,
        ModifyStep::end(ModifyAct::Nothing, ModifyEnd::NewRefused { old_stands: true })
    );
    assert!(step.end.unwrap().old_stands());
    let words = step.end.unwrap().words("c1", "c1b", Some("price would trigger immediately"), None);
    assert!(words.contains("REFUSED") && words.contains("c1 STANDS"), "{words}");
    assert!(words.contains("price would trigger immediately"), "{words}");
}

/// A replacement OUR risk gate refused names the gate as the judge, with the denial's id, both ways; the venue is
/// named only when it refused.
#[test]
fn a_refused_replacement_names_its_judge() {
    let gate = Some(vike_model::RefusalOrderDenial::OverMaxNotional);
    for old_stands in [true, false] {
        let end = ModifyEnd::NewRefused { old_stands };
        let words = end.words("c1", "c1b", Some("over-max-notional"), gate);
        assert!(words.contains("our risk gate REFUSED the replacement c1b"), "{words}");
        assert!(
            words.contains("[order.risk.over_max_notional]") && !words.contains("venue"),
            "{words}"
        );
        let words = end.words("c1", "c1b", Some("post-only would cross"), None);
        assert!(words.contains("the venue REFUSED the replacement c1b"), "{words}");
    }
}

/// REPLACE-CANCEL-LATE: the cancel of the old stop is not confirmed in time: BOTH rest, and the words
/// say which one to cancel by hand. Nothing is cancelled again by the machine.
#[test]
fn an_unconfirmed_cancel_of_the_old_stop_leaves_both_resting_and_says_so() {
    let mut r = nf();
    assert_eq!(r.step(Resting, Resting, 1), ModifyStep::send(ModifyAct::CancelOld));
    assert_eq!(r.step(Resting, Resting, 1 + CANCEL_WAIT_MS), ModifyStep::WAIT);
    let step = r.step(Resting, Resting, 2 + CANCEL_WAIT_MS);
    assert_eq!(step, ModifyStep::end(ModifyAct::Nothing, ModifyEnd::OldNotCancelled));
    let words = step.end.unwrap().words("c1", "c1b", None, None);
    assert!(words.contains("BOTH rest") && words.contains("cancel c1 by hand"), "{words}");
}

/// VENUE-DOWN MID-REPLACE: the new stop is never answered. After the wait it is cancelled and the old
/// one stands.
#[test]
fn a_silent_venue_leaves_the_old_stop_standing_and_cancels_the_new_one() {
    let mut r = nf();
    assert_eq!(r.step(Resting, Pending, PLACE_WAIT_MS), ModifyStep::WAIT);
    let step = r.step(Resting, Pending, PLACE_WAIT_MS + 1);
    assert_eq!(
        step,
        ModifyStep::end(ModifyAct::CancelNew, ModifyEnd::NewSilent { old_stands: true })
    );
    // a registry that lost the new order has nothing to cancel
    let mut r = nf();
    let step = r.step(Resting, Unknown, PLACE_WAIT_MS + 1);
    assert_eq!(
        step,
        ModifyStep::end(ModifyAct::Nothing, ModifyEnd::NewSilent { old_stands: true })
    );
}

/// A FILL of the old stop during the overlap: the first to fill wins, the other is cancelled.
#[test]
fn a_fill_of_the_old_stop_during_the_overlap_cancels_the_new_one() {
    let mut r = nf();
    assert_eq!(
        r.step(Filled, Resting, 1),
        ModifyStep::end(ModifyAct::CancelNew, ModifyEnd::OldFilled),
        "the old stop filled while the new one is in force: cancel the new one"
    );
    let mut r = nf();
    assert_eq!(
        r.step(Filled, Pending, 1),
        ModifyStep::end(ModifyAct::CancelNew, ModifyEnd::OldFilled)
    );
    // ...also after the old one's cancel went out
    let mut r = nf();
    assert_eq!(r.step(Resting, Resting, 1), ModifyStep::send(ModifyAct::CancelOld));
    assert_eq!(
        r.step(Filled, Resting, 2),
        ModifyStep::end(ModifyAct::CancelNew, ModifyEnd::OldFilled)
    );
}

/// The NEW stop fires (or is cancelled by a bracket's sibling) while the old one still rests: the pair
/// is one logical order, so the old one follows.
#[test]
fn a_new_stop_that_ends_takes_the_old_one_with_it() {
    let mut r = nf();
    assert_eq!(r.step(Resting, Gone, 1), ModifyStep::end(ModifyAct::CancelOld, ModifyEnd::NewGone));
    let mut r = nf();
    assert_eq!(r.step(Resting, Resting, 1), ModifyStep::send(ModifyAct::CancelOld));
    assert_eq!(r.step(Resting, Gone, 2), ModifyStep::end(ModifyAct::CancelOld, ModifyEnd::NewGone));
    // a new stop that FILLED (it fired at once) is in force: the old one is cancelled, replaced
    let mut r = nf();
    assert_eq!(r.step(Resting, Filled, 1), ModifyStep::send(ModifyAct::CancelOld));
    assert_eq!(r.step(Gone, Filled, 2), ModifyStep::end(ModifyAct::Nothing, ModifyEnd::Replaced));
}

/// The old stop is cancelled and the new one is gone too: loud, nothing rests.
#[test]
fn both_gone_is_reported_as_nothing_resting() {
    let mut r = nf();
    assert_eq!(r.step(Resting, Resting, 1), ModifyStep::send(ModifyAct::CancelOld));
    // the new one disappears and the old one's cancel lands in the same pass
    let step = r.step(Gone, Gone, 2);
    assert_eq!(step, ModifyStep::end(ModifyAct::Nothing, ModifyEnd::BothGone));
    assert!(!step.end.unwrap().old_stands() && !step.end.unwrap().succeeded());
    assert!(step.end.unwrap().words("c1", "c1b", None, None).contains("NOTHING"));
}

/// The old stop was cancelled by someone else while the new one was still being placed.
#[test]
fn an_old_stop_cancelled_by_someone_else_ends_the_modify() {
    let mut r = nf();
    assert_eq!(r.step(Gone, Pending, 1), ModifyStep::end(ModifyAct::CancelNew, ModifyEnd::OldGone));
}

// ---- cancel-first (a limit order, an entry stop) -------------------------------------------------

/// REPLACE-OK: cancel, wait for it to be gone, place the new one, wait for its answer.
#[test]
fn cancel_first_cancels_then_places_then_ends_replaced() {
    let mut r = cf();
    assert_eq!(r.step(Resting, Unknown, 1), ModifyStep::WAIT, "the cancel is out");
    assert_eq!(r.step(Gone, Unknown, 2), ModifyStep::send(ModifyAct::SubmitNew));
    assert_eq!(r.step(Gone, Pending, 3), ModifyStep::WAIT);
    assert_eq!(r.step(Gone, Resting, 4), ModifyStep::end(ModifyAct::Nothing, ModifyEnd::Replaced));
}

/// A fill that beat the cancel: nothing is placed.
#[test]
fn a_limit_that_filled_before_its_cancel_is_not_placed_again() {
    let mut r = cf();
    let step = r.step(Filled, Unknown, 1);
    assert_eq!(step, ModifyStep::end(ModifyAct::Nothing, ModifyEnd::OldFilled));
    assert!(step.end.unwrap().words("c1", "", None, None).contains("FILLED"));
}

/// REPLACE-NEW-REJECTED, cancel-first: the old order IS gone, and the words say so.
#[test]
fn a_refused_new_limit_after_the_cancel_says_the_order_is_gone() {
    let mut r = cf();
    assert_eq!(r.step(Gone, Unknown, 1), ModifyStep::send(ModifyAct::SubmitNew));
    let step = r.step(Gone, Refused, 2);
    assert_eq!(
        step,
        ModifyStep::end(ModifyAct::Nothing, ModifyEnd::NewRefused { old_stands: false })
    );
    assert!(!step.end.unwrap().old_stands());
    let words = step.end.unwrap().words("c1", "c1b", Some("post-only would cross"), None);
    assert!(words.contains("GONE") && words.contains("post-only would cross"), "{words}");
}

/// REPLACE-CANCEL-LATE, cancel-first: the cancel is slow. The machine says so once, keeps waiting, and
/// still places the new order when the cancel finally lands (the order is not left half-moved).
#[test]
fn a_late_cancel_still_places_the_new_order_when_it_lands() {
    let mut r = cf();
    assert!(!r.take_cancel_advisory(CANCEL_WAIT_MS));
    assert_eq!(r.step(Resting, Unknown, CANCEL_WAIT_MS + 1), ModifyStep::WAIT);
    assert!(r.take_cancel_advisory(CANCEL_WAIT_MS + 1), "the advisory is due once");
    assert!(!r.take_cancel_advisory(CANCEL_WAIT_MS + 2), "and only once");
    assert_eq!(r.step(Gone, Unknown, CANCEL_WAIT_MS + 3), ModifyStep::send(ModifyAct::SubmitNew));
}

/// A cancel that never lands is dropped after the give-up bound, and the words say what a late cancel
/// would mean.
#[test]
fn a_cancel_that_never_lands_is_given_up_with_words() {
    let mut r = cf();
    assert_eq!(r.step(Resting, Unknown, CANCEL_GIVE_UP_MS), ModifyStep::WAIT);
    let step = r.step(Resting, Unknown, CANCEL_GIVE_UP_MS + 1);
    assert_eq!(step, ModifyStep::end(ModifyAct::Nothing, ModifyEnd::CancelUnconfirmed));
    assert!(step.end.unwrap().old_stands());
    assert!(step.end.unwrap().words("c1", "", None, None).contains("GONE"));
}

/// VENUE-DOWN MID-REPLACE, cancel-first: the cancel landed, the new order is never answered.
#[test]
fn a_silent_venue_after_the_cancel_is_reported_not_retried() {
    let mut r = cf();
    assert_eq!(r.step(Gone, Unknown, 1), ModifyStep::send(ModifyAct::SubmitNew));
    assert_eq!(r.step(Gone, Pending, 1 + PLACE_WAIT_MS), ModifyStep::WAIT);
    let step = r.step(Gone, Pending, 2 + PLACE_WAIT_MS);
    assert_eq!(
        step,
        ModifyStep::end(ModifyAct::Nothing, ModifyEnd::NewSilent { old_stands: false })
    );
    assert!(step.end.unwrap().words("c1", "c1b", None, None).contains("check the open orders"));
}

/// Every ending has words, and the three that claim the old order stands are exactly the ones whose
/// `old_stands` is true.
#[test]
fn every_ending_has_words_and_old_stands_matches_them() {
    for end in [
        ModifyEnd::Replaced,
        ModifyEnd::NewRefused { old_stands: true },
        ModifyEnd::NewRefused { old_stands: false },
        ModifyEnd::NewSilent { old_stands: true },
        ModifyEnd::NewSilent { old_stands: false },
        ModifyEnd::OldNotCancelled,
        ModifyEnd::CancelUnconfirmed,
        ModifyEnd::ResumeUnconfirmed,
        ModifyEnd::WithdrawnUnproven,
        ModifyEnd::OldFilled,
        ModifyEnd::OldGone,
        ModifyEnd::NewGone,
        ModifyEnd::BothGone,
        ModifyEnd::NothingLeft { filled: 2.0 },
    ] {
        let words = end.words("OLD", "NEW", None, None);
        assert!(!words.is_empty() && words.contains("OLD"), "{end:?}: {words}");
        if end.old_stands() {
            assert!(
                words.contains("STANDS")
                    || words.contains("BOTH rest")
                    || words.contains("left as it is"),
                "{end:?} says the old order stands, its words must: {words}"
            );
        }
    }
    // a resumed modify nothing told never says its old order stands: it says its end is unconfirmed
    let resumed = ModifyEnd::ResumeUnconfirmed;
    let words = resumed.words("OLD", "", None, None);
    assert!(!resumed.old_stands() && words.contains("unconfirmed"), "{words}");
    assert!(!words.contains("STANDS") && !words.contains("left as it is"), "{words}");
    // a withdrawn one whose old order's end is unproven says so, and never that someone else cancelled it
    let withdrawn = ModifyEnd::WithdrawnUnproven;
    let words = withdrawn.words("OLD", "", None, None);
    assert!(!withdrawn.old_stands() && words.contains("withdrawn"), "{words}");
    assert!(!words.contains("someone else") && words.contains("reconcile pass"), "{words}");
    // `flags.reconcile_off` runs no pass: the operator's own look is named too
    assert!(words.contains("check the open orders"), "{words}");
    // a partial fill of the old order is still an order that rests
    let mut r = cf();
    assert_eq!(r.step(Partly, Unknown, 1), ModifyStep::WAIT);
}

/// **A replacement refused with a TYPED error ends in a catalog value a screen says in the words this ending always
/// had**, byte for byte: the venue's or our gate's, with the record's id or without, the old order standing or gone.
/// The refusal it carries is the table's words of its error (`ModifyEnd::refusal`).
#[test]
fn a_typed_refusal_of_the_replacement_renders_the_old_modify_end_words() {
    let inner = crate::execution_engine::RefusalExecutionOrder::JournalCannotWrite.error_code();
    let said = vike_errors_table::words_of(vike_errors::HubKey::LOCAL, &inner);
    for old_stands in [true, false] {
        for gate in [None, Some(vike_model::RefusalOrderDenial::OverMaxNotional)] {
            for id in [Some("order.venue_refused"), None] {
                let end = ModifyEnd::NewRefused { old_stands };
                let rendered = vike_utility::errors::render_refusal_or_text(id, &said);
                let old = end.words("c1", "c1b", Some(&rendered), gate);
                let refusal = end.refusal(("c1", "c1b"), inner, id, gate).expect("refused");
                assert_eq!(
                    Some(vike_errors_table::words_of(
                        vike_errors::HubKey::LOCAL,
                        &refusal.error_code()
                    ))
                    .as_deref(),
                    Some(old.as_str()),
                    "{old_stands} {gate:?} {id:?}"
                );
            }
        }
    }
    // every other ending has no typed refusal: its words stay its own
    let silent = ModifyEnd::NewSilent { old_stands: true };
    assert_eq!(silent.refusal(("c1", "c1b"), inner, None, None), None);
}

/// **Every failed ending carries an id a screen says in the words this ending always had** (`ModifyEnd::ending`),
/// byte for byte, for every judge and gate, a replacement placed or not, and ids at their edges (empty, non-ASCII, a
/// labelled account's): so the modify's event carries an `error` for each and a strategy hears a specific id. Only
/// a success has none.
#[test]
fn every_failed_ending_renders_back_to_its_words() {
    let ends = [
        ModifyEnd::NewRefused { old_stands: true },
        ModifyEnd::NewRefused { old_stands: false },
        ModifyEnd::NewSilent { old_stands: true },
        ModifyEnd::NewSilent { old_stands: false },
        ModifyEnd::OldNotCancelled,
        ModifyEnd::CancelUnconfirmed,
        ModifyEnd::ResumeUnconfirmed,
        ModifyEnd::WithdrawnUnproven,
        ModifyEnd::OldFilled,
        ModifyEnd::OldGone,
        ModifyEnd::NewGone,
        ModifyEnd::BothGone,
        ModifyEnd::NothingLeft { filled: 2.0 },
        ModifyEnd::NothingLeft { filled: 0.002 },
    ];
    let ids = [
        ("c1", "c1b"),
        ("c1", ""),
        ("", ""),
        ("ордер-1", "ордер-2"),
        ("bybit#ALT", "bybit#ALT-R1"),
    ];
    for end in ends {
        for (old, new) in ids {
            for gate in [None, Some(vike_model::RefusalOrderDenial::OverMaxNotional)] {
                let ending = end.ending((old, new), gate).expect("a failed ending has an id");
                let words = end.words(old, new, None, gate);
                assert_eq!(ending.to_string(), words, "{end:?} {old:?} {new:?} {gate:?}");
                assert!(ending.checked_error().is_some(), "{end:?}: {words}");
                assert_eq!(
                    Some(vike_errors_table::words_of(
                        vike_errors::HubKey::LOCAL,
                        &ending.error_code()
                    ))
                    .as_deref(),
                    Some(words.as_str()),
                    "{end:?} {old:?} {new:?} {gate:?}"
                );
            }
        }
    }
    assert_eq!(ModifyEnd::Replaced.ending(("c1", "c1b"), None), None);
}

/// **A cancel-first modify that places nothing at send says what happened**: the old order is gone (cancelled, expired
/// or liquidated; the words name none of them) with its fills counted, never that it FILLED, never "GONE, place it
/// again"; the old order does not stand and the modify did not succeed.
#[test]
fn a_replacement_placing_nothing_at_send_says_gone_never_filled() {
    let end = ModifyEnd::NothingLeft { filled: 2.0 };
    let words = end.words("c1", "", None, None);
    assert_eq!(words, "the order c1 is gone with 2 filled: nothing is left to place");
    assert!(!words.contains("FILLED") && !words.contains("place it again"), "{words}");
    assert!(!end.old_stands() && !end.succeeded(), "{end:?}");
}

/// A cancel-first modify has sent its cancel from its start; a new-first one only once its replacement is answered.
#[test]
fn the_old_orders_cancel_is_sent_first_or_once_the_replacement_is_answered() {
    assert!(cf().cancel_sent());
    let mut r = nf();
    assert!(!r.cancel_sent(), "the replacement is out, the old order untouched");
    assert_eq!(r.step(Resting, Pending, 1), ModifyStep::WAIT);
    assert!(!r.cancel_sent());
    assert_eq!(r.step(Resting, Resting, 2), ModifyStep::send(ModifyAct::CancelOld));
    assert!(r.cancel_sent());
}
