//! okx: a SWAP in BASE units, a spot pair as cash, a coin-margined contract inverse on its contracts grid, the demo list apart.

use super::*;

// ---- okx: a SWAP's facts are the grid in BASE units, the one the mounted path uses ---------------

fn okx_row(
    instrument: &str,
    inst_type: &str,
    settle: &str,
    ct: (&str, &str, &str, &str),
    grid: (&str, &str, &str, &str),
) -> serde_json::Value {
    let (ct_val, ct_mult, contract_val_currency, contract_type) = ct;
    let (tick, lot, min, max) = grid;
    let uly = instrument.split('-').take(2).collect::<Vec<_>>().join("-");
    serde_json::json!({
        "instType": inst_type, "instId": instrument, "uly": uly, "instFamily": uly,
        "baseCcy": "", "quoteCcy": "", "settleCcy": settle,
        "ctVal": ct_val, "ctMult": ct_mult, "ctValCcy": contract_val_currency, "ctType": contract_type,
        // a future's delivery, 90 days from the test's clock: far outside the admission's last-day fence
        "expTime": if inst_type == "FUTURES" { in_ms(90 * 86_400_000) } else { String::new() },
        "alias": "", "lever": "50", "tickSz": tick, "lotSz": lot, "minSz": min, "maxMktSz": max,
        "state": "live",
    })
}

/// `now + ms` as the venue spells an epoch-millisecond field: a STRING of digits.
fn in_ms(ms: i64) -> String {
    (vike_model::now_ms() + ms).to_string()
}

/// A linear USDT future delivered in three hours: inside its last day, where it is admitted close-only.
fn near_delivery_future() -> serde_json::Value {
    let mut row = okx_row(
        "ETH-USDT-261226",
        "FUTURES",
        "USDT",
        ("0.1", "1", "ETH", "linear"),
        ("0.01", "1", "1", "5000"),
    );
    row["expTime"] = serde_json::Value::String(in_ms(3 * 3_600_000));
    row
}

/// The shapes OKX lists: three linear USDT SWAPs of different contract sizes, and every row the
/// gatewayhub must refuse (inverse, USDC-settled, contract counted in the quote, spot, dated).
fn okx_payload() -> serde_json::Value {
    let swap = |instrument, ct_val, currency, grid| {
        okx_row(instrument, "SWAP", "USDT", (ct_val, "1", currency, "linear"), grid)
    };
    serde_json::json!({ "code": "0", "msg": "", "data": [
        swap("BTC-USDT-SWAP", "0.01", "BTC", ("0.1", "0.01", "0.01", "35000")),
        swap("ETH-USDT-SWAP", "0.1", "ETH", ("0.01", "0.01", "0.01", "15000")),
        swap("DOGE-USDT-SWAP", "1000", "DOGE", ("0.00001", "1", "1", "100000")),
        swap("QUOTE-USDT-SWAP", "1", "USDT", ("0.1", "1", "1", "1000")),
        swap("NOCT-USDT-SWAP", "", "NOCT", ("0.1", "1", "1", "1000")),
        okx_row("BTC-USD-SWAP", "SWAP", "BTC", ("100", "1", "USD", "inverse"), ("0.1", "0.1", "0.1", "49000")),
        okx_row("BTC-USDC-SWAP", "SWAP", "USDC", ("0.001", "1", "BTC", "linear"), ("0.1", "0.1", "0.1", "5000")),
        okx_row("BTC-USDT-261225", "FUTURES", "USDT", ("0.01", "1", "BTC", "linear"), ("0.1", "0.01", "0.01", "5000")),
        // delivered in three hours: inside its last day, admitted close-only
        near_delivery_future(),
        okx_row("BTC-USD-261225", "FUTURES", "BTC", ("100", "1", "USD", "inverse"), ("0.1", "0.1", "0.1", "5000")),
        okx_row("BTC-USDC-261225", "FUTURES", "USDC", ("0.01", "1", "BTC", "linear"), ("0.1", "0.01", "0.01", "5000")),
        serde_json::json!({
            "instType": "SPOT", "instId": "BTC-USDT", "baseCcy": "BTC", "quoteCcy": "USDT",
            "tickSz": "0.1", "lotSz": "0.00000001", "minSz": "0.00001", "maxMktSz": "1000000",
            "state": "live",
        }),
        serde_json::json!({
            "instType": "SPOT", "instId": "BTC-USDC", "baseCcy": "BTC", "quoteCcy": "USDC",
            "tickSz": "0.1", "lotSz": "0.00000001", "minSz": "0.00001", "maxMktSz": "1000000",
            "state": "live",
        }),
        // the demo's BTC-USD option row, the fields the catalog reads
        serde_json::json!({
            "instType": "OPTION", "instId": "BTC-USD-261106-76000-C", "uly": "BTC-USD",
            "instFamily": "BTC-USD", "ctVal": "1", "ctMult": "0.01", "ctValCcy": "BTC",
            "ctType": "inverse", "settleCcy": "BTC", "optType": "C", "stk": "76000",
            "expTime": in_ms(7 * 86_400_000), "tickSz": "0.0001", "lotSz": "1", "minSz": "1",
            "maxMktSz": "5000", "state": "live",
        }),
    ]})
}

