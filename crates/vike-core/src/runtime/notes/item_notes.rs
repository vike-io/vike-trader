//! **What a note's list names, item by item** ([`NoteCoreItem`]): a list item that is more than one bare value (a
//! name in its backticks, a series, a link and its source, a row's size and its instrument) is a sub-note of its own
//! (`vike_errors::List::of`), so the core builds no text for it: the item travels as its catalog id and typed params,
//! and a screen puts the words back. Each template is the item `format!` wrote before, byte for byte, pinned per
//! variant by `crates/vike-core/src/runtime/tests/notes/notes_render_back.rs`.

use super::watchdog::liveness_notes::AsDebug;
use vike_errors::List;
use vike_marketdata::Symbol;
use vike_marketdata::interval::BarInterval;
use vike_model::accounts::account_keys::{AccountLabel, AccountRef};
use vike_model::{MountId, OrderClientId, TradingState, Venue};
use vike_venues::link_deadman::DeadManLinkSource;

vike_errors::error_enum! {
    /// One item of a note's list (the module doc), each with its catalog id.
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteCoreItem with ids NoteCoreItemId {
        /// A name in its backticks: an input's, an account label's.
        Named { name: String } => "core.item.named": "`{name}`",
        /// A bar series in its backticks.
        Series { venue: Venue, symbol: Symbol, interval: BarInterval } => "core.item.series":
            "`{venue}:{symbol}:{interval}`",
        /// A link the link dead-man tripped on, and the source whose window expired.
        Link { venue: Venue, symbol: Symbol, source: AsDebug<DeadManLinkSource> } => "core.item.link":
            "{venue}/{symbol} [{source}]",
        /// An account a node-wide state reopened, and the stricter state it held before.
        Reopened { account: AccountRef, before: AsDebug<TradingState> } => "core.item.reopened":
            "{account} ({before})",
        /// The size a mount's own row still holds.
        Held { size: f64 } => "core.item.held": "{size:.8}",
        /// The size a mount's row of another instrument still holds.
        HeldOf { size: f64, venue: Venue, symbol: Symbol } => "core.item.held_of":
            "{size:.8} of {venue}/{symbol}",
        /// [`Self::HeldOf`], on another account of the venue.
        HeldOfAccount { size: f64, venue: Venue, account: AccountLabel, symbol: Symbol }
            => "core.item.held_of_account":
            "{size:.8} of {venue}/{account} {symbol}",
        /// An order the ownership file and the journal give to two mounts.
        OwnerConflict { order: OrderClientId, file: MountId, journal: MountId } => "core.item.owner_conflict":
            "{order} (file `{file}`, journal `{journal}`)",
        /// An open position of a book: its signed size and average price.
        Position { symbol: Symbol, size: f64, price: f64 } => "core.item.position":
            "{symbol} {size:+} @ {price}",
    }
}

impl NoteCoreItem {
    /// `items` as a note's list, each a sub-note. Built here, once and out of line: a site in the core's generic code
    /// calls this and instantiates no `List::of` body (`vike_errors::List::texts`'s doc carries the measurement).
    #[cold]
    #[inline(never)]
    pub(crate) fn list(items: Vec<NoteCoreItem>) -> List {
        List::of(items)
    }

    /// [`Self::Named`] of each of `names`, as a list.
    #[cold]
    #[inline(never)]
    pub(crate) fn named(names: &[String]) -> List {
        List::of(names.iter().map(|name| NoteCoreItem::Named { name: name.clone() }))
    }
}
