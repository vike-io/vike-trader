//! Learning the venue on a fresh connection: open-order rows, rebound orders, replayed executions.

use super::*;

// -----------------------------------------------------------------------------------------
// LEARNING the venue on a fresh connection (review of W14b, findings 1, 2, 5, 6): the rows of the
// venue's open orders, the fill tracking of a rebound order, the accept it is owed, and the
// commissions of executions nobody can join.
// -----------------------------------------------------------------------------------------

/// **Finding 1.** A manual TWS order reaches a non-master client as `orderId` 0 with NO `orderRef`.
/// Bound as ours it made `resolve(0, "")` answer `Some("")`, so the next id-less async rejection (the
/// bridge delivers every one of them with `order_id` 0) was emitted for the order client id `""` and the real
/// unacked order was never rejected. It binds nothing now.
#[test]
fn a_manual_tws_order_row_binds_nothing_and_the_next_idless_rejection_still_finds_its_order() {
    let mut m = learning_mapper();
    let id = m.ids_mut().next_order_id().unwrap();
    m.ids_mut().bind(id, key("order-client-id-real"));
    m.on_submit(id, 1.0);

    assert!(m.on_venue_order(&venue_row(0, "", 5.0, "Submitted")).is_empty());
    assert_eq!(m.ids().resolve(0, ""), None, "nothing is bound under id 0");

    let evs = m.on_error(201, 0, "order rejected");
    assert_matches!(
        evs.as_slice(),
        [Event::OrderRejected(r)] if r.order_client_id == key("order-client-id-real"),
        "the id-less rejection is attributed to the one unacked order, got {evs:?}"
    );
}

#[test]
fn a_row_without_a_ref_or_with_no_usable_id_or_quantity_is_not_rebound() {
    let mut m = learning_mapper();
    assert!(m.on_venue_order(&venue_row(55, "", 5.0, "Submitted")).is_empty(), "no orderRef");
    assert!(
        m.on_venue_order(&venue_row(-3, "order-client-id-x", 5.0, "Submitted")).is_empty(),
        "no id"
    );
    assert!(
        m.on_venue_order(&venue_row(56, "order-client-id-y", 0.0, "Submitted")).is_empty(),
        "no total"
    );
    assert!(
        m.on_venue_order(&venue_row(57, "order-client-id-z", f64::NAN, "Submitted")).is_empty()
    );
    for (id, order_client_id) in
        [(55, "order-client-id-x"), (56, "order-client-id-y"), (57, "order-client-id-z")]
    {
        assert_eq!(m.ids().resolve(id, order_client_id), None, "{order_client_id} is not bound");
    }
}

#[test]
fn a_row_of_a_finished_order_is_not_rebound() {
    let mut m = learning_mapper();
    for (id, status) in [(60, "Filled"), (61, "Cancelled"), (62, "ApiCancelled")] {
        assert!(
            m.on_venue_order(&venue_row(id, &format!("order-client-id-{id}"), 5.0, status))
                .is_empty()
        );
        assert_eq!(m.ids().resolve(id, ""), None);
    }
}

/// A row that contradicts a binding this connection holds changes nothing.
#[test]
fn a_row_contradicting_a_live_binding_is_ignored() {
    let mut m = mapper_submitted("order-client-id-A", 101, 5.0);
    m.begin_learning();
    assert!(m.on_venue_order(&venue_row(101, "order-client-id-B", 5.0, "Submitted")).is_empty());
    assert_eq!(m.ids().resolve(101, ""), Some(key("order-client-id-A")));
    assert_eq!(m.ids().order_id_of(key("order-client-id-B")), None);
}

/// **Finding 5.** A rebuilt mapper has no `unacked` set, so a rebound order was never announced and an
/// engine order whose accept the outage swallowed stayed `Submitted`. A working row announces it (the
/// FSM drops the duplicate on an order that is already accepted).
#[test]
fn a_working_row_of_our_own_is_rebound_and_announced_as_accepted_once() {
    let mut m = learning_mapper();
    let evs = m.on_venue_order(&venue_row(55, "order-client-id-r", 10.0, "Submitted"));
    assert_matches!(
        evs.as_slice(),
        [Event::OrderAccepted(a)] if a.order_client_id == key("order-client-id-r"),
        "got {evs:?}"
    );
    assert!(
        m.on_venue_order(&venue_row(55, "order-client-id-r", 10.0, "Submitted")).is_empty(),
        "once"
    );
    assert_eq!(m.ids().resolve(55, ""), Some(key("order-client-id-r")));
    // Its terminal status, which carries no orderRef, resolves to the order client id.
    let evs = m.on_order_status(IbkrOrderStatus {
        order_id: 55,
        order_ref: String::new(),
        status: "Cancelled".into(),
        filled: 0.0,
        average_fill_price: 0.0,
        ..Default::default()
    });
    assert_matches!(evs.as_slice(), [Event::OrderCanceled(c)] if c.order_client_id == key("order-client-id-r"));
}

