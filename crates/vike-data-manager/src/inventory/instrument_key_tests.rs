use super::*;
use crate::inventory::build_inventory_tree;
use vike_data::{SeriesCoverage, SeriesId};
use vike_model::SeriesOrigin;
use vike_model::StoreKindId;
use vike_model::Venue;

fn covg() -> SeriesCoverage {
    SeriesCoverage { first_timestamp: 0, last_timestamp: 1, rows: 1, bytes: 1, parts: 1, dates: 1 }
}

/// **The distinction the tree used to lose.** A grouped series and a per-symbol one sharing a
/// name are different instruments on disk; before this they collapsed into ONE node, which made
/// them indistinguishable in the Data Manager and an `InstrumentCoverageKey` lookup impossible.
#[test]
fn a_group_and_a_symbol_of_the_same_name_are_two_nodes() {
    let tree = build_inventory_tree(vec![
        (
            SeriesId::per_symbol(
                StoreKindId::Trade,
                SeriesOrigin::venue(Venue::Polymarket),
                "fam",
                None,
            ),
            covg(),
        ),
        (
            SeriesId::grouped(StoreKindId::Trade, SeriesOrigin::venue(Venue::Polymarket), "fam"),
            covg(),
        ),
    ]);
    assert_eq!(tree.len(), 1, "one venue");
    assert_eq!(tree[0].symbols.len(), 2, "two instruments, not one merged node");
    assert!(tree[0].symbols.iter().any(|s| s.grouped));
    assert!(tree[0].symbols.iter().any(|s| !s.grouped));
    // ...and they produce DIFFERENT keys, so a coverage lookup resolves each correctly.
    let keys: Vec<_> =
        tree[0].symbols.iter().map(|s| instrument_key_of(&tree[0].venue, s).unwrap()).collect();
    assert_ne!(keys[0], keys[1]);
}

/// A plain per-symbol series is `grouped: false` and keys to itself — the ordinary case is
/// unchanged.
#[test]
fn a_plain_series_keys_to_its_own_symbol() {
    let tree = build_inventory_tree(vec![(
        SeriesId::per_symbol(
            StoreKindId::Trade,
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            None,
        ),
        covg(),
    )]);
    let key = instrument_key_of("binance", &tree[0].symbols[0]).expect("an origin word");
    assert_eq!(key.venue, SeriesOrigin::venue(Venue::Binance));
    assert_eq!(key.label, "BTCUSDT");
    assert!(!key.grouped);
}

/// The rendered warning reaches the right instrument through the tree.
#[test]
fn the_label_resolves_through_a_tree_node() {
    let tree = build_inventory_tree(vec![(
        SeriesId::per_symbol(
            StoreKindId::Trade,
            SeriesOrigin::venue(Venue::Polymarket),
            "TOK",
            None,
        ),
        covg(),
    )]);
    let report = vike_data::store::coverage::join_coverage(&[
        (
            SeriesId::per_symbol(
                StoreKindId::Trade,
                SeriesOrigin::venue(Venue::Polymarket),
                "TOK",
                None,
            ),
            vec![1, 2, 3],
        ),
        (
            SeriesId::per_symbol(
                StoreKindId::Quote,
                SeriesOrigin::venue(Venue::Polymarket),
                "TOK",
                None,
            ),
            vec![1],
        ),
    ]);
    let map = partial_days_from_coverage(&report);

    assert_eq!(
        symbol_partial_label(&map, "polymarket", &tree[0].symbols[0]),
        // Days 2 and 3 have trades and no quotes. `book`/`depth` were never recorded here at
        // all, so they are absent rather than missing and are named on no day.
        "2 partial days (quote)"
    );
}
