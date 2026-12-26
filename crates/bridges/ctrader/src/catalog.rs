//! FX + CFD instrument catalog — the cTrader twin of `crates/bridges/oanda/src/catalog.rs`.
//! cTrader has NO REST symbol-list endpoint: the symbol universe is enumerated over the Open API
//! protobuf SESSION (`ProtoOASymbolsListReq`, sent during the connect handshake — see
//! `connection::open_and_handshake`). So `CatalogProviderCtrader` holds an `Option<CtraderConfig>` (the OAuth
//! token + account credential gate, resolved from the CALLER-supplied account credentials via
//! `config::CtraderConfig::from_credentials` — the settings-registry convention: libraries take
//! configuration as parameters, only binaries read the process env or the credential store) rather
//! than being a zero-arg unit struct, and `list_instruments` returns `Ok(vec![])` (never an error)
//! when credentials are absent — mirroring the bridge-wide "absent credentials is the live gate"
//! rule.
//!
//! The one-shot fetch ([`connection::fetch_symbols`]) runs the FULL handshake and returns just the built
//! `SymbolMap`, dropping the socket without ever spawning the live data/exec actor thread. The pure
//! [`kind_of`] / [`contract_for`] / [`instruments_from_map`] mapping is split from that authed
//! session fetch so it stays testable without network or a token — mirrors every other venue's
//! catalog module.
//!
//! # What is READ
//!
//! Beside the symbols, the handshake reads the broker's three reference lists (symbol categories,
//! asset classes, assets — `crate::instrument::symbols::SymbolLists`). From them and the full `ProtoOASymbol`
//! each row READS:
//!
//! - **its class**: the light symbol's `symbol_category_id` -> that category's `asset_class_id` ->
//!   the asset class NAME, through [`ASSET_CLASS_KEYWORDS`] ([`kind_of`]). A forex class is
//!   `Contract::Fx`; every other row is `Contract::Cfd` with the `ContractCfdUnderlying` its row names.
//!   The category's OWN name is not consulted: on the captured demo broker every one of the eleven
//!   categories is named `Default Category`
//!   (`crates/bridges/ctrader/tests/fixtures/ctrader_catalog_capture.json`), so the asset class is
//!   the only name that says what a symbol is;
//! - **base / quote**: the asset NAMES behind `base_asset_id` / `quote_asset_id` (`EURUSD` ->
//!   `EUR`/`USD`, `AUS200` -> `AUS200`/`AUD`, `BTCUSD` -> `BTC`/`USD`);
//! - the pip (`10^-pip_position`), the lot in base units (`lot_size / 100`, centi-units descaled),
//!   the long/short swap, and — through `crate::instrument::symbols::SymbolMap::risk_properties` —
//!   tick/step/min/max into `SymbolProperties`.
//!
//! # What stays unknown, and is NOT guessed
//!
//! - A symbol whose category or asset class the lists do not resolve, or whose asset class name
//!   matches no [`ASSET_CLASS_KEYWORDS`] row, is `Cfd { underlying_kind: Other }`. Its NAME is never
//!   read for a class: the heuristic that used to do that (`classify`: six uppercase letters =>
//!   FX) called `BTCUSD` an FX pair and is deleted, with no fallback to it.
//! - A base/quote asset the asset list does not name is the empty string.
//! - A CFD's `expiry` is `Unknown`: `ProtoOASymbol` has no expiry field, and the dated futures CFDs
//!   the demo broker lists (`DXY_H6`, `Wheat_H6`, `EURBBL_H6`) carry their month only in the
//!   symbol NAME and description. `underlying` and `margin_rate` are `None` for the same reason.
//! - A row whose id the `SymbolById` answer did not cover (the light-symbol-only path) keeps its
//!   class and base/quote but every detail `None` and `SymbolProperties::default()`.
//!
//! `raw_symbol` and `description` are both the name verbatim. `wire` stays empty on purpose: a
//! cTrader `symbol_id` is per SERVER (demo and live differ), and this catalog is fetched on the
//! demo tier, so storing it would hand a live consumer the wrong id.

use vike_bridge_core::symbol_properties::{
    QuoteRateGuard, SymbolPropertiesAccountSource, SymbolPropertiesError,
};
use vike_bridge_core::venue_adapter::AdapterInputs;
use vike_catalog::{CatalogError, CatalogMode, CatalogProvider};
use vike_model::{
    AccountTier, AssetClass, Contract, ContractCfd, ContractCfdExpiry, ContractCfdProduct,
    ContractCfdUnderlying, ContractFx, DEFAULT_CURRENCY, Instrument, QuoteRate, QuoteRateError,
};
use vike_secrets::account_credentials::AccountCredentials;

use crate::config::{CtraderConfig, CtraderUrls};
use crate::instrument::symbols::{SymbolMap, SymbolTerms, VolumeGrid};
use crate::refusals::{RefusalCtraderCatalog, RefusalCtraderProperties};
use crate::transport::connection;

/// What a cTrader symbol IS, as its broker asset class names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SymbolKind {
    /// A forex pair: `Contract::Fx`.
    Forex,
    /// Anything else the broker lists: `Contract::Cfd` on this underlying.
    Cfd(ContractCfdUnderlying),
}

impl SymbolKind {
    /// The stored class word this kind projects to: `Fx` for a forex pair, `Cfd` otherwise.
    pub fn asset_class(self) -> AssetClass {
        match self {
            SymbolKind::Forex => AssetClass::Fx,
            SymbolKind::Cfd(_) => AssetClass::Cfd,
        }
    }
}

