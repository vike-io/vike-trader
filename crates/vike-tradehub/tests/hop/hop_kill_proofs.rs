//! **Kill proofs for the hop** (wave 2, W19): each test PLANTS the failure the design says the system
//! survives, against the REAL pieces on both ends (the tradehub's own `VenueBackendGateway`, a real core, a real
//! gatewayhub server over a scripted venue that outlives it, a proxy a test can cut), and reads the verdict off
//! what the core and the venue actually hold, not off what a component says about itself.
//!
//! | proof | what is planted | R |
//! |---|---|---|
//! | `a_tradehub_holding_only_the_desktops_observe_key_cannot_open_a_strategy_lane` | the strategy-lane dial signs with the observe (or control) key | R25 |
//! | `a_gatewayhub_without_the_trade_class_is_refused_by_feature_name_before_a_mac_is_signed` | an old gatewayhub | 0112, R23 |
//! | `a_gatewayhub_restart_...` | the daemon restarts under a live lease with orders resting | R7, R10 |
//! | `the_trade_link_dropped_...` (4 tests) | the link dies with a submit queued, written-unread, written-unacked-but-read, written-across-an-epoch | R5, B.7 |
//! | `a_trade_link_outage_...` (4 tests) | the dead-man across the three disconnect sources | R6, B.9, W3d |
//! | `a_bridge_panic_...` | the bridge panics inside `submit` | W8b |
//!
//! **Not repeated here, cited:** the live-account lock held by another process refuses the whole live mount
//! under the PRODUCTION arming table (the path that was silently dead until W11c):
//! `crates/vike-tradehub/tests/hop/gateway_refusals.rs`'s
//! `a_live_lock_another_process_holds_refuses_the_whole_mount_in_the_locks_words` and
//! `crates/vike-gatewayhub/tests/trade_roster/trade_live_lock.rs`, which drive `TradeLaneBridge` over the real `REGISTRY`;
//! the NEVER-SENT and UNKNOWN ledger rules against a fake peer (`crates/vike-gatewayhub-client/tests/trade/never_sent.rs`,
//! `unknown_resolution.rs`); the latch's unit rules (`crates/vike-execution/src/link_deadman_tests.rs`).
//! What they could not show, and these do: the same rules hold through TCP, a real daemon, a real client and a
//! real core at once.
//!
//! **W9c (the account directory and `vars` reaching the bridges) had not landed on the branch this was
//! written against**, so its delivery proof is not here.

use std::collections::{BTreeSet, HashSet};
use std::net::TcpListener;
use std::sync::Arc;
use std::time::Duration;
use vike_data::DataClientBuilder;

use vike_core::CoreConfig;
use vike_data::{DataClient, DataClientSink, HistoryStore, HistoryStoreMemory, NoopSink};
use vike_datahub::feeds::{DataClientBrokerSharing, FeedBroker};
use vike_datahub::server::{ServerLanes, ServerTimings, serve_with_lanes};
use vike_datahub::strat::{StrategyLane, StrategyLaneLimits};
use vike_execution::link_deadman::DeadManLinkConfig;
use vike_execution::{Command, StreamStatusUpdate};
use vike_gatewayhub::testkit::gateway::trade_keys;
use vike_gatewayhub::testkit::trade::TradeCall;
use vike_gatewayhub::trade::lease::ADAPTER_FAILED_REASON;
use vike_gatewayhub_client::client::GatewayLink;
use vike_gatewayhub_client::trade::{
    NEVER_RECEIVED_SUBMIT_REASON, NEVER_SENT_MODIFY_REASON, NEVER_SENT_SUBMIT_REASON,
};
use vike_hub_protocol::auth::HubKeys;
use vike_model::ArmingBlock;
use vike_model::DeadManAction;
use vike_model::StreamWord;
use vike_model::accounts::account_keys::AccountLabel;
use vike_model::events::Event;
use vike_model::{FeedStatus, OrderStatus, TradingState};
use vike_order_sessions::test_support::key;
use vike_tradehub::feeds::{StrategyLaneFactories, StrategyLaneFactoriesProduction};
use vike_tradehub::venue_backend::gateway::VenueBackendGateway;
use vike_tradehub_core::{VenueBackend as _, VenueBackendError};

use crate::hop_rig;

use vike_gatewayhub_client::test_support::fake_peer;

use hop_rig::{
    Call, CoreRig, Fate, SYMBOL, Stack, VENUE, is_restated, is_terminal, order, order_client_id_of,
};
use vike_gatewayhub::testkit::trade_rig::fast_trade_timings;
use vike_log::poll::wait_until;
use vike_marketdata::Symbol;

const WAIT: Duration = Duration::from_secs(15);

fn plain_core() -> CoreConfig {
    CoreConfig { seed_cash: 10_000.0, ..CoreConfig::default() }
}

/// A refusal's error as a screen shows it, in this build's catalog (`vike_errors_table::shown_of`); empty for none.
fn shown(error: Option<&vike_errors::ErrorCode>) -> String {
    error.map_or_else(String::new, |e| vike_errors_table::shown_of(vike_errors::HubKey::LOCAL, e))
}

/// The words a screen shows for every `OrderRejected` the core's lane carried for `order_client_id`, in order: its
/// `error` in words.
fn rejects(rig: &CoreRig, order_client_id: &str) -> Vec<String> {
    rig.relayed
        .lock()
        .expect("the relay's record")
        .iter()
        .filter_map(|e| match e {
            Event::OrderRejected(r) if r.order_client_id == key(order_client_id) => {
                Some(shown(r.error.map(vike_errors::NestedError::written).as_ref()))
            }
            _ => None,
        })
        .collect()
}

/// How many terminal events the core's lane carried for `order_client_id`: an order must end exactly once.
fn terminals(rig: &CoreRig, order_client_id: &str) -> usize {
    rig.relayed
        .lock()
        .expect("the relay's record")
        .iter()
        .filter(|e| order_client_id_of(e) == Some(key(order_client_id)) && is_terminal(e))
        .count()
}

fn accepted(s: &Stack, order_client_id: &str) {
    assert!(
        s.rig.wait_status(order_client_id, OrderStatus::Accepted, WAIT),
        "{order_client_id} rests: {:?}",
        s.rig.orders()
    );
}

fn link_events(rig: &CoreRig) -> Vec<String> {
    rig.links.lock().expect("the relay's link record").clone()
}

/// Everything the core's lane carried about `order_client_id` and about the link, for a failure message.
fn dump(rig: &CoreRig, order_client_id: &str) -> String {
    let events: Vec<String> = rig
        .relayed
        .lock()
        .expect("the relay's record")
        .iter()
        .filter(|e| order_client_id_of(e) == Some(key(order_client_id)))
        .map(|e| format!("{e:?}"))
        .collect();
    format!(
        "orders {:?}\nevents of {order_client_id}: {events:?}\nlink: {:?}\ncursors: {:?}",
        rig.orders(),
        link_events(rig),
        rig.cursors.lock().expect("cursors")
    )
}
fn wait_link(rig: &CoreRig, what: &str) {
    assert!(
        wait_until(WAIT, || link_events(rig).iter().any(|l| l == what)),
        "the core was told `{what}`: {:?}",
        link_events(rig)
    );
}

// ---- R25: keys ---------------------------------------------------------------------------------------------

