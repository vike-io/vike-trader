//! Decision 0290's translator, venue by venue and class by class: each kept row's user, store and wire names, and
//! the round trip back to the row from the user name and from the store name.

use vike_model::{
    AssetClass, Contract, ContractCfd, ContractCfdExpiry, ContractCfdProduct,
    ContractCfdUnderlying, ContractFuture, ContractFutureDelivery, ContractFutureFamily,
    Instrument, InstrumentVenueIds, Margining,
};

use super::*;
use crate::test_support::test_row;

/// A row of `class` (`crate::test_support::contract_for`'s contract).
fn row(venue: &str, raw: &str, base: &str, quote: &str, class: AssetClass) -> Instrument {
    test_row(venue, raw, base, quote, class)
}

/// A CFD row on an underlying of `kind`.
fn cfd(venue: &str, raw: &str, base: &str, quote: &str, kind: ContractCfdUnderlying) -> Instrument {
    Instrument::new(
        Venue::from_word(venue).expect("a venue word"),
        raw,
        base,
        quote,
        Contract::Cfd(ContractCfd {
            underlying_kind: kind,
            underlying: None,
            product: ContractCfdProduct::Cfd,
            expiry: ContractCfdExpiry::Unknown,
            margin_rate: None,
            swap_long: None,
            swap_short: None,
        }),
    )
}

/// A dated future of `family` expiring at 08:00 UTC on `(year, month, day)`.
fn future(
    venue: &str,
    raw: &str,
    base: &str,
    quote: &str,
    family: ContractFutureFamily,
    (year, month, day): (i64, u32, u32),
) -> Instrument {
    let expiry_ms =
        vike_utility::calendar::days_from_civil(year, month, day) * 86_400_000 + 8 * 3_600_000;
    Instrument::new(
        Venue::from_word(venue).expect("a venue word"),
        raw,
        base,
        quote,
        Contract::Future(ContractFuture {
            margining: Margining::Linear,
            settle: crate::test_support::asset(quote),
            value_currency: None,
            expiry_ms,
            tenor: None,
            delivery: ContractFutureDelivery::Unknown,
            family,
        }),
    )
}

/// `row` carrying hyperliquid's coin beside its name.
fn coin(row: Instrument, coin: &str) -> Instrument {
    row.with_wire(InstrumentVenueIds { coin: Some(coin.into()), ..InstrumentVenueIds::default() })
}

