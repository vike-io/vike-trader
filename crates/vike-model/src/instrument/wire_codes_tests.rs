//! **The catalog's codes on a binary wire are for good** (`crate::binary_coded_enum!`, `crate::venues::venue_coded`):
//! every variant's place is pinned here by an exhaustive match (a variant added fails to compile until it is given
//! the next place; one inserted or moved fails the pin), a msgpack row carries numbers where JSON carries words, and a
//! msgpack row written before the codes (the name form) still reads.

use serde::Serialize;
use serde::de::DeserializeOwned;
use vike_marketdata::OptionKind;

use crate::{
    AssetClass, Contract, ContractCfd, ContractCfdExpiry, ContractCfdProduct,
    ContractCfdUnderlying, ContractCombo, ContractComboKind, ContractComboLeg, ContractEquity,
    ContractFuture, ContractFutureDelivery, ContractFutureFamily, ContractFutureTenor, ContractFx,
    ContractOption, ContractOptionExerciseStyle, ContractPerp, ContractPredictionOutcome,
    Instrument, InstrumentNaming, Margining, PolymarketTokenId, SymbolProperties, Venue,
};

/// `value`'s msgpack (named, as every hub writes it), read back as a tree.
fn binary_tree<T: Serialize>(value: &T) -> serde_json::Value {
    rmp_serde::from_slice(&rmp_serde::to_vec_named(value).expect("msgpack")).expect("a tree")
}

/// The place `value` crosses a binary wire as: a unit variant's bare number, a data variant's first element.
fn place<T: Serialize>(value: &T) -> u64 {
    match binary_tree(value) {
        serde_json::Value::Number(n) => n.as_u64().expect("a place"),
        serde_json::Value::Array(pair) => pair[0].as_u64().expect("a place"),
        other => panic!("not coded: {other}"),
    }
}

/// `value` crosses msgpack as its code and back, and an older writer's name form (its JSON tree written as msgpack)
/// reads as the same value.
fn reads_both_forms<T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug>(value: &T) {
    let coded = rmp_serde::to_vec_named(value).expect("msgpack");
    assert_eq!(&rmp_serde::from_slice::<T>(&coded).expect("the coded form reads"), value);
    let named = rmp_serde::to_vec_named(&serde_json::to_value(value).expect("json"))
        .expect("the name form");
    assert_ne!(coded, named, "{value:?}: the binary form is not the name form");
    assert_eq!(&rmp_serde::from_slice::<T>(&named).expect("the name form reads"), value);
}

fn asset(word: &str) -> crate::Asset {
    crate::Asset::from_word(word).expect("an asset code")
}

fn perp() -> ContractPerp {
    ContractPerp {
        margining: Margining::Linear,
        settle: asset("USDT"),
        value_currency: None,
        funding_interval_ms: Some(28_800_000),
        settling_ms: None,
    }
}

fn future() -> ContractFuture {
    ContractFuture {
        margining: Margining::Inverse,
        settle: asset("BTC"),
        value_currency: Some(crate::Asset::USD),
        expiry_ms: 1_793_000_000_000,
        tenor: Some(ContractFutureTenor::Quarter),
        delivery: ContractFutureDelivery::Cash,
        family: ContractFutureFamily::Crypto,
    }
}

fn option() -> ContractOption {
    ContractOption {
        right: OptionKind::Put,
        strike: 60_000.0,
        expiry_ms: 1_793_000_000_000,
        style: ContractOptionExerciseStyle::European,
        margining: Margining::Inverse,
        settle: asset("BTC"),
        value_currency: None,
        underlying: Some("BTC-30OCT26".into()),
    }
}

fn cfd() -> ContractCfd {
    ContractCfd {
        underlying_kind: ContractCfdUnderlying::Index,
        underlying: Some("US500".into()),
        product: ContractCfdProduct::SpreadBet,
        expiry: ContractCfdExpiry::Date(1_793_000_000_000),
        margin_rate: Some(0.05),
        swap_long: None,
        swap_short: None,
    }
}

