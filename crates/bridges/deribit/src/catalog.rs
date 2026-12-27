//! Public instrument catalog — the Deribit twin of okx's `catalog` module, exposed as the venue's
//! [`CatalogProvider`] contribution to the chart's cross-venue symbol search. Reads the KEYLESS
//! public `/api/v2/public/get_instruments` (UNSIGNED GETs — no credentials, no signer), mapped to
//! universal [`Instrument`]s, each carrying the typed [`Contract`] its row DEFINES and the order
//! grid ([`SymbolProperties`]) the same row publishes
//! (`docs/decisions/0126-every-instrument-class-is-a-typed-contract-in-vike-model-and-feed-values-live-in-vike-marketdata.md`).
//!
//! Pure parse (`parse_instruments`, fixture-tested) is split from the blocking `fetch_json` so
//! the mapping stays testable without network — mirrors binance/bybit/okx's catalog modules
//! exactly.
//!
//! # What it lists: three requests, one per `kind`, every currency
//!
//! MEASURED against the live keyless endpoint, 2026-10-04 (futures, spot) and 2026-11-13 (options),
//! active rows:
//!
//! | request | rows | becomes |
//! |---|---|---|
//! | `currency=any&kind=future` | 209 = 134 perpetual + 75 dated (26 `day`, 20 `week`, 29 `month`) | [`Contract::Perp`] / [`Contract::Future`] |
//! | `currency=any&kind=spot` | 57 | [`Contract::CryptoSpot`] |
//! | `currency=any&kind=option` | 4,974 = the coin-settled BTC book (978) + the ETH book (790) + the USDC-settled book (3,206), name for name | [`Contract::Option`] |
//!
//! ⚠ **No currency is named, so no list of currencies is kept** (owner, 2026-11-13: no hardcoded
//! symbols). Until then the option books were three requests over a compiled `BTC`/`ETH`/`USDC` list;
//! the one `currency=any` request answers the same rows (MEASURED 2026-11-13: 4,974 names, the three
//! books' union with no difference), so a book the venue opens tomorrow is listed with no edit here.
//! `public/get_currencies` was the other way to drop the list, and it names 52 currencies today, all
//! but three with no option: one request per currency would be 52 where one does.
//!
//! ⚠ **This module used to say Deribit has no all-currencies endpoint, and that was wrong.**
//! `currency=any` is accepted: with a `kind=` it narrows, and without one it answers the whole venue
//! in a single body (209 futures, 57 spot, 5,276 options, 232 combos; the options alone are 4.6 MB).
//! Until 2026-10-04 the catalog asked `currency=BTC` and `currency=ETH` with no `kind`, so it held
//! the two coin-settled perpetuals out of the venue's 134 and no spot pair at all — the 132
//! USDC-settled perpetuals live under `currency=USDC`, which the old list never named.
//!
//! **Every request names a `kind`, and that is what keeps the three disjoint.** A request with no
//! `kind` returns every kind, so an unfiltered `currency=BTC` also answers the BTC-quoted spot
//! rows (four of them) and both combo kinds, and asked beside `kind=future&currency=any` it would
//! return `BTC-PERPETUAL` twice. No two requests share a `kind`, so no instrument can arrive on two
//! of them.
//!
//! # What each row becomes — every field from the PAYLOAD, never from the instrument name
//!
//! [`contract_of`] reads the row's own fields; the instrument name is never parsed for identity:
//!
//! * **margining** is `instrument_type`: `"reversed"` → [`Margining::Inverse`] (`BTC-PERPETUAL`,
//!   the coin-settled futures and the BTC/ETH option books), `"linear"` → [`Margining::Linear`]
//!   (the USDC-settled books). Any other word, or none, mints NOTHING for a derivative row — there
//!   is no `Unknown` margining to put there, and a guess is the defect 0126 exists to remove.
//! * **settle** is `settlement_currency`, uppercased (the venue sends `"usdc"` on some rows).
//! * **value_currency**, the currency `contract_size` is counted in, is the venue's documented contract
//!   unit and the one `crates/bridges/deribit/CLAUDE.md`'s DOM-lane bullet MEASURED: an INVERSE
//!   future or perpetual is sized in its `counter_currency` (`BTC-PERPETUAL`: 10 USD a contract);
//!   a LINEAR one and every option in its `base_currency` (`BTC_USDC-PERPETUAL`: 0.0001 BTC; an
//!   option: 1 BTC of underlying). ⚠ Not the `quote_currency` alone: on a linear USDC perpetual
//!   that would value a 0.0001-BTC contract at 0.0001 USDC.
//! * a **perpetual** (`kind == "future"`, `settlement_period == "perpetual"`) carries NO expiry.
//!   The venue publishes `expiration_timestamp: 32503708800000` (year 3000) on every perpetual and
//!   spot row; that sentinel is never read, so it cannot leak out as a date.
//! * a **dated future** carries `expiration_timestamp` verbatim as `expiry_ms` and its
//!   `settlement_period` (`day`/`week`/`month`) as the [`ContractFutureTenor`]. Delivery is [`ContractFutureDelivery::Unknown`]:
//!   the row does not say (Deribit futures are cash-settled by the venue's rules, which no field
//!   states).
//! * an **option** takes `option_type` (`"call"`/`"put"`) as its right, `strike` as its strike,
//!   `expiration_timestamp` as its expiry — the exact millisecond, 08:00 UTC on the expiry day —
//!   `base_currency` as its underlying, and [`ContractOptionExerciseStyle::European`]: every Deribit option is
//!   European by the venue's contract specification (no field carries the style).
//!
//! The venue's own word (`instrument_type`) still rides along VERBATIM as
//! [`Instrument::contract_type`]: a spot row publishes `"linear"` too, which no [`Contract`] field
//! could hold.
//!
//! The order grid is [`properties_of`]: `tick_size` (+ the tiered `tick_size_steps` as a
//! [`GridTickScheme`]), `min_trade_amount` as step and minimum, `contract_size`. It is the SAME function
//! `crates/bridges/deribit/src/execution/mod.rs`'s `parse_get_instrument` runs on the singular
//! `public/get_instrument` row, so the catalog and the order path cannot read two grids for one
//! instrument.
//!
//! ## Combos: skipped, and why
//!
//! `future_combo` and `option_combo` rows carry no legs — only `public/get_combo_details` (or
//! `public/get_combos`) names them — so a [`Contract::Combo`] built from this payload would hold an
//! empty leg list, which is a lie rather than an absence. They stay out until the catalog fetches
//! the legs.
//!
//! ## Perpetuals: not all of them are crypto
//!
//! The venue's own `underlying_type` says 99 of the 134 are `crypto` and 35 are something else
//! (`equity` 23, `equity_etf` 5, `commodity` 4, `preipo` 2, `crypto_index` 1 —
//! `AAPL_USDC-PERPETUAL`, `GOLD_USDC-PERPETUAL`). [`Contract::Perp`] has no field that says what a
//! perpetual is written ON, so the picker files an AAPL perpetual under Perps with the rest.
//!
//! ## Options: the two coin-settled books AND the USDC-settled book
//!
//! The venue lists its options in two settlement families: the coin-settled (inverse) BTC and ETH
//! books, under `currency=BTC` / `currency=ETH`, and ONE USDC-settled (linear) book under
//! `currency=USDC` that holds every underlying's linear options — AVAX, BTC, ETH, HYPE, SOL, TRX
//! and XRP. SOL and the other altcoins have NO coin-settled options at all, so without the USDC
//! book they are absent from this catalog entirely. Until 2026-10-11 it was left out on purpose
//! (the Options tool fetched its own universe); it is in since the desktop's Greeks tool builds
//! its `OptionIndex` (`crates/vike-options/src/chain/index.rs`) from THIS listing through the
//! datahub's `VenueCatalog` verb, and a SOL position missing from the index reads as unpriced.
//!
//! All three books arrive on the one `currency=any&kind=option` request (4.1 MB, MEASURED
//! 2026-11-13). What the USDC book costs, MEASURED 2026-10-11 against the live keyless endpoint:
//! 3,816 active rows in a 3.30 MB body, on top of the 1.83 MB the other requests answered
//! (2026-10-04), roughly 1.1 MB more list JSON at an estimated 300 bytes a row, which
//! the datahub rewrites WHOLE in `<project>/instruments/deribit.json` on every refresh and every
//! desktop reads at its start (2026-11-12; the desktop's own `catalog.json` before). Each USDC row
//! maps through the same [`contract_of`] as the coin books: margining
//! [`Margining::Linear`] from `instrument_type: "linear"`, `settle` `USDC`, the underlying and
//! `value_currency` from `base_currency`, `raw_symbol` the verbatim name (`SOL_USDC-12OCT26-96-P`).
//!
//! ## Spot: classified here, not yet claimed by the data path
//!
//! `kind == "spot"` is [`Contract::CryptoSpot`] (`BTC_USDC`, `ETH_USDC`; 48 of the 57 are
//! USDC-quoted), so the picker can offer the pair and a spot row's
//! `SymbolProperties::asset_class` is set. ⚠ **`crates/vike-catalog/src/addressing.rs`'s
//! `addressing_for` row for this venue deliberately does NOT list the class** — a spot instrument
//! is only half addressable, MEASURED 2026-10-04 against the public mainnet endpoints:
//!
//! * REST history addresses it: `get_tradingview_chart_data` answers `BTC_USDC` at resolutions 1, 5,
//!   720 and `1D`, the symbol passing through [`crate::history`] verbatim.
//! * the `book.{instrument}.100ms` and `quote.{instrument}` channels subscribe and stream.
//! * the `trades.{instrument}.100ms` and `chart.trades.{instrument}.{resolution}` channels do NOT:
//!   `public/subscribe` answers an EMPTY result for a spot instrument (`agg2`,
//!   `trades.spot.{currency}.100ms` and every other spelling tried matched nothing either; `raw`
//!   needs authentication). `crates/bridges/deribit/src/feed/decode.rs`'s `classify_rpc_reply`
//!   reads an empty result as an error, which `crates/bridges/deribit/src/feed/mod.rs`'s `DeribitBus` turns into a
//!   refusal and the market-data engine into a reconnect loop of the stream's connection — so a spot chart would seed
//!   from REST and then never go live.
//!
//! A linear USDC perpetual has no such gap (REST history and all four live channels answer for
//! `BTC_USDC-PERPETUAL`), which is why the `CryptoPerp` already in that row covers the 132 new
//! linear perpetuals without a table change.

