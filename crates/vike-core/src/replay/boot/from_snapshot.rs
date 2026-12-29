//! A restore from the latest `Snapshot` (an intact or a torn read): the refold of its tail first, the pure folds when it cannot run.

use vike_journal::fold::tail::{
    live_contingencies, live_emulated, live_held_releases, live_modifies, live_rebalances,
    takes_after,
};

use super::*;

/// An intact read: restore from the latest `Snapshot`, or Fresh when there is none. `words`: the error words the read
/// kept ([`JournalTailWords`]).
pub(super) fn intact<S: OrderSessionsJournal + OrderSessionsNew>(
    dir: &Path,
    (records, words): (Vec<JournalRecord>, &JournalTailWords),
    scratch_root: &Path,
    now_ms: i64,
    past_sessions: &[(String, u64)],
    sessions: &Arc<S>,
) -> RestoreReport {
    let Some(base_index) = latest_snap(&records) else {
        let why = if records.is_empty() {
            "the journal is empty"
        } else {
            "the journal holds records but no checkpoint to restore from"
        };
        let mut br = RestoreReport::fresh(dir, why);
        br.recent_order_client_ids = boot_memory(None, &tail_facts(&records), now_ms, sessions);
        return br;
    };
    restore_from(dir, (records, words), base_index, scratch_root, (now_ms, past_sessions), sessions)
}

/// A torn LAST segment: keep a copy of it, then restore the readable prefix.
pub(super) fn torn<S: OrderSessionsJournal + OrderSessionsNew>(
    dir: &Path,
    (records, words): (Vec<JournalRecord>, &JournalTailWords),
    halt: &JournalReadHalt,
    scratch_root: &Path,
    stamp: &str,
    (now_ms, past_sessions): (i64, &[(String, u64)]),
    sessions: &Arc<S>,
) -> RestoreReport {
    let kept = Journal::preserve_torn_segment(dir, halt, stamp, TORN_COPIES_KEPT);
    let evidence = match &kept {
        Ok(p) => NoteCoreJournalEvidence::Kept { path: p.display().to_string() },
        Err(e) => NoteCoreJournalEvidence::NotKept { error: e.to_string() },
    };
    let mut br = match latest_snap(&records) {
        Some(i) => {
            restore_from(dir, (records, words), i, scratch_root, (now_ms, past_sessions), sessions)
        }
        None => RestoreReport {
            recent_order_client_ids: boot_memory(None, &tail_facts(&records), now_ms, sessions),
            ..RestoreReport::fresh(dir, "no readable checkpoint")
        },
    };
    let refolded = br.outcome == RestoreOutcome::Full;
    let (offset, segment, cause) =
        (halt.offset, halt.segment.display().to_string(), halt.cause.note());
    let torn = match br.report.snap_sequence {
        Some(seq) => NoteCoreJournalRestore::TailTorn { seq, offset, segment, cause, evidence },
        None => NoteCoreJournalRestore::TailTornNothing { offset, segment, cause, evidence },
    };
    br.report.notes.insert(0, torn);
    if let RestoreOutcome::SnapOnly { why } = &br.outcome {
        br.report.notes.push(NoteCoreJournalRestore::SnapOnly { why: why.clone() });
    }
    br.outcome = RestoreOutcome::TornTail { cause: halt.cause, kept_evidence: kept.ok(), refolded };
    br
}

/// The index of the latest `Snapshot` (a single-variant lookup).
pub(super) fn latest_snap(records: &[JournalRecord]) -> Option<usize> {
    records.iter().rposition(|r| matches!(r, JournalRecord::Snapshot { .. }))
}

