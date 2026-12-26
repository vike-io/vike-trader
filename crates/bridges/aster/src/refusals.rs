//! aster's refusals, declared once (`vike_errors::error_enum!`, decision 0301): each has its id and its ONE text,
//! and code and tests decide on the variant, never on the words. Every id is published in the workspace's
//! `refusals.json` (`crates/vike-backend/tests/refusal_catalog.rs`).
//!
//! A refusal leaves this crate as its text where the shared seam carries a `String`
//! ([`crate::feed::tick::hold_aster_feed_tick`]): its `Display`, byte for byte the words it had before it was typed.
//! The family's refusals (a spot name asked for funding, an order on the other lane) are binance's
//! (`vike_binance::family`); an order refusal in aster's OWN words is [`RefusalAsterOrder`]'s.

use vike_venues::PERP_SUFFIX;

vike_errors::error_enum! {
    /// Why aster refuses an order in its OWN words, nothing sent: an order event's `error` (the variant's
    /// `checked_error()`).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalAsterOrder with ids RefusalAsterOrderId {
        /// A foreign symbol whose grid could not be read, refused by the family's per-symbol client factories
        /// (`crate::execution`'s `FamilyExecutionSpec::no_grid_reason`): never a guessed grid.
        NoGrid { label: String } => outcome NotSent, "aster.order.no_grid":
            "aster: cannot sign {label:?}: exchangeInfo has no usable grid for it (unknown symbol, or the venue was \
             unreachable); the order was not sent",
    }
}

vike_errors::error_enum! {
    /// Why aster's market-data feed refuses a subscription before any stream is held (`crate::feed::tick`'s
    /// `hold_aster_feed_tick`; a lane its caps row does not serve is refused by that row first).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalAsterFeed with ids RefusalAsterFeedId {
        /// A lane aster streams nothing for (quotes, the lossless book); `lane` is its word.
        NoLane { lane: String } => "aster.feed.no_lane": "aster serves no {lane} lane",
        /// A bare (spot) name asked of the tick pump, which streams the perpetual's book only.
        SpotTickPump { symbol: String } => "aster.feed.spot_tick_pump":
            "aster's tick pump streams the USDⓈ-M perpetual book only, and {symbol:?} is the spot pair: it would \
             carry the perpetual's prices under the spot's name. The perpetual is {symbol}{PERP_SUFFIX}.",
    }
}

#[path = "refusals_tests.rs"]
#[cfg(test)]
mod refusals_tests;
