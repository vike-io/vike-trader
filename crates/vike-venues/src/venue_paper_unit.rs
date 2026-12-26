//! `unit_stated_over_demo_login`: whether a venue's PAPER book takes the unit no name fixes (one contract's size)
//! from the NODE, read over the venue's DEMO login, rather than from the name or the kept row.
//!
//! **Its readers.** The paper book's refusal of such a symbol (`crates/vike-paper/src/client.rs`'s
//! `paper_contract_value`) says the missing demo login in the owner's words; the paper START says no refusal for it
//! (`crates/vike-tradehub-core/src/paper_fallback.rs`'s `paper_engine`: it runs before any statement can exist); and
//! the node states the unit, picks the demo lease the lane tick is read over and names that lease in the tick's
//! refusal (`crates/vike-tradehub/src/venue_backend/gateway/trade_lease_registry/demo_login.rs`'s
//! `state_paper_units`, `lane_tick` and `lease_key`). It was `vike_paper`'s `venue == "ig"` until 2026-12-09.
//!
//! **Step 1 of the playbook** (`crates/vike-venues/CLAUDE.md`'s "Per-venue capability maps (the playbook)"): every
//! roster venue is a NAMED row, the answer the old word compare gave. A book with no venue behind it (`sim`, `user`)
//! is `false`: the paper book keeps linear 1.0 for it.

use vike_model::Venue;

/// **Whether `venue`'s paper book takes the unit no name fixes from the NODE, read over the venue's DEMO login**
/// (ig, the owner's ruling of 2026-11-16: an epic's `contractSize`): the book's refusal of such a symbol stands only
/// until the engine states the unit (`ExecutionClient::on_contract_value`), so it is no refusal a paper START can
/// judge. Whether a demo login runs to state it is the node's to say (`TradeLeaseRegistry::state_paper_units`, in
/// `vike-tradehub`). One NAMED row per roster venue.
#[must_use]
pub fn unit_stated_over_demo_login(venue: Venue) -> bool {
    match venue {
        // Every epic's `contractSize` is its market row's (`crates/vike-catalog/src/inverse.rs`'s `contract_value`
        // values no ig name), and the node reads it over ig's demo login.
        Venue::Ig => true,
        // A unit only the row states (a future's multiplier, a CFD's `ContractMultiplier`) is the book's refusal in
        // words (`crates/vike-paper/src/client.rs`'s `paper_contract_value`): no login states it.
        Venue::Ibkr | Venue::Fxcm => false,
        // The name or the kept row values the unit (`crates/vike-catalog/src/inverse.rs`'s `kept_contract_value`),
        // or the book refuses it in words (an inverse face no kept row states, a deribit coin option).
        Venue::Binance
        | Venue::Bybit
        | Venue::Okx
        | Venue::Deribit
        | Venue::Hyperliquid
        | Venue::Aster
        | Venue::Alpaca
        | Venue::Oanda
        | Venue::Ctrader
        | Venue::Dukascopy
        | Venue::Polymarket => false,
        // vike:new-venue:row Venue::{Venue} => false, // TODO(new-venue: {venue}): does a login of the venue state a unit its name does not fix?
        Venue::User | Venue::Sim => false,
    }
}

#[path = "venue_paper_unit_tests.rs"]
#[cfg(test)]
mod venue_paper_unit_tests;
