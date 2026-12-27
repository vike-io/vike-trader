//! **THE PIN: every venue's stable wire code, spelled out.** A code crosses our own wire between our processes
//! (the stream's keyed tick frames), and two daemons may be two builds, so a code may never change, never be
//! reused for another venue and never be `0`. Changing a row here is a wire break; a new venue takes the next
//! unused number; a venue that leaves the roster leaves its code in `RETIRED_VENUE_CODES`.

use super::*;

/// The table, written out by hand: the one place a code may be read off without the function that makes it.
const PINNED: &[(Venue, u8)] = &[
    (Venue::Binance, 1),
    (Venue::Bybit, 2),
    (Venue::Okx, 3),
    (Venue::Deribit, 4),
    (Venue::Oanda, 5),
    (Venue::Ig, 6),
    (Venue::Fxcm, 7),
    (Venue::Dukascopy, 8),
    (Venue::Polymarket, 9),
    (Venue::Ibkr, 10),
    (Venue::Ctrader, 11),
    (Venue::Alpaca, 12),
    (Venue::Aster, 13),
    (Venue::Hyperliquid, 14),
    // vike:new-venue:row (Venue::{Venue}, 0), // TODO(new-venue: {venue}): the code `Venue::code` gave it
    (Venue::User, 254),
    (Venue::Sim, 255),
];

#[test]
fn every_venue_keeps_its_pinned_code() {
    assert_eq!(PINNED.len(), Venue::ALL.len(), "every venue is pinned, and only once");
    for &(venue, code) in PINNED {
        assert_eq!(venue.code(), code, "{venue}: a code never changes");
        assert_eq!(Venue::from_code(code), Some(venue), "{venue}: the code reads back");
    }
}

#[test]
fn no_code_is_zero_reused_or_retired() {
    let mut seen = std::collections::BTreeSet::new();
    for venue in Venue::ALL {
        let code = venue.code();
        assert_ne!(code, 0, "{venue}: 0 is no venue");
        assert!(seen.insert(code), "{venue}: code {code} is held by another venue");
        assert!(!RETIRED_VENUE_CODES.contains(&code), "{venue}: code {code} was retired");
    }
    assert_eq!(Venue::from_code(0), None);
    for code in 15..=253 {
        assert_eq!(Venue::from_code(code), None, "code {code} is held by no venue of this build");
    }
}
