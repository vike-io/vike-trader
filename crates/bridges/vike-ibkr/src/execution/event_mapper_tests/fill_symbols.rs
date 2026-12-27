//! The bare fill beside its wrapper, and the symbol a fill carries.

use super::*;

// -----------------------------------------------------------------------------------------
// R9 (review 18): the IBKR mapper emitted only the `OrderFilled`/`OrderPartiallyFilled` WRAPPERS and
// never the bare `Event::Fill`. `Account::apply_fill` (position, realized PnL, balance, commission) is
// reached only from a bare `Event::Fill`; the wrapper only advances the order's FSM. Every other bridge
// emits `[Fill, wrap]` (`vike_bridge_core::terminal_events`).
// -----------------------------------------------------------------------------------------

fn book() -> vike_execution::account::Account {
    vike_execution::account::Account::new(
        1.0,
        Venue::Ibkr,
        None,
        vike_execution::account::BalanceMode::Delta,
    )
}

fn net_size(a: &vike_execution::account::Account) -> f64 {
    a.positions.values().map(|p| p.size).sum()
}

/// A joined partial is `[Fill, OrderPartiallyFilled]`, a completing fill `[Fill, OrderFilled]`, and the
/// bare fill and its wrapper carry the SAME trade id (the IB execution id: the dedup key of both folds).
#[test]
fn a_joined_fill_is_the_bare_fill_then_its_wrapper_with_one_trade_id() {
    let mut m = mapper_submitted("order-client-id-A", 101, 10.0);
    assert!(exec(&mut m, 101, "order-client-id-A", "e1", 4.0).is_empty());
    let evs = commission_raw(&mut m, "e1");
    assert_matches!(
        evs.as_slice(),
        [Event::Fill(f), Event::OrderPartiallyFilled(w)] if f.trade_id == w.fill.trade_id && f.trade_id == "e1"
    );
    assert!(exec(&mut m, 101, "order-client-id-A", "e2", 6.0).is_empty());
    assert_matches!(
        commission_raw(&mut m, "e2").as_slice(),
        [Event::Fill(f), Event::OrderFilled(w)] if f.trade_id == w.fill.trade_id
    );
}

/// The point of it: the account's position MOVES on the bare fill, and a replayed fill is refused by
/// the account's own trade-id ledger (the same id), so a replay never moves it twice.
#[test]
fn an_ibkr_fill_moves_the_account_position_and_its_replay_does_not_move_it_twice() {
    let mut m = mapper_submitted("order-client-id-A", 101, 10.0);
    let _ = exec(&mut m, 101, "order-client-id-A", "e1", 4.0);
    let evs = commission_raw(&mut m, "e1");
    let fills = bare_fills(&evs);
    assert_eq!(fills.len(), 1, "one bare fill per execution: {evs:?}");

    let mut account = book();
    assert!(account.apply_fill(fills[0]).applied());
    assert_eq!(net_size(&account), 4.0, "the position moved by the fill");
    assert_eq!(
        account.apply_fill(fills[0]),
        vike_execution::account::FillFold::Duplicate,
        "a replay of the same execution id is refused"
    );
    assert_eq!(net_size(&account), 4.0);
}

/// A partial flushed by a cancel whose commission did not come within the bound is a fill too: it carries the
/// bare `Fill` before the wrapper and the `OrderCanceled`.
#[test]
fn a_partial_flushed_by_a_cancel_carries_its_bare_fill() {
    let mut m = mapper_submitted("order-client-id-A", 101, 10.0);
    assert!(exec(&mut m, 101, "order-client-id-A", "e1", 3.0).is_empty());
    let held = m.on_order_status(IbkrOrderStatus {
        order_id: 101,
        order_ref: "order-client-id-A".into(),
        status: "Cancelled".into(),
        filled: 3.0,
        average_fill_price: 190.0,
        ..Default::default()
    });
    assert!(held.is_empty(), "the cancel waits for the commission: {held:?}");
    let evs = m.release_held_cancels(0, 0);
    assert_matches!(
        evs.as_slice(),
        [Event::Fill(f), Event::OrderPartiallyFilled(_), Event::OrderCanceled(_)] if f.trade_id == "e1"
    );
}

// -----------------------------------------------------------------------------------------
// W14e (re-review of Part B): the symbol a fill carries (F1), recovered fills (F4), the settle of a learned
// total (F5), the knowledge a submit needs (F6).
// -----------------------------------------------------------------------------------------

