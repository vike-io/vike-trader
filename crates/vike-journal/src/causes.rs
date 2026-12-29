//! The CAUSES two observation records carry in place of words (journal format 44, the strings audit's J20 and J21):
//! why a boot could not regenerate a window's execution reports ([`crate::JournalRecord::ExecutionReportsUnverified`]'s
//! `causes`) and why an account's positions are not known ([`crate::JournalPositionSnapshotAccount::unknown`]). Each is
//! a catalog id with its typed params (decision 0319): the journal keeps the `vike_errors::ErrorCode`, and the words are
//! rendered only at display (the execution stream's publisher, `vike-errors-table`).
//!
//! A record written before the step holds words, read as the `SavedInWords` cause of its catalog: its template is the
//! words themselves, so an old record renders back byte for byte.

vike_errors::error_enum! {
    /// Why a boot could not regenerate the execution reports of a window, one per reason it found (the record's
    /// `causes`, in the order the boot found them). `vike_core`'s `replay::owed` builds them.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum JournalReportsUnverifiedCause with ids JournalReportsUnverifiedCauseId {
        /// The restore refolded nothing, `why` its words.
        RefoldedNothing { why: String } => "journal.reports_unverified.refolded_nothing":
            "the restore refolded nothing ({why})",
        /// A torn journal's readable records were restored without the refold.
        TornTailNotRefolded => "journal.reports_unverified.torn_tail_not_refolded":
            "the torn journal's readable records were not refolded",
        /// The journal holds no `Snapshot` to refold from.
        NoCheckpoint => "journal.reports_unverified.no_checkpoint":
            "the journal holds no checkpoint to refold from",
        /// The journal did not read and was moved aside, `cause` its corruption's log token.
        MovedAsideBroken { cause: &'static str } => "journal.reports_unverified.moved_aside_broken":
            "the journal was moved aside broken ({cause})",
        /// A full restore that regenerated nothing.
        RegeneratedNothing => "journal.reports_unverified.regenerated_nothing":
            "the restore regenerated nothing",
        /// The window holds watchdog ticks, which the refold drops.
        WatchdogTicks { count: usize } => "journal.reports_unverified.watchdog_ticks":
            "{count} watchdog tick(s) the restore does not replay",
        /// Reports on orders outside the restore's base.
        OutsideBase { count: usize } => "journal.reports_unverified.outside_base":
            "{count} report(s) on orders outside the restore's base, whose state after the event is not known",
        /// Reports the refold could not place.
        Unplaced { count: usize } => "journal.reports_unverified.unplaced":
            "{count} report(s) the refold could not place in the journal",
        /// Orders a replay core withheld: their pre-trade decision read market data the journal does not hold.
        MarketData { count: usize } => "journal.reports_unverified.market_data":
            "{count} order(s) decided on market data the journal does not hold (a mark, a price or a book)",
        /// A record written before format 44, its words as they were.
        SavedInWords { words: String } => "journal.reports_unverified.saved_in_words": "{words}",
    }
}

vike_errors::error_enum! {
    /// Why the core cannot know an account's positions at a boot's position snapshot. `vike_core` builds them (its
    /// `replay::PositionSnapshotBasis` and `CoreThread::journal_position_snapshot`).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum JournalPositionUnknownCause with ids JournalPositionUnknownCauseId {
        /// A fresh restore: the journal holds no earlier book, `why` its words.
        NoEarlierBook { why: String } => "journal.position_unknown.no_earlier_book":
            "the journal holds no earlier book ({why})",
        /// The restore did not fold the journal's tail, `why` its words.
        TailNotFolded { why: String } => "journal.position_unknown.tail_not_folded":
            "the boot restore did not fold the journal's tail ({why})",
        /// A torn tail the restore could not refold.
        TornTail => "journal.position_unknown.torn_tail":
            "the boot restore read a torn journal tail it could not refold",
        /// The journal did not read and was moved aside.
        MovedAside => "journal.position_unknown.moved_aside":
            "the journal could not be read and was moved aside, so no earlier book was restored",
        /// The restore folded the journal, and no book of this account was put back.
        NoJournaledBook => "journal.position_unknown.no_journaled_book":
            "the journal holds no book of this account that the boot restored, so its venue positions are not known",
        /// No engine runs the account, `reason` its not-running row's words.
        NotRunning { reason: String } => "journal.position_unknown.not_running":
            "no engine runs the account ({reason})",
        /// A record written before format 44, its words as they were.
        SavedInWords { words: String } => "journal.position_unknown.saved_in_words": "{words}",
    }
}

/// A cause list's or a cause's words written before format 44, as the code it reads as.
pub(crate) fn reports_unverified_words(words: &str) -> vike_errors::ErrorCode {
    JournalReportsUnverifiedCause::SavedInWords { words: words.to_owned() }.error_code()
}

/// [`reports_unverified_words`] for a position snapshot's account.
pub(crate) fn position_unknown_words(words: &str) -> vike_errors::ErrorCode {
    JournalPositionUnknownCause::SavedInWords { words: words.to_owned() }.error_code()
}

/// `JournalRecord::ExecutionReportsUnverified`'s `causes` as serde writes them, under the key `reason`: the codes as
/// they travel. A record written before format 44 holds its words there, read as their one cause.
pub(crate) mod reason_serde {
    use serde::{Deserialize, Deserializer, Serializer};
    use vike_errors::ErrorCode;

    pub(crate) fn serialize<S: Serializer>(causes: &[ErrorCode], s: S) -> Result<S::Ok, S::Error> {
        vike_errors::code_serde::vec::serialize(causes, s)
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<ErrorCode>, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Saved {
            Words(String),
            Causes(#[serde(with = "vike_errors::code_serde::vec")] Vec<ErrorCode>),
        }
        Ok(match Saved::deserialize(d)? {
            Saved::Words(words) => vec![super::reports_unverified_words(&words)],
            Saved::Causes(causes) => causes,
        })
    }
}

/// [`crate::JournalPositionSnapshotAccount::unknown`] as serde writes it: the code as it travels, absent while `None`.
/// A record written before format 44 holds its words there, read as their cause.
pub(crate) mod unknown_serde {
    use serde::{Deserialize, Deserializer, Serializer};
    use vike_errors::ErrorCode;

    pub(crate) fn serialize<S: Serializer>(
        unknown: &Option<ErrorCode>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        vike_errors::code_serde::option::serialize(unknown, s)
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Option<ErrorCode>, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Saved {
            Words(String),
            Cause(#[serde(with = "vike_errors::code_serde")] ErrorCode),
        }
        Ok(Option::<Saved>::deserialize(d)?.map(|saved| match saved {
            Saved::Words(words) => super::position_unknown_words(&words),
            Saved::Cause(cause) => cause,
        }))
    }
}

#[path = "causes_tests.rs"]
#[cfg(test)]
mod causes_tests;
