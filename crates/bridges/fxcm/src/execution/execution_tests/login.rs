//! A session that did not open: every command refused with the reason, the login tried again, a stale modify answered unsent, the learning announced.

use super::*;
use crate::transport::sys::FxcmError;

/// A start whose ForexConnect session never opened REFUSES what it is handed, naming the
/// failure — it does not drop it.
///
/// ⚠ **This is the assertion the whole change turns on, so read what it would look like
/// broken.** Restore `run`'s old `Err(_) => return` and this function is never called at all;
/// the commands go to a closed channel and the caller sees, at best,
/// `vike_bridge_core::exec_actor`'s generic dead-channel reject — which names no venue, no
/// cause, and nothing an operator can act on — and at worst nothing whatsoever, which is the 45
/// seconds of silence this work exists to remove. Delete the `reason` from the refusal and the
/// message assertions below go red while the event-shape ones stay green, which is deliberate:
/// the shape was never the defect.
#[test]
fn a_dead_session_refuses_every_command_with_the_reason() {
    const ERROR: &str = "FXCM login failed — the venue said: User or connection doesn't exist.";
    const REASON: &str = "fxcm session unavailable: FXCM login failed — the venue said: \
                              User or connection doesn't exist.";
    let (events, mut ingest) = vike_execution::event_channel(64);
    let (tx, rx) = std::sync::mpsc::channel::<ExecutionClientActorCommand>();
    tx.send(ExecutionClientActorCommand::Submit(
        Box::new(OrderRequest {
            order_client_id: vike_order_sessions::test_support::key("c-dead"),
            venue: vike_model::Venue::Fxcm,
            symbol: "EURUSD".into(),
            side: 1,
            qty: 1000.0,
            order_type: vike_model::OrderType::Limit,
            timestamp: 7,
            ..Default::default()
        }),
        std::time::Instant::now(),
        table(),
    ))
    .expect("the loop holds the receiver");
    tx.send(ExecutionClientActorCommand::Cancel {
        intent: OrderCancelIntent::Unspecified,
        key: cancel_key("c-dead"),
    })
    .expect("the loop holds the receiver");
    // An order an earlier process placed (the core restored it): the venue may still hold it.
    tx.send(ExecutionClientActorCommand::Cancel {
        intent: OrderCancelIntent::Unspecified,
        key: cancel_key("c-restored"),
    })
    .expect("the loop holds the receiver");
    tx.send(ExecutionClientActorCommand::Modify {
        order: Box::new(OrderRequest {
            order_client_id: vike_order_sessions::test_support::key("c-dead"),
            timestamp: 9,
            ..Default::default()
        }),
        new_qty: None,
        new_price: Some(1.09),
        new_trigger_price: None,
        queued_at: std::time::Instant::now(),
        sessions: table(),
    })
    .expect("the loop holds the receiver");
    tx.send(ExecutionClientActorCommand::Shutdown).expect("the loop holds the receiver");

    assert_eq!(refuse_every_command(&events, &rx, ERROR, far(), || {}), Spell::Stop);

    let seen = drain_ready(|| ingest.try_recv().ok());
    assert_eq!(
        seen.len(),
        5,
        "expected Submitted + Rejected for the submit, one answer per cancel and one for the modify (the one form \
         of an arming refusal, B-15; every modify refused in words, owner 2026-11-11): {seen:?}"
    );
    match &seen[0] {
        Event::OrderSubmitted(e) => {
            assert_eq!(e.order_client_id, vike_order_sessions::test_support::key("c-dead"));
            assert_eq!(e.timestamp, 7, "the request's own timestamp, never a fabricated one");
        }
        other => panic!("the emitter split owes OrderSubmitted first, got {other:?}"),
    }
    match &seen[1] {
        Event::OrderRejected(e) => {
            assert_eq!(e.order_client_id, vike_order_sessions::test_support::key("c-dead"));
            let why = crate::refusals::RefusalFxcmOrder::SessionUnavailable { error: ERROR.into() };
            assert_eq!(
                why.to_string(),
                REASON,
                "the reject must carry the LOGIN failure verbatim — a reason that does not \
                     name the cause is the defect this change exists to close"
            );
            assert_eq!(
                e.error,
                why.checked_error().map(vike_errors::NestedError::new),
                "the session's own refusal, typed"
            );
            // The live smoke's safety: a dead session is told by its error.
            assert!(
                e.error
                    .map(vike_errors::NestedError::written)
                    .as_ref()
                    .is_some_and(crate::is_session_unavailable),
                "a dead session's reject reads dead by its error: {e:?}"
            );
        }
        other => panic!("expected exactly one terminal OrderRejected, got {other:?}"),
    }
    match &seen[2] {
        Event::OrderCanceled(e) => {
            assert_eq!(e.order_client_id, vike_order_sessions::test_support::key("c-dead"))
        }
        other => {
            panic!("the cancel of an order this thread refused ends it cancelled, got {other:?}")
        }
    }
    match &seen[3] {
        Event::OrderCancelRejected(e) => {
            assert_eq!(e.order_client_id, vike_order_sessions::test_support::key("c-restored"));
            // This bridge's own sentence, never labelled as the venue's (`RefusalBridgeCoreOrder::Said`).
            let why =
                crate::refusals::RefusalFxcmOrder::SessionUnavailableCancel { error: ERROR.into() };
            assert_eq!(e.error, why.checked_error().map(vike_errors::NestedError::new));
            let words = why.to_string();
            assert!(
                words.starts_with(REASON) && words.contains("NOT sent"),
                "an earlier process's order may still rest: refused NON-terminally, in the login's words: {words}"
            );
        }
        other => panic!("expected a NON-terminal OrderCancelRejected, got {other:?}"),
    }
    match &seen[4] {
        Event::OrderModifyRejected(e) => {
            assert_eq!(e.order_client_id, vike_order_sessions::test_support::key("c-dead"));
            assert_eq!(e.error, unavailable(ERROR), "a modify must not vanish either");
            assert!(
                e.error
                    .map(vike_errors::NestedError::written)
                    .as_ref()
                    .is_some_and(crate::is_session_unavailable)
            );
        }
        other => panic!("expected a NON-terminal OrderModifyRejected, got {other:?}"),
    }
}

