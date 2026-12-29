//! Offline END-TO-END gate for the Polymarket **dust-snap fill tracker**: decoded user-channel
//! events driven through a REAL `vike_execution::Engine`, which is where the premise of the
//! whole feature lives (the `OrderRecord` FSM rejects a fill pushing cumulative filled past the
//! submitted qty, and the bare `Fill` folds `Account` guarded only by `seen_trade_ids`).
//!
//! The scripted decoder tests in `user_ws.rs` pin the decoder's output; these pin what that output
//! DOES to the engine — including the three failure modes an adversarial review found:
//!
//! - a cent-tick OVERFILL is snapped so the order actually reaches `Filled` (untracked it strands);
//! - the venue's MATCHED/MINED/CONFIRMED repeats of one match fold the position exactly once AND
//!   do not inflate the tracker's cumulative into snapping a later real fill away;
//! - a sub-tolerance remainder still RESTING is not force-completed, so the venue's later real fill
//!   of it is not double-counted.
//!
//! No network, no credentials.

use vike_execution::testing::{RecordingClient, fold};
use vike_execution::{Account, BalanceMode, Engine, EventBusOutbox};
use vike_model::OrderRequest;
use vike_model::RiskLimits;
use vike_model::Venue;
use vike_model::events::Event;
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::{key, table};
use vike_polymarket::{FillTracker, OrderVenueIdTracker, decode_user, decode_user_with_tracker};
use vike_risk::RiskGate;

const ORDER_CLIENT_ID: &str = "order-client-id-1";
const CLOB: &str = "0xORD";
const ASSET: &str = "111";
const QTY: f64 = 100.0;

