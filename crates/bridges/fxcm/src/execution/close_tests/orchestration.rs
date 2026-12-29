//! The orchestration over a scripted leg sender, and the hold a close whose reply was lost starts.

use super::*;
use std::assert_matches;

// ---- the orchestration -----------------------------------------------------------------------------------------------

fn native(code: i32, message: &str) -> FxcmError {
    FxcmError::Native { code, message: message.into() }
}

const TWO_LONGS: &str = r#"[
  {"trade_id":"101","instrument":"EUR/USD","buysell":"B","amount":1000,"open_time":1.0},
  {"trade_id":"102","instrument":"EUR/USD","buysell":"B","amount":1000,"open_time":2.0}
]"#;

/// What a scripted close came to, and the `(trade id, amount)` of every leg the sender saw.
type Run = (Result<Closed, (bool, RefusalFxcmOrder)>, Vec<(String, i32)>);

/// Run `close_by_trade` over `book` with a scripted leg sender; returns the verdict and what the sender saw.
fn run_close(
    book: &str,
    units: i64,
    mut answer: impl FnMut(&str) -> Result<PlacedOrder, FxcmError>,
    mut time_left: impl FnMut() -> bool,
) -> Run {
    let mut seen = Vec::new();
    let out = close_by_trade(
        EURUSD,
        false,
        units,
        || Ok(book.to_string()),
        |id, amount| {
            seen.push((id.to_string(), amount));
            answer(id)
        },
        &mut time_left,
    );
    (out, seen)
}

#[test]
fn two_legs_are_sent_oldest_first_and_both_order_ids_are_kept() {
    let (out, seen) = run_close(TWO_LONGS, 2000, |id| Ok(placed(&format!("order-{id}"))), || true);
    let done = out.expect("both legs sent");
    assert_eq!(seen, vec![("101".to_string(), 1000), ("102".to_string(), 1000)]);
    assert_eq!(done.first.order_id.as_str(), "order-101");
    assert_eq!(done.more_ids, vec![OrderVenueId::new("order-102")]);
    assert_eq!((done.units, done.stopped), (2000, None));
}

#[test]
fn a_partial_amount_is_what_the_leg_is_sent_with() {
    let (out, seen) = run_close(TWO_LONGS, 1500, |id| Ok(placed(id)), || true);
    out.expect("sent");
    assert_eq!(seen, vec![("101".to_string(), 1000), ("102".to_string(), 500)]);
}

#[test]
fn a_refusal_of_the_first_leg_is_the_orders_and_nothing_else_is_sent() {
    let (out, seen) = run_close(TWO_LONGS, 2000, |_| Err(native(-6, "no")), || true);
    let (unknown, why) = out.expect_err("the first leg was refused");
    assert!(!unknown);
    assert_eq!(why, RefusalFxcmOrder::Native { code: -6, message: "no".into() });
    assert_eq!(seen.len(), 1);
}

#[test]
fn a_first_leg_with_an_unknown_outcome_stays_unknown_and_is_not_followed() {
    let lost = || FxcmError::SentUnknown { code: -11, message: "no answer".into(), lookup: None };
    let (out, seen) = run_close(TWO_LONGS, 2000, |_| Err(lost()), || true);
    let (unknown, _) = out.expect_err("unknown");
    assert!(unknown, "the close may have happened: this is never a refusal");
    assert_eq!(seen.len(), 1, "no second order on top of a close that may have happened");
}

#[test]
fn a_later_leg_that_fails_ends_the_sending_and_names_itself() {
    let (out, seen) = run_close(
        TWO_LONGS,
        2000,
        |id| if id == "101" { Ok(placed("o1")) } else { Err(native(-3, "gone")) },
        || true,
    );
    let done = out.expect("the first leg stands");
    assert_eq!(seen.len(), 2);
    assert_eq!((done.units, done.more_ids.len()), (1000, 0));
    let why = done.stopped.expect("the second leg was not closed");
    assert_eq!(
        why,
        RefusalFxcmOrder::CloseLegNotClosed {
            trade_id: "102".into(),
            // the shim's refusal before the send (`-3`): NOT SENT
            why: Box::new(RefusalFxcmOrder::NativeNotSent { code: -3, message: "gone".into() }),
        }
    );
}

#[test]
fn the_time_bound_stops_the_legs_after_the_first_and_says_how_many_were_left() {
    let (out, seen) = run_close(TWO_LONGS, 2000, |id| Ok(placed(id)), || false);
    let done = out.expect("the first leg is always sent");
    assert_eq!(seen.len(), 1);
    let why = done.stopped.expect("named");
    assert_eq!(why, RefusalFxcmOrder::CloseTimeRanOut { trade_id: "102".into(), more: 0 });
}

