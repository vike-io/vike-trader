//! The shares table.
//!
//! | test | what would be true without it |
//! |---|---|
//! | [`the_shares_matrix_is_pinned_verbatim`] | a venue's row moved, or a venue added to the roster with no row |

use super::*;
use vike_model::VENUES;

/// The whole table, verbatim, and the fallback (`User`, `Sim`) that keeps the read.
#[test]
fn the_shares_matrix_is_pinned_verbatim() {
    #[rustfmt::skip]
    const MATRIX: &[(&str, bool)] = &[
        ("binance",     false),
        ("bybit",       false),
        ("okx",         false),
        ("deribit",     false),
        ("oanda",       true),
        ("ig",          true),
        ("fxcm",        true),
        ("dukascopy",   true),
        ("polymarket",  false),
        ("ibkr",        true),
        ("ctrader",     true),
        ("alpaca",      true),
        ("aster",       false),
        ("hyperliquid", false),
        // vike:new-venue:row ("{venue}", true), // TODO(new-venue: {venue}): move with the row above
    ];
    assert_eq!(MATRIX.len(), VENUES.len(), "the pin names every roster venue once");
    for &(venue, listed) in MATRIX {
        assert!(VENUES.contains(&venue), "{venue} is not a roster venue");
        assert_eq!(shares_listed_for(crate::venue_of(venue)), listed, "{venue}");
    }
    for fallback in [Venue::User, Venue::Sim] {
        assert!(shares_listed_for(fallback), "{fallback:?}");
    }
}
