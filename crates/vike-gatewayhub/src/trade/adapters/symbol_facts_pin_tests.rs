//! **Every sentence and every answer of `SymbolPropertiesCache`, byte for byte**, through its public entries (`facts`, `facts_on`,
//! `SymbolPropertiesCacheAccount::facts`, the account-listed cache), pinned before each venue's arm moved into its bridge (owner ruling
//! 2026-11-12: one-venue code lives in its bridge, the shared crate holds the one generic type). The older tests check a
//! word of most refusals (`contains`); these check the WHOLE text and the WHOLE answer, which key each list and lister
//! is asked under, and the order the checks run in where two could refuse one row. Hand-built rows; no network.

use std::sync::{Arc, Mutex};

use vike_gatewayhub_client::proto::{
    SymbolPropertiesRefusal, SymbolPropertiesRefusalCode, SymbolPropertiesWire,
};
use vike_gatewayhub_client::test_support::fake_trade_peer::grid;
use vike_model::{
    Asset, Contract, ContractFuture, ContractFutureDelivery, ContractFutureFamily, ContractPerp,
    ContractValue, Instrument, MS_PER_DAY, MarginMode, Margining, SymbolProperties, Venue,
};

use super::{
    AccountLister, CurrencyLister, InstrumentList, NOT_ANSWERED, SymbolLister,
    SymbolPropertiesCache, SymbolPropertiesCacheAccount, SymbolPropertiesCacheAccountListed,
    WireAnswer, worded,
};

fn perp(
    venue: &str,
    raw: &str,
    margining: Margining,
    settle: &str,
    value_ccy: Option<&str>,
    p: SymbolProperties,
) -> Instrument {
    Instrument::new(
        venue_of(venue),
        raw,
        "ETH",
        "USDT",
        Contract::Perp(ContractPerp {
            margining,
            settle: asset(settle),
            value_currency: value_ccy.map(asset),
            funding_interval_ms: None,
            settling_ms: None,
        }),
    )
    .with_properties(p)
}

fn future(
    venue: &str,
    raw: &str,
    margining: Margining,
    settle: &str,
    value_ccy: Option<&str>,
    expiry_ms: i64,
    p: SymbolProperties,
) -> Instrument {
    Instrument::new(
        venue_of(venue),
        raw,
        "ETH",
        "USDT",
        Contract::Future(ContractFuture {
            margining,
            settle: asset(settle),
            value_currency: value_ccy.map(asset),
            expiry_ms,
            tenor: None,
            delivery: ContractFutureDelivery::Unknown,
            family: ContractFutureFamily::Crypto,
        }),
    )
    .with_properties(p)
}

fn option(venue: &str, raw: &str, margining: Margining, settle: &str) -> Instrument {
    Instrument::new(
        venue_of(venue),
        raw,
        "BTC",
        "USD",
        Contract::Option(vike_model::ContractOption {
            right: vike_marketdata::OptionKind::Call,
            strike: 100_000.0,
            expiry_ms: 1_800_000_000_000,
            style: vike_model::ContractOptionExerciseStyle::European,
            margining,
            settle: asset(settle),
            value_currency: None,
            underlying: Some("BTC".into()),
        }),
    )
    .with_properties(grid(0.0001, 1.0))
}

fn spot(venue: &str, raw: &str, quote: &str, p: SymbolProperties) -> Instrument {
    Instrument::new(venue_of(venue), raw, "BTC", quote, Contract::CryptoSpot).with_properties(p)
}

fn equity(venue: &str, raw: &str, p: SymbolProperties) -> Instrument {
    Instrument::new(
        venue_of(venue),
        raw,
        raw,
        "USD",
        Contract::Equity(vike_model::ContractEquity {
            exchange: Some("NASDAQ".into()),
            currency: Some(Asset::USD),
        }),
    )
    .with_properties(p)
}

fn venue_of(word: &str) -> Venue {
    Venue::from_word(word).expect("a venue word")
}

fn asset(code: &str) -> Asset {
    Asset::from_word(code).expect("an asset code")
}

/// A row that answers nothing asked here, so a whole list is never empty.
fn filler() -> Instrument {
    spot("sim", "FILLER", "USDT", grid(0.1, 1.0))
}

/// Who was asked for what: `list:<key>` for a whole-list read, `one:<key>:<wanted>` for a one-symbol read.
type Calls = Arc<Mutex<Vec<String>>>;

