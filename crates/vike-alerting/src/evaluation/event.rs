//! `evaluation_event_rule`: fills, order rejects/denials and the journal's growth over one `AlertEvent`.

use vike_errors::ErrorCode;

use crate::delivery::{AlertError, FiredAlert};
use crate::rule::{AlertRule, RuleTrigger};

use super::gate::{filter_matches, maybe_fire};
use super::{AlertEvent, RuleState};

#[cfg(doc)]
use super::SnapshotFacts;

/// Evaluate an event-driven rule ([`RuleTrigger::Fill`] / [`OrderRejected`](RuleTrigger::OrderRejected))
/// against one [`AlertEvent`]. Returns `None` for any other trigger or a non-matching event.
///
/// ⚠ Takes [`AlertEvent`], NOT `vike_model::events::Event` — see [`SnapshotFacts`] for the whole
/// argument.
pub fn evaluation_event_rule(
    rule: &AlertRule,
    st: &mut RuleState,
    event: &AlertEvent<'_>,
    now_ms: i64,
) -> Option<FiredAlert> {
    match (&rule.trigger, event) {
        (
            RuleTrigger::Fill { venue, symbol },
            AlertEvent::Fill { venue: v, symbol: s, side, last_qty, last_price },
        ) => {
            if filter_matches(venue, v) && filter_matches(symbol, s) {
                maybe_fire(
                    rule,
                    st,
                    now_ms,
                    format!("fill {v} {s} side {side} qty {last_qty} @ {last_price}"),
                )
            } else {
                None
            }
        }
        (
            RuleTrigger::OrderRejected,
            AlertEvent::OrderRejected { order_client_id, venue, error },
        ) => refusal_alert(
            rule,
            st,
            now_ms,
            format!("order {order_client_id} on {venue} rejected"),
            *error,
        ),
        (RuleTrigger::OrderRejected, AlertEvent::OrderDenied { order_client_id, venue, error }) => {
            refusal_alert(
                rule,
                st,
                now_ms,
                format!("order {order_client_id} on {venue} denied"),
                *error,
            )
        }
        (
            RuleTrigger::OrderRejected,
            AlertEvent::CancelRefused { order_client_id, account, error },
        ) => refusal_alert(
            rule,
            st,
            now_ms,
            format!(
                "cancel of order {order_client_id} on {account} refused or unanswered: the order still rests"
            ),
            *error,
        ),
        (
            RuleTrigger::JournalGrowth,
            AlertEvent::JournalGrowth { total_bytes, segments, bytes_per_hour },
        ) => maybe_fire(
            rule,
            st,
            now_ms,
            format!(
                "journal at {:.1} MiB in {segments} segment(s), {}",
                mebibytes(*total_bytes),
                bytes_per_hour.map_or("its growth not measured yet".to_string(), |rate| format!(
                    "growing {:.1} MiB an hour",
                    mebibytes(rate)
                ))
            ),
        ),
        (RuleTrigger::JournalFenceHalt, AlertEvent::JournalFenceHalt { fault }) => {
            maybe_fire(rule, st, now_ms, format!("trading HALTED: {fault}"))
        }
        (RuleTrigger::JournalFenceHalt, AlertEvent::JournalFenceLifted { words }) => {
            maybe_fire(rule, st, now_ms, format!("trading RESUMED: {words}"))
        }
        (RuleTrigger::MountsHalted, AlertEvent::MountsHalted { words }) => {
            maybe_fire(rule, st, now_ms, (*words).to_string())
        }
        (
            RuleTrigger::MountSandbox { restarts },
            AlertEvent::MountSandbox { stopped, crashes, words },
        ) if *stopped || restarts.is_some_and(|limit| *crashes > limit) => {
            maybe_fire(rule, st, now_ms, (*words).to_string())
        }
        _ => None,
    }
}

/// An order refusal's alert: `head` is the body every sink but a webhook reads (an event carries no words,
/// SPEC_NO_TEXT §5, and this crate links no errors table to say its error); the event's typed `error`, when it
/// carried one, rides along as an [`AlertError`] for a webhook target to put into words at send.
fn refusal_alert(
    rule: &AlertRule,
    st: &mut RuleState,
    now_ms: i64,
    head: String,
    error: Option<&ErrorCode>,
) -> Option<FiredAlert> {
    let Some(code) = error else {
        return maybe_fire(rule, st, now_ms, head);
    };
    let mut fired = maybe_fire(rule, st, now_ms, head.clone())?;
    // its words kept now: the alert waits in a target's queue before its send renders it
    fired.error = Some(AlertError { head, code: vike_errors::KeptError::from(*code) });
    Some(fired)
}

fn mebibytes(bytes: u64) -> f64 {
    bytes as f64 / (1024.0 * 1024.0)
}