#[test]
fn a_book_that_cannot_be_read_or_planned_sends_nothing() {
    let sent = std::cell::Cell::new(0);
    let send = |_: &str, _: i32| {
        sent.set(sent.get() + 1);
        Ok(placed("x"))
    };
    let unreadable = close_by_trade(
        EURUSD,
        false,
        1000,
        || Err(native(-8, "timeout waiting for the refresh-table response")),
        send,
        || true,
    );
    let (unknown, why) = unreadable.expect_err("refused");
    assert!(!unknown);
    let timeout = "timeout waiting for the refresh-table response";
    assert_eq!(
        why,
        RefusalFxcmOrder::OpenTradesUnread {
            error: Box::new(RefusalFxcmOrder::NativeNotSent { code: -8, message: timeout.into() }),
        },
        "nothing was sent, and why"
    );
    let junk = close_by_trade(EURUSD, false, 1000, || Ok("[{}]".into()), send, || true);
    assert_matches!(
        junk.expect_err("refused").1,
        RefusalFxcmOrder::OpenTradesUnparsed { why } if why.contains("open trade row 0")
    );
    let flat = close_by_trade(EURUSD, false, 1000, || Ok("[]".into()), send, || true);
    assert_eq!(
        flat.expect_err("refused").1,
        RefusalFxcmOrder::NoTradeToClose {
            held: "long",
            instrument: EURUSD.into(),
            order: "sell",
            units: 1000
        },
        "a reduce-only order never opens one"
    );
    assert_eq!(sent.get(), 0, "no closing order went out on any of the three");
}

// ---- a close whose reply was lost ------------------------------------------------------------------------------------

fn lost() -> FxcmError {
    FxcmError::SentUnknown { code: -11, message: "no answer".into(), lookup: None }
}

fn refused(desk: &mut CloseDesk, instrument: &str, at: Instant) -> Option<RefusalFxcmOrder> {
    match desk.route(instrument, MARKET, true, at) {
        Route::Refuse(why) => Some(why),
        Route::CloseByTrade => None,
        Route::Place | Route::BindExit(_) => {
            panic!("a reduce-only market order on a hedging desk is only ever closed or refused")
        }
    }
}

/// **A first leg whose reply was lost holds further reduce-only closes of THAT instrument, in words, for a minute.**
/// The close may have executed with nothing to route its fill (only the request id came back), and a re-sent PARTIAL
/// order would be planned against the trades AFTER it and close the next trade as well.
#[test]
fn a_lost_first_reply_holds_reduce_only_closes_of_that_instrument_for_a_minute() {
    let mut desk = CloseDesk::new(PositionMode::Hedge, None, None);
    let t0 = Instant::now();
    assert_eq!(refused(&mut desk, EURUSD, t0), None, "no hold before anything is lost");

    // The close of EUR/USD is sent and its reply is lost.
    let (outcome, _) = run_close(TWO_LONGS, 1000, |_| Err(lost()), || true);
    assert!(desk.settle(EURUSD, &outcome, t0), "an unknown outcome starts a hold");

    let why = refused(&mut desk, EURUSD, t0 + Duration::from_secs(1)).expect("held");
    assert_eq!(
        why,
        RefusalFxcmOrder::CloseHeld { instrument: EURUSD.into(), age_s: 1, left_s: 59, hold_s: 60 },
        "the refusal names the instrument, why and how long"
    );
    assert!(
        refused(&mut desk, EURUSD, t0 + Duration::from_secs(59)).is_some(),
        "still held at 59 s"
    );
    // The hold is per instrument and per kind of order: another pair closes, and an OPENING order is not a close.
    assert_eq!(refused(&mut desk, "GBP/USD", t0 + Duration::from_secs(1)), None);
    assert_eq!(desk.route(EURUSD, MARKET, false, t0 + Duration::from_secs(1)), Route::Place);
    // ...and neither is a stop or a take-profit: placing an exit closes nothing, so a lost close reply does not hold it.
    assert_eq!(
        desk.route(EURUSD, Shape::Stop, true, t0 + Duration::from_secs(1)),
        Route::BindExit(ExitKind::Stop)
    );
    assert_eq!(
        desk.route(EURUSD, PRICED, true, t0 + Duration::from_secs(1)),
        Route::BindExit(ExitKind::Limit)
    );
    // It ends, and a flatten re-sent after it is planned against the venue's fresh trades.
    assert_eq!(refused(&mut desk, EURUSD, t0 + Duration::from_secs(60)), None, "over at 60 s");
    assert_eq!(refused(&mut desk, EURUSD, t0 + Duration::from_secs(61)), None, "and stays over");
}

