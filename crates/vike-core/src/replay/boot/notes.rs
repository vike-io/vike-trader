//! **What the journal restore's report says** (`crate::replay::boot`: its startup line, a torn or broken journal,
//! PROTECTION LOST, the strategy files, the arm walk, and the reports `CoreThread::journal_owed_execution_reports`
//! journals again): [`NoteCoreJournalRestore`], each line a runtime note the core says once it exists
//! (`RestoreReport::apply_to` hands them over as `crate::PendingNote::Said`), its ring line the catalog id's word and its
//! twin the id and typed params; a screen puts the words back
//! (`vike_tradehub_client::wire::CoreSnapshotWire::recent_said`), and the log writes each note's `Display`, the same
//! words (`RestoreReport::log_startup_line`). A phrase several lines share is a sub-note of its own, held as one field;
//! the corruption's reading is vike-journal's own (`vike_journal::NoteJournalCorrupt`). Every template is the line's old
//! words, byte for byte, pinned per variant by `crates/vike-core/src/replay/boot/notes_tests.rs`.
//!
//! Params follow the restore family's (`crates/vike-core/src/runtime/notes/restore_notes.rs`): a path, an `io::Error`, a
//! `why` the restore wrote, an order client id and a journal id are text; a list of ids is a `List`, so past
//! `vike_errors::MAX_LIST_ITEMS` ids the ring note ends in the kit's `…` mark, and the LOG line goes on with every id
//! (`NoteCoreJournalRestore::log_line`), as the old line named them. These notes are made from a journal read and written to none: the ring
//! and its twins are in no record (`vike_journal::format`).

use vike_errors::List;
use vike_journal::{JournalReportsUnverifiedCause, NoteJournalCorrupt};
use vike_marketdata::Symbol;
use vike_model::{MountId, Venue};