fn okx_facts() -> SymbolPropertiesCache {
    let rows = vike_okx::catalog::parse_instruments(&okx_payload());
    assert_eq!(rows.len(), 14, "every fixture row parses into the catalog");
    let (list, _) = counting(rows);
    SymbolPropertiesCache::new(list)
}

/// A USDT-quoted SPOT pair is admitted as a fully funded cash position (decision 0232): its grid as the
/// venue lists it (size counts the BASE coin already, nothing is scaled), margin mode `Cash`, margin rate 1.
#[test]
fn okx_admits_a_usdt_quoted_spot_pair_as_cash() {
    let facts = okx_facts();
    let got = facts.facts("okx", "BTC-USDT").expect("a USDT-quoted spot pair is admitted");
    assert_eq!(got.margin_mode, Some(vike_model::MarginMode::Cash));
    assert_eq!(got.margin_rate, Some(1.0));
    assert_eq!(got.contract_value, None, "a spot pair is linear 1.0");
    let p = got.properties;
    assert_eq!((p.tick_size, p.step_size, p.min_qty), (0.1, 0.00000001, 0.00001));
    assert_eq!(p.max_qty, 0.0, "the venue states a spot maxMktSz in the QUOTE currency");
    assert_eq!(p.contract_size, 0.0);
    // case is folded like the others
    assert!(facts.facts("okx", "btc-usdt").is_ok());
    // a SWAP and a dated future state no mode: they open in the engine's default
    for instrument in ["BTC-USDT-SWAP", "BTC-USDT-261225"] {
        let got = facts.facts("okx", instrument).expect(instrument);
        assert_eq!((got.margin_mode, got.margin_rate), (None, None), "{instrument}");
    }
}

/// **A dated USDT-linear future inside its last day is ADMITTED on its base-unit grid** (close-only: the engine books
/// no delivery settlement, so the bridge refuses each OPENING order at send, okx's rule for every venue,
/// `crates/vike-venues/src/venue_delivery_guard.rs`'s `delivery_verdict`; a delivered one is refused by the bridge's
/// own tests). The grid equality with the mounted path is `crates/bridges/okx/src/symbol_properties_tests.rs`'s.
#[test]
fn okx_admits_a_future_inside_its_last_day() {
    let facts = okx_facts();
    let got = facts.facts("okx", "ETH-USDT-261226").expect("admitted close-only");
    assert_eq!((got.contract_value, got.margin_mode), (None, None), "a linear dated future");
}

/// **A coin-margined okx SWAP or dated future is answered `Inverse(ctVal x ctMult)` on its CONTRACTS grid**
/// (decision 0258's okx amendment): one unit of quantity is one contract of 100 USD, so the grid is the venue's
/// as listed, equal to the mounted path's (`vike_okx::execution::mount_money` passes contracts through), and no
/// second multiplier rides `contract_size`. The node then admits it only into an engine of that kind and coin.
///
/// Base: both were refused ("not a linear perpetual or future").
#[test]
fn okx_answers_a_coin_margined_contract_inverse_on_its_contracts_grid() {
    let execution_rows = vike_okx::execution::rest::parse_okx_perp_instruments(&okx_payload());
    let facts = okx_facts();
    for instrument in ["BTC-USD-SWAP", "BTC-USD-261225"] {
        let got = facts.facts("okx", instrument).unwrap_or_else(|e| panic!("{instrument}: {e}"));
        assert_eq!(
            got.contract_value,
            Some(vike_model::ContractValue::inverse(100.0)),
            "{instrument}"
        );
        assert_eq!(
            got.properties, execution_rows[instrument].properties,
            "{instrument}: contracts, unscaled"
        );
        assert_eq!(got.properties.contract_size, 0.0, "{instrument}: the unit rides the value");
        assert_eq!((got.margin_mode, got.margin_rate), (None, None), "{instrument}");
    }
}

