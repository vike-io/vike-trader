//! `trading_status_admits`: the gate rows of the trading-status verb table per state, with the position known
//! and unknown, the denial each cause names, the whole rule, and that `RiskGate`'s verdicts are the inline
//! arms' it replaced.

use super::*;
use TradingState::{Active, Halted, Reducing};
use vike_model::{ArmingBlock, NotRunningReason};

/// `cause` at `state` on one route; `None` where the cause does not stand at that step.
fn status(state: TradingState, cause: TradingStatusCause) -> Option<TradingStatus> {
    TradingStatus::new(
        Some(vike_model::accounts::account_keys::AccountRef::sole_account_of(
            vike_model::Venue::Bybit,
        )),
        state,
        cause,
        0,
    )
}

/// The status a gate rows test judges by: the operator's word at `state` (`Active` has no cause).
fn said(state: TradingState) -> TradingStatus {
    let route = Some(vike_model::accounts::account_keys::AccountRef::sole_account_of(
        vike_model::Venue::Bybit,
    ));
    status(state, TradingStatusCause::Operator).unwrap_or(TradingStatus::active(route, 0))
}

fn order(side: i32, qty: f64, reduce_only: bool) -> OrderShape {
    OrderShape::Order { side, qty, reduce_only }
}

/// The gate rows of the verb table, each against `Active`, `Reducing` and `Halted` (`None` = admitted): with
/// the position known (the gate) and unknown (an execution client, which trusts the flag and refuses a
/// modify).
#[test]
fn each_state_admits_the_shapes_the_verb_table_says() {
    let (halted, reduce_only) =
        (Some(RefusalOrderDenial::Halted), Some(RefusalOrderDenial::ReduceOnly));
    let rows = [
        ("an opening order", order(1, 2.0, false), Some(0.0), [None, reduce_only, halted]),
        (
            "a reduce_only flag on a flat book",
            order(-1, 2.0, true),
            Some(0.0),
            [None, None, halted],
        ),
        ("a covered exit", order(-1, 2.0, false), Some(2.0), [None, None, None]),
        ("a covered exit of a short", order(1, 2.0, false), Some(-2.0), [None, None, None]),
        ("a reversal through flat", order(-1, 5.0, false), Some(2.0), [None, None, halted]),
        ("a flagged reversal through flat", order(-1, 5.0, true), Some(2.0), [None, None, halted]),
        ("a flagged same-side add", order(1, 2.0, true), Some(5.0), [None, None, halted]),
        ("a same-side add", order(1, 2.0, false), Some(5.0), [None, reduce_only, halted]),
        (
            "an unflagged order, position unknown",
            order(-1, 2.0, false),
            None,
            [None, reduce_only, halted],
        ),
        ("a reduce_only order, position unknown", order(1, 2.0, true), None, [None, None, None]),
        ("a modify without its projection", OrderShape::Modify, None, [None, reduce_only, halted]),
        (
            "a modify without its projection, known",
            OrderShape::Modify,
            Some(2.0),
            [None, reduce_only, halted],
        ),
        ("a combo", OrderShape::Combo, None, [None, None, halted]),
        ("a cancel", OrderShape::Cancel, None, [None, None, None]),
    ];
    for (what, shape, position, expected) in rows {
        for (state, want) in [Active, Reducing, Halted].into_iter().zip(expected) {
            let got = trading_status_admits(&said(state), shape, position);
            assert_eq!(got.err(), want, "{what} under {state:?}");
        }
    }
}

