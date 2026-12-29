//! **What the order watchdog says in the recent-events ring** ([`NoteCoreWatchdog`]: the delivery window,
//! `cold/delivery_window.rs`, and the cancel at shutdown, `cold/watchdog_orders.rs`), by catalog id and typed params,
//! never in words: the core writes the id word as the line and the note as its typed twin
//! (`crate::runtime::journaling::ring`'s `say_watchdog`), and a screen puts the words back (`vike_errors_table::words_of`). Each
//! template is the sentence the core wrote itself before, byte for byte
//! (`crates/vike-core/src/runtime/tests/notes/mounts_liveness_notes.rs` keeps the old `format!`s and proves it per variant).

use vike_marketdata::Symbol;
use vike_model::OrderClientId;
use vike_model::accounts::account_keys::AccountRef;

vike_errors::error_enum! {
    /// **A line of the order watchdog**: an order inside its instrument's delivery window, once per order, and the
    /// cancel-all at shutdown, once. `account` is the order's engine's route key, `hours` what is left to the
    /// delivery, in whole hours.
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteCoreWatchdog with ids NoteCoreWatchdogId {
        /// Our resting OPENING order inside its delivery window: cancelled.
        DeliveryWindowCancelling { account: AccountRef, order: OrderClientId, symbol: Symbol, hours: i64 }
            => "core.watchdog.delivery_window_cancelling":
            "DELIVERY WINDOW on {account}: cancelling our resting opening order {order} on {symbol}, {hours} h before \
             its delivery (a reduce-only order stays)",
        /// An ADOPTED order inside its window whose reduce-only flag nobody remembers: NOT cancelled.
        DeliveryWindowFlagUnknown { account: AccountRef, order: OrderClientId, symbol: Symbol, hours: i64 }
            => "core.watchdog.delivery_window_flag_unknown":
            "DELIVERY WINDOW on {account}: the adopted order {order} on {symbol} rests {hours} h before its delivery \
             and nothing remembers whether it only reduces, so it is NOT cancelled: cancel it by hand if it opens a \
             position",
        /// The shutdown cancelled `resting` resting orders; positions untouched.
        ShutdownCancelled { resting: usize } => "core.watchdog.shutdown_cancelled":
            "shutdown: cancelled {resting} resting order(s); positions untouched",
    }
}
