//! `venues.json`: roster-complete, schema-complete, and the modify pair explained.

use vike_docs::venues_value;
use vike_model::VENUES;

use super::{ids, object_keys};

/// The per-record top-level keys, the `capabilities` keys, and the `tif` keys — the SCHEMA the module doc
/// promises. Asserted as exact SETS (not subsets) so a silently dropped OR silently added field is
/// loud here; a deliberate schema change edits this list beside `SCHEMA_VERSION`. Spelled sorted,
/// and [`object_keys`] sorts what it collects: key ORDER is deliberately outside the contract —
/// serde_json's map flavor flips with `preserve_order` (which the workspace's DataFusion crates
/// enabled through feature unification, whenever they shared a build with vike-docs, up to
/// datafusion 55.1.0; nothing in `Cargo.lock` does since 55.2.0), so an order assertion would
/// pass standalone and fail in the roster lane, or vice versa, the day a dependency turns it on.
const RECORD_KEYS: &[&str] = &[
    "attribution",
    "caps",
    "fees",
    "id",
    "margin",
    "modify_semantics",
    "modify_semantics_note",
    "tif",
    "wiring",
];
const CAPABILITIES_KEYS: &[&str] = &[
    "accepted_tifs",
    "backfill_bars",
    "backfill_ticks",
    "default_margin_mode",
    "live_data",
    "margin_modes",
    "max_batch",
    "order_attributes",
    "percent_trail_kinds",
    "reduce_only_kinds",
    "supported_order_kinds",
    "supported_tifs",
    "supports_combo",
    "supports_display_qty",
    "supports_modify",
    "supports_native_batch",
    "supports_post_only",
    "supports_reduce_only",
    "trigger_types",
];
const MARGIN_KEYS: &[&str] = &["isolated_wallet_adjustable", "offered_modes", "switch_mechanism"];
const TIME_IN_FORCE_KEYS: &[&str] =
    &["at_close", "at_open", "day", "fok", "gtc", "gtd", "ioc", "post_only"];

/// Every roster venue appears in `venues.json` exactly once, in roster order.
#[test]
fn every_roster_venue_appears_in_venues_json() {
    let venues = venues_value();
    assert_eq!(ids(&venues, "id"), VENUES.to_vec(), "one record per roster venue, in roster order");
}

/// Every record carries the full schema: the top-level keys, the caps/margin sub-objects, every
/// TIF entry (each a tagged object), and non-empty tagged `fees`/`attribution` objects.
#[test]
fn every_record_has_all_fields() {
    let venues = venues_value();
    for record in venues.as_array().expect("array") {
        let id = record["id"].as_str().expect("id");
        assert_eq!(object_keys(record, id), RECORD_KEYS, "{id}: record keys");
        assert_eq!(object_keys(&record["caps"], id), CAPABILITIES_KEYS, "{id}: caps keys");
        assert_eq!(object_keys(&record["margin"], id), MARGIN_KEYS, "{id}: margin keys");
        assert_eq!(object_keys(&record["tif"], id), TIME_IN_FORCE_KEYS, "{id}: tif keys");
        for tif in TIME_IN_FORCE_KEYS {
            let entry = &record["tif"][tif];
            assert!(entry["outcome"].is_string(), "{id}: tif.{tif} has no outcome tag: {entry}");
        }
        for tagged in ["fees", "attribution"] {
            assert!(
                record[tagged]["kind"].is_string(),
                "{id}: {tagged} has no kind tag: {}",
                record[tagged]
            );
        }
        assert!(record["wiring"].is_string(), "{id}: wiring is a string");
        assert!(record["modify_semantics"].is_string(), "{id}: modify_semantics is a string");
    }
}

/// The attributes wave's two axes (`capabilities.order_attributes`, `capabilities.percent_trail_kinds`, ADDED to the
/// released asset, which only gains fields) render word for word as each venue's row says, an empty
/// array where the row lists none.
#[test]
fn the_attribute_and_percent_trail_axes_render_as_their_rows() {
    for record in venues_value().as_array().expect("array") {
        let id = record["id"].as_str().expect("id");
        let capabilities = vike_venues::capabilities_for(
            vike_model::Venue::from_word(id).expect("a roster venue"),
        );
        let rendered = &record["caps"];
        assert_eq!(
            rendered["order_attributes"],
            serde_json::json!(capabilities.order_attributes.words()),
            "{id}"
        );
        assert_eq!(
            rendered["percent_trail_kinds"],
            serde_json::json!(capabilities.percent_trail_kinds.words()),
            "{id}"
        );
    }
}

