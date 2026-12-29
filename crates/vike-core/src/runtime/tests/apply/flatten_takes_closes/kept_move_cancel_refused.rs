//! **A move the take KEPT whose old order's cancel the venue refuses afterwards** (hole (а)): a partial close of 5 000
//! of the oanda long 10 000 keeps a move it counts at what its replacement will leave. The move's cancel of its old
//! order is then refused, and the move gives up with the old order resting (`CancelUnconfirmed`, `OldNotCancelled`).
//! The take WATCHES that old order (`OrderTakeClose::watched`: its move is cancelling it), so its settle cancels it
//! again, after a restart too (the watch rides the take's row). Each test asserts that once the venue grants every
//! cancel the core sends, what rests on the close's side is no more than the long still open; a replace-first pair's
//! also that a refused replacement leaves the old order, the take-profit the take counted.

use super::*;
use vike_execution::modify::{CANCEL_GIVE_UP_MS, CANCEL_WAIT_MS};

/// One drain-loop boundary at `now`, in `run_loop.rs`'s order: the modifies, then the takes.
fn boundary(c: &mut CoreThread<LogClient>, now: i64) {
    c.drive_modifies(now);
    c.settle_takes(now);
}

/// The long still open on oanda EUR_USD.
fn long_open(c: &CoreThread<LogClient>) -> f64 {
    let book = (InstrumentKey::new(Venue::Oanda, "EUR_USD"), PositionSide::Both);
    c.hot.engine.account.positions.get(&book).map_or(0.0, |p| p.size)
}

/// Long past every wait: a modify's give-up and a take's bound.
fn late() -> i64 {
    WEDNESDAY_NOON + CANCEL_GIVE_UP_MS + 2 * bound()
}

/// From `now`, three boundaries, after each the venue granting every cancel still out: what then rests on the close's
/// side (the live EUR_USD sells, the leg aside), and the long still open.
fn rests_once_cancels_land(c: &mut CoreThread<LogClient>, now: i64) -> (f64, f64) {
    for at in now..now + 3 {
        boundary(c, at);
        let out: Vec<OrderIdKey> = (c.hot.engine.registry.live_numbered())
            .map(|(_, key, _)| key)
            .filter(|&key| c.cancel_out(0, key))
            .collect();
        for key in out {
            venue_cancels(c, key);
        }
    }
    let rests: f64 = (c.hot.engine.registry.live_numbered())
        .filter(|(_, _, mo)| {
            mo.status.is_live()
                && mo.request.side == -1
                && mo.request.order_type != OrderType::Market
        })
        .map(|(_, _, mo)| mo.request.qty - mo.filled_qty)
        .sum();
    (rests, long_open(c))
}

/// The close of 5 000 sent and filled whole: the long 5 000 left.
fn close_half(c: &mut CoreThread<LogClient>) {
    oanda_close(c, 5_000.0);
    assert_leg(c, 5_000.0);
    let leg = leg_name(c);
    venue_says(c, (&leg, "oanda", "EUR_USD"), (-1, 5_000.0), 4);
    assert_eq!(long_open(c), 5_000.0, "PREMISE: the long 5 000 left");
}

/// What rests once every cancel lands is no more than the long open.
fn assert_no_more_than_open(c: &mut CoreThread<LogClient>) {
    let (rests, open) = rests_once_cancels_land(c, late());
    assert!(
        rests <= open + 1e-9,
        "{rests} rests against a long {open}: {:?}",
        c.hot.engine.client.log
    );
}

