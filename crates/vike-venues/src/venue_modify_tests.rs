use super::*;

/// Every registry venue paired with its declared const — the completeness test below asserts
    /// this covers `vike_model::VENUES` exactly.
    ///
    /// `#[rustfmt::skip]`: a `just new-venue` marker at the TAIL of a bracketed literal is
    /// re-indented by rustfmt once a row ending in a trailing `//` comment is generated above it,
    /// which defeats `--remove`. Gated by `crates/vike-ops/tests/venues/new_venue_gate/rustfmt_rule.rs`'s
    /// `a_trailing_comment_marker_is_rustfmt_skipped_unless_a_recognised_sibling_follows`.
    #[rustfmt::skip]
    const MATRIX: &[(&str, ModifySemantics)] = &[
        ("binance", BINANCE),
        ("bybit", BYBIT),
        ("okx", OKX),
        ("deribit", DERIBIT),
        ("oanda", OANDA),
        ("ig", IG),
        ("fxcm", FXCM),
        ("dukascopy", DUKASCOPY),
        ("polymarket", POLYMARKET),
        ("ibkr", IBKR),
        ("ctrader", CTRADER),
        ("alpaca", ALPACA),
        ("aster", ASTER),
        ("hyperliquid", HYPERLIQUID),
        // vike:new-venue:row ("{venue}", {VENUE}), // TODO(new-venue: {venue}): declared-row completeness
    ];

/// The full matrix, pinned verbatim (the `venue_margin_support` idiom). Any drift in a row is
/// loud here — and a row moving INTO `InPlaceTotal` is the only kind of drift that can change
/// an admit/deny verdict anywhere.
#[test]
fn modify_matrix_is_pinned() {
    use ModifySemantics::{CancelReplace, InPlaceTotal, Unknown, Unsupported};
    #[rustfmt::skip]
        let rows: &[(&str, ModifySemantics)] = &[
            // in-place modify: the qty is the order's new TOTAL, executions stay attached
            ("binance",     InPlaceTotal),
            ("okx",         InPlaceTotal),
            ("bybit",       InPlaceTotal),
            // native cancel-replace (proven from the adapter's own new-oid swap)
            ("hyperliquid", CancelReplace),
            // order REPLACE: the venue cancels the order and rests a new one under a new venue id
            ("oanda",       CancelReplace),
            // modifiable, convention NOT established — held conservative
            ("aster",       Unknown),
            ("ctrader",     Unknown),
            ("ibkr",        Unknown),
            // an in-place edit of a pending JForex order (setOpenPrice / setRequestedAmount)
            ("dukascopy",   Unknown),
            // price-only PUT of a resting order: caps say it modifies, the partial-fill convention is unmeasured
            ("ig",          Unknown),
            // `private/edit` of a resting limit order: modifiable, the partial-fill convention is unmeasured
            ("deribit",     Unknown),
            // price-only EditOrder of a resting entry, same stance as ig
            ("fxcm",        Unknown),
            // no native modify at all (the ExecutionClient default no-op)
            ("polymarket",  Unsupported),
            ("alpaca",      Unsupported),
            // vike:new-venue:row ("{venue}",  Unsupported), // TODO(new-venue: {venue}): move with the const above
        ];
    for (venue, want) in rows {
        assert_eq!(modify_semantics(crate::venue_of(venue)), *want, "{venue}");
    }
    assert_eq!(rows.len(), MATRIX.len(), "matrix test row count == registry size");
}

/// Completeness vs the canonical roster: every `vike_model::VENUES` entry has a NAMED
/// declared row, and the registry serves exactly it. Adding a venue fails here until its row
/// exists — including when the honest answer is [`ModifySemantics::Unknown`], which must be
/// DECLARED rather than inherited from the fallback arm.
#[test]
fn every_roster_venue_has_a_declared_row() {
    assert_eq!(MATRIX.len(), vike_model::VENUES.len(), "one declared row per roster venue");
    for &v in vike_model::VENUES {
        let (_, want) = MATRIX
            .iter()
            .find(|(rv, _)| *rv == v)
            .unwrap_or_else(|| panic!("no ModifySemantics row declared for roster venue {v}"));
        assert_eq!(
            modify_semantics(crate::venue_of(v)),
            *want,
            "{v}: registry must serve its declared row"
        );
    }
}

/// THE SAFETY PROPERTY, stated as a test rather than as prose: exactly one variant subtracts
/// anything, so a row misclassified among the other three cannot move a single verdict. This is
/// what makes an `Unknown` row cost nothing and an `InPlaceTotal` row the only one needing
/// evidence.
#[test]
fn only_in_place_total_subtracts_anything() {
    assert_eq!(ModifySemantics::InPlaceTotal.already_in_position(4.0), 4.0);
    for s in [
        ModifySemantics::CancelReplace,
        ModifySemantics::InPlaceRemaining,
        ModifySemantics::Unsupported,
        ModifySemantics::Unknown,
    ] {
        assert_eq!(s.already_in_position(4.0), 0.0, "{s:?} must keep today's arithmetic");
    }
}

