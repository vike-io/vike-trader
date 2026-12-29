//! **The tradehub's half of a restart, over a real socket** (wave 2, W13): what the boot restore hands a
//! lease, and what the tradehub does when the gatewayhub it leases from restarts under it. Driven
//! against the gatewayhub client's own fake gatewayhub
//! (`crates/vike-gatewayhub-client/src/test_support/fake_trade_peer.rs`), so every claim is read off the
//! FRAMES the peer recorded.
//!
//! * the journal cursor rides `TradeOpen.resume` for the account whose route key it names, and only that
//!   one;
//! * the boot wire-id prefetch is ONE `WireIds` request for the restored order client ids, on the boot thread,
//!   after the adapter answered and before any core exists; a miss afterwards is `None`; and the reconcile
//!   client says NOT READY (never an empty answer) until the prefetch has been paid;
//! * **a gatewayhub restart** (a new epoch) is answered by: `AdapterStart` again, `AdoptRestored` for
//!   EVERY resting order of the account and no other, and an immediate reconcile trigger. The bridge's
//!   in-memory order-id map (polymarket's CLOB ids, ig's deal ids, ctrader's order ids, hyperliquid's
//!   cloid registry) is modelled by the test as "what the frames since the restart taught"; the cancel
//!   of a resting order resolves only when the restart's frames taught it.

use std::collections::{BTreeSet, HashSet};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use vike_order_sessions::OrderSessions;

use arc_swap::ArcSwap;
use vike_execution::{CoreSnapshot, ExecutionClient, Ingest, OrderView, TradingStatusFact};
use vike_gatewayhub_client::proto::{
    SymbolPropertiesRefusal, SymbolPropertiesRefusalCode, TradeDown, TradeUp,
};
use vike_model::ArmingBlock;
use vike_model::EventRingCursor;
use vike_model::accounts::account_keys::AccountLabel;
use vike_model::orders::client_id::OrderIdKey;
use vike_model::{AccountTier, OrderStatus, OrderType};
use vike_order_sessions::test_support::{key, table};
use vike_secrets::account_directory::AccountDirectory;
use vike_tradehub::server::symbol_admission::SymbolAdmitter;
use vike_tradehub::venue_backend::gateway::VenueBackendGateway;
use vike_tradehub::venue_backend::gateway::restore::BootHints;
use vike_tradehub_core::{AdapterBind, AdapterPolicy, AdapterStartQuery, VenueBackend};

use vike_gatewayhub_client::test_support::fake_trade_peer;

use fake_trade_peer::{
    Seen, Step, TradePeer, TradePeerConfig, default_script, fast_trade_timings, link_to,
};
use vike_log::poll::wait_until;

const ID: &str = "vike-tradehub-restart-test";
const WAIT: Duration = Duration::from_secs(8);

/// One active demo row of `venue` stating the venue's fixture symbol, and for fxcm the pair its stated money moves the
/// mount to (its `currency_symbol` fact, `EURGBP`: the value the deploy's runbook writes, decision 0156 amended 2026-11-13).
fn accounts(venue: &str) -> AccountDirectory {
    let mut row = vike_secrets::account_row(1, venue, AccountTier::Demo, None, true);
    if venue == "fxcm" {
        row.facts.insert("currency_symbol".to_string(), "EURGBP".to_string());
    }
    AdapterPolicy::default().with_account_row(row).accounts
}

/// [`crate::hop_rig::config_for`] serving `venue` under its own name as the route key.
fn config_for(venue: &str, script: Option<fake_trade_peer::Script>) -> TradePeerConfig {
    crate::hop_rig::config_for(venue, venue, script)
}

fn connect(peer: &TradePeer, venue: &str, boot: BootHints) -> VenueBackendGateway {
    VenueBackendGateway::connect(
        link_to(&peer.address_string()),
        accounts(venue),
        ID.to_string(),
        WAIT,
    )
    .with_timings(fast_trade_timings())
    .with_boot(boot)
}

fn query<'a>(venue: &'a str, label: &'a AccountLabel) -> AdapterStartQuery<'a> {
    AdapterStartQuery {
        venue,
        account: label,
        tier: AccountTier::Demo,
        symbol: "BTCUSDT",
        declared_legs: &[],
        reconcile_enabled: true,
        risk_profile: None,
        market_slippage: None,
        halt_admit: vike_model::HaltAdmit::default(),
        withhold: None,
        account_leverage: None,
        route_key: vike_execution::testing::account_key(venue),
        properties_rec: None,
    }
}

fn order_view(
    order_client_id: &str,
    venue: &str,
    account: Option<&str>,
    status: OrderStatus,
) -> OrderView {
    OrderView {
        order_client_id: vike_order_sessions::test_support::key(order_client_id),
        venue: vike_model::Venue::from_word(venue).expect("a roster venue").into(),
        account: account.map(|l| AccountLabel::parse(l).expect("a label")),
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        order_type: OrderType::Limit,
        price: Some(100.0),
        trigger_price: None,
        status,
        venue_order_id: None,
        filled_qty: 0.0,
        average_fill_price: 0.0,
        pending_price: None,
        trail: None,
        limit_offset: None,
        data_delay: None,
        attributes: None,
        trail_percent: None,
        adjust: None,
        release: None,
        display_quantity: None,
        error: None,
        reduce_only: false,
        mount: None,
    }
}

fn adapter_starts(peer: &TradePeer) -> usize {
    peer.ups().iter().filter(|f| matches!(f, TradeUp::AdapterStart(_))).count()
}

// ---- the cursor ------------------------------------------------------------------------------------

#[test]
fn the_journal_cursor_rides_trade_open_for_its_own_account_only() {
    let peer = TradePeer::start(config_for("binance", None));
    let cursor = EventRingCursor { gateway_epoch: 0x77, sequence: 41, timestamp_ms: 1_700 };
    let boot = BootHints::of(
        vec![
            (vike_execution::testing::account_key("binance"), cursor),
            (vike_execution::testing::account_key("binance#ALT"), cursor),
        ],
        &[],
    );
    let backend = connect(&peer, "binance", boot);
    let (events, _lane) = fake_trade_peer::lane();
    let label = AccountLabel::Default;
    backend.start_adapter(query("binance", &label), &events, None).expect("starts");
    let opened = peer.seen().into_iter().find_map(|s| match s {
        Seen::Open { account, resume, .. } => Some((account, resume)),
        _ => None,
    });
    let (account, resume) = opened.expect("a TradeOpen");
    assert_eq!(account.label, AccountLabel::Default);
    let resume = resume.expect("the default account's cursor is presented");
    assert_eq!((resume.gateway_epoch, resume.sequence, resume.timestamp_ms), (0x77, 41, 1_700));

    // No cursor for the account: it opens fresh (and reconciles).
    let fresh = TradePeer::start(config_for("binance", None));
    let backend = connect(&fresh, "binance", BootHints::none());
    backend.start_adapter(query("binance", &label), &events, None).expect("starts");
    assert!(
        fresh.opens().iter().all(|(_, _, resume, _)| resume.is_none()),
        "an account the restore holds no cursor for opens with none"
    );
}

// ---- the wire-id prefetch --------------------------------------------------------------------------