/// The asset-class keyword table: `(lowercase substring of the asset class NAME, kind)`, FIRST
/// match wins, so ORDER MATTERS. Every row is backed by a name the demo broker really published
/// (captured by `crates/bridges/ctrader/tests/ctrader_catalog_smoke.rs` on 2026-10-11, committed as
/// `crates/bridges/ctrader/tests/fixtures/ctrader_catalog_capture.json`); the comment names the
/// captured class and some of its symbols. A name no row matches is `Cfd(Other)` ([`kind_of`]).
pub const ASSET_CLASS_KEYWORDS: &[(&str, SymbolKind)] = &[
    // `Forex` (class 1, 69 symbols: EURUSD, GBPUSD, USDJPY, EURJPY).
    ("forex", SymbolKind::Forex),
    // `Futures` (class 9, 16 symbols: DXY_H6 "US Dollar Index -March 26 CFD", VIX_F6) and `Futures
    // Commodities` (class 11, 64 symbols: Wheat_H6, Wheat_U6). The name says the WRAPPER (a dated
    // futures CFD), not what it tracks, so it is `Other` on purpose: the two captured `Futures`
    // underlyings happen to be indices, but nothing in the payload says the next one the broker adds
    // to this class will be. Before every underlying row, so `Futures Commodities` (and a `Metal
    // Futures` or `Index Futures` the broker may add) lands HERE: a dated contract is not the spot-like
    // `Metals`/`Indices`/`Oil`/`Commodities` whose unit was measured ([`MEASURED_CFD_CLASSES`]), and
    // `any_symbol_refusal` keeps it out by that.
    ("futures", SymbolKind::Cfd(ContractCfdUnderlying::Other)),
    // `Metals` (class 2, 24 symbols: XAUUSD, XAGUSD, XAUEUR, XPDUSD).
    ("metal", SymbolKind::Cfd(ContractCfdUnderlying::Metal)),
    // `Indices` (class 3, 31 symbols: AUS200, STOXX50, F40, DE30, HK50).
    ("indices", SymbolKind::Cfd(ContractCfdUnderlying::Index)),
    // `Oil` (class 4, 6 symbols: BRENT, WTI, XBRUSD, XTIUSD, USCrude100).
    ("oil", SymbolKind::Cfd(ContractCfdUnderlying::Commodity)),
    // `EU Equities (CFDs)` and `US Equities (CFDs)` (classes 5 and 6, NO symbols on the demo
    // account — listed by the broker all the same).
    ("equities", SymbolKind::Cfd(ContractCfdUnderlying::Share)),
    // `Commodities` (class 7: XNGUSD).
    ("commodit", SymbolKind::Cfd(ContractCfdUnderlying::Commodity)),
    // `Cryptocurrencies` (class 8, 105 symbols: BTCUSD, ETHUSD, BCHUSD, LTCUSD, ALGOUSD).
    ("crypto", SymbolKind::Cfd(ContractCfdUnderlying::Crypto)),
    // `Bonds` (class 10, 36 symbols: EURBBL_H6 "Euro Bobl -March 26 CFD", EURSCA_H6).
    ("bond", SymbolKind::Cfd(ContractCfdUnderlying::Bond)),
];

/// The [`ASSET_CLASS_KEYWORDS`] row an asset class NAME matches: the first whose keyword the
/// lowercased name contains, or `None` when no row does.
pub fn listed_kind(asset_class: &str) -> Option<SymbolKind> {
    let name = asset_class.to_ascii_lowercase();
    ASSET_CLASS_KEYWORDS.iter().find(|(keyword, _)| name.contains(keyword)).map(|(_, kind)| *kind)
}

/// The [`SymbolKind`] for a symbol whose asset class is named `asset_class` (resolved through its
/// category, `crate::instrument::symbols::SymbolMap::category`): its [`listed_kind`] row. `None` (no category,
/// a category the list did not carry, or an asset class without a name) and a name no row matches
/// are both `Cfd(Other)` — the honest "the broker did not say", never a guess from the symbol's
/// name.
pub fn kind_of(asset_class: Option<&str>) -> SymbolKind {
    asset_class.and_then(listed_kind).unwrap_or(SymbolKind::Cfd(ContractCfdUnderlying::Other))
}

/// The [`Contract`] for a symbol of kind `kind` (from [`kind_of`]): `Fx` for
/// [`SymbolKind::Forex`], `Cfd` on the named underlying otherwise. `terms`/`grid` are the
/// full-entity fields when the handshake's `SymbolById` covered the id; `None` leaves every detail
/// `None` (the honest light-symbol-only answer). Swaps are carried in the venue's
/// `swap_calculation_type` unit (pips by default) — see `crate::instrument::symbols::SymbolTerms`.
pub fn contract_for(
    kind: SymbolKind,
    terms: Option<SymbolTerms>,
    grid: Option<VolumeGrid>,
) -> Contract {
    let swap_long = terms.and_then(|t| t.swap_long);
    let swap_short = terms.and_then(|t| t.swap_short);
    match kind {
        SymbolKind::Forex => Contract::Fx(ContractFx {
            pip_size: terms.and_then(|t| t.pip_size()),
            lot_size: grid.and_then(|g| g.lot_units()),
            swap_long,
            swap_short,
        }),
        SymbolKind::Cfd(underlying_kind) => Contract::Cfd(ContractCfd {
            underlying_kind,
            underlying: None,
            // cTrader brokers list CFDs; there is no spread-bet product on this API.
            product: ContractCfdProduct::Cfd,
            // `ProtoOASymbol` has no expiry field: a rolling CFD and a dated one look alike.
            expiry: ContractCfdExpiry::Unknown,
            margin_rate: None,
            swap_long,
            swap_short,
        }),
    }
}

/// Map every named symbol of a handshake-built [`SymbolMap`] into a universal [`Instrument`]:
/// [`kind_of`] over the symbol's asset class for the class, the asset names for base/quote,
/// [`contract_for`] over the full-entity fields, and `SymbolMap::risk_properties` as the row's
/// `SymbolProperties` when the full entity is known.
pub fn instruments_from_map(map: &SymbolMap) -> Vec<Instrument> {
    let mut ids = map.ids();
    ids.sort_unstable();
    ids.into_iter()
        .filter_map(|id| {
            let name = map.name_of(id).filter(|n| !n.is_empty())?;
            let kind = kind_of(map.category(id).and_then(|c| c.asset_class));
            let base = map.base_asset(id).unwrap_or_default();
            let quote = map.quote_asset(id).unwrap_or_default();
            let grid = map.volume_grid(id);
            let contract = contract_for(kind, map.terms(id), grid);
            let properties =
                grid.is_some().then(|| map.risk_properties(name)).flatten().unwrap_or_default();
            Some(
                Instrument::new(vike_model::Venue::Ctrader, name, base, quote, contract)
                    .with_description(name)
                    .with_properties(properties),
            )
        })
        .collect()
}

/// **Push the account's whole list, as a login received it**, into the process's held-list slot
/// (`vike_catalog::held_list::hold`; the last login's wins), where the gatewayhub's catalog entry answers the
/// datahub's kept `ctrader.json` from on the operator's refresh. Every live handshake
/// (`crate::transport::connection::open_and_handshake`: the exec's connect and each reconnect, the reconcile
/// socket) already read the whole universe, so this asks the venue nothing (decision 0062's decision 3, the PUSHED
/// shape, as dukascopy's sidecar login pushes its list). An empty map holds nothing: it would answer the datahub as
/// a venue that lists nothing.
pub(crate) fn hold(map: &SymbolMap) {
    let rows = instruments_from_map(map);
    if !rows.is_empty() {
        vike_catalog::held_list::hold("ctrader", rows);
    }
}

/// **One account's listing for the any-symbol facts**: its deposit currency and its instrument rows,
/// both off the SAME handshake-built `map` (so the two cannot come from different sessions). `Err`
/// when the broker's asset list does not name the account's deposit asset: the currency fence needs it,
/// and a currency nobody could name is never read as "any currency will do".
pub fn listing_of(map: &SymbolMap) -> Result<(String, Vec<Instrument>), CatalogError> {
    let (deposit, rows) = listing_lenient_of(map);
    let deposit =
        deposit.ok_or_else(|| CatalogError(RefusalCtraderCatalog::DepositNotNamed.carried()))?;
    Ok((deposit, rows))
}

