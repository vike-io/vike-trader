//! **dukascopy's catalog: the account's instrument list, handed over at the sidecar's login.** There is no hand
//! table (owner 2026-11-13, "remove all hardcoded symbols"): the JForex sidecar states the account's list once per login
//! (`crate::instrument::grid`, the `instruments` line, built from `IClient.getAvailableInstruments()` and costing the
//! venue nothing), the exec reader PUSHES it here ([`hold`]) into the process's held-list slot
//! (`vike_catalog::held_list::hold`), and the gatewayhub's catalog entry (`vike_catalog::held_list::CatalogProviderHeldList`
//! over [`CATALOG_CLASSES`]) answers the datahub from that slot, which keeps it as `<project>/instruments/dukascopy.json`.
//! Until a login has pushed one the entry answers "no session held" and the datahub changes nothing
//! (`docs/decisions/0062-a-venue-catalog-fetch-is-an-observe-verb-and-not-a-write.md`'s decision 3, amended 2026-11-13).
//!
//! **What each row's typed `Contract` carries** (`docs/decisions/0126-every-instrument-class-is-a-typed-contract-in-vike-model-and-feed-values-live-in-vike-marketdata.md`),
//! decided by the row's CLASS, never its name:
//!
//! - a `FOREX` row is `Contract::Fx` whose `pip_size` is the login's pip; `lot_size` and the swaps are `None` (the list
//!   states none);
//! - every other row is a rolling `Contract::Cfd` whose underlying is the venue's group: `FX_METAL` (and a `METAL` row) a
//!   metal, `IDX_CASH` an index, `COM_SPOT` a commodity, `STK_CASH` and `ETF` a share, `BONDS` a bond, `CRYPTO_CURR` a coin
//!   (a coin the SDK types `FOREX` too), anything else `Other`;
//! - the price step is the row's tick (`properties.tick_size`), which is also what the datahub's archive import scales a
//!   `.bi5` record by (`vike_bi5::Bi5PriceScale::from_tick_size`); the venue's group is the row's venue word
//!   (`contract_type`). An instrument's sizes are its `terms` line, read after subscription, so the row carries none.
//!
//! The symbol is the wire spelling the sidecar states (`OrderMap.canonicalSymbol`: `EURUSD`, `COPPER.CMD/USD`), the base
//! and quote are the two halves of the SDK's name (`EUR` and `USD` of `EUR/USD`) but a share's, an index's, a
//! commodity's and a bond's. A share's base is its TICKER, the first word of the SDK's name (`AAPL` of `AAPL.US/USD`), so
//! its user name is `AAPL.CFD` (decision 0290's O-12, `vike_catalog::user_name_of_row`), as an operator's row of it is
//! named. An index's, a commodity's and a bond's base is its WORD, the SDK's name without its class suffix (`USA500` of
//! `USA500.IDX/USD`, `COPPER` of `COPPER.CMD/USD`, `BUND` of `BUND.TR/EUR`), so its user name is `USA500.CFD` (O-6, the
//! owner's word of 2026-12-28) — unless another row of the list spells that name (`ITA.IDX/EUR` beside the `ITA.US/USD`
//! fund): then it keeps the SDK's name as its base and stays unnamed until the operator names it ([`kept_rows`]). The
//! description is the venue's.

use std::collections::HashMap;

use vike_model::{
    AssetClass, Contract, ContractCfd, ContractCfdExpiry, ContractCfdProduct,
    ContractCfdUnderlying, ContractFx, Instrument, SymbolProperties,
};

use crate::instrument::grid::{InstrumentType, JforexInstrument};

/// The venue key the list is held under.
const VENUE: vike_model::Venue = vike_model::Venue::Dukascopy;

/// The classes the venue lists: currency pairs, and CFDs (metals, indices, commodities, shares, bonds, coins).
pub const CATALOG_CLASSES: &[AssetClass] = &[AssetClass::Fx, AssetClass::Cfd];

/// **Push the account's list, as a login stated it**, into the process's held-list slot (the last login's wins).
pub fn hold(rows: &[JforexInstrument]) {
    vike_catalog::held_list::hold(VENUE.word(), kept_rows(rows));
}

