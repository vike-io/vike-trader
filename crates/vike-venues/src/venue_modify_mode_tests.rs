use super::*;
use crate::{capabilities_for, venue_modify::ModifySemantics, venue_modify::modify_semantics};

/// The whole matrix, pinned verbatim: one row per roster venue, one cell per kind. A cell that moves
/// is a decision, so it moves here first. `N` native, `C` cancel-then-new, `-` refused.
#[test]
fn the_modify_matrix_is_pinned() {
    use ModifyMode::{CancelThenNew as C, Native as N, Refused as X};
    //                        limit stop  stop_limit take_profit
    #[rustfmt::skip]
    // a blank line apart where neighbouring rows flip in separate commits, so each cherry-picks alone
    let rows: &[(&str, [ModifyMode; 4])] = &[
        ("binance",     [N, C, C, C]),

        ("bybit",       [N, N, N, N]),

        ("okx",         [N, N, N, N]),
        ("aster",       [N, C, X, X]),
        ("deribit",     [N, N, N, N]),
        ("hyperliquid", [N, N, N, N]),
        ("oanda",       [N, N, X, C]),
        ("ig",          [N, N, X, X]),
        ("fxcm",        [N, N, X, X]),
        ("dukascopy",   [N, N, N, N]),

        ("ibkr",        [N, N, N, X]),
        ("ctrader",     [N, N, N, X]),
        ("polymarket",  [C, X, X, X]),
        ("alpaca",      [X, X, X, X]),
        // vike:new-venue:row ("{venue}",  [C, X, X, X]), // TODO(new-venue: {venue}): the scaffolded caps row rests market and limit with no native modify, so a limit is cancel-then-new and the rest refused: move with the capability row
    ];
    for (venue, want) in rows {
        for (kind, want) in ModifyKind::ALL.iter().zip(want) {
            assert_eq!(
                modify_mode(crate::venue_of(venue), *kind),
                *want,
                "{venue} / {}",
                kind.word()
            );
        }
    }
    assert_eq!(rows.len(), vike_model::VENUES.len(), "one pinned row per roster venue");
    for &v in vike_model::VENUES {
        assert!(rows.iter().any(|(rv, _)| *rv == v), "{v} has no pinned modify row");
    }
}

/// The TRIGGER move's matrix (a modify that names `new_trigger_price`), pinned verbatim beside the one
/// above: a limit has no trigger, a stop's trigger is its one price (its cell is the matrix's), a
/// stop-limit or a take-profit replaced by cancel-then-new is replaced at the new trigger, and one
/// modified in place whose adapter overrides no `modify_trigger` has its trigger move refused in words
/// (decision 0244, item 8), never made a cancel-then-new.
#[test]
fn the_trigger_modify_matrix_is_pinned() {
    use ModifyMode::{CancelThenNew as C, Native as N, Refused as X};
    //                        limit stop  stop_limit take_profit
    #[rustfmt::skip]
    // a blank line apart where neighbouring rows flip in separate commits, so each cherry-picks alone
    let rows: &[(&str, [ModifyMode; 4])] = &[
        ("binance",     [X, C, C, C]),

        ("bybit",       [X, N, N, N]),

        ("okx",         [X, N, N, N]),
        ("aster",       [X, C, X, X]),
        ("deribit",     [X, N, X, X]),
        ("hyperliquid", [X, N, X, X]),
        ("oanda",       [X, N, X, C]),
        ("ig",          [X, N, X, X]),
        ("fxcm",        [X, N, X, X]),
        ("dukascopy",   [X, N, N, N]),

        ("ibkr",        [X, N, X, X]),
        ("ctrader",     [X, N, X, X]),
        ("polymarket",  [X, X, X, X]),
        ("alpaca",      [X, X, X, X]),
        // vike:new-venue:row ("{venue}",  [X, X, X, X]), // TODO(new-venue: {venue}): the scaffolded caps row rests no trigger kind: move with the capability row
    ];
    for (venue, want) in rows {
        for (kind, want) in ModifyKind::ALL.iter().zip(want) {
            assert_eq!(
                trigger_modify_mode(crate::venue_of(venue), *kind),
                *want,
                "{venue} / {}",
                kind.word()
            );
        }
        assert_eq!(
            trigger_modify_mode(crate::venue_of(venue), ModifyKind::Stop),
            modify_mode(crate::venue_of(venue), ModifyKind::Stop),
            "{venue}: a stop's trigger is its price"
        );
    }
    assert_eq!(rows.len(), vike_model::VENUES.len(), "one pinned row per roster venue");
}