/// Only a linear USDT-settled or coin-margined SWAP or future and a USDT-quoted spot pair are admitted, and
/// each refusal is in the venue's own word.
#[test]
fn okx_refuses_what_is_not_a_linear_usdt_contract_or_a_usdt_pair_naming_why() {
    let facts = okx_facts();
    let why = |symbol: &str| facts.facts("okx", symbol).expect_err(symbol).reason;
    let option = why("BTC-USD-261106-76000-C");
    assert!(option.contains("option") && option.contains("51198"), "{option}");
    let spot_usdc = why("BTC-USDC");
    assert!(
        spot_usdc.contains("quoted in USDC") && spot_usdc.contains("ledger is USDT"),
        "{spot_usdc}"
    );
    let usdc = why("BTC-USDC-SWAP");
    assert!(usdc.contains("USDC") && usdc.contains("USDT-settled"), "{usdc}");
    let usdc_future = why("BTC-USDC-261225");
    assert!(usdc_future.contains("settles in USDC"), "{usdc_future}");
    let quote = why("QUOTE-USDT-SWAP");
    assert!(quote.contains("USDT") && quote.contains("not in the base asset"), "{quote}");
    let no_contract = why("NOCT-USDT-SWAP");
    assert!(no_contract.contains("no contract size"), "{no_contract}");
    let unknown = why("NOPE-USDT-SWAP");
    assert_eq!(
        unknown,
        "okx: no instrument NOPE-USDT-SWAP in the venue's instrument list (USDT-quoted spot pairs, \
         linear USDT-settled SWAP perpetuals and dated futures)"
    );
}

/// A spot pair and a dated future are read ONE at a time when a lister is set; a SWAP stays in the
/// bulk list (decision 0232). The lister is asked the venue slug and the upper-cased id.
#[test]
fn okx_reads_a_spot_pair_and_a_future_one_at_a_time_and_a_swap_from_the_list() {
    let rows = vike_okx::catalog::parse_instruments(&okx_payload());
    let (list, list_calls) = counting(rows.clone());
    let asked = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let seen = Arc::clone(&asked);
    let lister: super::SymbolLister = Arc::new(move |venue, symbol| {
        seen.lock().unwrap().push(format!("{venue}/{symbol}"));
        Ok(rows.iter().filter(|r| r.raw_symbol == symbol).cloned().collect())
    });
    let facts = SymbolPropertiesCache::new(list).with_symbol_lister(lister);
    facts.facts("okx", "btc-usdt").expect("spot");
    facts.facts("okx", "BTC-USDT-261225").expect("future");
    assert_eq!(*asked.lock().unwrap(), ["okx/BTC-USDT", "okx/BTC-USDT-261225"]);
    assert_eq!(list_calls.load(Ordering::SeqCst), 0, "no bulk list for them");
    facts.facts("okx", "ETH-USDT-SWAP").expect("swap");
    assert_eq!(list_calls.load(Ordering::SeqCst), 1, "a SWAP is the bulk list's");
    assert_eq!(asked.lock().unwrap().len(), 2, "and no one-symbol read");
    // an id the venue does not list answers an empty list: the usual named refusal
    let why = facts.facts("okx", "NOPE-USDT").expect_err("unknown spot pair");
    assert_eq!(why.code, SymbolPropertiesRefusalCode::NoInstrument, "{why}");
    assert!(why.reason.contains("no instrument NOPE-USDT"), "{why}");
}

