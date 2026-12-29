//! `StrategyStatus` over the wire: a publisher spawned with N mount rows answers N rows.

use vike_hub_protocol::auth::HubKeys;
use vike_hub_protocol::frame::{read_frame, write_frame};
use vike_model::accounts::account_keys::AccountNamed;
use vike_model::{AccountTier, Venue};
use vike_tradehub::publish;
use vike_tradehub_client::proto::{Request, Response};
use vike_tradehub_client::wire::{HubIdentityWire, MountViewWire};

use crate::support::{authed_observe_stream, serve_on_loopback};

// ---------------------------------------------------------------------------------------------
// StrategyStatus: N rows over the wire
// ---------------------------------------------------------------------------------------------

/// The observe key this test's server and client share.
const OBSERVE_KEY: &[u8] = b"multi-mount-observe-key";

/// A `StrategyStatus` answered from a publisher spawned WITH mount rows carries all N rows
/// verbatim — the `mounts: Vec<MountViewWire>` B4 shipped for exactly this — while
/// `effective_params`/identity keep the daemon-level singular shape. (The mount-less `spawn`
/// fallback — one identity-derived row — is pinned by `observe_roundtrip.rs`.)
#[test]
fn strategy_status_returns_one_row_per_mount() {
    vike_log::test_init();
    // A real (single-mount) paper core supplies the snapshot cell; the ROWS under test are the
    // publisher's process-static block, exactly as `main.rs` passes them.
    let mount = vike_tradehub_core::test_support::paper_maker::paper_maker_core(
        vike_strategy_lab::makers::spread_maker::SpreadMaker::from_params,
        Venue::Polymarket,
        "MM_STATUS_TOK",
        Some(3_000_000_000),
    );
    let identity = HubIdentityWire {
        name: "multi-mount-status".into(),
        strategy: "buy_hold+grid".into(),
        params: "joined".into(),
        live: false,
        build: "test-build".into(),
        advertise_addr: String::new(),
        priced_venues: None,
    };
    let rows = vec![
        MountViewWire {
            order_client_id_code: None,
            strategy: "buy_hold".into(),
            params: "venue=polymarket symbol=TOK_A interval=1m :: size=3".into(),
            live: false,
            venue: None,
            symbol: None,
            interval: None,
            mount_id: None,
            typed_params: None,
            asset_class: None,
            latched: false,
            stopped: false,
            stop_cause: None,
            route_key: None,
            tier: None,
            not_running: false,
            refused: false,
            building: false,
            sandbox: None,
            error: None,
        },
        MountViewWire {
            order_client_id_code: None,
            strategy: "grid".into(),
            params: "venue=binance symbol=BTCUSDT interval=1m :: size=1 rungs=4".into(),
            live: false,
            venue: None,
            symbol: None,
            interval: None,
            mount_id: None,
            typed_params: None,
            asset_class: None,
            latched: false,
            stopped: false,
            stop_cause: None,
            route_key: None,
            tier: None,
            not_running: false,
            refused: false,
            building: false,
            sandbox: None,
            error: None,
        },
    ];
    let publisher = publish::spawn_with_mounts(
        mount.handle.snapshot_cell(),
        Some(identity),
        rows.clone(),
        Vec::new(),
    );
    let keys = HubKeys::new(OBSERVE_KEY.to_vec(), Vec::new());
    // No SettingsShow source — this test's server answers StrategyStatus only.
    let addr = serve_on_loopback(publisher.clone(), keys, None, None, None);

    let mut stream = authed_observe_stream(addr, OBSERVE_KEY);
    write_frame(&mut stream, &Request::StrategyStatus).expect("status request");
    match read_frame::<_, Response>(&mut stream).expect("status response") {
        Response::StrategyStatus(status) => {
            assert_eq!(status.identity.name, "multi-mount-status");
            // The PROCESS-STATIC halves ride through verbatim, one row per mount in mount order —
            // the property this test was written for, unchanged by the live overlay below.
            assert_eq!(
                status
                    .mounts
                    .iter()
                    .map(|m| (m.strategy.as_str(), m.params.as_str(), m.live))
                    .collect::<Vec<_>>(),
                rows.iter()
                    .map(|m| (m.strategy.as_str(), m.params.as_str(), m.live))
                    .collect::<Vec<_>>(),
                "one row per mount, verbatim, in mount order"
            );
            // ...and the half the LIVE overlay must never break. The core behind this publisher has
            // ONE mount against a static block of TWO, so the second row is one the snapshot cannot
            // match, and with no id to say otherwise it is KEPT rather than dropped, because a status
            // that omits a mount reads as "that mount is gone", a claim about a live book. (What the
            // overlay WRITES onto a row it CAN match is the subject of
            // `crates/vike-tradehub/tests/daemon/live_params_overlay.rs`, driven through a real
            // publish.)
            assert_eq!(status.mounts.len(), 2, "the overlay drops no row it cannot match");
            assert_eq!(
                (status.mounts[1].venue, status.mounts[1].symbol, status.mounts[1].interval),
                (None, None, None),
                "an unmatched row keeps its shape rather than borrowing another mount's key"
            );
            assert!(status.mounts[1].typed_params.is_none(), "...and types nothing");
            assert_eq!(
                status.effective_params, "joined",
                "the daemon-level params line stays the identity's"
            );
        }
        other => panic!("StrategyStatus must answer, got {other:?}"),
    }

    publisher.shutdown();
    mount.handle.shutdown_and_join();
}

