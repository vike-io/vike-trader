//! The pins every venue error-code table carries (`test-support` only): the modify wording, the codes the
//! venue-neutral layer once held for the venue, a sample behind every row, and the outcome each order refusal
//! declares against the catalog id its events carried before (`assert_outcomes_kept`).
//!
//! The venue keeps its own code range and its own table; each walk is written here once.

use std::path::Path;

use vike_model::RefusalOrderId;
use vike_model::events::Event;
use vike_utility::errors::FailureOutcome;

use crate::error_kind::{VenueTaxonomy, classify_venue, same_disposition};
use crate::refusals::RefusalBridgeCoreOrder;
use crate::transport::{ErrorKind, VenueApiError};

/// A failed modify through the venue's `modify_failed`: its status-unknown code `unknown` and a code its table
/// does not map are worded as the timeout sentinel is (`RefusalBridgeCoreOrder::ModifyOutcomeUnknown`), keeping the
/// venue's message; `definite`, a refusal row, keeps the venue's words verbatim (`RefusalBridgeCoreOrder::Said`).
/// Compared by the event's typed `error`, whose words are the refusal's byte for byte.
pub fn assert_modify_failed_words_unknown_as_the_sentinel(
    modify_failed: impl Fn(&str, &VenueApiError) -> Event,
    unknown: i64,
    definite: i64,
) {
    let error = |code| match modify_failed(
        "c1",
        &VenueApiError { code, msg: "m".into(), http_status: None },
    ) {
        Event::OrderModifyRejected(r) => r.error.map(vike_errors::NestedError::written),
        other => panic!("expected OrderModifyRejected, got {other:?}"),
    };
    for code in [unknown, 424_242] {
        let want =
            RefusalBridgeCoreOrder::ModifyOutcomeUnknown { words: "m".into() }.checked_error();
        assert_eq!(error(code), want, "{code}");
    }
    assert_eq!(error(definite), RefusalBridgeCoreOrder::Said { words: "m".into() }.checked_error());
}

/// The codes the venue-neutral layer held for this venue until 2026-11-23 (`moved`, each with the kind it gave
/// then) keep their disposition under the venue's table, which alone reads them now: moving a code may sharpen
/// its kind (`-1016` server error → maintenance), never change what a caller does with it.
pub fn assert_keeps_the_moved_seed_dispositions(
    taxonomy: &VenueTaxonomy,
    moved: &[(i64, ErrorKind)],
) {
    for &(code, was) in moved {
        let now = classify_venue(
            Some(taxonomy),
            &VenueApiError { code, msg: String::new(), http_status: None },
        );
        assert!(
            same_disposition(now, was),
            "{} {code}: {now} changes the disposition the shared seed gave it ({was})",
            taxonomy.venue
        );
    }
}

/// One venue answer a table row is proved on: its code and words as the venue sent them, and the file of this
/// repository (repository-root relative) that keeps the capture, a recorded fixture or a test pinning a reply
/// measured on the venue.
#[derive(Debug, Clone, Copy)]
pub struct RowSample {
    pub code: i64,
    pub words: &'static str,
    pub recorded_in: &'static str,
}

/// Every row of `taxonomy`'s `by_code` among `codes` is proved by one of `samples` or named in
/// `without_sample`, never both, and `without_sample` names rows only; each sample's file holds its code and its
/// words (compared on letters and digits, so a line-wrapped quote still counts) and the sample classifies to its
/// row's own kind. `root` is the repository root the samples' paths are read under (the venue's test passes it).
pub fn assert_every_row_has_a_sample(
    taxonomy: &VenueTaxonomy,
    root: &Path,
    codes: impl IntoIterator<Item = i64>,
    samples: &[RowSample],
    without_sample: &[i64],
) {
    let venue = taxonomy.venue;
    let letters = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).collect::<String>();
    for s in samples {
        let answer = VenueApiError { code: s.code, msg: s.words.to_string(), http_status: None };
        assert_eq!(
            (taxonomy.by_code)(s.code),
            Some(classify_venue(Some(taxonomy), &answer)),
            "{venue} {}: a sample lands on its row's own kind (and a sampled code has a row)",
            s.code
        );
        let file = std::fs::read_to_string(root.join(s.recorded_in));
        assert!(file.is_ok(), "{venue} {}: {}: {file:?}", s.code, s.recorded_in);
        let file = file.unwrap_or_default();
        assert!(file.contains(&s.code.to_string()), "{venue} {}: not in {}", s.code, s.recorded_in);
        assert!(
            letters(&file).contains(&letters(s.words)),
            "{venue} {}: {:?} not in {}",
            s.code,
            s.words,
            s.recorded_in
        );
    }
    let mut rows = 0;
    for code in codes {
        let listed = without_sample.contains(&code);
        if (taxonomy.by_code)(code).is_none() {
            assert!(!listed, "{venue} {code}: listed but has no row");
            continue;
        }
        rows += 1;
        let sampled = samples.iter().any(|s| s.code == code);
        assert!(!(sampled && listed), "{venue} {code}: sampled, so off the no-sample list");
        assert!(
            sampled || listed,
            "{venue} {code}: a row with no sample and not on the no-sample list"
        );
    }
    assert_eq!(
        rows,
        samples.len() + without_sample.len(),
        "{venue}: a code outside the walked range"
    );
}

/// **What an order event's catalog id said its call DID** (`FailureOutcome`, "what a failed write did"), by the id's
/// own doc (`vike_model::RefusalOrder`): nothing left (`order.not_sent`; `order.venue_capability`, "refused before
/// anything was sent"; `order.journal_cannot_write`) is NOT SENT, a call that may have reached the venue OUTCOME
/// UNKNOWN, the venue's or the node's own no (`order.venue_refused`, `order.amend_refused`) REFUSED. No event carries
/// the id any more (SPEC_NO_TEXT §5, the 4c step), so its error's declared outcome must say the same.
#[must_use]
pub fn outcome_of_refusal_id(id: RefusalOrderId) -> FailureOutcome {
    match id {
        RefusalOrderId::NotSent
        | RefusalOrderId::VenueCapability
        | RefusalOrderId::JournalCannotWrite => FailureOutcome::NotSent,
        RefusalOrderId::OutcomeUnknown => FailureOutcome::OutcomeUnknown,
        RefusalOrderId::VenueRefused | RefusalOrderId::ModifyRefused => FailureOutcome::Refused,
    }
}

/// Every row `(id word, its declared failure_outcome(), the catalog id its events carried before)`: the error says
/// what the id said ([`outcome_of_refusal_id`]). A venue's "not now" (`NotNow`) is its refusal made precise, so it
/// keeps `order.venue_refused`'s meaning: nothing happened at the venue.
pub fn assert_outcomes_kept(rows: &[(&str, FailureOutcome, RefusalOrderId)]) {
    let wrong: Vec<_> = rows
        .iter()
        .filter(|(_, declared, was)| {
            let said = outcome_of_refusal_id(*was);
            *declared != said
                && !(*declared == FailureOutcome::NotNow && *was == RefusalOrderId::VenueRefused)
        })
        .map(|(word, declared, was)| {
            format!("{word}: declares {declared:?}, its events said {}", was.word())
        })
        .collect();
    assert!(
        wrong.is_empty(),
        "an error's outcome differs from the id it replaced:\n{}",
        wrong.join("\n")
    );
}
