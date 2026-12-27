//! deribit: perpetuals, dated futures and USDC options of the TESTNET book.

use super::*;

// ---- deribit: perpetuals of the TESTNET book, inverse and linear, nothing else -----------------

fn deribit_perp(name: &str, margining: Margining, settle: &str, p: SymbolProperties) -> Instrument {
    Instrument::new(
        Venue::Deribit,
        name,
        "BTC",
        "USD",
        Contract::Perp(ContractPerp {
            margining,
            settle: Asset::from_word(settle).expect("an asset code"),
            value_currency: None,
            funding_interval_ms: None,
            settling_ms: None,
        }),
    )
    .with_properties(p)
}

fn deribit_rows() -> Vec<Instrument> {
    let future = Instrument::new(
        Venue::Deribit,
        "BTC-27MAR27",
        "BTC",
        "USD",
        Contract::Future(vike_model::ContractFuture {
            margining: Margining::Inverse,
            settle: Asset::from_word("BTC").expect("an asset code"),
            value_currency: None,
            expiry_ms: 1_800_000_000_000,
            tenor: None,
            delivery: vike_model::ContractFutureDelivery::Unknown,
            family: vike_model::ContractFutureFamily::Crypto,
        }),
    )
    .with_properties(grid(0.5, 10.0));
    vec![
        deribit_perp("BTC-PERPETUAL", Margining::Inverse, "BTC", grid(0.5, 10.0)),
        deribit_perp("ETH-PERPETUAL", Margining::Inverse, "ETH", grid(0.05, 1.0)),
        deribit_perp("BTC_USDC-PERPETUAL", Margining::Linear, "USDC", grid(0.1, 0.0001)),
        deribit_perp("QUANTO-PERPETUAL", Margining::Quanto, "BTC", grid(0.5, 1.0)),
        deribit_perp("NOTICK-PERPETUAL", Margining::Inverse, "BTC", grid(0.0, 1.0)),
        future,
        spot("deribit", "BTC_USDC", grid(0.01, 0.0001)),
    ]
}

#[test]
fn deribit_answers_an_inverse_perpetual_as_inverse_and_a_linear_one_as_the_default() {
    let (list, _) = counting(deribit_rows());
    let facts = SymbolPropertiesCache::new(list);
    let btc = facts.facts("deribit", "BTC-PERPETUAL").expect("inverse perpetual");
    assert_eq!((btc.properties.tick_size, btc.properties.step_size), (0.5, 10.0));
    assert_eq!(
        btc.contract_value,
        Some(vike_model::ContractValue::inverse(1.0)),
        "an inverse amount counts dollars: the kind travels, the lot stays a lot"
    );
    let eth = facts.facts("deribit", "eth-perpetual").expect("case-insensitive");
    assert_eq!((eth.properties.tick_size, eth.properties.step_size), (0.05, 1.0));
    assert_eq!(eth.contract_value, Some(vike_model::ContractValue::inverse(1.0)));
    let usdc = facts.facts("deribit", "BTC_USDC-PERPETUAL").expect("linear perpetual");
    assert_eq!((usdc.properties.tick_size, usdc.properties.step_size), (0.1, 0.0001));
    assert_eq!(usdc.contract_value, None, "linear is the default");
}

fn deribit_option(
    name: &str,
    margining: Margining,
    settle: &str,
    p: SymbolProperties,
) -> Instrument {
    Instrument::new(
        Venue::Deribit,
        name,
        "BTC",
        "USD",
        Contract::Option(vike_model::ContractOption {
            right: vike_marketdata::OptionKind::Call,
            strike: 77_000.0,
            expiry_ms: 1_800_000_000_000,
            style: vike_model::ContractOptionExerciseStyle::European,
            margining,
            settle: Asset::from_word(settle).expect("an asset code"),
            value_currency: None,
            underlying: Some("BTC".into()),
        }),
    )
    .with_properties(p)
}

/// **A dated future is answered like a perpetual of its margining** (decision 0233): the kind travels, the lot
/// stays a lot.
#[test]
fn deribit_answers_a_dated_future_by_its_margining() {
    let (list, _) = counting(deribit_rows());
    let facts = SymbolPropertiesCache::new(list);
    let future = facts.facts("deribit", "BTC-27MAR27").expect("dated inverse future");
    assert_eq!((future.properties.tick_size, future.properties.step_size), (0.5, 10.0));
    assert_eq!(future.contract_value, Some(vike_model::ContractValue::inverse(1.0)));
    assert_eq!(future.margin_rate, None, "a future keeps the engine's margin rate");
}

