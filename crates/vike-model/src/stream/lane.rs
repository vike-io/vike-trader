//! `DataLane` — what one live market-data subscription is on: a tick lane ([`StreamLabel`]) or a bar
//! series of one interval ([`BarInterval`]). The one typed lane the five `vike_data::DataClient` verbs
//! serve, so a venue's declared capability row (`vike_venues::DataClientCapabilities::supports`), the
//! canonical refusal (`vike_data::require_live_verb`) and the datahub feed broker's subscription key
//! (`crates/vike-datahub/src/feeds/mod.rs`) name one value instead of three vocabularies.
//!
//! **In memory only, no serde.** The wires keep their own frames (`vike_market_stream::wire::SubscriptionOperation`
//! and its tags), so typing a lane changes no byte anywhere.
//!
//! **A capability ignores the interval.** `supports(DataLane::Bars(_))` reads the venue's `bars` field, whatever the
//! interval: refusing an interval a venue does not serve stays the bridge's own job.

use std::fmt;

use vike_marketdata::interval::BarInterval;

use super::label::StreamLabel;

/// A live market-data lane: a tick lane or a bar interval. See this module's doc.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DataLane {
    /// A tick lane: quotes, trades, the lossless book or the conflating depth.
    Tick(StreamLabel),
    /// A bar series of this interval (`subscribe_bars`).
    Bars(BarInterval),
}

impl DataLane {
    /// The tick lane's label, `None` for a bar lane (whose word is its interval). Exhaustive, so a new
    /// arm does not compile here until it is decided.
    #[must_use]
    pub const fn label(self) -> Option<StreamLabel> {
        match self {
            DataLane::Tick(label) => Some(label),
            DataLane::Bars(_) => None,
        }
    }
}

impl fmt::Display for DataLane {
    /// The lane's word: the label's ([`StreamLabel::word`]) or the interval's ([`BarInterval::word`]), the
    /// `stream` word a status disclosure for the lane carries.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DataLane::Tick(label) => f.write_str(label.word()),
            DataLane::Bars(interval) => f.write_str(interval.word().as_str()),
        }
    }
}

#[path = "lane_tests.rs"]
#[cfg(test)]
mod lane_tests;
