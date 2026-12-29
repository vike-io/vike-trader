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

/// [`trading_status_mount`]: an unlatched mount's status is its account's; a latched one's is never more `Active`
/// than its latch (`Reducing` by `MountBudgetLatch`, on the mount's own route, since the latch), and a stricter
/// account's still wins. Asked of each mount's own change, the policy answers a latched mount whose account comes
/// back from a link halt, where the account's own change acts on nothing (RISK-7).
#[test]
fn a_mounts_status_is_its_accounts_folded_with_its_latch() {
    let own = Some(vike_model::accounts::account_keys::AccountRef::sole_account_of(
        vike_model::Venue::Bybit,
    ));
    let (active, link) = (status(Active, C::Operator), status(Halted, C::GatewayLinkDown));
    assert_eq!(trading_status_mount(link, own, None), link, "unlatched: the account's own");
    let latched = trading_status_mount(active, own, Some(7));
    let said = (latched.state(), latched.cause(), latched.since_ms(), latched.route());
    assert_eq!(said, (Reducing, Some(C::MountBudgetLatch), 7, own));
    assert_eq!(trading_status_mount(link, own, Some(7)), link, "a halt is stricter than the latch");
    let waiting = trading_status_mount(status(Reducing, C::AwaitingReconcile), own, Some(7));
    assert_eq!(waiting.cause(), Some(C::MountBudgetLatch), "a wait that lifts by itself yields");
    let leg = TradingStatus::active(
        Some(vike_model::accounts::account_keys::AccountRef::sole_account_of(
            vike_model::Venue::Okx,
        )),
        0,
    );
    assert_eq!(trading_status_mount(leg, own, Some(7)).route(), own, "the mount's own route");
    let policy = NotActivePolicy::Stop;
    assert_eq!(not_active_policy_actions(&link, &active, policy), NOTHING, "the account's change");
    let prior = trading_status_mount(link, own, Some(7));
    let next = trading_status_mount(active, own, Some(7));
    assert_eq!(not_active_policy_actions(&prior, &next, policy), CANCEL_AND_STOP, "the mount's");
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

/// **A link dead-man trip cancels what opens and keeps what only reduces** (decision 0343): the policy's own rule,
/// and it stops no mount.
#[test]
fn the_dead_man_link_trip_cancels_what_opens_and_keeps_what_reduces() {
    let law = PolicyActions::DEAD_MAN_LINK_TRIP;
    assert_eq!(
        (law.cancels(false), law.cancels(true), law.stop_mount),
        (true, false, false),
        "(an opening order is cancelled, a reduce-only stop or exit stays, no mount is stopped)"
    );
}

/// A stopped mount's refusal reads as every drain refusal does: its typed denial's word, then the rule.
#[test]
fn the_stopped_mounts_words_lead_with_its_denials_word() {
    let word = vike_model::RefusalOrderDenial::MountStopped.to_string();
    let words = RefusalExecutionRisk::MountStopped.to_string();
    assert!(words.starts_with(&format!("{word}: ")), "{words}");
}
