//! White-box tests of [`fold_order_client_id_mounts`] — the pure order client id -> mount-id fold behind attribution
//! durability (gap D). The end-to-end restore is gated in `crates/vike-core/tests/wiring/mount_attribute_durability.rs`;
//! these pin the per-record pairing rule (open / pair / close) in isolation.

use super::fold_tests::cmd;
use super::*;
use vike_model::{MountId, OrderClientId};

fn req(order_client_id: &str) -> OrderRequest {
    OrderRequest {
        venue: vike_model::Venue::Sim,
        ..vike_execution::testing::resting_limit(order_client_id)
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

/// The pairing rule: each `StrategySubmit` OPENS ownership and every `MintedSubmit` that follows
/// it (a bracket mints three) belongs to that mount — until a non-strategy write closes it.
#[test]
fn minted_submits_pair_with_the_open_strategy_submit() {
    let recs = vec![
        strategy_submit(1, "maker-a", ""),
        minted(2, "c1"),
        strategy_submit(3, "maker-b", ""),
        minted(4, "c2"),
        minted(5, "c3"), // a bracket's second leg — same owner
    ];
    assert_eq!(
        fold_order_client_id_mounts(&recs, &vike_model::test_support::table()),
        vec![
            (OrderClientId::new("c1"), MountId::new("maker-a")),
            (OrderClientId::new("c2"), MountId::new("maker-b")),
            (OrderClientId::new("c3"), MountId::new("maker-b")),
        ]
    );
}

/// A NON-strategy write closes ownership, so an operator command's minted order client id — and a
/// runtime-decided liquidation's — stay UNATTRIBUTED rather than being credited to whichever
/// mount happened to submit last.
#[test]
fn a_non_strategy_write_closes_ownership() {
    let recs = vec![
        strategy_submit(1, "maker-a", ""),
        minted(2, "c1"),
        cmd(3, vike_model::OrderIntent::Submit(Box::new(req("")))),
        minted(4, "operator-order-client-id"),
        JournalRecord::MarginCallLiquidate {
            sequence: 5,
            now_ms: 5,
            request: req(""),
            mount_id: None,  // the ACCOUNT-wide margin-call sweep — owned by no mount
            route_key: None, // one account of this venue, so the venue id IS the route key
        },
        minted(6, "liquidation-order-client-id"),
    ];
    assert_eq!(
        fold_order_client_id_mounts(&recs, &vike_model::test_support::table()),
        vec![(OrderClientId::new("c1"), MountId::new("maker-a"))],
        "only the mount-minted order is attributed"
    );
}

/// **THE v14 ARM.** A `MarginCallLiquidate` that NAMES a mount — the per-mount budget latch's
/// flatten — OPENS ownership like a `StrategySubmit`, so the order client id `apply_intent` mints for it
/// restores into THAT mount's ledger.
///
/// Without the id (every pre-v14 frame, and the account-wide sweep above) the flatten's order client id came
/// back unattributed and its fill landed in the RESIDUAL row — under-reporting the exact realized
/// loss the budget latch exists to bound.
#[test]
fn an_owned_margin_call_liquidate_attributes_its_flatten_to_that_mount() {
    let recs = vec![
        strategy_submit(1, "maker-a", ""),
        minted(2, "c1"), // the mount's own resting order
        JournalRecord::MarginCallLiquidate {
            sequence: 3,
            now_ms: 3,
            request: req(""),
            mount_id: Some("maker-a".into()), // the BUDGET LATCH's flatten
            route_key: None, // one account of this venue, so the venue id IS the route key
        },
        minted(4, "flatten-order-client-id"),
    ];
    assert_eq!(
        fold_order_client_id_mounts(&recs, &vike_model::test_support::table()),
        vec![
            (OrderClientId::new("c1"), MountId::new("maker-a")),
            (OrderClientId::new("flatten-order-client-id"), MountId::new("maker-a")),
        ],
        "the latch's flatten belongs to the mount whose budget breach released it"
    );
}

/// A client-SUPPLIED order client id writes no `MintedSubmit` (it skips the mint), so the intent itself is
/// the only place its origin exists.
#[test]
fn a_client_supplied_order_client_id_maps_from_the_intent() {
    let recs = vec![strategy_submit(1, "maker-a", "given-order-client-id")];
    assert_eq!(
        fold_order_client_id_mounts(&recs, &vike_model::test_support::table()),
        vec![(OrderClientId::new("given-order-client-id"), MountId::new("maker-a"))]
    );
}

fn armed(seq: u64, arm_id: &str) -> JournalRecord {
    JournalRecord::OrderEmulationArmed {
        sequence: seq,
        now_ms: seq as i64,
        arm_id: vike_model::test_support::key(arm_id),
        resolved: crate::OrderEmulationRecord {
            venue: vike_model::Venue::Sim,
            symbol: "BTCUSDT".into(),
            side: -1,
            qty: 1.0,
            price: Some(90.0),
            trail: None,
            extreme: None,
            trigger_by: None,
            reduce_only: false,
            kind_terms: None,
            order_client_id: None,
        },
    }
}

fn fired(seq: u64, arm_id: &str) -> JournalRecord {
    JournalRecord::OrderEmulationFire {
        sequence: seq,
        now_ms: seq as i64,
        arm_id: vike_model::test_support::key(arm_id),
        trigger_price: 90.0,
        request: req(""),
        route_key: None,
    }
}

/// **A FIRED STOP BELONGS TO THE MOUNT THAT ARMED IT.** A `OrderEmulationArmed` journaled while a
/// mount's `StrategySubmit` is open records that arm's owner; the later `OrderEmulationFire` REOPENS
/// ownership with THAT owner (not the mount that happened to submit last), so the `MintedSubmit` the
/// release writes restores into the arming mount's ledger. Before, the fire closed ownership and
/// the restored fill landed in the residual row.
#[test]
fn a_fired_conditional_reopens_ownership_with_the_mount_that_armed_it() {
    let recs = vec![
        strategy_submit(1, "maker-a", ""), // the ArmConditional intent of mount A
        armed(2, "arm-1"),
        strategy_submit(3, "maker-b", ""), // another mount submits in between
        minted(4, "c-b"),
        fired(5, "arm-1"),
        minted(6, "fired-order-client-id"),
    ];
    assert_eq!(
        fold_order_client_id_mounts(&recs, &vike_model::test_support::table()),
        vec![
            (OrderClientId::new("c-b"), MountId::new("maker-b")),
            (OrderClientId::new("fired-order-client-id"), MountId::new("maker-a")),
        ],
        "the fire is credited to the ARMING mount, not to the last submitter"
    );
}

/// **A stop larger than its position fires as two records of one arm** (`CoreThread::submit_fired`), and both orders are
/// the arming mount's, as they are live. The arm has left the owner's table by the second; another arm's fire is not it.
#[test]
fn both_records_of_a_stop_larger_than_its_position_belong_to_the_mount_that_armed_it() {
    let recs = vec![
        strategy_submit(1, "maker-a", ""),
        armed(2, "arm-1"),
        fired(3, "arm-1"),
        minted(4, "the-close"),
        fired(5, "arm-1"),
        minted(6, "the-rest"),
        fired(7, "nobodys-arm"),
        minted(8, "unowned"),
    ];
    assert_eq!(
        fold_order_client_id_mounts(&recs, &vike_model::test_support::table()),
        vec![
            (OrderClientId::new("the-close"), MountId::new("maker-a")),
            (OrderClientId::new("the-rest"), MountId::new("maker-a")),
        ]
    );
}

/// **A MOUNT'S CORE-HELD REDUCE-ONLY STOP IS OWNED THE SAME WAY** (`LiveBrokerState::submit_stop_reduce` on a venue
/// whose row refuses a reduce-only stop). The record is a `StrategySubmit` carrying a `Submit` of a stop-kind
/// reduce-only order (not an `ArmConditional`), then a `OrderEmulationArmed` and NO `MintedSubmit` (the core held
/// it, nothing was minted): the arm is the mount's all the same, and its fire is credited to it.
#[test]
fn a_mounts_core_held_reduce_only_stop_submit_owns_its_arm_and_its_fire() {
    let stop = OrderRequest {
        side: -1,
        order_type: vike_model::OrderType::Stop,
        price: None,
        trigger_price: Some(95.0),
        reduce_only: true,
        ..req("")
    };
    // JournalRecord is not `Clone`: build the same record per run.
    let submit = || JournalRecord::StrategySubmit {
        sequence: 1,
        now_ms: 1,
        mount_id: "guard".into(),
        intent: vike_model::OrderIntent::Submit(Box::new(stop.clone())),
        route_key: None,
    };

    let resting = vec![submit(), armed(2, "arm-1")];
    let (order_client_ids, owners) =
        fold_order_client_id_origins(&resting, &vike_model::test_support::table());
    assert!(order_client_ids.is_empty(), "nothing was minted: {order_client_ids:?}");
    assert_eq!(
        owners.get(&vike_model::test_support::key("arm-1")).map(|m| m.name()),
        Some("guard"),
        "the arm is the mount's"
    );

    let fired_run =
        vec![submit(), armed(2, "arm-1"), fired(3, "arm-1"), minted(4, "close-order-client-id")];
    assert_eq!(
        fold_order_client_id_mounts(&fired_run, &vike_model::test_support::table()),
        vec![(OrderClientId::new("close-order-client-id"), MountId::new("guard"))],
        "the fire's market is the mount's order"
    );
}

/// An OPERATOR-armed conditional (its arm sits under a `Command`, which closed ownership) stays
/// unattributed when it fires, and so does a fire whose arm was disarmed or never seen (its
/// `OrderEmulationArmed` sat in a pruned segment): the fold never guesses an owner.
#[test]
fn an_operator_armed_conditional_fires_unattributed() {
    let recs = vec![
        strategy_submit(1, "maker-a", ""),
        minted(2, "c-a"),
        cmd(3, vike_model::OrderIntent::Submit(Box::new(req("")))), // the operator arms
        armed(4, "arm-op"),
        fired(5, "arm-op"),
        minted(6, "operator-fired"),
        strategy_submit(7, "maker-a", ""),
        armed(8, "arm-2"),
        JournalRecord::OrderEmulationDisarmed {
            sequence: 9,
            now_ms: 9,
            arm_id: vike_model::test_support::key("arm-2"),
        },
        fired(10, "arm-2"), // a fire after its own disarm names no live owner
        minted(11, "ghost-fired"),
        fired(12, "arm-pruned"), // its OrderEmulationArmed was in a pruned segment: not in view
        minted(13, "pruned-fired"),
    ];
    assert_eq!(
        fold_order_client_id_mounts(&recs, &vike_model::test_support::table()),
        vec![(OrderClientId::new("c-a"), MountId::new("maker-a"))],
        "only the mount-minted order is attributed"
    );
}

/// The arm owners `fold_order_client_id_origins` hands the boot restore: an arm journaled under a mount's open
/// `StrategySubmit` is that mount's until it fires or is disarmed; an operator's arm is nobody's.
#[test]
fn the_arm_owners_are_the_arms_a_mount_still_holds() {
    let recs = vec![
        strategy_submit(1, "maker-a", ""),
        armed(2, "arm-a"),
        armed(3, "arm-gone"),
        JournalRecord::OrderEmulationDisarmed {
            sequence: 4,
            now_ms: 4,
            arm_id: vike_model::test_support::key("arm-gone"),
        },
        cmd(5, vike_model::OrderIntent::Submit(Box::new(req("")))),
        armed(6, "arm-op"),
    ];
    let (_, arm_owners) = fold_order_client_id_origins(&recs, &vike_model::test_support::table());
    assert_eq!(
        arm_owners.get(&vike_model::test_support::key("arm-a")).map(|m| m.name()),
        Some("maker-a")
    );
    assert!(!arm_owners.contains_key(&vike_model::test_support::key("arm-gone")), "disarmed");
    assert!(
        !arm_owners.contains_key(&vike_model::test_support::key("arm-op")),
        "the operator's arm has no owner"
    );
}
