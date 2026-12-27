//! The `[account]` section: `ProfileAccount`, the facts of the account a run trades (its initial capital, its ledger
//! currency and conversion pairs, its margin mode, the contract multipliers, the settlement cadence).

use std::collections::BTreeMap;

use serde::Deserialize;

use super::ProfileBacktest;
use crate::HarnessError;
use crate::run::data_plan::DataPlanConversion;
use crate::run::refusals::RefusalBacktestProfile;

/// `[account]`: the simulated account's own facts, handed to the sim broker.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "profile-schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct ProfileAccount {
    /// The account's starting capital, in [`Self::account_currency`].
    pub initial_capital: f64,
    /// The currency `account.initial_capital` and every other money value of this profile (a `per_order`
    /// commission, the risk ceilings) are WRITTEN in, and the report is READ in: a fiat
    /// code such as JPY, in any case. Absent (the default) = the dollar, which is what every
    /// profile written before this key was, byte-identical.
    ///
    /// ⚠ **It converts NOTHING.** The simulator books `price * qty` in whatever unit the series is
    /// quoted in and holds no conversion rate (decision 0183 item 13), so the only ledgers it can
    /// book exactly are the symbols' own quote currency: USDJPY (and EURJPY, GBPJPY, …) on
    /// `"JPY"`, EURGBP on `"GBP"`. [`crate::run::refuse_foreign_quoted_symbols`] therefore
    /// refuses a run in which any symbol is not quoted in THIS currency (a dollar-quoted one on a
    /// yen ledger included, and a name that states no fiat quote on any ledger but the dollar),
    /// naming the offenders; a run that mixes quote currencies needs a rate series and stays refused.
    ///
    /// It is explicit on purpose. Reading it off the symbols would silently re-read an existing
    /// `initial_capital = 10000` as ten thousand yen. It reaches the report as the realism stamp's
    /// `account.account_currency`, and a table prints it only when it is not the dollar.
    #[serde(default)]
    pub account_currency: Option<String>,
    /// The CONVERSION PAIR of each quote currency that is not the ledger's (decision 0243 phase 2):
    /// `QUOTE = "<series>"`, the series in the input grammar (`VENUE:SYMBOL:INTERVAL`, or
    /// `LANE:VENUE:SYMBOL:INTERVAL` for a lane such as a CSV import's `user-<label>`; one part,
    /// `INTERVAL`, is the run's own symbol): `JPY = "dukascopy:USDJPY:1h"`,
    /// `USDT = "user-coinbase:user:USDT-USD:1d"`. The pair's SYMBOL says which way its price
    /// points against [`Self::account_currency`]: `QUOTE`+`LEDGER` as it stands, `LEDGER`+`QUOTE` inverted
    /// (`vike_model::AccountPerQuoteLeg::of_pair_name`). Refused at load: a key that is no currency
    /// code, the ledger itself or a currency named twice, a series the grammar does not read, and a
    /// symbol that names neither way round (`resolve_conversions`).
    ///
    /// A FIAT quote currency with no row is booked through the pair the run picks on its symbol's own
    /// venue, or refused naming it (decision 0243's amendment of 2026-12-21,
    /// `crate::run::data_plan::load_conversions`); any other as the ledger's own unit, a USDT one on the
    /// dollar ledger included (one USDT one dollar, no rate read: decision 0243's amendment of 2026-12-27). A row always wins, and absent (the default) is every profile
    /// written before this table, byte-identical where no foreign fiat quote is traded. Each row is a planned
    /// series of its own (`data.explain` lists it as a `conversion` row), read before any price; a
    /// series the store does not hold, or holds with a hole inside the window, refuses the run by name
    /// (`crate::run::data_plan::load_conversions`).
    #[serde(default)]
    pub conversion: BTreeMap<String, String>,
    /// The ACCOUNT's margin mode, written `"Cash"`, `"Cross"` or `"Isolated"` (`vike_model::MarginMode`'s one
    /// spelling), read once by the profile's parse.
    /// `"Cash"` is a SPOT account: every symbol the run trades takes the live engine's spot rule
    /// (`vike_simulator::StrategyEngineConfig::cash_symbols`), so a sell past the long less the sells already out
    /// is refused in its words ("a spot account cannot sell more than it holds…") and lands in the
    /// result's `dropped`. `"Cross"` WRITTEN OUT is a margin account for every symbol (a sell past
    /// the long opens a short), what every profile written before the spot rule ran. ABSENT reads
    /// the rule off each series' venue and name (the spot rule, owner 2026-11-11: one spot law in live,
    /// paper and backtest): a spot pair takes it, and so does every symbol of a venue that books only
    /// cash (polymarket's outcome tokens); a derivative does not ([`super::cash_symbols`]).
    /// `"Isolated"` is a mode the roster lists and the load REFUSES (vike does not run isolated margin yet: not
    /// a value to write); any other word, the old lower-case `"cash"` and `"cross"` included, is refused by name
    /// before the typed read, as `profile.engine.margin_mode.unknown`.
    #[serde(default)]
    pub margin_mode: Option<vike_model::MarginMode>,
    /// Contract multiplier applied to every symbol without its own row in
    /// [`Self::multipliers`]. ⚠ Defaults to `1.0`, matching `StrategyEngineConfig::default()` — a bare
    /// `#[serde(default)]` would give `0.0` and zero every position's notional.
    #[cfg_attr(
        feature = "profile-schema",
        schemars(extend("x-default-function" = "default_multiplier"))
    )]
    #[serde(default = "default_multiplier")]
    pub multiplier: f64,
    /// Per-symbol contract multipliers, e.g. `ES = 50.0`. A `BTreeMap` rather than a `HashMap`
    /// because the engine takes an ordered `Vec` and a run must not depend on hash order.
    #[serde(default)]
    pub multipliers: BTreeMap<String, f64>,
    /// Variation-settlement cadence in milliseconds — how often open-position profit is realised
    /// into cash instead of accruing. `None` (the default) never settles, which is what every
    /// profile did before this key.
    #[serde(default)]
    pub settlement_period_ms: Option<i64>,
}

