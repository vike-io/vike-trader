//! What a recorder SUBSCRIPTION may name beyond its venue, read by both sides of the row:
//! `vike-trader data realtime record add` before it writes one, and the datahub's profile check before
//! its listener binds (`crates/vike-datahub/src/recorder/profile.rs`'s `check_profile`). It lives in this
//! crate, the lowest both link, so the CLI cannot write a row the datahub then refuses to start on.
//!
//! - [`served_streams`]: the streams a venue serves, read off `vike_venues::venue_caps`' `live_data` row,
//!   the one table both checks ask (decision 0334: a subscription's `--stream` names only those).
//! - [`RECORDING_SYMBOLS_ONLY`]: the venues whose subscriptions may name only the symbols listed.

use vike_model::{DataLane, StreamLabel, Venue};

/// The streams `venue` serves live, in `StreamLabel::ALL`'s order; none for a word that is no roster venue.
#[must_use]
pub fn served_streams(venue: &str) -> Vec<StreamLabel> {
    let caps = Venue::from_word(venue)
        .map_or(vike_venues::VenueCapabilities::UNSUPPORTED, vike_venues::capabilities_for)
        .live_data;
    StreamLabel::ALL.into_iter().filter(|stream| caps.supports(DataLane::Tick(*stream))).collect()
}

/// `(venue, the only symbols a recorder subscription of it may name)`; a venue with no row bounds none. A
/// subscription of a bounded venue names its symbols outright, never a group, since a glob may match any.
///
/// - **hyperliquid: ETHUSDC.P alone** (the owner's answer 6 to the unified-recorder spec, 2026-12-18). The venue
///   allows 10 websockets per IP, the order sockets count against the same 10, and the datahub's broker has no
///   stream ceiling for a keyless venue, so every recorded symbol costs up to three of them. The row widens when
///   the market-data engine carries more streams on one hyperliquid connection.
pub const RECORDING_SYMBOLS_ONLY: &[(&str, &[&str])] = &[("hyperliquid", &["ETHUSDC.P"])];

/// The only symbols a recorder subscription of `venue` may name ([`RECORDING_SYMBOLS_ONLY`]), or `None`.
#[must_use]
pub fn recordable_symbols_only(venue: &str) -> Option<&'static [&'static str]> {
    RECORDING_SYMBOLS_ONLY.iter().find(|(row, _)| *row == venue).map(|(_, only)| *only)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The served list is the caps row's, in label order: polymarket's book carries what it serves, and a word
    /// that is no venue serves nothing.
    #[test]
    fn the_served_streams_are_the_caps_rows_in_label_order() {
        let polymarket = served_streams("polymarket");
        assert!(polymarket.contains(&StreamLabel::Book), "{polymarket:?}");
        assert!(!polymarket.contains(&StreamLabel::Depth), "{polymarket:?}");
        let mut sorted = polymarket.clone();
        sorted.sort();
        assert_eq!(polymarket, sorted);
        assert!(
            !served_streams("binance").contains(&StreamLabel::Book),
            "no lossless binance book"
        );
        assert!(served_streams("kalshi").is_empty());
    }

    #[test]
    fn hyperliquid_records_eth_alone_and_other_venues_are_unbounded() {
        assert_eq!(recordable_symbols_only("hyperliquid"), Some(&["ETHUSDC.P"][..]));
        assert_eq!(recordable_symbols_only("binance"), None);
    }
}
