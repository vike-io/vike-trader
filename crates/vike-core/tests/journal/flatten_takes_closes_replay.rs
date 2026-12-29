//! **A flatten takes the resting close that would reverse it, and a replay finds the same** (D6,
//! `crates/vike-core/src/runtime/cold/closes.rs`'s `take_resting_closes`). A long 2 on the sim venue with a PLAIN
//! sell stop of 2 armed under it: once the flatten closes the long, that stop would fire as an opening and leave the
//! account short 2. The operator's flatten disarms it before its leg goes; the take is journaled first (`OrderTakeClose`,
//! which is the disarm), the live exit `Snapshot` holds no arm, a crash restart's refold of the journal cut right after
//! the take holds none either, and the whole journal refolds to the live digest. When the venue then refuses the close,
//! the stop is armed again, and that is journaled too: the exit `Snapshot`, a crash restart and the refold all hold it.
//! Every crash point of the take restores nothing taken or everything taken.

use std::path::Path;

use vike_core::replay::{RestoreOutcome, RestoreReport, restore_for_boot};
use vike_core::{CoreConfig, CoreHandle, spawn_core};
use vike_execution::{Command, Ingest};
use vike_journal::JournalRecord;
use vike_model::events::{
    Event, FillEvent, OrderAccepted, OrderPartiallyFilled, OrderRejected, OrderSubmitted,
    PositionSide, TradeId,
};
use vike_model::{ConditionalIntent, OrderBracket, OrderIntent, OrderType, TradingState, Venue};

use crate::kit::engines::sim_engine;
use crate::kit::events::sim_bare_fill;
use crate::kit::handle::wait_for;
use crate::kit::journal::{
    copy_journal_files_once, counter_clock, journal_at, records, rewrite_journal,
};
use crate::scratch::Scratch;

/// The operator's flatten of the sim long, as its write-ahead record carries it.
fn is_flatten(r: &JournalRecord) -> bool {
    matches!(
        r,
        JournalRecord::Command {
            message: Ingest::Command(Command::Order(OrderIntent::Flatten { .. })),
            ..
        }
    )
}

/// The flatten's take: the plain stop's disarm.
fn is_disarm(r: &JournalRecord) -> bool {
    matches!(r, JournalRecord::OrderTakeClose { .. })
}

/// The flatten leg the operator's flatten sends, once the sim core has it out.
fn leg_out(handle: &CoreHandle) -> vike_model::orders::client_id::OrderIdKey {
    let snap = wait_for(handle, "the flatten's leg out, the stop disarmed", |s| {
        s.emulated_orders.is_empty()
            && s.orders.iter().any(|o| o.order_type == OrderType::Market && o.side == -1)
    });
    snap.orders
        .iter()
        .find(|o| o.order_type == OrderType::Market && o.side == -1)
        .expect("the leg")
        .order_client_id
}

/// The boot's restore of the first `upto` records of the journal at `dir`, written as a journal of their own at `cut`
/// (a crash right after the last of them), its refold's scratch under `root`.
fn restore_cut_under(dir: &Scratch, cut: &Scratch, upto: usize, root: &Path) -> RestoreReport {
    let mut recs = records(dir);
    recs.truncate(upto);
    rewrite_journal(cut, recs);
    restore_for_boot::<vike_order_sessions::OrderSessions>(
        Some(&journal_at(cut, 1 << 20, 1_000)),
        root,
        42,
        &[],
    )
    .expect("readable")
}

/// [`restore_cut_under`] a scratch root the refold can use: the refold restores.
fn restore_cut(dir: &Scratch, (cut, tmp): (&Scratch, &Scratch), upto: usize) -> RestoreReport {
    let restore = restore_cut_under(dir, cut, upto, tmp);
    assert_eq!(restore.outcome(), &RestoreOutcome::Full, "{:?}", restore.notes());
    restore
}

