//! binance and aster, bybit and okx: every answer and refusal, whole.

use super::*;

// ---- binance and aster ----------------------------------------------------------------------------------------------

#[test]
fn binance_and_aster_answer_spot_cash_and_a_perpetual_plainly() {
    let rows = vec![
        spot("binance", "SOLUSDT", "USDT", grid(0.01, 0.001)),
        perp("binance", "SOLUSDT.P", Margining::Linear, "USDT", None, grid(0.1, 1.0)),
        spot("aster", "SOLUSDT", "USDT", grid(0.01, 0.001)),
        perp("aster", "SOLUSDT.P", Margining::Linear, "USDT", None, grid(0.1, 1.0)),
    ];
    let (f, _) = facts(rows);
    for venue in ["binance", "aster"] {
        assert_eq!(f.facts(venue, "solusdt"), cash(grid(0.01, 0.001)), "{venue}");
        assert_eq!(f.facts(venue, "SOLUSDT.P"), plain(grid(0.1, 1.0)), "{venue}");
    }
}

/// A delivered dated future is refused by the day its NAME states (`crates/vike-venues/src/venue_delivery_guard.rs`'s
/// `delivery_verdict`, against the real clock); one before its delivery is answered plainly (inside its last day it is
/// close-only, which the bridge enforces at send: `symbol_facts_tests.rs` pins that admission).
#[test]
fn binance_refuses_a_delivered_dated_future_by_name() {
    let rows = vec![
        future(
            "binance",
            "BTCUSDT_250101.P",
            Margining::Linear,
            "USDT",
            None,
            1_735_718_400_000,
            grid(0.1, 0.001),
        ),
        future(
            "binance",
            "BTCUSDT_370326.P",
            Margining::Linear,
            "USDT",
            None,
            2_121_667_200_000,
            grid(0.1, 0.001),
        ),
    ];
    let (f, _) = facts(rows);
    assert_eq!(
        f.facts("binance", "BTCUSDT_250101.P"),
        delivered_by(
            "binance.properties.delivered",
            "binance: BTCUSDT_250101.P was delivered on 2025-01-01; the venue's list still shows it as TRADING, but \
             the contract has expired, so the symbol is not admitted"
        )
    );
    assert_eq!(f.facts("binance", "BTCUSDT_370326.P"), plain(grid(0.1, 0.001)));
}

#[test]
fn a_binance_coin_m_symbol_is_answered_and_refused_from_its_own_list() {
    let face = |p: SymbolProperties| SymbolProperties { contract_size: 100.0, ..p };
    let linear_shaped =
        perp("binance", "ETHUSD_PERP.P", Margining::Linear, "USDT", None, face(grid(0.1, 1.0)));
    let rows = vec![
        perp("binance", "BTCUSD_PERP.P", Margining::Inverse, "BTC", None, face(grid(0.1, 1.0))),
        perp("binance", "XRPUSD_PERP.P", Margining::Inverse, "XRP", None, grid(0.1, 1.0)),
        linear_shaped.clone(),
        perp("binance", "LTCUSD_PERP.P", Margining::Inverse, "LTC", None, face(grid(0.0, 1.0))),
        perp("binance", "DOTUSD_PERP.P", Margining::Inverse, "DOT", None, face(grid(0.1, 0.0))),
        future(
            "binance",
            "BTCUSD_250101.P",
            Margining::Inverse,
            "BTC",
            None,
            1_735_718_400_000,
            face(grid(0.1, 1.0)),
        ),
    ];
    let (f, _) = facts(rows.clone());
    assert_eq!(
        f.facts_on("binance", "mainnet", "btcusd_perp.p"),
        Ok(SymbolPropertiesWire {
            properties: grid(0.1, 1.0),
            contract_value: Some(ContractValue::inverse(100.0)),
            ..SymbolPropertiesWire::default()
        })
    );
    assert_eq!(
        f.facts_on("binance", "mainnet", "ADAUSD_PERP.P"),
        gone_by(
            "binance.properties.coin_m_not_listed",
            "binance: no instrument ADAUSD_PERP.P in the venue's instrument list (the COIN-M contracts that are \
             TRADING on mainnet's COIN-M host)"
        )
    );
    assert_eq!(
        f.facts_on("binance", "testnet", "ADAUSD_PERP.P"),
        gone_by(
            "binance.properties.coin_m_not_listed",
            "binance: no instrument ADAUSD_PERP.P in the venue's instrument list (the COIN-M contracts that are \
             TRADING on the DEMO COIN-M host, the network this account trades on)"
        )
    );
    let xrp = &rows[1];
    assert_eq!(
        f.facts("binance", "XRPUSD_PERP.P"),
        refused_by(
            "binance.properties.coin_m_value_unknown",
            &format!(
                "binance: XRPUSD_PERP.P is a COIN-M row whose value is unknown (contractSize 0, {:?}): its face is the \
             row's alone, so it is not admitted",
                xrp.contract
            )
        )
    );
    assert_eq!(
        f.facts("binance", "ETHUSD_PERP.P"),
        refused_by(
            "binance.properties.coin_m_value_unknown",
            &format!(
                "binance: ETHUSD_PERP.P is a COIN-M row whose value is unknown (contractSize 100, {:?}): its face is \
             the row's alone, so it is not admitted",
                linear_shaped.contract
            )
        )
    );
    assert_eq!(
        f.facts("binance", "LTCUSD_PERP.P"),
        refused(
            "binance: instrument LTCUSD_PERP.P: the venue's instrument list carries no tick size (missing or zero)"
        )
    );
    assert_eq!(
        f.facts("binance", "DOTUSD_PERP.P"),
        refused(
            "binance: instrument DOTUSD_PERP.P: the venue's instrument list carries no step size (missing or zero)"
        )
    );
    assert_eq!(
        f.facts("binance", "BTCUSD_250101.P"),
        delivered_by(
            "binance.properties.delivered",
            "binance: BTCUSD_250101.P was delivered on 2025-01-01; the venue's list still shows it as TRADING, but \
             the contract has expired, so the symbol is not admitted"
        )
    );
}