/// [`ModifySemantics::InPlaceRemaining`] is a CLIENT-declared row, never a venue one: the paper
/// exchange is the only thing in this workspace that implements it. A venue string that started
/// resolving to it would mean somebody keyed a client fact onto the venue axis.
#[test]
fn the_registry_never_serves_the_client_only_row() {
    for &v in vike_model::VENUES {
        assert_ne!(
            modify_semantics(crate::venue_of(v)),
            ModifySemantics::InPlaceRemaining,
            "{v}: InPlaceRemaining is declared by the CLIENT, not by this table"
        );
    }
    for v in [Venue::Sim, Venue::User] {
        assert_ne!(modify_semantics(v), ModifySemantics::InPlaceRemaining, "{v}");
    }
}

/// A garbage `filled_qty` yields `0.0` — the conservative answer — rather than propagating.
/// A NaN subtracted from an order qty makes `projected > cap` FALSE, which would vacate the
/// ceiling this value exists to tighten.
#[test]
fn a_non_finite_or_negative_filled_quantity_subtracts_nothing() {
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -1.0, -0.0, 0.0] {
        assert_eq!(
            ModifySemantics::InPlaceTotal.already_in_position(bad),
            0.0,
            "filled_qty {bad} must subtract nothing"
        );
    }
}

/// An unrecognised venue is [`ModifySemantics::Unknown`], i.e. byte-identical to the behaviour
/// before this table existed. ⚠ This is NOT the paper-mount story: a paper mount carries the
/// REAL venue string (`vike_tradehub_core::make_engine`), so it never reaches this arm — see
/// `the_registry_never_serves_the_client_only_row` and the module doc.
#[test]
fn an_unknown_venue_is_conservative() {
    for v in [Venue::Sim, Venue::User] {
        assert_eq!(modify_semantics(v), ModifySemantics::Unknown, "{v}");
        assert_eq!(modify_semantics(v).already_in_position(9.0), 0.0, "{v}");
    }
    assert_eq!(ModifySemantics::default(), ModifySemantics::Unknown);
}

/// The in-place set is exactly the three venues whose vendor doc speaks to the partially-filled
/// case. Spelled as an explicit both-directions assertion so that adding a fourth venue to the
/// anti-conservative arm cannot be a one-line diff nobody notices.
#[test]
fn the_in_place_set_is_exactly_the_evidence_backed_three() {
    let in_place: Vec<&str> = vike_model::VENUES
        .iter()
        .copied()
        .filter(|v| modify_semantics(crate::venue_of(v)) == ModifySemantics::InPlaceTotal)
        .collect();
    assert_eq!(in_place, vec!["binance", "bybit", "okx"]);
}

/// ⚠ **THE SECOND TABLE ON THIS AXIS.** `crate::venue_caps`'s `supports_modify` already declares
/// per venue whether a modify exists at all, and nothing tied the two together — the exact shape
/// this tree has been burned by (`capabilities.rs` drifted three times while every declaration-pinning
/// test stayed green). So they are cross-checked, BOTH directions:
///
/// * `supports_modify == false` ⇒ [`ModifySemantics::Unsupported`] — there is no convention to
///   declare when no modify leaves the process;
/// * `supports_modify == true` ⇒ anything BUT `Unsupported` — a venue that modifies has a
///   convention, even when the honest value for it is `Unknown`.
///
/// [`CAPABILITIES_DISAGREEMENTS`] is the declared-exception list, and it exists because the two tables
/// are keyed differently: `capabilities_for` resolves a per-BACKEND row this table has no axis for.
#[test]
fn modify_semantics_agrees_with_venue_capabilities_supports_modify() {
    for &v in vike_model::VENUES {
        let sem = modify_semantics(crate::venue_of(v));
        let modifiable = crate::venue_caps::capabilities_for(crate::venue_of(v)).supports_modify;
        if CAPABILITIES_DISAGREEMENTS.iter().any(|(rv, _)| *rv == v) {
            assert!(
                !modifiable && sem != ModifySemantics::Unsupported,
                "{v}: declared as a caps disagreement, but the tables now agree — delete the \
                     CAPS_DISAGREEMENTS row"
            );
            continue;
        }
        if modifiable {
            assert_ne!(
                sem,
                ModifySemantics::Unsupported,
                "{v}: venue_caps says it modifies, so its modify convention cannot be Unsupported"
            );
        } else {
            assert_eq!(
                sem,
                ModifySemantics::Unsupported,
                "{v}: venue_caps says it has no modify, so there is no convention to declare"
            );
        }
    }
}

