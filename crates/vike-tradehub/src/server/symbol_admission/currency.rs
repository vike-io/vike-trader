//! The account's currency: whether a quote in another one converts, the lease's anchor and the pair an engine is mounted on for it.

use super::money_model::{ibkr_engine_money, ibkr_forex};
use super::*;

#[cfg(doc)]
use super::plan::engine_words;

/// **Why this account may NOT hold a symbol quoted in a currency other than its own, or `None`** (decision
/// 0183, phase 1): the venue must have a rate source (its `vike_venues::venue_currency` row's `quote_conversion`;
/// the engine's assembly reads the same row) and the account must be on its practice tier with an account-wide
/// exposure ceiling armed (`vike_tradehub_core::quote_conversion_tier_refusal`, the half the assembly reads too). The
/// tier gate IS the switch: there is no setting and no environment variable beside it. The sentence lists the
/// rate-source venues in the table's order.
pub(crate) fn quote_conversion_refusal(
    venue: &str,
    tier: Option<AccountTier>,
    account_ceiling_armed: bool,
) -> Option<String> {
    if venue_currency_for(venue).quote_conversion == VenueQuoteConversion::None {
        let converting: Vec<&str> = VENUE_CURRENCY
            .iter()
            .filter(|row| row.quote_conversion != VenueQuoteConversion::None)
            .map(|row| row.venue)
            .collect();
        return Some(format!(
            "this node converts a quote currency for the practice accounts of {} only, and {venue} \
             has no rate source: only instruments quoted in the account's own currency are admitted",
            converting.join(", ")
        ));
    }
    vike_tradehub_core::quote_conversion_tier_refusal(tier, account_ceiling_armed)
}

/// **Whether a lease of `venue` at `tier` asks the gatewayhub to convert** (`TradeLease::convert_quotes`):
/// the venue and tier the rule names (the ceiling half is judged where the facts land), and for ibkr only when
/// the account has an exposure ceiling armed (`ceiling`: the opt-in, so an account that never converts takes the
/// old plain path and costs what it always cost), the venue STATED the account's currency and the engine's
/// mounted contract counts money in it ([`unanchorable_mount`]). An ibkr gatewayhub answers every stock of a
/// converting lease against the account's base currency, so a lease whose ledger cannot be anchored to it asks
/// the old way, which fences stocks to the mounted contract's own currency and changes nothing for an account
/// that never converted. ig takes the same gate for the same reason: a converting ig lease costs the venue a
/// login, `GET /accounts` and one to three market reads per epic it is asked about, and the node refuses every
/// such answer for an account whose currency it was not told or whose ceiling is not armed, so the work is
/// asked for only when it can be used. oanda is unchanged: its rate is the venue's own statement, free of any
/// budget. Which venues' currency read is budgeted is their row's `currency_read` (`vike_venues::venue_currency`).
pub(crate) fn quote_lease_converts(
    venue: &str,
    tier: AccountTier,
    anchored: bool,
    ceiling: bool,
) -> bool {
    quote_conversion_refusal(venue, Some(tier), true).is_none()
        && (venue_currency_for(venue).currency_read == VenueCurrencyRead::Free
            || (anchored && ceiling))
}

/// **Whether the start of a lease of `venue` at `tier` asks the gatewayhub to READ the account's currency**
/// (`AdapterStart::read_account_currency`): only for a venue whose statement of the currency costs the venue a budget
/// (its row's `currency_read` is `Budgeted`: ibkr, a dial of the data lane, rationed by the hour; ig, a login and a read
/// of the account allowance), and only for an account the node will convert for (the rule's venue and tier, with an
/// exposure ceiling armed). An ibkr or ig account without a ceiling reads nothing at its start, as before the
/// conversion existed.
pub(crate) fn quote_lease_reads_currency(venue: &str, tier: AccountTier, ceiling: bool) -> bool {
    venue_currency_for(venue).currency_read == VenueCurrencyRead::Budgeted
        && account_converts(venue, tier, ceiling)
}

