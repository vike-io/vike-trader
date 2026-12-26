//! **The order refusals the per-venue tables raise** (decision 0319; the errors plan's PR E): [`RefusalVenuesOrder`],
//! each literal the words its `format!` wrote, so an event's `reason` is the refusal's `Display` byte for byte and its
//! `error` the refusal's `checked_error()`. The submit-side lifetime gate
//! (`crate::venue_time_in_force::deny_unsupported_time_in_force`) and the capability sentences
//! (`crate::venue_caps::order_list_refusal`, `crate::venue_caps::exercise_refusal`,
//! `crate::venue_caps::unbuilt_kind_refusal`) answer with it, and so does an order command an FX venue's login held to
//! the FX open refuses (`crate::session::fx_login_closed`). The core-edge preflight's own refusal is
//! `crate::venue_caps::PreflightDeny`, a catalog of its own name.
//!
//! A lifetime is its `Debug` word in a `String` (`Fok`, `PostOnly`), the spelling the words always carried: the
//! renderer writes a hole's `Display`, and a `TimeInForce`'s is its lowercase wire word.

use vike_model::Venue;
use vike_model::orders::order::OrderType;

vike_errors::error_enum! {
    /// A venue table's refusal of an order (the module doc). Every one but the FX gate's ([`Self::FxLoginClosed`]) is
    /// the venue's capability: asking again gets the same answer.
    #[derive(Debug, Clone, PartialEq)]
    pub enum RefusalVenuesOrder with ids RefusalVenuesOrderId {
        /// A `PostOnly` order that is not a limit order (`crate::venue_time_in_force::deny_unsupported_time_in_force`).
        PostOnlyNeedsLimit { venue: String, order_type: OrderType } => outcome NotSent,
            "venues.order.post_only_needs_limit":
            "time_in_force PostOnly needs a limit order on {venue} (a {order_type} order would take liquidity) — \
             order refused, never silently sent as a taker",
        /// A lifetime (`tif`, its `Debug` word) the venue's row marks unsupported
        /// (`crate::venue_time_in_force::deny_unsupported_time_in_force`).
        TimeInForceUnsupported { tif: String, venue: String } => outcome NotSent,
            "venues.order.time_in_force_unsupported":
            "time_in_force {tif} is not supported on {venue} — order refused, never silently coerced",
        /// An order list's leg `leg`, reduce-only, of a kind the venue places no reduce-only order of
        /// (`crate::venue_caps::order_list_refusal`).
        ListReduceOnly { leg: usize, kind: OrderType, venue: Venue } => "venues.order_list.reduce_only_unsupported":
            "REDUCE_ONLY_UNSUPPORTED: leg={leg} kind={kind} venue={venue}",
        /// An OUO leg of a kind the venue cannot change (`crate::venue_caps::order_list_refusal`).
        ListOuoAmendRefused { leg: usize, kind: OrderType, venue: Venue } => "venues.order_list.ouo_amend_refused":
            "OUO_AMEND_REFUSED: leg={leg} kind={kind} venue={venue}: the venue cannot change this kind of resting \
             order, so a sibling's fill could not shrink it",
        /// An OUO leg the venue changes only by cancelling it first (`crate::venue_caps::order_list_refusal`).
        ListOuoAmendNotInPlace { leg: usize, kind: OrderType, venue: Venue }
            => "venues.order_list.ouo_amend_not_in_place":
            "OUO_TARGET_AMEND_NOT_IN_PLACE: leg={leg} kind={kind} venue={venue}: the venue changes this kind of \
             resting order only by cancelling it first, so a sibling's fill could not shrink it in place",
        /// A list with an OUO leg on a whole-exit venue, `why` its `crate::venue_caps::WHOLE_EXIT_VENUES` row's
        /// words (`crate::venue_caps::order_list_refusal`).
        ListOuoWholeExit { leg: usize, venue: Venue, why: &'static str } => "venues.order_list.ouo_whole_exit":
            "OUO_WHOLE_EXIT: leg={leg} venue={venue}: {why}",
        /// An option exercise on deribit (`crate::venue_caps::exercise_refusal`).
        ExerciseDeribit => "venues.exercise.deribit_european":
            "deribit's options are European and cash settled: each one exercises itself at expiry and none is \
             exercised before it (decision 0233)",
        /// An option exercise on ibkr (`crate::venue_caps::exercise_refusal`).
        ExerciseIbkr => "venues.exercise.ibkr_option_refused":
            "an ibkr option stays refused with its design (decision 0234), so no option is held there to exercise",
        /// An option exercise on alpaca (`crate::venue_caps::exercise_refusal`).
        ExerciseAlpaca => "venues.exercise.alpaca_deferred": "alpaca is deferred: its exercise call is not built",
        /// An option exercise on a venue that lists no option in this build (`crate::venue_caps::exercise_refusal`).
        ExerciseNoOption { venue: Venue } => "venues.exercise.no_option":
            "{venue} trades no option in this build, so there is nothing to exercise",
        /// A kind the venue's adapter builds no order of (`crate::venue_caps::unbuilt_kind_refusal`).
        KindNotBuilt { venue: Venue, kind: OrderType } => "venues.order.kind_not_built":
            "{venue} builds no `{kind}` order; refused, nothing was sent",
        /// An FX venue's login held back to the FX open (`crate::session::fx_login_closed`): `open` is that open, a UTC
        /// timestamp. Nothing was sent, and the same command after the open may be.
        FxLoginClosed { open: String } => outcome NotSent, "venues.order.fx_login_closed":
            "FX market closed: login at {open}",
    }
}

#[path = "refusals_tests.rs"]
#[cfg(test)]
mod refusals_tests;
