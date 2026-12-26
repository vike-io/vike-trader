//! `replay_tail`'s disarms (decision 0207's amendment of 2026-11-26): an arm leaves the replay core's book where it
//! left the live one. A FIRE spent it before its release, so the fire replays as a `DisarmConditional` of the arm and
//! then its release; a disarm the live core decided itself (the sweep's clear, a fire dropped for want of a position)
//! journals only an `OrderEmulationDisarmed`, which replays as a `DisarmConditional`. A record at or before the base
//! is the base's and replays nothing. An operator's order is stamped at its record's stamp, as the live core stamped
//! it (`CoreThread::enter_operator_order`); a strategy's keeps the stamp its builder wrote.

use super::*;
use vike_execution::Command;
use vike_model::OrderIntent;
use vike_model::orders::client_id::OrderIdKey;
use vike_model::test_support::key;

fn disarm_of(item: &TailItem) -> Option<(u64, i64, OrderIdKey)> {
    match item {
        TailItem::Msg(
            sequence,
            now_ms,
            Ingest::Command(Command::Order(OrderIntent::DisarmConditional { arm_id })),
        ) => Some((*sequence, *now_ms, *arm_id)),
        _ => None,
    }
}

fn submit_of(item: &TailItem) -> Option<u64> {
    match item {
        TailItem::Msg(sequence, _, Ingest::Command(Command::Order(OrderIntent::Submit(_)))) => {
            Some(*sequence)
        }
        _ => None,
    }
}

/// ⚠ KILL PROOF: drop either `tail.push(.. disarm(arm_id))` of the fire or the `OrderEmulationDisarmed` arm, and the
/// replay core keeps an arm the live one had freed.
#[test]
fn a_fire_and_a_disarm_the_core_decided_free_the_arm_in_the_replay_core() {
    let records = vec![
        // the base's own: replays nothing
        JournalRecord::OrderEmulationDisarmed {
            sequence: 0,
            now_ms: 0,
            arm_id: vike_model::test_support::key("pre"),
        },
        JournalRecord::OrderEmulationFire {
            sequence: 1,
            now_ms: 10,
            arm_id: vike_model::test_support::key("a0"),
            trigger_price: 94.0,
            request: vike_model::OrderRequest::default(),
            route_key: None,
        },
        // the sweep's clear of another arm
        JournalRecord::OrderEmulationDisarmed {
            sequence: 2,
            now_ms: 20,
            arm_id: vike_model::test_support::key("a1"),
        },
    ];
    let tail = replay_tail(
        records,
        0,
        ("cafef00d", None),
        None,
        (&[], &Default::default()),
        &vike_model::test_support::table(),
    )
    .expect("a plain base");

    assert_eq!(tail.len(), 3, "a disarm and a release for the fire, a disarm for the clear");
    assert_eq!(disarm_of(&tail[0]), Some((1, 10, key("a0"))), "the fire's arm first, at its stamp");
    assert_eq!(submit_of(&tail[1]), Some(1), "…then its release");
    assert_eq!(disarm_of(&tail[2]), Some((2, 20, key("a1"))), "the clear the core decided itself");
}

/// ⚠ KILL PROOF: drop the `Command` arm's stamp and the replay core, which stamps nothing, places the operator's order
/// at its sender's seconds; stamp every re-applied order there and the fire's loses its builder's stamp.
#[test]
fn an_operators_journaled_order_is_stamped_at_its_record_and_a_fires_keeps_its_own() {
    let sent = vike_model::OrderRequest { timestamp: 1_700, ..Default::default() };
    let fired = vike_model::OrderRequest { timestamp: 10, ..Default::default() };
    let records = vec![
        // the base's own: replays nothing
        JournalRecord::OrderEmulationDisarmed { sequence: 0, now_ms: 0, arm_id: key("pre") },
        JournalRecord::Command {
            sequence: 1,
            now_ms: 20_000,
            message: Ingest::Command(Command::Order(OrderIntent::Submit(Box::new(sent)))),
        },
        JournalRecord::OrderEmulationFire {
            sequence: 2,
            now_ms: 30_000,
            arm_id: key("a0"),
            trigger_price: 94.0,
            request: fired,
            route_key: None,
        },
    ];
    let tail = replay_tail(
        records,
        0,
        ("cafef00d", None),
        None,
        (&[], &Default::default()),
        &vike_model::test_support::table(),
    )
    .expect("a plain base");

    let stamps: Vec<(u64, i64)> = tail
        .iter()
        .filter_map(|item| match item {
            TailItem::Msg(
                sequence,
                _,
                Ingest::Command(Command::Order(OrderIntent::Submit(req))),
            ) => Some((*sequence, req.timestamp)),
            _ => None,
        })
        .collect();
    assert_eq!(stamps, [(1, 20_000), (2, 10)], "the operator's at its record, the fire's its own");
}
