//! The CROSS-MACHINE half of the duplicate-instance interlock, at the reconcile seam.
//!
//! `crates/vike-journal/src/lock.rs` refuses a second writer on one journal directory, but a file
//! lock is a fact about ONE filesystem: two containers with separate volumes each take their own
//! lock, and if they carry the same venue API key they trade one account.
//! `vike_model::OrderClientIdOrigin` makes the other one RECOGNISABLE by putting an origin claim inside
//! the order client id; these tests hold reconcile to reading it:
//!
//! - a fill carrying ANOTHER instance's origin does not fold under EVERY policy, `hybrid` included
//!   (an order-client-id-linked `MissingFill` is one of its only two folding kinds): without the claim a
//!   sibling's fill is indistinguishable from our own late one, and `hybrid` books it into local
//!   position and realized PnL at the sibling's price;
//! - an instance with NO origin configured behaves exactly as before the feature, asserted on the
//!   real `resolve` output;
//! - the classification is one-way (it can only HOLD), so a mis-read costs an operator an alert,
//!   never a suppressed correction;
//! - the held alert SAYS which instance placed the order, because "UnknownOrder" and "another
//!   deployment of yours is on this account" call for different operator actions.

use vike_execution::recon::{
    ReconcileDivergence, ReconcileMode, ReconcilePolicy, mode_applies, mode_applies_divergence,
    resolve,
};
use vike_model::OrderClientIdOrigin;
use vike_model::events::{LiquiditySide, PositionSide, TradeId};
use vike_model::{FillReport, MarginMode, OrderStatusReport, PositionStatusReport};
use vike_model::{ReconcileDivergenceKind, ReconcileDivergenceOrigin};
use vike_order_sessions::test_support::key;

/// This instance.
fn ours() -> OrderClientIdOrigin {
    OrderClientIdOrigin::parse("ap1").unwrap()
}

/// An order client id minted by THIS instance, and one minted by a sibling deployment sharing the account.
const OUR_ORDER_CLIENT_ID: &str = "ap1Vdeadbeef7";
const THEIR_ORDER_CLIENT_ID: &str = "bx2Vdeadbeef7";
/// ...and an UNTAGGED id, minted with no origin configured.
const UNTAGGED_ORDER_CLIENT_ID: &str = "deadbeef7";

/// Every policy an operator can name, each carrying THIS instance's identity: the hold must not be
/// a property of one preset.
fn all_policies_knowing_us() -> Vec<(&'static str, ReconcilePolicy)> {
    let mut out = vec![
        ("hybrid", ReconcilePolicy::hybrid()),
        ("synthesize", ReconcilePolicy::default()),
        (
            "quarantine",
            ReconcilePolicy { default: ReconcileMode::Quarantine, ..Default::default() },
        ),
        ("external-quarantine", ReconcilePolicy::external_quarantine()),
    ];
    for (_, p) in out.iter_mut() {
        p.local_instance_origin = Some(ours());
    }
    out
}

fn missing_fill(order_client_id: &str) -> ReconcileDivergence {
    ReconcileDivergence::MissingFill(FillReport {
        venue: vike_model::Venue::Binance,
        symbol: "BTCUSDT".into(),
        order_client_id: Some(key(order_client_id)),
        venue_order_id: "v-1".into(),
        trade_id: TradeId::new("t-1").unwrap(),
        side: 1,
        last_qty: 2.0,
        last_price: 100.0,
        commission: 0.0,
        commission_asset: vike_model::Asset::from_word("USDT"),
        liquidity_side: LiquiditySide::Taker,
        timestamp: 1_000,
    })
}

fn unknown_order(order_client_id: &str) -> ReconcileDivergence {
    ReconcileDivergence::UnknownOrder(OrderStatusReport {
        venue: vike_model::Venue::Binance,
        symbol: "BTCUSDT".into(),
        order_client_id: Some(key(order_client_id)),
        venue_order_id: "v-9".into(),
        status: vike_model::OrderStatus::Accepted,
        side: 1,
        order_type: vike_model::OrderType::Limit,
        qty: 1.0,
        filled_qty: 0.0,
        average_price: 0.0,
        timestamp: 1_000,
        price: None,
        trigger_price: None,
        trail: None,
        trail_percent: None,
    })
}

