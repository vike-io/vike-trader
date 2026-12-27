//! **Every order refusal of this client renders back to its words** (decision 0319): each [`RefusalDukascopyOrder`]
//! variant, built at the edges its holes take, has a `checked_error()` (the renderer writes its `Display` byte for
//! byte), and its `Display` is the sentence its `format!` or its literal wrote before it was typed, spelled out here.

use vike_model::OrderType;

use super::*;

/// Words a hole may carry: empty, braces (never a hole), quotes, non-ASCII, a newline.
const WORDS: [&str; 5] = ["", "{words} is {not} a hole", "a \"quoted\" name", "ЗАКАЗ ❌", "a\nb"];

fn renders(refusal: &RefusalDukascopyOrder, old: &str) {
    assert!(
        refusal.checked_error().is_some(),
        "{refusal:?} does not render back to {:?}",
        refusal.to_string()
    );
    assert_eq!(refusal.to_string(), old, "{refusal:?}");
}

#[test]
fn every_fixed_sentence_renders_back_to_its_words() {
    use RefusalDukascopyOrder as R;
    let fixed = [
        (
            R::TakeProfitOldJar,
            "dukascopy: a reduce-only LIMIT order is not wired on the installed JForex sidecar jar: it predates the \
             native take-profit, so a resting limit would OPEN an opposite position when hit instead of closing the \
             open one; install the jar of the release that adds it (`just fetch-tools`) and restart, or close with \
             a reduce-only market order or protect with a reduce-only stop; this order was NOT sent"
                .to_string(),
        ),
        (
            R::WriteFailedSubmit,
            "bridge unavailable: the write to the JForex sidecar failed (it has exited and the node is restarting \
             it); this order was NOT sent"
                .to_string(),
        ),
        (
            R::WriteFailedCancel,
            "dukascopy: bridge unavailable: the write to the JForex sidecar failed (it has exited and the node is \
             restarting it); the cancel was NOT sent"
                .to_string(),
        ),
        (
            R::WriteFailedModify,
            "dukascopy: bridge unavailable: the write to the JForex sidecar failed (it has exited and the node is \
             restarting it); the modify was NOT sent"
                .to_string(),
        ),
        (R::ModifyEmpty, "dukascopy: a modify names neither a new quantity nor a new price".to_string()),
        (
            R::ModifyOldJar,
            "dukascopy: the installed JForex sidecar jar predates the modify command; install the jar from this \
             release (`just fetch-tools`) and restart"
                .to_string(),
        ),
        (
            R::BridgeDied,
            "bridge died: the JForex sidecar exited while this order was in flight, so the venue's state of it is \
             unknown (look at the JForex platform)"
                .to_string(),
        ),
        // The deaths' cancels: each the `&str` const `crate::execution` ended the order with before it was typed.
        (
            R::StopBridgeDied,
            "bridge died: the JForex sidecar exited while this stop-loss was resting, so the \
             node no longer tracks it and will not hear it fire. The venue may STILL hold the stop-loss (nothing took it \
             off): check the JForex platform, and count the position as unprotected by the node until a stop at the same \
             price is sent again to take it over"
                .to_string(),
        ),
        (
            R::TakeProfitBridgeDied,
            "bridge died: the JForex sidecar exited while this take-profit was resting, so the \
             node no longer tracks it and will not hear it fire. The venue may STILL hold the take-profit (nothing took it \
             off): check the JForex platform, and count the position as unprotected by the node until a take-profit at the \
             same price is sent again to take it over"
                .to_string(),
        ),
        (
            R::CloseBridgeDied,
            "bridge died: the JForex sidecar exited while this reduce-only close was under way, so \
             the venue may have executed it, wholly or in part, and the node was never told (a close that went through leaves \
             the node's position open while the venue's is smaller or gone). Look at the position in the JForex platform. \
             This order is ended here so that it does not stay open for ever and keep the node counting a close in flight; a \
             new close is served, or refused by the venue in words when nothing is left to close"
                .to_string(),
        ),
        (
            R::EntryBridgeDied,
            "bridge died: the JForex sidecar exited after the venue had accepted this market order \
             and before its fill reached the node, so the venue may have FILLED it, wholly or in part, and the node was never \
             told. Nothing was booked for it here, and no read of the venue could settle it: a fill that went through is a \
             position at the venue that the node does not hold. Look at the positions in the JForex platform. This order is \
             ended here so that it does not stay open for ever"
                .to_string(),
        ),
        (
            R::CancelInFlightUnread,
            "canceled in the node's books only: the JForex sidecar exited while this cancel \
             was in flight, and the installed jar cannot list the venue's open orders (its `ready` does not announce `recon`), \
             so nothing was set again. The venue may STILL hold the price: check the JForex platform and take it off there"
                .to_string(),
        ),
        // `settle_unsettled`'s cancel: the `&str` const `CANCEL_UNSETTLED_TOOK` it ended the order with before.
        (
            R::CancelUnsettledTook,
            "canceled: JForex answered the cancel neither way within the sidecar's bound, and \
             the venue read that followed shows it took (the order is gone, or its price is on none of the open orders it \
             protected)"
                .to_string(),
        ),
        // The jar's one fixed cancel sentence of its own (`StrategyBridge.java`'s `handleSubmit`), carried by its code.
        (R::NetCloseNoLeg, "net-close failed: no close leg accepted".to_string()),
        // The trigger-modify refusals: `<venue>: <the const>`, as the gatewayhub's dispatch wrote them before.
        (
            R::TriggerModifyNoEntry,
            format!(
                "{}: {}",
                vike_model::Venue::Dukascopy,
                "only a stop-limit or an if-touched (take_profit) order has a trigger this \
                 adapter moves in place; nothing was sent and the order keeps its terms"
            ),
        ),
        (
            R::TriggerModifyOldJar,
            format!(
                "{}: {}",
                vike_model::Venue::Dukascopy,
                "the installed JForex sidecar jar predates the native stop-limit and \
                 if-touched orders (`trigger-entry`), so it cannot move a trigger; nothing was sent and the order keeps its terms"
            ),
        ),
        (
            R::TriggerModifyMitHasNoLimit,
            format!(
                "{}: {}",
                vike_model::Venue::Dukascopy,
                "a market-if-touched order has no limit price to set (the venue \
                 holds it as one, by its comment): move its trigger alone, or cancel it and place a limit-if-touched order; \
                 nothing was sent"
            ),
        ),
        (
            R::TriggerModifyLimitUnknown,
            format!(
                "{}: {}",
                vike_model::Venue::Dukascopy,
                "the order's limit price is not known here, and the venue states \
                 none back (only a slippage from the trigger, unreadable), so the trigger cannot be moved with the limit kept; \
                 name the limit in the modify; nothing was sent"
            ),
        ),
    ];
    for (refusal, old) in fixed {
        renders(&refusal, &old);
    }
    // The stranded refusals: one sentence per verb, as `stranded_words(verb)` wrote it.
    for (refusal, verb) in [(R::StrandedCancel, "cancel"), (R::StrandedModify, "modify")] {
        renders(
            &refusal,
            &format!(
                "dukascopy: the JForex sidecar was restarted after this order was placed and the new one does not \
                 track it, so the {verb} was NOT sent; the order may still rest at the venue: {verb} it in the \
                 JForex platform"
            ),
        );
    }
}