/// Facts over `rows`: every whole-list key and every one-symbol read is served all of them, and each read is logged.
fn facts(rows: Vec<Instrument>) -> (SymbolPropertiesCache, Calls) {
    let calls: Calls = Arc::default();
    let (list_rows, list_log) = (rows.clone(), Arc::clone(&calls));
    let list: InstrumentList = Arc::new(move |key| {
        list_log.lock().unwrap().push(format!("list:{key}"));
        Ok(list_rows.clone())
    });
    let one_log = Arc::clone(&calls);
    let one: SymbolLister = Arc::new(move |key, wanted| {
        one_log.lock().unwrap().push(format!("one:{key}:{wanted}"));
        Ok(rows.clone())
    });
    (SymbolPropertiesCache::new(list).with_symbol_lister(one), calls)
}

/// The same with no one-symbol lister: every venue reads its whole list.
fn listed_only(rows: Vec<Instrument>) -> SymbolPropertiesCache {
    let list: InstrumentList = Arc::new(move |_| Ok(rows.clone()));
    SymbolPropertiesCache::new(list)
}

fn taken(calls: &Calls) -> Vec<String> {
    std::mem::take(&mut *calls.lock().unwrap())
}

fn plain(properties: SymbolProperties) -> Result<SymbolPropertiesWire, SymbolPropertiesRefusal> {
    Ok(SymbolPropertiesWire { properties, ..SymbolPropertiesWire::default() })
}

fn cash(properties: SymbolProperties) -> Result<SymbolPropertiesWire, SymbolPropertiesRefusal> {
    Ok(SymbolPropertiesWire {
        properties,
        margin_mode: Some(MarginMode::Cash),
        margin_rate: Some(1.0),
        ..SymbolPropertiesWire::default()
    })
}

/// A verdict on the symbol, in exactly these words.
fn refused(why: &str) -> Result<SymbolPropertiesWire, SymbolPropertiesRefusal> {
    Err(super::verdict(why))
}

/// The venue lists no such instrument, in exactly these words.
fn gone(why: &str) -> Result<SymbolPropertiesWire, SymbolPropertiesRefusal> {
    Err(super::coded(SymbolPropertiesRefusalCode::NoInstrument, why))
}

/// A bridge's verdict on the symbol, in exactly these words, under its refusal id (the wire's `refusal_id`).
fn refused_by(id: &str, why: &str) -> Result<SymbolPropertiesWire, SymbolPropertiesRefusal> {
    Err(super::verdict(carried(id, why)))
}

/// The bridge's "no such instrument", in exactly these words, under its refusal id.
fn gone_by(id: &str, why: &str) -> Result<SymbolPropertiesWire, SymbolPropertiesRefusal> {
    Err(super::coded(SymbolPropertiesRefusalCode::NoInstrument, carried(id, why)))
}

/// The bridge's "delivered", in exactly these words, under its refusal id.
fn delivered_by(id: &str, why: &str) -> Result<SymbolPropertiesWire, SymbolPropertiesRefusal> {
    Err(super::coded(SymbolPropertiesRefusalCode::Expired, carried(id, why)))
}

fn carried(id: &str, why: &str) -> vike_utility::errors::CarriedRefusal {
    vike_utility::errors::CarriedRefusal::new(Some(id.to_owned()), why.to_owned())
}

// ---- the venues no arm answers ----------------------------------------------------------------------------------

#[test]
fn a_venue_with_no_arm_and_an_account_listed_venue_asked_plainly_are_not_answered() {
    assert_eq!(NOT_ANSWERED, "this venue's adapter does not answer symbol facts");
    let (f, calls) = facts(vec![filler()]);
    #[rustfmt::skip]
    let not_answered = [
        "ig", "ibkr", "dukascopy", "fxcm", "nope", "ctrader", "oanda",
        // vike:new-venue:row "{venue}", // TODO(new-venue: {venue}): when its bridge's spec joins `symbol_facts_specs.rs`'s SPECS, pin its answers instead
    ];
    for venue in not_answered {
        assert_eq!(f.facts(venue, "EURUSD"), refused(NOT_ANSWERED), "{venue}");
    }
    assert!(taken(&calls).is_empty(), "nothing is read for a venue with no arm");
}

// ---- the not-found sentences: each list's own words ----------------------------------------------------------------

