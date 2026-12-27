//! The Binance live smokes' one way to the DEMO credentials: the fields of the DEFAULT binance
//! account at tier `demo`, resolved through `vike_secrets::smoke_directory`, so no other account's
//! key can reach a smoke that uses it. The `binance_smokes` binary (`main.rs` beside it) declares it
//! ONCE by a plain `mod demo_credentials;` (the only shape `scripts/refuse_live_credentials.sh` follows
//! into a lane target) and each member reads it as `crate::demo_credentials`; it reads the
//! credential store, so it stays a test file and never moves into a library. Beside the demo hosts
//! it picks the dated contract a smoke trades off the demo listing ([`demo_quarterly`]).

use vike_binance::execution::BinanceUrls;
use vike_model::AccountTier;
use vike_model::accounts::account_keys::AccountLabel;
use vike_secrets::credentials::{Credentials, api_credentials};
use vike_venues::venue_urls::VenueUrls;

/// The DEMO account's exec addresses, looked up in the release's seed
/// (`crates/vike-venues/src/venue_urls.rs`'s `VENUE_URL_SEED`) exactly as a demo start looks them up
/// (`vike_binance::execution::BinanceUrls::resolve`): the hosts every smoke here dials.
pub fn demo_hosts() -> BinanceUrls {
    BinanceUrls::resolve(&VenueUrls::seed("binance"), AccountTier::Demo)
        .expect("the seed holds every binance demo row")
}

/// The exchange symbol (`BTCUSDT_<YYMMDD>`, lane suffix stripped) of the `base`/`quote` pair's nearest QUARTERLY on
/// the DEMO listing (`coin_m`: the COIN-M book), read at run time through the bridge's own catalog on the seed's demo
/// hosts (`CatalogProviderBinance::demo_perp_listing` / `demo_coin_m_listing`), so no smoke names a dated symbol that
/// stops trading at its delivery. The row's `contractType` is `CURRENT_QUARTER` or `NEXT_QUARTER` and the delivery
/// guard still takes an opening order on it (`vike_venues::venue_delivery_guard::delivery_verdict`). Panics, naming
/// the pair, when the listing cannot be read or holds no such row, or when the row's name states another day than its
/// own `deliveryDate`.
pub fn demo_quarterly(coin_m: bool, base: &str, quote: &str) -> String {
    use vike_binance::catalog::CatalogProviderBinance;
    use vike_venues::venue_delivery_guard::{
        DeliveryGuardVerdict, delivery_guard_for, delivery_verdict,
    };
    let catalog = CatalogProviderBinance::from_urls(&VenueUrls::seed("binance"))
        .expect("the seed holds every binance row");
    let listing = if coin_m { catalog.demo_coin_m_listing() } else { catalog.demo_perp_listing() };
    let rows = listing.unwrap_or_else(|e| panic!("the demo listing could not be read: {e}"));
    let now = vike_model::now_ms();
    let (name, expiry_ms) = rows
        .into_iter()
        .filter(|r| r.base == base && r.quote == quote)
        .filter(|r| matches!(r.contract_type.as_deref(), Some("CURRENT_QUARTER" | "NEXT_QUARTER")))
        .filter_map(|r| match r.contract {
            vike_model::Contract::Future(f) => Some((r.raw_symbol, f.expiry_ms)),
            _ => None,
        })
        .filter(|(name, _)| {
            delivery_verdict("binance", name, now, false) == DeliveryGuardVerdict::Taken
        })
        .min_by_key(|(_, expiry_ms)| *expiry_ms)
        .unwrap_or_else(|| {
            panic!("the demo lists no {base}/{quote} quarterly an opening order may reach")
        });
    let day = |ms: i64| ms.div_euclid(vike_model::MS_PER_DAY);
    assert_eq!(
        delivery_guard_for("binance").expiry_of(&name).map(day),
        Some(day(expiry_ms)),
        "{name} names another day than its deliveryDate {expiry_ms}"
    );
    println!("PICKED {name}: the nearest {base}/{quote} quarterly, delivery {expiry_ms}");
    name.strip_suffix(".P").unwrap_or(&name).to_string()
}

/// The double-gate every smoke uses: the store's default DEMO account, or `None` after a
/// `tracing::warn!`, so the caller self-skips with `let Some(..) = .. else { return };`.
pub fn load_demo_credentials() -> Option<Credentials> {
    let directory = vike_secrets::smoke_directory();
    let account = directory.credentials_for("binance", &AccountLabel::Default, AccountTier::Demo);
    let creds = api_credentials(&account, "binance");
    if creds.is_none() {
        tracing::warn!(target: "vike_binance", "SKIP: BINANCE_DEMO creds absent");
    }
    creds
}

/// [`load_demo_credentials`], and the absence also said on stdout, for a smoke whose skip must be SEEN: the
/// fine-tick smokes, enrolled in the order-lifecycle job whose skip-honesty step greps for `SKIP:`.
///
/// ⚠ The `println!` is not decoration and not a duplicate: this skip's whole visibility rests on
/// one line of output, and `vike_log::test_init` builds its filter from `RUST_LOG`/`VIKE_LOG` — so
/// under `RUST_LOG=error` the `tracing::warn!` alone is dropped and an unconfigured box reads as a
/// green proof.
pub fn load_demo_credentials_loudly() -> Option<Credentials> {
    let creds = load_demo_credentials();
    if creds.is_none() {
        println!("SKIP: BINANCE_DEMO creds absent — nothing was measured");
    }
    creds
}
