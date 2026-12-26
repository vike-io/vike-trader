//! binance: TradFi perpetuals, dated USDS-M futures, COIN-M by name and the demo network's own list.

use super::*;

// ---- binance: TradFi perpetuals, dated USDS-M futures, COIN-M by name, the demo network's own list --------

/// A dated USDS-M future as the typed catalog row `BTCUSDT_261225.P` (the lane suffix is part of the key).
fn binance_dated(symbol: &str, expiry_ms: i64, p: SymbolProperties) -> Instrument {
    Instrument::new(
        Venue::Binance,
        format!("{symbol}.P"),
        "BTC",
        "USDT",
        Contract::Future(vike_model::ContractFuture {
            margining: Margining::Linear,
            settle: Asset::USDT,
            value_currency: None,
            expiry_ms,
            tenor: Some(vike_model::ContractFutureTenor::Quarter),
            delivery: vike_model::ContractFutureDelivery::Unknown,
            family: vike_model::ContractFutureFamily::Crypto,
        }),
    )
    .with_properties(p)
    .with_venue_word("CURRENT_QUARTER")
}

/// A COIN-M (inverse) row as `CatalogProviderBinance`'s dapi parse spells it: `BTCUSD_PERP.P`, 100 USD per contract.
fn coin_m(symbol: &str, word: &'static str) -> Instrument {
    Instrument::new(Venue::Binance, format!("{symbol}.P"), "BTC", "USD", perp_inverse())
        .with_venue_word(word)
        .with_properties(SymbolProperties { contract_size: 100.0, ..grid(0.1, 1.0) })
}

#[test]
fn a_tradfi_perpetual_and_a_dated_future_are_answered_with_their_own_grid() {
    let rows = vec![
        // The typed row of a TRADIFI_PERPETUAL is a plain linear perpetual (decision 0230).
        perp("binance", "TSLAUSDT", Margining::Linear, grid(0.01, 0.01))
            .with_venue_word("TRADIFI_PERPETUAL"),
        binance_dated("BTCUSDT_371225", 2_145_340_800_000, grid(0.1, 0.001)),
    ];
    let (list, _) = counting(rows);
    let facts = SymbolPropertiesCache::new(list);
    let tsla = facts.facts("binance", "TSLAUSDT.P").expect("TradFi perpetual");
    assert_eq!((tsla.properties.tick_size, tsla.properties.step_size), (0.01, 0.01));
    assert_eq!(tsla.contract_value, None, "linear, one base unit per unit of quantity");
    let q = facts.facts("binance", "BTCUSDT_371225.P").expect("dated future");
    assert_eq!((q.properties.tick_size, q.properties.step_size), (0.1, 0.001));
    assert_eq!(q.contract_value, None);
    // The lane suffix is what makes it the USDS-M lane: the bare spelling is a spot lookup of another name.
    assert!(facts.facts("binance", "BTCUSDT_371225").is_err());
}

/// **A dated future is judged by the delivery day its NAME states** (`_YYMMDD`, decision 0290, at the venue's 08:00 UTC:
/// `crates/vike-venues/src/venue_delivery_guard.rs`'s `delivery_verdict`, asked as a reduce-only order would be): one
/// already delivered is refused by name, and one inside its last day is ADMITTED close-only (the bridge refuses each
/// opening order at send, okx's rule for every venue, 2026-11-22).
#[test]
fn a_delivered_future_is_refused_by_name_and_one_inside_its_last_day_admitted() {
    let now = vike_model::now_ms();
    // The next 08:00 UTC delivery inside the coming 24 hours, as the name's `YYMMDD`.
    let delivery = (now - 8 * MS_PER_HOUR).div_euclid(MS_PER_DAY) * MS_PER_DAY + 32 * MS_PER_HOUR;
    let date = vike_model::time::epoch_ms_to_utc_date(delivery);
    let last_day = format!("ETHUSDT_{}{}{}", &date[2..4], &date[5..7], &date[8..10]);
    let rows = vec![
        // The demo list kept a TRADING weekly four and a half months after its delivery date.
        binance_dated("BSBUSDT_260618", 1_781_769_600_000, grid(0.00001, 1.0)),
        binance_dated(&last_day, delivery, grid(0.01, 0.001)),
        binance_dated("BTCUSDT_371225", 2_145_340_800_000, grid(0.1, 0.001)),
    ];
    let (list, _) = counting(rows);
    let facts = SymbolPropertiesCache::new(list);
    let past = facts.facts("binance", "BSBUSDT_260618.P").expect_err("delivered");
    assert!(
        past.reason.contains("was delivered on 2026-06-18")
            && past.reason.contains("BSBUSDT_260618.P"),
        "{past}"
    );
    assert_eq!(past.code, SymbolPropertiesRefusalCode::Expired, "gone, not a retry: {past}");
    let in_last_day = facts.facts("binance", &format!("{last_day}.P"));
    assert!(in_last_day.is_ok(), "its last day is close-only: {in_last_day:?}");
    assert!(facts.facts("binance", "BTCUSDT_371225.P").is_ok(), "far from its delivery");
}