/// [`restore_cut_under`] a root that is a FILE, so the refold fails and the pure folds of the tail restore.
fn restore_cut_snap_only(
    dir: &Scratch,
    (cut, tmp): (&Scratch, &Scratch),
    upto: usize,
) -> RestoreReport {
    let file = tmp.join("not-a-dir");
    std::fs::write(&file, b"a file").unwrap();
    let restore = restore_cut_under(dir, cut, upto, &file);
    assert!(
        matches!(restore.outcome(), RestoreOutcome::SnapOnly { .. }),
        "{:?}",
        restore.outcome()
    );
    restore
}

/// The arms the last `Snapshot` of `recs` holds.
fn last_snapshot_arms(recs: &[JournalRecord]) -> usize {
    recs.iter()
        .rev()
        .find_map(|r| match r {
            JournalRecord::Snapshot { order_emulation_arms, .. } => {
                Some(order_emulation_arms.len())
            }
            _ => None,
        })
        .expect("the run wrote a Snapshot")
}

/// A journaled sim core on `dir`, a `Snapshot` every `snapshot_every` records.
fn journaled_core(dir: &Path, snapshot_every: u64) -> CoreHandle {
    let config = CoreConfig {
        seed_cash: 1_000.0,
        clock: counter_clock(),
        // a v1 session the boot switches off (decision 0270): the switch's `Snapshot` is the refold's base
        order_client_id_session: Some(("cafef00d".into(), 0)),
        order_client_id_switch: true,
        journal_fence_waits_out_stalls: true,
        journal: Some(journal_at(dir, 1 << 20, snapshot_every)),
        ..CoreConfig::default()
    };
    spawn_core(sim_engine(), config)
}

/// A journaled core on `dir` holding a long 2 on the sim venue with a plain sell stop of 2 under it, the operator's
/// flatten sent.
fn flattened_long_under_a_plain_stop(dir: &Path) -> CoreHandle {
    let handle = journaled_core(dir, 1_000);
    handle.event_sender().blocking_send(sim_bare_fill("t-long", 2.0, 100.0)).unwrap();
    handle.send_command(Command::Order(OrderIntent::ArmConditional(ConditionalIntent {
        venue: Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: -1,
        qty: 2.0,
        price: Some(84.0),
        trail: None,
        trigger_by: None,
        kind_terms: None,
        account: None,
    })));
    wait_for(&handle, "the long 2 and the plain stop under it", |s| {
        s.emulated_orders.len() == 1 && s.positions.iter().any(|p| p.size == 2.0)
    });
    handle.send_command(Command::Order(OrderIntent::Flatten {
        venue: Venue::Sim,
        symbol: "BTCUSDT".into(),
        account: None,
    }));
    handle
}

#[test]
fn a_flatten_disarms_the_plain_stop_that_would_reverse_it_live_and_after_a_refold() {
    let dir = Scratch::reserved("flatten-takes-closes");
    let crash = Scratch::reserved("flatten-takes-closes-crash");
    let tmp = Scratch::created("flatten-takes-closes-tmp");
    let handle = flattened_long_under_a_plain_stop(&dir);
    copy_journal_files_once(&dir, &crash, "the flatten's disarm", |recs| {
        recs.iter().position(is_flatten).is_some_and(|at| recs[at..].iter().any(is_disarm))
    });
    handle.shutdown_and_join();

    // live: the stop's disarm is journaled after the flatten, and the exit `Snapshot` holds no arm
    let recs = records(&dir);
    let flatten = recs.iter().position(is_flatten).expect("the flatten is journaled");
    assert!(recs[flatten..].iter().any(is_disarm), "the flatten disarmed the plain stop: {recs:?}");
    assert_eq!(last_snapshot_arms(&recs), 0, "no stop is left to open a short");

    // after a refold of the crash copy (its tail holds the disarm): no stop comes back
    let restore = restore_for_boot::<vike_order_sessions::OrderSessions>(
        Some(&journal_at(&crash, 1 << 20, 1_000)),
        &tmp,
        42,
        &[],
    )
    .expect("readable");
    assert_eq!(restore.outcome(), &RestoreOutcome::Full, "{:?}", restore.notes());
    assert!(restore.conditionals().is_empty(), "{:?}", restore.conditionals());
    vike_core::replay::replay_offline::<vike_order_sessions::OrderSessions>(&dir)
        .expect("the refold reaches the live digest");
}

