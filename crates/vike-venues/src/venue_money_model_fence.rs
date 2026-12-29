//! `MoneyModelFenceRow`: whether a venue's adapter adds an instrument to an engine only of the money model its MOUNT
//! counts in (inverse: an amount of US dollars; linear: an amount of the base coin), and none to an engine mounted on
//! anything but a perpetual or a dated future. A venue that lists both models and options on one account, while an
//! engine counts money one way (decision 0233), has this fence; the tradehub's door says it first, in that venue's own
//! words (`crates/vike-tradehub/src/server/symbol_admission/money_model.rs`'s `money_model_refusal`), before the
//! fences every venue shares (`contract_kind_refusal`, `settle_coin_refusal` in the same file).
//!
//! **Step 1 of the playbook** (`crates/vike-venues/CLAUDE.md`'s "Per-venue capability maps (the playbook)"): every
//! roster venue is a NAMED row citing where it was read, and deribit alone is [`MoneyModelFence::MountedFuture`], as
//! the door judged by the venue's name before this row. Its one reader is the door's symbol admission
//! (`crates/vike-tradehub/src/server/symbol_admission/plan.rs`'s `plan_submit_symbol`), by the typed venue of the
//! account key it already read.

use vike_model::Venue;

/// Whether the venue fences an added instrument by its engine's mount.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoneyModelFence {
    /// An engine mounted on a perpetual or a dated future adds an instrument of its mount's money model only, and one
    /// mounted on anything else (an option) adds none: refused in the venue's own words.
    MountedFuture,
    /// No fence of the venue's own: an added instrument meets the shared contract-kind and settle-coin fences alone.
    Shared,
}

/// One venue's answer and where it was read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MoneyModelFenceRow {
    pub fence: MoneyModelFence,
    /// Why, citing the code (a `path`'s `symbol`, never a line number).
    pub why: &'static str,
}

const fn row(fence: MoneyModelFence, why: &'static str) -> MoneyModelFenceRow {
    MoneyModelFenceRow { fence, why }
}

/// The `why` of every venue with no fence of its own.
const SHARED: &str = "its adapter has no rule of its own by the mount's money model: an added instrument meets \
     the door's shared fences (`crates/vike-tradehub/src/server/symbol_admission/money_model.rs`'s \
     `contract_kind_refusal` and `settle_coin_refusal`, decisions 0233 and 0258)";

/// The row of `venue`.
#[must_use]
pub fn money_model_fence_for(venue: Venue) -> MoneyModelFenceRow {
    use MoneyModelFence::{MountedFuture, Shared};
    match venue {
        Venue::Deribit => row(
            MountedFuture,
            "its adapter signs another instrument only of the money model of the instrument the account is \
             mounted on, and none for an account mounted on an option \
             (`crates/bridges/deribit/src/execution/rest.rs`'s `money_model_of_mount_row` and `admits_in_words`): \
             the venue lists inverse and linear futures and options on one account, and an engine counts money \
             one way (decision 0233)",
        ),
        Venue::Binance
        | Venue::Bybit
        | Venue::Okx
        | Venue::Oanda
        | Venue::Ig
        | Venue::Fxcm
        | Venue::Dukascopy
        | Venue::Polymarket
        | Venue::Ibkr
        | Venue::Ctrader
        | Venue::Alpaca
        | Venue::Aster
        | Venue::Hyperliquid => row(Shared, SHARED),
        // vike:new-venue:row // TODO(new-venue: {venue}): does its adapter admit an instrument only of its mount's money model?
        // vike:new-venue:row Venue::{Venue} => row(Shared, SHARED),
        Venue::User | Venue::Sim => row(Shared, "not a roster venue"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vike_model::VENUES;

    /// The whole table, verbatim: deribit alone fences by its mount, every other roster venue is a NAMED shared
    /// row, and none rides the fallback.
    #[test]
    fn the_money_model_fence_matrix_is_pinned_verbatim() {
        use MoneyModelFence::{MountedFuture, Shared};
        #[rustfmt::skip]
        const MATRIX: &[(&str, MoneyModelFence)] = &[
            ("binance",     Shared),
            ("bybit",       Shared),
            ("okx",         Shared),
            ("deribit",     MountedFuture),
            ("oanda",       Shared),
            ("ig",          Shared),
            ("fxcm",        Shared),
            ("dukascopy",   Shared),
            ("polymarket",  Shared),
            ("ibkr",        Shared),
            ("ctrader",     Shared),
            ("alpaca",      Shared),
            ("aster",       Shared),
            ("hyperliquid", Shared),
            // vike:new-venue:row ("{venue}", Shared), // TODO(new-venue: {venue}): move with the row above
        ];
        assert_eq!(MATRIX.len(), VENUES.len(), "the pin names every roster venue once");
        let fallback = money_model_fence_for(Venue::User);
        assert_eq!(fallback, money_model_fence_for(Venue::Sim));
        assert_eq!(
            fallback.fence, Shared,
            "a book with no venue behind it is fenced by nothing of its own"
        );
        for &(venue, fence) in MATRIX {
            assert!(VENUES.contains(&venue), "{venue} is not a roster venue");
            let row = money_model_fence_for(crate::venue_of(venue));
            assert_eq!(row.fence, fence, "{venue}");
            assert_ne!(row, fallback, "{venue} rides the unknown-venue fallback");
        }
    }
}