fn drift() -> ReconcileDivergence {
    ReconcileDivergence::PositionDrift {
        report: PositionStatusReport {
            venue: vike_model::Venue::Binance,
            symbol: "BTCUSDT".into(),
            position_side: PositionSide::Both,
            qty: 2.0,
            average_price: 100.0,
            timestamp: 1_000,
            margin_mode: MarginMode::Cross,
            isolated_margin: None,
            delta: None,
            collateral_rate: None,
        },
        local_quantity: 0.0,
    }
}

/// THE property: a sibling instance's fill folds NOTHING under any policy, `hybrid` included,
/// while the SAME fill (same qty and trade id, differing only in whose origin the order client id
/// claims) folds under `hybrid` when it is ours.
#[test]
fn another_instances_fill_never_folds_while_our_own_still_does() {
    for (name, policy) in all_policies_knowing_us() {
        let theirs = resolve(
            vec![missing_fill(THEIR_ORDER_CLIENT_ID)],
            &vike_order_sessions::test_support::table(),
            &policy,
            None,
            None,
        );
        assert!(
            theirs.events.is_empty(),
            "{name} folded another instance's fill: {:?}",
            theirs.events
        );
        assert_eq!(theirs.alerts.len(), 1, "{name} must SURFACE it: {:?}", theirs.alerts);
        assert_eq!(theirs.alerts[0].kind, ReconcileDivergenceKind::MissingFill);
    }

    // ...and the same fill from THIS instance still folds where it always did.
    let mut hybrid = ReconcilePolicy::hybrid();
    hybrid.local_instance_origin = Some(ours());
    let mine = resolve(
        vec![missing_fill(OUR_ORDER_CLIENT_ID)],
        &vike_order_sessions::test_support::table(),
        &hybrid,
        None,
        None,
    );
    assert!(!mine.events.is_empty(), "hybrid must still fold our own order's fill");
    assert!(mine.alerts.is_empty(), "our own fill is not an operator question");
}

/// An UNTAGGED id is never foreign, so an instance that turns the feature on while a sibling has
/// not is no worse off than before.
#[test]
fn an_untagged_id_is_not_treated_as_another_instance() {
    let mut hybrid = ReconcilePolicy::hybrid();
    hybrid.local_instance_origin = Some(ours());
    let r = resolve(
        vec![missing_fill(UNTAGGED_ORDER_CLIENT_ID)],
        &vike_order_sessions::test_support::table(),
        &hybrid,
        None,
        None,
    );
    assert!(!r.events.is_empty(), "an untagged fill must fold exactly as it always has");
    assert!(
        !missing_fill(UNTAGGED_ORDER_CLIENT_ID)
            .is_foreign_instance(Some(&ours()), &vike_order_sessions::test_support::table())
    );
}

/// An instance with NO origin configured resolves as if the feature did not exist, asserted on the
/// real `resolve` OUTPUT for every policy and id shape (not on a flag the fold might never read).
#[test]
fn an_unconfigured_instance_resolves_exactly_as_it_did_before() {
    for (name, configured) in all_policies_knowing_us() {
        let mut blind = configured.clone();
        blind.local_instance_origin = None;
        for order_client_id in
            [OUR_ORDER_CLIENT_ID, THEIR_ORDER_CLIENT_ID, UNTAGGED_ORDER_CLIENT_ID]
        {
            let with = resolve(
                vec![missing_fill(order_client_id)],
                &vike_order_sessions::test_support::table(),
                &blind,
                None,
                None,
            );
            // Baseline: the SAME policy resolving the untagged id, the only pre-feature id shape.
            let baseline = resolve(
                vec![missing_fill(UNTAGGED_ORDER_CLIENT_ID)],
                &vike_order_sessions::test_support::table(),
                &blind,
                None,
                None,
            );
            assert_eq!(
                with.events.len(),
                baseline.events.len(),
                "{name}: an unconfigured instance must not classify {order_client_id} at all"
            );
            assert_eq!(with.alerts.len(), baseline.alerts.len(), "{name}/{order_client_id}");
        }
    }
}

