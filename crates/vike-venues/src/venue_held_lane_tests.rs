//! The held-lane table.
//!
//! | test | what would be true without it |
//! |---|---|
//! | [`the_held_lane_matrix_is_pinned_verbatim`] | a row moved, alpaca's reason changed a byte, or a venue added to the roster with no row |
//! | [`a_book_with_no_venue_behind_it_is_held`] | a word that names no venue answering other than the tradehub's old list did |

use super::*;
use vike_model::VENUES;

use HeldLane::Held;

/// The whole table, verbatim, alpaca's reason byte for byte: the tradehub's paper no-quote refusal quotes it.
#[test]
fn the_held_lane_matrix_is_pinned_verbatim() {
    const ALPACA: HeldLane = HeldLane::Never(
        "deferred by the owner to the far future (2026-10-18): the venue has no usable data key, so nothing opens its \
         stream on the node's own initiative",
    );
    #[rustfmt::skip]
    const MATRIX: &[(&str, HeldLane)] = &[
        ("binance",     Held),
        ("bybit",       Held),
        ("okx",         Held),
        ("deribit",     Held),
        ("oanda",       Held),
        ("ig",          Held),
        ("fxcm",        Held),
        ("dukascopy",   Held),
        ("polymarket",  Held),
        ("ibkr",        Held),
        ("ctrader",     Held),
        ("alpaca",      ALPACA),
        ("aster",       Held),
        ("hyperliquid", Held),
        // vike:new-venue:row ("{venue}", Held), // TODO(new-venue: {venue}): move with the row above
    ];
    assert_eq!(MATRIX.len(), VENUES.len(), "the pin names every roster venue once");
    for &(venue, row) in MATRIX {
        assert!(VENUES.contains(&venue), "{venue} is not a roster venue");
        assert_eq!(held_lane_for(crate::venue_of(venue)), row, "{venue}");
    }
}

/// Both tradehub readers read a word that names no venue as `Venue::Sim`, and the old list held no such word: held.
#[test]
fn a_book_with_no_venue_behind_it_is_held() {
    assert_eq!(held_lane_for(Venue::User), Held);
    assert_eq!(held_lane_for(Venue::Sim), Held);
}