/// **Whether the account converts a quote currency TODAY**: the venue and tier the rule names, with an exposure
/// ceiling armed (the opt-in). The one question behind both the budgeted read of the currency
/// ([`quote_lease_reads_currency`]) and the journal's fallback anchor ([`anchor_with_journal`]).
pub(crate) fn account_converts(venue: &str, tier: AccountTier, ceiling: bool) -> bool {
    ceiling && quote_conversion_refusal(venue, Some(tier), true).is_none()
}

/// **The currency a lease is anchored to when the gatewayhub could not state one at its start**, or the one it
/// stated. `stated` is the gatewayhub's word; `journaled` is the currency the previous run's ledger was anchored
/// to for this account (the fx table of the engine snapshot the journal restores: present exactly when the engine
/// held a symbol quoted in another currency); `converts` is [`account_converts`]. A stated currency always wins.
///
/// THE RULE for the journal's (every converting venue: ibkr, ctrader, dukascopy, ig, oanda, fxcm). It is used only
/// when (1) the account converts today, so a re-pointed account that no longer does is never anchored from the
/// past; and (2) the venue stated none; the assembly's mount fence then judges it like a stated one too
/// (`unanchorable_mount` of the engine and of the door).
/// WHY it is used at all: the restored engine's rates are expressed in it, and the core restores a default
/// account's journaled engine only when its ledger label equals the journaled one (a snapshot with no route key is
/// matched on `quote_asset`), so an engine assembled unanchored after one missed read at a restart would be skipped,
/// flat while the venue holds the position.
/// WHAT bounds a stale one (the owner re-points the account to another currency): a venue whose rates state the
/// ledger they are expressed in (ibkr's, `SymbolPropertiesWire::account_currency`) has every rate checked against the anchor
/// by the door; for a venue whose rates do not, the anchor is UNCONFIRMED (`TradeLeaseRegistry::anchor_unconfirmed`) and the
/// door admits no symbol quoted in another currency on it, until the account is started again and states its own.
pub(crate) fn anchor_with_journal(
    converts: bool,
    stated: Option<String>,
    journaled: Option<&str>,
) -> Option<String> {
    if stated.is_some() || !converts {
        return stated;
    }
    journaled.and_then(vike_model::currency_code)
}

/// **The currency a lease is anchored to, and whether it is only ASSUMED**: the VENUE's word, else the JOURNAL's
/// ([`anchor_with_journal`], under its fences), else [`vike_model::DEFAULT_CURRENCY`] (owner ruling 2026-10-19, repeated:
/// "the account currency is what the venue API states; if the API does not state it, or the read fails: USD. Never
/// refuse because a currency is unknown"). `stated_assumed` is the lane's own flag on `stated` (the gatewayhub
/// fills in USD itself when a venue is silent, fxcm's and now every converting venue's, and says so): that is the
/// venue's SILENCE, so it ranks below the journal and travels flagged when nothing outranks it. The default is
/// applied only to an account that converts today (`converts`, [`account_converts`]): a `live` or `paper` account,
/// an account with no exposure ceiling and a venue with no rate source are left as they were, so nothing opens
/// there. A blank statement is no statement. The assembly's mount fence then judges a defaulted currency like a
/// stated one (`unanchorable_mount`). A journal that names a money other than USD is evidence the account is not
/// a dollar one, so it is the anchor and nothing is defaulted over it (ig's journaled pound or euro included: ig
/// no longer refuses a non-USD account, it converts for it like every other venue). A journal that names the
/// DEFAULT while the venue says nothing only records the previous run's assumption, so it is returned ASSUMED too
/// (it trades like the first run).
pub(crate) fn anchor_with_journal_or_usd(
    converts: bool,
    stated: Option<String>,
    stated_assumed: bool,
    journaled: Option<&str>,
) -> Option<(String, bool)> {
    let stated = stated.filter(|currency| !currency.trim().is_empty());
    if !converts {
        return stated.map(|currency| (currency, stated_assumed));
    }
    // The venue's OWN word. A lane's assumption (`stated_assumed`) is the venue's SILENCE that the gatewayhub filled
    // in: it ranks below the journal (venue > journal > USD assumed, whoever assumed it).
    let venue_word = stated.clone().filter(|_| !stated_assumed);
    let venue_silent = venue_word.is_none();
    match anchor_with_journal(true, venue_word, journaled) {
        // A journal that names the DEFAULT while the venue says nothing only records the previous run's
        // assumption (the fx table carries the ledger currency exactly when that run held a foreign-quoted
        // symbol): it is the same assumed USD with the same rights and the same warning, not an "unconfirmed"
        // journal anchor that would lock the default out of every run after the first.
        Some(currency) => {
            let recorded_assumption =
                venue_silent && vike_model::same_currency(&currency, vike_model::DEFAULT_CURRENCY);
            Some((currency, recorded_assumption))
        }
        None => Some((stated.unwrap_or_else(|| vike_model::DEFAULT_CURRENCY.to_string()), true)),
    }
}

