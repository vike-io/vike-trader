//! The take's paths its parent suite does not reach, each pinning TODAY's behaviour: a taken
//! `cancel_first_cancel_not_out` move, an emulated parent with a live child, a `MarketExit` end to end, a modify
//! row on a venue other than oanda, and a mount's take beside a move of its own and one of another owner's.

use super::*;

/// **`cancel_first_cancel_not_out` taken**: the venue refused the move's cancel, so its old take-profit sell 2 000
/// stands, and a flatten leaves no room for it. The take cancels it once, before the leg, and withdraws the move, whose
/// fall would place the replacement: the move then sends and places nothing.
#[test]
fn cancel_first_cancel_not_out_taken_is_cancelled_once_and_withdrawn() {
    let mut c = oanda_take_profit_moving(2_000.0);
    venue_refuses_cancel(&mut c, key("tp"));
    flatten(&mut c, Venue::Oanda, "EUR_USD", WEDNESDAY_NOON);
    let log = &c.hot.engine.client.log;
    assert_eq!(log.len(), 4, "{log:?}");
    assert_eq!(
        log[..3],
        ["submit tp", "cancel tp", "cancel tp"],
        "the take's, before the leg: {log:?}"
    );
    assert_leg(&c, 10_000.0);
    assert_eq!(named(&c, TAKEN), "tp");
    c.drive_modifies(WEDNESDAY_NOON + 1);
    let log = &c.hot.engine.client.log;
    assert_eq!(log.len(), 4, "the withdrawn move sends and places nothing: {log:?}");
    assert!(c.cold.modifies.is_empty(), "the move is withdrawn");
}

/// **An emulated parent's live child goes with its parent**: a pegged sell 3 on bybit (the core works it) placed its
/// child limit at a touch, and the venue accepted it. The walk skips the child; the flatten parks the parent and
/// cancels the child once, before the leg, and names the parent alone.
#[test]
fn a_flatten_parks_an_emulated_parent_and_cancels_its_live_child_once() {
    let mut c = core_on(Venue::Bybit, "BTCUSDT");
    hold(&mut c, Venue::Bybit, "BTCUSDT", 5.0);
    let pegged = OrderRequest {
        venue: Venue::Bybit,
        symbol: "BTCUSDT".into(),
        side: -1,
        qty: 3.0,
        order_type: OrderType::Pegged,
        peg: Some(vike_model::OrderPeg { anchor: vike_model::OrderPegAnchor::Best, offset: 0.0 }),
        ..Default::default()
    };
    let parent = c.apply_intent(OrderIntent::Submit(Box::new(pegged)), 0).pop().expect("its id");
    c.hot.engine.price_board.set_quote(
        InstrumentKey::new(Venue::Bybit, "BTCUSDT"),
        100.0,
        101.0,
        1,
    );
    c.drive_emulated(1);
    let log = &c.hot.engine.client.log;
    assert_eq!(log.len(), 1, "PREMISE: the child is placed: {log:?}");
    let shown = log[0].strip_prefix("submit ").expect("the child").to_string();
    let child = c.hot.engine.client.sent[0].order_client_id;
    venue_says(
        &mut c,
        (&vike_order_sessions::test_support::name(child), "bybit", "BTCUSDT"),
        (-1, 0.0),
        2,
    );
    let n = c.emulated_parent_named(&parent).expect("PREMISE: the core works the parent");
    assert_eq!(c.cold.emulated.working.get(n).and_then(|p| p.child), Some(child), "PREMISE");
    flatten(&mut c, Venue::Bybit, "BTCUSDT", WEDNESDAY_NOON);
    let log = &c.hot.engine.client.log;
    assert_eq!(log.len(), 3, "{log:?}");
    assert_eq!(log[1], format!("cancel {shown}"), "the child leaves before the leg: {log:?}");
    assert_leg(&c, 5.0);
    assert_eq!(named(&c, TAKEN), parent.as_str(), "the parent names it, never its child");
    assert!(c.close_parked(n), "the parent is parked, not ended");
}

