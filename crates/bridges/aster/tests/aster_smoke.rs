//! LIVE smoke tests for the Aster bridge. Both are `#[ignore]`d and self-skip when no aster account
//! in the credential store holds its `USER` + `PRIVATE_KEY` pair, so they never run in CI and never
//! fail a credential-less box.
//!
//! The account is the DEFAULT aster account at tier `live` (mainnet) when one holds its pair, else
//! the default account at tier `demo` (testnet) — `resolve` below; each signs on its own tier's
//! network (`crates/bridges/aster/src/transport/urls.rs`'s `AsterUrls::exec` over the release's rows), as
//! `VenueAdapterAster` would.
//! The `trade` agent (Read/Perp/Spot, no withdraw) was live-mainnet-verified: `GET /fapi/v3/balance`
//! → 200 OK. The read-only `live_balance_auth` reproduces that; it's safe (no orders, no funds).
//!
//! `live_order_roundtrip` submits a REAL far-from-market order on whatever network the account
//! targets (MAINNET for the `live` one), so it is DOUBLE-gated: `#[ignore]` AND requires
//! `ASTER_SMOKE_ORDER=1`.
//! On an unfunded account the venue rejects it (no funds move); a funded/testnet account is needed to
//! observe an accept/fill. Run:
//!   cargo test -p vike-aster --test integration -- --ignored --nocapture aster_smoke::
//!   ASTER_SMOKE_ORDER=1 cargo test -p vike-aster --test integration aster_smoke::live_order -- --ignored --nocapture

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use vike_bridge_core::{rest::VenueRest, signer::Signer};
use vike_model::AccountTier;
use vike_model::accounts::account_keys::AccountLabel;
use vike_order_sessions::test_support::table;
use vike_secrets::credentials::Credentials;

fn now_us() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_micros() as i64
}

/// The account's exec hosts at `tier`, on the release's rows (`VenueUrls::seed`).
fn execution_urls(tier: AccountTier) -> vike_aster::transport::urls::AsterUrls {
    let seed = vike_venues::venue_urls::VenueUrls::seed(vike_aster::transport::urls::VENUE.word());
    vike_aster::transport::urls::AsterUrls::exec(&seed, tier)
        .expect("the seed holds aster's exec rows")
}

/// The default aster account's pair at tier `live`, else at tier `demo`, with the tier (= the
/// network) it signs on; `None` ⇒ the test self-skips.
fn resolve() -> Option<(AccountTier, Credentials)> {
    let dir = vike_secrets::smoke_directory();
    [AccountTier::Live, AccountTier::Demo].into_iter().find_map(|tier| {
        let creds = dir.credentials_for(
            vike_aster::transport::urls::VENUE.word(),
            &AccountLabel::Default,
            tier,
        );
        vike_aster::transport::sign::load_aster_credentials(&creds).map(|c| (tier, c))
    })
}

/// Read-only auth proof: a signed `GET /fapi/v3/balance` must return 200 with a JSON balance array.
/// A wrong EIP-712 signature (field, nonce, domain, or param order) fails this with a non-200.
#[test]
#[ignore = "live: signed GET /fapi/v3/balance with real creds (read-only, no orders)"]
fn live_balance_auth() {
    let Some((env, creds)) = resolve() else {
        eprintln!("SKIP live_balance_auth: no live or demo aster account holds USER + PRIVATE_KEY");
        return;
    };
    let signer = vike_aster::transport::sign::SignerAster::new(&creds, now_us);
    let prepared = signer.prepare(&[], "GET", "/fapi/v3/balance");
    let host = execution_urls(env).fapi_rest;
    let url = format!("{host}/fapi/v3/balance?{}", prepared.query);
    let agent = vike_transport::http::blocking_agent_with_timeout(Duration::from_secs(15));
    let mut response = agent.get(&url).call().expect("network reaching Aster");
    let status = response.status();
    let body = response.body_mut().read_to_string().unwrap_or_default();
    eprintln!("balance status={status} body={}", body.chars().take(300).collect::<String>());
    assert_eq!(status.as_u16(), 200, "auth failed ({env:?}): {body}");
    let v: serde_json::Value = serde_json::from_str(&body).expect("balance JSON");
    assert!(v.is_array(), "expected a balance array, got: {body}");
}

/// Full signed-order round-trip: submit a tiny far-from-market LIMIT and cancel it. The venue MUST
/// return a terminal event (Accepted on a funded account, Rejected on an unfunded one) — either way
/// proving the signed order path reaches Aster. DOUBLE-gated (`#[ignore]` + `ASTER_SMOKE_ORDER=1`)
/// because it places a REAL order on the account's network (mainnet for the `live` account).
#[test]
#[ignore = "live: submits a REAL far-from-market order (mainnet for a live account); needs ASTER_SMOKE_ORDER=1"]
fn live_order_roundtrip() {
    if std::env::var("ASTER_SMOKE_ORDER").as_deref() != Ok("1") {
        eprintln!("SKIP live_order_roundtrip: set ASTER_SMOKE_ORDER=1 to place a REAL order");
        return;
    }
    let Some((env, creds)) = resolve() else {
        eprintln!("SKIP live_order_roundtrip: no live or demo aster account holds its pair");
        return;
    };
    let symbol_name = "BTCUSDT";
    let (properties, _base) = vike_aster::fetch_aster_properties(
        execution_urls(env),
        &creds,
        &format!("{symbol_name}.P"),
    )
    .unwrap_or_default();
    let rest = vike_aster::execution::rest::perp::VenueRestAsterPerp {
        signer: vike_aster::transport::sign::SignerAster::new(&creds, now_us),
        transport: vike_bridge_core::transport::UreqTransport::new("aster"),
        base_url: execution_urls(env).fapi_rest.to_string(),
        symbol: symbol_name.to_string(),
        properties,
        leverage: 1.0,
        builder: None,
        sessions: vike_order_sessions::test_support::table(),
    };
    let order_client_id = vike_model::OrderClientId::from(format!("smoke-{}", now_us()));
    let req = vike_model::OrderRequest {
        order_client_id: vike_order_sessions::test_support::key(order_client_id.as_str()),
        venue: vike_model::Venue::Aster,
        symbol: symbol_name.into(),
        side: 1,
        qty: 0.001,
        order_type: vike_model::OrderType::Limit,
        price: Some(1000.0), // far below BTC mark → never fills; canceled anyway
        ..Default::default()
    };
    let events = rest.submit_order(&req, &table());
    eprintln!("submit -> {events:?}");
    assert!(!events.is_empty(), "expected a terminal/accept event from the venue");
    let _ = rest.cancel_order(
        vike_order_sessions::test_support::key(order_client_id.as_str()),
        &vike_order_sessions::test_support::table(),
    );
}
