//! **What the venue lets THIS account margin one coin at** (decision 0181): the leverage the
//! tradehub may size an account's orders against when the operator states `account.leverage`.
//!
//! Two PUBLIC `/info` reads, both unauthenticated (a key signs nothing here):
//!
//! * `meta` — the coin's `maxLeverage`, the venue's own ceiling for the instrument (it falls with
//!   the coin's tier: 40x for BTC, 3x for a thin one). A coin the universe does not list, or that
//!   is isolated-only (`onlyIsolated`, `marginMode` `strictIsolated`/`noCross`), is refused: the engine
//!   trades cross margin.
//! * `activeAssetData` — the account's OWN leverage setting for that coin (`leverage.type` and
//!   `leverage.value`). The venue margins an order at THAT figure, whatever the engine believes, so
//!   the answer is the lower of the two. An ISOLATED setting is refused (the engine would margin
//!   cross while the venue margins the wallet of one position).
//!
//! The answer is a CAP, not a setting: nothing in THIS module sends `updateLeverage`. If the account
//! holds 20x cross on the coin and the operator states 10x, the engine's gate uses 10x and the venue
//! keeps enforcing 20x underneath it. The one `updateLeverage` this bridge sends is the exec thread's
//! margin guard (`crates/bridges/hyperliquid/src/execution/mod.rs`'s module doc; TESTNET only, never on a `live`
//! account), at an ORDER, to switch a coin
//! the account holds ISOLATED to cross while KEEPING the figure it holds: it never lowers or raises a
//! cross leverage, so this cap is what it was. ⚠ The guard runs at the first order, after the cap read
//! at the adapter's start: an isolated mounted coin is refused here (`cap_from_reads`) until the guard
//! has switched it and `account.active` goes off and on (a fresh read); on a `live` account nothing
//! switches it, so the operator sets the coin to cross in the Hyperliquid app first.
//!
//! The cost is two weight-20 reads (plus the weight-60 `userRole` read when the account row names no
//! address and the key's own address must be resolved), once per adapter start of an account that
//! states a leverage, and nothing for any other account. The reads ride the per-IP weight window the
//! newest adapter start opened (`crate::adapter::adapter_window_transport`), so they are charged to the
//! budget the adapter spends, and the gatewayhub keeps a confirmed answer for the adapter's lifetime
//! (`LeverageCapabilities`), so an `AdapterStart` that finds the adapter running spends nothing.

use serde_json::Value;
use vike_bridge_core::transport::VenueApiError;
use vike_model::AccountTier;
use vike_model::accounts::account_keys::AccountLabel;
use vike_secrets::account_credentials::AccountCredentials;

use crate::config;
use crate::refusals::{RefusalHyperliquidAccount, RefusalHyperliquidLeverage};

/// The `/info` body of the account's leverage on `coin`. Exposed so a test pins the wire shape.
#[must_use]
pub fn active_asset_data_body(user: &str, coin: &str) -> Value {
    serde_json::json!({ "type": "activeAssetData", "user": user, "coin": coin })
}

/// The cap from the two answers, PURE: the lower of the coin's `maxLeverage` in `meta` and the
/// account's cross leverage in `active`. Every shape this does not understand is a refusal in words,
/// never a guess.
///
/// # Errors
/// The coin is not a listed core perpetual, is isolated-only, or the account holds an isolated
/// leverage on it; or a field is missing or not a usable figure (`>= 1`).
pub fn cap_from_reads(
    meta: &Value,
    active: &Value,
    coin: &str,
) -> Result<f64, RefusalHyperliquidLeverage> {
    let coin_owned = || coin.to_string();
    let row = meta
        .get("universe")
        .and_then(Value::as_array)
        .and_then(|rows| rows.iter().find(|r| r.get("name").and_then(Value::as_str) == Some(coin)))
        .ok_or_else(|| RefusalHyperliquidLeverage::NotListed { coin: coin_owned() })?;
    if row.get("isDelisted").and_then(Value::as_bool) == Some(true) {
        return Err(RefusalHyperliquidLeverage::Delisted { coin: coin_owned() });
    }
    let margin_mode = row.get("marginMode").and_then(Value::as_str);
    if row.get("onlyIsolated").and_then(Value::as_bool) == Some(true)
        || matches!(margin_mode, Some("strictIsolated" | "noCross"))
    {
        return Err(RefusalHyperliquidLeverage::IsolatedOnly { coin: coin_owned() });
    }
    let venue_max = row
        .get("maxLeverage")
        .and_then(Value::as_f64)
        .filter(|x| x.is_finite() && *x >= 1.0)
        .ok_or_else(|| RefusalHyperliquidLeverage::NoMaxLeverage { coin: coin_owned() })?;
    let leverage = active
        .get("leverage")
        .ok_or_else(|| RefusalHyperliquidLeverage::NoLeverage { coin: coin_owned() })?;
    if leverage.get("type").and_then(Value::as_str) != Some("cross") {
        return Err(RefusalHyperliquidLeverage::NotCross { coin: coin_owned() });
    }
    let held = leverage
        .get("value")
        .and_then(Value::as_f64)
        .filter(|x| x.is_finite() && *x >= 1.0)
        .ok_or_else(|| RefusalHyperliquidLeverage::NoCrossLeverage { coin: coin_owned() })?;
    Ok(venue_max.min(held))
}

