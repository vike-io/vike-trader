//! hyperliquid: a USER name keys its kept row exactly as the venue lists it, on the asking account's network.

use super::*;

// ---------------------------------------------------------------------------------------------
// hyperliquid: a USER name keys its kept row's listing name, exactly as the venue lists it (decision 0290)
// ---------------------------------------------------------------------------------------------

/// A core perp row as the hyperliquid catalog builds it: the bare coin, linear, USDC-settled.
fn hl_perp(coin: &str, p: SymbolProperties) -> Instrument {
    Instrument::new(
        Venue::Hyperliquid,
        coin,
        coin,
        "USDC",
        Contract::Perp(ContractPerp {
            margining: Margining::Linear,
            settle: Asset::USDC,
            value_currency: None,
            funding_interval_ms: Some(3_600_000),
            settling_ms: None,
        }),
    )
    .with_properties(p)
}

fn hl_rows() -> Vec<Instrument> {
    vec![
        hl_perp("BTC", grid(0.1, 0.00001)),
        hl_perp("kPEPE", grid(0.000001, 1.0)),
        hl_perp("RLB", grid(0.0001, 1.0)).with_venue_word("onlyIsolated"),
        hl_perp("OLD", grid(0.01, 0.1)).with_venue_word("isDelisted"),
        hl_perp("NOTICK", grid(0.0, 1.0)),
        hl_perp("test:ABC", grid(0.01, 0.01)).with_wire(vike_model::InstrumentVenueIds {
            asset_id: Some(110_000),
            coin: Some("test:ABC".into()),
            group: Some("test".into()),
        }),
        hl_spot("HYPE/USDC", "USDC", grid(0.001, 0.01)),
        hl_spot("ABC/USDH", "USDH", grid(0.01, 1.0)),
    ]
}

/// A spot pair row as the hyperliquid catalog builds it: `BASE/QUOTE`, crypto spot.
fn hl_spot(symbol: &str, quote: &str, p: SymbolProperties) -> Instrument {
    let base = symbol.split('/').next().unwrap_or(symbol);
    Instrument::new(Venue::Hyperliquid, symbol, base, quote, Contract::CryptoSpot)
        .with_properties(p)
}

#[test]
fn hyperliquid_answers_a_core_perp_by_its_user_name() {
    crate::testkit::fixtures::hold_hyperliquid_kept_rows();
    let (list, _) = counting(hl_rows());
    let facts = SymbolPropertiesCache::new(list);
    let btc = facts.facts("hyperliquid", "BTCUSDC.P").expect("BTCUSDC.P");
    assert_eq!((btc.properties.tick_size, btc.properties.step_size), (0.1, 0.00001));
    assert_eq!(btc.contract_value, None, "a linear perpetual sized in the coin: Linear, 1.0");
    // A user name is read in any case; the key is its kept row's `raw_symbol`, case kept (`kPEPE`).
    let pepe = facts.facts("hyperliquid", "kpepeusdc.p").expect("KPEPEUSDC.P");
    assert_eq!((pepe.properties.tick_size, pepe.properties.step_size), (0.000001, 1.0));
    // The coin names themselves are old spellings (decision 0290): no kept row answers them.
    for old in ["kPEPE", "KPEPE", "BTC", "btc"] {
        let err = facts.facts("hyperliquid", old).expect_err(old).reason;
        assert!(err.starts_with(NOT_ANSWERED) && err.contains("carries no row"), "{old}: {err}");
    }
}

#[test]
fn the_other_venues_still_upper_case_and_hyperliquid_does_not_leak_into_them() {
    let (list, _) = counting(binance_rows());
    let facts = SymbolPropertiesCache::new(list);
    assert!(facts.facts("binance", "solusdt").is_ok(), "binance keeps upper-casing");
    assert!(facts.facts("binance", "solusdt.p").is_ok());
    let (list, _) = counting(vec![hl_perp("kPEPE", grid(0.1, 1.0))]);
    let err = SymbolPropertiesCache::new(list)
        .facts("bybit", "kPEPE")
        .expect_err("bybit looks up KPEPE, a name its list does not key");
    assert!(err.reason.starts_with("bybit: no instrument KPEPE in the venue's"), "{err}");
}