/// **The account's list as the datahub KEEPS it** (`<project>/instruments/dukascopy.json`): one catalog row per instrument
/// (the module doc). What every reader of a kept row's facts reads, here as in the datahub: the `.bi5` point value
/// (`crate::instrument::grid::history_point_value`) is this row's `properties.tick_size`, as the archive import's is.
#[must_use]
pub(crate) fn kept_rows(rows: &[JforexInstrument]) -> Vec<Instrument> {
    let mut kept: Vec<Instrument> = rows.iter().map(instrument_of).collect();
    // A row named by its word never takes a name another row spells (`ITA.IDX/EUR` beside the `ITA.US/USD` fund): it
    // keeps the SDK's name as its base, so it stays unnamed (the operator names it by hand), and no two rows share a
    // store name, which would refuse the whole list.
    let mut spelled: HashMap<String, usize> = HashMap::new();
    for name in kept.iter().filter_map(upper_user_name) {
        *spelled.entry(name).or_default() += 1;
    }
    for (i, row) in kept.iter_mut().zip(rows) {
        if by_its_word(i, row) && upper_user_name(i).is_some_and(|n| spelled[&n] > 1) {
            i.base = sdk_name(row).to_string();
        }
    }
    kept
}

/// The CFD classes whose row is named by the word before the SDK's class suffix (`USA500` of `USA500.IDX/USD`, `BRENT`
/// of `BRENT.CMD/USD`, `BUND` of `BUND.TR/EUR`), the owner's word of 2026-12-28: its user name is `USA500.CFD`.
const NAMED_BY_THEIR_WORD: [ContractCfdUnderlying; 3] =
    [ContractCfdUnderlying::Index, ContractCfdUnderlying::Commodity, ContractCfdUnderlying::Bond];

/// The SDK's class suffixes a row of [`NAMED_BY_THEIR_WORD`] drops from its name for its base.
const CLASS_SUFFIXES: [&str; 3] = [".IDX", ".CMD", ".TR"];

/// `name` without its SDK class suffix, `None` when it carries none.
fn word_of(name: &str) -> Option<&str> {
    CLASS_SUFFIXES.iter().find_map(|suffix| name.strip_suffix(suffix))
}

/// The SDK's name of `row`, its quote dropped (`USA500.IDX` of `USA500.IDX/USD`).
fn sdk_name(row: &JforexInstrument) -> &str {
    row.pair.rsplit_once('/').map_or(row.pair.as_str(), |(name, _)| name)
}

/// Whether `i`, built from `row`, took its word for its base ([`NAMED_BY_THEIR_WORD`]).
fn by_its_word(i: &Instrument, row: &JforexInstrument) -> bool {
    word_of(sdk_name(row)).is_some_and(|word| i.base == word)
        && matches!(&i.contract, Contract::Cfd(c) if NAMED_BY_THEIR_WORD.contains(&c.underlying_kind))
}

/// The user name the grammar spells for `i`, upper-cased (a kept row is found by its name ignoring ASCII case).
fn upper_user_name(i: &Instrument) -> Option<String> {
    match vike_catalog::spell_naming_of_row(i) {
        vike_model::InstrumentNaming::User(name) => Some(name.to_ascii_uppercase()),
        vike_model::InstrumentNaming::Unnamed(_) => None,
    }
}

