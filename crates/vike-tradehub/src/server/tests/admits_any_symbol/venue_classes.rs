//! The four classes of venue: every roster venue has a symbol rule, and an `Admits` venue's reconcile client reads what it admits.

use super::*;

/// **Every roster venue is classified.** A new venue lands in none of the four and this fails, so
/// whoever adds it reads its adapter's order builder and decides, instead of the venue silently
/// defaulting to "not refused".
#[test]
fn every_roster_venue_has_a_symbol_rule() {
    let mut classified: Vec<&str> = ADMITS
        .iter()
        .chain(MOUNTED_ONLY.iter())
        .chain(PER_ORDER.iter())
        .chain(PER_ORDER_UNSAFE.iter())
        .copied()
        .collect();
    classified.sort_unstable();
    let mut roster: Vec<&str> = vike_model::VENUES.to_vec();
    roster.sort_unstable();
    assert_eq!(classified, roster);
    let of = |want: fn(&VenueSymbolRule) -> bool| {
        let mut v: Vec<&str> =
            SYMBOL_RULES.iter().filter(|(_, r)| want(r)).map(|(venue, _)| *venue).collect();
        v.sort_unstable();
        v
    };
    let sorted = |mut v: Vec<&'static str>| {
        v.sort_unstable();
        v
    };
    assert_eq!(of(|r| matches!(r, VenueSymbolRule::Admits(_))), sorted(ADMITS.to_vec()));
    assert_eq!(of(|r| matches!(r, VenueSymbolRule::MountedOnly(_))), sorted(MOUNTED_ONLY.to_vec()));
    assert_eq!(of(|r| matches!(r, VenueSymbolRule::PerOrder)), sorted(PER_ORDER.to_vec()));
    assert_eq!(
        of(|r| matches!(r, VenueSymbolRule::PerOrderUnsafe(_))),
        sorted(PER_ORDER_UNSAFE.to_vec())
    );
    assert_eq!(SYMBOL_RULES.len(), roster.len(), "one row per roster venue");
}

/// **An `Admits` venue's lease claims what its daemon client reads, and dukascopy's is not listed.**
/// (fxcm's reconcile client was a gap until its price lane made an admitted pair reachable: it now
/// parses its whole-account Orders and Trades snapshots once per told pair, so a lost-reply market order or a
/// restart with a position open on an admitted pair is booked by reconcile, not left to the engine's flat view.
/// okx's was the other until it read each told instrument with that instrument's own `ctVal`:
/// `crates/bridges/okx/tests/offline/reconcile_admitted.rs`.)
/// The node mirrors the symbols it told the daemon (`ReconcileClientGateway::admitted_symbols`) only
/// for the venues in `RECONCILE_READS_ADMITTED`; any other claims none, so the restore planner holds its orders
/// on an admitted symbol. A new `Admits` venue fails here until someone decides which side it is on.
/// dukascopy's is a CHOICE, not an absence: its reconcile client (`Wiring::SidecarExecutionReconcile`) pulls the whole account's
/// orders and positions from the sidecar, so its reads span every symbol, but it keeps no admitted list to name them and
/// it cannot name a restored take-profit across a gatewayhub restart, so the restore planner is left to HOLD its orders on an
/// admitted symbol instead of retiring them (`crates/bridges/dukascopy/CLAUDE.md`'s reconcile leg).
#[test]
fn an_admits_venue_is_either_read_by_its_reconcile_client_or_a_known_gap() {
    use vike_gatewayhub_client::trade::RECONCILE_READS_ADMITTED;
    let mut admits: Vec<&str> = ADMITS.to_vec();
    admits.retain(|v| !RECONCILE_READS_ADMITTED.contains(v));
    assert_eq!(
        admits,
        ["dukascopy"],
        "dukascopy's reconcile client names no admitted symbols, on purpose (okx's and fxcm's read every admitted \
         instrument: `crates/bridges/okx/tests/offline/reconcile_admitted.rs`, fxcm's `recon_client.rs`'s \
         `every_pass_reads_the_admitted_pairs_...`)"
    );
    assert!(RECONCILE_READS_ADMITTED.iter().all(|v| ADMITS.contains(v)));
}