use serde_json::Value;
use vike_bridge_core::catalog_read::catalog_read_tolerant;
// The code read the venue needs (it lower-cases a currency on some rows).
use vike_bridge_core::json::{get_upper, json_int, json_number};
use vike_catalog::{CatalogError, CatalogMode, CatalogProvider};
use vike_marketdata::OptionKind;
use vike_model::{
    Asset, AssetClass, Contract, ContractFuture, ContractFutureDelivery, ContractFutureFamily,
    ContractFutureTenor, ContractOption, ContractOptionExerciseStyle, ContractPerp, GridTickScheme,
    GridTickTier, Instrument, Margining, SymbolProperties,
};
use vike_venues::venue_urls::UrlRefusal;

use crate::refusals::RefusalDeribitContract;

/// The keyless instrument-list method's path, below the public REST base (the `live` `data` rest
/// row: mainnet, whatever the account's tier).
const PATH_INSTRUMENTS: &str = "/api/v2/public/get_instruments";

/// Deribit's all-currencies selector for `currency=`. Accepted with a `kind=` filter (measured
/// 2026-10-04) and, unfiltered, answers every kind at once — see the module doc.
const ANY_CURRENCY: &str = "any";

/// The `kind=` words fetched, each across EVERY currency: dated futures and perpetuals, spot pairs,
/// and the options of every book (the coin-settled ones and the USDC-settled one; module doc).
const ALL_CURRENCY_KINDS: [&str; 3] = ["future", "spot", "option"];