/// Restore from the `Snapshot` at `base_index`: the refold first, the pure folds when it cannot run.
fn restore_from<S: OrderSessionsJournal + OrderSessionsNew>(
    dir: &Path,
    (records, words): (Vec<JournalRecord>, &JournalTailWords),
    base_index: usize,
    scratch_root: &Path,
    (now_ms, past_sessions): (i64, &[(String, u64)]),
    sessions: &Arc<S>,
) -> RestoreReport {
    // Everything the pure folds need is read BEFORE the refold, which consumes the records.
    let (minted_by, arm_owner) = fold_order_client_id_origins(&records);
    let JournalRecord::Snapshot {
        sequence: seq,
        now_ms: snap_ms,
        engines,
        order_client_id_session,
        order_client_id_sequence,
        arm_sequence: arm_sequence_value,
        order_emulation_arms: conditionals,
        contingencies,
        mount_attribution: mount_attribute,
        gateway_cursors,
        held_releases,
        emulated,
        modifies,
        closed_trades,
        awaiting_engines,
        order_client_id_mounts: snap_owners,
        rebalances,
        mount_pnl_peaks,
        takes,
        ..
    } = &records[base_index]
    else {
        unreachable!("`latest_snap` indexed a Snapshot")
    };
    // The boot reads from the `Snapshot` on (decision 0304), so an order it holds whose mint is below it is its mount's
    // by the `Snapshot`'s own row, then by the records' mints (a later mapping wins), then, for a `Snapshot` written
    // before the row, by its v2 id's strategy code among the `Snapshot`'s mount rows (the refold's `base_owners`).
    let mut owners: BTreeMap<OrderIdKey, vike_model::MountId> =
        snap_owners.iter().copied().chain(minted_by).collect();
    for (order_client_id, mount_id) in base_owners(mount_attribute, engines, &[], sessions) {
        owners.entry(order_client_id).or_insert(mount_id);
    }
    // ...and a tail fill of an order the `Snapshot` no longer holds (ended and left out of it) is its mount's by its v2
    // id's strategy code, as its execution report's mount is (`owed.rs`'s `mounts_by_code`).
    for rec in &records[base_index + 1..] {
        if let JournalRecord::Command { message, .. } = rec
            && let Some(vike_model::events::Event::Fill(f)) = message.venue_event()
        {
            let order_client_id = f.order_client_id;
            if !owners.contains_key(&order_client_id)
                && let Some(mount_id) = mount_by_code(mount_attribute, sessions, order_client_id)
            {
                owners.insert(order_client_id, mount_id);
            }
        }
    }
    let snap_held = live_held_releases(held_releases, &records[base_index + 1..], &owners);
    let snap_emulated = live_emulated(emulated, &records[base_index + 1..]);
    let snap_modifies = live_modifies(modifies, &records[base_index + 1..]);
    let rebalances = live_rebalances(rebalances, &records[base_index + 1..]);
    let tail = &records[base_index + 1..];
    let closed_trades = closed_trades.clone();
    let mut tail_closed = closed_tail(tail, engines, &owners);
    let mut archive_notes = Vec::new();
    let closed_trades = with_archived_rows(dir, closed_trades, &mut archive_notes);
    let (books, tail_armed) = fold_conditionals(conditionals.clone(), tail);
    // Each arm's clock: its LAST `OrderEmulationArmed`, never earlier than the record its terms came from, so the walk
    // never reads a price from before the arm (a duplicate record the fold ignored only shortens its window).
    let arms_since: BTreeMap<OrderIdKey, i64> = books
        .iter()
        .map(|c| {
            let armed = tail.iter().rev().find_map(|r| match r {
                JournalRecord::OrderEmulationArmed { arm_id, now_ms, .. }
                    if *arm_id == c.arm_id =>
                {
                    Some(*now_ms)
                }
                _ => None,
            });
            (c.arm_id, armed.unwrap_or(*snap_ms))
        })
        .collect();
    let facts = tail_facts(tail);
    // The ranges reserved for counted denials (format 35): their ids were handed out with no `MintedSubmit`, so the
    // restored sequence is floored at the end of the session's last one.
    let reserved = fold_reserved_order_client_ids(&records);
    let recent_order_client_ids = boot_memory(Some(&records[base_index]), &facts, now_ms, sessions);
    // Two answers, because only the refold folds the tail's events into an engine: the cursors the
    // tail advances to (Full) and the `Snapshot`'s own (SnapOnly: its engines are the `Snapshot`'s, so a
    // cursor past it would make the gateway skip events no engine ever saw).
    let advanced_cursors = fold_gateway_cursors(gateway_cursors, engines, tail);
    let snap_cursors = gateway_cursors.clone();
    let arm_seed = arm_sequence_value.unwrap_or_else(|| {
        records.iter().map(vike_journal::record_sequence).max().map_or(0, |m| m + 1)
    });
    let mut report = Report {
        snap_sequence: Some(*seq),
        tail_records: tail.len(),
        notes: archive_notes,
        ..Report::default()
    };
    let snap_engines = engines.clone();
    // The books of the accounts that wait for their venue ride along untouched (no refold reads them).
    let awaiting_engines = awaiting_engines.clone();
    let snap_session = (order_client_id_session.clone(), *order_client_id_sequence);
    let snap_contingencies = contingencies.clone();
    let ledgers = mount_attribute.clone();
    let mount_pnl_peaks = mount_pnl_peaks.clone();
    let takes = takes_after(takes, tail);

    let refold = catch_unwind(AssertUnwindSafe(|| {
        refold_records(
            records,
            JournalReplayBaseSelection::Latest,
            &JournalReplayRefoldOptions::restore(scratch_root, past_sessions).with_words(words),
            sessions,
        )
    }));
    let mut held_after = snap_held;
    let mut emulated_after = snap_emulated;
    let mut modifies_after = snap_modifies;
    let mut replayed = None;
    let (
        outcome,
        engines,
        order_client_id_session,
        arm_sequence_value,
        contingencies,
        orders,
        cursors,
    ) = match refold {
        Ok(Ok(r)) => {
            held_after = r.held_releases;
            emulated_after = r.emulated;
            modifies_after = r.modifies;
            report.skipped_wakers = r.skipped_wakers;
            replayed = Some(r.execution_reports);
            // each entry takes what the account booked for it when the replay core folded it: the ledgers book
            // that, never a second read of the restored account at the rate the tail ended on
            tail_closed = closed_tail_booked(tail_closed, r.closed_tail_booked);
            let orders = resting_orders(&r.engines, None, &r.contingencies, &owners, sessions);
            // The replay core's own mint count, floored at the pure fold's (one `MintedSubmit` per
            // tail mint, the `SnapOnly` arm's bound): a record the replay core could not place mints
            // nothing there, and an undercount would re-mint an order client id the dead core had spent. Equal
            // whenever the refold reproduced the tail, so it moves nothing then. And never inside a range reserved for
            // counted denials: a tail that minted nothing past one leaves the replay core below its end.
            let order_client_id_sequence = r
                .order_client_id_sequence
                .max(snap_session.1 + facts.minted.len() as u64)
                .max(reserved_through(&reserved, &r.order_client_id_session));
            (
                RestoreOutcome::Full,
                r.engines,
                (r.order_client_id_session, order_client_id_sequence),
                r.arm_sequence,
                r.contingencies,
                orders,
                advanced_cursors,
            )
        }
        failed => {
            let why = match failed {
                Ok(Err(e)) => e.to_string(),
                Err(payload) => {
                    format!(
                        "the replay core panicked: {}",
                        vike_utility::panic::payload_text(&*payload)
                    )
                }
                Ok(Ok(_)) => unreachable!("matched above"),
            };
            // The pure folds. The order client id counter is the `Snapshot`'s plus one per tail mint (every mint
            // journals exactly one `MintedSubmit`), and the arm counter the `Snapshot`'s plus one per
            // tail arm: both may overshoot, which only wastes ids; neither may undercount. Counted denials take their
            // ids from reserved ranges, each past every mint before it, so the last range's end plus every tail mint
            // is a bound too.
            let live = live_contingencies(&snap_contingencies, &facts);
            if live.len() < snap_contingencies.len() {
                report.notes.push(NoteCoreJournalRestore::ContingencyLegsEnded {
                    count: snap_contingencies.len() - live.len(),
                });
            }
            let orders = resting_orders(&snap_engines, Some(&facts), &live, &owners, sessions);
            let floor = snap_session.1.max(reserved_through(&reserved, &snap_session.0));
            let session = (snap_session.0.clone(), floor + facts.minted.len() as u64);
            (
                RestoreOutcome::SnapOnly { why },
                snap_engines,
                session,
                arm_seed + tail_armed,
                live,
                orders,
                snap_cursors,
            )
        }
    };
    let conditional_owners =
        books.iter().filter_map(|c| arm_owner.get(&c.arm_id).map(|&m| (c.arm_id, m))).collect();
    // Each row names its mount, so an arm the next core only holds (its account waits for its venue) keeps it in the
    // next `Snapshot` too.
    let mut books = books;
    for c in &mut books {
        c.mount_id = arm_owner.get(&c.arm_id).copied();
    }
    // The tail's fills reach the ledgers only where they reached the engines (the refold folded the tail).
    let closed_tail = if outcome == RestoreOutcome::Full { tail_closed } else { Vec::new() };
    RestoreReport {
        outcome,
        dir: Some(dir.to_path_buf()),
        state: Some(BootState {
            order_client_id_session,
            arm_sequence: arm_sequence_value,
            order_emulation_arms: books,
            arms_since,
            crossed: Vec::new(),
            conditional_owners,
            contingencies,
            held_releases: held_after,
            emulated: emulated_after,
            modifies: modifies_after,
            rebalances,
            engines,
            awaiting_engines,
            closed_tail,
            journal_orders: orders,
            ledgers,
            gateway_cursors: cursors,
            closed_trades,
            mount_pnl_peaks,
            takes,
        }),
        lost_held_exits: Vec::new(),
        recent_order_client_ids,
        strategy_files: Vec::new(),
        owed: OwedExecutionReports::default(),
        replayed,
        downtime_ms: None,
        sessions: None,
        report,
    }
}
