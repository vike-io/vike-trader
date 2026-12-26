//! The grid-source partition over the REAL registry. It lived in
//! `crates/vike-tradehub-core/src/symbol_grid_tests.rs` until the venue-adapter contract finished
//! (docs/decisions/0096): each row is a bridge's declaration now, and only the crate holding the
//! registry can read all of them.

use crate::optional_venues_absent::REGISTRY;
use vike_gatewayhub::trade::adapters::symbol_grid::declared_grid_source;
use vike_model::GridSource;

/// Every roster venue is CLASSIFIED — the capability-map completeness gate. A new bridge crate
/// joining `vike_model::VENUES` must state where its arm's per-symbol grid comes from (even
/// when the answer equals the fallback), rather than silently riding `NoGrid`.
///
/// NON-VACUOUS in the direction that matters: `declared_grid_source` has a catch-all `_` arm,
/// so a missing row could never be caught by exhaustiveness. This asserts the NAMED partition
/// instead — the `InHand` set is spelled out here, so an arm that stops holding its table in
/// hand (or a new one that starts) turns this red.
#[test]
fn every_roster_venue_declares_a_grid_source() {
    let sorted = |want: GridSource| {
        let mut v: Vec<&str> = vike_model::VENUES
            .iter()
            .copied()
            .filter(|venue| declared_grid_source(REGISTRY, venue) == want)
            .collect();
        v.sort_unstable(); // roster ORDER is not the subject here; membership is
        v
    };
    assert_eq!(
        sorted(GridSource::InHand),
        vec!["ctrader", "hyperliquid"],
        "exactly these arms hold a whole-venue instrument table at mount time; adding one is a \
             deliberate change to what make_engine_with_legs wires"
    );
    // …and no roster venue is unclassified by accident: the PerSymbolFetch family is named too,
    // so the remainder is a DECLARED `NoGrid` set rather than an assumed one.
    assert_eq!(
        sorted(GridSource::PerSymbolFetch),
        vec!["aster", "binance", "bybit", "deribit", "okx"],
        "these arms read the mounted symbol's grid alone, by a symbol-scoped blocking pre-fetch, \
             and grid no declared leg themselves"
    );
    // …so a leg of theirs is gridded by the gatewayhub, from the datahub's row (decision 0337; the
    // owner's rule of 2026-12-22, every venue whose grid it reads), never on the mounted symbol's
    // scalars on a lane with facts.
    let starts_on_rows = |venue: &&str| {
        let venue = vike_model::Venue::from_word(venue).expect("a roster venue");
        vike_gatewayhub::trade::adapters::grid_start::starts_on_datahub_rows(venue)
    };
    let fall_back: Vec<&str> = sorted(GridSource::PerSymbolFetch)
        .into_iter()
        .filter(|venue| !starts_on_rows(venue))
        .collect();
    assert!(
        fall_back.is_empty(),
        "the gatewayhub gives each of these a declared leg's row: {fall_back:?}"
    );
    // ibkr is `NoGrid` here and in its bridge (its start reads the contract's multiplier alone). The table this module
    // takes registers it `FeatureAbsent`, and
    // a build without the bridge answers generic, venue-free facts
    // (`crates/vike-gatewayhub/src/trade/adapters/registry.rs`'s `ABSENT_BOOK`, and `NoGrid`). The real row is pinned
    // by `crates/bridges/vike-ibkr/src/adapter/tests/demo.rs`'s
    // `the_declaration_is_the_rows_the_tradehub_core_carried`.
    assert_eq!(
        sorted(GridSource::NoGrid),
        vec!["alpaca", "dukascopy", "fxcm", "ibkr", "ig", "oanda", "polymarket"],
        "these arms fetch no grid of the mounted symbol either, so a leg inherits nothing from the mount"
    );
    // …and the gatewayhub starts their mounted symbol and legs on the datahub's rows too, read
    // through the account's facts, all but polymarket's (its bridge's own read).
    let ungridded: Vec<&str> =
        sorted(GridSource::NoGrid).into_iter().filter(|venue| !starts_on_rows(venue)).collect();
    assert_eq!(ungridded, vec!["polymarket"], "the gatewayhub reads no grid of these");
    // vike:new-venue:note add "{venue}" to the sorted vec above that matches the grid source its start DECLARES (a scaffolded start declares `NoGrid`) — this assertion compares against a SORTED literal, so the scaffold cannot append the row for you: crates/vike-gatewayhub/tests/trade_roster/mount_roster/symbol_grid.rs's `every_roster_venue_declares_a_grid_source`
}
