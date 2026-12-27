//! Test support shared by this crate's unit tests (compiled under `cfg(test)` only).

use vike_marketdata::OptionKind;
use vike_model::{
    Asset, AssetClass, Contract, ContractCfd, ContractCfdExpiry, ContractCfdProduct,
    ContractCfdUnderlying, ContractCombo, ContractComboKind, ContractEquity, ContractFuture,
    ContractFutureDelivery, ContractFutureFamily, ContractFx, ContractOption,
    ContractOptionExerciseStyle, ContractPerp, ContractPredictionOutcome, Instrument, Margining,
    Venue,
};

/// A bare instrument for tests: the five fields a test varies, everything else empty. The venue is
/// its word as a kept file spells it, and the contract [`contract_for`]'s representative of `class`.
pub(crate) fn test_row(
    venue: &str,
    raw_symbol: &str,
    base: &str,
    quote: &str,
    class: AssetClass,
) -> Instrument {
    let venue = Venue::from_word(venue).expect("a venue word");
    Instrument::new(venue, raw_symbol, base, quote, contract_for(class, quote))
}

/// `word` as an asset code (test values only: a code an `Asset` holds).
pub(crate) fn asset(word: &str) -> Asset {
    Asset::from_word(word).expect("an asset code")
}

/// A representative contract projecting to `class`, its unknown fields `None` and its required
/// ones filled with plain test values (settling in `quote`). TEST-ONLY: a production parser fills a
/// contract from the venue payload and never fabricates one from a class.
pub(crate) fn contract_for(class: AssetClass, quote: &str) -> Contract {
    let contract = match class {
        AssetClass::Equity => Contract::Equity(ContractEquity::default()),
        AssetClass::Etf => Contract::Etf(ContractEquity::default()),
        AssetClass::CryptoSpot => Contract::CryptoSpot,
        AssetClass::CryptoPerp => Contract::Perp(ContractPerp {
            margining: Margining::Linear,
            settle: asset(quote),
            value_currency: None,
            funding_interval_ms: None,
            settling_ms: None,
        }),
        AssetClass::CryptoFuture | AssetClass::Future => Contract::Future(ContractFuture {
            margining: Margining::Linear,
            settle: asset(quote),
            value_currency: None,
            expiry_ms: 0,
            tenor: None,
            delivery: ContractFutureDelivery::Unknown,
            family: if class == AssetClass::CryptoFuture {
                ContractFutureFamily::Crypto
            } else {
                ContractFutureFamily::Traditional
            },
        }),
        AssetClass::Option => Contract::Option(ContractOption {
            right: OptionKind::Call,
            strike: 1.0,
            expiry_ms: 0,
            style: ContractOptionExerciseStyle::Unknown,
            margining: Margining::Linear,
            settle: asset(quote),
            value_currency: None,
            underlying: None,
        }),
        AssetClass::Fx => Contract::Fx(ContractFx::default()),
        AssetClass::Index => Contract::Index,
        AssetClass::PredictionMarket => Contract::PredictionOutcome(ContractPredictionOutcome {
            condition_id: String::new(),
            outcome: String::new(),
            // A placeholder (zero): no test of this crate reads a row's token id, only its symbol.
            token_id: vike_model::PolymarketTokenId::from_be_bytes([0; 32]),
            resolution_ms: None,
            neg_risk: None,
        }),
        AssetClass::Cfd => Contract::Cfd(ContractCfd {
            underlying_kind: ContractCfdUnderlying::Other,
            underlying: None,
            product: ContractCfdProduct::Cfd,
            expiry: ContractCfdExpiry::Unknown,
            margin_rate: None,
            swap_long: None,
            swap_short: None,
        }),
        AssetClass::Bond => Contract::Bond,
        AssetClass::Fund => Contract::Fund,
        AssetClass::Warrant => Contract::Warrant,
        AssetClass::Commodity => Contract::Commodity,
        AssetClass::Combo => Contract::Combo(ContractCombo {
            kind: ContractComboKind::OptionCombo,
            legs: Vec::new(),
            expiry_ms: None,
            settle: None,
        }),
    };
    debug_assert_eq!(contract.class(), class);
    contract
}

/// The source of `rel` (a path under this crate), read at RUNTIME rather than `include_str!`ed —
/// the idiom `crates/vike-model/src/venues/mod.rs` uses for its roster derivation — which keeps the
/// table tests that scan their table's source out of
/// `crates/vike-ops/tests/hygiene/compile_time_path_gate.rs`'s ratchet.
pub(crate) fn own_source(rel: &str) -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(rel);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

/// A table's named-arm SOURCE scan must be able to FAIL — without this it answers "named" for a
/// venue that is not there and the completeness test is green over an empty table: `src` shows the
/// real arm `"<real>" =><tail>` and no `"no-such-venue" =><tail>`.
pub(crate) fn assert_the_named_arm_scan_can_fail(src: &str, real: &str, tail: &str) {
    assert!(src.contains(&format!("\"{real}\" =>{tail}")), "the scan cannot see a real arm");
    assert!(
        !src.contains(&format!("\"no-such-venue\" =>{tail}")),
        "the scan matches a venue that has no arm"
    );
}

#[test]
fn contract_for_projects_every_class() {
    for class in AssetClass::ALL {
        assert_eq!(contract_for(*class, "USD").class(), *class);
    }
}
