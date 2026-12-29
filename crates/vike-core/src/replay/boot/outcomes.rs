//! The refused-start sentences of a boot restore, and the broken read that restores nothing and moves the journal aside.

use vike_journal::fold::tail::lost_protection;

use super::from_snapshot::latest_snap;
use super::*;

/// The refused-start sentence for a journal whose single-writer lock cannot be taken: most often
/// another instance writing it (`AddrInUse`, whose own text names the cure).
pub(super) fn busy(dir: &Path, e: &std::io::Error) -> String {
    if e.kind() == std::io::ErrorKind::AddrInUse {
        format!("journal restore: refused, nothing read or changed — {e}")
    } else {
        format!(
            "journal restore: the journal at {} cannot be locked: {e} — the live core could not \
             open it either",
            dir.display()
        )
    }
}

/// The refused-start sentence for an execution stream file that exists and does not read: the start never replaces
/// it, because a fresh one would hold none of what it holds.
pub(super) fn unreadable_stream(dir: &Path, e: &std::io::Error) -> String {
    format!(
        "journal restore: refused, nothing moved or changed — the execution stream file {} exists and cannot be \
         read: {e} — it holds the journal's identity on the execution stream, the floor the datahub acknowledged and \
         the journals moved aside that still owe it executions; fix its permissions or restore it from a copy \
         (removing it by hand makes the journal a new stream and forgets those journals)",
        dir.join(JournalExecutionStream::FILE).display()
    )
}

/// The refused-start sentence for an execution stream file the boot must create (its unverified window needs the
/// journal's id) and cannot write.
pub(super) fn unwritable_stream(dir: &Path, e: &std::io::Error) -> String {
    format!(
        "journal restore: the execution stream file {} cannot be written: {e} — the boot owes the stream an \
         unverified window under the journal's id; fix the directory's permissions (the live core could not open \
         the journal there either)",
        dir.join(JournalExecutionStream::FILE).display()
    )
}

/// The refused-start sentence for a journal that cannot be read at all.
pub(super) fn refusal(dir: &Path, e: &std::io::Error) -> String {
    let fix = if e.kind() == std::io::ErrorKind::InvalidData {
        "a segment carries a format version this build does not read — most often a journal a \
         NEWER build wrote, after a rollback: move the directory aside before starting this build \
         (a journal moved aside is kept, not deleted; the trade daemon's ops runbook, its \
         rollback section)"
    } else {
        "fix its permissions, or point the `config.journal_dir` row elsewhere — the live core \
         would fail to open this directory too"
    };
    format!("journal restore: the journal at {} cannot be read: {e} — {fix}", dir.display())
}

/// Corruption before the last written records (or a frame another build wrote): restore nothing,
/// name what is lost, move the directory aside.
pub(super) fn broken(
    dir: &Path,
    records: &[JournalRecord],
    halt: &JournalReadHalt,
    stamp: &str,
    lock: JournalLock,
    sessions: &dyn OrderSessionsRender,
) -> RestoreReport {
    let mut report = Report::default();
    let lost = latest_snap(records).map(|i| lost_protection(records, i));
    drop(lock);
    let moved = Journal::set_aside(dir, stamp);
    let (cause, offset, segment) =
        (halt.cause.note(), halt.offset, halt.segment.display().to_string());
    let dir_text = dir.display().to_string();
    let moved_note = match &moved {
        Ok(to) => NoteCoreJournalMoved::Moved { to: to.display().to_string(), dir: dir_text },
        Err(e) => NoteCoreJournalMoved::NotMoved { error: e.to_string(), dir: dir_text },
    };
    report.notes.push(if halt.in_tail {
        NoteCoreJournalRestore::Broken { cause, offset, segment, moved: moved_note }
    } else {
        NoteCoreJournalRestore::BrokenUnreached { cause, offset, segment, moved: moved_note }
    });
    let lost_held_exits = match lost {
        None => {
            report.notes.push(NoteCoreJournalRestore::ProtectionLostUncounted);
            Vec::new()
        }
        Some((arms, held)) => {
            if !held.is_empty() {
                let ids = held.iter().map(|h| sessions.display(h.order_client_id));
                let orders = vike_errors::List::texts(ids.clone());
                report.push_listed(
                    NoteCoreJournalRestore::ProtectionLostHeld { arms, held: held.len(), orders },
                    NoteCoreJournalRestore::every_id(ids),
                );
            } else if arms > 0 {
                report.notes.push(NoteCoreJournalRestore::ProtectionLost { arms, held: 0 });
            }
            held
        }
    };
    // The orders the core held for their release were never sent: lost with the journal, said by order client id.
    if let Some(i) = latest_snap(records)
        && let JournalRecord::Snapshot { held_releases, .. } = &records[i]
        && !held_releases.is_empty()
    {
        let ids = held_releases.iter().map(|h| sessions.display(h.request.order_client_id));
        report.push_listed(
            NoteCoreJournalRestore::HeldOrdersLost {
                count: held_releases.len(),
                orders: vike_errors::List::texts(ids.clone()),
            },
            NoteCoreJournalRestore::every_id(ids),
        );
    }
    RestoreReport {
        outcome: RestoreOutcome::Broken { cause: halt.cause, moved_to: moved.ok() },
        dir: Some(dir.to_path_buf()),
        state: None,
        lost_held_exits,
        recent_order_client_ids: Vec::new(),
        strategy_files: Vec::new(),
        owed: OwedExecutionReports::default(),
        replayed: None,
        downtime_ms: None,
        sessions: None,
        report,
    }
}