/// **The close the venue refuses gives the stop back** (`cold/closes.rs`'s `settle_takes`): the long still
/// stands, so the plain stop is armed again under its own id, and its `OrderEmulationArmed` record is what a restart
/// and the refold find it by.
#[test]
fn a_refused_flatten_arms_the_plain_stop_again_live_and_after_a_refold() {
    let dir = Scratch::reserved("flatten-takes-closes-back");
    let crash = Scratch::reserved("flatten-takes-closes-back-crash");
    let tmp = Scratch::created("flatten-takes-closes-back-tmp");
    let handle = flattened_long_under_a_plain_stop(&dir);
    let leg = leg_out(&handle);
    let events = handle.event_sender();
    events
        .blocking_send(Event::OrderSubmitted(OrderSubmitted { order_client_id: leg, timestamp: 0 }))
        .unwrap();
    events
        .blocking_send(Event::OrderRejected(OrderRejected {
            cause: None,
            order_client_id: leg,
            timestamp: 0,
            error: None,
        }))
        .unwrap();
    wait_for(&handle, "the stop armed again", |s| s.emulated_orders.len() == 1);
    let armed = |r: &JournalRecord| matches!(r, JournalRecord::OrderEmulationArmed { .. });
    copy_journal_files_once(&dir, &crash, "the stop armed again", |recs| {
        recs.iter().position(is_disarm).is_some_and(|at| recs[at..].iter().any(armed))
    });
    handle.shutdown_and_join();

    let recs = records(&dir);
    let disarm = recs.iter().position(is_disarm).expect("the flatten disarmed the stop");
    assert!(recs[disarm..].iter().any(armed), "the stop is armed again, journaled: {recs:?}");
    assert_eq!(last_snapshot_arms(&recs), 1, "the exit Snapshot holds the stop");
    let restore = restore_for_boot::<vike_order_sessions::OrderSessions>(
        Some(&journal_at(&crash, 1 << 20, 1_000)),
        &tmp,
        42,
        &[],
    )
    .expect("readable");
    assert_eq!(restore.outcome(), &RestoreOutcome::Full, "{:?}", restore.notes());
    assert_eq!(
        restore.conditionals().len(),
        1,
        "a restart finds the stop: {:?}",
        restore.conditionals()
    );
    vike_core::replay::replay_offline::<vike_order_sessions::OrderSessions>(&dir)
        .expect("the refold reaches the live digest");
}

