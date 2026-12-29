//! One modify's size (`crate::modify_executes`, door spec §9 item 3): the size sent and the part that still moves the
//! position, by how the venue takes the modify and what its size means there.

use crate::modify_executes;
use vike_venues::ModifySemantics;
use vike_venues::venue_modify_mode::ModifyMode;

/// `Native`: the venue is sent the new size (or the order's own); what executes is the new size past what the venue
/// counts as already in the position, or the unfilled part when only a price moves.
#[test]
fn a_native_modify_executes_its_size_past_what_the_venue_counts_filled() {
    let native =
        |semantics, new_qty| modify_executes(ModifyMode::Native, semantics, 1.0, 0.4, new_qty);
    assert_eq!(native(ModifySemantics::InPlaceTotal, Some(0.8)), Some((0.8, 0.8 - 0.4)));
    assert_eq!(native(ModifySemantics::CancelReplace, Some(0.8)), Some((0.8, 0.8)));
    assert_eq!(native(ModifySemantics::InPlaceRemaining, Some(0.8)), Some((0.8, 0.8)));
    assert_eq!(
        native(ModifySemantics::InPlaceTotal, None),
        Some((1.0, 1.0 - 0.4)),
        "a price alone"
    );
    assert_eq!(
        native(ModifySemantics::InPlaceTotal, Some(0.3)),
        Some((0.3, 0.0)),
        "below the filled part"
    );
}

/// `CancelThenNew`: a fresh order of the new size, or of the unfilled part; sent and executes alike.
#[test]
fn a_cancel_then_new_modify_executes_what_it_sends() {
    let replace = |new_qty| {
        modify_executes(ModifyMode::CancelThenNew, ModifySemantics::InPlaceTotal, 1.0, 0.4, new_qty)
    };
    assert_eq!(replace(Some(0.8)), Some((0.8, 0.8)));
    assert_eq!(replace(None), Some((1.0 - 0.4, 1.0 - 0.4)));
}

/// `Refused`, and a size sent that is not a positive finite number, is no modify.
#[test]
fn a_refused_or_sizeless_modify_has_no_size() {
    let s = ModifySemantics::InPlaceTotal;
    assert_eq!(modify_executes(ModifyMode::Refused, s, 1.0, 0.0, Some(0.5)), None);
    assert_eq!(modify_executes(ModifyMode::Native, s, 1.0, 0.0, Some(0.0)), None);
    assert_eq!(modify_executes(ModifyMode::Native, s, 1.0, 0.0, Some(f64::NAN)), None);
    assert_eq!(
        modify_executes(ModifyMode::CancelThenNew, s, 1.0, 1.0, None),
        None,
        "nothing left to place"
    );
    assert_eq!(modify_executes(ModifyMode::Native, s, 1.0, 0.0, Some(f64::INFINITY)), None);
}