/// **Whether the anchor of a lease is UNCONFIRMED**: nothing the venue said stands behind it, and no rate of the
/// venue states its ledger to check it against, so the door admits no symbol quoted in another currency on it. That
/// is the JOURNAL's anchor (the previous run's ledger, used because the read missed at this start: the owner may
/// have re-pointed the account since) for a venue whose rates do not state their ledger (its row's
/// `rate_ledger_stamp` is `Optional`, `vike_venues::venue_currency`: ibkr's gatewayhub stamps every rate and an unstamped
/// one is refused, while oanda's, ctrader's and fxcm's stamp theirs and an older gatewayhub's unstamped answer is still
/// admitted). The venue's own word is confirmed; so is an ASSUMED currency (the owner's ruling of 2026-10-19,
/// repeated: the USD default must TRADE, inside the conversion's own gates, as FXCM's assumed USD does), whose
/// assumption is flagged and warned instead. `venue_stated`: the venue itself named the currency (a lane's own
/// assumption does not count); `assumed`: the bind flags it assumed.
pub(crate) fn anchor_is_unconfirmed(
    venue: &str,
    anchored: bool,
    assumed: bool,
    venue_stated: bool,
) -> bool {
    anchored
        && !venue_stated
        && !assumed
        && venue_currency_for(venue).rate_ledger_stamp == VenueRateLedgerStamp::Optional
}

/// **Whether `money` is a currency the venue may quote in a MINOR unit** (IBKR: London in pence, Tel Aviv in agorot,
/// Johannesburg in cents): a major a contract carries such a listing under (`GBP` for a pence-priced LSE stock, `ILS`,
/// `ZAR`) or the minor code itself (`GBX`, `ILA`, `ZAC`/`ZAc`), read off the row's `minor_units`. The gatewayhub refuses
/// a RATE for the three major units (`vike_ibkr::account::quote_rate`'s `minor_unit_refusal`); here they refuse an
/// ANCHOR.
fn quotes_in_a_minor_unit(minor_units: &[vike_model::MinorUnit], money: &str) -> bool {
    minor_units.iter().any(|unit| {
        vike_model::same_currency(unit.major, money) || vike_model::same_currency(unit.minor, money)
    })
}