#[test]
fn a_row_that_rests_without_working_is_bound_but_not_announced() {
    let mut m = learning_mapper();
    assert!(
        m.on_venue_order(&venue_row(58, "order-client-id-pc", 10.0, "PendingCancel")).is_empty()
    );
    assert_eq!(m.ids().resolve(58, ""), Some(key("order-client-id-pc")));
}

/// **Finding 2.** A rebound order had no `fill_state`, so its first execution (replayed OR live) was
/// classified FINAL: the mapper forgot the order and reported a partial as complete, and every later
/// execution resolved to nothing. Its tracking is seeded from the row's total.
#[test]
fn a_rebound_orders_first_execution_is_a_partial_and_the_one_that_completes_it_is_final() {
    let mut m = learning_mapper();
    m.register_symbol(&"order-client-id-r".into(), "AAPL.SMART.USD"); // taught: an untaught rebound order emits no fill
    let _ = m.on_venue_order(&venue_row(55, "order-client-id-r", 10.0, "Submitted"));

    assert!(exec(&mut m, 55, "order-client-id-r", "e1", 4.0).is_empty());
    let evs = commission(&mut m, "e1");
    assert_matches!(
        evs.as_slice(),
        [Event::OrderPartiallyFilled(f)] if f.order_client_id == key("order-client-id-r"),
        "a partial of a rebound order is a partial, got {evs:?}"
    );
    assert_eq!(m.ids().resolve(55, ""), Some(key("order-client-id-r")), "still followed");

    assert!(exec(&mut m, 55, "order-client-id-r", "e2", 6.0).is_empty());
    assert_matches!(commission(&mut m, "e2").as_slice(), [Event::OrderFilled(_)]);
    assert_eq!(m.ids().resolve(55, ""), None, "forgotten only when it is complete");
}

#[test]
fn a_rebound_order_filled_in_three_pieces_is_partial_twice_then_final() {
    let mut m = learning_mapper();
    m.register_symbol(&"order-client-id-r".into(), "AAPL.SMART.USD"); // taught: an untaught rebound order emits no fill
    let _ = m.on_venue_order(&venue_row(55, "order-client-id-r", 9.0, "PreSubmitted"));
    let mut kinds = Vec::new();
    for (n, shares) in [3.0, 3.0, 3.0].into_iter().enumerate() {
        let id = format!("e{n}");
        let _ = exec(&mut m, 55, "order-client-id-r", &id, shares);
        kinds.push(match commission(&mut m, &id).as_slice() {
            [Event::OrderPartiallyFilled(_)] => "partial",
            [Event::OrderFilled(_)] => "final",
            other => panic!("unexpected {other:?}"),
        });
    }
    assert_eq!(kinds, ["partial", "partial", "final"]);
}

/// **Finding 6.** The replay of the day's executions carries one commission per execution; for the
/// orders that finished before this connection nothing can join them, and each PARKED for good (a
/// `warn!` storm at the 1024 cap on a busy account). They are dropped.
#[test]
fn the_replayed_executions_of_finished_orders_park_no_commission() {
    let mut m = learning_mapper();
    for n in 0..(MAX_PARKED_COMMISSIONS + 50) {
        let id = format!("old-{n}");
        assert!(exec(&mut m, 900 + (n as i32), "order-client-id-finished", &id, 1.0).is_empty());
        assert!(commission(&mut m, &id).is_empty());
    }
    assert!(m.commissions.is_empty(), "no commission is parked: {}", m.commissions.len());
    assert!(m.pending.is_empty());
}

/// The mark is not a verdict: an execution that did not resolve the first time and does the second
/// (the order was learned in between) joins its commission as usual.
#[test]
fn an_execution_that_resolves_on_its_replay_joins_its_commission() {
    let mut m = learning_mapper();
    m.register_symbol(&"order-client-id-r".into(), "AAPL.SMART.USD"); // taught: an untaught rebound order emits no fill
    assert!(
        exec(&mut m, 55, "order-client-id-r", "e1", 4.0).is_empty(),
        "unroutable: nothing learned yet"
    );
    assert!(commission(&mut m, "e1").is_empty());
    let _ = m.on_venue_order(&venue_row(55, "order-client-id-r", 10.0, "Submitted"));
    // The replay: the same execution again, then its commission.
    assert!(exec(&mut m, 55, "order-client-id-r", "e1", 4.0).is_empty());
    assert_matches!(commission(&mut m, "e1").as_slice(), [Event::OrderPartiallyFilled(_)]);
}