/// **Only a dead session's refusal reads dead** (`crate::is_session_unavailable`, by the error's id): the four session
/// refusals do, and a venue's reject does not, not even one whose words open with the marker.
#[test]
fn only_a_dead_sessions_refusal_reads_dead() {
    use crate::refusals::RefusalFxcmOrder;
    let dead = |why: RefusalFxcmOrder| crate::is_session_unavailable(&why.error_code());
    let error = || "FXCM login failed".to_string();
    assert!(dead(RefusalFxcmOrder::SessionUnavailable { error: error() }));
    assert!(dead(RefusalFxcmOrder::SessionUnavailableCancel { error: error() }));
    assert!(dead(RefusalFxcmOrder::SessionOpenedLate { error: error() }));
    assert!(dead(RefusalFxcmOrder::SessionOpenedLateCancel { error: error() }));
    let market_closed = RefusalFxcmOrder::Native {
        code: -6,
        message: format!("{}: the market is closed", crate::SESSION_UNAVAILABLE),
    };
    assert!(!dead(market_closed), "a venue's words are never the session's state");
    assert!(!dead(RefusalFxcmOrder::ShimNotLoaded));
}

/// ...and it STOPS on `Shutdown`, so `ExecutionClientActor::detach` still joins this thread.
///
/// Without this the refusal loop would be a hang rather than a degradation: every shipped
/// binary's teardown joins the venue thread, and a loop that ignored `Shutdown` would block it
/// until the channel closed — which, with the actor holding the sender, is never.
#[test]
fn the_refusal_loop_returns_on_shutdown() {
    let (events, mut ingest) = vike_execution::event_channel(8);
    let (tx, rx) = std::sync::mpsc::channel::<ExecutionClientActorCommand>();
    tx.send(ExecutionClientActorCommand::Shutdown).expect("the loop holds the receiver");
    tx.send(ExecutionClientActorCommand::Submit(
        Box::new(OrderRequest { order_client_id: key("c-after-shutdown"), ..Default::default() }),
        std::time::Instant::now(),
        table(),
    ))
    .expect("the loop holds the receiver");
    // The sender is deliberately KEPT alive past the call: if `Shutdown` did not break, `recv`
    // would block forever here rather than ending the test.
    assert_eq!(refuse_every_command(&events, &rx, "reason", far(), || {}), Spell::Stop);
    assert!(
        ingest.try_recv().is_err(),
        "nothing queued after Shutdown may be answered — the loop must have returned"
    );
    drop(tx);
}

