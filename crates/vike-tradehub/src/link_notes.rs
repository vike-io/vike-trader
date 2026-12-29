//! **What the node says of its links on the observe frame** (decision 0319; the observe spec's §3 rows T and D, and the
//! node's own half of row L): each phrase is a note of a catalog here, written as its words AND its typed twin, from
//! the one value, so a screen puts the very words back (`vike_errors_table::words_of`).
//!
//! - [`NoteTradehubLink`]: a trade link to the gatewayhub that is down (`CoreSnapshotWire::trade_link_down`'s `why`),
//!   and an account whose lease has no live adapter behind it (`VenueLinkDownWire`'s `why` and `effect` when
//!   `no_adapter`).
//! - [`NoteTradehubPriceLink`]: a price feed's lane to the datahub that is lost (`PriceLinkDownWire`'s `why`).
//!
//! Words this node did not write (the gatewayhub client's link thread, the gatewayhub's refusal, the datahub dial's
//! reason) ride as a `Text` param: the dial (`vike_market_stream::market::StreamLinkReading::Lost`) declares no ids of
//! its own to reuse.

use vike_errors::KeptError;

use crate::venue_backend::gateway::trade_lease_registry::frame_words;

vike_errors::error_enum! {
    /// **The node's words for a lease to the gatewayhub that does not carry the account's orders** (the module doc): a
    /// trade link that is down or closed for good, and a lease with no live adapter behind it. A note, not a refusal.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum NoteTradehubLink with ids NoteTradehubLinkId {
        /// The link's own words (the gatewayhub client's link thread: a loss, or the lease closed for good), cut and
        /// blanked as the frame carries them.
        Said { words: String } => "tradehub.link.said": "{words}",
        /// A restarted gatewayhub bound the account's client at another tier than its row states: the lease is
        /// detached.
        BoundAtAnotherTier { bound: String, stated: String } => "tradehub.link.bound_at_another_tier":
            "the restarted gatewayhub bound a client at tier {bound} but the account's row states {stated}",
        /// Asks in a row found no adapter on the lease.
        NoAdapterReported => "tradehub.link.no_adapter.reported":
            "the gatewayhub reports none on this lease; its journal says why (TRADE-LINK)",
        /// The restarted gatewayhub did not start the adapter, in its refusal's words.
        NoAdapterRefused { words: String } => "tradehub.link.no_adapter.refused": "{words}",
        /// Starting the adapter again was refused for good (the daemon lacks the verb, or a desync).
        NoAdapterRestartRefused { error: String } => "tradehub.link.no_adapter.restart_refused":
            "re-starting it was refused: {error}",
        /// The adapter could not be started again within the held cancels' patience, and is still asked for.
        NoAdapterStillAsked { patience: String, error: String } => "tradehub.link.no_adapter.still_asked":
            "it could not be restarted for {patience}, and is still asked for: {error}",
        /// What a lease with no live adapter costs, for every way it comes to that.
        NoAdapterEffect => "tradehub.link.no_adapter.effect":
            "every order and cancel of this account is refused, and nothing here starts it again. Fix the cause, then \
             set the account's `account.active` off and on",
    }
}

vike_errors::error_enum! {
    /// **The node's words for a price feed whose lane to the datahub is lost** (the module doc). A note, not a refusal.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum NoteTradehubPriceLink with ids NoteTradehubPriceLinkId {
        /// The dial's own reason for the lost session (dialling, backing off, a session the datahub closed).
        Lost { words: String } => "tradehub.price_link.lost": "{words}",
    }
}

/// `note` as the frame carries it: its words cut to the frame's bound with control characters blanked (`frame_words`),
/// and its twin, which renders those very words: the note's own when nothing changed, else [`NoteTradehubLink::Said`]
/// of what is left.
#[must_use]
pub(crate) fn framed(note: &NoteTradehubLink) -> (String, Option<KeptError>) {
    let words = note.to_string();
    let framed = frame_words(&words);
    let twin = if framed == words {
        note.checked_error()
    } else {
        NoteTradehubLink::Said { words: framed.clone() }.checked_error()
    };
    (framed, twin.map(KeptError::from))
}

#[path = "link_notes_tests.rs"]
#[cfg(test)]
mod link_notes_tests;
