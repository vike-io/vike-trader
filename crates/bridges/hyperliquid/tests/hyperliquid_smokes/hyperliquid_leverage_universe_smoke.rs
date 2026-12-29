//! LIVE **testnet** smoke for the margin guard and the account's-own-network universe
//! (`crates/bridges/hyperliquid/src/account/modes.rs`, `.../exec/universe.rs`): the proof the unit tests
//! (`execution/exec_margin_tests.rs`, a fake venue) cannot give.
//!
//!     cargo test -p vike-hyperliquid --test hyperliquid_smokes -- --ignored --nocapture hyperliquid_leverage_universe_smoke::
//!
//! ORDER-PLACING, **TESTNET ONLY**: credentials come from `common`'s `demo_credentials` (the default `demo`
//! hyperliquid account), the first assertion is that the network is the testnet, and nothing here names
//! the other tier. It rests ONE far-from-market GTC buy (15% under the mid, just over the 10 USD
//! minimum, cannot fill) and cancels it, and it MOVES one coin's margin mode on the testnet account and
//! puts it back: a `Drop` guard restores the original `activeAssetData` (type and figure) on every exit
//! path, and another cancels the order. A run killed from outside skips both: look at the coin named in
//! the `FINDING` lines and at the open orders of the testnet account.
//!
//! What it proves, in order (each prints a `FINDING` line, the measured answer):
//!   A. the two universes (public reads): the coins only one network lists, and that the asset indices
//!      differ between networks (so the exec universe MUST be the account's own);
//!   B. `updateLeverage` is accepted by the venue (the signature recovers): an idempotent cross at the
//!      figure the account holds;
//!   C. the guard: with the coin forced to ISOLATED (flat), the first order through the REAL exec client
//!      is preceded by the switch — afterwards the venue reports the coin CROSS at the same figure and
//!      the order is accepted; the order is cancelled and nothing rests;
//!   D. a coin only the OTHER network lists is refused in words naming the account's network, with
//!      nothing placed; and a coin only THIS network lists (when there is one today) is accepted.

use crate::common;
use common::demo_credentials;

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use crate::ingest::{Pull, wait_for_events};
use serde_json::{Value, json};
use vike_bridge_core::exec_actor::ExecutionClientActor;
use vike_catalog::CatalogProvider;
use vike_execution::{EventSender, ExecutionClient, event_channel};
use vike_hyperliquid::CatalogProviderHyperliquid;
use vike_hyperliquid::account::leverage::active_asset_data_body;
use vike_hyperliquid::catalog::VENUE_WORD_DELISTED;
use vike_hyperliquid::instrument::properties::HyperliquidInstruments;
use vike_hyperliquid::refusals::RefusalHyperliquidOrder;
use vike_hyperliquid::signing::action::{Action, UpdateLeverageAction};
use vike_hyperliquid::signing::{NonceManager, Signer};
use vike_hyperliquid::test_support::{seed_execution_urls, seed_transport};
use vike_hyperliquid::transport::HyperliquidTransport;
use vike_model::VenueNetwork;
use vike_model::events::Event;
use vike_model::{AssetClass, Instrument, OrderCancelIntent, OrderRequest, now_ms};
use vike_order_sessions::test_support::{key, table};

/// The listed (not delisted) core perps of a catalog read, by name.
fn perps(rows: &[Instrument]) -> BTreeSet<String> {
    rows.iter()
        .filter(|i| i.asset_class() == AssetClass::CryptoPerp)
        .filter(|i| i.contract_type.as_deref() != Some(VENUE_WORD_DELISTED))
        .map(|i| i.raw_symbol.clone())
        .collect()
}

/// What the account holds on `coin`: `(is_cross, figure)`.
fn held(transport: &HyperliquidTransport, master: &str, coin: &str) -> (bool, u32) {
    let answer = transport.info(&active_asset_data_body(master, coin)).expect("activeAssetData");
    let leverage = &answer["leverage"];
    let figure = leverage["value"].as_u64().expect("a leverage figure") as u32;
    (leverage["type"] == "cross", figure)
}