/// **A USDC option is read ONE at a time and answered at a margin rate of 1** (an added option is held long
/// only, so its margin is its premium); a coin-settled option and a spot pair are refused by name. An option
/// name keeps the venue's lower-case decimal `d`, and the whole futures list is never fetched for it. (The names deliver
/// in 2037: the delivery guard reads an option's day off its name against the real clock.)
#[test]
fn deribit_reads_a_usdc_option_alone_and_refuses_a_coin_option_and_a_spot_pair() {
    let (list, whole) = counting(deribit_rows());
    let asked = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let seen = Arc::clone(&asked);
    let facts =
        SymbolPropertiesCache::new(list).with_symbol_lister(Arc::new(move |venue, symbol| {
            seen.lock().unwrap().push(format!("{venue}/{symbol}"));
            Ok(match symbol {
                "BTC_USDC-6NOV37-77000-C" => {
                    vec![deribit_option(symbol, Margining::Linear, "USDC", grid(5.0, 0.01))]
                }
                "XRP_USDC-6NOV37-2d5-C" => {
                    vec![deribit_option(symbol, Margining::Linear, "USDC", grid(0.0005, 1000.0))]
                }
                "BTC-6NOV37-77000-C" => {
                    vec![deribit_option(symbol, Margining::Inverse, "BTC", grid(0.0001, 0.1))]
                }
                _ => Vec::new(),
            })
        }));
    let usdc = facts.facts("deribit", "BTC_USDC-6NOV37-77000-C").expect("a USDC option");
    assert_eq!((usdc.properties.tick_size, usdc.properties.step_size), (5.0, 0.01));
    assert_eq!(usdc.contract_value, None, "linear is the default");
    assert_eq!(usdc.margin_rate, Some(1.0), "a long option's margin is its premium");
    facts
        .facts("deribit", "XRP_USDC-6NOV37-2d5-C")
        .expect("a decimal strike keeps its lower-case d");
    let coin = facts.facts("deribit", "BTC-6NOV37-77000-C").expect_err("a coin-settled option");
    assert_eq!(coin.code, SymbolPropertiesRefusalCode::Verdict, "{coin}");
    assert!(coin.reason.contains("coin-settled option") && coin.reason.contains("BTC"), "{coin}");
    let gone = facts.facts("deribit", "ETH_USDC-6NOV37-1-C").expect_err("not listed");
    assert_eq!(gone.code, SymbolPropertiesRefusalCode::NoInstrument, "{gone}");
    assert!(gone.reason.contains("no instrument ETH_USDC-6NOV37-1-C"), "{gone}");
    assert_eq!(
        *asked.lock().unwrap(),
        [
            "deribit/BTC_USDC-6NOV37-77000-C",
            "deribit/XRP_USDC-6NOV37-2d5-C",
            "deribit/BTC-6NOV37-77000-C",
            "deribit/ETH_USDC-6NOV37-1-C",
        ],
        "one read per option"
    );
    assert_eq!(whole.load(Ordering::SeqCst), 0, "the futures list was never fetched");
}

#[test]
fn deribit_refuses_a_spot_pair_a_quanto_row_and_a_missing_tick_by_name() {
    let (list, _) = counting(deribit_rows());
    let facts = SymbolPropertiesCache::new(list);
    let spot = facts.facts("deribit", "BTC_USDC").expect_err("spot pair");
    assert!(spot.reason.contains("no position"), "{spot}");
    let quanto = facts.facts("deribit", "QUANTO-PERPETUAL").expect_err("quanto");
    assert!(quanto.reason.contains("quanto"), "{quanto}");
    let tick = facts.facts("deribit", "NOTICK-PERPETUAL").expect_err("no tick");
    assert!(tick.reason.contains("no tick size"), "{tick}");
    let unlisted = facts.facts("deribit", "XYZ-PERPETUAL").expect_err("unlisted");
    assert!(unlisted.reason.contains("no instrument XYZ-PERPETUAL"), "{unlisted}");
}