/// The table: each kept row and its (user, store, wire) names.
fn table() -> Vec<(Instrument, [&'static str; 3])> {
    use AssetClass::{
        CryptoPerp as Perp, CryptoSpot as Spot, Equity, Fx, Option, PredictionMarket,
    };
    use ContractCfdUnderlying::{Commodity, Crypto, Index, Metal, Share};
    use ContractFutureFamily::{Crypto as CryptoDated, Traditional};
    let token = "67102598924726349989742049657609063097299442010642912942032681022413402597017";
    vec![
        (row("binance", "BTCUSDT", "BTC", "USDT", Spot), ["BTCUSDT", "BTCUSDT", "BTCUSDT"]),
        (row("binance", "BTCUSDT.P", "BTC", "USDT", Perp), ["BTCUSDT.P", "BTCUSDT.P", "BTCUSDT"]),
        (
            row("binance", "BTCUSD_PERP.P", "BTC", "USD", Perp),
            ["BTCUSD.P", "BTCUSD.P", "BTCUSD_PERP"],
        ),
        (
            future("binance", "BTCUSDT_261225.P", "BTC", "USDT", CryptoDated, (2026, 12, 25)),
            ["BTCUSDT_261225", "BTCUSDT_261225", "BTCUSDT_261225"],
        ),
        (row("aster", "BTCUSD1.P", "BTC", "USD1", Perp), ["BTCUSD1.P", "BTCUSD1.P", "BTCUSD1"]),
        (row("bybit", "BTCUSDT", "BTC", "USDT", Spot), ["BTCUSDT", "BTCUSDT", "BTCUSDT"]),
        (row("bybit", "BTCUSDT.P", "BTC", "USDT", Perp), ["BTCUSDT.P", "BTCUSDT.P", "BTCUSDT"]),
        (row("bybit", "BTCPERP.P", "BTC", "USDC", Perp), ["BTCUSDC.P", "BTCUSDC.P", "BTCPERP"]),
        (row("bybit", "BTCUSD.P", "BTC", "USD", Perp), ["BTCUSD.P", "BTCUSD.P", "BTCUSD"]),
        (
            future("bybit", "ETHUSDT-06NOV26", "ETH", "USDT", CryptoDated, (2026, 11, 6)),
            ["ETHUSDT_261106", "ETHUSDT_261106", "ETHUSDT-06NOV26"],
        ),
        (
            future("bybit", "BTCUSDZ26", "BTC", "USD", CryptoDated, (2026, 12, 25)),
            ["BTCUSD_261225", "BTCUSD_261225", "BTCUSDZ26"],
        ),
        (row("okx", "BTC-USDT", "BTC", "USDT", Spot), ["BTCUSDT", "BTCUSDT", "BTC-USDT"]),
        (
            row("okx", "BTC-USDT-SWAP", "BTC", "USDT", Perp),
            ["BTCUSDT.P", "BTCUSDT.P", "BTC-USDT-SWAP"],
        ),
        (
            future("okx", "BTC-USDT-261225", "BTC", "USDT", CryptoDated, (2026, 12, 25)),
            ["BTCUSDT_261225", "BTCUSDT_261225", "BTC-USDT-261225"],
        ),
        (
            row("deribit", "BTC-PERPETUAL", "BTC", "USD", Perp),
            ["BTCUSD.P", "BTCUSD.P", "BTC-PERPETUAL"],
        ),
        (
            row("deribit", "BTC_USDC-PERPETUAL", "BTC", "USDC", Perp),
            ["BTCUSDC.P", "BTCUSDC.P", "BTC_USDC-PERPETUAL"],
        ),
        (row("deribit", "BTC_USDC", "BTC", "USDC", Spot), ["BTCUSDC", "BTCUSDC", "BTC_USDC"]),
        (
            future("deribit", "BTC-3NOV26", "BTC", "USD", CryptoDated, (2026, 11, 3)),
            ["BTCUSD_261103", "BTCUSD_261103", "BTC-3NOV26"],
        ),
        (
            // deribit's own list upper-cases a decimal strike; the venue and the door spell it `2d5`.
            row("deribit", "XRP_USDC-27MAR26-2D5-C", "XRP", "USDC", Option),
            ["XRP_USDC-27MAR26-2d5-C", "XRP_USDC-27MAR26-2d5-C", "XRP_USDC-27MAR26-2d5-C"],
        ),
        (
            coin(row("hyperliquid", "BTC", "BTC", "USDC", Perp), "BTC"),
            ["BTCUSDC.P", "BTCUSDC.P", "BTC"],
        ),
        (
            coin(row("hyperliquid", "kPEPE", "kPEPE", "USDC", Perp), "kPEPE"),
            ["KPEPEUSDC.P", "KPEPEUSDC.P", "kPEPE"],
        ),
        (
            coin(row("hyperliquid", "HYPE/USDC", "HYPE", "USDC", Spot), "@107"),
            ["HYPEUSDC", "HYPEUSDC", "@107"],
        ),
        (
            coin(row("hyperliquid", "xyz:TSLA", "TSLA", "USDC", Perp), "xyz:TSLA"),
            ["XYZ:TSLAUSDC.P", "XYZ-TSLAUSDC.P", "xyz:TSLA"],
        ),
        (
            coin(row("hyperliquid", "cash:TSLA", "TSLA", "USDT0", Perp), "cash:TSLA"),
            ["CASH:TSLAUSDT0.P", "CASH-TSLAUSDT0.P", "cash:TSLA"],
        ),
        (
            coin(row("hyperliquid", "flx:TSLA", "TSLA", "USDH", Perp), "flx:TSLA"),
            ["FLX:TSLAUSDH.P", "FLX-TSLAUSDH.P", "flx:TSLA"],
        ),
        (row("alpaca", "AAPL", "AAPL", "USD", Equity), ["AAPL", "AAPL", "AAPL"]),
        (row("alpaca", "BRK.B", "BRK.B", "USD", Equity), ["BRK.B", "BRK.B", "BRK.B"]),
        (row("alpaca", "BTC/USD", "BTC", "USD", Spot), ["BTCUSD", "BTCUSD", "BTC/USD"]),
        (row("ibkr", "AAPL.SMART.USD", "AAPL", "USD", Equity), ["AAPL", "AAPL", "AAPL.SMART.USD"]),
        (
            row("ibkr", "USD/JPY/CASH/IDEALPRO", "USD", "JPY", Fx),
            ["USDJPY", "USDJPY", "USD/JPY/CASH/IDEALPRO"],
        ),
        (
            future("ibkr", "ES.CME.USD.FUT.20261218", "ES", "USD", Traditional, (2026, 12, 18)),
            ["ES_261218", "ES_261218", "ES.CME.USD.FUT.20261218"],
        ),
        (
            row("ig", "CS.D.USDJPY.MINI.IP", "USD", "JPY", Fx),
            ["USDJPY", "USDJPY", "CS.D.USDJPY.MINI.IP"],
        ),
        (
            cfd("ig", "IX.D.DAX.IFD.IP", "DE40", "EUR", Index),
            ["DE40.CFD", "DE40.CFD", "IX.D.DAX.IFD.IP"],
        ),
        (row("oanda", "USD_JPY", "USD", "JPY", Fx), ["USDJPY", "USDJPY", "USD_JPY"]),
        (cfd("oanda", "XAU_USD", "XAU", "USD", Metal), ["XAUUSD", "XAUUSD", "XAU_USD"]),
        (
            cfd("oanda", "SPX500_USD", "US500", "USD", Index),
            ["US500.CFD", "US500.CFD", "SPX500_USD"],
        ),
        (row("fxcm", "USD/JPY", "USD", "JPY", Fx), ["USDJPY", "USDJPY", "USD/JPY"]),
        (cfd("fxcm", "XAU/USD", "XAU", "USD", Metal), ["XAUUSD", "XAUUSD", "XAU/USD"]),
        (row("dukascopy", "USDJPY", "USD", "JPY", Fx), ["USDJPY", "USDJPY", "USDJPY"]),
        (cfd("dukascopy", "XAUUSD", "XAU", "USD", Metal), ["XAUUSD", "XAUUSD", "XAUUSD"]),
        (
            cfd("dukascopy", "AAPL.US/USD", "", "USD", Share),
            ["AAPL.CFD", "AAPL.CFD", "AAPL.US/USD"],
        ),
        (
            cfd("dukascopy", "BRKB.US/USD", "", "USD", Share),
            ["BRKB.CFD", "BRKB.CFD", "BRKB.US/USD"],
        ),
        (row("ctrader", "EURUSD", "EUR", "USD", Fx), ["EURUSD", "EURUSD", "EURUSD"]),
        (cfd("ctrader", "US500", "US500", "USD", Index), ["US500.CFD", "US500.CFD", "US500"]),
        (cfd("ctrader", "XTIUSD", "WTI", "USD", Commodity), ["WTI.CFD", "WTI.CFD", "XTIUSD"]),
        (cfd("ctrader", "BTCUSD", "BTC", "USD", Crypto), ["BTCUSD.CFD", "BTCUSD.CFD", "BTCUSD"]),
        (row("polymarket", token, "Yes", "USDC", PredictionMarket), [token, token, token]),
    ]
}

/// **Every venue and class: a row's three names, and both lookups find that row again** (the user name in any
/// case, the store name exactly).
#[test]
fn each_kept_row_has_its_three_names_and_both_names_find_it_again() {
    let table = table();
    let rows = spelled(table.iter().map(|(r, _)| r.clone()).collect());
    for (at, (row, [user, store, wire])) in table.iter().enumerate() {
        let id = format!("{} `{}`", row.venue, row.raw_symbol);
        let names = names_of_row(&rows[at]).unwrap_or_else(|e| panic!("{id}: {e}"));
        let stored = vike_paths::store_path::store_name_of_user_name(&names.user);
        assert_eq!(
            (names.user.as_str(), stored.as_str(), names.wire.as_str()),
            (*user, *store, *wire),
            "{id}"
        );
        let found = kept_row_of_user_name(&rows, row.venue.word(), user)
            .unwrap_or_else(|e| panic!("{id}: {e}"));
        assert!(std::ptr::eq(found, &rows[at]), "{id}: the user name finds another row");
        let lower = user.to_ascii_lowercase();
        let found = kept_row_of_user_name(&rows, row.venue.word(), &format!(" {lower} "))
            .unwrap_or_else(|e| panic!("{id} in lower case: {e}"));
        assert!(std::ptr::eq(found, &rows[at]), "{id}: the lower-case user name finds another row");
        let found = kept_row_of_store_name(&rows, row.venue.word(), store)
            .unwrap_or_else(|e| panic!("{id}: {e}"));
        assert!(std::ptr::eq(found, &rows[at]), "{id}: the store name finds another row");
        assert_eq!(names_of_user_name(&rows, row.venue.word(), &lower), Ok(names.clone()), "{id}");
        assert_eq!(names_of_store_name(&rows, row.venue.word(), store), Ok(names.clone()), "{id}");
        // The separators `vike_paths::store_path::refuse_a_path_hostile_symbol` refuses first (a path level, a drive).
        assert!(
            !store.contains(['/', '\\', ':']),
            "{id}: the store name `{store}` is no path the store may hold"
        );
    }
}

/// **A name is never read for an instrument without its row**: no list, no row, two rows for one name, and the
/// old spellings decision 0290 retired are each refused in words.
#[test]
fn no_list_no_row_or_two_rows_is_a_refusal_and_an_old_spelling_names_nothing() {
    let rows = spelled(table().into_iter().map(|(r, _)| r).collect());
    let refused = |venue: &str, name: &str| {
        kept_row_of_user_name(&rows, venue, name)
            .expect_err(&format!("{venue} `{name}` is refused"))
    };
    assert!(refused("aster", "ETHUSDT.P").contains("carries no row"));
    let none: Vec<Instrument> = Vec::new();
    let why = kept_row_of_user_name(&none, "oanda", "EURUSD").expect_err("no list");
    assert!(why.contains(&crate::no_kept_list_refusal("oanda")), "the fix is named: {why}");
    for (venue, old) in [
        ("oanda", "USD_JPY"),
        ("dukascopy", "AAPL.US/USD"),
        ("dukascopy", "AAPLUSUSD"),
        ("bybit", "BTCUSDT.S"),
        ("deribit", "BTC-PERPETUAL"),
        ("okx", "BTC-USDT-SWAP"),
        ("ig", "CS.D.USDJPY.MINI.IP"),
        ("ibkr", "AAPL.SMART.USD"),
        ("hyperliquid", "BTC"),
        ("hyperliquid", "HYPE-USDC"),
    ] {
        assert!(refused(venue, old).contains("carries no row"), "{venue} `{old}`");
    }
    // bybit's bare `BTCUSDT` is the SPOT pair now (it was the perpetual's exec name): the one old spelling that
    // still names a row, and another one.
    let spot = kept_row_of_user_name(&rows, "bybit", "BTCUSDT").expect("the spot pair");
    assert_eq!(spot.asset_class(), AssetClass::CryptoSpot);

    let twice = spelled(vec![
        coin(row("hyperliquid", "kPEPE", "kPEPE", "USDC", AssetClass::CryptoPerp), "kPEPE"),
        coin(row("hyperliquid", "KPEPE", "KPEPE", "USDC", AssetClass::CryptoPerp), "KPEPE"),
        future("okx", "BTC-USD-261127", "BTC", "USD", ContractFutureFamily::Crypto, (2026, 11, 27)),
        future(
            "okx",
            "BTC-USD_UM-261127",
            "BTC",
            "USD",
            ContractFutureFamily::Crypto,
            (2026, 11, 27),
        ),
    ]);
    for (venue, name) in [("hyperliquid", "KPEPEUSDC.P"), ("okx", "BTCUSD_261127")] {
        let why = kept_row_of_user_name(&twice, venue, name).expect_err("two rows");
        assert!(why.contains("names two"), "{venue} `{name}`: {why}");
        let why = kept_row_of_store_name(&twice, venue, name).expect_err("two rows");
        assert!(why.contains("names two"), "{venue} `{name}`: {why}");
    }
}

/// **A row whose class has no grammar, or that does not state what its grammar spells, has no user name**: an
/// option off deribit, deribit's coin-settled option (its door refuses it), an index CFD stating no base, an index
/// itself, a future with no expiry; and a lookup simply skips such a row.
#[test]
fn a_row_its_grammar_cannot_spell_has_no_user_name() {
    let refusals = [
        row("okx", "SOL-USD_UM-261113-70-C", "SOL", "USD", AssetClass::Option),
        row("deribit", "BTC-27MAR26-90000-C", "BTC", "USD", AssetClass::Option),
        cfd("ig", "IX.D.SPTRD.IFMM.IP", "", "USD", ContractCfdUnderlying::Index),
        row("ig", "IX.D.FTSE.IFD.IP", "FTSE", "GBP", AssetClass::Index),
        row("binance", "BTCUSDT_000000.P", "BTC", "USDT", AssetClass::CryptoFuture),
    ];
    let mut rows = spelled(refusals.to_vec());
    for refused in &rows {
        let id = format!("{} `{}`", refused.venue, refused.raw_symbol);
        assert!(matches!(refused.naming, Some(InstrumentNaming::Unnamed(_))), "{id}: stores why");
        assert_eq!(
            names_of_row(refused).map(|_| ()),
            user_name_of_row(refused).map(|_| ()),
            "{id}"
        );
    }
    let why = user_name_of_row(&rows[0]).unwrap_err();
    assert!(why.contains("deribit only"), "the stored words: {why}");
    rows.extend(spelled(vec![row("okx", "SOL-USDT", "SOL", "USDT", AssetClass::CryptoSpot)]));
    assert!(kept_row_of_user_name(&rows, "okx", "SOLUSDT").is_ok());
}

/// **A broker's suffixed name is its wire name only**: ctrader's `EURUSDm` is the user's `EURUSD`.
#[test]
fn a_brokers_suffixed_name_is_only_the_wire() {
    let rows = spelled(vec![row("ctrader", "EURUSDm", "EUR", "USD", AssetClass::Fx)]);
    let names = names_of_user_name(&rows, "ctrader", "EURUSD").expect("the row");
    assert_eq!((names.user.as_str(), names.wire.as_str()), ("EURUSD", "EURUSDm"));
}

/// **A reader reads the STORED user name and never spells** (the owner's ruling «Б», 2026-11-16, simplified): a row
/// whose stored user name differs from what the grammar would spell answers the stored one, in every reader and lookup
/// (its store name is the store's rule over it), and the grammar's spelling names nothing. A row that already states
/// its naming keeps it through [`spelled`].
#[test]
fn a_reader_answers_the_stored_names_never_the_grammars() {
    let mut stored = row("oanda", "EUR_USD", "EUR", "USD", AssetClass::Fx);
    let grammar = spell_naming_of_row(&stored);
    assert_eq!(grammar, InstrumentNaming::User("EURUSD".into()), "the grammar spells `EURUSD`");
    stored.naming = Some(InstrumentNaming::User("STORED:EURUSD".into()));
    let rows = spelled(vec![stored]);
    let names = InstrumentNames { user: "STORED:EURUSD".into(), wire: "EUR_USD".into() };
    assert_eq!(names_of_row(&rows[0]), Ok(names.clone()), "spelled keeps what a row stores");
    assert_eq!(user_name_of_row(&rows[0]).as_deref(), Ok("STORED:EURUSD"));
    assert_eq!(wire_name_of_row(&rows[0]), "EUR_USD", "the wire is the row's own name");
    assert!(std::ptr::eq(
        kept_row_of_user_name(&rows, "oanda", "stored:eurusd").expect("the stored user name"),
        &rows[0]
    ));
    // The store name is the store's rule over the STORED user name.
    assert_eq!(names_of_store_name(&rows, "oanda", "STORED-EURUSD"), Ok(names));
    let why = kept_row_of_user_name(&rows, "oanda", "EURUSD").expect_err("the grammar's name");
    assert!(why.contains("carries no row"), "{why}");
    assert!(kept_row_of_store_name(&rows, "oanda", "EURUSD").is_err());
}

/// **A row that stores no names (a kept file written before names were stored) is refused in the refresh's words**:
/// by the row's readers, and by every lookup over a list holding one, even a lookup another row of it answers.
#[test]
fn a_row_that_stores_no_names_is_refused_with_the_refresh_words() {
    let words = "the bybit list predates symbol names: run `vike-trader data catalog refresh --venue bybit`";
    let old = row("bybit", "BTCUSDT.P", "BTC", "USDT", AssetClass::CryptoPerp);
    assert!(old.naming.is_none());
    for why in [names_of_row(&old).map(|_| ()), user_name_of_row(&old).map(|_| ())] {
        assert!(why.as_ref().is_err_and(|why| why.contains(words)), "{why:?}");
    }
    let mut rows = spelled(vec![row("bybit", "BTCUSDT", "BTC", "USDT", AssetClass::CryptoSpot)]);
    rows.push(old);
    for why in [
        kept_row_of_user_name(&rows, "bybit", "BTCUSDT").map(|_| ()),
        kept_row_of_store_name(&rows, "bybit", "BTCUSDT").map(|_| ()),
        names_of_user_name(&rows, "bybit", "BTCUSDT.P").map(|_| ()),
    ] {
        assert!(why.as_ref().is_err_and(|why| why.contains(words)), "{why:?}");
    }
}

/// [`one_row`] as it stood while it made THREE passes, each comparing the venue's WORD (is any row of the venue
/// listed, does one store no naming, which rows answer): copied verbatim, the oracle
/// [`one_row_in_one_pass_answers_what_its_three_passes_answered`] asks beside the one pass.
fn one_row_in_three_passes<'a>(
    rows: &'a [Instrument],
    venue: &str,
    name: &str,
    which: &'static str,
    answers: impl Fn(&str) -> bool,
) -> Result<&'a Instrument, String> {
    let mut listed = rows.iter().filter(|r| r.venue.word() == venue).peekable();
    if listed.peek().is_none() {
        return Err(RefusalCatalogSymbol::NoList {
            name: name.to_string(),
            venue: venue.to_string(),
            no_list: crate::no_kept_list_refusal(venue),
        }
        .to_string());
    }
    if rows.iter().any(|r| r.venue.word() == venue && r.naming.is_none()) {
        return Err(RefusalCatalogSymbol::NoNamesYet {
            name: name.to_string(),
            venue: venue.to_string(),
            predates: predates_symbol_names(venue),
        }
        .to_string());
    }
    let mut hits =
        listed.filter(|r| matches!(&r.naming, Some(InstrumentNaming::User(user)) if answers(user)));
    match (hits.next(), hits.next()) {
        (Some(row), None) => Ok(row),
        (None, _) => Err(RefusalCatalogSymbol::NoRow {
            name: name.to_string(),
            which,
            venue: venue.to_string(),
        }
        .to_string()),
        (Some(a), Some(b)) => Err(RefusalCatalogSymbol::TwoRows {
            name: name.to_string(),
            venue: venue.to_string(),
            first: a.raw_symbol.clone(),
            second: b.raw_symbol.clone(),
            which,
        }
        .to_string()),
    }
}

