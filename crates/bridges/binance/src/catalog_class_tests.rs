//! The Binance classes beyond a plain perpetual, driven over slices of the REAL demo-host lists captured on
//! 2026-10-30 (`tests/fixtures/exchange_info/fapi_demo_classes_2026-10-30.json` and
//! `dapi_demo_classes_2026-10-30.json`, rows whole): TradFi perpetuals in the picker, the dated futures in the
//! symbol-facts listing and the kept list (never the picker words), the COIN-M book typed inverse, and the
//! shared parser's behaviour for aster.
//!
//! | test | what it pins |
//! |---|---|
//! | [`a_tradfi_perpetual_is_a_picker_row_with_the_grid_the_venue_states`] | `TSLAUSDT.P`/`XAUUSDT.P` listed, their filters become the grid; pending and settling rows are not |
//! | [`the_facts_listing_adds_the_dated_futures_typed_with_their_expiry`] | quarterly and weekly rows typed `Future`, the date from `deliveryDate`; delivering/pending ones absent |
//! | [`the_picker_does_not_list_a_dated_future`] | the picker words list no dated row (the kept list has them: `catalog_tests`) |
//! | [`a_delivered_quarterlys_word_types_nothing`] | `CURRENT_QUARTER DELIVERING` is an unmeasured word, so `None` |
//! | [`the_coin_m_book_is_typed_inverse_with_its_contract_size`] | `parse_dapi`: inverse, `contractSize`, whole-contract grid |
//! | [`the_shared_picker_words_leave_an_asters_list_as_it_was`] | the aster shape (PERPETUAL + an empty word) lists the same rows |
//! | [`the_demo_list_url_is_the_demo_hosts`] | the const the facts read is the host the order path signs on |

use vike_model::{
    AssetClass, Contract, ContractFuture, ContractFutureDelivery, ContractFutureFamily,
    ContractFutureTenor, Margining, SymbolProperties,
};

use super::*;
use crate::family::catalog::fapi_contract;

fn fapi() -> Value {
    serde_json::from_str(include_str!(
        "../tests/fixtures/exchange_info/fapi_demo_classes_2026-10-30.json"
    ))
    .expect("fixture parses")
}

fn dapi() -> Value {
    serde_json::from_str(include_str!(
        "../tests/fixtures/exchange_info/dapi_demo_classes_2026-10-30.json"
    ))
    .expect("fixture parses")
}

fn symbols(rows: &[Instrument]) -> Vec<&str> {
    rows.iter().map(|i| i.raw_symbol.as_str()).collect()
}

fn find<'a>(rows: &'a [Instrument], symbol: &str) -> &'a Instrument {
    rows.iter().find(|i| i.raw_symbol == symbol).unwrap_or_else(|| panic!("{symbol} is not listed"))
}

#[test]
fn a_tradfi_perpetual_is_a_picker_row_with_the_grid_the_venue_states() {
    let rows = parse_perp(&fapi());
    // GOOGLEUSDT is PENDING_TRADING and FAKEKR000660USDT is SETTLING: not rows.
    assert_eq!(symbols(&rows), ["BTCUSDT.P", "XAUUSDT.P", "TSLAUSDT.P"]);
    let tsla = find(&rows, "TSLAUSDT.P");
    assert_eq!(
        tsla.contract_type.as_deref(),
        Some("TRADIFI_PERPETUAL"),
        "the venue's word, verbatim"
    );
    assert_eq!(tsla.asset_class(), AssetClass::CryptoPerp);
    assert_eq!(tsla.settle_asset(), Some(vike_model::Asset::USDT));
    assert!(matches!(&tsla.contract, Contract::Perp(p) if p.margining == Margining::Linear));
    assert_eq!(
        tsla.properties,
        SymbolProperties {
            tick_size: 0.01,
            step_size: 0.01,
            min_qty: 0.01,
            max_qty: 300.0,
            min_notional: 5.0,
            asset_class: Some(AssetClass::CryptoPerp),
            ..Default::default()
        }
    );
    let xau = find(&rows, "XAUUSDT.P");
    assert_eq!(
        (xau.properties.tick_size, xau.properties.step_size, xau.properties.max_qty),
        (0.01, 0.001, 60.0)
    );
}

