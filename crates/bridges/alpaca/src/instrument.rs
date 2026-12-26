//! Alpaca `/v1/assets` entry → what it IS ([`contract_of`]) and its grid ([`parse_asset_properties`]:
//! tick/step/min). These two are the ONLY readers of an entry: the picker row
//! (`crates/bridges/alpaca/src/catalog.rs`'s `parse_assets`) and the gatewayhub's facts of one asset (that file's
//! `CatalogProviderAlpaca::asset`, through the same `parse_assets`) go through them, so the class and the grid of one
//! entry are decided ONCE. The exec client reads no grid: an order signs on the one the gatewayhub lends (decision
//! 0337 item 4). An entry's `price_increment`, `min_trade_increment` and `min_order_size` (published for crypto) are
//! taken as the venue states them. ⚠ `/v1/assets` publishes none of the three for a `us_equity`, so an equity takes the
//! cent tick (the US price rule for a stock quoted at $1 and over: SEC Rule 612, the sub-penny rule) and a whole-share
//! step (this adapter's own conservative choice). Neither is a per-asset figure: a sub-dollar price is quoted finer, and
//! a `fractionable` asset takes nine decimals, which the risk gate's snap to this step keeps whole. Any OTHER class that
//! omits an increment carries none, and the facts refuse it gridless. Left `None`: an equity's minimum, every entry's
//! maximum and minimum notional (no entry states them).

use vike_bridge_core::json::get_f64_opt;
use vike_model::{AssetClass, Contract, ContractEquity, SymbolProperties};

/// The [`Contract`] of ONE `/v1/assets` entry, from the venue's own `class` field — never from the
/// symbol text (`docs/decisions/0126-every-instrument-class-is-a-typed-contract-in-vike-model-and-feed-values-live-in-vike-marketdata.md`).
/// The `/` in `BTC/USD` is exactly the implicit encoding that record removes, and this venue is
/// where it would be most tempting: the pair separator is the ONLY textual difference between
/// `BTC/USD` and `AAPL`.
///
/// - `us_equity` → [`Contract::Equity`], with the entry's own `exchange` (`NASDAQ`, `NYSE`,
///   `ARCA`, …; absent or empty stays `None`) and currency `USD` (the class IS the US listing).
///   NOT [`Contract::Etf`], deliberately: alpaca publishes one word for both, so an ETF row says
///   `us_equity` and nothing on this entry says which it is. Picking `Etf` for some subset would be
///   this parser inventing a distinction the venue did not make. (The entry's `attributes[]` list is
///   a tradability/eligibility flag set — `fractional_eh_enabled`, `ptp_no_exception` — not a
///   taxonomy.)
/// - `crypto` → [`Contract::CryptoSpot`].
/// - everything else, `us_option` INCLUDED, is `None`. `/v1/assets` does not list option
///   contracts (they come from `/options/contracts`, which carries the strike, right and expiry a
///   [`Contract::Option`] needs and this entry does not), so a class answered here for an option
///   would be a class the catalog cannot build a row for. An absent, empty, wrong-typed or
///   unrecognised `class` is `None`, not the nearest variant — see
///   [`vike_model::SymbolProperties::asset_class`] on why a missing answer stays missing.
pub(crate) fn contract_of(asset: &serde_json::Value) -> Option<Contract> {
    match asset.get("class").and_then(|c| c.as_str())? {
        "us_equity" => Some(Contract::Equity(ContractEquity {
            exchange: asset
                .get("exchange")
                .and_then(|x| x.as_str())
                .filter(|x| !x.is_empty())
                .map(str::to_string),
            currency: Some(vike_model::Asset::USD),
        })),
        "crypto" => Some(Contract::CryptoSpot),
        _ => None,
    }
}

/// The stored class word of ONE entry: [`contract_of`]'s projection, so the grid's
/// `asset_class` and the catalog row's contract are the same decision.
fn asset_class_of(asset: &serde_json::Value) -> Option<AssetClass> {
    contract_of(asset).map(|c| c.class())
}