/// The signed size the account holds on `coin` (0 = flat).
fn position(transport: &HyperliquidTransport, master: &str, coin: &str) -> f64 {
    let state = transport
        .info(&json!({ "type": "clearinghouseState", "user": master }))
        .expect("clearinghouseState");
    state["assetPositions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|row| row["position"]["coin"] == coin)
        .filter_map(|row| row["position"]["szi"].as_str()?.parse::<f64>().ok())
        .sum()
}

/// Post one signed `updateLeverage` and return the venue's raw answer.
fn set_leverage(
    transport: &HyperliquidTransport,
    signer: &Signer,
    nonce: &NonceManager,
    asset: u32,
    is_cross: bool,
    leverage: u32,
) -> Value {
    let action = Action::UpdateLeverage(UpdateLeverageAction { asset, is_cross, leverage });
    transport.exchange(&action, signer, nonce.next(), None).expect("updateLeverage was posted")
}

/// Puts the coin's margin mode and figure back as the smoke found them, on every exit path.
struct RestoreLeverage {
    transport: HyperliquidTransport,
    signer: Signer,
    nonce: NonceManager,
    asset: u32,
    coin: String,
    original: (bool, u32),
}

impl Drop for RestoreLeverage {
    fn drop(&mut self) {
        // Never panics: this runs while an assertion may already be unwinding.
        let (is_cross, figure) = self.original;
        let action = Action::UpdateLeverage(UpdateLeverageAction {
            asset: self.asset,
            is_cross,
            leverage: figure,
        });
        let answer = self.transport.exchange(&action, &self.signer, self.nonce.next(), None);
        println!("FINDING: restored {} to cross={is_cross} {figure}x: {answer:?}", self.coin);
    }
}

/// Cancels `order_client_id` through the placing client when dropped.
struct CancelOnDrop {
    client: ExecutionClientActor,
    order_client_id: String,
}

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        let _ = self.client.cancel(
            key(&self.order_client_id),
            &table(),
            OrderCancelIntent::Unspecified,
        );
    }
}

fn is_for(event: &Event, order_client_id: &str) -> bool {
    let order_client_id = key(order_client_id);
    match event {
        Event::OrderAccepted(e) => e.order_client_id == order_client_id,
        Event::OrderRejected(e) => e.order_client_id == order_client_id,
        Event::OrderCanceled(e) => e.order_client_id == order_client_id,
        Event::OrderCancelRejected(e) => e.order_client_id == order_client_id,
        _ => false,
    }
}

/// A far-from-market (15% under the mid) GTC buy of just over 10 USD on the USER name `symbol` (decision 0290).
fn far_buy(symbol: &str, order_client_id: &str, mid: f64, sz_decimals: u32) -> OrderRequest {
    let price = (mid * 0.85).round().max(1.0);
    let step = 10f64.powi(-(sz_decimals as i32));
    let qty = ((11.0 / price) / step).ceil() * step;
    OrderRequest {
        order_client_id: key(order_client_id),
        venue: vike_model::Venue::Hyperliquid,
        symbol: symbol.into(),
        side: 1,
        qty,
        order_type: vike_model::OrderType::Limit,
        price: Some(price),
        timestamp: now_ms(),
        ..Default::default()
    }
}