/// The refinement is ONE-WAY (a fold can become a hold, never the reverse): over every policy and
/// id shape the origin-aware decision implies the origin-blind one, so a refinement that starts
/// folding something extra fails here.
#[test]
fn the_instance_refinement_can_only_hold_never_fold() {
    for (name, policy) in all_policies_knowing_us() {
        for order_client_id in
            [OUR_ORDER_CLIENT_ID, THEIR_ORDER_CLIENT_ID, UNTAGGED_ORDER_CLIENT_ID]
        {
            for d in [missing_fill(order_client_id), unknown_order(order_client_id)] {
                let mut blind = policy.clone();
                blind.local_instance_origin = None;
                let aware = mode_applies_divergence(
                    &policy,
                    &d,
                    &vike_order_sessions::test_support::table(),
                );
                let unaware = mode_applies_divergence(
                    &blind,
                    &d,
                    &vike_order_sessions::test_support::table(),
                );
                assert!(
                    !aware || unaware,
                    "{name}/{order_client_id}/{:?}: the origin refinement started FOLDING something",
                    d.kind()
                );
            }
        }
        // A divergence carrying no order client id at all cannot be refined either way.
        let mut blind = policy.clone();
        blind.local_instance_origin = None;
        assert_eq!(
            mode_applies_divergence(&policy, &drift(), &vike_order_sessions::test_support::table()),
            mode_applies_divergence(&blind, &drift(), &vike_order_sessions::test_support::table()),
            "{name}: a position drift names no order and must be untouched"
        );
    }
}

/// The KIND is untouched; only the INSTANCE reads External (the order-client-id-less `MissingFill`
/// refinement's shape), so the journaled per-kind mode map stays stable and an old journal's
/// policy replays byte-identically.
#[test]
fn a_foreign_instance_reads_external_without_moving_its_kinds_tag() {
    let d = missing_fill(THEIR_ORDER_CLIENT_ID);
    assert_eq!(
        d.origin_for(Some(&ours()), &vike_order_sessions::test_support::table()),
        ReconcileDivergenceOrigin::External
    );
    assert_eq!(
        d.kind().origin(),
        ReconcileDivergenceOrigin::ReconciliationMaterialized,
        "the KIND tag must not move — the refinement is per-instance"
    );
    assert_eq!(
        d.origin(),
        ReconcileDivergenceOrigin::ReconciliationMaterialized,
        "the origin-BLIND answer is unchanged, which is what keeps old callers exact"
    );
    // The mode ROW is likewise untouched: `hybrid` still auto-applies the kind.
    let mut hybrid = ReconcilePolicy::hybrid();
    hybrid.local_instance_origin = Some(ours());
    assert!(mode_applies(&hybrid, ReconcileDivergenceKind::MissingFill));
    assert!(!mode_applies_divergence(&hybrid, &d, &vike_order_sessions::test_support::table()));
}

/// The held row NAMES both tags: an operator with three tagged deployments needs to know WHICH box
/// placed the order, not merely that it was not this one.
#[test]
fn the_held_alert_names_the_instance_that_placed_the_order() {
    let mut hybrid = ReconcilePolicy::hybrid();
    hybrid.local_instance_origin = Some(ours());
    let r = resolve(
        vec![unknown_order(THEIR_ORDER_CLIENT_ID)],
        &vike_order_sessions::test_support::table(),
        &hybrid,
        None,
        None,
    );
    assert_eq!(r.alerts.len(), 1, "{:?}", r.alerts);
    let detail = &r.alerts[0].detail;
    // The COMPOSITION: the divergence's own description comes first, unchanged, with the
    // attribution appended (the shape `docs/ops/double-live-instances.md` shows).
    assert!(
        detail.starts_with(
            &unknown_order(THEIR_ORDER_CLIENT_ID)
                .describe(&vike_order_sessions::test_support::table())
        ),
        "the note replaced the description instead of following it: {detail}"
    );
    assert!(detail.contains("ANOTHER INSTANCE"), "{detail}");
    assert!(detail.contains("bx2"), "the detail must name the SIBLING's tag: {detail}");
    assert!(detail.contains("ap1"), "...and ours, so the operator can tell them apart: {detail}");

    // ⚠ The alert IDENTITY must NOT pick up the note: `vike_core`'s `ReconcileHeldId::new` keys an
    // un-keyed alert off `identity_detail`, so annotating it would make an unchanged divergence a
    // NEW held row every pass.
    let identity = r.alerts[0].identity_detail.as_deref().unwrap_or_default();
    assert!(!identity.contains("ANOTHER INSTANCE"), "identity picked up the note: {identity}");

    // ...and our own order gets no note at all.
    let mine = resolve(
        vec![unknown_order(OUR_ORDER_CLIENT_ID)],
        &vike_order_sessions::test_support::table(),
        &hybrid,
        None,
        None,
    );
    assert_eq!(mine.alerts.len(), 1);
    assert!(!mine.alerts[0].detail.contains("ANOTHER INSTANCE"), "{:?}", mine.alerts[0]);
}

