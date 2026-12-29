//! `SymbolPropertiesCache` over an injected instrument list: the three venues' spellings, the refusals, and the
//! listing cache. No network: the list is a counting closure over fixture rows.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use vike_gatewayhub_client::proto::SymbolPropertiesRefusalCode;
use vike_model::{
    AccountPerQuote, Asset, Contract, ContractFuture, ContractFutureDelivery, ContractFutureFamily,
    ContractPerp, ContractValue, Instrument, MS_PER_DAY, MS_PER_HOUR, Margining, NotionalKind,
    QuoteRate, SymbolProperties, Venue,
};

use super::{
    AccountLister, CurrencyLister, InstrumentList, NOT_ANSWERED, PerAccount, RateSource,
    SymbolLister, SymbolPropertiesCache, SymbolPropertiesCacheAccount,
    SymbolPropertiesCacheAccountListed, coded, verdict,
};

use vike_gatewayhub_client::test_support::fake_trade_peer::grid;

/// oanda's account-listed facts: the generic per-account facts over the bridge's spec, the bridge's test kept list
/// held first (decision 0290: a USER name is looked up as its kept row's wire name).
fn oanda_facts() -> SymbolPropertiesCacheAccountListed<vike_oanda::SymbolPropertiesAccountSpecOanda>
{
    vike_oanda::test_support::kept_list_for_tests();
    SymbolPropertiesCacheAccountListed::default()
}

fn perp(venue: &str, symbol: &str, margining: Margining, p: SymbolProperties) -> Instrument {
    Instrument::new(
        Venue::from_word(venue).expect("a venue word"),
        format!("{symbol}.P"),
        "BASE",
        "USDT",
        Contract::Perp(ContractPerp {
            margining,
            settle: Asset::USDT,
            value_currency: None,
            funding_interval_ms: None,
            settling_ms: None,
        }),
    )
    .with_properties(p)
}

fn spot(venue: &str, symbol: &str, p: SymbolProperties) -> Instrument {
    let venue = Venue::from_word(venue).expect("a venue word");
    Instrument::new(venue, symbol, "BASE", "USDT", Contract::CryptoSpot).with_properties(p)
}

/// A list that serves `rows` for every venue and counts how often it was asked.
fn counting(rows: Vec<Instrument>) -> (InstrumentList, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&calls);
    let list: InstrumentList = Arc::new(move |_venue| {
        seen.fetch_add(1, Ordering::SeqCst);
        Ok(rows.clone())
    });
    (list, calls)
}

fn binance_rows() -> Vec<Instrument> {
    vec![
        spot("binance", "SOLUSDT", grid(0.01, 0.001)),
        perp("binance", "SOLUSDT", Margining::Linear, grid(0.001, 1.0)),
        perp("binance", "COINUSD", Margining::Inverse, grid(0.1, 1.0)),
        perp("binance", "NOTICKUSDT", Margining::Linear, grid(0.0, 1.0)),
        perp("binance", "NOSTEPUSDT", Margining::Linear, grid(0.1, 0.0)),
    ]
}

