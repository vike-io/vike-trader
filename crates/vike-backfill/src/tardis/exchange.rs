//! Tardis' exchange ids and the [`Market`] each one's history is kept under (the owner's provider + market
//! ruling of 2026-11-28): an id of a venue a bridge trades is that venue's market (`binance-futures` is
//! binance's), an id of a crypto exchange no bridge trades is its [`Exchange`]. The table is tardis'
//! vocabulary, so it lives beside the source; it is CLOSED, and an id not in it is refused before any fetch.
//!
//! Each id also states the PRODUCTS it lists ([`TardisProduct`]): a venue lists spot and perpetuals under
//! several tardis ids and one symbol spelling (`binance` and `binance-futures` both list `BTCUSDT`), so the
//! series named by its STORE name (`BTCUSDT.P`, decision 0290) is fetched from the one id whose products admit
//! the instrument's kept row, never from another.

use vike_model::{Contract, Exchange, Margining, Market, Venue};

use crate::CollectError;
use crate::provider_market::RefusalBackfillProviderMarket;

/// What one tardis exchange id lists, judged against an instrument's kept row (its `Contract`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TardisProduct {
    /// Spot pairs only.
    Spot,
    /// Linear (quote-margined) perpetuals and futures only.
    LinearDerivatives,
    /// Inverse (coin-margined) perpetuals and futures only.
    InverseDerivatives,
    /// Perpetuals and futures of either margining.
    Derivatives,
    /// Perpetual swaps only.
    Perps,
    /// Dated futures only.
    Futures,
    /// Listed options only.
    Options,
    /// Every product the venue lists, under one id.
    Every,
}

impl TardisProduct {
    /// Whether an instrument of `contract` is listed under an id of this product.
    #[must_use]
    pub fn admits(self, contract: &Contract) -> bool {
        let derivative = matches!(contract, Contract::Perp(_) | Contract::Future(_));
        match self {
            TardisProduct::Spot => matches!(contract, Contract::CryptoSpot),
            TardisProduct::LinearDerivatives => {
                derivative && contract.margining() == Some(Margining::Linear)
            }
            TardisProduct::InverseDerivatives => {
                derivative && contract.margining() == Some(Margining::Inverse)
            }
            TardisProduct::Derivatives => derivative,
            TardisProduct::Perps => matches!(contract, Contract::Perp(_)),
            TardisProduct::Futures => matches!(contract, Contract::Future(_)),
            TardisProduct::Options => matches!(contract, Contract::Option(_)),
            TardisProduct::Every => true,
        }
    }
}

/// Every tardis exchange id this build stores, the market its rows are kept under and what it lists, in
/// tardis' own order of families. An `Exchange` market's products are not judged (no kept row names them).
pub const TARDIS_EXCHANGES: [(&str, Market, TardisProduct); 40] = [
    ("binance", Market::Venue(Venue::Binance), TardisProduct::Spot),
    ("binance-futures", Market::Venue(Venue::Binance), TardisProduct::LinearDerivatives),
    ("binance-delivery", Market::Venue(Venue::Binance), TardisProduct::InverseDerivatives),
    ("binance-options", Market::Venue(Venue::Binance), TardisProduct::Options),
    ("bybit", Market::Venue(Venue::Bybit), TardisProduct::Derivatives),
    ("bybit-spot", Market::Venue(Venue::Bybit), TardisProduct::Spot),
    ("bybit-options", Market::Venue(Venue::Bybit), TardisProduct::Options),
    ("okex", Market::Venue(Venue::Okx), TardisProduct::Spot),
    ("okex-swap", Market::Venue(Venue::Okx), TardisProduct::Perps),
    ("okex-futures", Market::Venue(Venue::Okx), TardisProduct::Futures),
    ("okex-options", Market::Venue(Venue::Okx), TardisProduct::Options),
    ("deribit", Market::Venue(Venue::Deribit), TardisProduct::Every),
    ("hyperliquid", Market::Venue(Venue::Hyperliquid), TardisProduct::Every),
    ("coinbase", Market::Exchange(Exchange::Coinbase), TardisProduct::Every),
    ("kraken", Market::Exchange(Exchange::Kraken), TardisProduct::Every),
    ("bitmex", Market::Exchange(Exchange::Bitmex), TardisProduct::Every),
    ("bitfinex", Market::Exchange(Exchange::Bitfinex), TardisProduct::Every),
    ("bitfinex-derivatives", Market::Exchange(Exchange::Bitfinex), TardisProduct::Every),
    ("bitstamp", Market::Exchange(Exchange::Bitstamp), TardisProduct::Every),
    ("gemini", Market::Exchange(Exchange::Gemini), TardisProduct::Every),
    ("kucoin", Market::Exchange(Exchange::Kucoin), TardisProduct::Every),
    ("kucoin-futures", Market::Exchange(Exchange::Kucoin), TardisProduct::Every),
    ("huobi", Market::Exchange(Exchange::Huobi), TardisProduct::Every),
    ("huobi-dm", Market::Exchange(Exchange::Huobi), TardisProduct::Every),
    ("huobi-dm-swap", Market::Exchange(Exchange::Huobi), TardisProduct::Every),
    ("huobi-dm-linear-swap", Market::Exchange(Exchange::Huobi), TardisProduct::Every),
    ("gate-io", Market::Exchange(Exchange::Gateio), TardisProduct::Every),
    ("gate-io-futures", Market::Exchange(Exchange::Gateio), TardisProduct::Every),
    ("bitget", Market::Exchange(Exchange::Bitget), TardisProduct::Every),
    ("bitget-futures", Market::Exchange(Exchange::Bitget), TardisProduct::Every),
    ("phemex", Market::Exchange(Exchange::Phemex), TardisProduct::Every),
    ("crypto-com", Market::Exchange(Exchange::Cryptocom), TardisProduct::Every),
    ("upbit", Market::Exchange(Exchange::Upbit), TardisProduct::Every),
    ("bitflyer", Market::Exchange(Exchange::Bitflyer), TardisProduct::Every),
    ("poloniex", Market::Exchange(Exchange::Poloniex), TardisProduct::Every),
    ("okcoin", Market::Exchange(Exchange::Okcoin), TardisProduct::Every),
    ("woo-x", Market::Exchange(Exchange::Woox), TardisProduct::Every),
    ("ascendex", Market::Exchange(Exchange::Ascendex), TardisProduct::Every),
    ("delta", Market::Exchange(Exchange::Delta), TardisProduct::Every),
    ("dydx", Market::Exchange(Exchange::Dydx), TardisProduct::Every),
];