/// [`CAPABILITIES_DISAGREEMENTS`] is well-formed: every row names a ROSTER venue (a typo'd id would
/// silently exempt nothing while looking like a granted exception), carries a non-empty reason
/// — the string a consumer RENDERS, so an empty one ships a blank explanation to a reader — and
/// names each venue once, so `modify_capabilities_note`'s first-match lookup cannot hide a second row.
#[test]
fn every_declared_disagreement_names_a_roster_venue_once_with_a_reason() {
    for (v, why) in CAPABILITIES_DISAGREEMENTS {
        assert!(vike_model::VENUES.contains(v), "{v}: not a roster venue");
        assert!(!why.trim().is_empty(), "{v}: a disagreement row must carry its reason");
        assert_eq!(
            CAPABILITIES_DISAGREEMENTS.iter().filter(|(rv, _)| rv == v).count(),
            1,
            "{v}: declared twice — modify_caps_note would serve only the first"
        );
    }
}

/// [`modify_capabilities_note`] is exactly [`CAPABILITIES_DISAGREEMENTS`] as a lookup — `Some(reason)` for a
/// declared row and `None` for every other venue, roster or not. This is the accessor the
/// docs-data export renders through, so "the tables agree" and "nobody wrote the reason down"
/// must not be the same answer.
#[test]
fn modify_capabilities_note_serves_exactly_the_declared_rows() {
    for &v in vike_model::VENUES {
        let declared =
            CAPABILITIES_DISAGREEMENTS.iter().find(|(rv, _)| *rv == v).map(|(_, why)| *why);
        assert_eq!(modify_capabilities_note(v), declared, "{v}");
    }
    for v in ["sim", "paper", "nasdaq", ""] {
        assert_eq!(
            modify_capabilities_note(v),
            None,
            "{v}: not a roster venue, so no declared note"
        );
    }
}

#[test]
fn modify_semantics_serde_round_trips() {
    for s in [
        ModifySemantics::InPlaceTotal,
        ModifySemantics::CancelReplace,
        ModifySemantics::InPlaceRemaining,
        ModifySemantics::Unsupported,
        ModifySemantics::Unknown,
    ] {
        let json = serde_json::to_string(&s).expect("serialize");
        let back: ModifySemantics = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back, s);
    }
    assert_eq!(serde_json::to_string(&ModifySemantics::InPlaceTotal).unwrap(), "\"InPlaceTotal\"");
}

/// Which modifies send the order's lifetime again, pinned verbatim over the roster: a row moving to `false` lets an
/// order whose lifetime nobody knows be modified, and it must then be true that the adapter sends none.
#[test]
fn the_modifies_that_send_a_lifetime_are_pinned_over_the_roster() {
    #[rustfmt::skip]
    let rows: &[(&str, bool)] = &[
        ("binance",     true),
        ("deribit",     true),
        ("oanda",       true),
        ("ibkr",        true),
        ("hyperliquid", true),
        ("bybit",       false),
        ("okx",         false),
        ("aster",       false),
        ("ig",          false),
        ("ctrader",     false),
        ("fxcm",        false),
        ("dukascopy",   false),
        ("polymarket",  false),
        ("alpaca",      false),
        // vike:new-venue:row ("{venue}",  true), // TODO(new-venue: {venue}): move with the row in `modify_sends_lifetime`
    ];
    assert_eq!(rows.len(), vike_model::VENUES.len(), "every roster venue, once");
    for &(venue, sends) in rows {
        assert!(vike_model::VENUES.contains(&venue), "{venue} is not a roster venue");
        assert_eq!(modify_sends_lifetime(crate::venue_of(venue)), sends, "{venue}");
    }
    assert!(modify_sends_lifetime(Venue::User), "nobody has read its modify: fail closed");
}

/// Whose reconcile row states the order's TOTAL size, pinned verbatim over the roster: a row moving to `true`
/// lets a pass compare that venue's size with the book's, so its parser must then read the total.
#[test]
fn the_report_rows_that_state_a_total_size_are_pinned_over_the_roster() {
    #[rustfmt::skip]
    let rows: &[(&str, bool)] = &[
        ("binance",     true),
        ("aster",       true),
        ("bybit",       true),
        ("okx",         true),
        ("deribit",     true),
        ("hyperliquid", true),
        ("ibkr",        true),
        ("polymarket",  true),
        ("oanda",       true),
        ("ig",          true),
        ("dukascopy",   true),
        ("alpaca",      true),
        ("ctrader",     false),
        ("fxcm",        false),
        // vike:new-venue:row ("{venue}",  false), // TODO(new-venue: {venue}): move with the row in `report_quantity_is_total`
    ];
    assert_eq!(rows.len(), vike_model::VENUES.len(), "every roster venue, once");
    for &(venue, total) in rows {
        assert!(vike_model::VENUES.contains(&venue), "{venue} is not a roster venue");
        assert_eq!(report_quantity_is_total(crate::venue_of(venue)), total, "{venue}");
    }
    assert!(!report_quantity_is_total(Venue::User), "nobody has read its report: not compared");
}
