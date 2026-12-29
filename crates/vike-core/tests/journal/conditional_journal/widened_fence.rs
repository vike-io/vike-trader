//! Emulator PR-6, the widened fence: books, the ratchet exclusion, the counter fence, mark lanes.

use std::path::Path;

use vike_core::replay::{replay_offline, restore_from_journal};
use vike_core::spawn_core;
use vike_execution::Command;
use vike_journal::JournalRecord;
use vike_model::{ConditionalIntent, OrderIntent};

use super::support::{core_config, unique_dir};
use crate::kit::engines::sim_engine;
use crate::kit::events::{sim_bare_fill, sim_quote};
use crate::kit::journal::{records, rewrite_journal};

// ---------------------------------------------------------------------------------------------
// Emulator PR-6 — the WIDENED fence (the epic closer).
//
// Every PR above widened what REPLAYS; none widened what is CHECKED. `replay_offline` fenced
// exactly one thing — `state_hash(&engines)` — while `restore_from_journal` hands a restart three
// more values nothing looked at: the resting books PR-3 made restorable, and the `order_client_id_sequence`/
// `arm_sequence` counters. The tests below are the two halves of closing that: a NEGATIVE control
// proving a book divergence used to slip through a green fence, and a POSITIVE one proving the
// single documented exclusion (a trailing arm's ratcheted extreme) is a scalpel, not a hole.
// ---------------------------------------------------------------------------------------------

/// A real session that arms a fixed stop and then DISARMS it, ending with the book empty.
fn build_armed_then_disarmed_journal(dir: &Path) {
    let handle = spawn_core(sim_engine(), core_config(dir));
    let sender = handle.event_sender();
    for t in ["t0", "t1", "t2", "t3"] {
        sender.blocking_send(sim_bare_fill(t, 1.0, 100.0)).unwrap();
    }
    // 4th record -> cadence Snapshot == the replay BASE (books still empty here)
    handle.send_command(Command::Order(OrderIntent::ArmConditional(ConditionalIntent {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: -1,
        qty: 1.0,
        price: Some(95.0),
        trail: None,
        trigger_by: None,
        kind_terms: None,
        account: None,
    })));
    handle.send_command(Command::Order(OrderIntent::DisarmConditional {
        arm_id: vike_order_sessions::test_support::key("cafef00da0"),
    }));
    handle.shutdown_and_join();
}

/// THE PR-6 gate, negative half: a divergence in the RESTORED BOOKS that the engine `state_hash`
/// cannot see is now caught. Strip the `OrderEmulationDisarmed` record (the pre-PR-2 hole, and the
/// exact shape a `fold_conditionals` bug would produce) and the restore resurrects an arm the live
/// session had consumed — a restart would re-arm a stop the operator explicitly cancelled.
///
/// The disarm moves NO engine state (it mutates the core's book, not the OMS), so `state_hash` is
/// bit-identical either way: before this PR the doctored journal replayed GREEN. The assertion is
/// deliberately on the `conditionals` FIELD, not merely on `is_err()`, so a future change that
/// starts failing this journal for some unrelated reason cannot silently pass as coverage.
#[test]
fn the_book_fence_catches_a_resurrected_arm() {
    let src = unique_dir("pr6-books-src");
    build_armed_then_disarmed_journal(&src);
    let recs = records(&src);
    assert!(
        recs.iter().any(|r| matches!(r, JournalRecord::OrderEmulationDisarmed { .. })),
        "precondition: the session really disarmed"
    );
    replay_offline::<vike_order_sessions::OrderSessions>(&src)
        .expect("the intact session passes every fence");

    // The control: the SAME journal minus the disarm record. The `Command` carrying the
    // `DisarmConditional` intent stays (the fold answers membership from records, by design), so
    // the ONLY difference is the record whose absence the fence must catch.
    let doctored = unique_dir("pr6-books-doctored");
    rewrite_journal(
        &doctored,
        recs.into_iter()
            .filter(|r| !matches!(r, JournalRecord::OrderEmulationDisarmed { .. }))
            .collect(),
    );

    match replay_offline::<vike_order_sessions::OrderSessions>(&doctored) {
        Err(vike_core::replay::JournalReplayError::RestoreMismatch { field, .. }) => {
            assert_eq!(field, "order_emulation_arms", "the BOOK fence is what rejected it");
        }
        other => panic!(
            "a resurrected arm must fail the widened fence (it passed the engine hash fence \
             before PR-6), got {other:?}"
        ),
    }
    let _ = std::fs::remove_dir_all(&src);
    let _ = std::fs::remove_dir_all(&doctored);
}