/// One `public/get_instruments` URL. `kind` is mandatory by construction: an unfiltered request
/// returns every kind and would overlap the others (module doc).
pub(crate) fn instruments_url(base: &str, currency: &str, kind: &str) -> String {
    format!("{base}{PATH_INSTRUMENTS}?currency={currency}&kind={kind}")
}

/// The whole request set at the REST base `base`, in fetch order: one per [`ALL_CURRENCY_KINDS`]
/// word, every currency at once.
fn request_urls(base: &str) -> Vec<String> {
    ALL_CURRENCY_KINDS.iter().map(|kind| instruments_url(base, ANY_CURRENCY, kind)).collect()
}

/// Classify ONE Deribit instrument row from the VENUE'S OWN words: `kind`, refined for futures by
/// `settlement_period`. `kind == "option"` → [`AssetClass::Option`]; `kind == "spot"` →
/// [`AssetClass::CryptoSpot`]; `kind == "future"` → [`AssetClass::CryptoPerp`] when
/// `settlement_period == "perpetual"`, else [`AssetClass::CryptoFuture`].
///
/// `None` for every other `kind` (`future_combo`, `option_combo`) and for a row carrying no `kind`
/// at all — an honestly ABSENT class, never a guess. The catalog SKIPS such a row (it advertises
/// exactly the four classes above); the grid parser leaves `SymbolProperties::asset_class` unset.
///
/// **This is the venue's ONE kind decision.** [`contract_of`] dispatches on it, and
/// [`properties_of`] — which both of Deribit's instrument payloads reach: [`parse_instruments`]
/// below (the plural `public/get_instruments` list) and `crates/bridges/deribit/src/execution/mod.rs`'s
/// `parse_get_instrument` (the singular `public/get_instrument` grid, the row the PIT properties
/// store actually records) — stores it, so neither can answer differently about the same
/// instrument. It survives beside [`contract_of`] because a GRID needs a class even when the row
/// lacks the fields a full [`Contract`] needs.
///
/// ⚠ **Never derived from `instrument_name`.** `BTC-PERPETUAL` looks decisive and is exactly the
/// implicit encoding `docs/decisions/0126-every-instrument-class-is-a-typed-contract-in-vike-model-and-feed-values-live-in-vike-marketdata.md`
/// exists to remove; the venue publishes both words this reads. Only `kind` decides between a spot
/// pair, an option and a future, and `settlement_period` is consulted for a `future` ALONE — a spot
/// or option row that happens to carry `"perpetual"` stays what its `kind` says.
pub fn asset_class_of(row: &Value) -> Option<AssetClass> {
    match row.get("kind").and_then(|v| v.as_str())? {
        "option" => Some(AssetClass::Option),
        "spot" => Some(AssetClass::CryptoSpot),
        "future" => {
            Some(if row.get("settlement_period").and_then(|v| v.as_str()) == Some("perpetual") {
                AssetClass::CryptoPerp
            } else {
                AssetClass::CryptoFuture
            })
        }
        _ => None,
    }
}