#[test]
#[ignore = "network + TESTNET creds — moves one coin's margin mode and rests+cancels one far testnet order — run manually (see module doc)"]
fn hyperliquid_margin_guard_and_the_accounts_own_universe_on_the_testnet() {
    vike_log::test_init();
    let Some(creds) = demo_credentials() else { return };
    assert_eq!(
        creds.network,
        VenueNetwork::Testnet,
        "this smoke places a real order: TESTNET ONLY"
    );

    let signer = Signer::from_private_key(creds.private_key.expose(), creds.network)
        .expect("the demo account's PRIVATE_KEY must be a valid secp256k1 key");
    let master = creds.account_address.clone().unwrap_or_else(|| signer.address().to_string());
    let transport = seed_transport(creds.network);
    let nonce = NonceManager::new();
    let seed = vike_venues::venue_urls::VenueUrls::seed("hyperliquid");

    // --- A. the two universes (public reads) -------------------------------------------------------
    // named as the datahub's write would store them (`vike_catalog::spelled`)
    let mainnet_rows = vike_catalog::spelled(
        CatalogProviderHyperliquid::new(&seed).list_instruments().expect("the public mainnet list"),
    );
    let testnet_rows = CatalogProviderHyperliquid::for_network(creds.network, &seed)
        .list_instruments()
        .expect("the public testnet list");
    let (mainnet_perps, testnet_perps) = (perps(&mainnet_rows), perps(&testnet_rows));
    let mainnet_only: Vec<&String> = mainnet_perps.difference(&testnet_perps).collect();
    let testnet_only: Vec<&String> = testnet_perps.difference(&mainnet_perps).collect();
    println!(
        "FINDING: listed core perps: mainnet {}, testnet {}; only on mainnet {mainnet_only:?}; only on testnet {testnet_only:?}",
        mainnet_perps.len(),
        testnet_perps.len()
    );
    let id = |rows: &[Instrument], coin: &str| {
        rows.iter().find(|i| i.raw_symbol == coin).and_then(|i| i.wire.asset_id)
    };
    println!(
        "FINDING: BTC asset id: mainnet {:?}, testnet {:?} (the exec universe must be the account's own)",
        id(&mainnet_rows, "BTC"),
        id(&testnet_rows, "BTC")
    );
    assert_ne!(id(&mainnet_rows, "BTC"), id(&testnet_rows, "BTC"), "the networks index BTC alike");

    let instruments = Arc::new(HyperliquidInstruments::load(&transport, false).expect("meta"));
    let mids = transport.info(&json!({ "type": "allMids" })).expect("allMids");
    let mid_of = |coin: &str| -> f64 {
        mids.get(coin).and_then(Value::as_str).and_then(|s| s.parse().ok()).expect("a live mid")
    };

    // --- B. a coin to work on: cross-capable, listed on both networks, and FLAT -----------------------
    let coin = ["ETH", "SOL", "BTC"]
        .into_iter()
        .find(|c| {
            instruments.symbology().by_coin(c).is_some_and(|i| !i.only_isolated && !i.no_cross)
                && position(&transport, &master, c) == 0.0
        })
        .expect("one of ETH/SOL/BTC is cross-capable and flat on the testnet account");
    let instrument = instruments.symbology().by_coin(coin).expect("listed").clone();
    let original = held(&transport, &master, coin);
    println!(
        "FINDING: {coin} (asset {}) is held cross={} at {}x before the smoke",
        instrument.asset_id, original.0, original.1
    );
    let _restore = RestoreLeverage {
        transport: seed_transport(creds.network),
        signer: Signer::from_private_key(creds.private_key.expose(), creds.network).expect("key"),
        nonce: NonceManager::new(),
        asset: instrument.asset_id,
        coin: coin.to_string(),
        original,
    };

    // B. `updateLeverage` is accepted: cross at the figure already held (idempotent for a cross coin).
    let accepted = set_leverage(&transport, &signer, &nonce, instrument.asset_id, true, original.1);
    println!("FINDING: updateLeverage cross {}x -> {accepted}", original.1);
    assert_eq!(accepted["status"], "ok", "the venue refused the signed updateLeverage: {accepted}");

    // C. force the coin ISOLATED (flat), then let the real exec client place the first order.
    let forced = set_leverage(&transport, &signer, &nonce, instrument.asset_id, false, original.1);
    println!("FINDING: updateLeverage isolated {}x -> {forced}", original.1);
    assert_eq!(forced["status"], "ok", "could not force the coin isolated: {forced}");
    assert_eq!(held(&transport, &master, coin), (false, original.1), "the venue shows it isolated");

    let (events, mut rx): (EventSender, _) = event_channel(1024);
    let client_signer =
        Signer::from_private_key(creds.private_key.expose(), creds.network).expect("key");
    let mut client = vike_hyperliquid::execution::client::spawn(
        client_signer,
        master.clone(),
        Arc::clone(&instruments),
        events,
        None,
        None,
        seed_execution_urls(creds.network),
        table(),
    );
    let mut pull: Pull = Box::new(move || rx.try_recv().ok());
    let order_client_id = format!("vtlevuni{}", now_ms() % 100_000_000);
    let wire = table()
        .render(client.wire_id_for(key(&order_client_id), &table()).expect("a wire id"))
        .to_string();
    client
        .submit(
            &far_buy(&instrument.symbol, &order_client_id, mid_of(coin), instrument.sz_decimals),
            &table(),
        )
        .unwrap();
    let cleanup = CancelOnDrop { client, order_client_id: order_client_id.clone() };
    let placed =
        wait_for_events(&mut pull, Duration::from_secs(30), "the first order's accept", |evs| {
            evs.iter().any(|e| is_for(e, &order_client_id))
        });
    println!(
        "FINDING: first order on the isolated coin -> {:?}",
        placed.iter().find(|e| is_for(e, &order_client_id))
    );
    assert!(
        placed.iter().any(
            |e| matches!(e, Event::OrderAccepted(a) if a.order_client_id == key(&order_client_id))
        ),
        "the order must be ACCEPTED after the guard switched the coin: {placed:?}"
    );
    let after = held(&transport, &master, coin);
    println!("FINDING: {coin} after the first order: cross={} at {}x", after.0, after.1);
    assert_eq!(after, (true, original.1), "the guard must leave the coin CROSS at the same figure");

    // Cancel it and prove nothing rests.
    drop(cleanup);
    std::thread::sleep(Duration::from_secs(3));
    let open = transport
        .info(&json!({ "type": "frontendOpenOrders", "user": master }))
        .expect("frontendOpenOrders");
    let resting = open
        .as_array()
        .into_iter()
        .flatten()
        .filter(|o| o["cloid"].as_str() == Some(wire.as_str()))
        .count();
    assert_eq!(resting, 0, "the smoke's order still rests after the cancel: {open}");
    assert_eq!(position(&transport, &master, coin), 0.0, "the smoke ends flat");

    // --- D. the account's own network: refused in words / admitted --------------------------------------
    let (events, mut rx): (EventSender, _) = event_channel(1024);
    let mut client = vike_hyperliquid::execution::client::spawn(
        Signer::from_private_key(creds.private_key.expose(), creds.network).expect("key"),
        master.clone(),
        Arc::clone(&instruments),
        events,
        None,
        None,
        seed_execution_urls(creds.network),
        table(),
    );
    let mut pull: Pull = Box::new(move || rx.try_recv().ok());
    if let Some(foreign) = mainnet_only.first() {
        let foreign_order_client_id = format!("vtlevfor{}", now_ms() % 100_000_000);
        // The mainnet coin's USER name, as its mainnet row spells it: the testnet universe has no row of it.
        let foreign_user = mainnet_rows
            .iter()
            .find(|i| &i.raw_symbol == *foreign)
            .and_then(|i| vike_catalog::user_name_of_row(i).ok())
            .expect("a mainnet row has a user name");
        let order = far_buy(&foreign_user, &foreign_order_client_id, 1.0, 2);
        client.submit(&order, &table()).unwrap();
        let seen = wait_for_events(
            &mut pull,
            Duration::from_secs(30),
            "the foreign coin's refusal",
            |evs| {
                evs.iter().any(
                    |e| matches!(e, Event::OrderRejected(r) if r.order_client_id == key(&foreign_order_client_id)),
                )
            },
        );
        let error = seen
            .iter()
            .find_map(|e| match e {
                Event::OrderRejected(r) if r.order_client_id == key(&foreign_order_client_id) => {
                    Some(r.error.map(vike_errors::NestedError::written))
                }
                _ => None,
            })
            .expect("rejected");
        println!("FINDING: a coin only on mainnet ({foreign}) is refused: {error:?}");
        // "unknown symbol ...: Hyperliquid's testnet list has no such coin", with or without the kept list's fix
        let testnet = [
            RefusalHyperliquidOrder::UnknownSymbolTestnet { symbol: String::new() }.error_code().id,
            RefusalHyperliquidOrder::UnknownSymbolTestnetUnnamed {
                symbol: String::new(),
                why: String::new(),
            }
            .error_code()
            .id,
        ];
        assert!(error.is_some_and(|e| testnet.contains(&e.id)), "{error:?}");
    } else {
        println!(
            "FINDING: no coin is listed on mainnet and not on testnet today; the refusal is unit-tested only"
        );
    }
    if let Some(own) = testnet_only.first() {
        let instrument = instruments
            .symbology()
            .by_coin(own)
            .expect("the exec universe is the testnet's")
            .clone();
        let own_order_client_id = format!("vtlevown{}", now_ms() % 100_000_000);
        client
            .submit(
                &far_buy(
                    &instrument.symbol,
                    &own_order_client_id,
                    mid_of(own),
                    instrument.sz_decimals,
                ),
                &table(),
            )
            .unwrap();
        let seen = wait_for_events(
            &mut pull,
            Duration::from_secs(30),
            "the testnet-only coin's answer",
            |evs| evs.iter().any(|e| is_for(e, &own_order_client_id)),
        );
        println!(
            "FINDING: a coin only on testnet ({own}) -> {:?}",
            seen.iter().find(|e| is_for(e, &own_order_client_id))
        );
        client.cancel(key(&own_order_client_id), &table(), OrderCancelIntent::Unspecified).unwrap();
        std::thread::sleep(Duration::from_secs(3));
    } else {
        println!(
            "FINDING: no coin is listed on testnet and not on mainnet today, so none could be admitted live"
        );
    }
    drop(client);
}