/// **A COIN-M symbol is answered from its own book's list, at its row's face** (decision 0258's binance
/// amendment): `Inverse(contractSize)` and the whole-contract grid, from the list of the account's network; a
/// name that is not COIN-M-shaped never reads that list, and a COIN-M ask never reads the USDS-M one.
#[test]
fn a_coin_m_symbol_is_answered_at_its_rows_face_from_its_networks_list() {
    let asked = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let seen = Arc::clone(&asked);
    let list: InstrumentList = Arc::new(move |key| {
        seen.lock().expect("asked").push(key.to_string());
        if key == vike_binance::symbol_properties::BINANCE_COIN_M_LIST {
            Ok(vec![coin_m("BTCUSD_PERP", "PERPETUAL"), coin_m("BTCUSD_371225", "CURRENT_QUARTER")])
        } else if key == vike_binance::symbol_properties::BINANCE_DEMO_COIN_M_LIST {
            let mut faceless = coin_m("ETHUSD_PERP", "PERPETUAL");
            faceless.properties.contract_size = 0.0;
            Ok(vec![coin_m("BTCUSD_PERP", "PERPETUAL"), faceless])
        } else {
            Ok(binance_rows())
        }
    });
    let facts = SymbolPropertiesCache::new(list);
    let inverse = |face| Some(ContractValue { kind: NotionalKind::Inverse, per_unit: face });
    let perp = facts.facts("binance", "BTCUSD_PERP.P").expect("COIN-M perpetual");
    assert_eq!(perp.contract_value, inverse(100.0), "100 US dollars a contract");
    assert_eq!((perp.properties.tick_size, perp.properties.step_size), (0.1, 1.0));
    assert_eq!(
        perp.properties.contract_size, 0.0,
        "the face is the value's, never a grid multiplier"
    );
    let dated = facts.facts("binance", "BTCUSD_371225.P").expect("COIN-M quarterly");
    assert_eq!(dated.contract_value, inverse(100.0));
    // A demo account is answered from the DEMO COIN-M host's list, which lacks the quarterly here.
    assert!(facts.facts_on("binance", "testnet", "BTCUSD_PERP.P").is_ok());
    let demo = facts.facts_on("binance", "testnet", "BTCUSD_371225.P").expect_err("not on demo");
    assert_eq!(demo.code, SymbolPropertiesRefusalCode::NoInstrument, "{demo}");
    assert!(
        demo.reason.contains("no instrument BTCUSD_371225.P")
            && demo.reason.contains("DEMO COIN-M host"),
        "{demo}"
    );
    let faceless = facts.facts_on("binance", "testnet", "ETHUSD_PERP.P").expect_err("no face");
    assert_eq!(faceless.code, SymbolPropertiesRefusalCode::Verdict, "{faceless}");
    assert!(faceless.reason.contains("value is unknown"), "{faceless}");
    let absent = facts.facts("binance", "FOOUSD_PERP.P").expect_err("shaped but absent");
    assert!(absent.reason.contains("no instrument FOOUSD_PERP.P"), "{absent}");
    // No COIN-M ask read the USDS-M list; a USDT-shaped miss reads no COIN-M list.
    let coin_m_reads = |keys: &[String]| keys.iter().filter(|k| k.contains("coin-m")).count();
    let keys = asked.lock().expect("asked").clone();
    assert!(
        !keys
            .iter()
            .any(|k| k == "binance" || k == vike_binance::symbol_properties::BINANCE_DEMO_LIST),
        "{keys:?}"
    );
    let before = coin_m_reads(&keys);
    let typo = facts.facts("binance", "NOPEUSDT.P").expect_err("unknown");
    assert!(typo.reason.contains("no instrument NOPEUSDT.P"), "{typo}");
    assert_eq!(
        coin_m_reads(&asked.lock().expect("asked")),
        before,
        "no COIN-M read for a USDT-shaped miss"
    );
}

/// An unreadable COIN-M list is a transient failure, never a verdict and never an answer.
#[test]
fn an_unreadable_coin_m_list_is_a_transient_failure() {
    let list: InstrumentList = Arc::new(move |key| {
        if key == vike_binance::symbol_properties::BINANCE_COIN_M_LIST {
            Err("dapi down".to_string())
        } else {
            Ok(binance_rows())
        }
    });
    let err =
        SymbolPropertiesCache::new(list).facts("binance", "BTCUSD_PERP.P").expect_err("unreadable");
    assert!(err.reason.contains("dapi down"), "{err}");
    assert_eq!(
        err.code,
        SymbolPropertiesRefusalCode::ListUnavailable,
        "a retry, not a verdict: {err}"
    );
}

#[test]
fn a_demo_account_is_answered_from_the_demo_networks_list() {
    // mainnet lists a TradFi perpetual the demo host does not.
    let asked = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let seen = Arc::clone(&asked);
    let list: InstrumentList = Arc::new(move |key| {
        seen.lock().expect("asked").push(key.to_string());
        if key == vike_binance::symbol_properties::BINANCE_DEMO_LIST {
            Ok(vec![perp("binance", "XAUUSDT", Margining::Linear, grid(0.01, 0.001))])
        } else {
            Ok(vec![
                perp("binance", "XAUUSDT", Margining::Linear, grid(0.01, 0.001)),
                perp("binance", "NVDAUSDT", Margining::Linear, grid(0.01, 0.01)),
            ])
        }
    });
    let facts = SymbolPropertiesCache::new(list);
    assert!(facts.facts_on("binance", "mainnet", "NVDAUSDT.P").is_ok());
    let err = facts.facts_on("binance", "testnet", "NVDAUSDT.P").expect_err("not on the demo host");
    assert!(
        err.reason.contains("no instrument NVDAUSDT.P") && err.reason.contains("DEMO futures host"),
        "{err}"
    );
    assert!(facts.facts_on("binance", "testnet", "XAUUSDT.P").is_ok());
    let mut keys = asked.lock().expect("asked").clone();
    keys.sort();
    keys.dedup();
    assert_eq!(keys, ["binance", vike_binance::symbol_properties::BINANCE_DEMO_LIST]);
}