/// The venue's `instrument_type` as a [`Margining`]: `"reversed"` is coin-margined (inverse),
/// `"linear"` is linear. `None` for any other word or none — the caller mints no derivative then.
fn margining_of(row: &Value) -> Option<Margining> {
    match row.get("instrument_type").and_then(|v| v.as_str())? {
        "linear" => Some(Margining::Linear),
        "reversed" => Some(Margining::Inverse),
        _ => None,
    }
}

/// The currency a derivative's `contract_size` is counted in (module doc): an inverse FUTURE or
/// PERPETUAL is sized in its `counter_currency` (USD), a linear one and every option in its
/// `base_currency`. `None` when the row lacks that field.
fn contract_unit(row: &Value, margining: Margining, is_option: bool) -> Option<Asset> {
    let key = if !is_option && matches!(margining, Margining::Inverse) {
        "counter_currency"
    } else {
        "base_currency"
    };
    get_upper(row, key).as_deref().and_then(Asset::from_word)
}

/// A dated future's `settlement_period` as its [`ContractFutureTenor`]; a word the venue has not used so far is
/// [`ContractFutureTenor::Other`], an absent one `None`.
fn tenor_of(row: &Value) -> Option<ContractFutureTenor> {
    Some(match row.get("settlement_period").and_then(|v| v.as_str())? {
        "day" => ContractFutureTenor::Day,
        "week" => ContractFutureTenor::Week,
        "month" => ContractFutureTenor::Month,
        _ => ContractFutureTenor::Other,
    })
}