/// [`listing_of`] without the deposit fence: the deposit currency the broker's asset list NAMES, or `None`
/// when it does not, and the instrument rows either way, off the same `map`. The caller decides what silence
/// means (the gatewayhub fills in the owner's USD, flagged assumed: its `assumed_currency::lister_currency`, over `crate::symbol_properties::deposit_named`); this
/// never guesses.
pub fn listing_lenient_of(map: &SymbolMap) -> (Option<String>, Vec<Instrument>) {
    (map.deposit_currency().map(str::to_string), instruments_from_map(map))
}

/// [`listing_of`] over ONE handshake that must finish within `deadline` (connect included): what
/// [`CatalogProviderCtrader::account_listing`] runs under [`connection::RATE_ASK_DEADLINE`], and the seam its bound is
/// tested at (a venue that accepts the connection and never answers).
fn listing_within(
    connection_config: connection::ConnectionConfig,
    deadline: std::time::Duration,
) -> Result<(String, Vec<Instrument>), CatalogError> {
    let (deposit, rows) = listing_lenient_within(connection_config, deadline)?;
    let deposit =
        deposit.ok_or_else(|| CatalogError(RefusalCtraderCatalog::DepositNotNamed.carried()))?;
    Ok((deposit, rows))
}

/// [`listing_within`] without the deposit fence ([`listing_lenient_of`]).
fn listing_lenient_within(
    connection_config: connection::ConnectionConfig,
    deadline: std::time::Duration,
) -> Result<(Option<String>, Vec<Instrument>), CatalogError> {
    let lists = connection::fetch_symbol_lists_within(connection_config, deadline)
        .map_err(|e| symbols_unread(&e))?;
    Ok(listing_lenient_of(&SymbolMap::from_lists(&lists)))
}

/// The CFD classes whose UNIT OF VOLUME was measured against a demo fill, so the engine's `qty x price` is
/// their real exposure and `qty x price move` their real PnL (a contract value of `Linear`, 1.0):
/// metals, indices, oil and commodities, and crypto CFDs. MEASURED 2026-10-26 on the Raw Trading demo
/// account (hedged, USD) by `crates/bridges/ctrader/tests/ctrader_cfd_units_smoke.rs`, a minimum-size market BUY
/// closed by position id per symbol: `grossProfit` equals `(exit - entry) x filledVolume / 100`, times the
/// closing deal's `quoteToDepositConversionRate` (account currency per ONE unit of the quote currency) when the
/// quote is not the deposit currency, to the cent, for XAUUSD and XAGUSD (metals), XAGEUR (a metal quoted in
/// EUR), US500 (index), DE40 (EUR), JP225 (JPY), AUS200 (AUD), XTIUSD (oil), XNGUSD (natural gas), BTCUSD,
/// ETHUSD, ADAUSD and PENGUUSD (crypto): one unit of the engine's `qty` is `volume / 100` of the symbol's own
/// measurement unit (an ounce, a barrel, an index point, a coin), whatever the lot size says. The fixture is
/// `crates/bridges/ctrader/tests/fixtures/ctrader_cfd_round_trips.json`; `crates/bridges/ctrader/CLAUDE.md`'s "A CFD's
/// unit of volume" has the table.
///
/// What is NOT in this list is not measured and stays refused by name: share CFDs (the demo lists none on this
/// account), bonds, and the dated-futures wrappers (`Futures`, `Futures Commodities`), which are all disabled on
/// the demo account and whose expiry the symbol row does not carry.
pub const MEASURED_CFD_CLASSES: [ContractCfdUnderlying; 4] = [
    ContractCfdUnderlying::Metal,
    ContractCfdUnderlying::Index,
    ContractCfdUnderlying::Commodity,
    ContractCfdUnderlying::Crypto,
];

/// **Why an instrument may not be admitted on demand** into an engine whose account deposits in
/// `deposit`, or `None` when it may. The engine's ledger is ONE currency and values an order as
/// `qty x price` (decision 0170; `docs/ops/any-symbol-remaining-venues-plan.md`, blocker 1), so an
/// instrument is admitted only where that product IS the real exposure:
///
/// * **a forex pair, or a CFD of a MEASURED class** ([`MEASURED_CFD_CLASSES`]). A forex pair's volume is
///   `units x 100` (live-verified for EURUSD) and so is a metal's, an index's, an energy's and a crypto CFD's
///   (measured 2026-10-26), which is what makes `qty x price` their exposure. Any other CFD (a share, a bond,
///   a dated futures wrapper, a class the broker adds) is refused by name rather than valued on a guess.
/// * **quoted in the account's deposit currency.** Nothing in the engine converts a quote currency:
///   USDJPY on a USD account would book 100k units at 150 as about 15 million "USD" of notional and a
///   0.10 yen move as 10,000 "USD" of PnL against about 66 real, and an overstated PnL feeds the
///   margin-call sweep and the drawdown latch. A broker that names no quote asset is refused too.
/// * **a stated minimum volume.** The adapter snaps every volume onto the symbol's step and refuses one
///   below its minimum; with no minimum published the engine could not judge a sub-minimum order, so
///   the instrument is not admitted. (A missing step or tick is refused by the facts' own generic
///   check, which runs first.)
///
/// The mounted symbol's start is not touched by any of this.
pub fn any_symbol_refusal(row: &Instrument, deposit: &str) -> Option<RefusalCtraderProperties> {
    refusal(row, deposit, false)
}

/// [`any_symbol_refusal`] for a node that CONVERTS a quote currency (decision 0183, phase 1): every
/// refusal stands (a forex pair only, a quote currency the broker names, a published minimum volume) EXCEPT
/// the quote being another currency than the deposit's, which the facts answer with the quote currency and
/// a rate (`crate::account`) instead. The caller (the gatewayhub's account-listed facts' `facts_quoted`, over `crate::symbol_properties`) refuses
/// when no rate can be had, so an unpriced pair is still not admitted.
pub fn quoted_symbol_refusal(row: &Instrument, deposit: &str) -> Option<RefusalCtraderProperties> {
    refusal(row, deposit, true)
}

fn refusal(row: &Instrument, deposit: &str, converts: bool) -> Option<RefusalCtraderProperties> {
    let name = row.raw_symbol.clone();
    match &row.contract {
        Contract::Fx(_) => {}
        Contract::Cfd(spec) if MEASURED_CFD_CLASSES.contains(&spec.underlying_kind) => {}
        Contract::Cfd(spec) => {
            let class = match spec.underlying_kind {
                ContractCfdUnderlying::Share => "a share CFD",
                ContractCfdUnderlying::Bond => "a bond CFD",
                ContractCfdUnderlying::Fx => "a currency CFD",
                _ => {
                    "a CFD of a class this adapter does not know (a dated futures wrapper, or a class \
                      the broker added)"
                }
            };
            return Some(RefusalCtraderProperties::UnmeasuredCfd { name, class });
        }
        _ => return Some(RefusalCtraderProperties::NotFxOrCfd { name }),
    }
    let quote = row.quote.trim();
    let deposit = deposit.to_string();
    if quote.is_empty() {
        return Some(RefusalCtraderProperties::NoQuoteCurrency { name, deposit });
    }
    if !converts && !quote.eq_ignore_ascii_case(&deposit) {
        return Some(RefusalCtraderProperties::ForeignQuote {
            name,
            quote: quote.to_string(),
            deposit,
        });
    }
    if !(row.properties.min_qty.is_finite() && row.properties.min_qty > 0.0) {
        return Some(RefusalCtraderProperties::NoMinimumVolume { name });
    }
    None
}