/// **R25: a tradehub holding only the desktop's OBSERVE key (or the control key) cannot open a strategy
/// lane.** The strategy lane is the datahub's `Scope::Trade`, which only the dedicated strategy-lane key
/// signs. The tradehub's feed constructor dials with whatever key it was handed as its strategy-lane key: a
/// datahub that holds all three refuses the dial of the other two, the feed never comes up, and the SAME
/// constructor with the right key comes up on the same server (so the refusal is the key's, not the rig's).
/// Which key a tradehub is HANDED is W1's predicate matrix (`crates/vike-ops/tests/settings_secrets/hub_key_store_gate`).
#[test]
fn a_tradehub_holding_only_the_desktops_observe_key_cannot_open_a_strategy_lane() {
    const OBSERVE: &[u8] = b"desktop-observe-key";
    const CONTROL: &[u8] = b"operator-control-key";
    const LANE: &[u8] = b"the-strategy-lane-key";

    let builder: DataClientBuilder = Box::new(
        |_: &str, _: Arc<dyn DataClientSink>| -> Result<Box<dyn DataClient + Send>, String> {
            Err("this test has no venue".into())
        },
    );
    let broker = FeedBroker::new(builder, |_| DataClientBrokerSharing::Shared);
    let hub =
        StrategyLane::new(broker, vec![VENUE.to_string()], None, StrategyLaneLimits::PRODUCTION);
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = listener.local_addr().expect("addr");
    let store: Arc<dyn HistoryStore + Send + Sync> = Arc::new(HistoryStoreMemory::new());
    let lanes = ServerLanes { strat: Some(hub), ..ServerLanes::default() };
    let keys = HubKeys::new(OBSERVE.to_vec(), CONTROL.to_vec()).with_trade(LANE.to_vec());
    std::thread::Builder::new()
        .name("r25-datahub".into())
        .spawn(move || {
            let _ = serve_with_lanes(
                listener,
                store,
                None,
                Some(keys),
                None,
                None,
                lanes,
                None,
                ServerTimings::PRODUCTION,
            );
        })
        .expect("spawn the datahub");

    let dial = |key: &[u8]| {
        let ctors = StrategyLaneFactoriesProduction::new(addr.to_string(), Some(key.to_vec()));
        let mut feed =
            ctors.strat(VENUE.word(), None, Arc::new(NoopSink)).expect("a feed is built");
        // A subscription is what puts a reader to work on every build of the feed.
        let _ = feed.subscribe_quotes(Symbol::new(SYMBOL));
        feed
    };

    // The control: the strategy-lane key opens the lane on this very server.
    let mut right = dial(LANE);
    assert!(wait_until(WAIT, || right.is_up()), "the strategy-lane key opens the lane");
    right.shutdown();

    for (name, key) in [("observe", OBSERVE), ("control", CONTROL)] {
        let mut wrong = dial(key);
        assert!(
            !wait_until(Duration::from_millis(2_500), || wrong.is_up()),
            "the {name} key must not open a strategy lane"
        );
        wrong.shutdown();
    }
}

// ---- 0112: an old gatewayhub --------------------------------------------------------------------------------

/// **A gatewayhub that does not advertise the trade class is refused LOCALLY, by feature name, before any
/// mac is signed** (decision 0112; R23: an old daemon never receives an order-scope signature). The peer
/// here is a wave-1 gatewayhub (the data features, no `gateway_trade`): the tradehub's backend reads its welcome,
/// refuses, and every demo/live account is NOT RUNNING (`start_adapter` is an `Unavailable`, never a paper
/// client). The peer's own record is the proof that nothing was signed.
#[test]
fn a_gatewayhub_without_the_trade_class_is_refused_by_feature_name_before_a_mac_is_signed() {
    let peer = fake_peer::FakePeer::start(
        fake_peer::PeerConfig::new().with_features(fake_peer::features(&[VENUE.word()], &[])),
    );
    let link = GatewayLink::new(peer.address_string(), trade_keys())
        .with_timings(vike_gatewayhub::testkit::gateway::fast_timings());
    let backend = VenueBackendGateway::connect(
        link,
        hop_rig::accounts(),
        "vike-tradehub-old-daemon".to_string(),
        Duration::from_millis(400),
    );
    let why = backend.gateway_down().expect("the old daemon is refused").to_string();
    assert!(why.contains("gateway_trade"), "the refusal names the missing feature: {why}");
    assert!(peer.hellos() >= 1, "it did read the daemon's welcome");
    assert!(
        peer.auths().is_empty(),
        "no Auth frame (so no mac) went to a daemon without the trade class: {:?}",
        peer.auths()
    );
    let label = AccountLabel::Default;
    match backend.start_adapter(hop_rig::start_query(&label), &hop_rig::poll_lane().0, None) {
        Err(VenueBackendError::Unavailable(_)) => {}
        other => panic!("a demo account on an old daemon is NOT RUNNING: {other:?}"),
    }
    assert!(peer.auths().is_empty(), "and the start signed nothing either");
}

// ---- R7, R10: the restart drill -------------------------------------------------------------------------------

/// The order client ids the bridge was taught, each with the venue order id it was taught under.
fn taught(lane: &hop_rig::ActorLane) -> BTreeSet<(String, Option<String>)> {
    lane.calls()
        .into_iter()
        .filter_map(|c| match c {
            Call::Adopt(pairs) => Some(pairs),
            _ => None,
        })
        .flatten()
        .map(|o| {
            (
                vike_order_sessions::test_support::name(o.order_client_id).to_string(),
                o.venue_order_id.map(String::from),
            )
        })
        .collect()
}

/// **A gatewayhub restart under a live lease, with orders resting** (B.7, B.8): the daemon comes back with a
/// new epoch and nothing in memory. The tradehub must (1) start the adapter again with the parameters of the
/// first, (2) re-teach the bridge EVERY resting order of the account, read off the real core's snapshot (a
/// filled order is not re-taught), (3) ask for a reconcile at once, and (4) carry on: events of the new
/// epoch reach the core (their sequence numbers start over; the old cursor must not eat them as
/// duplicates), and a cancel of a re-taught order reaches the venue and ends it.
#[test]
fn a_gatewayhub_restart_is_a_new_epoch_every_resting_order_is_re_taught_and_a_reconcile_is_asked() {
    let mut s = Stack::start(plain_core());
    s.world().fate("done", Fate::Fill);
    for order_client_id in ["r1", "r2", "r3"] {
        s.rig.submit(order(order_client_id, 100.0));
        accepted(&s, order_client_id);
    }
    s.rig.submit(order("done", 101.0));
    assert!(s.rig.wait_status("done", OrderStatus::Filled, WAIT), "{:?}", s.rig.orders());
    let first_epoch = s.rig.cursors.lock().expect("cursors").last().expect("events arrived").0;
    assert_eq!(s.hop.lane.inner.starts(), 1, "one adapter on the first daemon");
    let first_start = s
        .hop
        .lane
        .inner
        .calls()
        .into_iter()
        .find_map(|c| match c {
            TradeCall::Start { start, .. } => Some(start),
            _ => None,
        })
        .expect("the first AdapterStart");

    s.hop.restart_gateway();

    assert!(
        wait_until(WAIT, || s.hop.lane.inner.starts() == 1),
        "the adapter is started again on the NEW daemon: {:?}",
        s.hop.lane.inner.calls()
    );
    let second_start = s
        .hop
        .lane
        .inner
        .calls()
        .into_iter()
        .find_map(|c| match c {
            TradeCall::Start { start, .. } => Some(start),
            _ => None,
        })
        .expect("the second AdapterStart");
    assert_eq!(
        (&second_start.symbol, second_start.reconcile_enabled, second_start.takes_trigger),
        (&first_start.symbol, first_start.reconcile_enabled, first_start.takes_trigger),
        "restarted with the parameters of the first"
    );
    // Each with the venue order id the core's registry holds (the venue's accept said `v-<order client id>`), so a bridge
    // that keys its state by the venue's id (fxcm, IG, hyperliquid's modify) rebuilds it.
    let resting: BTreeSet<(String, Option<String>)> =
        ["r1", "r2", "r3"].map(|c| (c.to_string(), Some(format!("v-{c}")))).into();
    assert!(
        wait_until(WAIT, || taught(&s.hop.lane) == resting),
        "EVERY resting order, and only those, is re-taught with its venue order id: {:?}",
        s.hop.lane.calls()
    );
    assert!(s.triggers.recv_timeout(WAIT).is_ok(), "an immediate reconcile pass is requested");

    // Carrying on: an order of the new epoch is delivered, under a different epoch than the first events.
    s.rig.submit(order("after", 102.0));
    accepted(&s, "after");
    let epochs: BTreeSet<u64> =
        s.rig.cursors.lock().expect("cursors").iter().map(|(epoch, _)| *epoch).collect();
    assert!(epochs.len() >= 2 && !epochs.is_empty(), "two epochs reached the core: {epochs:?}");
    assert_ne!(
        s.rig.cursors.lock().expect("cursors").last().expect("events").0,
        first_epoch,
        "the latest events carry the new daemon's epoch"
    );
    // A re-taught order is cancellable at the venue after the restart.
    s.rig.cancel("r1");
    assert!(s.rig.wait_status("r1", OrderStatus::Canceled, WAIT), "{:?}", s.rig.orders());
    assert!(!s.world().resting().contains("r1"));
    // Nothing ended twice, nothing vanished.
    for order_client_id in ["r1", "r2", "r3", "done", "after"] {
        assert!(terminals(&s.rig, order_client_id) <= 1, "{order_client_id} ended at most once");
    }
}