/// The venue's `option_type` word as an [`OptionKind`].
fn option_right_of(row: &Value) -> Option<OptionKind> {
    match row.get("option_type").and_then(|v| v.as_str())? {
        "call" => Some(OptionKind::Call),
        "put" => Some(OptionKind::Put),
        _ => None,
    }
}

/// The typed [`Contract`] ONE `get_instruments`/`get_instrument` row defines — the module doc's
/// "What each row becomes" is the field map. Dispatches on [`asset_class_of`], so the kind is
/// decided in one place.
///
/// `None` when the row is a kind this tree mints nothing for (the combos, a `kind`-less row), or
/// when a derivative row lacks a field its variant REQUIRES (margining, settlement currency, an
/// expiry for a dated future or an option, a strike or right for an option): there is no honest
/// default for any of them. Every real row the fixture holds carries all of them.
pub fn contract_of(row: &Value) -> Option<Contract> {
    let class = asset_class_of(row)?;
    if class == AssetClass::CryptoSpot {
        return Some(Contract::CryptoSpot);
    }
    let margining = margining_of(row)?;
    let settle = get_upper(row, "settlement_currency").as_deref().and_then(Asset::from_word)?;
    let expiry = || row.get("expiration_timestamp").and_then(json_int);
    match class {
        // ⚠ `expiration_timestamp` is NOT read: a perpetual's is the 32503708800000 sentinel.
        AssetClass::CryptoPerp => Some(Contract::Perp(ContractPerp {
            margining,
            settle,
            value_currency: contract_unit(row, margining, false),
            funding_interval_ms: None,
            settling_ms: None,
        })),
        AssetClass::CryptoFuture => Some(Contract::Future(ContractFuture {
            margining,
            settle,
            value_currency: contract_unit(row, margining, false),
            expiry_ms: expiry()?,
            tenor: tenor_of(row),
            delivery: ContractFutureDelivery::Unknown,
            family: ContractFutureFamily::Crypto,
        })),
        AssetClass::Option => Some(Contract::Option(ContractOption {
            right: option_right_of(row)?,
            strike: row.get("strike").and_then(json_number)?,
            expiry_ms: expiry()?,
            style: ContractOptionExerciseStyle::European,
            margining,
            settle,
            value_currency: contract_unit(row, margining, true),
            underlying: get_upper(row, "base_currency"),
        })),
        _ => None,
    }
}

/// **Why an account may neither mount nor add a COIN-SETTLED option**, or `None` for any other contract
/// (decision 0233, item 4): its premium is quoted in its coin (0.0225 BTC), a [`vike_model::ContractValue`]
/// carries no currency, and the decision 0183 conversion that would value it needs a Deribit rate source this
/// tree does not have, so the engine would book the premium as dollars (the notional, margin, ceilings, PnL and
/// every sizing verb wrong by the coin's price). ONE sentence for the mount ([`contract_value_of`]) and the
/// added instrument (`crate::execution::rest::money_model_of_row`).
pub fn coin_option_refusal(name: &str, contract: &Contract) -> Option<RefusalDeribitContract> {
    match contract {
        Contract::Option(spec) if spec.margining != Margining::Linear => {
            Some(RefusalDeribitContract::CoinSettledOption {
                name: name.to_string(),
                settle: spec.settle.word().to_ascii_uppercase(),
            })
        }
        _ => None,
    }
}

