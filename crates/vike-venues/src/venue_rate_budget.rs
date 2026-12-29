//! **The words a venue's request budget is counted in**, beside the table it is counted against
//! ([`crate::venue_rate_limits`]): WHOSE budget a counter is ([`BudgetScope`]), WHAT KIND of request spends it
//! ([`BudgetClass`]), which POOL of a line it counts ([`BudgetPool`]), and one counter as the gatewayhub's status
//! report carries it ([`BudgetCounter`]).
//!
//! The ledger that counts is `crates/vike-gatewayhub/src/budget/ledger.rs`'s `Budget`. These came down from it so the
//! two clients that carry its counters, the gatewayhub's and the datahub's relay of it, name ONE typed row: each kept a
//! string twin of its own, and they sit at one layer, where neither can name the other's.

use serde::{Deserialize, Serialize};
use vike_model::Venue;

/// WHOSE budget a counter is — the unit a venue's limiter counts per.
///
/// The word is the venue's: Binance meters `REQUEST_WEIGHT` per IP and `ORDERS` per account,
/// Hyperliquid meters its weight pool per IP, the WebSocket send meters count per CONNECTION, and a
/// venue that rate-limits per API key (OKX's sub-account limits, Bybit's per-UID ones) is a
/// [`BudgetScope::Key`]. Two requests from different scopes never compete, so two scopes are two counters
/// even for one venue and one host.
///
/// ⚠ A venue's table row ([`crate::VenueRateLimits`]) does not NAME the scope of its meters;
/// `crates/vike-gatewayhub/src/budget/ceiling.rs`'s `BudgetCeilingAxis::scope` states the convention wave 1 counts
/// under, and `Key` is in the vocabulary now so the tradehub's account budgets (wave 2) join without changing the
/// key's type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", remote = "Self")]
pub enum BudgetScope {
    /// The source IP address of this box: every process on it spends one budget.
    Ip,
    /// One venue account (a sub-account counts as its own).
    Account,
    /// One API key.
    Key,
    /// One network connection — a WebSocket's send meter.
    Connection,
}

// Every binary body (the gatewayhub's status report) carries a scope as its place, a readable one as its word
// (`vike_model::lease_codes`): append a variant, never insert or reorder.
vike_model::binary_coded_enum!(BudgetScope);

impl BudgetScope {
    /// The word `config show`-style output and the snapshot print, and the row's serde word.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            BudgetScope::Ip => "ip",
            BudgetScope::Account => "account",
            BudgetScope::Key => "key",
            BudgetScope::Connection => "connection",
        }
    }
}

/// The four kinds of traffic a venue budget carries, in priority order: WHAT KIND of request is spending, which
/// decides which part of a split budget it may draw from (`crates/vike-gatewayhub/src/budget/reserve.rs`'s
/// `BudgetSplit`).
///
/// * [`BudgetClass::Order`] — an order submit, cancel or modify. The one class that must never WAIT behind
///   a read, and the only one that may draw the order reserve.
/// * [`BudgetClass::Live`] — the live market-data plane's own traffic: a WebSocket subscribe frame, a
///   book re-seed. Its absence is a gap in a recorded tape.
/// * [`BudgetClass::Interactive`] — a request a person is waiting on: the chart seed, a catalog listing.
/// * [`BudgetClass::Bulk`] — a request nobody waits on: a backfill's pages.
///
/// ⚠ The order here is PRIORITY, not draw order: the split has two pools (the order reserve and the
/// shared pool), and the only distinction the arithmetic draws is `Order` against the rest. The
/// other three are named separately so a later wave's enforcement can queue them differently
/// without changing the call sites that classify their traffic today.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BudgetClass {
    /// Order submit, cancel, modify.
    Order,
    /// The live market-data plane.
    Live,
    /// A request a person is waiting on.
    Interactive,
    /// Bulk paging nobody waits on.
    Bulk,
}

impl BudgetClass {
    /// Every class, in priority order.
    pub const ALL: [BudgetClass; 4] =
        [BudgetClass::Order, BudgetClass::Live, BudgetClass::Interactive, BudgetClass::Bulk];

    /// May this class draw the order reserve? Only [`BudgetClass::Order`] does.
    #[must_use]
    pub const fn draws_order_reserve(self) -> bool {
        matches!(self, BudgetClass::Order)
    }

    /// The word the snapshot and a warning print.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            BudgetClass::Order => "order",
            BudgetClass::Live => "live",
            BudgetClass::Interactive => "interactive",
            BudgetClass::Bulk => "bulk",
        }
    }
}

/// **The two POOLS a budget line splits its ceiling into** (`crates/vike-gatewayhub/src/budget/reserve.rs`'s
/// `BudgetSplit`), each a row of the status report ([`BudgetCounter::class`]): the order reserve, which only
/// [`BudgetClass::Order`] draws, and the shared pool every other class draws, an order's overflow included.
///
/// Its place in [`BudgetPool::ALL`] is the pool's code on the gatewayhub's wire (protocol 8): append a pool, never
/// insert or reorder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BudgetPool {
    /// The order reserve.
    Order,
    /// What every other class draws.
    Shared,
}

impl BudgetPool {
    /// Every pool, in wire-code order.
    pub const ALL: [BudgetPool; 2] = [BudgetPool::Order, BudgetPool::Shared];

    /// The word the status row carries.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            BudgetPool::Order => "order",
            BudgetPool::Shared => "shared",
        }
    }
}

/// **One budget counter row of the gatewayhub's status report** (`vike_gatewayhub_client::proto::GatewayStatusReport::budget`;
/// the datahub's relay does not carry them, `vike_datahub_client::gateway_status`'s module doc). Each word serialises
/// as the string the row carried before it was typed in a readable form (JSON); in a binary body the venue is its code
/// and the scope its place (the gatewayhub's protocol 7), and on the gatewayhub's wire the pool and the host are codes
/// too (its protocol 8, through that wire's own twin of this row).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BudgetCounter {
    /// The venue: its code in a binary body, its word in a readable one.
    #[serde(with = "vike_model::venues::venue_coded")]
    pub venue: Venue,
    /// The host or market label the ceiling is keyed by: `spot` or `perp` where a venue meters its two markets
    /// apart, `all` ([`crate::venue_rate_limits::SINGLE_HOST`]) where it meters one pool. A word, not a type: the
    /// first wire form's frozen frame (`fixtures/gatewayhub_wire/v1_responses.jsonl`) carries another one, which the
    /// gatewayhub's wire carries as received where it codes these three.
    pub host: String,
    /// Whose budget it is.
    pub scope: BudgetScope,
    /// The POOL the row counts, a [`BudgetPool`]'s word: `order` (the order reserve) or `shared` (what every other
    /// class draws, an order's overflow included). A word, not a [`BudgetClass`]: `shared` names no class, and the
    /// frozen frame carries a class word here.
    pub class: String,
    /// Units used in the current window.
    pub used: u64,
    /// The published ceiling.
    pub cap: u64,
    /// The window length in milliseconds.
    pub window_ms: u64,
    /// How many requests WOULD have been throttled had enforcement been on.
    pub would_throttle: u64,
}

#[cfg(test)]
#[path = "venue_rate_budget_tests.rs"]
mod venue_rate_budget_tests;