/// Parse one `/v1/assets` entry. `None` when untradable. A `us_equity` that omits its increments takes the cent tick
/// and the whole-share step; any other entry that omits one carries none (`0.0`), so the facts refuse it gridless
/// (never a coin on a whole-unit step: 0.6 ETH sent as 1.0).
pub(crate) fn parse_asset_properties(
    asset: &serde_json::Value,
) -> Option<(String, SymbolProperties)> {
    if !asset.get("tradable").and_then(|t| t.as_bool()).unwrap_or(false) {
        return None;
    }
    let symbol = asset.get("symbol").and_then(|s| s.as_str())?.to_string();
    // The class is the VENUE'S OWN `class`, read off this entry — see [`contract_of`], which also records why
    // `us_equity` never becomes `Etf` and why an unknown word (and `us_option`) is `None`. ⚠ An entry with no `class`
    // still yields a row: this parser gates on `tradable` and on `symbol`, never on the class, so dropping the row
    // would change what the start gets. It carries no class, and no grid it does not state.
    let asset_class = asset_class_of(asset);
    // shortcut: an equity's 0.01 tick is the US cent rule for a stock at $1 and over and its whole-share step our own
    // conservative choice (`/v1/assets` states neither), coarser than a sub-dollar quote or a fractionable asset's nine
    // decimals; upgrade when fractional or sub-dollar orders are wanted.
    let (tick, step) =
        if asset_class == Some(AssetClass::Equity) { (0.01, 1.0) } else { (0.0, 0.0) };
    let properties = SymbolProperties {
        tick_size: get_f64_opt(asset, "price_increment").unwrap_or(tick),
        step_size: get_f64_opt(asset, "min_trade_increment").unwrap_or(step),
        min_qty: get_f64_opt(asset, "min_order_size").unwrap_or(0.0),
        min_notional: 0.0,
        asset_class,
        ..Default::default()
    };
    Some((symbol, properties))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crypto_asset_maps_increments() {
        let a: serde_json::Value = serde_json::from_str(
            r#"{"symbol":"BTC/USD","class":"crypto","tradable":true,"min_order_size":"0.0001","min_trade_increment":"0.0001","price_increment":"1"}"#,
        ).unwrap();
        let (symbol, f) = parse_asset_properties(&a).unwrap();
        assert_eq!(symbol, "BTC/USD");
        assert_eq!(f.tick_size, 1.0);
        assert_eq!(f.step_size, 0.0001);
        assert_eq!(f.min_qty, 0.0001);
        assert_eq!(f.asset_class, Some(AssetClass::CryptoSpot));
    }

    #[test]
    fn equity_asset_defaults() {
        let a: serde_json::Value =
            serde_json::from_str(r#"{"symbol":"AAPL","class":"us_equity","tradable":true}"#)
                .unwrap();
        let (symbol, f) = parse_asset_properties(&a).unwrap();
        assert_eq!(symbol, "AAPL");
        assert_eq!(f.tick_size, 0.01);
        assert_eq!(f.step_size, 1.0);
        assert_eq!(f.asset_class, Some(AssetClass::Equity));
    }

    /// **The equity defaults are an equity's only**: a coin, or an entry of any other class,
    /// that omits its increments carries NO grid, so the facts refuse it gridless; never a whole-unit step that would
    /// snap 0.6 ETH to 1.0, nor a cent tick it never stated. A stated increment is still taken as stated.
    #[test]
    fn a_non_equity_without_increments_carries_no_grid() {
        for body in [
            r#"{"symbol":"ETH/USD","class":"crypto","tradable":true}"#,
            r#"{"symbol":"X","class":"us_future","tradable":true}"#,
            r#"{"symbol":"X","tradable":true}"#,
        ] {
            let a: serde_json::Value = serde_json::from_str(body).unwrap();
            let (_, f) = parse_asset_properties(&a).unwrap();
            assert_eq!((f.tick_size, f.step_size, f.min_qty), (0.0, 0.0, 0.0), "{body}");
        }
        let half_stated: serde_json::Value = serde_json::from_str(
            r#"{"symbol":"ETH/USD","class":"crypto","tradable":true,"price_increment":"0.1"}"#,
        )
        .unwrap();
        let (_, f) = parse_asset_properties(&half_stated).unwrap();
        assert_eq!((f.tick_size, f.step_size), (0.1, 0.0), "the stated tick, no invented step");
    }

    /// The venue's `class` decides, not the symbol text — asserted in the direction that can only
    /// pass if the text is unread: a slashless crypto entry and a slashed equity one. A `/` test
    /// (the shape a sibling bridge had and lost) answers BOTH of these backwards.
    #[test]
    fn the_class_field_decides_not_the_slash_in_the_symbol() {
        let slashless_crypto: serde_json::Value =
            serde_json::from_str(r#"{"symbol":"BTCUSD","class":"crypto","tradable":true}"#)
                .unwrap();
        assert_eq!(
            parse_asset_properties(&slashless_crypto).unwrap().1.asset_class,
            Some(AssetClass::CryptoSpot)
        );
        let slashed_equity: serde_json::Value =
            serde_json::from_str(r#"{"symbol":"BRK/B","class":"us_equity","tradable":true}"#)
                .unwrap();
        assert_eq!(
            parse_asset_properties(&slashed_equity).unwrap().1.asset_class,
            Some(AssetClass::Equity)
        );
    }

    /// An ETF says `us_equity` like every other listed name, so it answers [`AssetClass::Equity`].
    /// Pinned because the taxonomy HAS an `Etf` variant and the temptation is to reach for it:
    /// nothing on this entry distinguishes the two, and a guess here is stored as a fetch.
    #[test]
    fn an_etf_is_whatever_the_venue_called_it() {
        let spy: serde_json::Value = serde_json::from_str(
            r#"{"symbol":"SPY","class":"us_equity","name":"SPDR S&P 500 ETF Trust","tradable":true}"#,
        )
        .unwrap();
        assert_eq!(parse_asset_properties(&spy).unwrap().1.asset_class, Some(AssetClass::Equity));
    }

    /// Absent, empty, unknown and wrong-typed all read as "the venue said nothing" — and the row
    /// still parses, because the class is not a gate here.
    #[test]
    fn an_unrecognised_class_is_unknown_not_a_guess() {
        for body in [
            r#"{"symbol":"X","tradable":true}"#,
            r#"{"symbol":"X","class":"","tradable":true}"#,
            r#"{"symbol":"X","class":"US_EQUITY","tradable":true}"#,
            r#"{"symbol":"X","class":"us_future","tradable":true}"#,
            // `/v1/assets` lists no option contract, so no class the catalog cannot build
            r#"{"symbol":"X","class":"us_option","tradable":true}"#,
            r#"{"symbol":"X","class":7,"tradable":true}"#,
        ] {
            let a: serde_json::Value = serde_json::from_str(body).unwrap();
            let (symbol, f) = parse_asset_properties(&a)
                .unwrap_or_else(|| panic!("still a tradable row, class or no class: {body}"));
            assert_eq!(symbol, "X");
            assert_eq!(f.asset_class, None, "{body}");
        }
    }

    /// The contract is built from the entry's FIELDS: `exchange` reaches [`ContractEquity`], an empty
    /// one stays `None`, and crypto carries no spec.
    #[test]
    fn contract_of_reads_the_exchange_field() {
        let aapl: serde_json::Value = serde_json::from_str(
            r#"{"symbol":"AAPL","class":"us_equity","exchange":"NASDAQ","tradable":true}"#,
        )
        .unwrap();
        assert_eq!(
            contract_of(&aapl),
            Some(Contract::Equity(ContractEquity {
                exchange: Some("NASDAQ".to_string()),
                currency: Some(vike_model::Asset::USD),
            }))
        );
        let no_exchange: serde_json::Value =
            serde_json::from_str(r#"{"symbol":"X","class":"us_equity","exchange":""}"#).unwrap();
        assert_eq!(
            contract_of(&no_exchange),
            Some(Contract::Equity(ContractEquity {
                exchange: None,
                currency: Some(vike_model::Asset::USD),
            }))
        );
        let btc: serde_json::Value =
            serde_json::from_str(r#"{"symbol":"BTC/USD","class":"crypto","exchange":"CRYPTO"}"#)
                .unwrap();
        assert_eq!(contract_of(&btc), Some(Contract::CryptoSpot));
    }

    #[test]
    fn untradable_asset_is_none() {
        let a: serde_json::Value =
            serde_json::from_str(r#"{"symbol":"XXX","tradable":false}"#).unwrap();
        assert!(parse_asset_properties(&a).is_none());
    }
}
