//! What the core holds off the venue, published and judged (door spec §9 items 1 and 2): a held exit's row carries
//! its flag and names no mount for the operator's bracket; a cancel-first modify's body is a held row until it is
//! placed; a modify of a held exit is judged by the trading status, and a refused one keeps its terms.

use super::*;
use crate::runtime::test_support::publish_now;
use vike_order_sessions::OrderSessions;

/// The held request named `id`: its size and trigger.
fn held_terms(
    c: &CoreThread<RecordingClient<OrderSessions>>,
    id: &OrderClientId,
) -> Option<(f64, Option<f64>)> {
    c.cold
        .held_orders
        .iter()
        .find(|(_, r)| r.order_client_id == key(id.as_str()))
        .map(|(_, r)| (r.qty, r.trigger_price))
}

/// The operator's bracket holds its two exits: each published row carries the exit's own flag, the default account
/// and no mount.
#[test]
fn a_held_exit_is_published_with_its_flag_and_no_mount() {
    let mut c = test_core();
    let ids = c.apply_intent(
        OrderIntent::Bracket(Box::new(super::bracket_contingency::bracket_spec())),
        0,
    );
    let snap = publish_now(&mut c);
    assert_eq!(snap.held_exits.len(), 2, "{:?}", snap.held_exits);
    for id in &ids[1..] {
        let row = snap
            .held_exits
            .iter()
            .find(|h| h.order_client_id == key(id.as_str()))
            .expect("a held row");
        let flag = c
            .cold
            .held_orders
            .iter()
            .find(|(_, r)| r.order_client_id == key(id.as_str()))
            .map(|(_, r)| r.reduce_only);
        assert_eq!((Some(row.reduce_only), row.mount, row.account), (flag, None, None), "{id}");
    }
}

/// A cancel-first modify of a limit (polymarket modifies nothing in place): while the old order's cancel is out its
/// body is a held row under the order's name, at the new price; once the replacement is placed the row is gone.
#[test]
fn a_cancel_first_modifys_body_is_a_held_row_until_it_is_placed() {
    let mut c = core_of(
        engine_on(Venue::Polymarket, "TOKEN", RecordingClient::<OrderSessions>::default()),
        vec![],
        CoreConfig::default(),
    );
    let request = Box::new(OrderRequest {
        venue: Venue::Polymarket,
        symbol: "TOKEN".into(),
        side: 1,
        qty: 2.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(0.40),
        ..Default::default()
    });
    let l1 = c.apply_intent(OrderIntent::Submit(request), 0).remove(0);
    accept(&mut c, &l1);
    c.apply_intent(
        OrderIntent::Modify {
            order_client_id: key(l1.as_str()),
            new_qty: None,
            new_price: Some(0.45),
            new_trigger_price: None,
        },
        10,
    );
    assert_eq!(c.hot.engine.client.cancels, vec![l1.clone()], "PREMISE: cancel first");

    let snap = publish_now(&mut c);
    let body: Vec<_> =
        snap.held_exits.iter().filter(|h| h.order_client_id == key(l1.as_str())).collect();
    assert_eq!(body.len(), 1, "{:?}", snap.held_exits);
    assert_eq!(
        (body[0].price, body[0].qty, body[0].reduce_only, body[0].mount),
        (Some(0.45), 2.0, false, None)
    );

    c.dispatch(Ingest::Event(Event::OrderCanceled(vike_model::events::OrderCanceled {
        order_client_id: key(l1.as_str()),
        timestamp: 0,
        error: None,
        cause: vike_model::events::CancelCause::Venue,
        filled_qty: None,
    })));
    c.drive_modifies(12);
    assert_eq!(c.hot.engine.client.submissions.len(), 2, "PREMISE: the replacement is placed");
    let snap = publish_now(&mut c);
    assert!(
        snap.held_exits.iter().all(|h| h.order_client_id != key(l1.as_str())),
        "{:?}",
        snap.held_exits
    );
}

/// A modify of a held exit under `Halted` is refused by the trading status and the exit keeps its terms (nothing
/// says it moved); the same modify under `Active` moves it.
#[test]
fn a_held_exits_modify_is_judged_by_the_trading_status() {
    let mut c = test_core();
    let ids = c.apply_intent(
        OrderIntent::Bracket(Box::new(super::bracket_contingency::bracket_spec())),
        0,
    );
    let stop_loss = ids[1].clone();
    let before = held_terms(&c, &stop_loss).expect("PREMISE: the stop is held");
    let shrink = || OrderIntent::Modify {
        order_client_id: key(stop_loss.as_str()),
        new_qty: Some(1.0),
        new_price: None,
        new_trigger_price: None,
    };
    let moved = |c: &CoreThread<RecordingClient<OrderSessions>>| {
        said_notes(c, &[NoteCoreContingencyId::HeldExitModified.word()]).len()
    };

    c.hot.engine.trading_state = TradingState::Halted;
    c.apply_intent(shrink(), 0);
    assert_eq!(held_terms(&c, &stop_loss), Some(before), "refused: its terms kept");
    assert_eq!(moved(&c), 0, "{:?}", c.hot.recent);

    c.hot.engine.trading_state = TradingState::Active;
    c.apply_intent(shrink(), 0);
    assert_eq!(held_terms(&c, &stop_loss), Some((1.0, before.1)), "admitted: moved");
    assert_eq!(moved(&c), 1, "{:?}", c.hot.recent);
}