// ---- R5: the trade link drops ------------------------------------------------------------------------------------

/// **A submit made while the link is down is a terminal reject at once, and the venue never sees it**; a
/// modify gets a non-terminal advisory (the order keeps its terms and the venue never hears the modify); a
/// cancel is NEVER shed: it is held and flushed at the reconnect, and the resting order ends. (B.7's table,
/// through TCP, a real daemon and a real core.)
#[test]
fn the_trade_link_dropped_with_a_submit_queued_is_a_terminal_reject_and_a_cancel_is_held_and_flushed()
 {
    let s = Stack::start(plain_core());
    s.rig.submit(order("r1", 100.0));
    accepted(&s, "r1");

    s.hop.proxy.cut();
    wait_link(&s.rig, "exec-link down");

    s.rig.submit(order("n1", 101.0));
    assert!(s.rig.wait_status("n1", OrderStatus::Rejected, WAIT), "{:?}", s.rig.orders());
    let why = rejects(&s.rig, "n1");
    assert!(
        why.len() == 1 && why[0].contains(NEVER_SENT_SUBMIT_REASON),
        "the NEVER-SENT words, once: {why:?}"
    );
    s.rig.modify("r1", None, Some(99.0));
    assert!(
        wait_until(WAIT, || {
            s
            .rig
            .relayed
            .lock()
            .expect("record")
            .iter()
            .any(|e| matches!(e, Event::OrderModifyRejected(m) if m.order_client_id == key("r1") && shown(m.error.map(vike_errors::NestedError::written).as_ref()).contains(NEVER_SENT_MODIFY_REASON)))
        }),
        "the modify is an advisory, not a terminal"
    );
    s.rig.cancel("r1");
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        s.world().resting().contains("r1"),
        "the cancel waits on the dead link, it is not lost"
    );

    s.hop.proxy.heal();
    assert!(s.rig.wait_status("r1", OrderStatus::Canceled, WAIT), "{:?}", s.rig.orders());
    assert!(!s.world().resting().contains("r1"), "the held cancel reached the venue");
    assert_eq!(s.world().seen_submits(), ["r1"], "n1 never reached the venue");
    assert!(!s.hop.lane.calls().iter().any(|c| matches!(c, Call::Modify(_))), "nor did the modify");
    assert_eq!(terminals(&s.rig, "n1"), 1, "n1 ended exactly once");
}

/// **A frame the daemon READ whose acknowledgement and events were lost is left to the venue**: after the
/// reconnect inside the same epoch the ring replays what the client missed, the order is accepted, and NO
/// false reject was synthesised for an order the venue holds.
#[test]
fn the_trade_link_dropped_after_the_daemon_read_a_submit_replays_it_and_never_rejects_it() {
    let s = Stack::start(plain_core());
    // The client holds a ring position only once it has heard one event: an earlier order gives it one, and
    // a client that has heard nothing yet opens fresh and replays nothing (a separate, documented edge).
    s.rig.submit(order("r0", 99.0));
    accepted(&s, "r0");
    s.hop.proxy.swallow_down(true);
    s.rig.submit(order("lost-ack", 100.0));
    assert!(
        wait_until(WAIT, || s.world().seen_submits().contains(&"lost-ack".to_string())),
        "the daemon read it and the venue has it"
    );
    s.hop.proxy.cut();
    s.hop.proxy.heal();

    assert!(
        s.rig.wait_status("lost-ack", OrderStatus::Accepted, WAIT),
        "the ring replays the missed events: {}",
        dump(&s.rig, "lost-ack")
    );
    assert!(rejects(&s.rig, "lost-ack").is_empty(), "no false reject for an order the venue holds");
    assert!(s.world().resting().contains("lost-ack"));
    assert_eq!(s.world().seen_submits(), ["r0", "lost-ack"], "and it was sent exactly once");
}

/// **W19-D3 (FIXED: `vike-gatewayhub-client`s `trade/cursor.rs` anchor, served by the gatewayhub's `trade/ring.rs`
/// `Resume`, W7/W8), found while writing the test above:** a client that has not yet heard ONE event holds no
/// ring position, so its redial inside the same epoch opens FRESH and the daemon replays nothing. The first
/// order of a quiet account, made just before a link flap, has its `OrderSubmitted` and `OrderAccepted` lost
/// for good (the daemon's ring holds them; nobody asks) while the venue holds the order: the core keeps it
/// `Initialized`, the watchdog's `confirm` answer is a bare `OrderAccepted` the fold drops (W19-D1), and the
/// last-resort reject then retires an order that rests at the venue. No reconcile is forced either (a fresh
/// open is not a `ReplayUnavailable`).
#[test]
fn the_trade_link_dropped_before_the_first_event_replays_it() {
    let s = Stack::start(plain_core());
    s.hop.proxy.swallow_down(true);
    s.rig.submit(order("first", 100.0));
    assert!(wait_until(WAIT, || s.world().seen_submits().contains(&"first".to_string())));
    s.hop.proxy.cut();
    s.hop.proxy.heal();
    assert!(
        s.rig.wait_status("first", OrderStatus::Accepted, WAIT),
        "the ring replays the events of the first order: {}",
        dump(&s.rig, "first")
    );
}

/// **A frame the daemon NEVER read is rejected after the reconnect, with the "never received" words**: the
/// gatewayhub's watermark proves it was not processed (same epoch), so a terminal is safe, and the venue
/// has no such order.
#[test]
fn the_trade_link_dropped_before_the_daemon_read_a_submit_rejects_it_as_never_received() {
    let s = Stack::start(plain_core());
    s.rig.submit(order("r1", 100.0));
    accepted(&s, "r1");
    s.hop.proxy.swallow_up(true);
    s.rig.submit(order("unread", 101.0));
    std::thread::sleep(Duration::from_millis(400));
    assert!(!s.world().seen_submits().contains(&"unread".to_string()), "the daemon never read it");
    s.hop.proxy.cut();
    s.hop.proxy.heal();

    assert!(s.rig.wait_status("unread", OrderStatus::Rejected, WAIT), "{:?}", s.rig.orders());
    let why = rejects(&s.rig, "unread");
    assert!(
        why.len() == 1 && why[0].contains(NEVER_RECEIVED_SUBMIT_REASON),
        "the never-received words, once: {why:?}"
    );
    assert!(
        !s.world().seen_submits().contains(&"unread".to_string()),
        "no phantom order at the venue"
    );
    assert_eq!(s.rig.status("r1"), Some(OrderStatus::Accepted), "the resting order is untouched");
}

/// **A submit written across a gatewayhub RESTART is UNKNOWN, and the venue's answer reaches the core**: the
/// new epoch has no watermark, so nothing is synthesised; the tradehub re-teaches the new daemon and asks it
/// to resolve the order by order client id (`confirm`), whose authoritative answer arrives as an ordinary
/// event on the core's lane. Here the venue HOLDS the order. Where the venue never saw it
/// ([`an_unknown_submit_the_venue_never_saw_is_never_given_a_false_terminal`]) nothing is invented.
///
/// What the core then DOES with that answer is the next test's ([`the_core_ends_a_resolved_unknown_submit_accepted`],
/// W19-D1, fixed).
#[test]
fn the_trade_link_dropped_across_a_gatewayhub_restart_leaves_the_submit_unknown_and_the_venue_answers()
 {
    let mut s = Stack::start(plain_core());
    s.hop.proxy.swallow_down(true);
    s.rig.submit(order("x", 100.0));
    assert!(wait_until(WAIT, || s.world().seen_submits().contains(&"x".to_string())));

    s.hop.restart_gateway();

    assert!(
        wait_until(WAIT, || s.hop.lane.calls().contains(&Call::Confirm("x".to_string()))),
        "the new daemon was asked to look the order up by order client id: {:?}",
        s.hop.lane.calls()
    );
    assert!(
        wait_until(WAIT, || s
            .rig
            .relayed
            .lock()
            .expect("record")
            .iter()
            .any(|e| matches!(e, Event::OrderAccepted(a) if a.order_client_id == key("x")))),
        "the venue's authoritative answer reached the core's lane: {}",
        dump(&s.rig, "x")
    );
    assert!(rejects(&s.rig, "x").is_empty(), "UNKNOWN is never turned into a reject");
    assert_eq!(s.world().seen_submits(), ["x"], "and the submit was never re-sent");
}