/// The cTrader venue's `CatalogProvider` contribution: FX + CFD, enumerated over the Open API
/// protobuf session (there is no REST list). Credential-gated: [`CatalogProviderCtrader::new`] resolves
/// the demo config once (absent credentials -> `None`, held for the life of the provider);
/// `list_instruments` returns an empty catalog rather than erroring when there's nothing to
/// authenticate with.
pub struct CatalogProviderCtrader {
    config: Option<CtraderConfig>,
}

impl CatalogProviderCtrader {
    /// Resolves the config from the caller-supplied credentials of ONE account — the composition
    /// root's store read, NOT the process environment (which never holds these credentials in this
    /// repo) — dialled at `endpoints`, which the caller looks up at the DEMO tier (the tier the
    /// exec/data clients use for practice trading: `crate::config::ctrader_host` at `Demo`). `None`
    /// when credentials are absent — the live gate. Mirrors `CatalogProviderAlpaca`/`CatalogProviderIg`/
    /// `CatalogProviderOanda`'s conversion.
    pub fn new(endpoints: &CtraderUrls, credentials: &AccountCredentials<'_>) -> Self {
        Self { config: CtraderConfig::from_credentials(endpoints, credentials) }
    }

    /// This provider with the FX login gate on `fx_clock` (`CtraderConfig::fx_clock`): none of its one-shot sessions
    /// logs in while the FX market is closed at its time. `None` is no gate.
    #[must_use]
    pub fn with_fx_clock(
        mut self,
        fx_clock: Option<std::sync::Arc<dyn vike_model::Clock + Send + Sync>>,
    ) -> Self {
        if let Some(config) = &mut self.config {
            config.fx_clock = fx_clock;
        }
        self
    }

    /// **The account's own listing for the any-symbol facts**: its deposit currency and its instrument
    /// rows, from ONE one-shot handshake ([`connection::fetch_symbol_lists`]; the shared grant is followed,
    /// never spent). Unlike [`CatalogProvider::list_instruments`] this ERRORS when the account holds no
    /// credentials: an unknown currency must never read as "no fence needed". The caller bounds the cost
    /// (the gatewayhub's `SymbolPropertiesCacheAccount`: one listing per ten minutes, single-flight, a failure
    /// remembered), because each call is a full authenticated session beside the exec, data and
    /// reconcile sockets.
    ///
    /// The whole listing runs under [`connection::RATE_ASK_DEADLINE`], the rate ask's ceiling: every converting
    /// lookup lists FIRST, on the same four gatewayhub lookup threads the rate ask is bounded for, so an
    /// unbounded listing against a stalled host would hold a thread for as long as the host likes and the rate
    /// ask's own bound would protect nothing.
    pub fn account_listing(&self) -> Result<(String, Vec<Instrument>), CatalogError> {
        let Some(config) = &self.config else {
            return Err(CatalogError(RefusalCtraderCatalog::NoCredentials.carried()));
        };
        listing_within(config.to_connection_config(), connection::RATE_ASK_DEADLINE)
    }

    /// [`Self::account_listing`] without the deposit fence ([`listing_lenient_of`]): the deposit the broker's asset
    /// list names, or `None`, and the instrument rows either way. Same session, same bound, same errors for a
    /// listing that could not be read at all.
    pub fn account_listing_lenient(
        &self,
    ) -> Result<(Option<String>, Vec<Instrument>), CatalogError> {
        let Some(config) = &self.config else {
            return Err(CatalogError(RefusalCtraderCatalog::NoCredentials.carried()));
        };
        listing_lenient_within(config.to_connection_config(), connection::RATE_ASK_DEADLINE)
    }

    /// **The account's deposit currency alone** (`ProtoOATrader.depositAssetId` through the asset list), the
    /// currency the engine's ledger is anchored to for an account that converts a quote currency (decision
    /// 0183, item 1). A one-shot handshake ([`connection::fetch_account_currency`]; the grant is followed, never
    /// spent), so it costs a whole authenticated session: the gatewayhub asks it once per adapter start,
    /// INSIDE the start, so the whole ask is bounded by [`connection::ACCOUNT_CURRENCY_DEADLINE`] (five seconds,
    /// connect included) and a miss is an `Err` like any other failure.
    /// `Err` when the account holds no credentials, the session failed or ran out of time or the asset list
    /// does not name the currency: an unknown currency is never a guess.
    /// shortcut: a second session beside the exec's own, which read the same trader record at its handshake
    /// and keeps it in `ActorHandle::symbols`; upgrade when the start contract can carry it out.
    pub fn account_currency(&self) -> Result<String, CatalogError> {
        let Some(config) = &self.config else {
            return Err(CatalogError(RefusalCtraderCatalog::NoCredentials.carried()));
        };
        connection::fetch_account_currency(config.to_connection_config())
            .map_err(|e| symbols_unread(&e))?
            .ok_or_else(|| CatalogError(RefusalCtraderCatalog::DepositNotNamed.carried()))
    }

    /// **The rate of `quote_currency` in the account's deposit currency**, asked of the venue NOW (decision 0183,
    /// phase 1): the mid of the conversion pair's own quote, `crate::account`'s orientation. `Err` is a
    /// refusal in words and never a rate of 1: see [`crate::account`] and `connection::fetch_conversion_quote`.
    /// The whole ask runs under [`connection::RATE_ASK_DEADLINE`]; beside the rate, the answer names the account currency
    /// the session read. The caller owns the memory of a failed ask and the number of asks in
    /// flight (the gatewayhub's `quote_rate_asks`, over `crate::symbol_properties::QuoteRateAskSpecCtrader`): each call here is a whole authenticated session.
    pub fn quote_rate(&self, quote_currency: &str) -> Result<(QuoteRate, String), QuoteRateError> {
        let Some(config) = &self.config else {
            return Err(QuoteRateError::Unavailable(
                RefusalCtraderCatalog::NoCredentials.to_string(),
            ));
        };
        connection::fetch_conversion_quote(config.to_connection_config(), quote_currency)
            .map_err(QuoteRateError::from)
    }

    /// [`Self::quote_rate`] for an account whose deposit the broker's asset list may not name: `assumed_deposit`
    /// (the gatewayhub's USD) is the currency converted into when the list names none, and a deposit it does name
    /// is used as stated ([`connection::fetch_conversion_quote_assuming`]).
    pub fn quote_rate_assuming(
        &self,
        quote_currency: &str,
        assumed_deposit: &str,
    ) -> Result<(QuoteRate, String), QuoteRateError> {
        let Some(config) = &self.config else {
            return Err(QuoteRateError::Unavailable(
                RefusalCtraderCatalog::NoCredentials.to_string(),
            ));
        };
        connection::fetch_conversion_quote_assuming(
            config.to_connection_config(),
            quote_currency,
            connection::RATE_ASK_DEADLINE,
            connection::SPOT_WAIT,
            Some(assumed_deposit),
        )
        .map_err(QuoteRateError::from)
    }
}