fn dated(symbol: &str, margining: Margining, expiry_ms: i64, p: SymbolProperties) -> Instrument {
    Instrument::new(
        Venue::Bybit,
        symbol,
        "BASE",
        "USDT",
        Contract::Future(ContractFuture {
            margining,
            settle: Asset::USDT,
            value_currency: None,
            expiry_ms,
            tenor: None,
            delivery: ContractFutureDelivery::Unknown,
            family: ContractFutureFamily::Crypto,
        }),
    )
    .with_venue_word(if margining == Margining::Linear {
        "LinearFutures"
    } else {
        "InverseFutures"
    })
    .with_properties(p)
}
fn perp_inverse() -> Contract {
    Contract::Perp(ContractPerp {
        margining: Margining::Inverse,
        settle: Asset::from_word("BTC").expect("an asset code"),
        value_currency: None,
        funding_interval_ms: None,
        settling_ms: None,
    })
}
fn equity(symbol: &str, p: SymbolProperties) -> Instrument {
    Instrument::new(
        Venue::Alpaca,
        symbol,
        symbol,
        "USD",
        Contract::Equity(vike_model::ContractEquity {
            exchange: Some("NASDAQ".into()),
            currency: Some(Asset::USD),
        }),
    )
    .with_properties(p)
}
/// Two account keys (label and tier, as `TradeLaneBridge` composes them).
const ACCOUNT_A: &str = "DEFAULT/demo";
const ACCOUNT_B: &str = "second/demo";
fn alpaca_rows() -> Vec<Instrument> {
    vec![
        equity("AAPL", grid(0.01, 1.0)),
        equity("NOTICK", grid(0.0, 1.0)),
        Instrument::new(Venue::Alpaca, "BTC/USD", "BTC", "USD", Contract::CryptoSpot)
            .with_properties(SymbolProperties { min_qty: 0.000016, ..grid(1.0, 0.000000001) }),
        Instrument::new(Venue::Alpaca, "ETH/USD", "ETH", "USD", Contract::CryptoSpot)
            .with_properties(grid(0.1, 0.000000001)),
        Instrument::new(Venue::Alpaca, "SHIB/USD", "SHIB", "USD", Contract::CryptoSpot)
            .with_properties(grid(0.000001, 1.0)),
    ]
}
/// A lister that serves the row named by the symbol asked (the venue's one-asset read: an unknown
/// symbol is an empty answer) and counts how often the venue was asked.
fn account_lister(rows: Vec<Instrument>) -> (AccountLister, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&calls);
    let lister: AccountLister = Arc::new(move |symbol| {
        seen.fetch_add(1, Ordering::SeqCst);
        Ok(rows.iter().filter(|r| r.raw_symbol == symbol).cloned().collect())
    });
    (lister, calls)
}
fn fx(name: &str, tick: f64, step: f64) -> Instrument {
    let (base, quote) = name.split_once('_').expect("an OANDA name has an underscore");
    Instrument::new(
        Venue::Oanda,
        name,
        base,
        quote,
        Contract::Fx(vike_model::ContractFx {
            pip_size: Some(0.0001),
            lot_size: None,
            swap_long: None,
            swap_short: None,
        }),
    )
    .with_properties(SymbolProperties {
        tick_size: tick,
        step_size: step,
        min_qty: step,
        max_qty: 1e8,
        ..Default::default()
    })
}
fn oanda_rows() -> Vec<Instrument> {
    vec![
        fx("EUR_USD", 0.00001, 1.0),
        fx("GBP_USD", 0.00001, 1.0),
        fx("EUR_GBP", 0.00001, 1.0),
        fx("USD_JPY", 0.001, 1.0),
        fx("XAU_USD", 0.001, 1.0),
        fx("SPX500_USD", 0.1, 0.1),
        fx("FRACT_USD", 0.00001, 0.1),
        fx("NOTICK_USD", 0.0, 1.0),
    ]
}
/// A lister that serves `rows` for an account whose home currency is `currency`; counts the asks.
fn oanda_lister(currency: &str, rows: Vec<Instrument>) -> (CurrencyLister, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&calls);
    let currency = currency.to_string();
    let lister: CurrencyLister = Arc::new(move || {
        seen.fetch_add(1, Ordering::SeqCst);
        Ok((currency.clone(), rows.clone()))
    });
    (lister, calls)
}
/// The one rate record a source answers, `account_per_quote` account units per ONE `quote` unit.
fn quote_rate(quote: &str, account_per_quote: f64, as_of_ms: i64) -> QuoteRate {
    let account_per_quote = AccountPerQuote::new(account_per_quote).expect("a rate");
    QuoteRate {
        quote_currency: vike_model::Asset::from_word(quote).expect("a currency"),
        account_per_quote,
        as_of_ms,
    }
}
/// A rate source over the account's home conversions as a table `(quote currency, account per quote)`: the
/// composition's closure in miniature (`TradeLaneBridge::account_listed_facts`), so the contract the facts rely on is
/// the same: `Ok(None)` for a pair quoted in the home currency, `Ok(Some(rate))` for a priced one, `Err` for
/// a currency it holds no rate for. Counts the asks.
fn rates(table: &[(&str, f64)], as_of_ms: i64) -> (RateSource, Arc<AtomicUsize>) {
    let asked = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&asked);
    let table: Vec<(String, f64)> = table.iter().map(|(c, r)| ((*c).to_string(), *r)).collect();
    let source: RateSource = Arc::new(move |instrument: &str, home: &str| {
        seen.fetch_add(1, Ordering::SeqCst);
        let quote = instrument.split_once('_').map(|(_, q)| q).unwrap_or_default();
        if quote == home {
            return Ok(None);
        }
        match table.iter().find(|(c, _)| c == quote) {
            Some((c, r)) => Ok(Some(quote_rate(c, *r, as_of_ms))),
            None => Err(verdict(format!("oanda: no rate for {quote} in {home}"))),
        }
    });
    (source, asked)
}

#[cfg(test)]
#[path = "symbol_facts_tests/alpaca.rs"]
mod alpaca;
#[cfg(test)]
#[path = "symbol_facts_tests/binance.rs"]
mod binance;
#[cfg(test)]
#[path = "symbol_facts_tests/ctrader.rs"]
mod ctrader;
#[cfg(test)]
#[path = "symbol_facts_tests/deribit.rs"]
mod deribit;
#[cfg(test)]
#[path = "symbol_facts_tests/hyperliquid.rs"]
mod hyperliquid;
#[cfg(test)]
#[path = "symbol_facts_tests/listing.rs"]
mod listing;
#[cfg(test)]
#[path = "symbol_facts_tests/oanda.rs"]
mod oanda;
#[cfg(test)]
#[path = "symbol_facts_tests/okx.rs"]
mod okx;
#[cfg(test)]
#[path = "symbol_facts_tests/refusals.rs"]
mod refusals;
