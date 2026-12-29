//! LIVE Polymarket user-channel smoke — real-money Polygon **mainnet** behind the geo proxy.
//! `#[ignore]`d and self-skips unless the default `live` polymarket account holds its
//! `PRIVATE_KEY` field in the credential store. Order
//! placement is geo-blocked, so run WITH the Dublin SOCKS proxy — each test asserts the Irish
//! egress itself, once its credentials are found and before anything trades
//! (`vike_polymarket::DUBLIN_EGRESS_COUNTRY`, decision 0095):
//!
//! ```sh
//! cargo test -p vike-polymarket --features polymarket --test polymarket_smokes \
//!   -- --ignored --nocapture polymarket_user_smoke::
//! ```
//! The tunnel is `venue.polymarket.*` in the settings database (see `tests/polymarket_smokes/egress_support.rs`).
//!
//! Two layers, both exercising the real `spawn_polymarket_user_data_with_resync_tracked` pump + the
//! shared `OrderVenueIdTracker` re-keying against the live user WS:
//!
//! - **`place_cancel_roundtrip` (SAFE — no fill risk):** rests a NON-filling BUY @ 0.01 (far below
//!   any real mid), spawns the pump, cancels over REST, and asserts the pump delivers a WS-sourced
//!   `OrderCanceled` **re-keyed to our order client id**. Proves connect → subscribe → decode(order
//!   CANCELLATION) → registry re-key → deliver, live.
//! - **`fill_lane` (REAL MONEY — opt-in `POLY_FILL_SMOKE=1`):** crosses the spread with a tiny
//!   marketable order, asserts a pump-delivered fill re-keyed to our order client id, then best-effort
//!   flattens. The genuine "trust live fills" gate — the maker/taker trade decode can only be
//!   proven by an actual fill. Keep the notional at the venue minimum.
//!
//! Field shapes (trade `status`, `maker_orders[]`, order `type`) are pinned from Polymarket docs +
//! a third-party adapter, not a prior live capture — this smoke is where any residual drift surfaces.

use std::time::{Duration, Instant};

use vike_bridge_core::eip712::eth_address_from_private_key;
use vike_execution::event_channel;
use vike_model::events::Event;
use vike_order_sessions::test_support::key;
use vike_polymarket::{
    OrderSideWire, OrderVenueIdTracker, PolymarketConfig, SignatureType, build_order,
    cancel_order_relayer, decode_user, ensure_l2, get_json, order_to_json, sign_order_1271,
    spawn_polymarket_user_data_with_resync_tracked,
};
use vike_venues::venue_urls::{UrlChannel, UrlProtocol};

use crate::egress_support;
use crate::polymarket_reconcile_smoke::live_account;

/// The CLOB base of the release's seed (a smoke reads no store).
fn clob() -> String {
    egress_support::seed_row(UrlChannel::Trade, UrlProtocol::Rest, "")
}

/// The user channel of the release's seed: the row plus `/ws/user`, as a live start dials it.
fn websocket_user() -> String {
    format!("{}/ws/user", egress_support::seed_row(UrlChannel::User, UrlProtocol::Websocket, ""))
}

use vike_polymarket::test_support::wait_event;

/// How long [`wait_event`] sleeps on the pump's empty ingest channel.
const POLL: Duration = Duration::from_millis(200);

fn now_ms() -> u128 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis())
}

/// 53-bit salt (the wire carries it as a JSON number; a wider salt rebuilds a different EIP-712
/// hash → "invalid signature"). Vary by call so repeated orders don't collide.
fn salt(nonce: u128) -> u128 {
    (now_ms().wrapping_add(nonce)) & ((1u128 << 53) - 1)
}

struct LiveContext {
    creds: PolymarketConfig,
    deposit_wallet: String,
    sig_type: SignatureType,
    relayer_key: String,
    relayer_address: String,
}

/// Whether the store holds the signing key — the cheap half of the live gate, checked FIRST so a
/// box with no credentials skips without probing the network.
fn has_private_key() -> bool {
    live_account(&vike_secrets::smoke_directory()).get("PRIVATE_KEY").is_some()
}