/// ...and it ENDS at its deadline, so the login is tried again: a spell with no way out is the
/// "dead until the process restarts" this module no longer has.
#[test]
fn the_refusal_loop_ends_at_its_deadline() {
    let (events, _ingest) = vike_execution::event_channel(8);
    let (_tx, rx) = std::sync::mpsc::channel::<ExecutionClientActorCommand>();
    let started = Instant::now();
    let mut ticks = 0;
    // 2 s, so the loop's first look is inside it however late it comes (a 250 ms spell could be over before it).
    let spell =
        refuse_every_command(&events, &rx, "reason", started + Duration::from_secs(2), || {
            ticks += 1
        });
    assert_eq!(spell, Spell::Elapsed);
    assert!(started.elapsed() < Duration::from_secs(10), "{:?}", started.elapsed());
    assert!(ticks >= 2, "the confirm lane is served every poll, not once per spell: {ticks}");
}

/// **A modify that waited past `MAX_MODIFY_WAIT` is refused unsent, a fresh one is sent, and a cancel queued behind stale
/// modifies goes out** (the CI box, 2026-11-19: a maker's modifies queued for minutes and each went out minutes old). This thread
/// runs its own loop, so [`answer_stale_modify`] asks the shared `run_loop`'s question before `run`'s arms touch the
/// session, in its words (`vike_bridge_core::exec_actor::too_old_to_modify`). What it hands back is what reaches the arms.
#[test]
fn a_stale_modify_is_refused_unsent_and_a_cancel_behind_stale_modifies_goes_out() {
    use std::sync::mpsc::RecvTimeoutError;
    use vike_bridge_core::exec_actor::MAX_MODIFY_WAIT;
    let (events, mut ingest) = vike_execution::event_channel(8);
    let modify = |id: &str, queued_at: Instant| ExecutionClientActorCommand::Modify {
        order: Box::new(OrderRequest {
            order_client_id: vike_order_sessions::test_support::key(id),
            ..Default::default()
        }),
        new_qty: None,
        new_price: Some(1.09),
        new_trigger_price: None,
        queued_at,
        sessions: table(),
    };
    let stale = Instant::now() - MAX_MODIFY_WAIT - Duration::from_secs(1);
    let commands = [
        modify("stale-1", stale),
        modify("stale-2", stale),
        ExecutionClientActorCommand::Cancel {
            intent: OrderCancelIntent::Unspecified,
            key: cancel_key("resting"),
        },
        modify("fresh", Instant::now()),
    ];
    let reached = commands.map(|c| match answer_stale_modify(&events, Ok(c)) {
        Err(RecvTimeoutError::Timeout) => "answered".to_string(),
        Ok(ExecutionClientActorCommand::Cancel { key, .. }) => {
            format!("cancel {}", key.sessions.render(key.key))
        }
        Ok(ExecutionClientActorCommand::Modify { order, .. }) => {
            format!("modify {}", table().render(order.order_client_id))
        }
        _ => "something else".to_string(),
    });
    assert_eq!(
        reached,
        ["answered", "answered", "cancel resting", "modify fresh"],
        "no stale modify reaches the session's arms; the cancel behind them and the fresh one do"
    );
    match drain_ready(|| ingest.try_recv().ok()).as_slice() {
        [Event::OrderModifyRejected(a), Event::OrderModifyRejected(b)] => {
            for (refused, order_client_id) in [(a, "stale-1"), (b, "stale-2")] {
                assert_eq!(refused.order_client_id, key(order_client_id));
                let too_old = vike_bridge_core::refusals::RefusalBridgeCoreOrder::TooOldToModify {
                    waited_s: 0.0,
                    max_s: MAX_MODIFY_WAIT.as_secs(),
                };
                let error = refused
                    .error
                    .map(vike_errors::NestedError::written)
                    .expect("the shared refusal, typed");
                assert!(
                    error.id == too_old.error_code().id
                        && matches!(error.params(), [vike_errors::ParamValue::Float(waited), vike_errors::ParamValue::Uint(5)]
                            if *waited > 5.0),
                    "{error:?}"
                );
                assert!(refused.timestamp > 0, "stamped when made");
            }
        }
        other => panic!("expected [ModifyRejected x2] and nothing for the rest, got {other:?}"),
    }
}