#[test]
fn every_worded_variant_renders_back_to_its_words() {
    for words in WORDS {
        let w = || words.to_string();
        renders(
            &RefusalDukascopyOrder::DownSubmit { words: w() },
            &format!("bridge unavailable: {words}; this order was NOT sent"),
        );
        renders(
            &RefusalDukascopyOrder::DownCancel { words: w() },
            &format!("dukascopy: bridge unavailable: {words}; the cancel was NOT sent"),
        );
        renders(
            &RefusalDukascopyOrder::DownModify { words: w() },
            &format!("dukascopy: bridge unavailable: {words}; the modify was NOT sent"),
        );
        renders(
            &RefusalDukascopyOrder::NameRefused { why: w() },
            &format!("{words}; this order was NOT sent"),
        );
        renders(
            &RefusalDukascopyOrder::EndedAfterAccepting { words: w() },
            &format!("dukascopy: the venue ended this order after accepting it: {words}"),
        );
        // the jar's own cancels carried by a code: the line's whole sentence
        renders(&RefusalDukascopyOrder::NetRemainderSubmitFailed { words: w() }, words);
        renders(&RefusalDukascopyOrder::ProtectionNotSet { words: w() }, words);
        renders(&RefusalDukascopyOrder::ProtectionUnanswered { words: w() }, words);
        // the jar's own refusals carried by a code: the line's whole sentence
        renders(&RefusalDukascopyOrder::UnknownInstrument { words: w() }, words);
        renders(&RefusalDukascopyOrder::NotWired { words: w() }, words);
        renders(&RefusalDukascopyOrder::OutsideTerms { words: w() }, words);
        renders(&RefusalDukascopyOrder::PriceNotPositive { words: w() }, words);
        renders(&RefusalDukascopyOrder::TriggerEntryRefused { words: w() }, words);
        renders(&RefusalDukascopyOrder::NettingRefused { words: w() }, words);
        renders(&RefusalDukascopyOrder::ProtectionPlanRefused { words: w() }, words);
        renders(&RefusalDukascopyOrder::UnknownOrder { words: w() }, words);
        renders(&RefusalDukascopyOrder::NotResting { words: w() }, words);
        renders(&RefusalDukascopyOrder::ModifyNotApplicable { words: w() }, words);
    }
    // A read that found an order filled short: the units as `book_read_fill`'s `format!` wrote them.
    for (filled, qty) in [(1000.0, 2000.0), (0.0, 1.0), (1234.5, 10_000.0), (1e-7, 3e15)] {
        let rest = qty - filled;
        renders(
            &RefusalDukascopyOrder::ReadFilledShort { filled, qty, rest },
            &format!(
                "the JForex sidecar exited before it reported this order's fill; the next sidecar read the venue, which \
                 filled {filled} of its {} units under its label: the other {} were NOT executed under it (a market \
                 order may have closed orders facing it, a close the read cannot see): look at the position in the \
                 JForex platform",
                qty, rest
            ),
        );
    }
    let kinds = OrderType::KNOWN
        .iter()
        .cloned()
        .chain(WORDS.map(|w| OrderType::Unrecognized(w.to_string())));
    for kind in kinds {
        let k = kind.as_str().to_string();
        renders(
            &RefusalDukascopyOrder::TriggerEntryOldJar { kind: kind.clone() },
            &format!(
                "dukascopy: a {k} order is not wired on the installed JForex sidecar jar: it predates the native \
                 stop-limit and if-touched orders (its `ready` does not announce `trigger-entry`); install a jar \
                 that does and restart the gatewayhub; this order was NOT sent"
            ),
        );
        renders(
            &RefusalDukascopyOrder::TriggerEntryReduceOnly { kind },
            &format!(
                "dukascopy: a reduce-only {k} order is refused: the venue holds it as an ENTRY order (JForex has no \
                 reduce-only form), which would OPEN a position when hit; protect the position with a reduce-only \
                 stop (the venue's stop-loss) or a reduce-only limit (its take-profit); this order was NOT sent"
            ),
        );
    }
}