/// §0.2 egress guard: the region is asserted before anything authenticates or trades — a misrouted
/// run fails HERE, naming the observed IP, instead of looking like an ordinary network flake.
fn assert_dublin_egress() {
    let egress = vike_polymarket::check_expected_egress(
        Some(vike_polymarket::DUBLIN_EGRESS_COUNTRY),
        vike_polymarket::DEFAULT_EGRESS_PROBE,
    )
    .and_then(vike_polymarket::EgressCheck::into_result)
    .unwrap_or_else(|e| panic!("egress guard: {e}"));
    eprintln!("egress OK: {}", egress.expect("a region was declared, so the probe ran"));
}

/// Load creds + the deposit-wallet/relayer identity, or `None` to self-skip (live gate).
fn load_live_context() -> Option<LiveContext> {
    let dir = vike_secrets::smoke_directory();
    let account = live_account(&dir);
    let pk = account.get("PRIVATE_KEY")?.to_string();
    let relayer_address_value =
        account.get("RELAYER_API_KEY_ADDRESS").unwrap_or_default().to_string();
    let relayer_key = account.get("RELAYER_API_KEY").unwrap_or_default().to_string();
    let signer = eth_address_from_private_key(&pk).ok()?;
    let mut creds = PolymarketConfig {
        private_key: pk.into(),
        address: signer.clone(),
        relayer_key: relayer_key.clone().into(),
        relayer_address: relayer_address_value.clone(),
        ..Default::default()
    };
    let boot =
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as i64;
    ensure_l2(&mut creds, &clob(), boot).ok()?;
    // The account's funder is a Polymarket DEPOSIT WALLET → signatureType POLY_1271 (default),
    // maker == the deposit wallet; the EOA key is the authorized signer.
    let deposit_wallet = account.get("FUNDER")?.to_string();
    let sig_type = match account.get("SIGNATURE_TYPE") {
        Some("0") => SignatureType::Eoa,
        Some("1") => SignatureType::PolymarketProxy,
        Some("2") => SignatureType::PolymarketGnosisSafe,
        _ => SignatureType::Polymarket1271,
    };
    Some(LiveContext {
        creds,
        deposit_wallet,
        sig_type,
        relayer_key,
        relayer_address: relayer_address_value,
    })
}

/// Discover a liquid token with a safe midpoint, plus its market (condition id) and NegRisk flag.
/// Reads route through the proxy (clob is DNS-blocked here).
fn discover_token(mid_range: std::ops::Range<f64>) -> Option<(String, String, bool, f64)> {
    let markets = get_json(&clob(), "/sampling-markets", "").ok()?;
    let empty = Vec::new();
    let data = markets.get("data").and_then(|d| d.as_array()).unwrap_or(&empty);
    for m in data {
        let neg_risk = m.get("neg_risk").and_then(|n| n.as_bool()).unwrap_or(false);
        let condition_id =
            m.get("condition_id").and_then(|c| c.as_str()).unwrap_or_default().to_string();
        if condition_id.is_empty() {
            continue;
        }
        for tk in m.get("tokens").and_then(|t| t.as_array()).unwrap_or(&empty) {
            let Some(tid) = tk.get("token_id").and_then(|x| x.as_str()).filter(|s| !s.is_empty())
            else {
                continue;
            };
            let mid =
                get_json(&clob(), "/midpoint", &format!("token_id={tid}")).ok().and_then(|v| {
                    v.get("mid").and_then(|m| m.as_str()).and_then(|s| s.parse::<f64>().ok())
                });
            if let Some(mid) = mid
                && mid_range.contains(&mid)
            {
                return Some((tid.to_string(), condition_id, neg_risk, mid));
            }
        }
    }
    None
}