/// What ONE unit of the instrument's order quantity is worth, read from the SAME row the grid and
/// the [`Contract`] are (decision 0170): `Err(reason)` when the row cannot be valued without a guess.
///
/// Deribit's `amount` is US dollars for an INVERSE (`reversed`) future or perpetual and the base
/// coin for a linear one and for an option, so `per_unit` is `1.0` in every case and the KIND is the
/// whole answer: [`vike_model::NotionalKind::Inverse`] for a perpetual or dated future whose
/// `instrument_type` is `reversed`, `Linear` for everything else, a USDC option included (it is
/// priced `qty · premium` in the ledger's money). `contract_size` is the LOT (it equals
/// `min_trade_amount` on a linear perpetual and is the 10-dollar step on `BTC-PERPETUAL`), stays on
/// the grid, and is no money.
///
/// **A future or perpetual whose margining the row does not state is an ERROR, not `Linear`**: this
/// is the venue that has coin-margined contracts, and a guess is the defect the type exists to
/// remove. A `Quanto` row is an error too (no shipped venue lists one), and so is a COIN-SETTLED
/// option ([`coin_option_refusal`]: the mount then does not run, as an added one was already
/// refused). Spot and the combos are `Linear` (a combo's legs are valued by their own rows).
pub fn contract_value_of(row: &Value) -> Result<vike_model::ContractValue, RefusalDeribitContract> {
    let class = asset_class_of(row);
    let derivative_future =
        matches!(class, Some(AssetClass::CryptoPerp | AssetClass::CryptoFuture));
    let name = row.get("instrument_name").and_then(Value::as_str).unwrap_or("the instrument");
    let contract = contract_of(row);
    if let Some(why) = contract.as_ref().and_then(|c| coin_option_refusal(name, c)) {
        return Err(why);
    }
    match contract {
        Some(contract) => {
            vike_model::ContractValue::of(&contract, 1.0).ok_or(RefusalDeribitContract::Quanto)
        }
        None if derivative_future => Err(RefusalDeribitContract::MarginingUnstated {
            name: row
                .get("instrument_name")
                .and_then(|v| v.as_str())
                .unwrap_or("instrument")
                .to_string(),
        }),
        None => Ok(vike_model::ContractValue::default()),
    }
}

/// The order grid ONE instrument row publishes — shared by [`parse_instruments`] (each row of the
/// plural list) and `crates/bridges/deribit/src/execution/mod.rs`'s `parse_get_instrument` (the singular
/// `public/get_instrument` result, the venue's PRODUCTION properties writer for every kind).
///
/// `tick_size` gates (`None` without it); `min_trade_amount` is both step and minimum quantity (no
/// per-instrument max or min-notional — `..Default::default()` covers those and `taker_hold_ms`,
/// Deribit declaring no venue hold). `contract_size` absent → `0.0`. It is the instrument's LOT and
/// is no money (decision 0170): the notional kind and factor come from [`contract_value_of`], read
/// off the same row. The class
/// is [`asset_class_of`]'s — ABSENT for a combo or `kind`-less row, whose grid is still returned and
/// still usable. The tiered `tick_size_steps` grid is attached by [`parse_tick_scheme`].
pub fn properties_of(row: &Value) -> Option<SymbolProperties> {
    let tick = row.get("tick_size").and_then(json_number)?;
    let step = row.get("min_trade_amount").and_then(json_number).unwrap_or(0.0);
    let properties = SymbolProperties {
        tick_size: tick,
        step_size: step,
        min_qty: step,
        contract_size: row.get("contract_size").and_then(json_number).unwrap_or(0.0),
        asset_class: asset_class_of(row),
        ..Default::default()
    };
    // Attach the tiered grid when the venue reports one; absent/empty/malformed steps leave it
    // scheme-less. The scheme's base tick IS `tick` above, so the
    // `SymbolProperties::with_tick_scheme` base-tick invariant holds by construction.
    Some(match parse_tick_scheme(row, tick) {
        Some(scheme) => properties.with_tick_scheme(scheme),
        None => properties,
    })
}