#[test]
fn the_facts_listing_adds_the_dated_futures_typed_with_their_expiry() {
    let rows = parse_futures(&fapi());
    assert_eq!(
        symbols(&rows),
        [
            "BTCUSDT.P",
            "XAUUSDT.P",
            "TSLAUSDT.P",
            "BSBUSDT_260618.P",
            "BSBUSDT_260625.P",
            "BTCUSDT_261225.P",
            "ETHUSDT_261225.P",
        ],
        "PENDING_TRADING, SETTLING and DELIVERING rows are not listed"
    );
    let quarter = find(&rows, "BTCUSDT_261225.P");
    assert_eq!(
        quarter.contract,
        Contract::Future(ContractFuture {
            margining: Margining::Linear,
            settle: vike_model::Asset::USDT,
            value_currency: None,
            expiry_ms: 1_798_185_600_000,
            tenor: Some(ContractFutureTenor::Quarter),
            delivery: ContractFutureDelivery::Unknown,
            family: ContractFutureFamily::Crypto,
        })
    );
    assert_eq!(quarter.asset_class(), AssetClass::CryptoFuture);
    assert_eq!(quarter.contract_type.as_deref(), Some("CURRENT_QUARTER"));
    // Quantity is in BASE units, like a perpetual (MEASURED: 0.001 BTC filled at the touch).
    assert_eq!(
        (
            quarter.properties.tick_size,
            quarter.properties.step_size,
            quarter.properties.min_qty,
            quarter.properties.min_notional
        ),
        (0.1, 0.001, 0.001, 5.0)
    );
    // The weekly pair the demo lists: typed Week; its date is the (long past) deliveryDate, which the
    // gatewayhub's expiry guard refuses.
    for weekly in ["BSBUSDT_260618.P", "BSBUSDT_260625.P"] {
        assert!(
            matches!(&find(&rows, weekly).contract, Contract::Future(f) if f.tenor == Some(ContractFutureTenor::Week)),
            "{weekly}"
        );
    }
    assert!(
        matches!(&find(&rows, "BSBUSDT_260618.P").contract, Contract::Future(f) if f.expiry_ms == 1_781_778_600_000)
    );
}

#[test]
fn the_picker_does_not_list_a_dated_future() {
    let picker = parse_perp(&fapi());
    assert!(
        picker.iter().all(|i| !matches!(i.contract, Contract::Future(_))),
        "{:?}",
        symbols(&picker)
    );
}

#[test]
fn a_delivered_quarterlys_word_types_nothing() {
    let payload = fapi();
    let row = payload["symbols"]
        .as_array()
        .and_then(|rows| rows.iter().find(|r| r["symbol"] == "ETHUSDT_250627"))
        .expect("the delivered quarterly");
    assert_eq!(row["contractType"], "CURRENT_QUARTER DELIVERING");
    assert_eq!(fapi_contract(row), None, "a contract being delivered is not typed");
}

#[test]
fn the_coin_m_book_is_typed_inverse_with_its_contract_size() {
    let rows = parse_dapi(&dapi());
    // EGLDUSD_PERP and ETCUSD_210924 are PENDING_TRADING, BTCUSD_260626 is DELIVERING.
    assert_eq!(
        symbols(&rows),
        ["BTCUSD_PERP.P", "ETHUSD_PERP.P", "BTCUSD_261225.P", "BTCUSD_270326.P"]
    );
    let perp = find(&rows, "BTCUSD_PERP.P");
    assert!(
        matches!(&perp.contract, Contract::Perp(p) if p.margining == Margining::Inverse && p.settle.word() == "BTC"),
        "{:?}",
        perp.contract
    );
    assert_eq!((perp.base.as_str(), perp.quote.as_str()), ("BTC", "USD"));
    assert_eq!(perp.properties.contract_size, 100.0, "USD per contract, BTC");
    assert_eq!(find(&rows, "ETHUSD_PERP.P").properties.contract_size, 10.0);
    // Whole contracts: step 1, minimum 1; the market cap is MARKET_LOT_SIZE's; no MIN_NOTIONAL on this host.
    assert_eq!(
        (
            perp.properties.tick_size,
            perp.properties.step_size,
            perp.properties.min_qty,
            perp.properties.max_qty
        ),
        (0.1, 1.0, 1.0, 30_000.0)
    );
    assert_eq!(perp.properties.min_notional, 0.0);
    let quarter = find(&rows, "BTCUSD_261225.P");
    assert!(
        matches!(&quarter.contract, Contract::Future(f)
            if f.margining == Margining::Inverse && f.expiry_ms == 1_798_185_600_000
                && f.tenor == Some(ContractFutureTenor::Quarter)),
        "{:?}",
        quarter.contract
    );
    assert_eq!(quarter.asset_class(), AssetClass::CryptoFuture);
    assert_eq!(quarter.contract_type.as_deref(), Some("CURRENT_QUARTER"));
    // A spot-shaped or USDⓈ-M payload has no `contractStatus`, so none of its rows is a COIN-M row.
    assert!(parse_dapi(&fapi()).is_empty());
}

#[test]
fn the_shared_picker_words_leave_an_asters_list_as_it_was() {
    // MEASURED 2026-10-30 on aster's live list: 638 `PERPETUAL` rows and 6 with an EMPTY `contractType`.
    let payload = serde_json::json!({ "symbols": [
        { "symbol": "BTCUSDT", "baseAsset": "BTC", "quoteAsset": "USDT", "marginAsset": "USDT",
          "status": "TRADING", "contractType": "PERPETUAL" },
        { "symbol": "NOWORDUSDT", "baseAsset": "NO", "quoteAsset": "USDT", "marginAsset": "USDT",
          "status": "TRADING", "contractType": "" },
    ]});
    let rows = crate::family::catalog::parse_perp(&payload, "aster");
    assert_eq!(symbols(&rows), ["BTCUSDT.P"]);
    assert_eq!(rows[0].venue, vike_model::Venue::Aster);
}

