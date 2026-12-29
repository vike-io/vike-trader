//! White-box tests of `boot.rs`'s `resting_orders` (decision 0127): the journal contributes only RESTING orders as
//! ownership candidates, not every order client id a mount ever minted; and the operator's resting stop or limit no
//! mount minted. The folds it reads are vike-journal's (`crates/vike-journal/src/fold.rs`), whose own tests sit there.

use super::boot::resting_orders;
use super::*;
use std::collections::BTreeMap;
use vike_journal::fold::{fold_order_client_id_origins, tail_facts};
use vike_model::Venue;
use vike_order_sessions::OrderSessions;

use vike_model::MountId;
use vike_model::orders::client_id::OrderIdKey;
use vike_order_sessions::test_support::key;

fn req(order_client_id: &str) -> OrderRequest {
    OrderRequest {
        venue: vike_model::Venue::Sim,
        ..vike_execution::testing::resting_limit(vike_order_sessions::test_support::key(
            order_client_id,
        ))
    }
}

fn strategy_submit(seq: u64, mount_id: &str, order_client_id: &str) -> JournalRecord {
    JournalRecord::StrategySubmit {
        sequence: seq,
        now_ms: seq as i64,
        mount_id: mount_id.into(),
        // the runtime always journals the resolved intent with an EMPTY order client id (the mint happens
        // inside `apply_intent`, after this record) unless the caller supplied one
        intent: vike_model::OrderIntent::Submit(Box::new(req(order_client_id))),
        route_key: None,
    }
}

fn minted(seq: u64, order_client_id: &str) -> JournalRecord {
    JournalRecord::MintedSubmit {
        sequence: seq,
        now_ms: seq as i64,
        request: req(order_client_id),
        route_key: None,
        replaces: None,
    }
}

fn cmd(seq: u64, intent: vike_model::OrderIntent) -> JournalRecord {
    JournalRecord::Command {
        sequence: seq,
        now_ms: seq as i64,
        message: Ingest::Command(vike_execution::Command::Order(intent)),
    }
}

/// A `sim`/`BTCUSDT` engine snapshot (routed as `route_key`) whose registry holds `orders`.
fn engine_snap(
    route_key: &str,
    orders: &[(&str, vike_model::OrderStatus)],
) -> vike_execution::EngineSnapshot {
    let mut e = vike_execution::Engine::new(
        vike_execution::Account::new(1.0, Venue::Sim, None, vike_execution::BalanceMode::Delta),
        vike_risk::RiskGate::new(vike_model::RiskLimits::new()),
        vike_execution::testing::RecordingClient::<OrderSessions>::default(),
        Venue::Sim,
        "BTCUSDT",
    );
    e.share_sessions(vike_order_sessions::test_support::table());
    e.route_key = vike_execution::testing::account_key(route_key);
    for (order_client_id, status) in orders {
        let mut order = vike_model::OrderRecord::new(req(order_client_id));
        order.status = *status;
        e.registry.insert(vike_order_sessions::test_support::key(order_client_id), order);
    }
    e.snapshot_state()
}

/// `order_client_ids`, each owned by mount `m`.
fn owned_by_m(order_client_ids: &[&str]) -> BTreeMap<OrderIdKey, MountId> {
    order_client_ids.iter().map(|c| (key(c), MountId::new("m"))).collect()
}

fn order_client_ids_of(orders: &[super::OrderOwnerCandidate]) -> Vec<vike_model::OrderClientId> {
    orders.iter().map(|o| vike_order_sessions::test_support::name(o.order_client_id)).collect()
}

/// A journaled venue event ending `order_client_id`.
fn canceled(seq: u64, order_client_id: &str) -> JournalRecord {
    JournalRecord::Command {
        sequence: seq,
        now_ms: seq as i64,
        message: Ingest::Event(vike_model::events::Event::OrderCanceled(
            vike_model::events::OrderCanceled {
                order_client_id: key(order_client_id),
                timestamp: seq as i64,
                error: None,
                cause: vike_model::events::CancelCause::Venue,
                filled_qty: None,
            },
        )),
    }
}

