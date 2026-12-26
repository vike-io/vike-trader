//! The one-lane refusal both venues' factories ask. The goldens are the words each venue's own copy
//! (`binance::exec`'s and `aster::exec`'s private `lane_symbol`, before they became this one) produced
//! for the same input: only the venue's name differs.

use super::*;

/// An engine runs ONE lane: an order on the other lane is refused with a reason naming both, a
/// same-lane order yields its upper-cased exchange symbol (the `.P` stripped on a perp).
#[test]
fn an_order_on_the_other_lane_is_refused_not_signed() {
    for venue in ["binance", "aster"] {
        assert_eq!(lane_symbol(venue, "ETHUSDT.P", true), Ok("ETHUSDT".to_string()));
        assert_eq!(lane_symbol(venue, "ethusdt", false), Ok("ETHUSDT".to_string()));
    }
}

/// The refusal is [`RefusalBinanceOrder::OtherLane`], nothing sent (coded `0`), and it renders back to each venue's
/// old words byte for byte: the factory's failure carries it as its error (`VenueFailure::own`).
#[test]
fn each_venue_words_the_refusal_as_its_own_copy_did() {
    for (venue, label, want_perp, (this, other), words) in [
        (
            "binance",
            "ETHUSDT",
            true,
            ("perp", "spot"),
            "binance: cannot sign \"ETHUSDT\": this account's engine runs the perp lane and \
             \"ETHUSDT\" is a spot symbol; the spot lane has no user-data stream here, so its fills \
             would never arrive. The order was not sent",
        ),
        (
            "aster",
            "ETHUSDT.P",
            false,
            ("spot", "perp"),
            "aster: cannot sign \"ETHUSDT.P\": this account's engine runs the spot lane and \
             \"ETHUSDT.P\" is a perp symbol; the perp lane has no user-data stream here, so its \
             fills would never arrive. The order was not sent",
        ),
    ] {
        let why = RefusalBinanceOrder::OtherLane { venue, label: label.to_string(), this, other };
        assert_eq!(why.to_string(), words, "{venue}");
        assert!(why.checked_error().is_some(), "{venue}: {why:?} renders back to its words");
        let refused = lane_symbol(venue, label, want_perp).expect_err("the other lane");
        assert_eq!(refused, VenueFailure::own(0, why), "{venue}");
        assert_eq!(refused.err.msg, words, "{venue}: the words the refusal log writes");
    }
}