/// The HARNESS default for [`ProfileAccount::multiplier`], equal to `StrategyEngineConfig::default()`'s `1.0`.
fn default_multiplier() -> f64 {
    1.0
}

/// [`ProfileAccount::account_currency`] resolved: the dollar when absent, else the fiat code upper-cased.
///
/// The ONE door every reader of the key goes through (the load-time check in `validate`, the realism
/// stamp, the symbol guard `crate::run::refuse_foreign_quoted_symbols`), so a currency this build
/// does not recognise is a refusal naming the key and never a ledger the guard then compares symbols
/// against. Takes the raw `Option<&str>` rather than the config because the guard's callers hold a
/// run's `StrategyEngineConfig::account_currency`, not a profile.
pub(crate) fn resolve_ledger_currency(raw: Option<&str>) -> Result<&'static str, HarnessError> {
    let Some(raw) = raw else {
        return Ok(vike_model::DEFAULT_CURRENCY);
    };
    vike_model::fiat_code(raw).ok_or_else(|| {
        HarnessError::from(RefusalBacktestProfile::AccountAccountCurrencyUnknown {
            raw: raw.to_string(),
        })
    })
}

/// [`ProfileAccount::conversion`] read against the run's ledger (`resolve_ledger_currency`): each row's
/// quote currency, its series and which way the pair points, in the table's order; none for a profile
/// that names none. The ONE reading of the table: the load-time check in `validate`, the plan
/// (`data.explain`) and the run's read (`crate::run::data_plan::load_conversions`) all go through it.
///
/// # Errors
/// [`HarnessError::Validation`] for the first row that is refused, naming it.
pub fn resolve_conversions(
    profile: &ProfileBacktest,
) -> Result<Vec<DataPlanConversion>, HarnessError> {
    let rows = &profile.account.conversion;
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let ledger = resolve_ledger_currency(profile.account.account_currency.as_deref())?;
    let mut out: Vec<DataPlanConversion> = Vec::with_capacity(rows.len());
    for (key, series) in rows {
        // a code no `Asset` holds is none: the series that books it carries the code as a value
        let Some(quote) = vike_model::currency_code(key)
            .filter(|code| code.bytes().all(|b| b.is_ascii_alphanumeric()))
            .filter(|code| vike_model::currency_asset(code).is_some())
        else {
            return Err(HarnessError::from(
                RefusalBacktestProfile::AccountConversionNotACurrencyCode { key: key.to_string() },
            ));
        };
        if quote == ledger {
            return Err(HarnessError::from(
                RefusalBacktestProfile::AccountConversionLedgerOwnCurrency {
                    quote: quote.to_string(),
                    ledger: ledger.to_string(),
                },
            ));
        }
        if out.iter().any(|c| c.quote_currency == quote) {
            return Err(HarnessError::from(RefusalBacktestProfile::AccountConversionQuoteTwice {
                quote: quote.to_string(),
            }));
        }
        let (id, interval_ms) =
            crate::run::data_plan::parse_series_name(profile, series).map_err(|e| {
                HarnessError::from(RefusalBacktestProfile::AccountConversionSeriesUnreadable {
                    quote: quote.to_string(),
                    series: series.to_string(),
                    e,
                })
            })?;
        let Some(leg) = vike_model::AccountPerQuoteLeg::of_pair_name(&id.symbol, &quote, ledger)
        else {
            return Err(HarnessError::from(
                RefusalBacktestProfile::AccountConversionPairDirectionUnreadable {
                    quote: quote.to_string(),
                    series: series.to_string(),
                    symbol: id.symbol.to_string(),
                    ledger: ledger.to_string(),
                },
            ));
        };
        let par_where_missing =
            crate::run::data_plan::converts_one_to_one_where_missing(&quote, ledger);
        out.push(DataPlanConversion {
            quote_currency: quote,
            id,
            interval_ms,
            leg,
            par_where_missing,
        });
    }
    Ok(out)
}

