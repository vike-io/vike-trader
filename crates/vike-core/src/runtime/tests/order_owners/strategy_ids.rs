//! Strategy order ids (decision 0313): every quote a new id, a cancel reaches the one its id names, and the id floor survives a restart.

use super::*;
use vike_order_sessions::OrderSessions;

/// Publish `Submitted`, `Accepted` and `Canceled` for `order_client_id` into the primary engine, so the
/// registry holds it TERMINAL without `dispatch_applied_fills` having run (its id stays filed).
fn kill_in_registry(
    core: &mut CoreThread<RecordingClient<OrderSessions>>,
    order_client_id: &OrderClientId,
) {
    let id = || order_client_id.clone();
    core.hot.bus.publish(
        Event::OrderSubmitted(OrderSubmitted {
            order_client_id: vike_order_sessions::test_support::key(id().as_str()),
            timestamp: 1,
        }),
        &mut core.hot.engine,
    );
    core.hot.bus.publish(
        Event::OrderAccepted(OrderAccepted {
            order_client_id: vike_order_sessions::test_support::key(id().as_str()),
            venue_order_id: None,
            timestamp: 2,
        }),
        &mut core.hot.engine,
    );
    core.hot.bus.publish(
        Event::OrderCanceled(OrderCanceled {
            order_client_id: vike_order_sessions::test_support::key(id().as_str()),
            timestamp: 3,
            error: None,
            cause: vike_model::events::CancelCause::Venue,
            filled_qty: None,
        }),
        &mut core.hot.engine,
    );
}

/// Tell the mount behind `next` to quote or cancel (`side`, as [`NextQuote`]) and return how many
/// orders reached the venue client: a refused quote leaves it at zero.
fn submitted_by(
    core: &mut CoreThread<RecordingClient<OrderSessions>>,
    next: &NextQuote,
    side: i32,
) -> usize {
    let before = core.hot.engine.client.submissions.len();
    *next.lock().unwrap() = Some(side);
    core.drive_strategy_feed_status(vike_model::Venue::Sim, "BTCUSDT".into(), FeedStatus::Live);
    core.hot.engine.client.submissions.len() - before
}

/// 14 — **Every quote is a new order under a new id, and a cancel reaches the one its id names** (decision 0313:
/// nothing is refused for a working order, nothing is re-pointed). The first quote takes id 1; a second quote while the
/// first works reaches the venue client as a new order under id 2, the first still filed under 1. A cancel of id 2
/// sends the cancel of that order alone. Once its terminal is delivered id 2 names nothing, id 1 still names the first
/// order, and the next quote takes id 3.
#[test]
fn a_second_quote_is_a_new_order_under_a_new_id_and_a_cancel_reaches_the_one_its_id_names() {
    let dir = Scratch::reserved("vco-owners-overwrite");
    let (nb, h) = (cell(), heard());
    let mut core = assembled(config_on(&dir, vec![owner("B", "maker-b", &nb, &h)]));

    let first = quote(&mut core, &nb, 1);
    assert_eq!(
        core.id_named(0, sid(1)).as_deref(),
        Some(first.as_str()),
        "the first quote is id 1"
    );

    assert_eq!(submitted_by(&mut core, &nb, 1), 1, "the second quote reaches the client");
    let second = core.hot.engine.client.submissions.last().unwrap().order_client_id;
    assert_ne!(first, vike_order_sessions::test_support::name(second), "as a new order");
    assert!(
        core.hot.engine.registry[&vike_order_sessions::test_support::key(first.as_str())]
            .status
            .is_live(),
        "the first one works on"
    );
    assert_eq!(core.id_named(0, sid(1)).as_deref(), Some(first.as_str()), "under its own id");
    assert_eq!(
        core.id_named(0, sid(2)).as_deref(),
        Some(vike_order_sessions::test_support::name(second).as_str()),
        "the second under 2"
    );

    assert_eq!(submitted_by(&mut core, &nb, 0), 0, "a cancel of id 2");
    assert_eq!(
        core.hot.engine.client.cancels,
        vec![vike_order_sessions::test_support::name(second).to_string()],
        "reaches its order alone"
    );

    kill_in_registry(&mut core, &vike_order_sessions::test_support::name(second));
    core.dispatch_applied_fills();
    assert_eq!(core.id_named(0, sid(2)), None, "its terminal retired id 2");
    assert_eq!(core.id_named(0, sid(1)).as_deref(), Some(first.as_str()), "id 1 is untouched");
    let third = quote(&mut core, &nb, 1);
    assert_eq!(core.id_named(0, sid(3)).as_deref(), Some(third.as_str()), "the next quote is id 3");
}