#[test]
fn every_lists_not_found_sentence() {
    crate::testkit::fixtures::hold_hyperliquid_kept_rows();
    let (f, _) = facts(vec![filler()]);
    let lists = listed_only(vec![filler()]);
    let cases: [(&str, Result<SymbolPropertiesWire, SymbolPropertiesRefusal>, &str); 13] = [
        (
            "binance mainnet",
            f.facts_on("binance", "mainnet", "nope.p"),
            "binance: no instrument NOPE.P in the venue's instrument list (spot, USDS-M perpetuals (TradFi included) \
             and dated USDS-M futures that are TRADING; a contract that is pending, settling or being delivered is \
             not in the list)",
        ),
        (
            "binance demo",
            f.facts_on("binance", "testnet", "NOPE.P"),
            "binance: no instrument NOPE.P in the venue's instrument list (spot, and the USDS-M perpetuals (TradFi \
             included) and dated futures of the DEMO futures host, the network this account trades on; that list is \
             shorter than mainnet's)",
        ),
        (
            "binance spot, one at a time",
            f.facts("binance", "nope"),
            "binance: no instrument NOPE in the venue's instrument list (spot, USDS-M perpetuals (TradFi included) \
             and dated USDS-M futures that are TRADING; a contract that is pending, settling or being delivered is \
             not in the list)",
        ),
        (
            "aster",
            f.facts("aster", "NOPE.P"),
            "aster: no instrument NOPE.P in the venue's instrument list (spot and USDS-M perpetuals)",
        ),
        (
            "bybit",
            f.facts("bybit", "nope"),
            "bybit: no instrument NOPE in the venue's instrument list (linear perpetuals and dated linear futures)",
        ),
        (
            "okx mainnet",
            f.facts_on("okx", "mainnet", "nope-usdt-swap"),
            "okx: no instrument NOPE-USDT-SWAP in the venue's instrument list (USDT-quoted spot pairs, linear \
             USDT-settled SWAP perpetuals and dated futures)",
        ),
        (
            "okx demo",
            f.facts_on("okx", "testnet", "NOPE-USDT-SWAP"),
            "okx: no instrument NOPE-USDT-SWAP in the venue's instrument list (USDT-quoted spot pairs, linear \
             USDT-settled SWAP perpetuals and dated futures of OKX's simulated-trading network, the network this \
             account trades on; that list is not mainnet's)",
        ),
        (
            "hyperliquid mainnet, a user name with a kept row, upper-cased",
            f.facts_on("hyperliquid", "mainnet", "nopeusdc.p"),
            "hyperliquid: no instrument NOPEUSDC.P in the venue's instrument list (perpetuals, builder-dex coins and \
             USDC spot pairs)",
        ),
        (
            "hyperliquid testnet",
            f.facts_on("hyperliquid", "testnet", "NOPEUSDC.P"),
            "hyperliquid: no instrument NOPEUSDC.P in the venue's instrument list (perpetuals, builder-dex coins and \
             USDC spot pairs of Hyperliquid's testnet, the network this account trades on; the testnet list is not \
             mainnet's)",
        ),
        (
            "deribit future, upper-cased",
            f.facts("deribit", "nope-perpetual"),
            "deribit: no instrument NOPE-PERPETUAL in the venue's instrument list (perpetuals, dated futures and USDC \
             options of the testnet book)",
        ),
        (
            "deribit option, case kept",
            f.facts("deribit", "BTC-1JAN27-100d5-C"),
            "deribit: no instrument BTC-1JAN27-100d5-C in the venue's instrument list (perpetuals, dated futures and \
             USDC options of the testnet book)",
        ),
        (
            "alpaca from a whole list",
            lists.facts("alpaca", "nope"),
            "alpaca: no instrument NOPE in the venue's instrument list (US equities and crypto pairs)",
        ),
        (
            "polymarket",
            f.facts("polymarket", "999"),
            "polymarket: no instrument 999 in the venue's instrument list (the outcome tokens of the open markets \
             Gamma lists)",
        ),
    ];
    for (what, got, want) in cases {
        assert_eq!(got, gone(want), "{what}");
    }
    // alpaca's one-asset read says it in its own words, a verdict.
    assert_eq!(
        SymbolPropertiesCacheAccount::new().facts("A/demo", "alpaca", "nope", {
            let lister: AccountLister = Arc::new(|_| Ok(vec![filler()]));
            lister
        }),
        refused_by(
            "alpaca.properties.unknown_asset",
            "alpaca: unknown asset NOPE: the venue has no tradable US equity or crypto pair of that name"
        ),
        "alpaca, one asset"
    );
}