/// The `error` of the `OrderRejected` of `order_client_id` in `seen`.
fn rejection_of(seen: &[Event], order_client_id: &str) -> Option<vike_errors::NestedError> {
    seen.iter()
        .find_map(|event| match event {
            Event::OrderRejected(e) if e.order_client_id == key(order_client_id) => Some(e.error),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no OrderRejected for {order_client_id} in {seen:?}"))
}

/// A login that failed for a reason that heals: no answer inside the shim's wait, in `words`.
fn no_answer(words: &str) -> FxcmError {
    FxcmError::Native { code: -8, message: words.into() }
}

/// A login the SDK failed in `words` (a `Reported` failure), built as the shim's failure is
/// (`FxcmError::login_failure`).
fn reported(words: &str) -> FxcmError {
    FxcmError::login_failure(crate::transport::sys::LoginFailureClass::Reported, words.into())
}

/// The `error` a command refused while the session is down carries: [`crate::refusals::RefusalFxcmOrder::SessionUnavailable`]
/// with the login's failure, its words led by the marker the live smoke relies on.
fn unavailable(error: &str) -> Option<vike_errors::NestedError> {
    let why = crate::refusals::RefusalFxcmOrder::SessionUnavailable { error: error.into() };
    assert!(why.to_string().starts_with(crate::SESSION_UNAVAILABLE), "marker first: {why}");
    why.checked_error().map(vike_errors::NestedError::new)
}

/// **A session that failed to open is retried, and the one that finally opens is used.** Attempt 1
/// and 2 fail (the second with another reason), attempt 3 opens. Across them: a command sent while
/// down is refused with the LATEST reason and the SESSION_UNAVAILABLE marker (the live smoke relies
/// on it); one that queued during the login that succeeded is refused too, not placed (the watchdog
/// may already have timed it out); and the thread keeps serving afterwards.
#[test]
fn a_session_that_failed_to_open_is_retried_until_it_opens() {
    let (events, mut ingest) = vike_execution::event_channel(64);
    let (tx, rx) = std::sync::mpsc::channel::<ExecutionClientActorCommand>();
    let (_confirm_tx, confirms) = std::sync::mpsc::channel::<ConfirmRequest>();
    let mut attempts = 0;
    let waits = std::cell::RefCell::new(Vec::new());

    let opened = open_session(
        || {
            attempts += 1;
            match attempts {
                1 => Err(no_answer("first words")),
                2 => {
                    tx.send(submit("c-down")).expect("the loop holds the receiver");
                    Err(no_answer("second words"))
                }
                _ => {
                    tx.send(submit("c-queued-during-login")).expect("the loop holds the receiver");
                    Ok(())
                }
            }
        },
        &events,
        &rx,
        &confirms,
        |failed| {
            waits.borrow_mut().push(failed);
            Duration::from_millis(30)
        },
    );

    assert_eq!(opened, Some(()));
    assert_eq!(attempts, 3);
    assert_eq!(
        *waits.borrow(),
        [1, 2],
        "the pause grows with the failures in a row, and only after a failure"
    );
    let seen = drain_ready(|| ingest.try_recv().ok());
    assert_eq!(seen.len(), 4, "Submitted + Rejected for each of the two commands: {seen:?}");
    assert_eq!(
        rejection_of(&seen, "c-down"),
        unavailable(&no_answer("second words").to_string()),
        "the LATEST reason, not the first"
    );
    let late = crate::refusals::RefusalFxcmOrder::SessionOpenedLate {
        error: no_answer("second words").to_string(),
    };
    assert_eq!(
        rejection_of(&seen, "c-queued-during-login"),
        late.checked_error().map(vike_errors::NestedError::new)
    );
    assert!(
        late.to_string().starts_with(crate::SESSION_UNAVAILABLE)
            && late.to_string().contains("send it again"),
        "marker first: {late}"
    );
    assert!(rx.try_recv().is_err(), "everything queued before the open was answered");
}

/// Run `open_session` over an opener that ALWAYS fails with `failure`, pausing 20 ms between attempts, and
/// shut the thread down at its third login, or 2 s in when it never gets there. Returns how many logins were
/// attempted and the `error` the one queued command was refused with.
fn attempts_before_shutdown(failure: FxcmError) -> (u32, Option<vike_errors::NestedError>) {
    attempts_before_shutdown_pausing(failure, |_| Duration::from_millis(20))
}

/// [`attempts_before_shutdown`] with the pause between attempts as a parameter.
fn attempts_before_shutdown_pausing(
    failure: FxcmError,
    pause: impl Fn(u32) -> Duration,
) -> (u32, Option<vike_errors::NestedError>) {
    let (events, mut ingest) = vike_execution::event_channel(64);
    let (tx, rx) = std::sync::mpsc::channel::<ExecutionClientActorCommand>();
    let (_confirm_tx, confirms) = std::sync::mpsc::channel::<ConfirmRequest>();
    tx.send(submit("c-refused")).expect("the loop holds the receiver");
    // A retried failure is stopped by its third login, not by a clock: a 300 ms window counted the logins a loaded
    // box let run in it. One that is not retried is given 2 s to log in again, then stopped.
    let (done, finished) = std::sync::mpsc::channel::<()>();
    let stopper = tx.clone();
    let stop = std::thread::spawn(move || {
        let _ = finished.recv_timeout(Duration::from_secs(2));
        let _ = stopper.send(ExecutionClientActorCommand::Shutdown);
    });
    let mut attempts = 0;
    let opened: Option<()> = open_session(
        || {
            attempts += 1;
            if attempts == 3 {
                tx.send(ExecutionClientActorCommand::Shutdown)
                    .expect("the loop holds the receiver");
            }
            Err(failure.clone())
        },
        &events,
        &rx,
        &confirms,
        pause,
    );
    drop(done);
    stop.join().expect("the stopper thread");
    assert_eq!(opened, None);
    let seen = drain_ready(|| ingest.try_recv().ok());
    (attempts, rejection_of(&seen, "c-refused"))
}

/// **A wrong password is tried ONCE.** The same loop over a host that is down keeps trying (the
/// control: without it a loop that never retried would pass), and so does `User or connection doesn't
/// exist.`, which FXCM answered to a VALID account whose previous session was still being closed
/// (2026-10-24 09:11 UTC): it is a transient conflict and is retried on the schedule. The credential text
/// ends the logins after the first, and the mount still refuses every command with the marker and the
/// venue's words.
#[test]
fn a_wrong_password_is_not_retried_and_a_transient_failure_is() {
    for words in [
        "Unable to obtain station descriptor. HTTP request failed object='/Hosts.jsp?<query redacted>' \
         errorCode=56",
        "User or connection doesn't exist.",
    ] {
        let heals = reported(words);
        let (tries, refusal) = attempts_before_shutdown(heals.clone());
        assert!(tries >= 3, "a failure that heals keeps the schedule: {tries} attempts: {heals}");
        assert_eq!(refusal, unavailable(&heals.to_string()), "the venue's words survive");
    }

    let refused = reported("Login failed. Incorrect user name or password");
    assert!(refused.credentials_refused(), "the one measured sentence is the typed refusal");
    let (tries, refusal) = attempts_before_shutdown(refused.clone());
    assert_eq!(tries, 1, "one failed login is all a rotated password gets");
    assert_eq!(refusal, unavailable(&refused.to_string()), "the venue's words survive");
}

/// **A refused password stops the logins by its TYPE, whatever any words say**: a `FxcmError::CredentialsRefused`
/// whose words were reworded is tried once, and a failure that is no refusal is retried on the schedule even when its
/// words carry the measured sentence. The decision used to be a substring match over OUR `Display` (and the exec
/// thread's `to_string` of it), so rewording either would have retried a refused password towards FXCM's lockout.
#[test]
fn a_refused_password_is_not_retried_whatever_its_words_say() {
    let reworded =
        FxcmError::CredentialsRefused { message: "the venue declined this login".into() };
    assert!(!reworded.to_string().contains("Incorrect user name or password"), "{reworded}");
    let (tries, _) = attempts_before_shutdown(reworded);
    assert_eq!(tries, 1, "a refusal is its type, not its words");

    let lookalike = no_answer("Login failed. Incorrect user name or password");
    let (tries, _) = attempts_before_shutdown(lookalike);
    assert!(tries >= 3, "words alone are no refusal: {tries} attempts");
}

/// **A login that failed once the FX market closed is NOT retried before the open** (owner ruling 2026-11-13): the
/// production pause (`pause_to_a_login`) is `vike_venues::session::fx_login_held_pause` over the schedule on the
/// config's clock, so on a fixed clock at Friday 22:30 UTC the one wait runs to Sunday 21:00 and the thread logs in once
/// in 2 s, refusing the queued command with the reason; on a Wednesday the same 20 ms schedule keeps logging in (the
/// control).
#[test]
fn a_login_that_fails_after_the_fx_close_is_retried_only_at_the_open() {
    let at = |stamp: &str| vike_model::time::parse_utc_timestamp_ms(stamp).expect("an instant");
    let failure = reported("Unable to obtain station descriptor.");
    let friday = at("2026-11-13T22:30:00Z");
    let (tries, refusal) = attempts_before_shutdown_pausing(failure.clone(), |_| {
        vike_venues::session::fx_login_held_pause(Venue::Fxcm, Duration::from_millis(20), friday)
    });
    assert_eq!(tries, 1, "no login before the open");
    assert_eq!(refusal, unavailable(&failure.to_string()));
    let wednesday = at("2026-11-11T12:00:00Z");
    let (tries, _) = attempts_before_shutdown_pausing(failure, |_| {
        vike_venues::session::fx_login_held_pause(Venue::Fxcm, Duration::from_millis(20), wednesday)
    });
    assert!(tries >= 3, "an open market keeps the schedule: {tries} attempts");
}

/// **The bridge tells its HOST it has learned the venue** (decision 0164 verdict 7(b), amended 2026-11-21): one
/// `ExecLink{up:true}`, stamped with the account's route key and fxcm's venue id, which the gatewayhub's supervised session
/// waits on before it lifts or skips its hold. Not a venue event: nothing else arrives.
#[test]
fn the_learning_is_announced_to_the_host_as_an_up_link_on_the_accounts_route_key() {
    let (events, mut ingest) = vike_execution::event_channel(8);
    announce_learned(&events.routed(
        vike_model::accounts::account_keys::AccountRef::from_word("fxcm#LEARNED").expect("a key"),
    ));
    announce_learned(&events);
    let mut said = Vec::new();
    while let Ok(next) = ingest.try_recv() {
        match next {
            vike_execution::Ingest::TradeLink(update) => {
                said.push((update.route_key.to_string(), update.venue.to_string(), update.up));
            }
            other => panic!("only the link word is announced, got {other:?}"),
        }
    }
    assert_eq!(
        said,
        [
            ("fxcm#LEARNED".to_string(), "fxcm".to_string(), true),
            ("fxcm".to_string(), "fxcm".to_string(), true),
        ],
        "the account's route key, or the venue's default account on a bare lane"
    );
}

/// `Shutdown` ends the wait between attempts at once and no login follows it: `ExecutionClientActor::detach`
/// joins this thread, and the shipped pause is minutes.
#[test]
fn a_shutdown_during_the_pause_leaves_without_another_login() {
    let (events, _ingest) = vike_execution::event_channel(8);
    let (tx, rx) = std::sync::mpsc::channel::<ExecutionClientActorCommand>();
    let (_confirm_tx, confirms) = std::sync::mpsc::channel::<ConfirmRequest>();
    tx.send(ExecutionClientActorCommand::Shutdown).expect("the loop holds the receiver");
    let mut attempts = 0;
    let started = Instant::now();
    let opened: Option<()> = open_session(
        || {
            attempts += 1;
            Err(no_answer("down"))
        },
        &events,
        &rx,
        &confirms,
        |_| Duration::from_secs(3600),
    );
    assert_eq!(opened, None);
    assert_eq!(attempts, 1);
    assert!(started.elapsed() < Duration::from_secs(10), "{:?}", started.elapsed());
}

/// While the session is down a `confirm` is answered at once with nothing (the lane used to be
/// dropped for that, which a later session cannot have): the watchdog's worker is not left to wait
/// out `CONFIRM_REPLY_WAIT` on a thread that only refuses.
#[test]
fn a_confirm_is_acked_while_the_session_is_down() {
    let (events, _ingest) = vike_execution::event_channel(8);
    let (_tx, rx) = std::sync::mpsc::channel::<ExecutionClientActorCommand>();
    let (confirm_tx, confirms) = std::sync::mpsc::channel::<ConfirmRequest>();
    let (down, acked_down) = request("c-down");
    confirm_tx.send(down).expect("the exec thread holds the lane");
    let mut attempts = 0;
    let opened = open_session(
        || {
            attempts += 1;
            if attempts == 1 { Err(no_answer("down")) } else { Ok(()) }
        },
        &events,
        &rx,
        &confirms,
        |_| Duration::from_millis(30),
    );
    assert_eq!(opened, Some(()));
    assert!(acked_down.try_recv().is_ok(), "the worker was not left waiting out its 45 s");
}