/// **The two OKX networks list different things**, and the asking account's network chooses (the proof of
/// 2026-10-31: three USDT dated futures exist on the demo alone, and the node refused them all because the facts
/// were read from mainnet). MAINNET here lists `DOGE-USDT-SWAP` and no `QTUM-USDT-261106`; the DEMO list is the
/// reverse. A `testnet` (demo) ask is answered from the demo list and a `mainnet` one, and the plain `facts`,
/// from mainnet's, exactly as before; the refusals by name are the same on both.
#[test]
fn an_okx_demo_account_is_answered_from_the_simulated_trading_list_and_a_live_one_from_mainnets() {
    let qtum = okx_row(
        "QTUM-USDT-261106",
        "FUTURES",
        "USDT",
        ("10", "1", "QTUM", "linear"),
        ("0.001", "1", "1", "1000"),
    );
    let mainnet_rows = vike_okx::catalog::parse_instruments(&okx_payload());
    let mut demo_payload = okx_payload();
    let data = demo_payload["data"].as_array_mut().expect("rows");
    data.retain(|row| row["instId"] != "DOGE-USDT-SWAP");
    data.push(qtum);
    let demo_rows = vike_okx::catalog::parse_instruments(&demo_payload);
    let rows_of = move |key: &str| match key {
        "okx" => Ok(mainnet_rows.clone()),
        k if k == vike_okx::symbol_properties::OKX_DEMO_LIST => Ok(demo_rows.clone()),
        other => Err(format!("{other}: no such okx list")),
    };
    let swaps = rows_of.clone();
    let list: InstrumentList = Arc::new(move |key| {
        swaps(key)
            .map(|rows| rows.into_iter().filter(|r| r.raw_symbol.ends_with("-SWAP")).collect())
    });
    let asked = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let seen = Arc::clone(&asked);
    let lister: super::SymbolLister = Arc::new(move |key, symbol| {
        seen.lock().expect("asked").push(format!("{key}/{symbol}"));
        rows_of(key).map(|rows| rows.into_iter().filter(|r| r.raw_symbol == symbol).collect())
    });
    let facts = SymbolPropertiesCache::new(list).with_symbol_lister(lister);

    // the demo-only dated future: admitted for the demo account, refused by name for the live one
    let future = facts.facts_on("okx", "testnet", "QTUM-USDT-261106").expect("on the demo list");
    assert_eq!(
        (future.margin_mode, future.margin_rate),
        (None, None),
        "a dated future opens as a swap"
    );
    assert_eq!(future.properties.step_size, 10.0, "1 contract of 10 QTUM, in base units");
    let live = facts
        .facts_on("okx", "mainnet", "QTUM-USDT-261106")
        .expect_err("mainnet lists none")
        .reason;
    assert!(
        live.contains("no instrument QTUM-USDT-261106") && !live.contains("simulated"),
        "{live}"
    );
    // a swap only mainnet lists: the demo account is refused, in words naming its network
    let swap = facts
        .facts_on("okx", "testnet", "DOGE-USDT-SWAP")
        .expect_err("not on the demo list")
        .reason;
    assert!(
        swap.contains("no instrument DOGE-USDT-SWAP") && swap.contains("simulated-trading"),
        "{swap}"
    );
    assert!(facts.facts_on("okx", "mainnet", "DOGE-USDT-SWAP").is_ok());
    assert!(facts.facts("okx", "DOGE-USDT-SWAP").is_ok(), "the plain ask is mainnet's, unchanged");
    // what both networks list still resolves on the demo: a swap, a dated future and a spot pair as cash
    for instrument in ["BTC-USDT-SWAP", "ETH-USDT-SWAP", "BTC-USDT-261225"] {
        facts
            .facts_on("okx", "testnet", instrument)
            .unwrap_or_else(|e| panic!("{instrument}: {e}"));
    }
    let spot = facts.facts_on("okx", "testnet", "btc-usdt").expect("spot");
    assert_eq!(spot.margin_mode, Some(vike_model::MarginMode::Cash));
    // the refusals by name do not depend on the network
    for (instrument, word) in [
        ("BTC-USDC", "quoted in USDC"),
        ("BTC-USD-261106-76000-C", "option"),
        ("BTC-USDC-SWAP", "USDT-settled"),
    ] {
        for network in ["testnet", "mainnet"] {
            let why = facts.facts_on("okx", network, instrument).expect_err(instrument);
            assert!(why.reason.contains(word), "{network} {instrument}: {why}");
        }
    }
    // each network's one-symbol reads are asked under its own key (own slots, own lookup budget)
    let asked = asked.lock().expect("asked");
    assert!(asked.iter().any(|a| a == "okx@demo/QTUM-USDT-261106"), "{asked:?}");
    assert!(asked.iter().any(|a| a == "okx/QTUM-USDT-261106"), "{asked:?}");
    assert!(
        !asked.iter().any(|a| a == "okx/BTC-USDT-261225"),
        "a demo ask never reads mainnet's rows"
    );
}
