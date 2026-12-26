use super::*;
use crate::{
    Asset, ContractFuture, ContractFutureDelivery, ContractFutureFamily, ContractOption,
    ContractOptionExerciseStyle, Margining, Venue,
};
use vike_marketdata::OptionKind;

/// A bare spot instrument: the two fields a test varies, everything else empty.
fn instrument(venue: Venue, symbol: &str) -> Instrument {
    Instrument::new(venue, symbol, "BTC", "USDT", Contract::CryptoSpot)
}

fn linear_perp(settle: &str) -> Contract {
    crate::test_support::instruments::perp(Margining::Linear, settle)
}

#[test]
fn id_is_symbol_dot_upper_venue() {
    assert_eq!(instrument(Venue::Binance, "BTCUSDT").id(), "BTCUSDT.BINANCE");
    assert_eq!(instrument(Venue::Alpaca, "AAPL").id(), "AAPL.ALPACA");
}

#[test]
fn id_disambiguates_perp_from_spot_via_distinct_raw_symbol() {
    // Distinctness lives in `raw_symbol` (the `.P` suffix set by the venue's catalog provider),
    // not a class suffix on `id()`: id() == "{raw}.{VENUE}" whatever the contract.
    let spot = instrument(Venue::Binance, "BTCUSDT");
    let perp = Instrument::new(Venue::Binance, "BTCUSDT.P", "BTC", "USDT", linear_perp("USDT"));
    assert_eq!(spot.id(), "BTCUSDT.BINANCE");
    assert_eq!(perp.id(), "BTCUSDT.P.BINANCE");
    assert_ne!(spot.id(), perp.id());

    // OKX derivatives are natively distinct (no `.P` suffix needed).
    let swap = Instrument::new(Venue::Okx, "BTC-USDT-SWAP", "BTC", "USDT", linear_perp("USDT"));
    assert_eq!(swap.id(), "BTC-USDT-SWAP.OKX");
    assert_ne!(swap.id(), instrument(Venue::Okx, "BTC-USDT").id());
}

#[test]
fn new_fills_the_defining_fields_and_defaults_the_rest() {
    let i = Instrument::new(Venue::Okx, "BTC-USDT", "BTC", "USDT", Contract::CryptoSpot);
    assert_eq!(i.venue, Venue::Okx);
    assert_eq!(i.raw_symbol, "BTC-USDT");
    assert_eq!(i.base, "BTC");
    assert_eq!(i.quote, "USDT");
    assert_eq!(i.contract, Contract::CryptoSpot);
    assert_eq!(i.description, "");
    assert_eq!(i.wire, InstrumentVenueIds::default());
    assert_eq!(i.properties, SymbolProperties::default());
    assert_eq!(i.contract_type, None);
    assert!(i.venue_figures.is_empty());
}

#[test]
fn builders_set_their_field_and_nothing_else() {
    let properties = SymbolProperties { tick_size: 0.5, ..Default::default() };
    let wire = InstrumentVenueIds { asset_id: Some(3), coin: Some("BTC".into()), group: None };
    let i = Instrument::new(Venue::Hyperliquid, "BTC", "BTC", "USDC", linear_perp("USDC"))
        .with_description("Bitcoin perp")
        .with_properties(properties)
        .with_wire(wire.clone())
        .with_venue_word("perp")
        .with_venue_figure("lotSize", 5.0);
    assert_eq!(i.description, "Bitcoin perp");
    assert_eq!(i.venue_figures.get("lotSize"), Some(&5.0));
    assert_eq!(i.properties, properties);
    assert_eq!(i.wire, wire);
    assert_eq!(i.contract_type.as_deref(), Some("perp"));
    assert_eq!(i.contract, linear_perp("USDC"));
}

#[test]
fn asset_class_and_settle_asset_read_the_contract() {
    let spot = instrument(Venue::Binance, "BTCUSDT");
    assert_eq!(spot.asset_class(), AssetClass::CryptoSpot);
    assert_eq!(spot.settle_asset(), None);

    let btc = Asset::from_word("BTC").expect("an asset code");
    let perp = Instrument::new(Venue::Bybit, "BTCUSD.P", "BTC", "USD", linear_perp("BTC"));
    assert_eq!(perp.asset_class(), AssetClass::CryptoPerp);
    assert_eq!(perp.settle_asset(), Some(btc));

    let fut = Instrument::new(
        Venue::Ibkr,
        "ESZ6",
        "ES",
        "USD",
        Contract::Future(ContractFuture {
            margining: Margining::Linear,
            settle: Asset::USD,
            value_currency: Some(Asset::USD),
            expiry_ms: 1_797_000_000_000,
            tenor: None,
            delivery: ContractFutureDelivery::Cash,
            family: ContractFutureFamily::Traditional,
        }),
    );
    assert_eq!(fut.asset_class(), AssetClass::Future);
    assert_eq!(fut.settle_asset(), Some(Asset::USD));

    let opt = Instrument::new(
        Venue::Deribit,
        "BTC-30OCT26-60000-P",
        "BTC",
        "USD",
        Contract::Option(ContractOption {
            right: OptionKind::Put,
            strike: 60_000.0,
            expiry_ms: 1_793_000_000_000,
            style: ContractOptionExerciseStyle::European,
            margining: Margining::Inverse,
            settle: btc,
            value_currency: None,
            underlying: None,
        }),
    );
    assert_eq!(opt.asset_class(), AssetClass::Option);
    assert_eq!(opt.settle_asset(), Some(btc));
}