fn fill_symbols(evs: &[Event]) -> Vec<String> {
    evs.iter()
        .filter_map(|e| match e {
            Event::Fill(f) => Some(f.symbol.to_string()),
            Event::OrderFilled(w) => Some(w.fill.symbol.to_string()),
            Event::OrderPartiallyFilled(w) => Some(w.fill.symbol.to_string()),
            _ => None,
        })
        .collect()
}

fn execution_echoing(
    m: &mut EventMapper,
    order_id: i32,
    order_client_id: &str,
    exec_id: &str,
    echoed: &str,
) {
    let _ = m.on_execution_details(IbkrExecutionDetails {
        order_id,
        order_ref: order_client_id.into(),
        exec_id: exec_id.into(),
        symbol: echoed.into(),
        side_buy: true,
        shares: 10.0,
        price: 1.1,
        ts: 1,
        ..Default::default()
    });
}

/// **F1.** The engine drops a bare `Fill` whose symbol it neither mounts nor registered the order under, in
/// silence. IB echoes the exec contract (`USD.IDEALPRO.JPY` for the pair whose user name is `USDJPY`, decision
/// 0290), so the fill - and its wrapper, which embeds the same `FillEvent` - carries the USER name the order was
/// SUBMITTED under.
#[test]
fn a_fill_carries_the_symbol_the_order_was_submitted_under_not_the_one_ibkr_echoes() {
    crate::testing::hold_operator_rows();
    let mut m = mapper_submitted("order-client-id-A", 101, 10.0);
    m.register_symbol(&"order-client-id-A".into(), "USDJPY");
    execution_echoing(&mut m, 101, "order-client-id-A", "e1", "USD.IDEALPRO.JPY");
    let evs = commission_raw(&mut m, "e1");
    assert_eq!(fill_symbols(&evs), ["USDJPY", "USDJPY"], "{evs:?}");
}

/// The cancel-held fill is stamped the same way (the symbol is resolved when the execution ARRIVES).
#[test]
fn a_fill_released_by_a_cancel_carries_the_submitted_symbol_too() {
    crate::testing::hold_operator_rows();
    let mut m = mapper_submitted("order-client-id-A", 101, 10.0);
    m.register_symbol(&"order-client-id-A".into(), "EURUSD");
    execution_echoing(&mut m, 101, "order-client-id-A", "e1", "EUR.IDEALPRO.USD");
    assert!(m.on_order_status(cancelled(101, "order-client-id-A")).is_empty());
    let evs = m.release_held_cancels(0, 0);
    assert_eq!(fill_symbols(&evs), ["EURUSD", "EURUSD"], "{evs:?}");
}

/// An order nobody told the symbol of (rebound after a rebuild and not taught by the host) still carries the
/// instrument IB echoed: that is what the fill used to carry, and the `warn!` says the engine may drop it.
#[test]
fn a_fill_of_an_order_with_no_registered_symbol_carries_the_echo() {
    let mut m = mapper_submitted("order-client-id-A", 101, 10.0);
    execution_echoing(&mut m, 101, "order-client-id-A", "e1", "EUR.IDEALPRO.USD");
    let evs = commission_raw(&mut m, "e1");
    assert_eq!(fill_symbols(&evs), ["EUR.IDEALPRO.USD", "EUR.IDEALPRO.USD"], "{evs:?}");
}

/// The execution of a SMART-routed order names the venue that filled it (`AAPL.ARCA.USD`, `AAPL.IEX.USD` on paper
/// 2026-11-10): the same instrument as the user name's kept row (`AAPL`), so no `warn!`, nor for a forex pair in the
/// other field order. Another symbol or currency, another exchange than a directed order's (`NVDA`, kept on NASDAQ),
/// or a name no kept row reads still warns. The fill carries the submitted symbol either way.
#[test]
fn only_a_real_instrument_mismatch_warns_on_a_fill() {
    crate::testing::hold_operator_rows();
    let warned = |registered: &str, echoed: &str| {
        let mut m = mapper_submitted("order-client-id-A", 101, 10.0);
        m.register_symbol(&"order-client-id-A".into(), registered);
        let (evs, logs) = vike_log::capture::captured(|| {
            execution_echoing(&mut m, 101, "order-client-id-A", "e1", echoed);
            commission_raw(&mut m, "e1")
        });
        assert_eq!(fill_symbols(&evs), [registered, registered], "{evs:?}");
        logs.iter()
            .any(|e| e.level == tracing::Level::WARN && e.message.contains("different instrument"))
    };
    assert!(!warned("AAPL", "AAPL.ARCA.USD"));
    assert!(!warned("AAPL", "AAPL.IEX.USD"));
    assert!(!warned("AAPL", "AAPL.SMART.USD"));
    assert!(!warned("EURUSD", "EUR.IDEALPRO.USD"));
    assert!(!warned("NVDA", "NVDA.NASDAQ.USD"));
    assert!(warned("AAPL", "MSFT.ARCA.USD"), "another symbol");
    assert!(warned("AAPL", "AAPL.ARCA.EUR"), "another currency");
    assert!(warned("NVDA", "NVDA.ARCA.USD"), "another exchange than a directed order's");
    assert!(
        warned("AAPL.SMART.USD", "AAPL.ARCA.USD"),
        "a wire name is no user name: no row reads it"
    );
}