/// Kept rows in the own name shapes of the four brokers whose every order asks [`one_row`]: oanda's `EUR_USD`, fxcm's
/// `EUR/USD` and `USOil`, ctrader's `EURUSD` beside a suffixed `EURUSDm` (two rows on one name), and IG's epics, the
/// standard lot named by IG's own catalog beside the Mini of its pair.
fn broker_rows() -> Vec<Instrument> {
    use AssetClass::Fx;
    use ContractCfdUnderlying::{Commodity, Crypto, Index, Metal, Share};
    let mut standard = row("ig", "CS.D.EURUSD.CFD.IP", "EUR", "USD", Fx);
    standard.naming = Some(InstrumentNaming::User("EURUSD.CFD".into()));
    spelled(vec![
        row("oanda", "EUR_USD", "EUR", "USD", Fx),
        cfd("oanda", "XAU_USD", "XAU", "USD", Metal),
        cfd("oanda", "SPX500_USD", "SPX500", "USD", Index),
        row("fxcm", "EUR/USD", "EUR", "USD", Fx),
        cfd("fxcm", "USOil", "USOil", "USD", Commodity),
        cfd("fxcm", "NVDA.ext", "NVDA.ext", "USD", Share),
        cfd("fxcm", "BTC/USD", "BTC", "USD", Crypto),
        row("ctrader", "EURUSD", "EUR", "USD", Fx),
        row("ctrader", "EURUSDm", "EUR", "USD", Fx),
        cfd("ctrader", "US500", "US500", "USD", Index),
        row("ig", "CS.D.EURUSD.MINI.IP", "EUR", "USD", Fx),
        standard,
        cfd("ig", "IX.D.DAX.IFD.IP", "DE40", "EUR", Index),
    ])
}

