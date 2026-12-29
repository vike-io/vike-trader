//! An order list's legs across a restart (decision 0269's W3c, decision 0313).

use super::*;

// --- an order list's legs across a restart (decision 0269's W3c, decision 0313): each leg's id and label ride into
// --- its own ownership record, so a restart files it back as a placed order's is, and a list placed after the
// --- restart is new orders beside the restored legs.

/// What the [`Lister`] mount does on its next feed-status call.
#[derive(Clone, Copy)]
enum ListAct {
    /// a sell limit at 110 (`tp`, id 1 on a first list) and a sell stop at 95 (`sl`, id 2), one cancelling the other
    Place,
    Cancel(OrderStrategyId),
}

type NextList = std::sync::Arc<std::sync::Mutex<Option<ListAct>>>;

/// A mount (`maker-b` on `sim`/`BTCUSDT`) that places or cancels by id through
/// `vike_model::OrderBroker`, and records every lifecycle event it hears with its id.
struct Lister {
    next: NextList,
    events: Events,
}

impl Strategy<LiveBroker<'_>> for Lister {
    fn on_feed_status(&mut self, broker: &mut LiveBroker, _status: vike_model::FeedStatus) {
        let act = self.next.lock().unwrap().take();
        match act {
            Some(ListAct::Place) => {
                vike_model::OrderBroker::place_group(broker, SymbolId::OWN, oco_legs());
            }
            Some(ListAct::Cancel(id)) => vike_model::OrderBroker::cancel(broker, id),
            None => {}
        }
    }

    fn on_order_event(&mut self, _broker: &mut LiveBroker, event: &vike_model::OrderEvent) {
        self.events.lock().unwrap().push((format!("{:?}", event.kind), event.order_strategy_id));
    }
}

fn oco_legs() -> Vec<(String, vike_model::OrderListLeg)> {
    let leg = |order_type, price, trigger_price, other| vike_model::OrderListLeg {
        side: -1,
        qty: 1.0,
        order_type,
        price,
        trigger_price,
        trail: None,
        reduce_only: false,
        time_in_force: vike_model::TimeInForce::Gtc,
        parent: None,
        contingency: Some(vike_model::ContingencyType::Oco),
        linked: vec![other],
        order_client_id: None,
    };
    vec![
        ("tp".to_string(), leg(vike_model::OrderType::Limit, Some(110.0), None, 1)),
        ("sl".to_string(), leg(vike_model::OrderType::Stop, None, Some(95.0), 0)),
    ]
}

fn lister_mount(next: &NextList, events: &Events) -> Mount {
    Mount {
        order_client_id_code: None,
        account: None,
        symbols: Vec::new(),
        controller_id: Some("maker-b".to_string()),
        underlying_symbol: None,
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        interval: "1m".into(),
        strategy: Box::new(Lister {
            next: std::sync::Arc::clone(next),
            events: std::sync::Arc::clone(events),
        })
        .into(),
    }
}

/// Run the [`Lister`] mount once with `act`, deliver what it buffered, and answer how many orders it
/// put on the venue client.
fn list_act(core: &mut Core, next: &NextList, act: ListAct) -> usize {
    *next.lock().unwrap() = Some(act);
    let before = core.hot.engine.client.submissions.len();
    core.drive_strategy_feed_status(
        vike_model::Venue::Sim,
        "BTCUSDT".into(),
        vike_model::FeedStatus::Live,
    );
    core.dispatch_applied_fills();
    core.hot.engine.client.submissions.len() - before
}

/// The order client id the [`Lister`] mount's id `id` names.
fn leg_order_client_id(core: &Core, id: OrderStrategyId) -> Option<OrderClientId> {
    core.id_named(0, id).map(OrderClientId::from)
}

/// Boot 1: the [`Lister`] mount rests both legs (ids 1 and 2), then the process "dies". Answers their order client
/// ids `(tp, sl)`.
fn rest_list(dir: &Scratch) -> (OrderClientId, OrderClientId, NextList, Events) {
    let (next, events) = (NextList::default(), Events::default());
    let mut first = assembled(config_on(dir, vec![lister_mount(&next, &events)]));
    assert_eq!(list_act(&mut first, &next, ListAct::Place), 2, "both legs go to the venue");
    let take_profit = leg_order_client_id(&first, sid(1)).expect("filed");
    let stop_loss = leg_order_client_id(&first, sid(2)).expect("filed");
    drop(first);
    events.lock().unwrap().clear();
    (take_profit, stop_loss, next, events)
}