/// **A mount row reads its account off the newest engine block of its route key, never off the boot.** A tier change
/// restarts the account and the core moves the mount to the new engine, so `A`, booted paper, sends its orders to the
/// venue and `B`, booted live, trades the simulator: `live` follows in both directions and `tier` says which. A demo
/// account keeps `live: true` (its orders reach a venue) and `tier` is what tells it from live. An account the node lists
/// NOT RUNNING says so, whatever its stopped engine's block held, and a route key with no block yet keeps its boot
/// answer (the frame before the first publish has none).
#[test]
fn a_mount_row_reads_its_accounts_tier_off_the_newest_block_of_its_route_key() {
    use vike_model::AccountTier::{Demo, Live, Paper};

    vike_log::test_init();
    let block = |key: &str, tier| vike_execution::VenueBlock {
        venue: vike_model::Venue::Bybit,
        route_key: vike_execution::testing::account_key(key),
        tier: Some(tier),
        ..Default::default()
    };
    let mut snap = vike_execution::CoreSnapshot::empty(
        "bybit",
        "BTCUSDT",
        vike_order_sessions::test_support::table(),
    );
    snap.portfolio.venues = vec![
        block("bybit#A", Paper), // stopped by the tier change, its new engine below
        block("bybit#B", Live),  // the same, the other way
        block("bybit#DEMO", Demo),
        block("bybit#OFF", Live), // stopped for good: its block stays published
        block("bybit#A", Live),
        block("bybit#B", Paper),
    ];
    let not_running = vec![vike_execution::ArmingNotRunningView {
        account: vike_model::accounts::account_keys::AccountNamed::Known(
            vike_execution::testing::account_key("bybit#OFF"),
        ),
        tier: Some(Demo),
        reason: "account inactive".into(),
        block: Some(vike_model::ArmingBlock::AccountInactive),
        refusal_id: None,
    }];
    let boot = |route_key: &str, live: bool| MountViewWire {
        order_client_id_code: None,
        strategy: "spread_maker".into(),
        params: "qty=1".into(),
        live,
        venue: None,
        symbol: None,
        interval: None,
        mount_id: None,
        typed_params: None,
        asset_class: None,
        latched: false,
        stopped: false,
        stop_cause: None,
        route_key: (!route_key.is_empty()).then(|| route_key.into()),
        tier: None,
        not_running: false,
        refused: false,
        building: false,
        sandbox: None,
        error: None,
    };
    let rows = vec![
        boot("bybit#A", false),
        boot("bybit#B", true),
        boot("bybit#DEMO", true),
        boot("bybit#OFF", true),
        boot("bybit#NOBLOCK", true),
        boot("", true),
    ];
    let identity = HubIdentityWire {
        name: "tiers".into(),
        strategy: "spread_maker".into(),
        params: "qty=1".into(),
        live: true,
        build: "test-build".into(),
        advertise_addr: String::new(),
        priced_venues: None,
    };
    let publisher = publish::spawn_with_mounts(
        std::sync::Arc::new(arc_swap::ArcSwap::from_pointee(snap)),
        Some(identity),
        rows,
        not_running,
    );
    let keys = HubKeys::new(OBSERVE_KEY.to_vec(), Vec::new());
    let addr = serve_on_loopback(publisher.clone(), keys, None, None, None);

    let mut stream = authed_observe_stream(addr, OBSERVE_KEY);
    write_frame(&mut stream, &Request::StrategyStatus).expect("status request");
    let Response::StrategyStatus(status) =
        read_frame::<_, Response>(&mut stream).expect("status response")
    else {
        panic!("StrategyStatus must answer");
    };
    let seen: Vec<_> = status
        .mounts
        .iter()
        .map(|m| (m.route_key.clone(), m.tier.and_then(|tier| tier.get()), m.live, m.not_running))
        .collect();
    let key = |word: &str| Some(AccountNamed::from_word(word));
    assert_eq!(
        seen,
        [
            (key("bybit#A"), Some(AccountTier::Live), true, false),
            (key("bybit#B"), Some(AccountTier::Paper), false, false),
            (key("bybit#DEMO"), Some(AccountTier::Demo), true, false),
            (key("bybit#OFF"), Some(AccountTier::Demo), false, true),
            (key("bybit#NOBLOCK"), None, true, false),
            (None, None, true, false),
        ]
    );

    publisher.shutdown();
}