/// **A USDC spot pair is answered `Cash` at a margin rate of 1** (decision 0218): fully funded, never liquidated,
/// sized on the pair's own grid; a pair quoted in another token is refused by name, and the venue's wire name `@N`
/// is refused before any listing is read, naming the spelling to use.
#[test]
fn hyperliquid_answers_a_usdc_spot_pair_cash_and_refuses_the_other_quotes() {
    use vike_model::MarginMode;
    crate::testkit::fixtures::hold_hyperliquid_kept_rows();
    let (list, calls) = counting(hl_rows());
    let facts = SymbolPropertiesCache::new(list);
    let hype = facts.facts("hyperliquid", "HYPEUSDC").expect("HYPEUSDC");
    assert_eq!(hype.margin_mode, Some(MarginMode::Cash));
    assert_eq!(hype.margin_rate, Some(1.0), "a spot position margins at its whole notional");
    assert_eq!((hype.properties.tick_size, hype.properties.step_size), (0.001, 0.01));
    assert_eq!(hype.contract_value, None, "a spot size is the base token: Linear, 1.0");
    let usdh = facts.facts("hyperliquid", "ABCUSDH").expect_err("quoted in USDH").reason;
    assert!(usdh.contains("USDH") && usdh.contains("USDC") && usdh.contains("ABCUSDH"), "{usdh}");

    let before = calls.load(Ordering::SeqCst);
    // The pair's listing name is an old spelling (decision 0290), in any case.
    for old in ["HYPE/USDC", "hype/usdc"] {
        let why = facts.facts("hyperliquid", old).expect_err(old).reason;
        assert!(why.starts_with(NOT_ANSWERED) && why.contains("carries no row"), "{old}: {why}");
    }
    let wire = facts.facts("hyperliquid", "@107").expect_err("the wire name").reason;
    assert!(wire.starts_with(NOT_ANSWERED) && wire.contains("@107"), "{wire}");
    assert!(wire.contains("HYPEUSDC"), "it names the spelling to use: {wire}");
    assert_eq!(calls.load(Ordering::SeqCst), before, "and asks the venue nothing");
}

/// **An isolated-only perpetual is answered `Isolated`** (decision 0218) where it used to be refused; a
/// delisted one is still refused, a plain one states no mode, and a missing tick is still named.
#[test]
fn hyperliquid_answers_an_isolated_only_perp_isolated_and_still_refuses_a_delisted_one() {
    use vike_model::MarginMode;
    crate::testkit::fixtures::hold_hyperliquid_kept_rows();
    let (list, _) = counting(hl_rows());
    let facts = SymbolPropertiesCache::new(list);
    let iso = facts.facts("hyperliquid", "RLBUSDC.P").expect("isolated-only is answered");
    assert_eq!(iso.margin_mode, Some(MarginMode::Isolated));
    assert_eq!(iso.margin_rate, None, "the engine's own margin rate stands");
    assert_eq!(iso.properties.tick_size, 0.0001);
    let old = facts.facts("hyperliquid", "OLDUSDC.P").expect_err("delisted");
    assert_eq!(old.code, SymbolPropertiesRefusalCode::Verdict, "{old}");
    assert!(old.reason.contains("delisted") && old.reason.contains("OLDUSDC.P"), "{old}");
    let btc = facts.facts("hyperliquid", "BTCUSDC.P").expect("a plain perp");
    assert_eq!((btc.margin_mode, btc.margin_rate), (None, None), "cross states nothing");
    let tick = facts.facts("hyperliquid", "NOTICKUSDC.P").expect_err("no tick");
    assert!(tick.reason.contains("no tick size"), "{tick}");
    // The belt: a row of a kind the catalog may one day list is not answered (its kept row is the fixture's
    // perpetual `WEIRD`, so the name reaches the listing's index row).
    let (list, _) = counting(vec![
        Instrument::new(Venue::Hyperliquid, "WEIRD", "WEIRD", "USDC", Contract::Index)
            .with_properties(grid(0.1, 1.0)),
    ]);
    let err = SymbolPropertiesCache::new(list)
        .facts("hyperliquid", "WEIRDUSDC.P")
        .expect_err("not a perp or spot");
    assert!(err.reason.starts_with(NOT_ANSWERED), "{err}");
}