// ---- bybit ----------------------------------------------------------------------------------------------------------

/// Every symbol is a USER name (decision 0290), keyed by its kept row (`crate::testkit::fixtures::hold_bybit_kept_rows`:
/// `ETHUSDT_371127` is the venue's `ETHUSDT-27NOV37`) or, with none, by the name the catalog spells a perpetual or a
/// pair with; what the venue's ROW is decides the answer.
#[test]
fn bybit_answers_by_what_the_row_is_and_refuses_the_rest_by_name() {
    crate::testkit::fixtures::hold_bybit_kept_rows();
    // The rows' expiries are the kept rows' (the guard reads the day off the user name, against the real clock).
    let delivery = 1_793_520_000_000;
    let rows = vec![
        perp("bybit", "SOLUSDT.P", Margining::Linear, "USDT", None, grid(0.1, 1.0)),
        perp("bybit", "BTCUSD.P", Margining::Inverse, "BTC", None, grid(0.5, 1.0)),
        perp("bybit", "QNTUSDT.P", Margining::Quanto, "USDT", None, grid(0.5, 1.0)),
        spot("bybit", "SOLUSDT", "USDT", grid(0.01, 0.001)),
        spot("bybit", "SPOTONLY", "USDT", grid(0.01, 0.001)),
        future(
            "bybit",
            "ETHUSDT-27NOV37",
            Margining::Linear,
            "USDT",
            None,
            2_142_921_600_000,
            grid(0.1, 0.01),
        )
        .with_venue_word("LinearFutures"),
        future(
            "bybit",
            "BTCUSDZ37",
            Margining::Inverse,
            "BTC",
            None,
            2_145_340_800_000,
            grid(0.5, 1.0),
        ),
        future(
            "bybit",
            "ETHUSDT-01NOV26",
            Margining::Linear,
            "USDT",
            None,
            delivery,
            grid(0.1, 0.01),
        ),
        option("bybit", "BTC-1JAN27-100000-C", Margining::Linear, "USDC").with_venue_word("Option"),
    ];
    let (f, _) = facts(rows);
    assert_eq!(f.facts("bybit", "SOLUSDT.P"), plain(grid(0.1, 1.0)));
    assert_eq!(
        f.facts("bybit", "BTCUSD.P"),
        Ok(SymbolPropertiesWire {
            properties: grid(0.5, 1.0),
            contract_value: Some(ContractValue::inverse(1.0)),
            ..SymbolPropertiesWire::default()
        })
    );
    assert_eq!(f.facts("bybit", "SOLUSDT"), cash(grid(0.01, 0.001)), "the bare name is the pair");
    assert_eq!(f.facts("bybit", "solusdt"), cash(grid(0.01, 0.001)));
    assert_eq!(f.facts("bybit", "ETHUSDT_371127"), plain(grid(0.1, 0.01)));
    assert_eq!(
        f.facts("bybit", "BTCUSD_371225"),
        Ok(SymbolPropertiesWire {
            properties: grid(0.5, 1.0),
            contract_value: Some(ContractValue::inverse(1.0)),
            ..SymbolPropertiesWire::default()
        })
    );
    assert_eq!(
        f.facts("bybit", "ETHUSDT_261101"),
        refused_by(
            "bybit.symbol.delivered",
            &format!(
                "bybit: ETHUSDT_261101 delivers in 0 h (at {delivery} ms): the venue closes every position at delivery \
             and this adapter does not fold that settlement, so no order opens on a contract within 24 h of it; trade \
             the next one"
            )
        )
    );
    assert_eq!(
        f.facts("bybit", "QNTUSDT.P"),
        refused_by(
            "bybit.symbol.quanto",
            "bybit: QNTUSDT.P is a quanto contract, whose notional is not valued"
        )
    );
    assert_eq!(
        f.facts("bybit", "BTC-1JAN27-100000-C"),
        refused_by(
            "bybit.symbol.not_traded",
            "bybit: BTC-1JAN27-100000-C is Option, which this gatewayhub does not trade (it trades linear and \
             coin-margined perpetuals, dated futures of either, and spot pairs; an option needs a payoff and \
             short-margin model the engine does not have)"
        )
    );
    // A pair and a derivative are two rows under two keys, so the row a name keys is what it is: a pair with no
    // perpetual is answered as the pair. The old spot spelling keys no row at all (and the gatewayhub's own lister
    // refuses any name with no kept row before the venue is asked: `vike_bybit::instrument::class::venue_symbol`).
    assert_eq!(f.facts("bybit", "SPOTONLY"), cash(grid(0.01, 0.001)));
    for old in ["SOLUSDT.S", "ETHUSDT-27NOV37.S"] {
        assert!(f.facts("bybit", old).is_err(), "{old}: the old spot spelling is no instrument");
    }
}