/// The JOURNAL seam, twin of `the_refinement_flag_is_invisible_in_serde_until_a_policy_opts_in`
/// (`crates/vike-execution/tests/recon/reconcile_policy_pin.rs`): `ReconcilePolicy` rides the journaled
/// `Command::ReconcileReports` payload as serde_json, so an unconfigured policy must serialize
/// WITHOUT the identity key (byte-identical to the pre-field payload), and a pre-field payload
/// must replay with no identity rather than fail to parse.
#[test]
fn the_identity_is_invisible_in_serde_until_an_instance_carries_one() {
    let plain = serde_json::to_string(&ReconcilePolicy::hybrid()).expect("serializes");
    assert!(
        !plain.contains("local_instance_origin"),
        "an unconfigured policy must serialize to the pre-origin shape: {plain}"
    );
    let replayed: ReconcilePolicy = serde_json::from_str(&plain).expect("the old shape replays");
    assert_eq!(replayed.local_instance_origin, None);

    let mut tagged = ReconcilePolicy::hybrid();
    tagged.local_instance_origin = Some(ours());
    let json = serde_json::to_string(&tagged).expect("serializes");
    assert!(json.contains("\"local_instance_origin\":\"ap1\""), "{json}");
    let back: ReconcilePolicy = serde_json::from_str(&json).expect("round-trips");
    assert_eq!(back.local_instance_origin, Some(ours()));

    // ...and a tag no `OrderClientIdOrigin` could be is REFUSED, not adopted: the identity that decides
    // a fold goes through the operator configuration's validation.
    let bad = json.replace("\"ap1\"", "\"NOT-A-TAG\"");
    assert!(serde_json::from_str::<ReconcilePolicy>(&bad).is_err(), "{bad}");
}

/// A foreign fill is excluded from the pass's fill WINDOW, not merely held. The window keeps a
/// fill folding THIS pass from counting twice (as the fill, and inside the venue's net position);
/// "held fills still count" rests on every policy that holds a fill also holding `PositionDrift`,
/// and a foreign fill breaks that pairing under `hybrid`, which holds it but auto-applies the
/// drift. Counting it would net a sibling's qty out of a correction that WILL fold. Asserted as an
/// EQUALITY against the same pass without the fill: the drift folds the full difference.
#[test]
fn a_foreign_fill_does_not_net_against_a_drift_that_still_folds() {
    let mut hybrid = ReconcilePolicy::hybrid();
    hybrid.local_instance_origin = Some(ours());
    let with_foreign = resolve(
        vec![missing_fill(THEIR_ORDER_CLIENT_ID), drift()],
        &vike_order_sessions::test_support::table(),
        &hybrid,
        None,
        None,
    )
    .events;
    let drift_alone =
        resolve(vec![drift()], &vike_order_sessions::test_support::table(), &hybrid, None, None)
            .events;
    assert_eq!(
        with_foreign, drift_alone,
        "a sibling's fill changed what the drift folded — the netting hazard is back"
    );
    assert!(!drift_alone.is_empty(), "the drift must actually fold something for this to bite");
}