/// A refusal is named by its cause where the cause has a denial of its own (the HALT file's is the published
/// `order.halted`), else by its state; a cause never admits what its state refuses, and refuses what its
/// state admits only when no order leaves under it (a covered exit of an account that does not run, was
/// stopped, holds its orders or has no link, or of a faulted core).
#[test]
fn a_refusal_names_its_cause_or_else_its_state() {
    use TradingStatusCause as C;
    let not_running = |b| C::of_arming(b).expect("a block the account does not run under");
    let own = [
        (C::HaltFile, RefusalOrderDenial::HaltFile),
        (not_running(ArmingBlock::NoCredentials), RefusalOrderDenial::AccountNotRunning),
        (not_running(ArmingBlock::GatewayUnavailable), RefusalOrderDenial::AccountNotRunning),
        (
            C::AccountNotRunning(NotRunningReason::RestartRequired),
            RefusalOrderDenial::AccountNotRunning,
        ),
        (not_running(ArmingBlock::OrdersHeld), RefusalOrderDenial::OrdersHeld),
        (C::AccountStopped, RefusalOrderDenial::AccountStopped),
        (C::GatewayLinkDown, RefusalOrderDenial::GatewayLinkDown),
        (C::VenueLinkDown, RefusalOrderDenial::VenueLinkDown),
        (C::MountBudgetLatch, RefusalOrderDenial::MountBudgetLatch),
        (C::AwaitingFirstBalance, RefusalOrderDenial::AwaitingFirstBalance),
        (C::AwaitingReconcile, RefusalOrderDenial::AwaitingReconcile),
    ];
    let by_state = [
        C::Operator,
        C::OperatorAccount,
        C::AccountHold,
        C::Restored,
        C::SilenceDeadman,
        C::LinkDeadman,
        C::Fault,
        C::JournalFence,
        C::DrawdownLatch,
        C::Unknown,
    ];
    let opening = order(1, 2.0, false);
    // each cause at every step it stands at
    let at = |cause: C| {
        [Reducing, Halted]
            .into_iter()
            .filter_map(move |state| status(state, cause).map(|s| (state, s)))
    };
    for (cause, denial) in own {
        for (_, s) in at(cause) {
            assert_eq!(trading_status_admits(&s, opening, Some(0.0)), Err(denial), "{cause:?}");
            assert_eq!(trading_status_admits(&s, opening, None), Err(denial), "{cause:?}");
        }
    }
    for cause in by_state {
        for (state, s) in at(cause) {
            let word = if state == Halted {
                RefusalOrderDenial::Halted
            } else {
                RefusalOrderDenial::ReduceOnly
            };
            assert_eq!(trading_status_admits(&s, opening, Some(0.0)), Err(word), "{cause:?}");
        }
    }
    // Under a cause no order leaves by, a covered exit is refused too, by the cause's own denial.
    let sends_nothing = |cause: C| {
        matches!(
            cause,
            C::AccountNotRunning(_)
                | C::OrdersHeld
                | C::AccountStopped
                | C::GatewayLinkDown
                | C::VenueLinkDown
                | C::Fault
        )
    };
    // a faulted core is traded on no more: a covered exit is refused in the state's word
    let faulted = status(Halted, C::Fault).expect("at its step");
    let covered = order(-1, 2.0, false);
    assert_eq!(
        trading_status_admits(&faulted, covered, Some(2.0)),
        Err(RefusalOrderDenial::Halted)
    );
    let exit = order(-1, 2.0, false);
    for (cause, denial) in own {
        for (_, s) in at(cause) {
            let want = if sends_nothing(cause) { Err(denial) } else { Ok(()) };
            assert_eq!(trading_status_admits(&s, exit, Some(2.0)), want, "{cause:?}");
        }
    }
    for cause in own.map(|(c, _)| c).into_iter().chain(by_state) {
        assert_eq!(status(Active, cause), None, "an Active status names no cause");
        for (_, s) in at(cause) {
            if !sends_nothing(cause) {
                assert_eq!(trading_status_admits(&s, exit, Some(2.0)), Ok(()), "{cause:?}");
            }
            assert_eq!(trading_status_admits(&s, OrderShape::Cancel, None), Ok(()));
        }
    }
}

/// The whole rule: every leg admitted, or the whole refused by the first refused leg's denial.
#[test]
fn a_list_is_admitted_whole_or_refused_whole() {
    let halted = status(Halted, TradingStatusCause::LinkDeadman).expect("at its step");
    let exit = (order(-1, 2.0, false), Some(2.0));
    let opening = (order(1, 1.0, false), Some(0.0));
    assert_eq!(trading_status_admits_whole(&halted, [exit, exit]), Ok(()));
    assert_eq!(
        trading_status_admits_whole(&halted, [exit, opening]),
        Err(RefusalOrderDenial::Halted)
    );
    assert_eq!(
        trading_status_admits_whole(&halted, [opening, exit]),
        Err(RefusalOrderDenial::Halted)
    );
    assert_eq!(trading_status_admits_whole(&halted, []), Ok(()), "nothing to refuse");
    let no_path = status(Halted, TradingStatusCause::VenueLinkDown).expect("at its step");
    assert_eq!(
        trading_status_admits_whole(&no_path, [exit, exit]),
        Err(RefusalOrderDenial::VenueLinkDown),
        "no order leaves, a covered exit neither"
    );
    let reducing = said(Reducing);
    let flagged = (order(-1, 9.0, true), Some(0.0));
    assert_eq!(trading_status_admits_whole(&reducing, [flagged, exit]), Ok(()));
    assert_eq!(
        trading_status_admits_whole(&reducing, [flagged, opening]),
        Err(RefusalOrderDenial::ReduceOnly)
    );
    assert_eq!(trading_status_admits_whole(&said(Active), [opening, opening]), Ok(()));
}

/// `(ok, reason, denial, normalized qty bits)`: a verdict compared byte for byte.
fn seen(v: &RiskVerdict) -> (bool, String, Option<RefusalOrderDenial>, Option<u64>) {
    (v.ok, v.to_string(), v.denial(), v.request.as_ref().map(|r| r.qty.to_bits()))
}