/// Sign + submit a relayer (deposit-wallet) order; returns the CLOB `orderID`.
fn place_relayer(
    ctx: &LiveContext,
    token_id: &str,
    price: f64,
    size: f64,
    side: OrderSideWire,
    neg_risk: bool,
    nonce: u128,
) -> Option<String> {
    use vike_polymarket::submit_order_relayer;
    let order_signer = &ctx.deposit_wallet; // POLY_1271: order.signer == the deposit wallet
    let order = build_order(
        price,
        size,
        side,
        vike_model::PolymarketTokenId::from_word(token_id).ok()?,
        &ctx.deposit_wallet,
        order_signer,
        ctx.sig_type,
        now_ms(),
        salt(nonce),
        neg_risk,
        [0u8; 32],
    );
    let sig = sign_order_1271(&order, ctx.creds.private_key.expose()).ok()?;
    let obj = order_to_json(&order, &sig, 0); // GTC smoke → "no expiry"
    let response = submit_order_relayer(
        &clob(),
        &ctx.creds,
        obj,
        "GTC",
        &ctx.relayer_key,
        &ctx.relayer_address,
        false,
    )
    .ok()?;
    response.get("orderID").and_then(|o| o.as_str()).filter(|s| !s.is_empty()).map(str::to_string)
}

#[test]
#[ignore = "LIVE real-money mainnet + proxy — run manually (see module doc)"]
fn place_cancel_roundtrip() {
    vike_log::test_init();
    egress_support::declare_from_the_settings_database();
    if !has_private_key() {
        tracing::warn!(target: "vike_polymarket", "SKIP: POLY creds absent");
        return;
    }
    assert_dublin_egress();
    let Some(ctx) = load_live_context() else {
        tracing::warn!(target: "vike_polymarket", "SKIP: could not derive the EOA or the L2 creds");
        return;
    };
    let Some((token_id, condition_id, neg_risk, mid)) = discover_token(0.15..0.85) else {
        tracing::warn!(target: "vike_polymarket", "SKIP: no token with a safe midpoint");
        return;
    };
    tracing::info!(target: "vike_polymarket", "token={token_id} market={condition_id} neg_risk={neg_risk} mid={mid}");

    // Rest a NON-filling BUY @ 0.01 (mid > 0.15 → cannot fill), ~$1.20 notional.
    let price = 0.01;
    let size = (1.2_f64 / price).ceil();
    let orderid = place_relayer(&ctx, &token_id, price, size, OrderSideWire::Buy, neg_risk, 1)
        .expect("submit accepted (proves the V2 signature)");
    tracing::info!(target: "vike_polymarket", "rested order {orderid}");

    // Register it under a test order client id and attach the pump on the SAME registry.
    let order_client_id = format!("smoke-{}", now_ms() % 100_000_000);
    let order_key = key(&order_client_id);
    let registry = OrderVenueIdTracker::new();
    let _ = registry.on_accept(order_key, &orderid, 1);
    let (tx, mut rx) = event_channel(1024);
    let feed = spawn_polymarket_user_data_with_resync_tracked(
        websocket_user(),
        ctx.creds.clone(),
        vec![condition_id],
        registry.clone(),
        tx,
        Vec::new, // no history replay: the smoke asserts what the LIVE pump delivers
        None,
    );
    std::thread::sleep(Duration::from_secs(3)); // WS connect + subscribe settle

    // Cancel over REST → the venue emits an order CANCELLATION on the USER channel.
    cancel_order_relayer(&clob(), &ctx.creds, &orderid, &ctx.relayer_key, &ctx.relayer_address)
        .expect("cancel accepted");

    // The pump must decode that CANCELLATION and re-key it to OUR order client id.
    let got = wait_event(
        &mut rx,
        Instant::now() + Duration::from_secs(25),
        POLL,
        |e| matches!(e, Event::OrderCanceled(c) if c.order_client_id == order_key),
    );
    feed.shutdown().expect("pump shutdown");
    assert!(
        got.is_some(),
        "pump did not deliver a re-keyed OrderCanceled for {order_client_id} within 25s"
    );
    tracing::info!(target: "vike_polymarket", "✅ pump delivered re-keyed OrderCanceled for {order_client_id}");
}