/// One of every [`Contract`] variant, in declaration order.
fn every_contract() -> Vec<Contract> {
    vec![
        Contract::Equity(ContractEquity { exchange: Some("NASDAQ".into()), currency: None }),
        Contract::Etf(ContractEquity::default()),
        Contract::Index,
        Contract::Bond,
        Contract::Fund,
        Contract::Warrant,
        Contract::Commodity,
        Contract::CryptoSpot,
        Contract::Fx(ContractFx { pip_size: Some(0.0001), ..ContractFx::default() }),
        Contract::Cfd(cfd()),
        Contract::Perp(perp()),
        Contract::Future(future()),
        Contract::Option(option()),
        Contract::Combo(ContractCombo {
            kind: ContractComboKind::OptionCombo,
            legs: vec![ContractComboLeg { symbol: "BTC-30OCT26".into(), ratio: -1 }],
            expiry_ms: None,
            settle: Some(asset("BTC")),
        }),
        Contract::PredictionOutcome(ContractPredictionOutcome {
            condition_id: "0xabc".into(),
            outcome: "Yes".into(),
            token_id: PolymarketTokenId::from_word("71321045").expect("a token id"),
            resolution_ms: None,
            neg_risk: Some(false),
        }),
    ]
}

/// **Every code, pinned.** A place is the variant's index in its declaration, for good: these matches have no `_`
/// arm, so a new variant does not compile until its place is written here, and a moved one fails.
#[test]
fn every_catalog_code_is_pinned() {
    let contract = |c: &Contract| match c {
        Contract::Equity(_) => 0,
        Contract::Etf(_) => 1,
        Contract::Index => 2,
        Contract::Bond => 3,
        Contract::Fund => 4,
        Contract::Warrant => 5,
        Contract::Commodity => 6,
        Contract::CryptoSpot => 7,
        Contract::Fx(_) => 8,
        Contract::Cfd(_) => 9,
        Contract::Perp(_) => 10,
        Contract::Future(_) => 11,
        Contract::Option(_) => 12,
        Contract::Combo(_) => 13,
        Contract::PredictionOutcome(_) => 14,
    };
    let contracts = every_contract();
    assert_eq!(contracts.len(), 15, "one sample of every variant");
    for c in &contracts {
        assert_eq!(place(c), contract(c), "{c:?}");
    }
    for m in [Margining::Linear, Margining::Inverse, Margining::Quanto] {
        let pinned = match m {
            Margining::Linear => 0,
            Margining::Inverse => 1,
            Margining::Quanto => 2,
        };
        assert_eq!(place(&m), pinned, "{m:?}");
    }
    use ContractFutureTenor as T;
    for t in [T::Day, T::Week, T::Month, T::Quarter, T::Other] {
        let pinned = match t {
            T::Day => 0,
            T::Week => 1,
            T::Month => 2,
            T::Quarter => 3,
            T::Other => 4,
        };
        assert_eq!(place(&t), pinned, "{t:?}");
    }
    use ContractFutureDelivery as Dl;
    for d in [Dl::Cash, Dl::Physical, Dl::Unknown] {
        let pinned = match d {
            Dl::Cash => 0,
            Dl::Physical => 1,
            Dl::Unknown => 2,
        };
        assert_eq!(place(&d), pinned, "{d:?}");
    }
    use ContractFutureFamily as F;
    for f in [F::Crypto, F::Traditional] {
        let pinned = match f {
            F::Crypto => 0,
            F::Traditional => 1,
        };
        assert_eq!(place(&f), pinned, "{f:?}");
    }
    use ContractOptionExerciseStyle as St;
    for s in [St::European, St::American, St::Unknown] {
        let pinned = match s {
            St::European => 0,
            St::American => 1,
            St::Unknown => 2,
        };
        assert_eq!(place(&s), pinned, "{s:?}");
    }
    use ContractComboKind as K;
    for k in [K::FutureSpread, K::OptionCombo] {
        let pinned = match k {
            K::FutureSpread => 0,
            K::OptionCombo => 1,
        };
        assert_eq!(place(&k), pinned, "{k:?}");
    }
    use ContractCfdUnderlying as U;
    for u in [U::Index, U::Metal, U::Commodity, U::Share, U::Crypto, U::Bond, U::Fx, U::Other] {
        let pinned = match u {
            U::Index => 0,
            U::Metal => 1,
            U::Commodity => 2,
            U::Share => 3,
            U::Crypto => 4,
            U::Bond => 5,
            U::Fx => 6,
            U::Other => 7,
        };
        assert_eq!(place(&u), pinned, "{u:?}");
    }
    for p in [ContractCfdProduct::Cfd, ContractCfdProduct::SpreadBet] {
        let pinned = match p {
            ContractCfdProduct::Cfd => 0,
            ContractCfdProduct::SpreadBet => 1,
        };
        assert_eq!(place(&p), pinned, "{p:?}");
    }
    use ContractCfdExpiry as E;
    for e in [E::Rolling, E::Dfb, E::Date(1), E::Unknown] {
        let pinned = match e {
            E::Rolling => 0,
            E::Dfb => 1,
            E::Date(_) => 2,
            E::Unknown => 3,
        };
        assert_eq!(place(&e), pinned, "{e:?}");
    }
    for n in [InstrumentNaming::User("BTCUSDT".into()), InstrumentNaming::Unnamed("why".into())] {
        let pinned = match n {
            InstrumentNaming::User(_) => 0,
            InstrumentNaming::Unnamed(_) => 1,
        };
        assert_eq!(place(&n), pinned, "{n:?}");
    }
    // `AssetClass`'s place is its index in `ALL`, which is APPENDED to only (`asset_class.rs`).
    for (at, class) in AssetClass::ALL.iter().enumerate() {
        assert_eq!(place(class), at as u64, "{class:?}");
    }
    assert_eq!(AssetClass::ALL.len(), 16, "a new class takes the next place");
    let right = |kind: OptionKind| match kind {
        OptionKind::Call => 0,
        OptionKind::Put => 1,
    };
    for kind in [OptionKind::Call, OptionKind::Put] {
        let opt = ContractOption { right: kind, ..option() };
        assert_eq!(binary_tree(&opt)["right"].as_u64(), Some(right(kind)), "{kind:?}");
    }
}