#[test]
fn the_snapshot_requests_are_walked_in_order_and_only_the_awaited_one_counts() {
    use crate::transport::SnapshotRequest;
    let mut m = EventMapper::new(OrderVenueIdAllocator::default());
    assert_eq!(
        m.snapshot_ended(SnapshotRequest::Executions, true),
        LearnStep::Ignore,
        "not learning"
    );
    m.begin_learning();
    assert_eq!(
        m.snapshot_ended(SnapshotRequest::Executions, true),
        LearnStep::Ignore,
        "not awaited yet"
    );
    assert_eq!(m.snapshot_ended(SnapshotRequest::OpenOrders, true), LearnStep::RequestExecutions);
    assert_eq!(m.learning(), Learning::Executions);
    assert_eq!(m.snapshot_ended(SnapshotRequest::OpenOrders, true), LearnStep::Ignore);
    assert_eq!(m.snapshot_ended(SnapshotRequest::Executions, true), LearnStep::Done);
    assert_eq!(m.learning(), Learning::Done);
    assert_eq!(
        m.snapshot_ended(SnapshotRequest::Executions, true),
        LearnStep::Ignore,
        "the sweep's own"
    );
}

#[test]
fn an_incomplete_snapshot_fails_the_learning_for_good() {
    use crate::transport::SnapshotRequest;
    let mut m = EventMapper::new(OrderVenueIdAllocator::default());
    m.begin_learning();
    assert_eq!(m.snapshot_ended(SnapshotRequest::OpenOrders, false), LearnStep::Failed);
    assert_eq!(m.learning(), Learning::Failed);
    assert_eq!(m.snapshot_ended(SnapshotRequest::Executions, true), LearnStep::Ignore);

    let mut m = EventMapper::new(OrderVenueIdAllocator::default());
    m.begin_learning();
    assert_eq!(m.snapshot_ended(SnapshotRequest::OpenOrders, true), LearnStep::RequestExecutions);
    assert_eq!(m.snapshot_ended(SnapshotRequest::Executions, false), LearnStep::Failed);
    assert_eq!(m.learning(), Learning::Failed);
}

// -----------------------------------------------------------------------------------------
// Review 18: R1 (stats, the suspicious snapshot, the recovered fill), R2 (nothing bound outside the learning
// window without its fill tracking), R7 (a GTC filled on an earlier day).
// -----------------------------------------------------------------------------------------

/// **R2.** After a failed (or abandoned) learning TWS still pushes unsolicited `openOrder` updates. Such a
/// row of our own for an order this connection does not hold used to be bound with NO fill tracking, so the
/// order's first execution was classified FINAL (the id forgotten, every later fill dropped).
#[test]
fn an_own_row_outside_the_learning_window_for_an_unknown_order_binds_nothing() {
    for failed in [false, true] {
        let mut ids = OrderVenueIdAllocator::default();
        ids.on_next_valid_id(101);
        let mut m = EventMapper::new(ids);
        if failed {
            m.begin_learning();
            assert_eq!(
                m.snapshot_ended(crate::transport::SnapshotRequest::OpenOrders, false),
                LearnStep::Failed
            );
        }
        assert!(
            m.on_venue_order(&venue_row(55, "order-client-id-r", 10.0, "Submitted")).is_empty()
        );
        assert_eq!(m.ids().resolve(55, ""), None, "not bound (failed learning: {failed})");
        // So its fill is not classified at all, rather than as a final one that forgets the order.
        assert!(execution_of(&mut m, 55, "order-client-id-r", "e1", 4.0, false).is_empty());
        assert!(commission(&mut m, "e1").is_empty());
    }
}

/// An update for an order this connection HOLDS keeps the long-standing silent rebind and does not touch
/// its fill tracking.
#[test]
fn an_open_order_update_for_an_order_this_connection_holds_keeps_its_fill_tracking() {
    let mut m = mapper_submitted("order-client-id-A", 101, 5.0);
    assert!(m.on_venue_order(&venue_row(101, "order-client-id-A", 99.0, "Submitted")).is_empty());
    assert!(exec(&mut m, 101, "order-client-id-A", "e1", 3.0).is_empty());
    assert_matches!(commission(&mut m, "e1").as_slice(), [Event::OrderPartiallyFilled(_)]);
    assert!(exec(&mut m, 101, "order-client-id-A", "e2", 2.0).is_empty());
    assert_matches!(commission(&mut m, "e2").as_slice(), [Event::OrderFilled(_)], "total stayed 5");
}

