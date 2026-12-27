//! The store's supersede REFUSAL, told from every other store error.
//!
//! `HistoryStoreDataFusion`'s superseding verbs refuse — whole, writing nothing — when the key they were
//! asked to supersede has been folded by compaction into a multi-key part; `superseding_commits.rs`
//! pins that half, this file the other. A caller that backfills a window chunk by chunk wants to
//! step over THAT refusal and go on, and over nothing else — so it must be able to ask "is this the
//! refusal?" of a [`HistoryStoreError`]. The refusal is its own variant, [`HistoryStoreError::SupersedeRefused`],
//! and [`HistoryStoreError::is_supersede_refusal`] is the one question that reads it. This file pins that the
//! REAL refusal is that variant in both of its shapes, and that no other error is, whatever its words.

use std::assert_matches;
use vike_data::{HistoryStore, HistoryStoreError, TimestampRange};
use vike_model::{SeriesOrigin, StoreKindId, Venue};
use vike_store::{CompactionConfig, HistoryStoreDataFusion};

use crate::common::qt;

/// The venue every series here is written under: a real origin, as every series' venue is.
const VENUE: SeriesOrigin = SeriesOrigin::venue(Venue::Okx);

/// Merge every `date=` partition of the `(VENUE, "S")` quote series that holds two parts or more — the
/// pass background maintenance runs on its own once a date has `min_parts` fragments, here spelled
/// with `min_parts: 2` so two small parts are enough. It is what folds a provisional part into a
/// neighbour's key set.
fn compact(store: &HistoryStoreDataFusion) {
    store
        .compact_series(
            StoreKindId::Quote,
            VENUE.word(),
            "S",
            None,
            &CompactionConfig { min_parts: 2, ..Default::default() },
        )
        .unwrap();
}

/// The refusal in BOTH of the shapes `plan_supersede` words it, each checked to be the shape it
/// claims to be before the predicate is asked — a scenario that quietly produced the other shape
/// would leave one message unpinned and the test green.
///
/// 1. **No exact-match part exists at all**: the provisional key's only occurrence is folded into a
///    multi-key part (one same-day neighbour, `compact`ed together).
/// 2. **Exact-match parts exist too**: a provisional commit whose rows straddle a UTC midnight seals
///    one part per date, all under the one key; compaction folds the first date's part into a
///    neighbour and leaves the second date's alone (a date holding a single part is never merged),
///    so the key occurs both exactly and folded.
#[test]
fn the_store_refusing_a_supersede_is_recognised_in_both_of_its_message_shapes() {
    // Shape 1.
    let dir = tempfile::tempdir().unwrap();
    let store = HistoryStoreDataFusion::open(dir.path()).unwrap();
    store.append_quotes(VENUE, "S", &[qt(0, 1.0)], Some("k1")).unwrap();
    store
        .append_quotes_superseding(VENUE.word(), "S", &[qt(1_000, 1.1)], Some("provisional"), None)
        .unwrap();
    compact(&store);
    let refusal = store
        .append_quotes_superseding(
            VENUE.word(),
            "S",
            &[qt(2_000, 1.2)],
            Some("canonical"),
            Some("provisional"),
        )
        .unwrap_err();
    assert!(
        refusal.to_string().contains("no exact-match part exists"),
        "this scenario is meant to be the FIRST shape: {refusal}"
    );
    assert!(refusal.is_supersede_refusal(), "the first shape was not recognised: {refusal}");

    // Shape 2.
    let dir = tempfile::tempdir().unwrap();
    let store = HistoryStoreDataFusion::open(dir.path()).unwrap();
    store.append_quotes(VENUE, "S", &[qt(500, 0.9)], Some("k1")).unwrap();
    store
        .append_quotes_superseding(
            VENUE.word(),
            "S",
            &[qt(0, 1.0), qt(90_000_000, 1.1)],
            Some("provisional"),
            None,
        )
        .unwrap();
    compact(&store);
    let refusal = store
        .append_quotes_superseding(
            VENUE.word(),
            "S",
            &[qt(2_000, 1.2)],
            Some("canonical"),
            Some("provisional"),
        )
        .unwrap_err();
    assert!(
        refusal.to_string().contains("exact-match part(s) exist"),
        "this scenario is meant to be the SECOND shape: {refusal}"
    );
    assert!(refusal.is_supersede_refusal(), "the second shape was not recognised: {refusal}");

    // A refusal writes nothing, and the store answers the same on a retry — the property that makes
    // stepping over it the right response, and stepping over ANYTHING ELSE the wrong one.
    let again = store
        .append_quotes_superseding(
            VENUE.word(),
            "S",
            &[qt(2_000, 1.2)],
            Some("canonical"),
            Some("provisional"),
        )
        .unwrap_err();
    assert!(again.is_supersede_refusal(), "a retry refused differently: {again}");
    assert_eq!(
        store.scan_quotes(VENUE, "S", TimestampRange::all()).unwrap().len(),
        3,
        "a refusal wrote nothing: the k1 row and the provisional rows, and no canonical one"
    );
}

/// Nothing but the refusal answers `true`. The predicate reads a message, so the two ways it could
/// go wrong are both pinned: a `Query` that is not the refusal must not be taken for it — the store
/// has other `Query` errors, and a real one is built here — and a variant that is not `Query` must
/// not be, even when its text quotes the refusal's own words, because the caller acts on the
/// PREDICATE and a disk error that merely quotes a message is still a disk error.
#[test]
fn nothing_but_the_refusal_is_recognised_as_one() {
    // A real `Query` from the store, and the closest neighbour there is: it comes from the same write
    // verbs, before a byte is written, and is not a refusal to supersede.
    let dir = tempfile::tempdir().unwrap();
    let store = HistoryStoreDataFusion::open(dir.path()).unwrap();
    let hostile = store
        .append_quotes_superseding(
            VENUE.word(),
            "EUR/USD",
            &[qt(0, 1.0)],
            Some("canonical"),
            Some("p"),
        )
        .unwrap_err();
    assert_matches!(
        hostile,
        HistoryStoreError::Query(_),
        "a path-hostile symbol answers a Query: {hostile}"
    );
    assert!(!hostile.is_supersede_refusal(), "a Query that is not the refusal: {hostile}");

    let quoting = "cannot supersede commit key \"k\": a disk that quotes the words";
    assert!(!HistoryStoreError::Io(quoting.to_string()).is_supersede_refusal());
    assert!(!HistoryStoreError::Unsupported(quoting.to_string()).is_supersede_refusal());
    assert!(!HistoryStoreError::Query("hist query blew up".to_string()).is_supersede_refusal());
    assert!(
        !HistoryStoreError::Query(quoting.to_string()).is_supersede_refusal(),
        "the words alone are not the refusal: the variant is"
    );
    let refusal = HistoryStoreError::SupersedeRefused(quoting.to_string());
    assert!(refusal.is_supersede_refusal());
    assert_eq!(refusal.to_string(), format!("hist query: {quoting}"), "worded as a Query is");
}