// ---- okx --------------------------------------------------------------------------------------------------------------

#[test]
fn okx_answers_each_class_and_refuses_the_rest_by_name() {
    let now = vike_model::now_ms();
    let later = now + 90 * MS_PER_DAY;
    let base =
        |ct: f64| SymbolProperties { contract_size: ct, max_qty: 15_000.0, ..grid(0.01, 0.01) };
    let rows = vec![
        perp("okx", "ETH-USDT-SWAP", Margining::Linear, "USDT", Some("ETH"), base(0.1)),
        perp("okx", "BTC-USD-SWAP", Margining::Inverse, "BTC", Some("USD"), base(100.0)),
        perp("okx", "BTC-BTC-SWAP", Margining::Inverse, "BTC", Some("BTC"), base(100.0)),
        perp("okx", "BTC-NONE-SWAP", Margining::Inverse, "BTC", None, base(100.0)),
        perp("okx", "BTC-ZERO-SWAP", Margining::Inverse, "BTC", Some("USD"), base(0.0)),
        perp("okx", "ETH-USDC-SWAP", Margining::Linear, "USDC", Some("ETH"), base(0.1)),
        perp("okx", "ETH-QUOTE-SWAP", Margining::Linear, "USDT", Some("USDT"), base(0.1)),
        perp("okx", "ETH-NOCT-SWAP", Margining::Linear, "USDT", Some("ETH"), base(0.0)),
        perp("okx", "ETH-QNT-SWAP", Margining::Quanto, "USDT", None, base(0.1))
            .with_venue_word("quanto"),
        perp("okx", "ETH-QNT2-SWAP", Margining::Quanto, "USDT", None, base(0.1)),
        // A dated future asked by its instId: its delivery guard (the day of its USER name) is the okx bridge's own
        // tests' to pin, since no okx list is kept here to name it.
        future("okx", "ETH-USDT-270326", Margining::Linear, "USDT", Some("ETH"), later, base(0.1)),
        future("okx", "BTC-USD-270326", Margining::Inverse, "BTC", Some("USD"), later, base(100.0)),
        spot("okx", "BTC-USDT", "USDT", grid(0.1, 0.00000001)),
        spot("okx", "BTC-USDC", "USDC", grid(0.1, 0.00000001)),
        option("okx", "BTC-USD-261106-76000-C", Margining::Inverse, "BTC"),
        equity("okx", "AAPL-X", grid(0.01, 1.0)),
    ];
    let (f, _) = facts(rows.clone());
    let in_base = SymbolProperties {
        step_size: 0.01 * 0.1,
        min_qty: 0.01 * 0.1,
        max_qty: 15_000.0 * 0.1,
        contract_size: 0.0,
        ..base(0.1)
    };
    assert_eq!(f.facts("okx", "eth-usdt-swap"), plain(in_base));
    assert_eq!(f.facts("okx", "ETH-USDT-270326"), plain(in_base));
    let inverse = Ok(SymbolPropertiesWire {
        properties: SymbolProperties { contract_size: 0.0, ..base(100.0) },
        contract_value: Some(ContractValue::inverse(100.0)),
        ..SymbolPropertiesWire::default()
    });
    assert_eq!(f.facts("okx", "BTC-USD-SWAP"), inverse);
    assert_eq!(f.facts("okx", "BTC-USD-270326"), inverse);
    assert_eq!(f.facts("okx", "btc-usdt"), cash(grid(0.1, 0.00000001)));
    let pins: [(&str, &str, &str); 11] = [
        (
            "BTC-BTC-SWAP",
            "okx.properties.inverse_not_usd",
            "okx: BTC-BTC-SWAP is coin-margined and its contract is counted in BTC, not in US dollars, so its \
             notional is not valued",
        ),
        (
            "BTC-NONE-SWAP",
            "okx.properties.inverse_not_usd",
            "okx: BTC-NONE-SWAP is coin-margined and its contract is counted in no stated currency, not in US \
             dollars, so its notional is not valued",
        ),
        (
            "BTC-ZERO-SWAP",
            "okx.properties.no_contract_size",
            "okx: instrument BTC-ZERO-SWAP: the venue's instrument list carries no contract size (missing or zero)",
        ),
        (
            "ETH-USDC-SWAP",
            "okx.properties.settle_not_usdt",
            "okx: ETH-USDC-SWAP settles in USDC; the gatewayhub admits USDT-settled swaps and futures only for now",
        ),
        (
            "ETH-QUOTE-SWAP",
            "okx.properties.not_counted_in_base",
            "okx: ETH-QUOTE-SWAP: a contract is counted in USDT, not in the base asset ETH",
        ),
        (
            "ETH-NOCT-SWAP",
            "okx.properties.no_contract_size",
            "okx: instrument ETH-NOCT-SWAP: the venue's instrument list carries no contract size (missing or zero)",
        ),
        (
            "ETH-QNT-SWAP",
            "okx.properties.not_linear",
            "okx: ETH-QNT-SWAP is quanto, neither a linear nor a coin-margined perpetual or future, so its notional \
             is not valued",
        ),
        (
            "ETH-QNT2-SWAP",
            "okx.properties.not_linear",
            "okx: ETH-QNT2-SWAP is a contract of no stated kind, neither a linear nor a coin-margined perpetual or \
             future, so its notional is not valued",
        ),
        (
            "BTC-USDC",
            "okx.properties.spot_not_usdt_quoted",
            "okx: BTC-USDC is quoted in USDC, and the engine's ledger is USDT, so only a USDT-quoted pair is \
             admitted (a pair quoted in another asset would be valued at par)",
        ),
        (
            "BTC-USD-261106-76000-C",
            "okx.properties.option_not_admitted",
            "okx: BTC-USD-261106-76000-C is an option, which the gatewayhub does not admit: its premium is quoted \
             in the underlying coin (tick 0.0001 BTC on the demo's BTC-USD family) and a contract is 0.01 of it, \
             so the engine's quantity times price would value it in the wrong money, and the engine has no option \
             payoff or short-option margin model. The venue also wants options trading activated by hand on its \
             app or web before it takes an order (code 51198)",
        ),
        ("AAPL-X", "okx.properties.class_not_traded", ""),
    ];
    for (symbol, id, want) in pins {
        let want = if want.is_empty() {
            format!(
                "okx: {symbol} is a {} instrument, which the gatewayhub does not trade (spot pairs, SWAPs and \
                 dated futures only)",
                rows.last().expect("the equity row").asset_class().sql_word()
            )
        } else {
            want.to_string()
        };
        assert_eq!(f.facts("okx", symbol), refused_by(id, &want), "{symbol}");
    }
}
