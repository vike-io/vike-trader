//! **Why the journal could not do what it was asked**, as catalog ids (decision 0319) where an `io::Error` carries the
//! words: the directory lock, the sync thread, the write thread's fence, the held submits' order. Each is raised as
//! `io::Error::other(<refusal>.to_string())`, its words the variant's text, so a caller that reads the error reads
//! them as before.

vike_errors::error_enum! {
    /// What the journal's own machinery failed at, beside the error kind its `io::Error` states.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalJournalIo with ids RefusalJournalIoId {
        /// The directory lock could not be taken for a reason other than another writer (`lock.rs`), `why` the
        /// system's error as its `Debug` wrote it.
        LockUnavailable { path: String, why: String } => "journal.io.lock_unavailable":
            "could not acquire the journal directory lock at {path}: {why}",
        /// The sync thread is gone: a flush has no one to make it durable.
        SyncThreadGone => "journal.io.sync_thread_gone": "the journal sync thread is gone",
        /// The write thread put nothing in the file within its fence bound (a flush never rides a held stage).
        FenceSilent => "journal.io.fence_silent":
            "the journal's write thread wrote nothing within its fence bound",
        /// A held strategy submit was numbered other than the journal's next sequence: a bug of the hold, never an
        /// input.
        HeldSubmitOutOfOrder { sequence: u64, at: u64 } => "journal.io.held_submit_out_of_order":
            "a held strategy submit was numbered {sequence} and the journal is at {at}",
    }
}
