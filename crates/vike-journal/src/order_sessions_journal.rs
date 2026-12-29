//! **The face a journal reader is lent its table by** (the compile fence's P9, decision 0317's amendment of
//! 2026-12-29).
//!
//! A journal's walk reads each record's order ids into keys under its caller's table (the codec's readers, a cold
//! edge the owner keeps: `OrderSessionsRead::key_of_parts` and the parse of a text id). Its callers hand it that table
//! by [`OrderSessionsJournal`]: every table with the read face is one, and the face's one method takes an
//! [`OrderSessionsJournalSeal`], which no other crate can build. So vike-core's replay and boot restore, generic over
//! this face, pass the journal the table they read under and cannot read a text into a key through it themselves;
//! the read stays inside this crate's walk.

use std::sync::Arc;

use vike_model::orders::client_id::{OrderSessionsRead, OrderSessionsRender};

/// **A session table a journal reader reads keys into**: what `crate::Journal`'s offline readers take. Every table
/// with the read face is one ([`OrderSessionsRead`]), and a caller sees only its render face: its one method is this
/// crate's alone ([`OrderSessionsJournalSeal`]).
pub trait OrderSessionsJournal: OrderSessionsRender {
    /// The table's read face, for this crate's walk: `seal` is built only here.
    fn journal_reader(
        self: Arc<Self>,
        seal: OrderSessionsJournalSeal,
    ) -> Arc<dyn OrderSessionsRead>;
}

impl<T: OrderSessionsRead + ?Sized> OrderSessionsJournal for T {
    fn journal_reader(self: Arc<Self>, _: OrderSessionsJournalSeal) -> Arc<dyn OrderSessionsRead> {
        self.into_reader()
    }
}

/// **The proof a call of [`OrderSessionsJournal::journal_reader`] is this crate's**: its field is the crate's, so no
/// other crate builds one, and a caller outside it holds a journal's table with no way to read through it. A test's
/// render-only double names it to implement the face it never calls (vike-core's fence pin).
pub struct OrderSessionsJournalSeal(pub(crate) ());