#[test]
fn resting_order_client_id_mounts_drops_filled_canceled_rejected_expired_and_denied_orders() {
    use vike_model::OrderStatus as S;
    let snap = engine_snap(
        "sim",
        &[
            ("open", S::Accepted),
            ("unacked", S::Submitted),
            ("filled", S::Filled),
            ("canceled", S::Canceled),
            ("rejected", S::Rejected),
            ("expired", S::Expired),
            ("denied", S::Denied),
            ("local", S::Emulated),
        ],
    );
    let owners = owned_by_m(&[
        "open", "unacked", "filled", "canceled", "rejected", "expired", "denied", "local",
    ]);
    let orders = resting_orders(
        std::slice::from_ref(&snap),
        None,
        &[],
        &owners,
        &vike_order_sessions::test_support::table(),
    );
    assert_eq!(order_client_ids_of(&orders), vec!["open", "unacked"], "only what may still rest");
    let open = &orders[0];
    assert_eq!(open.mount_id.name(), "m");
    assert_eq!(open.venue, Some(vike_model::Venue::Sim));
    assert_eq!(open.symbol, Some(vike_marketdata::Symbol::new("BTCUSDT")));
    assert_eq!(open.account, None, "the default account has no label");
    assert_eq!(open.price, Some(100.0), "its limit price, for the adoption");

    // The snap-only reading: the tail ended `open` and minted `fresh`.
    let tail = vec![canceled(10, "open"), minted(11, "fresh")];
    let facts = tail_facts(&tail);
    let mut owners = owners;
    owners.insert(key("fresh"), "m".into());
    let orders = resting_orders(
        std::slice::from_ref(&snap),
        Some(&facts),
        &[],
        &owners,
        &vike_order_sessions::test_support::table(),
    );
    assert_eq!(order_client_ids_of(&orders), vec!["unacked", "fresh"], "ended out, minted in");
}

#[test]
fn resting_order_client_id_mounts_keeps_a_held_exit_that_is_not_at_the_venue() {
    use vike_model::OrderStatus as S;
    let snap = engine_snap("sim#ALT", &[("entry", S::Accepted)]);
    let held = vike_journal::JournalSnapshotContingency {
        order_client_id: key("exit"),
        parent: Some(key("entry")),
        linked: Vec::new(),
        active: false,
        held_request: Some(req("exit")),
        contingency_type: None,
    };
    let owners = owned_by_m(&["entry", "exit"]);
    let orders = resting_orders(
        std::slice::from_ref(&snap),
        None,
        std::slice::from_ref(&held),
        &owners,
        &vike_order_sessions::test_support::table(),
    );
    assert_eq!(
        order_client_ids_of(&orders),
        vec!["entry", "exit"],
        "the held exit is a candidate too"
    );
    assert_eq!(
        orders[0].account.and_then(|a| a.text()),
        Some("ALT"),
        "the labelled engine's account"
    );
    assert_eq!(
        orders[1].account.and_then(|a| a.text()),
        Some("ALT"),
        "the exit takes its parent's account"
    );

    // Its parent ended in the tail: the exit was released (or cascaded away), not held.
    let tail = vec![canceled(10, "entry")];
    let facts = tail_facts(&tail);
    let orders = resting_orders(
        std::slice::from_ref(&snap),
        Some(&facts),
        &[held],
        &owners,
        &vike_order_sessions::test_support::table(),
    );
    assert!(orders.is_empty(), "{orders:?}");
}

