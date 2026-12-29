use crate::order_sessions_table::OrderSessions;
use std::sync::{Arc, Mutex};

use serde_json::json;
use vike_marketdata::Symbol;

use super::{LeaseIn, LeaseNamesIn, LeaseOut, LeaseState};
use crate::accounts::account_keys::AccountLabel;
use crate::orders::client_id::{
    OrderKeyLease, OrderKeysOut, with_order_lease, with_order_lease_naming,
};
use crate::{OrderRequest, OrderType, TimeInForce, Venue};

fn order() -> OrderRequest {
    OrderRequest {
        venue: Venue::Binance,
        symbol: Symbol::new("BTCUSDT"),
        order_type: OrderType::Limit,
        time_in_force: TimeInForce::Ioc,
        account: Some(AccountLabel::parse("ALT").expect("a label")),
        ..OrderRequest::default()
    }
}

/// `f` inside a scope that numbers names through `state`, over a fresh table.
fn naming<R>(state: &mut Option<LeaseState>, f: impl FnOnce() -> R) -> R {
    with_order_lease_naming(&Arc::new(OrderSessions::new()), state, f)
}

/// What `state` (a writer's) has due.
fn due(state: &mut Option<LeaseState>) -> crate::orders::client_id::OrderKeyDeclarations {
    match state {
        Some(LeaseState::Out(out)) => out.take_due(),
        other => panic!("a writer's state, not {other:?}"),
    }
}

/// **A scope that numbers names writes an order's names as numbers and codes, declares each once, and its reader reads
/// the same order back**; a number never declared refuses the frame, and the state is back after every frame.
#[test]
fn a_numbering_lease_crosses_an_order_as_numbers() {
    let mut writer = Some(LeaseState::Out(Box::<LeaseOut>::default()));
    let written = naming(&mut writer, || serde_json::to_value(order())).expect("encodes");
    assert_eq!(written["venue"], json!(Venue::Binance.code()));
    assert_eq!(written["symbol"], json!(1));
    assert_eq!(written["order_type"], json!(OrderType::Limit.code()));
    assert_eq!(written["time_in_force"], json!(TimeInForce::Ioc.code()));
    assert_eq!(written["account"], json!(2));
    let declared = due(&mut writer);
    assert_eq!(declared.names, vec![(1, 1, "BTCUSDT".to_string()), (2, 3, "ALT".to_string())]);
    // a second frame names nothing new
    naming(&mut writer, || serde_json::to_value(order())).expect("encodes");
    assert!(due(&mut writer).is_empty());

    let mut reader_state = LeaseIn::default();
    reader_state.take(declared, &OrderSessions::new()).expect("in bounds");
    let mut reader = Some(LeaseState::In(Box::new(reader_state)));
    let read: OrderRequest =
        naming(&mut reader, || serde_json::from_value(written.clone())).expect("decodes");
    assert_eq!(read, order());

    let mut stranger = written;
    stranger["symbol"] = json!(9);
    let refused = naming(&mut reader, || serde_json::from_value::<OrderRequest>(stranger));
    assert!(refused.unwrap_err().to_string().contains("not declared"));
    assert!(matches!(reader, Some(LeaseState::In(_))), "the reader's state is back");
}

/// Outside a scope that numbers names (no scope, or a plain lease scope: the observe stream's) every name is its word.
#[test]
fn every_other_scope_writes_words() {
    let plain = serde_json::to_value(order()).expect("encodes");
    let lease: Arc<Mutex<dyn OrderKeyLease>> = Arc::new(Mutex::new(OrderKeysOut::default()));
    let observe =
        with_order_lease(&Arc::new(OrderSessions::new()), lease, || serde_json::to_value(order()))
            .expect("encodes");
    for value in [plain, observe] {
        assert_eq!(value["venue"], json!("binance"));
        assert_eq!(value["symbol"], json!("BTCUSDT"));
        assert_eq!(value["order_type"], json!("limit"));
        assert_eq!(value["time_in_force"], json!("IOC"));
        assert_eq!(value["account"], json!("ALT"));
    }
}

/// A declared name out of bounds, of no kind, or whose word its kind does not read is refused.
#[test]
fn a_declaration_a_reader_cannot_take_is_refused() {
    for names in [
        vec![(0, 1, "BTCUSDT".to_string())],
        vec![(1, 9, "BTCUSDT".to_string())],
        vec![(1, 1, "x".repeat(300))],
        vec![(1, 2, "nowhere#ALT".to_string())],
    ] {
        assert!(LeaseNamesIn::default().take(names).is_err());
    }
}