#[test]
fn the_restored_order_client_ids_are_prefetched_once_after_the_adapter_and_before_the_fold_asks() {
    let peer = TradePeer::start(config_for("hyperliquid", None));
    let boot = BootHints::of(
        vec![],
        &[
            ("hl-resting", "hyperliquid", None),
            ("hl-alt", "hyperliquid", Some("ALT")),
            ("bn-other", "binance", None),
        ],
    );
    let backend = connect(&peer, "hyperliquid", boot);
    let (events, _lane) = fake_trade_peer::lane();
    let label = AccountLabel::Default;
    let bind = backend.start_adapter(query("hyperliquid", &label), &events, None).expect("starts");

    let ups = peer.ups();
    let start_at =
        ups.iter().position(|f| matches!(f, TradeUp::AdapterStart(_))).expect("AdapterStart");
    let ask_at = ups
        .iter()
        .position(|f| matches!(f, TradeUp::WireIds { .. }))
        .expect("the boot prefetch asked");
    assert!(start_at < ask_at, "the adapter answers before the prefetch: {ups:?}");
    let asks: Vec<_> = ups
        .iter()
        .filter_map(|f| match f {
            TradeUp::WireIds { order_client_ids, .. } => Some(order_client_ids.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        asks,
        vec![vec![key("hl-resting")]],
        "ONE request, this account's order client id only"
    );

    // The fold's `wire_id_for` is a cache read from here on.
    assert_eq!(bind.client.wire_id_for(key("hl-resting"), &table()), Some(key("0xhl-resting")));
}

#[test]
fn a_restored_set_beyond_one_frame_is_prefetched_in_full_and_nothing_is_cut() {
    // W13b finding 4: the set was cut at 4096 by sort order; the last order client id below sorts last and would have
    // been the one left out. It is asked about, and answered, like the rest.
    let peer = TradePeer::start(config_for("hyperliquid", None));
    let ids: Vec<String> = (0..5_000).map(|i| format!("hl-{i:05}")).collect();
    let orders: Vec<(&str, &str, Option<&str>)> =
        ids.iter().map(|c| (c.as_str(), "hyperliquid", None)).collect();
    let backend = connect(&peer, "hyperliquid", BootHints::of(vec![], &orders));
    let (events, _lane) = fake_trade_peer::lane();
    let label = AccountLabel::Default;
    let bind = backend.start_adapter(query("hyperliquid", &label), &events, None).expect("starts");

    let asked: Vec<usize> = peer
        .ups()
        .iter()
        .filter_map(|f| match f {
            TradeUp::WireIds { order_client_ids, .. } => Some(order_client_ids.len()),
            _ => None,
        })
        .collect();
    assert_eq!(
        asked.iter().sum::<usize>(),
        5_000,
        "every restored order client id is asked: {asked:?}"
    );
    assert!(asked.len() >= 2, "in pages, not one oversized frame: {asked:?}");
    assert_eq!(
        bind.client.wire_id_for(key("hl-04999"), &table()),
        Some(key("0xhl-04999")),
        "the order client id that sorts last is not a cache miss"
    );
}

#[test]
fn a_reconcile_is_not_ready_until_the_prefetch_has_been_paid_and_never_an_empty_answer() {
    let answer = Arc::new(AtomicBool::new(false));
    let gate = Arc::clone(&answer);
    let base = default_script();
    let script: fake_trade_peer::Script = Arc::new(move |frame| match frame {
        TradeUp::WireIds { .. } if !gate.load(Ordering::SeqCst) => {
            vec![Step::Sleep(Duration::from_millis(1))]
        }
        other => base(other),
    });
    let peer = TradePeer::start(config_for("hyperliquid", Some(script)));
    let boot = BootHints::of(vec![], &[("hl-1", "hyperliquid", None)]);
    let backend = connect(&peer, "hyperliquid", boot);
    let (events, _lane) = fake_trade_peer::lane();
    let label = AccountLabel::Default;
    // The daemon never answers the prefetch within the (fast) request bound: the start still lands, the
    // prefetch stays owed and says so.
    let bind = backend.start_adapter(query("hyperliquid", &label), &events, None).expect("starts");
    let recon = bind.reconcile.expect("a reconcile handle");
    let err = recon.fetch_mass_status(0).expect_err("an owed prefetch is not an empty Ok");
    assert_eq!(err.outcome, vike_utility::errors::FailureOutcome::NotSent, "{err}");

    answer.store(true, Ordering::SeqCst);
    assert_eq!(recon.fetch_order_status_reports(0), Ok(Vec::new()), "paid: the pass runs");
    assert_eq!(bind.client.wire_id_for(key("hl-1"), &table()), Some(key("0xhl-1")));
}

// ---- a gatewayhub restart --------------------------------------------------------------------------

/// What the frames since the restart taught the (empty) bridge map.
fn taught_since(peer: &TradePeer, second_start: usize) -> BTreeSet<String> {
    let mut starts = 0;
    let mut taught = BTreeSet::new();
    for frame in peer.ups() {
        match frame {
            TradeUp::AdapterStart(_) => starts += 1,
            TradeUp::AdoptRestored { pairs, .. } if starts >= second_start => {
                taught.extend(
                    pairs
                        .into_iter()
                        .map(|(order_client_id, _)| table().render(order_client_id).to_string()),
                );
            }
            _ => {}
        }
    }
    taught
}

#[test]
fn a_gatewayhub_restart_restarts_the_adapter_reteaches_every_resting_order_and_reconciles_at_once()
{
    for venue in ["polymarket", "ig", "ctrader", "hyperliquid"] {
        let peer = TradePeer::start(config_for(venue, None));
        let cell = Arc::new(OnceLock::new());
        let backend =
            connect(&peer, venue, BootHints::none()).with_snapshot_cell(Arc::clone(&cell));
        let (events, _lane) = fake_trade_peer::lane();
        let (trigger, pokes) = channel::<String>();
        let label = AccountLabel::Default;
        let mut bind =
            backend.start_adapter(query(venue, &label), &events, Some(trigger)).expect("starts");
        assert_eq!(adapter_starts(&peer), 1);

        // The core's view: two orders rest on this account; a filled one, another account's and
        // another venue's do not count.
        let mut snapshot = CoreSnapshot::empty(venue, "BTCUSDT", table());
        snapshot.orders = vec![
            std::sync::Arc::new(order_view("live-1", venue, None, OrderStatus::Accepted)),
            std::sync::Arc::new(order_view("live-2", venue, None, OrderStatus::PartiallyFilled)),
            std::sync::Arc::new(order_view("done", venue, None, OrderStatus::Filled)),
            std::sync::Arc::new(order_view("alt", venue, Some("ALT"), OrderStatus::Accepted)),
            // another venue (the read model types a venue: `sim`, which no bridge runs, is the other one here)
            std::sync::Arc::new(order_view("elsewhere", "sim", None, OrderStatus::Accepted)),
        ];
        cell.set(Arc::new(ArcSwap::from_pointee(snapshot))).expect("set once");

        // THE RESTART: a new epoch, and the bridge's in-memory map is empty. A cancel of a resting
        // order resolves only when the frames since the restart taught it.
        peer.restart();
        assert!(
            wait_until(WAIT, || adapter_starts(&peer) >= 2),
            "{venue}: the adapter is started again: {:?}",
            peer.ups()
        );
        assert!(
            wait_until(WAIT, || !taught_since(&peer, 2).is_empty()),
            "{venue}: the resting orders are re-taught: {:?}",
            peer.ups()
        );
        let map = taught_since(&peer, 2);
        let resting: BTreeSet<String> = ["live-1", "live-2"].map(String::from).into();
        assert_eq!(map, resting, "{venue}: EVERY resting order of THIS account, and nothing else");
        for order_client_id in &resting {
            assert!(
                map.contains(order_client_id),
                "{venue}: a cancel of {order_client_id} resolves after the restart"
            );
        }
        assert!(
            pokes.recv_timeout(WAIT).is_ok(),
            "{venue}: an immediate reconcile pass is requested (whatever the venue's trigger fact)"
        );

        // The restart is announced once: no second AdapterStart without a second epoch change.
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(adapter_starts(&peer), 2, "{venue}");
        bind.client
            .cancel(key("live-1"), &table(), vike_model::OrderCancelIntent::Unspecified)
            .expect("the lease takes the cancel");
        drop(bind);
    }
}

/// **A gatewayhub restart replays the FINAL start of an FXCM pound account: `EURGBP`, never the first `EURUSD`**
/// (review F7). The account was started on the wired pair, the venue stated GBP and the session was started again on
/// the pound pair; the stored `AdapterStart` the restart worker replays is the last one, so a restarted gatewayhub
/// brings the adapter up on `EURGBP` directly and the engine and the adapter never stand on different pairs.
#[test]
fn a_gatewayhub_restart_replays_the_pound_pair_an_fxcm_pound_account_ended_on() {
    let base = default_script();
    let script: fake_trade_peer::Script = Arc::new(move |frame| match frame {
        TradeUp::AdapterStart(start) => vec![Step::Send(TradeDown::AdapterReply {
            rid: start.rid,
            reply: Box::new(vike_gatewayhub_client::proto::AdapterReply::Running {
                bound_tier: AccountTier::Demo,
                grid: None,
                contract_value: None,
                margin_mode: None,
                leg_grids: Vec::new(),
                reconcile: false,
                leverage_cap: None,
                account_currency: vike_model::Asset::from_word("GBP"),
                account_currency_assumed: false,
                native_time_release: false,
                broker_code_len: 0,
            }),
        })],
        other => base(other),
    });
    let peer = TradePeer::start(config_for("fxcm", Some(script)));
    let cell = Arc::new(OnceLock::new());
    let backend = connect(&peer, "fxcm", BootHints::none()).with_snapshot_cell(Arc::clone(&cell));
    backend.symbol_facts().bind_exposure_cap(|_| true);
    let (events, _lane) = fake_trade_peer::lane();
    let label = AccountLabel::Default;
    let asked = AdapterStartQuery { symbol: "EURUSD", ..query("fxcm", &label) };
    let bind = backend.start_adapter(asked, &events, None).expect("starts");
    assert_eq!(bind.mount_symbol.as_deref(), Some("EURGBP"));
    cell.set(Arc::new(ArcSwap::from_pointee(CoreSnapshot::empty("fxcm", "EURGBP", table()))))
        .expect("set once");
    let symbols = |peer: &TradePeer| -> Vec<String> {
        peer.ups()
            .into_iter()
            .filter_map(|f| match f {
                TradeUp::AdapterStart(s) => Some(s.symbol),
                _ => None,
            })
            .collect()
    };
    assert_eq!(symbols(&peer), ["EURUSD", "EURGBP"], "two starts at the boot, the last one stands");

    peer.restart();
    assert!(
        wait_until(WAIT, || adapter_starts(&peer) >= 3),
        "the adapter is started again: {:?}",
        peer.ups()
    );
    // ...once, and on the pound pair: no flapping between the two mounts
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(symbols(&peer), ["EURUSD", "EURGBP", "EURGBP"]);
    drop(bind);
}

/// How many leases the peer was told goodbye on (the final phase of a detach).
fn final_detaches(peer: &TradePeer) -> usize {
    peer.ups()
        .iter()
        .filter(|f| {
            matches!(f, TradeUp::Detach { phase }
                if *phase == vike_gatewayhub_client::proto::DetachPhase::Final)
        })
        .count()
}

/// **A start the shared tail refused gives its lease back, and nothing re-starts its adapter** (review r2,
/// finding 2: the mainnet lane twin whose leverage the venue did not confirm). The lease the start opened is
/// ended at the gatewayhub (a `Detach` frame), the backend forgets it (the door's lease facts hold nothing for
/// the key), a second attempt does not leak the first's lease, and a gatewayhub restart afterwards sends NO
/// `AdapterStart`: the stored one went with the session, so the refused figure is never posted to the venue
/// again with no engine behind it.
#[test]
fn a_refused_start_is_released_and_a_gatewayhub_restart_does_not_start_its_adapter_again() {
    let peer = TradePeer::start(config_for("binance", None));
    let cell = Arc::new(OnceLock::new());
    let backend =
        connect(&peer, "binance", BootHints::none()).with_snapshot_cell(Arc::clone(&cell));
    let (events, _lane) = fake_trade_peer::lane();
    let label = AccountLabel::Default;

    // Attempt 1: a client dropped WITHOUT its detach (nothing but the backend can end the lease).
    let bind = backend.start_adapter(query("binance", &label), &events, None).expect("starts");
    assert_eq!(adapter_starts(&peer), 1);
    drop(bind);
    backend.release_refused_start(
        "binance",
        &label,
        vike_execution::testing::account_key("binance"),
    );
    assert!(
        wait_until(WAIT, || final_detaches(&peer) == 1),
        "the refused lease is ended: {:?}",
        peer.ups()
    );

    // Attempt 2 (the watcher starts every non-running account again): the full tail sequence.
    let mut bind = backend.start_adapter(query("binance", &label), &events, None).expect("starts");
    assert_eq!(adapter_starts(&peer), 2);
    bind.client.begin_detach();
    bind.client.detach();
    backend.release_refused_start(
        "binance",
        &label,
        vike_execution::testing::account_key("binance"),
    );
    assert!(
        wait_until(WAIT, || final_detaches(&peer) == 2),
        "each attempt ends its own lease: {:?}",
        peer.ups()
    );
    assert_eq!(peer.leases_opened(), 2, "two attempts, two leases, none left open");

    let told = backend
        .symbol_facts()
        .tell_daemon(vike_execution::testing::account_key("binance"), "ETHUSDT");
    assert!(
        told.expect_err("no lease is held for the refused start").contains("no open trade lease"),
        "the door's facts forgot the lease"
    );

    // A gatewayhub restart finds no lease to re-teach.
    peer.restart();
    std::thread::sleep(Duration::from_millis(800));
    assert_eq!(adapter_starts(&peer), 2, "no AdapterStart after the restart: {:?}", peer.ups());
}

#[test]
fn a_held_risk_off_cancel_goes_out_after_the_teaching_of_an_order_minted_since_boot() {
    // W13b finding 1: the dead-man's cancel written (never acknowledged) when the gatewayhub died is held
    // by the client and sent again once the new adapter is up. On a venue whose order-id map the restart
    // emptied it resolves only if the order was taught FIRST: the order below was minted after boot, so
    // only the re-teaching worker knows it.
    // The four venues whose bridge map the restart empties, and a control that keeps no such map: the peer
    // models "a cancel of an order not taught since the restart fails with no venue order id" for the first
    // four only (W13c: the old peer was venue-agnostic, so the loop added no coverage).
    for venue in ["polymarket", "ig", "ctrader", "hyperliquid", "binance"] {
        let failed = Arc::new(Mutex::new(Vec::<String>::new()));
        let peer = TradePeer::start(
            config_that_forgets_on_restart(venue, Arc::clone(&failed)).never_ack(),
        );
        let cell = Arc::new(OnceLock::new());
        let backend =
            connect(&peer, venue, BootHints::none()).with_snapshot_cell(Arc::clone(&cell));
        let (events, _lane) = fake_trade_peer::lane();
        let label = AccountLabel::Default;
        let mut bind = backend.start_adapter(query(venue, &label), &events, None).expect("starts");
        let mut snapshot = CoreSnapshot::empty(venue, "BTCUSDT", table());
        snapshot.orders =
            vec![std::sync::Arc::new(order_view("minted-1", venue, None, OrderStatus::Accepted))];
        cell.set(Arc::new(ArcSwap::from_pointee(snapshot))).expect("set once");

        bind.client
            .cancel(key("minted-1"), &table(), vike_model::OrderCancelIntent::RiskOff)
            .expect("the lease takes the cancel");
        assert!(
            wait_until(WAIT, || peer.ups().iter().any(|f| matches!(f, TradeUp::Cancel { .. }))),
            "{venue}: the cancel was written"
        );
        peer.restart();
        assert!(wait_until(WAIT, || adapter_starts(&peer) >= 2), "{venue}");
        let cancels_since = |peer: &TradePeer| {
            let ups = peer.ups();
            let second = ups
                .iter()
                .enumerate()
                .filter(|(_, f)| matches!(f, TradeUp::AdapterStart(_)))
                .nth(1)
                .map_or(ups.len(), |(i, _)| i);
            ups[second..].to_vec()
        };
        assert!(
            wait_until(WAIT, || cancels_since(&peer)
                .iter()
                .any(|f| matches!(f, TradeUp::Cancel { .. }))),
            "{venue}: the held risk-off cancel is sent again: {:?}",
            peer.ups()
        );
        let since = cancels_since(&peer);
        let cancel_at =
            since.iter().position(|f| matches!(f, TradeUp::Cancel { .. })).expect("a cancel");
        let taught_at = since.iter().position(|f| {
            matches!(f, TradeUp::AdoptRestored { pairs, .. } if pairs.iter().any(|p| p.0 == key("minted-1")))
        });
        assert!(
            taught_at.is_some_and(|t| t < cancel_at),
            "{venue}: the order is taught BEFORE its cancel reaches the adapter: {since:?}"
        );
        assert!(
            failed.lock().unwrap().is_empty(),
            "{venue}: no cancel reached an adapter that had forgotten its order: {:?}",
            failed.lock().unwrap()
        );
        // The model itself is venue-sensitive: a cancel of an order NOBODY taught since the restart fails on
        // the four venues that forget and on no other.
        bind.client
            .cancel(key("ghost"), &table(), vike_model::OrderCancelIntent::RiskOff)
            .expect("the lease takes the cancel");
        let forgets = FORGETTING.contains(&venue);
        assert!(
            wait_until(WAIT, || {
                peer.ups()
                    .iter()
                    .any(|f| matches!(f, TradeUp::Cancel { order_client_id, .. } if *order_client_id == key("ghost")))
            }),
            "{venue}: the ghost cancel reached the peer"
        );
        assert_eq!(
            failed.lock().unwrap().as_slice() == ["ghost".to_string()],
            forgets,
            "{venue}: the peer fails an untaught cancel exactly on a venue whose map the restart empties"
        );
        drop(bind);
    }
}

/// The venues whose bridge map a gatewayhub restart empties: a cancel of an order not taught since fails with
/// "no venue order id" (polymarket's CLOB ids, ig's deal ids, ctrader's order ids, hyperliquid's cloid registry).
const FORGETTING: [&str; 4] = ["polymarket", "ig", "ctrader", "hyperliquid"];

/// The default peer, plus the memory of a bridge: from the SECOND `AdapterStart` on (the restart) the map is
/// empty and only an `AdoptRestored` fills it, and a `Cancel` of an order client id the map does not hold is pushed on
/// `failed` when `venue` is one of [`FORGETTING`] (a venue with no such map never fails). The commands are
/// seen by the peer's command observer (they never reach the request script).
fn config_that_forgets_on_restart(venue: &str, failed: Arc<Mutex<Vec<String>>>) -> TradePeerConfig {
    let forgets = FORGETTING.contains(&venue);
    let starts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let taught = Arc::new(Mutex::new(BTreeSet::<OrderIdKey>::new()));
    let base = default_script();
    let script: fake_trade_peer::Script = {
        let (starts, taught) = (Arc::clone(&starts), Arc::clone(&taught));
        Arc::new(move |frame| {
            if matches!(frame, TradeUp::AdapterStart(_))
                && starts.fetch_add(1, Ordering::SeqCst) >= 1
            {
                taught.lock().unwrap().clear();
            }
            base(frame)
        })
    };
    config_for(venue, Some(script)).with_command_observer(move |frame| match frame {
        TradeUp::AdoptRestored { pairs, .. } => {
            taught
                .lock()
                .unwrap()
                .extend(pairs.iter().map(|(order_client_id, _)| *order_client_id));
        }
        TradeUp::Cancel { order_client_id, .. }
            if forgets
                && starts.load(Ordering::SeqCst) >= 2
                && !taught.lock().unwrap().contains(order_client_id) =>
        {
            failed.lock().unwrap().push(table().render(*order_client_id).to_string());
        }
        _ => {}
    })
}

/// A script that answers the FIRST `AdapterStart` as a healthy daemon does and every later one with
/// `later(rid)`: the restarted gatewayhub's answer.
fn script_whose_restart_answers(
    later: impl Fn(u64) -> TradeDown + Send + Sync + 'static,
) -> fake_trade_peer::Script {
    script_whose_restart_answers_after(Duration::ZERO, later)
}

fn live_at(tier: AccountTier, rid: u64) -> TradeDown {
    TradeDown::AdapterReply {
        rid,
        reply: Box::new(vike_gatewayhub_client::proto::AdapterReply::Running {
            bound_tier: tier,
            grid: None,
            contract_value: None,
            margin_mode: None,
            leg_grids: Vec::new(),
            reconcile: true,
            leverage_cap: None,
            account_currency: None,
            account_currency_assumed: false,
            native_time_release: false,
            broker_code_len: 0,
        }),
    }
}

fn cancels_sent(peer: &TradePeer) -> usize {
    peer.ups().iter().filter(|f| matches!(f, TradeUp::Cancel { .. })).count()
}

#[test]
fn a_restarted_gatewayhub_that_binds_another_tier_ends_the_lease_as_the_boot_path_does() {
    // W13b finding 8: the boot path detaches and refuses the account when the daemon bound a client at
    // a tier the row does not state ("a live order path the operator did not ask for"); the epoch-change
    // path only logged and left the lease open, orders still flowing to a wrongly bound adapter.
    let script = script_whose_restart_answers(|rid| live_at(AccountTier::Live, rid));
    let peer = TradePeer::start(config_for("hyperliquid", Some(script)).never_ack());
    let cell = Arc::new(OnceLock::new());
    let backend =
        connect(&peer, "hyperliquid", BootHints::none()).with_snapshot_cell(Arc::clone(&cell));
    let (events, _lane) = fake_trade_peer::lane();
    let label = AccountLabel::Default;
    let bind = backend.start_adapter(query("hyperliquid", &label), &events, None).expect("starts");
    let mut snapshot = CoreSnapshot::empty("hyperliquid", "BTCUSDT", table());
    snapshot.orders =
        vec![std::sync::Arc::new(order_view("live-1", "hyperliquid", None, OrderStatus::Accepted))];
    cell.set(Arc::new(ArcSwap::from_pointee(snapshot))).expect("set once");

    peer.restart();
    assert!(wait_until(WAIT, || adapter_starts(&peer) >= 2), "the adapter is asked again");
    let ended = |peer: &TradePeer| {
        peer.ups().iter().any(|f| {
            matches!(
                f,
                TradeUp::Detach { phase: vike_gatewayhub_client::proto::DetachPhase::Final }
            )
        })
    };
    assert!(wait_until(WAIT, || ended(&peer)), "the lease is detached: {:?}", peer.ups());
    assert!(
        taught_since(&peer, 2).is_empty(),
        "and nothing is taught to the wrongly bound adapter: {:?}",
        peer.ups()
    );
    drop(bind);
}

#[test]
fn a_refusal_asking_again_cannot_change_is_not_retried_and_releases_the_held_cancels() {
    // W13b finding 8: every error of every kind was retried every <= 5 s for as long as the lease was
    // open, while the held risk-off cancels waited on the answer for ever. A daemon that answers the
    // restart's `AdapterStart` with a frame it cannot (a desync) is not going to answer it better.
    let script = script_whose_restart_answers(|rid| TradeDown::IdentityRecorded {
        rid,
        ok: true,
        note: String::new(),
    });
    let peer = TradePeer::start(config_for("hyperliquid", Some(script)).never_ack());
    let backend = connect(&peer, "hyperliquid", BootHints::none());
    let (events, _lane) = fake_trade_peer::lane();
    let label = AccountLabel::Default;
    let mut bind =
        backend.start_adapter(query("hyperliquid", &label), &events, None).expect("starts");
    bind.client
        .cancel(key("resting-1"), &table(), vike_model::OrderCancelIntent::RiskOff)
        .expect("the lease takes the cancel");
    assert!(wait_until(WAIT, || cancels_sent(&peer) == 1), "written, never acknowledged");

    peer.restart();
    assert!(wait_until(WAIT, || adapter_starts(&peer) >= 2), "asked once more");
    assert!(
        wait_until(WAIT, || cancels_sent(&peer) == 2),
        "the held risk-off cancel is released, not left waiting for an adapter that will not come"
    );
    // The first retry would be 0.5 s after the refusal, the next 1 s after that.
    std::thread::sleep(Duration::from_millis(2_500));
    assert_eq!(adapter_starts(&peer), 2, "a fixed refusal is not asked again: {:?}", peer.ups());
    drop(bind);
}

#[test]
fn a_link_flap_inside_one_epoch_re_teaches_nothing() {
    let peer = TradePeer::start(config_for("ig", None));
    let cell = Arc::new(OnceLock::new());
    let backend = connect(&peer, "ig", BootHints::none()).with_snapshot_cell(Arc::clone(&cell));
    let (events, _lane) = fake_trade_peer::lane();
    let (trigger, pokes) = channel::<String>();
    let label = AccountLabel::Default;
    let _bind = backend.start_adapter(query("ig", &label), &events, Some(trigger)).expect("starts");
    let mut snapshot = CoreSnapshot::empty("ig", "BTCUSDT", table());
    snapshot.orders =
        vec![std::sync::Arc::new(order_view("live-1", "ig", None, OrderStatus::Accepted))];
    cell.set(Arc::new(ArcSwap::from_pointee(snapshot))).expect("set once");

    peer.kill_lease();
    assert!(peer.wait_leases(2, WAIT), "the client redials");
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(
        adapter_starts(&peer),
        1,
        "the gatewayhub never restarted: its adapter is still there"
    );
    assert!(pokes.try_recv().is_err(), "…and no reconcile is forced");
    assert!(taught_since(&peer, 1).is_empty());
}

/// Whether `ingest` is the lease telling the core's trading status that events of `ig` may be lost.
fn missed_on_ig(ingest: &Ingest) -> bool {
    matches!(
        ingest,
        Ingest::TradingStatusFact(TradingStatusFact::EventsMissed { route_key, .. })
            if *route_key == vike_execution::testing::account_key("ig")
    )
}

/// **A gatewayhub restart, or a ring that cannot replay what the client missed, tells the core events may be LOST
/// and asks for the pass that finds them** (decision 0305: the account reads `AwaitingReconcile` until a pass begun
/// after it lands). A flap inside one epoch, which the ring resumes, tells it nothing (and forces no pass:
/// `a_link_flap_inside_one_epoch_re_teaches_nothing`).
#[test]
fn a_gatewayhub_restart_or_a_ring_gap_tells_the_core_events_were_missed_and_asks_for_the_pass() {
    for cause in ["restart", "ring gap"] {
        let peer = TradePeer::start(config_for("ig", None));
        let cell = Arc::new(OnceLock::new());
        let backend = connect(&peer, "ig", BootHints::none()).with_snapshot_cell(Arc::clone(&cell));
        let (events, mut lane) = fake_trade_peer::lane();
        let (trigger, pokes) = channel::<String>();
        let label = AccountLabel::Default;
        let _bind =
            backend.start_adapter(query("ig", &label), &events, Some(trigger)).expect("starts");
        cell.set(Arc::new(ArcSwap::from_pointee(CoreSnapshot::empty("ig", "BTCUSDT", table()))))
            .expect("set once");
        if cause == "restart" {
            peer.kill_lease();
            assert!(peer.wait_leases(2, WAIT), "the client redials");
            std::thread::sleep(Duration::from_millis(500));
            assert!(
                !lane.drain().iter().any(missed_on_ig),
                "a flap the ring resumed missed nothing"
            );
            peer.restart();
        } else {
            assert!(peer.send(&TradeDown::ReplayUnavailable { floor: 7 }));
        }
        assert!(!lane.collect_until(WAIT, 1, missed_on_ig).is_empty(), "{cause}: the core is told");
        assert!(pokes.recv_timeout(WAIT).is_ok(), "{cause}: the pass that finds them is asked for");
    }
}

#[test]
fn a_ring_the_gatewayhub_could_not_replay_pokes_the_manager_of_a_venue_that_takes_no_trigger() {
    // W13b finding 7: alpaca, aster, ctrader, deribit, dukascopy, fxcm and ig declare
    // `takes_reconcile_trigger: false` (config_for's fact below), which is about the BRIDGE's own resync
    // supervisor. The link's gap paths used to be wired only for the others, so a stale cursor, a ring
    // overflow or a lost frame waited for the next interval pass (never, with interval 0).
    let peer = TradePeer::start(config_for("alpaca", None));
    let backend = connect(&peer, "alpaca", BootHints::none());
    let (events, _lane) = fake_trade_peer::lane();
    let (trigger, pokes) = channel::<String>();
    let label = AccountLabel::Default;
    let _bind =
        backend.start_adapter(query("alpaca", &label), &events, Some(trigger)).expect("starts");
    assert!(pokes.try_recv().is_err(), "nothing yet: a quiet start asks for no pass");

    assert!(peer.send(&TradeDown::ReplayUnavailable { floor: 7 }));
    assert!(pokes.recv_timeout(WAIT).is_ok(), "ReplayUnavailable reaches the manager");
}

#[test]
fn the_resting_orders_of_an_account_are_read_off_the_snapshot_by_venue_label_and_liveness() {
    use vike_tradehub::venue_backend::gateway::reteach::resting_orders;
    let mut snapshot = CoreSnapshot::empty("binance", "BTCUSDT", table());
    snapshot.orders = vec![
        std::sync::Arc::new(order_view("a", "binance", None, OrderStatus::Accepted)),
        std::sync::Arc::new(order_view("b", "binance", Some("ALT"), OrderStatus::Accepted)),
        std::sync::Arc::new(order_view("c", "binance", None, OrderStatus::Canceled)),
        std::sync::Arc::new(order_view("d", "bybit", None, OrderStatus::Accepted)),
        // The venue's accept named an id: it rides with the order; an empty one is no id.
        std::sync::Arc::new(OrderView {
            venue_order_id: Some("v-e".into()),
            ..order_view("e", "binance", None, OrderStatus::Accepted)
        }),
        std::sync::Arc::new(OrderView {
            venue_order_id: Some("".into()),
            ..order_view("f", "binance", None, OrderStatus::Accepted)
        }),
    ];
    let table = OrderSessions::new();
    let text = |key| table.render(key).as_str().to_owned();
    let binance = |label: &str| {
        vike_model::accounts::account_keys::AccountRef::from_word(label).expect("a binance account")
    };
    let default: HashSet<(String, Option<String>)> =
        resting_orders(Some(&snapshot), binance("binance"), &table)
            .into_iter()
            .map(|o| (text(o.order_client_id), o.venue_order_id.map(String::from)))
            .collect();
    assert_eq!(
        default,
        HashSet::from([
            ("a".to_string(), None),
            ("e".to_string(), Some("v-e".to_string())),
            ("f".to_string(), None),
        ])
    );
    let alt: HashSet<String> = resting_orders(Some(&snapshot), binance("binance#ALT"), &table)
        .into_iter()
        .map(|o| text(o.order_client_id))
        .collect();
    assert_eq!(alt, HashSet::from(["b".to_string()]));
    assert!(
        resting_orders(None, binance("binance"), &table).is_empty(),
        "before the core is up: none"
    );
}

/// The default peer, except that every `AdapterStart` after the FIRST (the restart's) is answered `later`
/// after `delay` (at once when `delay` is zero: no sleep step at all).
fn script_whose_restart_answers_after(
    delay: Duration,
    later: impl Fn(u64) -> TradeDown + Send + Sync + 'static,
) -> fake_trade_peer::Script {
    let starts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let base = default_script();
    Arc::new(move |frame| match frame {
        TradeUp::AdapterStart(start) if starts.fetch_add(1, Ordering::SeqCst) >= 1 => {
            let mut steps = Vec::new();
            if !delay.is_zero() {
                steps.push(Step::Sleep(delay));
            }
            steps.push(Step::Send(later(start.rid)));
            steps
        }
        other => base(other),
    })
}

fn cancels_of(peer: &TradePeer, order_client_id: &str) -> usize {
    peer.ups()
        .iter()
        .filter(|f| matches!(f, TradeUp::Cancel { order_client_id: c, .. } if *c == key(order_client_id)))
        .count()
}

#[test]
fn a_stop_that_begins_after_the_restarted_adapter_answered_still_sends_the_held_risk_off_cancel() {
    // W13c finding 1: the shutdown sweep's risk-off cancel is held across a gatewayhub restart for the
    // re-teaching worker's teaching. A stop that began while the worker waited for the adapter's answer made
    // the worker return at `gone()` AFTER the answer without releasing: `close_for_good` then turned the
    // cancel into an advisory while the adapter was up and the order kept resting.
    //
    // The restarted daemon answers its `AdapterStart` 1.2 s late. In between: a routine cancel is written
    // (nothing acknowledges it, so the lease's ack drain waits for it, which keeps the link thread handling
    // messages) and the stop begins. The answer then lands inside the drain.
    let script = script_whose_restart_answers_after(Duration::from_millis(1_200), |rid| {
        live_at(AccountTier::Demo, rid)
    });
    let peer = TradePeer::start(config_for("hyperliquid", Some(script)).never_ack());
    let cell = Arc::new(OnceLock::new());
    let backend =
        connect(&peer, "hyperliquid", BootHints::none()).with_snapshot_cell(Arc::clone(&cell));
    let (events, _lane) = fake_trade_peer::lane();
    let label = AccountLabel::Default;
    let mut bind =
        backend.start_adapter(query("hyperliquid", &label), &events, None).expect("starts");
    let mut snapshot = CoreSnapshot::empty("hyperliquid", "BTCUSDT", table());
    snapshot.orders = vec![std::sync::Arc::new(order_view(
        "resting-1",
        "hyperliquid",
        None,
        OrderStatus::Accepted,
    ))];
    cell.set(Arc::new(ArcSwap::from_pointee(snapshot))).expect("set once");
    bind.client
        .cancel(key("resting-1"), &table(), vike_model::OrderCancelIntent::RiskOff)
        .expect("the lease takes the cancel");
    assert!(wait_until(WAIT, || cancels_of(&peer, "resting-1") == 1), "written");

    peer.restart();
    assert!(wait_until(WAIT, || adapter_starts(&peer) >= 2), "asked again");
    // The peer is inside its late answer and reads nothing meanwhile: the routine cancel is Written (the
    // socket takes it) and stays unacknowledged, which is what the ack drain waits for.
    bind.client
        .cancel(key("routine-1"), &table(), vike_model::OrderCancelIntent::Routine)
        .expect("the lease takes the cancel");
    bind.client.begin_detach();

    assert!(
        wait_until(WAIT, || cancels_of(&peer, "resting-1") == 2),
        "the held risk-off cancel reaches the adapter that answered, ahead of the final Detach: {:?}",
        peer.ups()
    );
    let is_final = |f: &TradeUp| {
        matches!(f, TradeUp::Detach { phase: vike_gatewayhub_client::proto::DetachPhase::Final })
    };
    // The final Detach follows the ack drain (up to 2 s).
    assert!(wait_until(WAIT, || peer.ups().iter().any(is_final)), "the lease ends");
    let ups = peer.ups();
    let sent_at = ups
        .iter()
        .rposition(|f| matches!(f, TradeUp::Cancel { order_client_id, .. } if *order_client_id == key("resting-1")))
        .expect("sent");
    let detach_at = ups.iter().position(is_final).expect("the final Detach follows");
    assert!(sent_at < detach_at, "ahead of the final Detach: {ups:?}");
    drop(bind);
}

#[test]
fn a_restart_the_daemon_answers_not_running_releases_the_held_risk_off_cancel() {
    // W13c finding 2, the `NotRunning` branch: the worker releases the held cancels (plain `release_held`)
    // and the daemon answers each with an advisory. They are SENT, not left held until the lease closes.
    let script = script_whose_restart_answers(|rid| TradeDown::AdapterReply {
        rid,
        reply: Box::new(vike_gatewayhub_client::proto::AdapterReply::NotRunning {
            block_word: ArmingBlock::None.into(),
            refusal_text: "the account no longer arms".to_string(),
        }),
    });
    let peer = TradePeer::start(config_for("hyperliquid", Some(script)).never_ack());
    let backend = connect(&peer, "hyperliquid", BootHints::none());
    let (events, _lane) = fake_trade_peer::lane();
    let label = AccountLabel::Default;
    let mut bind =
        backend.start_adapter(query("hyperliquid", &label), &events, None).expect("starts");
    bind.client
        .cancel(key("resting-1"), &table(), vike_model::OrderCancelIntent::RiskOff)
        .expect("the lease takes the cancel");
    assert!(wait_until(WAIT, || cancels_of(&peer, "resting-1") == 1), "written");

    peer.restart();
    assert!(wait_until(WAIT, || adapter_starts(&peer) >= 2), "asked again");
    assert!(
        wait_until(WAIT, || cancels_of(&peer, "resting-1") == 2),
        "the held risk-off cancel is released after the NotRunning answer: {:?}",
        peer.ups()
    );
    drop(bind);
}

// ---- the admitted symbols the daemon's reconcile client was told ------------------------------------

/// The default peer, except that `SymbolFacts` is granted for any `*.P` symbol while `refuse` is false
/// and refused otherwise: the gatewayhub's public instrument list, as far as the node can tell.
fn config_granting_perp_facts(refuse: Arc<AtomicBool>) -> TradePeerConfig {
    config_granting_perp_facts_counted(refuse, Arc::new(AtomicUsize::new(0)))
}

/// [`config_granting_perp_facts`] that also counts the commits whose verdict the script has DECIDED.
/// The peer records a request (`facts_asked`) BEFORE it runs the script, so a test that flips `refuse`
/// the moment it sees the request can flip it before the script reads it and be answered the other way;
/// `decided` is bumped AFTER the flag was read, which is what such a test must wait for.
fn config_granting_perp_facts_counted(
    refuse: Arc<AtomicBool>,
    decided: Arc<AtomicUsize>,
) -> TradePeerConfig {
    let base = default_script();
    let script: fake_trade_peer::Script = Arc::new(move |frame| match frame {
        TradeUp::SymbolProperties { rid, symbol, probe, .. } => {
            let granted = !refuse.load(Ordering::SeqCst) && symbol.ends_with(".P");
            if !*probe {
                decided.fetch_add(1, Ordering::SeqCst);
            }
            vec![Step::Send(TradeDown::SymbolPropertiesReply {
                rid: *rid,
                properties: if granted {
                    Ok(vike_gatewayhub_client::proto::SymbolPropertiesWire {
                        properties: vike_model::SymbolProperties {
                            tick_size: 0.01,
                            step_size: 1.0,
                            ..Default::default()
                        },
                        ..Default::default()
                    })
                } else {
                    Err(SymbolPropertiesRefusal {
                        code: SymbolPropertiesRefusalCode::NoInstrument,
                        reason: format!("binance: no instrument {symbol}"),
                        refusal_id: None,
                    })
                },
            })]
        }
        other => base(other),
    });
    config_for("binance", Some(script))
}

fn facts_asked(peer: &TradePeer) -> usize {
    peer.ups()
        .iter()
        .filter(|f| matches!(f, TradeUp::SymbolProperties { probe: false, .. }))
        .count()
}

fn told(bind: &AdapterBind) -> Option<Vec<String>> {
    bind.reconcile.as_ref().expect("a reconcile handle").admitted_symbols()
}

/// `told` once it reads `want`, or after `WAIT`. A facts request is SEEN by the peer before its reply
/// is read by the link (which is when the symbol is recorded as told), and the link's own reconnect
/// poke can end `poke_after_facts` inside that window; the symbol is owed at the poke, not told.
fn told_settled(bind: &AdapterBind, want: &Option<Vec<String>>) -> Option<Vec<String>> {
    wait_until(WAIT, || told(bind) == *want);
    told(bind)
}

const SOL: &str = "SOLUSDT.P";

/// **After a gatewayhub restart the NEW daemon is told every symbol the account admitted, before the
/// reconcile pass that follows the restart.** The node's one-hour facts cache would answer the next
/// admission without asking, so nothing but the re-teaching worker ever reaches the new daemon: its
/// reconcile client reads the mounted symbol until it does, and a restored order on an admitted
/// symbol would be read as absent.
#[test]
fn a_gatewayhub_restart_tells_the_new_daemon_every_admitted_symbol_before_the_reconcile_pass() {
    let peer = TradePeer::start(config_granting_perp_facts(Arc::new(AtomicBool::new(false))));
    let backend = connect(&peer, "binance", BootHints::none());
    let (events, _lane) = fake_trade_peer::lane();
    let (trigger, pokes) = channel::<String>();
    let label = AccountLabel::Default;
    let bind =
        backend.start_adapter(query("binance", &label), &events, Some(trigger)).expect("starts");
    let facts = backend.symbol_facts();
    for symbol in [SOL, "ETHUSDT.P"] {
        facts.admission(vike_execution::testing::account_key("binance"), symbol).expect("granted");
        facts.admitted(vike_execution::testing::account_key("binance"), symbol);
    }
    assert_eq!(told(&bind), Some(vec![SOL.to_string(), "ETHUSDT.P".to_string()]));
    assert_eq!(facts_asked(&peer), 2);

    peer.restart();

    assert!(
        poke_after_facts(&pokes, &peer, 4),
        "the reconcile pass after the restart is requested once both symbols were asked of the NEW \
         daemon: {:?}",
        peer.ups()
    );
    assert_eq!(facts_asked(&peer), 4, "one request per symbol, no more");
    let ups = peer.ups();
    let second_start =
        ups.iter().enumerate().filter(|(_, f)| matches!(f, TradeUp::AdapterStart(_))).nth(1);
    let first_retold = ups
        .iter()
        .enumerate()
        .filter(|(_, f)| matches!(f, TradeUp::SymbolProperties { probe: false, .. }))
        .nth(2)
        .map(|(i, _)| i);
    assert!(
        second_start.zip(first_retold).is_some_and(|((s, _), r)| s < r),
        "after the adapter was started again: {ups:?}"
    );
    let want = Some(vec![SOL.to_string(), "ETHUSDT.P".to_string()]);
    assert_eq!(told_settled(&bind, &want), want);
}

/// The re-teaching is bounded: at most `MAX_EXTRA_SYMBOLS` symbols, one request each.
#[test]
fn the_retelling_is_bounded_by_the_extra_symbol_cap() {
    let peer = TradePeer::start(config_granting_perp_facts(Arc::new(AtomicBool::new(false))));
    let backend = connect(&peer, "binance", BootHints::none());
    let (events, _lane) = fake_trade_peer::lane();
    let (trigger, pokes) = channel::<String>();
    let label = AccountLabel::Default;
    let bind =
        backend.start_adapter(query("binance", &label), &events, Some(trigger)).expect("starts");
    let facts = backend.symbol_facts();
    for i in 0..vike_execution::MAX_EXTRA_SYMBOLS + 3 {
        let symbol = format!("S{i}USDT.P");
        let _ = facts.admission(vike_execution::testing::account_key("binance"), &symbol);
        facts.admitted(vike_execution::testing::account_key("binance"), &symbol);
    }
    let cap = vike_execution::MAX_EXTRA_SYMBOLS;
    assert_eq!(told(&bind).map(|l| l.len()), Some(cap));
    let before = facts_asked(&peer);

    peer.restart();
    assert!(poke_after_facts(&pokes, &peer, before + cap), "{:?}", peer.ups());
    assert_eq!(facts_asked(&peer) - before, cap, "one request per claimed symbol, no more");
    wait_until(WAIT, || told(&bind).map(|l| l.len()) == Some(cap));
    assert_eq!(told(&bind).map(|l| l.len()), Some(cap));
}

/// A re-teaching the daemon refuses must not be hidden by the facts cache: the reconcile pass runs
/// without the symbol (its orders are HELD by the core, not retired), and the next admission of the
/// symbol asks the daemon again, even though the node holds a fresh cached answer.
#[test]
fn a_symbol_the_new_daemon_refused_is_asked_again_by_the_next_admission_not_served_from_the_cache()
{
    let refuse = Arc::new(AtomicBool::new(false));
    let decided = Arc::new(AtomicUsize::new(0));
    let peer = TradePeer::start(config_granting_perp_facts_counted(
        Arc::clone(&refuse),
        Arc::clone(&decided),
    ));
    let backend = connect(&peer, "binance", BootHints::none());
    let (events, _lane) = fake_trade_peer::lane();
    let (trigger, pokes) = channel::<String>();
    let label = AccountLabel::Default;
    let bind =
        backend.start_adapter(query("binance", &label), &events, Some(trigger)).expect("starts");
    let facts = backend.symbol_facts();
    facts.admission(vike_execution::testing::account_key("binance"), SOL).expect("granted");
    facts.admitted(vike_execution::testing::account_key("binance"), SOL);

    refuse.store(true, Ordering::SeqCst);
    peer.restart();
    assert!(pokes.recv_timeout(WAIT).is_ok(), "the pass is requested whatever the retelling did");
    // `decided`, not `facts_asked`: the peer records a request BEFORE its script reads `refuse`, so
    // flipping the flag on the record alone could turn the refusal into a grant.
    assert!(
        wait_until(WAIT, || decided.load(Ordering::SeqCst) >= 2),
        "the daemon was asked (and refused) before the cache is tested: {:?}",
        peer.ups()
    );
    assert_eq!(told(&bind), Some(Vec::new()), "the daemon refused: nothing is claimed");

    refuse.store(false, Ordering::SeqCst);
    let before = facts_asked(&peer);
    facts.admission(vike_execution::testing::account_key("binance"), SOL).expect("granted now");
    facts.admitted(vike_execution::testing::account_key("binance"), SOL);
    assert!(facts_asked(&peer) > before, "the cached answer did not stand in for the daemon's");
    assert_eq!(told(&bind), Some(vec![SOL.to_string()]));
}

/// Wait for a reconcile poke that arrives once `expected` facts requests have been asked. The link's
/// own reconnect fires a poke too (it can come first, before the re-teaching), so the poke that
/// matters is the one the re-teaching worker sends AFTER telling the daemon.
fn poke_after_facts(
    pokes: &std::sync::mpsc::Receiver<String>,
    peer: &TradePeer,
    expected: usize,
) -> bool {
    while pokes.recv_timeout(WAIT).is_ok() {
        if facts_asked(peer) >= expected {
            return true;
        }
    }
    false
}

/// **A look is never claimed as read.** A Preview (or a refused order) asks the node for a symbol's
/// facts without admitting it; the daemon's reconcile client is not told, so the claim the next pass
/// carries must not list it (the core would read the venue's silence about an order on it as gone),
/// and a gatewayhub restart does not owe it to the new daemon.
#[test]
fn a_previewed_symbol_is_not_claimed_as_read_before_or_after_a_restart() {
    let peer = TradePeer::start(config_granting_perp_facts(Arc::new(AtomicBool::new(false))));
    let backend = connect(&peer, "binance", BootHints::none());
    let (events, _lane) = fake_trade_peer::lane();
    let (trigger, pokes) = channel::<String>();
    let label = AccountLabel::Default;
    let bind =
        backend.start_adapter(query("binance", &label), &events, Some(trigger)).expect("starts");
    let facts = backend.symbol_facts();
    facts
        .admission(vike_execution::testing::account_key("binance"), "ETHUSDT.P")
        .expect("a look is answered");
    facts.admission(vike_execution::testing::account_key("binance"), SOL).expect("granted");
    facts.admitted(vike_execution::testing::account_key("binance"), SOL);
    assert_eq!(told(&bind), Some(vec![SOL.to_string()]), "the look took no slot");

    peer.restart();

    assert!(poke_after_facts(&pokes, &peer, 2), "{:?}", peer.ups());
    let want = Some(vec![SOL.to_string()]);
    assert_eq!(told_settled(&bind, &want), want, "only the committed symbol is retold");
    assert_eq!(facts_asked(&peer), 2, "the look was not committed after the restart either");
}

/// **A balance the gatewayhub would hand over after ITS restart is still held back for an engine the node bound to
/// an assumed USD** (third review, HIGH-A, S1c). The oanda account is EUR; at the node's start the summary timed
/// out, so the gatewayhub told no currency and the node assumed USD. The gatewayhub is then restarted alone: the
/// node's re-teach sends `AdapterStart` again, the new gatewayhub reads the currency, gets EUR and would open its
/// own balance gate, and the node throws that reply away because its engine is not rebuilt. The cash is EUR and the
/// engine is the assumed USD, so the node's own gate (the engine's real binding) must keep holding it.
#[test]
fn a_gateway_restart_cannot_open_the_balance_gate_of_an_engine_bound_to_an_assumed_usd() {
    use vike_gatewayhub_client::proto::{AdapterReply, ReconcileKind, ReconcilePayload};
    let starts = Arc::new(AtomicUsize::new(0));
    let base = default_script();
    let script: fake_trade_peer::Script = {
        let starts = Arc::clone(&starts);
        Arc::new(move |frame| match frame {
            TradeUp::AdapterStart(s) => {
                // the first start: the summary timed out (nothing stated); every later one: EUR
                let first = starts.fetch_add(1, Ordering::SeqCst) == 0;
                vec![Step::Send(TradeDown::AdapterReply {
                    rid: s.rid,
                    reply: Box::new(AdapterReply::Running {
                        bound_tier: AccountTier::Demo,
                        grid: None,
                        contract_value: None,
                        margin_mode: None,
                        leg_grids: Vec::new(),
                        reconcile: true,
                        leverage_cap: None,
                        account_currency: (!first)
                            .then(|| vike_model::Asset::from_word("EUR"))
                            .flatten(),
                        account_currency_assumed: false,
                        native_time_release: false,
                        broker_code_len: 0,
                    }),
                })]
            }
            TradeUp::Reconcile { rid, kind: ReconcileKind::Balance } => {
                vec![Step::Send(TradeDown::ReconcileReply {
                    rid: *rid,
                    page: 0,
                    more: false,
                    payload: ReconcilePayload::Balance(Some(25_000.0)),
                    read: None,
                })]
            }
            other => base(other),
        })
    };
    let peer = TradePeer::start(config_for("oanda", Some(script)));
    let backend = connect(&peer, "oanda", BootHints::none());
    backend.symbol_facts().bind_exposure_cap(|_| true);
    let (events, _lane) = fake_trade_peer::lane();
    let label = AccountLabel::Default;
    let bind = backend
        .start_adapter(
            AdapterStartQuery { symbol: "EURUSD", ..query("oanda", &label) },
            &events,
            None,
        )
        .expect("starts");
    assert_eq!(
        (
            bind.account_currency.as_ref().map(vike_model::AccountCurrency::word),
            bind.account_currency.as_ref().is_some_and(vike_model::AccountCurrency::is_assumed)
        ),
        (Some("USD"), true),
        "nothing stated at the start: the assumed USD"
    );
    let recon = bind.reconcile.as_ref().expect("a reconcile client");
    assert_eq!(
        recon.fetch_balance(),
        Ok(None),
        "assumed at the start: the EUR cash is not adopted"
    );

    peer.restart();
    assert!(wait_until(WAIT, || adapter_starts(&peer) >= 2), "{:?}", peer.ups());
    assert_eq!(
        recon.fetch_balance(),
        Ok(None),
        "the restarted gatewayhub reads EUR, but the engine is still the assumed USD"
    );
}