/// Ask the venue what `creds` may margin the perpetual of USER name `symbol` (`BTCUSDC.P`, decision 0290) at on
/// `tier`'s network, at that network's `trade` row in `urls` (hyperliquid's address rows): the coin is the one
/// that network's `meta` lists under that user name. See the module doc for the cost.
///
/// # Errors
/// No key on the account, the row is refused, the account's book cannot be named, a read failed, no core
/// perpetual of `meta` is named `symbol`, or [`cap_from_reads`] refused. The text is the operator's sentence and
/// never carries a credential.
pub fn confirmed_leverage_cap(
    tier: AccountTier,
    creds: &AccountCredentials<'_>,
    urls: &vike_venues::venue_urls::VenueUrls,
    label: &AccountLabel,
    symbol: &str,
) -> Result<f64, String> {
    let Some(hl) = config::load(tier, creds) else {
        return Err(RefusalHyperliquidAccount::NoKey.to_string());
    };
    let rest = config::base_url(
        hl.network,
        urls,
        vike_venues::venue_urls::UrlChannel::Trade,
        vike_venues::venue_urls::UrlProtocol::Rest,
    )
    .map_err(|e| e.to_string())?;
    // The newest adapter start's per-IP window, not a fresh one: these are up to three reads (meta 20,
    // activeAssetData 20, userRole 60) of the budget the adapter spends too. The caller keeps the answer for
    // the adapter's lifetime (`vike-gatewayhub`'s `LeverageCapabilities`), so a re-ask reaches here only on a
    // restart or a changed stated leverage.
    let transport = crate::adapter::adapter_window_transport(hl.network, rest);
    let user = match hl.account_address {
        Some(address) => address,
        None => {
            // The key IS the account, or an agent wallet for another: only the venue knows, and an
            // unconfirmed answer reads a different (empty) book.
            let signer =
                crate::signing::Signer::from_private_key(hl.private_key.expose(), hl.network)
                    .map_err(|why| RefusalHyperliquidAccount::KeyUnusable { why }.to_string())?;
            let master = crate::adapter::resolve_master(&transport, signer.address(), label);
            if !master.confirmed {
                return Err(RefusalHyperliquidAccount::MasterUnconfirmed.to_string());
            }
            master.address
        }
    };
    let meta = transport
        .info(&serde_json::json!({ "type": "meta" }))
        .map_err(|e| unread("meta")(e).to_string())?;
    let coin = coin_of_perpetual(&meta, symbol).map_err(|refusal| refusal.to_string())?;
    let active = transport
        .info(&active_asset_data_body(&user, &coin))
        .map_err(|e| unread("activeAssetData")(e).to_string())?;
    cap_from_reads(&meta, &active, &coin).map_err(|refusal| refusal.to_string())
}

/// The refusal of a failed keyless `/info` read of `what` ([`RefusalHyperliquidAccount::Unread`]), for a
/// `map_err`: this ask's and `crate::reconcile::venue_read`'s.
pub(crate) fn unread(
    what: &'static str,
) -> impl FnOnce(VenueApiError) -> RefusalHyperliquidAccount {
    move |e| RefusalHyperliquidAccount::Unread { what, why: e.to_string() }
}