/// **W19-D1 (FIXED: `OrderRecord::apply_over_lost_prefix`, which the engine fold opens), found by the test above:**
/// the answer to an UNKNOWN submit is a bare `OrderAccepted` (`vike_bridge_core::resolve_ambiguous_submit`),
/// and the FSM's table accepts it only from `Submitted` (the r5 fixture pins that, so the table did not move). An order whose `OrderSubmitted` event was lost with the gatewayhub's ring is still
/// `Initialized` in the core, so `Engine::on_event` DROPPED the venue's answer (a silent
/// `Fold::Dropped`, counted only for terminals) and the order stays `Initialized` until the stuck-order
/// watchdog's last resort rejects it while it rests at the venue. The resolution chain delivers the answer
/// and the fold cannot use it, in exactly the case the chain exists for.
#[test]
fn the_core_ends_a_resolved_unknown_submit_accepted() {
    let mut s = Stack::start(plain_core());
    s.hop.proxy.swallow_down(true);
    s.rig.submit(order("x", 100.0));
    assert!(wait_until(WAIT, || s.world().seen_submits().contains(&"x".to_string())));
    s.hop.restart_gateway();
    assert!(
        s.rig.wait_status("x", OrderStatus::Accepted, WAIT),
        "the venue's answer resolved it: {}",
        dump(&s.rig, "x")
    );
}

/// **An UNKNOWN submit the venue never saw is NEVER given a false terminal**: the lookup finds nothing and
/// reports nothing, the order stays pending in the core for reconcile and the stuck-order watchdog (the
/// documented residual), and no reject appears.
#[test]
fn an_unknown_submit_the_venue_never_saw_is_never_given_a_false_terminal() {
    let mut s = Stack::start(plain_core());
    s.hop.proxy.swallow_up(true);
    s.rig.submit(order("y", 100.0));
    std::thread::sleep(Duration::from_millis(400));
    assert!(!s.world().seen_submits().contains(&"y".to_string()));

    s.hop.restart_gateway();

    assert!(
        wait_until(WAIT, || s.hop.lane.calls().contains(&Call::Confirm("y".to_string()))),
        "the lookup was asked: {:?}",
        s.hop.lane.calls()
    );
    std::thread::sleep(Duration::from_millis(600));
    let status = s.rig.status("y").expect("the core holds the order");
    assert!(!status.is_terminal(), "no false terminal: {status:?}");
    assert!(rejects(&s.rig, "y").is_empty());
    assert!(!s.world().seen_submits().contains(&"y".to_string()), "the venue never saw it");
}

/// **A terminal the venue's lookup RE-STATES is folded once** (the product half of `no_order_vanishes`' rule 1).
///
/// The daemon's `confirm` of an UNKNOWN submit answers with the venue's authoritative terminal as an ordinary
/// event under the next `seq`, so when the order's own cancel or fill is already in the core (the cancel was
/// released from the ledger's hold just before the lookup, or the live event is simply earlier) the lane
/// carries the ending twice, under two cursors the duplicate guard rightly calls two events. This pins that the
/// CORE is where that is made harmless: a re-stated fill books nothing again, a re-stated cancel changes no
/// order. The re-statement is injected on the lane's own door, behind a barrier (a command queued after it
/// folds after it: one ingest lane).
#[test]
fn the_core_folds_a_restated_terminal_once() {
    let s = Stack::start(plain_core());
    s.world().fate("f", Fate::Fill);
    s.rig.submit(order("f", 100.0));
    s.rig.submit(order("c", 101.0));
    assert!(s.rig.wait_status("f", OrderStatus::Filled, WAIT), "{:?}", s.rig.orders());
    accepted(&s, "c");
    s.rig.cancel("c");
    assert!(s.rig.wait_status("c", OrderStatus::Canceled, WAIT), "{:?}", s.rig.orders());

    let before = s.rig.core().snapshot();
    let door = s
        .rig
        .core()
        .event_sender()
        .routed(vike_model::accounts::account_keys::AccountRef::sole_account_of(VENUE));
    for order_client_id in ["f", "c"] {
        let answer = s.world().confirm(order_client_id);
        assert!(
            answer.len() == 1 && is_restated(&answer[0]) && is_terminal(&answer[0]),
            "the lookup re-states the ending: {answer:?}"
        );
        for e in answer {
            door.blocking_send(e).expect("the core takes the lookup's answer");
        }
    }
    s.rig.submit(order("barrier", 102.0));
    assert!(wait_until(WAIT, || s.rig.status("barrier").is_some()), "{:?}", s.rig.orders());
    let after = s.rig.core().snapshot();

    assert_eq!(
        format!(
            "{:?}",
            after
                .orders
                .iter()
                .filter(|o| o.order_client_id != vike_order_sessions::test_support::key("barrier"))
                .collect::<Vec<_>>()
        ),
        format!("{:?}", before.orders.iter().collect::<Vec<_>>()),
        "no order moved"
    );
    assert_eq!(after.balance.to_bits(), before.balance.to_bits(), "no money moved");
    assert_eq!(
        format!("{:?}", after.positions),
        format!("{:?}", before.positions),
        "no position moved"
    );
    assert_eq!(s.rig.status("f"), Some(OrderStatus::Filled));
    assert_eq!(s.rig.status("c"), Some(OrderStatus::Canceled));
}

/// What the core BOOKED, for comparing two runs: the positions as the read model states them, and the
/// balance bit for bit.
fn books(rig: &CoreRig) -> (String, u64) {
    let snap = rig.core().snapshot();
    (format!("{:?}", snap.positions), snap.balance.to_bits())
}

/// The commission every fill of these tests carries: with none, a buy opens a position and moves no balance,
/// and a test that reads the balance would see nothing either way.
const COMMISSION: f64 = 0.5;

/// What the core books for an order `x` the venue fills while the link is whole: the reference a run that
/// lost the live events must reach by another road. Returns the booked state after the fill.
fn books_of_a_live_fill() -> (String, u64) {
    let s = Stack::start(plain_core());
    s.world().set_commission(COMMISSION);
    s.world().fate("x", Fate::Fill);
    s.rig.submit(order("x", 100.0));
    assert!(s.rig.wait_status("x", OrderStatus::Filled, WAIT), "{}", dump(&s.rig, "x"));
    assert!(
        wait_until(WAIT, || !s.rig.core().snapshot().positions.is_empty()),
        "the live fill is booked: {}",
        dump(&s.rig, "x")
    );
    books(&s.rig)
}