fn engine() -> Engine<RecordingClient<OrderSessions>> {
    let mut e = Engine::new(
        Account::new(10_000.0, Venue::Polymarket, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        RecordingClient::<OrderSessions>::default(),
        Venue::Polymarket,
        ASSET,
    );
    // The engine reads its keys under the table the test's keys come from.
    e.share_sessions(table());
    let mut outbox = EventBusOutbox::default();
    e.submit_order(
        &OrderRequest {
            order_client_id: key(ORDER_CLIENT_ID),
            venue: vike_model::Venue::Polymarket,
            symbol: ASSET.into(),
            side: 1,
            qty: QTY,
            price: Some(0.5),
            ..Default::default()
        },
        0,
        &mut outbox,
    );
    // The adapter — not the engine — emits the submit/accept pair (the emitter split); replay it
    // so the FSM is in the same live state a real Polymarket order would be in.
    fold(
        &mut e,
        &[
            Event::OrderSubmitted(vike_model::events::OrderSubmitted {
                order_client_id: key(ORDER_CLIENT_ID),
                timestamp: 0,
            }),
            Event::OrderAccepted(vike_model::events::OrderAccepted {
                order_client_id: key(ORDER_CLIENT_ID),
                venue_order_id: Some(CLOB.to_string().into()),
                timestamp: 0,
            }),
        ],
    );
    e
}

fn status(e: &Engine<RecordingClient<OrderSessions>>) -> String {
    let view = e.local_view();
    view.orders
        .iter()
        .find(|(order_client_id, _)| *order_client_id == key(ORDER_CLIENT_ID))
        .map(|(_, o)| format!("{:?}", o.status))
        .unwrap_or_else(|| "<missing>".into())
}

fn tracked() -> (OrderVenueIdTracker, FillTracker) {
    let reg = OrderVenueIdTracker::new();
    let t = FillTracker::new();
    t.register(key(ORDER_CLIENT_ID), QTY);
    let _ = reg.on_accept(key(ORDER_CLIENT_ID), CLOB, 1);
    (reg, t)
}

fn taker(id: &str, size: &str, status: &str) -> serde_json::Value {
    serde_json::json!({
        "event_type": "trade", "type": "TRADE", "id": id, "status": status,
        "asset_id": ASSET, "side": "BUY", "size": size, "price": "0.50",
        "taker_order_id": CLOB, "maker_orders": []
    })
}

fn terminal() -> serde_json::Value {
    serde_json::json!({
        "event_type": "order", "type": "UPDATE", "id": CLOB, "asset_id": ASSET,
        "original_size": "100", "size_matched": "100"
    })
}

/// The feature's premise, proven against the real FSM: UNTRACKED, a cent-tick overfill strands the
/// order short of `Filled`; TRACKED, the snap lets it complete with the exact submitted position.
#[test]
fn dust_overfill_strands_untracked_and_completes_tracked() {
    // --- untracked (pre-feature behavior) ---
    let reg = OrderVenueIdTracker::new();
    let _ = reg.on_accept(key(ORDER_CLIENT_ID), CLOB, 1);
    let mut e = engine();
    fold(&mut e, &decode_user(&taker("t1", "60", "MATCHED"), &reg));
    fold(&mut e, &decode_user(&taker("t2", "40.02", "MATCHED"), &reg));
    assert!(
        (e.position_size(vike_model::events::PositionSide::Both) - 100.02).abs() < 1e-9,
        "untracked position {}",
        e.position_size(vike_model::events::PositionSide::Both)
    );
    let untracked_status = status(&e);

    // --- tracked: the tail is snapped to the exact remaining 40.0 ---
    let (reg, t) = tracked();
    let mut e = engine();
    fold(&mut e, &decode_user_with_tracker(&taker("t1", "60", "MATCHED"), &reg, Some(&t)));
    fold(&mut e, &decode_user_with_tracker(&taker("t2", "40.02", "MATCHED"), &reg, Some(&t)));
    assert!(
        (e.position_size(vike_model::events::PositionSide::Both) - 100.0).abs() < 1e-9,
        "tracked position {}",
        e.position_size(vike_model::events::PositionSide::Both)
    );
    fold(&mut e, &decode_user_with_tracker(&terminal(), &reg, Some(&t)));
    assert_eq!(
        status(&e),
        "Filled",
        "tracked order must reach Filled (untracked: {untracked_status})"
    );
}

/// FINDING 1, end to end: the venue delivers the SAME match as MATCHED, MINED and CONFIRMED. The
/// core dedups the repeats (position folds once) and the tracker must not fold them either — if it
/// did, the tail fill would be snapped down and real qty destroyed.
#[test]
fn status_repeats_neither_double_fold_nor_snap_away_the_tail() {
    let (reg, t) = tracked();
    let mut e = engine();
    for st in ["MATCHED", "MINED", "CONFIRMED"] {
        fold(&mut e, &decode_user_with_tracker(&taker("t1", "0.02", st), &reg, Some(&t)));
    }
    assert!(
        (e.position_size(vike_model::events::PositionSide::Both) - 0.02).abs() < 1e-9,
        "repeats folded more than once: {}",
        e.position_size(vike_model::events::PositionSide::Both)
    );
    // the real tail must arrive INTACT (a re-folding tracker would emit 99.94 here)
    fold(&mut e, &decode_user_with_tracker(&taker("t2", "99.98", "MATCHED"), &reg, Some(&t)));
    assert!(
        (e.position_size(vike_model::events::PositionSide::Both) - 100.0).abs() < 1e-9,
        "tail qty was destroyed: {}",
        e.position_size(vike_model::events::PositionSide::Both)
    );
    fold(&mut e, &decode_user_with_tracker(&terminal(), &reg, Some(&t)));
    assert_eq!(status(&e), "Filled");
}

/// FINDING 2, end to end: a sub-tolerance remainder still resting must not be minted early —
/// otherwise the venue's later real fill of it folds `Account` a SECOND time (the bare `Fill` is
/// guarded only by `seen_trade_ids`, and a real trade id never matches the ":dust" one).
#[test]
fn a_resting_remainder_is_filled_once_not_twice() {
    let (reg, t) = tracked();
    let mut e = engine();
    fold(&mut e, &decode_user_with_tracker(&taker("t1", "99.97", "MATCHED"), &reg, Some(&t)));
    // the venue really fills the 0.03 later
    fold(&mut e, &decode_user_with_tracker(&taker("t2", "0.03", "MATCHED"), &reg, Some(&t)));
    assert!(
        (e.position_size(vike_model::events::PositionSide::Both) - 100.0).abs() < 1e-9,
        "remainder double-counted: {}",
        e.position_size(vike_model::events::PositionSide::Both)
    );
    fold(&mut e, &decode_user_with_tracker(&terminal(), &reg, Some(&t)));
    assert_eq!(status(&e), "Filled");
}

/// The dust-RESIDUAL half, end to end: the venue's matches stop 0.02 short, the terminal UPDATE
/// mints exactly one synthetic completing fill, and the order reaches `Filled` at the full qty.
#[test]
fn dust_residual_completes_the_order_at_the_terminal() {
    let (reg, t) = tracked();
    let mut e = engine();
    fold(&mut e, &decode_user_with_tracker(&taker("t1", "99.98", "MATCHED"), &reg, Some(&t)));
    assert!((e.position_size(vike_model::events::PositionSide::Both) - 99.98).abs() < 1e-9);
    fold(&mut e, &decode_user_with_tracker(&terminal(), &reg, Some(&t)));
    assert!(
        (e.position_size(vike_model::events::PositionSide::Both) - 100.0).abs() < 1e-9,
        "residual not minted: {}",
        e.position_size(vike_model::events::PositionSide::Both)
    );
    assert_eq!(status(&e), "Filled");
}
