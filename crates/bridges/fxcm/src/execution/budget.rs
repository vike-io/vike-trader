//! The exec thread's time budgets: each command's worst case from the shim's own bounds, held under the default ack timeout and the confirm wait at compile time.

use super::*;

/// The pause between the two read-backs that settle a lost modify reply (bounded on purpose: the
/// exec thread is blocked for it).
pub(super) const MODIFY_REREAD_PAUSE: Duration = Duration::from_millis(1500);

/// How long a `confirm` worker waits for the exec thread's ACK. The ack only bounds the worker (it
/// is joined at `detach`); the events themselves are sent by the exec thread, so an ack that comes
/// late loses nothing. It must still outlast the worst case below, or the worker gives up on a
/// thread that is merely busy.
pub(super) const CONFIRM_REPLY_WAIT: Duration = Duration::from_secs(45);

/// The most time the exec thread spends in ONE command before it reaches the confirm lane, from the
/// shim's own bounds (`fcshim.cpp`): a placement <= 20 s, plus the subscription of an instrument the session meets for
/// the first time ([`crate::instrument::subscription::EXECUTION_BUDGET_MS`]); a modify = 10 s edit + 5 s read-back +
/// [`MODIFY_REREAD_PAUSE`] + 5 s read-back; both followed by the 5 s rate echo.
pub(super) const COMMAND_WORST_MS: u128 =
    PLACEMENT_WORST_MS + crate::instrument::subscription::EXECUTION_BUDGET_MS as u128 + 5_000;
/// One placement alone, from `fcshim.cpp`'s bounds (`ORDER_WAIT_MS` + the two pre-send refreshes + `LOOKUP_REFRESH_MS`).
pub(super) const PLACEMENT_WORST_MS: u128 = 20_000;
// The default of `guards.submit_ack_timeout_ms` (`vike_model::DEFAULT_SUBMIT_ACK_TIMEOUT`, 30 s): the stuck-order
// watchdog's confirm falls this long after a submit, and a FIRST order on an instrument may spend the subscription budget
// before its placement. That sum must stay under it, and it does by 2 s: raise `EXECUTION_BUDGET_MS` and this fails the
// build, not the watchdog.
const _: () = assert!(
    PLACEMENT_WORST_MS + (crate::instrument::subscription::EXECUTION_BUDGET_MS as u128)
        < vike_model::DEFAULT_SUBMIT_ACK_TIMEOUT.as_millis(),
    "a first order's subscription plus its placement must fit under the default ack timeout"
);
/// One closing leg alone, from `fcshim.cpp`'s bounds (`forex_connect_close_trade`: `PRESEND_REFRESH_MS` + `ORDER_WAIT_MS`).
pub(super) const CLOSE_LEG_WORST_MS: u128 = 12_500;
/// A close sends one order per trade it closes and starts another only while the elapsed time is under this, so the
/// whole command (the open-trades read of 2.5 s counted in the elapsed time, the last leg at its worst) ends inside the
/// default ack timeout, and the legs left over are named in the order's terminal ([`close::Closed::stopped`]).
pub(super) const CLOSE_LEG_START_MS: u128 = 15_000;
const _: () = assert!(
    CLOSE_LEG_START_MS + CLOSE_LEG_WORST_MS < vike_model::DEFAULT_SUBMIT_ACK_TIMEOUT.as_millis(),
    "a close's last leg must end under the default ack timeout"
);
/// One trade-bound exit alone, from `fcshim.cpp`'s bounds: the open-trades read and the exits read (`PRESEND_REFRESH_MS`
/// each) in front of `forex_connect_place_exit` (its own trades refresh, `ORDER_WAIT_MS`, and the one `LOOKUP_REFRESH_MS` lookup of a
/// reply that was lost). Nothing is subscribed first (an exit is reduce-only), and the rate echo that follows is the 5 s
/// `ECHO_REFRESH_MS`, so the whole command fits [`COMMAND_WORST_MS`] and ends inside the default ack timeout.
pub(super) const EXIT_WORST_MS: u128 = 2_500 + 2_500 + 2_500 + 10_000 + 5_000;
const _: () = assert!(
    EXIT_WORST_MS + 5_000 <= COMMAND_WORST_MS
        && EXIT_WORST_MS < vike_model::DEFAULT_SUBMIT_ACK_TIMEOUT.as_millis(),
    "an exit's reads, placement and lookup must end under the default ack timeout and inside the command bound"
);
/// One venue order of an exit that spans trades, alone, from `fcshim.cpp`'s bounds (`forex_connect_place_exit`: `PRESEND_REFRESH_MS`,
/// `ORDER_WAIT_MS` and the one `LOOKUP_REFRESH_MS` lookup of a reply that was lost).
pub(super) const EXIT_LEG_WORST_MS: u128 = 2_500 + 10_000 + 5_000;
/// An exit that spans trades places (or modifies, or cancels) one venue order per trade and starts another only while the
/// command has run under this (the two reads that open it are counted), so the last placement ends inside the default ack
/// timeout and the legs left over are named in the order's refusal.
pub(super) const EXIT_LEG_START_MS: u128 = 12_000;
const _: () = assert!(
    EXIT_LEG_START_MS + EXIT_LEG_WORST_MS < vike_model::DEFAULT_SUBMIT_ACK_TIMEOUT.as_millis(),
    "the last leg of an exit that spans trades must end under the default ack timeout"
);

pub(super) const MODIFY_WORST_MS: u128 =
    10_000 + 5_000 + MODIFY_REREAD_PAUSE.as_millis() + 5_000 + 5_000;
/// One `forex_connect_find_order` (the shim's `LOOKUP_REFRESH_MS`).
pub(super) const LOOKUP_WORST_MS: u128 = 5_000;
const _: () = assert!(
    COMMAND_WORST_MS + LOOKUP_WORST_MS < CONFIRM_REPLY_WAIT.as_millis()
        && MODIFY_WORST_MS + LOOKUP_WORST_MS < CONFIRM_REPLY_WAIT.as_millis(),
    "CONFIRM_REPLY_WAIT must outlast the slowest command plus one lookup"
);

/// The total time one pass over the confirm lane may spend, so a burst of confirms (each a bounded
/// `forex_connect_find_order`) cannot starve the commands and the event drain. Past it the rest stay queued for
/// the next pass of the loop, never dropped.
pub(super) const CONFIRM_DRAIN_BUDGET: Duration = Duration::from_secs(10);
const _: () = assert!(
    COMMAND_WORST_MS + CONFIRM_DRAIN_BUDGET.as_millis() < FRESH.as_millis(),
    "a busy exec thread must not read as a stuck one: the session's freshness outlasts one command and a confirm pass"
);