/// **`new_first_pair`, its replacement unanswered** (`8f46920815`'s repro): a FLAGGED take-profit sell 4 000 moved to
/// 3 000 replace-first, and a close of 5 000 while the replacement is unanswered. The take counts the pair at 4 000,
/// keeps it and watches the old order with its replacement. The venue answers the replacement, the move cancels the old
/// order, the venue refuses that cancel, and after `CANCEL_WAIT_MS` the move ends `OldNotCancelled` with both resting:
/// the take cancels the 4 000 again, and the 3 000 protects the long 5 000.
#[test]
fn new_first_pair_kept_then_its_old_orders_cancel_refused_rests_no_more_than_is_open() {
    let (mut c, _, key_new) = oanda_take_profit_replacing_at(4_000.0, Some(3_000.0));
    close_half(&mut c);
    boundary(&mut c, WEDNESDAY_NOON + 1);
    let new = vike_order_sessions::test_support::name(key_new);
    venue_says(&mut c, (&new, "oanda", "EUR_USD"), (-1, 3_000.0), 2);
    boundary(&mut c, WEDNESDAY_NOON + 2);
    assert!(c.cancel_out(0, key("tp")), "PREMISE: the old order's cancel is out");
    venue_refuses_cancel(&mut c, key("tp"));
    boundary(&mut c, WEDNESDAY_NOON + 3);
    boundary(&mut c, WEDNESDAY_NOON + 3 + CANCEL_WAIT_MS);
    assert!(c.cold.modifies.is_empty(), "PREMISE: the move ended");
    let log = c.hot.engine.client.log.clone();
    assert_eq!(rests_once_cancels_land(&mut c, late()), (3_000.0, 5_000.0), "{log:?}");
}

/// **`new_first_pair`, its replacement REFUSED** (the pair's protection side): the take-profit sell 4 000 moved to
/// 3 000 replace-first and the close of 5 000 above, the take watching the pair. The venue refuses the replacement, so
/// the move ends `NewRefused` and the old 4 000 is the one take-profit left, the one the take counted: the take leaves
/// it.
#[test]
fn new_first_pair_kept_then_its_replacement_refused_keeps_the_old_order() {
    let (mut c, _, key_new) = oanda_take_profit_replacing_at(4_000.0, Some(3_000.0));
    close_half(&mut c);
    assert_eq!(c.cold.takes.len(), 1, "PREMISE: the take watches the pair");
    boundary(&mut c, WEDNESDAY_NOON + 1);
    venue_rejects(&mut c, key_new);
    boundary(&mut c, WEDNESDAY_NOON + 2);
    assert!(c.cold.modifies.is_empty(), "PREMISE: the move ended");
    assert!(c.cold.takes.is_empty(), "PREMISE: the take settled");
    let log = c.hot.engine.client.log.clone();
    assert_eq!(cancels_of(&c, "tp"), 0, "the take leaves the old order: {log:?}");
    assert_eq!(rests_once_cancels_land(&mut c, late()), (4_000.0, 5_000.0), "{log:?}");
}

/// **`cancel_first_to_place` on a SHRINK**: an unflagged take-profit sell 6 000 moved to 3 000 cancel-first, its cancel
/// out, and a close of 5 000. The take counts the replacement still to place at 3 000, keeps it, and watches the
/// leaving old order. The venue refuses that cancel: the take cancels the 6 000 again.
#[test]
fn cancel_first_to_place_kept_on_a_shrink_then_its_cancel_refused_rests_no_more_than_is_open() {
    let mut c = oanda_take_profit_moved(6_000.0, false, Some(3_000.0));
    assert_eq!(c.hot.engine.client.log, ["submit tp", "cancel tp"], "PREMISE: cancel-first");
    close_half(&mut c);
    boundary(&mut c, WEDNESDAY_NOON + 1);
    assert!(c.cancel_out(0, key("tp")), "PREMISE: the old order's cancel is out");
    venue_refuses_cancel(&mut c, key("tp"));
    boundary(&mut c, WEDNESDAY_NOON + 2);
    boundary(&mut c, WEDNESDAY_NOON + 2 + CANCEL_GIVE_UP_MS);
    assert!(c.cold.modifies.is_empty(), "PREMISE: the move ended");
    assert_no_more_than_open(&mut c);
}