/// **Why the engine mounted on `mounted` cannot have its ledger anchored to `currency`, the currency the venue
/// states for the account, or `None`.** Only a venue whose engine counts money in the currency of its MOUNTED contract
/// has a rule of its own (its `vike_venues::venue_currency` row's `engine_money`: ibkr, the cash row its balance seed
/// reads, `ibkr_engine_money`), so a base currency that is another one would label that cash, and value the mounted
/// stock, in a currency it is not in; and a mounted forex pair is a CASH position, whose profit this margin engine does
/// not book (`FOREX_REFUSAL` of the bridge); and a mount whose money is a currency the venue may quote in its minor
/// unit ([`quotes_in_a_minor_unit`]) is not anchored either. Every other venue is judged by the ENGINE's own fence
/// (`vike_tradehub_core::unanchorable_mount`: a mount quoted in another money than `currency`, or whose name says none,
/// is not a `currency` ledger; a venue with no rate source is not judged): ONE decision, so the door never anchors a
/// lease, nor asks a budgeted venue for a rate, on a currency the engine's assembly then declines to be told.
pub(crate) fn unanchorable_mount(venue: &str, mounted: &str, currency: &str) -> Option<String> {
    let row = venue_currency_for(venue);
    if row.engine_money != VenueEngineMoney::MountedContract {
        return vike_tradehub_core::unanchorable_mount(venue, mounted, currency);
    }
    // shortcut: the MountedContract helpers (`ibkr_forex`, `ibkr_engine_money`) read IBKR's kept rows by name; a second
    // MountedContract venue generalises them.
    let rows = door_kept_rows(venue).unwrap_or_default();
    if ibkr_forex(&rows, mounted) {
        return Some(format!(
            "the engine is mounted on the forex pair `{mounted}`, a CASH position whose cash the engine's \
             one-currency balance does not follow (a pair is admitted into an engine mounted on a stock, \
             never mounted), so its ledger is not anchored to the account's currency"
        ));
    }
    match ibkr_engine_money(&rows, mounted) {
        // Whether IBKR prices this mount in pounds or in pence is not measured: anchoring the ledger to the
        // currency would book a pence price as pounds, 100 times too high.
        Some(money) if quotes_in_a_minor_unit(row.minor_units, money) => Some(format!(
            "the engine is mounted on `{mounted}`, which counts its money in {money}, a currency IBKR may \
             quote in its MINOR unit (pence, agorot, cents), and which listings it does so for is not \
             measured: its prices could be booked 100 times too high, so the ledger is not anchored to {currency}"
        )),
        Some(money) if vike_model::same_currency(money, currency) => None,
        Some(money) => Some(format!(
            "the engine is mounted on `{mounted}`, which counts its money in {money}, and the account's \
             base currency is {currency}: the balance the engine reads is the {money} cash, so the ledger is \
             not anchored to {currency}. Mount a {currency} contract to trade other currencies"
        )),
        None => Some(format!(
            "the engine is mounted on `{mounted}`, whose kept row states no currency (or no ibkr kept list holds \
             it), so its ledger is not anchored to the account's currency ({currency})"
        )),
    }
}

/// **The pair a venue's engine is mounted on INSTEAD of `symbol`, so that its ledger can be anchored to `currency`**
/// (the currency the VENUE states for the account), or `None` to keep `symbol`. `pair` is the account's own row: its
/// `currency_symbol` fact (`vike_secrets::AccountFact::CurrencySymbol`; owner, 2026-11-13: what used to be the
/// per-venue `CURRENCY_MOUNTS` table is the account's row), which the caller hands over only for a start on the
/// symbol that same row STATES (a mount somebody chose is their word, and a labelled account's mount is its
/// strategy's).
///
/// The mount fence ([`unanchorable_mount`]) declines a ledger the mounted symbol's money is not, which left FXCM's
/// demo account (GBP, measured 2026-10-20) with an unanchored ledger on `EURUSD`: its balance held back and every
/// foreign-quoted pair refused. An engine is mounted where its venue session was STARTED, and the currency is read by
/// that start, so `VenueBackendGateway::start_adapter` starts the session again on the pair this returns and reports
/// it in `AdapterBind::mount_symbol` (`moved_mount` is its one caller). fxcm's pound account states `EURGBP`: a
/// regular pair quoted in pounds, so its ledger books the mount at par in the account's own money, and the dollar
/// pairs convert at GBPUSD.
///
/// The rule is deliberately narrow, so that every start it does not name is byte-identical to the one before it: the
/// mounted symbol must NOT already carry the ledger (a USD account stays on `EURUSD`), and the stated pair must. An
/// unstated currency never reaches it (the node assumes USD), and an account that states no pair, or one that does not
/// count in the venue's currency, keeps today's behaviour: unanchored ledger, balance held, foreign-quoted pairs
/// refused.
pub(crate) fn currency_mount(
    venue: &str,
    symbol: &str,
    currency: &str,
    pair: Option<&str>,
) -> Option<String> {
    let pair = pair?;
    unanchorable_mount(venue, symbol, currency)?;
    unanchorable_mount(venue, pair, currency).is_none().then(|| pair.to_string())
}

