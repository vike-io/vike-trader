//! `held_lane_for`: whether the trading node may hold a venue's own-symbol price lane on its own initiative (the HELD
//! lane of decision 0197, a labelled engine's too since 0198), and the reason when it may not.
//!
//! It came down from the tradehub (2026-12-09), where it was a text-keyed list matched by string compare. Two readers:
//! `crates/vike-tradehub/src/venue_backend/gateway/trade_lease_registry/held_lane.rs`'s `may_hold` (a `Never` venue
//! holds no lane, whatever the engine's label) and `crates/vike-tradehub/src/server/symbol_admission/paper.rs`'s
//! `paper_without_bars` (an unmounted `paper` account of a `Never` venue is refused, the row's reason its `why` byte
//! for byte). Both read the venue's word once with `vike_model::Venue::from_word`; a word that names no venue answers
//! the `Venue::User | Venue::Sim` row, [`HeldLane::Held`], as the old list did for every word it did not hold.

use vike_model::Venue;

/// Whether the node may hold a venue's own-symbol price lane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeldLane {
    /// The lane of an engine's own symbol may be held (decision 0197).
    Held,
    /// Never held, whatever the engine's label, with the reason: a paper account's no-quote refusal quotes it.
    Never(&'static str),
}

/// Alpaca's reason: the owner's deferral (2026-10-18, no usable key). Its price handle exists only when a MOUNT wires
/// it, and opening a credentialed stream for a deferred venue is not decision 0197's to start.
const ALPACA_DEFERRED: &str = "deferred by the owner to the far future (2026-10-18): the venue has no usable \
     data key, so nothing opens its stream on the node's own initiative";

/// The held-lane row of `venue`: one NAMED row per roster venue (`crates/vike-venues/CLAUDE.md`'s "Per-venue
/// capability maps (the playbook)").
#[must_use]
pub const fn held_lane_for(venue: Venue) -> HeldLane {
    match venue {
        Venue::Alpaca => HeldLane::Never(ALPACA_DEFERRED),
        Venue::Binance
        | Venue::Bybit
        | Venue::Okx
        | Venue::Deribit
        | Venue::Oanda
        | Venue::Ig
        | Venue::Fxcm
        | Venue::Dukascopy
        | Venue::Polymarket
        | Venue::Ibkr
        | Venue::Ctrader
        | Venue::Aster
        | Venue::Hyperliquid => HeldLane::Held,
        // A book with no venue behind it, and every word that names no venue (the last arm: the old list's miss).
        // vike:new-venue:row // TODO(new-venue: {venue}): may the node hold its own-symbol lane? If not, `Never` with the reason its paper refusal quotes
        // vike:new-venue:row Venue::{Venue} => HeldLane::Held,
        Venue::User | Venue::Sim => HeldLane::Held,
    }
}

#[path = "venue_held_lane_tests.rs"]
#[cfg(test)]
mod venue_held_lane_tests;