/// 14b — **WHEN the engine marks an order `PendingCancel`: never for a cancel it sends** (decision 0277's step 6).
/// `Engine::cancel_order_with_intent` sends the cancel and leaves the order's status as it was, and the venue's answer
/// (`OrderCanceled`) takes it straight to `Canceled`; only a reconcile report seeding the venue's own word puts an
/// order there. The id names the order until that terminal is delivered.
#[test]
fn a_cancel_marks_no_order_pending_cancel_and_its_terminal_retires_the_id() {
    let dir = Scratch::reserved("vco-owners-pending-cancel");
    let (nb, h) = (cell(), heard());
    let mut core = assembled(config_on(&dir, vec![owner("B", "maker-b", &nb, &h)]));
    let first = quote(&mut core, &nb, 1);
    let id = || first.clone();
    core.hot.bus.publish(
        Event::OrderSubmitted(OrderSubmitted {
            order_client_id: vike_order_sessions::test_support::key(id().as_str()),
            timestamp: 1,
        }),
        &mut core.hot.engine,
    );
    core.hot.bus.publish(
        Event::OrderAccepted(OrderAccepted {
            order_client_id: vike_order_sessions::test_support::key(id().as_str()),
            venue_order_id: None,
            timestamp: 2,
        }),
        &mut core.hot.engine,
    );
    assert_eq!(
        core.hot.engine.registry[&vike_order_sessions::test_support::key(first.as_str())].status,
        OrderStatus::Accepted,
        "precondition: rests"
    );

    assert_eq!(submitted_by(&mut core, &nb, 0), 0, "a cancel by id");
    assert_eq!(core.hot.engine.client.cancels, vec![first.clone()], "the cancel was SENT");
    assert_eq!(
        core.hot.engine.registry[&vike_order_sessions::test_support::key(first.as_str())].status,
        OrderStatus::Accepted,
        "and marked nothing"
    );
    assert_eq!(
        core.id_named(0, q_id()).as_deref(),
        Some(first.as_str()),
        "its id names it until the venue answers"
    );

    core.hot.bus.publish(
        Event::OrderCanceled(OrderCanceled {
            order_client_id: vike_order_sessions::test_support::key(id().as_str()),
            timestamp: 3,
            error: None,
            cause: vike_model::events::CancelCause::Venue,
            filled_qty: None,
        }),
        &mut core.hot.engine,
    );
    assert_eq!(
        core.hot.engine.registry[&vike_order_sessions::test_support::key(first.as_str())].status,
        OrderStatus::Canceled,
        "never PendingCancel"
    );
    core.dispatch_applied_fills();
    assert_eq!(core.id_named(0, q_id()), None, "its terminal retired the id");
}

/// 14c — **A cancel the venue REFUSES leaves the id naming its order** (the owner's ruling "A" of 2026-11-12). The
/// order works on after an `OrderCancelRejected`, which is no terminal, so the strategy's id still names it once the
/// refusal is delivered (`drain_delivered`, after the message, as `handle` runs it).
#[test]
fn a_refused_cancel_leaves_the_id_naming_its_order() {
    let dir = Scratch::reserved("vco-owners-cancel-rejected");
    let (nb, h) = (cell(), heard());
    let mut core = assembled(config_on(&dir, vec![owner("B", "maker-b", &nb, &h)]));
    let first = quote(&mut core, &nb, 1);
    let id = || first.clone();
    core.hot.bus.publish(
        Event::OrderSubmitted(OrderSubmitted {
            order_client_id: vike_order_sessions::test_support::key(id().as_str()),
            timestamp: 1,
        }),
        &mut core.hot.engine,
    );
    core.hot.bus.publish(
        Event::OrderAccepted(OrderAccepted {
            order_client_id: vike_order_sessions::test_support::key(id().as_str()),
            venue_order_id: None,
            timestamp: 2,
        }),
        &mut core.hot.engine,
    );
    assert_eq!(submitted_by(&mut core, &nb, 0), 0, "a cancel by id");
    assert_eq!(
        core.hot.engine.client.cancels,
        vec![first.clone()],
        "precondition: the cancel was sent"
    );

    core.hot.bus.publish(
        Event::OrderCancelRejected(vike_model::events::OrderCancelRejected {
            order_client_id: vike_order_sessions::test_support::key(id().as_str()),
            timestamp: 3,
            error: None,
        }),
        &mut core.hot.engine,
    );
    core.dispatch_applied_fills();
    core.drain_delivered();
    assert!(
        core.hot.engine.registry[&vike_order_sessions::test_support::key(first.as_str())]
            .status
            .is_live(),
        "precondition: the order works on"
    );
    assert_eq!(core.id_named(0, q_id()).as_deref(), Some(first.as_str()), "the order keeps its id");
}