/// **A `MarketExit` reaches the take with its cancels out**: its mass cancel goes first, so the take-profit sell 5
/// beside the long 5 reaches the take leaving. The take WATCHES it, sends no second cancel and names nothing taken.
/// The leg fills and the venue refuses the mass cancel's cancel: the settle cancels the take-profit again and names it.
#[test]
fn a_market_exit_reaches_the_take_with_its_cancels_out_and_watches_them() {
    let mut c = core_on(Venue::Binance, "BTCUSDT");
    hold(&mut c, Venue::Binance, "BTCUSDT", 5.0);
    rest_sell(&mut c, (Venue::Binance, "BTCUSDT"), "tp", (OrderType::Limit, 5.0, false));
    let tp = vike_order_sessions::test_support::name(key("tp"));
    venue_says(&mut c, (&tp, "binance", "BTCUSDT"), (-1, 0.0), 2);
    c.apply_intent(OrderIntent::MarketExit { venue: None, account: None }, WEDNESDAY_NOON);
    let log = &c.hot.engine.client.log;
    assert_eq!(log.len(), 3, "{log:?}");
    assert_eq!(log[1], "cancel tp", "the mass cancel's, before the leg: {log:?}");
    assert_leg(&c, 5.0);
    assert!(said_note(&c, TAKEN).is_empty(), "nothing taken: {:?}", c.hot.recent);
    assert_eq!(c.cold.takes.len(), 1, "the take watches the take-profit");
    let leg = leg_name(&c);
    venue_says(&mut c, (&leg, "binance", "BTCUSDT"), (-1, 5.0), 4);
    venue_refuses_cancel(&mut c, key("tp"));
    c.settle_takes(WEDNESDAY_NOON + 1);
    assert_eq!(tp_cancels(&c), 2, "cancelled again: {:?}", c.hot.engine.client.log);
    assert_eq!(named(&c, CANCEL_REFUSED), "tp");
    assert!(c.cold.takes.is_empty());
}

/// **`cancel_first_to_place` on binance**, which moves no stop in place: an unflagged stop-loss sell 5 beside a long 5,
/// accepted, its trigger moved from 90 to 85. Its cancel is out, so the take only watches the old order; it counts the
/// replacement still to place and withdraws the move, so nothing goes after the leg once that cancel lands.
#[test]
fn cancel_first_to_place_on_binance_is_withdrawn_by_a_flatten() {
    let mut c = core_on(Venue::Binance, "BTCUSDT");
    hold(&mut c, Venue::Binance, "BTCUSDT", 5.0);
    rest_sell(&mut c, (Venue::Binance, "BTCUSDT"), "sl", (OrderType::Stop, 5.0, false));
    let sl = vike_order_sessions::test_support::name(key("sl"));
    venue_says(&mut c, (&sl, "binance", "BTCUSDT"), (-1, 0.0), 2);
    let modify = OrderIntent::Modify {
        order_client_id: key("sl"),
        new_qty: None,
        new_price: None,
        new_trigger_price: Some(85.0),
    };
    c.apply_intent(modify, WEDNESDAY_NOON - 1);
    assert_eq!(c.hot.engine.client.log, ["submit sl", "cancel sl"], "PREMISE: cancel-first");
    assert_eq!(c.cold.modifies.len(), 1, "PREMISE: the move is in flight");
    flatten(&mut c, Venue::Binance, "BTCUSDT", WEDNESDAY_NOON);
    assert_leg(&c, 5.0);
    let log = &c.hot.engine.client.log;
    assert_eq!(log.len(), 3, "its cancel is not sent twice: {log:?}");
    venue_cancels(&mut c, key("sl"));
    c.drive_modifies(WEDNESDAY_NOON + 1);
    let log = &c.hot.engine.client.log;
    assert_eq!(log.len(), 3, "no replacement after the leg: {log:?}");
    assert!(c.cold.modifies.is_empty(), "the move is withdrawn");
    assert_eq!(named(&c, TAKEN), "sl");
}