#[test]
fn resting_order_client_id_mounts_keeps_an_order_minted_before_the_base_snap_that_still_rests() {
    use vike_model::OrderStatus as S;
    let snap = engine_snap("sim", &[("old-1", S::Accepted), ("operator", S::Accepted)]);
    let recs = vec![
        strategy_submit(1, "maker-a", ""),
        minted(2, "old-1"),
        cmd(3, vike_model::OrderIntent::Submit(Box::new(req("")))),
        minted(4, "operator"),
        JournalRecord::Snapshot {
            sequence: 5,
            now_ms: 5,
            engines: vec![snap.clone()],
            order_client_id_session: "s".into(),
            order_client_id_sequence: 2,
            arm_sequence: Some(0),
            order_emulation_arms: Vec::new(),
            contingencies: Vec::new(),
            mount_attribution: Vec::new(),
            gateway_cursors: Vec::new(),
            held_releases: Vec::new(),
            recent_order_client_ids: Vec::new(),
            emulated: Vec::new(),
            closed_trades: Vec::new(),
            awaiting_engines: Vec::new(),
            order_client_id_mounts: Vec::new(),
            order_client_id_past_sessions: Vec::new(),
            rebalances: Vec::new(),
            mount_pnl_peaks: Vec::new(),
            takes: Vec::new(),
            modifies: Vec::new(),
            hash: 0,
        },
    ];
    let owners: BTreeMap<OrderIdKey, MountId> =
        fold_order_client_id_origins(&recs).0.into_iter().collect();
    let orders = resting_orders(
        std::slice::from_ref(&snap),
        None,
        &[],
        &owners,
        &vike_order_sessions::test_support::table(),
    );
    assert_eq!(
        order_client_ids_of(&orders),
        vec!["old-1"],
        "the operator's order has no mount to go to"
    );
    assert_eq!(orders[0].mount_id.name(), "maker-a");
}

// ---------------------------------------------------------------------------------------------
// The protective stops (restart-safe stops): what a candidate carries that a venue report does not,
// and the operator's stop no mount minted.
// ---------------------------------------------------------------------------------------------

use vike_model::{AccountTier, OrderStatus, OrderType};

/// A snapshot of an engine that STATES `tier` (`None`: nobody told it) holding one order `order_client_id`.
fn stop_snap(
    tier: Option<AccountTier>,
    order_type: OrderType,
    reduce_only: bool,
    status: OrderStatus,
) -> vike_execution::EngineSnapshot {
    let mut e = vike_execution::Engine::new(
        vike_execution::Account::new(1.0, Venue::Sim, None, vike_execution::BalanceMode::Delta),
        vike_risk::RiskGate::new(vike_model::RiskLimits::new()),
        vike_execution::testing::RecordingClient::<OrderSessions>::default(),
        Venue::Sim,
        "BTCUSDT",
    );
    e.share_sessions(vike_order_sessions::test_support::table());
    if let Some(tier) = tier {
        e.set_tier(tier);
    }
    let mut order = vike_model::OrderRecord::new(OrderRequest {
        side: -1,
        order_type,
        reduce_only,
        trigger_price: Some(90.0),
        ..req("stop-1")
    });
    order.status = status;
    e.registry.insert(key("stop-1"), order);
    e.snapshot_state()
}

/// **A candidate carries the terms a venue report lacks**: the `reduce_only` flag and the trigger
/// price of a mount's stop, so the adopted order is still a reduce-only stop at its level; and the
/// kind and the tier of the engine's snapshot ride along.
#[test]
fn a_mount_owned_stop_carries_its_reduce_only_flag_and_trigger_price() {
    let snap = stop_snap(Some(AccountTier::Demo), OrderType::Stop, true, OrderStatus::Accepted);
    let orders = resting_orders(
        std::slice::from_ref(&snap),
        None,
        &[],
        &owned_by_m(&["stop-1"]),
        &vike_order_sessions::test_support::table(),
    );
    assert_eq!(order_client_ids_of(&orders), vec!["stop-1"]);
    assert_eq!(orders[0].mount_id.name(), "m", "its mount, not the pseudo owner");
    assert!(orders[0].reduce_only);
    assert_eq!(orders[0].trigger_price, Some(90.0));
    assert_eq!(orders[0].order_type, Some(OrderType::Stop));
    assert_eq!(orders[0].tier, Some(AccountTier::Demo), "the snapshot's tier, in memory");
}