/// The market and products of tardis' `exchange` id: [`TARDIS_EXCHANGES`]' row, EXACT (tardis' ids are lower
/// case).
///
/// # Errors
/// [`RefusalBackfillProviderMarket::TardisExchangeUnknown`], naming every id the table has.
pub fn row_of(exchange: &str) -> Result<(Market, TardisProduct), CollectError> {
    let row = TARDIS_EXCHANGES.iter().find(|(id, _, _)| *id == exchange);
    row.map(|(_, market, product)| (*market, *product)).ok_or_else(|| {
        let known = TARDIS_EXCHANGES.map(|(id, _, _)| id).join(", ");
        let refusal = RefusalBackfillProviderMarket::TardisExchangeUnknown {
            exchange: exchange.to_string(),
            known,
        };
        CollectError::Refused(refusal.carried())
    })
}

/// The market tardis' `exchange` id is kept under ([`row_of`]).
///
/// # Errors
/// [`row_of`]'s.
pub fn market_of(exchange: &str) -> Result<Market, CollectError> {
    row_of(exchange).map(|(market, _)| market)
}

#[cfg(test)]
mod tests {
    use super::*;
    use vike_model::{ContractFuture, ContractFutureDelivery, ContractFutureFamily, ContractPerp};

    fn perp(margining: Margining) -> Contract {
        Contract::Perp(ContractPerp {
            margining,
            settle: vike_model::Asset::USDT,
            value_currency: None,
            funding_interval_ms: None,
            settling_ms: None,
        })
    }

    /// Every row reads back as its market, an id is listed once, every `Exchange` is some id's, and an id
    /// outside the table (Binance.US, a wrong case, the market's own word) is refused.
    #[test]
    fn every_id_reads_as_its_market_and_no_other_is_read() {
        for (id, market, product) in TARDIS_EXCHANGES {
            assert_eq!(row_of(id).expect(id), (market, product), "{id}");
        }
        let mut ids = TARDIS_EXCHANGES.map(|(id, _, _)| id).to_vec();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), TARDIS_EXCHANGES.len(), "an id is listed once");
        for exchange in Exchange::ALL {
            assert!(
                TARDIS_EXCHANGES.iter().any(|(_, m, _)| *m == Market::Exchange(exchange)),
                "{exchange} is no tardis id's market"
            );
        }
        assert_eq!(market_of("binance-futures").unwrap(), Market::Venue(Venue::Binance));
        for refused in ["binance-us", "Binance", "okx", ""] {
            let CollectError::Refused(why) = market_of(refused).unwrap_err() else {
                panic!("{refused}: a refusal, before any fetch")
            };
            assert!(why.rendered().contains("backfill.tardis.exchange.unknown"), "{refused}");
        }
    }

    /// A perpetual is binance-futures' (linear) or binance-delivery's (inverse), never binance spot's, and a spot
    /// pair is the spot id's alone: the one id a store name is fetched from.
    #[test]
    fn each_id_admits_its_own_products_alone() {
        let (linear_perp, inverse_perp) = (perp(Margining::Linear), perp(Margining::Inverse));
        let future = Contract::Future(ContractFuture {
            margining: Margining::Linear,
            settle: vike_model::Asset::USDT,
            value_currency: None,
            expiry_ms: 1_766_620_800_000,
            tenor: None,
            delivery: ContractFutureDelivery::Cash,
            family: ContractFutureFamily::Crypto,
        });
        let spot = Contract::CryptoSpot;
        let (_, spot_id) = row_of("binance").unwrap();
        let (_, usdm) = row_of("binance-futures").unwrap();
        let (_, coinm) = row_of("binance-delivery").unwrap();
        assert!(spot_id.admits(&spot) && !spot_id.admits(&linear_perp));
        assert!(usdm.admits(&linear_perp) && usdm.admits(&future) && !usdm.admits(&inverse_perp));
        assert!(coinm.admits(&inverse_perp) && !coinm.admits(&linear_perp) && !coinm.admits(&spot));
        assert!(row_of("okex-swap").unwrap().1.admits(&linear_perp));
        assert!(!row_of("okex-swap").unwrap().1.admits(&future));
        assert!(row_of("deribit").unwrap().1.admits(&spot));
    }
}