/// What the host teaches about a restored order (`register_symbol` through the `Taught` hand-off) reaches the
/// fills of the order a rebuilt connection rebound from the venue's open orders.
#[test]
fn a_taught_symbol_reaches_the_fills_of_a_rebound_order() {
    use crate::transport::SnapshotRequest;
    let mut m = learning_mapper();
    m.register_symbol(&"order-client-id-rested".into(), "EUR.USD.IDEALPRO");
    let _ = m.on_venue_order(&venue_row(55, "order-client-id-rested", 10.0, "Submitted"));
    assert_eq!(m.snapshot_ended(SnapshotRequest::OpenOrders, true), LearnStep::RequestExecutions);
    execution_echoing(&mut m, 55, "order-client-id-rested", "e1", "EUR.IDEALPRO.USD");
    let evs = commission_raw(&mut m, "e1");
    assert_eq!(fill_symbols(&evs), ["EUR.USD.IDEALPRO", "EUR.USD.IDEALPRO"], "{evs:?}");
}

/// The table does not grow for ever: an order that reached a terminal leaves it.
#[test]
fn an_order_that_retires_forgets_its_registered_symbol() {
    let mut m = mapper_submitted("order-client-id-A", 101, 10.0);
    m.register_symbol(&"order-client-id-A".into(), "AAPL.SMART.USD");
    execution_echoing(&mut m, 101, "order-client-id-A", "e1", "AAPL.SMART.USD");
    let _ = commission_raw(&mut m, "e1"); // the 10 complete it
    assert_eq!(m.symbols.symbol_of(key("order-client-id-A")), None);
    let mut m = mapper_submitted("order-client-id-B", 102, 10.0);
    m.register_symbol(&"order-client-id-B".into(), "AAPL.SMART.USD");
    let _ = m.on_order_status(cancelled(102, "order-client-id-B"));
    assert_eq!(m.symbols.symbol_of(key("order-client-id-B")), None);
    let mut m = mapper_submitted("order-client-id-C", 103, 10.0);
    m.register_symbol(&"order-client-id-C".into(), "AAPL.SMART.USD");
    let _ = m.on_error(201, 103, "rejected");
    let _ = m.on_order_status(cancelled(103, "order-client-id-C")); // IB's end of the order it refused
    assert_eq!(m.symbols.symbol_of(key("order-client-id-C")), None);
}

/// **F4.** A recovered fill awaiting its commission belongs to an order client id of the PREVIOUS connection whose numeric
/// order id may be a live order's here: the cancel of that live order must not flush (or otherwise touch) it.
#[test]
fn a_recovered_fill_awaiting_its_commission_is_not_flushed_by_the_cancel_of_a_colliding_order_id() {
    let mut m = mapper_submitted("order-client-id-A", 101, 10.0);
    m.register_symbol(&"order-client-id-old".into(), "AAPL.SMART.USD"); // taught, so the execution IS recovered
    assert!(execution_of(&mut m, 101, "order-client-id-old", "e9", 5.0, true).is_empty());
    assert!(m.pending.contains_key("e9"));
    let out = m.on_order_status(cancelled(101, "order-client-id-A"));
    assert_matches!(out.as_slice(), [Event::OrderCanceled(c)] if c.order_client_id == key("order-client-id-A"));
    assert!(m.pending.contains_key("e9"), "the recovered execution still waits for ITS commission");
    let evs = commission_raw(&mut m, "e9");
    assert_matches!(
        evs.as_slice(),
        [Event::Fill(f), Event::OrderPartiallyFilled(_)] if f.order_client_id == key("order-client-id-old")
    );
}