/// **R7.** A GTC order partly filled on an EARLIER day: the day's executions replay cannot hold those
/// fills, so the order would never complete. Its total is reduced by the part of the venue's filled
/// quantity the replay did not account for.
#[test]
fn a_gtc_filled_in_part_on_an_earlier_day_completes_on_the_fill_that_finishes_it() {
    use crate::transport::SnapshotRequest;
    let mut m = learning_mapper();
    m.register_symbol(&"order-client-id-gtc".into(), "AAPL.SMART.USD"); // taught: an untaught rebound order emits no fill
    let mut row = venue_row(55, "order-client-id-gtc", 10.0, "Submitted");
    row.filled_qty = 6.0; // yesterday
    let _ = m.on_venue_order(&row);
    assert_eq!(m.snapshot_ended(SnapshotRequest::OpenOrders, true), LearnStep::RequestExecutions);
    assert_eq!(
        m.snapshot_ended(SnapshotRequest::Executions, true),
        LearnStep::Done,
        "nothing replayed"
    );
    assert!(exec(&mut m, 55, "order-client-id-gtc", "e1", 4.0).is_empty());
    assert_matches!(commission(&mut m, "e1").as_slice(), [Event::OrderFilled(_)]);
}

/// Where the day's replay already holds the filled quantity, nothing is reduced (adding the venue's number
/// to the replayed sum would count the same fills twice and finalise early).
#[test]
fn a_fill_the_replay_already_holds_is_not_counted_twice() {
    use crate::transport::SnapshotRequest;
    let mut m = learning_mapper();
    m.register_symbol(&"order-client-id-r".into(), "AAPL.SMART.USD"); // taught: an untaught rebound order emits no fill
    let mut row = venue_row(55, "order-client-id-r", 10.0, "Submitted");
    row.filled_qty = 4.0; // today
    let _ = m.on_venue_order(&row);
    assert_eq!(m.snapshot_ended(SnapshotRequest::OpenOrders, true), LearnStep::RequestExecutions);
    // The replay: the 4 that the venue counted.
    assert!(exec(&mut m, 55, "order-client-id-r", "e1", 4.0).is_empty());
    assert_matches!(commission(&mut m, "e1").as_slice(), [Event::OrderPartiallyFilled(_)]);
    assert_eq!(m.snapshot_ended(SnapshotRequest::Executions, true), LearnStep::Done);
    // 6 more complete it; a premature final would have come at the first fill.
    assert!(exec(&mut m, 55, "order-client-id-r", "e2", 3.0).is_empty());
    assert_matches!(commission(&mut m, "e2").as_slice(), [Event::OrderPartiallyFilled(_)]);
    assert!(exec(&mut m, 55, "order-client-id-r", "e3", 3.0).is_empty());
    assert_matches!(commission(&mut m, "e3").as_slice(), [Event::OrderFilled(_)]);
}

/// **R1, the suspicious snapshot.** Rows exist, none is attributed to this client, and some carry an
/// `orderRef`: a decoder that left `client_id` / `account` unset looks exactly like that. The connection
/// does not claim to have learned.
#[test]
fn a_snapshot_of_tagged_rows_none_attributed_to_us_is_not_a_learned_venue() {
    use crate::transport::SnapshotRequest;
    let mut m = learning_mapper();
    m.note_row(false, true, true);
    m.note_row(false, true, true);
    assert!(m.learn_stats().suspicious());
    assert_eq!(m.snapshot_ended(SnapshotRequest::OpenOrders, true), LearnStep::Suspicious);
    assert_eq!(m.learning(), Learning::Failed, "and the executions are not asked for");
}

#[test]
fn hand_made_rows_or_no_rows_or_one_of_ours_are_not_suspicious() {
    use crate::transport::SnapshotRequest;
    // Rows made by hand in TWS: no orderRef.
    let mut m = learning_mapper();
    m.note_row(false, false, false);
    assert_eq!(m.snapshot_ended(SnapshotRequest::OpenOrders, true), LearnStep::RequestExecutions);
    // Nothing rests at all.
    let mut m = learning_mapper();
    assert_eq!(m.snapshot_ended(SnapshotRequest::OpenOrders, true), LearnStep::RequestExecutions);
    // One of ours among strangers.
    let mut m = learning_mapper();
    m.note_row(false, true, true);
    m.note_row(true, true, false);
    assert_eq!(m.snapshot_ended(SnapshotRequest::OpenOrders, true), LearnStep::RequestExecutions);
    let stats = m.learn_stats().clone();
    assert_eq!((stats.rows, stats.ours, stats.foreign_with_ref), (2, 1, 1));
}