/// **W2F-D1 (FIXED in the client, `vike-gatewayhub-client`'s `trade/shared.rs` `Shared::deliver_event`; found
/// while triaging the `no_order_vanishes` flake, the sibling of W19-D1):** the venue FILLED an order whose
/// `OrderSubmitted` and `OrderAccepted` died with the old daemon's ring, so the lookup's answer is the
/// TERMINAL event, not a bare `OrderAccepted`. The core holds the order `Initialized` and its table refuses a
/// terminal from there; the client, which knows the order client id is UNKNOWN, states the implied
/// `OrderSubmitted`+`OrderAccepted` ahead of the venue's word, so the order ends where the venue left it
/// instead of waiting for the stuck-order watchdog's last resort to REJECT a filled order.
///
/// **W2G-2 (money): and the FILL is booked.** The wrap alone moves only the order's FSM; the position, the commission
/// and the balance are the BARE fill's, which the lookup does not state. The client states the fill the wrap
/// embeds, so the core ends with the position and the balance a live fill books (read off the core, against a
/// run where the fill was live), and the venue's own bare fill arriving afterwards moves nothing (the core's
/// trade-id dedup).
#[test]
fn the_core_ends_a_filled_unknown_submit_filled() {
    let reference = books_of_a_live_fill();
    assert_ne!(reference.1, 10_000f64.to_bits(), "the commission moved the balance: {reference:?}");

    let mut s = Stack::start(plain_core());
    s.world().set_commission(COMMISSION);
    s.world().fate("x", Fate::Fill);
    s.hop.proxy.swallow_down(true);
    s.rig.submit(order("x", 100.0));
    assert!(wait_until(WAIT, || s.world().seen_submits().contains(&"x".to_string())));
    s.hop.restart_gateway();
    assert!(
        s.rig.wait_status("x", OrderStatus::Filled, Duration::from_secs(8)),
        "the venue's terminal answer ended it: {}",
        dump(&s.rig, "x")
    );
    assert_eq!(terminals(&s.rig, "x"), 1, "{}", dump(&s.rig, "x"));
    assert!(rejects(&s.rig, "x").is_empty(), "no phantom reject: {}", dump(&s.rig, "x"));
    assert!(
        wait_until(WAIT, || books(&s.rig) == reference),
        "the fill was BOOKED (position, commission, balance), not only the order's status: got {:?}, a live \
         fill books {reference:?}\n{}",
        books(&s.rig),
        dump(&s.rig, "x")
    );

    // The venue's own bare fill arrives late (the ring replay, a reconcile): the same trade id, booked once.
    let Some(Event::OrderFilled(wrap)) = s.world().confirm("x").into_iter().next() else {
        panic!("the venue restates the fill")
    };
    let door = s
        .rig
        .core()
        .event_sender()
        .routed(vike_model::accounts::account_keys::AccountRef::sole_account_of(VENUE));
    door.blocking_send(Event::Fill(wrap.fill)).expect("the core takes the late fill");
    s.rig.submit(order("barrier", 102.0));
    assert!(wait_until(WAIT, || s.rig.status("barrier").is_some()), "{:?}", s.rig.orders());
    assert_eq!(books(&s.rig), reference, "the late bare fill moved nothing: deduped by trade id");
}

/// **W2G-1 (money): a bridge's SYNTHETIC cancel must not end a filled UNKNOWN submit Canceled.** Bybit
/// (110001, 170213) and okx (51400-51402) report a cancel of an order that is gone ("too late", already filled,
/// not found) as SUCCESS, and the shared actor states `OrderCanceled { ts: 0, filled_qty: None }`. The core cancels a live order,
/// `Initialized` included; the cancel Written before the daemon died is held again and re-sent after the new
/// adapter is up, AHEAD of the lookup (the re-teaching worker releases the held cancels, then asks
/// `ResolveOrders`). That synthetic answer used to earn the implied prefix and end the order Canceled and flat
/// while the venue held it filled, and cleared UNKNOWN so the lookup's truth was dropped. It is now the
/// advisory it is, the order client id stays UNKNOWN, and the lookup's filled wrap ends the order Filled with the fill booked.
#[test]
fn a_synthetic_cancel_of_a_filled_unknown_submit_does_not_end_it_canceled() {
    let reference = books_of_a_live_fill();

    let mut s = Stack::start(plain_core());
    s.world().set_commission(COMMISSION);
    s.world().swallow_cancels_of_gone_orders(true);
    s.world().fate("x", Fate::Fill);
    s.hop.proxy.swallow_down(true);
    s.rig.submit(order("x", 100.0));
    assert!(wait_until(WAIT, || s.world().seen_submits().contains(&"x".to_string())));
    s.rig.cancel("x"); // a sweep or a strategy cancels the order it cannot see the end of
    assert!(
        wait_until(WAIT, || s
            .hop
            .lane
            .calls()
            .iter()
            .any(|c| matches!(c, Call::Cancel(order_client_id, _) if order_client_id == "x"))),
        "the cancel reached the daemon before it died: {:?}",
        s.hop.lane.calls()
    );

    s.hop.restart_gateway();

    // The new daemon's lane starts empty: its Cancel is the held one, sent again, and it arrives BEFORE the
    // lookup (the re-teaching worker releases the held cancels, then asks `ResolveOrders`).
    assert!(
        wait_until(WAIT, || {
            let calls = s.hop.lane.calls();
            let cancel = calls.iter().position(
                |c| matches!(c, Call::Cancel(order_client_id, _) if order_client_id == "x"),
            );
            let confirm = calls.iter().position(|c| *c == Call::Confirm("x".to_string()));
            matches!((cancel, confirm), (Some(c), Some(f)) if c < f)
        }),
        "the held cancel was sent again to the new adapter, ahead of the lookup: {:?}",
        s.hop.lane.calls()
    );
    assert!(
        s.rig.wait_status("x", OrderStatus::Filled, Duration::from_secs(8)),
        "the lookup's word ended it, not the synthetic cancel: {}",
        dump(&s.rig, "x")
    );
    // The held cancel's answer (the bridge's synthetic cancel, however the client states it) travels the
    // same lane as the lookup's word, in EITHER order: the actor answers the cancel on its command thread
    // and the lookup on its own, so the two race to the lane. Wait for the answer to be there instead of
    // sleeping and hoping it has arrived, then judge what the core did with it.
    let answer_of_the_cancel = |e: &Event| {
        matches!(e, Event::OrderCanceled(c) if c.order_client_id == key("x"))
            || matches!(e, Event::OrderCancelRejected(c) if c.order_client_id == key("x"))
    };
    assert!(
        wait_until(WAIT, || s
            .rig
            .relayed
            .lock()
            .expect("the relay's record")
            .iter()
            .any(answer_of_the_cancel)),
        "the answer to the held cancel reached the core's lane: {}",
        dump(&s.rig, "x")
    );
    // BARRIER: the answer being in `relayed` only means it left the lane, not that the core FOLDED it. A
    // sentinel order queued behind it on the core's own single-writer inbox is folded only after everything
    // ahead of it, so once it shows a status a late `OrderCanceled` has been applied (or dropped) and the
    // status and books read below are the FINAL ones.
    s.rig.submit(order("barrier", 102.0));
    assert!(wait_until(WAIT, || s.rig.status("barrier").is_some()), "{:?}", s.rig.orders());
    assert_eq!(s.rig.status("x"), Some(OrderStatus::Filled), "{}", dump(&s.rig, "x"));
    // NOT `terminals(.., "x") == 1`: when the fill wins the race the bridge's bare synthetic cancel
    // legitimately follows it on the lane (a no-op in the core), so the lane carries two terminal
    // EVENTS for one ending (measured: ~4 of 70 runs). The ending is the fill, once.
    assert_eq!(
        s.rig
            .relayed
            .lock()
            .expect("the relay's record")
            .iter()
            .filter(|e| matches!(e, Event::OrderFilled(f) if f.order_client_id == key("x")))
            .count(),
        1,
        "{}",
        dump(&s.rig, "x")
    );
    assert!(rejects(&s.rig, "x").is_empty(), "no phantom reject: {}", dump(&s.rig, "x"));
    // The synthetic cancel must never be the order's ENDING: if the lookup's fill got there first the client
    // no longer holds the order client id UNKNOWN and the cancel reaches the core as the bare re-statement it is (the
    // core folds it as a no-op on the filled order, `the_core_folds_a_restated_terminal_once`); if the cancel
    // got there first the client states it as an advisory. What may never happen is a terminal cancel AHEAD
    // of the fill.
    let (filled_at, canceled_at) = {
        let relayed = s.rig.relayed.lock().expect("the relay's record");
        (
            relayed
                .iter()
                .position(|e| matches!(e, Event::OrderFilled(f) if f.order_client_id == key("x"))),
            relayed.iter().position(
                |e| matches!(e, Event::OrderCanceled(c) if c.order_client_id == key("x")),
            ),
        )
    };
    assert!(
        filled_at.is_some_and(|f| canceled_at.is_none_or(|c| f < c)),
        "no terminal cancel reached the core ahead of the fill of a filled order: {}",
        dump(&s.rig, "x")
    );
    assert!(
        wait_until(WAIT, || books(&s.rig) == reference),
        "and the fill is booked: got {:?}, a live fill books {reference:?}\n{}",
        books(&s.rig),
        dump(&s.rig, "x")
    );
}