/// The coin `meta` lists the core perpetual of USER name `symbol` under (`BTCUSDC.P` -> `BTC`, `KPEPEUSDC.P` ->
/// `kPEPE`), named by the name its kept row stores (`crate::instrument::symbology::Symbology`).
///
/// # Errors
/// No core perpetual of `meta` is named `symbol`; with no stored names to read, the words name the fix.
fn coin_of_perpetual(meta: &Value, symbol: &str) -> Result<String, RefusalHyperliquidLeverage> {
    let symbology = crate::instrument::symbology::Symbology::from_meta(meta, &Value::Null);
    symbology.coin_for(symbol).map(str::to_string).ok_or_else(|| {
        let fix = symbology.why_unnamed().map(|why| format!("; {why}")).unwrap_or_default();
        RefusalHyperliquidLeverage::NoPerpetualNamed { symbol: symbol.to_string(), fix }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::held;
    use serde_json::json;

    fn meta() -> Value {
        json!({"universe": [
            {"name": "BTC", "szDecimals": 5, "maxLeverage": 40},
            {"name": "ETH", "szDecimals": 4, "maxLeverage": 25},
            {"name": "HPOS", "szDecimals": 2, "maxLeverage": 3, "onlyIsolated": true},
            {"name": "STRICT", "szDecimals": 1, "maxLeverage": 3, "marginMode": "strictIsolated"},
            {"name": "OLD", "szDecimals": 1, "maxLeverage": 3, "isDelisted": true},
        ]})
    }

    /// **A key with a bad character is refused in words that carry no character of it.** The refusal
    /// reaches the tradehub's `tracing::error!`; `hex::decode`'s own error names the character and its
    /// position. The key holds characters the refusal's words never use (digits and capitals), and no
    /// address is configured, so the key is parsed before any read leaves the box.
    #[test]
    fn a_malformed_key_is_refused_without_one_character_of_it() {
        use vike_secrets::account_credentials::CredentialFields;

        let key = "0123456789QZXWJV".repeat(4);
        assert!(hex::decode(&key).unwrap_err().to_string().contains('Q'), "the control leaks");
        let fields = CredentialFields::from_pairs([(config::PRIVATE_KEY, key.as_str())]);
        let creds = AccountCredentials::new(Some(1), Some(&fields), None);

        let seed = vike_venues::venue_urls::VenueUrls::seed(crate::transport::consts::VENUE.word());
        let why = confirmed_leverage_cap(
            AccountTier::Demo,
            &creds,
            &seed,
            &AccountLabel::Default,
            "BTCUSDC.P",
        )
        .unwrap_err();
        let network = vike_model::VenueNetwork::Testnet;
        let unusable = crate::signing::Signer::from_private_key(&key, network)
            .err()
            .expect("the key does not parse");
        let refusal = RefusalHyperliquidAccount::KeyUnusable { why: unusable };
        assert_eq!(why, refusal.to_string(), "it is still a refusal in words");
        // secret-absent: no character of the planted private key
        assert!(key.chars().all(|c| !why.contains(c)), "a character of the key is in: {why}");
    }

    #[test]
    fn the_request_names_the_user_and_the_coin() {
        assert_eq!(
            active_asset_data_body("0xabc", "BTC"),
            json!({"type": "activeAssetData", "user": "0xabc", "coin": "BTC"})
        );
    }

    /// The perpetual a USER name names is asked by its coin (decision 0290); an old spelling names none.
    #[test]
    fn a_user_name_is_asked_by_its_perpetuals_coin() {
        assert_eq!(coin_of_perpetual(&meta(), "BTCUSDC.P").as_deref(), Ok("BTC"));
        assert_eq!(coin_of_perpetual(&meta(), "HPOSUSDC.P").as_deref(), Ok("HPOS"));
        let why = coin_of_perpetual(&meta(), "BTC").expect_err("the coin is no user name");
        let RefusalHyperliquidLeverage::NoPerpetualNamed { symbol, .. } = &why else {
            panic!("{why}")
        };
        assert_eq!(symbol, "BTC");
    }

    /// The lower of the venue's coin ceiling and the account's own cross leverage, either way round.
    #[test]
    fn the_cap_is_the_lower_of_the_coin_ceiling_and_the_accounts_cross_leverage() {
        assert_eq!(cap_from_reads(&meta(), &held("cross", 20), "BTC"), Ok(20.0));
        assert_eq!(cap_from_reads(&meta(), &held("cross", 50), "BTC"), Ok(40.0));
        assert_eq!(cap_from_reads(&meta(), &held("cross", 20), "ETH"), Ok(20.0));
        assert_eq!(cap_from_reads(&meta(), &held("cross", 30), "ETH"), Ok(25.0));
    }

    /// Everything the engine cannot margin as it models it is a refusal with the reason, not a cap.
    #[test]
    fn what_the_engine_cannot_margin_is_refused() {
        use RefusalHyperliquidLeverage::{
            Delisted, IsolatedOnly, NoCrossLeverage, NoLeverage, NotCross, NotListed,
        };
        let cross = held("cross", 20);
        let owned = |coin: &str| coin.to_string();
        for (name, refusal) in [
            ("HPOS", IsolatedOnly { coin: owned("HPOS") }),
            ("STRICT", IsolatedOnly { coin: owned("STRICT") }),
            ("OLD", Delisted { coin: owned("OLD") }),
            ("NOPE", NotListed { coin: owned("NOPE") }),
        ] {
            assert_eq!(cap_from_reads(&meta(), &cross, name), Err(refusal), "{name}");
        }
        let btc = owned("BTC");
        let err = cap_from_reads(&meta(), &held("isolated", 20), "BTC");
        assert_eq!(err, Err(NotCross { coin: btc.clone() }));
        let none = cap_from_reads(&meta(), &json!({"coin": "BTC"}), "BTC");
        assert_eq!(none, Err(NoLeverage { coin: btc.clone() }));
        let zero = cap_from_reads(&meta(), &held("cross", 0), "BTC");
        assert_eq!(zero, Err(NoCrossLeverage { coin: btc.clone() }));
        assert_eq!(cap_from_reads(&json!({}), &cross, "BTC"), Err(NotListed { coin: btc }));
    }
}