/// **A word that is no margin mode, refused BY NAME before the typed read** (the pattern of
/// `crate::run::profile`'s `refuse_renamed_keys`): `account.margin_mode` as the TOML text states it, so the refusal
/// keeps its catalog id and its `other` param (`profile.engine.margin_mode.unknown`), which the typed read's serde
/// error does not carry. A value that is no string at all is left to the typed read.
pub(crate) fn refuse_unknown_margin_mode(doc: &toml::Table) -> Result<(), HarnessError> {
    let word = doc
        .get("account")
        .and_then(toml::Value::as_table)
        .and_then(|account| account.get("margin_mode"))
        .and_then(toml::Value::as_str);
    match word {
        Some(other) if vike_model::MarginMode::from_word(other).is_none() => {
            Err(HarnessError::from(RefusalBacktestProfile::AccountMarginModeUnknown {
                other: other.to_string(),
            }))
        }
        _ => Ok(()),
    }
}

/// **The one mode vike does not run, refused in its own words**: `isolated` reads (it is a mode), and is refused at
/// load by `validate` and by `crate::run::profile`'s `cash_symbols` for a profile built by hand that skipped
/// `validate`, through this ONE function, so the two cannot say different things.
pub(crate) fn refuse_isolated_margin(
    mode: Option<vike_model::MarginMode>,
) -> Result<(), HarnessError> {
    match mode {
        Some(vike_model::MarginMode::Isolated) => {
            Err(HarnessError::from(RefusalBacktestProfile::AccountMarginModeIsolatedNotRun))
        }
        _ => Ok(()),
    }
}

impl ProfileAccount {
    /// The ledger currency a report of this profile must NAME: [`Self::account_currency`] resolved, when
    /// it is not the dollar, else `None` (the dollar needs no label, and a label that appeared on
    /// every report would move every dollar document). An unreadable code is `None` too: `validate`
    /// has refused it at load, so only a hand-built profile reaches a producer with one.
    pub(crate) fn off_dollar_ledger(&self) -> Option<&'static str> {
        resolve_ledger_currency(self.account_currency.as_deref())
            .ok()
            .filter(|currency| *currency != vike_model::DEFAULT_CURRENCY)
    }
}