/// Finding 2: tagged rows whose client id or account DID decode are somebody else's orders (a hand-typed note in
/// TWS, another API client's tag): counted for the log, never suspicious.
#[test]
fn tagged_rows_whose_owner_decoded_are_not_suspicious() {
    use crate::transport::SnapshotRequest;
    let mut m = learning_mapper();
    m.note_row(false, true, false);
    m.note_row(false, true, false);
    assert!(!m.learn_stats().suspicious());
    assert_eq!(m.snapshot_ended(SnapshotRequest::OpenOrders, true), LearnStep::RequestExecutions);
    let stats = m.learn_stats().clone();
    assert_eq!(
        (stats.rows, stats.ours, stats.foreign_with_ref, stats.undecoded_with_ref),
        (2, 0, 2, 0)
    );
    // One undecoded tagged row among them is the blind decoder's shape.
    let mut m = learning_mapper();
    m.note_row(false, true, false);
    m.note_row(false, true, true);
    assert!(m.learn_stats().suspicious());
    assert_eq!(m.snapshot_ended(SnapshotRequest::OpenOrders, true), LearnStep::Suspicious);
}

/// The executions replay of the learning is due when the open orders end; held back it is OWED, and handed out
/// once, only while the learning still waits for it, when the hold lifts.
#[test]
fn a_held_back_executions_replay_is_owed_and_taken_once_when_the_hold_lifts() {
    use crate::transport::SnapshotRequest;
    let mut m = learning_mapper();
    m.hold_executions(true);
    assert_eq!(m.snapshot_ended(SnapshotRequest::OpenOrders, true), LearnStep::RequestExecutions);
    assert!(!m.executions_due(), "held back");
    assert!(m.executions_owed());
    assert!(!m.take_owed_executions(), "not while the hold stands");
    m.hold_executions(false);
    assert!(m.take_owed_executions());
    assert!(!m.take_owed_executions(), "once");
    assert!(!m.executions_owed());

    // Not held: due at once, nothing owed.
    let mut m = learning_mapper();
    assert_eq!(m.snapshot_ended(SnapshotRequest::OpenOrders, true), LearnStep::RequestExecutions);
    assert!(m.executions_due());
    assert!(!m.executions_owed());

    // A learning that gave up owes nothing.
    let mut m = learning_mapper();
    m.hold_executions(true);
    let _ = m.snapshot_ended(SnapshotRequest::OpenOrders, true);
    assert!(!m.executions_due());
    m.abandon_learning();
    m.hold_executions(false);
    assert!(!m.take_owed_executions(), "the learning is over");
}

#[test]
fn the_rows_are_counted_only_while_the_open_orders_are_being_learned() {
    let mut m = EventMapper::new(OrderVenueIdAllocator::default());
    m.note_row(true, true, false);
    assert_eq!(
        m.learn_stats().rows,
        0,
        "an openOrder update in normal operation is not a snapshot row"
    );
}

#[test]
fn the_order_client_ids_a_learning_rebound_are_named_for_the_log() {
    let mut m = learning_mapper();
    m.note_row(true, true, false);
    let _ = m.on_venue_order(&venue_row(55, "order-client-id-a", 10.0, "Submitted"));
    m.note_row(true, true, false);
    let _ = m.on_venue_order(&venue_row(56, "order-client-id-b", 10.0, "PreSubmitted"));
    assert_eq!(m.learn_stats().bound, ["order-client-id-a", "order-client-id-b"]);
}