/// **cTrader's read of an account-listed venue's facts** (the gatewayhub's generic arm over it): the account's
/// catalog on the DEMO host, its lenient listing with the deposit the asset list names, and a rate read on a one-shot
/// session through the gatewayhub's guard (each ask is a whole authenticated session).
impl SymbolPropertiesAccountSource for CatalogProviderCtrader {
    type Spec = crate::symbol_properties::SymbolPropertiesAccountSpecCtrader;

    /// The adapter dials the demo host alone, so any other tier has no lease to ask from.
    fn tier_refusal(tier: AccountTier) -> Option<&'static str> {
        (tier != AccountTier::Demo).then_some(
            "ctrader: this adapter trades its demo account only (a `demo` account), so no instrument is looked up \
             for any other tier",
        )
    }

    fn from_inputs(inputs: &AdapterInputs<'_>) -> Result<Self, String> {
        let endpoints = crate::config::ctrader_host(inputs.settings.urls(), AccountTier::Demo)?;
        Ok(Self::new(&endpoints, &inputs.credentials).with_fx_clock(inputs.fx_clock.cloned()))
    }

    /// A 64-bit hash of the application id and the trading-account id, or, for a config that names none (the account
    /// is then the first demo account of the grant), of the REFRESH token, which names the grant: a rotation then
    /// replaces the gatewayhub's per-account listing, deposit currency and rate memory once, which costs one listing.
    /// The hash is the only thing that leaves: no token, no id to log. In-process only (the hash is not stable across
    /// Rust releases and is never stored).
    fn account_fingerprint(&self) -> Option<u64> {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let config = self.config.as_ref()?;
        let mut hasher = DefaultHasher::new();
        config.client_id.hash(&mut hasher);
        match config.account_id {
            Some(id) => id.hash(&mut hasher),
            None => config.refresh_token.expose().hash(&mut hasher),
        }
        Some(hasher.finish())
    }

    /// ONE one-shot session ([`Self::account_listing_lenient`]: the shared grant is followed, never spent); a deposit
    /// the asset list does not name is handed to `currency` as its reason
    /// (`crate::symbol_properties::deposit_named`), where the strict listing refused the whole account.
    fn listing(
        &self,
        currency: &dyn Fn(Result<String, String>) -> Result<String, String>,
    ) -> Result<(String, Vec<Instrument>), String> {
        let (deposit, rows) = self.account_listing_lenient().map_err(|e| e.0.to_string())?;
        Ok((currency(crate::symbol_properties::deposit_named(deposit))?, rows))
    }

    fn currency(&self) -> Result<String, String> {
        self.account_currency().map_err(|e| e.0.to_string())
    }

    /// The mid of the conversion pair on a one-shot session ([`Self::quote_rate_assuming`], the owner's USD where the
    /// asset list names no deposit, so the listing and the rate cannot disagree about it), asked through `guard`.
    fn rate(
        &self,
        subject: &str,
        home: &str,
        guard: &mut QuoteRateGuard<'_>,
    ) -> Result<Option<QuoteRate>, SymbolPropertiesError> {
        crate::symbol_properties::quoted_rate(subject, home, |quote| {
            guard(quote, &mut || self.quote_rate_assuming(quote, DEFAULT_CURRENCY))
        })
    }
}

/// A one-shot session that could not read the account's lists, as the listing's error.
fn symbols_unread(e: &dyn std::fmt::Display) -> CatalogError {
    CatalogError(RefusalCtraderCatalog::SymbolsUnread { why: e.to_string() }.carried())
}

impl CatalogProvider for CatalogProviderCtrader {
    fn venue(&self) -> &str {
        "ctrader"
    }
    fn asset_classes(&self) -> &[AssetClass] {
        &[AssetClass::Fx, AssetClass::Cfd]
    }
    fn mode(&self) -> CatalogMode {
        CatalogMode::Enumerable
    }
    fn list_instruments(&self) -> Result<Vec<Instrument>, CatalogError> {
        let Some(config) = &self.config else { return Ok(Vec::new()) };
        // One-shot connect -> handshake -> read the SymbolMap -> drop the socket (no actor spawned).
        let symbols = connection::fetch_symbols(config.to_connection_config())
            .map_err(|e| symbols_unread(&e))?;
        Ok(instruments_from_map(&symbols))
    }
}

#[cfg(test)]
mod catalog_tests {
    use super::*;
    use crate::instrument::symbols::SymbolLists;
    use crate::transport::proto::{
        ProtoOaAsset, ProtoOaAssetClass, ProtoOaLightSymbol, ProtoOaSymbol, ProtoOaSymbolCategory,
    };

    /// Every captured asset class name lands on the kind its table row documents, and the old
    /// heuristic's victims do not: the class comes from the broker's word, not the ticker.
    #[test]
    fn kind_of_maps_every_captured_asset_class_name() {
        let cfd = SymbolKind::Cfd;
        for (name, want) in [
            ("Forex", SymbolKind::Forex),
            ("Metals", cfd(ContractCfdUnderlying::Metal)),
            ("Indices", cfd(ContractCfdUnderlying::Index)),
            ("Oil", cfd(ContractCfdUnderlying::Commodity)),
            ("EU Equities (CFDs)", cfd(ContractCfdUnderlying::Share)),
            ("US Equities (CFDs)", cfd(ContractCfdUnderlying::Share)),
            ("Commodities", cfd(ContractCfdUnderlying::Commodity)),
            ("Cryptocurrencies", cfd(ContractCfdUnderlying::Crypto)),
            ("Futures", cfd(ContractCfdUnderlying::Other)),
            ("Bonds", cfd(ContractCfdUnderlying::Bond)),
            // A dated futures wrapper, not the spot-like `Commodities`/`Oil`: `Other` (unmeasured).
            ("Futures Commodities", cfd(ContractCfdUnderlying::Other)),
        ] {
            assert_eq!(kind_of(Some(name)), want, "asset class {name:?}");
        }
    }

    /// No class, or a class no row names, is `Cfd(Other)` — never a guess.
    #[test]
    fn kind_of_an_unknown_or_absent_class_is_cfd_other() {
        let other = SymbolKind::Cfd(ContractCfdUnderlying::Other);
        assert_eq!(kind_of(None), other);
        assert_eq!(kind_of(Some("")), other);
        assert_eq!(kind_of(Some("Default Category")), other);
        assert_eq!(kind_of(Some("Something New")), other);
        // A futures wrapper of a measured underlying is still a dated contract: `Other`, never `Metal`.
        assert_eq!(kind_of(Some("Metal Futures")), other);
        assert_eq!(kind_of(Some("Index Futures")), other);
    }