/// **F5.** The learning ended while the replayed execution's commission was still in flight. The settle used
/// to take the venue's filled quantity (4) off the total at once - the fill then counted again at the join -
/// so the total fell to 6 and a LATER fill of 2 finalised the order with 4 still to go.
#[test]
fn a_commission_in_flight_when_the_learning_ends_does_not_shrink_the_total_twice() {
    use crate::transport::SnapshotRequest;
    let mut m = learning_mapper();
    m.register_symbol(&"order-client-id-r".into(), "AAPL.SMART.USD"); // taught: an untaught rebound order emits no fill
    let mut row = venue_row(55, "order-client-id-r", 10.0, "Submitted");
    row.filled_qty = 4.0;
    let _ = m.on_venue_order(&row);
    assert_eq!(m.snapshot_ended(SnapshotRequest::OpenOrders, true), LearnStep::RequestExecutions);
    assert!(
        exec(&mut m, 55, "order-client-id-r", "e1", 4.0).is_empty(),
        "the replayed fill waits for its commission"
    );
    assert_eq!(m.snapshot_ended(SnapshotRequest::Executions, true), LearnStep::Done);
    assert_matches!(commission(&mut m, "e1").as_slice(), [Event::OrderPartiallyFilled(_)]);
    // 4 filled of 10: two more is still a partial, four more completes it.
    assert!(exec(&mut m, 55, "order-client-id-r", "e2", 2.0).is_empty());
    assert_matches!(
        commission(&mut m, "e2").as_slice(),
        [Event::OrderPartiallyFilled(_)],
        "6 of 10"
    );
    assert!(exec(&mut m, 55, "order-client-id-r", "e3", 4.0).is_empty());
    assert_matches!(commission(&mut m, "e3").as_slice(), [Event::OrderFilled(_)]);
}

/// The deferred settle still does its job once the commission joins: the part the replay did NOT hold (an earlier
/// day) comes off the total, and the total never goes below what was filled so far.
#[test]
fn a_deferred_settle_still_takes_the_earlier_days_fills_off_the_total_and_never_below_the_filled() {
    use crate::transport::SnapshotRequest;
    let mut m = learning_mapper();
    m.register_symbol(&"order-client-id-gtc".into(), "AAPL.SMART.USD"); // taught: an untaught rebound order emits no fill
    let mut row = venue_row(55, "order-client-id-gtc", 10.0, "Submitted");
    row.filled_qty = 6.0; // 2 yesterday + the 4 of today replayed below
    let _ = m.on_venue_order(&row);
    assert_eq!(m.snapshot_ended(SnapshotRequest::OpenOrders, true), LearnStep::RequestExecutions);
    assert!(exec(&mut m, 55, "order-client-id-gtc", "e1", 4.0).is_empty());
    assert_eq!(m.snapshot_ended(SnapshotRequest::Executions, true), LearnStep::Done);
    assert_eq!(m.fill_state[&55].total, 10.0, "not settled while a commission is in flight");
    assert_matches!(commission(&mut m, "e1").as_slice(), [Event::OrderPartiallyFilled(_)]);
    assert_eq!(m.fill_state[&55].total, 8.0, "yesterday's 2 are off the total");
    assert_eq!(m.fill_state[&55].venue_filled, 0.0, "settled once");

    // A venue that claims more filled than the order's total cannot push the total under the fills.
    let mut m = learning_mapper();
    m.register_symbol(&"order-client-id-odd".into(), "AAPL.SMART.USD"); // taught: an untaught rebound order emits no fill
    let mut row = venue_row(56, "order-client-id-odd", 5.0, "Submitted");
    row.filled_qty = 9.0;
    let _ = m.on_venue_order(&row);
    assert_eq!(m.snapshot_ended(SnapshotRequest::OpenOrders, true), LearnStep::RequestExecutions);
    assert!(exec(&mut m, 56, "order-client-id-odd", "e1", 2.0).is_empty());
    assert_matches!(commission(&mut m, "e1").as_slice(), [Event::OrderPartiallyFilled(_)]);
    assert_eq!(m.snapshot_ended(SnapshotRequest::Executions, true), LearnStep::Done);
    let st = &m.fill_state[&56];
    assert!(st.total >= st.filled, "total {} below the {} filled", st.total, st.filled);
}