fn currency_lister(rows: Vec<Instrument>) -> CurrencyLister {
    Arc::new(move || Ok(("USD".to_string(), rows.clone())))
}

#[test]
fn the_account_listed_venues_not_found_sentences() {
    let ctrader = SymbolPropertiesCacheAccountListed::<
        vike_ctrader::symbol_properties::SymbolPropertiesAccountSpecCtrader,
    >::default();
    // A USER name is upper case (decision 0290); no kept row answers it, so it is looked up as asked and not found.
    assert_eq!(
        ctrader.facts("nOPE", currency_lister(vec![filler()])),
        gone(
            "ctrader: no instrument NOPE in the venue's instrument list (the account's own symbol list)"
        )
    );
    // oanda asks a USER name its kept row names (decision 0290): `eurusd` is kept, and this listing lacks it.
    vike_oanda::test_support::kept_list_for_tests();
    let oanda =
        SymbolPropertiesCacheAccountListed::<vike_oanda::SymbolPropertiesAccountSpecOanda>::default(
        );
    assert_eq!(
        oanda.facts("eurusd", currency_lister(vec![filler()])),
        gone(
            "oanda: no instrument EURUSD in the venue's instrument list (the instruments this account's own OANDA \
             list carries; a CFD, metal or index is listed only if OANDA offers it to the account)"
        )
    );
}

// ---- which key each list and lister is asked under -----------------------------------------------------------------

#[test]
fn each_ask_reads_the_list_or_the_lister_under_its_own_key() {
    crate::testkit::fixtures::hold_hyperliquid_kept_rows();
    let rows = vec![
        spot("binance", "SOLUSDT", "USDT", grid(0.01, 0.001)),
        perp("binance", "SOLUSDT.P", Margining::Linear, "USDT", None, grid(0.1, 1.0)),
        perp(
            "binance",
            "BTCUSD_PERP.P",
            Margining::Inverse,
            "BTC",
            None,
            SymbolProperties { contract_size: 100.0, ..grid(0.1, 1.0) },
        ),
        perp("bybit", "SOLUSDT.P", Margining::Linear, "USDT", None, grid(0.1, 1.0)),
        spot("bybit", "SOLUSDT", "USDT", grid(0.01, 0.001)),
        spot("okx", "BTC-USDT", "USDT", grid(0.1, 0.0001)),
        perp(
            "okx",
            "ETH-USDT-SWAP",
            Margining::Linear,
            "USDT",
            Some("ETH"),
            SymbolProperties { contract_size: 0.1, ..grid(0.01, 0.01) },
        ),
        perp("hyperliquid", "test:ABC", Margining::Linear, "USDC", None, grid(0.01, 0.01)),
        perp("hyperliquid", "BTC", Margining::Linear, "USDC", None, grid(0.1, 0.001)),
        option("deribit", "BTC-1JAN37-100000-C", Margining::Linear, "USDC"),
        perp("deribit", "BTC-PERPETUAL", Margining::Inverse, "BTC", None, grid(0.5, 10.0)),
    ];
    let (f, calls) = facts(rows);
    let asks: [(&str, &str, &str, &[&str]); 13] = [
        ("binance", "testnet", "SOLUSDT", &["one:binance:SOLUSDT"]),
        ("binance", "testnet", "SOLUSDT.P", &["list:binance@demo"]),
        ("binance", "mainnet", "SOLUSDT.P", &["list:binance"]),
        ("binance", "testnet", "BTCUSD_PERP.P", &["list:binance@demo-coin-m"]),
        ("binance", "mainnet", "BTCUSD_PERP.P", &["list:binance@coin-m"]),
        // bybit's lister is asked the USER name (decision 0290), which it reads off the kept row itself.
        ("bybit", "mainnet", "solusdt.p", &["one:bybit:SOLUSDT.P"]),
        ("bybit", "mainnet", "SOLUSDT", &["one:bybit:SOLUSDT"]),
        ("okx", "testnet", "BTC-USDT", &["one:okx@demo:BTC-USDT"]),
        ("okx", "testnet", "ETH-USDT-SWAP", &["list:okx@demo"]),
        // hyperliquid's lister and list are asked the kept row's listing name of the USER name (decision 0290).
        ("hyperliquid", "testnet", "TEST:ABCUSDC.P", &["one:hyperliquid@testnet:test:ABC"]),
        ("hyperliquid", "testnet", "btcusdc.p", &["list:hyperliquid@testnet"]),
        ("deribit", "mainnet", "BTC-1JAN37-100000-C", &["one:deribit:BTC-1JAN37-100000-C"]),
        ("deribit", "mainnet", "btc-perpetual", &["list:deribit"]),
    ];
    for (venue, network, symbol, want) in asks {
        let got = f.facts_on(venue, network, symbol);
        assert!(got.is_ok(), "{venue} {network} {symbol}: {got:?}");
        assert_eq!(taken(&calls), want, "{venue} {network} {symbol}");
    }
    // aster and polymarket on a network other than mainnet are answered as `facts` answers them
    let (f, calls) =
        facts(vec![perp("aster", "SOLUSDT.P", Margining::Linear, "USDT", None, grid(0.1, 1.0))]);
    assert!(f.facts_on("aster", "testnet", "SOLUSDT.P").is_ok());
    assert_eq!(taken(&calls), ["list:aster"]);
}