/// **R1, the recovery.** An execution of THIS client that no order of the connection explains, replayed
/// while the connection learns, is a fill of an order that FINISHED during the outage. It is recovered by
/// its `orderRef` as a PARTIAL (nothing here says how the order ended) and changes no bookkeeping; the
/// engine's trade-id dedup drops what it already folded. Only for an order the host TAUGHT a symbol: see
/// `an_untaught_replayed_execution_emits_nothing_and_is_left_to_the_reconcile`.
#[test]
fn a_replayed_execution_of_our_client_that_nothing_explains_is_recovered_as_a_partial() {
    let mut m = learning_mapper();
    m.register_symbol(&"order-client-id-old".into(), "AAPL.SMART.USD");
    m.note_row(false, false, false);
    use crate::transport::SnapshotRequest;
    assert_eq!(m.snapshot_ended(SnapshotRequest::OpenOrders, true), LearnStep::RequestExecutions);
    let evs = execution_of(&mut m, 900, "order-client-id-old", "old1", 25.0, true);
    assert!(
        evs.is_empty(),
        "no accept is invented for an order the venue no longer holds (F4): {evs:?}"
    );
    let evs = commission(&mut m, "old1");
    assert_matches!(
        evs.as_slice(),
        [Event::OrderPartiallyFilled(w)] if w.order_client_id == key("order-client-id-old") && w.fill.last_qty == 25.0,
        "a partial even though nothing says it is not the whole order: {evs:?}"
    );
    assert_eq!(m.ids().resolve(900, ""), None, "nothing was bound");
    assert!(m.fill_state.is_empty(), "and no fill tracking was created");
}

/// Not recoverable (not this client's, or not while learning): dropped as unroutable, as before.
#[test]
fn an_execution_that_is_not_recoverable_is_dropped_as_before() {
    let mut m = learning_mapper();
    assert!(execution_of(&mut m, 900, "order-client-id-old", "old1", 25.0, false).is_empty());
    assert!(commission(&mut m, "old1").is_empty());
    assert!(m.commissions.is_empty() && m.pending.is_empty());
}

/// The replayed execution of a finished order as IB sends it overnight: the instrument is the overnight
/// venue's (`AAPL.IBEOS.USD`, measured), not the `AAPL.SMART.USD` the engine mounts.
fn overnight_replay_of(m: &mut EventMapper, order_client_id: &str, exec_id: &str) -> Vec<Event> {
    m.on_execution_details(IbkrExecutionDetails {
        order_id: 900,
        order_ref: order_client_id.into(),
        exec_id: exec_id.into(),
        symbol: "AAPL.IBEOS.USD".into(),
        side_buy: true,
        shares: 25.0,
        price: 190.0,
        ts: 1,
        client_id: 7,
        recoverable: true,
    })
}

/// **An order nobody taught this connection is NOT recovered.** After a rebuild IB replays the whole day's
/// executions of our client id, finished orders included. With no symbol taught for the order client id the fill could
/// carry only the instrument IB echoed, and whether the engine books it (`AAPL.SMART.USD`) or drops it
/// (`AAPL.IBEOS.USD`) would be decided by that spelling alone. So nothing is emitted: the execution is
/// remembered as unroutable (its commission is dropped, not parked), ONE `info!` names it, and the reconcile
/// pass is what reports a fill the engine never booked.
#[test]
fn an_untaught_replayed_execution_emits_nothing_and_is_left_to_the_reconcile() {
    use crate::transport::SnapshotRequest;
    let mut m = learning_mapper();
    m.note_row(false, false, false);
    assert_eq!(m.snapshot_ended(SnapshotRequest::OpenOrders, true), LearnStep::RequestExecutions);

    let (evs, logs) = vike_log::capture::captured(|| {
        let first = overnight_replay_of(&mut m, "order-client-id-old", "old1");
        // The same execution delivered again says nothing more: ONE line per execution.
        let again = overnight_replay_of(&mut m, "order-client-id-old", "old1");
        (first, again)
    });
    assert!(
        evs.0.is_empty() && evs.1.is_empty(),
        "no recovered partial for an untaught order: {evs:?}"
    );
    assert!(
        commission(&mut m, "old1").is_empty(),
        "its commission is dropped, so no fill ever joins"
    );
    assert!(m.pending.is_empty() && m.commissions.is_empty(), "nothing is buffered");
    assert!(m.unroutable.contains_key("old1"), "counted as an unroutable execution");
    assert!(m.fill_state.is_empty() && m.emitted.is_empty(), "no bookkeeping was touched");

    let said: Vec<_> = logs.iter().filter(|e| e.message.contains("nobody taught")).collect();
    assert_eq!(said.len(), 1, "one line per execution: {logs:?}");
    let line = said[0];
    assert_eq!(line.level, tracing::Level::INFO);
    assert_eq!(line.field("order_client_id"), Some("order-client-id-old"));
    assert_eq!(line.field("exec_id"), Some("old1"));
    assert_eq!(line.field("side"), Some("buy"));
    assert_eq!(line.field("qty"), Some("25.0"));
    assert_eq!(line.field("price"), Some("190.0"));
    assert_eq!(line.field("echoed"), Some("AAPL.IBEOS.USD"));
    assert!(line.message.contains("MissingFill"), "{}", line.message);
}