/// **F6.** A submit needs the venue's open orders to be KNOWN (the id counter has moved past the ones that
/// rest): they are not while the first request runs, nor after it failed or could not be trusted.
#[test]
fn the_open_orders_are_unknown_until_their_request_has_ended_complete() {
    use crate::transport::SnapshotRequest;
    let mut m = EventMapper::new(OrderVenueIdAllocator::default());
    assert!(
        !m.orders_unknown(),
        "a connection that never learns (cpapi, scripted tests) is not refused"
    );
    m.begin_learning();
    assert!(m.orders_unknown());
    assert_eq!(m.snapshot_ended(SnapshotRequest::OpenOrders, true), LearnStep::RequestExecutions);
    assert!(!m.orders_unknown(), "the rows are in and the counter is past them");

    let mut m = EventMapper::new(OrderVenueIdAllocator::default());
    m.begin_learning();
    assert_eq!(m.snapshot_ended(SnapshotRequest::OpenOrders, false), LearnStep::Failed);
    assert!(m.orders_unknown(), "a failed request leaves the orders unknown");

    let mut m = EventMapper::new(OrderVenueIdAllocator::default());
    m.begin_learning();
    m.note_row(false, true, true);
    assert_eq!(m.snapshot_ended(SnapshotRequest::OpenOrders, true), LearnStep::Suspicious);
    assert!(m.orders_unknown(), "rows that cannot be attributed are not a known venue");

    let mut m = EventMapper::new(OrderVenueIdAllocator::default());
    m.begin_learning();
    m.abandon_learning();
    assert!(m.orders_unknown());
}

/// The order client ids that reached a terminal on this connection are remembered (bounded), so the cancel of one is not
/// reported as the alarm an unknown order is.
#[test]
fn a_finished_order_is_remembered_and_the_memory_is_bounded() {
    let mut m = mapper_submitted("order-client-id-A", 101, 10.0);
    assert!(!m.recently_finished(&"order-client-id-A".into()));
    let _ = m.on_order_status(cancelled(101, "order-client-id-A"));
    assert!(m.recently_finished(&"order-client-id-A".into()));
    for i in 0..(MAX_RECENT_FINISHED + 5) {
        m.retire(&format!("c{i}").into());
    }
    assert!(
        !m.recently_finished(&"order-client-id-A".into()),
        "the oldest memory is the one forgotten"
    );
    assert!(m.recently_finished(&format!("c{}", MAX_RECENT_FINISHED + 4).into()));
    assert_eq!(m.finished.len(), MAX_RECENT_FINISHED);
}

/// **F4 (the foreign id).** An execution resolved by its `orderRef` can name another number than the one this
/// connection bound for the order client id. The order is tracked under the BOUND id: the final fill forgets the right
/// binding (it used to look the unknown number up, find no tracking and call the fill final at once), and the
/// accept does not take a different order's id out of the unacked set.
#[test]
fn an_execution_naming_a_stale_number_is_tracked_under_the_bound_id() {
    let mut m = mapper_with("order-client-id-A", 101);
    m.on_submit(101, 10.0);
    m.on_submit(102, 5.0); // another order, unacked, whose number the stale one is
    m.ids_mut().bind(102, key("order-client-id-B"));
    let evs = m.on_execution_details(IbkrExecutionDetails {
        order_id: 102,
        order_ref: "order-client-id-A".into(),
        exec_id: "e1".into(),
        symbol: "AAPL.SMART.USD".into(),
        side_buy: true,
        shares: 4.0,
        price: 190.0,
        ts: 1,
        ..Default::default()
    });
    assert_matches!(lifecycle(evs).as_slice(), [Event::OrderAccepted(a)] if a.order_client_id == key("order-client-id-A"));
    assert!(
        m.unacked.contains(&102),
        "order-client-id-B is still unacked: order-client-id-A's accept took out ITS id (101)"
    );
    assert!(!m.unacked.contains(&101));
    let out = commission_raw(&mut m, "e1");
    assert_matches!(
        out.as_slice(),
        [Event::Fill(_), Event::OrderPartiallyFilled(_)],
        "4 of 10 is a partial: tracked under the bound id 101, not the stale 102"
    );
    assert_eq!(m.fill_state[&101].filled, 4.0);
    assert_eq!(m.ids().resolve(101, ""), Some(key("order-client-id-A")));
}