/// **`waiting_for_its_mount` on a SHRINK, resumed**: a restart resumed the move of a take-profit sell 6 000 down to
/// 3 000, a pass adopted the old order, which stands, and a close of 5 000 comes first. The take counts the planned
/// 3 000, keeps it, sends the old order nothing and watches it. The next boundary sends its cancel again, the venue
/// refuses it: the take cancels the 6 000 again.
#[test]
fn waiting_for_its_mount_kept_on_a_shrink_then_its_cancel_refused_rests_no_more_than_is_open() {
    let mut c = core_on(Venue::Oanda, "EUR_USD");
    hold(&mut c, Venue::Oanda, "EUR_USD", 10_000.0);
    oanda_rest_take_profit(&mut c, "tp", 6_000.0);
    let row = kept_move(&c, 3_000.0, None);
    c.restore_modifies(vec![row]);
    assert_eq!(c.cold.modifies.len(), 1, "PREMISE: resumed in flight");
    close_half(&mut c);
    boundary(&mut c, WEDNESDAY_NOON + 1);
    assert!(c.cancel_out(0, key("tp")), "PREMISE: the old order's cancel is out");
    venue_refuses_cancel(&mut c, key("tp"));
    boundary(&mut c, WEDNESDAY_NOON + 2);
    boundary(&mut c, WEDNESDAY_NOON + 2 + CANCEL_GIVE_UP_MS);
    assert!(c.cold.modifies.is_empty(), "PREMISE: the move ended");
    assert_no_more_than_open(&mut c);
}

/// **`waiting_for_its_mount` on a SHRINK, still WAITING for its mount** (`CoreCold::pending_modifies`): a `Snapshot`
/// kept the move of a take-profit sell 6 000 down to 3 000, a pass adopted the old order, which stands, and a close of
/// 5 000 comes before the mount binds. The take counts the planned 3 000, keeps the move and watches the old order.
/// The bind resumes it, its first boundary sends the cancel again, the venue refuses it: the take cancels the 6 000
/// again.
#[test]
fn waiting_for_its_mount_pending_kept_on_a_shrink_then_refused_rests_no_more_than_is_open() {
    use crate::runtime::apply::modify::OrderStageModify;
    let mut c = core_on(Venue::Oanda, "EUR_USD");
    hold(&mut c, Venue::Oanda, "EUR_USD", 10_000.0);
    oanda_rest_take_profit(&mut c, "tp", 6_000.0);
    let row = kept_move(&c, 3_000.0, Some("rt_m"));
    let waits = OrderStageModify::Restored { gone: false };
    c.cold.pending_modifies.with(&mut c.rare, |p| p.push((row, waits)));
    close_half(&mut c);
    assert_eq!(c.cold.pending_modifies.len(), 1, "PREMISE: the move is kept, waiting");
    // the bind (`resume_pending_modifies`): its door is found (here the engine's own, this core mounts nothing)
    c.cold.pending_modifies.as_mut_slice()[0].0.mount_id = None;
    c.resume_pending_modifies();
    boundary(&mut c, WEDNESDAY_NOON + 1);
    assert!(c.cancel_out(0, key("tp")), "PREMISE: the old order's cancel is out");
    venue_refuses_cancel(&mut c, key("tp"));
    boundary(&mut c, WEDNESDAY_NOON + 2);
    boundary(&mut c, WEDNESDAY_NOON + 2 + CANCEL_GIVE_UP_MS);
    let ended = c.cold.modifies.is_empty() && c.cold.pending_modifies.is_empty();
    assert!(ended, "PREMISE: the move ended");
    assert_no_more_than_open(&mut c);
}