/// **Every crash point restores nothing taken or everything taken** (the take's record goes down before any of it,
/// `cold/closes.rs`'s module doc). The live journal of an unanswered flatten, cut as a crash leaves it:
/// - right BEFORE the `OrderTakeClose`: the stop is still armed and nothing is taken;
/// - right AFTER it: the stop is gone and the take is restored with it, its leg not minted (`None`), by the refold and
///   by the pure folds of a `SnapOnly` restore alike; a core booted from there settles the take at its first boundary
///   and arms the stop again on the long that still stands;
/// - right after the leg's `MintedSubmit`: the take is restored bound to that leg, which keeps it;
/// - at the exit `Snapshot`: the take is in it, bound to its leg, and a boot from that `Snapshot` alone restores it.
#[test]
fn every_crash_point_of_a_flatten_restores_nothing_taken_or_everything() {
    let dir = Scratch::reserved("flatten-takes-closes-cuts");
    let handle = flattened_long_under_a_plain_stop(&dir);
    let leg = leg_out(&handle);
    handle.shutdown_and_join();
    let recs = records(&dir);
    let take = recs.iter().position(is_disarm).expect("the take is journaled");
    let minted = take
        + recs[take..]
            .iter()
            .position(|r| matches!(r, JournalRecord::MintedSubmit { .. }))
            .expect("the leg is minted after its take");
    let exit = recs.iter().rev().find_map(|r| match r {
        JournalRecord::Snapshot { takes, .. } => Some(takes.clone()),
        _ => None,
    });
    let exit = exit.expect("the exit Snapshot");
    assert!(
        exit.len() == 1 && exit[0].order == Some(leg),
        "the exit Snapshot holds the take: {exit:?}"
    );

    let (cut, tmp) =
        (Scratch::reserved("flatten-cut-before"), Scratch::created("flatten-cut-before-tmp"));
    let before = restore_cut(&dir, (&cut, &tmp), take);
    assert_eq!(before.conditionals().len(), 1, "nothing taken: {:?}", before.conditionals());
    assert!(before.takes().is_empty(), "{:?}", before.takes());

    let (cut, tmp) =
        (Scratch::reserved("flatten-cut-after"), Scratch::created("flatten-cut-after-tmp"));
    let after = restore_cut(&dir, (&cut, &tmp), take + 1);
    assert!(after.conditionals().is_empty(), "the stop is taken: {:?}", after.conditionals());
    let taken = after.takes();
    assert!(
        taken.len() == 1 && taken[0].order.is_none() && taken[0].arms.len() == 1,
        "the take is restored with the stop, no leg: {taken:?}"
    );
    let (cut, tmp) = (
        Scratch::reserved("flatten-cut-after-snap"),
        Scratch::created("flatten-cut-after-snap-tmp"),
    );
    let pure = restore_cut_snap_only(&dir, (&cut, &tmp), take + 1);
    assert!(pure.conditionals().is_empty(), "the pure fold disarms it: {:?}", pure.conditionals());
    let taken = pure.takes();
    assert!(
        taken.len() == 1 && taken[0].order.is_none() && taken[0].arms.len() == 1,
        "the pure folds restore the take too: {taken:?}"
    );

    let (cut, tmp) =
        (Scratch::reserved("flatten-cut-minted"), Scratch::created("flatten-cut-minted-tmp"));
    let bound = restore_cut(&dir, (&cut, &tmp), minted + 1);
    assert!(bound.conditionals().is_empty(), "{:?}", bound.conditionals());
    let taken = bound.takes();
    assert!(taken.len() == 1 && taken[0].order == Some(leg), "bound to its leg: {taken:?}");

    // a boot of the whole journal: its base is the exit `Snapshot`, and no tail record holds the take
    let tmp = Scratch::created("flatten-cut-exit-tmp");
    let booted = restore_for_boot::<vike_order_sessions::OrderSessions>(
        Some(&journal_at(&dir, 1 << 20, 1_000)),
        &tmp,
        42,
        &[],
    )
    .expect("readable");
    assert_eq!(booted.outcome(), &RestoreOutcome::Full, "{:?}", booted.notes());
    let taken = booted.takes();
    assert!(
        taken.len() == 1 && taken[0].order == Some(leg) && taken[0].arms.len() == 1,
        "the Snapshot's take restores: {taken:?}"
    );

    // a core booted right after the take: its close never went, so the stop comes back on the long
    let mut config =
        CoreConfig { seed_cash: 1_000.0, clock: counter_clock(), ..CoreConfig::default() };
    after.apply_to(&mut config);
    let handle = spawn_core(sim_engine(), config);
    handle.send_command(Command::SetTradingState(TradingState::Active));
    wait_for(&handle, "the stop armed again by the restored take", |s| {
        s.emulated_orders.len() == 1
    });
    handle.shutdown_and_join();
}