/// **Each refusal this client wrote beside a catalog id declares the outcome that id said** (an event that carries an
/// `error` no longer carries the id, so the error alone says whether the order may be live at the venue). A cancel the
/// node ends by its own guard (`node_cancel`) or a rejection it ends after an acceptance (`settle`) carried no id: only
/// the ones typed since are rows, under `order.venue_refused` (the order is over). The jar's relayed refusals were the
/// shared `Said` under `order.venue_refused`, the one id the jar wrote; those of its own it names by a code now
/// (`crate::execution`'s `jar_refused`), each under that same id: they keep the outcome `Said` gave them.
#[test]
fn each_order_refusal_declares_the_outcome_its_id_said() {
    use RefusalDukascopyOrderId as Id;
    use vike_bridge_core::refusals::RefusalBridgeCoreOrderId as Shared;
    use vike_model::RefusalOrderId as Was;
    let said = Shared::Said;
    let rows: Vec<_> = [
        (Id::TakeProfitOldJar, Was::VenueCapability), // `submit_order`, through `rejected`
        (Id::TriggerEntryOldJar, Was::VenueCapability), // `submit_order`, through `rejected`
        (Id::TriggerEntryReduceOnly, Was::VenueCapability), // `submit_order`, through `rejected`
        (Id::DownSubmit, Was::NotSent),               // `submit_order`, through `rejected`
        (Id::NameRefused, Was::NotSent),              // `submit_order`, through `rejected`
        (Id::WriteFailedSubmit, Was::NotSent),        // `submit_order`, through `rejected`
        (Id::BridgeDied, Was::OutcomeUnknown),        // the reader's EOF drain, through `rejected`
        (Id::DownCancel, Was::NotSent),               // `cancel_order`
        (Id::StrandedCancel, Was::NotSent),           // `cancel_order`
        (Id::WriteFailedCancel, Was::NotSent),        // `cancel_order`
        (Id::TriggerModifyNoEntry, Was::VenueCapability), // `modify_trigger_order`
        (Id::TriggerModifyOldJar, Was::VenueCapability), // `modify_trigger_order`
        (Id::TriggerModifyMitHasNoLimit, Was::VenueCapability), // `modify_trigger_order`
        (Id::TriggerModifyLimitUnknown, Was::VenueCapability), // `modify_trigger_order`
        (Id::ModifyEmpty, Was::NotSent),              // `send_modify`
        (Id::DownModify, Was::NotSent),               // `send_modify`
        (Id::StrandedModify, Was::NotSent),           // `send_modify`
        (Id::ModifyOldJar, Was::VenueCapability),     // `send_modify`
        (Id::WriteFailedModify, Was::NotSent),        // `send_modify`
        (Id::CancelUnsettledTook, Was::VenueRefused), // `settle_unsettled`'s `OrderCanceled`, through `node_cancel`
        // the jar's own refusals by their code, through `jar_refused` (each was `jar_said`'s `Said`)
        (Id::ProtectionNotSet, Was::VenueRefused),
        (Id::UnknownInstrument, Was::VenueRefused),
        (Id::NotWired, Was::VenueRefused),
        (Id::OutsideTerms, Was::VenueRefused),
        (Id::PriceNotPositive, Was::VenueRefused),
        (Id::TriggerEntryRefused, Was::VenueRefused),
        (Id::NettingRefused, Was::VenueRefused),
        (Id::ProtectionPlanRefused, Was::VenueRefused),
        (Id::UnknownOrder, Was::VenueRefused),
        (Id::NotResting, Was::VenueRefused),
        (Id::ModifyNotApplicable, Was::VenueRefused),
    ]
    .into_iter()
    .map(|(id, was)| (id.word(), id.failure_outcome(), was))
    // the reader's relay of the jar's `OrderRejected`, `OrderCancelRejected` and `OrderModifyRejected` with no code,
    // through `jar_said`
    .chain([(said.word(), said.failure_outcome(), Was::VenueRefused)])
    .collect();
    vike_bridge_core::error_table::assert_outcomes_kept(&rows);
}

