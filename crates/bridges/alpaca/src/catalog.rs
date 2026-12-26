//! US equities + crypto instrument catalog — the alpaca twin of binance/bybit/okx's `catalog`
//! module, exposed as the venue's [`CatalogProvider`] contribution to the chart's cross-venue
//! symbol search. Unlike the keyless crypto venues, Alpaca's instrument list
//! (`GET /v1/assets?status=active`) sits behind the same OAuth2 Bearer every other Alpaca REST
//! call needs (see [`crate::transport::sign::TokenSource`]) — so `CatalogProviderAlpaca` holds an `Option<AlpacaConfig>`
//! rather than being a zero-arg unit struct, and `list_instruments` returns `Ok(vec![])` (never an
//! error) when credentials are absent, mirroring the bridge-wide "absent credentials is the live
//! gate" rule (`config::load_alpaca_config_from`). The account's credentials are INJECTED by the
//! caller (an account's fields, decision 0156 item 6 — they never reach process env, and `new` must
//! never sweep `std::env::vars()` itself).
//!
//! Pure parse (`parse_assets`, fixture-tested) is split from the authed `fetch_assets` so the
//! mapping stays testable without network or a token — mirrors binance/bybit/okx's catalog
//! modules exactly. What an entry IS and its grid are NOT decided here: both come from
//! `crates/bridges/alpaca/src/instrument.rs` (`contract_of`, `parse_asset_properties`), the same
//! two readers the startup grid pre-fetch uses, so a picker row and the start's risk grid cannot
//! disagree about one entry. `us_equity` becomes `Contract::Equity` (bare ticker, quote "USD",
//! the entry's `exchange`); `crypto` becomes `Contract::CryptoSpot` (slashed pair, e.g. `BTC/USD`,
//! base/quote split on `/`); every other class — `us_option` included, which `/v1/assets` does not
//! list — is skipped. `name` becomes `description`. Only `tradable == true` rows survive.

use std::sync::Arc;

use serde_json::Value;
use vike_catalog::{CatalogError, CatalogMode, CatalogProvider};
use vike_model::{AccountTier, AssetClass, Contract, Instrument};
use vike_secrets::account_credentials::AccountCredentials;
use vike_venues::venue_urls::{UrlRefusal, VenueUrls};

use crate::config::{AlpacaConfig, load_alpaca_config_from};
use crate::instrument::{contract_of, parse_asset_properties};
use crate::refusals::RefusalAlpacaCatalog;
use crate::transport::AlpacaTransport;
use crate::transport::sign::TokenSource;

/// Parse a `/v1/assets` payload (a plain JSON array) into universal [`Instrument`]s.
/// `tradable == true` only (the gate `parse_asset_properties` applies); the contract is
/// `contract_of`'s, and an entry it answers `None` for is skipped. The row's `properties` is the
/// entry's own grid (`price_increment`, `min_trade_increment`, `min_order_size`; a `us_equity`'s
/// defaults, and no grid for any other class that omits them, as `parse_asset_properties` documents).
pub fn parse_assets(payload: &Value) -> Vec<Instrument> {
    let Some(list) = payload.as_array() else { return Vec::new() };
    let mut out = Vec::new();
    for e in list {
        let Some((symbol, properties)) = parse_asset_properties(e) else { continue };
        if symbol.is_empty() {
            continue;
        }
        let Some(contract) = contract_of(e) else { continue };
        let (base, quote) = if contract == Contract::CryptoSpot {
            let mut parts = symbol.splitn(2, '/');
            (parts.next().unwrap_or("").to_string(), parts.next().unwrap_or("").to_string())
        } else {
            (symbol.clone(), "USD".to_string())
        };
        let description = e.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
        out.push(
            Instrument::new(vike_model::Venue::Alpaca, symbol, base, quote, contract)
                .with_description(description)
                .with_properties(properties),
        );
    }
    out
}

/// Authed blocking `GET /v1/assets?status=active` → parsed JSON. Mints its own [`TokenSource`]
/// (mirrors `crate::execution::spawn`'s construction) — a catalog fetch is a one-shot,
/// not a long-lived actor, so there's no reason to share the exec/data threads' token.
fn fetch_assets(config: &AlpacaConfig) -> Result<Value, CatalogError> {
    rest_for(config)
        .get(&config.hosts.broker, "/v1/assets", "status=active")
        .map_err(|e| unread("/v1/assets", &e))
}

/// A throwaway authed client for `config` (its own [`TokenSource`], see [`fetch_assets`]).
fn rest_for(config: &AlpacaConfig) -> AlpacaTransport {
    let token = Arc::new(TokenSource::new(
        config.client_id.expose().clone(),
        config.client_secret.expose().clone(),
        config.hosts.authx.to_string(),
    ));
    AlpacaTransport::new(token)
}

/// `symbol` as ONE URL path segment: every byte outside RFC 3986's unreserved set is `%XX`, so a
/// crypto pair's slash (`BTC/USD` -> `BTC%2FUSD`) stays inside the segment and a stray `?` or `#`
/// cannot end the path.
pub(crate) fn path_segment(symbol: &str) -> String {
    use std::fmt::Write;
    symbol.bytes().fold(String::with_capacity(symbol.len()), |mut out, b| {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
        out
    })
}