/// The rule is read against the two rows it derives from, so a capability row that moves cannot
/// leave this answer behind.
#[test]
fn the_mode_agrees_with_the_capability_rows() {
    for &venue in vike_model::VENUES {
        let capabilities = capabilities_for(crate::venue_of(venue));
        for kind in ModifyKind::ALL {
            let mode = modify_mode(crate::venue_of(venue), kind);
            let placeable = capabilities.supported_order_kinds.contains(&kind.order_type());
            match mode {
                ModifyMode::Refused => {
                    // every venue refuses a trailing modify, placed or not (the test below)
                    let trailing = matches!(
                        kind,
                        ModifyKind::Trailing
                            | ModifyKind::TrailingLimit
                            | ModifyKind::TrailingTakeProfit
                    );
                    assert!(
                        !placeable || trailing || REFUSED_VENUES.contains(&crate::venue_of(venue)),
                        "{venue} / {}: refused although the venue places it",
                        kind.word()
                    );
                }
                ModifyMode::CancelThenNew => {
                    assert!(
                        placeable,
                        "{venue} / {}: cannot be replaced, it cannot be placed",
                        kind.word()
                    );
                }
                ModifyMode::Native => {
                    assert!(
                        placeable && capabilities.supports_modify,
                        "{venue} / {}: native but the adapter wires no modify",
                        kind.word()
                    );
                    assert_ne!(
                        modify_semantics(crate::venue_of(venue)),
                        ModifySemantics::Unsupported,
                        "{venue}: native, yet the modify table says no modify leaves the process"
                    );
                }
            }
        }
    }
}

/// A kind that does not rest has no modify kind, and an unknown venue is refused (fail closed).
#[test]
fn a_market_order_and_an_unknown_venue_have_no_modify() {
    assert_eq!(ModifyKind::of(&OrderType::Market), None);
    assert_eq!(ModifyKind::of(&OrderType::Unrecognized("iceberg".into())), None);
    assert_eq!(modify_mode_for(Venue::Binance, &OrderType::Market), None);
    for venue in [Venue::Sim, Venue::User] {
        for kind in ModifyKind::ALL {
            assert_eq!(modify_mode(venue, kind), ModifyMode::Refused, "{venue}");
        }
    }
}

/// A market-to-limit rests as the limit its remainder becomes, so its modify is the limit's. Where a row
/// lists the kind, that limit is modified in place: a cancel-then-new replacement keeps the kind
/// (`vike_execution::Engine::plan_replacement`), and a new market-to-limit would execute at market.
#[test]
fn a_market_to_limit_rests_as_its_limit_and_is_never_placed_again() {
    assert_eq!(ModifyKind::of(&OrderType::MarketToLimit), Some(ModifyKind::Limit));
    for &venue in vike_model::VENUES {
        if capabilities_for(crate::venue_of(venue))
            .supported_order_kinds
            .contains(&OrderType::MarketToLimit)
        {
            assert_eq!(
                modify_mode(crate::venue_of(venue), ModifyKind::Limit),
                ModifyMode::Native,
                "{venue}"
            );
        }
    }
}

/// No venue modifies a resting trailing order: no adapter moves one in place, and a cancel-then-new would
/// restart its trail from the price at placement. The three trailing kinds (the trailing take-profit of
/// the attributes wave included) are `Refused` on every venue, whatever its row lists; an adapter that
/// proves an in-place modify changes `modify_mode` itself, not a row.
#[test]
fn a_trailing_order_is_never_modified_at_a_venue() {
    for &venue in vike_model::VENUES {
        for kind in
            [ModifyKind::Trailing, ModifyKind::TrailingLimit, ModifyKind::TrailingTakeProfit]
        {
            assert_eq!(
                modify_mode(crate::venue_of(venue), kind),
                ModifyMode::Refused,
                "{venue} / {}",
                kind.word()
            );
        }
    }
}