#[test]
fn a_definite_refusal_starts_no_hold() {
    let mut desk = CloseDesk::new(PositionMode::Hedge, None, None);
    let t0 = Instant::now();
    let (outcome, _) = run_close(TWO_LONGS, 1000, |_| Err(native(-6, "refused")), || true);
    assert!(
        !desk.settle(EURUSD, &outcome, t0),
        "a refusal is a verdict: nothing may have happened"
    );
    let nothing_to_close =
        close_by_trade(EURUSD, false, 1000, || Ok("[]".into()), |_, _| Ok(placed("x")), || true);
    assert!(!desk.settle(EURUSD, &nothing_to_close, t0));
    assert_eq!(refused(&mut desk, EURUSD, t0), None);
}

/// A LATER leg's lost reply is the same hazard (its closing order has no route either), and the order says so instead of
/// claiming the trade "was not closed".
#[test]
fn a_lost_reply_on_a_later_leg_holds_too_and_the_order_says_it_may_have_happened() {
    let (outcome, seen) = run_close(
        TWO_LONGS,
        2000,
        |id| if id == "101" { Ok(placed("o1")) } else { Err(lost()) },
        || true,
    );
    assert_eq!(seen.len(), 2);
    let done = outcome.as_ref().expect("the first leg stands");
    assert!(done.unknown && done.units == 1000);
    let why = done.stopped.as_ref().expect("named");
    assert_matches!(
        why,
        RefusalFxcmOrder::CloseLegUnknown { trade_id, .. } if trade_id == "102",
        "it may have happened"
    );
    assert_eq!(why.id().failure_outcome(), vike_utility::errors::FailureOutcome::OutcomeUnknown);
    let mut desk = CloseDesk::new(PositionMode::Hedge, None, None);
    let t0 = Instant::now();
    assert!(desk.settle(EURUSD, &outcome, t0));
    assert!(refused(&mut desk, EURUSD, t0 + Duration::from_secs(5)).is_some());
}

#[test]
fn a_later_leg_that_is_definitely_refused_is_not_unknown() {
    let (outcome, _) = run_close(
        TWO_LONGS,
        2000,
        |id| if id == "101" { Ok(placed("o1")) } else { Err(native(-3, "gone")) },
        || true,
    );
    let done = outcome.expect("the first leg stands");
    assert!(
        !done.unknown && matches!(done.stopped, Some(RefusalFxcmOrder::CloseLegNotClosed { .. }))
    );
}

/// The desk carries the shim's gap and the account's mode into the routing, which the exec thread used to do inline.
#[test]
fn the_desk_routes_with_the_gap_the_mode_and_the_hold_together() {
    let t0 = Instant::now();
    // A gap refuses a reduce-only market order by name, on a hedging or an unreadable account; a netting one is untouched.
    for mode in [PositionMode::Hedge, PositionMode::Unknown] {
        let mut desk = CloseDesk::new(mode, Some(GAP.clone()), None);
        assert_eq!(desk.route(EURUSD, MARKET, true, t0), Route::Refuse(GAP.clone()));
    }
    let mut netted = CloseDesk::new(PositionMode::OneWay, Some(GAP.clone()), None);
    assert_eq!(netted.route(EURUSD, MARKET, true, t0), Route::Place);
    // A hold never reaches a netting account either, however the close ended.
    let (outcome, _) = run_close(TWO_LONGS, 1000, |_| Err(lost()), || true);
    assert!(netted.settle(EURUSD, &outcome, t0));
    assert_eq!(netted.route(EURUSD, MARKET, true, t0 + Duration::from_secs(1)), Route::Place);
}

/// The desk also carries the exit gap: a stop on an old shim is refused in its words and a stop on a shim that has the
/// exports is bound, whatever the close gap says (it is a gap about CLOSING a trade).
#[test]
fn the_desk_routes_a_stop_with_the_exit_gap_and_not_the_close_gap() {
    let t0 = Instant::now();
    let mut old = CloseDesk::new(PositionMode::Hedge, Some(GAP.clone()), Some(EXIT_GAP.clone()));
    assert_eq!(old.route(EURUSD, Shape::Stop, true, t0), Route::Refuse(EXIT_GAP.clone()));
    let mut current = CloseDesk::new(PositionMode::Hedge, Some(GAP.clone()), None);
    assert_eq!(current.route(EURUSD, Shape::Stop, true, t0), Route::BindExit(ExitKind::Stop));
}