/// The commission of the untaught execution may land FIRST: it is parked, and the execution that follows
/// releases it (nothing can join it) instead of pairing with it into a fill.
#[test]
fn a_commission_parked_before_an_untaught_replayed_execution_is_released() {
    let mut m = learning_mapper();
    assert!(commission(&mut m, "old2").is_empty());
    assert!(m.commissions.contains_key("old2"), "parked, its execution has not arrived");
    assert!(overnight_replay_of(&mut m, "order-client-id-old", "old2").is_empty());
    assert!(m.commissions.is_empty() && m.pending.is_empty());
    assert!(m.unroutable.contains_key("old2"));
}

/// The other half: an order the host TAUGHT keeps today's behaviour exactly - `[Fill, PartiallyFilled]` carrying
/// the TAUGHT symbol (the engine mounts it) and not the overnight echo, never final, no bookkeeping, no
/// "nobody taught" line.
#[test]
fn a_taught_replayed_execution_still_yields_its_fill_under_the_taught_symbol() {
    use crate::transport::SnapshotRequest;
    let mut m = learning_mapper();
    m.register_symbol(&"order-client-id-old".into(), "AAPL.SMART.USD");
    m.note_row(false, false, false);
    assert_eq!(m.snapshot_ended(SnapshotRequest::OpenOrders, true), LearnStep::RequestExecutions);

    let ((first, joined), logs) = vike_log::capture::captured(|| {
        (overnight_replay_of(&mut m, "order-client-id-old", "old1"), commission_raw(&mut m, "old1"))
    });
    assert!(first.is_empty(), "the fill waits for its commission: {first:?}");
    assert_matches!(
        joined.as_slice(),
        [Event::Fill(f), Event::OrderPartiallyFilled(w)]
            if f.symbol == "AAPL.SMART.USD"
                && f.order_client_id == key("order-client-id-old")
                && f.trade_id == "old1"
                && f.last_qty == 25.0
                && w.fill.symbol == "AAPL.SMART.USD",
        "{joined:?}"
    );
    assert!(m.fill_state.is_empty(), "and no fill tracking was created");
    assert!(m.emitted.contains_key("old1"), "emitted once: a second delivery is inert");
    assert!(overnight_replay_of(&mut m, "order-client-id-old", "old1").is_empty());
    assert!(!logs.iter().any(|e| e.message.contains("nobody taught")), "{logs:?}");
}

/// **An OPEN order nobody taught emits no fill, and stays TRACKED.** After a rebuild the venue lists the order (it is
/// rebound, announced as accepted) and replays its executions, which the engine already folded. With no symbol
/// taught the fill could carry only IB's echo (`AAPL.IBEOS.USD` overnight): the engine would book or drop it by
/// that spelling, and the repeat would land in the ring, `recent` and the journal. So no `Fill` and no wrapper leave
/// the bridge, ONE `info!` names the execution, and everything else works: the fill tracking advanced (a fill that
/// completes the order is final), the order cancels under IB's own id, and a LATER teach makes its fills flow.
#[test]
fn an_untaught_open_order_that_is_partly_filled_emits_no_fill_and_stays_tracked() {
    use crate::transport::SnapshotRequest;
    let mut m = mapper_with_a_partly_filled_open_order("order-client-id-open");

    let (evs, logs) = vike_log::capture::captured(|| {
        let first = overnight_execution_of(&mut m, 55, "order-client-id-open", "e1", 4.0);
        let joined = commission_raw(&mut m, "e1");
        // The replay delivers the same execution again: inert, and no second line.
        let again = overnight_execution_of(&mut m, 55, "order-client-id-open", "e1", 4.0);
        (first, joined, again)
    });
    assert!(
        evs.0.is_empty() && evs.1.is_empty() && evs.2.is_empty(),
        "no fill, no wrapper: {evs:?}"
    );
    let said: Vec<_> = logs.iter().filter(|e| e.message.contains("nobody taught")).collect();
    assert_eq!(said.len(), 1, "one line per execution: {logs:?}");
    assert_eq!(said[0].level, tracing::Level::INFO);
    assert_eq!(said[0].field("order_client_id"), Some("order-client-id-open"));
    assert_eq!(said[0].field("exec_id"), Some("e1"));
    assert_eq!(said[0].field("echoed"), Some("AAPL.IBEOS.USD"));
    assert!(said[0].message.contains("MissingFill"), "{}", said[0].message);
    assert!(!logs.iter().any(|e| e.message.contains("no submitted symbol is known")), "{logs:?}");

    // Tracked: the fill is counted (the venue's 4 are accounted for: the total stays 10), and the order resolves.
    assert_eq!(m.snapshot_ended(SnapshotRequest::Executions, true), LearnStep::Done);
    assert_eq!(m.fill_state[&55].filled, 4.0);
    assert_eq!(m.fill_state[&55].total, 10.0);
    assert_eq!(m.ids().resolve(55, ""), Some(key("order-client-id-open")));
    assert!(m.emitted.contains_key("e1"));

    // A LATER teach (the tradehub's own `adopt_restored`): the next fill flows under the taught symbol, and the
    // fill that completes the order is FINAL.
    m.register_symbol(&"order-client-id-open".into(), "AAPL.SMART.USD");
    assert!(overnight_execution_of(&mut m, 55, "order-client-id-open", "e2", 6.0).is_empty());
    assert_matches!(
        commission_raw(&mut m, "e2").as_slice(),
        [Event::Fill(f), Event::OrderFilled(w)]
            if f.symbol == "AAPL.SMART.USD" && f.last_qty == 6.0 && w.order_client_id == key("order-client-id-open")
    );
}