// ---- the shared checks --------------------------------------------------------------------------------------------

#[test]
fn the_linear_lane_and_the_grid_checks_word_the_venue_and_the_symbol() {
    crate::testkit::fixtures::hold_hyperliquid_kept_rows();
    let (f, _) = facts(vec![
        perp("binance", "INVUSDT.P", Margining::Inverse, "BTC", None, grid(0.1, 1.0))
            .with_venue_word("PERPETUAL"),
        perp("aster", "ASTINVUSDT.P", Margining::Inverse, "BTC", None, grid(0.1, 1.0)),
        perp("binance", "NOTICKUSDT.P", Margining::Linear, "USDT", None, grid(0.0, 1.0)),
        perp("binance", "NOSTEPUSDT.P", Margining::Linear, "USDT", None, grid(0.1, f64::NAN)),
        perp("bybit", "NOTICK.P", Margining::Linear, "USDT", None, grid(0.0, 1.0)),
        spot("bybit", "NOSTEP", "USDT", grid(0.1, 0.0)),
        perp("hyperliquid", "NOTICK", Margining::Linear, "USDC", None, grid(-1.0, 1.0)),
    ]);
    assert_eq!(
        f.facts("binance", "INVUSDT.P"),
        refused(
            "binance: INVUSDT.P is PERPETUAL, not a linear perpetual; the gatewayhub trades linear perpetuals only"
        )
    );
    assert_eq!(
        f.facts("aster", "ASTINVUSDT.P"),
        refused(
            "aster: ASTINVUSDT.P is a non-linear contract, not a linear perpetual; the gatewayhub trades linear \
             perpetuals only"
        )
    );
    assert_eq!(
        f.facts("binance", "NOTICKUSDT.P"),
        refused(
            "binance: instrument NOTICKUSDT.P: the venue's instrument list carries no tick size (missing or zero)"
        )
    );
    assert_eq!(
        f.facts("binance", "NOSTEPUSDT.P"),
        refused(
            "binance: instrument NOSTEPUSDT.P: the venue's instrument list carries no step size (missing or zero)"
        )
    );
    assert_eq!(
        f.facts("bybit", "NOTICK.P"),
        refused(
            "bybit: instrument NOTICK.P: the venue's instrument list carries no tick size (missing or zero)"
        )
    );
    assert_eq!(
        f.facts("bybit", "NOSTEP"),
        refused(
            "bybit: instrument NOSTEP: the venue's instrument list carries no step size (missing or zero)"
        )
    );
    assert_eq!(
        f.facts("hyperliquid", "NOTICKUSDC.P"),
        refused(
            "hyperliquid: instrument NOTICKUSDC.P: the venue's instrument list carries no tick size (missing or \
             zero)"
        )
    );
}

#[cfg(test)]
#[path = "symbol_facts_pin_tests/binance_bybit_okx.rs"]
mod binance_bybit_okx;
#[cfg(test)]
#[path = "symbol_facts_pin_tests/other_venues.rs"]
mod other_venues;
