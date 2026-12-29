//! `order_on_several_accounts_refusal` — the door's early refusal of a cancel or modify by an order client id two
//! accounts' orders carry (decision 0207's amendment of 2026-11-28), read off the core's own verb table
//! (`OrderIntent::order_client_ids_named_by_text`) and fed by `crate::publish::named_orders`.

use std::sync::Arc;

use vike_execution::OrderView;
use vike_model::accounts::account_keys::AccountLabel;
use vike_model::{OrderStatus, OrderType};
use vike_order_sessions::test_support::{key, table};
use vike_tradehub_client::wire::CommandWire;

const SHARED: &str = "Cx7Qe2NnU0000000001";

fn resting(order_client_id: &str, account: Option<&str>, status: OrderStatus) -> Arc<OrderView> {
    Arc::new(OrderView {
        data_delay: None,
        order_client_id: key(order_client_id),
        venue: vike_model::Venue::Binance.into(),
        account: account.map(|a| AccountLabel::parse(a).expect("a label")),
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
        attributes: None,
        trail_percent: None,
        adjust: None,
        release: None,
        display_quantity: None,
        error: None,
        reduce_only: false,
        mount: None,
    })
}

/// The gate's answer as the door hands it the rows (`named_orders`): `(id, text)`.
fn refused(cmd: &CommandWire, published: &[Arc<OrderView>]) -> Option<(String, String)> {
    // the rows are keyed in the test table, the door's
    let named = crate::publish::named_orders(cmd, published, &table());
    super::refusal::order_on_several_accounts_refusal(cmd, &named, &table()).map(|r| (r.id, r.text))
}

fn modify(order_client_id: &str) -> CommandWire {
    CommandWire::Modify {
        order_client_id: order_client_id.into(),
        new_qty: Some(2.0),
        new_price: None,
        new_trigger_price: None,
    }
}

/// A cancel and a modify by an id the default account's order and ALT's both carry are refused in the core's
/// sentence, under the gate's own id; a terminal row counts for the cancel (the core's registry holds it too).
#[test]
fn a_cancel_or_modify_by_an_id_two_accounts_carry_is_refused_in_the_cores_words() {
    let published = [
        resting(SHARED, None, OrderStatus::Filled),
        resting(SHARED, Some("ALT"), OrderStatus::Accepted),
    ];
    let (id, text) = refused(&CommandWire::Cancel(SHARED.into()), &published).expect("refused");
    assert_eq!(id, "tradehub.door.order_client_id.on_several_accounts");
    assert_eq!(
        text,
        format!(
            "cancel of {SHARED} REFUSED, nothing sent: order client id {SHARED} names an order on each of binance, \
             binance#ALT: the id alone names neither (`mass-cancel <book> <symbol>` names one account)"
        )
    );
    let live = [
        resting(SHARED, None, OrderStatus::Accepted),
        resting(SHARED, Some("ALT"), OrderStatus::Accepted),
    ];
    let (_, text) = refused(&modify(SHARED), &live).expect("refused");
    assert!(text.starts_with(&format!("modify of {SHARED} REFUSED")), "{text}");
}

/// A MODIFY counts every row of its id, as the cancel and the core do (the owner's A6 of 2026-11-29): the default
/// account's FILLED order and ALT's open one under one id are two orders, so the modify is refused before the `Ack`.
/// `named_orders` handed this gate the open row alone, so the door Acked and the core refused after it
/// (`refuse_order_on_several_engines` counts every engine whose registry holds the id, any status).
#[test]
fn a_modify_counts_a_terminal_row_as_the_core_does() {
    let published = [
        resting(SHARED, None, OrderStatus::Filled),
        resting(SHARED, Some("ALT"), OrderStatus::Accepted),
    ];
    let (id, text) = refused(&modify(SHARED), &published).expect("refused before the Ack");
    assert_eq!(id, "tradehub.door.order_client_id.on_several_accounts");
    assert!(text.contains("names an order on each of binance, binance#ALT"), "{text}");
}

/// One account's order of the id, or a verb that names no order by its text (a submit, which the reuse gate judges),
/// passes this gate.
#[test]
fn one_accounts_order_or_a_verb_naming_none_passes() {
    let one = [
        resting(SHARED, Some("ALT"), OrderStatus::Accepted),
        resting("other", None, OrderStatus::Accepted),
    ];
    assert_eq!(refused(&CommandWire::Cancel(SHARED.into()), &one), None);
    assert_eq!(refused(&modify(SHARED), &one), None);
    let both = [
        resting(SHARED, None, OrderStatus::Accepted),
        resting(SHARED, Some("ALT"), OrderStatus::Accepted),
    ];
    let flatten =
        CommandWire::Flatten { venue: "binance".into(), symbol: "BTCUSDT".into(), account: None };
    assert_eq!(refused(&flatten, &both), None);
}
