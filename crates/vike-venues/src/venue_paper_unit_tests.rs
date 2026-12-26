//! The paper-unit table.
//!
//! | test | what would be true without it |
//! |---|---|
//! | [`the_paper_unit_rows_are_pinned_over_the_roster`] | a row moved (a paper book waiting on a demo login nobody reads, or ig's book booking an epic at 1), or a venue added to the roster with no row |

use super::*;
use vike_model::VENUES;

/// The whole table, verbatim, and the fallback of a book with no venue behind it.
#[test]
fn the_paper_unit_rows_are_pinned_over_the_roster() {
    #[rustfmt::skip]
    let rows: &[(&str, bool)] = &[
        ("binance",     false),
        ("bybit",       false),
        ("okx",         false),
        ("deribit",     false),
        ("oanda",       false),
        ("ig",          true),
        ("fxcm",        false),
        ("dukascopy",   false),
        ("polymarket",  false),
        ("ibkr",        false),
        ("ctrader",     false),
        ("alpaca",      false),
        ("aster",       false),
        ("hyperliquid", false),
        // vike:new-venue:row ("{venue}",  false), // TODO(new-venue: {venue}): move with the row in `unit_stated_over_demo_login`
    ];
    assert_eq!(rows.len(), VENUES.len(), "every roster venue, once");
    for &(venue, stated) in rows {
        assert!(VENUES.contains(&venue), "{venue} is not a roster venue");
        assert_eq!(unit_stated_over_demo_login(crate::venue_of(venue)), stated, "{venue}");
    }
    assert!(!unit_stated_over_demo_login(Venue::User), "no venue behind the book: linear 1.0");
    assert!(!unit_stated_over_demo_login(Venue::Sim), "no venue behind the book: linear 1.0");
}
