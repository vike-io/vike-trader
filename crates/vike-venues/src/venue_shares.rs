//! `shares_listed_for`: whether a venue's KEPT instrument list can carry a SHARE, the class a share split moves
//! (`vike_model::Contract::is_share`: a share, an ETF or a CFD on a share; decision 0289). A perpetual on a share is
//! no share (binance's TradFi perpetuals, aster's stock perpetuals, hyperliquid's builder-dex equities): the venue
//! adjusts a holder's contract, and the owner's word of 2026-12-29 reads binance as crypto alone.
//!
//! **Its one reader** is the datahub's share-split read (`crates/vike-datahub/src/instrument_lists.rs`'s
//! `stock_splits`): an ask whose every venue answers `false` reads no split from the settings store, and a split
//! the store holds of such a venue is served to nobody, whatever was asked, so every answer agrees.
//!
//! **Step 1 of the playbook** (`crates/vike-venues/CLAUDE.md`'s "Per-venue capability maps (the playbook)"): every
//! roster venue is a NAMED row, read from its bridge's catalog (`VenueCatalog::asset_classes` and the contracts its
//! parser writes). A venue whose catalog lists CFDs answers `true` whether or not its book holds a share CFD today:
//! a wrong `true` costs one read, a wrong `false` leaves a split unapplied. `User` and `Sim` keep the read (`true`).

use vike_model::Venue;

/// Whether `venue`'s kept list can carry a row `vike_model::Contract::is_share` answers `true` for.
#[must_use]
pub fn shares_listed_for(venue: Venue) -> bool {
    match venue {
        // Spot pairs and perpetuals, its TradFi perpetuals among them (`crates/bridges/binance/src/family/catalog.rs`'s
        // `ASSET_CLASSES`; aster reads the same family's).
        Venue::Binance | Venue::Aster => false,
        // Spot pairs and perpetuals (`crates/bridges/bybit/src/catalog.rs`'s `asset_classes`; hyperliquid's, its
        // builder-dex equities perpetuals too: `crates/bridges/hyperliquid/src/catalog.rs`).
        Venue::Bybit | Venue::Hyperliquid => false,
        // Coins' spot, perpetuals, futures and options (`crates/bridges/okx/src/catalog.rs`,
        // `crates/bridges/deribit/src/catalog.rs`).
        Venue::Okx | Venue::Deribit => false,
        // Outcome tokens (`crates/bridges/polymarket/src/catalog/mod.rs`).
        Venue::Polymarket => false,
        // FX pairs and CFDs, a share's among them (`crates/bridges/oanda/src/catalog.rs`, `crates/bridges/ig/src/catalog.rs`,
        // `crates/bridges/fxcm/src/catalog.rs`, `crates/bridges/ctrader/src/catalog.rs`), and dukascopy's share CFDs
        // (`AAPL.US/USD`: `crates/vike-datahub/src/stock_splits.rs`'s `yahoo_ticker`).
        Venue::Oanda | Venue::Ig | Venue::Fxcm | Venue::Ctrader | Venue::Dukascopy => true,
        // Shares and ETFs (`crates/bridges/alpaca/src/catalog.rs`; ibkr's stock rows).
        Venue::Alpaca | Venue::Ibkr => true,
        // vike:new-venue:row // TODO(new-venue: {venue}): can its kept list carry a share, an ETF or a CFD on a share?
        // vike:new-venue:row Venue::{Venue} => true,
        Venue::User | Venue::Sim => true,
    }
}

#[path = "venue_shares_tests.rs"]
#[cfg(test)]
mod venue_shares_tests;