/// **Every link note renders back to the words its site wrote** (decision 0319; the observe spec's §3 row L): at the
/// edges its holes take (`WORDS`; seconds 0 and `u64::MAX`), its checked code is its code, and its `Display` and a
/// screen's words (`vike_execution::testing::said`, through the generated table) are the old `format!`'s or literal's,
/// kept here; every id is built.
#[test]
fn every_link_note_renders_back_to_its_words() {
    use NoteDukascopyLink as N;
    let mut built = std::collections::BTreeSet::new();
    let mut renders = |note: N, old: &str| {
        assert_eq!(note.checked_error(), Some(note.error_code()), "{note:?}");
        assert_eq!(note.to_string(), old, "{note:?}: its words are the old ones");
        let screen = vike_execution::testing::said(Some(&note.error_code()), "<not in the table>");
        assert_eq!(screen, old, "{note:?}: a screen's words");
        built.insert(note.id().word());
    };
    for words in WORDS {
        renders(N::SidecarSaid { words: words.to_string() }, words);
        for reason in WORDS {
            let old = format!("{words}; the last restart failed: {reason}");
            let note = N::RestartFailed { died_of: words.to_string(), reason: reason.to_string() };
            renders(note, &old);
        }
    }
    renders(N::OutputEnded, "its output ended and the process exited");
    for secs in [0, 120, u64::MAX] {
        let old = format!("it sent no ready in {secs} s, and every sidecar tried was killed");
        renders(N::NoReady { secs }, &old);
    }
    renders(N::ItsOutputEnded, "its output ended");
    let panicked =
        "the JForex sidecar's supervisor thread panicked (a bug; the log has its message)";
    renders(N::SupervisorPanicked, panicked);
    let effect = "the sidecar that runs now still serves orders, but one that dies or wedges is NOT \
                  started again until the adapter restarts (set the account's `account.active` off \
                  and on)";
    renders(N::SupervisorPanickedEffect, effect);
    let every: std::collections::BTreeSet<_> =
        NoteDukascopyLinkId::ALL.iter().map(|id| id.word()).collect();
    assert_eq!(built, every, "every id is built");
}