#[test]
fn roundtrips_through_serde_json() {
    let plain = instrument(Venue::Okx, "BTC-USDT");
    let full = Instrument::new(Venue::Hyperliquid, "BTC", "BTC", "USDC", linear_perp("USDC"))
        .with_wire(InstrumentVenueIds {
            asset_id: Some(0),
            coin: Some("BTC".into()),
            group: Some("x".into()),
        })
        .with_venue_word("perp")
        .with_venue_figure("scalingFactor", 10_000.0);
    assert!(
        !serde_json::to_string(&plain).unwrap().contains("venue_figures"),
        "no figures, no key: a row of any other venue writes as it did"
    );
    for i in [plain, full] {
        let s = serde_json::to_string(&i).unwrap();
        let back: Instrument = serde_json::from_str(&s).unwrap();
        assert_eq!(i, back, "{s}");
    }
}

/// `wire` and `contract_type` are optional on the wire: a row without them reads back with none.
#[test]
fn absent_wire_and_venue_word_deserialize_as_none() {
    let json = serde_json::json!({
        "venue": "binance",
        "raw_symbol": "BTCUSDT",
        "base": "BTC",
        "quote": "USDT",
        "description": "",
        "contract": "crypto_spot",
        "properties": SymbolProperties::default(),
    });
    let i: Instrument = serde_json::from_value(json).unwrap();
    assert_eq!(i, instrument(Venue::Binance, "BTCUSDT"));
}

/// The typed venue and the contract's typed currencies write the bytes the text fields wrote: the
/// venue's word and each asset's code.
#[test]
fn a_typed_row_writes_the_words_the_text_row_did() {
    let row = Instrument::new(Venue::Bybit, "BTCUSD.P", "BTC", "USD", linear_perp("BTC"));
    let written = serde_json::to_value(&row).unwrap();
    assert_eq!(written["venue"], "bybit");
    assert_eq!(written["contract"]["perp"]["settle"], "BTC");
    assert_eq!(written["contract"]["perp"]["value_currency"], serde_json::Value::Null);
}

/// A stored row whose venue word no venue of this build holds is that row's failure alone: the
/// rows beside it read.
#[test]
fn a_row_of_an_unknown_venue_costs_that_row_alone() {
    let good = serde_json::to_value(instrument(Venue::Binance, "BTCUSDT")).unwrap();
    let mut unknown = good.clone();
    unknown["venue"] = serde_json::json!("nasdaq");
    let (read, unread) = read_instrument_rows(serde_json::json!([unknown, good]));
    assert_eq!(read, vec![instrument(Venue::Binance, "BTCUSDT")]);
    assert_eq!(
        (unread.len(), unread[0].index, unread[0].venue.as_deref()),
        (1, Some(0), Some("nasdaq"))
    );
}

/// A row that names no contract — the shape every cache written before decision 0126 has — is
/// REFUSED rather than guessed at; the catalog rebuilds it from the venue fetch.
#[test]
fn a_row_without_a_contract_is_refused() {
    let old = serde_json::json!({
        "venue": "binance",
        "raw_symbol": "BTCUSDT",
        "asset_class": "CryptoSpot",
        "base": "BTC",
        "quote": "USDT",
        "description": "",
        "properties": SymbolProperties::default(),
    });
    assert!(serde_json::from_value::<Instrument>(old).is_err());
}

/// **A store reads its rows one by one**: a row that no longer reads (here a polymarket outcome whose token id is no
/// canonical decimal word, and a row that is no object) is handed back with its index, venue and symbol, and the rows
/// beside it are kept, in order. A value that is no array is one unread entry with no index.
#[test]
fn a_store_reads_its_rows_one_by_one() {
    let good = serde_json::to_value(instrument(Venue::Binance, "BTCUSDT")).unwrap();
    let mut bad_token = serde_json::to_value(Instrument::new(
        Venue::Polymarket,
        "0123",
        "Yes",
        "USDC",
        Contract::PredictionOutcome(crate::ContractPredictionOutcome {
            condition_id: "0xc".into(),
            outcome: "Yes".into(),
            token_id: crate::PolymarketTokenId::from_word("123").unwrap(),
            resolution_ms: None,
            neg_risk: None,
        }),
    ))
    .unwrap();
    bad_token["contract"]["prediction_outcome"]["token_id"] = serde_json::json!("0123");
    let rows = serde_json::json!([good.clone(), bad_token, 7, good]);
    let (read, unread) = read_instrument_rows(rows);
    assert_eq!(
        read,
        vec![instrument(Venue::Binance, "BTCUSDT"), instrument(Venue::Binance, "BTCUSDT")]
    );
    assert_eq!(unread.len(), 2, "{unread:?}");
    assert_eq!(
        (unread[0].index, unread[0].venue.as_deref(), unread[0].raw_symbol.as_deref()),
        (Some(1), Some("polymarket"), Some("0123"))
    );
    assert!(unread[0].error.contains("leading zero"), "serde's words name why: {}", unread[0]);
    assert_eq!((unread[1].index, unread[1].venue.as_deref()), (Some(2), None));
    let said = unread[0].to_string();
    assert!(said.starts_with("row 1 (`0123`) of `polymarket` does not read: "), "{said}");

    let (read, unread) = read_instrument_rows(serde_json::json!({"not": "an array"}));
    assert!(read.is_empty());
    assert_eq!(unread[0].index, None);
    assert!(
        unread[0].to_string().contains("expected an array of instrument rows, found an object")
    );
}