/// The lists are the ones read before they were rows, byte for byte; a demo account's futures lists are the
/// demo hosts its orders are signed on (the exec plane's own lookup), and its SPOT facts read mainnet.
#[cfg(feature = "execution")]
#[test]
fn the_demo_list_url_is_the_demo_hosts() {
    let urls = vike_venues::venue_urls::VenueUrls::seed("binance");
    let c = CatalogProviderBinance::from_urls(&urls).expect("the seed holds every row");
    assert_eq!(c.spot, "https://api.binance.com/api/v3/exchangeInfo");
    assert_eq!(c.perp, "https://fapi.binance.com/fapi/v1/exchangeInfo");
    assert_eq!(c.live_perp, c.perp);
    assert_eq!(c.live_coin_m, "https://dapi.binance.com/dapi/v1/exchangeInfo");
    assert_eq!(c.demo_perp, "https://demo-fapi.binance.com/fapi/v1/exchangeInfo");
    assert_eq!(c.demo_coin_m, "https://demo-dapi.binance.com/dapi/v1/exchangeInfo");
    let demo = crate::execution::BinanceUrls::resolve(&urls, vike_model::AccountTier::Demo)
        .expect("the seed");
    assert_eq!(
        c.demo_perp,
        format!("{}{}", demo.fapi_rest, crate::execution::rest::perp::PATH_EXCHANGE_INFO)
    );
    assert_eq!(
        c.demo_coin_m,
        format!("{}{}", demo.dapi_rest, crate::execution::rest::coin_m::PATH_EXCHANGE_INFO)
    );
    assert!(
        CatalogProviderBinance::from_urls(&vike_venues::venue_urls::VenueUrls::default()).is_err()
    );
}

/// `vike_catalog::is_inverse_contract` reads the USER name (decision 0290: `BTCUSD.P` is `BTCUSD_PERP.P`), for a process
/// that holds no row, and the bridge's one COIN-M reading of the lane name (`crate::instrument::names::is_coin_m`,
/// BIN-5) reads the kept row's own; this holds both to every real row of all three books. A name that parted from its
/// row would be a backtest refused or booked wrong.
#[test]
fn the_name_rule_agrees_with_every_row() {
    // named as the datahub's write stores them, and so the recorded kept list (`vike_catalog::spelled`)
    let rows = vike_catalog::spelled(
        [parse_perp(&fapi()), parse_futures(&fapi()), parse_dapi(&dapi())].concat(),
    );
    let mut inverse = 0;
    for row in &rows {
        let user = vike_catalog::user_name_of_row(row).expect("every futures row has a user name");
        let value = vike_model::ContractValue::of(&row.contract, 1.0);
        let by_row = value.map(|v| v.kind) == Some(vike_model::NotionalKind::Inverse);
        let by_name = vike_catalog::is_inverse_contract("binance", &user);
        assert_eq!(by_name, by_row, "{user} ({})", row.raw_symbol);
        assert_eq!(
            crate::instrument::names::is_coin_m(&row.raw_symbol),
            by_row,
            "{}",
            row.raw_symbol
        );
        // The catalog's whole value of the symbol with its kept row (what a paper book and a backtest read): the
        // linear 1.0 a mount books (it states none), and for a COIN-M row the value its own row gives,
        // `contractSize` dollars a contract. Without the row a COIN-M name has no value: its face is the row's.
        let want = if by_row {
            vike_model::ContractValue::of(&row.contract, row.properties.contract_size)
        } else {
            value
        };
        assert_eq!(vike_catalog::kept_contract_value("binance", &user, Some(row)), want, "{user}");
        let no_row = if by_row { None } else { value };
        assert_eq!(vike_catalog::contract_value("binance", &user), no_row, "{user}");
        // The settle coin the door's one-coin fence and a backtest's coin ledger read off the name is the
        // row's `marginAsset`, and so is the one the bridge reads off the lane name.
        let coin_by_row =
            by_row.then(|| row.contract.settle_asset().map(|a| a.word().to_string())).flatten();
        let coin_by_name = vike_catalog::inverse_settle_coin("binance", &user);
        assert_eq!(coin_by_name, coin_by_row, "{user}");
        assert_eq!(crate::instrument::names::coin_m_settle_coin(&row.raw_symbol), coin_by_row);
        inverse += usize::from(by_row);
    }
    assert!(inverse > 0, "the dapi fixture holds an inverse row, or this proves nothing");
    // ...and the RECORDED kept list a test that holds no datahub reads a face from is exactly these COIN-M rows, row
    // for row, both ways (`vike_catalog::recorded_kept_lists`).
    let coin_m: Vec<&Instrument> =
        rows.iter().filter(|r| crate::instrument::names::is_coin_m(&r.raw_symbol)).collect();
    let recorded = vike_catalog::recorded_kept_lists();
    let recorded = recorded.iter().find(|l| l.venue == "binance").expect("a recorded binance list");
    assert_eq!(recorded.instruments.iter().collect::<Vec<_>>(), coin_m, "the recorded kept list");
}