/// **A builder-dex coin is answered from its listing, or ONE dex at a time** (decision 0218): a plain list that
/// carries the `dex:COIN` row (the HIP-3 flag's) answers its user name (`TEST:ABCUSDC.P`, decision 0290) with its own
/// mode; with a per-symbol source set it is read by its listing name with that dex alone, on the asking account's
/// network, and the whole list is never fetched.
#[test]
fn hyperliquid_answers_a_builder_dex_coin_alone_on_the_accounts_network() {
    use std::sync::Mutex;
    use vike_model::MarginMode;
    crate::testkit::fixtures::hold_hyperliquid_kept_rows();
    let dex_coin = |name: &str, word: Option<&str>| {
        let row = hl_perp(name, grid(0.01, 0.01)).with_wire(vike_model::InstrumentVenueIds {
            asset_id: Some(110_000),
            coin: Some(name.into()),
            group: Some("test".into()),
        });
        match word {
            Some(word) => row.with_venue_word(word),
            None => row,
        }
    };
    // From the plain listing the HIP-3 flag folds the dex into.
    let (list, _) = counting(hl_rows());
    let abc = SymbolPropertiesCache::new(list)
        .facts("hyperliquid", "TEST:ABCUSDC.P")
        .expect("TEST:ABCUSDC.P");
    assert_eq!(abc.margin_mode, None, "a cross-capable dex coin states no mode");

    // From one dex alone: the lister is told the network by the listing key.
    let (list, whole_calls) = counting(hl_rows());
    let asked = Arc::new(Mutex::new(Vec::<(String, String)>::new()));
    let seen = Arc::clone(&asked);
    let facts =
        SymbolPropertiesCache::new(list).with_symbol_lister(Arc::new(move |venue, symbol| {
            seen.lock().unwrap().push((venue.to_string(), symbol.to_string()));
            Ok(vec![dex_coin("test:ABC", None), dex_coin("test:ISO", Some("onlyIsolated"))])
        }));
    let abc = facts.facts_on("hyperliquid", "testnet", "TEST:ABCUSDC.P").expect("TEST:ABCUSDC.P");
    assert_eq!(abc.margin_mode, None);
    let iso = facts.facts_on("hyperliquid", "mainnet", "test:isousdc.p").expect("TEST:ISOUSDC.P");
    assert_eq!(iso.margin_mode, Some(MarginMode::Isolated));
    let gone =
        facts.facts_on("hyperliquid", "mainnet", "TEST:GONEUSDC.P").expect_err("not on the dex");
    assert_eq!(gone.code, SymbolPropertiesRefusalCode::NoInstrument, "{gone}");
    assert!(
        gone.reason.starts_with("hyperliquid: no instrument TEST:GONEUSDC.P in the venue's"),
        "{gone}"
    );
    assert_eq!(
        *asked.lock().unwrap(),
        [
            (
                vike_hyperliquid::symbol_properties::HYPERLIQUID_TESTNET_LIST.to_string(),
                "test:ABC".to_string()
            ),
            ("hyperliquid".to_string(), "test:ISO".to_string()),
            ("hyperliquid".to_string(), "test:GONE".to_string()),
        ],
        "one read per coin, on the account's own network"
    );
    assert_eq!(whole_calls.load(Ordering::SeqCst), 0, "the universe list was never fetched");
    // A core coin still comes from the list, never the per-symbol source.
    assert!(facts.facts("hyperliquid", "BTCUSDC.P").is_ok());
    assert_eq!(whole_calls.load(Ordering::SeqCst), 1);
    assert_eq!(asked.lock().unwrap().len(), 3);
}