/// **A mount's take counts and withdraws only its own move** (decision 0249; `take_resting_closes`'s `moves`): on
/// binance, which moves no stop in place, two unflagged stop-loss sells beside the account's long 10 move their
/// triggers, cancel-first: `sl` 6, mount 0's (its share the long 6), and `op` 4, the operator's. Mount 0's close of
/// its 6 (the latch's: `owner` the mount) leaves no room, so it takes its own move, withdrawn, and names `sl` alone;
/// the operator's move is neither counted nor withdrawn, and places its replacement once its cancel lands.
#[test]
fn a_mounts_take_withdraws_its_own_move_and_leaves_another_owners() {
    struct Idle;
    impl vike_model::Strategy<crate::runtime::LiveBroker<'_>> for Idle {}
    let mount = crate::testkit::mount_of(Venue::Binance, "BTCUSDT", "1m", Box::new(Idle));
    let config = CoreConfig { strategy: Some(mount), ..CoreConfig::default() };
    let mut c =
        core_of(engine_on(Venue::Binance, "BTCUSDT", LogClient::default()), Vec::new(), config);
    hold(&mut c, Venue::Binance, "BTCUSDT", 10.0);
    c.hot.mount_attribution[0] =
        vike_execution::MountAttribution { size: 6.0, average_price: 100.0, ..Default::default() };
    for (id, qty) in [("sl", 6.0), ("op", 4.0)] {
        rest_sell(&mut c, (Venue::Binance, "BTCUSDT"), id, (OrderType::Stop, qty, false));
        let order = vike_order_sessions::test_support::name(key(id));
        venue_says(&mut c, (&order, "binance", "BTCUSDT"), (-1, 0.0), 2);
        if id == "sl" {
            c.set_mount_of_key(key(id), 0);
        }
        let modify = OrderIntent::Modify {
            order_client_id: key(id),
            new_qty: None,
            new_price: None,
            new_trigger_price: Some(85.0),
        };
        c.apply_intent(modify, WEDNESDAY_NOON - 1);
    }
    let log = &c.hot.engine.client.log;
    assert_eq!(log[..], ["submit sl", "cancel sl", "submit op", "cancel op"], "PREMISE: {log:?}");
    assert_eq!(c.cold.modifies.len(), 2, "PREMISE: both moves are in flight");
    let req = OrderRequest {
        venue: Venue::Binance,
        symbol: "BTCUSDT".into(),
        side: -1,
        qty: 6.0,
        order_type: OrderType::Market,
        reduce_only: true,
        timestamp: WEDNESDAY_NOON,
        ..Default::default()
    };
    let route = (EngineRoute::Mount(0), Some(0));
    let _ = c.send_close(0, req, route, vike_model::OrderCancelIntent::Unspecified, WEDNESDAY_NOON);
    assert_leg(&c, 6.0);
    assert_eq!(
        c.hot.engine.client.log.len(),
        5,
        "no cancel sent twice: {:?}",
        c.hot.engine.client.log
    );
    assert_eq!(named(&c, TAKEN), "sl");
    venue_cancels(&mut c, key("sl"));
    venue_cancels(&mut c, key("op"));
    c.drive_modifies(WEDNESDAY_NOON + 1);
    let log = &c.hot.engine.client.log;
    assert_eq!(log.len(), 6, "one replacement, the operator's: {log:?}");
    let replacement = c.hot.engine.client.sent.last().expect("the replacement");
    assert_eq!((replacement.qty, replacement.trigger_price), (4.0, Some(85.0)), "{replacement:?}");
    assert_eq!(c.cold.modifies.len(), 1, "the operator's move awaits its replacement's answer");
}
