//! `not_active_policy_actions`: decision 0305's policy table, row by row, and the one per-order rule.

use super::*;
use TradingState::{Active, Halted, Reducing};
use TradingStatusCause as C;

fn status(state: TradingState, cause: TradingStatusCause) -> TradingStatus {
    let route = Some(vike_model::accounts::account_keys::AccountRef::sole_account_of(
        vike_model::Venue::Bybit,
    ));
    match state {
        Active => TradingStatus::active(route, 0),
        _ => TradingStatus::new(route, state, cause, 0).expect("the cause stands at its step"),
    }
}

const NOTHING: PolicyActions = PolicyActions { cancel_own_opening: false, stop_mount: false };
const CANCEL: PolicyActions = PolicyActions { cancel_own_opening: true, stop_mount: false };
const CANCEL_AND_STOP: PolicyActions = PolicyActions { cancel_own_opening: true, stop_mount: true };
const STOP: PolicyActions = PolicyActions { cancel_own_opening: false, stop_mount: true };

/// An account that does not run: it must restart, a reason that lifts by no wait.
fn not_running() -> TradingStatus {
    status(Halted, C::AccountNotRunning(vike_model::NotRunningReason::RestartRequired))
}

/// Each change of the table against each policy: `[keep_running, pause, stop]`.
#[test]
fn each_policy_does_what_the_table_says_on_each_change() {
    let active = status(Active, C::Operator);
    let rows = [
        (
            "an operator's halt",
            active,
            status(Halted, C::Operator),
            [NOTHING, CANCEL, CANCEL_AND_STOP],
        ),
        (
            "a reduce-only floor",
            active,
            status(Reducing, C::DrawdownLatch),
            [NOTHING, CANCEL, CANCEL_AND_STOP],
        ),
        ("a reconcile wait", active, status(Reducing, C::AwaitingReconcile), [NOTHING; 3]),
        (
            "reducing, then halted: the first change acted",
            status(Reducing, C::DrawdownLatch),
            status(Halted, C::HaltFile),
            [NOTHING; 3],
        ),
        (
            "an operator's halt during a link episode",
            status(Halted, C::VenueLinkDown),
            status(Halted, C::Operator),
            [NOTHING, CANCEL, CANCEL_AND_STOP],
        ),
        ("the gateway link down", active, status(Halted, C::GatewayLinkDown), [NOTHING; 3]),
        ("the venue path down", active, status(Halted, C::VenueLinkDown), [NOTHING; 3]),
        (
            "the gateway link back, its reconcile pass awaited",
            status(Halted, C::GatewayLinkDown),
            status(Reducing, C::AwaitingReconcile),
            [NOTHING; 3],
        ),
        (
            "the venue path back, its reconcile pass awaited",
            status(Halted, C::VenueLinkDown),
            status(Reducing, C::AwaitingReconcile),
            [NOTHING; 3],
        ),
        (
            "the link dead-man trips after it",
            status(Halted, C::GatewayLinkDown),
            status(Halted, C::LinkDeadman),
            [NOTHING, NOTHING, STOP],
        ),
        (
            "the dead-man's link back, its pass awaited",
            status(Halted, C::LinkDeadman),
            status(Reducing, C::AwaitingReconcile),
            [NOTHING; 3],
        ),
        (
            "an account that did not run comes up",
            not_running(),
            status(Reducing, C::AwaitingFirstBalance),
            [NOTHING; 3],
        ),
        (
            "its first balance lands",
            status(Reducing, C::AwaitingFirstBalance),
            active,
            [NOTHING; 3],
        ),
        (
            "a running account stops running",
            active,
            not_running(),
            [NOTHING, CANCEL, CANCEL_AND_STOP],
        ),
        ("back to active", status(Halted, C::Operator), active, [NOTHING; 3]),
        ("no change", status(Halted, C::Operator), status(Halted, C::Operator), [NOTHING; 3]),
    ];
    let policies = [NotActivePolicy::KeepRunning, NotActivePolicy::Pause, NotActivePolicy::Stop];
    for (what, old, new, want) in rows {
        for (policy, want) in policies.into_iter().zip(want) {
            assert_eq!(not_active_policy_actions(&old, &new, policy), want, "{what}, {policy:?}");
        }
    }
}

/// A status's start and its route are no change of it: only the state and the cause are compared.
#[test]
fn only_the_state_and_the_cause_make_a_change() {
    let halted = status(Halted, C::Operator);
    let later = TradingStatus::new(
        Some(vike_model::accounts::account_keys::AccountRef::sole_account_of(
            vike_model::Venue::Okx,
        )),
        Halted,
        C::Operator,
        9,
    )
    .expect("an operator's word at the step it said");
    assert_eq!(not_active_policy_actions(&halted, &later, NotActivePolicy::Stop), NOTHING);
}

/// Only an opening order is cancelled: a reduce-only stop or exit stays, and nothing is cancelled when
/// the actions cancel nothing.
#[test]
fn the_actions_cancel_only_opening_orders() {
    assert!(CANCEL.cancels(false));
    assert!(!CANCEL.cancels(true), "a reduce-only stop or exit stays");
    assert!(!NOTHING.cancels(false));
    assert!(CANCEL_AND_STOP.cancels(false) && !CANCEL_AND_STOP.cancels(true));
}

/// A stopped mount's refusal reads as every drain refusal does: its typed denial's word, then the rule.
#[test]
fn the_stopped_mounts_words_lead_with_its_denials_word() {
    let word = vike_model::RefusalOrderDenial::MountStopped.to_string();
    let words = RefusalExecutionRisk::MountStopped.to_string();
    assert!(words.starts_with(&format!("{word}: ")), "{words}");
}