#[test]
#[ignore = "LIVE REAL MONEY (fills!) — opt-in POLY_FILL_SMOKE=1; run manually"]
fn fill_lane() {
    vike_log::test_init();
    egress_support::declare_from_the_settings_database();
    if std::env::var("POLY_FILL_SMOKE").ok().as_deref() != Some("1") {
        tracing::warn!(target: "vike_polymarket", "SKIP: set POLY_FILL_SMOKE=1 to run the real-money fill test");
        return;
    }
    if !has_private_key() {
        tracing::warn!(target: "vike_polymarket", "SKIP: POLY creds absent");
        return;
    }
    assert_dublin_egress();
    let Some(ctx) = load_live_context() else {
        tracing::warn!(target: "vike_polymarket", "SKIP: could not derive the EOA or the L2 creds");
        return;
    };
    let Some((token_id, condition_id, neg_risk, mid)) = discover_token(0.2..0.8) else {
        tracing::warn!(target: "vike_polymarket", "SKIP: no token with a safe midpoint");
        return;
    };
    // Cross the spread to fill: BUY at mid+0.05 (capped < 1.0). Venue-minimum notional (~$1.10).
    let buy_price = (mid + 0.05).min(0.98);
    let size = (1.1_f64 / buy_price).ceil();
    tracing::warn!(target: "vike_polymarket", "REAL-MONEY fill test: BUY {size} @ {buy_price} on {token_id}");

    let order_client_id = format!("fillsmoke-{}", now_ms() % 100_000_000);
    let order_key = key(&order_client_id);
    let registry = OrderVenueIdTracker::new();
    let (tx, mut rx) = event_channel(1024);
    // The lane the pump feeds, kept for the replay below — production's `client.rs` sends recovered
    // events into exactly this channel, so the smoke must too rather than inspecting them directly.
    let replay_tx = tx.clone();
    let feed = spawn_polymarket_user_data_with_resync_tracked(
        websocket_user(),
        ctx.creds.clone(),
        vec![condition_id],
        registry.clone(),
        tx,
        Vec::new, // no history replay: the smoke asserts what the LIVE pump delivers
        None,
    );
    std::thread::sleep(Duration::from_secs(3));

    let orderid = place_relayer(&ctx, &token_id, buy_price, size, OrderSideWire::Buy, neg_risk, 2)
        .expect("marketable submit accepted");
    // THE ACK RACE, live. This order is deliberately MARKETABLE, so the venue routinely matches it
    // before `place_relayer`'s HTTP response gets back here — meaning the pump has already seen the
    // trade frame for an id the registry could not re-key yet, and parked it
    // (`vike_polymarket::execution::pending_events`). `on_accept` hands those frames back; re-decoding them now
    // that the id resolves, and pushing them into the SAME lane, is precisely what `client.rs`'s
    // submit arm does in production. Discarding them instead would make this smoke time out on the
    // very race it exists to prove — after spending real money and leaving a position to flatten —
    // which is why `on_accept` is `#[must_use]`.
    for parked in registry.on_accept(order_key, &orderid, 1) {
        for event in decode_user(&parked.frame, &registry) {
            let _ = replay_tx.blocking_send(event);
        }
    }
    tracing::info!(target: "vike_polymarket", "marketable order {orderid} placed");

    // The pump must deliver a fill re-keyed to our order client id (bare Fill or the OrderFilled wrap).
    let fill = wait_event(&mut rx, Instant::now() + Duration::from_secs(30), POLL, |e| match e {
        Event::Fill(f) => f.order_client_id == order_key,
        Event::OrderFilled(w) => w.order_client_id == order_key,
        _ => false,
    });

    // ALWAYS best-effort flatten (real money): SELL the same size, crossing down. Ignore errors here
    // — surface them as a warning; the assertion below is what fails the test.
    let sell_price = (mid - 0.05).max(0.02);
    match place_relayer(&ctx, &token_id, sell_price, size, OrderSideWire::Sell, neg_risk, 3) {
        Some(id) => tracing::info!(target: "vike_polymarket", "flatten SELL {id} @ {sell_price}"),
        None => {
            tracing::error!(target: "vike_polymarket", "⚠ FLATTEN FAILED — check for a dangling {size}-share position on {token_id}")
        }
    }
    feed.shutdown().expect("pump shutdown");
    assert!(
        fill.is_some(),
        "pump did not deliver a re-keyed fill for {order_client_id} within 30s (position was best-effort flattened)"
    );
    tracing::info!(target: "vike_polymarket", "✅ pump delivered a re-keyed fill for {order_client_id}");
}