/// Parse Deribit's optional `tick_size_steps` array —
/// `[{"above_price": 0.005, "tick_size": 0.0005}, …]` (options carry it; futures/perps do not) —
/// into a tiered [`GridTickScheme`] whose base tick IS the instrument's scalar `tick_size`. The equal
/// base tick is what satisfies the [`SymbolProperties::with_tick_scheme`] caller invariant.
///
/// Returns `None` when the array is ABSENT or EMPTY (a flat grid — the scalar `tick_size` IS the
/// whole grid), OR when a tier is MALFORMED (a missing/non-finite field, an unsorted or over-long
/// array — all rejected by [`GridTickScheme::new`]): a bad venue array degrades to the scalar grid
/// (logged) rather than failing the whole grid parse or shipping a zero-tick grid. A present,
/// valid, non-empty array builds the scheme with the tiers in venue order.
fn parse_tick_scheme(row: &Value, tick_size: f64) -> Option<GridTickScheme> {
    let steps = row.get("tick_size_steps")?.as_array()?;
    if steps.is_empty() {
        return None; // an explicit empty array is a flat grid → no scheme (see above)
    }
    // A missing/unparseable tier field becomes NaN, which `GridTickScheme::new` rejects (BadBoundary /
    // BadTierTick) — so a malformed tier lands in the `Err` arm below, never a silent zero-tick
    // tier. `json_number` decodes both number- and string-encoded values, like the rest of this parse.
    let tiers: Vec<GridTickTier> = steps
        .iter()
        .map(|s| GridTickTier {
            above_price: s.get("above_price").and_then(json_number).unwrap_or(f64::NAN),
            tick_size: s.get("tick_size").and_then(json_number).unwrap_or(f64::NAN),
        })
        .collect();
    match GridTickScheme::new(tick_size, &tiers) {
        Ok(scheme) => Some(scheme),
        Err(e) => {
            tracing::warn!(
                target: "vike_deribit::catalog",
                error = %e,
                "malformed deribit tick_size_steps; falling back to the scalar tick grid"
            );
            None
        }
    }
}

