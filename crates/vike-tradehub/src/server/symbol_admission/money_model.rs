//! A symbol's money, money model, settle coin and contract kind, read off the kept rows.

use super::*;

#[cfg(doc)]
use super::plan::engine_words;

/// The kept row of the user name `symbol` on `venue` among `rows` (`vike_catalog::kept_row_of_user_name`), `None` for
/// none or two: what states a symbol's class, money and settle coin at this door, never its name (decision 0290).
pub(super) fn row_of<'a>(
    rows: &'a [Instrument],
    venue: &str,
    symbol: &str,
) -> Option<&'a Instrument> {
    vike_catalog::kept_row_of_user_name(rows, venue, symbol).ok()
}

/// A kept fiat quote (`vike_catalog::kept_fiat_quote`) as this door compares and prints it: the code, a minor
/// unit's own code (`GBX`), `None` when the money is not known, which equals no money.
pub(super) fn money_word(quote: vike_model::FiatQuote) -> Option<&'static str> {
    match quote {
        vike_model::FiatQuote::Code(code) => Some(code),
        vike_model::FiatQuote::Minor(unit) => Some(unit.minor),
        vike_model::FiatQuote::Unknown => None,
    }
}

/// The money a pair engine (dukascopy, fxcm) counts in, or a pair is quoted in, for a currency pair or a CFD on a
/// currency or metal pair (`EURUSD` is USD, `XAUUSD` USD): its kept row's fiat quote as the engine reads it
/// (`vike_catalog::kept_fiat_quote`; [`money_word`] says it). `None` for any other row or none, which this door's
/// pair gate does not judge.
pub(super) fn pair_money(
    rows: &[Instrument],
    venue: &str,
    symbol: &str,
) -> Option<vike_model::FiatQuote> {
    let row = row_of(rows, venue, symbol)?;
    let pair = match &row.contract {
        Contract::Fx(_) => true,
        Contract::Cfd(cfd) => {
            matches!(cfd.underlying_kind, ContractCfdUnderlying::Fx | ContractCfdUnderlying::Metal)
        }
        _ => false,
    };
    if !pair {
        return None;
    }
    vike_catalog::kept_fiat_quote(venue, symbol, Some(row))
}

/// The currency an IBKR engine counts its money in, or a contract is quoted in: the fiat quote its kept row states
/// (decision 0290's O-10: the operator's row holds the exchange and the currency the user name no longer carries;
/// `vike_catalog::kept_fiat_quote`, [`money_word`]), which for the mounted contract is the cash row its balance
/// seed reads (`crates/bridges/vike-ibkr/src/reconcile/socket.rs`'s `parse_socket_balance`). `None` when no row states
/// one.
pub(super) fn ibkr_engine_money(rows: &[Instrument], symbol: &str) -> Option<&'static str> {
    vike_catalog::kept_fiat_quote("ibkr", symbol, row_of(rows, "ibkr", symbol)).and_then(money_word)
}

/// Whether an IBKR symbol's kept row is a forex pair: a CASH position, not a stock (decision 0183).
pub(super) fn ibkr_forex(rows: &[Instrument], symbol: &str) -> bool {
    row_of(rows, "ibkr", symbol).is_some_and(|row| row.asset_class() == AssetClass::Fx)
}

/// Whether the deribit engine symbol `symbol` is a PERPETUAL or a DATED future (not an option, a spot pair or a
/// combo), by its kept row's class: the door and the adapter read the row.
fn deribit_mount_is_a_future(rows: &[Instrument], symbol: &str) -> bool {
    row_of(rows, "deribit", symbol).is_some_and(|row| {
        matches!(row.asset_class(), AssetClass::CryptoPerp | AssetClass::CryptoFuture)
    })
}

/// Why a deribit engine cannot hold the instrument `admission` describes, or `None`. An engine counts
/// money ONE way (decision 0170 and `docs/ops/deribit-any-symbol-plan.md`): an instrument whose amount is
/// US dollars (inverse) and one whose amount is the base coin (linear) are valued, margined and settled
/// differently, and the engine's ledger is one currency on one balance mode (decision 0233 says what
/// holding both would take). So the instruments an engine may add are the ones of ITS kind, and an engine
/// mounted on anything but a perpetual or a dated future (an option) adds none. The adapter checks the
/// same rule again, and a linear instrument's settlement currency as well, which the door cannot see. `head` is
/// [`engine_words`]'s.
pub(super) fn money_model_refusal(
    rows: &[Instrument],
    engine: &VenueBlock,
    admission: &SymbolAdmission,
    head: &str,
) -> Option<RefusalTradehubSymbol> {
    if !deribit_mount_is_a_future(rows, &engine.symbol) {
        return Some(RefusalTradehubSymbol::DeribitMountNotAFuture {
            engine: head.to_string(),
            mounted: engine.symbol.clone(),
        });
    }
    use vike_model::NotionalKind::{Inverse, Linear};
    let mounted = engine.contract_value_of(&engine.symbol).kind;
    let theirs = admission.contract_value.unwrap_or_default().kind;
    // An inverse contract of another COIN is [`settle_coin_refusal`]'s, the rule every venue shares.
    let word = |k| match k {
        Inverse => "INVERSE (its amount counts US dollars)",
        Linear => "LINEAR (its amount counts the base coin)",
    };
    (mounted != theirs).then(|| RefusalTradehubSymbol::DeribitMoneyModel {
        engine: head.to_string(),
        symbol: admission.symbol.clone(),
        theirs: word(theirs),
        mounted: engine.symbol.clone(),
        ours: word(mounted),
        kind: theirs.word(),
    })
}