/// One row of the list as the catalog's instrument (the module doc): the row the datahub keeps.
pub(crate) fn instrument_of(row: &JforexInstrument) -> Instrument {
    let (name, quote) = row.pair.rsplit_once('/').unwrap_or((row.pair.as_str(), ""));
    let underlying = match (row.kind, row.group.as_str()) {
        (_, "CRYPTO_CURR") => Some(ContractCfdUnderlying::Crypto),
        (InstrumentType::Forex, _) => None,
        (InstrumentType::Metal, _) | (_, "FX_METAL") => Some(ContractCfdUnderlying::Metal),
        (_, "IDX_CASH") => Some(ContractCfdUnderlying::Index),
        (_, "COM_SPOT") => Some(ContractCfdUnderlying::Commodity),
        (_, "STK_CASH" | "ETF") => Some(ContractCfdUnderlying::Share),
        (_, "BONDS") => Some(ContractCfdUnderlying::Bond),
        _ => Some(ContractCfdUnderlying::Other),
    };
    let base = match underlying {
        Some(ContractCfdUnderlying::Share) => name.split('.').next().unwrap_or(name),
        Some(kind) if NAMED_BY_THEIR_WORD.contains(&kind) => word_of(name).unwrap_or(name),
        _ => name,
    };
    let contract = match underlying {
        None => Contract::Fx(ContractFx {
            pip_size: Some(row.pip_value),
            lot_size: None,
            swap_long: None,
            swap_short: None,
        }),
        Some(underlying_kind) => Contract::Cfd(ContractCfd {
            underlying_kind,
            underlying: None,
            product: ContractCfdProduct::Cfd,
            expiry: ContractCfdExpiry::Rolling,
            margin_rate: None,
            swap_long: None,
            swap_short: None,
        }),
    };
    let instrument = Instrument::new(VENUE, row.symbol.clone(), base, quote, contract)
        .with_description(row.description.clone().unwrap_or_else(|| row.pair.clone()))
        .with_properties(SymbolProperties {
            tick_size: row.tick_size(),
            ..SymbolProperties::default()
        });
    if row.group.is_empty() { instrument } else { instrument.with_venue_word(row.group.clone()) }
}

#[cfg(test)]
mod catalog_tests {
    use super::*;
    use crate::test_support::listed;
    use vike_catalog::CatalogProvider;
    use vike_catalog::held_list::CatalogProviderHeldList;

    fn find(rows: &[Instrument], symbol: &str) -> Instrument {
        rows.iter().find(|i| i.raw_symbol == symbol).cloned().unwrap_or_else(|| panic!("{symbol}"))
    }

    fn fx(pip: f64) -> Contract {
        Contract::Fx(ContractFx {
            pip_size: Some(pip),
            lot_size: None,
            swap_long: None,
            swap_short: None,
        })
    }

    /// Every row of the list is an instrument of the catalog, typed by its class, on its own tick.
    #[test]
    fn every_listed_row_is_a_catalog_instrument_typed_by_its_class() {
        let rows: Vec<Instrument> = listed().iter().map(instrument_of).collect();
        assert_eq!(rows.len(), 180);
        let classes = |c: AssetClass| rows.iter().filter(|i| i.asset_class() == c).count();
        // 72 FOREX rows less the two coins are pairs; the coins, the two metals and the 106 CFDs are CFDs
        assert_eq!((classes(AssetClass::Fx), classes(AssetClass::Cfd)), (70, 110));
        let eur = find(&rows, "EURUSD");
        assert_eq!(
            (eur.venue.word(), eur.base.as_str(), eur.quote.as_str(), eur.contract.clone()),
            ("dukascopy", "EUR", "USD", fx(0.0001))
        );
        assert_eq!(eur.properties.tick_size, 0.00001);
        assert_eq!(find(&rows, "USDJPY").contract, fx(0.01));
        // the HUF and CZK crosses carry the pip the list states (the hand table had none: its scale was doubtful)
        assert_eq!(find(&rows, "EURHUF").contract, fx(0.01));
        assert_eq!(find(&rows, "EURCZK").contract, fx(0.001));
        let kind = |s: &str| match find(&rows, s).contract {
            Contract::Cfd(cfd) => (cfd.underlying_kind, cfd.expiry),
            other => panic!("{s}: {other:?}"),
        };
        let rolling = ContractCfdExpiry::Rolling;
        assert_eq!(kind("XAUUSD"), (ContractCfdUnderlying::Metal, rolling));
        assert_eq!(kind("BTCUSD"), (ContractCfdUnderlying::Crypto, rolling));
        assert_eq!(kind("DEU.IDX/EUR"), (ContractCfdUnderlying::Index, rolling));
        assert_eq!(kind("COPPER.CMD/USD"), (ContractCfdUnderlying::Commodity, rolling));
        assert_eq!(kind("BMW.DE/EUR"), (ContractCfdUnderlying::Share, rolling));
        let copper = find(&rows, "COPPER.CMD/USD");
        assert_eq!(
            (copper.base.as_str(), copper.quote.as_str(), copper.properties.tick_size),
            ("COPPER", "USD", 0.0001)
        );
        assert_eq!(
            copper.contract_type.as_deref(),
            Some("COM_SPOT"),
            "the venue's group, verbatim"
        );
        // a share states its ticker as its base, so its user name is the ticker's CFD (decision 0290's O-12)
        let apple = find(&rows, "AAPL.US/USD");
        assert_eq!((apple.base.as_str(), apple.quote.as_str()), ("AAPL", "USD"));
        // the names the datahub's write stores for the two rows (`vike_catalog::spelled`)
        let named = vike_catalog::spelled(vec![apple, find(&rows, "BMW.DE/EUR")]);
        assert_eq!(vike_catalog::user_name_of_row(&named[0]).as_deref(), Ok("AAPL.CFD"));
        assert_eq!(vike_catalog::user_name_of_row(&named[1]).as_deref(), Ok("BMW.CFD"));
    }