/// Parse a Deribit `{result:[…]}` payload (one request's instruments) into universal
/// [`Instrument`]s, each with its [`contract_of`] contract and [`properties_of`] grid.
/// `is_active == false` rows are skipped, so is every row [`asset_class_of`] cannot classify
/// (`future_combo`/`option_combo`, or a `kind`-less row), and so is a derivative row lacking a
/// field its contract requires — those are counted and warned once per payload, never guessed.
pub fn parse_instruments(payload: &Value) -> Vec<Instrument> {
    let Some(list) = payload.get("result").and_then(|r| r.as_array()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut incomplete = 0usize;
    for e in list {
        if e.get("is_active").and_then(|v| v.as_bool()) == Some(false) {
            continue;
        }
        if asset_class_of(e).is_none() {
            continue;
        }
        // VERBATIM (DER-3): the venue's own spelling is the door's (`vike_catalog::door_symbol`), a decimal strike's
        // lower-case `d` included (`XRP_USDC-27MAR26-2d5-C`); upper-casing it named an instrument nothing else spells.
        let name = e.get("instrument_name").and_then(|v| v.as_str()).unwrap_or("").to_string();
        if name.is_empty() {
            continue;
        }
        let Some(contract) = contract_of(e) else {
            incomplete += 1;
            continue;
        };
        let base = e.get("base_currency").and_then(|v| v.as_str()).unwrap_or("").to_uppercase();
        let quote = e.get("quote_currency").and_then(|v| v.as_str()).unwrap_or("").to_uppercase();
        let mut instrument =
            Instrument::new(vike_model::Venue::Deribit, name, base, quote, contract)
                .with_properties(properties_of(e).unwrap_or_default());
        // The venue's own word, VERBATIM (`"reversed"`/`"linear"`) — a spot row publishes
        // `"linear"` too, which no `Contract` field could hold.
        if let Some(word) = e.get("instrument_type").and_then(|v| v.as_str()) {
            instrument = instrument.with_venue_word(word);
        }
        out.push(instrument);
    }
    if incomplete > 0 {
        tracing::warn!(
            target: "vike_deribit::catalog",
            incomplete,
            "deribit instrument rows lacking a field their contract requires were skipped"
        );
    }
    out
}

/// Blocking `GET url` → parsed JSON via the shared [`vike_transport::http::get_json`] (no
/// signer/credentials — `public/get_instruments` is a keyless public read); called once per
/// request. Only the `CatalogError` wrap is venue-local.
fn fetch_json(url: &str) -> Result<Value, CatalogError> {
    vike_transport::http::get_json(url).map_err(|why| CatalogError(why.into()))
}

/// The body of `list_instruments` over an injectable fetch — per-REQUEST TOLERANT: one request
/// failing must NOT drop the others (okx's catalog documents the bug shape this prevents: a `?` on
/// one endpoint wiped the whole venue from the Symbol picker). Accumulate what succeeds; warn (not
/// fail) on each miss. Split from the provider so the tolerance is testable without network.
fn list_tolerant(
    base: &str,
    fetch: impl Fn(&str) -> Result<Value, CatalogError>,
) -> Vec<Instrument> {
    let endpoint = format!("{base}{PATH_INSTRUMENTS}");
    catalog_read_tolerant(
        request_urls(base),
        |url| fetch(url).map(|v| parse_instruments(&v)),
        |url, e| {
            let query = url.strip_prefix(endpoint.as_str()).unwrap_or(url);
            tracing::warn!(target: "vike_deribit::catalog", "{query} fetch failed (skipped): {e}")
        },
    )
}

/// ONE `public/get_instruments?currency={currency}&kind={kind}` request, mapped by
/// [`parse_instruments`] — the same rows, the same [`contract_of`] and the same skips the catalog
/// applies, for a consumer whose universe the catalog's own `request_urls` does not cover.
/// `currency` is a venue currency or `"any"` (accepted with a `kind`, module doc). Keyless,
/// blocking, NOT per-request tolerant: the one request is the whole answer, so its failure is the
/// caller's error.
///
/// The consumer it exists for: `crates/vike-options/src/chain/index.rs`'s `OptionIndex` as the
/// datahub's options lane builds it (`currency=any` with `kind=option` and `kind=future`, one
/// request each), which needs every option and every future to look a streamed instrument name up
/// instead of parsing it. `base` is the public REST base (the `live` `data` rest row).
pub fn fetch_instruments(
    base: &str,
    currency: &str,
    kind: &str,
) -> Result<Vec<Instrument>, CatalogError> {
    Ok(parse_instruments(&fetch_json(&instruments_url(base, currency, kind))?))
}

/// The deribit venue's `CatalogProvider` contribution: perpetuals + dated futures + spot pairs +
/// options of EVERY currency — three requests, one per kind, tagged via
/// [`parse_instruments`]. Keyless. Per-request tolerant (see [`list_tolerant`]) — mirrors okx's
/// per-instType accumulate. On the `live` `data` REST row, mainnet's ([`CatalogProviderDeribit::from_urls`]).
#[derive(Clone)]
pub struct CatalogProviderDeribit {
    base: String,
}

impl CatalogProviderDeribit {
    /// The catalog on deribit's address rows `urls`.
    ///
    /// # Errors
    /// The row's refusal.
    pub fn from_urls(urls: &vike_venues::venue_urls::VenueUrls) -> Result<Self, UrlRefusal> {
        use vike_venues::venue_urls::{UrlChannel, UrlProtocol, UrlType};
        let base = urls.url(UrlType::Live, UrlChannel::Data, UrlProtocol::Rest, "")?;
        Ok(Self { base: base.to_string() })
    }
}

impl CatalogProvider for CatalogProviderDeribit {
    fn venue(&self) -> &str {
        "deribit"
    }
    /// The classes [`Self::list_instruments`] can return — exactly the projections of
    /// [`contract_of`]'s four variants, and `a_full_pass_mints_exactly_the_advertised_classes`
    /// holds the two lists equal in both directions (okx advertised `Option` for a long while
    /// without ever minting one).
    fn asset_classes(&self) -> &[AssetClass] {
        &[
            AssetClass::Option,
            AssetClass::CryptoFuture,
            AssetClass::CryptoPerp,
            AssetClass::CryptoSpot,
        ]
    }
    fn mode(&self) -> CatalogMode {
        CatalogMode::Enumerable
    }
    fn list_instruments(&self) -> Result<Vec<Instrument>, CatalogError> {
        Ok(list_tolerant(&self.base, fetch_json))
    }
}

#[path = "catalog_tests.rs"]
#[cfg(test)]
mod catalog_tests;
