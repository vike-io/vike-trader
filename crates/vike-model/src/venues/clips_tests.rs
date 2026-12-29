//! **THE PIN: which venues clip a reduce-only order at the account's net** ([`Venue::clips_reduce_only`]), every
//! venue spelled out. The table equals the capability rows' `supports_reduce_only` it replaced, oanda's `false`
//! included (it sends the word and cuts at a SIDE, door spec O1).

use super::*;

/// The table, written out by hand.
const PINNED: &[(Venue, bool)] = &[
    (Venue::Binance, true),
    (Venue::Bybit, true),
    (Venue::Okx, true),
    (Venue::Deribit, true),
    (Venue::Oanda, false),
    (Venue::Ig, false),
    (Venue::Fxcm, false),
    (Venue::Dukascopy, false),
    (Venue::Polymarket, false),
    (Venue::Ibkr, false),
    (Venue::Ctrader, false),
    (Venue::Alpaca, false),
    (Venue::Aster, true),
    (Venue::Hyperliquid, true),
    // vike:new-venue:row (Venue::{Venue}, false), // TODO(new-venue: {venue}): `true` only if the venue cuts a reduce-only order at the account's net (then add it to `Venue::clips_reduce_only`)
    (Venue::User, false),
    (Venue::Sim, false),
];

/// Every venue has its row, and each answers the row.
#[test]
fn every_venue_clips_reduce_only_as_its_pinned_row_says() {
    assert_eq!(PINNED.len(), Venue::ALL.len(), "a venue without a row");
    for &(venue, clips) in PINNED {
        assert_eq!(venue.clips_reduce_only(), clips, "{venue}");
    }
}