/// An instrument row: numbers on a binary wire, every enum and the venue; words in JSON, byte for byte what they were.
#[test]
fn a_row_carries_numbers_on_a_binary_wire_and_words_in_json() {
    let row =
        Instrument::new(Venue::Okx, "BTC-USD-261225", "BTC", "USD", Contract::Future(future()))
            .with_properties(SymbolProperties {
                asset_class: Some(AssetClass::CryptoFuture),
                ..SymbolProperties::default()
            });
    let tree = binary_tree(&row);
    assert_eq!(tree["venue"].as_u64(), Some(u64::from(Venue::Okx.code())), "{tree}");
    assert_eq!(tree["contract"][0].as_u64(), Some(11), "{tree}");
    assert_eq!(tree["contract"][1]["tenor"].as_u64(), Some(3), "{tree}");
    assert_eq!(tree["properties"]["asset_class"].as_u64(), Some(4), "{tree}");
    let json = serde_json::to_value(&row).expect("json");
    assert_eq!(json["venue"], "okx");
    assert_eq!(json["contract"]["future"]["tenor"], "quarter");
    assert_eq!(json["contract"]["future"]["margining"], "inverse");
    assert_eq!(json["properties"]["asset_class"], "CryptoFuture");
}

/// **A msgpack row written before the codes still reads** (a kept list's held bytes, a reply of an older build): the
/// name form of every contract variant and every tag, and of the venue, reads as the coded form does.
#[test]
fn a_row_in_the_name_form_and_one_in_the_coded_form_read_alike() {
    for contract in every_contract() {
        let row = Instrument::new(Venue::Deribit, "X", "BTC", "USD", contract);
        reads_both_forms(&row);
    }
    let named = Instrument::new(Venue::Binance, "BTCUSDT", "BTC", "USDT", Contract::CryptoSpot);
    let named = Instrument { naming: Some(InstrumentNaming::User("BTCUSDT".into())), ..named };
    reads_both_forms(&named);
    for e in [ContractCfdExpiry::Rolling, ContractCfdExpiry::Date(7)] {
        reads_both_forms(&ContractCfd { expiry: e, ..cfd() });
    }
}
