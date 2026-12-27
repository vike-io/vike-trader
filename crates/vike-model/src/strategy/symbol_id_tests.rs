//! [`OutsideNames`]: each name its own id outside the universe, named back by index, bounded.

use super::{OutsideNames, SymbolId};

#[test]
fn each_outside_name_has_its_own_id_and_its_words_name_it() {
    let mut table = OutsideNames::default();
    let (eth, said) = table.door("ETHUSDT");
    assert!(said.is_some_and(|s| s.contains("`ETHUSDT`")), "a name's first ask is said");
    let (sol, said) = table.door("SOLUSDT");
    assert!(said.is_some());
    assert_eq!((eth, sol), (SymbolId::from_u32(u32::MAX - 1), SymbolId::from_u32(u32::MAX - 2)));
    assert_eq!(table.door("ETHUSDT"), (eth, None), "a repeat answers the same id, unsaid");
    assert_eq!((table.words(eth), table.words(sol)), ("ETHUSDT".into(), "SOLUSDT".into()));
    // the sentinel and an outside id never minted are never shown as their number; an id the strategy chose is
    assert_eq!(table.words(SymbolId::UNTRADED), "an untraded symbol");
    assert_eq!(table.words(SymbolId::from_u32(u32::MAX - 3)), "an untraded symbol");
    assert_eq!(table.words(SymbolId::from_index(2)), "symbol #2");
    assert_eq!(table.name(SymbolId::from_index(2)), None);
}

#[test]
fn past_its_bound_the_door_answers_the_sentinel_and_says_so_once() {
    let mut table = OutsideNames::default();
    for k in 0..OutsideNames::CAP {
        let (id, _) = table.door(&format!("S{k}"));
        assert!(id.get() > u32::MAX - 1 - OutsideNames::CAP as u32 && id != SymbolId::UNTRADED);
    }
    let (id, said) = table.door("ONE_MORE");
    assert_eq!(id, SymbolId::UNTRADED);
    assert!(said.is_some(), "the bound is said");
    assert_eq!(table.door("AND_ANOTHER"), (SymbolId::UNTRADED, None), "…once");
    let (s0, _) = table.door("S0");
    assert_eq!(table.words(s0), "S0", "every held name still answers its own");
}

#[test]
fn a_forecast_past_the_universe_is_refused_in_words_naming_it_once_per_name() {
    let mut table = OutsideNames::default();
    let (eth, _) = table.door("ETHUSDT");
    let (sol, _) = table.door("SOLUSDT");
    let refusal = table.refuse_forecast(eth);
    assert_eq!(
        refusal.as_deref(),
        Some("ETHUSDT is not in this strategy's symbols(); declare it to forecast it")
    );
    assert_eq!(table.refuse_forecast(eth), None, "said once per name");
    assert!(
        table.refuse_forecast(sol).is_some_and(|s| s.starts_with("SOLUSDT is not")),
        "each name is said"
    );
    let untraded = table.refuse_forecast(SymbolId::UNTRADED);
    assert!(
        untraded.is_some_and(|s| s.starts_with("an untraded symbol is not")),
        "the sentinel is never a number"
    );
    assert_eq!(table.refuse_forecast(SymbolId::UNTRADED), None);
}