/// **The gatewayhub's first-wins memory must not hide the venue's stamped cancel of an UNKNOWN submit.** After a
/// gatewayhub restart the lookup answers the resolver's optimistic accept (it names no venue order, so the
/// order client id stays UNKNOWN), the operator cancels the order, the shared actor answers with its SYNTHETIC
/// `OrderCanceled { ts: 0, filled_qty: None }` (which the client states as an advisory, W2G-1) and the venue's own stamped
/// cancel follows. Remembering the bare accept made that stamped cancel a same-word repeat of the synthetic
/// one, dropped before the ring: the order stayed UNKNOWN until the watchdog's phantom reject or reconcile.
#[test]
fn an_unknown_submit_answered_with_a_bare_accept_and_cancelled_ends_canceled_on_the_venues_stamped_row()
 {
    let mut s = Stack::start(plain_core());
    s.world().bare_lookups(true);
    s.world().synthetic_then_stamped_cancels(true);
    s.hop.proxy.swallow_down(true);
    s.rig.submit(order("x", 100.0));
    assert!(wait_until(WAIT, || s.world().seen_submits().contains(&"x".to_string())));

    s.hop.restart_gateway();

    assert!(
        wait_until(WAIT, || s.hop.lane.calls().contains(&Call::Confirm("x".to_string()))),
        "the new daemon looked the order up: {:?}",
        s.hop.lane.calls()
    );
    assert!(
        wait_until(WAIT, || {
            s.rig.relayed.lock().expect("record").iter().any(
            |e| matches!(e, Event::OrderAccepted(a) if a.order_client_id == key("x") && a.venue_order_id.is_none())
        )
        }),
        "the lookup's bare accept reached the core's lane: {}",
        dump(&s.rig, "x")
    );

    s.rig.cancel("x");
    assert!(
        wait_until(WAIT, || s
            .hop
            .lane
            .calls()
            .iter()
            .any(|c| matches!(c, Call::Cancel(order_client_id, _) if order_client_id == "x"))),
        "the cancel reached the new daemon: {:?}",
        s.hop.lane.calls()
    );
    assert!(
        s.rig.wait_status("x", OrderStatus::Canceled, Duration::from_secs(8)),
        "the venue's stamped cancel ended it: {}",
        dump(&s.rig, "x")
    );
    assert!(rejects(&s.rig, "x").is_empty(), "no phantom reject: {}", dump(&s.rig, "x"));
}

/// **W2F-D1 and the journal: the implied prefix is journaled like any event, so the journal REFOLDS to the
/// same bytes.** The same ending as above on a JOURNALED core: the exit `Snapshot` holds the order `Filled`, and
/// `replay_offline` re-pumps the raw records through the same fold and passes its state-hash fence, twice,
/// with the same hash.
#[test]
fn a_journal_holding_a_filled_unknown_submit_refolds_to_the_same_bytes() {
    let dir = tempfile::tempdir().expect("a dir");
    let journal = dir.path().join("journal");
    let config = CoreConfig {
        seed_cash: 10_000.0,
        order_client_id_session: Some(("cafef00d".into(), 0)),
        journal: Some(vike_core::JournalConfig {
            dir: journal.clone(),
            file: vike_journal::JournalFileConfig { segment_bytes: 1 << 20, flush_every: 1 },
            snapshot_every: 2,
        }),
        journal_fence_waits_out_stalls: true, // a CI journal stall is not this test's subject
        ..CoreConfig::default()
    };
    let mut s = Stack::start(config);
    // Warm the journal so a cadence `Snapshot` (the replay BASE) precedes the scenario.
    for order_client_id in ["w1", "w2", "w3"] {
        s.rig.submit(order(order_client_id, 99.0));
        accepted(&s, order_client_id);
    }
    s.world().fate("x", Fate::Fill);
    s.hop.proxy.swallow_down(true);
    s.rig.submit(order("x", 100.0));
    assert!(wait_until(WAIT, || s.world().seen_submits().contains(&"x".to_string())));
    s.hop.restart_gateway();
    assert!(
        s.rig.wait_status("x", OrderStatus::Filled, Duration::from_secs(8)),
        "the venue's terminal answer ended it: {}",
        dump(&s.rig, "x")
    );
    s.rig.shutdown();

    let records =
        vike_journal::Journal::read_all(&journal, &vike_order_sessions::test_support::table())
            .expect("the journal reads");
    let exit_status = records
        .into_iter()
        .rev()
        .find_map(|r| match r {
            vike_journal::JournalRecord::Snapshot { engines, .. } => engines[0]
                .registry
                .iter()
                .find(|(order_client_id, _)| order_client_id == "x")
                .map(|(_, order)| order.status),
            _ => None,
        })
        .expect("a clean stop writes an exit Snapshot holding the order");
    assert_eq!(exit_status, OrderStatus::Filled);

    let first = vike_core::replay::replay_offline::<vike_order_sessions::OrderSessions>(&journal)
        .expect("the fence holds: the refold lands what the live run did");
    let second = vike_core::replay::replay_offline::<vike_order_sessions::OrderSessions>(&journal)
        .expect("and again");
    assert_eq!(first.final_hash, second.final_hash, "a refold is deterministic");
    assert!(first.snaps_compared >= 1);
}

// ---- R6, B.9, W3d: the link dead-man across the disconnect sources ---------------------------------------------------

fn deadman_core() -> CoreConfig {
    CoreConfig {
        seed_cash: 10_000.0,
        link_deadman: Some(DeadManLinkConfig {
            grace: Duration::from_millis(1_500),
            action: DeadManAction::CancelAllAndHalt,
            venues: HashSet::from([VENUE]),
            clock: None,
        }),
        ..CoreConfig::default()
    }
}

fn status_update(stream: &str, status: FeedStatus) -> StreamStatusUpdate {
    StreamStatusUpdate {
        venue: VENUE,
        symbol: SYMBOL.into(),
        stream: StreamWord::from_word(stream).expect("a stream's word"),
        status,
    }
}

fn halted(s: &Stack) -> bool {
    s.rig.core().snapshot().trading_state == TradingState::Halted
}

/// The operator's node-wide `resume` while the venue's trade link is STILL down: the core says it left the
/// venue halted (a ring note) and the venue stays `Halted` (decision 0180).
fn resume_is_refused_for_the_dead_venue(s: &Stack) {
    s.rig.core().send_command(Command::SetTradingState(TradingState::Active));
    assert!(
        wait_until(WAIT, || {
            let left = vike_core::NoteCoreLivenessId::ResumeLeftHalted.word();
            !vike_execution::testing::said_note_in(&s.rig.core().snapshot(), left).is_empty()
        }),
        "the core says the resume left the venue halted"
    );
    assert!(halted(s), "a node-wide resume does not reopen a venue whose link is down");
}

/// **A trade-link outage longer than the grace trips the dead-man, and the cancel it issues is queued on
/// the dead link and flushes at the reconnect** (C9: a risk-off cancel is never shed). Inside the grace
/// nothing trips. The trade link's own disclosure words reached the core as `Disconnected` then `Live` on
/// the reserved `gateway-trade` word.
#[test]
fn a_trade_link_outage_past_the_grace_trips_the_dead_man_and_its_cancel_flushes_at_the_reconnect() {
    let s = Stack::start(deadman_core());
    s.rig.submit(order("r1", 100.0));
    accepted(&s, "r1");

    s.hop.proxy.cut();
    wait_link(&s.rig, "exec-link down");
    wait_link(&s.rig, &format!("status {} Disconnected", StreamWord::TradeLink));
    std::thread::sleep(Duration::from_millis(400));
    assert!(!halted(&s), "inside the grace nothing trips");

    assert!(
        wait_until(WAIT, || halted(&s)),
        "past the grace the dead-man cancels and halts the venue"
    );
    assert!(s.world().resting().contains("r1"), "the cancel is queued on the dead link, not lost");

    s.hop.proxy.heal();
    assert!(s.rig.wait_status("r1", OrderStatus::Canceled, WAIT), "{:?}", s.rig.orders());
    assert!(!s.world().resting().contains("r1"), "the held risk-off cancel reached the venue");
    wait_link(&s.rig, "exec-link up");
    wait_link(&s.rig, &format!("status {} Live", StreamWord::TradeLink));
    // The link is Live again, so the venue is released by the next link sweep (decision 0180).
    assert!(wait_until(WAIT, || !halted(&s)), "the halted venue re-arms when its link is back");
}