/// **ONE asset**, `GET {broker}/v1/assets/{symbol}` (the whole active list is several MB), parsed as
/// one row of the list would be. `Ok(vec![])` is the venue's `404` (no such asset) or an asset that is
/// not a tradable US equity / crypto pair; every other failure is an `Err` naming the status.
fn fetch_asset(
    rest: &AlpacaTransport,
    broker: &str,
    symbol: &str,
) -> Result<Vec<Instrument>, CatalogError> {
    let path = format!("/v1/assets/{}", path_segment(symbol));
    match rest.get(broker, &path, "") {
        Ok(asset) => Ok(parse_assets(&Value::Array(vec![asset]))),
        Err(e) if e.status == 404 => Ok(Vec::new()),
        Err(e) => Err(unread(&path, &e)),
    }
}

/// A failed asset read on `path`, in the transport's words.
fn unread(path: &str, e: &impl std::fmt::Display) -> CatalogError {
    CatalogError(
        RefusalAlpacaCatalog::Unread { path: path.to_string(), why: e.to_string() }.carried(),
    )
}

/// The alpaca venue's `CatalogProvider` contribution: US equities + crypto, both off the one
/// `/v1/assets` endpoint. Credential-gated: [`CatalogProviderAlpaca::new`] loads the sandbox config once
/// (absent credentials → `None`, held for the life of the provider); `list_instruments` returns
/// an empty catalog rather than erroring when there's nothing to authenticate with.
pub struct CatalogProviderAlpaca {
    /// `None`: no complete credentials; `Some(Err)`: a sandbox host row was refused.
    config: Option<Result<AlpacaConfig, UrlRefusal>>,
}

impl CatalogProviderAlpaca {
    /// Resolves the sandbox config (same tier the exec client and `DataClientSpecAlpaca` use for
    /// paper trading) from the caller-supplied account credentials — NOT the process environment
    /// (which never holds these credentials in this repo) — on the sandbox rows of `urls`, alpaca's
    /// address rows. `None` when credentials are absent — the live gate.
    pub fn new(creds: &AccountCredentials<'_>, urls: &VenueUrls) -> Self {
        Self { config: load_alpaca_config_from(AccountTier::Demo, creds, urls) }
    }

    /// The config a fetch dials with, or the refused row in words.
    fn rows_of(config: &Result<AlpacaConfig, UrlRefusal>) -> Result<&AlpacaConfig, CatalogError> {
        config.as_ref().map_err(|e| CatalogError(e.to_string().into()))
    }
}

impl CatalogProviderAlpaca {
    /// The row of ONE asset (`symbol` as the venue spells it: `AAPL`, `BTC/USD`) with this account's
    /// own sandbox credentials: the symbol-facts lookup. `Ok(vec![])` = no such tradable asset (a
    /// `404`, or not a US equity / crypto pair). An account with no complete credentials is an `Err`
    /// naming the FIELDS (never a value), not the empty answer `list_instruments` gives.
    pub fn asset(&self, symbol: &str) -> Result<Vec<Instrument>, CatalogError> {
        let Some(config) = &self.config else {
            return Err(CatalogError(RefusalAlpacaCatalog::NoCredentials.carried()));
        };
        let config = Self::rows_of(config)?;
        fetch_asset(&rest_for(config), &config.hosts.broker, symbol)
    }
}

impl CatalogProvider for CatalogProviderAlpaca {
    fn venue(&self) -> &str {
        "alpaca"
    }
    fn asset_classes(&self) -> &[AssetClass] {
        &[AssetClass::Equity, AssetClass::CryptoSpot]
    }
    fn mode(&self) -> CatalogMode {
        CatalogMode::Enumerable
    }
    fn list_instruments(&self) -> Result<Vec<Instrument>, CatalogError> {
        let Some(config) = &self.config else { return Ok(Vec::new()) };
        Ok(parse_assets(&fetch_assets(Self::rows_of(config)?)?))
    }
}

#[cfg(test)]
#[path = "catalog_asset_tests.rs"]
mod catalog_asset_tests;

#[cfg(test)]
mod catalog_tests {
    use super::*;

    #[test]
    fn maps_equity_and_crypto_skips_non_tradable() {
        let payload = serde_json::json!([
            { "symbol": "AAPL", "name": "Apple Inc. Common Stock", "class": "us_equity",
              "status": "active", "tradable": true },
            { "symbol": "BTC/USD", "name": "Bitcoin / US Dollar", "class": "crypto",
              "status": "active", "tradable": true },
            { "symbol": "XXXX", "name": "Halted Co", "class": "us_equity",
              "status": "inactive", "tradable": false }
        ]);
        let out = parse_assets(&payload);
        assert_eq!(out.len(), 2);

        let aapl = out.iter().find(|i| i.raw_symbol == "AAPL").expect("AAPL present");
        assert_eq!(aapl.asset_class(), AssetClass::Equity);
        assert_eq!(aapl.base, "AAPL");
        assert_eq!(aapl.quote, "USD");
        assert_eq!(aapl.description, "Apple Inc. Common Stock");
        assert_eq!(aapl.venue, vike_model::Venue::Alpaca);

        let btc = out.iter().find(|i| i.raw_symbol == "BTC/USD").expect("BTC/USD present");
        assert_eq!(btc.asset_class(), AssetClass::CryptoSpot);
        assert_eq!(btc.base, "BTC");
        assert_eq!(btc.quote, "USD");
        assert_eq!(btc.description, "Bitcoin / US Dollar");

        assert!(out.iter().all(|i| i.raw_symbol != "XXXX"));
    }