/// THE PR-6 gate, positive half: the one documented exclusion is load-bearing. A trailing arm's
/// `extreme` ratchets on non-journaled market data, so the reproduced book carries the
/// `OrderEmulationArmed` SEED where the live exit `Snapshot` carries the RATCHETED value — a real,
/// expected, safe-direction difference. `conditionals_hash` clears the field, so the session
/// replays green; a fence that hashed the extreme would reject this perfectly valid journal.
///
/// The test asserts the two values genuinely DIFFER first, so it cannot degenerate into proving
/// nothing once the scenario stops ratcheting.
#[test]
fn the_ratcheted_extreme_is_a_documented_exclusion_not_a_hole() {
    let dir = unique_dir("pr6-extreme");
    let handle = spawn_core(sim_engine(), core_config(&dir));
    let sender = handle.event_sender();
    for t in ["t0", "t1", "t2", "t3"] {
        sender.blocking_send(sim_bare_fill(t, 1.0, 100.0)).unwrap();
    }
    handle.tick_sender().quote(sim_quote(100.0, 5)).unwrap(); // the mark the arm seeds from
    handle.send_command(Command::Order(OrderIntent::ArmConditional(ConditionalIntent {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: -1,
        qty: 1.0,
        price: None,
        trail: Some(5.0),
        trigger_by: None,
        kind_terms: None,
        account: None,
    })));
    handle.tick_sender().quote(sim_quote(110.0, 6)).unwrap(); // ratchets the extreme 100 -> 110
    handle.shutdown_and_join();

    let recs = records(&dir);
    let seeded = recs
        .iter()
        .find_map(|r| match r {
            JournalRecord::OrderEmulationArmed { resolved, .. } => resolved.extreme,
            _ => None,
        })
        .expect("the arm recorded its mark-seeded extreme");
    let recorded = recs
        .iter()
        .rev()
        .find_map(|r| match r {
            JournalRecord::Snapshot { order_emulation_arms: conditionals, .. } => {
                conditionals.first().and_then(|c| {
                    c.terms.extreme.map(|e| {
                        (
                            e,
                            vike_core::replay::conditionals_hash(
                                conditionals,
                                &vike_order_sessions::test_support::table(),
                            ),
                        )
                    })
                })
            }
            _ => None,
        })
        .expect("the exit Snapshot captured the still-armed trailing stop");
    assert_eq!(seeded, 100.0, "the ARM record holds the seed");
    assert_eq!(recorded.0, 110.0, "the exit Snapshot holds the RATCHETED extreme");

    // The reproduced book carries the seed, the recorded one the ratchet — same hash regardless.
    let reproduced = restore_from_journal(&dir, &vike_order_sessions::test_support::table())
        .unwrap()
        .expect("a Snapshot exists");
    assert_eq!(reproduced.order_emulation_arms.len(), 1, "the trailing arm is restored");
    assert_eq!(
        vike_core::replay::conditionals_hash(
            &reproduced.order_emulation_arms,
            &vike_order_sessions::test_support::table()
        ),
        recorded.1,
        "the ratcheted extreme is excluded, so the reproduced book hashes equal to the recorded one"
    );
    replay_offline::<vike_order_sessions::OrderSessions>(&dir)
        .expect("a ratcheting trailing arm must not fail the widened fence");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The counter half of the widened fence, end to end: rewind nothing, but claim in the exit `Snapshot`
/// that the live session had spent MORE arm ids than the replay reproduces. That is precisely the
/// #460 bug class (a restored counter below the ids already spent re-mints a DISARM KEY), and
/// before PR-6 `replay_offline` never compared the two at all.
#[test]
fn the_counter_fence_catches_a_reproduced_arm_sequence_below_the_recorded_one() {
    let src = unique_dir("pr6-armseq-src");
    build_armed_then_disarmed_journal(&src);
    replay_offline::<vike_order_sessions::OrderSessions>(&src)
        .expect("the intact session passes every fence");

    let mut recs = records(&src);
    let last_snap = recs
        .iter()
        .rposition(|r| matches!(r, JournalRecord::Snapshot { .. }))
        .expect("a clean shutdown always writes an exit Snapshot");
    if let JournalRecord::Snapshot { arm_sequence: arm_sequence_value, .. } = &mut recs[last_snap] {
        *arm_sequence_value = Some(arm_sequence_value.unwrap_or(0) + 1_000); // ids the replay cannot account for
    }
    let doctored = unique_dir("pr6-armseq-doctored");
    rewrite_journal(&doctored, recs);

    match replay_offline::<vike_order_sessions::OrderSessions>(&doctored) {
        Err(vike_core::replay::JournalReplayError::RestoreMismatch { field, expected, got }) => {
            assert_eq!(field, "arm_sequence", "the COUNTER fence is what rejected it");
            assert!(got < expected, "and it rejected for the undercount direction");
        }
        other => {
            panic!("a reproduced arm_sequence below the recorded one must be rejected: {other:?}")
        }
    }
    let _ = std::fs::remove_dir_all(&src);
    let _ = std::fs::remove_dir_all(&doctored);
}

/// The MARK-lane arm (w2 `trigger_by`): a `Some(Mark)` arm must ignore the LAST lane entirely and
/// fire only off a mark tick — and the resulting session must still replay to a bit-identical
/// `state_hash`. This is the scenario the whole field exists for: last=99, mark=94, SL=95 fires on
/// a mark-triggering venue (hyperliquid) and on no last-triggering one.
///
/// Both halves matter, and the two lanes deliberately cross at DIFFERENT prices so the recorded
/// `trigger_price` NAMES the lane that fired: the LAST quote at 90 crosses the 95 stop and must not
/// fire it (a leak there would record 90), and the later MARK tick at 94 must (recording 94). A
/// fire COUNT alone could not tell the two apart — either lane leaking still yields exactly one
/// fire, since the first crossing consumes the arm.
#[test]
fn a_mark_lane_arm_ignores_last_fires_on_mark_and_replays_deterministically() {
    let dir = unique_dir("mark-lane-fire");
    let handle = spawn_core(sim_engine(), core_config(&dir));
    let sender = handle.event_sender();
    sender.blocking_send(sim_bare_fill("t0", 1.0, 100.0)).unwrap();
    sender.blocking_send(sim_bare_fill("t1", 1.0, 100.0)).unwrap();
    sender.blocking_send(sim_bare_fill("t2", 1.0, 100.0)).unwrap();
    sender.blocking_send(sim_bare_fill("t3", 1.0, 100.0)).unwrap(); // 4th record -> cadence Snapshot (BASE)

    handle.send_command(Command::Order(OrderIntent::ArmConditional(ConditionalIntent {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: -1,
        qty: 1.0,
        price: Some(95.0),
        trail: None,
        trigger_by: Some(vike_model::TriggerBy::Mark),
        kind_terms: None,
        account: None,
    })));
    // a LAST print DEEP through the stop: the Mark arm must rest through it (a leak records 90)
    handle.tick_sender().quote(sim_quote(90.0, 5)).unwrap();
    // …and the MARK tick at 94 is what fires it (recording 94)
    handle.market_sender().publish(vike_execution::MarketTick {
        key: vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        price: 94.0,
        timestamp: 6,
    });
    handle.shutdown_and_join();

    let recs = records(&dir);
    let armed: Vec<_> = recs
        .iter()
        .filter_map(|r| match r {
            JournalRecord::OrderEmulationArmed { resolved, .. } => Some(resolved),
            _ => None,
        })
        .collect();
    assert_eq!(armed.len(), 1);
    assert_eq!(
        armed[0].trigger_by,
        Some(vike_model::TriggerBy::Mark),
        "the requested source rides the ARM record, so a restore re-arms on the same lane"
    );
    let fired: Vec<f64> = recs
        .iter()
        .filter_map(|r| match r {
            JournalRecord::OrderEmulationFire { trigger_price: trigger_px, .. } => {
                Some(*trigger_px)
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        fired,
        vec![94.0],
        "fired exactly once, at the MARK price — 90.0 here would mean the LAST lane leaked"
    );

    replay_offline::<vike_order_sessions::OrderSessions>(&dir)
        .expect("a mark-fired session must replay deterministically");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The inert-default fence: a `None` (default) arm behaves EXACTLY as it did before `trigger_by`
/// existed — it fires off the LAST lane and a mark tick at the same crossing price never triggers
/// it. Pins that the mark lane added no firing surface to a source-less arm.
#[test]
fn a_default_arm_still_fires_on_last_and_never_on_mark() {
    let dir = unique_dir("default-lane-fire");
    let handle = spawn_core(sim_engine(), core_config(&dir));
    let sender = handle.event_sender();
    sender.blocking_send(sim_bare_fill("t0", 1.0, 100.0)).unwrap();
    sender.blocking_send(sim_bare_fill("t1", 1.0, 100.0)).unwrap();
    sender.blocking_send(sim_bare_fill("t2", 1.0, 100.0)).unwrap();
    sender.blocking_send(sim_bare_fill("t3", 1.0, 100.0)).unwrap();

    handle.send_command(Command::Order(OrderIntent::ArmConditional(ConditionalIntent {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: -1,
        qty: 1.0,
        price: Some(95.0),
        trail: None,
        trigger_by: None,
        kind_terms: None,
        account: None,
    })));
    // a MARK tick DEEP through the stop: a default (Last) arm must rest through it (leak = 90)
    handle.market_sender().publish(vike_execution::MarketTick {
        key: vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        price: 90.0,
        timestamp: 5,
    });
    // …the LAST quote at 94 is what fires it, exactly as before the field existed
    handle.tick_sender().quote(sim_quote(94.0, 6)).unwrap();
    handle.shutdown_and_join();

    let recs = records(&dir);
    let armed: Vec<_> = recs
        .iter()
        .filter_map(|r| match r {
            JournalRecord::OrderEmulationArmed { resolved, .. } => Some(resolved),
            _ => None,
        })
        .collect();
    assert_eq!(armed[0].trigger_by, None, "no source requested — the record stays bare");
    let fired: Vec<f64> = recs
        .iter()
        .filter_map(|r| match r {
            JournalRecord::OrderEmulationFire { trigger_price: trigger_px, .. } => {
                Some(*trigger_px)
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        fired,
        vec![94.0],
        "fired exactly once, at the LAST price — 90.0 here would mean the MARK lane leaked \
         into a source-less arm"
    );

    replay_offline::<vike_order_sessions::OrderSessions>(&dir)
        .expect("the default path replays exactly as it always did");
    let _ = std::fs::remove_dir_all(&dir);
}

/// An `Index` arm is REFUSED at apply time (the core has no index lane), so no arm and no
/// `OrderEmulationArmed` record exist — and the session still replays. Never armed inert, never
/// evaluated off a substituted series.
#[test]
fn an_index_arm_is_refused_and_journals_no_arm() {
    let dir = unique_dir("index-refused");
    let handle = spawn_core(sim_engine(), core_config(&dir));
    handle.tick_sender().quote(sim_quote(100.0, 1)).unwrap();
    handle.send_command(Command::Order(OrderIntent::ArmConditional(ConditionalIntent {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: -1,
        qty: 1.0,
        price: Some(95.0),
        trail: None,
        trigger_by: Some(vike_model::TriggerBy::Index),
        kind_terms: None,
        account: None,
    })));
    // a crossing print on BOTH lanes: a refused arm can fire on neither
    handle.tick_sender().quote(sim_quote(94.0, 2)).unwrap();
    handle.market_sender().publish(vike_execution::MarketTick {
        key: vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        price: 94.0,
        timestamp: 3,
    });
    handle.shutdown_and_join();

    let recs = records(&dir);
    assert!(
        !recs.iter().any(|r| matches!(r, JournalRecord::OrderEmulationArmed { .. })),
        "the Index request was refused before minting an id — nothing was armed"
    );
    assert!(
        !recs.iter().any(|r| matches!(r, JournalRecord::OrderEmulationFire { .. })),
        "and nothing fired on either lane"
    );
    replay_offline::<vike_order_sessions::OrderSessions>(&dir)
        .expect("a refused arm leaves a replayable session");
    let _ = std::fs::remove_dir_all(&dir);
}