/// **ONE SETTLE COIN per engine** (decision 0258, item 7; the owner's ruling of 2026-11-22 includes LINEAR engines),
/// for every venue: an engine keeps its books in its mounted contract's settle coin, and the venue keeps one wallet per
/// coin, so a contract of the same kind that settles in ANOTHER coin is refused, naming both contracts and both coins
/// (`BTCUSDC.P` into an engine mounted on `BTCUSDT.P`, `ETHUSD.P` into one on `BTCUSD.P`). The rule is
/// `vike_model::MoneyModel::admits`, both models read off the KEPT rows (`MoneyModel::of_contract`: a user name such as
/// `BTCUSD.P` states no coin on deribit, binance or okx, decision 0290). `None` when either row is missing or names no
/// settle coin (a spot pair), when the kinds differ (the kind fence below judges that, on the engine's own grid), or
/// when the coins agree. The bridges hold it again (deribit's adapter, binance's and bybit's `coin_fence`). `head` is
/// [`engine_words`]'s.
pub(super) fn settle_coin_refusal(
    rows: &[Instrument],
    venue: &str,
    engine: &VenueBlock,
    admission: &SymbolAdmission,
    head: &str,
) -> Option<RefusalTradehubSymbol> {
    let model =
        |symbol: &str| vike_model::MoneyModel::of_contract(&row_of(rows, venue, symbol)?.contract);
    let (ours, other) = (model(&engine.symbol)?, model(&admission.symbol)?);
    (ours.admits(&other) == Err(vike_model::MoneyModelRefusal::SettleCoin)).then(|| {
        RefusalTradehubSymbol::SettleCoin {
            engine: head.to_string(),
            symbol: admission.symbol.clone(),
            other: other.settle.word().to_string(),
            mounted: engine.symbol.clone(),
            ours: ours.settle.word().to_string(),
        }
    })
}

/// Why `engine` cannot hold the symbol `admission` describes because its contract KIND is not the engine's, or
/// `None` (decision 0233, item 5, for every venue; bybit's coin-margined contracts are what reached it, decision 0231).
///
/// `vike_execution::Account::kind_is_unknown_for` DROPS a fill (and says so at `error!`) on a symbol with no row in the
/// contract-value grid once the account trades any INVERSE symbol, and the grid lists only values that differ from
/// the default linear one. So an inverse symbol admitted into a linear engine makes EVERY linear symbol of the
/// engine unknown, its mounted one included, and a linear symbol admitted into an inverse engine is unknown from
/// the first fill: the venue fills, the node books nothing. Keeping both kinds in one engine changes that per-fill
/// call (a the latency box latency A/B is owed), so the door refuses the symbol instead, on the cold path.
///
/// The engine's kind is its MOUNTED symbol's (absent from the grid is linear); a symbol's is the facts' (none is
/// linear), so a spot pair, a dated linear future and a multiplier contract are all linear. A symbol the engine
/// already trades never gets here (`already_trading`), so a restored admission is not judged again. `head` is
/// [`engine_words`]'s.
pub(super) fn contract_kind_refusal(
    engine: &VenueBlock,
    admission: &SymbolAdmission,
    head: &str,
) -> Option<RefusalTradehubSymbol> {
    use vike_model::NotionalKind::{Inverse, Linear};
    let mounted = engine.contract_value_of(&engine.symbol).kind;
    let theirs = admission.contract_value.unwrap_or_default().kind;
    if mounted == theirs {
        return None;
    }
    let word = |k| match k {
        Inverse => "INVERSE (a coin-margined contract: its amount counts US dollars)",
        Linear => "LINEAR (its amount counts the base coin)",
    };
    let (kind, drops) = match theirs {
        Inverse => (
            "an inverse",
            format!(
                "the fills of every linear symbol it trades, its mounted `{}` included",
                engine.symbol
            ),
        ),
        Linear => ("a linear", format!("the fills of `{}`", admission.symbol)),
    };
    Some(RefusalTradehubSymbol::ContractKind {
        engine: head.to_string(),
        symbol: admission.symbol.clone(),
        theirs: word(theirs),
        venue: engine.route_key.venue,
        mounted: engine.symbol.clone(),
        ours: word(mounted),
        drops,
        kind,
    })
}