/// The state arms exactly as `RiskGate::judge` spelled them inline before the predicate, over limits
/// that arm no other lane (a lot grid at most): a size that is no finite number (the owner's «fix» of
/// 2026-12-21, refused first), side, the early state arms on the still-executable quantity, the lot
/// rounding, the size check, the halt re-check on the normalized size, then ok.
fn as_it_was(
    state: TradingState,
    request: &OrderRequest,
    position: f64,
    lot: Option<f64>,
    already_executed: f64,
) -> (bool, String, Option<RefusalOrderDenial>, Option<u64>) {
    let deny = |d: RefusalOrderDenial| (false, d.to_string(), Some(d), None);
    let executable = |q: f64| still_executable(q, already_executed);
    if !request.qty.is_finite() {
        let said = format!("the quantity {} is not a finite number", request.qty);
        return (false, said, Some(RefusalOrderDenial::BrokenTerms), None);
    }
    if request.side != 1 && request.side != -1 {
        return deny(RefusalOrderDenial::InvalidSide);
    }
    if state == Halted
        && !vike_model::is_covered_reduce(request.side, position, executable(request.qty))
    {
        return deny(RefusalOrderDenial::Halted);
    }
    let reduces = request.reduce_only || vike_model::is_reducing_direction(request.side, position);
    if state == Reducing && !reduces {
        return deny(RefusalOrderDenial::ReduceOnly);
    }
    let qty = vike_model::round_to(request.qty, lot);
    if qty <= 0.0 {
        return deny(RefusalOrderDenial::NonPositiveSize);
    }
    if state == Halted && !vike_model::is_covered_reduce(request.side, position, executable(qty)) {
        return deny(RefusalOrderDenial::Halted);
    }
    (true, String::new(), None, Some(qty.to_bits()))
}

/// **Parity**: `check` and `check_modify` return, in every state, the verdict, reason, denial and
/// normalized size the inline arms returned, over sides, sizes (the lot-rounding flip, NaN, negative),
/// flags, positions, lot grids and executed parts.
#[test]
fn the_gate_verdicts_are_the_inline_arms_in_every_state() {
    let mut cases = Vec::new();
    for state in [Active, Reducing, Halted] {
        for side in [1, -1, 0] {
            for qty in [0.0, 0.4, 1.6, 2.0, 5.0, -1.0, f64::NAN] {
                for reduce_only in [false, true] {
                    for position in [0.0, 1.8, -1.8, 2.0, -5.0] {
                        for lot in [None, Some(1.0)] {
                            cases.push((state, side, qty, reduce_only, position, lot));
                        }
                    }
                }
            }
        }
    }
    assert_eq!(cases.len(), 3 * 3 * 7 * 2 * 5 * 2, "every case is built");
    for (state, side, qty, reduce_only, position, lot) in cases {
        let request = OrderRequest { reduce_only, ..market_order(side, qty) };
        let ctx = RiskContext {
            mark_price: 100.0,
            position_size: position,
            trading_state: state,
            ..RiskContext::default()
        };
        let limits = RiskLimits { lot_size: lot, ..RiskLimits::new() };
        let what =
            format!("{state:?} side {side} qty {qty} flag {reduce_only} at {position} {lot:?}");
        let got = RiskGate::new(limits.clone()).check(&request, &ctx);
        let want = as_it_was(state, &request, position, lot, 0.0);
        assert_eq!(seen(&got), want, "check: {what}");
        for executed in [0.0, 0.5] {
            let got = RiskGate::new(limits.clone()).check_modify(&request, &ctx, executed);
            let want = as_it_was(state, &request, position, lot, executed);
            assert_eq!(seen(&got), want, "check_modify, {executed} executed: {what}");
        }
    }
}

/// **Parity, the combo**: `Halted` refuses it whole as `halted` whatever its legs hold; `Reducing` judges
/// each leg, refusing at the first that does not reduce (`leg <symbol>: reduce-only`); `Active` admits.
#[test]
fn the_combo_verdicts_are_the_inline_arms_in_every_state() {
    for state in [Active, Reducing, Halted] {
        for side in [1, -1] {
            for (pos_a, pos_b) in [(0.0, 0.0), (-3.0, 3.0), (3.0, -3.0), (-3.0, -3.0), (3.0, 3.0)] {
                let legs = move |symbol: Symbol| RiskContext {
                    position_size: if symbol == LEG_A { pos_a } else { pos_b },
                    ..leg_marks(symbol)
                };
                let ctx = RiskContext { trading_state: state, ..RiskContext::default() };
                let request = combo_limit(side, 1.0, 20.0);
                let got = RiskGate::new(RiskLimits::new()).check_combo(&request, &ctx, legs);
                // leg A's ratio is +1, leg B's −1: a leg reduces when its side opposes its position
                let reduces =
                    |leg_side: i32, pos: f64| pos != 0.0 && f64::from(leg_side) * pos < 0.0;
                let want = match state {
                    Halted => (false, "halted".to_string(), Some(RefusalOrderDenial::Halted)),
                    Reducing if !reduces(side, pos_a) => (
                        false,
                        format!("leg {LEG_A}: reduce-only"),
                        Some(RefusalOrderDenial::ReduceOnly),
                    ),
                    Reducing if !reduces(-side, pos_b) => (
                        false,
                        format!("leg {LEG_B}: reduce-only"),
                        Some(RefusalOrderDenial::ReduceOnly),
                    ),
                    _ => (true, String::new(), None),
                };
                assert_eq!(
                    (got.ok, got.to_string(), got.denial()),
                    want,
                    "{state:?} side {side} legs at {pos_a}/{pos_b}"
                );
            }
        }
    }
}