/// 26 — **A list's legs carry their own ids and labels into the ownership file**, and a restart files
/// each back under its id, as a placed order's is.
#[test]
fn a_lists_legs_are_owned_under_their_ids_and_restored_so() {
    let dir = Scratch::reserved("vco-restore-list-tags");
    let (take_profit, stop_loss, next, events) = rest_list(&dir);
    let mut owned: Vec<(OrderClientId, Option<String>, Option<OrderStrategyId>)> =
        OrderOwnerLog::in_state_dir(&dir)
            .start(NOW, &vike_order_sessions::test_support::face())
            .order_client_ids
            .into_iter()
            .map(|(_, o)| (o.order_client_id, o.tag, o.oid))
            .collect();
    owned.sort_by(|a, b| a.0.cmp(&b.0));
    let mut want = vec![
        (take_profit.clone(), Some("tp".to_string()), Some(sid(1))),
        (stop_loss.clone(), Some("sl".to_string()), Some(sid(2))),
    ];
    want.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(owned, want, "each leg owned under its own id and label");

    let core = restart_list(&dir, &next, &events);
    assert_eq!(leg_order_client_id(&core, sid(1)), Some(take_profit));
    assert_eq!(leg_order_client_id(&core, sid(2)), Some(stop_loss));
}

/// Boot 2 over the same file, gate open, the same [`Lister`] mount.
fn restart_list(dir: &Scratch, next: &NextList, events: &Events) -> Core {
    assembled(open(config_on(dir, vec![lister_mount(next, events)])))
}

/// 27 — **After a restart a cancel by one leg's id reaches that leg**, once the pass has adopted
/// both, and the other leg rests on.
#[test]
fn after_a_restart_a_cancel_by_a_legs_id_reaches_that_leg() {
    let dir = Scratch::reserved("vco-restore-list-cancel");
    let (take_profit, stop_loss, next, events) = rest_list(&dir);
    let mut core = restart_list(&dir, &next, &events);
    let row = |order_client_id: &OrderClientId, order_type| OrderStatusReport {
        side: -1,
        order_type,
        ..report(order_client_id, OrderStatus::Accepted)
    };
    let rows = vec![
        row(&take_profit, vike_model::OrderType::Limit),
        row(&stop_loss, vike_model::OrderType::Stop),
    ];
    run(&mut core, rows, Vec::new());
    assert!(
        core.hot.engine.registry[&vike_order_sessions::test_support::key(stop_loss.as_str())]
            .status
            .is_live(),
        "precondition: adopted"
    );

    list_act(&mut core, &next, ListAct::Cancel(sid(2)));
    assert_eq!(
        core.hot.engine.client.cancels,
        vec![stop_loss],
        "the leg its id names, and no other"
    );
    assert!(
        core.hot.engine.registry[&vike_order_sessions::test_support::key(take_profit.as_str())]
            .status
            .is_live(),
        "the other leg rests on"
    );
}

/// 28 — **A list placed after a restart, before any pass, is new orders beside the restored legs** (decision 0313,
/// В1(a): nothing is refused): both legs reach the venue client under the mount's next ids (3 and 4), nothing is
/// denied, and the restored legs keep ids 1 and 2 and their collection rows.
#[test]
fn a_list_placed_after_a_restart_is_new_orders_beside_the_restored_legs() {
    let dir = Scratch::reserved("vco-restore-list-held");
    let (take_profit, stop_loss, next, events) = rest_list(&dir);
    let mut core = restart_list(&dir, &next, &events);

    assert_eq!(list_act(&mut core, &next, ListAct::Place), 2, "both legs reach the venue client");
    assert!(
        !heard(&events).iter().any(|(kind, _)| kind.starts_with("Denied")),
        "{:?}",
        heard(&events)
    );
    assert!(
        leg_order_client_id(&core, sid(3)).is_some()
            && leg_order_client_id(&core, sid(4)).is_some()
    );
    assert_eq!(
        leg_order_client_id(&core, sid(1)),
        Some(take_profit),
        "the restored legs keep their ids"
    );
    assert_eq!(leg_order_client_id(&core, sid(2)), Some(stop_loss));
    assert_eq!(core.cold.restored_orders.len(), 2, "still unjudged");
}
