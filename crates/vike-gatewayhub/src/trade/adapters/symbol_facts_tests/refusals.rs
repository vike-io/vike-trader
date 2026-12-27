//! A bridge's refusal reaches the node in its words, under its kind's code.

use super::*;

/// **A bridge's refusal reaches the node in the words it always had, under its kind's code**: a verdict passes as its
/// own sentence (the node remembers it), and the two "not now" kinds are `<venue>: <marker>: <detail>` with the wire's
/// own markers (the node asks again). The dukascopy and oanda details below are the moved lanes' own words.
#[test]
fn a_bridges_refusal_is_worded_with_the_wires_markers() {
    use super::super::worded;
    use vike_bridge_core::symbol_properties::SymbolPropertiesError;
    use vike_gatewayhub_client::proto::{PROPERTIES_LIST_UNAVAILABLE, PROPERTIES_RATE_UNAVAILABLE};
    let said = worded(
        "dukascopy",
        SymbolPropertiesError::Refused(
            "dukascopy: `GBPNOK` is not on the account's instrument list".into(),
        ),
    );
    assert_eq!(said, verdict("dukascopy: `GBPNOK` is not on the account's instrument list"));
    let terms = worded(
        "dukascopy",
        SymbolPropertiesError::ListUnavailable("the terms of `XAU/USD`: no line".into()),
    );
    assert_eq!(
        terms,
        super::coded(
            SymbolPropertiesRefusalCode::ListUnavailable,
            format!("dukascopy: {PROPERTIES_LIST_UNAVAILABLE}: the terms of `XAU/USD`: no line")
        )
    );
    let rate = worded(
        "oanda",
        SymbolPropertiesError::RateUnavailable("no rate for JPY in USD (a 503)".into()),
    );
    assert_eq!(
        rate,
        super::coded(
            SymbolPropertiesRefusalCode::RateUnavailable,
            format!("oanda: {PROPERTIES_RATE_UNAVAILABLE}: no rate for JPY in USD (a 503)")
        )
    );
}

/// **A bridge's refusal id rides beside its words on the wire** (`SymbolPropertiesRefusal::refusal_id`): a verdict
/// keeps its sentence BARE under the id, a "not now" its `<venue>: <marker>: <detail>` (the detail bare, the id the
/// bridge's), and free text carries none.
#[test]
fn a_bridges_refusal_id_rides_beside_its_bare_words() {
    use super::super::worded;
    use vike_bridge_core::symbol_properties::SymbolPropertiesError;
    use vike_gatewayhub_client::proto::PROPERTIES_RATE_UNAVAILABLE;
    use vike_utility::errors::CarriedRefusal;
    let carried = |id: &str, text: &str| CarriedRefusal::new(Some(id.into()), text.into());
    let said = worded(
        "ibkr",
        SymbolPropertiesError::Refused(carried("ibkr.symbol.class.no_details", "XYZ: no details")),
    );
    assert_eq!(
        (said.code, said.reason.as_str(), said.refusal_id.as_deref()),
        (
            SymbolPropertiesRefusalCode::Verdict,
            "XYZ: no details",
            Some("ibkr.symbol.class.no_details")
        )
    );
    let rate = worded(
        "ibkr",
        SymbolPropertiesError::RateUnavailable(carried("ibkr.symbol.rate.x", "no rate for JPY")),
    );
    assert_eq!(
        (rate.reason, rate.refusal_id),
        (
            format!("ibkr: {PROPERTIES_RATE_UNAVAILABLE}: no rate for JPY"),
            Some("ibkr.symbol.rate.x".to_string())
        )
    );
    let free = worded("ibkr", SymbolPropertiesError::Refused("ibkr: no".into()));
    assert_eq!(free.refusal_id, None);
}

/// **Each kind a bridge refuses with is its own code, decided by the kind and never by the words, and a "not now" is
/// never coded gone** (the boot gives a flat symbol back on a gone code alone: `crates/vike-tradehub/src/readmit.rs`'s
/// `give_back`): a list failure that quotes a venue's "no instrument" stays a list failure, and a verdict that quotes
/// a marker of the wire stays a verdict (decision 0301).
#[test]
fn every_kind_a_bridge_refuses_with_is_coded_and_a_transient_one_is_never_gone() {
    use super::super::worded;
    use vike_bridge_core::symbol_properties::SymbolPropertiesError;
    use vike_gatewayhub_client::proto::{
        PROPERTIES_BUSY, PROPERTIES_EXPIRED, PROPERTIES_LIST_UNAVAILABLE, PROPERTIES_NO_INSTRUMENT,
    };
    for (refusal, code) in [
        (
            SymbolPropertiesError::ListUnavailable("bybit: no instrument X in the answer".into()),
            SymbolPropertiesRefusalCode::ListUnavailable,
        ),
        (
            SymbolPropertiesError::RateUnavailable("no rate for JPY in USD".into()),
            SymbolPropertiesRefusalCode::RateUnavailable,
        ),
        (
            SymbolPropertiesError::NoInstrument(format!(
                "bybit{PROPERTIES_NO_INSTRUMENT}X in the venue's instrument list (linear)"
            ).into()),
            SymbolPropertiesRefusalCode::NoInstrument,
        ),
        (
            SymbolPropertiesError::Expired(format!(
                "binance: X was delivered on 2026-01-01; the venue's list still shows it as TRADING, but \
                 {PROPERTIES_EXPIRED}"
            ).into()),
            SymbolPropertiesRefusalCode::Expired,
        ),
        (
            SymbolPropertiesError::Refused(
                "bybit: X is a quanto contract, whose notional is not valued".into(),
            ),
            SymbolPropertiesRefusalCode::Verdict,
        ),
        (
            SymbolPropertiesError::Refused(format!(
                "ibkr: the venue said `{PROPERTIES_LIST_UNAVAILABLE}` and `{PROPERTIES_BUSY}`"
            ).into()),
            SymbolPropertiesRefusalCode::Verdict,
        ),
    ] {
        let said = worded("bybit", refusal);
        assert_eq!(said.code, code, "{said}");
        assert!(!(code.is_transient() && code.is_gone()), "{said}");
    }
}