/// **An operator's resting protective stop becomes a candidate** under the reserved pseudo mount,
/// so the pass adopts it silently instead of leaving it an `UnknownOrder` — and only that shape, on
/// an engine that rests something at a venue.
#[test]
fn an_operators_protective_stop_is_filed_under_the_pseudo_mount_and_nothing_else_is() {
    let demo = Some(AccountTier::Demo);
    let operator = BTreeMap::new();
    let stop = stop_snap(demo, OrderType::Stop, true, OrderStatus::Accepted);
    let orders = resting_orders(
        std::slice::from_ref(&stop),
        None,
        &[],
        &operator,
        &vike_order_sessions::test_support::table(),
    );
    assert_eq!(order_client_ids_of(&orders), vec!["stop-1"]);
    assert_eq!(orders[0].mount_id, MountId::PROTECTIVE_STOP);
    assert_eq!((orders[0].reduce_only, orders[0].trigger_price), (true, Some(90.0)));
    assert_eq!(orders[0].venue, Some(vike_model::Venue::Sim));

    let stop_limit = stop_snap(demo, OrderType::StopLimit, true, OrderStatus::PartiallyFilled);
    assert_eq!(
        order_client_ids_of(&resting_orders(
            std::slice::from_ref(&stop_limit),
            None,
            &[],
            &operator,
            &vike_order_sessions::test_support::table()
        )),
        vec!["stop-1"],
        "a stop-limit and a partly filled stop are the same shape"
    );

    type Case = (&'static str, Option<AccountTier>, OrderType, bool, OrderStatus);
    // (a resting limit is a candidate of its own: the next test)
    #[rustfmt::skip]
    const NOT_PROTECTIVE: [Case; 7] = [
        ("not reduce-only: it can OPEN a position", Some(AccountTier::Demo), OrderType::Stop, false, OrderStatus::Accepted),
        ("a take-profit is not protection", Some(AccountTier::Demo), OrderType::TakeProfit, true, OrderStatus::Accepted),
        ("not acknowledged: its rest cannot be claimed", Some(AccountTier::Demo), OrderType::Stop, true, OrderStatus::Submitted),
        ("being cancelled", Some(AccountTier::Demo), OrderType::Stop, true, OrderStatus::PendingCancel),
        ("already over", Some(AccountTier::Demo), OrderType::Stop, true, OrderStatus::Canceled),
        ("a paper book's orders come back through its registry", Some(AccountTier::Paper), OrderType::Stop, true, OrderStatus::Accepted),
        ("an engine that states no tier is an old or paper one", None, OrderType::Stop, true, OrderStatus::Accepted),
    ];
    for (why, tier, order_type, reduce_only, status) in NOT_PROTECTIVE {
        let snap = stop_snap(tier, order_type, reduce_only, status);
        let orders = resting_orders(
            std::slice::from_ref(&snap),
            None,
            &[],
            &operator,
            &vike_order_sessions::test_support::table(),
        );
        assert!(orders.is_empty(), "{why}: {orders:?}");
    }
}

/// **An operator's resting LIMIT becomes a candidate too** (the control door's order, the CI box
/// 2026-11-01: four such limits came back from a clean restart as `UnknownOrder`, because only a
/// mount's order client id or a protective stop was a candidate): under the pseudo mount, with its price, on an
/// engine that rests something at a venue, reduce-only or not; and only while it rests.
#[test]
fn an_operators_resting_limit_is_filed_under_the_pseudo_mount() {
    let demo = Some(AccountTier::Demo);
    let operator = BTreeMap::new();
    for (why, reduce_only, status) in [
        ("a plain resting limit", false, OrderStatus::Accepted),
        ("a reduce-only limit", true, OrderStatus::Accepted),
        ("a partly filled limit", false, OrderStatus::PartiallyFilled),
    ] {
        let snap = stop_snap(demo, OrderType::Limit, reduce_only, status);
        let orders = resting_orders(
            std::slice::from_ref(&snap),
            None,
            &[],
            &operator,
            &vike_order_sessions::test_support::table(),
        );
        assert_eq!(order_client_ids_of(&orders), vec!["stop-1"], "{why}");
        assert_eq!(orders[0].mount_id, MountId::PROTECTIVE_STOP, "{why}");
        assert_eq!(orders[0].price, Some(100.0), "{why}: the journal's price rides along");
        assert_eq!(orders[0].order_type, Some(OrderType::Limit), "{why}");
        assert_eq!(orders[0].tier, demo, "{why}");
    }

    type Case = (&'static str, Option<AccountTier>, OrderType, OrderStatus);
    #[rustfmt::skip]
    const NOT_FILED: [Case; 6] = [
        ("not acknowledged: its rest cannot be claimed", Some(AccountTier::Demo), OrderType::Limit, OrderStatus::Submitted),
        ("being cancelled", Some(AccountTier::Demo), OrderType::Limit, OrderStatus::PendingCancel),
        ("already over", Some(AccountTier::Demo), OrderType::Limit, OrderStatus::Filled),
        ("a market order does not rest", Some(AccountTier::Demo), OrderType::Market, OrderStatus::Accepted),
        ("a paper book's orders come back through its registry", Some(AccountTier::Paper), OrderType::Limit, OrderStatus::Accepted),
        ("an engine that states no tier is an old or paper one", None, OrderType::Limit, OrderStatus::Accepted),
    ];
    for (why, tier, order_type, status) in NOT_FILED {
        let snap = stop_snap(tier, order_type, false, status);
        let orders = resting_orders(
            std::slice::from_ref(&snap),
            None,
            &[],
            &operator,
            &vike_order_sessions::test_support::table(),
        );
        assert!(orders.is_empty(), "{why}: {orders:?}");
    }
}

/// The pseudo owner can never be a real mount: a mount id is alphanumerics and `_`
/// (`mount_id_with` sanitizes everything else), and the reserved id is neither.
#[test]
fn the_pseudo_mount_cannot_collide_with_a_real_mount_id() {
    let reserved = MountId::PROTECTIVE_STOP.name();
    assert!(reserved.chars().any(|c| !(c.is_alphanumeric() || c == '_')));
    let spelled = vike_model::mount_id_with(Some(reserved), "sim", "BTCUSDT", "1m");
    assert_ne!(spelled, reserved, "a controller id of that spelling is sanitized away");
}

/// **A lifetime nothing remembered stays unknown across the next restart.** An order rebuilt from a venue report rests
/// in the registry as the type's default `GTC`, and the next `Snapshot` holds that: the candidate must say it does not
/// know, or the next boot would call the default the order's own. An order placed through the engine states its own.
#[test]
fn a_candidate_states_the_lifetime_of_an_order_only_when_the_registry_knows_it() {
    use vike_execution::testing::{RecordingClient, engine_on};
    use vike_model::{OrderRecord, OrderRequest, OrderStatus, OrderStatusReport, TimeInForce};

    let mut e = engine_on(Venue::Sim, "BTCUSDT", RecordingClient::<OrderSessions>::default());
    e.reregister_orders(&[OrderStatusReport {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        venue_order_id: "v-1".into(),
        order_client_id: Some(key("rebuilt")),
        side: 1,
        order_type: vike_model::OrderType::Limit,
        qty: 1.0,
        filled_qty: 0.0,
        average_price: 0.0,
        status: OrderStatus::Accepted,
        timestamp: 5,
        price: None,
        trigger_price: None,
        trail: None,
        trail_percent: None,
    }]);
    let placed = OrderRequest {
        order_client_id: key("placed"),
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(100.0),
        time_in_force: TimeInForce::Gtd,
        gtd_expiry: Some(4_102_444_800_000),
        ..Default::default()
    };
    let mut resting = OrderRecord::new(placed);
    resting.status = OrderStatus::Accepted;
    resting.created_ms = Some(1);
    e.registry.insert(key("placed"), resting);
    // The same rebuild, as the previous release's `Snapshot` holds it: that release has no flag to state. Filed under
    // its own id, as the registry files every order.
    let mut old = (*e.registry[&key("rebuilt")]).clone();
    old.lifetime_unknown = false;
    old.request.order_client_id = key("old-rebuilt");
    e.registry.insert(key("old-rebuilt"), old);

    let owners = owned_by_m(&["rebuilt", "old-rebuilt", "placed"]);
    let candidates = resting_orders(
        &[e.snapshot_state()],
        None,
        &[],
        &owners,
        &vike_order_sessions::test_support::table(),
    );
    let of = |order_client_id: &str| {
        candidates.iter().find(|o| o.order_client_id == key(order_client_id)).expect("a candidate")
    };
    assert_eq!(of("rebuilt").time_in_force, None, "the registry's GTC is no knowledge");
    assert_eq!(of("old-rebuilt").time_in_force, None, "with no flag either");
    assert_eq!(of("placed").time_in_force, Some(TimeInForce::Gtd));
    assert_eq!(of("placed").gtd_expiry, Some(4_102_444_800_000));
}