    fn light(
        id: i64,
        name: &str,
        category: Option<i64>,
        base: i64,
        quote: i64,
    ) -> ProtoOaLightSymbol {
        ProtoOaLightSymbol {
            symbol_id: id,
            symbol_name: Some(name.to_string()),
            symbol_category_id: category,
            base_asset_id: Some(base),
            quote_asset_id: Some(quote),
            ..Default::default()
        }
    }

    /// The handshake's lists for EURUSD (the live-verified demo grid of
    /// `crate::instrument::symbols::VolumeGrid`'s doc, plus its pip position and a pips swap), US500 in an
    /// `Indices` class, a GBPJPY the `SymbolById` answer did not cover, a BTCUSD in a
    /// `Cryptocurrencies` class, and an XYZ whose category the list does not carry.
    fn fixture_map() -> SymbolMap {
        let category = |id, asset_class_id| ProtoOaSymbolCategory {
            id,
            asset_class_id,
            name: "Default Category".to_string(),
            ..Default::default()
        };
        let class = |id, name: &str| ProtoOaAssetClass {
            id: Some(id),
            name: Some(name.to_string()),
            ..Default::default()
        };
        let asset = |asset_id, name: &str| ProtoOaAsset {
            asset_id,
            name: name.to_string(),
            ..Default::default()
        };
        let lists = SymbolLists {
            light: vec![
                light(1, "EURUSD", Some(10), 100, 101),
                light(2, "US500", Some(30), 300, 101),
                light(3, "GBPJPY", Some(10), 102, 103),
                light(4, "", Some(10), 100, 101),
                light(5, "BTCUSD", Some(80), 800, 101),
                light(6, "XYZ", Some(99), 900, 101),
            ],
            full: vec![
                ProtoOaSymbol {
                    symbol_id: 1,
                    digits: 5,
                    pip_position: 4,
                    swap_long: Some(-7.31),
                    swap_short: Some(2.12),
                    swap_calculation_type: Some(0),
                    lot_size: Some(10_000_000),
                    min_volume: Some(100_000),
                    step_volume: Some(100_000),
                    max_volume: Some(10_000_000_000),
                    ..Default::default()
                },
                ProtoOaSymbol {
                    symbol_id: 2,
                    digits: 1,
                    pip_position: 0,
                    swap_long: Some(-4.5),
                    swap_short: Some(-1.25),
                    lot_size: Some(100),
                    min_volume: Some(10),
                    step_volume: Some(10),
                    max_volume: Some(1_000_000),
                    ..Default::default()
                },
            ],
            categories: vec![category(10, 1), category(30, 3), category(80, 8)],
            asset_classes: vec![
                class(1, "Forex"),
                class(3, "Indices"),
                class(8, "Cryptocurrencies"),
            ],
            assets: vec![
                asset(100, "EUR"),
                asset(101, "USD"),
                asset(102, "GBP"),
                asset(103, "JPY"),
                asset(300, "US500"),
                asset(800, "BTC"),
            ],
            deposit_asset_id: Some(101),
            account_type: None,
        };
        SymbolMap::from_lists(&lists)
    }