/// ⚠ **THE TWO MODIFY FIELDS CANNOT CONTRADICT EACH OTHER UNEXPLAINED.** `capabilities.supports_modify`
/// (does a modify exist at all) and `modify_semantics` (what its quantity MEANS) are rendered from
/// two different tables, and this record is where they are flattened into one view — so this export
/// is where an unexplained pair becomes a reader's problem. It already has: a generated per-venue
/// page read `modify_semantics` FIRST and told the reader modifying was supported on a venue whose
/// own exported caps row says it is not.
///
/// `vike_venues::venue_modify`'s `modify_semantics_agrees_with_venue_capabilities_supports_modify` gates the
/// same pairing over the TABLES. This is deliberately not that test moved: it gates the rendered
/// JSON, which is the artifact the pages read, and it gates the half the model test cannot see —
/// that the note is present exactly when it is needed. A model-side exception list with no rendered
/// counterpart is how the pair reached a page as a bare contradiction in the first place.
///
/// Both directions, so neither an unexplained contradiction nor a stale explanation can ship:
///
/// * COHERENT — `supports_modify: false` with `"unsupported"`, or `supports_modify: true` with
///   anything but `"unsupported"` — the note MUST be `null`. A note left behind after the tables
///   were reconciled ships an explanation for a contradiction that is no longer there.
/// * INCOHERENT — any other pair — the note MUST be a non-empty string. This is the assertion that
///   would have caught the finding: the pair is allowed to exist (ibkr's backend split is real),
///   but never bare.
#[test]
fn an_incoherent_modify_pair_is_explained_and_a_coherent_one_is_not() {
    let venues = venues_value();
    let records = venues.as_array().expect("array");
    assert_eq!(records.len(), VENUES.len(), "one record per roster venue");
    let mut explained = 0_usize;
    for record in records {
        let id = record["id"].as_str().expect("id");
        let modifiable = record["caps"]["supports_modify"]
            .as_bool()
            .unwrap_or_else(|| panic!("{id}: caps.supports_modify is a bool"));
        let sem = record["modify_semantics"].as_str().expect("modify_semantics");
        let note = &record["modify_semantics_note"];
        // "unsupported" is the ONLY modify_semantics value that means "no modify leaves the process",
        // so it is exactly the value that may sit beside supports_modify: false.
        let coherent = modifiable != (sem == "unsupported");
        if coherent {
            assert!(
                note.is_null(),
                "{id}: caps.supports_modify={modifiable} and modify_semantics={sem:?} agree, so \
                 modify_semantics_note must be null — delete the venue_modify CAPABILITIES_DISAGREEMENTS row \
                 it is rendered from; got {note}"
            );
        } else {
            let why = note.as_str().unwrap_or_else(|| {
                panic!(
                    "{id}: caps.supports_modify={modifiable} contradicts modify_semantics={sem:?} \
                     with NO modify_semantics_note. A consumer flattening these two fields cannot \
                     see the backend axis that makes the pair legitimate, and reads it as a bug. \
                     Either fix whichever value is wrong, or declare the disagreement in \
                     vike_venues::venue_modify's CAPABILITIES_DISAGREEMENTS with its reason."
                )
            });
            assert!(!why.trim().is_empty(), "{id}: modify_semantics_note is blank");
            explained += 1;
        }
    }
    // The exception list is a RATCHET in spirit: every explained pair is a venue whose two tables
    // disagree, and that set should shrink as evidence lands, never quietly grow. Spelled as an
    // upper bound naming today's one so a second one is a deliberate edit here.
    assert!(
        explained <= 1,
        "{explained} venues now render a contradictory modify pair (was 1: ibkr's socket/cpapi \
         backend split). Each new one needs its reason read, not just a CAPABILITIES_DISAGREEMENTS row."
    );
}