    /// The `/v1/assets` fixture through the catalog: the exact contract per class, the entry's own
    /// grid in the row, and the row's `properties` identical to what the startup grid pre-fetch
    /// reads off the same entry. ⚠ DOCS-SHAPED, not recorded: the repo holds no captured
    /// `/v1/assets` reply, so the fixture is written after Alpaca's documented asset object and
    /// proves the reading of that shape, never Alpaca's own figures.
    #[test]
    fn fixture_rows_carry_the_contract_and_the_grid() {
        let payload: Value =
            serde_json::from_str(include_str!("../tests/fixtures/assets.json")).unwrap();
        let out = parse_assets(&payload);
        assert_eq!(
            out.iter().map(|i| i.raw_symbol.as_str()).collect::<Vec<_>>(),
            ["AAPL", "SPY", "BTC/USD"],
            "the untradable row is dropped, order kept"
        );

        let equity = |exchange: &str| {
            Contract::Equity(vike_model::ContractEquity {
                exchange: Some(exchange.to_string()),
                currency: Some(vike_model::Asset::USD),
            })
        };
        assert_eq!(out[0].contract, equity("NASDAQ"));
        // an ETF is `us_equity` on this venue: `Equity`, never a guessed `Etf`
        assert_eq!(out[1].contract, equity("ARCA"));
        assert_eq!(out[2].contract, Contract::CryptoSpot);

        let btc = &out[2].properties;
        assert_eq!(btc.tick_size, 1.0);
        assert_eq!(btc.step_size, 0.000000001);
        assert_eq!(btc.min_qty, 0.000016);
        assert_eq!(btc.asset_class, Some(AssetClass::CryptoSpot));
        let aapl = &out[0].properties;
        assert_eq!((aapl.tick_size, aapl.step_size), (0.01, 1.0), "equity defaults");
        assert_eq!(aapl.asset_class, Some(AssetClass::Equity));

        for (row, entry) in out.iter().zip(payload.as_array().unwrap()) {
            let (_, grid) = parse_asset_properties(entry).unwrap();
            assert_eq!(row.properties, grid, "{}: one reading of the entry", row.raw_symbol);
        }
    }

    /// `us_option` is not a class `/v1/assets` lists (option contracts come from
    /// `/options/contracts`), and the catalog cannot build a `Contract::Option` from this entry —
    /// skipped, as every unknown class is.
    #[test]
    fn unknown_class_is_skipped() {
        let payload = serde_json::json!([
            { "symbol": "ODD", "name": "Odd thing", "class": "option", "tradable": true },
            { "symbol": "AAPL250117C00150000", "name": "AAPL call", "class": "us_option",
              "tradable": true }
        ]);
        assert!(parse_assets(&payload).is_empty());
    }

    #[test]
    fn empty_payload_is_empty() {
        assert!(parse_assets(&serde_json::json!([])).is_empty());
        assert!(parse_assets(&serde_json::json!({})).is_empty());
    }

    /// The catalog must read the credentials it is HANDED, not the process environment.
    /// Before this fix `new()` swept `std::env::vars()`, so a `.env`-only credential set — which
    /// is the ONLY place this repo stores them — resolved to `None` and the venue silently
    /// vanished from the Symbol picker.
    #[test]
    fn catalog_resolves_credentials_from_the_injected_account() {
        let fields = vike_secrets::account_credentials::CredentialFields::from_pairs([
            ("CLIENT_ID", "id"),
            ("CLIENT_SECRET", "sec"),
            ("ACCOUNT_ID", "acct"),
        ]);
        let creds = AccountCredentials::new(Some(1), Some(&fields), None);
        let seed = VenueUrls::seed("alpaca");
        assert!(
            matches!(CatalogProviderAlpaca::new(&creds, &seed).config, Some(Ok(_))),
            "injected credentials must resolve without touching process env"
        );
        // A whole trio with no sandbox row: the catalog says the row, it never dials a default.
        let none = VenueUrls::from_rows("alpaca", std::iter::empty());
        let why = CatalogProviderAlpaca::new(&creds, &none).list_instruments().expect_err("no row");
        assert!(why.0.text().contains("no address row for demo login rest"), "{}", why.0);
    }

    /// An account holding nothing means no credentials — never a panic, and never a silent
    /// fallback to process env.
    #[test]
    fn catalog_with_no_credentials_is_configless() {
        let seed = VenueUrls::seed("alpaca");
        assert!(CatalogProviderAlpaca::new(&AccountCredentials::none(), &seed).config.is_none());
    }
}