/// Every refusal's rows in one list: three rows on one name (hyperliquid's `kPEPE`), two (okx's inverse and
/// USD-margined dated futures of one day), rows the grammar names not (an okx option beside a pair it names; IG's
/// only row), a stored name the grammar would not spell (its store name is another word), and a bybit list that
/// PREDATES names (its last row stores none) holding two rows on one name and one on another: so a pass that refused
/// first is asked where a later one would have refused too, or would have answered.
fn refused_rows() -> Vec<Instrument> {
    use AssetClass::{CryptoPerp as Perp, CryptoSpot as Spot};
    let dated =
        |raw: &str| future("okx", raw, "BTC", "USD", ContractFutureFamily::Crypto, (2026, 11, 27));
    let mut stored = row("oanda", "EUR_USD", "EUR", "USD", AssetClass::Fx);
    stored.naming = Some(InstrumentNaming::User("STORED:EURUSD".into()));
    let mut rows = spelled(vec![
        coin(row("hyperliquid", "kPEPE", "kPEPE", "USDC", Perp), "kPEPE"),
        coin(row("hyperliquid", "KPEPE", "KPEPE", "USDC", Perp), "KPEPE"),
        coin(row("hyperliquid", "Kpepe", "Kpepe", "USDC", Perp), "Kpepe"),
        dated("BTC-USD-261127"),
        dated("BTC-USD_UM-261127"),
        row("okx", "SOL-USD_UM-261113-70-C", "SOL", "USD", AssetClass::Option),
        row("okx", "SOL-USDT", "SOL", "USDT", Spot),
        cfd("ig", "IX.D.SPTRD.IFMM.IP", "", "USD", ContractCfdUnderlying::Index),
        stored,
        row("bybit", "BTCUSDT", "BTC", "USDT", Spot),
        row("bybit", "BTCUSDT-TWIN", "BTC", "USDT", Spot),
        row("bybit", "ETHUSDT", "ETH", "USDT", Spot),
    ]);
    rows.push(row("bybit", "BTCUSDT.P", "BTC", "USDT", Perp));
    rows
}

