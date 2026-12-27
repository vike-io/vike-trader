//! `BudgetKey` — WHICH budget a request is spent against: the venue, the host the venue meters
//! separately, and WHOSE budget it is (`vike_venues::BudgetScope`).
//!
//! The key is the identity of a counter, so it carries only facts that make two counters different:
//! two requests share a budget exactly when they share a key (and an [`crate::budget::ceiling::BudgetCeilingAxis`],
//! which names the meter inside the key). It is `Copy`: an order's key is worked out once per symbol
//! (`crate::trade::order_facts`) and spent with no allocation.

use std::cmp::Ordering;
use std::fmt;

use serde::Serialize;
use vike_model::Venue;
use vike_venues::BudgetScope;

/// The identity of one budget: `venue/host/scope`.
///
/// `host` is the table's `vike_venues::VenueRateLimitsMarket` word (`spot` / `perp`) for a venue whose two hosts are
/// metered separately — binance and aster, which `crate::budget::ceiling::host_label` finds by
/// comparing the two rows rather than by a list — and the single label
/// [`vike_venues::venue_rate_limits::SINGLE_HOST`] for every other venue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub struct BudgetKey {
    /// The roster venue.
    pub venue: Venue,
    /// The host label; see the type's doc.
    pub host: &'static str,
    /// Whose budget it is.
    pub scope: BudgetScope,
}

impl BudgetKey {
    /// A key from its three parts.
    #[must_use]
    pub const fn new(venue: Venue, host: &'static str, scope: BudgetScope) -> Self {
        Self { venue, host, scope }
    }
}

impl Ord for BudgetKey {
    /// By the venue's WORD, then the host, then the scope: the ledger's snapshot order, the one it had while the venue
    /// was text (`Venue` has no `Ord`: its declaration order is not its words').
    fn cmp(&self, other: &Self) -> Ordering {
        (self.venue.word(), self.host, self.scope).cmp(&(
            other.venue.word(),
            other.host,
            other.scope,
        ))
    }
}

impl PartialOrd for BudgetKey {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for BudgetKey {
    /// `binance/perp/ip` — the form a warning names the budget by.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}/{}", self.venue, self.host, self.scope.as_str())
    }
}