/// **The take's cancel granted, the kept move places its replacement** (#4749's review): the `cancel_first_to_place`
/// shrink above, the move's cancel refused, and the take's settle cancels the 6 000 again. The venue grants that
/// cancel before the move gives up, so the move, still in flight, places its 3 000: the long left is protected, not
/// only not reversed.
#[test]
fn cancel_first_to_place_kept_on_a_shrink_places_its_replacement_once_the_takes_cancel_lands() {
    let mut c = oanda_take_profit_moved(6_000.0, false, Some(3_000.0));
    close_half(&mut c);
    boundary(&mut c, WEDNESDAY_NOON + 1);
    venue_refuses_cancel(&mut c, key("tp"));
    boundary(&mut c, WEDNESDAY_NOON + 2);
    assert_eq!(cancels_of(&c, "tp"), 2, "PREMISE: the take cancels it again");
    venue_cancels(&mut c, key("tp"));
    boundary(&mut c, WEDNESDAY_NOON + 3);
    let new = c.hot.engine.client.sent.last().expect("the replacement").clone();
    assert!(new.order_client_id != key("tp") && new.qty == 3_000.0, "the replacement: {new:?}");
    let name = vike_order_sessions::test_support::name(new.order_client_id);
    venue_says(&mut c, (&name, "oanda", "EUR_USD"), (-1, 0.0), 2);
    assert_eq!(rests_once_cancels_land(&mut c, late()), (3_000.0, 5_000.0), "protected");
}

/// **A restart keeps a kept move** (#4749's review): the `cancel_first_to_place` shrink above, its cancel out, kept
/// by the close of 5 000 and watched; the take and the move ride the `Snapshot`, and the node restarts before the
/// close ends. The take's row does not name the move's old order among its venue orders (its watch rides apart), so
/// the boot resumes the move, not withdrawn: once the old order's end is proven, the replacement 3 000 is placed.
#[test]
fn a_kept_cancel_first_move_places_its_replacement_after_a_restart() {
    let mut first = oanda_take_profit_moved(6_000.0, false, Some(3_000.0));
    oanda_close(&mut first, 5_000.0);
    assert_leg(&first, 5_000.0);
    let (takes, modifies) = (first.takes_for_snap(), first.modify_snap());
    assert!(takes.len() == 1 && modifies.len() == 1, "PREMISE: both ride the Snapshot");
    // the restart, in the boot's order (`assemble.rs`): the restored book, the modifies, then the takes
    let mut c = core_on(Venue::Oanda, "EUR_USD");
    hold(&mut c, Venue::Oanda, "EUR_USD", 10_000.0);
    oanda_rest_take_profit(&mut c, "tp", 6_000.0);
    c.hot.config.takes = takes;
    c.restore_modifies(modifies);
    let takes = std::mem::take(&mut c.hot.config.takes);
    c.restore_takes(takes);
    assert_eq!(c.cold.takes.len(), 1, "PREMISE: the take is restored");
    c.drive_modifies(WEDNESDAY_NOON + 1);
    assert_eq!(
        cancels_of(&c, "tp"),
        1,
        "the resumed move sends its cancel again: {:?}",
        c.hot.engine.client.log
    );
    venue_cancels(&mut c, key("tp"));
    c.drive_modifies(WEDNESDAY_NOON + 2);
    let new = c.hot.engine.client.sent.last().expect("the replacement is placed").clone();
    assert!(new.order_client_id != key("tp") && new.qty == 3_000.0, "the replacement: {new:?}");
}

/// **A restart keeps the take's watch of a kept cancel-first move's old order** (`OrderTakeClose::watched`, journaled):
/// the `cancel_first_to_place` shrink above, its cancel out, kept by the close of 5 000, which fills; the take and the
/// move ride the `Snapshot` and the node restarts. The boot resumes the move, not withdrawn, and its re-sent cancel is
/// refused: the restored take cancels the 6 000 again, and once that cancel lands the move places its 3 000.
#[test]
fn a_restart_keeps_the_watch_of_a_kept_cancel_first_moves_old_order() {
    let mut first = oanda_take_profit_moved(6_000.0, false, Some(3_000.0));
    close_half(&mut first);
    let (takes, modifies) = (first.takes_for_snap(), first.modify_snap());
    assert!(takes.len() == 1 && modifies.len() == 1, "PREMISE: both ride the Snapshot");
    // the restart, in the boot's order (`assemble.rs`): the restored book, the modifies, then the takes
    let mut c = core_on(Venue::Oanda, "EUR_USD");
    hold(&mut c, Venue::Oanda, "EUR_USD", 5_000.0);
    oanda_rest_take_profit(&mut c, "tp", 6_000.0);
    c.hot.config.takes = takes;
    c.restore_modifies(modifies);
    let takes = std::mem::take(&mut c.hot.config.takes);
    c.restore_takes(takes);
    assert!(c.cold.modifies.len() == 1 && c.cold.takes.len() == 1, "PREMISE: both restored");
    boundary(&mut c, WEDNESDAY_NOON + 1);
    let log = |c: &CoreThread<LogClient>| c.hot.engine.client.log.clone();
    assert_eq!(cancels_of(&c, "tp"), 1, "PREMISE: the resumed move cancels again: {:?}", log(&c));
    venue_refuses_cancel(&mut c, key("tp"));
    boundary(&mut c, WEDNESDAY_NOON + 2);
    assert_eq!(cancels_of(&c, "tp"), 2, "the restored take cancels it again: {:?}", log(&c));
    venue_cancels(&mut c, key("tp"));
    boundary(&mut c, WEDNESDAY_NOON + 3);
    let new = c.hot.engine.client.sent.last().expect("the replacement is placed").clone();
    assert!(new.order_client_id != key("tp") && new.qty == 3_000.0, "the replacement: {new:?}");
}