/// **A flap shorter than the grace trips nothing** (the `Live` on the same word closes the window).
#[test]
fn a_trade_link_flap_inside_the_grace_trips_nothing() {
    let s = Stack::start(deadman_core());
    s.rig.submit(order("r1", 100.0));
    accepted(&s, "r1");

    s.hop.proxy.cut();
    wait_link(&s.rig, "exec-link down");
    std::thread::sleep(Duration::from_millis(300));
    s.hop.proxy.heal();
    wait_link(&s.rig, "exec-link up");
    std::thread::sleep(Duration::from_millis(2_300));
    assert!(!halted(&s), "the window closed before the grace");
    assert_eq!(s.rig.status("r1"), Some(OrderStatus::Accepted), "r1 is untouched");
}

/// **A `Live` from another source does not clear the trade link's outage** (B.9, W3b): the venue's own feed
/// and the strategy lane both report `Live` while the trade link is down; the trade-link window stays open
/// and trips at its grace.
#[test]
fn a_strategy_or_venue_live_does_not_clear_a_trade_link_outage() {
    let s = Stack::start(deadman_core());

    s.hop.proxy.cut();
    wait_link(&s.rig, &format!("status {} Disconnected", StreamWord::TradeLink));
    let ticks = s.rig.core().tick_sender();
    let _ = ticks.stream_status(status_update("ticks", FeedStatus::Live));
    let _ = ticks.stream_status(status_update(StreamWord::STRATEGY_LINK, FeedStatus::Live));

    assert!(
        wait_until(WAIT, || halted(&s)),
        "the trade link's outage still trips: another source's Live closed only its own window"
    );
}

/// **A node-wide `resume` does not reopen a venue whose trade link is STILL down, and each source acts for its
/// own outage** (W3d, and the review of v0.1.71). The trade link's outage trips; the operator's `resume` with
/// the link still cut leaves the venue halted (it used to empty the overlay and leave the tripped window
/// unable to trip again); the venue's own feed going down meanwhile changes nothing; when every link is
/// back the venue re-arms to the operator's `Active`; and a NEW outage of the venue source acts again.
#[test]
fn a_node_wide_resume_leaves_a_dead_trade_link_halted_and_a_new_outage_acts_again() {
    let s = Stack::start(deadman_core());
    let ticks = s.rig.core().tick_sender();

    s.hop.proxy.cut();
    wait_link(&s.rig, &format!("status {} Disconnected", StreamWord::TradeLink));
    assert!(wait_until(WAIT, || halted(&s)), "the trade link's outage trips");

    resume_is_refused_for_the_dead_venue(&s);
    let _ = ticks.stream_status(status_update("ticks", FeedStatus::Disconnected));
    std::thread::sleep(Duration::from_millis(2_600));
    assert!(halted(&s), "the venue's own window tripped too, and the venue is still halted");

    s.hop.proxy.heal();
    wait_link(&s.rig, &format!("status {} Live", StreamWord::TradeLink));
    let _ = ticks.stream_status(status_update("ticks", FeedStatus::Live));
    assert!(
        wait_until(WAIT, || !halted(&s)),
        "every link is back: the venue re-arms to the state the operator set"
    );

    let _ = ticks.stream_status(status_update("ticks", FeedStatus::Disconnected));
    assert!(wait_until(WAIT, || halted(&s)), "a NEW outage of the venue source acts again");
}

// ---- W8b: a bridge panic ---------------------------------------------------------------------------------------------

/// **A bridge that panics mid-order ends that order in a terminal reject, never a vanished one** (W8b):
/// the daemon catches the panic, answers the command in hand (and every later command) with a terminal
/// reject through the ring, and keeps the resting order's state honest (neither lost nor falsely ended).
/// The venue never saw the panicking order or the ones after it, and each ended exactly once.
#[test]
fn a_bridge_panic_mid_order_ends_in_a_terminal_reject_and_never_a_vanished_order() {
    let s = Stack::start(plain_core());
    s.rig.submit(order("ok1", 100.0));
    accepted(&s, "ok1");
    s.hop.lane.poison("boom");

    s.rig.submit(order("boom", 101.0));
    assert!(s.rig.wait_status("boom", OrderStatus::Rejected, WAIT), "{:?}", s.rig.orders());
    s.rig.submit(order("after", 102.0));
    assert!(s.rig.wait_status("after", OrderStatus::Rejected, WAIT), "{:?}", s.rig.orders());

    let why = rejects(&s.rig, "boom");
    assert!(
        why.len() == 1 && why[0].contains(ADAPTER_FAILED_REASON),
        "the order in hand gets the daemon's adapter-failed words, once: {why:?}"
    );
    for order_client_id in ["boom", "after"] {
        assert_eq!(
            rejects(&s.rig, order_client_id).len(),
            1,
            "{order_client_id} was rejected once"
        );
        assert_eq!(terminals(&s.rig, order_client_id), 1, "{order_client_id} ended exactly once");
    }
    assert_eq!(
        s.world().seen_submits(),
        ["ok1"],
        "the venue saw neither the panic nor what followed"
    );
    assert_eq!(s.rig.status("ok1"), Some(OrderStatus::Accepted), "the resting order is honest");
}

// ---- decision 0169, slice S1: an account joins the RUNNING node -----------------------------------------------------

/// The account the operator activates while the node runs.
fn added_account() -> AccountLabel {
    AccountLabel::parse("ALT").expect("a legal label")
}

/// The added account's route key.
const ADDED_KEY: &str = "binance#ALT";

/// **A lease another client holds refuses THAT ONE account, never the node** (hazard H8 of the plan: at BOOT
/// a held lease refuses the whole live mount; a hot start must instead leave one account NOT RUNNING and touch
/// nothing else). A rival tradehub, over the same gatewayhub, asks for the default account the stack's
/// backend holds: refused, named, counted; its other account is a lease nobody holds and starts; and the
/// node that holds the first lease keeps trading.
#[test]
fn a_lease_another_client_holds_refuses_that_one_account_and_not_the_others() {
    let s = Stack::start(plain_core());
    let alt = added_account();
    let rival = VenueBackendGateway::connect(
        s.hop.link(),
        hop_rig::accounts_with(&alt),
        "vike-tradehub-rival".to_string(),
        Duration::from_secs(5),
    )
    .with_timings(fast_trade_timings());
    let (events, source) = hop_rig::live_lane();
    source.discard();

    let refused = rival.start_adapter(hop_rig::start_query(&AccountLabel::Default), &events, None);
    assert!(
        matches!(refused, Err(VenueBackendError::NotRunning(ArmingBlock::AdapterFailed))),
        "a held lease is that account NOT RUNNING, not a panic and not another account: {:?}",
        refused.map(|_| "a bind")
    );
    assert_eq!(rival.lease_refusals().len(), 1, "the refusal is counted once, in words");

    let other = rival.start_adapter(hop_rig::start_query_for(&alt, ADDED_KEY), &events, None);
    assert!(other.is_ok(), "the rival's OTHER account starts: {:?}", other.map(|_| "a bind"));

    s.rig.submit(order("held", 100.0));
    accepted(&s, "held");
}