/// 15 — **After a restart a fresh quote takes an id ABOVE the restored one** (decision 0313: the slot's counter
/// resumed above every id the file names for its mount). The restored order stays filed under id 1 and the fresh
/// quote is a new order under id 2: nothing is refused and nothing is re-pointed, before any reconcile pass has run.
#[test]
fn a_fresh_quote_after_a_restart_takes_an_id_above_the_restored_one() {
    let dir = Scratch::reserved("vco-owners-overwrite-restored");
    let (nb, h) = (cell(), heard());
    let mut first = assembled(config_on(&dir, vec![owner("B", "maker-b", &nb, &h)]));
    let old = quote(&mut first, &nb, 1);
    drop(first);

    let mut second = assembled(config_on(&dir, vec![owner("B", "maker-b", &nb, &h)]));
    assert_eq!(second.id_named(0, q_id()).as_deref(), Some(old.as_str()), "precondition: restored");
    let fresh = quote(&mut second, &nb, 1);
    assert_ne!(fresh, old, "a new order");
    assert_eq!(second.id_named(0, sid(2)).as_deref(), Some(fresh.as_str()), "under id 2");
    assert_eq!(
        second.id_named(0, q_id()).as_deref(),
        Some(old.as_str()),
        "the restored one keeps 1"
    );
}

/// 15b — **A forgotten line cannot lower a mount's ids** (decision 0313: the floor never shrinks). A line naming id 41
/// of B, then its `forget`: no order is restored, yet B's counter resumes above 41, so its next quote is id 42 and never
/// an id a strategy may still hold from before the restart.
#[test]
fn a_forgotten_line_cannot_lower_a_mounts_ids() {
    let dir = Scratch::created("vco-owners-floor-forgotten");
    let (nb, h) = (cell(), heard());
    std::fs::write(
        dir.join(ORDER_OWNERS_FILE),
        format!(
            "{{\"kind\":\"own\",\"order_client_id\":\"old-41\",\"mount_id\":\"maker_b\",\"ts\":{NOW},\"oid\":41}}\n\
             {{\"kind\":\"forget\",\"order_client_id\":\"old-41\"}}\n"
        ),
    )
    .unwrap();
    let mut second = assembled(config_on(&dir, vec![owner("B", "maker-b", &nb, &h)]));
    assert_eq!(second.mount_of_name(&oid("old-41")), None, "precondition: forgotten");
    assert_eq!(second.ids_count(), 0, "nothing filed");
    assert_eq!(
        second.hot.mount_order_ids[0].last(),
        Some(sid(41)),
        "the floor survives the forget"
    );
    let fresh = quote(&mut second, &nb, 1);
    assert_eq!(second.id_named(0, sid(42)).as_deref(), Some(fresh.as_str()), "the next id is 42");
}

/// A mount whose first feed status spends its ids through 41 and buffers nothing (a refused sandboxed reply's spend,
/// `LiveBroker::spend_order_ids_through`), and whose every later one quotes a buy.
struct Spender {
    told: usize,
}

impl Strategy<LiveBroker<'_>> for Spender {
    fn on_feed_status(&mut self, broker: &mut LiveBroker, _status: FeedStatus) {
        self.told += 1;
        if self.told == 1 {
            broker.spend_order_ids_through(sid(41));
        } else {
            let limit = vike_model::OrderPlacement::Limit { price: 100.0 };
            vike_model::OrderBroker::place(broker, SymbolId::OWN, "q", 1, 1.0, limit, false);
        }
    }
}

/// 15c — **Ids a hook spent and buffered nothing for reach the mount's counter** (decision 0313): a hook that only
/// spends through 41 is not a quiet one, so its drain takes the counter back, and the mount's next order is id 42,
/// never an id its strategy heard `Rejected`.
#[test]
fn ids_a_hook_spent_without_buffering_reach_the_mounts_counter() {
    let dir = Scratch::reserved("vco-owners-spent-quiet");
    let (nb, h) = (cell(), heard());
    let mount =
        Mount { strategy: Box::new(Spender { told: 0 }).into(), ..owner("B", "maker-b", &nb, &h) };
    let mut core = assembled(config_on(&dir, vec![mount]));
    core.drive_strategy_feed_status(vike_model::Venue::Sim, "BTCUSDT".into(), FeedStatus::Live);
    assert!(core.hot.engine.client.submissions.is_empty(), "the spend sent nothing");
    assert_eq!(
        core.hot.mount_order_ids[0].last(),
        Some(sid(41)),
        "its drain took the counter back"
    );
    core.drive_strategy_feed_status(vike_model::Venue::Sim, "BTCUSDT".into(), FeedStatus::Live);
    assert_eq!(core.hot.engine.client.submissions.len(), 1, "the quote reached the venue client");
    assert!(core.id_named(0, sid(42)).is_some(), "under id 42");
}