/// Each trailing kind the model knows (`OrderType::is_trailing`, so a new one is covered on arrival) rests
/// as its own modify kind, is never modified, and its trigger (its activation) no modify moves, on any venue.
#[test]
fn a_trailing_kind_rests_as_its_own_kind_and_its_activation_never_moves() {
    let trailing: Vec<&OrderType> = OrderType::KNOWN.iter().filter(|t| t.is_trailing()).collect();
    assert_eq!(trailing.len(), 3, "{trailing:?}");
    for order_type in trailing {
        let kind = ModifyKind::of(order_type).expect("a trailing kind rests");
        assert_eq!(kind.word(), order_type.as_str());
        assert_eq!(
            modify_mode_for(Venue::Ibkr, order_type),
            Some(ModifyMode::Refused),
            "{order_type:?}"
        );
        for &venue in vike_model::VENUES {
            assert_eq!(modify_mode(crate::venue_of(venue), kind), ModifyMode::Refused, "{venue}");
            assert_eq!(
                trigger_modify_mode(crate::venue_of(venue), kind),
                ModifyMode::Refused,
                "{venue}"
            );
        }
    }
}

/// Every exception names a pair that exists: a stale row (a venue renamed, a kind dropped from its
/// row) would otherwise sit there doing nothing.
#[test]
fn every_exception_row_names_a_live_pair() {
    for &(venue, kind, moves) in NO_NATIVE_KIND {
        assert!(venue.has_bridge(), "{venue}");
        let capabilities = capabilities_for(venue);
        assert!(
            capabilities.supports_modify,
            "{venue}: listed as 'modifies, but not {}'",
            kind.word()
        );
        assert!(
            capabilities.supported_order_kinds.contains(&kind.order_type()),
            "{venue} / {}",
            kind.word()
        );
        if moves == Moves::Trigger {
            // a trigger row is about a kind with a trigger of its own that modifies in place otherwise
            assert!(matches!(kind, ModifyKind::StopLimit | ModifyKind::TakeProfit), "{venue}");
            assert_eq!(modify_mode(venue, kind), ModifyMode::Native, "{venue} / {}", kind.word());
        }
    }
    for venue in REFUSED_VENUES {
        assert!(venue.has_bridge(), "{venue}");
    }
}

/// The words differ where the behaviour differs, and a stop's names the property the operator cares
/// about (no unprotected moment) only when it is true.
#[test]
fn the_words_say_what_each_mode_does() {
    let stop_first = modify_note(ModifyMode::CancelThenNew, ModifyKind::Stop, true);
    assert_eq!(stop_first, NoteVenuesModifyMode::CancelThenNewStopFirst);
    assert!(stop_first.template().contains("never without a stop"), "{stop_first}");
    let entry_stop = modify_note(ModifyMode::CancelThenNew, ModifyKind::Stop, false);
    assert_eq!(entry_stop, NoteVenuesModifyMode::CancelThenNewTrigger);
    assert!(!entry_stop.template().contains("never without a stop"), "{entry_stop}");
    assert!(entry_stop.template().contains("neither"), "{entry_stop}");
    let limit = modify_note(ModifyMode::CancelThenNew, ModifyKind::Limit, false);
    assert_eq!(limit, NoteVenuesModifyMode::CancelThenNewLimit);
    assert!(limit.template().contains("PLACE IN THE QUEUE"), "{limit}");
    let native = modify_note(ModifyMode::Native, ModifyKind::Limit, false);
    assert_eq!(native, NoteVenuesModifyMode::Native);
    assert!(native.template().contains("in place"));
    let refused = modify_note(ModifyMode::Refused, ModifyKind::Stop, true);
    assert_eq!(refused, NoteVenuesModifyMode::Refused);
    assert!(refused.template().contains("cancel it"));
    // each renders back to its words from its id alone (`checked_error` is `Some` only then)
    for note in [stop_first, entry_stop, limit, native, refused] {
        assert!(note.checked_error().is_some(), "{note}");
    }
}