/// **Why a symbol quoted in a currency other than the account's cannot be admitted, or `None`** (decision
/// 0183, phase 1). An admission that names no currency is quoted in the account's own (the daemon's fence
/// guarantees it) and must carry no rate either. One that names a currency is admitted only with a usable
/// rate (finite, positive, stamped: the engine refuses anything else, and so does the door, first, in
/// words), and only for an account that converts at all: OANDA's practice account with an account-wide
/// exposure ceiling armed ([`quote_conversion_refusal`], whose tier half the engine's assembly reads too).
/// Freshness is the facts source's to judge against its clock (`TradeLeaseRegistry`); the engine judges it again
/// against its own. `head` is [`engine_words`]'s.
pub(super) fn quote_refusal(
    engine: &VenueBlock,
    admission: &SymbolAdmission,
    source: &dyn SymbolAdmitter,
    key: AccountRef,
    head: &str,
) -> Option<RefusalTradehubSymbol> {
    let symbol = admission.symbol.clone();
    let Some(currency) = admission.quote_currency.map(|c| c.word().to_string()) else {
        return (admission.quote_rate.is_some() || admission.rate_as_of_ms.is_some()).then(|| {
            RefusalTradehubSymbol::RateWithoutCurrency {
                engine: head.to_string(),
                venue: key.venue,
                symbol,
            }
        });
    };
    let usable = admission.quote_rate.is_some_and(|rate| rate.is_finite() && rate > 0.0)
        && admission.rate_as_of_ms.is_some();
    if !usable {
        return Some(RefusalTradehubSymbol::NoUsableRate {
            engine: head.to_string(),
            symbol,
            currency,
        });
    }
    let ceiling = source.exposure_cap_armed(key);
    quote_conversion_refusal(key.venue.word(), engine.tier, ceiling).map(|why| {
        RefusalTradehubSymbol::NoConversion { engine: head.to_string(), symbol, currency, why }
    })
}

/// Why an ibkr stock of another currency than the engine's money is not admitted because the facts carry no
/// conversion into it, or `None`. A stock in the engine's own currency needs none. An absent currency is never
/// read as the engine's: the facts must NAME the stock's currency as the one they convert. `head` is
/// [`engine_words`]'s.
pub(super) fn stock_conversion_missing(
    rows: &[Instrument],
    engine: &VenueBlock,
    admission: &SymbolAdmission,
    head: &str,
) -> Option<RefusalTradehubSymbol> {
    let money = ibkr_engine_money(rows, &engine.symbol)?;
    let stock = ibkr_engine_money(rows, &admission.symbol)?;
    if vike_model::same_currency(money, stock) {
        return None;
    }
    let converts =
        admission.quote_currency.is_some_and(|c| vike_model::same_currency(c.word(), stock))
            && admission.quote_rate.is_some();
    (!converts).then(|| RefusalTradehubSymbol::StockConversionMissing {
        engine: head.to_string(),
        symbol: admission.symbol.clone(),
        stock: stock.to_string(),
        money: money.to_string(),
    })
}