/// **A hyperliquid account is answered from ITS OWN network's universe** (the `demo` tier trades the testnet,
/// whose coin list, grids and asset indices are not mainnet's): a coin only mainnet lists is refused at the
/// door for a testnet account instead of spending an extra-symbol slot and dying at the adapter, a coin both
/// list is sized on the TESTNET's grid, the two listings are kept and fetched apart, and every other venue (and
/// the mainnet account) is answered exactly as `facts` answers.
#[test]
fn a_hyperliquid_testnet_account_is_answered_from_the_testnets_universe() {
    crate::testkit::fixtures::hold_hyperliquid_kept_rows();
    let key_of = |p: &str| p.to_string();
    let mainnet = vec![
        hl_perp("BTC", grid(0.1, 0.00001)),
        hl_perp("XRP", grid(0.0001, 1.0)),
        hl_perp("LINK", grid(0.001, 0.1)),
    ];
    let testnet = vec![hl_perp("BTC", grid(1.0, 0.001))];
    let asked = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let seen = Arc::clone(&asked);
    let list: InstrumentList = Arc::new(move |key| {
        seen.lock().expect("asked").push(key_of(key));
        match key {
            "hyperliquid" => Ok(mainnet.clone()),
            k if k == vike_hyperliquid::symbol_properties::HYPERLIQUID_TESTNET_LIST => {
                Ok(testnet.clone())
            }
            other => Err(format!("{other}: not scripted")),
        }
    });
    let facts = SymbolPropertiesCache::new(list);

    // A testnet account: XRP is not on its network, BTC is, on the testnet's grid.
    let why = facts
        .facts_on("hyperliquid", "testnet", "XRPUSDC.P")
        .expect_err("XRP is not on the testnet");
    assert!(
        why.reason
            .starts_with("hyperliquid: no instrument XRPUSDC.P in the venue's instrument list")
            && why.reason.contains("testnet"),
        "{why}"
    );
    let btc = facts.facts_on("hyperliquid", "testnet", "BTCUSDC.P").expect("BTC is on both");
    assert_eq!((btc.properties.tick_size, btc.properties.step_size), (1.0, 0.001));

    // A mainnet account (and the plain `facts`) keep the mainnet universe.
    for answer in [
        facts.facts_on("hyperliquid", "mainnet", "XRPUSDC.P"),
        facts.facts("hyperliquid", "XRPUSDC.P"),
        facts.facts_on("hyperliquid", "mainnet", "LINKUSDC.P"),
    ] {
        assert!(answer.is_ok(), "{answer:?}");
    }
    let btc = facts.facts_on("hyperliquid", "mainnet", "BTCUSDC.P").expect("BTC");
    assert_eq!((btc.properties.tick_size, btc.properties.step_size), (0.1, 0.00001));

    // One fetch per network, however many asks (the listings are kept apart).
    let mut keys = asked.lock().expect("asked").clone();
    keys.sort();
    assert_eq!(
        keys,
        ["hyperliquid", vike_hyperliquid::symbol_properties::HYPERLIQUID_TESTNET_LIST]
    );

    // The network word changes nothing for any other venue (binance's demo list is its own: below).
    let (list, calls) = counting(binance_rows());
    let other = SymbolPropertiesCache::new(list);
    assert!(other.facts_on("aster", "testnet", "SOLUSDT.P").is_ok());
    assert!(other.facts_on("aster", "mainnet", "SOLUSDT.P").is_ok());
    assert_eq!(calls.load(Ordering::SeqCst), 1, "one aster listing for both words");
}

/// A failed testnet read is the testnet's own failure: it is worded with the testnet key and does not poison
/// the mainnet slot.
#[test]
fn a_failed_testnet_listing_does_not_poison_the_mainnet_one() {
    crate::testkit::fixtures::hold_hyperliquid_kept_rows();
    let mainnet = vec![hl_perp("BTC", grid(0.1, 0.00001))];
    let list: InstrumentList = Arc::new(move |key| {
        if key == vike_hyperliquid::symbol_properties::HYPERLIQUID_TESTNET_LIST {
            Err("timed out".to_string())
        } else {
            Ok(mainnet.clone())
        }
    });
    let facts = SymbolPropertiesCache::new(list);
    let why =
        facts.facts_on("hyperliquid", "testnet", "BTCUSDC.P").expect_err("the testnet read failed");
    assert!(
        why.reason.starts_with(vike_hyperliquid::symbol_properties::HYPERLIQUID_TESTNET_LIST),
        "{why}"
    );
    assert_eq!(
        why.code,
        SymbolPropertiesRefusalCode::ListUnavailable,
        "a failed read is not a verdict on the coin: {why}"
    );
    assert!(facts.facts_on("hyperliquid", "mainnet", "BTCUSDC.P").is_ok());
}
