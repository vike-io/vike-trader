//! The two cause catalogs (journal format 44): each variant renders back to its words through its code (the gate a
//! screen relies on), the words are the ones the record held before the step, byte for byte, and a record written in
//! words reads as their `SavedInWords` cause through serde too (the named 34..=38 and JSON 31..=33 readers).

use super::{
    JournalPositionUnknownCause, JournalReportsUnverifiedCause, position_unknown_words,
    reports_unverified_words,
};

/// **Every cause renders back from its code to the words its producer wrote before format 44**, byte for byte.
#[test]
fn every_cause_renders_back_to_the_words_it_replaced() {
    let unverified = [
        (
            JournalReportsUnverifiedCause::RefoldedNothing { why: "no tail".into() },
            "the restore refolded nothing (no tail)",
        ),
        (
            JournalReportsUnverifiedCause::TornTailNotRefolded,
            "the torn journal's readable records were not refolded",
        ),
        (
            JournalReportsUnverifiedCause::NoCheckpoint,
            "the journal holds no checkpoint to refold from",
        ),
        (
            JournalReportsUnverifiedCause::MovedAsideBroken { cause: "check_mismatch" },
            "the journal was moved aside broken (check_mismatch)",
        ),
        (JournalReportsUnverifiedCause::RegeneratedNothing, "the restore regenerated nothing"),
        (
            JournalReportsUnverifiedCause::WatchdogTicks { count: 2 },
            "2 watchdog tick(s) the restore does not replay",
        ),
        (
            JournalReportsUnverifiedCause::OutsideBase { count: 1 },
            "1 report(s) on orders outside the restore's base, whose state after the event is not known",
        ),
        (
            JournalReportsUnverifiedCause::Unplaced { count: 3 },
            "3 report(s) the refold could not place in the journal",
        ),
        (
            JournalReportsUnverifiedCause::MarketData { count: 4 },
            "4 order(s) decided on market data the journal does not hold (a mark, a price or a book)",
        ),
        (
            JournalReportsUnverifiedCause::SavedInWords { words: "anything, as it was".into() },
            "anything, as it was",
        ),
    ];
    for (cause, words) in &unverified {
        assert_eq!(cause.to_string(), *words);
        assert_eq!(cause.checked_error(), Some(cause.error_code()), "{cause:?} renders back");
    }
    let unknown = [
        (
            JournalPositionUnknownCause::NoEarlierBook { why: "fresh".into() },
            "the journal holds no earlier book (fresh)",
        ),
        (
            JournalPositionUnknownCause::TailNotFolded { why: "off".into() },
            "the boot restore did not fold the journal's tail (off)",
        ),
        (
            JournalPositionUnknownCause::TornTail,
            "the boot restore read a torn journal tail it could not refold",
        ),
        (
            JournalPositionUnknownCause::MovedAside,
            "the journal could not be read and was moved aside, so no earlier book was restored",
        ),
        (
            JournalPositionUnknownCause::NoJournaledBook,
            "the journal holds no book of this account that the boot restored, so its venue positions are not \
             known",
        ),
        (
            JournalPositionUnknownCause::NotRunning { reason: "no keys".into() },
            "no engine runs the account (no keys)",
        ),
        (
            JournalPositionUnknownCause::SavedInWords { words: "anything, as it was".into() },
            "anything, as it was",
        ),
    ];
    for (cause, words) in &unknown {
        assert_eq!(cause.to_string(), *words);
        assert_eq!(cause.checked_error(), Some(cause.error_code()), "{cause:?} renders back");
    }
}

/// **A record written in words reads as their cause through serde, and a cause round-trips**: the key stays `reason`
/// (a list of codes since format 44, a text before), and an unknown account's `unknown` (a code, a text before).
#[test]
fn serde_reads_words_as_their_cause_and_round_trips_a_code() {
    let words = serde_json::json!({"ExecutionReportsUnverified": {
        "sequence": 3, "now_ms": 4, "journal_id": "ab", "after_sequence": 1, "through_sequence": 2,
        "reason": "the refold failed",
    }});
    let record: crate::JournalRecord = serde_json::from_value(words).expect("a v33 record");
    let crate::JournalRecord::ExecutionReportsUnverified { causes, .. } = &record else {
        panic!("{record:?}")
    };
    assert_eq!(causes, &[reports_unverified_words("the refold failed")]);
    let again = serde_json::to_value(&record).expect("serializes");
    let back: crate::JournalRecord = serde_json::from_value(again).expect("reads back");
    let crate::JournalRecord::ExecutionReportsUnverified { causes: back, .. } = back else {
        panic!("an unverified window")
    };
    assert_eq!(&back, causes);

    let account =
        serde_json::json!({"venue": "bybit", "account": "DEFAULT", "unknown": "no earlier book"});
    let account: crate::JournalPositionSnapshotAccount =
        serde_json::from_value(account).expect("a v33 account");
    assert_eq!(account.unknown, Some(position_unknown_words("no earlier book")));
    let coded = crate::JournalPositionSnapshotAccount {
        unknown: Some(JournalPositionUnknownCause::MovedAside.error_code()),
        ..account
    };
    let back: crate::JournalPositionSnapshotAccount =
        serde_json::from_value(serde_json::to_value(&coded).expect("serializes"))
            .expect("reads back");
    assert_eq!(back, coded);
    let flat = crate::JournalPositionSnapshotAccount { unknown: None, ..coded };
    let named = serde_json::to_value(&flat).expect("serializes");
    assert!(named.get("unknown").is_none(), "a known account writes no key: {named}");
}