/// **A restart keeps a kept replace-first pair** (`OrderTakeClose::watched`, journaled): the `new_first_pair` above,
/// kept by the close of 5 000, which fills, its replacement unanswered; no `Snapshot` keeps a replace-first move, so
/// the take alone remembers the pair. The node restarts with both orders resting (the move's cancel never landed), and
/// the first pass lists both live: the restored take cancels the old 4 000 once and leaves the 3 000.
#[test]
fn a_restart_keeps_a_kept_new_first_pair_and_cancels_its_old_order_once_the_pass_lists_both() {
    let (mut first, new, key_new) = oanda_take_profit_replacing_at(4_000.0, Some(3_000.0));
    close_half(&mut first);
    assert!(first.modify_snap().is_empty(), "PREMISE: no Snapshot keeps a replace-first move");
    let takes = first.takes_for_snap();
    assert_eq!(takes.len(), 1, "the pair's take rides the Snapshot");
    let config = CoreConfig { takes, ..CoreConfig::default() };
    let mut c =
        core_of(engine_on(Venue::Oanda, "EUR_USD", LogClient::default()), Vec::new(), config);
    hold(&mut c, Venue::Oanda, "EUR_USD", 5_000.0);
    oanda_rest_take_profit(&mut c, "tp", 4_000.0);
    // the restored book holds the replacement under the key the first core minted
    let replacement = OrderRequest {
        order_client_id: key_new,
        venue: Venue::Oanda,
        symbol: "EUR_USD".into(),
        side: -1,
        qty: 3_000.0,
        order_type: OrderType::Limit,
        price: Some(149.5),
        ..Default::default()
    };
    c.hot.engine.registry.insert(key_new, vike_model::OrderRecord::new(replacement));
    let live = c.hot.engine.registry.status_of(&key_new).is_some_and(|s| s.is_live());
    assert!(live, "PREMISE: the replacement rests");
    let takes = std::mem::take(&mut c.hot.config.takes);
    c.restore_takes(takes);
    // the first pass lists both live
    let row = |order: OrderIdKey| {
        let name = vike_order_sessions::test_support::name(order);
        let status = vike_model::OrderStatus::Accepted;
        let mut row = crate::runtime::restore_tests::report_on("oanda", &name, status);
        row.symbol = "EUR_USD".into();
        row
    };
    let rows = vec![row(key("tp")), row(key_new)];
    c.reconcile_reports(crate::runtime::restore_tests::pass_for("oanda", None, rows, Vec::new()));
    c.settle_takes(WEDNESDAY_NOON + 1);
    let log = &c.hot.engine.client.log;
    assert_eq!((cancels_of(&c, "tp"), cancels_of(&c, &new)), (1, 0), "{log:?}");
    assert_eq!(named(&c, CANCEL_REFUSED), "tp");
    assert!(c.cold.takes.is_empty(), "the take settled");
}