/// **An add while the gatewayhub is away leaves NO engine, and when it is back exactly ONE — never two.**
/// The backend's table is asked for again before the cut (the account watcher's `refreshed`); the cut link
/// makes the start `Unavailable` and nothing reaches the core; after the heal the adapter starts, the engine
/// joins, and a second hand-over of the same account is refused by the core itself.
#[test]
fn an_add_while_the_gatewayhub_is_away_leaves_none_and_after_it_one_never_two() {
    let s = Stack::start(plain_core());
    let alt = added_account();
    let fresh = s.backend.refreshed(hop_rig::accounts_with(&alt), HashSet::new());
    s.hop.proxy.cut();
    let (events, source) = hop_rig::live_lane();
    source.discard();

    let during = fresh.start_adapter(hop_rig::start_query_for(&alt, ADDED_KEY), &events, None);
    assert!(
        matches!(during, Err(VenueBackendError::Unavailable(_))),
        "an away gatewayhub is `unavailable` for that account: {:?}",
        during.map(|_| "a bind")
    );
    assert!(
        !wait_until(Duration::from_millis(300), || s.rig.core().snapshot().portfolio.venues.len()
            > 1),
        "no engine reached the core"
    );

    s.hop.proxy.heal();
    let mut bind = None;
    assert!(
        wait_until(WAIT, || {
            match fresh.start_adapter(hop_rig::start_query_for(&alt, ADDED_KEY), &events, None) {
                Ok(b) => {
                    bind = Some(b);
                    true
                }
                Err(_) => false,
            }
        }),
        "the adapter starts once the gatewayhub is back"
    );
    s.rig.add_account(bind.expect("the bind").client, ADDED_KEY);
    assert!(s.rig.wait_engines(2, WAIT), "exactly one engine joined");

    // A second hand-over of the same account (a retry that raced the first) is refused by the core.
    let (twin_events, twin_source) = hop_rig::live_lane();
    twin_source.discard();
    s.rig.add_account(Box::new(s.world().actor(twin_events)), ADDED_KEY);
    assert!(
        wait_until(WAIT, || {
            let refused = [
                vike_core::NoteCoreAccountId::AddRefusedNoDoor,
                vike_core::NoteCoreAccountId::AddRefusedParcel,
                vike_core::NoteCoreAccountId::AddRefusedRunning,
            ];
            !vike_execution::testing::said_notes_in(
                &s.rig.core().snapshot(),
                &refused.map(|id| id.word()),
            )
            .is_empty()
        }),
        "the core says it refused the duplicate"
    );
    assert_eq!(
        s.rig.core().snapshot().portfolio.venues.len(),
        2,
        "never two engines for one account"
    );
}

// ---- decision 0169, slice S2: an account STOPS in the RUNNING node ---------------------------------------------------

/// The stop the account watcher sends for the added account.
fn stop_of_added() -> vike_execution::ArmingNotRunningView {
    vike_execution::ArmingNotRunningView {
        account: vike_model::accounts::account_keys::AccountNamed::of(
            VENUE.word(),
            added_account(),
        ),
        tier: None,
        reason: "account inactive".to_string(),
        block: Some(vike_model::ArmingBlock::AccountInactive),
        refusal_id: None,
    }
}

/// A stack with the default account's engine AND a second, started account whose lane is relayed into the
/// core, one resting order in each book. Returns the stack and the ALT account's own backend view.
fn two_accounts_each_with_a_resting_order(core: CoreConfig) -> (Stack, VenueBackendGateway) {
    let s = Stack::start(core);
    let alt = added_account();
    let fresh = s.backend.refreshed(hop_rig::accounts_with(&alt), HashSet::new());
    let (events, source) = hop_rig::live_lane();
    let bind = fresh
        .start_adapter(hop_rig::start_query_for(&alt, ADDED_KEY), &events, None)
        .expect("the second account starts over the hop");
    s.rig.add_account(bind.client, ADDED_KEY);
    s.rig.forward(source);
    assert!(s.rig.wait_engines(2, WAIT), "the second engine joined");

    let mut default_order = order("d1", 100.0);
    default_order.account = Some(AccountLabel::Default);
    let mut added_order = order("a1", 100.0);
    added_order.account = Some(alt);
    s.rig.submit(default_order);
    s.rig.submit(added_order);
    accepted(&s, "d1");
    accepted(&s, "a1");
    (s, fresh)
}

/// **A stop cancels ONLY the stopped account's orders at the venue, closes ONLY its lease, and trips no
/// dead-man.** Over the real hop: the stopped account's resting order is cancelled at the exchange and
/// ends `Canceled` in the core; the other account's order still rests and is untouched; the closed
/// lease is free for a rival client to claim (it was held before); a late order to the stopped account
/// ends in exactly ONE terminal reject and never reaches the exchange; and the lease closing on
/// purpose is not a link loss: after the dead-man's grace there is no HALT and no halted core.
#[test]
fn a_stop_cancels_only_its_orders_closes_only_its_lease_and_trips_no_dead_man() {
    let (s, _fresh) = two_accounts_each_with_a_resting_order(deadman_core());
    let alt = added_account();

    let rival = VenueBackendGateway::connect(
        s.hop.link(),
        hop_rig::accounts_with(&alt),
        "vike-tradehub-rival".to_string(),
        Duration::from_secs(5),
    )
    .with_timings(fast_trade_timings());
    let (rival_events, rival_source) = hop_rig::live_lane();
    rival_source.discard();
    assert!(
        rival
            .start_adapter(hop_rig::start_query_for(&alt, ADDED_KEY), &rival_events, None)
            .is_err(),
        "before the stop the second account's lease is held"
    );

    s.rig.core().event_sender().stop_account_engine(stop_of_added()).expect("the core takes it");

    assert!(s.rig.wait_status("a1", OrderStatus::Canceled, WAIT), "{:?}", s.rig.orders());
    assert!(!s.world().resting().contains("a1"), "the stopped account's order left the exchange");
    assert!(s.world().resting().contains("d1"), "the other account's order still rests");
    assert_eq!(s.rig.status("d1"), Some(OrderStatus::Accepted), "and is untouched in the core");

    // Phase two, once the cancels are answered (the account watcher waits for exactly this): the lease closes.
    s.rig
        .core()
        .event_sender()
        .detach_account_engine(vike_execution::testing::account_key(ADDED_KEY))
        .expect("the core takes the detach");
    assert!(
        wait_until(WAIT, || {
            rival
                .start_adapter(hop_rig::start_query_for(&alt, ADDED_KEY), &rival_events, None)
                .is_ok()
        }),
        "the stopped account's lease was released: a rival client can claim it"
    );

    let mut late = order("late", 100.0);
    late.account = Some(alt);
    s.rig.submit(late);
    assert!(
        s.rig.wait_status("late", OrderStatus::Rejected, WAIT),
        "a late order to the stopped account ends terminal: {:?}",
        s.rig.orders()
    );
    assert!(!s.world().resting().contains("late"), "and never reached the exchange");

    std::thread::sleep(Duration::from_millis(2_600));
    assert!(!halted(&s), "a lease closed on purpose is not a link loss: no halt for the venue");
    assert_eq!(s.rig.status("d1"), Some(OrderStatus::Accepted), "still untouched after the grace");
}

/// **An account started again right after its stop converges, with no restart and no change of the rows**
/// (decision 0169, slice S3): the stop begins the old lease's close and the first start can meet it still
/// closing. Whatever the first answer is, every refusal on the way is that ONE account NOT RUNNING
/// (`adapter failed`) or the gatewayhub being away, never a panic, and asking again (the account watcher's
/// backoff, `account_follow.rs`) ends in a started adapter inside the grace the watcher retries for.
#[test]
fn an_account_started_again_right_after_its_stop_converges_when_asked_again() {
    let (s, _fresh) = two_accounts_each_with_a_resting_order(plain_core());
    let alt = added_account();
    s.rig.core().event_sender().stop_account_engine(stop_of_added()).expect("the core takes it");
    assert!(s.rig.wait_status("a1", OrderStatus::Canceled, WAIT), "{:?}", s.rig.orders());
    s.rig
        .core()
        .event_sender()
        .detach_account_engine(vike_execution::testing::account_key(ADDED_KEY))
        .expect("the core takes it");

    let (events, source) = hop_rig::live_lane();
    source.discard();
    let mut refusals = Vec::new();
    let started = wait_until(vike_tradehub::account_follow::LEASE_CLOSE_GRACE, || {
        let fresh = s.backend.refreshed(hop_rig::accounts_with(&alt), HashSet::new());
        match fresh.start_adapter(hop_rig::start_query_for(&alt, ADDED_KEY), &events, None) {
            Ok(_bind) => true,
            Err(refusal) => {
                refusals.push(refusal);
                std::thread::sleep(Duration::from_millis(100));
                false
            }
        }
    });
    assert!(
        started,
        "asked again, the account starts again; the refusals on the way: {refusals:?}"
    );
    assert!(
        refusals.iter().all(|r| matches!(
            r,
            VenueBackendError::NotRunning(ArmingBlock::AdapterFailed)
                | VenueBackendError::Unavailable(_)
        )),
        "a refusal on the way is one account's, in a word the watcher retries: {refusals:?}"
    );
}