    /// **An index, commodity or bond is named by its own word** (the owner's word of 2026-12-28): `USA500.IDX/USD` is
    /// `USA500.CFD`, `COPPER.CMD/USD` `COPPER.CFD`, every one of the list's 25; and a word another row spells stays
    /// unnamed: `ITA.IDX/EUR` beside an `ITA.US/USD` fund, and two rows of one word (both), so no two rows share a store
    /// name.
    ///
    /// MUTATION PROOF: drop the collision pass of `kept_rows` and `ITA.IDX/EUR` is named `ITA.CFD` beside the fund.
    #[test]
    fn an_index_commodity_or_bond_is_named_by_its_word_unless_another_row_spells_it() {
        let worded = |i: &Instrument| matches!(&i.contract, Contract::Cfd(c) if NAMED_BY_THEIR_WORD.contains(&c.underlying_kind));
        let rows = vike_catalog::spelled(kept_rows(&listed()));
        let named: Vec<&Instrument> = rows.iter().filter(|i| worded(i)).collect();
        assert_eq!(named.len(), 25);
        for row in &named {
            let word =
                word_of(row.raw_symbol.split('/').next().expect("a name")).expect("a suffix");
            assert_eq!(row.base, word, "{}", row.raw_symbol);
            assert_eq!(
                vike_catalog::user_name_of_row(row),
                Ok(format!("{word}.CFD")),
                "{}",
                row.raw_symbol
            );
        }
        let usa500 = find(&rows, "USA500.IDX/USD");
        assert_eq!((usa500.base.as_str(), usa500.quote.as_str()), ("USA500", "USD"));

        let listed = listed();
        let source = |pair: &str| listed.iter().find(|r| r.pair == pair).cloned().expect(pair);
        let mut fund = source("AAPL.US/USD");
        (fund.symbol, fund.pair) = ("ITA.US/USD".into(), "ITA.US/USD".into());
        let mut twin = source("USA500.IDX/USD");
        (twin.symbol, twin.pair) = ("USA500.IDX/EUR".into(), "USA500.IDX/EUR".into());
        let rows = vike_catalog::spelled(kept_rows(&[
            source("ITA.IDX/EUR"),
            fund,
            source("USA500.IDX/USD"),
            twin,
            source("USATECH.IDX/USD"),
        ]));
        let name = |s: &str| {
            let row = find(&rows, s);
            (row.base.clone(), vike_catalog::user_name_of_row(&row).ok())
        };
        assert_eq!(
            name("ITA.US/USD"),
            ("ITA".into(), Some("ITA.CFD".into())),
            "the fund keeps its name"
        );
        assert_eq!(name("ITA.IDX/EUR"), ("ITA.IDX".into(), None), "the index yields it");
        assert_eq!(
            name("USA500.IDX/USD"),
            ("USA500.IDX".into(), None),
            "two rows of one word: neither"
        );
        assert_eq!(name("USA500.IDX/EUR"), ("USA500.IDX".into(), None));
        assert_eq!(name("USATECH.IDX/USD"), ("USATECH".into(), Some("USATECH.CFD".into())));
    }

    /// The list a login pushed is what the gatewayhub's entry answers; before any login it answers "no session".
    #[test]
    fn the_pushed_list_is_what_the_held_list_entry_answers() {
        let entry = CatalogProviderHeldList { venue: VENUE.word(), classes: CATALOG_CLASSES };
        hold(&listed());
        assert_eq!(entry.no_session(), None);
        let answered = entry.list_instruments().expect("held");
        assert_eq!(answered.len(), 180);
        assert_eq!(find(&answered, "EURUSD").contract, fx(0.0001));
    }
}
