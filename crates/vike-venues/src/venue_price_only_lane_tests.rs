//! The price-only lane table.
//!
//! | test | what would be true without it |
//! |---|---|
//! | [`the_price_only_lane_matrix_is_pinned_verbatim`] | a venue moved to another lane, or a venue added to the roster with no row |

use super::*;
use vike_model::VENUES;

use PriceOnlyLane::{EngineQuotes, HubLinksOnly, LightstreamerQuotes, PricingStream, TickPump};

/// The whole table, verbatim: venue for venue the tradehub's nine-name compare it replaced, and the old fallback
/// (the tick pump) for alpaca and for a word that names no venue.
#[test]
fn the_price_only_lane_matrix_is_pinned_verbatim() {
    #[rustfmt::skip]
    const MATRIX: &[(&str, PriceOnlyLane)] = &[
        ("binance",     TickPump),
        ("bybit",       TickPump),
        ("okx",         TickPump),
        ("deribit",     EngineQuotes),
        ("oanda",       PricingStream),
        ("ig",          LightstreamerQuotes),
        ("fxcm",        HubLinksOnly),
        ("dukascopy",   HubLinksOnly),
        ("polymarket",  HubLinksOnly),
        ("ibkr",        HubLinksOnly),
        ("ctrader",     HubLinksOnly),
        ("alpaca",      TickPump),
        ("aster",       TickPump),
        ("hyperliquid", EngineQuotes),
        // vike:new-venue:row ("{venue}", HubLinksOnly), // TODO(new-venue: {venue}): move with the row above
    ];
    assert_eq!(MATRIX.len(), VENUES.len(), "the pin names every roster venue once");
    for &(venue, lane) in MATRIX {
        assert!(VENUES.contains(&venue), "{venue} is not a roster venue");
        assert_eq!(price_only_lane_for(crate::venue_of(venue)), lane, "{venue}");
    }
    for fallback in [Venue::User, Venue::Sim] {
        assert_eq!(price_only_lane_for(fallback), TickPump, "{fallback:?}");
    }
}