/// The taught twin of the test above: the same open, partly filled order, its symbol taught by the host, emits
/// its replayed fill under the TAUGHT symbol, exactly as before, and no line says anything was withheld.
#[test]
fn the_taught_twin_of_an_open_partly_filled_order_still_emits_its_replayed_fill() {
    let mut m = mapper_with_a_partly_filled_open_order("order-client-id-open");
    m.register_symbol(&"order-client-id-open".into(), "AAPL.SMART.USD");

    let ((first, joined), logs) = vike_log::capture::captured(|| {
        (
            overnight_execution_of(&mut m, 55, "order-client-id-open", "e1", 4.0),
            commission_raw(&mut m, "e1"),
        )
    });
    assert!(first.is_empty());
    assert_matches!(
        joined.as_slice(),
        [Event::Fill(f), Event::OrderPartiallyFilled(w)]
            if f.symbol == "AAPL.SMART.USD" && f.last_qty == 4.0 && w.order_client_id == key("order-client-id-open")
    );
    assert!(!logs.iter().any(|e| e.message.contains("nobody taught")), "{logs:?}");
}

/// The cancel flush is the other place a fill leaves the mapper: an untaught order's unjoined fill is NOT flushed
/// when the order is cancelled (the commission never came); the cancel itself still goes out.
#[test]
fn an_untaught_orders_unjoined_fill_is_not_flushed_by_its_cancel() {
    let mut m = mapper_with_a_partly_filled_open_order("order-client-id-open");
    assert!(overnight_execution_of(&mut m, 55, "order-client-id-open", "e1", 4.0).is_empty());
    assert!(
        m.on_order_status(cancelled(55, "order-client-id-open")).is_empty(),
        "held for the commission"
    );
    let evs = m.release_held_cancels(0, 0);
    assert_matches!(
        evs.as_slice(),
        [Event::OrderCanceled(c)] if c.order_client_id == key("order-client-id-open"),
        "the cancel, and no fill: {evs:?}"
    );
    assert!(m.pending.is_empty() && m.emitted.contains_key("e1"));
}

/// A recovered fill whose `orderId` collides with a bound order of ours must not touch that order's tracking.
#[test]
fn a_recovered_fill_never_touches_another_orders_tracking() {
    // Submitted and NOT yet acked: the one state a stray removal from `unacked` would change.
    let mut m = mapper_with("order-client-id-A", 101);
    m.on_submit(101, 5.0);
    m.register_symbol(&"order-client-id-other".into(), "AAPL.SMART.USD"); // taught, so the execution IS recovered
    // A recovered execution of an unrelated order client id that happens to carry order id 101.
    let evs = execution_of(&mut m, 101, "order-client-id-other", "e9", 5.0, true);
    // It resolved by the numeric id? No: its orderRef decides, and the ref is not ours.
    assert!(evs.is_empty(), "{evs:?}");
    assert!(
        m.unacked.contains(&101),
        "...nor does it take order-client-id-A out of the unacked set (F4)"
    );
    let _ = commission(&mut m, "e9");
    assert_eq!(m.fill_state[&101].filled, 0.0, "order-client-id-A's tracking is untouched");
    assert_eq!(m.ids().resolve(101, ""), Some(key("order-client-id-A")));
}