    fn find<'a>(out: &'a [Instrument], name: &str) -> &'a Instrument {
        out.iter().find(|i| i.raw_symbol == name).unwrap_or_else(|| panic!("{name} present"))
    }

    #[test]
    fn full_entity_fx_reads_pip_lot_swap_grid_and_asset_names() {
        let out = instruments_from_map(&fixture_map());
        assert_eq!(out.len(), 5, "the empty name is skipped");

        let eurusd = find(&out, "EURUSD");
        assert_eq!(eurusd.venue, vike_model::Venue::Ctrader);
        assert_eq!(eurusd.asset_class(), AssetClass::Fx);
        assert_eq!((eurusd.base.as_str(), eurusd.quote.as_str()), ("EUR", "USD"));
        assert_eq!(eurusd.description, "EURUSD");
        assert_eq!(
            eurusd.contract,
            Contract::Fx(ContractFx {
                pip_size: Some(0.0001),
                lot_size: Some(100_000.0),
                swap_long: Some(-7.31),
                swap_short: Some(2.12),
            })
        );
        assert_eq!(eurusd.properties.tick_size, 1.0 / 100_000.0);
        assert_eq!(eurusd.properties.step_size, 1000.0);
        assert_eq!(eurusd.properties.min_qty, 1000.0);
        assert_eq!(eurusd.properties.max_qty, 100_000_000.0);
        assert_eq!(eurusd.properties.asset_class, Some(AssetClass::Fx), "read from `Forex`");
    }

    #[test]
    fn full_entity_cfd_reads_its_underlying_from_the_asset_class() {
        let out = instruments_from_map(&fixture_map());
        let us500 = find(&out, "US500");
        assert_eq!(us500.asset_class(), AssetClass::Cfd);
        assert_eq!((us500.base.as_str(), us500.quote.as_str()), ("US500", "USD"));
        assert_eq!(
            us500.contract,
            Contract::Cfd(ContractCfd {
                underlying_kind: ContractCfdUnderlying::Index,
                underlying: None,
                product: ContractCfdProduct::Cfd,
                expiry: ContractCfdExpiry::Unknown,
                margin_rate: None,
                swap_long: Some(-4.5),
                swap_short: Some(-1.25),
            })
        );
        assert_eq!(us500.properties.tick_size, 0.1);
        assert_eq!(us500.properties.step_size, 0.1);
        assert_eq!(us500.properties.max_qty, 10_000.0);
    }

    /// The old name heuristic's KNOWN misclassification is gone: a six-uppercase-letter crypto
    /// ticker in a `Cryptocurrencies` class is a crypto CFD, not an FX pair.
    #[test]
    fn btcusd_is_a_crypto_cfd_not_an_fx_pair() {
        let out = instruments_from_map(&fixture_map());
        let btc = find(&out, "BTCUSD");
        assert_eq!((btc.base.as_str(), btc.quote.as_str()), ("BTC", "USD"));
        assert_eq!(
            contract_for(SymbolKind::Cfd(ContractCfdUnderlying::Crypto), None, None),
            btc.contract
        );
    }

    /// A light symbol the `SymbolById` answer did not cover keeps its class and base/quote, with
    /// every detail `None` and no grid; a symbol whose category the list does not carry is
    /// `Cfd(Other)` with no asset it cannot name.
    #[test]
    fn light_only_and_uncategorised_symbols_say_only_what_was_read() {
        let out = instruments_from_map(&fixture_map());
        let gbpjpy = find(&out, "GBPJPY");
        assert_eq!((gbpjpy.base.as_str(), gbpjpy.quote.as_str()), ("GBP", "JPY"));
        assert_eq!(
            gbpjpy.contract,
            Contract::Fx(ContractFx {
                pip_size: None,
                lot_size: None,
                swap_long: None,
                swap_short: None
            })
        );
        assert_eq!(gbpjpy.properties, vike_model::SymbolProperties::default());

        let xyz = find(&out, "XYZ");
        assert_eq!((xyz.base.as_str(), xyz.quote.as_str()), ("", "USD"), "asset 900 is unnamed");
        assert_eq!(
            xyz.contract,
            Contract::Cfd(ContractCfd {
                underlying_kind: ContractCfdUnderlying::Other,
                underlying: None,
                product: ContractCfdProduct::Cfd,
                expiry: ContractCfdExpiry::Unknown,
                margin_rate: None,
                swap_long: None,
                swap_short: None,
            })
        );
    }

    /// The account's listing is its deposit currency and its rows off ONE map; a map whose deposit asset
    /// the asset list does not name has NO listing (the currency fence cannot run, so it must not pass).
    #[test]
    fn the_listing_carries_the_deposit_currency_or_is_an_error() {
        let (deposit, rows) = listing_of(&fixture_map()).expect("a named deposit asset");
        assert_eq!(deposit, "USD");
        assert_eq!(rows.len(), 5);
        let none = SymbolMap::from_symbols(&[light(1, "EURUSD", None, 1, 2)], &[]);
        let why = listing_of(&none).expect_err("no deposit currency named");
        assert_eq!(why.0, RefusalCtraderCatalog::DepositNotNamed.carried());
        let why = CatalogProviderCtrader::new(&CtraderUrls::default(), &AccountCredentials::none())
            .account_listing()
            .expect_err("no credentials");
        assert_eq!(why.0, RefusalCtraderCatalog::NoCredentials.carried());
    }

    /// No credentials is an ERROR on both new reads, raised before any socket is opened: an empty answer
    /// would read as "no currency to convert".
    #[test]
    fn an_account_with_no_credentials_has_no_currency_and_no_rate() {
        let catalog =
            CatalogProviderCtrader::new(&CtraderUrls::default(), &AccountCredentials::none());
        let why = catalog.account_currency().expect_err("no credentials");
        assert_eq!(why.0, RefusalCtraderCatalog::NoCredentials.carried());
        let why = catalog.quote_rate("JPY").expect_err("no credentials");
        assert_eq!(
            why,
            QuoteRateError::Unavailable(RefusalCtraderCatalog::NoCredentials.to_string())
        );
    }

    /// The fence's refusal of `name` quoted in `quote` on an account in `deposit`.
    fn foreign_quote(name: &str, quote: &str, deposit: &str) -> RefusalCtraderProperties {
        RefusalCtraderProperties::ForeignQuote {
            name: name.to_string(),
            quote: quote.to_string(),
            deposit: deposit.to_string(),
        }
    }

    /// The fence's refusal of `name`, which names no quote currency, on an account in `deposit`.
    fn no_quote_currency(name: &str, deposit: &str) -> RefusalCtraderProperties {
        RefusalCtraderProperties::NoQuoteCurrency {
            name: name.to_string(),
            deposit: deposit.to_string(),
        }
    }

    /// The fence's refusal of `name`, which states no minimum volume.
    fn no_minimum(name: &str) -> RefusalCtraderProperties {
        RefusalCtraderProperties::NoMinimumVolume { name: name.to_string() }
    }

    /// A CFD row of `kind` quoted in `quote`, on a one-unit minimum: what the fence reads of a CFD.
    fn cfd_row(name: &str, kind: ContractCfdUnderlying, quote: &str) -> Instrument {
        let contract = contract_for(SymbolKind::Cfd(kind), None, None);
        let properties = vike_model::SymbolProperties { min_qty: 1.0, ..Default::default() };
        Instrument::new(vike_model::Venue::Ctrader, name, name, quote, contract)
            .with_properties(properties)
    }

    /// The any-symbol fence: a forex pair quoted in the deposit currency passes, and so does a CFD of a
    /// MEASURED class (metals, indices, oil and commodities, crypto: [`MEASURED_CFD_CLASSES`]); a CFD of any
    /// other class, another quote currency, a quote nobody named and a missing minimum volume are each
    /// refused, BY NAME.
    #[test]
    fn the_any_symbol_fence_admits_a_deposit_quoted_forex_pair_and_names_every_refusal() {
        let out = instruments_from_map(&fixture_map());
        let eurusd = find(&out, "EURUSD").clone();
        assert_eq!(any_symbol_refusal(&eurusd, "USD"), None);
        assert_eq!(any_symbol_refusal(&eurusd, "usd"), None, "currency names compare without case");

        // The measured classes pass the fence in the deposit currency (the index and the crypto of the
        // fixture map, and one row of each other measured kind).
        assert_eq!(
            any_symbol_refusal(find(&out, "US500"), "USD"),
            None,
            "an index CFD is measured"
        );
        for (name, kind) in [
            ("XAUUSD", ContractCfdUnderlying::Metal),
            ("XTIUSD", ContractCfdUnderlying::Commodity),
            ("BTCUSD", ContractCfdUnderlying::Crypto),
        ] {
            let row = cfd_row(name, kind, "USD");
            assert_eq!(any_symbol_refusal(&row, "USD"), None, "{name}: measured class {kind:?}");
        }
        // ...but not in another currency, and not without a minimum volume: the other clauses stand for a CFD.
        let eur_index = cfd_row("DE40", ContractCfdUnderlying::Index, "EUR");
        let why = any_symbol_refusal(&eur_index, "USD").expect("EUR index on a USD account");
        assert_eq!(why, foreign_quote("DE40", "EUR", "USD"));
        let mut no_min = cfd_row("XAUUSD", ContractCfdUnderlying::Metal, "USD");
        no_min.properties.min_qty = 0.0;
        assert_eq!(any_symbol_refusal(&no_min, "USD"), Some(no_minimum("XAUUSD")));

        // A class nobody measured is refused by name: a share, a bond, a dated futures wrapper or unknown.
        for (name, kind, class) in [
            ("AAPL.US", ContractCfdUnderlying::Share, "a share CFD"),
            ("EURBBL_H6", ContractCfdUnderlying::Bond, "a bond CFD"),
            (
                "DXY_H6",
                ContractCfdUnderlying::Other,
                "a CFD of a class this adapter does not know (a dated futures wrapper, or a class the \
                 broker added)",
            ),
        ] {
            let why = any_symbol_refusal(&cfd_row(name, kind, "USD"), "USD").expect(name);
            assert_eq!(
                why,
                RefusalCtraderProperties::UnmeasuredCfd { name: name.to_string(), class },
                "{name}"
            );
        }

        // Another quote currency: EURUSD on a EUR account, GBPJPY on a USD account.
        let eur = any_symbol_refusal(&eurusd, "EUR").expect("quoted in USD, account in EUR");
        assert_eq!(eur, foreign_quote("EURUSD", "USD", "EUR"));
        let jpy = any_symbol_refusal(find(&out, "GBPJPY"), "USD").expect("a JPY quote");
        assert_eq!(jpy, foreign_quote("GBPJPY", "JPY", "USD"));

        let mut unnamed = eurusd.clone();
        unnamed.quote = String::new();
        let why = any_symbol_refusal(&unnamed, "USD").expect("no quote asset named");
        assert_eq!(why, no_quote_currency("EURUSD", "USD"));

        let mut no_min = eurusd;
        no_min.properties.min_qty = 0.0;
        let why = any_symbol_refusal(&no_min, "USD").expect("no minimum volume");
        assert_eq!(why, no_minimum("EURUSD"));
    }

    /// The fence for a node that CONVERTS lifts exactly one clause: a quote currency other than the
    /// deposit's. A CFD, a quote nobody named and a missing minimum volume are refused as before, and the
    /// plain fence still refuses the foreign quote (a node that does not convert is not handed it).
    #[test]
    fn the_quoted_fence_lifts_only_the_foreign_quote_clause() {
        let out = instruments_from_map(&fixture_map());
        let eurusd = find(&out, "EURUSD").clone();
        // USD-quoted EURUSD on a EUR account: foreign, admitted only by the converting fence.
        assert_eq!(quoted_symbol_refusal(&eurusd, "EUR"), None);
        assert_eq!(any_symbol_refusal(&eurusd, "EUR"), Some(foreign_quote("EURUSD", "USD", "EUR")));
        assert_eq!(quoted_symbol_refusal(&eurusd, "USD"), None, "its own currency passes both");

        // A CFD of a measured class is converted like a pair (US500 is quoted in USD, the account is EUR);
        // one of a class nobody measured is refused by both fences.
        assert_eq!(quoted_symbol_refusal(find(&out, "US500"), "EUR"), None);
        let bond = cfd_row("EURBBL_H6", ContractCfdUnderlying::Bond, "EUR");
        let why = quoted_symbol_refusal(&bond, "EUR").expect("a bond CFD is refused");
        assert_eq!(
            why,
            RefusalCtraderProperties::UnmeasuredCfd {
                name: "EURBBL_H6".to_string(),
                class: "a bond CFD"
            }
        );
        let mut unnamed = eurusd.clone();
        unnamed.quote = String::new();
        let why = quoted_symbol_refusal(&unnamed, "EUR").expect("no quote asset named");
        assert_eq!(why, no_quote_currency("EURUSD", "EUR"));
        let mut no_min = eurusd;
        no_min.properties.min_qty = 0.0;
        let why = quoted_symbol_refusal(&no_min, "EUR").expect("no minimum volume");
        assert_eq!(why, no_minimum("EURUSD"));
    }

    fn handed(client: &str, refresh: &str, account_id: Option<&str>) -> CatalogProviderCtrader {
        use vike_secrets::account_credentials::CredentialFields;
        let mut pairs = vec![("ACCESS_TOKEN", "tok"), ("REFRESH_TOKEN", refresh)];
        pairs.extend(account_id.map(|id| ("ACCOUNT_ID", id)));
        let account = CredentialFields::from_pairs(pairs);
        let venue = CredentialFields::from_pairs([("CLIENT_ID", client), ("CLIENT_SECRET", "sec")]);
        CatalogProviderCtrader::new(
            &CtraderUrls::default(),
            &AccountCredentials::new(Some(1), Some(&account), Some(&venue)),
        )
    }

    /// **Swapped credentials are another account**: the fingerprint follows the trading account the config
    /// names, or the grant when it names none, and not the label; it is none without credentials; it is the
    /// same for the same account however many asks build a catalog.
    #[test]
    fn the_fingerprint_tells_one_account_from_another_and_never_carries_a_secret() {
        let first = handed("cid", "ref-1", Some("111")).account_fingerprint().expect("creds");
        assert_eq!(handed("cid", "ref-1", Some("111")).account_fingerprint(), Some(first));
        // A rotated refresh token is the same trading account when the config names it.
        assert_eq!(handed("cid", "ref-2", Some("111")).account_fingerprint(), Some(first));
        assert_ne!(handed("cid", "ref-1", Some("222")).account_fingerprint(), Some(first));
        assert_ne!(handed("other", "ref-1", Some("111")).account_fingerprint(), Some(first));
        // No account id: the grant is the identity.
        let a = handed("cid", "ref-1", None).account_fingerprint().expect("creds");
        assert_ne!(handed("cid", "ref-9", None).account_fingerprint(), Some(a));
        assert_ne!(Some(a), Some(first));
        assert_eq!(
            CatalogProviderCtrader::new(&CtraderUrls::default(), &AccountCredentials::none())
                .account_fingerprint(),
            None
        );
    }

    /// The catalog must read the credentials it is HANDED, not the process environment.
    /// `new()` used to sweep the workspace `.env` itself (`CtraderConfig::from_env`) — a library
    /// doing its own I/O the caller could neither see nor override (settings-registry rule);
    /// mirrors the `CatalogProviderAlpaca`/`CatalogProviderIg`/`CatalogProviderOanda` conversions.
    #[test]
    fn catalog_resolves_credentials_from_the_handed_account() {
        use vike_secrets::account_credentials::CredentialFields;
        let account =
            CredentialFields::from_pairs([("ACCESS_TOKEN", "tok"), ("REFRESH_TOKEN", "ref")]);
        let venue = CredentialFields::from_pairs([("CLIENT_ID", "cid"), ("CLIENT_SECRET", "sec")]);
        let credentials = AccountCredentials::new(Some(1), Some(&account), Some(&venue));
        assert!(
            CatalogProviderCtrader::new(&CtraderUrls::default(), &credentials).config.is_some(),
            "handed credentials must resolve without touching process env"
        );
    }

    /// No credentials — never a panic, and never a silent fallback to process env.
    #[test]
    fn catalog_with_no_credentials_is_configless() {
        assert!(
            CatalogProviderCtrader::new(&CtraderUrls::default(), &AccountCredentials::none())
                .config
                .is_none()
        );
    }

    /// **The account listing is bounded**: every converting lookup lists first, on the gatewayhub's four lookup
    /// threads, so a venue that accepts the connection and never answers must cost the listing its deadline and
    /// release the thread (it used to run unbounded). The seam is `listing_within`, which `account_listing` runs
    /// under `RATE_ASK_DEADLINE`.
    #[test]
    fn a_mute_venue_costs_the_account_listing_its_deadline_and_releases_the_thread() {
        use std::net::TcpListener;
        use std::time::{Duration, Instant};

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr");
        std::thread::spawn(move || {
            let mut held = Vec::new();
            while let Ok((stream, _)) = listener.accept() {
                held.push(stream); // never read, never written, never closed
            }
        });
        let config = connection::ConnectionConfig::for_test(addr, "cid", "secret", "token");
        let started = Instant::now();
        let asking =
            std::thread::spawn(move || listing_within(config, Duration::from_millis(1500)));
        let why = asking.join().expect("the asking thread ends").expect_err("no answer ever");
        let took = started.elapsed();
        assert!(took >= Duration::from_millis(1400), "the deadline was waited for: {took:?}");
        assert!(took < Duration::from_secs(5), "one deadline, not a step's 15 s: {took:?}");
        assert!(why.0.text().contains("timed out"), "worded as the session's failure: {why:?}");
        assert_eq!(
            connection::RATE_ASK_DEADLINE,
            Duration::from_secs(12),
            "what `account_listing` runs under"
        );
    }
}