/// **[`one_row`] in one pass answers what its three passes answered, for every name**: the very row (by address) or
/// the same refusal, word for word. It names the instrument an order is SENT to, so each list this crate's tests
/// hold is asked whole: the table of every venue and class, the recorded kept lists (`tests/fixtures/instruments/`),
/// the four brokers' own name shapes ([`broker_rows`]) and every refusal's rows ([`refused_rows`], in both orders:
/// the row that stores no naming last, then first). On EVERY venue's exact word and on words no venue holds (another
/// case, a blank beside it: a venue is its EXACT word still), each list is asked every name a row of it has (its
/// user name as stored, in lower case with blanks around it, its store name, its own name and its wire name; on its
/// own venue and on every other) and names no row has, by the user name and by the store name.
#[test]
fn one_row_in_one_pass_answers_what_its_three_passes_answered() {
    let recorded = crate::recorded_kept_lists().into_iter().flat_map(|list| list.instruments);
    let backwards: Vec<Instrument> = refused_rows().into_iter().rev().collect();
    let lists = [
        ("the table", spelled(table().into_iter().map(|(r, _)| r).collect())),
        ("the recorded kept lists", recorded.collect()),
        ("the brokers' shapes", broker_rows()),
        ("the refusals' rows", refused_rows()),
        ("the refusals' rows backwards", backwards),
        ("no rows", Vec::new()),
    ];
    let venues = Venue::WORDS.into_iter().chain(["OANDA", " oanda", "nowhere", ""]);
    // How often the three passes answered a row, two rows, no row, a list that predates names, and no list.
    let mut answered = [0_usize; 5];
    for (list, rows) in &lists {
        let mut names: Vec<String> = ["", " ", "NOSUCH", "nosuch.p"].map(String::from).to_vec();
        for row in rows {
            names.extend([row.raw_symbol.clone(), wire_name_of_row(row)]);
            if let Ok(user) = user_name_of_row(row) {
                names.push(format!(" {} ", user.to_ascii_lowercase()));
                names.push(vike_paths::store_path::store_name_of_user_name(&user));
                names.push(user);
            }
        }
        for venue in venues.clone() {
            for name in &names {
                let was = [
                    one_row_in_three_passes(rows, venue, name, "user", |stored| {
                        stored.eq_ignore_ascii_case(name.trim())
                    }),
                    one_row_in_three_passes(rows, venue, name, "store", |stored| {
                        vike_paths::store_path::store_name_of_user_name(stored) == *name
                    }),
                ];
                let is = [
                    kept_row_of_user_name(rows, venue, name),
                    kept_row_of_store_name(rows, venue, name),
                ];
                for (was, is) in was.into_iter().zip(is) {
                    let answer = match &was {
                        Ok(_) => 0,
                        Err(why) if why.contains("names two") => 1,
                        Err(why) if why.contains("carries no row") => 2,
                        Err(why) if why.contains("predates symbol names") => 3,
                        Err(_) => 4,
                    };
                    answered[answer] += 1;
                    assert_eq!(
                        is.map(std::ptr::from_ref),
                        was.map(std::ptr::from_ref),
                        "{list}, on `{venue}`, the name `{name}`"
                    );
                }
            }
        }
    }
    assert!(answered.iter().all(|&asked| asked > 0), "every answer was asked: {answered:?}");
    // A venue is its EXACT word still: its list is not found under another case of the word.
    let brokers = broker_rows();
    assert_eq!(
        names_of_user_name(&brokers, "oanda", " eurusd ").map(|names| names.wire),
        Ok("EUR_USD".into())
    );
    let why = kept_row_of_user_name(&brokers, "OANDA", "EURUSD").expect_err("no venue's word");
    assert_eq!(
        why,
        format!("`EURUSD` names no OANDA instrument: {}", crate::no_kept_list_refusal("OANDA"))
    );
}

