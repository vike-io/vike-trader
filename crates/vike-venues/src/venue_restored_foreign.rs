//! `RestoredForeignRow`: what the trading node does with the foreign-quoted symbols the JOURNAL says a venue's
//! restored engine held (a position quoted in another currency than the account's, whose rate is as old as the
//! snapshot).
//!
//! **Its one reader** is the tradehub's adapter start (`crates/vike-tradehub/src/venue_backend/gateway.rs`'s
//! `start_adapter`). On a [`RestoredForeign::RateTimer`] row it hands the journaled symbols to the lease registry,
//! whose rate timer keeps their rates fresh whether or not the boot's re-admission reaches them and says so when it
//! cannot (`crates/vike-tradehub/src/venue_backend/gateway/trade_lease_registry/rates.rs`'s `owed_symbols` and
//! `unrefreshed_held`), and it holds the account's reconcile balance until the daemon's reconcile client was told
//! each of them (`crates/vike-tradehub/src/venue_backend/gateway/balance_gate.rs`'s `Untold`). On a
//! [`RestoredForeign::BootPass`] row it does neither: the restored positions are left to the boot's re-admission
//! pass, as they always were.
//!
//! **Step 1 of the playbook** (`crates/vike-venues/CLAUDE.md`'s "Per-venue capability maps (the playbook)"): every
//! roster venue is a NAMED row, and the rows say byte for byte what the hub's `q.venue == "ibkr"` arm said (th-5,
//! 2026-12-09): ibkr alone is `RateTimer`.

use vike_model::Venue;

/// What the node does with a venue's journaled foreign-quoted symbols at an adapter start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestoredForeign {
    /// The rate timer keeps their rates fresh, and the reconcile balance waits until each was told to the daemon.
    RateTimer,
    /// Left to the boot's re-admission pass: the timer tracks none and the balance waits for none.
    BootPass,
}

/// One venue's declaration: the answer and why.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RestoredForeignRow {
    pub restored: RestoredForeign,
    /// Why, citing the code (a `path`'s `symbol`, never a line number).
    pub reason: &'static str,
}

const fn boot_pass(reason: &'static str) -> RestoredForeignRow {
    RestoredForeignRow { restored: RestoredForeign::BootPass, reason }
}

/// The reason of every venue whose lane rates no other currency: no engine of it holds a foreign-quoted symbol.
const NO_RATE: &str = "its lane rates no other currency (`crates/vike-venues/src/venue_currency.rs`'s \
     `VENUE_CURRENCY`), so no restored engine of it holds a foreign-quoted symbol";

/// The reason of every rate-source venue but ibkr.
const BOOT_PASS: &str = "its restored foreign-quoted positions are left to the boot's re-admission pass, as they \
     always were";

/// The row of `venue`.
#[must_use]
pub fn restored_foreign_for(venue: Venue) -> RestoredForeignRow {
    match venue {
        Venue::Ibkr => RestoredForeignRow {
            restored: RestoredForeign::RateTimer,
            reason: "its balance is the cash of the MOUNTED contract's currency \
                     (`crates/vike-venues/src/venue_currency.rs`'s `IBKR`), and the daemon's new reconcile client is \
                     told a journaled foreign stock only by the boot's re-admission, which runs after the start",
        },
        Venue::Oanda | Venue::Ctrader | Venue::Dukascopy | Venue::Ig | Venue::Fxcm => {
            boot_pass(BOOT_PASS)
        }
        Venue::Binance
        | Venue::Bybit
        | Venue::Okx
        | Venue::Deribit
        | Venue::Polymarket
        | Venue::Alpaca
        | Venue::Aster
        | Venue::Hyperliquid => boot_pass(NO_RATE),
        // vike:new-venue:row // TODO(new-venue: {venue}): a venue whose lane rates another currency says what its restored foreign-quoted positions need
        // vike:new-venue:row Venue::{Venue} => boot_pass(NO_RATE),
        Venue::User | Venue::Sim => boot_pass("not a roster venue"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vike_model::VENUES;

    /// The whole table, verbatim: the hub's `q.venue == "ibkr"` arm, one named row per roster venue.
    #[test]
    fn the_restored_foreign_matrix_is_pinned_verbatim() {
        use RestoredForeign::{BootPass, RateTimer};
        #[rustfmt::skip]
        const MATRIX: &[(&str, RestoredForeign)] = &[
            ("binance",     BootPass),
            ("bybit",       BootPass),
            ("okx",         BootPass),
            ("deribit",     BootPass),
            ("oanda",       BootPass),
            ("ig",          BootPass),
            ("fxcm",        BootPass),
            ("dukascopy",   BootPass),
            ("polymarket",  BootPass),
            ("ibkr",        RateTimer),
            ("ctrader",     BootPass),
            ("alpaca",      BootPass),
            ("aster",       BootPass),
            ("hyperliquid", BootPass),
            // vike:new-venue:row ("{venue}", BootPass), // TODO(new-venue: {venue}): move with its row above
        ];
        assert_eq!(MATRIX.len(), VENUES.len(), "the pin names every roster venue once");
        let fallback = restored_foreign_for(Venue::User);
        for &(v, restored) in MATRIX {
            assert!(VENUES.contains(&v), "{v} is not a roster venue");
            let row = restored_foreign_for(crate::venue_of(v));
            assert_eq!(row.restored, restored, "{v}");
            assert_ne!(row, fallback, "{v} rides the unknown-venue fallback");
        }
        assert_eq!(fallback.restored, BootPass, "no venue behind the book: nothing is kept");
    }
}
