//! **A key the host's table never gave is refused at every door, and nothing reaches the venue** (plan D's
//! N5″-4). Such a key renders empty, and an empty id at cTrader is an order with no name: the submit, the cancel and
//! the modify each answer `ORDER_KEY_NOT_IN_TABLE`, write no frame, and publish nothing, because the caller turns the
//! answer into the order's terminal `OrderRejected` (a submit) or the not-sent advisory (a cancel, a modify).
//!
//! The doors over keys the table DID give are the goldens' doors (`crates/bridges/ctrader/tests/offline/order_id_goldens.rs`,
//! through `vike_ctrader::test_support::WireRig`), whose every order event the rig checks arrives keyed.

use vike_ctrader::test_support::{WireRig, market};
use vike_ctrader::transport::proto::{ProtoOaReconcileRes, pt};
use vike_execution::ORDER_KEY_NOT_IN_TABLE;
use vike_model::orders::client_id::{FOREIGN_SESSION, OrderIdKey, OrderIdSuffix};
use vike_model::{OrderRequest, OrderType};

#[test]
fn a_key_the_table_never_gave_is_refused_at_every_door_and_nothing_is_written() {
    let mut rig = WireRig::start(
        ProtoOaReconcileRes { ctid_trader_account_id: 99, ..Default::default() },
        &std::env::temp_dir(),
        module_path!(),
    );
    let stranger = OrderIdKey::from_numbers(FOREIGN_SESSION, 1_000_000, OrderIdSuffix::NONE)
        .expect("a foreign key's shape");
    let order = OrderRequest {
        order_client_id: stranger,
        order_type: OrderType::Limit,
        price: Some(1.1),
        ..market("S00A307k3x9q2m7d1p4CLSL", 1, 1000.0)
    };

    assert_eq!(rig.try_submit(&order), Err(ORDER_KEY_NOT_IN_TABLE));
    assert_eq!(rig.try_cancel(stranger), Err(ORDER_KEY_NOT_IN_TABLE));
    assert_eq!(rig.try_modify(&order, None, Some(1.2)), Err(ORDER_KEY_NOT_IN_TABLE));

    for payload_type in
        [pt::NEW_ORDER_REQ, pt::CANCEL_ORDER_REQ, pt::AMEND_ORDER_REQ, pt::CLOSE_POSITION_REQ]
    {
        assert!(
            rig.venue.frames_of(payload_type, 0).is_empty(),
            "no order frame of type {payload_type} is written for a stranger key"
        );
    }
    assert!(rig.events(0).is_empty(), "the bridge publishes nothing: its caller does");
}