/// A journaled core on `dir`, a `Snapshot` at every boundary, whose bracket on the sim venue (a buy of 2 at 100, its
/// stop-loss and take-profit sells held for the whole 2) has its entry part-filled 1, the operator's flatten of that
/// long 1 sent.
fn flattened_part_filled_bracket(dir: &Path) -> CoreHandle {
    let handle = journaled_core(dir, 1);
    handle.send_command(Command::Order(OrderIntent::Bracket(Box::new(OrderBracket {
        venue: Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 2.0,
        entry_price: Some(100.0),
        stop_loss: 95.0,
        take_profit: 110.0,
        account: None,
        order_client_id: None,
    }))));
    let snap = wait_for(&handle, "the bracket's entry out", |s| {
        s.orders.iter().any(|o| o.order_type == OrderType::Limit && o.side == 1)
    });
    let entry = snap.orders.iter().find(|o| o.side == 1).expect("the entry").order_client_id;
    let fill = FillEvent {
        trade_id: TradeId::new("t-entry").expect("non-empty"),
        order_client_id: entry,
        venue: Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        last_qty: 1.0,
        last_price: 100.0,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: "maker".into(),
        timestamp: 1,
        mark_price: Some(100.0),
        position_side: PositionSide::Both,
    };
    let events = handle.event_sender();
    for event in [
        Event::OrderSubmitted(OrderSubmitted { order_client_id: entry, timestamp: 1 }),
        Event::OrderAccepted(OrderAccepted {
            order_client_id: entry,
            venue_order_id: Some("v-entry".to_owned().into()),
            timestamp: 1,
        }),
        Event::Fill(fill.clone()),
        Event::OrderPartiallyFilled(OrderPartiallyFilled {
            order_client_id: entry,
            fill,
            timestamp: 1,
        }),
    ] {
        events.blocking_send(event).unwrap();
    }
    wait_for(&handle, "the long 1 of the part-filled entry", |s| {
        s.positions.iter().any(|p| p.size == 1.0)
    });
    handle.send_command(Command::Order(OrderIntent::Flatten {
        venue: Venue::Sim,
        symbol: "BTCUSDT".into(),
        account: None,
    }));
    handle
}

/// **The held exits a flatten drops stay dropped after a restart** (`cold/closes.rs`'s `take_resting_closes`,
/// `OrderTakeClose::ended`): the take's record is their end, so the refold re-applies it (a journaled cancel of each), and
/// a `SnapOnly` restore's pure folds read the record's `ended` keys as terminal. The `Snapshot` right before the take
/// holds both exits, and neither the refold nor the pure folds of the journal cut right after it brings one back.
#[test]
fn a_flattens_dropped_held_exits_stay_dropped_through_the_refold_and_the_pure_folds() {
    let dir = Scratch::reserved("flatten-drops-exits");
    let handle = flattened_part_filled_bracket(&dir);
    leg_out(&handle);
    handle.shutdown_and_join();
    let recs = records(&dir);
    let take = recs.iter().position(
        |r| matches!(r, JournalRecord::OrderTakeClose { take, .. } if take.ended.len() == 2),
    );
    let take = take.expect("the take dropped both held exits");
    let held_in = |r: &JournalRecord| match r {
        JournalRecord::Snapshot { contingencies, .. } => {
            Some(contingencies.iter().filter(|c| !c.active).count())
        }
        _ => None,
    };
    let base = recs[..take].iter().rev().find_map(held_in);
    assert_eq!(base, Some(2), "PREMISE: the Snapshot before the take holds both exits");
    vike_core::replay::replay_offline::<vike_order_sessions::OrderSessions>(&dir)
        .expect("the refold reaches the live digest");

    let held = |r: &RestoreReport| r.contingencies().iter().filter(|c| !c.active).count();
    let (cut, tmp) =
        (Scratch::reserved("flatten-drops-exits-cut"), Scratch::created("flatten-drops-exits-tmp"));
    assert_eq!(held(&restore_cut(&dir, (&cut, &tmp), take + 1)), 0, "the refold ends both");
    let (cut, tmp) = (
        Scratch::reserved("flatten-drops-exits-snap"),
        Scratch::created("flatten-drops-exits-snap-tmp"),
    );
    let pure = restore_cut_snap_only(&dir, (&cut, &tmp), take + 1);
    assert_eq!(held(&pure), 0, "the pure folds end both");
}