vike_errors::error_enum! {
    /// How deep a restore went, as its startup line says it ([`NoteCoreJournalRestore::Started`]). `cause` is the
    /// corruption's log token (`vike_journal::JournalCorruptCause::as_str`).
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteCoreJournalOutcome with ids NoteCoreJournalOutcomeId {
        /// Nothing to restore, for `why`.
        Fresh { why: String } => "core.journal_restore.outcome.fresh": "fresh ({why})",
        /// The latest `Snapshot` and its tail, refolded.
        Full => "core.journal_restore.outcome.full": "full",
        /// The pure folds, the refold having failed for `why`.
        SnapOnly { why: String } => "core.journal_restore.outcome.snap_only": "snap-only ({why})",
        /// A torn tail whose readable prefix was refolded.
        TornRefolded { cause: &'static str } => "core.journal_restore.outcome.torn_refolded":
            "torn tail ({cause}, readable prefix refolded)",
        /// A torn tail whose readable prefix restored snap-only.
        TornSnapOnly { cause: &'static str } => "core.journal_restore.outcome.torn_snap_only":
            "torn tail ({cause}, readable prefix, snap-only)",
        /// A broken journal, moved aside to `path`.
        BrokenMoved { cause: &'static str, path: String } => "core.journal_restore.outcome.broken_moved":
            "BROKEN ({cause}), nothing restored, moved aside to {path}",
        /// A broken journal that could not be moved aside.
        BrokenNotMoved { cause: &'static str } => "core.journal_restore.outcome.broken_not_moved":
            "BROKEN ({cause}), nothing restored, the directory could NOT be moved aside",
    }
}

vike_errors::error_enum! {
    /// What a restore put back, as its startup line counts it ([`NoteCoreJournalRestore::StartedCounted`]): the base
    /// `Snapshot`'s sequence, the tail's records, the engines, resting orders, arms and held exits.
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteCoreJournalCounts with ids NoteCoreJournalCountsId {
        /// The counts.
        Plain { seq: u64, tail: usize, engines: usize, orders: usize, arms: usize, held: usize }
            => "core.journal_restore.counts":
            " (snap seq {seq}, tail {tail} records, engines {engines}, resting orders {orders}, arms {arms}, held exits \
             {held})",
        /// The counts, the refold having skipped `wakers` waker records.
        Wakers { seq: u64, tail: usize, wakers: u64, engines: usize, orders: usize, arms: usize, held: usize }
            => "core.journal_restore.counts_wakers":
            " (snap seq {seq}, tail {tail} records ({wakers} waker records skipped), engines {engines}, resting orders \
             {orders}, arms {arms}, held exits {held})",
    }
}

vike_errors::error_enum! {
    /// Where the copy of a torn segment went ([`NoteCoreJournalRestore::TailTorn`]).
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteCoreJournalEvidence with ids NoteCoreJournalEvidenceId {
        /// Kept at `path`.
        Kept { path: String } => "core.journal_restore.evidence.kept": "{path}",
        /// Not kept, for `error`.
        NotKept { error: String } => "core.journal_restore.evidence.not_kept":
            "NOT kept ({error}) — the torn bytes stay only in the segment itself",
    }
}

vike_errors::error_enum! {
    /// Whether a broken journal `dir` was moved aside ([`NoteCoreJournalRestore::Broken`]).
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteCoreJournalMoved with ids NoteCoreJournalMovedId {
        /// Moved to `to`.
        Moved { to: String, dir: String } => "core.journal_restore.moved.moved":
            "moved aside to {to}, and a fresh journal starts at {dir}",
        /// Not moved, for `error`.
        NotMoved { error: String, dir: String } => "core.journal_restore.moved.not_moved":
            "it could NOT be moved aside ({error}): every later read stops at the same frame — move {dir} by hand",
    }
}

vike_errors::error_enum! {
    /// A journal clock an unverified window names ([`NoteCoreJournalRestore::ReportsUnverified`]), or `-`.
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteCoreJournalStamp with ids NoteCoreJournalStampId {
        /// At `ms`.
        At { ms: i64 } => "core.journal_restore.stamp.at": "{ms}",
        /// Not known.
        Unknown => "core.journal_restore.stamp.unknown": "-",
    }
}

vike_errors::error_enum! {
    /// The causes of an unverified window in the order the boot found them, joined by `; `
    /// ([`NoteCoreJournalRestore::ReportsUnverified`]): a chain, because a `List` writes `, ` between its items. At most
    /// four causes exist (`crate::replay::owed`'s `owed_execution_reports`), so a chain stays within
    /// `vike_errors::MAX_ERROR_DEPTH`.
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteCoreJournalCauses with ids NoteCoreJournalCausesId {
        /// No cause.
        Empty => "core.journal_restore.causes.empty": "",
        /// The last cause.
        Last { cause: JournalReportsUnverifiedCause } => "core.journal_restore.causes.last": "{cause}",
        /// A cause, then the rest.
        More { cause: JournalReportsUnverifiedCause, rest: Box<NoteCoreJournalCauses> }
            => "core.journal_restore.causes.more": "{cause}; {rest}",
    }
}

impl NoteCoreJournalCauses {
    /// `causes` as their chain.
    pub(crate) fn of(causes: &[JournalReportsUnverifiedCause]) -> Self {
        match causes {
            [] => NoteCoreJournalCauses::Empty,
            [cause] => NoteCoreJournalCauses::Last { cause: cause.clone() },
            [cause, rest @ ..] => NoteCoreJournalCauses::More {
                cause: cause.clone(),
                rest: Box::new(NoteCoreJournalCauses::of(rest)),
            },
        }
    }
}

vike_errors::error_enum! {
    /// The journal restore's notes, each with its catalog id (the module doc). `arm` is an arm's order client id as
    /// the read's table renders it.
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteCoreJournalRestore with ids NoteCoreJournalRestoreId {
        /// The startup line of a restore that put no state back.
        Started { outcome: NoteCoreJournalOutcome, dir: String } => "core.journal_restore.started":
            "journal restore: {outcome} from {dir}",
        /// The startup line of a restore that put state back, and its `counts`.
        StartedCounted { outcome: NoteCoreJournalOutcome, dir: String, counts: NoteCoreJournalCounts }
            => "core.journal_restore.started_counted":
            "journal restore: {outcome} from {dir}{counts}",
        /// The journal moved aside is the fresh one's predecessor on the execution stream.
        PredecessorRecorded { path: String, journal_id: String } => "core.journal_restore.predecessor_recorded":
            "journal restore: the journal moved aside to {path} is the fresh journal's predecessor on the execution \
             stream (`{journal_id}`): its readable executions are still sent",
        /// [`Self::PredecessorRecorded`] that could not be written, for `error`.
        PredecessorNotRecorded { path: String, journal_id: String, error: String }
            => "core.journal_restore.predecessor_not_recorded":
            "journal restore: the journal moved aside to {path} could NOT be recorded as the fresh journal's \
             predecessor on the execution stream (`{journal_id}`, {error}): its executions the datahub has not \
             acknowledged are not sent",
        /// The strategy file a mount last ran.
        StrategyFile { mount: MountId, path: String, sha256: String } => "core.journal_restore.strategy_file":
            "journal restore: mount `{mount}` last ran strategy file {path} (sha256 {sha256})",
        /// Records `first..=last` are missing from the journal `dir`.
        RecordsMissing { first: u64, last: u64, dir: String, before: u64, after: u64 }
            => "core.journal_restore.records_missing":
            "journal restore: records {first}..={last} are missing from {dir} (the sequence jumps from {before} to \
             {after}); the restore goes on without them",
        /// A torn tail, the readable prefix restored to the `Snapshot` of sequence `seq`.
        TailTorn {
            seq: u64,
            offset: usize,
            segment: String,
            cause: NoteJournalCorrupt,
            evidence: NoteCoreJournalEvidence,
        } => "core.journal_restore.tail_torn":
            "JOURNAL TAIL TORN: restored to seq {seq}; nothing at or after offset {offset} of {segment} could be read \
             ({cause}); evidence {evidence}; the venue's first reconcile pass is the truth",
        /// A torn tail with no readable checkpoint.
        TailTornNothing { offset: usize, segment: String, cause: NoteJournalCorrupt, evidence: NoteCoreJournalEvidence }
            => "core.journal_restore.tail_torn_nothing":
            "JOURNAL TAIL TORN: restored to nothing; nothing at or after offset {offset} of {segment} could be read \
             ({cause}); evidence {evidence}; the venue's first reconcile pass is the truth",
        /// A torn tail whose prefix restored snap-only, for `why`.
        SnapOnly { why: String } => "core.journal_restore.snap_only": "journal restore: snap-only because {why}",
        /// A broken journal at the end of what was written.
        Broken { cause: NoteJournalCorrupt, offset: usize, segment: String, moved: NoteCoreJournalMoved }
            => "core.journal_restore.broken":
            "JOURNAL BROKEN: {cause} at offset {offset} of {segment} — nothing was restored from it; {moved}; the \
             ownership file still says who owns each order, and the venue's first reconcile pass is the truth",
        /// A broken journal with records written after the corrupt frame.
        BrokenUnreached { cause: NoteJournalCorrupt, offset: usize, segment: String, moved: NoteCoreJournalMoved }
            => "core.journal_restore.broken_unreached":
            "JOURNAL BROKEN: {cause} at offset {offset} of {segment}, with records written after it that no read can \
             reach — nothing was restored from it; {moved}; the ownership file still says who owns each order, and \
             the venue's first reconcile pass is the truth",
        /// A broken journal with no readable checkpoint: what it guarded cannot be counted.
        ProtectionLostUncounted => "core.journal_restore.protection_lost_uncounted":
            "PROTECTION LOST: the journal holds no readable checkpoint, so the conditional arms and held exits it \
             guarded cannot even be counted — check every open position's protection by hand",
        /// The arms and held exits a broken journal lost.
        ProtectionLost { arms: usize, held: usize } => "core.journal_restore.protection_lost":
            "PROTECTION LOST: {arms} conditional arm(s) and {held} held exit(s) were not restored — the positions they \
             guarded are unprotected",
        /// [`Self::ProtectionLost`], the held exits by order client id.
        ProtectionLostHeld { arms: usize, held: usize, orders: List } => "core.journal_restore.protection_lost_held":
            "PROTECTION LOST: {arms} conditional arm(s) and {held} held exit(s) were not restored — the positions they \
             guarded are unprotected; the mount of each held exit hears a terminal reject: {orders}",
        /// The orders held for their release a broken journal lost.
        HeldOrdersLost { count: usize, orders: List } => "core.journal_restore.held_orders_lost":
            "HELD ORDERS LOST: {count} order(s) held for their release were not restored and will not be sent: \
             {orders}",
        /// Contingency legs of the checkpoint that ended in its tail (a snap-only restore).
        ContingencyLegsEnded { count: usize } => "core.journal_restore.contingency_legs_ended":
            "journal restore: {count} contingency leg(s) of the checkpoint ended in its tail (filled, released or \
             canceled) and were not re-armed",
        /// The closed-trade archive beside the journal `dir` did not read.
        ClosedArchiveUnreadable { dir: String, error: String } => "core.journal_restore.closed_archive.unreadable":
            "journal restore: the closed-trade archive of {dir} cannot be read ({error}): the closed trades it held \
             are not restored",
        /// The closed-trade archive's torn stretches and rows written again, dropped.
        ClosedArchiveDropped { torn: usize, duplicates: usize } => "core.journal_restore.closed_archive.dropped":
            "journal restore: the closed-trade archive held {torn} torn stretch(es) (a crash mid-append) and \
             {duplicates} row(s) written again; both were dropped",
        /// The closed-trade archive holds fewer of a mount's rows than its `Snapshot` says.
        ClosedArchiveShort { found: u64, archived: u64, mount: MountId }
            => "core.journal_restore.closed_archive.short":
            "journal restore: the closed-trade archive holds {found} of the {archived} closed trades of `{mount}` it \
             should: its list resumes without the rest",
        /// The bar reader's own note on a hole in an arm's window.
        ArmHole { arm: String, venue: Venue, symbol: Symbol, hole: String } => "core.journal_restore.arm_hole":
            "RESTORE ARM {arm} {venue} {symbol}: {hole}",
        /// No stored bar in an arm's window.
        ArmNotWalked { arm: String, venue: Venue, symbol: Symbol, since: i64, now: i64 }
            => "core.journal_restore.arm_not_walked":
            "RESTORE ARM {arm} {venue} {symbol} NOT WALKED: no stored bar from {since} to {now}: restored as the \
             journal left it",
        /// No stored bar that opened in a tick-law arm's window.
        ArmNotWalkedOpened { arm: String, venue: Venue, symbol: Symbol, since: i64, now: i64 }
            => "core.journal_restore.arm_not_walked_opened":
            "RESTORE ARM {arm} {venue} {symbol} NOT WALKED: no stored bar opened from {since} to {now}: restored as \
             the journal left it",
        /// The stored bars crossed an arm: it fires at the first live price.
        ArmCrossed { arm: String, venue: Venue, symbol: Symbol, at: i64, fires: f64, was: f64 }
            => "core.journal_restore.arm_crossed":
            "RESTORE ARM {arm} {venue} {symbol}: the stored bars CROSSED it in the bar opened at {at} (the backtest \
             exits there): restored at {fires} (the journal's {was}) and it FIRES at the first live price, wherever \
             that price is",
        /// An arm walked over `bars` stored bars.
        ArmWalked { arm: String, venue: Venue, symbol: Symbol, bars: usize, since: i64, was: f64, fires: f64 }
            => "core.journal_restore.arm_walked":
            "RESTORE ARM {arm} {venue} {symbol}: walked over {bars} stored bars from {since}: fires at {was} -> \
             {fires}",
        /// A failed read ended the walk, `count` arms left as the journal left them.
        ArmsNotWalked { error: String, count: usize } => "core.journal_restore.arms_not_walked":
            "RESTORE ARMS NOT WALKED: {error}: {count} arm(s) restored as the journal left them",
        /// Reports a crash cut off, journaled again.
        ReportsRejournaled { count: usize } => "core.journal_restore.reports_rejournaled":
            "journal restore: {count} execution report(s) a crash cut off are journaled again",
        /// A window whose executions may be incomplete.
        ReportsUnverified {
            journal_id: String,
            first: u64,
            last: u64,
            from: NoteCoreJournalStamp,
            to: NoteCoreJournalStamp,
            causes: NoteCoreJournalCauses,
        } => "core.journal_restore.reports_unverified":
            "EXECUTION REPORTS UNVERIFIED: the executions of journal `{journal_id}` records {first}..={last} (journal \
             time {from}..{to}) may be incomplete: {causes}",
        /// [`Self::ReportsUnverified`], naming its orders.
        ReportsUnverifiedOrders {
            journal_id: String,
            first: u64,
            last: u64,
            from: NoteCoreJournalStamp,
            to: NoteCoreJournalStamp,
            causes: NoteCoreJournalCauses,
            orders: List,
        } => "core.journal_restore.reports_unverified_orders":
            "EXECUTION REPORTS UNVERIFIED: the executions of journal `{journal_id}` records {first}..={last} (journal \
             time {from}..{to}) may be incomplete: {causes}; orders {orders}",
    }
}

impl NoteCoreJournalRestore {
    /// The whole of an id list a note's `List` cuts short (past `vike_errors::MAX_LIST_ITEMS` ids, its `…`), `, `
    /// between the ids; `None` when the `List` keeps every one. What [`Self::log_line`] writes after the note.
    pub(crate) fn every_id<T: std::fmt::Display>(
        ids: impl ExactSizeIterator<Item = T>,
    ) -> Option<String> {
        (ids.len() > vike_errors::MAX_LIST_ITEMS)
            .then(|| ids.map(|id| id.to_string()).collect::<Vec<_>>().join(", "))
    }

    /// **This note's LOG line, every id it lists named**: its words, then, when its id list was cut short
    /// ([`Self::every_id`]), `; every id: ` and the whole list. An operator after a crash needs each held exit, held
    /// order and unverified order by id, as the old line named them; the ring note keeps the kit's capped `List`. Its
    /// words alone otherwise, the old line byte for byte.
    pub(crate) fn log_line(&self, every_id: Option<&str>) -> String {
        match every_id {
            Some(ids) => format!("{self}; every id: {ids}"),
            None => self.to_string(),
        }
    }
}

impl From<NoteCoreJournalRestore> for crate::PendingNote {
    fn from(note: NoteCoreJournalRestore) -> Self {
        crate::PendingNote::Said { word: note.id().word(), code: note.error_code() }
    }
}

#[path = "notes_tests.rs"]
#[cfg(test)]
mod notes_tests;