/// **Every lookup a run makes of a name answers over [`kept_rows_of_names`]' rows what it answers over the whole list**
/// (the owner's yes of 2026-12-29: the datahub hands a run those rows alone): a typed name by its user name in any
/// case and by its store name, the store name an answer gives, and the own-spelling hint of a refusal, for every
/// venue's names, store names, own spellings, a name in lower case with blanks, a name of nothing, and every name at
/// once; over a list holding two rows of one name, two rows of one store name, a row no grammar names and a venue that
/// predates stored names, and on a venue with no list. And a name is handed its own row, not its venue's list.
#[test]
fn the_rows_of_names_answer_every_lookup_of_them_as_the_whole_list_does() {
    let store_of = vike_paths::store_path::store_name_of_user_name;
    let mut rows = spelled(table().into_iter().map(|(r, _)| r).collect());
    rows.extend(broker_rows());
    let mut dex =
        coin(row("hyperliquid", "xyz:TSLA", "TSLA", "USDC", AssetClass::CryptoPerp), "xyz:TSLA");
    dex.naming = Some(InstrumentNaming::User("XYZ:TSLAUSDC.P".into()));
    let mut dashed = row("hyperliquid", "xyz-TSLA", "TSLA", "USDC", AssetClass::CryptoPerp);
    dashed.naming = Some(InstrumentNaming::User("XYZ-TSLAUSDC.P".into()));
    rows.extend(spelled(vec![
        coin(row("hyperliquid", "kPEPE", "kPEPE", "USDC", AssetClass::CryptoPerp), "kPEPE"),
        coin(row("hyperliquid", "KPEPE", "KPEPE", "USDC", AssetClass::CryptoPerp), "KPEPE"),
        dex,
        dashed,
    ]));
    let mut unnamed = row("okx", "BTC-USD-UNNAMED", "BTC", "USD", AssetClass::CryptoPerp);
    unnamed.naming = Some(InstrumentNaming::Unnamed("no name for it".into()));
    rows.push(unnamed);
    rows.extend(spelled(vec![row("aster", "ETHUSDT.P", "ETH", "USDT", AssetClass::CryptoPerp)]));
    let mut old = row("aster", "BTCUSDT.P", "BTC", "USDT", AssetClass::CryptoPerp);
    old.naming = None;
    rows.push(old);

    let mut names: Vec<String> = vec!["NOTHING".into(), " nothing ".into()];
    for row in &rows {
        names.push(row.raw_symbol.clone());
        if let Ok(user) = user_name_of_row(row) {
            names.push(format!(" {} ", user.to_ascii_lowercase()));
            names.push(store_of(&user));
            names.push(user);
        }
    }
    let raw = |found: Result<&Instrument, String>| found.map(|row| row.raw_symbol.clone());
    // What a run looks up of `name` on `venue` over `list` (`vike_backtest`'s `store_name_in`, then its readers).
    let lookups = |list: &[Instrument], venue: &str, name: &str| {
        let by_user = raw(kept_row_of_user_name(list, venue, name));
        let by_store = raw(kept_row_of_store_name(list, venue, name.trim()));
        let answered = kept_row_of_user_name(list, venue, name)
            .or_else(|_| kept_row_of_store_name(list, venue, name.trim()))
            .ok()
            .and_then(|row| user_name_of_row(row).ok())
            .map(|user| raw(kept_row_of_store_name(list, venue, &store_of(&user))));
        let own = list
            .iter()
            .find(|r| r.venue.word() == venue && r.raw_symbol == name.trim())
            .map(|row| (row.raw_symbol.clone(), user_name_of_row(row)));
        (by_user, by_store, answered, own)
    };
    let mut venues: Vec<&str> = rows.iter().map(|r| r.venue.word()).collect();
    venues.sort_unstable();
    venues.dedup();
    venues.push(Venue::Sim.word());
    venues.push("nowhere");
    for venue in venues {
        let every: Vec<Instrument> =
            kept_rows_of_names(&rows, venue, &names).into_iter().cloned().collect();
        for name in &names {
            let one: Vec<Instrument> = kept_rows_of_names(&rows, venue, std::slice::from_ref(name))
                .into_iter()
                .cloned()
                .collect();
            let whole = lookups(&rows, venue, name);
            assert_eq!(lookups(&one, venue, name), whole, "`{name}` on {venue}, asked alone");
            assert_eq!(
                lookups(&every, venue, name),
                whole,
                "`{name}` on {venue}, asked with the rest"
            );
        }
    }
    let one = kept_rows_of_names(&rows, "binance", &["btcusdt.p".to_string()]);
    let held: Vec<&str> = one.iter().map(|row| row.raw_symbol.as_str()).collect();
    assert_eq!(held, ["BTCUSDT.P"], "a name is handed its row alone");
}
